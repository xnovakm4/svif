//! The window, the root view that receives all input, and messages over the image.

use super::panel::*;
use super::widgets::*;
use super::*;
use crate::app;
use crate::command::Command;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_quartz_core::CADisplayLink;
use std::cell::Cell;
use svif_core::lang::tr;

define_class!(
    #[unsafe(super(NSWindow))]
    #[thread_kind = MainThreadOnly]
    #[name = "SvifWindow"]
    pub struct Window;

    impl Window {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_be_key(&self) -> bool {
            true
        }
        #[unsafe(method(canBecomeMainWindow))]
        fn can_be_main(&self) -> bool {
            true
        }
        #[unsafe(method(becomeKeyWindow))]
        fn became_key(&self) {
            unsafe { msg_send![super(self), becomeKeyWindow] }
            app::with(|a| a.key_changed());
        }
        #[unsafe(method(resignKeyWindow))]
        fn resigned_key(&self) {
            unsafe { msg_send![super(self), resignKeyWindow] }
            app::with(|a| a.key_changed());
        }
        /// Whatever is pressed, its help has served.
        #[unsafe(method(sendEvent:))]
        fn send(&self, e: &NSEvent) {
            use NSEventType as T;
            if matches!(e.r#type(), T::LeftMouseDown | T::RightMouseDown | T::ScrollWheel | T::KeyDown) {
                app::with(|a| a.hide_tip());
            }
            unsafe { msg_send![super(self), sendEvent: e] }
        }
        /// The system would push the window under the menu bar.
        #[unsafe(method(constrainFrameRect:toScreen:))]
        fn constrain(&self, r: NSRect, s: Option<&NSScreen>) -> NSRect {
            if self.styleMask().contains(NSWindowStyleMask::Titled) {
                unsafe { msg_send![super(self), constrainFrameRect: r, toScreen: s] }
            } else {
                r
            }
        }
        #[unsafe(method(miniaturize:))]
        fn minimize(&self, sender: Option<&AnyObject>) {
            app::with(|a| a.out_of_sight());
            unsafe { msg_send![super(self), miniaturize: sender] }
        }
        /// The red button. The window itself is kept for the next image.
        #[unsafe(method(windowShouldClose:))]
        fn should_close(&self, _sender: &AnyObject) -> bool {
            app::with(|a| a.leave());
            false
        }
    }
);

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "SvifStage"]
    pub struct Stage;

    unsafe impl NSObjectProtocol for Stage {}

    impl Stage {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool {
            true
        }
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_keys(&self) -> bool {
            true
        }
        #[unsafe(method(acceptsFirstMouse:))]
        fn first_mouse(&self, _e: Option<&NSEvent>) -> bool {
            false
        }

        #[unsafe(method(setFrameSize:))]
        fn set_size(&self, s: NSSize) {
            unsafe { msg_send![super(self), setFrameSize: s] }
            app::with(|a| a.window_resized());
        }
        #[unsafe(method(viewDidEndLiveResize))]
        fn resize_ended(&self) {
            unsafe { msg_send![super(self), viewDidEndLiveResize] }
            app::with(|a| a.window_resized());
        }
        #[unsafe(method(viewDidChangeBackingProperties))]
        fn scale_changed(&self) {
            unsafe { msg_send![super(self), viewDidChangeBackingProperties] }
            app::with(|a| a.window_resized());
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, e: &NSEvent) {
            app::with(|a| a.key_down(e));
        }
        #[unsafe(method(keyUp:))]
        fn key_up(&self, e: &NSEvent) {
            app::with(|a| a.key_up(e));
        }
        /// Shortcuts with digits go by the position of the key: on a Czech keyboard the digits
        /// are only reachable with Shift.
        #[unsafe(method(performKeyEquivalent:))]
        fn key_equivalent(&self, e: &NSEvent) -> bool {
            app::with(|a| a.key_equivalent(e)).unwrap_or(false)
                || unsafe { msg_send![super(self), performKeyEquivalent: e] }
        }

        #[unsafe(method(mouseMoved:))]
        fn moved(&self, e: &NSEvent) {
            app::with(|a| a.mouse_moved(e));
        }
        #[unsafe(method(mouseEntered:))]
        fn entered(&self, e: &NSEvent) {
            app::with(|a| a.mouse_moved(e));
        }
        #[unsafe(method(mouseExited:))]
        fn exited(&self, _e: &NSEvent) {
            app::with(|a| a.mouse_left());
        }
        #[unsafe(method(mouseDown:))]
        fn down(&self, e: &NSEvent) {
            app::with(|a| a.mouse_down(e));
        }
        #[unsafe(method(mouseDragged:))]
        fn dragged(&self, e: &NSEvent) {
            app::with(|a| a.mouse_dragged(e));
        }
        #[unsafe(method(mouseUp:))]
        fn up(&self, e: &NSEvent) {
            app::with(|a| a.mouse_up(e));
        }
        #[unsafe(method(rightMouseDown:))]
        fn right_down(&self, e: &NSEvent) {
            app::with(|a| a.right_down(e));
        }
        #[unsafe(method(rightMouseUp:))]
        fn right_up(&self, e: &NSEvent) {
            app::with(|a| a.right_up(e));
        }
        #[unsafe(method(otherMouseDown:))]
        fn other_down(&self, e: &NSEvent) {
            app::with(|a| a.other_down(e));
        }
        #[unsafe(method(scrollWheel:))]
        fn scroll(&self, e: &NSEvent) {
            app::with(|a| a.scroll(e));
        }
        #[unsafe(method(magnifyWithEvent:))]
        fn magnify(&self, e: &NSEvent) {
            app::with(|a| a.magnify(e));
        }
        #[unsafe(method(smartMagnifyWithEvent:))]
        fn smart_magnify(&self, e: &NSEvent) {
            app::with(|a| a.smart_magnify(e));
        }

        #[unsafe(method(svifFrame:))]
        fn frame_due(&self, _l: &CADisplayLink) {
            app::with(|a| a.frame_due());
        }
    }

    unsafe impl NSDraggingDestination for Stage {
        #[unsafe(method(draggingEntered:))]
        fn drag_entered(&self, _i: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            NSDragOperation::Generic
        }
        #[unsafe(method(performDragOperation:))]
        fn drop(&self, i: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            let mut files = vec![];
            for item in i.draggingPasteboard().pasteboardItems().iter().flat_map(|a| a.to_vec()) {
                let u = item.stringForType(unsafe { NSPasteboardTypeFileURL }).and_then(|s| NSURL::URLWithString(&s));
                // Finder sends references by number, those have to be turned into paths.
                files.extend(u.and_then(|u| u.filePathURL()).and_then(|u| crate::files::path(&u)));
            }
            let any = !files.is_empty();
            if any {
                app::with(|a| a.open(files));
            }
            any
        }
    }
);

