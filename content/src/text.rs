//! The text of a file: decoded here for plain text and code, taken from Windows' own readers for PDF and Office.

use crate::eyes::{Eyes, is_missing_decoder};
use std::{
    collections::HashMap,
    fs::File,
    io::{self, Read},
};
use windows::{
    Win32::{
        Globalization::{CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar},
        Storage::IndexServer::{
            CHUNK_TEXT, FILTER_E_END_OF_CHUNKS, FILTER_S_LAST_TEXT, IFILTER_INIT_APPLY_INDEX_ATTRIBUTES, IFILTER_INIT_CANON_HYPHENS, IFILTER_INIT_CANON_PARAGRAPHS, IFILTER_INIT_CANON_SPACES, IFILTER_INIT_DISABLE_EMBEDDED,
            IFILTER_INIT_HARD_LINE_BREAKS, IFILTER_INIT_INDEXING_ONLY, IFilter, STAT_CHUNK,
        },
        System::{
            Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, IPersistFile, IPersistStream, STGM_READ, STGM_SHARE_DENY_NONE},
            Registry::{HKEY_CLASSES_ROOT, RRF_RT_REG_SZ, RegGetValueW},
        },
        UI::Shell::{PropertiesSystem::IInitializeWithStream, SHCreateStreamOnFileEx},
    },
    core::{GUID, HRESULT, HSTRING, Interface, PWSTR},
};

/// Of plain files only the beginning is read, in bytes; of others this many characters are taken.
pub const MOST: usize = 1 << 20;
const MOST_CHUNKS: usize = 200_000;

const PLAIN: &str = "txt md markdown rst adoc org log csv tsv json jsonc xml yaml yml toml ini cfg conf rs c h cc cpp cxx hpp cs vb fs java kt kts js mjs cjs ts tsx jsx py ipynb rb go php pl pm sh ps1 psm1 bat cmd sql html htm css scss sass less vue svelte lua swift dart r jl ex exs hs scala clj asm glsl hlsl wgsl tex bib srt vtt gradle properties diff patch ahk reg";
const DOCUMENTS: &str = "pdf docx docm dotx xlsx xlsm pptx pptm ppsx odt ods odp rtf doc xls ppt";
const PICTURES: &str = "png jpg jpeg bmp tif tiff webp heic";
/// A PDF with fewer letters than this is taken for a scan; some programs add a stamp or page numbers to one.
const FEW_LETTERS: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Plain,
    /// with Windows' help, by its ending
    Document(&'static str),
    /// by recognising letters, by its ending
    Picture(&'static str),
}

/// How to read a file of this name; None when it is not worth it.
pub fn how(name: &str) -> Option<How> {
    let name = name.to_lowercase();
    // "~$" are the locks of open Office documents
    if name.starts_with('.') || name.starts_with("~$") || name.contains(".min.") || name == "package-lock.json" {
        return None;
    }
    let ending = name.rsplit_once('.')?.1;
    if PLAIN.split(' ').any(|p| p == ending) {
        return Some(How::Plain);
    }
    let one_of = |all: &'static str| all.split(' ').find(|e| *e == ending);
    one_of(DOCUMENTS).map(How::Document).or_else(|| one_of(PICTURES).map(How::Picture))
}

/// Decodes the beginning of a file, or None if it is not text. Unless `whole`, the last character may be cut.
pub fn decode(b: &[u8], whole: bool) -> Option<String> {
    let wide = |of: fn([u8; 2]) -> u16| String::from_utf16_lossy(&b[2..].as_chunks::<2>().0.iter().map(|c| of(*c)).collect::<Vec<_>>());
    let s = match b {
        [0xFF, 0xFE, ..] => wide(u16::from_le_bytes),
        [0xFE, 0xFF, ..] => wide(u16::from_be_bytes),
        _ => {
            let b = b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(b);
            // other than tab, line ends, form feed and the escape of coloured logs
            if b.iter().any(|c| *c < 32 && !matches!(c, 9 | 10 | 12 | 13 | 27)) {
                return None;
            }
            match str::from_utf8(b) {
                Ok(s) => s.to_string(),
                Err(e) if !whole && e.error_len().is_none() => str::from_utf8(&b[..e.valid_up_to()]).ok()?.to_string(),
                Err(_) => of_this_pc(b),
            }
        }
    };
    Some(s.replace("\r\n", "\n").chars().map(|c| if c == '\r' { '\n' } else { c }).filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect())
}

/// From the encoding that older programs use here.
fn of_this_pc(b: &[u8]) -> String {
    let mut wide = vec![0u16; b.len()];
    let n = unsafe { MultiByteToWideChar(CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), b, Some(&mut wide)) };
    String::from_utf16_lossy(&wide[..n.max(0) as usize])
}

