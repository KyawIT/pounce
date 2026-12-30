//! Times searches in the real index as they are typed; prints numbers only.
use pounce_content::store::{Store, folder};
use pounce_index::filter::Filter;
use std::time::{Duration, Instant};
fn main() {
    let mut s = Store::open(&folder()).expect("no index");
    println!("{} files, left {:?}, complete {:?}", s.count().unwrap(), s.fact("left"), s.fact("complete"));
    let mut all = vec![];
    for round in ["first", "again"] {
        let mut times: Vec<(f64, usize, String)> = vec![];
        for q in ["rechnung", "import", "function return", "the and", "die der das", "microsoft windows", "schule deutsch", "error", "zzqxnotfound", "public static void"] {
            for (i, c) in q.char_indices() {
                let q = &q[..i + c.len_utf8()];
                let t = Instant::now();
                let n = s.find(q, &Filter::default(), 5, t + Duration::from_secs(2)).unwrap().len();
                times.push((t.elapsed().as_secs_f64() * 1000.0, n, q.into()));
            }
        }
        times.sort_by(|a, b| a.0.total_cmp(&b.0));
        println!("{round}: median {:.1} ms, 95% {:.1} ms, slowest {:.1} ms", times[times.len() / 2].0, times[times.len() * 95 / 100].0, times[times.len() - 1].0);
        all = times;
    }
    for (t, n, q) in all.iter().rev().take(4) {
        println!("  {t:.1} ms \"{q}\" ({n})");
    }
    let f = Filter { endings: vec!["pdf".into()], ..Filter::default() };
    let t = Instant::now();
    let n = s.find("der", &f, 100, t + Duration::from_secs(2)).unwrap().len();
    println!("PDF with \"der\": {n} in {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
}
