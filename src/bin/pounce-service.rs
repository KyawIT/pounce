//! The index service of Pounce. Windows runs it as the system, because only that may read a drive's file table.

use pounce_index::{
    live::{Log, follow},
    pipe,
    volume::ntfs_drives,
};
use std::{
    env,
    error::Error,
    fs::{self, File},
    io::Write,
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command, ExitCode},
    ptr,
    sync::{Arc, Mutex, OnceLock, mpsc},
    thread,
    time::Duration,
};
use windows_sys::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_RUNNING, SERVICE_STATUS, SERVICE_STATUS_HANDLE, SERVICE_STOPPED,
    SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS, SetServiceStatus, StartServiceCtrlDispatcherW,
};

const SERVICE: &str = "PounceIndex";
const EXE: &str = "pounce-service.exe";
const LOG: &str = "service.log";
const USAGE: &str = "\
Usage: pounce-service <command>, in a terminal opened with \"Run as administrator\"

  console    run here until Ctrl+C, without installing anything
  install    copy to Program Files and run now and whenever Windows starts
  uninstall  stop and remove it";

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let r = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["run-as-service"] => dispatch(),
        ["console"] => {
            let e = serve(Arc::new(|line| println!("{line}")));
            Err(e.into())
        }
        ["install"] => install(),
        ["uninstall"] => uninstall(),
        _ => Err(USAGE.into()),
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// Runs until something fails.
fn serve(log: Log) -> String {
    let workers = thread::available_parallelism().map_or(4, |n| n.get());
    let slots = follow(ntfs_drives(), workers, log.clone());
    format!("cannot answer programs: {}", pipe::serve(slots, workers, log))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn dispatch() -> Result<(), Box<dyn Error>> {
    let mut name = wide(SERVICE);
    let table = [SERVICE_TABLE_ENTRYW { lpServiceName: name.as_mut_ptr(), lpServiceProc: Some(service_main) }, SERVICE_TABLE_ENTRYW { lpServiceName: ptr::null_mut(), lpServiceProc: None }];
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        return Err(USAGE.into()); // not started by Windows
    }
    Ok(())
}

static STOP: OnceLock<Mutex<mpsc::Sender<Option<String>>>> = OnceLock::new();

fn stop(why: Option<String>) {
    if let Some(s) = STOP.get() {
        let _ = s.lock().unwrap().send(why);
    }
}

unsafe extern "system" fn control(code: u32, _: u32, _: *mut core::ffi::c_void, _: *mut core::ffi::c_void) -> u32 {
    const ERROR_CALL_NOT_IMPLEMENTED: u32 = 120;
    match code {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => stop(None),
        SERVICE_CONTROL_INTERROGATE => {}
        _ => return ERROR_CALL_NOT_IMPLEMENTED,
    }
    0
}

unsafe extern "system" fn service_main(_: u32, _: *mut *mut u16) {
    let (send, receive) = mpsc::channel();
    let _ = STOP.set(Mutex::new(send));
    let handle = unsafe { RegisterServiceCtrlHandlerExW(wide(SERVICE).as_ptr(), Some(control), ptr::null()) };
    if handle.is_null() {
        return;
    }
    report(handle, SERVICE_RUNNING, 0);
    // next to the program, where only administrators can write
    let file = env::current_exe().ok().and_then(|exe| File::create(exe.with_file_name(LOG)).ok()).map(Mutex::new);
    let log: Log = Arc::new(move |line| {
        if let Some(f) = &file {
            let _ = writeln!(f.lock().unwrap(), "{line}");
        }
    });
    let service_log = log.clone();
    thread::spawn(move || stop(Some(serve(service_log))));
    // nothing needs saving: the index is only in memory
    let why = receive.recv().unwrap_or(None);
    if let Some(e) = &why {
        log(e);
    }
    report(handle, SERVICE_STOPPED, u32::from(why.is_some()));
}

fn report(handle: SERVICE_STATUS_HANDLE, state: u32, error: u32) {
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING { SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN } else { 0 },
        dwWin32ExitCode: error,
        ..Default::default()
    };
    unsafe { SetServiceStatus(handle, &status) };
}

fn folder() -> Result<PathBuf, Box<dyn Error>> {
    Ok(PathBuf::from(env::var_os("ProgramFiles").ok_or("Windows does not say where Program Files is.")?).join("Pounce"))
}

/// Runs a tool that comes with Windows. `args` is passed on as it is.
fn windows(tool: &str, args: &str) -> Result<(), Box<dyn Error>> {
    let path = PathBuf::from(env::var_os("SystemRoot").ok_or("Windows does not say where it is.")?).join("System32").join(tool);
    let out = Command::new(path).raw_arg(args).output()?;
    if out.status.success() { Ok(()) } else { Err(format!("{tool} {args}\n{}", String::from_utf8_lossy(&out.stdout).trim()).into()) }
}

fn exists() -> bool {
    windows("sc.exe", &format!("query {SERVICE}")).is_ok()
}

fn install() -> Result<(), Box<dyn Error>> {
    // The system runs this file, so it must lie where only administrators can change it.
    let (folder, me) = (folder()?, env::current_exe()?);
    let exe = folder.join(EXE);
    fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}\n\n{USAGE}", folder.display()))?;
    let update = exists();
    if update {
        let _ = windows("net.exe", &format!("stop {SERVICE}")); // may not be running
    }
    if me != exe {
        copy(&me, &exe)?;
    }
    if !update {
        windows("sc.exe", &format!(r#"create {SERVICE} binPath= "\"{}\" run-as-service" start= auto DisplayName= "Pounce index""#, exe.display()))?;
    }
    windows("sc.exe", &format!(r#"description {SERVICE} "Keeps the names of all files at hand so that Pounce can find them instantly.""#))?;
    // all it can do beyond an ordinary program: read permissions of closed folders, and learn who is asking
    windows("sc.exe", &format!("privs {SERVICE} SeBackupPrivilege/SeImpersonatePrivilege/SeChangeNotifyPrivilege"))?;
    windows("sc.exe", &format!("failure {SERVICE} reset= 86400 actions= restart/5000/restart/60000/restart/600000"))?;
    windows("net.exe", &format!("start {SERVICE}"))?;
    println!("Installed in {} and running.", folder.display());
    Ok(())
}

/// The old file can stay locked for a moment after the service has stopped.
fn copy(from: &PathBuf, to: &PathBuf) -> Result<(), Box<dyn Error>> {
    for _ in 0..20 {
        if fs::copy(from, to).is_ok() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(250));
    }
    fs::copy(from, to).map(|_| ()).map_err(|e| format!("{}: {e}", to.display()).into())
}

fn uninstall() -> Result<(), Box<dyn Error>> {
    if exists() {
        let _ = windows("net.exe", &format!("stop {SERVICE}")); // may not be running
        windows("sc.exe", &format!("delete {SERVICE}"))?;
    }
    let folder = folder()?;
    for file in [LOG, EXE] {
        for _ in 0..20 {
            if fs::remove_file(folder.join(file)).is_ok() || !folder.join(file).exists() {
                break;
            }
            thread::sleep(Duration::from_millis(250));
        }
    }
    let _ = fs::remove_dir(&folder); // only if nothing else is in it
    println!("Removed.");
    Ok(())
}
