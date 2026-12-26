//! Left panel with edits and right panel with information.

use super::panel::*;
use super::widgets::*;
use super::*;
use crate::command::Command;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::*;
use objc2_core_graphics::CGBlendMode;
use objc2_foundation::*;
use std::cell::RefCell;
use svif_core::info::Info;
use svif_core::lang::tr;

/// Width of the panel with tools.
const TOOLS: f64 = 89.0;

pub struct Left {
    pub slide: Slide,
    pub island: Island,
    pub pin: Retained<Button>,
    height: f64,
}

impl Left {
    pub fn new(mtm: MainThreadMarker) -> Left {
        let island = Island::new(mtm, RADIUS);
        let b = |look, icon, cmd, tip: &str, x, y, s| {
            let b = Button::new(mtm, look, icon, cmd, tip, rect(x, y, s, s));
            island.content.addSubview(&b);
            b
        };
        let t = tr();
        use Command::*;
        // Pairs next to each other, groups under each other.
        let groups: [Vec<(&'static str, Command, String)>; 4] = [
            vec![
                (icons::ROT_L, RotateLeft, tip(t.rotate_left, "L")),
                (icons::ROT_R, RotateRight, tip(t.rotate_right, "Shift+L")),
                (icons::FLIP_ACROSS, FlipAcross, tip(t.flip_across, "M")),
                (icons::FLIP_DOWN, FlipDown, tip(t.flip_down, "Shift+M")),
                (icons::CROP, Crop, tip(t.crop, "C")),
                (icons::RESIZE, Resize, tip(t.resize, "R")),
            ],
            vec![
                (icons::ADJUST, Adjust, tip(t.adjust, "E")),
                (icons::AUTO, Auto, tip(t.auto, "Shift+E")),
                (icons::HEAL, Retouch, tip(t.retouch, "J")),
                (icons::PEN, Draw, tip(t.draw, "N")),
            ],
            vec![
                (icons::UNDO, Undo, tip(t.undo, "Cmd+Z")),
                (icons::REDO, Redo, tip(t.redo, "Shift+Cmd+Z")),
                (icons::SAVE, Save, tip(t.save_copy, "S")),
                (icons::REVERT, Revert, tip(t.revert, "Z")),
                (icons::HISTORY, History, tip(t.history, "U")),
                (icons::SAVE_ALL, SaveAll, tip(t.save_all, "Shift+S")),
            ],
            vec![
                (icons::SLIDES, Slideshow, tip(t.slideshow, "T")),
                (icons::PLAY, Play, tip(t.play, "P")),
                (icons::COPY, CopyImage, tip(t.copy_image, "Shift+Cmd+C")),
                (icons::PRINT, Print, tip(t.print, "Cmd+P")),
                (icons::OPEN_WITH, OpenWith, tip(t.open_with, "W")),
                (icons::TRASH, Trash, tip(t.to_trash, "Delete")),
            ],
        ];
        let mut y = 7.0;
        for g in groups {
            for pair in g.chunks(2) {
                for ((icon, cmd, tip), x) in pair.iter().zip([7.0, 46.0]) {
                    b(Look::Icon, icon, *cmd, tip, x, y, 36.0);
                }
                y += 39.0;
            }
            island
                .content
                .addSubview(&separator(mtm, rect(14.0, y + 4.0, TOOLS - 28.0, 1.0)));
            y += 12.0;
        }
        let pin = b(
            Look::Pin,
            icons::PIN,
            PinLeft,
            &tip(t.pin, "2"),
            (TOOLS - 28.0) / 2.0,
            y,
            28.0,
        );
        let height = y + 35.0;
        island.resize(TOOLS, height);
        Left {
            slide: Slide::new(island.view.clone()),
            island,
            pin,
            height,
        }
    }

    pub fn layout(&self, screen: NSSize) {
        let y = ((screen.height - self.height) / 2.0).round();
        self.slide.place(NSPoint::new(GAP, y), NSPoint::new(-150.0, y));
    }
}

const WIDTH: f64 = 264.0;
const INNER: f64 = WIDTH - 32.0;

pub struct Right {
    pub slide: Slide,
    pub island: Island,
    pub pin: Retained<Button>,
    body: Retained<Plain>,
    shown: RefCell<Option<(String, Info)>>,
    screen: std::cell::Cell<NSSize>,
    mtm: MainThreadMarker,
}

impl Right {
    pub fn new(mtm: MainThreadMarker) -> Right {
        let island = Island::new(mtm, RADIUS);
        let pin = Button::new(
            mtm,
            Look::Pin,
            icons::PIN,
            Command::PinRight,
            &tip(tr().pin, "3"),
            rect(WIDTH - 44.0, 14.0, 28.0, 28.0),
        );
        let body = Plain::new(mtm, rect(0.0, 0.0, WIDTH, 10.0));
        island.content.addSubview(&body);
        island.content.addSubview(&pin);
        island.resize(WIDTH, 80.0);
        Right {
            slide: Slide::new(island.view.clone()),
            island,
            pin,
            body,
            shown: RefCell::new(None),
            screen: Default::default(),
            mtm,
        }
    }

    pub fn layout(&self, screen: NSSize) {
        self.screen.set(screen);
        let h = self.island.content.frame().size.height;
        let (x, y) = (screen.width - GAP - WIDTH, ((screen.height - h) / 2.0).round());
        self.slide
            .place(NSPoint::new(x, y), NSPoint::new(screen.width + 60.0, y));
    }

