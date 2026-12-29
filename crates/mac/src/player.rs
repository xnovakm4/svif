//! Plays a video file. FFmpeg reads and decodes it on a thread of its own, the system shows
//! the pictures and plays the sound in step with each other.

use crate::media::{Facts, Item, Media, RATE, Stop};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
use objc2_av_foundation::*;
use objc2_core_audio_types::{
    AudioStreamBasicDescription, kAudioFormatFlagsNativeFloatPacked, kAudioFormatLinearPCM,
};
use objc2_core_foundation::{CFDictionary, CFMutableDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::*;
use objc2_core_video::*;
use objc2_foundation::{NSNotification, NSNotificationCenter};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use svif_core::subtitles::{self, Cue, Track};

/// Decoded pictures that wait for their turn may take this much memory.
const WAITING_BYTES: usize = 192 << 20;
/// And at most this many, or this long a part of the video.
const WAITING: usize = 32;
const WAITING_TIME: f64 = 0.75;
/// The system gets pictures only this long before they are shown. It would take any number
/// of them, and they are large.
const AHEAD: f64 = 0.25;
/// And sound this long before it is heard.
const AHEAD_SOUND: f64 = 2.0;
/// Pieces of sound that wait. The system takes them long before they are heard.
const WAITING_SOUND: usize = 256;
/// The clock of the video counts in these parts of a second.
const TICKS: i32 = 90_000;
/// A file with subtitles larger than this is something else.
const SUBTITLES: u64 = 8 << 20;
/// Lines of the subtitles inside a video that are kept: those around what is on screen.
const LINES: usize = 512;
/// A line that does not say how long it stays.
const LINE_TIME: f64 = 4.0;

pub enum Event {
    /// The file is open, playing begins.
    Opened(Facts),
    /// The first picture is on its way to the screen.
    Shown,
    /// With the number of jumps asked for by then. A later jump makes it old news.
    Ended(u64),
    Failed(String),
    /// The subtitles there are, and which of them is read. After the file is opened and after
    /// every `set_text`. The last one says whether the files next to the video were looked
    /// for already: until then only the tracks inside are known.
    Texts(Vec<String>, Option<usize>, bool),
    /// What the subtitles say now.
    Words(Option<String>),
    /// The tracks of sound there are, and which of them plays. After the file is opened and
    /// after every `set_track`.
    Sounds(Vec<String>, Option<usize>),
}

/// Which subtitles to read.
#[derive(Clone, Copy, PartialEq)]
pub enum Text {
    None,
    /// The one that suits the reader best.
    Best,
    Track(usize),
}

/// Where the lines of a track come from.
enum Source {
    /// A file next to the video, read whole.
    File(Vec<Cue>),
    /// A track inside the video, its lines come as the video is read.
    Inside(usize),
}

struct Control {
    /// Where to go, and whether exactly there.
    seek: Option<(f64, bool)>,
    /// How many times the application asked for a jump.
    seeks: u64,
    playing: bool,
    volume: f32,
    muted: bool,
    quit: bool,
    text: Option<Text>,
    /// The track of sound that is wanted.
    track: Option<usize>,
}

struct Shared {
    control: Mutex<Control>,
    wake: Condvar,
    /// Bits of the time in seconds that is on screen.
    position: AtomicU64,
    stop: Mutex<Option<Stop>>,
}

impl Shared {
    fn control(&self) -> std::sync::MutexGuard<'_, Control> {
        self.control.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_position(&self, t: f64) {
        self.position.store(t.to_bits(), Ordering::Relaxed);
    }
}

pub struct Player {
    pub layer: Retained<AVSampleBufferDisplayLayer>,
    shared: Arc<Shared>,
    flushed: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

/// What the thread shows the video with. The system lets these be used from any one thread at
/// a time.
struct Out {
    video: Retained<AVSampleBufferVideoRenderer>,
    clock: Retained<AVSampleBufferRenderSynchronizer>,
}
unsafe impl Send for Out {}

impl Player {
    /// Starts to play at once. `event` is called on the thread of the video.
    /// `text` are the subtitles to begin with.
    pub fn new(
        path: PathBuf,
        volume: f32,
        muted: bool,
        text: Text,
        event: impl Fn(Event) + Send + 'static,
    ) -> Player {
        let shared = Arc::new(Shared {
            control: Mutex::new(Control {
                seek: None,
                seeks: 0,
                playing: true,
                volume,
                muted,
                quit: false,
                text: Some(text),
                track: None,
            }),
            wake: Condvar::new(),
            position: AtomicU64::new(0),
            stop: Mutex::new(None),
        });
        let (layer, out) = unsafe {
            let layer = AVSampleBufferDisplayLayer::new();
            // The layer has the shape of the video, pixels that are not square are stretched.
            if let Some(g) = AVLayerVideoGravityResize {
                layer.setVideoGravity(g);
            }
            let video = layer.sampleBufferRenderer();
            let clock = AVSampleBufferRenderSynchronizer::new();
            clock.addRenderer(ProtocolObject::from_ref(&*video));
            (layer, Out { video, clock })
        };
        // Other headphones or loudspeakers: the system threw away the sound it had, and wants
        // it again from where the video is.
        let s = shared.clone();
        let again = RcBlock::new(move |_: NonNull<NSNotification>| {
            let mut c = s.control();
            if c.seek.is_none() {
                c.seek = Some((f64::from_bits(s.position.load(Ordering::Relaxed)), true));
            }
            drop(c);
            s.wake.notify_all();
        });
        let flushed = unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(AVSampleBufferAudioRendererWasFlushedAutomaticallyNotification),
                None,
                None,
                &again,
            )
        };
        let s = shared.clone();
        let run = move || run(&s, &path, out, &event);
        std::thread::Builder::new()
            .name("video".into())
            .spawn(run)
            .expect("a thread");
        Player {
            layer,
            shared,
            flushed,
        }
    }

    /// Seconds from the start of what is on screen.
    pub fn position(&self) -> f64 {
        f64::from_bits(self.shared.position.load(Ordering::Relaxed))
    }

    pub fn is_playing(&self) -> bool {
        self.shared.control().playing
    }

    pub fn set_playing(&self, on: bool) {
        self.shared.control().playing = on;
        self.shared.wake.notify_all();
    }

    /// `exact` shows the very picture of that time, which takes longer. Without it the nearest
    /// one before that can be shown at once, for dragging.
    pub fn seek(&self, t: f64, exact: bool) {
        {
            let mut c = self.shared.control();
            c.seek = Some((t.max(0.0), exact));
            c.seeks += 1;
        }
        self.shared.set_position(t.max(0.0));
        self.shared.wake.notify_all();
    }

    /// The number that `Event::Ended` must carry to still be true.
    pub fn seeks(&self) -> u64 {
        self.shared.control().seeks
    }

    /// `Event::Texts` tells which one it came to be.
    pub fn set_text(&self, text: Text) {
        self.shared.control().text = Some(text);
        self.shared.wake.notify_all();
    }

    /// `Event::Sounds` tells which track of sound it came to be.
    pub fn set_track(&self, track: usize) {
        self.shared.control().track = Some(track);
        self.shared.wake.notify_all();
    }

    pub fn set_sound(&self, volume: f32, muted: bool) {
        let mut c = self.shared.control();
        (c.volume, c.muted) = (volume, muted);
        drop(c);
        self.shared.wake.notify_all();
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.control().quit = true;
        // A read from a disk that does not answer ends too.
        if let Some(s) = &*self.shared.stop.lock().unwrap_or_else(|e| e.into_inner()) {
            s.stop();
        }
        self.shared.wake.notify_all();
        unsafe {
            let o: &AnyObject = self.flushed.as_ref();
            NSNotificationCenter::defaultCenter().removeObserver(o);
        }
    }
}

