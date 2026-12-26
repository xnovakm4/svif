//! Layout of the thumbnail strip. Only the visible thumbnails need views.

#[derive(Clone, Debug)]
pub struct Strip {
    height: f64,
    gap: f64,
    /// Left edges, plus the end of the last item with its gap.
    starts: Vec<f64>,
    view: f64,
    offset: f64,
}

const MIN_RATIO: f64 = 0.4;
const MAX_RATIO: f64 = 3.0;
pub const DEFAULT_RATIO: f64 = 1.5;

impl Strip {
    pub fn new(height: f64, gap: f64) -> Self {
        Self {
            height,
            gap,
            starts: vec![0.0],
            view: 0.0,
            offset: 0.0,
        }
    }

    pub fn len(&self) -> usize {
        self.starts.len() - 1
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn offset(&self) -> f64 {
        self.offset
    }
    /// Width of all items.
    pub fn content(&self) -> f64 {
        (self.starts[self.len()] - self.gap).max(0.0)
    }

    /// Replaces the widths. Item `anchor` keeps its place on screen.
    pub fn set_ratios(&mut self, ratios: impl Iterator<Item = f64>, anchor: Option<usize>) {
        let before = anchor.filter(|a| *a < self.len()).map(|a| self.starts[a]);
        self.starts.clear();
        let mut x = 0.0;
        for r in ratios {
            self.starts.push(x);
            let r = if r.is_finite() {
                r.clamp(MIN_RATIO, MAX_RATIO)
            } else {
                DEFAULT_RATIO
            };
            x += (self.height * r).round() + self.gap;
        }
        self.starts.push(x);
        if let (Some(b), Some(a)) = (before, anchor)
            && a < self.len()
        {
            self.offset += self.starts[a] - b;
        }
        self.clamp();
    }

    pub fn set_view(&mut self, w: f64) {
        self.view = w;
        self.clamp();
    }

    /// Another width on both sides alike, items stay in their places on screen.
    pub fn widen(&mut self, w: f64) {
        let d = w - self.view;
        self.view = w;
        self.offset -= d / 2.0;
        self.clamp();
    }

    fn clamp(&mut self) {
        let c = self.content();
        self.offset = if c <= self.view {
            (c - self.view) / 2.0
        } else {
            self.offset.clamp(0.0, c - self.view)
        };
    }

    pub fn scroll(&mut self, dx: f64) {
        self.offset += dx;
        self.clamp();
    }

    pub fn center(&mut self, i: usize) {
        if i < self.len() {
            let (x, w) = self.item(i);
            self.offset += x + w / 2.0 - self.view / 2.0;
            self.clamp();
        }
    }

    /// Position in the view and width of an item.
    pub fn item(&self, i: usize) -> (f64, f64) {
        (
            self.starts[i] - self.offset,
            self.starts[i + 1] - self.starts[i] - self.gap,
        )
    }

    /// Items that intersect the view widened by `margin` on both sides.
    pub fn visible(&self, margin: f64) -> std::ops::Range<usize> {
        let n = self.len();
        let (a, b) = (self.offset - margin, self.offset + self.view + margin);
        let first = self.starts[1..].partition_point(|end| end - self.gap <= a);
        let last = self.starts[..n].partition_point(|start| *start < b);
        first.min(last)..last
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(n: usize) -> Strip {
        let mut s = Strip::new(64., 8.);
        s.set_view(1000.);
        s.set_ratios((0..n).map(|_| 1.5), None);
        s
    }

    #[test]
    fn few_items_are_centered() {
        let s = strip(3);
        // 3 * 96 + 2 * 8 = 304
        assert_eq!(s.item(0), (348., 96.));
        assert_eq!(s.visible(0.), 0..3);
        assert_eq!(strip(0).visible(100.), 0..0);
    }

    #[test]
    fn visible_range_and_ends() {
        let mut s = strip(5000);
        assert_eq!(s.visible(0.), 0..10);
        s.center(2500);
        let r = s.visible(0.);
        assert!(r.contains(&2500) && r.len() <= 11);
        let (x, w) = s.item(2500);
        assert!((x + w / 2. - 500.).abs() < 1e-9);
        s.scroll(1e9);
        assert_eq!(s.visible(0.).end, 5000);
        let (x, w) = s.item(4999);
        assert_eq!(x + w, 1000.);
    }

    #[test]
    fn widening_keeps_places() {
        let mut s = strip(5000);
        s.center(100);
        let x = s.item(100).0;
        s.widen(1600.);
        assert_eq!(s.item(100).0, x + 300.);
        // At the start there is nothing to show on the left.
        s.center(0);
        s.widen(2000.);
        assert_eq!(s.item(0).0, 0.);
    }

    #[test]
    fn learning_a_width_keeps_the_anchor() {
        let mut s = strip(5000);
        s.center(100);
        let x = s.item(100).0;
        s.set_ratios((0..5000).map(|i| if i < 50 { 0.667 } else { 1.5 }), Some(100));
        assert!((s.item(100).0 - x).abs() < 1e-9);
    }
}
