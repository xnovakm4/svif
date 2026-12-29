//! Thumbnails and file information. Everything is decoded on background threads.

use crate::decode::{Format, Source, get, get_dict, get_f64};
use crate::thumbcache::{self, Cache, Key};
use objc2::rc::autoreleasepool;
use objc2_core_foundation::*;
use objc2_core_graphics::*;
use objc2_foundation::NSString;
use objc2_image_io::*;
use objc2_uniform_type_identifiers::UTType;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use svif_core::info::Info;
use svif_core::list::{FileId, file_name, is_image};

/// The least that is decoded. Smaller ones would not be faster.
pub const SIDE: i32 = 256;
/// Thumbnails that are not on screen are kept up to this many bytes.
const KEEP: usize = 200 << 20;
/// For the strip even the smallest pictures saved by cameras are enough.
pub const STRIP: i32 = 150;
/// Two of these at once would need too much memory.
const LARGE_MP: f64 = 30.0;

#[derive(Clone)]
pub struct Thumb {
    pub image: CFRetained<CGImage>,
    /// Width to height, turned by the EXIF orientation.
    pub ratio: f64,
    pub histogram: Arc<[[u32; 64]; 3]>,
    /// The size in pixels it was made for.
    pub side: i32,
    /// Images and folders inside, only for a folder that could be read.
    pub contents: Option<(usize, usize)>,
    /// Nothing shows through it.
    pub opaque: bool,
}

#[derive(Clone)]
pub enum Job {
    Image(PathBuf),
    /// `peek`: pictures from the folder may be shown on it.
    Folder {
        path: PathBuf,
        peek: bool,
        up: bool,
    },
}

impl Job {
    /// Reads a folder, which may be slow.
    fn peeks(&self) -> bool {
        matches!(self, Job::Folder { peek: true, .. })
    }
}

/// A slow folder must not take all threads from the photos.
const FOLDERS_AT_ONCE: usize = 2;

// CGImage is immutable and reference counted atomically.
unsafe impl Send for Thumb {}

/// A picture of a kind that is decoded whole gets no thumbnail over this size: it would take
/// gigabytes of memory, on several threads at once.
const WHOLE_MP: f64 = 250.0;

pub fn load_thumb(path: &Path, need: i32, large: &Mutex<()>) -> Option<Thumb> {
    let s = Source::open(path)?;
    // These are decoded whole before they are made smaller, whatever they claim to be.
    let whole = !matches!(
        s.format,
        Format::Jpeg { .. } | Format::Heif | Format::Raw | Format::Vector | Format::Video
    );
    if whole && s.megapixels() > WHOLE_MP {
        return None;
    }
    let _one = (s.format != Format::Vector && s.megapixels() > LARGE_MP)
        .then(|| large.lock().unwrap_or_else(|e| e.into_inner()));
    let shown = s.orientation.apply(s.size);
    let mut image = s.thumbnail(need.max(SIDE), false)?;
    let longest = |i: &CGImage| CGImage::width(Some(i)).max(CGImage::height(Some(i))) as f64;
    let have = longest(&image);
    if have < need as f64 * 0.9 && have * 1.1 < s.size.w.max(s.size.h) {
        image = s.thumbnail(need, true).unwrap_or(image);
    }
    let sides = |i: &CGImage| (CGImage::width(Some(i)) as f64, CGImage::height(Some(i)) as f64);
    let (mut w, mut h) = sides(&image);
    if w < 1.0 || h < 1.0 {
        return None;
    }
    // Some cameras store thumbnails with black bars. The picture is in the middle.
    let ratio = shown.w / shown.h;
    // A quite different shape is no bar: the stored thumbnail is of another picture, left
    // there by a program that changed the photo.
    if !(0.7..1.43).contains(&(w / h / ratio)) {
        image = s.thumbnail(need.max(SIDE), true)?;
        (w, h) = sides(&image);
        if w < 1.0 || h < 1.0 {
            return None;
        }
    }
    let (cw, ch) = match w / h / ratio {
        r if r > 1.02 => (h * ratio, h),
        r if r < 0.98 => (w, w / ratio),
        _ => (w, h),
    };
    let (cw, ch) = (cw.round().max(1.0), ch.round().max(1.0));
    let (pw, ph) = (cw as usize, ch as usize);
    let mut px = vec![0u8; pw * ph * 4];
    let image = unsafe {
        let space = CGColorSpace::with_name(Some(kCGColorSpaceDisplayP3));
        let c = CGBitmapContextCreate(
            px.as_mut_ptr().cast(),
            pw,
            ph,
            8,
            pw * 4,
            space.as_deref(),
            CGImageAlphaInfo::PremultipliedLast.0,
        )?;
        let place = CGRect::new(CGPoint::new((cw - w) / 2.0, (ch - h) / 2.0), CGSize::new(w, h));
        CGContext::draw_image(Some(&c), place, Some(&image));
        CGBitmapContextCreateImage(Some(&c))?
    };
    let mut histogram = [[0u32; 64]; 3];
    let mut opaque = true;
    for p in px.as_chunks::<4>().0 {
        opaque &= p[3] == 255;
        for (c, bins) in histogram.iter_mut().enumerate() {
            bins[(p[c] >> 2) as usize] += 1;
        }
    }
    Some(Thumb {
        image,
        ratio,
        histogram: Arc::new(histogram),
        side: need,
        contents: None,
        opaque,
    })
}

