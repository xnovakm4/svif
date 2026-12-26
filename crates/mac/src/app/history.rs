//! The history of changes: going back and forth, and keeping it for the next start.

use super::*;
use crate::memory::{self, Fit, Remembered};
use crate::save::{Press, Work};
use std::collections::VecDeque;
use svif_core::history::{ContentHash, Past, Pushed, Stamp};
use svif_core::lang::tr;
use svif_core::retouch::Stroke;

/// More is not needed to know the order, photos have their own steps.
const STEPS: usize = 1000;
/// How long changes wait to be written together.
const WRITE_DELAY: f64 = 1.0;
/// The next attempt after a failure.
const WRITE_AGAIN: f64 = 15.0;

/// What was done since the start, in this order.
#[derive(Clone, PartialEq)]
pub enum Step {
    /// The last file in `Model::trashed`.
    Trash,
    /// One more step in the history of this photo.
    Edit(PathBuf),
}

/// Reading whole files to know them by their content. One after another, nobody waits for it.
#[derive(Default)]
pub struct Closer {
    /// Photos whose changes may belong to another version, or to another photo.
    unsure: VecDeque<PathBuf>,
    /// Changed photos that have no hash yet.
    unread: HashSet<PathBuf>,
    /// Files of this folder may have come from elsewhere.
    arrivals: bool,
    busy: bool,
    /// Found for a photo that was just being cropped or painted.
    waiting: Vec<Remembered>,
    /// These versions were read already, to compare them or not, and it did not help.
    tried: HashMap<(PathBuf, bool), Stamp>,
    /// The user went to another folder.
    left: Arc<AtomicBool>,
}

enum Closely {
    /// With the older stamp when it is to be compared.
    Photo(PathBuf, Stamp, Option<Stamp>),
    Folder(Vec<FoundFile>, Arc<AtomicBool>),
}

/// What was found out about a photo with this stamp.
struct Read {
    path: PathBuf,
    stamp: Stamp,
    hash: Option<ContentHash>,
    disk: Option<u128>,
    /// The stamp of an older file that is nowhere now.
    replaced: Option<Stamp>,
    compare: bool,
}

impl Closer {
    pub fn leave(&mut self) {
        self.left.store(true, Ordering::Relaxed);
        self.left = Arc::default();
        self.arrivals = false;
        self.waiting.clear();
    }

    pub fn look_for_arrivals(&mut self) {
        self.arrivals = true;
    }
}

impl Model {
    /// All changes of photos go through here, so that they can be taken back.
    pub(super) fn set_edit(&mut self, path: PathBuf, after: Edit, gesture: u64) {
        let file = match self.list.current().filter(|c| c.file.path == path) {
            Some(c) => Some(&c.file),
            None => self.all.iter().find(|f| f.path == path),
        };
        let stamp = file.map(memory::stamp).unwrap_or_default();
        // What was done to another version of the file stays among the steps.
        let older = self.outdated.remove(&path);
        let past = self
            .history
            .entry(path.clone())
            .or_insert_with(|| Past::new(stamp));
        // What the user sees now is what the change was made for.
        if file.is_some() && (stamp.inode != 0 || !past.stamp.same_content(&stamp)) {
            past.set_stamp(stamp);
        }
        let unread = past.hash.is_none();
        let pushed = past.push(after, gesture);
        match pushed {
            Pushed::Nothing => {
                if let Some(p) = older {
                    self.history.remove(&path);
                    self.outdated.insert(path, p);
                }
                return;
            }
            Pushed::Joined => {}
            Pushed::Cancelled => self.forget_last(&path),
            Pushed::New => {
                if self.steps.len() >= STEPS {
                    // A file in the Trash has to stay in its place.
                    let i = self.steps.iter().position(|s| *s != Step::Trash);
                    i.map(|i| self.steps.remove(i));
                }
                self.steps.push(Step::Edit(path.clone()));
            }
        }
        if let Some(p) = older
            && let Some(past) = self.history.get_mut(&path)
        {
            past.follow(p);
        }
        self.undone.clear();
        if unread {
            self.closer.unread.insert(path.clone());
        }
        self.adopt_present(path);
    }

    /// The version of the file that its changes were made for, or that is on screen.
    fn seen(&self, path: &Path) -> Option<Stamp> {
        let listed = match self.list.current().filter(|c| c.file.path == path) {
            Some(c) => Some(&c.file),
            None => self.all.iter().find(|f| f.path == path),
        };
        let listed = listed.map(memory::stamp);
        let made_for = self
            .history
            .get(path)
            .filter(|_| self.edits.contains_key(path))
            .map(|p| p.stamp)
            .filter(|s| (s.size, s.modified) != (0, 0));
        match (made_for, listed) {
            // Its number may be older, see `memory::load`.
            (Some(s), l) => Some(Stamp {
                inode: l.map_or(0, |l| l.inode),
                ..s
            }),
            (None, l) => l,
        }
    }

    /// What to make a picture from. Has to be asked for at once, the user may go elsewhere.
    pub(super) fn work(&self, from: &Path, edit: Edit) -> Work {
        Work {
            from: from.to_path_buf(),
            seen: self.seen(from),
            edit,
        }
    }

