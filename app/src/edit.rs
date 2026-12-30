//! The text being typed, with a caret and a selection. Positions are byte offsets at character boundaries.

/// Longest text, in characters. No search needs more.
const MOST: usize = 200;

#[derive(Default)]
pub struct Edit {
    text: String,
    caret: usize,
    /// the other end of the selection; equal to `caret` when nothing is selected
    anchor: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum To {
    Left,
    Right,
    WordLeft,
    WordRight,
    Start,
    End,
}

impl Edit {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    pub fn selection(&self) -> std::ops::Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    pub fn selected(&self) -> &str {
        &self.text[self.selection()]
    }

    /// Replaces the selection. Line breaks and the like become spaces.
    pub fn insert(&mut self, s: &str) {
        let at = self.selection();
        let room = MOST.saturating_sub(self.text.chars().count() - self.selected().chars().count());
        let clean: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).take(room).collect();
        self.text.replace_range(at.clone(), &clean);
        self.caret = at.start + clean.len();
        self.anchor = self.caret;
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.text.len();
    }

    /// Deletes the selection, or else what lies between the caret and `to`.
    pub fn delete(&mut self, to: To) {
        if self.selection().is_empty() {
            self.caret = self.target(to);
        }
        self.insert("");
    }

    pub fn go(&mut self, to: To, select: bool) {
        let s = self.selection();
        self.caret = match to {
            To::Left if !select && !s.is_empty() => s.start,
            To::Right if !select && !s.is_empty() => s.end,
            _ => self.target(to),
        };
        if !select {
            self.anchor = self.caret;
        }
    }

    /// Moves the caret to the character boundary at or before `at`.
    pub fn place(&mut self, at: usize, select: bool) {
        self.caret = self.text.floor_char_boundary(at);
        if !select {
            self.anchor = self.caret;
        }
    }

    fn target(&self, to: To) -> usize {
        let (before, after) = self.text.split_at(self.caret);
        match to {
            To::Left => before.char_indices().next_back().map_or(0, |(i, _)| i),
            To::Right => self.caret + after.chars().next().map_or(0, char::len_utf8),
            To::WordLeft => before.trim_end().rfind(' ').map_or(0, |i| i + 1),
            To::WordRight => {
                let word = after.find(' ').unwrap_or(after.len());
                self.caret + word + (after[word..].len() - after[word..].trim_start().len())
            }
            To::Start => 0,
            To::End => self.text.len(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> Edit {
        let mut e = Edit::default();
        e.insert(text);
        e
    }

    #[test]
    fn typing_moving_and_deleting() {
        let mut e = at("größe x");
        e.go(To::WordLeft, false);
        e.go(To::Left, false);
        e.delete(To::Left);
        assert_eq!((e.text(), e.caret()), ("größ x", "größ".len()));
        e.delete(To::WordLeft);
        assert_eq!((e.text(), e.caret()), (" x", 0));
        e.delete(To::Left);
        e.delete(To::Right);
        assert_eq!(e.text(), "x");
        e.go(To::End, false);
        e.delete(To::Right);
        assert_eq!(e.text(), "x");
    }

    #[test]
    fn selecting() {
        let mut e = at("one two three");
        e.go(To::Start, false);
        e.go(To::WordRight, false);
        e.go(To::WordRight, true);
        assert_eq!(e.selected(), "two ");
        e.insert("2\n");
        assert_eq!((e.text(), e.selected()), ("one 2 three", ""));
        e.select_all();
        e.go(To::Left, false);
        assert_eq!(e.caret(), 0, "to the edge of the selection, not beyond");
        e.place(5, true);
        assert_eq!(e.selected(), "one 2");
        e.select_all();
        e.delete(To::Left);
        assert_eq!(e.text(), "");
    }

    #[test]
    fn text_is_limited() {
        assert_eq!(at(&"ä".repeat(500)).text().chars().count(), MOST);
    }
}
