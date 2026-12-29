//! Colours, light and sharpness of one image. Everything that depends on one channel only ends
//! up in a table, the rest is a few numbers for the shader.

/// What the sliders change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Exposure,
    Contrast,
    Highlights,
    Shadows,
    Temperature,
    Tint,
    Saturation,
    Vibrance,
    Black,
    Middle,
    White,
    Sharpness,
    Noise,
}

impl Control {
    pub const ALL: [Control; 13] = [
        Control::Exposure,
        Control::Contrast,
        Control::Highlights,
        Control::Shadows,
        Control::Temperature,
        Control::Tint,
        Control::Saturation,
        Control::Vibrance,
        Control::Black,
        Control::Middle,
        Control::White,
        Control::Sharpness,
        Control::Noise,
    ];

    /// Smallest, largest and the one that changes nothing.
    pub fn range(self) -> (f32, f32, f32) {
        match self {
            // Hundredths of one stop.
            Control::Exposure => (-300.0, 300.0, 0.0),
            Control::Black => (0.0, 254.0, 0.0),
            Control::White => (1.0, 255.0, 255.0),
            Control::Noise => (0.0, 100.0, 0.0),
            _ => (-100.0, 100.0, 0.0),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Color,
    Mono,
    Sepia,
}

/// The most points one curve can have.
pub const POINTS: usize = 10;
/// The least distance of two points.
const GAP: f32 = 0.02;

/// Goes through its points smoothly and never overshoots them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Curve {
    n: usize,
    p: [(f32, f32); POINTS],
}

impl Default for Curve {
    fn default() -> Self {
        let mut p = [(0.0, 0.0); POINTS];
        p[1] = (1.0, 1.0);
        Self { n: 2, p }
    }
}

impl Curve {
    /// What `points` gave. None when it cannot be a curve.
    pub fn from_points(v: &[(f32, f32)]) -> Option<Curve> {
        let inside = |v: f32| (0.0..=1.0).contains(&v);
        let good = (2..=POINTS).contains(&v.len())
            && v.iter().all(|p| inside(p.0) && inside(p.1))
            && v.windows(2).all(|w| w[0].0 < w[1].0);
        let mut p = [(0.0, 0.0); POINTS];
        good.then(|| {
            p[..v.len()].copy_from_slice(v);
            Curve { n: v.len(), p }
        })
    }

    pub fn points(&self) -> &[(f32, f32)] {
        &self.p[..self.n]
    }

    pub fn is_straight(&self) -> bool {
        *self == Self::default()
    }

    /// The new point, None when there is no room for it.
    pub fn add(&mut self, x: f32, y: f32) -> Option<usize> {
        let i = self.points().iter().position(|p| p.0 > x)?;
        let room = i > 0 && x - self.p[i - 1].0 >= GAP && self.p[i].0 - x >= GAP;
        if !room || self.n == POINTS {
            return None;
        }
        self.p.copy_within(i..self.n, i + 1);
        self.p[i] = (x, y.clamp(0.0, 1.0));
        self.n += 1;
        Some(i)
    }

    /// Points keep their order, the outer ones may leave the borders too.
    pub fn move_to(&mut self, i: usize, x: f32, y: f32) {
        if i >= self.n {
            return;
        }
        let low = if i == 0 { 0.0 } else { self.p[i - 1].0 + GAP };
        let high = if i + 1 == self.n {
            1.0
        } else {
            self.p[i + 1].0 - GAP
        };
        self.p[i] = (x.min(high).max(low), y.clamp(0.0, 1.0));
    }

    /// The outer points stay.
    pub fn remove(&mut self, i: usize) -> bool {
        if i == 0 || i + 1 >= self.n {
            return false;
        }
        self.p.copy_within(i + 1..self.n, i);
        self.n -= 1;
        // Equal curves have to compare as equal.
        self.p[self.n] = (0.0, 0.0);
        true
    }

