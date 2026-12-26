//! Writes an edited copy. Always starts from the original file, never from what is on screen.

use crate::decode::{Source, dict, get, get_dict};
use objc2_core_foundation::*;
use objc2_core_graphics::*;
use objc2_image_io::*;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use svif_core::edit::{Edit, format};
use svif_core::geom::{Rect, Size};
use svif_core::lang::{fill, tr};
use svif_core::orientation::Orientation;

const QUALITY: f64 = 0.93;

/// Where Core Graphics has to put the stored image, which it draws as a unit square with y up.
fn placement(o: Orientation, whole: Size, part: Rect, out: Size) -> CGAffineTransform {
    let [a, b, c, d, tx, ty] = o.affine();
    let (kx, ky) = (out.w / part.w, out.h / part.h);
    let at = |x: f64, y: f64| {
        // Stored position with y down, then the displayed one. The matrix only swaps and
        // mirrors axes, so its inverse is its transpose.
        let (s, t) = (x - tx, 1.0 - y - ty);
        let (u, v) = (a * s + c * t, b * s + d * t);
        ((u * whole.w - part.x) * kx, out.h - (v * whole.h - part.y) * ky)
    };
    let (o, x, y) = (at(0.0, 0.0), at(1.0, 0.0), at(0.0, 1.0));
    CGAffineTransform {
        a: x.0 - o.0,
        b: x.1 - o.1,
        c: y.0 - o.0,
        d: y.1 - o.1,
        tx: o.0,
        ty: o.1,
    }
}

fn render(s: &Source, edit: &Edit, kind: &str) -> Option<CFRetained<CGImage>> {
    let image = s.full_image()?;
    let shown = s.orientation.apply(s.size);
    let out = edit.result(shown);
    let o = s.orientation.turned(edit.turn);
    let whole = o.apply(s.size);
    let part = edit.crop.unwrap_or(Rect::new(0.0, 0.0, whole.w, whole.h));

    // Sixteen bits only where the file can hold them.
    let deep = CGImage::bits_per_component(Some(&image)) > 8 && matches!(kind, "public.png" | "public.tiff");
    let clear = matches!(
        CGImage::alpha_info(Some(&image)),
        CGImageAlphaInfo::None | CGImageAlphaInfo::NoneSkipLast | CGImageAlphaInfo::NoneSkipFirst
    );
    let alpha = !clear && kind != "public.jpeg";
    let info = if alpha {
        CGImageAlphaInfo::PremultipliedLast.0
    } else {
        CGImageAlphaInfo::NoneSkipLast.0
    } | if deep { 1 << 12 } else { 0 };
    let bits = if deep { 16 } else { 8 };
    let context = |space: &CGColorSpace| unsafe {
        CGBitmapContextCreate(
            std::ptr::null_mut(),
            out.w as usize,
            out.h as usize,
            bits,
            0,
            Some(space),
            info,
        )
    };
    // The colours stay in the space of the original whenever it can be drawn into.
    let own = CGImage::color_space(Some(&image)).filter(|s| {
        CGColorSpace::model(Some(s)) == CGColorSpaceModel::RGB && CGColorSpace::supports_output(s)
    });
    let c = own
        .as_deref()
        .and_then(context)
        .or_else(|| context(&crate::decode::display_p3()))?;
    if !alpha {
        CGContext::set_rgb_fill_color(Some(&c), 1.0, 1.0, 1.0, 1.0);
        CGContext::fill_rect(
            Some(&c),
            CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(out.w, out.h)),
        );
    }
    CGContext::set_interpolation_quality(Some(&c), CGInterpolationQuality::High);
    CGContext::concat_ctm(Some(&c), placement(o, whole, part, out));
    CGContext::draw_image(
        Some(&c),
        CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(1.0, 1.0)),
        Some(&image),
    );
    CGBitmapContextCreateImage(Some(&c))
}

fn with(d: Option<&CFDictionary>, kv: &[(&CFString, &CFType)]) -> Option<CFRetained<CFDictionary>> {
    unsafe {
        let m = match d {
            Some(d) => CFMutableDictionary::new_copy(None, 0, Some(d)),
            None => CFMutableDictionary::new(
                None,
                0,
                &kCFTypeDictionaryKeyCallBacks,
                &kCFTypeDictionaryValueCallBacks,
            ),
        }?;
        for (k, v) in kv {
            CFMutableDictionary::set_value(
                Some(&m),
                *k as *const CFString as *const _,
                *v as *const CFType as *const _,
            );
        }
        Some(CFRetained::cast_unchecked(m))
    }
}

