//! Changing the photo: turning, cropping, resizing and saving a copy. And its short video.

use super::*;
use crate::media::Facts;
use crate::memory;
use crate::player::{Event, Player};
use crate::save::Work;
use crate::ui::crop::{SHAPES, SIZE_TAG};
use crate::ui::panel::place_turned;
use crate::ui::resize::Form;
use crate::ui::widgets::{more, ns};
use objc2::Message;
use objc2_av_foundation::*;
use objc2_quartz_core::{CALayer, CATransaction};
use svif_core::edit::{self, Cropper, Edit, Grip, Shape};
use svif_core::history::Stamp;
use svif_core::lang::{fill, tr};
use svif_core::motion::Motion;

/// How close to a side of the rectangle the mouse takes hold of it, in points.
const REACH: f64 = 12.0;

pub struct Playing {
    shows: Shows,
    id: FileId,
    /// How the video is turned on the photo.
    turn: Orientation,
    layer: Retained<CALayer>,
    /// Copy of a video that is stored inside the photo.
    copy: Option<PathBuf>,
    serial: u64,
    /// The photo is coming back.
    ending: bool,
}

enum Shows {
    /// The short video of a photo, played by the system.
    Photo {
        player: Retained<AVPlayer>,
        layer: Retained<AVPlayerLayer>,
        end: Retained<ProtocolObject<dyn NSObjectProtocol>>,
    },
    /// A video file, decoded by FFmpeg.
    File(Box<Film>),
}

struct Film {
    player: Player,
    /// Known once the file is open.
    facts: Option<Facts>,
    /// Where the whole picture is, in the view of the video.
    whole: NSRect,
    shown: bool,
    ended: bool,
    /// When the mouse moved the last time, the bar hides a while after.
    stirred: f64,
    /// The slider is being dragged, and where to.
    dragging: bool,
    target: f64,
    /// The subtitles it has, which of them is read and which was the first of this round.
    tracks: Vec<String>,
    track: Option<usize>,
    first_track: Option<usize>,
    /// All of them are known, the files next to the video too.
    tracks_known: bool,
    /// The user asked for other subtitles and waits to hear which.
    asked: bool,
    /// What they say now.
    words: Option<String>,
    /// The tracks of sound it has and which of them plays.
    voices: Vec<String>,
    voice: Option<usize>,
    /// The user asked for another one and waits to hear which.
    voice_asked: bool,
    /// What its place is remembered under.
    key: Option<(String, u64, u64)>,
    /// It was sent to where it was left the last time, and this was not told yet.
    resumed: Option<f64>,
}

/// Tags in the menu of tracks: no subtitles and the subtitles after it, and the tracks of sound.
const TEXT_TAG: usize = 1;
const VOICE_TAG: usize = 1000;
/// As many of them are offered.
const TRACKS: usize = 64;
/// The bar of a video hides this long after the mouse stopped.
const BAR_TIME: f64 = 2.5;
/// One press of an arrow, and with Shift.
const JUMP: (f64, f64) = (5.0, 30.0);

/// A video starts by itself this long after it came on screen. Not each one on the way through
/// a folder.
const AUTO: f64 = 0.25;
/// How the photo and its video change into each other.
const BLEND: f64 = 0.22;
/// How long a video may take to open, for example from a disk that sleeps or from the network.
const PATIENCE: f64 = 60.0;

impl Model {
    /// A video or a sound is the file on screen. It has its own bar, and the panels of
    /// photos stay away.
    pub(super) fn film_current(&self) -> bool {
        self.marked().is_none()
            && self
                .list
                .current()
                .is_some_and(|c| svif_core::list::is_played(&c.file.path))
    }

    pub(super) fn edit(&self, id: FileId) -> Edit {
        self.list
            .position(id)
            .and_then(|i| self.edits.get(self.list.entries()[i].path()))
            .cloned()
            .unwrap_or_default()
    }

    /// Size of the image on screen before all changes, turned by its EXIF orientation.
    fn plain_size(&self) -> Option<Size> {
        self.shown
            .as_ref()
            .map(|s| s.picture.orientation.apply(s.picture.stored))
    }
}

impl App {
    /// Changes the edit of the image on screen. False when there is none.
    /// Moves of one drag have the same `gesture`, which is not zero.
    pub(super) fn change(&'static self, event: f64, gesture: u64, f: impl FnOnce(&mut Edit, Size)) -> bool {
        let other_thumb = {
            let mut m = self.m.borrow_mut();
            let m = &mut *m;
            let Some(c) = m.list.current() else { return false };
            let Some(s) = m.shown.as_ref().filter(|s| s.key.0 == c.id) else {
                return false;
            };
            let image = s.picture.orientation.apply(s.picture.stored);
            let path = c.file.path.clone();
            let mut e = m.edits.get(&path).cloned().unwrap_or_default();
            // What the thumbnails show: their turn and the dot.
            let before = (e.orient(Orientation::default()), m.edits.contains_key(&path));
            let pixels = (e.recipe(s.picture.orientation), e.strokes.clone());
            f(&mut e, image);
            e.settle(image);
            // Drawing over the photo leaves its best version as it is.
            if pixels != (e.recipe(s.picture.orientation), e.strokes.clone()) {
                m.refined = None;
            }
            let turn = e.orient(Orientation::default());
            m.set_edit(path.clone(), e, gesture);
            before != (turn, m.edits.contains_key(&path))
        };
        self.edit_shown(event, gesture != 0);
        if other_thumb {
            self.refresh_strip();
        } else {
            self.refresh_text();
        }
        true
    }

    pub(super) fn rotate(&'static self, quarters: u8, event: f64) {
        self.turn(event, move |e, image| e.rotate(quarters, image));
    }

    pub(super) fn turn_over(&'static self, upside_down: bool) {
        self.turn(0.0, move |e, image| e.turn_over(upside_down, image));
    }

    fn turn(&'static self, event: f64, f: impl FnOnce(&mut Edit, Size)) {
        let grid = self.m.borrow().grid;
        if grid {
            // Only the thumbnail is on screen. A crop needs the real size, so it waits.
            let known = {
                let mut m = self.m.borrow_mut();
                let m = &mut *m;
                let Some(c) = m.list.current() else { return };
                let (id, path) = (c.id, c.file.path.clone());
                let size = m.infos.get(&id).and_then(|i| i.size);
                let mut e = m.edits.get(&path).cloned().unwrap_or_default();
                if e.is_precious() && size.is_none() {
                    false
                } else {
                    f(&mut e, size.unwrap_or(Size::new(1.0, 1.0)));
                    m.set_edit(path, e, 0);
                    // Placed again when the photo is opened.
                    if m.shown.as_ref().is_some_and(|s| s.key.0 == id) {
                        m.shown = None;
                    }
                    true
                }
            };
            if !known {
                return self.hud(tr().still_loading);
            }
            return self.refresh_strip();
        }
        if !self.change(event, 0, f) {
            self.hud(tr().still_loading);
        }
    }

    pub(super) fn revert(&'static self) {
        if self.m.borrow().grid {
            let removed = {
                let mut m = self.m.borrow_mut();
                let m = &mut *m;
                let Some(c) = m.list.current() else { return };
                let (id, path) = (c.id, c.file.path.clone());
                let removed = m.edits.contains_key(&path);
                m.set_edit(path, Edit::default(), 0);
                // Placed again when the photo is opened.
                if m.shown.as_ref().is_some_and(|s| s.key.0 == id) {
                    m.shown = None;
                    m.refined = None;
                }
                removed
            };
            if removed {
                self.refresh_strip();
                self.hud(tr().reverted);
            }
        } else if self.change(0.0, 0, |e, _| *e = Edit::default()) {
            self.hud(tr().reverted);
        } else {
            self.hud(tr().still_loading);
        }
    }

    /// Editing needs to see the photo itself.
    pub(super) fn see_photo(&'static self) -> bool {
        if self.m.borrow().grid {
            self.show_grid(false);
        }
        self.stop_video();
        let m = self.m.borrow();
        let ready = m
            .shown
            .as_ref()
            .is_some_and(|s| m.list.current().is_some_and(|c| c.id == s.key.0));
        let failed = m.failed;
        drop(m);
        if !ready && !failed {
            self.hud(tr().still_loading);
        }
        ready
    }

