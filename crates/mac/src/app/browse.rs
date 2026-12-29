//! The browser in the ordinary window: folders and thumbnails instead of the photo.

use super::*;
use crate::ui::grid::Item;
use svif_core::grid::{LARGEST, SMALLEST};
use svif_core::info::{format_date, position};
use svif_core::lang::{fill, tr};

/// After this pause the marked photo is prepared, so that opening it is immediate.
const PREPARE: f64 = 0.25;
/// And after this one its details are read.
const DETAILS: f64 = 0.06;

/// A video starts to move this long after it is marked or the mouse comes over it, so that
/// nothing is opened for the ones that are only passed.
const PREVIEW: f64 = 0.3;
/// The longest side of its pictures.
const PREVIEW_SIDE: f64 = 1024.0;

/// A video playing in its thumbnail.
pub struct Previewing {
    id: FileId,
    serial: u64,
    /// None until it has waited.
    run: Option<crate::preview::Preview>,
    /// The picture that waits to be shown. Older ones are not worth it.
    next: Arc<Mutex<Option<crate::preview::Picture>>>,
    pictures: u32,
    /// Where in the video the last one is.
    at: f64,
    /// The last one came from the small video that was kept.
    kept: bool,
}

/// Ids of folders do not mix with those of files.
const FOLDER_IDS: FileId = 1 << 63;

pub struct Folder {
    pub id: FileId,
    pub path: PathBuf,
    pub name: String,
    pub modified: Option<std::time::SystemTime>,
    /// The parent of the folder being shown.
    pub up: bool,
    /// Its content can be read without the system asking the user.
    peek: bool,
}

impl Folder {
    pub fn job(&self) -> Job {
        Job::Folder {
            path: self.path.clone(),
            peek: self.peek,
            up: self.up,
        }
    }
}

/// The system asks about these places. The user should be asked only after going there.
fn is_guarded(p: &Path, entered: &HashSet<PathBuf>) -> bool {
    // Every application and every cloud service has its own permission there.
    let library = std::env::home_dir().unwrap_or_default().join("Library");
    let services = p.starts_with(&library) && p.components().count() <= library.components().count() + 2;
    let guarded = services
        || p.parent() == Some(Path::new("/Volumes"))
        || std::env::home_dir().is_some_and(|h| {
            p.parent() == Some(&h)
                && ["Desktop", "Documents", "Downloads", "Library", "Music"]
                    .iter()
                    .any(|n| p.ends_with(n))
        });
    guarded && !entered.contains(p)
}

impl Model {
    pub(super) fn arrangement(&self) -> Arrangement {
        Arrangement {
            by: self.cfg.sort_by,
            descending: self.cfg.sort_descending,
            kind: self.kind,
            search: self.search.clone(),
            sounds_too: self.fixed,
        }
    }

    /// Files and folders in the order and choice of the user.
    fn arranged(&mut self) -> Vec<FoundFile> {
        let a = self.arrangement();
        if std::mem::take(&mut self.mark_auto) {
            self.mark = None;
        }
        let marked = self
            .mark
            .and_then(|i| self.folders.get(i))
            .map(|f| f.path.clone());
        let up = self.around.up.iter().map(|f| (f.clone(), true));
        let inside = a.folders(&self.around.inside, &FinderOrder);
        let found: Vec<_> = up.chain(inside.into_iter().map(|f| (f, false))).collect();
        self.folders.clear();
        for (f, up) in found {
            let peek = !up && !is_guarded(&f.path, &self.entered);
            let next = FOLDER_IDS + self.folder_next;
            let key = (f.path.clone(), f.modified, peek);
            // The same folder looks different as a parent, with an arrow.
            let id = *self.folder_ids.entry(key).or_insert_with(|| {
                self.folder_next += 1;
                next
            }) | (FileId::from(up) << 62);
            self.folders.push(Folder {
                id,
                path: f.path,
                name: f.name,
                modified: f.modified,
                up,
                peek,
            });
        }
        self.mark = marked.and_then(|p| self.folders.iter().position(|f| f.path == p));
        a.files(&self.all, &FinderOrder)
    }