    /// `edits` hold the present state of the history.
    fn adopt_present(&mut self, path: PathBuf) {
        self.known.insert(path.clone());
        self.must_write(path.clone());
        match self.history.get(&path).map(Past::now) {
            Some(e) if !e.is_empty() => self.edits.insert(path, e.clone()),
            _ => self.edits.remove(&path),
        };
    }

    pub(super) fn must_write(&mut self, path: PathBuf) {
        self.unwritten.insert(path);
        if self.write_at.is_none() {
            self.write_at = Some(now() + WRITE_DELAY);
        }
    }

    fn forget_last(&mut self, path: &Path) {
        let last = |s: &Step| matches!(s, Step::Edit(p) if p == path);
        if let Some(i) = self.steps.iter().rposition(last) {
            self.steps.remove(i);
        }
    }

    /// Undo does not come back to this photo from elsewhere.
    fn forget_steps(&mut self, path: &Path) {
        self.steps.retain(|s| !matches!(s, Step::Edit(p) if p == path));
        self.undone.retain(|p| p != path);
    }

    /// The changes are in a copy, the photo is as it was. Its steps can still be gone back to.
    pub(super) fn changes_saved(&mut self, path: &Path) {
        self.forget_steps(path);
        if let Some(p) = self.history.get_mut(path) {
            p.push(Edit::default(), 0);
            self.adopt_present(path.to_path_buf());
        }
    }

    /// Nothing of what was done fits the file any more.
    pub(super) fn forget_history(&mut self, path: &Path) {
        self.forget_steps(path);
        self.outdated.remove(path);
        self.history.remove(path);
        // A record may be there also when nothing of it was read.
        self.adopt_present(path.to_path_buf());
    }

    /// The photo goes to the Trash. Its record stays, somebody may put the file back.
    pub(super) fn take_history(&mut self, path: &Path) -> Option<Past> {
        self.edits.remove(path);
        self.known.remove(path);
        self.history.remove(path)
    }

    pub(super) fn return_history(&mut self, path: PathBuf, past: Option<Past>) {
        if let Some(p) = past {
            self.history.insert(path.clone(), p);
            self.adopt_present(path);
        }
    }

    pub(super) fn replace_stroke(&mut self, path: &Path, old: &Arc<Stroke>, new: &Arc<Stroke>) {
        if let Some(p) = self.history.get_mut(path) {
            p.replace_stroke(old, new);
            self.adopt_present(path.to_path_buf());
        }
    }

    fn is_here(&self, p: &Path) -> bool {
        // Most steps of other folders end here, without going through all files.
        (self.fixed || self.folder.as_deref() == p.parent()) && self.all.iter().any(|f| f.path == p)
    }

    fn at(&self, p: &Path) -> Option<(usize, usize)> {
        self.history.get(p).map(|h| (h.at(), h.states().len()))
    }

    fn can_go_back(&self, p: &Path) -> bool {
        self.at(p).is_some_and(|(at, _)| at > 0)
    }

    fn can_go_forward(&self, p: &Path) -> bool {
        self.at(p).is_some_and(|(at, n)| at + 1 < n)
    }

    fn here(&self) -> Option<&Path> {
        let c = self.list.current().filter(|_| self.marked().is_none());
        c.map(|c| c.file.path.as_path())
    }

    /// The last step that has to do with this folder.
    fn last_step(&self) -> Option<usize> {
        self.steps.iter().rposition(|s| match s {
            Step::Trash => true,
            Step::Edit(p) => self.is_here(p) && self.can_go_back(p),
        })
    }

    /// What to take back: the last step, else a step of this photo from an earlier start.
    fn next_back(&self) -> Option<Step> {
        let last = self.last_step().map(|i| self.steps[i].clone());
        let earlier = || self.here().filter(|p| self.can_go_back(p));
        last.or_else(|| earlier().map(|p| Step::Edit(p.to_path_buf())))
    }

    fn next_forward(&self) -> Option<PathBuf> {
        let good = |p: &&PathBuf| self.is_here(p) && self.can_go_forward(p);
        let last = self.undone.iter().rev().find(good).cloned();
        let earlier = || self.here().filter(|p| self.can_go_forward(p));
        last.or_else(|| earlier().map(Path::to_path_buf))
    }

    pub(super) fn can_undo(&self) -> bool {
        !self.trashing.is_empty() || self.next_back().is_some()
    }

    pub(super) fn can_redo(&self) -> bool {
        self.next_forward().is_some()
    }

    /// Another state from the history, and the order of steps follows.
    fn go_in_history(&mut self, path: &Path, to: usize) {
        let Some(p) = self.history.get_mut(path) else {
            return;
        };
        let from = p.at();
        p.go(to);
        for _ in to..from {
            self.forget_last(path);
            self.undone.push(path.to_path_buf());
        }
        for _ in from..to {
            if let Some(i) = self.undone.iter().rposition(|p| p == path) {
                self.undone.remove(i);
            }
            self.steps.push(Step::Edit(path.to_path_buf()));
        }
        self.adopt_present(path.to_path_buf());
    }

    /// Photos of this folder with changes that are not saved, in the order of the folder.
    pub(super) fn changed_here(&self) -> impl Iterator<Item = &FoundFile> {
        let any = !self.edits.is_empty();
        self.all
            .iter()
            .filter(move |f| any && self.edits.contains_key(&f.path))
    }

