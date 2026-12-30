//! All file names of a drive, packed for scanning, and kept up to date in place.
//!
//! New names go at the end; removed ones are blanked out so that no search finds them. Now and then the whole is packed again.

use crate::{
    filter::minutes,
    ntfs,
    volume::{Facts, Table},
};
use std::{
    collections::HashMap,
    sync::atomic::{AtomicU64, Ordering},
};

const NONE: u32 = u32::MAX;
pub(crate) const ROOT_RECORD: u32 = 5;
/// The first records belong to NTFS itself ($MFT, $LogFile, ...).
const RESERVED_RECORDS: u32 = 16;
/// More folders than this one inside the other do not fit in the longest path Windows allows.
pub(crate) const MAX_DEPTH: usize = 16_384;
/// Room for new names, so that adding one rarely has to move everything.
const SPARE_ENTRIES: usize = 1 << 16;
const SPARE_BYTES: usize = 4 << 20;

const DIR: u8 = 1;
const DEAD: u8 = 2;

/// Lower-cases a character only when that keeps its UTF-8 length, so that a name and its folded form have the same offsets.
/// Queries are folded the same way.
pub fn fold(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(l), None) if l.len_utf8() == c.len_utf8() => l,
        _ => c,
    }
}

/// Never the same twice, not even for another copy of the same drive.
fn new_epoch() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// A security descriptor in the self-relative form, aligned as Windows wants it.
pub type Descriptor = Vec<u64>;

/// One drive. Entry 0 is the root folder; a file with several hard links has one entry for each.
/// Names lie back to back, each followed by a NUL, which no name can contain.
pub struct Volume {
    pub drive: char,
    /// names as they are on the drive
    text: Vec<u8>,
    /// the same names folded, at the same offsets; all NUL for a removed entry
    pub(crate) folded: Vec<u8>,
    /// start of every name, plus one past the last
    pub(crate) starts: Vec<u32>,
    parents: Vec<u32>,
    flags: Vec<u8>,
    /// when each was last changed, in minutes since 1601
    times: Vec<u32>,
    /// position in `descriptors` for every folder; 0 for files, which are visible to whoever may list their folder
    security: Vec<u32>,
    /// security descriptors in use; None (always so for the first) is one that could not be read
    descriptors: Vec<Option<Descriptor>>,
    /// security id on the drive -> position in `descriptors`
    descriptor_of: HashMap<u32, u32>,
    /// record number -> an entry of that file
    entry_of: Vec<u32>,
    /// entry -> another entry of the same file, for files with several hard links
    more: HashMap<u32, u32>,
    /// changes whenever something decided about a folder earlier may no longer hold
    epoch: u64,
}

impl Volume {
    fn empty(drive: char, entries: usize, bytes: usize, records: usize) -> Self {
        let mut v = Self {
            drive,
            text: Vec::with_capacity(bytes),
            folded: Vec::with_capacity(bytes),
            starts: Vec::with_capacity(entries + 1),
            parents: Vec::with_capacity(entries),
            flags: Vec::with_capacity(entries),
            times: Vec::with_capacity(entries),
            security: Vec::with_capacity(entries),
            descriptors: vec![None],
            descriptor_of: HashMap::new(),
            entry_of: vec![NONE; records.max(ROOT_RECORD as usize + 1)],
            more: HashMap::new(),
            epoch: new_epoch(),
        };
        v.starts.push(0);
        v.push("", 0, true, 0);
        v.entry_of[ROOT_RECORD as usize] = 0;
        v
    }

    /// Entries, including removed ones.
    pub fn len(&self) -> usize {
        self.parents.len()
    }

