//! Content of the ordinary window: folders on the left, thumbnails on the right, a bar below.

use super::grid::*;
use super::tree::Tree;
use super::widgets::*;
use super::*;
use crate::app;
use crate::command::Command;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::*;
use objc2_foundation::*;
use svif_core::grid::{LARGEST, SMALLEST};
use svif_core::lang::tr;

const BAR: f64 = 44.0;
const TREE: f64 = 240.0;

pub struct Browser {
    pub view: Retained<Plain>,
    pub grid: Retained<GridView>,
    pub tree: Retained<Tree>,
    split: Retained<NSSplitView>,
    sides: [Retained<NSView>; 2],
    placed: std::cell::Cell<bool>,
    bar: Retained<Plain>,
    line: Retained<Plain>,
    count: Retained<NSTextField>,
    empty: Retained<NSTextField>,
    slider: Retained<NSSlider>,
    photo: Retained<Button>,
    full: Retained<Button>,
}

impl Browser {
    pub fn new(mtm: MainThreadMarker) -> Browser {
        let view = Plain::new(mtm, rect(0.0, 0.0, 900.0, 560.0));
        view.setHidden(true);
        let grid = GridView::new(mtm);
        let right = GridScroll::new(mtm, &grid);
        let (tree, left) = Tree::new(mtm);
        let split = NSSplitView::initWithFrame(NSSplitView::alloc(mtm), rect(0.0, 0.0, 900.0, 516.0));
        split.setVertical(true);
        split.setDividerStyle(NSSplitViewDividerStyle::Thin);
        split.addSubview(&left);
        split.addSubview(&right);
        // The tree keeps its width when the window grows.
        split.setHoldingPriority_forSubviewAtIndex(260.0, 0);
        split.setHoldingPriority_forSubviewAtIndex(240.0, 1);

        let bar = Plain::new(mtm, rect(0.0, 0.0, 900.0, BAR));
        bar.paint(|b| {
            grey(32.0, 1.0).setFill();
            NSBezierPath::fillRect(b);
        });
        let line = separator(mtm, rect(0.0, 0.0, 900.0, 1.0));
        let count = label(mtm, &digits(13.0, Weight::Regular), &dim());
        let empty = label(mtm, &font(15.0, Weight::Regular), &dim());
        empty.setHidden(true);
        empty.setAlignment(NSTextAlignment::Center);
        let button = |cmd, text: &str, tip: &str, least: f64| {
            let w = text_width(text, Look::Text).max(least);
            let b = Button::new(mtm, Look::Text, "", cmd, tip, rect(0.0, 6.0, w, 32.0));
            b.set_text(text);
            b
        };
        let photo = button(
            Command::Grid,
            tr().photo_in_window,
            &tip(tr().photo_in_window, "G"),
            104.0,
        );
        let full = button(
            Command::Window,
            tr().full_screen,
            &tip(tr().full_screen, "Enter"),
            120.0,
        );
        let slider = unsafe {
            NSSlider::sliderWithValue_minValue_maxValue_target_action(
                SMALLEST,
                SMALLEST,
                LARGEST,
                Some(app::target(mtm)),
                Some(sel!(svifGridSize:)),
                mtm,
            )
        };
        slider.setContinuous(true);
        slider.setTrackFillColor(Some(&accent()));
        slider.setRefusesFirstResponder(true);
        slider.setToolTip(Some(&ns(&tip(tr().thumbnail_size, "+ −"))));
        slider.setAccessibilityLabel(Some(&ns(tr().thumbnail_size)));
        for v in [&*line as &NSView, &count, &photo, &full, &slider] {
            bar.addSubview(v);
        }
        view.addSubview(&split);
        view.addSubview(&empty);
        view.addSubview(&bar);
        Browser {
            view,
            grid,
            tree,
            split,
            sides: [left.into_super(), right.into_super().into_super()],
            placed: std::cell::Cell::new(false),
            bar,
            line,
            count,
            empty,
            slider,
            photo,
            full,
        }
    }

    pub fn layout(&self, s: NSSize) {
        self.view.setFrame(rect(0.0, 0.0, s.width, s.height));
        self.split.setFrame(rect(0.0, 0.0, s.width, s.height - BAR));
        // Only once, later the user decides.
        if s.width > 400.0 && !self.placed.replace(true) {
            let h = s.height - BAR;
            self.sides[0].setFrame(rect(0.0, 0.0, TREE, h));
            self.sides[1].setFrame(rect(TREE + 1.0, 0.0, s.width - TREE - 1.0, h));
            self.split.adjustSubviews();
            self.tree.widen();
        }
        self.bar.setFrame(rect(0.0, s.height - BAR, s.width, BAR));
        self.line.setFrame(rect(0.0, 0.0, s.width, 1.0));
        self.slider.setFrame(rect(s.width - 196.0, 10.0, 180.0, 24.0));
        let full = s.width - 210.0 - self.full.frame().size.width;
        let photo = full - 6.0 - self.photo.frame().size.width;
        self.full.setFrameOrigin(NSPoint::new(full, 6.0));
        self.photo.setFrameOrigin(NSPoint::new(photo, 6.0));
        self.count.setFrame(rect(14.0, 13.0, photo - 30.0, 18.0));
        self.empty
            .setFrame(rect(240.0, s.height / 2.0 - 40.0, s.width - 250.0, 24.0));
    }

    pub fn set_side(&self, v: f64) {
        if self.slider.doubleValue() != v {
            self.slider.setDoubleValue(v);
        }
        self.grid.set_side(v);
    }

    pub fn set_count(&self, count: &str) {
        set_text(&self.count, count);
    }

    /// Why there is nothing to see. Hidden otherwise, so that it does not catch the mouse.
    pub fn set_empty(&self, text: &str) {
        set_text(&self.empty, text);
        self.empty.setHidden(text.is_empty());
    }
}
