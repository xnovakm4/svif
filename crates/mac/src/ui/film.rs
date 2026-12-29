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
    /// The video has subtitles, and they are shown.
    pub texts: bool,
    pub texts_on: bool,
    /// There is more than one track of sound.
    pub voices: bool,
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
    texts: Retained<Button>,
    voices: Retained<Button>,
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
        let texts = button(icons::TEXTS, Command::ChooseSubtitles, &tip(tr().film_texts, "T"));
        texts.setHidden(true);
        let voices = button(icons::VOICES, Command::ChooseSound, &tip(tr().film_sounds, "⇧T"));
        voices.setHidden(true);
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
            texts,
            voices,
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
        let texts = if self.texts.isHidden() { 0.0 } else { 38.0 };
        let voices = if self.voices.isHidden() { 0.0 } else { 38.0 };
        let right = sizes
            + texts
            + voices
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
            .setFrame(rect(w - sizes - texts - voices - 12.0 - 70.0, 11.0, 70.0, 24.0));
        self.voices
            .setFrameOrigin(NSPoint::new(w - sizes - texts - voices - 4.0, 5.0));
        self.texts
            .setFrameOrigin(NSPoint::new(w - sizes - texts - 4.0, 5.0));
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
        self.texts.setHidden(!s.texts);
        self.texts.set_on(s.texts_on);
        self.voices.setHidden(!s.voices);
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
    pub fn voices_for_test(&self) -> bool {
        !self.view.isHidden() && !self.voices.isHidden()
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

/// What is being said in a video, at its bottom.
pub struct Words {
    pub view: Retained<Plain>,
    text: Retained<NSTextField>,
}

impl Words {
    pub fn new(mtm: MainThreadMarker) -> Words {
        let view = Plain::new(mtm, rect(0.0, 0.0, 10.0, 10.0));
        view.setWantsLayer(true);
        if let Some(l) = view.layer() {
            l.setBackgroundColor(Some(&grey(0.0, 0.62).CGColor()));
            l.setCornerRadius(7.0);
        }
        let text = NSTextField::wrappingLabelWithString(ns_string!(""), mtm);
        text.setSelectable(false);
        text.setAlignment(NSTextAlignment::Center);
        text.setTextColor(Some(&grey(255.0, 1.0)));
        view.addSubview(&text);
        view.setHidden(true);
        Words { view, text }
    }

    /// Over the bottom of the video, which is at `video` in the stage of this size, `lift`
    /// above its lower edge. The letters grow with the video.
    pub fn set(&self, words: Option<&str>, video: NSRect, stage: NSSize, lift: f64) {
        let left = video.origin.x.max(0.0);
        let right = (video.origin.x + video.size.width).min(stage.width);
        let top = video.origin.y.max(0.0);
        let bottom = (video.origin.y + video.size.height).min(stage.height);
        let Some(words) = words.filter(|_| right - left > 80.0 && bottom - top > 40.0) else {
            return self.view.setHidden(true);
        };
        let size = ((bottom - top) * 0.05).clamp(14.0, 44.0).round();
        if self.text.font().is_none_or(|f| f.pointSize() != size) {
            self.text.setFont(Some(&font(size, Weight::Medium)));
        }
        set_text(&self.text, words);
        let (side, over) = ((size * 0.6).round(), (size * 0.25).round());
        let most = ((right - left) * 0.92 - 2.0 * side).max(60.0);
        let fits = self
            .text
            .cell()
            .map(|c| c.cellSizeForBounds(rect(0.0, 0.0, most, 10_000.0)));
        let Some(fits) = fits else {
            return self.view.setHidden(true);
        };
        let (w, h) = (fits.width.ceil().min(most), fits.height.ceil());
        let frame = rect(
            (left + (right - left - w - 2.0 * side) / 2.0).round(),
            (bottom - lift - h - 2.0 * over).max(top).round(),
            w + 2.0 * side,
            h + 2.0 * over,
        );
        if self.view.frame() != frame {
            self.view.setFrame(frame);
            self.text.setFrame(rect(side, over, w, h));
        }
        self.view.setHidden(false);
    }

    #[cfg(feature = "selftest")]
    pub fn state(&self) -> (bool, String, NSRect) {
        (
            !self.view.isHidden(),
            self.text.stringValue().to_string(),
            self.view.frame(),
        )
    }
}

/// How far over the lower edge of a video its subtitles are: over the bar when it is there.
pub fn lift(bar: bool, height: f64) -> f64 {
    if bar {
        HEIGHT + 2.0 * GAP
    } else {
        (height * 0.04).max(GAP)
    }
}
