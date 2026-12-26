//! Help at the cursor: what a control does and its key.
//!
//! The text of each control is its accessibility help, so VoiceOver knows it as well. The tips of
//! the system come late, look foreign over a photo and do not follow panels that slide.

use super::panel::Island;
use super::widgets::*;
use super::*;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, Message};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::{Cell, RefCell};

const WIDEST: f64 = 380.0;
const FAR: f64 = 8.0;

pub struct Tip {
    pub island: Island,
    label: Retained<NSTextField>,
    /// The control under the cursor.
    over: RefCell<Option<Retained<NSView>>>,
    /// Grows with every change of `over`, so that late timers know they are late.
    turn: Cell<u32>,
    hidden_at: Cell<f64>,
}

/// Where the tip goes: next to controls at the sides, above those at the bottom, else under them.
pub fn place(target: Rect, tip: Size, stage: Size) -> Point {
    let c = Point::new(target.x + target.w / 2.0, target.y + target.h / 2.0);
    let side = c.y > stage.h * 0.12 && c.y < stage.h * 0.88;
    let (x, y) = if side && target.right() < stage.w * 0.12 {
        (target.right() + FAR, c.y - tip.h / 2.0)
    } else if side && target.x > stage.w * 0.88 {
        (target.x - FAR - tip.w, c.y - tip.h / 2.0)
    } else if c.y > stage.h / 2.0 {
        (c.x - tip.w / 2.0, target.y - FAR - tip.h)
    } else {
        (c.x - tip.w / 2.0, target.bottom() + FAR)
    };
    let fit = |v: f64, len: f64, all: f64| v.min(all - len - 6.0).max(6.0).round();
    Point::new(fit(x, tip.w, stage.w), fit(y, tip.h, stage.h))
}

/// The nearest view with a help text, from `v` up to `root`.
fn helpful(v: Option<Retained<NSView>>, root: &NSView) -> Option<Retained<NSView>> {
    let mut v = v;
    while let Some(x) = v {
        if std::ptr::eq(&*x, root) {
            return None;
        }
        if x.accessibilityHelp().is_some_and(|h| h.length() > 0) {
            return Some(x);
        }
        v = unsafe { x.superview() };
    }
    None
}

impl Tip {
    pub fn new(mtm: MainThreadMarker) -> Tip {
        let island = Island::new(mtm, 9.0);
        island.view.pass_clicks();
        island.view.setHidden(true);
        let label = label(mtm, &font(12.5, Weight::Medium), &ink());
        label.setMaximumNumberOfLines(0);
        label.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
        island.content.addSubview(&label);
        Tip {
            island,
            label,
            over: RefCell::new(None),
            turn: Cell::new(0),
            hidden_at: Cell::new(-10.0),
        }
    }

    /// The cursor is over `v`. Says how long to wait before `show` gets the number.
    pub fn over(&self, v: Option<Retained<NSView>>, root: &NSView, now: f64) -> Option<(f64, u32)> {
        let v = helpful(v, root);
        let same = match (&*self.over.borrow(), &v) {
            (Some(a), Some(b)) => std::ptr::eq(&**a, &**b),
            (None, None) => true,
            _ => false,
        };
        if same {
            return None;
        }
        self.hide(now);
        let any = v.is_some();
        *self.over.borrow_mut() = v;
        // Going along a row of buttons shows them one after another.
        let soon = now - self.hidden_at.get() < 0.4;
        any.then_some((if soon { 0.08 } else { 0.45 }, self.turn.get()))
    }

    /// Puts the tip away until the cursor comes to another control.
    pub fn hide(&self, now: f64) {
        self.turn.set(self.turn.get().wrapping_add(1));
        if !self.island.view.isHidden() {
            self.island.view.setHidden(true);
            self.hidden_at.set(now);
        }
    }

    pub fn leave(&self, now: f64) {
        self.hide(now);
        *self.over.borrow_mut() = None;
    }

    pub fn show(&self, turn: u32, stage: &NSView) {
        if turn != self.turn.get() {
            return;
        }
        let Some(v) = self.over.borrow().clone() else {
            return;
        };
        if v.isHiddenOrHasHiddenAncestor() || v.window().is_none() {
            return;
        }
        let Some(text) = v.accessibilityHelp() else { return };
        set_text(&self.label, &text.to_string());
        let z = self.label.cell().map_or(NSSize::new(100.0, 16.0), |c| {
            c.cellSizeForBounds(rect(0.0, 0.0, WIDEST, 600.0))
        });
        let (w, h) = (z.width.ceil(), z.height.ceil());
        self.label.setFrame(rect(9.0, 6.0, w, h));
        self.island.resize(w + 18.0, h + 12.0);
        // Only the part of the control that is on screen, some are inside of scrolled views. A view
        // that does not clip says more is visible than it has.
        let seen = NSIntersectionRect(v.visibleRect(), v.bounds());
        let target = from_ns(v.convertRect_toView(seen, Some(stage)));
        let s = stage.bounds().size;
        let p = place(
            target,
            Size::new(w + 18.0, h + 12.0),
            Size::new(s.width, s.height),
        );
        self.island.view.setFrameOrigin(NSPoint::new(p.x, p.y));
        self.island.view.setHidden(false);
    }

    #[cfg(feature = "selftest")]
    pub fn state(&self) -> Option<(String, Rect)> {
        let f = from_ns(self.island.view.frame());
        (!self.island.view.isHidden()).then(|| (self.label.stringValue().to_string(), f))
    }
}

/// Gives a control its help.
pub fn set_tip(v: &NSView, text: &str) {
    v.setAccessibilityHelp(Some(&ns(text)));
}

/// Buttons and the like without any help.
#[cfg(feature = "selftest")]
pub fn without_help(v: &NSView, found: &mut Vec<String>, seen: &mut usize) {
    if v.downcast_ref::<NSButton>().is_some() || v.downcast_ref::<NSSlider>().is_some() {
        *seen += 1;
        if v.accessibilityHelp().is_none_or(|h| h.length() == 0) {
            found.push(format!("{:?} {:?}", v.accessibilityLabel(), v.class()));
        }
    }
    // The buttons inside belong to the field.
    if v.downcast_ref::<NSSearchField>().is_some() {
        return;
    }
    for s in v.subviews().iter() {
        without_help(&s.retain(), found, seen);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beside_the_control_and_inside_the_window() {
        let stage = Size::new(1000., 700.);
        let tip = Size::new(200., 28.);
        let at = |x, y| {
            let t = Rect::new(x, y, 36., 36.);
            let p = place(t, tip, stage);
            let r = Rect::new(p.x, p.y, tip.w, tip.h);
            assert!(r.x >= 0. && r.y >= 0. && r.right() <= stage.w && r.bottom() <= stage.h);
            let apart = r.right() <= t.x || r.x >= t.right() || r.bottom() <= t.y || r.y >= t.bottom();
            assert!(apart, "{t:?} {r:?}");
            p
        };
        assert_eq!(at(20., 300.), Point::new(64., 304.));
        assert_eq!(at(950., 300.).x, 742.);
        assert!(at(500., 650.).y < 650.);
        assert!(at(500., 20.).y > 56.);
        for x in [0., 480., 964.] {
            for y in [0., 340., 664.] {
                at(x, y);
            }
        }
    }
}
