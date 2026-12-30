//! What was copied lately: text, pictures and files. Off until the user says how long to keep it. Each entry is a file of its
//! own that only this user can decrypt.

use crate::{
    picture,
    preview::{Body, Look, Why, of_text},
    rank::folded,
    shell::{Com, IconKey, Pixels},
    worker::{Item, Kind},
};
use std::{
    env, fs,
    hash::{DefaultHasher, Hash, Hasher},
    io,
    path::PathBuf,
    ptr, slice,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicUsize, Ordering::SeqCst},
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use windows::{
    Win32::{
        Foundation::{GlobalFree, HANDLE, HGLOBAL, HLOCAL, HWND, LPARAM, LocalFree, WPARAM},
        Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData},
        System::{
            DataExchange::{AddClipboardFormatListener, CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData},
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
            Ole::{CF_DIB, CF_HDROP, CF_UNICODETEXT},
        },
        UI::{
            Shell::{DragQueryFileW, HDROP},
            WindowsAndMessaging::{CreateWindowExW, GetMessageW, HWND_MESSAGE, MSG, PostMessageW, SetTimer, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLIPBOARDUPDATE, WM_TIMER},
        },
    },
    core::{PCWSTR, w},
};

const MOST_ENTRIES: usize = 500;
const MOST_CHARS: usize = 1_000_000;
/// Of a picture as PNG, and of all of them together.
const LARGEST: usize = 40 << 20;
const MOST_BYTES: u64 = 300 << 20;
/// Of a text, for searching.
const SEARCHED: usize = 10_000;
/// Half an hour, 8 hours, 7 days.
pub const CHOICES: [u32; 3] = [30, 480, 10_080];
const WM_PUT: u32 = WM_APP;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Content {
    Text(String),
    Files(Vec<String>),
    /// the PNG is in a file next to it
    Picture(u32, u32),
}

struct Entry {
    /// when it was copied, in milliseconds since 1970; no two are the same
    id: u64,
    content: Content,
    /// tells whether something is copied again
    sum: u64,
    folded: String,
    bytes: u64,
}

struct Store {
    folder: PathBuf,
    /// in minutes; None: off
    keep: Option<u32>,
    /// newest first
    entries: Vec<Entry>,
}

#[derive(Clone)]
pub struct Clips {
    store: Arc<Mutex<Store>>,
    /// of the thread that listens; 0 before it does
    window: Arc<AtomicUsize>,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn sum(b: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    b.hash(&mut h);
    h.finish()
}

/// Encrypts for this user, or decrypts.
fn crypt(data: &[u8], encrypt: bool) -> Option<Vec<u8>> {
    let from = CRYPT_INTEGER_BLOB { cbData: u32::try_from(data.len()).ok()?, pbData: data.as_ptr().cast_mut() };
    let mut to = CRYPT_INTEGER_BLOB::default();
    unsafe {
        if encrypt { CryptProtectData(&from, PCWSTR::null(), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut to) } else { CryptUnprotectData(&from, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut to) }.ok()?;
        let out = slice::from_raw_parts(to.pbData, to.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(to.pbData.cast())));
        Some(out)
    }
}

impl Content {
    fn encode(&self, sum: u64) -> Vec<u8> {
        let (kind, rest) = match self {
            Self::Text(t) => (b't', t.clone()),
            Self::Files(f) => (b'f', f.join("\n")),
            Self::Picture(w, h) => (b'p', format!("{w} {h}")),
        };
        [&[kind], &sum.to_le_bytes()[..], rest.as_bytes()].concat()
    }

    fn decode(b: &[u8]) -> Option<(Self, u64)> {
        let (kind, rest) = b.split_first()?;
        let (sum, rest) = rest.split_first_chunk::<8>()?;
        let rest = str::from_utf8(rest).ok()?;
        let content = match kind {
            b't' => Self::Text(rest.into()),
            b'f' => Self::Files(rest.lines().map(String::from).collect()),
            b'p' => {
                let (w, h) = rest.split_once(' ')?;
                Self::Picture(w.parse().ok()?, h.parse().ok()?)
            }
            _ => return None,
        };
        Some((content, u64::from_le_bytes(*sum)))
    }
}

