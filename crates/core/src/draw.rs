//! Numbers for the shader and for resampling. Screen positions are physical pixels, y down.

use crate::geom::{Rect, Size};
use crate::orientation::Orientation;

/// Part of the image that is on the screen, in whole pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelRect {
    pub x: i64,
    pub y: i64,
    pub w: i64,
    pub h: i64,
}

pub fn visible_pixels(image: Rect, screen: Size) -> Option<PixelRect> {
    let (x0, y0) = (image.x.max(0.0) as i64, image.y.max(0.0) as i64);
    let (x1, y1) = (
        image.right().min(screen.w) as i64,
        image.bottom().min(screen.h) as i64,
    );
    (x1 > x0 && y1 > y0).then_some(PixelRect {
        x: x0,
        y: y0,
        w: x1 - x0,
        h: y1 - y0,
    })
}

impl PixelRect {
    /// The part inside of `r`, which is given in whole numbers.
    pub fn within(self, r: Rect) -> Option<PixelRect> {
        let (x, y) = (self.x.max(r.x as i64), self.y.max(r.y as i64));
        let w = (self.x + self.w).min(r.right() as i64) - x;
        let h = (self.y + self.h).min(r.bottom() as i64) - y;
        (w > 0 && h > 0).then_some(PixelRect { x, y, w, h })
    }
}

/// Texel position of a screen position: `o + x * dx + y * dy`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mapping {
    pub o: [f64; 2],
    pub dx: [f64; 2],
    pub dy: [f64; 2],
    /// Texels per screen pixel; above 1 the image is being reduced.
    pub scale: f64,
}

/// `image` is where the oriented image goes, `stored` the size of the texture content.
pub fn mapping(image: Rect, orientation: Orientation, stored: Size) -> Mapping {
    let [a, b, c, d, tx, ty] = orientation.affine();
    let dx = [a / image.w * stored.w, c / image.w * stored.h];
    let dy = [b / image.h * stored.w, d / image.h * stored.h];
    let o = [
        tx * stored.w - image.x * dx[0] - image.y * dy[0],
        ty * stored.h - image.x * dx[1] - image.y * dy[1],
    ];
    let scale = (dx[0].abs() + dx[1].abs()).max(dy[0].abs() + dy[1].abs());
    Mapping { o, dx, dy, scale }
}

/// One high quality resampling of the visible part. It runs in the stored orientation,
/// because the system filter cannot rotate; the result is then drawn 1:1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Resample {
    /// Size of the result, in the stored orientation.
    pub width: usize,
    pub height: usize,
    pub scale: [f64; 2],
    /// Destination = source * scale + translate.
    pub translate: [f64; 2],
}

const TEXTURE_LIMIT: f64 = 16384.0;

/// None when the image is not reduced, or when the system filter could not handle the size:
/// it needs an intermediate texture larger than the source and aborts the process over the limit.
pub fn resample(image: Rect, orientation: Orientation, stored: Size, screen: Size) -> Option<Resample> {
    let v = visible_pixels(image, screen)?;
    if mapping(image, orientation, stored).scale <= 1.0 {
        return None;
    }
    let full = orientation.apply(Size::new(image.w, image.h));
    let at = |x: i64, y: i64| {
        let (u, w) = orientation.to_stored((x as f64 - image.x) / image.w, (y as f64 - image.y) / image.h);
        ((u * full.w).round(), (w * full.h).round())
    };
    let (p, q) = (at(v.x, v.y), at(v.x + v.w, v.y + v.h));
    let (x, y) = (p.0.min(q.0), p.1.min(q.1));
    let (w, h) = ((p.0 - q.0).abs(), (p.1 - q.1).abs());
    let scale = [full.w / stored.w, full.h / stored.h];
    let fits = |source: f64, dest: f64, scale: f64| {
        source.min(dest / scale) + 2.0 * (3.0 / scale).ceil() + 4.0 <= TEXTURE_LIMIT
    };
    (fits(stored.w, w, scale[0]) && fits(stored.h, h, scale[1])).then_some(Resample {
        width: w as usize,
        height: h as usize,
        scale,
        translate: [-x, -y],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Size = Size::new(3440., 1440.);

    fn texel(m: &Mapping, x: f64, y: f64) -> (f64, f64) {
        (
            m.o[0] + x * m.dx[0] + y * m.dy[0],
            m.o[1] + x * m.dx[1] + y * m.dy[1],
        )
    }

    #[test]
    fn full_size_hits_texel_centers() {
        for v in 1..=8 {
            let o = Orientation::from_exif(v);
            let stored = Size::new(6000., 4000.);
            let shown = o.apply(stored);
            let m = mapping(Rect::new(-1234., -77., shown.w, shown.h), o, stored);
            assert_eq!(m.scale, 1.0);
            let (x, y) = texel(&m, 100.5, 200.5);
            assert!(
                (x.fract() - 0.5).abs() < 1e-9 && (y.fract() - 0.5).abs() < 1e-9,
                "{v}: {x} {y}"
            );
        }
    }

    /// Resampling and the live drawing must agree on what is where, for every orientation.
    #[test]
    fn resample_matches_live_mapping() {
        for v in 1..=8 {
            let o = Orientation::from_exif(v);
            let stored = Size::new(6001., 4003.);
            let shown = o.apply(stored);
            for (x, y, z) in [(620., 0., 0.36), (-900., -300., 0.7), (0., 5., 0.2)] {
                let image = Rect::new(x, y, (shown.w * z).round(), (shown.h * z).round());
                let vis = visible_pixels(image, SCREEN).unwrap();
                let live = mapping(image, o, stored);
                let r = resample(image, o, stored, SCREEN).unwrap();
                let swap = o.swaps_axes();
                assert_eq!(
                    if swap {
                        (r.height, r.width)
                    } else {
                        (r.width, r.height)
                    },
                    (vis.w as usize, vis.h as usize)
                );
                // The result covers exactly the visible rectangle.
                let screen_rect = Rect::new(vis.x as f64, vis.y as f64, vis.w as f64, vis.h as f64);
                let one = mapping(screen_rect, o, Size::new(r.width as f64, r.height as f64));
                for (sx, sy) in [(vis.x, vis.y), (vis.x + vis.w - 1, vis.y + vis.h / 2)] {
                    let (sx, sy) = (sx as f64 + 0.5, sy as f64 + 0.5);
                    let (dx, dy) = texel(&one, sx, sy);
                    assert!((dx.fract() - 0.5).abs() < 1e-6 && (dy.fract() - 0.5).abs() < 1e-6);
                    let via = (
                        (dx - r.translate[0]) / r.scale[0],
                        (dy - r.translate[1]) / r.scale[1],
                    );
                    let direct = texel(&live, sx, sy);
                    assert!(
                        (via.0 - direct.0).abs() < 1e-6 && (via.1 - direct.1).abs() < 1e-6,
                        "{v}: {via:?} {direct:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn resample_limits() {
        let o = Orientation::default();
        let image = Rect::new(1000., 0., 1440., 1440.);
        assert!(
            resample(image, o, Size::new(16384., 16384.), SCREEN).is_none(),
            "would abort"
        );
        assert!(
            resample(image, o, Size::new(1440., 1440.), SCREEN).is_none(),
            "not reduced"
        );
        assert!(
            resample(
                Rect::new(-9000., 0., 100., 100.),
                o,
                Size::new(500., 500.),
                SCREEN
            )
            .is_none()
        );
        assert!(resample(image, o, Size::new(12000., 12000.), SCREEN).is_some());
    }
}
