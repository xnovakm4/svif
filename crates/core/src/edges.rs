//! Which screen edges stop the cursor, and when a panel opens or closes.
//! Positions are local to the viewer's display: points, origin top left.

use crate::config::Config;
use crate::geom::{Point, Rect, Size};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Edge {
    Top,
    Left,
    Right,
    Bottom,
}

impl Edge {
    pub const ALL: [Edge; 4] = [Edge::Top, Edge::Left, Edge::Right, Edge::Bottom];
    pub fn index(self) -> usize {
        self as usize
    }
}

/// Parts of each edge behind which another display continues.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EdgeMap {
    pub size: Size,
    shared: [Vec<(f64, f64)>; 4],
    window: bool,
}

impl EdgeMap {
    /// `screens` are Cocoa global frames (y grows up); `current` is an index into them.
    pub fn new(screens: &[Rect], current: usize) -> Self {
        let me = screens[current];
        let mut shared: [Vec<(f64, f64)>; 4] = Default::default();
        const TOUCH: f64 = 1.0;
        for (i, o) in screens.iter().enumerate() {
            if i == current {
                continue;
            }
            // Vertical overlap converted to local, top-down coordinates.
            let (lo, hi) = (me.y.max(o.y), me.bottom().min(o.bottom()));
            if hi > lo {
                let span = (me.bottom() - hi, me.bottom() - lo);
                if (o.right() - me.x).abs() <= TOUCH {
                    shared[Edge::Left.index()].push(span);
                }
                if (o.x - me.right()).abs() <= TOUCH {
                    shared[Edge::Right.index()].push(span);
                }
            }
            let (lo, hi) = (me.x.max(o.x), me.right().min(o.right()));
            if hi > lo {
                let span = (lo - me.x, hi - me.x);
                if (o.y - me.bottom()).abs() <= TOUCH {
                    shared[Edge::Top.index()].push(span);
                }
                if (o.bottom() - me.y).abs() <= TOUCH {
                    shared[Edge::Bottom.index()].push(span);
                }
            }
        }
        Self {
            size: Size::new(me.w, me.h),
            shared,
            window: false,
        }
    }

    /// A viewer in an ordinary window: the cursor can leave it on every side.
    pub fn window(size: Size) -> Self {
        Self {
            size,
            shared: std::array::from_fn(|_| vec![(0.0, f64::INFINITY)]),
            window: true,
        }
    }

    pub fn is_shared(&self, edge: Edge, along: f64) -> bool {
        self.shared[edge.index()]
            .iter()
            .any(|&(a, b)| along >= a && along < b)
    }

    /// The edge behind which `p` lies, when another display is there. Only the middle half,
    /// where the panels are.
    pub fn crossed(&self, p: Point) -> Option<Edge> {
        let Size { w, h } = self.size;
        let middle = |v: f64, len: f64| v > len * 0.25 && v < len * 0.75;
        if self.window {
            return None;
        }
        let (e, along) = match p {
            _ if middle(p.y, h) && p.x < 0.0 => (Edge::Left, p.y),
            _ if middle(p.y, h) && p.x >= w => (Edge::Right, p.y),
            _ if middle(p.x, w) && p.y < 0.0 => (Edge::Top, p.x),
            _ if middle(p.x, w) && p.y >= h => (Edge::Bottom, p.x),
            _ => return None,
        };
        self.is_shared(e, along).then_some(e)
    }

    /// The edge whose trigger zone contains `p`, and whether that part is shared.
    pub fn hit(&self, p: Point, cfg: &Config) -> Option<(Edge, bool)> {
        let Size { w, h } = self.size;
        let c = cfg.corner;
        Edge::ALL.into_iter().find_map(|e| {
            let (depth, along, len) = match e {
                Edge::Top => (p.y, p.x, w),
                Edge::Bottom => (h - p.y, p.x, w),
                Edge::Left => (p.x, p.y, h),
                Edge::Right => (w - p.x, p.y, h),
            };
            if along < c || along > len - c {
                return None;
            }
            let shared = self.is_shared(e, along);
            let zone = if shared { cfg.shared_zone } else { cfg.hard_zone };
            (depth <= zone).then_some((e, shared))
        })
    }
}

