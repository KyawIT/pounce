//! Things to do from the search field: volume, dark mode, Wi-Fi, lock, sleep and closing apps, and the user's own scripts.

use crate::{
    rank::{Fit, best},
    running::{self, Running},
    scripts::{self, Script},
    shell::{Com, IconKey},
    system,
    worker::{Item, Kind},
};
use std::{
    sync::atomic::{AtomicU8, Ordering},
    thread::{self, sleep},
    time::Duration,
};
use windows::{
    Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState},
    Win32::{
        Foundation::{CloseHandle, E_ACCESSDENIED, E_FAIL, ERROR_SUCCESS, HANDLE, HWND, LPARAM, WPARAM},
        Media::Audio::{Endpoints::IAudioEndpointVolume, IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender},
        Security::{AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES},
        System::{
            Com::{CLSCTX_ALL, CoCreateInstance},
            Power::{GetPwrCapabilities, SYSTEM_POWER_CAPABILITIES, SetSuspendState},
            Registry::{HKEY_CURRENT_USER, REG_DWORD, RegSetKeyValueW},
            Shutdown::LockWorkStation,
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
        UI::{
            Input::KeyboardAndMouse::{GetAsyncKeyState, VK_RETURN},
            WindowsAndMessaging::{DefWindowProcW, GetDesktopWindow, HWND_BROADCAST, SC_MONITORPOWER, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE, WM_SYSCOMMAND},
        },
    },
    core::{Error, Result, w},
};

/// Always one direction and never a toggle, so that what happens is what was on show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// in percent
    Volume(u8),
    Louder,
    Quieter,
    Mute,
    Unmute,
    DarkOn,
    DarkOff,
    WifiOn,
    WifiOff,
    Lock,
    Sleep,
    /// the app named by the target of the item
    Close,
    /// the one whose path is the target of the item
    Script,
    ScriptsFolder,
}

struct Entry {
    action: Action,
    sign: char,
    en: &'static str,
    de: &'static str,
    /// further names, separated by commas
    also: &'static str,
}

const fn entry(action: Action, sign: char, en: &'static str, de: &'static str, also: &'static str) -> Entry {
    Entry { action, sign, en, de, also }
}

const SPEAKER: char = '\u{E767}';
const CROSS: char = '\u{E8BB}';

const ENTRIES: [Entry; 11] = [
    entry(Action::Louder, '\u{E995}', "Volume up", "Lauter", "louder,lautstärke erhöhen"),
    entry(Action::Quieter, '\u{E993}', "Volume down", "Leiser", "quieter,lautstärke verringern"),
    entry(Action::Mute, '\u{E74F}', "Mute", "Ton ausschalten", "sound off,volume off,stumm,stummschalten,lautstärke aus"),
    entry(Action::Unmute, SPEAKER, "Unmute", "Ton einschalten", "sound on,volume on,stummschaltung aufheben,lautstärke ein"),
    entry(Action::DarkOn, '\u{E708}', "Turn on dark mode", "Dunkelmodus einschalten", "dark mode,dunkelmodus,dark mode on,dunkler modus,light mode off"),
    // the names are for those who want the other one, too; the title says which way it goes
    entry(Action::DarkOff, '\u{E706}', "Turn off dark mode", "Dunkelmodus ausschalten", "dark mode,dunkelmodus,dark mode off,light mode,hellmodus,heller modus,dunkler modus"),
    // not "wifi" alone, which most look for to choose a network
    entry(Action::WifiOn, '\u{E701}', "Turn on Wi-Fi", "WLAN einschalten", "wifi on,wi-fi on"),
    entry(Action::WifiOff, '\u{E701}', "Turn off Wi-Fi", "WLAN ausschalten", "wifi off,wi-fi off"),
    entry(Action::Lock, '\u{E72E}', "Lock", "Sperren", "lock screen,lock pc,bildschirm sperren,pc sperren"),
    entry(Action::Sleep, '\u{E7E8}', "Sleep", "Energie sparen", "schlafen,standby,schlafmodus"),
    entry(Action::ScriptsFolder, '\u{E838}', "Open scripts folder", "Skriptordner öffnen", "scripts folder,script,scripts,skript,skripte"),
];

impl Entry {
    fn names(&self, german: bool) -> Vec<(&'static str, bool)> {
        [(self.en, !german), (self.de, german)].into_iter().chain(self.also.split(',').map(|a| (a, false))).collect()
    }
}

