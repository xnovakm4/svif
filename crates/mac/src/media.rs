//! Video files, read and decoded by FFmpeg through the small C layer in `shim/`. Only this
//! file knows its functions. Everything here may be slow: never on the main thread.

use objc2_core_foundation::{CFData, CFRetained};
use objc2_core_graphics::*;
use std::ffi::{CStr, CString, c_char};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::NonNull;
use std::sync::{Arc, Once};
use svif_core::geom::Size;

#[repr(C)]
struct SvifOpenOptions {
    struct_size: u32,
    flags: u32,
    audio_rate: i32,
    threads: i32,
    max_side: i32,
    reserved: i32,
    format_allowlist: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SvifInfo {
    duration: f64,
    start_time: f64,
    frame_rate: f64,
    width: i32,
    height: i32,
    coded_width: i32,
    coded_height: i32,
    rotation: i32,
    sar_num: i32,
    sar_den: i32,
    has_audio: i32,
    audio_rate: i32,
    src_sample_rate: i32,
    src_channels: i32,
    bit_depth: i32,
    color_matrix: i32,
    color_primaries: i32,
    color_transfer: i32,
    full_range: i32,
    seekable: i32,
    audio_dropped: i32,
    bit_rate: i32,
    format_name: [c_char; 32],
    video_codec: [c_char; 32],
    audio_codec: [c_char; 32],
    pix_fmt: [c_char; 32],
}

#[repr(C)]
struct SvifItem {
    kind: i32,
    flags: u32,
    pts: f64,
    duration: f64,
    width: i32,
    height: i32,
    nb_frames: i32,
    reserved: i32,
    samples: *const f32,
    text: *const c_char,
}

#[repr(C)]
struct SvifThumb {
    bgra: *mut u8,
    width: i32,
    height: i32,
    stride: i32,
    reserved: i32,
    pts: f64,
}

enum SvifMedia {}

const OK: i32 = 0;
const END: i32 = 1;
const ERR_SEEK: i32 = -9;
const NO_AUDIO: u32 = 1;
const HARDWARE: u32 = 2;
const SOUND_ONLY: u32 = 8;
const EXACT: u32 = 1;
const KIND_VIDEO: i32 = 1;
const KIND_TEXT: i32 = 3;
const BGRA: i32 = 0;
const NV12: i32 = 1;

unsafe extern "C" {
    fn svif_open(
        path: *const c_char,
        opts: *const SvifOpenOptions,
        out: *mut *mut SvifMedia,
        err: *mut c_char,
        errlen: usize,
    ) -> i32;
    fn svif_close(m: *mut SvifMedia);
    fn svif_info(m: *const SvifMedia, info: *mut SvifInfo) -> i32;
    fn svif_next(m: *mut SvifMedia, item: *mut SvifItem) -> i32;
    fn svif_video_convert(
        m: *mut SvifMedia,
        pix: i32,
        w: i32,
        h: i32,
        planes: *const *mut u8,
        strides: *const i32,
        caps: *const usize,
    ) -> i32;
    fn svif_seek(m: *mut SvifMedia, t: f64, flags: u32, reached: *mut f64) -> i32;
    fn svif_abort(m: *mut SvifMedia);
    fn svif_texts(m: *const SvifMedia) -> i32;
    fn svif_text_info(
        m: *const SvifMedia,
        i: i32,
        lang: *mut c_char,
        langlen: usize,
        title: *mut c_char,
        titlelen: usize,
        flags: *mut u32,
    ) -> i32;
    fn svif_text_choose(m: *mut SvifMedia, i: i32) -> i32;
    fn svif_sounds(m: *const SvifMedia) -> i32;
    #[allow(clippy::too_many_arguments)]
    fn svif_sound_info(
        m: *const SvifMedia,
        i: i32,
        lang: *mut c_char,
        langlen: usize,
        title: *mut c_char,
        titlelen: usize,
        codec: *mut c_char,
        codeclen: usize,
        channels: *mut i32,
    ) -> i32;
    fn svif_sound_current(m: *const SvifMedia) -> i32;
    fn svif_sound_choose(m: *mut SvifMedia, i: i32) -> i32;
    fn svif_cover(m: *const SvifMedia, data: *mut *const u8, len: *mut usize) -> i32;
    fn svif_tag(m: *const SvifMedia, key: *const c_char, out: *mut c_char, len: usize) -> i32;
    fn svif_last_error(m: *const SvifMedia) -> *const c_char;
    fn svif_thumbnail(
        path: *const c_char,
        t: f64,
        max_side: i32,
        flags: u32,
        out: *mut SvifThumb,
        err: *mut c_char,
        errlen: usize,
    ) -> i32;
    fn svif_thumbnail_free(t: *mut SvifThumb);
    fn svif_set_ffmpeg_log_level(level: i32);
    fn svif_ffmpeg_version() -> *const c_char;
    fn svif_ffmpeg_license() -> *const c_char;
}

/// A cover larger than this is not a cover.
const MAX_COVER: usize = 64 << 20;

/// The largest side of a picture taken from a video.
pub const MAX_PICTURE: i32 = 4096;

/// FFmpeg writes what it thinks of a file to the standard error output. Nobody reads that.
fn quiet() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe { svif_set_ffmpeg_log_level(-8) });
}

