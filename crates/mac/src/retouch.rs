//! Retouched pixels of the photo on screen. The work is done in ordinary memory by the same code
//! as for a saved copy, only the changed part then goes to the graphics card.

use crate::gpu::{Alpha, Buffer, Content, Gpu, Picture, padded};
use crate::loader::Pic;
use objc2_metal::*;
use std::sync::Arc;
use svif_core::geom::Point;
use svif_core::retouch::{Area, Painter, Stroke, Surface};

/// Belongs to one decoded picture.
pub struct Work {
    painter: Painter,
    buffer: Buffer,
    /// With padding.
    w: usize,
    h: usize,
    row: usize,
    /// The size of the picture it was made from, without padding.
    made: (usize, usize),
    picture: Option<Pic>,
}

// Metal resources may be used from any thread, and only one holds the work at a time.
unsafe impl Send for Work {}

pub struct Done {
    pub work: Work,
    pub picture: Pic,
    /// Sources found for healing, by the order of strokes.
    pub found: Vec<(usize, Point)>,
}

fn size(width: usize, height: usize) -> MTLSize {
    MTLSize {
        width,
        height,
        depth: 1,
    }
}

impl Work {
    fn new(gpu: &Gpu, p: &Picture) -> Option<Work> {
        let (w, h, row, buffer) = match &p.content {
            Content::Texture(t) => {
                let (w, h) = (t.width(), t.height());
                let row = (w * 4).next_multiple_of(256);
                let buffer = gpu.buffer(row * h)?;
                gpu.upload(|cb| {
                    let e = cb.blitCommandEncoder()?;
                    unsafe {
                        e.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toBuffer_destinationOffset_destinationBytesPerRow_destinationBytesPerImage(
                            t, 0, 0, MTLOrigin { x: 0, y: 0, z: 0 }, size(w, h), &buffer, 0, row, row * h,
                        )
                    };
                    e.endEncoding();
                    Some(())
                })?;
                (w, h, row, buffer)
            }
            Content::Huge { pixels, row, .. } => {
                let n = pixels.length();
                let buffer = gpu.buffer(n)?;
                gpu.upload(|cb| {
                    let e = cb.blitCommandEncoder()?;
                    unsafe {
                        e.copyFromBuffer_sourceOffset_toBuffer_destinationOffset_size(
                            pixels, 0, &buffer, 0, n,
                        )
                    };
                    e.endEncoding();
                    Some(())
                })?;
                (p.pixels.w as usize, p.pixels.h as usize, *row, buffer)
            }
        };
        Some(Work {
            painter: Painter::default(),
            buffer,
            w,
            h,
            row,
            made: (p.pixels.w as usize, p.pixels.h as usize),
            picture: None,
        })
    }

    pub fn done(&self) -> &[Arc<Stroke>] {
        self.painter.done()
    }
}

/// Paints `strokes` over `source`. Worker threads only.
pub fn retouch(gpu: &Gpu, source: &Picture, old: Option<Work>, strokes: &[Arc<Stroke>]) -> Option<Done> {
    let (w, h) = (source.pixels.w as usize, source.pixels.h as usize);
    let scale = source.pixels.w / source.stored.w;
    let paint = |k: &mut Work| {
        // Nobody else touches the memory: the previous copy to the graphics card was waited for,
        // and a huge picture read from it meanwhile only shows a part of the change sooner.
        let data =
            unsafe { std::slice::from_raw_parts_mut(k.buffer.contents().as_ptr() as *mut u8, k.row * k.h) };
        let mut s = Surface {
            data,
            w,
            h,
            row: k.row,
            deep: false,
            opaque: source.opaque,
        };
        k.painter.paint(&mut s, strokes, scale)
    };
    // The same photo is decoded at another size after the window changes. Work on the old one
    // has other rows, painting into it by the new numbers would go out of its memory.
    let mut again = old.filter(|k| k.made == (w, h));
    let r = again.as_mut().and_then(paint);
    let (mut work, r) = match (again, r) {
        (Some(k), Some(r)) => (k, r),
        _ => {
            let mut k = Work::new(gpu, source)?;
            let r = paint(&mut k)?;
            (k, r)
        }
    };
    if let Some(a) = r.changed.or(work.picture.is_none().then_some(Area {
        x0: 0,
        y0: 0,
        x1: w,
        y1: h,
    })) {
        work.publish(gpu, source, a)?;
    }
    Some(Done {
        picture: work.picture.clone()?,
        work,
        found: r.found,
    })
}

impl Work {
    /// The last column and row repeat in the padding, reduced versions read them.
    fn pad(&self, a: Area, w: usize, h: usize) -> Area {
        let p = self.buffer.contents().as_ptr() as *mut u8;
        let mut a = a;
        unsafe {
            if a.x1 == w && self.w > w {
                for y in a.y0..a.y1 {
                    let last = p.add(y * self.row + (w - 1) * 4);
                    for x in 0..self.w - w {
                        last.add(4 + x * 4).copy_from_nonoverlapping(last, 4);
                    }
                }
                a.x1 = self.w;
            }
            if a.y1 == h && self.h > h {
                let from = p.add((h - 1) * self.row + a.x0 * 4);
                for y in h..self.h {
                    p.add(y * self.row + a.x0 * 4)
                        .copy_from_nonoverlapping(from, (a.x1 - a.x0) * 4);
                }
                a.y1 = self.h;
            }
        }
        a
    }

