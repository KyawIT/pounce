//! Finds the files worth reading, reads them when the PC has nothing better to do, and follows changes.

use crate::{
    end,
    store::{State, Store},
    text::{How, MOST, Reader, how},
};
use rusqlite::Result;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    env,
    fs::{self, OpenOptions},
    os::windows::{fs::{MetadataExt, OpenOptionsExt}, io::AsRawHandle},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
        mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel},
    },
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{FILETIME, HANDLE},
        Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, GetDriveTypeW, GetLogicalDrives, ReadDirectoryChangesW,
        },
        System::{
            Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS},
            Threading::{GetCurrentProcess, GetProcessTimes, GetSystemTimes},
        },
        UI::Shell::{QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState},
    },
    core::HSTRING,
};

const HIDDEN: u32 = 2;
const SYSTEM: u32 = 4;
/// Reading would download it.
const ONLINE: u32 = 0x1000 | 0x4_0000 | 0x40_0000;
const LARGEST_DOCUMENT: u64 = 200 << 20;
const LARGEST_PICTURE: u64 = 100 << 20;
/// Logs and data this large say little by their beginning.
const LARGEST_PLAIN: u64 = 50 << 20;
/// Changes are left to settle, as programs often write a file several times.
const SETTLE: Duration = Duration::from_secs(2);
const LOOK_AGAIN: Duration = Duration::from_secs(24 * 3600);
/// After changes were missed, which can happen again soon.
const LOOK_AGAIN_SOON: Duration = Duration::from_secs(600);
const SAVE: Duration = Duration::from_secs(3);
/// Changed files after which tidying is worth its time.
const UNTIDY: u32 = 5000;
/// A file or page that takes longer than this has got its reader stuck, in seconds.
const STUCK: u64 = 60;
/// How often a file or page is tried that this program ended with. More than once, as it also ends whenever Pounce does.
const TRIES: u32 = 3;
/// Facts in the index: what is being read, and the beginning of those that count what this program ended with.
const TRYING: &str = "trying";
const ENDED: &str = "ended|";

/// Folders with nothing written by people, wherever they are.
const NEVER: [&str; 8] = ["node_modules", "__pycache__", "site-packages", "appdata", "steamapps", "system volume information", "windowsapps", "bower_components"];
/// The same at the top of the system drive.
const NEVER_ON_SYSTEM_DRIVE: [&str; 7] = ["windows", "windows.old", "program files", "program files (x86)", "programdata", "recovery", "perflogs"];

/// Where to look.
#[derive(Clone, Debug)]
pub struct Places {
    /// such as `C:\`
    pub roots: Vec<PathBuf>,
    /// profile of this user; those of others are left alone
    pub home: PathBuf,
}

impl Places {
    pub fn of_this_pc() -> Self {
        const FIXED: u32 = 3;
        let drives = unsafe { GetLogicalDrives() };
        let roots = (0..26u8).filter(|i| drives >> i & 1 == 1).map(|i| format!("{}:\\", char::from(b'A' + i))).filter(|r| unsafe { GetDriveTypeW(&HSTRING::from(r)) } == FIXED);
        Self { roots: roots.map(PathBuf::from).collect(), home: env::var_os("USERPROFILE").unwrap_or_default().into() }
    }

    /// Judges a folder by its name and place.
    fn skips(&self, folder: &Path) -> bool {
        let Some(name) = folder.file_name().map(|n| n.to_string_lossy().to_lowercase()) else { return false };
        if name.starts_with(['.', '$']) || NEVER.contains(&name.as_str()) {
            return true;
        }
        let Some(parent) = folder.parent() else { return false };
        let same = |a: &Path, b: &Path| a.as_os_str().eq_ignore_ascii_case(b.as_os_str());
        let on_system_drive = self.home.ancestors().last().is_some_and(|r| same(r, parent));
        (on_system_drive && NEVER_ON_SYSTEM_DRIVE.contains(&name.as_str())) || (self.home.parent().is_some_and(|p| same(p, parent)) && !same(&self.home, folder))
    }

