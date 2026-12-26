//! Panel with the steps of the photo on screen.

use super::panel::*;
use super::widgets::*;
use super::*;
use crate::command::Command;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::{Cell, RefCell};
use svif_core::lang::tr;

const WIDTH: f64 = 236.0;
/// What the panel takes of the width.
pub const HISTORY_PLACE: f64 = WIDTH + 2.0 * GAP;
const ROW: f64 = 28.0;
const HEAD: f64 = 40.0;

pub struct History {
    pub slide: Slide,
    pub island: Island,
    scroll: Retained<NSScrollView>,
    body: Retained<Plain>,
    /// Buttons are kept, there may be hundreds of steps.
    rows: RefCell<Vec<Retained<Button>>>,
    count: Cell<usize>,
    at: Cell<usize>,
    height: Cell<f64>,
    mtm: MainThreadMarker,
}

impl History {
    pub fn new(mtm: MainThreadMarker) -> History {
        let island = Island::new(mtm, RADIUS);
        let title = label(mtm, &font(12.0, Weight::Semibold), &dim());
        set_text(&title, tr().history);
        title.setFrame(rect(16.0, 13.0, WIDTH - 32.0, 17.0));
        island.content.addSubview(&title);
        let zero = rect(0.0, 0.0, WIDTH, ROW);
        let body = Plain::new(mtm, zero);
        let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), zero);
        scroll.setDrawsBackground(false);
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setScrollerStyle(NSScrollerStyle::Overlay);
        scroll.setBorderType(NSBorderType::NoBorder);
        scroll.setDocumentView(Some(&body));
        island.content.addSubview(&scroll);
        History {
            slide: Slide::new(island.view.clone()),
            island,
            scroll,
            body,
            rows: Default::default(),
            count: Cell::new(1),
            at: Cell::new(0),
            height: Cell::new(0.0),
            mtm,
        }
    }

    /// `left` and `top` are taken by something else.
    pub fn layout(&self, s: NSSize, left: f64, top: f64) {
        let list = self.count.get() as f64 * ROW;
        // The rest is reached by scrolling. The photo and its details stay visible.
        let h = (HEAD + list + 8.0)
            .min((s.height * 0.6).max(200.0))
            .min(s.height - top - 2.0 * GAP)
            .max(HEAD + ROW);
        self.island.resize(WIDTH, h);
        self.scroll.setFrame(rect(0.0, HEAD, WIDTH, h - HEAD - 8.0));
        let y = ((s.height - h) / 2.0).max(top + GAP).round();
        self.slide
            .place(NSPoint::new(left + GAP, y), NSPoint::new(-WIDTH - 60.0, y));
        // Otherwise the user may have scrolled elsewhere.
        if self.height.replace(h) != h {
            self.show_present();
        }
    }

    pub fn show_present(&self) {
        let y = self.at.get() as f64 * ROW;
        // One more on both sides, so that it is clear where it goes on.
        self.body
            .scrollRectToVisible(rect(0.0, y - ROW, WIDTH, 3.0 * ROW));
    }

    /// `at` is the present step, those behind it were taken back. True when the panel needs
    /// another height.
    pub fn set(&self, names: &[String], at: usize) -> bool {
        let mut rows = self.rows.borrow_mut();
        while rows.len() < names.len() {
            let i = rows.len();
            let b = Button::new(
                self.mtm,
                Look::Row,
                "",
                Command::History,
                tr().history_step,
                rect(8.0, i as f64 * ROW, WIDTH - 16.0, ROW),
            );
            b.setTag(i as isize);
            unsafe { b.setAction(Some(sel!(svifHistory:))) };
            self.body.addSubview(&b);
            rows.push(b);
        }
        for (i, b) in rows.iter().enumerate() {
            b.setHidden(i >= names.len());
            let Some(n) = names.get(i) else { continue };
            if b.title().to_string() != *n {
                b.set_text(n);
                b.setAccessibilityLabel(Some(&ns(n)));
            }
            b.set_on(i == at);
            b.setAlphaValue(if i > at { 0.45 } else { 1.0 });
        }
        let other = self.count.replace(names.len()) != names.len();
        if other {
            self.body
                .setFrameSize(NSSize::new(WIDTH, names.len() as f64 * ROW));
        }
        if self.at.replace(at) != at || other {
            self.show_present();
        }
        other
    }

    /// The middle of a step in the window.
    #[cfg(feature = "selftest")]
    pub fn row_for_test(&self, i: usize) -> Option<Retained<Button>> {
        self.rows.borrow().get(i).cloned()
    }
}
