//! Folder listing and watching, trash, paths for AppKit.

use objc2::rc::Retained;
use objc2_foundation::*;
use std::cmp::Ordering;
use std::ffi::{CString, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use svif_core::lang::{fill, tr};
use svif_core::list::{FoundFolder, NameOrder, file_name, merge_sort};

/// The order Finder uses.
pub struct FinderOrder;

impl NameOrder for FinderOrder {
    fn compare(&self, a: &str, b: &str) -> Ordering {
        match NSString::from_str(a).localizedStandardCompare(&NSString::from_str(b)) {
            NSComparisonResult::Ascending => Ordering::Less,
            NSComparisonResult::Descending => Ordering::Greater,
            _ => Ordering::Equal,
        }
    }
    /// Neither case nor accents matter, as in Finder.
    fn contains(&self, name: &str, what: &str) -> bool {
        NSString::from_str(name).localizedStandardContainsString(&NSString::from_str(what))
    }
}

/// Folders worth offering: no hidden ones and no packages, which Finder shows as files.
pub fn subfolders(dir: &Path) -> Vec<FoundFolder> {
    use std::os::macos::fs::MetadataExt;
    const HIDDEN: u32 = 0x8000;
    const PACKAGES: &[&str] = &[
        "app",
        "photoslibrary",
        "photolibrary",
        "musiclibrary",
        "tvlibrary",
        "imovielibrary",
        "fcpbundle",
        "bundle",
        "framework",
        "pkg",
        "xcodeproj",
        "lrdata",
        "lrlibrary",
        "cocatalog",
        "rtfd",
        "plugin",
        "kext",
    ];
    let v: Vec<FoundFolder> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .filter(|p| {
            let ext = p
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            // Names the system cannot hand over exactly would lead nowhere.
            !file_name(p).starts_with('.') && !PACKAGES.contains(&&*ext) && p.to_str().is_some()
        })
        .filter_map(|path| {
            let m = std::fs::symlink_metadata(&path).ok()?;
            (m.st_flags() & HIDDEN == 0).then(|| FoundFolder {
                name: shown_name(&path),
                modified: m.modified().ok(),
                path,
            })
        })
        .collect();
    merge_sort(v, &|a: &FoundFolder, b| FinderOrder.compare(&a.name, &b.name))
}

/// The way Finder names it, in the language of the system.
pub fn shown_name(p: &Path) -> String {
    NSFileManager::defaultManager()
        .displayNameAtPath(&NSString::from_str(&p.to_string_lossy()))
        .to_string()
}

/// Local time in the form cameras use, "2026:05:01 12:30:15".
pub fn local_time(t: std::time::SystemTime) -> Option<String> {
    let s = t.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as libc::time_t;
    let mut m: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&s, &mut m) }.is_null() {
        return None;
    }
    Some(format!(
        "{:04}:{:02}:{:02} {:02}:{:02}:{:02}",
        m.tm_year + 1900,
        m.tm_mon + 1,
        m.tm_mday,
        m.tm_hour,
        m.tm_min,
        m.tm_sec
    ))
}

/// Keeps the exact bytes of the name; other constructors change the form of accents.
pub fn url(p: &Path) -> Option<Retained<NSURL>> {
    let c = CString::new(p.as_os_str().as_bytes()).ok()?;
    let p = NonNull::new(c.as_ptr() as *mut _)?;
    Some(unsafe { NSURL::fileURLWithFileSystemRepresentation_isDirectory_relativeToURL(p, false, None) })
}

pub fn path(u: &NSURL) -> Option<PathBuf> {
    if !u.isFileURL() {
        return None;
    }
    let c = unsafe { std::ffi::CStr::from_ptr(u.fileSystemRepresentation().as_ptr()) };
    Some(PathBuf::from(OsStr::from_bytes(c.to_bytes())))
}

/// The folder in its real spelling. The file itself is left alone, so that a link to a file
/// elsewhere still opens the folder it lies in.
pub fn normalize(p: &Path) -> PathBuf {
    match (p.parent(), p.file_name()) {
        (Some(dir), Some(name)) => {
            let dir = if dir.as_os_str().is_empty() {
                Path::new(".")
            } else {
                dir
            };
            std::fs::canonicalize(dir)
                .unwrap_or_else(|_| dir.to_path_buf())
                .join(name)
        }
        _ => p.to_path_buf(),
    }
}

pub struct Trashed {
    pub original: PathBuf,
    pub place: PathBuf,
    /// Device and inode. Another file may get the same name in the Trash later.
    identity: Option<(u64, u64)>,
}

fn identity(p: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(p).ok().map(|m| (m.dev(), m.ino()))
}

impl Trashed {
    fn new(original: PathBuf, place: PathBuf) -> Trashed {
        let identity = identity(&place);
        Trashed {
            original,
            place,
            identity,
        }
    }
    pub fn is_in_place(&self) -> bool {
        identity(&self.place).is_some_and(|i| self.identity.is_none_or(|j| i == j))
    }
}

/// Moves a file to the Trash and never deletes it. The error is meant for the user.
pub fn trash(p: &Path) -> Result<Trashed, String> {
    let u = url(p).ok_or(tr().trash_impossible)?;
    let mut out: Option<Retained<NSURL>> = None;
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&u, Some(&mut out))
        .map_err(|e| match e.code() {
            3328 => tr().trash_no_trash.to_string(),
            513 => tr().trash_locked.to_string(),
            4 => tr().file_gone.to_string(),
            _ => fill(tr().trash_failed, &[("error", &e.localizedDescription())]),
        })?;
    let place = out.as_deref().and_then(path).ok_or(tr().trash_finder_only)?;
    Ok(Trashed::new(p.to_path_buf(), place))
}

