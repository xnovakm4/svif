//! Light and colours of the current photo.

use super::*;
use crate::ui::adjust::{ANGLE, angle_of};
use svif_core::look::{Control, Curve, Look, Tone};

impl App {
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
