//! A look into a video among the thumbnails: short parts from several places of it, one after
//! another and again from the start, without sound. FFmpeg decodes on a thread of its own.

use crate::media::{Item, Media, Stop};
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::CGImage;
use std::path::{Path, PathBuf};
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
/// A picture this late is left out.
const LATE: f64 = 0.1;
/// After so many of them in a row the video is too much for this computer at its own speed,
/// and it runs slower.
const LEFT_OUT: u32 = 3;

pub struct Picture {
    pub image: CFRetained<CGImage>,
    /// Where in the video it is, in seconds.
    pub at: f64,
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
    /// on another thread.
    pub fn new(path: PathBuf, side: i32, show: impl Fn(Picture) + Send + 'static) -> Option<Preview> {
        let quit = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(Mutex::new(None));
        let (q, s) = (quit.clone(), stop.clone());
        let thread = thread::Builder::new()
            .name("preview".into())
            .spawn(move || run(&path, side, &q, &s, &show))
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

fn run(path: &Path, side: i32, quit: &AtomicBool, stop: &Mutex<Option<Stop>>, show: &dyn Fn(Picture)) {
    let Ok(mut m) = Media::open_light(path) else {
        return;
    };
    *stop.lock().unwrap_or_else(|e| e.into_inner()) = Some(m.stop());
    let size = small(m.facts.size, m.facts.quarters, side);
    let starts = parts(m.facts.duration, m.facts.can_seek);
    let mut round = 0;
    while !quit.load(Ordering::Relaxed) {
        let mut pictures = 0;
        if starts.is_empty() {
            // Again from the start, when the file lets go there.
            if round > 0 && !matches!(m.seek(0.0, false), Ok(Some(_))) {
                break;
            }
            pictures = play(&mut m, None, size, quit, show).map_or(0, |p| p.0);
        }
        // Where the part before began in the file, and where it ended.
        let mut before: Option<(f64, f64)> = None;
        let mut found = starts.is_empty();
        for t in &starts {
            let Ok(Some(from)) = m.seek(*t, false) else {
                continue;
            };
            found = true;
            // A picture that needs no other may be far before the place, and the same one as
            // for the place before. Then the video goes on from where it was, rather than
            // show the same part again.
            if let Some((_, end)) = before.filter(|b| b.0 == from)
                && !matches!(m.seek(end, true), Ok(Some(_)))
            {
                continue;
            }
            match play(&mut m, Some(PART), size, quit, show) {
                Some((n, end)) => {
                    pictures += n;
                    before = Some((from, end));
                }
                None => break,
            }
        }
        // The file says it can go to another place and cannot: once from where it stands.
        if !found && round == 0 && !quit.load(Ordering::Relaxed) {
            play(&mut m, None, size, quit, show);
            break;
        }
        // Nothing can be shown, or a file that plays once only.
        if pictures == 0 {
            break;
        }
        round += 1;
    }
    // Closed here, not where the last one who knows about it happens to be.
    stop.lock().unwrap_or_else(|e| e.into_inner()).take();
    drop(m);
}

/// Shows pictures from where the video stands, at their own speed, for `length` seconds or to
/// the end. How many and where it stopped, None when it was told to stop.
fn play(
    m: &mut Media,
    length: Option<f64>,
    size: (i32, i32),
    quit: &AtomicBool,
    show: &dyn Fn(Picture),
) -> Option<(u32, f64)> {
    let clock = Instant::now();
    let (mut first, mut shown, mut count) = (None, f64::NEG_INFINITY, 0);
    // The video is this much behind its own time.
    let mut slip = 0.0;
    let (mut left_out, mut last) = (0, 0.0);
    loop {
        if quit.load(Ordering::Relaxed) {
            return None;
        }
        let at = match m.next() {
            Ok(Some(Item::Picture { at, .. })) => at,
            Ok(Some(Item::Sound { .. })) => continue,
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
            if quit.load(Ordering::Relaxed) {
                return None;
            }
            thread::park_timeout(Duration::from_secs_f64(wait.min(0.1)));
        }
        let late = clock.elapsed().as_secs_f64() - due;
        if late > LATE && count > 0 {
            left_out += 1;
            if left_out <= LEFT_OUT {
                continue;
            }
            slip += late;
        }
        left_out = 0;
        if at - shown < 1.0 / (RATE + 1.0) && at >= shown {
            continue;
        }
        if let Some(image) = m.small_picture(size.0, size.1) {
            shown = at;
            count += 1;
            show(Picture { image, at });
        }
    }
    // One picture, or a few far from each other, would otherwise come again at once.
    while count > 0 && clock.elapsed().as_secs_f64() < SHORTEST {
        if quit.load(Ordering::Relaxed) {
            return None;
        }
        thread::park_timeout(Duration::from_secs_f64(0.05));
    }
    Some((count, last))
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
            let p = Preview::new(f.clone(), 256, move |p| {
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