/// What can be found depends on this.
pub trait Now {
    /// in percent, and whether it is muted; None without speakers
    fn volume(&mut self) -> Option<(u8, bool)>;
    fn dark(&mut self) -> bool;
    /// None without Wi-Fi
    fn wifi(&mut self) -> Option<bool>;
    fn running(&mut self) -> Vec<Running>;
    fn scripts(&mut self) -> Vec<Script>;
}

const MOST: usize = 3;
const MOST_TO_CLOSE: usize = 8;
const MOST_SCRIPTS: usize = 8;

/// `query` is folded and has single spaces. Asks `now` only what it takes, as that is slow compared with the rest.
pub fn find(query: &str, german: bool, now: &mut dyn Now) -> Vec<(Fit, Item)> {
    let scripts = now.scripts();
    // the word alone is for all of them
    let mut out: Vec<_> = if ["script", "scripts", "skript", "skripte"].contains(&query) { scripts.iter().map(|s| (Fit::Exact, s)).collect() } else { best(&scripts, |s| vec![(s.name.as_str(), true)], query, MOST_SCRIPTS) }
        .into_iter()
        .map(|(fit, s)| (fit, script_item(s)))
        .collect();
    out.extend(built_in(query, german, now));
    out.sort_by_key(|(fit, _)| *fit);
    out
}

fn script_item(s: &Script) -> Item {
    const PROMPT: char = '\u{E756}';
    let (_, file) = s.path.rsplit_once('\\').unwrap_or(("", &s.path));
    let icon = match IconKey::of_file(&s.path, false) {
        own @ IconKey::Item(_) => own,
        _ => IconKey::Sign(PROMPT),
    };
    Item { title: s.name.clone(), place: file.into(), kind: Kind::Action(Action::Script), icon, target: s.path.clone() }
}

fn built_in(query: &str, german: bool, now: &mut dyn Now) -> Vec<(Fit, Item)> {
    if let Some(rest) = to_close(query) {
        return close(rest, german, now);
    }
    if let Some(v) = volume_wanted(query) {
        return volume_item(v, german, now).map(|i| (Fit::Exact, i)).into_iter().collect();
    }
    let mut volume = None;
    let found = best(&ENTRIES, |e| e.names(german), query, ENTRIES.len());
    found.into_iter().filter_map(|(fit, e)| Some((fit, offer(e, german, now, &mut volume)?))).take(MOST).collect()
}

/// Everything that can be done now, for when nothing is typed but only actions are wanted.
pub fn every(german: bool, now: &mut dyn Now) -> Vec<Item> {
    let mut volume = None;
    let mut out: Vec<_> = now.scripts().iter().map(script_item).collect();
    out.extend(ENTRIES.iter().filter_map(|e| offer(e, german, now, &mut volume)));
    out
}

fn new_item(action: Action, sign: char, title: String, place: String) -> Item {
    Item { title, place, kind: Kind::Action(action), icon: IconKey::Sign(sign), target: String::new() }
}

fn level((v, muted): (u8, bool), german: bool) -> String {
    match (german, muted) {
        (true, true) => "Jetzt stumm".to_string(),
        (false, true) => "Now muted".to_string(),
        (true, false) => format!("Jetzt {v} %"),
        (false, false) => format!("Now {v}%"),
    }
}

fn volume_item(v: u8, german: bool, now: &mut dyn Now) -> Option<Item> {
    let title = if german { format!("Lautstärke auf {v} % stellen") } else { format!("Set volume to {v}%") };
    Some(new_item(Action::Volume(v), SPEAKER, title, level(now.volume()?, german)))
}

/// None if it would change nothing. `volume` keeps what `now` has said about it.
fn offer(e: &Entry, german: bool, now: &mut dyn Now, volume: &mut Option<Option<(u8, bool)>>) -> Option<Item> {
    let mut place = String::new();
    let possible = match e.action {
        Action::Louder | Action::Quieter | Action::Mute | Action::Unmute => {
            let (v, muted) = (*volume.get_or_insert_with(|| now.volume()))?;
            place = level((v, muted), german);
            !matches!((e.action, muted), (Action::Mute, true) | (Action::Unmute, false))
        }
        Action::DarkOn => !now.dark(),
        Action::DarkOff => now.dark(),
        Action::WifiOn => now.wifi() == Some(false),
        Action::WifiOff => now.wifi() == Some(true),
        _ => true,
    };
    possible.then(|| new_item(e.action, e.sign, if german { e.de } else { e.en }.into(), place))
}

