use super::*;
use crate::app;
use crate::command::Command;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::{Cell, RefCell};

#[derive(Clone, Copy, PartialEq)]
pub enum Look {
    Icon,
    Pin,
    Text,
    /// The filled button, used only where there is nothing else to do.
    Accent,
    /// A line of a list, the text starts at the left.
    Row,
    /// Somebody else draws it.
    Bare,
    /// A colour to choose.
    Swatch([u8; 3]),
}

pub struct ButtonState {
    look: Look,
    icon: &'static str,
    hover: Cell<bool>,
    on: Cell<bool>,
}

define_class!(
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    #[name = "SvifButton"]
    #[ivars = ButtonState]
    pub struct Button;

    impl Button {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _r: NSRect) {
            self.paint();
        }

        #[unsafe(method(mouseEntered:))]
        fn entered(&self, _e: &NSEvent) {
            self.ivars().hover.set(true);
            redraw(self);
        }

        #[unsafe(method(mouseExited:))]
        fn exited(&self, _e: &NSEvent) {
            self.ivars().hover.set(false);
            redraw(self);
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn first_mouse(&self, _e: Option<&NSEvent>) -> bool {
            true
        }
    }
);

impl Button {
    pub fn new(
        mtm: MainThreadMarker,
        look: Look,
        icon: &'static str,
        cmd: Command,
        tip: &str,
        frame: NSRect,
    ) -> Retained<Self> {
        let state = ButtonState {
            look,
            icon,
            hover: Cell::new(false),
            on: Cell::new(false),
        };
        let b = Self::alloc(mtm).set_ivars(state);
        let b: Retained<Self> = unsafe { msg_send![super(b), initWithFrame: frame] };
        b.setBordered(false);
        b.setTitle(ns_string!(""));
        b.setFocusRingType(NSFocusRingType::None);
        b.set_help(tip);
        if matches!(look, Look::Pin)
            || matches!(
                cmd,
                Command::Fit | Command::Fill | Command::FitWidth | Command::FitHeight | Command::Lock
            )
        {
            b.setButtonType(NSButtonType::PushOnPushOff);
        }
        b.setTag(cmd.tag());
        unsafe {
            b.setTarget(Some(app::target(mtm)));
            b.setAction(Some(sel!(svifCommand:)));
            let o = NSTrackingAreaOptions::MouseEnteredAndExited
                | NSTrackingAreaOptions::ActiveInKeyWindow
                | NSTrackingAreaOptions::InVisibleRect;
            let owner: &AnyObject = &b;
            let a = NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                o,
                Some(owner),
                None,
            );
            b.addTrackingArea(&a);
        }
        b
    }

    /// What it does and, in brackets, its key.
    pub fn set_help(&self, tip: &str) {
        super::tip::set_tip(self, tip);
        let name = tip.rsplit_once(" (").map_or(tip, |t| t.0);
        self.setAccessibilityLabel(Some(&ns(name)));
    }

    pub fn set_on(&self, on: bool) {
        if self.ivars().on.replace(on) != on {
            redraw(self);
        }
        // Clicking toggles the system state by itself; VoiceOver reads it.
        let s = if on {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        };
        if self.state() != s {
            self.setState(s);
        }
    }

    pub fn set_text(&self, s: &str) {
        let s = NSString::from_str(s);
        if self.title() != s {
            self.setTitle(&s);
            redraw(self);
        }
    }

    fn paint(&self) {
        let v = self.ivars();
        let b = self.bounds();
        let pressed = self.cell().is_some_and(|c| c.isHighlighted());
        let on = v.on.get();
        let fill = match v.look {
            Look::Accent => Some(accent()),
            Look::Bare => None,
            Look::Icon if on => Some(ink()),
            Look::Text | Look::Row if on => Some(grey(255.0, 0.26)),
            _ if pressed => Some(grey(255.0, 0.17)),
            _ if v.hover.get() => Some(grey(255.0, 0.09)),
            _ => None,
        };
        let r = if v.look == Look::Accent { 12.0 } else { 10.0 };
        if let Some(c) = fill {
            c.setFill();
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(b, r, r).fill();
        }
        if v.look == Look::Accent && (pressed || v.hover.get()) {
            grey(255.0, if pressed { 0.17 } else { 0.09 }).setFill();
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(b, r, r).fill();
        }
        if let Look::Swatch(c) = v.look {
            let r = if on { 8.0 } else { 6.5 };
            let (x, y) = (b.size.width / 2.0, b.size.height / 2.0);
            let dot = |r: f64| NSBezierPath::bezierPathWithOvalInRect(rect(x - r, y - r, 2.0 * r, 2.0 * r));
            let [red, green, blue] = c.map(|v| v as f64 / 255.0);
            NSColor::colorWithSRGBRed_green_blue_alpha(red, green, blue, 1.0).setFill();
            dot(r).fill();
            grey(255.0, if on { 1.0 } else { 0.35 }).setStroke();
            let p = dot(r);
            p.setLineWidth(if on { 2.0 } else { 1.0 });
            p.stroke();
        } else if v.look == Look::Row {
            let weight = if on { Weight::Semibold } else { Weight::Regular };
            draw_left(&self.title(), &font(13.0, weight), &ink(), 10.0, b);
        } else if v.look == Look::Bare {
        } else if v.icon.is_empty() {
            let (font, color) = match v.look {
                Look::Accent => (font(15.0, Weight::Semibold), dark()),
                _ => (digits(13.0, Weight::Medium), ink()),
            };
            draw_centered(&self.title().to_string(), &font, &color, b);
        } else {
            let (color, size) = match v.look {
                Look::Pin if on => ("#ff7a59", 15.0),
                Look::Pin => ("#b4b4b4", 15.0),
                _ if on => ("#1a1a1a", 20.0),
                _ => ("#f4f4f4", 20.0),
            };
            if let Some(i) = icons::icon(v.icon, color, size) {
                i.drawInRect(rect(
                    (b.size.width - size) / 2.0,
                    (b.size.height - size) / 2.0,
                    size,
                    size,
                ));
            }
        }
        // Reached with the keyboard.
        let me: &NSResponder = self;
        let focused = self
            .window()
            .and_then(|w| w.firstResponder())
            .is_some_and(|f| std::ptr::eq(&*f, me));
        if focused {
            accent().setStroke();
            let p = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                rect(1.0, 1.0, b.size.width - 2.0, b.size.height - 2.0),
                r - 1.0,
                r - 1.0,
            );
            p.setLineWidth(2.0);
            p.stroke();
        }
    }
}