fn time(t: f64) -> CMTime {
    unsafe { CMTime::with_seconds(t.max(0.0), TICKS) }
}

/// Buffers that the system can show without copying them.
pub fn pool(w: usize, h: usize, format: u32) -> Option<CFRetained<CVPixelBufferPool>> {
    unsafe {
        let attrs = CFMutableDictionary::<CFString, CFType>::empty();
        attrs.set(
            kCVPixelBufferPixelFormatTypeKey,
            &CFNumber::new_i32(format as i32),
        );
        attrs.set(kCVPixelBufferWidthKey, &CFNumber::new_i32(w as i32));
        attrs.set(kCVPixelBufferHeightKey, &CFNumber::new_i32(h as i32));
        attrs.set(
            kCVPixelBufferIOSurfacePropertiesKey,
            &CFDictionary::<CFString, CFType>::empty(),
        );
        let mut out: *mut CVPixelBufferPool = ptr::null_mut();
        let r = CVPixelBufferPool::create(None, None, Some(attrs.as_opaque()), NonNull::from(&mut out));
        NonNull::new(out)
            .filter(|_| r == 0)
            .map(|p| CFRetained::from_raw(p))
    }
}

/// What the numbers of the standard H.273 are called by the system. Unknown ones are guessed
/// from the size, as players do.
fn tag(b: &CVPixelBuffer, color: (i32, i32, i32), height: i32) {
    let hd = height >= 720;
    let (matrix, primaries, transfer) = unsafe {
        let matrix = match color.0 {
            1 => kCVImageBufferYCbCrMatrix_ITU_R_709_2,
            5 | 6 => kCVImageBufferYCbCrMatrix_ITU_R_601_4,
            9 | 10 => kCVImageBufferYCbCrMatrix_ITU_R_2020,
            _ if hd => kCVImageBufferYCbCrMatrix_ITU_R_709_2,
            _ => kCVImageBufferYCbCrMatrix_ITU_R_601_4,
        };
        let primaries = match color.1 {
            1 => kCVImageBufferColorPrimaries_ITU_R_709_2,
            5 => kCVImageBufferColorPrimaries_EBU_3213,
            6 | 7 => kCVImageBufferColorPrimaries_SMPTE_C,
            9 => kCVImageBufferColorPrimaries_ITU_R_2020,
            12 => kCVImageBufferColorPrimaries_P3_D65,
            _ if hd => kCVImageBufferColorPrimaries_ITU_R_709_2,
            _ => kCVImageBufferColorPrimaries_SMPTE_C,
        };
        let transfer = match color.2 {
            16 => kCVImageBufferTransferFunction_SMPTE_ST_2084_PQ,
            18 => kCVImageBufferTransferFunction_ITU_R_2100_HLG,
            13 => kCVImageBufferTransferFunction_sRGB,
            _ => kCVImageBufferTransferFunction_ITU_R_709_2,
        };
        (matrix, primaries, transfer)
    };
    let mode = CVAttachmentMode::ShouldPropagate;
    unsafe {
        b.set_attachment(kCVImageBufferYCbCrMatrixKey, matrix, mode);
        b.set_attachment(kCVImageBufferColorPrimariesKey, primaries, mode);
        b.set_attachment(kCVImageBufferTransferFunctionKey, transfer, mode);
    }
}

fn sound_format() -> Option<CFRetained<CMFormatDescription>> {
    let mut d = AudioStreamBasicDescription {
        mSampleRate: RATE as f64,
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagsNativeFloatPacked,
        mBytesPerPacket: 8,
        mFramesPerPacket: 1,
        mBytesPerFrame: 8,
        mChannelsPerFrame: 2,
        mBitsPerChannel: 32,
        mReserved: 0,
    };
    unsafe {
        let mut out: *const CMFormatDescription = ptr::null();
        let r = CMAudioFormatDescriptionCreate(
            None,
            NonNull::from(&mut d),
            0,
            ptr::null(),
            0,
            ptr::null(),
            None,
            NonNull::from(&mut out),
        );
        NonNull::new(out as *mut CMFormatDescription)
            .filter(|_| r == 0)
            .map(|p| CFRetained::from_raw(p))
    }
}

