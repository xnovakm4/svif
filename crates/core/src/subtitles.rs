//! Subtitles: the files that lie next to a video, and the lines kept inside one.

use std::path::Path;

/// One or more lines that are on screen from `start` until `end`, in seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct Cue {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// Files with subtitles that are read: SubRip, WebVTT, SubStation Alpha and MicroDVD.
pub const KINDS: [&str; 5] = ["srt", "vtt", "ass", "ssa", "sub"];
/// A line with no end stays this long, or until the next one.
const UNKNOWN: f64 = 4.0;
/// More than this is not shown at once.
const LINES: usize = 6;
const LETTERS: usize = 600;
/// Windows-1252 from 0x80 to 0x9f, where it is not Latin-1: quotes, dashes and the like.
const WESTERN: &str = "\u{20ac}\u{81}\u{201a}\u{192}\u{201e}\u{2026}\u{2020}\u{2021}\u{2c6}\u{2030}\u{160}\u{2039}\u{152}\u{8d}\u{17d}\u{8f}\u{90}\u{2018}\u{2019}\u{201c}\u{201d}\u{2022}\u{2013}\u{2014}\u{2dc}\u{2122}\u{161}\u{203a}\u{153}\u{9d}\u{17e}\u{178}";
/// More lines than this are not subtitles of a film.
const MOST: usize = 100_000;

/// The text of a file, whatever it is written in. Old ones say nothing about it: in the middle
/// of Europe they are in Windows-1250, elsewhere in the Western letters.
pub fn decode(bytes: &[u8], central: bool) -> String {
    let wide = |from: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes[2..].as_chunks::<2>().0.iter().map(|c| from(*c)).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        [0xff, 0xfe, ..] => wide(u16::from_le_bytes),
        [0xfe, 0xff, ..] => wide(u16::from_be_bytes),
        _ => match std::str::from_utf8(bytes) {
            Ok(s) => s.into(),
            Err(_) => {
                let latin: String = bytes.iter().map(|&b| b as char).collect();
                if central {
                    crate::info::central(&latin)
                } else {
                    let western = |c: char| match c as usize {
                        n @ 0x80..=0x9f => WESTERN.chars().nth(n - 0x80).unwrap_or(c),
                        _ => c,
                    };
                    latin.chars().map(western).collect()
                }
            }
        },
    }
}

/// "1:02:03,500", "02:03.5" and "0:00:01.25" in seconds.
fn clock(text: &str) -> Option<f64> {
    let mut seconds = 0.0;
    let parts: Vec<&str> = text.trim().split(':').collect();
    if parts.len() > 3 || parts.iter().any(|p| p.is_empty()) {
        return None;
    }
    for p in &parts {
        let n: f64 = p.replace(',', ".").parse().ok()?;
        if !n.is_finite() || n < 0.0 {
            return None;
        }
        seconds = seconds * 60.0 + n;
    }
    (seconds < 1.0e7).then_some(seconds)
}

/// What is read on screen: without the marks for slanted letters, colours and places.
pub fn plain(text: &str) -> String {
    // Drawings of SubStation Alpha are numbers, not words.
    if let Some(i) = text.find("\\p")
        && text[i + 2..].starts_with(|c: char| ('1'..='9').contains(&c))
    {
        return String::new();
    }
    let text = text.replace("\\N", "\n").replace("\\n", "\n").replace("\\h", " ");
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(i) = rest.find(['{', '<']) {
        out.push_str(&rest[..i]);
        let (open, close) = if rest[i..].starts_with('{') {
            ('{', '}')
        } else {
            ('<', '>')
        };
        // A mark is short and in one line. Looking further would take long in a file made
        // of nothing but openings.
        let tail = &rest[i + 1..];
        let near = tail
            .char_indices()
            .find(|(j, c)| *j > 200 || *c == '\n')
            .map_or(tail.len(), |(j, _)| j);
        let inside = tail[..near].find(close).map(|j| &tail[..j]);
        // "a < b" is not a mark.
        let mark =
            inside.filter(|s| open == '{' || s.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '/'));
        match mark {
            Some(s) => rest = &rest[i + s.len() + 2..],
            None => {
                out.push(open);
                rest = &rest[i + 1..];
            }
        }
    }
    out.push_str(rest);
    let out = out
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    let lines: Vec<&str> = out
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(LINES)
        .collect();
    lines.join("\n").chars().take(LETTERS).collect()
}