    pub fn is_empty(&self) -> bool {
        self.parents.is_empty()
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    fn span(&self, e: u32) -> std::ops::Range<usize> {
        self.starts[e as usize] as usize..self.starts[e as usize + 1] as usize - 1
    }

    pub fn name(&self, e: u32) -> &str {
        std::str::from_utf8(self.name_bytes(e)).expect("names are stored as UTF-8")
    }

    pub(crate) fn name_bytes(&self, e: u32) -> &[u8] {
        &self.text[self.span(e)]
    }

    pub fn folded_name(&self, e: u32) -> &[u8] {
        &self.folded[self.span(e)]
    }

    pub fn parent(&self, e: u32) -> u32 {
        self.parents[e as usize]
    }

    pub fn is_dir(&self, e: u32) -> bool {
        self.flags[e as usize] & DIR != 0
    }

    pub fn is_dead(&self, e: u32) -> bool {
        self.flags[e as usize] & DEAD != 0
    }

    pub fn time(&self, e: u32) -> u32 {
        self.times[e as usize]
    }

    /// The folder with this folded name in folder `parent`.
    pub(crate) fn child_folder(&self, parent: u32, name: &str) -> Option<u32> {
        // entry 0 is its own parent
        (1..self.len() as u32).find(|&e| self.parents[e as usize] == parent && self.is_dir(e) && !self.is_dead(e) && self.folded_name(e) == name.as_bytes())
    }

    /// The security descriptor of folder `e` and its position, which stays the same within an epoch.
    pub(crate) fn descriptor(&self, e: u32) -> (usize, Option<&Descriptor>) {
        let at = self.security[e as usize] as usize;
        (at, self.descriptors[at].as_ref())
    }

    pub(crate) fn descriptor_count(&self) -> usize {
        self.descriptors.len()
    }

    pub fn path(&self, e: u32) -> String {
        let (mut parts, mut at) = (vec![], e);
        while at != 0 && parts.len() < MAX_DEPTH {
            parts.push(self.name(at));
            at = self.parent(at);
        }
        let mut path = format!("{}:", self.drive);
        for p in parts.iter().rev() {
            path.push('\\');
            path.push_str(p);
        }
        if parts.is_empty() {
            path.push('\\');
        }
        path
    }

    /// Bytes of memory held, leaving out the few held by small tables.
    pub fn memory(&self) -> usize {
        let words = self.starts.capacity() + self.parents.capacity() + self.times.capacity() + self.security.capacity() + self.entry_of.capacity() + 2 * self.more.capacity();
        self.text.capacity() + self.folded.capacity() + 4 * words + self.flags.capacity()
    }

    pub fn read(drive: char, workers: usize) -> Result<Self, String> {
        let table = Table::open(drive)?;
        let batches = table.read(workers, Batch::parse).map_err(|e| format!("{drive}: reading the file table failed: {e}"))?;
        Self::build(drive, table.records(), batches)
    }

    fn build(drive: char, records: usize, batches: Vec<Batch>) -> Result<Self, String> {
        // sequence numbers tell a live parent from a record that has since been reused for another file
        let (mut seqs, mut dirs, mut times, mut security) = (vec![0u16; records], vec![false; records], vec![0; records], HashMap::new());
        for r in batches.iter().flat_map(|b| &b.records) {
            seqs[r.record as usize] = r.seq;
            dirs[r.record as usize] = r.dir;
            times[r.record as usize] = r.time;
            if r.dir {
                security.insert(r.record, r.security);
            }
        }
        let live = |r: u64| {
            let (rec, seq) = ntfs::split_ref(r);
            (seqs.get(rec as usize) == Some(&seq) && seq != 0).then_some(rec as u32)
        };
        let total: usize = 1 + batches.iter().map(|b| b.names.len()).sum::<usize>();
        let bytes: usize = 1 + batches.iter().map(|b| b.text.len()).sum::<usize>();
        if bytes + SPARE_BYTES >= NONE as usize {
            return Err(format!("{drive}: too many files for this index"));
        }
        let mut v = Self::empty(drive, total, bytes, records);
        v.security[0] = v.descriptor_slot(security.get(&ROOT_RECORD).copied().unwrap_or(0));
        // first pass: names, with the parent still a record number
        for b in batches {
            let mut from = 0;
            for n in &b.names {
                let to = n.end as usize;
                let (text, folded) = (&b.text[from..to], &b.folded[from..to]);
                from = to;
                let (Some(rec), Some(parent)) = (live(n.file), live(n.parent)) else { continue };
                if rec < RESERVED_RECORDS {
                    continue;
                }
                let dir = dirs[rec as usize];
                let slot = if dir { v.descriptor_slot(security[&rec]) } else { 0 };
                let e = v.push_raw(text, folded, parent, dir, slot, times[rec as usize]);
                v.link(rec, e);
            }
        }
        // second pass: parents become entry numbers
        for p in &mut v.parents[1..] {
            *p = v.entry_of[*p as usize];
        }
        Ok(v.packed())
    }

    fn push(&mut self, name: &str, parent: u32, dir: bool, time: u32) -> u32 {
        let mut text = name.to_string();
        let mut folded: String = name.chars().map(fold).collect();
        text.push('\0');
        folded.push('\0');
        self.push_raw(text.as_bytes(), folded.as_bytes(), parent, dir, 0, time)
    }

    /// `text` and `folded` end in a NUL.
    fn push_raw(&mut self, text: &[u8], folded: &[u8], parent: u32, dir: bool, security: u32, time: u32) -> u32 {
        self.text.extend_from_slice(text);
        self.folded.extend_from_slice(folded);
        self.starts.push(self.text.len() as u32);
        self.parents.push(parent);
        self.flags.push(if dir { DIR } else { 0 });
        self.security.push(security);
        self.times.push(time);
        self.parents.len() as u32 - 1
    }

    /// Makes `e` an entry of the file in record `rec`.
    fn link(&mut self, rec: u32, e: u32) {
        let rec = rec as usize;
        if rec >= self.entry_of.len() {
            self.entry_of.resize(rec + 1 + SPARE_ENTRIES, NONE);
        }
        let before = std::mem::replace(&mut self.entry_of[rec], e);
        if before != NONE {
            self.more.insert(e, before);
        }
    }

    /// Every entry of the file in record `rec`.
    fn entries(&self, rec: u32) -> Vec<u32> {
        let first = self.entry_of.get(rec as usize).copied().filter(|e| *e != NONE);
        std::iter::successors(first, |e| self.more.get(e).copied()).collect()
    }

    fn kill(&mut self, e: u32) {
        let span = self.span(e);
        self.folded[span].fill(0);
        self.flags[e as usize] |= DEAD;
    }

    fn descriptor_slot(&mut self, id: u32) -> u32 {
        if id == 0 {
            return 0;
        }
        *self.descriptor_of.entry(id).or_insert_with(|| {
            self.descriptors.push(None);
            self.descriptors.len() as u32 - 1
        })
    }

    pub(crate) fn has_descriptor(&self, id: u32) -> bool {
        self.descriptor_of.get(&id).is_some_and(|at| self.descriptors[*at as usize].is_some())
    }

    pub(crate) fn set_descriptor(&mut self, id: u32, d: Descriptor) {
        let at = self.descriptor_slot(id) as usize;
        if at != 0 && self.descriptors[at].as_ref() != Some(&d) {
            self.descriptors[at] = Some(d);
            self.epoch = new_epoch();
        }
    }

    /// For every security descriptor still to be read, up to `most` records of folders that have it.
    pub(crate) fn unread_descriptors(&self, most: usize) -> HashMap<u32, Vec<u32>> {
        let id_at: HashMap<u32, u32> = self.descriptor_of.iter().map(|(id, at)| (*at, *id)).collect();
        let mut out: HashMap<u32, Vec<u32>> = HashMap::new();
        for (rec, &e) in self.entry_of.iter().enumerate() {
            if e == NONE || !self.is_dir(e) {
                continue;
            }
            let at = self.security[e as usize];
            if at != 0 && self.descriptors[at as usize].is_none() {
                let records = out.entry(id_at[&at]).or_default();
                if records.len() < most {
                    records.push(rec as u32);
                }
            }
        }
        out
    }

    /// The entry of the folder in record `rec`.
    pub(crate) fn folder(&self, rec: u32) -> Option<u32> {
        self.entry_of.get(rec as usize).copied().filter(|e| *e != NONE && self.is_dir(*e))
    }

    /// Makes the index agree with what is now known about one file. Names in folders that are not in the index are left out.
    pub(crate) fn apply(&mut self, f: &Facts) {
        if f.record == ROOT_RECORD {
            let slot = self.descriptor_slot(f.security);
            if self.security[0] != slot {
                self.security[0] = slot;
                self.epoch = new_epoch();
            }
        }
        if f.record < RESERVED_RECORDS {
            return;
        }
        let mut wanted: Vec<(u32, &str)> = f.names.iter().filter_map(|(p, n)| Some((self.folder(*p)?, n.as_str()))).collect();
        if f.dir {
            wanted.truncate(1);
        }
        let before = self.entries(f.record);
        let mut keep = vec![];
        for &e in &before {
            let same = wanted.iter().position(|(p, n)| self.is_dir(e) == f.dir && self.parent(e) == *p && self.name(e) == *n);
            if let Some(i) = same {
                wanted.swap_remove(i);
                keep.push(e);
            }
        }
        if keep.len() != before.len() || !wanted.is_empty() {
            for e in &before {
                self.more.remove(e);
            }
            if let Some(slot) = self.entry_of.get_mut(f.record as usize) {
                *slot = NONE;
            }
            for (parent, name) in wanted {
                let e = self.push(name, parent, f.dir, f.time);
                keep.push(e);
                if let Some(&old) = before.first().filter(|old| f.dir && self.is_dir(**old)) {
                    // a renamed or moved folder takes its contents along
                    for p in &mut self.parents {
                        if *p == old {
                            *p = e;
                        }
                    }
                    self.epoch = new_epoch();
                }
            }
            for e in before {
                if !keep.contains(&e) {
                    self.kill(e);
                }
            }
            for &e in &keep {
                self.link(f.record, e);
            }
        }
        for &e in &keep {
            self.times[e as usize] = f.time;
        }
        if f.dir && let Some(&e) = keep.first() {
            let slot = self.descriptor_slot(f.security);
            if std::mem::replace(&mut self.security[e as usize], slot) != slot {
                self.epoch = new_epoch();
            }
        }
    }

    /// Whether it is time to use `packed`.
    pub(crate) fn is_full(&self) -> bool {
        self.parents.capacity() - self.len() < SPARE_ENTRIES / 8 || self.text.capacity() - self.text.len() < SPARE_BYTES / 8
    }

    /// A copy without removed entries and those that do not lead up to the root, and with room for new ones.
    pub(crate) fn packed(&self) -> Self {
        const UNKNOWN: u8 = 0;
        const GOOD: u8 = 1;
        const LOST: u8 = 2;
        const VISITING: u8 = 3;
        let mut state = vec![UNKNOWN; self.len()];
        state[0] = GOOD;
        let mut trail = vec![];
        for e in 0..self.len() as u32 {
            let mut at = e;
            let end = loop {
                if at == NONE || self.is_dead(at) {
                    break LOST;
                }
                match state[at as usize] {
                    UNKNOWN => {
                        state[at as usize] = VISITING;
                        trail.push(at);
                        at = self.parents[at as usize];
                    }
                    VISITING => break LOST, // a loop, in a damaged table
                    s => break s,
                }
            };
            for t in trail.drain(..) {
                state[t as usize] = end;
            }
        }
        let mut out = Self::empty(self.drive, self.len() + SPARE_ENTRIES, self.text.len() + SPARE_BYTES, self.entry_of.len());
        out.descriptors.clone_from(&self.descriptors);
        out.descriptor_of.clone_from(&self.descriptor_of);
        out.security[0] = self.security[0];
        let mut moved = vec![NONE; self.len()];
        moved[0] = 0;
        for e in 1..self.len() {
            if state[e] == GOOD {
                let span = self.starts[e] as usize..self.starts[e + 1] as usize;
                moved[e] = out.push_raw(&self.text[span.clone()], &self.folded[span], self.parents[e], self.flags[e] & DIR != 0, self.security[e], self.times[e]);
            }
        }
        for p in &mut out.parents {
            *p = moved[*p as usize];
        }
        for rec in RESERVED_RECORDS..self.entry_of.len() as u32 {
            for e in self.entries(rec) {
                if moved[e as usize] != NONE {
                    out.link(rec, moved[e as usize]);
                }
            }
        }
        out
    }

    /// A drive made of (parent entry, is a folder, name), for tests. Entry numbers start at 1; 0 is the root. Entry `e` is in
    /// record 100 + e.
    #[cfg(test)]
    pub(crate) fn of(drive: char, files: &[(u32, bool, &str)]) -> Self {
        let mut v = Self::empty(drive, 0, 0, 100);
        for (parent, dir, name) in files {
            let e = v.push(name, *parent, *dir, 0);
            v.link(100 + e, e);
        }
        v
    }

    #[cfg(test)]
    pub(crate) fn set_time(&mut self, e: u32, time: u32) {
        self.times[e as usize] = time;
    }

    /// Every live path in order, for tests.
    #[cfg(test)]
    pub(crate) fn paths(&self) -> Vec<String> {
        let mut p: Vec<_> = (1..self.len() as u32).filter(|e| !self.is_dead(*e)).map(|e| self.path(e)).collect();
        p.sort();
        p
    }
}

/// A name in a batch. It starts where the one before it ends.
struct Name {
    file: u64,
    parent: u64,
    end: u32,
}

/// A file's own record.
struct Own {
    record: u32,
    seq: u16,
    dir: bool,
    security: u32,
    time: u32,
}

/// What one read of the file table holds.
struct Batch {
    records: Vec<Own>,
    names: Vec<Name>,
    text: Vec<u8>,
    folded: Vec<u8>,
}

impl Batch {
    fn parse(first: u64, size: usize, raw: &mut [u8]) -> Self {
        let mut b = Self { records: vec![], names: vec![], text: vec![], folded: vec![] };
        for (i, r) in raw.chunks_exact_mut(size).enumerate() {
            let rec = first + i as u64;
            if ntfs::fixup(r).is_none() {
                continue;
            }
            let Some(h) = ntfs::header(r) else { continue };
            let file = if h.base == 0 {
                b.records.push(Own { record: rec as u32, seq: h.seq, dir: h.dir, security: if h.dir { ntfs::security_id(r, rec as u32) } else { 0 }, time: minutes(ntfs::changed(r)) });
                rec | u64::from(h.seq) << 48
            } else {
                h.base // the names of an extension record belong to the file it extends
            };
            for (parent, name) in ntfs::names(r) {
                let mut utf8 = [0; 4];
                for c in ntfs::text(name) {
                    b.text.extend_from_slice(c.encode_utf8(&mut utf8).as_bytes());
                    b.folded.extend_from_slice(fold(c).encode_utf8(&mut utf8).as_bytes());
                }
                b.text.push(0);
                b.folded.push(0);
                b.names.push(Name { file, parent, end: b.text.len() as u32 });
            }
        }
        b
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ntfs::tests::record;

    fn reference(rec: u64, seq: u64) -> u64 {
        seq << 48 | rec
    }

    #[test]
    fn a_table_becomes_paths() {
        let root = reference(5, 5);
        let mut table = vec![vec![0u8; 1024]; 40];
        table[0] = record(1, 1, 0, &[(root, 3, "$MFT")]);
        table[5] = record(5, 3, 0, &[(root, 3, ".")]);
        table[20] = record(2, 1, 0, &[(reference(30, 7), 1, "Ünïcode ИМЯ.TXT")]); // before its folder
        table[30] = record(7, 3, 0, &[(root, 1, "Folder")]);
        table[31] = record(1, 1, 0, &[(root, 1, "link one")]);
        table[32] = record(9, 1, reference(31, 1), &[(reference(30, 7), 1, "link two")]); // extension record
        table[33] = record(1, 1, 0, &[(reference(30, 6), 1, "stale parent")]);
        table[34] = record(1, 3, 0, &[(reference(35, 1), 1, "loop a")]);
        table[35] = record(1, 3, 0, &[(reference(34, 1), 1, "loop b")]);
        table[36] = record(1, 0, 0, &[(root, 1, "deleted")]);
        table[37] = record(1, 1, 0, &[(root, 1, "last")]);
        let mut raw = table.concat();
        let (a, b) = raw.split_at_mut(25 * 1024);
        let mut v = Volume::build('C', 40, vec![Batch::parse(0, 1024, a), Batch::parse(25, 1024, b)]).unwrap();
        let paths: Vec<_> = (0..v.len() as u32).map(|e| v.path(e)).collect();
        assert_eq!(paths, ["C:\\", "C:\\Folder\\Ünïcode ИМЯ.TXT", "C:\\Folder", "C:\\link one", "C:\\Folder\\link two", "C:\\last"]);
        assert_eq!(v.folded_name(1), "ünïcode имя.txt".as_bytes());
        assert!(v.is_dir(2) && !v.is_dir(1));
        // both names of the hard link are known to belong to record 31
        v.apply(&gone(31));
        assert_eq!(v.paths(), ["C:\\Folder", "C:\\Folder\\Ünïcode ИМЯ.TXT", "C:\\last"]);
    }

    #[test]
    fn times_follow_the_file() {
        let mut v = Volume::of('C', &[(0, true, "a"), (0, false, "x")]);
        v.apply(&Facts { time: 7, ..facts(102, false, &[(5, "x"), (101, "link")]) });
        let times = |v: &Volume| (1..v.len() as u32).filter(|e| !v.is_dead(*e) && !v.is_dir(*e)).map(|e| v.time(e)).collect::<Vec<_>>();
        assert_eq!(times(&v), [7, 7]);
        let epoch = v.epoch();
        v.apply(&Facts { time: 9, ..facts(102, false, &[(5, "x"), (101, "link")]) });
        assert_eq!((times(&v), times(&v.packed()), v.epoch()), (vec![9, 9], vec![9, 9], epoch));
    }

    #[test]
    fn folding_never_changes_a_length() {
        for c in (0..=0x10FFFF).filter_map(char::from_u32) {
            assert_eq!(fold(c).len_utf8(), c.len_utf8(), "{c:?}");
        }
    }

    fn gone(record: u32) -> Facts {
        Facts { record, seq: 0, dir: false, security: 0, time: 0, names: vec![] }
    }

    fn facts(record: u32, dir: bool, names: &[(u32, &str)]) -> Facts {
        Facts { record, seq: 1, dir, security: 0, time: 0, names: names.iter().map(|(p, n)| (*p, n.to_string())).collect() }
    }

    #[test]
    fn changes_are_applied_and_repeating_them_changes_nothing() {
        let mut v = Volume::of('C', &[(0, true, "a"), (1, true, "b"), (2, false, "file"), (0, false, "old")]);
        let steps = [
            (facts(700_000, false, &[(5, "new")]), vec!["a", "a\\b", "a\\b\\file", "new", "old"]),
            (facts(101, true, &[(5, "A")]), vec!["A", "A\\b", "A\\b\\file", "new", "old"]), // only the case changes
            (facts(102, true, &[(5, "moved")]), vec!["A", "moved", "moved\\file", "new", "old"]),
            (facts(103, false, &[(102, "file"), (5, "link"), (101, "link")]), vec!["A", "A\\link", "link", "moved", "moved\\file", "new", "old"]),
            (facts(103, false, &[(5, "link")]), vec!["A", "link", "moved", "new", "old"]),
            (gone(104), vec!["A", "link", "moved", "new"]),
            (facts(104, true, &[(102, "reused")]), vec!["A", "link", "moved", "moved\\reused", "new"]),
            (facts(105, false, &[(999, "in an unknown folder")]), vec!["A", "link", "moved", "moved\\reused", "new"]),
        ];
        for (f, want) in steps {
            let want: Vec<_> = want.iter().map(|w| format!("C:\\{w}")).collect();
            v.apply(&f);
            assert_eq!(v.paths(), want);
            let (len, epoch) = (v.len(), v.epoch());
            v.apply(&f);
            assert_eq!((v.paths(), v.len(), v.epoch()), (want.clone(), len, epoch), "applied twice");
            v = v.packed();
            assert_eq!(v.paths(), want, "packed");
        }
        assert_eq!(v.len(), 6, "removed entries are gone after packing");
        assert!(!v.is_full());
    }
}
