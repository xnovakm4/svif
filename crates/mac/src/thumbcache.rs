//! Thumbnails kept on the disk, so that a folder seen before shows at once, also after a restart.
//! A photo is known by its name, size and time, not by its folder: its thumbnails stay good
//! after it was moved, and on a card that is connected again.

use crate::decode::dict;
use crate::thumbs::Thumb;
use objc2_core_foundation::*;
use objc2_core_graphics::*;
use objc2_image_io::*;
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The sizes that are kept, the longer side in pixels. The first is enough for the strip, where
/// the small pictures saved by cameras do.
pub const TIERS: [i32; 4] = [150, 256, 512, 1024];
/// Thumbnails nobody has looked at for this long are removed.
const KEEP: Duration = Duration::from_secs(90 * 24 * 3600);
/// A thumbnail that is used gets a new time at most this often.
const TOUCH: Duration = Duration::from_secs(24 * 3600);
/// After so many new thumbnails the limit is checked again.
const CHECK: u64 = 4000;
/// The small video of a video is kept under this number, which is no size of a thumbnail.
const FILM: i32 = 640;
/// And counts as this many thumbnails when it is decided to look at the size of everything.
const FILM_COUNTS: u64 = 100;
const MAGIC: &[u8; 8] = b"SVIFTH01";
const HEAD: usize = 8 + 8 + 8 + 16 + 4 + 8 + 192 * 4;
/// A file of the cache is never larger.
const MAX_FILE: u64 = 8 << 20;

/// The smallest kept size that is enough.
pub fn tier(need: i32) -> i32 {
    TIERS.into_iter().find(|t| *t >= need).unwrap_or(TIERS[3])
}

/// So much of the start of a photo is a part of what it is known by: the camera writes the time
/// and the orientation there.
const SAMPLE: usize = 4096;

/// What tells one version of one photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    size: u64,
    modified: u64,
    name: u128,
    /// Number of the first bytes. Zero for a file kept in the cloud, reading would download it.
    start: u128,
}

impl Key {
    /// Asks the disk. None for what is not a file with content.
    pub fn of(path: &Path) -> Option<Key> {
        let m = std::fs::metadata(path).ok()?;
        let modified = m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_nanos() as u64;
        let name = path.file_name()?.to_string_lossy().to_lowercase();
        if !m.is_file() || m.len() == 0 {
            return None;
        }
        use std::os::macos::fs::MetadataExt;
        const DATALESS: u32 = 0x4000_0000;
        let start = if m.st_flags() & DATALESS != 0 {
            0
        } else {
            let mut sample = Vec::with_capacity(SAMPLE);
            let f = std::fs::File::open(path).ok()?;
            f.take(SAMPLE as u64).read_to_end(&mut sample).ok()?;
            svif_core::history::number(&sample)
        };
        Some(Key {
            size: m.len(),
            modified,
            name: svif_core::history::number(name.as_bytes()),
            start,
        })
    }

    fn file(&self) -> String {
        let mut all = self.name.to_le_bytes().to_vec();
        all.extend(self.size.to_le_bytes());
        all.extend(self.modified.to_le_bytes());
        all.extend(self.start.to_le_bytes());
        format!("{:032x}", svif_core::history::number(&all))
    }
}

pub struct Cache {
    dir: PathBuf,
    limit: u64,
    written: AtomicU64,
    /// Turned off, nothing more is written.
    closed: AtomicBool,
}

/// "ab/ab…-256" for files of the cache, nothing else is ever touched in its folder.
fn is_ours(folder: &str, name: &str) -> bool {
    let hex = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    let Some((key, side)) = name.split_once('-') else {
        return false;
    };
    folder.len() == 2
        && hex(folder)
        && key.len() == 32
        && hex(key)
        && key.starts_with(folder)
        && match side.strip_suffix(".tmp") {
            // "256.process.number.tmp" while it is written.
            Some(part) => part.split('.').count() == 3 && part.split('.').all(|n| n.parse::<u32>().is_ok()),
            None => side.parse::<u32>().is_ok(),
        }
}