    /// Another program wrote these files. The changes wait until the user decides. True when
    /// there were some.
    fn set_outdated_aside(&mut self) -> bool {
        let busy = self.held();
        // Photos of the same size and time may have exchanged their names.
        // A disk may give out its numbers again, so the number alone does not tell.
        let known = self.all.iter().map(|f| (&f.path, memory::stamp(f)));
        let known = known.chain(self.history.iter().map(|(path, p)| (path, p.stamp)));
        let mut owners: HashMap<u64, Vec<(&PathBuf, Stamp)>> = HashMap::new();
        for k in known.filter(|k| k.1.inode != 0) {
            owners.entry(k.1.inode).or_default().push(k);
        }
        let elsewhere = |inode: u64, path: &PathBuf, now: &Stamp| {
            let mut all = owners.get(&inode).into_iter().flatten();
            all.any(|(p, s)| *p != path && s.same_content(now))
        };
        let stale: Vec<PathBuf> = self
            .all
            .iter()
            .filter(|f| busy != Some(&f.path))
            .filter(|f| {
                self.history.get(&f.path).is_some_and(|p| {
                    let now = memory::stamp(f);
                    let another =
                        elsewhere(p.stamp.inode, &f.path, &now) || elsewhere(now.inode, &f.path, &now);
                    !p.stamp.same_content(&now) || !p.stamp.may_be(&now) && another
                })
            })
            .map(|f| f.path.clone())
            .collect();
        for path in &stale {
            self.set_aside(path);
        }
        !stale.is_empty()
    }

    pub(super) fn set_aside(&mut self, path: &Path) {
        self.forget_steps(path);
        if let Some(past) = self.take_history(path) {
            // Not read again from the disk.
            self.known.insert(path.to_path_buf());
            self.outdated.insert(path.to_path_buf(), past);
        }
    }

    pub(super) fn adopt_remembered(&mut self, all: Vec<Remembered>) {
        let mut found = vec![];
        for Remembered { path, mut past, fit } in all {
            match fit {
                Fit::Moved(_) | Fit::Arrived(Some(_), ..) => {
                    let (old, arrived) = match fit {
                        Fit::Moved(old) => (old, None),
                        Fit::Arrived(Some(old), s, disk) => (old, Some((s, disk))),
                        _ => continue,
                    };
                    let waits = self.outdated.contains_key(&old);
                    // Forgotten since the record was read.
                    if self.known.contains(&old) && !self.history.contains_key(&old) && !waits {
                        continue;
                    }
                    // Another photo may already have the old name, when the record was read
                    // again before the disk got the new ones.
                    let own = |p: &Past| p.stamp.may_be(&past.stamp);
                    let live = self.history.get(&old).is_some_and(own);
                    let aside = self.outdated.get(&old).is_some_and(own);
                    if live {
                        self.forget_steps(&old);
                        past = self.take_history(&old).unwrap_or(past);
                    } else if aside {
                        past = self.outdated.remove(&old).unwrap_or(past);
                    }
                    if let Some((s, disk)) = arrived {
                        past.stamp = s;
                        past.disk = disk;
                    }
                    self.must_write(old);
                    self.must_write(path.clone());
                }
                Fit::Displaced if self.known.contains(&path) && !self.history.contains_key(&path) => continue,
                Fit::Displaced => self.must_write(path.clone()),
                Fit::Arrived(None, s, disk) => {
                    past.disk = disk;
                    past.waited = Some(past.stamp);
                    past.stamp = s;
                    self.must_write(path.clone());
                }
                _ if self.known.contains(&path) || self.history.contains_key(&path) => continue,
                Fit::Changed => {
                    self.outdated.insert(path, past);
                    continue;
                }
                // It can be recognized after renaming only with its number.
                Fit::Same if past.stamp.inode == 0 => self.must_write(path.clone()),
                Fit::Same => {}
            }
            found.push((path, past));
        }
        // Only now, photos may have exchanged their names.
        for (path, past) in found {
            // Changed before its steps were found. The present state stays.
            if let Some(newer) = self.history.get_mut(&path)
                && newer.stamp.may_be(&past.stamp)
            {
                newer.waited = newer.waited.or(past.waited);
                newer.follow(past);
                continue;
            }
            // What was there belongs to another photo that looks the same.
            self.forget_steps(&path);
            self.outdated.remove(&path);
            self.known.insert(path.clone());
            if past.now().is_empty() {
                self.edits.remove(&path);
            } else {
                self.edits.insert(path.clone(), past.now().clone());
            }
            self.history.insert(path, past);
        }
        self.set_outdated_aside();
    }

    /// Whether the content has to tell if the changes belong to this file.
    fn is_unsure(&self, f: &FoundFile) -> bool {
        let now = memory::stamp(f);
        let unsure = match (self.history.get(&f.path), self.outdated.get(&f.path)) {
            (Some(p), _) => p.hash.is_some() && p.stamp.same_content(&now) && !p.stamp.may_be(&now),
            // Changes made for just this version are here because they do not fit it.
            (None, Some(p)) => p.hash.is_some() && p.stamp.size == now.size && !p.stamp.may_be(&now),
            (None, None) => false,
        };
        unsure && self.closer.tried.get(&(f.path.clone(), true)) != Some(&now)
    }

    /// The photo that is just being cropped, painted or changed by a slider.
    fn held(&self) -> Option<&Path> {
        let busy = !self.is_free() || self.dragging;
        self.list.current().filter(|_| busy).map(|c| c.path())
    }