    // ---- Crop ---------------------------------------------------------------------------------

    pub(super) fn is_cropping(&self) -> bool {
        self.m.borrow().crop.is_some()
    }

    pub(super) fn start_crop(&'static self) {
        if self.is_cropping() {
            return self.end_crop();
        }
        if !self.see_photo() {
            return;
        }
        self.cancel_input();
        {
            let mut m = self.m.borrow_mut();
            let Some(id) = m.list.current().map(|c| c.id) else {
                return;
            };
            m.crop = Some((id, Cropper::new(m.view.image())));
            m.view.fit();
        }
        self.ui.help.view.setHidden(true);
        self.sync_panels();
        self.view_changed(0.0);
        self.refresh_text();
    }

    pub(super) fn end_crop(&'static self) {
        if self.m.borrow_mut().crop.take().is_none() {
            return;
        }
        self.ui.crop.hide();
        self.sync_panels();
        self.view_changed(0.0);
        self.refresh_text();
        after(0.0, |a| a.check_files());
    }

    /// The image under the rectangle was replaced by another one.
    pub(super) fn check_crop(&'static self) {
        let gone = {
            let m = self.m.borrow();
            m.crop
                .as_ref()
                .is_some_and(|(id, _)| m.list.current().is_none_or(|c| c.id != *id))
        };
        if gone {
            self.end_crop();
        }
        self.check_studio();
    }

    fn cropper<T>(&'static self, f: impl FnOnce(&mut Cropper) -> T) -> Option<T> {
        let r = self.m.borrow_mut().crop.as_mut().map(|c| f(&mut c.1));
        self.draw_crop();
        r
    }

    pub(super) fn draw_crop(&self) {
        let (image, r, pixels, shape) = {
            let m = self.m.borrow();
            let Some((_, c)) = &m.crop else { return };
            let (k, top) = m.display.as_ref().map_or((1.0, 0.0), |d| (d.scale, d.image_top));
            let (v, z, p) = (m.view.draw_rect(), m.view.zoom() / k, c.rect());
            let image = Rect::new(v.x / k, v.y / k + top, v.w / k, v.h / k);
            let r = Rect::new(image.x + p.x * z, image.y + p.y * z, p.w * z, p.h * z);
            (image, r, p, c.shape())
        };
        self.ui.crop.show(image, r, pixels, shape);
    }

    pub(super) fn run_crop(&'static self, c: Command) {
        use Command::*;
        match c {
            CropApply => {
                let Some(r) = self.m.borrow().crop.as_ref().map(|c| c.1.rect()) else {
                    return;
                };
                self.end_crop();
                self.change(0.0, 0, |e, image| e.cut(r, image));
                self.hud(&format!("{} × {}", r.w, r.h));
            }
            CropCancel => self.end_crop(),
            CropSwap => {
                if self.cropper(Cropper::swap) == Some(false) {
                    self.hud(tr().crop_shape_first);
                }
            }
            CropSizes => {
                let size = self.m.borrow().view.image();
                self.ui.crop.sizes_menu(self.mtm, size);
            }
            _ => {
                if let Some((_, _, s)) = SHAPES.iter().find(|s| s.0 == c) {
                    self.cropper(|c| c.set_shape(*s));
                }
            }
        }
    }

    pub(super) fn crop_size(&'static self, tag: isize) {
        let Some(&(w, h)) = edit::SIZES.get((tag - SIZE_TAG) as usize) else {
            return;
        };
        self.cropper(|c| c.set_shape(Shape::Pixels(w, h)) || c.set_shape(Shape::Pixels(h, w)));
    }

    /// All keys belong to the rectangle while it is being chosen.
    pub(super) fn crop_key(&'static self, e: &NSEvent) {
        use Command::*;
        let far = e.modifierFlags().contains(NSEventModifierFlags::Shift);
        let d = if far { 10.0 } else { 1.0 };
        let move_by = |x: f64, y: f64| {
            self.cropper(|c| c.nudge(x * d, y * d));
        };
        match e.keyCode() {
            123 => move_by(-1.0, 0.0),
            124 => move_by(1.0, 0.0),
            125 => move_by(0.0, 1.0),
            126 => move_by(0.0, -1.0),
            24 | 69 => self.run(ZoomIn, e.timestamp()),
            27 | 78 => self.run(ZoomOut, e.timestamp()),
            _ if e.isARepeat() => {}
            36 | 76 => self.run_crop(CropApply),
            53 | 8 => self.end_crop(),
            7 => self.run_crop(CropSwap),
            25 => self.run_crop(CropSizes),
            k => {
                if let Some(i) = [18, 19, 20, 21, 23, 22, 26, 28].iter().position(|x| *x == k) {
                    self.run_crop(SHAPES[i].0);
                }
            }
        }
    }

    /// Position in pixels of the image, and the reach of the mouse there.
    pub(super) fn on_image(&self, p: Point, reach: f64) -> (Point, f64) {
        let q = self.image_pixels(p);
        let m = self.m.borrow();
        let (r, z) = (m.view.image_rect(), m.view.zoom());
        let k = m.display.as_ref().map_or(1.0, |d| d.scale);
        (Point::new((q.x - r.x) / z, (q.y - r.y) / z), reach * k / z)
    }

    pub(super) fn crop_down(&'static self, p: Point) {
        let (at, slop) = self.on_image(p, REACH);
        self.cropper(|c| c.down(at, slop));
    }

    pub(super) fn crop_drag(&'static self, p: Point) {
        let (at, _) = self.on_image(p, REACH);
        self.cropper(|c| c.drag(at));
    }

    pub(super) fn crop_up(&'static self) {
        let least = self.on_image(Point::default(), REACH).1;
        self.cropper(|c| c.up(least.max(2.0)));
    }

    pub(super) fn crop_cursor(&self, p: Point) {
        let (at, slop) = self.on_image(p, REACH);
        let grip = match &self.m.borrow().crop {
            Some((_, c)) if !c.is_dragging() => c.grip(at, slop),
            _ => return,
        };
        if ui::from_ns(self.ui.crop.bar.view.frame()).contains(p) {
            return NSCursor::arrowCursor().set();
        }
        #[allow(deprecated)]
        match grip {
            Grip::Move => NSCursor::openHandCursor(),
            Grip::Side(_, 0) => NSCursor::resizeLeftRightCursor(),
            Grip::Side(0, _) => NSCursor::resizeUpDownCursor(),
            _ => NSCursor::crosshairCursor(),
        }
        .set();
    }

    // ---- Resize -------------------------------------------------------------------------------

    pub(super) fn ask_size(&'static self) {
        if !self.see_photo() {
            return;
        }
        let (base, now, id, edit) = {
            let m = self.m.borrow();
            let (Some(image), Some(id)) = (m.plain_size(), m.list.current().map(|c| c.id)) else {
                return;
            };
            let e = m.edit(id);
            (
                Edit {
                    size: None,
                    ..e.clone()
                }
                .result(image),
                e.result(image),
                id,
                e,
            )
        };
        let form = Form::new(self.mtm, base, now);
        let a = NSAlert::new(self.mtm);
        a.setMessageText(&ns(tr().resize));
        a.setInformativeText(&ns(&fill(tr().size_now, &[("w", &now.w), ("h", &now.h)])));
        a.setAccessoryView(Some(&form.view(self.mtm)));
        a.addButtonWithTitle(&ns(tr().size_apply));
        a.addButtonWithTitle(&ns(tr().cancel))
            .setKeyEquivalent(ns_string!("\u{1b}"));
        a.layout();
        a.window().setInitialFirstResponder(Some(form.first()));
        self.sheet(&a, move |i| {
            if i != 0 || !form.is_changed() {
                return;
            }
            // A save that ended meanwhile takes the changes away.
            let same = with(|a| {
                let m = a.m.borrow();
                m.list.current().is_some_and(|c| c.id == id) && m.edit(id).same_work(&edit)
            });
            if same != Some(true) {
                with(|a| a.message(tr().photo_changed, false));
                return;
            }
            match form.value().filter(|s| edit::can_save(*s)) {
                Some(to) => with(|a| a.resize_to(to)),
                None => with(|a| a.message(tr().size_wrong, false)),
            };
        });
    }

