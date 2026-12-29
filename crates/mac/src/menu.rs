//! The main menu and the context menu. The bar itself is hidden while viewing, but its
//! shortcuts work.

use crate::command::Command::{self, *};
use crate::ui::widgets::{more, ns};
use objc2::rc::Retained;
use objc2::runtime::Sel;
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::*;
use objc2_foundation::*;
use svif_core::lang::{LANGUAGES, fill, set_language, tr};

const CMD: NSEventModifierFlags = NSEventModifierFlags::Command;

fn add(m: &NSMenu, title: &str, cmd: Command, key: &str, mods: NSEventModifierFlags) {
    let i = system(m, title, sel!(svifCommand:), key, mods);
    i.setTag(cmd.tag());
    unsafe { i.setTarget(Some(crate::app::target(m.mtm()))) };
}

fn system(
    m: &NSMenu,
    title: &str,
    action: Sel,
    key: &str,
    mods: NSEventModifierFlags,
) -> Retained<NSMenuItem> {
    let i = unsafe {
        m.addItemWithTitle_action_keyEquivalent(
            &NSString::from_str(title),
            Some(action),
            &NSString::from_str(key),
        )
    };
    i.setKeyEquivalentModifierMask(mods);
    i
}

fn plain(m: &NSMenu, title: &str, cmd: Command) {
    add(m, title, cmd, "", NSEventModifierFlags::empty());
}

fn rule(m: &NSMenu, mtm: MainThreadMarker) {
    m.addItem(&NSMenuItem::separatorItem(mtm));
}

fn sub(parent: &NSMenu, mtm: MainThreadMarker, title: &str) -> Retained<NSMenu> {
    let t = NSString::from_str(title);
    let (i, m) = (NSMenuItem::new(mtm), NSMenu::new(mtm));
    i.setTitle(&t);
    m.setTitle(&t);
    i.setSubmenu(Some(&m));
    parent.addItem(&i);
    m
}

fn settings(parent: &NSMenu, mtm: MainThreadMarker) {
    let s = sub(parent, mtm, tr().settings);
    plain(&s, tr().wheel_browses, WheelBrowses);
    plain(&s, tr().wheel_zooms, WheelZooms);
    rule(&s, mtm);
    plain(&s, tr().device_auto, DeviceAuto);
    plain(&s, tr().device_mouse, DeviceMouse);
    plain(&s, tr().device_trackpad, DeviceTrackpad);
    rule(&s, mtm);
    plain(&s, &fill(tr().memory, &[("n", &2)]), Memory2);
    plain(&s, &fill(tr().memory, &[("n", &4)]), Memory4);
    plain(&s, &fill(tr().memory, &[("n", &8)]), Memory8);
    rule(&s, mtm);
    plain(&s, tr().blur, Blur);
    plain(&s, tr().update_auto, AutoUpdate);
    plain(&s, tr().remember_edits, RememberEdits);
    plain(&s, tr().keep_thumbs, KeepThumbs);
    plain(&s, tr().autoplay, AutoPlay);
    plain(&s, tr().resume, Resume);
    plain(&s, tr().subtitles, Subtitles);
    plain(&s, tr().sound_continue, SoundContinue);
    rule(&s, mtm);
    let start = sub(&s, mtm, tr().start_in);
    plain(&start, tr().start_last, StartLast);
    plain(&start, tr().start_pictures, StartPictures);
    plain(&start, &start_folder_name(None), StartFolder);
    rule(&start, mtm);
    plain(&start, tr().start_nothing, StartNothing);
    languages(&s, mtm);
    rule(&s, mtm);
    plain(&s, tr().settings_file, SettingsFile);
}

const LANGUAGE_KEY: &str = "AppleLanguages";