    /// Rebuilt as a whole: rows that have no value simply do not exist.
    pub fn set(&self, name: &str, info: &Info) {
        if self
            .shown
            .borrow()
            .as_ref()
            .is_some_and(|s| s.0 == name && s.1 == *info)
        {
            return;
        }
        *self.shown.borrow_mut() = Some((name.to_string(), info.clone()));
        for v in self.body.subviews().iter() {
            v.removeFromSuperview();
        }
        let mut y = 14.0;
        let add = |s: &str, f: &NSFont, c: &NSColor, x: f64, y: f64, w: f64, lines: isize, right: bool| {
            let l = NSTextField::wrappingLabelWithString(&NSString::from_str(s), self.mtm);
            l.setFont(Some(f));
            l.setTextColor(Some(c));
            l.setSelectable(false);
            l.setMaximumNumberOfLines(lines);
            l.setLineBreakMode(if lines == 1 {
                NSLineBreakMode::ByTruncatingTail
            } else {
                NSLineBreakMode::ByCharWrapping
            });
            if right {
                l.setAlignment(NSTextAlignment::Right);
            }
            let h = l
                .cell()
                .map_or(18.0, |c| c.cellSizeForBounds(rect(0.0, 0.0, w, 200.0)).height)
                .ceil();
            l.setFrame(rect(x, y, w, h));
            self.body.addSubview(&l);
            h
        };
        let small = digits(13.0, Weight::Regular);
        y += 3.0
            + add(
                name,
                &font(15.0, Weight::Semibold),
                &ink(),
                14.0,
                y + 3.0,
                INNER - 30.0,
                3,
                false,
            );
        let dims = info.dimensions();
        if !dims.is_empty() {
            y += 1.0 + add(&dims, &small, &dim(), 14.0, y + 1.0, INNER, 1, false);
        }
        if let Some(bins) = info.histogram {
            y += 14.0;
            let v = Plain::new(self.mtm, rect(16.0, y, INNER, 76.0));
            v.paint(move |b| histogram(&bins, b));
            v.setAccessibilityElement(true);
            v.setAccessibilityLabel(Some(&ns(tr().histogram)));
            self.body.addSubview(&v);
            self.body
                .addSubview(&separator(self.mtm, rect(16.0, y + 75.0, INNER, 1.0)));
            y += 76.0;
        }
        let values = info.exposure_values();
        for (i, (value, caption)) in values.iter().enumerate() {
            let x = 14.0 + (i % 2) as f64 * (INNER / 2.0 + 5.0);
            if i % 2 == 0 {
                y += if i == 0 { 14.0 } else { 12.0 };
            }
            let h = add(
                value,
                &digits(20.0, Weight::Medium),
                &ink(),
                x,
                y,
                INNER / 2.0 - 5.0,
                1,
                false,
            );
            let k = add(
                caption,
                &font(12.0, Weight::Regular),
                &dim(),
                x,
                y + h + 1.0,
                INNER / 2.0 - 5.0,
                1,
                false,
            );
            if i % 2 == 1 || i + 1 == values.len() {
                y += h + 1.0 + k;
            }
        }
        let rows = info.rows();
        if !rows.is_empty() {
            y += 14.0;
            self.body
                .addSubview(&separator(self.mtm, rect(16.0, y, INNER, 1.0)));
            y += 8.0;
            // Some languages need more place for the names.
            let names = rows.iter().map(|r| text_width(r.0, Look::Text) - 14.0);
            let col = names.fold(82.0, f64::max).min(INNER / 2.0);
            for (k, v) in rows {
                y += 5.0;
                add(k, &font(13.0, Weight::Regular), &dim(), 14.0, y, col, 1, false);
                y += add(&v, &small, &ink(), 16.0 + col, y, INNER + 2.0 - col, 3, true);
            }
        }
        y += 16.0;
        self.body.setFrameSize(NSSize::new(WIDTH, y));
        self.island.resize(WIDTH, y);
        self.layout(self.screen.get());
    }
}

fn histogram(bins: &[[u32; 64]; 3], b: NSRect) {
    let Some(g) = NSGraphicsContext::currentContext() else {
        return;
    };
    let top = bins
        .iter()
        .flatten()
        .map(|v| (*v as f64).sqrt())
        .fold(1.0, f64::max);
    objc2_core_graphics::CGContext::set_blend_mode(Some(&g.CGContext()), CGBlendMode::Screen);
    let (w, h) = (b.size.width, b.size.height);
    for (channel, (r, gr, bl)) in bins
        .iter()
        .zip([(200., 73., 60.), (63., 156., 90.), (63., 111., 208.)])
    {
        NSColor::colorWithSRGBRed_green_blue_alpha(r / 255.0, gr / 255.0, bl / 255.0, 1.0).setFill();
        let p = NSBezierPath::bezierPath();
        p.moveToPoint(NSPoint::new(0.0, h));
        for (i, v) in channel.iter().enumerate() {
            p.lineToPoint(NSPoint::new(
                i as f64 / 63.0 * w,
                h - (*v as f64).sqrt() / top * h * 0.94,
            ));
        }
        p.lineToPoint(NSPoint::new(w, h));
        p.fill();
    }
}
