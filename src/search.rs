//! Finding names. Every word of the query must occur somewhere in the name; case does not matter.

use crate::{
    access::{Place, View},
    filter::{self, Filter, Ready},
    index::{Volume, fold},
};
use memchr::memmem;
use std::{
    collections::BinaryHeap,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};

/// Name bytes per unit of work. Small enough that the cores finish together.
const PIECE: usize = 1 << 20;

/// How well a name matches; lower is better.
const EXACT: u64 = 0;
const PREFIX: u64 = 1;
const WORD: u64 = 2;
const INSIDE: u64 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    /// position in the slice of volumes that was searched
    pub volume: usize,
    pub entry: u32,
}

#[derive(Debug, Default)]
pub struct Results {
    /// best first
    pub hits: Vec<Hit>,
    /// matches in all, including those not in `hits`
    pub total: usize,
}

struct Query<'a> {
    /// the whole query, folded, with single spaces
    full: &'a str,
    first: memmem::Finder<'a>,
    /// the longest word, which is likely the rarest: the scan looks for this one
    lead: memmem::Finder<'a>,
    others: Vec<memmem::Finder<'a>>,
}

/// The best `limit` matches in `volumes`, using up to `workers` threads. Each comes with what may be seen of it, refreshed.
/// Matches that may not be seen are not counted either. Without words, `filter` alone decides, and the newest come first.
pub fn search(volumes: &[(&Volume, &View)], query: &str, filter: &Filter, limit: usize, workers: usize) -> Results {
    let folded: String = query.chars().filter(|c| *c != '\0').map(fold).collect();
    let words: Vec<&str> = folded.split_whitespace().collect();
    let full = words.join(" ");
    let q = (0..words.len()).max_by_key(|&i| words[i].len()).map(|lead| Query {
        full: &full,
        first: memmem::Finder::new(words[0]),
        lead: memmem::Finder::new(words[lead]),
        others: words.iter().enumerate().filter(|(i, _)| *i != lead).map(|(_, w)| memmem::Finder::new(w)).collect(),
    });
    if q.is_none() && filter.is_empty() {
        return Results::default();
    }
    let now = filter::now();
    let filters: Vec<Option<Ready>> = volumes.iter().map(|(v, _)| filter.on(v)).collect();
    let filtering = !filter.is_empty();

    let pieces: Vec<(usize, u32, u32)> = volumes.iter().enumerate().filter(|(i, _)| filters[*i].is_some()).flat_map(|(i, (v, _))| split(v).into_iter().map(move |(a, b)| (i, a, b))).collect();
    let next = AtomicUsize::new(0);
    let work = || {
        let mut best = Best { heap: BinaryHeap::with_capacity(limit + 1), limit, total: 0 };
        while let Some(&(i, from, to)) = pieces.get(next.fetch_add(1, Ordering::Relaxed)) {
            let Some(f) = &filters[i] else { continue };
            match &q {
                Some(q) => scan(volumes[i], i, from, to, q, filtering.then_some(f), &mut best),
                None => newest(volumes[i], i, from, to, f, now, &mut best),
            }
        }
        best
    };
    let mut all = thread::scope(|s| {
        let helpers: Vec<_> = (1..workers.min(pieces.len())).map(|_| s.spawn(work)).collect();
        let mut all = work();
        for h in helpers {
            let b = h.join().expect("a search thread panicked");
            all.total += b.total;
            b.heap.into_iter().for_each(|k| all.push(k));
        }
        all
    });
    let total = all.total;
    let hits = std::mem::take(&mut all.heap).into_sorted_vec().into_iter().map(|k| Hit { volume: (k >> 32) as usize & 0xFF, entry: k as u32 }).collect();
    Results { hits, total }
}

/// The best keys seen so far, worst on top.
struct Best {
    heap: BinaryHeap<u64>,
    limit: usize,
    total: usize,
}

impl Best {
    fn push(&mut self, key: u64) {
        if self.heap.len() < self.limit {
            self.heap.push(key);
        } else if let Some(mut worst) = self.heap.peek_mut()
            && key < *worst
        {
            *worst = key;
        }
    }
}

/// Entry ranges of about `PIECE` bytes of names each.
fn split(v: &Volume) -> Vec<(u32, u32)> {
    let (n, bytes) = (v.len(), v.folded.len());
    let mut cuts: Vec<u32> = (0..bytes.div_ceil(PIECE)).map(|i| v.starts[..n].partition_point(|&s| (s as usize) < i * PIECE) as u32).collect();
    cuts.push(n as u32);
    cuts.dedup();
    cuts.windows(2).map(|w| (w[0], w[1])).collect()
}

