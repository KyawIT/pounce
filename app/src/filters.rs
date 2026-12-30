//! The filters that "/" offers: kinds of things, times and folders.

use crate::{
    rank::best,
    shell::IconKey,
    worker::{Item, Kind},
};
use pounce_index::filter::{Filter, Which, minutes};
use windows::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    System::{
        SystemInformation::GetLocalTime,
        Time::{SystemTimeToFileTime, TzSpecificLocalTimeToSystemTime},
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Apps,
    Settings,
    Actions,
    Folders,
    Files,
    Clips,
    /// what a plugin finds
    Plugin,
    /// files with these endings, separated by commas
    Endings(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    Today,
    Yesterday,
    ThisWeek,
    LastWeek,
    ThisMonth,
    LastMonth,
    ThisYear,
    LastYear,
}

struct Entry<T> {
    is: T,
    sign: char,
    en: &'static str,
    de: &'static str,
    /// further names, separated by commas
    also: &'static str,
}

const fn entry<T>(is: T, sign: char, en: &'static str, de: &'static str, also: &'static str) -> Entry<T>
where
    T: Copy,
{
    Entry { is, sign, en, de, also }
}

const CLIPBOARD: char = '\u{E77F}';

const KINDS: [Entry<What>; 16] = [
    entry(What::Apps, '\u{E71D}', "Apps", "Apps", "applications,programs,programme,anwendungen"),
    entry(What::Settings, '\u{E713}', "Settings", "Einstellungen", ""),
    entry(What::Actions, '\u{E945}', "Actions", "Aktionen", "scripts,skripte"),
    entry(What::Clips, CLIPBOARD, "Clipboard", "Zwischenablage", "verlauf,history,copied,kopiertes"),
    entry(What::Folders, '\u{E8B7}', "Folders", "Ordner", "directories,verzeichnisse"),
    entry(What::Files, '\u{E7C3}', "Files", "Dateien", ""),
    entry(What::Endings("pdf,doc,docx,odt,rtf,txt,md,xls,xlsx,ods,csv,ppt,pptx,odp,epub,tex"), '\u{E8A5}', "Documents", "Dokumente", ""),
    entry(What::Endings("jpg,jpeg,png,gif,webp,bmp,tif,tiff,heic,heif,avif,svg,ico,psd,raw,cr2,cr3,nef,arw,dng"), '\u{E91B}', "Images", "Bilder", "photos,pictures,fotos"),
    entry(What::Endings("mp4,mkv,mov,avi,webm,wmv,m4v,mpg,mpeg,flv"), '\u{E714}', "Videos", "Videos", "movies,filme"),
    entry(What::Endings("mp3,flac,wav,m4a,aac,ogg,opus,wma,aiff"), '\u{E8D6}', "Music", "Musik", "audio,sounds,ton"),
    entry(What::Endings("pdf"), '\u{EA90}', "PDF", "PDF", ""),
    entry(What::Endings("doc,docx,docm,dot,dotx,odt,rtf"), '\u{E8A5}', "Word", "Word", "text documents,textdokumente"),
    entry(What::Endings("xls,xlsx,xlsm,xlsb,ods,csv"), '\u{E80A}', "Spreadsheets", "Tabellen", "excel"),
    entry(What::Endings("ppt,pptx,pptm,ppsx,odp,key"), '\u{E8A1}', "Presentations", "Präsentationen", "powerpoint,slides,folien"),
    entry(
        What::Endings("rs,py,js,ts,jsx,tsx,java,kt,c,h,cpp,hpp,cs,go,rb,php,swift,html,css,scss,sql,sh,ps1,bat,cmd,json,xml,yaml,yml,toml,lua,r,ipynb,vue"),
        '\u{E943}',
        "Code",
        "Code",
        "source code,quellcode",
    ),
    entry(What::Endings("zip,7z,rar,tar,gz,bz2,xz,zst,iso,cab"), '\u{E7B8}', "Archives", "Archive", "zip"),
];

const TIMES: [Entry<When>; 8] = [
    entry(When::Today, '\u{E787}', "Today", "Heute", ""),
    entry(When::Yesterday, '\u{E787}', "Yesterday", "Gestern", ""),
    entry(When::ThisWeek, '\u{E787}', "This week", "Diese Woche", "week,woche"),
    entry(When::LastWeek, '\u{E787}', "Last week", "Letzte Woche", ""),
    entry(When::ThisMonth, '\u{E787}', "This month", "Dieser Monat", "month,monat"),
    entry(When::LastMonth, '\u{E787}', "Last month", "Letzter Monat", ""),
    entry(When::ThisYear, '\u{E787}', "This year", "Dieses Jahr", "year,jahr"),
    entry(When::LastYear, '\u{E787}', "Last year", "Letztes Jahr", ""),
];

impl<T> Entry<T> {
    fn title(&self, german: bool) -> &'static str {
        if german { self.de } else { self.en }
    }

    fn names(&self, german: bool) -> Vec<(&'static str, bool)> {
        [(self.en, !german), (self.de, german)].into_iter().chain(self.also.split(',').filter(|a| !a.is_empty()).map(|a| (a, false))).collect()
    }
}

/// The filters in use, at most one of each sort.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Chosen {
    /// code of a kind of things, or an ending with its dot
    what: Option<String>,
    when: Option<When>,
    /// full path
    folder: Option<String>,
}

