//! Decoding of raw NTFS file records. No Windows calls, so all of it can be tested without a drive.
//!
//! Adapted from WinRust (Copyright (c) 2026 Lemxy, MIT); see THIRD-PARTY-NOTICES.md.

/// The record number part of a file reference; the top 16 bits are the sequence number.
pub const RECORD_MASK: u64 = 0xFFFF_FFFF_FFFF;

const ATTR_STANDARD: u64 = 0x10;
const ATTR_LIST: u64 = 0x20;
pub const ATTR_FILE_NAME: u64 = 0x30;
pub const ATTR_DATA: u64 = 0x80;
const ATTR_END: u64 = 0xFFFF_FFFF;
/// Namespace of a name that is only the 8.3 alias of another one.
const NS_DOS: u64 = 2;

/// Little-endian integer of `n` bytes at `o`, or None when the slice is too short.
fn rd(b: &[u8], o: usize, n: usize) -> Option<u64> {
    let s = b.get(o..o.checked_add(n)?)?;
    Some(s.iter().rev().fold(0, |a, &x| (a << 8) | u64::from(x)))
}

/// Splits a file reference into (record number, sequence number).
pub fn split_ref(r: u64) -> (u64, u16) {
    (r & RECORD_MASK, (r >> 48) as u16)
}

/// Checks the "FILE" magic and undoes the update-sequence fixups. None for garbage or torn records.
pub fn fixup(b: &mut [u8]) -> Option<()> {
    if b.get(..4)? != b"FILE" {
        return None;
    }
    let (at, count) = (rd(b, 4, 2)? as usize, rd(b, 6, 2)? as usize);
    let seq = [*b.get(at)?, *b.get(at + 1)?];
    for i in 1..count {
        let end = i * 512 - 2;
        if end + 2 > b.len() {
            break;
        }
        if b[end..end + 2] != seq {
            return None;
        }
        let orig = [*b.get(at + 2 * i)?, *b.get(at + 2 * i + 1)?];
        b[end..end + 2].copy_from_slice(&orig);
    }
    Some(())
}

/// The attributes of a fixed-up record as (type, bytes). Stops at the first damaged one.
fn attributes(b: &[u8]) -> impl Iterator<Item = (u64, &[u8])> {
    let used = rd(b, 0x18, 4).map_or(0, |u| (u as usize).min(b.len()));
    let mut o = rd(b, 0x14, 2).map_or(used, |o| o as usize);
    std::iter::from_fn(move || {
        let ty = rd(b, o, 4)?;
        let len = rd(b, o + 4, 4)? as usize;
        let end = o.checked_add(len)?;
        if ty == ATTR_END || len < 0x10 || end > used {
            return None;
        }
        let attr = &b[o..end];
        o = end;
        Some((ty, attr))
    })
}

/// The value of a resident attribute.
fn resident(attr: &[u8]) -> Option<&[u8]> {
    if attr.get(8)? != &0 {
        return None;
    }
    let (len, at) = (rd(attr, 0x10, 4)? as usize, rd(attr, 0x14, 2)? as usize);
    attr.get(at..at.checked_add(len)?)
}

#[derive(Debug, PartialEq, Eq)]
pub struct Header {
    pub seq: u16,
    pub dir: bool,
    /// Reference of the record this one extends; 0 when it is a file's own record.
    pub base: u64,
}

/// Header of a fixed-up record; None when the record is not in use.
pub fn header(b: &[u8]) -> Option<Header> {
    let flags = rd(b, 0x16, 2)?;
    (flags & 1 != 0).then_some(())?;
    Some(Header { seq: rd(b, 0x10, 2)? as u16, dir: flags & 2 != 0, base: rd(b, 0x20, 8)? })
}

/// Every name in a fixed-up record as (parent reference, UTF-16LE bytes), without 8.3 aliases. A file with several hard links
/// has several.
pub fn names(b: &[u8]) -> impl Iterator<Item = (u64, &[u8])> {
    attributes(b).filter(|(ty, _)| *ty == ATTR_FILE_NAME).filter_map(|(_, attr)| {
        let v = resident(attr)?;
        if rd(v, 0x41, 1)? == NS_DOS {
            return None;
        }
        let units = rd(v, 0x40, 1)? as usize;
        Some((rd(v, 0, 8)?, v.get(0x42..0x42 + 2 * units)?))
    })
}

/// The characters of a UTF-16LE name.
pub fn text(utf16: &[u8]) -> impl Iterator<Item = char> {
    char::decode_utf16(utf16.as_chunks::<2>().0.iter().map(|&c| u16::from_le_bytes(c))).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
}

/// One piece of a stream: `lcn` None is a sparse hole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub lcn: Option<u64>,
    pub clusters: u64,
}

