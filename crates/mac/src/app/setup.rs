//! Installing the application and choosing which files it opens. Both only when asked for.

use super::*;
use crate::ui::widgets::ns;
use objc2_uniform_type_identifiers::UTType;
use svif_core::lang::{fill, tr};

const ID: &str = "cz.svif.viewer";
const REPOSITORY: &str = "https://github.com/xnovakm4/svif";

/// The only group whose name has to be translated.
const RAW: &str = "RAW";

/// Kinds of files offered in the question, with the extensions that belong to them.
const GROUPS: [(&str, &[&str]); 10] = [
    ("JPEG", &["jpg"]),
    ("HEIC, HEIF", &["heic", "heif", "heics"]),
    ("PNG", &["png"]),
    ("WebP, AVIF, JPEG XL", &["webp", "avif", "jxl"]),
    ("GIF", &["gif"]),
    ("TIFF, BMP", &["tif", "bmp"]),
    (
        RAW,
        &[
            "dng", "cr2", "cr3", "crw", "nef", "nrw", "arw", "srf", "sr2", "raf", "orf", "rw2", "pef", "srw",
            "rwl", "3fr", "fff", "iiq", "erf", "mrw", "dcr", "mos",
        ],
    ),
    ("Photoshop (PSD)", &["psd"]),
    ("SVG", &["svg"]),
    ("PDF, Illustrator", &["pdf", "ai"]),
];

/// The bundle this program runs from. None for a bare executable.
fn bundle() -> Option<PathBuf> {
    let p = files::path(&NSBundle::mainBundle().bundleURL())?;
    p.extension().is_some_and(|e| e == "app").then_some(p)
}

fn place() -> PathBuf {
    std::env::home_dir()
        .unwrap_or_default()
        .join("Applications/Svif.app")
}

fn is_installed(p: &Path) -> bool {
    let real = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let home = place();
    real.starts_with("/Applications")
        || home
            .parent()
            .is_some_and(|d| real.starts_with(std::fs::canonicalize(d).unwrap_or_else(|_| d.to_path_buf())))
}

fn identifier(app: &Path) -> Option<String> {
    let u = files::url(app)?;
    Some(NSBundle::bundleWithURL(&u)?.bundleIdentifier()?.to_string())
}

/// Copies the bundle next to its place and then swaps them, so there is always a whole one.
fn install(from: &Path, to: &Path) -> Result<(), String> {
    if to.exists() && identifier(to).as_deref() != Some(ID) {
        return Err(fill(tr().install_other, &[("path", &to.display())]));
    }
    let failed = |e: std::io::Error| fill(tr().install_error, &[("error", &e)]);
    let dir = to.parent().ok_or(tr().install_wrong_place)?;
    std::fs::create_dir_all(dir).map_err(failed)?;
    let tag = std::process::id();
    let (new, old) = (
        dir.join(format!(".Svif-{tag}-new.app")),
        dir.join(format!(".Svif-{tag}-old.app")),
    );
    let clean = |p: &Path| {
        let _ = std::fs::remove_dir_all(p);
    };
    clean(&new);
    let (Some(a), Some(b)) = (files::url(from), files::url(&new)) else {
        return Err(tr().install_wrong_place.into());
    };
    NSFileManager::defaultManager()
        .copyItemAtURL_toURL_error(&a, &b)
        .map_err(|e| {
            clean(&new);
            fill(tr().install_error, &[("error", &e.localizedDescription())])
        })?;
    let had = to.exists();
    if had {
        std::fs::rename(to, &old).map_err(|e| {
            clean(&new);
            failed(e)
        })?;
    }
    if let Err(e) = std::fs::rename(&new, to) {
        if had {
            let _ = std::fs::rename(&old, to);
        }
        clean(&new);
        return Err(failed(e));
    }
    clean(&old);
    Ok(())
}