    /// After a change of the files, the order or the filter.
    pub(super) fn arrange(&mut self) {
        let files = self.arranged();
        self.list.update(files);
        if let Some(p) = &self.anchor {
            self.list.select_path(p);
        }
        self.settle_mark();
    }

    /// The first listing. The opened file has to be seen whatever the filter is.
    pub(super) fn adopt_all(&mut self, files: Vec<FoundFile>, opened: Option<usize>) {
        let path = opened.and_then(|i| files.get(i)).map(|f| f.path.clone());
        if let Some(p) = path.as_ref().filter(|p| !self.kind.fits(p)) {
            self.kind = Kind::showing(p);
        }
        self.all = files;
        let files = self.arranged();
        let i = path
            .as_ref()
            .and_then(|p| files.iter().position(|f| f.path == *p));
        if self.list.is_empty() {
            self.list.reset(files, i.unwrap_or(0));
        } else {
            self.list.adopt(files, i);
        }
        self.anchor = path;
        self.settle_mark();
    }

    /// Something has to be marked, a photo if there is one.
    pub(super) fn settle_mark(&mut self) {
        if self.mark.is_some_and(|i| i >= self.folders.len()) {
            self.mark = None;
        }
        if self.mark.is_none() && self.list.is_empty() && !self.folders.is_empty() {
            self.mark = Some(1.min(self.folders.len() - 1));
            self.mark_auto = true;
        }
    }

    /// In a folder just opened: where the user came from, else the first thing in it.
    pub(super) fn mark_first(&mut self) {
        let from = self.came_from.take();
        let from = from.and_then(|p| self.folders.iter().position(|f| f.path == p));
        self.mark = from.or_else(|| self.folders.iter().position(|f| !f.up));
        self.settle_mark();
    }

    /// The photo the user works with is the one to come back to after filtering.
    pub(super) fn keep_current(&mut self) {
        if self.marked().is_none() {
            self.anchor = self.list.current().map(|c| c.file.path.clone());
        }
    }

    /// Files with unusual names were opened explicitly, a listing of the folder lacks them.
    pub(super) fn keep_unusual(&self, files: &mut Vec<FoundFile>) {
        // Only those that the listing lacks are asked about on the disk, this runs often.
        let listed: HashSet<PathBuf> = files.iter().map(|g| g.path.clone()).collect();
        for (i, f) in self.all.iter().enumerate() {
            let p = &f.path;
            if listed.contains(p) {
                continue;
            }
            // Also the video of a photo that was opened by itself, a listing leaves it out.
            let unusual = !svif_core::list::is_listed(p)
                || svif_core::list::is_companion(p)
                || svif_core::list::is_unseen(p);
            if unusual && p.exists() {
                files.insert(i.min(files.len()), f.clone());
            }
        }
    }

    pub(super) fn go_to(&mut self, p: &Path) {
        if let Some(i) = self.list.entries().iter().position(|e| e.path() == p) {
            self.list.select(i);
            self.mark = None;
            self.anchor = Some(p.to_path_buf());
        }
    }

    pub(super) fn marked(&self) -> Option<&Folder> {
        self.mark.filter(|_| self.grid).and_then(|i| self.folders.get(i))
    }

    /// What copying and showing in Finder work with.
    pub(super) fn target(&self) -> Option<PathBuf> {
        match self.marked() {
            Some(f) => Some(f.path.clone()),
            None => self.list.current().map(|c| c.file.path.clone()),
        }
    }

    /// Position in the browser, folders come first.
    fn tile(&self) -> usize {
        match self.mark {
            Some(i) if i < self.folders.len() => i,
            _ => self.folders.len() + self.list.index(),
        }
    }
}

impl App {
    pub fn tree(&self) -> &crate::ui::tree::Tree {
        &self.ui.browser.tree
    }

    /// Somebody chose a folder in the tree.
    pub fn open_folder(&'static self, dir: PathBuf) {
        let same = self.m.borrow().folder.as_deref() == Some(&dir) && !self.m.borrow().fixed;
        if !same {
            let from = self.m.borrow().folder.clone();
            self.focus_photos();
            self.open_here(vec![dir.clone()], true);
            let mut m = self.m.borrow_mut();
            m.came_from = from.filter(|f| f.parent() == Some(&dir));
        }
    }

