//! Plugins: folders with a script that adds results of its own. Off until the user switches one on, who sees then what it may do.

use crate::{
    filters,
    rank::folded,
    shell::IconKey,
    web,
    worker::{Item, Kind},
};
use pounce_plugin::{Found, Page, Runner, Trouble};
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    env, fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::{Duration, SystemTime},
};

const SIGN: char = '\u{EA86}';
/// Target of the item that leads to the folder.
pub const FOLDER: &str = "plugin-folder";
/// How long to wait for a pause in typing before the internet is asked, and otherwise.
const PAUSE_WEB: Duration = Duration::from_millis(400);
const PAUSE: Duration = Duration::from_millis(30);
const PATIENCE: Duration = Duration::from_secs(5);
/// A plugin that is not used ends after this.
const IDLE: Duration = Duration::from_secs(60);
const LARGEST_CODE: u64 = 4 << 20;
const MOST_CHARS: usize = 300;
const MOST_COPIED: usize = 100_000;

#[derive(Default, Deserialize)]
#[serde(default)]
struct Manifest {
    name: String,
    description: String,
    keywords: Vec<String>,
    app: Option<String>,
    hosts: Vec<String>,
    opens: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plugin {
    /// the name of its folder
    id: String,
    pub name: String,
    description: String,
    /// folded
    keywords: Vec<String>,
    /// folded
    app: Option<String>,
    hosts: Vec<String>,
    opens: Vec<String>,
    code: PathBuf,
    changed: Option<SystemTime>,
}

impl Plugin {
    fn read(folder: &Path, german: bool) -> Result<Self, String> {
        let text = fs::read_to_string(folder.join("plugin.json")).map_err(|e| e.to_string())?;
        let m: Manifest = serde_json::from_str(text.trim_start_matches('\u{FEFF}')).map_err(|e| e.to_string())?;
        let bad = |what: &str| Err(format!("{}: {what}", if german { "ungültig" } else { "invalid" }));
        if m.name.trim().is_empty() || m.name.chars().count() > 40 || m.name.contains(char::is_control) {
            return bad("name");
        }
        if let Some(h) = m.hosts.iter().find(|h| !is_host(h)) {
            return bad(&format!("hosts: {h}"));
        }
        if let Some(o) = m.opens.iter().find(|o| !may_open(o)) {
            return bad(&format!("opens: {o}"));
        }
        if let Some(k) = m.keywords.iter().find(|k| k.is_empty() || k.contains(char::is_whitespace)) {
            return bad(&format!("keywords: {k}"));
        }
        let code = folder.join("main.js");
        let about = fs::metadata(&code).map_err(|e| format!("main.js: {e}"))?;
        if about.len() > LARGEST_CODE {
            return bad("main.js");
        }
        Ok(Self {
            id: folder.file_name().unwrap_or_default().to_string_lossy().into(),
            name: m.name.trim().into(),
            description: line(&m.description),
            keywords: m.keywords.iter().map(|k| folded(k)).collect(),
            app: m.app.map(|a| folded(a.trim())).filter(|a| !a.is_empty()),
            hosts: m.hosts,
            opens: m.opens,
            code,
            changed: about.modified().ok(),
        })
    }

    /// What the user agreed to. Another one needs a new agreement.
    fn rights(&self) -> String {
        format!("{}\t{}\t{}", self.id, self.hosts.join(","), self.opens.join(","))
    }

    /// The same for reading.
    fn terms(&self, german: bool) -> String {
        let mut parts = vec![];
        parts.extend((!self.keywords.is_empty()).then(|| format!("„{}“", self.keywords.join("“, „"))));
        parts.push(match (self.hosts.is_empty(), german) {
            (true, true) => "Kein Internet".into(),
            (true, false) => "No internet".into(),
            (false, true) => format!("Kann Suchen senden an {}", self.hosts.join(", ")),
            (false, false) => format!("Can send searches to {}", self.hosts.join(", ")),
        });
        if !self.opens.is_empty() {
            parts.push(format!("{} {}", if german { "öffnet" } else { "opens" }, self.opens.join(", ")));
        }
        parts.extend((!self.description.is_empty()).then(|| self.description.clone()));
        parts.join(" · ")
    }