    fn find_unsure(&mut self) {
        let here = self.here().map(Path::to_path_buf);
        let held = self.held();
        let unsure = self.all.iter().filter(|f| self.is_unsure(f));
        let unsure = unsure.filter(|f| held != Some(&f.path));
        let mut unsure: VecDeque<PathBuf> = unsure.map(|f| f.path.clone()).collect();
        // The one on screen first.
        if let Some(i) = unsure.iter().position(|p| Some(p) == here.as_ref()) {
            unsure.swap(0, i);
        }
        self.closer.unsure = unsure;
    }

    /// `remember` is whether the changes are kept on the disk.
    fn next_closely(&mut self, remember: bool) -> Option<Closely> {
        while let Some(path) = self.closer.unsure.pop_front() {
            let file = self.all.iter().find(|f| f.path == path);
            if let Some(f) = file.filter(|f| self.is_unsure(f)) {
                let past = self.history.get(&path).or_else(|| self.outdated.get(&path));
                let now = memory::stamp(f);
                return past.map(|p| Closely::Photo(path, now, Some(p.stamp)));
            }
        }
        if !remember {
            return None;
        }
        // Records of older versions have no hash. They get it when the photo is seen again.
        let here = self.here().map(Path::to_path_buf);
        let unread = here.into_iter().chain(std::mem::take(&mut self.closer.unread));
        let mut unread: Vec<PathBuf> = unread.collect();
        let mut next = None;
        while let Some(path) = unread.pop() {
            let past = self
                .history
                .get(&path)
                .filter(|p| p.hash.is_none() && !p.is_blank());
            let Some(stamp) = past.map(|p| p.stamp) else {
                continue;
            };
            // Another version may already be there.
            let listed = self.all.iter().find(|f| f.path == path).map(memory::stamp);
            let sure = listed.is_none_or(|l| l == stamp) && stamp.modified != 0;
            if sure && self.closer.tried.get(&(path.clone(), false)) != Some(&stamp) {
                next = Some(Closely::Photo(path, stamp, None));
                break;
            }
        }
        self.closer.unread.extend(unread);
        if next.is_none() && self.listed && std::mem::take(&mut self.closer.arrivals) {
            next = Some(Closely::Folder(self.all.clone(), self.closer.left.clone()));
        }
        next
    }

    /// The file with this stamp was read. True when the photo has other changes now.
    fn read_closely(&mut self, r: &Read) -> bool {
        let (path, stamp, compare) = (r.path.as_path(), r.stamp, r.compare);
        let tried = |m: &mut Model| {
            m.closer.tried.insert((path.to_path_buf(), compare), stamp);
        };
        let Some(hash) = r.hash else {
            tried(self);
            return false;
        };
        if !compare {
            if let Some(p) = self.history.get_mut(path).filter(|p| p.stamp == stamp) {
                p.hash = Some(hash);
                p.disk = r.disk;
                self.must_write(path.to_path_buf());
            }
            return false;
        }
        let listed = self.all.iter().find(|f| f.path == path);
        if !listed.is_some_and(|f| memory::stamp(f) == stamp && self.is_unsure(f)) {
            return false;
        }
        // Not under the hands of the user. It is compared again after that.
        if self.held() == Some(path) {
            return false;
        }
        let aside = !self.history.contains_key(path);
        let past = self.history.get_mut(path).or_else(|| self.outdated.get_mut(path));
        let Some(p) = past else { return false };
        match (p.hash == Some(hash), aside) {
            (true, _) => {
                // Only the time or the number is new.
                if r.replaced == Some(p.stamp) {
                    p.waited = r.replaced;
                }
                p.stamp = stamp;
                p.disk = r.disk;
                if aside {
                    let p = self.outdated.remove(path);
                    self.return_history(path.to_path_buf(), p);
                } else {
                    self.must_write(path.to_path_buf());
                }
                aside
            }
            (false, true) => {
                tried(self);
                false
            }
            // Another photo that looks the same.
            (false, false) => {
                tried(self);
                self.set_aside(path);
                true
            }
        }
    }

    /// The memory was off and photos may have been changed without it.
    fn adopt_older(&mut self, all: Vec<Remembered>) {
        let mut other = vec![];
        for r in all {
            let exact = matches!(r.fit, Fit::Same | Fit::Changed);
            let mine = self.history.get_mut(&r.path);
            match mine.or_else(|| self.outdated.get_mut(&r.path)).filter(|_| exact) {
                Some(p) => p.follow(r.past),
                None => other.push(r),
            }
        }
        self.adopt_remembered(other);
    }

    /// The latest changes of a photo, wherever they wait.
    fn past_of(&self, path: &Path) -> Option<&Past> {
        let trashed = || self.trashed.iter().rev().find(|u| u.file.original == path);
        self.history
            .get(path)
            .or_else(|| self.outdated.get(path))
            // Not for a new file that got the name of one in the Trash.
            .or_else(|| {
                trashed()
                    .filter(|_| !self.known.contains(path))
                    .and_then(|u| u.past.as_ref())
            })
    }

    /// Changes that quitting would lose when they are not remembered.
    pub(super) fn precious(&self) -> usize {
        let aside = self.outdated.values().map(Past::now);
        self.edits
            .values()
            .chain(aside)
            .filter(|e| e.is_precious())
            .count()
    }
}

