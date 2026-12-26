//! Panel with sliders for light and colours, the curve, and lines that help with straightening.

use super::panel::*;
use super::widgets::*;
use super::*;
use crate::app;
use crate::command::Command;
use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::*;
use objc2_core_graphics::{CGMutablePath, CGPath};
use objc2_foundation::*;
use objc2_quartz_core::*;
use std::cell::Cell;
use svif_core::edit::{Edit, MAX_ANGLE};
use svif_core::lang::tr;
use svif_core::look::{Control, Curve, Tone};

/// Tag of the slider that straightens, the others are positions in `Control::ALL`.
pub const ANGLE: isize = Control::ALL.len() as isize;

const WIDTH: f64 = 300.0;
/// What the panel takes of the width.
pub const ADJUST_PLACE: f64 = WIDTH + 2.0 * GAP;
const ROW: f64 = 26.0;
const VALUE: f64 = 52.0;
const CURVE: f64 = 150.0;
const FOOT: f64 = 52.0;

pub struct CurveState {
    curve: Cell<Curve>,
    channel: Cell<usize>,
    held: Cell<Option<usize>>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "SvifCurve"]
    #[ivars = CurveState]
    pub struct CurveView;

    impl CurveView {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn first_mouse(&self, _e: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _r: NSRect) {
            self.paint();
        }

        #[unsafe(method(mouseDown:))]
        fn down(&self, e: &NSEvent) {
            let (x, y) = self.place(e);
            let s = self.ivars();
            let mut c = s.curve.get();
            let near = c
                .points()
                .iter()
                .position(|p| (p.0 - x).abs() < 0.05 && (p.1 - y).abs() < 0.08);
            if let Some(i) = near.filter(|_| e.clickCount() == 2) {
                s.held.set(None);
                if c.remove(i) {
                    self.report(c, true);
                }
                return;
            }
            s.held.set(near.or_else(|| c.add(x, y)));
            self.report(c, false);
        }

        #[unsafe(method(mouseDragged:))]
        fn dragged(&self, e: &NSEvent) {
            let (x, y) = self.place(e);
            if let Some(i) = self.ivars().held.get() {
                let mut c = self.ivars().curve.get();
                c.move_to(i, x, y);
                self.report(c, false);
            }
        }

        #[unsafe(method(mouseUp:))]
        fn up(&self, _e: &NSEvent) {
            if self.ivars().held.take().is_some() {
                self.report(self.ivars().curve.get(), true);
            }
        }
    }
);

impl CurveView {
    fn place(&self, e: &NSEvent) -> (f32, f32) {
        let p = self.convertPoint_fromView(e.locationInWindow(), None);
        let s = self.bounds().size;
        let part = |v: f64, n: f64| (v / n).clamp(0.0, 1.0) as f32;
        (part(p.x, s.width), 1.0 - part(p.y, s.height))
    }

    fn report(&self, c: Curve, done: bool) {
        self.ivars().curve.set(c);
        self.setNeedsDisplay(true);
        let channel = self.ivars().channel.get();
        app::with(|a| a.curve_changed(channel, c, done));
    }

    fn set(&self, channel: usize, c: Curve) {
        let s = self.ivars();
        let other = s.channel.replace(channel) != channel;
        if other {
            s.held.set(None);
        }
        if (s.curve.replace(c) != c) | other {
            self.setNeedsDisplay(true);
        }
    }

    fn paint(&self) {
        let (b, s) = (self.bounds(), self.ivars());
        let (w, h) = (b.size.width, b.size.height);
        grey(0.0, 0.35).setFill();
        NSBezierPath::fillRect(b);
        line().setFill();
        for i in 1..4 {
            let k = i as f64 / 4.0;
            NSBezierPath::fillRect(rect((w * k).round(), 0.0, 1.0, h));
            NSBezierPath::fillRect(rect(0.0, (h * k).round(), w, 1.0));
        }
        let color = match s.channel.get() {
            1 => NSColor::systemRedColor(),
            2 => NSColor::systemGreenColor(),
            3 => NSColor::systemBlueColor(),
            _ => ink(),
        };
        let c = s.curve.get();
        let at = |x: f32, y: f32| NSPoint::new(x as f64 * w, (1.0 - y as f64) * h);
        let p = NSBezierPath::bezierPath();
        p.setLineWidth(1.5);
        for i in 0..=100 {
            let x = i as f32 / 100.0;
            if i == 0 {
                p.moveToPoint(at(x, c.at(x)));
            } else {
                p.lineToPoint(at(x, c.at(x)));
            }
        }
        color.setStroke();
        p.stroke();
        color.setFill();
        for (x, y) in c.points() {
            let q = at(*x, *y);
            NSBezierPath::bezierPathWithOvalInRect(rect(q.x - 4.0, q.y - 4.0, 8.0, 8.0)).fill();
        }
    }
}

