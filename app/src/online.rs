//! Results from the internet. Every service is off until the user switches it on, and gets no more than what it needs to answer.
//! These results come after all others and never keep them waiting.

use crate::{
    calc,
    money::Rates,
    preview, system,
    shell::IconKey,
    web::{self, Trouble, encode},
    worker::{Item, Kind},
};
use pounce_index::index::fold;
use serde_json::Value;
use std::{
    env, fs,
    path::PathBuf,
    sync::{
        Arc, RwLock,
        atomic::{AtomicU8, Ordering::Relaxed},
        mpsc::{Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    Suggestions,
    Weather,
    Currency,
    Stocks,
    Dictionary,
    Wikipedia,
}

use Service::*;

pub const ALL: [Service; 6] = [Suggestions, Weather, Currency, Stocks, Dictionary, Wikipedia];
/// Nothing is sent while someone is still typing.
const PAUSE: Duration = Duration::from_millis(400);
/// Answers are used again for this long.
const KEEP: Duration = Duration::from_secs(600);
const MOST_KEPT: usize = 50;
const MOST_SUGGESTIONS: usize = 4;
const MOST_MEANINGS: usize = 4;
const MOST_SHARES: usize = 3;

impl Service {
    fn name(self) -> &'static str {
        match self {
            Suggestions => "suggestions",
            Weather => "weather",
            Currency => "currency",
            Stocks => "stocks",
            Dictionary => "dictionary",
            Wikipedia => "wikipedia",
        }
    }

    pub fn of(name: &str) -> Option<Self> {
        ALL.into_iter().find(|s| s.name() == name)
    }

    /// Who answers.
    pub fn provider(self) -> &'static str {
        match self {
            Suggestions => "DuckDuckGo",
            Weather => "Open-Meteo",
            Currency => "Frankfurter",
            Stocks => "Yahoo Finance",
            Dictionary => "Wiktionary",
            Wikipedia => "Wikipedia",
        }
    }

    fn sign(self) -> char {
        match self {
            Suggestions => '\u{E721}',
            Weather => '\u{E706}',
            Currency => '\u{E8EF}',
            Stocks => '\u{E9D2}',
            Dictionary => '\u{E82D}',
            Wikipedia => '\u{E774}',
        }
    }

    fn title(self, german: bool) -> &'static str {
        match (self, german) {
            (Suggestions, true) => "Web-Vorschläge",
            (Suggestions, false) => "Web suggestions",
            (Weather, true) => "Wetter",
            (Weather, false) => "Weather",
            (Currency, true) => "Währungen",
            (Currency, false) => "Currencies",
            (Stocks, true) => "Aktien",
            (Stocks, false) => "Stocks",
            (Dictionary, true) => "Wörterbuch",
            (Dictionary, false) => "Dictionary",
            (Wikipedia, _) => "Wikipedia",
        }
    }

    /// What leaves this PC, and how to ask.
    fn terms(self, german: bool) -> &'static str {
        match (self, german) {
            (Suggestions, true) => "Sendet jede Suche an DuckDuckGo",
            (Suggestions, false) => "Sends every search to DuckDuckGo",
            (Weather, true) => "„wetter berlin“ · sendet den Ort an Open-Meteo",
            (Weather, false) => "“weather berlin” · sends the place to Open-Meteo",
            (Currency, true) => "„20 usd in eur“ · lädt nur Kurse der EZB, sendet keine Suche",
            (Currency, false) => "“20 usd in eur” · only loads ECB rates, sends no search",
            (Stocks, true) => "„aktie siemens“ · sendet den Namen an Yahoo Finance",
            (Stocks, false) => "“stock siemens” · sends the name to Yahoo Finance",
            (Dictionary, true) => "„bedeutung apfel“ · sendet das Wort an Wiktionary",
            (Dictionary, false) => "“define apple” · sends the word to Wiktionary",
            (Wikipedia, true) => "Sendet jede Suche an Wikipedia",
            (Wikipedia, false) => "Sends every search to Wikipedia",
        }
    }

    /// Words that ask for it, before or after its subject.
    fn words(self) -> &'static [&'static str] {
        match self {
            Weather => &["wetter in", "wetter", "weather in", "weather"],
            Stocks => &["aktie", "aktienkurs", "stock", "stocks"],
            Dictionary => &["was bedeutet", "bedeutung von", "bedeutung", "definiere", "definition", "define"],
            Wikipedia => &["wikipedia", "wiki"],
            Suggestions | Currency => &[],
        }
    }

    fn item(self, title: String, place: String, target: String) -> Item {
        Item { title, place, kind: Kind::Online(self), icon: IconKey::Sign(self.sign()), target }
    }
}