fn sound(samples: &[f32], at: f64, format: &CMFormatDescription) -> Option<CFRetained<CMSampleBuffer>> {
    let bytes = size_of_val(samples);
    if bytes == 0 {
        return None;
    }
    unsafe {
        // The block gets memory of its own and frees it by itself.
        let mut block: *mut CMBlockBuffer = ptr::null_mut();
        let r = CMBlockBuffer::create_with_memory_block(
            None,
            ptr::null_mut(),
            bytes,
            None,
            ptr::null(),
            0,
            bytes,
            kCMBlockBufferAssureMemoryNowFlag,
            NonNull::from(&mut block),
        );
        let block = NonNull::new(block)
            .filter(|_| r == 0)
            .map(|p| CFRetained::from_raw(p))?;
        let from = NonNull::new(samples.as_ptr() as *mut c_void)?;
        if CMBlockBuffer::replace_data_bytes(from, &block, 0, bytes) != 0 {
            return None;
        }
        let mut out: *mut CMSampleBuffer = ptr::null_mut();
        let r = CMAudioSampleBufferCreateReadyWithPacketDescriptions(
            None,
            &block,
            format,
            (samples.len() / 2) as isize,
            CMTime::new((at * RATE as f64).round() as i64, RATE),
            ptr::null(),
            NonNull::from(&mut out),
        );
        NonNull::new(out)
            .filter(|_| r == 0)
            .map(|p| CFRetained::from_raw(p))
    }
}

/// Decoded pictures and sound on their way to the system.
struct Feed {
    media: Media,
    /// For pictures of this size.
    pool: Option<(CFRetained<CVPixelBufferPool>, (i32, i32))>,
    described: Option<CFRetained<CMFormatDescription>>,
    sounds: Option<CFRetained<CMFormatDescription>>,
    /// With the time each of them ends.
    pictures: VecDeque<(CFRetained<CMSampleBuffer>, f64)>,
    /// With the time each of them starts.
    pieces: VecDeque<(CFRetained<CMSampleBuffer>, f64)>,
    /// The file has no more.
    done: bool,
    /// When the last thing given to the system ends.
    end: f64,
    /// The time of the first picture since the last jump, once the system has it.
    first: Option<f64>,
    /// And of the first sound.
    first_sound: Option<f64>,
    /// Pictures and sound, each with its own count of time.
    joins: Joins,
    /// Lines of the subtitles inside the video that were read so far.
    cues: Vec<Cue>,
}

/// Recordings joined into one file start their time again in the middle of it, or leave a
/// part of it out. The player needs time that goes on.
#[derive(Clone, Copy, Default)]
struct Joins {
    /// Added to the times of the file, for pictures and for sound.
    shift: [f64; 2],
    /// Where the last piece ended, in the time of the file.
    end: [Option<f64>; 2],
    /// How many joins each of them has met.
    met: [u32; 2],
}

impl Joins {
    /// The time of a piece of pictures (0) or sound (1). Both must move by the same amount, or
    /// they would part for good. A picture that stands for long while the sound goes on is no
    /// join, and neither is a hole in the sound under moving pictures.
    fn time(&mut self, i: usize, at: f64, length: f64) -> f64 {
        let j = 1 - i;
        if let Some(end) = self.end[i] {
            let (back, gap) = (at < end - 1.0, at > end + 10.0);
            if back || gap {
                if self.met[j] > self.met[i] {
                    // The other one has met the join already.
                    (self.shift[i], self.met[i]) = (self.shift[j], self.met[j]);
                } else if gap && self.end[j].is_some_and(|e| e >= at - 10.0) {
                    // The other one went through that time, only this one has a hole.
                } else {
                    self.shift[i] += end - at;
                    self.met[i] += 1;
                }
            }
        }
        self.end[i] = Some(at + length);
        at + self.shift[i]
    }
}

impl Feed {
    fn picture(
        &mut self,
        at: f64,
        length: f64,
        width: i32,
        height: i32,
    ) -> Option<CFRetained<CMSampleBuffer>> {
        let facts = &self.media.facts;
        if self.pool.as_ref().is_none_or(|p| p.1 != (width, height)) {
            let format = if facts.full_range {
                kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
            } else {
                kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
            };
            self.pool = Some((pool(width as usize, height as usize, format)?, (width, height)));
            self.described = None;
        }
        let (color, length) = (facts.color, if length > 0.0 { length } else { 0.0 });
        unsafe {
            let mut b: *mut CVPixelBuffer = ptr::null_mut();
            let r =
                CVPixelBufferPool::create_pixel_buffer(None, &self.pool.as_ref()?.0, NonNull::from(&mut b));
            let b = NonNull::new(b)
                .filter(|_| r == 0)
                .map(|p| CFRetained::from_raw(p))?;
            if CVPixelBufferLockBaseAddress(&b, CVPixelBufferLockFlags(0)) != 0 {
                return None;
            }
            let plane = |i: usize| {
                (
                    CVPixelBufferGetBaseAddressOfPlane(&b, i) as *mut u8,
                    CVPixelBufferGetBytesPerRowOfPlane(&b, i),
                    CVPixelBufferGetHeightOfPlane(&b, i),
                )
            };
            let (y, c) = (plane(0), plane(1));
            let fits = !y.0.is_null()
                && !c.0.is_null()
                && y.2 >= height as usize
                && c.2 >= (height as usize).div_ceil(2)
                && y.1 <= i32::MAX as usize
                && c.1 <= i32::MAX as usize;
            let ok = fits
                && self.media.picture_into(
                    [y.0, c.0],
                    [y.1 as i32, c.1 as i32],
                    [height as usize, (height as usize).div_ceil(2)],
                );
            CVPixelBufferUnlockBaseAddress(&b, CVPixelBufferLockFlags(0));
            if !ok {
                return None;
            }
            tag(&b, color, height);
            if self.described.is_none() {
                let mut d: *const CMFormatDescription = ptr::null();
                let r = CMVideoFormatDescriptionCreateForImageBuffer(None, &b, NonNull::from(&mut d));
                self.described = NonNull::new(d as *mut CMFormatDescription)
                    .filter(|_| r == 0)
                    .map(|p| CFRetained::from_raw(p));
            }
            let mut timing = CMSampleTimingInfo {
                duration: if length > 0.0 {
                    time(length)
                } else {
                    kCMTimeInvalid
                },
                presentationTimeStamp: time(at),
                decodeTimeStamp: kCMTimeInvalid,
            };
            let mut s: *mut CMSampleBuffer = ptr::null_mut();
            let r = CMSampleBuffer::create_ready_with_image_buffer(
                None,
                &b,
                self.described.as_deref()?,
                NonNull::from(&mut timing),
                NonNull::from(&mut s),
            );
            NonNull::new(s)
                .filter(|_| r == 0)
                .map(|p| CFRetained::from_raw(p))
        }
    }

