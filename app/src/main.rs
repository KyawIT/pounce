//! The search window of Pounce. Runs all the time, without administrator rights, and opens on a double tap of Ctrl.
#![windows_subsystem = "windows"]

mod actions;
mod bench;
mod calc;
mod clip;
mod draw;
mod edit;
mod filters;
mod grid;
mod inside;
mod picture;
mod money;
mod plugins;
mod preview;
mod online;
mod quick;
mod rank;
mod running;
mod scripts;
mod settings;
mod shell;
mod system;
mod tap;
mod units;
mod web;
mod worker;

use actions::Action;
use bench::Bench;
use clip::Clips;
use inside::Inside;
use online::{Online, Service};
use plugins::Plugins;
use draw::{BUTTON, Canvas, ICON, INPUT, Row, Scene, TILE_ICON, Theme, WIDTH};
use edit::{Edit, To};
use filters::Chosen;
use grid::{Move, Shape};
use preview::{Look, Wanted, Why};
use quick::Codes;
use shell::IconKey;
use std::{
    borrow::Cow,
    cell::RefCell,
    collections::HashSet,
    env,
    ffi::c_void,
    sync::{Arc, RwLock},
    time::Instant,
};
use tap::{DoubleTap, Key};
use windows::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::{
            Dwm::{DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmExtendFrameIntoClientArea, DwmSetWindowAttribute},
            Gdi::{GetMonitorInfoW, HBRUSH, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, ValidateRect},
        },
        System::{LibraryLoader::GetModuleHandleW, Threading::{CreateMutexW, GetCurrentProcess, TerminateProcess}},
        UI::{
            Controls::MARGINS,
            HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext},
            Input::{
                GetRawInputData, HRAWINPUT,
                Ime::{CFS_POINT, COMPOSITIONFORM, ImmGetContext, ImmReleaseContext, ImmSetCompositionWindow},
                KeyboardAndMouse::{
                    GetKeyState, HOT_KEY_MODIFIERS, INPUT, INPUT_MOUSE, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, ReleaseCapture, SendInput, SetCapture, VIRTUAL_KEY, VK_1, VK_2, VK_3, VK_4, VK_A, VK_BACK, VK_C, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END,
                    VK_ESCAPE, VK_HOME, VK_K, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP, VK_V, VK_X,
                },
                RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT, RIDEV_INPUTSINK, RIDEV_REMOVE, RIM_TYPEKEYBOARD, RIM_TYPEMOUSE, RegisterRawInputDevices,
            },
            Shell::{QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState},
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, PCWSTR, w},
};
use worker::{Files, Inbox, Item, Kind, News, Scope, Workers};

const CLASS: PCWSTR = w!("PounceSearch");
const WM_NEWS: u32 = WM_APP;
const WM_TRAY: u32 = WM_APP + 1;
/// Sent by a second start of the program.
const WM_OPEN: u32 = WM_APP + 2;
/// Number of a query whose results nobody waits for. It gets the connection and the service ready for the first keypress.
const NOBODY: u64 = 0;
/// With WM_CLOSE: end the program. Without it, as from Alt+F4, only the window goes.
const CLOSE_FOR_GOOD: usize = 1;
const BLINK: usize = 1;
const TYPE: usize = 2;
const MENU_OPEN: usize = 1;
const MENU_START: usize = 2;
const MENU_QUIT: usize = 3;
const MENU_INSIDE: usize = 4;
const MENU_ONLINE: usize = 5;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

