//! Changes of photos kept on the disk, one small text file for each photo. The photos and
//! their folders are never written.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::io::{ErrorKind, Read};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use svif_core::history::{Head, Past, Stamp, file_name};
use svif_core::list::FoundFile;

/// The steps of photos that are back as they were are kept for this long.
const KEEP: Duration = Duration::from_secs(90 * 24 * 3600);
/// The head of a record is at its beginning. A path has at most 1024 bytes, written as three.
const HEAD: u64 = 4096;
/// Records that this Svif does not know are not lost, only put aside.
const ASIDE: &str = "old";

/// How a record belongs to a file.
#[derive(Clone, Debug, PartialEq)]
pub enum Fit {
    Same,
    /// The file was somewhere else before.
    Moved(PathBuf),
    /// The same, but another photo has the old name and its own record now.
    Displaced,
    /// Another program wrote the file since then.
    Changed,
}

pub struct Remembered {
    pub path: PathBuf,
    pub past: Past,
    pub fit: Fit,
}

/// One photo to write, None forgets it.
pub type Job = (PathBuf, Option<Past>);

pub fn stamp(f: &FoundFile) -> Stamp {
    Stamp {
        size: f.size,
        modified: nanoseconds(f.modified),
        inode: f.inode,
    }
}

/// What is at this place now. None when there is nothing to read.
pub fn stamp_of(p: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(p).ok()?;
    Some(stamp(&FoundFile::new(p.to_path_buf(), Some(&m))))
}

fn nanoseconds(t: Option<SystemTime>) -> u64 {
    t.and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos() as u64)
}

/// The number of the file on its disk, when it is still the one with this stamp.
pub fn inode(p: &Path, s: Stamp) -> Option<u64> {
    let now = stamp_of(p)?;
    now.same_content(&s).then_some(now.inode)
}

fn name(p: &Path) -> String {
    file_name(p.as_os_str().as_bytes())
}

/// The second name of a record, when a photo that was moved elsewhere lost the first one to
/// another photo. It waits there until its own photo is seen again.
fn second_name(s: Stamp) -> String {
    format!("moved-{:x}-{:x}-{:x}.txt", s.size, s.modified, s.inode)
}

/// What this process knows about a record on the disk.
#[derive(Clone, Copy, Default)]
struct Seen {
    /// The last writing. Writers run at the same time and an older one may come later.
    serial: u64,
    /// When the record that was read or written here was made.
    made: Option<SystemTime>,
}
static SEEN: Mutex<Option<HashMap<PathBuf, Seen>>> = Mutex::new(None);

fn made(file: &Path) -> Option<SystemTime> {
    std::fs::metadata(file).ok()?.modified().ok()
}

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `serial` grows with every call. False when something could not be written.
pub fn write(dir: &Path, jobs: &[Job], serial: u64) -> bool {
    let mut seen = locked(&SEEN);
    let seen = seen.get_or_insert_default();
    let ready = std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .is_ok();
    let mut ok = true;
    let written: Vec<Stamp> = jobs.iter().filter_map(|j| Some(j.1.as_ref()?.stamp)).collect();
    for (path, past) in jobs {
        let file = dir.join(name(path));
        let known = seen.get(&file).copied().unwrap_or_default();
        if known.serial > serial {
            continue;
        }
        // Damaged, from a later version, or written by another copy of Svif.
        let now = made(&file);
        if now.is_some() && now != known.made {
            let n = nanoseconds(now);
            let _ = std::fs::rename(&file, file.with_extension(format!("{n}.{ASIDE}")));
        } else if let Some(p) = past
            && let Some(h) = head(&file)
            && h.stamp.inode != 0
            && h.stamp.inode != p.stamp.inode
            && (p.stamp.inode != 0 || !h.stamp.same_content(&p.stamp))
            && !written.iter().any(|s| s.same_file(&h.stamp))
        {
            let _ = std::fs::rename(&file, dir.join(second_name(h.stamp)));
        }
        let done = match past {
            Some(p) => ready && replace(&file, &p.to_text(path.as_os_str().as_bytes())),
            None => match std::fs::remove_file(&file) {
                Err(e) => e.kind() == ErrorKind::NotFound,
                Ok(()) => true,
            },
        };
        if done {
            let made = made(&file);
            seen.insert(file, Seen { serial, made });
            if let Some(p) = past.as_ref().filter(|p| p.stamp.inode != 0) {
                let _ = std::fs::remove_file(dir.join(second_name(p.stamp)));
            }
        }
        ok &= done;
    }
    ok
}

