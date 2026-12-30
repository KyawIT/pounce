//! What Windows knows about apps and files: lists, icons, and opening them. All of it can be slow, so none of it belongs on the
//! thread that draws.

use std::{ffi::c_void, marker::PhantomData, path::Path};
use windows::{
    Win32::{
        Foundation::{PROPERTYKEY, SIZE},
        Graphics::Gdi::{BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW, HBITMAP, ReleaseDC},
        Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL},
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize},
        UI::{
            Controls::{IImageList, ILD_TRANSPARENT},
            Shell::{
                BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, ILFree, IShellItem, IShellItem2, IShellItemImageFactory, KF_FLAG_DEFAULT, SEE_MASK_NOASYNC, SHCreateItemFromParsingName, SHELLEXECUTEINFOW, SHFILEINFOW, SHGFI_SYSICONINDEX, SHGFI_USEFILEATTRIBUTES,
                SHGetFileInfoW, SHGetImageList, SHGetKnownFolderItem, SHIL_EXTRALARGE, SHOpenFolderAndSelectItems, SHParseDisplayName, SIGDN, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING, SIIGBF_ICONONLY, SIIGBF_THUMBNAILONLY, ShellExecuteExW, StrCmpLogicalW,
            },
            WindowsAndMessaging::{DestroyIcon, GetIconInfo, ICONINFO, SW_SHOWNORMAL},
        },
    },
    core::{GUID, HSTRING, PCWSTR, Result},
};

/// Lets the current thread use the shell for as long as it is held.
pub struct Com(PhantomData<*const ()>);

impl Com {
    pub fn new() -> Self {
        // tests start and end their threads all the time, and once no thread uses COM any more it forgets what `windows` keeps
        #[cfg(test)]
        {
            static ON: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
            ON.get_or_init(|| unsafe { windows::Win32::System::Com::CoIncrementMTAUsage() }.unwrap().0 as usize);
        }
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().expect("COM is available on a new thread");
        Self(PhantomData)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

pub struct App {
    pub name: String,
    /// what Windows calls it, for store apps and others alike
    pub id: String,
}

/// Everything in the list of all apps of the Start menu, in the order of the user's language.
pub fn apps(_: &Com) -> Result<Vec<App>> {
    let mut out: Vec<App> = vec![];
    unsafe {
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
        let list: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let mut item = [None];
            // at the end this succeeds without an item
            list.Next(&mut item, None)?;
            let [Some(item)] = item else {
                out.sort_by(|a, b| StrCmpLogicalW(&HSTRING::from(&a.name), &HSTRING::from(&b.name)).cmp(&0));
                return Ok(out);
            };
            if let (Ok(name), Ok(id)) = (text(&item, SIGDN_NORMALDISPLAY), text(&item, SIGDN_PARENTRELATIVEPARSING))
                && !id.starts_with("http")
            {
                out.push(App { name, id });
            }
        }
    }
}

fn text(item: &IShellItem, form: SIGDN) -> Result<String> {
    unsafe {
        let p = item.GetDisplayName(form)?;
        let s = p.to_string();
        CoTaskMemFree(Some(p.0 as *const c_void));
        Ok(s?)
    }
}

/// Opens a file, folder, "ms-settings:" page or "shell:AppsFolder" app the way Explorer does. Windows itself tells the user
/// when that fails.
pub fn open(_: &Com, what: &str) -> Result<()> {
    let file = HSTRING::from(what);
    let folder = HSTRING::from(Path::new(what).parent().filter(|p| p.is_absolute()).unwrap_or(Path::new("")));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC, // this thread ends right after
        lpFile: PCWSTR(file.as_ptr()),
        lpDirectory: if folder.is_empty() { PCWSTR::null() } else { PCWSTR(folder.as_ptr()) },
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }
}

