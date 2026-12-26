use super::*;
use objc2_core_foundation::{CFString, CFURL};
use objc2_core_graphics::*;
use objc2_image_io::CGImageDestination;
use std::sync::mpsc;
use std::time::Duration;

fn picture(path: &std::path::Path, uti: &str, w: usize, h: usize) {
    let mut px: Vec<u8> = (0..w * h)
        .flat_map(|i| [(i % w) as u8, (i / w) as u8, (i / 77) as u8, 255])
        .collect();
    unsafe {
        let cs = CGColorSpace::with_name(Some(kCGColorSpaceSRGB));
        let c = CGBitmapContextCreate(
            px.as_mut_ptr().cast(),
            w,
            h,
            8,
            w * 4,
            cs.as_deref(),
            CGImageAlphaInfo::NoneSkipLast.0,
        )
        .unwrap();
        let image = CGBitmapContextCreateImage(Some(&c)).unwrap();
        let d = CGImageDestination::with_url(
            &CFURL::from_file_path(path).unwrap(),
            &CFString::from_str(uti),
            1,
            None,
        )
        .unwrap();
        d.add_image(&image, None);
        assert!(d.finalize());
    }
}

/// Browses a folder of 50 megapixel photos with the smallest allowed budget, the way the
/// application does it: whatever is ready goes on screen.
#[test]
fn budget_holds_with_previews() {
    browse(40.0, "public.jpeg");
}

/// Without the reduced preview the previous image blocks the next one.
#[test]
fn budget_holds_without_previews() {
    browse(1000.0, "public.jpeg");
}

/// Never reduced, and the refusals come while other jobs are still running.
#[test]
fn budget_holds_with_png() {
    browse(40.0, "public.png");
}

/// The device reports the memory of the whole process, so the tests must take turns.
/// These tests measure the memory of the whole process.
pub static ALONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn browse(preview_above: f64, uti: &str) {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!(
        "svif-loader-{}-{preview_above}-{uti}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    picture(&dir.join("0.jpg"), uti, 8688, 5792);
    let files: Vec<_> = (0..8u64)
        .map(|i| {
            let p = dir.join(format!("{i}.jpg"));
            if i > 0 {
                std::fs::hard_link(dir.join("0.jpg"), &p).unwrap();
            }
            (i + 1, p)
        })
        .collect();
    let cfg = Config {
        memory_cap_gib: 1.0,
        preview_above,
        ..Config::default()
    };
    let gpu = Gpu::new().unwrap();
    let device = gpu.device.clone();
    let (tx, rx) = mpsc::channel();
    let l = Loader::new(
        gpu,
        &cfg,
        Box::new(move |e| {
            let _ = tx.send(e);
        }),
    );
    l.set_screen(Size::new(3440., 1440.));
    l.set_files(files, 0, Direction::Forward, false);
    let mut peak = 0;
    for i in 0..8usize {
        l.focus(i, Direction::Forward, false);
        let id = i as u64 + 1;
        let end = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if let Some((k, _)) = l.best(id) {
                l.set_shown(Some(k));
                if k.1 == Tier::Full {
                    break;
                }
            }
            assert!(std::time::Instant::now() < end, "image {i} did not arrive");
            match rx.recv_timeout(Duration::from_millis(5)) {
                Ok(Event::Blocked(b)) if b == id => l.set_shown(None),
                Ok(Event::Failed(k)) => panic!("{k:?}"),
                _ => {}
            }
            let used = l.used();
            assert!(used <= store_cap(&cfg), "{used}");
            peak = peak.max(objc2_metal::MTLDevice::currentAllocatedSize(&*device));
        }
    }
    println!(
        "preview above {preview_above} MP: peak on the device {} MiB",
        peak >> 20
    );
    assert!(peak as u64 <= cfg.memory_cap(), "{peak}");
    l.quit();
    std::fs::remove_dir_all(&dir).unwrap();
}
