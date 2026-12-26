//! Unsaved changes of one image: retouching, colours, turn over, turn, straighten, crop, canvas,
//! resize, and drawing, applied in this order.
//! The file is never touched, the screen shows the result and saving writes a copy.

use crate::geom::{Affine, Point, Rect, Size};
use crate::lang::{fill, tr};
use crate::look::Look;
use crate::mark::Mark;
use crate::orientation::Orientation;
use crate::retouch::{Kind, Stroke};
use std::sync::Arc;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edit {
    /// Left to right, before turning.
    pub flip: bool,
    /// Quarter turns to the right.
    pub turn: u8,
    /// Degrees to the right on top of that. The image is cut so that no corner stays empty.
    pub angle: f32,
    /// Whole pixels of the turned and straightened image. With a canvas it may reach out of it.
    pub crop: Option<Rect>,
    /// The crop before straightening, and the angle it was made at.
    pub chosen: Option<(Rect, f32)>,
    /// Size of the result in pixels.
    pub size: Option<Size>,
    pub look: Look,
    /// Colour of what the image does not cover.
    pub canvas: Option<[u8; 3]>,
    pub strokes: Vec<Arc<Stroke>>,
    /// From the lowest to the highest.
    pub marks: Vec<Arc<Mark>>,
    /// Size of the image that `strokes`, `marks` and `canvas` belong to.
    pub made_for: Option<Size>,
}

/// Changes that need new pixels, not just another place on the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Recipe {
    /// Degrees to the right in the stored orientation.
    pub angle: f32,
    pub look: Look,
}

/// Degrees to each side.
pub const MAX_ANGLE: f32 = 45.0;

/// The largest part with the same proportions that stays full after turning.
pub fn straightened(s: Size, angle: f32) -> Size {
    if angle == 0.0 {
        return s;
    }
    let (sin, cos) = (angle as f64).to_radians().sin_cos();
    let (sin, cos) = (sin.abs(), cos.abs());
    let k = (s.w / (s.w * cos + s.h * sin)).min(s.h / (s.w * sin + s.h * cos));
    let whole = |v: f64| (v * k + 1e-6).floor().max(1.0);
    Size::new(whole(s.w), whole(s.h))
}

pub const SIZES: &[(f64, f64)] = &[
    (640.0, 480.0),
    (800.0, 600.0),
    (1024.0, 768.0),
    (1280.0, 720.0),
    (1600.0, 1200.0),
    (1920.0, 1080.0),
    (2560.0, 1440.0),
    (3840.0, 2160.0),
];

/// Longest side and pixel count that can be saved.
pub const MAX_SIDE: f64 = 30000.0;
pub const MAX_PIXELS: f64 = 250e6;

fn turned(s: Size, quarters: u8) -> Size {
    if quarters % 2 == 1 { Size::new(s.h, s.w) } else { s }
}

impl Edit {
    pub fn is_empty(&self) -> bool {
        *self == Edit::default()
    }

    /// Something that took work, unlike a turn made just to look at the image.
    pub fn is_precious(&self) -> bool {
        self.crop.is_some()
            || self.size.is_some()
            || self.angle != 0.0
            || !self.look.is_empty()
            || self.is_painted()
    }

    /// Has something that belongs to exact pixels of the file.
    fn is_painted(&self) -> bool {
        self.canvas.is_some() || !self.strokes.is_empty() || !self.marks.is_empty()
    }

    /// To be called after a change. `image` is the size before all changes.
    pub fn settle(&mut self, image: Size) {
        self.made_for = self.is_painted().then_some(image);
    }

    /// From pixels of the file to pixels of the result. `stored` and `o` are of the file.
    pub fn placement(&self, stored: Size, o: Orientation) -> Affine {
        let image = o.apply(stored);
        let (t, f, p) = (turned(image, self.turn), self.frame(image), self.part(image));
        let out = self.result(image);
        Affine::scale(1.0 / stored.w, 1.0 / stored.h)
            .then(Affine::new(self.orient(o).affine()).inverse())
            .then(Affine::scale(t.w, t.h))
            .then(Affine::shift(-t.w / 2.0, -t.h / 2.0))
            .then(Affine::turn(self.angle as f64))
            .then(Affine::shift(f.w / 2.0 - p.x, f.h / 2.0 - p.y))
            .then(Affine::scale(out.w / p.w, out.h / p.h))
    }

    /// The image before cropping.
    pub fn frame(&self, image: Size) -> Size {
        straightened(turned(image, self.turn), self.angle)
    }

    /// Orientation for display of a file that has the orientation `o` itself.
    pub fn orient(&self, o: Orientation) -> Orientation {
        if self.flip { o.flipped() } else { o }.turned(self.turn)
    }

