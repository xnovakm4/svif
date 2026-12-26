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
        if v.is_file() {
            return Some(Motion::Beside(v));
        }
    }
    let mut f = File::open(photo).ok()?;
    let size = f.metadata().ok()?.len();
    if heif && let Some(m) = video_box(&mut f, size) {
        return Some(m);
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
    let all = part(&mut f, 0, size)?;
    let start = embedded(&all)? as u64;
    Some(Motion::Inside {
        start,
        len: size - start,
    })
}

fn part(f: &mut File, at: u64, len: u64) -> Option<Vec<u8>> {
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

/// HEIF is a row of boxes, one of them holds the video.
fn video_box(f: &mut File, size: u64) -> Option<Motion> {
    let mut at = 0;
    while at + 16 <= size {
        let h = part(f, at, 16)?;
        let short = u32::from_be_bytes(h[..4].try_into().ok()?) as u64;
        let (len, header) = match short {
            0 => (size - at, 8),
            1 => (u64::from_be_bytes(h[8..16].try_into().ok()?), 16),
            n => (n, 8),
        };
        let end = at.checked_add(len).filter(|e| len >= header && *e <= size)?;
        if &h[4..8] == b"mpvd" {
            return Some(Motion::Inside {
                start: at + header,
                len: end - at - header,
            });
        }
        at = end;
    }
    None
}

/// Start of an MP4 that does not begin at the start of the file.
fn embedded(data: &[u8]) -> Option<usize> {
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