    /// Whether a file of this name could be in the index, going by the folders above it.
    fn covers(&self, path: &Path) -> bool {
        !path.ancestors().skip(1).any(|a| self.skips(a) || is_generated(a) || fs::symlink_metadata(a).is_ok_and(|m| a.parent().is_some() && unwanted_folder(&m)))
    }
}

/// Folders filled by programs carry one of these: build results and Python installations.
fn is_generated(folder: &Path) -> bool {
    ["CACHEDIR.TAG", "pyvenv.cfg", "conda-meta"].iter().any(|n| folder.join(n).exists())
}

fn unwanted_folder(m: &fs::Metadata) -> bool {
    m.file_type().is_symlink() || m.file_attributes() & (HIDDEN | SYSTEM) != 0
}

/// None for files that are not read.
fn worth(name: &str, m: &fs::Metadata, reader: &Reader) -> Option<(How, State)> {
    let h = how(name).filter(|h| reader.can(*h))?;
    let largest = match h {
        How::Plain => LARGEST_PLAIN,
        How::Document(_) => LARGEST_DOCUMENT,
        How::Picture(_) => LARGEST_PICTURE,
    };
    let good = m.is_file() && m.len() > 0 && m.len() <= largest && m.file_attributes() & (HIDDEN | SYSTEM | ONLINE) == 0;
    good.then(|| (h, State { size: m.len(), time: m.last_write_time() }))
}

type Files = HashMap<String, (How, State)>;

/// All files worth reading below a folder.
fn walk(places: &Places, reader: &Reader, from: &Path, into: &mut Files, pause: &mut dyn FnMut()) {
    let mut folders = vec![from.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let Ok(list) = fs::read_dir(&folder) else { continue };
        let list: Vec<_> = list.flatten().collect();
        if list.iter().any(|e| ["CACHEDIR.TAG", "pyvenv.cfg", "conda-meta"].iter().any(|n| e.file_name() == *n)) {
            continue;
        }
        for e in list {
            let Ok(m) = e.metadata() else { continue };
            let path = e.path();
            if m.is_dir() {
                if !unwanted_folder(&m) && !places.skips(&path) {
                    folders.push(path);
                }
            } else if let (Some(w), Some(p)) = (worth(&e.file_name().to_string_lossy(), &m, reader), path.to_str()) {
                into.insert(p.into(), w);
            }
        }
        pause();
    }
}

pub enum Change {
    At(PathBuf),
    /// too many at once to tell
    Missed,
}

/// Reports changes below `root` until the program ends.
fn watch(root: PathBuf, tell: Sender<Change>) {
    thread::spawn(move || {
        let Ok(folder) = OpenOptions::new().access_mode(FILE_LIST_DIRECTORY.0).share_mode(7).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(&root) else { return };
        let mut buffer = vec![0u32; 16 * 1024]; // aligned as Windows wants it, and no larger than it allows for network drives
        let wanted = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_SIZE;
        loop {
            let mut n = 0;
            if unsafe { ReadDirectoryChangesW(HANDLE(folder.as_raw_handle()), buffer.as_mut_ptr().cast(), (buffer.len() * 4) as u32, true, wanted, Some(&mut n), None, None) }.is_err() {
                return; // the drive is gone
            }
            if n == 0 && tell.send(Change::Missed).is_err() {
                return;
            }
            let mut at = 0;
            if n == 0 {
                continue;
            }
            loop {
                let (next, len) = (buffer[at] as usize, buffer[at + 2] as usize);
                let name: Vec<u16> = buffer[at + 3..].iter().flat_map(|w| [*w as u16, (*w >> 16) as u16]).take(len / 2).collect();
                if tell.send(Change::At(root.join(String::from_utf16_lossy(&name)))).is_err() {
                    return;
                }
                if next == 0 {
                    break;
                }
                at += next / 4;
            }
        }
    });
}

