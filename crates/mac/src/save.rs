//! Writes an edited copy. Always starts from the original file, never from what is on screen.

use crate::decode::{Source, dict, get, get_dict};
use crate::develop::Pixels;
use crate::gpu::Gpu;
use crate::loader::Loader;
use crate::memory::stamp_of;
use objc2_core_foundation::*;
use objc2_core_graphics::*;
use objc2_image_io::*;
use objc2_metal::MTLBuffer;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;
use svif_core::edit::{Edit, Recipe, copy_name, format};
use svif_core::geom::{Affine, Rect, Size};
use svif_core::history::Stamp;
use svif_core::lang::{fill, tr};
use svif_core::list::file_name;
use svif_core::orientation::Orientation;
use svif_core::retouch::{Painter, Stroke, Surface};

const QUALITY: f64 = 0.93;

/// What finished pictures are made with.
pub struct Press {
    pub gpu: Arc<Gpu>,
    /// Gives back memory while a picture is being made.
    pub loader: Option<Arc<Loader>>,
}

/// A photo and what to do with it.
#[derive(Clone)]
pub struct Work {
    pub from: PathBuf,
    /// The version of the file that the user saw. None when it is not known.
    pub seen: Option<Stamp>,
    pub edit: Edit,
}

impl Work {
    /// Another program may write the file at any time.
    fn check(&self) -> Result<(), String> {
        let Some(s) = self.seen else { return Ok(()) };
        let now = stamp_of(&self.from).ok_or(tr().original_unreadable)?;
        let same = now.same_content(&s) && (s.inode == 0 || now.inode == 0 || s.inode == now.inode);
        if same {
            Ok(())
        } else {
            Err(tr().file_changed.into())
        }
    }
}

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

fn is_clear(image: &CGImage) -> bool {
    matches!(
        CGImage::alpha_info(Some(image)),
        CGImageAlphaInfo::None | CGImageAlphaInfo::NoneSkipLast | CGImageAlphaInfo::NoneSkipFirst
    )
}

fn area(w: f64, h: f64) -> CGRect {
    CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(w, h))
}

/// Above this many pixels the steps in between have eight bits, sixteen would not fit.
const DEEP_PIXELS: f64 = 110e6;

/// Retouching, colours, sharpness and straightening, by the same code as on screen.
fn develop(
    gpu: &Gpu,
    image: &CGImage,
    file: Size,
    r: Option<&Recipe>,
    strokes: &[Arc<Stroke>],
) -> Option<CFRetained<CGImage>> {
    let (w, h) = (CGImage::width(Some(image)), CGImage::height(Some(image)));
    let deep = (w * h) as f64 <= DEEP_PIXELS;
    let opaque = is_clear(image);
    let (bits, order, bpp) = if deep { (16, 1 << 12, 8) } else { (8, 0, 4) };
    let info = order
        | if opaque {
            CGImageAlphaInfo::NoneSkipLast.0
        } else {
            CGImageAlphaInfo::PremultipliedLast.0
        };
    let space = crate::decode::display_p3();
    let over = |b: &crate::gpu::Buffer, w: usize, h: usize, row: usize| unsafe {
        CGBitmapContextCreate(b.contents().as_ptr().cast(), w, h, bits, row, Some(&space), info)
    };
    let row = (w * bpp).next_multiple_of(256);
    let buffer = gpu.buffer(row.checked_mul(h)?)?;
    let c = over(&buffer, w, h, row)?;
    CGContext::draw_image(Some(&c), area(w as f64, h as f64), Some(image));
    drop(c);
    if !strokes.is_empty() {
        // Nobody else has the memory yet.
        let data = unsafe { std::slice::from_raw_parts_mut(buffer.contents().as_ptr() as *mut u8, row * h) };
        let mut s = Surface {
            data,
            w,
            h,
            row,
            deep,
            opaque,
        };
        Painter::default().paint(&mut s, strokes, w as f64 / file.w)?;
    }
    let Some(r) = r else {
        return CGBitmapContextCreateImage(Some(&*over(&buffer, w, h, row)?));
    };
    let source = Pixels {
        buffer,
        w,
        h,
        row,
        deep,
        opaque,
    };
    let d = gpu.develop_pixels(&source, r, w as f64 / file.w)?;
    drop(source);
    // The result is a copy, so the buffer may go.
    CGBitmapContextCreateImage(Some(&*over(&d.buffer, d.w, d.h, d.row)?))
}