impl App {
    // ---- Going back and forth -------------------------------------------------------------------

    pub(super) fn undo(&'static self) {
        let step = {
            let mut m = self.m.borrow_mut();
            if !m.trashing.is_empty() {
                m.undo_next = true;
                return;
            }
            let step = m.next_back();
            if step == Some(Step::Trash)
                && let Some(i) = m.last_step()
            {
                m.steps.remove(i);
            }
            step
        };
        match step {
            None => self.hud(tr().nothing_to_undo),
            Some(Step::Trash) => self.untrash(),
            Some(Step::Edit(path)) => {
                let at = self.m.borrow().at(&path).map_or(0, |a| a.0);
                self.go_to_state(path, at.saturating_sub(1), tr().undo);
            }
        }
    }

    pub(super) fn redo(&'static self) {
        let Some(path) = self.m.borrow().next_forward() else {
            return self.hud(tr().nothing_to_redo);
        };
        let at = self.m.borrow().at(&path).map_or(0, |a| a.0);
        self.go_to_state(path, at + 1, tr().redo);
    }

    /// Goes to the photo, a change nobody sees would be confusing.
    fn go_to_state(&'static self, path: PathBuf, to: usize, what: &str) {
        self.end_crop();
        self.forget_chosen();
        let here = {
            let mut m = self.m.borrow_mut();
            let m = &mut *m;
            let current = m.here() == Some(&path);
            let shown = m.shown.as_ref().filter(|_| current && !m.grid);
            // An older state may belong to another version of the file.
            let state = m.history.get(&path).and_then(|p| p.states().get(to));
            let fits = shown.is_none_or(|s| {
                let image = s.picture.orientation.apply(s.picture.stored);
                state.is_some_and(|e| e.suits(image))
            });
            let here = shown.is_some();
            if fits {
                m.go_in_history(&path, to);
                m.refined = None;
                Some(here)
            } else {
                None
            }
        };
        match here {
            None => return self.message(tr().edits_misfit, false),
            Some(true) => self.edit_shown(0.0, false),
            Some(false) => {
                {
                    // It is placed again with the changed size.
                    let mut m = self.m.borrow_mut();
                    m.shown = None;
                    m.refined = None;
                }
                self.show_hidden(&path);
            }
        }
        self.refresh_strip();
        self.hud(what);
    }

    /// The panel with steps: go to the one with this number.
    pub fn go_to_step(&'static self, i: usize) {
        let (path, name) = {
            let m = self.m.borrow();
            let Some(path) = m.here().map(Path::to_path_buf) else {
                return;
            };
            let Some(p) = m.history.get(&path).filter(|p| p.at() != i) else {
                return;
            };
            (path, p.names().get(i).cloned())
        };
        if let Some(n) = name {
            self.go_to_state(path, i, &n);
        }
    }

    pub(super) fn toggle_history(&'static self) {
        let on = !self.m.borrow().history_open;
        if on && !self.see_photo() {
            return;
        }
        self.m.borrow_mut().history_open = on;
        self.ui.history.show_present();
        self.ui.help.view.setHidden(true);
        self.sync_panels();
    }

    /// The panel shows the steps of the photo on screen.
    pub(super) fn sync_history(&'static self) {
        if !self.ui.history.slide.open.get() {
            return;
        }
        let (names, at) = {
            let m = self.m.borrow();
            match m.here().and_then(|p| m.history.get(p)) {
                Some(p) => (p.names(), p.at()),
                None => (vec![tr().history_original.to_string()], 0),
            }
        };
        if self.ui.history.set(&names, at) {
            self.place_history();
        }
    }

    // ---- Remembering ----------------------------------------------------------------------------

    /// Next to the settings.
    fn remembered(&self) -> PathBuf {
        self.settings.with_file_name("edits")
    }

    /// None when nothing should be remembered.
    pub(super) fn memory(&self) -> Option<PathBuf> {
        self.cfg(|c| c.remember_edits).then(|| self.remembered())
    }

    fn jobs(&self) -> (Vec<memory::Job>, u64) {
        let mut m = self.m.borrow_mut();
        let m = &mut *m;
        m.write_at = None;
        m.writing += 1;
        let paths = std::mem::take(&mut m.unwritten);
        let jobs = paths.into_iter().map(|p| {
            let past = m.past_of(&p).filter(|h| !h.is_blank()).cloned();
            (p, past)
        });
        (jobs.collect(), m.writing)
    }

    fn write_again(&self, jobs: Vec<memory::Job>) {
        let mut m = self.m.borrow_mut();
        m.unwritten.extend(jobs.into_iter().map(|j| j.0));
        m.write_at = Some(now() + WRITE_AGAIN);
    }

