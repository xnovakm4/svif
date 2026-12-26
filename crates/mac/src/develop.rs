//! Colours, sharpness and straightening on the graphics card. The preview and the saved copy
//! go through the same code, so they look the same.

use crate::gpu::{Buffer, Content, Gpu, Picture, Texture, compute, padded, set_bytes};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_metal::*;
use std::ptr::NonNull;
use std::sync::Arc;
use svif_core::edit::{Recipe, straightened};
use svif_core::geom::Size;

type Commands = ProtocolObject<dyn MTLCommandBuffer>;
type Kernel = Retained<ProtocolObject<dyn MTLComputePipelineState>>;

pub struct Kernels {
    clean: Kernel,
    blur: Kernel,
    sharpen: Kernel,
    finish: Kernel,
}

impl Kernels {
    pub fn new(gpu: &Gpu) -> Result<Kernels, String> {
        let make = |name| compute(&gpu.device, include_str!("develop.metal"), name);
        Ok(Kernels {
            clean: make("clean")?,
            blur: make("blur")?,
            sharpen: make("sharpen")?,
            finish: make("finish")?,
        })
    }
}

/// The same as in the shader.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Params {
    from: [f32; 2],
    to: [f32; 2],
    middle_from: [f32; 2],
    middle_to: [f32; 2],
    turn: [f32; 2],
    size: [i32; 2],
    limit: [i32; 2],
    step: [f32; 2],
    saturation: f32,
    vibrance: f32,
    sharp: f32,
    sigma: f32,
    noise: f32,
    tone: u32,
    negative: u32,
    opaque: u32,
}

/// A picture with its changes. Textures for steps in between are kept for the next time.
pub struct Developed {
    pub picture: Arc<Picture>,
    pub recipe: Recipe,
    steps: Vec<Texture>,
}

impl Developed {
    /// The slider was released, the next change may take a little longer.
    pub fn trim(&mut self) {
        self.steps.clear();
    }
}

// Metal resources may be used from any thread, and the result is published only when finished.
unsafe impl Send for Developed {}

/// Decoded pixels in memory: Display P3, four channels of 8 or 16 bits.
pub struct Pixels {
    pub buffer: Buffer,
    pub w: usize,
    pub h: usize,
    /// Bytes.
    pub row: usize,
    pub deep: bool,
    pub opaque: bool,
}

/// Side of the squares that images in memory are divided into.
const TILE: usize = 3072;
/// Larger pictures are sharpened in squares in the preview too.
const DETAIL_AT_ONCE: usize = 32 << 20;

impl Gpu {
    fn params(&self, r: &Recipe, whole: Size, frame: Size, scale: f64, opaque: bool) -> Params {
        let (sin, cos) = r.angle.to_radians().sin_cos();
        let (sigma, sharp) = r.look.sharpness();
        let half = |s: Size| [(s.w / 2.0) as f32, (s.h / 2.0) as f32];
        Params {
            middle_from: half(whole),
            middle_to: half(frame),
            turn: if r.angle == 0.0 { [1.0, 0.0] } else { [cos, sin] },
            saturation: r.look.saturation(),
            vibrance: r.look.vibrance(),
            sharp,
            // A reduced picture needs a smaller radius.
            sigma: (sigma * scale as f32).max(0.3),
            noise: r.look.noise(),
            tone: r.look.tone as u32,
            negative: r.look.negative.into(),
            opaque: opaque.into(),
            ..Default::default()
        }
    }

    fn tables(&self, r: &Recipe) -> Option<Buffer> {
        let t = r.look.tables();
        let bytes = NonNull::from(&t).cast();
        unsafe {
            self.device.newBufferWithBytes_length_options(
                bytes,
                size_of_val(&t),
                MTLResourceOptions::StorageModeShared,
            )
        }
    }

