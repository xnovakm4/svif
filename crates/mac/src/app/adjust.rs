//! Light and colours of the current photo, and the history of all changes.

use super::*;
use crate::ui::adjust::{ANGLE, angle_of};
use svif_core::look::{Control, Curve, Look, Tone};
use svif_core::retouch::Stroke;

/// The oldest steps are forgotten.
const STEPS: usize = 500;

/// Something that can be taken back.
pub enum Step {
    /// The last file in `Model::trashed`.
    Trash,
    Edit(Box<EditStep>),
}

#[derive(Clone)]
pub struct EditStep {
    path: PathBuf,
    before: Edit,
    after: Edit,
    /// Moves of one drag make one step. Zero never joins.
    gesture: u64,
}

impl Model {
    /// All changes of photos go through here, so that they can be taken back.
    pub(super) fn set_edit(&mut self, path: PathBuf, after: Edit, gesture: u64) {
        let before = self.edits.get(&path).cloned().unwrap_or_default();
        if before == after {
            return;
        }
        self.undone.clear();
        match self.steps.last_mut() {
            Some(Step::Edit(s)) if gesture != 0 && s.gesture == gesture && s.path == path => {
                s.after = after.clone();
                // Back where the drag began.
                if s.before == after {
                    self.steps.pop();
                }
            }
            _ => {
                if self.steps.len() >= STEPS
                    && let Some(i) = self.steps.iter().position(|s| matches!(s, Step::Edit(_)))
                {
                    self.steps.remove(i);
                }
                self.steps.push(Step::Edit(Box::new(EditStep {
                    path: path.clone(),
                    before,
                    after: after.clone(),
                    gesture,
                })));
            }
        }
        self.put_edit(path, after);
    }

    fn put_edit(&mut self, path: PathBuf, e: Edit) {
        if e.is_empty() {
            self.edits.remove(&path);
        } else {
            self.edits.insert(path, e);
        }
    }

    /// The file is gone or its changes are saved.
    pub(super) fn forget_steps(&mut self, path: &Path) {
        self.steps
            .retain(|s| !matches!(s, Step::Edit(s) if s.path == path));
        self.undone.retain(|s| s.path != path);
    }

    /// Healing found its source. The history gets it too, so that going back and forth does not
    /// look for another one.
    pub(super) fn replace_stroke(&mut self, path: &Path, old: &Arc<Stroke>, new: &Arc<Stroke>) {
        let fix = |e: &mut Edit| {
            for s in e.strokes.iter_mut().filter(|s| Arc::ptr_eq(s, old)) {
                *s = new.clone();
            }
        };
        self.edits.get_mut(path).into_iter().for_each(fix);
        let steps = self.steps.iter_mut().filter_map(|s| match s {
            Step::Edit(s) => Some(&mut **s),
            Step::Trash => None,
        });
        for s in steps.chain(&mut self.undone).filter(|s| s.path == path) {
            fix(&mut s.before);
            fix(&mut s.after);
        }
    }

    fn is_here(&self, p: &Path) -> bool {
        // Most steps of other folders end here, without going through all files.
        (self.fixed || self.folder.as_deref() == p.parent()) && self.all.iter().any(|f| f.path == p)
    }

    /// The last step that has to do with this folder.
    fn last_step(&self) -> Option<usize> {
        self.steps.iter().rposition(|s| match s {
            Step::Trash => true,
            Step::Edit(s) => self.is_here(&s.path),
        })
    }

    pub(super) fn can_undo(&self) -> bool {
        !self.trashing.is_empty() || self.last_step().is_some()
    }

    pub(super) fn can_redo(&self) -> bool {
        self.undone.iter().any(|s| self.is_here(&s.path))
    }
}

impl App {
    // ---- History ------------------------------------------------------------------------------

    pub(super) fn undo(&'static self) {
        let step = {
            let mut m = self.m.borrow_mut();
            if !m.trashing.is_empty() {
                m.undo_next = true;
                return;
            }
            m.last_step().map(|i| m.steps.remove(i))
        };
        match step {
            None => self.hud(tr().nothing_to_undo),
            Some(Step::Trash) => self.untrash(),
            Some(Step::Edit(s)) => {
                let (path, before) = (s.path.clone(), s.before.clone());
                self.m.borrow_mut().undone.push(*s);
                self.show_step(path, before, tr().undo);
            }
        }
    }

    pub(super) fn redo(&'static self) {
        let step = {
            let mut m = self.m.borrow_mut();
            let i = m.undone.iter().rposition(|s| m.is_here(&s.path));
            i.map(|i| m.undone.remove(i))
        };
        let Some(s) = step else {
            return self.hud(tr().nothing_to_redo);
        };
        let (path, after) = (s.path.clone(), s.after.clone());
        // A later drag must not join this step.
        self.m
            .borrow_mut()
            .steps
            .push(Step::Edit(Box::new(EditStep { gesture: 0, ..s })));
        self.show_step(path, after, tr().redo);
    }

    /// Goes to the photo, a change nobody sees would be confusing.
    fn show_step(&'static self, path: PathBuf, e: Edit, what: &str) {
        self.end_crop();
        self.forget_chosen();
        let here = {
            let mut m = self.m.borrow_mut();
            m.put_edit(path.clone(), e);
            m.refined = None;
            let current = m.marked().is_none() && m.list.current().is_some_and(|c| c.file.path == path);
            current && !m.grid && m.shown.is_some()
        };
        if !here {
            {
                // It is placed again with the changed size.
                let mut m = self.m.borrow_mut();
                m.shown = None;
                m.refined = None;
            }
            self.show_hidden(&path);
        } else {
            self.edit_shown(0.0, false);
        }
        self.refresh_strip();
        self.hud(what);
    }

