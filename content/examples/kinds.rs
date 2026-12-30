//! Reads files listed on stdin and prints how that went for each ending, without any of their names or text.
use pounce_content::text::{How, Reader, how};
use std::{collections::BTreeMap, io, time::Instant};
fn main() {
    let mut r = Reader::default();
    let mut all: BTreeMap<&str, (u32, u32, u32, f64, f64)> = BTreeMap::new();
    for path in io::stdin().lines().map_while(Result::ok) {
        let Some(h) = how(path.rsplit(['/', '\\']).next().unwrap()) else { continue };
        let t = Instant::now();
        let text = r.read(&path.replace('/', "\\"), h);
        let s = t.elapsed().as_secs_f64();
        let e = all.entry(if let How::Document(d) = h { d } else { "plain" }).or_default();
        match text {
            Ok(t) if t.chars().filter(|c| c.is_alphanumeric()).count() > 10 => e.0 += 1,
            Ok(_) => e.1 += 1,
            Err(_) => e.2 += 1,
        }
        e.3 += s;
        e.4 = e.4.max(s);
    }
    for (k, (ok, empty, failed, sum, max)) in all {
        println!("{k}: text {ok}, none {empty}, unreadable {failed}, {:.0} ms each, slowest {:.0} ms", sum * 1000.0 / f64::from(ok + empty + failed), max * 1000.0);
    }
}