fn name(s: &[c_char]) -> String {
    let bytes: Vec<u8> = s.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn c_path(path: &Path) -> Option<CString> {
    CString::new(path.as_os_str().as_bytes()).ok()
}

/// "9.1" and the license that the libraries report about themselves.
pub fn ffmpeg() -> (String, String) {
    let text = |p: *const c_char| {
        if p.is_null() {
            return String::new();
        }
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    };
    unsafe { (text(svif_ffmpeg_version()), text(svif_ffmpeg_license())) }
}

/// What is known about a video without decoding it.
#[derive(Clone, Debug, PartialEq)]
pub struct Facts {
    /// Seconds, zero when the file does not say.
    pub duration: f64,
    pub frames_per_second: f64,
    /// As it is shown: turned, and with pixels that are not square made so.
    pub size: Size,
    /// The pictures as they are decoded.
    pub coded: (i32, i32),
    /// Quarter turns clockwise that show the decoded picture upright.
    pub quarters: u8,
    pub sound: bool,
    /// It has pictures. A file with sound only has none, and its size is one pixel.
    pub pictures: bool,
    /// Of the sound in the file: samples in a second and channels. Zero without sound.
    pub sample_rate: i32,
    pub channels: i32,
    /// Bits in a second of the whole file, zero when not known.
    pub bit_rate: i32,
    /// There is a sound that cannot be played.
    pub sound_lost: bool,
    pub can_seek: bool,
    pub container: String,
    pub video: String,
    pub audio: String,
    /// Numbers of ITU-T H.273: matrix, primaries, transfer.
    pub color: (i32, i32, i32),
    pub full_range: bool,
    pub bits: i32,
}

struct Handle(NonNull<SvifMedia>);
// One thread at a time uses it, only `svif_abort` may come from elsewhere.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { svif_close(self.0.as_ptr()) }
    }
}

pub struct Media {
    handle: Arc<Handle>,
    pub facts: Facts,
}

/// Makes a slow or stuck call of the video end soon. From any thread.
#[derive(Clone)]
pub struct Stop(Arc<Handle>);

impl Stop {
    pub fn stop(&self) {
        unsafe { svif_abort(self.0.0.as_ptr()) }
    }
}

/// A small picture of a video: rows of blue, green, red and one unused byte.
pub struct Small {
    pub bytes: Vec<u8>,
    pub width: usize,
    pub height: usize,
    /// Bytes in a row.
    pub stride: usize,
}

