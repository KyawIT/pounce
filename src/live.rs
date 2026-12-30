//! Keeps the index of every drive in step with the drive.
//!
//! The change journal only says which files to look at; what holds for them is then read from the file system. So it does no
//! harm to see a change twice, or late.

use crate::{
    index::{Descriptor, Volume},
    ntfs::OWN_DESCRIPTOR,
    volume::{Facts, Records, open_drive},
};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io,
    mem::size_of,
    os::windows::io::{AsRawHandle, FromRawHandle},
    ptr,
    sync::{Arc, RwLock},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Foundation::{INVALID_HANDLE_VALUE, LUID},
    Security::{
        AdjustTokenPrivileges, DACL_SECURITY_INFORMATION, GROUP_SECURITY_INFORMATION, GetKernelObjectSecurity, LABEL_SECURITY_INFORMATION, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, OWNER_SECURITY_INFORMATION, SE_PRIVILEGE_ENABLED,
        TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
    },
    Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_DESCRIPTOR, FILE_ID_DESCRIPTOR_0, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdType, OpenFileById, READ_CONTROL},
    System::{
        IO::DeviceIoControl,
        Ioctl::{
            FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_USN_JOURNAL, READ_USN_JOURNAL_DATA_V0, USN_JOURNAL_DATA_V0, USN_REASON_BASIC_INFO_CHANGE, USN_REASON_DATA_EXTEND, USN_REASON_DATA_OVERWRITE, USN_REASON_DATA_TRUNCATION, USN_REASON_FILE_CREATE, USN_REASON_FILE_DELETE, USN_REASON_HARD_LINK_CHANGE, USN_REASON_RENAME_NEW_NAME, USN_REASON_RENAME_OLD_NAME,
            USN_REASON_SECURITY_CHANGE,
        },
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

/// Pause after the first change, so that a burst is handled together.
const GATHER: Duration = Duration::from_millis(50);
/// Changes this much older than the start of a scan are looked at again: Windows may not have written them to the disk yet when
/// the scan read it.
const OVERLAP: Duration = Duration::from_secs(120);
const RETRY: Duration = Duration::from_secs(60);
/// Files updated in one go; searches wait that long at most.
const BATCH: usize = 1000;

pub type Log = Arc<dyn Fn(&str) + Send + Sync>;

/// A drive and its index, which is None until the first scan is done.
pub struct Slot {
    pub drive: char,
    pub volume: RwLock<Option<Volume>>,
}

/// Starts a thread per drive that builds its index and then keeps it up to date for as long as the process runs.
pub fn follow(drives: Vec<char>, workers: usize, log: Log) -> Arc<Vec<Slot>> {
    if let Err(e) = enable_backup_privilege() {
        log(&format!("cannot enable the backup privilege, so some folders will stay hidden: {e}"));
    }
    let slots: Arc<Vec<Slot>> = Arc::new(drives.into_iter().map(|drive| Slot { drive, volume: RwLock::new(None) }).collect());
    for i in 0..slots.len() {
        let (slots, log) = (slots.clone(), log.clone());
        thread::spawn(move || {
            let slot = &slots[i];
            loop {
                let Err(e) = follow_drive(slot, workers, &log);
                match e {
                    Stop::Rescan(why) => log(&format!("{}: scanning again: {why}", slot.drive)),
                    Stop::Failed(why) => {
                        log(&format!("{why}; trying again in {} s", RETRY.as_secs()));
                        // better no answer than one that grows wrong unnoticed
                        *slot.volume.write().unwrap() = None;
                        thread::sleep(RETRY);
                    }
                }
            }
        });
    }
    slots
}

enum Stop {
    /// changes were missed
    Rescan(String),
    Failed(String),
}

fn follow_drive(slot: &Slot, workers: usize, log: &Log) -> Result<std::convert::Infallible, Stop> {
    let drive = slot.drive;
    let failed = |e: io::Error| Stop::Failed(format!("{drive}: {e}"));
    let started = (Instant::now(), SystemTime::now());
    let mut journal = Journal::open(drive).map_err(Stop::Failed)?;
    let records = Records::open(drive).map_err(Stop::Failed)?;
    let mut v = Volume::read(drive, workers).map_err(Stop::Failed)?;
    let mut unread = 0;
    for (id, examples) in v.unread_descriptors(4) {
        match examples.iter().find_map(|rec| read_descriptor(&records, *rec, id)) {
            Some(d) => v.set_descriptor(id, d),
            None => unread += 1,
        }
    }
    // what changed meanwhile, before anyone gets to see the index
    let since = filetime(started.1 - OVERLAP);
    let own = RwLock::new(Some(v));
    let mut caught_up = 0;
    loop {
        let changes = journal.read(false)?;
        if changes.is_empty() && journal.at_end {
            break;
        }
        let recent: Vec<Change> = changes.into_iter().filter(|c| c.time >= since).collect();
        caught_up += recent.len();
        update(&own, &records, &recent).map_err(failed)?;
    }
    let v = own.into_inner().unwrap();
    let (names, memory) = v.as_ref().map_or((0, 0), |v| (v.len(), v.memory() >> 20));
    *slot.volume.write().unwrap() = v;
    log(&format!("{drive}: ready with {names} names in {:.1} s, {memory} MB; {caught_up} recent changes looked at, {unread} security descriptors unreadable", started.0.elapsed().as_secs_f64()));
    loop {
        let mut changes = journal.read(true)?;
        thread::sleep(GATHER);
        while !journal.at_end && changes.len() < 20 * BATCH {
            changes.extend(journal.read(false)?);
        }
        update(&slot.volume, &records, &changes).map_err(failed)?;
    }
}

/// Brings the index up to date for the files in `changes`. Only the thread that follows the drive may call this: it relies on
/// nobody else writing.
fn update(volume: &RwLock<Option<Volume>>, records: &Records, changes: &[Change]) -> io::Result<()> {
    // first change of each file, in order; and the sequence number it had when it was deleted, if it was
    let (mut order, mut deleted) = (vec![], HashMap::new());
    for c in changes {
        let last = deleted.entry(c.record).or_insert_with(|| {
            order.push(c.record);
            None
        });
        if c.deleted {
            *last = Some(c.seq);
        }
    }
    for part in order.chunks(BATCH) {
        // everything slow happens under the read lock, which searches share
        let (facts, descriptors, packed) = {
            let guard = volume.read().unwrap();
            let Some(v) = guard.as_ref() else { return Ok(()) };
            let (mut facts, mut done, mut descriptors) = (vec![], HashSet::new(), HashMap::new());
            for &rec in part {
                look(v, records, rec, &deleted, &mut done, &mut facts, 0)?;
            }
            for f in &mut facts {
                // the security of a folder may change between the two looks at it
                for _ in 0..3 {
                    // one that a folder keeps to itself can change without getting another number
                    let known = f.security & OWN_DESCRIPTOR == 0 && v.has_descriptor(f.security);
                    if !f.dir || f.security == 0 || known || descriptors.contains_key(&f.security) {
                        break;
                    }
                    if let Some(d) = read_descriptor(records, f.record, f.security) {
                        descriptors.insert(f.security, d);
                        break;
                    }
                    let now = records.facts(f.record)?;
                    if now.names.is_empty() {
                        break; // deleted meanwhile, which the journal will tell
                    }
                    f.security = now.security;
                }
            }
            (facts, descriptors, v.is_full().then(|| v.packed()))
        };
        let mut guard = volume.write().unwrap();
        let old = match packed {
            Some(p) => guard.replace(p),
            None => None,
        };
        if let Some(v) = guard.as_mut() {
            for (id, d) in descriptors {
                v.set_descriptor(id, d);
            }
            for f in &facts {
                v.apply(f);
            }
        }
        drop(guard);
        drop(old); // freeing it takes a while: not under the lock
    }
    Ok(())
}

/// Adds the facts about `rec` to `out`, after those about folders above it that the index does not know yet.
fn look(v: &Volume, records: &Records, rec: u32, deleted: &HashMap<u32, Option<u16>>, done: &mut HashSet<u32>, out: &mut Vec<Facts>, depth: usize) -> io::Result<()> {
    if depth > 256 || !done.insert(rec) {
        return Ok(());
    }
    let mut f = match records.facts(rec) {
        Ok(f) => f,
        // caught in the middle of a change or damaged: leave what is known
        Err(e) if e.kind() == io::ErrorKind::InvalidData => return Ok(()),
        Err(e) => return Err(e),
    };
    if deleted.get(&rec).is_some_and(|seq| *seq == Some(f.seq)) {
        f.names.clear(); // the deletion is logged, but still under way
    }
    for (parent, _) in &f.names {
        if v.folder(*parent).is_none() {
            look(v, records, *parent, deleted, done, out, depth + 1)?;
        }
    }
    out.push(f);
    Ok(())
}

/// The security descriptor with this id, read from a folder that is known to have it. None when that is no longer so.
fn read_descriptor(records: &Records, rec: u32, id: u32) -> Option<Descriptor> {
    let before = records.facts(rec).ok().filter(|f| f.security == id)?;
    let reference = u64::from(rec) | u64::from(before.seq) << 48;
    let which = FILE_ID_DESCRIPTOR { dwSize: size_of::<FILE_ID_DESCRIPTOR>() as u32, Type: FileIdType, Anonymous: FILE_ID_DESCRIPTOR_0 { FileId: reference as i64 } };
    let folder = unsafe {
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
        let h = OpenFileById(records.file().as_raw_handle(), &which, READ_CONTROL, share, ptr::null(), FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
        if h == INVALID_HANDLE_VALUE {
            return None;
        }
        File::from_raw_handle(h)
    };
    let parts = OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION | LABEL_SECURITY_INFORMATION;
    let mut d: Descriptor = vec![0; 1 << 13]; // 64 KB, the most a security descriptor can take
    let mut len = 0;
    if unsafe { GetKernelObjectSecurity(folder.as_raw_handle(), parts, d.as_mut_ptr().cast(), 8 * d.len() as u32, &mut len) } == 0 {
        return None;
    }
    d.truncate(len.div_ceil(8) as usize);
    d.shrink_to_fit();
    let after = records.facts(rec).ok()?;
    (after.security == id && after.seq == before.seq).then_some(d)
}

/// Lets the service read the permissions of folders that are closed to it.
fn enable_backup_privilege() -> io::Result<()> {
    unsafe {
        let mut token = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = File::from_raw_handle(token); // closes it
        let name: Vec<u16> = "SeBackupPrivilege\0".encode_utf16().collect();
        let mut luid = LUID::default();
        if LookupPrivilegeValueW(ptr::null(), name.as_ptr(), &mut luid) == 0 {
            return Err(io::Error::last_os_error());
        }
        let new = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }] };
        let ok = AdjustTokenPrivileges(token.as_raw_handle(), 0, &new, 0, ptr::null_mut(), ptr::null_mut());
        // it also succeeds when the privilege is not there to be enabled, and only the error code tells
        match io::Error::last_os_error() {
            e if ok == 0 || e.raw_os_error() != Some(0) => Err(e),
            _ => Ok(()),
        }
    }
}

