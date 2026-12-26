//! Healing, cloning and red eyes. The preview and the saved copy go through the same code, one
//! with the pixels on screen and one with those of the file.

use crate::geom::{Point, Rect, distance_to_line};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Takes the texture from nearby and the colours from around.
    Heal,
    /// Copies another place as it is.
    Clone,
    RedEye,
}

/// One pull of the brush, in pixels of the file.
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    pub kind: Kind,
    pub points: Vec<Point>,
    pub radius: f64,
    /// The way from the painted place to where its pixels come from. Healing finds it by
    /// itself; no distance then means that there is nothing suitable around.
    pub from: Option<Point>,
}

impl Stroke {
    fn continues(&self, o: &Stroke) -> bool {
        self.kind == Kind::Clone
            && o.kind == Kind::Clone
            && self.radius == o.radius
            && self.from == o.from
            && !o.points.is_empty()
            && self.points.starts_with(&o.points)
    }
}

/// Four channels of 8 or 16 bits with alpha multiplied in.
pub struct Surface<'a> {
    pub data: &'a mut [u8],
    pub w: usize,
    pub h: usize,
    /// Bytes.
    pub row: usize,
    pub deep: bool,
    /// The last channel means nothing.
    pub opaque: bool,
}

type Pixel = [f32; 4];

impl Surface<'_> {
    fn bpp(&self) -> usize {
        if self.deep { 8 } else { 4 }
    }

    fn get(&self, x: usize, y: usize) -> Pixel {
        read(&self.data[y * self.row + x * self.bpp()..], self.deep)
    }

    fn put(&mut self, x: usize, y: usize, p: Pixel) {
        let o = y * self.row + x * self.bpp();
        for (i, v) in p.iter().enumerate() {
            if self.deep {
                let v = (v.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
                self.data[o + i * 2..o + i * 2 + 2].copy_from_slice(&v.to_ne_bytes());
            } else {
                self.data[o + i] = (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            }
        }
    }

    fn inside(&self, x: i64, y: i64) -> bool {
        x >= 0 && y >= 0 && x < self.w as i64 && y < self.h as i64
    }

    fn near(&self, x: i64, y: i64) -> Pixel {
        self.get(
            x.clamp(0, self.w as i64 - 1) as usize,
            y.clamp(0, self.h as i64 - 1) as usize,
        )
    }

    /// Average of a small square, so that noise does not decide.
    fn mean(&self, x: f64, y: f64, half: f64) -> Pixel {
        let mut sum = [0.0; 4];
        let step = (half / 2.0).max(1.0);
        let n = (half / step).floor() as i64;
        for j in -n..=n {
            for i in -n..=n {
                let p = self.near(
                    (x + i as f64 * step).floor() as i64,
                    (y + j as f64 * step).floor() as i64,
                );
                for c in 0..4 {
                    sum[c] += p[c];
                }
            }
        }
        let k = 1.0 / ((2 * n + 1) * (2 * n + 1)) as f32;
        sum.map(|v| v * k)
    }
}

fn read(d: &[u8], deep: bool) -> Pixel {
    std::array::from_fn(|i| {
        if deep {
            u16::from_ne_bytes([d[i * 2], d[i * 2 + 1]]) as f32 / 65535.0
        } else {
            d[i] as f32 / 255.0
        }
    })
}

/// Whole pixels: left, top, right, bottom. The last two are outside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub x0: usize,
    pub y0: usize,
    pub x1: usize,
    pub y1: usize,
}

impl Area {
    fn of(r: Rect, w: usize, h: usize) -> Option<Area> {
        let a = Area {
            x0: r.x.floor().max(0.0) as usize,
            y0: r.y.floor().max(0.0) as usize,
            x1: (r.right().ceil().max(0.0) as usize).min(w),
            y1: (r.bottom().ceil().max(0.0) as usize).min(h),
        };
        (a.x0 < a.x1 && a.y0 < a.y1).then_some(a)
    }
    pub fn join(self, o: Area) -> Area {
        Area {
            x0: self.x0.min(o.x0),
            y0: self.y0.min(o.y0),
            x1: self.x1.max(o.x1),
            y1: self.y1.max(o.y1),
        }
    }
    fn pixels(self) -> usize {
        (self.x1 - self.x0) * (self.y1 - self.y0)
    }
}

const TILE: usize = 128;

/// The picture as it was before the last stroke, only where the stroke has been.
#[derive(Default)]
struct Before(HashMap<(usize, usize), Vec<u8>>);

