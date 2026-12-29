//! Drives the real application with synthetic events and checks what happened.
//!
//! It never moves the real cursor and stops as soon as somebody touches the computer.
//! `SVIF_SELFTEST` is a file to open, `SVIF_OUT` a folder for pictures of the window.

use crate::app::App;
use crate::canvas::now;
use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2_app_kit::*;
use objc2_core_foundation::*;
use objc2_core_graphics::*;
use objc2_foundation::*;
use objc2_image_io::*;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::ptr::NonNull;
use svif_core::geom::Point;
use svif_core::scroll::ScrollEvent;
use svif_core::store::Tier;

unsafe extern "C" {
    fn CGEventSourceSecondsSinceLastEventType(state: i32, kind: u32) -> f64;
    fn CGWindowListCreateImage(r: CGRect, options: u32, window: u32, image: u32) -> *mut CGImage;
}

type Step = Box<dyn Fn(&'static App) -> f64>;
thread_local! {
    static STEPS: RefCell<VecDeque<Step>> = RefCell::default();
    static BAD: Cell<u32> = const { Cell::new(0) };
    static WAITED: Cell<f64> = const { Cell::new(0.0) };
    static COST: RefCell<Vec<f64>> = RefCell::default();
    static T: Cell<f64> = const { Cell::new(0.0) };
    /// Where the real cursor would be.
    pub static CURSOR: Cell<Option<Point>> = const { Cell::new(None) };
    /// Bytes of the picture that would go to the clipboard.
    pub static COPIED: Cell<usize> = const { Cell::new(0) };
}

pub fn screen() -> Option<usize> {
    std::env::var("SVIF_SCREEN").ok()?.parse().ok()
}

/// `SVIF_HIDDEN`: runs under the desktop picture, so the computer can be used meanwhile.
pub fn hidden() -> bool {
    std::env::var_os("SVIF_HIDDEN").is_some()
}

pub fn out() -> PathBuf {
    std::env::var_os("SVIF_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

fn check(ok: bool, what: impl AsRef<str>) {
    println!("{} {}", if ok { "ok  " } else { "FAIL" }, what.as_ref());
    if !ok {
        BAD.set(BAD.get() + 1);
    }
}

/// Pixels of our own window, as the window server composed them. Needs no permission.
struct Shot {
    w: usize,
    h: usize,
    px: Vec<u8>,
}

fn shoot(a: &App, name: &str) -> Option<Shot> {
    shoot_window(a.probe().window, name)
}

fn shoot_window(window: isize, name: &str) -> Option<Shot> {
    unsafe {
        let null = CGRect::new(CGPoint::new(f64::INFINITY, f64::INFINITY), CGSize::new(0.0, 0.0));
        let p = CGWindowListCreateImage(null, 8, window as u32, 1 | 8);
        let i = CFRetained::from_raw(NonNull::new(p)?);
        let (w, h) = (CGImage::width(Some(&i)), CGImage::height(Some(&i)));
        let mut px = vec![0u8; w * h * 4];
        let cs = CGColorSpace::with_name(Some(kCGColorSpaceDisplayP3));
        let c = CGBitmapContextCreate(
            px.as_mut_ptr().cast(),
            w,
            h,
            8,
            w * 4,
            cs.as_deref(),
            CGImageAlphaInfo::NoneSkipLast.0,
        )?;
        CGContext::draw_image(
            Some(&c),
            CGRect::new(CGPoint::new(0., 0.), CGSize::new(w as f64, h as f64)),
            Some(&i),
        );
        if !name.is_empty() {
            let s = CGBitmapContextCreateImage(Some(&c))?;
            let u = CFURL::from_file_path(out().join(format!("{name}.png")))?;
            let d = CGImageDestination::with_url(&u, &CFString::from_str("public.png"), 1, None)?;
            d.add_image(&s, None);
            d.finalize();
        }
        Some(Shot { w, h, px })
    }
}

impl Shot {
    fn at(&self, x: usize, y: usize) -> [u8; 3] {
        let o = (y.min(self.h - 1) * self.w + x.min(self.w - 1)) * 4;
        [self.px[o], self.px[o + 1], self.px[o + 2]]
    }
}

fn key(a: &App, code: u16, chars: &str, repeat: bool, up: bool) {
    let s = NSString::from_str(chars);
    let e = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
        if up { NSEventType::KeyUp } else { NSEventType::KeyDown },
        NSPoint::ZERO, NSEventModifierFlags::empty(), now(), a.probe().window, None, &s, &s, repeat, code,
    );
    if let (true, Some(e)) = (hidden(), &e) {
        // Only the active application gets keys from the queue.
        crate::app::with(|a| if up { a.key_up(e) } else { a.key_down(e) });
        return;
    }
    if let Some(e) = e {
        NSApplication::sharedApplication(MainThreadMarker::new().unwrap()).postEvent_atStart(&e, false);
    }
}

/// Goes straight to the view: a hidden window is not active and would ignore clicks.
fn mouse(a: &App, kind: NSEventType, x: f64, y: f64) {
    mouse_with(a, kind, x, y, NSEventModifierFlags::empty(), 1)
}

fn mouse_with(a: &App, kind: NSEventType, x: f64, y: f64, mods: NSEventModifierFlags, clicks: isize) {
    let h = a.probe().frame.h;
    let e = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        kind, NSPoint::new(x, h - y), mods, now(), a.probe().window, None, 0, clicks, 1.0,
    );
    let mtm = MainThreadMarker::new().unwrap();
    let Some(e) = e else { return };
    let view = e.window(mtm).and_then(|w| w.contentView());
    if let Some(v) = view.and_then(|v| v.hitTest(e.locationInWindow())) {
        match kind {
            NSEventType::LeftMouseDown => v.mouseDown(&e),
            NSEventType::LeftMouseDragged => v.mouseDragged(&e),
            _ => v.mouseUp(&e),
        }
    }
}

fn stats(mut v: Vec<f64>) -> String {
    if v.is_empty() {
        return "no samples".into();
    }
    v.sort_by(f64::total_cmp);
    let q = |p: f64| v[((v.len() - 1) as f64 * p) as usize] * 1e3;
    format!(
        "n {} median {:.1} p90 {:.1} max {:.1} ms",
        v.len(),
        q(0.5),
        q(0.9),
        q(1.0)
    )
}

/// Waits until it is so. How long it takes depends on what else the computer does.
fn until(what: &'static str, limit: f64, so: impl Fn(&'static App) -> bool + 'static) -> Step {
    Box::new(move |a| {
        let ready = so(a);
        if ready || WAITED.get() > limit {
            check(ready, what);
            WAITED.set(0.0);
            return 0.3;
        }
        WAITED.set(WAITED.get() + 0.05);
        -0.05
    })
}

/// Waits until the current image is on screen in full, at most `limit` seconds.
fn settle(limit: f64) -> Step {
    Box::new(move |a| {
        let p = a.probe();
        let ready = p.failed
            || p.shown
                .is_some_and(|s| Some(s.0) == p.current && s.1 == Tier::Full);
        if ready || WAITED.get() > limit {
            check(
                ready,
                format!(
                    "image {} of {} is shown in full after {:.0} ms",
                    p.index + 1,
                    p.len,
                    WAITED.get() * 1e3
                ),
            );
            WAITED.set(0.0);
            return 0.0;
        }
        WAITED.set(WAITED.get() + 0.005);
        -0.005
    })
}

pub fn start(a: &'static App) -> bool {
    let Some(file) = std::env::var_os("SVIF_SELFTEST").map(PathBuf::from) else {
        return false;
    };
    let part = std::env::var("SVIF_PART").unwrap_or_default();
    let mut s: Vec<Step> = vec![];
    if part == "start" {
        launch(&mut s, file);
        STEPS.set(s.into());
        next(a, 0.2);
        return true;
    }
    let f = file.clone();
    s.push(Box::new(move |a| {
        T.set(now());
        a.open(vec![f.clone()]);
        0.0
    }));
    s.push(settle(4.0));
    s.push(Box::new(|a| {
        let p = a.probe();
        println!("     opened and complete after {:.0} ms", (now() - T.get()) * 1e3);
        let d = p.display.unwrap();
        check(
            p.visible && p.frame == d.0,
            format!("window covers the display {:?}", p.frame),
        );
        0.6
    }));
    match part.as_str() {
        "panels" => panels(&mut s),
        "browse" => browse(&mut s),
        "zoom" => zoom(&mut s),
        "formats" => formats(&mut s),
        "files" => files(&mut s, file.parent().unwrap().to_path_buf()),
        "many" => many(&mut s),
        "window" => window(&mut s),
        "folders" => folders(&mut s),
        "grid" => grid(&mut s),
        "edit" => edit(&mut s),
        "video" => video(&mut s),
        "film" => film(&mut s),
        "preview" => preview(&mut s),
        "sound" => sound(&mut s),
        "subtitles" => subtitles(&mut s),
        "tracks" => tracks(&mut s),
        "dialogs" => dialogs(&mut s),
        "adjust" => adjust(&mut s),
        "studio" => studio(&mut s),
        "updates" => updates(&mut s),
        "memory" => memory(&mut s, file.clone()),
        "pictures" => pictures(&mut s),
        _ => {}
    }
    s.push(Box::new(|a| {
        for _ in 0..2 {
            key(a, 53, "\u{1b}", false, false);
        }
        0.3
    }));
    s.push(Box::new(|a| {
        let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
        check(!a.probe().visible, "Esc leaves the viewer");
        check(app.presentationOptions().is_empty(), "menu bar and Dock are back");
        std::process::exit(BAD.get().min(1) as i32);
    }));
    STEPS.set(s.into());
    next(a, 0.2);
    true
}

fn next(a: &'static App, wait: f64) {
    let b = RcBlock::new(move |_: NonNull<NSTimer>| {
        if !hidden() && unsafe { CGEventSourceSecondsSinceLastEventType(1, u32::MAX) } < 2.0 {
            println!("STOP somebody is using the computer");
            NSApplication::sharedApplication(MainThreadMarker::new().unwrap())
                .setPresentationOptions(NSApplicationPresentationOptions::empty());
            std::process::exit(3);
        }
        let Some(step) = STEPS.with_borrow_mut(VecDeque::pop_front) else {
            return;
        };
        let w = step(a);
        if w < 0.0 {
            STEPS.with_borrow_mut(|s| s.push_front(step));
        }
        next(a, w.abs());
    });
    let t = unsafe { NSTimer::timerWithTimeInterval_repeats_block(wait.max(0.001), false, &b) };
    unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&t, NSRunLoopCommonModes) };
}

fn panels(s: &mut Vec<Step>) {
    s.push(Box::new(|a| {
        shoot(a, "image");
        let f = a.probe().frame;
        // A real movement needs two points; the second one is on the edge.
        a.pointer_at(now(), Point::new(f.w / 2.0, 40.0), false);
        a.pointer_at(now() + 0.01, Point::new(f.w / 2.0, 0.0), false);
        0.03
    }));
    s.push(Box::new(|a| {
        check(!a.probe().open[0], "the panel waits before opening");
        0.6
    }));
    s.push(Box::new(|a| {
        let p = a.probe();
        check(p.open == [true, false, false, false], "only the top panel opened");
        let safe = p.display.unwrap().2;
        check(
            p.panel[0].y == safe + 12.0,
            format!("top panel at {:?}, safe area {safe}", p.panel[0]),
        );
        if let Some(i) = shoot(a, "top") {
            let k = p.display.unwrap().1;
            // Between the title and the pin there is only the background.
            let c = i.at(
                ((p.panel[0].x + p.panel[0].w * 0.7) * k) as usize,
                ((p.panel[0].y + 8.0) * k) as usize,
            );
            println!("     panel background {c:?}");
        }
        a.pointer_at(now(), Point::new(p.frame.w / 2.0, 500.0), false);
        a.pointer_at(now() + 0.01, Point::new(p.frame.w / 2.0, 520.0), false);
        0.45
    }));
    s.push(Box::new(|a| {
        check(a.probe().open == [false; 4], "it closes after the mouse left");
        for (c, k) in [(18, "+"), (19, "ě"), (20, "š"), (21, "č")] {
            key(a, c, k, false, false);
        }
        0.8
    }));
    s.push(Box::new(|a| {
        let (n, bad) = a.helpless();
        check(
            bad.is_empty() && n > 80,
            format!("{n} controls have a help, without it: {bad:?}"),
        );
        // The first button on the left.
        let r = a.probe().panel[1];
        a.hover_tip(Point::new(r.x + 25.0, r.y + 25.0));
        check(a.tip_for_test().is_none(), "the help waits a moment");
        0.7
    }));
    s.push(Box::new(|a| {
        let r = a.probe().panel[1];
        check(
            a.tip_for_test()
                .is_some_and(|(t, f)| t.ends_with("(L)") && f.x < 100.0 && (f.y - r.y).abs() < 40.0),
            format!("help at the button: {:?}", a.tip_for_test()),
        );
        shoot(a, "tip");
        a.hover_tip(Point::new(r.x + 64.0, r.y + 25.0));
        0.3
    }));
    s.push(Box::new(|a| {
        println!("     next: {:?}", a.tip_for_test());
        check(a.tip_for_test().is_some(), "the next one comes sooner");
        shoot(a, "tip-bottom");
        let f = a.probe().frame;
        a.hover_tip(Point::new(f.w / 2.0, f.h / 2.0));
        check(a.tip_for_test().is_none(), "and none is over the photo");
        0.0
    }));
    s.push(Box::new(|a| {
        check(
            a.probe().open == [true; 4],
            "keys 1 to 4 pin the panels on a Czech keyboard",
        );
        shoot(a, "all");
        key(a, 24, "+", false, false);
        key(a, 24, "+", false, false);
        key(a, 24, "+", false, false);
        0.6
    }));
    s.push(Box::new(|a| {
        shoot(a, "zoomed");
        key(a, 124, "", false, false);
        key(a, 37, "l", false, false);
        0.6
    }));
    s.push(Box::new(|a| {
        shoot(a, "rotated");
        a.run(crate::command::Command::Help, 0.0);
        0.6
    }));
    s.push(Box::new(|a| {
        shoot(a, "help");
        key(a, 53, "\u{1b}", false, false);
        0.2
    }));
    s.push(Box::new(|a| {
        check(a.probe().visible, "Esc closes the help first");
        0.0
    }));
}