/// Waits while the PC is busy with other things, saves power or shows a game or a presentation.
#[derive(Default)]
struct Manners {
    /// when it was looked at, and the times then: idle, all, own
    last: Option<(Instant, [u64; 3])>,
}

impl Manners {
    const EVERY: Duration = Duration::from_millis(500);
    /// of all processors, in percent
    const BUSY: u64 = 40;

    fn times() -> Option<[u64; 3]> {
        let mut t = [FILETIME::default(); 7];
        let [idle, kernel, user, a, b, own1, own2] = &mut t;
        unsafe {
            GetSystemTimes(Some(idle), Some(kernel), Some(user)).ok()?;
            GetProcessTimes(GetCurrentProcess(), a, b, own1, own2).ok()?;
        }
        let n = t.map(|t| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime));
        // the time of the kernel includes being idle
        Some([n[0], n[1] + n[2], n[5] + n[6]])
    }

    fn unwelcome() -> bool {
        let mut power = SYSTEM_POWER_STATUS::default();
        let saving = unsafe { GetSystemPowerStatus(&mut power) }.is_ok() && power.SystemStatusFlag == 1;
        saving || unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN || s == QUNS_PRESENTATION_MODE)
    }

    fn wait(&mut self) {
        let now = Instant::now();
        if self.last.is_some_and(|(t, _)| now - t < Self::EVERY) {
            return;
        }
        loop {
            let (before, now) = (self.last.map(|l| l.1), Self::times());
            self.last = now.map(|t| (Instant::now(), t));
            let busy = before.zip(now).is_some_and(|(a, b)| {
                let [idle, all, own] = [0, 1, 2].map(|i| b[i].saturating_sub(a[i]));
                all.saturating_sub(idle + own) * 100 > all * Self::BUSY
            });
            if !busy && !Self::unwelcome() {
                return;
            }
            thread::sleep(Duration::from_secs(2));
        }
    }
}

pub struct Crawler {
    store: Store,
    places: Places,
    reader: Reader,
    manners: Manners,
    polite: bool,
    changes: Receiver<Change>,
    /// seconds since `started` at which reading a file began, 0 when none is being read
    reading: Arc<AtomicU64>,
    started: Instant,
    saved: Instant,
    changed: u32,
    /// pictures and scans, by time; they are read when there is nothing else to do
    later: BTreeSet<(u64, String)>,
    /// what this program has ended with before, and how often: "<page>|<path>"
    ended: HashMap<String, u32>,
}

impl Crawler {
    /// Unless `polite`, it never waits for the PC to have time.
    pub fn new(store: Store, places: Places, polite: bool) -> Self {
        let (tell, changes) = channel();
        // before looking around, so that nothing falls in between
        for r in &places.roots {
            watch(r.clone(), tell.clone());
        }
        let now = Instant::now();
        let ended = Self::ended(&store).unwrap_or_default();
        Self { store, places, reader: Reader::default(), manners: Manners::default(), polite, changes, reading: Arc::default(), started: now, saved: now, changed: 0, later: BTreeSet::new(), ended }
    }

    /// Counts what the last run ended with, and tells of all such cases.
    fn ended(store: &Store) -> Result<HashMap<String, u32>> {
        let count = |(name, n): (String, String)| Some((name.strip_prefix(ENDED)?.to_string(), n.parse().ok()?));
        let mut all: HashMap<_, _> = store.facts(ENDED)?.into_iter().filter_map(count).collect();
        if let Some(what) = store.fact(TRYING) {
            let n = all.entry(what.clone()).or_insert(0);
            *n += 1;
            store.begin()?;
            store.set_fact(&format!("{ENDED}{what}"), &n.to_string())?;
            store.drop_fact(TRYING)?;
            store.commit()?;
        }
        Ok(all)
    }