/// The finished picture. `deep` allows sixteen bits when the original has them, `alpha` keeps
/// it transparent.
fn render(gpu: &Gpu, s: &Source, edit: &Edit, deep: bool, alpha: bool) -> Option<CFRetained<CGImage>> {
    let original = s.full_image()?;
    let shown = s.orientation.apply(s.size);
    let out = edit.result(shown);
    let o = edit.orient(s.orientation);
    let whole = edit.frame(shown);
    let part = edit.crop.unwrap_or(Rect::new(0.0, 0.0, whole.w, whole.h));

    // Sixteen bits only where the file can hold them.
    let deep = CGImage::bits_per_component(Some(&original)) > 8 && deep;
    let alpha = alpha && !is_clear(&original);
    // The colours stay in the space of the original whenever it can be drawn into.
    let own = CGImage::color_space(Some(&original)).filter(|s| {
        CGColorSpace::model(Some(s)) == CGColorSpaceModel::RGB && CGColorSpace::supports_output(s)
    });
    // New colours may need more than the space of the original has, on screen they have it.
    let own = own.filter(|s| edit.look.is_empty() || s.is_wide_gamut_rgb());
    let recipe = edit.recipe(s.orientation);
    let image = if recipe.is_some() || !edit.strokes.is_empty() {
        develop(gpu, &original, s.size, recipe.as_ref(), &edit.strokes)?
    } else {
        original
    };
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
    let c = own
        .as_deref()
        .and_then(context)
        .or_else(|| context(&crate::decode::display_p3()))?;
    if !alpha {
        CGContext::set_rgb_fill_color(Some(&c), 1.0, 1.0, 1.0, 1.0);
        CGContext::fill_rect(Some(&c), area(out.w, out.h));
    }
    let place = if edit.canvas.is_some() {
        // On whole pixels as on the screen, otherwise a light line stays between both.
        let r = edit.whole(Rect::new(0.0, 0.0, out.w, out.h), shown);
        placement(o, Size::new(r.w, r.h), Rect::new(-r.x, -r.y, out.w, out.h), out)
    } else {
        placement(o, whole, part, out)
    };
    if let Some(color) = edit.canvas {
        let [r, g, b] = color.map(|v| v as f64 / 255.0);
        CGContext::save_g_state(Some(&c));
        // Only around, a transparent image stays transparent.
        CGContext::add_rect(Some(&c), area(out.w, out.h));
        CGContext::add_rect(Some(&c), CGRectApplyAffineTransform(area(1.0, 1.0), place));
        CGContext::eo_clip(Some(&c));
        CGContext::set_fill_color_with_color(Some(&c), Some(&CGColor::new_srgb(r, g, b, 1.0)));
        CGContext::fill_rect(Some(&c), area(out.w, out.h));
        CGContext::restore_g_state(Some(&c));
    }
    CGContext::save_g_state(Some(&c));
    CGContext::set_interpolation_quality(Some(&c), CGInterpolationQuality::High);
    CGContext::concat_ctm(Some(&c), place);
    CGContext::draw_image(Some(&c), area(1.0, 1.0), Some(&image));
    CGContext::restore_g_state(Some(&c));
    let up = Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, out.h]);
    crate::marks::draw(
        &c,
        edit.marks.iter(),
        edit.placement(s.size, s.orientation).then(up),
    );
    CGBitmapContextCreateImage(Some(&c))
}