/// Fails when there already is something with the new name.
pub fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    let c = |p: &Path| CString::new(p.as_os_str().as_bytes()).map_err(std::io::Error::other);
    let (a, b) = (c(from)?, c(to)?);
    if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_EXCL) } == 0 {
        return Ok(());
    }
    let e = std::io::Error::last_os_error();
    if e.raw_os_error() != Some(libc::ENOTSUP) {
        return Err(e);
    }
    // Disks without this call, for example exFAT.
    if to.symlink_metadata().is_ok() {
        return Err(std::io::ErrorKind::AlreadyExists.into());
    }
    std::fs::rename(from, to)
}

/// Puts a file back. Never overwrites another one.
pub fn restore(t: &Trashed) -> Result<(), String> {
    if !t.is_in_place() {
        return Err(tr().not_in_trash.into());
    }
    let taken = || tr().place_taken.to_string();
    let c = |p: &Path| CString::new(p.as_os_str().as_bytes()).map_err(|_| tr().wrong_name.to_string());
    let (from, to) = (c(&t.place)?, c(&t.original)?);
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } == 0 {
        return Ok(());
    }
    let e = std::io::Error::last_os_error();
    match e.raw_os_error() {
        Some(libc::EEXIST) => Err(taken()),
        // Disks without this call, for example exFAT.
        Some(libc::ENOTSUP) => {
            let (Some(a), Some(b)) = (url(&t.place), url(&t.original)) else {
                return Err(tr().restore_impossible.into());
            };
            NSFileManager::defaultManager()
                .moveItemAtURL_toURL_error(&a, &b)
                .map_err(|e| match e.code() {
                    516 => taken(),
                    _ => fill(tr().restore_failed, &[("error", &e.localizedDescription())]),
                })
        }
        Some(libc::ENOENT) if !t.original.parent().is_some_and(Path::exists) => {
            Err(tr().restore_no_folder.into())
        }
        Some(libc::ENOENT) => Err(tr().not_in_trash.into()),
        _ => Err(fill(tr().restore_stays, &[("error", &e)])),
    }
}

/// Watches one folder. Events only mean "look again": their kinds and paths are unreliable.
pub fn watch(dir: &Path, changed: impl Fn() + Send + 'static) -> Option<notify::RecommendedWatcher> {
    use notify::{EventKind, RecursiveMode, Watcher, event::ModifyKind};
    let mut w = notify::recommended_watcher(move |e: notify::Result<notify::Event>| {
        // Finder writes attributes all the time, for example when a file is opened.
        if !matches!(&e, Ok(e) if matches!(e.kind, EventKind::Access(_) | EventKind::Modify(ModifyKind::Metadata(_))) && !e.need_rescan())
        {
            changed();
        }
    })
    .ok()?;
    w.watch(dir, RecursiveMode::NonRecursive).ok()?;
    Some(w)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;
    use svif_core::list::read_folder;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("svif-files-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::canonicalize(d).unwrap()
    }

    #[test]
    fn finder_order_and_accents() {
        let d = dir("order");
        for n in [
            "IMG_10.jpg",
            "IMG_9.jpg",
            "Pl\u{e1}\u{17e}.jpg",
            "._IMG_9.jpg",
            "a.txt",
        ] {
            std::fs::write(d.join(n), b"x").unwrap();
        }
        // Finder hands over the decomposed form of the name.
        let l = read_folder(&d, &FinderOrder, Some(&d.join("Pla\u{301}z\u{30c}.jpg"))).unwrap();
        let names: Vec<_> = l
            .files
            .iter()
            .map(|f| f.path.file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(names, ["IMG_9.jpg", "IMG_10.jpg", "Pl\u{e1}\u{17e}.jpg"]);
        assert_eq!(l.opened, Some(2));
        let p = d.join("Pl\u{e1}\u{17e}.jpg");
        assert!(url(&p).unwrap().isFileURL());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn restoring_never_overwrites() {
        // Works on plain files, so that the test does not touch the user's Trash.
        let d = dir("restore");
        let (a, b) = (d.join("a.jpg"), d.join("trashed.jpg"));
        std::fs::write(&b, b"old").unwrap();
        let t = Trashed::new(a.clone(), b.clone());
        std::fs::write(&a, b"new").unwrap();
        assert!(restore(&t).unwrap_err().contains("Another file"));
        assert_eq!(std::fs::read(&a).unwrap(), b"new");
        std::fs::remove_file(&a).unwrap();
        restore(&t).unwrap();
        assert_eq!(std::fs::read(&a).unwrap(), b"old");
        assert!(restore(&t).unwrap_err().contains("not in the Trash"));
        // Somebody else's file under the same name in the Trash stays there.
        std::fs::remove_file(&a).unwrap();
        std::fs::write(d.join("x"), b"x").unwrap();
        std::fs::write(&b, b"other").unwrap();
        if identity(&b) != t.identity {
            assert!(restore(&t).unwrap_err().contains("not in the Trash"));
            assert_eq!(std::fs::read(&b).unwrap(), b"other");
        }
        assert!(
            restore(&Trashed::new(d.join("gone/a.jpg"), b))
                .unwrap_err()
                .contains("folder does not exist")
        );
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn watching_reports_a_new_file() {
        let d = dir("watch");
        let (tx, rx) = mpsc::channel();
        let _w = watch(&d, move || {
            let _ = tx.send(());
        })
        .unwrap();
        std::fs::write(d.join("a.jpg"), b"x").unwrap();
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        std::fs::remove_dir_all(d).unwrap();
    }
}