/// A thumbnail that still has to be written to the disk, after it was shown.
pub struct Keep(Arc<Cache>, Key, Thumb);

impl Keep {
    pub fn keep(self) {
        if self.0.write(&self.1, &self.2) {
            // Not on a thread that makes thumbnails.
            let cache = self.0;
            let run = move || cache.clean();
            let _ = std::thread::Builder::new()
                .name("thumbnail cache".into())
                .spawn(run);
        }
    }
}

/// From the disk when it was made before, otherwise from the photo. The sizes are those of
/// `thumbcache::TIERS`.
pub fn cached_thumb(
    cache: Option<&Arc<Cache>>,
    path: &Path,
    need: i32,
    large: &Mutex<()>,
) -> Option<(Thumb, Option<Keep>)> {
    let side = thumbcache::tier(need);
    let known = cache.and_then(|c| Some((c, Key::of(path)?)));
    if let Some((c, key)) = &known {
        if let Some(t) = c.read(key, side) {
            return Some((t, None));
        }
        if let Some(t) = c.read_larger(key, side) {
            let keep = Keep((*c).clone(), *key, t.clone());
            return Some((t, Some(keep)));
        }
    }
    let t = load_thumb(path, side, large)?;
    // Written by somebody while it was read, the thumbnail may be of either version.
    let keep = known.filter(|(_, key)| Key::of(path) == Some(*key));
    let keep = keep.map(|(c, key)| Keep(c.clone(), key, t.clone()));
    Some((t, keep))
}

/// Colours of the whole photo, for the automatic improvement.
pub fn histogram(path: &Path) -> Option<[[u32; 64]; 3]> {
    load_thumb(path, 256, &Mutex::new(())).map(|t| *t.histogram)
}

/// The first few images by name, and how many images and folders there are.
fn look_inside(dir: &Path) -> Option<(Vec<PathBuf>, (usize, usize))> {
    use std::os::macos::fs::MetadataExt;
    /// Kept in the cloud, reading it would start a download.
    const DATALESS: u32 = 0x4000_0000;
    let here = |p: &Path| std::fs::metadata(p).is_ok_and(|m| m.st_flags() & DATALESS == 0);
    if !here(dir) {
        return None;
    }
    let (mut images, mut folders) = (vec![], 0);
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            folders += usize::from(!file_name(&p).starts_with('.'));
        } else if is_image(&p) {
            images.push(p);
        }
    }
    svif_core::list::without_companions(&mut images);
    let n = images.len();
    // The exact order of Finder is not worth sorting thousands of names here.
    images.sort_unstable();
    // A few spare ones in case some cannot be read.
    images.truncate(12);
    images.retain(|p| here(p));
    Some((images, (n, folders)))
}