#[derive(Clone, Copy, Debug)]
struct Candidate {
    edge: Edge,
    shared: bool,
    since: f64,
}

/// At most one panel is opened by the mouse; any number can be pinned.
#[derive(Clone, Debug, Default)]
pub struct Panels {
    pub map: EdgeMap,
    hot: Option<Edge>,
    pinned: [bool; 4],
    candidate: Option<Candidate>,
    leaving: Option<f64>,
    guard_until: f64,
    last: Option<(f64, Point)>,
    down: bool,
    /// Something to click near an edge, panels must not open over it.
    pub keep_out: Option<Rect>,
}

impl Panels {
    /// The viewer appeared or moved to another display.
    pub fn entered(&mut self, now: f64, cfg: &Config) {
        self.guard_until = now + cfg.open_guard;
        self.close_hot();
        self.last = None;
    }

    pub fn is_open(&self, e: Edge) -> bool {
        self.pinned[e.index()] || self.hot == Some(e)
    }
    pub fn is_pinned(&self, e: Edge) -> bool {
        self.pinned[e.index()]
    }
    pub fn hot(&self) -> Option<Edge> {
        self.hot
    }

    /// `frame` is the frame of the panel opened by the mouse, if there is one.
    pub fn mouse_moved(
        &mut self,
        now: f64,
        p: Point,
        button_down: bool,
        frame: Option<Rect>,
        cfg: &Config,
    ) -> bool {
        if button_down {
            self.candidate = None;
        }
        let changed = self.tick(now, cfg);
        let released = self.down && !button_down;
        self.down = button_down;
        let still = self.last.is_some_and(|l| l.1 == p);
        let speed = match self.last {
            // Not a real movement, for example an event sent after a view appeared.
            Some((_, q)) if q == p && !released => return changed,
            Some((t, q)) if now > t => q.distance(p) / (now - t),
            Some(_) => f64::INFINITY,
            None => {
                self.last = Some((now, p));
                return changed;
            }
        };
        self.last = Some((now, p));
        if button_down {
            self.candidate = None;
            self.leaving = None;
            return changed;
        }

        let hit = self.map.hit(p, cfg);
        self.candidate = match hit {
            _ if still => None,
            _ if self.keep_out.is_some_and(|r| r.contains(p)) => None,
            Some((edge, _)) if self.is_open(edge) => None,
            Some((edge, shared)) => match self.candidate {
                Some(c)
                    if c.edge == edge && c.shared == shared && !(shared && speed >= cfg.shared_max_speed) =>
                {
                    Some(c)
                }
                _ => (!shared || speed < cfg.shared_max_speed).then_some(Candidate {
                    edge,
                    shared,
                    // Who hurries to an edge right after a switch must not wait there forever.
                    since: now.max(self.guard_until),
                }),
            },
            None => None,
        };

        if let Some(hot) = self.hot {
            let inside = hit.is_some_and(|(e, _)| e == hot)
                || frame.is_some_and(|r| {
                    corridor(r, hot, self.map.size)
                        .inflate(cfg.close_margin)
                        .contains(p)
                });
            if inside {
                self.leaving = None;
            } else if self.leaving.is_none() {
                self.leaving = Some(now);
            }
        }
        changed
    }

    /// The cursor went to another display and is at `p` now. Nothing stops it at a shared edge,
    /// so passing it opens the panel for a moment, enough to come back. True when it opened.
    pub fn mouse_left(&mut self, now: f64, p: Point, cfg: &Config) -> bool {
        self.candidate = None;
        self.last = None;
        let to = self.map.crossed(p).filter(|e| !self.is_pinned(*e));
        if let Some(e) = to
            && cfg.shared_return > 0.0
            && !self.down
            && now >= self.guard_until
        {
            // The same when it is open already, a slow approach must not get less time.
            self.leaving = Some(now + cfg.shared_return - cfg.close_delay);
            return self.hot.replace(e) != Some(e);
        }
        if self.hot.is_some() && self.leaving.is_none() {
            self.leaving = Some(now);
        }
        false
    }

