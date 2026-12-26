//! Turns wheel and trackpad events into browsing, zooming and panning.

use crate::config::{Config, ScrollDevice};

#[derive(Clone, Copy, Debug, Default)]
pub struct ScrollEvent {
    pub dx: f64,
    pub dy: f64,
    pub precise: bool,
    /// The event belongs to a gesture (it has a phase or a momentum phase).
    pub gesture: bool,
    pub began: bool,
    pub momentum: bool,
    /// "Natural" scrolling: deltas are inverted against the device.
    pub inverted: bool,
    /// Cmd, Ctrl or the right button is held.
    pub modifier: bool,
    /// Seconds, any origin.
    pub time: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    None,
    /// Positive is the next image.
    Step(i32),
    /// Positive zooms in.
    Notch(i32),
    /// Smooth zoom factor.
    Zoom(f64),
    Pan {
        dx: f64,
        dy: f64,
    },
}

#[derive(Clone, Debug, Default)]
pub struct Scroller {
    swipe: (f64, f64),
    swiped: bool,
    wheel: Wheel,
}

/// Finds the notches of a wheel in a stream of precise deltas. Mouse drivers with smooth
/// scrolling spread one notch over several events, and its total size depends on the speed,
/// so a fixed distance would lose slow notches.
#[derive(Clone, Debug, Default)]
struct Wheel {
    /// Direction of the last notch, 0 before the first one.
    dir: f64,
    time: f64,
    peak: f64,
    low: f64,
    /// The movement of the last notch is fading out.
    fading: bool,
    sum: f64,
}

impl Wheel {
    /// Events of one smooth movement follow each refresh of the display.
    const STREAM_GAP: f64 = 0.04;
    /// After such a pause even the smallest movement is a new notch.
    const PAUSE: f64 = 0.12;

    fn is_notch(&mut self, delta: f64, began: bool, time: f64, far: f64) -> bool {
        if delta == 0.0 {
            return false;
        }
        let (size, dir, gap) = (delta.abs(), delta.signum(), time - self.time);
        self.time = time;
        let strong = size >= self.peak * 0.5;
        let turned = dir != self.dir;
        let new = self.dir == 0.0
            || began
            || gap > Self::PAUSE
            || strong && (turned || gap > Self::STREAM_GAP)
            || !turned && self.fading && size > self.low * 1.5 + 1.0;
        if new {
            *self = Wheel {
                dir,
                time,
                peak: size,
                low: size,
                fading: false,
                sum: 0.0,
            };
            return true;
        }
        if turned {
            // The wheel settling back into its notch.
            return false;
        }
        self.peak = self.peak.max(size);
        if !self.fading && size < self.peak * 0.6 {
            self.fading = true;
            self.low = size;
        }
        self.low = self.low.min(size);
        // A wheel spinning freely has no notches.
        self.sum += size;
        if self.sum >= far {
            self.sum = 0.0;
            return true;
        }
        false
    }
}

impl Scroller {
    pub fn handle(&mut self, e: ScrollEvent, can_pan: bool, cfg: &Config) -> Act {
        let trackpad = match cfg.scroll_device {
            ScrollDevice::Auto => e.gesture,
            ScrollDevice::Mouse => false,
            ScrollDevice::Trackpad => true,
        };
        if trackpad {
            self.trackpad(e, can_pan, cfg)
        } else {
            self.wheel(e, cfg)
        }
    }

    fn wheel(&mut self, e: ScrollEvent, cfg: &Config) -> Act {
        if e.momentum {
            return Act::None;
        }
        let d = if e.dy != 0.0 { e.dy } else { e.dx };
        let up = if e.inverted { -d } else { d };
        // A notched wheel sends one event per notch with an accelerated size.
        let notch = if e.precise {
            self.wheel.is_notch(up, e.began, e.time, cfg.swipe_distance * 4.0)
        } else {
            up != 0.0
        };
        let n = if notch { up.signum() as i32 } else { 0 };
        match n {
            0 => Act::None,
            n if cfg.wheel_zooms != e.modifier => Act::Notch(n),
            n => Act::Step(-n),
        }
    }

