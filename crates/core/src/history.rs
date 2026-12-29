//! Changes of a photo as they are kept between starts, with all steps that led to them. The
//! photo itself is never written.

use crate::edit::Edit;
use crate::geom::{Affine, Point, Rect, Size};
use crate::lang::{fill, tr};
use crate::look::{Control, Curve, Tone};
use crate::mark::{Figure, Mark};
use crate::retouch::{Kind, Stroke};
use std::collections::HashMap;
use std::fmt::Write;
use std::sync::Arc;

const HEAD: &str = "svif-edits 1";

/// Tells whether a file is still the same one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stamp {
    pub size: u64,
    /// Nanoseconds since 1970, zero is unknown.
    pub modified: u64,
    /// The number of the file on its disk, it stays when the file is renamed. Zero is unknown.
    pub inode: u64,
}

impl Stamp {
    pub fn same_content(&self, o: &Stamp) -> bool {
        self.size == o.size && (self.modified == o.modified || self.modified == 0 || o.modified == 0)
    }

    /// The same content, and nothing speaks against the same file.
    pub fn may_be(&self, o: &Stamp) -> bool {
        self.same_content(o) && (self.inode == 0 || o.inode == 0 || self.inode == o.inode)
    }

    /// The same file, although its name is different.
    pub fn same_file(&self, o: &Stamp) -> bool {
        *self == *o && self.inode != 0 && self.modified != 0
    }
}

/// SHA-256 of everything in a file. It tells the same photo on another disk or after it came back
/// from a backup, where its number is new.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ContentHash(pub [u8; 32]);

impl ContentHash {
    fn show(&self) -> String {
        self.0.iter().fold(String::new(), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
    }

    fn parse(s: &str) -> Option<ContentHash> {
        let digits: Vec<u8> = s
            .chars()
            .map(|c| Some(c.to_digit(16)? as u8))
            .collect::<Option<_>>()?;
        let mut out = [0; 32];
        (digits.len() == 64).then(|| {
            for (o, d) in out.iter_mut().zip(digits.chunks(2)) {
                *o = d[0] * 16 + d[1];
            }
            ContentHash(out)
        })
    }
}

/// The oldest steps of a photo are forgotten.
const STEPS: usize = 500;

/// All steps of one photo.
#[derive(Clone, Debug, PartialEq)]
pub struct Past {
    pub stamp: Stamp,
    /// What was in the file with this stamp. None until somebody had time to read it all.
    pub hash: Option<ContentHash>,
    /// The disk with the file, known together with the hash. Names of cards are often the same.
    pub disk: Option<u128>,
    /// The record waited under a second name made from this stamp. Not written.
    pub waited: Option<Stamp>,
    /// The first one is what the oldest remembered step started from. Never empty.
    states: Vec<Edit>,
    /// The present state. Those behind it were taken back.
    at: usize,
    /// Moves of one drag make one step. Zero never joins.
    gesture: u64,
}

/// What a change did to the list of steps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pushed {
    Nothing,
    New,
    /// A part of the last step.
    Joined,
    /// The drag came back to where it began, its step is gone.
    Cancelled,
}

impl Past {
    pub fn new(stamp: Stamp) -> Past {
        Past {
            stamp,
            hash: None,
            disk: None,
            waited: None,
            states: vec![Edit::default()],
            at: 0,
            gesture: 0,
        }
    }

    /// The steps belong to this version of the file from now on.
    pub fn set_stamp(&mut self, stamp: Stamp) {
        if self.stamp != stamp {
            self.stamp = stamp;
            self.hash = None;
            self.disk = None;
        }
    }

    pub fn now(&self) -> &Edit {
        &self.states[self.at]
    }

    pub fn states(&self) -> &[Edit] {
        &self.states
    }

    pub fn at(&self) -> usize {
        self.at
    }

    /// Nothing worth remembering.
    pub fn is_blank(&self) -> bool {
        self.states.len() == 1 && self.states[0].is_empty()
    }

    pub fn push(&mut self, after: Edit, gesture: u64) -> Pushed {
        if *self.now() == after {
            return Pushed::Nothing;
        }
        let joins = gesture != 0 && gesture == self.gesture && self.at > 0;
        self.states.truncate(self.at + 1);
        if joins && self.states[self.at - 1] == after {
            self.states.pop();
            self.at -= 1;
            self.gesture = 0;
            return Pushed::Cancelled;
        }
        if joins {
            self.states[self.at] = after;
            return Pushed::Joined;
        }
        self.states.push(after);
        if self.states.len() > STEPS + 1 {
            self.states.remove(0);
        }
        self.at = self.states.len() - 1;
        self.gesture = gesture;
        Pushed::New
    }

