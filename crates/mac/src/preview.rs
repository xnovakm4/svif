//! A look into a video among the thumbnails: short parts from several places of it, one after
//! another and again from the start, without sound. FFmpeg decodes on a thread of its own.
//!
//! What is shown the first time is also written as a small video next to the kept thumbnails,
//! by the encoder of the system. From then on only that small one plays: no large pictures to
//! decode and no jumping around a file on a slow disk.

use crate::media::{Item, Media, Small, Stop};
use crate::thumbcache::{Cache, Key};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_av_foundation::*;
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::CGImage;
use objc2_core_media::CMTime;
use objc2_core_video::*;
use objc2_foundation::{NSCopying, NSDictionary, NSNumber, NSString};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};
use svif_core::geom::Size;

/// So many places of the video are looked into.
const PARTS: usize = 6;
/// Each for this many seconds.
const PART: f64 = 1.5;
/// A video shorter than this plays whole.
const WHOLE: f64 = 12.0;
/// More pictures in a second than this are not worth showing in a thumbnail.
const RATE: f64 = 30.0;
/// A part takes at least this long, also when it has one picture only.
const SHORTEST: f64 = 1.0;
/// Two pictures further apart than this are a jump of the times in the file, not a wait.
const JUMP: f64 = 3.0;
/// The longer side of the small video that is kept.
const KEPT: i32 = 640;
/// It is not longer than this, whatever the file says about its own length.
const KEPT_TIME: f64 = 20.0;
/// Its bits in a second for every pixel.
const KEPT_BITS: f64 = 5.0;
/// The time in it counts in these parts of a second.
const TICKS: i32 = 600;
/// A picture this late is left out.
const LATE: f64 = 0.1;
/// After so many of them in a row the video is too much for this computer at its own speed,
/// and it runs slower.
const LEFT_OUT: u32 = 3;

pub struct Picture {
    pub image: CFRetained<CGImage>,
    /// Where in the video it is, in seconds.
    pub at: f64,
    /// It comes from the small video that was kept.
    pub kept: bool,
}

// CGImage is immutable and reference counted atomically.
unsafe impl Send for Picture {}

/// Runs until it is dropped.
pub struct Preview {
    quit: Arc<AtomicBool>,
    stop: Arc<Mutex<Option<Stop>>>,
    thread: Thread,
}

impl Preview {
    /// `side`: the longer side of the pictures in pixels. `show` gets them when they are due,
    /// on another thread. With a `cache` the small video is kept there.
    pub fn new(
        path: PathBuf,
        side: i32,
        cache: Option<Arc<Cache>>,
        show: impl Fn(Picture) + Send + 'static,
    ) -> Option<Preview> {
        let quit = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(Mutex::new(None));
        let (q, s) = (quit.clone(), stop.clone());
        let thread = thread::Builder::new()
            .name("preview".into())
            .spawn(move || run(&path, side, cache.as_deref(), &q, &s, &show))
            .ok()?;
        Some(Preview {
            quit,
            stop,
            thread: thread.thread().clone(),
        })
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::Relaxed);
        // The file is closed by the thread, here it is only told to hurry.
        if let Some(s) = self.stop.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            s.stop();
        }
        self.thread.unpark();
    }
}

/// Where the parts start. Nothing when the video is to play whole.
fn parts(duration: f64, can_seek: bool) -> Vec<f64> {
    if !can_seek || !duration.is_finite() || duration < WHOLE {
        return vec![];
    }
    (0..PARTS)
        .map(|i| duration * (i as f64 + 0.25) / PARTS as f64)
        .collect()
}

/// The size to decode to, before the picture is turned upright.
fn small(shown: Size, quarters: u8, side: i32) -> (i32, i32) {
    let k = (side.max(16) as f64 / shown.w.max(shown.h).max(1.0)).min(1.0);
    let (w, h) = (
        (shown.w * k).round().max(1.0) as i32,
        (shown.h * k).round().max(1.0) as i32,
    );
    if quarters % 2 == 1 { (h, w) } else { (w, h) }
}

/// What the thread works with.
struct Work<'a> {
    side: i32,
    quit: &'a AtomicBool,
    stop: &'a Mutex<Option<Stop>>,
    show: &'a dyn Fn(Picture),
}

