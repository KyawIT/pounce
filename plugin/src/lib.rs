//! Talks to a plugin, which runs in a process of its own ("pounce-plugin"). That process gets the code of the plugin and
//! questions as lines of JSON, and answers likewise. It has no access to files or the internet: when the plugin wants a page, it
//! asks for it here, and whoever uses this decides.

use serde::{Deserialize, Serialize};
use std::{
    ffi::c_void,
    io::{self, BufRead, BufReader, Read, Write},
    os::windows::{io::AsRawHandle, process::CommandExt},
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{Receiver, RecvTimeoutError, channel},
    thread,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOB_OBJECT_UILIMIT_DESKTOP,
        JOB_OBJECT_UILIMIT_DISPLAYSETTINGS, JOB_OBJECT_UILIMIT_EXITWINDOWS, JOB_OBJECT_UILIMIT_GLOBALATOMS, JOB_OBJECT_UILIMIT_HANDLES, JOB_OBJECT_UILIMIT_READCLIPBOARD, JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS,
        JOB_OBJECT_UILIMIT_WRITECLIPBOARD, JOBOBJECT_BASIC_UI_RESTRICTIONS, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicUIRestrictions, JobObjectExtendedLimitInformation, SetInformationJobObject,
    },
};

/// A line may be as long as this.
pub const LONGEST: u64 = 8 << 20;
pub const MOST_ITEMS: usize = 50;
const MEMORY: usize = 160 << 20;
/// More pages than this for one question are no search any more.
const MOST_PAGES: usize = 10;

#[derive(Debug, Serialize, Deserialize)]
pub enum ToPlugin {
    Start { code: String, language: String },
    Ask { query: String },
    /// what became of a page asked for
    Page(Result<Page, String>),
}

#[derive(Debug, Serialize, Deserialize)]
pub enum FromPlugin {
    Ready,
    WantsPage { url: String },
    Items(Vec<Found>),
    /// a mistake in the plugin, in words
    Failed(String),
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Page {
    pub status: u32,
    pub text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Found {
    pub title: String,
    pub subtitle: Option<String>,
    /// an address to open
    pub open: Option<String>,
    /// text for the clipboard
    pub copy: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Trouble {
    /// it could not be started, or ended by itself
    Gone,
    /// it took too long and was ended
    Slow,
    Failed(String),
}

struct Job(HANDLE);
// the handle may be used and closed by any thread
unsafe impl Send for Job {}

impl Job {
    fn new() -> windows::core::Result<Self> {
        unsafe {
            let j = Self(CreateJobObjectW(None, None)?);
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS | JOB_OBJECT_LIMIT_PROCESS_MEMORY | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
            limits.BasicLimitInformation.ActiveProcessLimit = 1;
            limits.ProcessMemoryLimit = MEMORY;
            SetInformationJobObject(j.0, JobObjectExtendedLimitInformation, (&raw const limits).cast::<c_void>(), size_of_val(&limits) as u32)?;
            let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS {
                UIRestrictionsClass: JOB_OBJECT_UILIMIT_DESKTOP
                    | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
                    | JOB_OBJECT_UILIMIT_EXITWINDOWS
                    | JOB_OBJECT_UILIMIT_GLOBALATOMS
                    | JOB_OBJECT_UILIMIT_HANDLES
                    | JOB_OBJECT_UILIMIT_READCLIPBOARD
                    | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
                    | JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
            };
            SetInformationJobObject(j.0, JobObjectBasicUIRestrictions, (&raw const ui).cast::<c_void>(), size_of_val(&ui) as u32)?;
            Ok(j)
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// A running plugin. Ends with this value, or when this program ends.
pub struct Runner {
    child: Child,
    to: ChildStdin,
    from: Receiver<FromPlugin>,
    _job: Job,
}

impl Drop for Runner {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Runner {
    pub fn start(program: &Path, code: &str, language: &str, patience: Duration) -> Result<Self, Trouble> {
        let mut r = Self::launch(program).map_err(|_| Trouble::Gone)?;
        r.send(&ToPlugin::Start { code: code.into(), language: language.into() })?;
        match r.receive(Instant::now() + patience)? {
            FromPlugin::Ready => Ok(r),
            FromPlugin::Failed(why) => Err(Trouble::Failed(why)),
            _ => Err(Trouble::Gone),
        }
    }

    fn launch(program: &Path) -> io::Result<Self> {
        const NO_WINDOW: u32 = 0x0800_0000;
        let job = Job::new()?;
        let system = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        // it learns nothing about the user, such as the name in the paths of the environment
        let mut child = Command::new(program).env_clear().env("SystemRoot", &system).current_dir(&system).creation_flags(NO_WINDOW).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        // it does nothing before it is sent something
        if let Err(e) = unsafe { AssignProcessToJobObject(job.0, HANDLE(child.as_raw_handle())) } {
            let _ = child.kill();
            return Err(e.into());
        }
        let (to, out) = (child.stdin.take().expect("piped"), child.stdout.take().expect("piped"));
        let (tell, from) = channel();
        thread::spawn(move || {
            let mut out = BufReader::new(out);
            loop {
                let mut line = vec![];
                match out.by_ref().take(LONGEST).read_until(b'\n', &mut line) {
                    Ok(n) if n > 0 => {}
                    _ => return,
                }
                let Ok(m) = serde_json::from_slice(&line) else { return };
                if tell.send(m).is_err() {
                    return;
                }
            }
        });
        Ok(Self { child, to, from, _job: job })
    }

    fn send(&mut self, m: &ToPlugin) -> Result<(), Trouble> {
        let mut line = serde_json::to_vec(m).map_err(|_| Trouble::Gone)?;
        line.push(b'\n');
        self.to.write_all(&line).map_err(|_| Trouble::Gone)
    }

    fn receive(&self, until: Instant) -> Result<FromPlugin, Trouble> {
        self.from.recv_timeout(until.saturating_duration_since(Instant::now())).map_err(|e| if e == RecvTimeoutError::Timeout { Trouble::Slow } else { Trouble::Gone })
    }

    /// `fetch` gets pages for the plugin, or says why not. After any trouble but `Failed` the plugin has to be started again.
    pub fn ask(&mut self, query: &str, patience: Duration, fetch: &dyn Fn(&str) -> Result<Page, String>) -> Result<Vec<Found>, Trouble> {
        self.send(&ToPlugin::Ask { query: query.into() })?;
        let mut until = Instant::now() + patience;
        let mut pages = 0;
        loop {
            match self.receive(until)? {
                FromPlugin::Items(mut items) => {
                    items.truncate(MOST_ITEMS);
                    return Ok(items);
                }
                FromPlugin::Failed(why) => return Err(Trouble::Failed(why)),
                FromPlugin::WantsPage { url } => {
                    pages += 1;
                    let start = Instant::now();
                    let page = if pages > MOST_PAGES { Err(format!("more than {MOST_PAGES} pages for one search")) } else { fetch(&url) };
                    until += start.elapsed(); // not its fault
                    self.send(&ToPlugin::Page(page))?;
                }
                FromPlugin::Ready => return Err(Trouble::Gone),
            }
        }
    }
}