    /// Puts the steps of an earlier history of the same photo before these.
    pub fn follow(&mut self, mut older: Past) {
        older.states.truncate(older.at + 1);
        // They may already be there.
        if older.is_blank() || self.states.starts_with(&older.states) {
            return;
        }
        let skip = usize::from(older.now() == &self.states[0]);
        self.at += older.states.len() - skip;
        older.states.extend(self.states.drain(skip..));
        let extra = older.states.len().saturating_sub(STEPS + 1).min(self.at);
        older.states.drain(..extra);
        self.at -= extra;
        self.states = older.states;
    }

    /// Back or forward. A later drag makes a step of its own.
    pub fn go(&mut self, i: usize) {
        self.at = i.min(self.states.len() - 1);
        self.gesture = 0;
    }

    /// Healing found its source. All states get it, so that going back and forth does not look
    /// for another one.
    pub fn replace_stroke(&mut self, old: &Arc<Stroke>, new: &Arc<Stroke>) {
        for s in self.states.iter_mut().flat_map(|e| &mut e.strokes) {
            if Arc::ptr_eq(s, old) {
                *s = new.clone();
            }
        }
    }

    /// Names of all states for the user.
    pub fn names(&self) -> Vec<String> {
        let t = tr();
        let first = if self.states[0].is_empty() {
            t.history_original
        } else {
            t.history_older
        };
        let steps = self.states.windows(2).map(|w| step_name(&w[0], &w[1]));
        std::iter::once(first.to_string()).chain(steps).collect()
    }
}

/// The beginning of a record, enough to know what it belongs to.
#[derive(Clone, Debug, PartialEq)]
pub struct Head {
    pub path: Vec<u8>,
    pub stamp: Stamp,
    pub hash: Option<ContentHash>,
    pub disk: Option<u128>,
    /// Whether the present state changes anything.
    pub edited: bool,
}

/// A long number made of a name.
pub fn number(name: &[u8]) -> u128 {
    let mut h: u128 = 0x6c62272e07bb014262b821756295c58d;
    for b in name {
        h = (h ^ *b as u128).wrapping_mul(0x0000000001000000000000000000013b);
    }
    h
}

/// The name of the record of a photo, so that it is found without a list.
pub fn file_name(path: &[u8]) -> String {
    format!("{:032x}.txt", number(path))
}

fn sum(s: &str) -> u64 {
    s.bytes().fold(0xcbf29ce484222325, |h, b| {
        (h ^ b as u64).wrapping_mul(0x100000001b3)
    })
}

/// One word without spaces.
fn word(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len());
    for c in b {
        if c.is_ascii_graphic() && *c != b'%' {
            s.push(*c as char);
        } else {
            let _ = write!(s, "%{c:02x}");
        }
    }
    s
}

fn unword(s: &str) -> Option<Vec<u8>> {
    let mut out = vec![];
    let mut b = s.bytes();
    while let Some(c) = b.next() {
        out.push(if c == b'%' {
            let mut digit = || (b.next()? as char).to_digit(16);
            (digit()? * 16 + digit()?) as u8
        } else {
            c
        });
    }
    Some(out)
}

fn list(v: &[f64]) -> String {
    let v: Vec<String> = v.iter().map(f64::to_string).collect();
    v.join(",")
}

fn numbers<const N: usize>(s: &str) -> Option<[f64; N]> {
    let mut v = [0.0; N];
    let mut parts = s.split(',');
    for x in &mut v {
        *x = parts.next()?.parse().ok().filter(|v: &f64| v.is_finite())?;
    }
    parts.next().is_none().then_some(v)
}

fn point(s: &str) -> Option<Point> {
    numbers(s).map(|[x, y]| Point::new(x, y))
}
fn drawn(s: &str) -> Option<Rect> {
    numbers(s).map(|[x, y, w, h]| Rect::new(x, y, w, h))
}
fn rectangle(s: &str) -> Option<Rect> {
    // A part of a picture, not any four numbers: later code counts on a real rectangle.
    const FAR: f64 = 1.0e7;
    numbers(s)
        .filter(|[x, y, w, h]| {
            x.abs() < FAR && y.abs() < FAR && (1.0..FAR).contains(w) && (1.0..FAR).contains(h)
        })
        .map(|[x, y, w, h]| Rect::new(x, y, w, h))
}
fn size(s: &str) -> Option<Size> {
    numbers(s)
        .filter(|v| v.iter().all(|s| (1.0..1.0e6).contains(s)))
        .map(|[w, h]| Size::new(w, h))
}
fn color(s: &str) -> Option<[u8; 3]> {
    let mut p = s.split(',').map(|v| v.parse().ok());
    Some([p.next()??, p.next()??, p.next()??])
}
fn show_point(p: &Point) -> String {
    list(&[p.x, p.y])
}
fn show_rect(r: &Rect) -> String {
    list(&[r.x, r.y, r.w, r.h])
}
fn show_color(c: [u8; 3]) -> String {
    format!("{},{},{}", c[0], c[1], c[2])
}

