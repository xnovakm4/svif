//! Thumbnails of the folder in a scrolling grid. Only what is visible exists as layers.

use super::panel::place_turned;
use super::*;
use crate::app;
use crate::thumbs::{Thumb, plain_folder};
use crate::ui::widgets::ns;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_quartz_core::*;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use svif_core::grid::Grid;
use svif_core::lang::tr;
use svif_core::list::FileId;
use svif_core::orientation::Orientation;

#[derive(Clone, PartialEq)]
pub struct Item {
    pub id: FileId,
    pub name: String,
    pub turn: Orientation,
    /// Has changes that are not saved.
    pub edited: bool,
    pub folder: bool,
}

struct Tile {
    outer: Retained<CALayer>,
    image: Retained<CALayer>,
    text: Retained<CATextLayer>,
    badge: Retained<CALayer>,
    /// Size of the thumbnail in it, 0 for none.
    side: i32,
}

#[derive(Default)]
pub struct GridState {
    grid: Cell<Grid>,
    items: RefCell<Vec<Item>>,
    tiles: RefCell<HashMap<FileId, Tile>>,
    current: Cell<usize>,
    busy: Cell<bool>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "SvifGrid"]
    #[ivars = GridState]
    pub struct GridView;

    impl GridView {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool {
            true
        }
        #[unsafe(method(mouseDown:))]
        fn down(&self, e: &NSEvent) {
            let Some(i) = self.item_at(e) else { return };
            app::with(|a| {
                a.focus_photos();
                a.select_tile(i);
                if e.clickCount() == 2 {
                    a.open_tile(e.timestamp());
                }
            });
        }
        #[unsafe(method(rightMouseDown:))]
        fn right_down(&self, e: &NSEvent) {
            if let Some(i) = self.item_at(e) {
                app::with(|a| a.select_tile(i));
            }
        }
        #[unsafe(method(rightMouseUp:))]
        fn right_up(&self, e: &NSEvent) {
            if self.item_at(e).is_some() {
                let p = self.convertPoint_fromView(e.locationInWindow(), None);
                crate::menu::context_menu(self.mtm()).popUpMenuPositioningItem_atLocation_inView(None, p, Some(self));
            }
        }
        #[unsafe(method(magnifyWithEvent:))]
        fn magnify(&self, e: &NSEvent) {
            app::with(|a| a.scale_grid(1.0 + e.magnification()));
        }
    }
);

define_class!(
    #[unsafe(super(NSScrollView))]
    #[thread_kind = MainThreadOnly]
    #[name = "SvifGridScroll"]
    #[ivars = ()]
    pub struct GridScroll;

    impl GridScroll {
        #[unsafe(method(reflectScrolledClipView:))]
        fn scrolled(&self, v: &NSClipView) {
            unsafe { msg_send![super(self), reflectScrolledClipView: v] }
            self.changed();
        }
        #[unsafe(method(tile))]
        fn tile_views(&self) {
            unsafe { msg_send![super(self), tile] }
            self.changed();
        }
        #[unsafe(method(scrollWheel:))]
        fn wheel(&self, e: &NSEvent) {
            if e.modifierFlags().intersects(NSEventModifierFlags::Command | NSEventModifierFlags::Control) {
                let d = e.scrollingDeltaY();
                let d = if e.hasPreciseScrollingDeltas() { d * 0.01 } else { d.signum() * 0.12 };
                app::with(|a| a.scale_grid(d.exp()));
            } else {
                unsafe { msg_send![super(self), scrollWheel: e] }
            }
        }
    }
);

impl GridScroll {
    pub fn new(mtm: MainThreadMarker, grid: &GridView) -> Retained<Self> {
        let v = Self::alloc(mtm).set_ivars(());
        let v: Retained<Self> = unsafe { msg_send![super(v), initWithFrame: rect(0.0, 0.0, 100.0, 100.0)] };
        v.setHasVerticalScroller(true);
        v.setAutohidesScrollers(true);
        v.setDrawsBackground(true);
        v.setBackgroundColor(&grey(24.0, 1.0));
        v.setDocumentView(Some(grid));
        v
    }

