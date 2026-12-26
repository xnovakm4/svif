use super::*;
use crate::gpu::{Scene, TARGET, read_back};
use objc2_metal::*;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use svif_core::geom::Rect;

static GPU: LazyLock<Arc<Gpu>> = LazyLock::new(|| Gpu::new().expect("Metal"));

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("svif-decode-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d.join(name)
}

type Paint = dyn Fn(usize, usize) -> [u8; 4];

fn space(name: &CFString) -> CFRetained<CGColorSpace> {
    CGColorSpace::with_name(Some(name)).unwrap()
}

/// Writes an image; pixels are premultiplied RGBA.
fn write(
    name: &str,
    uti: &str,
    (w, h): (usize, usize),
    cs: &CGColorSpace,
    exif: i32,
    opaque: bool,
    paint: &Paint,
) -> PathBuf {
    let path = temp(name);
    let mut px: Vec<u8> = (0..w * h).flat_map(|i| paint(i % w, i / w)).collect();
    let info = if opaque {
        CGImageAlphaInfo::NoneSkipLast
    } else {
        CGImageAlphaInfo::PremultipliedLast
    };
    unsafe {
        let c = CGBitmapContextCreate(px.as_mut_ptr().cast(), w, h, 8, w * 4, Some(cs), info.0).unwrap();
        let image = CGBitmapContextCreateImage(Some(&c)).unwrap();
        let url = CFURL::from_file_path(&path).unwrap();
        let d = CGImageDestination::with_url(&url, &CFString::from_str(uti), 1, None).unwrap();
        let (q, o) = (CFNumber::new_f64(1.0), CFNumber::new_i32(exif));
        let props = dict(&[
            (kCGImageDestinationLossyCompressionQuality, q.as_ref()),
            (kCGImagePropertyOrientation, o.as_ref()),
        ]);
        d.add_image(&image, Some(&props));
        assert!(d.finalize());
    }
    path
}

fn load(path: &Path) -> Option<Picture> {
    let s = Source::open(path)?;
    s.decode(&GPU, path, 1, &mut None)
}

fn render(p: &Picture, image: Rect, (w, h): (usize, usize), refine: bool) -> Vec<[u8; 4]> {
    let t = GPU
        .texture(
            TARGET,
            w,
            h,
            false,
            MTLTextureUsage::RenderTarget | MTLTextureUsage::ShaderRead,
        )
        .unwrap();
    let cb = GPU.frame().unwrap();
    let screen = Size::new(w as f64, h as f64);
    let refined = refine.then(|| GPU.refine(&cb, p, image, p.orientation, screen).expect("reduced"));
    let scene = Scene {
        picture: p,
        image,
        clip: image,
        orientation: p.orientation,
        refined: refined.as_ref(),
        pixel_zoom: 3.0,
        moving: false,
        canvas: None,
        over: None,
    };
    GPU.draw(&cb, &t, Some(&scene));
    cb.commit();
    cb.waitUntilCompleted();
    assert!(cb.error().is_none());
    read_back(&GPU, &t)
}

fn full(p: &Picture) -> Vec<[u8; 4]> {
    let s = p.orientation.apply(p.stored);
    render(
        p,
        Rect::new(0., 0., s.w, s.h),
        (s.w as usize, s.h as usize),
        false,
    )
}

fn diff(a: [u8; 4], b: [u8; 4]) -> i32 {
    (0..3).map(|i| (a[i] as i32 - b[i] as i32).abs()).max().unwrap()
}

/// The reference: the system's own drawing into Display P3.
fn reference(path: &Path) -> Vec<[u8; 4]> {
    let s = Source::open(path).unwrap();
    let image = s.image(1).unwrap();
    let (w, h) = (CGImage::width(Some(&image)), CGImage::height(Some(&image)));
    let mut px = vec![[0u8; 4]; w * h];
    unsafe {
        let c = CGBitmapContextCreate(
            px.as_mut_ptr().cast(),
            w,
            h,
            8,
            w * 4,
            Some(&display_p3()),
            CGImageAlphaInfo::PremultipliedLast.0,
        )
        .unwrap();
        CGContext::draw_image(
            Some(&c),
            CGRect::new(CGPoint::new(0., 0.), CGSize::new(w as f64, h as f64)),
            Some(&image),
        );
    }
    px
}

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const WHITE: [u8; 4] = [255; 4];

fn gradient(x: usize, y: usize) -> [u8; 4] {
    [
        (x * 5 % 256) as u8,
        (y * 7 % 256) as u8,
        ((x + y) * 3 % 256) as u8,
        255,
    ]
}

