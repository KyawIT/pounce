//! Where items are in the window, as a list or as a grid, and how the arrow keys go through them.

use crate::draw::{INPUT, PAD, ROW, TILE, WIDTH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    List,
    Grid,
}

#[derive(Clone, Copy)]
pub enum Move {
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
}

impl Shape {
    pub fn columns(self) -> usize {
        if self == Self::Grid { 6 } else { 1 }
    }

    /// Lines that fit in the window.
    pub fn lines(self) -> usize {
        if self == Self::Grid { 5 } else { 8 }
    }

    /// Items that fit in the window.
    pub fn shown(self) -> usize {
        self.columns() * self.lines()
    }

    pub fn line_height(self) -> f32 {
        if self == Self::Grid { TILE } else { ROW }
    }

    pub fn item_width(self) -> f32 {
        (WIDTH - 2.0 * PAD) / self.columns() as f32
    }

    /// Top left corner of the `i`th item on show.
    pub fn corner(self, i: usize) -> (f32, f32) {
        (PAD + (i % self.columns()) as f32 * self.item_width(), INPUT + PAD + (i / self.columns()) as f32 * self.line_height())
    }

    /// Which of the items on show is at this point, if there are that many.
    pub fn hit(self, x: f32, y: f32) -> Option<usize> {
        let (column, line) = ((x - PAD) / self.item_width(), (y - INPUT - PAD) / self.line_height());
        let inside = column >= 0.0 && line >= 0.0 && column < self.columns() as f32 && line < self.lines() as f32;
        inside.then(|| line as usize * self.columns() + column as usize)
    }

    /// The item to select instead of `at`, of `all`.
    pub fn step(self, at: usize, to: Move, all: usize) -> usize {
        let (last, columns) = (all.saturating_sub(1), self.columns());
        let down = |lines: usize| {
            // the last line may be shorter; in it, stay
            if at / columns == last / columns { at } else { (at + lines * columns).min(last) }
        };
        let up = |lines: usize| if at >= lines * columns { at - lines * columns } else { at % columns };
        match to {
            Move::Up => up(1),
            Move::Down => down(1),
            Move::Left => at.saturating_sub(1),
            Move::Right => (at + 1).min(last),
            Move::PageUp => up(self.lines()),
            Move::PageDown => down(self.lines()),
        }
    }

    /// The first item on show, moved from `top` as little as it takes to show `selected`.
    pub fn follow(self, top: usize, selected: usize) -> usize {
        let line = selected / self.columns();
        (top / self.columns()).clamp((line + 1).saturating_sub(self.lines()), line) * self.columns()
    }

    /// (first item on show, selected item) after scrolling down by `lines`.
    pub fn scroll(self, top: usize, selected: usize, lines: i64, all: usize) -> (usize, usize) {
        let columns = self.columns();
        let most = all.div_ceil(columns).saturating_sub(self.lines());
        let line = ((top / columns) as i64 + lines).clamp(0, most as i64) as usize;
        let selected_line = (selected / columns).clamp(line, line + self.lines() - 1);
        (line * columns, (selected_line * columns + selected % columns).min(all.saturating_sub(1)))
    }

    /// Share of the items above the window and share on show; None when all fit.
    pub fn scroll_bar(self, top: usize, all: usize) -> Option<(f32, f32)> {
        let lines = all.div_ceil(self.columns()) as f32;
        (all > self.shown()).then(|| ((top / self.columns()) as f32 / lines, self.lines() as f32 / lines))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_go_through_the_grid() {
        let g = |at, to| Shape::Grid.step(at, to, 40); // the last line has 4
        assert_eq!([g(0, Move::Up), g(0, Move::Left), g(8, Move::Up), g(8, Move::Left)], [0, 0, 2, 7]);
        assert_eq!([g(8, Move::Down), g(35, Move::Down), g(37, Move::Down), g(39, Move::Right)], [14, 39, 37, 39]);
        assert_eq!([g(5, Move::PageDown), g(20, Move::PageDown), g(20, Move::PageUp), g(39, Move::PageUp)], [35, 39, 2, 9]);
        assert_eq!(Shape::Grid.step(0, Move::Down, 0), 0);
        let l = |at, to| Shape::List.step(at, to, 10);
        assert_eq!([l(0, Move::Down), l(9, Move::Down), l(3, Move::PageDown), l(3, Move::PageUp)], [1, 9, 9, 0]);
    }

    #[test]
    fn the_selection_stays_in_sight() {
        assert_eq!(Shape::Grid.follow(0, 29), 0);
        assert_eq!(Shape::Grid.follow(0, 30), 6);
        assert_eq!(Shape::Grid.follow(12, 7), 6);
        assert_eq!(Shape::List.follow(0, 8), 1);
        assert_eq!(Shape::Grid.scroll(0, 2, 1, 40), (6, 8));
        assert_eq!(Shape::Grid.scroll(0, 2, 9, 40), (12, 14));
        assert_eq!(Shape::Grid.scroll(12, 39, -9, 40), (0, 27));
        assert_eq!(Shape::List.scroll(0, 0, 1, 3), (0, 0));
        assert_eq!(Shape::Grid.scroll(0, 0, 1, 0), (0, 0));
    }

    #[test]
    fn every_item_is_hit_where_it_is_drawn() {
        for s in [Shape::List, Shape::Grid] {
            for i in 0..s.shown() {
                let (x, y) = s.corner(i);
                assert_eq!(s.hit(x + s.item_width() / 2.0, y + s.line_height() / 2.0), Some(i));
            }
            assert_eq!(s.hit(100.0, INPUT), None);
            assert_eq!(s.hit(1.0, 200.0), None);
            assert_eq!(s.hit(100.0, 5000.0), None);
        }
    }

    #[test]
    fn a_scroll_bar_only_when_needed() {
        assert_eq!(Shape::Grid.scroll_bar(0, 30), None);
        assert_eq!(Shape::Grid.scroll_bar(30, 60), Some((0.5, 0.5)));
    }
}
