//! The folder being browsed: its files, the current position and the travel direction.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Identifies one version of one file. A file that changes on disk gets a new id.
pub type FileId = u64;

/// Implemented by the platform so that the order matches its file manager.
pub trait NameOrder {
    fn compare(&self, a: &str, b: &str) -> Ordering;
    /// Whether a search for `what` finds this name.
    fn contains(&self, name: &str, what: &str) -> bool {
        name.to_lowercase().contains(&what.to_lowercase())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundFile {
    pub path: PathBuf,
    pub modified: Option<SystemTime>,
    pub size: u64,
    /// The number of the file on its disk, zero is unknown. It stays when the file is renamed,
    /// but some disks give out new ones, so a difference alone does not mean another file.
    pub inode: u64,
}

impl FoundFile {
    pub fn new(path: PathBuf, m: Option<&std::fs::Metadata>) -> FoundFile {
        use std::os::unix::fs::MetadataExt;
        FoundFile {
            path,
            modified: m.and_then(|m| m.modified().ok()),
            size: m.map_or(0, |m| m.len()),
            inode: m.map_or(0, |m| m.ino()),
        }
    }

    /// Asks the disk. Links are followed.
    pub fn read(path: &Path) -> FoundFile {
        FoundFile::new(path.to_path_buf(), std::fs::metadata(path).ok().as_ref())
    }

    /// Nothing was written to it, as far as can be seen without its number.
    pub fn same_version(&self, o: &FoundFile) -> bool {
        (&self.path, self.modified, self.size) == (&o.path, o.modified, o.size)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: FileId,
    pub file: FoundFile,
}

impl Entry {
    pub fn path(&self) -> &Path {
        &self.file.path
    }
    pub fn name(&self) -> String {
        file_name(&self.file.path)
    }
}

pub fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

const PICTURES: &[&str] = &[
    "jpg", "jpeg", "jpe", "jfif", "png", "heic", "heics", "heif", "hif", "avif", "tif", "tiff", "webp",
    "gif", "bmp", "jxl", "jp2", "j2k", "mpo", "psd", "tga", "ico", "icns", "exr", "hdr",
];
const RAW: &[&str] = &[
    "dng", "cr2", "cr3", "crw", "nef", "nrw", "arw", "srf", "sr2", "raf", "orf", "rw2", "pef", "srw", "raw",
    "rwl", "3fr", "fff", "iiq", "erf", "mrw", "dcr", "mos",
];
const DRAWINGS: &[&str] = &["svg", "svgz", "pdf", "ai"];
/// Not "ts": most files with that name are programs.
const VIDEOS: &[&str] = &[
    "mp4", "m4v", "mov", "mkv", "webm", "avi", "wmv", "asf", "flv", "f4v", "mpg", "mpeg", "mpe", "vob",
    "mts", "m2ts", "m2t", "3gp", "3g2", "ogv", "rm", "rmvb", "mxf", "divx", "dv", "wtv",
];
/// Listened to. Not "mp4" and "webm", which are videos first.
const SOUNDS: &[&str] = &[
    "mp3", "m4a", "m4b", "aac", "flac", "wav", "aif", "aiff", "aifc", "ogg", "oga", "opus", "wma", "mka",
];
/// A photo with one of these and a video of the same name next to it are one moving photo, as
/// `motion::find` says.
const MOVING: (&[&str], &[&str]) = (
    &["heic", "heif", "hif", "jpg", "jpeg"],
    &["mov", "MOV", "mp4", "MP4"],
);

/// What the browser shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    All,
    Pictures,
    Raw,
    Drawings,
    Videos,
    Sounds,
    /// Everything that can be opened, sounds among photos too.
    Supported,
}

impl Kind {
    /// Sounds are only among the sounds: who looks at photos does not want to page through
    /// the music that lies next to them.
    pub fn fits(self, p: &Path) -> bool {
        let list = match self {
            Kind::All => return !is_sound(p),
            Kind::Supported => return true,
            Kind::Sounds => SOUNDS,
            Kind::Pictures => PICTURES,
            Kind::Raw => RAW,
            Kind::Drawings => DRAWINGS,
            Kind::Videos => VIDEOS,
        };
        list.contains(&&*extension(p))
    }

    /// The choice in which this file is seen, for one that the present choice hides.
    pub fn showing(p: &Path) -> Kind {
        if is_sound(p) { Kind::Sounds } else { Kind::All }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortBy {
    #[default]
    Name,
    /// When the file was changed.
    Date,
    Size,
    Type,
}

/// How the folder is shown. The same order is used for browsing one by one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Arrangement {
    pub by: SortBy,
    pub descending: bool,
    pub kind: Kind,
    pub search: String,
    /// Sounds are seen with everything else: files that were opened together, not a folder.
    pub sounds_too: bool,
}

impl Arrangement {
    pub fn is_partial(&self) -> bool {
        !matches!(self.kind, Kind::All | Kind::Supported) || !self.search.trim().is_empty()
    }

    /// Every word has to be somewhere in the name.
    pub fn finds(&self, name: &str, order: &dyn NameOrder) -> bool {
        self.search.split_whitespace().all(|w| order.contains(name, w))
    }

    /// `files` come in the order of names, which also decides between equal ones.
    pub fn files(&self, files: &[FoundFile], order: &dyn NameOrder) -> Vec<FoundFile> {
        let mut v: Vec<FoundFile> = files
            .iter()
            .filter(|f| {
                let fits = self.kind.fits(&f.path) || (self.sounds_too && self.kind == Kind::All);
                fits && self.finds(&file_name(&f.path), order)
            })
            .cloned()
            .collect();
        match self.by {
            SortBy::Name => {}
            SortBy::Date => v.sort_by_key(|f| f.modified),
            SortBy::Size => v.sort_by_key(|f| f.size),
            SortBy::Type => v.sort_by_cached_key(|f| extension(&f.path)),
        }
        if self.descending {
            v.reverse();
        }
        v
    }

    /// Folders have no size or type, there they stay in the order of names.
    pub fn folders(&self, folders: &[FoundFolder], order: &dyn NameOrder) -> Vec<FoundFolder> {
        let found = folders.iter().filter(|f| self.finds(&f.name, order));
        let mut v: Vec<FoundFolder> = found.cloned().collect();
        if self.by == SortBy::Date {
            v.sort_by_key(|f| f.modified);
        }
        if self.descending && matches!(self.by, SortBy::Name | SortBy::Date) {
            v.reverse();
        }
        v
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundFolder {
    pub path: PathBuf,
    /// As the system shows it, which may be translated.
    pub name: String,
    pub modified: Option<SystemTime>,
}

fn extension(p: &Path) -> String {
    p.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// The video of a moving photo: a photo of the same name lies next to it.
pub fn is_companion(p: &Path) -> bool {
    let ext = p.extension().and_then(|e| e.to_str());
    ext.is_some_and(|e| MOVING.1.contains(&e))
        && MOVING
            .0
            .iter()
            .any(|e| p.with_extension(e).is_file() || p.with_extension(e.to_uppercase()).is_file())
        && is_clip(p)
}

/// What Finder does not show is not listed either, unless it was opened by itself.
pub fn is_unseen(p: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        const HIDDEN: u32 = 0x8000;
        std::fs::symlink_metadata(p).is_ok_and(|m| m.st_flags() & HIDDEN != 0)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = p;
        false
    }
}

/// The video of a moving photo takes a few seconds. A whole film that only shares its name with
/// a picture, like a downloaded video with its poster, is a file of its own.
pub fn is_clip(p: &Path) -> bool {
    const LONGEST: u64 = 64 << 20;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() <= LONGEST)
}

/// Leaves out the videos of moving photos, as a listing of the folder does.
pub fn without_companions(files: &mut Vec<PathBuf>) {
    let photos: std::collections::HashSet<PathBuf> = files
        .iter()
        .filter(|p| MOVING.0.contains(&&*extension(p)))
        .map(|p| p.with_extension(""))
        .collect();
    files.retain(|p| {
        let ext = p.extension().and_then(|e| e.to_str());
        !(ext.is_some_and(|e| MOVING.1.contains(&e)) && photos.contains(&p.with_extension("")) && is_clip(p))
    });
}

pub fn is_image(p: &Path) -> bool {
    let hidden = p.file_name().is_none_or(|n| n.to_string_lossy().starts_with('.'));
    !hidden
        && p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            let mut all = PICTURES.iter().chain(RAW).chain(DRAWINGS).chain(VIDEOS);
            all.any(|x| x.eq_ignore_ascii_case(e))
        })
}

/// What a folder lists: pictures, videos and sounds. Sounds are seen only when asked for.
pub fn is_listed(p: &Path) -> bool {
    is_image(p)
        || (is_sound(p)
            && p.file_name()
                .is_some_and(|n| !n.to_string_lossy().starts_with('.')))
}

/// Played, not only looked at.
pub fn is_video(p: &Path) -> bool {
    VIDEOS.contains(&&*extension(p))
}

/// A file with sound only: music or a recording.
pub fn is_sound(p: &Path) -> bool {
    SOUNDS.contains(&&*extension(p))
}

/// A video or a sound: it has a length and no pixels to change.
pub fn is_played(p: &Path) -> bool {
    is_video(p) || is_sound(p)
}

pub struct Listing {
    pub files: Vec<FoundFile>,
    /// Where the file the user asked for ended up.
    pub opened: Option<usize>,
}

/// Reads the images of a folder. Runs off the main thread.
///
/// `opened` is listed whatever its name is. It is found by its inode, because the system may
/// hand over accents in another Unicode form than the folder stores. Paths in the result are
/// always spelled the way the folder spells them.
pub fn read_folder(dir: &Path, order: &dyn NameOrder, opened: Option<&Path>) -> std::io::Result<Listing> {
    use std::os::unix::fs::{DirEntryExt, MetadataExt};
    let entries: Vec<_> = std::fs::read_dir(dir)?.flatten().collect();
    let wanted = opened.and_then(|p| {
        if let Some(e) = entries.iter().find(|e| e.path() == p) {
            return Some(e.path());
        }
        let ino = std::fs::symlink_metadata(p).ok()?.ino();
        entries.iter().find(|e| e.ino() == ino).map(|e| e.path())
    });
    // The video of a moving photo is played from the photo, it is not one more file.
    let photos: std::collections::HashSet<PathBuf> = entries
        .iter()
        .map(|e| e.path())
        .filter(|p| MOVING.0.contains(&&*extension(p)))
        .map(|p| p.with_extension(""))
        .collect();
    let belongs = |p: &Path| {
        let ext = p.extension().and_then(|e| e.to_str());
        ext.is_some_and(|e| MOVING.1.contains(&e)) && photos.contains(&p.with_extension("")) && is_clip(p)
    };
    let mut v: Vec<(String, FoundFile)> = Vec::new();
    for e in entries {
        let path = e.path();
        if (!is_listed(&path) || belongs(&path) || is_unseen(&path)) && wanted.as_deref() != Some(&path) {
            continue;
        }
        // Follows symbolic links, unlike DirEntry::metadata.
        let Ok(m) = std::fs::metadata(&path) else { continue };
        if m.is_file() {
            v.push((file_name(&path), FoundFile::new(path, Some(&m))));
        }
    }
    // Plain name order first, so that the result does not depend on the file system.
    v.sort_by(|a, b| a.0.cmp(&b.0));
    let files: Vec<FoundFile> = merge_sort(v, &|a, b| order.compare(&a.0, &b.0))
        .into_iter()
        .map(|x| x.1)
        .collect();
    let opened = wanted.and_then(|w| files.iter().position(|f| f.path == w));
    Ok(Listing { files, opened })
}

/// The Finder order is not a total order ("ß-" < "ßa" < "ssA2", yet not "ß-" < "ssA2") and
/// the standard sort may panic on such input. A merge sort never does.
pub fn merge_sort<T>(mut a: Vec<T>, cmp: &dyn Fn(&T, &T) -> Ordering) -> Vec<T> {
    if a.len() < 2 {
        return a;
    }
    let b = a.split_off(a.len() / 2);
    let mut out = Vec::with_capacity(a.len() + b.len());
    let mut a = merge_sort(a, cmp).into_iter().peekable();
    let mut b = merge_sort(b, cmp).into_iter().peekable();
    while let (Some(x), Some(y)) = (a.peek(), b.peek()) {
        out.extend(if cmp(y, x) == Ordering::Less {
            b.next()
        } else {
            a.next()
        });
    }
    out.extend(a);
    out.extend(b);
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Forward,
    Backward,
}

#[derive(Clone, Debug)]
pub struct FileList {
    entries: Vec<Entry>,
    current: usize,
    direction: Direction,
    next_id: FileId,
    /// Files that are filtered out now. They keep their ids, so nothing is decoded again.
    away: HashMap<PathBuf, Entry>,
}

impl Default for FileList {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            current: 0,
            direction: Direction::Forward,
            next_id: 1,
            away: HashMap::new(),
        }
    }
}