/// Shows a file selected in its folder.
pub fn reveal(_: &Com, path: &str) -> Result<()> {
    unsafe {
        let mut id = std::ptr::null_mut();
        SHParseDisplayName(&HSTRING::from(path), None, &mut id, 0, None)?;
        let r = SHOpenFolderAndSelectItems(id, None, 0);
        ILFree(Some(id));
        r
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum IconKey {
    /// anything the shell can name: an app, or a file with an icon of its own
    Item(String),
    /// any file with this extension
    Kind(String),
    Folder,
    /// a picture in the clipboard history; `Clips` loads it
    Clip(u64),
    /// a sign of the Windows icon font, which needs no loading
    Sign(char),
}

impl IconKey {
    pub fn of_file(path: &str, dir: bool) -> Self {
        if dir {
            return Self::Folder;
        }
        let ext = Path::new(path).extension().unwrap_or_default().to_string_lossy().to_lowercase();
        // only on the drives of this PC: a shortcut to elsewhere could take long to resolve
        if ["exe", "lnk", "ico", "url"].contains(&ext.as_str()) { Self::Item(path.into()) } else { Self::Kind(ext) }
    }
}

/// Premultiplied BGRA pixels, top row first.
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

pub fn icon(_: &Com, key: &IconKey, size: i32) -> Option<Pixels> {
    unsafe {
        match key {
            IconKey::Item(name) => {
                let item: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(name.as_str()), None).ok()?;
                let bitmap = item.GetImage(SIZE { cx: size, cy: size }, SIIGBF_ICONONLY).ok()?;
                let p = pixels(bitmap, 512);
                let _ = DeleteObject(bitmap.into());
                p
            }
            IconKey::Sign(_) | IconKey::Clip(_) => None,
            IconKey::Kind(_) | IconKey::Folder => {
                let (name, attributes) = match key {
                    IconKey::Kind(ext) => (format!("x.{ext}"), FILE_ATTRIBUTE_NORMAL),
                    _ => ("x".to_string(), FILE_ATTRIBUTE_DIRECTORY),
                };
                let mut info = SHFILEINFOW::default();
                if SHGetFileInfoW(&HSTRING::from(name), attributes, Some(&mut info), size_of::<SHFILEINFOW>() as u32, SHGFI_SYSICONINDEX | SHGFI_USEFILEATTRIBUTES) == 0 {
                    return None;
                }
                let list: IImageList = SHGetImageList(SHIL_EXTRALARGE as i32).ok()?;
                let icon = list.GetIcon(info.iIcon, ILD_TRANSPARENT.0).ok()?;
                let mut parts = ICONINFO::default();
                let got = GetIconInfo(icon, &mut parts);
                let _ = DestroyIcon(icon);
                got.ok()?;
                let p = pixels(parts.hbmColor, 512);
                let _ = DeleteObject(parts.hbmColor.into());
                let _ = DeleteObject(parts.hbmMask.into());
                p
            }
        }
    }
}

/// What Explorer shows for a file with contents to see, such as a picture or video. At most `room` large.
pub fn thumbnail(_: &Com, path: &str, room: (u32, u32)) -> Option<Pixels> {
    unsafe {
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
        let bitmap = item.GetImage(SIZE { cx: room.0 as i32, cy: room.1 as i32 }, SIIGBF_THUMBNAILONLY).ok()?;
        let p = pixels(bitmap, 8192);
        let _ = DeleteObject(bitmap.into());
        p
    }
}

/// Width and height of a picture, such as "1920 x 1080".
pub fn dimensions(_: &Com, path: &str) -> Option<String> {
    const DIMENSIONS: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x6444048F_4C8B_11D1_8B70_080036B11A03), pid: 13 };
    unsafe {
        let item: IShellItem2 = SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
        let p = item.GetString(&DIMENSIONS).ok()?;
        let s = p.to_string();
        CoTaskMemFree(Some(p.0 as *const c_void));
        Some(without_marks(&s.ok()?)).filter(|s| !s.is_empty())
    }
}

/// Windows puts invisible marks for the writing direction into some texts.
pub fn without_marks(s: &str) -> String {
    s.chars().filter(|c| !matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}')).collect()
}

fn pixels(bitmap: HBITMAP, most: i32) -> Option<Pixels> {
    unsafe {
        let mut b = BITMAP::default();
        if GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some((&raw mut b).cast())) == 0 || b.bmWidth <= 0 || b.bmHeight <= 0 || b.bmWidth > most || b.bmHeight > most {
            return None;
        }
        let mut info = BITMAPINFO {
            // a negative height asks for the top row first
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: b.bmWidth, biHeight: -b.bmHeight, biPlanes: 1, biBitCount: 32, ..Default::default() },
            ..Default::default()
        };
        let mut data = vec![0u8; (b.bmWidth * b.bmHeight * 4) as usize];
        let dc = GetDC(None);
        let lines = GetDIBits(dc, bitmap, 0, b.bmHeight as u32, Some(data.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        premultiply(&mut data);
        (lines == b.bmHeight).then_some(Pixels { width: b.bmWidth as u32, height: b.bmHeight as u32, data })
    }
}

/// Some icons come with their colours multiplied by the opacity already, some do not. Only the latter can be brighter than opaque.
fn premultiply(data: &mut [u8]) {
    let (colors, _) = data.as_chunks_mut::<4>();
    if colors.iter().all(|c| c[3] == 0) {
        // it knows no opacity
        colors.iter_mut().for_each(|c| c[3] = 255);
        return;
    }
    if colors.iter().any(|[b, g, r, a]| b.max(g).max(r) > a) {
        for c in colors {
            for i in 0..3 {
                c[i] = (u16::from(c[i]) * u16::from(c[3]) / 255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_are_multiplied_once() {
        let mut plain = [200, 100, 0, 128, 9, 9, 9, 0];
        premultiply(&mut plain);
        assert_eq!(plain, [100, 50, 0, 128, 0, 0, 0, 0]);
        premultiply(&mut plain);
        assert_eq!(plain, [100, 50, 0, 128, 0, 0, 0, 0]);
    }

    #[test]
    fn pictures_without_opacity_are_opaque() {
        let mut p = [1, 2, 3, 0, 0, 0, 0, 0];
        premultiply(&mut p);
        assert_eq!(p, [1, 2, 3, 255, 0, 0, 0, 255]);
    }

    #[test]
    fn windows_lists_apps_and_has_icons() {
        let com = Com::new();
        let apps = apps(&com).unwrap();
        assert!(apps.len() > 5);
        assert!(apps.iter().any(|a| a.name.to_lowercase() < apps[apps.len() - 1].name.to_lowercase()));
        let visible = |k: &IconKey| icon(&com, k, 48).is_some_and(|p| p.data.chunks(4).any(|c| c[3] > 0));
        assert!(visible(&IconKey::Folder));
        assert!(visible(&IconKey::Kind("txt".into())));
        assert!(visible(&IconKey::Item(r"C:\Windows\explorer.exe".into())));
        assert!(apps.iter().take(20).filter(|a| visible(&IconKey::Item(format!(r"shell:AppsFolder\{}", a.id)))).count() >= 15);
        assert!(!visible(&IconKey::Item(r"C:\no\such\file.exe".into())));
    }
}