    pub(super) fn resize_to(&'static self, to: Size) {
        if self.change(0.0, 0, |e, image| e.resize(to, image)) {
            self.hud(&format!("{} × {}", to.w, to.h));
        }
    }

    /// A question that belongs to the window. `done` gets the index of the button.
    pub(super) fn sheet(&'static self, a: &NSAlert, done: impl Fn(isize) + 'static) {
        self.cancel_input();
        self.stop_video();
        let kept = a.retain();
        let done = RcBlock::new(move |r: NSModalResponse| {
            // The question lives until it is answered.
            let _ = &kept;
            done(r - NSAlertFirstButtonReturn);
        });
        a.beginSheetModalForWindow_completionHandler(&self.ui.window, Some(&done));
    }

    // ---- Save ---------------------------------------------------------------------------------

    pub(super) fn ask_save(&'static self) {
        let w = {
            let m = self.m.borrow();
            let Some(c) = m.list.current() else { return };
            m.work(&c.file.path, m.edit(c.id))
        };
        if w.edit.is_empty() {
            return self.hud(tr().nothing_to_save);
        }
        self.cancel_input();
        self.stop_video();
        let saving = self.m.borrow().saving.clone();
        // The disk may be slow.
        in_background(move || {
            let dir = w.from.parent().unwrap_or(Path::new("/"));
            let name = edit::copy_name(&file_name(&w.from), |n| {
                let p = dir.join(n);
                p.symlink_metadata().is_ok() || saving.contains(&p)
            });
            on_main(move |a| {
                let here = |m: &Model| m.list.current().is_some_and(|c| c.file.path == w.from);
                if here(&a.m.borrow()) && a.ui.window.attachedSheet().is_none() {
                    a.choose_name(w, &name);
                }
            });
        });
    }

    fn choose_name(&'static self, w: Work, name: &str) {
        let p = NSSavePanel::savePanel(self.mtm);
        p.setTitle(Some(&ns(tr().save_title)));
        p.setMessage(Some(&ns(&fill(
            tr().save_changes,
            &[("changes", &w.edit.describe().unwrap_or_default())],
        ))));
        p.setPrompt(Some(&ns(tr().save)));
        p.setNameFieldStringValue(&NSString::from_str(name));
        p.setExtensionHidden(false);
        p.setCanCreateDirectories(true);
        if let Some(u) = w.from.parent().and_then(files::url) {
            p.setDirectoryURL(Some(&u));
        }
        let panel = p.clone();
        let done = RcBlock::new(move |r: NSModalResponse| {
            if r != NSModalResponseOK {
                return;
            }
            if let Some(to) = panel.URL().and_then(|u| files::path(&u)) {
                // When there is something, the panel asked whether to replace it.
                let old = crate::memory::stamp_of(&to);
                with(|a| a.save_copy(w.clone(), to, old));
            }
        });
        p.beginSheetModalForWindow_completionHandler(&self.ui.window, &done);
    }

    /// `replace` is the file that the user agreed to replace.
    pub(super) fn save_copy(&'static self, w: Work, to: PathBuf, replace: Option<Stamp>) {
        self.message(tr().saving, false);
        if self.heals(&w) {
            return self.once_healed(move |a| a.save_copy(w, to, replace));
        }
        let w = self.healed(w);
        let to = files::normalize(&to);
        if self.m.borrow().saving.contains(&to) {
            return self.message(tr().already_saving, false);
        }
        self.m.borrow_mut().saving.push(to.clone());
        let press = self.press();
        let memory = self.memory();
        in_background(move || {
            let r = crate::save::save_as(&press, &w, &to, replace);
            if let (None, Some(dir), Ok(real)) = (replace, &memory, &r) {
                memory::displace(dir, real);
            }
            on_main(move |a| {
                a.m.borrow_mut().saving.retain(|p| *p != to);
                match r {
                    Ok(real) => a.saved(w.from, w.edit, real),
                    Err(e) => {
                        a.message(&e, false);
                        a.look_again(w.from);
                    }
                }
            });
        });
    }

    /// The changes are in the file. Whether they left the photo, whether a file of the list was
    /// replaced, and whether the photo is just being changed.
    fn changes_written(
        &'static self,
        from: &Path,
        edit: &Edit,
        to: &Path,
        batch: bool,
    ) -> (bool, bool, bool) {
        let mut m = self.m.borrow_mut();
        let m = &mut *m;
        // Changes made while saving are not in the file, and neither is what is just being
        // typed or painted. Saving of many photos does not close the tools either.
        let busy = (m.is_drawing() || batch && !m.is_free())
            && m.list.current().is_some_and(|c| c.file.path == from);
        let taken = !busy && m.edits.get(from).is_some_and(|e| e.same_work(edit));
        if taken {
            m.changes_saved(from);
        }
        // The steps belong to pixels that are gone.
        if taken || from != to {
            m.forget_history(to);
        }
        // Files opened together are not watched, a new version has to be noticed here.
        let replaced = m.fixed && m.all.iter().any(|f| f.path == to);
        if replaced {
            for f in m.all.iter_mut().filter(|f| f.path == to) {
                *f = found(to);
            }
            m.arrange();
        }
        (taken, replaced, busy)
    }

    /// Nobody waits for the copy, so the view stays where it is.
    pub(super) fn saved_in_batch(&'static self, from: &Path, edit: &Edit, to: &Path) {
        let (taken, replaced, _) = self.changes_written(from, edit, to, true);
        if replaced {
            self.files_changed();
        }
        let here = self
            .m
            .borrow()
            .list
            .current()
            .is_some_and(|c| c.file.path == from);
        if taken && here {
            self.replace_shown();
        } else {
            self.refresh_strip();
        }
    }

    fn saved(&'static self, from: PathBuf, edit: Edit, to: PathBuf) {
        let (taken, replaced, busy) = self.changes_written(&from, &edit, &to, false);
        let (stayed, in_list) = {
            let m = self.m.borrow();
            (
                m.marked().is_none() && m.list.current().is_some_and(|c| c.file.path == from),
                !m.fixed && m.folder.as_deref() == to.parent(),
            )
        };
        // The original on screen goes back to what the file really holds.
        if stayed && taken {
            // The rectangle was chosen in what is no longer on screen.
            self.end_crop();
            self.end_studio();
        }
        if replaced {
            self.files_changed();
        }
        // The user may be at another photo by now, and that one stays as it is.
        let here = self
            .m
            .borrow()
            .list
            .current()
            .is_some_and(|c| c.file.path == from);
        if !busy && here {
            self.replace_shown();
        } else if !busy {
            self.refresh_strip();
        }
        self.message(&fill(tr().saved_as, &[("name", &file_name(&to))]), false);
        // Whoever went on changing the photo stays at it.
        if stayed && taken && in_list {
            self.show_file(to);
        }
    }

    /// Places the current image again, with its present changes.
    fn replace_shown(&'static self) {
        self.m.borrow_mut().shown = None;
        self.show_current(0.0);
        self.refresh_strip();
    }

    /// A copy is being written. On a disk that went away it never ends, and the way out of the
    /// application must stay open.
    fn quit_while_saving(&'static self) -> bool {
        if cfg!(feature = "selftest") {
            self.message(tr().still_saving, false);
            return false;
        }
        self.cancel_input();
        let a = NSAlert::new(self.mtm);
        a.setMessageText(&ns(tr().quit_saving));
        a.setInformativeText(&ns(tr().quit_anyway_note));
        a.addButtonWithTitle(&ns(tr().quit_stay))
            .setKeyEquivalent(ns_string!("\u{1b}"));
        a.addButtonWithTitle(&ns(tr().quit_anyway));
        a.runModal() - NSAlertFirstButtonReturn == 1
    }