    pub(super) fn open_parent(&'static self) {
        let up = self.m.borrow().around.up.as_ref().map(|f| f.path.clone());
        let Some(up) = up else { return };
        if !self.m.borrow().grid {
            self.show_grid(true);
        }
        self.open_folder(up);
    }

    // ---- Sorting, filtering, searching -----------------------------------------------------

    fn rearrange(&'static self) {
        self.m.borrow_mut().arrange();
        self.sync_arrangement();
        self.files_changed();
        if !self.m.borrow().grid {
            self.sync_empty();
            self.refresh_position(true);
        }
    }

    pub(super) fn sort(&'static self, f: impl Fn(&mut Config) + 'static) {
        self.configure(f);
        self.rearrange();
    }

    pub(super) fn show_kind(&'static self, k: Kind) {
        self.m.borrow_mut().kind = k;
        self.rearrange();
    }

    /// Goes to a photo of this folder even when the filter hides it.
    pub(super) fn show_hidden(&'static self, p: &Path) {
        {
            let mut m = self.m.borrow_mut();
            if !m.list.entries().iter().any(|e| e.path() == p) {
                m.kind = Kind::showing(p);
                m.search.clear();
                m.arrange();
            }
            m.go_to(p);
        }
        self.sync_arrangement();
        self.files_changed();
    }

    pub fn set_search(&'static self, s: String) {
        if self.m.borrow().search != s {
            self.m.borrow_mut().search = s;
            self.rearrange();
        }
    }

    pub(super) fn sync_arrangement(&self) {
        let a = self.m.borrow().arrangement();
        self.ui.browser.set_arrangement(&a);
    }

    pub(super) fn start_search(&'static self) {
        if !self.m.borrow().grid {
            self.show_grid(true);
        }
        self.ui.window.makeFirstResponder(Some(&self.ui.browser.search));
    }

    /// Keys go back to the photos. What was found stays, unless it is to be cleared.
    pub fn end_search(&'static self, clear: bool) {
        if clear {
            self.set_search(String::new());
        }
        self.focus_photos();
    }

    pub fn focus_photos(&self) {
        if self.ui.browser.search.currentEditor().is_some() {
            self.ui.window.makeFirstResponder(Some(&self.ui.stage));
        }
    }

    /// Usual shortcuts of a text field. The menu has them for photos.
    pub(super) fn edit_search(&self, e: &NSEvent) -> bool {
        let typed = self.ui.studio.field.currentEditor();
        let Some(t) = typed.or_else(|| self.ui.browser.search.currentEditor()) else {
            return false;
        };
        let mods = e.modifierFlags() & NSEventModifierFlags::DeviceIndependentFlagsMask;
        let extra = NSEventModifierFlags::Control | NSEventModifierFlags::Option;
        if !mods.contains(NSEventModifierFlags::Command) || mods.intersects(extra) {
            return false;
        }
        let key = e
            .charactersIgnoringModifiers()
            .map(|s| s.to_string().to_lowercase());
        match (key.as_deref(), e.keyCode()) {
            (Some("c"), _) => unsafe { t.copy(None) },
            (Some("x"), _) => unsafe { t.cut(None) },
            (Some("v"), _) => unsafe { t.paste(None) },
            (Some("a"), _) => unsafe { t.selectAll(None) },
            (Some("z"), _) => {
                if let Some(u) = t.undoManager() {
                    if mods.contains(NSEventModifierFlags::Shift) {
                        u.redo();
                    } else {
                        u.undo();
                    }
                }
            }
            (_, 51) => unsafe { t.deleteToBeginningOfLine(None) },
            _ => return false,
        }
        true
    }

    // ---- Browser -------------------------------------------------------------------------------

    /// Switches the content of the window. In the full screen it also changes to the window.
    pub(super) fn show_grid(&'static self, on: bool) {
        self.m.borrow_mut().want_grid = on;
        if !self.m.borrow().windowed {
            if on {
                self.toggle_window();
            }
            return;
        }
        self.cancel_input();
        self.m.borrow_mut().grid = on;
        self.sync_browser();
    }

