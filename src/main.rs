//! Step 1 of Pounce: does file name search on this PC meet the 45 ms target? Only reads; writes nothing to any drive.

use pounce_index::{
    access::View,
    filter::Filter,
    index::{Volume, fold},
    pipe::Client,
    search::search,
    volume::ntfs_drives,
};
use std::{
    collections::HashMap,
    env, fs,
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    thread,
    time::{Duration, Instant},
};

const TARGET: Duration = Duration::from_millis(45);
const SHOWN: usize = 20;
/// Pause between keypresses in the benchmark: fast typing, long enough for the cores to go idle as they would in real use.
const KEY_PAUSE: Duration = Duration::from_millis(60);
const USAGE: &str = "\
Usage: pounce-index <command> [--drives C,D]

  ask [query]      search through the running index service; needs no administrator
  bench            time a search after every keypress of typical queries
  bench --service  the same through the running index service
  search [query]   search once, or keep asking when no query is given
  verify <folder>  check that everything in a folder is in the index

All but \"ask\" and \"bench --service\" read the drives themselves, which needs a terminal opened with \"Run as administrator\".";

/// What people type. The last one matches nothing.
const TYPED: [&str; 12] = ["chrome", "visual studio", "settings", "report 2026", "readme.md", "config.json", "notepad", "setup.exe", "photo", "index", "e", "zzqxnotfound"];

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(2),
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// False when the target was missed or files were missing.
fn run() -> Result<bool, String> {
    let (mut drives, mut args) = (None, vec![]);
    let mut given = env::args().skip(1);
    while let Some(a) = given.next() {
        if a == "--drives" {
            let list = given.next().ok_or(USAGE)?;
            let letters: Option<Vec<char>> = list.split(',').map(|d| d.trim().trim_end_matches(':')).map(|d| d.parse::<char>().ok().filter(char::is_ascii_alphabetic).map(|c| c.to_ascii_uppercase())).collect();
            drives = Some(letters.ok_or(USAGE)?);
        } else {
            args.push(a);
        }
    }
    let workers = thread::available_parallelism().map_or(4, |n| n.get());
    let load = || load(drives.unwrap_or_else(ntfs_drives), workers);
    match args.first().map(String::as_str) {
        Some("bench") if args.len() == 1 => bench(&mut Source::local(load()?, workers)),
        Some("bench") if args[1..] == ["--service"] => bench(&mut Source::service()?),
        Some("search") => {
            let mut s = Source::local(load()?, workers);
            prompt(&mut s, &args[1..].join(" "))
        }
        Some("ask") => prompt(&mut Source::service()?, &args[1..].join(" ")),
        Some("verify") if args.len() == 2 => verify(&load()?, Path::new(&args[1])),
        _ => Err(USAGE.into()),
    }
}

fn load(drives: Vec<char>, workers: usize) -> Result<Vec<Volume>, String> {
    if drives.is_empty() {
        return Err("No NTFS drives found.".into());
    }
    let mut volumes = vec![];
    for d in drives {
        let t = Instant::now();
        let v = Volume::read(d, workers)?;
        println!("{d}: {} names indexed in {:.2} s, {} MB of memory", v.len(), t.elapsed().as_secs_f64(), v.memory() >> 20);
        volumes.push(v);
    }
    Ok(volumes)
}

/// Where answers come from.
enum Source {
    Local { volumes: Vec<Volume>, views: Vec<View>, workers: usize },
    Service(Client),
}

/// Matches in all, and the paths of the best.
type Answer = (usize, Vec<String>);

impl Source {
    fn local(volumes: Vec<Volume>, workers: usize) -> Self {
        let mut views: Vec<View> = volumes.iter().map(|_| View::new(None)).collect();
        for (view, v) in views.iter_mut().zip(&volumes) {
            view.refresh(v);
        }
        Self::Local { volumes, views, workers }
    }

    fn service() -> Result<Self, String> {
        Client::connect().map(Self::Service).map_err(|e| format!("The index service does not answer: {e}"))
    }