/// Lets input through to the stage.
pub fn metal_view(mtm: MainThreadMarker, layer: &objc2_quartz_core::CAMetalLayer) -> Retained<Plain> {
    let v = Plain::new(mtm, rect(0.0, 0.0, 10.0, 10.0));
    v.setLayer(Some(layer));
    v.setWantsLayer(true);
    // While a window is being resized, a frame may be a little older than its size.
    layer.setContentsGravity(unsafe { objc2_quartz_core::kCAGravityCenter });
    v.setLayerContentsRedrawPolicy(NSViewLayerContentsRedrawPolicy::Never);
    v
}

pub fn window(mtm: MainThreadMarker) -> (Retained<Window>, Retained<Stage>) {
    let frame = rect(0.0, 0.0, 100.0, 100.0);
    let w: Retained<Window> = unsafe {
        msg_send![
            Window::alloc(mtm),
            initWithContentRect: frame,
            styleMask: NSWindowStyleMask::Borderless,
            backing: NSBackingStoreType::Buffered,
            defer: false
        ]
    };
    unsafe { w.setReleasedWhenClosed(false) };
    w.setAnimationBehavior(NSWindowAnimationBehavior::None);
    w.setCollectionBehavior(
        NSWindowCollectionBehavior::Managed
            | NSWindowCollectionBehavior::MoveToActiveSpace
            | NSWindowCollectionBehavior::FullScreenNone,
    );
    w.setHasShadow(false);
    w.setOpaque(true);
    w.setMovable(false);
    w.setBackgroundColor(Some(&NSColor::blackColor()));
    w.setAppearance(NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }).as_deref());
    w.setTitle(ns_string!("Svif"));

    let v: Retained<Stage> = unsafe { msg_send![Stage::alloc(mtm), initWithFrame: frame] };
    v.setWantsLayer(true);
    v.setAccessibilityLabel(Some(&ns(tr().image)));
    unsafe {
        v.registerForDraggedTypes(&NSArray::from_slice(&[NSPasteboardTypeFileURL]));
    }
    watch_mouse(&v);
    w.setContentView(Some(&v));
    w.makeFirstResponder(Some(&v));
    (w, v)
}

