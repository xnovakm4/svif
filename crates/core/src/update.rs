//! When to look for a new version and when to speak about it.

use std::fmt::Write;

pub type Version = [u32; 3];

const MINUTE: u64 = 60;
const DAY: u64 = 24 * 60 * MINUTE;
/// After no answer, for example without a network.
const AGAIN: u64 = 10 * MINUTE;
/// The same version is offered again after this long.
const REMIND: u64 = 7 * DAY;

/// "v1.2.3" or "1.2.3".
pub fn version(s: &str) -> Option<Version> {
    let mut p = s.strip_prefix('v').unwrap_or(s).split('.').map(|x| {
        // Only digits, `parse` alone would take "+1".
        let digits = !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit());
        digits.then(|| x.parse().ok()).flatten()
    });
    let v = [p.next()??, p.next()??, p.next()??];
    p.next().is_none().then_some(v)
}

fn text(v: Version) -> String {
    format!("{}.{}.{}", v[0], v[1], v[2])
}

/// What is remembered between starts. Times are seconds since 1970, zero is never.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Updates {
    /// The last answer.
    pub checked: u64,
    /// The last question, answered or not.
    pub tried: u64,
    /// The newest version known.
    pub found: Option<Version>,
    /// When the user last saw that it exists.
    pub offered: u64,
    /// The user does not want to hear about this one.
    pub skipped: Option<Version>,
}

/// Whether `time` was long enough ago. A time in the future comes from a wrong clock.
fn is_over(time: u64, length: u64, now: u64) -> bool {
    time > now || now - time >= length
}

/// Whether a version offered at `time` may be offered again.
pub fn is_reminder_due(time: u64, now: u64) -> bool {
    is_over(time, REMIND, now)
}

impl Updates {
    /// Whatever is not understood is as if it never happened.
    pub fn parse(s: &str) -> Updates {
        let mut u = Updates::default();
        for (k, v) in s.lines().filter_map(|l| l.split_once('=')) {
            let v = v.trim();
            let time = || v.parse().unwrap_or(0);
            match k.trim() {
                "checked" => u.checked = time(),
                "tried" => u.tried = time(),
                "offered" => u.offered = time(),
                "found" => u.found = version(v),
                "skipped" => u.skipped = version(v),
                _ => {}
            }
        }
        u
    }

    pub fn to_text(&self) -> String {
        let mut s = String::from("# What Svif knows about its new versions. It may be deleted.\n");
        for (k, v) in [
            ("checked", self.checked),
            ("tried", self.tried),
            ("offered", self.offered),
        ] {
            let _ = writeln!(s, "{k} = {v}");
        }
        for (k, v) in [("found", self.found), ("skipped", self.skipped)] {
            if let Some(v) = v {
                let _ = writeln!(s, "{k} = {}", text(v));
            }
        }
        s
    }

    /// Time to ask for the latest version.
    pub fn is_due(&self, now: u64) -> bool {
        is_over(self.checked, DAY, now) && is_over(self.tried, AGAIN, now)
    }

    pub fn answered(&mut self, latest: Version, now: u64) {
        self.checked = now;
        self.tried = now;
        if self.found != Some(latest) {
            self.found = Some(latest);
            self.offered = 0;
        }
    }

    /// The version that is newer than `have`.
    pub fn newer(&self, have: Version) -> Option<Version> {
        self.found.filter(|f| *f > have)
    }

    /// The version to speak about without being asked.
    pub fn to_offer(&self, have: Version, now: u64) -> Option<Version> {
        self.newer(have)
            .filter(|f| self.skipped != Some(*f) && is_reminder_due(self.offered, now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: u64 = 1_800_000_000;

    #[test]
    fn versions_are_compared_as_numbers() {
        assert!(version("v0.10.0") > version("0.9.9"));
        for bad in [
            "", "v1.2", "1.2.3.4", "latest", "1.2.x", "1.+2.3", "1..3", "vv1.2.3",
        ] {
            assert_eq!(version(bad), None, "{bad}");
        }
    }

    #[test]
    fn asks_once_a_day() {
        let mut u = Updates::default();
        assert!(u.is_due(T));
        u.tried = T;
        assert!(!u.is_due(T + 9 * MINUTE), "no answer, not at once again");
        assert!(u.is_due(T + 10 * MINUTE));
        u.answered([1, 0, 0], T);
        assert!(!u.is_due(T + DAY - 1));
        assert!(u.is_due(T + DAY));
        assert!(u.is_due(T - 1), "the clock went back");
    }

    #[test]
    fn offers_what_is_newer_and_does_not_nag() {
        let mut u = Updates::default();
        assert_eq!(u.to_offer([0, 5, 0], T), None);
        u.answered([0, 5, 0], T);
        assert_eq!(u.to_offer([0, 5, 0], T), None);
        assert_eq!(u.to_offer([0, 6, 0], T), None, "never an older one");
        assert_eq!(u.to_offer([0, 4, 9], T), Some([0, 5, 0]));
        u.offered = T;
        assert_eq!(u.to_offer([0, 4, 9], T + REMIND - 1), None);
        assert_eq!(u.to_offer([0, 4, 9], T + REMIND), Some([0, 5, 0]));
        u.answered([0, 5, 0], T + DAY);
        assert_eq!(u.offered, T, "the same version");
        u.skipped = Some([0, 5, 0]);
        assert_eq!(u.to_offer([0, 4, 9], T + 2 * REMIND), None);
        assert_eq!(u.newer([0, 4, 9]), Some([0, 5, 0]), "still in the menu");
        u.answered([0, 6, 0], T + DAY);
        assert_eq!(u.to_offer([0, 4, 9], T + DAY), Some([0, 6, 0]));
    }

    #[test]
    fn is_remembered() {
        let mut u = Updates {
            offered: 5,
            skipped: Some([0, 4, 1]),
            ..Updates::default()
        };
        assert_eq!(Updates::parse(&u.to_text()), u);
        u.answered([1, 2, 3], T);
        assert_eq!(Updates::parse(&u.to_text()), u);
        let bad = "checked = soon\ntried=-1\nfound = newest\n====\n\u{0}";
        assert_eq!(Updates::parse(bad), Updates::default());
    }
}
