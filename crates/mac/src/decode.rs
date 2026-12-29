//! From a file to pixels on the GPU. Everything here runs on worker threads.

use crate::gpu::{Alpha, Buffer, Content, Gpu, MAX_SIDE, Picture, padded};
use crate::vector::Vector;
use objc2_core_foundation::*;
use objc2_core_graphics::*;
use objc2_image_io::*;
use objc2_metal::{MTLBuffer, MTLResource, MTLTexture};
use std::path::Path;
use svif_core::geom::Size;
use svif_core::orientation::Orientation;

/// Flag of floating point components in the bitmap info.
const FLOAT: u32 = 1 << 8;

pub fn dict(kv: &[(&CFString, &CFType)]) -> CFRetained<CFDictionary> {
    let k: Vec<&CFString> = kv.iter().map(|x| x.0).collect();
    let v: Vec<&CFType> = kv.iter().map(|x| x.1).collect();
    let d = CFDictionary::from_slices(&k, &v);
    // Only the generic parameters are erased.
    unsafe { CFRetained::cast_unchecked(d) }
}

pub fn get(d: &CFDictionary, key: &CFString) -> Option<CFRetained<CFType>> {
    unsafe {
        let p = d.value(key as *const CFString as *const _);
        std::ptr::NonNull::new(p as *mut CFType).map(|p| CFRetained::retain(p))
    }
}

pub fn get_f64(d: &CFDictionary, key: &CFString) -> Option<f64> {
    get(d, key)?.downcast_ref::<CFNumber>()?.as_f64()
}

pub fn get_dict(d: &CFDictionary, key: &CFString) -> Option<CFRetained<CFDictionary>> {
    get(d, key)?.downcast::<CFDictionary>().ok()
}

pub fn display_p3() -> CFRetained<CGColorSpace> {
    CGColorSpace::with_name(Some(unsafe { kCGColorSpaceDisplayP3 })).expect("a system colour space")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Jpeg {
        progressive: bool,
    },
    Heif,
    Tiff,
    Png,
    Raw,
    Vector,
    /// One picture of a video.
    Video,
    Other,
}

enum Stored {
    Pixels(CFRetained<CGImageSource>),
    Vector(Vector),
    Video(std::path::PathBuf),
    /// A sound without a cover: a drawn note stands for it.
    Note,
}

/// The side of the picture that stands for a sound without a cover.
const NOTE: f64 = 1024.0;

/// Two joined notes on a dark square.
fn note(side: usize) -> Option<CFRetained<CGImage>> {
    let side = side.max(16);
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
    let info = CGImageAlphaInfo::NoneSkipLast.0;
    let c = unsafe { CGBitmapContextCreate(std::ptr::null_mut(), side, side, 8, 0, Some(&space), info) }?;
    let c = Some(&*c);
    let s = side as f64;
    let rect =
        |x: f64, y: f64, w: f64, h: f64| CGRect::new(CGPoint::new(x * s, y * s), CGSize::new(w * s, h * s));
    CGContext::set_rgb_fill_color(c, 0.13, 0.14, 0.16, 1.0);
    CGContext::fill_rect(c, rect(0.0, 0.0, 1.0, 1.0));
    CGContext::set_rgb_fill_color(c, 0.62, 0.65, 0.70, 1.0);
    // Heads, stems and the beam that joins them, which rises to the right.
    for (x, y) in [(0.36, 0.30), (0.64, 0.36)] {
        CGContext::fill_ellipse_in_rect(c, rect(x - 0.085, y - 0.062, 0.17, 0.124));
        CGContext::fill_rect(c, rect(x + 0.06, y, 0.025, 0.39));
    }
    CGContext::begin_path(c);
    for (i, (x, y)) in [(0.42, 0.70), (0.725, 0.76), (0.725, 0.67), (0.42, 0.61)]
        .into_iter()
        .enumerate()
    {
        if i == 0 {
            CGContext::move_to_point(c, x * s, y * s);
        } else {
            CGContext::add_line_to_point(c, x * s, y * s);
        }
    }
    CGContext::close_path(c);
    CGContext::fill_path(c);
    CGBitmapContextCreateImage(c)
}

pub struct Source {
    content: Stored,
    pub props: CFRetained<CFDictionary>,
    pub format: Format,
    /// Size in the stored orientation.
    pub size: Size,
    pub orientation: Orientation,
}

