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

/// Inside the data of another application, for example an attachment opened from a mail. macOS lets
/// us read the file that was handed over, but asks the user, after every start again, as soon as
/// the folder around it is read.
pub fn is_app_data(p: &Path) -> bool {
    std::env::home_dir().is_some_and(|h| is_app_data_of(p, &h))
}

fn is_app_data_of(p: &Path, home: &Path) -> bool {
    let library = home.join("Library");
    ["Containers", "Group Containers"]
        .iter()
        .any(|d| p.starts_with(library.join(d)))
}

/// The folder in its real spelling. The file itself is left alone, so that a link to a file
/// elsewhere still opens the folder it lies in.
pub fn normalize(p: &Path) -> PathBuf {
    if is_app_data(p) {
        return p.to_path_buf();
    }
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

/// The two exchange their names in one step, so that there is never a moment without one of them.
pub fn swap(a: &Path, b: &Path) -> std::io::Result<()> {
    let c = |p: &Path| CString::new(p.as_os_str().as_bytes()).map_err(std::io::Error::other);
    let (a, b) = (c(a)?, c(b)?);
    if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) } == 0 {
        return Ok(());
    }
    Err(std::io::Error::last_os_error())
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
    // Disks without this call, for example some network ones.
    rename_reserved(from, to)
}

/// First takes the name with an empty file, which fails when somebody else has it, and only that
/// file is replaced.
fn rename_reserved(from: &Path, to: &Path) -> std::io::Result<()> {
    from.symlink_metadata()?;
    let mine = {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(to)?;
        identity(to)
    };
    let is_mine =
        || mine.is_some() && identity(to) == mine && to.symlink_metadata().is_ok_and(|m| m.len() == 0);
    if !is_mine() {
        // Somebody has just written there.
        return Err(std::io::ErrorKind::AlreadyExists.into());
    }
    let r = std::fs::rename(from, to);
    if r.is_err() && is_mine() {
        let _ = std::fs::remove_file(to);
    }
    r
}

/// Puts a file back. Never overwrites another one.
pub fn restore(t: &Trashed) -> Result<(), String> {
    if !t.is_in_place() {
        return Err(tr().not_in_trash.into());
    }
    let taken = || tr().place_taken.to_string();
    use std::io::ErrorKind::{AlreadyExists, NotFound};
    let Err(e) = rename_new(&t.place, &t.original) else {
        return Ok(());
    };
    match e.kind() {
        AlreadyExists => Err(taken()),
        NotFound if !t.original.parent().is_some_and(Path::exists) => Err(tr().restore_no_folder.into()),
        NotFound => Err(tr().not_in_trash.into()),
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
    fn data_of_other_applications() {
        let home = Path::new("/home/me");
        let is = |p: &str| is_app_data_of(&home.join(p), home);
        assert!(is("Library/Containers/com.example.Mail/Data/tmp/Temp/a.jpg"));
        assert!(is("Library/Group Containers/ABC.mail/a.jpg"));
        assert!(!is("Library/Containers of mine/a.jpg"));
        assert!(!is("Library/Mobile Documents/a.jpg"));
        assert!(!is("Pictures/a.jpg"));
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

    /// Disks that cannot rename without replacing.
    #[test]
    fn a_taken_name_is_never_replaced() {
        let d = dir("reserved");
        let (a, b) = (d.join("a"), d.join("b"));
        std::fs::write(&a, b"copy").unwrap();
        std::fs::write(&b, b"older").unwrap();
        for f in [rename_new, rename_reserved] {
            let e = f(&a, &b).unwrap_err();
            assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
        }
        assert_eq!(
            (std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap()),
            (b"copy".to_vec(), b"older".to_vec())
        );
        // A broken link has a name as well. Not all disks know links.
        if std::os::unix::fs::symlink(d.join("nowhere"), d.join("link")).is_ok() {
            assert!(rename_reserved(&a, &d.join("link")).is_err() && a.exists());
        }
        assert!(rename_reserved(&d.join("gone"), &d.join("c")).is_err() && !d.join("c").exists());
        assert!(rename_reserved(&a, &d.join("no folder/c")).is_err() && a.exists());
        // Of many at once exactly one gets the name.
        let all: Vec<_> = (0..16).map(|i| d.join(format!("part {i}"))).collect();
        all.iter()
            .for_each(|p| std::fs::write(p, p.to_str().unwrap()).unwrap());
        let c = d.join("c");
        let won: Vec<bool> = std::thread::scope(|s| {
            let t: Vec<_> = all
                .iter()
                .map(|p| s.spawn(|| rename_reserved(p, &c).is_ok()))
                .collect();
            t.into_iter().map(|t| t.join().unwrap()).collect()
        });
        assert_eq!(won.iter().filter(|w| **w).count(), 1);
        let winner = &all[won.iter().position(|w| *w).unwrap()];
        assert_eq!(std::fs::read_to_string(&c).unwrap(), winner.to_str().unwrap());
        assert_eq!(all.iter().filter(|p| p.exists()).count(), 15);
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
