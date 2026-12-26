//! Drawings made of curves: SVG, PDF and Illustrator files with a PDF inside.
//!
//! They have no pixels of their own, so they get a generous size and are drawn directly in the
//! size that is needed. That keeps them sharp on screen and when zoomed in.

use objc2_core_foundation::*;
use objc2_core_graphics::*;
use resvg::{tiny_skia, usvg};
use std::io::Read;
use std::path::Path;
use std::sync::OnceLock;
use svif_core::geom::Size;

/// Longer side and area in pixels at 100 %.
const SIDE: f64 = 8192.0;
const AREA: f64 = 32e6;
/// Bigger files are not drawings, but data.
const MAX_FILE: u64 = 100 << 20;
/// The longest text that names standing for other texts may grow to.
const MAX_EXPANDED: usize = 64 << 20;
/// The largest photo inside of a drawing, in pixels.
const MAX_INSIDE: u64 = 64_000_000;
const MAX_DEPTH: u16 = 256;
const MAX_LAYERS: usize = 64;
const GZIP: [u8; 2] = [0x1f, 0x8b];

enum Kind {
    Svg(Box<usvg::Tree>),
    /// The first page.
    Pdf(CFRetained<CGPDFDocument>),
}

pub struct Vector {
    kind: Kind,
    pub size: Size,
    /// Pictures of the same size needed at once to put it together.
    pub layers: usize,
}

/// The list of installed fonts takes a while to read. It happens once, for the first text.
fn fonts() -> &'static usvg::FontdbResolver {
    static FONTS: OnceLock<usvg::FontdbResolver> = OnceLock::new();
    FONTS.get_or_init(|| {
        usvg::FontdbResolver::new(|| {
            let mut db = usvg::fontdb::Database::new();
            db.load_system_fonts();
            db
        })
    })
}

fn whole(w: f64, h: f64, area: f64) -> Option<Size> {
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
        return None;
    }
    let k = (SIDE / w.max(h)).min((area / (w * h)).sqrt());
    Some(Size::new((w * k).round().max(1.0), (h * k).round().max(1.0)))
}

/// The library goes through nested elements by recursion and would run out of the stack.
fn is_too_deep(doc: &usvg::roxmltree::Document) -> bool {
    let mut open = vec![(doc.root(), 0u16)];
    while let Some((n, depth)) = open.pop() {
        if depth > MAX_DEPTH {
            return true;
        }
        open.extend(n.children().filter(|c| c.is_element()).map(|c| (c, depth + 1)));
    }
    false
}

/// A short name may stand for a long text, and that for many others. The parser limits only how
/// many times in one place, not the length.
fn expands_too_much(text: &str) -> bool {
    const DECLARED: &str = "<!ENTITY";
    let places = |c: char| text.match_indices(c).map(|m| m.0).collect::<Vec<usize>>();
    let own = |i: &usize| {
        let r = &text[i + 1..];
        !r.starts_with('#')
            && !["amp;", "lt;", "gt;", "quot;", "apos;"]
                .iter()
                .any(|k| r.starts_with(k))
    };
    let uses: Vec<usize> = places('&').into_iter().filter(own).collect();
    let quotes = [places('"'), places('\'')];
    // The first one at this place or after it. The places are in order, so a long file made of
    // nothing but declarations is still read quickly.
    let next = |all: &[usize], from: usize| all.get(all.partition_point(|p| *p < from)).copied();
    let (mut longest, mut nested, mut declared) = (0, false, false);
    for (i, _) in text.match_indices(DECLARED) {
        declared = true;
        // The text is in the first quotes.
        let from = i + DECLARED.len();
        let open = quotes
            .iter()
            .filter_map(|q| Some((next(q, from)?, q)))
            .min_by_key(|o| o.0);
        let Some((open, kind)) = open else { continue };
        let close = next(kind, open + 1).unwrap_or(text.len());
        longest = longest.max(close - open - 1);
        nested |= next(&uses, open).is_some_and(|u| u < close);
    }
    // One use may bring 255 others with it, when names stand for other names.
    let each = if nested { 256 } else { 1 };
    declared && uses.len().saturating_mul(each).saturating_mul(longest.max(1)) > MAX_EXPANDED
}