/// The first item leaves the choice to the system, the rest are the languages in `locales`.
fn languages(parent: &NSMenu, mtm: MainThreadMarker) {
    let m = sub(parent, mtm, tr().language_menu);
    for (i, name) in std::iter::once(tr().language_auto)
        .chain(LANGUAGES.iter().map(|l| l.1.language))
        .enumerate()
    {
        let item = system(&m, name, sel!(svifLanguage:), "", NSEventModifierFlags::empty());
        item.setTag(i as isize);
        unsafe { item.setTarget(Some(crate::app::target(mtm))) };
        if i == 0 {
            rule(&m, mtm);
        }
    }
}

/// Marks the chosen language. It may differ from the present one until the next start.
pub fn mark_language(item: &NSMenuItem) {
    let chosen = NSBundle::mainBundle().bundleIdentifier().and_then(|id| {
        NSUserDefaults::standardUserDefaults()
            .persistentDomainForName(&id)?
            .objectForKey(&ns(LANGUAGE_KEY))?
            .downcast::<NSArray>()
            .ok()?
            .firstObject()?
            .downcast::<NSString>()
            .ok()
    });
    let on = item.tag() == language_tag(chosen.as_deref());
    item.setState(if on {
        NSControlStateValueOn
    } else {
        NSControlStateValueOff
    });
}

/// Position in the menu, 0 is the choice of the system. System Settings add a region, like cs-CZ.
fn language_tag(chosen: Option<&NSString>) -> isize {
    let Some(chosen) = chosen else { return 0 };
    let known: Vec<_> = LANGUAGES.iter().map(|l| ns(l.0)).collect();
    let best = NSBundle::preferredLocalizationsFromArray_forPreferences(
        &NSArray::from_retained_slice(&known),
        Some(&NSArray::from_slice(&[chosen])),
    );
    let best = best.firstObject().map(|l| l.to_string());
    let i = LANGUAGES.iter().position(|l| Some(l.0) == best.as_deref());
    i.map_or(0, |i| i as isize + 1)
}

/// The same setting as in System Settings, so questions of the system follow it too.
pub fn choose_language(tag: isize) {
    let d = NSUserDefaults::standardUserDefaults();
    let key = ns(LANGUAGE_KEY);
    match usize::try_from(tag - 1).ok().and_then(|i| LANGUAGES.get(i)) {
        Some(l) => unsafe { d.setObject_forKey(Some(&NSArray::from_retained_slice(&[ns(l.0)])), &key) },
        None => d.removeObjectForKey(&key),
    }
}

/// The best language for this user. Called once, before the first text is needed.
pub fn use_language() {
    #[cfg(feature = "selftest")]
    if let Ok(l) = std::env::var("SVIF_LANGUAGE") {
        return set_language(&l);
    }
    let known: Vec<_> = LANGUAGES.iter().map(|l| ns(l.0)).collect();
    let best = NSBundle::preferredLocalizationsFromArray(&NSArray::from_retained_slice(&known));
    if let Some(l) = best.firstObject() {
        set_language(&l.to_string());
    }
}

pub const SORTS: [Command; 4] = [SortName, SortDate, SortSize, SortType];
pub const KINDS: [Command; 7] = [
    ShowAll,
    ShowSupported,
    ShowPictures,
    ShowRaw,
    ShowDrawings,
    ShowVideos,
    ShowSounds,
];

/// Names for the menu and for the bar over the thumbnails.
pub fn sort_names() -> [&'static str; 4] {
    [tr().sort_name, tr().sort_date, tr().sort_size, tr().sort_type]
}
pub fn kind_names() -> [&'static str; 7] {
    [
        tr().show_all,
        tr().show_supported,
        tr().show_pictures,
        tr().show_raw,
        tr().show_drawings,
        tr().show_videos,
        tr().show_sounds,
    ]
}

fn arranging(parent: &NSMenu, mtm: MainThreadMarker) {
    let m = sub(parent, mtm, tr().sort);
    for (c, name) in SORTS.into_iter().zip(sort_names()) {
        plain(&m, name, c);
    }
    rule(&m, mtm);
    plain(&m, tr().sort_descending, SortReverse);
    let m = sub(parent, mtm, tr().show_only);
    for (c, name) in KINDS.into_iter().zip(kind_names()) {
        plain(&m, name, c);
    }
}