    /// How many decoded pictures may wait.
    fn room(&self) -> usize {
        let (w, h) = self.pool.as_ref().map_or(self.media.facts.coded, |p| p.1);
        let bytes = (w.max(1) as usize * h.max(1) as usize * 3 / 2).max(1);
        (WAITING_BYTES / bytes).clamp(3, WAITING)
    }

    /// Gives the system what it is ready to take and decodes more. `now` is the time on
    /// screen. False when there was nothing to do.
    fn pump(
        &mut self,
        out: &Out,
        audio: Option<&AVSampleBufferAudioRenderer>,
        now: f64,
    ) -> Result<bool, String> {
        let mut worked = false;
        // Not for ever in one go, the commands of the user wait.
        let until = Instant::now() + Duration::from_millis(30);
        loop {
            unsafe {
                while out.video.isReadyForMoreMediaData()
                    && let Some((s, end)) = self.pictures.pop_front_if(|p| {
                        self.first.is_none() || p.0.presentation_time_stamp().seconds() < now + AHEAD
                    })
                {
                    out.video.enqueueSampleBuffer(&s);
                    self.first.get_or_insert(s.presentation_time_stamp().seconds());
                    self.end = self.end.max(end);
                    worked = true;
                }
                if let Some(a) = audio {
                    while a.isReadyForMoreMediaData()
                        && let Some((s, _)) = self.pieces.pop_front_if(|p| p.1 < now + AHEAD_SOUND)
                    {
                        a.enqueueSampleBuffer(&s);
                        worked = true;
                    }
                }
            }
            let ahead = match (self.pictures.front(), self.pictures.back()) {
                (Some(a), Some(b)) => b.1 - a.1,
                _ => 0.0,
            };
            let full = self.pictures.len() >= self.room()
                || (ahead > WAITING_TIME && self.pictures.len() >= 3)
                || self.pieces.len() >= WAITING_SOUND;
            if self.done || full || Instant::now() > until {
                return Ok(worked);
            }
            worked = true;
            match self.media.next()? {
                None => self.done = true,
                Some(Item::Picture {
                    at,
                    length,
                    width,
                    height,
                }) => {
                    // One that cannot be shown is left out, the next one may be fine.
                    let length = if length > 0.0 { length } else { 0.04 };
                    let at = self.joins.time(0, at, length);
                    if let Some(s) = self.picture(at, length, width, height) {
                        self.pictures.push_back((s, at + length));
                    }
                }
                Some(Item::Sound { at, samples }) => {
                    let at = self.joins.time(1, at, samples.len() as f64 / 2.0 / RATE as f64);
                    let piece = self.sounds.as_deref().and_then(|f| sound(&samples, at, f));
                    if let Some(s) = piece.filter(|_| audio.is_some()) {
                        self.end = self.end.max(at + samples.len() as f64 / 2.0 / RATE as f64);
                        self.first_sound.get_or_insert(at);
                        self.pieces.push_back((s, at));
                    }
                }
                Some(Item::Words { at, length, text }) => {
                    let text = subtitles::dialogue(&text);
                    // In the time of the pictures it belongs to.
                    let start = at + self.joins.shift[0];
                    if !text.is_empty() {
                        if self.cues.len() >= LINES {
                            self.cues.remove(0);
                        }
                        let length = if length > 0.0 { length } else { LINE_TIME };
                        self.cues.push(Cue {
                            start,
                            end: start + length,
                            text,
                        });
                    }
                }
            }
        }
    }
}

