//! Retouching and drawing over the photo, and the size of the canvas.

use super::*;
use crate::retouch::{Work, retouch};
use crate::ui::canvas::CanvasForm;
use crate::ui::studio::{INKS, Over, TOOLS, Tool};
use svif_core::edit::can_save;
use svif_core::geom::Affine;
use svif_core::mark::{COLORS, Figure, Mark, straight};
use svif_core::retouch::{Kind as Brush, Stroke};

/// How close to a mark or its grip the mouse takes hold of it, in points.
const REACH: f64 = 8.0;
/// Radius of brushes in points: on a photo zoomed in they are finer.
const BRUSH: (f64, f64) = (3.0, 160.0);
/// Lines and letters against the longer side of the picture.
const LINE: (f64, f64) = (0.0008, 0.04);
const LETTERS: (f64, f64) = (0.01, 0.3);

/// What stays set for the next photo.
pub(super) struct Tools {
    tool: Tool,
    /// Tools for drawing and retouching used last.
    last: (Tool, Tool),
    brush: f64,
    line: f64,
    letters: f64,
    ink: [u8; 3],
    filled: bool,
}

impl Default for Tools {
    fn default() -> Tools {
        Tools {
            tool: Tool::Heal,
            last: (Tool::Arrow, Tool::Heal),
            brush: 18.0,
            line: 0.005,
            letters: 0.045,
            ink: COLORS[0],
            filled: false,
        }
    }
}

impl Tools {
    pub(super) fn is_retouching(&self) -> bool {
        self.tool.is_brush()
    }
}

enum Drag {
    /// Points and the radius in pixels of the file.
    Paint(Brush, Vec<Point>, f64),
    /// The highest mark is being made. It is kept here until the mouse moves, because a click
    /// makes nothing and must not touch the history.
    New(Point, Option<Mark>),
    Move(usize, Arc<Mark>, Point),
    Pull(usize, Arc<Mark>, usize),
}

struct Typing {
    /// The text being changed, otherwise it is a new one.
    index: Option<usize>,
    /// The mark without its text.
    at: Point,
    place: Affine,
    width: f64,
}

pub(super) struct Studio {
    id: FileId,
    drag: Option<Drag>,
    /// The chosen mark.
    chosen: Option<usize>,
    typing: Option<Typing>,
    /// Where cloning takes from, in pixels of the file.
    source: Option<Point>,
    /// The way there, once the first stroke has set it.
    offset: Option<Point>,
    /// Healing that is not finished yet.
    waiting: Option<(Vec<Point>, f64)>,
}

/// The photo with its strokes.
pub(super) struct Retouched {
    key: Key,
    picture: Pic,
    /// Different for every change of the pixels.
    version: u64,
    done: Vec<Arc<Stroke>>,
    work: Option<Work>,
}

/// The mark being made now that the mouse went from `from` to `q`.
fn stretch(k: &mut Mark, from: Point, q: Point, shift: bool, least: f64) {
    match &mut k.figure {
        Figure::Pen(v) if shift => {
            v.truncate(1);
            v.push(straight(from, q, true));
        }
        Figure::Pen(v) => {
            if v.last().is_none_or(|l| l.distance(q) >= least) {
                v.push(q);
            }
        }
        Figure::Line(_, b) | Figure::Arrow(_, b) => *b = if shift { straight(from, q, true) } else { q },
        Figure::Box(r) | Figure::Oval(r) => {
            let to = if shift { straight(from, q, false) } else { q };
            *r = svif_core::mark::rect_of(from, to);
        }
        Figure::Text { .. } => {}
    }
}

fn along(t: f64, (a, b): (f64, f64)) -> f64 {
    a * (b / a).powf(t.clamp(0.0, 1.0))
}
fn place_in(v: f64, (a, b): (f64, f64)) -> f64 {
    ((v / a).ln() / (b / a).ln()).clamp(0.0, 1.0)
}

impl Model {
    /// The photo itself is what the user looks at, no tool is over it.
    pub(super) fn is_free(&self) -> bool {
        self.crop.is_none() && self.studio.is_none()
    }

    /// Something is just being typed or dragged.
    pub(super) fn is_drawing(&self) -> bool {
        self.studio
            .as_ref()
            .is_some_and(|s| s.typing.is_some() || s.drag.is_some())
    }

    /// A text being typed is shown by its field.
    pub(super) fn hidden_mark(&self) -> Option<usize> {
        self.studio.as_ref()?.typing.as_ref()?.index
    }

    fn current_edit(&self) -> Edit {
        self.list.current().map(|c| self.edit(c.id)).unwrap_or_default()
    }

    /// From pixels of the file to pixels of the result, and the size of the result.
    fn placement(&self) -> Option<(Affine, Size)> {
        let p = &self.shown.as_ref()?.picture;
        let e = self.current_edit();
        let out = e.result(p.orientation.apply(p.stored));
        Some((e.placement(p.stored, p.orientation), out))
    }

    fn chosen(&self) -> Option<(usize, Arc<Mark>)> {
        let i = self.studio.as_ref()?.chosen?;
        Some((i, self.current_edit().marks.get(i)?.clone()))
    }