fn open(w: &Work) -> Result<Source, String> {
    w.check()?;
    let s = Source::open(&w.from).ok_or(tr().original_unreadable)?;
    if !w.edit.suits(s.orientation.apply(s.size)) {
        return Err(tr().file_changed.into());
    }
    Ok(s)
}

/// Memory needed at the peak: the original, its copies with changes and the result.
fn peak_bytes(s: &Source, edit: &Edit) -> u64 {
    let out = edit.result(s.orientation.apply(s.size));
    let file = s.size.w * s.size.h;
    let changed = edit.recipe(s.orientation).is_some() || !edit.strokes.is_empty();
    let copies = match changed {
        true if file <= DEEP_PIXELS => 24.0,
        true => 12.0,
        false => 0.0,
    };
    (file * (4.0 + copies) + out.w * out.h * 8.0) as u64
}

/// Only the holder gives the turn back.
struct Turn;
static TURN: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

impl Turn {
    /// None after a long wait. Whoever has it may hang on a disk that is gone, and nobody else
    /// should wait for that disk.
    fn take(wait: Duration) -> Option<Turn> {
        let taken = TURN.0.lock().unwrap_or_else(PoisonError::into_inner);
        let r = TURN.1.wait_timeout_while(taken, wait, |t| *t);
        let (mut taken, late) = r.unwrap_or_else(PoisonError::into_inner);
        if late.timed_out() {
            return None;
        }
        *taken = true;
        Some(Turn)
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        *TURN.0.lock().unwrap_or_else(PoisonError::into_inner) = false;
        TURN.1.notify_one();
    }
}

/// How long to wait for another picture.
const PATIENCE: Duration = Duration::from_secs(20);

/// One picture at a time, whoever asks for it, and what is only prepared makes room for it.
fn alone<T>(p: &Press, w: &Work, f: impl FnOnce(&Source) -> Result<T, String>) -> Result<T, String> {
    let turn = Turn::take(PATIENCE);
    let s = open(w)?;
    // Goes before the turn, so there is always one at most.
    let loader = p.loader.as_ref().filter(|_| turn.is_some());
    let _room = loader.map(|l| l.make_room(peak_bytes(&s, &w.edit)));
    let done = f(&s)?;
    // The file is read bit by bit, so it has to be the same until the end.
    w.check()?;
    Ok(done)
}

/// The photo with its changes, for printing. Worker threads only.
pub fn picture(p: &Press, w: &Work) -> Result<CFRetained<CGImage>, String> {
    alone(p, w, |s| {
        render(&p.gpu, s, &w.edit, false, false).ok_or(tr().edit_failed.into())
    })
}