    /// Ends the program when a file cannot be got through; after some more tries, that one is left out.
    pub fn end_when_stuck(&self) {
        let (reading, started) = (self.reading.clone(), self.started);
        thread::spawn(move || {
            loop {
                thread::sleep(Duration::from_secs(5));
                let since = reading.load(Relaxed);
                if since != 0 && started.elapsed().as_secs() > since + STUCK {
                    end(3); // what is stuck could also keep a normal end from happening
                }
            }
        });
    }

    fn wait(&mut self) {
        if self.polite {
            self.manners.wait();
        }
    }

    /// Notes what is about to be read, in case that ends this program. False when that has happened too often.
    fn starts(&mut self, path: &str, page: u32) -> Result<bool> {
        let what = format!("{page}|{path}");
        if self.ended.get(&what).is_some_and(|n| *n >= TRIES) {
            return Ok(false);
        }
        self.store.begin()?;
        self.store.set_fact(TRYING, &what)?;
        self.store.commit()?;
        self.reading.store(self.started.elapsed().as_secs().max(1), Relaxed);
        Ok(true)
    }

    fn read(&mut self, path: &str, how: How, state: State) -> Result<()> {
        if matches!(how, How::Picture(_)) {
            self.later.insert((state.time, path.into()));
            return Ok(());
        }
        self.wait();
        let good = how == How::Plain || self.starts(path, 0)?;
        let text = if good { self.reader.read(path, how) } else { Ok(String::new()) };
        self.reading.store(0, Relaxed);
        match text {
            Ok(t) if good && self.reader.is_scan(how, &t) => {
                self.later.insert((state.time, path.into()));
                self.store.begin()?;
                self.store.put(path, state.unfinished(), &t)?;
                self.done()
            }
            Ok(t) => self.keep(path, state, &t),
            Err(_) => self.leave(path),
        }
    }

    fn keep(&mut self, path: &str, state: State, text: &str) -> Result<()> {
        self.store.begin()?;
        self.store.put(path, state, text)?;
        self.over(path)
    }

    /// For a file that is locked or of a kind that Windows cannot decode yet; it is tried again with the next change or look around.
    fn leave(&mut self, path: &str) -> Result<()> {
        self.store.begin()?;
        self.store.remove(path)?;
        self.over(path)
    }

    /// Nothing more is to be read of this file.
    fn over(&mut self, path: &str) -> Result<()> {
        let of_this = |what: &String| what.split_once('|').is_some_and(|w| w.1 == path);
        for (what, _) in self.ended.extract_if(|what, _| of_this(what)) {
            self.store.drop_fact(&format!("{ENDED}{what}"))?;
        }
        self.done()
    }

    fn done(&mut self) -> Result<()> {
        self.store.drop_fact(TRYING)?;
        self.changed += 1;
        if self.saved.elapsed() > SAVE {
            self.save()?;
        }
        Ok(())
    }

    /// Reads the newest of the pictures and scans.
    fn read_later(&mut self) -> Result<()> {
        if let Some((_, path)) = self.later.pop_last() {
            self.look_through(path)?;
        }
        if self.later.is_empty() {
            self.tell_left(0)?;
            self.save()?;
            self.tidy()?;
        } else if self.later.len().is_multiple_of(50) {
            self.tell_left(0)?;
        }
        Ok(())
    }

    /// Reads all pages of a picture or a scan.
    fn look_through(&mut self, path: String) -> Result<()> {
        let name = Path::new(&path).file_name().unwrap_or_default().to_string_lossy();
        // it may have waited for hours
        let Some((how, state)) = fs::symlink_metadata(&path).ok().and_then(|m| worth(&name, &m, &self.reader)) else { return self.forget(&path) };
        if self.store.state(&path)? == Some(state) {
            return Ok(());
        }
        let mut text = String::new();
        let (mut page, mut pages) = (0, 1);
        while page < pages && text.len() < MOST {
            self.wait();
            if self.starts(&path, page)? {
                if page == 0 {
                    text = self.reader.read(&path, how).unwrap_or_default();
                }
                let seen = self.reader.page(&path, how, page);
                self.reading.store(0, Relaxed);
                let Ok((t, n)) = seen else { return self.leave(&path) };
                text = text + "\n" + &t;
                pages = n;
            }
            page += 1;
        }
        self.keep(&path, state, text.trim())
    }