    /// Position of the size slider.
    fn tool_size(&self) -> f64 {
        if let Some((_, m)) = self.chosen()
            && let Some((p, out)) = self.placement()
        {
            let w = m.width * m.place.then(p).growth() / out.w.max(out.h);
            return place_in(
                w,
                if matches!(m.figure, Figure::Text { .. }) {
                    LETTERS
                } else {
                    LINE
                },
            );
        }
        let t = &self.tools;
        match t.tool {
            Tool::Text => place_in(t.letters, LETTERS),
            b if b.is_brush() => place_in(t.brush, BRUSH),
            _ => place_in(t.line, LINE),
        }
    }
}

impl App {
    pub(super) fn is_in_studio(&self) -> bool {
        self.m.borrow().studio.is_some()
    }

    /// The same key opens the tools and puts them away.
    pub(super) fn toggle_studio(&'static self, brushes: bool) {
        let now = self.is_in_studio().then(|| self.m.borrow().tools.tool.is_brush());
        if now == Some(brushes) {
            return self.end_studio();
        }
        if !self.see_photo() {
            return;
        }
        if now.is_none() {
            self.cancel_input();
            self.end_adjust();
            let mut m = self.m.borrow_mut();
            let Some(id) = m.list.current().map(|c| c.id) else {
                return;
            };
            m.studio = Some(Studio {
                id,
                drag: None,
                chosen: None,
                typing: None,
                source: None,
                offset: None,
                waiting: None,
            });
        }
        let last = self.m.borrow().tools.last;
        self.choose_tool(if brushes { last.1 } else { last.0 });
        if now.is_none() {
            self.ui.help.view.setHidden(true);
            self.ui.studio.open(true);
            self.sync_panels();
            self.view_changed(0.0);
            self.refresh_text();
        }
    }

    pub(super) fn end_studio(&'static self) {
        if !self.is_in_studio() {
            return;
        }
        self.end_typing(true);
        self.studio_up();
        self.m.borrow_mut().studio = None;
        self.ui.studio.open(false);
        self.ui.studio.show(&Over::default());
        self.sync_panels();
        self.view_changed(0.0);
        self.refresh_text();
        self.refresh_strip();
        after(0.0, |a| a.check_files());
    }

    /// Another photo is on the screen.
    pub(super) fn check_studio(&'static self) {
        let gone = {
            let m = self.m.borrow();
            let id = m.list.current().map(|c| c.id);
            m.studio.as_ref().is_some_and(|s| Some(s.id) != id)
        };
        if gone {
            // What is being typed or dragged belongs to the previous one.
            self.drop_drag();
            self.end_typing(false);
            self.end_studio();
        }
    }

    fn drop_drag(&self) {
        let mut m = self.m.borrow_mut();
        if let Some(s) = &mut m.studio
            && s.drag.take().is_some()
        {
            m.dragging = false;
        }
    }

    /// The history went elsewhere, positions of marks are not the same.
    pub(super) fn forget_chosen(&'static self) {
        self.drop_drag();
        if let Some(s) = &mut self.m.borrow_mut().studio {
            (s.chosen, s.waiting) = (None, None);
        }
        self.sync_studio();
    }

    pub(super) fn sync_studio(&'static self) {
        let (tool, size, ink, filled) = {
            let m = self.m.borrow();
            if m.studio.is_none() {
                return;
            }
            let c = m.chosen();
            (
                m.tools.tool,
                m.tool_size(),
                c.as_ref().map_or(m.tools.ink, |c| c.1.color),
                c.as_ref().map_or(m.tools.filled, |c| c.1.filled),
            )
        };
        self.ui.studio.set(tool, size, ink, filled);
        self.draw_studio();
    }

    fn choose_tool(&'static self, t: Tool) {
        self.end_typing(true);
        {
            let mut m = self.m.borrow_mut();
            m.tools.tool = t;
            if t.is_brush() {
                m.tools.last.1 = t;
            } else {
                m.tools.last.0 = t;
            }
            if let Some(s) = &mut m.studio
                && t != Tool::Select
            {
                s.chosen = None;
            }
        }
        self.sync_studio();
        let source = self
            .m
            .borrow()
            .studio
            .as_ref()
            .is_some_and(|s| s.source.is_some());
        if t == Tool::Clone && !source {
            self.message(tr().clone_first, false);
        }
    }

    pub(super) fn run_studio(&'static self, c: Command) {
        if c == Command::StudioDone {
            return self.end_studio();
        }
        if !self.is_in_studio() {
            return;
        }
        if let Some((_, t, _)) = TOOLS.iter().find(|t| t.0 == c) {
            return self.choose_tool(*t);
        }
        if c == Command::Filled {
            let on = match self.m.borrow().chosen() {
                Some((_, m)) => !m.filled,
                None => !self.m.borrow().tools.filled,
            };
            self.m.borrow_mut().tools.filled = on;
            self.change_chosen(0, |m| m.filled = on);
        } else if let Some(i) = INKS.iter().position(|x| *x == c) {
            self.m.borrow_mut().tools.ink = COLORS[i];
            self.change_chosen(0, |m| m.color = COLORS[i]);
        }
        self.sync_studio();
        self.place_typing();
    }

