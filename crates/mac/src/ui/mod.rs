//! Views. They only show state and send commands; decisions are made in `app`.

pub mod adjust;
pub mod bottom;
pub mod browser;
pub mod canvas;
pub mod crop;
pub mod film;
pub mod grid;
pub mod history;
pub mod icons;
pub mod motion;
pub mod panel;
pub mod resize;
pub mod side;
pub mod stage;
pub mod studio;
pub mod tip;
pub mod top;
pub mod tree;
pub mod widgets;

use objc2::rc::Retained;
use objc2_app_kit::NSColor;
use objc2_core_foundation::CGRect;
use objc2_foundation::{NSPoint, NSRect, NSSize};
use objc2_quartz_core::CATransaction;
use svif_core::geom::{Point, Rect, Size};

pub const GAP: f64 = 12.0;
pub const RADIUS: f64 = 18.0;

pub fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    CGRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

pub fn from_ns(r: NSRect) -> Rect {
    Rect::new(r.origin.x, r.origin.y, r.size.width, r.size.height)
}

pub fn point(p: NSPoint) -> Point {
    Point::new(p.x, p.y)
}

/// Neutral grey 0..255.
pub fn grey(v: f64, alpha: f64) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(v / 255.0, v / 255.0, v / 255.0, alpha)
}
pub fn ink() -> Retained<NSColor> {
    grey(244.0, 1.0)
}
pub fn dim() -> Retained<NSColor> {
    grey(180.0, 1.0)
}
pub fn dark() -> Retained<NSColor> {
    grey(26.0, 1.0)
}
pub fn line() -> Retained<NSColor> {
    grey(255.0, 0.13)
}
pub fn accent() -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 122.0 / 255.0, 89.0 / 255.0, 1.0)
}

/// Changes that are not saved yet.
pub fn changed() -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 0.72, 0.25, 1.0)
}

/// A dot at the right top corner of a thumbnail with changes that are not saved.
pub fn badge() -> Retained<objc2_quartz_core::CALayer> {
    let l = objc2_quartz_core::CALayer::new();
    l.setBackgroundColor(Some(&changed().CGColor()));
    l.setBorderColor(Some(&grey(0.0, 0.55).CGColor()));
    l.setBorderWidth(1.5);
    l.setCornerRadius(BADGE / 2.0);
    l
}
pub const BADGE: f64 = 12.0;

/// Changes layers without the implicit animations.
pub fn still<T>(f: impl FnOnce() -> T) -> T {
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    let r = f();
    CATransaction::commit();
    r
}