/// What is asked by name, as in "wetter berlin".
fn called(query: &str) -> Option<(Service, &str)> {
    let query = query.trim();
    // the same letters, so that places in one are places in the other, where that is so
    let low: String = query.chars().map(fold).collect();
    if low.len() != query.len() {
        return None;
    }
    for s in ALL {
        for w in s.words() {
            if let Some(rest) = low.strip_prefix(w).filter(|r| r.starts_with(' ')) {
                return Some((s, query[query.len() - rest.len()..].trim()));
            }
            if low.strip_suffix(w).is_some_and(|r| r.ends_with(' ')) {
                return Some((s, query[..query.len() - w.len()].trim()));
            }
        }
    }
    None
}

/// Whether a search may be meant for the web: no paths, no calculations, no filters.
fn for_the_web(query: &str) -> bool {
    query.chars().filter(|c| c.is_alphabetic()).count() >= 3 && !query.contains(['\\', '/', '=', '@']) && query.chars().count() <= 80
}

#[derive(Clone)]
pub struct Online {
    /// a bit for each service
    on: Arc<AtomicU8>,
    file: PathBuf,
    rates_file: PathBuf,
    rates: Arc<RwLock<Option<Rates>>>,
    questions: Sender<Option<(u64, String)>>,
}

impl Online {
    /// `tell` gets the number of the question and what was found.
    pub fn load(german: bool, tell: impl Fn(u64, Vec<Item>) + Send + 'static) -> Self {
        let folder = |v: &str| PathBuf::from(env::var_os(v).unwrap_or_default()).join("Pounce");
        Self::from(folder("APPDATA").join("online.txt"), folder("LOCALAPPDATA").join("rates.json"), german, fetch, tell)
    }