    pub(super) fn write_edits(&'static self) {
        let Some(dir) = self.memory() else {
            // They stay in `unwritten`, somebody may turn it on.
            self.m.borrow_mut().write_at = None;
            return;
        };
        let (mut jobs, serial) = self.jobs();
        if jobs.is_empty() {
            return;
        }
        let paths = jobs.iter().map(|j| (j.0.clone(), serial));
        self.m.borrow_mut().in_flight.extend(paths);
        in_background(move || {
            // A renamed file is known by its number.
            let mut found = vec![];
            for (path, past) in &mut jobs {
                if let Some(p) = past.as_mut().filter(|p| p.stamp.inode == 0)
                    && let Some(i) = memory::inode(path, p.stamp)
                {
                    p.stamp.inode = i;
                    found.push((path.clone(), p.stamp));
                }
            }
            let ok = memory::write(&dir, &jobs, serial);
            on_main(move |a| {
                a.m.borrow_mut().in_flight.retain(|_, s| *s != serial);
                for (path, stamp) in found {
                    let mut m = a.m.borrow_mut();
                    if let Some(p) = m.history.get_mut(&path)
                        && p.stamp.same_content(&stamp)
                    {
                        p.stamp.inode = stamp.inode;
                    }
                }
                if !ok {
                    a.write_again(jobs);
                    a.arm();
                }
                // Only now, the changes are safe and reading may take long.
                a.look_closer();
            });
        });
    }

    /// Before the end. Does not touch the photos, their disk may be asleep or gone.
    /// False when the changes would be lost.
    pub(super) fn write_edits_now(&'static self) -> bool {
        let Some(dir) = self.memory() else { return false };
        {
            // A disk with photos may hold the background back for long. What it writes later
            // is older and does not count.
            let m = &mut *self.m.borrow_mut();
            m.unwritten.extend(m.in_flight.keys().cloned());
        }
        let (jobs, serial) = self.jobs();
        let ok = jobs.is_empty() || memory::write(&dir, &jobs, serial);
        if !ok {
            self.write_again(jobs);
        }
        ok
    }

    pub(super) fn toggle_remembering(&'static self) {
        let on = !self.cfg(|c| c.remember_edits);
        self.configure(move |c| c.remember_edits = on);
        let Some(dir) = self.memory() else { return };
        let (files, elsewhere) = {
            let m = self.m.borrow();
            let here: HashSet<&PathBuf> = m.all.iter().map(|f| &f.path).collect();
            let changed = m.history.keys().chain(m.outdated.keys());
            let elsewhere: Vec<PathBuf> = changed.filter(|p| !here.contains(p)).cloned().collect();
            (m.all.clone(), elsewhere)
        };
        in_background(move || {
            let mut remembered = memory::load(&dir, &files);
            // Changed in other folders while nothing was remembered.
            let elsewhere: Vec<FoundFile> = elsewhere.iter().map(|p| found(p)).collect();
            remembered.extend(memory::load_exact(&dir, &elsewhere));
            on_main(move |a| {
                {
                    let mut m = a.m.borrow_mut();
                    let m = &mut *m;
                    m.adopt_older(remembered);
                    let all = m.history.keys().chain(m.outdated.keys());
                    m.unwritten.extend(all.cloned());
                }
                a.write_edits();
                a.place_again();
            });
        });
    }

    pub(super) fn clean_memory(&'static self) {
        if let Some(dir) = self.memory() {
            in_background(move || memory::clean(&dir));
        }
    }

    /// The changes of the photo on screen may be others than those it is shown with.
    pub(super) fn place_again(&'static self) {
        if self.m.borrow().is_free() {
            self.m.borrow_mut().shown = None;
            self.show_current(0.0);
        }
        self.refresh_strip();
    }

