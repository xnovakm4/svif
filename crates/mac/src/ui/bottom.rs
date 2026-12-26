//! Lower panel: browsing, zoom, and the navigator while the image is enlarged.

use super::panel::*;
use super::widgets::*;
use super::*;
use crate::app;
use crate::command::Command;
use crate::thumbs::Thumb;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_quartz_core::*;
use std::cell::Cell;
use svif_core::lang::tr;
use svif_core::orientation::Orientation;

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "SvifNavigator"]
    #[ivars = ()]
    pub struct Map;

    impl Map {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool {
            true
        }
        #[unsafe(method(mouseDown:))]
        fn down(&self, e: &NSEvent) {
            self.go(e);
        }
        #[unsafe(method(mouseDragged:))]
        fn dragged(&self, e: &NSEvent) {
            self.go(e);
        }
    }
);

impl Map {
    fn go(&self, e: &NSEvent) {
        let p = self.convertPoint_fromView(e.locationInWindow(), None);
        let s = self.bounds().size;
        app::with(|a| a.look_at(p.x / s.width, p.y / s.height));
    }
}

pub struct State<'a> {
    pub zoom: f64,
    pub slider: f64,
    pub fit: bool,
    pub fill: bool,
    pub locked: bool,
    /// Visible part when there is something to navigate.
    pub visible: Option<Rect>,
    pub thumb: Option<&'a Thumb>,
    pub turn: Orientation,
}

const BAR: f64 = 50.0;
const MAP: f64 = 84.0;

pub struct Bottom {
    pub slide: Slide,
    pub bar: Island,
    pub nav: Island,
    pub pin: Retained<Button>,
    slider: Retained<NSSlider>,
    percent: Retained<Button>,
    fit: Retained<Button>,
    fill: Retained<Button>,
    lock: Retained<Button>,
    map: Retained<Map>,
    picture: Retained<CALayer>,
    frame: Retained<CALayer>,
    screen: Cell<NSSize>,
    width: f64,
}

impl Bottom {
    pub fn new(mtm: MainThreadMarker) -> Bottom {
        let (bar, nav) = (Island::new(mtm, RADIUS), Island::new(mtm, RADIUS));
        let mut x = 7.0;
        let mut add = |look, icon, cmd, tip: &str, w: f64, h: f64| {
            let b = Button::new(mtm, look, icon, cmd, tip, rect(x, (BAR - h) / 2.0, w, h));
            bar.content.addSubview(&b);
            x += w + 3.0;
            b
        };
        let rule = |x: f64| bar.content.addSubview(&separator(mtm, rect(x, 14.0, 1.0, 22.0)));
        add(
            Look::Icon,
            icons::PREV,
            Command::Prev,
            &tip(tr().previous, "←"),
            36.0,
            36.0,
        );
        add(
            Look::Icon,
            icons::NEXT,
            Command::Next,
            &tip(tr().next, "→"),
            36.0,
            36.0,
        );
        rule(91.0);
        x = 101.0;
        let mut add = |look, icon, cmd, tip: &str, w: f64, h: f64| {
            let b = Button::new(mtm, look, icon, cmd, tip, rect(x, (BAR - h) / 2.0, w, h));
            bar.content.addSubview(&b);
            x += w + 3.0;
            b
        };
        add(
            Look::Icon,
            icons::MINUS,
            Command::ZoomOut,
            &tip(tr().zoom_out, "−"),
            36.0,
            36.0,
        );
        let slider = unsafe {
            NSSlider::sliderWithValue_minValue_maxValue_target_action(
                0.0,
                0.0,
                1.0,
                Some(app::target(mtm)),
                Some(sel!(svifZoom:)),
                mtm,
            )
        };
        slider.setFrame(rect(144.0, 13.0, 132.0, 24.0));
        slider.setContinuous(true);
        slider.setTrackFillColor(Some(&accent()));
        slider.setAccessibilityLabel(Some(&ns(tr().zoom)));
        super::tip::set_tip(&slider, tr().zoom);
        bar.content.addSubview(&slider);
        x = 283.0;
        let mut add = |look, icon, cmd, tip: &str, w: f64, h: f64| {
            let b = Button::new(mtm, look, icon, cmd, tip, rect(x, (BAR - h) / 2.0, w, h));
            bar.content.addSubview(&b);
            x += w + 3.0;
            b
        };
        add(
            Look::Icon,
            icons::PLUS,
            Command::ZoomIn,
            &tip(tr().zoom_in, "+"),
            36.0,
            36.0,
        );
        let percent = add(
            Look::Text,
            "",
            Command::Full,
            &tip(tr().actual_size, "A"),
            62.0,
            36.0,
        );
        rule(393.0);
        x = 403.0;
        let mut add = |look, icon, cmd, tip: &str, w: f64, h: f64| {
            let b = Button::new(mtm, look, icon, cmd, tip, rect(x, (BAR - h) / 2.0, w, h));
            bar.content.addSubview(&b);
            x += w + 3.0;
            b
        };
        let fit = add(
            Look::Icon,
            icons::FIT,
            Command::Fit,
            &tip(tr().whole_image, "B"),
            36.0,
            36.0,
        );
        let fill = add(
            Look::Icon,
            icons::FILL,
            Command::Fill,
            &tip(tr().fill, "V"),
            36.0,
            36.0,
        );
        let lock = add(
            Look::Icon,
            icons::LOCK,
            Command::Lock,
            &tip(tr().lock_zoom, "K"),
            36.0,
            36.0,
        );
        rule(526.0);
        x = 536.0;
        let help = Button::new(
            mtm,
            Look::Icon,
            icons::HELP,
            Command::Help,
            &tip(tr().controls, "?"),
            rect(x, 7.0, 36.0, 36.0),
        );
        let pin = Button::new(
            mtm,
            Look::Pin,
            icons::PIN,
            Command::PinBottom,
            &tip(tr().pin, "4"),
            rect(x + 39.0, 11.0, 28.0, 28.0),
        );
        bar.content.addSubview(&help);
        bar.content.addSubview(&pin);
        let width = x + 74.0;
        bar.resize(width, BAR);

        let map: Retained<Map> = unsafe {
            msg_send![super(Map::alloc(mtm).set_ivars(())), initWithFrame: rect(6.0, 6.0, 126.0, MAP)]
        };
        map.setWantsLayer(true);
        let (picture, frame) = (CALayer::new(), CALayer::new());
        let l = map.layer().expect("layer backed");
        l.setCornerRadius(12.0);
        l.setMasksToBounds(true);
        picture.setContentsGravity(unsafe { kCAGravityResizeAspectFill });
        picture.setMasksToBounds(true);
        frame.setBorderColor(Some(&accent().CGColor()));
        frame.setBorderWidth(1.5);
        frame.setCornerRadius(3.0);
        l.addSublayer(&picture);
        l.addSublayer(&frame);
        map.setAccessibilityLabel(Some(&ns(tr().navigator)));
        nav.content.addSubview(&map);
        nav.view.setHidden(true);

        let holder = Holder::new(mtm);
        holder.addSubview(&nav.view);
        holder.addSubview(&bar.view);
        holder.setAccessibilityLabel(Some(&ns(tr().controls)));
        let screen = Default::default();
        Bottom {
            slide: Slide::new(holder),
            bar,
            nav,
            pin,
            slider,
            percent,
            fit,
            fill,
            lock,
            map,
            picture,
            frame,
            screen,
            width,
        }
    }

