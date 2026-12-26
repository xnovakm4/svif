//! Tools for retouching and drawing: the bar, and what shows over the photo while they are used.
//! The mouse goes through to the stage, `app` decides.

use super::panel::*;
use super::widgets::*;
use super::*;
use crate::app;
use crate::command::Command::{self, *};
use objc2::rc::Retained;
use objc2::{MainThreadMarker, msg_send, sel};
use objc2_app_kit::*;
use objc2_core_graphics::{CGMutablePath, CGPath};
use objc2_foundation::*;
use objc2_quartz_core::*;
use svif_core::lang::tr;
use svif_core::mark::COLORS;

const BAR: f64 = 50.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    Select,
    #[default]
    Heal,
    Clone,
    RedEye,
    Pen,
    Line,
    Arrow,
    Box,
    Oval,
    Text,
}

impl Tool {
    pub fn is_brush(self) -> bool {
        matches!(self, Tool::Heal | Tool::Clone | Tool::RedEye)
    }
}

/// In the order of the keys 1 to 9 and 0.
pub const TOOLS: [(Command, Tool, &str); 10] = [
    (ToolSelect, Tool::Select, icons::SELECT),
    (ToolHeal, Tool::Heal, icons::HEAL),
    (ToolClone, Tool::Clone, icons::CLONE),
    (ToolRedEye, Tool::RedEye, icons::RED_EYE),
    (ToolPen, Tool::Pen, icons::PEN),
    (ToolLine, Tool::Line, icons::LINE),
    (ToolArrow, Tool::Arrow, icons::ARROW),
    (ToolBox, Tool::Box, icons::BOX),
    (ToolOval, Tool::Oval, icons::OVAL),
    (ToolText, Tool::Text, icons::TEXT),
];

/// In the order of `COLORS`.
pub const INKS: [Command; 8] = [Ink0, Ink1, Ink2, Ink3, Ink4, Ink5, Ink6, Ink7];

pub fn color_names() -> [&'static str; 8] {
    let t = tr();
    [
        t.color_red,
        t.color_orange,
        t.color_yellow,
        t.color_green,
        t.color_blue,
        t.color_purple,
        t.color_white,
        t.color_black,
    ]
}

/// Everything in points of the stage.
#[derive(Default)]
pub struct Over {
    /// The brush under the cursor.
    pub ring: Option<(Point, f64)>,
    /// Where healing will take place, with the width of the brush.
    pub path: Option<(Vec<Point>, f64)>,
    /// Where cloning takes from.
    pub source: Option<Point>,
    /// Corners and grips of the chosen mark.
    pub frame: Option<([Point; 4], Vec<Point>)>,
}

pub struct Studio {
    pub view: Retained<Holder>,
    pub bar: Island,
    pub field: Retained<NSTextField>,
    path: Retained<CAShapeLayer>,
    dark: Retained<CAShapeLayer>,
    lines: Retained<CAShapeLayer>,
    grips: Retained<CAShapeLayer>,
    tools: Vec<Retained<Button>>,
    inks: Vec<Retained<Button>>,
    filled: Retained<Button>,
    slider: Retained<NSSlider>,
    width: f64,
}

impl Studio {
    pub fn new(mtm: MainThreadMarker) -> Studio {
        let view = Holder::new(mtm);
        view.pass_clicks();
        view.setHidden(true);
        let root = view.layer().expect("layer backed");
        let shape = |color: Option<Retained<NSColor>>, width: f64| {
            let l = CAShapeLayer::new();
            l.setFillColor(None);
            l.setStrokeColor(color.map(|c| c.CGColor()).as_deref());
            l.setLineWidth(width);
            root.addSublayer(&l);
            l
        };
        let path = shape(Some(grey(255.0, 0.45)), 1.0);
        path.setLineCap(unsafe { kCALineCapRound });
        path.setLineJoin(unsafe { kCALineJoinRound });
        // Dark under light, so that it can be seen on everything.
        let dark = shape(Some(grey(0.0, 0.55)), 3.0);
        let lines = shape(Some(grey(255.0, 0.95)), 1.2);
        let grips = shape(Some(grey(0.0, 0.6)), 1.0);
        grips.setFillColor(Some(&accent().CGColor()));

        let field = NSTextField::textFieldWithString(ns_string!(""), mtm);
        field.setBordered(false);
        field.setBezeled(false);
        field.setDrawsBackground(false);
        field.setFocusRingType(NSFocusRingType::None);
        field.setAccessibilityLabel(Some(&ns(tr().tool_text)));
        field.setHidden(true);
        unsafe {
            let _: () = msg_send![&field, setDelegate: app::target(mtm)];
        }
        if let Some(c) = field.cell() {
            c.setWraps(false);
            c.setScrollable(true);
        }

        let bar = Island::new(mtm, RADIUS);
        bar.view.setHidden(true);
        let mut x = 8.0;
        let mut place = |b: &NSView, w: f64, h: f64| {
            b.setFrame(rect(x, ((BAR - h) / 2.0).round(), w, h));
            bar.content.addSubview(b);
            x += w + 2.0;
        };
        let zero = rect(0.0, 0.0, 10.0, 10.0);
        let t = tr();
        let names = [
            t.tool_select,
            t.tool_heal,
            t.tool_clone,
            t.tool_red_eye,
            t.tool_pen,
            t.tool_line,
            t.tool_arrow,
            t.tool_box,
            t.tool_oval,
            t.tool_text,
        ];
        let tools = TOOLS
            .iter()
            .zip(names)
            .enumerate()
            .map(|(i, ((c, _, icon), name))| {
                let key = ((i + 1) % 10).to_string();
                let b = Button::new(mtm, Look::Icon, icon, *c, &tip(name, &key), zero);
                place(&b, 34.0, 34.0);
                b
            })
            .collect();
        let slider = unsafe {
            NSSlider::sliderWithValue_minValue_maxValue_target_action(
                0.5,
                0.0,
                1.0,
                Some(app::target(mtm)),
                Some(sel!(svifToolSize:)),
                mtm,
            )
        };
        slider.setContinuous(true);
        slider.setTrackFillColor(Some(&accent()));
        slider.setAccessibilityLabel(Some(&ns(t.tool_size)));
        super::tip::set_tip(&slider, &tip(t.tool_size, "[ ]"));
        place(&slider, 110.0, 24.0);
        let inks = INKS
            .iter()
            .zip(COLORS)
            .zip(color_names())
            .map(|((c, color), name)| {
                let b = Button::new(mtm, Look::Swatch(color), "", *c, name, zero);
                place(&b, 22.0, 28.0);
                b
            })
            .collect();
        let filled = Button::new(mtm, Look::Icon, icons::FILLED, Filled, t.filled, zero);
        place(&filled, 34.0, 34.0);
        let w = text_width(t.done, Look::Accent).max(70.0);
        let done = Button::new(mtm, Look::Accent, "", StudioDone, &tip(t.done, "Enter"), zero);
        done.set_text(t.done);
        place(&done, w, 34.0);
        let width = x + 6.0;
        bar.resize(width, BAR);
        Studio {
            view,
            bar,
            field,
            path,
            dark,
            lines,
            grips,
            tools,
            inks,
            filled,
            slider,
            width,
        }
    }