/// Remembers which of Windows' readers belongs to which ending. Belongs to one thread.
pub struct Reader {
    classes: HashMap<&'static str, Option<GUID>>,
    /// None when Windows cannot recognise text here
    pub eyes: Option<Eyes>,
}

impl Default for Reader {
    fn default() -> Self {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self { classes: HashMap::new(), eyes: Eyes::open() }
    }
}

impl Reader {
    /// Whether files of this kind can be read on this PC.
    pub fn can(&self, how: How) -> bool {
        self.eyes.is_some() || !matches!(how, How::Picture(_))
    }

    /// Whether a file with this text has to be looked at with `page` as well.
    pub fn is_scan(&self, how: How, text: &str) -> bool {
        how == How::Document("pdf") && self.eyes.is_some() && text.chars().filter(|c| c.is_alphanumeric()).take(FEW_LETTERS).count() < FEW_LETTERS
    }

    /// Recognises one page of a picture or a scanned PDF, counted from 0; also tells how many pages there are to read.
    /// Fails when it may work later: with a file that is locked now, or once Windows can decode this kind.
    pub fn page(&self, path: &str, how: How, page: u32) -> io::Result<(String, u32)> {
        File::open(path)?; // as below
        let Some(eyes) = &self.eyes else { return Ok((String::new(), 0)) };
        match if how == How::Document("pdf") { eyes.pdf(path, page) } else { eyes.picture(path, page) } {
            Err(e) if is_missing_decoder(&e) => Err(io::ErrorKind::Unsupported.into()),
            r => Ok(r.unwrap_or_default()),
        }
    }

    /// What a file says without looking at pictures. An empty text means that there is none in it, or none that can be read.
    pub fn read(&mut self, path: &str, how: How) -> io::Result<String> {
        match how {
            How::Plain => {
                let mut b = vec![];
                let mut f = File::open(path)?;
                f.by_ref().take(MOST as u64).read_to_end(&mut b)?;
                let whole = b.len() < MOST;
                Ok(decode(&b, whole).unwrap_or_default())
            }
            How::Document(ending) => {
                File::open(path)?; // tells locked and closed files from broken ones
                let Some(class) = *self.classes.entry(ending).or_insert_with(|| reader_of(ending)) else { return Ok(String::new()) };
                Ok(document(path, &class).unwrap_or_default())
            }
            How::Picture(_) => Ok(String::new()),
        }
    }
}

fn registered(key: &str) -> Option<String> {
    let mut b = [0u16; 128];
    let mut size = size_of_val(&b) as u32;
    unsafe { RegGetValueW(HKEY_CLASSES_ROOT, &HSTRING::from(key), None, RRF_RT_REG_SZ, None, Some(b.as_mut_ptr().cast()), Some(&mut size)) }.ok().ok()?;
    let end = b.iter().position(|c| *c == 0)?;
    (end > 0).then(|| String::from_utf16_lossy(&b[..end]))
}

fn reader_of(ending: &str) -> Option<GUID> {
    let handler = registered(&format!(r".{ending}\PersistentHandler"))
        .or_else(|| registered(&format!(r"{}\CLSID", registered(&format!(".{ending}"))?)).and_then(|class| registered(&format!(r"CLSID\{class}\PersistentHandler"))))?;
    let class = registered(&format!(r"CLSID\{handler}\PersistentAddinsRegistered\{{{:?}}}", IFilter::IID))?;
    GUID::try_from(class.trim_matches(['{', '}'])).ok()
}