    fn change_chosen(&'static self, gesture: u64, f: impl FnOnce(&mut Mark)) {
        let Some((i, _)) = self.m.borrow().chosen() else {
            return;
        };
        self.change(0.0, gesture, |e, _| f(Arc::make_mut(&mut e.marks[i])));
    }

    /// `v` is the position of the slider.
    pub fn tool_size_changed(&'static self, v: f64, done: bool) {
        let chosen = self.m.borrow().chosen().is_some();
        let g = if chosen { self.gesture(done) } else { 0 };
        self.set_tool_size(v, g);
    }

    fn set_tool_size(&'static self, v: f64, g: u64) {
        let chosen = self.m.borrow().chosen();
        if let Some((_, k)) = chosen {
            let Some((p, out)) = self.m.borrow().placement() else {
                return;
            };
            let letters = matches!(k.figure, Figure::Text { .. });
            let w = along(v, if letters { LETTERS } else { LINE }) * out.w.max(out.h);
            let w = w / k.place.then(p).growth();
            self.change_chosen(g, |m| {
                m.width = w;
                if let Figure::Text { text, size, .. } = &mut m.figure {
                    *size = marks::measure(text, w);
                }
            });
        }
        {
            let mut m = self.m.borrow_mut();
            match m.tools.tool {
                Tool::Text => m.tools.letters = along(v, LETTERS),
                t if t.is_brush() => m.tools.brush = along(v, BRUSH),
                Tool::Select => {}
                _ => m.tools.line = along(v, LINE),
            }
            let out = m.placement().map(|p| p.1);
            let letters = m.tools.letters;
            if let Some(t) = m.studio.as_mut().and_then(|s| s.typing.as_mut())
                && t.index.is_none()
                && let Some(out) = out
            {
                t.width = letters * out.w.max(out.h);
            }
        }
        self.sync_studio();
        self.place_typing();
    }

    /// Changes of one drag make one step of the history.
    fn gesture(&self, done: bool) -> u64 {
        let mut m = self.m.borrow_mut();
        if !std::mem::replace(&mut m.dragging, !done) {
            m.gesture += 1;
        }
        m.gesture
    }

    // ---- Pointing ---------------------------------------------------------------------------------

    fn over_bar(&self, p: Point) -> bool {
        ui::from_ns(self.ui.studio.bar.view.frame()).contains(p)
    }

    pub(super) fn studio_cursor(&self, p: Point) {
        self.draw_studio();
        if self.over_bar(p) {
            return NSCursor::arrowCursor().set();
        }
        let tool = self.m.borrow().tools.tool;
        match tool {
            Tool::Select => NSCursor::arrowCursor(),
            Tool::Text => NSCursor::IBeamCursor(),
            _ => NSCursor::crosshairCursor(),
        }
        .set();
    }

    /// `p` in points of the stage.
    pub(super) fn studio_down(&'static self, p: Point, option: bool, clicks: isize) {
        if self
            .m
            .borrow()
            .studio
            .as_ref()
            .is_some_and(|s| s.typing.is_some())
        {
            // This click only finished the text.
            return self.end_typing(true);
        }
        let (q, slop) = self.on_image(p, REACH);
        let (place, out, tool, scale) = {
            let m = self.m.borrow();
            let Some((place, out)) = m.placement() else { return };
            let k = m.display.as_ref().map_or(1.0, |d| d.scale) / m.view.zoom();
            (place, out, m.tools.tool, k)
        };
        let file = place.inverse().apply(q);
        if tool.is_brush() {
            return self.brush_down(tool, file, scale / place.growth(), option);
        }
        // What is chosen comes first, then whatever lies under the cursor.
        let taken = {
            let m = self.m.borrow();
            let near = |k: &Mark| {
                let back = k.place.then(place).inverse();
                (back.apply(q), slop * back.growth())
            };
            let chosen = m.chosen();
            let grip = chosen.as_ref().and_then(|(i, k)| {
                let (at, slop) = near(k);
                let g = k.grips().iter().position(|g| g.distance(at) <= slop * 1.3)?;
                Some(Drag::Pull(*i, k.clone(), g))
            });
            let hit = |k: &Arc<Mark>| {
                let (at, slop) = near(k);
                k.hit(at, slop)
            };
            grip.or_else(|| {
                let (i, k) = chosen.filter(|c| hit(&c.1))?;
                Some(Drag::Move(i, k, q))
            })
            .or_else(|| {
                let e = m.current_edit();
                let text = |k: &Arc<Mark>| matches!(k.figure, Figure::Text { .. });
                let any = tool == Tool::Select || clicks == 2 && tool != Tool::Pen;
                let i = e
                    .marks
                    .iter()
                    .rposition(|k| hit(k) && (any || tool == Tool::Text && text(k)))?;
                Some(Drag::Move(i, e.marks[i].clone(), q))
            })
        };
        if let Some(d) = taken {
            let (Drag::Move(i, ..) | Drag::Pull(i, ..)) = d else {
                return;
            };
            let text = match &d {
                Drag::Move(_, k, _) => matches!(k.figure, Figure::Text { .. }),
                _ => false,
            };
            let mut m = self.m.borrow_mut();
            let Some(s) = &mut m.studio else { return };
            s.chosen = Some(i);
            if text && (clicks == 2 || tool == Tool::Text) {
                drop(m);
                return self.start_typing(Some(i), q);
            }
            s.drag = Some(d);
            drop(m);
            return self.sync_studio();
        }
        if let Some(s) = &mut self.m.borrow_mut().studio {
            s.chosen = None;
        }
        match tool {
            Tool::Select => {}
            Tool::Text => return self.start_typing(None, q),
            _ => {
                let figure = match tool {
                    Tool::Pen => Figure::Pen(vec![q]),
                    Tool::Line => Figure::Line(q, q),
                    Tool::Arrow => Figure::Arrow(q, q),
                    Tool::Box => Figure::Box(Rect::new(q.x, q.y, 0.0, 0.0)),
                    _ => Figure::Oval(Rect::new(q.x, q.y, 0.0, 0.0)),
                };
                let k = {
                    let m = self.m.borrow();
                    Mark {
                        figure,
                        place: place.inverse(),
                        width: m.tools.line * out.w.max(out.h),
                        color: m.tools.ink,
                        filled: m.tools.filled,
                    }
                };
                if let Some(s) = &mut self.m.borrow_mut().studio {
                    s.drag = Some(Drag::New(q, Some(k)));
                }
            }
        }
        self.sync_studio();
    }

