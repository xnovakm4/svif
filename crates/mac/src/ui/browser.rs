//! Content of the ordinary window: folders on the left, thumbnails on the right, a bar below.

use super::grid::*;
use super::tree::Tree;
use super::widgets::*;
use super::*;
use crate::app;
use crate::command::Command;
use crate::menu;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly, msg_send, sel};
use objc2_app_kit::*;
use objc2_foundation::*;
use svif_core::grid::{LARGEST, SMALLEST};
use svif_core::lang::{fill, tr};
use svif_core::list::{Arrangement, Kind, SortBy};

const BAR: f64 = 44.0;
const TREE: f64 = 240.0;
/// Sorting, filtering and searching.
const TOOLS: f64 = 44.0;

pub struct Browser {
    pub view: Retained<Plain>,
    pub grid: Retained<GridView>,
    pub tree: Retained<Tree>,
    split: Retained<NSSplitView>,
    sides: [Retained<NSView>; 2],
    placed: std::cell::Cell<bool>,
    bar: Retained<Plain>,
    line: Retained<Plain>,
    name: Retained<NSTextField>,
    details: Retained<NSTextField>,
    changed: Retained<NSTextField>,
    save_all: Retained<Button>,
    size: std::cell::Cell<NSSize>,
    pub search: Retained<NSSearchField>,
    sort: Retained<NSPopUpButton>,
    order: Retained<Button>,
    kind: Retained<NSPopUpButton>,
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
        let scroll = GridScroll::new(mtm, &grid);
        let right = Plain::new(mtm, rect(0.0, 0.0, 700.0, 516.0));
        right.paint(|b| {
            grey(24.0, 1.0).setFill();
            NSBezierPath::fillRect(b);
        });
        let popup = |x: f64, names: &[&str], commands: &[Command], tip: &str| {
            let p = NSPopUpButton::initWithFrame_pullsDown(
                NSPopUpButton::alloc(mtm),
                rect(x, 9.0, 60.0, 26.0),
                false,
            );
            for (n, c) in names.iter().zip(commands) {
                p.addItemWithTitle(&ns(n));
                if let Some(i) = p.lastItem() {
                    i.setTag(c.tag());
                    unsafe {
                        i.setTarget(Some(app::target(mtm)));
                        i.setAction(Some(sel!(svifCommand:)));
                    }
                }
            }
            p.setRefusesFirstResponder(true);
            super::tip::set_tip(&p, tip);
            p.setAccessibilityLabel(Some(&ns(tip)));
            p.sizeToFit();
            right.addSubview(&p);
            p
        };
        let sort = popup(12.0, &menu::sort_names(), &menu::SORTS, tr().sort);
        let x = 12.0 + sort.frame().size.width + 4.0;
        let order = Button::new(
            mtm,
            Look::Text,
            "",
            Command::SortReverse,
            tr().sort_descending,
            rect(x, 7.0, 32.0, 30.0),
        );
        right.addSubview(&order);
        let kind = popup(x + 44.0, &menu::kind_names(), &menu::KINDS, tr().show_only);
        let x = x + 44.0 + kind.frame().size.width + 12.0;
        let search = NSSearchField::initWithFrame(
            NSSearchField::alloc(mtm),
            rect(x, 9.0, (700.0 - 12.0 - x).max(60.0), 26.0),
        );
        search.setPlaceholderString(Some(&ns(tr().search)));
        super::tip::set_tip(&search, &tip(tr().search, "Cmd+F"));
        search.setSendsSearchStringImmediately(true);
        unsafe {
            search.setTarget(Some(app::target(mtm)));
            search.setAction(Some(sel!(svifSearch:)));
            let _: () = msg_send![&search, setDelegate: app::target(mtm)];
        }
        right.addSubview(&search);
        // Follows the width of the pane, which the user may make very narrow for a while.
        search.setTranslatesAutoresizingMaskIntoConstraints(false);
        let end = search
            .trailingAnchor()
            .constraintEqualToAnchor_constant(&right.trailingAnchor(), -12.0);
        end.setPriority(900.0);
        for c in [
            end,
            search
                .leadingAnchor()
                .constraintEqualToAnchor_constant(&right.leadingAnchor(), x),
            search
                .topAnchor()
                .constraintEqualToAnchor_constant(&right.topAnchor(), 9.0),
            search.widthAnchor().constraintGreaterThanOrEqualToConstant(60.0),
        ] {
            c.setActive(true);
        }
        scroll.setFrame(rect(0.0, TOOLS, 700.0, 516.0 - TOOLS));
        scroll.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        right.addSubview(&scroll);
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
        let name = label(mtm, &digits(13.0, Weight::Medium), &ink());
        let details = label(mtm, &digits(11.0, Weight::Regular), &dim());
        details.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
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
        super::tip::set_tip(&slider, &tip(tr().thumbnail_size, "+ −"));
        slider.setAccessibilityLabel(Some(&ns(tr().thumbnail_size)));
        let changed = label(mtm, &digits(13.0, Weight::Medium), &changed());
        changed.setAlignment(NSTextAlignment::Right);
        changed.setHidden(true);
        let save_all = button(
            Command::SaveAll,
            &more(tr().save_all),
            &tip(tr().save_all, "Shift+S"),
            90.0,
        );
        save_all.setHidden(true);
        for v in [
            &*line as &NSView,
            &name,
            &details,
            &changed,
            &save_all,
            &photo,
            &full,
            &slider,
        ] {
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
            sides: [left.into_super(), right.into_super()],
            placed: std::cell::Cell::new(false),
            bar,
            line,
            name,
            details,
            changed,
            save_all,
            size: std::cell::Cell::new(NSSize::ZERO),
            search,
            sort,
            order,
            kind,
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
        self.size.set(s);
        // How many photos are changed takes a part of the place for the name.
        let mut end = photo;
        if !self.changed.isHidden() {
            let b = self.save_all.frame().size.width;
            let w = self.changed.cell().map_or(0.0, |c| c.cellSize().width.ceil());
            end = photo - 6.0 - b;
            self.save_all.setFrameOrigin(NSPoint::new(end, 6.0));
            end -= w + 6.0;
            self.changed.setFrame(rect(end, 13.0, w, 18.0));
        }
        self.name.setFrame(rect(14.0, 5.0, (end - 30.0).max(0.0), 18.0));
        self.details
            .setFrame(rect(14.0, 23.0, (end - 30.0).max(0.0), 16.0));
        self.empty
            .setFrame(rect(240.0, s.height / 2.0 - 40.0, s.width - 250.0, 24.0));
    }