struct Words {
    hint: &'static str,
    hint_grid: &'static str,
    hint_clips: &'static str,
    none: &'static str,
    off: &'static str,
    old: &'static str,
    loading: &'static str,
    kinds: [&'static str; 8],
    /// what Enter does with an answer
    copy: &'static str,
    /// before a quick key
    quick: &'static str,
    hint_quick: &'static str,
    /// what Enter does while a quick key is typed: save, remove, replace (before a name); then what is wrong: too long, not saved
    quick_notes: [&'static str; 5],
    /// what Space does with the selected file
    look: &'static str,
    /// what Tab does with an app that has a plugin
    tab: &'static str,
    /// what the keys do in a preview
    look_keys: &'static str,
    /// the same for the clipboard history
    look_clip: &'static str,
    /// the same for one with pages, and what stands before their number
    look_pages: [&'static str; 2],
    /// empty, unreadable, only online, unknown kind of file
    look_notes: [&'static str; 4],
    /// in a folder: one, several; then that only the beginning is shown
    look_facts: [&'static str; 3],
    /// the last two for how many files are still to be read
    menu: [&'static str; 8],
}

const ENGLISH: Words = Words {
    hint: "Search apps, settings and files, / for filters",
    hint_grid: "Search apps",
    hint_clips: "Search, Shift+Del: remove",
    none: "Nothing found",
    off: "Files are missing here: the Pounce index service is not running",
    old: "Filters need the newer version of the Pounce index service",
    loading: "Some drives are still being indexed",
    kinds: ["App", "Setting", "Folder", "File", "Action", "Filter", "History", "Contents"],
    copy: "Enter: copy",
    quick: "Key",
    hint_quick: "Quick key",
    quick_notes: ["Enter: save, Esc: cancel", "Enter: no quick key, Esc: cancel", "Enter: save. This key will be taken from", "8 characters at most", "Could not be saved"],
    look: "Space: preview",
    tab: "Tab: search inside",
    look_keys: "Enter: open    Space: back    ↑ ↓: other results",
    look_clip: "Enter: copy    Space: back    ↑ ↓: other entries",
    look_pages: ["    Page ↑ ↓: turn pages", "Page"],
    look_notes: ["Empty", "Cannot be read", "Only online, not on this PC", "No preview for this kind of file"],
    look_facts: ["item", "items", "beginning only"],
    menu: ["Open", "Start with Windows", "Quit", "Search inside files", "to go:", "files", "Online results…", "Text in pictures: Windows has no language for it"],
};
const GERMAN: Words = Words {
    hint: "Apps, Einstellungen, Dateien suchen, / für Filter",
    hint_grid: "Apps suchen",
    hint_clips: "Suchen, Umschalt+Entf: löschen",
    none: "Nichts gefunden",
    off: "Dateien fehlen hier: Der Pounce-Indexdienst läuft nicht",
    old: "Filter brauchen die neuere Version des Pounce-Indexdienstes",
    loading: "Einige Laufwerke werden noch eingelesen",
    kinds: ["App", "Einstellung", "Ordner", "Datei", "Aktion", "Filter", "Verlauf", "Im Inhalt"],
    copy: "Enter: kopieren",
    quick: "Kürzel",
    hint_quick: "Kürzel eingeben",
    quick_notes: ["Enter: speichern, Esc: abbrechen", "Enter: kein Kürzel, Esc: abbrechen", "Enter: speichern. Das Kürzel gehört dann nicht mehr zu", "Höchstens 8 Zeichen", "Speichern hat nicht geklappt"],
    look: "Leertaste: Vorschau",
    tab: "Tab: darin suchen",
    look_keys: "Enter: öffnen    Leertaste: zurück    ↑ ↓: andere Treffer",
    look_clip: "Enter: kopieren    Leertaste: zurück    ↑ ↓: andere Einträge",
    look_pages: ["    Bild ↑ ↓: blättern", "Seite"],
    look_notes: ["Leer", "Kann nicht gelesen werden", "Nur online, nicht auf diesem PC", "Keine Vorschau für diese Art von Datei"],
    look_facts: ["Element", "Elemente", "nur der Anfang"],
    menu: ["Öffnen", "Mit Windows starten", "Beenden", "In Dateien suchen", "noch", "Dateien", "Online-Ergebnisse …", "Text in Bildern: In Windows fehlt eine Sprache dafür"],
};

/// While the user types a quick key for an item.
struct Naming {
    item: Item,
    /// to go back to
    text: String,
    shape: Shape,
    failed: bool,
}

/// The preview of the selected item.
struct Shown {
    item: Item,
    page: u32,
    /// None while it is on its way
    look: Option<Look>,
}

struct App {
    window: HWND,
    words: &'static Words,
    canvas: Canvas,
    theme: Theme,
    dpi: f32,
    /// top left corner of the window
    place: (i32, i32),
    /// lower end of the screen, above the taskbar
    floor: i32,
    visible: bool,
    edit: Edit,
    /// filters in use
    chosen: Chosen,
    caret_on: bool,
    /// first half of a character that takes two messages
    half: Option<u16>,
    /// a list of all kinds of results, or a grid of apps
    shape: Shape,
    items: Vec<Item>,
    /// what came from the internet for the query with this number
    online: Option<(u64, Vec<Item>)>,
    files: Files,
    selected: usize,
    top: usize,
    /// numbers of the latest query and of the one whose results are on show
    asked: u64,
    shown: u64,
    /// Enter was pressed before the results came; whether to show the file in its folder
    enter: Option<bool>,
    codes: Arc<RwLock<Codes>>,
    naming: Option<Naming>,
    preview: Option<Shown>,
    /// counts what the previews were asked for
    looks: u64,
    /// the arrow keys were used since the text last changed, so Space is for the selected item
    browsed: bool,
    mouse: POINT,
    wheel: i32,
    workers: Workers,
    icons_asked: HashSet<(IconKey, i32)>,
    tap: DoubleTap,
    mouse_watched: bool,
    shortcut: &'static str,
    taskbar_made: u32,
    bench: Option<Bench>,
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if let Err(e) = run(&args) {
        let text = HSTRING::from(format!("Pounce cannot start: {e}"));
        unsafe { MessageBoxW(None, &text, w!("Pounce"), MB_ICONERROR) };
    }
}

fn run(args: &[String]) -> windows::core::Result<()> {
    unsafe {
        let _mutex = CreateMutexW(None, false, w!(r"Local\Pounce"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(w) = FindWindowW(CLASS, None) {
                let mut process = 0;
                GetWindowThreadProcessId(w, Some(&mut process));
                let _ = AllowSetForegroundWindow(process);
                let _ = PostMessageW(Some(w), WM_OPEN, WPARAM(0), LPARAM(0));
            }
            return Ok(());
        }
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
        let instance = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW { lpfnWndProc: Some(procedure), hInstance: instance, lpszClassName: CLASS, hCursor: LoadCursorW(None, IDC_ARROW)?, hbrBackground: HBRUSH::default(), ..Default::default() };
        RegisterClassW(&class);
        let window = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST, CLASS, w!("Pounce"), WS_POPUP, 0, 0, 10, 10, None, None, Some(instance), None)?;

        let german = system::german();
        let inbox = Inbox::default();
        let (to, target) = (inbox.clone(), window.0 as usize);
        let codes = Arc::new(RwLock::new(Codes::load()));
        let tell = move |news| {
            to.lock().unwrap().push(news);
            let _ = PostMessageW(Some(HWND(target as *mut c_void)), WM_NEWS, WPARAM(0), LPARAM(0));
        };
        let clips = Clips::load();
        let changed = tell.clone();
        clips.watch(move || changed(News::Done));
        let inside = Inside::load();
        inside.keep_running();
        let answered = tell.clone();
        let online = Online::load(german, move |n, items| answered(News::Online(n, items)));
        let answered = tell.clone();
        let plugins = Plugins::load(german, move |n, items| answered(News::Online(n, items)));
        let workers = Workers::start(german, codes.clone(), clips, inside, online, plugins, tell);
        INBOX.set(Some(inbox));
        watch(window, 6, true)?;
        let shortcut = [(MOD_ALT, "Alt+Space"), (MOD_CONTROL | MOD_SHIFT, "Ctrl+Shift+Space"), (MOD_CONTROL | MOD_ALT, "Ctrl+Alt+Space")]
            .into_iter()
            .find(|(m, _): &(HOT_KEY_MODIFIERS, _)| RegisterHotKey(Some(window), 1, *m | MOD_NOREPEAT, u32::from(VK_SPACE.0)).is_ok())
            .map_or("", |(_, name)| name);
        let bench = match args {
            [a, file] if a == "bench" => Some(Bench::new(file.into())),
            _ => None,
        };
        let mut app = App::new(window, german, codes, workers, shortcut, bench)?;
        app.tray();
        app.warm_up();
        if app.bench.is_some() {
            app.open();
            SetTimer(Some(window), TYPE, bench::KEY_PAUSE, None);
        }
        APP.set(Some(app));

        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        if let Some(app) = APP.take() {
            system::tray(app.window, WM_TRAY, false, "");
        }
        end();
    }
    Ok(())
}

/// Ends the program without the usual farewell of every library. Everything is saved by now, and with it Windows
/// reports a crash (0x87A) after a page of a PDF was shown.
fn end() {
    let _ = unsafe { TerminateProcess(GetCurrentProcess(), 0) };
}

thread_local! {
    static INBOX: RefCell<Option<Inbox>> = const { RefCell::new(None) };
}

/// Starts or stops hearing of keys (6) or mouse input (2) that go to other programs.
fn watch(window: HWND, usage: u16, on: bool) -> windows::core::Result<()> {
    let device = RAWINPUTDEVICE { usUsagePage: 1, usUsage: usage, dwFlags: if on { RIDEV_INPUTSINK } else { RIDEV_REMOVE }, hwndTarget: if on { window } else { HWND::default() } };
    unsafe { RegisterRawInputDevices(&[device], size_of::<RAWINPUTDEVICE>() as u32) }
}

unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let default = || unsafe { DefWindowProcW(window, message, w, l) };
    if message == WM_DESTROY {
        unsafe { PostQuitMessage(0) };
        return LRESULT(0);
    }
    if message == WM_TRAY {
        match l.0 as u32 {
            WM_LBUTTONUP => with(App::open),
            WM_RBUTTONUP => menu(window),
            _ => None,
        };
        return LRESULT(0);
    }
    // Windows calls back while `App` is at work, for example when it shows the window; those calls need nothing special.
    with(|a| a.handle(message, w, l)).flatten().unwrap_or_else(default)
}

fn with<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|a| a.try_borrow_mut().ok()?.as_mut().map(f))
}

/// The menu of the tray icon. Runs its own message loop, so `App` must not be in use.
fn menu(window: HWND) -> Option<()> {
    let (words, inside) = with(|a| (a.words, a.workers.inside.clone()))?;
    unsafe {
        let m = CreatePopupMenu().ok()?;
        let started = if system::starts_with_windows() { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(m, MF_STRING, MENU_OPEN, &HSTRING::from(words.menu[0]));
        let _ = AppendMenuW(m, MF_STRING | started, MENU_START, &HSTRING::from(words.menu[1]));
        let on = inside.is_on();
        let left = inside.left().filter(|_| on).map_or(String::new(), |n| format!(" ({} {n} {})", words.menu[4], words.menu[5]));
        let _ = AppendMenuW(m, MF_STRING | if on { MF_CHECKED } else { MF_UNCHECKED }, MENU_INSIDE, &HSTRING::from(format!("{}{left}", words.menu[3])));
        if on && inside.is_blind() {
            let _ = AppendMenuW(m, MF_STRING | MF_GRAYED, 0, &HSTRING::from(words.menu[7]));
        }
        let _ = AppendMenuW(m, MF_STRING, MENU_ONLINE, &HSTRING::from(words.menu[6]));
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(m, MF_STRING, MENU_QUIT, &HSTRING::from(words.menu[2]));
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        let _ = SetForegroundWindow(window); // else a click elsewhere does not close the menu
        let chosen = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, at.x, at.y, None, window, None);
        let _ = DestroyMenu(m);
        match chosen.0 as usize {
            MENU_OPEN => with(App::open),
            MENU_START => {
                system::start_with_windows(!system::starts_with_windows());
                Some(())
            }
            MENU_ONLINE => with(|a| {
                a.open();
                a.edit.clear();
                a.edit.insert("online");
                a.typed();
            }),
            MENU_INSIDE => {
                inside.switch(!on);
                Some(())
            }
            MENU_QUIT => DestroyWindow(window).ok(),
            _ => Some(()),
        }
    }
}

/// Whether a game or presentation has the screen. Games use Ctrl a lot. Of other programs that fill the screen, such as a browser
/// or a borderless game, those without a mouse pointer count.
fn in_game() -> bool {
    let mut c = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
    match unsafe { SHQueryUserNotificationState() } {
        Ok(QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE) => true,
        Ok(QUNS_BUSY) => unsafe { GetCursorInfo(&mut c) }.is_ok() && c.flags.0 == 0,
        _ => false,
    }
}

fn is_down(key: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(i32::from(key.0)) < 0 }
}

/// Whether there is a preview.
fn can_look(kind: Kind) -> bool {
    matches!(kind, Kind::File | Kind::Inside | Kind::Folder | Kind::Clip)
}

/// The signed x and y in a mouse message.
fn point(l: LPARAM) -> (f32, f32) {
    (f32::from(l.0 as i16), f32::from((l.0 >> 16) as i16))
}

impl App {
    fn new(window: HWND, german: bool, codes: Arc<RwLock<Codes>>, workers: Workers, shortcut: &'static str, bench: Option<Bench>) -> windows::core::Result<Self> {
        Ok(Self {
        window,
        words: if german { &GERMAN } else { &ENGLISH },
        canvas: Canvas::new()?,
        theme: system::theme(),
        dpi: 96.0,
        place: (0, 0),
        floor: i32::MAX,
        visible: false,
        edit: Edit::default(),
        chosen: Chosen::default(),
        caret_on: true,
        half: None,
        shape: Shape::List,
        items: vec![],
        online: None,
        files: Files::Complete,
        selected: 0,
        top: 0,
        asked: 1,
        shown: 1,
        enter: None,
        codes,
        naming: None,
        preview: None,
        looks: 0,
        browsed: false,
        mouse: POINT::default(),
        wheel: 0,
        workers,
        icons_asked: HashSet::new(),
        tap: DoubleTap::default(),
        mouse_watched: false,
        shortcut,
        taskbar_made: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
        bench,
    })
    }

    fn tray(&self) {
        let sep = if self.shortcut.is_empty() { "" } else { ", " };
        system::tray(self.window, WM_TRAY, true, &format!("Pounce: 2 × Ctrl{sep}{}", self.shortcut));
    }

    /// None leaves the message to Windows.
    fn handle(&mut self, message: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        match message {
            WM_INPUT => {
                self.raw_input(HRAWINPUT(l.0 as *mut c_void));
                return None; // Windows has to clean up
            }
            WM_HOTKEY | WM_OPEN => self.toggle(),
            WM_NEWS => self.news(),
            WM_ACTIVATE if w.0 & 0xFFFF == WA_INACTIVE as usize => self.close(),
            WM_CLOSE if w.0 != CLOSE_FOR_GOOD => self.close(),
            WM_ERASEBKGND => return Some(LRESULT(1)),
            WM_PAINT => {
                let _ = unsafe { ValidateRect(Some(self.window), None) };
                self.draw();
            }
            WM_TIMER if w.0 == BLINK => {
                self.caret_on = !self.caret_on;
                self.draw();
            }
            WM_TIMER if w.0 == TYPE => self.bench_key(),
            WM_CHAR => {
                let held = l.0 & (1 << 30) != 0;
                if w.0 != usize::from(b' ') || !self.space(held) {
                    self.character(w.0 as u16);
                }
            }
            WM_KEYDOWN => self.key(VIRTUAL_KEY(w.0 as u16)),
            WM_IME_STARTCOMPOSITION => {
                self.place_ime();
                return None;
            }
            WM_MOUSEMOVE => self.mouse_move(l, w.0 & 1 != 0),
            WM_LBUTTONDOWN => {
                let (x, y) = self.units(l);
                if y < INPUT && x >= BUTTON && self.naming.is_none() {
                    self.show_as(if self.shape == Shape::Grid { Shape::List } else { Shape::Grid });
                } else if y < INPUT {
                    let at = self.canvas.hit(self.edit.text(), self.edit.caret(), x);
                    self.edit.place(at, is_down(VK_SHIFT));
                    unsafe { SetCapture(self.window) };
                    self.moved_caret();
                }
            }
            WM_LBUTTONUP => {
                let _ = unsafe { ReleaseCapture() };
                if let Some(i) = self.item_at(l).filter(|_| self.naming.is_none()) {
                    self.selected = i;
                    self.enter(is_down(VK_CONTROL));
                }
            }
            WM_RBUTTONUP => {
                if let Some(i) = self.item_at(l) {
                    self.selected = i;
                    self.start_naming();
                }
            }
            WM_MOUSEWHEEL => {
                self.wheel += i32::from((w.0 >> 16) as i16);
                let notch = if self.shape == Shape::Grid { 120 } else { 40 };
                let lines = self.wheel / notch;
                self.wheel -= lines * notch;
                if self.preview.is_some() {
                    self.canvas.scroll_body(-20.0 * lines as f32);
                    self.draw();
                    return Some(LRESULT(0));
                }
                (self.top, self.selected) = self.shape.scroll(self.top, self.selected, -i64::from(lines), self.items.len());
                self.draw();
            }
            m if m == self.taskbar_made => self.tray(), // Explorer was restarted
            _ => return None,
        }
        Some(LRESULT(0))
    }

    fn raw_input(&mut self, input: HRAWINPUT) {
        const KEY_UP: u16 = 1;
        let (mut data, mut size) = (RAWINPUT::default(), size_of::<RAWINPUT>() as u32);
        let got = unsafe { GetRawInputData(input, RID_INPUT, Some((&raw mut data).cast()), &mut size, size_of::<RAWINPUTHEADER>() as u32) };
        if got == u32::MAX {
            return;
        }
        let key = unsafe {
            if data.header.dwType == RIM_TYPEKEYBOARD.0 {
                let k = data.data.keyboard;
                match (VIRTUAL_KEY(k.VKey) == VK_CONTROL, k.Flags & KEY_UP != 0) {
                    (true, false) => Key::CtrlDown,
                    (true, true) => Key::CtrlUp,
                    (false, false) => Key::Other,
                    (false, true) => return, // of a key pressed before
                }
            } else if data.header.dwType == RIM_TYPEMOUSE.0 && data.data.mouse.Anonymous.Anonymous.usButtonFlags != 0 {
                Key::Other
            } else {
                return;
            }
        };
        let done = self.tap.feed(key, Instant::now());
        // the mouse only matters between two taps, and sends a lot
        if self.tap.is_waiting() != self.mouse_watched && watch(self.window, 2, self.tap.is_waiting()).is_ok() {
            self.mouse_watched = self.tap.is_waiting();
        }
        if done && (self.visible || !in_game()) {
            self.toggle();
        }
    }

    /// Draws a result out of sight, so that fonts are loaded before the first keypress.
    fn warm_up(&mut self) {
        self.items = vec![Item { title: "a".into(), place: "b".into(), kind: Kind::Folder, icon: IconKey::Folder, target: String::new() }];
        self.edit.insert("c");
        self.visible = true;
        self.draw();
        self.visible = false;
        self.edit.clear();
        self.items.clear();
    }

    fn toggle(&mut self) {
        if self.visible { self.close() } else { self.open() }
    }

    fn open(&mut self) {
        if !self.visible {
            unsafe {
                let mut at = POINT::default();
                let _ = GetCursorPos(&mut at);
                let monitor = MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST);
                let (mut dpi, mut dpi_y) = (96, 96);
                let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
                let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                let _ = GetMonitorInfoW(monitor, &mut info);
                self.dpi = dpi as f32;
                let RECT { left, top, right, bottom } = info.rcWork;
                self.place = (left + (right - left - self.pixels(WIDTH)) / 2, top + (bottom - top) / 5);
                self.floor = bottom;
                self.mouse = at;
            }
            self.shape = Shape::List;
            self.naming = None;
            self.preview = None;
            self.browsed = false;
            self.chosen = Chosen::default();
            self.theme = system::theme();
            self.dress();
            self.edit.clear();
            self.items.clear();
            self.files = Files::Complete;
            (self.selected, self.top, self.enter) = (0, 0, None);
            self.asked += 1; // results still on their way are for the last time
            self.shown = self.asked;
            self.workers.refresh_apps();
            self.workers.ask(NOBODY, Scope::Everything, "e");
        }
        self.visible = true;
        self.caret_on = true;
        self.draw();
        unsafe {
            let _ = ShowWindow(self.window, SW_SHOW);
            // Windows lets a program come to the front only if it had the last input. This input does nothing else.
            SendInput(&[INPUT { r#type: INPUT_MOUSE, ..Default::default() }], size_of::<INPUT>() as i32);
            let _ = SetForegroundWindow(self.window);
        }
        self.restart_blink();
        self.draw();
    }

    fn close(&mut self) {
        if self.bench.is_some() || !self.visible {
            return;
        }
        self.visible = false;
        self.stop_looking();
        unsafe {
            let _ = KillTimer(Some(self.window), BLINK);
            let _ = ShowWindow(self.window, SW_HIDE);
        }
    }

    /// Rounded corners and, if the user likes transparency, the blurred desktop behind.
    fn dress(&self) {
        unsafe {
            let set = |what, value: i32| {
                let _ = DwmSetWindowAttribute(self.window, what, (&raw const value).cast(), 4);
            };
            set(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0);
            set(DWMWA_USE_IMMERSIVE_DARK_MODE, self.theme.dark.into());
            set(DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_TRANSIENTWINDOW.0);
            let _ = DwmExtendFrameIntoClientArea(self.window, &MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 });
        }
    }

    fn pixels(&self, units: f32) -> i32 {
        (units * self.dpi / 96.0).round() as i32
    }

    fn restart_blink(&mut self) {
        self.caret_on = true;
        unsafe {
            let ms = windows::Win32::UI::WindowsAndMessaging::GetCaretBlinkTime();
            if ms != u32::MAX && ms != 0 {
                SetTimer(Some(self.window), BLINK, ms, None);
            }
        }
    }

    fn character(&mut self, unit: u16) {
        let s = match unit {
            0xD800..0xDC00 => {
                self.half = Some(unit);
                return;
            }
            0xDC00..0xE000 => String::from_utf16(&[self.half.take().unwrap_or(0), unit]).unwrap_or_default(),
            0..32 | 127 => return, // Enter, Esc, Ctrl+letter and so on are handled as keys
            _ => String::from_utf16_lossy(&[unit]),
        };
        self.edit.insert(&s);
        self.typed();
    }

    fn key(&mut self, key: VIRTUAL_KEY) {
        let (ctrl, shift, alt) = (is_down(VK_CONTROL), is_down(VK_SHIFT), is_down(VIRTUAL_KEY(0x12)));
        let step = |single, word| if ctrl { word } else { single };
        match key {
            VK_ESCAPE if self.naming.is_some() => self.stop_naming(),
            VK_ESCAPE if self.preview.is_some() => {
                self.stop_looking();
                self.draw();
            }
            VK_PRIOR | VK_NEXT if self.preview.is_some() => self.turn(key == VK_NEXT),
            VK_TAB | VK_1 | VK_2 | VK_3 | VK_4 | VK_K | VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT if self.naming.is_some() => {}
            VK_K if ctrl && !alt => self.start_naming(),
            VK_ESCAPE if self.edit.text().is_empty() && !self.chosen.is_empty() => {
                self.chosen = Chosen::default();
                self.typed();
            }
            VK_BACK if self.edit.caret() == 0 && self.edit.selection().is_empty() && !self.chosen.is_empty() => {
                self.chosen.remove_last();
                self.typed();
            }
            VK_TAB => self.narrow(),
            VK_ESCAPE if self.edit.text().is_empty() && self.shape == Shape::Grid => self.show_as(Shape::List),
            VK_ESCAPE if self.edit.text().is_empty() => self.close(),
            VK_ESCAPE => {
                self.edit.clear();
                self.typed();
            }
            VK_RETURN => self.enter(ctrl),
            VK_1 if ctrl && !alt => self.show_as(Shape::Grid),
            VK_2 if ctrl && !alt => self.show_area("Files"),
            VK_3 if ctrl && !alt => self.show_area("Actions"),
            VK_4 if ctrl && !alt => self.show_area("Clipboard"),
            VK_DELETE if shift && self.is_clip() => {
                self.workers.clips.remove(&self.items[self.selected].target);
                self.stop_looking();
                self.ask();
            }
            VK_DOWN if self.shape == Shape::List && self.is_idle() => self.show_as(Shape::Grid),
            VK_UP => self.select(Move::Up),
            VK_DOWN => self.select(Move::Down),
            VK_PRIOR => self.select(Move::PageUp),
            VK_NEXT => self.select(Move::PageDown),
            // in the grid these go through the apps, unless they are to select text
            VK_LEFT if self.shape == Shape::Grid && !ctrl && !shift => self.select(Move::Left),
            VK_RIGHT if self.shape == Shape::Grid && !ctrl && !shift => self.select(Move::Right),
            VK_BACK | VK_DELETE => {
                self.edit.delete(if key == VK_BACK { step(To::Left, To::WordLeft) } else { step(To::Right, To::WordRight) });
                self.typed();
            }
            VK_LEFT | VK_RIGHT | VK_HOME | VK_END => {
                let to = match key {
                    VK_LEFT => step(To::Left, To::WordLeft),
                    VK_RIGHT => step(To::Right, To::WordRight),
                    VK_HOME => To::Start,
                    _ => To::End,
                };
                self.edit.go(to, shift);
                self.moved_caret();
            }
            // not with Alt: on many keyboards Ctrl+Alt types characters
            VK_A if ctrl && !alt => {
                self.edit.select_all();
                self.moved_caret();
            }
            VK_C | VK_X if ctrl && !alt => {
                let answer = self.items.get(self.selected).filter(|i| i.kind == Kind::Answer && key == VK_C && self.shown == self.asked);
                // without selected text, Ctrl+C is for the answer
                let text = if self.edit.selected().is_empty() { answer.map_or("", |i| &i.target) } else { self.edit.selected() };
                system::copy(self.window, text);
                if key == VK_X && !self.edit.selected().is_empty() {
                    self.edit.insert("");
                    self.typed();
                }
            }
            VK_V if ctrl && !alt => {
                if let Some(t) = system::paste(self.window) {
                    self.edit.insert(t.trim());
                    self.typed();
                }
            }
            _ => {}
        }
    }

    fn moved_caret(&mut self) {
        self.restart_blink();
        self.draw();
    }

    /// The text has changed.
    fn typed(&mut self) {
        if let Some(n) = &mut self.naming {
            n.failed = false;
            self.moved_caret();
            return;
        }
        self.stop_looking();
        self.browsed = false;
        self.asked += 1;
        self.enter = None;
        if self.shape == Shape::Grid || !self.is_idle() {
            self.ask();
        } else {
            self.shown = self.asked;
            self.items.clear();
            self.files = Files::Complete;
            (self.selected, self.top) = (0, 0);
        }
        self.moved_caret(); // the letter shows at once, the results follow
    }

    /// Space opens and closes the preview of a file or folder that was picked with the arrow keys, and Ctrl+Space of any. False
    /// if it is to be typed.
    fn space(&mut self, held: bool) -> bool {
        if self.preview.is_some() {
            if !held {
                self.stop_looking();
                self.draw();
            }
            return true;
        }
        let ctrl = is_down(VK_CONTROL) && !is_down(VIRTUAL_KEY(0x12));
        let good = self.naming.is_none() && self.shown == self.asked && self.items.get(self.selected).is_some_and(|i| can_look(i.kind));
        if good && (ctrl || self.browsed) {
            if !held {
                self.look();
            }
            return true;
        }
        ctrl
    }

    /// Shows the preview of the selected item.
    fn look(&mut self) {
        let Some(item) = self.items.get(self.selected).cloned() else { return };
        self.canvas.set_body(draw::Body::None);
        self.preview = Some(Shown { item, page: 0, look: None });
        self.ask_look();
        self.draw();
    }

    fn ask_look(&mut self) {
        self.looks += 1;
        let Some(p) = &self.preview else { return };
        if can_look(p.item.kind) {
            let room = (self.pixels(draw::BODY.0) as u32, self.pixels(draw::BODY.1) as u32);
            self.workers.look(Wanted { number: self.looks, path: p.item.target.clone(), clip: if p.item.kind == Kind::Clip { p.item.target.parse().ok() } else { None }, dir: p.item.kind == Kind::Folder, page: p.page, room });
        }
    }

    fn stop_looking(&mut self) {
        if self.preview.take().is_some() {
            self.looks += 1; // what is on its way comes too late
            self.canvas.set_body(draw::Body::None);
        }
    }

    /// Goes on or back in the preview, by a page of a PDF or a screen of text.
    fn turn(&mut self, on: bool) {
        if self.canvas.has_text() {
            self.canvas.scroll_body((draw::BODY.1 - 30.0) * if on { 1.0 } else { -1.0 });
            self.draw();
        } else if let Some(p) = &mut self.preview
            && let Some(l) = &p.look
        {
            let to = if on { (p.page + 1).min(l.pages.saturating_sub(1)) } else { p.page.saturating_sub(1) };
            if to != p.page {
                p.page = to; // the old page stays until the new one is there
                self.ask_look();
                self.draw();
            }
        }
    }

    /// Nothing is typed and no filter chosen.
    fn is_idle(&self) -> bool {
        self.edit.text().trim().is_empty() && self.chosen.is_empty()
    }

    /// Sends off what is typed, under the present number.
    fn ask(&self) {
        let text = self.edit.text();
        let (scope, text) = match filters::typing(text) {
            _ if self.shape == Shape::Grid => (Scope::Apps, text),
            Some(at) => (Scope::Filters, &text[at + 1..]),
            None if !self.chosen.is_empty() => (Scope::Filtered(self.chosen.clone()), text),
            None => (Scope::Everything, text),
        };
        self.workers.ask(self.asked, scope, text);
    }

    /// Tab: uses the selected filter, or searches in the selected folder.
    fn narrow(&mut self) {
        let Some(item) = self.items.get(self.selected).filter(|_| self.shown == self.asked) else { return };
        match item.kind {
            Kind::Filter => self.enter(false),
            Kind::App => {
                if let Some(code) = self.workers.plugins.for_app(&item.title) {
                    self.chosen.add(&code);
                    self.edit.clear();
                    self.typed();
                }
            }
            Kind::Folder => {
                self.chosen.add(&filters::folder_code(&item.target));
                self.edit.clear();
                self.typed();
            }
            _ => {}
        }
    }

    /// Asks for a quick key for the selected item.
    fn start_naming(&mut self) {
        let Some(item) = self.items.get(self.selected).filter(|i| self.naming.is_none() && self.shown == self.asked && quick::can_have_one(i)).cloned() else { return };
        let item_shape = self.shape;
        self.stop_looking();
        self.asked += 1; // nothing on its way may replace the item
        self.shown = self.asked;
        self.items = vec![item.clone()];
        self.files = Files::Complete;
        let code = self.codes.read().unwrap().of(&item).map_or(String::new(), |q| q.code.clone());
        self.naming = Some(Naming { item, text: self.edit.text().to_string(), shape: item_shape, failed: false });
        self.shape = Shape::List;
        (self.selected, self.top) = (0, 0);
        self.edit.clear();
        self.edit.insert(&code);
        self.edit.select_all();
        self.moved_caret();
    }

    /// Goes back to the search.
    fn stop_naming(&mut self) {
        if let Some(n) = self.naming.take() {
            self.edit.clear();
            self.edit.insert(&n.text);
            self.shape = n.shape;
            self.items.clear();
            self.typed();
        }
    }

    fn save_name(&mut self) {
        let Some(n) = &mut self.naming else { return };
        let code = quick::tidy(self.edit.text());
        if code.chars().count() > quick::LONGEST {
            return; // the note says why
        }
        n.failed = self.codes.write().unwrap().assign(&n.item, &code).is_err();
        if n.failed { self.draw() } else { self.stop_naming() }
    }

    fn naming_note(&self, n: &Naming) -> String {
        let notes = self.words.quick_notes;
        let code = quick::tidy(self.edit.text());
        let codes = self.codes.read().unwrap();
        let own = codes.of(&n.item);
        match codes.find(&code) {
            _ if n.failed => notes[4].into(),
            _ if code.chars().count() > quick::LONGEST => notes[3].into(),
            Some(other) if own != Some(other) => format!("{} {}", notes[2], other.title),
            _ => notes[usize::from(code.is_empty())].into(),
        }
    }

    /// Whether something from the clipboard history is selected.
    fn is_clip(&self) -> bool {
        self.shown == self.asked && self.items.get(self.selected).is_some_and(|i| i.kind == Kind::Clip)
    }

    fn show_area(&mut self, code: &str) {
        self.shape = Shape::List;
        self.chosen = Chosen::area(code);
        self.edit.clear();
        self.items.clear();
        self.typed();
    }

    fn show_as(&mut self, shape: Shape) {
        if self.shape != shape {
            self.shape = shape;
            self.chosen = Chosen::default();
            self.items.clear(); // a list does not make a grid
            (self.selected, self.top) = (0, 0);
            self.typed();
        }
    }

    fn select(&mut self, to: Move) {
        let before = self.selected;
        self.browsed = true;
        self.selected = self.shape.step(self.selected, to, self.items.len());
        self.top = self.shape.follow(self.top, self.selected);
        if self.preview.is_some() && self.selected != before { self.look() } else { self.draw() }
    }

    fn enter(&mut self, reveal: bool) {
        if self.naming.is_some() {
            self.save_name();
            return;
        }
        if self.shown != self.asked {
            self.enter = Some(reveal); // what is on show belongs to an earlier text
            return;
        }
        if let Some(item) = self.items.get(self.selected).cloned() {
            // first, while this window may still pass on the right to come to the front
            match item.kind {
                Kind::Filter => {
                    // the rest of the text stays
                    self.chosen.add(&item.target);
                    let rest = self.edit.text()[..filters::typing(self.edit.text()).unwrap_or(0)].trim_end().to_string();
                    self.edit.clear();
                    self.edit.insert(&rest);
                    self.typed();
                    return;
                }
                Kind::Clip => self.workers.clips.copy(&item.target),
                Kind::Keep => {
                    // the list then shows how it is set
                    let _ = self.workers.clips.set(&item.target);
                    self.edit.clear();
                    self.typed();
                    return;
                }
                Kind::Answer => system::copy(self.window, &item.target),
                Kind::Action(a) if !(reveal && a == Action::Script) => {
                    self.workers.perform(a, &item.target);
                    if a.repeats() {
                        return;
                    }
                }
                Kind::Switch if item.target == plugins::FOLDER => {
                    let Ok(folder) = self.workers.plugins.prepare_folder() else { return };
                    worker::open(&Item { target: folder, ..item }, false);
                }
                Kind::Plugin if item.target.is_empty() => return,
                Kind::Plugin => match item.target.split_once(' ') {
                    Some(("copy", text)) => system::copy(self.window, text),
                    Some((_, url)) => worker::open(&Item { target: url.into(), ..item.clone() }, false),
                    None => {}
                },
                Kind::Switch => {
                    if let Some(id) = item.target.strip_prefix("plugin ") {
                        self.workers.plugins.switch(id);
                    }
                    if let Some(s) = Service::of(&item.target) {
                        self.workers.online.switch(s);
                    }
                    self.ask();
                    return;
                }
                Kind::Online(_) if item.target.is_empty() => return, // still loading
                _ => worker::open(&item, reveal),
            }
            self.close();
        }
    }

    /// The place in a mouse message, in the units of `draw`.
    fn units(&self, l: LPARAM) -> (f32, f32) {
        let (x, y) = point(l);
        (x * 96.0 / self.dpi, y * 96.0 / self.dpi)
    }

    fn item_at(&self, l: LPARAM) -> Option<usize> {
        if self.preview.is_some() {
            return None;
        }
        let (x, y) = self.units(l);
        self.shape.hit(x, y).map(|i| self.top + i).filter(|i| *i < self.items.len())
    }

    fn mouse_move(&mut self, l: LPARAM, pressed: bool) {
        let mut at = POINT::default();
        let _ = unsafe { GetCursorPos(&mut at) };
        if at == self.mouse {
            return; // the window moved, not the mouse
        }
        self.mouse = at;
        if pressed && unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetCapture() } == self.window {
            let to = self.canvas.hit(self.edit.text(), self.edit.caret(), self.units(l).0);
            self.edit.place(to, true);
            self.moved_caret();
        } else if let Some(i) = self.item_at(l)
            && i != self.selected
        {
            self.selected = i;
            self.draw();
        }
    }

    fn place_ime(&self) {
        unsafe {
            let c = ImmGetContext(self.window);
            let at = POINT { x: self.pixels(self.canvas.caret(self.edit.text(), self.edit.caret())), y: self.pixels(18.0) };
            let _ = ImmSetCompositionWindow(c, &COMPOSITIONFORM { dwStyle: CFS_POINT, ptCurrentPos: at, ..Default::default() });
            let _ = ImmReleaseContext(self.window, c);
        }
    }

    fn news(&mut self) {
        let news = INBOX.with_borrow(|i| i.as_ref().map(|i| std::mem::take(&mut *i.lock().unwrap()))).unwrap_or_default();
        let mut changed = false;
        for n in news {
            match n {
                News::Results(r) if r.query == self.asked && self.visible => {
                    if self.shown == r.query && self.shape == Shape::List {
                        // the same again, after an action or with more found
                        let same = self.items.get(self.selected).filter(|_| self.selected > 0).and_then(|s| r.items.iter().position(|i| i.target == s.target && i.title == s.title));
                        self.selected = same.unwrap_or(self.selected).min(r.items.len().saturating_sub(1));
                        self.top = self.shape.follow(self.top, self.selected);
                    } else {
                        (self.selected, self.top) = (0, 0);
                    }
                    self.shown = r.query;
                    self.items = r.items;
                    if let Some((_, found)) = self.online.take_if(|o| o.0 == r.query) {
                        self.add_online(&found);
                        self.online = Some((r.query, found));
                    }
                    self.files = r.files;
                    changed = true;
                    if let Some(p) = &self.preview {
                        // the same item may be in another place now
                        match self.items.iter().position(|i| i.kind == p.item.kind && i.target == p.item.target) {
                            Some(i) => {
                                self.selected = i;
                                self.top = self.shape.follow(self.top, i);
                            }
                            None => self.stop_looking(),
                        }
                    }
                    if let Some(reveal) = self.enter.take() {
                        self.enter(reveal);
                    }
                }
                News::Results(_) => {}
                News::Online(number, found) => {
                    if number == self.asked && self.visible {
                        if number == self.shown {
                            self.add_online(&found);
                            changed = true;
                        }
                        self.online = Some((number, found));
                    }
                }
                News::Look(number, mut look) => {
                    if number == self.looks
                        && let Some(p) = &mut self.preview
                    {
                        self.canvas.set_body(match std::mem::replace(&mut look.body, preview::Body::Unknown) {
                            preview::Body::Text(t) => draw::Body::Text(t, true),
                            preview::Body::Names(t) => draw::Body::Text(t, false),
                            preview::Body::Picture(x) => draw::Body::Picture(x),
                            other => {
                                look.body = other;
                                draw::Body::None
                            }
                        });
                        p.look = Some(look);
                        changed = true;
                    }
                }
                News::Icon(key, pixels) => {
                    self.icons_asked.remove(&key);
                    changed |= self.items.iter().skip(self.top).take(self.shape.shown()).any(|i| i.icon == key.0);
                    self.canvas.add_icon(key, pixels);
                }
                News::Done => {
                    // the state on show has changed
                    if self.visible && self.naming.is_none() && self.shape == Shape::List && self.shown == self.asked && !self.is_idle() {
                        self.ask();
                    }
                }
                News::AppsListed => {
                    // typed while the list was still on its way
                    if self.visible && self.naming.is_none() && self.items.iter().all(|i| i.kind != Kind::App) && (self.shape == Shape::Grid || !self.is_idle()) {
                        self.ask();
                    }
                    if let Some(b) = &mut self.bench {
                        b.ready = true;
                    }
                }
            }
        }
        if changed {
            self.draw();
            if let Some(b) = &mut self.bench {
                b.drawn(self.asked);
            }
        }
    }

    /// The selection stays with its item.
    fn add_online(&mut self, found: &[Item]) {
        let selected = self.items.get(self.selected).map(|i| (i.kind, i.target.clone(), i.title.clone()));
        worker::add_online(&mut self.items, found);
        if self.selected > 0
            && let Some((kind, target, title)) = selected
            && let Some(at) = self.items.iter().position(|i| i.kind == kind && i.target == target && i.title == title)
        {
            self.selected = at;
            self.top = self.shape.follow(self.top, at);
        }
    }

    fn draw(&mut self) {
        if !self.visible {
            return;
        }
        let shape = self.shape;
        let preview = self.preview.as_ref().map(|p| self.preview_texts(p));
        let searching = !self.is_idle();
        self.canvas.set_tags(&if self.naming.is_some() { vec![] } else { self.chosen.labels(system::german()) });
        let naming = self.naming.as_ref().map(|n| self.naming_note(n));
        let note = match self.files {
            _ if naming.is_some() => naming.as_deref(),
            Files::Complete if shape == Shape::Grid && self.shown != self.asked => None,
            _ if !searching && shape == Shape::List => None,
            Files::Off => Some(self.words.off),
            Files::Old => Some(self.words.old),
            Files::Loading => Some(self.words.loading),
            Files::Complete if self.items.is_empty() && self.shown == self.asked => Some(self.words.none),
            Files::Complete => None,
        };
        let all = self.items.len();
        let shown = &self.items[self.top.min(all)..(self.top + shape.shown()).min(all)];
        let size = (self.pixels(WIDTH) as u32, self.pixels(if preview.is_some() { INPUT + draw::PREVIEW } else { draw::height(shape, shown.len(), note.is_some()) }) as u32);
        let top = self.place.1.min(self.floor - size.1 as i32).max(0.min(self.place.1));
        unsafe {
            let _ = SetWindowPos(self.window, Some(HWND_TOPMOST), self.place.0, top, size.0 as i32, size.1 as i32, SWP_NOACTIVATE | SWP_NOCOPYBITS);
        }
        let icon_size = self.pixels(if shape == Shape::Grid { TILE_ICON } else { ICON });
        let codes = self.codes.read().unwrap();
        let scene = Scene {
            preview: self.preview.as_ref().zip(preview.as_ref()).map(|(p, (facts, message, keys))| draw::Preview {
                title: &p.item.title,
                facts,
                message,
                icon: (p.item.icon.clone(), icon_size),
                plain: !message.is_empty(),
                keys,
            }),
            text: self.edit.text(),
            hint: if naming.is_some() {
                self.words.hint_quick
            } else if self.chosen.elsewhere() == Some(filters::What::Clips) {
                self.words.hint_clips
            } else if !self.chosen.is_empty() {
                ""
            } else if shape == Shape::Grid { self.words.hint_grid } else { self.words.hint },
            caret: (self.caret_on && self.preview.is_none()).then(|| self.edit.caret()),
            selection: self.edit.selection(),
            shape,
            rows: shown
                .iter()
                .enumerate()
                .map(|(n, i)| {
                    let label = match i.kind {
                        Kind::Answer | Kind::Clip => self.words.copy,
                        Kind::Keep => self.words.kinds[6],
                        Kind::Online(s) => s.provider(),
                        Kind::Plugin => "Plugin",
                        Kind::Switch if i.target.starts_with("plugin") || i.target.is_empty() => "Plugin",
                        Kind::Switch => "Online",
                        Kind::App => self.words.kinds[0],
                        Kind::Setting => self.words.kinds[1],
                        Kind::Folder => self.words.kinds[2],
                        Kind::File => self.words.kinds[3],
                        Kind::Inside => self.words.kinds[7],
                        Kind::Action(_) => self.words.kinds[4],
                        Kind::Filter => self.words.kinds[5],
                    };
                    let code = codes.of(i);
                    let label = code.map_or(Cow::Borrowed(label), |q| Cow::Owned(format!("{}: {}", self.words.quick, q.code)));
                    // where Space is not typed, say so
                    let wide = code.is_none() && self.browsed && n + self.top == self.selected && can_look(i.kind);
                    let tab = code.is_none() && i.kind == Kind::App && n + self.top == self.selected && self.workers.plugins.for_app(&i.title).is_some();
                    let label = if wide { Cow::Borrowed(self.words.look) } else if tab { Cow::Borrowed(self.words.tab) } else { label };
                    Row { wide: wide || tab, title: &i.title, place: &i.place, label, quick: code.is_some(), big: i.kind == Kind::Answer, icon: (i.icon.clone(), icon_size) }
                })
                .collect(),
            selected: self.selected - self.top.min(self.selected),
            note,
            scroll: shape.scroll_bar(self.top, all),
        };
        drop(codes);
        // a failure is made up for by the next picture
        let _ = self.canvas.draw(self.window, size, self.dpi, self.theme, &scene);
        // those on show, and in the grid the next page too, for smooth scrolling
        let ahead = if shape == Shape::Grid { 2 * shape.shown() } else { shape.shown() };
        for i in self.items.iter().skip(self.top).take(ahead) {
            let key = (i.icon.clone(), icon_size);
            if !matches!(key.0, IconKey::Sign(_)) && !self.canvas.has_icon(&key) && self.icons_asked.insert(key.clone()) {
                self.workers.load_icon(key.0, key.1);
            }
        }
    }

    /// Facts, message and keys.
    fn preview_texts(&self, p: &Shown) -> (String, &'static str, String) {
        let w = self.words;
        let mut facts = vec![];
        let (mut message, mut keys) = ("", if p.item.kind == Kind::Clip { w.look_clip } else { w.look_keys }.to_string());
        if let Some(l) = &p.look {
            if let Some((n, more)) = l.count {
                facts.push(format!("{n}{} {}", if more { "+" } else { "" }, w.look_facts[usize::from(n != 1)]));
            }
            facts.extend(l.facts.iter().cloned());
            if l.pages > 1 {
                facts.push(format!("{} {} / {}", w.look_pages[1], p.page + 1, l.pages));
                keys += w.look_pages[0];
            }
            if l.cut {
                facts.push(w.look_facts[2].into());
            }
            message = match l.body {
                preview::Body::Nothing(Why::Empty) => w.look_notes[0],
                preview::Body::Nothing(Why::Unreadable) => w.look_notes[1],
                preview::Body::Nothing(Why::Online) => w.look_notes[2],
                preview::Body::Unknown if !self.canvas.has_body() => w.look_notes[3],
                _ => "",
            };
        } else if !can_look(p.item.kind) {
            message = " "; // apps and the like: just the icon
        }
        (facts.join("  ·  "), message, keys)
    }

    /// Types the next letter of the timing run.
    fn bench_key(&mut self) {
        let Some(b) = &mut self.bench else { return };
        match b.next(self.asked) {
            bench::Step::Wait => {}
            bench::Step::Clear => self.edit.clear(),
            bench::Step::Type(c) => {
                let mut units = [0; 2];
                for u in c.encode_utf16(&mut units) {
                    self.character(*u);
                }
            }
            bench::Step::Done => {
                let _ = unsafe { PostMessageW(Some(self.window), WM_CLOSE, WPARAM(CLOSE_FOR_GOOD), LPARAM(0)) };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        path::Path,
        thread,
        time::{Duration, SystemTime},
    };
    use windows::Win32::Graphics::Gdi::{BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, HDC, ReleaseDC, SelectObject};

    #[link(name = "user32")]
    unsafe extern "system" {
        fn PrintWindow(window: HWND, to: HDC, flags: u32) -> BOOL;
    }
    use windows::core::BOOL;

    /// The app in a window outside the screen that never gets the keyboard, so it disturbs nobody.
    /// The clipboard is not followed, and nothing gets on it.
    fn hidden_app(clips: Clips, inside: Inside, online: Online, plugins: Plugins) -> App {
        unsafe {
            let class = WNDCLASSW { lpfnWndProc: Some(procedure), lpszClassName: w!("PounceTest"), ..Default::default() };
            RegisterClassW(&class);
            let window = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("PounceTest"), w!(""), WS_POPUP, -4000, 0, 10, 10, None, None, None, None).unwrap();
            let inbox = Inbox::default();
            let to = inbox.clone();
            INBOX.set(Some(inbox));
            let codes = Arc::new(RwLock::new(Codes::default()));
            let workers = Workers::start(true, codes.clone(), clips, inside, online, plugins, move |news| to.lock().unwrap().push(news));
            let mut app = App::new(window, true, codes, workers, "", None).unwrap();
            app.theme.clear = false;
            app.place = (-4000, 0);
            app.visible = true;
            let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
            app
        }
    }

    fn wait(app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
        let start = Instant::now();
        while !done(app) {
            assert!(start.elapsed() < Duration::from_secs(10), "{what} did not happen");
            thread::sleep(Duration::from_millis(5));
            app.news();
        }
    }

    fn type_in(app: &mut App, s: &str) {
        for u in s.encode_utf16() {
            app.handle(WM_CHAR, WPARAM(u.into()), LPARAM(0));
        }
        wait(app, "a result", |a| a.shown == a.asked);
    }

    /// Saves what the window shows.
    fn shot(app: &mut App, to: &Path) {
        app.draw(); // the first picture of a new size may come late
        for _ in 0..20 {
            thread::sleep(Duration::from_millis(10));
            app.news(); // icons
        }
        app.draw();
        thread::sleep(Duration::from_millis(60));
        unsafe {
            let mut r = RECT::default();
            GetWindowRect(app.window, &mut r).unwrap();
            let (width, height) = (r.right - r.left, r.bottom - r.top);
            let screen = GetDC(None);
            let (dc, bitmap) = (CreateCompatibleDC(Some(screen)), CreateCompatibleBitmap(screen, width, height));
            let old = SelectObject(dc, bitmap.into());
            SelectObject(dc, old);
            let mut info = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: 40, biWidth: width, biHeight: height, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
            let mut data = vec![0u8; (width * height * 4) as usize];
            // Windows does not always show at once what is outside the screen
            for i in 0..40 {
                app.draw();
                let mut m = MSG::default();
                while PeekMessageW(&mut m, Some(app.window), 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&m);
                }
                thread::sleep(Duration::from_millis(30));
                SelectObject(dc, bitmap.into());
                let _ = PrintWindow(app.window, dc, if i % 2 == 0 { 2 } else { 0 });
                SelectObject(dc, old);
                GetDIBits(dc, bitmap, 0, height as u32, Some(data.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
                if data[..4 * width as usize].iter().any(|c| *c != 0) {
                    break;
                }
            }
            let _ = (DeleteDC(dc), DeleteObject(bitmap.into()), ReleaseDC(None, screen));
            let mut b = b"BM".to_vec();
            for n in [54 + data.len() as i32, 0, 54, 40, width, height, 1 | 32 << 16, 0, data.len() as i32, 0, 0, 0, 0] {
                b.extend(n.to_le_bytes());
            }
            b.extend(data);
            fs::write(to, b).unwrap();
        }
    }

    /// POUNCE_SHOTS: a folder for pictures of the window.
    #[test]
    #[ignore = "needs the running service"]
    fn space_previews_what_the_arrows_pick() {
        let shots = env::var("POUNCE_SHOTS").ok();
        let mut n = 0;
        let mut snap = |app: &mut App| {
            if let Some(s) = &shots {
                shot(app, &Path::new(s).join(format!("look{n}.bmp")));
                n += 1;
            }
        };
        let id_name = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_millis();
        let id = id_name;
        let dir = env::temp_dir().join(format!("test-pounce-{id}"));
        fs::create_dir_all(dir.join(format!("zq{id} 1").as_str()).join("inside")).unwrap();
        let lines: String = (1..200).map(|i| format!("Zeile {i}:\tGrüße aus Pounce {{ let x = {i}; }}\r\n")).collect();
        let picture = [b"BM".to_vec(), [54 + 1600 * 900 * 4, 0, 54, 40, 1600, 900, 1 | 32 << 16, 0, 0, 0, 0, 0, 0i32].iter().flat_map(|n| n.to_le_bytes()).collect(), [200, 140, 40, 0].repeat(1600 * 900)].concat();
        for (name, data) in [("2.txt", lines.into_bytes()), ("3.pdf", preview::tests::a_pdf()), ("4.bmp", picture), ("5.dat", vec![0, 1, 2])] {
            fs::write(dir.join(format!("zq{id} {name}")), data).unwrap();
        }
        let mut app = hidden_app(Clips::from(dir.join("clips")), Inside::from(dir.join("index"), dir.join("off")), Online::from(dir.join("online.txt"), dir.join("rates.json"), true, |_, _, _| Ok(vec![]), |_, _| {}), Plugins::from(dir.join("plugins"), dir.join("plugins.txt"), "none".into(), true, |_, _| {}));
        let start = Instant::now();
        while app.items.len() != 5 {
            assert!(start.elapsed() < Duration::from_secs(10), "found {}", app.items.len());
            app.edit.clear();
            type_in(&mut app, &format!("zq{id}"));
        }
        // typed as usual before an arrow key was used
        app.handle(WM_CHAR, WPARAM(32), LPARAM(0));
        assert!(app.preview.is_none() && app.edit.text().ends_with(' '));
        wait(&mut app, "a result", |a| a.shown == a.asked);
        app.key(VK_DOWN);
        app.key(VK_UP);
        snap(&mut app);
        assert!(app.browsed);
        let space = |app: &mut App| {
            app.handle(WM_CHAR, WPARAM(32), LPARAM(0));
        };
        space(&mut app);
        let mut seen = vec![];
        for i in 0..5 {
            let there = |a: &App| a.preview.as_ref().is_some_and(|p| p.look.is_some());
            wait(&mut app, "a preview", there);
            snap(&mut app);
            let p = app.preview.as_ref().unwrap();
            assert_eq!(p.item.target, app.items[i].target);
            let name = p.item.title.rsplit(' ').next().unwrap().to_string();
            if name == "3.pdf" {
                assert_eq!(p.look.as_ref().unwrap().pages, 2);
                app.key(VK_NEXT);
                let number = app.looks;
                thread::sleep(Duration::from_millis(300));
                app.news();
                assert_eq!((app.preview.as_ref().unwrap().page, app.looks), (1, number));
                snap(&mut app);
            } else if name == "2.txt" {
                app.key(VK_NEXT);
                snap(&mut app);
            }
            assert_eq!(app.canvas.has_body(), name != "5.dat", "{name}");
            seen.push(name);
            app.key(VK_DOWN);
        }
        seen.sort();
        assert_eq!(seen, ["1", "2.txt", "3.pdf", "4.bmp", "5.dat"]);
        space(&mut app);
        assert!(app.preview.is_none() && !app.canvas.has_body() && app.visible);
        space(&mut app);
        app.key(VK_ESCAPE);
        assert!(app.preview.is_none() && !app.edit.text().is_empty(), "Esc only closes the preview");
        space(&mut app);
        type_in(&mut app, "x");
        assert!(app.preview.is_none() && app.edit.text().ends_with('x'), "typing goes back to the search");
        // the clipboard history, in a folder of its own
        app.show_area("Clipboard");
        wait(&mut app, "how long to keep", |a| a.shown == a.asked);
        assert!(app.items.len() == 3 && app.items.iter().all(|i| i.kind == Kind::Keep));
        snap(&mut app);
        app.key(VK_DOWN);
        app.enter(false);
        wait(&mut app, "the setting", |a| a.shown == a.asked);
        assert_eq!(app.items.len(), 4);
        app.workers.clips.fill("Zeile eins mit Grüßen\nund noch eine", &picture::tests::a_dib());
        type_in(&mut app, "e");
        app.edit.clear();
        app.typed();
        wait(&mut app, "the entries", |a| a.shown == a.asked && a.items.len() == 7);
        for i in 0..3 {
            app.key(VK_DOWN);
            app.key(VK_UP);
            if i == 0 {
                snap(&mut app);
                space(&mut app);
            } else {
                app.key(VK_DOWN);
            }
            wait(&mut app, "a preview", |a| a.preview.as_ref().is_some_and(|p| p.look.is_some()));
            assert!(app.canvas.has_body(), "entry {i}");
            snap(&mut app);
        }
        app.key(VK_ESCAPE);
        type_in(&mut app, "grüßen");
        assert_eq!(app.items.len(), 1);
        let id = app.items[0].target.clone();
        app.workers.clips.remove(&id);
        app.ask();
        wait(&mut app, "removal", |a| a.items.is_empty());
        app.key(VK_ESCAPE);
        app.key(VK_ESCAPE);
        assert!(app.chosen.is_empty() && app.visible);
        type_in(&mut app, "zwischenab");
        assert!(app.items.iter().take(2).any(|i| i.target == "what Clipboard"));
        snap(&mut app);
        // a file found by what is in it
        let there = fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).find(|p| p.ends_with(format!("zq{id_name} 2.txt"))).unwrap();
        let store = pounce_content::store::Store::create(&dir.join("index")).unwrap();
        store.put(there.to_str().unwrap(), pounce_content::store::State { size: 1, time: 1 }, "Kwetschgenmus").unwrap();
        drop(store);
        app.edit.clear();
        type_in(&mut app, "kwetschgenm");
        wait(&mut app, "a find inside", |a| a.items.iter().any(|i| i.kind == Kind::Inside));
        let at = app.items.iter().position(|i| i.kind == Kind::Inside).unwrap();
        assert_eq!(app.items[at].target, there.to_str().unwrap());
        snap(&mut app);
        app.workers.inside.switch(false);
        for _ in 0..50 {
            if fs::remove_dir_all(&dir).is_ok() {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        assert!(!dir.exists());
        let window = app.window;
        drop(app); // what draws goes before the window
        let _ = unsafe { DestroyWindow(window) };
        println!("all as expected");
        end(); // as the app does; so this has to stay the only test that is run on request
    }
}