impl Small {
    pub fn image(&self) -> Option<CFRetained<CGImage>> {
        image(&self.bytes, self.width, self.height, self.stride)
    }
}

pub enum Item {
    Picture {
        at: f64,
        /// Zero when not known.
        length: f64,
        width: i32,
        height: i32,
    },
    /// Left and right samples in turns, at `media::RATE`.
    Sound { at: f64, samples: Vec<f32> },
    /// A line of the subtitles chosen with `choose_text`, as `subtitles::dialogue` reads it.
    /// It comes when it is read from the file, before its time. Zero length is not known.
    Words { at: f64, length: f64, text: String },
}

/// Samples of sound in a second, whatever the file has.
pub const RATE: i32 = 48000;

impl Media {
    pub fn open(path: &Path, sound: bool) -> Result<Media, String> {
        Media::open_with(path, if sound { 0 } else { NO_AUDIO }, 0)
    }

    /// A file with sound only. A picture inside is its cover, not a video.
    pub fn open_sound(path: &Path) -> Result<Media, String> {
        Media::open_with(path, SOUND_ONLY, 0)
    }

    /// What is played: a video with its sound, or a sound.
    pub fn open_played(path: &Path) -> Result<Media, String> {
        if svif_core::list::is_sound(path) {
            Media::open_sound(path)
        } else {
            Media::open(path, true)
        }
    }

    /// Subtitles kept inside the file as text: the language and the title of each as the file
    /// says, and whether the file wants it shown.
    pub fn texts(&self) -> Vec<(String, String, bool)> {
        let n = unsafe { svif_texts(self.handle.0.as_ptr()) };
        (0..n)
            .filter_map(|i| {
                let (mut lang, mut title, mut flags) = ([0 as c_char; 32], [0 as c_char; 128], 0u32);
                let r = unsafe {
                    svif_text_info(
                        self.handle.0.as_ptr(),
                        i,
                        lang.as_mut_ptr(),
                        lang.len(),
                        title.as_mut_ptr(),
                        title.len(),
                        &mut flags,
                    )
                };
                (r == OK).then(|| (name(&lang), name(&title), flags & 3 != 0))
            })
            .collect()
    }

    /// From now on `next` gives the lines of this one of `texts` too. None gives no lines.
    pub fn choose_text(&mut self, i: Option<usize>) -> bool {
        let i = i.map_or(-1, |i| i as i32);
        unsafe { svif_text_choose(self.handle.0.as_ptr(), i) == OK }
    }

    /// Tracks of sound that can be played: the language and the title of each as the file
    /// says, its codec and the number of channels.
    pub fn sounds(&self) -> Vec<(String, String, String, i32)> {
        let n = unsafe { svif_sounds(self.handle.0.as_ptr()) };
        (0..n)
            .filter_map(|i| {
                let (mut lang, mut title, mut codec) =
                    ([0 as c_char; 32], [0 as c_char; 128], [0 as c_char; 32]);
                let mut channels = 0;
                let r = unsafe {
                    svif_sound_info(
                        self.handle.0.as_ptr(),
                        i,
                        lang.as_mut_ptr(),
                        lang.len(),
                        title.as_mut_ptr(),
                        title.len(),
                        codec.as_mut_ptr(),
                        codec.len(),
                        &mut channels,
                    )
                };
                (r == OK).then(|| (name(&lang), name(&title), name(&codec), channels))
            })
            .collect()
    }

    /// Which of `sounds` plays.
    pub fn sound(&self) -> Option<usize> {
        usize::try_from(unsafe { svif_sound_current(self.handle.0.as_ptr()) }).ok()
    }

    /// From now on `next` gives the sound of this one of `sounds`, from where the file is
    /// being read: jump to where the pictures are. The old one stays when it cannot.
    pub fn choose_sound(&mut self, i: usize) -> bool {
        i32::try_from(i).is_ok_and(|i| unsafe { svif_sound_choose(self.handle.0.as_ptr(), i) == OK })
    }