/// Asks for movements of the mouse. Again after the window gets another frame, the system may
/// lose the request with the old one.
fn watch_mouse(v: &Stage) {
    for a in v.trackingAreas().iter() {
        v.removeTrackingArea(&a);
    }
    unsafe {
        let o = NSTrackingAreaOptions::MouseMoved
            | NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::ActiveInKeyWindow
            | NSTrackingAreaOptions::InVisibleRect;
        let owner: &AnyObject = v;
        let a = NSTrackingArea::initWithRect_options_owner_userInfo(
            NSTrackingArea::alloc(),
            NSRect::ZERO,
            o,
            Some(owner),
            None,
        );
        v.addTrackingArea(&a);
    }
}

/// Switches between a bare window over the whole display and an ordinary one.
pub fn set_framed(w: &Window, stage: &Stage, framed: bool) {
    w.setStyleMask(if framed {
        NSWindowStyleMask::Titled
            | NSWindowStyleMask::Closable
            | NSWindowStyleMask::Miniaturizable
            | NSWindowStyleMask::Resizable
    } else {
        NSWindowStyleMask::Borderless
    });
    w.setMovable(framed);
    w.setHasShadow(framed);
    w.setContentMinSize(if framed {
        NSSize::new(900.0, 560.0)
    } else {
        NSSize::ZERO
    });
    // The system forgets it with the change of the style.
    w.makeFirstResponder(Some(stage));
    watch_mouse(stage);
}

/// Small text about the photo in the upper left corner.
pub struct PhotoText {
    pub view: Retained<Holder>,
    label: Retained<NSTextField>,
    changes: Retained<NSTextField>,
}

impl PhotoText {
    pub fn new(mtm: MainThreadMarker) -> PhotoText {
        let view = Holder::new(mtm);
        view.pass_clicks();
        view.setHidden(true);
        let green = NSColor::colorWithSRGBRed_green_blue_alpha(0.36, 0.95, 0.42, 1.0);
        let changes = label(mtm, &digits(12.0, Weight::Semibold), &changed());
        let label = label(mtm, &digits(12.0, Weight::Medium), &green);
        label.setMaximumNumberOfLines(0);
        // Readable on a bright sky as well.
        let shadow = NSShadow::new();
        shadow.setShadowColor(Some(&NSColor::blackColor()));
        shadow.setShadowBlurRadius(2.0);
        shadow.setShadowOffset(NSSize::new(0.0, -1.0));
        for l in [&label, &changes] {
            l.setWantsLayer(true);
            l.setShadow(Some(&shadow));
            view.addSubview(l);
        }
        PhotoText { view, label, changes }
    }