#[test]
fn every_exif_orientation() {
    let p3 = display_p3();
    for exif in 1..=8 {
        // Quadrants in the stored image, odd sizes on purpose.
        let (w, h) = (67, 41);
        let paint =
            |x: usize, y: usize| [[RED, GREEN], [BLUE, WHITE]][(y >= 20) as usize][(x >= 33) as usize];
        let f = write(
            &format!("o{exif}.png"),
            "public.png",
            (w, h),
            &p3,
            exif,
            true,
            &paint,
        );
        let p = load(&f).unwrap();
        let o = Orientation::from_exif(exif as i64);
        assert_eq!(p.orientation, o, "{exif}");
        let shown = o.apply(Size::new(w as f64, h as f64));
        let (sw, sh) = (shown.w as usize, shown.h as usize);
        let got = full(&p);
        for (x, y) in [(3, 3), (sw - 4, 3), (3, sh - 4), (sw - 4, sh - 4)] {
            let (u, v) = o.to_stored((x as f64 + 0.5) / shown.w, (y as f64 + 0.5) / shown.h);
            let want = paint((u * w as f64) as usize, (v * h as f64) as usize);
            assert!(
                diff(got[y * sw + x], want) <= 1,
                "exif {exif} at {x},{y}: {:?} {want:?}",
                got[y * sw + x]
            );
        }
    }
}

#[test]
fn colours_match_the_system() {
    let spaces = unsafe {
        [
            ("srgb", kCGColorSpaceSRGB),
            ("adobe", kCGColorSpaceAdobeRGB1998),
            ("p3", kCGColorSpaceDisplayP3),
            ("2020", kCGColorSpaceITUR_2020),
        ]
    };
    for (n, cs) in spaces {
        for (ext, uti) in [
            ("png", "public.png"),
            ("jpg", "public.jpeg"),
            ("tif", "public.tiff"),
        ] {
            let f = write(
                &format!("{n}.{ext}"),
                uti,
                (131, 77),
                &space(cs),
                1,
                true,
                &gradient,
            );
            let (got, want) = (full(&load(&f).unwrap()), reference(&f));
            let worst = got.iter().zip(&want).map(|(a, b)| diff(*a, *b)).max().unwrap();
            // JPEG: the two pixel orders of the system decoder themselves differ a little.
            let limit = if ext == "jpg" { 60 } else { 3 };
            assert!(worst <= limit, "{n}.{ext}: {worst}");
            let mean = got
                .iter()
                .zip(&want)
                .map(|(a, b)| diff(*a, *b) as f64)
                .sum::<f64>()
                / got.len() as f64;
            assert!(mean < 3.0, "{n}.{ext}: mean {mean}");
        }
    }
}

#[test]
fn transparency_goes_on_black() {
    // Half transparent red, premultiplied.
    let f = write(
        "alpha.png",
        "public.png",
        (64, 64),
        &display_p3(),
        1,
        false,
        &|x, _| if x < 32 { [128, 0, 0, 128] } else { [0; 4] },
    );
    let got = full(&load(&f).unwrap());
    assert!(diff(got[0], [128, 0, 0, 255]) <= 1, "{:?}", got[0]);
    assert_eq!(diff(got[63], [0; 4]), 0);
}

#[test]
fn profiles_with_tables_do_not_abort() {
    let p = Path::new("/System/Library/ColorSync/Profiles/WebSafeColors.icc");
    let Ok(icc) = std::fs::read(p) else { return };
    let data = CFData::from_bytes(&icc);
    #[allow(deprecated)]
    let cs = CGColorSpace::with_icc_profile(Some(&data)).unwrap();
    assert!(!is_matrix_profile(&cs));
    assert!(is_matrix_profile(&space(unsafe { kCGColorSpaceSRGB })));
    assert!(!is_matrix_profile(&space(unsafe { kCGColorSpaceDisplayP3_PQ })));
    assert!(!is_matrix_profile(&space(unsafe {
        kCGColorSpaceGenericGrayGamma2_2
    })));
}

