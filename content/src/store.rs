//! The index on disk: which words are in which file. SQLite keeps it whole when a program ends at any moment and lets the
//! window read while the indexer writes. The texts themselves are not kept, only their words.

use pounce_index::filter::{Filter, Which, minutes};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Result, params};
use std::{
    env,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const VERSION: i64 = 1;
/// Row numbers begin with the minute of the last change, so that going through them backwards gives the newest first
/// without sorting; this many bits tell files of the same minute apart.
const SAME_MINUTE: u32 = 24;
/// Words this short match only as a whole: too many begin with them.
const SHORT: usize = 3;
/// Rows looked at for a filter by ending or folder.
const MOST_ROWS: usize = 200_000;

pub fn folder() -> PathBuf {
    PathBuf::from(env::var_os("LOCALAPPDATA").unwrap_or_default()).join(r"Pounce\Content")
}

/// The time is counted as Windows does: in 100 ns steps since 1601.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub size: u64,
    pub time: u64,
}

impl State {
    /// For a file that has to be read again, whatever is known of it: no file in the index is empty.
    pub fn unfinished(self) -> Self {
        Self { size: 0, ..self }
    }
}

pub struct Store(Connection);

impl Store {
    /// For the one program that writes.
    pub fn create(folder: &Path) -> Result<Self> {
        let _ = std::fs::create_dir_all(folder);
        let file = folder.join("words.db");
        match Self::prepare(&file) {
            Err(e) if matches!(e.sqlite_error_code(), Some(rusqlite::ErrorCode::NotADatabase | rusqlite::ErrorCode::DatabaseCorrupt)) => {
                // everything in it can be read again
                for end in ["", "-wal", "-shm"] {
                    let _ = std::fs::remove_file(folder.join(format!("words.db{end}")));
                }
                Self::prepare(&file)
            }
            r => r,
        }
    }

    fn prepare(file: &Path) -> Result<Self> {
        let c = Connection::open(file)?;
        c.busy_timeout(Duration::from_secs(5))?;
        c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA cache_size=-32000; PRAGMA journal_size_limit=16000000;")?;
        let version: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version != VERSION {
            c.execute_batch(&format!(
                "BEGIN;
                DROP TABLE IF EXISTS words; DROP TABLE IF EXISTS files; DROP TABLE IF EXISTS facts;
                CREATE TABLE files(id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE COLLATE NOCASE, size INTEGER NOT NULL, time INTEGER NOT NULL);
                CREATE TABLE facts(name TEXT PRIMARY KEY, value) WITHOUT ROWID;
                CREATE VIRTUAL TABLE words USING fts5(text, content='', contentless_delete=1, detail=none, prefix='3 4 5', tokenize='unicode61 remove_diacritics 2');
                PRAGMA user_version={VERSION};
                COMMIT;"
            ))?;
        }
        Ok(Self(c))
    }