fn run(shared: &Arc<Shared>, path: &std::path::Path, out: Out, event: &dyn Fn(Event)) {
    let media = match Media::open_played(path) {
        Ok(m) => m,
        Err(e) => return event(Event::Failed(e)),
    };
    *shared.stop.lock().unwrap_or_else(|e| e.into_inner()) = Some(media.stop());
    // The file is closed here, not by whoever lets go of the player on the main thread.
    let forget = || drop(shared.stop.lock().unwrap_or_else(|e| e.into_inner()).take());
    if shared.control().quit {
        return forget();
    }
    let facts = media.facts.clone();
    event(Event::Opened(facts.clone()));
    if !facts.pictures {
        // Nothing would ever come for the pictures, and the clock would wait for them.
        unsafe {
            out.clock.removeRenderer_atTime_completionHandler(
                ProtocolObject::from_ref(&*out.video),
                kCMTimeInvalid,
                None,
            )
        };
    }
    // Without a sound the clock of the computer leads. A renderer of sound that gets nothing
    // would hold the video back.
    let audio = facts.sound.then(|| unsafe {
        let a = AVSampleBufferAudioRenderer::new();
        out.clock.addRenderer(ProtocolObject::from_ref(&*a));
        a
    });
    let mut feed = Feed {
        media,
        pool: None,
        described: None,
        sounds: sound_format(),
        pictures: VecDeque::new(),
        pieces: VecDeque::new(),
        done: false,
        end: 0.0,
        first: None,
        first_sound: None,
        joins: Joins::default(),
        cues: vec![],
    };
    let (mut tracks, mut sources) = if facts.pictures {
        inside(&feed.media)
    } else {
        Default::default()
    };
    // The files next to the video are looked for aside: a large folder on a slow disk must
    // not hold the video back.
    let mut beside = facts.pictures.then(|| {
        let (tx, rx) = std::sync::mpsc::channel();
        let (shared, path, speed) = (shared.clone(), path.to_owned(), facts.frames_per_second);
        let look = move || drop(tx.send(files(&path, speed, &|| shared.control().quit)));
        drop(std::thread::Builder::new().name("subtitles".into()).spawn(look));
        rx
    });
    let mut chosen: Option<usize> = None;
    // The best ones were asked for, so better ones that turn up later are taken.
    let mut best = false;
    // Something of the file was read already.
    let mut pumped = false;
    let mut said: Option<String> = None;
    // The clock is set when the first picture after a jump is known.
    let mut start = Some(0.0);
    let (mut running, mut shown, mut ended) = (false, false, false);
    let mut sound_set = None;
    // When the time moved the last time, to notice that it does not.
    let mut moved = (Instant::now(), -1.0);
    // The system takes a new time of the clock a moment later. Until then it tells the old one,
    // which must not be believed: where the clock was set to, and when.
    let mut set: Option<(f64, Instant)> = None;
    let read = |set: &mut Option<(f64, Instant)>| {
        let now = unsafe { out.clock.currentTime().seconds() };
        match *set {
            Some((t, when)) => {
                let since = when.elapsed().as_secs_f64();
                if now >= t - 0.05 && now <= t + since + 0.05 {
                    *set = None;
                    now
                } else {
                    t
                }
            }
            None => now,
        }
    };
    let voices = voices(&feed.media);
    if !voices.is_empty() {
        event(Event::Sounds(voices.clone(), feed.media.sound()));
    }
    // The jumps of the application that were taken up.
    let mut asked = 0;
    let failed = loop {
        let (mut seek, playing, level, mut text, track) = {
            let mut c = shared.control();
            if c.quit {
                break None;
            }
            if c.seek.is_some() {
                asked = c.seeks;
            }
            (
                c.seek.take(),
                c.playing,
                (c.volume, c.muted),
                c.text.take(),
                c.track.take(),
            )
        };
        // The track of sound changed, and what was read of the old one must not be heard.
        let mut other = false;
        if let Some(i) = track.filter(|_| audio.is_some()) {
            // What was read ahead is of the old track, and the new one starts ahead of the
            // pictures.
            if feed.media.sound() != Some(i) && feed.media.choose_sound(i) {
                other = true;
                if seek.is_none() {
                    seek = Some((f64::from_bits(shared.position.load(Ordering::Relaxed)), true));
                }
            }
            event(Event::Sounds(voices.clone(), feed.media.sound()));
        }
        let found = beside.as_ref().map(|rx| rx.try_recv());
        if let Some(found) = found.filter(|f| !matches!(f, Err(std::sync::mpsc::TryRecvError::Empty))) {
            beside = None;
            let (t, s) = found.unwrap_or_default();
            tracks.extend(t);
            sources.extend(s);
            // Chosen anew among all of them, or only told.
            text = text.or(Some(if best {
                Text::Best
            } else {
                chosen.map_or(Text::None, Text::Track)
            }));
        }
        if let Some(text) = text {
            best = text == Text::Best;
            let was = chosen;
            chosen = match text {
                Text::None => None,
                Text::Best => subtitles::pick(&tracks, &crate::media::languages()),
                Text::Track(i) => Some(i).filter(|i| *i < sources.len()),
            };
            let inside = match chosen.map(|i| &sources[i]) {
                Some(Source::Inside(i)) => Some(*i),
                _ => None,
            };
            if chosen != was {
                feed.cues.clear();
                if !feed.media.choose_text(inside) {
                    chosen = None;
                } else if inside.is_some() && pumped && seek.is_none() {
                    // The lines of this place were read before anybody wanted them.
                    seek = Some((f64::from_bits(shared.position.load(Ordering::Relaxed)), true));
                }
            }
            let names = tracks.iter().map(|t| t.name.clone()).collect();
            event(Event::Texts(names, chosen, beside.is_none()));
        }
        if let Some(a) = audio.as_deref().filter(|_| sound_set != Some(level)) {
            unsafe {
                a.setVolume(level.0);
                a.setMuted(level.1);
            }
            sound_set = Some(level);
        }
        if let Some((t, exact)) = seek {
            unsafe { out.clock.setRate(0.0) };
            running = false;
            match feed.media.seek(t, exact) {
                // It cannot jump and goes on from where it was, with what it has decoded.
                Err(e) if e.is_empty() => {
                    if let Some(a) = audio.as_deref().filter(|_| other) {
                        unsafe { a.flush() };
                        feed.pieces.clear();
                    }
                    shared.set_position(read(&mut set).max(0.0));
                    // The application took the jump for done. At the end it must hear again
                    // that the video still stands there.
                    if ended {
                        event(Event::Ended(asked));
                    }
                }
                Err(e) => break Some(e),
                Ok(reached) => {
                    unsafe {
                        out.video.flush();
                        if let Some(a) = &audio {
                            a.flush();
                        }
                    }
                    ended = false;
                    feed.pictures.clear();
                    feed.pieces.clear();
                    feed.cues.clear();
                    (feed.done, feed.first, feed.first_sound, feed.end) = (false, None, None, 0.0);
                    feed.joins = Joins::default();
                    // With nothing there the video is over.
                    feed.done = reached.is_none();
                    start = Some(reached.unwrap_or(facts.duration));
                }
            }
        }
        let at = match start {
            Some(t) => feed
                .first_sound
                .or(feed.first)
                .map_or(t, |s| s.min(feed.first.unwrap_or(s))),
            None => read(&mut set),
        };
        pumped = true;
        let worked = match feed.pump(&out, audio.as_deref(), at) {
            Ok(w) => w,
            Err(e) => break Some(e),
        };
        let now = if let Some(t) = start {
            // The picture comes first, then the clock, so that the sound does not run ahead.
            // A video whose pictures begin long after its sound starts with the sound.
            if feed.first.is_some() || feed.done || !worked || (!facts.pictures && feed.first_sound.is_some())
            {
                // Sound that begins before the pictures is heard too.
                let t = match (feed.first, feed.first_sound) {
                    (Some(p), Some(s)) => p.min(s),
                    (p, s) => p.or(s).unwrap_or(t),
                };
                unsafe { out.clock.setRate_time(if playing { 1.0 } else { 0.0 }, time(t)) };
                running = playing;
                start = None;
                set = Some((t, Instant::now()));
                moved = (Instant::now(), t);
            }
            t
        } else {
            let wanted = playing && !ended;
            if wanted != running {
                unsafe { out.clock.setRate(if wanted { 1.0 } else { 0.0 }) };
                running = wanted;
                moved.0 = Instant::now();
            }
            read(&mut set)
        };
        // A sound has no first picture, it is there when it is heard.
        if !shown && start.is_none() && (feed.first.is_some() || !facts.pictures) {
            shown = true;
            event(Event::Shown);
        }
        let words = match chosen.map(|i| &sources[i]) {
            Some(Source::File(cues)) => subtitles::at(cues, now),
            Some(Source::Inside(_)) => subtitles::at(&feed.cues, now),
            None => None,
        };
        if words != said {
            said = words.clone();
            event(Event::Words(words));
        }
        if now.is_finite() {
            let last = if facts.duration > 0.0 {
                facts.duration
            } else {
                f64::MAX
            };
            // Not over the place somebody has just asked for.
            if shared.control().seek.is_none() {
                shared.set_position(now.clamp(0.0, last));
            }
        }
        if start.is_none() && running {
            if now != moved.1 {
                moved = (Instant::now(), now);
            } else if moved.0.elapsed() > Duration::from_millis(1500) {
                // The system waits for more sound than there is. Go on without waiting.
                unsafe {
                    out.clock.setDelaysRateChangeUntilHasSufficientMediaData(false);
                    out.clock.setRate_time(1.0, time(now));
                }
                set = Some((now, Instant::now()));
                moved.0 = Instant::now();
            }
        }
        let over = feed.done && feed.pictures.is_empty() && feed.pieces.is_empty();
        if over && !ended && start.is_none() && now >= feed.end - 0.02 {
            ended = true;
            if running {
                unsafe { out.clock.setRate(0.0) };
                running = false;
            }
            event(Event::Ended(asked));
        }
        let c = shared.control();
        if c.seek.is_none() && !c.quit {
            // Soon again while there is something to decode, the system takes pictures one by one.
            let wait = if worked {
                2
            } else if running {
                8
            } else {
                40
            };
            drop(shared.wake.wait_timeout(c, Duration::from_millis(wait)));
        }
    };
    unsafe {
        out.clock.setRate(0.0);
        out.video.flush();
        if let Some(a) = &audio {
            a.flush();
        }
    }
    forget();
    drop(feed);
    if let Some(e) = failed.filter(|_| !shared.control().quit) {
        event(Event::Failed(e));
    }
}