    fn publish(&mut self, gpu: &Gpu, source: &Picture, a: Area) -> Option<()> {
        let (w, h) = (source.pixels.w as usize, source.pixels.h as usize);
        let huge = matches!(source.content, Content::Huge { .. });
        let content = if huge {
            let (overview, factor) = gpu.overview(&self.buffer, w, h, self.row)?;
            Content::Huge {
                pixels: self.buffer.clone(),
                row: self.row,
                overview,
                factor,
            }
        } else {
            debug_assert_eq!((self.w, self.h), (padded(w), padded(h)));
            let a = self.pad(a, w, h);
            match self.picture.as_deref().map(|p| &p.content) {
                // The same texture, only the changed part. In the queue of frames, which keeps
                // it apart from drawing.
                Some(Content::Texture(t)) => {
                    let cb = gpu.frame()?;
                    let e = cb.blitCommandEncoder()?;
                    unsafe {
                        e.copyFromBuffer_sourceOffset_sourceBytesPerRow_sourceBytesPerImage_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin(
                            &self.buffer,
                            a.y0 * self.row + a.x0 * 4,
                            self.row,
                            0,
                            size(a.x1 - a.x0, a.y1 - a.y0),
                            t,
                            0,
                            0,
                            MTLOrigin { x: a.x0, y: a.y0, z: 0 },
                        )
                    };
                    e.generateMipmapsForTexture(t);
                    e.endEncoding();
                    cb.commit();
                    cb.waitUntilCompleted();
                    return cb.error().is_none().then_some(());
                }
                _ => Content::Texture(gpu.publish(
                    &self.buffer,
                    (self.w, self.h, self.row),
                    None,
                    Alpha::Premultiplied,
                )?),
            }
        };
        self.picture = Some(Arc::new(Picture {
            content,
            pixels: source.pixels,
            stored: source.stored,
            orientation: source.orientation,
            bytes: self.buffer.length() as u64 * 2,
            opaque: source.opaque,
        }));
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::read_back;
    use svif_core::geom::Size;
    use svif_core::orientation::Orientation;
    use svif_core::retouch::Kind;

    /// Pixels on the card are those in memory after every kind of change.
    #[test]
    fn the_card_gets_every_change() {
        let gpu = Gpu::new().unwrap();
        let (w, h) = (150usize, 90usize);
        let (pw, ph) = (padded(w), padded(h));
        let row = (pw * 4).next_multiple_of(256);
        let b = gpu.buffer(row * ph).unwrap();
        for y in 0..ph {
            for x in 0..pw {
                let (u, v) = (x.min(w - 1), y.min(h - 1));
                let c = [u as u8, v as u8, (u * v) as u8, 255];
                unsafe {
                    (b.contents().as_ptr() as *mut u8)
                        .add(y * row + x * 4)
                        .copy_from(c.as_ptr(), 4)
                };
            }
        }
        let t = gpu
            .publish(&b, (pw, ph, row), None, Alpha::Premultiplied)
            .unwrap();
        let p = Picture {
            content: Content::Texture(t),
            pixels: Size::new(w as f64, h as f64),
            stored: Size::new(w as f64 * 2.0, h as f64 * 2.0),
            orientation: Orientation::default(),
            bytes: 0,
            opaque: true,
        };
        let s = |x: f64, y: f64| {
            Arc::new(Stroke {
                kind: Kind::Clone,
                points: vec![Point::new(x, y)],
                radius: 16.0,
                from: Some(Point::new(-60.0, -40.0)),
            })
        };
        let tex = |p: &Pic| match &p.content {
            Content::Texture(t) => read_back(&gpu, t),
            _ => panic!(),
        };
        // The last one reaches the padding. Then one step back, and two at once.
        let all = [s(100.0, 100.0), s(150.0, 60.0), s(298.0, 178.0)];
        let mut work = None;
        let mut before = vec![];
        for n in [1, 2, 3, 2, 0, 3] {
            let d = retouch(&gpu, &p, work.take(), &all[..n]).unwrap();
            assert_eq!(d.work.done().len(), n);
            let px = tex(&d.picture);
            // Channels are swapped by the helper.
            let get = |x: usize, y: usize| {
                let c = px[y * pw + x];
                [c[2], c[1]]
            };
            assert_eq!(get(50, 50), if n > 0 { [20, 30] } else { [50, 50] }, "{n}");
            assert_eq!(
                get(w - 1, h - 1),
                if n > 2 { [119, 69] } else { [149, 89] },
                "{n}"
            );
            assert_eq!(get(pw - 1, ph - 1), get(w - 1, h - 1), "padding {n}");
            if n == 3 {
                if before.is_empty() {
                    before = px;
                } else {
                    assert!(before == px, "the same from the beginning");
                }
            }
            work = Some(d.work);
        }
    }
}
