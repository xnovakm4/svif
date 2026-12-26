//! Texts of the program. They come from the files in `locales`, see `build.rs`.

use std::fmt::Display;
use std::sync::atomic::{AtomicUsize, Ordering};

include!(concat!(env!("OUT_DIR"), "/languages.rs"));

static CURRENT: AtomicUsize = AtomicUsize::new(0);

/// Chooses a language by its code. An unknown one leaves the present language.
pub fn set_language(code: &str) {
    if let Some(i) = LANGUAGES.iter().position(|l| l.0 == code) {
        CURRENT.store(i, Ordering::Relaxed);
    }
}

/// Texts in the chosen language.
pub fn tr() -> &'static Strings {
    &LANGUAGES[CURRENT.load(Ordering::Relaxed)].1
}

/// Puts values to their places: `{name}` in the text belongs to `("name", value)`.
pub fn fill(text: &str, values: &[(&str, &dyn Display)]) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('{') {
        out += before;
        let Some((name, after)) = after.split_once('}') else {
            out.push('{');
            rest = after;
            continue;
        };
        match values.iter().find(|v| v.0 == name) {
            Some(v) => out += &v.1.to_string(),
            None => debug_assert!(false, "{name} has no value"),
        }
        rest = after;
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_put_to_their_places() {
        // A value that looks like a place stays as it is.
        assert_eq!(
            fill("{b} of {a}, {b}", &[("a", &1), ("b", &"{a}")]),
            "{a} of 1, {a}"
        );
        assert_eq!(fill("nothing", &[]), "nothing");
    }

    #[test]
    fn languages_have_codes_and_names() {
        assert_eq!(LANGUAGES[0].0, "en");
        assert!(LANGUAGES.iter().any(|l| l.0 == "cs" && l.1.language == "Čeština"));
        assert_eq!(tr().language, "English");
    }
}