    /// `k`: pixels of the file in one point.
    fn brush_down(&'static self, tool: Tool, at: Point, k: f64, option: bool) {
        let brush = match tool {
            Tool::Heal => Brush::Heal,
            Tool::Clone => Brush::Clone,
            _ => Brush::RedEye,
        };
        if brush == Brush::Clone {
            let mut m = self.m.borrow_mut();
            let Some(s) = &mut m.studio else { return };
            if option {
                (s.source, s.offset) = (Some(at), None);
                drop(m);
                self.draw_studio();
                return self.hud(tr().clone_set);
            }
            let Some(source) = s.source else {
                drop(m);
                return self.message(tr().clone_first, false);
            };
            let o = Point::new((source.x - at.x).round(), (source.y - at.y).round());
            s.offset.get_or_insert(o);
        }
        let radius = {
            let mut m = self.m.borrow_mut();
            let r = (m.tools.brush * k).max(1.0);
            if let Some(s) = &mut m.studio {
                s.drag = Some(Drag::Paint(brush, vec![at], r));
            }
            r
        };
        if brush == Brush::Clone {
            let g = self.gesture(false);
            self.paint(brush, vec![at], radius, g, true);
        }
        self.draw_studio();
    }

    /// Adds a stroke, or makes the one being painted longer.
    fn paint(&'static self, kind: Brush, points: Vec<Point>, radius: f64, gesture: u64, new: bool) {
        let from = match (&self.m.borrow().studio, kind) {
            (Some(s), Brush::Clone) => s.offset,
            _ => None,
        };
        let s = Arc::new(Stroke {
            kind,
            points,
            radius,
            from,
        });
        self.change(0.0, gesture, |e, _| {
            if !new {
                e.strokes.pop();
            }
            e.strokes.push(s);
        });
    }