    pub fn recipe(&self, o: Orientation) -> Option<Recipe> {
        // A mirrored image turns the other way.
        let angle = if self.orient(o).mirror {
            -self.angle
        } else {
            self.angle
        };
        (self.angle != 0.0 || !self.look.is_empty()).then_some(Recipe {
            angle,
            look: self.look,
        })
    }

    /// The cut out part. `image` is the size before all changes.
    fn part(&self, image: Size) -> Rect {
        let t = self.frame(image);
        self.crop.unwrap_or(Rect::new(0.0, 0.0, t.w, t.h))
    }

    /// Does not reach out of the image. False after the file was replaced by a smaller one.
    pub fn suits(&self, image: Size) -> bool {
        if self.made_for.is_some_and(|s| s != image) {
            return false;
        }
        let t = self.frame(image);
        self.canvas.is_some()
            || self
                .crop
                .is_none_or(|c| c.x >= 0.0 && c.y >= 0.0 && c.right() <= t.w && c.bottom() <= t.h)
    }

    pub fn result(&self, image: Size) -> Size {
        let p = self.part(image);
        self.size.unwrap_or(Size::new(p.w, p.h))
    }

    pub fn rotate(&mut self, quarters: u8, image: Size) {
        for _ in 0..quarters % 4 {
            let t = self.frame(image);
            let turn = |c: Rect, h: f64| Rect::new(h - c.bottom(), c.x, c.h, c.w);
            self.crop = self.crop.map(|c| turn(c, t.h));
            let plain = turned(image, self.turn);
            self.chosen = self.chosen.map(|(c, a)| (turn(c, straightened(plain, a).h), a));
            self.size = self.size.map(|s| Size::new(s.h, s.w));
            self.turn = (self.turn + 1) % 4;
        }
    }

    /// Turns the displayed image over, left to right or upside down.
    pub fn turn_over(&mut self, upside_down: bool, image: Size) {
        let over = |c: Rect, t: Size| {
            if upside_down {
                Rect::new(c.x, t.h - c.bottom(), c.w, c.h)
            } else {
                Rect::new(t.w - c.right(), c.y, c.w, c.h)
            }
        };
        let t = self.frame(image);
        self.crop = self.crop.map(|c| over(c, t));
        let plain = turned(image, self.turn);
        self.chosen = self
            .chosen
            .map(|(c, a)| (over(c, straightened(plain, a)), -a + 0.0));
        self.flip = !self.flip;
        self.turn = (4 - self.turn % 4 + if upside_down { 2 } else { 0 }) % 4;
        self.angle = -self.angle + 0.0;
    }

    /// The crop keeps its place, as far as it fits. It always starts from the crop as it was
    /// chosen, so moving the angle there and back changes nothing.
    pub fn straighten(&mut self, angle: f32, image: Size) {
        // No negative zero, equal edits have to compare as equal.
        let angle = (angle.clamp(-MAX_ANGLE, MAX_ANGLE) * 10.0).round() / 10.0 + 0.0;
        let chosen = self.chosen.or(self.crop.map(|c| (c, self.angle)));
        self.angle = angle;
        self.chosen = None;
        let Some((c, before)) = chosen else { return };
        if before == angle {
            self.crop = Some(c);
            return;
        }
        let was = straightened(turned(image, self.turn), before);
        let t = self.frame(image);
        if self.canvas.is_some() {
            // The space around the image stays as wide as it was.
            let edge = |v: f64, was: f64, t: f64| {
                if v <= 0.0 {
                    v
                } else if v >= was {
                    t + v - was
                } else {
                    (v + (t - was) / 2.0).round().clamp(0.0, t)
                }
            };
            let (x, y) = (edge(c.x, was.w, t.w), edge(c.y, was.h, t.h));
            let w = (edge(c.right(), was.w, t.w) - x).max(1.0);
            let h = (edge(c.bottom(), was.h, t.h) - y).max(1.0);
            self.crop = Some(Rect::new(x, y, w, h));
            self.chosen = chosen;
            return;
        }
        let k = (t.w / c.w).min(t.h / c.h).min(1.0);
        let (w, h) = ((c.w * k).floor().max(1.0), (c.h * k).floor().max(1.0));
        let x = c.x + (c.w - w) / 2.0 + (t.w - was.w) / 2.0;
        let y = c.y + (c.h - h) / 2.0 + (t.h - was.h) / 2.0;
        self.crop = Some(Rect::new(
            x.round().clamp(0.0, t.w - w),
            y.round().clamp(0.0, t.h - h),
            w,
            h,
        ));
        self.chosen = chosen;
    }

    /// Cuts `r`, given in pixels of the result so far.
    pub fn cut(&mut self, r: Rect, image: Size) {
        let (p, s) = (self.part(image), self.result(image));
        let (kx, ky) = (p.w / s.w, p.h / s.h);
        let x = (p.x + r.x * kx).round().clamp(p.x, p.right() - 1.0);
        let y = (p.y + r.y * ky).round().clamp(p.y, p.bottom() - 1.0);
        let w = (r.w * kx).round().clamp(1.0, p.right() - x);
        let h = (r.h * ky).round().clamp(1.0, p.bottom() - y);
        self.place(Rect::new(x, y, w, h), r, image);
    }

