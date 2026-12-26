use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_app_kit::NSImage;
use objc2_foundation::{NSData, NSSize};

pub const PREV: &str = "M12.5 4 6.5 10l6 6";
pub const NEXT: &str = "m7.5 4 6 6-6 6";
pub const MINUS: &str = "M4.5 10h11";
pub const PLUS: &str = "M4.5 10h11M10 4.5v11";
pub const FIT: &str = "M3 5.5h14v9H3zM6.5 8h7v4h-7z";
pub const FILL: &str = "M3 5.5h14v9H3zM6 12l2-2M14 8l-2 2";
pub const LOCK: &str = "M5 9.5h10v7H5zM7 9.5V7a3 3 0 0 1 6 0v2.5";
pub const HELP: &str = "M7.4 7.6a2.7 2.7 0 1 1 3.9 2.4c-.9.5-1.3 1-1.3 2M10 15v.1";
pub const ROT_L: &str = "M4 4.5v4h4M4.4 8.5a6.3 6.3 0 1 1-.4 4";
pub const ROT_R: &str = "M16 4.5v4h-4M15.6 8.5a6.3 6.3 0 1 0 .4 4";
pub const TRASH: &str = "M4 6h12M8 6V4h4v2M5.5 6l.8 10.5h7.4L14.5 6M8.6 9v4.5M11.4 9v4.5";
pub const PIN: &str = "M7 3.5h6M8 3.5v5L5.5 12h9L12 8.5v-5M10 12v5";

pub const CROP: &str = "M6 2.5V14h11.5M2.5 6H14v11.5";
pub const RESIZE: &str = "M11.5 3.5h5v5M16.5 3.5l-6 6M8.5 16.5h-5v-5M3.5 16.5l6-6";
pub const SAVE: &str = "M10 3.5v9M6 9l4 4 4-4M4 16.5h12";
pub const PLAY: &str = "M7 4.5v11l8.5-5.5z";
pub const REVERT: &str = "M7.5 4 4 7.5 7.5 11M4 7.5h7.5a4 4 0 0 1 0 8H8";

fn svg(source: &str, size: f64) -> Option<Retained<NSImage>> {
    let i = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(source.as_bytes()))?;
    i.setSize(NSSize::new(size, size));
    Some(i)
}

pub fn icon(path: &str, color: &str, size: f64) -> Option<Retained<NSImage>> {
    svg(
        &format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 20 20"><path d="{path}" fill="none" stroke="{color}" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>"#
        ),
        size,
    )
}

pub fn app_icon(size: f64) -> Option<Retained<NSImage>> {
    svg(include_str!("../../../../assets/icon.svg"), size)
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_icon_loads() {
        use super::*;
        for p in [
            PREV, NEXT, MINUS, PLUS, FIT, FILL, LOCK, HELP, ROT_L, ROT_R, TRASH, PIN, CROP, RESIZE, SAVE,
            PLAY, REVERT,
        ] {
            assert!(icon(p, "#f4f4f4", 20.0).is_some(), "{p}");
        }
        assert!(app_icon(132.0).is_some());
    }
}