/// What a quick key keeps of an action. Both directions of a switch are the same.
pub fn saved(action: Action, target: &str) -> String {
    match action {
        Action::Volume(v) => format!("volume {v}"),
        Action::Louder => "louder".into(),
        Action::Quieter => "quieter".into(),
        Action::Mute | Action::Unmute => "mute".into(),
        Action::DarkOn | Action::DarkOff => "dark".into(),
        Action::WifiOn | Action::WifiOff => "wifi".into(),
        Action::Lock => "lock".into(),
        Action::Sleep => "sleep".into(),
        Action::Close => format!("close {target}"),
        Action::Script => format!("script {target}"),
        Action::ScriptsFolder => "scripts".into(),
    }
}

/// The action for what `saved` made, in the direction possible now. None if there is none, such as for an app that is not open.
pub fn restore(what: &str, german: bool, now: &mut dyn Now) -> Option<Item> {
    match what.split_once(' ') {
        Some(("volume", v)) => volume_item(v.parse().ok().filter(|v| *v <= 100)?, german, now),
        Some(("close", key)) => now.running().iter().find(|r| r.key == key).map(|r| close_item(r, german)),
        Some(("script", path)) => now.scripts().iter().find(|s| s.path == path).map(script_item),
        _ => ENTRIES.iter().filter(|e| saved(e.action, "") == what).find_map(|e| offer(e, german, now, &mut None)),
    }
}

/// "volume 40", "Lautstärke 40 %"
fn volume_wanted(query: &str) -> Option<u8> {
    let rest = ["volume", "vol", "lautstärke"].iter().find_map(|w| query.strip_prefix(w)?.strip_prefix(' '))?;
    let number = rest.trim_end_matches('%').trim_end();
    number.bytes().all(|b| b.is_ascii_digit()).then(|| number.parse().ok())?.filter(|v| *v <= 100)
}

/// What is to be closed: "close x", "x schließen". Empty for the word alone.
fn to_close(query: &str) -> Option<&str> {
    const BEFORE: [&str; 5] = ["close", "quit", "schließe", "schließen", "beende"];
    const AFTER: [&str; 5] = ["close", "quit", "schließen", "schliessen", "beenden"];
    if BEFORE.iter().chain(&AFTER).any(|w| *w == query) {
        return Some("");
    }
    let before = BEFORE.iter().chain(&AFTER).find_map(|w| query.strip_prefix(w)?.strip_prefix(' '));
    before.or_else(|| AFTER.iter().find_map(|w| query.strip_suffix(w)?.strip_suffix(' ')))
}

fn close(which: &str, german: bool, now: &mut dyn Now) -> Vec<(Fit, Item)> {
    let running = now.running();
    let found = if which.is_empty() { running.iter().map(|r| (Fit::Words, r)).collect() } else { best(&running, |r| vec![(r.name.as_str(), true), (r.program.as_str(), false)], which, MOST_TO_CLOSE) };
    found.into_iter().map(|(fit, r)| (fit, close_item(r, german))).collect()
}

fn close_item(r: &Running, german: bool) -> Item {
    Item {
        title: if german { format!("{} schließen", r.name) } else { format!("Close {}", r.name) },
        place: match (r.titles.as_slice(), german) {
            ([one], _) if *one != r.name => one.clone(),
            ([_], _) => String::new(),
            (many, true) => format!("{} Fenster", many.len()),
            (many, false) => format!("{} windows", many.len()),
        },
        kind: Kind::Action(Action::Close),
        icon: r.icon.clone().unwrap_or(IconKey::Sign(CROSS)),
        target: r.key.clone(),
    }
}

impl Action {
    /// Whether the window stays open, to do it again.
    pub fn repeats(self) -> bool {
        matches!(self, Self::Louder | Self::Quieter)
    }
}