    pub fn from(file: PathBuf, rates_file: PathBuf, german: bool, fetch: impl Fn(Service, &str, bool) -> Result<Vec<Item>, Trouble> + Send + Sync + 'static, tell: impl Fn(u64, Vec<Item>) + Send + 'static) -> Self {
        let on = fs::read_to_string(&file).unwrap_or_default().lines().filter_map(|l| Service::of(l.trim())).fold(0, |b, s| b | 1 << s as u8);
        let rates = Arc::new(RwLock::new(Rates::load(&rates_file)));
        let (questions, asked) = channel::<Option<(u64, String)>>();
        let o = Self { on: Arc::new(AtomicU8::new(on)), file, rates_file, rates, questions };
        let me = Self { questions: channel().0, ..o.clone() };
        thread::spawn(move || {
            let mut kept: Vec<(Instant, Service, String, Vec<Item>)> = vec![];
            while let Ok(mut latest) = asked.recv() {
                while let Ok(newer) = asked.recv_timeout(PAUSE) {
                    latest = newer;
                }
                me.refresh_rates();
                let Some((number, query)) = latest else { continue };
                kept.retain(|k| k.0.elapsed() < KEEP);
                let wanted = me.wanted(&query);
                let by_name = called(&query).is_some_and(|(s, _)| me.is_on(s));
                let answers: Vec<Result<Vec<Item>, Trouble>> = thread::scope(|scope| {
                    let running: Vec<_> = wanted
                        .iter()
                        .map(|(s, subject)| {
                            let old = kept.iter().find(|k| k.1 == *s && k.2 == *subject).map(|k| k.3.clone());
                            let fetch = &fetch;
                            scope.spawn(move || old.map_or_else(|| fetch(*s, subject, german), Ok))
                        })
                        .collect();
                    running.into_iter().map(|r| r.join().unwrap_or(Err(Trouble::Nonsense))).collect()
                });
                let mut found = vec![];
                for ((s, subject), answer) in wanted.into_iter().zip(answers) {
                    match answer {
                        Ok(items) => {
                            if !kept.iter().any(|k| k.1 == s && k.2 == subject) {
                                kept.truncate(MOST_KEPT);
                                kept.insert(0, (Instant::now(), s, subject.to_string(), items.clone()));
                            }
                            if items.is_empty() && by_name {
                                found.push(s.item(if german { "Nichts gefunden" } else { "Nothing found" }.into(), subject.into(), String::new()));
                            }
                            found.extend(items);
                        }
                        // only who asked for it needs to know
                        Err(t) if by_name => {
                            let title = match (t, german) {
                                (Trouble::Offline, true) => "Keine Verbindung".into(),
                                (Trouble::Offline, false) => "No connection".into(),
                                (Trouble::Status(n), true) => format!("{} antwortet mit Fehler {n}", s.provider()),
                                (Trouble::Status(n), false) => format!("{} answers with error {n}", s.provider()),
                                (Trouble::Nonsense, true) => format!("Antwort von {} nicht verstanden", s.provider()),
                                (Trouble::Nonsense, false) => format!("The answer of {} was not understood", s.provider()),
                            };
                            found.push(s.item(title, subject.into(), String::new()));
                        }
                        Err(_) => {}
                    }
                }
                if !found.is_empty() {
                    tell(number, found);
                }
            }
        });
        let _ = o.questions.send(None);
        o
    }

    pub fn is_on(&self, s: Service) -> bool {
        self.on.load(Relaxed) >> s as u8 & 1 == 1
    }

    /// Which services get what for this search.
    fn wanted<'a>(&self, query: &'a str) -> Vec<(Service, &'a str)> {
        let query = query.trim();
        match called(query) {
            Some((s, subject)) if self.is_on(s) => return if subject.chars().count() > 1 { vec![(s, subject)] } else { vec![] },
            _ => {}
        }
        if !for_the_web(query) {
            return vec![];
        }
        [Wikipedia, Suggestions].into_iter().filter(|s| self.is_on(*s)).map(|s| (s, query)).collect()
    }

    /// Passes a search on, if there is a service for it. What was asked before is dropped.
    /// Returns an item to show until the answer to a question by name comes.
    pub fn ask(&self, number: u64, query: &str, german: bool) -> Option<Item> {
        if self.on.load(Relaxed) == 0 {
            return None;
        }
        let wanted = self.wanted(query);
        let _ = self.questions.send((!wanted.is_empty()).then(|| (number, query.to_string())));
        let (s, subject) = called(query).filter(|(s, subject)| self.is_on(*s) && subject.chars().count() > 1)?;
        Some(s.item(format!("{}: {subject}", s.title(german)), if german { "Wird geladen …" } else { "Loading…" }.into(), String::new()))
    }

    /// The last known ones, if the user wants any.
    pub fn rates(&self) -> Option<Rates> {
        if self.is_on(Currency) { self.rates.read().unwrap().clone() } else { None }
    }

    fn refresh_rates(&self) {
        if !self.is_on(Currency) || Rates::are_fresh(&self.rates_file) {
            return;
        }
        if let Some(r) = web::get("api.frankfurter.dev", "/v1/latest?base=EUR").ok().and_then(|v| Rates::read(&v)) {
            r.save(&self.rates_file);
            *self.rates.write().unwrap() = Some(r);
        }
    }

    pub fn switch(&self, s: Service) {
        let on = self.on.fetch_xor(1 << s as u8, Relaxed) ^ 1 << s as u8;
        let list: String = ALL.into_iter().filter(|s| on >> *s as u8 & 1 == 1).map(|s| format!("{}\n", s.name())).collect();
        let _ = self.file.parent().map(fs::create_dir_all);
        let _ = fs::write(&self.file, list);
        let _ = self.questions.send(None);
    }

    /// The switches, for whoever types "online".
    pub fn switches(&self, words: &str, german: bool) -> Vec<Item> {
        if words.len() < 4 || !["online", "online-ergebnisse", "online results", "internet"].iter().any(|n| n.starts_with(words)) {
            return vec![];
        }
        let state = |on| match (on, german) {
            (true, true) => "ein",
            (false, true) => "aus",
            (true, false) => "on",
            (false, false) => "off",
        };
        ALL.into_iter()
            .map(|s| Item { title: format!("{}: {}", s.title(german), state(self.is_on(s))), place: s.terms(german).into(), kind: Kind::Switch, icon: IconKey::Sign(s.sign()), target: s.name().into() })
            .collect()
    }
}