fn window(s: &mut Vec<Step>) {
    let enter = |a: &App| key(a, 36, "\r", false, false);
    // From the thumbnails to the full screen and to an edge at once, while the system does not
    // report the mouse.
    s.push(Box::new(move |a| {
        enter(a);
        0.7
    }));
    s.push(Box::new(move |a| {
        check(a.probe().grid, "thumbnails are in the window");
        let f = a.probe().display.unwrap().0;
        CURSOR.set(Some(Point::new(f.w / 2.0, 200.0)));
        enter(a);
        0.1
    }));
    s.push(Box::new(move |a| {
        let f = a.probe().frame;
        CURSOR.set(Some(Point::new(f.w / 2.0, 0.0)));
        T.set(now());
        0.05
    }));
    s.push(Box::new(move |a| {
        if !a.probe().open[0] && now() - T.get() < 3.0 {
            return -0.01;
        }
        check(
            a.probe().open[0] && now() - T.get() < 0.6,
            format!(
                "the panel opens {:.0} ms after reaching the edge",
                (now() - T.get()) * 1e3
            ),
        );
        let f = a.probe().frame;
        CURSOR.set(Some(Point::new(f.w / 2.0, f.h / 2.0)));
        0.7
    }));
    s.push(Box::new(move |a| {
        check(!a.probe().open[0], "and closes again");
        CURSOR.set(None);
        0.0
    }));
    s.push(Box::new(move |a| {
        check(a.probe().text, "details are over the photo");
        shoot(a, "text");
        key(a, 2, "d", false, false);
        0.3
    }));
    s.push(Box::new(move |a| {
        check(!a.probe().text, "D hides them");
        key(a, 2, "d", false, false);
        enter(a);
        0.7
    }));
    s.push(Box::new(move |a| {
        let p = a.probe();
        check(
            p.windowed && !p.text && p.grid,
            format!("Enter shows a window with thumbnails at {:?}", p.frame),
        );
        key(a, 5, "g", false, false);
        0.5
    }));
    s.push(settle(2.0));
    s.push(Box::new(move |a| {
        let p = a.probe();
        check(!p.grid, "G shows the photo in it");
        check(p.open == [true, false, false, false], "with thumbnails");
        let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
        check(app.presentationOptions().is_empty(), "and with the menu bar");
        shoot(a, "window");
        key(a, 124, "", false, false);
        a.resize_for_test(1000.0, 640.0);
        0.7
    }));
    s.push(settle(2.0));
    s.push(Box::new(move |a| {
        check(
            a.probe().refined || a.probe().zoom >= 1.0,
            "keys work and the smaller window is sharp",
        );
        shoot(a, "window-small");
        key(a, 18, "+", false, false);
        0.6
    }));
    s.push(Box::new(move |a| {
        check(a.probe().open == [false; 4], "1 hides the thumbnails");
        shoot(a, "window-bare");
        key(a, 18, "+", false, false);
        enter(a);
        0.7
    }));
    s.push(Box::new(move |a| {
        let p = a.probe();
        check(
            !p.windowed && p.text && p.open == [false; 4] && p.frame == p.display.unwrap().0,
            "Enter goes back to the full screen",
        );
        shoot(a, "full-again");
        enter(a);
        0.6
    }));
    s.push(Box::new(move |a| {
        check(
            a.probe().windowed && a.probe().frame.w == 1000.0,
            "the window remembers its size",
        );
        // The panel next to the pinned thumbnails, and the overview in the smallest window.
        a.resize_for_test(1100.0, 760.0);
        a.run(crate::command::Command::Adjust, 0.0);
        0.8
    }));
    s.push(Box::new(move |a| {
        shoot(a, "window-adjust");
        a.run(crate::command::Command::Adjust, 0.0);
        a.resize_for_test(900.0, 560.0);
        a.run(crate::command::Command::Help, 0.0);
        0.6
    }));
    s.push(Box::new(move |a| {
        shoot(a, "window-help");
        0.0
    }));
}

/// Waits for the thumbnails that are visible.
fn tiles(name: &'static str) -> Step {
    Box::new(move |a| {
        let n = a.missing_tiles();
        if n > 0 && WAITED.get() < 8.0 {
            WAITED.set(WAITED.get() + 0.01);
            return -0.01;
        }
        check(
            n == 0,
            format!("{name}: thumbnails are ready after {:.0} ms", WAITED.get() * 1e3),
        );
        WAITED.set(0.0);
        shoot(a, name);
        0.1
    })
}

fn grid(s: &mut Vec<Step>) {
    s.push(Box::new(|a| {
        key(a, 36, "\r", false, false);
        0.8
    }));
    s.push(tiles("grid"));
    s.push(Box::new(|a| {
        let (dir, rows) = a.tree().selected_for_test();
        check(
            rows > 2 && dir.is_dir() && a.browser().grid.grid().columns() > 2,
            format!("the tree has {rows} rows and shows {}", dir.display()),
        );
        a.set_grid_size(320.0);
        0.1
    }));
    s.push(tiles("grid-large"));
    s.push(Box::new(|a| {
        a.set_grid_size(90.0);
        0.1
    }));
    s.push(tiles("grid-small"));
    s.push(Box::new(|a| {
        a.set_grid_size(180.0);
        let i = a.probe().index;
        key(a, 125, "", false, false);
        let columns = a.browser().grid.grid().columns();
        let j = a.probe().index;
        check(
            j == i + columns || j + 1 == a.probe().len,
            format!("the down arrow goes from {i} to {j}, {columns} columns"),
        );
        key(a, 119, "", false, false);
        check(a.probe().index + 1 == a.probe().len, "End goes to the last one");
        COST.set(vec![]);
        0.3
    }));
    for i in 0..120 {
        s.push(Box::new(move |a| {
            let t = now();
            a.browser().grid.scroll_for_test(i as f64 * 60.0);
            COST.with_borrow_mut(|c| c.push(now() - t));
            0.012
        }));
    }
    s.push(Box::new(|_| {
        let c = COST.take();
        println!("     one scroll step on the main thread: {}", stats(c.clone()));
        check(
            c.iter().filter(|x| **x > 0.008).count() <= 2,
            "scrolling the grid leaves time for every frame",
        );
        0.0
    }));
    s.push(tiles("grid-scrolled"));
    s.push(Box::new(|a| {
        key(a, 36, "\r", false, false);
        0.1
    }));
    s.push(settle(3.0));
    s.push(Box::new(|a| {
        let p = a.probe();
        check(
            !p.windowed && !p.grid && p.index + 1 == p.len,
            "Enter opens the marked photo in the full screen",
        );
        shoot(a, "grid-opened");
        0.0
    }));
}

/// Needs a folder with two subfolders with pictures and at least three photos.
fn folders(s: &mut Vec<Step>) {
    use crate::command::Command::*;
    thread_local! { static WAS: RefCell<(Vec<String>, Vec<String>, String)> = RefCell::default(); }
    s.push(Box::new(|a| {
        key(a, 36, "\r", false, false);
        0.8
    }));
    s.push(tiles("folders"));
    s.push(Box::new(|a| {
        let (folders, files, marked) = a.tiles_for_test();
        check(folders.len() == 3, format!("folders come first: {folders:?}"));
        check(
            marked == files[a.probe().index],
            format!("the photo {marked} is marked"),
        );
        let (name, details) = a.status_for_test();
        check(details.contains("MP"), format!("status: {name} | {details}"));
        WAS.set((folders, files, marked));
        key(a, 115, "", false, false);
        for (c, k) in [(37, "l"), (51, "\u{8}"), (8, "c")] {
            key(a, c, k, false, false);
        }
        0.5
    }));
    s.push(Box::new(|a| {
        let (folders, files, marked) = a.tiles_for_test();
        check(
            marked != WAS.with_borrow(|w| w.2.clone()),
            "Home marks the parent",
        );
        check(
            files.len() == WAS.with_borrow(|w| w.1.len()) && a.unsaved_for_test() == 0,
            format!("keys for photos do nothing with {}", folders[0]),
        );
        println!("     status: {:?}", a.status_for_test());
        key(a, 36, "\r", false, false);
        0.8
    }));
    s.push(tiles("parent"));
    s.push(Box::new(|a| {
        let (folders, files, marked) = a.tiles_for_test();
        check(
            folders.contains(&marked),
            format!(
                "in the parent, {marked} is marked of {folders:?}, {} photos",
                files.len()
            ),
        );
        println!("     status: {:?}", a.status_for_test());
        key(a, 36, "\r", false, false);
        0.8
    }));
    s.push(Box::new(|a| {
        let now = a.tiles_for_test();
        check(now.2 == now.0[1], format!("back inside, {} is marked", now.2));
        check(now.1 == WAS.with_borrow(|w| w.1.clone()), "with the same photos");
        let i = now.0.len() + 2;
        a.select_tile(i);
        a.run(SortSize, 0.0);
        a.run(SortReverse, 0.0);
        check(a.tiles_for_test().2 == now.1[2], "sorting keeps the marked photo");
        check(a.tiles_for_test().1 != now.1, "sorting changes the order");
        0.4
    }));
    s.push(tiles("sorted"));
    s.push(Box::new(|a| {
        a.run(SortReverse, 0.0);
        a.run(SortName, 0.0);
        a.run(Find, 0.0);
        let e = a.browser().search.currentEditor();
        check(e.is_some(), "Cmd+F goes to the search field");
        let word = WAS.with_borrow(|w| w.1[0].chars().take(4).collect::<String>().to_uppercase());
        if let Some(e) = e {
            unsafe {
                let _: () = objc2::msg_send![&e, insertText: &*NSString::from_str(&word)];
            }
        }
        0.6
    }));
    s.push(Box::new(|a| {
        let (_, files, marked) = a.tiles_for_test();
        let all = WAS.with_borrow(|w| w.1.len());
        check(
            !files.is_empty() && files.len() < all && files.contains(&marked),
            format!("the search leaves {files:?} of {all}"),
        );
        println!("     status: {:?}", a.status_for_test());
        shoot(a, "search");
        a.end_search(true);
        check(
            a.browser().search.currentEditor().is_none(),
            "keys are back at the photos",
        );
        // Nothing found for a moment must not move the mark to the parent.
        a.set_search("nothing like this".into());
        check(
            a.tiles_for_test().0.len() == 1,
            "only the parent stays when nothing is found",
        );
        a.set_search(String::new());
        check(
            a.tiles_for_test().2 == WAS.with_borrow(|w| w.1[2].clone()),
            "the photo marked before the search is marked again",
        );
        a.run(ShowRaw, 0.0);
        0.3
    }));
    s.push(Box::new(|a| {
        let (folders, files, marked) = a.tiles_for_test();
        check(
            files.is_empty() && marked == folders[1],
            "no RAW here, a folder is marked",
        );
        shoot(a, "filtered");
        let mtm = MainThreadMarker::new().unwrap();
        let on = |c: crate::command::Command| {
            let i = NSMenuItem::new(mtm);
            i.setTag(c.tag());
            a.validate(&i)
        };
        check(
            on(Install) && on(Update) && on(FileTypes) && on(Help) && !on(Trash) && !on(Crop),
            "the menu works without a photo",
        );
        a.run(ShowAll, 0.0);
        a.run(Last, 0.0);
        key(a, 36, "\r", false, false);
        0.1
    }));
    s.push(settle(3.0));
    s.push(Box::new(|a| {
        let p = a.probe();
        check(!p.windowed && p.index + 1 == p.len, "Enter opens the last photo");
        a.run(Parent, 0.0);
        1.0
    }));
    s.push(Box::new(|a| {
        check(a.probe().grid, "Cmd+Up shows the parent in the browser");
        a.run(Find, 0.0);
        a.run(Grid, 0.0);
        check(
            a.has_keys_for_test(),
            "keys work after leaving the search for the photo",
        );
        a.run(Grid, 0.0);
        a.browser().squeeze_for_test(80.0);
        0.2
    }));
    s.push(Box::new(|a| {
        a.browser().squeeze_for_test(700.0);
        0.2
    }));
    s.push(Box::new(|a| {
        let (field, pane) = a.browser().search_for_test();
        check(
            (field - pane + 12.0).abs() < 1.0,
            format!("the search field ends at {field} in a pane of {pane}"),
        );
        0.0
    }));
}

