//! Everything that must not keep the window waiting: searching, listing apps and loading icons, each on a thread of its own.

use crate::{
    actions::{self, Action, Now},
    calc,
    clip::Clips,
    filters::{self, Chosen, What},
    inside::Inside,
    money,
    online::{Online, Service},
    plugins::Plugins,
    preview::{self, Look, Wanted},
    quick::{self, Codes, Quick},
    rank::{Fit, best, fit, sort_files},
    running::{self, Running},
    scripts::{self, Script},
    settings::{PAGES, Page},
    shell::{self, App, Com, IconKey, Pixels},
    system,
};
use pounce_index::{
    filter::{Filter, Which},
    pipe::{Client, Reply},
};
use std::{
    env, io,
    sync::{
        Arc, Mutex, RwLock,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

/// The Settings app, whose icon stands for its pages.
const SETTINGS_APP: &str = "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel";
const MOST_APPS: usize = 6;
const MOST_PAGES: usize = 3;
const MOST_FILES: usize = 40;
const MOST_FOLDERS: usize = 6;
/// Files found by name that come before those found by their contents, and how many of these there are without a filter.
const NAMES_FIRST: usize = 5;
const MOST_INSIDE: usize = 5;
const MOST_INSIDE_FILTERED: usize = 100;
/// How long results may wait for what is inside of files, counted from the question. Later finds are added when they come.
const PATIENCE: Duration = Duration::from_millis(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// of a calculation
    Answer,
    Action(Action),
    App,
    Setting,
    Folder,
    File,
    /// a file with the words in it
    Inside,
    /// to narrow the search
    Filter,
    /// something copied before
    Clip,
    /// how long to keep those
    Keep,
    /// from the internet; without a target there is nothing to open
    Online(Service),
    /// from a plugin: "open " and an address, "copy " and a text, or nothing
    Plugin,
    /// turns such a service or a plugin on or off
    Switch,
}

/// Where to search.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    Everything,
    /// what these filters leave; without a query, the newest
    Filtered(Chosen),
    /// the filters themselves
    Filters,
    /// all apps when the query is empty
    Apps,
}

#[derive(Clone)]
pub struct Item {
    pub title: String,
    /// the folder of a file, the state an action would change, or the question of an answer
    pub place: String,
    pub kind: Kind,
    pub icon: IconKey,
    /// for `shell::open`; the plain text of an answer
    pub target: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Files {
    Complete,
    /// some drives are still being indexed
    Loading,
    /// the index service does not answer
    Off,
    /// it answers, but knows nothing of filters
    Old,
}

pub struct Results {
    /// the number of the query these belong to
    pub query: u64,
    pub items: Vec<Item>,
    pub files: Files,
}

pub enum News {
    Results(Results),
    /// more for the query with this number
    Online(u64, Vec<Item>),
    /// for a size in pixels
    Icon((IconKey, i32), Option<Pixels>),
    AppsListed,
    /// for the preview with this number
    Look(u64, Look),
    /// an action that leaves the window open is done
    Done,
}

pub struct Workers {
    queries: Sender<(u64, Scope, String)>,
    icons: Sender<(IconKey, i32)>,
    refresh: Sender<()>,
    actions: Sender<(Action, String)>,
    looks: Sender<Wanted>,
    pub clips: Clips,
    pub inside: Inside,
    pub online: Online,
    pub plugins: Plugins,
}

impl Workers {
    /// `tell` is called on the worker threads.
    pub fn start(german: bool, codes: Arc<RwLock<Codes>>, clips: Clips, inside: Inside, online: Online, plugins: Plugins, tell: impl Fn(News) + Send + Sync + 'static) -> Self {
        let tell = Arc::new(tell);
        let apps: Arc<RwLock<Vec<App>>> = Arc::default();
        let (queries, asked) = channel();
        let (icons, icons_wanted) = channel::<(IconKey, i32)>();
        let (refresh, refresh_wanted) = channel();
        let (actions, actions_wanted) = channel::<(Action, String)>();
        let (tell1, tell2, tell3, apps1) = (tell.clone(), tell.clone(), tell.clone(), apps.clone());
        let (looks, looks_wanted) = channel::<Wanted>();
        let tell4 = tell.clone();
        let (clips1, clips2, clips3) = (clips.clone(), clips.clone(), clips.clone());
        thread::spawn(move || {
            let com = Com::new();
            while let Ok(mut latest) = looks_wanted.recv() {
                while let Ok(newer) = looks_wanted.try_recv() {
                    latest = newer;
                }
                let look = latest.clip.map_or_else(|| preview::look(&com, &latest), |id| clips1.look(&com, id, latest.room));
                tell4(News::Look(latest.number, look));
            }
        });
        thread::spawn(move || {
            let com = Com::new();
            while let Ok((action, target)) = actions_wanted.recv() {
                let result = actions::perform(&com, action, &target, german);
                tell3(News::Done);
                if let Err(e) = result {
                    actions::complain(&e, german);
                }
            }
        });
        let (inside1, online1, plugins1, plugins2) = (inside.clone(), online.clone(), plugins.clone(), plugins.clone());
        thread::spawn(move || search(&asked, &Known { apps: &apps1, codes: &codes, clips: &clips2, inside: &inside1, online: &online1, plugins: &plugins1 }, german, &*tell1));
        thread::spawn(move || {
            let com = Com::new();
            while let Ok((key, size)) = icons_wanted.recv() {
                let icon = if let IconKey::Clip(id) = key { clips3.thumbnail(&com, id, size) } else { shell::icon(&com, &key, size) };
                tell2(News::Icon((key, size), icon));
            }
        });
        thread::spawn(move || {
            let com = Com::new();
            while refresh_wanted.recv().is_ok() {
                while refresh_wanted.try_recv().is_ok() {}
                scripts::look();
                plugins2.look();
                actions::look_at_wifi();
                if let Ok(list) = shell::apps(&com) {
                    *apps.write().unwrap() = list;
                }
                tell(News::AppsListed);
            }
        });
        let w = Self { queries, icons, refresh, actions, looks, clips, inside, online, plugins };
        w.refresh_apps();
        w
    }

    pub fn ask(&self, number: u64, scope: Scope, query: &str) {
        let _ = self.queries.send((number, scope, query.to_string()));
    }

    pub fn perform(&self, action: Action, target: &str) {
        let _ = self.actions.send((action, target.to_string()));
    }

    pub fn load_icon(&self, key: IconKey, size: i32) {
        let _ = self.icons.send((key, size));
    }

    pub fn look(&self, wanted: Wanted) {
        let _ = self.looks.send(wanted);
    }

    pub fn refresh_apps(&self) {
        let _ = self.refresh.send(());
    }
}

struct Pc<'a> {
    apps: &'a [App],
    names: &'a mut running::Names,
}

impl Now for Pc<'_> {
    fn volume(&mut self) -> Option<(u8, bool)> {
        actions::volume()
    }
    fn dark(&mut self) -> bool {
        system::dark()
    }
    fn wifi(&mut self) -> Option<bool> {
        actions::wifi()
    }
    fn scripts(&mut self) -> Vec<Script> {
        scripts::all()
    }
    fn running(&mut self) -> Vec<Running> {
        running::list(self.apps, self.names)
    }
}

