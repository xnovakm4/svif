//! Draws lines, shapes and texts with Core Graphics, the same way for the screen and for a copy.

use crate::gpu::{Gpu, Texture};
use objc2_core_foundation::*;
use objc2_core_graphics::*;
use objc2_core_text::*;
use objc2_metal::*;
use std::sync::Arc;
use svif_core::geom::{Affine, Point, Rect, Size};
use svif_core::mark::{Figure, Mark, arrow};

/// Distance between lines of a text against its size.
const LEADING: f64 = 1.2;

fn line(text: &str, size: f64) -> Option<CFRetained<CTLine>> {
    unsafe {
        let font = CTFont::new_ui_font_for_language(CTFontUIFontType::EmphasizedSystem, size, None)?;
        let yes = CFBoolean::new(true);
        let a = crate::decode::dict(&[
            (kCTFontAttributeName, font.as_ref()),
            (kCTForegroundColorFromContextAttributeName, yes.as_ref()),
        ]);
        let s = CFAttributedString::new(None, Some(&CFString::from_str(text)), Some(&a))?;
        Some(CTLine::with_attributed_string(&s))
    }
}

/// What a text of this size takes.
pub fn measure(text: &str, size: f64) -> Size {
    let null = std::ptr::null_mut();
    let w = text
        .split('\n')
        .filter_map(|l| line(l, size))
        .map(|l| unsafe { l.typographic_bounds(null, null, null) })
        .fold(0.0, f64::max);
    Size::new(w.max(1.0), text.split('\n').count() as f64 * size * LEADING)
}

fn matrix(m: Affine) -> CGAffineTransform {
    CGAffineTransform {
        a: m.a,
        b: m.c,
        c: m.b,
        d: m.d,
        tx: m.tx,
        ty: m.ty,
    }
}

fn cg(r: Rect) -> CGRect {
    CGRect::new(CGPoint::new(r.x, r.y), CGSize::new(r.w, r.h))
}

/// `place` goes from pixels of the file to the context, which has y up as Core Graphics wants.
pub fn draw<'a>(context: &CGContext, marks: impl Iterator<Item = &'a Arc<Mark>>, place: Affine) {
    let c = Some(context);
    for m in marks {
        CGContext::save_g_state(c);
        CGContext::concat_ctm(c, matrix(m.place.then(place)));
        let [r, g, b] = m.color.map(|v| v as f64 / 255.0);
        let color = CGColor::new_srgb(r, g, b, 1.0);
        CGContext::set_fill_color_with_color(c, Some(&color));
        CGContext::set_stroke_color_with_color(c, Some(&color));
        CGContext::set_line_width(c, m.width);
        CGContext::set_line_cap(c, CGLineCap::Round);
        CGContext::set_line_join(c, CGLineJoin::Round);
        let through = |v: &[Point]| {
            CGContext::begin_path(c);
            for (i, p) in v.iter().enumerate() {
                if i == 0 {
                    CGContext::move_to_point(c, p.x, p.y);
                } else {
                    CGContext::add_line_to_point(c, p.x, p.y);
                }
            }
        };
        match &m.figure {
            Figure::Pen(v) => {
                if let [first, .., last] = &v[..] {
                    // Curves with the points as handles, corners of a quick hand disappear.
                    CGContext::begin_path(c);
                    CGContext::move_to_point(c, first.x, first.y);
                    for w in v.windows(2).skip(1) {
                        let (x, y) = ((w[0].x + w[1].x) / 2.0, (w[0].y + w[1].y) / 2.0);
                        CGContext::add_quad_curve_to_point(c, w[0].x, w[0].y, x, y);
                    }
                    CGContext::add_line_to_point(c, last.x, last.y);
                    CGContext::stroke_path(c);
                } else if let [p] = &v[..] {
                    let h = m.width / 2.0;
                    let dot = Rect::new(p.x - h, p.y - h, m.width, m.width);
                    CGContext::fill_ellipse_in_rect(c, cg(dot));
                }
            }
            Figure::Line(a, b) => {
                through(&[*a, *b]);
                CGContext::stroke_path(c);
            }
            Figure::Arrow(a, b) => {
                let (end, head) = arrow(*a, *b, m.width);
                through(&[*a, end]);
                CGContext::stroke_path(c);
                through(&head);
                CGContext::fill_path(c);
            }
            Figure::Box(r) if m.filled => CGContext::fill_rect(c, cg(*r)),
            Figure::Box(r) => CGContext::stroke_rect(c, cg(*r)),
            Figure::Oval(r) if m.filled => CGContext::fill_ellipse_in_rect(c, cg(*r)),
            Figure::Oval(r) => CGContext::stroke_ellipse_in_rect(c, cg(*r)),
            Figure::Text { at, text, .. } => {
                // Letters have y up, everything else here has it down.
                CGContext::set_text_matrix(c, matrix(Affine::scale(1.0, -1.0)));
                for (i, l) in text.split('\n').enumerate() {
                    let base = at.y + (i as f64 * LEADING + 0.95) * m.width;
                    if let Some(l) = line(l, m.width) {
                        CGContext::set_text_position(c, at.x, base);
                        unsafe { l.draw(context) };
                    }
                }
            }
        }
        CGContext::restore_g_state(c);
    }
}