impl Cache {
    /// `limit` in bytes.
    pub fn new(dir: PathBuf, limit: u64) -> Arc<Cache> {
        Arc::new(Cache {
            dir,
            limit,
            written: AtomicU64::new(0),
            closed: AtomicBool::new(false),
        })
    }

    /// Nothing is written from now on, also by those who started before.
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }

    fn path(&self, key: &Key, side: i32) -> PathBuf {
        let name = key.file();
        self.dir.join(&name[..2]).join(format!("{name}-{side}"))
    }

    /// The small video made of a video before, see `preview.rs`.
    pub fn film(&self, key: &Key) -> Option<PathBuf> {
        let path = self.path(key, FILM);
        let m = std::fs::metadata(&path).ok().filter(|m| m.is_file())?;
        let old = m.modified().ok().and_then(|t| t.elapsed().ok());
        if old.is_some_and(|o| o > TOUCH)
            && let Ok(f) = std::fs::File::options().write(true).open(&path)
        {
            let _ = f.set_modified(SystemTime::now());
        }
        Some(path)
    }

    /// A place to write the small video of a video to. Nothing is there yet.
    pub fn film_part(&self, key: &Key) -> Option<PathBuf> {
        if self.closed.load(Ordering::Acquire) {
            return None;
        }
        let path = self.path(key, FILM);
        let folder = path.parent()?;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)
            .ok()?;
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed) as u32;
        let part = folder.join(format!("{}-{FILM}.{}.{n}.tmp", key.file(), std::process::id()));
        let _ = std::fs::remove_file(&part);
        Some(part)
    }

    /// Keeps what was written to the place from `film_part`. Where it is now.
    pub fn keep_film(&self, key: &Key, part: &Path) -> Option<PathBuf> {
        use std::os::unix::fs::PermissionsExt;
        let path = self.path(key, FILM);
        let kept = std::fs::set_permissions(part, std::fs::Permissions::from_mode(0o600))
            .and_then(|_| std::fs::rename(part, &path))
            .is_ok();
        if !kept {
            let _ = std::fs::remove_file(part);
            return None;
        }
        if self.closed.load(Ordering::Acquire) {
            let _ = std::fs::remove_file(&path);
            return None;
        }
        // As large as many thumbnails.
        let before = self.written.fetch_add(FILM_COUNTS, Ordering::Relaxed);
        if before / CHECK != (before + FILM_COUNTS) / CHECK {
            self.clean();
        }
        Some(path)
    }

    /// The thumbnail of this size, when it was made before.
    pub fn read(&self, key: &Key, side: i32) -> Option<Thumb> {
        self.read_as(key, side, side)
    }

    /// Made smaller from a larger one that is there. The photo itself does not have to be read.
    pub fn read_larger(&self, key: &Key, side: i32) -> Option<Thumb> {
        let larger = TIERS.into_iter().filter(|t| *t > side);
        larger.into_iter().find_map(|t| self.read_as(key, t, side))
    }

    fn read_as(&self, key: &Key, stored: i32, side: i32) -> Option<Thumb> {
        let path = self.path(key, stored);
        let mut f = std::fs::File::open(&path).ok()?;
        let m = f.metadata().ok()?;
        if m.len() > MAX_FILE {
            return None;
        }
        let mut all = Vec::with_capacity(m.len() as usize);
        f.read_to_end(&mut all).ok()?;
        let thumb = parse(&all, key, stored, side);
        match &thumb {
            // Damaged or of another photo with the same number.
            None => drop(std::fs::remove_file(&path)),
            Some(_) => {
                let old = m.modified().ok().and_then(|t| t.elapsed().ok());
                if old.is_some_and(|o| o > TOUCH)
                    && let Ok(f) = std::fs::File::options().write(true).open(&path)
                {
                    let _ = f.set_modified(SystemTime::now());
                }
            }
        }
        thumb
    }

    /// Keeps a thumbnail. True when the limit should be checked.
    pub fn write(&self, key: &Key, t: &Thumb) -> bool {
        if self.closed.load(Ordering::Acquire) {
            return false;
        }
        let Some(bytes) = show(key, t) else { return false };
        let path = self.path(key, t.side);
        let Some(folder) = path.parent() else { return false };
        // Small copies of photos, nobody else may see them.
        let made = std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder);
        if made.is_err() {
            return false;
        }
        // Two threads may write the same thumbnail, of a photo and of its copy.
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed) as u32;
        let part = folder.join(format!(
            "{}-{}.{}.{n}.tmp",
            key.file(),
            t.side,
            std::process::id()
        ));
        let write = || {
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&part)?;
            f.write_all(&bytes)?;
            drop(f);
            std::fs::rename(&part, &path)
        };
        if write().is_err() {
            let _ = std::fs::remove_file(&part);
            return false;
        }
        if self.closed.load(Ordering::Acquire) {
            // Turned off meanwhile, and what was there is being removed.
            let _ = std::fs::remove_file(&path);
            return false;
        }
        (self.written.fetch_add(1, Ordering::Relaxed) + 1).is_multiple_of(CHECK)
    }

    /// Removes what was not used for long, and the oldest ones when there is too much.
    pub fn clean(&self) {
        let mut all = files(&self.dir);
        let now = SystemTime::now();
        let old = |t: &SystemTime| now.duration_since(*t).is_ok_and(|d| d > KEEP);
        // Something left by a start that did not end well.
        let stale = |p: &Path, t: &SystemTime| {
            p.extension().is_some_and(|e| e == "tmp") && now.duration_since(*t).is_ok_and(|d| d > TOUCH)
        };
        all.retain(|(p, _, t)| {
            let gone = old(t) || stale(p, t);
            if gone {
                let _ = std::fs::remove_file(p);
            }
            !gone
        });
        let mut total: u64 = all.iter().map(|f| f.1).sum();
        if total <= self.limit {
            return;
        }
        // Some room, so that it does not have to be done again at once.
        let enough = self.limit / 10 * 9;
        all.sort_by_key(|f| f.2);
        for (p, len, _) in all {
            if total <= enough {
                break;
            }
            if std::fs::remove_file(&p).is_ok() {
                total -= len;
            }
        }
    }
}