/// A new file took a free name. The photo that had it before was moved elsewhere, and its record
/// waits for it under the second name. Worker threads only.
pub fn displace(dir: &Path, path: &Path) {
    let _seen = locked(&SEEN);
    let file = dir.join(name(path));
    if let Some(h) = head(&file).filter(|h| h.stamp.inode != 0) {
        let _ = std::fs::rename(&file, dir.join(second_name(h.stamp)));
    }
}

/// A whole file or the old one. Nobody else may read it, it can hold texts of the user.
fn replace(file: &Path, text: &str) -> bool {
    use std::io::Write;
    let new = file.with_extension(format!("{}.tmp", std::process::id()));
    let write = || {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&new)?;
        f.write_all(text.as_bytes())?;
        drop(f);
        std::fs::rename(&new, file)
    };
    let ok = write().is_ok();
    if !ok {
        let _ = std::fs::remove_file(&new);
    }
    ok
}

/// Files with records, and when they were written.
fn records(dir: &Path) -> HashMap<String, Option<SystemTime>> {
    files(dir, ".txt")
}

fn files(dir: &Path, end: &str) -> HashMap<String, Option<SystemTime>> {
    let all = std::fs::read_dir(dir).into_iter().flatten().flatten();
    all.filter_map(|e| {
        let n = e.file_name().into_string().ok()?;
        let t = e.metadata().ok().and_then(|m| m.modified().ok());
        n.ends_with(end).then_some((n, t))
    })
    .collect()
}

fn read(file: &Path) -> Option<(PathBuf, Past)> {
    let mut seen = locked(&SEEN);
    let made = made(file)?;
    let (p, past) = Past::parse(&std::fs::read_to_string(file).ok()?)?;
    let seen = seen.get_or_insert_default().entry(file.to_path_buf());
    seen.or_default().made = Some(made);
    Some((PathBuf::from(std::ffi::OsString::from_vec(p)), past))
}

fn head(file: &Path) -> Option<Head> {
    let mut b = vec![];
    std::fs::File::open(file)
        .ok()?
        .take(HEAD)
        .read_to_end(&mut b)
        .ok()?;
    // The rest may end in the middle of a letter.
    let end = b.iter().rposition(|c| *c == b'\n')?;
    Head::parse(std::str::from_utf8(&b[..end]).ok()?)
}

/// What is remembered about photos opened directly. Reads only records of these photos, so
/// that the first photo does not wait.
pub fn load_exact(dir: &Path, files: &[FoundFile]) -> Vec<Remembered> {
    files
        .iter()
        .filter_map(|f| {
            let (path, past) = read(&dir.join(name(&f.path)))?;
            let same = past.stamp.same_content(&stamp(f));
            (path == f.path).then_some(Remembered {
                path,
                past,
                fit: if same { Fit::Same } else { Fit::Changed },
            })
        })
        .collect()
}

