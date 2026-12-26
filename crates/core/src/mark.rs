//! Lines, shapes and texts drawn over a photo. They stay objects until a copy is saved, so they
//! can be moved, changed and removed.

use crate::geom::{Affine, Point, Rect, Size, distance_to_line};

#[derive(Clone, Debug, PartialEq)]
pub enum Figure {
    Pen(Vec<Point>),
    Line(Point, Point),
    Arrow(Point, Point),
    Box(Rect),
    Oval(Rect),
    /// `size` is what the text takes, measured by whoever draws it.
    Text {
        at: Point,
        text: String,
        size: Size,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    /// In pixels of the picture as it was when the mark was made.
    pub figure: Figure,
    /// From there to pixels of the file. Later turns and cuts of the photo take the mark along.
    pub place: Affine,
    /// Width of the line or height of the letters.
    pub width: f64,
    /// sRGB.
    pub color: [u8; 3],
    pub filled: bool,
}

pub const COLORS: [[u8; 3]; 8] = [
    [235, 52, 42],
    [255, 140, 20],
    [255, 214, 10],
    [48, 190, 80],
    [30, 125, 255],
    [175, 82, 222],
    [255, 255, 255],
    [0, 0, 0],
];

/// Where the shaft of an arrow ends, and its head.
pub fn arrow(from: Point, to: Point, width: f64) -> (Point, [Point; 3]) {
    let l = from.distance(to).max(1e-6);
    let (ux, uy) = ((to.x - from.x) / l, (to.y - from.y) / l);
    let long = (width * 4.5).min(l);
    let half = long * 0.45;
    let base = Point::new(to.x - ux * long, to.y - uy * long);
    let shaft = Point::new(to.x - ux * long * 0.85, to.y - uy * long * 0.85);
    let left = Point::new(base.x - uy * half, base.y + ux * half);
    let right = Point::new(base.x + uy * half, base.y - ux * half);
    (shaft, [left, to, right])
}

pub fn rect_of(a: Point, b: Point) -> Rect {
    Rect::new(a.x.min(b.x), a.y.min(b.y), (a.x - b.x).abs(), (a.y - b.y).abs())
}

/// With Shift: lines in steps of 45 degrees, equal sides otherwise.
pub fn straight(from: Point, to: Point, line: bool) -> Point {
    let (dx, dy) = (to.x - from.x, to.y - from.y);
    if line {
        let step = std::f64::consts::FRAC_PI_4;
        let a = (dy.atan2(dx) / step).round() * step;
        let l = dx * a.cos() + dy * a.sin();
        Point::new(from.x + l * a.cos(), from.y + l * a.sin())
    } else {
        let s = dx.abs().max(dy.abs());
        Point::new(from.x + s.copysign(dx), from.y + s.copysign(dy))
    }
}

impl Mark {
    /// What it covers, in its own pixels.
    pub fn bounds(&self) -> Rect {
        let half = self.width / 2.0;
        match &self.figure {
            Figure::Pen(p) => Rect::around(p.iter().copied()).unwrap_or_default().inflate(half),
            Figure::Line(a, b) => rect_of(*a, *b).inflate(half),
            Figure::Arrow(a, b) => {
                let (_, head) = arrow(*a, *b, self.width);
                let r = Rect::around(head).unwrap_or_default();
                rect_of(*a, *b).inflate(half).join(r)
            }
            Figure::Box(r) | Figure::Oval(r) => r.inflate(if self.filled { 0.0 } else { half }),
            Figure::Text { at, size, .. } => Rect::new(at.x, at.y, size.w, size.h),
        }
    }

    /// `p` in the pixels of the mark.
    pub fn hit(&self, p: Point, slop: f64) -> bool {
        let reach = self.width / 2.0 + slop;
        match &self.figure {
            Figure::Pen(v) if v.len() == 1 => p.distance(v[0]) <= reach,
            Figure::Pen(v) => v.windows(2).any(|w| distance_to_line(p, w[0], w[1]) <= reach),
            Figure::Line(a, b) => distance_to_line(p, *a, *b) <= reach,
            Figure::Arrow(a, b) => {
                let head = (self.width * 2.0).min(a.distance(*b) / 2.0) + slop;
                distance_to_line(p, *a, *b) <= reach || p.distance(*b) <= head
            }
            Figure::Box(r) => r.inflate(reach).contains(p) && (self.filled || !r.inflate(-reach).contains(p)),
            Figure::Oval(r) => {
                let inside = |r: Rect| {
                    let (w, h) = (r.w / 2.0, r.h / 2.0);
                    w > 0.0 && h > 0.0 && ((p.x - r.x) / w - 1.0).hypot((p.y - r.y) / h - 1.0) <= 1.0
                };
                inside(r.inflate(reach)) && (self.filled || !inside(r.inflate(-reach)))
            }
            Figure::Text { .. } => self.bounds().inflate(slop).contains(p),
        }
    }

    pub fn shift(&mut self, dx: f64, dy: f64) {
        let go = |p: &mut Point| *p = Point::new(p.x + dx, p.y + dy);
        match &mut self.figure {
            Figure::Pen(v) => v.iter_mut().for_each(go),
            Figure::Line(a, b) | Figure::Arrow(a, b) => {
                go(a);
                go(b);
            }
            Figure::Box(r) | Figure::Oval(r) => (r.x, r.y) = (r.x + dx, r.y + dy),
            Figure::Text { at, .. } => go(at),
        }
    }