    /// Monotone cubic interpolation (Fritsch and Carlson).
    pub fn at(&self, x: f32) -> f32 {
        let p = self.points();
        let last = p[p.len() - 1];
        if x <= p[0].0 {
            return p[0].1;
        }
        if x >= last.0 {
            return last.1;
        }
        let i = p.iter().rposition(|q| q.0 <= x).unwrap_or(0).min(p.len() - 2);
        let slope = |i: usize| (p[i + 1].1 - p[i].1) / (p[i + 1].0 - p[i].0);
        let tangent = |i: usize| {
            if i == 0 {
                return slope(0);
            }
            if i + 1 == p.len() {
                return slope(i - 1);
            }
            let (a, b) = (slope(i - 1), slope(i));
            // The harmonic mean keeps the curve between the points.
            if a * b <= 0.0 { 0.0 } else { 2.0 * a * b / (a + b) }
        };
        let h = p[i + 1].0 - p[i].0;
        let t = (x - p[i].0) / h;
        let (t2, t3) = (t * t, t * t * t);
        let y = (2.0 * t3 - 3.0 * t2 + 1.0) * p[i].1
            + (t3 - 2.0 * t2 + t) * h * tangent(i)
            + (3.0 * t2 - 2.0 * t3) * p[i + 1].1
            + (t3 - t2) * h * tangent(i + 1);
        y.clamp(0.0, 1.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub values: [f32; Control::ALL.len()],
    /// All channels together, then red, green and blue.
    pub curves: [Curve; 4],
    pub tone: Tone,
    pub negative: bool,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            values: Control::ALL.map(|c| c.range().2),
            curves: Default::default(),
            tone: Tone::Color,
            negative: false,
        }
    }
}

/// Entries of one table.
pub const TABLE: usize = 1024;
/// Brightness of red, green and blue in Display P3.
pub const LUMA: [f32; 3] = [0.229, 0.692, 0.079];

fn to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn from_linear(v: f32) -> f32 {
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

impl Look {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn get(&self, c: Control) -> f32 {
        self.values[c as usize]
    }

    pub fn set(&mut self, c: Control, v: f32) {
        let (low, high, _) = c.range();
        self.values[c as usize] = v.round().clamp(low, high);
        // White stays over black.
        if self.get(Control::White) <= self.get(Control::Black) {
            match c {
                Control::Black => self.values[Control::White as usize] = self.get(c) + 1.0,
                _ => self.values[Control::Black as usize] = self.get(Control::White) - 1.0,
            }
        }
    }

    /// Values that did not come through `set`, from a file, are brought into their ranges.
    pub fn settle(&mut self) {
        for c in Control::ALL {
            let v = self.values[c as usize];
            let (low, high, start) = c.range();
            self.values[c as usize] = if v.is_finite() { v.clamp(low, high) } else { start };
        }
        if self.get(Control::White) <= self.get(Control::Black) {
            let (black, white) = (Control::Black.range().2, Control::White.range().2);
            (
                self.values[Control::Black as usize],
                self.values[Control::White as usize],
            ) = (black, white);
        }
    }

    /// From −1 to 1.
    fn part(&self, c: Control) -> f32 {
        self.get(c) / 100.0
    }

    /// Something that needs the neighbours of a pixel.
    pub fn has_detail(&self) -> bool {
        self.get(Control::Sharpness) != 0.0 || self.get(Control::Noise) != 0.0
    }

    /// Radius of the blur in pixels of the file, and how much of the difference is added.
    /// A negative amount means that the blurred picture is the result.
    pub fn sharpness(&self) -> (f32, f32) {
        let v = self.part(Control::Sharpness);
        if v >= 0.0 {
            (1.1, v * 2.0)
        } else {
            (0.4 + (-v).powf(1.5) * 9.6, -1.0)
        }
    }

    pub fn noise(&self) -> f32 {
        self.part(Control::Noise)
    }

    pub fn saturation(&self) -> f32 {
        if self.tone == Tone::Color {
            1.0 + self.part(Control::Saturation)
        } else {
            0.0
        }
    }

    pub fn vibrance(&self) -> f32 {
        self.part(Control::Vibrance)
    }

    /// Result for values from 0 to 1 with the sRGB curve, one table for each channel.
    pub fn tables(&self) -> [[f32; TABLE]; 3] {
        let (black, white) = (self.get(Control::Black) / 255.0, self.get(Control::White) / 255.0);
        let gamma = 2f32.powf(-self.part(Control::Middle) * 1.5);
        let (warm, tint) = (self.part(Control::Temperature), self.part(Control::Tint));
        let gains = [
            2f32.powf(0.5 * warm),
            2f32.powf(-0.4 * tint),
            2f32.powf(-0.7 * warm),
        ];
        // The brightness of grey does not change.
        let sum: f32 = gains.iter().zip(LUMA).map(|(g, l)| g * l).sum();
        let exposure = 2f32.powf(self.part(Control::Exposure)) / sum;
        let (shadows, highlights, contrast) = (
            self.part(Control::Shadows),
            self.part(Control::Highlights),
            self.part(Control::Contrast),
        );
        let light = gains.map(|g| (g * exposure - 1.0).abs() > 1e-6);
        std::array::from_fn(|c| {
            std::array::from_fn(|i| {
                let mut y = i as f32 / (TABLE - 1) as f32;
                y = ((y - black) / (white - black)).clamp(0.0, 1.0);
                if gamma != 1.0 {
                    y = y.powf(gamma);
                }
                if light[c] {
                    y = from_linear(to_linear(y) * gains[c] * exposure).min(1.0);
                }
                // Both keep the ends and never turn the order of tones.
                let k = if shadows > 0.0 { 2.0 } else { 0.9 };
                y += shadows * k * y * (1.0 - y).powi(3);
                let k = if highlights < 0.0 { 2.0 } else { 0.9 };
                y += highlights * k * (1.0 - y) * y.powi(3);
                if contrast > 0.0 {
                    let k = contrast * 5.0;
                    y = 0.5 + 0.5 * (k * (y - 0.5)).tanh() / (k * 0.5).tanh();
                } else {
                    y = 0.5 + (y - 0.5) * (1.0 + 0.7 * contrast);
                }
                if !self.curves[0].is_straight() {
                    y = self.curves[0].at(y);
                }
                if !self.curves[c + 1].is_straight() {
                    y = self.curves[c + 1].at(y);
                }
                y.clamp(0.0, 1.0)
            })
        })
    }

    /// Stretches the tones over the whole range and brings the middle closer to grey.
    pub fn improve(&mut self, histogram: &[[u32; 64]; 3]) {
        let total: u32 = histogram[0].iter().sum();
        if total == 0 {
            return;
        }
        // Where the given part of all pixels of a channel is below, from 0 to 1.
        let below = |bins: &[u32; 64], part: f32| {
            let want = part * total as f32;
            let mut sum = 0.0;
            for (i, n) in bins.iter().enumerate() {
                if sum + *n as f32 >= want && *n > 0 {
                    return (i as f32 + (want - sum) / *n as f32) / 64.0;
                }
                sum += *n as f32;
            }
            1.0
        };
        // The same for all channels, so colours do not shift.
        let black = histogram.iter().map(|b| below(b, 0.004)).fold(1.0, f32::min);
        let white = histogram.iter().map(|b| below(b, 0.996)).fold(0.0, f32::max);
        // A picture of fog is meant to be flat.
        let (black, white) = (black.min(0.3), white.max(0.6));
        let middle: f32 = histogram.iter().zip(LUMA).map(|(b, l)| below(b, 0.5) * l).sum();
        let middle = ((middle - black) / (white - black)).clamp(0.05, 0.95);
        // One third of the way to the middle grey.
        let goal = middle + (0.46 - middle) / 3.0;
        let gamma = goal.ln() / middle.ln();
        self.set(Control::Black, 0.0);
        self.set(Control::White, 255.0);
        self.set(Control::Black, black * 255.0);
        self.set(Control::White, white * 255.0);
        self.set(Control::Middle, -gamma.log2() / 1.5 * 100.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_from_a_file_are_brought_into_range() {
        let mut l = Look::default();
        l.values[Control::Sharpness as usize] = -1.0e9;
        l.values[Control::Exposure as usize] = f32::INFINITY;
        l.values[Control::White as usize] = l.values[Control::Black as usize];
        l.settle();
        for c in Control::ALL {
            let (low, high, _) = c.range();
            assert!((low..=high).contains(&l.get(c)), "{c:?}");
        }
        assert!(l.get(Control::White) > l.get(Control::Black));
    }

    fn look(v: &[(Control, f32)]) -> Look {
        let mut l = Look::default();
        for (c, v) in v {
            l.set(*c, *v);
        }
        l
    }

    #[test]
    fn nothing_changes_nothing() {
        for t in Look::default().tables() {
            for (i, v) in t.iter().enumerate() {
                assert!((v - i as f32 / 1023.0).abs() < 1e-5, "{i}: {v}");
            }
        }
        assert!(Look::default().is_empty() && !Look::default().has_detail());
        assert_eq!(Look::default().sharpness().1, 0.0);
    }

    #[test]
    fn tones_never_change_their_order() {
        for c in Control::ALL {
            let (low, high, _) = c.range();
            for v in [low, high, (low + high) / 2.0] {
                for t in look(&[(c, v)]).tables() {
                    assert!(t.windows(2).all(|w| w[1] >= w[0] - 1e-5), "{c:?} {v}");
                    assert!(t.iter().all(|v| (0.0..=1.0).contains(v)), "{c:?} {v}");
                }
            }
        }
    }

    #[test]
    fn directions() {
        let at = |c, v, x: usize| look(&[(c, v)]).tables().map(|t| t[x]);
        let same = 256.0 / 1023.0;
        assert!(at(Control::Exposure, 100.0, 256)[0] > same + 0.05);
        assert!(at(Control::Shadows, 100.0, 256)[1] > same + 0.1);
        assert!(at(Control::Shadows, 100.0, 960)[1] - 960.0 / 1023.0 < 0.01);
        assert!(at(Control::Highlights, -100.0, 768)[1] < 0.6);
        assert!(at(Control::Middle, 50.0, 256)[1] > same);
        assert!(at(Control::Contrast, 100.0, 256)[1] < same);
        let warm = at(Control::Temperature, 100.0, 512);
        assert!(warm[0] > 0.52 && warm[2] < 0.45);
        // One stop is twice the light.
        let t = look(&[(Control::Exposure, 100.0)]).tables()[0][256];
        assert!((to_linear(t) / to_linear(same) - 2.0).abs() < 0.01);
    }

    #[test]
    fn black_stays_under_white() {
        let l = look(&[(Control::White, 100.0), (Control::Black, 200.0)]);
        assert_eq!(l.get(Control::White), 201.0);
        let l = look(&[(Control::Black, 200.0), (Control::White, 1.0)]);
        assert_eq!((l.get(Control::Black), l.get(Control::White)), (0.0, 1.0));
    }

    #[test]
    fn curve_points() {
        let mut c = Curve::default();
        assert!((c.at(0.3) - 0.3).abs() < 1e-6);
        assert_eq!(c.add(0.5, 0.8), Some(1));
        assert_eq!(c.add(0.505, 0.8), None, "too close");
        assert!((c.at(0.5) - 0.8).abs() < 1e-6);
        c.move_to(1, 2.0, -1.0);
        assert_eq!(c.points()[1], (0.98, 0.0));
        assert!(!c.remove(0) && !c.remove(2));
        assert!(c.remove(1));
        assert!(c.is_straight());
        for i in 1..20 {
            c.add(i as f32 / 20.0, 0.5);
        }
        assert_eq!(c.points().len(), POINTS);
        // The outer points can be moved inwards.
        let mut c = Curve::default();
        c.move_to(0, 0.2, 0.1);
        assert_eq!(c.at(0.1), 0.1);
    }

    #[test]
    fn curves_do_not_overshoot() {
        let mut c = Curve::default();
        c.add(0.3, 0.7);
        c.add(0.4, 0.72);
        c.add(0.8, 0.75);
        let v: Vec<f32> = (0..=1000).map(|i| c.at(i as f32 / 1000.0)).collect();
        assert!(v.windows(2).all(|w| w[1] >= w[0] - 1e-5));
    }

    #[test]
    fn automatic_levels() {
        // A dull dark picture between a quarter and a half.
        let mut h = [[0u32; 64]; 3];
        for b in &mut h {
            b[16..32].fill(100);
        }
        let mut l = look(&[(Control::Saturation, 20.0)]);
        l.improve(&h);
        assert!((l.get(Control::Black) - 64.0).abs() < 3.0, "{l:?}");
        assert!((l.get(Control::White) - 153.0).abs() < 3.0, "{l:?}");
        assert!(l.get(Control::Middle) > 0.0);
        assert_eq!(l.get(Control::Saturation), 20.0, "the rest stays");
        // A good one hardly changes.
        let mut l = Look::default();
        l.improve(&[[100; 64]; 3]);
        assert!(l.get(Control::Black) < 3.0 && l.get(Control::White) > 252.0);
        assert!(l.get(Control::Middle).abs() < 5.0);
        l.improve(&[[0; 64]; 3]);
    }
}