/// What is remembered about photos of a folder, including those that were renamed or came from
/// another folder of the same disk. Worker threads only.
pub fn load(dir: &Path, files: &[FoundFile]) -> Vec<Remembered> {
    let mut records = records(dir);
    if records.is_empty() {
        return vec![];
    }
    let known: Vec<FoundFile> = files
        .iter()
        .filter(|f| records.contains_key(&name(&f.path)))
        .cloned()
        .collect();
    let (mut out, mut changed): (Vec<_>, Vec<_>) = load_exact(dir, &known)
        .into_iter()
        .partition(|r| r.fit == Fit::Same);
    // Size and time may be equal by chance, for example after photos exchanged their names. The
    // number of the file then tells whose record it is. When no other photo asks for it, the file
    // was only copied back to its place or the disk gives out new numbers.
    let numbers: HashMap<&Path, u64> = files.iter().map(|f| (f.path.as_path(), f.inode)).collect();
    let unsure = |r: &Remembered| {
        let (a, b) = (
            r.past.stamp.inode,
            numbers.get(r.path.as_path()).copied().unwrap_or(0),
        );
        a != 0 && b != 0 && a != b
    };
    let i = out.iter().map(unsure).collect::<Vec<_>>();
    for i in (0..i.len()).rev().filter(|n| i[*n]) {
        changed.push(out.remove(i));
    }
    let mut same = HashSet::new();
    for r in &out {
        records.remove(&name(&r.path));
        same.insert(r.path.clone());
    }
    // The rest may have the name of another photo, when a whole folder was numbered again.
    let mut by_stamp: HashMap<(u64, u64), Vec<(String, Head)>> = HashMap::new();
    for (n, h) in heads(dir, &records) {
        let key = (h.stamp.size, h.stamp.modified);
        by_stamp.entry(key).or_default().push((n, h));
    }
    for f in files.iter().filter(|f| !same.contains(&f.path)) {
        let s = stamp(f);
        let Some(near) = by_stamp.get_mut(&(s.size, s.modified)) else {
            continue;
        };
        let Some(inode) = inode(&f.path, s) else { continue };
        let full = Stamp { inode, ..s };
        let found = near.iter().position(|(_, h)| {
            h.stamp.same_file(&full) && has_moved(Path::new(OsStr::from_bytes(&h.path)), inode, &f.path)
        });
        let Some((n, _)) = found.map(|i| near.swap_remove(i)) else {
            continue;
        };
        if let Some((old, past)) = read(&dir.join(&n)) {
            let first = n == name(&old);
            // These steps belong here, not to the file that has the old name now.
            changed.retain(|r| r.path != f.path && !(first && r.path == old));
            out.push(Remembered {
                path: f.path.clone(),
                past,
                fit: if first { Fit::Moved(old) } else { Fit::Displaced },
            });
        }
    }
    out.extend(changed);
    out
}

/// The file is no longer at the old path.
fn has_moved(old: &Path, inode: u64, new: &Path) -> bool {
    match std::fs::symlink_metadata(old) {
        Err(e) => e.kind() == ErrorKind::NotFound,
        Ok(m) if m.ino() != inode => true,
        // Only upper and lower case are different, both names lead to one file. Not so with
        // two hard links.
        Ok(_) => std::fs::canonicalize(old).is_ok_and(|a| std::fs::canonicalize(new).is_ok_and(|b| a == b)),
    }
}

/// Only new and changed records are read again.
fn heads(dir: &Path, records: &HashMap<String, Option<SystemTime>>) -> Vec<(String, Head)> {
    type Known = HashMap<PathBuf, (Option<SystemTime>, Option<Head>)>;
    static KNOWN: Mutex<Option<Known>> = Mutex::new(None);
    let mut known = locked(&KNOWN);
    let known = known.get_or_insert_default();
    let files: HashSet<PathBuf> = records.keys().map(|n| dir.join(n)).collect();
    known.retain(|f, _| files.contains(f));
    records
        .iter()
        .filter_map(|(n, t)| {
            let file = dir.join(n);
            let fresh = known.get(&file).is_some_and(|k| k.0 == *t && t.is_some());
            if !fresh {
                known.insert(file.clone(), (*t, head(&file)));
            }
            Some((n.clone(), known[&file].1.clone()?))
        })
        .collect()
}