fn run(
    path: &Path,
    side: i32,
    cache: Option<&Cache>,
    quit: &AtomicBool,
    stop: &Mutex<Option<Stop>>,
    show: &dyn Fn(Picture),
) {
    let work = Work {
        side,
        quit,
        stop,
        show,
    };
    let known = cache.and_then(|c| Some((c, Key::of(path)?)));
    if let Some((c, key)) = &known
        && let Some(kept) = c.film(key)
    {
        if run_file(&kept, From::Kept, &work) != End::Nothing {
            return;
        }
        // Nothing of it can be shown, whatever happened to it.
        let _ = std::fs::remove_file(&kept);
    }
    let from = From::Video(known.as_ref().map(|k| (k.0, &k.1)));
    // Only the small one from now on.
    if run_file(path, from, &work) == End::Kept
        && let Some(file) = known.and_then(|(c, key)| c.film(&key))
    {
        run_file(&file, From::Kept, &work);
    }
}

/// What is played.
enum From<'a> {
    /// The small video that was kept. It plays whole, as it was written.
    Kept,
    /// The video itself, and where to keep a small one.
    Video(Option<(&'a Cache, &'a Key)>),
}

#[derive(PartialEq)]
enum End {
    /// It was told to stop.
    Stopped,
    /// The file cannot be opened or has no picture to show.
    Nothing,
    /// A round was written as the small video, which is to play from now on.
    Kept,
    /// It played what it could.
    Played,
}

/// Plays a file until it is told to stop or has nothing more to show. With a place to keep it
/// plays one round only
/// when that round could be kept as a small video.
fn run_file(path: &Path, from: From, work: &Work) -> End {
    let quit = || work.quit.load(Ordering::Relaxed);
    let Ok(mut m) = Media::open_light(path) else {
        return End::Nothing;
    };
    let lock = || work.stop.lock().unwrap_or_else(|e| e.into_inner());
    *lock() = Some(m.stop());
    let (kept, keep) = match from {
        From::Kept => (true, None),
        From::Video(keep) => (false, keep),
    };
    let starts = if kept {
        vec![]
    } else {
        parts(m.facts.duration, m.facts.can_seek)
    };
    let mut size = small(m.facts.size, m.facts.quarters, work.side);
    let mut recorder = None;
    if let Some((cache, key)) = keep {
        let (w, h) = small(m.facts.size, m.facts.quarters, KEPT);
        let (w, h) = (w & !1, h & !1);
        let turned = m.facts.quarters % 2 == 1;
        let upright = if turned { (h, w) } else { (w, h) };
        recorder = cache
            .film_part(key)
            .filter(|_| w >= 32 && h >= 32)
            .and_then(|part| Recorder::new(part, upright.0 as usize, upright.1 as usize));
        // The size of the kept one, so that what is seen now is what is seen the next time.
        if recorder.is_some() {
            size = (w, h);
        }
    }
    let mut round = 0;
    let mut any = false;
    let mut end = End::Played;
    'rounds: while !quit() {
        let mut pictures = 0;
        if starts.is_empty() {
            // Again from the start, when the file lets go there.
            if round > 0 && !matches!(m.seek(0.0, false), Ok(Some(_))) {
                break;
            }
            match play(&mut m, None, size, kept, recorder.as_mut(), work) {
                Some(p) => pictures = p.0,
                None => {
                    end = End::Stopped;
                    break;
                }
            }
        }
        // Where the part before began in the file, and where it ended.
        let mut before: Option<(f64, f64)> = None;
        let mut found = 0;
        for t in &starts {
            let Ok(Some(from)) = m.seek(*t, false) else {
                continue;
            };
            // A picture that needs no other may be far before the place, and the same one as
            // for the place before. Then the video goes on from where it was, rather than
            // show the same part again.
            if let Some((_, end)) = before.filter(|b| b.0 == from)
                && !matches!(m.seek(end, true), Ok(Some(_)))
            {
                continue;
            }
            match play(&mut m, Some(PART), size, kept, recorder.as_mut(), work) {
                Some((n, end)) => {
                    pictures += n;
                    found += usize::from(n > 0);
                    before = Some((from, end));
                }
                None => {
                    end = End::Stopped;
                    break 'rounds;
                }
            }
        }
        if quit() {
            break;
        }
        // The file says it can go to another place and cannot: once from where it stands.
        if !starts.is_empty() && found == 0 && round == 0 {
            match play(&mut m, None, size, kept, None, work) {
                Some(p) => any |= p.0 > 0,
                None => end = End::Stopped,
            }
            break;
        }
        // Nothing can be shown, or a file that plays once only.
        if pictures == 0 {
            break;
        }
        any = true;
        round += 1;
        // A whole round is what the small video has to hold, not one with parts missing.
        if let Some(r) = recorder.take()
            && found == starts.len()
            && let Some((cache, key)) = keep
            && let Some(part) = r.finish()
            && cache.keep_film(key, &part).is_some()
        {
            end = End::Kept;
            break;
        }
    }
    // Closed here, not where the last one who knows about it happens to be.
    lock().take();
    drop(m);
    drop(recorder);
    match end {
        _ if quit() => End::Stopped,
        End::Played if !any => End::Nothing,
        end => end,
    }
}