fn fetch(s: Service, subject: &str, german: bool) -> Result<Vec<Item>, Trouble> {
    let language = if german { "de" } else { "en" };
    let comma = system::decimal_comma();
    match s {
        Suggestions => web::get("duckduckgo.com", &format!("/ac/?type=list&q={}", encode(subject))).map(|v| suggestions(&v, subject)),
        Wikipedia => {
            let host = format!("{language}.wikipedia.org");
            let path = format!("/w/api.php?action=query&format=json&formatversion=2&generator=prefixsearch&gpslimit=2&prop=extracts%7Cinfo&exintro=1&explaintext=1&exsentences=2&exlimit=2&inprop=url&redirects=1&gpssearch={}", encode(subject));
            web::get(&host, &path).map(|v| articles(&v))
        }
        Weather => {
            let found = web::get("geocoding-api.open-meteo.com", &format!("/v1/search?count=1&format=json&language={language}&name={}", encode(subject)))?;
            let Some((place, x, y)) = place(&found) else { return Ok(vec![]) };
            let path = format!("/v1/forecast?latitude={x:.2}&longitude={y:.2}&current=temperature_2m,apparent_temperature,weather_code,wind_speed_10m&daily=weather_code,temperature_2m_max,temperature_2m_min&timezone=auto&forecast_days=2");
            let v = web::get("api.open-meteo.com", &path)?;
            weather(&v, &place, german, comma).map(|i| vec![i]).ok_or(Trouble::Nonsense)
        }
        Stocks => {
            let found = web::get("query1.finance.yahoo.com", &format!("/v1/finance/search?quotesCount=8&newsCount=0&q={}", encode(subject)))?;
            // the same name may stand for several companies
            let shares = thread::scope(|scope| {
                let running: Vec<_> = symbols(&found).into_iter().map(|s| scope.spawn(move || web::get("query1.finance.yahoo.com", &format!("/v8/finance/chart/{}?interval=1d&range=1d", encode(s))))).collect();
                running.into_iter().map(|r| r.join().unwrap_or(Err(Trouble::Nonsense)).and_then(|v| stock(&v, comma).ok_or(Trouble::Nonsense))).collect::<Vec<_>>()
            });
            let all_failed = !shares.is_empty() && shares.iter().all(Result::is_err);
            if all_failed { shares.into_iter().collect() } else { Ok(shares.into_iter().flatten().collect()) }
        }
        Dictionary if german => {
            let mut c = subject.chars();
            let noun: String = c.next().into_iter().flat_map(char::to_uppercase).chain(c).collect();
            let v = web::get("de.wiktionary.org", &format!("/w/api.php?action=query&format=json&formatversion=2&prop=extracts&explaintext=1&exlimit=max&redirects=1&titles={}", encode(subject)))?;
            let found = meanings_german(&v);
            if !found.is_empty() || noun == subject {
                return Ok(found);
            }
            web::get("de.wiktionary.org", &format!("/w/api.php?action=query&format=json&formatversion=2&prop=extracts&explaintext=1&exlimit=max&redirects=1&titles={}", encode(&noun))).map(|v| meanings_german(&v))
        }
        Dictionary => match web::get("en.wiktionary.org", &format!("/api/rest_v1/page/definition/{}", encode(subject))) {
            Err(Trouble::Status(404)) => Ok(vec![]),
            r => r.map(|v| meanings_english(&v, subject)),
        },
        Currency => Ok(vec![]),
    }
}