/// Needs a disposable folder.
fn edit(s: &mut Vec<Step>) {
    use svif_core::geom::Size;
    thread_local! { static WAS: Cell<(Size, usize)> = Cell::default(); }
    s.push(Box::new(|a| {
        WAS.set((a.probe().size, a.probe().len));
        key(a, 8, "c", false, false);
        0.3
    }));
    s.push(Box::new(|a| {
        shoot(a, "crop-free");
        key(a, 20, "3", false, false);
        0.3
    }));
    s.push(Box::new(|a| {
        shoot(a, "crop-ratio");
        key(a, 36, "\r", false, false);
        0.6
    }));
    s.push(Box::new(|a| {
        let s = a.probe().size;
        check(
            s != WAS.get().0 && (s.w / s.h - 4.0 / 3.0).abs() < 0.01,
            format!("4:3 crop leaves {} x {}", s.w, s.h),
        );
        shoot(a, "cropped");
        key(a, 37, "l", false, false);
        0.5
    }));
    s.push(Box::new(|a| {
        let s = a.probe().size;
        check(s.w < s.h, "L turns the crop");
        a.resize_for_check(Size::new(600.0, 800.0));
        0.6
    }));
    s.push(Box::new(|a| {
        check(a.probe().size == Size::new(600.0, 800.0), "resized to 600 x 800");
        shoot(a, "edited");
        a.save_for_test("vysledek.png");
        1.5
    }));
    s.push(settle(3.0));
    s.push(Box::new(|a| {
        let p = a.probe();
        check(
            p.name == "vysledek.png" && p.size == Size::new(600.0, 800.0) && p.len == WAS.get().1 + 1,
            format!("the copy {} is selected, {} files", p.name, p.len),
        );
        shoot(a, "saved");
        key(a, 37, "l", false, false);
        key(a, 6, "z", false, false);
        check(a.probe().size == p.size, "Z takes the changes back");
        key(a, 8, "c", false, false);
        key(a, 53, "\u{1b}", false, false);
        check(a.probe().visible, "Esc only leaves the crop");
        0.2
    }));
}

/// Light, colours, history, slideshow, printing. The folder gets one new file, `barvy.png`.
fn adjust(s: &mut Vec<Step>) {
    use crate::app::App as A;
    use crate::command::Command::*;
    use svif_core::look::{Control, Tone};
    thread_local! {
        static WAS: RefCell<Option<Shot>> = RefCell::default();
        static AT: Cell<(usize, usize)> = Cell::default();
    }
    // A place in the left half of the photo, away from the panel.
    fn spot(a: &App, i: &Shot) -> [u8; 3] {
        let _ = a;
        let (x, y) = AT.get();
        i.at(x, y)
    }
    let light = |c: [u8; 3]| c.iter().map(|v| *v as i32).sum::<i32>();
    s.push(Box::new(|a| {
        let p = a.probe();
        let (d, k, _) = p.display.expect("a display");
        AT.set(((d.w * k * 0.42) as usize, (d.h * k * 0.45) as usize));
        WAS.set(shoot(a, "plain"));
        key(a, 14, "e", false, false);
        0.4
    }));
    s.push(Box::new(move |a| {
        check(
            a.adjust_for_test().0.slide.open.get(),
            "E opens light and colours",
        );
        check(!a.adjust_for_test().1, "nothing is computed without a change");
        for v in [20.0, 60.0, 120.0] {
            a.slider_changed(Control::Exposure as isize, v, v == 120.0);
        }
        a.slider_changed(Control::Saturation as isize, 40.0, true);
        0.4
    }));
    s.push(Box::new(move |a| {
        let now = shoot(a, "brighter").expect("a picture");
        let was = WAS.with_borrow(|w| spot(a, w.as_ref().unwrap()));
        check(
            light(spot(a, &now)) > light(was) + 40,
            format!("the photo is brighter: {was:?} {:?}", spot(a, &now)),
        );
        a.run(Undo, 0.0);
        a.run(Undo, 0.0);
        check(a.edit_for_test().is_empty(), "one drag is one step back");
        a.run(Redo, 0.0);
        check(
            a.edit_for_test().look.get(Control::Exposure) == 120.0,
            "and one step again",
        );
        a.run(Undo, 0.0);
        0.4
    }));
    s.push(Box::new(move |a| {
        let now = shoot(a, "").expect("a picture");
        let was = WAS.with_borrow(|w| spot(a, w.as_ref().unwrap()));
        check(spot(a, &now) == was, "the photo looks as before");
        let r = a.adjust_for_test().0.curve_for_test();
        let h = a.probe().frame.h;
        let (x, y) = (
            r.origin.x + r.size.width * 0.5,
            h - r.origin.y - r.size.height * 0.5,
        );
        mouse(a, NSEventType::LeftMouseDown, x, y);
        mouse(a, NSEventType::LeftMouseDragged, x, y - 20.0);
        mouse(a, NSEventType::LeftMouseDragged, x, y - 30.0);
        mouse(a, NSEventType::LeftMouseUp, x, y - 30.0);
        0.3
    }));
    s.push(Box::new(|a| {
        let c = a.edit_for_test().look.curves[0];
        check(
            c.points().len() == 3 && (c.points()[1].1 - 0.7).abs() < 0.03,
            format!("dragging bends the curve: {:?}", c.points()),
        );
        shoot(a, "curve");
        a.run(CurveRed, 0.0);
        let r = a.adjust_for_test().0.curve_for_test();
        let h = a.probe().frame.h;
        let (x, y) = (
            r.origin.x + r.size.width * 0.25,
            h - r.origin.y - r.size.height * 0.25,
        );
        mouse(a, NSEventType::LeftMouseDown, x, y);
        mouse(a, NSEventType::LeftMouseUp, x, y);
        let c = a.edit_for_test().look.curves;
        check(
            c[1].points().len() == 3 && (c[1].points()[1].1 - 0.25).abs() < 0.03 && c[0].points().len() == 3,
            format!("red has a curve of its own: {:?}", c[1].points()),
        );
        a.run(Undo, 0.0);
        a.run(CurveAll, 0.0);
        a.run(Undo, 0.0);
        check(a.edit_for_test().is_empty(), "the curve is one step too");
        a.slider_changed(crate::ui::adjust::ANGLE, 0.35, false);
        0.3
    }));
    s.push(Box::new(|a| {
        shoot(a, "lines");
        let was = a.probe().size;
        a.slider_changed(crate::ui::adjust::ANGLE, 0.35, true);
        check(
            a.edit_for_test().angle > 4.0 && a.probe().size == was,
            format!("straightened, {} x {}", was.w, was.h),
        );
        key(a, 46, "m", false, false);
        check(
            a.edit_for_test().flip && a.edit_for_test().angle < 0.0,
            "M turns it over",
        );
        a.run(ToneMono, 0.0);
        0.4
    }));
    s.push(Box::new(|a| {
        let c = spot(a, &shoot(a, "mono").expect("a picture"));
        check(
            c[0].abs_diff(c[1]) < 3 && c[1].abs_diff(c[2]) < 3,
            format!("black and white: {c:?}"),
        );
        a.run(ToneSepia, 0.0);
        a.run(Negative, 0.0);
        check(
            a.edit_for_test().look.tone == Tone::Sepia && a.edit_for_test().look.negative,
            "sepia and negative",
        );
        a.run(Negative, 0.0);
        a.run(ToneColor, 0.0);
        a.slider_changed(Control::Sharpness as isize, 60.0, true);
        a.slider_changed(Control::Noise as isize, 30.0, true);
        a.slider_changed(Control::Temperature as isize, 50.0, true);
        a.run(Auto, 0.0);
        0.8
    }));
    s.push(Box::new(|a| {
        let l = a.edit_for_test().look;
        check(
            l.get(Control::White) < 255.0 || l.get(Control::Black) > 0.0 || l.get(Control::Middle) != 0.0,
            format!("automatic: {:?}", l.values),
        );
        key(a, 53, "\u{1b}", false, false);
        check(
            a.probe().visible && !a.adjust_for_test().0.slide.open.get(),
            "Esc only closes the panel",
        );
        a.run(CopyImage, 0.0);
        a.run(Print, 0.0);
        3.0
    }));
    s.push(Box::new(|a| {
        check(
            COPIED.get() > 100_000,
            format!("the copied image has {} kB", COPIED.get() / 1000),
        );
        let pdf = std::fs::metadata(out().join("print.pdf")).map_or(0, |m| m.len());
        check(pdf > 10_000, format!("one printed page has {} kB", pdf / 1000));
        let p = PathBuf::from(std::env::var_os("SVIF_SELFTEST").unwrap());
        let n = A::applications(&p).len();
        check(n > 0, format!("{n} applications can open the photo"));
        WAS.set(shoot(a, "preview"));
        a.save_for_test("barvy.png");
        2.0
    }));
    s.push(settle(4.0));
    s.push(Box::new(|a| {
        check(
            a.probe().name == "barvy.png" && a.edit_for_test().is_empty(),
            "the copy is shown",
        );
        let now = shoot(a, "copy").expect("a picture");
        // The copy has to look like the preview did. Texts in the corners differ.
        let worst = WAS.with_borrow(|w| {
            let w = w.as_ref().unwrap();
            let (mut sum, mut n) = (0u64, 0u64);
            for y in (now.h / 4..now.h * 3 / 4).step_by(3) {
                for x in (now.w / 4..now.w * 3 / 4).step_by(3) {
                    let (p, q) = (now.at(x, y), w.at(x, y));
                    sum += (0..3).map(|i| p[i].abs_diff(q[i]) as u64).sum::<u64>();
                    n += 3;
                }
            }
            sum as f64 / n as f64
        });
        check(
            worst < 1.5,
            format!("it differs from the preview by {worst:.2} on average"),
        );
        let i = a.probe().index;
        T.set(i as f64);
        a.slides_for_test(0.5);
        1.7
    }));
    s.push(Box::new(|a| {
        let p = a.probe();
        let gone = (p.index + p.len - T.get() as usize) % p.len;
        check(
            a.slides_run() && (p.len < 4 || (2..=4).contains(&gone)),
            format!("the slideshow went on by {gone}"),
        );
        key(a, 53, "\u{1b}", false, false);
        check(
            a.probe().visible && !a.slides_run(),
            "Esc only ends the slideshow",
        );
        0.3
    }));
}

/// Questions open and close. Nothing is ever confirmed.
fn dialogs(s: &mut Vec<Step>) {
    use crate::command::Command;
    s.push(Box::new(|a| {
        a.run(Command::RotateLeft, 0.0);
        0.4
    }));
    for (c, name) in [
        (Command::Resize, "resize"),
        (Command::Canvas, "canvas"),
        (Command::FileTypes, "types"),
        (Command::Save, "save"),
    ] {
        s.push(Box::new(move |a| {
            a.run(c, 0.0);
            1.2
        }));
        s.push(Box::new(move |a| {
            let sheet = a.open_sheet();
            check(sheet.is_some(), format!("the question {name} opens"));
            if c == Command::FileTypes {
                a.choose_types(3);
                check(a.types_for_test().is_empty(), "a button turns all kinds off");
                a.choose_types(2);
                let sounds = a.types_for_test();
                check(
                    sounds.len() == 3 && sounds[0] == "MP3, AAC, M4A",
                    format!("another turns the sounds on: {sounds:?}"),
                );
                a.choose_types(3);
                a.choose_types(1);
                let videos = a.types_for_test();
                check(
                    videos.len() == 4 && videos[0] == "MP4, MOV",
                    format!("another turns the videos on: {videos:?}"),
                );
                a.choose_types(3);
                a.choose_types(0);
                let pictures = a.types_for_test();
                check(
                    pictures.len() == 10 && pictures[0] == "JPEG",
                    format!("and another the pictures: {} kinds", pictures.len()),
                );
            }
            if let Some(w) = sheet {
                shoot_window(w.windowNumber(), name);
            }
            a.close_sheet();
            0.6
        }));
    }
}

/// How much of the middle of two pictures of the window differs.
fn changed(a: &Shot, b: &Shot) -> f64 {
    if (a.w, a.h) != (b.w, b.h) {
        return 1.0;
    }
    let (mut n, mut all) = (0, 0);
    for y in (a.h / 4..a.h * 3 / 4).step_by(7) {
        for x in (a.w / 4..a.w * 3 / 4).step_by(7) {
            let (p, q) = (a.at(x, y), b.at(x, y));
            all += 1;
            n += (0..3).any(|i| p[i].abs_diff(q[i]) > 12) as usize;
        }
    }
    n as f64 / all.max(1) as f64
}

