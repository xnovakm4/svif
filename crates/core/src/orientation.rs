//! EXIF orientation as a group: files store it, the user adds turns on top.

use crate::geom::Size;

/// Mirror horizontally first (if set), then turn clockwise by `quarter` quarter turns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Orientation {
    pub mirror: bool,
    pub quarter: u8,
}

impl Orientation {
    pub fn from_exif(v: i64) -> Self {
        let (mirror, quarter) = match v {
            2 => (true, 0),
            3 => (false, 2),
            4 => (true, 2),
            5 => (true, 3),
            6 => (false, 1),
            7 => (true, 1),
            8 => (false, 3),
            _ => (false, 0),
        };
        Self { mirror, quarter }
    }

    pub fn turned(self, quarters: u8) -> Self {
        Self {
            mirror: self.mirror,
            quarter: (self.quarter + quarters) % 4,
        }
    }

    /// The displayed image turned over left to right.
    pub fn flipped(self) -> Self {
        Self {
            mirror: !self.mirror,
            quarter: (4 - self.quarter % 4) % 4,
        }
    }

    pub fn swaps_axes(self) -> bool {
        self.quarter % 2 == 1
    }

    pub fn apply(self, s: Size) -> Size {
        if self.swaps_axes() { Size::new(s.h, s.w) } else { s }
    }

    /// Maps a position in the displayed image (0..1, y down) to the stored image.
    pub fn to_stored(self, u: f64, v: f64) -> (f64, f64) {
        let (x, y) = match self.quarter {
            0 => (u, v),
            1 => (v, 1.0 - u),
            2 => (1.0 - u, 1.0 - v),
            _ => (1.0 - v, u),
        };
        if self.mirror { (1.0 - x, y) } else { (x, y) }
    }

    /// `to_stored` as an affine map: `[a, b, c, d, tx, ty]`, x = a*u + b*v + tx, y = c*u + d*v + ty.
    pub fn affine(self) -> [f64; 6] {
        let (tx, ty) = self.to_stored(0.0, 0.0);
        let (ax, ay) = self.to_stored(1.0, 0.0);
        let (bx, by) = self.to_stored(0.0, 1.0);
        [ax - tx, bx - tx, ay - ty, by - ty, tx, ty]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where the visual top-left corner lives in the stored image, from the EXIF definition
    /// (row 0 / column 0 meaning of every value).
    #[test]
    fn exif_corners() {
        // (value, stored position of visual top-left, stored position of visual top-right)
        let table = [
            (1, (0., 0.), (1., 0.)),
            (2, (1., 0.), (0., 0.)),
            (3, (1., 1.), (0., 1.)),
            (4, (0., 1.), (1., 1.)),
            (5, (0., 0.), (0., 1.)),
            (6, (0., 1.), (0., 0.)),
            (7, (1., 1.), (1., 0.)),
            (8, (1., 0.), (1., 1.)),
        ];
        for (v, tl, tr) in table {
            let o = Orientation::from_exif(v);
            assert_eq!(o.to_stored(0., 0.), tl, "top left of {v}");
            assert_eq!(o.to_stored(1., 0.), tr, "top right of {v}");
        }
    }

    #[test]
    fn turning_right_moves_left_edge_to_top() {
        let o = Orientation::default().turned(1);
        assert_eq!(o.to_stored(0., 0.), (0., 1.));
        assert_eq!(o.apply(Size::new(3., 2.)), Size::new(2., 3.));
        assert_eq!(o.turned(3), Orientation::default());
    }

    #[test]
    fn turning_over() {
        for v in 1..=8 {
            let o = Orientation::from_exif(v);
            for (u, w) in [(0.1, 0.7), (0.9, 0.2)] {
                let (a, b) = (o.flipped().to_stored(u, w), o.to_stored(1.0 - u, w));
                assert!((a.0 - b.0).abs() < 1e-12 && (a.1 - b.1).abs() < 1e-12, "{v}");
            }
            assert_eq!(o.flipped().flipped(), o);
        }
    }

    #[test]
    fn affine_matches() {
        for v in 1..=8 {
            let o = Orientation::from_exif(v).turned(1);
            let m = o.affine();
            let (u, w) = (0.3, 0.8);
            let (x, y) = o.to_stored(u, w);
            assert!((m[0] * u + m[1] * w + m[4] - x).abs() < 1e-12);
            assert!((m[2] * u + m[3] * w + m[5] - y).abs() < 1e-12);
        }
    }
}
