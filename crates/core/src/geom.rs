#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub w: f64,
    pub h: f64,
}

/// Rectangle with its origin at the top left (y grows downwards) unless stated otherwise.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Point {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
    pub fn distance(self, o: Point) -> f64 {
        (self.x - o.x).hypot(self.y - o.y)
    }
}

impl Size {
    pub const fn new(w: f64, h: f64) -> Self {
        Self { w, h }
    }
    pub fn is_empty(self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }
    pub fn center(self) -> Point {
        Point::new(self.w / 2.0, self.h / 2.0)
    }
}

impl Rect {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(self) -> f64 {
        self.x + self.w
    }
    pub fn bottom(self) -> f64 {
        self.y + self.h
    }
    pub fn contains(self, p: Point) -> bool {
        p.x >= self.x && p.x < self.right() && p.y >= self.y && p.y < self.bottom()
    }
    pub fn inflate(self, d: f64) -> Rect {
        Rect::new(self.x - d, self.y - d, self.w + 2.0 * d, self.h + 2.0 * d)
    }
}

/// x' = a x + b y + tx, y' = c x + d y + ty.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub tx: f64,
    pub ty: f64,
}

impl Affine {
    pub const fn new([a, b, c, d, tx, ty]: [f64; 6]) -> Self {
        Self { a, b, c, d, tx, ty }
    }
    pub const fn scale(x: f64, y: f64) -> Self {
        Self::new([x, 0.0, 0.0, y, 0.0, 0.0])
    }
    pub const fn shift(x: f64, y: f64) -> Self {
        Self::new([1.0, 0.0, 0.0, 1.0, x, y])
    }
    /// Degrees to the right, with y down.
    pub fn turn(degrees: f64) -> Self {
        let (s, c) = degrees.to_radians().sin_cos();
        Self::new([c, -s, s, c, 0.0, 0.0])
    }
    pub fn apply(self, p: Point) -> Point {
        Point::new(
            self.a * p.x + self.b * p.y + self.tx,
            self.c * p.x + self.d * p.y + self.ty,
        )
    }
    /// First this one, then `o`.
    pub fn then(self, o: Affine) -> Self {
        let t = o.apply(Point::new(self.tx, self.ty));
        Self::new([
            o.a * self.a + o.b * self.c,
            o.a * self.b + o.b * self.d,
            o.c * self.a + o.d * self.c,
            o.c * self.b + o.d * self.d,
            t.x,
            t.y,
        ])
    }
    /// For maps that do not lose a dimension.
    pub fn inverse(self) -> Self {
        let k = 1.0 / (self.a * self.d - self.b * self.c);
        let (a, b, c, d) = (self.d * k, -self.b * k, -self.c * k, self.a * k);
        Self::new([
            a,
            b,
            c,
            d,
            -(a * self.tx + b * self.ty),
            -(c * self.tx + d * self.ty),
        ])
    }
    /// How many times lengths grow, on average.
    pub fn growth(self) -> f64 {
        (self.a * self.d - self.b * self.c).abs().sqrt()
    }
    /// The smallest upright rectangle around a mapped one.
    pub fn bounds(self, r: Rect) -> Rect {
        Rect::around(
            [
                (r.x, r.y),
                (r.right(), r.y),
                (r.x, r.bottom()),
                (r.right(), r.bottom()),
            ]
            .map(|(x, y)| self.apply(Point::new(x, y))),
        )
        .unwrap_or_default()
    }
}

impl Rect {
    pub fn around(points: impl IntoIterator<Item = Point>) -> Option<Rect> {
        let mut v = points.into_iter();
        let p = v.next()?;
        let (mut x0, mut y0, mut x1, mut y1) = (p.x, p.y, p.x, p.y);
        for p in v {
            (x0, y0) = (x0.min(p.x), y0.min(p.y));
            (x1, y1) = (x1.max(p.x), y1.max(p.y));
        }
        Some(Rect::new(x0, y0, x1 - x0, y1 - y0))
    }
    /// None when they do not meet.
    pub fn meet(self, o: Rect) -> Option<Rect> {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        let (w, h) = (self.right().min(o.right()) - x, self.bottom().min(o.bottom()) - y);
        (w > 0.0 && h > 0.0).then_some(Rect::new(x, y, w, h))
    }
    pub fn join(self, o: Rect) -> Rect {
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        Rect::new(
            x,
            y,
            self.right().max(o.right()) - x,
            self.bottom().max(o.bottom()) - y,
        )
    }
}

/// Distance of a point from a line between two others.
pub fn distance_to_line(p: Point, a: Point, b: Point) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let l = dx * dx + dy * dy;
    let k = if l > 0.0 {
        (((p.x - a.x) * dx + (p.y - a.y) * dy) / l).clamp(0.0, 1.0)
    } else {
        0.0
    };
    p.distance(Point::new(a.x + dx * k, a.y + dy * k))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn affine_maps_compose_and_invert() {
        let m = Affine::scale(2.0, 3.0)
            .then(Affine::turn(30.0))
            .then(Affine::shift(5.0, -7.0));
        let p = Point::new(11.0, 13.0);
        let q = m.inverse().apply(m.apply(p));
        assert!(p.distance(q) < 1e-9);
        assert!((m.growth() - 6f64.sqrt()).abs() < 1e-9);
        // To the right with y down: the x axis goes to the y axis.
        let r = Affine::turn(90.0).apply(Point::new(1.0, 0.0));
        assert!(r.distance(Point::new(0.0, 1.0)) < 1e-9);
        assert_eq!(
            Affine::scale(-1.0, 1.0).bounds(Rect::new(1.0, 2.0, 3.0, 4.0)),
            Rect::new(-4.0, 2.0, 3.0, 4.0)
        );
    }
}