/// The opened file has to be a video of four seconds, followed by one that lies on its side.
fn film(s: &mut Vec<Step>) {
    thread_local! { static WAS: RefCell<Option<Shot>> = RefCell::default(); }
    let bar = |a: &App| a.film_bar_for_test();
    s.push(Box::new(|a| {
        check(
            a.autoplay_for_test().0,
            "videos play at once unless it is turned off",
        );
        T.set(now());
        0.05
    }));
    s.push(Box::new(|a| {
        if !a.video_runs() && now() - T.get() < 6.0 {
            return -0.02;
        }
        check(
            a.video_runs(),
            format!("it plays by itself after {:.0} ms", (now() - T.get()) * 1e3),
        );
        a.end_film_for_test();
        0.9
    }));
    s.push(Box::new(|a| {
        let (p, (seen, playing, _)) = (a.probe(), a.motion_for_test());
        check(
            p.shown.is_some() && !p.failed && !seen && !playing,
            format!("the video shows a picture of {:?} and no round button", p.size),
        );
        let (seen, pause, text, _) = a.film_bar_for_test();
        check(seen && !pause, format!("its bar offers to play it, {text}"));
        check(
            !a.video_runs() && a.film_for_test().is_none() && p.visible,
            "put away it goes back to the picture and does not start again",
        );
        a.set_autoplay_for_test(false);
        WAS.set(shoot(a, "picture"));
        key(a, 8, "c", false, false);
        0.3
    }));
    s.push(Box::new(|a| {
        check(!a.is_cropping_for_test(), "a video cannot be cropped");
        shoot(a, "refused");
        key(a, 35, "p", false, false);
        T.set(now());
        0.05
    }));
    s.push(Box::new(|a| {
        if !a.video_runs() && now() - T.get() < 6.0 {
            return -0.02;
        }
        check(
            a.video_runs(),
            format!("P plays it after {:.0} ms", (now() - T.get()) * 1e3),
        );
        println!("     with sound: {}", a.video_sounds());
        0.8
    }));
    s.push(Box::new(move |a| {
        let (at, length, ended) = a.film_for_test().unwrap_or_default();
        check(
            at > 0.4 && at < 1.5 && !ended,
            format!("it is at {at:.2} of {length:.2} s"),
        );
        let now = shoot(a, "playing");
        let d = WAS.with_borrow(|w| w.as_ref().zip(now.as_ref()).map(|(w, n)| changed(w, n)));
        check(
            d.is_some_and(|d| d > 0.02),
            format!("the window shows another picture ({d:.3?})"),
        );
        key(a, 49, " ", false, false);
        0.3
    }));
    s.push(Box::new(move |a| {
        let (at, ..) = a.film_for_test().unwrap_or_default();
        T.set(at);
        let (seen, pause, text, part) = bar(a);
        check(
            !a.video_runs() && seen && !pause,
            format!("Space stops it, the bar says {text} at {part:.2}"),
        );
        WAS.set(shoot(a, "paused"));
        0.3
    }));
    s.push(Box::new(move |a| {
        let (at, ..) = a.film_for_test().unwrap_or_default();
        check(at == T.get(), "it stands");
        // The slider while it is dragged, then let go.
        a.film_slider(0.7, false);
        a.film_slider(0.75, true);
        0.5
    }));
    s.push(Box::new(move |a| {
        let (at, length, _) = a.film_for_test().unwrap_or_default();
        check(
            (at - 0.75 * length).abs() < 0.1,
            format!("the slider moved it to {at:.2}"),
        );
        let now = shoot(a, "moved");
        let d = WAS.with_borrow(|w| w.as_ref().zip(now.as_ref()).map(|(w, n)| changed(w, n)));
        check(
            d.is_some_and(|d| d > 0.005),
            format!("and its picture is there while it stands ({d:.3?})"),
        );
        key(a, 123, "", false, false);
        0.4
    }));
    s.push(Box::new(move |a| {
        let (at, ..) = a.film_for_test().unwrap_or_default();
        check(at < 0.1, format!("the left arrow goes back, to {at:.2}"));
        check(a.probe().index == 0, "and not to another file");
        key(a, 46, "m", false, false);
        key(a, 125, "", false, false);
        let (volume, muted) = a.film_sound_for_test();
        check(
            muted && (volume - 0.9).abs() < 1e-6,
            format!("M and the down arrow: {volume:.1}, silent {muted}"),
        );
        key(a, 126, "", false, false);
        let (volume, muted) = a.film_sound_for_test();
        check(!muted && volume == 1.0, "the up arrow turns the sound on again");
        a.film_slider(0.6, true);
        key(a, 49, " ", false, false);
        // Larger, and it goes on.
        key(a, 24, "+", false, false);
        T.set(now());
        0.4
    }));
    s.push(Box::new(move |a| {
        check(
            a.probe().zoom > 1.0 && a.video_runs(),
            format!("it plays on when it is made larger, {:.2}", a.probe().zoom),
        );
        shoot(a, "larger");
        key(a, 7, "x", false, false);
        0.15
    }));
    s.push(Box::new(move |a| {
        let ((wide, high), z) = (a.sides_for_test(), a.probe().zoom);
        let (_, whole, on_wide, on_high) = a.film_sizes_for_test();
        check(
            z == wide && a.video_runs() && on_wide && !whole && !on_high,
            format!("X makes it as wide as the screen, {z:.3} of {wide:.3} and {high:.3}"),
        );
        shoot(a, "wide");
        key(a, 16, "y", false, false);
        0.15
    }));
    s.push(Box::new(move |a| {
        let ((_, high), z) = (a.sides_for_test(), a.probe().zoom);
        let (text, whole, on_wide, on_high) = a.film_sizes_for_test();
        check(
            z == high && a.video_runs() && on_high && !whole && !on_wide,
            format!(
                "Y as high, the bar says {text} ({z:.3} of {high:.3}, {whole} {on_wide} {on_high}, runs {})",
                a.video_runs()
            ),
        );
        shoot(a, "high");
        key(a, 0, "a", false, false);
        let (text, _, _, on_high) = a.film_sizes_for_test();
        check(
            a.probe().zoom == 1.0 && text.starts_with("100") && !on_high,
            format!("A shows it as it is: {text}"),
        );
        key(a, 11, "b", false, false);
        check(a.film_sizes_for_test().1, "and B the whole of it");
        0.0
    }));
    s.push(Box::new(move |a| {
        let (at, length, ended) = a.film_for_test().unwrap_or_default();
        if !ended && now() - T.get() < 6.0 {
            return -0.05;
        }
        let (seen, pause, text, _) = bar(a);
        check(
            ended && (at - length).abs() < 0.3,
            format!("it ends at {at:.2} of {length:.2}"),
        );
        check(
            seen && !pause && !a.video_runs(),
            format!("and stays there with its bar: {text}"),
        );
        shoot(a, "end");
        key(a, 49, " ", false, false);
        T.set(now());
        0.6
    }));
    s.push(Box::new(move |a| {
        let (at, _, ended) = a.film_for_test().unwrap_or_default();
        check(
            a.video_runs() && !ended && at < 1.2,
            format!("Space plays it once more, at {at:.2}"),
        );
        a.end_film_for_test();
        0.5
    }));
    s.push(Box::new(move |a| {
        check(
            a.film_for_test().is_none() && a.probe().visible,
            "put away it goes back to the picture",
        );
        let (seen, pause, ..) = bar(a);
        check(seen && !pause, "and to the bar that starts it");
        shoot(a, "back");
        // The next one lies on its side.
        key(a, 124, "", false, false);
        0.8
    }));
    s.push(Box::new(move |a| {
        let p = a.probe();
        check(
            p.index == 1 && p.size.h > p.size.w,
            format!("the next video stands upright: {:?}", p.size),
        );
        WAS.set(shoot(a, "upright"));
        key(a, 35, "p", false, false);
        T.set(now());
        0.05
    }));
    s.push(Box::new(|a| {
        if !a.video_runs() && now() - T.get() < 6.0 {
            return -0.02;
        }
        check(a.video_runs(), "and plays");
        // The first picture of the video is the same as the still one only in its place.
        key(a, 49, " ", false, false);
        a.film_slider(0.1, true);
        0.5
    }));
    s.push(Box::new(move |a| {
        let now = shoot(a, "upright-video");
        let d = WAS.with_borrow(|w| w.as_ref().zip(now.as_ref()).map(|(w, n)| changed(w, n)));
        check(
            d.is_some_and(|d| d < 0.2),
            format!("in the same place and the same way up ({d:.3?})"),
        );
        key(a, 124, "", false, false);
        key(a, 124, "", false, false);
        0.5
    }));
    s.push(Box::new(move |a| {
        check(
            a.film_for_test().is_some(),
            "arrows belong to the video while it is open",
        );
        key(a, 121, "", false, false);
        0.6
    }));
    s.push(Box::new(move |a| {
        check(
            a.film_for_test().is_none() && a.probe().index == 2,
            "Page Down goes to the next file",
        );
        a.set_autoplay_for_test(true);
        key(a, 116, "", false, false);
        T.set(now());
        0.3
    }));
    s.push(Box::new(move |a| {
        if !a.video_runs() && now() - T.get() < 6.0 {
            return -0.02;
        }
        check(
            a.video_runs() && a.probe().index == 1,
            "the video before it plays by itself",
        );
        // The setting, and back.
        a.run(crate::command::Command::AutoPlay, 0.0);
        let off = a.autoplay_for_test();
        a.run(crate::command::Command::AutoPlay, 0.0);
        check(
            off == (false, false) && a.autoplay_for_test() == (true, true) && a.video_runs(),
            "the setting turns it off and on, in the file too",
        );
        key(a, 5, "g", false, false);
        0.5
    }));
    s.push(Box::new(move |a| {
        check(
            a.probe().grid && a.film_for_test().is_none(),
            "nothing plays behind the thumbnails",
        );
        key(a, 5, "g", false, false);
        T.set(now());
        0.3
    }));
    s.push(Box::new(move |a| {
        if !a.video_runs() && now() - T.get() < 6.0 {
            return -0.02;
        }
        check(a.video_runs(), "it plays again when it is opened from there");
        0.0
    }));
}

/// A folder with sounds of three seconds and a photo, opened at the first sound, which has a
/// cover and says who plays it.
/// The opened file has to be a video of a minute and a half with two tracks of sound, the
/// first in its folder, with a photo after it.
fn tracks(s: &mut Vec<Step>) {
    s.push(Box::new(|a| {
        let (voices, voice, ..) = a.tracks_for_test();
        check(
            a.video_runs() && voices.len() == 2 && voice == Some(0),
            format!("the video has two tracks of sound: {voices:?}, {voice:?}"),
        );
        // The mouse wakes the bar.
        a.stir_for_test();
        a.track_for_test(None);
        0.8
    }));
    s.push(Box::new(|a| {
        let (_, voice, button, _) = a.tracks_for_test();
        check(
            voice == Some(1) && a.video_runs(),
            format!("Shift+T plays the other one: {voice:?}"),
        );
        check(button, "the bar has a button for them");
        shoot(a, "second");
        a.track_for_test(Some(1000));
        0.8
    }));
    s.push(Box::new(|a| {
        let (_, voice, ..) = a.tracks_for_test();
        let at = a.film_for_test().map_or(0.0, |f| f.0);
        check(
            voice == Some(0) && a.video_runs() && at > 1.0 && at < 4.0,
            format!("the menu chooses the first one again, it plays on at {at:.2}"),
        );
        // The key that pins the tools is not for a video.
        key(a, 19, "2", false, false);
        // Shift and the right arrow is not a key this test can press: the slider does it.
        a.film_seek_for_test(40.0);
        0.8
    }));
    s.push(Box::new(|a| {
        let (.., out) = a.tracks_for_test();
        let at = a.film_for_test().map_or(0.0, |f| f.0);
        check(
            !out[1] && !out[2] && !out[3],
            format!("no panels of photos over a video: {out:?}"),
        );
        check(at > 40.0 && at < 42.0, format!("it plays at {at:.2}"));
        key(a, 121, "", false, false);
        1.0
    }));
    s.push(Box::new(|a| {
        let (.., out) = a.tracks_for_test();
        check(
            a.probe().index == 1 && !out[1],
            format!("the key pinned nothing behind the video: {out:?}"),
        );
        key(a, 19, "2", false, false);
        0.6
    }));
    s.push(Box::new(|a| {
        let (.., out) = a.tracks_for_test();
        check(out[1], format!("the tools are pinned with the photo: {out:?}"));
        key(a, 116, "", false, false);
        1.5
    }));
    s.push(Box::new(|a| {
        let (.., out) = a.tracks_for_test();
        let at = a.film_for_test().map_or(0.0, |f| f.0);
        check(
            a.video_runs() && at > 40.0 && at < 45.0,
            format!("the video goes on from where it was left, at {at:.2}"),
        );
        check(!out[1], "and the tools are away again");
        shoot(a, "resumed");
        key(a, 53, "\u{1b}", false, false);
        0.5
    }));
    s.push(Box::new(|a| {
        check(
            !a.probe().visible,
            "Esc leaves the video at once, with a panel pinned",
        );
        0.0
    }));
}

/// The opened file has to be a video with English and Czech subtitles inside, a line every
/// two seconds from half a second on, followed by one with two files of subtitles next to it.
fn subtitles(s: &mut Vec<Step>) {
    // Waits until a line is on screen and hands it over.
    fn line(a: &'static App, what: &str, wanted: fn(&str) -> bool) -> f64 {
        let (_, _, _, (seen, words, at)) = a.subtitles_for_test();
        if !(seen && wanted(&words)) && now() - T.get() < 7.0 {
            return -0.05;
        }
        let v = a.probe();
        check(
            seen && wanted(&words),
            format!("{what}: {words:?} at {at:?}, after {:.1} s", now() - T.get()),
        );
        check(
            at.origin.y > v.frame.h / 2.0 && at.origin.x > 0.0 && at.size.width < v.frame.w,
            "in the lower half of the screen",
        );
        0.0
    }
    s.push(Box::new(|_| {
        T.set(now());
        0.05
    }));
    s.push(Box::new(|a| {
        line(a, "a line of the video is read", |w| {
            w.contains("line") || w.contains("row")
        })
    }));
    s.push(Box::new(|a| {
        let (tracks, track, on, _) = a.subtitles_for_test();
        check(
            tracks.len() == 2 && track == Some(0) && on,
            format!("the English ones of {tracks:?} to begin with"),
        );
        shoot(a, "words");
        key(a, 17, "t", false, false);
        T.set(now());
        0.3
    }));
    s.push(Box::new(|a| {
        line(a, "T goes to the Czech ones", |w| {
            w.chars().any(|c| "řádekčý".contains(c) && !c.is_ascii())
        })
    }));
    s.push(Box::new(|a| {
        let (_, track, on, _) = a.subtitles_for_test();
        check(track == Some(1) && on, "the second track is read");
        shoot(a, "czech");
        key(a, 17, "t", false, false);
        0.6
    }));
    s.push(Box::new(|a| {
        let (_, track, on, (seen, ..)) = a.subtitles_for_test();
        check(
            track.is_none() && !on && !seen,
            "T after the last ones turns them off, for the next videos too",
        );
        key(a, 121, "", false, false);
        T.set(now());
        1.2
    }));
    s.push(Box::new(|a| {
        let (tracks, track, _, (seen, ..)) = a.subtitles_for_test();
        if tracks.is_empty() && now() - T.get() < 6.0 {
            return -0.05;
        }
        check(
            tracks == ["b beside.en.vtt", "b beside.srt"] && track.is_none() && !seen,
            format!("the next video has files next to it, {tracks:?}, and shows none"),
        );
        key(a, 17, "t", false, false);
        T.set(now());
        0.3
    }));
    s.push(Box::new(|a| {
        line(a, "T turns them on again", |w| {
            w.contains("line") || w.contains("row")
        })
    }));
    s.push(Box::new(|a| {
        let (_, track, on, _) = a.subtitles_for_test();
        check(track == Some(0) && on, "the file in English first");
        key(a, 17, "t", false, false);
        T.set(now());
        0.3
    }));
    s.push(Box::new(|a| {
        line(
            a,
            "an old file in the letters of Central Europe is read right",
            |w| w.chars().any(|c| "řčýůžť".contains(c)),
        )
    }));
    s.push(Box::new(|a| {
        shoot(a, "file");
        key(a, 53, "\u{1b}", false, false);
        0.6
    }));
    s.push(Box::new(|a| {
        let (.., (seen, ..)) = a.subtitles_for_test();
        check(
            !seen && !a.video_runs() && !a.probe().visible,
            "Esc leaves a video at once, with its subtitles",
        );
        0.0
    }));
}