    /// Makes the picture `r`, given in pixels of the result so far. What reaches out of the
    /// image gets the colour.
    pub fn extend(&mut self, r: Rect, color: [u8; 3], image: Size) {
        let (p, s) = (self.part(image), self.result(image));
        let (kx, ky) = (p.w / s.w, p.h / s.h);
        let c = Rect::new(
            (p.x + r.x * kx).round(),
            (p.y + r.y * ky).round(),
            (r.w * kx).round().max(1.0),
            (r.h * ky).round().max(1.0),
        );
        self.canvas = Some(color);
        self.place(c, r, image);
    }

    fn place(&mut self, c: Rect, r: Rect, image: Size) {
        let t = self.frame(image);
        if c.x >= 0.0 && c.y >= 0.0 && c.right() <= t.w && c.bottom() <= t.h {
            self.canvas = None;
        }
        self.chosen = None;
        self.crop = (c != Rect::new(0.0, 0.0, t.w, t.h)).then_some(c);
        let resized = self.size.is_some();
        self.size = None;
        if resized {
            self.resize(Size::new(r.w.round(), r.h.round()), image);
        }
    }

    /// Equal, except that healing may have found its source in one of them.
    pub fn same_work(&self, o: &Edit) -> bool {
        let same = |(a, b): (&Arc<Stroke>, &Arc<Stroke>)| {
            let found = a.kind == Kind::Heal && (a.from.is_none() || b.from.is_none());
            (a.kind, &a.points, a.radius) == (b.kind, &b.points, b.radius) && (a.from == b.from || found)
        };
        self.strokes.len() == o.strokes.len()
            && self.strokes.iter().zip(&o.strokes).all(same)
            && Edit {
                strokes: vec![],
                ..self.clone()
            } == Edit {
                strokes: vec![],
                ..o.clone()
            }
    }

    /// Whether some healing has not found its source yet.
    pub fn is_healing(&self) -> bool {
        self.strokes
            .iter()
            .any(|s| s.kind == Kind::Heal && s.from.is_none())
    }

    pub fn resize(&mut self, to: Size, image: Size) {
        let p = self.part(image);
        self.size = (to != Size::new(p.w, p.h)).then_some(to);
    }

    /// Where the whole image would be when the result covers `shown`. Whole numbers, never
    /// smaller than exact, so that no edge of the result stays empty.
    pub fn whole(&self, shown: Rect, image: Size) -> Rect {
        if self.crop.is_none() {
            return shown;
        }
        let (p, t) = (self.part(image), self.frame(image));
        let (kx, ky) = (shown.w / p.w, shown.h / p.h);
        const E: f64 = 1e-6;
        let x0 = (shown.x - p.x * kx + E).floor();
        let y0 = (shown.y - p.y * ky + E).floor();
        let x1 = (shown.x + (t.w - p.x) * kx - E).ceil();
        let y1 = (shown.y + (t.h - p.y) * ky - E).ceil();
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }

    /// For the user, None when nothing changed.
    pub fn describe(&self) -> Option<String> {
        let mut v = vec![];
        match self.turn {
            1 => v.push(tr().turned_right.to_string()),
            2 => v.push(tr().turned_around.into()),
            3 => v.push(tr().turned_left.into()),
            _ => {}
        }
        if self.flip {
            v.push(tr().turned_over.into());
        }
        if self.angle != 0.0 {
            let angle = format!("{:.1}", self.angle.abs()).replace('.', tr().decimal_separator);
            v.push(fill(tr().straightened, &[("angle", &angle)]));
        }
        let text = if self.canvas.is_some() {
            tr().on_canvas
        } else {
            tr().cropped
        };
        v.extend(self.crop.map(|c| fill(text, &[("w", &c.w), ("h", &c.h)])));
        v.extend(self.size.map(|s| fill(tr().resized, &[("w", &s.w), ("h", &s.h)])));
        if !self.look.is_empty() {
            v.push(tr().look_changed.into());
        }
        if !self.strokes.is_empty() {
            v.push(tr().retouched.into());
        }
        if !self.marks.is_empty() {
            v.push(tr().drawn.into());
        }
        (!v.is_empty()).then(|| v.join(", "))
    }
}

/// The largest size with the proportions of `image` inside the given box. The box is turned
/// to match, so 640 × 480 means 480 × 640 for a portrait.
pub fn fit_box(image: Size, (w, h): (f64, f64)) -> Size {
    let (w, h) = if (image.w < image.h) == (w < h) {
        (w, h)
    } else {
        (h, w)
    };
    let k = (w / image.w).min(h / image.h);
    whole_size(Size::new(image.w * k, image.h * k))
}