/// Marks drawn for the screen. While the view moves, the last ones are used again.
pub struct Drawing {
    pub texture: Texture,
    /// Where they belong on the screen `shown` was made for. Whole pixels.
    area: Rect,
    /// The picture on the screen at that time.
    shown: Rect,
    marks: Vec<Arc<Mark>>,
    place: Affine,
    out: Size,
}

/// What was drawn is a little larger than the screen, so that moving does not need a new one
/// all the time.
const MARGIN: f64 = 384.0;

/// The part of the screen the marks take.
fn taken(marks: &[Arc<Mark>], to_screen: Affine) -> Option<Rect> {
    let of = |m: &Arc<Mark>| {
        // Accents and tails of some letters reach out of their line.
        let ink = match m.figure {
            Figure::Text { .. } => m.width * 0.3,
            _ => 0.0,
        };
        m.place
            .then(to_screen)
            .bounds(m.bounds().inflate(1.0 + ink))
            .inflate(1.0)
    };
    marks.iter().map(of).reduce(Rect::join)
}

impl Drawing {
    /// Where to put it now that the picture is at `shown`.
    pub fn area(&self, shown: Rect) -> Rect {
        let (kx, ky) = (shown.w / self.shown.w, shown.h / self.shown.h);
        Rect::new(
            shown.x + (self.area.x - self.shown.x) * kx,
            shown.y + (self.area.y - self.shown.y) * ky,
            self.area.w * kx,
            self.area.h * ky,
        )
    }

    /// `place` goes from the file to the result with the size `out`, which is at `shown`.
    pub fn new(
        gpu: &Gpu,
        old: Option<Drawing>,
        marks: Vec<Arc<Mark>>,
        (place, out): (Affine, Size),
        (shown, screen): (Rect, Size),
        moving: bool,
    ) -> Option<Drawing> {
        let to_screen = place
            .then(Affine::scale(shown.w / out.w, shown.h / out.h))
            .then(Affine::shift(shown.x, shown.y));
        let window = Rect::new(0.0, 0.0, screen.w, screen.h).meet(shown)?;
        let all = taken(&marks, to_screen)?;
        let needed = all.meet(window)?;
        if let Some(o) = old
            && o.marks == marks
            && o.place == place
            && o.out == out
        {
            let a = o.area(shown);
            let covers = a.x <= needed.x + 0.5
                && a.y <= needed.y + 0.5
                && a.right() >= needed.right() - 0.5
                && a.bottom() >= needed.bottom() - 0.5;
            let same = o.shown.w == shown.w && o.shown.h == shown.h;
            let k = shown.w / o.shown.w;
            if covers && (same || moving && (0.5..2.0).contains(&k)) {
                return Some(o);
            }
        }
        let part = all.meet(window.inflate(MARGIN))?;
        let (x, y) = (part.x.floor(), part.y.floor());
        let area = Rect::new(x, y, part.right().ceil() - x, part.bottom().ceil() - y);
        let (w, h) = (area.w as usize, area.h as usize);
        let row = (w * 4).next_multiple_of(256);
        // New memory is empty, and nothing still being shown is drawn into.
        let buffer = gpu.buffer(row * h)?;
        let info = CGImageAlphaInfo::PremultipliedLast.0;
        unsafe {
            let c = CGBitmapContextCreate(
                buffer.contents().as_ptr().cast(),
                w,
                h,
                8,
                row,
                Some(&crate::decode::display_p3()),
                info,
            )?;
            let up = Affine::new([1.0, 0.0, 0.0, -1.0, -area.x, area.h + area.y]);
            draw(&c, marks.iter(), to_screen.then(up));
        }
        let d = unsafe {
            MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                MTLPixelFormat::RGBA8Unorm,
                w,
                h,
                false,
            )
        };
        d.setStorageMode(MTLStorageMode::Shared);
        d.setUsage(MTLTextureUsage::ShaderRead);
        Some(Drawing {
            texture: buffer.newTextureWithDescriptor_offset_bytesPerRow(&d, 0, row)?,
            area,
            shown,
            marks,
            place,
            out,
        })
    }
}

