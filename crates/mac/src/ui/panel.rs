//! Floating islands and their sliding.

use super::widgets::Plain;
use super::*;
use block2::RcBlock;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::*;
use objc2_core_foundation::CGAffineTransform;
use objc2_core_graphics::{CGMutablePath, CGPath};
use objc2_foundation::*;
use objc2_quartz_core::*;
use std::cell::Cell;
use std::ptr::NonNull;
use svif_core::orientation::Orientation;

define_class!(
    /// Swallows clicks on the island but lets them through between islands.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "SvifPanel"]
    #[ivars = Cell<bool>]
    pub struct Holder;

    impl Holder {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool {
            true
        }

        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, p: NSPoint) -> Option<Retained<NSView>> {
            let only_buttons = self.ivars().get();
            // A message that is gone is only transparent, its button must not take clicks.
            let gone = only_buttons && self.alphaValue() < 0.01;
            let v: Option<Retained<NSView>> = unsafe { msg_send![super(self), hitTest: p] };
            v.filter(|v| !gone && !std::ptr::eq(&**v, self as &NSView) && (!only_buttons || v.downcast_ref::<NSButton>().is_some()))
        }

        #[unsafe(method(mouseDown:))]
        fn down(&self, _e: &NSEvent) {}
        #[unsafe(method(mouseDragged:))]
        fn dragged(&self, _e: &NSEvent) {}
        #[unsafe(method(mouseUp:))]
        fn up(&self, _e: &NSEvent) {}
        #[unsafe(method(rightMouseDown:))]
        fn right_down(&self, _e: &NSEvent) {}
        #[unsafe(method(rightMouseUp:))]
        fn right_up(&self, _e: &NSEvent) {}
    }
);

impl Holder {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let v = Self::alloc(mtm).set_ivars(Cell::new(false));
        let v: Retained<Self> = unsafe { msg_send![super(v), initWithFrame: rect(0.0, 0.0, 10.0, 10.0)] };
        v.setWantsLayer(true);
        v
    }

    /// A message must never catch a click, except on its button.
    pub fn pass_clicks(&self) {
        self.ivars().set(true);
    }
}

/// One rounded surface: shadow, blurred background, border, content.
pub struct Island {
    pub view: Retained<Holder>,
    pub content: Retained<Plain>,
    shadow: Retained<CALayer>,
    cut: Retained<CAShapeLayer>,
    effect: Retained<NSVisualEffectView>,
    fill: Retained<Plain>,
    border: Retained<CALayer>,
    radius: Cell<f64>,
}

impl Island {
    pub fn new(mtm: MainThreadMarker, radius: f64) -> Island {
        let view = Holder::new(mtm);
        let (shadow, cut) = (CALayer::new(), CAShapeLayer::new());
        shadow.setShadowOpacity(0.42);
        shadow.setShadowRadius(20.0);
        shadow.setShadowOffset(NSSize::new(0.0, 14.0));
        cut.setFillRule(unsafe { kCAFillRuleEvenOdd });
        unsafe { shadow.setMask(Some(&cut)) };
        view.layer().expect("layer backed").addSublayer(&shadow);

        let zero = rect(0.0, 0.0, 10.0, 10.0);
        // This material is a neutral grey 30 at 80 % and does not raise saturation.
        let effect = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), zero);
        effect.setMaterial(NSVisualEffectMaterial::HeaderView);
        effect.setBlendingMode(NSVisualEffectBlendingMode::WithinWindow);
        effect.setState(NSVisualEffectState::Active);
        effect.setAppearance(NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }).as_deref());
        let fill = Plain::new(mtm, zero);
        let content = Plain::new(mtm, zero);
        for v in [&*effect as &NSView, &fill, &content] {
            v.setWantsLayer(true);
            view.addSubview(v);
        }
        for v in [&*effect as &NSView, &fill] {
            if let Some(l) = v.layer() {
                l.setCornerRadius(radius);
                l.setMasksToBounds(true);
            }
        }
        let border = CALayer::new();
        border.setCornerRadius(radius);
        border.setBorderWidth(1.0);
        border.setBorderColor(Some(&line().CGColor()));
        content.layer().expect("layer backed").addSublayer(&border);
        let s = Island {
            view,
            content,
            shadow,
            cut,
            effect,
            fill,
            border,
            radius: Cell::new(radius),
        };
        s.set_blur(true);
        s
    }

    pub fn set_blur(&self, blur: bool) {
        let opaque = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceTransparency();
        let blur = blur && !opaque;
        self.effect.setHidden(!blur);
        self.fill.setHidden(blur);
        if let Some(l) = self.fill.layer() {
            l.setBackgroundColor(Some(&grey(30.0, if opaque { 1.0 } else { 0.92 }).CGColor()));
        }
    }

    pub fn resize(&self, w: f64, h: f64) {
        let b = rect(0.0, 0.0, w, h);
        if self.content.frame() == b {
            return;
        }
        self.view.setFrameSize(b.size);
        for v in [&*self.effect as &NSView, &self.fill, &self.content] {
            v.setFrame(b);
        }
        let r = self.radius.get().min(h / 2.0);
        still(|| unsafe {
            // More than half of the height breaks the background of the effect view.
            for l in [self.effect.layer(), self.fill.layer()].into_iter().flatten() {
                l.setCornerRadius(r);
            }
            self.border.setFrame(b);
            self.border.setCornerRadius(r);
            self.shadow.setFrame(b);
            let p = CGPath::with_rounded_rect(b, r, r, std::ptr::null());
            self.shadow.setShadowPath(Some(&p));
            // The background is translucent, so the shadow must not lie under it.
            let around = CGMutablePath::new();
            CGMutablePath::add_rect(
                Some(&around),
                std::ptr::null(),
                rect(-80.0, -80.0, w + 160.0, h + 160.0),
            );
            CGMutablePath::add_path(Some(&around), std::ptr::null(), Some(&p));
            self.cut.setPath(Some(&around));
        });
    }
}