    /// Opens or closes what is due. Returns true when the visible set changed.
    pub fn tick(&mut self, now: f64, cfg: &Config) -> bool {
        const EPS: f64 = 1e-6;
        let mut changed = false;
        if let Some(t) = self.leaving
            && now + EPS >= t + cfg.close_delay
        {
            self.leaving = None;
            changed |= self.hot.take().is_some();
        }
        if let Some(c) = self.candidate
            && now + EPS >= c.since + dwell(&c, cfg)
        {
            self.candidate = None;
            self.leaving = None;
            self.hot = Some(c.edge);
            changed = true;
        }
        changed
    }

    pub fn deadline(&self, cfg: &Config) -> Option<f64> {
        let a = self.leaving.map(|t| t + cfg.close_delay);
        let b = self.candidate.as_ref().map(|c| c.since + dwell(c, cfg));
        match (a, b) {
            (Some(a), Some(b)) => Some(a.min(b)),
            _ => a.or(b),
        }
    }

    pub fn toggle_pin(&mut self, e: Edge) {
        let p = &mut self.pinned[e.index()];
        *p = !*p;
        if self.hot == Some(e) {
            self.hot = None;
            self.leaving = None;
        }
        self.candidate = None;
    }

    /// Closes the panel opened by the mouse. Returns false when there was none.
    pub fn close_hot(&mut self) -> bool {
        self.candidate = None;
        self.leaving = None;
        self.hot.take().is_some()
    }

    /// Closes everything. Returns false when nothing was open.
    pub fn close_all(&mut self) -> bool {
        let any = self.close_hot() | self.pinned.contains(&true);
        self.pinned = [false; 4];
        any
    }

    /// Exchanges the pinned panels for another set, for another kind of window.
    pub fn swap_pinned(&mut self, other: &mut [bool; 4]) {
        std::mem::swap(&mut self.pinned, other);
        self.close_hot();
    }

    pub fn toggle_all(&mut self) {
        if !self.close_all() {
            self.pinned = [true; 4];
        }
    }
}

/// The panel together with the gap between it and its edge.
fn corridor(r: Rect, e: Edge, s: Size) -> Rect {
    match e {
        Edge::Top => Rect::new(r.x, 0.0, r.w, r.bottom()),
        Edge::Left => Rect::new(0.0, r.y, r.right(), r.h),
        Edge::Right => Rect::new(r.x, r.y, s.w - r.x, r.h),
        Edge::Bottom => Rect::new(r.x, r.y, r.w, s.h - r.y),
    }
}