/// A line as the reader of a video gives it: nine parts of SubStation Alpha, the last one is
/// the text and may have commas of its own.
pub fn dialogue(event: &str) -> String {
    event.splitn(9, ',').nth(8).map(plain).unwrap_or_default()
}

/// SubRip and WebVTT: a line with two times and an arrow, then text up to an empty line.
fn timed(text: &str) -> Vec<Cue> {
    let mut cues: Vec<Cue> = vec![];
    let mut open = false;
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        // The number of the next one, in a file that leaves out the empty line before it.
        let number = !line.is_empty() && line.trim().chars().all(|c| c.is_ascii_digit());
        if open && number && lines.peek().is_some_and(|n| n.contains("-->")) {
            continue;
        }
        if let Some((a, b)) = line.split_once("-->") {
            // WebVTT has the place of the line after the second time.
            let end = b.split_whitespace().next().unwrap_or("");
            open = false;
            if let (Some(start), Some(end)) = (clock(a), clock(end)) {
                cues.push(Cue {
                    start,
                    end,
                    text: String::new(),
                });
                open = true;
            }
        } else if line.trim().is_empty() {
            open = false;
        } else if open && let Some(c) = cues.last_mut() {
            if !c.text.is_empty() {
                c.text.push('\n');
            }
            c.text.push_str(line);
        }
        if cues.len() > MOST {
            break;
        }
    }
    cues
}

/// SubStation Alpha: "Dialogue:" lines in the order that the "Format:" line of the events gives.
fn styled(text: &str) -> Vec<Cue> {
    let (mut start, mut end, mut count) = (1, 2, 10);
    let mut events = false;
    let mut cues = vec![];
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            events = line.eq_ignore_ascii_case("[events]");
        } else if let Some(f) = line.strip_prefix("Format:").filter(|_| events) {
            let names: Vec<String> = f.split(',').map(|n| n.trim().to_lowercase()).collect();
            let at = |name: &str| names.iter().position(|n| n == name);
            if let (Some(s), Some(e), Some(t)) = (at("start"), at("end"), at("text"))
                && t + 1 == names.len()
            {
                (start, end, count) = (s, e, names.len());
            }
        } else if let Some(d) = line.strip_prefix("Dialogue:") {
            let parts: Vec<&str> = d.splitn(count, ',').collect();
            if parts.len() == count
                && let (Some(s), Some(e)) = (clock(parts[start]), clock(parts[end]))
            {
                cues.push(Cue {
                    start: s,
                    end: e,
                    text: parts[count - 1].into(),
                });
            }
        }
        if cues.len() > MOST {
            break;
        }
    }
    cues
}

/// MicroDVD: "{first picture}{last picture}text", lines of one text parted by "|". The speed
/// is that of the video unless the first line tells another.
fn counted(text: &str, mut speed: f64) -> Vec<Cue> {
    if !(speed.is_finite() && speed > 1.0) {
        speed = 24000.0 / 1001.0;
    }
    let mut cues = vec![];
    for line in text.lines() {
        let number = |s: &str| -> Option<(f64, usize)> {
            let s = s.strip_prefix('{')?;
            let i = s.find('}')?;
            let n = if s[..i].trim().is_empty() {
                -1.0
            } else {
                s[..i].trim().parse().ok()?
            };
            Some((n, i + 2))
        };
        let Some((a, i)) = number(line) else { continue };
        let Some((b, j)) = number(&line[i..]) else {
            continue;
        };
        let words = &line[i + j..];
        if cues.is_empty()
            && a == b
            && a <= 1.0
            && let Ok(s) = words.trim().replace(',', ".").parse::<f64>()
        {
            if s.is_finite() && s > 1.0 && s < 1000.0 {
                speed = s;
            }
            continue;
        }
        if a >= 0.0 {
            cues.push(Cue {
                start: a / speed,
                end: if b > a { b / speed } else { 0.0 },
                text: words.replace('|', "\n"),
            });
        }
        if cues.len() > MOST {
            break;
        }
    }
    cues
}