/// Decodes a run list. None when it is truncated or damaged.
fn decode_runs(b: &[u8]) -> Option<Vec<Run>> {
    let (mut p, mut lcn, mut runs) = (0, 0i64, vec![]);
    loop {
        let h = *b.get(p)?;
        if h == 0 {
            return Some(runs);
        }
        let (len_size, off_size) = (usize::from(h & 15), usize::from(h >> 4));
        if len_size == 0 || len_size > 8 || off_size > 8 {
            return None;
        }
        let clusters = rd(b, p + 1, len_size)?;
        let place = if off_size == 0 {
            None
        } else {
            let shift = 64 - 8 * off_size as u32;
            let delta = ((rd(b, p + 1 + len_size, off_size)? << shift) as i64) >> shift;
            lcn = lcn.checked_add(delta)?;
            Some(u64::try_from(lcn).ok()?)
        };
        runs.push(Run { lcn: place, clusters });
        p += 1 + len_size + off_size;
    }
}

/// (first cluster number within the stream, runs) of every piece of the unnamed $DATA stream in a fixed-up record.
pub fn data_runs(b: &[u8]) -> Option<Vec<(u64, Vec<Run>)>> {
    attributes(b)
        .filter(|(ty, a)| *ty == ATTR_DATA && a.get(8) == Some(&1) && a.get(9) == Some(&0))
        .map(|(_, a)| Some((rd(a, 0x10, 8)?, decode_runs(a.get(rd(a, 0x20, 2)? as usize..)?)?)))
        .collect()
}

/// Where a record's attribute list is: the table of attributes that did not fit in the record itself.
pub enum List {
    None,
    Here(Vec<u8>),
    /// elsewhere on the drive: (runs, bytes)
    Away(Vec<Run>, u64),
}

/// None when the list is damaged.
pub fn attribute_list(b: &[u8]) -> Option<List> {
    let Some((_, a)) = attributes(b).find(|(ty, _)| *ty == ATTR_LIST) else { return Some(List::None) };
    if let Some(v) = resident(a) {
        return Some(List::Here(v.to_vec()));
    }
    Some(List::Away(decode_runs(a.get(rd(a, 0x20, 2)? as usize..)?)?, rd(a, 0x30, 8)?))
}

/// Numbers of the records other than `own` that hold attributes of type `ty`, from the contents of an attribute list.
pub fn listed_records(list: &[u8], ty: u64, own: u64) -> Option<Vec<u64>> {
    let (mut out, mut o) = (vec![], 0);
    while o < list.len() {
        let len = rd(list, o + 4, 2)? as usize;
        if len < 0x1A {
            return None;
        }
        let rec = rd(list, o + 0x10, 8)? & RECORD_MASK;
        if rd(list, o, 4)? == ty && rec != own && !out.contains(&rec) {
            out.push(rec);
        }
        o += len;
    }
    Some(out)
}

/// Marks the made-up id of a security descriptor that a file keeps to itself.
pub const OWN_DESCRIPTOR: u32 = 1 << 31;

/// The drive-wide number of the security descriptor of the file in record `rec`. Files from before Windows 2000, and the root of
/// many drives to this day, have one of their own instead: they get a number made from that of the record.
pub fn security_id(b: &[u8], rec: u32) -> u32 {
    let shared = attributes(b).find(|(ty, _)| *ty == ATTR_STANDARD).and_then(|(_, a)| rd(resident(a)?, 0x34, 4)).unwrap_or(0) as u32;
    if shared == 0 { OWN_DESCRIPTOR | rec } else { shared }
}