impl Entry {
    fn new(id: u64, content: Content, sum: u64, bytes: u64) -> Self {
        let folded = match &content {
            Content::Text(t) => folded(&t[..t.char_indices().nth(SEARCHED).map_or(t.len(), |(i, _)| i)]),
            Content::Files(f) => folded(&f.join("\n")),
            Content::Picture(w, h) => format!("bild image picture {w} {h}"),
        };
        Self { id, content, sum, folded, bytes }
    }
}

impl Store {
    fn load(folder: PathBuf) -> Self {
        let keep = fs::read_to_string(folder.join("keep.txt")).ok().and_then(|k| k.trim().parse().ok()).filter(|k| CHOICES.contains(k));
        let mut s = Self { folder, keep, entries: vec![] };
        for id in s.ids() {
            let read = |f: PathBuf| crypt(&fs::read(f).ok()?, false);
            if let Some((content, sum)) = read(s.file(id)).and_then(|b| Content::decode(&b)) {
                let bytes = [s.file(id), s.png(id)].iter().filter_map(|f| f.metadata().ok()).map(|m| m.len()).sum();
                s.entries.push(Entry::new(id, content, sum, bytes));
            }
        }
        s.entries.sort_by_key(|e| std::cmp::Reverse(e.id));
        s.expire(now());
        s
    }

    fn file(&self, id: u64) -> PathBuf {
        self.folder.join(format!("{id}.clip"))
    }

    fn png(&self, id: u64) -> PathBuf {
        self.folder.join(format!("{id}.picture"))
    }

    /// Of all files here, also of those that cannot be read.
    fn ids(&self) -> Vec<u64> {
        let files = fs::read_dir(&self.folder).into_iter().flatten().flatten().map(|f| f.path());
        let mut ids: Vec<u64> = files.filter(|p| p.extension().is_some_and(|e| e == "clip" || e == "picture")).filter_map(|p| p.file_stem()?.to_str()?.parse().ok()).collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    fn remove(&mut self, id: u64) {
        self.entries.retain(|e| e.id != id);
        let _ = (fs::remove_file(self.file(id)), fs::remove_file(self.png(id)));
    }

    /// Removes what is too old or too much. True if anything was.
    fn expire(&mut self, now: u64) -> bool {
        let oldest = self.keep.map_or(u64::MAX, |k| now.saturating_sub(u64::from(k) * 60_000));
        let mut bytes = 0;
        let mut old: Vec<u64> = self.ids().into_iter().filter(|id| *id < oldest).collect();
        old.extend(self.entries.iter().enumerate().filter(|(i, e)| {
            bytes += e.bytes;
            *i >= MOST_ENTRIES || bytes > MOST_BYTES
        }).map(|(_, e)| e.id));
        old.iter().for_each(|id| self.remove(*id));
        !old.is_empty()
    }

    fn new_id(&self) -> u64 {
        now().max(self.entries.first().map_or(0, |e| e.id + 1))
    }

    fn add(&mut self, content: Content, png: &[u8]) -> Option<()> {
        self.keep?;
        let sum = if png.is_empty() { sum(&content.encode(0)) } else { sum(png) };
        if let Some(e) = self.entries.iter().find(|e| e.sum == sum && matches!((&e.content, &content), (Content::Text(_), Content::Text(_)) | (Content::Files(_), Content::Files(_)) | (Content::Picture(..), Content::Picture(..)))) {
            return self.renew(e.id);
        }
        let id = self.new_id();
        let about = crypt(&content.encode(sum), true)?;
        let mut bytes = about.len() as u64;
        fs::create_dir_all(&self.folder).ok()?;
        if !png.is_empty() {
            let png = crypt(png, true)?;
            bytes += png.len() as u64;
            fs::write(self.png(id), png).ok()?;
        }
        if fs::write(self.file(id), about).is_err() {
            self.remove(id); // half of it may be there
            return None;
        }
        self.entries.insert(0, Entry::new(id, content, sum, bytes));
        self.expire(now());
        Some(())
    }

    /// Makes an entry the newest.
    fn renew(&mut self, id: u64) -> Option<()> {
        let at = self.entries.iter().position(|e| e.id == id)?;
        if at == 0 && now() < id + 1000 {
            return Some(());
        }
        let new = self.new_id();
        if self.png(id).exists() {
            fs::rename(self.png(id), self.png(new)).ok()?;
        }
        fs::rename(self.file(id), self.file(new)).ok()?;
        let mut e = self.entries.remove(at);
        e.id = new;
        self.entries.insert(0, e);
        Some(())
    }

    fn keep(&mut self, minutes: Option<u32>) -> io::Result<()> {
        let file = self.folder.join("keep.txt");
        match minutes {
            Some(m) => {
                fs::create_dir_all(&self.folder)?;
                fs::write(file, m.to_string())?;
            }
            None => {
                if let Err(e) = fs::remove_file(file)
                    && e.kind() != io::ErrorKind::NotFound
                {
                    return Err(e);
                }
            }
        }
        self.keep = minutes;
        self.expire(now()); // without a time to keep things, everything goes
        Ok(())
    }

    fn clear(&mut self) {
        self.ids().into_iter().for_each(|id| self.remove(id));
    }
}

fn ago(id: u64, german: bool) -> String {
    let minutes = now().saturating_sub(id) / 60_000;
    let (n, one, many) = match minutes {
        0 => return if german { "gerade eben" } else { "just now" }.into(),
        1..60 => (minutes, ("Minute", "minute"), ("Minuten", "minutes")),
        60..1440 => (minutes / 60, ("Stunde", "hour"), ("Stunden", "hours")),
        _ => (minutes / 1440, ("Tag", "day"), ("Tagen", "days")),
    };
    let unit = if n == 1 { one } else { many };
    if german { format!("vor {n} {}", unit.0) } else { format!("{n} {} ago", unit.1) }
}

impl Clips {
    pub fn load() -> Self {
        Self::from(PathBuf::from(env::var_os("LOCALAPPDATA").unwrap_or_default()).join(r"Pounce\Clipboard"))
    }

