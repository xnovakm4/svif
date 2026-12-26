//! The rectangle being cut out, drawn over the image, and the bar with its shapes.
//! The mouse goes through to the stage, `app` decides.

use super::panel::*;
use super::widgets::*;
use super::*;
use crate::app;
use crate::command::Command;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::*;
use objc2_core_graphics::{CGMutablePath, CGPath};
use objc2_foundation::*;
use objc2_quartz_core::*;
use svif_core::edit::{SIZES, Shape};
use svif_core::lang::{fill, tr};

const BAR: f64 = 50.0;
/// Tags of sizes in the menu start here, far from those of commands.
pub const SIZE_TAG: isize = 1000;

/// Shapes in the order of the keys 1 to 8.
pub const SHAPES: [(Command, &str, Shape); 8] = [
    (Command::CropFree, "", Shape::Free),
    (Command::Crop11, "1:1", Shape::Ratio(1.0, 1.0)),
    (Command::Crop43, "4:3", Shape::Ratio(4.0, 3.0)),
    (Command::Crop34, "3:4", Shape::Ratio(3.0, 4.0)),
    (Command::Crop32, "3:2", Shape::Ratio(3.0, 2.0)),
    (Command::Crop23, "2:3", Shape::Ratio(2.0, 3.0)),
    (Command::Crop169, "16:9", Shape::Ratio(16.0, 9.0)),
    (Command::Crop916, "9:16", Shape::Ratio(9.0, 16.0)),
];

pub struct Crop {
    pub view: Retained<Holder>,
    pub bar: Island,
    dim: Retained<CAShapeLayer>,
    lines: Retained<CAShapeLayer>,
    grips: Retained<CAShapeLayer>,
    size: Retained<NSTextField>,
    buttons: Vec<Retained<Button>>,
    exact: Retained<Button>,
    width: f64,
}