    pub(super) fn studio_drag(&'static self, p: Point, shift: bool) {
        self.m.borrow_mut().cursor = p;
        let (q, least) = self.on_image(p, 1.0);
        enum Do {
            Nothing,
            Clone(Vec<Point>, f64),
            Start(Mark),
            Shape(Point),
            Mark(usize, Mark),
        }
        let what = {
            let mut m = self.m.borrow_mut();
            let Some((place, _)) = m.placement() else { return };
            let back = place.inverse();
            let Some(s) = &mut m.studio else { return };
            match &mut s.drag {
                None => Do::Nothing,
                Some(Drag::Paint(kind, v, r)) => {
                    let at = back.apply(q);
                    // Closer points would change nothing.
                    let far = v.last().is_none_or(|l| l.distance(at) >= *r / 6.0);
                    if far && *kind != Brush::RedEye {
                        v.push(at);
                        if *kind == Brush::Clone {
                            Do::Clone(v.clone(), *r)
                        } else {
                            Do::Nothing
                        }
                    } else {
                        Do::Nothing
                    }
                }
                Some(Drag::New(from, first)) => match first {
                    None => Do::Shape(*from),
                    Some(k) => {
                        let mut n = k.clone();
                        stretch(&mut n, *from, q, shift, least);
                        // Four points are the same limit as when the button goes up.
                        let still = match &n.figure {
                            Figure::Pen(v) => v.len() < 2,
                            _ => n.is_tiny(least * 4.0),
                        };
                        if still {
                            Do::Nothing
                        } else {
                            *first = None;
                            Do::Start(n)
                        }
                    }
                },
                Some(Drag::Move(i, k, from)) => {
                    let back = k.place.then(place).inverse();
                    let (a, b) = (back.apply(*from), back.apply(q));
                    let mut n = (**k).clone();
                    n.shift(b.x - a.x, b.y - a.y);
                    Do::Mark(*i, n)
                }
                Some(Drag::Pull(i, k, g)) => {
                    let at = k.place.then(place).inverse().apply(q);
                    let mut n = k.pulled(*g, at, shift);
                    if let Figure::Text { text, size, .. } = &mut n.figure {
                        // Larger letters are not just stretched small ones.
                        *size = marks::measure(text, n.width);
                    }
                    Do::Mark(*i, n)
                }
            }
        };
        match what {
            Do::Nothing => {}
            Do::Clone(v, r) => {
                let g = self.gesture(false);
                self.paint(Brush::Clone, v, r, g, false);
            }
            Do::Start(k) => {
                let g = self.gesture(false);
                self.change(0.0, g, |e, _| e.marks.push(Arc::new(k)));
            }
            Do::Shape(from) => {
                let g = self.gesture(false);
                self.change(0.0, g, |e, _| {
                    let Some(k) = e.marks.last_mut().map(Arc::make_mut) else {
                        return;
                    };
                    stretch(k, from, q, shift, least);
                });
            }
            Do::Mark(i, k) => {
                let g = self.gesture(false);
                self.change(0.0, g, |e, _| {
                    if let Some(m) = e.marks.get_mut(i) {
                        *m = Arc::new(k);
                    }
                });
            }
        }
        self.draw_studio();
    }

    pub(super) fn studio_up(&'static self) {
        let least = self.on_image(Point::default(), 4.0).1;
        let drag = self.m.borrow_mut().studio.as_mut().and_then(|s| s.drag.take());
        let Some(drag) = drag else { return };
        match drag {
            Drag::Paint(Brush::Clone, ..) => {}
            Drag::Paint(kind, v, r) => {
                if let Some(s) = &mut self.m.borrow_mut().studio {
                    s.waiting = (kind == Brush::Heal).then(|| (v.clone(), r));
                }
                self.paint(kind, v, r, 0, true);
            }
            Drag::New(_, Some(k)) => {
                // A click with the pen makes a dot.
                if matches!(k.figure, Figure::Pen(_)) {
                    self.change(0.0, 0, |e, _| e.marks.push(Arc::new(k)));
                }
            }
            Drag::New(_, None) => {
                let g = self.m.borrow().gesture;
                let last = self.m.borrow().current_edit().marks.last().cloned();
                let tiny = last.is_none_or(|k| k.is_tiny(least));
                if tiny {
                    self.change(0.0, g, |e, _| {
                        e.marks.pop();
                    });
                } else {
                    let mut m = self.m.borrow_mut();
                    let n = m.current_edit().marks.len();
                    let pen = m.tools.tool == Tool::Pen;
                    if let Some(s) = &mut m.studio {
                        // The next line of a pen often starts on the previous one.
                        s.chosen = (!pen).then_some(n - 1);
                    }
                }
            }
            Drag::Move(..) | Drag::Pull(..) => {}
        }
        self.m.borrow_mut().dragging = false;
        self.touch();
        self.sync_studio();
    }

    /// All keys belong to the tools while they are open, except for those of a text.
    pub(super) fn studio_key(&'static self, e: &NSEvent) {
        use Command::*;
        // Keys work with what is finished, a drag would go on with something else.
        self.studio_up();
        let t = e.timestamp();
        // Repeats of a key held down are one step of the history.
        let g = {
            let mut m = self.m.borrow_mut();
            m.gesture += !e.isARepeat() as u64;
            m.gesture
        };
        let step = if e.modifierFlags().contains(NSEventModifierFlags::Shift) {
            10.0
        } else {
            1.0
        };
        let go = |x: f64, y: f64| self.studio_arrow(x, y, step, t, g);
        let size = |d: f64| {
            let v = self.m.borrow().tool_size() + d;
            self.set_tool_size(v.clamp(0.0, 1.0), g);
        };
        match e.keyCode() {
            123 => go(-1.0, 0.0),
            124 => go(1.0, 0.0),
            125 => go(0.0, 1.0),
            126 => go(0.0, -1.0),
            24 | 69 => self.run(ZoomIn, t),
            27 | 78 => self.run(ZoomOut, t),
            // Brackets by their position.
            33 => size(-0.04),
            30 => size(0.04),
            _ if e.isARepeat() => {}
            51 | 117 => self.remove_chosen(),
            36 | 76 | 53 => self.end_studio(),
            k => {
                if let Some(i) = [18, 19, 20, 21, 23, 22, 26, 28, 25, 29]
                    .iter()
                    .position(|x| *x == k)
                {
                    return self.run_studio(TOOLS[i].0);
                }
                let c = e
                    .charactersIgnoringModifiers()
                    .map(|s| s.to_string().to_lowercase());
                match c.as_deref() {
                    Some("a") => self.run(Full, t),
                    Some("b") => self.run(Fit, t),
                    Some("v") => self.run(Fill, t),
                    Some("x") => self.run(FitWidth, t),
                    Some("y") => self.run(FitHeight, t),
                    Some("j") => self.toggle_studio(true),
                    Some("n") => self.toggle_studio(false),
                    _ => {}
                }
            }
        }
    }