/// Position of a panel on screen and out of it, with the animation between them.
pub struct Slide {
    pub view: Retained<Holder>,
    pub open: Cell<bool>,
    shown: Cell<NSPoint>,
    hidden: Cell<NSPoint>,
    run: std::rc::Rc<Cell<u32>>,
}

impl Slide {
    pub fn new(view: Retained<Holder>) -> Slide {
        view.setHidden(true);
        Slide {
            view,
            open: Cell::new(false),
            shown: Cell::new(NSPoint::ZERO),
            hidden: Cell::new(NSPoint::ZERO),
            run: Default::default(),
        }
    }

    pub fn place(&self, shown: NSPoint, hidden: NSPoint) {
        if self.shown.replace(shown) == shown && self.hidden.replace(hidden) == hidden {
            return;
        }
        self.hidden.set(hidden);
        self.run.set(self.run.get() + 1);
        self.view.setHidden(!self.open.get());
        self.view
            .setFrameOrigin(if self.open.get() { shown } else { hidden });
    }

    /// Where the panel is or is heading to.
    pub fn frame(&self) -> Rect {
        let s = self.view.frame().size;
        let o = self.shown.get();
        Rect::new(o.x, o.y, s.width, s.height)
    }

    pub fn set_open(&self, open: bool, seconds: f64) {
        if self.open.replace(open) == open {
            return;
        }
        self.run.set(self.run.get() + 1);
        self.view.setHidden(false);
        let to = if open { self.shown.get() } else { self.hidden.get() };
        if seconds <= 0.0 {
            self.view.setFrameOrigin(to);
            self.view.setHidden(!open);
            return;
        }
        let view = self.view.clone();
        let change = RcBlock::new(move |c: NonNull<NSAnimationContext>| {
            let c = unsafe { c.as_ref() };
            c.setDuration(seconds);
            let curve = if open {
                CAMediaTimingFunction::functionWithControlPoints(0.16, 1.0, 0.3, 1.0)
            } else {
                CAMediaTimingFunction::functionWithName(unsafe { kCAMediaTimingFunctionEaseIn })
            };
            c.setTimingFunction(Some(&curve));
            let a: Retained<NSView> = unsafe { msg_send![&*view, animator] };
            a.setFrameOrigin(to);
        });
        let (view, run, mine) = (self.view.clone(), self.run.clone(), self.run.get());
        let done = RcBlock::new(move || {
            if run.get() == mine {
                view.setHidden(!open);
            }
        });
        NSAnimationContext::runAnimationGroup_completionHandler(&change, Some(&done));
    }
}

/// Picture in a layer, turned and possibly mirrored. `frame` is where the turned picture goes.
pub fn place_turned(l: &CALayer, frame: NSRect, turn: Orientation) {
    let (w, h) = (frame.size.width, frame.size.height);
    let (bw, bh) = if turn.swaps_axes() { (h, w) } else { (w, h) };
    l.setBounds(rect(0.0, 0.0, bw, bh));
    l.setPosition(NSPoint::new(frame.origin.x + w / 2.0, frame.origin.y + h / 2.0));
    let (s, c) = [(0.0, 1.0), (1.0, 0.0), (0.0, -1.0), (-1.0, 0.0)][turn.quarter as usize % 4];
    // The mirror image is made before turning.
    let m = if turn.mirror { -1.0 } else { 1.0 };
    l.setAffineTransform(CGAffineTransform {
        a: c * m,
        b: s * m,
        c: -s,
        d: c,
        tx: 0.0,
        ty: 0.0,
    });
}