/// Camera, exposure, place and description. The pixels are already turned, so no orientation.
fn metadata(s: &Source, out: Size) -> Option<CFRetained<CFDictionary>> {
    let one = CFNumber::new_i32(1);
    let (w, h) = (CFNumber::new_i32(out.w as i32), CFNumber::new_i32(out.h as i32));
    let q = CFNumber::new_f64(QUALITY);
    unsafe {
        let exif = with(
            get_dict(&s.props, kCGImagePropertyExifDictionary).as_deref(),
            &[
                (kCGImagePropertyExifPixelXDimension, w.as_ref()),
                (kCGImagePropertyExifPixelYDimension, h.as_ref()),
            ],
        )?;
        let tiff = with(
            get_dict(&s.props, kCGImagePropertyTIFFDictionary).as_deref(),
            &[(kCGImagePropertyTIFFOrientation, one.as_ref())],
        )?;
        let same: Vec<(&CFString, CFRetained<CFType>)> = [
            kCGImagePropertyGPSDictionary,
            kCGImagePropertyIPTCDictionary,
            kCGImagePropertyExifAuxDictionary,
            kCGImagePropertyDPIWidth,
            kCGImagePropertyDPIHeight,
        ]
        .into_iter()
        .filter_map(|k| Some((k, get(&s.props, k)?)))
        .collect();
        let mut all: Vec<(&CFString, &CFType)> = same.iter().map(|(k, v)| (*k, &**v)).collect();
        all.push((kCGImagePropertyExifDictionary, exif.as_ref()));
        all.push((kCGImagePropertyTIFFDictionary, tiff.as_ref()));
        all.push((kCGImagePropertyOrientation, one.as_ref()));
        all.push((kCGImageDestinationLossyCompressionQuality, q.as_ref()));
        Some(dict(&all))
    }
}