/// The lines of a file of the `kind` its name ends with, in the order of time. `speed` is
/// pictures in a second of the video. Nothing when it is not what its name says.
pub fn read(bytes: &[u8], kind: &str, speed: f64, central: bool) -> Vec<Cue> {
    let text = decode(bytes, central).replace("\r\n", "\n").replace('\r', "\n");
    let mut cues = match kind.to_lowercase().as_str() {
        "srt" | "vtt" => timed(&text),
        "ass" | "ssa" => styled(&text),
        "sub" => counted(&text, speed),
        _ => vec![],
    };
    for c in &mut cues {
        c.text = plain(&c.text);
    }
    cues.retain(|c| !c.text.is_empty());
    cues.sort_by(|a, b| a.start.total_cmp(&b.start));
    for i in 0..cues.len() {
        if cues[i].end <= cues[i].start {
            let next = cues.get(i + 1).map_or(f64::MAX, |n| n.start);
            cues[i].end = (cues[i].start + UNKNOWN).min(next.max(cues[i].start + 0.5));
        }
    }
    cues
}

/// What is on screen at `t`. Lines that overlap are all there, in the order they came.
pub fn at(cues: &[Cue], t: f64) -> Option<String> {
    let mut all = cues
        .iter()
        .filter(|c| c.start <= t && t < c.end && !c.text.is_empty())
        .map(|c| c.text.as_str());
    let first = all.next()?;
    let text = all.fold(String::from(first), |a, b| a + "\n" + b);
    Some(text.lines().take(LINES).collect::<Vec<_>>().join("\n"))
}

/// One choice of subtitles for a video.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    /// For the user: the name of the file, or the language and the title of a track inside.
    pub name: String,
    /// Two letters, empty when not known.
    pub language: String,
    /// A file next to the video, not a track inside it.
    pub file: bool,
    /// The video itself wants this track shown.
    pub marked: bool,
}

/// "cze", "cs-CZ" and "CS" are "cs". Empty for what is not a language.
pub fn language(code: &str) -> String {
    let code = code.to_lowercase();
    let code = code
        .split(|c: char| !c.is_ascii_alphabetic())
        .next()
        .unwrap_or("");
    const THREE: [(&str, &str); 34] = [
        ("cze", "cs"),
        ("ces", "cs"),
        ("slo", "sk"),
        ("slk", "sk"),
        ("eng", "en"),
        ("ger", "de"),
        ("deu", "de"),
        ("fre", "fr"),
        ("fra", "fr"),
        ("spa", "es"),
        ("ita", "it"),
        ("pol", "pl"),
        ("hun", "hu"),
        ("rus", "ru"),
        ("ukr", "uk"),
        ("por", "pt"),
        ("dut", "nl"),
        ("nld", "nl"),
        ("swe", "sv"),
        ("nor", "no"),
        ("dan", "da"),
        ("fin", "fi"),
        ("jpn", "ja"),
        ("chi", "zh"),
        ("zho", "zh"),
        ("kor", "ko"),
        ("tur", "tr"),
        ("gre", "el"),
        ("ell", "el"),
        ("rum", "ro"),
        ("ron", "ro"),
        ("hrv", "hr"),
        ("slv", "sl"),
        ("bul", "bg"),
    ];
    const NAMES: [(&str, &str); 10] = [
        ("czech", "cs"),
        ("cesky", "cs"),
        ("slovak", "sk"),
        ("english", "en"),
        ("german", "de"),
        ("french", "fr"),
        ("spanish", "es"),
        ("italian", "it"),
        ("polish", "pl"),
        ("russian", "ru"),
    ];
    match code.len() {
        2 => code.into(),
        3 => THREE.iter().find(|t| t.0 == code).map_or("", |t| t.1).into(),
        _ => NAMES.iter().find(|t| t.0 == code).map_or("", |t| t.1).into(),
    }
}

/// The track to begin with. A file next to the video was put there to be read, so it comes
/// before the tracks inside. Among equals the language decides, in the order the user reads
/// them, and then the mark of the video.
pub fn pick(tracks: &[Track], languages: &[String]) -> Option<usize> {
    let rank = |t: &Track| {
        let l = languages
            .iter()
            .position(|l| !t.language.is_empty() && language(l) == t.language);
        (!t.file, l.unwrap_or(languages.len()), !t.marked)
    };
    (0..tracks.len()).min_by_key(|&i| rank(&tracks[i]))
}

