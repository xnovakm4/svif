//! Finds the short video that some phones save together with a photo.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub enum Motion {
    /// iPhone: a video of the same name next to the photo.
    Beside(PathBuf),
    /// Android: an MP4 inside the file of the photo.
    Inside { start: u64, len: u64 },
}

const EDGE: u64 = 256 << 10;

/// Reads only small parts unless there is a sign of a video. Not for the main thread.
pub fn find(photo: &Path) -> Option<Motion> {
    let ext = photo.extension()?.to_str()?.to_ascii_lowercase();
    let heif = matches!(ext.as_str(), "heic" | "heif" | "hif");
    if !heif && !matches!(ext.as_str(), "jpg" | "jpeg") {
        return None;
    }
    for e in ["mov", "MOV", "mp4", "MP4"] {
        let v = photo.with_extension(e);
        if crate::list::is_clip(&v) {
            return Some(Motion::Beside(v));
        }
    }
    let mut f = File::open(photo).ok()?;
    let size = f.metadata().ok()?.len();
    if heif && let Some((start, end)) = video_box(&mut f, size) {
        if starts_video(&mut f, start) {
            return cut(&mut f, start, end);
        }
        let all = part(&mut f, start, end - start)?;
        return cut(&mut f, start + embedded(&all)? as u64, end);
    }
    let head = part(&mut f, 0, EDGE.min(size))?;
    let tail = part(&mut f, size - 4.min(size), 4.min(size))?;
    let sign = [&b"MotionPhoto"[..], b"MicroVideo"]
        .iter()
        .any(|s| search(&head, s, 0).is_some());
    // Older Samsung phones only mark the end of the file.
    if !sign && tail != b"SEFT" {
        return None;
    }
    if let Some(start) = described(&head, size)
        && starts_video(&mut f, start)
    {
        return cut(&mut f, start, size);
    }
    let all = part(&mut f, 0, size)?;
    let start = embedded(&all)? as u64;
    cut(&mut f, start, size)
}

/// A photo with a video is not larger than this. More is not read into memory to look for one.
const WHOLE: u64 = 256 << 20;
/// A file has a few dozen boxes on top. One made of millions would keep the reader busy.
const BOXES: usize = 4096;

fn starts_video(f: &mut File, at: u64) -> bool {
    part(f, at, 8).is_some_and(|h| h.get(4..8) == Some(b"ftyp"))
}

/// The video without what follows it, phones add their own data to the end of the file.
fn cut(f: &mut File, start: u64, end: u64) -> Option<Motion> {
    let (mut at, mut boxes) = (start, 0);
    while let Some((kind, _, next)) = next_box(f, at, end)
        && kind.iter().all(|b| b.is_ascii_graphic() || *b == b' ')
        && boxes < BOXES
    {
        (at, boxes) = (next, boxes + 1);
    }
    let end = if at > start { at } else { end };
    Some(Motion::Inside {
        start,
        len: end - start,
    })
}

/// Start of the video by the description in the photo (XMP). The parts lie one after another
/// at the end of the file, and only their lengths are given.
fn described(head: &[u8], size: u64) -> Option<u64> {
    let text = String::from_utf8_lossy(head);
    let number = |s: &str, name: &str| -> Option<u64> {
        let s = &s[s.find(name)? + name.len()..];
        let s = s.trim_start_matches(['=', '"', '\'', '>', ' ']);
        s[..s.find(|c: char| !c.is_ascii_digit())?].parse().ok()
    };
    if let Some(i) = text.find("Semantic=\"MotionPhoto\"") {
        let first = text[..i].rfind('<')?;
        let list = &text[first..];
        let list = &list[..list.find("Directory>").unwrap_or(list.len())];
        let mut back = 0u64;
        for item in list.split('<').filter(|e| e.contains("Semantic=")) {
            let item = &item[..item.find('>').unwrap_or(item.len())];
            back = back
                .checked_add(number(item, ":Length")?)?
                .checked_add(number(item, ":Padding").unwrap_or(0))?;
        }
        return size.checked_sub(back);
    }
    size.checked_sub(number(&text, "MicroVideoOffset")?)
}

fn part(f: &mut File, at: u64, len: u64) -> Option<Vec<u8>> {
    if len > WHOLE {
        return None;
    }
    f.seek(SeekFrom::Start(at)).ok()?;
    let mut v = Vec::new();
    f.take(len).read_to_end(&mut v).ok()?;
    Some(v)
}

fn search(data: &[u8], what: &[u8], from: usize) -> Option<usize> {
    data.get(from..)?
        .windows(what.len())
        .position(|w| w == what)
        .map(|i| i + from)
}

/// MP4 and HEIF are rows of boxes. Kind of the one at `at`, where its content starts and where
/// the next one is.
fn next_box(f: &mut File, at: u64, size: u64) -> Option<([u8; 4], u64, u64)> {
    if at + 8 > size {
        return None;
    }
    let h = part(f, at, 16)?;
    let short = u32::from_be_bytes(h.get(..4)?.try_into().ok()?) as u64;
    let (len, header) = match short {
        0 => (size - at, 8),
        1 => (u64::from_be_bytes(h.get(8..16)?.try_into().ok()?), 16),
        n => (n, 8),
    };
    let end = at.checked_add(len).filter(|e| len >= header && *e <= size)?;
    Some((h.get(4..8)?.try_into().ok()?, at + header, end))
}