    /// Makes the views match `grid`.
    pub(super) fn sync_browser(&'static self) {
        let on = self.m.borrow().grid;
        if on {
            // Between the window and the whole screen a film plays on.
            self.stop_video();
            // A video chosen among the thumbnails plays when it is opened from there.
            self.auto_played.set(None);
        }
        self.sync_preview();
        // Hiding a view with the cursor would leave the keyboard nowhere.
        self.focus_photos();
        self.ui.browser.view.setHidden(!on);
        {
            let mut m = self.m.borrow_mut();
            if !on {
                m.mark = None;
                m.keep_current();
            }
            m.mark = None;
            m.settle_mark();
        }
        if on {
            self.end_adjust();
            self.sync_arrangement();
            self.end_crop();
            self.end_studio();
            self.ui.hud.hide(false);
            self.ui.help.view.setHidden(true);
            let (side, dir) = {
                let m = self.m.borrow();
                (m.cfg.grid_size, m.folder.clone())
            };
            self.ui.browser.set_side(side);
            let tree = self.tree();
            tree.refresh_roots();
            tree.reveal(&dir.or_else(std::env::home_dir).unwrap_or_default());
            self.refresh_grid();
            NSCursor::arrowCursor().set();
        } else {
            // Another photo may have been on screen before.
            let other = {
                let mut m = self.m.borrow_mut();
                let id = m.list.current().map(|c| c.id);
                let other = m.shown.as_ref().is_some_and(|s| Some(s.key.0) != id);
                if other {
                    m.shown = None;
                    m.refined = None;
                }
                other
            };
            if other {
                self.loader.set_shown(None);
            }
            self.prepare_current();
            self.show_current(0.0);
        }
        self.sync_empty();
        self.sync_panels();
        if !on {
            self.view_changed(0.0);
            self.tell_outdated();
        }
        self.refresh_position(true);
    }

    fn prepare_current(&self) {
        let (i, d) = {
            let m = self.m.borrow();
            (m.list.index(), m.list.direction())
        };
        self.loader.focus(i, d, false);
    }

    pub(super) fn prepare_soon(&'static self) {
        let i = self.m.borrow().list.index();
        after(PREPARE, move |a| {
            let m = a.m.borrow();
            let same = m.list.index() == i && m.grid && m.marked().is_none();
            drop(m);
            if same {
                a.prepare_current();
            }
        });
    }

    pub(super) fn refresh_grid(&'static self) {
        if !self.m.borrow().grid {
            return;
        }
        let (items, i, count, changed, empty) = {
            let m = self.m.borrow();
            let folders = m.folders.iter().map(|f| Item {
                id: f.id,
                name: f.name.clone(),
                turn: Default::default(),
                edited: false,
                folder: true,
            });
            let items: Vec<Item> = folders
                .chain(m.list.entries().iter().map(|e| {
                    let edit = m.edits.get(e.path()).cloned().unwrap_or_default();
                    Item {
                        id: e.id,
                        name: e.name(),
                        turn: edit.orient(Default::default()),
                        edited: !edit.is_empty(),
                        folder: false,
                    }
                }))
                .collect();
            let empty = if !m.list.is_empty() || m.folders.iter().any(|f| !f.up) {
                ""
            } else if m.listed && m.arrangement().is_partial() {
                tr().nothing_found
            } else if m.folder.is_none() {
                tr().choose_folder
            } else if m.listed {
                tr().no_images
            } else {
                tr().loading
            };
            let changed = m.changed_here().count();
            (items, m.tile(), self.grid_text(&m), changed, empty)
        };
        self.ui.browser.set_status(&count.0, &count.1);
        self.ui.browser.set_changed(changed);
        self.ui.browser.set_empty(empty);
        self.ui.browser.grid.set_items(items, i);
        self.grid_moved();
    }