    /// A photo may have been written by another program while it was being changed.
    /// Photos exchanged their names, and the folder was read twice before the records were
    /// written again. True when every photo has its own steps.
    #[cfg(feature = "selftest")]
    pub fn exchange_for_test(&self) -> bool {
        let m = &mut *self.m.borrow_mut();
        let paths = ["1", "2", "3"].map(|n| Path::new("/svif-test").join(n));
        let past = |i: usize| {
            let mut p = Past::new(svif_core::history::Stamp {
                size: i as u64 + 1,
                modified: 1,
                inode: i as u64 + 1,
            });
            let turn = i as u8 + 1;
            p.push(
                Edit {
                    turn,
                    ..Edit::default()
                },
                0,
            );
            p
        };
        for (i, p) in paths.iter().enumerate() {
            m.return_history(p.clone(), Some(past(i)));
        }
        // 1 is 2 now, 2 is 3 and 3 is 1.
        let read = || {
            (0..3).map(|i| Remembered {
                path: paths[(i + 1) % 3].clone(),
                past: past(i),
                fit: Fit::Moved(paths[i].clone()),
            })
        };
        m.adopt_remembered(read().collect());
        m.adopt_remembered(read().collect());
        let good = (0..3).all(|i| {
            let p = &paths[(i + 1) % 3];
            m.history.get(p) == Some(&past(i)) && m.edits.get(p) == Some(past(i).now())
        });
        // Another file got the name of a photo that was moved away.
        let moved = Path::new("/svif-test/moved").to_path_buf();
        m.set_aside(&paths[0]);
        m.adopt_remembered(vec![Remembered {
            path: moved.clone(),
            past: past(2),
            fit: Fit::Moved(paths[0].clone()),
        }]);
        let good = good && m.history.get(&moved) == Some(&past(2)) && !m.outdated.contains_key(&paths[0]);
        // A photo took the name of one that looks the same and was opened under it.
        let twin = |inode: u64, turn: u8| {
            let mut p = Past::new(Stamp {
                size: 5,
                modified: 5,
                inode,
            });
            p.push(
                Edit {
                    turn,
                    ..Edit::default()
                },
                0,
            );
            p
        };
        m.return_history(paths[0].clone(), Some(twin(8, 1)));
        m.adopt_remembered(vec![Remembered {
            path: paths[0].clone(),
            past: twin(9, 2),
            fit: Fit::Moved(paths[1].clone()),
        }]);
        let good = good && m.history.get(&paths[0]) == Some(&twin(9, 2));
        // Without records at least nobody gets the changes of the other one.
        let files = std::mem::take(&mut m.all);
        m.return_history(paths[1].clone(), Some(twin(8, 1)));
        for (p, inode) in [(&paths[0], 8), (&paths[1], 9)] {
            let modified = Some(std::time::UNIX_EPOCH + std::time::Duration::from_nanos(5));
            m.all.push(FoundFile {
                path: p.clone(),
                modified,
                size: 5,
                inode,
            });
        }
        let aside = m.set_outdated_aside();
        let good = good && aside && paths[..2].iter().all(|p| !m.edits.contains_key(p));
        // The disk only gave out its numbers again, the other photo is quite different.
        m.return_history(paths[0].clone(), Some(twin(9, 1)));
        m.all[1].size = 6;
        let good = good && !m.set_outdated_aside() && m.edits.contains_key(&paths[0]);
        // Written again with the same content, and with changes that do not fit the picture. They
        // come back once, not again and again.
        let hash = Some(ContentHash([7; 32]));
        let mut p = twin(9, 1);
        p.hash = hash;
        m.return_history(paths[0].clone(), Some(p));
        m.all[0].size = 5;
        m.all[0].inode = 9;
        m.all[0].modified = Some(std::time::UNIX_EPOCH + std::time::Duration::from_nanos(6));
        let read = |m: &mut Model, hash| {
            let f = m.all[0].clone();
            m.is_unsure(&f)
                && m.read_closely(&Read {
                    path: f.path.clone(),
                    stamp: memory::stamp(&f),
                    hash,
                    disk: None,
                    replaced: None,
                    compare: true,
                })
        };
        let good = good && m.set_outdated_aside() && read(m, hash) && m.edits.contains_key(&paths[0]);
        m.set_aside(&paths[0]);
        let good = good && !read(m, hash) && m.outdated.contains_key(&paths[0]);
        // Another content is compared only once and stays aside.
        m.all[0].inode = 10;
        m.all[0].modified = Some(std::time::UNIX_EPOCH + std::time::Duration::from_nanos(7));
        let unsure = |m: &Model| m.is_unsure(&m.all[0]);
        let good = good && unsure(m) && !read(m, Some(ContentHash([8; 32]))) && !unsure(m);
        let good = good && m.outdated.contains_key(&paths[0]);
        m.closer.tried.clear();
        m.all = files;
        for p in paths.iter().chain([&moved]) {
            m.outdated.remove(p);
            m.take_history(p);
            m.unwritten.remove(p);
        }
        good
    }

    pub(super) fn check_files(&'static self) {
        let aside = self.m.borrow_mut().set_outdated_aside();
        if aside {
            self.place_again();
        }
        self.look_closer();
    }

    /// Finds out from the content of files what their names, times and numbers do not tell.
    pub(super) fn look_closer(&'static self) {
        let free = {
            let m = &mut *self.m.borrow_mut();
            let held = m.held().map(Path::to_path_buf);
            let all = std::mem::take(&mut m.closer.waiting);
            let (wait, free): (Vec<_>, Vec<_>) =
                all.into_iter().partition(|r| Some(&r.path) == held.as_ref());
            m.closer.waiting = wait;
            free
        };
        for r in free {
            self.has_arrived(r);
        }
        let remember = self.memory();
        let next = {
            let m = &mut *self.m.borrow_mut();
            if m.closer.busy {
                return;
            }
            m.find_unsure();
            let next = m.next_closely(remember.is_some());
            m.closer.busy = next.is_some();
            next
        };
        let Some(next) = next else { return };
        let work = move || match (next, remember) {
            (Closely::Photo(path, stamp, older), _) => {
                let read = Read {
                    hash: memory::content_hash(&path, stamp),
                    disk: memory::disk(&path),
                    replaced: older.filter(|o| memory::is_replaced(&path, *o)),
                    compare: older.is_some(),
                    path,
                    stamp,
                };
                on_main(move |a| a.looked_closely(read));
            }
            (Closely::Folder(files, left), dir) => {
                let go_on = || !left.load(Ordering::Relaxed);
                let mut found = |r| on_main(move |a| a.has_arrived(r));
                if let Some(d) = dir {
                    memory::arrived(&d, &files, &go_on, &mut found);
                }
                on_main(|a| {
                    a.m.borrow_mut().closer.busy = false;
                    a.look_closer();
                });
            }
        };
        // Browsing comes first.
        let quiet = GlobalQueueIdentifier::QualityOfService(DispatchQoS::Utility);
        DispatchQueue::global_queue(quiet).exec_async(work);
    }

    fn looked_closely(&'static self, r: Read) {
        let before = self.edit_here();
        let (changed, here) = {
            let mut m = self.m.borrow_mut();
            m.closer.busy = false;
            let changed = m.read_closely(&r);
            (changed, m.here() == Some(&r.path))
        };
        if changed {
            self.refresh_strip();
            self.place_if_changed(before);
        }
        if r.compare && here {
            self.tell_outdated();
        }
        self.arm();
        self.look_closer();
    }