/// As the change journal counts time: 100 ns steps since 1601.
pub(crate) fn filetime(t: SystemTime) -> i64 {
    let since_1970 = t.duration_since(UNIX_EPOCH).unwrap_or_default();
    (since_1970.as_nanos() / 100) as i64 + 116_444_736_000_000_000
}

#[derive(Debug, PartialEq, Eq)]
struct Change {
    record: u32,
    seq: u16,
    time: i64,
    deleted: bool,
}

/// The list Windows keeps of changes to a drive.
struct Journal {
    drive: char,
    file: File,
    id: u64,
    next: i64,
    /// where the list ended when it was opened
    opened_at: i64,
    /// whether the last read found nothing more
    at_end: bool,
    buf: Vec<u64>,
}

impl Journal {
    /// Starts at the oldest change still listed.
    fn open(drive: char) -> Result<Self, String> {
        let file = open_drive(drive, 0)?;
        let data = Self::query(&file, drive)?;
        Ok(Self { drive, file, id: data.UsnJournalID, next: data.FirstUsn, opened_at: data.NextUsn, at_end: false, buf: vec![0; 1 << 15] })
    }

    fn query(file: &File, drive: char) -> Result<USN_JOURNAL_DATA_V0, String> {
        const ERROR_JOURNAL_NOT_ACTIVE: i32 = 1179;
        let mut data = USN_JOURNAL_DATA_V0::default();
        let mut n = 0;
        let ok = unsafe { DeviceIoControl(file.as_raw_handle(), FSCTL_QUERY_USN_JOURNAL, ptr::null(), 0, (&raw mut data).cast(), size_of::<USN_JOURNAL_DATA_V0>() as u32, &mut n, ptr::null_mut()) };
        if ok == 0 {
            let e = io::Error::last_os_error();
            return Err(if e.raw_os_error() == Some(ERROR_JOURNAL_NOT_ACTIVE) {
                format!("{drive}: Windows keeps no change journal for this drive; \"fsutil usn createjournal m=33554432 a=8388608 {drive}:\" turns it on")
            } else {
                format!("{drive}: cannot open the change journal: {e}")
            });
        }
        Ok(data)
    }

