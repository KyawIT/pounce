//! Narrowing a search down: to folders or kinds of files, to a time, to what lies below a folder.

use crate::index::{Volume, fold};
use std::{
    sync::atomic::{AtomicU8, Ordering::Relaxed},
    time::SystemTime,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Which {
    #[default]
    All,
    Folders,
    Files,
}

/// The default lets everything through.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub which: Which,
    /// folded, without the dot; when there are any, only files with one of them
    pub endings: Vec<String>,
    /// last changed from this minute since 1601 (UTC) on, and before that one; 0 for no limit
    pub from: u32,
    pub to: u32,
    /// full path of a folder; only what is below it
    pub under: Option<String>,
}

impl Filter {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub(crate) fn encode(&self) -> String {
        let which = match self.which {
            Which::All => "",
            Which::Folders => "d",
            Which::Files => "f",
        };
        [which, &self.endings.join(","), &self.from.to_string(), &self.to.to_string(), self.under.as_deref().unwrap_or("")].join("\0")
    }

    pub(crate) fn decode(s: &str) -> Option<Self> {
        let [which, endings, from, to, under] = s.split('\0').collect::<Vec<_>>().try_into().ok()?;
        Some(Self {
            which: match which {
                "" => Which::All,
                "d" => Which::Folders,
                "f" => Which::Files,
                _ => return None,
            },
            endings: endings.split(',').filter(|e| !e.is_empty()).map(String::from).collect(),
            from: from.parse().ok()?,
            to: to.parse().ok()?,
            under: (!under.is_empty()).then(|| under.into()),
        })
    }

    /// For one drive; None when nothing on it can match.
    pub(crate) fn on<'a>(&'a self, v: &'a Volume) -> Option<Ready<'a>> {
        let under = match &self.under {
            None => None,
            Some(path) => {
                let (drive, rest) = path.split_once(':')?;
                if !drive.eq_ignore_ascii_case(v.drive.encode_utf8(&mut [0; 4])) {
                    return None;
                }
                let mut at = 0;
                for name in rest.split('\\').filter(|n| !n.is_empty()) {
                    at = v.child_folder(at, &name.chars().map(fold).collect::<String>())?;
                }
                let known: Vec<AtomicU8> = (0..v.len()).map(|_| AtomicU8::new(UNKNOWN)).collect();
                known[0].store(OUT, Relaxed);
                known[at as usize].store(IN, Relaxed);
                Some(known)
            }
        };
        Some(Ready { filter: self, v, under })
    }
}

const UNKNOWN: u8 = 0;
const OUT: u8 = 1;
const IN: u8 = 2;

pub(crate) struct Ready<'a> {
    filter: &'a Filter,
    v: &'a Volume,
    /// per folder, whether its items are below the wanted one; worked out as needed
    under: Option<Vec<AtomicU8>>,
}

impl Ready<'_> {
    pub fn lets_through(&self, e: u32) -> bool {
        let (f, v) = (self.filter, self.v);
        let dir = v.is_dir(e);
        let right_kind = match f.which {
            Which::All => f.endings.is_empty() || !dir,
            Which::Folders => dir,
            Which::Files => !dir,
        };
        if !right_kind || (f.from != 0 && v.time(e) < f.from) || (f.to != 0 && v.time(e) >= f.to) {
            return false;
        }
        if !f.endings.is_empty() {
            let name = v.folded_name(e);
            let Some(dot) = memchr::memrchr(b'.', name) else { return false };
            if !f.endings.iter().any(|x| x.as_bytes() == &name[dot + 1..]) {
                return false;
            }
        }
        self.is_under(v.parent(e))
    }

    fn is_under(&self, folder: u32) -> bool {
        let Some(known) = &self.under else { return true };
        let (mut at, mut steps) = (folder, 0);
        let found = loop {
            match known[at as usize].load(Relaxed) {
                // a loop is possible while folders are being moved
                UNKNOWN if steps < crate::index::MAX_DEPTH => at = self.v.parent(at),
                UNKNOWN => break OUT,
                k => break k,
            }
            steps += 1;
        };
        let mut at = folder;
        for _ in 0..steps {
            known[at as usize].store(found, Relaxed);
            at = self.v.parent(at);
        }
        found == IN
    }
}

/// Minutes since 1601 from the 100 ns steps that Windows counts.
pub fn minutes(filetime: u64) -> u32 {
    u32::try_from(filetime / 600_000_000).unwrap_or(u32::MAX)
}

pub fn now() -> u32 {
    minutes(crate::live::filetime(SystemTime::now()) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volume() -> Volume {
        // 1 docs, 2 docs\old, 3-6 files, 7 a folder that looks like a file
        let mut v = Volume::of('C', &[(0, true, "Döcs"), (1, true, "old"), (1, false, "a.PDF"), (2, false, "b.pdf"), (0, false, "c.pdf"), (2, false, "pdf"), (0, true, "d.pdf")]);
        for e in 1..8 {
            v.set_time(e, 100 * e);
        }
        v
    }

    fn through(f: &Filter) -> Vec<u32> {
        let v = volume();
        f.on(&v).map_or(vec![], |r| (1..v.len() as u32).filter(|e| r.lets_through(*e)).collect())
    }

    #[test]
    fn each_filter_does_its_part_and_all_work_together() {
        let none = Filter::default();
        assert_eq!(through(&none).len(), 7);
        assert_eq!(through(&Filter { which: Which::Folders, ..none.clone() }), [1, 2, 7]);
        assert_eq!(through(&Filter { which: Which::Files, ..none.clone() }), [3, 4, 5, 6]);
        let pdf = Filter { endings: vec!["txt".into(), "pdf".into()], ..none.clone() };
        assert_eq!(through(&pdf), [3, 4, 5]);
        assert_eq!(through(&Filter { from: 200, to: 400, ..none.clone() }), [2, 3]);
        let under = |p: &str| Filter { under: Some(p.into()), ..none.clone() };
        assert_eq!(through(&under(r"c:\DÖCS")), [2, 3, 4, 6]);
        assert_eq!(through(&under(r"C:\döcs\old\")), [4, 6]);
        assert_eq!(through(&under(r"C:\")).len(), 7);
        for nowhere in [r"D:\", r"C:\nothing", r"C:\c.pdf", "x"] {
            assert_eq!(through(&under(nowhere)), [0; 0], "{nowhere}");
        }
        assert_eq!(through(&Filter { from: 400, under: Some(r"C:\Döcs".into()), ..pdf }), [4]);
    }

    #[test]
    fn filters_survive_the_way_to_the_service() {
        let f = Filter { which: Which::Files, endings: vec!["a".into(), "b".into()], from: 3, to: u32::MAX, under: Some(r"C:\ä, b".into()) };
        for f in [f, Filter::default(), Filter { which: Which::Folders, ..Filter::default() }] {
            assert_eq!(Filter::decode(&f.encode()), Some(f));
        }
        for bad in [vec![""], vec!["x", "", "0", "0", ""], vec!["", "", "-1", "0", ""], vec!["", "", "0", "0", "a", "b"]] {
            assert_eq!(Filter::decode(&bad.join("\0")), None);
        }
    }
}