    fn remove_chosen(&'static self) {
        let Some((i, _)) = self.m.borrow().chosen() else {
            return;
        };
        self.change(0.0, 0, |e, _| {
            e.marks.remove(i);
        });
        self.forget_chosen();
    }

    /// Moves the chosen mark, otherwise the view.
    fn studio_arrow(&'static self, x: f64, y: f64, step: f64, t: f64, g: u64) {
        let chosen = self.m.borrow().chosen();
        if let Some((i, k)) = chosen {
            let Some((place, _)) = self.m.borrow().placement() else {
                return;
            };
            let one = self.on_image(Point::default(), 1.0).1 * step;
            let back = k.place.then(place).inverse();
            let (a, b) = (
                back.apply(Point::default()),
                back.apply(Point::new(x * one, y * one)),
            );
            self.change(0.0, g, |e, _| {
                Arc::make_mut(&mut e.marks[i]).shift(b.x - a.x, b.y - a.y);
            });
            self.touch();
            return self.draw_studio();
        }
        {
            let mut m = self.m.borrow_mut();
            let (s, k) = (m.view.screen(), m.cfg.key_pan);
            m.view.pan(-x * s.w * k, -y * s.h * k);
        }
        self.view_changed(t);
    }

    // ---- Text -------------------------------------------------------------------------------------

    /// `q` is where a new text starts, in pixels of the result.
    fn start_typing(&'static self, index: Option<usize>, q: Point) {
        let text = {
            let mut m = self.m.borrow_mut();
            let Some((place, out)) = m.placement() else { return };
            let old = index.and_then(|i| m.current_edit().marks.get(i).cloned());
            let (t, text) = match old.as_deref() {
                Some(Mark {
                    figure: Figure::Text { at, text, .. },
                    place,
                    width,
                    color,
                    ..
                }) => {
                    m.tools.ink = *color;
                    let t = Typing {
                        index,
                        at: *at,
                        place: *place,
                        width: *width,
                    };
                    (t, text.clone())
                }
                _ => {
                    let width = m.tools.letters * out.w.max(out.h);
                    let t = Typing {
                        index: None,
                        // The click is in the middle of the line.
                        at: Point::new(q.x, q.y - width * 0.6),
                        place: place.inverse(),
                        width,
                    };
                    (t, String::new())
                }
            };
            let Some(s) = &mut m.studio else { return };
            (s.typing, s.chosen) = (Some(t), None);
            text
        };
        let f = &self.ui.studio.field;
        f.setStringValue(&ns(&text));
        f.setHidden(false);
        self.place_typing();
        self.ui.window.makeFirstResponder(Some(f));
        self.sync_studio();
        self.picture_changed(0.0);
    }

    pub(super) fn place_typing(&self) {
        let (at, size, ink) = {
            let m = self.m.borrow();
            let Some(t) = m.studio.as_ref().and_then(|s| s.typing.as_ref()) else {
                return;
            };
            let Some((place, _)) = m.placement() else { return };
            let to = t.place.then(place);
            let (at, z) = self.on_stage(&m, to.apply(t.at));
            (at, (t.width * to.growth() * z).max(2.0), m.tools.ink)
        };
        self.ui.studio.place_field(at, size, ink);
    }

    /// Whether this is the field over the photo, and not the one for searching.
    pub fn is_typed_in(&self, c: &NSControl) -> bool {
        let f: &NSControl = &self.ui.studio.field;
        std::ptr::eq(f, c)
    }

    pub fn typed(&'static self) {
        self.place_typing();
    }

    /// Enter ends the text, with Shift or Option it makes a new line. Esc drops it.
    pub fn typing_command(&'static self, t: &NSTextView, s: objc2::runtime::Sel) -> bool {
        if s == sel!(insertTab:) || s == sel!(insertBacktab:) {
            // The keyboard stays with the text.
            return true;
        }
        let cancel = s == sel!(cancelOperation:);
        if !cancel && s != sel!(insertNewline:) {
            return false;
        }
        let e = NSApplication::sharedApplication(self.mtm).currentEvent();
        let shift = e.is_some_and(|e| e.modifierFlags().contains(NSEventModifierFlags::Shift));
        if shift && !cancel {
            unsafe { t.insertNewlineIgnoringFieldEditor(None) };
        } else {
            self.end_typing(!cancel);
        }
        true
    }

