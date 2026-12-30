//! Against the running index service, as an ordinary user:
//! cargo test --release --test live -- --ignored --nocapture

use pounce_index::{
    filter::{self, Filter, Which},
    pipe::{Client, Reply},
};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

fn connect() -> Client {
    let start = Instant::now();
    loop {
        if let Ok(mut c) = Client::connect()
            && c.ask("x", 1).unwrap().loading == 0
        {
            return c;
        }
        assert!(start.elapsed() < Duration::from_secs(60), "the service does not get ready");
        thread::sleep(Duration::from_millis(100));
    }
}

struct Check {
    client: Client,
    query: String,
    slowest: Duration,
}

impl Check {
    /// Waits until exactly these files are found.
    fn until(&mut self, what: &str, want: &[&Path]) {
        let mut want: Vec<_> = want.iter().map(|p| p.to_str().unwrap().to_string()).collect();
        want.sort();
        self.wait(what, |r| {
            let mut got: Vec<_> = r.items.iter().map(|(_, p)| p.clone()).collect();
            got.sort();
            got == want
        });
    }

    fn wait(&mut self, what: &str, good: impl Fn(&Reply) -> bool) {
        let start = Instant::now();
        loop {
            let r = self.client.ask(&self.query, 200).unwrap();
            if good(&r) {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "{what}: still {r:?}");
            thread::sleep(Duration::from_millis(5));
        }
        self.slowest = self.slowest.max(start.elapsed());
        println!("  {:>5} ms  {what}", start.elapsed().as_millis());
    }
}

fn icacls(folder: &Path, args: &[&str]) {
    assert!(Command::new("icacls").arg(folder).args(args).output().unwrap().status.success());
}

fn changes_show_up(base: PathBuf) {
    let id = format!("pnc{}{}", std::process::id(), base.to_str().unwrap().chars().next().unwrap());
    let dir = base.join(format!("test-{}", id.to_uppercase().replace("PNC", "pounce")));
    let mut c = Check { client: connect(), query: id.clone(), slowest: Duration::ZERO };
    fs::create_dir_all(&dir).unwrap();
    let at = |p: &str| dir.join(p.replace('#', &id));

    fs::write(at("# one.txt"), "").unwrap();
    c.until("new file", &[&at("# one.txt")]);
    fs::hard_link(at("# one.txt"), at("# link.txt")).unwrap();
    c.until("hard link", &[&at("# one.txt"), &at("# link.txt")]);
    fs::remove_file(at("# one.txt")).unwrap();
    c.until("first name removed", &[&at("# link.txt")]);
    fs::rename(at("# link.txt"), at("# Ünï.txt")).unwrap();
    c.until("renamed file", &[&at("# Ünï.txt")]);
    fs::create_dir_all(at("a/b/c")).unwrap();
    fs::rename(at("# Ünï.txt"), at("a/b/c/#")).unwrap();
    c.until("moved into new folders", &[&at("a\\b\\c\\#")]);
    fs::rename(at("a/b"), at("moved")).unwrap();
    c.until("folder above moved", &[&at("moved\\c\\#")]);
    icacls(&at("moved"), &["/deny", "*S-1-1-0:(RD)"]);
    c.until("folder above closed to me", &[]);
    icacls(&at("moved"), &["/remove:d", "*S-1-1-0"]);
    c.until("and opened again", &[&at("moved\\c\\#")]);
    for i in 0..3000 {
        fs::write(at(&format!("moved/# {i}")), "").unwrap();
    }
    c.wait("3000 more files", |r| r.total == 3001);
    fs::remove_dir_all(&dir).unwrap();
    c.until("all deleted", &[]);
    println!("{}: slowest change took {} ms to show", base.display(), c.slowest.as_millis());
}