fn kind(code: &str) -> Option<&'static Entry<What>> {
    KINDS.iter().find(|e| e.en == code)
}

impl Chosen {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// `code` is the target of an item from `offer` or `folder_item`.
    pub fn add(&mut self, code: &str) {
        match code.split_once(' ') {
            Some(("what", w)) => self.what = Some(w.into()),
            Some(("when", w)) => self.when = TIMES.iter().find(|e| e.en == w).map(|e| e.is),
            Some(("in", path)) => self.folder = Some(path.into()),
            _ => {}
        }
        // apps and the like have neither time nor place: the newer wish wins
        if self.elsewhere().is_some() {
            if code.starts_with("what ") {
                (self.when, self.folder) = (None, None);
            } else {
                self.what = None;
            }
        }
    }

    /// Takes away the one shown last.
    pub fn remove_last(&mut self) {
        if self.folder.take().is_none() && self.when.take().is_none() {
            self.what = None;
        }
    }

    /// Only this, one of the areas that Ctrl+2 and so on open.
    pub fn area(code: &str) -> Self {
        Self { what: Some(code.into()), ..Self::default() }
    }

    /// Apps, settings, actions or the clipboard, which are not files.
    pub fn elsewhere(&self) -> Option<What> {
        if self.plugin().is_some() {
            return Some(What::Plugin);
        }
        kind(self.what.as_deref()?).map(|e| e.is).filter(|w| matches!(w, What::Apps | What::Settings | What::Actions | What::Clips))
    }

    /// The one to search with.
    pub fn plugin(&self) -> Option<&str> {
        self.what.as_deref()?.strip_prefix(PLUGIN)?.split('\t').next()
    }

    pub fn labels(&self, german: bool) -> Vec<String> {
        const LONGEST: usize = 20;
        let what = self.what.as_deref().map(|w| kind(w).map_or(w.split_once('\t').map_or(w, |(_, name)| name), |e| e.title(german)).to_string());
        let when = self.when.and_then(|w| TIMES.iter().find(|e| e.is == w)).map(|e| e.title(german).to_string());
        let folder = self.folder.as_deref().map(|p| {
            let name = name_of(p);
            if name.chars().count() > LONGEST { name.chars().take(LONGEST - 1).chain(['…']).collect() } else { name.to_string() }
        });
        [what, when, folder].into_iter().flatten().collect()
    }

    /// For the index.
    pub fn filter(&self) -> Filter {
        let mut f = Filter { under: self.folder.clone(), ..Filter::default() };
        if let Some(w) = &self.what {
            match kind(w).map(|e| e.is) {
                Some(What::Folders) => f.which = Which::Folders,
                Some(What::Endings(list)) => f.endings = list.split(',').map(String::from).collect(),
                None => f.endings = vec![w.trim_start_matches('.').into()],
                _ => f.which = Which::Files,
            }
        }
        if let Some(w) = self.when {
            let t = unsafe { GetLocalTime() };
            let (from, to) = days(w, i32::from(t.wYear), i32::from(t.wMonth), i32::from(t.wDay));
            (f.from, f.to) = (midnight(from), to.map_or(0, midnight));
        }
        f
    }
}

fn name_of(path: &str) -> &str {
    path.rsplit('\\').find(|n| !n.is_empty()).unwrap_or(path)
}

/// Where a filter that is being typed begins: at a "/" after which only its name follows. A "/" may also be meant for a
/// calculation.
pub fn typing(text: &str) -> Option<usize> {
    let at = text.rfind('/').filter(|at| *at == 0 || text[..*at].ends_with(' '))?;
    let (before, after) = (&text[..at], &text[at + 1..]);
    let meant = match after.chars().next() {
        None => before.trim().is_empty() || before.contains(char::is_alphabetic),
        Some(c) => c.is_alphabetic() || c == '.',
    };
    meant.then_some(at)
}

