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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundFile {
    pub path: PathBuf,
    pub modified: Option<SystemTime>,
    pub size: u64,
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

pub const EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "jpe", "jfif", "png", "heic", "heics", "heif", "hif", "avif", "tif", "tiff", "webp",
    "gif", "bmp", "jxl", "jp2", "j2k", "mpo", "psd", "tga", "ico", "icns", "exr", "hdr", // RAW
    "dng", "cr2", "cr3", "crw", "nef", "nrw", "arw", "srf", "sr2", "raf", "orf", "rw2", "pef", "srw", "raw",
    "rwl", "3fr", "fff", "iiq", "erf", "mrw", "dcr", "mos", // Drawings
    "svg", "svgz", "pdf", "ai",
];

pub fn is_image(p: &Path) -> bool {
    let hidden = p.file_name().is_none_or(|n| n.to_string_lossy().starts_with('.'));
    !hidden
        && p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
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
    let mut v: Vec<(String, FoundFile)> = Vec::new();
    for e in entries {
        let path = e.path();
        if !is_image(&path) && wanted.as_deref() != Some(&path) {
            continue;
        }
        // Follows symbolic links, unlike DirEntry::metadata.
        let Ok(m) = std::fs::metadata(&path) else { continue };
        if m.is_file() {
            v.push((
                file_name(&path),
                FoundFile {
                    modified: m.modified().ok(),
                    size: m.len(),
                    path,
                },
            ));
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
}

impl Default for FileList {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            current: 0,
            direction: Direction::Forward,
            next_id: 1,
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
        let mut place: HashMap<usize, usize> = HashMap::new();
        for (i, f) in files.into_iter().enumerate() {
            let id = match known.get(f.path.as_path()) {
                Some((j, e)) => {
                    place.insert(*j, i);
                    if e.file == f { Some(e.id) } else { None }
                }
                None => None,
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
}