    /// What the file says about itself under this name, like "title" or "artist".
    pub fn tag(&self, key: &str) -> Option<String> {
        let key = CString::new(key).ok()?;
        let mut out = [0 as c_char; 512];
        let r = unsafe { svif_tag(self.handle.0.as_ptr(), key.as_ptr(), out.as_mut_ptr(), out.len()) };
        let text = name(&out);
        let text = text.trim();
        (r == OK && !text.is_empty()).then(|| text.to_string())
    }

    /// The picture stored in the file, as the bytes of a JPEG or PNG file.
    pub fn cover(&self) -> Option<Vec<u8>> {
        let (mut data, mut len) = (std::ptr::null(), 0usize);
        let r = unsafe { svif_cover(self.handle.0.as_ptr(), &mut data, &mut len) };
        if r != OK || data.is_null() || len == 0 || len > MAX_COVER {
            return None;
        }
        // Ours as long as the file is open.
        Some(unsafe { std::slice::from_raw_parts(data, len) }.to_vec())
    }

    /// For small pictures in a hurry: without sound, decoded by the chip where it can, and
    /// otherwise by a few threads only, which keep fewer large pictures waiting.
    pub fn open_light(path: &Path) -> Result<Media, String> {
        Media::open_with(path, NO_AUDIO | HARDWARE, 4)
    }

    fn open_with(path: &Path, flags: u32, threads: i32) -> Result<Media, String> {
        quiet();
        let c = c_path(path).ok_or("a name with a zero byte")?;
        let options = SvifOpenOptions {
            struct_size: size_of::<SvifOpenOptions>() as u32,
            flags,
            audio_rate: RATE,
            threads,
            max_side: 0,
            reserved: 0,
            format_allowlist: std::ptr::null(),
        };
        let mut err = [0 as c_char; 256];
        let mut out = std::ptr::null_mut();
        let r = unsafe { svif_open(c.as_ptr(), &options, &mut out, err.as_mut_ptr(), err.len()) };
        let Some(handle) = NonNull::new(out).filter(|_| r == OK) else {
            return Err(name(&err));
        };
        let handle = Arc::new(Handle(handle));
        let mut i = std::mem::MaybeUninit::<SvifInfo>::zeroed();
        let i = unsafe {
            svif_info(handle.0.as_ptr(), i.as_mut_ptr());
            i.assume_init()
        };
        let facts = Facts {
            duration: i.duration.max(0.0),
            frames_per_second: i.frame_rate,
            size: Size::new(i.width.max(1) as f64, i.height.max(1) as f64),
            coded: (i.coded_width, i.coded_height),
            quarters: ((i.rotation / 90).rem_euclid(4)) as u8,
            sound: i.has_audio != 0,
            pictures: flags & SOUND_ONLY == 0,
            sample_rate: i.src_sample_rate,
            channels: i.src_channels,
            bit_rate: i.bit_rate,
            sound_lost: i.audio_dropped != 0,
            can_seek: i.seekable != 0,
            container: name(&i.format_name),
            video: name(&i.video_codec),
            audio: name(&i.audio_codec),
            color: (i.color_matrix, i.color_primaries, i.color_transfer),
            full_range: i.full_range != 0,
            bits: i.bit_depth,
        };
        Ok(Media { handle, facts })
    }

    pub fn stop(&self) -> Stop {
        Stop(self.handle.clone())
    }

    fn error(&self) -> String {
        let p = unsafe { svif_last_error(self.handle.0.as_ptr()) };
        if p.is_null() {
            return String::new();
        }
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }

