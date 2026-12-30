//! Matching apps and settings, and putting all kinds of results in one list.

use pounce_index::index::fold;

/// How well a name matches; lower is better.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fit {
    Exact,
    Start,
    /// the first letters of its words, as "vsc" for Visual Studio Code
    Initials,
    /// every word of the query starts a word
    Words,
    Inside,
}

pub fn folded(s: &str) -> String {
    s.chars().map(fold).collect()
}

/// Splits a name into folded words: at separators, and before a capital after a small letter.
fn words(name: &str) -> Vec<String> {
    let (mut out, mut last) = (vec![String::new()], ' ');
    for c in name.chars() {
        if !c.is_alphanumeric() || (last.is_lowercase() && c.is_uppercase()) {
            out.push(String::new());
        }
        if c.is_alphanumeric() {
            out.last_mut().expect("never empty").push(fold(c));
        }
        last = c;
    }
    out.retain(|w| !w.is_empty());
    out
}

/// `query` is folded and has no spaces around it.
pub fn fit(name: &str, query: &str) -> Option<Fit> {
    let whole = folded(name);
    if query.is_empty() {
        return None;
    }
    if whole == query {
        return Some(Fit::Exact);
    }
    if whole.starts_with(query) {
        return Some(Fit::Start);
    }
    let words = words(name);
    if query.chars().count() > 1 && words.iter().filter_map(|w| w.chars().next()).collect::<String>().starts_with(query) {
        return Some(Fit::Initials);
    }
    if query.split_whitespace().all(|q| words.iter().any(|w| w.starts_with(q)) || (whole.starts_with(q))) {
        return Some(Fit::Words);
    }
    query.split_whitespace().all(|q| whole.contains(q)).then_some(Fit::Inside)
}

/// The best `most` of `items` by their names. Of equals, the shorter name comes first.
pub fn best<'a, T>(items: &'a [T], names: impl Fn(&'a T) -> Vec<(&'a str, bool)>, query: &str, most: usize) -> Vec<(Fit, &'a T)> {
    let mut found: Vec<(Fit, bool, usize, &T)> = items
        .iter()
        .filter_map(|t| {
            // a match in a further name counts for less than one in the name on show
            let all = names(t).into_iter().filter_map(|(n, shown)| fit(n, query).filter(|f| shown || *f < Fit::Inside).map(|f| (f, !shown, n.chars().count())));
            all.min().map(|(f, other, len)| (f, other, len, t))
        })
        .collect();
    found.sort_by_key(|(f, other, len, _)| (*f, *other, *len));
    found.into_iter().take(most).map(|(f, _, _, t)| (f, t)).collect()
}

/// Sorts file paths by how likely someone looks for them: own files, then programs, then what software keeps for itself.
/// Otherwise the order stays.
pub fn sort_files(paths: &mut [(bool, String)], home: &str) {
    const INNARDS: [&str; 12] = [r"\appdata\", r"\node_modules\", r"\.", r"\programdata\", r"\windows\", r"\program files", r"\$", r"\target\", r"\__pycache__\", r"\site-packages\", r"\perflogs\", r"\recovery\"];
    let home = format!(r"{}\", folded(home.trim_end_matches('\\')));
    paths.sort_by_cached_key(|(_, p)| {
        let p = folded(p);
        let (folder, name) = p.rsplit_once('\\').unwrap_or(("", &p));
        let folder = format!(r"{folder}\");
        match () {
            () if INNARDS.iter().any(|i| folder.contains(i)) => 2 + u8::from(!name.ends_with(".exe")),
            () if folder.starts_with(&home) => 0,
            () => 1,
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_fit_in_all_the_ways_people_type_them() {
        let f = |n, q| fit(n, q);
        assert_eq!(f("Firefox", "firefox"), Some(Fit::Exact));
        assert_eq!(f("Visual Studio Code", "visual s"), Some(Fit::Start));
        assert_eq!(f("Visual Studio Code", "vsc"), Some(Fit::Initials));
        assert_eq!(f("Visual Studio Code", "code"), Some(Fit::Words));
        assert_eq!(f("Visual Studio Code", "code vis"), Some(Fit::Words));
        assert_eq!(f("OneNote", "note"), Some(Fit::Words));
        assert_eq!(f("OneNote", "on"), Some(Fit::Start));
        assert_eq!(f("Unicode", "code"), Some(Fit::Inside));
        assert_eq!(f("Übersicht", "über"), Some(Fit::Start));
        assert_eq!(f("Firefox", "fx"), None);
        assert_eq!(f("Firefox", ""), None);
    }

    #[test]
    fn best_prefers_the_name_on_show_then_short_names() {
        let items = [("Sound mixer", "x"), ("Audio", "sound"), ("Sound", "y"), ("Around", "resound")];
        let got: Vec<_> = best(&items, |t| vec![(t.0, true), (t.1, false)], "sound", 9).into_iter().map(|(_, t)| t.0).collect();
        assert_eq!(got, ["Sound", "Audio", "Sound mixer"]);
        assert_eq!(best(&items, |t| vec![(t.0, true)], "sound", 1).len(), 1);
    }

    #[test]
    fn own_files_come_before_innards() {
        let mut p: Vec<(bool, String)> = [r"C:\Windows\a.dll", r"D:\x\node_modules\a", r"C:\Program Files\a.exe", r"D:\work\a", r"C:\Users\Me\a", r"C:\Users\me\AppData\a", r"C:\Users\Me2\a"].iter().map(|s| (false, s.to_string())).collect();
        sort_files(&mut p, r"C:\Users\me");
        let got: Vec<_> = p.iter().map(|x| x.1.as_str()).collect();
        assert_eq!(got, [r"C:\Users\Me\a", r"D:\work\a", r"C:\Users\Me2\a", r"C:\Program Files\a.exe", r"C:\Windows\a.dll", r"D:\x\node_modules\a", r"C:\Users\me\AppData\a"]);
    }
}
