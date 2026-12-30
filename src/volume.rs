//! Reading the file table ($MFT) of a mounted NTFS drive. The drive is only ever opened for reading.
//!
//! Adapted from WinRust (Copyright (c) 2026 Lemxy, MIT); see THIRD-PARTY-NOTICES.md.

use crate::{
    filter::minutes,
    ntfs::{self, List, Run},
};
use std::{
    fs::{File, OpenOptions},
    io,
    mem::size_of,
    os::windows::{fs::{FileExt, OpenOptionsExt}, io::AsRawHandle},
    ptr,
    sync::Mutex,
    thread,
};
use windows_sys::Win32::{
    Storage::FileSystem::{FILE_FLAG_SEQUENTIAL_SCAN, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW},
    System::{
        IO::DeviceIoControl,
        Ioctl::{FSCTL_GET_NTFS_FILE_RECORD, FSCTL_GET_NTFS_VOLUME_DATA, NTFS_FILE_RECORD_INPUT_BUFFER, NTFS_VOLUME_DATA_BUFFER},
    },
};

const DRIVE_FIXED: u32 = 3;
const ERROR_ACCESS_DENIED: i32 = 5;
/// Bytes per read. Large enough that a hard disk streams, small enough that all cores get work early.
const CHUNK: u64 = 2 << 20;

/// Letters of the fixed drives formatted with NTFS.
pub fn ntfs_drives() -> Vec<char> {
    let mask = unsafe { GetLogicalDrives() };
    ('A'..='Z')
        .enumerate()
        .filter(|(i, _)| mask & (1 << i) != 0)
        .map(|(_, d)| d)
        .filter(|d| {
            let root: Vec<u16> = format!("{d}:\\").encode_utf16().chain([0]).collect();
            let mut fs = [0u16; 16];
            let ok = unsafe {
                GetDriveTypeW(root.as_ptr()) == DRIVE_FIXED
                    && GetVolumeInformationW(root.as_ptr(), ptr::null_mut(), 0, ptr::null_mut(), ptr::null_mut(), ptr::null_mut(), fs.as_mut_ptr(), fs.len() as u32) != 0
            };
            ok && String::from_utf16_lossy(&fs).trim_end_matches('\0') == "NTFS"
        })
        .collect()
}

pub struct Table {
    file: File,
    /// (byte offset on the drive, first record number, bytes), each at most `CHUNK` long
    chunks: Vec<(u64, u64, usize)>,
    record: usize,
    pub bytes: u64,
}

/// A drive opened for reading single file records.
pub struct Records {
    file: File,
    record: usize,
    cluster: u64,
    table_bytes: u64,
}

/// What the file system says about one file right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    pub record: u32,
    pub seq: u16,
    pub dir: bool,
    pub security: u32,
    /// when it was last changed, in minutes since 1601
    pub time: u32,
    /// (record number of the folder, name); empty when the file is gone
    pub names: Vec<(u32, String)>,
}

/// Opens a drive itself, as opposed to a file on it.
pub(crate) fn open_drive(drive: char, flags: u32) -> Result<File, String> {
    OpenOptions::new().read(true).custom_flags(flags).open(format!("\\\\.\\{drive}:")).map_err(|e| {
        if e.raw_os_error() == Some(ERROR_ACCESS_DENIED) {
            format!("{drive}: access denied. Reading the drive index needs a terminal opened with \"Run as administrator\".")
        } else {
            format!("{drive}: cannot open the drive: {e}")
        }
    })
}

impl Records {
    pub fn open(drive: char) -> Result<Self, String> {
        let file = open_drive(drive, FILE_FLAG_SEQUENTIAL_SCAN)?;
        let mut vd = NTFS_VOLUME_DATA_BUFFER::default();
        let mut n = 0u32;
        let ok = unsafe {
            DeviceIoControl(file.as_raw_handle(), FSCTL_GET_NTFS_VOLUME_DATA, ptr::null(), 0, (&raw mut vd).cast(), size_of::<NTFS_VOLUME_DATA_BUFFER>() as u32, &mut n, ptr::null_mut())
        };
        if ok == 0 {
            return Err(format!("{drive}: cannot read the NTFS details: {}", io::Error::last_os_error()));
        }
        let (record, cluster) = (vd.BytesPerFileRecordSegment as usize, u64::from(vd.BytesPerCluster));
        let table_bytes = u64::try_from(vd.MftValidDataLength).unwrap_or(0);
        if record < 512 || !record.is_power_of_two() || record as u64 > CHUNK || cluster == 0 || table_bytes == 0 {
            return Err(format!("{drive}: unexpected NTFS layout"));
        }
        Ok(Self { file, record, cluster, table_bytes })
    }