    /// `changes` are the unsaved edits.
    pub fn set(&self, text: Option<&str>, changes: Option<&str>) {
        self.view.setHidden(text.is_none() && changes.is_none());
        let (mut y, mut w) = (0.0, 0.0f64);
        for (l, t) in [(&self.label, text), (&self.changes, changes)] {
            l.setHidden(t.is_none());
            let Some(t) = t else { continue };
            if l.stringValue().to_string() != t {
                set_text(l, t);
                l.sizeToFit();
            }
            let s = l.frame().size;
            l.setFrameOrigin(NSPoint::new(0.0, y));
            y += s.height + 3.0;
            w = w.max(s.width);
        }
        self.view.setFrameSize(NSSize::new(w, y));
    }

    /// `top` is where the free part of the image starts.
    pub fn place(&self, top: f64) {
        self.view.setFrameOrigin(NSPoint::new(14.0, top + 10.0));
    }
}

/// A short message at the bottom.
pub struct Hud {
    island: Island,
    label: Retained<NSTextField>,
    button: Retained<Button>,
    visible: Cell<bool>,
    screen: Cell<NSSize>,
    raised: Cell<bool>,
}

impl Hud {
    pub fn new(mtm: MainThreadMarker) -> Hud {
        let island = Island::new(mtm, 99.0);
        island.view.pass_clicks();
        island.view.setAlphaValue(0.0);
        let label = label(mtm, &digits(15.0, Weight::Medium), &ink());
        let button = Button::new(
            mtm,
            Look::Accent,
            "",
            Command::Allow,
            tr().allow_what,
            rect(0.0, 0.0, 84.0, 30.0),
        );
        island.content.addSubview(&label);
        island.content.addSubview(&button);
        Hud {
            island,
            label,
            button,
            visible: Cell::new(false),
            screen: Default::default(),
            raised: Cell::new(false),
        }
    }

    pub fn view(&self) -> &NSView {
        &self.island.view
    }
    pub fn set_blur(&self, on: bool) {
        self.island.set_blur(on);
    }

    /// `button` is what the user can do about it.
    pub fn show(&self, text: &str, button: Option<Command>) {
        set_text(&self.label, text);
        self.button.setHidden(button.is_none());
        if let Some(c) = button {
            let (name, what) = match c {
                Command::Update => (more(tr().update_show), tr().update),
                Command::UseEdits => (tr().edits_use.to_string(), tr().edits_use_what),
                _ => (tr().allow.to_string(), tr().allow_what),
            };
            self.button.setTag(c.tag());
            self.button.set_text(&name);
            self.button.set_help(what);
            self.button
                .setFrameSize(NSSize::new(text_width(&name, Look::Accent).max(84.0), 30.0));
        }
        let button = button.is_some();
        self.label.sizeToFit();
        let s = self.label.frame().size;
        let h = if button { 46.0 } else { 37.0 };
        let extra = if button {
            self.button.frame().size.width + 8.0
        } else {
            0.0
        };
        self.island.resize((s.width + 24.0 + extra).ceil(), h);
        self.label
            .setFrameOrigin(NSPoint::new(12.0, ((h - s.height) / 2.0).round()));
        self.button.setFrameOrigin(NSPoint::new(s.width + 24.0, 8.0));
        self.place(self.screen.get(), self.raised.get());
        self.visible.set(true);
        self.island.view.setAlphaValue(1.0);
        // Read out by VoiceOver.
        unsafe {
            let info = NSDictionary::<NSString, AnyObject>::from_slices::<NSString>(
                &[NSAccessibilityAnnouncementKey],
                &[&*NSString::from_str(text) as &AnyObject],
            );
            if let Some(w) = self.island.view.window() {
                NSAccessibilityPostNotificationWithUserInfo(
                    &w,
                    NSAccessibilityAnnouncementRequestedNotification,
                    Some(&info),
                );
            }
        }
    }