fn scan((v, view): (&Volume, &View), volume: usize, from: u32, to: u32, q: &Query, filter: Option<&Ready>, best: &mut Best) {
    let end = v.starts[to as usize] as usize;
    let (mut e, mut pos) = (from as usize, v.starts[from as usize] as usize);
    while let Some(at) = q.lead.find(&v.folded[pos..end]) {
        let at = pos + at;
        e = entry_at(&v.starts, e, at);
        pos = v.starts[e + 1] as usize;
        let name = v.folded_name(e as u32);
        if q.others.iter().any(|w| w.find(name).is_none()) || filter.is_some_and(|f| !f.lets_through(e as u32)) {
            continue;
        }
        let Some(place) = view.inside(v, v.parent(e as u32)) else { continue };
        best.total += 1;
        best.push(key(v, volume, e as u32, name, place == Place::Junk, q));
    }
}

/// Everything that `f` lets through, by place and then by age.
fn newest((v, view): (&Volume, &View), volume: usize, from: u32, to: u32, f: &Ready, now: u32, best: &mut Best) {
    const OLDEST: u32 = (1 << 22) - 1; // minutes; from eight years on, age no longer counts
    for e in from.max(1)..to {
        if v.is_dead(e) || !f.lets_through(e) {
            continue;
        }
        let Some(place) = view.inside(v, v.parent(e)) else { continue };
        let age = now.saturating_sub(v.time(e)).min(OLDEST);
        best.total += 1;
        best.push((place as u64) << 62 | u64::from(age) << 40 | (volume as u64 & 0xFF) << 32 | u64::from(e));
    }
}

/// The entry that holds byte `at`, searching forward from entry `e`: usually it is very near, else it takes growing steps.
fn entry_at(starts: &[u32], e: usize, at: usize) -> usize {
    let at = at as u32;
    let (mut low, mut step) = (e, 1);
    while low + step < starts.len() && starts[low + step] <= at {
        low += step;
        step *= 2;
    }
    let high = (low + step).min(starts.len());
    low + starts[low..high].partition_point(|&s| s <= at) - 1
}

/// Sort key of a match, lower is better: outside junk folders, then how well it matches, then the shorter name.
/// Drive and entry number make up the rest, so equal matches always come in the same order.
fn key(v: &Volume, volume: usize, e: u32, name: &[u8], junk: bool, q: &Query) -> u64 {
    let rank = rank(v.name_bytes(e), name, q);
    let len = name.len().min(0xFFFF) as u64;
    u64::from(junk) << 60 | rank << 56 | len << 40 | (volume as u64 & 0xFF) << 32 | u64::from(e)
}

fn rank(text: &[u8], name: &[u8], q: &Query) -> u64 {
    let full = q.full.as_bytes();
    if let Some(rest) = name.strip_prefix(full) {
        // the whole name, or all but its extension
        return if rest.is_empty() || (rest[0] == b'.' && !rest[1..].contains(&b'.')) { EXACT } else { PREFIX };
    }
    let mut found = q.first.find_iter(name);
    if found.any(|at| at == 0 || starts_word(text, at)) { WORD } else { INSIDE }
}