    pub(crate) fn file(&self) -> &File {
        &self.file
    }

    /// One record through the file system, which knows changes that are not on the disk yet and hands the record back with the
    /// fixups already undone. None when it is not in use.
    fn get(&self, rec: u64) -> io::Result<Option<Vec<u8>>> {
        const HEAD: usize = 12; // FileReferenceNumber: i64, FileRecordLength: u32
        const ERROR_INVALID_PARAMETER: i32 = 87; // past the end of the table
        let input = NTFS_FILE_RECORD_INPUT_BUFFER { FileReferenceNumber: rec as i64 };
        let mut out = vec![0u8; HEAD + self.record + 4];
        let mut n = 0u32;
        let ok = unsafe {
            DeviceIoControl(self.file.as_raw_handle(), FSCTL_GET_NTFS_FILE_RECORD, (&raw const input).cast(), size_of::<NTFS_FILE_RECORD_INPUT_BUFFER>() as u32, out.as_mut_ptr().cast(), out.len() as u32, &mut n, ptr::null_mut())
        };
        if ok == 0 {
            let e = io::Error::last_os_error();
            return if e.raw_os_error() == Some(ERROR_INVALID_PARAMETER) { Ok(None) } else { Err(e) };
        }
        // for an unused record Windows returns the nearest one below it
        let got = u64::from_le_bytes(out[..8].try_into().unwrap()) & ntfs::RECORD_MASK;
        Ok((got == rec).then(|| out[HEAD..HEAD + self.record].to_vec()))
    }

    /// The other records that hold attributes of type `ty` of the file in record `own`.
    fn extensions(&self, b: &[u8], ty: u64, own: u64) -> io::Result<Vec<Vec<u8>>> {
        let damaged = || io::Error::from(io::ErrorKind::InvalidData);
        let list = match ntfs::attribute_list(b).ok_or_else(damaged)? {
            List::None => return Ok(vec![]),
            List::Here(v) => v,
            List::Away(runs, bytes) => {
                let bytes = usize::try_from(bytes).ok().filter(|b| *b <= 1 << 20).ok_or_else(damaged)?;
                let mut list = vec![];
                for r in runs {
                    let len = r.clusters.checked_mul(self.cluster).filter(|l| *l <= 1 << 21).ok_or_else(damaged)?;
                    let pos = r.lcn.and_then(|l| l.checked_mul(self.cluster)).ok_or_else(damaged)?;
                    let mut part = vec![0u8; len as usize];
                    read_exact_at(&self.file, &mut part, pos)?;
                    list.extend(part);
                    if list.len() >= bytes {
                        break;
                    }
                }
                list.truncate(bytes);
                list
            }
        };
        let mut out = vec![];
        for rec in ntfs::listed_records(&list, ty, own).ok_or_else(damaged)? {
            // a record that has just been given to another file is not a piece of this one
            out.extend(self.get(rec)?.filter(|x| ntfs::header(x).is_some_and(|h| h.base & ntfs::RECORD_MASK == own)));
        }
        Ok(out)
    }

    pub fn facts(&self, record: u32) -> io::Result<Facts> {
        let gone = Facts { record, seq: 0, dir: false, security: 0, time: 0, names: vec![] };
        let Some(b) = self.get(record.into())? else { return Ok(gone) };
        let Some(h) = ntfs::header(&b).filter(|h| h.base == 0) else { return Ok(gone) };
        let mut names = vec![];
        for piece in std::iter::once(b.clone()).chain(self.extensions(&b, ntfs::ATTR_FILE_NAME, record.into())?) {
            for (parent, name) in ntfs::names(&piece) {
                names.push(((parent & ntfs::RECORD_MASK) as u32, ntfs::text(name).collect()));
            }
        }
        Ok(Facts { record, seq: h.seq, dir: h.dir, security: ntfs::security_id(&b, record), time: minutes(ntfs::changed(&b)), names })
    }
}

fn read_exact_at(file: &File, buf: &mut [u8], pos: u64) -> io::Result<()> {
    let mut done = 0;
    while done < buf.len() {
        match file.seek_read(&mut buf[done..], pos + done as u64)? {
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            n => done += n,
        }
    }
    Ok(())
}