impl Crop {
    pub fn new(mtm: MainThreadMarker) -> Crop {
        let view = Holder::new(mtm);
        view.pass_clicks();
        view.setHidden(true);
        let root = view.layer().expect("layer backed");
        let shape = || {
            let l = CAShapeLayer::new();
            root.addSublayer(&l);
            l
        };
        let (dim, lines, grips) = (shape(), shape(), shape());
        dim.setFillRule(unsafe { kCAFillRuleEvenOdd });
        dim.setFillColor(Some(&grey(0.0, 0.62).CGColor()));
        lines.setFillColor(None);
        lines.setStrokeColor(Some(&grey(255.0, 0.55).CGColor()));
        lines.setLineWidth(1.0);
        grips.setFillColor(Some(&accent().CGColor()));
        let size = label(mtm, &digits(13.0, Weight::Semibold), &ink());
        let shadow = NSShadow::new();
        shadow.setShadowColor(Some(&NSColor::blackColor()));
        shadow.setShadowBlurRadius(3.0);
        size.setWantsLayer(true);
        size.setShadow(Some(&shadow));
        view.addSubview(&size);

        let bar = Island::new(mtm, RADIUS);
        bar.view.setHidden(true);
        let mut x = 8.0;
        // Texts in some languages are longer than `least`.
        let mut add = |look, cmd, text: &str, tip: &str, least: f64| {
            let w = text_width(text, look).max(least);
            let b = Button::new(mtm, look, "", cmd, tip, rect(x, 7.0, w, 36.0));
            b.set_text(text);
            bar.content.addSubview(&b);
            x += w + 2.0;
            b
        };
        let buttons = SHAPES
            .iter()
            .enumerate()
            .map(|(i, (c, t, _))| {
                let key = (i + 1).to_string();
                if i == 0 {
                    add(
                        Look::Text,
                        *c,
                        tr().crop_free,
                        &tip(tr().crop_free_tip, &key),
                        46.0,
                    )
                } else {
                    let ratio = fill(tr().crop_ratio, &[("ratio", t)]);
                    add(Look::Text, *c, t, &tip(&ratio, &key), 46.0)
                }
            })
            .collect();
        let exact = add(
            Look::Text,
            Command::CropSizes,
            &more(tr().crop_size),
            &tip(tr().crop_size_tip, "9"),
            104.0,
        );
        add(
            Look::Text,
            Command::CropSwap,
            tr().crop_swap,
            &tip(tr().crop_swap_tip, "X"),
            60.0,
        );
        add(
            Look::Text,
            Command::CropCancel,
            tr().cancel,
            &tip(tr().cancel, "Esc"),
            60.0,
        );
        add(
            Look::Accent,
            Command::CropApply,
            tr().crop,
            &tip(tr().crop, "Enter"),
            96.0,
        );
        let width = x + 6.0;
        bar.resize(width, BAR);
        Crop {
            view,
            bar,
            dim,
            lines,
            grips,
            size,
            buttons,
            exact,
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

    pub fn hide(&self) {
        self.view.setHidden(true);
        self.bar.view.setHidden(true);
    }

    /// `image` and `r` in points of the stage, `pixels` is the size of the result.
    pub fn show(&self, image: Rect, r: Rect, pixels: Rect, shape: Shape) {
        self.view.setHidden(false);
        self.bar.view.setHidden(false);
        for (b, (_, _, s)) in self.buttons.iter().zip(SHAPES) {
            b.set_on(s == shape);
        }
        let exact = matches!(shape, Shape::Pixels(..));
        self.exact.set_on(exact);
        self.exact.set_text(&if let Shape::Pixels(w, h) = shape {
            format!("{w} × {h}")
        } else {
            more(tr().crop_size)
        });
        let ns = |r: Rect| rect(r.x, r.y, r.w, r.h);
        still(|| unsafe {
            let null = std::ptr::null();
            let p = CGMutablePath::new();
            CGMutablePath::add_rect(Some(&p), null, ns(image));
            CGMutablePath::add_rect(Some(&p), null, ns(r));
            self.dim.setPath(Some(&p));
            let p = CGMutablePath::new();
            CGMutablePath::add_rect(Some(&p), null, ns(r));
            for k in [1.0, 2.0] {
                let (x, y) = (r.x + r.w * k / 3.0, r.y + r.h * k / 3.0);
                CGMutablePath::move_to_point(Some(&p), null, x, r.y);
                CGMutablePath::add_line_to_point(Some(&p), null, x, r.bottom());
                CGMutablePath::move_to_point(Some(&p), null, r.x, y);
                CGMutablePath::add_line_to_point(Some(&p), null, r.right(), y);
            }
            self.lines.setPath(Some(&p));
            if exact {
                self.grips.setPath(None::<&CGPath>);
            } else {
                let p = CGMutablePath::new();
                for (i, x) in [r.x, r.x + r.w / 2.0, r.right()].into_iter().enumerate() {
                    for (j, y) in [r.y, r.y + r.h / 2.0, r.bottom()].into_iter().enumerate() {
                        if (i, j) != (1, 1) {
                            CGMutablePath::add_rect(Some(&p), null, rect(x - 5.0, y - 5.0, 10.0, 10.0));
                        }
                    }
                }
                self.grips.setPath(Some(&p));
            }
        });
        set_text(&self.size, &format!("{} × {}", pixels.w, pixels.h));
        self.size.sizeToFit();
        let s = self.size.frame().size;
        let y = if r.y > s.height + 12.0 {
            r.y - s.height - 8.0
        } else {
            r.y + 10.0
        };
        self.size.setFrameOrigin(NSPoint::new(r.x + 8.0, y));
    }

    /// Sizes that do not fit into the image are grey.
    pub fn sizes_menu(&self, mtm: MainThreadMarker, image: svif_core::geom::Size) {
        let m = NSMenu::new(mtm);
        m.setAutoenablesItems(false);
        for (i, (w, h)) in SIZES.iter().enumerate() {
            let item = unsafe {
                m.addItemWithTitle_action_keyEquivalent(
                    &NSString::from_str(&format!("{w} × {h}")),
                    Some(sel!(svifCropSize:)),
                    ns_string!(""),
                )
            };
            item.setTag(SIZE_TAG + i as isize);
            item.setEnabled((*w <= image.w && *h <= image.h) || (*h <= image.w && *w <= image.h));
            unsafe { item.setTarget(Some(app::target(mtm))) };
        }
        let at = NSPoint::new(0.0, -(SIZES.len() as f64) * 24.0 - 10.0);
        m.popUpMenuPositioningItem_atLocation_inView(None, at, Some(&self.exact));
    }
}