    pub fn end_typing(&'static self, keep: bool) {
        let t = self.m.borrow_mut().studio.as_mut().and_then(|s| s.typing.take());
        let Some(t) = t else { return };
        let f = &self.ui.studio.field;
        let text = f.stringValue().to_string();
        let text = text.trim_end().to_string();
        self.ui.window.makeFirstResponder(Some(&self.ui.stage));
        f.setHidden(true);
        if keep {
            let ink = self.m.borrow().tools.ink;
            let empty = text.trim().is_empty();
            let k = Arc::new(Mark {
                figure: Figure::Text {
                    at: t.at,
                    size: marks::measure(&text, t.width),
                    text,
                },
                place: t.place,
                width: t.width,
                color: ink,
                filled: false,
            });
            let mut chosen = None;
            self.change(0.0, 0, |e, _| match t.index {
                Some(i) if i >= e.marks.len() => {}
                Some(i) if empty => {
                    e.marks.remove(i);
                }
                Some(i) => {
                    e.marks[i] = k;
                    chosen = Some(i);
                }
                None if empty => {}
                None => {
                    e.marks.push(k);
                    chosen = Some(e.marks.len() - 1);
                }
            });
            if let Some(s) = &mut self.m.borrow_mut().studio {
                s.chosen = chosen;
            }
        }
        self.sync_studio();
        self.picture_changed(0.0);
    }

    // ---- What is over the photo ---------------------------------------------------------------------

    /// A place in the result as points of the stage, and how many points a pixel has.
    fn on_stage(&self, m: &Model, q: Point) -> (Point, f64) {
        let (k, top) = m.display.as_ref().map_or((1.0, 0.0), |d| (d.scale, d.image_top));
        let (v, z) = (m.view.draw_rect(), m.view.zoom() / k);
        (Point::new(v.x / k + q.x * z, v.y / k + top + q.y * z), z)
    }

    pub(super) fn draw_studio(&self) {
        let over = {
            let m = self.m.borrow();
            let Some(s) = &m.studio else { return };
            let Some((place, _)) = m.placement() else { return };
            let to = |p: Point| self.on_stage(&m, place.apply(p)).0;
            let z = self.on_stage(&m, Point::default()).1;
            let tool = m.tools.tool;
            let mut o = Over::default();
            let c = m.cursor;
            let inside = c.x >= 0.0 && !self.over_bar(c);
            if tool.is_brush() && inside {
                o.ring = Some((c, m.tools.brush));
            }
            let line = match &s.drag {
                Some(Drag::Paint(kind, v, r)) if *kind != Brush::Clone => Some((v, r)),
                _ => s.waiting.as_ref().map(|w| (&w.0, &w.1)),
            };
            o.path = line.map(|(v, r)| {
                let v = v.iter().map(|p| to(*p)).collect();
                (v, r * 2.0 * place.growth() * z)
            });
            if tool == Tool::Clone {
                o.source = match s.offset {
                    Some(d) if inside => {
                        let q = self.image_pixels_in(&m, c);
                        let f = place.inverse().apply(q);
                        Some(to(Point::new(f.x + d.x, f.y + d.y)))
                    }
                    Some(_) => None,
                    None => s.source.map(to),
                };
            }
            if let Some((_, k)) = m.chosen() {
                let t = k.place.then(place);
                let at = |p: Point| self.on_stage(&m, t.apply(p)).0;
                let b = k.bounds();
                let corners = [
                    (b.x, b.y),
                    (b.right(), b.y),
                    (b.right(), b.bottom()),
                    (b.x, b.bottom()),
                ];
                o.frame = Some((
                    corners.map(|(x, y)| at(Point::new(x, y))),
                    k.grips().into_iter().map(at).collect(),
                ));
            }
            o
        };
        self.ui.studio.show(&over);
        self.place_typing();
    }

    /// Points of the stage as pixels of the result.
    fn image_pixels_in(&self, m: &Model, p: Point) -> Point {
        let (k, top) = m.display.as_ref().map_or((1.0, 0.0), |d| (d.scale, d.image_top));
        let (v, z) = (m.view.draw_rect(), m.view.zoom());
        Point::new((p.x * k - v.x) / z, ((p.y - top) * k - v.y) / z)
    }

    // ---- Pixels -------------------------------------------------------------------------------------

    /// The picture to draw and its version. When its strokes are not painted yet, that starts in
    /// the background and what there is so far is shown.
    pub(super) fn retouched(
        &self,
        s: &Shown,
        edit: &Edit,
        slot: &mut Option<Retouched>,
        busy: &mut bool,
    ) -> (Pic, u64) {
        if edit.strokes.is_empty() {
            *slot = None;
            return (s.picture.clone(), 0);
        }
        let ready = slot
            .as_ref()
            .is_some_and(|r| r.key == s.key && r.done == edit.strokes);
        if !ready && !std::mem::replace(busy, true) {
            let work = slot
                .as_mut()
                .filter(|r| r.key == s.key)
                .and_then(|r| r.work.take());
            self.start_retouch(s.key, s.picture.clone(), work, edit.strokes.clone());
        }
        match slot {
            Some(r) if r.key.0 == s.key.0 => (r.picture.clone(), r.version),
            _ => (s.picture.clone(), 0),
        }
    }