impl Table {
    pub fn open(drive: char) -> Result<Self, String> {
        let records = Records::open(drive)?;
        // Record 0 describes the table itself. When the table is in many pieces, further records list the rest of them.
        let fail = |e: io::Error| format!("{drive}: cannot read the file table's own record: {e}");
        let damaged = || fail(io::ErrorKind::InvalidData.into());
        let first = records.get(0).map_err(fail)?.ok_or_else(damaged)?;
        let mut pieces = ntfs::data_runs(&first).ok_or_else(damaged)?;
        for b in records.extensions(&first, ntfs::ATTR_DATA, 0).map_err(fail)? {
            pieces.extend(ntfs::data_runs(&b).ok_or_else(damaged)?);
        }
        pieces.sort_by_key(|p| p.0);
        let Records { file, record, cluster, table_bytes: bytes } = records;
        let chunks = plan(&pieces, cluster, record as u64, bytes)
            .ok_or_else(|| format!("{drive}: parts of the file table could not be located, so results would be incomplete"))?;
        Ok(Self { file, chunks, record, bytes })
    }

    /// One past the highest record number.
    pub fn records(&self) -> usize {
        (self.bytes / self.record as u64) as usize
    }

    /// Reads the table on `workers` threads. `parse` gets (first record number, record size, raw records); its results come
    /// back in table order. Reads are one at a time and in order, which suits hard disks too; only parsing is parallel.
    pub fn read<T: Send>(&self, workers: usize, parse: impl Fn(u64, usize, &mut [u8]) -> T + Sync) -> io::Result<Vec<T>> {
        let next = Mutex::new(0usize);
        let work = || -> io::Result<Vec<(usize, T)>> {
            let (mut buf, mut out) = (vec![0u8; CHUNK as usize], vec![]);
            loop {
                let (i, first, len) = {
                    let mut next = next.lock().unwrap();
                    let i = *next;
                    let Some(&(pos, first, len)) = self.chunks.get(i) else { return Ok(out) };
                    *next += 1;
                    read_exact_at(&self.file, &mut buf[..len], pos)?;
                    (i, first, len)
                };
                out.push((i, parse(first, self.record, &mut buf[..len])));
            }
        };
        let mut all = vec![];
        thread::scope(|s| {
            let handles: Vec<_> = (0..workers.max(1)).map(|_| s.spawn(work)).collect();
            for h in handles {
                all.extend(h.join().expect("a reader thread panicked")?);
            }
            io::Result::Ok(())
        })?;
        all.sort_by_key(|(i, _)| *i);
        Ok(all.into_iter().map(|(_, t)| t).collect())
    }
}

/// Turns the table's pieces into reads. None unless they cover all `bytes` without gaps.
fn plan(pieces: &[(u64, Vec<Run>)], cluster: u64, record: u64, bytes: u64) -> Option<Vec<(u64, u64, usize)>> {
    let (mut chunks, mut at) = (vec![], 0u64); // at: byte position within the table
    for (vcn, runs) in pieces {
        if vcn.checked_mul(cluster)? != at.next_multiple_of(cluster) {
            return None;
        }
        for r in runs {
            let mut len = r.clusters.checked_mul(cluster)?.min(bytes - at);
            let mut pos = r.lcn?.checked_mul(cluster)?;
            if at % record != 0 || len % record != 0 {
                return None; // a record split over two runs: only with clusters smaller than a record
            }
            while len > 0 {
                let n = len.min(CHUNK);
                chunks.push((pos, at / record, n as usize));
                (pos, at, len) = (pos + n, at + n, len - n);
            }
        }
    }
    (at == bytes).then_some(chunks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_cover_the_table_in_order_or_not_at_all() {
        let run = |lcn, clusters| Run { lcn: Some(lcn), clusters };
        let pieces = vec![(0, vec![run(100, 600)]), (600, vec![run(9, 2)])];
        let bytes = 601 * 4096; // the last cluster is not in use yet
        let got = plan(&pieces, 4096, 1024, bytes).unwrap();
        assert_eq!(got, [(409_600, 0, 2 << 20), (409_600 + (2 << 20), 2048, 88 * 4096), (9 * 4096, 2400, 4096)]);
        assert_eq!(plan(&pieces[..1], 4096, 1024, bytes), None, "the second piece is missing");
        assert_eq!(plan(&pieces[1..], 4096, 1024, bytes), None, "the first piece is missing");
        assert_eq!(plan(&[(0, vec![Run { lcn: None, clusters: 601 }])], 4096, 1024, bytes), None, "a hole");
    }
}