fn run(program: &str, args: &[&std::ffi::OsStr]) -> Option<String> {
    let o = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// "v1.2.3" or "1.2.3".
fn version(s: &str) -> Option<[u32; 3]> {
    let mut p = s
        .strip_prefix('v')
        .unwrap_or(s)
        .split('.')
        .map(|x| x.parse().ok());
    let v = [p.next()??, p.next()??, p.next()??];
    p.next().is_none().then_some(v)
}

/// The latest release. Nothing about the user or the computer is sent.
fn latest() -> Result<String, String> {
    let url = format!("{REPOSITORY}/releases/latest");
    let end = run(
        "/usr/bin/curl",
        &[
            "-fsSL",
            "--proto",
            "=https",
            "--max-time",
            "20",
            "-o",
            "/dev/null",
            "-w",
            "%{url_effective}",
            &url,
        ]
        .map(std::ffi::OsStr::new),
    )
    .ok_or(tr().update_no_answer)?;
    // The address leads to the page of the release.
    let tag = end.rsplit_once("/releases/tag/").map(|x| x.1.to_string());
    tag.filter(|t| version(t).is_some())
        .ok_or(tr().update_no_release.into())
}

/// Downloads a release to an empty folder and checks that it is a whole Svif of that version.
fn download(tag: &str, dir: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let (zip, out) = (dir.join("Svif.zip"), dir.join("new"));
    let url = format!("{REPOSITORY}/releases/download/{tag}/Svif.zip");
    let os = std::ffi::OsStr::new;
    run(
        "/usr/bin/curl",
        &[
            os("-fsSL"),
            os("--proto"),
            os("=https"),
            os("--max-time"),
            os("300"),
            os("--max-filesize"),
            os("200000000"),
            os("-o"),
            zip.as_os_str(),
            os(&url),
        ],
    )
    .ok_or(tr().download_failed)?;
    run(
        "/usr/bin/ditto",
        &[os("-x"), os("-k"), zip.as_os_str(), out.as_os_str()],
    )
    .ok_or(tr().download_broken)?;
    let app = out.join("Svif.app");
    let shown = run(
        "/usr/bin/plutil",
        &[
            os("-extract"),
            os("CFBundleShortVersionString"),
            os("raw"),
            app.join("Contents/Info.plist").as_os_str(),
        ],
    );
    let whole = run(
        "/usr/bin/codesign",
        &[os("--verify"), os("--strict"), os("--deep"), app.as_os_str()],
    );
    if identifier(&app).as_deref() != Some(ID)
        || shown.as_deref().and_then(version) != version(tag)
        || whole.is_none()
    {
        return Err(tr().download_wrong.into());
    }
    Ok(app)
}

/// System types of a group. Unknown extensions get made-up types, which cannot be assigned.
fn types(extensions: &[&str]) -> Vec<Retained<UTType>> {
    let mut v: Vec<Retained<UTType>> = vec![];
    for e in extensions {
        if let Some(t) = UTType::typeWithFilenameExtension(&NSString::from_str(e))
            && !t.isDynamic()
            && !v.iter().any(|x| x.identifier() == t.identifier())
        {
            v.push(t);
        }
    }
    v
}

fn opens(t: &UTType) -> bool {
    NSWorkspace::sharedWorkspace()
        .URLForApplicationToOpenContentType(t)
        .and_then(|u| files::path(&u))
        .and_then(|p| identifier(&p))
        .is_some_and(|i| i == ID)
}

impl App {
    fn note(&'static self, title: &str, text: &str) {
        let a = NSAlert::new(self.mtm);
        a.setMessageText(&NSString::from_str(title));
        a.setInformativeText(&NSString::from_str(text));
        self.sheet(&a, |_| {});
    }

    pub(super) fn ask_install(&'static self) {
        let Some(from) = bundle() else {
            return self.message(tr().install_only_app, false);
        };
        if is_installed(&from) {
            return self.note(tr().installed_already, &from.display().to_string());
        }
        let to = place();
        let me = std::process::id() as i32;
        let other = NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(ID))
            .iter()
            .any(|r| r.processIdentifier() != me);
        if other {
            return self.note(tr().install_running, tr().install_running_note);
        }
        let a = NSAlert::new(self.mtm);
        a.setMessageText(&ns(tr().install_question));
        a.setInformativeText(&ns(&fill(
            if to.exists() {
                tr().install_note_replace
            } else {
                tr().install_note
            },
            &[("folder", &to.parent().unwrap_or(&to).display())],
        )));
        a.addButtonWithTitle(&ns(tr().install));
        a.addButtonWithTitle(&ns(tr().cancel))
            .setKeyEquivalent(ns_string!("\u{1b}"));
        self.sheet(&a, move |i| {
            if i != 0 {
                return;
            }
            let (from, to) = (from.clone(), to.clone());
            in_background(move || {
                let r = install(&from, &to);
                on_main(move |a| match r {
                    Ok(()) => a.installed(to),
                    Err(e) => a.note(tr().install_failed, &e),
                });
            });
        });
    }

    pub(super) fn ask_update(&'static self) {
        self.message(tr().update_checking, false);
        in_background(|| {
            let r = latest();
            on_main(move |a| match r {
                Err(e) => a.message(&e, false),
                Ok(tag) if version(&tag) <= version(env!("CARGO_PKG_VERSION")) => {
                    a.message(
                        &fill(tr().update_none, &[("version", &env!("CARGO_PKG_VERSION"))]),
                        false,
                    );
                }
                Ok(tag) => a.offer(tag),
            });
        });
    }

    fn offer(&'static self, tag: String) {
        let to = bundle().filter(|p| is_installed(p)).unwrap_or_else(place);
        let a = NSAlert::new(self.mtm);
        a.setMessageText(&NSString::from_str(&fill(
            tr().update_found,
            &[("version", &tag.trim_start_matches('v'))],
        )));
        a.setInformativeText(&NSString::from_str(&fill(
            tr().update_note,
            &[("version", &env!("CARGO_PKG_VERSION")), ("path", &to.display())],
        )));
        a.addButtonWithTitle(&ns(tr().update_apply));
        a.addButtonWithTitle(&ns(tr().cancel))
            .setKeyEquivalent(ns_string!("\u{1b}"));
        self.sheet(&a, move |i| {
            if i != 0 {
                return;
            }
            let (tag, to) = (tag.clone(), to.clone());
            with(|a| a.say(tr().update_loading, false, 300.0));
            in_background(move || {
                let dir = std::env::temp_dir().join(format!("svif-update-{}", std::process::id()));
                let _ = std::fs::remove_dir_all(&dir);
                let r = download(&tag, &dir).and_then(|app| install(&app, &to));
                let _ = std::fs::remove_dir_all(&dir);
                on_main(move |a| {
                    a.ui.hud.hide(false);
                    match r {
                        Ok(()) => a.installed(to),
                        Err(e) => a.note(tr().update_failed, &e),
                    }
                });
            });
        });
    }

    fn installed(&'static self, to: PathBuf) {
        let a = NSAlert::new(self.mtm);
        a.setMessageText(&ns(tr().installed));
        a.setInformativeText(&NSString::from_str(&format!(
            "{}\n\n{}",
            to.display(),
            tr().installed_note
        )));
        a.addButtonWithTitle(&ns(tr().switch));
        a.addButtonWithTitle(&ns(tr().later))
            .setKeyEquivalent(ns_string!("\u{1b}"));
        self.sheet(&a, move |i| {
            let Some(u) = files::url(&to).filter(|_| i == 0) else {
                return;
            };
            // Unsaved changes would stay behind in this process.
            let ready = with(|a| a.may_quit()).unwrap_or(false);
            if !ready {
                return;
            }
            let agreed = with(|a| a.m.borrow().edits.clone()).unwrap_or_default();
            let c = NSWorkspaceOpenConfiguration::configuration();
            c.setCreatesNewApplicationInstance(true);
            let done = RcBlock::new(move |_: *mut NSRunningApplication, e: *mut NSError| {
                let ok = e.is_null();
                let agreed = agreed.clone();
                on_main(move |a| {
                    if ok {
                        // Changes made while it was starting are asked about again.
                        if a.m.borrow().saving.is_empty() {
                            a.m.borrow_mut().edits.retain(|p, e| agreed.get(p) != Some(e));
                        }
                        NSApplication::sharedApplication(a.mtm).terminate(None);
                    } else {
                        a.message(tr().start_failed, false);
                    }
                });
            });
            NSWorkspace::sharedWorkspace().openApplicationAtURL_configuration_completionHandler(
                &u,
                &c,
                Some(&done),
            );
        });
    }

    pub(super) fn ask_types(&'static self) {
        // The system remembers the place, so it has to be the final one.
        if !cfg!(feature = "selftest") && !bundle().is_some_and(|p| is_installed(&p)) {
            return self.note(tr().types_install_first, tr().types_install_note);
        }
        let view = ui::widgets::Plain::new(self.mtm, ui::rect(0.0, 0.0, 380.0, 134.0));
        let mut boxes = vec![];
        for (i, (name, extensions)) in GROUPS.iter().enumerate() {
            let types: Vec<(Retained<UTType>, bool)> = types(extensions)
                .into_iter()
                .map(|t| {
                    let o = opens(&t);
                    (t, o)
                })
                .collect();
            let on = types.iter().filter(|t| t.1).count();
            // The system may have refused a part of the group.
            let state = if on == 0 {
                NSControlStateValueOff
            } else if on == types.len() {
                NSControlStateValueOn
            } else {
                NSControlStateValueMixed
            };
            let b = unsafe {
                NSButton::checkboxWithTitle_target_action(
                    &ns(if *name == RAW { tr().types_raw } else { name }),
                    None,
                    None,
                    self.mtm,
                )
            };
            b.setAllowsMixedState(state == NSControlStateValueMixed);
            b.setState(state);
            b.setFrame(ui::rect(
                (i / 5) as f64 * 200.0,
                (i % 5) as f64 * 27.0,
                190.0,
                22.0,
            ));
            view.addSubview(&b);
            boxes.push((b, types));
        }
        let a = NSAlert::new(self.mtm);
        a.setMessageText(&ns(tr().types_question));
        a.setInformativeText(&ns(tr().types_note));
        a.setAccessoryView(Some(&view));
        a.addButtonWithTitle(&ns(tr().types_apply));
        a.addButtonWithTitle(&ns(tr().cancel))
            .setKeyEquivalent(ns_string!("\u{1b}"));
        self.sheet(&a, move |i| {
            if i != 0 {
                return;
            }
            // Only what the user really switched.
            let todo: Vec<(String, bool)> = boxes
                .iter()
                .filter(|(b, _)| b.state() != NSControlStateValueMixed)
                .flat_map(|(b, types)| {
                    let on = b.state() == NSControlStateValueOn;
                    let other = types.iter().filter(move |t| t.1 != on);
                    other.map(move |t| (t.0.identifier().to_string(), on))
                })
                .collect();
            if !todo.is_empty() {
                with(|a| a.assign(todo, 0));
            }
        });
    }

    /// One after another, because the system may ask about each of them.
    fn assign(&'static self, mut todo: Vec<(String, bool)>, failed: usize) {
        let Some((t, on)) = todo.pop() else {
            return self.message(
                &if failed == 0 {
                    tr().types_done.to_string()
                } else {
                    fill(tr().types_partly, &[("count", &failed)])
                },
                false,
            );
        };
        let w = NSWorkspace::sharedWorkspace();
        let app = if on {
            bundle().and_then(|p| files::url(&p))
        } else {
            w.URLForApplicationWithBundleIdentifier(ns_string!("com.apple.Preview"))
        };
        let (Some(app), Some(t)) = (app, UTType::typeWithIdentifier(&NSString::from_str(&t))) else {
            return self.assign(todo, failed + 1);
        };
        let rest = RefCell::new(Some(todo));
        let done = RcBlock::new(move |e: *mut NSError| {
            let failed = failed + usize::from(!e.is_null());
            if let Some(todo) = rest.borrow_mut().take() {
                on_main(move |a| a.assign(todo, failed));
            }
        });
        w.setDefaultApplicationAtURL_toOpenContentType_completionHandler(&app, &t, Some(&done));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make(app: &Path, id: &str, text: &str) {
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::write(app.join("Contents/MacOS/svif"), text).unwrap();
        let plist = format!(
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{id}</string></dict></plist>"
        );
        std::fs::write(app.join("Contents/Info.plist"), plist).unwrap();
    }

    #[test]
    fn installing_replaces_only_svif() {
        let d = std::env::temp_dir().join(format!("svif-setup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (from, to) = (d.join("dist/Svif.app"), d.join("Applications/Svif.app"));
        let text = |p: &Path| std::fs::read_to_string(p.join("Contents/MacOS/svif")).unwrap();
        make(&from, ID, "one");
        install(&from, &to).unwrap();
        assert_eq!(text(&to), "one");
        std::fs::write(from.join("Contents/MacOS/svif"), "two").unwrap();
        install(&from, &to).unwrap();
        assert_eq!(text(&to), "two");
        // Nothing is left behind.
        assert_eq!(std::fs::read_dir(to.parent().unwrap()).unwrap().count(), 1);

        let foreign = d.join("other/Svif.app");
        make(&foreign, "com.example.other", "other");
        assert!(
            install(&from, &foreign)
                .unwrap_err()
                .contains("another application")
        );
        assert_eq!(text(&foreign), "other");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn versions_are_compared_as_numbers() {
        assert!(version("v0.10.0") > version("0.9.9"));
        for bad in ["", "v1.2", "1.2.3.4", "latest", "1.2.x"] {
            assert_eq!(version(bad), None);
        }
        assert!(version(env!("CARGO_PKG_VERSION")).is_some());
    }

    /// Needs the network: `cargo test release_can -- --ignored`
    #[test]
    #[ignore]
    fn release_can_be_downloaded_and_installed() {
        let d = std::env::temp_dir().join(format!("svif-release-{}", std::process::id()));
        let app = download(&latest().unwrap(), &d).unwrap();
        install(&app, &d.join("Applications/Svif.app")).unwrap();
        assert_eq!(identifier(&d.join("Applications/Svif.app")).as_deref(), Some(ID));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn every_group_has_a_system_type() {
        for (name, e) in GROUPS {
            assert!(!types(e).is_empty(), "{name}");
        }
    }
}