    /// All steps from `source` to `out`. `steps` are textures of the size of the source.
    fn encode(
        &self,
        cb: &Commands,
        source: &Texture,
        out: &Texture,
        p: &Params,
        tables: &Buffer,
        steps: &mut Vec<Texture>,
    ) -> Option<()> {
        let k = self.kernels();
        let (w, h) = (source.width(), source.height());
        steps.retain(|t| t.width() == w && t.height() == h);
        // Two for the blur, and one more to clean noise into.
        let order = |i: usize| if p.sharp != 0.0 { i } else { 0 };
        let mut step = |i: usize| {
            let i = order(i);
            while steps.len() <= i {
                let usage = MTLTextureUsage::ShaderRead | MTLTextureUsage::ShaderWrite;
                steps.push(self.texture(source.pixelFormat(), w, h, false, usage)?);
            }
            Some(steps[i].clone())
        };
        let run = |kernel: &Kernel, textures: &[&Texture], p: &Params| {
            let e = cb.computeCommandEncoder()?;
            e.setComputePipelineState(kernel);
            for (i, t) in textures.iter().enumerate() {
                unsafe { e.setTexture_atIndex(Some(t), i) };
            }
            set_bytes(&e, p);
            unsafe { e.setBuffer_offset_atIndex(Some(tables), 0, 1) };
            let (gw, max) = (
                kernel.threadExecutionWidth(),
                kernel.maxTotalThreadsPerThreadgroup(),
            );
            let size = |width, height| MTLSize {
                width,
                height,
                depth: 1,
            };
            let d = textures[1];
            e.dispatchThreads_threadsPerThreadgroup(size(d.width(), d.height()), size(gw, max / gw));
            e.endEncoding();
            Some(())
        };
        let mut now = source.clone();
        if p.noise > 0.0 {
            let to = step(2)?;
            run(&k.clean, &[&now, &to], p)?;
            now = to;
        }
        if p.sharp != 0.0 {
            let (a, b) = (step(0)?, step(1)?);
            run(
                &k.blur,
                &[&now, &a],
                &Params {
                    step: [1.0, 0.0],
                    ..*p
                },
            )?;
            run(
                &k.blur,
                &[&a, &b],
                &Params {
                    step: [0.0, 1.0],
                    ..*p
                },
            )?;
            now = if p.sharp < 0.0 {
                b
            } else {
                run(&k.sharpen, &[&now, &a, &b], p)?;
                a
            };
        }
        run(&k.finish, &[&now, out], p)
    }

    /// Changes a picture as a part of a frame, nobody waits for it. `old` is the previous
    /// result, its memory is used again. None for images larger than a texture.
    pub fn develop(
        &self,
        cb: &Commands,
        p: &Picture,
        r: &Recipe,
        old: Option<Developed>,
    ) -> Option<Developed> {
        let Content::Texture(source) = &p.content else {
            return None;
        };
        let unorm = MTLPixelFormat::RGBA8Unorm;
        let plain = source.newTextureViewWithPixelFormat(unorm)?;
        let frame = straightened(p.pixels, r.angle);
        let (w, h) = (padded(frame.w as usize), padded(frame.h as usize));
        let (old, mut steps) = match old {
            Some(o) => (Some(o.picture), o.steps),
            None => (None, vec![]),
        };
        if !r.look.has_detail() {
            steps.clear();
        }
        // Only when nobody else holds it. The queue itself keeps frames in order.
        let old = old
            .and_then(|o| Arc::try_unwrap(o).ok())
            .and_then(|o| match o.content {
                Content::Texture(t) if t.width() == w && t.height() == h => Some(t),
                _ => None,
            });
        let view = match old {
            Some(t) => t,
            None => {
                let usage = MTLTextureUsage::ShaderRead
                    | MTLTextureUsage::ShaderWrite
                    | MTLTextureUsage::PixelFormatView;
                self.texture(unorm, w, h, true, usage)?
                    .newTextureViewWithPixelFormat(MTLPixelFormat::RGBA8Unorm_sRGB)?
            }
        };
        let out = view.newTextureViewWithPixelFormat(unorm)?;
        let mut v = self.params(r, p.pixels, frame, p.pixels.w / p.stored.w, p.opaque);
        v.size = [p.pixels.w as i32, p.pixels.h as i32];
        v.limit = [frame.w as i32, frame.h as i32];
        let tables = self.tables(r)?;
        if r.look.has_detail() && w * h > DETAIL_AT_ONCE {
            // The steps in between would need several times the memory of the picture.
            for t in squares(w, h) {
                let (from, to) = (Side::Texture(&plain), Side::Texture(&out));
                self.tile(
                    cb,
                    (from, p.pixels),
                    (to, frame),
                    t,
                    unorm,
                    &v,
                    &tables,
                    &mut steps,
                )?;
            }
        } else {
            self.encode(cb, &plain, &out, &v, &tables, &mut steps)?;
        }
        let e = cb.blitCommandEncoder()?;
        e.generateMipmapsForTexture(&view);
        e.endEncoding();
        let bytes = view
            .parentTexture()
            .map_or(0, |t| MTLResource::allocatedSize(&*t)) as u64;
        Some(Developed {
            picture: Arc::new(Picture {
                content: Content::Texture(view),
                pixels: frame,
                stored: straightened(p.stored, r.angle),
                orientation: p.orientation,
                bytes,
                opaque: p.opaque,
            }),
            recipe: *r,
            steps,
        })
    }

