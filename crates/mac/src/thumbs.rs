//! Thumbnails and file information. Everything is decoded on background threads.

use crate::decode::{Format, Source, get, get_dict, get_f64};
use objc2::rc::autoreleasepool;
use objc2_core_foundation::*;
use objc2_core_graphics::*;
use objc2_image_io::*;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use svif_core::info::Info;
use svif_core::list::FileId;

/// The least that is decoded. Smaller ones would not be faster.
const SIDE: i32 = 256;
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
}

// CGImage is immutable and reference counted atomically.
unsafe impl Send for Thumb {}

pub fn load_thumb(path: &Path, need: i32, large: &Mutex<()>) -> Option<Thumb> {
    let s = Source::open(path)?;
    let _one = (s.format != Format::Vector && s.megapixels() > LARGE_MP)
        .then(|| large.lock().unwrap_or_else(|e| e.into_inner()));
    let shown = s.orientation.apply(s.size);
    let mut image = s.thumbnail(need.max(SIDE), false)?;
    let longest = |i: &CGImage| CGImage::width(Some(i)).max(CGImage::height(Some(i))) as f64;
    let have = longest(&image);
    if have < need as f64 * 0.9 && have * 1.1 < s.size.w.max(s.size.h) {
        image = s.thumbnail(need, true).unwrap_or(image);
    }
    let (w, h) = (
        CGImage::width(Some(&image)) as f64,
        CGImage::height(Some(&image)) as f64,
    );
    if w < 1.0 || h < 1.0 {
        return None;
    }
    // Some cameras store thumbnails with black bars. The picture is in the middle.
    let ratio = shown.w / shown.h;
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
    for p in px.as_chunks::<4>().0 {
        for (c, bins) in histogram.iter_mut().enumerate() {
            bins[(p[c] >> 2) as usize] += 1;
        }
    }
    Some(Thumb {
        image,
        ratio,
        histogram: Arc::new(histogram),
        side: need,
    })
}

#[derive(Default)]
struct State {
    wanted: Vec<(FileId, PathBuf)>,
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
}

impl Thumbs {
    pub fn new(ready: impl Fn(FileId) + Send + Sync + 'static) -> Arc<Thumbs> {
        let t = Arc::new(Thumbs {
            state: Mutex::default(),
            wake: Condvar::new(),
            large: Mutex::new(()),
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
                .spawn(run)
                .expect("a thread");
        }
        t
    }

    fn work(&self, ready: &dyn Fn(FileId)) {
        loop {
            let (id, path, need) = {
                let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    // A larger version waits until the smaller one is finished.
                    if let Some(i) = s.wanted.iter().position(|w| !s.running.contains_key(&w.0)) {
                        let next = s.wanted.remove(i);
                        let need = s.need;
                        s.running.insert(next.0, need);
                        break (next.0, next.1, need);
                    }
                    s = self.wake.wait(s).unwrap_or_else(|e| e.into_inner());
                }
            };
            let thumb = autoreleasepool(|_| load_thumb(&path, need, &self.large));
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            s.running.remove(&id);
            match thumb {
                Some(t) => drop(s.done.insert(id, t)),
                None => drop(s.failed.insert(id)),
            }
            drop(s);
            self.wake.notify_all();
            ready(id);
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
    pub fn request(&self, files: Vec<(FileId, PathBuf)>, need: i32) {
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
            histogram: None,
            vector: s.format == Format::Vector,
            motion: svif_core::motion::find(path),
        })
    }
}