/// Shown until the pictures from a folder are ready.
pub fn plain_folder() -> Option<CFRetained<CGImage>> {
    thread_local! { static IMAGE: Option<CFRetained<CGImage>> =
    folder_thumb(None, Path::new(""), false, false, 512, &Mutex::new(())).map(|t| t.image) }
    IMAGE.with(|i| i.clone())
}

/// A folder with up to four pictures from it.
fn folder_thumb(
    cache: Option<&Arc<Cache>>,
    path: &Path,
    peek: bool,
    up: bool,
    need: i32,
    large: &Mutex<()>,
) -> Option<Thumb> {
    let inside = if peek { look_inside(path) } else { None };
    let side = need.max(SIDE) as f64;
    let (w, h) = (side, (side * 0.8).round());
    let pictures: Vec<Thumb> = inside
        .iter()
        .flat_map(|i| &i.0)
        .filter_map(|p| {
            autoreleasepool(|_| {
                let (t, keep) = cached_thumb(cache, p, need / 2, large)?;
                if let Some(k) = keep {
                    k.keep();
                }
                Some(t)
            })
        })
        .take(4)
        .collect();
    let r = |x: f64, y: f64, w: f64, h: f64| CGRect::new(CGPoint::new(x, y), CGSize::new(w, h));
    let image = unsafe {
        let space = CGColorSpace::with_name(Some(kCGColorSpaceDisplayP3));
        let c = CGBitmapContextCreate(
            std::ptr::null_mut(),
            w as usize,
            h as usize,
            8,
            0,
            space.as_deref(),
            CGImageAlphaInfo::PremultipliedLast.0,
        )?;
        let c = Some(&*c);
        let rounded = |b: CGRect, radius: f64| {
            let p = CGPath::with_rounded_rect(b, radius, radius, std::ptr::null());
            CGContext::add_path(c, Some(&p));
        };
        // Zero is at the bottom. The tab, then the body.
        CGContext::set_rgb_fill_color(c, 0.22, 0.45, 0.62, 1.0);
        rounded(r(0.0, h * 0.5, w * 0.42, h * 0.5), w * 0.05);
        CGContext::fill_path(c);
        CGContext::set_rgb_fill_color(c, 0.33, 0.61, 0.81, 1.0);
        rounded(r(0.0, 0.0, w, h * 0.88), w * 0.05);
        CGContext::fill_path(c);
        let (edge, gap) = (w * 0.06, w * 0.03);
        let area = r(edge, edge, w - 2.0 * edge, h * 0.88 - 2.0 * edge);
        let n = pictures.len();
        for (i, t) in pictures.iter().enumerate() {
            let columns = if n == 1 { 1 } else { 2 };
            let rows = if n > 2 { 2 } else { 1 };
            // The third of three takes the whole row.
            let wide = n == 3 && i == 2;
            let cw = (area.size.width - gap * (columns - 1) as f64) / columns as f64;
            let ch = (area.size.height - gap * (rows - 1) as f64) / rows as f64;
            let b = r(
                area.origin.x + (i % columns) as f64 * (cw + gap),
                area.origin.y + (rows - 1 - i / columns) as f64 * (ch + gap),
                if wide { area.size.width } else { cw },
                ch,
            );
            CGContext::save_g_state(c);
            rounded(b, w * 0.02);
            CGContext::clip(c);
            // Transparent drawings need something behind them.
            CGContext::set_rgb_fill_color(c, 0.12, 0.12, 0.12, 1.0);
            CGContext::fill_rect(c, b);
            let k = (b.size.width / t.ratio).max(b.size.height);
            let (iw, ih) = (k * t.ratio, k);
            let place = r(
                b.origin.x + (b.size.width - iw) / 2.0,
                b.origin.y + (b.size.height - ih) / 2.0,
                iw,
                ih,
            );
            CGContext::draw_image(c, place, Some(&t.image));
            CGContext::restore_g_state(c);
        }
        if up {
            let (x, y, d) = (w / 2.0, h * 0.44, h * 0.2);
            CGContext::set_rgb_stroke_color(c, 1.0, 1.0, 1.0, 0.95);
            CGContext::set_line_width(c, w * 0.045);
            CGContext::set_line_cap(c, CGLineCap::Round);
            CGContext::set_line_join(c, CGLineJoin::Round);
            CGContext::move_to_point(c, x, y - d);
            CGContext::add_line_to_point(c, x, y + d);
            CGContext::move_to_point(c, x - d * 0.8, y + d * 0.2);
            CGContext::add_line_to_point(c, x, y + d);
            CGContext::add_line_to_point(c, x + d * 0.8, y + d * 0.2);
            CGContext::stroke_path(c);
        }
        CGBitmapContextCreateImage(c)?
    };
    Some(Thumb {
        image,
        ratio: w / h,
        histogram: Arc::new([[0; 64]; 3]),
        side: need,
        contents: inside.map(|i| i.1),
        opaque: false,
    })
}

