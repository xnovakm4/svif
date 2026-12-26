//! Changing the photo: turning, cropping, resizing and saving a copy. And its short video.

use super::*;
use crate::memory;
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
    player: Retained<AVPlayer>,
    layer: Retained<AVPlayerLayer>,
    end: Retained<ProtocolObject<dyn NSObjectProtocol>>,
    /// Copy of a video that is stored inside the photo.
    copy: Option<PathBuf>,
    serial: u64,
    /// The photo is coming back.
    ending: bool,
}

/// How the photo and its video change into each other.
const BLEND: f64 = 0.22;
/// How long a video may take to open, for example from a disk that sleeps or from the network.
const PATIENCE: f64 = 60.0;

impl Model {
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

    /// Only once nothing would be lost, or after the user agreed.
    pub(super) fn may_quit(&'static self) -> bool {
        // Unfinished work counts as well.
        self.end_typing(true);
        self.studio_up();
        if self.m.borrow().batch.is_some() {
            return self.finish_batch();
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
        if saving {
            self.message(tr().still_saving, false);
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

    pub(super) fn play(&'static self) {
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

    fn play_file(&'static self, id: FileId, file: PathBuf, copy: bool) {
        let wanted = {
            let m = self.m.borrow();
            m.visible
                && !m.grid
                && m.is_free()
                && m.slide_at.is_none()
                && m.shown.as_ref().is_some_and(|s| s.key.0 == id)
        };
        let url = files::url(&file).filter(|_| wanted && !self.is_playing());
        let Some(url) = url else {
            if copy {
                let _ = std::fs::remove_file(&file);
            }
            return;
        };
        // In points: the visible result, and the whole image around it.
        let (part, whole, turn) = {
            let m = self.m.borrow();
            let Some(image) = m.plain_size() else { return };
            let (k, top) = m.display.as_ref().map_or((1.0, 0.0), |d| (d.scale, d.image_top));
            let e = m.edit(id);
            let v = m.view.draw_rect();
            let w = e.whole(v, image);
            (
                ui::rect(v.x / k, v.y / k + top, v.w / k, v.h / k),
                ui::rect((w.x - v.x) / k, (w.y - v.y) / k, w.w / k, w.h / k),
                e.orient(Orientation::default()),
            )
        };
        let (player, layer) = unsafe {
            let p = AVPlayer::playerWithURL(&url, self.mtm);
            let l = AVPlayerLayer::playerLayerWithPlayer(Some(&p));
            (p, l)
        };
        let view = &self.ui.video;
        view.setFrame(part);
        ui::still(|| {
            place_turned(&layer, whole, turn);
            layer.setOpacity(0.0);
            if let Some(root) = view.layer() {
                root.setMasksToBounds(true);
                root.addSublayer(&layer);
            }
        });
        view.setHidden(false);
        static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let serial = COUNT.fetch_add(1, Ordering::Relaxed);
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
        *self.playing.borrow_mut() = Some(Playing {
            player,
            layer,
            end,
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
        let state = self
            .playing
            .borrow()
            .as_ref()
            .filter(|p| p.serial == serial && !p.ending)
            .map(|p| unsafe {
                let status = p.player.currentItem().map(|i| i.status());
                let ready = status == Some(AVPlayerItemStatus::ReadyToPlay);
                let failed = status.is_none_or(|s| s == AVPlayerItemStatus::Failed);
                (
                    failed || now() > limit || opened.is_some_and(|t| now() > t + 4.0),
                    ready,
                    p.layer.isReadyForDisplay(),
                    p.player.clone(),
                    p.layer.clone(),
                )
            });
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

    /// Goes back to the photo. `serial` when it comes from a video that may be gone already.
    pub(super) fn end_video(&'static self, serial: Option<u64>) {
        let (serial, player, layer) = {
            let mut p = self.playing.borrow_mut();
            let Some(p) = p
                .as_mut()
                .filter(|p| !p.ending && serial.is_none_or(|s| s == p.serial))
            else {
                return;
            };
            p.ending = true;
            (p.serial, p.player.clone(), p.layer.clone())
        };
        unsafe { player.pause() };
        blend(&layer, 0.0);
        self.sync_motion();
        after(BLEND, move |a| {
            if a.playing.borrow().as_ref().is_some_and(|p| p.serial == serial) {
                a.stop_video();
            }
        });
    }

    /// At once, the photo is about to change.
    pub(super) fn stop_video(&self) {
        let Some(p) = self.playing.borrow_mut().take() else {
            return;
        };
        self.ui.video.setHidden(true);
        unsafe {
            p.player.pause();
            let end: &AnyObject = p.end.as_ref();
            NSNotificationCenter::defaultCenter().removeObserver(end);
        }
        let l: &CALayer = &p.layer;
        l.removeFromSuperlayer();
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
        let p = self.playing.borrow();
        let item = p.as_ref().and_then(|p| unsafe { p.player.currentItem() });
        item.is_some_and(|i| unsafe {
            i.tracks().iter().any(|t| {
                t.assetTrack()
                    .is_some_and(|t| Some(&*t.mediaType()) == AVMediaTypeAudio)
            })
        })
    }

    /// The video runs and its first frame is on screen.
    #[cfg(feature = "selftest")]
    pub fn video_runs(&self) -> bool {
        self.playing
            .borrow()
            .as_ref()
            .is_some_and(|p| unsafe { p.player.rate() > 0.0 && p.layer.isReadyForDisplay() })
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
