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
    /// Red, green and blue counts.
    pub histogram: Option<[[u32; 64]; 3]>,
    /// Has no pixels of its own, the size is only the one it is drawn in.
    pub vector: bool,
    /// The phone saved a few seconds of video as well.
    pub motion: Option<Motion>,
}

/// Czech number: decimal comma, no trailing zeros.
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
            lines.push(join(size));
            lines.push(join(exposure));
            lines.push(join(
                i.camera().into_iter().chain(text(&i.lens).map(String::from)),
            ));
            lines.extend(text(&i.date).map(format_date));
            if i.motion.is_some() {
                lines.push(format!("▶ {}", tr().has_video));
            }
        }
        lines.retain(|l| !l.is_empty());
        lines.join("\n")
    }

    pub fn rows(&self) -> Vec<(&'static str, String)> {
        let mut v = vec![];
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
        v.extend(text(&self.profile).map(|p| (tr().colors, p.to_string())));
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

fn format_date(s: &str) -> String {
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
}