    /// Only once nothing would be lost, or after the user agreed.
    pub(super) fn may_quit(&'static self) -> bool {
        // Unfinished work counts as well.
        self.end_typing(true);
        self.studio_up();
        if self.m.borrow().batch.is_some() {
            return self.finish_batch();
        }
        // The application on the disk is being replaced, which takes a moment. A download can
        // be left at any time.
        if super::setup::INSTALLING.load(std::sync::atomic::Ordering::Relaxed) {
            self.message(tr().update_wait, false);
            return false;
        }
        let (n, first, saving) = {
            let m = self.m.borrow();
            // A filter may be hiding it.
            let mut all = m.all.iter().map(|f| &f.path);
            let first = all
                .find(|p| m.edits.get(*p).is_some_and(Edit::is_precious))
                .cloned();
            (m.precious(), first, !m.saving.is_empty())
        };
        if saving && !self.quit_while_saving() {
            return false;
        }
        // They are there after the next start, so there is nothing to ask about.
        if self.write_edits_now() {
            return true;
        }
        if n == 0 || cfg!(feature = "selftest") {
            return true;
        }
        self.cancel_input();
        let a = NSAlert::new(self.mtm);
        a.setMessageText(&NSString::from_str(&if n == 1 {
            tr().quit_one.to_string()
        } else {
            fill(tr().quit_more, &[("count", &n)])
        }));
        a.setInformativeText(&ns(tr().quit_note));
        let can_save = first.is_some();
        if can_save {
            a.addButtonWithTitle(&ns(&more(tr().save)));
        }
        let drop = a.addButtonWithTitle(&ns(tr().quit_discard));
        drop.setKeyEquivalent(ns_string!("d"));
        drop.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
        a.addButtonWithTitle(&ns(tr().quit_stay))
            .setKeyEquivalent(ns_string!("\u{1b}"));
        let mut i = a.runModal() - NSAlertFirstButtonReturn;
        if !can_save {
            i += 1;
        }
        if i == 0 {
            // After the termination was called off.
            after(0.05, move |a| {
                if let Some(p) = &first {
                    a.show_hidden(p);
                }
                a.ask_save();
            });
        }
        i == 1
    }

    // ---- Video --------------------------------------------------------------------------------

    pub(super) fn is_playing(&self) -> bool {
        self.playing.borrow().as_ref().is_some_and(|p| !p.ending)
    }

    /// A video file is on screen, not the short video of a photo.
    pub(super) fn is_film(&self) -> bool {
        let p = self.playing.borrow();
        p.as_ref()
            .is_some_and(|p| !p.ending && matches!(p.shows, Shows::File(_)))
    }

    fn film<T>(&self, f: impl FnOnce(&mut Film) -> T) -> Option<T> {
        match self.playing.borrow_mut().as_mut().filter(|p| !p.ending) {
            Some(Playing {
                shows: Shows::File(film),
                ..
            }) => Some(f(film)),
            _ => None,
        }
    }

    pub(super) fn play(&'static self) {
        if self.is_film() {
            return self.pause_film();
        }
        if self.is_playing() {
            return self.end_video(None);
        }
        self.stop_video();
        if !self.see_photo() {
            return;
        }
        let Some((id, path)) = self
            .m
            .borrow()
            .list
            .current()
            .map(|c| (c.id, c.file.path.clone()))
        else {
            return;
        };
        if svif_core::list::is_played(&path) {
            return self.play_film(id, path);
        }
        in_background(move || {
            let found = svif_core::motion::find(&path).map(|m| match m {
                Motion::Beside(p) => Some((p, false)),
                Motion::Inside { start, len } => take_out(&path, start, len).map(|p| (p, true)),
            });
            on_main(move |a| match found {
                None => a.hud(tr().no_video),
                Some(None) => a.message(tr().video_failed, false),
                Some(Some((p, copy))) => a.play_file(id, p, copy),
            });
        });
    }

    /// Where a video over the photo goes, in points: the visible part, the whole picture
    /// around it, and how the photo is turned.
    fn video_place(&self, id: FileId) -> Option<(NSRect, NSRect, Orientation)> {
        let m = self.m.borrow();
        let wanted = m.visible
            && !m.grid
            && m.is_free()
            && m.slide_at.is_none()
            && m.shown.as_ref().is_some_and(|s| s.key.0 == id);
        let image = m.plain_size().filter(|_| wanted)?;
        let (k, top) = m.display.as_ref().map_or((1.0, 0.0), |d| (d.scale, d.image_top));
        let e = m.edit(id);
        let v = m.view.draw_rect();
        let w = e.whole(v, image);
        Some((
            ui::rect(v.x / k, v.y / k + top, v.w / k, v.h / k),
            ui::rect((w.x - v.x) / k, (w.y - v.y) / k, w.w / k, w.h / k),
            e.orient(Orientation::default()),
        ))
    }

    /// The layer of a video goes over the photo, not seen yet.
    fn lay_video(&self, layer: &CALayer, part: NSRect, whole: NSRect, turn: Orientation) -> u64 {
        let view = &self.ui.video;
        view.setFrame(part);
        ui::still(|| {
            place_turned(layer, whole, turn);
            layer.setOpacity(0.0);
            if let Some(root) = view.layer() {
                root.setMasksToBounds(true);
                root.addSublayer(layer);
            }
        });
        view.setHidden(false);
        static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        COUNT.fetch_add(1, Ordering::Relaxed)
    }