/// Shows pictures from where the video stands, at their own speed, for `length` seconds or to
/// the end. How many and where it stopped, None when it was told to stop.
fn play(
    m: &mut Media,
    length: Option<f64>,
    size: (i32, i32),
    kept: bool,
    mut recorder: Option<&mut Recorder>,
    work: &Work,
) -> Option<(u32, f64)> {
    let quit = || work.quit.load(Ordering::Relaxed);
    let clock = Instant::now();
    let (mut first, mut shown, mut count) = (None, f64::NEG_INFINITY, 0);
    // The video is this much behind its own time.
    let mut slip = 0.0;
    let (mut left_out, mut last) = (0, 0.0);
    loop {
        if quit() {
            return None;
        }
        let at = match m.next() {
            Ok(Some(Item::Picture { at, .. })) => at,
            Ok(Some(Item::Sound { .. } | Item::Words { .. })) => continue,
            // Damaged from here on: the next part may be fine.
            Ok(None) | Err(_) => break,
        };
        let first = *first.get_or_insert(at);
        last = at;
        if length.is_some_and(|l| at - first >= l) {
            break;
        }
        let mut due = at - first + slip;
        // Times that jump in the file.
        let wait = due - clock.elapsed().as_secs_f64();
        if wait > JUMP {
            slip -= wait;
            due -= wait;
        }
        loop {
            let wait = due - clock.elapsed().as_secs_f64();
            if wait <= 0.0 {
                break;
            }
            if quit() {
                return None;
            }
            thread::park_timeout(Duration::from_secs_f64(wait.min(0.1)));
        }
        let late = clock.elapsed().as_secs_f64() - due;
        if late > LATE && count > 0 {
            left_out += 1;
            if left_out <= LEFT_OUT {
                if let Some(r) = recorder.as_deref_mut() {
                    r.missed += 1;
                }
                continue;
            }
            slip += late;
        }
        left_out = 0;
        if at - shown < 1.0 / (RATE + 1.0) && at >= shown {
            continue;
        }
        let Some(picture) = m.small_picture(size.0, size.1) else {
            continue;
        };
        if let Some(image) = picture.image() {
            shown = at;
            count += 1;
            (work.show)(Picture { image, at, kept });
            if let Some(r) = recorder.as_deref_mut() {
                // In the time of the video, not as late as this computer shows it.
                r.add(&picture, at - first + slip.min(0.0));
            }
        }
    }
    if let Some(r) = recorder {
        r.next_part();
    }
    // One picture, or a few far from each other, would otherwise come again at once.
    while count > 0 && clock.elapsed().as_secs_f64() < SHORTEST {
        if quit() {
            return None;
        }
        thread::park_timeout(Duration::from_secs_f64(0.05));
    }
    Some((count, last))
}

/// Writes the pictures that are shown as a small video. Used by one thread.
struct Recorder {
    writer: Retained<AVAssetWriter>,
    input: Retained<AVAssetWriterInput>,
    adaptor: Retained<AVAssetWriterInputPixelBufferAdaptor>,
    pool: CFRetained<CVPixelBufferPool>,
    part: PathBuf,
    size: (usize, usize),
    /// Where the part that is being written starts in the small video.
    start: f64,
    /// The time of the last picture in it.
    last: f64,
    pictures: u32,
    /// Pictures of the video that are not in it: this computer was too slow for them.
    missed: u32,
    /// Something went wrong, or it got too long. Nothing is kept.
    failed: bool,
    done: bool,
}