    /// The name and the details below it.
    fn grid_text(&self, m: &Model) -> (String, String) {
        let time = |t: Option<std::time::SystemTime>| t.and_then(files::local_time);
        let (mut name, details) = if let Some(f) = m.marked() {
            let inside = self.thumbs.get(f.id).and_then(|t| t.contents);
            let inside = inside.map(|(images, folders)| {
                fill(
                    tr().folder_contents,
                    &[("images", &images), ("folders", &folders)],
                )
            });
            let what = if f.up { tr().parent } else { tr().marked_folder };
            let mut v = vec![what.to_string()];
            v.extend(inside);
            v.extend(time(f.modified).map(|t| format_date(&t)));
            (f.name.clone(), v.join("  ·  "))
        } else if let Some(c) = m.list.current() {
            let date = time(c.file.modified);
            let mut s = Info::status(m.infos.get(&c.id), c.file.size, date.as_deref());
            if let Some(e) = m.edit(c.id).describe() {
                s = format!("{e}  ·  {s}");
            }
            let at = position(m.list.index() + 1, m.list.len());
            (format!("{}   {at}", c.name()), s)
        } else {
            return Default::default();
        };
        if m.arrangement().is_partial() {
            let (shown, all) = (m.list.len(), m.all.len());
            name += "   ";
            name += &fill(tr().shown_part, &[("shown", &shown), ("all", &all)]);
        }
        (name, details)
    }

    pub(super) fn refresh_status(&self) {
        let m = self.m.borrow();
        if m.grid {
            let (name, details) = self.grid_text(&m);
            self.ui.browser.set_status(&name, &details);
        }
    }

    /// The marked photo changed.
    pub(super) fn grid_position(&'static self) {
        let (i, photo) = {
            let m = self.m.borrow();
            (m.tile(), m.marked().is_none())
        };
        self.ui.browser.grid.set_current(i, !self.calm.get());
        self.grid_moved();
        self.sync_preview();
        // Not for every photo while an arrow is held.
        after(DETAILS, move |a| {
            let same = photo && a.m.borrow().grid && a.m.borrow().tile() == i;
            if same {
                a.refresh_info();
            }
        });
    }

    /// Marks a folder or a photo by its position in the browser.
    pub fn select_tile(&'static self, i: usize) {
        let folders = self.m.borrow().folders.len();
        if i < folders {
            {
                let mut m = self.m.borrow_mut();
                m.mark = Some(i);
                m.mark_auto = false;
                m.mark_pending = false;
            }
            return self.grid_position();
        }
        let was = self.m.borrow_mut().mark.take();
        // Chosen by the user, folders found later do not take the mark.
        self.m.borrow_mut().mark_pending = false;
        let moved = self.m.borrow_mut().list.select(i - folders);
        if moved || was.is_some() {
            self.moved(0.0);
        }
        self.m.borrow_mut().keep_current();
    }

    /// Enter or a double click.
    pub fn open_tile(&'static self, event: f64) {
        let dir = self.m.borrow().marked().map(|f| f.path.clone());
        match dir {
            Some(d) => self.open_folder(d),
            None => self.run(Command::Window, event),
        }
    }

    /// Commands that mean something else among thumbnails. Returns false for the others.
    pub(super) fn run_in_grid(&'static self, c: Command) -> bool {
        let (i, n, folder) = {
            let m = self.m.borrow();
            (m.tile(), m.folders.len() + m.list.len(), m.marked().is_some())
        };
        match c {
            Command::Next if i + 1 < n => self.select_tile(i + 1),
            Command::Prev if i > 0 => self.select_tile(i - 1),
            Command::First if n > 0 => self.select_tile(0),
            Command::Last if n > 0 => self.select_tile(n - 1),
            Command::Next | Command::Prev | Command::First | Command::Last => {}
            Command::Copy if folder => self.copy(),
            Command::Reveal if folder => self.reveal(),
            // No panel can be seen here, pinning one would only surprise later.
            Command::PinTop
            | Command::PinLeft
            | Command::PinRight
            | Command::PinBottom
            | Command::AllPanels => {}
            // The photo that is not marked must not be touched.
            _ => return folder,
        }
        true
    }

    /// Other thumbnails are visible now.
    pub fn grid_moved(&'static self) {
        if !self.m.borrow().grid {
            return;
        }
        self.ui.browser.grid.layout_tiles();
        self.request_thumbs();
        self.thumbs_ready();
        // Another thumbnail may have come under the mouse.
        self.look_under(self.cursor_place(true));
        self.sync_preview();
    }

    // ---- A video that moves in its thumbnail -----------------------------------------------

    /// The mouse is at this place of the window, or not over it.
    pub(super) fn look_under(&'static self, p: Option<Point>) {
        let id = p.filter(|_| self.m.borrow().grid).and_then(|p| {
            let p = self.ui.stage.convertPoint_toView(NSPoint::new(p.x, p.y), None);
            self.ui.browser.grid.item_under(p)
        });
        if self.hover.replace(id) != id {
            self.sync_preview();
        }
    }

