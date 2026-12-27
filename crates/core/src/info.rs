//! What the information panel shows. Missing values stay None and are left out.

use crate::geom::Size;
use crate::lang::{fill, tr};
use crate::motion::Motion;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    /// Size as displayed, turned by the EXIF orientation.
    pub size: Option<Size>,
    pub bytes: u64,
    pub exposure: Option<f64>,
    pub aperture: Option<f64>,
    pub iso: Option<u32>,
    pub focal: Option<f64>,
    pub focal35: Option<f64>,
    pub bias: Option<f64>,
    /// EXIF text "2026:05:01 12:30:15", local time of the camera.
    pub date: Option<String>,
    pub make: Option<String>,
    pub model: Option<String>,
    pub lens: Option<String>,
    pub profile: Option<String>,
    pub software: Option<String>,
    /// Numbers of the EXIF standard.
    pub program: Option<u32>,
    pub metering: Option<u32>,
    pub flash: Option<u32>,
    pub dpi: Option<f64>,
    /// Degrees, north and east are positive.
    pub place: Option<(f64, f64)>,
    /// The kind of the file as the system names it.
    pub kind: Option<String>,
    pub folder: Option<String>,
    /// Red, green and blue counts.
    pub histogram: Option<[[u32; 64]; 3]>,
    /// Has no pixels of its own, the size is only the one it is drawn in.
    pub vector: bool,
    /// The phone saved a few seconds of video as well.
    pub motion: Option<Motion>,
    /// The file is a video, the picture is one of its frames.
    pub video: Option<Video>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Video {
    /// Zero when the file does not say.
    pub seconds: f64,
    pub frames_per_second: f64,
    /// Names of the formats, "h264" and "aac". No sound is an empty one.
    pub video: String,
    pub audio: String,
    /// The file has sound only, and this is what it says about itself.
    pub song: Option<Song>,
}

/// A file with sound only. Its picture is its cover or a drawn note.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Song {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub year: Option<String>,
    /// Samples in a second, channels and bits in a second. Zero when not known.
    pub sample_rate: u32,
    pub channels: u32,
    pub bit_rate: u32,
}

impl Song {
    /// "Artist – Title", or what there is of it.
    pub fn name(&self) -> Option<String> {
        let parts: Vec<&str> = [text(&self.artist), text(&self.title)]
            .into_iter()
            .flatten()
            .collect();
        (!parts.is_empty()).then(|| parts.join(" – "))
    }

    /// "Album (1999)"
    fn record(&self) -> Option<String> {
        match (text(&self.album), text(&self.year)) {
            (Some(a), Some(y)) => Some(format!("{a} ({y})")),
            (a, y) => a.or(y).map(String::from),
        }
    }

    /// "mp3, 44.1 kHz, stereo, 320 kb/s"
    fn format(&self, codec: &str) -> String {
        let mut v = vec![codec.to_string()];
        if self.sample_rate > 0 {
            v.push(format!("{} kHz", num(self.sample_rate as f64 / 1e3, 1)));
        }
        match self.channels {
            0 => {}
            1 => v.push(tr().mono.into()),
            2 => v.push(tr().stereo.into()),
            n => v.push(fill(tr().channels, &[("n", &n)])),
        }
        if self.bit_rate > 0 {
            v.push(format!("{} kb/s", num(self.bit_rate as f64 / 1e3, 0)));
        }
        v.retain(|p| !p.is_empty());
        v.join(", ")
    }
}

/// "1:05" or "1:02:03".
pub fn clock(seconds: f64) -> String {
    let s = if seconds.is_finite() {
        seconds.max(0.0) as u64
    } else {
        0
    };
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

impl Video {
    /// "1:05" when the length is known.
    fn length(&self) -> Option<String> {
        positive(Some(self.seconds)).map(clock)
    }

    /// "video 1:05, P plays it"
    fn hint(&self) -> String {
        let length = self.length().unwrap_or_default();
        let hint = if self.song.is_some() {
            tr().sound_hint
        } else {
            tr().video_hint
        };
        format!("▶ {}", fill(hint, &[("length", &length)]).replace("  ", " "))
    }
}

/// Number in the chosen language, no trailing zeros.
fn num(v: f64, digits: usize) -> String {
    let s = format!("{v:.digits$}");
    let s = if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.')
    } else {
        &s
    };
    s.replace('.', tr().decimal_separator)
}

fn positive(v: Option<f64>) -> Option<f64> {
    v.filter(|v| v.is_finite() && *v > 0.0)
}