pub fn whole_size(s: Size) -> Size {
    Size::new(s.w.round().max(1.0), s.h.round().max(1.0))
}

pub fn can_save(s: Size) -> bool {
    s.w >= 1.0 && s.h >= 1.0 && s.w <= MAX_SIDE && s.h <= MAX_SIDE && s.w * s.h <= MAX_PIXELS
}

/// "IMG_1.webp" becomes "IMG_1_edit.jpg". `taken` says which names exist.
pub fn copy_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, e),
        _ => (name, ""),
    };
    let ext = match ext.to_ascii_lowercase().as_str() {
        e if format(e).is_some() => ext,
        // Clean lines of drawings suffer in jpg.
        "svg" | "svgz" | "pdf" | "ai" => "png",
        _ => "jpg",
    };
    (1..)
        .map(|i| {
            if i == 1 {
                format!("{stem}_edit.{ext}")
            } else {
                format!("{stem}_edit{i}.{ext}")
            }
        })
        .find(|n| !taken(n))
        .expect("the numbers do not run out")
}

/// System name of the format that belongs to a file extension, when it can be written.
pub fn format(ext: &str) -> Option<&'static str> {
    Some(match ext.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" | "jpe" | "jfif" => "public.jpeg",
        "png" => "public.png",
        "heic" | "heif" => "public.heic",
        "tif" | "tiff" => "public.tiff",
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    Free,
    Ratio(f64, f64),
    /// Exactly this many pixels.
    Pixels(f64, f64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grip {
    Move,
    New,
    /// Which side is dragged: -1, 0 or 1 on each axis.
    Side(i8, i8),
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    grip: Grip,
    from: Point,
    before: Rect,
}

/// The rectangle being chosen, in pixels of the image as shown.
#[derive(Clone, Debug)]
pub struct Cropper {
    image: Size,
    rect: Rect,
    shape: Shape,
    drag: Option<Drag>,
}

impl Cropper {
    pub fn new(image: Size) -> Self {
        Self {
            image,
            rect: Rect::new(0.0, 0.0, image.w, image.h),
            shape: Shape::Free,
            drag: None,
        }
    }

    pub fn shape(&self) -> Shape {
        self.shape
    }

    /// In whole pixels, inside the image.
    pub fn rect(&self) -> Rect {
        let r = self.rect;
        let (w, h) = (
            r.w.round().clamp(1.0, self.image.w),
            r.h.round().clamp(1.0, self.image.h),
        );
        Rect::new(
            r.x.round().clamp(0.0, self.image.w - w),
            r.y.round().clamp(0.0, self.image.h - h),
            w,
            h,
        )
    }

    pub fn is_whole(&self) -> bool {
        let r = self.rect();
        r.w == self.image.w && r.h == self.image.h
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// The largest rectangle of the shape around the middle of the present one. False when the
    /// image is too small for a fixed size.
    pub fn set_shape(&mut self, s: Shape) -> bool {
        let i = self.image;
        let size = match s {
            Shape::Free => Size::new(self.rect.w, self.rect.h),
            Shape::Ratio(a, b) => {
                let k = (i.w / a).min(i.h / b);
                Size::new(a * k, b * k)
            }
            Shape::Pixels(w, h) if w <= i.w && h <= i.h => Size::new(w, h),
            Shape::Pixels(..) => return false,
        };
        let r = self.rect;
        let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        self.shape = s;
        self.drag = None;
        self.rect = Rect::new(
            (cx - size.w / 2.0).clamp(0.0, (i.w - size.w).max(0.0)),
            (cy - size.h / 2.0).clamp(0.0, (i.h - size.h).max(0.0)),
            size.w,
            size.h,
        );
        true
    }

    /// 4:3 becomes 3:4.
    pub fn swap(&mut self) -> bool {
        match self.shape {
            Shape::Free => false,
            Shape::Ratio(a, b) => self.set_shape(Shape::Ratio(b, a)),
            Shape::Pixels(a, b) => self.set_shape(Shape::Pixels(b, a)),
        }
    }

    /// What a press at `p` would take hold of.
    pub fn grip(&self, p: Point, slop: f64) -> Grip {
        let r = self.rect;
        let fixed = matches!(self.shape, Shape::Pixels(..));
        if !fixed && r.inflate(slop).contains(p) {
            // Small rectangles keep a middle to be moved by.
            let side = |v: f64, a: f64, b: f64| {
                let s = slop.min((b - a) / 3.0);
                if v <= a + s {
                    -1
                } else if v >= b - s {
                    1
                } else {
                    0
                }
            };
            let g = (side(p.x, r.x, r.right()), side(p.y, r.y, r.bottom()));
            if g != (0, 0) {
                return Grip::Side(g.0, g.1);
            }
        }
        match (r.contains(p), fixed) {
            // The whole image cannot be moved, so this starts a new rectangle.
            (true, false) if self.is_whole() => Grip::New,
            (true, _) => Grip::Move,
            _ => Grip::New,
        }
    }

    pub fn down(&mut self, p: Point, slop: f64) {
        self.drag = Some(Drag {
            grip: self.grip(p, slop),
            from: p,
            before: self.rect,
        });
    }

    pub fn drag(&mut self, p: Point) {
        let Some(d) = self.drag else { return };
        let (i, b) = (self.image, d.before);
        let to = Point::new(p.x.clamp(0.0, i.w), p.y.clamp(0.0, i.h));
        // Proportions are not exact numbers, so a full side may stick out by a rounding error.
        let (free_w, free_h) = ((i.w - b.w).max(0.0), (i.h - b.h).max(0.0));
        let slide = |x: f64, y: f64| Rect::new(x.clamp(0.0, free_w), y.clamp(0.0, free_h), b.w, b.h);
        let fixed = matches!(self.shape, Shape::Pixels(..));
        self.rect = match d.grip {
            Grip::Move => slide(b.x + p.x - d.from.x, b.y + p.y - d.from.y),
            _ if fixed => slide(p.x - b.w / 2.0, p.y - b.h / 2.0),
            Grip::New => {
                let from = Point::new(d.from.x.clamp(0.0, i.w), d.from.y.clamp(0.0, i.h));
                self.corner(from, to)
            }
            Grip::Side(0, 0) => b,
            Grip::Side(sx, 0) => {
                let from = if sx < 0 { b.right() } else { b.x };
                self.edge(from, to.x, b.y + b.h / 2.0, b.y, b.h, false)
            }
            Grip::Side(0, sy) => {
                let from = if sy < 0 { b.bottom() } else { b.y };
                self.edge(from, to.y, b.x + b.w / 2.0, b.x, b.w, true)
            }
            Grip::Side(sx, sy) => {
                let from = Point::new(
                    if sx < 0 { b.right() } else { b.x },
                    if sy < 0 { b.bottom() } else { b.y },
                );
                self.corner(from, to)
            }
        };
    }

    /// From a corner that stays to the one that follows the mouse.
    fn corner(&self, from: Point, to: Point) -> Rect {
        let (mut w, mut h) = ((to.x - from.x).abs(), (to.y - from.y).abs());
        let (left, up) = (to.x < from.x, to.y < from.y);
        if let Shape::Ratio(a, b) = self.shape {
            let k = a / b;
            let room_w = if left { from.x } else { self.image.w - from.x };
            let room_h = if up { from.y } else { self.image.h - from.y };
            w = w.max(h * k).min(room_w).min(room_h * k);
            h = (w / k).min(room_h);
        }
        Rect::new(
            if left { from.x - w } else { from.x },
            if up { from.y - h } else { from.y },
            w,
            h,
        )
    }

    /// One side moves. With fixed proportions the other axis grows around its middle.
    fn edge(&self, from: f64, to: f64, middle: f64, start: f64, len: f64, vertical: bool) -> Rect {
        let mut l = (to - from).abs();
        let (mut start, mut len) = (start, len);
        if let Shape::Ratio(a, b) = self.shape {
            let (k, other) = if vertical {
                (a / b, self.image.w)
            } else {
                (b / a, self.image.h)
            };
            l = l.min(2.0 * middle.min(other - middle) / k);
            len = (l * k).min(other);
            start = (middle - len / 2.0).max(0.0);
        }
        let at = if to < from { from - l } else { from };
        if vertical {
            Rect::new(start, at, len, l)
        } else {
            Rect::new(at, start, l, len)
        }
    }

    /// `least`: a smaller rectangle was not meant, the one before comes back.
    pub fn up(&mut self, least: f64) {
        if let Some(d) = self.drag.take()
            && (self.rect.w < least || self.rect.h < least)
        {
            self.rect = d.before;
        }
    }

    pub fn nudge(&mut self, dx: f64, dy: f64) {
        let r = self.rect();
        self.rect = Rect::new(
            (r.x + dx).clamp(0.0, self.image.w - r.w),
            (r.y + dy).clamp(0.0, self.image.h - r.h),
            r.w,
            r.h,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const I: Size = Size::new(6000.0, 4000.0);

    #[test]
    fn four_turns_change_nothing() {
        let start = Edit {
            turn: 0,
            crop: Some(Rect::new(100., 200., 640., 480.)),
            size: Some(Size::new(320., 240.)),
            ..Default::default()
        };
        let mut e = start.clone();
        e.rotate(1, I);
        // The left edge goes up, the lower edge to the left.
        assert_eq!(e.crop, Some(Rect::new(4000. - 680., 100., 480., 640.)));
        assert_eq!(e.result(I), Size::new(240., 320.));
        assert!(e.suits(I));
        e.rotate(3, I);
        assert_eq!(e, start);
    }

    #[test]
    fn crop_of_a_crop_and_of_a_resized_image() {
        let mut e = Edit::default();
        e.cut(Rect::new(1000., 1000., 3000., 2000.), I);
        e.cut(Rect::new(10., 20., 300., 200.), I);
        assert_eq!(e.crop, Some(Rect::new(1010., 1020., 300., 200.)));
        assert_eq!(e.size, None);
        let mut e = Edit::default();
        e.resize(Size::new(600., 400.), I);
        e.cut(Rect::new(60., 40., 300., 200.), I);
        assert_eq!(e.crop, Some(Rect::new(600., 400., 3000., 2000.)));
        assert_eq!(e.result(I), Size::new(300., 200.));
        // Back to nothing.
        let mut e = Edit::default();
        e.cut(Rect::new(0., 0., 6000., 4000.), I);
        e.resize(I, I);
        assert!(e.is_empty());
        assert!(!Edit { turn: 1, ..e }.is_precious());
    }

    #[test]
    fn turning_over_and_back() {
        let start = Edit {
            turn: 1,
            angle: 3.0,
            crop: Some(Rect::new(10., 200., 640., 480.)),
            ..Default::default()
        };
        for upside_down in [false, true] {
            let mut e = start.clone();
            e.turn_over(upside_down, I);
            assert!(e.flip && e.angle == -3.0 && e.suits(I));
            assert_ne!(e.crop, start.crop);
            e.turn_over(upside_down, I);
            assert_eq!(e, start);
        }
        // Both ways make half a turn.
        let mut e = Edit::default();
        e.turn_over(true, I);
        e.turn_over(false, I);
        assert_eq!(
            e,
            Edit {
                turn: 2,
                ..Default::default()
            }
        );
        // The upper left corner goes to the right.
        let mut e = Edit {
            turn: 1,
            ..Default::default()
        };
        let before = e.orient(Orientation::default()).to_stored(0.0, 0.2);
        e.turn_over(false, I);
        let after = e.orient(Orientation::default()).to_stored(1.0, 0.2);
        assert!((before.0 - after.0).abs() < 1e-9 && (before.1 - after.1).abs() < 1e-9);
    }

    #[test]
    fn straightening() {
        // Every corner of the result comes from inside of the image.
        for (w, h) in [(6000., 4000.), (4000., 6000.), (1000., 1000.), (9000., 300.)] {
            for a in [-45.0f32, -7.3, 0.1, 2.0, 30.0] {
                let f = straightened(Size::new(w, h), a);
                let (s, c) = (a as f64).to_radians().sin_cos();
                for (x, y) in [(f.w, f.h), (-f.w, f.h)] {
                    let (x, y) = (x / 2.0, y / 2.0);
                    let (u, v) = (x * c + y * s, -x * s + y * c);
                    assert!(
                        u.abs() <= w / 2.0 + 1e-3 && v.abs() <= h / 2.0 + 1e-3,
                        "{w} {h} {a}"
                    );
                }
            }
        }
        let mut e = Edit::default();
        e.cut(Rect::new(0., 0., 5000., 4000.), I);
        e.straighten(5.04, I);
        assert_eq!(e.angle, 5.0);
        assert!(e.suits(I), "{e:?}");
        assert!(e.is_precious() && e.recipe(Orientation::default()).unwrap().angle == 5.0);
        let mirrored = Orientation::default().flipped();
        assert_eq!(e.recipe(mirrored).unwrap().angle, -5.0);
        // There and back, also with turning in between.
        for turns in 0..4 {
            let mut e = Edit::default();
            e.cut(Rect::new(500., 200., 5000., 3500.), I);
            let start = e.clone();
            for a in (0..200).chain((0..200).rev()) {
                e.straighten(a as f32 / 10.0, I);
                assert!(e.suits(I));
            }
            assert_eq!(e, start);
            e.straighten(12.0, I);
            e.rotate(turns, I);
            e.turn_over(turns == 2, I);
            e.straighten(0.0, I);
            e.turn_over(turns == 2, I);
            e.rotate(4 - turns, I);
            assert_eq!(e, start, "{turns}");
        }
        let mut e = Edit::default();
        e.straighten(-0.01, I);
        assert!(e.is_empty() && e.angle.is_sign_positive());
    }

    #[test]
    fn a_replaced_file() {
        let e = Edit {
            crop: Some(Rect::new(5000., 0., 500., 500.)),
            ..Default::default()
        };
        assert!(e.suits(I) && !e.suits(Size::new(5000., 4000.)));
        assert!(!Edit { turn: 1, ..e }.suits(I));
    }

    #[test]
    fn placing_the_whole_image() {
        let mut e = Edit::default();
        let shown = Rect::new(10., 20., 300., 200.);
        assert_eq!(e.whole(shown, I), shown);
        e.cut(Rect::new(1000., 500., 300., 200.), I);
        assert_eq!(e.whole(shown, I), Rect::new(-990., -480., 6000., 4000.));
        // The right half: its right edge must stay covered.
        let mut e = Edit::default();
        e.cut(Rect::new(3001., 0., 2999., 4000.), I);
        let w = e.whole(Rect::new(0., 0., 1080., 1440.), I);
        assert!(w.right() >= 1080. && w.right() < 1082. && w.y == 0.);
    }

    #[test]
    fn boxes_and_names() {
        assert_eq!(fit_box(I, (640., 480.)), Size::new(640., 427.));
        assert_eq!(
            fit_box(Size::new(3000., 4000.), (640., 480.)),
            Size::new(480., 640.)
        );
        assert_eq!(copy_name("a.b.HEIC", |_| false), "a.b_edit.HEIC");
        assert_eq!(copy_name("x.cr3", |n| n == "x_edit.jpg"), "x_edit2.jpg");
        assert_eq!(copy_name("bez", |_| false), "bez_edit.jpg");
        assert!(can_save(I) && !can_save(Size::new(30000., 30000.)) && !can_save(Size::new(0., 5.)));
        let e = Edit {
            turn: 1,
            crop: Some(Rect::new(0., 0., 640., 480.)),
            ..Default::default()
        };
        assert_eq!(e.describe().unwrap(), "turned right, crop 640 × 480");
        assert_eq!(Edit::default().describe(), None);
    }

    fn p(x: f64, y: f64) -> Point {
        Point::new(x, y)
    }

    #[test]
    fn freehand() {
        let mut c = Cropper::new(I);
        assert_eq!(c.grip(p(3000., 2000.), 40.), Grip::New);
        assert_eq!(c.grip(p(10., 2000.), 40.), Grip::Side(-1, 0));
        c.down(p(3000., 2000.), 40.);
        c.drag(p(1000., 1000.));
        c.up(4.);
        assert_eq!(c.rect(), Rect::new(1000., 1000., 2000., 1000.));
        // Moving stops at the border of the image.
        c.down(p(2000., 1500.), 40.);
        c.drag(p(-9000., 1600.));
        c.up(4.);
        assert_eq!(c.rect(), Rect::new(0., 1100., 2000., 1000.));
        // The right side.
        c.down(p(2000., 1500.), 40.);
        c.drag(p(2500., 100.));
        c.up(4.);
        assert_eq!(c.rect(), Rect::new(0., 1100., 2500., 1000.));
        // A mere click does not lose the rectangle.
        c.down(p(5000., 3500.), 40.);
        c.up(4.);
        c.down(p(5000., 3500.), 40.);
        c.drag(p(5001., 3501.));
        c.up(4.);
        assert_eq!(c.rect(), Rect::new(0., 1100., 2500., 1000.));
        c.nudge(-5., 1.);
        assert_eq!(c.rect(), Rect::new(0., 1101., 2500., 1000.));
    }

    #[test]
    fn ratio_holds_and_stays_inside() {
        let mut c = Cropper::new(I);
        assert!(c.set_shape(Shape::Ratio(3., 4.)));
        assert_eq!(c.rect(), Rect::new(1500., 0., 3000., 4000.));
        for (from, to) in [
            ((1500., 0.), (2000., 900.)),
            ((4500., 4000.), (9000., 9000.)),
            ((4000., 2000.), (100., 2100.)),
            ((3000., 3900.), (3000., 9000.)),
            ((5900., 100.), (-50., 3000.)),
        ] {
            c.down(p(from.0, from.1), 60.);
            c.drag(p(to.0, to.1));
            c.up(4.);
            let r = c.rect();
            assert!((r.w / r.h - 0.75).abs() < 0.01, "{r:?}");
            assert!(
                r.x >= 0. && r.y >= 0. && r.right() <= 6000. && r.bottom() <= 4000.,
                "{r:?}"
            );
        }
        assert!(c.swap());
        assert_eq!(c.shape(), Shape::Ratio(4., 3.));
    }

    #[test]
    fn fixed_pixels() {
        let mut c = Cropper::new(Size::new(1000., 700.));
        assert!(!c.set_shape(Shape::Pixels(1024., 768.)));
        assert!(c.set_shape(Shape::Pixels(640., 480.)));
        assert_eq!(c.rect(), Rect::new(180., 110., 640., 480.));
        c.down(p(900., 690.), 10.);
        c.drag(p(990., 690.));
        c.up(4.);
        assert_eq!(c.rect(), Rect::new(360., 220., 640., 480.));
        assert!(c.swap());
        assert_eq!((c.rect().w, c.rect().h), (480., 640.));
    }

    #[test]
    fn rounding_never_reaches_out_of_the_image() {
        for h in 2000..2600 {
            let mut c = Cropper::new(Size::new(8000.0, h as f64));
            for s in [
                Shape::Ratio(16.0, 9.0),
                Shape::Ratio(3.0, 4.0),
                Shape::Ratio(9.0, 16.0),
            ] {
                c.set_shape(s);
                let r = c.rect();
                c.down(Point::new(r.right(), r.bottom()), 5.0);
                c.drag(Point::new(r.x + 90.0, r.y + 90.0));
                c.up(1.0);
                let r = c.rect();
                c.down(Point::new(r.right(), r.bottom()), 5.0);
                c.drag(Point::new(9000.0, 9000.0));
                c.up(1.0);
                let m = c.rect();
                c.down(Point::new(m.x + m.w / 2.0, m.y + m.h / 2.0), 5.0);
                c.drag(Point::new(0.0, 0.0));
                c.up(1.0);
                c.set_shape(Shape::Free);
                let r = c.rect();
                assert!(r.x >= 0.0 && r.y >= 0.0 && r.right() <= 8000.0 && r.bottom() <= h as f64);
            }
        }
    }

    #[test]
    fn placement_follows_every_change() {
        let stored = Size::new(600.0, 400.0);
        for v in 1..=8 {
            let o = Orientation::from_exif(v);
            let image = o.apply(stored);
            let mut e = Edit::default();
            let at = |e: &Edit, p: Point| e.placement(stored, o).apply(p);
            // Without changes it is only the orientation of the file.
            let p = Point::new(150.0, 100.0);
            let q = at(&e, p);
            let (u, w) = o.to_stored(q.x / image.w, q.y / image.h);
            assert!(Point::new(u * 600.0, w * 400.0).distance(p) < 1e-9, "{v}");

            e.rotate(1, image);
            assert!(at(&e, p).distance(Point::new(image.h - q.y, q.x)) < 1e-9, "{v}");
            e.turn_over(false, image);
            assert!(at(&e, p).distance(Point::new(q.y, q.x)) < 1e-9, "{v}");
            // The middle stays in the middle.
            e.straighten(10.0, image);
            let r = e.result(image);
            let m = at(&e, Point::new(300.0, 200.0));
            assert!(m.distance(r.center()) < 1e-9, "{v} {m:?}");
            let before = at(&e, p);
            e.cut(Rect::new(20.0, 30.0, 100.0, 80.0), image);
            assert!(at(&e, p).distance(Point::new(before.x - 20.0, before.y - 30.0)) < 1e-9);
            e.resize(Size::new(200.0, 160.0), image);
            let (a, b) = (
                at(&e, p),
                Point::new((before.x - 20.0) * 2.0, (before.y - 30.0) * 2.0),
            );
            assert!(a.distance(b) < 1e-9, "{v}");
        }
    }

    #[test]
    fn canvas_around_the_image() {
        let image = Size::new(300.0, 200.0);
        let mut e = Edit::default();
        e.extend(Rect::new(-50.0, -10.0, 400.0, 220.0), [255; 3], image);
        e.settle(image);
        assert_eq!(e.result(image), Size::new(400.0, 220.0));
        assert!(e.suits(image) && !e.suits(Size::new(301.0, 200.0)));
        // On the screen the image takes only its part.
        let w = e.whole(Rect::new(0.0, 0.0, 800.0, 440.0), image);
        assert_eq!(w, Rect::new(100.0, 20.0, 600.0, 400.0));
        let mut t = e.clone();
        t.rotate(1, image);
        assert_eq!(t.crop, Some(Rect::new(-10.0, -50.0, 220.0, 400.0)));
        t.rotate(3, image);
        assert_eq!(t, e);
        t.turn_over(true, image);
        t.turn_over(true, image);
        assert_eq!((t.crop, t.canvas), (e.crop, e.canvas));
        // Straightening makes the image smaller, the space around stays.
        t.straighten(5.0, image);
        let f = t.frame(image);
        assert_eq!(t.crop, Some(Rect::new(-50.0, -10.0, f.w + 100.0, f.h + 20.0)));
        t.straighten(0.0, image);
        assert_eq!(t.crop, e.crop);
        // Cut to the image alone there is nothing to fill, and in the space nothing breaks.
        let mut c = e.clone();
        c.cut(Rect::new(50.0, 10.0, 300.0, 200.0), image);
        assert_eq!((c.crop, c.canvas), (None, None));
        let mut c = e.clone();
        c.cut(Rect::new(5.0, 5.0, 20.0, 20.0), image);
        assert_eq!(c.crop, Some(Rect::new(-45.0, -5.0, 20.0, 20.0)));
        assert!(c.canvas.is_some());
        c.straighten(20.0, image);
        assert!(c.result(image).w >= 1.0);
        e.cut(Rect::new(0.0, 0.0, 9999.0, 9999.0), image);
        assert_eq!(e.result(image), Size::new(400.0, 220.0));
    }
}