/// Files with subtitles for `video` among the `names` of its folder: "film.srt" and
/// "film.cs.srt" for "film.mkv". Each with its language, when the name tells.
pub fn beside(video: &Path, names: &[String]) -> Vec<(String, String)> {
    let Some(stem) = video.file_stem().map(|s| s.to_string_lossy().to_lowercase()) else {
        return vec![];
    };
    let mut found: Vec<(String, String)> = names
        .iter()
        .filter_map(|name| {
            let lower = name.to_lowercase();
            let (base, kind) = lower.rsplit_once('.')?;
            if !KINDS.contains(&kind) {
                return None;
            }
            let more = base.strip_prefix(stem.as_str())?;
            let label = match more.strip_prefix('.') {
                Some(l) => l,
                None if more.is_empty() => "",
                None => return None,
            };
            // What says who they are for, not the name of another video.
            const KNOWN: [&str; 6] = ["forced", "sdh", "cc", "hi", "full", "default"];
            let known = label.is_empty()
                || label
                    .split('.')
                    .all(|p| !language(p).is_empty() || KNOWN.contains(&p));
            known.then(|| (name.clone(), language(label)))
        })
        .collect();
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subrip_and_webvtt() {
        let srt = "\u{feff}1\r\n00:00:01,000 --> 00:00:03,500\r\n<i>Dobrý den.</i>\r\n- Ahoj!\r\n\r\n2\r\n00:01:00,000 --> 00:01:02,000\r\n{\\an8}Nahoře\r\n";
        let c = read(srt.as_bytes(), "srt", 25.0, false);
        assert_eq!(c.len(), 2);
        assert_eq!(
            (c[0].start, c[0].end, c[0].text.as_str()),
            (1.0, 3.5, "Dobrý den.\n- Ahoj!")
        );
        assert_eq!((c[1].start, c[1].text.as_str()), (60.0, "Nahoře"));
        let vtt = "WEBVTT\n\nNOTE a comment\n\nid\n00:01.000 --> 00:02.000 line:0 position:20%\n<v Roger>Hi &amp; <c.loud>bye</c>\n\n1:00:00.000 --> 1:00:01.000\nLate\n";
        let c = read(vtt.as_bytes(), "VTT", 25.0, false);
        assert_eq!(c.len(), 2);
        assert_eq!((c[0].start, c[0].end, c[0].text.as_str()), (1.0, 2.0, "Hi & bye"));
        assert_eq!(c[1].start, 3600.0);
        assert_eq!(at(&c, 1.5).as_deref(), Some("Hi & bye"));
        assert_eq!(at(&c, 2.0), None);
        assert!(read(b"\x00\x01\x02 not subtitles", "srt", 25.0, false).is_empty());
        // Written for a reader of marks stays what it says, however often it is looked at.
        let c = read(
            b"00:01.000 --> 00:02.000\nvector&lt;int&gt; &amp;lt;\n",
            "vtt",
            25.0,
            false,
        );
        assert_eq!(at(&c, 1.0).as_deref(), Some("vector<int> &lt;"));
        // No empty line before the number of the next one.
        let c = read(
            b"1\n00:00:01,000 --> 00:00:02,000\nHello\n2\n00:00:03,000 --> 00:00:04,000\n1984\n",
            "srt",
            25.0,
            false,
        );
        assert_eq!((c[0].text.as_str(), c[1].text.as_str()), ("Hello", "1984"));
        // Nothing but openings, as large as a file may be: at once, not for hours.
        let long = format!("00:01.000 --> 00:02.000\n{}\n", "<".repeat(2_000_000));
        assert_eq!(read(long.as_bytes(), "vtt", 25.0, false)[0].text.len(), LETTERS);
    }

    #[test]
    fn old_files_in_the_letters_of_central_europe() {
        // "Příliš" in Windows-1250.
        let bytes = b"1\n00:00:01,000 --> 00:00:02,000\nP\xf8\xedli\x9a\n";
        assert_eq!(read(bytes, "srt", 25.0, true)[0].text, "Příliš");
        assert_eq!(read(bytes, "srt", 25.0, false)[0].text, "P\u{f8}\u{ed}li\u{161}");
        let western = b"1\n00:00:01,000 --> 00:00:02,000\nDon\x92t go\x85\n";
        assert_eq!(
            read(western, "srt", 25.0, false)[0].text,
            "Don\u{2019}t go\u{2026}"
        );
        assert_eq!(WESTERN.chars().count(), 32);
        let wide: Vec<u8> = [0xff, 0xfe]
            .into_iter()
            .chain(
                "1\n00:00:01,000 --> 00:00:02,000\nŽluťoučký\n"
                    .encode_utf16()
                    .flat_map(u16::to_le_bytes),
            )
            .collect();
        assert_eq!(read(&wide, "srt", 25.0, true)[0].text, "Žluťoučký");
    }

    #[test]
    fn substation_alpha() {
        let ass = "[Script Info]\nTitle: x\n\n[V4+ Styles]\nFormat: Name, Fontname\nStyle: Default,Arial\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:05.00,0:00:07.50,Default,,0,0,0,,{\\i1}Ahoj, světe{\\i0}\\Ndruhý řádek\nDialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,{\\p1}m 0 0 l 10 10{\\p0}\nComment: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,no\n";
        let c = read(ass.as_bytes(), "ass", 25.0, false);
        assert_eq!(c.len(), 1);
        assert_eq!(
            (c[0].start, c[0].end, c[0].text.as_str()),
            (5.0, 7.5, "Ahoj, světe\ndruhý řádek")
        );
        assert_eq!(
            dialogue("12,0,Default,,0,0,0,,Yes, {\\b1}really{\\b0}\\Nso"),
            "Yes, really\nso"
        );
        assert_eq!(dialogue("too,short"), "");
    }

    #[test]
    fn microdvd_counts_pictures() {
        let c = read(
            b"{1}{1}25.000\n{25}{75}{y:i}Prvni|druhy\n{100}{}Bez konce\n{200}{250}Dalsi\n",
            "sub",
            30.0,
            false,
        );
        assert_eq!(c.len(), 3);
        assert_eq!(
            (c[0].start, c[0].end, c[0].text.as_str()),
            (1.0, 3.0, "Prvni\ndruhy")
        );
        assert_eq!((c[1].start, c[1].end), (4.0, 8.0));
        let c = read(b"{30}{60}x\n", "sub", 30.0, false);
        assert_eq!((c[0].start, c[0].end), (1.0, 2.0));
        // The other thing called .sub: pictures, with an .idx next to it.
        assert!(read(b"\x00\x00\x01\xba\x44\x00", "sub", 25.0, false).is_empty());
    }

    #[test]
    fn marks_are_not_read() {
        assert_eq!(plain("a < b and c > d"), "a < b and c > d");
        assert_eq!(plain("<font color=\"#fff\">x</font> {open"), "x {open");
        assert_eq!(plain("  one  \n\n two\\hthree "), "one\ntwo three");
        assert_eq!(plain("1\n2\n3\n4\n5\n6\n7\n8").lines().count(), LINES);
    }

    #[test]
    fn tracks_and_languages() {
        assert_eq!(language("cze"), "cs");
        assert_eq!(language("cs-CZ"), "cs");
        assert_eq!(language("EN.forced"), "en");
        assert_eq!(language("commentary"), "");
        assert_eq!(language("Czech"), "cs");
        let names: Vec<String> = [
            "Film.srt",
            "film.cs.srt",
            "film.en.forced.ass",
            "film2.srt",
            "film.txt",
            "other.srt",
            "film.mkv",
            "film.part2.srt",
            "Film.Extended.srt",
        ]
        .map(String::from)
        .into();
        let b = beside(Path::new("/x/Film.mkv"), &names);
        assert_eq!(
            b,
            [
                ("Film.srt".to_string(), String::new()),
                ("film.cs.srt".into(), "cs".into()),
                ("film.en.forced.ass".into(), "en".into())
            ]
        );
        let t = |language: &str, file, marked| Track {
            name: String::new(),
            language: language.into(),
            file,
            marked,
        };
        let reads: Vec<String> = vec!["en".into(), "cs-CZ".into()];
        assert_eq!(pick(&[], &reads), None);
        assert_eq!(
            pick(
                &[
                    t("de", false, false),
                    t("cs", false, false),
                    t("en", false, false)
                ],
                &reads
            ),
            Some(2)
        );
        assert_eq!(
            pick(&[t("en", false, false), t("", true, false)], &reads),
            Some(1)
        );
        assert_eq!(
            pick(&[t("de", false, false), t("fr", false, true)], &reads),
            Some(1)
        );
        assert_eq!(pick(&[t("", true, false), t("cs", true, false)], &reads), Some(1));
    }
}