    pub fn from(folder: PathBuf) -> Self {
        Self { store: Arc::new(Mutex::new(Store::load(folder))), window: Arc::default() }
    }

    fn store(&self) -> MutexGuard<'_, Store> {
        self.store.lock().unwrap()
    }

    /// Entries with all of `words`, newest first, then what can be set.
    pub fn items(&self, words: &str, german: bool) -> Vec<Item> {
        const TEXT: char = '\u{E8C1}';
        const FILE: char = '\u{E7C3}';
        let mut s = self.store();
        s.expire(now());
        let good = |text: &str| words.split(' ').all(|w| text.contains(w));
        let mut out: Vec<Item> = s
            .entries
            .iter()
            .filter(|e| good(&e.folded))
            .map(|e| {
                let (title, icon) = match &e.content {
                    Content::Text(t) => (t.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("…").chars().take(200).collect(), IconKey::Sign(TEXT)),
                    Content::Files(f) => (f.iter().map(|p| p.rsplit('\\').next().unwrap_or(p)).take(20).collect::<Vec<_>>().join(", "), IconKey::Sign(FILE)),
                    Content::Picture(w, h) => (format!("{} {w} × {h}", if german { "Bild" } else { "Image" }), IconKey::Clip(e.id)),
                };
                let place = match &e.content {
                    Content::Files(f) if f.len() > 1 => format!("{} {}, {}", f.len(), if german { "Dateien" } else { "files" }, ago(e.id, german)),
                    _ => ago(e.id, german),
                };
                Item { title, place, kind: Kind::Clip, icon, target: e.id.to_string() }
            })
            .collect();
        let row = |title: &str, place: &str, sign, target: &str| Item { title: title.into(), place: place.into(), kind: Kind::Keep, icon: IconKey::Sign(sign), target: target.into() };
        let spans = if german { ["30 Minuten", "8 Stunden", "7 Tage"] } else { ["30 minutes", "8 hours", "7 days"] };
        let note = match (s.keep, german) {
            (None, true) => "Schaltet den Verlauf ein. Als privat Markiertes, etwa Passwörter, wird ausgelassen",
            (None, false) => "Turns the history on. What is marked as private, such as passwords, is left out",
            _ => "",
        };
        let mut rows: Vec<Item> = CHOICES
            .iter()
            .zip(spans)
            .filter(|(m, _)| s.keep != Some(**m))
            .map(|(m, span)| row(&if german { format!("Kopiertes {span} behalten") } else { format!("Keep what I copy for {span}") }, note, '\u{E823}', &m.to_string()))
            .collect();
        if s.keep.is_some() {
            rows.push(row(if german { "Verlauf löschen" } else { "Clear history" }, "", '\u{E74D}', "clear"));
            rows.push(row(if german { "Verlauf ausschalten und löschen" } else { "Turn off and clear history" }, "", '\u{E711}', "off"));
        }
        // while it is off nothing else is there to find
        out.extend(rows.into_iter().filter(|r| s.keep.is_none() || good(&folded(&r.title))));
        out
    }