fn dwell(c: &Candidate, cfg: &Config) -> f64 {
    if c.shared {
        cfg.shared_dwell
    } else {
        cfg.hard_dwell
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LG: Rect = Rect::new(0., 0., 3440., 1440.);
    const BUILT_IN: Rect = Rect::new(3440., 333., 1710., 1107.);

    fn panels(cur: usize) -> (Panels, Config) {
        let cfg = Config::default();
        let mut p = Panels {
            map: EdgeMap::new(&[LG, BUILT_IN], cur),
            ..Default::default()
        };
        p.entered(0.0, &cfg);
        p.mouse_moved(0.9, Point::new(1000., 700.), false, None, &cfg);
        (p, cfg)
    }

    #[test]
    fn shared_edges_of_this_desk() {
        let lg = EdgeMap::new(&[LG, BUILT_IN], 0);
        assert!(lg.is_shared(Edge::Right, 0.));
        assert!(lg.is_shared(Edge::Right, 1106.));
        assert!(!lg.is_shared(Edge::Right, 1108.));
        assert!(!lg.is_shared(Edge::Left, 500.));
        let bi = EdgeMap::new(&[LG, BUILT_IN], 1);
        assert!(bi.is_shared(Edge::Left, 500.));
        assert!(!bi.is_shared(Edge::Top, 500.));
        // A display placed above.
        let up = EdgeMap::new(&[LG, Rect::new(100., 1440., 500., 500.)], 0);
        assert!(up.is_shared(Edge::Top, 200.));
        assert!(!up.is_shared(Edge::Top, 700.));
    }

    #[test]
    fn hard_edge_opens_after_dwell() {
        let (mut p, cfg) = panels(0);
        p.mouse_moved(1.0, Point::new(1000., 0.), false, None, &cfg);
        assert!(!p.tick(1.04, &cfg));
        assert_eq!(p.deadline(&cfg), Some(1.05));
        assert!(p.tick(1.05, &cfg));
        assert_eq!(p.hot(), Some(Edge::Top));
    }

    #[test]
    fn leaving_early_cancels() {
        let (mut p, cfg) = panels(0);
        p.mouse_moved(1.0, Point::new(1000., 1.), false, None, &cfg);
        p.mouse_moved(1.03, Point::new(1000., 90.), false, None, &cfg);
        assert!(!p.tick(2.0, &cfg));
        assert_eq!(p.deadline(&cfg), None);
    }

    #[test]
    fn closes_with_margin_and_delay() {
        let (mut p, cfg) = panels(0);
        let frame = Some(Rect::new(1180., 12., 1080., 140.));
        p.mouse_moved(1.0, Point::new(1500., 0.), false, None, &cfg);
        p.tick(1.05, &cfg);
        p.mouse_moved(1.1, Point::new(1500., 170.), false, frame, &cfg);
        assert_eq!(p.deadline(&cfg), None, "inside the margin");
        p.mouse_moved(1.2, Point::new(1500., 300.), false, frame, &cfg);
        assert!(!p.tick(1.4, &cfg));
        p.mouse_moved(1.41, Point::new(1500., 100.), false, frame, &cfg);
        assert!(!p.tick(1.6, &cfg), "coming back cancels closing");
        p.mouse_moved(1.7, Point::new(1500., 300.), false, frame, &cfg);
        assert!(p.tick(1.95, &cfg));
        assert_eq!(p.hot(), None);
    }

    #[test]
    fn crossing_a_shared_edge_waits_for_a_return() {
        let (mut p, cfg) = panels(0);
        // 3000 pt/s towards the other display.
        for i in 0..10 {
            p.mouse_moved(
                1.0 + i as f64 * 0.005,
                Point::new(3300. + i as f64 * 15., 500.),
                false,
                None,
                &cfg,
            );
        }
        assert_eq!(p.hot(), None, "not before the edge");
        let frame = Some(Rect::new(3208., 500., 220., 400.));
        assert!(p.mouse_left(1.05, Point::new(3500., 600.), &cfg));
        assert_eq!(p.hot(), Some(Edge::Right));
        // Back in time, it stays.
        assert!(!p.tick(1.9, &cfg));
        p.mouse_moved(1.9, Point::new(3420., 600.), false, frame, &cfg);
        p.mouse_moved(1.95, Point::new(3400., 600.), false, frame, &cfg);
        assert!(!p.tick(5.0, &cfg));
        // Gone for good, it closes.
        p.mouse_left(5.1, Point::new(3500., 600.), &cfg);
        assert!(!p.tick(6.0, &cfg));
        assert!(p.tick(6.2, &cfg));
        p.mouse_left(6.3, Point::new(3500., 600.), &cfg);
        assert!(p.tick(7.4, &cfg));
        // Far from the panel, where the cursor only passes by, and in an ordinary window.
        assert!(!p.mouse_left(8.0, Point::new(3500., 100.), &cfg));
        p.map = EdgeMap::window(Size::new(800., 600.));
        assert!(!p.mouse_left(9.0, Point::new(900., 300.), &cfg));
        assert_eq!(p.hot(), None);
    }

    #[test]
    fn slow_approach_opens_shared_edge() {
        let (mut p, cfg) = panels(0);
        p.mouse_moved(1.0, Point::new(3400., 500.), false, None, &cfg);
        p.mouse_moved(1.1, Point::new(3412., 500.), false, None, &cfg);
        p.mouse_moved(1.15, Point::new(3420., 500.), false, None, &cfg);
        assert!(!p.tick(1.19, &cfg));
        assert!(p.tick(1.21, &cfg));
        assert_eq!(p.hot(), Some(Edge::Right));
        // The same distance from a hard edge does nothing.
        let (mut p, cfg) = panels(0);
        p.mouse_moved(1.0, Point::new(3415., 1300.), false, None, &cfg);
        p.mouse_moved(1.1, Point::new(3425., 1300.), false, None, &cfg);
        assert!(!p.tick(2.0, &cfg));
    }

    #[test]
    fn corners_buttons_guard_and_still_mouse() {
        let (mut p, cfg) = panels(0);
        p.mouse_moved(1.0, Point::new(20., 0.), false, None, &cfg);
        assert_eq!(p.deadline(&cfg), None, "corner");
        p.mouse_moved(1.1, Point::new(900., 0.), true, None, &cfg);
        assert_eq!(p.deadline(&cfg), None, "button");
        p.mouse_moved(1.2, Point::new(900., 0.), false, None, &cfg);
        assert_eq!(p.deadline(&cfg), None, "no movement");
        p.entered(2.0, &cfg);
        p.mouse_moved(2.05, Point::new(900., 90.), false, None, &cfg);
        p.mouse_moved(2.1, Point::new(900., 0.), false, None, &cfg);
        assert!(!p.tick(2.34, &cfg), "guard");
        // The cursor rests at the edge, nothing else comes from it.
        assert!(p.tick(2.35, &cfg));
    }

    #[test]
    fn button_near_an_edge() {
        let (mut p, cfg) = panels(0);
        p.keep_out = Some(Rect::new(3388., 400., 40., 40.));
        for (y, open) in [(420., false), (500., true)] {
            for i in 0..5 {
                let at = Point::new(3410. + i as f64, y);
                p.mouse_moved(1.0 + y + i as f64 * 0.02, at, false, None, &cfg);
            }
            p.tick(2.0 + y, &cfg);
            assert_eq!(p.is_open(Edge::Right), open);
        }
    }

    #[test]
    fn one_hot_panel_and_pins() {
        let (mut p, cfg) = panels(0);
        p.mouse_moved(1.0, Point::new(900., 0.), false, None, &cfg);
        p.tick(1.1, &cfg);
        p.mouse_moved(1.2, Point::new(0., 700.), false, None, &cfg);
        p.tick(1.3, &cfg);
        assert_eq!(p.hot(), Some(Edge::Left));
        assert!(!p.is_open(Edge::Top));
        p.toggle_pin(Edge::Left);
        p.toggle_pin(Edge::Right);
        assert!(p.is_pinned(Edge::Left) && p.is_open(Edge::Right) && p.hot().is_none());
        assert!(p.close_all());
        assert!(!p.close_all());
        p.toggle_all();
        assert!(Edge::ALL.iter().all(|e| p.is_open(*e)));
    }

    #[test]
    fn ordinary_window() {
        let cfg = Config::default();
        let map = EdgeMap::window(Size::new(1200., 800.));
        assert_eq!(map.hit(Point::new(600., 10.), &cfg), Some((Edge::Top, true)));
        assert_eq!(map.hit(Point::new(600., 400.), &cfg), None);
        let mut p = Panels::default();
        let mut other = [true, false, false, false];
        p.toggle_pin(Edge::Right);
        p.swap_pinned(&mut other);
        assert!(p.is_pinned(Edge::Top) && !p.is_pinned(Edge::Right));
        assert_eq!(other, [false, false, true, false]);
    }
}