fn suggestions(v: &Value, typed: &str) -> Vec<Item> {
    let item = |s: &str| Suggestions.item(s.into(), String::new(), format!("https://duckduckgo.com/?q={}", encode(s)));
    let others = v[1].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|s| *s != typed.to_lowercase());
    std::iter::once(typed).chain(others).take(MOST_SUGGESTIONS).map(item).collect()
}

fn articles(v: &Value) -> Vec<Item> {
    let mut pages: Vec<&Value> = v["query"]["pages"].as_array().into_iter().flatten().collect();
    pages.sort_by_key(|p| p["index"].as_i64());
    // the address comes from outside, so only one of Wikipedia is opened
    let item = |p: &&Value| {
        let url = p["fullurl"].as_str().filter(|u| ["https://de.wikipedia.org/", "https://en.wikipedia.org/"].iter().any(|w| u.starts_with(w)))?;
        Some(Wikipedia.item(p["title"].as_str()?.into(), one_line(p["extract"].as_str().unwrap_or_default()), url.into()))
    };
    pages.iter().filter_map(item).collect()
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect()
}

fn place(v: &Value) -> Option<(String, f64, f64)> {
    let r = &v["results"][0];
    let name = r["name"].as_str()?;
    let country = r["country"].as_str().map_or(String::new(), |c| format!(", {c}"));
    Some((format!("{name}{country}"), r["latitude"].as_f64()?, r["longitude"].as_f64()?))
}

fn sky(code: i64, german: bool) -> &'static str {
    let (de, en) = match code {
        0 => ("klar", "clear"),
        1 => ("meist klar", "mostly clear"),
        2 => ("teils bewölkt", "partly cloudy"),
        3 => ("bedeckt", "overcast"),
        45 | 48 => ("Nebel", "fog"),
        51..=57 => ("Nieselregen", "drizzle"),
        61..=65 => ("Regen", "rain"),
        66 | 67 => ("gefrierender Regen", "freezing rain"),
        71..=77 => ("Schnee", "snow"),
        80..=82 => ("Regenschauer", "rain showers"),
        85 | 86 => ("Schneeschauer", "snow showers"),
        95..=99 => ("Gewitter", "thunderstorm"),
        _ => ("–", "–"),
    };
    if german { de } else { en }
}

fn weather(v: &Value, place: &str, german: bool, comma: bool) -> Option<Item> {
    let (now, days) = (&v["current"], &v["daily"]);
    let whole = |n: &Value| n.as_f64().map(|n| calc::format(n.round() + 0.0, 6, comma, false));
    let day = |i: usize| Some(format!("{}–{} °C, {}", whole(&days["temperature_2m_min"][i])?, whole(&days["temperature_2m_max"][i])?, sky(days["weather_code"][i].as_i64()?, german)));
    let [feels, wind, today, tomorrow] = if german { ["gefühlt", "Wind", "Heute", "Morgen"] } else { ["feels like", "wind", "Today", "Tomorrow"] };
    let title = format!("{place}: {} °C, {}", whole(&now["temperature_2m"])?, sky(now["weather_code"].as_i64()?, german));
    let details = format!("{feels} {} °C, {wind} {} km/h · {today} {} · {tomorrow} {}", whole(&now["apparent_temperature"])?, whole(&now["wind_speed_10m"])?, day(0)?, day(1)?);
    let name = place.split(',').next().unwrap_or(place);
    Some(Weather.item(title, details, format!("https://duckduckgo.com/?q={}", encode(&format!("{} {name}", if german { "wetter" } else { "weather" })))))
}