    fn has_arrived(&'static self, r: Remembered) {
        let before = self.edit_here();
        {
            let mut m = self.m.borrow_mut();
            // Not under the hands of the user.
            if m.held() == Some(&r.path) {
                return m.closer.waiting.push(r);
            }
            // Written by somebody since it was read.
            let Fit::Arrived(_, stamp, _) = &r.fit else { return };
            if !m
                .all
                .iter()
                .any(|f| f.path == r.path && memory::stamp(f) == *stamp)
            {
                return m.closer.look_for_arrivals();
            }
            m.adopt_remembered(vec![r]);
        }
        self.refresh_strip();
        self.place_if_changed(before);
        self.arm();
    }

    // ---- The file was changed by another program ------------------------------------------------

    pub(super) fn press(&self) -> Press {
        Press {
            gpu: self.canvas.gpu.clone(),
            loader: Some(self.loader.clone()),
        }
    }

    /// The same changes, with sources of healing that were found since then.
    pub(super) fn healed(&self, mut w: Work) -> Work {
        let m = self.m.borrow();
        let states = m.history.get(&w.from).map(Past::states).unwrap_or_default();
        if let Some(e) = states.iter().rev().find(|e| e.same_work(&w.edit)) {
            w.edit = e.clone();
        }
        w
    }

    /// Whether the file has to wait for the same sources of healing as the screen.
    pub(super) fn heals(&self, w: &Work) -> bool {
        w.edit.is_healing() && self.m.borrow().retouching
    }

    /// Something could not be done with the photo, maybe because it is another one now. Folders
    /// are watched, but that takes a moment, and photos opened together are not.
    pub(super) fn look_again(&'static self, path: PathBuf) {
        in_background(move || {
            let now = found(&path);
            on_main(move |a| {
                {
                    let mut m = a.m.borrow_mut();
                    let m = &mut *m;
                    let mut old = m.all.iter_mut().filter(|f| f.path == path);
                    let Some(f) = old.next().filter(|f| **f != now && now.modified.is_some()) else {
                        return;
                    };
                    *f = now;
                    m.arrange();
                }
                a.files_changed();
                a.check_files();
            });
        });
    }

    pub(super) fn tell_outdated(&'static self) {
        // It may turn out that the photo is still the same.
        self.look_closer();
        let tell = {
            let m = self.m.borrow();
            // Steps that ended with the original do not need a question.
            let aside = m.here().and_then(|p| m.outdated.get(p));
            let unsure = |p: &Path| m.all.iter().any(|f| f.path == p && m.is_unsure(f));
            let here = aside.is_some_and(|p| !p.now().is_empty()) && !m.here().is_some_and(unsure);
            here && m.visible && !m.grid && !m.holding && m.slide_at.is_none() && m.is_free()
        };
        let told = self.ui.hud.offers(Command::UseEdits);
        if tell && !told {
            self.say(tr().edits_outdated, Some(Command::UseEdits), 30.0);
        } else if told && !tell {
            self.m.borrow_mut().hud_until = None;
            self.ui.hud.hide(false);
        }
    }

    pub(super) fn use_outdated(&'static self) {
        if !self.see_photo() {
            return;
        }
        let used = {
            let mut m = self.m.borrow_mut();
            let m = &mut *m;
            let Some(path) = m.here().map(Path::to_path_buf) else {
                return;
            };
            let Some(s) = &m.shown else { return };
            let image = s.picture.orientation.apply(s.picture.stored);
            let stamp = m
                .list
                .current()
                .map(|c| memory::stamp(&c.file))
                .unwrap_or_default();
            match m.outdated.remove(&path) {
                None => return,
                Some(mut p) if p.now().suits(image) => {
                    p.set_stamp(stamp);
                    m.return_history(path, Some(p));
                    m.refined = None;
                    true
                }
                Some(p) => {
                    m.outdated.insert(path, p);
                    false
                }
            }
        };
        if !used {
            return self.message(tr().edits_misfit, false);
        }
        self.ui.hud.hide(!reduce_motion());
        self.edit_shown(0.0, false);
        self.refresh_strip();
    }

    #[cfg(feature = "selftest")]
    pub fn history_for_test(&self) -> (Vec<String>, usize, bool) {
        let m = self.m.borrow();
        let p = m.here().and_then(|p| m.history.get(p));
        let (names, at) = p.map_or((vec![], 0), |p| (p.names(), p.at()));
        (names, at, self.ui.history.slide.open.get())
    }

    /// Everything the next start would not know, except what is on the disk.
    #[cfg(feature = "selftest")]
    pub fn forget_for_test(&'static self) {
        let mut m = self.m.borrow_mut();
        let m = &mut *m;
        m.history.clear();
        m.edits.clear();
        m.known.clear();
        m.outdated.clear();
        m.steps.clear();
        m.undone.clear();
        m.closer.leave();
        m.closer.tried.clear();
        m.shown = None;
        m.refined = None;
    }

    /// The message with a button.
    #[cfg(feature = "selftest")]
    pub fn message_for_test(&self) -> Option<String> {
        self.ui.hud.for_test().map(|t| t.0)
    }

    #[cfg(feature = "selftest")]
    pub fn dots_for_test(&self) -> usize {
        self.ui.top.strip.dots()
    }

    #[cfg(feature = "selftest")]
    pub fn history_view(&self) -> &crate::ui::history::History {
        &self.ui.history
    }
}