impl Recorder {
    fn new(part: PathBuf, w: usize, h: usize) -> Option<Recorder> {
        let any = |o: Retained<objc2_foundation::NSObject>| -> Retained<AnyObject> { o.into() };
        let number = |n: f64| any(Retained::into_super(Retained::into_super(NSNumber::new_f64(n))));
        let text = |s: &NSString| any(Retained::into_super(s.copy()));
        let url = crate::files::url(&part)?;
        unsafe {
            let writer = AVAssetWriter::assetWriterWithURL_fileType_error(&url, AVFileTypeMPEG4?).ok()?;
            let bits = (w * h) as f64 * KEPT_BITS;
            let compression = NSDictionary::<NSString, AnyObject>::from_retained_objects(
                &[AVVideoAverageBitRateKey?, AVVideoMaxKeyFrameIntervalKey?],
                &[number(bits), number(RATE)],
            );
            let settings = NSDictionary::<NSString, AnyObject>::from_retained_objects(
                &[
                    AVVideoCodecKey?,
                    AVVideoWidthKey?,
                    AVVideoHeightKey?,
                    AVVideoCompressionPropertiesKey?,
                ],
                &[
                    text(AVVideoCodecTypeH264?),
                    number(w as f64),
                    number(h as f64),
                    any(Retained::into_super(compression)),
                ],
            );
            if !writer.canApplyOutputSettings_forMediaType(Some(&settings), AVMediaTypeVideo?) {
                return None;
            }
            let input = AVAssetWriterInput::assetWriterInputWithMediaType_outputSettings(
                AVMediaTypeVideo?,
                Some(&settings),
            );
            // Pictures come at the speed of the video, and one that cannot be taken is left out.
            input.setExpectsMediaDataInRealTime(true);
            let adaptor = AVAssetWriterInputPixelBufferAdaptor::assetWriterInputPixelBufferAdaptorWithAssetWriterInput_sourcePixelBufferAttributes(&input, None);
            if !writer.canAddInput(&input) {
                return None;
            }
            writer.addInput(&input);
            let pool = crate::player::pool(w, h, kCVPixelFormatType_32BGRA)?;
            let r = Recorder {
                writer,
                input,
                adaptor,
                pool,
                part,
                size: (w, h),
                start: 0.0,
                last: -1.0,
                pictures: 0,
                missed: 0,
                failed: false,
                done: false,
            };
            // From here on it cleans up after itself.
            if !r.writer.startWriting() {
                return None;
            }
            r.writer
                .startSessionAtSourceTime(CMTime::with_seconds(0.0, TICKS));
            Some(r)
        }
    }

    /// `at`: seconds from the start of the part that is being written.
    fn add(&mut self, p: &Small, at: f64) {
        let at = self.start + at.max(0.0);
        // Each one later than the one before, and in whole parts of a second.
        let tick = 1.0 / TICKS as f64;
        if self.failed || (p.width, p.height) != self.size || at < self.last + 2.0 * tick {
            return;
        }
        if at > KEPT_TIME {
            self.failed = true;
            return;
        }
        unsafe {
            // It may have given up by itself, and then it must not be asked for anything.
            if self.writer.status() != AVAssetWriterStatus::Writing {
                self.failed = true;
                return;
            }
            if !self.input.isReadyForMoreMediaData() {
                self.missed += 1;
                return;
            }
            let mut b: *mut CVPixelBuffer = std::ptr::null_mut();
            let r = CVPixelBufferPool::create_pixel_buffer(None, &self.pool, NonNull::from(&mut b));
            let Some(b) = NonNull::new(b)
                .filter(|_| r == 0)
                .map(|p| CFRetained::from_raw(p))
            else {
                self.failed = true;
                return;
            };
            if CVPixelBufferLockBaseAddress(&b, CVPixelBufferLockFlags(0)) != 0 {
                self.failed = true;
                return;
            }
            let (to, stride) = (
                CVPixelBufferGetBaseAddress(&b) as *mut u8,
                CVPixelBufferGetBytesPerRow(&b),
            );
            let row = p.width * 4;
            let fits = !to.is_null()
                && stride >= row
                && CVPixelBufferGetHeight(&b) >= p.height
                && p.stride >= row
                && p.bytes.len() >= p.stride * (p.height - 1) + row;
            if fits {
                for y in 0..p.height {
                    let from = p.bytes[y * p.stride..].as_ptr();
                    std::ptr::copy_nonoverlapping(from, to.add(y * stride), row);
                }
            }
            CVPixelBufferUnlockBaseAddress(&b, CVPixelBufferLockFlags(0));
            let time = CMTime::with_seconds(at, TICKS);
            if !fits || !self.adaptor.appendPixelBuffer_withPresentationTime(&b, time) {
                self.failed = true;
                return;
            }
        }
        self.last = at;
        self.pictures += 1;
    }

