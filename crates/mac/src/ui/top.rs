//! Upper panel: folder name, position and thumbnails.

use super::panel::*;
use super::widgets::*;
use super::*;
use crate::app;
use crate::command::Command;
use crate::thumbs::Thumb;
use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_quartz_core::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use svif_core::lang::tr;
use svif_core::list::FileId;
use svif_core::orientation::Orientation;
use svif_core::strip::{DEFAULT_RATIO, Strip};

pub const HEIGHT: f64 = 136.0;
const THUMB: f64 = 64.0;
const LIFT: f64 = 6.0;
/// Width of the panel with only a few photos.
const LEAST: f64 = 1080.0;
/// What stays of the panel beside the cursor when it gets narrower.
const HOLD: f64 = 60.0;

pub struct Item {
    pub id: FileId,
    pub turn: Orientation,
    /// Has changes that are not saved.
    pub edited: bool,
}

struct Tile {
    outer: Retained<CALayer>,
    image: Retained<CALayer>,
    badge: Retained<CALayer>,
    loaded: bool,
    frame: NSRect,
    turn: Orientation,
}

pub struct StripState {
    strip: RefCell<Strip>,
    items: RefCell<Vec<Item>>,
    ratios: RefCell<HashMap<FileId, f64>>,
    tiles: RefCell<HashMap<FileId, Tile>>,
    mark: Retained<CALayer>,
    current: Cell<usize>,
    hover: Cell<Option<usize>>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "SvifStrip"]
    #[ivars = StripState]
    pub struct StripView;

    impl StripView {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn first_mouse(&self, _e: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn down(&self, e: &NSEvent) {
            if let Some(i) = self.item_at(self.convertPoint_fromView(e.locationInWindow(), None)) {
                app::with(|a| a.select(i));
            }
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll(&self, e: &NSEvent) {
            let (x, y) = (e.scrollingDeltaX(), e.scrollingDeltaY());
            let d = if x.abs() > y.abs() { x } else { y };
            self.scroll_by(-d * if e.hasPreciseScrollingDeltas() { 1.0 } else { 40.0 });
        }

        #[unsafe(method(isAccessibilityElement))]
        fn is_element(&self) -> bool {
            true
        }

        #[unsafe(method_id(accessibilityRole))]
        fn role(&self) -> Option<Retained<NSString>> {
            Some(unsafe { NSAccessibilityListRole }.copy())
        }
    }
);

impl StripView {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let mark = CALayer::new();
        mark.setBackgroundColor(Some(&accent().CGColor()));
        mark.setCornerRadius(1.5);
        mark.setZPosition(2.0);
        let v = Self::alloc(mtm).set_ivars(StripState {
            strip: RefCell::new(Strip::new(THUMB, 8.0)),
            items: RefCell::default(),
            ratios: RefCell::default(),
            tiles: RefCell::default(),
            mark,
            current: Cell::new(0),
            hover: Cell::new(None),
        });
        let v: Retained<Self> = unsafe { msg_send![super(v), initWithFrame: rect(0.0, 0.0, 10.0, 10.0)] };
        v.setWantsLayer(true);
        let l = v.layer().expect("layer backed");
        l.setMasksToBounds(true);
        l.addSublayer(&v.ivars().mark);
        v.setAccessibilityLabel(Some(&ns(tr().thumbnails)));
        v
    }

    pub fn scroll_by(&self, points: f64) {
        self.ivars().strip.borrow_mut().scroll(points);
        self.layout_tiles(false);
        app::with(|a| {
            a.request_thumbs();
            // Thumbnails kept from before show up right away.
            a.thumbs_ready();
        });
    }

    #[cfg(feature = "selftest")]
    pub fn missing(&self) -> usize {
        let v = self.ivars();
        let s = v.strip.borrow();
        let items = v.items.borrow();
        let tiles = v.tiles.borrow();
        s.visible(0.0)
            .filter(|i| !tiles.get(&items[*i].id).is_some_and(|t| t.loaded))
            .count()
    }

    /// How many thumbnails have a dot.
    #[cfg(feature = "selftest")]
    pub fn dots(&self) -> usize {
        let tiles = self.ivars().tiles.borrow();
        tiles.values().filter(|t| !t.badge.isHidden()).count()
    }

    fn item_at(&self, p: NSPoint) -> Option<usize> {
        let v = self.ivars();
        let s = v.strip.borrow();
        s.visible(0.0).find(|i| {
            let (x, w) = s.item(*i);
            p.x >= x && p.x < x + w && p.y >= 4.0
        })
    }

    pub fn set_items(&self, items: Vec<Item>, current: usize) {
        let v = self.ivars();
        *v.items.borrow_mut() = items;
        v.current.set(current);
        self.relayout();
    }

    fn relayout(&self) {
        let v = self.ivars();
        let items = v.items.borrow();
        let ratios = v.ratios.borrow();
        let ratio = |i: &Item| {
            let r = ratios.get(&i.id).copied().unwrap_or(DEFAULT_RATIO);
            if i.turn.swaps_axes() { 1.0 / r } else { r }
        };
        v.strip
            .borrow_mut()
            .set_ratios(items.iter().map(ratio), Some(v.current.get()));
    }

    pub fn set_current(&self, i: usize, center: bool, animate: bool) {
        let v = self.ivars();
        v.current.set(i);
        if center {
            v.strip.borrow_mut().center(i);
        }
        self.layout_tiles(animate);
    }

    pub fn set_hover(&self, p: Option<NSPoint>) {
        let h = p
            .map(|p| self.convertPoint_fromView(p, None))
            .filter(|p| self.mouse_inRect(*p, self.bounds()))
            .and_then(|p| self.item_at(p));
        if self.ivars().hover.replace(h) != h {
            self.layout_tiles(false);
        }
    }

    /// Visible items first, then the ones about to come.
    pub fn needed(&self) -> Vec<FileId> {
        let v = self.ivars();
        let (s, items) = (v.strip.borrow(), v.items.borrow());
        let (seen, near) = (s.visible(0.0), s.visible(800.0));
        let rest = near.clone().filter(|i| !seen.contains(i));
        seen.clone()
            .chain(rest)
            .filter_map(|i| items.get(i).map(|x| x.id))
            .collect()
    }

    /// Fills in thumbnails that arrived. True when they changed the widths.
    pub fn update(&self, get: &dyn Fn(FileId) -> Option<Thumb>) -> bool {
        let v = self.ivars();
        let ids = self.needed();
        let mut moved = false;
        let mut fresh = vec![];
        for id in ids {
            let loaded = v.tiles.borrow().get(&id).is_some_and(|t| t.loaded);
            if !loaded && let Some(t) = get(id) {
                moved |= v.ratios.borrow_mut().insert(id, t.ratio) != Some(t.ratio);
                fresh.push((id, t));
            }
        }
        if moved {
            self.relayout();
        }
        if !fresh.is_empty() {
            self.layout_tiles(false);
        }
        still(|| {
            for (id, t) in fresh {
                if let Some(tile) = v.tiles.borrow_mut().get_mut(&id) {
                    unsafe { tile.image.setContents(Some(t.image.as_ref())) };
                    tile.loaded = true;
                }
            }
        });
        moved
    }

    fn layout_tiles(&self, animate: bool) {
        let v = self.ivars();
        let Some(root) = self.layer() else { return };
        v.strip.borrow_mut().set_view(self.bounds().size.width);
        let (s, items) = (v.strip.borrow(), v.items.borrow());
        let mut tiles = v.tiles.borrow_mut();
        let range = s.visible(200.0);
        let keep: std::collections::HashSet<FileId> =
            range.clone().filter_map(|i| items.get(i).map(|x| x.id)).collect();
        tiles.retain(|id, t| {
            let k = keep.contains(id);
            if !k {
                t.outer.removeFromSuperlayer();
            }
            k
        });
        CATransaction::begin();
        CATransaction::setDisableActions(!animate);
        CATransaction::setAnimationDuration(0.14);
        CATransaction::setAnimationTimingFunction(Some(&CAMediaTimingFunction::functionWithControlPoints(
            0.16, 1.0, 0.3, 1.0,
        )));
        for i in range {
            let Some(item) = items.get(i) else { continue };
            let (x, w) = s.item(i);
            let current = i == v.current.get();
            let frame = rect(x, if current { 12.0 - LIFT } else { 12.0 }, w, THUMB);
            let new = !tiles.contains_key(&item.id);
            let t = tiles.entry(item.id).or_insert_with(|| {
                let (outer, image) = (CALayer::new(), CALayer::new());
                image.setCornerRadius(7.0);
                image.setMasksToBounds(true);
                image.setContentsGravity(unsafe { kCAGravityResizeAspectFill });
                image.setBackgroundColor(Some(&grey(255.0, 0.09).CGColor()));
                outer.addSublayer(&image);
                let badge = badge();
                outer.addSublayer(&badge);
                outer.setShadowRadius(6.0);
                outer.setShadowOffset(NSSize::new(0.0, 8.0));
                root.addSublayer(&outer);
                Tile {
                    outer,
                    image,
                    badge,
                    loaded: false,
                    frame: NSRect::ZERO,
                    turn: Orientation {
                        mirror: false,
                        quarter: 255,
                    },
                }
            });
            let place = |t: &mut Tile| {
                if t.frame.size != frame.size || t.turn != item.turn {
                    place_turned(&t.image, rect(0.0, 0.0, w, THUMB), item.turn);
                    t.turn = item.turn;
                }
                t.outer.setFrame(frame);
                t.badge.setHidden(!item.edited);
                t.badge.setFrame(rect(w - BADGE - 4.0, 4.0, BADGE, BADGE));
                t.frame = frame;
                t.outer.setOpacity(if current || v.hover.get() == Some(i) {
                    1.0
                } else {
                    0.72
                });
                t.outer.setShadowOpacity(if current { 0.75 } else { 0.0 });
                t.outer.setZPosition(if current { 1.0 } else { 0.0 });
            };
            if new { still(|| place(t)) } else { place(t) }
        }
        let c = v.current.get();
        v.mark.setHidden(c >= s.len());
        if c < s.len() {
            let (x, w) = s.item(c);
            v.mark.setFrame(rect(x + w * 0.22, 83.0, w * 0.56, 3.0));
        }
        CATransaction::commit();
    }
}

