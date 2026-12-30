//! The user's own scripts: whatever lies in one folder can be run from the search field.

use crate::{
    shell::{self, Com},
    system,
};
use std::{
    env, fs,
    io::{self, Read, pipe},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::RwLock,
};
use windows::Win32::{
    Globalization::{CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar},
    System::Threading::{CREATE_NEW_CONSOLE, CREATE_NO_WINDOW},
};

/// Run by us, and without a window unless they ask for one.
const QUIET: [&str; 3] = ["ps1", "bat", "cmd"];
/// Opened as by a double click.
const OPENED: [&str; 6] = ["exe", "lnk", "py", "pyw", "ahk", "vbs"];
/// As much of the end of the output as is shown after a failure, in bytes.
const TAIL: usize = 1500;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Script {
    /// the file name without its extension
    pub name: String,
    pub path: String,
}

static SCRIPTS: RwLock<Vec<Script>> = RwLock::new(vec![]);

pub fn folder() -> PathBuf {
    PathBuf::from(env::var_os("APPDATA").unwrap_or_default()).join(r"Pounce\Scripts")
}

/// Looks up what `all` tells.
pub fn look() {
    let found = list(&folder());
    *SCRIPTS.write().unwrap() = found;
}

pub fn all() -> Vec<Script> {
    SCRIPTS.read().unwrap().clone()
}

fn extension(path: &Path) -> String {
    path.extension().unwrap_or_default().to_string_lossy().to_lowercase()
}

fn list(folder: &Path) -> Vec<Script> {
    let files = fs::read_dir(folder).into_iter().flatten().flatten().map(|f| f.path());
    let runs = files.filter(|p| QUIET.iter().chain(&OPENED).any(|e| *e == extension(p)) && p.is_file());
    let mut out: Vec<_> = runs.filter_map(|p| Some(Script { name: p.file_stem()?.to_str()?.into(), path: p.to_str()?.into() })).collect();
    out.sort_by_cached_key(|s| s.name.to_lowercase());
    out
}

/// Opens the folder in Explorer. The first time, makes it and puts an explanation in it.
pub fn open_folder(com: &Com) -> windows::core::Result<()> {
    let folder = folder();
    if !folder.exists() {
        fs::create_dir_all(&folder)?;
        let (name, text) = if system::german() { ("Liesmich.txt", GERMAN) } else { ("Read me.txt", ENGLISH) };
        fs::write(folder.join(name), text.replace('\n', "\r\n"))?;
    }
    shell::open(com, &folder.to_string_lossy())
}

const ENGLISH: &str = "\u{FEFF}Scripts in this folder can be run from Pounce: type the file name and press Enter.

- .ps1, .bat and .cmd run without a window. If one fails (exit code other than 0), Pounce shows the end of its output.
- To see the window, put a comment with  pounce: window  in one of the first five lines:
    PowerShell:  # pounce: window
    Batch:       rem pounce: window
  It closes when the script ends, unless the script waits (Read-Host or pause).
- .exe, .lnk, .py, .pyw, .ahk and .vbs open as with a double click.
- PowerShell scripts from the internet run only if they are signed or unblocked in their Properties.
- PowerShell scripts with special characters should be saved as \"UTF-8 with BOM\".
- Ctrl+Enter shows a script in this folder, Ctrl+K gives it a quick key.
";

const GERMAN: &str = "\u{FEFF}Skripte in diesem Ordner lassen sich mit Pounce starten: Dateinamen eintippen und Enter drücken.

- .ps1, .bat und .cmd laufen ohne Fenster. Schlägt eines fehl (Exitcode ungleich 0), zeigt Pounce das Ende seiner Ausgabe.
- Soll das Fenster sichtbar sein, gehört ein Kommentar mit  pounce: window  in eine der ersten fünf Zeilen:
    PowerShell:  # pounce: window
    Batch:       rem pounce: window
  Es schließt sich am Ende des Skripts, außer das Skript wartet (Read-Host oder pause).
- .exe, .lnk, .py, .pyw, .ahk und .vbs werden wie mit einem Doppelklick geöffnet.
- PowerShell-Skripte aus dem Internet laufen nur, wenn sie signiert oder in den Eigenschaften zugelassen sind.
- PowerShell-Skripte mit Umlauten am besten als \"UTF-8 mit BOM\" speichern.
- Strg+Enter zeigt ein Skript in diesem Ordner, Strg+K gibt ihm ein Kürzel.
";

/// Whether one of the first lines says "pounce: window".
fn wants_window(start: &[u8]) -> bool {
    let start = String::from_utf8_lossy(start).to_lowercase();
    start.lines().take(5).any(|l| l.split_once("pounce:").is_some_and(|(_, what)| what.trim() == "window"))
}

/// Runs a script to its end. The error is a text for the user.
pub fn run(path: &str) -> Result<(), String> {
    let file = Path::new(path);
    if !QUIET.contains(&extension(file).as_str()) {
        return shell::open(&Com::new(), path).map_err(|e| e.message());
    }
    run_quiet(file).map_err(|e| e.to_string())?
}