    /// The video that is to move: the one under the mouse, otherwise the marked one.
    fn preview_wanted(&self) -> Option<(FileId, PathBuf)> {
        let m = self.m.borrow();
        if !m.grid || !m.visible || !self.has_keyboard() {
            return None;
        }
        let video = |e: &&svif_core::list::Entry| svif_core::list::is_video(e.path());
        let under = self
            .hover
            .get()
            .and_then(|id| m.list.entries().iter().find(|e| e.id == id));
        let marked = m.list.current().filter(|_| m.marked().is_none());
        let e = under.filter(video).or(marked.filter(video))?;
        self.ui
            .browser
            .grid
            .shows(e.id)
            .then(|| (e.id, e.file.path.clone()))
    }

    /// Starts and ends the moving video as the mouse, the mark and the window are now.
    pub(super) fn sync_preview(&'static self) {
        let want = self.preview_wanted();
        if self.preview.borrow().as_ref().map(|p| p.id) == want.as_ref().map(|w| w.0) {
            return;
        }
        self.end_preview();
        let Some((id, path)) = want else { return };
        let serial = self.previews.get() + 1;
        self.previews.set(serial);
        *self.preview.borrow_mut() = Some(Previewing {
            id,
            serial,
            run: None,
            next: Arc::default(),
            pictures: 0,
            at: 0.0,
            kept: false,
        });
        after(PREVIEW, move |a| a.start_preview(serial, path));
    }

    fn start_preview(&'static self, serial: u64, path: PathBuf) {
        let scale = self.ui.window.backingScaleFactor();
        let side = (self.ui.browser.grid.picture_side() * scale).clamp(64.0, PREVIEW_SIDE) as i32;
        let mut p = self.preview.borrow_mut();
        let Some(p) = p.as_mut().filter(|p| p.serial == serial && p.run.is_none()) else {
            return;
        };
        let next = p.next.clone();
        p.run = crate::preview::Preview::new(path, side, self.thumbs.cache(), move |picture| {
            let waiting = next.lock().unwrap_or_else(|e| e.into_inner()).replace(picture);
            // One message for the pictures that come while the main thread is busy.
            if waiting.is_none() {
                on_main(move |a| a.preview_picture(serial));
            }
        });
    }

    fn preview_picture(&'static self, serial: u64) {
        let picture = {
            let mut p = self.preview.borrow_mut();
            let Some(p) = p.as_mut().filter(|p| p.serial == serial) else {
                return;
            };
            let Some(picture) = p.next.lock().unwrap_or_else(|e| e.into_inner()).take() else {
                return;
            };
            p.pictures += 1;
            p.at = picture.at;
            p.kept = picture.kept;
            (p.id, picture)
        };
        // Whatever forgot to say that the thumbnails are gone.
        if !self.m.borrow().grid {
            return self.end_preview();
        }
        self.ui.browser.grid.show_film(picture.0, &picture.1.image);
    }

    fn end_preview(&self) {
        // Dropped outside of the borrow: it tells the thread to stop.
        let p = self.preview.borrow_mut().take();
        if p.is_some() {
            self.ui.browser.grid.end_film();
        }
    }

    /// Puts the mouse over the thumbnail of a file, or away.
    #[cfg(feature = "selftest")]
    pub fn hover_for_test(&'static self, file: Option<usize>) {
        let p = file.map(|i| {
            let p = self
                .ui
                .browser
                .grid
                .middle_for_test(self.m.borrow().folders.len() + i);
            ui::point(self.ui.stage.convertPoint_fromView(p, None))
        });
        crate::selftest::CURSOR.set(p);
        self.look_under(p);
    }

    /// The video that moves, how many pictures of it were shown, where the last one is in it,
    /// whether a thumbnail shows it, and whether the last picture came from the kept small video.
    #[cfg(feature = "selftest")]
    pub fn preview_for_test(&self) -> Option<(String, u32, f64, bool, bool)> {
        let p = self.preview.borrow();
        let p = p.as_ref()?;
        let m = self.m.borrow();
        let name = m.list.entries().iter().find(|e| e.id == p.id)?.name();
        let shown = self
            .ui
            .browser
            .grid
            .film_for_test()
            .is_some_and(|f| f.0 == p.id && f.1);
        Some((name, p.pictures, p.at, shown, p.kept))
    }