pub struct Top {
    pub slide: Slide,
    pub island: Island,
    pub strip: Retained<StripView>,
    name: Retained<NSTextField>,
    count: Retained<NSTextField>,
    pub pin: Retained<Button>,
    line: Retained<Plain>,
    /// The window, and how much of its top the camera takes.
    room: Cell<(NSSize, f64)>,
}

impl Top {
    pub fn new(mtm: MainThreadMarker) -> Top {
        let island = Island::new(mtm, RADIUS);
        let strip = StripView::new(mtm);
        let name = label(mtm, &font(13.0, Weight::Semibold), &ink());
        let count = label(mtm, &digits(13.0, Weight::Regular), &dim());
        let pin = Button::new(
            mtm,
            Look::Pin,
            icons::PIN,
            Command::PinTop,
            &tip(tr().pin, "1"),
            rect(0.0, 0.0, 28.0, 28.0),
        );
        let line = separator(mtm, rect(0.0, 0.0, 1.0, 1.0));
        for v in [&*line as &NSView, &strip, &name, &count, &pin] {
            island.content.addSubview(v);
        }
        island.view.setAccessibilityLabel(Some(&ns(tr().thumbnails)));
        Top {
            slide: Slide::new(island.view.clone()),
            island,
            strip,
            name,
            count,
            pin,
            line,
            room: Default::default(),
        }
    }