/// Needs COM on this thread. May take long.
pub fn perform(com: &Com, action: Action, target: &str, german: bool) -> Result<()> {
    match action {
        Action::Volume(v) => set_volume(|_| v),
        Action::Louder => set_volume(|v| (v + 10).min(100)),
        Action::Quieter => set_volume(|v| v.saturating_sub(10)),
        Action::Mute => unsafe { speakers()?.SetMute(true, std::ptr::null()) },
        Action::Unmute => unsafe { speakers()?.SetMute(false, std::ptr::null()) },
        Action::DarkOn => set_dark(true),
        Action::DarkOff => set_dark(false),
        Action::WifiOn => set_wifi(true),
        Action::WifiOff => set_wifi(false),
        Action::Lock => unsafe { LockWorkStation() },
        Action::Sleep => fall_asleep(),
        Action::Close => running::close(target),
        Action::Script => {
            // may run for hours, and others must not wait for it
            let path = target.to_string();
            thread::spawn(move || {
                if let Err(e) = scripts::run(&path) {
                    let (_, file) = path.rsplit_once('\\').unwrap_or(("", &path));
                    warn(&if german { format!("„{file}“ ist fehlgeschlagen: {e}") } else { format!("“{file}” has failed: {e}") });
                }
            });
            Ok(())
        }
        Action::ScriptsFolder => scripts::open_folder(com),
    }
}

fn speakers() -> Result<IAudioEndpointVolume> {
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        all.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)
    }
}

/// In percent, and whether it is muted.
pub fn volume() -> Option<(u8, bool)> {
    unsafe {
        let s = speakers().ok()?;
        Some(((s.GetMasterVolumeLevelScalar().ok()? * 100.0).round() as u8, s.GetMute().ok()?.as_bool()))
    }
}

/// Also ends muting, as nobody sets a volume to hear nothing.
fn set_volume(to: impl Fn(u8) -> u8) -> Result<()> {
    unsafe {
        let s = speakers()?;
        let now = (s.GetMasterVolumeLevelScalar()? * 100.0).round() as u8;
        s.SetMasterVolumeLevelScalar(f32::from(to(now)) / 100.0, std::ptr::null())?;
        s.SetMute(false, std::ptr::null())
    }
}

/// For apps and for Windows itself.
fn set_dark(on: bool) -> Result<()> {
    let light = u32::from(!on);
    for name in [w!("AppsUseLightTheme"), w!("SystemUsesLightTheme")] {
        let r = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, system::PERSONAL, name, REG_DWORD.0, Some((&raw const light).cast()), 4) };
        if r != ERROR_SUCCESS {
            return Err(r.into());
        }
    }
    // what is running looks again when it hears of this
    unsafe { SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, WPARAM(0), LPARAM(w!("ImmersiveColorSet").as_ptr() as isize), SMTO_ABORTIFHUNG, 200, None) };
    Ok(())
}

/// 0 for none, 1 off, 2 on. Finding out takes too long to do it for every keypress.
static WIFI: AtomicU8 = AtomicU8::new(0);

pub fn wifi() -> Option<bool> {
    match WIFI.load(Ordering::Relaxed) {
        0 => None,
        v => Some(v == 2),
    }
}

fn wifi_radio() -> Result<Option<Radio>> {
    Ok(Radio::GetRadiosAsync()?.join()?.into_iter().find(|r| r.Kind() == Ok(RadioKind::WiFi)))
}

/// Looks up what `wifi` tells.
pub fn look_at_wifi() {
    let v = match wifi_radio().ok().flatten().and_then(|r| r.State().ok()) {
        Some(RadioState::On) => 2,
        Some(RadioState::Off) => 1,
        _ => 0,
    };
    WIFI.store(v, Ordering::Relaxed);
}

fn set_wifi(on: bool) -> Result<()> {
    let radio = wifi_radio()?.ok_or_else(|| Error::from(E_FAIL))?;
    let access = Radio::RequestAccessAsync()?.join()?;
    if access != RadioAccessStatus::Allowed || radio.SetStateAsync(if on { RadioState::On } else { RadioState::Off })?.join()? != RadioAccessStatus::Allowed {
        return Err(E_ACCESSDENIED.into());
    }
    look_at_wifi();
    Ok(())
}

fn fall_asleep() -> Result<()> {
    unsafe {
        // letting go of Enter would wake the PC again
        for _ in 0..100 {
            if GetAsyncKeyState(i32::from(VK_RETURN.0)) >= 0 {
                break;
            }
            sleep(Duration::from_millis(20));
        }
        sleep(Duration::from_millis(300));
        let mut can = SYSTEM_POWER_CAPABILITIES::default();
        if GetPwrCapabilities(&mut can) && can.AoAc {
            // PCs with Modern Standby sleep when the screen goes off
            DefWindowProcW(GetDesktopWindow(), WM_SYSCOMMAND, WPARAM(SC_MONITORPOWER as usize), LPARAM(2));
            return Ok(());
        }
        allow_sleep()?;
        if SetSuspendState(false, false, false) { Ok(()) } else { Err(Error::from_thread()) }
    }
}

