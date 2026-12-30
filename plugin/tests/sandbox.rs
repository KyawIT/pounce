//! Runs plugins in the real process.

use pounce_plugin::{Found, Page, Runner, Trouble};
use std::{path::Path, time::{Duration, Instant}};

const PATIENCE: Duration = Duration::from_secs(8);

fn start(code: &str) -> Result<Runner, Trouble> {
    Runner::start(Path::new(env!("CARGO_BIN_EXE_pounce-plugin")), code, "de", PATIENCE)
}

fn nothing(_: &str) -> Result<Page, String> {
    Err("not allowed".into())
}

fn ask(code: &str, query: &str) -> Result<Vec<Found>, Trouble> {
    start(code)?.ask(query, PATIENCE, &nothing)
}

fn titles(r: Result<Vec<Found>, Trouble>) -> Vec<String> {
    r.unwrap().into_iter().map(|f| f.title).collect()
}

#[test]
fn a_plugin_answers_again_and_again() {
    let mut r = start("let n = 0; function search(q) { n++; return [{ title: q + n + language, subtitle: 5, open: 'https://x', copy: null }, 'plain', {}, null] }").unwrap();
    let all = r.ask("ä\"\n", PATIENCE, &nothing).unwrap();
    assert_eq!(all[0], Found { title: "ä\"\n1de".into(), subtitle: Some("5".into()), open: Some("https://x".into()), copy: None });
    assert_eq!(all[1].title, "plain");
    assert_eq!(all.len(), 3, "those without a title are left out");
    assert_eq!(titles(r.ask("b", PATIENCE, &nothing))[0], "b2de");
    assert_eq!(titles(ask("const search = async q => { await null; return [q] }", "later")), ["later"]);
    assert!(titles(ask("function search() {}", "")).is_empty());
}

#[test]
fn pages_come_only_through_pounce() {
    let mut r = start("function search(q) { const r = fetch(q); return [r.status + ':' + r.json().a] }").unwrap();
    let fetch = |url: &str| if url == "https://good/" { Ok(Page { status: 200, text: "{\"a\":\"ü\"}".into() }) } else { nothing(url) };
    assert_eq!(titles(r.ask("https://good/", PATIENCE, &fetch)), ["200:ü"]);
    assert!(matches!(r.ask("https://bad/", PATIENCE, &fetch), Err(Trouble::Failed(e)) if e.contains("not allowed")));
    assert_eq!(titles(r.ask("https://good/", PATIENCE, &fetch)), ["200:ü"], "still alive after a mistake");
    let many = "function search() { for (;;) fetch('https://good/') }";
    assert!(matches!(start(many).unwrap().ask("", PATIENCE, &fetch), Err(Trouble::Failed(e)) if e.contains("more than")));
}

#[test]
fn there_is_nothing_else_to_reach() {
    // everything there is that is not part of the language
    let code = "function search() { return ['require', 'process', 'std', 'os', 'XMLHttpRequest', 'WebSocket', 'Deno', 'ask', 'import.meta'].filter(n => n in globalThis) }";
    assert!(titles(ask(code, "")).is_empty());
    for way in ["import('os')", "import('file:///C:/Windows/win.ini')", "import('std')"] {
        assert!(matches!(ask(&format!("async function search() {{ await {way}; return ['in'] }}"), ""), Err(Trouble::Failed(_))), "{way}");
    }
}

#[test]
fn mistakes_and_greed_end_only_the_plugin() {
    assert!(matches!(start("function search( {").err(), Some(Trouble::Failed(_))));
    assert!(matches!(ask("let x = 1", ""), Err(Trouble::Failed(e)) if e.contains("no function search")));
    assert!(matches!(ask("function search() { return 5 }", ""), Err(Trouble::Failed(_))));
    assert!(ask("function search() { return search() }", "").is_err());
    assert!(ask("function search() { const a = []; for (;;) a.push('x'.repeat(1e6) + a.length) }", "").is_err());
    let t = Instant::now();
    assert!(ask("function search() { for (;;); }", "").is_err());
    assert!(t.elapsed() < PATIENCE);
    assert!(ask("function search() { return new Promise(() => {}) }", "").is_err());
}

#[test]
fn whoever_takes_too_long_is_ended() {
    let mut r = start("function search() { for (;;); }").unwrap();
    let t = Instant::now();
    assert_eq!(r.ask("", Duration::from_millis(200), &nothing), Err(Trouble::Slow));
    drop(r);
    assert!(t.elapsed() < Duration::from_secs(2));
}