impl Source {
    /// Reads only the header.
    pub fn open(path: &Path) -> Option<Source> {
        if Vector::is_vector(path) {
            let v = Vector::open(path)?;
            return Some(Source {
                props: dict(&[]),
                format: Format::Vector,
                size: v.size,
                orientation: Orientation::from_exif(1),
                content: Stored::Vector(v),
            });
        }
        if svif_core::list::is_video(path) {
            let facts = crate::media::facts(path)?;
            return Some(Source {
                props: dict(&[]),
                format: Format::Video,
                // Already upright.
                size: facts.size,
                orientation: Orientation::from_exif(1),
                content: Stored::Video(path.to_path_buf()),
            });
        }
        let no = CFBoolean::new(false);
        let options = dict(&[(unsafe { kCGImageSourceShouldCache }, no.as_ref())]);
        let source = if svif_core::list::is_sound(path) {
            // Its cover is the picture, when it has one that can be read.
            let cover = crate::media::cover(path).and_then(|bytes| unsafe {
                let s = CGImageSource::with_data(&CFData::from_bytes(&bytes), Some(&options))?;
                let p = s.properties_at_index(0, None)?;
                let side = |k| get_f64(&p, k).is_some_and(|v| v >= 1.0);
                (side(kCGImagePropertyPixelWidth) && side(kCGImagePropertyPixelHeight)).then_some(s)
            });
            match cover {
                Some(s) => s,
                None => {
                    return Some(Source {
                        props: dict(&[]),
                        format: Format::Other,
                        size: Size::new(NOTE, NOTE),
                        orientation: Orientation::from_exif(1),
                        content: Stored::Note,
                    });
                }
            }
        } else {
            let url = CFURL::from_file_path(path)?;
            unsafe { CGImageSource::with_url(&url, Some(&options)) }?
        };
        let props = unsafe { source.properties_at_index(0, None) }?;
        let (w, h) = unsafe {
            (
                get_f64(&props, kCGImagePropertyPixelWidth)?,
                get_f64(&props, kCGImagePropertyPixelHeight)?,
            )
        };
        if w < 1.0 || h < 1.0 {
            return None;
        }
        let kind = unsafe { source.r#type() }
            .map(|t| t.to_string())
            .unwrap_or_default();
        let format = match kind.as_str() {
            "public.jpeg" => {
                let progressive = unsafe {
                    get_dict(&props, kCGImagePropertyJFIFDictionary)
                        .and_then(|j| get(&j, kCGImagePropertyJFIFIsProgressive))
                        .and_then(|b| b.downcast_ref::<CFBoolean>().map(|b| b.as_bool()))
                };
                Format::Jpeg {
                    progressive: progressive.unwrap_or(false),
                }
            }
            "public.heic" | "public.heif" | "public.avif" | "public.heics" => Format::Heif,
            "public.tiff" => Format::Tiff,
            "public.png" => Format::Png,
            k if k.ends_with("raw-image") => Format::Raw,
            _ => Format::Other,
        };
        let o = unsafe { get_f64(&props, kCGImagePropertyOrientation) }.unwrap_or(1.0);
        Some(Source {
            content: Stored::Pixels(source),
            props,
            // The quick way for PNG reads the file itself, which is no picture here.
            format: match format {
                Format::Png if svif_core::list::is_sound(path) => Format::Other,
                f => f,
            },
            size: Size::new(w, h),
            orientation: Orientation::from_exif(o as i64),
        })
    }

    pub fn megapixels(&self) -> f64 {
        self.size.w * self.size.h / 1e6
    }

    /// How much the file can be reduced while decoding and still (almost) cover `need`, the
    /// size on screen in the stored orientation. 1 means that reducing brings nothing.
    pub fn reduction(&self, need: Size, hurry: bool) -> i32 {
        let ratio = (self.size.w / need.w).min(self.size.h / need.h) * 1.2;
        match self.format {
            // Only this step skips the slow part of a progressive file.
            Format::Jpeg { progressive: true } if hurry && ratio >= 2.0 => 8,
            // One eighth is slower than one quarter for ordinary files.
            Format::Jpeg { .. }
            | Format::Heif
            | Format::Tiff
            | Format::Raw
            | Format::Vector
            | Format::Video => {
                if ratio >= 4.0 {
                    4
                } else if ratio >= 2.0 {
                    2
                } else {
                    1
                }
            }
            // Reducing is ignored or does not save any time.
            Format::Png | Format::Other => 1,
        }
    }

    fn image(&self, reduce: i32) -> Option<CFRetained<CGImage>> {
        let source = match &self.content {
            Stored::Pixels(s) => s,
            Stored::Vector(v) => {
                let side = |v: f64| (v / reduce.max(1) as f64).round() as usize;
                return v.draw(side(self.size.w), side(self.size.h));
            }
            Stored::Video(p) => {
                let side = self.size.w.max(self.size.h) / reduce.max(1) as f64;
                return crate::media::picture(p, side.ceil() as i32);
            }
            Stored::Note => return note((NOTE / reduce.max(1) as f64) as usize),
        };
        let no = CFBoolean::new(false);
        let yes = CFBoolean::new(true);
        unsafe {
            if reduce > 1 && self.format == Format::Raw {
                // Cameras store a finished preview, developing the raw data takes much longer.
                let side = CFNumber::new_i32((self.size.w.max(self.size.h) / reduce as f64) as i32);
                let o = dict(&[
                    (kCGImageSourceCreateThumbnailFromImageIfAbsent, yes.as_ref()),
                    (kCGImageSourceThumbnailMaxPixelSize, side.as_ref()),
                    (kCGImageSourceCreateThumbnailWithTransform, no.as_ref()),
                ]);
                return source.thumbnail_at_index(0, Some(&o));
            }
            // Lazy on purpose: the pixels are decoded once, by drawing them. Asking for
            // immediate caching decodes many formats twice.
            let n = CFNumber::new_i32(reduce);
            let mut kv: Vec<(&CFString, &CFType)> = vec![
                (kCGImageSourceShouldCache, no.as_ref()),
                (kCGImageSourceShouldCacheImmediately, no.as_ref()),
            ];
            if reduce > 1 {
                kv.push((kCGImageSourceSubsampleFactor, n.as_ref()));
            }
            source.image_at_index(0, Some(&dict(&kv)))
        }
    }

    /// The whole picture in full quality, not yet turned.
    pub fn full_image(&self) -> Option<CFRetained<CGImage>> {
        match &self.content {
            Stored::Pixels(s) => unsafe { s.image_at_index(0, None) },
            Stored::Vector(_) | Stored::Video(_) | Stored::Note => self.image(1),
        }
    }

    /// The stored thumbnail when there is one, turned the right way up.
    /// `fresh` ignores the small picture that the camera saved in the file.
    pub fn thumbnail(&self, side: i32, fresh: bool) -> Option<CFRetained<CGImage>> {
        let source = match &self.content {
            Stored::Pixels(s) => s,
            Stored::Vector(v) => {
                let k = side as f64 / self.size.w.max(self.size.h);
                return v.draw(
                    (self.size.w * k).round() as usize,
                    (self.size.h * k).round() as usize,
                );
            }
            Stored::Video(p) => return crate::media::picture(p, side),
            Stored::Note => return note(side.clamp(16, NOTE as i32) as usize),
        };
        let yes = CFBoolean::new(true);
        let side = CFNumber::new_i32(side);
        unsafe {
            let o = dict(&[
                (
                    if fresh {
                        kCGImageSourceCreateThumbnailFromImageAlways
                    } else {
                        kCGImageSourceCreateThumbnailFromImageIfAbsent
                    },
                    yes.as_ref(),
                ),
                (kCGImageSourceCreateThumbnailWithTransform, yes.as_ref()),
                (kCGImageSourceThumbnailMaxPixelSize, side.as_ref()),
            ]);
            source.thumbnail_at_index(0, Some(&o))
        }
    }

    /// Memory needed at the peak, for the budget: decoded pixels twice (the system keeps its
    /// own copy) and the finished texture.
    pub fn peak_bytes(&self, reduce: i32) -> u64 {
        let r = reduce.max(1) as f64;
        let raw = (self.size.w / r + 16.0) * (self.size.h / r + 16.0) * 4.0;
        if let Stored::Vector(v) = &self.content {
            return (raw * (3.4 + v.layers as f64)) as u64;
        }
        (raw * if self.format == Format::Heif { 4.4 } else { 3.4 }) as u64
    }

    /// Decodes and uploads. `scratch` is reused between images of a worker.
    pub fn decode(
        &self,
        gpu: &Gpu,
        path: &Path,
        reduce: i32,
        scratch: &mut Option<Buffer>,
    ) -> Option<Picture> {
        let image = self.image(reduce)?;
        let (w, h) = (CGImage::width(Some(&image)), CGImage::height(Some(&image)));
        if w == 0 || h == 0 {
            return None;
        }
        let huge = w > MAX_SIDE || h > MAX_SIDE;
        let (pw, ph) = if huge { (w, h) } else { (padded(w), padded(h)) };
        let row = pw.checked_mul(4)?.next_multiple_of(256);
        let len = row.checked_mul(ph)?;
        let pixels = match scratch.take() {
            Some(b) if !huge && b.length() >= len && b.length() <= len * 2 => b,
            _ => gpu.buffer(len)?,
        };

        let space = CGImage::color_space(Some(&image));
        let info = CGImage::alpha_info(Some(&image));
        let opaque = matches!(
            info,
            CGImageAlphaInfo::None | CGImageAlphaInfo::NoneSkipFirst | CGImageAlphaInfo::NoneSkipLast
        );
        // Converting on the GPU is much faster, but only simple profiles are safe there.
        let deep = CGImage::bits_per_component(Some(&image)) > 8;
        let float = CGImage::bitmap_info(Some(&image)).0 & FLOAT != 0;
        // Eight bits are enough for the final colours, but not for linear values.
        let own = space
            .as_deref()
            .filter(|s| !huge && !float && is_matrix_profile(s) && !(deep && is_linear(s)));
        let p3 = display_p3();

        let png =
            self.format == Format::Png && own.is_some() && decode_png(path, &pixels, w, h, row).is_some();
        let alpha = if png {
            if opaque { Alpha::Opaque } else { Alpha::Straight }
        } else {
            draw_checked(&image, &pixels, (w, h, row), own.unwrap_or(&p3), opaque)?;
            if opaque {
                Alpha::Opaque
            } else {
                Alpha::Premultiplied
            }
        };
        drop(image);

        let size = Size::new(w as f64, h as f64);
        if huge {
            let (overview, factor) = gpu.overview(&pixels, w, h, row)?;
            let bytes = (len + overview.allocatedSize()) as u64;
            let content = Content::Huge {
                pixels,
                row,
                overview,
                factor,
            };
            return Some(Picture {
                content,
                pixels: size,
                stored: self.size,
                orientation: self.orientation,
                bytes,
                opaque,
            });
        }
        pad(&pixels, (w, h), (pw, ph), row);
        // None also means that both spaces are the same.
        let convert = own.and_then(|s| CGColorConversionInfo::new(Some(s), Some(&p3)));
        let texture = gpu.publish(&pixels, (pw, ph, row), convert.as_deref(), alpha)?;
        *scratch = Some(pixels);
        // The view shares memory with its parent.
        let bytes = texture.parentTexture().map_or(0, |t| t.allocatedSize()) as u64;
        Some(Picture {
            content: Content::Texture(texture),
            pixels: size,
            stored: self.size,
            orientation: self.orientation,
            bytes,
            opaque,
        })
    }
}

/// RGB primaries with simple curves and no lookup tables. Other profiles would abort the
/// process inside the GPU converter.
fn is_matrix_profile(s: &CGColorSpace) -> bool {
    if CGColorSpace::model(Some(s)) != CGColorSpaceModel::RGB || s.uses_itur_2100_tf() {
        return false;
    }
    let Some(data) = CGColorSpace::icc_data(Some(s)) else {
        return false;
    };
    let d = unsafe { data.as_bytes_unchecked() };
    let word = |o: usize| {
        d.get(o..o + 4)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    let (Some(space), Some(pcs), Some(count)) = (d.get(16..20), d.get(20..24), word(128)) else {
        return false;
    };
    if space != b"RGB " || pcs != b"XYZ " || count > 200 {
        return false;
    }
    let tags: Vec<&[u8]> = (0..count)
        .filter_map(|i| d.get(132 + i * 12..136 + i * 12))
        .collect();
    let has = |t: &[u8]| tags.contains(&t);
    [b"rXYZ", b"gXYZ", b"bXYZ", b"rTRC", b"gTRC", b"bTRC"]
        .iter()
        .all(|t| has(*t))
        && !tags
            .iter()
            .any(|t| t.starts_with(b"A2B") || t.starts_with(b"D2B"))
}

/// The red curve of the profile is a straight line, or cannot be understood.
fn is_linear(s: &CGColorSpace) -> bool {
    let Some(data) = CGColorSpace::icc_data(Some(s)) else {
        return true;
    };
    let d = unsafe { data.as_bytes_unchecked() };
    let word = |o: usize| {
        d.get(o..o + 4)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    let find = || {
        let tag = (0..word(128)?)
            .map(|i| 132 + i * 12)
            .find(|o| d.get(*o..o + 4) == Some(b"rTRC"))?;
        let at = word(tag + 4)?;
        Some(match d.get(at..at + 4)? {
            b"curv" => match word(at + 8)? {
                0 => true,
                1 => d.get(at + 12..at + 14)? == [1, 0],
                _ => false,
            },
            // The first parameter is the exponent, 1.0 in fixed point.
            b"para" => word(at + 12)? == 0x10000,
            _ => true,
        })
    };
    find().unwrap_or(true)
}

/// Draws the image, which decodes it. A broken file reports no error and simply leaves the
/// memory alone, so marks are placed first and looked for afterwards.
fn draw_checked(
    image: &CGImage,
    pixels: &Buffer,
    (w, h, row): (usize, usize, usize),
    space: &CGColorSpace,
    opaque: bool,
) -> Option<()> {
    let base = pixels.contents().as_ptr() as *mut u8;
    let spots = || {
        let n = 64;
        (0..n).flat_map(move |y| {
            (0..n).map(move |x| (y * (h - 1) / (n - 1)) * row + (x * (w - 1) / (n - 1)) * 4)
        })
    };
    let info = if opaque {
        CGImageAlphaInfo::NoneSkipLast
    } else {
        CGImageAlphaInfo::PremultipliedLast
    };
    // Opaque pixels end with 255 and premultiplied transparent ones should be zero. Some
    // programs do store white there, so a second mark decides.
    for mark in [[255, 255, 255, 0], [254, 255, 253, 0]].map(u32::from_le_bytes) {
        for o in spots() {
            unsafe { base.add(o).cast::<u32>().write(mark) };
        }
        let c = unsafe { CGBitmapContextCreate(base.cast(), w, h, 8, row, Some(space), info.0) }?;
        CGContext::set_blend_mode(Some(&c), CGBlendMode::Copy);
        CGContext::set_interpolation_quality(Some(&c), CGInterpolationQuality::None);
        let rect = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(w as f64, h as f64));
        CGContext::draw_image(Some(&c), rect, Some(image));
        drop(c);
        if spots().all(|o| unsafe { base.add(o).cast::<u32>().read() } != mark) {
            return Some(());
        }
        if opaque {
            break;
        }
    }
    None
}

/// Two to three times faster than the system decoder. None means: use that one instead.
fn decode_png(path: &Path, pixels: &Buffer, w: usize, h: usize, row: usize) -> Option<()> {
    use zune_png::{PngDecoder, zune_core::bytestream::ZCursor, zune_core::options::DecoderOptions};
    // A file much longer than its picture carries something else. It is not read into memory.
    let most = (w as u64)
        .saturating_mul(h as u64)
        .saturating_mul(8)
        .saturating_add(1 << 20);
    if std::fs::metadata(path).ok()?.len() > most {
        return None;
    }
    let file = std::fs::read(path).ok()?;
    // Colour types RGB, palette and RGBA. The decoder does not notice a cut off file, so the
    // end marker is checked as well.
    let end = [0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82];
    if !matches!(file.get(25), Some(2 | 3 | 6)) || !file.ends_with(&end) {
        return None;
    }
    let options = DecoderOptions::new_fast()
        .set_max_width(w)
        .set_max_height(h)
        .png_set_add_alpha_channel(true)
        .png_set_strip_to_8bit(true);
    let mut d = PngDecoder::new_with_options(ZCursor::new(&file), options);
    d.decode_headers().ok()?;
    let tight = w * 4;
    if d.dimensions() != Some((w, h))
        || d.output_buffer_size() != Some(tight * h)
        || tight * h > pixels.length()
    {
        return None;
    }
    let out =
        unsafe { std::slice::from_raw_parts_mut(pixels.contents().as_ptr() as *mut u8, pixels.length()) };
    // Missing rows are not reported. They must not show the previous picture.
    out[..tight * h].fill(0);
    d.decode_into(&mut out[..tight * h]).ok()?;
    // Spread the rows to their final distance, from the last one up.
    if row != tight {
        for y in (1..h).rev() {
            out.copy_within(y * tight..(y + 1) * tight, y * row);
        }
    }
    Some(())
}

/// Repeats the last column and row up to the padded size.
fn pad(pixels: &Buffer, (w, h): (usize, usize), (pw, ph): (usize, usize), row: usize) {
    let d = unsafe { std::slice::from_raw_parts_mut(pixels.contents().as_ptr() as *mut u8, row * ph) };
    if pw > w {
        for y in 0..h {
            let last = y * row + (w - 1) * 4;
            for x in w..pw {
                d.copy_within(last..last + 4, y * row + x * 4);
            }
        }
    }
    for y in h..ph {
        d.copy_within((h - 1) * row..h * row, y * row);
    }
}

#[cfg(test)]
#[path = "decode_tests.rs"]
mod tests;
