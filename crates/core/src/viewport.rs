//! Zoom and pan. Everything here is in physical pixels; zoom 1 maps one image pixel to one
//! physical pixel of the display.

use crate::config::Config;
use crate::geom::{Point, Rect, Size};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Fit,
    Fill,
    /// As wide as the screen, or as high. Unlike `Fit`, a small image is enlarged.
    Width,
    Height,
    Free,
}

#[derive(Clone, Debug)]
pub struct Viewport {
    screen: Size,
    image: Size,
    zoom: f64,
    origin: Point,
    mode: Mode,
    locked: bool,
    /// Image point the user put to the middle of the screen; survives images that cannot be panned.
    anchor: Point,
    min_zoom: f64,
    max_zoom: f64,
    step: f64,
}

fn clamp_axis(origin: f64, size: f64, screen: f64) -> f64 {
    if size <= screen {
        (screen - size) / 2.0
    } else {
        origin.clamp(screen - size, 0.0)
    }
}

impl Viewport {
    pub fn new(cfg: &Config) -> Self {
        Self {
            screen: Size::new(1.0, 1.0),
            image: Size::new(1.0, 1.0),
            zoom: 1.0,
            origin: Point::default(),
            mode: Mode::Fit,
            locked: false,
            anchor: Point::new(0.5, 0.5),
            min_zoom: cfg.min_zoom,
            max_zoom: cfg.max_zoom,
            step: cfg.zoom_step,
        }
    }

    pub fn zoom(&self) -> f64 {
        self.zoom
    }
    pub fn mode(&self) -> Mode {
        self.mode
    }
    pub fn screen(&self) -> Size {
        self.screen
    }
    pub fn image(&self) -> Size {
        self.image
    }

    pub fn fit_zoom(&self) -> f64 {
        (self.screen.w / self.image.w)
            .min(self.screen.h / self.image.h)
            .min(1.0)
    }
    pub fn fill_zoom(&self) -> f64 {
        (self.screen.w / self.image.w)
            .max(self.screen.h / self.image.h)
            .min(self.max_zoom)
    }
    /// The zoom at which the image is as wide as the screen, or as high.
    pub fn side_zoom(&self, width: bool) -> f64 {
        let z = if width {
            self.screen.w / self.image.w
        } else {
            self.screen.h / self.image.h
        };
        z.clamp(self.min_zoom(), self.max_zoom)
    }
    pub fn min_zoom(&self) -> f64 {
        self.fit_zoom().min(self.min_zoom)
    }
    pub fn max_zoom(&self) -> f64 {
        self.max_zoom
    }
    /// The zoom a click switches to. Small images already fit at 100 %, so they go to 200 %.
    pub fn detail_zoom(&self) -> f64 {
        if self.fit_zoom() >= 1.0 {
            2.0f64.min(self.max_zoom)
        } else {
            1.0
        }
    }

    /// The image is larger than what "whole image" shows.
    pub fn is_zoomed(&self) -> bool {
        self.zoom > self.fit_zoom() * 1.001
    }

    /// Some axis does not fit on the screen, so there is something to pan.
    pub fn can_pan(&self) -> bool {
        self.image.w * self.zoom > self.screen.w + 0.5 || self.image.h * self.zoom > self.screen.h + 0.5
    }

    /// There is something to pan sideways.
    pub fn can_pan_x(&self) -> bool {
        self.image.w * self.zoom > self.screen.w + 0.5
    }

    pub fn image_rect(&self) -> Rect {
        Rect::new(
            self.origin.x,
            self.origin.y,
            self.image.w * self.zoom,
            self.image.h * self.zoom,
        )
    }

    /// Where to draw: whole display pixels, so that 100 % is sharp and nothing moves when the
    /// resampled image replaces the live one. Never fed back into the exact state.
    pub fn draw_rect(&self) -> Rect {
        let r = self.image_rect();
        Rect::new(
            r.x.round(),
            r.y.round(),
            r.w.round().max(1.0),
            r.h.round().max(1.0),
        )
    }
    pub fn locked(&self) -> bool {
        self.locked
    }
    pub fn set_locked(&mut self, on: bool) {
        self.locked = on;
        self.anchor = self.center_fraction();
    }
    fn settle_mode(&mut self) {
        self.mode = if (self.zoom / self.fit_zoom() - 1.0).abs() < 1e-9 {
            Mode::Fit
        } else {
            Mode::Free
        };
    }