/// When the contents of a file last changed, in 100 ns steps since 1601.
pub fn changed(b: &[u8]) -> u64 {
    attributes(b).find(|(ty, _)| *ty == ATTR_STANDARD).and_then(|(_, a)| rd(resident(a)?, 8, 8)).unwrap_or(0)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A raw 1 KB record, as on the disk (fixups applied), with these (parent reference, namespace, name) names.
    pub(crate) fn record(seq: u16, flags: u16, base: u64, names: &[(u64, u8, &str)]) -> Vec<u8> {
        let mut b = vec![0u8; 1024];
        b[..4].copy_from_slice(b"FILE");
        b[4..6].copy_from_slice(&0x30u16.to_le_bytes());
        b[6..8].copy_from_slice(&3u16.to_le_bytes());
        b[0x10..0x12].copy_from_slice(&seq.to_le_bytes());
        b[0x14..0x16].copy_from_slice(&0x38u16.to_le_bytes());
        b[0x16..0x18].copy_from_slice(&flags.to_le_bytes());
        b[0x20..0x28].copy_from_slice(&base.to_le_bytes());
        let mut o = 0x38;
        for (parent, ns, name) in names {
            let units: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let len = (0x18 + 0x42 + units.len()).next_multiple_of(8);
            b[o..o + 4].copy_from_slice(&0x30u32.to_le_bytes());
            b[o + 4..o + 8].copy_from_slice(&(len as u32).to_le_bytes());
            b[o + 0x10..o + 0x14].copy_from_slice(&(0x42 + units.len() as u32).to_le_bytes());
            b[o + 0x14] = 0x18;
            let v = o + 0x18;
            b[v..v + 8].copy_from_slice(&parent.to_le_bytes());
            b[v + 0x40] = (units.len() / 2) as u8;
            b[v + 0x41] = *ns;
            b[v + 0x42..v + 0x42 + units.len()].copy_from_slice(&units);
            o += len;
        }
        b[o..o + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        b[0x18..0x1C].copy_from_slice(&(o as u32 + 8).to_le_bytes());
        // move the last two bytes of each sector into the update sequence array
        for i in 1..3 {
            let end = i * 512 - 2;
            let orig = [b[end], b[end + 1]];
            b[0x30 + 2 * i..0x32 + 2 * i].copy_from_slice(&orig);
            b[end..end + 2].copy_from_slice(&[0xAB, 0xCD]);
        }
        b[0x30..0x32].copy_from_slice(&[0xAB, 0xCD]);
        b
    }

    fn utf16(b: &[u8]) -> String {
        let u: Vec<u16> = b.as_chunks::<2>().0.iter().map(|&c| u16::from_le_bytes(c)).collect();
        String::from_utf16(&u).unwrap()
    }

    #[test]
    fn hard_links_are_kept_and_short_names_dropped() {
        // long enough that a name crosses the end of the first sector and needs its fixup undone
        let long = "ä".repeat(200);
        let mut b = record(3, 1, 0, &[(5, 1, "notepad.exe"), (41, 2, "NOTEPA~1.EXE"), (41, 0, &long)]);
        fixup(&mut b).unwrap();
        assert_eq!(header(&b), Some(Header { seq: 3, dir: false, base: 0 }));
        let got: Vec<_> = names(&b).map(|(p, n)| (p, utf16(n))).collect();
        assert_eq!(got, [(5, "notepad.exe".to_string()), (41, long)]);
    }

    #[test]
    fn unused_torn_and_damaged_records_give_nothing() {
        let mut unused = record(3, 0, 0, &[(5, 1, "x")]);
        fixup(&mut unused).unwrap();
        assert_eq!(header(&unused), None);
        let mut torn = record(3, 1, 0, &[(5, 1, "x")]);
        torn[1022] ^= 1;
        assert_eq!(fixup(&mut torn), None);
        assert_eq!(fixup(&mut [0; 1024]), None);
        assert_eq!(fixup(&mut []), None);
        let mut long = record(3, 1, 0, &[(5, 1, "x")]);
        fixup(&mut long).unwrap();
        long[0x38 + 0x18 + 0x40] = 200; // name longer than its attribute
        assert_eq!(names(&long).count(), 0);
    }

    #[test]
    fn a_file_without_a_shared_security_descriptor_gets_a_number_of_its_own() {
        let mut b = record(3, 3, 0, &[(5, 1, "a name long enough to be read as something else")]);
        fixup(&mut b).unwrap();
        assert_eq!(security_id(&b, 5), OWN_DESCRIPTOR | 5);
        b[0x38] = 0x10; // the only attribute becomes the standard information
        b[0x38 + 0x18 + 0x34..0x38 + 0x18 + 0x38].copy_from_slice(&0x1234u32.to_le_bytes());
        assert_eq!(security_id(&b, 5), 0x1234);
        b[0x38 + 0x18 + 8..0x38 + 0x18 + 16].copy_from_slice(&77u64.to_le_bytes());
        assert_eq!(changed(&b), 77);
    }

    #[test]
    fn runs_are_decoded_with_signed_offsets() {
        let run = |lcn, clusters| Run { lcn, clusters };
        let b = [0x11, 0x02, 0x10, 0x01, 0x03, 0x11, 0x01, 0xFF, 0x00];
        assert_eq!(decode_runs(&b), Some(vec![run(Some(0x10), 2), run(None, 3), run(Some(0xF), 1)]));
        assert_eq!(decode_runs(&[0x11, 0x01, 0xFF, 0x00]), None, "before the start of the drive");
        assert_eq!(decode_runs(&[0x09]), None, "length field too wide");
        assert_eq!(decode_runs(&[0x11, 0x02, 0x10]), None, "no end mark");
    }
}