    pub fn layout(&self, screen: NSSize, safe_top: f64) {
        self.room.set((screen, safe_top));
        self.fit(None);
        self.strip
            .set_current(self.strip.ivars().current.get(), true, false);
    }

    /// As wide as the thumbnails need, when there is place for them. `hold` is where the cursor
    /// is when it is over the panel: the panel gets narrower only as far as it stays under it.
    pub fn fit(&self, hold: Option<f64>) {
        let (screen, safe_top) = self.room.get();
        let most = screen.width - 2.0 * GAP;
        let need = self.strip.ivars().strip.borrow().content() + 32.0;
        let now = self.island.content.frame().size.width;
        // The panel is in the middle.
        let under = hold.map_or(0.0, |x| 2.0 * ((x - screen.width / 2.0).abs() + HOLD));
        let least = LEAST.max(under.min(now));
        let w = need.max(least).min(most).round();
        if w == now && self.strip.frame().size.width == w - 32.0 {
            let x = ((screen.width - w) / 2.0).round();
            return self
                .slide
                .place(NSPoint::new(x, safe_top + GAP), NSPoint::new(x, -HEIGHT - 60.0));
        }
        self.island.resize(w, HEIGHT);
        self.pin.setFrameOrigin(NSPoint::new(w - 14.0 - 28.0, 10.0));
        self.strip.setFrame(rect(16.0, 38.0, w - 32.0, 86.0));
        self.strip.ivars().strip.borrow_mut().widen(w - 32.0);
        self.strip.layout_tiles(false);
        self.line.setFrame(rect(14.0, 123.0, w - 28.0, 1.0));
        let x = ((screen.width - w) / 2.0).round();
        self.slide
            .place(NSPoint::new(x, safe_top + GAP), NSPoint::new(x, -HEIGHT - 60.0));
        self.header();
    }

    fn header(&self) {
        let w = self.island.content.frame().size.width;
        self.name.sizeToFit();
        self.count.sizeToFit();
        let (n, c) = (self.name.frame().size, self.count.frame().size);
        let nw = n.width.min(w - 80.0 - c.width);
        self.name
            .setFrame(rect(12.0, 24.0 - n.height / 2.0, nw, n.height));
        self.count
            .setFrameOrigin(NSPoint::new(12.0 + nw + 8.0, 24.0 - c.height / 2.0));
    }

    pub fn set_title(&self, folder: &str, count: &str) {
        set_text(&self.name, folder);
        set_text(&self.count, count);
        self.header();
        unsafe { self.strip.setAccessibilityValue(Some(&NSString::from_str(count))) };
    }
}
