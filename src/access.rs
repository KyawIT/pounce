//! Which names a user may see: those in folders the user could have browsed to from the root of the drive.
//!
//! Decided from security descriptors held in memory, so a search never waits for a drive.

use crate::index::{Descriptor, MAX_DEPTH, Volume};
use std::{
    fs::File,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering::Relaxed},
    },
};
use windows_sys::Win32::{
    Security::{AccessCheck, GENERIC_MAPPING, MapGenericMask, PRIVILEGE_SET, RevertToSelf, TOKEN_QUERY},
    Storage::FileSystem::{FILE_ALL_ACCESS, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_LIST_DIRECTORY},
    System::{
        Pipes::ImpersonateNamedPipeClient,
        Threading::{GetCurrentThread, OpenThreadToken},
    },
};

/// Folders in which software keeps things for itself. When the newest files are wanted, those in them come after others.
const INNARDS: [&str; 12] = ["appdata", "programdata", "windows", "windows.old", "program files", "program files (x86)", "node_modules", "target", "__pycache__", "site-packages", "perflogs", "recovery"];

/// Lower-case names of folders whose contents are rarely what someone looks for. Matches in them rank last.
const JUNK_FOLDERS: [&str; 7] = ["winsxs", "windowsapps", "prefetch", "crashdumps", "reportarchive", "$recycle.bin", "system volume information"];

fn is_innards(name: &[u8]) -> bool {
    name.starts_with(b".") || name.starts_with(b"$") || INNARDS.iter().any(|i| i.as_bytes() == name)
}

/// Who is asking. Good for access checks only, not for acting as that user.
pub struct Token(OwnedHandle);

impl Token {
    /// The user at the other end of a pipe, from which something must have been read already.
    pub fn of_client(pipe: &File) -> io::Result<Self> {
        unsafe {
            if ImpersonateNamedPipeClient(pipe.as_raw_handle()) == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut token = ptr::null_mut();
            // opened as the service itself: the client may not be allowed to open its own token
            let ok = OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token);
            let error = io::Error::last_os_error();
            if RevertToSelf() == 0 {
                std::process::abort(); // never carry on as someone else
            }
            if ok == 0 { Err(error) } else { Ok(Self(OwnedHandle::from_raw_handle(token))) }
        }
    }

    /// Whether the user may list a folder with this security descriptor. False when that cannot be told.
    fn may_list(&self, d: &Descriptor) -> bool {
        let mapping = GENERIC_MAPPING { GenericRead: FILE_GENERIC_READ, GenericWrite: FILE_GENERIC_WRITE, GenericExecute: FILE_GENERIC_EXECUTE, GenericAll: FILE_ALL_ACCESS };
        let mut wanted = FILE_LIST_DIRECTORY;
        let (mut granted, mut allowed) = (0u32, 0i32);
        let mut privileges = [0u64; 32];
        let mut size = size_of_val(&privileges) as u32;
        let ok = unsafe {
            MapGenericMask(&mut wanted, &mapping);
            AccessCheck(d.as_ptr().cast_mut().cast(), self.0.as_raw_handle(), wanted, &mapping, privileges.as_mut_ptr().cast::<PRIVILEGE_SET>(), &mut size, &mut granted, &mut allowed)
        };
        ok != 0 && allowed != 0
    }
}

const UNKNOWN: u8 = 0;
const HIDDEN: u8 = 1;
const PLAIN: u8 = 2;
const INNER: u8 = 3;
const JUNK: u8 = 4;

/// What kind of place a file is in, best first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Place {
    Own,
    Innards,
    Junk,
}

/// What one user can see of one drive. Worked out folder by folder as searches need it, then remembered.
pub struct View {
    /// None sees everything
    who: Option<Arc<Token>>,
    epoch: Option<u64>,
    /// per entry: what holds for the items in that folder
    inside: Vec<AtomicU8>,
    /// per security descriptor: `HIDDEN` or `PLAIN`
    verdicts: Vec<AtomicU8>,
}

impl View {
    pub fn new(who: Option<Arc<Token>>) -> Self {
        Self { who, epoch: None, inside: vec![], verdicts: vec![] }
    }

    /// Must come before searching `v`, whenever it may have changed.
    pub fn refresh(&mut self, v: &Volume) {
        if self.epoch != Some(v.epoch()) {
            self.epoch = Some(v.epoch());
            self.inside.clear();
            self.verdicts.clear();
        }
        self.inside.resize_with(v.len(), AtomicU8::default);
        self.verdicts.resize_with(v.descriptor_count(), AtomicU8::default);
    }

    /// Whether the user may know of the items in folder `e`; if so, what kind of place it is.
    pub(crate) fn inside(&self, v: &Volume, e: u32) -> Option<Place> {
        let mut known = self.inside[e as usize].load(Relaxed);
        if known == UNKNOWN {
            let (mut trail, mut at) = (vec![], e);
            known = loop {
                let k = self.inside[at as usize].load(Relaxed);
                if k != UNKNOWN {
                    break k;
                }
                trail.push(at);
                if at == 0 {
                    break PLAIN;
                }
                if trail.len() > MAX_DEPTH {
                    break HIDDEN; // a loop, while folders are being moved
                }
                at = v.parent(at);
            };
            for t in trail.into_iter().rev() {
                if known == HIDDEN || !self.may_list(v, t) {
                    known = HIDDEN;
                } else if t != 0 && JUNK_FOLDERS.iter().any(|j| j.as_bytes() == v.folded_name(t)) {
                    known = JUNK;
                } else if t != 0 && known == PLAIN && is_innards(v.folded_name(t)) {
                    known = INNER;
                }
                self.inside[t as usize].store(known, Relaxed);
            }
        }
        match known {
            HIDDEN => None,
            PLAIN => Some(Place::Own),
            INNER => Some(Place::Innards),
            _ => Some(Place::Junk),
        }
    }

