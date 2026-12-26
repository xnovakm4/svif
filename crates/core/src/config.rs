//! Every tunable number in one place, plus a tiny `key = value` file format.

use crate::list::SortBy;
use std::fmt::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollDevice {
    Auto,
    Mouse,
    Trackpad,
}

impl Value for SortBy {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "name" => Some(Self::Name),
            "date" => Some(Self::Date),
            "size" => Some(Self::Size),
            "type" => Some(Self::Type),
            _ => None,
        }
    }
    fn show(&self) -> String {
        match self {
            Self::Name => "name",
            Self::Date => "date",
            Self::Size => "size",
            Self::Type => "type",
        }
        .into()
    }
}

trait Value: Sized {
    fn parse(s: &str) -> Option<Self>;
    fn show(&self) -> String;
}

impl Value for f64 {
    fn parse(s: &str) -> Option<Self> {
        s.parse().ok().filter(|v: &f64| v.is_finite() && *v >= 0.0)
    }
    fn show(&self) -> String {
        self.to_string()
    }
}

impl Value for bool {
    fn parse(s: &str) -> Option<Self> {
        s.parse().ok()
    }
    fn show(&self) -> String {
        self.to_string()
    }
}

impl Value for ScrollDevice {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "auto" => Some(Self::Auto),
            "mouse" => Some(Self::Mouse),
            "trackpad" => Some(Self::Trackpad),
            _ => None,
        }
    }
    fn show(&self) -> String {
        match self {
            Self::Auto => "auto",
            Self::Mouse => "mouse",
            Self::Trackpad => "trackpad",
        }
        .into()
    }
}

macro_rules! config {
    ($($(#[doc = $doc:literal])* $name:ident: $ty:ty = $def:expr;)*) => {
        /// Lengths are in points, durations in seconds, speeds in points per second.
        #[derive(Clone, Debug, PartialEq)]
        pub struct Config { $($(#[doc = $doc])* pub $name: $ty,)* }

        impl Default for Config {
            fn default() -> Self { Self { $($name: $def,)* } }
        }

        impl Config {
            /// Unknown keys and invalid values are ignored, so an old file never blocks a start.
            pub fn parse(text: &str) -> Self {
                let mut c = Self::default();
                for line in text.lines() {
                    let line = line.split('#').next().unwrap_or("");
                    let Some((k, v)) = line.split_once('=') else { continue };
                    let (k, v) = (k.trim(), v.trim());
                    match k {
                        $(stringify!($name) => if let Some(v) = <$ty as Value>::parse(v) { c.$name = v },)*
                        _ => {}
                    }
                }
                c.sanitize();
                c
            }

            /// Values equal to the default are written as comments, so later default changes apply.
            pub fn to_text(&self) -> String {
                let d = Self::default();
                let mut s = String::from("# Svif settings. Lengths are in points, durations in seconds.\n# Remove the leading # to override a default.\n");
                $(
                    $(let _ = write!(s, "\n#{}", $doc);)*
                    let mark = if self.$name == d.$name { "# " } else { "" };
                    let _ = writeln!(s, "\n{mark}{} = {}", stringify!($name), Value::show(&self.$name));
                )*
                s
            }
        }
    };
}

config! {
    /// Swap the wheel roles: plain wheel zooms, Cmd+wheel browses.
    wheel_zooms: bool = false;
    /// auto, mouse or trackpad. Use it when a mouse is mistaken for a trackpad.
    scroll_device: ScrollDevice = ScrollDevice::Auto;
    /// Memory limit for decoded images in GiB.
    memory_cap_gib: f64 = 4.0;
    /// Details of the photo in the upper left corner of the full screen.
    photo_text: bool = true;
    /// Size of thumbnails in the browser.
    grid_size: f64 = 180.0;
    /// Order of files: name, date, size or type.
    sort_by: SortBy = SortBy::Name;
    sort_descending: bool = false;
    /// Look for a new version once a day. Nothing is installed without asking.
    update_check: bool = true;
    /// Blur the image behind the panels.
    panel_blur: bool = true;
    /// Trigger zone at an edge where the cursor stops.
    hard_zone: f64 = 2.0;
    hard_dwell: f64 = 0.050;
    /// Trigger zone at an edge shared with another display.
    shared_zone: f64 = 32.0;
    shared_dwell: f64 = 0.100;
    shared_max_speed: f64 = 900.0;
    /// A panel opens when the cursor passes to another display, and waits this long for its
    /// return. 0 turns it off.
    shared_return: f64 = 1.0;
    /// Kept free at each corner for the macOS hot corners.
    corner: f64 = 40.0;
    panel_in: f64 = 0.120;
    panel_out: f64 = 0.100;
    close_delay: f64 = 0.250;
    close_margin: f64 = 24.0;
    /// No panel opens this long after the viewer appears.
    open_guard: f64 = 0.300;
    click_time: f64 = 0.200;
    click_slop: f64 = 4.0;
    zoom_step: f64 = 1.25;
    min_zoom: f64 = 0.05;
    max_zoom: f64 = 32.0;
    /// From this zoom up pixels are drawn as sharp squares.
    pixel_zoom: f64 = 3.0;
    /// Pause after which the zoomed image is resampled in full quality.
    refine_delay: f64 = 0.100;
    /// Pause after the last key repeat before full decoding starts.
    hold_delay: f64 = 0.100;
    /// How long a held key waits for the current image before moving on.
    hold_patience: f64 = 0.120;
    /// Finger travel that turns one swipe into one step.
    swipe_distance: f64 = 30.0;
    /// Arrow key pan distance as a part of the screen.
    key_pan: f64 = 0.15;
    hud_time: f64 = 0.900;
    /// How long the slideshow shows one photo.
    slideshow_time: f64 = 4.0;
    decode_threads: f64 = 3.0;
    /// Larger images (in megapixels) get a quick half size preview first.
    preview_above: f64 = 40.0;
}

impl Config {
    fn sanitize(&mut self) {
        self.memory_cap_gib = self.memory_cap_gib.clamp(1.0, 64.0);
        self.swipe_distance = self.swipe_distance.max(1.0);
        self.slideshow_time = self.slideshow_time.max(0.5);
        self.zoom_step = self.zoom_step.clamp(1.01, 4.0);
        self.grid_size = self.grid_size.clamp(crate::grid::SMALLEST, crate::grid::LARGEST);
        self.min_zoom = self.min_zoom.clamp(0.001, 1.0);
        self.max_zoom = self.max_zoom.clamp(1.0, 256.0);
        self.decode_threads = self.decode_threads.round().clamp(2.0, 16.0);
    }

    pub fn memory_cap(&self) -> u64 {
        (self.memory_cap_gib * (1u64 << 30) as f64) as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_garbage() {
        let c = Config {
            wheel_zooms: true,
            scroll_device: ScrollDevice::Mouse,
            hard_dwell: 0.08,
            ..Config::default()
        };
        let text = c.to_text();
        assert_eq!(Config::parse(&text), c);
        assert!(text.contains("\n# corner = 40"));
        assert_eq!(
            Config::parse("nonsense\nhard_zone = -4\nzoom_step=NaN\n???=1"),
            Config::default()
        );
        assert_eq!(Config::parse("zoom_step = 0").zoom_step, 1.01);
    }
}
