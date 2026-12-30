//! Apps with open windows.

use crate::{
    rank::folded,
    shell::{App, IconKey},
};
use std::{collections::HashMap, path::Path, process, ptr};
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_SUCCESS, HWND, LPARAM, WPARAM},
        Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
        Storage::{
            FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW},
            Packaging::Appx::GetApplicationUserModelId,
        },
        System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
        UI::WindowsAndMessaging::{EnumWindows, GW_OWNER, GWL_EXSTYLE, GetClassNameW, GetWindow, GetWindowLongPtrW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE, WS_EX_TOOLWINDOW},
    },
    core::{BOOL, HSTRING, PWSTR, Result},
};

pub struct Running {
    pub name: String,
    /// file name of the program without ".exe"
    pub program: String,
    /// to find it again
    pub key: String,
    pub icon: Option<IconKey>,
    /// of its windows
    pub titles: Vec<String>,
}

struct Window {
    handle: HWND,
    title: String,
    path: String,
    /// of a packaged app
    id: String,
    key: String,
}

/// Names of programs by their paths, which take a look into the files.
pub type Names = HashMap<String, String>;

/// In the order of their windows, the last used first.
pub fn list(apps: &[App], names: &mut Names) -> Vec<Running> {
    let mut out: Vec<Running> = vec![];
    for w in windows() {
        if let Some(r) = out.iter_mut().find(|r| r.key == w.key) {
            r.titles.push(w.title);
            continue;
        }
        // store apps in a frame of Windows are known by title only
        let app = if w.id.is_empty() { None } else { apps.iter().find(|a| a.id.eq_ignore_ascii_case(&w.id)) }.or_else(|| framed(&w.path).then(|| apps.iter().find(|a| a.name == w.title)).flatten());
        let program = if framed(&w.path) { String::new() } else { Path::new(&w.path).file_stem().unwrap_or_default().to_string_lossy().into_owned() };
        let (name, icon) = match app {
            Some(a) => (a.name.clone(), Some(IconKey::Item(format!(r"shell:AppsFolder\{}", a.id)))),
            None if program.is_empty() => (w.title.clone(), None),
            None => (names.entry(w.path.clone()).or_insert_with(|| description(&w.path).unwrap_or_else(|| program.clone())).clone(), Some(IconKey::of_file(&w.path, false))),
        };
        out.push(Running { name, program, key: w.key, icon, titles: vec![w.title] });
    }
    out
}

/// Asks all windows of an app to close, as the X in their corner does. The app may still ask about unsaved work.
pub fn close(key: &str) -> Result<()> {
    let mut result = Ok(());
    for w in windows().into_iter().filter(|w| w.key == key) {
        // refused for programs that run as administrator
        result = result.and(unsafe { PostMessageW(Some(w.handle), WM_CLOSE, WPARAM(0), LPARAM(0)) });
    }
    result
}

fn framed(path: &str) -> bool {
    path.to_lowercase().ends_with(r"\applicationframehost.exe")
}

/// Those that the taskbar would show on this desktop, without our own.
fn windows() -> Vec<Window> {
    unsafe extern "system" fn add(w: HWND, all: LPARAM) -> BOOL {
        unsafe { (*(all.0 as *mut Vec<HWND>)).push(w) };
        true.into()
    }
    let mut handles: Vec<HWND> = vec![];
    let _ = unsafe { EnumWindows(Some(add), LPARAM(&raw mut handles as isize)) };
    handles.into_iter().filter_map(window).collect()
}

fn window(handle: HWND) -> Option<Window> {
    unsafe {
        if !IsWindowVisible(handle).as_bool() || GetWindowLongPtrW(handle, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0 || GetWindow(handle, GW_OWNER).is_ok_and(|o| !o.is_invalid()) {
            return None;
        }
        let mut text = [0u16; 256];
        let len = GetWindowTextW(handle, &mut text) as usize;
        let title = String::from_utf16_lossy(&text[..len]);
        let len = GetClassNameW(handle, &mut text) as usize;
        let class = String::from_utf16_lossy(&text[..len]);
        // closing the desktop would offer to shut down
        if title.is_empty() || ["Progman", "WorkerW", "Shell_TrayWnd"].contains(&class.as_str()) {
            return None;
        }
        // hidden store apps, and windows on other virtual desktops
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(handle, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4);
        let mut id = 0;
        GetWindowThreadProcessId(handle, Some(&mut id));
        if cloaked != 0 || id == process::id() {
            return None;
        }
        let (path, app) = program(id)?;
        let key = if framed(&path) { format!("{path}|{title}") } else { path.clone() };
        Some(Window { handle, title, path, id: app, key })
    }
}

/// Path, and what Windows calls the app if it is a packaged one.
fn program(id: u32) -> Option<(String, String)> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id).ok()?;
        let (mut path, mut len) = ([0u16; 1024], 1024);
        let found = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len);
        let (mut app, mut app_len) = ([0u16; 256], 256);
        let packaged = GetApplicationUserModelId(process, &mut app_len, Some(PWSTR(app.as_mut_ptr()))) == ERROR_SUCCESS;
        let _ = CloseHandle(process);
        found.ok()?;
        let app = if packaged { String::from_utf16_lossy(&app[..(app_len as usize).saturating_sub(1)]) } else { String::new() };
        Some((String::from_utf16_lossy(&path[..len as usize]), app))
    }
}

/// The name a program gives itself.
fn description(path: &str) -> Option<String> {
    let path = HSTRING::from(path);
    unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(&path, None, size, data.as_mut_ptr().cast()).ok()?;
        let value = |what: &str| {
            let (mut p, mut len) = (ptr::null_mut(), 0);
            (VerQueryValueW(data.as_ptr().cast(), &HSTRING::from(what), &mut p, &mut len).as_bool() && len > 0 && !p.is_null()).then_some((p.cast::<u16>(), len as usize))
        };
        // two numbers for the language; the size is in bytes here, and in characters below
        let (language, _) = value(r"\VarFileInfo\Translation").filter(|(_, len)| *len >= 4)?;
        let (text, len) = value(&format!(r"\StringFileInfo\{:04x}{:04x}\FileDescription", language.read_unaligned(), language.add(1).read_unaligned()))?;
        let text: Vec<u16> = (0..len).map(|i| text.add(i).read_unaligned()).take_while(|u| *u != 0).collect();
        let name = String::from_utf16_lossy(&text).trim().to_string();
        (!folded(&name).is_empty()).then_some(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_name_themselves() {
        assert!(description(r"C:\Windows\explorer.exe").is_some_and(|d| d.contains("Explorer")));
        assert_eq!(description(r"C:\no such file.exe"), None);
    }
}
