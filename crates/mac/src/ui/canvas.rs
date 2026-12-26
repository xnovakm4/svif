//! Fields of the question about the canvas: its size, the place of the photo and the colour.

use super::widgets::*;
use super::*;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::Cell;
use svif_core::geom::Size;
use svif_core::lang::{fill, tr};
use svif_core::mark::COLORS;

const RATIOS: [(f64, f64); 4] = [(1.0, 1.0), (4.0, 3.0), (3.0, 2.0), (16.0, 9.0)];
const BORDERS: [f64; 3] = [2.0, 5.0, 10.0];
const PLACES: [&str; 9] = ["↖", "↑", "↗", "←", "•", "→", "↙", "↓", "↘"];

pub struct Fields {
    now: Size,
    w: Retained<NSTextField>,
    h: Retained<NSTextField>,
    presets: Retained<NSPopUpButton>,
    colors: Retained<NSPopUpButton>,
    places: Vec<Retained<NSButton>>,
    place: Cell<usize>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SvifCanvasForm"]
    #[ivars = Fields]
    pub struct CanvasForm;

    unsafe impl NSObjectProtocol for CanvasForm {}
    unsafe impl NSTextFieldDelegate for CanvasForm {}

    unsafe impl NSControlTextEditingDelegate for CanvasForm {
        #[unsafe(method(controlTextDidChange:))]
        fn changed(&self, _n: &NSNotification) {
            self.ivars().presets.selectItemAtIndex(0);
        }
    }

    impl CanvasForm {
        #[unsafe(method(svifPreset:))]
        fn preset(&self, _s: &AnyObject) {
            let v = self.ivars();
            if let Some(s) = preset(v.presets.indexOfSelectedItem(), v.now) {
                v.w.setStringValue(&ns(&s.w.to_string()));
                v.h.setStringValue(&ns(&s.h.to_string()));
            }
        }

        #[unsafe(method(svifPlace:))]
        fn place(&self, s: &NSButton) {
            self.choose_place(s.tag() as usize);
        }
    }
);

/// Always at least as large as the photo.
fn preset(i: isize, now: Size) -> Option<Size> {
    let i = usize::try_from(i - 1).ok()?;
    if let Some((a, b)) = RATIOS.get(i) {
        let (a, b) = if now.w < now.h { (b, a) } else { (a, b) };
        let k = (now.w / a).max(now.h / b);
        return Some(Size::new((a * k).round(), (b * k).round()));
    }
    let n = BORDERS.get(i - RATIOS.len())?;
    let d = (now.w.max(now.h) * n / 100.0).round().max(1.0) * 2.0;
    Some(Size::new(now.w + d, now.h + d))
}

fn number(f: &NSTextField) -> Option<f64> {
    let t: String = f.stringValue().to_string().split_whitespace().collect();
    t.parse::<u32>().ok().filter(|n| *n > 0).map(f64::from)
}

