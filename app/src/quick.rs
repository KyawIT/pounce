//! Quick keys: short codes that the user gives to apps, settings, files and actions.

use crate::{
    actions,
    rank::folded,
    worker::{Item, Kind},
};
use std::{
    env, fs,
    io::{self, ErrorKind},
    path::PathBuf,
};

pub const LONGEST: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quick {
    pub code: String,
    /// app, setting, folder, file or action
    pub kind: String,
    /// of the item; for an action what `actions::saved` made of it
    pub target: String,
    pub title: String,
    pub place: String,
}

#[derive(Default)]
pub struct Codes {
    all: Vec<Quick>,
    file: PathBuf,
    /// The file is there but cannot be read, so it must not be overwritten.
    unread: bool,
}

/// Kind and target to save for an item. None for answers, which are gone tomorrow.
fn identity(item: &Item) -> Option<(&'static str, String)> {
    let kind = match item.kind {
        Kind::Answer | Kind::Filter | Kind::Clip | Kind::Keep | Kind::Online(_) | Kind::Plugin | Kind::Switch => return None,
        Kind::App => "app",
        Kind::Setting => "setting",
        Kind::Folder => "folder",
        Kind::File | Kind::Inside => "file",
        Kind::Action(a) => return Some(("action", actions::saved(a, &item.target))),
    };
    Some((kind, item.target.clone()))
}

pub fn can_have_one(item: &Item) -> bool {
    identity(item).is_some()
}

/// A code as it is compared: in lower case and without spaces.
pub fn tidy(code: &str) -> String {
    folded(code).split_whitespace().collect()
}

impl Codes {
    pub fn load() -> Self {
        Self::from(PathBuf::from(env::var_os("APPDATA").unwrap_or_default()).join(r"Pounce\quick-keys.txt"))
    }

    fn from(file: PathBuf) -> Self {
        let (text, unread) = match fs::read_to_string(&file) {
            Ok(t) => (t, false),
            Err(e) => (String::new(), e.kind() != ErrorKind::NotFound),
        };
        let all = text.lines().filter_map(|l| {
            let [code, kind, target, title, place] = l.split('\t').collect::<Vec<_>>().try_into().ok()?;
            Some(Quick { code: code.into(), kind: kind.into(), target: target.into(), title: title.into(), place: place.into() })
        });
        Self { all: all.collect(), file, unread }
    }

    pub fn find(&self, code: &str) -> Option<&Quick> {
        self.all.iter().find(|q| q.code == code && !code.is_empty())
    }

    pub fn of(&self, item: &Item) -> Option<&Quick> {
        // most have none, and this runs for every row on show
        if self.all.is_empty() {
            return None;
        }
        let (kind, target) = identity(item)?;
        self.all.iter().find(|q| q.kind == kind && q.target == target)
    }

    /// Gives `item` this code instead of any other, and takes the code from whatever had it. An empty code only removes.
    /// Nothing changes if it cannot be saved.
    pub fn assign(&mut self, item: &Item, code: &str) -> io::Result<()> {
        let Some((kind, target)) = identity(item) else { return Ok(()) };
        let mut all = self.all.clone();
        all.retain(|q| q.code != code && !(q.kind == kind && q.target == target));
        if !code.is_empty() {
            // these separate the fields and lines of the file
            let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
            all.push(Quick { code: clean(code), kind: kind.into(), target: clean(&target), title: clean(&item.title), place: clean(&item.place) });
        }
        self.save(&all)?;
        self.all = all;
        Ok(())
    }

    /// Writes a new file first, so that the old one stays whole if anything goes wrong.
    fn save(&self, all: &[Quick]) -> io::Result<()> {
        if self.unread {
            return Err(ErrorKind::PermissionDenied.into());
        }
        let text: String = all.iter().map(|q| format!("{}\t{}\t{}\t{}\t{}\n", q.code, q.kind, q.target, q.title, q.place)).collect();
        if let Some(folder) = self.file.parent() {
            fs::create_dir_all(folder)?;
        }
        let new = self.file.with_extension("new");
        fs::write(&new, text)?;
        fs::rename(new, &self.file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{actions::Action, shell::IconKey};

    fn item(title: &str, kind: Kind, target: &str) -> Item {
        Item { title: title.into(), place: String::new(), kind, icon: IconKey::Folder, target: target.into() }
    }

    #[test]
    fn codes_are_given_moved_taken_and_kept() {
        let folder = env::temp_dir().join(format!("test-pounce-quick-{}", std::process::id()));
        let file = folder.join("keys.txt");
        let (a, b) = (item("Brave", Kind::App, "x!y"), item("Ordner\tä", Kind::Folder, r"C:\ä b"));
        let mut c = Codes::from(file.clone());
        c.assign(&a, "br").unwrap();
        c.assign(&b, "o").unwrap();
        c.assign(&a, "b").unwrap();
        assert_eq!((c.find("br"), c.find("b").map(|q| q.title.as_str())), (None, Some("Brave")));

        let mut again = Codes::from(file.clone());
        assert_eq!(again.all, c.all);
        assert_eq!(again.of(&b).map(|q| (q.code.as_str(), q.title.as_str())), Some(("o", "Ordner ä")));
        again.assign(&b, "b").unwrap();
        assert_eq!((again.of(&a), again.all.len()), (None, 1), "a code is for one thing");
        again.assign(&b, "").unwrap();
        assert!(Codes::from(file.clone()).all.is_empty());
        assert_eq!(again.find(""), None);

        // a file that is no text must survive
        fs::write(&file, [0xFF, 0xFE, 0xFF]).unwrap();
        let mut broken = Codes::from(file.clone());
        assert!(broken.assign(&a, "b").is_err() && broken.find("b").is_none());
        assert_eq!(fs::read(&file).unwrap(), [0xFF, 0xFE, 0xFF]);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn both_directions_of_a_switch_share_a_code() {
        let mut c = Codes { file: env::temp_dir().join(format!("test-pounce-switch-{}.txt", std::process::id())), ..Codes::default() };
        c.assign(&item("on", Kind::Action(Action::DarkOn), ""), "dm").unwrap();
        fs::remove_file(&c.file).unwrap();
        assert!(c.of(&item("off", Kind::Action(Action::DarkOff), "")).is_some());
        assert!(c.of(&item("mute", Kind::Action(Action::Mute), "")).is_none());
        assert!(!can_have_one(&item("= 4", Kind::Answer, "4")));
        assert_eq!(tidy(" D m "), "dm");
    }
}