    /// What comes next is another part of the video, shown right after this one.
    fn next_part(&mut self) {
        self.start = self.last.max(0.0) + 1.0 / RATE;
    }

    /// Ends the file. Where it is, None when it is not worth keeping.
    fn finish(mut self) -> Option<PathBuf> {
        // A video with holes would stay that way.
        if self.failed || self.pictures == 0 || self.missed * 5 > self.pictures {
            return None;
        }
        unsafe {
            if self.writer.status() != AVAssetWriterStatus::Writing {
                return None;
            }
            self.input.markAsFinished();
            self.writer
                .endSessionAtSourceTime(CMTime::with_seconds(self.last + 1.0 / RATE, TICKS));
            let (tx, rx) = std::sync::mpsc::channel();
            let told = block2::RcBlock::new(move || {
                let _ = tx.send(());
            });
            self.writer.finishWritingWithCompletionHandler(&told);
            let ended = rx.recv_timeout(Duration::from_secs(20)).is_ok();
            if !ended || self.writer.status() != AVAssetWriterStatus::Completed {
                return None;
            }
        }
        self.done = true;
        Some(self.part.clone())
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        if !self.done {
            unsafe {
                if self.writer.status() == AVAssetWriterStatus::Writing {
                    self.writer.cancelWriting();
                }
            }
            let _ = std::fs::remove_file(&self.part);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_of_a_video() {
        assert!(parts(5.0, true).is_empty());
        assert!(parts(600.0, false).is_empty());
        assert!(parts(f64::NAN, true).is_empty());
        let p = parts(60.0, true);
        assert_eq!(p.len(), PARTS);
        assert_eq!(p[0], 2.5);
        assert!(p.windows(2).all(|w| w[1] - w[0] == 10.0));
        // The last one has its whole length before the end.
        let p = parts(WHOLE, true);
        assert!(p[PARTS - 1] + PART <= WHOLE);
    }

    #[test]
    fn sizes() {
        assert_eq!(small(Size::new(1920.0, 1080.0), 0, 256), (256, 144));
        // Decoded lying, shown standing.
        assert_eq!(small(Size::new(1080.0, 1920.0), 1, 256), (256, 144));
        // Never larger than it is.
        assert_eq!(small(Size::new(100.0, 50.0), 0, 256), (100, 50));
    }

    /// The first look writes the small video, the second one plays only that.
    /// `SVIF_CLIPS=folder cargo test -p svif clips_kept -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn clips_kept() {
        let Some(dir) = std::env::var_os("SVIF_CLIPS") else {
            return;
        };
        let place = std::env::temp_dir().join(format!("svif-kept-{}", std::process::id()));
        let cache = Cache::new(place.clone(), 1 << 30);
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        files.sort();
        for f in files {
            let name = f.file_name().unwrap().to_string_lossy().into_owned();
            let Some(facts) = crate::media::facts(&f) else {
                continue;
            };
            let key = Key::of(&f).unwrap();
            let look = |seconds: f64| {
                let seen = Arc::new(Mutex::new(Vec::new()));
                let s = seen.clone();
                let p = Preview::new(f.clone(), 256, Some(cache.clone()), move |p| {
                    let size = (CGImage::width(Some(&p.image)), CGImage::height(Some(&p.image)));
                    s.lock().unwrap().push((p.kept, p.at, size));
                });
                thread::sleep(Duration::from_secs_f64(seconds));
                drop(p);
                thread::sleep(Duration::from_secs_f64(0.3));
                seen.lock().unwrap().clone()
            };
            // Long enough for a whole round and for the file to be closed.
            let round = if facts.duration >= WHOLE {
                PARTS as f64 * PART
            } else {
                facts.duration.max(1.0)
            };
            let first = look(round + 3.0);
            let file = cache.film(&key);
            let length = file.as_ref().and_then(|p| crate::media::facts(p));
            println!(
                "{name}: {:.1} s, {} pictures, {} of them from the kept one, which has {:?} bytes, {:?} s, {:?}",
                facts.duration,
                first.len(),
                first.iter().filter(|p| p.0).count(),
                file.as_ref()
                    .and_then(|p| std::fs::metadata(p).ok())
                    .map(|m| m.len()),
                length.as_ref().map(|l| (l.duration * 100.0).round() / 100.0),
                length.as_ref().map(|l| (l.size.w, l.size.h)),
            );
            let length = length.unwrap_or_else(|| panic!("{name}: nothing kept"));
            assert!(!first[0].0 && first.last().unwrap().0, "{name}");
            // A video of one picture.
            let one = name.starts_with("one");
            assert!(
                one || (length.duration - round).abs() < 1.0,
                "{name}: {}",
                length.duration
            );
            let ratio = length.size.w / length.size.h;
            assert!(
                (ratio - facts.size.w / facts.size.h).abs() < 0.05 && length.quarters == 0,
                "{name}"
            );
            assert!(length.size.w.max(length.size.h) <= KEPT as f64, "{name}");
            let second = look(2.0);
            assert!(
                (one || second.len() > 20) && !second.is_empty() && second.iter().all(|p| p.0),
                "{name}: {}",
                second.len()
            );
            // The same shape whichever of the two plays.
            assert!(
                (first[0].2.0 as f64 / first[0].2.1 as f64 - ratio).abs() < 0.05,
                "{name}"
            );
            assert!(
                (second[0].2.0 as f64 / second[0].2.1 as f64 - ratio).abs() < 0.05,
                "{name}"
            );
            // A damaged one is made again from the video.
            if name.starts_with("odd") {
                std::fs::write(file.as_ref().unwrap(), b"nothing").unwrap();
                let third = look(round + 3.0);
                assert!(
                    !third.is_empty() && !third[0].0 && third.last().unwrap().0,
                    "{name}"
                );
                assert!(
                    crate::media::facts(&cache.film(&key).unwrap()).is_some(),
                    "{name}"
                );
                println!("{name}: made again after it was damaged");
            }
        }
        // Nothing half written stays.
        let left: Vec<_> = std::fs::read_dir(&place)
            .unwrap()
            .flatten()
            .flat_map(|d| std::fs::read_dir(d.path()).unwrap().flatten())
            .filter(|f| f.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
        crate::thumbcache::remove_all(&place);
    }

    /// `SVIF_CLIPS=folder cargo test -p svif clips_preview -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn clips_preview() {
        let Some(dir) = std::env::var_os("SVIF_CLIPS") else {
            return;
        };
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        files.sort();
        for f in files {
            let name = f.file_name().unwrap().to_string_lossy().into_owned();
            let Some(facts) = crate::media::facts(&f) else {
                println!("{name}: not a video");
                continue;
            };
            let seen = Arc::new(Mutex::new(Vec::new()));
            let s = seen.clone();
            let started = Instant::now();
            let p = Preview::new(f.clone(), 256, None, move |p| {
                let size = (CGImage::width(Some(&p.image)), CGImage::height(Some(&p.image)));
                s.lock()
                    .unwrap()
                    .push((started.elapsed().as_secs_f64(), p.at, size));
            });
            thread::sleep(Duration::from_secs_f64(4.0));
            drop(p);
            let seen = seen.lock().unwrap().clone();
            let jumps = seen
                .windows(2)
                .filter(|w| !(0.0..0.5).contains(&(w[1].1 - w[0].1)))
                .count();
            let first = seen.first().map_or(0.0, |s| s.0);
            println!(
                "{name}: {:.1} s, {} pictures in 4 s, the first after {:.0} ms, {jumps} jumps, {:?}",
                facts.duration,
                seen.len(),
                first * 1e3,
                seen.first().map(|s| s.2)
            );
            let damaged = name.starts_with("corrupt") || name.starts_with("truncated");
            // A single picture, and one every two seconds: no faster than a part in a second.
            let few = name.starts_with("one") || name.starts_with("sparse");
            assert!(seen.len() > if damaged || few { 0 } else { 20 }, "{name}");
            assert!(!few || seen.len() <= 5, "{name}");
            // At the speed of the video, not as fast as it decodes.
            assert!(seen.len() <= 4 * 31 + 2, "{name}");
            for (_, _, (w, h)) in &seen {
                assert!(
                    *w.max(h) <= 256 && (*w as f64 / *h as f64 - facts.size.w / facts.size.h).abs() < 0.05,
                    "{name}: {w} x {h}"
                );
            }
            // One with a single picture that needs no other plays on instead.
            if facts.can_seek && facts.duration >= WHOLE && !name.contains("gop20") {
                assert!(jumps >= 1, "{name}");
            }
        }
    }
}
