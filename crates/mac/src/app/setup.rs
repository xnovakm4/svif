//! Installing the application and choosing which files it opens. Both only when asked for.

use super::*;
use crate::ui::widgets::ns;
use objc2_uniform_type_identifiers::UTType;
use svif_core::lang::{fill, tr};
use svif_core::update::{Updates, Version, is_reminder_due, version};

const ID: &str = "cz.svif.viewer";
const REPOSITORY: &str = "https://github.com/xnovakm4/svif";

/// The only group whose name has to be translated.
const RAW: &str = "RAW";

/// Videos among `GROUPS` start here, and sounds after them.
const VIDEOS: usize = 10;
const SOUNDS: usize = 14;

/// What a kind of files is. Each has its button, and its application to go back to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    Picture,
    Video,
    Sound,
}
/// Rows of the question.
const ROWS: usize = 5;

/// Kinds of files offered in the question, with the extensions that belong to them. Pictures
/// first, then videos, then sounds.
const GROUPS: [(&str, &[&str]); 17] = [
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
    ("MP4, MOV", &["mp4", "m4v", "mov"]),
    ("AVI, MKV, WebM", &["avi", "mkv", "webm"]),
    ("MPEG", &["mpg", "mpeg", "vob", "mts", "m2ts"]),
    ("WMV, FLV, 3GP", &["wmv", "asf", "flv", "f4v", "3gp", "3g2"]),
    ("MP3, AAC, M4A", &["mp3", "aac", "m4a"]),
    ("FLAC, WAV, AIFF", &["flac", "wav", "aiff", "aifc"]),
    ("Ogg, Opus, WMA", &["ogg", "opus", "wma", "mka"]),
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

/// The path for the user, with ~ for the home folder.
fn short(p: &Path) -> String {
    let s = NSString::from_str(&p.to_string_lossy());
    s.stringByAbbreviatingWithTildeInPath().to_string()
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

/// The application on the disk is being replaced right now.
pub(super) static INSTALLING: AtomicBool = AtomicBool::new(false);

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
    // In one step where the disk can do it: quitting in the middle leaves a whole application.
    if had && files::swap(&new, to).is_ok() {
        clean(&new);
        return Ok(());
    }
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

fn running() -> Version {
    version(env!("CARGO_PKG_VERSION")).unwrap_or_default()
}

/// The version of a bundle on the disk. The system remembers the one from the start, so the
/// file is read.
fn version_of(app: &Path) -> Option<Version> {
    let os = std::ffi::OsStr::new;
    let shown = run(
        "/usr/bin/plutil",
        &[
            os("-extract"),
            os("CFBundleShortVersionString"),
            os("raw"),
            app.join("Contents/Info.plist").as_os_str(),
        ],
    )?;
    version(&shown)
}

/// The installed version, which is newer than the running one after an update without a switch.
fn present() -> Version {
    let installed = bundle().filter(|p| is_installed(p)).and_then(|p| version_of(&p));
    installed.unwrap_or_default().max(running())
}

fn seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn remembered(file: &Path) -> Updates {
    Updates::parse(&std::fs::read_to_string(file).unwrap_or_default())
}

/// Changes what is remembered. More Svifs may run, so it is always read again. Worker threads
/// only.
fn remember(file: &Path, f: impl FnOnce(&mut Updates)) -> Updates {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut u = remembered(file);
    f(&mut u);
    let new = file.with_extension(format!("{}.tmp", std::process::id()));
    let done = file.parent().is_none_or(|d| std::fs::create_dir_all(d).is_ok())
        && std::fs::write(&new, u.to_text()).is_ok()
        && std::fs::rename(&new, file).is_ok();
    if !done {
        let _ = std::fs::remove_file(&new);
    }
    u
}

/// Looks for a new version when it is time. Returns the one that is newer than `have`, and
/// whether to speak about it. When nothing can be remembered, nothing is asked, because that
/// would happen again with every start.
fn look(
    file: &Path,
    have: Version,
    now: u64,
    latest: impl FnOnce() -> Result<String, String>,
) -> (Option<Version>, bool) {
    let mut u = remembered(file);
    if u.is_due(now) {
        remember(file, |u| u.tried = now);
        if remembered(file).tried == now
            && let Some(v) = latest().ok().and_then(|t| version(&t))
        {
            u = remember(file, |u| u.answered(v, now));
        }
    }
    (u.newer(have), u.to_offer(have, now).is_some())
}

/// What the running application knows about updates.
#[derive(Default)]
pub(super) struct State {
    looking: bool,
    /// Being downloaded and installed.
    pub(super) working: bool,
    new: Option<Version>,
    /// What the user has seen and when, in case it cannot be written down.
    told: Option<(Version, u64)>,
}

fn show(v: Version) -> String {
    format!("{}.{}.{}", v[0], v[1], v[2])
}

/// The latest release. Nothing about the user or the computer is sent.
fn latest() -> Result<String, String> {
    #[cfg(feature = "selftest")]
    return std::env::var("SVIF_LATEST").map_err(|_| tr().update_no_answer.into());
    #[cfg(not(feature = "selftest"))]
    ask_github()
}

#[cfg_attr(feature = "selftest", allow(dead_code))]
fn ask_github() -> Result<String, String> {
    let url = format!("{REPOSITORY}/releases/latest");
    let end = run(
        "/usr/bin/curl",
        &[
            // Settings of the user could turn off checks or add something about them.
            "-q",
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

/// Nothing in the bundle is changed and it is signed with the certificate that releases have. The
/// signature alone would not say anything, everybody can make one.
fn is_genuine(app: &Path) -> bool {
    let os = std::ffi::OsStr::new;
    let publisher = format!("-R={}", include_str!("../../../../scripts/publisher.txt").trim());
    let args = [
        os("--verify"),
        os("--strict"),
        os("--deep"),
        os(&publisher),
        app.as_os_str(),
    ];
    run("/usr/bin/codesign", &args).is_some()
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
            os("-q"),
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
    if identifier(&app).as_deref() != Some(ID)
        || version_of(&app).is_none()
        || version_of(&app) != version(tag)
        || !is_genuine(&app)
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

/// Videos that QuickTime Player plays.
const QUICKTIME: [&str; 6] = [
    "public.mpeg-4",
    "com.apple.quicktime-movie",
    "com.apple.m4v-video",
    "public.3gpp",
    "public.3gpp2",
    "public.mpeg",
];

/// The application that gets a kind of video when Svif gives it up: QuickTime Player for what
/// it plays, otherwise another player that is installed.
fn player(identifier: &str) -> Option<Retained<NSURL>> {
    let w = NSWorkspace::sharedWorkspace();
    let quicktime = w.URLForApplicationWithBundleIdentifier(ns_string!("com.apple.QuickTimePlayerX"));
    if QUICKTIME.contains(&identifier) {
        return quicktime;
    }
    let t = UTType::typeWithIdentifier(&NSString::from_str(identifier))?;
    let other = w.URLsForApplicationsToOpenContentType(&t).into_iter().find(|u| {
        let id = files::path(u).and_then(|p| self::identifier(&p));
        id.is_some_and(|i| i != ID && i != "com.apple.QuickTimePlayerX")
    });
    other.or(quicktime)
}

/// The application that gets a kind of sound when Svif gives it up: Music for what it plays,
/// otherwise what would get a video.
fn music(identifier: &str) -> Option<Retained<NSURL>> {
    let w = NSWorkspace::sharedWorkspace();
    let t = UTType::typeWithIdentifier(&NSString::from_str(identifier))?;
    let music = w.URLsForApplicationsToOpenContentType(&t).into_iter().find(|u| {
        let id = files::path(u).and_then(|p| self::identifier(&p));
        id.is_some_and(|i| i == "com.apple.Music")
    });
    music.or_else(|| player(identifier))
}

fn opens(t: &UTType) -> bool {
    NSWorkspace::sharedWorkspace()
        .URLForApplicationToOpenContentType(t)
        .and_then(|u| files::path(&u))
        .and_then(|p| identifier(&p))
        .is_some_and(|i| i == ID)
}

impl App {
    pub(super) fn note(&'static self, title: &str, text: &str) {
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
            return self.note(tr().installed_already, &short(&from));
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
        let there = version_of(&to).filter(|v| *v > running());
        let newer = there
            .map(|v| format!("{}.{}.{}", v[0], v[1], v[2]))
            .unwrap_or_default();
        a.setInformativeText(&ns(&fill(
            if there.is_some() {
                tr().install_note_newer
            } else if to.exists() {
                tr().install_note_replace
            } else {
                tr().install_note
            },
            &[
                ("folder", &short(to.parent().unwrap_or(&to))),
                ("version", &newer),
            ],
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

    fn updates_file(&self) -> PathBuf {
        self.settings.with_file_name("updates.txt")
    }

    pub fn new_version(&self) -> Option<String> {
        self.m.borrow().updates.new.map(show)
    }

    pub(super) fn toggle_update_check(&'static self) {
        let on = !self.cfg(|c| c.update_check);
        self.configure(move |c| c.update_check = on);
        if on {
            self.watch_updates();
        }
    }

    /// Once a day asks for the latest version, without a word when there is nothing new. Only
    /// an installed Svif does it, that is the one that can be replaced.
    pub(super) fn watch_updates(&'static self) {
        let test = cfg!(feature = "selftest") && std::env::var_os("SVIF_LATEST").is_some();
        if !test && (cfg!(feature = "selftest") || !bundle().is_some_and(|p| is_installed(&p))) {
            return;
        }
        {
            let mut m = self.m.borrow_mut();
            let m = &mut *m;
            if !m.cfg.update_check || m.updates.working || std::mem::replace(&mut m.updates.looking, true) {
                return;
            }
        }
        let file = self.updates_file();
        in_background(move || {
            let (new, speak) = look(&file, present(), seconds(), latest);
            on_main(move |a| {
                let on = {
                    let mut m = a.m.borrow_mut();
                    m.updates.looking = false;
                    let on = m.cfg.update_check && !m.updates.working;
                    if on {
                        m.updates.new = new;
                    }
                    on
                };
                if let Some(v) = new.filter(|v| on && speak && !a.is_told(*v) && a.may_speak()) {
                    a.say(
                        &fill(tr().update_found, &[("version", &show(v))]),
                        Some(Command::Update),
                        12.0,
                    );
                    // Browsing replaces the message, then it is offered the next time.
                    after(4.0, move |a| {
                        if a.ui.hud.offers(Command::Update) && a.has_keyboard() {
                            a.told(v);
                        }
                    });
                }
            });
        });
    }

    /// The user has seen that there is this version.
    fn told(&'static self, v: Version) {
        let (file, now) = (self.updates_file(), seconds());
        self.m.borrow_mut().updates.told = Some((v, now));
        in_background(move || {
            remember(&file, |u| u.offered = now);
        });
    }

    /// The text and the button of the message, when it is there.
    #[cfg(feature = "selftest")]
    pub fn updates_for_test(&'static self, look: bool) -> (Option<(String, NSRect)>, PathBuf) {
        if look {
            self.watch_updates();
        }
        (self.ui.hud.for_test(), self.updates_file())
    }

    fn is_told(&self, v: Version) -> bool {
        let told = self.m.borrow().updates.told;
        told.is_some_and(|(w, t)| w == v && !is_reminder_due(t, seconds()))
    }

    /// Nobody is in the middle of something. Otherwise it waits for the next time.
    fn may_speak(&self) -> bool {
        let m = self.m.borrow();
        m.visible
            && self.has_keyboard()
            && m.is_free()
            && !m.adjusting
            && m.slide_at.is_none()
            && m.hud_until.is_none()
            && self.playing.borrow().is_none()
            && self.ui.window.attachedSheet().is_none()
    }

    pub(super) fn ask_update(&'static self) {
        if self.m.borrow().updates.working {
            return self.say(tr().update_loading, None, 5.0);
        }
        self.message(tr().update_checking, false);
        let file = self.updates_file();
        in_background(move || {
            let r = latest();
            let have = present();
            if let Some(v) = r.as_ref().ok().and_then(|t| version(t)) {
                remember(&file, |u| u.answered(v, seconds()));
            }
            on_main(move |a| {
                let new = r.as_ref().ok().and_then(|t| version(t)).filter(|v| *v > have);
                if r.is_ok() {
                    a.m.borrow_mut().updates.new = new;
                }
                if !a.m.borrow().visible {
                    return;
                }
                let tag = match r {
                    Ok(t) => t,
                    Err(e) => return a.message(&e, false),
                };
                match (new, bundle()) {
                    (Some(v), _) => {
                        a.offer(tag);
                        a.told(v);
                    }
                    // Installed already, only this one is still the old one.
                    (None, Some(p)) if have > running() => a.installed(p),
                    _ => a.message(
                        &fill(tr().update_none, &[("version", &env!("CARGO_PKG_VERSION"))]),
                        false,
                    ),
                }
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
            &[("version", &env!("CARGO_PKG_VERSION")), ("path", &short(&to))],
        )));
        a.addButtonWithTitle(&ns(tr().update_apply));
        a.addButtonWithTitle(&ns(tr().later))
            .setKeyEquivalent(ns_string!("\u{1b}"));
        a.addButtonWithTitle(&ns(tr().update_skip));
        let file = self.updates_file();
        self.sheet(&a, move |i| {
            if i == 2 {
                let (file, v) = (file.clone(), version(&tag));
                in_background(move || {
                    remember(&file, |u| u.skipped = v);
                });
            }
            if i != 0 {
                return;
            }
            let (tag, to) = (tag.clone(), to.clone());
            let busy = with(|a| std::mem::replace(&mut a.m.borrow_mut().updates.working, true));
            if busy != Some(false) {
                return;
            }
            with(|a| a.say(tr().update_loading, None, 300.0));
            in_background(move || {
                let dir = std::env::temp_dir().join(format!("svif-update-{}", std::process::id()));
                let _ = std::fs::remove_dir_all(&dir);
                // A new folder of this user only, not one that somebody else has put there.
                let made = {
                    use std::os::unix::fs::DirBuilderExt;
                    std::fs::DirBuilder::new().mode(0o700).create(&dir)
                };
                let r = made
                    .map_err(|e| fill(tr().install_error, &[("error", &e)]))
                    .and_then(|()| download(&tag, &dir))
                    .and_then(|app| {
                        // Only this part must not be cut short by quitting.
                        INSTALLING.store(true, Ordering::Relaxed);
                        let r = install(&app, &to);
                        INSTALLING.store(false, Ordering::Relaxed);
                        r
                    });
                let _ = std::fs::remove_dir_all(&dir);
                on_main(move |a| {
                    a.ui.hud.hide(false);
                    a.m.borrow_mut().updates.working = false;
                    match r {
                        Ok(()) => {
                            a.m.borrow_mut().updates.new = None;
                            a.installed(to)
                        }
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
            short(&to),
            tr().installed_note
        )));
        a.addButtonWithTitle(&ns(tr().switch));
        a.addButtonWithTitle(&ns(tr().later))
            .setKeyEquivalent(ns_string!("\u{1b}"));
        self.sheet(&a, move |i| {
            let Some(u) = files::url(&to).filter(|_| i == 0) else {
                return;
            };
            // It would only quit after them.
            let busy = with(|a| {
                let busy = a.m.borrow().batch.is_some();
                if busy {
                    a.message(tr().still_saving, false);
                }
                busy
            });
            if busy != Some(false) {
                return;
            }
            // Unsaved changes would stay behind in this process.
            let ready = with(|a| a.may_quit()).unwrap_or(false);
            if !ready {
                return;
            }
            let agreed = with(|a| {
                let m = a.m.borrow();
                (m.edits.clone(), m.outdated.clone())
            })
            .unwrap_or_default();
            let c = NSWorkspaceOpenConfiguration::configuration();
            c.setCreatesNewApplicationInstance(true);
            let done = RcBlock::new(move |_: *mut NSRunningApplication, e: *mut NSError| {
                let ok = e.is_null();
                let agreed = agreed.clone();
                on_main(move |a| {
                    if ok {
                        // Changes made while it was starting are asked about again.
                        {
                            let mut m = a.m.borrow_mut();
                            if m.saving.is_empty() && m.batch.is_none() {
                                m.edits.retain(|p, e| agreed.0.get(p) != Some(e));
                                m.outdated.retain(|p, o| agreed.1.get(p) != Some(o));
                            }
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
        let columns = GROUPS.len().div_ceil(ROWS) as f64;
        let view = ui::widgets::Plain::new(self.mtm, ui::rect(0.0, 0.0, columns * 190.0, 176.0));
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
                (i / ROWS) as f64 * 190.0,
                (i % ROWS) as f64 * 27.0,
                180.0,
                22.0,
            ));
            view.addSubview(&b);
            let sort = match i {
                i if i >= SOUNDS => Sort::Sound,
                i if i >= VIDEOS => Sort::Video,
                _ => Sort::Picture,
            };
            boxes.push((b, types, sort));
        }
        // Everything of a kind at once.
        let mut x = 0.0;
        let all = [
            tr().types_all_pictures,
            tr().types_all_videos,
            tr().types_all_sounds,
            tr().types_none,
        ];
        for (tag, text) in all.into_iter().enumerate() {
            let b = unsafe {
                NSButton::buttonWithTitle_target_action(
                    &ns(text),
                    Some(target(self.mtm)),
                    Some(sel!(svifTypesAll:)),
                    self.mtm,
                )
            };
            b.setTag(tag as isize);
            b.sizeToFit();
            let w = b.frame().size.width;
            b.setFrame(ui::rect(x - 6.0, 144.0, w, 32.0));
            x += w + 2.0;
            view.addSubview(&b);
        }
        *self.type_boxes.borrow_mut() = boxes.iter().map(|b| (b.0.clone(), b.2)).collect();
        let a = NSAlert::new(self.mtm);
        a.setMessageText(&ns(tr().types_question));
        a.setInformativeText(&ns(tr().types_note));
        a.setAccessoryView(Some(&view));
        a.addButtonWithTitle(&ns(tr().types_apply));
        a.addButtonWithTitle(&ns(tr().cancel))
            .setKeyEquivalent(ns_string!("\u{1b}"));
        self.sheet(&a, move |i| {
            with(|a| a.type_boxes.borrow_mut().clear());
            if i != 0 {
                return;
            }
            // Only what the user really switched.
            let todo: Vec<(String, bool, Sort)> = boxes
                .iter()
                .filter(|(b, ..)| b.state() != NSControlStateValueMixed)
                .flat_map(|(b, types, sort)| {
                    let on = b.state() == NSControlStateValueOn;
                    let other = types.iter().filter(move |t| t.1 != on);
                    other.map(move |t| (t.0.identifier().to_string(), on, *sort))
                })
                .collect();
            if !todo.is_empty() {
                with(|a| a.assign(todo, 0));
            }
        });
    }

    /// A button below the kinds of files: 0 turns all pictures on, 1 all videos, 2 all sounds,
    /// 3 everything off.
    pub fn choose_types(&self, button: isize) {
        for (b, sort) in self.type_boxes.borrow().iter() {
            let state = match (button, sort) {
                (0, Sort::Picture) | (1, Sort::Video) | (2, Sort::Sound) => NSControlStateValueOn,
                (3, _) => NSControlStateValueOff,
                _ => continue,
            };
            b.setAllowsMixedState(false);
            b.setState(state);
        }
    }

    /// The names of the kinds that are turned on in the question.
    #[cfg(feature = "selftest")]
    pub fn types_for_test(&self) -> Vec<String> {
        let on = |b: &&(Retained<NSButton>, Sort)| b.0.state() == NSControlStateValueOn;
        let boxes = self.type_boxes.borrow();
        boxes.iter().filter(on).map(|b| b.0.title().to_string()).collect()
    }

    /// One after another, because the system may ask about each of them.
    fn assign(&'static self, mut todo: Vec<(String, bool, Sort)>, failed: usize) {
        let Some((t, on, sort)) = todo.pop() else {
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
            // What opens them on a new Mac.
            match sort {
                Sort::Video => player(&t),
                Sort::Sound => music(&t),
                Sort::Picture => w.URLForApplicationWithBundleIdentifier(ns_string!("com.apple.Preview")),
            }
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
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleExecutable</key><string>svif</string><key>CFBundleIdentifier</key><string>{id}</string></dict></plist>"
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
    fn only_releases_are_genuine() {
        let d = std::env::temp_dir().join(format!("svif-genuine-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let app = d.join("Svif.app");
        make(&app, ID, "one");
        let os = std::ffi::OsStr::new;
        let sign = [
            os("--force"),
            os("--sign"),
            os("-"),
            os("--identifier"),
            os(ID),
            app.as_os_str(),
        ];
        run("/usr/bin/codesign", &sign).unwrap();
        // Whole, with the right name, and still not from us.
        assert!(
            run(
                "/usr/bin/codesign",
                &[os("--verify"), os("--strict"), app.as_os_str()]
            )
            .is_some()
        );
        assert!(!is_genuine(&app));
        std::fs::remove_dir_all(d).unwrap();
        // A real one, `SVIF_RELEASE=…/Svif.app cargo test genuine`.
        if let Some(p) = std::env::var_os("SVIF_RELEASE") {
            assert!(is_genuine(Path::new(&p)));
        }
    }

    #[test]
    fn looks_once_a_day_and_remembers() {
        let d = std::env::temp_dir().join(format!("svif-look-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let file = d.join("Svif/updates.txt");
        assert!(version(env!("CARGO_PKG_VERSION")).is_some());
        let have = [0, 5, 0];
        let never = || -> Result<String, String> { panic!("asked too early") };
        let t = 1_800_000_000;
        let new = Some([0, 6, 0]);
        // No answer is tried again soon, but not at once.
        assert_eq!(look(&file, have, t, || Err("offline".into())), (None, false));
        assert_eq!(look(&file, have, t + 60, never), (None, false));
        assert_eq!(look(&file, have, t + 700, || Ok("v0.6.0".into())), (new, true));
        // Not shown yet, so it is offered with the next start, without the network.
        assert_eq!(look(&file, have, t + 800, never), (new, true));
        remember(&file, |u| u.offered = t + 800);
        assert_eq!(look(&file, have, t + 900, never), (new, false));
        // Updated meanwhile.
        assert_eq!(look(&file, [0, 6, 0], t + 900, never), (None, false));
        assert_eq!(std::fs::read_dir(d.join("Svif")).unwrap().count(), 1);
        // Where nothing can be written, nothing is asked.
        std::fs::write(d.join("file"), "").unwrap();
        assert_eq!(look(&d.join("file/updates.txt"), have, t, never), (None, false));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Needs the network: `cargo test release_can -- --ignored`
    #[test]
    #[ignore]
    fn release_can_be_downloaded_and_installed() {
        let d = std::env::temp_dir().join(format!("svif-release-{}", std::process::id()));
        let app = download(&ask_github().unwrap(), &d).unwrap();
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