fn changes(m: &NSMenu) {
    plain(m, tr().rotate_left, RotateLeft);
    plain(m, tr().rotate_right, RotateRight);
    plain(m, tr().flip_across, FlipAcross);
    plain(m, tr().flip_down, FlipDown);
    plain(m, &more(tr().crop), Crop);
    plain(m, &more(tr().resize), Resize);
    plain(m, &more(tr().canvas), Canvas);
    rule(m, m.mtm());
    plain(m, tr().auto, Auto);
    plain(m, &more(tr().adjust), Adjust);
    plain(m, tr().retouch, Retouch);
    plain(m, tr().draw, Draw);
    let s = sub(m, m.mtm(), tr().colors);
    plain(&s, tr().tone_color, ToneColor);
    plain(&s, tr().tone_mono, ToneMono);
    plain(&s, tr().tone_sepia, ToneSepia);
    rule(&s, m.mtm());
    plain(&s, tr().negative, Negative);
}

pub fn main_menu(mtm: MainThreadMarker) -> Retained<NSMenu> {
    let bar = NSMenu::new(mtm);
    let app = sub(&bar, mtm, "Svif");
    system(&app, tr().about, sel!(svifAbout:), "", CMD);
    system(&app, tr().licenses, sel!(svifLicenses:), "", CMD);
    rule(&app, mtm);
    settings(&app, mtm);
    plain(&app, &more(tr().install), Install);
    plain(&app, &more(tr().update), Update);
    plain(&app, &more(tr().file_types), FileTypes);
    rule(&app, mtm);
    system(&app, tr().hide, sel!(hide:), "h", CMD);
    system(
        &app,
        tr().hide_others,
        sel!(hideOtherApplications:),
        "h",
        CMD | NSEventModifierFlags::Option,
    );
    rule(&app, mtm);
    system(&app, tr().quit, sel!(terminate:), "q", CMD);

    let file = sub(&bar, mtm, tr().menu_file);
    add(&file, &more(tr().open), Open, "o", CMD);
    plain(&file, &more(tr().open_with), OpenWith);
    add(&file, tr().reveal, Reveal, "r", CMD | NSEventModifierFlags::Shift);
    rule(&file, mtm);
    add(&file, &more(tr().print), Print, "p", CMD);
    rule(&file, mtm);
    add(&file, &more(tr().to_trash), Trash, "\u{8}", CMD);
    rule(&file, mtm);
    add(&file, tr().close, Leave, "w", CMD);

    let edit = sub(&bar, mtm, tr().menu_edit);
    add(&edit, tr().undo, Undo, "z", CMD);
    add(&edit, tr().redo, Redo, "z", CMD | NSEventModifierFlags::Shift);
    plain(&edit, tr().history, History);
    rule(&edit, mtm);
    add(&edit, tr().copy, Copy, "c", CMD);
    add(
        &edit,
        tr().copy_image,
        CopyImage,
        "c",
        CMD | NSEventModifierFlags::Shift,
    );
    add(&edit, tr().find, Find, "f", CMD);
    rule(&edit, mtm);
    changes(&edit);
    rule(&edit, mtm);
    add(&edit, &more(tr().save_copy), Save, "s", CMD);
    add(
        &edit,
        &more(tr().save_all),
        SaveAll,
        "s",
        CMD | NSEventModifierFlags::Shift,
    );
    plain(&edit, tr().revert, Revert);

    let view = sub(&bar, mtm, tr().menu_view);
    plain(&view, tr().show_in_window, Window);
    plain(&view, tr().browser, Grid);
    plain(&view, tr().slideshow, Slideshow);
    plain(&view, tr().play, Play);
    plain(&view, tr().details, PhotoText);
    rule(&view, mtm);
    arranging(&view, mtm);
    rule(&view, mtm);
    plain(&view, tr().actual_size, Full);
    plain(&view, tr().whole_image, Fit);
    plain(&view, tr().fill, Fill);
    plain(&view, tr().fit_width, FitWidth);
    plain(&view, tr().fit_height, FitHeight);
    plain(&view, tr().lock_zoom, Lock);
    rule(&view, mtm);
    plain(&view, tr().panel_thumbs, PinTop);
    plain(&view, tr().panel_edit, PinLeft);
    plain(&view, tr().panel_info, PinRight);
    plain(&view, tr().panel_controls, PinBottom);

    let go = sub(&bar, mtm, tr().menu_go);
    plain(&go, tr().next, Next);
    plain(&go, tr().previous, Prev);
    plain(&go, tr().first, First);
    plain(&go, tr().last, Last);
    rule(&go, mtm);
    // The up arrow.
    add(&go, tr().parent, Parent, "\u{f700}", CMD);

    let help = sub(&bar, mtm, tr().menu_help);
    plain(&help, tr().controls, Help);
    bar
}