fn sound(s: &mut Vec<Step>) {
    s.push(Box::new(|a| {
        let p = a.probe();
        check(
            p.shown.is_some() && !p.failed && p.size.w == 600.0,
            format!("the sound shows its cover, {:?}", p.size),
        );
        T.set(now());
        0.05
    }));
    s.push(Box::new(|a| {
        if !a.video_runs() && now() - T.get() < 6.0 {
            return -0.02;
        }
        let (p, (seen, playing, text, _)) = (a.probe(), a.film_bar_for_test());
        check(
            a.video_runs() && a.video_sounds(),
            format!("it plays by itself after {:.0} ms", (now() - T.get()) * 1e3),
        );
        check(
            p.len == 10 && p.index == 0 && a.sound_for_test().0,
            format!("among the sounds only, {} of them", p.len),
        );
        check(
            seen && playing && text.ends_with("0:03"),
            format!("with the bar, which says {text}"),
        );
        T.set(now());
        0.6
    }));
    s.push(Box::new(|a| {
        let (seen, ..) = a.film_bar_for_test();
        let (_, hidden, details) = a.sound_for_test();
        check(seen && hidden, "the bar stays and has no buttons for the size");
        check(
            details.contains("The Testers – First Song") && details.contains("Sine Waves (2024)"),
            format!("the details name it: {:?}", details.replace('\n', " | ")),
        );
        shoot(a, "cover");
        key(a, 124, "", false, false);
        0.4
    }));
    s.push(Box::new(|a| {
        let (at, ..) = a.film_for_test().unwrap_or_default();
        check(
            a.probe().index == 0 && at > 2.5 || a.probe().index == 1,
            format!("the arrow jumps in it, to {at:.2}"),
        );
        0.0
    }));
    s.push(Box::new(|a| {
        let p = a.probe();
        if !(p.index == 1 && a.video_runs()) && now() - T.get() < 9.0 {
            return -0.05;
        }
        check(
            p.index == 1 && a.video_runs(),
            format!("at its end the next one plays, after {:.1} s", now() - T.get()),
        );
        check(
            p.shown.is_some() && p.size.w == 1024.0,
            format!("with a note for its cover, {:?}", p.size),
        );
        shoot(a, "note");
        key(a, 49, " ", false, false);
        0.3
    }));
    s.push(Box::new(|a| {
        check(!a.video_runs() && a.film_for_test().is_some(), "Space stops it");
        a.run(crate::command::Command::ShowAll, 0.0);
        0.8
    }));
    s.push(Box::new(|a| {
        let p = a.probe();
        check(
            p.len == 1 && a.film_for_test().is_none() && !a.sound_for_test().0,
            format!("with everything shown there is only the photo, {} file", p.len),
        );
        a.run(crate::command::Command::ShowSounds, 0.0);
        0.5
    }));
    s.push(Box::new(|a| {
        check(a.probe().len == 10, "and the sounds come back with their choice");
        0.0
    }));
}

/// A folder with a long video, a short one and a photo, opened at the first.
fn preview(s: &mut Vec<Step>) {
    thread_local! { static AT: Cell<(u32, f64)> = const { Cell::new((0, 0.0)) }; }
    s.push(Box::new(|a| {
        check(a.preview_for_test().is_none(), "nothing moves around the photo");
        key(a, 36, "\r", false, false);
        2.5
    }));
    s.push(Box::new(|a| {
        let (name, pictures, at, shown, _) = a.preview_for_test().unwrap_or_default();
        check(
            name == "1 long.mp4" && pictures > 20 && shown,
            format!("the marked video moves in its thumbnail: {name}, {pictures} pictures, at {at:.1} s"),
        );
        AT.set((pictures, at));
        shoot(a, "moving");
        3.0
    }));
    s.push(Box::new(|a| {
        let (_, pictures, at, _, kept) = a.preview_for_test().unwrap_or_default();
        let (before, was) = AT.get();
        check(
            pictures > before + 40 && pictures < before + 100,
            format!("at its own speed: {} pictures in 3 s", pictures - before),
        );
        // The small video kept by a run before is one piece.
        check(
            kept || (at - was).abs() > 6.0,
            format!("and from other places of the video: {was:.1} s, then {at:.1} s, kept {kept}"),
        );
        shoot(a, "moving-on");
        a.hover_for_test(Some(1));
        0.15
    }));
    s.push(Box::new(|a| {
        let (name, pictures, ..) = a.preview_for_test().unwrap_or_default();
        check(
            name == "2 short.mp4" && pictures == 0,
            "the video under the mouse waits a moment",
        );
        1.5
    }));
    s.push(Box::new(|a| {
        let (name, pictures, at, shown, _) = a.preview_for_test().unwrap_or_default();
        check(
            name == "2 short.mp4" && pictures > 15 && shown,
            format!("then it moves instead: {pictures} pictures, at {at:.1} s"),
        );
        shoot(a, "under-mouse");
        a.hover_for_test(Some(2));
        1.0
    }));
    s.push(Box::new(|a| {
        let (name, pictures, ..) = a.preview_for_test().unwrap_or_default();
        check(
            name == "1 long.mp4" && pictures > 5,
            "over a photo the marked video moves again",
        );
        a.hover_for_test(None);
        key(a, 124, "", false, false);
        key(a, 124, "", false, false);
        0.8
    }));
    s.push(Box::new(|a| {
        check(
            a.probe().index == 2 && a.preview_for_test().is_none(),
            "nothing moves when a photo is marked",
        );
        shoot(a, "photo");
        key(a, 123, "", false, false);
        1.2
    }));
    s.push(Box::new(|a| {
        let (name, pictures, ..) = a.preview_for_test().unwrap_or_default();
        check(
            name == "2 short.mp4" && pictures > 5,
            format!("the left arrow marks the short video and it moves: {pictures}"),
        );
        6.5
    }));
    s.push(Box::new(|a| {
        let (_, pictures, at, shown, kept) = a.preview_for_test().unwrap_or_default();
        check(
            kept && shown && pictures > 100,
            format!("after one round it plays from the small video that was kept: at {at:.1} s"),
        );
        shoot(a, "kept");
        // Out of the thumbnails.
        key(a, 5, "g", false, false);
        0.6
    }));
    s.push(Box::new(|a| {
        check(
            a.preview_for_test().is_none(),
            "and stops when the thumbnails are left",
        );
        0.0
    }));
}

/// The opened photo has to contain a video.
fn video(s: &mut Vec<Step>) {
    s.push(Box::new(|a| {
        let (seen, playing, r) = a.motion_for_test();
        check(
            seen && !playing,
            format!("the photo has a button for its video at {r:?}"),
        );
        shoot(a, "still");
        let (x, y) = (r.origin.x + 20.0, r.origin.y + 20.0);
        a.hover_tip(Point::new(x, y));
        key(a, 35, "p", false, false);
        T.set(now());
        0.05
    }));
    s.push(Box::new(|a| {
        if !a.video_runs() && now() - T.get() < 4.0 {
            return -0.02;
        }
        check(
            a.video_runs(),
            format!("P plays the video after {:.0} ms", (now() - T.get()) * 1e3),
        );
        T.set(now());
        println!("     with sound: {}", a.video_sounds());
        shoot(a, "turning");
        0.7
    }));
    s.push(Box::new(|a| {
        check(a.motion_for_test().1, "the button offers a pause");
        shoot(a, "video");
        0.0
    }));
    s.push(Box::new(|a| {
        if a.video_runs() && now() - T.get() < 20.0 {
            return -0.02;
        }
        println!("     the video ended after {:.1} s", now() - T.get());
        check(
            !a.motion_for_test().1,
            "at the end the photo comes back by itself",
        );
        0.4
    }));
    s.push(Box::new(|a| {
        shoot(a, "back");
        key(a, 35, "p", false, false);
        T.set(now());
        0.05
    }));
    s.push(Box::new(|a| {
        if !a.video_runs() && now() - T.get() < 4.0 {
            return -0.02;
        }
        check(a.video_runs(), "it plays again");
        0.4
    }));
    s.push(Box::new(|a| {
        key(a, 35, "p", false, false);
        check(!a.video_runs() && !a.motion_for_test().1, "and P stops it");
        0.4
    }));
    // In a window the button stays in its corner and gives way to the panel on the right.
    s.push(Box::new(|a| {
        key(a, 36, "\r", false, false);
        key(a, 5, "g", false, false);
        a.resize_for_test(1000.0, 640.0);
        0.8
    }));
    s.push(Box::new(|a| {
        let (seen, _, r) = a.motion_for_test();
        check(
            seen && r.origin.x == 948.0,
            format!("the button in a window is at {r:?}"),
        );
        key(a, 20, "3", false, false);
        0.8
    }));
    s.push(Box::new(|a| {
        let (p, (_, _, r)) = (a.probe(), a.motion_for_test());
        let i = p.panel[2];
        let apart = r.origin.x + r.size.width <= i.x || r.origin.y >= i.bottom() || r.origin.y + 40.0 <= i.y;
        check(
            p.open[2] && apart,
            format!("the panel {i:?} does not cover it, {r:?}"),
        );
        shoot(a, "window");
        key(a, 20, "3", false, false);
        key(a, 5, "g", false, false);
        key(a, 36, "\r", false, false);
        0.8
    }));
    s.push(settle(2.0));
}

fn browse(s: &mut Vec<Step>) {
    // Prepared neighbours: one key press at a time, at changing phases of the refresh.
    for i in 0..14 {
        s.push(Box::new(move |a| {
            if i == 0 {
                a.samples();
            }
            key(a, 124, "", false, false);
            0.35 + i as f64 * 0.0037
        }));
    }
    s.push(Box::new(|a| {
        let l: Vec<f64> = a.samples().iter().map(|s| s.presented - s.event).collect();
        println!("     key to display, prepared images: {}", stats(l.clone()));
        check(
            l.iter().filter(|x| **x < 0.050).count() * 10 >= l.len() * 8,
            "prepared images within about two refreshes",
        );
        0.0
    }));
    // A held key.
    for i in 0..60 {
        s.push(Box::new(move |a| {
            key(a, 124, "", i > 0, false);
            0.033
        }));
    }
    s.push(Box::new(|a| {
        let n = a.samples().len();
        println!(
            "     held for 2 s: {n} images drawn, now at {}",
            a.probe().index + 1
        );
        let p = a.probe();
        check(
            n >= 20 || p.index + 1 == p.len,
            "images keep coming while the key is held",
        );
        key(a, 124, "", false, true);
        T.set(now());
        0.0
    }));
    s.push(settle(2.0));
    s.push(Box::new(|a| {
        println!("     settled {:.0} ms after release", (now() - T.get()) * 1e3);
        let p = a.probe();
        println!("     decoded images take {} MiB", p.used >> 20);
        0.5
    }));
    s.push(Box::new(|a| {
        check(
            a.probe().refined || a.probe().zoom >= 1.0 || a.probe().failed,
            "the resting image is resampled in full quality",
        );
        let i = a.probe().index;
        a.scrolled(
            ScrollEvent {
                dy: -1.0,
                ..Default::default()
            },
            false,
            Point::new(500., 500.),
            now(),
        );
        check(a.probe().index != i, "wheel moves to another image");
        0.4
    }));
}