    /// The next changes that matter to the index; with `wait`, at least one.
    fn read(&mut self, wait: bool) -> Result<Vec<Change>, Stop> {
        const ERROR_JOURNAL_DELETE_IN_PROGRESS: i32 = 1178;
        const ERROR_JOURNAL_NOT_ACTIVE: i32 = 1179;
        const ERROR_JOURNAL_ENTRY_DELETED: i32 = 1181;
        const ERROR_INVALID_PARAMETER: i32 = 87; // the journal has been made anew
        loop {
            let input = READ_USN_JOURNAL_DATA_V0 {
                StartUsn: self.next,
                ReasonMask: USN_REASON_FILE_CREATE
                    | USN_REASON_FILE_DELETE
                    | USN_REASON_RENAME_OLD_NAME
                    | USN_REASON_RENAME_NEW_NAME
                    | USN_REASON_HARD_LINK_CHANGE
                    | USN_REASON_SECURITY_CHANGE
                    // these for the time of the last change
                    | USN_REASON_DATA_EXTEND
                    | USN_REASON_DATA_OVERWRITE
                    | USN_REASON_DATA_TRUNCATION
                    | USN_REASON_BASIC_INFO_CHANGE,
                ReturnOnlyOnClose: 0,
                Timeout: 0,
                BytesToWaitFor: u64::from(wait),
                UsnJournalID: self.id,
            };
            let mut n = 0;
            let ok = unsafe {
                DeviceIoControl(self.file.as_raw_handle(), FSCTL_READ_USN_JOURNAL, (&raw const input).cast(), size_of::<READ_USN_JOURNAL_DATA_V0>() as u32, self.buf.as_mut_ptr().cast(), 8 * self.buf.len() as u32, &mut n, ptr::null_mut())
            };
            if ok == 0 {
                let e = io::Error::last_os_error();
                if e.raw_os_error() == Some(ERROR_JOURNAL_ENTRY_DELETED) && self.next < self.opened_at {
                    // Windows drops the oldest changes now and then; no harm when they are from before the scan
                    let now = Self::query(&self.file, self.drive).map_err(Stop::Failed)?;
                    if now.UsnJournalID == self.id && now.FirstUsn > self.next && now.FirstUsn <= self.opened_at {
                        self.next = now.FirstUsn;
                        continue;
                    }
                }
                return Err(match e.raw_os_error() {
                    Some(ERROR_JOURNAL_ENTRY_DELETED | ERROR_INVALID_PARAMETER) => Stop::Rescan(format!("changes were missed ({e})")),
                    Some(ERROR_JOURNAL_DELETE_IN_PROGRESS | ERROR_JOURNAL_NOT_ACTIVE) => Stop::Failed(format!("{}: the change journal was turned off", self.drive)),
                    _ => Stop::Failed(format!("{}: cannot read the change journal: {e}", self.drive)),
                });
            }
            let bytes: Vec<u8> = self.buf[..(n as usize).div_ceil(8)].iter().flat_map(|w| w.to_le_bytes()).take(n as usize).collect();
            let Some((next, list)) = bytes.split_first_chunk::<8>() else { return Err(Stop::Failed("the change journal gave no answer".into())) };
            let next = i64::from_le_bytes(*next);
            // records that do not match the mask still move the position on
            self.at_end = next == self.next;
            self.next = next;
            let changes = parse_changes(list);
            if !wait || !changes.is_empty() {
                return Ok(changes);
            }
        }
    }
}