    /// The next picture or piece of sound in the order they are shown. None at the end.
    pub fn next(&mut self) -> Result<Option<Item>, String> {
        let mut item = std::mem::MaybeUninit::<SvifItem>::zeroed();
        let r = unsafe { svif_next(self.handle.0.as_ptr(), item.as_mut_ptr()) };
        if r == END {
            return Ok(None);
        }
        if r != OK {
            return Err(self.error());
        }
        let i = unsafe { item.assume_init() };
        if i.kind == KIND_VIDEO {
            return Ok(Some(Item::Picture {
                at: i.pts,
                length: i.duration,
                width: i.width,
                height: i.height,
            }));
        }
        if i.kind == KIND_TEXT {
            let text = if i.text.is_null() {
                String::new()
            } else {
                // Ours until the next call. Old tracks are not in UTF-8, like old files.
                let bytes = unsafe { CStr::from_ptr(i.text) }.to_bytes();
                // A very long line is cut, maybe in the middle of a letter. That is not another
                // way of writing.
                let whole = match std::str::from_utf8(bytes) {
                    Err(e) if e.error_len().is_none() => &bytes[..e.valid_up_to()],
                    _ => bytes,
                };
                svif_core::subtitles::decode(whole, central_reader())
            };
            return Ok(Some(Item::Words {
                at: i.pts,
                length: i.duration,
                text,
            }));
        }
        let n = i.nb_frames.max(0) as usize * 2;
        let samples = if i.samples.is_null() || n == 0 {
            vec![]
        } else {
            // Ours until the next call.
            unsafe { std::slice::from_raw_parts(i.samples, n) }.to_vec()
        };
        Ok(Some(Item::Sound { at: i.pts, samples }))
    }

    /// The picture that `next` gave last, as brightness and two colour values at half the
    /// size, into memory of the caller.
    ///
    /// # Safety
    /// Each plane has to be writable for its stride times its rows: the height, and half of
    /// it rounded up.
    pub unsafe fn picture_into(&mut self, planes: [*mut u8; 2], strides: [i32; 2], rows: [usize; 2]) -> bool {
        let caps = [
            strides[0].max(0) as usize * rows[0],
            strides[1].max(0) as usize * rows[1],
        ];
        let r = unsafe {
            svif_video_convert(
                self.handle.0.as_ptr(),
                NV12,
                0,
                0,
                planes.as_ptr(),
                strides.as_ptr(),
                caps.as_ptr(),
            )
        };
        r == OK
    }

    /// The picture that `next` gave last, made `width` by `height` pixels and then turned
    /// upright.
    pub fn small_picture(&mut self, width: i32, height: i32) -> Option<Small> {
        let (w, h) = (
            width.clamp(1, MAX_PICTURE) as usize,
            height.clamp(1, MAX_PICTURE) as usize,
        );
        // Rows of this length are written without a copy in between.
        let stride = (w * 4).next_multiple_of(64);
        let mut bytes = vec![0u8; stride * h];
        let planes = [bytes.as_mut_ptr(), std::ptr::null_mut()];
        let (strides, caps) = ([stride as i32, 0], [bytes.len(), 0]);
        let r = unsafe {
            svif_video_convert(
                self.handle.0.as_ptr(),
                BGRA,
                w as i32,
                h as i32,
                planes.as_ptr(),
                strides.as_ptr(),
                caps.as_ptr(),
            )
        };
        if r != OK {
            return None;
        }
        let (bytes, width, height, stride) = turned(bytes, w, h, stride, self.facts.quarters);
        Some(Small {
            bytes,
            width,
            height,
            stride,
        })
    }

    /// Goes to the picture that is on screen at `t`, or with `exact` off to the nearest one
    /// before it that needs no other. The time of the picture that comes next, None when there
    /// is nothing there.
    pub fn seek(&mut self, t: f64, exact: bool) -> Result<Option<f64>, String> {
        let mut reached = 0.0;
        let flags = if exact { EXACT } else { 0 };
        match unsafe { svif_seek(self.handle.0.as_ptr(), t, flags, &mut reached) } {
            OK => Ok(Some(reached)),
            END => Ok(None),
            // It stays where it was.
            ERR_SEEK => Err(String::new()),
            _ => Err(self.error()),
        }
    }
}