    /// Visible part of the image as fractions 0..1.
    pub fn visible(&self) -> Rect {
        let r = self.image_rect();
        let x0 = (-r.x / r.w).clamp(0.0, 1.0);
        let y0 = (-r.y / r.h).clamp(0.0, 1.0);
        let x1 = ((self.screen.w - r.x) / r.w).clamp(0.0, 1.0);
        let y1 = ((self.screen.h - r.y) / r.h).clamp(0.0, 1.0);
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }

    fn clamp(&mut self) {
        self.origin.x = clamp_axis(self.origin.x, self.image.w * self.zoom, self.screen.w);
        self.origin.y = clamp_axis(self.origin.y, self.image.h * self.zoom, self.screen.h);
    }

    fn center_fraction(&self) -> Point {
        let r = self.image_rect();
        Point::new(
            (self.screen.w / 2.0 - r.x) / r.w,
            (self.screen.h / 2.0 - r.y) / r.h,
        )
    }

    fn center_on(&mut self, f: Point) {
        self.origin.x = self.screen.w / 2.0 - f.x * self.image.w * self.zoom;
        self.origin.y = self.screen.h / 2.0 - f.y * self.image.h * self.zoom;
        self.clamp();
    }

    /// Shows an image of a new size. Locked zoom keeps the scale and the relative position.
    pub fn set_image(&mut self, image: Size) {
        if image.is_empty() {
            return;
        }
        self.image = image;
        if self.locked {
            self.zoom = self.zoom.clamp(self.min_zoom(), self.max_zoom);
            self.settle_mode();
            self.center_on(self.anchor);
        } else {
            self.again();
        }
    }

    /// Display change.
    pub fn set_screen(&mut self, screen: Size) {
        if screen.is_empty() {
            return;
        }
        let f = self.center_fraction();
        self.screen = screen;
        if self.locked {
            self.settle_mode();
            self.center_on(self.anchor);
            return;
        }
        match self.mode {
            Mode::Free => self.center_on(f),
            _ => self.again(),
        }
    }

    /// The same way of filling the screen for another image or another screen.
    fn again(&mut self) {
        match self.mode {
            Mode::Fill => self.fill(),
            Mode::Width => self.fit_side(true),
            Mode::Height => self.fit_side(false),
            Mode::Fit | Mode::Free => self.fit(),
        }
    }

    /// As wide as the screen, or as high, with the middle of the image in the middle.
    pub fn fit_side(&mut self, width: bool) {
        let f = Point::new(0.5, 0.5);
        self.zoom = self.side_zoom(width);
        self.mode = if width { Mode::Width } else { Mode::Height };
        self.center_on(f);
        self.anchor = f;
    }

    pub fn fit(&mut self) {
        self.zoom = self.fit_zoom();
        self.mode = Mode::Fit;
        self.clamp();
        self.anchor = self.center_fraction();
    }

    pub fn fill(&mut self) {
        let f = Point::new(0.5, 0.5);
        self.zoom = self.fill_zoom();
        self.mode = Mode::Fill;
        self.center_on(f);
        self.anchor = f;
    }

    /// Zooms so that the image point under `at` stays there.
    pub fn zoom_to(&mut self, zoom: f64, at: Point) {
        if !zoom.is_finite() {
            return;
        }
        let zoom = zoom.clamp(self.min_zoom(), self.max_zoom);
        let k = zoom / self.zoom;
        self.origin.x = at.x - (at.x - self.origin.x) * k;
        self.origin.y = at.y - (at.y - self.origin.y) * k;
        self.zoom = zoom;
        self.settle_mode();
        self.clamp();
        self.anchor = self.center_fraction();
    }