/// Decodes USN_RECORD_V2 entries.
fn parse_changes(mut b: &[u8]) -> Vec<Change> {
    let mut out = vec![];
    while b.len() >= 60 {
        let u32_at = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
        let u64_at = |o: usize| u64::from_le_bytes(b[o..o + 8].try_into().unwrap());
        let len = u32_at(0) as usize;
        if len < 60 || len > b.len() {
            break;
        }
        if u16::from_le_bytes([b[4], b[5]]) == 2 {
            let (record, seq) = crate::ntfs::split_ref(u64_at(8));
            out.push(Change { record: record as u32, seq, time: u64_at(32) as i64, deleted: u32_at(40) & USN_REASON_FILE_DELETE != 0 });
        }
        b = &b[len..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_entries_are_decoded_and_damage_ends_the_list() {
        let entry = |reference: u64, reason: u32| {
            let mut b = vec![0u8; 64];
            b[0] = 64;
            b[4] = 2;
            b[8..16].copy_from_slice(&reference.to_le_bytes());
            b[32..40].copy_from_slice(&77u64.to_le_bytes());
            b[40..44].copy_from_slice(&reason.to_le_bytes());
            b
        };
        let mut b = [entry(3 << 48 | 41, USN_REASON_FILE_CREATE), entry(4 << 48 | 42, USN_REASON_FILE_DELETE | USN_REASON_FILE_CREATE)].concat();
        let want = [Change { record: 41, seq: 3, time: 77, deleted: false }, Change { record: 42, seq: 4, time: 77, deleted: true }];
        assert_eq!(parse_changes(&b), want);
        b[64] = 200;
        assert_eq!(parse_changes(&b), want[..1]);
        assert_eq!(parse_changes(&[]), []);
    }

    #[test]
    fn filetime_matches_windows() {
        assert_eq!(filetime(UNIX_EPOCH + Duration::from_secs(1)), 116_444_736_010_000_000);
    }
}