#[test]
#[ignore = "needs the running service"]
fn changes_show_up_on_the_system_drive() {
    changes_show_up(fs::canonicalize(env::temp_dir()).unwrap().to_str().unwrap().trim_start_matches(r"\\?\").into());
}

#[test]
#[ignore = "needs the running service"]
fn changes_show_up_on_the_project_drive() {
    changes_show_up(env!("CARGO_TARGET_TMPDIR").replace('/', "\\").into());
}

#[test]
#[ignore = "needs the running service"]
fn nothing_hidden_is_shown() {
    let mut c = connect();
    let mut folders = std::collections::HashSet::new();
    let words = "sam security system software default ntuser evtx pf etl log dat config private key vault credential token cookie history e a s $r desktop.ini";
    for q in words.split(' ') {
        for (_, p) in c.ask(q, 200).unwrap().items {
            folders.insert(Path::new(&p).parent().unwrap().to_path_buf());
        }
    }
    let closed: Vec<_> = folders.iter().filter(|f| fs::read_dir(f).is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied)).collect();
    println!("results came from {} folders, {} of them closed to me", folders.len(), closed.len());
    assert!(closed.is_empty(), "{closed:?}");
    // known to exist, and closed to anyone but administrators
    assert!(c.ask("sam.log1", 200).unwrap().items.iter().all(|(_, p)| !p.to_lowercase().contains(r"system32\config\")));
}

#[test]
#[ignore = "needs the running service"]
fn what_i_can_browse_to_is_found() {
    let mut c = connect();
    let (mut todo, mut names) = (vec![PathBuf::from(r"C:\Windows\System32"), PathBuf::from(r"C:\Program Files"), PathBuf::from(env!("CARGO_MANIFEST_DIR").replace('/', "\\")).join("src")], vec![]);
    while let Some(d) = todo.pop() {
        for item in fs::read_dir(&d).into_iter().flatten().flatten() {
            if item.file_type().unwrap().is_dir() {
                todo.push(item.path());
            }
            names.push(item.path());
        }
    }
    let (mut looked, mut crowded) = (0, 0);
    for p in names.iter().step_by((names.len() / 1500).max(1)) {
        let r = c.ask(p.file_name().unwrap().to_str().unwrap(), 200).unwrap();
        if r.items.iter().any(|(_, x)| Path::new(x) == p) {
            looked += 1;
        } else {
            assert!(r.total > 200, "not found: {}", p.display());
            crowded += 1;
        }
    }
    println!("{looked} of {} sampled items found; {crowded} more have over 200 matches of equal rank", looked + crowded);
}

#[test]
#[ignore = "needs the running service"]
fn filters_work_and_follow_changes() {
    let mut c = connect();
    let temp = fs::canonicalize(env::temp_dir()).unwrap().to_str().unwrap().trim_start_matches(r"\\?\").to_string();
    let dir = PathBuf::from(temp).join(format!("test-pounce-filters-{}", std::process::id()));
    fs::create_dir_all(dir.join("sub")).unwrap();
    for f in ["old.pdf", "new.pdf", "note.txt", r"sub\deep.PDF"] {
        fs::write(dir.join(f), "x").unwrap();
    }
    let ago = |days: u64| std::time::SystemTime::now() - Duration::from_secs(days * 86_400);
    let date = |f: &str, days| fs::File::options().write(true).open(dir.join(f)).unwrap().set_modified(ago(days)).unwrap();
    date("old.pdf", 40);
    date(r"sub\deep.PDF", 2);
    let here = Filter { under: Some(dir.to_str().unwrap().into()), ..Filter::default() };
    let pdf = Filter { endings: vec!["pdf".into()], ..here.clone() };
    let week = Filter { from: filter::now() - 7 * 1440, ..pdf.clone() };
    let mut until = |what: &str, query: &str, f: &Filter, want: &[&str]| {
        let start = Instant::now();
        loop {
            let got: Vec<String> = c.ask_for(query, f, 200).unwrap().items.into_iter().map(|(_, p)| p).collect();
            if got == want.iter().map(|w| dir.join(w).to_str().unwrap().to_string()).collect::<Vec<_>>() {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "{what}: still {got:?}");
            thread::sleep(Duration::from_millis(5));
        }
        println!("  {:>5} ms  {what}", start.elapsed().as_millis());
    };
    until("by kind, newest first", "", &pdf, &["new.pdf", r"sub\deep.PDF", "old.pdf"]);
    until("by time", "", &week, &["new.pdf", r"sub\deep.PDF"]);
    until("with a word", "deep", &pdf, &[r"sub\deep.PDF"]);
    until("folders", "", &Filter { which: Which::Folders, ..here }, &["sub"]);
    fs::write(dir.join("old.pdf"), "written again").unwrap();
    until("writing makes it new", "old", &week, &["old.pdf"]);
    fs::remove_dir_all(&dir).unwrap();
    until("all deleted", "", &pdf, &[]);

    // how long the hard ones take: without words every name is looked at
    let home = env::var("USERPROFILE").unwrap();
    let all = Filter::default();
    let slow = [
        ("images", "", Filter { endings: "jpg,jpeg,png,gif,webp,bmp,tif,tiff,heic,svg,ico,psd".split(',').map(String::from).collect(), ..all.clone() }),
        ("changed in a year", "", Filter { from: filter::now() - 365 * 1440, ..all.clone() }),
        ("below home", "", Filter { under: Some(home.clone()), ..all.clone() }),
        ("files with e below home", "e", Filter { which: Which::Files, under: Some(home), ..all }),
    ];
    for (what, query, f) in slow {
        let mut times: Vec<f64> = (0..20)
            .map(|_| {
                thread::sleep(Duration::from_millis(30));
                let t = Instant::now();
                c.ask_for(query, &f, 200).unwrap();
                t.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        times.sort_by(f64::total_cmp);
        println!("{what}: median {:.1} ms, slowest {:.1} ms", times[10], times[19]);
    }
}