    pub fn layout(&self, s: NSSize) {
        self.view.setFrame(rect(0.0, 0.0, s.width, s.height));
        self.bar.view.setFrameOrigin(NSPoint::new(
            ((s.width - self.width) / 2.0).round(),
            s.height - BAR - GAP,
        ));
    }

    pub fn open(&self, on: bool) {
        self.view.setHidden(!on);
        self.bar.view.setHidden(!on);
    }

    pub fn set(&self, tool: Tool, size: f64, ink: [u8; 3], filled: bool) {
        for (b, (_, t, _)) in self.tools.iter().zip(TOOLS) {
            b.set_on(t == tool);
        }
        for (b, c) in self.inks.iter().zip(COLORS) {
            b.set_on(c == ink);
            b.setHidden(tool.is_brush());
        }
        self.filled.set_on(filled);
        self.filled.setHidden(tool.is_brush());
        if (self.slider.doubleValue() - size).abs() > 1e-6 {
            self.slider.setDoubleValue(size);
        }
    }

    pub fn show(&self, o: &Over) {
        let null = std::ptr::null();
        let path = |points: &[Point], close: bool| unsafe {
            let p = CGMutablePath::new();
            for (i, q) in points.iter().enumerate() {
                if i == 0 {
                    CGMutablePath::move_to_point(Some(&p), null, q.x, q.y);
                }
                // A single point is drawn too.
                CGMutablePath::add_line_to_point(Some(&p), null, q.x, q.y);
            }
            if close {
                CGMutablePath::close_subpath(Some(&p));
            }
            p
        };
        still(|| unsafe {
            match &o.path {
                Some((v, w)) => {
                    self.path.setLineWidth(*w);
                    self.path.setPath(Some(&path(v, false)));
                }
                None => self.path.setPath(None::<&CGPath>),
            }
            let p = match &o.frame {
                Some((v, _)) => path(v, true),
                None => CGMutablePath::new(),
            };
            if let Some((c, r)) = o.ring {
                let r = r.max(1.5);
                CGMutablePath::add_ellipse_in_rect(Some(&p), null, rect(c.x - r, c.y - r, 2.0 * r, 2.0 * r));
            }
            if let Some(c) = o.source {
                for (dx, dy) in [(8.0, 0.0), (0.0, 8.0)] {
                    CGMutablePath::move_to_point(Some(&p), null, c.x - dx, c.y - dy);
                    CGMutablePath::add_line_to_point(Some(&p), null, c.x + dx, c.y + dy);
                }
            }
            self.dark.setPath(Some(&p));
            self.lines.setPath(Some(&p));
            let g = CGMutablePath::new();
            for q in o.frame.iter().flat_map(|f| &f.1) {
                CGMutablePath::add_rect(Some(&g), null, rect(q.x - 5.0, q.y - 5.0, 10.0, 10.0));
            }
            self.grips.setPath(Some(&g));
        });
    }

    /// `size` is the height of the letters in points.
    pub fn place_field(&self, at: Point, size: f64, ink: [u8; 3]) {
        let f = &self.field;
        let font = NSFont::boldSystemFontOfSize(size);
        if f.font().as_ref() != Some(&font) {
            f.setFont(Some(&font));
        }
        let [r, g, b] = ink.map(|v| v as f64 / 255.0);
        f.setTextColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, 1.0)));
        let s = crate::marks::measure(&f.stringValue().to_string(), size);
        // The text starts a little inside of the field.
        f.setFrame(rect(at.x - 2.0, at.y, s.w + size * 2.0 + 8.0, s.h + size * 0.3));
    }
}
