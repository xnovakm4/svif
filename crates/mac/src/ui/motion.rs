//! The button over a photo that can move. A ring goes around when it is pressed and the sign
//! inside changes.

use super::panel::Holder;
use super::widgets::*;
use super::*;
use crate::command::Command;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_core_graphics::{CGMutablePath, CGPath};
use objc2_foundation::*;
use objc2_quartz_core::*;
use std::cell::Cell;
use std::f64::consts::PI;
use svif_core::lang::tr;

pub const SIDE: f64 = 40.0;
const RING: f64 = 10.5;
/// The time of one turn.
const TURN: f64 = 0.55;

pub struct MotionButton {
    pub view: Retained<Holder>,
    button: Retained<Button>,
    ring: Retained<CAShapeLayer>,
    play: Retained<CAShapeLayer>,
    pause: Retained<CAShapeLayer>,
    playing: Cell<bool>,
}

fn shape(path: &CGPath) -> Retained<CAShapeLayer> {
    let l = CAShapeLayer::new();
    // Turning and shrinking go around the middle.
    l.setBounds(rect(-SIDE / 2.0, -SIDE / 2.0, SIDE, SIDE));
    l.setPosition(NSPoint::new(SIDE / 2.0, SIDE / 2.0));
    l.setPath(Some(path));
    l.setFillColor(Some(&grey(255.0, 1.0).CGColor()));
    l.setZPosition(1.0);
    l
}

impl MotionButton {
    pub fn new(mtm: MainThreadMarker) -> MotionButton {
        let view = Holder::new(mtm);
        view.setFrameSize(NSSize::new(SIDE, SIDE));
        view.setHidden(true);
        let button = Button::new(
            mtm,
            Look::Bare,
            "",
            Command::Play,
            &tip(tr().play, "P"),
            rect(0.0, 0.0, SIDE, SIDE),
        );
        view.addSubview(&button);
        let root = view.layer().expect("layer backed");
        // Readable on a bright photo as well.
        let back = CALayer::new();
        back.setFrame(rect(3.0, 3.0, SIDE - 6.0, SIDE - 6.0));
        back.setCornerRadius(SIDE / 2.0 - 3.0);
        back.setBackgroundColor(Some(&grey(0.0, 0.42).CGColor()));
        root.insertSublayer_atIndex(&back, 0);

        let null = std::ptr::null();
        // The gap in the upper left holds a dot. Angles grow clockwise, the view is flipped.
        let (ring, line, dot) = (CGMutablePath::new(), CGMutablePath::new(), CGMutablePath::new());
        let (from, to) = (-PI * 0.58, PI * 1.08);
        unsafe {
            CGMutablePath::add_arc(Some(&line), null, 0.0, 0.0, RING, from, to, false);
            let a = -PI * 0.75;
            let (x, y) = (RING * a.cos(), RING * a.sin());
            CGMutablePath::add_ellipse_in_rect(Some(&dot), null, rect(x - 1.3, y - 1.3, 2.6, 2.6));
            let line = CGPath::new_copy_by_stroking_path(
                Some(&line),
                null,
                2.0,
                objc2_core_graphics::CGLineCap::Butt,
                objc2_core_graphics::CGLineJoin::Round,
                1.0,
            );
            CGMutablePath::add_path(Some(&ring), null, line.as_deref());
            CGMutablePath::add_path(Some(&ring), null, Some(&dot));
        }
        let (triangle, bars) = (CGMutablePath::new(), CGMutablePath::new());
        unsafe {
            CGMutablePath::move_to_point(Some(&triangle), null, -3.2, -5.2);
            CGMutablePath::add_line_to_point(Some(&triangle), null, 5.4, 0.0);
            CGMutablePath::add_line_to_point(Some(&triangle), null, -3.2, 5.2);
            CGMutablePath::close_subpath(Some(&triangle));
            CGMutablePath::add_rect(Some(&bars), null, rect(-3.8, -4.6, 2.5, 9.2));
            CGMutablePath::add_rect(Some(&bars), null, rect(1.3, -4.6, 2.5, 9.2));
        }
        let (ring, play, pause) = (shape(&ring), shape(&triangle), shape(&bars));
        pause.setOpacity(0.0);
        for l in [&ring, &play, &pause] {
            root.addSublayer(l);
        }
        MotionButton {
            view,
            button,
            ring,
            play,
            pause,
            playing: Cell::new(false),
        }
    }

    pub fn set_playing(&self, on: bool, animate: bool) {
        if self.playing.replace(on) == on {
            return;
        }
        let text = tip(if on { tr().show_photo } else { tr().play }, "P");
        self.button.set_help(&text);
        let small = CATransform3D::new_scale(0.5, 0.5, 1.0);
        let full = CATransform3D::new_scale(1.0, 1.0, 1.0);
        CATransaction::begin();
        CATransaction::setDisableActions(!animate);
        CATransaction::setAnimationDuration(TURN * 0.6);
        for (l, seen) in [(&self.play, !on), (&self.pause, on)] {
            l.setOpacity(if seen { 1.0 } else { 0.0 });
            l.setTransform(if seen { full } else { small });
        }
        CATransaction::commit();
        if animate {
            let a = CABasicAnimation::animationWithKeyPath(Some(ns_string!("transform.rotation.z")));
            let (from, to) = (NSNumber::new_f64(0.0), NSNumber::new_f64(2.0 * PI));
            unsafe {
                a.setFromValue(Some(&from as &AnyObject));
                a.setToValue(Some(&to as &AnyObject));
            }
            a.setDuration(TURN);
            a.setTimingFunction(Some(&CAMediaTimingFunction::functionWithControlPoints(
                0.4, 0.0, 0.2, 1.0,
            )));
            self.ring.addAnimation_forKey(&a, Some(ns_string!("turn")));
        }
    }

    #[cfg(feature = "selftest")]
    pub fn state(&self) -> (bool, bool, NSRect) {
        (!self.view.isHidden(), self.playing.get(), self.view.frame())
    }
}