    fn item(&self, f: Found) -> Item {
        let target = match (f.open, f.copy) {
            (Some(url), _) if self.lets_open(&url) => format!("open {url}"),
            (_, Some(text)) => format!("copy {}", text.chars().take(MOST_COPIED).collect::<String>()),
            _ => String::new(),
        };
        Item { title: line(&f.title), place: line(&f.subtitle.unwrap_or_default()), kind: Kind::Plugin, icon: IconKey::Sign(SIGN), target }
    }

    fn lets_open(&self, url: &str) -> bool {
        let Some((scheme, rest)) = url.split_once(':') else { return false };
        let clean = url.len() < 2000 && !url.contains(|c: char| c.is_control() || c.is_whitespace() || c == '"');
        clean && ((scheme == "https" && rest.starts_with("//")) || self.opens.iter().any(|o| o == scheme))
    }

    fn message(&self, title: String, details: String) -> Item {
        Item { title: line(&title), place: line(&details), kind: Kind::Plugin, icon: IconKey::Sign(SIGN), target: String::new() }
    }

    /// Host and path of a page, if this plugin may have it.
    fn may_fetch<'a>(&self, url: &'a str) -> Result<(&'a str, String), String> {
        let rest = url.strip_prefix("https://").ok_or("only https:// addresses can be fetched")?;
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (host, path) = rest.split_at(end);
        if !self.hosts.iter().any(|h| h == host) {
            return Err(format!("\"{host}\" is not one of the hosts in plugin.json"));
        }
        let path = path.split('#').next().unwrap_or_default();
        if path.contains(|c: char| !c.is_ascii_graphic()) {
            return Err("the address contains characters that have to be encoded (encodeURIComponent)".into());
        }
        Ok((host, if path.starts_with('/') { path.into() } else { format!("/{path}") }))
    }
}

fn line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MOST_CHARS).collect()
}

/// A name on the internet, not a computer nearby or a number.
fn is_host(h: &str) -> bool {
    let labels: Vec<&str> = h.split('.').collect();
    let good = |l: &&str| !l.is_empty() && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    labels.len() > 1 && h.len() < 254 && labels.iter().all(good) && labels.last().is_some_and(|l| l.contains(|c: char| c.is_ascii_lowercase()) && !["local", "localhost", "internal", "lan", "home", "box"].contains(l))
}

/// Links that only lead into an app. Those of Windows itself can do more than that.
fn may_open(scheme: &str) -> bool {
    const NEVER: [&str; 13] = ["file", "shell", "http", "https", "javascript", "vbscript", "data", "search", "search-ms", "ldap", "ftp", "about", "res"];
    let good = scheme.len() > 1 && scheme.starts_with(|c: char| c.is_ascii_lowercase()) && scheme.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"+.-".contains(&b));
    good && !NEVER.contains(&scheme) && !scheme.starts_with("ms-") && !scheme.starts_with("microsoft")
}

/// Its number and what is typed.
type Question = (u64, String);
type Tell = Arc<dyn Fn(u64, Vec<Item>) + Send + Sync>;

#[derive(Default)]
struct Known {
    plugins: Vec<Plugin>,
    /// folder, and what is wrong with it
    broken: Vec<(String, String)>,
}

#[derive(Clone)]
pub struct Plugins {
    folder: PathBuf,
    /// which are on, with the rights agreed to
    file: PathBuf,
    program: PathBuf,
    german: bool,
    known: Arc<RwLock<Known>>,
    on: Arc<RwLock<HashSet<String>>>,
    running: Arc<Mutex<HashMap<String, Sender<Question>>>>,
    tell: Tell,
}

impl Plugins {
    /// `tell` gets the number of the question and what was found.
    pub fn load(german: bool, tell: impl Fn(u64, Vec<Item>) + Send + Sync + 'static) -> Self {
        let own = PathBuf::from(env::var_os("APPDATA").unwrap_or_default()).join("Pounce");
        let program = env::current_exe().unwrap_or_default().with_file_name("pounce-plugin.exe");
        Self::from(own.join("Plugins"), own.join("plugins.txt"), program, german, tell)
    }

    pub fn from(folder: PathBuf, file: PathBuf, program: PathBuf, german: bool, tell: impl Fn(u64, Vec<Item>) + Send + Sync + 'static) -> Self {
        let on = fs::read_to_string(&file).unwrap_or_default().lines().map(String::from).collect();
        let p = Self { folder, file, program, german, known: Arc::default(), on: Arc::new(RwLock::new(on)), running: Arc::default(), tell: Arc::new(tell) };
        p.look();
        p
    }