    /// The same for images larger than a texture. Takes a while, worker threads only.
    pub fn develop_huge(&self, p: &Picture, r: &Recipe) -> Option<Developed> {
        let Content::Huge { pixels, row, .. } = &p.content else {
            return None;
        };
        let source = Pixels {
            buffer: pixels.clone(),
            w: p.pixels.w as usize,
            h: p.pixels.h as usize,
            row: *row,
            deep: false,
            opaque: p.opaque,
        };
        let d = self.develop_pixels(&source, r, p.pixels.w / p.stored.w)?;
        let (overview, factor) = self.overview(&d.buffer, d.w, d.h, d.row)?;
        let bytes = (d.buffer.length() + MTLResource::allocatedSize(&*overview)) as u64;
        Some(Developed {
            picture: Arc::new(Picture {
                content: Content::Huge {
                    pixels: d.buffer,
                    row: d.row,
                    overview,
                    factor,
                },
                pixels: Size::new(d.w as f64, d.h as f64),
                stored: straightened(p.stored, r.angle),
                orientation: p.orientation,
                bytes,
                opaque: p.opaque,
            }),
            recipe: *r,
            steps: vec![],
        })
    }

    /// One square of the result, `x`, `y`, `w`, `h`.
    #[allow(clippy::too_many_arguments)]
    fn tile(
        &self,
        cb: &Commands,
        (from, whole): (Side, Size),
        (to, frame): (Side, Size),
        (x, y, w, h): (usize, usize, usize, usize),
        format: MTLPixelFormat,
        base: &Params,
        tables: &Buffer,
        steps: &mut Vec<Texture>,
    ) -> Option<()> {
        // What the filters read around each pixel.
        let around = 6.0
            + if base.sharp != 0.0 {
                (3.0 * base.sigma as f64).ceil() + 2.0
            } else {
                0.0
            };
        let (cos, sin) = (base.turn[0] as f64, base.turn[1] as f64);
        // The square turned back, with its surroundings.
        let (hw, hh) = (w as f64 / 2.0, h as f64 / 2.0);
        let (cx, cy) = (x as f64 + hw - frame.w / 2.0, y as f64 + hh - frame.h / 2.0);
        let (mx, my) = (
            cx * cos + cy * sin + whole.w / 2.0,
            cy * cos - cx * sin + whole.h / 2.0,
        );
        let rx = hw * cos.abs() + hh * sin.abs() + around;
        let ry = hw * sin.abs() + hh * cos.abs() + around;
        let limit = |v: f64, n: f64| v.clamp(0.0, n) as usize;
        let (x0, y0) = (
            limit((mx - rx).floor(), whole.w),
            limit((my - ry).floor(), whole.h),
        );
        let (x1, y1) = (limit((mx + rx).ceil(), whole.w), limit((my + ry).ceil(), whole.h));
        let (sw, sh) = (x1.checked_sub(x0)?, y1.checked_sub(y0)?);
        let usage = MTLTextureUsage::ShaderRead | MTLTextureUsage::ShaderWrite;
        let source = self.texture(format, sw, sh, false, usage)?;
        let out = self.texture(format, w, h, false, usage)?;
        let v = Params {
            from: [x0 as f32, y0 as f32],
            to: [x as f32, y as f32],
            size: [sw as i32, sh as i32],
            // Behind the border of the result its last pixels repeat.
            limit: [
                w.min(frame.w as usize - x) as i32,
                h.min(frame.h as usize - y) as i32,
            ],
            ..*base
        };
        let size = |width, height| MTLSize {
            width,
            height,
            depth: 1,
        };
        let origin = |x, y| MTLOrigin { x, y, z: 0 };
        let e = cb.blitCommandEncoder()?;
        unsafe {
            match from {
                Side::Memory { buffer, row, bpp } => e.copyFromBuffer_sourceOffset_sourceBytesPerRow_sourceBytesPerImage_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin(
                    buffer, y0 * row + x0 * bpp, row, 0, size(sw, sh), &source, 0, 0, origin(0, 0),
                ),
                Side::Texture(t) => e.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin(
                    t, 0, 0, origin(x0, y0), size(sw, sh), &source, 0, 0, origin(0, 0),
                ),
            }
        }
        e.endEncoding();
        self.encode(cb, &source, &out, &v, tables, steps)?;
        let e = cb.blitCommandEncoder()?;
        unsafe {
            match to {
                Side::Memory { buffer, row, bpp } => e.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toBuffer_destinationOffset_destinationBytesPerRow_destinationBytesPerImage(
                    &out, 0, 0, origin(0, 0), size(w, h), buffer, y * row + x * bpp, row, 0,
                ),
                Side::Texture(t) => e.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin(
                    &out, 0, 0, origin(0, 0), size(w, h), t, 0, 0, origin(x, y),
                ),
            }
        }
        e.endEncoding();
        Some(())
    }