fn show_stroke(t: &Stroke) -> String {
    let kind = match t.kind {
        Kind::Heal => "heal",
        Kind::Clone => "clone",
        Kind::RedEye => "red-eye",
    };
    let from = t.from.as_ref().map_or("-".into(), show_point);
    let mut s = format!("s {kind} {} {from}", t.radius);
    for p in &t.points {
        let _ = write!(s, " {}", show_point(p));
    }
    s
}

fn stroke<'a>(mut w: impl Iterator<Item = &'a str>) -> Option<Stroke> {
    let kind = match w.next()? {
        "heal" => Kind::Heal,
        "clone" => Kind::Clone,
        "red-eye" => Kind::RedEye,
        _ => return None,
    };
    let [radius] = numbers(w.next()?)?;
    let from = match w.next()? {
        "-" => None,
        p => Some(point(p)?),
    };
    let points: Vec<Point> = w.map(point).collect::<Option<_>>()?;
    (radius > 0.0 && !points.is_empty()).then_some(Stroke {
        kind,
        points,
        radius,
        from,
    })
}

fn show_mark(m: &Mark) -> String {
    let p = m.place;
    let mut s = format!(
        "m {} {} {} {} ",
        list(&[p.a, p.b, p.c, p.d, p.tx, p.ty]),
        m.width,
        show_color(m.color),
        if m.filled { "filled" } else { "line" },
    );
    let _ = match &m.figure {
        Figure::Pen(v) => {
            s.push_str("pen");
            v.iter().try_for_each(|p| write!(s, " {}", show_point(p)))
        }
        Figure::Line(a, b) => write!(s, "line {} {}", show_point(a), show_point(b)),
        Figure::Arrow(a, b) => write!(s, "arrow {} {}", show_point(a), show_point(b)),
        Figure::Box(r) => write!(s, "box {}", show_rect(r)),
        Figure::Oval(r) => write!(s, "oval {}", show_rect(r)),
        Figure::Text { at, text, size } => {
            let size = list(&[size.w, size.h]);
            write!(s, "text {} {size} {}", show_point(at), word(text.as_bytes()))
        }
    };
    s
}

fn mark<'a>(mut w: impl Iterator<Item = &'a str>) -> Option<Mark> {
    let place = Affine::new(numbers(w.next()?)?);
    let [width] = numbers(w.next()?)?;
    let color = color(w.next()?)?;
    let filled = w.next()? == "filled";
    let figure = match w.next()? {
        "pen" => Figure::Pen(w.map(point).collect::<Option<_>>()?),
        "line" => Figure::Line(point(w.next()?)?, point(w.next()?)?),
        "arrow" => Figure::Arrow(point(w.next()?)?, point(w.next()?)?),
        // A box may be flat and letters small, unlike a part of the picture that is cut out.
        "box" => Figure::Box(drawn(w.next()?)?),
        "oval" => Figure::Oval(drawn(w.next()?)?),
        "text" => Figure::Text {
            at: point(w.next()?)?,
            size: numbers(w.next()?).map(|[w, h]| Size::new(w, h))?,
            text: String::from_utf8(unword(w.next()?)?).ok()?,
        },
        _ => return None,
    };
    Some(Mark {
        figure,
        place,
        width,
        color,
        filled,
    })
}

/// Things shared by many states are written once, states have only their numbers. Neighbours
/// make a range, because every stroke is in all states after it.
struct Pool<T> {
    known: HashMap<*const T, usize>,
}

impl<T> Pool<T> {
    fn refer(&mut self, v: &[Arc<T>], out: &mut String, show: impl Fn(&T) -> String) -> String {
        let mut ranges: Vec<(usize, usize)> = vec![];
        for x in v {
            let next = self.known.len();
            let i = *self.known.entry(Arc::as_ptr(x)).or_insert_with(|| {
                out.push_str(&show(x));
                out.push('\n');
                next
            });
            match ranges.last_mut() {
                Some(r) if r.1 + 1 == i => r.1 = i,
                _ => ranges.push((i, i)),
            }
        }
        let v: Vec<String> = ranges.iter().map(|r| format!("{}-{}", r.0, r.1)).collect();
        v.join(",")
    }
}