    /// Does what an item of the kind `Keep` offers.
    pub fn set(&self, target: &str) -> io::Result<()> {
        let mut s = self.store();
        match target {
            "clear" => s.clear(),
            "off" => s.keep(None)?,
            minutes => s.keep(minutes.parse().ok().filter(|m| CHOICES.contains(m)))?,
        }
        Ok(())
    }

    pub fn remove(&self, id: &str) {
        if let Ok(id) = id.parse() {
            self.store().remove(id);
        }
    }

    fn picture(&self, id: u64) -> Option<Vec<u8>> {
        let file = self.store().png(id);
        crypt(&fs::read(file).ok()?, false)
    }

    pub fn thumbnail(&self, _: &Com, id: u64, size: i32) -> Option<Pixels> {
        let size = size.unsigned_abs();
        picture::fitted(&self.picture(id)?, (size, size)).ok()
    }

    /// For the preview.
    pub fn look(&self, _: &Com, id: u64, room: (u32, u32)) -> Look {
        let content = self.store().entries.iter().find(|e| e.id == id).map(|e| e.content.clone());
        let mut l = match content {
            Some(Content::Text(t)) => of_text(t),
            Some(Content::Files(f)) => Look::new(Body::Names(f.join("\n"))),
            Some(Content::Picture(w, h)) => {
                let p = self.picture(id).and_then(|p| picture::fitted(&p, room).ok());
                Look { facts: vec![format!("{w} × {h}")], ..Look::new(p.map_or(Body::Nothing(Why::Unreadable), Body::Picture)) }
            }
            None => Look::new(Body::Nothing(Why::Unreadable)),
        };
        l.facts.push(crate::preview::date((id + 11_644_473_600_000) * 10_000));
        l
    }

    #[cfg(test)]
    pub fn fill(&self, text: &str, dib: &[u8]) {
        let (png, w, h) = picture::png_of_dib(dib).unwrap();
        let mut s = self.store();
        s.add(Content::Files(vec![r"C:\Fotos\Urlaub.jpg".into(), r"C:\Fotos\Hund.jpg".into()]), b"").unwrap();
        s.add(Content::Picture(w, h), &png).unwrap();
        s.add(Content::Text(text.into()), b"").unwrap();
    }

    /// Puts an entry on the clipboard. The thread of `watch` does it.
    pub fn copy(&self, id: &str) {
        if let (Ok(id), window @ 1..) = (id.parse::<u64>(), self.window.load(SeqCst)) {
            let _ = unsafe { PostMessageW(Some(HWND(window as *mut _)), WM_PUT, WPARAM(id as usize), LPARAM(0)) };
        }
    }

    /// Follows the clipboard from now on. `tell` is called on another thread when entries have changed.
    pub fn watch(&self, tell: impl Fn() + Send + 'static) {
        const EXPIRE: u32 = 20_000;
        let me = self.clone();
        thread::spawn(move || unsafe {
            let _com = Com::new();
            let Ok(window) = CreateWindowExW(WINDOW_EX_STYLE(0), w!("Static"), PCWSTR::null(), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None) else { return };
            if AddClipboardFormatListener(window).is_err() {
                return;
            }
            SetTimer(Some(window), 1, EXPIRE, None);
            me.window.store(window.0 as usize, SeqCst);
            let mut own = 0; // state of the clipboard after the last `put`
            let mut m = MSG::default();
            while GetMessageW(&mut m, None, 0, 0).0 > 0 {
                let changed = match m.message {
                    WM_CLIPBOARDUPDATE if me.store().keep.is_some() && GetClipboardSequenceNumber() != own => take(window).is_some_and(|(c, png)| me.store().add(c, &png).is_some()),
                    WM_TIMER => me.store().expire(now()),
                    WM_PUT => {
                        let id = m.wParam.0 as u64;
                        let content = me.store().entries.iter().find(|e| e.id == id).map(|e| e.content.clone());
                        let done = content.is_some_and(|c| put(window, &c, &me.picture(id).unwrap_or_default()));
                        if done {
                            own = GetClipboardSequenceNumber();
                            me.store().renew(id);
                        }
                        done
                    }
                    _ => false,
                };
                if changed {
                    tell();
                }
            }
        });
    }
}