fn run_quiet(file: &Path) -> io::Result<Result<(), String>> {
    let mut start = vec![];
    fs::File::open(file)?.take(2000).read_to_end(&mut start)?;
    let mut c = if extension(file) == "ps1" {
        let system = env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let mut c = Command::new(format!(r"{system}\System32\WindowsPowerShell\v1.0\powershell.exe"));
        // own scripts run, those from the internet need a signature
        c.args(["-NoLogo", "-NoProfile", "-ExecutionPolicy", "RemoteSigned"]);
        if !wants_window(&start) {
            c.args(["-NonInteractive", "-OutputFormat", "Text"]);
        }
        c.arg("-File").arg(file);
        c
    } else {
        Command::new(file)
    };
    c.current_dir(file.parent().unwrap_or(Path::new(".")));
    if wants_window(&start) {
        c.creation_flags(CREATE_NEW_CONSOLE.0).spawn()?.wait()?;
        return Ok(Ok(())); // the user has seen how it went
    }
    let (mut from, to) = pipe()?;
    c.creation_flags(CREATE_NO_WINDOW.0).stdin(Stdio::null()).stdout(to.try_clone()?).stderr(to);
    let mut child = c.spawn()?;
    drop(c); // holds the other end of the pipe
    let (mut tail, mut some) = (vec![], [0; 4096]);
    loop {
        let n = from.read(&mut some)?;
        if n == 0 {
            break;
        }
        tail.extend_from_slice(&some[..n]);
        tail.drain(..tail.len().saturating_sub(TAIL));
    }
    let status = child.wait()?;
    if status.success() {
        return Ok(Ok(()));
    }
    let code = status.code().unwrap_or(-1);
    Ok(Err(format!("Exit code {code}\n\n{}", text(&tail).trim())))
}

/// Console programs write UTF-8 or the old code page of the country.
fn text(bytes: &[u8]) -> String {
    // the beginning may be cut in the middle of a character
    let start = bytes.iter().take(3).take_while(|b| (0x80..0xC0).contains(*b)).count();
    if let Ok(s) = str::from_utf8(&bytes[start..]) {
        return s.into();
    }
    let mut out = vec![0; bytes.len()];
    let n = unsafe { MultiByteToWideChar(CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, Some(&mut out)) };
    String::from_utf16_lossy(&out[..n.max(0) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_are_listed_and_run() {
        let folder = env::temp_dir().join(format!("test-pounce scripts & ü {}", std::process::id()));
        fs::create_dir_all(folder.join("folder.bat")).unwrap();
        let write = |name: &str, text: &str| {
            fs::write(folder.join(name), text).unwrap();
            folder.join(name).to_str().unwrap().to_string()
        };
        let good = write("b good.ps1", "Set-Content done.txt ok");
        let bad = write("A bad.bat", "@echo off\r\necho first\r\necho missing 1>&2\r\nexit /b 3");
        let thrown = write("c thrown.PS1", "throw 'no such luck'");
        let asks = write("d asks.ps1", "Read-Host 'name'; exit 5");
        let long = write("e long.cmd", "@for /l %%i in (1,1,2000) do @echo line %%i\r\n@exit /b 1");
        write("notes.txt", "");
        let names: Vec<_> = list(&folder).into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["A bad", "b good", "c thrown", "d asks", "e long"]);

        // each starts a program of its own, so all at once
        std::thread::scope(|t| {
            t.spawn(|| {
                assert_eq!(run(&good), Ok(()));
                assert_eq!(fs::read_to_string(folder.join("done.txt")).unwrap().trim(), "ok", "runs in its folder");
            });
            t.spawn(|| {
                let e = run(&bad).unwrap_err();
                assert!(e.starts_with("Exit code 3") && e.contains("first") && e.contains("missing"), "{e}");
            });
            t.spawn(|| assert!(run(&thrown).unwrap_err().contains("no such luck")));
            t.spawn(|| assert!(run(&asks).is_err(), "nobody can answer, so it must not wait"));
            t.spawn(|| {
                let e = run(&long).unwrap_err();
                assert!(e.contains("line 2000") && !e.contains("line 1\r"), "only the end");
            });
            t.spawn(|| assert!(run(r"C:\no such script.ps1").is_err()));
        });
        fs::remove_dir_all(&folder).unwrap();
        assert!(list(&folder).is_empty());
    }

    #[test]
    fn a_window_only_when_asked_for() {
        assert!(wants_window(b"# Pounce: Window\r\nRead-Host"));
        assert!(wants_window(b"@echo off\r\nrem pounce: window\r\n"));
        assert!(!wants_window(b"1\n2\n3\n4\n5\n# pounce: window"));
        assert!(!wants_window(b"# pounce opens a window"));
    }

    #[test]
    fn old_code_pages_are_read() {
        assert_eq!(text("für".as_bytes()), "für");
        assert_eq!(text(&"ü!".as_bytes()[1..]), "!");
        assert!(text(b"f\x81r").starts_with('f'));
    }
}