/// What a video is and how long, without its pictures.
pub fn facts(path: &Path) -> Option<Facts> {
    Media::open(path, true).ok().map(|m| m.facts.clone())
}

/// What a file with sound says about itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Song {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub year: Option<String>,
}

/// What a sound is and how long, and what it says about itself.
pub fn sound_facts(path: &Path) -> Option<(Facts, Song)> {
    let m = Media::open_sound(path).ok()?;
    let mut song = Song {
        title: m.tag("title"),
        artist: m.tag("artist").or_else(|| m.tag("album_artist")),
        album: m.tag("album"),
        // "2019-05-03" too.
        year: m
            .tag("date")
            .or_else(|| m.tag("year"))
            .map(|d| d.chars().take(4).collect()),
    };
    // All of them or none: one name in Western letters only says nothing.
    let names = [&song.title, &song.artist, &song.album];
    let western = |t: &&Option<String>| t.iter().flat_map(|t| t.chars()).all(|c| c as u32 <= 0xff);
    // Only MP3 has old tags that do not say what they are written in. Elsewhere the letters
    // are what they look like.
    let old = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp3"));
    if old && names.iter().all(western) && central_reader() {
        for t in [&mut song.title, &mut song.artist, &mut song.album] {
            *t = t.take().map(|t| svif_core::info::central(&t));
        }
    }
    Some((m.facts.clone(), song))
}

/// A name with every letter as one sign, however it was stored: "í" and not "i" with "´".
pub fn composed(name: &str) -> String {
    objc2_foundation::NSString::from_str(name)
        .precomposedStringWithCanonicalMapping()
        .to_string()
}

/// The languages the user reads, the dearest first: "en", "cs-CZ".
pub fn languages() -> Vec<String> {
    let all = objc2_foundation::NSLocale::preferredLanguages();
    all.iter().take(8).map(|l| l.to_string()).collect()
}

/// Whoever reads in one of these languages has old files written in Windows-1250.
pub fn central_reader() -> bool {
    let all = objc2_foundation::NSLocale::preferredLanguages();
    // The first few: further down are languages that are only understood.
    all.iter().take(3).any(|l| {
        let l = l.to_string();
        ["cs", "sk", "pl", "hu", "sl", "hr", "bs", "ro", "sq"].contains(&l.split('-').next().unwrap_or(""))
    })
}

/// The cover inside a file with sound.
pub fn cover(path: &Path) -> Option<Vec<u8>> {
    Media::open_sound(path).ok()?.cover()
}

/// One picture of a video, upright: from a tenth of its length, where there usually is more to
/// see than at the very start. The longer side is at most `side` pixels.
pub fn picture(path: &Path, side: i32) -> Option<CFRetained<CGImage>> {
    quiet();
    let c = c_path(path)?;
    let mut t = std::mem::MaybeUninit::<SvifThumb>::zeroed();
    let side = side.clamp(16, MAX_PICTURE);
    let r = unsafe { svif_thumbnail(c.as_ptr(), -1.0, side, 0, t.as_mut_ptr(), std::ptr::null_mut(), 0) };
    if r != OK {
        return None;
    }
    let mut t = unsafe { t.assume_init() };
    let picture = (|| {
        let (w, h, stride) = (t.width as usize, t.height as usize, t.stride as usize);
        if t.bgra.is_null() || w == 0 || h == 0 || stride < w * 4 {
            return None;
        }
        let bytes = unsafe { std::slice::from_raw_parts(t.bgra, stride * h) };
        image(bytes, w, h, stride)
    })();
    unsafe { svif_thumbnail_free(&mut t) };
    picture
}