fn referred<T>(s: &str, all: &[Arc<T>]) -> Option<Vec<Arc<T>>> {
    let mut v = vec![];
    for r in s.split(',') {
        let (a, b) = r.split_once('-')?;
        v.extend_from_slice(all.get(a.parse().ok()?..=b.parse().ok()?)?);
    }
    Some(v)
}

fn show_curve(c: &Curve) -> String {
    let v: Vec<String> = c.points().iter().map(|p| format!("{},{}", p.0, p.1)).collect();
    v.join(";")
}

fn curve(s: &str) -> Option<Curve> {
    let v: Vec<(f32, f32)> = s
        .split(';')
        .map(|p| {
            let (x, y) = p.split_once(',')?;
            Some((x.parse().ok()?, y.parse().ok()?))
        })
        .collect::<Option<_>>()?;
    Curve::from_points(&v)
}

fn show_state(e: &Edit) -> String {
    let mut s = String::new();
    let mut add = |k: &str, v: String| {
        let _ = write!(s, " {k}={v}");
    };
    if e.flip {
        add("flip", "1".into());
    }
    if e.turn != 0 {
        add("turn", e.turn.to_string());
    }
    if e.angle != 0.0 {
        add("angle", e.angle.to_string());
    }
    if let Some(r) = &e.crop {
        add("crop", show_rect(r));
    }
    if let Some((r, a)) = &e.chosen {
        add("chosen", format!("{},{a}", show_rect(r)));
    }
    if let Some(v) = e.size {
        add("size", list(&[v.w, v.h]));
    }
    if let Some(v) = e.made_for {
        add("made-for", list(&[v.w, v.h]));
    }
    if let Some(c) = e.canvas {
        add("canvas", show_color(c));
    }
    for (i, c) in Control::ALL.iter().enumerate() {
        if e.look.get(*c) != c.range().2 {
            add(&format!("c{i}"), e.look.get(*c).to_string());
        }
    }
    for (i, c) in e.look.curves.iter().enumerate() {
        if *c != Curve::default() {
            add(&format!("curve{i}"), show_curve(c));
        }
    }
    match e.look.tone {
        Tone::Color => {}
        Tone::Mono => add("tone", "mono".into()),
        Tone::Sepia => add("tone", "sepia".into()),
    }
    if e.look.negative {
        add("negative", "1".into());
    }
    s
}

fn state<'a>(
    words: impl Iterator<Item = &'a str>,
    strokes: &[Arc<Stroke>],
    marks: &[Arc<Mark>],
) -> Option<Edit> {
    let mut e = Edit::default();
    for w in words {
        let (k, v) = w.split_once('=')?;
        match k {
            "flip" => e.flip = true,
            "turn" => e.turn = v.parse().ok().filter(|t| *t < 4)?,
            "angle" => e.angle = Some(numbers::<1>(v)?[0] as f32).filter(|a| a.abs() <= 360.0)?,
            "crop" => e.crop = Some(rectangle(v)?),
            "chosen" => {
                let [x, y, w, h, a] = numbers(v)?;
                e.chosen = Some((Rect::new(x, y, w, h), a as f32));
            }
            "size" => e.size = Some(size(v)?),
            "made-for" => e.made_for = Some(size(v)?),
            "canvas" => e.canvas = Some(color(v)?),
            "tone" => e.look.tone = if v == "mono" { Tone::Mono } else { Tone::Sepia },
            "negative" => e.look.negative = true,
            "strokes" => e.strokes = referred(v, strokes)?,
            "marks" => e.marks = referred(v, marks)?,
            _ => {
                if let Some(i) = k.strip_prefix("curve") {
                    *e.look.curves.get_mut(i.parse::<usize>().ok()?)? = curve(v)?;
                } else {
                    let i: usize = k.strip_prefix('c')?.parse().ok()?;
                    *e.look.values.get_mut(i)? = numbers::<1>(v)?[0] as f32;
                }
            }
        }
    }
    e.look.settle();
    Some(e)
}