    fn changed(&self) {
        let g = self.documentView().and_then(|v| v.downcast::<GridView>().ok());
        if let Some(g) = g
            && g.fits()
        {
            app::with(|a| a.grid_moved());
        }
    }
}

impl GridView {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let v = Self::alloc(mtm).set_ivars(GridState::default());
        let v: Retained<Self> = unsafe { msg_send![super(v), initWithFrame: rect(0.0, 0.0, 10.0, 10.0)] };
        v.setWantsLayer(true);
        v.setAccessibilityLabel(Some(&ns(tr().thumbnails)));
        v
    }

    fn item_at(&self, e: &NSEvent) -> Option<usize> {
        let p = self.convertPoint_fromView(e.locationInWindow(), None);
        self.ivars().grid.get().at(point(p))
    }

    pub fn grid(&self) -> Grid {
        self.ivars().grid.get()
    }

    /// Visible part: top and height.
    pub fn window_part(&self) -> (f64, f64) {
        let b = self.enclosingScrollView().map(|s| s.contentView().bounds());
        b.map_or((0.0, 0.0), |b| (b.origin.y, b.size.height))
    }

    fn scroll_to(&self, y: f64) {
        if let Some(s) = self.enclosingScrollView() {
            let c = s.contentView();
            let most = (self.frame().size.height - c.bounds().size.height).max(0.0);
            c.scrollToPoint(NSPoint::new(0.0, y.clamp(0.0, most).round()));
            s.reflectScrolledClipView(&c);
        }
    }

    pub fn set_items(&self, items: Vec<Item>, current: usize) {
        let v = self.ivars();
        if *v.items.borrow() != items {
            *v.items.borrow_mut() = items;
        }
        v.current.set(current);
        self.fits();
        self.layout_tiles();
    }

    pub fn set_side(&self, side: f64) {
        let v = self.ivars();
        let mut g = v.grid.get();
        if g.side == side {
            return;
        }
        // What the user looks at stays in place.
        let (top, height) = self.window_part();
        let seen = g.visible(top, top + height);
        let i = if seen.contains(&v.current.get()) {
            v.current.get()
        } else {
            seen.start
        };
        let offset = if g.count > 0 { g.cell(i).y - top } else { 0.0 };
        g.side = side;
        v.grid.set(g);
        self.fits();
        if g.count > 0 {
            self.scroll_to(v.grid.get().cell(i).y - offset);
        }
        self.layout_tiles();
    }

    /// `reveal` scrolls to it.
    pub fn set_current(&self, i: usize, reveal: bool) {
        let v = self.ivars();
        v.current.set(i);
        let g = v.grid.get();
        if reveal && i < g.count {
            let (top, height) = self.window_part();
            let to = g.reveal(i, top, height);
            if to != top {
                self.scroll_to(to);
            }
        }
        self.layout_tiles();
    }

    /// Adapts to the width of the scroll view and to the number of items.
    fn fits(&self) -> bool {
        let v = self.ivars();
        if v.busy.replace(true) {
            return false;
        }
        let mut g = v.grid.get();
        let b = self.enclosingScrollView().map(|s| s.contentView().bounds().size);
        if let Some(b) = b {
            g.width = b.width;
            g.count = v.items.borrow().len();
            v.grid.set(g);
            let s = NSSize::new(b.width, g.height().max(b.height));
            if self.frame().size != s {
                self.setFrameSize(s);
            }
        }
        v.busy.set(false);
        true
    }

    /// Visible items first, then the next ones in both directions.
    pub fn needed(&self) -> Vec<FileId> {
        let v = self.ivars();
        let (g, (top, h)) = (v.grid.get(), self.window_part());
        let (seen, near) = (g.visible(top, top + h), g.visible(top - h, top + 2.0 * h));
        let items = v.items.borrow();
        seen.clone()
            .chain(near.filter(|i| !seen.contains(i)))
            .filter_map(|i| items.get(i).map(|x| x.id))
            .collect()
    }

    pub fn update(&self, get: &dyn Fn(FileId) -> Option<Thumb>) {
        still(|| {
            for (id, tile) in self.ivars().tiles.borrow_mut().iter_mut() {
                if let Some(t) = get(*id)
                    && t.side > tile.side
                {
                    unsafe { tile.image.setContents(Some(t.image.as_ref())) };
                    tile.image.setBackgroundColor(None);
                    tile.side = t.side;
                }
            }
        });
    }

    #[cfg(feature = "selftest")]
    pub fn missing(&self) -> Vec<FileId> {
        let v = self.ivars();
        let (top, h) = self.window_part();
        let (items, tiles) = (v.items.borrow(), v.tiles.borrow());
        v.grid
            .get()
            .visible(top, top + h)
            .map(|i| items[i].id)
            .filter(|id| !tiles.get(id).is_some_and(|t| t.side > 0))
            .collect()
    }
    #[cfg(feature = "selftest")]
    pub fn scroll_for_test(&self, y: f64) {
        self.scroll_to(y);
    }

    pub fn layout_tiles(&self) {
        let v = self.ivars();
        let Some(root) = self.layer() else { return };
        let (g, items) = (v.grid.get(), v.items.borrow());
        let mut tiles = v.tiles.borrow_mut();
        let (top, h) = self.window_part();
        let range = g.visible(top - 200.0, top + h + 200.0);
        let keep: HashSet<FileId> = range.clone().filter_map(|i| items.get(i).map(|x| x.id)).collect();
        tiles.retain(|id, t| {
            let k = keep.contains(id);
            if !k {
                t.outer.removeFromSuperlayer();
            }
            k
        });
        let scale = self.window().map_or(2.0, |w| w.backingScaleFactor());
        still(|| {
            for i in range {
                let Some(item) = items.get(i) else { continue };
                let t = tiles.entry(item.id).or_insert_with(|| {
                    let (outer, image, text) = (CALayer::new(), CALayer::new(), CATextLayer::new());
                    image.setContentsGravity(unsafe { kCAGravityResizeAspect });
                    if !item.folder {
                        image.setBackgroundColor(Some(&grey(255.0, 0.05).CGColor()));
                    } else if let Some(i) = plain_folder() {
                        unsafe { image.setContents(Some(i.as_ref())) };
                    }
                    text.setFontSize(11.0);
                    text.setAlignmentMode(unsafe { kCAAlignmentCenter });
                    text.setTruncationMode(unsafe { kCATruncationMiddle });
                    // The text draws itself later, outside of this transaction, and would fade.
                    let none = NSNull::null();
                    let none: &ProtocolObject<dyn CAAction> = ProtocolObject::from_ref(&*none);
                    text.setActions(Some(&NSDictionary::from_slices(
                        &[ns_string!("contents")],
                        &[none],
                    )));
                    outer.setCornerRadius(8.0);
                    outer.addSublayer(&image);
                    outer.addSublayer(&text);
                    let badge = badge();
                    outer.addSublayer(&badge);
                    root.addSublayer(&outer);
                    Tile {
                        outer,
                        image,
                        text,
                        badge,
                        side: 0,
                    }
                });
                let c = g.cell(i);
                let on = i == v.current.get();
                t.outer.setFrame(rect(c.x, c.y, c.w, c.h));
                t.outer
                    .setBackgroundColor(on.then(|| grey(255.0, 0.13).CGColor()).as_deref());
                t.outer.setBorderWidth(if on { 2.0 } else { 0.0 });
                t.outer.setBorderColor(Some(&accent().CGColor()));
                place_turned(&t.image, rect(7.0, 7.0, c.w - 14.0, g.side - 10.0), item.turn);
                t.badge.setHidden(!item.edited);
                t.badge.setFrame(rect(c.w - BADGE - 7.0, 7.0, BADGE, BADGE));
                t.text.setContentsScale(scale);
                t.text.setFrame(rect(6.0, g.side + 2.0, c.w - 12.0, 16.0));
                t.text.setForegroundColor(Some(
                    &if item.edited {
                        changed()
                    } else if on {
                        ink()
                    } else {
                        dim()
                    }
                    .CGColor(),
                ));
                unsafe { t.text.setString(Some(&NSString::from_str(&item.name))) };
            }
        });
    }
}