    /// Longer side of thumbnails in pixels, in steps, so that the slider does not decode
    /// everything again at every move.
    pub(super) fn grid_need(&self) -> i32 {
        let m = self.m.borrow();
        let px = m.cfg.grid_size * m.display.as_ref().map_or(1.0, |d| d.scale);
        [256, 512].into_iter().find(|s| px <= *s as f64).unwrap_or(1024)
    }

    pub fn scale_grid(&'static self, factor: f64) {
        // Small steps of a slow pinch add up.
        let exact = {
            let m = self.m.borrow();
            Some(m.grid_exact).filter(|e| e.round() == m.cfg.grid_size)
        };
        self.set_grid_size(exact.unwrap_or(self.cfg(|c| c.grid_size)) * factor);
    }

    pub fn set_grid_size(&'static self, side: f64) {
        let exact = side.clamp(SMALLEST, LARGEST);
        let side = exact.round();
        {
            let mut m = self.m.borrow_mut();
            m.grid_exact = exact;
            m.cfg.grid_size = side;
        }
        self.ui.browser.set_side(side);
        self.grid_moved();
        // Written once the slider rests.
        after(0.6, move |a| {
            if a.cfg(|c| c.grid_size) == side && a.m.borrow().grid_saved != side {
                a.m.borrow_mut().grid_saved = side;
                a.configure(move |c| c.grid_size = side);
            }
        });
    }

    /// Returns false for keys that mean the same as with a photo.
    pub(super) fn grid_key(&'static self, e: &NSEvent) -> bool {
        let g = self.ui.browser.grid.grid();
        let i = self.m.borrow().tile();
        let page = g.page(self.ui.browser.grid.window_part().1);
        let to = match e.keyCode() {
            123 => i.saturating_sub(1),
            124 => (i + 1).min(g.count.saturating_sub(1)),
            125 => g.row_step(i, 1),
            126 => g.row_step(i, -1),
            121 => g.row_step(i, page),
            116 => g.row_step(i, -page),
            24 | 69 => {
                self.scale_grid(1.15);
                return true;
            }
            27 | 78 => {
                self.scale_grid(1.0 / 1.15);
                return true;
            }
            36 | 49 | 76 => {
                if !e.isARepeat() {
                    self.open_tile(e.timestamp());
                }
                return true;
            }
            _ => return false,
        };
        if g.count > 0 {
            self.select_tile(to);
        }
        true
    }

    /// Visible thumbnails that are still to come.
    #[cfg(feature = "selftest")]
    pub fn missing_tiles(&self) -> usize {
        let v = self.ui.browser.grid.missing();
        v.into_iter().filter(|id| !self.thumbs.is_broken(*id)).count()
    }

    /// Names of folders and photos in the browser, and which one is marked.
    #[cfg(feature = "selftest")]
    pub fn tiles_for_test(&self) -> (Vec<String>, Vec<String>, String) {
        let m = self.m.borrow();
        let folders = m.folders.iter().map(|f| f.name.clone()).collect();
        let files = m.list.entries().iter().map(|e| e.name()).collect();
        let marked = m.target().map(|p| file_name(&p)).unwrap_or_default();
        (folders, files, marked)
    }

    #[cfg(feature = "selftest")]
    pub fn unsaved_for_test(&self) -> usize {
        self.m.borrow().edits.values().filter(|e| !e.is_empty()).count()
    }

    #[cfg(feature = "selftest")]
    pub fn has_keys_for_test(&self) -> bool {
        let stage: &NSResponder = &self.ui.stage;
        let first = self.ui.window.firstResponder();
        first.is_some_and(|f| std::ptr::eq(&*f, stage))
    }

    #[cfg(feature = "selftest")]
    pub fn status_for_test(&self) -> (String, String) {
        self.grid_text(&self.m.borrow())
    }

    #[cfg(feature = "selftest")]
    pub fn browser(&self) -> &crate::ui::browser::Browser {
        &self.ui.browser
    }
}