#[derive(Clone, Copy)]
pub enum Weight {
    Regular,
    Medium,
    Semibold,
}

impl Weight {
    fn value(self) -> NSFontWeight {
        unsafe {
            match self {
                Weight::Regular => NSFontWeightRegular,
                Weight::Medium => NSFontWeightMedium,
                Weight::Semibold => NSFontWeightSemibold,
            }
        }
    }
}

pub fn font(size: f64, w: Weight) -> Retained<NSFont> {
    NSFont::systemFontOfSize_weight(size, w.value())
}

/// Digits of equal width, for numbers that change in place.
pub fn digits(size: f64, w: Weight) -> Retained<NSFont> {
    NSFont::monospacedDigitSystemFontOfSize_weight(size, w.value())
}

pub fn draw_centered(s: &str, font: &NSFont, color: &NSColor, b: NSRect) {
    let s = NSString::from_str(s);
    unsafe {
        let a = NSDictionary::<NSString, AnyObject>::from_slices::<NSString>(
            &[NSFontAttributeName, NSForegroundColorAttributeName],
            &[font as &AnyObject, color as &AnyObject],
        );
        let z = s.sizeWithAttributes(Some(&a));
        let p = NSPoint::new(
            (b.size.width - z.width) / 2.0,
            ((b.size.height - z.height) / 2.0).round(),
        );
        s.drawAtPoint_withAttributes(p, Some(&a));
    }
}

/// One line that ends with three dots when it does not fit.
fn draw_left(s: &NSString, font: &NSFont, color: &NSColor, x: f64, b: NSRect) {
    let style = NSMutableParagraphStyle::new();
    style.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    unsafe {
        let a = NSDictionary::<NSString, AnyObject>::from_slices::<NSString>(
            &[
                NSFontAttributeName,
                NSForegroundColorAttributeName,
                NSParagraphStyleAttributeName,
            ],
            &[font as &AnyObject, color as &AnyObject, &*style as &AnyObject],
        );
        let h = s.sizeWithAttributes(Some(&a)).height;
        let y = ((b.size.height - h) / 2.0).round();
        s.drawInRect_withAttributes(rect(x, y, b.size.width - 2.0 * x, h), Some(&a));
    }
}

pub fn label(mtm: MainThreadMarker, font: &NSFont, color: &NSColor) -> Retained<NSTextField> {
    let l = NSTextField::labelWithString(ns_string!(""), mtm);
    l.setFont(Some(font));
    l.setTextColor(Some(color));
    l.setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);
    l
}

/// Width of a button with this text.
pub fn text_width(s: &str, look: Look) -> f64 {
    let font = match look {
        Look::Accent => font(15.0, Weight::Semibold),
        _ => digits(13.0, Weight::Medium),
    };
    let s = NSString::from_str(s);
    unsafe {
        let a = NSDictionary::<NSString, AnyObject>::from_slices::<NSString>(
            &[NSFontAttributeName],
            &[&*font as &AnyObject],
        );
        (s.sizeWithAttributes(Some(&a)).width + 20.0).ceil()
    }
}

pub fn ns(s: &str) -> Retained<NSString> {
    NSString::from_str(s)
}

/// A tooltip with the key that does the same.
pub fn tip(text: &str, key: &str) -> String {
    format!("{text} ({key})")
}

/// The command asks something first.
pub fn more(text: &str) -> String {
    format!("{text}…")
}

/// Sets the text only when it changed, layout of text is not free.
pub fn set_text(l: &NSTextField, s: &str) {
    let s = NSString::from_str(s);
    if l.stringValue() != s {
        l.setStringValue(&s);
    }
}

fn redraw(v: &NSView) {
    v.setNeedsDisplay(true);
}

type Paint = Box<dyn Fn(NSRect)>;

define_class!(
    /// A view with top left origin that paints with a closure, or only groups other views.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "SvifBox"]
    #[ivars = RefCell<Option<Paint>>]
    pub struct Plain;

    impl Plain {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _r: NSRect) {
            if let Some(p) = &*self.ivars().borrow() {
                p(self.bounds());
            }
        }
    }

    unsafe impl NSObjectProtocol for Plain {}
);

impl Plain {
    pub fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let v = Self::alloc(mtm).set_ivars(RefCell::new(None));
        unsafe { msg_send![super(v), initWithFrame: frame] }
    }

    pub fn paint(&self, f: impl Fn(NSRect) + 'static) {
        *self.ivars().borrow_mut() = Some(Box::new(f));
        self.setNeedsDisplay(true);
    }
}

pub fn separator(mtm: MainThreadMarker, frame: NSRect) -> Retained<Plain> {
    let v = Plain::new(mtm, frame);
    v.paint(|b| {
        line().setFill();
        NSBezierPath::fillRect(b);
    });
    v
}
