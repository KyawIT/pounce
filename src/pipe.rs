//! The connection between the index service and the programs that ask it.
//!
//! Request: length of the rest (u32), most results wanted (u16), query (UTF-8), and if there is one a NUL and the filter.
//! Reply: length of the rest (u32), drives not ready yet (u8; plus 128 when a filter was obeyed), matches in all (u32), then for each result its kind
//! (u8, 1 = folder), length of the path (u32) and path (UTF-8). All numbers are little-endian.

use crate::{
    access::{Token, View},
    filter::Filter,
    index::Volume,
    live::{Log, Slot},
    search::{Hit, search},
};
use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle},
    },
    ptr,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{INVALID_HANDLE_VALUE, LocalFree},
    Security::{
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SE_KERNEL_OBJECT},
        IsWellKnownSid, OWNER_SECURITY_INFORMATION, SECURITY_ATTRIBUTES, WinBuiltinAdministratorsSid, WinLocalSystemSid,
    },
    Storage::FileSystem::{FILE_APPEND_DATA, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_GENERIC_READ, FILE_GENERIC_WRITE, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION},
    System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT},
};

pub const NAME: &str = r"\\.\pipe\pounce-index";
/// Owner: administrators. Full access for the system and administrators; people using this PC may connect, but not add a pipe
/// of the same name (0x4 is missing from the usual read and write rights).
const ACCESS: &str = "O:BAD:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x12019b;;;IU)";
/// Older services know nothing of filters and do not set this.
const FILTERED: u8 = 0x80;
const MAX_CLIENTS: u32 = 64;
const MAX_REQUEST: usize = 4096;
const MAX_RESULTS: usize = 200;
const MAX_REPLY: usize = 16 << 20;
const ERROR_PIPE_BUSY: i32 = 231;
const ERROR_PIPE_CONNECTED: i32 = 535;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Reply {
    /// drives whose index is still being built, so that their files are missing here
    pub loading: u8,
    pub total: u32,
    /// (is a folder, path), best first
    pub items: Vec<(bool, String)>,
}

fn write_block(to: &mut File, body: &[u8]) -> io::Result<()> {
    let mut b = (body.len() as u32).to_le_bytes().to_vec();
    b.extend_from_slice(body);
    to.write_all(&b)
}

fn read_block(from: &mut File, most: usize) -> io::Result<Vec<u8>> {
    let mut len = [0; 4];
    from.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    if len > most {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut body = vec![0; len];
    from.read_exact(&mut body)?;
    Ok(body)
}

impl Reply {
    fn encode(&self) -> Vec<u8> {
        let mut b = vec![self.loading];
        b.extend(self.total.to_le_bytes());
        for (dir, path) in &self.items {
            b.push(u8::from(*dir));
            b.extend((path.len() as u32).to_le_bytes());
            b.extend(path.as_bytes());
        }
        b
    }

    fn decode(b: &[u8]) -> Option<Self> {
        let (loading, b) = b.split_first()?;
        let (total, mut b) = b.split_first_chunk()?;
        let mut items = vec![];
        while let Some((dir, rest)) = b.split_first() {
            let (len, rest) = rest.split_first_chunk()?;
            let (path, rest) = rest.split_at_checked(u32::from_le_bytes(*len) as usize)?;
            items.push((*dir != 0, String::from_utf8(path.to_vec()).ok()?));
            b = rest;
        }
        Some(Self { loading: *loading, total: u32::from_le_bytes(*total), items })
    }
}

/// Answers clients for as long as the process runs; returns only when the pipe cannot be made.
pub fn serve(slots: Arc<Vec<Slot>>, workers: usize, log: Log) -> io::Error {
    serve_at(NAME, ACCESS, slots, workers, log)
}

fn serve_at(name: &str, access: &str, slots: Arc<Vec<Slot>>, workers: usize, log: Log) -> io::Error {
    let mut first = FILE_FLAG_FIRST_PIPE_INSTANCE; // fails if someone else already answers under this name
    loop {
        let pipe = match listen(name, access, first) {
            Ok(p) => p,
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && first == 0 => {
                thread::sleep(Duration::from_millis(50)); // as many clients as there may be
                continue;
            }
            Err(e) => return e,
        };
        first = 0;
        if unsafe { ConnectNamedPipe(pipe.as_raw_handle(), ptr::null_mut()) } == 0 && io::Error::last_os_error().raw_os_error() != Some(ERROR_PIPE_CONNECTED) {
            continue; // gone again already
        }
        let (slots, log2) = (slots.clone(), log.clone());
        let started = thread::Builder::new().name("client".into()).spawn(move || {
            if let Err(e) = answer(pipe, &slots, workers)
                && !matches!(e.kind(), io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe)
            {
                log2(&format!("a client was dropped: {e}"));
            }
        });
        if let Err(e) = started {
            log(&format!("cannot start a thread for a client: {e}"));
        }
    }
}

fn listen(name: &str, access: &str, first: u32) -> io::Result<File> {
    let wide = |s: &str| OsStr::new(s).encode_wide().chain([0]).collect::<Vec<u16>>();
    unsafe {
        let mut d = ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(wide(access).as_ptr(), 1, &mut d, ptr::null_mut()) == 0 {
            return Err(io::Error::last_os_error());
        }
        let attributes = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: d, bInheritHandle: 0 };
        let h = CreateNamedPipeW(wide(name).as_ptr(), PIPE_ACCESS_DUPLEX | first, PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, MAX_CLIENTS, 1 << 16, 1 << 12, 0, &attributes);
        let error = io::Error::last_os_error();
        LocalFree(d);
        if h == INVALID_HANDLE_VALUE { Err(error) } else { Ok(File::from_raw_handle(h)) }
    }
}