    fn play_file(&'static self, id: FileId, file: PathBuf, copy: bool) {
        let place = self.video_place(id).filter(|_| !self.is_playing());
        let Some(((part, whole, turn), url)) = place.zip(files::url(&file)) else {
            if copy {
                let _ = std::fs::remove_file(&file);
            }
            return;
        };
        let (player, layer) = unsafe {
            let p = AVPlayer::playerWithURL(&url, self.mtm);
            let l = AVPlayerLayer::playerLayerWithPlayer(Some(&p));
            (p, l)
        };
        let serial = self.lay_video(&layer, part, whole, turn);
        let done = RcBlock::new(move |_: NonNull<NSNotification>| {
            with(|a| a.end_video(Some(serial)));
        });
        let end = unsafe {
            let item = player.currentItem();
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(AVPlayerItemDidPlayToEndTimeNotification),
                item.as_deref().map(|i| i as &AnyObject),
                Some(&NSOperationQueue::mainQueue()),
                &done,
            )
        };
        #[cfg(feature = "selftest")]
        unsafe {
            player.setMuted(true);
        }
        let plain: &CALayer = &layer;
        *self.playing.borrow_mut() = Some(Playing {
            layer: plain.retain(),
            shows: Shows::Photo { player, layer, end },
            id,
            turn,
            copy: copy.then_some(file),
            serial,
            ending: false,
        });
        self.sync_motion();
        self.start_video(serial, now() + PATIENCE, None);
    }

    /// Runs the video once its first picture is ready, so that the sound does not come first.
    /// `opened` is when the file was ready, its picture has to come soon after.
    fn start_video(&'static self, serial: u64, limit: f64, opened: Option<f64>) {
        let state = match self.playing.borrow().as_ref() {
            Some(Playing {
                shows: Shows::Photo { player, layer, .. },
                serial: s,
                ending: false,
                ..
            }) if *s == serial => unsafe {
                let status = player.currentItem().map(|i| i.status());
                let ready = status == Some(AVPlayerItemStatus::ReadyToPlay);
                let failed = status.is_none_or(|s| s == AVPlayerItemStatus::Failed);
                Some((
                    failed || now() > limit || opened.is_some_and(|t| now() > t + 4.0),
                    ready,
                    layer.isReadyForDisplay(),
                    player.clone(),
                    layer.clone(),
                ))
            },
            _ => None,
        };
        match state {
            None => {}
            Some((true, ..)) => {
                self.stop_video();
                self.message(tr().video_failed, false);
            }
            Some((_, _, true, player, layer)) => {
                unsafe { player.play() };
                blend(&layer, 1.0);
            }
            Some((_, ready, ..)) => {
                let opened = opened.or(ready.then(now));
                let wait = if ready || limit - now() > PATIENCE - 1.0 {
                    0.02
                } else {
                    0.1
                };
                after(wait, move |a| a.start_video(serial, limit, opened))
            }
        }
    }

    // A video file. Its still picture is on screen like a photo, the video plays over it.

    fn play_film(&'static self, id: FileId, file: PathBuf) {
        let Some((part, whole, _)) = self.video_place(id) else {
            return;
        };
        let (volume, muted) = self.cfg(|c| (c.video_volume as f32, c.video_muted));
        let muted = muted || cfg!(feature = "selftest");
        // The number of the video is known only after its layer is in place. Its events are
        // looked at on this thread, later than that.
        let serial = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let known = serial.clone();
        let text = if self.cfg(|c| c.video_subtitles) {
            crate::player::Text::Best
        } else {
            crate::player::Text::None
        };
        let player = Player::new(file, volume, muted, text, move |e| {
            let known = known.clone();
            on_main(move |a| a.film_event(known.load(Ordering::Acquire), e));
        });
        let key = {
            let m = self.m.borrow();
            let c = m.list.current().filter(|c| c.id == id && m.cfg.video_resume);
            c.and_then(|c| svif_core::places::key(&c.file.path, c.file.size, c.file.modified))
        };
        // Told when the file is open and can jump there.
        let resumed = key.as_ref().and_then(|k| self.places().get(k));
        if let Some(at) = resumed {
            player.seek(at, true);
        }
        let layer: &CALayer = &player.layer;
        let layer = layer.retain();
        let n = self.lay_video(&layer, part, whole, Orientation::default());
        serial.store(n, Ordering::Release);
        *self.playing.borrow_mut() = Some(Playing {
            layer,
            shows: Shows::File(Box::new(Film {
                player,
                facts: None,
                whole,
                shown: false,
                ended: false,
                stirred: now(),
                dragging: false,
                target: 0.0,
                tracks: vec![],
                track: None,
                first_track: None,
                tracks_known: false,
                asked: false,
                voices: vec![],
                voice: None,
                voice_asked: false,
                key,
                resumed,
                words: None,
            })),
            id,
            turn: Orientation::default(),
            copy: None,
            serial: n,
            ending: false,
        });
        self.sync_motion();
        self.sync_film();
        after(PATIENCE, move |a| {
            // A disk that does not answer.
            let stuck = a.playing.borrow().as_ref().is_some_and(|p| p.serial == n)
                && a.film(|f| !f.shown) == Some(true);
            if stuck {
                a.stop_video();
                a.message(tr().video_failed, false);
            }
        });
    }

    fn film_event(&'static self, serial: u64, e: Event) {
        if self.playing.borrow().as_ref().is_none_or(|p| p.serial != serial) {
            return;
        }
        match e {
            Event::Opened(facts) => {
                // The pictures come as they are stored, turned ones are put upright here.
                let turn = Orientation {
                    mirror: false,
                    quarter: facts.quarters,
                };
                let lost = facts.sound_lost;
                if let Some(p) = self.playing.borrow_mut().as_mut()
                    && let Shows::File(f) = &p.shows
                {
                    p.turn = turn;
                    ui::still(|| place_turned(&p.layer, f.whole, turn));
                }
                if !facts.pictures {
                    // Nothing comes over the cover of a sound.
                    self.ui.video.setHidden(true);
                }
                let resumed = self.film(|f| {
                    let at = f
                        .resumed
                        .take()
                        .filter(|at| facts.can_seek && *at < facts.duration);
                    f.facts = Some(facts);
                    at
                });
                if lost {
                    self.hud(tr().video_no_sound);
                } else if let Some(Some(at)) = resumed {
                    self.hud(&fill(tr().resumed, &[("time", &svif_core::info::clock(at))]));
                }
            }
            Event::Shown => {
                let layer = self.playing.borrow().as_ref().map(|p| p.layer.clone());
                if let Some(l) = layer {
                    blend(&l, 1.0);
                }
                self.film(|f| (f.shown, f.stirred) = (true, now()));
                self.film_tick(serial);
            }
            // The user has jumped elsewhere since: the video is not at its end any more.
            Event::Ended(asked) if self.film(|f| f.player.seeks()) != Some(asked) => {}
            Event::Ended(_) => {
                // The next one comes after a sound that played to its end, not after one
                // that was moved there while it stood or with the slider still held.
                let sound = self.film(|f| {
                    f.ended = true;
                    f.facts.as_ref().is_some_and(|x| !x.pictures) && f.player.is_playing() && !f.dragging
                });
                self.sync_motion();
                if sound == Some(true) && self.cfg(|c| c.sound_continue) {
                    after(0.0, move |a| a.next_sound(serial));
                }
            }
            Event::Texts(tracks, chosen, all) => {
                let asked = self.film(|f| {
                    f.tracks_known = all;
                    if f.track.is_none() {
                        f.first_track = chosen;
                    }
                    if chosen.is_none() {
                        f.words = None;
                    }
                    let name = chosen.and_then(|i| tracks.get(i).cloned());
                    (f.tracks, f.track) = (tracks, chosen);
                    f.stirred = now();
                    std::mem::take(&mut f.asked).then_some(name)
                });
                if let Some(Some(name)) = asked {
                    let on = name.is_some();
                    if self.cfg(|c| c.video_subtitles) != on {
                        self.configure(move |c| c.video_subtitles = on);
                    }
                    match name {
                        Some(n) => self.hud(&fill(tr().subtitles_on, &[("name", &n)])),
                        None => self.hud(tr().subtitles_off),
                    }
                }
            }
            Event::Words(words) => {
                self.film(|f| f.words = words.filter(|_| f.track.is_some()));
            }
            Event::Sounds(voices, chosen) => {
                let asked = self.film(|f| {
                    let name = chosen.and_then(|i| voices.get(i).cloned());
                    (f.voices, f.voice) = (voices, chosen);
                    f.stirred = now();
                    std::mem::take(&mut f.voice_asked).then_some(name)
                });
                if let Some(Some(Some(name))) = asked {
                    self.hud(&fill(tr().sound_on, &[("name", &name)]));
                }
            }
            Event::Failed(why) => {
                self.stop_video();
                return self.message(&format!("{} ({why})", tr().video_failed), false);
            }
        }
        self.sync_film();
    }

    /// The next subtitles of the video that plays, and none after the last ones.
    pub(super) fn next_text(&'static self) {
        use crate::player::Text;
        let asked = self.film(|f| {
            if f.tracks.is_empty() {
                // Not yet the time to say that there are none.
                return !f.tracks_known;
            }
            let next = match f.track {
                None => Text::Best,
                Some(i) => {
                    let next = (i + 1) % f.tracks.len();
                    if Some(next) == f.first_track {
                        Text::None
                    } else {
                        Text::Track(next)
                    }
                }
            };
            f.asked = true;
            f.player.set_text(next);
            true
        });
        match asked {
            Some(true) => {}
            Some(false) => self.hud(tr().subtitles_none),
            None => {}
        }
    }

    /// The video that plays is not remembered when it is left.
    pub(super) fn forget_place(&self) {
        self.film(|f| f.key = None);
    }

    fn places(&self) -> svif_core::places::Places {
        let file = super::places_path(&self.settings);
        // A file of this kind is small. Something huge under its name is not read.
        let small = std::fs::metadata(&file).is_ok_and(|m| m.is_file() && m.len() <= 1 << 20);
        let text = if small {
            std::fs::read(file).unwrap_or_default()
        } else {
            vec![]
        };
        svif_core::places::Places::parse(&String::from_utf8_lossy(&text))
    }

    /// Where this video is left, for the next time. One that was seen to its end starts
    /// from the beginning again.
    fn keep_place(&self, f: &Film) {
        let (Some(key), Some(facts)) = (&f.key, &f.facts) else {
            return;
        };
        let at = if f.ended {
            facts.duration
        } else {
            f.player.position()
        };
        let at = svif_core::places::worth(at, facts.duration, facts.pictures);
        let mut places = self.places();
        if places.set(key, at) {
            let file = super::places_path(&self.settings);
            if let Some(dir) = file.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            memory::replace(&file, &places.text());
        }
    }

    /// These subtitles of the video that plays, or none.
    fn set_text(&'static self, track: Option<usize>) {
        use crate::player::Text;
        self.film(|f| {
            if track != f.track && track.is_none_or(|i| i < f.tracks.len()) {
                f.asked = true;
                f.player.set_text(track.map_or(Text::None, Text::Track));
            }
        });
    }

    /// The next track of sound of what plays, around.
    pub(super) fn next_voice(&'static self) {
        let next = self.film(|f| match f.voices.len() {
            0 => None,
            1 => Some(None),
            n => Some(Some(f.voice.map_or(0, |i| i + 1) % n)),
        });
        match next.flatten() {
            Some(Some(i)) => self.set_voice(i),
            Some(None) => self.hud(tr().sound_one),
            None => {}
        }
    }

    fn set_voice(&'static self, track: usize) {
        self.film(|f| {
            if Some(track) != f.voice && track < f.voices.len() {
                f.voice_asked = true;
                f.player.set_track(track);
            }
        });
    }

    /// A menu at the cursor with the subtitles of the video that plays, or with its tracks
    /// of sound.
    pub(super) fn ask_track(&'static self, sound: bool) {
        let Some((names, chosen)) = self.film(|f| {
            if sound {
                (f.voices.clone(), f.voice)
            } else {
                (f.tracks.clone(), f.track)
            }
        }) else {
            return;
        };
        if names.is_empty() {
            return;
        }
        // The choice is for this video. Another one may play by the time it is made.
        let serial = self.playing.borrow().as_ref().map_or(0, |p| p.serial);
        self.track_menu.set(serial);
        let m = NSMenu::new(self.mtm);
        let add = |name: &str, tag: usize, on: bool| {
            let i = unsafe {
                m.addItemWithTitle_action_keyEquivalent(
                    &NSString::from_str(name),
                    Some(sel!(svifTrack:)),
                    ns_string!(""),
                )
            };
            i.setTag(tag as isize);
            unsafe { i.setTarget(Some(target(self.mtm))) };
            if on {
                i.setState(NSControlStateValueOn);
            }
        };
        if !sound {
            add(tr().texts_none, TEXT_TAG, chosen.is_none());
            m.addItem(&NSMenuItem::separatorItem(self.mtm));
        }
        let first = if sound { VOICE_TAG } else { TEXT_TAG + 1 };
        for (i, name) in names.iter().take(TRACKS).enumerate() {
            add(name, first + i, chosen == Some(i));
        }
        m.popUpMenuPositioningItem_atLocation_inView(None, NSEvent::mouseLocation(), None);
        // The bar stays while the choice is told.
        self.film(|f| f.stirred = now());
    }

    /// What was chosen in the menu of `ask_track`.
    pub fn choose_track(&'static self, tag: isize) {
        let serial = self.playing.borrow().as_ref().map_or(0, |p| p.serial);
        if serial != self.track_menu.get() {
            return;
        }
        match usize::try_from(tag) {
            Ok(TEXT_TAG) => self.set_text(None),
            Ok(t) if t > TEXT_TAG && t <= TEXT_TAG + TRACKS => self.set_text(Some(t - TEXT_TAG - 1)),
            Ok(t) if (VOICE_TAG..VOICE_TAG + TRACKS).contains(&t) => self.set_voice(t - VOICE_TAG),
            _ => {}
        }
    }

    /// Subtitles for all videos or for none, and for the one that plays at once.
    pub(super) fn toggle_texts(&'static self) {
        use crate::player::Text;
        let on = !self.cfg(|c| c.video_subtitles);
        self.configure(move |c| c.video_subtitles = on);
        self.film(|f| f.player.set_text(if on { Text::Best } else { Text::None }));
    }

    /// A video file is on, not a sound.
    pub(super) fn is_video(&self) -> bool {
        self.film(|f| f.facts.as_ref().is_none_or(|x| x.pictures)) == Some(true)
    }

    /// The sound ended by itself: the next one in the list plays, when it is a sound too.
    fn next_sound(&'static self, serial: u64) {
        let here = self.playing.borrow().as_ref().is_some_and(|p| p.serial == serial)
            && self.film(|f| f.ended) == Some(true);
        let next = {
            let m = self.m.borrow();
            let i = m.list.index() + 1;
            let e = m.list.entries().get(i).filter(|_| here && m.marked().is_none());
            e.filter(|e| svif_core::list::is_sound(e.path()))
                .map(|e| (i, e.id))
        };
        if let Some((i, id)) = next {
            self.continued.set(Some(id));
            self.select(i);
        }
    }

    /// Keeps the bar of the video up to date while it plays.
    fn film_tick(&'static self, serial: u64) {
        if self
            .playing
            .borrow()
            .as_ref()
            .is_none_or(|p| p.serial != serial || p.ending)
        {
            return;
        }
        // The button went up somewhere the slider did not see it.
        let lost = self.film(|f| (f.dragging && NSEvent::pressedMouseButtons() == 0).then_some(f.target));
        if let Some(Some(t)) = lost {
            self.film_slider(t, true);
        }
        self.sync_film();
        after(0.1, move |a| a.film_tick(serial));
    }

    /// Space, P and the button: stop and go on. At the end, once more from the start.
    fn pause_film(&'static self) {
        self.film(|f| {
            if f.ended {
                f.ended = false;
                f.player.seek(0.0, true);
                f.player.set_playing(true);
            } else {
                f.player.set_playing(!f.player.is_playing());
            }
            f.stirred = now();
        });
        self.sync_motion();
        self.sync_film();
    }

    /// To a place given as a part of the whole length. `last` when the slider was let go.
    pub fn film_slider(&'static self, part: f64, last: bool) {
        self.film(|f| {
            let length = f.facts.as_ref().map_or(0.0, |x| x.duration);
            if length > 0.0 {
                // The nearest picture that can be shown at once while it is dragged.
                f.player.seek(part.clamp(0.0, 1.0) * length, last);
                f.ended = false;
            }
            (f.dragging, f.target) = (!last, part);
            f.stirred = now();
        });
        self.sync_film();
    }

    fn film_jump(&'static self, by: f64) {
        self.film(|f| {
            let length = f.facts.as_ref().map_or(0.0, |x| x.duration);
            let to = (f.player.position() + by).max(0.0);
            f.player
                .seek(if length > 0.0 { to.min(length) } else { to }, true);
            f.ended = false;
            f.stirred = now();
        });
        self.sync_film();
    }

    /// `volume` from 0 to 1 and whether it is silent, None keeps what there is.
    pub fn film_sound(&'static self, volume: Option<f64>, mute: Option<bool>) {
        let (v, muted) = self.cfg(|c| (c.video_volume, c.video_muted));
        let v = volume.map_or(v, |x| x.clamp(0.0, 1.0));
        let muted = mute.unwrap_or(muted);
        {
            let mut m = self.m.borrow_mut();
            (m.cfg.video_volume, m.cfg.video_muted) = (v, muted);
        }
        self.film_sound_changed.set(true);
        self.film(|f| {
            f.player.set_sound(v as f32, muted || cfg!(feature = "selftest"));
            f.stirred = now();
        });
        self.sync_film();
    }

    pub(super) fn keep_film_sound(&'static self) {
        if self.film_sound_changed.replace(false) {
            let (v, muted) = self.cfg(|c| (c.video_volume, c.video_muted));
            self.configure(move |c| (c.video_volume, c.video_muted) = (v, muted));
        }
    }

    /// Keys of a video file that plays. False when the key is not one of them.
    pub(super) fn film_key(&'static self, e: &NSEvent) -> bool {
        if !self.is_film() {
            return false;
        }
        let shift = e.modifierFlags().contains(NSEventModifierFlags::Shift);
        let far = if shift { JUMP.1 } else { JUMP.0 };
        let volume = self.cfg(|c| c.video_volume);
        match e.keyCode() {
            49 if !e.isARepeat() => self.pause_film(),
            49 => {}
            // At its end the arrows go to the other files again. Not a key that was held to
            // get there.
            123 | 124 if self.film(|f| f.ended) == Some(true) => return e.isARepeat(),
            123 => self.film_jump(-far),
            124 => self.film_jump(far),
            // Turning it up is a wish to hear something.
            126 => self.film_sound(Some(volume + 0.1), Some(false)),
            125 => self.film_sound(Some(volume - 0.1), None),
            _ => return false,
        }
        true
    }

    /// The mouse moved, the bar of the video comes back.
    pub(super) fn stir_film(&'static self) {
        if self.film(|f| f.stirred = now()).is_some() && self.ui.film.view.isHidden() {
            self.sync_film();
        }
    }

    /// Shows the bar of the video as the video is.
    pub(super) fn sync_film(&self) {
        let (volume, muted) = self.cfg(|c| (c.video_volume, c.video_muted));
        let (zoom, mode) = {
            let m = self.m.borrow();
            (m.view.zoom(), m.view.mode())
        };
        // The mouse on the bar or at the lower edge holds the bar, as it holds a panel.
        let held = {
            let (p, stage) = (self.m.borrow().cursor, self.ui.stage.frame().size);
            let bar = self.ui.film.view.frame();
            let inside = p.x >= 0.0 && p.x <= stage.width && p.y >= 0.0 && p.y <= stage.height;
            let on_bar = !self.ui.film.view.isHidden()
                && p.x >= bar.origin.x
                && p.x <= bar.origin.x + bar.size.width
                && p.y >= bar.origin.y;
            let under = p.x >= bar.origin.x && p.x <= bar.origin.x + bar.size.width;
            inside && (on_bar || (under && p.y >= stage.height - 4.0))
        };
        let state = self.film(|f| {
            let playing = f.player.is_playing() && !f.ended;
            let length = f.facts.as_ref().map_or(0.0, |x| x.duration);
            (
                // Never in the way of a video that plays and nobody touches. A sound has
                // nothing to be in the way of.
                f.shown
                    && (!playing
                        || f.dragging
                        || held
                        || now() - f.stirred < BAR_TIME
                        || f.facts.as_ref().is_some_and(|x| !x.pictures)),
                crate::ui::film::State {
                    at: if f.ended && length > 0.0 {
                        length
                    } else {
                        f.player.position()
                    },
                    length,
                    playing,
                    volume,
                    muted,
                    sound: f.facts.as_ref().is_none_or(|x| x.sound),
                    dragging: f.dragging,
                    pictures: f.facts.as_ref().is_none_or(|x| x.pictures),
                    zoom,
                    whole: mode == Mode::Fit,
                    width: mode == Mode::Width,
                    height: mode == Mode::Height,
                    texts: !f.tracks.is_empty(),
                    texts_on: f.track.is_some(),
                    voices: f.voices.len() > 1,
                },
                f.words.clone(),
            )
        });
        let (video, mut stage) = (self.ui.video.frame(), self.ui.stage.frame().size);
        // The thumbnails that came out of the lower edge have the bar above them.
        let strip = &self.ui.bottom.slide;
        if strip.open.get() {
            stage.height = (stage.height - strip.view.frame().size.height).max(0.0);
        }
        match &state {
            Some((bar, _, words)) => {
                let lift = crate::ui::film::lift(*bar, video.size.height.min(stage.height));
                self.ui.words.set(words.as_deref(), video, stage, lift);
            }
            None => self.ui.words.view.setHidden(true),
        }
        match state {
            Some((true, s, _)) => {
                self.ui.film.set(&s);
                self.ui.film.place(video, stage);
                self.ui.film.view.setHidden(false);
            }
            _ => match self.standing() {
                Some((part, s)) => {
                    self.ui.film.set(&s);
                    self.ui.film.place(part, stage);
                    self.ui.film.view.setHidden(false);
                }
                None => self.ui.film.view.setHidden(true),
            },
        }
    }

    /// A video or a sound that does not play has its bar too, to be started from.
    fn standing(&self) -> Option<(NSRect, crate::ui::film::State)> {
        if self.playing.borrow().is_some() {
            return None;
        }
        let (volume, muted) = self.cfg(|c| (c.video_volume, c.video_muted));
        let (id, video, zoom, mode) = {
            let m = self.m.borrow();
            let c = m.list.current().filter(|_| m.marked().is_none())?;
            let video = m.infos.get(&c.id)?.video.clone()?;
            (c.id, video, m.view.zoom(), m.view.mode())
        };
        let (part, ..) = self.video_place(id)?;
        let state = crate::ui::film::State {
            at: 0.0,
            length: video.seconds,
            playing: false,
            volume,
            muted,
            sound: !video.audio.is_empty(),
            dragging: false,
            pictures: video.song.is_none(),
            zoom,
            whole: mode == Mode::Fit,
            width: mode == Mode::Width,
            height: mode == Mode::Height,
            texts: false,
            texts_on: false,
            voices: false,
        };
        Some((part, state))
    }

    /// A video file starts by itself, once for every time it comes on screen: not again
    /// after Esc, and not while the thumbnails or a slideshow are there.
    pub(super) fn sync_autoplay(&'static self) {
        let (current, on) = {
            let m = self.m.borrow();
            let c = m.list.current().filter(|_| m.marked().is_none());
            let c = c.filter(|c| svif_core::list::is_played(&c.file.path));
            (c.map(|c| c.id), m.cfg.video_autoplay)
        };
        // One that follows the sound before it plays in any case.
        let on = on || (current.is_some() && self.continued.get() == current);
        if self.auto_played.get() == current {
            return;
        }
        // Another file came, the one before does not count any more.
        self.auto_played.set(None);
        if self.continued.get() != current {
            self.continued.set(None);
        }
        let Some(id) = current.filter(|_| on) else {
            return;
        };
        if self.playing.borrow().is_some() {
            // The user was faster.
            self.auto_played.set(current);
        } else if self.auto_wanted(id) {
            self.auto_played.set(current);
            after(AUTO, move |a| a.autoplay(id));
        }
    }

    /// The still picture of this video is on screen, nothing plays over it and nothing asks
    /// the user a question.
    fn auto_wanted(&self, id: FileId) -> bool {
        let seen = !NSApplication::sharedApplication(self.mtm).isHidden()
            && !self.ui.window.isMiniaturized()
            && self.ui.window.attachedSheet().is_none();
        seen && self.playing.borrow().is_none() && self.video_place(id).is_some()
    }

    fn autoplay(&'static self, id: FileId) {
        let file = {
            let m = self.m.borrow();
            let on = m.cfg.video_autoplay || self.continued.get() == Some(id);
            let c = m.list.current().filter(|c| c.id == id && on);
            c.map(|c| c.file.path.clone())
        };
        // When something is over it just now, P or its button starts it.
        if let Some(f) = file.filter(|_| self.auto_played.get() == Some(id) && self.auto_wanted(id)) {
            self.play_film(id, f);
        }
        // Only this once. Coming back to it later is up to the setting.
        if self.continued.get() == Some(id) {
            self.continued.set(None);
        }
    }

    /// The video file stands on a picture: paused or at its end.
    pub(super) fn film_stands(&self) -> bool {
        self.film(|f| !f.player.is_playing() || f.ended) == Some(true)
    }

    /// The picture moved or changed its size. A video file follows it, the short video of
    /// a photo ends.
    pub(super) fn move_video(&self) {
        let film = match self.playing.borrow().as_ref() {
            Some(p) if !p.ending && matches!(p.shows, Shows::File(_)) => {
                Some((p.id, p.turn, p.layer.clone()))
            }
            _ => None,
        };
        let place = film.and_then(|(id, turn, layer)| Some((self.video_place(id)?, turn, layer)));
        let Some(((part, whole, _), turn, layer)) = place else {
            self.stop_video();
            return self.sync_film();
        };
        self.ui.video.setFrame(part);
        ui::still(|| place_turned(&layer, whole, turn));
        self.film(|f| f.whole = whole);
        self.sync_film();
    }

    /// Goes back to the photo. `serial` when it comes from a video that may be gone already.
    pub(super) fn end_video(&'static self, serial: Option<u64>) {
        let (serial, layer) = {
            let mut p = self.playing.borrow_mut();
            let Some(p) = p
                .as_mut()
                .filter(|p| !p.ending && serial.is_none_or(|s| s == p.serial))
            else {
                return;
            };
            p.ending = true;
            match &p.shows {
                Shows::Photo { player, .. } => unsafe { player.pause() },
                Shows::File(f) => f.player.set_playing(false),
            }
            (p.serial, p.layer.clone())
        };
        blend(&layer, 0.0);
        self.sync_motion();
        self.sync_film();
        after(BLEND, move |a| {
            if a.playing.borrow().as_ref().is_some_and(|p| p.serial == serial) {
                a.stop_video();
            }
        });
    }

    /// Stops a video that does not belong to this file.
    pub(super) fn stop_video_of_other(&self, current: Option<FileId>) {
        let other = self
            .playing
            .borrow()
            .as_ref()
            .is_some_and(|p| Some(p.id) != current);
        if other {
            self.stop_video();
        }
    }

    /// At once, the photo is about to change.
    pub(super) fn stop_video(&self) {
        let Some(p) = self.playing.borrow_mut().take() else {
            return;
        };
        self.ui.video.setHidden(true);
        self.ui.film.view.setHidden(true);
        self.ui.words.view.setHidden(true);
        p.layer.removeFromSuperlayer();
        match p.shows {
            Shows::Photo { player, end, .. } => unsafe {
                player.pause();
                let end: &AnyObject = end.as_ref();
                NSNotificationCenter::defaultCenter().removeObserver(end);
            },
            // Its thread ends by itself. The loudness stays for the next video and the next start.
            Shows::File(f) => {
                self.keep_place(&f);
                after(0.0, |a| a.keep_film_sound())
            }
        }
        if let Some(f) = p.copy {
            let _ = std::fs::remove_file(f);
        }
        self.sync_motion();
    }

    #[cfg(feature = "selftest")]
    pub fn resize_for_check(&'static self, to: Size) {
        self.resize_to(to);
    }

    #[cfg(feature = "selftest")]
    pub fn save_for_test(&'static self, name: &str) {
        let w = {
            let m = self.m.borrow();
            let c = m.list.current().expect("an image");
            m.work(&c.file.path, m.edit(c.id))
        };
        let to = w.from.with_file_name(name);
        let old = memory::stamp_of(&to);
        self.save_copy(w, to, old);
    }

    #[cfg(feature = "selftest")]
    pub fn open_sheet(&self) -> Option<Retained<NSWindow>> {
        self.ui.window.attachedSheet()
    }

    /// Calls the open question off.
    #[cfg(feature = "selftest")]
    pub fn close_sheet(&self) {
        if let Some(s) = self.open_sheet() {
            self.ui
                .window
                .endSheet_returnCode(&s, NSAlertFirstButtonReturn + 1);
        }
    }

    /// Whether the video has a sound.
    #[cfg(feature = "selftest")]
    pub fn video_sounds(&self) -> bool {
        match self.playing.borrow().as_ref().map(|p| &p.shows) {
            Some(Shows::Photo { player, .. }) => unsafe { player.currentItem() }.is_some_and(|i| unsafe {
                i.tracks().iter().any(|t| {
                    t.assetTrack()
                        .is_some_and(|t| Some(&*t.mediaType()) == AVMediaTypeAudio)
                })
            }),
            Some(Shows::File(f)) => f.facts.as_ref().is_some_and(|x| x.sound),
            None => false,
        }
    }

    /// The tracks of sound of what plays, which one plays, whether the bar has their button,
    /// and the panels that are out: top, left, right, bottom.
    #[cfg(feature = "selftest")]
    pub fn tracks_for_test(&self) -> (Vec<String>, Option<usize>, bool, [bool; 4]) {
        let (voices, voice) = self.film(|f| (f.voices.clone(), f.voice)).unwrap_or_default();
        let ui = &self.ui;
        let out = [&ui.top.slide, &ui.left.slide, &ui.right.slide, &ui.bottom.slide].map(|s| s.open.get());
        (voices, voice, ui.film.voices_for_test(), out)
    }

    /// Shift+T, a choice in the menu of tracks, and the key that pins a panel.
    #[cfg(feature = "selftest")]
    pub fn track_for_test(&'static self, tag: Option<isize>) {
        match tag {
            Some(t) => {
                let serial = self.playing.borrow().as_ref().map_or(0, |p| p.serial);
                self.track_menu.set(serial);
                self.choose_track(t)
            }
            None => self.next_voice(),
        }
    }

    #[cfg(feature = "selftest")]
    pub fn stir_for_test(&'static self) {
        self.stir_film();
    }

    #[cfg(feature = "selftest")]
    pub fn film_seek_for_test(&self, to: f64) {
        self.film(|f| f.player.seek(to, true));
    }

    /// Back to the picture of the video, as when it cannot go on.
    #[cfg(feature = "selftest")]
    pub fn end_film_for_test(&'static self) {
        self.end_video(None);
    }

    /// The video runs and its first frame is on screen.
    #[cfg(feature = "selftest")]
    pub fn video_runs(&self) -> bool {
        match self
            .playing
            .borrow()
            .as_ref()
            .filter(|p| !p.ending)
            .map(|p| &p.shows)
        {
            Some(Shows::Photo { player, layer, .. }) => unsafe {
                player.rate() > 0.0 && layer.isReadyForDisplay()
            },
            Some(Shows::File(f)) => f.shown && f.player.is_playing() && !f.ended,
            None => false,
        }
    }

    /// Where a video file is, its length, and whether it stands at its end.
    /// In memory only, the file of the settings stays.
    #[cfg(feature = "selftest")]
    pub fn set_autoplay_for_test(&self, on: bool) {
        self.m.borrow_mut().cfg.video_autoplay = on;
    }

    /// The setting here and in its file.
    #[cfg(feature = "selftest")]
    pub fn autoplay_for_test(&self) -> (bool, bool) {
        let file = std::fs::read_to_string(&self.settings).map(|t| Config::parse(&t));
        (
            self.cfg(|c| c.video_autoplay),
            file.map_or(true, |c| c.video_autoplay),
        )
    }

    /// The zoom that makes the picture as wide as the screen, and as high.
    #[cfg(feature = "selftest")]
    pub fn sides_for_test(&self) -> (f64, f64) {
        let m = self.m.borrow();
        (m.view.side_zoom(true), m.view.side_zoom(false))
    }

    /// Only sounds are listed, the bar of a sound has no buttons for the size, and the
    /// details over the picture.
    #[cfg(feature = "selftest")]
    pub fn sound_for_test(&self) -> (bool, bool, String) {
        let m = self.m.borrow();
        let info = m.list.current().and_then(|c| m.infos.get(&c.id));
        (
            m.kind == Kind::Sounds,
            self.ui.film.sizes_hidden(),
            svif_core::info::Info::overlay("", 1, 1, info),
        )
    }

    /// The subtitles of the video that plays, which are read, the setting, and what is on screen.
    #[cfg(feature = "selftest")]
    pub fn subtitles_for_test(&self) -> (Vec<String>, Option<usize>, bool, (bool, String, NSRect)) {
        let (tracks, track) = self.film(|f| (f.tracks.clone(), f.track)).unwrap_or_default();
        (
            tracks,
            track,
            self.cfg(|c| c.video_subtitles),
            self.ui.words.state(),
        )
    }

    #[cfg(feature = "selftest")]
    pub fn film_sizes_for_test(&self) -> (String, bool, bool, bool) {
        self.ui.film.sizes()
    }

    #[cfg(feature = "selftest")]
    pub fn film_for_test(&self) -> Option<(f64, f64, bool)> {
        self.film(|f| {
            (
                f.player.position(),
                f.facts.as_ref().map_or(0.0, |x| x.duration),
                f.ended,
            )
        })
    }
}

fn blend(l: &CALayer, to: f32) {
    CATransaction::begin();
    CATransaction::setAnimationDuration(BLEND);
    l.setOpacity(to);
    CATransaction::commit();
}

/// The player only takes files, so the video from inside of a photo gets its own for a while.
fn take_out(photo: &Path, start: u64, len: u64) -> Option<PathBuf> {
    use std::io::{Read, Seek, SeekFrom};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    let to = std::env::temp_dir().join(format!("svif-video-{}-{n}.mp4", std::process::id()));
    let mut f = std::fs::File::open(photo).ok()?;
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut out = std::fs::File::create(&to).ok()?;
    if std::io::copy(&mut f.take(len), &mut out).is_err() {
        let _ = std::fs::remove_file(&to);
        return None;
    }
    Some(to)
}