/// How many pixels a photo inside of a drawing has. None when it does not tell.
fn pixels_inside(d: &[u8]) -> Option<u64> {
    let at = |i: usize, n: usize| d.get(i..i + n);
    let big = |i: usize, n: usize| at(i, n).map(|b| b.iter().fold(0u64, |v, b| v << 8 | *b as u64));
    let little = |i: usize, n: usize| at(i, n).map(|b| b.iter().rev().fold(0u64, |v, b| v << 8 | *b as u64));
    if d.starts_with(b"\x89PNG") {
        return Some(big(16, 4)? * big(20, 4)?);
    }
    if d.starts_with(b"GIF8") {
        return Some(little(6, 2)? * little(8, 2)?);
    }
    if d.starts_with(b"RIFF") && at(8, 4) == Some(b"WEBP") {
        return match at(12, 4)? {
            b"VP8X" => Some((little(24, 3)? + 1) * (little(27, 3)? + 1)),
            b"VP8L" => {
                let v = little(21, 4)?;
                Some(((v & 0x3fff) + 1) * ((v >> 14 & 0x3fff) + 1))
            }
            b"VP8 " => Some((little(26, 2)? & 0x3fff) * (little(28, 2)? & 0x3fff)),
            _ => None,
        };
    }
    if d.starts_with(&[0xff, 0xd8]) {
        // Parts follow one another until the one with the size.
        let mut i = 2;
        loop {
            if *d.get(i)? != 0xff {
                return None;
            }
            match *d.get(i + 1)? {
                0xff => i += 1,
                0x01 | 0xd0..=0xd8 => i += 2,
                0xc4 | 0xc8 | 0xcc => i += 2 + big(i + 2, 2)? as usize,
                0xc0..=0xcf => return Some(big(i + 5, 2)? * big(i + 7, 2)?),
                0xd9 | 0xda => return None,
                _ => i += 2 + big(i + 2, 2)? as usize,
            }
        }
    }
    None
}

/// A small file may hold a photo of any size, and it is all unpacked to be drawn.
fn is_too_large_inside(data: &[u8]) -> bool {
    pixels_inside(data).is_none_or(|p| p > MAX_INSIDE)
}

/// The deepest pile of groups that are drawn separately before they are put together.
fn layers(g: &usvg::Group) -> usize {
    let mut own = usize::from(g.should_isolate());
    own += g.filters().len();
    own += g.clip_path().map_or(0, |c| 1 + layers(c.root()));
    own += g.mask().map_or(0, |m| 1 + layers(m.root()));
    let inside = g.children().iter().map(|n| match n {
        usvg::Node::Group(g) => layers(g),
        usvg::Node::Text(t) => layers(t.flattened()),
        _ => 0,
    });
    own + inside.max().unwrap_or(0)
}

/// Visible part of the page and its rotation in quarter turns clockwise.
fn page_box(page: &CGPDFPage) -> (CGRect, i32) {
    let b = CGPDFPage::box_rect(Some(page), CGPDFBox::CropBox);
    (b, CGPDFPage::rotation_angle(Some(page)).rem_euclid(360) / 90)
}

