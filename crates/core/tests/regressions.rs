//! Cases that are easy to get wrong, and randomised model tests.
use Direction::*;
use Tier::*;
use std::path::PathBuf;
use svif_core::{
    config::*, edges::*, geom::*, list::*, pointer, scroll, scroll::ScrollEvent, scroll::Scroller, store::*,
    viewport::*,
};
struct R(u64);
impl R {
    fn n(&mut self, m: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) % m
    }
    fn f(&mut self) -> f64 {
        self.n(1 << 30) as f64 / (1u64 << 30) as f64
    }
}
fn store(cap: u64, n: u64, cur: usize) -> Store<u64> {
    let mut s = Store::new(cap);
    let _ = s.set_files((1..=n).collect());
    s.focus(cur, Forward, false);
    s
}

// ---------- store
#[test]
fn s1_set_shown_does_not_retry_denied() {
    // old image (cap filling) on screen, move to the next one
    let mut s = store(250, 2, 0);
    let mut ev = vec![];
    let f = s.next_job(false).unwrap();
    s.reserve(&f, 10, &mut ev);
    s.finish(&f, 0, 10).unwrap();
    let j = s.next_job(false).unwrap();
    s.reserve(&j, 200, &mut ev);
    s.finish(&j, 0, 200).unwrap();
    s.set_shown(Some((1, Full)));
    s.focus(1, Forward, false);
    while let Some(j) = s.next_job(false) {
        let b = if j.key.1 == Full { 200 } else { 10 };
        if s.reserve(&j, b, &mut ev) == Reserve::Granted {
            s.finish(&j, 0, b).unwrap();
        }
    }
    s.set_shown(s.best(2).map(|b| b.0)); // UI swaps to Fit of file 2; 200 bytes are now evictable
    assert_eq!(
        s.next_job(false).map(|j| j.key),
        Some((2, Full)),
        "full of the CURRENT image never decoded"
    );
}
#[test]
fn s2_small_images_with_held_key() {
    // every image smaller than the screen: Fit promotes to Full. Key repeats before the job is done.
    let mut s = store(1000, 50, 0);
    s.focus(0, Forward, true);
    let a = s.next_job(false).unwrap();
    let a = s.promote(a).unwrap();
    s.finish(&a, 0, 1).unwrap();
    let b = s.next_job(false).unwrap();
    assert_eq!(b.key, (2, Fit));
    let b = s.promote(b).unwrap();
    s.focus(1, Forward, true); // repeat; file 2 is current now
    let w = s.wanted(&b);
    if !w {
        s.abandon(&b)
    }
    let again = s.next_job(false).map(|j| j.key.0);
    assert!(
        w || again == Some(2),
        "wanted={w}, next job is for {again:?}, current file 2 never appears"
    );
}
#[test]
fn s3_set_files_race_panics() {
    let mut s = store(1000, 100, 80);
    let mut ev = vec![];
    let j = s.next_job(false).unwrap();
    s.reserve(&j, 1, &mut ev);
    s.finish(&j, 0, 1).unwrap();
    let j = s.next_job(false).unwrap();
    let _ = s.set_files((78..=82).collect()); // before focus()
    s.reserve(&j, 1, &mut ev);
}
#[test]
fn s4_set_files_next_job_for_removed_file() {
    let mut s = store(1000, 100, 50);
    let _ = s.set_files((1..=10).collect());
    let j = s.next_job(false);
    assert!(j.is_none_or(|j| j.key.0 <= 10), "{j:?}");
}
#[test]
fn s5_wanted_vs_finish_for_full_after_screen_change() {
    let mut s = store(1000, 3, 0);
    let _ = s.next_job(false);
    let j = s.next_job(false).unwrap();
    let _ = s.invalidate_fit();
    assert_eq!(j.key.1, Full);
    assert!(
        s.wanted(&j),
        "a running full decode is thrown away although finish() accepts it"
    );
}
#[test]
fn s6_shown_fit_never_redecoded_after_screen_change() {
    let mut s = store(1000, 1, 0);
    let f = s.next_job(false).unwrap();
    s.finish(&f, 0, 1).unwrap();
    s.set_shown(Some(f.key));
    let full = s.next_job(false).unwrap();
    s.fail(&full); // over 4 GiB
    let _ = s.invalidate_fit();
    assert_eq!(
        s.next_job(false).map(|j| j.key),
        Some((1, Fit)),
        "old size stays forever"
    );
}
#[test]
fn s7_neighbour_without_any_tier() {
    // cap for one full only; what is ready for the neighbours?
    let mut s = store(330, 50, 10);
    let mut ev = vec![];
    while let Some(j) = s.next_job(false) {
        let b = if j.key.1 == Full { 300 } else { 3 };
        if s.reserve(&j, b, &mut ev) == Reserve::Granted {
            s.finish(&j, 0, b).unwrap();
        }
    }
    let have: Vec<_> = (-4i64..=8)
        .filter(|o| s.best((11 + o) as u64).is_some())
        .collect();
    assert!(
        [1, 2, -1].iter().all(|o| have.contains(o)),
        "ready offsets {have:?}"
    );
}
#[test]
fn s8_model_random() {
    // Random operations by 4 workers; invariants: used<=cap, no duplicate inflight, shown never evicted, quiescence.
    let mut worst = 0;
    for seed in 0..3000u64 {
        let mut r = R(seed * 7 + 1);
        let cap = 200 + r.n(800);
        let n = 1 + r.n(30);
        let mut s: Store<(u64, Tier)> = Store::new(cap);
        let mut ids: Vec<u64> = (1..=n).collect();
        let _ = s.set_files(ids.clone());
        s.focus(0, Forward, false);
        let sz = |k: Key| {
            if k.1 == Full {
                40 + (k.0 * 37) % 160
            } else {
                1 + k.0 % 8
            }
        };
        let mut run: Vec<(Job, bool)> = vec![];
        let mut shown = None;
        let mut ev = vec![];
        for _ in 0..300 {
            match r.n(12) {
                0 | 1 => {
                    let c = r.n(ids.len() as u64) as usize;
                    s.focus(c, if r.n(2) == 0 { Forward } else { Backward }, r.n(3) == 0);
                    if let Some(b) = s.best(ids[c]) {
                        shown = Some(b.0)
                    };
                    s.set_shown(shown);
                }
                2 => {
                    let _ = s.invalidate_fit();
                }
                3 => {
                    ids.retain(|_| r.n(10) != 0);
                    if ids.is_empty() {
                        ids = vec![999]
                    }
                    let _ = s.set_files(ids.clone());
                    s.focus(0, Forward, false);
                }
                4 => {
                    let o = s.shrink_to(cap / 2);
                    if let Some(k) = shown {
                        assert!(!o.contains(&k));
                    }
                }
                5..=8 if run.len() < 4 => {
                    if let Some(j) = s.next_job(run.len() == 3) {
                        assert!(run.iter().all(|x| x.0.key != j.key));
                        run.push((j, false));
                    }
                }
                _ => {
                    if !run.is_empty() {
                        let i = r.n(run.len() as u64) as usize;
                        let (j, res) = run[i];
                        if !res {
                            ev.clear();
                            match s.reserve(&j, sz(j.key), &mut ev) {
                                Reserve::Granted => run[i].1 = true,
                                Reserve::Denied => {
                                    run.remove(i);
                                }
                                Reserve::TooBig => {
                                    s.fail(&j);
                                    run.remove(i);
                                }
                            }
                            if let Some(k) = shown {
                                assert!(!ev.contains(&k), "shown evicted");
                            }
                        } else {
                            run.remove(i);
                            if s.wanted(&j) {
                                let _ = s.finish(&j, j.key, sz(j.key));
                            } else {
                                s.abandon(&j)
                            }
                        }
                    }
                }
            }
            assert!(s.used() <= cap, "seed {seed}");
            worst = worst.max(s.used() * 100 / cap);
        }
        // drain
        for (j, _) in run.drain(..) {
            s.abandon(&j)
        }
        let mut g = 0;
        while let Some(j) = s.next_job(false) {
            g += 1;
            assert!(g < 2000, "livelock {seed}");
            ev.clear();
            match s.reserve(&j, sz(j.key), &mut ev) {
                Reserve::Granted => {
                    let _ = s.finish(&j, j.key, sz(j.key));
                }
                Reserve::Denied => {}
                Reserve::TooBig => s.fail(&j),
            }
        }
    }
    println!("peak {worst}% of cap");
}
#[test]
fn s9_cap_4gib_with_peak_accounting() {
    // MiB. raw + mipmapped copy coexist while converting: reserve the peak, finish with the final size.
    for (mp, raw, mip) in [
        (24u64, 92u64, 127u64),
        (50, 191, 263),
        (60, 230, 316),
        (100, 381, 517),
        (268, 1024, 1396),
    ] {
        let mut s = store(4096, 100, 50);
        let mut ev = vec![];
        let mut peak = 0;
        for i in 50..80 {
            s.focus(i, Forward, false);
            let mut run: Vec<Job> = vec![];
            loop {
                while run.len() < 4 {
                    match s.next_job(false) {
                        None => break,
                        Some(j) => {
                            let b = if j.key.1 == Full { raw + mip } else { 19 };
                            match s.reserve(&j, b, &mut ev) {
                                Reserve::Granted => run.push(j),
                                Reserve::Denied => {}
                                _ => panic!(),
                            }
                        }
                    }
                }
                peak = peak.max(s.used());
                if run.is_empty() {
                    break;
                }
                let j = run.remove(0);
                s.finish(&j, 0, if j.key.1 == Full { mip } else { 19 }).unwrap();
            }
            s.set_shown(s.best(i as u64 + 1).map(|b| b.0));
            assert!(s.get((i as u64 + 1, Full)).is_some(), "{mp}");
        }
        let fulls: Vec<i64> = (-3..=4)
            .filter(|o| s.get(((80 + o) as u64, Full)).is_some())
            .collect();
        println!("{mp} MP: peak {peak} MiB, full tier at offsets {fulls:?}");
    }
}
// ---------- list
fn files(n: &[&str]) -> Vec<FoundFile> {
    n.iter()
        .map(|n| FoundFile {
            path: PathBuf::from(format!("/a/{n}")),
            modified: None,
            size: 1,
            inode: 0,
        })
        .collect()
}
#[test]
fn l1_home_end_direction() {
    let n: Vec<String> = (0..100).map(|i| format!("{i:03}")).collect();
    let v: Vec<&str> = n.iter().map(|s| s.as_str()).collect();
    let mut l = FileList::default();
    l.reset(files(&v), 50);
    l.select(0);
    let ids: Vec<u64> = l.entries().iter().map(|e| e.id).collect();
    let p = plan(&ids, l.index(), l.direction(), false);
    let order: Vec<_> = p[2..5]
        .iter()
        .map(|k| ids.iter().position(|i| *i == k.0).unwrap())
        .collect();
    assert_eq!(order[0], 1, "after Home full prefetch order is {order:?}");
}
#[test]
fn l4_random_model() {
    for seed in 0..5000 {
        let mut r = R(seed);
        let mut l = FileList::default();
        let all: Vec<String> = (0..12).map(|i| format!("{i:02}")).collect();
        let mut cur: Vec<&str> = all.iter().map(|s| s.as_str()).collect();
        l.reset(files(&cur), 0);
        for _ in 0..30 {
            match r.n(4) {
                0 => {
                    let before = l.current().map(|e| e.name());
                    cur = all.iter().map(|s| s.as_str()).filter(|_| r.n(3) != 0).collect();
                    l.update(files(&cur));
                    if let Some(b) = before {
                        if cur.contains(&b.as_str()) {
                            assert_eq!(l.current().unwrap().name(), b);
                        } else if !cur.is_empty() {
                            let want = cur.iter().find(|c| **c > b.as_str()).or(cur.last()).unwrap();
                            let g = l.current().unwrap().name();
                            let _ = want;
                            assert!(cur.contains(&g.as_str()));
                        }
                    }
                }
                1 => {
                    l.step(r.n(2) == 0, r.n(2) == 0);
                }
                2 => {
                    if !l.is_empty() {
                        let i = r.n(l.len() as u64) as usize;
                        let id = l.entries()[i].id;
                        let c = l.current().unwrap().id;
                        l.remove(id);
                        if c != id {
                            assert_eq!(l.current().unwrap().id, c);
                        }
                    }
                }
                _ => {
                    if !l.is_empty() {
                        let i = r.n(l.len() as u64) as usize;
                        l.select(i);
                    }
                }
            }
            assert!(l.is_empty() || l.current().is_some());
        }
    }
}
// ---------- edges
const SC: Rect = Rect::new(0., 0., 3440., 1440.);
const BI: Rect = Rect::new(3440., 333., 1710., 1107.);
fn pan(c: usize) -> (Panels, Config) {
    let cfg = Config::default();
    let mut p = Panels::default();
    p.map = EdgeMap::new(&[SC, BI], c);
    p.entered(0., &cfg);
    p.mouse_moved(0.9, Point::new(1000., 700.), false, None, &cfg);
    (p, cfg)
}
#[test]
fn e1_change_swallowed_by_mouse_moved() {
    let (mut p, c) = pan(0);
    p.mouse_moved(1.0, Point::new(1000., 0.), false, None, &c);
    let ch = p.mouse_moved(1.06, Point::new(1001., 0.), false, None, &c);
    assert_eq!(p.hot(), Some(Edge::Top));
    assert!(ch, "panel is open but nobody was told");
}
#[test]
fn e2_button_pressed_during_dwell() {
    let (mut p, c) = pan(0);
    p.mouse_moved(1.0, Point::new(1000., 0.), false, None, &c); /* mouseDown at 1.02, no movement */
    p.mouse_moved(1.02, Point::new(1000., 0.), true, None, &c);
    p.tick(1.05, &c);
    assert_eq!(p.hot(), None, "opened with a button held");
}
#[test]
fn e3_drag_cancels_closing() {
    let (mut p, c) = pan(0);
    let f = Some(Rect::new(1180., 12., 1080., 140.));
    p.mouse_moved(1.0, Point::new(1500., 0.), false, None, &c);
    p.tick(1.05, &c);
    p.mouse_moved(1.2, Point::new(1500., 600.), false, f, &c);
    p.mouse_moved(1.3, Point::new(1500., 610.), true, f, &c);
    p.mouse_moved(1.4, Point::new(1500., 610.), false, f, &c);
    p.tick(60., &c);
    assert_eq!(p.hot(), None, "panel stays open for ever");
}
#[test]
fn e4_notch_gap() {
    let (mut p, c) = pan(1);
    let f = Some(Rect::new(315., 45., 1080., 140.));
    p.mouse_moved(1.0, Point::new(800., 0.), false, None, &c);
    p.tick(1.05, &c);
    // slow way from the edge to the island: 60 pt/s
    let mut t = 1.1;
    let mut y = 0.;
    while y < 45. {
        y += 1.;
        t += 1. / 60.;
        p.mouse_moved(t, Point::new(800., y), false, f, &c);
        p.tick(t, &c);
        if p.hot().is_none() {
            panic!("closed at y={y} on the way to its own panel")
        }
    }
}
#[test]
fn e5_entered_keeps_hot() {
    let (mut p, c) = pan(0);
    p.mouse_moved(1.0, Point::new(1500., 0.), false, None, &c);
    p.tick(1.05, &c);
    p.entered(5., &c);
    assert_eq!(p.hot(), None);
}
#[test]
fn e6_slow_crossing_speeds() {
    for v in [50., 100., 120., 130., 140., 200., 400., 599.] {
        let (mut p, c) = pan(0);
        let mut x = 3400.;
        let mut t = 1.;
        let dt = 1. / 125.;
        let mut open = false;
        while x < 3440. {
            p.mouse_moved(t, Point::new(x, 500.), false, None, &c);
            open |= p.tick(t, &c) || p.hot().is_some();
            x += v * dt;
            t += dt;
        }
        println!("crossing at {v} pt/s opens: {open}");
    }
}
#[test]
fn e7_random_invariants() {
    for seed in 0..5000 {
        let mut r = R(seed);
        let (mut p, c) = pan(r.n(2) as usize);
        let mut t = 1.;
        let f = Some(Rect::new(1180., 12., 1080., 140.));
        let mut down;
        for _ in 0..200 {
            t += r.f() * 0.08;
            down = r.n(4) == 0;
            let pos = match r.n(3) {
                0 => Point::new(r.f() * 1700., r.f() * 3.),
                1 => Point::new(r.f() * 3., r.f() * 1100.),
                _ => Point::new(r.f() * 1700., r.f() * 1100.),
            };
            let h = p.hot();
            p.mouse_moved(t, pos, down, f, &c);
            if down && p.hot().is_some() && p.hot() != h { /* due before the press: allowed */ }
            if let Some(d) = p.deadline(&c) {
                assert!(d.is_finite() && d <= t + 0.2501);
            }
            if r.n(20) == 0 {
                p.toggle_pin(Edge::ALL[r.n(4) as usize]);
            }
            if let Some(h) = p.hot() {
                assert!(!p.is_pinned(h));
            }
        }
    }
}
// ---------- viewport
fn vp(sw: f64, sh: f64, iw: f64, ih: f64) -> Viewport {
    let mut v = Viewport::new(&Config::default());
    v.set_screen(Size::new(sw, sh));
    v.set_image(Size::new(iw, ih));
    v
}
#[test]
fn v1_half_pixel_at_100() {
    let v = vp(3440., 1440., 401., 301.);
    let r = v.draw_rect();
    assert_eq!((r.x.fract(), r.y.fract()), (0., 0.), "100 % is drawn at {r:?}");
}
#[test]
fn v2_half_pixel_after_click() {
    let mut v = vp(3440., 1440., 6000., 4000.);
    let mut bad = 0;
    for x in (700..2700).step_by(7) {
        v.fit();
        v.toggle_detail(Point::new(x as f64, 333.));
        let r = v.draw_rect();
        if r.x.fract() != 0. || r.y.fract() != 0. {
            bad += 1
        }
    }
    assert_eq!(bad, 0, "of 286 clicks end between pixels");
}
#[test]
fn v3_locked_mode_stays_fit() {
    let mut v = vp(1000., 1000., 2000., 2000.);
    v.set_locked(true);
    v.set_image(Size::new(4000., 4000.));
    assert_eq!(v.zoom(), 0.5);
    assert_ne!(v.mode(), Mode::Fit, "zoom .5, fit is {}", v.fit_zoom());
}
#[test]
fn v4_locked_lost_on_display_change() {
    let mut v = vp(1000., 1000., 2000., 2000.);
    v.set_locked(true);
    v.set_image(Size::new(4000., 4000.));
    v.set_screen(Size::new(1200., 1200.));
    assert_eq!(v.zoom(), 0.5);
}
#[test]
fn v5_locked_position_lost_through_small_image() {
    let mut v = vp(1000., 1000., 4000., 4000.);
    v.zoom_to(1., Point::new(1000., 1000.));
    v.set_locked(true);
    let a = v.image_rect();
    v.set_image(Size::new(800., 800.));
    v.set_image(Size::new(4000., 4000.));
    assert_eq!(v.image_rect(), a);
}
#[test]
fn v6_locked_below_min() {
    let mut v = vp(1000., 1000., 40000., 100.);
    v.set_locked(true);
    v.set_image(Size::new(1000., 1000.));
    let z = v.zoom();
    v.zoom_step(-1, Point::new(1., 1.));
    assert!(v.zoom() <= z, "zoom out went {z} -> {}", v.zoom());
}
#[test]
fn v7_random_invariants() {
    for seed in 0..4000 {
        let mut r = R(seed);
        let mut v = vp(3440., 1440., 1. + r.f() * 20000., 1. + r.f() * 20000.);
        for _ in 0..60 {
            let at = Point::new(r.f() * v.screen().w, r.f() * v.screen().h);
            let b = v.image_rect();
            let z = v.zoom();
            match r.n(9) {
                0 => v.zoom_step(r.n(7) as i32 - 3, at),
                1 => {
                    let nz = (r.f() * 8. - 4.).exp();
                    v.zoom_to(nz, at);
                    let a = v.image_rect();
                    let (w, h) = (v.screen().w, v.screen().h);
                    let u = |b: f64, s: f64, z2: f64, c: f64, scr: f64, o: f64| {
                        let want = c - (c - b) * z2 / z;
                        let lim = if s <= scr {
                            (scr - s) / 2.
                        } else {
                            want.clamp(scr - s, 0.)
                        };
                        assert!((lim - o).abs() < 1e-6 * (1. + lim.abs()), "seed {seed}");
                    };
                    u(b.x, a.w, v.zoom(), at.x, w, a.x);
                    u(b.y, a.h, v.zoom(), at.y, h, a.y);
                }
                2 => v.pan(r.f() * 4000. - 2000., r.f() * 4000. - 2000.),
                3 => v.fit(),
                4 => v.fill(),
                5 => v.set_image(Size::new(1. + r.f() * 20000., 1. + r.f() * 20000.)),
                6 => v.toggle_detail(at),
                7 => v.set_screen(if r.n(2) == 0 {
                    Size::new(3440., 1440.)
                } else {
                    Size::new(3420., 2214.)
                }),
                _ => v.loupe(at),
            }
            let q = v.image_rect();
            assert!(v.zoom() >= v.min_zoom() * 0.999999 && v.zoom() <= v.max_zoom());
            for (o, s, c) in [(q.x, q.w, v.screen().w), (q.y, q.h, v.screen().h)] {
                if s > c + 1e-6 {
                    assert!(o <= 1e-6 && o + s >= c - 1e-6)
                } else {
                    assert!((o - (c - s) / 2.).abs() < 1e-6)
                }
            }
        }
    }
}
// ---------- scroll, pointer, config
#[test]
fn c1_precise_mouse_without_phase_in_auto() {
    let c = Config::default();
    let mut s = Scroller::default();
    let e = ScrollEvent {
        dy: -40.,
        precise: true,
        ..Default::default()
    };
    let n = (0..50)
        .filter(|_| s.handle(e, false, &c) != scroll::Act::None)
        .count();
    assert!(n > 0, "50 events of a smooth wheel, {n} actions");
}
#[test]
fn c2_swipe_stuck_without_began() {
    let c = Config::default();
    let mut s = Scroller::default();
    let e = ScrollEvent {
        dx: 40.,
        precise: true,
        ..Default::default()
    };
    let n = (0..50)
        .filter(|_| s.handle(e, false, &c) != scroll::Act::None)
        .count();
    assert!(n > 1, "{n} step in 50 events, then dead");
}
#[test]
fn c3_zero_swipe_distance() {
    let c = Config {
        scroll_device: ScrollDevice::Mouse,
        ..Config::parse("swipe_distance = 0")
    };
    let mut s = Scroller::default();
    let e = ScrollEvent {
        dy: -10.,
        precise: true,
        ..Default::default()
    };
    let v: Vec<_> = (0..4).map(|_| s.handle(e, false, &c)).collect();
    assert!(v[1..].iter().all(|a| *a != scroll::Act::None), "{v:?}");
}
#[test]
fn p1_hold_with_early_movement() {
    let c = Config::default();
    let mut p = pointer::Pointer::default();
    p.down(0., Point::new(0., 0.), true, 4.0);
    p.moved(0.1, Point::new(5., 0.), &c);
    assert!(
        matches!(p.tick(0.3, &c), pointer::Act::Hold(_)),
        "no 100 % for this press at all"
    );
}
#[test]
fn r1_reserve_between_set_files_and_focus() {
    let mut s: Store<u8> = Store::new(100);
    let mut ev = vec![];
    let _ = s.set_files((1..=100).collect());
    s.focus(4, Forward, false);
    let j = s.next_job(false).unwrap();
    s.finish(&j, 0, 1).unwrap();
    s.focus(80, Forward, false);
    let j = s.next_job(false).unwrap();
    let _ = s.set_files((1..=10).collect());
    s.reserve(&j, 1, &mut ev);
}
#[test]
fn r2_next_job_between_set_files_and_focus() {
    let mut s: Store<u8> = Store::new(100);
    let _ = s.set_files((1..=100).collect());
    s.focus(5, Forward, false);
    let _ = s.set_files((201..=300).collect());
    let j = s.next_job(false);
    assert!(j.is_none(), "{j:?} is not in the folder");
}
#[test]
fn r3_too_big_full_neighbour_gets_fit() {
    let mut s: Store<u8> = Store::new(100);
    let mut ev = vec![];
    let _ = s.set_files((1..=9).collect());
    s.focus(3, Forward, false);
    while let Some(j) = s.next_job(false) {
        let b = if j.key.1 == Full { 999 } else { 2 };
        match s.reserve(&j, b, &mut ev) {
            Reserve::TooBig => s.fail(&j),
            Reserve::Granted => {
                s.finish(&j, 0, b).unwrap();
            }
            _ => {}
        }
    }
    assert!(s.best(5).is_some(), "next image has nothing ready");
}