    /// The photo on screen has other changes than a while ago.
    pub(super) fn edit_shown(&'static self, event: f64, moving: bool) {
        {
            let mut m = self.m.borrow_mut();
            let m = &mut *m;
            let Some(s) = &m.shown else { return };
            let image = s.picture.orientation.apply(s.picture.stored);
            let size = m.edit(s.key.0).result(image);
            // Colours keep the zoom and the place.
            if m.view.image() != size {
                m.view.set_image(size);
            }
        }
        if moving {
            self.view_moving(event);
        } else {
            self.view_changed(event);
        }
    }

    // ---- Light and colours ----------------------------------------------------------------------

    pub(super) fn is_adjusting(&self) -> bool {
        self.m.borrow().adjusting
    }

    pub(super) fn toggle_adjust(&'static self) {
        if self.is_adjusting() {
            return self.end_adjust();
        }
        if !self.see_photo() {
            return;
        }
        {
            let mut m = self.m.borrow_mut();
            m.adjusting = true;
            m.panels.close_hot();
        }
        self.ui.help.view.setHidden(true);
        self.sync_adjust();
        self.sync_panels();
    }

    pub(super) fn end_adjust(&'static self) {
        if std::mem::replace(&mut self.m.borrow_mut().adjusting, false) {
            self.ui.adjust.show_lines(None);
            self.sync_panels();
        }
    }

    pub(super) fn sync_adjust(&'static self) {
        let (e, channel) = {
            let m = self.m.borrow();
            if !m.adjusting {
                return;
            }
            let e = m.list.current().map(|c| m.edit(c.id)).unwrap_or_default();
            (e, m.channel)
        };
        self.ui.adjust.set(&e, channel);
    }

    /// One move of a slider. `done` ends the step for the history.
    fn drag(&'static self, done: bool, f: impl FnOnce(&mut Edit, Size)) {
        let g = {
            let mut m = self.m.borrow_mut();
            if !std::mem::replace(&mut m.dragging, !done) {
                m.gesture += 1;
            }
            m.gesture
        };
        if !self.change(0.0, g, f) {
            self.hud(tr().still_loading);
        }
        self.sync_adjust();
    }

    pub fn slider_changed(&'static self, tag: isize, v: f64, done: bool) {
        if tag == ANGLE {
            self.drag(done, |e, image| e.straighten(angle_of(v), image));
            return self.show_lines(!done);
        }
        if let Some(c) = Control::ALL.get(tag as usize) {
            self.drag(done, |e, _| e.look.set(*c, v as f32));
        }
    }

    pub fn slider_reset(&'static self, tag: isize) {
        if tag == ANGLE {
            self.drag(true, |e, image| e.straighten(0.0, image));
        } else if let Some(c) = Control::ALL.get(tag as usize) {
            self.drag(true, |e, _| e.look.set(*c, c.range().2));
        }
    }

    pub fn curve_changed(&'static self, channel: usize, c: Curve, done: bool) {
        self.drag(done, |e, _| e.look.curves[channel] = c);
    }

    fn show_lines(&'static self, on: bool) {
        let image = on.then(|| {
            let m = self.m.borrow();
            let (k, top) = m.display.as_ref().map_or((1.0, 0.0), |d| (d.scale, d.image_top));
            let v = m.view.draw_rect();
            Rect::new(v.x / k, v.y / k + top, v.w / k, v.h / k)
        });
        self.ui.adjust.show_lines(image);
    }

    pub(super) fn run_adjust(&'static self, c: Command) {
        use Command::*;
        let tone = |t: Tone| self.drag(true, |e, _| e.look.tone = t);
        let channel = |i| {
            self.m.borrow_mut().channel = i;
            self.sync_adjust();
        };
        match c {
            CurveAll => channel(0),
            CurveRed => channel(1),
            CurveGreen => channel(2),
            CurveBlue => channel(3),
            _ if !self.see_photo() => {}
            Auto => self.improve(),
            AdjustReset => self.drag(true, |e, image| {
                e.look = Look::default();
                e.straighten(0.0, image);
            }),
            ToneColor => tone(Tone::Color),
            ToneMono => tone(Tone::Mono),
            ToneSepia => tone(Tone::Sepia),
            Negative => self.drag(true, |e, _| e.look.negative = !e.look.negative),
            _ => {}
        }
    }

    fn improve(&'static self) {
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
            let h = crate::thumbs::histogram(&path);
            on_main(move |a| {
                let same = a.m.borrow().list.current().is_some_and(|c| c.id == id);
                let Some(h) = h.filter(|_| same) else { return };
                a.drag(true, |e, _| e.look.improve(&h));
                a.hud(tr().auto);
            });
        });
    }

    #[cfg(feature = "selftest")]
    pub fn edit_for_test(&self) -> Edit {
        let m = self.m.borrow();
        m.list.current().map(|c| m.edit(c.id)).unwrap_or_default()
    }

    #[cfg(feature = "selftest")]
    pub fn adjust_for_test(&self) -> (&crate::ui::adjust::Adjust, bool) {
        (&self.ui.adjust, self.m.borrow().developed.is_some())
    }
}