fn text(v: &Option<String>) -> Option<&str> {
    v.as_deref()
        .map(|s| s.trim_matches(|c: char| c.is_whitespace() || c == '\0'))
        .filter(|s| !s.is_empty())
}

impl Info {
    /// "6000 × 4000, 24 MP"
    pub fn dimensions(&self) -> String {
        let Some(s) = self.size else { return String::new() };
        if self.vector {
            return tr().vector.into();
        }
        if let Some(v) = &self.video {
            // The size of a cover says nothing about a sound.
            return match &v.song {
                Some(_) => String::new(),
                None => format!("{} × {}", s.w, s.h),
            };
        }
        let mp = s.w * s.h / 1e6;
        format!("{} × {}, {} MP", s.w, s.h, num(mp, if mp < 10.0 { 1 } else { 0 }))
    }

    /// Big values with their captions, at most four.
    pub fn exposure_values(&self) -> Vec<(String, &'static str)> {
        let mut v = vec![];
        if let Some(t) = positive(self.exposure) {
            v.push((
                if t < 0.3 {
                    format!("1/{} s", (1.0 / t).round())
                } else {
                    format!("{} s", num(t, 1))
                },
                tr().exposure,
            ));
        }
        if let Some(a) = positive(self.aperture) {
            v.push((format!("f/{}", num(a, 1)), tr().aperture));
        }
        if let Some(i) = self.iso.filter(|i| *i > 0) {
            v.push((i.to_string(), "ISO"));
        }
        if let Some(f) = positive(self.focal) {
            v.push((format!("{} mm", num(f, 1)), tr().focal_length));
        }
        v
    }

    pub fn camera(&self) -> Option<String> {
        let model = text(&self.model)?;
        match text(&self.make) {
            Some(make) => {
                // "NIKON CORPORATION" + "NIKON Z 8" is just "NIKON Z 8".
                let brand = make.split_whitespace().next().unwrap_or(make).to_lowercase();
                if model.to_lowercase().starts_with(&brand) {
                    Some(model.into())
                } else {
                    Some(format!("{make} {model}"))
                }
            }
            None => Some(model.into()),
        }
    }

    /// Lines of the text over the photo. The first one is there even before the rest is read.
    pub fn overlay(name: &str, index: usize, count: usize, info: Option<&Info>) -> String {
        let mut lines = vec![format!("{name}  ({})", position(index, count))];
        if let Some(i) = info {
            let mut size = vec![i.dimensions()];
            if i.bytes > 0 {
                size.push(format_bytes(i.bytes));
            }
            let exposure = i
                .exposure_values()
                .into_iter()
                .map(|(v, what)| if what == "ISO" { format!("ISO {v}") } else { v });
            let song = i.video.as_ref().and_then(|v| v.song.as_ref());
            lines.extend(song.and_then(Song::name));
            lines.extend(song.and_then(Song::record));
            lines.push(join(size));
            lines.push(join(exposure));
            lines.push(join(
                i.camera().into_iter().chain(text(&i.lens).map(String::from)),
            ));
            lines.extend(text(&i.date).map(format_date));
            if i.motion.is_some() {
                lines.push(format!("▶ {}", tr().has_video));
            }
            lines.extend(i.video.as_ref().map(Video::hint));
        }
        lines.retain(|l| !l.is_empty());
        lines.join("\n")
    }

    /// One line for the bar under the thumbnails. `modified` stands in for a missing date and
    /// `bytes` is known before the rest is read.
    pub fn status(info: Option<&Info>, bytes: u64, modified: Option<&str>) -> String {
        let empty = Info::default();
        let i = info.unwrap_or(&empty);
        let mut v = vec![i.dimensions(), format_bytes(bytes)];
        let song = i.video.as_ref().and_then(|v| v.song.as_ref());
        v.extend(song.and_then(Song::name));
        v.extend(song.and_then(Song::record));
        v.extend(text(&i.date).or(modified).map(format_date));
        v.extend(i.camera());
        v.extend(text(&i.lens).map(String::from));
        let values = i.exposure_values().into_iter();
        v.extend(values.map(|(v, what)| if what == "ISO" { format!("ISO {v}") } else { v }));
        if i.motion.is_some() {
            v.push(format!("▶ {}", tr().has_video));
        }
        v.extend(i.video.as_ref().and_then(Video::length).map(|l| format!("▶ {l}")));
        v.retain(|p| !p.is_empty());
        v.join("  ·  ")
    }