/// The names of the tracks of sound, for the user.
fn voices(media: &Media) -> Vec<String> {
    let all = media.sounds();
    all.into_iter()
        .enumerate()
        .map(|(i, (language, title, codec, channels))| {
            let name = match (language.is_empty() || language == "und", title.is_empty()) {
                (true, true) => format!("{}", i + 1),
                (true, false) => title,
                (false, true) => language,
                (false, false) => format!("{language} – {title}"),
            };
            let channels = match channels {
                1 => "mono".to_string(),
                2 => "stereo".to_string(),
                6 => "5.1".to_string(),
                8 => "7.1".to_string(),
                n => format!("{n} ch"),
            };
            format!("{name} ({}, {channels})", codec.to_uppercase())
        })
        .collect()
}

/// The subtitles kept inside a video.
fn inside(media: &Media) -> (Vec<Track>, Vec<Source>) {
    let (mut tracks, mut sources) = (vec![], vec![]);
    for (i, (language, title, marked)) in media.texts().into_iter().enumerate() {
        let name = match (language.is_empty() || language == "und", title.is_empty()) {
            (true, true) => format!("{}", i + 1),
            (true, false) => title,
            (false, true) => language.clone(),
            (false, false) => format!("{language} – {title}"),
        };
        tracks.push(Track {
            name,
            language: subtitles::language(&language),
            file: false,
            marked,
        });
        sources.push(Source::Inside(i));
    }
    (tracks, sources)
}