#[derive(Default)]
struct State {
    wanted: Vec<(FileId, Job)>,
    /// Folders being drawn.
    folders: usize,
    need: i32,
    /// And the size being made.
    running: HashMap<FileId, i32>,
    failed: HashSet<FileId>,
    done: HashMap<FileId, Thumb>,
}

pub struct Thumbs {
    state: Mutex<State>,
    wake: Condvar,
    large: Mutex<()>,
    /// The same for pictures on folders, so that a slow one does not hold up the photos.
    large_inside: Mutex<()>,
    /// None when thumbnails are not kept on the disk.
    cache: Mutex<Option<Arc<Cache>>>,
}

impl Thumbs {
    pub fn new(ready: impl Fn(FileId) + Send + Sync + 'static) -> Arc<Thumbs> {
        let t = Arc::new(Thumbs {
            state: Mutex::default(),
            wake: Condvar::new(),
            large: Mutex::new(()),
            large_inside: Mutex::new(()),
            cache: Mutex::new(None),
        });
        let ready = Arc::new(ready);
        for _ in 0..4 {
            let (t, ready) = (t.clone(), ready.clone());
            let run = move || {
                // Browsing comes first.
                unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0) };
                t.work(&*ready)
            };
            std::thread::Builder::new()
                .name("thumbnails".into())
                .stack_size(crate::loader::STACK)
                .spawn(run)
                .expect("a thread");
        }
        t
    }

    fn work(&self, ready: &dyn Fn(FileId)) {
        loop {
            let (id, job, need) = {
                let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    // A larger version waits until the smaller one is finished.
                    if let Some(i) = s.wanted.iter().position(|w| {
                        !s.running.contains_key(&w.0) && (s.folders < FOLDERS_AT_ONCE || !w.1.peeks())
                    }) {
                        let next = s.wanted.remove(i);
                        let need = s.need;
                        s.running.insert(next.0, need);
                        s.folders += usize::from(next.1.peeks());
                        break (next.0, next.1, need);
                    }
                    s = self.wake.wait(s).unwrap_or_else(|e| e.into_inner());
                }
            };
            let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let cache = cache.as_ref();
            let (thumb, keep) = autoreleasepool(|_| match &job {
                Job::Image(p) => cached_thumb(cache, p, need, &self.large).unzip(),
                Job::Folder { path, peek, up } => {
                    let t = folder_thumb(cache, path, *peek, *up, need, &self.large_inside);
                    (t, None)
                }
            });
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            s.running.remove(&id);
            s.folders -= usize::from(job.peeks());
            match thumb {
                Some(t) => drop(s.done.insert(id, t)),
                None => drop(s.failed.insert(id)),
            }
            drop(s);
            self.wake.notify_all();
            ready(id);
            // The user does not wait for this.
            if let Some(k) = keep.flatten() {
                autoreleasepool(|_| k.keep());
            }
        }
    }

    /// Where thumbnails are kept between starts and how many bytes they may take. None keeps
    /// them only in the memory.
    pub fn set_cache(&self, cache: Option<(PathBuf, u64)>) {
        let cache = cache.map(|(dir, limit)| Cache::new(dir, limit));
        let mut now = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = std::mem::replace(&mut *now, cache) {
            old.close();
        }
    }

    /// Where things are kept between starts, when they are.
    pub fn cache(&self) -> Option<Arc<Cache>> {
        self.cache.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Removes what is old or too much. Slow, never on the main thread.
    pub fn clean_cache(&self) {
        let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(c) = cache {
            c.clean();
        }
    }

    #[cfg(feature = "selftest")]
    pub fn is_broken(&self, id: FileId) -> bool {
        self.state.lock().unwrap().failed.contains(&id)
    }

    pub fn get(&self, id: FileId) -> Option<Thumb> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .done
            .get(&id)
            .cloned()
    }

    /// What is on screen, the most important first. Replaces the previous request, so fast
    /// scrolling does not leave a queue behind. `need` is the longer side in pixels; smaller
    /// thumbnails stay in use until the new ones are ready.
    pub fn request(&self, files: Vec<(FileId, Job)>, need: i32) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = vec![];
        s.need = need;
        let bytes = |t: &Thumb| CGImage::bytes_per_row(Some(&t.image)) * CGImage::height(Some(&t.image));
        if s.done.values().map(bytes).sum::<usize>() > KEEP {
            let keep: HashSet<FileId> = files.iter().map(|f| f.0).collect();
            let all: Vec<FileId> = s.done.keys().filter(|k| !keep.contains(k)).copied().collect();
            out = all.iter().filter_map(|k| s.done.remove(k)).collect();
        }
        s.wanted = files
            .into_iter()
            .filter(|(id, _)| {
                s.done.get(id).is_none_or(|t| t.side < need)
                    && s.running.get(id).is_none_or(|r| *r < need)
                    && !s.failed.contains(id)
            })
            .collect();
        drop(s);
        drop(out);
        self.wake.notify_all();
    }
}