    /// `rest` are those besides pictures and scans.
    fn tell_left(&mut self, rest: usize) -> Result<()> {
        self.store.begin()?;
        self.store.set_fact("left", &(rest + self.later.len()).to_string())
    }

    fn save(&mut self) -> Result<()> {
        self.saved = Instant::now();
        self.store.commit()
    }

    /// Brings everything at and below `from` up to date. A drive that is not there keeps its files in the index.
    fn look_at(&mut self, from: &Path) -> Result<()> {
        let Some(name) = from.to_str() else { return Ok(()) };
        if from.parent().is_none() && !from.exists() {
            return Ok(());
        }
        let mut files = Files::new();
        match fs::symlink_metadata(from) {
            Ok(m) if m.is_dir() => {
                if from.parent().is_none() || (!unwanted_folder(&m) && !self.places.skips(from)) {
                    let (manners, polite) = (&mut self.manners, self.polite);
                    walk(&self.places, &self.reader, from, &mut files, &mut || if polite { manners.wait() });
                }
            }
            Ok(m) => {
                if let Some(w) = worth(&from.file_name().unwrap_or_default().to_string_lossy(), &m, &self.reader) {
                    files.insert(name.into(), w);
                }
            }
            Err(_) => {}
        }
        self.store.begin()?;
        for (path, state) in self.store.below(name)? {
            match files.get(&path) {
                Some((_, s)) if *s == state => {
                    files.remove(&path);
                }
                Some(_) => {}
                None => self.store.remove(&path)?,
            }
        }
        self.save()?;
        let (pictures, mut files): (Vec<_>, Vec<_>) = files.into_iter().partition(|(_, (how, _))| matches!(how, How::Picture(_)));
        self.later.extend(pictures.into_iter().map(|(path, (_, s))| (s.time, path)));
        files.sort_by_key(|(_, (_, s))| std::cmp::Reverse(s.time));
        let all = files.len();
        for (i, (path, (how, state))) in files.into_iter().enumerate() {
            if i % 50 == 0 && all > 50 {
                self.tell_left(all - i)?;
            }
            self.read(&path, how, state)?;
        }
        self.tell_left(0)?;
        self.save()
    }

    /// Reads everything new but pictures and scans, which `follow` does.
    pub fn look_around(&mut self) -> Result<()> {
        let eyes = if self.reader.eyes.is_some() { "1" } else { "0" };
        if self.store.fact("eyes").as_deref() != Some(eyes) {
            self.store.begin()?;
            if self.reader.eyes.is_some() {
                self.store.read_again("pdf")?; // scans were read without them
            }
            self.store.set_fact("eyes", eyes)?;
            self.save()?;
        }
        for root in self.places.roots.clone() {
            self.look_at(&root)?;
        }
        self.store.begin()?;
        self.store.set_fact("complete", "1")?;
        self.save()?;
        self.tidy()
    }

    fn tidy(&mut self) -> Result<()> {
        if self.changed > UNTIDY {
            self.changed = 0;
            self.wait();
            self.store.tidy()?;
        }
        Ok(())
    }

