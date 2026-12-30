//! What a file looks like, without starting its app: text, pictures, PDF pages, and what is in a folder. Runs on a thread of its
//! own, as any of it can be slow.

use crate::shell::{self, Com, Pixels};
use pounce_content::text::decode;
use std::{
    fs::{self, File, Metadata},
    io::{self, Read},
    os::windows::fs::MetadataExt,
    path::Path,
};
use windows::{
    Data::Pdf::{PdfDocument, PdfPageRenderOptions},
    Storage::{StorageFile, Streams::InMemoryRandomAccessStream},
    Win32::{
        Foundation::FILETIME,
        Graphics::Imaging::{CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICConvertBitmapSource, WICDecodeMetadataCacheOnDemand},
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IStream},
            WinRT::CreateStreamOverRandomAccessStream,
        },
        UI::Shell::{SHFormatDateTimeW, StrFormatByteSizeW},
    },
    core::{HSTRING, Result},
};

/// How much of a file is read to show it as text.
const MOST_BYTES: u64 = 64 * 1024;
const MOST_CHARS: usize = 16_000;
const MOST_NAMES: usize = 300;
const MOST_COUNTED: usize = 10_000;

pub struct Wanted {
    pub number: u64,
    pub path: String,
    /// an entry of the clipboard history instead of a file
    pub clip: Option<u64>,
    pub dir: bool,
    /// from 0
    pub page: u32,
    /// room for pictures, in pixels
    pub room: (u32, u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Empty,
    /// gone, locked by a program or closed to this user
    Unreadable,
    /// only online; reading would download it
    Online,
}

pub enum Body {
    /// what a file says
    Text(String),
    /// names in a folder
    Names(String),
    Picture(Pixels),
    Nothing(Why),
    /// a kind of file that cannot be shown
    Unknown,
}

pub struct Look {
    pub body: Body,
    /// size, dimensions and date, as far as there are any
    pub facts: Vec<String>,
    /// items in a folder, and whether there are more
    pub count: Option<(usize, bool)>,
    /// of a PDF
    pub pages: u32,
    /// only the beginning is shown
    pub cut: bool,
}

impl Look {
    pub fn new(body: Body) -> Self {
        Self { body, facts: vec![], count: None, pages: 0, cut: false }
    }
}

pub fn look(com: &Com, w: &Wanted) -> Look {
    let Ok(about) = fs::metadata(&w.path) else { return Look::new(Body::Nothing(Why::Unreadable)) };
    let mut l = if w.dir { folder(&w.path) } else { file(com, w, &about) };
    if !w.dir {
        l.facts.insert(0, size(about.len()));
    }
    l.facts.push(date(about.last_write_time()));
    l
}

fn folder(path: &str) -> Look {
    let Ok(list) = fs::read_dir(path) else { return Look::new(Body::Nothing(Why::Unreadable)) };
    let mut names: Vec<(bool, String)> = list.flatten().take(MOST_COUNTED + 1).map(|e| (!e.file_type().is_ok_and(|t| t.is_dir()), e.file_name().to_string_lossy().into_owned())).collect();
    names.sort_by_cached_key(|(file, n)| (*file, n.to_lowercase()));
    let more = names.len() > MOST_COUNTED;
    let count = names.len().min(MOST_COUNTED);
    let lines: Vec<String> = names.iter().take(MOST_NAMES).map(|(file, n)| if *file { n.clone() } else { format!("{n}\\") }).collect();
    let body = if lines.is_empty() { Body::Nothing(Why::Empty) } else { Body::Names(lines.join("\n")) };
    Look { count: Some((count, more)), cut: count > MOST_NAMES, ..Look::new(body) }
}

fn file(com: &Com, w: &Wanted, about: &Metadata) -> Look {
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_OPEN: u32 = 0x4_0000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    if about.file_attributes() & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0 {
        return Look::new(Body::Nothing(Why::Online));
    }
    if about.len() == 0 {
        return Look::new(Body::Nothing(Why::Empty));
    }
    let Ok(start) = beginning(&w.path) else { return Look::new(Body::Nothing(Why::Unreadable)) };
    if start.starts_with(b"%PDF") {
        return pdf(w).map_or(Look::new(Body::Unknown), |(p, pages)| Look { pages, ..Look::new(Body::Picture(p)) });
    }
    let whole = start.len() as u64 == about.len();
    if let Some(t) = decode(&start, whole) {
        let l = of_text(t);
        return Look { cut: l.cut || !whole, ..l };
    }
    // the picture of a shortcut would be that of its target, which may be on another computer
    let ext = Path::new(&w.path).extension().unwrap_or_default().to_ascii_lowercase();
    if ext == "lnk" {
        return Look::new(Body::Unknown);
    }
    let body = shell::thumbnail(com, &w.path, w.room).map_or(Body::Unknown, Body::Picture);
    Look { facts: shell::dimensions(com, &w.path).into_iter().collect(), ..Look::new(body) }
}

pub fn of_text(mut t: String) -> Look {
    let end = t.char_indices().nth(MOST_CHARS).map(|(i, _)| i);
    t.truncate(end.unwrap_or(t.len()));
    Look { cut: end.is_some(), ..Look::new(Body::Text(t)) }
}

fn beginning(path: &str) -> io::Result<Vec<u8>> {
    let mut b = vec![];
    File::open(path)?.take(MOST_BYTES).read_to_end(&mut b)?;
    Ok(b)
}

/// The largest size with the shape of `of` in `room`.
pub fn fitting(of: (f32, f32), room: (u32, u32)) -> (u32, u32) {
    let scale = (room.0 as f32 / of.0.max(1.0)).min(room.1 as f32 / of.1.max(1.0));
    (((of.0 * scale) as u32).clamp(1, room.0.max(1)), ((of.1 * scale) as u32).clamp(1, room.1.max(1)))
}

/// One page and how many there are.
fn pdf(w: &Wanted) -> Result<(Pixels, u32)> {
    let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(&w.path))?.join()?;
    let document = PdfDocument::LoadFromFileAsync(&file)?.join()?;
    let pages = document.PageCount()?;
    let page = document.GetPage(w.page.min(pages.saturating_sub(1)))?;
    let shape = page.Size()?;
    let (width, height) = fitting((shape.Width, shape.Height), w.room);
    let options = PdfPageRenderOptions::new()?;
    options.SetDestinationWidth(width)?;
    options.SetDestinationHeight(height)?;
    let picture = InMemoryRandomAccessStream::new()?;
    page.RenderWithOptionsToStreamAsync(&picture, &options)?.join()?;
    unsafe {
        let stream: IStream = CreateStreamOverRandomAccessStream(&picture)?;
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let frame = factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?.GetFrame(0)?;
        let source = WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA, &frame)?;
        let (mut width, mut height) = (0, 0);
        source.GetSize(&mut width, &mut height)?;
        let mut data = vec![0; width as usize * height as usize * 4];
        source.CopyPixels(std::ptr::null(), width * 4, &mut data)?;
        Ok((Pixels { width, height, data }, pages))
    }
}