/// Turns on the right to put the PC to sleep, which every user has but which is off at first.
fn allow_sleep() -> Result<()> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut token)?;
        let mut p = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Attributes: SE_PRIVILEGE_ENABLED, ..Default::default() }] };
        let r = LookupPrivilegeValueW(None, SE_SHUTDOWN_NAME, &mut p.Privileges[0].Luid).and_then(|()| AdjustTokenPrivileges(token, false, Some(&p), 0, None, None));
        let _ = CloseHandle(token);
        r
    }
}

/// Tells the user that an action failed. Returns once they have read it.
pub fn complain(e: &Error, german: bool) {
    warn(&if german { format!("Das hat nicht geklappt: {}", e.message()) } else { format!("That did not work: {}", e.message()) });
}

fn warn(text: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONWARNING, MB_SETFOREGROUND, MB_TOPMOST, MessageBoxW};
    unsafe { MessageBoxW(None::<HWND>, &windows::core::HSTRING::from(text), w!("Pounce"), MB_ICONWARNING | MB_SETFOREGROUND | MB_TOPMOST) };
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        volume: Option<(u8, bool)>,
        dark: bool,
        wifi: Option<bool>,
        asked: usize,
        scripts: Vec<Script>,
    }

    impl Now for Fake {
        fn volume(&mut self) -> Option<(u8, bool)> {
            self.asked += 1;
            self.volume
        }
        fn dark(&mut self) -> bool {
            self.dark
        }
        fn wifi(&mut self) -> Option<bool> {
            self.wifi
        }
        fn scripts(&mut self) -> Vec<Script> {
            self.scripts.clone()
        }
        fn running(&mut self) -> Vec<Running> {
            self.asked += 1;
            let r = |name: &str, program: &str, titles: &[&str]| Running { name: name.into(), program: program.into(), key: program.into(), icon: None, titles: titles.iter().map(|t| t.to_string()).collect() };
            vec![r("Editor", "notepad", &["a.txt"]), r("Brave Browser", "brave", &["x", "y"]), r("Rechner", "", &["Rechner"])]
        }
    }

    fn fake() -> Fake {
        Fake { volume: Some((40, false)), dark: true, wifi: Some(true), asked: 0, scripts: vec![] }
    }

    fn titles(q: &str, german: bool, now: &mut Fake) -> Vec<String> {
        find(q, german, now).into_iter().map(|(_, i)| i.title).collect()
    }

    #[test]
    fn only_what_would_change_something_is_offered() {
        let mut now = fake();
        assert_eq!(titles("dunkelmodus", true, &mut now), ["Dunkelmodus ausschalten"]);
        assert_eq!(titles("wlan", true, &mut now), ["WLAN ausschalten"]);
        assert_eq!(titles("ton", true, &mut now), ["Ton ausschalten"]);
        assert_eq!(titles("wlan ein", true, &mut now), [""; 0], "never the opposite of what is asked for");
        now = Fake { volume: Some((40, true)), dark: false, wifi: Some(false), asked: 0, scripts: vec![] };
        assert_eq!(titles("dark mode", false, &mut now), ["Turn on dark mode"]);
        assert_eq!(titles("wifi", false, &mut now), ["Turn on Wi-Fi"]);
        assert_eq!(titles("unmute", false, &mut now), ["Unmute"]);
        now = Fake { volume: None, dark: false, wifi: None, asked: 0, scripts: vec![] };
        for q in ["volume", "volume 40", "wifi", "mute"] {
            assert_eq!(titles(q, false, &mut now), [""; 0], "{q}");
        }
    }

    #[test]
    fn volume_by_number() {
        for (q, v) in [("volume 40", Some(40)), ("lautstärke 7 %", Some(7)), ("vol 100%", Some(100)), ("volume 101", None), ("volume 0", Some(0)), ("volume", None), ("volume ", None), ("volume x", None), ("volumes 4", None), ("volume +5", None)] {
            assert_eq!(volume_wanted(q), v, "{q}");
        }
        let found = find("lautstärke 70", true, &mut fake());
        assert_eq!((found[0].1.title.as_str(), found[0].1.place.as_str(), found[0].1.kind), ("Lautstärke auf 70 % stellen", "Jetzt 40 %", Kind::Action(Action::Volume(70))));
        assert_eq!(titles("lautstärke", true, &mut fake()), ["Ton ausschalten", "Lauter", "Leiser"]);
    }

    #[test]
    fn closing() {
        for q in ["close brave", "brave schließen", "beende brave", "browser beenden", "schließen brave"] {
            let found = find(q, true, &mut fake());
            assert_eq!((found.len(), found[0].1.title.as_str(), found[0].1.place.as_str(), found[0].1.target.as_str()), (1, "Brave Browser schließen", "2 Fenster", "brave"), "{q}");
        }
        assert_eq!(titles("close notepad", false, &mut fake()), ["Close Editor"]);
        assert_eq!(titles("schließen", true, &mut fake()).len(), 3);
        assert_eq!(find("rechner schließen", true, &mut fake())[0].1.place, "");
        assert_eq!(titles("close nothing", false, &mut fake()), [""; 0]);
        assert_eq!(to_close("closet"), None);
        assert_eq!(to_close("disclose"), None);
    }

    #[test]
    fn every_action_possible_now_is_listed() {
        let titles: Vec<_> = every(false, &mut fake()).into_iter().map(|i| i.title).collect();
        assert_eq!(titles, ["Volume up", "Volume down", "Mute", "Turn off dark mode", "Turn off Wi-Fi", "Lock", "Sleep", "Open scripts folder"]);
    }

    #[test]
    fn scripts_are_found_by_name() {
        let script = |name: &str| Script { name: name.into(), path: format!(r"C:\s\{name}.ps1") };
        let mut now = Fake { scripts: vec![script("Alles schließen"), script("Backup")], ..fake() };
        let found = find("back", true, &mut now);
        assert_eq!((found[0].1.place.as_str(), found[0].1.kind), ("Backup.ps1", Kind::Action(Action::Script)));
        assert_eq!(titles("alles schließen", true, &mut now), ["Alles schließen"], "although it sounds like closing an app");
        assert_eq!(titles("skripte", true, &mut now), ["Alles schließen", "Backup", "Skriptordner öffnen"]);
        assert_eq!(restore(&saved(Action::Script, r"C:\s\Backup.ps1"), true, &mut now).unwrap().title, "Backup");
        assert!(restore(r"script C:\elsewhere\x.ps1", true, &mut now).is_none(), "only from the folder");
    }

    #[test]
    fn what_is_saved_comes_back() {
        let mut now = fake();
        for e in &ENTRIES {
            let back = restore(&saved(e.action, ""), true, &mut now).unwrap();
            let Kind::Action(a) = back.kind else { panic!() };
            assert_eq!(saved(a, ""), saved(e.action, ""));
        }
        assert_eq!(restore("dark", true, &mut now).unwrap().title, "Dunkelmodus ausschalten");
        now.dark = false;
        assert_eq!(restore("dark", true, &mut now).unwrap().title, "Dunkelmodus einschalten");
        assert_eq!(restore("volume 30", true, &mut now).unwrap().kind, Kind::Action(Action::Volume(30)));
        assert_eq!(restore("close brave", true, &mut now).unwrap().title, "Brave Browser schließen");
        for gone in ["close x", "volume 300", "nonsense", ""] {
            assert!(restore(gone, true, &mut now).is_none(), "{gone}");
        }
    }

    #[test]
    fn ordinary_searches_ask_for_nothing() {
        let mut now = fake();
        for q in ["report", "firefox", "2+2", "x"] {
            assert_eq!(titles(q, true, &mut now), [""; 0], "{q}");
        }
        assert_eq!(now.asked, 0);
    }

    #[test]
    fn this_pc_answers_quickly() {
        let _com = crate::shell::Com::new();
        let _ = volume();
        let t = std::time::Instant::now();
        let v = volume();
        println!("volume {v:?} in {:?}", t.elapsed());
        assert!(v.is_none_or(|(v, _)| v <= 100));
        let mut names = Default::default();
        let _ = running::list(&[], &mut names);
        let t = std::time::Instant::now();
        let n = running::list(&[], &mut names).len();
        println!("{n} running apps in {:?}", t.elapsed());
        look_at_wifi();
        println!("Wi-Fi {:?}", wifi());
        let mut can = SYSTEM_POWER_CAPABILITIES::default();
        unsafe { GetPwrCapabilities(&mut can) };
        println!("Modern Standby {}, S3 {}", can.AoAc, can.SystemS3);
    }
}