/// The same as a file in memory, for the clipboard. Other applications expect tiff there.
pub fn tiff(p: &Press, w: &Work) -> Result<CFRetained<CFMutableData>, String> {
    alone(p, w, |s| {
        let image = render(&p.gpu, s, &w.edit, false, true).ok_or(tr().edit_failed)?;
        let write = || unsafe {
            let data = CFMutableData::new(None, 0)?;
            let d = CGImageDestination::with_data(&data, &CFString::from_str("public.tiff"), 1, None)?;
            d.add_image(&image, None);
            d.finalize().then_some(data)
        };
        write().ok_or(tr().edit_failed.into())
    })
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

/// The finished file appears at once, an interrupted save leaves the old one alone. Returns the
/// real place, the error is meant for the user. Worker threads only.
///
/// A file is replaced only when the user agreed, and only the one they saw: `replace` is what was
/// there then. Otherwise somebody may have taken the name since it was chosen, and the copy gets
/// the next one.
pub fn save_as(p: &Press, w: &Work, to: &Path, replace: Option<Stamp>) -> Result<PathBuf, String> {
    let part = write(p, w, to)?;
    if let (Some(old), Some(now)) = (replace, stamp_of(to)) {
        if !now.same_content(&old) || now.inode != old.inode {
            let _ = std::fs::remove_file(&part);
            return Err(tr().target_changed.into());
        }
        // Whoever could not read the old file cannot read the new one.
        if let Ok(m) = std::fs::metadata(to) {
            let _ = std::fs::set_permissions(&part, m.permissions());
        }
        return finish(&part, std::fs::rename(&part, to)).map(|()| to.to_path_buf());
    }
    let name = file_name(to).replacen("_edit.", ".", 1);
    let dir = to.parent().unwrap_or(Path::new("/"));
    place(&part, to.to_path_buf(), |taken| free(&name, dir, taken))
}

/// Under the first free name in the folder, nothing is ever replaced.
pub fn save_new(p: &Press, w: &Work, dir: &Path) -> Result<PathBuf, String> {
    let name = file_name(&w.from);
    let to = free(&name, dir, &HashSet::new());
    let part = write(p, w, &to)?;
    place(&part, to, |taken| free(&name, dir, taken))
}

fn free(name: &str, dir: &Path, taken: &HashSet<PathBuf>) -> PathBuf {
    dir.join(copy_name(name, |n| {
        let p = dir.join(n);
        // Also a broken link has a name.
        p.symlink_metadata().is_ok() || taken.contains(&p)
    }))
}

fn place(
    part: &Path,
    mut to: PathBuf,
    next: impl Fn(&HashSet<PathBuf>) -> PathBuf,
) -> Result<PathBuf, String> {
    let mut taken = HashSet::new();
    loop {
        match crate::files::rename_new(part, &to) {
            // Somebody was faster.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && taken.len() < 100 => {
                taken.insert(to);
                to = next(&taken);
            }
            r => return finish(part, r).map(|()| to),
        }
    }
}

fn finish(part: &Path, r: std::io::Result<()>) -> Result<(), String> {
    r.map_err(|e| {
        let _ = std::fs::remove_file(part);
        fill(tr().save_failed, &[("error", &e)])
    })
}