    pub fn rows(&self) -> Vec<(&'static str, String)> {
        let mut v = vec![];
        if let Some((i, s)) = self.video.as_ref().and_then(|i| Some((i, i.song.as_ref()?))) {
            v.extend(text(&s.title).map(|t| (tr().song_title, t.to_string())));
            v.extend(text(&s.artist).map(|t| (tr().song_artist, t.to_string())));
            v.extend(text(&s.album).map(|t| (tr().song_album, t.to_string())));
            v.extend(text(&s.year).map(|t| (tr().song_year, t.to_string())));
            v.extend(i.length().map(|l| (tr().duration, l)));
            v.push((tr().sound, s.format(&i.audio)));
        } else if let Some(i) = &self.video {
            v.extend(i.length().map(|l| (tr().duration, l)));
            let rate =
                positive(Some(i.frames_per_second)).map(|f| fill(tr().per_second, &[("n", &num(f, 2))]));
            let picture: Vec<String> = [Some(i.video.clone()), rate].into_iter().flatten().collect();
            v.push((tr().video, picture.join(", ")));
            let sound = if i.audio.is_empty() {
                tr().no_sound.into()
            } else {
                i.audio.clone()
            };
            v.push((tr().sound, sound));
        }
        if let Some(d) = text(&self.date).map(format_date) {
            v.push((tr().taken, d));
        }
        v.extend(self.camera().map(|c| (tr().camera, c)));
        v.extend(text(&self.lens).map(|l| (tr().lens, l.to_string())));
        if let Some(f) = positive(self.focal35)
            && self.focal.is_none_or(|g| (f - g).abs() > 0.5)
        {
            v.push((tr().equivalent, format!("{} mm", num(f, 0))));
        }
        if let Some(b) = self.bias.filter(|b| b.is_finite() && b.abs() > 0.01) {
            v.push((
                tr().compensation,
                format!("{}{} EV", if b > 0.0 { "+" } else { "−" }, num(b.abs(), 1)),
            ));
        }
        let t = tr();
        let one_of = |list: &[&'static str], i: Option<u32>| {
            let i = (i? as usize).checked_sub(1)?;
            list.get(i).map(|s| s.to_string())
        };
        let programs = [
            t.program_manual,
            t.program_auto,
            t.program_aperture,
            t.program_shutter,
            t.program_creative,
            t.program_action,
            t.program_portrait,
            t.program_landscape,
        ];
        v.extend(one_of(&programs, self.program).map(|s| (t.program, s)));
        let meterings = [
            t.metering_average,
            t.metering_center,
            t.metering_spot,
            t.metering_spots,
            t.metering_matrix,
            t.metering_partial,
        ];
        v.extend(one_of(&meterings, self.metering).map(|s| (t.metering, s)));
        // The lowest bit says whether it fired.
        let flash = self
            .flash
            .map(|f| if f & 1 == 1 { t.flash_on } else { t.flash_off });
        v.extend(flash.map(|s| (t.flash, s.to_string())));
        if let Some((lat, lon)) = self.place {
            v.push((t.place, format!("{lat:.5}, {lon:.5}")));
        }
        v.extend(text(&self.software).map(|s| (t.software, s.to_string())));
        v.extend(text(&self.profile).map(|p| (tr().colors, p.to_string())));
        // 72 is written by everybody who has nothing to say about it.
        if let Some(d) = positive(self.dpi).filter(|d| (d - 72.0).abs() > 0.5) {
            v.push((t.resolution, format!("{} DPI", num(d, 0))));
        }
        v.extend(text(&self.kind).map(|s| (t.kind, s.to_string())));
        v.extend(text(&self.folder).map(|s| (t.folder, s.to_string())));
        if self.bytes > 0 {
            v.push((tr().file_size, format_bytes(self.bytes)));
        }
        v
    }
}

fn join(parts: impl IntoIterator<Item = String>) -> String {
    let v: Vec<String> = parts.into_iter().filter(|p| !p.is_empty()).collect();
    v.join("  ")
}

pub fn format_bytes(b: u64) -> String {
    let b = b as f64;
    if b < 1e6 {
        format!("{} kB", num((b / 1e3).max(1.0), 0))
    } else {
        format!("{} MB", num(b / 1e6, 1))
    }
}

/// "3 of 20"
pub fn position(index: usize, count: usize) -> String {
    fill(tr().position, &[("index", &index), ("count", &count)])
}

fn date(y: u32, m: u32, d: u32) -> String {
    let (dd, mm) = (format!("{d:02}"), format!("{m:02}"));
    fill(
        tr().date,
        &[("y", &y), ("m", &m), ("d", &d), ("dd", &dd), ("mm", &mm)],
    )
}