fn document(path: &str, class: &GUID) -> windows::core::Result<String> {
    unsafe {
        let name = HSTRING::from(path);
        let filter: IFilter = CoCreateInstance(class, None, CLSCTX_INPROC_SERVER)?;
        let stream = || SHCreateStreamOnFileEx(&name, (STGM_READ | STGM_SHARE_DENY_NONE).0, 0, false, None);
        if let Ok(i) = filter.cast::<IInitializeWithStream>() {
            i.Initialize(&stream()?, STGM_READ.0)?;
        } else if let Ok(p) = filter.cast::<IPersistStream>() {
            p.Load(&stream()?)?;
        } else {
            filter.cast::<IPersistFile>()?.Load(&name, STGM_READ)?;
        }
        let wishes = IFILTER_INIT_CANON_PARAGRAPHS.0
            | IFILTER_INIT_HARD_LINE_BREAKS.0
            | IFILTER_INIT_CANON_HYPHENS.0
            | IFILTER_INIT_CANON_SPACES.0
            | IFILTER_INIT_APPLY_INDEX_ATTRIBUTES.0
            | IFILTER_INIT_INDEXING_ONLY.0
            | IFILTER_INIT_DISABLE_EMBEDDED.0;
        let mut flags = 0;
        HRESULT(filter.Init(wishes as u32, &[], &mut flags)).ok()?;
        let mut out = String::new();
        let mut buffer = [0u16; 4096];
        for _ in 0..MOST_CHUNKS {
            let mut chunk = STAT_CHUNK::default();
            let r = HRESULT(filter.GetChunk(&mut chunk));
            if r == FILTER_E_END_OF_CHUNKS || out.len() >= MOST {
                break;
            }
            // other failures concern one part, such as a picture; the next may be fine
            if r.is_err() || chunk.flags.0 & CHUNK_TEXT.0 == 0 {
                continue;
            }
            if chunk.breakType.0 != 0 {
                out.push('\n');
            }
            while out.len() < MOST {
                let mut n = buffer.len() as u32;
                let r = HRESULT(filter.GetText(&mut n, PWSTR(buffer.as_mut_ptr())));
                if r.is_err() {
                    break;
                }
                out += &String::from_utf16_lossy(&buffer[..(n as usize).min(buffer.len())]);
                if r == FILTER_S_LAST_TEXT {
                    break;
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_told_from_other_things() {
        let t = decode;
        assert_eq!(t("Grüße\r\n\tx".as_bytes(), true).as_deref(), Some("Grüße\n\tx"));
        assert_eq!(t(b"\xEF\xBB\xBFa", true).as_deref(), Some("a"));
        assert_eq!(t(b"\xFF\xFEa\0\xFC\0", true).as_deref(), Some("aü"));
        assert_eq!(t(b"\xFE\xFF\0a", true).as_deref(), Some("a"));
        assert_eq!(t(b"ab\xC3", false).as_deref(), Some("ab"), "a letter cut in half");
        assert!(t(b"Gr\xFC\xDFe", true).is_some_and(|s| s.starts_with("Gr") && s.ends_with('e')), "older encoding");
        assert_eq!(t(b"PK\x03\x04", true), None);
        assert_eq!(t(b"a\0b", true), None);
    }

    #[test]
    fn only_files_with_words_are_read() {
        assert_eq!(how("a.RS"), Some(How::Plain));
        assert_eq!(how("Rechnung.PDF"), Some(How::Document("pdf")));
        assert_eq!(how("Foto.JPG"), Some(How::Picture("jpg")));
        for no in ["a.ico", "README", ".env", ".x.txt", "~$a.docx", "x.min.js", "key.pem"] {
            assert_eq!(how(no), None, "{no}");
        }
    }

    #[test]
    fn windows_reads_documents() {
        let rtf = std::env::temp_dir().join(format!("pounce-content-{}.rtf", std::process::id()));
        std::fs::write(&rtf, br"{\rtf1\ansi Hallo {\b Kwetschge}\par}").unwrap();
        let t = Reader::default().read(rtf.to_str().unwrap(), How::Document("rtf"));
        std::fs::remove_file(&rtf).unwrap();
        assert!(t.as_ref().is_ok_and(|t| t.contains("Kwetschge")), "{t:?}");
    }
}