/// The whole file next to its place, only its name is not final.
fn write(p: &Press, w: &Work, to: &Path) -> Result<PathBuf, String> {
    let ext = to
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_default();
    let kind = format(&ext).ok_or(tr().save_format)?;
    to.file_name().ok_or(tr().wrong_name)?;
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    // Short, a long name of the copy has to fit too. Nobody can know it in advance.
    let moment = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let part = to.with_file_name(format!(".svif-{}-{n}-{moment:x}", std::process::id()));
    let r = alone(p, w, |s| {
        let shown = s.orientation.apply(s.size);
        let deep = matches!(kind, "public.png" | "public.tiff");
        let image = render(&p.gpu, s, &w.edit, deep, kind != "public.jpeg").ok_or(tr().edit_failed)?;
        // The file is made in memory and written here. Given a name, the system would write
        // through a link that somebody prepared under it in a folder of theirs.
        let written = || -> Option<()> {
            use std::io::Write;
            let data = CFMutableData::new(None, 0)?;
            unsafe {
                let d = CGImageDestination::with_data(&data, &CFString::from_str(kind), 1, None)?;
                d.add_image(&image, metadata(s, w.edit.result(shown)).as_deref());
                d.finalize().then_some(())?;
            }
            // A new file only: never one that is there, and never through a link.
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&part)
                .ok()?;
            // Nobody changes the data any more. Not a copy, a large picture is there once already.
            f.write_all(unsafe { data.as_bytes_unchecked() }).ok()?;
            // Some disks cannot promise that it is down, that is no failure of the copy.
            let _ = f.sync_all();
            Some(())
        };
        written().ok_or(tr().cannot_write.into())
    });
    if r.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    r.map(|()| part)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::display_p3;
    use crate::thumbs::load_info;

    fn press(gpu: &Arc<Gpu>) -> Press {
        Press {
            gpu: gpu.clone(),
            loader: None,
        }
    }
    fn work(from: &Path, edit: &Edit) -> Work {
        Work {
            from: from.to_path_buf(),
            seen: stamp_of(from),
            edit: edit.clone(),
        }
    }
    fn save(gpu: &Arc<Gpu>, from: &Path, e: &Edit, to: &Path) -> Result<(), String> {
        save_as(gpu, from, e, to, true).map(|p| assert_eq!(p, to))
    }
    fn save_as(gpu: &Arc<Gpu>, from: &Path, e: &Edit, to: &Path, replace: bool) -> Result<PathBuf, String> {
        let old = stamp_of(to).filter(|_| replace);
        super::save_as(&press(gpu), &work(from, e), to, old)
    }
    fn save_new(gpu: &Arc<Gpu>, from: &Path, e: &Edit, dir: &Path) -> Result<PathBuf, String> {
        super::save_new(&press(gpu), &work(from, e), dir)
    }
    fn picture(gpu: &Arc<Gpu>, from: &Path, e: &Edit) -> Result<CFRetained<CGImage>, String> {
        super::picture(&press(gpu), &work(from, e))
    }
    fn tiff(gpu: &Arc<Gpu>, from: &Path, e: &Edit) -> Result<CFRetained<CFMutableData>, String> {
        super::tiff(&press(gpu), &work(from, e))
    }

    #[test]
    fn nobody_waits_forever_for_a_turn() {
        let one = Turn::take(PATIENCE);
        assert!(one.is_some());
        assert!(Turn::take(Duration::from_millis(20)).is_none());
        std::thread::scope(|s| {
            let next = s.spawn(|| Turn::take(PATIENCE).is_some());
            drop(one);
            assert!(next.join().unwrap());
        });
    }

    /// Another program writes the photo or the file to be replaced, with the same size of image.
    #[test]
    fn only_what_was_seen_is_used() {
        let gpu = Gpu::new().unwrap();
        let d = std::env::temp_dir().join(format!("svif-seen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let (from, other, to) = (d.join("a.png"), d.join("other.png"), d.join("to.png"));
        sample(&from, "public.png", 1);
        let e = Edit {
            turn: 1,
            ..Edit::default()
        };
        let (p, w) = (press(&gpu), work(&from, &e));
        super::save_as(&p, &w, &to, None).unwrap();
        let old = stamp_of(&to);

        sample(&other, "public.png", 3);
        std::fs::rename(&other, &from).unwrap();
        let changed = || Err(tr().file_changed.to_string());
        assert_eq!(super::save_as(&p, &w, &to, old), changed());
        assert_eq!(super::save_new(&p, &w, &d), changed());
        assert!(super::picture(&p, &w).is_err() && super::tiff(&p, &w).is_err());
        assert_eq!(stamp_of(&to), old);

        // The user agreed to replace another file than the one that is there now.
        let w = work(&from, &e);
        std::fs::write(&to, b"something new").unwrap();
        assert_eq!(
            super::save_as(&p, &w, &to, old),
            Err(tr().target_changed.to_string())
        );
        assert_eq!(std::fs::read(&to).unwrap(), b"something new");
        assert_eq!(super::save_as(&p, &w, &to, stamp_of(&to)), Ok(to.clone()));
        let names = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name());
        assert!(names.into_iter().all(|n| !n.to_string_lossy().starts_with('.')));
        std::fs::remove_dir_all(&d).unwrap();
    }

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

    fn pixels(i: &CGImage) -> (usize, usize, Vec<u8>) {
        let (w, h) = (CGImage::width(Some(i)), CGImage::height(Some(i)));
        let mut px = vec![0u8; w * h * 4];
        unsafe {
            let c = CGBitmapContextCreate(
                px.as_mut_ptr().cast(),
                w,
                h,
                8,
                w * 4,
                Some(&display_p3()),
                CGImageAlphaInfo::PremultipliedLast.0,
            )
            .unwrap();
            CGContext::draw_image(Some(&c), area(w as f64, h as f64), Some(i));
        }
        (w, h, px)
    }

    #[test]
    fn copies_never_replace_anything() {
        let d = std::env::temp_dir().join(format!("svif-copies-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let gpu = Gpu::new().unwrap();
        let from = d.join("a.png");
        sample(&from, "public.png", 1);
        std::fs::write(d.join("a_edit.png"), "mine").unwrap();
        // The name of a link that leads nowhere is taken too.
        std::os::unix::fs::symlink(d.join("nowhere"), d.join("a_edit2.png")).unwrap();
        let e = Edit {
            turn: 1,
            ..Edit::default()
        };
        assert_eq!(save_new(&gpu, &from, &e, &d), Ok(d.join("a_edit3.png")));
        assert_eq!(save_new(&gpu, &from, &e, &d), Ok(d.join("a_edit4.png")));
        assert_eq!(std::fs::read_to_string(d.join("a_edit.png")).unwrap(), "mine");
        assert!(!d.join("nowhere").exists());
        // The name was free when the user chose it.
        let taken = d.join("a_edit.png");
        assert_eq!(save_as(&gpu, &from, &e, &taken, false), Ok(d.join("a_edit5.png")));
        assert_eq!(std::fs::read_to_string(&taken).unwrap(), "mine");
        assert_eq!(save_as(&gpu, &from, &e, &taken, true), Ok(taken.clone()));
        assert!(std::fs::read(&taken).unwrap().len() > 4);
        let part = d.join("part");
        std::fs::write(&part, "x").unwrap();
        assert!(crate::files::rename_new(&part, &from).is_err() && part.exists());
        assert!(save_new(&gpu, &from, &e, &d.join("no folder")).is_err());
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 7);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// No line shows between the photo and a canvas of the same colour.
    #[test]
    fn canvas_joins_the_photo() {
        let d = std::env::temp_dir().join(format!("svif-seam-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let gpu = Gpu::new().unwrap();
        let from = d.join("a.png");
        sample(&from, "public.png", 1);
        // Only the red quarter and red around it.
        let shown = Size::new(80.0, 48.0);
        let mut e = Edit::default();
        e.extend(Rect::new(-7.0, -5.0, 40.0, 24.0), [255, 0, 0], shown);
        e.resize(Size::new(133.0, 61.0), shown);
        let i = Source::open(&from).unwrap();
        for alpha in [false, true] {
            let (_, _, px) = pixels(&render(&gpu, &i, &e, false, alpha).unwrap());
            for (n, p) in px.as_chunks::<4>().0.iter().enumerate() {
                assert!(p[3] == 255 && p[1] < 80 && p[2] < 80, "{n} {p:?}");
            }
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Only for looking at the result: SVIF_HEAL=photo.jpg.
    #[test]
    #[ignore]
    fn look_at_healing() {
        use svif_core::geom::Point;
        use svif_core::mark::{Figure, Mark};
        use svif_core::retouch::{Kind, Stroke};
        let from = std::path::PathBuf::from(std::env::var_os("SVIF_HEAL").unwrap());
        let gpu = Gpu::new().unwrap();
        let (dirty, clean) = (from.with_extension("dirty.png"), from.with_extension("clean.png"));
        let lines = [
            vec![Point::new(1400.0, 1500.0)],
            vec![
                Point::new(600.0, 900.0),
                Point::new(1000.0, 1300.0),
                Point::new(1900.0, 1200.0),
            ],
            vec![Point::new(2300.0, 150.0), Point::new(2500.0, 700.0)],
            vec![Point::new(1500.0, 300.0)],
        ];
        let mut e = Edit::default();
        for l in &lines {
            e.marks.push(Arc::new(Mark {
                figure: Figure::Pen(l.clone()),
                place: Affine::scale(1.0, 1.0),
                width: if l.len() == 1 { 60.0 } else { 14.0 },
                color: [240, 240, 235],
                filled: false,
            }));
        }
        save(&gpu, &from, &e, &dirty).unwrap();
        let mut e = Edit::default();
        for l in lines {
            e.strokes.push(Arc::new(Stroke {
                kind: Kind::Heal,
                radius: if l.len() == 1 { 48.0 } else { 18.0 },
                points: l,
                from: None,
            }));
        }
        save(&gpu, &dirty, &e, &clean).unwrap();
    }

    /// Strokes and marks sit at the same place of the photo, whatever its orientation and turns.
    #[test]
    fn painting_follows_the_photo() {
        use svif_core::geom::Point;
        use svif_core::mark::{Figure, Mark};
        use svif_core::retouch::{Kind, Stroke};
        let d = std::env::temp_dir().join(format!("svif-paint-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let gpu = Gpu::new().unwrap();
        for v in 1..=8 {
            let from = d.join(format!("{v}.png"));
            sample(&from, "public.png", v);
            let s = Source::open(&from).unwrap();
            let shown = s.orientation.apply(s.size);
            let mut e = Edit::default();
            // Blue from the left lower quarter is cloned into the red one.
            e.strokes.push(Arc::new(Stroke {
                kind: Kind::Clone,
                points: vec![Point::new(20.0, 12.0)],
                radius: 6.0,
                from: Some(Point::new(0.0, 24.0)),
            }));
            // Drawn into what is seen, over the middle of the green quarter of the file.
            let place = e.placement(s.size, s.orientation);
            let at = place.apply(Point::new(60.0, 12.0));
            e.marks.push(Arc::new(Mark {
                figure: Figure::Box(Rect::new(at.x - 4.0, at.y - 4.0, 8.0, 8.0)),
                place: place.inverse(),
                width: 1.0,
                color: [0, 0, 0],
                filled: true,
            }));
            e.rotate(v as u8 % 4, shown);
            e.turn_over(v % 3 == 0, shown);
            let r = e.result(shown);
            e.extend(
                Rect::new(-10.0, -20.0, r.w + 15.0, r.h + 20.0),
                [255, 0, 0],
                shown,
            );
            e.settle(shown);
            let (w, h, px) = pixels(&picture(&gpu, &from, &e).unwrap());
            assert_eq!((w as f64, h as f64), (r.w + 15.0, r.h + 20.0));
            let p = e.placement(s.size, s.orientation);
            let get = |x: f64, y: f64| {
                let o = (y as usize * w + x as usize) * 4;
                [px[o], px[o + 1], px[o + 2]].map(|v| v > 128)
            };
            let file = |x, y| {
                let q = p.apply(Point::new(x, y));
                get(q.x, q.y)
            };
            assert_eq!(file(20.0, 12.0), [false, false, true], "{v} cloned");
            assert_eq!(file(4.0, 4.0), [true, false, false], "{v} the rest");
            assert_eq!(file(60.0, 12.0), [false; 3], "{v} drawn");
            assert_eq!(file(70.0, 12.0), [false, true, false], "{v} beside");
            assert_eq!(get(3.0, 3.0), [true, false, false], "{v} canvas");
            // A file of another size is refused.
            sample(&from, "public.png", v % 8 + 1);
            let same = Source::open(&from).unwrap();
            let same = same.orientation.apply(same.size) == shown;
            assert_eq!(picture(&gpu, &from, &e).is_ok(), same, "{v}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn edits_end_up_in_the_file() {
        let d = std::env::temp_dir().join(format!("svif-save-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let gpu = Gpu::new().unwrap();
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
            save(&gpu, &from, &e, &to).unwrap();
            assert_eq!(quarters(&to), (Size::new(size.0, size.1), want.into()), "{name}");
            assert_eq!(load_info(&to).unwrap().model.as_deref(), Some("Zkouška 1"));
        }
        // Turned over: left to right, upside down, and together with a turn.
        for (name, turn, upside_down, want) in [
            ("4.png", 0, false, "GRWB"),
            ("5.png", 0, true, "BWRG"),
            ("6.png", 1, false, "RBGW"),
        ] {
            let to = d.join(name);
            let size = Size::new(80., 48.);
            let mut e = Edit::default();
            e.rotate(turn, size);
            e.turn_over(upside_down, size);
            save(&gpu, &from, &e, &to).unwrap();
            assert_eq!(quarters(&to).1, want, "{name}");
        }
        // Colours and a small angle.
        let mut e = Edit::default();
        e.look.negative = true;
        e.straighten(3.0, Size::new(80., 48.));
        let to = d.join("7.png");
        save(&gpu, &from, &e, &to).unwrap();
        let (size, text) = quarters(&to);
        assert!(size.w < 80. && size.h < 48. && size.w > 60., "{size:?}");
        // The negative of red, green, blue and white is cyan, violet, yellow and black.
        assert_eq!(text, "????", "none of the plain colours stays");
        assert!(tiff(&gpu, &from, &e).unwrap().length() > 1000);
        let i = picture(&gpu, &from, &e).unwrap();
        assert_eq!(CGImage::width(Some(&i)), size.w as usize);
        // Strong colours of an ordinary photo are the same as on screen.
        let srgb = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB })).unwrap();
        let red = d.join("red.png");
        unsafe {
            let c = CGBitmapContextCreate(
                std::ptr::null_mut(),
                64,
                64,
                8,
                0,
                Some(&srgb),
                CGImageAlphaInfo::NoneSkipLast.0,
            )
            .unwrap();
            CGContext::set_fill_color_space(Some(&c), Some(&srgb));
            CGContext::set_fill_color(Some(&c), [230. / 255., 60. / 255., 40. / 255., 1.].as_ptr());
            CGContext::fill_rect(Some(&c), area(64., 64.));
            let i = CGBitmapContextCreateImage(Some(&c)).unwrap();
            let u = CFURL::from_file_path(&red).unwrap();
            let o = CGImageDestination::with_url(&u, &CFString::from_str("public.png"), 1, None).unwrap();
            o.add_image(&i, None);
            assert!(o.finalize());
        }
        let mut e = Edit::default();
        e.look.set(svif_core::look::Control::Saturation, 60.);
        let to = d.join("red_edit.png");
        save(&gpu, &red, &e, &to).unwrap();
        let h = crate::thumbs::histogram(&to).unwrap();
        assert!(h[0][63] > 0 && h[1][12..17].iter().sum::<u32>() > 0, "{h:?}");
        // The camera held upright: the file says "turn right" itself.
        let up = d.join("up.jpg");
        sample(&up, "public.jpeg", 6);
        let to = d.join("up_edit.jpg");
        save(&gpu, &up, &Edit::default(), &to).unwrap();
        assert_eq!(quarters(&to).1, "BRWG");
        // The upper half of the turned picture, made smaller. Then over itself.
        let mut e = Edit::default();
        let shown = Size::new(48., 80.);
        e.cut(Rect::new(0., 0., 48., 40.), shown);
        e.resize(Size::new(24., 20.), shown);
        save(&gpu, &up, &e, &to).unwrap();
        assert_eq!(quarters(&to), (Size::new(24., 20.), "BRBR".into()));
        save(&gpu, &up, &e, &up).unwrap();
        assert_eq!(quarters(&up).0, Size::new(24., 20.));
        assert!(
            save(&gpu, &up, &e, &to).is_err(),
            "the crop no longer fits the new file"
        );
        assert!(save(&gpu, &from, &Edit::default(), &d.join("a.gif")).is_err());
        assert!(save(&gpu, &from, &Edit::default(), &d.join("neni/a.jpg")).is_err());
        let left: Vec<_> = std::fs::read_dir(&d)
            .unwrap()
            .flatten()
            .filter(|f| f.file_name().to_string_lossy().starts_with('.'))
            .collect();
        assert!(left.is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