    /// One wheel notch or key press. Stops at "whole image" and at 100 % when crossing them.
    pub fn zoom_step(&mut self, notches: i32, at: Point) {
        for _ in 0..notches.unsigned_abs() {
            let f = if notches > 0 { self.step } else { 1.0 / self.step };
            let z = self.zoom;
            let mut nz = z * f;
            for stop in [self.fit_zoom(), 1.0] {
                if (z < stop * 0.999 && nz > stop) || (z > stop * 1.001 && nz < stop) {
                    nz = stop;
                }
            }
            self.zoom_to(nz, at);
        }
    }

    pub fn zoom_by(&mut self, factor: f64, at: Point) {
        self.zoom_to(self.zoom * factor, at);
    }

    pub fn toggle_detail(&mut self, at: Point) {
        // By what is seen: the width or the height of the screen often is the whole image.
        if (self.zoom / self.fit_zoom() - 1.0).abs() > 1e-3 {
            self.fit()
        } else {
            self.zoom_to(self.detail_zoom(), at)
        }
    }

    /// Temporary 100 % that follows the mouse: the point under the cursor is the one that
    /// would be there with the whole image on screen.
    pub fn loupe(&mut self, at: Point) {
        self.fit();
        self.zoom_to(self.detail_zoom(), at);
    }

    pub fn pan(&mut self, dx: f64, dy: f64) {
        self.origin.x += dx;
        self.origin.y += dy;
        self.clamp();
        self.anchor = self.center_fraction();
    }