/// The filters called like this, or all.
pub fn offer(name: &str, german: bool) -> Vec<Item> {
    let item = |title: &str, sign, sort: &str, code: &str| Item { title: title.into(), place: String::new(), kind: Kind::Filter, icon: IconKey::Sign(sign), target: format!("{sort} {code}") };
    if let Some(ending) = name.strip_prefix('.') {
        const FILE: char = '\u{E7C3}';
        let good = (1..=10).contains(&ending.len()) && ending.chars().all(char::is_alphanumeric);
        return if good { vec![item(name, FILE, "what", name)] } else { vec![] };
    }
    if name.is_empty() {
        let kinds = KINDS.iter().map(|e| item(e.title(german), e.sign, "what", e.en));
        return kinds.chain(TIMES.iter().map(|e| item(e.title(german), e.sign, "when", e.en))).collect();
    }
    let kinds = best(&KINDS, |e| e.names(german), name, KINDS.len()).into_iter().map(|(fit, e)| (fit, item(e.title(german), e.sign, "what", e.en)));
    let times = best(&TIMES, |e| e.names(german), name, TIMES.len()).into_iter().map(|(fit, e)| (fit, item(e.title(german), e.sign, "when", e.en)));
    let mut all: Vec<_> = kinds.chain(times).collect();
    all.sort_by_key(|(fit, _)| *fit);
    all.into_iter().map(|(_, i)| i).collect()
}

/// Leads to the clipboard history, for whoever types its name in a normal search.
pub fn clips_item(words: &str, german: bool) -> Option<Item> {
    let names = ["zwischenablage", "clipboard"];
    (words.len() > 2 && names.iter().any(|n| n.starts_with(words))).then(|| Item {
        title: if german { "Zwischenablage-Verlauf" } else { "Clipboard history" }.into(),
        place: "Ctrl+4".into(),
        kind: Kind::Filter,
        icon: IconKey::Sign(CLIPBOARD),
        target: "what Clipboard".into(),
    })
}

const PLUGIN: &str = "plugin ";

/// For searching with a plugin.
pub fn plugin_code(id: &str, name: &str) -> String {
    format!("what {PLUGIN}{id}\t{name}")
}

/// For searching in a folder.
pub fn folder_item(path: &str, german: bool) -> Item {
    let name = name_of(path);
    Item { title: if german { format!("In „{name}“ suchen") } else { format!("Search in “{name}”") }, place: path.into(), kind: Kind::Filter, icon: IconKey::Folder, target: folder_code(path) }
}

pub fn folder_code(path: &str) -> String {
    format!("in {path}")
}

/// Days since 1970 of a date. The month may be 0 or 13 for one in the year before or after.
fn day_number(year: i32, month: i32, day: i32) -> i32 {
    let (y, m) = (year + (month - 1).div_euclid(12), (month - 1).rem_euclid(12) + 1);
    // counting years from March puts the leap day at the end
    let y = if m <= 2 { y - 1 } else { y };
    let of_year = (153 * ((m + 9) % 12) + 2) / 5 + day - 1;
    365 * y + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + of_year - 719_468
}

/// First day, and the one after the last if that is past. Weeks begin on Monday.
fn days(w: When, year: i32, month: i32, day: i32) -> (i32, Option<i32>) {
    let today = day_number(year, month, day);
    let monday = today - (today + 3).rem_euclid(7); // 1970 began on a Thursday
    match w {
        When::Today => (today, None),
        When::Yesterday => (today - 1, Some(today)),
        When::ThisWeek => (monday, None),
        When::LastWeek => (monday - 7, Some(monday)),
        When::ThisMonth => (day_number(year, month, 1), None),
        When::LastMonth => (day_number(year, month - 1, 1), Some(day_number(year, month, 1))),
        When::ThisYear => (day_number(year, 1, 1), None),
        When::LastYear => (day_number(year - 1, 1, 1), Some(day_number(year, 1, 1))),
    }
}