    /// For searching only; fails while there is no index.
    pub fn open(folder: &Path) -> Result<Self> {
        let c = Connection::open_with_flags(folder.join("words.db"), OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        c.busy_timeout(Duration::from_millis(5))?;
        c.execute_batch("PRAGMA query_only=1; PRAGMA cache_size=-16000; PRAGMA mmap_size=1000000000;")?;
        let version: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version == VERSION { Ok(Self(c)) } else { Err(rusqlite::Error::InvalidQuery) }
    }

    pub fn begin(&self) -> Result<()> {
        if self.0.is_autocommit() { self.0.execute_batch("BEGIN IMMEDIATE") } else { Ok(()) }
    }

    pub fn commit(&self) -> Result<()> {
        if self.0.is_autocommit() { Ok(()) } else { self.0.execute_batch("COMMIT") }
    }

    /// Replaces what is known of this file.
    pub fn put(&self, path: &str, state: State, text: &str) -> Result<()> {
        self.remove(path)?;
        let first = i64::from(minutes(state.time)) << SAME_MINUTE;
        let last: Option<i64> = self.0.prepare_cached("SELECT max(id) FROM files WHERE id BETWEEN ?1 AND ?2")?.query_row([first, first | ((1 << SAME_MINUTE) - 1)], |r| r.get(0))?;
        let id = last.map_or(first, |l| l + 1);
        self.0.prepare_cached("INSERT INTO files VALUES(?1, ?2, ?3, ?4)")?.execute(params![id, path, state.size as i64, state.time as i64])?;
        if !text.is_empty() {
            self.0.prepare_cached("INSERT INTO words(rowid, text) VALUES(?1, ?2)")?.execute(params![id, text])?;
        }
        Ok(())
    }

    pub fn remove(&self, path: &str) -> Result<()> {
        let id: Option<i64> = self.0.prepare_cached("SELECT id FROM files WHERE path=?1")?.query_row([path], |r| r.get(0)).optional()?;
        if let Some(id) = id {
            self.0.prepare_cached("DELETE FROM files WHERE id=?1")?.execute([id])?;
            self.0.prepare_cached("DELETE FROM words WHERE rowid=?1")?.execute([id])?;
        }
        Ok(())
    }

    /// Paths at and below `path`.
    pub fn below(&self, path: &str) -> Result<Vec<(String, State)>> {
        let path = path.trim_end_matches('\\');
        // "]" follows "\" directly
        let mut q = self.0.prepare_cached("SELECT path, size, time FROM files WHERE path=?1 OR (path>=?2 AND path<?3)")?;
        let rows = q.query_map([path, &format!("{path}\\"), &format!("{path}]")], |r| Ok((r.get(0)?, State { size: r.get::<_, i64>(1)? as u64, time: r.get::<_, i64>(2)? as u64 })))?;
        rows.collect()
    }

    pub fn state(&self, path: &str) -> Result<Option<State>> {
        self.0.prepare_cached("SELECT size, time FROM files WHERE path=?1")?.query_row([path], |r| Ok(State { size: r.get::<_, i64>(0)? as u64, time: r.get::<_, i64>(1)? as u64 })).optional()
    }

    /// Files with this ending count as changed from now on; until they are read again, they are found as before.
    pub fn read_again(&self, ending: &str) -> Result<()> {
        self.0.execute("UPDATE files SET size=0 WHERE path LIKE '%.' || ?1", [ending]).map(|_| ())
    }

    pub fn count(&self) -> Result<u64> {
        self.0.query_row("SELECT count(*) FROM files", [], |r| r.get::<_, i64>(0)).map(|n| n as u64)
    }

    pub fn set_fact(&self, name: &str, value: &str) -> Result<()> {
        self.0.prepare_cached("INSERT OR REPLACE INTO facts VALUES(?1, ?2)")?.execute([name, value]).map(|_| ())
    }

    pub fn fact(&self, name: &str) -> Option<String> {
        self.0.prepare_cached("SELECT value FROM facts WHERE name=?1").ok()?.query_row([name], |r| r.get(0)).ok()
    }

    /// All facts whose names begin like this.
    pub fn facts(&self, beginning: &str) -> Result<Vec<(String, String)>> {
        let mut q = self.0.prepare_cached("SELECT name, value FROM facts WHERE substr(name, 1, length(?1))=?1")?;
        q.query_map([beginning], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
    }

    pub fn drop_fact(&self, name: &str) -> Result<()> {
        self.0.prepare_cached("DELETE FROM facts WHERE name=?1")?.execute([name]).map(|_| ())
    }

    /// Joins the parts that many changes leave behind, which makes searching faster.
    pub fn tidy(&self) -> Result<()> {
        self.0.execute_batch("INSERT INTO words(words) VALUES('optimize'); PRAGMA wal_checkpoint(TRUNCATE);")
    }

    /// Files that contain all words, or words beginning like them; newest first. Stops at `until` with what it has.
    pub fn find(&mut self, query: &str, filter: &Filter, most: usize, until: Instant) -> Result<Vec<String>> {
        let Some(wanted) = wanted(query) else { return Ok(vec![]) };
        if filter.which == Which::Folders {
            return Ok(vec![]);
        }
        self.0.progress_handler(1000, Some(move || Instant::now() > until))?;
        let from = i64::from(filter.from) << SAME_MINUTE;
        let to = if filter.to == 0 { i64::MAX } else { (i64::from(filter.to) << SAME_MINUTE) - 1 };
        let under = filter.under.as_ref().map(|u| format!("{}\\", u.trim_end_matches('\\')).to_lowercase());
        let mut q = self.0.prepare_cached("SELECT f.path FROM words w JOIN files f ON f.id=w.rowid WHERE w.words MATCH ?1 AND w.rowid BETWEEN ?2 AND ?3 ORDER BY w.rowid DESC")?;
        let mut rows = q.query(params![wanted, from, to])?;
        let mut found = vec![];
        for _ in 0..MOST_ROWS {
            let path: String = match rows.next() {
                Ok(Some(r)) => r.get(0)?,
                Ok(None) => break,
                Err(e) if e.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted) => break,
                Err(e) => return Err(e),
            };
            let lower = path.to_lowercase();
            let ending = || lower.rsplit_once('.').is_some_and(|(_, e)| filter.endings.iter().any(|x| x == e));
            if (filter.endings.is_empty() || ending()) && under.as_ref().is_none_or(|u| lower.starts_with(u.as_str())) {
                found.push(path);
                if found.len() == most {
                    break;
                }
            }
        }
        Ok(found)
    }
}

/// In the language of the index; None when it is too little to search for.
fn wanted(query: &str) -> Option<String> {
    let words: Vec<&str> = query.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    if !words.iter().any(|w| w.chars().count() >= SHORT) {
        return None;
    }
    Some(words.iter().map(|w| if w.chars().count() >= SHORT { format!("\"{w}\"*") } else { format!("\"{w}\"") }).collect::<Vec<_>>().join(" "))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub struct Folder(pub PathBuf);
    impl Folder {
        pub fn new(name: &str) -> Self {
            let f = env::temp_dir().join(format!("pounce-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&f);
            std::fs::create_dir_all(&f).unwrap();
            Self(f)
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub fn ask(s: &mut Store, q: &str) -> Vec<String> {
        s.find(q, &Filter::default(), 10, Instant::now() + Duration::from_secs(5)).unwrap()
    }

    fn at(minute: u64) -> State {
        State { size: 1, time: minute * 600_000_000 }
    }

    #[test]
    fn words_are_found_newest_first_and_filters_narrow() {
        let f = Folder::new("store");
        assert!(Store::open(&f.0).is_err(), "nothing there yet");
        let s = Store::create(&f.0).unwrap();
        s.put(r"C:\a\Old.txt", at(100), "Die Rechnung für Müller, foo_bar").unwrap();
        s.put(r"C:\a\new.pdf", at(200), "rechnungen über 20 Euro").unwrap();
        s.put(r"C:\ab\same.txt", at(200), "Rechnung \"quoted\"").unwrap();
        s.put(r"C:\ab\blank.txt", at(300), "").unwrap();
        let mut r = Store::open(&f.0).unwrap();
        assert_eq!(ask(&mut r, "RECHN"), [r"C:\ab\same.txt", r"C:\a\new.pdf", r"C:\a\Old.txt"]);
        assert_eq!(ask(&mut r, "muller rechnung"), [r"C:\a\Old.txt"], "accents do not matter");
        assert_eq!(ask(&mut r, "bar"), [r"C:\a\Old.txt"]);
        assert_eq!(ask(&mut r, "rechnungen 20"), [r"C:\a\new.pdf"]);
        for none in ["", "re", "2 0", "echnung", "rechnung 2", "\"*'"] {
            assert!(ask(&mut r, none).is_empty(), "{none}");
        }
        assert_eq!(ask(&mut r, "rechnung AND quoted").len(), 0, "no commands for the database");
        fn with(r: &mut Store, f: Filter) -> Vec<String> {
            r.find("rechnung", &f, 10, Instant::now() + Duration::from_secs(5)).unwrap()
        }
        let no = Filter::default;
        assert_eq!(with(&mut r, Filter { endings: vec!["pdf".into()], ..no() }), [r"C:\a\new.pdf"]);
        assert_eq!(with(&mut r, Filter { under: Some(r"c:\A".into()), ..no() }).len(), 2);
        assert_eq!(with(&mut r, Filter { from: 150, ..no() }).len(), 2);
        assert_eq!(with(&mut r, Filter { from: 100, to: 200, ..no() }), [r"C:\a\Old.txt"]);
        assert!(with(&mut r, Filter { which: Which::Folders, ..no() }).is_empty());
        assert!(r.put("x", at(1), "x").is_err(), "the window only reads");

        s.put(r"c:\A\old.txt", at(400), "anders").unwrap();
        assert_eq!(ask(&mut r, "rechnung").len(), 2, "replaced");
        assert_eq!(s.below(r"C:\a").unwrap().len(), 2, "not those in ab");
        s.remove(r"C:\a\new.pdf").unwrap();
        assert_eq!(ask(&mut r, "rechnung"), [r"C:\ab\same.txt"]);
        assert_eq!((s.count().unwrap(), s.state(r"C:\a\new.pdf").unwrap()), (3, None));
        s.tidy().unwrap();
        assert_eq!(ask(&mut r, "rechnung"), [r"C:\ab\same.txt"]);
    }

    #[test]
    fn a_broken_index_is_started_anew() {
        let f = Folder::new("broken");
        std::fs::write(f.0.join("words.db"), "nonsense ".repeat(1000)).unwrap();
        assert_eq!(Store::create(&f.0).unwrap().count().unwrap(), 0);
    }
}