struct Row {
    slider: Retained<NSSlider>,
    value: Retained<Button>,
}

/// The middle of the slider is finer, small angles are the usual ones.
pub fn angle_of(slider: f64) -> f32 {
    (slider * slider.abs() * MAX_ANGLE as f64) as f32
}
fn slider_of(angle: f32) -> f64 {
    let v = (angle / MAX_ANGLE) as f64;
    v.abs().sqrt().copysign(v)
}

/// Names of the sliders in the order of `Control::ALL`.
fn names() -> [&'static str; Control::ALL.len()] {
    let t = tr();
    [
        t.exposure_light,
        t.contrast,
        t.highlights,
        t.shadows,
        t.temperature,
        t.tint,
        t.saturation,
        t.vibrance,
        t.level_black,
        t.level_middle,
        t.level_white,
        t.sharpness,
        t.noise,
    ]
}

pub struct Adjust {
    pub slide: Slide,
    pub island: Island,
    /// Lines over the photo.
    pub lines: Retained<Holder>,
    shape: Retained<CAShapeLayer>,
    scroll: Retained<NSScrollView>,
    foot: Retained<Plain>,
    rows: Vec<Row>,
    curve: Retained<CurveView>,
    channels: [Retained<Button>; 4],
    tones: [Retained<Button>; 3],
    negative: Retained<Button>,
    height: f64,
}