impl CanvasForm {
    pub fn new(mtm: MainThreadMarker, now: Size, color: Option<[u8; 3]>) -> Retained<CanvasForm> {
        let field = |v: f64, name: &str| {
            let f = NSTextField::textFieldWithString(&ns(&v.to_string()), mtm);
            f.setFont(Some(&digits(14.0, Weight::Regular)));
            f.setAlignment(NSTextAlignment::Right);
            f.setAccessibilityLabel(Some(&ns(name)));
            f
        };
        let popup = |names: Vec<String>, name: &str| {
            let zero = rect(0.0, 0.0, 10.0, 10.0);
            let p = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), zero, false);
            for n in names {
                p.addItemWithTitle(&ns(&n));
            }
            p.setAccessibilityLabel(Some(&ns(name)));
            p
        };
        let mut names = vec![tr().canvas_custom.to_string(), tr().canvas_square.into()];
        let ratio = |r: &(f64, f64)| fill(tr().canvas_ratio, &[("ratio", &format!("{}:{}", r.0, r.1))]);
        names.extend(RATIOS[1..].iter().map(ratio));
        names.extend(BORDERS.iter().map(|n| fill(tr().canvas_border, &[("n", n)])));
        let colors = popup(
            studio::color_names().map(String::from).to_vec(),
            tr().canvas_color,
        );
        let color = color.unwrap_or([255; 3]);
        let at = COLORS.iter().position(|c| *c == color).unwrap_or(6);
        colors.selectItemAtIndex(at as isize);
        let places = PLACES
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let b = unsafe { NSButton::buttonWithTitle_target_action(&ns(t), None, None, mtm) };
                b.setButtonType(NSButtonType::PushOnPushOff);
                b.setTag(i as isize);
                b.setAccessibilityLabel(Some(&ns(&format!("{} {t}", tr().canvas_place))));
                b
            })
            .collect();
        let f = CanvasForm::alloc(mtm).set_ivars(Fields {
            now,
            w: field(now.w, tr().width),
            h: field(now.h, tr().height),
            presets: popup(names, tr().canvas),
            colors,
            places,
            place: Cell::new(4),
        });
        let f: Retained<CanvasForm> = unsafe { msg_send![super(f), init] };
        let v = f.ivars();
        unsafe {
            v.presets.setTarget(Some(&f));
            v.presets.setAction(Some(sel!(svifPreset:)));
            for b in &v.places {
                b.setTarget(Some(&f));
                b.setAction(Some(sel!(svifPlace:)));
            }
            let d = ProtocolObject::from_ref(&*f);
            v.w.setDelegate(Some(d));
            v.h.setDelegate(Some(d));
        }
        f.choose_place(4);
        f
    }

    fn choose_place(&self, i: usize) {
        self.ivars().place.set(i);
        for (n, b) in self.ivars().places.iter().enumerate() {
            b.setState(if n == i {
                NSControlStateValueOn
            } else {
                NSControlStateValueOff
            });
        }
    }

    pub fn view(&self, mtm: MainThreadMarker) -> Retained<NSView> {
        let v = self.ivars();
        let all = Plain::new(mtm, rect(0.0, 0.0, 264.0, 222.0));
        let text = |s: &str, x: f64, y: f64, w: f64| {
            let l = label(mtm, &font(13.0, Weight::Regular), &NSColor::secondaryLabelColor());
            set_text(&l, s);
            l.setFrame(rect(x, y, w, 20.0));
            all.addSubview(&l);
        };
        v.presets.setFrame(rect(0.0, 0.0, 264.0, 26.0));
        v.w.setFrame(rect(2.0, 36.0, 112.0, 26.0));
        text("×", 126.0, 39.0, 14.0);
        v.h.setFrame(rect(148.0, 36.0, 112.0, 26.0));
        text(tr().canvas_place, 2.0, 74.0, 258.0);
        for (i, b) in v.places.iter().enumerate() {
            let (x, y) = ((i % 3) as f64, (i / 3) as f64);
            b.setFrame(rect(x * 44.0, 96.0 + y * 28.0, 42.0, 26.0));
            all.addSubview(b);
        }
        text(tr().canvas_color, 2.0, 194.0, 112.0);
        v.colors.setFrame(rect(118.0, 190.0, 146.0, 26.0));
        for s in [&*v.presets as &NSView, &v.w, &v.h, &v.colors] {
            all.addSubview(s);
        }
        all.into_super()
    }

    pub fn first(&self) -> &NSTextField {
        &self.ivars().w
    }

    /// The new picture in pixels of the present one, and the colour around.
    pub fn value(&self) -> Option<(Rect, [u8; 3])> {
        let v = self.ivars();
        let (w, h) = (number(&v.w)?, number(&v.h)?);
        let at = |i: usize, new: f64, now: f64| -((new - now) * i as f64 / 2.0).round() + 0.0;
        let i = v.place.get();
        let r = Rect::new(at(i % 3, w, v.now.w), at(i / 3, h, v.now.h), w, h);
        Some((r, COLORS[v.colors.indexOfSelectedItem().clamp(0, 7) as usize]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_only_add() {
        for now in [Size::new(6000., 4000.), Size::new(400., 1000.), Size::new(7., 7.)] {
            for i in 1..=(RATIOS.len() + BORDERS.len()) as isize {
                let s = preset(i, now).unwrap();
                assert!(s.w >= now.w && s.h >= now.h, "{i} {now:?} {s:?}");
            }
        }
        assert_eq!(preset(0, Size::new(5., 5.)), None);
        assert_eq!(preset(1, Size::new(60., 40.)), Some(Size::new(60., 60.)));
        assert_eq!(preset(8, Size::new(60., 40.)), None);
    }
}