impl Before {
    fn keep(&mut self, s: &Surface, a: Area) {
        for ty in a.y0 / TILE..=(a.y1 - 1) / TILE {
            for tx in a.x0 / TILE..=(a.x1 - 1) / TILE {
                self.0.entry((tx, ty)).or_insert_with(|| {
                    let (x, y) = (tx * TILE, ty * TILE);
                    let n = TILE.min(s.w - x) * s.bpp();
                    (y..(y + TILE).min(s.h))
                        .flat_map(|y| {
                            let o = y * s.row + x * s.bpp();
                            &s.data[o..o + n]
                        })
                        .copied()
                        .collect()
                });
            }
        }
    }

    fn get(&self, s: &Surface, x: usize, y: usize) -> Pixel {
        match self.0.get(&(x / TILE, y / TILE)) {
            Some(t) => {
                let n = TILE.min(s.w - x / TILE * TILE);
                read(&t[(y % TILE * n + x % TILE) * s.bpp()..], s.deep)
            }
            None => s.get(x, y),
        }
    }

    fn give_back(self, s: &mut Surface) -> Option<Area> {
        let mut all: Option<Area> = None;
        for ((tx, ty), t) in self.0 {
            let (x, y) = (tx * TILE, ty * TILE);
            let n = TILE.min(s.w - x) * s.bpp();
            for (i, line) in t.chunks_exact(n).enumerate() {
                let o = (y + i) * s.row + x * s.bpp();
                s.data[o..o + n].copy_from_slice(line);
            }
            let a = Area {
                x0: x,
                y0: y,
                x1: (x + TILE).min(s.w),
                y1: (y + TILE).min(s.h),
            };
            all = Some(all.map_or(a, |b| b.join(a)));
        }
        all
    }
}

/// What was already painted into a surface.
#[derive(Default)]
pub struct Painter {
    done: Vec<Arc<Stroke>>,
    before: Option<Before>,
}

/// What painting did.
#[derive(Debug, Default, PartialEq)]
pub struct Painted {
    pub changed: Option<Area>,
    /// Sources found for strokes that had none, by their order.
    pub found: Vec<(usize, Point)>,
}

impl Painter {
    pub fn done(&self) -> &[Arc<Stroke>] {
        &self.done
    }

    /// Makes the surface show `wanted`, given in pixels of the file. `scale` is the size of the
    /// surface against the file. None when it is too far back, the surface then has to start
    /// again from the original.
    pub fn paint(&mut self, s: &mut Surface, wanted: &[Arc<Stroke>], scale: f64) -> Option<Painted> {
        let mut r = Painted::default();
        let add = |r: &mut Painted, a: Option<Area>| {
            r.changed = match (r.changed, a) {
                (Some(x), Some(y)) => Some(x.join(y)),
                (x, y) => x.or(y),
            }
        };
        let same = self.done.iter().zip(wanted).take_while(|(a, b)| a == b).count();
        if same < self.done.len() {
            if same + 1 < self.done.len() {
                return None;
            }
            // Only the last one differs.
            match wanted.get(same) {
                Some(w) if self.before.is_some() && w.continues(&self.done[same]) => {
                    let old = self.done[same].points.len();
                    let before = self.before.get_or_insert_default();
                    add(&mut r, clone(s, before, &scaled(w, scale), old));
                    self.done[same] = w.clone();
                }
                _ => {
                    add(&mut r, self.before.take()?.give_back(s));
                    self.done.pop();
                }
            }
        }
        for (i, w) in wanted.iter().enumerate().skip(self.done.len()) {
            let mut before = Before::default();
            let t = scaled(w, scale);
            let mut w = w.clone();
            let a = match w.kind {
                Kind::Clone => clone(s, &mut before, &t, 0),
                Kind::RedEye => red_eye(s, &mut before, &t),
                Kind::Heal => {
                    let from = t.from.unwrap_or_else(|| {
                        // Whole pixels of the file, so that saving copies them exactly.
                        let f = find_source(s, &t);
                        let f = Point::new((f.x / scale).round(), (f.y / scale).round());
                        r.found.push((i, f));
                        Arc::make_mut(&mut w).from = Some(f);
                        Point::new(f.x * scale, f.y * scale)
                    });
                    heal(s, &mut before, &t, from)
                }
            };
            add(&mut r, a);
            self.done.push(w);
            self.before = Some(before);
        }
        Some(r)
    }
}

fn scaled(s: &Stroke, k: f64) -> Stroke {
    let by = |p: &Point| Point::new(p.x * k, p.y * k);
    Stroke {
        kind: s.kind,
        points: s.points.iter().map(by).collect(),
        radius: (s.radius * k).max(0.5),
        from: s.from.as_ref().map(by),
    }
}