    /// What one keypress costs: the search, and the paths of the results on screen.
    fn timed(&mut self, query: &str) -> Result<(Duration, Answer), String> {
        let t = Instant::now();
        let answer = match self {
            Self::Local { volumes, views, workers } => {
                let all: Vec<_> = volumes.iter().zip(&*views).collect();
                let r = search(&all, query, &Filter::default(), SHOWN, *workers);
                (r.total, r.hits.iter().map(|h| volumes[h.volume].path(h.entry)).collect())
            }
            Self::Service(c) => {
                let r = c.ask(query, SHOWN as u16).map_err(|e| format!("The index service failed to answer: {e}"))?;
                (r.total as usize, r.items.into_iter().map(|(_, p)| p).collect())
            }
        };
        Ok((t.elapsed(), answer))
    }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// Searches once, or keeps asking when there is no query.
fn prompt(s: &mut Source, query: &str) -> Result<bool, String> {
    if !query.is_empty() {
        show(s, query)?;
        return Ok(true);
    }
    loop {
        print!("\n> ");
        io::stdout().flush().map_err(|e| e.to_string())?;
        let mut line = String::new();
        if io::stdin().lock().read_line(&mut line).map_err(|e| e.to_string())? == 0 || line.trim().is_empty() {
            return Ok(true);
        }
        show(s, line.trim())?;
    }
}

fn show(s: &mut Source, query: &str) -> Result<(), String> {
    let (took, (total, paths)) = s.timed(query)?;
    for p in &paths {
        println!("{p}");
    }
    println!("{total} matches in {:.2} ms", ms(took));
    Ok(())
}

fn bench(s: &mut Source) -> Result<bool, String> {
    // names from the drives themselves, so that not every query is a guess; their text is not printed
    let sampled: Vec<String> = match s {
        Source::Local { volumes, .. } => volumes.iter().flat_map(|v| (1..=6).map(move |i| v.name((v.len() * i / 7) as u32).chars().take(10).collect())).collect(),
        Source::Service(_) => vec![],
    };
    let queries: Vec<(&str, String)> = TYPED.iter().map(|q| (*q, format!("\"{q}\""))).chain(sampled.iter().map(|q| (q.as_str(), "a name from the drive".to_string()))).collect();

    let mut keys: Vec<(Duration, usize, String)> = vec![];
    for (q, label) in &queries {
        for n in 1..=q.chars().count() {
            thread::sleep(KEY_PAUSE);
            let typed: String = q.chars().take(n).collect();
            let (took, (total, _)) = s.timed(&typed)?;
            keys.push((took, total, format!("key {n} of {label}")));
        }
    }
    keys.sort_by_key(|k| std::cmp::Reverse(k.0));
    let at = |p: f64| keys[((keys.len() - 1) as f64 * (1.0 - p)).round() as usize].0;
    println!("\n{} keypresses", keys.len());
    println!("  median  {:>7.2} ms", ms(at(0.5)));
    println!("  95%     {:>7.2} ms", ms(at(0.95)));
    println!("  slowest {:>7.2} ms", ms(at(1.0)));
    println!("Slowest keypresses:");
    for (took, total, label) in keys.iter().take(5) {
        println!("  {:>7.2} ms  {total:>8} matches  {label}", ms(*took));
    }
    let met = at(1.0) <= TARGET;
    println!(
        "\nTarget of {} ms: {}. The slowest search leaves {:.1} ms for the shortcut, the window and drawing.",
        TARGET.as_millis(),
        if met { "MET by search alone" } else { "MISSED" },
        ms(TARGET.saturating_sub(at(1.0)))
    );
    Ok(met)
}

/// Walks a folder through Windows and looks every item up in the index.
fn verify(volumes: &[Volume], folder: &Path) -> Result<bool, String> {
    let full = std::path::absolute(folder).map_err(|e| e.to_string())?;
    let text = full.to_str().ok_or("The folder name is not valid Unicode.")?;
    let (drive, rest) = text.split_once(':').ok_or("Give a folder on a local drive.")?;
    let v = volumes.iter().find(|v| drive.eq_ignore_ascii_case(&v.drive.to_string())).ok_or("That drive is not in the index.")?;
    let folded = |s: &str| s.chars().map(fold).collect::<String>().into_bytes();
    let children: HashMap<(u32, &[u8]), u32> = (1..v.len() as u32).filter(|e| !v.is_dead(*e)).map(|e| ((v.parent(e), v.folded_name(e)), e)).collect();
    let mut at = 0;
    for part in rest.split('\\').filter(|p| !p.is_empty()) {
        at = *children.get(&(at, &folded(part)[..])).ok_or("The folder itself is not in the index.")?;
    }
    let (mut todo, mut checked, mut unreadable, mut missing): (Vec<(PathBuf, u32)>, usize, usize, Vec<PathBuf>) = (vec![(full.clone(), at)], 0, 0, vec![]);
    while let Some((dir, entry)) = todo.pop() {
        let Ok(list) = fs::read_dir(&dir) else {
            unreadable += 1;
            continue;
        };
        for item in list.flatten() {
            checked += 1;
            match children.get(&(entry, &folded(&item.file_name().to_string_lossy())[..])) {
                None => missing.push(item.path()),
                // a junction or link is listed but leads elsewhere
                Some(&e) if item.file_type().is_ok_and(|t| t.is_dir()) => todo.push((item.path(), e)),
                Some(_) => {}
            }
        }
    }
    println!("\n{checked} items checked in {}: {} missing from the index, {unreadable} folders could not be opened", full.display(), missing.len());
    for m in missing.iter().take(10) {
        println!("  missing: {}", m.display());
    }
    Ok(missing.is_empty())
}