/// One for each company.
fn symbols(found: &Value) -> Vec<&str> {
    let (mut names, mut out) = (vec![], vec![]);
    for q in found["quotes"].as_array().into_iter().flatten().filter(|q| matches!(q["quoteType"].as_str(), Some("EQUITY" | "ETF" | "INDEX" | "MUTUALFUND"))) {
        let Some(symbol) = q["symbol"].as_str() else { continue };
        let name = q["longname"].as_str().unwrap_or(symbol);
        if !names.contains(&name) && out.len() < MOST_SHARES {
            names.push(name);
            out.push(symbol);
        }
    }
    out
}

fn stock(v: &Value, comma: bool) -> Option<Item> {
    let m = &v["chart"]["result"][0]["meta"];
    let (symbol, price) = (m["symbol"].as_str()?, m["regularMarketPrice"].as_f64()?);
    let two = |n: f64| calc::format((n * 100.0).round() / 100.0 + 0.0, 12, comma, true);
    let name = m["longName"].as_str().or(m["shortName"].as_str()).unwrap_or(symbol);
    let change = m["chartPreviousClose"].as_f64().filter(|p| *p > 0.0).map(|p| (price / p - 1.0) * 100.0).map_or(String::new(), |c| format!(" ({}{} %)", if c >= 0.005 { "+" } else { "" }, two(c)));
    // from seconds since 1970 to what Windows counts
    let time = m["regularMarketTime"].as_u64().map_or(String::new(), |t| format!(" · {}", preview::date((t + 11_644_473_600) * 10_000_000)));
    let place = format!("{} · {symbol}{time}", m["fullExchangeName"].as_str().unwrap_or_default());
    Some(Stocks.item(format!("{name}: {} {}{change}", two(price), m["currency"].as_str().unwrap_or_default()), place, format!("https://finance.yahoo.com/quote/{}", encode(symbol))))
}

fn meanings_german(v: &Value) -> Vec<Item> {
    let Some(page) = v["query"]["pages"].as_array().and_then(|p| p.first()) else { return vec![] };
    let (Some(title), Some(text)) = (page["title"].as_str(), page["extract"].as_str()) else { return vec![] };
    let (mut german, mut within, mut kind, mut found) = (false, false, "", vec![]);
    for line in text.lines().map(str::trim) {
        if let Some(h) = line.strip_prefix("=== ").and_then(|h| h.strip_suffix(" ===")) {
            (kind, within) = (h, false);
        } else if line.starts_with("== ") {
            (german, within) = (line.contains("(Deutsch)"), false);
        } else if line == "Bedeutungen:" {
            within = german;
        } else if within && line.starts_with('[') {
            let meaning = line.split_once(']').map_or(line, |(_, m)| m).trim();
            if !meaning.is_empty() {
                found.push(Dictionary.item(one_line(meaning), format!("{title} · {kind}"), format!("https://de.wiktionary.org/wiki/{}", encode(title))));
            }
        } else if line.ends_with(':') {
            within = false;
        }
    }
    found.truncate(MOST_MEANINGS);
    found
}

fn meanings_english(v: &Value, word: &str) -> Vec<Item> {
    let mut found = vec![];
    for part in v["en"].as_array().into_iter().flatten() {
        let kind = part["partOfSpeech"].as_str().unwrap_or_default();
        for d in part["definitions"].as_array().into_iter().flatten().filter_map(|d| d["definition"].as_str()) {
            let d = one_line(&without_tags(d));
            if !d.is_empty() {
                found.push(Dictionary.item(d, format!("{word} · {kind}"), format!("https://en.wiktionary.org/wiki/{}", encode(word))));
            }
        }
    }
    found.truncate(MOST_MEANINGS);
    found
}