/// How much of the new pixel to take at a distance from the middle of the brush.
fn cover(d: f64, r: f64) -> f32 {
    let inner = (r * 0.7).min(r - 1.0);
    let t = ((r - d) / (r - inner)).clamp(0.0, 1.0);
    (t * t * (3.0 - 2.0 * t)) as f32
}

type Piece = (Point, Point);

/// Lines between the points, long ones divided.
fn pieces(points: &[Point], r: f64) -> Vec<Piece> {
    if let [p] = points {
        return vec![(*p, *p)];
    }
    let mut v = vec![];
    for w in points.windows(2) {
        let n = (w[0].distance(w[1]) / (r * 6.0).max(32.0)).ceil().max(1.0) as usize;
        let at = |i: usize| {
            let k = i as f64 / n as f64;
            Point::new(w[0].x + (w[1].x - w[0].x) * k, w[0].y + (w[1].y - w[0].y) * k)
        };
        v.extend((0..n).map(|i| (at(i), at(i + 1))));
    }
    v
}

fn around((a, b): Piece, r: f64) -> Rect {
    crate::mark::rect_of(a, b).inflate(r + 1.0)
}

/// Distances from the brush in an area, infinite where it does not reach.
fn distances(all: &[Piece], r: f64, a: Area) -> Vec<f32> {
    let w = a.x1 - a.x0;
    let mut d = vec![f32::INFINITY; a.pixels()];
    let area = Rect::new(a.x0 as f64, a.y0 as f64, w as f64, (a.y1 - a.y0) as f64);
    for p in all {
        let Some(m) = around(*p, r).meet(area) else {
            continue;
        };
        let Some(m) = Area::of(m, a.x1, a.y1) else {
            continue;
        };
        for y in m.y0..m.y1 {
            for x in m.x0..m.x1 {
                let q = distance_to_line(Point::new(x as f64 + 0.5, y as f64 + 0.5), p.0, p.1);
                let v = &mut d[(y - a.y0) * w + x - a.x0];
                *v = v.min(q as f32);
            }
        }
    }
    d
}

/// Areas of a reasonable size that cover the pieces from `first` on. No pixel is in two of them.
fn areas(all: &[Piece], first: usize, r: f64, (w, h): (usize, usize)) -> Vec<Area> {
    const SIDE: usize = 512;
    let mut v: BTreeMap<(usize, usize), Area> = BTreeMap::new();
    for p in &all[first.min(all.len())..] {
        let Some(a) = Area::of(around(*p, r), w, h) else {
            continue;
        };
        for ty in a.y0 / SIDE..=(a.y1 - 1) / SIDE {
            for tx in a.x0 / SIDE..=(a.x1 - 1) / SIDE {
                let part = Area {
                    x0: a.x0.max(tx * SIDE),
                    y0: a.y0.max(ty * SIDE),
                    x1: a.x1.min((tx + 1) * SIDE),
                    y1: a.y1.min((ty + 1) * SIDE),
                };
                v.entry((ty, tx))
                    .and_modify(|o| *o = o.join(part))
                    .or_insert(part);
            }
        }
    }
    v.into_values().collect()
}

/// Calls `f` for each pixel under the brush with its share.
fn brush(
    s: &mut Surface,
    before: &mut Before,
    t: &Stroke,
    old: usize,
    mut f: impl FnMut(&Surface, &Before, usize, usize, f32) -> Pixel,
) -> Option<Area> {
    let all = pieces(&t.points, t.radius);
    // Pieces of what is painted already.
    let first = if old > 1 {
        pieces(&t.points[..old], t.radius).len()
    } else {
        0
    };
    let mut changed: Option<Area> = None;
    for a in areas(&all, first, t.radius, (s.w, s.h)) {
        before.keep(s, a);
        let d = distances(&all, t.radius, a);
        for y in a.y0..a.y1 {
            for x in a.x0..a.x1 {
                let k = cover(d[(y - a.y0) * (a.x1 - a.x0) + x - a.x0] as f64, t.radius);
                if k > 0.0 {
                    let p = f(s, before, x, y, k);
                    s.put(x, y, p);
                }
            }
        }
        changed = Some(changed.map_or(a, |c| c.join(a)));
    }
    changed
}

fn mix(a: Pixel, b: Pixel, k: f32) -> Pixel {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * k)
}

/// Pixels painted by this stroke are never its source.
fn clone(s: &mut Surface, before: &mut Before, t: &Stroke, old: usize) -> Option<Area> {
    let from = t.from?;
    let (dx, dy) = (from.x.round() as i64, from.y.round() as i64);
    brush(s, before, t, old, |s, b, x, y, k| {
        let is = b.get(s, x, y);
        let (u, v) = (x as i64 + dx, y as i64 + dy);
        if !s.inside(u, v) {
            return is;
        }
        mix(is, b.get(s, u as usize, v as usize), k)
    })
}