#[test]
fn broken_files_fail_cleanly() {
    let cs = space(unsafe { kCGColorSpaceSRGB });
    let f = write("ok.heic", "public.heic", (800, 600), &cs, 1, true, &gradient);
    assert!(load(&f).is_some());
    let bytes = std::fs::read(&f).unwrap();
    let cut = temp("cut.heic");
    std::fs::write(&cut, &bytes[..bytes.len() * 9 / 10]).unwrap();
    assert!(load(&cut).is_none(), "an undecoded picture must not be shown");
    for (n, b) in [("empty.jpg", &b""[..]), ("text.png", b"not a picture")] {
        std::fs::write(temp(n), b).unwrap();
        assert!(load(&temp(n)).is_none());
    }
    assert!(load(Path::new("/nonexistent.jpg")).is_none());
    // A cut PNG goes to the system decoder, which shows what is there.
    let f = write("ok.png", "public.png", (300, 200), &cs, 1, true, &gradient);
    let b = std::fs::read(&f).unwrap();
    std::fs::write(temp("cut.png"), &b[..b.len() / 2]).unwrap();
    let _ = load(&temp("cut.png"));
}

#[test]
fn full_size_is_pixel_exact_anywhere() {
    let f = write(
        "exact.png",
        "public.png",
        (333, 211),
        &display_p3(),
        1,
        true,
        &gradient,
    );
    let p = load(&f).unwrap();
    let got = render(&p, Rect::new(-33., 17., 333., 211.), (200, 200), false);
    for (x, y) in [(0, 17), (100, 100), (199, 199)] {
        assert!(diff(got[y * 200 + x], gradient(x + 33, y - 17)) <= 1);
    }
    assert_eq!(got[0], [0, 0, 0, 255], "black outside");
    // Enlarged four times: exact squares.
    let got = render(&p, Rect::new(0., 0., 1332., 844.), (100, 100), false);
    assert!(diff(got[9 * 100 + 9], gradient(2, 2)) <= 1);
}

#[test]
fn reducing_keeps_white_and_borders() {
    let f = write(
        "white.png",
        "public.png",
        (1001, 701),
        &display_p3(),
        6,
        true,
        &|_, _| WHITE,
    );
    let p = load(&f).unwrap();
    for refine in [false, true] {
        let got = render(&p, Rect::new(10., 0., 234., 334.), (260, 334), refine);
        for (x, y) in [(10, 0), (243, 333), (100, 100)] {
            assert_eq!(got[y * 260 + x], WHITE, "{refine} {x} {y}");
        }
        assert_eq!(got[9], [0, 0, 0, 255]);
    }
}

/// The resampled picture must not jump against the live one, for any orientation.
#[test]
fn refined_picture_stays_in_place() {
    for exif in 1..=8 {
        let paint = |x: usize, y: usize| {
            let v = 128.0 + 100.0 * (x as f64 / 23.0).sin() * (y as f64 / 31.0).cos();
            [v as u8, (x / 4) as u8, (y / 3) as u8, 255]
        };
        let f = write(
            &format!("r{exif}.png"),
            "public.png",
            (901, 607),
            &display_p3(),
            exif,
            true,
            &paint,
        );
        let p = load(&f).unwrap();
        let s = p.orientation.apply(p.stored);
        let image = Rect::new(-40., 13., (s.w * 0.43).round(), (s.h * 0.43).round());
        let (a, b) = (
            render(&p, image, (300, 300), false),
            render(&p, image, (300, 300), true),
        );
        let mean = a.iter().zip(&b).map(|(a, b)| diff(*a, *b) as f64).sum::<f64>() / a.len() as f64;
        assert!(mean < 1.5, "exif {exif}: {mean}");
    }
}

#[test]
fn panorama_over_the_texture_limit() {
    let paint = |x: usize, y: usize| {
        [
            (x / 100) as u8,
            (y / 2) as u8,
            if x.is_multiple_of(2) { 0 } else { 255 },
            255,
        ]
    };
    let f = write(
        "huge.png",
        "public.png",
        (20000, 301),
        &display_p3(),
        1,
        true,
        &paint,
    );
    let p = load(&f).unwrap();
    assert!(matches!(p.content, Content::Huge { factor: 2, .. }));
    let got = render(&p, Rect::new(-19000., 0., 20000., 301.), (1000, 301), false);
    for (x, y) in [(0, 0), (501, 150), (999, 300)] {
        assert!(diff(got[y * 1000 + x], paint(19000 + x, y)) <= 1);
    }
    let got = render(&p, Rect::new(0., 0., 1000., 15.), (1000, 15), false);
    let c = got[7 * 1000 + 500];
    assert!(
        (c[0] as i32 - 100).abs() <= 2 && (c[2] as i32 - 188).abs() <= 3,
        "{c:?}"
    );
}