/// One of the boxes of a HEIF holds the video.
fn video_box(f: &mut File, size: u64) -> Option<(u64, u64)> {
    let mut at = 0;
    for _ in 0..BOXES {
        let (kind, start, end) = next_box(f, at, size)?;
        if &kind == b"mpvd" {
            return Some((start, end));
        }
        at = end;
    }
    None
}

/// Start of an MP4 that does not begin at the start of the file.
fn embedded(data: &[u8]) -> Option<usize> {
    // Samsung also saves a silent sample shorter than a second, in front of the real video.
    const REAL: &[u8] = b"MotionPhoto_Data";
    if let Some(i) = search(data, REAL, 0).map(|i| i + REAL.len())
        && data.get(i + 4..i + 8) == Some(b"ftyp")
    {
        return Some(i);
    }
    let mut from = 8;
    while let Some(i) = search(data, b"ftyp", from) {
        let size = u32::from_be_bytes(data[i - 4..i].try_into().ok()?);
        let brand = data.get(i + 4..i + 8)?;
        if (16..=256).contains(&size) && brand.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
            return Some(i - 4);
        }
        from = i + 4;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const MP4: &[u8] = b"\0\0\0\x18ftypmp42\0\0\0\0isommp42\0\0\0\x08mdat";

    fn write(name: &str, data: &[u8]) -> PathBuf {
        let d = std::env::temp_dir().join(format!("svif-motion-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join(name);
        std::fs::write(&p, data).unwrap();
        p
    }

    #[test]
    fn inside_a_jpeg() {
        let mut j = b"\xff\xd8 GCamera:MotionPhoto=\"1\" ftyp not this one".to_vec();
        j.resize(1000, 7);
        j.extend(MP4);
        let p = write("a.jpg", &j);
        assert_eq!(
            find(&p),
            Some(Motion::Inside {
                start: 1000,
                len: MP4.len() as u64
            })
        );
        // The silent sample of new Samsung phones comes first, and their data follow.
        let sample = [
            &[7u8; 500],
            &b"MotionPhoto_AutoPlay"[..],
            MP4,
            b"\0\0\x30\x0a\x10\0\0\0",
        ]
        .concat();
        let tail = b"\0\0\x61\x0c\x18\0\0\0more SEFT";
        let old = [&sample, &b"MotionPhoto_Data"[..], MP4, tail].concat();
        let start = (sample.len() + 16) as u64;
        let real = Some(Motion::Inside {
            start,
            len: MP4.len() as u64,
        });
        assert_eq!(find(&write("s23.jpg", &old)), real);
        // The description has the exact place, so the file is not searched.
        let rest = [&sample, MP4, tail].concat();
        let list = |n: usize| {
            format!(
                "GCamera:MotionPhoto=\"1\" <Container:Directory><Container:Item Item:Semantic=\"Primary\" \
                 Item:Padding=\"9\"/><Container:Item Item:Mime=\"video/mp4\" Item:Semantic=\"MotionPhoto\" \
                 Item:Length=\"{n:04}\" Item:Padding=\"0\"/></Container:Directory>"
            )
        };
        let xmp = list(MP4.len() + tail.len());
        let found = find(&write("s24.jpg", &[xmp.as_bytes(), &rest].concat()));
        assert_eq!(
            found,
            Some(Motion::Inside {
                start: (xmp.len() + sample.len()) as u64,
                len: MP4.len() as u64
            })
        );
        // Lengths that make no sense do not matter.
        for n in [3, 9999] {
            let j = [list(n).as_bytes(), &[7; 90], MP4].concat();
            let start = (j.len() - MP4.len()) as u64;
            assert!(
                matches!(find(&write("odd.jpg", &j)), Some(Motion::Inside { start: s, .. }) if s == start)
            );
        }
        let j = [&b"GCamera:MicroVideoOffset=\"32\" "[..], &[7; 90], MP4].concat();
        assert_eq!(MP4.len(), 32);
        assert!(matches!(
            find(&write("old.jpg", &j)),
            Some(Motion::Inside { len: 32, .. })
        ));
        // Without the sign nothing is searched.
        let p = write("b.jpg", &[&[7u8; 500], MP4].concat());
        assert_eq!(find(&p), None);
        let p = write("c.jpg", &[&[7u8; 500], MP4, b"SEFT"].concat());
        assert!(matches!(find(&p), Some(Motion::Inside { start: 500, .. })));
        for n in ["empty.jpg", "x.png"] {
            assert_eq!(find(&write(n, b"")), None);
        }
        assert_eq!(find(&write("cut.jpg", b"MotionPhoto ftyp")), None);
    }

    #[test]
    fn inside_a_heic() {
        let mut h = b"\0\0\0\x18ftypheic\0\0\0\0mif1heic".to_vec();
        h.extend((8 + MP4.len() as u32).to_be_bytes());
        h.extend(b"mpvd");
        h.extend(MP4);
        assert_eq!(
            find(&write("a.heic", &h)),
            Some(Motion::Inside {
                start: 32,
                len: MP4.len() as u64
            })
        );
        // The photo itself also starts with ftyp.
        assert_eq!(find(&write("b.heic", &h[..24])), None);
        assert_eq!(find(&write("c.heic", b"\0\0\0\x02ftypheic\0\0\0\0mif1")), None);
    }

    #[test]
    fn beside() {
        let p = write("live.HEIC", b"x");
        std::fs::write(p.with_file_name("live.mov"), b"x").unwrap();
        assert!(matches!(find(&p), Some(Motion::Beside(_))));
    }
}
