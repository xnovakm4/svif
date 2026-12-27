//! The bar of a video: stop and go on, where it is, and how loud.

use super::panel::Island;
use super::widgets::*;
use super::*;
use crate::app;
use crate::command::Command;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::*;
use objc2_foundation::*;
use svif_core::info::clock;
use svif_core::lang::tr;

const HEIGHT: f64 = 46.0;
const WIDEST: f64 = 800.0;
const NARROWEST: f64 = 640.0;
/// The buttons of the size at the right end: three with a picture and the one with the number.
const SIZES: f64 = 3.0 * 38.0 + 58.0;
/// The slider of the place counts in these.
pub const STEPS: f64 = 10_000.0;

pub struct State {
    /// Seconds.
    pub at: f64,
    /// Zero when the video does not tell.
    pub length: f64,
    pub playing: bool,
    pub volume: f64,
    pub muted: bool,
    /// The video has a sound at all.
    pub sound: bool,
    /// The user holds the slider, it is not moved under the hand.
    pub dragging: bool,
    /// Not a sound, which has no size to change.
    pub pictures: bool,
    /// How large the video is, and which of the ways to fill the screen holds.
    pub zoom: f64,
    pub whole: bool,
    pub width: bool,
    pub height: bool,
}

pub struct FilmBar {
    pub view: Retained<super::panel::Holder>,
    island: Island,
    play: Retained<Button>,
    pause: Retained<Button>,
    at: Retained<NSTextField>,
    length: Retained<NSTextField>,
    place: Retained<NSSlider>,
    loud: Retained<Button>,
    silent: Retained<Button>,
    volume: Retained<NSSlider>,
    whole: Retained<Button>,
    percent: Retained<Button>,
    wide: Retained<Button>,
    high: Retained<Button>,
}

impl FilmBar {
    pub fn new(mtm: MainThreadMarker) -> FilmBar {
        let island = Island::new(mtm, RADIUS);
        let content = &island.content;
        let button = |icon, command, text: &str| {
            let b = Button::new(mtm, Look::Icon, icon, command, text, rect(0.0, 5.0, 36.0, 36.0));
            content.addSubview(&b);
            b
        };
        let play = button(icons::PLAY, Command::Play, &tip(tr().film_play, tr().key_space));
        let pause = button(icons::PAUSE, Command::Play, &tip(tr().film_pause, tr().key_space));
        let loud = button(icons::SOUND, Command::Mute, tr().film_mute);
        let silent = button(icons::SILENT, Command::Mute, tr().film_unmute);
        let whole = button(icons::FIT, Command::Fit, &tip(tr().film_whole, "B"));
        let wide = button(icons::WIDTH, Command::FitWidth, &tip(tr().fit_width, "X"));
        let high = button(icons::HEIGHT, Command::FitHeight, &tip(tr().fit_height, "Y"));
        let percent = Button::new(
            mtm,
            Look::Text,
            "",
            Command::Full,
            &tip(tr().actual_size, "A"),
            rect(0.0, 5.0, 56.0, 36.0),
        );
        content.addSubview(&percent);
        let text = || {
            let l = label(mtm, &digits(12.0, Weight::Medium), &ink());
            content.addSubview(&l);
            l
        };
        let (at, length) = (text(), text());
        at.setAlignment(NSTextAlignment::Right);
        let slider = |action, top: f64, name: &str| {
            let s = unsafe {
                NSSlider::sliderWithValue_minValue_maxValue_target_action(
                    0.0,
                    0.0,
                    top,
                    Some(app::target(mtm)),
                    Some(action),
                    mtm,
                )
            };
            s.setContinuous(true);
            s.setTrackFillColor(Some(&accent()));
            s.setRefusesFirstResponder(true);
            s.setAccessibilityLabel(Some(&ns(name)));
            super::tip::set_tip(&s, name);
            content.addSubview(&s);
            s
        };
        let place = slider(sel!(svifFilmPlace:), STEPS, tr().film_place);
        let volume = slider(sel!(svifFilmVolume:), 1.0, tr().film_volume);
        let view = island.view.clone();
        view.setHidden(true);
        FilmBar {
            view,
            island,
            play,
            pause,
            at,
            length,
            place,
            loud,
            silent,
            volume,
            whole,
            percent,
            wide,
            high,
        }
    }