/// Another program may be using the clipboard just now.
fn open(window: HWND) -> bool {
    (0..20).any(|i| {
        if i > 0 {
            thread::sleep(Duration::from_millis(15));
        }
        unsafe { OpenClipboard(Some(window)) }.is_ok()
    })
}

fn format(name: PCWSTR) -> u32 {
    unsafe { RegisterClipboardFormatW(name) }
}

/// The clipboard has to be open for these.
unsafe fn bytes(format: u32, most: usize) -> Option<Vec<u8>> {
    unsafe {
        let memory = HGLOBAL(GetClipboardData(format).ok()?.0);
        let size = GlobalSize(memory);
        let p: *const u8 = GlobalLock(memory).cast();
        if p.is_null() {
            return None;
        }
        let out = (size <= most).then(|| slice::from_raw_parts(p, size).to_vec());
        let _ = GlobalUnlock(memory);
        out
    }
}

unsafe fn give(format: u32, data: &[u8]) -> bool {
    unsafe {
        let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, data.len().max(1)) else { return false };
        let p = GlobalLock(memory);
        if !p.is_null() {
            ptr::copy_nonoverlapping(data.as_ptr(), p.cast(), data.len());
            let _ = GlobalUnlock(memory);
        }
        // the clipboard owns the memory once it has taken it
        let done = !p.is_null() && SetClipboardData(format, Some(HANDLE(memory.0))).is_ok();
        if !done {
            let _ = GlobalFree(Some(memory));
        }
        done
    }
}

/// Password managers and others say so when something is not to be kept.
unsafe fn is_private() -> bool {
    unsafe {
        let there = |name| IsClipboardFormatAvailable(format(name)).is_ok();
        let allowed = w!("CanIncludeInClipboardHistory");
        there(w!("ExcludeClipboardContentFromMonitorProcessing"))
            || there(w!("Clipboard Viewer Ignore"))
            // a number, 0 for no; when it cannot be read, better not
            || (there(allowed) && bytes(format(allowed), 64).is_none_or(|b| b.iter().take(4).all(|b| *b == 0)))
    }
}

enum Taken {
    Done(Content),
    Png(Vec<u8>),
    Dib(Vec<u8>),
}

/// What is on the clipboard, with the PNG of a picture. None if there is nothing to keep.
fn take(window: HWND) -> Option<(Content, Vec<u8>)> {
    const LARGEST_DIB: usize = 260 << 20;
    if !open(window) {
        return None;
    }
    let taken = unsafe {
        let taken = if is_private() { None } else { read() };
        let _ = CloseClipboard();
        taken
    };
    // slow work comes after, as nobody else can use the clipboard while it is open
    unsafe fn read() -> Option<Taken> {
        unsafe {
            let there = |f: u32| IsClipboardFormatAvailable(f).is_ok();
            if there(CF_HDROP.0.into()) {
                let drop = HDROP(GetClipboardData(CF_HDROP.0.into()).ok()?.0);
                let files = (0..DragQueryFileW(drop, u32::MAX, None)).map(|i| {
                    let mut name = vec![0; DragQueryFileW(drop, i, None) as usize + 1];
                    let n = DragQueryFileW(drop, i, Some(&mut name)) as usize;
                    String::from_utf16_lossy(&name[..n])
                });
                let files: Vec<String> = files.filter(|f| !f.is_empty()).collect();
                return (!files.is_empty()).then_some(Taken::Done(Content::Files(files)));
            }
            if there(CF_UNICODETEXT.0.into()) {
                let b = bytes(CF_UNICODETEXT.0.into(), 2 * MOST_CHARS + 2)?;
                let units: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|u| *u != 0).collect();
                let text = String::from_utf16_lossy(&units);
                return (!text.trim().is_empty()).then_some(Taken::Done(Content::Text(text)));
            }
            let png = format(w!("PNG"));
            if there(png)
                && let Some(b) = bytes(png, LARGEST)
            {
                return Some(Taken::Png(b));
            }
            there(CF_DIB.0.into()).then(|| bytes(CF_DIB.0.into(), LARGEST_DIB))?.map(Taken::Dib)
        }
    }
    match taken? {
        Taken::Done(c) => Some((c, vec![])),
        Taken::Png(p) => picture::size(&p).ok().map(|(w, h)| (Content::Picture(w, h), p)),
        Taken::Dib(d) => picture::png_of_dib(&d).ok().filter(|(p, ..)| p.len() <= LARGEST).map(|(p, w, h)| (Content::Picture(w, h), p)),
    }
}