    /// The bar stays in the middle; the navigator comes and goes next to it.
    pub fn layout(&self, screen: NSSize) {
        self.screen.set(screen);
        let side = 10.0 + 12.0 + MAP * 3.0;
        let (w, h) = (self.width + 2.0 * side, MAP + 12.0);
        self.slide.view.setFrameSize(NSSize::new(w, h));
        self.bar.view.setFrameOrigin(NSPoint::new(side, h - BAR));
        let x = ((screen.width - w) / 2.0).round();
        self.slide.place(
            NSPoint::new(x, screen.height - GAP - h),
            NSPoint::new(x, screen.height + 60.0),
        );
    }

    /// The part that reacts to the mouse.
    pub fn frame(&self) -> Rect {
        let f = self.slide.frame();
        let b = from_ns(self.bar.view.frame());
        if self.nav.view.isHidden() {
            return Rect::new(f.x + b.x, f.y + b.y, b.w, b.h);
        }
        let n = from_ns(self.nav.view.frame());
        Rect::new(f.x + n.x, f.y + n.y, b.right() - n.x, b.bottom() - n.y)
    }

    pub fn set(&self, s: &State) {
        self.percent.set_text(&crate::app::percent(s.zoom));
        if (self.slider.doubleValue() - s.slider).abs() > 1e-6 {
            self.slider.setDoubleValue(s.slider);
        }
        self.slider
            .setAccessibilityValueDescription(Some(&NSString::from_str(&crate::app::percent(s.zoom))));
        self.fit.set_on(s.fit);
        self.fill.set_on(s.fill);
        self.lock.set_on(s.locked);
        let Some(vis) = s.visible else {
            self.nav.view.setHidden(true);
            return;
        };
        let ratio = s.thumb.map_or(1.5, |t| t.ratio);
        let ratio = if s.turn.swaps_axes() { 1.0 / ratio } else { ratio };
        let w = (MAP * ratio.clamp(0.4, 3.0)).round();
        self.nav.resize(w + 12.0, MAP + 12.0);
        self.nav.view.setFrameOrigin(NSPoint::new(
            self.bar.view.frame().origin.x - 10.0 - w - 12.0,
            0.0,
        ));
        self.map.setFrame(rect(6.0, 6.0, w, MAP));
        still(|| {
            place_turned(&self.picture, rect(0.0, 0.0, w, MAP), s.turn);
            unsafe { self.picture.setContents(s.thumb.map(|t| t.image.as_ref())) };
            self.frame
                .setFrame(rect(vis.x * w, vis.y * MAP, vis.w * w, vis.h * MAP));
        });
        self.nav.view.setHidden(false);
    }
}