impl FileList {
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    pub fn index(&self) -> usize {
        self.current
    }
    pub fn direction(&self) -> Direction {
        self.direction
    }
    pub fn current(&self) -> Option<&Entry> {
        self.entries.get(self.current)
    }
    pub fn position(&self, id: FileId) -> Option<usize> {
        self.entries.iter().position(|e| e.id == id)
    }

    /// Starts over with other files.
    pub fn reset(&mut self, files: Vec<FoundFile>, current: usize) {
        self.entries.clear();
        self.away.clear();
        self.direction = Direction::Forward;
        self.current = 0;
        self.update(files);
        self.current = current.min(self.entries.len().saturating_sub(1));
    }

    pub fn select_path(&mut self, p: &Path) -> bool {
        match self.entries.iter().position(|e| e.file.path == p) {
            Some(i) => {
                self.current = i;
                true
            }
            None => false,
        }
    }

    /// The first listing of the folder, while the opened file may already be on screen. That
    /// file keeps its id even when the folder spells its name in another way.
    pub fn adopt(&mut self, files: Vec<FoundFile>, opened: Option<usize>) {
        if let (Some(f), Some(e)) = (
            opened.and_then(|i| files.get(i)),
            self.entries.get_mut(self.current),
        ) {
            e.file.path = f.path.clone();
        }
        self.update(files);
        if let Some(i) = opened {
            self.current = i.min(self.entries.len().saturating_sub(1));
        }
    }