    /// Follows changes for this long, or for ever, and reads pictures and scans in between. Returns early when everything has to be looked at again.
    pub fn follow(&mut self, how_long: Option<Duration>) -> Result<()> {
        let start = Instant::now();
        let mut missed = false;
        loop {
            let again = if missed { LOOK_AGAIN_SOON } else { LOOK_AGAIN };
            let until = how_long.unwrap_or(again).min(again);
            let Some(left) = until.checked_sub(start.elapsed()) else { return Ok(()) };
            let mut first = None;
            if !self.later.is_empty() {
                match self.changes.try_recv() {
                    Ok(c) => first = Some(c),
                    Err(TryRecvError::Empty | TryRecvError::Disconnected) => {
                        self.read_later()?;
                        continue;
                    }
                }
            }
            let first = match first.map_or_else(|| self.changes.recv_timeout(left), Ok) {
                Ok(c) => c,
                Err(RecvTimeoutError::Timeout) => return Ok(()),
                Err(RecvTimeoutError::Disconnected) => {
                    thread::sleep(left); // no drive can be watched
                    return Ok(());
                }
            };
            let mut paths = HashSet::new();
            let mut add = |c| match c {
                Change::At(p) => drop(paths.insert(p)),
                Change::Missed => missed = true,
            };
            add(first);
            let settled = Instant::now() + SETTLE;
            while let Ok(c) = self.changes.recv_timeout(settled.saturating_duration_since(Instant::now())) {
                add(c);
            }
            let mut paths: Vec<_> = paths.into_iter().collect();
            paths.sort(); // folders before what is in them
            for p in paths {
                self.follow_one(&p)?;
            }
            self.save()?;
            self.tidy()?;
        }
    }

    fn follow_one(&mut self, path: &Path) -> Result<()> {
        // by name first, which rules out nearly everything that Windows itself does
        if path.ancestors().any(|a| self.places.skips(a)) {
            return Ok(());
        }
        match fs::symlink_metadata(path) {
            Ok(m) if m.is_dir() => {
                // it is also reported when something in it changes; only new or renamed ones are unknown
                let known = path.to_str().is_some_and(|p| self.store.below(p).is_ok_and(|b| !b.is_empty()));
                if known || !self.places.covers(path) { Ok(()) } else { self.look_at(path) }
            }
            Ok(m) => {
                let wanted = worth(&path.file_name().unwrap_or_default().to_string_lossy(), &m, &self.reader).filter(|_| self.places.covers(path));
                let Some(name) = path.to_str() else { return Ok(()) };
                match wanted {
                    Some((how, state)) if self.store.state(name)? != Some(state) => self.read(name, how, state),
                    Some(_) => Ok(()),
                    None => self.forget(name),
                }
            }
            Err(_) => path.to_str().map_or(Ok(()), |p| self.forget(p)),
        }
    }