struct Known<'a> {
    apps: &'a RwLock<Vec<App>>,
    codes: &'a RwLock<Codes>,
    clips: &'a Clips,
    inside: &'a Inside,
    online: &'a Online,
    plugins: &'a Plugins,
}

/// Sends the results, with files that contain the words among them. If those take long, they are added later, unless there is
/// a newer question by then, which is returned.
fn send(results: Results, inside: &Receiver<Vec<String>>, since: Instant, asked: &Receiver<(u64, Scope, String)>, tell: &dyn Fn(News)) -> Option<(u64, Scope, String)> {
    let Results { query, mut items, files } = results;
    match inside.recv_timeout(PATIENCE.saturating_sub(since.elapsed())) {
        Ok(found) => add_inside(&mut items, found),
        Err(RecvTimeoutError::Disconnected) => {}
        Err(RecvTimeoutError::Timeout) => {
            tell(News::Results(Results { query, items: items.clone(), files }));
            loop {
                if let Ok(newer) = asked.try_recv() {
                    return Some(newer);
                }
                match inside.recv_timeout(Duration::from_millis(3)) {
                    Ok(found) if !found.is_empty() => {
                        add_inside(&mut items, found);
                        break;
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    _ => return None,
                }
            }
        }
    }
    tell(News::Results(Results { query, items, files }));
    None
}

/// After the best files found by name.
fn add_inside(items: &mut Vec<Item>, mut found: Vec<String>) {
    let is_file = |i: &Item| matches!(i.kind, Kind::File | Kind::Folder);
    let at = match items.iter().position(is_file) {
        Some(first) => first + items[first..].iter().take(NAMES_FIRST).take_while(|i| is_file(i)).count(),
        None => items.len(),
    };
    found.retain(|p| !items[..at].iter().any(|i| i.target == *p));
    let mut rest = items.split_off(at);
    rest.retain(|i| !found.contains(&i.target));
    items.extend(found.into_iter().map(|p| Item { kind: Kind::Inside, ..file_item((false, p)) }));
    items.append(&mut rest);
}

fn search(asked: &Receiver<(u64, Scope, String)>, known: &Known, german: bool, tell: &dyn Fn(News)) {
    let Known { apps, codes, clips, inside, online, plugins } = *known;
    let own_currency = system::currency();
    let home = env::var("USERPROFILE").unwrap_or_default();
    let mut client = None;
    let _com = Com::new();
    let mut names = running::Names::new();
    // the first time takes longer, so not during a search
    let _ = actions::volume();
    running::list(&[], &mut names);
    let mut next = None;
    while let Some(mut latest) = next.take().or_else(|| asked.recv().ok()) {
        let start = Instant::now();
        // whoever types faster than the search only wants the last
        while let Ok(newer) = asked.try_recv() {
            latest = newer;
        }
        let (number, scope, query) = latest;
        if scope == Scope::Apps {
            let items = only_apps(&query, &apps.read().unwrap());
            tell(News::Results(Results { query: number, items, files: Files::Complete }));
            continue;
        }
        if scope == Scope::Filters {
            let name = tidy(&query);
            let mut items = filters::offer(&name, german);
            if name.chars().count() > 1 {
                let folders = Filter { which: Which::Folders, ..Filter::default() };
                let (_, mut found) = ask_service(&mut client, |c| c.ask_for(&name, &folders, 200));
                sort_folders(&mut found, &name, &home);
                items.extend(found.iter().take(MOST_FOLDERS).map(|(_, path)| filters::folder_item(path, german)));
            }
            tell(News::Results(Results { query: number, items, files: Files::Complete }));
            continue;
        }
        if let Scope::Filtered(chosen) = scope {
            let apps = apps.read().unwrap();
            let words = tidy(&query);
            let (files, items) = match chosen.elsewhere() {
                Some(What::Apps) => (Files::Complete, only_apps(&query, &apps)),
                Some(What::Settings) => (Files::Complete, only_pages(&words, german)),
                Some(What::Plugin) => (Files::Complete, chosen.plugin().and_then(|id| plugins.ask(id, number, &query)).into_iter().collect()),
                Some(What::Clips) => (Files::Complete, clips.items(&words, german)),
                Some(_) => {
                    let mut pc = Pc { apps: &apps, names: &mut names };
                    let found = if words.is_empty() { actions::every(german, &mut pc) } else { actions::find(&words, german, &mut pc).into_iter().map(|(_, i)| i).collect() };
                    (Files::Complete, found)
                }
                None => {
                    let within = inside.ask(&words, chosen.filter(), MOST_INSIDE_FILTERED);
                    let (files, mut found) = ask_service(&mut client, |c| c.ask_for(&query, &chosen.filter(), 200));
                    // without words they come newest first
                    if !words.is_empty() {
                        sort_files(&mut found, &home);
                    }
                    let items = found.into_iter().map(file_item).collect();
                    next = send(Results { query: number, items, files }, &within, start, asked, tell);
                    continue;
                }
            };
            tell(News::Results(Results { query: number, items, files }));
            continue;
        }
        let within = inside.ask(&query, Filter::default(), MOST_INSIDE);
        let (files, found) = ask_service(&mut client, |c| c.ask(&query, 200));
        let apps = apps.read().unwrap();
        let mut pc = Pc { apps: &apps, names: &mut names };
        let actions = actions::find(&tidy(&query), german, &mut pc);
        let code = codes.read().unwrap().find(&quick::tidy(&query)).cloned();
        let quick = code.and_then(|q| item_of(q, german, &mut pc));
        let mut items = gather(&query, &apps, german, actions, found, &home);
        if let Some(a) = calc::answer(&query, system::decimal_comma()) {
            const CALCULATOR: char = '\u{E8EF}';
            items.insert(0, Item { title: format!("= {}", a.text), place: a.question, kind: Kind::Answer, icon: IconKey::Sign(CALCULATOR), target: a.plain });
        }
        else if let Some(a) = online.rates().and_then(|r| money::answer(&query, &r, &own_currency, system::decimal_comma(), german)) {
            const MONEY: char = '\u{E8EF}';
            items.insert(0, Item { title: format!("= {}", a.text), place: a.question, kind: Kind::Answer, icon: IconKey::Sign(MONEY), target: a.plain });
        }
        if number != 0
            && let Some(i) = plugins.ask_by_keyword(number, &query).or_else(|| online.ask(number, &query, german))
        {
            items.insert(0, i);
        }
        let words = tidy(&query);
        items.splice(0..0, online.switches(&words, german).into_iter().chain(plugins.switches(&words)));
        items.splice(items.len().min(1)..items.len().min(1), plugins.offer(&words));
        if let Some(c) = filters::clips_item(&tidy(&query), german) {
            items.insert(items.len().min(1), c);
        }
        if let Some(q) = quick {
            put_first(&mut items, q);
        }
        next = send(Results { query: number, items, files }, &within, start, asked, tell);
    }
}

/// Puts what came from the internet in place of the item that announced it, or below the best others.
pub fn add_online(items: &mut Vec<Item>, online: &[Item]) {
    const ABOVE: usize = 6;
    match items.first() {
        Some(i) if matches!(i.kind, Kind::Online(_) | Kind::Plugin) && i.target.is_empty() => drop(items.splice(0..1, online.iter().cloned())),
        _ => {
            let at = items.len().min(ABOVE);
            items.splice(at..at, online.iter().cloned());
        }
    }
}

/// None if there is nothing to do for it at the moment.
fn item_of(q: Quick, german: bool, now: &mut dyn Now) -> Option<Item> {
    let (kind, icon) = match q.kind.as_str() {
        "app" => (Kind::App, IconKey::Item(q.target.clone())),
        "setting" => (Kind::Setting, settings_icon()),
        "folder" => (Kind::Folder, IconKey::Folder),
        "file" => (Kind::File, IconKey::of_file(&q.target, false)),
        "action" => return actions::restore(&q.target, german, now),
        _ => return None,
    };
    Some(Item { title: q.title, place: q.place, kind, icon, target: q.target })
}

fn put_first(items: &mut Vec<Item>, first: Item) {
    items.retain(|i| i.kind != first.kind || i.target != first.target);
    items.insert(0, first);
}

fn settings_icon() -> IconKey {
    IconKey::Item(format!(r"shell:AppsFolder\{SETTINGS_APP}"))
}

/// Asks over the connection in `client`, or a new one when that is broken because the service was restarted.
fn ask_service(client: &mut Option<Client>, ask: impl Fn(&mut Client) -> io::Result<Reply>) -> (Files, Vec<(bool, String)>) {
    for fresh in [false, true] {
        if fresh {
            *client = Client::connect().ok();
        }
        match client.as_mut().map(&ask) {
            Some(Ok(r)) => return (if r.loading > 0 { Files::Loading } else { Files::Complete }, r.items),
            Some(Err(e)) if e.kind() == io::ErrorKind::Unsupported => return (Files::Old, vec![]),
            _ => {}
        }
    }
    *client = None;
    (Files::Off, vec![])
}

/// Folders to search in, most likely first: own ones, then by how well the name fits, then those higher up.
fn sort_folders(found: &mut [(bool, String)], name: &str, home: &str) {
    found.sort_by_cached_key(|(_, p)| (fit(p.rsplit('\\').next().unwrap_or(p), name).unwrap_or(Fit::Inside), p.matches('\\').count()));
    sort_files(found, home);
}

fn file_item((dir, path): (bool, String)) -> Item {
    let (place, title) = path.rsplit_once('\\').unwrap_or(("", &path));
    Item { title: title.into(), place: place.into(), kind: if dir { Kind::Folder } else { Kind::File }, icon: IconKey::of_file(&path, dir), target: path.clone() }
}

fn page_item(p: &Page, german: bool) -> Item {
    Item { title: p.title(german).into(), place: String::new(), kind: Kind::Setting, icon: settings_icon(), target: format!("ms-settings:{}", p.uri) }
}

fn only_pages(words: &str, german: bool) -> Vec<Item> {
    if words.is_empty() {
        return PAGES.iter().map(|p| page_item(p, german)).collect();
    }
    best(PAGES, |p| p.names(german), words, usize::MAX).into_iter().map(|(_, p)| page_item(p, german)).collect()
}

fn app_item(a: &App) -> Item {
    let target = format!(r"shell:AppsFolder\{}", a.id);
    Item { title: a.name.clone(), place: String::new(), kind: Kind::App, icon: IconKey::Item(target.clone()), target }
}

fn tidy(query: &str) -> String {
    crate::rank::folded(query).split_whitespace().collect::<Vec<_>>().join(" ")
}

fn only_apps(query: &str, apps: &[App]) -> Vec<Item> {
    let query = tidy(query);
    if query.is_empty() {
        return apps.iter().map(app_item).collect();
    }
    best(apps, |a| vec![(a.name.as_str(), true)], &query, usize::MAX).into_iter().map(|(_, a)| app_item(a)).collect()
}

/// One list, best first: apps, actions and settings that match well, then files, then those that merely contain the text.
fn gather(query: &str, apps: &[App], german: bool, actions: Vec<(Fit, Item)>, mut files: Vec<(bool, String)>, home: &str) -> Vec<Item> {
    let query = tidy(query);
    let found_apps = best(apps, |a| vec![(a.name.as_str(), true)], &query, MOST_APPS);
    let found_pages = best(PAGES, |p| p.names(german), &query, MOST_PAGES);
    let mut close = vec![];
    let mut loose = vec![];
    for (fit, a) in found_apps {
        let item = app_item(a);
        if fit < Fit::Inside { close.push((fit, item)) } else { loose.push(item) }
    }
    for (fit, item) in actions {
        if fit < Fit::Inside { close.push((fit, item)) } else { loose.push(item) }
    }
    for (fit, p) in found_pages {
        let item = page_item(p, german);
        // the app called Settings and its first page are the same thing
        let twice = close.iter().any(|(_, i): &(Fit, Item)| i.title == item.title) && p.uri.is_empty();
        if twice {
            continue;
        }
        if fit < Fit::Inside { close.push((fit, item)) } else { loose.push(item) }
    }
    close.sort_by_key(|(fit, i)| (*fit, match i.kind {
        Kind::App => 0,
        Kind::Action(_) => 1,
        _ => 2,
    }));

    // Start menu shortcuts are listed as apps already
    files.retain(|(_, p)| !(p.to_lowercase().ends_with(".lnk") && p.to_lowercase().contains(r"\start menu\")));
    sort_files(&mut files, home);
    let files = files.into_iter().take(MOST_FILES).map(file_item);
    close.into_iter().map(|(_, i)| i).chain(files).chain(loose).collect()
}

/// Opens an item, or shows it in its folder, without keeping anyone waiting.
pub fn open(item: &Item, reveal: bool) {
    let (target, reveal) = (item.target.clone(), reveal && matches!(item.kind, Kind::File | Kind::Inside | Kind::Folder | Kind::Action(Action::Script)));
    thread::spawn(move || {
        let com = Com::new();
        // Windows has told the user if it failed
        let _ = if reveal { shell::reveal(&com, &target) } else { shell::open(&com, &target) };
    });
}

/// News waiting for the thread that draws.
pub type Inbox = Arc<Mutex<Vec<News>>>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_real_downloads_folder_comes_first() {
        let home = r"C:\Users\me";
        let mut found: Vec<_> = [r"C:\Windows\Downloads", r"C:\Users\me\games\x\downloads", r"C:\Users\me\Downloads old", r"D:\Downloads", r"C:\Users\me\Downloads"].iter().map(|p| (true, p.to_string())).collect();
        sort_folders(&mut found, "downloads", home);
        let got: Vec<_> = found.iter().map(|(_, p)| p.as_str()).collect();
        assert_eq!(got, [r"C:\Users\me\Downloads", r"C:\Users\me\games\x\downloads", r"C:\Users\me\Downloads old", r"D:\Downloads", r"C:\Windows\Downloads"]);
    }

    #[test]
    fn finds_inside_of_files_follow_the_best_names() {
        let mut items: Vec<_> = (0..8).map(|i| file_item((false, format!(r"C:\{i}")))).collect();
        items.insert(0, app_item(&App { name: "app".into(), id: "app".into() }));
        let titles = |items: &[Item]| items.iter().map(|i| format!("{}{}", i.title, if i.kind == Kind::Inside { "*" } else { "" })).collect::<Vec<_>>().join(" ");
        let mut one = items.clone();
        add_inside(&mut one, vec![r"C:\7".into(), r"C:\x".into(), r"C:\1".into()]);
        assert_eq!(titles(&one), "app 0 1 2 3 4 7* x* 5 6", "each file once");
        items.truncate(1);
        add_inside(&mut items, vec![r"C:\x".into()]);
        assert_eq!(titles(&items), "app x*");
    }

    #[test]
    fn online_results_move_nothing_that_leads() {
        let item = |kind, title: &str, target: &str| Item { title: title.into(), place: String::new(), kind, icon: IconKey::Folder, target: target.into() };
        let titles = |v: &[Item]| v.iter().map(|i| i.title.clone()).collect::<String>();
        let new = [item(Kind::Online(Service::Weather), "X", "u"), item(Kind::Online(Service::Weather), "Y", "u")];
        let mut v: Vec<_> = "abcdefgh".chars().map(|c| item(Kind::File, &c.to_string(), "f")).collect();
        add_online(&mut v, &new);
        assert_eq!(titles(&v), "abcdefXYgh");
        let mut v = vec![item(Kind::Online(Service::Weather), "loading", ""), item(Kind::File, "a", "f")];
        add_online(&mut v, &new);
        assert_eq!(titles(&v), "XYa");
    }

    #[test]
    fn late_finds_are_added_unless_something_newer_is_asked() {
        let (_ask, asked) = channel();
        let told = Mutex::new(vec![]);
        let tell = |n| if let News::Results(r) = n { told.lock().unwrap().push(r.items.len()) };
        let results = || Results { query: 1, items: vec![], files: Files::Complete };
        let (answer, within) = channel();
        let late = thread::spawn(move || {
            thread::sleep(PATIENCE * 3);
            answer.send(vec!["x".into()]).unwrap();
        });
        assert!(send(results(), &within, Instant::now(), &asked, &tell).is_none());
        late.join().unwrap();
        assert_eq!(*told.lock().unwrap(), [0, 1]);
        let (_answer, within) = channel();
        _ask.send((2, Scope::Everything, "y".into())).unwrap();
        assert_eq!(send(results(), &within, Instant::now(), &asked, &tell).map(|n| n.0), Some(2));
        assert_eq!(*told.lock().unwrap(), [0, 1, 0]);
    }

    #[test]
    fn a_quick_key_leads_and_is_listed_once() {
        let app = |id: &str| app_item(&App { name: id.into(), id: id.into() });
        let mut items = vec![app("a"), app("b"), app("c")];
        put_first(&mut items, app("c"));
        assert_eq!(items.iter().map(|i| i.title.as_str()).collect::<Vec<_>>(), ["c", "a", "b"]);
    }

    #[test]
    fn apps_then_settings_then_files_then_loose_matches() {
        let app = |name: &str| App { name: name.into(), id: name.into() };
        let apps = [app("Sound Recorder"), app("Ultrasound"), app("Settings"), app("Other")];
        let files = vec![(false, r"C:\Windows\sound.dll".into()), (true, r"D:\sound".into()), (false, r"C:\x\Start Menu\Programs\Sound Recorder.lnk".into())];
        let got: Vec<_> = gather(" SOUND ", &apps, false, vec![], files, r"C:\Users\me").into_iter().map(|i| (i.title, i.kind)).collect();
        let want = [("Sound", Kind::Setting), ("Sound Recorder", Kind::App), ("Volume mixer", Kind::Setting), ("sound", Kind::Folder), ("sound.dll", Kind::File), ("Ultrasound", Kind::App)];
        assert_eq!(got, want.map(|(t, k)| (t.to_string(), k)));
        let got = gather("settings", &apps, false, vec![], vec![], "");
        assert_eq!(got.iter().filter(|i| i.title == "Settings").count(), 1);
        // equally good: the app goes first, so that Enter does nothing unexpected
        let lock = || vec![(Fit::Start, Item { title: "Lock".into(), place: String::new(), kind: Kind::Action(Action::Lock), icon: IconKey::Folder, target: String::new() })];
        let got: Vec<_> = gather("s", &apps, false, lock(), vec![], "").into_iter().map(|i| i.title).collect();
        assert_eq!(got.iter().position(|t| t == "Lock"), Some(2), "{got:?}");
        assert!(gather("", &apps, false, vec![], vec![], "").is_empty());
        let titles = |q| only_apps(q, &apps).into_iter().map(|i| i.title).collect::<Vec<_>>();
        assert_eq!(titles(" "), ["Sound Recorder", "Ultrasound", "Settings", "Other"], "as listed");
        assert_eq!(titles("sound"), ["Sound Recorder", "Ultrasound"]);
    }
}