    /// Whether the message with the button for `c` can be seen.
    pub fn offers(&self, c: Command) -> bool {
        self.visible.get() && !self.button.isHidden() && self.button.tag() == c.tag()
    }

    pub fn hide(&self, animate: bool) {
        if !self.visible.replace(false) {
            return;
        }
        if animate {
            NSAnimationContext::beginGrouping();
            NSAnimationContext::currentContext().setDuration(0.18);
            let a: Retained<NSView> = unsafe { msg_send![&*self.island.view, animator] };
            a.setAlphaValue(0.0);
            NSAnimationContext::endGrouping();
        } else {
            self.island.view.setAlphaValue(0.0);
        }
    }

    /// The text and where the button is on the screen.
    #[cfg(feature = "selftest")]
    pub fn for_test(&self) -> Option<(String, NSRect)> {
        let b = &self.button;
        (self.visible.get() && !b.isHidden()).then(|| {
            let r = b.convertRect_toView(b.bounds(), None);
            (self.label.stringValue().to_string(), r)
        })
    }

    /// `raised`: the lower panel is visible, so the message goes above it.
    pub fn place(&self, screen: NSSize, raised: bool) {
        self.screen.set(screen);
        self.raised.set(raised);
        let s = self.island.view.frame().size;
        let y = screen.height - s.height - if raised { 142.0 } else { 28.0 };
        self.island
            .view
            .setFrameOrigin(NSPoint::new(((screen.width - s.width) / 2.0).round(), y));
    }
}

/// Shown when there is nothing to view.
pub struct Empty {
    pub view: Retained<Plain>,
    open: Retained<Button>,
}

impl Empty {
    pub fn new(mtm: MainThreadMarker) -> Empty {
        let view = Plain::new(mtm, rect(0.0, 0.0, 10.0, 10.0));
        view.paint(|b| {
            grey(22.0, 1.0).setFill();
            NSBezierPath::fillRect(b);
            let y = Self::top(b.size);
            if let Some(i) = icons::app_icon(132.0) {
                i.drawInRect(rect((b.size.width - 132.0) / 2.0, y, 132.0, 132.0));
            }
            let line = |s: &str, f: &NSFont, c: &NSColor, y: f64, h: f64| {
                NSGraphicsContext::saveGraphicsState_class();
                let t = NSAffineTransform::transform();
                t.translateXBy_yBy(0.0, y);
                t.concat();
                draw_centered(s, f, c, rect(0.0, 0.0, b.size.width, h));
                NSGraphicsContext::restoreGraphicsState_class();
            };
            line(
                tr().drop_here,
                &font(26.0, Weight::Semibold),
                &ink(),
                y + 154.0,
                36.0,
            );
            line(
                tr().drop_note,
                &font(15.0, Weight::Regular),
                &dim(),
                y + 194.0,
                21.0,
            );
        });
        let open = Button::new(
            mtm,
            Look::Accent,
            "",
            Command::Open,
            &tip(tr().open_what, "Cmd+O"),
            rect(
                0.0,
                0.0,
                text_width(&more(tr().open), Look::Accent).max(112.0),
                44.0,
            ),
        );
        open.set_text(&more(tr().open));
        view.addSubview(&open);
        view.setHidden(true);
        Empty { view, open }
    }

    fn top(s: NSSize) -> f64 {
        ((s.height - 279.0) / 2.0).round()
    }

    pub fn layout(&self, s: NSSize) {
        self.view.setFrame(rect(0.0, 0.0, s.width, s.height));
        self.open.setFrameOrigin(NSPoint::new(
            ((s.width - self.open.frame().size.width) / 2.0).round(),
            Self::top(s) + 235.0,
        ));
        self.view.setNeedsDisplay(true);
    }
}