fn put(window: HWND, content: &Content, png: &[u8]) -> bool {
    let wide = |s: &str| s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
    let formats: Vec<(u32, Vec<u8>)> = match content {
        Content::Text(t) => vec![(CF_UNICODETEXT.0.into(), wide(t))],
        Content::Files(files) => {
            // DROPFILES: where the names begin, a point, a flag, and that they are UTF-16
            let mut b: Vec<u8> = [20, 0, 0, 0, 1u32].iter().flat_map(|n| n.to_le_bytes()).collect();
            files.iter().for_each(|f| b.extend(wide(f)));
            b.extend([0, 0]);
            const COPY: u32 = 1; // even if they were cut
            vec![(CF_HDROP.0.into(), b), (format(w!("Preferred DropEffect")), COPY.to_le_bytes().to_vec())]
        }
        Content::Picture(..) => {
            let Ok(dib) = picture::dib_of(png) else { return false };
            vec![(format(w!("PNG")), png.to_vec()), (CF_DIB.0.into(), dib)]
        }
    };
    if !open(window) {
        return false;
    }
    unsafe {
        let _ = EmptyClipboard();
        let done = formats.iter().all(|(f, b)| give(*f, b));
        let _ = CloseClipboard();
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{process::Command, time::Instant};
    use windows::Win32::UI::WindowsAndMessaging::{PM_REMOVE, PeekMessageW};
    use windows::Win32::System::{
        DataExchange::EnumClipboardFormats,
        StationsAndDesktops::{CreateDesktopW, CreateWindowStationW, DESKTOP_CONTROL_FLAGS, GetProcessWindowStation, GetUserObjectInformationW, SetProcessWindowStation, SetThreadDesktop, UOI_NAME},
    };

    struct Folder(PathBuf);
    impl Folder {
        fn new(name: &str) -> Self {
            Self(env::temp_dir().join(format!("test-pounce-{name}-{}", std::process::id())))
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn text(s: &str) -> Content {
        Content::Text(s.into())
    }

    fn contents(s: &Store) -> Vec<Content> {
        s.entries.iter().map(|e| e.content.clone()).collect()
    }

    #[test]
    fn entries_are_kept_encrypted_and_only_for_so_long() {
        let f = Folder::new("clips");
        let mut s = Store::load(f.0.clone());
        assert!(s.add(text("too early"), b"").is_none() && !f.0.exists(), "off at first");
        s.keep(Some(30)).unwrap();
        s.add(text("Geheim-1"), b"").unwrap();
        s.add(Content::Files(vec![r"C:\ä.txt".into(), r"C:\b".into()]), b"").unwrap();
        s.add(Content::Picture(3, 4), b"some png").unwrap();
        s.add(text("Geheim-1"), b"").unwrap();
        let want = [text("Geheim-1"), Content::Picture(3, 4), Content::Files(vec![r"C:\ä.txt".into(), r"C:\b".into()])];
        assert_eq!(contents(&s), want, "copied again: moved up, not doubled");
        for file in fs::read_dir(&f.0).unwrap().flatten() {
            let b = fs::read(file.path()).unwrap();
            assert!(!b.windows(6).any(|w| w == b"Geheim") && !b.windows(8).any(|w| w == b"some png"));
        }
        let again = Store::load(f.0.clone());
        assert_eq!((contents(&again), again.keep), (want.to_vec(), Some(30)));
        let clips = Clips::from(f.0.clone());
        assert_eq!(clips.picture(again.entries[1].id).unwrap(), b"some png");

        assert!(!s.expire(now() + 29 * 60_000));
        assert!(s.expire(now() + 31 * 60_000) && s.entries.is_empty());
        assert_eq!(fs::read_dir(&f.0).unwrap().count(), 1, "only the setting is left");
        s.add(text("x"), b"").unwrap();
        s.keep(None).unwrap();
        assert_eq!((s.entries.len(), fs::read_dir(&f.0).unwrap().count()), (0, 0));
        assert_eq!(Store::load(f.0.clone()).keep, None);
    }

    #[test]
    fn there_is_an_end_to_what_is_kept() {
        let f = Folder::new("many");
        let mut s = Store::load(f.0.clone());
        s.keep(Some(480)).unwrap();
        for i in 0..MOST_ENTRIES + 3 {
            s.add(text(&i.to_string()), b"").unwrap();
        }
        assert_eq!((s.entries.len(), s.ids().len()), (MOST_ENTRIES, MOST_ENTRIES));
        assert_eq!(s.entries[0].content, text(&(MOST_ENTRIES + 2).to_string()));
        s.entries[1].bytes = MOST_BYTES;
        s.expire(now());
        assert_eq!(s.entries.len(), 1);
    }

    #[test]
    fn entries_are_found_and_the_rest_can_be_set() {
        let f = Folder::new("items");
        let c = Clips::from(f.0.clone());
        let titles = |w: &str| c.items(w, true).into_iter().map(|i| i.title).collect::<Vec<_>>();
        assert_eq!(titles(""), ["Kopiertes 30 Minuten behalten", "Kopiertes 8 Stunden behalten", "Kopiertes 7 Tage behalten"]);
        assert!(c.set("5").is_err() || c.store().keep.is_none(), "not a choice");
        c.set("480").unwrap();
        c.store().add(text("\n  Grüße an alle\nzweite Zeile"), b"").unwrap();
        c.store().add(Content::Files(vec![r"C:\x\a.txt".into(), r"C:\x\b.txt".into()]), b"").unwrap();
        assert_eq!(titles("")[..2], ["a.txt, b.txt", "Grüße an alle"]);
        assert_eq!(titles("")[2..], ["Kopiertes 30 Minuten behalten", "Kopiertes 7 Tage behalten", "Verlauf löschen", "Verlauf ausschalten und löschen"]);
        assert_eq!(titles("zeile zweite"), ["Grüße an alle"]);
        assert_eq!(c.items("a.txt", true)[0].place, "2 Dateien, gerade eben");
        let id = c.items("zeile", true)[0].target.clone();
        c.remove(&id);
        assert_eq!(titles("zeile"), [""; 0]);
        c.set("clear").unwrap();
        assert_eq!(titles("").len(), 4);
        c.set("off").unwrap();
        assert_eq!(titles("").len(), 3);
        assert_eq!((ago(now() - 3_700_000, true), ago(now() - 200_000_000, false)), ("vor 1 Stunde".into(), "2 days ago".into()));
    }

    /// Puts back the text that was on the clipboard.
    struct Before(HWND, Option<Vec<u8>>);
    impl Before {
        fn save(window: HWND) -> Self {
            // text and what Windows makes of it: CF_TEXT, CF_OEMTEXT, CF_UNICODETEXT, CF_LOCALE
            const TEXTS: [u32; 4] = [1, 7, 13, 16];
            assert!(open(window));
            unsafe {
                let mut f = 0;
                while { f = EnumClipboardFormats(f); f != 0 } {
                    assert!(TEXTS.contains(&f), "there is something that could not be put back");
                }
                let text = bytes(13, usize::MAX);
                CloseClipboard().unwrap();
                Self(window, text)
            }
        }
    }
    impl Drop for Before {
        fn drop(&mut self) {
            if open(self.0) {
                unsafe {
                    let _ = EmptyClipboard();
                    if let Some(t) = &self.1 {
                        give(13, t);
                    }
                    let _ = CloseClipboard();
                }
            }
        }
    }

    const ALONE: &str = "POUNCE_OWN_CLIPBOARD";

    /// The real clipboard is not touched: each window station has one of its own, and a process can move to a new one.
    #[test]
    fn copying_is_noticed_and_undone() {
        let out = Command::new(env::current_exe().unwrap()).args(["--ignored", "--exact", "clip::tests::in_a_station_of_its_own", "--nocapture"]).env(ALONE, "1").output().unwrap();
        assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"), "{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    #[ignore = "run by copying_is_noticed_and_undone, in a process of its own"]
    fn in_a_station_of_its_own() {
        if env::var_os(ALONE).is_none() {
            return;
        }
        const ALL: u32 = 0x1000_0000;
        let window = unsafe {
            let station = CreateWindowStationW(PCWSTR::null(), 0, ALL, None).unwrap();
            SetProcessWindowStation(station).unwrap();
            SetThreadDesktop(CreateDesktopW(w!("test"), PCWSTR::null(), None, DESKTOP_CONTROL_FLAGS(0), ALL, None).unwrap()).unwrap();
            let (mut name, mut size) = ([0u16; 100], 0);
            GetUserObjectInformationW(HANDLE(station.0), UOI_NAME, Some(name.as_mut_ptr().cast()), 200, Some(&mut size)).unwrap();
            assert!(GetProcessWindowStation().unwrap() == station && String::from_utf16_lossy(&name).starts_with("Service-"), "not that of the user");
            CreateWindowExW(WINDOW_EX_STYLE(0), w!("Static"), PCWSTR::null(), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None).unwrap()
        };
        thread::spawn(|| {
            thread::sleep(Duration::from_secs(40));
            eprintln!("stuck");
            std::process::exit(1);
        });
        let _com = Com::new();
        // programs in the background may share this one
        let _before = Before::save(window);
        let f = Folder::new("own");
        let c = Clips::from(f.0.clone());
        c.watch(|| {});
        // whoever copies next waits until the owner of the last copy has heard of it
        let pump = || unsafe {
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {}
        };
        let wait = |what: &str, done: &dyn Fn() -> bool| {
            let start = Instant::now();
            while !done() {
                assert!(start.elapsed() < Duration::from_secs(5), "{what}: {:?}", contents(&c.store()));
                pump();
                thread::sleep(Duration::from_millis(5));
            }
        };
        wait("listening", &|| c.window.load(SeqCst) != 0);
        // as another program would copy
        let copy = |formats: &[(u32, Vec<u8>)]| unsafe {
            assert!(open(window));
            EmptyClipboard().unwrap();
            assert!(formats.iter().all(|(f, b)| give(*f, b)));
            CloseClipboard().unwrap();
        };
        let words = |s: &str| (u32::from(CF_UNICODETEXT.0), s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect::<Vec<u8>>());
        let newest = || contents(&c.store()).first().cloned();
        let settle = || (0..25).for_each(|_| {
            pump();
            thread::sleep(Duration::from_millis(10));
        });

        copy(&[words("while off")]);
        settle();
        assert_eq!(newest(), None);
        c.set("30").unwrap();
        copy(&[words("first ü")]);
        wait("text", &|| newest() == Some(text("first ü")));
        for (mark, value) in [(w!("ExcludeClipboardContentFromMonitorProcessing"), 0u32), (w!("Clipboard Viewer Ignore"), 1), (w!("CanIncludeInClipboardHistory"), 0)] {
            copy(&[words("password"), (format(mark), value.to_le_bytes().to_vec())]);
            settle();
            assert_eq!(contents(&c.store()), [text("first ü")], "private");
        }
        copy(&[words("allowed"), (format(w!("CanIncludeInClipboardHistory")), 1u32.to_le_bytes().to_vec())]);
        wait("allowed text", &|| newest() == Some(text("allowed")));
        let files = Content::Files(vec![r"C:\Windows\explorer.exe".into(), r"C:\ä b".into()]);
        assert!(put(window, &files, b""));
        wait("files", &|| newest() == Some(files.clone()));
        copy(&[(CF_DIB.0.into(), picture::tests::a_dib())]);
        wait("a picture", &|| newest() == Some(Content::Picture(2, 2)));
        assert_eq!(c.store().entries.len(), 4);

        // back to the clipboard, each kind
        let back = |at: usize| {
            let (id, content) = { let s = c.store(); (s.entries[at].id, s.entries[at].content.clone()) };
            let before = unsafe { GetClipboardSequenceNumber() };
            // messages only reach windows on the same desktop, which new threads share
            let c1 = c.clone();
            thread::spawn(move || c1.copy(&id.to_string())).join().unwrap();
            wait("copying back", &|| unsafe { GetClipboardSequenceNumber() } != before && newest() == Some(content.clone()));
            settle();
            assert_eq!(c.store().entries.len(), 4, "nothing doubled");
            let (got, png) = take(window).unwrap();
            assert_eq!(got, content);
            png
        };
        back(3);
        back(2);
        let png = back(2);
        assert_eq!(picture::fitted(&png, (9, 9)).unwrap().data[..4], [255, 0, 0, 255]);
        assert!(unsafe { IsClipboardFormatAvailable(CF_DIB.0.into()) }.is_ok(), "for programs that know no PNG");
        let id = c.store().entries[0].id; // `look` needs the store too
        let room = c.look(&Com::new(), id, (100, 100));
        assert!(matches!(room.body, Body::Picture(_)) && room.facts[0] == "2 × 2");
        c.set("off").unwrap();
        copy(&[words("off again")]);
        settle();
        assert_eq!(newest(), None);
    }
}