fn without_tags(html: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for c in html.chars() {
        match c {
            '<' => inside = true,
            '>' if inside => inside = false,
            c if !inside => out.push(c),
            _ => {}
        }
    }
    [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&#39;", "'"), ("&nbsp;", " "), ("&amp;", "&")].iter().fold(out, |s, (from, to)| s.replace(from, to))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    #[test]
    fn questions_go_only_where_they_may() {
        let dir = env::temp_dir().join(format!("test-pounce-online-{}", std::process::id()));
        let sent = Arc::new(Mutex::new(vec![]));
        let (told, heard) = channel();
        let log = sent.clone();
        let fetch = move |s: Service, subject: &str, _: bool| {
            log.lock().unwrap().push((s, subject.to_string()));
            if subject == "kaputt" { Err(Trouble::Offline) } else { Ok(vec![s.item("x".into(), String::new(), "https://x".into())]) }
        };
        let o = Online::from(dir.join("online.txt"), dir.join("rates.json"), true, fetch, move |n, items: Vec<Item>| told.send((n, items)).unwrap());
        assert!(ALL.iter().all(|s| !o.is_on(*s)), "off at first");
        assert!(o.ask(1, "wetter berlin", true).is_none() && o.wanted("wetter berlin").is_empty());
        assert_eq!(o.switches("onli", true).len(), 6);
        assert!(o.switches("one", true).is_empty());
        o.switch(Weather);
        assert!(o.ask(2, "wetter berl", true).is_some_and(|i| i.title == "Wetter: berl"));
        o.ask(3, "Wetter in Berlin", true);
        let (n, items) = heard.recv_timeout(Duration::from_secs(30)).unwrap();
        assert_eq!((n, items.len()), (3, 1));
        assert_eq!(*sent.lock().unwrap(), [(Weather, "Berlin".to_string())], "nothing half typed");
        o.ask(4, "berlin wetter", true);
        o.ask(5, "Berlin wetter", true);
        assert_eq!(heard.recv_timeout(Duration::from_secs(30)).unwrap().0, 5);
        assert_eq!(sent.lock().unwrap().len(), 1, "known already");
        o.ask(6, "wetter kaputt", true);
        assert_eq!(heard.recv_timeout(Duration::from_secs(30)).unwrap().1[0].title, "Keine Verbindung");
        o.switch(Wikipedia);
        assert_eq!(o.wanted("apfel baum"), [(Wikipedia, "apfel baum")]);
        for no in [r"C:\Users\me", "ab", "12+3=", "me@example.com", "wetter", "wetter x"] {
            assert!(o.wanted(no).iter().all(|(_, s)| *s == "wetter"), "{no}");
        }
        assert_eq!(o.wanted("wiki apfel"), [(Wikipedia, "apfel")]);
        assert_eq!(fs::read_to_string(dir.join("online.txt")).unwrap(), "weather\nwikipedia\n");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn answers_are_read() {
        let v = json!({"current": {"temperature_2m": -0.3, "apparent_temperature": -5.6, "weather_code": 3, "wind_speed_10m": 17.3}, "daily": {"weather_code": [61, 80], "temperature_2m_max": [9.9, 8.7], "temperature_2m_min": [6.8, 3.9]}});
        let w = weather(&v, "Berlin, Deutschland", true, true).unwrap();
        assert_eq!(w.title, "Berlin, Deutschland: 0 °C, bedeckt");
        assert_eq!(w.place, "gefühlt -6 °C, Wind 17 km/h · Heute 7–10 °C, Regen · Morgen 4–9 °C, Regenschauer");
        assert!(weather(&json!({}), "x", true, true).is_none());

        let v = json!({"chart": {"result": [{"meta": {"currency": "USD", "symbol": "AAPL", "fullExchangeName": "NasdaqGS", "regularMarketTime": 1_798_578_001, "regularMarketPrice": 1343.4, "longName": "Apple Inc.", "chartPreviousClose": 1300.0}}]}});
        let s = stock(&v, true).unwrap();
        assert_eq!(s.title, "Apple Inc.: 1.343,4 USD (+3,34 %)");
        assert!(s.place.starts_with("NasdaqGS · AAPL · ") && s.place.contains("2026"), "{}", s.place);

        let q = |s: &str, n: &str, t: &str| json!({"symbol": s, "longname": n, "quoteType": t});
        assert_eq!(symbols(&json!({"quotes": [q("A", "a", "EQUITY"), q("A.F", "a", "EQUITY"), q("N", "n", "NEWS"), q("B", "b", "ETF")]})), ["A", "B"]);

        let v = json!({"query": {"pages": [{"title": "B", "index": 2, "extract": "b", "fullurl": "https://de.wikipedia.org/wiki/B"}, {"title": "A", "index": 1, "extract": "a\nc", "fullurl": "https://de.wikipedia.org/wiki/A"}, {"title": "C", "index": 3, "fullurl": "file:///C:/x.exe"}]}});
        assert_eq!(articles(&v).iter().map(|i| (i.title.as_str(), i.place.as_str())).collect::<Vec<_>>(), [("A", "a c"), ("B", "b")]);

        assert_eq!(suggestions(&json!(["ap", ["ap", "apfel", "apfelkuchen"]]), "Ap").iter().map(|i| i.title.as_str()).collect::<Vec<_>>(), ["Ap", "apfel", "apfelkuchen"]);

        let text = "\n== Apple (Englisch) ==\n=== Substantiv ===\nBedeutungen:\n[1] nein\n== Apfel (Deutsch) ==\n=== Substantiv, m ===\nBedeutungen:\n[1] runde Frucht\n[2] Baum\nHerkunft:\n[1] nein";
        let m = meanings_german(&json!({"query": {"pages": [{"title": "Apfel", "extract": text}]}}));
        assert_eq!(m.iter().map(|i| (i.title.as_str(), i.place.as_str())).collect::<Vec<_>>(), [("runde Frucht", "Apfel · Substantiv, m"), ("Baum", "Apfel · Substantiv, m")]);
        assert!(meanings_german(&json!({"query": {"pages": [{"title": "x", "missing": true}]}})).is_empty());
        let m = meanings_english(&json!({"en": [{"partOfSpeech": "Noun", "definitions": [{"definition": "A <a href=\"x>\">fruit</a> &amp; more"}, {"definition": ""}]}]}), "apple");
        assert_eq!(m.len(), 1);
        assert!(m[0].title.contains("fruit & more"));
    }

    /// Asks the real services, with harmless words. Prints what the user would see.
    #[test]
    #[ignore = "needs the internet"]
    fn the_services_answer() {
        for (s, q, german) in [(Suggestions, "apfelku", true), (Weather, "Berlin", true), (Stocks, "siemens", true), (Dictionary, "apfel", true), (Dictionary, "apple", false), (Wikipedia, "Apfelbaum", true)] {
            let r = fetch(s, q, german).unwrap();
            assert!(!r.is_empty(), "{s:?}");
            println!("{s:?}: {} | {} | {}", r[0].title, r[0].place, r[0].target);
        }
        assert!(fetch(Dictionary, "xqzvnotaword", false).unwrap().is_empty() && fetch(Dictionary, "xqzvkeinwort", true).unwrap().is_empty() && fetch(Weather, "xqzvnowhere", true).unwrap().is_empty());
        assert!(Rates::read(&web::get("api.frankfurter.dev", "/v1/latest?base=EUR").unwrap()).is_some());
        assert_eq!(web::get("this-host-does-not-exist.invalid", "/").err(), Some(Trouble::Offline));
    }
}
