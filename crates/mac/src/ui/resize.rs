//! Fields of the question about a new size.

use super::widgets::*;
use super::*;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::*;
use objc2_foundation::*;
use svif_core::edit::{SIZES, fit_box, whole_size};
use svif_core::geom::Size;
use svif_core::lang::tr;

pub struct Fields {
    image: Size,
    now: Size,
    w: Retained<NSTextField>,
    h: Retained<NSTextField>,
    keep: Retained<NSButton>,
    presets: Retained<NSPopUpButton>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SvifResizeForm"]
    #[ivars = Fields]
    pub struct Form;

    unsafe impl NSObjectProtocol for Form {}
    unsafe impl NSTextFieldDelegate for Form {}

    unsafe impl NSControlTextEditingDelegate for Form {
        #[unsafe(method(controlTextDidChange:))]
        fn changed(&self, n: &NSNotification) {
            let v = self.ivars();
            v.presets.selectItemAtIndex(0);
            let me: *const NSTextField = &*v.h;
            let vertical = n.object().is_some_and(|o| std::ptr::eq(Retained::as_ptr(&o).cast(), me));
            self.follow(vertical);
        }
    }

    impl Form {
        #[unsafe(method(svifPreset:))]
        fn preset(&self, _s: &AnyObject) {
            self.choose_preset();
        }

        #[unsafe(method(svifKeep:))]
        fn keep(&self, _s: &AnyObject) {
            if self.ivars().presets.indexOfSelectedItem() > 2 {
                self.choose_preset();
            } else {
                self.follow(false);
            }
        }
    }
);

fn number(f: &NSTextField) -> Option<f64> {
    let t: String = f.stringValue().to_string().split_whitespace().collect();
    t.parse::<u32>().ok().map(f64::from)
}

impl Form {
    /// `image`: size without a change, `now`: the present one.
    pub fn new(mtm: MainThreadMarker, image: Size, now: Size) -> Retained<Form> {
        let field = |v: f64, name: &str| {
            let f = NSTextField::textFieldWithString(&NSString::from_str(&v.to_string()), mtm);
            f.setFont(Some(&digits(14.0, Weight::Regular)));
            f.setAlignment(NSTextAlignment::Right);
            f.setAccessibilityLabel(Some(&NSString::from_str(name)));
            f
        };
        let presets = NSPopUpButton::initWithFrame_pullsDown(
            NSPopUpButton::alloc(mtm),
            rect(0.0, 0.0, 10.0, 10.0),
            false,
        );
        for t in [tr().size_custom, tr().size_half, tr().size_quarter] {
            presets.addItemWithTitle(&NSString::from_str(t));
        }
        for (w, h) in SIZES {
            presets.addItemWithTitle(&NSString::from_str(&format!("{w} × {h}")));
        }
        let keep = unsafe { NSButton::checkboxWithTitle_target_action(&ns(tr().size_keep), None, None, mtm) };
        keep.setState(NSControlStateValueOn);
        let f = Form::alloc(mtm).set_ivars(Fields {
            image,
            now,
            w: field(now.w, tr().width),
            h: field(now.h, tr().height),
            keep,
            presets,
        });
        let f: Retained<Form> = unsafe { msg_send![super(f), init] };
        let v = f.ivars();
        unsafe {
            v.presets.setTarget(Some(&f));
            v.presets.setAction(Some(sel!(svifPreset:)));
            v.keep.setTarget(Some(&f));
            v.keep.setAction(Some(sel!(svifKeep:)));
            let d = ProtocolObject::from_ref(&*f);
            v.w.setDelegate(Some(d));
            v.h.setDelegate(Some(d));
        }
        f
    }

    pub fn view(&self, mtm: MainThreadMarker) -> Retained<NSView> {
        let v = self.ivars();
        let all = Plain::new(mtm, rect(0.0, 0.0, 264.0, 98.0));
        let x = label(mtm, &font(14.0, Weight::Regular), &NSColor::secondaryLabelColor());
        set_text(&x, "×");
        v.presets.setFrame(rect(0.0, 0.0, 264.0, 26.0));
        v.w.setFrame(rect(2.0, 36.0, 112.0, 26.0));
        x.setFrame(rect(126.0, 39.0, 14.0, 20.0));
        v.h.setFrame(rect(148.0, 36.0, 112.0, 26.0));
        v.keep.setFrame(rect(2.0, 74.0, 258.0, 20.0));
        for s in [&*v.presets as &NSView, &v.w, &x, &v.h, &v.keep] {
            all.addSubview(s);
        }
        all.into_super()
    }

    pub fn first(&self) -> &NSTextField {
        &self.ivars().w
    }

    fn choose_preset(&self) {
        let v = self.ivars();
        let i = v.presets.indexOfSelectedItem();
        let to = match i {
            1 => whole_size(Size::new(v.image.w / 2.0, v.image.h / 2.0)),
            2 => whole_size(Size::new(v.image.w / 4.0, v.image.h / 4.0)),
            i if i > 2 => {
                let b = SIZES[i as usize - 3];
                if v.keep.state() == NSControlStateValueOn {
                    fit_box(v.image, b)
                } else {
                    Size::new(b.0, b.1)
                }
            }
            _ => return,
        };
        v.w.setStringValue(&NSString::from_str(&to.w.to_string()));
        v.h.setStringValue(&NSString::from_str(&to.h.to_string()));
    }

    /// The other side follows the one being typed.
    fn follow(&self, vertical: bool) {
        let v = self.ivars();
        if v.keep.state() != NSControlStateValueOn {
            return;
        }
        let (from, to, k) = if vertical {
            (&v.h, &v.w, v.image.w / v.image.h)
        } else {
            (&v.w, &v.h, v.image.h / v.image.w)
        };
        let s = number(from).map_or(String::new(), |n| (n * k).round().max(1.0).to_string());
        to.setStringValue(&NSString::from_str(&s));
    }

    pub fn value(&self) -> Option<Size> {
        let v = self.ivars();
        Some(Size::new(number(&v.w)?, number(&v.h)?))
    }

    pub fn is_changed(&self) -> bool {
        self.value() != Some(self.ivars().now)
    }
}