/// Everything of the cache in this folder: place, size and when it was used.
fn files(dir: &Path) -> Vec<(PathBuf, u64, SystemTime)> {
    let mut out = vec![];
    for d in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let folder = d.file_name().to_string_lossy().into_owned();
        for f in std::fs::read_dir(d.path()).into_iter().flatten().flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            let Ok(m) = f.metadata() else { continue };
            if is_ours(&folder, &name) && m.is_file() {
                out.push((f.path(), m.len(), m.modified().unwrap_or(UNIX_EPOCH)));
            }
        }
    }
    out
}

/// Removes all thumbnails. What else may be in the folder stays.
pub fn remove_all(dir: &Path) {
    for (p, ..) in files(dir) {
        let _ = std::fs::remove_file(p);
    }
    for d in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        // Only when it is empty.
        let _ = std::fs::remove_dir(d.path());
    }
    let _ = std::fs::remove_dir(dir);
}

fn show(key: &Key, t: &Thumb) -> Option<Vec<u8>> {
    let kind = if t.opaque { "public.jpeg" } else { "public.png" };
    let data = CFMutableData::new(None, 0)?;
    let quality = CFNumber::new_f64(0.85);
    let written = unsafe {
        let d = CGImageDestination::with_data(&data, &CFString::from_str(kind), 1, None)?;
        let o = dict(&[(kCGImageDestinationLossyCompressionQuality, quality.as_ref())]);
        d.add_image(&t.image, Some(&o));
        d.finalize()
    };
    if !written {
        return None;
    }
    let mut out = Vec::with_capacity(HEAD + data.len());
    out.extend(MAGIC);
    out.extend(key.size.to_le_bytes());
    out.extend(key.modified.to_le_bytes());
    out.extend(key.name.to_le_bytes());
    out.extend(t.side.to_le_bytes());
    out.extend(t.ratio.to_le_bytes());
    for v in t.histogram.iter().flatten() {
        out.extend(v.to_le_bytes());
    }
    debug_assert_eq!(out.len(), HEAD);
    out.extend(data.to_vec());
    Some(out)
}