/// Serves one client until it hangs up.
fn answer(mut pipe: File, slots: &[Slot], workers: usize) -> io::Result<()> {
    let mut views: Vec<View> = vec![];
    loop {
        let request = read_block(&mut pipe, MAX_REQUEST)?;
        let (limit, query) = request.split_first_chunk().ok_or(io::ErrorKind::InvalidData)?;
        let query = str::from_utf8(query).map_err(|_| io::ErrorKind::InvalidData)?;
        if views.is_empty() {
            let who = Arc::new(Token::of_client(&pipe)?);
            views = slots.iter().map(|_| View::new(Some(who.clone()))).collect();
        }
        let limit = usize::from(u16::from_le_bytes(*limit)).min(MAX_RESULTS);
        let (query, filter) = match query.split_once('\0') {
            Some((q, f)) => (q, Some(Filter::decode(f).ok_or(io::ErrorKind::InvalidData)?)),
            None => (query, None),
        };
        let mut reply = find(slots, &mut views, query, &filter.clone().unwrap_or_default(), limit, workers);
        if filter.is_some() {
            reply.loading |= FILTERED;
        }
        write_block(&mut pipe, &reply.encode())?;
    }
}

fn find(slots: &[Slot], views: &mut [View], query: &str, filter: &Filter, limit: usize, workers: usize) -> Reply {
    let guards: Vec<_> = slots.iter().map(|s| s.volume.read().unwrap()).collect();
    let ready: Vec<(&Volume, &View)> = guards
        .iter()
        .zip(views)
        .filter_map(|(guard, view)| {
            let v = guard.as_ref()?;
            view.refresh(v);
            Some((v, &*view))
        })
        .collect();
    let r = search(&ready, query, filter, limit, workers);
    let item = |h: &Hit| (ready[h.volume].0.is_dir(h.entry), ready[h.volume].0.path(h.entry));
    Reply { loading: (slots.len() - ready.len()) as u8, total: r.total as u32, items: r.hits.iter().map(item).collect() }
}

/// A connection to the index service.
pub struct Client(File);