/// The command that chooses the folder, with the one that is chosen now.
pub fn start_folder_name(chosen: Option<&str>) -> String {
    match chosen {
        Some(f) => more(&fill(tr().start_folder_is, &[("folder", &f)])),
        None => more(tr().start_folder),
    }
}

/// The name of the command, or the new version when one is known.
pub fn update_name(new: Option<&str>) -> String {
    match new {
        Some(v) => more(&fill(tr().update_to, &[("version", &v)])),
        None => more(tr().update),
    }
}

pub fn context_menu(mtm: MainThreadMarker) -> Retained<NSMenu> {
    let m = NSMenu::new(mtm);
    if let Some(v) = crate::app::with(|a| a.new_version()).flatten() {
        plain(&m, &update_name(Some(&v)), Update);
        rule(&m, mtm);
    }
    plain(&m, tr().show_in_window, Window);
    plain(&m, tr().browser, Grid);
    plain(&m, tr().details, PhotoText);
    arranging(&m, mtm);
    rule(&m, mtm);
    plain(&m, tr().whole_image, Fit);
    plain(&m, tr().actual_size, Full);
    plain(&m, tr().fill, Fill);
    plain(&m, tr().fit_width, FitWidth);
    plain(&m, tr().fit_height, FitHeight);
    plain(&m, tr().lock_zoom, Lock);
    rule(&m, mtm);
    changes(&m);
    plain(&m, tr().history, History);
    add(&m, &more(tr().save_copy), Save, "s", CMD);
    add(
        &m,
        &more(tr().save_all),
        SaveAll,
        "s",
        CMD | NSEventModifierFlags::Shift,
    );
    plain(&m, tr().revert, Revert);
    rule(&m, mtm);
    plain(&m, tr().slideshow, Slideshow);
    plain(&m, tr().play, Play);
    rule(&m, mtm);
    add(&m, tr().copy, Copy, "c", CMD);
    add(
        &m,
        tr().copy_image,
        CopyImage,
        "c",
        CMD | NSEventModifierFlags::Shift,
    );
    plain(&m, &more(tr().open_with), OpenWith);
    add(&m, &more(tr().print), Print, "p", CMD);
    add(&m, tr().reveal, Reveal, "r", CMD | NSEventModifierFlags::Shift);
    add(&m, &more(tr().to_trash), Trash, "\u{8}", CMD);
    rule(&m, mtm);
    add(&m, &more(tr().open), Open, "o", CMD);
    settings(&m, mtm);
    plain(&m, tr().controls, Help);
    rule(&m, mtm);
    add(&m, tr().close, Leave, "w", CMD);
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_language_is_found_in_the_menu() {
        let tag = |code: &str| LANGUAGES.iter().position(|l| l.0 == code).unwrap() as isize + 1;
        assert_eq!(language_tag(None), 0);
        assert_eq!(language_tag(Some(&ns("cs"))), tag("cs"));
        assert_eq!(language_tag(Some(&ns("cs-CZ"))), tag("cs"));
        assert_eq!(language_tag(Some(&ns("en-GB"))), tag("en"));
    }
}