/// `stored` is the size the file should hold, `side` the one that is wanted.
fn parse(all: &[u8], key: &Key, stored: i32, side: i32) -> Option<Thumb> {
    let (head, picture) = all.split_at_checked(HEAD)?;
    let mut at = 0;
    let mut take = |n: usize| {
        at += n;
        &head[at - n..at]
    };
    let same = take(8) == MAGIC
        && take(8) == key.size.to_le_bytes()
        && take(8) == key.modified.to_le_bytes()
        && take(16) == key.name.to_le_bytes()
        && take(4) == stored.to_le_bytes();
    if !same {
        return None;
    }
    let ratio = f64::from_le_bytes(take(8).try_into().ok()?);
    let mut histogram = [[0u32; 64]; 3];
    for v in histogram.iter_mut().flatten() {
        *v = u32::from_le_bytes(take(4).try_into().ok()?);
    }
    if !(ratio.is_finite() && ratio > 0.0) {
        return None;
    }
    let data = CFData::from_bytes(picture);
    let source = unsafe { CGImageSource::with_data(&data, None) }?;
    let image = unsafe { source.image_at_index(0, None) }?;
    let (w, h) = (CGImage::width(Some(&image)), CGImage::height(Some(&image)));
    let limit = stored as usize * 2;
    if w == 0 || h == 0 || w > limit || h > limit {
        return None;
    }
    // A small photo is smaller than the size it is kept for. Nothing is made smaller than the
    // least that is made from a photo.
    let k = (side.max(crate::thumbs::SIDE) as f64 / w.max(h) as f64).min(1.0);
    let (pw, ph) = (
        ((w as f64 * k).round() as usize).max(1),
        ((h as f64 * k).round() as usize).max(1),
    );
    let alpha = CGImage::alpha_info(Some(&image));
    let opaque = matches!(
        alpha,
        CGImageAlphaInfo::None | CGImageAlphaInfo::NoneSkipFirst | CGImageAlphaInfo::NoneSkipLast
    );
    // Decoded here, not later on the main thread when it is drawn for the first time.
    let image = unsafe {
        let space = CGColorSpace::with_name(Some(kCGColorSpaceDisplayP3));
        let c = CGBitmapContextCreate(
            std::ptr::null_mut(),
            pw,
            ph,
            8,
            0,
            space.as_deref(),
            CGImageAlphaInfo::PremultipliedLast.0,
        )?;
        CGContext::set_interpolation_quality(Some(&c), CGInterpolationQuality::High);
        let place = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(pw as f64, ph as f64));
        CGContext::draw_image(Some(&c), place, Some(&image));
        CGBitmapContextCreateImage(Some(&c))?
    };
    Some(Thumb {
        image,
        ratio,
        histogram: Arc::new(histogram),
        side,
        contents: None,
        opaque,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thumbs::{cached_thumb, load_thumb};
    use std::sync::Mutex;

    fn photo(dir: &Path, name: &str, w: usize, h: usize, alpha: bool) -> PathBuf {
        let p = dir.join(name);
        let mut px = vec![0u8; w * h * 4];
        for (i, c) in px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (i % w, i / w);
            let a = if alpha && x < w / 2 { 0 } else { 255 };
            c.copy_from_slice(&[(x * 255 / w) as u8 & a, (y * 255 / h) as u8 & a, 90 & a, a]);
        }
        unsafe {
            let space = CGColorSpace::with_name(Some(kCGColorSpaceSRGB));
            let c = CGBitmapContextCreate(
                px.as_mut_ptr().cast(),
                w,
                h,
                8,
                w * 4,
                space.as_deref(),
                CGImageAlphaInfo::PremultipliedLast.0,
            )
            .unwrap();
            let image = CGBitmapContextCreateImage(Some(&c)).unwrap();
            let url = CFURL::from_file_path(&p).unwrap();
            let kind = if alpha { "public.png" } else { "public.jpeg" };
            let d = CGImageDestination::with_url(&url, &CFString::from_str(kind), 1, None).unwrap();
            d.add_image(&image, None);
            assert!(d.finalize());
        }
        p
    }

    fn place(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("svif-thumbs-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("photos")).unwrap();
        d
    }

    fn size(t: &Thumb) -> (usize, usize) {
        (CGImage::width(Some(&t.image)), CGImage::height(Some(&t.image)))
    }

    #[test]
    fn sizes_are_kept_and_made_from_larger_ones() {
        assert_eq!(
            [1, 150, 151, 256, 300, 1024, 5000].map(tier),
            [150, 150, 256, 256, 512, 1024, 1024]
        );
        let d = place("sizes");
        let cache = Cache::new(d.join("cache"), 1 << 30);
        let p = photo(&d.join("photos"), "a.jpg", 2000, 1000, false);
        let key = Key::of(&p).unwrap();
        assert!(cache.read(&key, 512).is_none() && cache.read_larger(&key, 256).is_none());
        let made = load_thumb(&p, 512, &Mutex::new(())).unwrap();
        assert!(made.opaque && size(&made) == (512, 256));
        cache.write(&key, &made);
        let back = cache.read(&key, 512).unwrap();
        assert_eq!((size(&back), back.ratio, back.side), ((512, 256), 2.0, 512));
        assert_eq!(back.histogram, made.histogram);
        assert!(back.opaque);
        // The other sizes are not there, a smaller one comes from this one.
        assert!(cache.read(&key, 256).is_none() && cache.read(&key, 1024).is_none());
        assert!(cache.read_larger(&key, 1024).is_none());
        let small = cache.read_larger(&key, 256).unwrap();
        assert_eq!((size(&small), small.side), ((256, 128), 256));
        // Nobody else may read them.
        use std::os::unix::fs::MetadataExt;
        let file = cache.path(&key, 512);
        assert_eq!(std::fs::metadata(&file).unwrap().mode() & 0o777, 0o600);
        assert_eq!(
            std::fs::metadata(file.parent().unwrap()).unwrap().mode() & 0o777,
            0o700
        );

        // A small photo stays as it is.
        let tiny = photo(&d.join("photos"), "tiny.jpg", 300, 200, false);
        let tiny_key = Key::of(&tiny).unwrap();
        let made = load_thumb(&tiny, 512, &Mutex::new(())).unwrap();
        cache.write(&tiny_key, &made);
        assert_eq!(size(&cache.read_larger(&tiny_key, 256).unwrap()), (256, 171));
        assert_eq!(size(&cache.read_larger(&tiny_key, 150).unwrap()), (256, 171));
        // The same photo in another folder is known, a changed one is not.
        std::fs::create_dir_all(d.join("other")).unwrap();
        let moved = d.join("other/A.JPG");
        std::fs::rename(&p, &moved).unwrap();
        assert_eq!(Key::of(&moved), Some(key));
        let o = std::fs::File::options().write(true).open(&moved).unwrap();
        o.set_modified(SystemTime::now() + Duration::from_secs(5))
            .unwrap();
        let changed = Key::of(&moved).unwrap();
        assert!(changed != key && cache.read(&changed, 512).is_none());
        // A damaged file is refused and removed.
        std::fs::write(&file, b"SVIFTH01 and nothing else").unwrap();
        assert!(cache.read(&key, 512).is_none() && !file.exists());
        let mut bytes = show(&key, &made).unwrap();
        bytes.truncate(HEAD + 20);
        std::fs::write(&file, bytes).unwrap();
        assert!(cache.read(&key, 512).is_none() && !file.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn transparent_pictures_stay_transparent() {
        let d = place("alpha");
        let cache = Cache::new(d.join("cache"), 1 << 30);
        let p = photo(&d.join("photos"), "a.png", 400, 200, true);
        let large = Mutex::new(());
        let first = cached_thumb(Some(&cache), &p, 256, &large).unwrap();
        assert!(!first.0.opaque && first.1.is_some());
        first.1.unwrap().keep();
        // From the disk now, the photo is gone.
        std::fs::remove_file(&p).unwrap();
        std::fs::write(&p, b"x").unwrap();
        let key = Key::of(&p);
        assert!(cached_thumb(Some(&cache), &p, 256, &large).is_none(), "{key:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_photo_is_read_only_once() {
        let d = place("once");
        let cache = Cache::new(d.join("cache"), 1 << 30);
        let p = photo(&d.join("photos"), "a.jpg", 1200, 800, false);
        let large = Mutex::new(());
        let (t, keep) = cached_thumb(Some(&cache), &p, 300, &large).unwrap();
        assert_eq!((t.side, size(&t)), (512, (512, 341)));
        keep.unwrap().keep();
        // Its content is not needed any more, only its name, size and time.
        let (len, time) = {
            let m = std::fs::metadata(&p).unwrap();
            (m.len(), m.modified().unwrap())
        };
        let mut bytes = std::fs::read(&p).unwrap();
        bytes[SAMPLE..].fill(0);
        assert_eq!(bytes.len() as u64, len);
        std::fs::write(&p, bytes).unwrap();
        let o = std::fs::File::options().write(true).open(&p).unwrap();
        o.set_modified(time).unwrap();
        let (again, keep) = cached_thumb(Some(&cache), &p, 512, &large).unwrap();
        assert!(keep.is_none() && size(&again) == (512, 341));
        // A smaller one is made from it and kept too.
        let (small, keep) = cached_thumb(Some(&cache), &p, 150, &large).unwrap();
        assert_eq!((small.side, size(&small)), (150, (256, 171)));
        // Another picture of the same name, size and time is another photo.
        let mut other = std::fs::read(&p).unwrap();
        other[100] ^= 1;
        std::fs::create_dir_all(d.join("other")).unwrap();
        let q = d.join("other/a.jpg");
        std::fs::write(&q, other).unwrap();
        let o = std::fs::File::options().write(true).open(&q).unwrap();
        o.set_modified(time).unwrap();
        let (mine, theirs) = (Key::of(&p).unwrap(), Key::of(&q).unwrap());
        assert!((mine.size, mine.modified, mine.name) == (theirs.size, theirs.modified, theirs.name));
        assert!(mine != theirs && cache.read(&theirs, 512).is_none() && cache.read(&mine, 512).is_some());
        keep.unwrap().keep();
        let key = Key::of(&p).unwrap();
        assert!(cache.read(&key, 150).is_some());
        // Without the cache nothing is written.
        let q = photo(&d.join("photos"), "b.jpg", 600, 400, false);
        let (_, keep) = cached_thumb(None, &q, 256, &large).unwrap();
        assert!(keep.is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// `SVIF_MEASURE=folder cargo test --release -p svif measure_cache -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn measure_cache() {
        let Some(from) = std::env::var_os("SVIF_MEASURE") else {
            return;
        };
        let d = place("measure");
        let cache = Cache::new(d.join("cache"), 8 << 30);
        let mut photos: Vec<PathBuf> = std::fs::read_dir(from)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        photos.sort();
        photos.truncate(400);
        let large = Mutex::new(());
        for side in [256, 150] {
            for round in ["made", "from the disk"] {
                let start = std::time::Instant::now();
                let mut n = 0;
                for p in &photos {
                    objc2::rc::autoreleasepool(|_| {
                        if let Some((_, keep)) = cached_thumb(Some(&cache), p, side, &large) {
                            n += 1;
                            if let Some(k) = keep {
                                k.keep();
                            }
                        }
                    });
                }
                let ms = start.elapsed().as_secs_f64() * 1e3;
                println!(
                    "{side} px {round}: {n} thumbnails, {:.2} ms each",
                    ms / n.max(1) as f64
                );
            }
        }
        let bytes: u64 = files(&cache.dir).iter().map(|f| f.1).sum();
        println!("{} KiB on the disk", bytes >> 10);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn old_and_too_many_thumbnails_are_removed() {
        let d = place("clean");
        let dir = d.join("cache");
        let cache = Cache::new(dir.clone(), 1 << 30);
        let large = Mutex::new(());
        let photos: Vec<PathBuf> = (0..6)
            .map(|i| photo(&d.join("photos"), &format!("{i}.jpg"), 300 + i * 10, 200, false))
            .collect();
        for p in &photos {
            cached_thumb(Some(&cache), p, 256, &large)
                .unwrap()
                .1
                .unwrap()
                .keep();
        }
        let age = |p: &Path, days: u64| {
            let f = cache.path(&Key::of(p).unwrap(), 256);
            let o = std::fs::File::options().write(true).open(f).unwrap();
            o.set_modified(SystemTime::now() - Duration::from_secs(days * 24 * 3600))
                .unwrap();
        };
        // Left by a start that was killed while it wrote.
        let key = Key::of(&photos[5]).unwrap();
        let stale = cache
            .path(&key, 512)
            .with_file_name(format!("{}-512.77.3.tmp", key.file()));
        std::fs::write(&stale, "half").unwrap();
        let o = std::fs::File::options().write(true).open(&stale).unwrap();
        o.set_modified(SystemTime::now() - Duration::from_secs(2 * 24 * 3600))
            .unwrap();
        let fresh = stale.with_file_name(format!("{}-512.77.4.tmp", key.file()));
        std::fs::write(&fresh, "half").unwrap();
        // Somebody else's file in the folder is left alone.
        std::fs::write(dir.join("notes.txt"), "mine").unwrap();
        let foreign = dir.join("ab");
        std::fs::create_dir_all(&foreign).unwrap();
        std::fs::write(foreign.join("picture.jpg"), "mine").unwrap();
        age(&photos[0], 100);
        age(&photos[1], 30);
        age(&photos[2], 20);
        cache.clean();
        let left = |c: &Cache| {
            photos
                .iter()
                .map(|p| c.read(&Key::of(p).unwrap(), 256).is_some())
                .collect::<Vec<_>>()
        };
        assert_eq!(left(&cache), [false, true, true, true, true, true]);
        assert!(!stale.exists() && fresh.exists());
        // Reading made the two old ones new again.
        age(&photos[1], 30);
        age(&photos[2], 20);
        let one = std::fs::metadata(cache.path(&Key::of(&photos[3]).unwrap(), 256))
            .unwrap()
            .len();
        let small = Cache::new(dir.clone(), one * 4);
        small.clean();
        assert_eq!(left(&small), [false, false, false, true, true, true]);
        remove_all(&dir);
        assert_eq!(left(&cache), [false; 6]);
        assert!(!fresh.exists());
        // Turned off, nothing is written any more.
        cache.close();
        let (_, keep) = cached_thumb(Some(&cache), &photos[0], 256, &large).unwrap();
        keep.unwrap().keep();
        assert_eq!(left(&cache), [false; 6]);
        assert_eq!(std::fs::read_to_string(dir.join("notes.txt")).unwrap(), "mine");
        assert!(foreign.join("picture.jpg").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