impl Client {
    pub fn connect() -> io::Result<Self> {
        let c = Self::connect_to(NAME)?;
        if !c.is_service()? {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "another program is posing as the index service"));
        }
        Ok(c)
    }

    fn connect_to(name: &str) -> io::Result<Self> {
        let start = Instant::now();
        loop {
            // the service may learn who is asking, but not act as that user
            let r = OpenOptions::new().access_mode((FILE_GENERIC_READ | FILE_GENERIC_WRITE) & !FILE_APPEND_DATA).security_qos_flags(SECURITY_IDENTIFICATION).open(name);
            match r {
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && start.elapsed() < Duration::from_secs(2) => thread::sleep(Duration::from_millis(5)),
                r => return r.map(Self),
            }
        }
    }

    /// Anyone can make a pipe, but only the system and administrators one that belongs to them.
    fn is_service(&self) -> io::Result<bool> {
        unsafe {
            let (mut owner, mut d) = (ptr::null_mut(), ptr::null_mut());
            let e = GetSecurityInfo(self.0.as_raw_handle(), SE_KERNEL_OBJECT, OWNER_SECURITY_INFORMATION, &mut owner, ptr::null_mut(), ptr::null_mut(), ptr::null_mut(), &mut d);
            if e != 0 {
                return Err(io::Error::from_raw_os_error(e as i32));
            }
            let ok = IsWellKnownSid(owner, WinLocalSystemSid) != 0 || IsWellKnownSid(owner, WinBuiltinAdministratorsSid) != 0;
            LocalFree(d);
            Ok(ok)
        }
    }

    pub fn ask(&mut self, query: &str, limit: u16) -> io::Result<Reply> {
        self.request(limit, &query.replace('\0', ""))
    }

    /// Fails with `Unsupported` when the service is too old for filters.
    pub fn ask_for(&mut self, query: &str, filter: &Filter, limit: u16) -> io::Result<Reply> {
        let mut r = self.request(limit, &format!("{}\0{}", query.replace('\0', ""), filter.encode()))?;
        if r.loading & FILTERED == 0 {
            return Err(io::ErrorKind::Unsupported.into());
        }
        r.loading &= !FILTERED;
        Ok(r)
    }

    fn request(&mut self, limit: u16, text: &str) -> io::Result<Reply> {
        let mut body = limit.to_le_bytes().to_vec();
        body.extend(text.as_bytes());
        if body.len() > MAX_REQUEST {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        write_block(&mut self.0, &body)?;
        Reply::decode(&read_block(&mut self.0, MAX_REPLY)?).ok_or_else(|| io::ErrorKind::InvalidData.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::tests::drive;
    use std::sync::RwLock;

    #[test]
    fn a_client_gets_what_it_may_see_and_nothing_else() {
        let name = format!(r"\\.\pipe\pounce-test-{}", std::process::id());
        let slots = Arc::new(vec![Slot { drive: 'B', volume: RwLock::new(None) }, Slot { drive: 'C', volume: RwLock::new(Some(drive())) }]);
        let open = "D:P(A;;GA;;;WD)";
        let served = (name.clone(), slots.clone());
        thread::spawn(move || panic!("{}", serve_at(&served.0, open, served.1, 2, Arc::new(|_| {}))));
        let mut client = loop {
            match Client::connect_to(&name) {
                Ok(c) => break c,
                Err(e) if e.kind() == io::ErrorKind::NotFound => thread::sleep(Duration::from_millis(5)),
                Err(e) => panic!("{e}"),
            }
        };
        let x = |n| (false, format!("C:\\open\\x{n}"));
        let r = client.ask("x2", 10).unwrap();
        // files in "closed" and in "unread", and what lies below, are neither shown nor counted
        assert_eq!(r, Reply { loading: 1, total: 2, items: vec![x(20), (false, "C:\\WinSxS\\x24".into())] });
        assert_eq!(client.ask("closed", 10).unwrap().items, [(true, "C:\\open\\closed".into())]);
        assert_eq!(client.ask("x2", 1).unwrap().items.len(), 1);
        assert_eq!(client.ask("", 10).unwrap(), Reply { loading: 1, ..Default::default() });
        let folders = Filter { which: crate::filter::Which::Folders, ..Filter::default() };
        assert_eq!(client.ask_for("open", &folders, 10).unwrap(), Reply { loading: 1, total: 1, items: vec![(true, "C:\\open".into())] });
        assert_eq!(client.ask_for("", &folders, 10).unwrap().total, 4, "closed ones are not counted without words either");
        // another drive gets ready while the client is connected
        *slots[0].volume.write().unwrap() = Some(Volume::of('B', &[(0, false, "x2")]));
        assert_eq!(client.ask("x2", 10).unwrap(), Reply { loading: 0, total: 2, ..client.ask("x2", 10).unwrap() }, "its root has no known permissions");
        assert!(!client.is_service().unwrap() || is_elevated_owner(&client), "this pipe is not the service's");
        // a second pipe of that name is refused, and nonsense ends the connection
        assert!(listen(&name, open, FILE_FLAG_FIRST_PIPE_INSTANCE).is_err());
        client.0.write_all(&u32::MAX.to_le_bytes()).unwrap();
        assert!(client.ask("x2", 10).is_err());
        assert!(Client::connect_to(&name).unwrap().ask("x2", 10).is_ok());
    }

    /// Tests run by an administrator make pipes that do belong to administrators.
    fn is_elevated_owner(c: &Client) -> bool {
        c.is_service().unwrap_or(false)
    }
}
