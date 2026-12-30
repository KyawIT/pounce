//! Times what a user notices: from a keypress until its results are on the screen. "pounce bench <file>" writes the times there.

use std::{fs, path::PathBuf, time::Instant};
use windows::Win32::Graphics::Dwm::DwmFlush;

/// Milliseconds between keypresses: fast typing.
pub const KEY_PAUSE: u32 = 90;
const TYPED: [&str; 9] = ["chrome", "visual studio", "settings", "bluetooth", "report 2026", "readme.md", "explorer", "e", "zzqxnotfound"];

pub enum Step {
    /// results of the last key are not there yet
    Wait,
    Clear,
    Type(char),
    Done,
}

pub struct Bench {
    file: PathBuf,
    pub ready: bool,
    keys: Vec<Option<(char, String)>>,
    at: usize,
    pressed: Option<(Instant, u64)>,
    /// (drawn after, on the screen after, what was typed), in ms
    times: Vec<(f64, f64, String)>,
}

impl Bench {
    pub fn new(file: PathBuf) -> Self {
        let keys = TYPED.iter().flat_map(|t| std::iter::once(None).chain(t.char_indices().map(|(i, c)| Some((c, t[..i + c.len_utf8()].to_string()))))).collect();
        Self { file, ready: false, keys, at: 0, pressed: None, times: vec![] }
    }

    /// `asked` is the number of the latest query.
    pub fn next(&mut self, asked: u64) -> Step {
        if !self.ready || self.pressed.as_ref().is_some_and(|(t, _)| t.elapsed().as_secs() < 5) {
            return Step::Wait;
        }
        let Some(key) = self.keys.get(self.at) else {
            self.write();
            return Step::Done;
        };
        self.at += 1;
        match key {
            None => Step::Clear,
            Some((c, _)) => {
                self.pressed = Some((Instant::now(), asked + 1));
                Step::Type(*c)
            }
        }
    }

    /// Something was drawn; `asked` as before.
    pub fn drawn(&mut self, asked: u64) {
        let Some((t, number)) = self.pressed else { return };
        if number != asked {
            return;
        }
        let drawn = t.elapsed();
        let _ = unsafe { DwmFlush() }; // until the picture is with the graphics card
        self.pressed = None;
        let typed = self.keys[self.at - 1].as_ref().map_or(String::new(), |k| k.1.clone());
        self.times.push((drawn.as_secs_f64() * 1000.0, t.elapsed().as_secs_f64() * 1000.0, typed));
    }

    fn write(&mut self) {
        let mut out = format!("{} keypresses\n", self.times.len());
        for (name, pick) in [("results drawn", 0), ("on the screen", 1)] {
            let value = |t: &(f64, f64, String)| if pick == 0 { t.0 } else { t.1 };
            self.times.sort_by(|a, b| value(a).total_cmp(&value(b)));
            let at = |p: f64| self.times.get(((self.times.len().max(1) - 1) as f64 * p).round() as usize).map_or(0.0, value);
            out += &format!("{name}: median {:.1} ms, 95% {:.1} ms, slowest {:.1} ms\n", at(0.5), at(0.95), at(1.0));
        }
        for (_, t, typed) in self.times.iter().rev().take(5) {
            out += &format!("  {t:.1} ms  \"{typed}\"\n");
        }
        let _ = fs::write(&self.file, out);
    }
}