impl Vector {
    pub fn is_vector(path: &Path) -> bool {
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase());
        matches!(ext.as_deref(), Some("svg" | "svgz" | "pdf" | "ai"))
    }

    pub fn open(path: &Path) -> Option<Vector> {
        if std::fs::metadata(path).ok()?.len() > MAX_FILE {
            return None;
        }
        let ext = path.extension()?.to_string_lossy().to_lowercase();
        if ext.starts_with("svg") {
            let mut data = std::fs::read(path).ok()?;
            if data.starts_with(&GZIP) {
                let mut out = vec![];
                let d = flate2::read::GzDecoder::new(&data[..]);
                d.take(MAX_FILE + 1).read_to_end(&mut out).ok()?;
                if out.len() as u64 > MAX_FILE {
                    return None;
                }
                data = out;
            }
            let text = std::str::from_utf8(&data).ok()?;
            if expands_too_much(text) {
                return None;
            }
            let options = usvg::roxmltree::ParsingOptions {
                allow_dtd: true,
                nodes_limit: 1_000_000,
                ..Default::default()
            };
            let doc = usvg::roxmltree::Document::parse_with_options(text, options).ok()?;
            if is_too_deep(&doc) {
                return None;
            }
            let mut r = usvg::Resolvers {
                font: fonts(),
                ..Default::default()
            };
            // Photos inside of the drawing are fine. It must not reach for other files, and
            // drawings inside of drawings would get around the limits above.
            r.image_href.resolve_string = Box::new(|_, _, _| None);
            let pixels = usvg::ImageHrefResolver::default_data_resolver();
            r.image_href.resolve_data = Box::new(move |mime, data, o, r| {
                let known: [&[u8]; 4] = [b"\x89PNG", &[0xff, 0xd8], b"GIF8", b"RIFF"];
                let ok = !mime.contains("svg")
                    && known.iter().any(|k| data.starts_with(k))
                    && !is_too_large_inside(&data);
                if ok { pixels(mime, data, o, r) } else { None }
            });
            let tree = usvg::Tree::from_xmltree(&doc, &usvg::Options::default(), &r).ok()?;
            let layers = layers(tree.root());
            if layers > MAX_LAYERS {
                return None;
            }
            let (w, h) = (tree.size().width() as f64, tree.size().height() as f64);
            // Every layer takes as much memory as the whole picture.
            let size = whole(w, h, AREA * 4.0 / layers.max(4) as f64)?;
            return Some(Vector {
                kind: Kind::Svg(Box::new(tree)),
                size,
                layers,
            });
        }
        let doc = CGPDFDocument::with_url(Some(&*CFURL::from_file_path(path)?))?;
        // Protected by a password.
        if !CGPDFDocument::is_unlocked(Some(&doc)) {
            return None;
        }
        let (b, turns) = page_box(&*CGPDFDocument::page(Some(&doc), 1)?);
        let (w, h) = (b.size.width, b.size.height);
        let size = if turns % 2 == 1 {
            whole(h, w, AREA)
        } else {
            whole(w, h, AREA)
        }?;
        Some(Vector {
            kind: Kind::Pdf(doc),
            size,
            layers: 0,
        })
    }

    /// On white paper, because most drawings count on it.
    pub fn draw(&self, w: usize, h: usize) -> Option<CFRetained<CGImage>> {
        let (w, h) = (w.max(1), h.max(1));
        let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
        let row = w.checked_mul(4)?;
        let c = unsafe {
            CGBitmapContextCreate(
                std::ptr::null_mut(),
                w,
                h,
                8,
                row,
                Some(&space),
                CGImageAlphaInfo::NoneSkipLast.0,
            )
        }?;
        let (fw, fh) = (w as f64, h as f64);
        match &self.kind {
            Kind::Svg(tree) => {
                let p = CGBitmapContextGetData(Some(&c)).cast::<u8>();
                if p.is_null() {
                    return None;
                }
                let px = unsafe { std::slice::from_raw_parts_mut(p, row * h) };
                px.fill(255);
                let mut map = tiny_skia::PixmapMut::from_bytes(px, w as u32, h as u32)?;
                let s = tree.size();
                let t = tiny_skia::Transform::from_scale(w as f32 / s.width(), h as f32 / s.height());
                resvg::render(tree, t, &mut map);
            }
            Kind::Pdf(doc) => {
                let page = CGPDFDocument::page(Some(doc), 1)?;
                let (b, turns) = page_box(&page);
                CGContext::set_rgb_fill_color(Some(&c), 1.0, 1.0, 1.0, 1.0);
                CGContext::fill_rect(Some(&c), CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(fw, fh)));
                CGContext::set_interpolation_quality(Some(&c), CGInterpolationQuality::High);
                // Unit square of the page to the picture, y goes up in both.
                let (ma, mb, mc, md, tx, ty) = match turns {
                    1 => (0.0, -fh, fw, 0.0, 0.0, fh),
                    2 => (-fw, 0.0, 0.0, -fh, fw, fh),
                    3 => (0.0, fh, -fw, 0.0, fw, 0.0),
                    _ => (fw, 0.0, 0.0, fh, 0.0, 0.0),
                };
                let m = CGAffineTransform {
                    a: ma,
                    b: mb,
                    c: mc,
                    d: md,
                    tx,
                    ty,
                };
                CGContext::concat_ctm(Some(&c), m);
                CGContext::scale_ctm(Some(&c), 1.0 / b.size.width, 1.0 / b.size.height);
                CGContext::translate_ctm(Some(&c), -b.origin.x, -b.origin.y);
                CGContext::clip_to_rect(Some(&c), b);
                CGContext::draw_pdf_page(Some(&c), Some(&page));
            }
        }
        CGBitmapContextCreateImage(Some(&c))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::{Format, Source};
    use crate::thumbs::load_thumb;
    use std::sync::Mutex;

    /// Left half red, right half blue; the PDF is stored lying on its side.
    const SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="20" height="20" fill="#f00"/><rect x="20" width="20" height="10" fill="#00f"/><text x="1" y="9">a</text></svg>"##;

    fn pdf(rotate: i32) -> String {
        let draw = "1 0 0 rg 10 10 20 20 re f 0 0 1 rg 30 20 20 10 re f";
        format!(
            "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 100]/CropBox[10 10 50 30]/Rotate {rotate}/Contents 4 0 R>>endobj\n4 0 obj<</Length {}>>stream\n{draw}\nendstream endobj\ntrailer<</Root 1 0 R>>\n%%EOF",
            draw.len()
        )
    }

    fn pixel(i: &CGImage, x: f64, y: f64) -> [u8; 3] {
        let d = CGDataProvider::data(CGImage::data_provider(Some(i)).as_deref()).unwrap();
        let d = unsafe { d.as_bytes_unchecked() };
        let (w, h) = (CGImage::width(Some(i)) as f64, CGImage::height(Some(i)) as f64);
        let o = (y * h) as usize * CGImage::bytes_per_row(Some(i)) + (x * w) as usize * 4;
        [d[o], d[o + 1], d[o + 2]]
    }

    #[test]
    fn drawings_have_the_right_shape_and_colours() {
        let dir = std::env::temp_dir().join(format!("svif-vector-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (red, blue, white) = ([255, 0, 0], [0, 0, 255], [255, 255, 255]);
        let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) < 25);
        for (name, text) in [("a.svg", SVG.to_string()), ("a.pdf", pdf(0)), ("a.ai", pdf(0))] {
            let p = dir.join(name);
            std::fs::write(&p, text).unwrap();
            let s = Source::open(&p).unwrap();
            assert_eq!(s.format, Format::Vector);
            assert_eq!(s.size.w, s.size.h * 2.0, "{name}");
            let i = Vector::open(&p).unwrap().draw(400, 200).unwrap();
            assert!(near(pixel(&i, 0.25, 0.8), red), "{name}");
            assert!(near(pixel(&i, 0.75, 0.25), blue), "{name}");
            assert!(near(pixel(&i, 0.75, 0.75), white), "{name}");
            assert_eq!(load_thumb(&p, 256, &Mutex::new(())).unwrap().ratio, 2.0);
        }
        // Turned clockwise: red goes up, blue to the bottom right.
        let p = dir.join("b.pdf");
        std::fs::write(&p, pdf(90)).unwrap();
        let v = Vector::open(&p).unwrap();
        assert_eq!(v.size.h, v.size.w * 2.0);
        let i = v.draw(200, 400).unwrap();
        assert!(near(pixel(&i, 0.5, 0.25), red));
        assert!(near(pixel(&i, 0.75, 0.75), blue));
        assert!(near(pixel(&i, 0.25, 0.75), white));

        std::fs::write(dir.join("c.svg"), "nothing").unwrap();
        std::fs::write(dir.join("c.ai"), "%!PS-Adobe-3.0").unwrap();
        assert!(Source::open(&dir.join("c.svg")).is_none());
        assert!(Source::open(&dir.join("c.ai")).is_none());
        // Files made to bring the program down.
        let svg =
            |s: String| format!("<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'>{s}</svg>");
        let nest = |a: &str, b: &str, n: usize| svg(a.repeat(n) + &b.repeat(n));
        let deep = nest("<tspan>", "</tspan>", 100_000).replacen("<tspan>", "<text>", 1);
        let deep = deep.replace("</tspan></svg>", "</text></svg>");
        std::fs::write(dir.join("d.svg"), deep).unwrap();
        assert!(Vector::open(&dir.join("d.svg")).is_none());
        let group = "<g opacity='.9'><rect width='9' height='9'/>";
        std::fs::write(dir.join("e.svg"), nest(group, "</g>", 100)).unwrap();
        assert!(Vector::open(&dir.join("e.svg")).is_none());
        std::fs::write(dir.join("f.svg"), nest(group, "</g>", 10)).unwrap();
        let v = Vector::open(&dir.join("f.svg")).unwrap();
        assert!(v.layers >= 10 && v.size.w * v.size.h < AREA * 0.5);
        // Names that stand for long texts. Those of drawing programs are short and fine.
        let named = |text: &str| {
            let b = "x".repeat(100_000);
            format!(
                "<!DOCTYPE svg [<!ENTITY b '{b}'><!ENTITY a \"{}\"><!ENTITY ns 'http://www.w3.org/2000/svg'>]><svg xmlns='&ns;' width='9' height='9'><desc>{text}</desc></svg>",
                "&b;".repeat(255)
            )
        };
        std::fs::write(dir.join("h.svg"), named(&"&a;".repeat(20))).unwrap();
        assert!(Vector::open(&dir.join("h.svg")).is_none());
        let plain = "<!DOCTYPE svg [<!ENTITY ns 'http://www.w3.org/2000/svg'>]><svg xmlns='&ns;' width='9' height='9'><rect width='9' height='9'/><desc>&amp;&#65;&lt;</desc></svg>";
        std::fs::write(dir.join("i.svg"), plain).unwrap();
        assert!(Vector::open(&dir.join("i.svg")).is_some());
        // A photo inside that says it is huge.
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend([0, 0, 0x9c, 0x40, 0, 0, 0x9c, 0x40, 8, 2, 0, 0, 0]);
        assert!(is_too_large_inside(&png) && is_too_large_inside(&png[..20]));
        png[18] = 0;
        assert_eq!(pixels_inside(&png), Some(64 * 40000));
        assert_eq!(pixels_inside(b"GIF89a\x10\0\x20\0"), Some(16 * 32));
        let jpeg = [
            0xff, 0xd8, 0xff, 0xe0, 0, 4, 1, 2, 0xff, 0xff, 0xc4, 0, 3, 9, 0xff, 0xc2, 0, 11, 8, 0x40, 0,
            0x40, 0,
        ];
        assert_eq!(pixels_inside(&jpeg), Some(16384 * 16384));
        assert!(is_too_large_inside(&jpeg) && is_too_large_inside(&jpeg[..16]));
        let mut webp = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0".to_vec();
        webp.extend([0xff, 0x3f, 0, 0xff, 0x3f, 0]);
        assert_eq!(pixels_inside(&webp), Some(16384 * 16384));
        let lossless = b"RIFF\0\0\0\0WEBPVP8L\x0a\0\0\0\x2f\x0f\xc0\x07\0";
        assert_eq!(pixels_inside(lossless), Some(16 * 32));
        let lossy = b"RIFF\0\0\0\0WEBPVP8 \x0a\0\0\0\0\0\0\x9d\x01\x2a\x10\0\x20\0";
        assert_eq!(pixels_inside(lossy), Some(16 * 32));
        assert!(is_too_large_inside(b"RIFF") && is_too_large_inside(b"nothing"));
        // Many names for styles, as drawing programs write them, and each used many times.
        let style = "fill-rule:nonzero;clip-rule:nonzero;fill:#FFFFFF;stroke:#000000;stroke-miterlimit:4;";
        let styled = format!(
            "<!DOCTYPE svg [<!ENTITY st0 \"{style}\">]><svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'>{}</svg>",
            "<rect width='9' height='9' style='&st0;'/>".repeat(5000)
        );
        assert!(!expands_too_much(&styled));
        std::fs::write(dir.join("j.svg"), styled).unwrap();
        assert!(Vector::open(&dir.join("j.svg")).is_some());
        // Nothing but declarations, also without an end. It must not take long.
        let t = std::time::Instant::now();
        assert!(!expands_too_much(&"<!ENTITY".repeat(1 << 20)));
        assert!(!expands_too_much(&("<!ENTITY".repeat(1 << 20) + "'")));
        assert!(expands_too_much(
            &("<!ENTITY ".repeat(1 << 20) + "'&a;" + &"&a;".repeat(10_000))
        ));
        assert!(t.elapsed() < std::time::Duration::from_secs(20));
        let gz = std::fs::File::create(dir.join("g.svgz")).unwrap();
        let mut gz = flate2::write::GzEncoder::new(gz, flate2::Compression::fast());
        std::io::Write::write_all(&mut gz, &vec![b' '; MAX_FILE as usize + 10]).unwrap();
        gz.finish().unwrap();
        assert!(Vector::open(&dir.join("g.svgz")).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