/// Forgets old steps of photos that have no changes now, and what was put aside.
pub fn clean(dir: &Path) {
    let old = SystemTime::now().checked_sub(KEEP);
    let records = records(dir);
    for (n, h) in heads(dir, &records) {
        if !h.edited && records[&n].zip(old).is_some_and(|(t, old)| t < old) {
            let _ = std::fs::remove_file(dir.join(n));
        }
    }
    for (n, t) in files(dir, &format!(".{ASIDE}")) {
        if t.zip(old).is_some_and(|(t, old)| t < old) {
            let _ = std::fs::remove_file(dir.join(n));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use svif_core::edit::Edit;

    struct Place(PathBuf);
    impl Place {
        fn new(name: &str) -> Place {
            let p = std::env::temp_dir().join(format!("svif-store-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(p.join("photos")).unwrap();
            Place(p)
        }
        fn photo(&self, name: &str, text: &str) -> FoundFile {
            let p = self.0.join("photos").join(name);
            std::fs::write(&p, text).unwrap();
            found(&p)
        }
        fn dir(&self) -> PathBuf {
            self.0.join("edits")
        }
    }
    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn found(p: &Path) -> FoundFile {
        let m = std::fs::metadata(p).unwrap();
        FoundFile::new(p.to_path_buf(), Some(&m))
    }

    fn past(f: &FoundFile) -> Past {
        let mut p = Past::new(stamp(f));
        p.push(
            Edit {
                turn: 1,
                ..Edit::default()
            },
            0,
        );
        p
    }

    #[test]
    fn photos_are_recognized() {
        let place = Place::new("recognized");
        let dir = place.dir();
        let (a, b) = (place.photo("a.jpg", "first"), place.photo("b.jpg", "second"));
        assert!(load(&dir, std::slice::from_ref(&a)).is_empty());
        let (pa, pb) = (past(&a), past(&b));
        let jobs = [(a.path.clone(), Some(pa.clone())), (b.path.clone(), Some(pb))];
        assert!(write(&dir, &jobs, 1));
        let l = load(&dir, &[a.clone(), b.clone()]);
        assert_eq!((l.len(), &l[0].past, &l[0].fit), (2, &pa, &Fit::Same));

        // A renamed file is found, its copy is another file.
        let c = a.path.with_file_name("c.jpg");
        std::fs::rename(&a.path, &c).unwrap();
        let copy = a.path.with_file_name("copy.jpg");
        std::fs::copy(&c, &copy).unwrap();
        let l = load(&dir, &[found(&c), found(&copy)]);
        assert_eq!((l.len(), &l[0].path), (1, &c));
        assert_eq!(l[0].fit, Fit::Moved(a.path.clone()));
        assert!(load_exact(&dir, &[found(&c)]).is_empty());

        // Another program wrote it.
        let changed = place.photo("b.jpg", "something else");
        assert_eq!(load(&dir, &[changed])[0].fit, Fit::Changed);

        assert!(write(&dir, &[(a.path.clone(), None)], 2));
        assert!(load(&dir, &[found(&c)]).is_empty());
    }

    #[test]
    fn a_folder_numbered_again_keeps_its_changes() {
        let place = Place::new("numbered");
        let dir = place.dir();
        let files: Vec<_> = ["1.jpg", "2.jpg", "3.jpg"].map(|n| place.photo(n, n)).into();
        let jobs: Vec<Job> = files
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let mut p = past(f);
                (0..i).for_each(|i| {
                    let turn = 2 + i as u8;
                    p.push(
                        Edit {
                            turn,
                            ..Edit::default()
                        },
                        0,
                    );
                });
                (f.path.clone(), Some(p))
            })
            .collect();
        assert!(write(&dir, &jobs, 1));
        for i in (1..=3).rev() {
            let at = |n: i32| files[0].path.with_file_name(format!("{n}.jpg"));
            std::fs::rename(at(i), at(i + 1)).unwrap();
        }
        // A new photo has the name of an old one and nothing to do with it.
        let new = place.photo("1.jpg", "new one");
        let at = |n: i32| found(&files[0].path.with_file_name(format!("{n}.jpg")));
        let l = load(&dir, &[new, at(2), at(3), at(4)]);
        assert_eq!(l.len(), 3);
        for r in l {
            let i = jobs.iter().position(|j| j.1.as_ref() == Some(&r.past)).unwrap();
            assert_eq!(r.fit, Fit::Moved(files[i].path.clone()));
            assert_eq!(r.path, at(i as i32 + 2).path);
        }
    }

    /// Two photos of the same size and time.
    fn twins(place: &Place) -> [FoundFile; 2] {
        let t = SystemTime::now() - Duration::from_secs(1000);
        ["a.jpg", "b.jpg"].map(|n| {
            let f = place.photo(n, n);
            let o = std::fs::File::options().write(true).open(&f.path).unwrap();
            o.set_modified(t).unwrap();
            found(&f.path)
        })
    }

    #[test]
    fn photos_that_look_the_same_keep_their_own_changes() {
        let place = Place::new("twins");
        let dir = place.dir();
        let [a, b] = twins(&place);
        assert!(a.size == b.size && a.modified == b.modified && a.inode != b.inode);
        let (pa, mut pb) = (past(&a), past(&b));
        pb.go(0);
        let jobs = [
            (a.path.clone(), Some(pa.clone())),
            (b.path.clone(), Some(pb.clone())),
        ];
        assert!(write(&dir, &jobs, 1));
        let x = a.path.with_file_name("x");
        let exchange = || {
            std::fs::rename(&a.path, &x).unwrap();
            std::fs::rename(&b.path, &a.path).unwrap();
            std::fs::rename(&x, &b.path).unwrap();
        };
        exchange();
        let l = load(&dir, &[found(&a.path), found(&b.path)]);
        assert_eq!(l.len(), 2);
        assert_eq!(
            (&l[0].path, &l[0].past, &l[0].fit),
            (&a.path, &pb, &Fit::Moved(b.path.clone()))
        );
        assert_eq!(
            (&l[1].path, &l[1].past, &l[1].fit),
            (&b.path, &pa, &Fit::Moved(a.path.clone()))
        );
        // Written again under the new names, nothing is left over.
        let jobs = [
            (a.path.clone(), Some(pb.clone())),
            (b.path.clone(), Some(pa.clone())),
        ];
        assert!(write(&dir, &jobs, 2));
        assert_eq!(records(&dir).len(), 2);
        let l = load(&dir, &[found(&a.path), found(&b.path)]);
        assert!(l.iter().all(|r| r.fit == Fit::Same) && l[0].past == pb && l[1].past == pa);

        // One is renamed and a file that looks the same takes its place.
        std::fs::rename(&a.path, &x).unwrap();
        std::fs::copy(&x, &a.path).unwrap();
        let o = std::fs::File::options().write(true).open(&a.path).unwrap();
        o.set_modified(a.modified.unwrap()).unwrap();
        let l = load(&dir, &[found(&a.path), found(&x)]);
        assert_eq!((l.len(), &l[0].path, &l[0].past), (1, &x, &pb));
        // The other one is somewhere else. Without it the photo keeps the record of its name, as
        // after a return from a backup.
        let l = load(&dir, &[found(&a.path)]);
        assert_eq!((l.len(), &l[0].fit), (1, &Fit::Same));
    }

    #[test]
    fn a_photo_that_lost_its_name_is_found_elsewhere() {
        let place = Place::new("displaced");
        let dir = place.dir();
        let (one, two) = (place.photo("1.jpg", "first"), place.photo("2.jpg", "the second"));
        let (p1, p2) = (past(&one), past(&two));
        let jobs = [
            (one.path.clone(), Some(p1.clone())),
            (two.path.clone(), Some(p2.clone())),
        ];
        assert!(write(&dir, &jobs, 1));
        let other = place.0.join("other.jpg");
        std::fs::rename(&one.path, &other).unwrap();
        std::fs::rename(&two.path, &one.path).unwrap();
        // The folder with the second photo is opened first.
        let l = load(&dir, &[found(&one.path)]);
        assert_eq!(
            (l.len(), &l[0].fit, &l[0].past),
            (1, &Fit::Moved(two.path.clone()), &p2)
        );
        let jobs = [(two.path.clone(), None), (one.path.clone(), Some(p2.clone()))];
        assert!(write(&dir, &jobs, 2));
        for _ in 0..2 {
            let l = load(&dir, &[found(&other)]);
            assert_eq!((l.len(), &l[0].fit, &l[0].past), (1, &Fit::Displaced, &p1));
        }
        assert!(write(&dir, &[(other.clone(), Some(p1.clone()))], 3));
        assert_eq!(records(&dir).len(), 2);
        let l = load(&dir, &[found(&other), found(&one.path)]);
        assert!(l.len() == 2 && l.iter().all(|r| r.fit == Fit::Same));
        // A saved copy takes the name of a photo that was moved away.
        let away = place.0.join("away.jpg");
        std::fs::rename(&one.path, &away).unwrap();
        displace(&dir, &one.path);
        assert!(write(&dir, &[(one.path.clone(), None)], 4));
        let l = load(&dir, &[found(&away)]);
        assert_eq!((l.len(), &l[0].fit, &l[0].past), (1, &Fit::Displaced, &p2));
    }

    #[test]
    fn the_case_of_a_name_may_change() {
        let place = Place::new("case");
        let a = place.photo("IMG.JPG", "first");
        assert!(write(&place.dir(), &[(a.path.clone(), Some(past(&a)))], 1));
        let b = a.path.with_file_name("img.jpg");
        std::fs::rename(&a.path, &b).unwrap();
        assert_eq!(load(&place.dir(), &[found(&b)])[0].fit, Fit::Moved(a.path));
    }

    #[test]
    fn unknown_records_are_put_aside() {
        let place = Place::new("aside");
        let a = place.photo("a.jpg", "first");
        std::fs::create_dir_all(place.dir()).unwrap();
        let file = place.dir().join(name(&a.path));
        std::fs::write(&file, "svif-edits 9\n").unwrap();
        assert!(load(&place.dir(), std::slice::from_ref(&a)).is_empty());
        let job = [(a.path.clone(), Some(past(&a)))];
        assert!(write(&place.dir(), &job, 1) && write(&place.dir(), &job, 2));
        let old = files(&place.dir(), ".old");
        assert_eq!(old.len(), 1);
        let text = std::fs::read_to_string(place.dir().join(old.keys().next().unwrap()));
        assert_eq!(text.unwrap(), "svif-edits 9\n");
        assert_eq!(load(&place.dir(), &[a])[0].fit, Fit::Same);
    }

    #[test]
    fn an_older_writing_does_not_win() {
        let place = Place::new("older");
        let a = place.photo("a.jpg", "first");
        let (old, mut new) = (past(&a), past(&a));
        new.push(
            Edit {
                turn: 2,
                ..Edit::default()
            },
            0,
        );
        let job = |p: &Past| [(a.path.clone(), Some(p.clone()))];
        assert!(write(&place.dir(), &job(&new), 12) && write(&place.dir(), &job(&old), 11));
        assert_eq!(load_exact(&place.dir(), std::slice::from_ref(&a))[0].past, new);
        let mode = std::fs::metadata(place.dir().join(name(&a.path))).unwrap().mode();
        assert_eq!(mode & 0o777, 0o600);
        // A place that cannot be written is reported.
        assert!(!write(&a.path.join("no"), &job(&new), 13));
    }

    #[test]
    fn only_old_steps_without_changes_are_cleaned() {
        let place = Place::new("clean");
        let files: Vec<_> = ["a.jpg", "b.jpg", "c.jpg"].map(|n| place.photo(n, n)).into();
        let jobs: Vec<Job> = files
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let mut p = past(f);
                if i != 0 {
                    p.go(0);
                }
                (f.path.clone(), Some(p))
            })
            .collect();
        assert!(write(&place.dir(), &jobs, 1));
        for f in &files[..2] {
            let r = std::fs::File::options()
                .write(true)
                .open(place.dir().join(name(&f.path)))
                .unwrap();
            r.set_modified(SystemTime::now() - 2 * KEEP).unwrap();
        }
        clean(&place.dir());
        let left: Vec<_> = load(&place.dir(), &files).into_iter().map(|r| r.path).collect();
        assert_eq!(left, [files[0].path.clone(), files[2].path.clone()]);
    }
}