impl Past {
    /// `path` is the photo it belongs to, in bytes, because it does not have to be a valid text.
    pub fn to_text(&self, path: &[u8]) -> String {
        let mut s = format!(
            "{HEAD}\npath {}\nfile {} {} {}{}\nstate {}\n",
            word(path),
            self.stamp.size,
            self.stamp.modified,
            self.stamp.inode,
            // Older versions do not look for it.
            self.hash.map_or(String::new(), |h| format!(
                " {}{}",
                h.show(),
                self.disk.map_or(String::new(), |d| format!(" {d:032x}"))
            )),
            if self.now().is_empty() { "empty" } else { "edited" },
        );
        let mut strokes = Pool {
            known: HashMap::new(),
        };
        let mut marks = Pool {
            known: HashMap::new(),
        };
        for e in &self.states {
            let t = strokes.refer(&e.strokes, &mut s, show_stroke);
            let m = marks.refer(&e.marks, &mut s, show_mark);
            let _ = write!(s, "e{}", show_state(e));
            for (k, v) in [("strokes", t), ("marks", m)] {
                if !v.is_empty() {
                    let _ = write!(s, " {k}={v}");
                }
            }
            s.push('\n');
        }
        let _ = writeln!(s, "at {}", self.at);
        let _ = writeln!(s, "sum {:016x}", sum(&s));
        s
    }

    /// None when the text is damaged, incomplete or from another version of Svif.
    pub fn parse(text: &str) -> Option<(Vec<u8>, Past)> {
        let body = text.strip_suffix('\n')?;
        let (body, last) = body.split_at(body.rfind('\n')? + 1);
        if u64::from_str_radix(last.strip_prefix("sum ")?, 16) != Ok(sum(body)) {
            return None;
        }
        let head = Head::parse(body)?;
        let (mut strokes, mut marks, mut states) = (vec![], vec![], vec![]);
        let mut at = 0;
        for l in body.lines().skip(4) {
            let mut w = l.split(' ');
            match w.next()? {
                "s" => strokes.push(Arc::new(stroke(w)?)),
                "m" => marks.push(Arc::new(mark(w)?)),
                "e" => states.push(state(w, &strokes, &marks)?),
                "at" => at = w.next()?.parse().ok()?,
                _ => return None,
            }
        }
        let past = Past {
            stamp: head.stamp,
            hash: head.hash,
            disk: head.disk,
            waited: None,
            states,
            at,
            gesture: 0,
        };
        (at < past.states.len()).then_some((head.path, past))
    }
}

impl Head {
    /// Only the beginning of the file is needed.
    pub fn parse(text: &str) -> Option<Head> {
        let mut l = text.lines();
        if l.next()? != HEAD {
            return None;
        }
        let path = unword(l.next()?.strip_prefix("path ")?)?;
        let mut words = l.next()?.strip_prefix("file ")?.split(' ');
        let mut n = || words.next()?.parse().ok();
        let stamp = Stamp {
            size: n()?,
            modified: n()?,
            inode: n()?,
        };
        let hash = words.next().and_then(ContentHash::parse);
        let disk = words.next().and_then(|w| u128::from_str_radix(w, 16).ok());
        let edited = l.next()?.strip_prefix("state ")? == "edited";
        Some(Head {
            path,
            stamp,
            hash,
            disk,
            edited,
        })
    }
}

/// Name of a slider.
pub fn control_name(c: Control) -> &'static str {
    let t = tr();
    match c {
        Control::Exposure => t.exposure_light,
        Control::Contrast => t.contrast,
        Control::Highlights => t.highlights,
        Control::Shadows => t.shadows,
        Control::Temperature => t.temperature,
        Control::Tint => t.tint,
        Control::Saturation => t.saturation,
        Control::Vibrance => t.vibrance,
        Control::Black => t.level_black,
        Control::Middle => t.level_middle,
        Control::White => t.level_white,
        Control::Sharpness => t.sharpness,
        Control::Noise => t.noise,
    }
}

/// Value of a slider for the user.
pub fn control_value(c: Control, v: f32) -> String {
    let s = if c == Control::Exposure {
        format!("{:.2}", v / 100.0).replace('.', tr().decimal_separator)
    } else {
        format!("{v:.0}")
    };
    s.replace('-', "−")
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

/// The name without the explanation behind it.
fn short(s: &str) -> String {
    s.split(',').next().unwrap_or(s).to_string()
}

fn mark_name(m: &Mark) -> String {
    let t = tr();
    match &m.figure {
        Figure::Pen(_) => short(t.tool_pen),
        Figure::Line(..) => short(t.tool_line),
        Figure::Arrow(..) => short(t.tool_arrow),
        Figure::Box(_) => short(t.tool_box),
        Figure::Oval(_) => short(t.tool_oval),
        Figure::Text { text, .. } => {
            let line = text.lines().next().unwrap_or("");
            let mut s: String = line.chars().take(24).collect();
            if s.len() < text.len() {
                s.push('…');
            }
            format!("{}: {s}", short(t.tool_text))
        }
    }
}

/// The first mark of `a` that is not in `b`.
fn missing<'a>(a: &'a [Arc<Mark>], b: &[Arc<Mark>]) -> Option<&'a Arc<Mark>> {
    a.iter().find(|m| !b.contains(m))
}