pub fn format_date(s: &str) -> String {
    let p: Vec<u32> = s
        .split([':', ' ', '-', 'T'])
        .map_while(|x| x.parse().ok())
        .collect();
    match p[..] {
        [y, m, d, h, min, ..] if y > 0 => format!("{} {h}:{min:02}", date(y, m, d)),
        [y, m, d] if y > 0 => date(y, m, d),
        _ => s.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        let i = Info {
            size: Some(Size::new(3600., 2400.)),
            exposure: Some(0.004),
            aperture: Some(5.6),
            iso: Some(100),
            focal: Some(24.0),
            focal35: Some(36.0),
            bias: Some(-0.6667),
            date: Some("2026:05:01 12:03:15".into()),
            make: Some("NIKON CORPORATION".into()),
            model: Some("NIKON Z 8\0".into()),
            ..Default::default()
        };
        assert_eq!(i.dimensions(), "3600 × 2400, 8.6 MP");
        let e: Vec<String> = i.exposure_values().into_iter().map(|x| x.0).collect();
        assert_eq!(e, ["1/250 s", "f/5.6", "100", "24 mm"]);
        assert_eq!(i.camera().unwrap(), "NIKON Z 8");
        assert_eq!(
            i.rows(),
            [
                ("Taken", "2026-05-01 12:03".to_string()),
                ("Camera", "NIKON Z 8".into()),
                ("Equivalent", "36 mm".into()),
                ("Compensation", "−0.7 EV".into())
            ]
        );
    }

    #[test]
    fn text_over_the_photo() {
        let i = Info {
            size: Some(Size::new(6000., 4000.)),
            bytes: 8_640_000,
            exposure: Some(0.004),
            aperture: Some(5.6),
            iso: Some(100),
            model: Some("X-T5".into()),
            date: Some("2026:05:01 12:03:15".into()),
            ..Default::default()
        };
        assert_eq!(
            Info::overlay("a.jpg", 3, 20, Some(&i)),
            "a.jpg  (3 of 20)\n6000 × 4000, 24 MP  8.6 MB\n1/250 s  f/5.6  ISO 100\nX-T5\n2026-05-01 12:03"
        );
        assert_eq!(Info::overlay("a.jpg", 1, 1, None), "a.jpg  (1 of 1)");
        assert_eq!(
            Info::overlay("a.jpg", 1, 1, Some(&Info::default())),
            "a.jpg  (1 of 1)"
        );
    }

    #[test]
    fn missing_and_strange_values() {
        let i = Info {
            exposure: Some(0.0),
            aperture: Some(f64::NAN),
            iso: Some(0),
            date: Some("yesterday".into()),
            ..Default::default()
        };
        assert!(i.exposure_values().is_empty());
        assert_eq!(i.rows(), [("Taken", "yesterday".to_string())]);
        assert_eq!(i.dimensions(), "");
        assert_eq!(
            Info {
                exposure: Some(2.5),
                ..Default::default()
            }
            .exposure_values()[0]
                .0,
            "2.5 s"
        );
        assert_eq!(
            (format_bytes(100), format_bytes(8_640_000)),
            ("1 kB".into(), "8.6 MB".into())
        );
    }

    #[test]
    fn status_line() {
        let modified = Some("2026:12:26 09:05:00");
        assert_eq!(
            Info::status(None, 2_500_000, modified),
            "2.5 MB  ·  2026-12-26 9:05"
        );
        let i = Info {
            size: Some(Size::new(6000.0, 4000.0)),
            date: Some("2026:05:01 12:30:15".into()),
            iso: Some(100),
            ..Default::default()
        };
        assert_eq!(
            Info::status(Some(&i), 1000, modified),
            "6000 × 4000, 24 MP  ·  1 kB  ·  2026-05-01 12:30  ·  ISO 100"
        );
    }

    #[test]
    fn details_of_the_exposure() {
        let i = Info {
            program: Some(3),
            metering: Some(5),
            flash: Some(16),
            dpi: Some(300.0),
            place: Some((49.5, -14.123456)),
            ..Default::default()
        };
        assert_eq!(
            i.rows(),
            [
                ("Program", "Aperture priority".to_string()),
                ("Metering", "Multi-segment".into()),
                ("Flash", "Did not fire".into()),
                ("Place", "49.50000, -14.12346".into()),
                ("Resolution", "300 DPI".into()),
            ]
        );
        let i = Info {
            program: Some(0),
            metering: Some(255),
            flash: Some(9),
            dpi: Some(72.0),
            ..Default::default()
        };
        assert_eq!(i.rows(), [("Flash", "Fired".to_string())]);
    }
}