fn red_eye(s: &mut Surface, before: &mut Before, t: &Stroke) -> Option<Area> {
    brush(s, before, t, 0, |s, b, x, y, k| {
        let p = b.get(s, x, y);
        let other = p[1].max(p[2]);
        let red = if p[0] > 0.02 { (p[0] - other) / p[0] } else { 0.0 };
        // Skin stays, only a pupil is this red.
        let e = ((red - 0.3) / 0.2).clamp(0.0, 1.0);
        let l = (p[1] + p[2]) * 0.45;
        mix(p, [l, l, l, p[3]], e * e * (3.0 - 2.0 * e) * k)
    })
}

/// The nearby place whose border looks most like the border of the stroke.
fn find_source(s: &Surface, t: &Stroke) -> Point {
    let r = t.radius;
    let all = pieces(&t.points, r);
    // Along the whole stroke including its end, a quick pull has only a few points.
    let mut spots: Vec<Point> = vec![];
    for (a, b) in &all {
        let n = (a.distance(*b) / r).ceil().max(1.0);
        spots.extend((0..n as usize).map(|i| {
            let k = i as f64 / n;
            Point::new(a.x + (b.x - a.x) * k, a.y + (b.y - a.y) * k)
        }));
    }
    spots = spots
        .iter()
        .copied()
        .step_by(spots.len().div_ceil(40).max(1))
        .collect();
    spots.extend(all.last().map(|p| p.1).filter(|p| spots.last() != Some(p)));
    let clear = |p: Point, d: f64| all.iter().all(|a| distance_to_line(p, a.0, a.1) >= d);
    let mut rim = vec![];
    for q in &spots {
        for i in 0..12 {
            let a = i as f64 * std::f64::consts::TAU / 12.0;
            let p = Point::new(q.x + a.cos() * r * 1.25, q.y + a.sin() * r * 1.25);
            if s.inside(p.x as i64, p.y as i64) && clear(p, r * 1.1) {
                rim.push((p, s.mean(p.x, p.y, r * 0.15)));
            }
        }
    }
    if rim.is_empty() {
        return Point::default();
    }
    let n = rim.len() as f32;
    let mean: [f32; 3] = std::array::from_fn(|c| rim.iter().map(|q| q.1[c]).sum::<f32>() / n);
    let differ = |a: Pixel, b: &[f32]| (0..3).map(|c| (a[c] - b[c]).powi(2)).sum::<f32>();
    let mut best = (f32::INFINITY, Point::default());
    for far in [2.4, 3.2, 4.5, 6.5, 9.0] {
        for i in 0..24 {
            let a = (i as f64 + 0.5) * std::f64::consts::TAU / 24.0;
            let o = Point::new(a.cos() * far * r, a.sin() * far * r);
            let go = |p: Point| Point::new(p.x + o.x, p.y + o.y);
            let good = spots.iter().all(|p| {
                let q = go(*p);
                s.inside((q.x - r) as i64, (q.y - r) as i64)
                    && s.inside((q.x + r) as i64, (q.y + r) as i64)
                    && q.x >= r
                    && q.y >= r
                    && clear(q, r * 2.1)
            });
            if !good {
                continue;
            }
            let border: f32 = rim
                .iter()
                .map(|(p, is)| {
                    let q = go(*p);
                    differ(s.mean(q.x, q.y, r * 0.15), is)
                })
                .sum::<f32>()
                / n;
            // Another flaw inside of the source would only move here.
            let inside: f32 = spots
                .iter()
                .flat_map(|p| [(0.0, 0.0), (0.5, 0.0), (-0.5, 0.0), (0.0, 0.5), (0.0, -0.5)].map(|d| (p, d)))
                .map(|(p, d)| {
                    let q = go(Point::new(p.x + d.0 * r, p.y + d.1 * r));
                    differ(s.mean(q.x, q.y, r * 0.15), &mean)
                })
                .sum::<f32>()
                / (spots.len() * 5) as f32;
            let score = (border + inside * 0.3 + 1e-5) * (1.0 + far as f32 * 0.02);
            if score < best.0 {
                best = (score, o);
            }
        }
    }
    best.1
}

const BLOCK: usize = 64;
const NONE: u32 = u32::MAX;