fn zoom(s: &mut Vec<Step>) {
    s.push(Box::new(|a| {
        for k in [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp] {
            mouse(a, k, 700.0, 400.0);
        }
        0.5
    }));
    s.push(Box::new(|a| {
        check(
            a.probe().zoom >= 1.0,
            format!("a click goes to {:.2}", a.probe().zoom),
        );
        shoot(a, "detail");
        a.samples();
        T.set(now());
        mouse(a, NSEventType::LeftMouseDown, 700.0, 400.0);
        0.0
    }));
    // Dragging in a circle at 125 Hz.
    for i in 0..250 {
        s.push(Box::new(move |a| {
            let t = i as f64 * 0.05;
            mouse(
                a,
                NSEventType::LeftMouseDragged,
                700.0 + 300.0 * t.sin(),
                400.0 + 200.0 * t.cos(),
            );
            (T.get() + (i + 1) as f64 * 0.008 - now()).max(0.0)
        }));
    }
    s.push(frames("dragging"));
    s.push(Box::new(|a| {
        mouse(a, NSEventType::LeftMouseUp, 700.0, 400.0);
        0.2
    }));
    s.push(Box::new(|a| {
        a.samples();
        T.set(now());
        0.0
    }));
    for i in 0..250 {
        s.push(Box::new(move |a| {
            let e = ScrollEvent {
                dy: if i / 60 % 2 == 0 { -2.0 } else { 2.0 },
                precise: true,
                gesture: true,
                modifier: true,
                ..Default::default()
            };
            a.scrolled(e, false, Point::new(700., 400.), now());
            (T.get() + (i + 1) as f64 * 0.008 - now()).max(0.0)
        }));
    }
    s.push(frames("zooming"));
}

fn frames(what: &'static str) -> Step {
    Box::new(move |a| {
        let v = a.samples();
        let mut t: Vec<f64> = v.iter().map(|s| s.presented).collect();
        t.sort_by(f64::total_cmp);
        let gaps: Vec<f64> = t.windows(2).map(|w| w[1] - w[0]).collect();
        let late = gaps.iter().filter(|g| **g > 0.025).count();
        let fps = gaps.len() as f64 / (t.last().unwrap_or(&1.0) - t.first().unwrap_or(&0.0));
        println!(
            "     {what}: {fps:.1} frames per second, {late} late of {}, input to display {}",
            gaps.len(),
            stats(v.iter().map(|s| s.presented - s.event).collect())
        );
        check(fps > 55.0, format!("{what} keeps the refresh rate"));
        0.0
    })
}

/// Walks through the whole folder, whatever is in it.
fn formats(s: &mut Vec<Step>) {
    let n = std::env::var("SVIF_COUNT")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(1);
    for _ in 0..n {
        s.push(settle(3.0));
        s.push(Box::new(|a| {
            let p = a.probe();
            println!(
                "     {:2} {:24} {}",
                p.index + 1,
                p.name,
                if p.failed { "cannot be read" } else { "" }
            );
            shoot(a, &format!("f{}", p.index + 1));
            key(a, 49, " ", false, false);
            0.12
        }));
    }
}

/// Changes made in the folder, trash and undo. Runs in a disposable folder on a disk image.
fn files(s: &mut Vec<Step>, dir: PathBuf) {
    use crate::command::Command;
    let (d1, d2, d3) = (dir.clone(), dir.clone(), dir);
    s.push(Box::new(move |a| {
        T.set(a.probe().len as f64);
        std::fs::copy(d1.join(a.probe().name), d1.join("IMG_1b.jpg")).unwrap();
        0.8
    }));
    s.push(Box::new(move |a| {
        let p = a.probe();
        check(
            p.len as f64 == T.get() + 1.0,
            format!("a new file appears in the list, {} files", p.len),
        );
        std::fs::remove_file(d2.join("IMG_1b.jpg")).unwrap();
        0.8
    }));
    s.push(Box::new(|a| {
        check(a.probe().len as f64 == T.get(), "and disappears again");
        a.run(Command::Negative, 0.0);
        a.run(Command::Trash, 0.0);
        0.8
    }));
    s.push(Box::new(|a| {
        let p = a.probe();
        check(
            p.len as f64 == T.get() - 1.0,
            format!("trash removes the image, now {} is shown", p.name),
        );
        check(
            p.shown.is_some_and(|s| Some(s.0) == p.current),
            "the next image is on screen",
        );
        a.run(Command::Undo, 0.0);
        0.8
    }));
    s.push(Box::new(move |a| {
        let p = a.probe();
        check(p.len as f64 == T.get(), format!("undo brings back {}", p.name));
        check(a.edit_for_test().look.negative, "with its changes");
        a.run(Command::Undo, 0.0);
        check(a.edit_for_test().is_empty(), "which can be undone");
        for f in std::fs::read_dir(&d3)
            .unwrap()
            .flatten()
            .filter(|f| f.path().extension().is_some())
        {
            std::fs::remove_file(f.path()).unwrap();
        }
        1.0
    }));
    s.push(Box::new(|a| {
        check(a.empty(), "an emptied folder shows the empty state");
        shoot(a, "empty");
        0.1
    }));
}

/// A folder with thousands of photos.
fn many(s: &mut Vec<Step>) {
    s.push(Box::new(|a| {
        println!("     {} files", a.probe().len);
        key(a, 18, "+", false, false);
        T.set(now());
        0.05
    }));
    s.push(Box::new(|a| {
        if a.strip().missing() > 0 && now() - T.get() < 5.0 {
            return -0.01;
        }
        check(
            a.strip().missing() == 0,
            format!(
                "visible thumbnails are ready {:.0} ms after opening",
                (now() - T.get()) * 1e3
            ),
        );
        0.0
    }));
    s.push(Box::new(|_| {
        COST.set(vec![]);
        0.0
    }));
    for i in 0..180 {
        s.push(Box::new(move |a| {
            let t = now();
            a.strip().scroll_by(if i % 60 < 50 { 90.0 } else { 6000.0 });
            COST.with_borrow_mut(|c| c.push(now() - t));
            0.012
        }));
    }
    s.push(Box::new(|_| {
        let c = COST.take();
        println!("     one scroll step on the main thread: {}", stats(c.clone()));
        check(
            c.iter().filter(|x| **x > 0.008).count() <= 2,
            "scrolling thumbnails leaves time for every frame",
        );
        T.set(now());
        0.0
    }));
    s.push(Box::new(|a| {
        if a.strip().missing() > 0 && now() - T.get() < 5.0 {
            return -0.01;
        }
        println!(
            "     thumbnails complete {:.0} ms after the last scroll",
            (now() - T.get()) * 1e3
        );
        shoot(a, "many");
        0.0
    }));
}

/// A start without a photo. The folder that should open is in `SVIF_SELFTEST`, and the settings
/// say how. An empty one means the empty screen.
fn launch(s: &mut Vec<Step>, dir: PathBuf) {
    let wanted = dir.clone();
    s.push(Box::new(|a| {
        a.come_back();
        1.2
    }));
    s.push(Box::new(move |a| {
        let p = a.probe();
        if wanted.as_os_str() == "nothing" {
            check(
                p.visible && !p.grid && !p.windowed && a.empty(),
                "the empty screen waits",
            );
            shoot(a, "nothing");
            return 0.0;
        }
        let (tree, _) = a.tree().selected_for_test();
        check(
            p.visible && p.grid && p.windowed && tree == wanted,
            format!("the browser starts in {}", tree.display()),
        );
        println!("     {} files, message {:?}", p.len, a.status_for_test().0);
        shoot(a, "start");
        0.0
    }));
    // A file that comes at the last moment wins over the browser.
    let photo = std::env::var_os("SVIF_PHOTO").map(PathBuf::from);
    if let Some(f) = photo {
        s.push(Box::new(|a| {
            a.leave();
            a.nothing_for_test();
            0.5
        }));
        s.push(Box::new(move |a| {
            a.come_back();
            a.open(vec![f.clone()]);
            0.1
        }));
        s.push(settle(4.0));
        s.push(Box::new(|a| {
            let p = a.probe();
            check(
                p.visible && !p.grid && !p.windowed,
                "a photo opened during the start is in full screen",
            );
            shoot(a, "photo-wins");
            0.0
        }));
    }
    s.push(Box::new(|_| std::process::exit(BAD.get().min(1) as i32)));
}

/// Pictures for the README, made by `scripts/pictures.sh` from a folder of drawn photos.
fn pictures(s: &mut Vec<Step>) {
    use crate::command::Command::*;
    use NSEventType as T;
    use svif_core::look::Control;
    fn pull(a: &App, from: (f64, f64), to: (f64, f64)) {
        let at = |k: f64| a.spot_for_test(from.0 + (to.0 - from.0) * k, from.1 + (to.1 - from.1) * k);
        mouse(a, T::LeftMouseDown, at(0.0).x, at(0.0).y);
        for i in 1..=10 {
            let p = at(i as f64 / 10.0);
            mouse(a, T::LeftMouseDragged, p.x, p.y);
        }
        mouse(a, T::LeftMouseUp, at(1.0).x, at(1.0).y);
    }
    // Two changed photos further in the folder.
    for (steps, c) in [(3, ToneSepia), (3, ToneMono)] {
        s.push(Box::new(move |a| {
            (0..steps).for_each(|_| a.run(Next, 0.0));
            0.3
        }));
        s.push(settle(4.0));
        s.push(Box::new(move |a| {
            a.run(c, 0.0);
            0.3
        }));
    }
    s.push(Box::new(|a| {
        (0..6).for_each(|_| a.run(Prev, 0.0));
        key(a, 29, "0", false, false);
        // The message about the last change goes away.
        3.0
    }));
    s.push(settle(4.0));
    s.push(Box::new(|a| {
        check(
            a.dots_for_test() == 2,
            "changed colors put a dot on the thumbnail",
        );
        a.run(ToneSepia, 0.0);
        check(a.dots_for_test() == 3, "at once");
        a.run(Undo, 0.0);
        check(a.dots_for_test() == 2, "and undo removes it");
        3.0
    }));
    s.push(settle(4.0));
    s.push(Box::new(|a| {
        shoot(a, "viewer");
        key(a, 29, "0", false, false);
        key(a, 8, "c", false, false);
        key(a, 20, "3", false, false);
        0.8
    }));
    s.push(Box::new(|a| {
        shoot(a, "crop");
        key(a, 53, "\u{1b}", false, false);
        a.slider_changed(Control::Exposure as isize, 25.0, true);
        a.slider_changed(Control::Contrast as isize, 20.0, true);
        a.slider_changed(Control::Shadows as isize, 35.0, true);
        a.slider_changed(Control::Temperature as isize, 30.0, true);
        a.slider_changed(Control::Vibrance as isize, 40.0, true);
        a.run(FlipAcross, 0.0);
        a.run(Undo, 0.0);
        a.run(Adjust, 0.0);
        key(a, 32, "u", false, false);
        3.0
    }));
    s.push(Box::new(|a| {
        shoot(a, "light");
        a.run(Adjust, 0.0);
        key(a, 32, "u", false, false);
        a.run(Next, 0.0);
        0.4
    }));
    s.push(settle(4.0));
    s.push(Box::new(|a| {
        key(a, 45, "n", false, false);
        // An ellipse around the sun, an arrow to the summit and a text at its end.
        key(a, 25, "9", false, false);
        pull(a, (0.46, 0.17), (0.62, 0.41));
        key(a, 26, "7", false, false);
        pull(a, (0.24, 0.30), (0.35, 0.46));
        key(a, 29, "0", false, false);
        let p = a.spot_for_test(0.13, 0.24);
        mouse(a, T::LeftMouseDown, p.x, p.y);
        mouse(a, T::LeftMouseUp, p.x, p.y);
        if let Some(t) = a.studio_field().currentEditor() {
            unsafe {
                #[allow(deprecated)]
                t.insertText(&NSString::from_str("Our way up"));
            }
        }
        0.3
    }));
    s.push(Box::new(|a| {
        let p = a.spot_for_test(0.5, 0.85);
        mouse(a, T::LeftMouseDown, p.x, p.y);
        mouse(a, T::LeftMouseUp, p.x, p.y);
        3.0
    }));
    s.push(Box::new(|a| {
        check(a.studio_for_test().0.marks.len() == 3, "three marks are drawn");
        shoot(a, "drawing");
        key(a, 53, "\u{1b}", false, false);
        key(a, 36, "\r", false, false);
        0.6
    }));
    s.push(Box::new(|a| {
        a.resize_for_test(1300.0, 814.0);
        3.0
    }));
    s.push(tiles("browser"));
}

/// The photo is the same for the eye, the file is not.
fn add_byte(f: &std::path::Path) {
    use std::io::Write;
    let mut f = std::fs::File::options().append(true).open(f).unwrap();
    f.write_all(b" ").unwrap();
}