    /// Width of the pane with thumbnails.
    #[cfg(feature = "selftest")]
    pub fn squeeze_for_test(&self, w: f64) {
        self.split
            .setPosition_ofDividerAtIndex(self.split.frame().size.width - w, 0);
    }
    /// The right end of the search field and of the pane.
    #[cfg(feature = "selftest")]
    pub fn search_for_test(&self) -> (f64, f64) {
        self.view.layoutSubtreeIfNeeded();
        let f = self.search.frame();
        (f.origin.x + f.size.width, self.sides[1].frame().size.width)
    }

    pub fn set_side(&self, v: f64) {
        if self.slider.doubleValue() != v {
            self.slider.setDoubleValue(v);
        }
        self.grid.set_side(v);
    }

    pub fn set_status(&self, name: &str, details: &str) {
        set_text(&self.name, name);
        set_text(&self.details, details);
        // The end may not fit.
        super::tip::set_tip(&self.details, details);
    }

    /// Photos of the folder with changes that are not saved.
    pub fn set_changed(&self, count: usize) {
        let text = if count == 0 {
            String::new()
        } else {
            fill(tr().edited_count, &[("count", &count)])
        };
        if self.changed.stringValue().to_string() == text {
            return;
        }
        set_text(&self.changed, &text);
        self.changed.setHidden(count == 0);
        self.save_all.setHidden(count == 0);
        self.layout(self.size.get());
    }

    pub fn set_arrangement(&self, a: &Arrangement) {
        let sort = match a.by {
            SortBy::Name => Command::SortName,
            SortBy::Date => Command::SortDate,
            SortBy::Size => Command::SortSize,
            SortBy::Type => Command::SortType,
        };
        let kind = match a.kind {
            Kind::All => Command::ShowAll,
            Kind::Pictures => Command::ShowPictures,
            Kind::Raw => Command::ShowRaw,
            Kind::Drawings => Command::ShowDrawings,
            Kind::Videos => Command::ShowVideos,
            Kind::Sounds => Command::ShowSounds,
            Kind::Supported => Command::ShowSupported,
        };
        self.sort.selectItemWithTag(sort.tag());
        self.kind.selectItemWithTag(kind.tag());
        self.order.set_text(if a.descending { "↓" } else { "↑" });
        let s = ns(&a.search);
        if self.search.stringValue() != s {
            self.search.setStringValue(&s);
        }
    }

    /// Why there is nothing to see. Hidden otherwise, so that it does not catch the mouse.
    pub fn set_empty(&self, text: &str) {
        set_text(&self.empty, text);
        self.empty.setHidden(text.is_empty());
    }
}
