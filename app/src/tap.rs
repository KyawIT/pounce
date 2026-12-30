//! Recognises Ctrl pressed and released twice, quickly and with nothing in between.

use std::time::{Duration, Instant};

/// Longest press that still is a tap, and longest pause between the two.
const PRESS: Duration = Duration::from_millis(250);
const PAUSE: Duration = Duration::from_millis(300);

pub enum Key {
    CtrlDown,
    CtrlUp,
    /// any other key, or a mouse button or wheel
    Other,
}

#[derive(Default)]
pub struct DoubleTap(State);

#[derive(Default)]
enum State {
    #[default]
    Idle,
    FirstDown(Instant),
    FirstUp(Instant),
    SecondDown(Instant),
    /// Ctrl is held for something else
    Spoiled,
}

impl DoubleTap {
    /// True when `key` completes the double tap: on release, so that a tap followed by Ctrl+C is none.
    pub fn feed(&mut self, key: Key, now: Instant) -> bool {
        let quick = |since: Instant, most| now.duration_since(since) <= most;
        let (next, done) = match (key, &self.0) {
            // a held key repeats its press
            (Key::CtrlDown, State::FirstDown(t)) => (State::FirstDown(*t), false),
            (Key::CtrlDown, State::SecondDown(t)) => (State::SecondDown(*t), false),
            (Key::CtrlDown, State::Spoiled) => (State::Spoiled, false),
            (Key::CtrlDown, State::FirstUp(t)) if quick(*t, PAUSE) => (State::SecondDown(now), false),
            (Key::CtrlDown, _) => (State::FirstDown(now), false),
            (Key::CtrlUp, State::FirstDown(t)) if quick(*t, PRESS) => (State::FirstUp(now), false),
            (Key::CtrlUp, State::SecondDown(t)) if quick(*t, PRESS) => (State::Idle, true),
            (Key::CtrlUp, _) => (State::Idle, false),
            (Key::Other, State::FirstDown(_) | State::SecondDown(_) | State::Spoiled) => (State::Spoiled, false),
            (Key::Other, _) => (State::Idle, false),
        };
        self.0 = next;
        done
    }

    /// Whether a first tap is under way, so that mouse buttons matter.
    pub fn is_waiting(&self) -> bool {
        !matches!(self.0, State::Idle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// d/u: Ctrl down/up, x: anything else; numbers are pauses in ms
    fn taps(script: &str) -> usize {
        let (mut t, mut now, mut found) = (DoubleTap::default(), Instant::now(), 0);
        for s in script.split(' ') {
            let key = match s {
                "d" => Key::CtrlDown,
                "u" => Key::CtrlUp,
                "x" => Key::Other,
                ms => {
                    now += Duration::from_millis(ms.parse().unwrap());
                    continue;
                }
            };
            found += usize::from(t.feed(key, now));
        }
        found
    }

    #[test]
    fn only_two_quick_clean_taps_count() {
        assert_eq!(taps("d 80 u 120 d 80 u"), 1);
        assert_eq!(taps("d 30 d 30 d 30 u 120 d 30 d 30 u"), 1, "with key repeat");
        assert_eq!(taps("d 80 u 100 d 80 u 100 d 80 u"), 1, "three taps are not two double taps");
        assert_eq!(taps("d 80 u 100 d 80 u 100 d 80 u 100 d 80 u"), 2);
        assert_eq!(taps("d 80 u 400 d 80 u"), 0, "too slow");
        assert_eq!(taps("d 400 u 100 d 80 u"), 0, "held");
        assert_eq!(taps("d x u 50 d x u"), 0, "Ctrl+C, Ctrl+V");
        assert_eq!(taps("d x d d u 50 d 50 u"), 0, "still held after another key");
        assert_eq!(taps("d 50 u 50 d x u"), 0, "tap, then Ctrl+C");
        assert_eq!(taps("d 50 u x 50 d 50 u"), 0, "typing in between");
        assert_eq!(taps("d 50 u 50 x d 50 u 50 d 50 u"), 1);
    }
}