    fn forget(&mut self, path: &str) -> Result<()> {
        let gone = self.store.below(path)?;
        if !gone.is_empty() {
            self.store.begin()?;
            for (p, _) in gone {
                self.store.remove(&p)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        eyes::tests::{saved, scan},
        store::tests::{Folder, ask},
    };

    #[test]
    fn files_are_found_and_changes_followed() {
        let f = Folder::new("crawl");
        // the usual place for temporary files is below AppData, which is left out
        let (root, index) = (f.0.join("files"), f.0.join("index"));
        let write = |n: &str, t: &str| {
            let p = root.join(n);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, t).unwrap();
        };
        for n in ["a.txt", r"sub\b.md", r"node_modules\c.txt", r".git\d.txt", r"build\e.txt", r"Users\other\f.txt", r"Users\me\g.txt", "h.exe", ".env"] {
            write(n, "wort");
        }
        write(r"build\CACHEDIR.TAG", "");
        let places = Places { roots: vec![root.clone()], home: root.join(r"Users\me") };
        let mut c = Crawler::new(Store::create(&index).unwrap(), places, false);
        let mut r = Store::open(&index).unwrap();
        let found = |r: &mut Store| {
            let mut v: Vec<_> = ask(r, "wort").into_iter().map(|p| p[root.to_str().unwrap().len() + 1..].to_string()).collect();
            v.sort();
            v
        };
        c.look_around().unwrap();
        assert_eq!(found(&mut r), [r"Users\me\g.txt", "a.txt", r"sub\b.md"]);
        assert_eq!(r.fact("complete").as_deref(), Some("1"));

        // on another start: one gone, one changed
        fs::remove_file(root.join("a.txt")).unwrap();
        write(r"sub\b.md", "anderes");
        c.look_around().unwrap();
        assert_eq!(found(&mut r), [r"Users\me\g.txt"]);
        assert_eq!(ask(&mut r, "anderes").len(), 1);
    }

    /// A crawler for one folder, and where its index is.
    fn crawler(f: &Folder) -> (Crawler, PathBuf, PathBuf) {
        let (root, index) = (f.0.join("files"), f.0.join("index"));
        fs::create_dir_all(&root).unwrap();
        let places = Places { roots: vec![root.clone()], home: root.join(r"Users\me") };
        (Crawler::new(Store::create(&index).unwrap(), places, false), root, index)
    }

    fn all_of(c: &mut Crawler) {
        while !c.later.is_empty() {
            c.read_later().unwrap();
        }
    }

    #[test]
    fn pictures_and_scans_are_read_last_and_newest_first() {
        let f = Folder::new("later");
        let (mut c, root, index) = crawler(&f);
        let write = |n: &str, data: Vec<u8>, age: u64| {
            fs::write(root.join(n), data).unwrap();
            fs::File::options().write(true).open(root.join(n)).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(age)).unwrap();
        };
        write("new.png", saved("png", &["Kwetschge neu"], 40), 100);
        write("scan.pdf", scan(&[&["Kwetschge gescannt"], &["Rückseite"]]), 200);
        write("old.jpg", saved("jpg", &["Kwetschge alt"], 40), 300);
        write("oldest.txt", b"Kwetschge".to_vec(), 400);
        write("broken.png", b"\x89PNG nothing".to_vec(), 500);
        fs::File::create(root.join("huge.png")).unwrap().set_len(LARGEST_PICTURE + 1).unwrap();
        let mut r = Store::open(&index).unwrap();
        let mut found = |q: &str| ask(&mut r, q).iter().map(|p| p.rsplit('\\').next().unwrap().to_string()).collect::<Vec<_>>();
        c.look_around().unwrap();
        assert_eq!(found("kwetschge"), ["oldest.txt"], "all others come first");
        assert_eq!(c.store.fact("left").as_deref(), Some("4"));
        c.read_later().unwrap();
        c.save().unwrap();
        assert_eq!(found("kwetschge"), ["new.png", "oldest.txt"]);

        // the program ends here and starts again
        drop(c);
        let (mut c, ..) = crawler(&f);
        c.look_around().unwrap();
        assert_eq!(c.later.len(), 3, "only what was not read yet");
        c.read_later().unwrap();
        c.save().unwrap();
        assert_eq!(found("kwetschge"), ["new.png", "scan.pdf", "oldest.txt"]);
        assert_eq!(found("rückseite"), ["scan.pdf"]);
        all_of(&mut c);
        assert_eq!(found("kwetschge"), ["new.png", "scan.pdf", "old.jpg", "oldest.txt"]);
        assert_eq!((c.store.count().unwrap(), c.store.fact("left").as_deref()), (5, Some("0")), "the broken one is known, the huge one left out");
        c.look_around().unwrap();
        assert!(c.later.is_empty(), "nothing is read twice");

        fs::write(root.join("short.png"), saved("png", &["Wort"], 40)).unwrap();
        c.look_around().unwrap();
        fs::remove_file(root.join("short.png")).unwrap();
        all_of(&mut c);
        assert!(c.store.fact("left").as_deref() == Some("0") && c.store.count().unwrap() == 5, "gone before it was read");

        fs::remove_file(root.join("new.png")).unwrap();
        c.look_around().unwrap();
        assert_eq!(found("kwetschge").len(), 3);
    }