/// A picture of rows of blue, green, red and one unused byte.
fn image(bytes: &[u8], w: usize, h: usize, stride: usize) -> Option<CFRetained<CGImage>> {
    if w == 0 || h == 0 || stride < w * 4 || bytes.len() < stride * h {
        return None;
    }
    let provider = CGDataProvider::with_cf_data(Some(&CFData::from_bytes(&bytes[..stride * h])))?;
    let space = unsafe { CGColorSpace::with_name(Some(kCGColorSpaceITUR_709)) }?;
    // Blue comes first in the memory, and the fourth byte is not used.
    let info = CGBitmapInfo(CGImageAlphaInfo::NoneSkipFirst.0 | CGImageByteOrderInfo::Order32Little.0);
    unsafe {
        CGImage::new(
            w,
            h,
            8,
            32,
            stride,
            Some(&space),
            info,
            Some(&provider),
            std::ptr::null(),
            true,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
    }
}

/// The picture turned by quarter turns clockwise: bytes, width, height, length of a row.
fn turned(bytes: Vec<u8>, w: usize, h: usize, stride: usize, quarters: u8) -> (Vec<u8>, usize, usize, usize) {
    let quarters = quarters % 4;
    if quarters == 0 {
        return (bytes, w, h, stride);
    }
    let (tw, th) = if quarters == 2 { (w, h) } else { (h, w) };
    let mut out = vec![0u8; tw * th * 4];
    for y in 0..th {
        for x in 0..tw {
            let (sx, sy) = match quarters {
                1 => (y, h - 1 - x),
                2 => (w - 1 - x, h - 1 - y),
                _ => (w - 1 - y, x),
            };
            let (from, to) = (sy * stride + sx * 4, (y * tw + x) * 4);
            out[to..to + 4].copy_from_slice(&bytes[from..from + 4]);
        }
    }
    (out, tw, th, tw * 4)
}

const _: () = {
    // The C side and this file have to mean the same bytes.
    assert!(size_of::<SvifInfo>() == 232);
    assert!(size_of::<SvifItem>() == 56);
    assert!(size_of::<SvifThumb>() == 32);
    assert!(size_of::<SvifOpenOptions>() == 32);
};

#[cfg(test)]
mod tests {
    use super::*;

    /// `SVIF_CLIPS=folder cargo test -p svif clips_sound -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn clips_sound() {
        let Some(dir) = std::env::var_os("SVIF_CLIPS") else {
            return;
        };
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        files.sort();
        for f in files.iter().filter(|f| svif_core::list::is_sound(f)) {
            let name = f.file_name().unwrap().to_string_lossy().into_owned();
            let (facts, song) = sound_facts(f).unwrap_or_else(|| panic!("{name}: does not open"));
            assert!(
                facts.sound && !facts.pictures && facts.duration > 0.0,
                "{name}: {facts:?}"
            );
            let mut m = Media::open_sound(f).unwrap();
            // All of it, then from the middle.
            let mut heard = 0.0;
            while let Some(i) = m.next().unwrap() {
                match i {
                    Item::Sound { samples, .. } => heard += samples.len() as f64 / 2.0 / RATE as f64,
                    Item::Picture { .. } | Item::Words { .. } => panic!("{name}: not a sound"),
                }
            }
            assert!(
                (heard - facts.duration).abs() < 0.2,
                "{name}: {heard} of {}",
                facts.duration
            );
            let half = facts.duration / 2.0;
            let reached = m
                .seek(half, true)
                .unwrap_or_else(|e| panic!("{name}: no jump: {e}"));
            let first = match m.next().unwrap() {
                Some(Item::Sound { at, .. }) => at,
                _ => panic!("{name}: nothing after the jump"),
            };
            // ASF knows only some places to jump to.
            let near = if name.ends_with(".wma") { 0.3 } else { 0.05 };
            assert!(
                (first - half).abs() < near,
                "{name}: {first} after a jump to {half} ({reached:?})"
            );
            println!(
                "{name}: {:.2} s, {} {} Hz x{} {} b/s, cover {:?}, {song:?}",
                facts.duration,
                facts.audio,
                facts.sample_rate,
                facts.channels,
                facts.bit_rate,
                m.cover().map(|c| c.len()),
            );
        }
    }

    #[test]
    fn pictures_turn() {
        // Two by one: A B. With a row longer than the picture.
        let (a, b) = ([1u8, 1, 1, 1], [2u8, 2, 2, 2]);
        let mut bytes = vec![0u8; 12];
        bytes[..4].copy_from_slice(&a);
        bytes[4..8].copy_from_slice(&b);
        let (once, w, h, stride) = turned(bytes.clone(), 2, 1, 12, 1);
        // A on top, B below it.
        assert_eq!((w, h, stride), (1, 2, 4));
        assert_eq!(once, [a, b].concat());
        let (twice, w, h, _) = turned(bytes.clone(), 2, 1, 12, 2);
        assert_eq!((w, h), (2, 1));
        assert_eq!(twice, [b, a].concat());
        let (thrice, w, h, _) = turned(bytes.clone(), 2, 1, 12, 3);
        assert_eq!((w, h), (1, 2));
        assert_eq!(thrice, [b, a].concat());
        assert_eq!(turned(bytes.clone(), 2, 1, 12, 0).0, bytes);
    }

    /// `SVIF_CLIPS=folder cargo test -p svif clips_play -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn clips_play() {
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
            let Ok(mut m) = Media::open(&f, true) else {
                println!("{name}: not a video");
                assert!(picture(&f, 256).is_none());
                continue;
            };
            let facts = m.facts.clone();
            let (mut pictures, mut samples, mut last) = (0, 0, -1.0);
            while let Some(i) = m.next().unwrap() {
                match i {
                    Item::Picture {
                        at, width, height, ..
                    } => {
                        assert!(at >= last, "{name}: {at} after {last}");
                        last = at;
                        pictures += 1;
                        // As the system gives memory: rows longer than the picture.
                        let (w, h) = (width as usize, height as usize);
                        let strides = [w.next_multiple_of(64), (w.div_ceil(2) * 2).next_multiple_of(64)];
                        let rows = [h, h.div_ceil(2)];
                        let mut a = vec![0u8; strides[0] * rows[0]];
                        let mut b = vec![0u8; strides[1] * rows[1]];
                        let planes = [a.as_mut_ptr(), b.as_mut_ptr()];
                        assert!(
                            unsafe { m.picture_into(planes, strides.map(|s| s as i32), rows) },
                            "{name}"
                        );
                    }
                    Item::Sound { samples: s, .. } => samples += s.len() / 2,
                    Item::Words { .. } => {}
                }
            }
            let reached = m.seek(facts.duration / 2.0, true).unwrap();
            assert!(
                reached.is_some_and(|t| t <= facts.duration / 2.0 + 0.1),
                "{name}: {reached:?}"
            );
            // A piece of sound of the same time may come first.
            let soon = (0..8).any(|_| matches!(m.next().unwrap(), Some(Item::Picture { .. })));
            assert!(soon, "{name}");
            let p = picture(&f, 256).unwrap_or_else(|| panic!("{name}: no picture"));
            let (w, h) = (CGImage::width(Some(&p)), CGImage::height(Some(&p)));
            assert!(
                w.max(h) <= 256 && (w as f64 / h as f64 - facts.size.w / facts.size.h).abs() < 0.03,
                "{name}"
            );
            println!(
                "{name}: {} {} {} {:.2} s, {} x {}, turned {}, {pictures} pictures, {samples} samples, picture {w} x {h}",
                facts.container,
                facts.video,
                facts.audio,
                facts.duration,
                facts.size.w,
                facts.size.h,
                facts.quarters
            );
            assert!(pictures > 0);
            assert_eq!(samples > 0, facts.sound, "{name}");
        }
        let (version, license) = ffmpeg();
        println!("FFmpeg {version}, {license}");
        assert!(license.starts_with("LGPL version 2.1"));
    }
}