/// When this day began here, in minutes since 1601 (UTC).
fn midnight(day: i32) -> u32 {
    // Windows wants year, month and day again
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let of_era = z.rem_euclid(146_097);
    let y = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * y + y / 4 - y / 100);
    let m = (5 * of_year + 2) / 153;
    let month = if m < 10 { m + 3 } else { m - 9 };
    let year = y + era * 400 + i32::from(month <= 2);
    let local = SYSTEMTIME { wYear: year as u16, wMonth: month as u16, wDay: (of_year - (153 * m + 2) / 5 + 1) as u16, ..Default::default() };
    let (mut utc, mut t) = (SYSTEMTIME::default(), FILETIME::default());
    unsafe {
        if TzSpecificLocalTimeToSystemTime(None, &local, &mut utc).is_err() || SystemTimeToFileTime(&utc, &mut t).is_err() {
            return 0;
        }
    }
    minutes(u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slash_is_for_filters_or_for_dividing() {
        for (text, at) in [("/", Some(0)), ("/bi", Some(0)), ("report /", Some(7)), ("report 2026 /heu", Some(12)), ("/eigene bilder", Some(0)), ("/.psd", Some(0))] {
            assert_eq!(typing(text), at, "{text}");
        }
        for text in ["", "x", "10 /", "10 / 2", "10/2", "(3+4) /2", "a/b", "c:/users", "5 km / 2", "report /2026"] {
            assert_eq!(typing(text), None, "{text}");
        }
    }

    #[test]
    fn filters_are_offered_by_name() {
        let titles = |q| offer(q, true).into_iter().map(|i| i.title).collect::<Vec<_>>();
        assert_eq!(titles("").len(), KINDS.len() + TIMES.len());
        assert_eq!(titles("bil"), ["Bilder"]);
        assert_eq!(titles("excel"), ["Tabellen"]);
        assert_eq!(titles("heu"), ["Heute"]);
        assert_eq!(titles("images"), ["Bilder"]);
        assert_eq!(titles(".psd"), [".psd"]);
        assert_eq!(titles(".p,q"), [""; 0]);
    }

    #[test]
    fn chosen_filters_combine() {
        let pick = |c: &mut Chosen, q: &str| c.add(&offer(q, true)[0].target);
        let mut c = Chosen::default();
        pick(&mut c, "bilder");
        pick(&mut c, "heute");
        c.add(&folder_item(r"C:\Users\me\Eigene Dateien", true).target);
        assert_eq!(c.labels(true), ["Bilder", "Heute", "Eigene Dateien"]);
        let f = c.filter();
        assert!(f.endings.contains(&"png".to_string()) && f.from > 0 && f.to == 0);
        assert_eq!(f.under.as_deref(), Some(r"C:\Users\me\Eigene Dateien"));
        assert!(f.from <= pounce_index::filter::now() && f.from + 25 * 60 > pounce_index::filter::now(), "today began less than a day ago");
        pick(&mut c, "pdf");
        assert_eq!(c.labels(false), ["PDF", "Today", "Eigene Dateien"], "one of each sort");
        c.remove_last();
        c.remove_last();
        assert_eq!(c.labels(true), ["PDF"]);
        pick(&mut c, "heute");
        pick(&mut c, "apps");
        assert_eq!((c.labels(true), c.elsewhere()), (vec!["Apps".to_string()], Some(What::Apps)));
        pick(&mut c, "gestern");
        assert_eq!(c.labels(true), ["Gestern"]);
        c.remove_last();
        assert!(c.is_empty());
        assert_eq!(Chosen::area("Clipboard").elsewhere(), Some(What::Clips));
        assert_eq!(Chosen::area("Files").filter().which, Which::Files);
        assert_eq!(Chosen::area("Actions").labels(true), ["Aktionen"]);
        assert!(clips_item("zwisch", true).is_some() && clips_item("zw", true).is_none() && clips_item("clipart", true).is_none());
        c.add(&clips_item("clipboard", false).unwrap().target);
        assert_eq!(c.elsewhere(), Some(What::Clips));
        c.add("what .psd");
        assert_eq!(c.filter().endings, ["psd"]);
        c.add(&folder_code(r"D:\"));
        assert_eq!(c.labels(true), [".psd", "D:"]);
    }

    #[test]
    fn times_begin_and_end_on_the_right_days() {
        assert_eq!((day_number(1970, 1, 1), day_number(2000, 3, 1), day_number(2026, 12, 30)), (0, 11_017, 20_817));
        let d = |w| days(w, 2026, 1, 1); // a Thursday
        assert_eq!(d(When::Yesterday), (day_number(2025, 12, 31), Some(day_number(2026, 1, 1))));
        assert_eq!(d(When::ThisWeek), (day_number(2025, 12, 29), None));
        assert_eq!(d(When::LastWeek), (day_number(2025, 12, 22), Some(day_number(2025, 12, 29))));
        assert_eq!(d(When::LastMonth), (day_number(2025, 12, 1), Some(day_number(2026, 1, 1))));
        assert_eq!(d(When::LastYear), (day_number(2025, 1, 1), Some(day_number(2026, 1, 1))));
        assert_eq!(days(When::ThisWeek, 2026, 3, 1).0, day_number(2026, 2, 23), "a Sunday");
        // midnight here is at most 14 hours from midnight UTC, whatever the season
        for day in [day_number(2024, 2, 29), day_number(2026, 7, 1), day_number(2026, 12, 31)] {
            let utc = (day + 134_774) * 24 * 60; // days from 1601 to 1970
            assert!((midnight(day) as i32 - utc).abs() <= 14 * 60);
        }
    }
}