    /// Looks for new and changed ones.
    pub fn look(&self) {
        let mut k = Known::default();
        for f in fs::read_dir(&self.folder).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
            match Plugin::read(&f, self.german) {
                Ok(p) => k.plugins.push(p),
                Err(e) => k.broken.push((f.file_name().unwrap_or_default().to_string_lossy().into(), e)),
            }
        }
        k.plugins.sort_by_cached_key(|p| folded(&p.name));
        let old = std::mem::replace(&mut *self.known.write().unwrap(), k);
        let known = self.known.read().unwrap();
        // those start again with their new code
        self.running.lock().unwrap().retain(|id, _| old.plugins.iter().find(|p| p.id == *id) == known.plugins.iter().find(|p| p.id == *id));
    }

    fn is_on(&self, p: &Plugin) -> bool {
        self.on.read().unwrap().contains(&p.rights())
    }

    fn find(&self, which: impl Fn(&Plugin) -> bool) -> Option<Plugin> {
        self.known.read().unwrap().plugins.iter().find(|p| which(p) && self.is_on(p)).cloned()
    }

    pub fn switch(&self, id: &str) {
        let Some(p) = self.known.read().unwrap().plugins.iter().find(|p| p.id == id).cloned() else { return };
        let mut on = self.on.write().unwrap();
        if !on.remove(&p.rights()) {
            on.retain(|r| r.split('\t').next() != Some(id)); // of former rights
            on.insert(p.rights());
        }
        self.running.lock().unwrap().remove(id);
        let mut lines: Vec<_> = on.iter().cloned().collect();
        lines.sort();
        let _ = self.file.parent().map(fs::create_dir_all);
        let _ = fs::write(&self.file, lines.join("\n"));
    }

    /// The code of a filter that searches with the plugin of this app.
    pub fn for_app(&self, name: &str) -> Option<String> {
        let name = folded(name);
        self.find(|p| p.app.as_ref() == Some(&name)).map(|p| filters::plugin_code(&p.id, &p.name))
    }

    /// Leads to a plugin for whoever types its name or keyword.
    pub fn offer(&self, words: &str) -> Vec<Item> {
        if words.chars().count() < 2 {
            return vec![];
        }
        let known = self.known.read().unwrap();
        let fits = |p: &&Plugin| (folded(&p.name).starts_with(words) || p.keywords.iter().any(|k| k == words)) && self.is_on(p);
        let item = |p: &Plugin| Item {
            title: if self.german { format!("Mit „{}“ suchen", p.name) } else { format!("Search with “{}”", p.name) },
            place: p.description.clone(),
            kind: Kind::Filter,
            icon: IconKey::Sign(SIGN),
            target: filters::plugin_code(&p.id, &p.name),
        };
        known.plugins.iter().filter(fits).map(item).collect()
    }

    /// For a search that begins with a keyword; see `ask`.
    pub fn ask_by_keyword(&self, number: u64, query: &str) -> Option<Item> {
        let (word, rest) = query.trim_start().split_once(char::is_whitespace)?;
        let (word, rest) = (folded(word), rest.trim());
        if rest.is_empty() {
            return None;
        }
        let p = self.find(|p| p.keywords.contains(&word))?;
        Some(self.pass_on(&p, number, rest))
    }

    /// Returns an item to show until the answer comes.
    pub fn ask(&self, id: &str, number: u64, query: &str) -> Option<Item> {
        let p = self.find(|p| p.id == id)?;
        Some(self.pass_on(&p, number, query.trim()))
    }

    fn pass_on(&self, p: &Plugin, number: u64, query: &str) -> Item {
        let mut running = self.running.lock().unwrap();
        let question = (number, query.to_string());
        let sent = running.get(&p.id).is_some_and(|r| r.send(question.clone()).is_ok());
        if !sent {
            let (to, from) = channel();
            let (me, plugin) = (self.clone(), p.clone());
            thread::spawn(move || me.run(&plugin, &from));
            let _ = to.send(question);
            running.insert(p.id.clone(), to);
        }
        p.message(format!("{}: {query}", p.name), if self.german { "Sucht …" } else { "Searching…" }.into())
    }

    /// Serves one plugin until it is switched off or changed.
    fn run(&self, p: &Plugin, asked: &Receiver<(u64, String)>) {
        let mut runner: Option<Runner> = None;
        let pause = if p.hosts.is_empty() { PAUSE } else { PAUSE_WEB };
        loop {
            let mut latest = match asked.recv_timeout(IDLE) {
                Ok(q) => q,
                Err(RecvTimeoutError::Timeout) => {
                    runner = None;
                    match asked.recv() {
                        Ok(q) => q,
                        Err(_) => return,
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
            };
            loop {
                match asked.recv_timeout(pause) {
                    Ok(newer) => latest = newer,
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => return, // switched off: ask nothing any more
                }
            }
            let (number, query) = latest;
            let found = self.answer(p, &mut runner, &query);
            if matches!(found, Err(Trouble::Gone | Trouble::Slow)) {
                runner = None;
            }
            let items = match found {
                Ok(f) if f.is_empty() => vec![p.message(if self.german { "Nichts gefunden" } else { "Nothing found" }.into(), p.name.clone())],
                Ok(f) => f.into_iter().map(|f| p.item(f)).collect(),
                Err(t) => {
                    let why = match (t, self.german) {
                        (Trouble::Failed(e), _) => e,
                        (Trouble::Slow, true) => "Dauert zu lange, abgebrochen".into(),
                        (Trouble::Slow, false) => "Takes too long, stopped".into(),
                        (Trouble::Gone, true) => "Unerwartet beendet".into(),
                        (Trouble::Gone, false) => "Ended unexpectedly".into(),
                    };
                    vec![p.message(format!("{}: {}", p.name, if self.german { "Fehler im Plugin" } else { "error in the plugin" }), why)]
                }
            };
            (self.tell)(number, items);
        }
    }

    fn answer(&self, p: &Plugin, runner: &mut Option<Runner>, query: &str) -> Result<Vec<Found>, Trouble> {
        if runner.is_none() {
            let code = fs::read_to_string(&p.code).map_err(|e| Trouble::Failed(e.to_string()))?;
            *runner = Some(Runner::start(&self.program, code.trim_start_matches('\u{FEFF}'), if self.german { "de" } else { "en" }, PATIENCE)?);
        }
        let fetch = |url: &str| {
            let (host, path) = p.may_fetch(url)?;
            web::page(host, &path).map(|(status, body)| Page { status, text: String::from_utf8_lossy(&body).into_owned() }).map_err(|_| format!("{host} cannot be reached"))
        };
        runner.as_mut().ok_or(Trouble::Gone)?.ask(query, PATIENCE, &fetch)
    }

    /// The switches, for whoever types "plugins".
    pub fn switches(&self, words: &str) -> Vec<Item> {
        if words.len() < 4 || !["plugins", "erweiterungen", "extensions"].iter().any(|n| n.starts_with(words)) {
            return vec![];
        }
        let known = self.known.read().unwrap();
        let item = |title: String, place: String, target: String| Item { title, place, kind: Kind::Switch, icon: IconKey::Sign(SIGN), target };
        let state = |on| match (on, self.german) {
            (true, true) => "ein",
            (false, true) => "aus",
            (true, false) => "on",
            (false, false) => "off",
        };
        let all = known.plugins.iter().map(|p| item(format!("{}: {}", p.name, state(self.is_on(p))), p.terms(self.german), format!("plugin {}", p.id)));
        let broken = known.broken.iter().map(|(f, e)| item(format!("{f}: {}", if self.german { "Fehler" } else { "error" }), line(e), String::new()));
        let folder = item(if self.german { "Plugin-Ordner öffnen" } else { "Open plugin folder" }.into(), self.folder.to_string_lossy().into(), FOLDER.into());
        all.chain(broken).chain([folder]).collect()
    }

    /// Makes the folder, with examples and an explanation, unless there is one. Returns its path.
    pub fn prepare_folder(&self) -> io::Result<String> {
        if !self.folder.exists() {
            let write = |name: &str, text: &str| {
                let file = self.folder.join(name);
                fs::create_dir_all(file.parent().unwrap_or(&self.folder))?;
                fs::write(file, text)
            };
            write(r"Text\plugin.json", include_str!("../plugins/Text/plugin.json"))?;
            write(r"Text\main.js", include_str!("../plugins/Text/main.js"))?;
            write(r"GitHub\plugin.json", include_str!("../plugins/GitHub/plugin.json"))?;
            write(r"GitHub\main.js", include_str!("../plugins/GitHub/main.js"))?;
            if self.german { write("Liesmich.txt", include_str!("../plugins/Liesmich.txt"))? } else { write("Read me.txt", include_str!("../plugins/Read me.txt"))? }
            self.look();
        }
        Ok(self.folder.to_string_lossy().into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a_plugin() -> Plugin {
        Plugin { id: "x".into(), name: "X".into(), description: String::new(), keywords: vec![], app: None, hosts: vec!["api.example.com".into()], opens: vec!["spotify".into()], code: PathBuf::new(), changed: None }
    }

    #[test]
    fn pages_come_from_agreed_hosts_only() {
        let p = a_plugin();
        assert_eq!(p.may_fetch("https://api.example.com/a?b=c#d"), Ok(("api.example.com", "/a?b=c".into())));
        assert_eq!(p.may_fetch("https://api.example.com?b"), Ok(("api.example.com", "/?b".into())));
        for no in [
            "http://api.example.com/",
            "https://example.com/",
            "https://api.example.com.evil.com/",
            "https://api.example.com@evil.com/",
            "https://evil.com/api.example.com",
            "https://api.example.com:8443/",
            "https://API.example.com/",
            r"https://api.example.com\@evil.com/",
            "https://api.example.com/a b",
            "https://api.example.com/\r\nX: y",
            "file:///C:/x",
        ] {
            assert!(p.may_fetch(no).is_err(), "{no}");
        }
        assert!(["api.example.com", "a-b.de", "x1.io"].iter().all(|h| is_host(h)));
        assert!(["localhost", "192.168.0.1", "fritz.box", "a.local", "", "a..b", "*.example.com", "A.com", "a.com/", "a.com:80", "-a.com"].iter().all(|h| !is_host(h)));
    }

    #[test]
    fn links_lead_only_to_the_web_and_agreed_apps() {
        let p = a_plugin();
        assert!(p.lets_open("https://any.example/x") && p.lets_open("spotify:track:1"));
        for no in ["http://x.com", "https:C:/x.exe", r"C:\x.exe", "file:///C:/x", "calculator:", "https://x.com/\" y", "x"] {
            assert!(!p.lets_open(no), "{no}");
        }
        assert!(["spotify", "vscode", "steam"].iter().all(|s| may_open(s)));
        assert!(["file", "ms-settings", "search-ms", "c", "Shell", "https", "a b", ""].iter().all(|s| !may_open(s)));
        let found = |open: Option<&str>, copy: Option<&str>| p.item(Found { title: "a\nb".into(), subtitle: None, open: open.map(String::from), copy: copy.map(String::from) });
        assert_eq!((found(Some("https://x"), None).target.as_str(), found(Some("https://x"), None).title.as_str()), ("open https://x", "a b"));
        assert_eq!(found(Some("file:x"), Some("t")).target, "copy t");
        assert_eq!(found(Some("file:x"), None).target, "");
    }

    #[test]
    fn plugins_are_off_until_agreed_to_and_after_new_rights() {
        let dir = env::temp_dir().join(format!("test-pounce-plugins-{}", std::process::id()));
        let make = || Plugins::from(dir.join("p"), dir.join("on.txt"), "none".into(), true, |_, _| {});
        let p = make();
        assert_eq!(p.switches("plugins").len(), 1, "only the folder");
        p.prepare_folder().unwrap();
        fs::create_dir_all(dir.join(r"p\bad")).unwrap();
        fs::write(dir.join(r"p\bad\plugin.json"), r#"{"name": "Bad", "hosts": ["localhost"]}"#).unwrap();
        p.look();
        let titles: Vec<_> = p.switches("plug").into_iter().map(|i| i.title).collect();
        assert_eq!(titles, ["GitHub: aus", "Text: aus", "bad: Fehler", "Plugin-Ordner öffnen"]);
        assert!(p.for_app("GitHub Desktop").is_none() && p.offer("github").is_empty() && p.ask_by_keyword(1, "gh x").is_none());
        p.switch("GitHub");
        assert!(p.for_app("github DESKTOP").is_some() && p.offer("gh").len() == 1 && p.offer("g").is_empty());
        assert!(make().for_app("GitHub Desktop").is_some(), "remembered");
        let file = dir.join(r"p\GitHub\plugin.json");
        let text = fs::read_to_string(&file).unwrap();
        fs::write(&file, text.replace("api.github.com", "api.evil.com")).unwrap();
        p.look();
        assert!(p.for_app("GitHub Desktop").is_none(), "other rights than agreed to");
        fs::remove_dir_all(&dir).unwrap();
    }
}
