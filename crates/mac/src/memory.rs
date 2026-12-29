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
use svif_core::history::{ContentHash, Head, Past, Stamp, file_name};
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
    /// The same content on another disk or with a new number. Has the old path when no other
    /// photo has it now, and what is known about the new file.
    Arrived(Option<PathBuf>, Stamp, Option<u128>),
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
            if let Some(s) = past.as_ref().and_then(|p| p.waited) {
                let _ = std::fs::remove_file(dir.join(second_name(s)));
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
pub fn replace(file: &Path, text: &str) -> bool {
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
    // The longest history of the most drawn photo is far under this. More is not a record.
    if std::fs::metadata(file).ok()?.len() > 64 << 20 {
        return None;
    }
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

/// Looks for photos that came from another disk or from a backup, by what is in them. Reads whole
/// files, so only those that may be the right ones. Nobody gets the changes when it is not clear
/// who should. Worker threads only.
pub fn arrived(dir: &Path, files: &[FoundFile], go_on: &dyn Fn() -> bool, found: &mut dyn FnMut(Remembered)) {
    let records = records(dir);
    let mut by_size: HashMap<u64, Vec<&FoundFile>> = HashMap::new();
    for f in files.iter().filter(|f| f.size > 0) {
        by_size.entry(f.size).or_default().push(f);
    }
    // A file with its own record is not looking for another one.
    let near = |h: &Head| -> Vec<&FoundFile> {
        let all = by_size.get(&h.stamp.size).into_iter().flatten().copied();
        all.filter(|f| looks_like(h, f) && !records.contains_key(&name(&f.path)))
            .collect()
    };
    let mut heads = heads(dir, &records);
    // What waits under a second name may be left over from the same photo with an older number.
    let own = |(n, h): &(String, Head)| {
        let own = name(Path::new(OsStr::from_bytes(&h.path)));
        (n == &own).then_some((own, h.hash))
    };
    let firsts: HashSet<_> = heads.iter().filter_map(own).collect();
    heads.retain(|(n, h)| {
        let own = name(Path::new(OsStr::from_bytes(&h.path)));
        *n == own || !firsts.contains(&(own, h.hash))
    });
    let mut owners: HashMap<ContentHash, usize> = HashMap::new();
    for hash in heads.iter().filter_map(|h| h.1.hash) {
        *owners.entry(hash).or_default() += 1;
    }
    let mut lost = vec![];
    for (n, h) in heads {
        let (Some(hash), mut files) = (h.hash, near(&h)) else {
            continue;
        };
        let own = name(Path::new(OsStr::from_bytes(&h.path)));
        let first = n == own;
        // The photo at that place may be the same one, saved anew by another program.
        if !first && records.contains_key(&own) {
            continue;
        }
        if files.is_empty() || owners[&hash] != 1 || !go_on() {
            continue;
        }
        let gone = is_gone(&h, first);
        if let Gone::From(disk) = gone {
            files.retain(|f| std::fs::metadata(&f.path).is_ok_and(|m| m.dev() != disk));
        }
        if gone != Gone::No {
            lost.push((n, h, hash, first, files));
        }
    }
    for (n, h, hash, first, files) in lost {
        let Some(made) = records[&n] else { continue };
        if !files.iter().any(|f| came_after(&f.path, made)) {
            continue;
        }
        let mut same = vec![];
        let mut sure = true;
        for f in files {
            if !go_on() {
                return;
            }
            match content_hash(&f.path, stamp(f)) {
                Some(c) if c == hash => same.push(f),
                Some(_) => {}
                None => sure = false,
            }
        }
        let [f] = same[..] else { continue };
        if !sure || !came_after(&f.path, made) {
            continue;
        }
        if let Some((old, past)) =
            read(&dir.join(&n)).filter(|r| r.1.hash == Some(hash) && r.1.stamp == h.stamp)
        {
            found(Remembered {
                path: f.path.clone(),
                past,
                fit: Fit::Arrived(first.then_some(old), stamp(f), disk(&f.path)),
            });
        }
    }
}

/// Copying keeps at least one of these, and nobody wants to read all photos of the same size. Some
/// disks count time in two seconds.
fn looks_like(h: &Head, f: &FoundFile) -> bool {
    let (a, b) = (h.stamp.modified, nanoseconds(f.modified));
    let old = Path::new(OsStr::from_bytes(&h.path)).file_name();
    a != 0 && b != 0 && a.abs_diff(b) <= 2_000_000_000
        || old
            .zip(f.path.file_name())
            .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
}

/// The photo of this record is neither at its place nor elsewhere on its disk, not even in the
/// Trash. A disk that is not connected does not tell. `first` when the record has the name of
/// its place, another photo may be there otherwise.
fn is_gone(h: &Head, first: bool) -> Gone {
    let old = Path::new(OsStr::from_bytes(&h.path));
    let near = old
        .ancestors()
        .skip(1)
        .find_map(|a| Some((a, std::fs::metadata(a).ok()?)));
    let Some((place, near)) = near else {
        return Gone::No;
    };
    // The disk is not connected. Another card may have its name.
    let other = h.disk.is_some() && disk(place) != h.disk;
    if other || old.starts_with("/Volumes") && h.disk.is_none() {
        return Gone::No;
    }
    if first && !missing(std::fs::symlink_metadata(old)) {
        return Gone::No;
    }
    match number_is_missing(&near, h.stamp.inode) {
        Some(true) => Gone::Yes,
        None if first => Gone::From(near.dev()),
        _ => Gone::No,
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Gone {
    Yes,
    /// It may be in the Trash or renamed on this disk, which cannot tell. Files on other disks
    /// may still be it.
    From(u64),
    No,
}

fn missing(r: std::io::Result<std::fs::Metadata>) -> bool {
    r.is_err_and(|e| e.kind() == ErrorKind::NotFound)
}

/// Whether nothing has this number on the disk with `near`. None when the disk cannot be asked.
fn number_is_missing(near: &std::fs::Metadata, inode: u64) -> Option<bool> {
    let by_number = |inode: u64| std::fs::metadata(format!("/.vol/{}/{inode}", near.dev()));
    by_number(near.ino()).ok()?;
    Some(inode != 0 && missing(by_number(inode)))
}

/// The file that had this place and number is nowhere on the disk. When the disk cannot tell, it
/// probably gives out new numbers. Worker threads only.
pub fn is_replaced(p: &Path, old: Stamp) -> bool {
    std::fs::metadata(p)
        .is_ok_and(|m| m.ino() != old.inode && number_is_missing(&m, old.inode) != Some(false))
}

/// The number that a disk has for its whole life. Worker threads only.
pub fn disk(p: &Path) -> Option<u128> {
    let s = file_system(p)?;
    if s.f_flags & libc::MNT_LOCAL as u32 == 0 {
        // Folders in the network have no number, only an address.
        let from = unsafe { std::ffi::CStr::from_ptr(s.f_mntfromname.as_ptr()) };
        return Some(svif_core::history::number(from.to_bytes()));
    }
    let mut ask: libc::attrlist = unsafe { std::mem::zeroed() };
    ask.bitmapcount = libc::ATTR_BIT_MAP_COUNT;
    ask.volattr = libc::ATTR_VOL_INFO | libc::ATTR_VOL_UUID;
    // The length of the answer comes first.
    let mut answer = [0u8; 20];
    let r = unsafe {
        libc::getattrlist(
            s.f_mntonname.as_ptr(),
            (&raw mut ask).cast(),
            answer.as_mut_ptr().cast(),
            answer.len(),
            0,
        )
    };
    let id = u128::from_be_bytes(answer[4..].try_into().ok()?);
    (r == 0 && u32::from_ne_bytes(answer[..4].try_into().ok()?) == 20 && id != 0).then_some(id)
}

fn file_system(p: &Path) -> Option<libc::statfs> {
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statfs(c.as_ptr(), &mut s) } == 0).then_some(s)
}

/// The file got to its place after that time. A copy that was always there is another photo.
fn came_after(p: &Path, t: SystemTime) -> bool {
    let Ok(m) = std::fs::metadata(p) else { return false };
    let changed = UNIX_EPOCH + Duration::new(m.ctime().max(0) as u64, m.ctime_nsec() as u32);
    changed > t || m.created().is_ok_and(|c| c > t) || !keeps_changes(p)
}

/// Whether the disk knows when a file got there. The simple ones of cards and sticks do not.
fn keeps_changes(p: &Path) -> bool {
    let Some(s) = file_system(p) else { return true };
    let kind = unsafe { std::ffi::CStr::from_ptr(s.f_fstypename.as_ptr()) };
    !matches!(kind.to_bytes(), b"exfat" | b"msdos")
}

/// Everything in the file, when it still has this stamp. Reads it whole, worker threads only.
pub fn content_hash(p: &Path, s: Stamp) -> Option<ContentHash> {
    static KNOWN: Mutex<Option<HashMap<PathBuf, (Stamp, ContentHash)>>> = Mutex::new(None);
    if let Some((_, h)) = locked(&KNOWN)
        .as_ref()
        .and_then(|k| k.get(p))
        .filter(|k| k.0 == s)
    {
        // Nobody may have written it since then.
        return stamp_of(p).filter(|n| *n == s).map(|_| *h);
    }
    let mut f = std::fs::File::open(p).ok()?;
    let as_wanted = |f: &std::fs::File| {
        let m = f.metadata().ok()?;
        // Not here yet, the system would download it.
        let away = std::os::darwin::fs::MetadataExt::st_flags(&m) & SF_DATALESS != 0;
        let now = stamp(&FoundFile::new(p.to_path_buf(), Some(&m)));
        (m.is_file() && !away && now.may_be(&s)).then_some(())
    };
    as_wanted(&f)?;
    let mut sha = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        match f.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => sha.add(&buffer[..n]),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    as_wanted(&f)?;
    let h = sha.finish();
    let mut known = locked(&KNOWN);
    let known = known.get_or_insert_default();
    if known.len() >= 4096 {
        known.clear();
    }
    known.insert(p.to_path_buf(), (s, h));
    Some(h)
}

const SF_DATALESS: u32 = 0x4000_0000;

/// SHA-256 of the system, it uses the processor well. The layout is from CommonDigest.h.
#[repr(C)]
struct Sha256 {
    count: [u32; 2],
    hash: [u32; 8],
    wait: [u32; 16],
}

unsafe extern "C" {
    fn CC_SHA256_Init(c: *mut Sha256) -> i32;
    fn CC_SHA256_Update(c: *mut Sha256, data: *const std::ffi::c_void, len: u32) -> i32;
    fn CC_SHA256_Final(out: *mut u8, c: *mut Sha256) -> i32;
}

impl Sha256 {
    fn new() -> Sha256 {
        let mut s = Sha256 {
            count: [0; 2],
            hash: [0; 8],
            wait: [0; 16],
        };
        unsafe { CC_SHA256_Init(&mut s) };
        s
    }

    /// Less than 4 GB at once.
    fn add(&mut self, b: &[u8]) {
        unsafe { CC_SHA256_Update(self, b.as_ptr().cast(), b.len() as u32) };
    }

    fn finish(mut self) -> ContentHash {
        let mut out = [0; 32];
        unsafe { CC_SHA256_Final(out.as_mut_ptr(), &mut self) };
        ContentHash(out)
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
    // What was put aside, and what a write that never ended left behind.
    let aside = files(dir, &format!(".{ASIDE}"));
    for (n, t) in aside.into_iter().chain(files(dir, ".tmp")) {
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
    fn hashes_are_those_of_sha_256() {
        let place = Place::new("hash");
        let hex = |h: ContentHash| h.0.map(|b| format!("{b:02x}")).concat();
        let a = place.photo("a.jpg", "abc");
        let h = content_hash(&a.path, stamp(&a)).unwrap();
        assert_eq!(
            hex(h),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(content_hash(&a.path, stamp(&a)), Some(h));
        let other = place.photo("a.jpg", "abcd");
        assert_eq!(content_hash(&a.path, stamp(&a)), None);
        assert_ne!(content_hash(&a.path, stamp(&other)), Some(h));
        // More than one piece.
        let long = place.photo("long.jpg", &"a".repeat(3 << 20));
        let mut whole = Sha256::new();
        whole.add("a".repeat(3 << 20).as_bytes());
        assert_eq!(content_hash(&long.path, stamp(&long)), Some(whole.finish()));
    }

    fn find(dir: &Path, files: &[FoundFile]) -> Vec<Remembered> {
        let mut out = vec![];
        arrived(dir, files, &|| true, &mut |r| out.push(r));
        out
    }

    #[test]
    fn a_photo_with_a_new_number_is_known_by_its_content() {
        let place = Place::new("arrived");
        let dir = place.dir();
        let a = place.photo("a.jpg", "first");
        let hashed = |f: &FoundFile| {
            let mut p = past(f);
            p.hash = content_hash(&f.path, p.stamp);
            assert!(p.hash.is_some());
            p
        };
        // Copying keeps the time, as the Finder does.
        let copy = |from: &FoundFile, to: &Path| {
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::copy(&from.path, to).unwrap();
            let o = std::fs::File::options().write(true).open(to).unwrap();
            o.set_modified(from.modified.unwrap()).unwrap();
            found(to)
        };
        let early = copy(&a, &place.0.join("early/x.jpg"));
        std::thread::sleep(Duration::from_millis(20));
        let p = hashed(&a);
        assert!(write(&dir, &[(a.path.clone(), Some(p.clone()))], 1));
        std::thread::sleep(Duration::from_millis(20));
        let b = copy(&a, &place.0.join("new/b.jpg"));
        assert!(a.inode != b.inode && load(&dir, std::slice::from_ref(&b)).is_empty());
        // The first one is still there, or somewhere else on its disk.
        assert!(find(&dir, std::slice::from_ref(&b)).is_empty());
        let away = place.0.join("away.jpg");
        std::fs::rename(&a.path, &away).unwrap();
        assert!(find(&dir, std::slice::from_ref(&b)).is_empty());
        std::fs::remove_file(&away).unwrap();
        // This one was there before the changes.
        assert!(find(&dir, std::slice::from_ref(&early)).is_empty());
        // Another photo of the same size and time.
        let other = place.photo("other.jpg", "FIRST");
        let o = std::fs::File::options().write(true).open(&other.path).unwrap();
        o.set_modified(a.modified.unwrap()).unwrap();
        let l = find(&dir, &[found(&other.path), b.clone()]);
        assert_eq!((l.len(), &l[0].path, &l[0].past), (1, &b.path, &p));
        assert_eq!(
            l[0].fit,
            Fit::Arrived(Some(a.path.clone()), stamp(&b), disk(&b.path))
        );
        assert!(disk(&b.path).is_some());
        // Two that are the same, nobody knows which one is meant.
        let c = copy(&b, &place.0.join("new/c.jpg"));
        assert!(find(&dir, &[b.clone(), c.clone()]).is_empty());
        std::fs::remove_file(&c.path).unwrap();
        // Without the time only a file of the same name is read.
        let late = SystemTime::now() + Duration::from_secs(100);
        for (n, count) in [("c.jpg", 0), ("A.JPG", 1)] {
            let f = copy(&b, &place.0.join("late").join(n));
            let o = std::fs::File::options().write(true).open(&f.path).unwrap();
            o.set_modified(late).unwrap();
            assert_eq!(find(&dir, &[found(&f.path)]).len(), count, "{n}");
        }
        // Nothing is looked for when the user is elsewhere.
        arrived(&dir, std::slice::from_ref(&b), &|| false, &mut |_| panic!());
        // A disk that is not connected.
        let far = Path::new("/Volumes/svif-no-such-disk/a.jpg").to_path_buf();
        assert!(write(
            &dir,
            &[(a.path.clone(), None), (far.clone(), Some(p.clone()))],
            2
        ));
        assert!(find(&dir, std::slice::from_ref(&b)).is_empty());
        assert!(write(&dir, &[(far, None), (a.path.clone(), Some(p.clone()))], 3));

        // Another card may have the same name. The system disk is there as a link, other disks are
        // left alone.
        let all = std::fs::read_dir("/Volumes").unwrap().flatten().map(|e| e.path());
        let mut system = all.filter(|p| std::fs::read_link(p).is_ok_and(|l| l == Path::new("/")));
        if let Some(root) = system.next() {
            let gone = root.join("svif-no-such-folder/a.jpg");
            for (d, count) in [(None, 0), (Some(1), 0), (disk(&root), 1)] {
                let mut p = p.clone();
                p.disk = d;
                // Nothing has this number.
                p.stamp.inode = u64::MAX >> 2;
                let jobs = [(a.path.clone(), None), (gone.clone(), Some(p))];
                assert!(write(&dir, &jobs, 3));
                let new = copy(&b, &place.0.join("card/b.jpg"));
                assert_eq!(find(&dir, &[new]).len(), count, "{d:?}");
            }
            assert!(write(&dir, &[(gone, None), (a.path.clone(), Some(p.clone()))], 3));
        }

        // The photo came back with a new number and was changed before it was compared. What is
        // left under the second name does not give the changes to a copy.
        let back = copy(&b, &a.path);
        assert!(back.inode != a.inode && is_replaced(&back.path, stamp(&a)));
        assert!(!is_replaced(&back.path, stamp(&b)) && !is_replaced(&back.path, stamp(&back)));
        assert!(write(&dir, &[(a.path.clone(), Some(hashed(&back)))], 3));
        assert_eq!(records(&dir).len(), 2);
        let new = copy(&b, &place.0.join("new/e.jpg"));
        assert!(find(&dir, std::slice::from_ref(&new)).is_empty());
        // And does not stand in the way when the photo really moves.
        std::fs::remove_file(&back.path).unwrap();
        assert_eq!(find(&dir, &[new]).len(), 1);
        // It is not left at all when the numbers were compared.
        let mut q = hashed(&b);
        q.waited = Some(p.stamp);
        assert!(write(&dir, &[(a.path.clone(), Some(q))], 3));
        assert!(write(&dir, &[(a.path.clone(), Some(p.clone()))], 3));
        for n in records(&dir).keys().filter(|n| n.starts_with("moved-")) {
            std::fs::remove_file(dir.join(n)).unwrap();
        }

        // Another photo took the name and has its own record.
        let new = place.photo("a.jpg", "something new");
        assert!(write(&dir, &[(new.path.clone(), Some(past(&new)))], 4));
        assert_eq!(records(&dir).len(), 2);
        let b = copy(&b, &place.0.join("new/d.jpg"));
        assert!(find(&dir, std::slice::from_ref(&b)).is_empty());
        // Until that photo has no changes any more.
        assert!(write(&dir, &[(new.path.clone(), None)], 5));
        let l = find(&dir, std::slice::from_ref(&b));
        assert_eq!(
            (l.len(), &l[0].fit),
            (1, &Fit::Arrived(None, stamp(&b), disk(&b.path)))
        );
        // Written with its new place, the record does not wait any more.
        let mut p = p.clone();
        p.waited = Some(p.stamp);
        p.stamp = stamp(&b);
        assert!(write(&dir, &[(b.path.clone(), Some(p))], 6));
        assert_eq!(records(&dir).len(), 1);
        assert_eq!(load(&dir, &[b])[0].fit, Fit::Same);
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