fn help() -> [(&'static str, &'static str); 38] {
    [
        (tr().help_edge, tr().help_edge_what),
        ("1 2 3 4", tr().help_pin),
        ("0", tr().help_all),
        ("← →", tr().help_arrows),
        (tr().help_space, tr().help_space_what),
        ("Home, End", tr().help_ends),
        (tr().help_wheel, tr().help_wheel_what),
        (tr().help_wheel_zoom, tr().help_zoom),
        (tr().help_click, tr().help_click_what),
        (tr().help_hold, tr().help_hold_what),
        (tr().help_drag, tr().help_drag_what),
        ("+ −", tr().help_steps),
        ("A, B, V, X, Y", tr().help_sizes),
        ("K", tr().help_lock),
        ("L, Shift+L", tr().help_rotate),
        ("M, Shift+M", tr().help_flip),
        ("C", tr().help_crop),
        ("R", tr().help_resize),
        ("Shift+R", tr().help_canvas),
        ("E, Shift+E", tr().help_adjust),
        ("J, N", tr().help_retouch),
        ("Cmd+Z, Shift+Cmd+Z, U", tr().help_undo),
        ("S, Shift+S", tr().help_save),
        ("Z", tr().help_revert),
        ("T", tr().help_slideshow),
        ("P", tr().help_play),
        ("I", tr().help_info),
        ("Delete", tr().help_trash),
        ("Cmd+C, Shift+Cmd+R", tr().help_copy),
        ("Shift+Cmd+C, Cmd+P", tr().help_copy_image),
        ("W", tr().help_open_with),
        ("D", tr().help_details),
        ("Enter", tr().help_window),
        ("G", tr().help_browser),
        ("Cmd+F", tr().help_find),
        ("Cmd+↑", tr().help_parent),
        ("F, Cmd+W", tr().help_hide),
        ("Esc", tr().help_quit),
    ]
}

pub struct Help {
    pub view: Retained<Holder>,
}

impl Help {
    pub fn new(mtm: MainThreadMarker) -> Help {
        let island = Island::new(mtm, RADIUS);
        const W: f64 = 760.0;
        // All of it has to fit into the smallest window.
        const ROW: f64 = 25.0;
        let help = help();
        let half = help.len().div_ceil(2);
        let col = (W - 52.0 - 32.0) / 2.0;
        let title = label(mtm, &font(20.0, Weight::Semibold), &ink());
        set_text(&title, tr().controls);
        title.setFrame(rect(24.0, 18.0, 300.0, 28.0));
        island.content.addSubview(&title);
        for (i, (k, v)) in help.iter().enumerate() {
            let x = 24.0 + (i / half) as f64 * (col + 32.0);
            let y = 58.0 + (i % half) as f64 * ROW;
            let (a, b) = (
                label(mtm, &font(13.0, Weight::Regular), &ink()),
                label(mtm, &font(13.0, Weight::Regular), &dim()),
            );
            set_text(&a, k);
            set_text(&b, v);
            a.sizeToFit();
            a.setFrameOrigin(NSPoint::new(x, y + 4.0));
            let used = a.frame().size.width + 8.0;
            b.setAlignment(NSTextAlignment::Right);
            b.setFrame(rect(x + used, y + 4.0, col - used, a.frame().size.height));
            island.content.addSubview(&a);
            island.content.addSubview(&b);
            island
                .content
                .addSubview(&separator(mtm, rect(x + 2.0, y + ROW - 1.0, col - 4.0, 1.0)));
        }
        island.resize(W, 58.0 + half as f64 * ROW + 16.0);
        island.set_blur(false);
        island.view.setHidden(true);
        Help {
            view: island.view.clone(),
        }
    }

    pub fn layout(&self, s: NSSize) {
        let f = self.view.frame().size;
        self.view.setFrameOrigin(NSPoint::new(
            ((s.width - f.width) / 2.0).round(),
            ((s.height - f.height) / 2.0).round(),
        ));
    }
}
