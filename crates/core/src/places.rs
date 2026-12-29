//! Where videos were left, to go on from there the next time.

use std::path::Path;
use std::time::SystemTime;

/// As many videos are remembered, the oldest ones are forgotten first.
pub const KEPT: usize = 200;

#[derive(Clone, Debug, PartialEq)]
struct Place {
    at: f64,
    size: u64,
    /// Seconds since 1970, zero when not known.
    modified: u64,
    path: String,
}

/// The newest one is the last.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Places(Vec<Place>);

/// A file as it is remembered: the same path holding another video is another file.
pub fn key(path: &Path, size: u64, modified: Option<SystemTime>) -> Option<(String, u64, u64)> {
    let path = path
        .to_str()
        .filter(|p| !p.is_empty() && !p.contains(['\n', '\r']))?;
    let modified = modified
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    Some((path.to_string(), size, modified))
}

/// The time worth going back to, in a video or a sound of this length: not the very
/// beginning, not the end, and not in something short. Songs start from the beginning.
pub fn worth(at: f64, length: f64, pictures: bool) -> Option<f64> {
    let least = if pictures { 60.0 } else { 1200.0 };
    let tail = (length * 0.02).max(5.0);
    (at.is_finite() && length.is_finite() && length >= least && at >= 5.0 && at < length - tail).then_some(at)
}

impl Places {
    /// A line for each: seconds, size, time of the change and the path, with tabs between.
    pub fn parse(text: &str) -> Places {
        let mut all = vec![];
        for line in text.lines() {
            let mut parts = line.splitn(4, '\t');
            let (Some(at), Some(size), Some(modified), Some(path)) =
                (parts.next(), parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let (Ok(at), Ok(size), Ok(modified)) = (at.parse::<f64>(), size.parse(), modified.parse()) else {
                continue;
            };
            if at.is_finite() && (0.0..1e7).contains(&at) && !path.is_empty() {
                all.push(Place {
                    at,
                    size,
                    modified,
                    path: path.to_string(),
                });
            }
        }
        let extra = all.len().saturating_sub(KEPT);
        all.drain(..extra);
        Places(all)
    }

    pub fn text(&self) -> String {
        self.0
            .iter()
            .map(|p| format!("{:.1}\t{}\t{}\t{}\n", p.at, p.size, p.modified, p.path))
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn get(&self, key: &(String, u64, u64)) -> Option<f64> {
        let found = self.0.iter().rev().find(|p| p.path == key.0)?;
        ((found.size, found.modified) == (key.1, key.2)).then_some(found.at)
    }

    /// Remembers the place, or forgets the file with None. True when something changed.
    pub fn set(&mut self, key: &(String, u64, u64), at: Option<f64>) -> bool {
        let before = self.0.len();
        let was = self.get(key);
        self.0.retain(|p| p.path != key.0);
        if let Some(at) = at {
            self.0.push(Place {
                at,
                size: key.1,
                modified: key.2,
                path: key.0.clone(),
            });
            let extra = self.0.len().saturating_sub(KEPT);
            self.0.drain(..extra);
            return was.is_none_or(|w| (w - at).abs() >= 0.05);
        }
        self.0.len() != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_kept_and_forgotten() {
        let a = ("/films/a b\t.mkv".to_string(), 10, 5);
        let mut p = Places::default();
        assert!(p.set(&a, Some(61.25)));
        assert!(!p.set(&a, Some(61.26)));
        let again = Places::parse(&p.text());
        assert_eq!(again.get(&a), Some(61.3));
        // The same name with another video in it.
        assert_eq!(again.get(&(a.0.clone(), 11, 5)), None);
        assert!(p.set(&a, None) && p.is_empty() && !p.set(&a, None));
        for i in 0..KEPT + 3 {
            p.set(&(format!("/{i}"), 1, 1), Some(9.0));
        }
        assert_eq!((p.0.len(), p.0[0].path.as_str()), (KEPT, "/3"));
        assert!(Places::parse("x\t1\t1\t/a\nNaN\t1\t1\t/a\n-1\t1\t1\t/a\n5\t1\n").is_empty());
    }

    #[test]
    fn only_the_middle_of_something_long_is_worth_it() {
        assert_eq!(worth(100.0, 3600.0, true), Some(100.0));
        assert_eq!(worth(3.0, 3600.0, true), None);
        assert_eq!(worth(3590.0, 3600.0, true), None);
        assert_eq!(worth(30.0, 50.0, true), None);
        assert_eq!(worth(100.0, 240.0, false), None);
        assert_eq!(worth(100.0, 3600.0, false), Some(100.0));
        assert_eq!(key(Path::new("/a\nb"), 1, None), None);
    }
}