    /// Points that change the shape when dragged.
    pub fn grips(&self) -> Vec<Point> {
        match &self.figure {
            Figure::Pen(_) => vec![],
            Figure::Line(a, b) | Figure::Arrow(a, b) => vec![*a, *b],
            Figure::Box(r) | Figure::Oval(r) => vec![
                Point::new(r.x, r.y),
                Point::new(r.right(), r.y),
                Point::new(r.right(), r.bottom()),
                Point::new(r.x, r.bottom()),
            ],
            Figure::Text { at, size, .. } => vec![Point::new(at.x + size.w, at.y + size.h)],
        }
    }

    /// The mark after its grip `i` was dragged to `p`. Always asked of the mark from before the drag.
    pub fn pulled(&self, i: usize, p: Point, even: bool) -> Mark {
        let mut m = self.clone();
        match &mut m.figure {
            Figure::Pen(_) => {}
            Figure::Line(a, b) | Figure::Arrow(a, b) => {
                let (fixed, moved) = if i == 0 { (*b, a) } else { (*a, b) };
                *moved = if even { straight(fixed, p, true) } else { p };
            }
            Figure::Box(r) | Figure::Oval(r) => {
                let far = self.grips()[(i + 2) % 4];
                *r = rect_of(far, if even { straight(far, p, false) } else { p });
            }
            Figure::Text { at, size, .. } => {
                let k = ((p.x - at.x) / size.w).max((p.y - at.y) / size.h);
                let k = k.clamp(4.0 / m.width, 4000.0 / m.width);
                m.width *= k;
                *size = Size::new(size.w * k, size.h * k);
            }
        }
        m
    }

    /// Too small to be meant, just a click.
    pub fn is_tiny(&self, least: f64) -> bool {
        match &self.figure {
            Figure::Pen(v) => v.is_empty(),
            Figure::Line(a, b) | Figure::Arrow(a, b) => a.distance(*b) < least,
            Figure::Box(r) | Figure::Oval(r) => r.w.max(r.h) < least,
            Figure::Text { text, .. } => text.trim().is_empty(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(figure: Figure, filled: bool) -> Mark {
        Mark {
            figure,
            place: Affine::scale(1.0, 1.0),
            width: 10.0,
            color: COLORS[0],
            filled,
        }
    }
    const fn p(x: f64, y: f64) -> Point {
        Point::new(x, y)
    }

    #[test]
    fn hits_what_is_drawn() {
        let r = Rect::new(0.0, 0.0, 200.0, 100.0);
        assert!(!mark(Figure::Box(r), false).hit(p(100.0, 50.0), 2.0));
        assert!(mark(Figure::Box(r), true).hit(p(100.0, 50.0), 2.0));
        assert!(mark(Figure::Box(r), false).hit(p(100.0, 4.0), 2.0));
        assert!(!mark(Figure::Oval(r), true).hit(p(2.0, 2.0), 0.0));
        assert!(mark(Figure::Oval(r), false).hit(p(100.0, 0.0), 0.0));
        assert!(!mark(Figure::Oval(r), false).hit(p(100.0, 50.0), 0.0));
        let a = mark(Figure::Arrow(p(0.0, 0.0), p(100.0, 0.0)), false);
        assert!(a.hit(p(50.0, 4.0), 0.0) && a.hit(p(90.0, 12.0), 0.0) && !a.hit(p(50.0, 9.0), 0.0));
        assert!(mark(Figure::Pen(vec![p(5.0, 5.0)]), false).hit(p(7.0, 7.0), 0.0));
        // A thin shape has no inside.
        assert!(mark(Figure::Box(Rect::new(0.0, 0.0, 8.0, 100.0)), false).hit(p(4.0, 50.0), 0.0));
    }

    #[test]
    fn bounds_cover_the_head_of_an_arrow() {
        let a = mark(Figure::Arrow(p(0.0, 0.0), p(100.0, 0.0)), false);
        let (_, head) = arrow(p(0.0, 0.0), p(100.0, 0.0), 10.0);
        let b = a.bounds().inflate(1e-9);
        assert!(head.iter().all(|h| b.contains(*h)));
        assert!(b.h > 30.0);
    }

    #[test]
    fn grips_change_the_shape() {
        let r = Rect::new(10.0, 10.0, 20.0, 10.0);
        let m = mark(Figure::Box(r), false).pulled(0, p(40.0, 50.0), false);
        assert_eq!(m.figure, Figure::Box(Rect::new(30.0, 20.0, 10.0, 30.0)));
        let l = mark(Figure::Line(p(0.0, 0.0), p(9.0, 9.0)), false).pulled(1, p(50.0, 4.0), true);
        let Figure::Line(_, b) = l.figure else { panic!() };
        assert!(b.distance(p(50.0, 0.0)) < 1e-9);
        let t = mark(
            Figure::Text {
                at: p(0.0, 0.0),
                text: "a".into(),
                size: Size::new(20.0, 10.0),
            },
            false,
        );
        let t = t.pulled(0, p(40.0, 20.0), false);
        assert_eq!((t.width, t.bounds().w), (20.0, 40.0));
    }

    #[test]
    fn even_shapes() {
        assert_eq!(straight(p(0.0, 0.0), p(-30.0, 10.0), false), p(-30.0, 30.0));
        assert!(straight(p(0.0, 0.0), p(10.0, 9.0), true).distance(p(9.5, 9.5)) < 1e-9);
    }
}