/// What happened between two states.
pub fn step_name(a: &Edit, b: &Edit) -> String {
    let t = tr();
    if b.is_empty() && a.is_precious() {
        return t.history_back.into();
    }
    if b.strokes.len() > a.strokes.len() {
        return short(match b.strokes[b.strokes.len() - 1].kind {
            Kind::Heal => t.tool_heal,
            Kind::Clone => t.tool_clone,
            Kind::RedEye => t.tool_red_eye,
        });
    }
    if b.strokes.len() < a.strokes.len() {
        return t.history_less.into();
    }
    if a.marks != b.marks {
        let (gone, new) = (missing(&a.marks, &b.marks), missing(&b.marks, &a.marks));
        let name = |m: Option<&Arc<Mark>>| m.map_or(t.draw.to_string(), |m| mark_name(m));
        return match (b.marks.len() as isize - a.marks.len() as isize).signum() {
            1 => name(new),
            -1 => fill(t.history_removed, &[("what", &name(gone))]),
            _ => fill(t.history_changed, &[("what", &name(new))]),
        };
    }
    if a.flip != b.flip {
        return capital(t.turned_over);
    }
    if a.turn != b.turn {
        return capital(match (b.turn + 4 - a.turn) % 4 {
            1 => t.turned_right,
            2 => t.turned_around,
            _ => t.turned_left,
        });
    }
    if a.angle != b.angle {
        let v = format!("{:.1}", b.angle).replace('.', t.decimal_separator);
        return format!("{} {}°", t.straighten, v.replace('-', "−"));
    }
    if a.crop != b.crop || a.canvas != b.canvas {
        let text = if b.canvas.is_some() {
            t.on_canvas
        } else {
            t.cropped
        };
        return b.crop.map_or(t.whole_image.into(), |c| {
            capital(&fill(text, &[("w", &c.w), ("h", &c.h)]))
        });
    }
    if a.size != b.size {
        return b.size.map_or(t.history_full_size.into(), |s| {
            capital(&fill(t.resized, &[("w", &s.w), ("h", &s.h)]))
        });
    }
    if b.look.is_empty() {
        return t.history_look_reset.into();
    }
    if a.look.tone != b.look.tone {
        return match b.look.tone {
            Tone::Color => t.tone_color,
            Tone::Mono => t.tone_mono,
            Tone::Sepia => t.tone_sepia,
        }
        .into();
    }
    if a.look.negative != b.look.negative {
        return t.negative.into();
    }
    let other: Vec<Control> = Control::ALL
        .into_iter()
        .filter(|c| a.look.get(*c) != b.look.get(*c))
        .collect();
    match other[..] {
        [] if a.look.curves != b.look.curves => t.curve.into(),
        [c] => format!("{} {}", control_name(c), control_value(c, b.look.get(c))),
        _ => capital(t.look_changed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMAGE: Size = Size::new(4000.0, 3000.0);

    const PATH: &str = "/Fotky/Léto 100 %/a\nb.jpg";

    fn record(states: Vec<Edit>) -> Past {
        Past {
            gesture: 0,
            stamp: Stamp {
                size: 5,
                modified: 1_800_000_000_123_456_789,
                inode: 77,
            },
            hash: None,
            disk: None,
            waited: None,
            at: states.len() - 1,
            states,
        }
    }

    #[test]
    fn the_hash_is_optional() {
        let mut p = record(many());
        let old = p.to_text(PATH.as_bytes());
        assert_eq!(Past::parse(&old).unwrap().1.hash, None);
        p.hash = Some(ContentHash(std::array::from_fn(|i| i as u8 * 7)));
        let alone = Past::parse(&p.to_text(PATH.as_bytes())).unwrap().1;
        assert_eq!((alone.hash, alone.disk), (p.hash, None));
        p.disk = Some(0xab);
        let new = p.to_text(PATH.as_bytes());
        assert_eq!(Past::parse(&new).unwrap(), (PATH.as_bytes().to_vec(), p.clone()));
        assert_eq!(Head::parse(&new).unwrap().hash, p.hash);
        // The rest of the line is the same, that is what older versions read.
        let line = |s: &str| s.lines().nth(2).unwrap().to_string();
        assert!(line(&new).starts_with(&format!("{} ", line(&old))));
        for bad in ["", "12", "xy", &"é".repeat(32), &"0".repeat(65)] {
            assert_eq!(ContentHash::parse(bad), None);
        }
        // Another version of the file has another content.
        let stamp = p.stamp;
        p.set_stamp(stamp);
        assert!(p.hash.is_some());
        p.set_stamp(Stamp { inode: 1, ..stamp });
        assert!(p.hash.is_none());
    }

    fn many() -> Vec<Edit> {
        let mut v = vec![Edit::default()];
        let mut step = |f: &dyn Fn(&mut Edit)| {
            let mut e = v[v.len() - 1].clone();
            f(&mut e);
            e.settle(IMAGE);
            v.push(e);
        };
        let p = Point::new;
        let heal = |x: f64, from| {
            Arc::new(Stroke {
                kind: Kind::Heal,
                points: vec![p(x, 0.1), p(x / 3.0, -2.5e-7)],
                radius: 12.345678901234567,
                from,
            })
        };
        let draw = |figure| {
            Arc::new(Mark {
                figure,
                place: Affine::turn(33.3).then(Affine::shift(0.1, 1e9)),
                width: 7.1,
                color: [1, 2, 255],
                filled: true,
            })
        };
        step(&|e| e.rotate(1, IMAGE));
        step(&|e| e.turn_over(true, IMAGE));
        step(&|e| e.straighten(-3.3, IMAGE));
        step(&|e| e.cut(Rect::new(10.0, 20.0, 1000.0, 700.0), IMAGE));
        step(&|e| e.resize(Size::new(500.0, 350.0), IMAGE));
        step(&|e| e.look.set(Control::Exposure, -120.0));
        step(&|e| {
            e.look.curves[2].add(0.3, 0.41);
        });
        step(&|e| e.look.tone = Tone::Sepia);
        step(&|e| e.look.negative = true);
        step(&|e| e.strokes.push(heal(1.0, None)));
        step(&|e| e.strokes.push(heal(2.0, Some(p(-5.0, 6.0)))));
        step(&|e| e.marks.push(draw(Figure::Pen(vec![p(1.0, 2.0)]))));
        step(&|e| e.marks.push(draw(Figure::Arrow(p(1.0, 2.0), p(3.0, 4.0)))));
        step(&|e| e.marks.push(draw(Figure::Line(p(1.0, 2.0), p(3.0, 4.0)))));
        step(&|e| e.marks.push(draw(Figure::Box(Rect::new(1.0, 2.0, 3.0, 4.0)))));
        step(&|e| e.marks.push(draw(Figure::Oval(Rect::new(1.0, 2.0, 3.0, 4.0)))));
        step(&|e| {
            e.marks.push(draw(Figure::Text {
                at: p(5.0, 5.0),
                text: "Žluťoučký kůň\n100 % = x".into(),
                size: Size::new(9.0, 9.0),
            }))
        });
        step(&|e| {
            e.marks.remove(1);
        });
        step(&|e| Arc::make_mut(&mut e.marks[0]).width = 9.0);
        step(&|e| e.extend(Rect::new(-10.0, -10.0, 900.0, 900.0), [9, 8, 7], IMAGE));
        step(&|e| *e = Edit::default());
        v
    }

    #[test]
    fn everything_comes_back() {
        let mut r = record(many());
        for at in [0, 5, r.states.len() - 1] {
            r.at = at;
            let text = r.to_text(PATH.as_bytes());
            assert_eq!(Past::parse(&text), Some((PATH.into(), r.clone())));
            let h = Head::parse(&text).unwrap();
            assert_eq!((h.path, h.stamp, h.edited), (PATH.into(), r.stamp, at == 5));
        }
        // Strokes are shared again, otherwise long histories would take a lot of memory.
        let r = Past::parse(&r.to_text(b"a")).unwrap().1;
        assert!(Arc::ptr_eq(&r.states[10].strokes[0], &r.states[15].strokes[0]));
    }

    #[test]
    fn a_long_history_stays_small() {
        let mut v = vec![Edit::default()];
        for i in 0..500 {
            let mut e = v[i].clone();
            e.strokes.push(Arc::new(Stroke {
                kind: Kind::Clone,
                points: vec![Point::new(i as f64, 1.0)],
                radius: 1.0,
                from: Some(Point::new(1.0, 1.0)),
            }));
            v.push(e);
        }
        let r = record(v);
        let text = r.to_text(b"a");
        assert!(text.len() < 40_000, "{}", text.len());
        assert_eq!(Past::parse(&text), Some((b"a".to_vec(), r)));
    }

    #[test]
    fn damaged_text_is_refused() {
        let text = record(many()).to_text(PATH.as_bytes());
        assert!(Past::parse("").is_none());
        for i in (0..text.len()).step_by(7) {
            if let Some(cut) = text.get(..i) {
                assert!(Past::parse(cut).is_none(), "cut at {i}");
            }
            let mut b = text.clone().into_bytes();
            b[i] ^= 1;
            assert!(
                String::from_utf8(b).ok().and_then(|t| Past::parse(&t)).is_none(),
                "changed at {i}"
            );
        }
        let newer = text.replace("svif-edits 1", "svif-edits 2");
        assert!(Past::parse(&newer).is_none());
    }

    #[test]
    fn steps_have_names() {
        let v = many();
        let names: Vec<String> = v.windows(2).map(|w| step_name(&w[0], &w[1])).collect();
        assert_eq!(
            names,
            [
                "Turned right",
                "Flipped",
                "Straighten −3.3°",
                "Crop 1000 × 700",
                "Size 500 × 350",
                "Exposure −1.20",
                "Curve",
                "Sepia",
                "Negative",
                "Healing brush",
                "Healing brush",
                "Pen",
                "Arrow",
                "Line",
                "Rectangle",
                "Ellipse",
                "Text: Žluťoučký kůň…",
                "Removed: Arrow",
                "Changed: Pen",
                "Canvas 1800 × 1800",
                "Back to the original",
            ]
        );
    }

    #[test]
    fn steps_go_back_and_forth() {
        let light = |v: f32| {
            let mut e = Edit::default();
            e.look.set(Control::Exposure, v);
            e
        };
        let mut p = Past::new(Stamp::default());
        assert!(p.is_blank());
        assert_eq!(p.push(Edit::default(), 0), Pushed::Nothing);
        // One drag is one step, and none when it comes back.
        assert_eq!(p.push(light(5.0), 1), Pushed::New);
        assert_eq!(p.push(light(9.0), 1), Pushed::Joined);
        assert_eq!(p.push(Edit::default(), 1), Pushed::Cancelled);
        assert!(p.is_blank());
        assert_eq!(p.push(light(7.0), 1), Pushed::New);
        assert_eq!(p.push(light(20.0), 2), Pushed::New);
        assert_eq!((p.states().len(), p.at()), (3, 2));
        p.go(1);
        assert_eq!(*p.now(), light(7.0));
        // A new change throws away what was taken back, a drag that went on does not join.
        assert_eq!(p.push(light(30.0), 1), Pushed::New);
        assert_eq!((p.states().len(), p.at()), (3, 2));
        assert_eq!(p.names(), ["Original", "Exposure 0.07", "Exposure 0.30"]);
        for i in 0..600 {
            p.push(light(i as f32 % 90.0 + 1.0), 0);
        }
        assert_eq!((p.states().len(), p.at()), (STEPS + 1, STEPS));
        assert_eq!(p.names()[0], "Older changes");
    }

    #[test]
    fn earlier_steps_are_not_lost() {
        let turned = |turn| Edit {
            turn,
            ..Edit::default()
        };
        let (mut a, mut b) = (Past::new(Stamp::default()), Past::new(Stamp::default()));
        a.push(turned(1), 0);
        a.push(turned(2), 0);
        b.push(turned(3), 0);
        let b0 = b.clone();
        b.follow(a.clone());
        let states = [turned(0), turned(1), turned(2), turned(0), turned(3)];
        assert_eq!((b.states(), b.at()), (&states[..], 4));
        // Nothing is there twice.
        b.follow(a.clone());
        assert_eq!(b.states().len(), 5);
        // The same when the earlier steps ended with the original.
        a.push(turned(0), 0);
        let mut c = b0.clone();
        c.follow(a);
        assert_eq!((c.states(), c.at()), (&states[..], 4));
        c = b0.clone();
        c.follow(Past::new(Stamp::default()));
        assert_eq!(c, b0);
        // Only the beginning is the same.
        let (mut a, mut b) = (Past::new(Stamp::default()), Past::new(Stamp::default()));
        a.push(turned(1), 0);
        b.push(turned(1), 0);
        a.push(turned(2), 0);
        b.follow(a);
        assert_eq!(b.now(), &turned(1));
        assert!(b.states().contains(&turned(2)));
    }

    #[test]
    fn files_are_told_apart() {
        assert_ne!(file_name(b"/a/b.jpg"), file_name(b"/a/c.jpg"));
        assert_eq!(file_name(b"/a").len(), 36);
        let a = record(vec![Edit::default()]).stamp;
        let copy = Stamp { inode: 78, ..a };
        assert!(a.same_file(&a) && !a.same_file(&copy) && a.same_content(&copy));
        let changed = Stamp { modified: 6, ..a };
        assert!(!a.same_content(&changed) && !a.same_file(&changed));
        assert!(!Stamp { inode: 0, ..a }.same_file(&Stamp { inode: 0, ..a }));
    }
}
