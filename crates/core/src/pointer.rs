//! Tells a click, a hold and a drag of the left button apart.

use crate::config::Config;
use crate::geom::Point;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    None,
    Click(Point),
    /// Temporary 100 % starts or follows the mouse.
    Hold(Point),
    HoldEnd,
    Pan {
        dx: f64,
        dy: f64,
    },
}

#[derive(Clone, Copy, Debug)]
struct Press {
    at: Point,
    last: Point,
    time: f64,
    moved: bool,
    holding: bool,
    can_hold: bool,
    slop: f64,
}

#[derive(Clone, Debug, Default)]
pub struct Pointer {
    press: Option<Press>,
}

impl Pointer {
    /// `can_hold`: the whole image is shown, so holding means a temporary 100 %.
    /// `slop`: a movement up to this distance is still a click, in the units of `at`.
    pub fn down(&mut self, now: f64, at: Point, can_hold: bool, slop: f64) {
        self.press = Some(Press {
            at,
            last: at,
            time: now,
            moved: false,
            holding: false,
            can_hold,
            slop,
        });
    }

    pub fn is_dragging(&self) -> bool {
        self.press.is_some_and(|p| p.moved && !p.holding && !p.can_hold)
    }
    pub fn is_holding(&self) -> bool {
        self.press.is_some_and(|p| p.holding)
    }

    pub fn moved(&mut self, now: f64, to: Point, cfg: &Config) -> Act {
        let Some(p) = &mut self.press else {
            return Act::None;
        };
        if p.holding {
            p.last = to;
            return Act::Hold(to);
        }
        if !p.moved && p.at.distance(to) < p.slop {
            if p.can_hold && now - p.time >= cfg.click_time {
                p.holding = true;
                return Act::Hold(to);
            }
            return Act::None;
        }
        p.moved = true;
        if p.can_hold {
            // Nothing to pan. Only the click is off, holding still starts.
            p.last = to;
            return Act::None;
        }
        let (dx, dy) = (to.x - p.last.x, to.y - p.last.y);
        p.last = to;
        Act::Pan { dx, dy }
    }

    pub fn deadline(&self, cfg: &Config) -> Option<f64> {
        self.press
            .filter(|p| p.can_hold && !p.holding)
            .map(|p| p.time + cfg.click_time)
    }

    pub fn tick(&mut self, now: f64, cfg: &Config) -> Act {
        match self.deadline(cfg) {
            Some(d) if now + 1e-6 >= d => {
                let p = self.press.as_mut().expect("deadline implies a press");
                p.holding = true;
                Act::Hold(p.last)
            }
            _ => Act::None,
        }
    }

    pub fn up(&mut self, now: f64, cfg: &Config) -> Act {
        match self.press.take() {
            Some(p) if p.holding => Act::HoldEnd,
            Some(p) if !p.moved && now - p.time < cfg.click_time => Act::Click(p.at),
            _ => Act::None,
        }
    }

    /// The press ended somewhere else, for example by switching applications.
    pub fn cancel(&mut self) -> Act {
        match self.press.take() {
            Some(p) if p.holding => Act::HoldEnd,
            _ => Act::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Point = Point::new(100., 100.);

    #[test]
    fn click_hold_drag() {
        let cfg = Config::default();
        let mut p = Pointer::default();
        p.down(0., A, true, 4.0);
        assert_eq!(p.moved(0.05, Point::new(102., 101.), &cfg), Act::None);
        assert_eq!(p.up(0.1, &cfg), Act::Click(A));

        p.down(1., A, true, 4.0);
        assert_eq!(p.deadline(&cfg), Some(1.2));
        assert_eq!(p.tick(1.1, &cfg), Act::None);
        assert_eq!(p.tick(1.2, &cfg), Act::Hold(A));
        let b = Point::new(300., 100.);
        assert_eq!(p.moved(1.3, b, &cfg), Act::Hold(b));
        assert_eq!(p.up(1.4, &cfg), Act::HoldEnd);

        p.down(2., A, false, 4.0);
        assert_eq!(p.deadline(&cfg), None);
        assert_eq!(
            p.moved(2.01, Point::new(110., 100.), &cfg),
            Act::Pan { dx: 10., dy: 0. }
        );
        assert_eq!(
            p.moved(2.02, Point::new(111., 95.), &cfg),
            Act::Pan { dx: 1., dy: -5. }
        );
        assert!(p.is_dragging());
        assert_eq!(p.up(2.03, &cfg), Act::None);

        // A long still press on a zoomed image is not a click.
        p.down(3., A, false, 4.0);
        assert_eq!(p.up(3.5, &cfg), Act::None);
        assert_eq!(p.up(3.6, &cfg), Act::None);
    }
}