/// The finished file appears at once, an interrupted save leaves the old one alone.
/// The error is meant for the user. Worker threads only.
pub fn save(from: &Path, edit: &Edit, to: &Path) -> Result<(), String> {
    let ext = to
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_default();
    let kind = format(&ext).ok_or(tr().save_format)?;
    let s = Source::open(from).ok_or(tr().original_unreadable)?;
    let shown = s.orientation.apply(s.size);
    if !edit.suits(shown) {
        return Err(tr().file_changed.into());
    }
    let image = render(&s, edit, kind).ok_or(tr().edit_failed)?;
    let name = to.file_name().ok_or(tr().wrong_name)?.to_string_lossy();
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    let part = to.with_file_name(format!(".{name}.svif-{}-{n}", std::process::id()));
    let written = || -> Option<()> {
        let url = CFURL::from_file_path(&part)?;
        unsafe {
            let d = CGImageDestination::with_url(&url, &CFString::from_str(kind), 1, None)?;
            d.add_image(&image, metadata(&s, edit.result(shown)).as_deref());
            d.finalize().then_some(())
        }
    };
    if written().is_none() {
        let _ = std::fs::remove_file(&part);
        return Err(tr().cannot_write.into());
    }
    std::fs::rename(&part, to).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        fill(tr().save_failed, &[("error", &e)])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::display_p3;
    use crate::thumbs::load_info;

    /// Red left upper, green right upper, blue left lower, white right lower quarter.
    fn sample(path: &Path, kind: &str, orientation: i32) {
        let (w, h) = (80usize, 48usize);
        let mut px: Vec<u8> = (0..w * h)
            .flat_map(|i| match (i % w < w / 2, i / w < h / 2) {
                (true, true) => [255u8, 0, 0, 255],
                (false, true) => [0, 255, 0, 255],
                (true, false) => [0, 0, 255, 255],
                _ => [255, 255, 255, 255],
            })
            .collect();
        unsafe {
            let c = CGBitmapContextCreate(
                px.as_mut_ptr().cast(),
                w,
                h,
                8,
                w * 4,
                Some(&display_p3()),
                CGImageAlphaInfo::NoneSkipLast.0,
            )
            .unwrap();
            let i = CGBitmapContextCreateImage(Some(&c)).unwrap();
            let u = CFURL::from_file_path(path).unwrap();
            let d = CGImageDestination::with_url(&u, &CFString::from_str(kind), 1, None).unwrap();
            let model = CFString::from_str("Zkouška 1");
            let t = dict(&[(kCGImagePropertyTIFFModel, model.as_ref())]);
            let o = CFNumber::new_i32(orientation);
            d.add_image(
                &i,
                Some(&dict(&[
                    (kCGImagePropertyTIFFDictionary, t.as_ref()),
                    (kCGImagePropertyOrientation, o.as_ref()),
                ])),
            );
            assert!(d.finalize());
        }
    }

    /// Colours in the middle of the four quarters of the file as displayed.
    fn quarters(path: &Path) -> (Size, String) {
        let s = Source::open(path).unwrap();
        assert_eq!(s.orientation, Orientation::default());
        let i = s.full_image().unwrap();
        let (w, h) = (s.size.w as usize, s.size.h as usize);
        let mut px = vec![0u8; w * h * 4];
        unsafe {
            let c = CGBitmapContextCreate(
                px.as_mut_ptr().cast(),
                w,
                h,
                8,
                w * 4,
                Some(&display_p3()),
                CGImageAlphaInfo::NoneSkipLast.0,
            )
            .unwrap();
            CGContext::draw_image(
                Some(&c),
                CGRect::new(CGPoint::new(0., 0.), CGSize::new(s.size.w, s.size.h)),
                Some(&i),
            );
        }
        let text = [(1, 1), (3, 1), (1, 3), (3, 3)]
            .map(|(x, y)| {
                let o = (h * y / 4 * w + w * x / 4) * 4;
                match [px[o] > 128, px[o + 1] > 128, px[o + 2] > 128] {
                    [true, false, false] => 'R',
                    [false, true, false] => 'G',
                    [false, false, true] => 'B',
                    [true, true, true] => 'W',
                    _ => '?',
                }
            })
            .iter()
            .collect();
        (s.size, text)
    }

    #[test]
    fn edits_end_up_in_the_file() {
        let d = std::env::temp_dir().join(format!("svif-save-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let from = d.join("a.jpg");
        sample(&from, "public.jpeg", 1);
        for (name, turn, want, size) in [
            ("0.jpg", 0, "RGBW", (80., 48.)),
            ("1.png", 1, "BRWG", (48., 80.)),
            ("2.tif", 2, "WBGR", (80., 48.)),
            ("3.heic", 3, "GWRB", (48., 80.)),
        ] {
            let to = d.join(name);
            let e = Edit {
                turn,
                ..Default::default()
            };
            save(&from, &e, &to).unwrap();
            assert_eq!(quarters(&to), (Size::new(size.0, size.1), want.into()), "{name}");
            assert_eq!(load_info(&to).unwrap().model.as_deref(), Some("Zkouška 1"));
        }
        // The camera held upright: the file says "turn right" itself.
        let up = d.join("up.jpg");
        sample(&up, "public.jpeg", 6);
        let to = d.join("up_edit.jpg");
        save(&up, &Edit::default(), &to).unwrap();
        assert_eq!(quarters(&to).1, "BRWG");
        // The upper half of the turned picture, made smaller. Then over itself.
        let mut e = Edit::default();
        let shown = Size::new(48., 80.);
        e.cut(Rect::new(0., 0., 48., 40.), shown);
        e.resize(Size::new(24., 20.), shown);
        save(&up, &e, &to).unwrap();
        assert_eq!(quarters(&to), (Size::new(24., 20.), "BRBR".into()));
        save(&up, &e, &up).unwrap();
        assert_eq!(quarters(&up).0, Size::new(24., 20.));
        assert!(
            save(&up, &e, &to).is_err(),
            "the crop no longer fits the new file"
        );
        assert!(save(&from, &Edit::default(), &d.join("a.gif")).is_err());
        assert!(save(&from, &Edit::default(), &d.join("neni/a.jpg")).is_err());
        let left: Vec<_> = std::fs::read_dir(&d)
            .unwrap()
            .flatten()
            .filter(|f| f.file_name().to_string_lossy().starts_with('.'))
            .collect();
        assert!(left.is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
