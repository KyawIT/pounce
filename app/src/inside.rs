//! Finds files by what is in them: asks the content index, and keeps the program running that fills it.

use pounce_content::store::{self, Store};
use pounce_index::filter::Filter;
use std::{
    env, fs,
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Child, Command},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{Receiver, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

/// Between the start of this program and that of the indexer.
const START: Duration = Duration::from_secs(30);
/// Common words are in very many files; the newest of them are found long before this.
const LONGEST: Duration = Duration::from_millis(200);

struct Question {
    words: String,
    filter: Filter,
    most: usize,
    answer: Sender<Vec<String>>,
}

#[derive(Clone)]
pub struct Inside {
    folder: PathBuf,
    /// its existence means that this is switched off
    off: PathBuf,
    on: Arc<AtomicBool>,
    indexer: Arc<Mutex<Option<Child>>>,
    questions: Sender<Question>,
}

impl Inside {
    pub fn load() -> Self {
        Self::from(store::folder(), PathBuf::from(env::var_os("APPDATA").unwrap_or_default()).join(r"Pounce\contents-off"))
    }

    pub fn from(folder: PathBuf, off: PathBuf) -> Self {
        let on = Arc::new(AtomicBool::new(!off.exists()));
        let (questions, asked) = channel::<Question>();
        let (folder1, on1) = (folder.clone(), on.clone());
        thread::spawn(move || {
            let mut store = None;
            while let Ok(mut q) = asked.recv() {
                while let Ok(newer) = asked.try_recv() {
                    q = newer;
                }
                if !on1.load(Relaxed) {
                    store = None; // so that the file can be deleted
                    continue;
                }
                if store.is_none() {
                    store = Store::open(&folder1).ok();
                }
                let found = store.as_mut().map(|s| s.find(&q.words, &q.filter, q.most, Instant::now() + LONGEST));
                if matches!(found, Some(Err(_))) {
                    store = None;
                }
                let _ = q.answer.send(found.and_then(Result::ok).unwrap_or_default());
            }
        });
        Self { folder, off, on, indexer: Arc::default(), questions }
    }

    /// The answer, newest files first, follows on the channel.
    pub fn ask(&self, words: &str, filter: Filter, most: usize) -> Receiver<Vec<String>> {
        let (answer, r) = channel();
        let _ = self.questions.send(Question { words: words.into(), filter, most, answer });
        r
    }

    pub fn is_on(&self) -> bool {
        self.on.load(Relaxed)
    }

    /// How many files are still to be read; None when all are.
    pub fn left(&self) -> Option<u64> {
        let s = Store::open(&self.folder).ok()?;
        s.fact("left")?.parse().ok().filter(|n| *n > 0)
    }

    /// Whether the indexer has found that Windows cannot recognise text in pictures here.
    pub fn is_blind(&self) -> bool {
        Store::open(&self.folder).is_ok_and(|s| s.fact("eyes").as_deref() == Some("0"))
    }

    /// Runs the indexer for as long as this program runs and it is wanted. It ends by itself when this program does.
    pub fn keep_running(&self) {
        let i = self.clone();
        thread::spawn(move || {
            const NO_WINDOW: u32 = 0x0800_0000;
            const ALREADY_RUNS: i32 = 4;
            let Some(program) = env::current_exe().ok().map(|p| p.with_file_name("pounce-content.exe")) else { return };
            // looking through all folders comes after whatever Pounce was opened for
            thread::sleep(START);
            while i.is_on() {
                let Ok(child) = Command::new(&program).arg(std::process::id().to_string()).creation_flags(NO_WINDOW).spawn() else { return };
                *i.indexer.lock().unwrap() = Some(child);
                let ended = loop {
                    thread::sleep(Duration::from_secs(1));
                    match i.indexer.lock().unwrap().as_mut().map(Child::try_wait) {
                        Some(Ok(None)) => {}
                        Some(Ok(Some(status))) => break status.code(),
                        _ => return, // switched off
                    }
                };
                // a file it got stuck with is left out next time
                thread::sleep(Duration::from_secs(if ended == Some(ALREADY_RUNS) { 60 } else { 10 }));
            }
        });
    }

    /// Switching it off deletes the index.
    pub fn switch(&self, on: bool) {
        if on {
            let _ = fs::remove_file(&self.off);
            self.on.store(true, Relaxed);
            self.keep_running();
            return;
        }
        let _ = self.off.parent().map(fs::create_dir_all);
        let _ = fs::write(&self.off, "");
        self.on.store(false, Relaxed);
        drop(self.ask("", Filter::default(), 0));
        if let Some(mut c) = self.indexer.lock().unwrap().take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        let (folder, on) = (self.folder.clone(), self.on.clone());
        thread::spawn(move || {
            for _ in 0..50 {
                if on.load(Relaxed) || !folder.exists() || fs::remove_dir_all(&folder).is_ok() {
                    return;
                }
                thread::sleep(Duration::from_millis(100));
            }
        });
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use pounce_content::store::State;

    #[test]
    fn it_answers_until_it_is_switched_off() {
        let dir = env::temp_dir().join(format!("test-pounce-inside-{}", std::process::id()));
        let i = Inside::from(dir.join("index"), dir.join("off"));
        let ask = |i: &Inside| i.ask("wort", Filter::default(), 9).recv_timeout(Duration::from_secs(5));
        assert_eq!(ask(&i).unwrap(), [""; 0], "no index yet");
        let s = Store::create(&dir.join("index")).unwrap();
        s.put(r"C:\x.txt", State { size: 1, time: 1 }, "ein Wort").unwrap();
        s.set_fact("left", "7").unwrap();
        assert_eq!(ask(&i).unwrap(), [r"C:\x.txt"]);
        assert_eq!(i.left(), Some(7));
        assert!(!i.is_blind(), "not known yet");
        s.set_fact("eyes", "0").unwrap();
        assert!(i.is_blind());
        drop(s);
        i.switch(false);
        assert!(ask(&i).is_err() && !i.is_on());
        let start = Instant::now();
        while dir.join("index").exists() {
            assert!(start.elapsed() < Duration::from_secs(5), "the index is still there");
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!Inside::from(dir.join("index"), dir.join("off")).is_on(), "it stays off");
        fs::remove_dir_all(&dir).unwrap();
    }
}