/// The colour of the canvas as the screen wants it.
pub fn light(srgb: [u8; 3]) -> [f32; 4] {
    let [r, g, b] = srgb.map(|v| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    // From sRGB to Display P3.
    [
        0.8225 * r + 0.1775 * g,
        0.0332 * r + 0.9668 * g,
        0.0171 * r + 0.0724 * g + 0.9105 * b,
        1.0,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use svif_core::mark::COLORS;

    fn mark(figure: Figure, width: f64) -> Arc<Mark> {
        Arc::new(Mark {
            figure,
            place: Affine::scale(1.0, 1.0),
            width,
            color: COLORS[0],
            filled: false,
        })
    }

    /// Everything that is drawn has to be within the bounds, the rest would be cut away.
    #[test]
    fn nothing_is_drawn_outside_of_bounds() {
        let p = Point::new;
        let text = "Žluťoučký kůň\njgpq";
        let all = [
            mark(
                Figure::Pen(vec![p(60., 60.), p(90., 150.), p(200., 40.), p(120., 90.)]),
                12.0,
            ),
            mark(Figure::Pen(vec![p(60., 60.)]), 30.0),
            mark(Figure::Line(p(60., 60.), p(200., 100.)), 20.0),
            mark(Figure::Arrow(p(60., 60.), p(200., 100.)), 10.0),
            mark(Figure::Box(Rect::new(60., 60., 100., 50.)), 10.0),
            mark(Figure::Oval(Rect::new(60., 60., 100., 50.)), 10.0),
            mark(
                Figure::Text {
                    at: p(50., 50.),
                    text: text.into(),
                    size: measure(text, 28.0),
                },
                28.0,
            ),
        ];
        let (w, h) = (300usize, 200usize);
        for m in all {
            let mut px = vec![0u8; w * h * 4];
            unsafe {
                let c = CGBitmapContextCreate(
                    px.as_mut_ptr().cast(),
                    w,
                    h,
                    8,
                    w * 4,
                    Some(&crate::decode::display_p3()),
                    CGImageAlphaInfo::PremultipliedLast.0,
                )
                .unwrap();
                draw(&c, [&m].into_iter(), Affine::new([1., 0., 0., -1., 0., h as f64]));
            }
            let b = m.bounds().inflate(1.5);
            let mut n = 0;
            for (i, q) in px.as_chunks::<4>().0.iter().enumerate() {
                if q[3] > 0 {
                    n += 1;
                    let at = p((i % w) as f64 + 0.5, (i / w) as f64 + 0.5);
                    assert!(b.contains(at), "{:?} {at:?} {b:?}", m.figure);
                    assert!(q[3] < 99 || q[0] > q[2], "red");
                }
            }
            assert!(n > 100, "{:?} {n}", m.figure);
        }
    }

    #[test]
    fn letters_are_upright() {
        // The letter L has its foot at the bottom.
        let m = mark(
            Figure::Text {
                at: Point::new(0., 0.),
                text: "L".into(),
                size: Size::new(100., 120.),
            },
            100.0,
        );
        let (w, h) = (100usize, 120usize);
        let mut px = vec![0u8; w * h * 4];
        unsafe {
            let c = CGBitmapContextCreate(
                px.as_mut_ptr().cast(),
                w,
                h,
                8,
                w * 4,
                Some(&crate::decode::display_p3()),
                CGImageAlphaInfo::PremultipliedLast.0,
            )
            .unwrap();
            draw(&c, [&m].into_iter(), Affine::new([1., 0., 0., -1., 0., h as f64]));
        }
        let ink = |from: usize, to: usize| {
            px[from * w * 4..to * w * 4]
                .chunks(4)
                .filter(|p| p[3] > 99)
                .count()
        };
        assert!(ink(70, 100) as f64 > ink(20, 50) as f64 * 1.3);
    }
}