impl Adjust {
    pub fn new(mtm: MainThreadMarker) -> Adjust {
        let island = Island::new(mtm, RADIUS);
        let body = Plain::new(mtm, rect(0.0, 0.0, WIDTH, 10.0));
        let names = names();
        let column = names
            .iter()
            .chain(&[tr().straighten])
            .map(|n| text_width(n, Look::Text) - 14.0)
            .fold(70.0, f64::max)
            .min(120.0);
        let mut y = 12.0;
        let title = |text: &str, y: &mut f64| {
            let l = label(mtm, &font(12.0, Weight::Semibold), &dim());
            set_text(&l, text);
            l.setFrame(rect(14.0, *y, WIDTH - 28.0, 17.0));
            body.addSubview(&l);
            *y += 21.0;
        };
        let row = |tag: isize, name: &str, y: &mut f64| {
            let l = label(mtm, &font(13.0, Weight::Regular), &ink());
            set_text(&l, name);
            l.setFrame(rect(14.0, *y + 4.0, column, 18.0));
            body.addSubview(&l);
            let (low, high) = Control::ALL.get(tag as usize).map_or((-1.0, 1.0), |c| {
                let r = c.range();
                (r.0 as f64, r.1 as f64)
            });
            let slider = unsafe {
                NSSlider::sliderWithValue_minValue_maxValue_target_action(
                    0.0,
                    low,
                    high,
                    Some(app::target(mtm)),
                    Some(sel!(svifAdjust:)),
                    mtm,
                )
            };
            let x = 14.0 + column + 6.0;
            slider.setFrame(rect(x, *y + 1.0, WIDTH - x - VALUE - 12.0, 24.0));
            slider.setContinuous(true);
            slider.setControlSize(NSControlSize::Small);
            slider.setTag(tag);
            slider.setAccessibilityLabel(Some(&ns(name)));
            super::tip::set_tip(&slider, name);
            body.addSubview(&slider);
            // A click on the number puts the slider back.
            let value = Button::new(
                mtm,
                Look::Text,
                "",
                Command::Adjust,
                tr().reset_tip,
                rect(WIDTH - VALUE - 8.0, *y + 1.0, VALUE, 24.0),
            );
            value.setTag(tag);
            unsafe { value.setAction(Some(sel!(svifAdjustReset:))) };
            body.addSubview(&value);
            *y += ROW;
            Row { slider, value }
        };
        // Buttons next to each other over the whole width.
        let choice = |items: &[(Command, &str, &str)], y: &mut f64| -> Vec<Retained<Button>> {
            let texts: f64 = items.iter().map(|i| text_width(i.1, Look::Text)).sum();
            let spare = ((WIDTH - 20.0 - texts) / items.len() as f64).max(0.0);
            let mut x = 10.0;
            let all = items
                .iter()
                .map(|(c, text, tip)| {
                    let w = text_width(text, Look::Text) + spare;
                    let b = Button::new(mtm, Look::Text, "", *c, tip, rect(x, *y, w, 28.0));
                    b.set_text(text);
                    body.addSubview(&b);
                    x += w;
                    b
                })
                .collect();
            *y += 32.0;
            all
        };
        let t = tr();
        let mut rows = vec![];
        for (name, part) in [(t.light, 0..4), (t.colors, 4..8)] {
            title(name, &mut y);
            for i in part {
                rows.push(row(i as isize, names[i], &mut y));
            }
            y += 6.0;
        }
        let tones = choice(
            &[
                (Command::ToneColor, t.tone_color, t.tone_color),
                (Command::ToneMono, t.tone_mono, t.tone_mono),
                (Command::ToneSepia, t.tone_sepia, t.tone_sepia),
            ],
            &mut y,
        );
        let negative = choice(&[(Command::Negative, t.negative, t.negative)], &mut y)
            .pop()
            .expect("one button");
        y += 6.0;
        title(t.levels, &mut y);
        for (i, name) in names.iter().enumerate().take(11).skip(8) {
            rows.push(row(i as isize, name, &mut y));
        }
        y += 6.0;
        title(t.curve, &mut y);
        let curve = CurveView::alloc(mtm).set_ivars(CurveState {
            curve: Default::default(),
            channel: Cell::new(0),
            held: Cell::new(None),
        });
        let curve: Retained<CurveView> =
            unsafe { msg_send![super(curve), initWithFrame: rect(14.0, y, WIDTH - 28.0, CURVE)] };
        super::tip::set_tip(&curve, t.curve_tip);
        curve.setAccessibilityElement(true);
        curve.setAccessibilityLabel(Some(&ns(t.curve)));
        body.addSubview(&curve);
        y += CURVE + 4.0;
        let channels = choice(
            &[
                (Command::CurveAll, t.curve_all, t.curve_all),
                (Command::CurveRed, t.curve_red, t.curve_red),
                (Command::CurveGreen, t.curve_green, t.curve_green),
                (Command::CurveBlue, t.curve_blue, t.curve_blue),
            ],
            &mut y,
        );
        y += 6.0;
        title(t.detail, &mut y);
        for (i, name) in names.iter().enumerate().skip(11) {
            rows.push(row(i as isize, name, &mut y));
        }
        rows.push(row(ANGLE, t.straighten, &mut y));
        y += 10.0;
        body.setFrameSize(NSSize::new(WIDTH, y));

        let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), rect(0.0, 0.0, WIDTH, y));
        scroll.setDrawsBackground(false);
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setScrollerStyle(NSScrollerStyle::Overlay);
        scroll.setBorderType(NSBorderType::NoBorder);
        scroll.setDocumentView(Some(&body));
        let foot = Plain::new(mtm, rect(0.0, y, WIDTH, FOOT));
        foot.addSubview(&separator(mtm, rect(14.0, 0.0, WIDTH - 28.0, 1.0)));
        let w = (WIDTH - 20.0) / 3.0;
        for (i, (look, c, text, tip)) in [
            (Look::Text, Command::Auto, t.auto_short, tip(t.auto, "Shift+E")),
            (Look::Text, Command::AdjustReset, t.reset, t.reset.to_string()),
            (Look::Accent, Command::Adjust, t.done, tip(t.done, "E")),
        ]
        .into_iter()
        .enumerate()
        {
            let b = Button::new(
                mtm,
                look,
                "",
                c,
                &tip,
                rect(10.0 + i as f64 * w + 2.0, 9.0, w - 4.0, 34.0),
            );
            b.set_text(text);
            foot.addSubview(&b);
        }
        island.content.addSubview(&scroll);
        island.content.addSubview(&foot);

        let lines = Holder::new(mtm);
        lines.pass_clicks();
        lines.setHidden(true);
        let shape = CAShapeLayer::new();
        shape.setFillColor(None);
        shape.setStrokeColor(Some(&grey(255.0, 0.45).CGColor()));
        shape.setLineWidth(1.0);
        lines.layer().expect("layer backed").addSublayer(&shape);
        Adjust {
            slide: Slide::new(island.view.clone()),
            island,
            lines,
            shape,
            scroll,
            foot,
            rows,
            curve,
            channels: channels
                .try_into()
                .unwrap_or_else(|_| unreachable!("four buttons")),
            tones: tones.try_into().unwrap_or_else(|_| unreachable!("three buttons")),
            negative,
            height: y,
        }
    }

    /// `top` is taken by something else.
    pub fn layout(&self, s: NSSize, top: f64) {
        // The rest is reached by scrolling.
        let h = (self.height + 6.0 + FOOT)
            .min(s.height - top - 2.0 * GAP)
            .max(FOOT + 60.0);
        self.island.resize(WIDTH, h);
        self.scroll.setFrame(rect(0.0, 6.0, WIDTH, h - FOOT - 6.0));
        self.foot.setFrameOrigin(NSPoint::new(0.0, h - FOOT));
        let y = ((s.height - h) / 2.0).max(top + GAP).round();
        self.slide.place(
            NSPoint::new(s.width - GAP - WIDTH, y),
            NSPoint::new(s.width + 60.0, y),
        );
        self.lines.setFrame(rect(0.0, 0.0, s.width, s.height));
    }

    /// Shows the changes of the current photo.
    pub fn set(&self, e: &Edit, channel: usize) {
        for (i, r) in self.rows.iter().enumerate() {
            let (v, text) = match Control::ALL.get(i) {
                Some(c) => {
                    let v = e.look.get(*c);
                    let text = if *c == Control::Exposure {
                        format!("{:.2}", v / 100.0).replace('.', tr().decimal_separator)
                    } else {
                        format!("{v:.0}")
                    };
                    (v as f64, text)
                }
                None => (
                    slider_of(e.angle),
                    format!("{:.1}°", e.angle).replace('.', tr().decimal_separator),
                ),
            };
            // While it is dragged, the slider stays under the cursor.
            let step = if i == ANGLE as usize { 0.002 } else { 0.51 };
            if (r.slider.doubleValue() - v).abs() > step {
                r.slider.setDoubleValue(v);
            }
            r.value.set_text(&text.replace('-', "−"));
        }
        for (b, t) in self.tones.iter().zip([Tone::Color, Tone::Mono, Tone::Sepia]) {
            b.set_on(e.look.tone == t);
        }
        self.negative.set_on(e.look.negative);
        for (i, b) in self.channels.iter().enumerate() {
            b.set_on(i == channel);
        }
        self.curve.set(channel, e.look.curves[channel]);
    }

    /// Lines over the photo, `image` is its place in the stage. None hides them.
    pub fn show_lines(&self, image: Option<Rect>) {
        self.lines.setHidden(image.is_none());
        let Some(r) = image else { return };
        still(|| unsafe {
            let p = CGMutablePath::new();
            let null = std::ptr::null();
            for i in 1..12 {
                let k = i as f64 / 12.0;
                let (x, y) = (r.x + r.w * k, r.y + r.h * k);
                CGMutablePath::move_to_point(Some(&p), null, x, r.y);
                CGMutablePath::add_line_to_point(Some(&p), null, x, r.bottom());
                CGMutablePath::move_to_point(Some(&p), null, r.x, y);
                CGMutablePath::add_line_to_point(Some(&p), null, r.right(), y);
            }
            let p: &CGPath = &p;
            self.shape.setPath(Some(p));
        });
    }

    /// Middle of a slider or of the curve in the window, for clicks of the self test.
    #[cfg(feature = "selftest")]
    pub fn curve_for_test(&self) -> NSRect {
        self.curve.scrollRectToVisible(self.curve.bounds());
        self.curve.convertRect_toView(self.curve.bounds(), None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_angle_slider_goes_there_and_back() {
        for a in [-45.0f32, -3.2, 0.0, 0.1, 20.0] {
            assert!((angle_of(slider_of(a)) - a).abs() < 1e-4, "{a}");
        }
    }
}