fn size(bytes: u64) -> String {
    let mut b = [0u16; 32];
    unsafe { StrFormatByteSizeW(bytes as i64, &mut b) };
    until_nul(&b)
}

/// `t` counts 100 ns steps since 1601.
pub fn date(t: u64) -> String {
    let mut b = [0u16; 80];
    let t = FILETIME { dwLowDateTime: t as u32, dwHighDateTime: (t >> 32) as u32 };
    unsafe { SHFormatDateTimeW(&t, None, &mut b) };
    until_nul(&b)
}

/// Without the marks for the writing direction that Windows puts into dates.
fn until_nul(b: &[u16]) -> String {
    let end = b.iter().position(|c| *c == 0).unwrap_or(b.len());
    shell::without_marks(&String::from_utf16_lossy(&b[..end]))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{env, path::PathBuf};

    struct Folder(PathBuf);
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn see(path: &Path, dir: bool, page: u32) -> Look {
        look(&Com::new(), &Wanted { number: 1, path: path.to_str().unwrap().into(), clip: None, dir, page, room: (300, 200) })
    }

    /// With pages of 100 × 200 units; the first is white, the second red.
    pub fn a_pdf() -> Vec<u8> {
        let red = "1 0 0 rg 0 0 100 200 re f";
        let objects = [
            "<</Type/Catalog/Pages 2 0 R>>".to_string(),
            "<</Type/Pages/Kids[3 0 R 4 0 R]/Count 2>>".into(),
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 200]>>".into(),
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 200]/Contents 5 0 R>>".into(),
            format!("<</Length {}>>stream\n{red}\nendstream", red.len()),
        ];
        let (mut out, mut table) = ("%PDF-1.4\n".to_string(), "xref\n0 6\n0000000000 65535 f \n".to_string());
        for (i, o) in objects.iter().enumerate() {
            table += &format!("{:010} 00000 n \n", out.len());
            out += &format!("{} 0 obj\n{o}\nendobj\n", i + 1);
        }
        let at = out.len();
        (out + &table + &format!("trailer<</Size 6/Root 1 0 R>>\nstartxref\n{at}\n%%EOF")).into_bytes()
    }

    /// 32 bits per pixel with an opacity of 0 everywhere, as many programs write them.
    fn a_bitmap(width: i32, height: i32) -> Vec<u8> {
        let bytes = width * height * 4;
        let mut b = b"BM".to_vec();
        for n in [54 + bytes, 0, 54, 40, width, height, 1 | 32 << 16, 0, bytes, 0, 0, 0, 0] {
            b.extend(n.to_le_bytes());
        }
        b.extend([10, 20, 200, 0].repeat((width * height) as usize));
        b
    }

    #[test]
    fn pictures_keep_their_shape() {
        assert_eq!(fitting((100.0, 200.0), (300, 200)), (100, 200));
        assert_eq!(fitting((1000.0, 10.0), (300, 200)), (300, 3));
        assert_eq!(fitting((0.0, 0.0), (300, 200)), (1, 1));
    }

    #[test]
    fn files_and_folders_are_shown() {
        let dir = Folder(env::temp_dir().join(format!("pounce-preview-{}", std::process::id())));
        let at = |n: &str| dir.0.join(n);
        fs::create_dir_all(at("z")).unwrap();
        for (name, data) in [("a.txt", b"hello".to_vec()), ("b.pdf", a_pdf()), ("c.bmp", a_bitmap(40, 20)), ("d.bin", vec![0, 1, 2]), ("e.txt", vec![]), ("f.log", b"line\n".repeat(20_000)), ("g.pdf", b"%PDF-1.4 broken".to_vec())] {
            fs::write(at(name), data).unwrap();
        }
        let l = see(&at("a.txt"), false, 0);
        assert!(matches!(&l.body, Body::Text(t) if t == "hello") && !l.cut);
        assert!(l.facts.len() == 2 && l.facts[0].starts_with('5') && l.facts[1].contains(':'), "{:?}", l.facts);

        let l = see(&at("f.log"), false, 0);
        assert!(matches!(&l.body, Body::Text(t) if t.len() == MOST_CHARS) && l.cut);

        for (page, middle) in [(0, [255, 255, 255, 255]), (1, [0, 0, 255, 255]), (9, [0, 0, 255, 255])] {
            let l = see(&at("b.pdf"), false, page);
            let Body::Picture(p) = l.body else { panic!("no picture of page {page}") };
            assert_eq!((p.width, p.height, l.pages), (100, 200, 2));
            let i = (p.data.len() / 2 + p.width as usize * 2) & !3;
            assert_eq!(p.data[i..i + 4], middle, "page {page}");
        }

        let l = see(&at("c.bmp"), false, 0);
        let Body::Picture(p) = l.body else { panic!("no picture") };
        assert_eq!(p.width, 2 * p.height);
        assert_eq!(p.data[3], 255, "it can be seen");
        assert!(l.facts.iter().any(|f| f.contains("40") && f.contains("20")), "{:?}", l.facts);

        assert!(matches!(see(&at("d.bin"), false, 0).body, Body::Unknown));
        assert!(matches!(see(&at("g.pdf"), false, 0).body, Body::Unknown));
        assert!(matches!(see(&at("e.txt"), false, 0).body, Body::Nothing(Why::Empty)));
        assert!(matches!(see(&at("gone"), false, 0).body, Body::Nothing(Why::Unreadable)));
        let l = see(&dir.0, true, 0);
        assert!(matches!(&l.body, Body::Names(n) if n.starts_with("z\\\na.txt\nb.pdf")));
        assert_eq!(l.count, Some((8, false)));
        assert!(matches!(see(&at("z"), true, 0).body, Body::Nothing(Why::Empty)));
    }
}