    /// At the bottom of the video, which is at `video` in the stage of this size. A small
    /// video is narrower than its bar.
    pub fn place(&self, video: NSRect, stage: NSSize) {
        let w = (video.size.width - 2.0 * GAP).clamp(NARROWEST.min(stage.width - 2.0 * GAP), WIDEST);
        let x = (video.origin.x + (video.size.width - w) / 2.0).clamp(GAP, (stage.width - GAP - w).max(GAP));
        let y = (video.origin.y + video.size.height - HEIGHT - GAP).min(stage.height - HEIGHT - GAP);
        let frame = rect(x.round(), y.round(), w, HEIGHT);
        if self.view.frame() != frame {
            self.view.setFrame(frame);
            self.island.resize(w, HEIGHT);
        }
        // From the left: the button and the time. From the right: loudness and the length.
        let quiet = self.volume.isHidden() && self.loud.isHidden() && self.silent.isHidden();
        let sizes = if self.whole.isHidden() { 0.0 } else { SIZES };
        let right = sizes
            + if quiet {
                12.0
            } else {
                8.0 + 36.0 + 6.0 + 70.0 + 12.0
            };
        for b in [&self.play, &self.pause] {
            b.setFrameOrigin(NSPoint::new(6.0, 5.0));
        }
        self.at.setFrame(rect(44.0, 15.0, 52.0, 16.0));
        self.length.setFrame(rect(w - right - 52.0, 15.0, 52.0, 16.0));
        self.place.setFrame(rect(
            104.0,
            11.0,
            (w - right - 52.0 - 8.0 - 104.0).max(40.0),
            24.0,
        ));
        for b in [&self.loud, &self.silent] {
            b.setFrameOrigin(NSPoint::new(w - right + 8.0, 5.0));
        }
        self.volume
            .setFrame(rect(w - sizes - 12.0 - 70.0, 11.0, 70.0, 24.0));
        let x = w - 6.0 - SIZES;
        self.whole.setFrameOrigin(NSPoint::new(x + 2.0, 5.0));
        self.percent.setFrameOrigin(NSPoint::new(x + 40.0, 5.0));
        self.wide.setFrameOrigin(NSPoint::new(x + 98.0, 5.0));
        self.high.setFrameOrigin(NSPoint::new(x + 136.0, 5.0));
    }

    pub fn set(&self, s: &State) {
        self.percent.set_text(&crate::app::percent(s.zoom));
        for b in [&self.whole, &self.percent, &self.wide, &self.high] {
            b.setHidden(!s.pictures);
        }
        self.whole.set_on(s.whole);
        self.wide.set_on(s.width);
        self.high.set_on(s.height);
        self.play.setHidden(s.playing);
        self.pause.setHidden(!s.playing);
        set_text(&self.at, &clock(s.at));
        set_text(
            &self.length,
            &if s.length > 0.0 {
                clock(s.length)
            } else {
                String::new()
            },
        );
        self.place.setEnabled(s.length > 0.0);
        if !s.dragging {
            let v = if s.length > 0.0 {
                (s.at / s.length).clamp(0.0, 1.0) * STEPS
            } else {
                0.0
            };
            if (self.place.doubleValue() - v).abs() > 0.5 {
                self.place.setDoubleValue(v);
            }
        }
        self.loud.setHidden(!s.sound || s.muted);
        self.silent.setHidden(!s.sound || !s.muted);
        self.volume.setHidden(!s.sound);
        let v = if s.muted { 0.0 } else { s.volume };
        if (self.volume.doubleValue() - v).abs() > 0.001 {
            self.volume.setDoubleValue(v);
        }
    }

    #[cfg(feature = "selftest")]
    pub fn sizes_hidden(&self) -> bool {
        [&self.whole, &self.percent, &self.wide, &self.high]
            .iter()
            .all(|b| b.isHidden())
    }

    /// The number on the button of the size, and which of the others are on.
    #[cfg(feature = "selftest")]
    pub fn sizes(&self) -> (String, bool, bool, bool) {
        let on = |b: &Button| b.state() == NSControlStateValueOn;
        (
            self.percent.title().to_string(),
            on(&self.whole),
            on(&self.wide),
            on(&self.high),
        )
    }

    #[cfg(feature = "selftest")]
    pub fn state(&self) -> (bool, bool, String, f64) {
        (
            !self.view.isHidden(),
            !self.pause.isHidden(),
            format!("{} / {}", self.at.stringValue(), self.length.stringValue()),
            self.place.doubleValue() / STEPS,
        )
    }
}