    fn start_retouch(&self, key: Key, picture: Pic, work: Option<Work>, strokes: Vec<Arc<Stroke>>) {
        let gpu = self.canvas.gpu.clone();
        in_background(move || {
            let d = retouch(&gpu, &picture, work, &strokes);
            on_main(move |a| a.retouch_done(key, picture, strokes, d));
        });
    }

    fn retouch_done(
        &'static self,
        key: Key,
        picture: Pic,
        strokes: Vec<Arc<Stroke>>,
        d: Option<crate::retouch::Done>,
    ) {
        let failed = d.is_none();
        let (visible, healed) = {
            let mut m = self.m.borrow_mut();
            let m = &mut *m;
            m.retouching = false;
            let path = m
                .list
                .position(key.0)
                .map(|i| m.list.entries()[i].file.path.clone());
            if let (Some(d), Some(path)) = (&d, &path) {
                for (i, _) in &d.found {
                    m.replace_stroke(path, &strokes[*i], &d.work.done()[*i]);
                }
            }
            if m.visible && m.shown.as_ref().is_some_and(|s| s.key == key) {
                static VERSIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
                m.retouched = Some(match d {
                    Some(d) => Retouched {
                        key,
                        picture: d.picture,
                        version: VERSIONS.fetch_add(1, Ordering::Relaxed),
                        done: d.work.done().to_vec(),
                        work: Some(d.work),
                    },
                    // There is no point in trying the same again.
                    None => Retouched {
                        key,
                        picture,
                        version: 0,
                        done: strokes,
                        work: None,
                    },
                });
                m.refined = None;
            }
            if let Some(s) = &mut m.studio {
                s.waiting = None;
            }
            (m.visible, std::mem::take(&mut m.healed))
        };
        // Nothing is drawn while nobody looks, coming back does that.
        if visible {
            if failed {
                self.message(tr().edit_failed, false);
            }
            // The next strokes may start here, and what waits then waits for them too.
            self.picture_changed(0.0);
        }
        for f in healed {
            f(self);
        }
    }

    pub(super) fn once_healed(&self, f: impl FnOnce(&'static App) + 'static) {
        self.m.borrow_mut().healed.push(Box::new(f));
    }

    // ---- Canvas -------------------------------------------------------------------------------------

    pub(super) fn ask_canvas(&'static self) {
        if !self.see_photo() {
            return;
        }
        let (now, id, edit) = {
            let m = self.m.borrow();
            let (Some((_, now)), Some(id)) = (m.placement(), m.list.current().map(|c| c.id)) else {
                return;
            };
            (now, id, m.edit(id))
        };
        let form = CanvasForm::new(self.mtm, now, edit.canvas);
        let a = NSAlert::new(self.mtm);
        a.setMessageText(&ns(tr().canvas));
        a.setInformativeText(&ns(&fill(tr().size_now, &[("w", &now.w), ("h", &now.h)])));
        a.setAccessoryView(Some(&form.view(self.mtm)));
        a.addButtonWithTitle(&ns(tr().canvas_apply));
        a.addButtonWithTitle(&ns(tr().cancel))
            .setKeyEquivalent(ns_string!("\u{1b}"));
        a.layout();
        a.window().setInitialFirstResponder(Some(form.first()));
        self.sheet(&a, move |i| {
            if i != 0 {
                return;
            }
            // A save that ended meanwhile takes the changes away.
            let same = with(|a| {
                let m = a.m.borrow();
                m.list.current().is_some_and(|c| c.id == id) && m.edit(id).same_work(&edit)
            });
            if same != Some(true) {
                with(|a| a.message(tr().photo_changed, false));
                return;
            }
            match form.value().filter(|v| can_save(Size::new(v.0.w, v.0.h))) {
                Some((r, color)) => with(|a| a.canvas_to(r, color)),
                None => with(|a| a.message(tr().size_wrong, false)),
            };
        });
    }

    pub(super) fn canvas_to(&'static self, r: Rect, color: [u8; 3]) {
        if self.change(0.0, 0, |e, image| e.extend(r, color, image)) {
            self.hud(&format!("{} × {}", r.w, r.h));
        }
    }
}

#[cfg(feature = "selftest")]
impl App {
    pub fn studio_for_test(&self) -> (Edit, bool, bool, bool) {
        let m = self.m.borrow();
        let e = m.current_edit();
        let ready = m.retouched.as_ref().is_some_and(|r| r.done == e.strokes);
        (
            e,
            m.studio.is_some(),
            ready && !m.retouching,
            m.studio.as_ref().is_some_and(|s| s.typing.is_some()),
        )
    }
    pub fn studio_field(&self) -> &NSTextField {
        &self.ui.studio.field
    }
    /// Points of the stage for a place in the result, 0 to 1.
    pub fn spot_for_test(&self, u: f64, v: f64) -> Point {
        let m = self.m.borrow();
        let out = m.view.image();
        self.on_stage(&m, Point::new(u * out.w, v * out.h)).0
    }
    pub fn canvas_for_test(&'static self, r: Rect, color: [u8; 3]) {
        self.canvas_to(r, color);
    }
}