    /// A new listing of the same folder. Unchanged files keep their id. When the current file
    /// is gone, the one that took its place becomes current.
    pub fn update(&mut self, files: Vec<FoundFile>) {
        let old = std::mem::take(&mut self.entries);
        let old_current = self.current;
        let known: HashMap<&Path, (usize, &Entry)> =
            old.iter().enumerate().map(|(i, e)| (e.path(), (i, e))).collect();
        // Photos of the same size and time may have exchanged their names.
        let at = |v: Vec<&FoundFile>| -> HashMap<u64, FoundFile> {
            let v = v.into_iter().filter(|f| f.inode != 0);
            v.map(|f| (f.inode, f.clone())).collect()
        };
        let before = at(old.iter().map(|e| &e.file).collect());
        let after = at(files.iter().collect());
        let elsewhere = |m: &HashMap<u64, FoundFile>, n: u64, f: &FoundFile| {
            m.get(&n)
                .is_some_and(|q| q.path != f.path && (q.size, q.modified) == (f.size, f.modified))
        };
        let same = |e: &Entry, f: &FoundFile| {
            let numbers = e.file.inode != f.inode && e.file.inode != 0 && f.inode != 0;
            e.file.same_version(f)
                && !(numbers && (elsewhere(&after, e.file.inode, f) || elsewhere(&before, f.inode, f)))
        };
        let mut place: HashMap<usize, usize> = HashMap::new();
        for (i, f) in files.into_iter().enumerate() {
            let id = match known.get(f.path.as_path()) {
                Some((j, e)) => {
                    place.insert(*j, i);
                    same(e, &f).then_some(e.id)
                }
                None => self.away.remove(&f.path).filter(|e| same(e, &f)).map(|e| e.id),
            };
            let id = id.unwrap_or_else(|| {
                self.next_id += 1;
                self.next_id
            });
            self.entries.push(Entry { id, file: f });
        }
        // The current file, else the nearest later survivor, else the nearest earlier one.
        let survivor = (old_current..old.len())
            .find_map(|j| place.get(&j))
            .or_else(|| (0..old_current.min(old.len())).rev().find_map(|j| place.get(&j)));
        self.current = survivor.copied().unwrap_or(0);
        // The current file under another name is still the one the user looks at.
        let renamed = old
            .get(old_current)
            .filter(|_| !place.contains_key(&old_current))
            .and_then(|e| {
                let f = &e.file;
                let is_it = |n: &&Entry| {
                    f.inode != 0
                        && n.file.inode == f.inode
                        && (n.file.size, n.file.modified) == (f.size, f.modified)
                        && !known.contains_key(n.path())
                };
                self.entries.iter().position(|n| is_it(&n)).map(|i| (i, e.id))
            });
        if let Some((i, id)) = renamed {
            self.entries[i].id = id;
            self.current = i;
        }
        for (j, e) in old.into_iter().enumerate() {
            // Not the renamed one: its number must not come back with the old name.
            if !place.contains_key(&j) && !(renamed.is_some() && j == old_current) {
                self.away.insert(e.file.path.clone(), e);
            }
        }
    }