/// Squares under and around the brush. The difference of the colours between both places is
/// known around, and inside it is the smoothest one possible.
struct Net {
    cell: f64,
    x: f64,
    y: f64,
    w: usize,
    h: usize,
    blocks: Vec<Option<Box<[u32]>>>,
    at: Vec<(usize, usize)>,
    value: Vec<[f32; 3]>,
    fixed: Vec<bool>,
}

impl Net {
    fn index(&self, x: usize, y: usize) -> u32 {
        if x >= self.w || y >= self.h {
            return NONE;
        }
        let b = &self.blocks[y / BLOCK * self.w.div_ceil(BLOCK) + x / BLOCK];
        b.as_ref().map_or(NONE, |b| b[y % BLOCK * BLOCK + x % BLOCK])
    }

    fn new(all: &[Piece], r: f64, s: &Surface, differ: impl Fn(f64, f64, f64) -> [f32; 3]) -> Option<Net> {
        let cell = (r / 8.0).max(1.0);
        let reach = r + cell * 1.5;
        let box_ = all
            .iter()
            .map(|p| around(*p, reach))
            .reduce(Rect::join)?
            .meet(Rect::new(0.0, 0.0, s.w as f64, s.h as f64))?;
        let (w, h) = (
            (box_.w / cell).ceil() as usize + 1,
            (box_.h / cell).ceil() as usize + 1,
        );
        let mut n = Net {
            cell,
            x: box_.x,
            y: box_.y,
            w,
            h,
            blocks: (0..w.div_ceil(BLOCK) * h.div_ceil(BLOCK)).map(|_| None).collect(),
            at: vec![],
            value: vec![],
            fixed: vec![],
        };
        let mut near: Vec<f32> = vec![];
        for p in all {
            let a = around(*p, reach);
            let from = |v: f64, o: f64| ((v - o) / cell).floor().max(0.0) as usize;
            for y in from(a.y, n.y)..=from(a.bottom(), n.y).min(h - 1) {
                for x in from(a.x, n.x)..=from(a.right(), n.x).min(w - 1) {
                    let c = Point::new(n.x + (x as f64 + 0.5) * cell, n.y + (y as f64 + 0.5) * cell);
                    if c.x >= s.w as f64 + cell || c.y >= s.h as f64 + cell {
                        continue;
                    }
                    let d = distance_to_line(c, p.0, p.1);
                    if d >= reach {
                        continue;
                    }
                    let i = n.index(x, y);
                    if i == NONE {
                        let b = y / BLOCK * w.div_ceil(BLOCK) + x / BLOCK;
                        let b = n.blocks[b].get_or_insert_with(|| vec![NONE; BLOCK * BLOCK].into());
                        b[y % BLOCK * BLOCK + x % BLOCK] = n.at.len() as u32;
                        n.at.push((x, y));
                        near.push(d as f32);
                    } else {
                        near[i as usize] = near[i as usize].min(d as f32);
                    }
                }
            }
        }
        n.fixed = near.iter().map(|d| *d as f64 >= r).collect();
        if !n.fixed.contains(&true) {
            // The brush covers everything, there is nothing to heal from.
            return None;
        }
        n.value =
            n.at.iter()
                .zip(&n.fixed)
                .map(|(&(x, y), fixed)| {
                    if *fixed {
                        differ(n.x + (x as f64 + 0.5) * cell, n.y + (y as f64 + 0.5) * cell, cell)
                    } else {
                        [0.0; 3]
                    }
                })
                .collect();
        n.solve();
        Some(n)
    }

    fn solve(&mut self) {
        let next: Vec<[u32; 4]> = self
            .at
            .iter()
            .map(|&(x, y)| {
                [
                    self.index(x.wrapping_sub(1), y),
                    self.index(x + 1, y),
                    self.index(x, y.wrapping_sub(1)),
                    self.index(x, y + 1),
                ]
            })
            .collect();
        let known = self.fixed.iter().filter(|f| **f).count();
        if known == 0 {
            return;
        }
        // Noise in the border would grow into stripes.
        for _ in 0..4 {
            let old = self.value.clone();
            for i in 0..self.at.len() {
                if !self.fixed[i] {
                    continue;
                }
                let (mut sum, mut k) = (old[i], 1.0);
                for j in next[i] {
                    if j != NONE && self.fixed[j as usize] {
                        (0..3).for_each(|c| sum[c] += old[j as usize][c]);
                        k += 1.0;
                    }
                }
                self.value[i] = sum.map(|v| v / k);
            }
        }
        let mut mean = [0.0f32; 3];
        for (v, f) in self.value.iter().zip(&self.fixed) {
            if *f {
                (0..3).for_each(|c| mean[c] += v[c] / known as f32);
            }
        }
        for (v, f) in self.value.iter_mut().zip(&self.fixed) {
            if !*f {
                *v = mean;
            }
        }
        for _ in 0..120 {
            let mut most = 0.0f32;
            for i in 0..self.at.len() {
                if self.fixed[i] {
                    continue;
                }
                let (mut sum, mut k) = ([0.0f32; 3], 0.0f32);
                for j in next[i] {
                    if j != NONE {
                        (0..3).for_each(|c| sum[c] += self.value[j as usize][c]);
                        k += 1.0;
                    }
                }
                if k == 0.0 {
                    continue;
                }
                for (c, s) in sum.iter().enumerate() {
                    // Goes a little further than needed, which gets there sooner.
                    let d = (s / k - self.value[i][c]) * 1.7;
                    self.value[i][c] += d;
                    most = most.max(d.abs());
                }
            }
            if most < 2e-4 {
                break;
            }
        }
    }