    /// Goes through the image in squares. `scale` is the size of the image against its file.
    pub fn develop_pixels(&self, s: &Pixels, r: &Recipe, scale: f64) -> Option<Pixels> {
        let whole = Size::new(s.w as f64, s.h as f64);
        let frame = straightened(whole, r.angle);
        let (w, h) = (frame.w as usize, frame.h as usize);
        let bpp = if s.deep { 8 } else { 4 };
        let format = if s.deep {
            MTLPixelFormat::RGBA16Unorm
        } else {
            MTLPixelFormat::RGBA8Unorm
        };
        let row = (w * bpp).next_multiple_of(256);
        let buffer = self.buffer(row.checked_mul(h)?)?;
        let base = self.params(r, whole, frame, scale, s.opaque);
        let tables = self.tables(r)?;
        let mut steps = vec![];
        for t in squares(w, h) {
            let from = Side::Memory {
                buffer: &s.buffer,
                row: s.row,
                bpp,
            };
            let to = Side::Memory {
                buffer: &buffer,
                row,
                bpp,
            };
            self.upload(|cb| {
                self.tile(
                    cb,
                    (from, whole),
                    (to, frame),
                    t,
                    format,
                    &base,
                    &tables,
                    &mut steps,
                )
            })?;
        }
        Some(Pixels {
            buffer,
            w,
            h,
            row,
            deep: s.deep,
            opaque: s.opaque,
        })
    }
}

enum Side<'a> {
    Memory {
        buffer: &'a Buffer,
        row: usize,
        bpp: usize,
    },
    Texture(&'a Texture),
}