    pub fn remove(&mut self, id: FileId) -> Option<Entry> {
        let i = self.position(id)?;
        let e = self.entries.remove(i);
        if i < self.current || self.current >= self.entries.len() {
            self.current = self.current.saturating_sub(1);
        }
        Some(e)
    }

    pub fn select(&mut self, i: usize) -> bool {
        if i >= self.entries.len() || i == self.current {
            return false;
        }
        // From either end there is only one way to go.
        self.direction = if i == 0 || (i > self.current && i + 1 < self.entries.len()) {
            Direction::Forward
        } else {
            Direction::Backward
        };
        self.current = i;
        true
    }

    /// Moves by one. A fresh key press goes around the ends, a held key stops there.
    pub fn step(&mut self, forward: bool, wrap: bool) -> bool {
        let n = self.entries.len();
        if n < 2 {
            return false;
        }
        let next = match (forward, self.current) {
            (true, c) if c + 1 < n => c + 1,
            (true, _) if wrap => 0,
            (false, c) if c > 0 => c - 1,
            (false, _) if wrap => n - 1,
            _ => return false,
        };
        self.current = next;
        self.direction = if forward {
            Direction::Forward
        } else {
            Direction::Backward
        };
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(names: &[&str]) -> Vec<FoundFile> {
        names
            .iter()
            .map(|n| FoundFile {
                path: PathBuf::from(format!("/a/{n}")),
                modified: None,
                size: 1,
                inode: 0,
            })
            .collect()
    }
    fn list(names: &[&str], cur: &str) -> FileList {
        let mut l = FileList::default();
        l.reset(files(names), names.iter().position(|n| *n == cur).unwrap());
        l
    }

    #[test]
    fn adopting_a_listing_keeps_the_opened_file() {
        let mut l = list(&["Pla\u{301}z\u{30c}.jpg"], "Pla\u{301}z\u{30c}.jpg");
        let id = l.current().unwrap().id;
        l.adopt(files(&["a.jpg", "Pl\u{e1}\u{17e}.jpg", "z.jpg"]), Some(1));
        assert_eq!((l.index(), l.current().unwrap().id, l.len()), (1, id, 3));
        // A folder was opened: nothing was shown yet.
        let mut l = FileList::default();
        l.adopt(files(&["a.jpg", "b.jpg"]), None);
        assert_eq!((l.index(), l.len()), (0, 2));
    }

    #[test]
    fn filter() {
        for ok in ["a.JPG", "x/b.heic", "c.Cr3"] {
            assert!(is_image(Path::new(ok)), "{ok}");
        }
        for (name, listed) in [
            ("d.MP3", true),
            ("e.flac", true),
            (".e.flac", false),
            ("a.jpg", true),
        ] {
            let p = Path::new(name);
            assert_eq!((is_listed(p), is_image(p)), (listed, name == "a.jpg"), "{name}");
        }
        for no in ["a.txt", ".hidden.jpg", "jpg", "a.jpg.part", "._a.jpg"] {
            assert!(!is_image(Path::new(no)), "{no}");
        }
    }

    struct Plain;
    impl NameOrder for Plain {
        fn compare(&self, a: &str, b: &str) -> Ordering {
            a.to_lowercase().cmp(&b.to_lowercase())
        }
    }

    #[test]
    fn folder_listing_finds_the_opened_file() {
        let dir = std::env::temp_dir().join(format!("svif-list-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub.jpg")).unwrap();
        for n in [
            "b.jpg",
            "Pl\u{e1}\u{17e}.jpg",
            "a.PNG",
            "note.txt",
            ".skryt\u{fd}.jpg",
            "bez p\u{159}\u{ed}pony",
        ] {
            std::fs::write(dir.join(n), n).unwrap();
        }
        let l = read_folder(&dir, &Plain, None).unwrap();
        assert_eq!(l.files.len(), 3);
        assert_eq!(l.opened, None);
        // The same name with decomposed accents.
        let nfd = dir.join("Pla\u{301}z\u{30c}.jpg");
        let l = read_folder(&dir, &Plain, Some(&nfd)).unwrap();
        assert_eq!(l.files.len(), 3);
        assert_eq!(l.opened, Some(2));
        for n in [".skryt\u{fd}.jpg", "bez p\u{159}\u{ed}pony"] {
            let l = read_folder(&dir, &Plain, Some(&dir.join(n))).unwrap();
            assert_eq!(
                (
                    l.files.len(),
                    file_name(&l.files[l.opened.unwrap()].path).as_str()
                ),
                (4, n)
            );
        }
        assert!(read_folder(&dir.join("nic"), &Plain, None).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn merge_sort_survives_a_cyclic_order() {
        let v: Vec<u32> = (0..999).map(|i| i * 7919 % 1000).collect();
        let s = merge_sort(v.clone(), &|a, b| a.cmp(b));
        assert!(s.is_sorted());
        // Rock, paper, scissors.
        let c = merge_sort(v, &|a, b| {
            [Ordering::Equal, Ordering::Less, Ordering::Greater][((b + 3 - a % 3) % 3) as usize]
        });
        assert_eq!(c.len(), 999);
    }

    #[test]
    fn stepping_and_ends() {
        let mut l = list(&["1", "2", "3"], "2");
        assert!(l.step(true, false));
        assert!(!l.step(true, false));
        assert!(l.step(true, true));
        assert_eq!(l.index(), 0);
        assert!(l.step(false, true));
        assert_eq!((l.index(), l.direction()), (2, Direction::Backward));
        assert!(!list(&["1"], "1").step(true, true));
    }

    #[test]
    fn listing_arrives_after_first_image() {
        let mut l = list(&["2"], "2");
        let id = l.current().unwrap().id;
        l.update(files(&["1", "2", "3"]));
        assert_eq!((l.index(), l.current().unwrap().id), (1, id));
    }

    #[test]
    fn removed_current_moves_to_neighbour() {
        let mut l = list(&["1", "2", "3", "4"], "3");
        l.update(files(&["1", "2", "4"]));
        assert_eq!(l.current().unwrap().name(), "4");
        l.update(files(&["1", "2"]));
        assert_eq!(l.current().unwrap().name(), "2");
        l.update(vec![]);
        assert!(l.current().is_none());
        l.update(files(&["9"]));
        assert_eq!(l.current().unwrap().name(), "9");
    }

    #[test]
    fn changed_file_gets_new_id() {
        let mut l = list(&["1", "2"], "1");
        let ids: Vec<_> = l.entries().iter().map(|e| e.id).collect();
        let mut f = files(&["1", "2"]);
        f[0].size = 2;
        l.update(f);
        assert_ne!(l.entries()[0].id, ids[0]);
        assert_eq!(l.entries()[1].id, ids[1]);
        assert_eq!(l.index(), 0);
    }

    #[test]
    fn remove_by_id() {
        let mut l = list(&["1", "2", "3"], "3");
        let last = l.current().unwrap().id;
        l.remove(last);
        assert_eq!(l.current().unwrap().name(), "2");
        let first = l.entries()[0].id;
        l.remove(first);
        assert_eq!(l.current().unwrap().name(), "2");
    }

    fn file(name: &str, day: u64, size: u64) -> FoundFile {
        FoundFile {
            path: PathBuf::from("/f").join(name),
            modified: Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(day * 86400)),
            size,
            inode: 0,
        }
    }

    #[test]
    fn current_file_is_followed_to_its_new_name() {
        let numbered = |name: &str, inode: u64| FoundFile {
            inode,
            ..file(name, inode, 10 * inode)
        };
        let mut l = FileList::default();
        l.update(vec![
            numbered("a.jpg", 1),
            numbered("b.jpg", 2),
            numbered("c.jpg", 3),
        ]);
        l.select(1);
        let id = l.current().unwrap().id;
        l.update(vec![
            numbered("a.jpg", 1),
            numbered("c.jpg", 3),
            numbered("z.jpg", 2),
        ]);
        let now = l.current().unwrap();
        assert_eq!((now.path(), now.id), (Path::new("/f/z.jpg"), id));
        // The old name coming back is another file.
        l.update(vec![
            numbered("a.jpg", 1),
            numbered("b.jpg", 9),
            numbered("z.jpg", 2),
        ]);
        let ids: std::collections::HashSet<FileId> = l.entries().iter().map(|e| e.id).collect();
        assert_eq!(ids.len(), 3);
    }

    #[test]
    fn arranging_files() {
        let all = [
            file("a.png", 3, 10),
            file("b.JPG", 1, 30),
            file("c.nef", 2, 20),
            file("d b.svg", 2, 5),
        ];
        let names = |a: Arrangement| -> String {
            let v = a.files(&all, &Plain);
            v.iter().map(|f| file_name(&f.path)[..1].to_string()).collect()
        };
        let by = |by, descending| Arrangement {
            by,
            descending,
            ..Default::default()
        };
        assert_eq!(names(by(SortBy::Name, false)), "abcd");
        assert_eq!(names(by(SortBy::Name, true)), "dcba");
        assert_eq!(names(by(SortBy::Date, false)), "bcda");
        assert_eq!(names(by(SortBy::Size, true)), "bcad");
        assert_eq!(names(by(SortBy::Type, false)), "bcad");
        let only = |kind, search: &str| Arrangement {
            kind,
            search: search.into(),
            ..Default::default()
        };
        assert_eq!(names(only(Kind::Pictures, "")), "ab");
        assert_eq!(names(only(Kind::Raw, "")), "c");
        assert_eq!(names(only(Kind::Drawings, "")), "d");
        assert_eq!(names(only(Kind::Videos, "")), "");
        // Sounds are listed, and seen only when asked for.
        let song = [file("e.mp3", 5, 5)];
        let seen = |kind| only(kind, "").files(&song, &Plain).len();
        assert_eq!(
            (seen(Kind::All), seen(Kind::Sounds), seen(Kind::Pictures)),
            (0, 1, 0)
        );
        assert_eq!(seen(Kind::Supported), 1);
        assert!(!only(Kind::Supported, "").is_partial());
        let together = |kind| Arrangement {
            kind,
            sounds_too: true,
            ..Default::default()
        };
        let seen = |kind| together(kind).files(&song, &Plain).len();
        assert_eq!(
            (seen(Kind::All), seen(Kind::Sounds), seen(Kind::Pictures)),
            (1, 1, 0)
        );
        let p = Path::new("x/e.MP3");
        assert!(is_sound(p) && is_played(p) && !is_video(p) && Kind::showing(p) == Kind::Sounds);
        assert!(Kind::showing(Path::new("a.jpg")) == Kind::All && Kind::All.fits(Path::new("a.xyz")));
        assert_eq!(names(only(Kind::All, "B")), "bd");
        assert_eq!(names(only(Kind::All, " svg  D ")), "d");
        assert_eq!(names(only(Kind::Raw, "b")), "");
        assert!(!only(Kind::All, "  ").is_partial() && only(Kind::Raw, "").is_partial());
    }

    #[test]
    fn exchanged_names_are_noticed() {
        let f = |name: &str, inode| FoundFile {
            inode,
            ..file(name, 1, 1)
        };
        let ids = |l: &FileList| l.entries().iter().map(|e| e.id).collect::<Vec<_>>();
        let mut l = FileList::default();
        l.reset(vec![f("a.jpg", 1), f("b.jpg", 2), f("c.jpg", 3)], 0);
        let first = ids(&l);
        // Numbers given out again by the disk, or a file put back from a backup.
        l.update(vec![f("a.jpg", 11), f("b.jpg", 12), f("c.jpg", 0)]);
        assert_eq!(ids(&l), first);
        l.update(vec![f("a.jpg", 12), f("b.jpg", 11), f("c.jpg", 3)]);
        let second = ids(&l);
        assert!(second[0] != first[0] && second[1] != first[1] && second[2] == first[2]);
        // The same numbers for photos that are quite different.
        let mut n = FileList::default();
        let other = |inode| FoundFile {
            size: 9,
            ..f("b.jpg", inode)
        };
        n.reset(vec![f("a.jpg", 1), other(2)], 0);
        let kept = ids(&n);
        n.update(vec![f("a.jpg", 2), other(1)]);
        assert_eq!(ids(&n), kept);
        // Another file came under the name of one that was renamed.
        l.update(vec![f("a.jpg", 20), f("b.jpg", 11), f("d.jpg", 12)]);
        assert!(ids(&l)[0] != second[0] && ids(&l)[1] == second[1]);
    }

    #[test]
    fn arranging_folders() {
        let f = |name: &str, day| FoundFolder {
            path: PathBuf::from("/f").join(name),
            name: name.into(),
            modified: file(name, day, 0).modified,
        };
        let all = [f("a", 2), f("b", 1), f("c", 3)];
        let names = |by, descending, search: &str| -> String {
            let a = Arrangement {
                by,
                descending,
                kind: Kind::Raw,
                search: search.into(),
                sounds_too: false,
            };
            a.folders(&all, &Plain).into_iter().map(|f| f.name).collect()
        };
        assert_eq!(names(SortBy::Name, true, ""), "cba");
        assert_eq!(names(SortBy::Date, false, ""), "bac");
        assert_eq!(names(SortBy::Size, true, ""), "abc");
        assert_eq!(names(SortBy::Name, false, "B"), "b");
    }

    #[test]
    fn filtered_files_come_back_with_their_ids() {
        let all = vec![file("a.png", 1, 1), file("b.png", 1, 1), file("c.png", 1, 1)];
        let mut l = FileList::default();
        l.reset(all.clone(), 1);
        let ids: Vec<FileId> = l.entries().iter().map(|e| e.id).collect();
        l.update(vec![all[2].clone()]);
        assert_eq!((l.len(), l.index()), (1, 0));
        // Changed while it was away.
        let new = vec![file("a.png", 2, 1), all[1].clone(), all[2].clone()];
        l.update(new);
        let back: Vec<FileId> = l.entries().iter().map(|e| e.id).collect();
        assert_eq!(back[1..], ids[1..]);
        assert_ne!(back[0], ids[0]);
        assert_eq!(l.index(), 2);
    }
}