/// The files with subtitles next to a video, read whole. `speed` is pictures in a second.
fn files(path: &std::path::Path, speed: f64, quit: &dyn Fn() -> bool) -> (Vec<Track>, Vec<Source>) {
    let (mut tracks, mut sources) = (vec![], vec![]);
    // Reading the folder would make macOS ask.
    if crate::files::is_app_data(path) {
        return (tracks, sources);
    }
    let folder = path.parent().unwrap_or(std::path::Path::new("."));
    // A name is stored the way it was typed, "í" as one letter or as two.
    let same = |s: &str| crate::media::composed(s).to_lowercase();
    // Only names that begin like the video are worth keeping, the folder may be huge.
    let stem = path.file_stem().map(|s| same(&s.to_string_lossy()));
    let names: Vec<(String, String)> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .map(|n| (same(&n), n))
        .filter(|n| stem.as_ref().is_some_and(|s| n.0.starts_with(s.as_str())))
        .take(1000)
        .collect();
    let (Some(stem), false) = (stem, quit()) else {
        return (tracks, sources);
    };
    let central = crate::media::central_reader();
    let composed: Vec<String> = names.iter().map(|n| n.0.clone()).collect();
    let video = std::path::PathBuf::from(format!("{stem}.video"));
    for (lower, language) in subtitles::beside(&video, &composed).into_iter().take(16) {
        let Some((_, name)) = names.iter().find(|n| n.0 == lower).filter(|_| !quit()) else {
            break;
        };
        let file = folder.join(name);
        let small = std::fs::metadata(&file).is_ok_and(|m| m.is_file() && m.len() <= SUBTITLES);
        let Some(bytes) = small.then(|| std::fs::read(&file).ok()).flatten() else {
            continue;
        };
        let kind = lower.rsplit('.').next().unwrap_or("");
        let cues = subtitles::read(&bytes, kind, speed, central);
        if !cues.is_empty() {
            tracks.push(Track {
                name: name.clone(),
                language,
                file: true,
                marked: false,
            });
            sources.push(Source::File(cues));
        }
    }
    (tracks, sources)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn pictures_and_sound_stay_together() {
        // A picture stands for a minute while the sound goes on: nothing moves.
        let mut j = Joins::default();
        assert_eq!(j.time(0, 0.0, 0.04), 0.0);
        for i in 0..60 {
            assert_eq!(j.time(1, i as f64, 1.0), i as f64);
        }
        assert_eq!(j.time(0, 60.0, 0.04), 60.0);
        assert_eq!(j.shift, [0.0, 0.0]);
        // Both start again from zero: both go on from where they were, by the same amount.
        assert_eq!(j.time(1, 0.0, 1.0), 60.0);
        assert_eq!(j.time(0, 0.0, 0.04), 60.0);
        assert_eq!(j.shift[0], j.shift[1]);
        // An hour is left out of both.
        let mut j = Joins::default();
        j.time(0, 0.0, 1.0);
        j.time(1, 0.0, 1.0);
        assert_eq!(j.time(0, 3600.0, 1.0), 1.0);
        assert_eq!(j.time(1, 3600.0, 1.0), 1.0);
        // Pictures alone, and sound alone, through two joins.
        for i in [0, 1] {
            let mut j = Joins::default();
            j.time(i, 5.0, 1.0);
            assert_eq!(j.time(i, 100.0, 1.0), 6.0);
            assert_eq!(j.time(i, 0.0, 1.0), 7.0);
            assert_eq!(j.time(i, 1.0, 1.0), 8.0);
        }
        // Three recordings one after another, each from zero.
        let mut j = Joins::default();
        for part in 0..3 {
            for i in [0, 1] {
                assert_eq!(j.time(i, 0.0, 60.0), part as f64 * 60.0);
            }
        }
    }

    /// `SVIF_CLIPS=folder cargo test -p svif clips_run -- --ignored --nocapture`, without sound.
    #[test]
    #[ignore]
    fn clips_run() {
        let Some(dir) = std::env::var_os("SVIF_CLIPS") else {
            return;
        };
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        files.sort();
        let wait = |s: f64| std::thread::sleep(Duration::from_secs_f64(s));
        for f in files {
            let name = f.file_name().unwrap().to_string_lossy().into_owned();
            let (tx, rx) = mpsc::channel();
            let p = Player::new(f.clone(), 1.0, true, Text::None, move |e| drop(tx.send(e)));
            let facts = match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
                Event::Opened(f) => f,
                Event::Failed(e) => {
                    println!("{name}: {e}");
                    continue;
                }
                _ => panic!("{name}: another event first"),
            };
            let since = Instant::now();
            let shown = loop {
                match rx.recv_timeout(Duration::from_secs(9)) {
                    Ok(Event::Texts(..) | Event::Words(_) | Event::Sounds(..)) => {}
                    other => break matches!(other, Ok(Event::Shown)),
                }
            };
            assert!(shown, "{name}: not shown");
            // Pictures that begin later than the sound.
            let late = since.elapsed().as_secs_f64();
            wait(0.7);
            let a = p.position();
            assert!(
                a > 0.2 + late.min(3.0) * 0.5 && a < 1.2 + late,
                "{name}: at {a} after 0.7 s"
            );
            p.set_playing(false);
            wait(0.15);
            let b = p.position();
            wait(0.25);
            assert_eq!(p.position(), b, "{name}: moves while it is paused");
            // A jump while it stands, then it goes on from there.
            let to = facts.duration * 0.6;
            p.seek(to, true);
            wait(0.3);
            let c = p.position();
            assert!((c - to).abs() < 0.1, "{name}: jumped to {c}, not {to}");
            p.set_playing(true);
            wait(0.4);
            let d = p.position();
            // A damaged file ends where its damage is.
            let whole = !name.starts_with("corrupt") && !name.starts_with("truncated");
            assert!((d > c + 0.2 || !whole) && d < c + 0.7, "{name}: {d} after {c}");
            // To the end.
            let left = facts.duration - d;
            let ended = loop {
                match rx.recv_timeout(Duration::from_secs_f64(left + 3.0)) {
                    Ok(Event::Ended(_)) => break true,
                    Ok(Event::Failed(e)) => panic!("{name}: {e}"),
                    Ok(_) => {}
                    Err(_) => break false,
                }
            };
            let e = p.position();
            assert!(ended, "{name}: no end, at {e} of {}", facts.duration);
            assert!(
                !whole || (e - facts.duration).abs() < 0.35,
                "{name}: ended at {e} of {}",
                facts.duration
            );
            // And once more from the start.
            p.seek(0.0, true);
            wait(0.5);
            let g = p.position();
            // The one whose pictures begin late goes back to its first picture, and an MPEG
            // stream to the second picture that needs no other.
            let program = [".mpg", ".vob", ".ts"].iter().any(|e| name.ends_with(e));
            assert!(
                g > 0.15 && (g < 0.9 || name.starts_with("late") || program && g < 1.4),
                "{name}: {g} after the second start"
            );
            println!(
                "{name}: {a:.2} {b:.2} | {c:.2} {d:.2} | end {e:.2} of {:.2} | {g:.2}",
                facts.duration
            );
        }
    }

    /// `SVIF_CLIPS=folder cargo test -p svif clips_voices -- --ignored --nocapture`: videos and
    /// sounds with more than one track of sound, each track is played in turn.
    #[test]
    #[ignore]
    fn clips_voices() {
        let Some(dir) = std::env::var_os("SVIF_CLIPS") else {
            return;
        };
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        files.sort();
        let wait = |s: f64| std::thread::sleep(Duration::from_secs_f64(s));
        for f in files {
            let name = f.file_name().unwrap().to_string_lossy().into_owned();
            let (tx, rx) = mpsc::channel();
            let p = Player::new(f.clone(), 1.0, true, Text::None, move |e| drop(tx.send(e)));
            let mut voices = None;
            let since = Instant::now();
            while since.elapsed().as_secs_f64() < 3.0 {
                match rx.recv_timeout(Duration::from_secs(3)) {
                    Ok(Event::Sounds(names, chosen)) => voices = Some((names, chosen)),
                    Ok(Event::Failed(e)) => panic!("{name}: {e}"),
                    Ok(Event::Shown) => break,
                    _ => {}
                }
            }
            let (names, first) = voices.unwrap_or_else(|| panic!("{name}: no tracks of sound"));
            println!("{name}: {names:?}, plays {first:?}");
            assert!(names.len() > 1 && first.is_some(), "{name}: one track only");
            for i in (0..names.len()).rev() {
                wait(0.5);
                let before = p.position();
                p.set_track(i);
                let told = loop {
                    match rx.recv_timeout(Duration::from_secs(3)) {
                        Ok(Event::Sounds(_, chosen)) => break chosen,
                        Ok(Event::Failed(e)) => panic!("{name}: {e}"),
                        Ok(_) => {}
                        Err(_) => break None,
                    }
                };
                assert_eq!(told, Some(i), "{name}: track {i} was asked for");
                wait(0.6);
                let after = p.position();
                assert!(
                    after > before + 0.15 && after < before + 1.5,
                    "{name}: at {after} after {before} with track {i}"
                );
            }
        }
    }

    /// `SVIF_CLIPS=folder cargo test -p svif clips_texts -- --ignored --nocapture`: videos with
    /// subtitles inside or next to them, a line every two seconds.
    #[test]
    #[ignore]
    fn clips_texts() {
        let Some(dir) = std::env::var_os("SVIF_CLIPS") else {
            return;
        };
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| svif_core::list::is_video(p))
            .collect();
        files.sort();
        for f in files {
            let name = f.file_name().unwrap().to_string_lossy().into_owned();
            let (tx, rx) = mpsc::channel();
            let p = Player::new(f.clone(), 1.0, true, Text::Best, move |e| drop(tx.send(e)));
            // What is said until `until` seconds went by, each with the place it came at.
            let listen = |until: f64| {
                let (since, mut said, mut tracks) = (Instant::now(), vec![], None);
                while since.elapsed().as_secs_f64() < until {
                    match rx.recv_timeout(Duration::from_millis(50)) {
                        Ok(Event::Texts(names, chosen, true)) => tracks = Some((names, chosen)),
                        Ok(Event::Words(Some(w))) => said.push((p.position(), w)),
                        Ok(Event::Failed(e)) => panic!("{name}: {e}"),
                        Ok(Event::Ended(_)) => break,
                        _ => {}
                    }
                }
                (said, tracks)
            };
            let (said, tracks) = listen(12.0);
            let (names, chosen) = tracks.expect("the tracks are told");
            println!("{name}: {names:?}, reads {chosen:?}");
            for (at, w) in &said {
                println!("  {at:.2} {w:?}");
            }
            assert!(!names.is_empty() && chosen.is_some(), "{name}: no subtitles");
            assert!(said.len() >= 5, "{name}: {} lines", said.len());
            // Each line at its time: the first one from half a second on.
            assert!(
                (said[0].0 - 0.5).abs() < 0.3,
                "{name}: the first line at {}",
                said[0].0
            );
            assert!(
                (said[2].0 - 4.5).abs() < 0.3,
                "{name}: the third line at {}",
                said[2].0
            );
            // Every track from the middle of a line, and then none.
            for i in 0..names.len() {
                p.seek(2.8, true);
                p.set_playing(true);
                p.set_text(Text::Track(i));
                let (said, tracks) = listen(1.5);
                assert_eq!(tracks.map(|t| t.1), Some(Some(i)), "{name}: track {i}");
                println!("  track {i}: {said:?}");
                assert!(
                    said.first().is_some_and(|s| s.0 < 3.6),
                    "{name}: track {i} says nothing in the middle of its line"
                );
            }
            p.seek(2.8, true);
            p.set_text(Text::None);
            let (said, tracks) = listen(1.5);
            assert_eq!(tracks.map(|t| t.1), Some(None), "{name}: none");
            assert!(said.is_empty(), "{name}: {said:?} without subtitles");
        }
    }
}
