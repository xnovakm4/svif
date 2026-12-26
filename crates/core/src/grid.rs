//! Placement of thumbnails in the browser. Points, y grows downwards.

use crate::geom::{Point, Rect};
use std::ops::Range;

pub const MARGIN: f64 = 12.0;
pub const GAP: f64 = 10.0;
/// Room for the name under the picture.
pub const LABEL: f64 = 24.0;
pub const SMALLEST: f64 = 80.0;
pub const LARGEST: f64 = 400.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Grid {
    pub count: usize,
    pub side: f64,
    pub width: f64,
}

impl Grid {
    pub fn columns(&self) -> usize {
        (((self.width - 2.0 * MARGIN + GAP) / (self.side + GAP)).floor() as usize).max(1)
    }

    fn row_height(&self) -> f64 {
        self.side + LABEL + GAP
    }

    pub fn height(&self) -> f64 {
        self.count.div_ceil(self.columns()) as f64 * self.row_height() - GAP + 2.0 * MARGIN
    }

    /// Square for the picture and the name below it. Free space is spread between columns.
    pub fn cell(&self, i: usize) -> Rect {
        let n = self.columns();
        let pitch = (self.width - 2.0 * MARGIN) / n as f64;
        let x = MARGIN + (i % n) as f64 * pitch + ((pitch - self.side) / 2.0).max(0.0);
        let y = MARGIN + (i / n) as f64 * self.row_height();
        Rect::new(x.round(), y, self.side, self.side + LABEL)
    }

    pub fn at(&self, p: Point) -> Option<usize> {
        let row = ((p.y - MARGIN) / self.row_height()).floor();
        if row < 0.0 {
            return None;
        }
        let first = row as usize * self.columns();
        (first..self.count.min(first + self.columns())).find(|i| self.cell(*i).contains(p))
    }

    /// Items between two heights.
    pub fn visible(&self, top: f64, bottom: f64) -> Range<usize> {
        let row = |y: f64| ((y - MARGIN) / self.row_height()).floor().max(0.0) as usize;
        let n = self.columns();
        let start = (row(top) * n).min(self.count);
        start..((row(bottom) + 1) * n).min(self.count).max(start)
    }

    /// Up and down keep the column and stop at the ends.
    pub fn row_step(&self, i: usize, rows: i64) -> usize {
        if self.count == 0 {
            return 0;
        }
        let n = self.columns() as i64;
        let (row, col) = (i as i64 / n, i as i64 % n);
        let last = (self.count as i64 - 1) / n;
        let to = (row + rows).clamp(0, last) * n + col;
        (to as usize).min(self.count - 1)
    }

    pub fn page(&self, height: f64) -> i64 {
        ((height / self.row_height()).floor() as i64).max(1)
    }

    /// Scroll position that shows item `i`, moving as little as possible.
    pub fn reveal(&self, i: usize, top: f64, height: f64) -> f64 {
        let c = self.cell(i);
        top.max(c.bottom() + MARGIN - height).min(c.y - MARGIN).max(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout() {
        let g = Grid {
            count: 23,
            side: 160.0,
            width: 900.0,
        };
        assert_eq!(g.columns(), 5);
        assert_eq!(g.height(), 5.0 * 194.0 - 10.0 + 24.0);
        for i in 0..23 {
            let c = g.cell(i);
            assert_eq!(g.at(Point::new(c.x + 80.0, c.y + 80.0)), Some(i));
            assert!(c.x >= MARGIN && c.right() <= 900.0 - MARGIN + 1.0);
        }
        assert_eq!(g.at(Point::new(870.0, 4.0 * 194.0 + 50.0)), None);
        assert_eq!(g.at(Point::new(100.0, 2.0)), None);
        assert_eq!(g.visible(0.0, 100.0), 0..5);
        assert_eq!(g.visible(300.0, 5000.0), 5..23);
        assert_eq!(g.visible(9000.0, 9100.0), 23..23);
        assert_eq!(
            (
                g.row_step(7, 1),
                g.row_step(18, 1),
                g.row_step(2, -1),
                g.row_step(19, 9)
            ),
            (12, 22, 2, 22)
        );
    }

    #[test]
    fn scrolling_to_an_item() {
        let g = Grid {
            count: 100,
            side: 160.0,
            width: 900.0,
        };
        assert_eq!(g.reveal(2, 0.0, 600.0), 0.0);
        let c = g.cell(50);
        assert_eq!(g.reveal(50, 0.0, 600.0), c.bottom() + MARGIN - 600.0);
        assert_eq!(g.reveal(50, 9000.0, 600.0), c.y - MARGIN);
    }

    #[test]
    fn strange_sizes() {
        let g = Grid {
            count: 3,
            side: 400.0,
            width: 100.0,
        };
        assert_eq!((g.columns(), g.visible(0.0, 1e9)), (1, 0..3));
        let e = Grid::default();
        assert_eq!((e.visible(0.0, 500.0), e.row_step(0, 1)), (0..0, 0));
    }
}