#[test]
fn reduced_decoding() {
    let cs = space(unsafe { kCGColorSpaceSRGB });
    let f = write("sub.jpg", "public.jpeg", (4001, 3001), &cs, 6, true, &gradient);
    let s = Source::open(&f).unwrap();
    assert_eq!(s.format, Format::Jpeg { progressive: false });
    assert_eq!(s.reduction(Size::new(1920., 1440.), false), 2);
    assert_eq!(s.reduction(Size::new(3900., 2900.), false), 1);
    let p = s.decode(&GPU, &f, 2, &mut None).unwrap();
    assert_eq!(
        (p.pixels, p.stored),
        (Size::new(2000., 1500.), Size::new(4001., 3001.))
    );
    // The preview covers the same place as the full picture.
    assert_eq!(full(&p).len(), 4001 * 3001);
}

#[test]
fn scratch_buffer_does_not_leak_the_previous_picture() {
    let p3 = display_p3();
    let a = write("s1.png", "public.png", (500, 400), &p3, 1, true, &|_, _| WHITE);
    let b = write("s2.tif", "public.tiff", (500, 400), &p3, 1, false, &|_, _| [0; 4]);
    let mut scratch = None;
    Source::open(&a)
        .unwrap()
        .decode(&GPU, &a, 1, &mut scratch)
        .unwrap();
    assert!(scratch.is_some());
    let p = Source::open(&b)
        .unwrap()
        .decode(&GPU, &b, 1, &mut scratch)
        .unwrap();
    assert!(full(&p).iter().all(|c| c[..3] == [0, 0, 0]));
}

#[test]
fn thumbnails_and_information() {
    let f = write(
        "info.jpg",
        "public.jpeg",
        (900, 600),
        &display_p3(),
        6,
        true,
        &|_, _| RED,
    );
    let t = crate::thumbs::load_thumb(&f, 256, &Default::default()).unwrap();
    assert!((t.ratio - 600. / 900.).abs() < 1e-9);
    assert_eq!(CGImage::height(Some(&t.image)), 256);
    // The system blends the last column when the size is not a whole number.
    assert!(t.histogram[0][60..].iter().sum::<u32>() * 100 >= t.histogram[0].iter().sum::<u32>() * 99);
    let i = crate::thumbs::load_info(&f).unwrap();
    assert_eq!(i.dimensions(), "600 × 900, 0.5 MP");
    assert_eq!(i.profile.as_deref(), Some("Display P3"));
    assert!(i.exposure_values().is_empty());
}

#[test]
fn unusual_pixel_formats() {
    // Floating point, as in EXR and HDR files.
    let mut px: Vec<f32> = (0..64 * 48)
        .flat_map(|i| [(i % 64) as f32 / 63.0, 0.25, 0.5, 1.0])
        .collect();
    let linear = space(unsafe { kCGColorSpaceExtendedLinearSRGB });
    let info = CGImageAlphaInfo::NoneSkipLast.0 | FLOAT | 2 << 12;
    for (name, uti) in [("f.tif", "public.tiff"), ("f.exr", "com.ilm.openexr-image")] {
        let path = temp(name);
        unsafe {
            let c = CGBitmapContextCreate(px.as_mut_ptr().cast(), 64, 48, 32, 64 * 16, Some(&linear), info)
                .unwrap();
            let image = CGBitmapContextCreateImage(Some(&c)).unwrap();
            let url = CFURL::from_file_path(&path).unwrap();
            let d = CGImageDestination::with_url(&url, &CFString::from_str(uti), 1, None).unwrap();
            d.add_image(&image, None);
            assert!(d.finalize());
        }
        let got = full(&load(&path).unwrap_or_else(|| panic!("{name}")));
        let want = reference(&path);
        let worst = got.iter().zip(&want).map(|(a, b)| diff(*a, *b)).max().unwrap();
        assert!(worst <= 3, "{name}: {worst}");
    }
    assert!(is_linear(&space(unsafe { kCGColorSpaceLinearSRGB })));
    assert!(!is_linear(&space(unsafe { kCGColorSpaceSRGB })));
    assert!(!is_linear(&space(unsafe { kCGColorSpaceAdobeRGB1998 })));
}

#[test]
fn small_and_grey_files() {
    let p3 = display_p3();
    for (w, h) in [(1, 1), (1, 300), (300, 1), (16, 16), (17, 15)] {
        let f = write(
            &format!("t{w}x{h}.png"),
            "public.png",
            (w, h),
            &p3,
            1,
            true,
            &|_, _| GREEN,
        );
        assert!(
            full(&load(&f).unwrap()).iter().all(|c| diff(*c, GREEN) <= 1),
            "{w}x{h}"
        );
    }
}