    /// Slider position 0..1 on a logarithmic scale.
    pub fn slider(&self) -> f64 {
        let lo = self.min_zoom();
        ((self.zoom / lo).ln() / (self.max_zoom / lo).ln()).clamp(0.0, 1.0)
    }
    pub fn zoom_for_slider(&self, t: f64) -> f64 {
        let lo = self.min_zoom();
        lo * (self.max_zoom / lo).powf(t.clamp(0.0, 1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vp(sw: f64, sh: f64, iw: f64, ih: f64) -> Viewport {
        let mut v = Viewport::new(&Config::default());
        v.set_screen(Size::new(sw, sh));
        v.set_image(Size::new(iw, ih));
        v
    }

    fn under(v: &Viewport, p: Point) -> Point {
        let r = v.image_rect();
        Point::new((p.x - r.x) / v.zoom(), (p.y - r.y) / v.zoom())
    }

    #[test]
    fn as_wide_or_as_high_as_the_screen() {
        // A small video on a wide screen: its height fills it first.
        let mut v = vp(3440., 1440., 1280., 720.);
        assert_eq!(v.zoom(), 1.0);
        v.fit_side(false);
        assert_eq!((v.mode(), v.zoom()), (Mode::Height, 2.0));
        let r = v.image_rect();
        assert_eq!((r.y, r.h, r.x), (0.0, 1440.0, (3440.0 - 2560.0) / 2.0));
        v.fit_side(true);
        assert_eq!(v.mode(), Mode::Width);
        let r = v.image_rect();
        assert_eq!((r.x, r.w), (0.0, 3440.0));
        assert!((r.y + r.h / 2.0 - 720.0).abs() < 1e-9 && v.can_pan() && !v.can_pan_x());
        // It holds for the next image and for another screen.
        v.set_image(Size::new(1920., 1080.));
        assert_eq!((v.mode(), v.image_rect().w), (Mode::Width, 3440.0));
        v.set_screen(Size::new(1920., 1200.));
        assert_eq!((v.mode(), v.zoom()), (Mode::Width, 1.0));
        // A large photo gets smaller, and never past the largest zoom.
        v.set_image(Size::new(8000., 100.));
        assert_eq!(v.zoom(), 0.24);
        v.fit_side(false);
        assert_eq!(v.zoom(), 12.0f64.min(v.max_zoom()));
        // Any other zoom leaves it.
        v.zoom_by(0.5, Point::new(960., 600.));
        assert_eq!(v.mode(), Mode::Free);
    }

    #[test]
    fn point_under_cursor_stays() {
        // Pseudo random cursors and zooms; the start is zoomed so that no axis is clamped.
        let mut seed = 7u64;
        let mut rnd = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as f64 / (1u64 << 31) as f64
        };
        for _ in 0..20_000 {
            let mut v = vp(3440., 1440., 8688., 5792.);
            v.zoom_to(1.0, Point::new(1720., 720.));
            let at = Point::new(rnd() * 3440., rnd() * 1440.);
            let before = under(&v, at);
            v.zoom_to(1.0 + rnd() * 31.0, at);
            let after = under(&v, at);
            assert!(before.distance(after) < 1e-6, "{before:?} {after:?}");
            v.zoom_step(if rnd() > 0.5 { 1 } else { -1 }, at);
            if v.zoom() >= 1.0 {
                assert!(before.distance(under(&v, at)) < 1e-6);
            }
        }
    }

    #[test]
    fn fit_never_enlarges_and_centers() {
        let v = vp(3440., 1440., 400., 300.);
        assert_eq!(v.zoom(), 1.0);
        assert_eq!(v.image_rect(), Rect::new(1520., 570., 400., 300.));
        assert_eq!(v.detail_zoom(), 2.0);
    }

    #[test]
    fn steps_stop_at_fit_and_full_size() {
        let mut v = vp(1000., 1000., 1500., 1500.);
        let c = Point::new(500., 500.);
        v.zoom_step(1, c);
        v.zoom_step(1, c);
        assert_eq!(v.zoom(), 1.0);
        v.zoom_step(1, c);
        assert_eq!(v.zoom(), 1.25);
        v.zoom_step(-3, c);
        assert!((v.zoom() - 2. / 3.).abs() < 1e-12);
        assert_eq!(v.mode(), Mode::Fit);
    }

    #[test]
    fn limits() {
        let mut v = vp(1000., 1000., 4000., 4000.);
        let c = Point::new(0., 0.);
        v.zoom_step(100, c);
        assert_eq!(v.zoom(), 32.0);
        v.zoom_step(-100, c);
        assert_eq!(v.zoom(), 0.05);
        v.zoom_to(f64::NAN, c);
        assert_eq!(v.zoom(), 0.05);
        // A panorama whose whole view is below 5 % may go down to it.
        let v = vp(1000., 1000., 40000., 100.);
        assert_eq!(v.min_zoom(), 0.025);
    }

    #[test]
    fn pan_stops_at_edges() {
        let mut v = vp(1000., 800., 2000., 1000.);
        v.zoom_to(1.0, Point::new(0., 0.));
        v.pan(500., 500.);
        assert_eq!((v.image_rect().x, v.image_rect().y), (0., 0.));
        v.pan(-5000., -5000.);
        assert_eq!((v.image_rect().x, v.image_rect().y), (-1000., -200.));
        assert_eq!(v.visible(), Rect::new(0.5, 0.2, 0.5, 0.8));
    }

    #[test]
    fn locked_keeps_zoom_and_relative_position() {
        let mut v = vp(1000., 1000., 4000., 4000.);
        v.zoom_to(1.0, Point::new(900., 100.));
        let f = v.center_fraction();
        v.set_locked(true);
        v.set_image(Size::new(8000., 2000.));
        assert_eq!(v.zoom(), 1.0);
        let g = v.center_fraction();
        // Vertically the new image is shorter, so its edge stops the view at 0.25.
        assert!(
            (f.x - g.x).abs() < 1e-9 && (g.y - 0.25).abs() < 1e-9,
            "{f:?} {g:?}"
        );
        v.set_locked(false);
        v.set_image(Size::new(4000., 4000.));
        assert_eq!(v.mode(), Mode::Fit);
    }

    #[test]
    fn slider_round_trip() {
        let mut v = vp(1000., 1000., 4000., 4000.);
        for t in [0.0, 0.3, 0.77, 1.0] {
            v.zoom_to(v.zoom_for_slider(t), Point::new(500., 500.));
            assert!((v.slider() - t).abs() < 1e-9);
        }
    }

    #[test]
    fn loupe_reaches_every_corner() {
        let mut v = vp(1000., 1000., 4000., 4000.);
        v.loupe(Point::new(0., 0.));
        assert_eq!((v.image_rect().x, v.image_rect().y), (0., 0.));
        v.loupe(Point::new(1000., 1000.));
        assert_eq!((v.image_rect().x, v.image_rect().y), (-3000., -3000.));
    }
}