/// Changes with their steps survive a restart. The folder is written to, it needs three photos.
fn memory(s: &mut Vec<Step>, file: PathBuf) {
    use crate::command::Command::*;
    use std::time::SystemTime;
    use svif_core::look::{Control, Tone};
    let dir = file.parent().unwrap().to_path_buf();
    let renamed = file.with_file_name("renamed.jpg");
    let copies = dir.join("copies");
    let restart = |file: PathBuf| -> Step {
        Box::new(move |a| {
            a.forget_for_test();
            a.open(vec![file.clone()]);
            0.1
        })
    };
    s.push(Box::new(|a| {
        check(
            a.history_for_test().0.is_empty(),
            "nothing is remembered at first",
        );
        key(a, 32, "u", false, false);
        0.3
    }));
    s.push(Box::new(|a| {
        check(a.history_for_test().2, "U opens the history");
        shoot(a, "history-empty");
        a.run(RotateRight, 0.0);
        a.slider_changed(Control::Exposure as isize, 20.0, false);
        a.slider_changed(Control::Exposure as isize, 45.0, true);
        a.run(ToneSepia, 0.0);
        a.run(Negative, 0.0);
        0.5
    }));
    s.push(Box::new(|a| {
        let (names, at, _) = a.history_for_test();
        check(names.len() == 5 && at == 4, format!("steps {names:?}, at {at}"));
        shoot(a, "history");
        unsafe { a.history_view().row_for_test(1).unwrap().performClick(None) };
        0.5
    }));
    s.push(Box::new(|a| {
        let e = a.edit_for_test();
        check(
            a.history_for_test().1 == 1 && e.turn == 1 && e.look.is_empty(),
            "a click goes back three steps",
        );
        shoot(a, "history-back");
        a.run(Undo, 0.0);
        check(a.edit_for_test().is_empty(), "undo goes on from there");
        a.run(Redo, 0.0);
        a.run(Redo, 0.0);
        check(a.history_for_test().1 == 2, "and redo goes forward");
        unsafe { a.history_view().row_for_test(3).unwrap().performClick(None) };
        let e = a.edit_for_test();
        check(
            e.look.tone == Tone::Sepia && !e.look.negative,
            "a click goes forward",
        );
        1.6
    }));
    s.push(restart(file.clone()));
    s.push(settle(4.0));
    s.push(Box::new(|a| {
        let (names, at, _) = a.history_for_test();
        let e = a.edit_for_test();
        check(
            names.len() == 5 && at == 3 && e.look.tone == Tone::Sepia && e.turn == 1,
            format!("after a restart: {names:?}, at {at}"),
        );
        shoot(a, "restarted");
        a.run(Undo, 0.0);
        check(a.history_for_test().1 == 2, "undo works with earlier steps");
        a.run(Redo, 0.0);
        check(a.history_for_test().1 == 3, "and so does redo");
        1.6
    }));
    let (from, to) = (file.clone(), renamed.clone());
    s.push(Box::new(move |a| {
        std::fs::rename(&from, &to).unwrap();
        // The step of the next start.
        let _ = a;
        0.2
    }));
    s.push(restart(renamed.clone()));
    s.push(settle(4.0));
    s.push(Box::new(|_| 1.5));
    let f = renamed.clone();
    s.push(Box::new(move |a| {
        check(
            a.history_for_test().1 == 3 && a.probe().name == "renamed.jpg",
            "a renamed photo is recognized",
        );
        let f = std::fs::File::options().write(true).open(&f).unwrap();
        f.set_modified(SystemTime::now()).unwrap();
        0.0
    }));
    s.push(restart(renamed.clone()));
    s.push(until(
        "only the time of the photo is new, it keeps its steps",
        10.0,
        |a| a.history_for_test().1 == 3 && a.edit_for_test().turn == 1 && a.message_for_test().is_none(),
    ));
    let f = renamed.clone();
    s.push(Box::new(move |_| {
        add_byte(&f);
        1.6
    }));
    s.push(restart(renamed.clone()));
    s.push(settle(4.0));
    s.push(Box::new(|a| {
        let told = a.message_for_test();
        check(
            a.edit_for_test().is_empty() && told.is_some(),
            format!("a photo written by another program is left alone: {told:?}"),
        );
        shoot(a, "outdated");
        a.run(Next, 0.0);
        0.4
    }));
    s.push(settle(4.0));
    s.push(Box::new(|a| {
        check(a.message_for_test().is_none(), "the offer stays at its photo");
        a.run(RotateLeft, 0.0);
        a.run(Prev, 0.0);
        0.4
    }));
    s.push(settle(4.0));
    s.push(Box::new(|a| {
        check(a.message_for_test().is_some(), "and is there again");
        key(a, 53, "\u{1b}", false, false);
        check(!a.history_for_test().2, "Esc closes the history");
        key(a, 32, "u", false, false);
        a.run(FlipAcross, 0.0);
        let (names, at, _) = a.history_for_test();
        check(
            names.len() == 6 && at == 5 && a.edit_for_test().flip,
            format!("a new change keeps the earlier steps: {names:?}, at {at}"),
        );
        1.6
    }));
    let f = renamed.clone();
    s.push(Box::new(move |_| {
        // A change of the time alone is not reported by the system.
        add_byte(&f);
        0.1
    }));
    s.push(until("a file changed while Svif runs is noticed", 10.0, |a| {
        a.message_for_test().is_some() && a.edit_for_test().is_empty()
    }));
    s.push(settle(4.0));
    s.push(Box::new(|a| {
        check(
            a.exchange_for_test(),
            "photos that exchange names keep their steps",
        );
        a.run(UseEdits, 0.0);
        check(
            a.edit_for_test().flip && a.message_for_test().is_none(),
            "the button uses the earlier changes",
        );
        key(a, 5, "g", false, false);
        0.8
    }));
    s.push(tiles("changed-grid"));
    s.push(Box::new(|a| {
        T.set(a.probe().frame.w);
        a.resize_for_test(900.0, 560.0);
        0.5
    }));
    s.push(tiles("changed-grid-small"));
    s.push(Box::new(|a| {
        key(a, 5, "g", false, false);
        a.run(PinLeft, 0.0);
        a.run(Adjust, 0.0);
        0.8
    }));
    s.push(settle(4.0));
    s.push(Box::new(|a| {
        shoot(a, "all-panels-small");
        a.run(Help, 0.0);
        0.3
    }));
    s.push(Box::new(|a| {
        shoot(a, "help-small");
        a.run(Help, 0.0);
        a.run(Adjust, 0.0);
        a.run(PinLeft, 0.0);
        key(a, 5, "g", false, false);
        0.5
    }));
    let to = copies.clone();
    s.push(Box::new(move |a| {
        check(a.unsaved_for_test() == 2, "two photos are changed");
        std::fs::create_dir_all(&to).unwrap();
        a.save_all_for_test(to.clone());
        check(!a.quit_for_test(), "quitting waits for the copies");
        0.1
    }));
    s.push(until("all copies are written", 15.0, |a| {
        a.unsaved_for_test() == 0
    }));
    s.push(Box::new(move |a| {
        let n = std::fs::read_dir(&copies).unwrap().count();
        check(
            n == 2 && a.unsaved_for_test() == 0,
            format!("{n} copies are saved, {} photos left", a.unsaved_for_test()),
        );
        shoot(a, "all-saved");
        a.run(Undo, 0.0);
        0.6
    }));
    s.push(Box::new(|a| {
        check(a.edit_for_test().flip, "saved changes can be gone back to");
        a.run(Redo, 0.0);
        key(a, 5, "g", false, false);
        0.3
    }));
    s.push(settle(4.0));
    // Photos opened together. One of them was renamed since it was changed.
    let again = dir.join("again.jpg");
    s.push(Box::new(|a| {
        a.run(FlipDown, 0.0);
        check(!a.edit_for_test().is_empty(), "the photo is changed again");
        1.6
    }));
    let to = again.clone();
    s.push(Box::new(move |a| {
        let other = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path());
        let mut other = other.filter(|p| svif_core::list::is_image(p) && *p != renamed);
        let other = other.next().expect("another photo");
        std::fs::rename(&renamed, &to).unwrap();
        a.forget_for_test();
        a.open(vec![to.clone(), other]);
        0.1
    }));
    s.push(until(
        "a renamed photo is recognized among chosen ones",
        10.0,
        |a| a.probe().len == 2 && a.probe().name == "again.jpg" && !a.edit_for_test().is_empty(),
    ));
    s.push(settle(4.0));
    // Nobody watches them, so the change is found out only when a copy is to be made.
    let late = again.with_file_name("late.png");
    let last = again.clone();
    let to = late.clone();
    s.push(Box::new(move |a| {
        add_byte(&again);
        check(!a.edit_for_test().is_empty(), "the change is not known yet");
        a.save_for_test("late.png");
        0.1
    }));
    s.push(until(
        "a photo changed meanwhile keeps its changes aside",
        10.0,
        |a| a.message_for_test().is_some() && a.edit_for_test().is_empty(),
    ));
    s.push(Box::new(move |a| {
        check(!to.exists(), "and no copy is made of it");
        a.run(UseEdits, 0.0);
        check(!a.edit_for_test().is_empty(), "the user can still use them");
        a.save_for_test("late.png");
        0.1
    }));
    s.push(Box::new(move |a| {
        let done = late.exists();
        if !done && WAITED.get() < 10.0 {
            WAITED.set(WAITED.get() + 0.1);
            return -0.1;
        }
        WAITED.set(0.0);
        check(done && a.probe().len >= 2, "and save them");
        a.run(FlipDown, 0.0);
        check(!a.edit_for_test().is_empty(), "changed for the last time");
        // Written, read and written again.
        4.0
    }));
    // The same bytes, written again while Svif runs.
    let f = last.clone();
    s.push(restart(last.clone()));
    s.push(settle(4.0));
    s.push(Box::new(move |a| {
        check(!a.edit_for_test().is_empty(), "the changes are there");
        let bytes = std::fs::read(&f).unwrap();
        std::fs::write(&f, bytes).unwrap();
        2.5
    }));
    s.push(until(
        "a file with the same content keeps its changes",
        10.0,
        |a| !a.edit_for_test().is_empty() && a.message_for_test().is_none(),
    ));
    // Moved as to another disk: a new file, and the old one is gone.
    let moved = last.with_file_name("elsewhere").join("moved.jpg");
    let to = moved.clone();
    s.push(Box::new(move |_| {
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        let time = std::fs::metadata(&last).unwrap().modified().unwrap();
        std::fs::copy(&last, &to).unwrap();
        let f = std::fs::File::options().write(true).open(&to).unwrap();
        f.set_modified(time).unwrap();
        std::fs::remove_file(&last).unwrap();
        0.1
    }));
    s.push(restart(moved.clone()));
    s.push(until("a photo from another disk is recognized", 10.0, |a| {
        a.probe().name == "moved.jpg" && !a.edit_for_test().is_empty()
    }));
    s.push(Box::new(|_| 2.0));
    s.push(restart(moved));
    s.push(settle(4.0));
    s.push(Box::new(|a| {
        check(!a.edit_for_test().is_empty(), "and it is remembered there");
        shoot(a, "moved");
        0.3
    }));
}