    fn at(&self, x: f64, y: f64) -> [f32; 3] {
        let (u, v) = ((x - self.x) / self.cell - 0.5, (y - self.y) / self.cell - 0.5);
        let (i, j) = (u.floor(), v.floor());
        let (fu, fv) = ((u - i) as f32, (v - j) as f32);
        let (mut sum, mut total) = ([0.0; 3], 0.0);
        for (di, dj, k) in [
            (0.0, 0.0, (1.0 - fu) * (1.0 - fv)),
            (1.0, 0.0, fu * (1.0 - fv)),
            (0.0, 1.0, (1.0 - fu) * fv),
            (1.0, 1.0, fu * fv),
        ] {
            let (x, y) = (i + di, j + dj);
            if x < 0.0 || y < 0.0 {
                continue;
            }
            let n = self.index(x as usize, y as usize);
            if n != NONE {
                (0..3).for_each(|c| sum[c] += self.value[n as usize][c] * k);
                total += k;
            }
        }
        if total > 0.0 { sum.map(|v| v / total) } else { sum }
    }
}

fn heal(s: &mut Surface, before: &mut Before, t: &Stroke, from: Point) -> Option<Area> {
    let (dx, dy) = (from.x.round() as i64, from.y.round() as i64);
    // Without a source there is no texture, only the colours from around.
    let bare = dx == 0 && dy == 0;
    let all = pieces(&t.points, t.radius);
    let net = Net::new(&all, t.radius, s, |x, y, cell| {
        let half = cell / 2.0;
        let is = s.mean(x, y, half);
        let other = if bare {
            [0.0; 4]
        } else {
            s.mean(x + dx as f64, y + dy as f64, half)
        };
        std::array::from_fn(|c| is[c] - other[c])
    })?;
    brush(s, before, t, 0, |s, b, x, y, k| {
        let is = b.get(s, x, y);
        let source = if bare {
            [0.0; 4]
        } else {
            let (u, v) = (
                (x as i64 + dx).clamp(0, s.w as i64 - 1),
                (y as i64 + dy).clamp(0, s.h as i64 - 1),
            );
            b.get(s, u as usize, v as usize)
        };
        let d = net.at(x as f64 + 0.5, y as f64 + 0.5);
        let top = if s.opaque { 1.0 } else { is[3] };
        let mut p = is;
        for c in 0..3 {
            p[c] = (source[c] + d[c]).clamp(0.0, top);
        }
        mix(is, p, k)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Picture {
        data: Vec<u8>,
        w: usize,
        h: usize,
        deep: bool,
    }

    impl Picture {
        fn new(w: usize, h: usize, deep: bool, f: impl Fn(usize, usize) -> [f32; 3]) -> Picture {
            let mut p = Picture {
                data: vec![0; w * h * if deep { 8 } else { 4 }],
                w,
                h,
                deep,
            };
            let mut s = p.surface();
            for y in 0..h {
                for x in 0..w {
                    let [r, g, b] = f(x, y);
                    s.put(x, y, [r, g, b, 1.0]);
                }
            }
            p
        }
        fn surface(&mut self) -> Surface<'_> {
            let row = self.w * if self.deep { 8 } else { 4 };
            Surface {
                data: &mut self.data,
                w: self.w,
                h: self.h,
                row,
                deep: self.deep,
                opaque: true,
            }
        }
        fn at(&mut self, x: usize, y: usize) -> Pixel {
            self.surface().get(x, y)
        }
    }

    fn stroke(kind: Kind, points: &[(f64, f64)], radius: f64, from: Option<(f64, f64)>) -> Arc<Stroke> {
        Arc::new(Stroke {
            kind,
            points: points.iter().map(|p| Point::new(p.0, p.1)).collect(),
            radius,
            from: from.map(|p| Point::new(p.0, p.1)),
        })
    }

    fn noise(x: usize, y: usize) -> f32 {
        ((x * 7919 + y * 104729 + x * y * 31) % 97) as f32 / 97.0 - 0.5
    }

    /// A slope with a fine texture.
    fn wall(x: usize, y: usize) -> [f32; 3] {
        let v = 0.3 + x as f32 / 1000.0 + noise(x, y) * 0.06;
        [v, v * 0.9, 0.5 + y as f32 / 2000.0]
    }

    #[test]
    fn healing_removes_a_spot() {
        for deep in [false, true] {
            let mut p = Picture::new(400, 300, deep, |x, y| {
                if (x as f64 - 200.0).hypot(y as f64 - 150.0) < 12.0 {
                    [0.05, 0.02, 0.02]
                } else {
                    wall(x, y)
                }
            });
            let mut a = Painter::default();
            let s = stroke(Kind::Heal, &[(200.0, 150.0)], 18.0, None);
            let r = a.paint(&mut p.surface(), &[s], 1.0).unwrap();
            let (_, from) = r.found[0];
            assert!(from.distance(Point::default()) > 36.0, "{from:?}");
            assert_eq!(a.done()[0].from, Some(from));
            let mut worst = 0.0f32;
            let mut sum = [0.0f32; 2];
            for y in 130..170 {
                for x in 180..220 {
                    let (is, want) = (p.at(x, y), wall(x, y));
                    worst = worst.max((is[0] - want[0]).abs());
                    sum[0] += is[0] - want[0];
                    sum[1] += (is[0] - 0.3 - x as f32 / 1000.0).powi(2);
                }
            }
            assert!(worst < 0.1, "{worst}");
            assert!((sum[0] / 1600.0).abs() < 0.01, "{}", sum[0] / 1600.0);
            // The texture is there too, not only a smooth colour.
            assert!((sum[1] / 1600.0).sqrt() > 0.01);
        }
    }

    #[test]
    fn healing_works_at_the_border_and_without_a_source() {
        let mut p = Picture::new(60, 60, false, |_, _| [0.5, 0.4, 0.3]);
        let mut a = Painter::default();
        p.surface().put(1, 1, [0.0; 4]);
        p.surface().put(30, 30, [0.0; 4]);
        let all = [
            stroke(Kind::Heal, &[(1.0, 1.0)], 4.0, None),
            stroke(Kind::Heal, &[(30.0, 30.0)], 25.0, None),
        ];
        let r = a.paint(&mut p.surface(), &all, 1.0).unwrap();
        assert_eq!(r.found.len(), 2);
        assert_eq!(r.found[1].1, Point::default(), "nothing fits around");
        for (x, y) in [(1, 1), (30, 30), (12, 30)] {
            assert!((p.at(x, y)[0] - 0.5).abs() < 0.02, "{x} {y} {:?}", p.at(x, y));
        }
        // The whole picture under the brush, or a stroke outside of it.
        for (at, r) in [((30.0, 30.0), 500.0), ((-900.0, 0.0), 5.0)] {
            let mut a = Painter::default();
            let s = stroke(Kind::Heal, &[at], r, None);
            let was = p.at(30, 30);
            assert!(a.paint(&mut p.surface(), &[s], 1.0).is_some());
            assert_eq!(p.at(30, 30), was, "nothing to heal from");
        }
    }

    /// Only for measuring, with --release.
    #[test]
    #[ignore]
    fn how_long_large_brushes_take() {
        for (w, h, r) in [(6000, 4000, 150.0), (6000, 4000, 640.0), (16000, 12000, 2000.0)] {
            let mut p = Picture::new(w, h, false, |x, y| {
                [(x % 97) as f32 / 97.0, (y % 89) as f32 / 89.0, 0.4]
            });
            let points: Vec<_> = (0..24)
                .map(|i| (w as f64 * 0.4 + i as f64 * r / 6.0, h as f64 * 0.5))
                .collect();
            for (kind, from) in [(Kind::Heal, None), (Kind::Clone, Some((-r, -r)))] {
                let t = std::time::Instant::now();
                Painter::default()
                    .paint(&mut p.surface(), &[stroke(kind, &points, r, from)], 1.0)
                    .unwrap();
                println!("{w}x{h} radius {r} {kind:?}: {:?}", t.elapsed());
            }
        }
    }

    /// A quick pull has only two points, the source must not lie under the rest of it.
    #[test]
    fn heals_under_the_whole_stroke() {
        let mut p = Picture::new(900, 600, false, |x, y| {
            if (500..600).contains(&x) && (296..304).contains(&y) {
                [0.0; 3]
            } else {
                [0.3 + y as f32 / 2000.0; 3]
            }
        });
        let s = stroke(Kind::Heal, &[(500.0, 300.0), (600.0, 300.0)], 20.0, None);
        Painter::default().paint(&mut p.surface(), &[s], 1.0).unwrap();
        for x in 490..610 {
            for y in 290..310 {
                assert!(p.at(x, y)[0] > 0.4, "{x} {y} {:?}", p.at(x, y));
            }
        }
    }

    #[test]
    fn a_growing_clone_is_the_same_as_a_whole_one() {
        let points: Vec<(f64, f64)> = (0..40)
            .map(|i| (60.0 + i as f64 * 5.0, 100.0 + (i as f64 / 3.0).sin() * 30.0))
            .collect();
        // The source runs through what the stroke paints.
        let from = Some((-20.0, 4.0));
        let make = || Picture::new(320, 200, false, wall);
        let (mut one, mut two) = (make(), make());
        let whole = stroke(Kind::Clone, &points, 15.0, from);
        Painter::default()
            .paint(&mut one.surface(), &[whole], 1.0)
            .unwrap();
        let mut a = Painter::default();
        for n in 1..=points.len() {
            let s = stroke(Kind::Clone, &points[..n], 15.0, from);
            a.paint(&mut two.surface(), &[s], 1.0).unwrap();
        }
        assert!(one.data == two.data);
        // Exactly the original pixels, not those painted a while ago.
        let mut o = make();
        assert_eq!(two.at(150, 100), {
            let d = distances(
                &pieces(&a.done()[0].points, 15.0),
                15.0,
                Area {
                    x0: 150,
                    y0: 100,
                    x1: 151,
                    y1: 101,
                },
            );
            assert_eq!(cover(d[0] as f64, 15.0), 1.0);
            o.at(130, 104)
        });
        // Back again, once.
        a.paint(&mut two.surface(), &[], 1.0).unwrap();
        assert!(two.data == make().data);
        assert!(a.done().is_empty());
    }

    #[test]
    fn going_far_back_needs_the_original() {
        let mut p = Picture::new(100, 100, false, wall);
        let s = |x: f64| stroke(Kind::Clone, &[(x, 50.0)], 5.0, Some((9.0, 9.0)));
        let mut a = Painter::default();
        a.paint(&mut p.surface(), &[s(10.0), s(30.0), s(50.0)], 1.0)
            .unwrap();
        assert!(a.paint(&mut p.surface(), &[s(10.0), s(30.0)], 1.0).is_some());
        assert!(a.paint(&mut p.surface(), &[s(10.0)], 1.0).is_none());
    }

    #[test]
    fn red_pupils_turn_dark_and_skin_stays() {
        let mut p = Picture::new(80, 80, false, |x, y| {
            if (x as f64 - 40.0).hypot(y as f64 - 40.0) < 10.0 {
                [0.75, 0.15, 0.2]
            } else {
                [0.85, 0.65, 0.55]
            }
        });
        let s = stroke(Kind::RedEye, &[(40.0, 40.0)], 20.0, None);
        Painter::default().paint(&mut p.surface(), &[s], 1.0).unwrap();
        let e = p.at(40, 40);
        assert!(e[0] < 0.2 && (e[0] - e[1]).abs() < 0.01, "{e:?}");
        assert!((p.at(52, 40)[0] - 0.85).abs() < 0.01);
    }

    #[test]
    fn a_reduced_picture_gets_the_same_change() {
        // The source found in the preview is used for the file.
        let mut p = Picture::new(200, 150, false, wall);
        let mut a = Painter::default();
        let s = stroke(Kind::Heal, &[(200.0, 150.0), (260.0, 150.0)], 18.0, None);
        let r = a.paint(&mut p.surface(), &[s], 0.5).unwrap();
        let (_, f) = r.found[0];
        assert_eq!((f.x.fract(), f.y.fract()), (0.0, 0.0));
        let c = r.changed.unwrap();
        assert!(c.x0 >= 88 && c.x1 <= 142 && c.y0 >= 63 && c.y1 <= 87, "{c:?}");
    }

    #[test]
    fn a_long_stroke_is_quick() {
        let mut p = Picture::new(3000, 2000, false, wall);
        let s = stroke(Kind::Heal, &[(20.0, 20.0), (2900.0, 1900.0)], 4.0, None);
        let t = std::time::Instant::now();
        Painter::default().paint(&mut p.surface(), &[s], 1.0).unwrap();
        assert!(t.elapsed().as_secs_f64() < 5.0, "{:?}", t.elapsed());
    }
}
