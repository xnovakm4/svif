//! Turns the files in `locales` into code. Mistakes in a translation stop the build with the
//! file and the line, a missing text is only a warning and stays in English.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;

type Texts = BTreeMap<String, (usize, String)>;

fn read(path: &Path) -> Texts {
    let name = path.display();
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{name}: {e}"));
    let mut out = Texts::new();
    for (i, line) in text.lines().enumerate() {
        let (n, line) = (i + 1, line.trim());
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            panic!("{name}:{n}: expected `key = text`");
        };
        let (k, v) = (k.trim(), v.trim());
        assert!(!v.is_empty(), "{name}:{n}: `{k}` has no text");
        let old = out.insert(k.into(), (n, v.into()));
        assert!(old.is_none(), "{name}:{n}: `{k}` is there twice");
    }
    out
}

/// Names in braces, sorted.
fn places(text: &str) -> Vec<&str> {
    let mut v: Vec<&str> = text
        .split('{')
        .skip(1)
        .filter_map(|p| p.split_once('}').map(|p| p.0))
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// Texts for the system go to the application bundle, see scripts/bundle.sh.
fn is_system(key: &str) -> bool {
    key.starts_with("NS")
}

fn main() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../locales");
    println!("cargo::rerun-if-changed={}", dir.display());
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .expect("the folder with languages")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "txt"))
        .collect();
    // English is first, it is used when nothing else fits.
    files.sort_by_key(|p| (!p.ends_with("en.txt"), p.clone()));
    let english = read(&files[0]);
    let keys: Vec<&String> = english.keys().filter(|k| !is_system(k)).collect();

    let mut s = String::from("/// All texts of the program in one language.\npub struct Strings {\n");
    for k in &keys {
        let _ = writeln!(s, "    pub {k}: &'static str,");
    }
    s += "}\n\n/// Codes of the languages and their texts, English first.\n";
    s += "pub static LANGUAGES: &[(&str, Strings)] = &[\n";
    for p in &files {
        println!("cargo::rerun-if-changed={}", p.display());
        let (name, texts) = (p.display(), read(p));
        let code = p.file_stem().expect("a name").to_string_lossy();
        for (k, (n, v)) in &texts {
            let Some((_, e)) = english.get(k) else {
                panic!("{name}:{n}: `{k}` is not in en.txt");
            };
            // A date may be written with other parts.
            assert!(
                k == "date" || places(v) == places(e),
                "{name}:{n}: `{k}` must contain {:?} like the English text",
                places(e)
            );
        }
        assert!(texts.contains_key("language"), "{name}: `language` is missing");
        let _ = writeln!(s, "    ({code:?}, Strings {{");
        for k in english.keys() {
            if !texts.contains_key(k) {
                println!("cargo::warning={name}: `{k}` is missing, English is used");
            }
            if !is_system(k) {
                let _ = writeln!(s, "        {k}: {:?},", texts.get(k).unwrap_or(&english[k]).1);
            }
        }
        s += "    }),\n";
    }
    s += "];\n";
    let out = std::env::var("OUT_DIR").expect("set by cargo");
    std::fs::write(Path::new(&out).join("languages.rs"), s).expect("the output folder is writable");
}