/// Retouching, drawing and the canvas. The folder gets one new file, `kresba.png`.
fn studio(s: &mut Vec<Step>) {
    use crate::command::Command::*;
    use NSEventType as T;
    use svif_core::geom::{Rect, Size};
    use svif_core::mark::Figure;
    thread_local! {
        static WAS: RefCell<Option<Shot>> = RefCell::default();
        static SIZE: Cell<Size> = Cell::default();
        static FILE: RefCell<PathBuf> = RefCell::default();
    }
    const PLAIN: NSEventModifierFlags = NSEventModifierFlags::empty();
    // Places in the photo, 0 to 1.
    fn pull(a: &App, from: (f64, f64), to: (f64, f64), mods: NSEventModifierFlags) {
        let at = |k: f64| a.spot_for_test(from.0 + (to.0 - from.0) * k, from.1 + (to.1 - from.1) * k);
        mouse_with(a, T::LeftMouseDown, at(0.0).x, at(0.0).y, mods, 1);
        for i in 1..=10 {
            let p = at(i as f64 / 10.0);
            mouse_with(a, T::LeftMouseDragged, p.x, p.y, mods, 1);
        }
        mouse_with(a, T::LeftMouseUp, at(1.0).x, at(1.0).y, mods, 1);
    }
    fn near(a: &App, i: &Shot, u: f64, v: f64) -> [u8; 3] {
        let (p, k) = (a.spot_for_test(u, v), a.probe().display.expect("a display").1);
        i.at((p.x * k) as usize, (p.y * k) as usize)
    }
    let differ = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).map(|(a, b)| a.abs_diff(b) as u32).sum::<u32>();
    /// Waits for the pixels.
    fn painted(what: &'static str) -> Step {
        Box::new(move |a| {
            let ready = a.studio_for_test().2;
            if ready || WAITED.get() > 4.0 {
                check(
                    ready,
                    format!("{what} is painted after {:.0} ms", WAITED.get() * 1e3),
                );
                WAITED.set(0.0);
                return 0.15;
            }
            WAITED.set(WAITED.get() + 0.005);
            -0.005
        })
    }

    s.push(Box::new(|a| {
        SIZE.set(a.probe().size);
        WAS.set(shoot(a, "plain"));
        key(a, 38, "j", false, false);
        check(a.studio_for_test().1, "J opens retouching");
        pull(a, (0.3, 0.3), (0.34, 0.3), PLAIN);
        0.01
    }));
    s.push(painted("healing"));
    s.push(Box::new(|a| {
        let e = a.studio_for_test().0;
        check(
            e.strokes.len() == 1 && e.strokes[0].from.is_some(),
            "healing found its source",
        );
        shoot(a, "healed");
        // The clone brush asks for a source first.
        key(a, 20, "3", false, false);
        pull(a, (0.6, 0.6), (0.7, 0.6), PLAIN);
        check(
            a.studio_for_test().0.strokes.len() == 1,
            "nothing is cloned without a source",
        );
        let p = a.spot_for_test(0.25, 0.25);
        mouse_with(a, T::LeftMouseDown, p.x, p.y, NSEventModifierFlags::Option, 1);
        mouse_with(a, T::LeftMouseUp, p.x, p.y, NSEventModifierFlags::Option, 1);
        pull(a, (0.6, 0.6), (0.7, 0.65), PLAIN);
        check(a.studio_for_test().0.strokes.len() == 2, "one pull is one stroke");
        0.01
    }));
    s.push(painted("cloning"));
    s.push(Box::new(move |a| {
        let i = shoot(a, "cloned").expect("a picture");
        WAS.with_borrow(|w| {
            let w = w.as_ref().unwrap();
            let (is, want) = (near(a, &i, 0.6, 0.6), near(a, w, 0.25, 0.25));
            check(
                differ(is, want) < 40,
                format!("the place is a copy: {is:?} {want:?}"),
            );
        });
        a.run(Undo, 0.0);
        check(
            a.studio_for_test().0.strokes.len() == 1 && a.studio_for_test().1,
            "one step back, the tools stay",
        );
        a.run(Undo, 0.0);
        0.4
    }));
    s.push(Box::new(move |a| {
        let i = shoot(a, "back").expect("a picture");
        WAS.with_borrow(|w| {
            let w = w.as_ref().unwrap();
            for (u, v) in [(0.6, 0.6), (0.32, 0.3)] {
                check(
                    differ(near(a, &i, u, v), near(a, w, u, v)) < 4,
                    "the photo is as before",
                );
            }
        });
        a.run(Redo, 0.0);
        a.run(Redo, 0.0);
        0.01
    }));
    s.push(painted("everything again"));
    s.push(Box::new(|a| {
        key(a, 45, "n", false, false);
        check(a.studio_for_test().1, "N changes to drawing");
        // Arrow, rectangle, ellipse, line, pen.
        pull(a, (0.1, 0.8), (0.3, 0.6), PLAIN);
        key(a, 28, "8", false, false);
        a.run(Ink4, 0.0);
        pull(a, (0.4, 0.1), (0.6, 0.3), PLAIN);
        key(a, 25, "9", false, false);
        a.run(Filled, 0.0);
        pull(a, (0.7, 0.1), (0.9, 0.3), NSEventModifierFlags::Shift);
        a.run(Filled, 0.0);
        key(a, 22, "6", false, false);
        pull(a, (0.1, 0.9), (0.9, 0.93), NSEventModifierFlags::Shift);
        key(a, 23, "5", false, false);
        pull(a, (0.75, 0.5), (0.9, 0.8), PLAIN);
        let e = a.studio_for_test().0;
        check(e.marks.len() == 5, format!("{} marks", e.marks.len()));
        let even = matches!(e.marks[2].figure, Figure::Oval(r) if (r.w - r.h).abs() < 1.0);
        let level = matches!(e.marks[3].figure, Figure::Line(p, q) if (p.y - q.y).abs() < 1.0);
        check(even && level, "Shift makes a circle and a level line");
        // A click makes nothing.
        let p = a.spot_for_test(0.5, 0.5);
        key(a, 22, "6", false, false);
        mouse(a, T::LeftMouseDown, p.x, p.y);
        mouse(a, T::LeftMouseUp, p.x, p.y);
        check(a.studio_for_test().0.marks.len() == 5, "a click draws nothing");
        a.run(Undo, 0.0);
        mouse(a, T::LeftMouseDown, p.x, p.y);
        mouse(a, T::LeftMouseUp, p.x, p.y);
        a.run(Redo, 0.0);
        check(
            a.studio_for_test().0.marks.len() == 5,
            "and keeps what can be redone",
        );
        0.5
    }));
    s.push(Box::new(|a| {
        let i = shoot(a, "drawn").expect("a picture");
        let c = near(a, &i, 0.4, 0.2);
        check(c[2] > 200 && c[0] < 110, format!("the rectangle is blue: {c:?}"));
        // Moves the rectangle by its side and stretches it by its corner.
        key(a, 18, "1", false, false);
        pull(a, (0.4, 0.2), (0.45, 0.25), PLAIN);
        let Figure::Box(r) = a.studio_for_test().0.marks[1].figure else {
            panic!()
        };
        let w = SIZE.get().w;
        check(
            (r.x / w - 0.45).abs() < 0.01 && (r.w / w - 0.2).abs() < 0.01,
            "it is moved",
        );
        pull(a, (0.65, 0.35), (0.55, 0.45), PLAIN);
        let Figure::Box(r) = a.studio_for_test().0.marks[1].figure else {
            panic!()
        };
        check((r.w / w - 0.1).abs() < 0.01, "its corner is pulled");
        0.4
    }));
    s.push(Box::new(|a| {
        shoot(a, "chosen");
        let n = a.studio_for_test().0.marks.len();
        key(a, 51, "\u{7f}", false, false);
        check(
            a.studio_for_test().0.marks.len() == n - 1,
            "Delete removes the chosen mark",
        );
        a.run(Undo, 0.0);
        check(a.studio_for_test().0.marks.len() == n, "and it can be taken back");
        // Delete in the middle of a drag, then the mouse goes on.
        let (p, q) = (a.spot_for_test(0.45, 0.25), a.spot_for_test(0.5, 0.3));
        mouse(a, T::LeftMouseDown, p.x, p.y);
        mouse(a, T::LeftMouseDragged, q.x, q.y);
        key(a, 51, "\u{7f}", false, false);
        let left = a.studio_for_test().0.marks;
        mouse(a, T::LeftMouseDragged, p.x, p.y);
        mouse(a, T::LeftMouseUp, p.x, p.y);
        check(
            left.len() == n - 1 && a.studio_for_test().0.marks == left,
            "a removed mark is not dragged",
        );
        a.run(Undo, 0.0);
        a.run(Undo, 0.0);
        check(a.studio_for_test().0.marks.len() == n, "both steps go back");
        key(a, 29, "0", false, false);
        let p = a.spot_for_test(0.35, 0.45);
        mouse(a, T::LeftMouseDown, p.x, p.y);
        mouse(a, T::LeftMouseUp, p.x, p.y);
        check(a.studio_for_test().3, "a click starts a text");
        let t = a.studio_field().currentEditor();
        check(t.is_some(), "the text gets the keyboard");
        if let Some(t) = t {
            unsafe {
                #[allow(deprecated)]
                t.insertText(&NSString::from_str("Žluťoučký kůň"));
            }
        }
        0.3
    }));
    s.push(Box::new(|a| {
        shoot(a, "typing");
        // A click elsewhere ends it.
        let p = a.spot_for_test(0.5, 0.75);
        mouse(a, T::LeftMouseDown, p.x, p.y);
        mouse(a, T::LeftMouseUp, p.x, p.y);
        let e = a.studio_for_test();
        let text =
            matches!(&e.0.marks.last().unwrap().figure, Figure::Text { text, .. } if text == "Žluťoučký kůň");
        check(!e.3 && text, "the text is in the picture");
        0.4
    }));
    s.push(Box::new(|a| {
        shoot(a, "text");
        key(a, 53, "\u{1b}", false, false);
        check(
            !a.studio_for_test().1 && a.probe().visible,
            "Esc only puts the tools away",
        );
        // Marks go with the photo.
        a.run(RotateRight, 0.0);
        0.4
    }));
    s.push(Box::new(|a| {
        shoot(a, "turned");
        a.run(RotateLeft, 0.0);
        let z = SIZE.get();
        a.canvas_for_test(
            Rect::new(-600.0, -300.0, z.w + 1200.0, z.h + 600.0),
            [255, 214, 10],
        );
        check(a.probe().size.w == z.w + 1200.0, "the canvas is larger");
        0.5
    }));
    s.push(Box::new(move |a| {
        let i = shoot(a, "canvas").expect("a picture");
        let c = near(a, &i, 0.02, 0.5);
        check(
            c[0] > 200 && c[1] > 180 && c[2] < 120,
            format!("yellow around: {c:?}"),
        );
        WAS.set(Some(i));
        a.save_for_test("kresba.png");
        3.0
    }));
    s.push(settle(4.0));
    s.push(Box::new(move |a| {
        let p = a.probe();
        check(p.name == "kresba.png", format!("the copy {} is selected", p.name));
        let first = PathBuf::from(std::env::var_os("SVIF_SELFTEST").unwrap_or_default());
        FILE.set(first.with_file_name("kresba.png"));
        let i = shoot(a, "saved").expect("a picture");
        WAS.with_borrow(|w| {
            let w = w.as_ref().unwrap();
            let mut worst = (0, 0.0, 0.0);
            let mut far = 0;
            for y in 2..58 {
                for x in 2..98 {
                    let (u, v) = (x as f64 / 100.0, y as f64 / 60.0);
                    // The photo on a canvas starts at a whole pixel of the screen, so it may be
                    // one pixel aside.
                    let (p, k) = (a.spot_for_test(u, v), a.probe().display.expect("a display").1);
                    let (x, y) = ((p.x * k) as usize, (p.y * k) as usize);
                    let is = i.at(x, y);
                    let d = (0..9)
                        .map(|n| differ(is, w.at((x + n % 3).max(1) - 1, (y + n / 3).max(1) - 1)))
                        .min()
                        .unwrap();
                    far += (d > 60) as u32;
                    if d > worst.0 {
                        worst = (d, u, v);
                    }
                }
            }
            check(
                far < 60,
                format!("the file looks like the screen, {far} of 5376 differ, worst {worst:?}"),
            );
        });
        0.1
    }));
    // A text that is not finished belongs to its photo, whatever is opened then.
    s.push(Box::new(|a| {
        key(a, 45, "n", false, false);
        key(a, 29, "0", false, false);
        let p = a.spot_for_test(0.3, 0.3);
        mouse(a, T::LeftMouseDown, p.x, p.y);
        mouse(a, T::LeftMouseUp, p.x, p.y);
        a.studio_field().setStringValue(&NSString::from_str("Svif"));
        a.open(vec![out().join("plain.png")]);
        1.0
    }));
    s.push(settle(4.0));
    s.push(Box::new(|a| {
        check(
            !a.studio_for_test().1 && a.studio_for_test().0.is_empty(),
            "the next photo is clean",
        );
        a.open(vec![FILE.with_borrow(|f| f.clone())]);
        1.0
    }));
    s.push(settle(4.0));
    s.push(Box::new(|a| {
        check(
            a.studio_for_test().0.marks.len() == 1,
            "the text stayed with its photo",
        );
        a.run(Undo, 0.0);
        0.1
    }));
}

/// Offering a new version, which is `SVIF_LATEST`. Nothing is downloaded.
fn updates(s: &mut Vec<Step>) {
    use crate::command::Command::*;
    const LOOK: f64 = 0.8;
    thread_local! { static SPOT: Cell<(f64, f64)> = Cell::default(); }
    fn on_button(a: &App) -> bool {
        let (x, y) = SPOT.get();
        let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
        app.windowWithWindowNumber(a.probe().window)
            .and_then(|w| w.contentView())
            .and_then(|v| v.hitTest(NSPoint::new(x, y)))
            .is_some_and(|v| {
                v.downcast_ref::<NSButton>()
                    .is_some_and(|b| b.tag() == Update.tag())
            })
    }
    s.push(Box::new(|a| {
        let _ = std::fs::remove_file(a.updates_for_test(false).1);
        // While the user is busy it waits.
        key(a, 8, "c", false, false);
        a.updates_for_test(true);
        LOOK
    }));
    s.push(Box::new(|a| {
        check(
            a.updates_for_test(false).0.is_none(),
            "it does not disturb cropping",
        );
        check(a.new_version().is_some(), "but it is known");
        key(a, 53, "\u{1b}", false, false);
        a.updates_for_test(true);
        LOOK
    }));
    s.push(Box::new(|a| {
        // Replaced at once, so nobody has read it.
        check(a.updates_for_test(false).0.is_some(), "it is offered");
        a.run(ZoomIn, 0.0);
        check(
            a.updates_for_test(false).0.is_none(),
            "zooming replaces the message",
        );
        1.5
    }));
    s.push(Box::new(|a| {
        a.updates_for_test(true);
        LOOK
    }));
    s.push(Box::new(|a| {
        shoot(a, "offer");
        let Some((text, r)) = a.updates_for_test(false).0 else {
            check(false, "the new version is offered");
            return 0.1;
        };
        check(true, format!("offered: {text}"));
        let h = a.probe().frame.h;
        let (x, y) = (
            r.origin.x + r.size.width / 2.0,
            h - r.origin.y - r.size.height / 2.0,
        );
        // A button follows the mouse by itself until it is released, so it is only checked
        // that the click gets there.
        SPOT.set((x, h - y));
        check(on_button(a), "a click reaches its button");
        a.run(Update, 0.0);
        LOOK
    }));
    s.push(Box::new(|a| {
        let sheet = a.open_sheet();
        check(sheet.is_some(), "the question opens");
        if let Some(w) = sheet {
            shoot_window(w.windowNumber(), "question");
        }
        a.close_sheet();
        LOOK
    }));
    s.push(Box::new(|a| {
        a.updates_for_test(true);
        LOOK
    }));
    s.push(Box::new(|a| {
        check(a.updates_for_test(false).0.is_none(), "it is offered only once");
        let text = std::fs::read_to_string(a.updates_for_test(false).1).unwrap_or_default();
        check(text.contains("found = 9.9.9"), "it is remembered");
        a.run(AutoUpdate, 0.0);
        let _ = std::fs::remove_file(a.updates_for_test(false).1);
        a.updates_for_test(true);
        LOOK
    }));
    s.push(Box::new(|a| {
        check(
            !a.updates_for_test(false).1.exists(),
            "nobody is asked when it is off",
        );
        a.run(AutoUpdate, 0.0);
        LOOK
    }));
    s.push(Box::new(|a| {
        check(
            a.updates_for_test(false).1.exists(),
            "and turning it on asks at once",
        );
        // This process remembers that it was told, so another version comes.
        unsafe { std::env::set_var("SVIF_LATEST", "v9.9.10") };
        let _ = std::fs::remove_file(a.updates_for_test(false).1);
        a.updates_for_test(true);
        LOOK
    }));
    s.push(Box::new(|a| {
        check(on_button(a), "another version is offered");
        12.5
    }));
    s.push(Box::new(|a| {
        check(!on_button(a), "a message that is gone takes no clicks");
        let text = std::fs::read_to_string(a.updates_for_test(false).1).unwrap_or_default();
        check(
            text.contains("found = 9.9.10") && !text.contains("offered = 0"),
            "and counts as seen",
        );
        0.1
    }));
}