    fn may_list(&self, v: &Volume, folder: u32) -> bool {
        let Some(who) = &self.who else { return true };
        let (at, d) = v.descriptor(folder);
        let mut known = self.verdicts[at].load(Relaxed);
        if known == UNKNOWN {
            known = if d.is_some_and(|d| who.may_list(d)) { PLAIN } else { HIDDEN };
            self.verdicts[at].store(known, Relaxed);
        }
        known == PLAIN
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::volume::Facts;
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::{
            Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW, ImpersonateSelf, SecurityIdentification,
        },
    };

    pub(crate) fn descriptor(sddl: &str) -> Descriptor {
        let text: Vec<u16> = sddl.encode_utf16().chain([0]).collect();
        let (mut d, mut len) = (ptr::null_mut(), 0);
        unsafe {
            assert_ne!(ConvertStringSecurityDescriptorToSecurityDescriptorW(text.as_ptr(), 1, &mut d, &mut len), 0, "{sddl}");
            let mut out = vec![0u64; len.div_ceil(8) as usize];
            ptr::copy_nonoverlapping(d.cast::<u8>(), out.as_mut_ptr().cast(), len as usize);
            LocalFree(d);
            out
        }
    }

    /// The user running the tests, as weakly as a pipe client lets itself be known.
    fn me() -> Arc<Token> {
        unsafe {
            assert_ne!(ImpersonateSelf(SecurityIdentification), 0);
            let mut token = ptr::null_mut();
            let ok = OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token);
            assert_ne!(RevertToSelf(), 0);
            assert_ne!(ok, 0);
            Arc::new(Token(OwnedHandle::from_raw_handle(token)))
        }
    }

    pub(crate) const OPEN: &str = "O:SYG:SYD:(A;;FA;;;WD)";
    pub(crate) const CLOSED: &str = "O:SYG:SYD:(A;;FA;;;SY)";

    /// root (id 1), open\ (1), open\closed\ (2), open\closed\open below\ (1), unread\ (3), WinSxS\ (1); a file "x" in each
    pub(crate) fn drive() -> Volume {
        let mut v = Volume::of('C', &[]);
        v.set_descriptor(1, descriptor(OPEN));
        v.set_descriptor(2, descriptor(CLOSED));
        let folder = |record, security, parent, name: &str| Facts { record, seq: 1, dir: true, security, time: 0, names: vec![(parent, name.into())] };
        v.apply(&Facts { record: 5, seq: 5, dir: true, security: 1, time: 0, names: vec![] });
        for f in [folder(20, 1, 5, "open"), folder(21, 2, 20, "closed"), folder(22, 1, 21, "open below"), folder(23, 3, 5, "unread"), folder(24, 1, 5, "WinSxS")] {
            let x = Facts { record: f.record + 10, seq: 1, dir: false, security: 0, time: 0, names: vec![(f.record, format!("x{}", f.record))] };
            v.apply(&f);
            v.apply(&x);
        }
        v
    }

    fn seen(view: &mut View, v: &Volume) -> Vec<String> {
        view.refresh(v);
        let mut p: Vec<_> = (1..v.len() as u32).filter(|e| !v.is_dead(*e)).filter(|e| view.inside(v, v.parent(*e)).is_some()).map(|e| v.path(e)).collect();
        p.sort();
        p
    }

    #[test]
    fn only_what_could_be_browsed_to_is_seen() {
        let mut v = drive();
        let (mut mine, mut all) = (View::new(Some(me())), View::new(None));
        assert_eq!(seen(&mut mine, &v), ["C:\\WinSxS", "C:\\WinSxS\\x24", "C:\\open", "C:\\open\\closed", "C:\\open\\x20", "C:\\unread"]);
        assert_eq!(seen(&mut all, &v).len(), 10);
        assert_eq!(all.inside(&v, v.folder(24).unwrap()), Some(Place::Junk));
        assert_eq!(all.inside(&v, v.folder(20).unwrap()), Some(Place::Own));

        // permissions change: closed opens, open closes
        v.apply(&Facts { record: 21, seq: 1, dir: true, security: 1, time: 0, names: vec![(20, "closed".into())] });
        assert_eq!(seen(&mut mine, &v).len(), 9, "all but the file in the unread folder");
        v.apply(&Facts { record: 20, seq: 1, dir: true, security: 2, time: 0, names: vec![(5, "open".into())] });
        assert_eq!(seen(&mut mine, &v), ["C:\\WinSxS", "C:\\WinSxS\\x24", "C:\\open", "C:\\unread"]);
        // moving a folder takes effect too
        v.apply(&Facts { record: 22, seq: 1, dir: true, security: 1, time: 0, names: vec![(5, "out".into())] });
        assert!(seen(&mut mine, &v).contains(&"C:\\out\\x22".to_string()));
        assert_eq!(seen(&mut mine, &v.packed()), seen(&mut mine, &v));
    }
}