/// Whether a word of the unfolded name `text` begins at `at`: after a separator, or a capital after a small letter.
fn starts_word(text: &[u8], at: usize) -> bool {
    let (before, here) = (text[at - 1], text[at]);
    (before.is_ascii() && !before.is_ascii_alphanumeric()) || (before.is_ascii_lowercase() && here.is_ascii_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(v: &[Volume], q: &str, limit: usize, workers: usize) -> Results {
        ask_for(v, q, &Filter::default(), limit, workers)
    }

    fn ask_for(v: &[Volume], q: &str, filter: &Filter, limit: usize, workers: usize) -> Results {
        let mut views: Vec<View> = v.iter().map(|_| View::new(None)).collect();
        views.iter_mut().zip(v).for_each(|(view, v)| view.refresh(v));
        search(&v.iter().zip(&views).collect::<Vec<_>>(), q, filter, limit, workers)
    }

    fn names(v: &[Volume], q: &str, limit: usize) -> Vec<String> {
        ask(v, q, limit, 4).hits.iter().map(|h| v[h.volume].name(h.entry).to_string()).collect()
    }

    #[test]
    fn better_matches_come_first() {
        let v = [
            Volume::of('C', &[(0, true, "WinSxS"), (1, false, "code.exe"), (0, false, "unicode.txt"), (0, false, "VisualStudioCode.lnk"), (0, false, "my code.txt")]),
            Volume::of('D', &[(0, false, "Code.exe"), (0, false, "codecs.dll"), (0, false, "other")]),
        ];
        assert_eq!(names(&v, "CODE", 9), ["Code.exe", "codecs.dll", "my code.txt", "VisualStudioCode.lnk", "unicode.txt", "code.exe"]);
        assert_eq!(names(&v, "code", 2), ["Code.exe", "codecs.dll"]);
        assert_eq!(ask(&v, "code", 2, 1).total, 6);
    }

    #[test]
    fn filters_narrow_and_alone_give_the_newest() {
        let mut v = [Volume::of('C', &[(0, true, "Windows"), (1, false, "new.txt"), (0, false, "old.txt"), (0, false, "newer.txt"), (0, false, "new.jpg")]), Volume::of('D', &[(0, false, "newest.txt")])];
        let now = filter::now();
        for (e, age) in [(2, 0), (3, 900), (4, 50), (5, 1)] {
            v[0].set_time(e, now - age);
        }
        v[1].set_time(1, now - 5);
        let txt = Filter { endings: vec!["txt".into()], ..Filter::default() };
        let got = |q: &str, f: &Filter| ask_for(&v, q, f, 9, 3).hits.iter().map(|h| v[h.volume].name(h.entry)).collect::<Vec<_>>();
        assert_eq!(got("", &txt), ["newest.txt", "newer.txt", "old.txt", "new.txt"], "those of Windows itself last");
        assert_eq!(got("new", &txt), ["new.txt", "newer.txt", "newest.txt"]);
        assert_eq!(got("new", &Filter { from: now - 10, ..txt.clone() }), ["new.txt", "newest.txt"]);
        assert_eq!(got("", &Filter { under: Some("D:".into()), ..txt }), ["newest.txt"]);
        assert_eq!(got("", &Filter::default()), [""; 0]);
    }

    #[test]
    fn every_word_must_match_in_any_order_and_within_one_name() {
        let v = [Volume::of('C', &[(0, false, "Report 2026 final.pdf"), (0, false, "report"), (0, false, "2026"), (0, false, "ÄRGER.txt")])];
        assert_eq!(names(&v, " 2026  report ", 9), ["Report 2026 final.pdf"]);
        assert_eq!(names(&v, "ärger", 9), ["ÄRGER.txt"]);
        assert_eq!(names(&v, "report\x002026", 9), [""; 0]);
        assert_eq!(names(&v, "  ", 9), [""; 0]);
        assert_eq!(names(&v, "nothing", 9), [""; 0]);
    }

    /// Against a plain, obviously right search, over enough names to need several pieces.
    #[test]
    fn agrees_with_a_simple_search() {
        let mut x = 1u32;
        let mut random = |n: u32| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 16) % n
        };
        let made: Vec<String> = (0..150_000).map(|_| (0..3 + random(20)).map(|_| b"abcdeABC. _1"[random(12) as usize] as char).collect()).collect();
        let files: Vec<(u32, bool, &str)> = made.iter().map(|n| (0, false, n.as_str())).collect();
        let v = [Volume::of('C', &files)];
        assert!(split(&v[0]).len() > 1);
        for q in ["a", "ab", "abc", "a b", "cab.", "dead", "bad a1 _", "zzz"] {
            let mut want: Vec<(u64, usize, usize)> = vec![];
            for (i, n) in made.iter().enumerate() {
                let l = n.to_lowercase();
                if !q.split(' ').all(|w| l.contains(w)) {
                    continue;
                }
                let first = q.split(' ').next().unwrap();
                let word = |at: usize| at == 0 || !n.as_bytes()[at - 1].is_ascii_alphanumeric() || (n.as_bytes()[at - 1].is_ascii_lowercase() && n.as_bytes()[at].is_ascii_uppercase());
                let rank = if l == *q || l.rsplit_once('.').is_some_and(|(stem, _)| stem == q) {
                    0
                } else if l.starts_with(q) {
                    1
                } else if l.match_indices(first).any(|(at, _)| word(at)) {
                    2
                } else {
                    3
                };
                want.push((rank, n.len(), i + 1));
            }
            want.sort();
            for workers in [1, 6] {
                let got = ask(&v, q, 50, workers);
                assert_eq!(got.total, want.len(), "{q}");
                assert_eq!(got.hits.iter().map(|h| h.entry as usize).collect::<Vec<_>>(), want.iter().take(50).map(|w| w.2).collect::<Vec<_>>(), "{q}");
            }
        }
    }
}