    #[test]
    fn scans_are_read_again_once_text_can_be_recognised() {
        let f = Folder::new("eyes");
        let (mut c, root, _) = crawler(&f);
        fs::write(root.join("scan.pdf"), scan(&[&["Kwetschge gescannt"]])).unwrap();
        fs::write(root.join("a.png"), saved("png", &["Kwetschge"], 40)).unwrap();
        c.reader.eyes = None;
        c.look_around().unwrap();
        assert!(c.later.is_empty() && c.store.count().unwrap() == 1, "pictures are left out");
        assert_eq!(c.store.fact("eyes").as_deref(), Some("0"));
        // an index from before there was any of this
        c.store.drop_fact("eyes").unwrap();
        drop(c);
        let (mut c, ..) = crawler(&f);
        c.look_around().unwrap();
        assert_eq!(c.later.len(), 2);
        all_of(&mut c);
        assert_eq!(ask(&mut c.store, "kwetschge").len(), 2);
        assert_eq!(c.store.fact("eyes").as_deref(), Some("1"));
    }

    #[test]
    fn a_page_that_ends_the_program_is_left_out_after_some_tries() {
        let f = Folder::new("ended");
        let (c, root, _) = crawler(&f);
        drop(c);
        let path = root.join("scan.pdf");
        fs::write(&path, scan(&[&["Kwetschge gescannt"], &["Rückseite"], &["Ameisenbär"]])).unwrap();
        for n in 1..=TRIES + 1 {
            let (mut c, ..) = crawler(&f);
            c.look_around().unwrap();
            fs::write(root.join("other.txt"), format!("{n}")).unwrap(); // reading others does not reset the count
            if n <= TRIES {
                assert!(c.starts(path.to_str().unwrap(), 1).unwrap(), "try {n}");
                continue; // as if it had ended now
            }
            all_of(&mut c);
            assert_eq!(["kwetschge", "rückseite", "ameisenbär"].map(|q| ask(&mut c.store, q).len()), [1, 0, 1], "the other pages are read");
            assert!(c.ended.is_empty() && c.store.facts(ENDED).unwrap().is_empty());
        }
    }

    #[test]
    fn places_are_judged_by_name() {
        let p = Places { roots: vec![r"C:\".into(), r"K:\".into()], home: r"C:\Users\me".into() };
        for no in [r"C:\Windows", r"c:\program files", r"C:\Users\other", r"C:\Users\Public", r"C:\Users\me\AppData", r"K:\x\.git", r"K:\$RECYCLE.BIN", r"K:\a\node_modules"] {
            assert!(p.skips(Path::new(no)), "{no}");
        }
        for yes in [r"C:\", r"C:\Users", r"C:\users\ME", r"C:\data", r"K:\Windows", r"K:\Users\other", r"C:\data\windows"] {
            assert!(!p.skips(Path::new(yes)), "{yes}");
        }
    }

    /// Uses the build folder, as nothing below AppData is followed.
    #[test]
    fn changes_are_followed() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("test-{}", std::process::id()));
        fs::create_dir_all(base.join("files")).unwrap();
        let _end = Folder(base.clone());
        let root = base.join("files");
        let mut c = Crawler::new(Store::create(&base.join("index")).unwrap(), Places { roots: vec![root.clone()], home: r"C:\Users\nobody".into() }, false);
        c.look_around().unwrap();
        let mut r = Store::open(&base.join("index")).unwrap();
        let mut step = |want: &[&str]| {
            c.follow(Some(Duration::from_millis(300))).unwrap();
            let mut v: Vec<_> = ask(&mut r, "wort").into_iter().map(|p| p[root.to_str().unwrap().len() + 1..].to_string()).collect();
            v.sort();
            assert_eq!(v, want);
        };
        thread::sleep(Duration::from_millis(100));
        fs::write(root.join("a.txt"), "wort").unwrap();
        fs::create_dir_all(root.join(r"new\deep")).unwrap();
        fs::write(root.join(r"new\deep\b.txt"), "wort").unwrap();
        step(&["a.txt", r"new\deep\b.txt"]);
        fs::rename(root.join("new"), root.join("moved")).unwrap();
        fs::write(root.join("a.txt"), "nichts mehr").unwrap();
        step(&[r"moved\deep\b.txt"]);
        fs::rename(root.join("moved"), root.join(".hidden")).unwrap();
        step(&[]);
    }
}