    fn trackpad(&mut self, e: ScrollEvent, can_pan: bool, cfg: &Config) -> Act {
        if e.began || !e.gesture && !e.momentum && self.swiped {
            self.swipe = (0.0, 0.0);
            self.swiped = false;
        }
        if e.modifier {
            let up = if e.inverted { -e.dy } else { e.dy };
            return if e.momentum || up == 0.0 {
                Act::None
            } else {
                Act::Zoom((up * 0.012).exp())
            };
        }
        if can_pan {
            return Act::Pan { dx: e.dx, dy: e.dy };
        }
        if e.momentum || self.swiped {
            return Act::None;
        }
        // Fingers to the left mean the next image, whatever the scrolling direction setting.
        let k = if e.inverted { 1.0 } else { -1.0 };
        self.swipe.0 += e.dx * k;
        self.swipe.1 += e.dy;
        if self.swipe.0.abs() >= cfg.swipe_distance && self.swipe.0.abs() > self.swipe.1.abs() {
            self.swiped = true;
            return Act::Step(if self.swipe.0 < 0.0 { 1 } else { -1 });
        }
        Act::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notched_wheel() {
        let mut cfg = Config::default();
        let mut s = Scroller::default();
        let down = ScrollEvent {
            dy: -7.3,
            ..Default::default()
        };
        assert_eq!(s.handle(down, true, &cfg), Act::Step(1));
        assert_eq!(
            s.handle(ScrollEvent { dy: 0.1, ..down }, false, &cfg),
            Act::Step(-1)
        );
        assert_eq!(
            s.handle(
                ScrollEvent {
                    modifier: true,
                    ..down
                },
                false,
                &cfg
            ),
            Act::Notch(-1)
        );
        assert_eq!(
            s.handle(
                ScrollEvent {
                    inverted: true,
                    ..down
                },
                false,
                &cfg
            ),
            Act::Step(-1)
        );
        cfg.wheel_zooms = true;
        assert_eq!(s.handle(down, false, &cfg), Act::Notch(-1));
        assert_eq!(
            s.handle(
                ScrollEvent {
                    modifier: true,
                    ..down
                },
                false,
                &cfg
            ),
            Act::Step(1)
        );
    }

    #[test]
    fn one_swipe_is_one_step() {
        let cfg = Config::default();
        let mut s = Scroller::default();
        let e = ScrollEvent {
            dx: -12.,
            precise: true,
            gesture: true,
            inverted: true,
            ..Default::default()
        };
        let mut steps = 0;
        for i in 0..40 {
            let e = ScrollEvent {
                began: i == 0,
                momentum: i > 20,
                ..e
            };
            if let Act::Step(n) = s.handle(e, false, &cfg) {
                steps += n;
            }
        }
        assert_eq!(steps, 1);
        // Vertical movement at fit does nothing.
        s.handle(
            ScrollEvent {
                began: true,
                dx: 0.,
                dy: 50.,
                ..e
            },
            false,
            &cfg,
        );
        assert_eq!(
            s.handle(
                ScrollEvent {
                    dx: -31.,
                    dy: 50.,
                    ..e
                },
                false,
                &cfg
            ),
            Act::None
        );
        // When there is something to pan, momentum included.
        assert_eq!(
            s.handle(ScrollEvent { momentum: true, ..e }, true, &cfg),
            Act::Pan { dx: -12., dy: 0. }
        );
    }

    /// Steps for notches at the given times, each spread over events 8 ms apart.
    fn smooth(starts: &[f64], shape: &[f64]) -> i32 {
        let cfg = Config::default();
        let mut s = Scroller::default();
        let mut events = std::collections::BTreeMap::<i64, f64>::new();
        for t in starts {
            for (i, d) in shape.iter().enumerate() {
                *events.entry((t * 125.0).round() as i64 + i as i64).or_default() += d;
            }
        }
        let mut n = 0;
        for (t, d) in events {
            let e = ScrollEvent {
                dy: -d,
                precise: true,
                time: 100.0 + t as f64 * 0.008,
                ..Default::default()
            };
            if let Act::Step(k) = s.handle(e, false, &cfg) {
                n += k;
            }
        }
        n
    }

    #[test]
    fn every_notch_of_a_smooth_wheel_counts() {
        let shapes: [&[f64]; 5] = [
            &[1.0],
            &[12.0],
            &[1.0, 1.0, 1.0],
            &[2.0, 6.0, 9.0, 7.0, 4.0, 2.0, 1.0, 1.0],
            &[20.0, 14.0, 10.0, 7.0, 5.0, 3.0, 2.0, 1.0],
        ];
        for shape in shapes {
            for gap in [0.072, 0.1, 0.16, 0.3, 1.0] {
                let starts: Vec<f64> = (0..10).map(|i| i as f64 * gap).collect();
                assert_eq!(smooth(&starts, shape), 10, "{shape:?} every {gap} s");
            }
        }
    }

    #[test]
    fn wheel_changes_direction_but_ignores_settling() {
        let cfg = Config::default();
        let mut s = Scroller::default();
        let mut at = |dy: f64, time: f64| {
            s.handle(
                ScrollEvent {
                    dy,
                    precise: true,
                    time,
                    ..Default::default()
                },
                false,
                &cfg,
            )
        };
        assert_eq!(at(-10.0, 1.0), Act::Step(1));
        assert_eq!(at(1.0, 1.01), Act::None);
        assert_eq!(at(10.0, 1.3), Act::Step(-1));
        assert_eq!(at(-10.0, 1.32), Act::Step(1));
    }

    #[test]
    fn freely_spinning_wheel() {
        let n = smooth(&[0.0], &[20.0; 61]);
        assert_eq!(n, 11);
    }
}