fn squares(w: usize, h: usize) -> impl Iterator<Item = (usize, usize, usize, usize)> {
    let row = move |y| {
        (0..w)
            .step_by(TILE)
            .map(move |x| (x, y, TILE.min(w - x), TILE.min(h - y)))
    };
    (0..h).step_by(TILE).flat_map(row)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::{Alpha, read_back};
    use svif_core::look::{Control, Look, Tone};

    fn noisy(gpu: &Gpu, w: usize, h: usize) -> Pixels {
        let row = (padded(w) * 4).next_multiple_of(256);
        let buffer = gpu.buffer(row * padded(h)).unwrap();
        let p = buffer.contents().as_ptr() as *mut u8;
        for y in 0..padded(h) {
            for x in 0..padded(w) {
                let (x, y) = (x.min(w - 1), y.min(h - 1));
                let v = [
                    (x * 255 / w) as u8,
                    (y * 255 / h) as u8,
                    ((x * 7 + y * 13) % 256) as u8,
                    0,
                ];
                let o = y * row + x * 4;
                unsafe { p.add(o).copy_from(v.as_ptr(), 4) };
            }
        }
        // The border again, the loop above wrote only inside.
        for y in 0..padded(h) {
            for x in 0..padded(w) {
                let (sx, sy) = (x.min(w - 1), y.min(h - 1));
                unsafe { p.add(y * row + x * 4).copy_from(p.add(sy * row + sx * 4), 4) };
            }
        }
        Pixels {
            buffer,
            w,
            h,
            row,
            deep: false,
            opaque: true,
        }
    }

    fn picture(gpu: &Gpu, p: &Pixels) -> Picture {
        let t = gpu
            .publish(&p.buffer, (padded(p.w), padded(p.h), p.row), None, Alpha::Opaque)
            .unwrap();
        let s = Size::new(p.w as f64, p.h as f64);
        Picture {
            content: Content::Texture(t),
            pixels: s,
            stored: s,
            orientation: Default::default(),
            bytes: 0,
            opaque: true,
        }
    }

    fn recipes() -> Vec<Recipe> {
        let look = |v: &[(Control, f32)]| {
            let mut l = Look::default();
            v.iter().for_each(|(c, v)| l.set(*c, *v));
            l
        };
        let r = |angle, look| Recipe { angle, look };
        vec![
            r(0.0, look(&[(Control::Contrast, 40.0), (Control::Vibrance, 50.0)])),
            r(0.0, look(&[(Control::Sharpness, 60.0), (Control::Noise, 40.0)])),
            r(0.0, look(&[(Control::Sharpness, -70.0)])),
            r(7.5, look(&[(Control::Exposure, 50.0)])),
            r(-30.0, look(&[(Control::Sharpness, 30.0)])),
            r(
                0.0,
                Look {
                    tone: Tone::Sepia,
                    negative: true,
                    ..Default::default()
                },
            ),
        ]
    }

    /// The preview is made at once, the copy in squares. Both must be the same.
    #[test]
    fn preview_equals_the_copy() {
        compare(3500, 700, &recipes());
    }

    /// A picture that is large enough to be sharpened in squares in the preview.
    #[test]
    fn large_preview_equals_the_copy() {
        let _alone = crate::loader::tests::ALONE
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let r = recipes();
        compare(7001, 4999, &[r[2], r[4]]);
    }

    fn compare(w: usize, h: usize, recipes: &[Recipe]) {
        let gpu = Gpu::new().unwrap();
        let p = noisy(&gpu, w, h);
        let shown = picture(&gpu, &p);
        for r in recipes {
            let cb = gpu.frame().unwrap();
            let d = gpu.develop(&cb, &shown, r, None).unwrap();
            cb.commit();
            cb.waitUntilCompleted();
            assert!(cb.error().is_none());
            let Content::Texture(t) = &d.picture.content else {
                panic!()
            };
            // The helper returns BGRA as RGBA, so it swaps this one.
            let a = read_back(&gpu, t);
            let c = gpu.develop_pixels(&p, r, 1.0).unwrap();
            assert_eq!(d.picture.pixels, Size::new(c.w as f64, c.h as f64));
            let q = c.buffer.contents().as_ptr() as *const u8;
            let mut worst = 0;
            for y in 0..c.h {
                for x in 0..c.w {
                    let m = a[y * t.width() + x];
                    let n = |i| unsafe { *q.add(y * c.row + x * 4 + i) };
                    for (u, v) in [(m[2], n(0)), (m[1], n(1)), (m[0], n(2)), (m[3], n(3))] {
                        worst = worst.max(u.abs_diff(v));
                    }
                }
            }
            assert!(worst <= 1, "{worst} {r:?}");
        }
    }

    #[test]
    fn colours_come_out_as_expected() {
        let gpu = Gpu::new().unwrap();
        let p = noisy(&gpu, 64, 32);
        let at = |r: &Recipe, x: usize, y: usize| {
            let c = gpu.develop_pixels(&p, r, 1.0).unwrap();
            let q = c.buffer.contents().as_ptr() as *const u8;
            [0, 1, 2, 3].map(|i| unsafe { *q.add(y * c.row + x * 4 + i) })
        };
        let none = Recipe {
            angle: 0.0,
            look: Look::default(),
        };
        let base = at(&none, 40, 20);
        assert_eq!(base, [(40 * 255 / 64) as u8, (20 * 255 / 32) as u8, 28, 255]);
        let with = |look| at(&Recipe { angle: 0.0, look }, 40, 20);
        let n = with(Look {
            negative: true,
            ..Default::default()
        });
        assert_eq!([n[0], n[1], n[2]], [255 - base[0], 255 - base[1], 255 - base[2]]);
        let g = with(Look {
            tone: Tone::Mono,
            ..Default::default()
        });
        assert!(g[0] == g[1] && g[1] == g[2] && g[0] > 100, "{g:?}");
        let s = with(Look {
            tone: Tone::Sepia,
            ..Default::default()
        });
        assert!(s[0] > s[1] && s[1] > s[2], "{s:?}");
    }

    /// Time of one step of a slider for a photo of 24 megapixels.
    #[test]
    #[ignore]
    fn speed() {
        let gpu = Gpu::new().unwrap();
        let p = noisy(&gpu, 6000, 4000);
        let shown = picture(&gpu, &p);
        for r in recipes() {
            let mut old = None;
            let mut best = f64::INFINITY;
            for _ in 0..6 {
                let cb = gpu.frame().unwrap();
                old = gpu.develop(&cb, &shown, &r, old.take());
                cb.commit();
                cb.waitUntilCompleted();
                best = best.min(cb.GPUEndTime() - cb.GPUStartTime());
            }
            println!(
                "{:.1} ms  angle {} detail {}",
                best * 1e3,
                r.angle,
                r.look.has_detail()
            );
        }
    }
}