/// Reads the EXIF data. Takes a few milliseconds, so never on the main thread.
pub fn load_info(path: &Path) -> Option<Info> {
    if svif_core::list::is_sound(path) {
        let (f, song) = crate::media::sound_facts(path)?;
        let m = std::fs::metadata(path).ok();
        return Some(Info {
            // Of its cover, or of the note drawn in its place.
            size: Source::open(path).map(|s| s.orientation.apply(s.size)),
            bytes: m.map_or(0, |m| m.len()),
            kind: kind_name(path),
            folder: folder_name(path),
            video: Some(svif_core::info::Video {
                seconds: f.duration,
                frames_per_second: 0.0,
                video: String::new(),
                audio: f.audio,
                song: Some(svif_core::info::Song {
                    title: song.title,
                    artist: song.artist,
                    album: song.album,
                    year: song.year,
                    sample_rate: f.sample_rate.max(0) as u32,
                    channels: f.channels.max(0) as u32,
                    bit_rate: f.bit_rate.max(0) as u32,
                }),
            }),
            ..Info::default()
        });
    }
    if svif_core::list::is_video(path) {
        let f = crate::media::facts(path)?;
        let m = std::fs::metadata(path).ok();
        return Some(Info {
            size: Some(f.size),
            bytes: m.map_or(0, |m| m.len()),
            kind: kind_name(path),
            folder: folder_name(path),
            video: Some(svif_core::info::Video {
                seconds: f.duration,
                frames_per_second: f.frames_per_second,
                video: f.video,
                audio: f.audio,
                song: None,
            }),
            ..Info::default()
        });
    }
    let s = Source::open(path)?;
    let text = |d: &Option<CFRetained<CFDictionary>>, k: &CFString| {
        get(d.as_deref()?, k)?
            .downcast_ref::<CFString>()
            .map(|s| s.to_string())
            .filter(|s| !s.trim().is_empty())
    };
    let number = |d: &Option<CFRetained<CFDictionary>>, k: &CFString| get_f64(d.as_deref()?, k);
    unsafe {
        let exif = get_dict(&s.props, kCGImagePropertyExifDictionary);
        let tiff = get_dict(&s.props, kCGImagePropertyTIFFDictionary);
        let aux = get_dict(&s.props, kCGImagePropertyExifAuxDictionary);
        let iso = exif
            .as_deref()
            .and_then(|d| get(d, kCGImagePropertyExifISOSpeedRatings))
            .and_then(|v| {
                let a = v.downcast_ref::<CFArray>()?;
                let p = (a.count() > 0).then(|| a.value_at_index(0) as *const CFType)?;
                p.as_ref()?.downcast_ref::<CFNumber>()?.as_f64()
            });
        // The old field is too small for modern cameras.
        let iso = match iso {
            Some(v) if v >= 65535.0 => number(&exif, kCGImagePropertyExifRecommendedExposureIndex)
                .filter(|v| *v > 0.0)
                .or(Some(v)),
            v => v,
        };
        Some(Info {
            size: Some(s.orientation.apply(s.size)),
            bytes: std::fs::metadata(path).map_or(0, |m| m.len()),
            exposure: number(&exif, kCGImagePropertyExifExposureTime),
            aperture: number(&exif, kCGImagePropertyExifFNumber),
            iso: iso.map(|v| v as u32),
            focal: number(&exif, kCGImagePropertyExifFocalLength),
            focal35: number(&exif, kCGImagePropertyExifFocalLenIn35mmFilm),
            bias: number(&exif, kCGImagePropertyExifExposureBiasValue),
            date: text(&exif, kCGImagePropertyExifDateTimeOriginal)
                .or_else(|| text(&exif, kCGImagePropertyExifDateTimeDigitized))
                .or_else(|| text(&tiff, kCGImagePropertyTIFFDateTime)),
            make: text(&tiff, kCGImagePropertyTIFFMake),
            model: text(&tiff, kCGImagePropertyTIFFModel),
            lens: text(&exif, kCGImagePropertyExifLensModel)
                .or_else(|| text(&aux, kCGImagePropertyExifAuxLensModel)),
            profile: text(&Some(s.props.clone()), kCGImagePropertyProfileName),
            software: text(&tiff, kCGImagePropertyTIFFSoftware),
            program: number(&exif, kCGImagePropertyExifExposureProgram).map(|v| v as u32),
            metering: number(&exif, kCGImagePropertyExifMeteringMode).map(|v| v as u32),
            flash: number(&exif, kCGImagePropertyExifFlash).map(|v| v as u32),
            dpi: number(&Some(s.props.clone()), kCGImagePropertyDPIWidth),
            place: {
                let gps = get_dict(&s.props, kCGImagePropertyGPSDictionary);
                let at = |value, reference, negative: &str| {
                    let sign = match text(&gps, reference) {
                        Some(r) if r.eq_ignore_ascii_case(negative) => -1.0,
                        _ => 1.0,
                    };
                    number(&gps, value).filter(|v| v.is_finite()).map(|v| v * sign)
                };
                at(kCGImagePropertyGPSLatitude, kCGImagePropertyGPSLatitudeRef, "S").zip(at(
                    kCGImagePropertyGPSLongitude,
                    kCGImagePropertyGPSLongitudeRef,
                    "W",
                ))
            },
            kind: kind_name(path),
            folder: folder_name(path),
            histogram: None,
            vector: s.format == Format::Vector,
            motion: svif_core::motion::find(path),
            video: None,
        })
    }
}

/// The kind of the file as the system names it.
fn kind_name(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| UTType::typeWithFilenameExtension(&NSString::from_str(&e.to_string_lossy())))
        .and_then(|t| t.localizedDescription())
        .map(|s| s.to_string())
}

fn folder_name(path: &Path) -> Option<String> {
    path.parent().map(|d| {
        let home = std::env::home_dir().and_then(|h| Some(Path::new("~").join(d.strip_prefix(h).ok()?)));
        home.as_deref().unwrap_or(d).display().to_string()
    })
}
