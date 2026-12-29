//! Application state and everything that happens in response to input.
//!
//! The state lives in one `RefCell`. It is never borrowed across a call into AppKit that
//! could come back here, so every method first decides, then lets go, then acts.

use crate::canvas::{Canvas, Drawn, Frame, now};
use crate::command::Command;
use crate::develop::Developed;
use crate::files::{self, FinderOrder, Trashed};
use crate::gpu::{Content, Gpu, Refined, Scene};
use crate::loader::{Event, Loader, Pic};
use crate::marks::{self, Drawing};
use crate::memory::{self, Remembered};
use crate::menu;
use crate::thumbs::{Job, Thumbs, load_info};
use crate::ui::adjust::{ADJUST_PLACE, Adjust};
use crate::ui::bottom::{self, Bottom};
use crate::ui::browser::Browser;
use crate::ui::crop::Crop;
use crate::ui::history::{HISTORY_PLACE, History};
use crate::ui::motion::{self, MotionButton};
use crate::ui::side::{Left, Right};
use crate::ui::stage::{self, Empty, Help, Hud, PhotoText, Stage, Window};
use crate::ui::studio::Studio as StudioBar;
use crate::ui::tip::Tip;
use crate::ui::top::{Item, Top};
use crate::ui::widgets::ns;
use crate::ui::{self, panel::Slide};
use block2::RcBlock;
use dispatch2::{DispatchQoS, DispatchQueue, DispatchTime, GlobalQueueIdentifier};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_quartz_core::CADisplayLink;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use svif_core::config::{Config, ScrollDevice, StartIn};
use svif_core::edges::{Edge, EdgeMap, Panels};
use svif_core::edit::{Cropper, Edit, Recipe};
use svif_core::geom::{Point, Rect, Size};
use svif_core::history::Past;
use svif_core::info::Info;
use svif_core::info::position;
use svif_core::lang::{fill, tr};
use svif_core::list::{
    Arrangement, FileId, FileList, FoundFile, FoundFolder, Kind, Listing, SortBy, file_name, read_folder,
};
use svif_core::look::Tone;
use svif_core::orientation::Orientation;
use svif_core::pointer::{self, Pointer};
use svif_core::scroll::{self, ScrollEvent, Scroller};
use svif_core::store::{Key, Tier};
use svif_core::viewport::{Mode, Viewport};

mod adjust;
mod batch;
mod browse;
mod edits;
mod history;
mod launch;
mod setup;
pub mod share;
mod studio;

/// How long to wait for the first image before the window appears without it.
const SHOW_PATIENCE: f64 = 0.120;
/// A message the user has to read, unlike a mere counter.
const READ_TIME: f64 = 4.0;
/// Memory kept while hidden.
const HIDDEN_BYTES: u64 = 256 << 20;

thread_local! {
    static APP: OnceCell<&'static App> = const { OnceCell::new() };
    static DELEGATE: OnceCell<Retained<Delegate>> = const { OnceCell::new() };
}

pub fn with<R>(f: impl FnOnce(&'static App) -> R) -> Option<R> {
    APP.with(|a| a.get().copied()).map(f)
}

/// Runs on the main thread soon. Callable from anywhere.
fn on_main(f: impl FnOnce(&'static App) + Send + 'static) {
    DispatchQueue::main().exec_async(move || {
        with(f);
    });
}

fn after(seconds: f64, f: impl FnOnce(&'static App) + Send + 'static) {
    if let Ok(t) = DispatchTime::try_from(Duration::from_secs_f64(seconds)) {
        let _ = DispatchQueue::main().after(t, move || {
            with(f);
        });
    }
}

fn in_background(f: impl FnOnce() + Send + 'static) {
    DispatchQueue::global_queue(GlobalQueueIdentifier::QualityOfService(
        DispatchQoS::UserInitiated,
    ))
    .exec_async(f);
}

pub fn percent(zoom: f64) -> String {
    fill(tr().percent, &[("n", &(zoom * 100.0).round())])
}

struct Shown {
    key: Key,
    picture: Pic,
}

#[derive(Clone, Debug, PartialEq)]
struct Display {
    id: u32,
    frame: Rect,
    scale: f64,
    safe_top: f64,
    /// The image starts here, below the thumbnails that stay in an ordinary window.
    image_top: f64,
}

struct Undo {
    file: Trashed,
    /// Where it was among all files, for files that were opened together.
    index: usize,
    listing: u64,
    /// Changes that were not saved.
    past: Option<Past>,
}

struct Model {
    cfg: Config,
    list: FileList,
    view: Viewport,
    panels: Panels,
    pointer: Pointer,
    scroller: Scroller,
    /// Changes made by the user. They live only here until a copy is saved.
    edits: HashMap<PathBuf, Edit>,
    /// The rectangle being chosen and the image it belongs to.
    crop: Option<(FileId, Cropper)>,
    /// Copies being written.
    saving: Vec<PathBuf>,
    shown: Option<Shown>,
    refined: Option<Refined>,
    refine_at: Option<f64>,
    /// The current image cannot be read.
    failed: bool,

    holding: bool,
    hold_until: Option<f64>,
    stepped_at: f64,
    wheel_at: f64,

    folder: Option<PathBuf>,
    /// All images of the folder by name. `list` has them filtered and sorted.
    all: Vec<FoundFile>,
    around: Around,
    kind: Kind,
    search: String,
    /// The photo chosen last. It becomes current again when the filter lets it back.
    anchor: Option<PathBuf>,
    /// Folders in the browser, before the photos.
    folders: Vec<browse::Folder>,
    folder_ids: HashMap<(PathBuf, Option<std::time::SystemTime>, bool), FileId>,
    /// The marked folder in the browser, otherwise the current photo is marked.
    mark: Option<usize>,
    /// Marked only because there was no photo.
    mark_auto: bool,
    /// The folder was just opened and the user has not marked anything in it.
    mark_pending: bool,
    folder_next: FileId,
    /// Folders the user has been to, so the system does not ask about them.
    entered: HashSet<PathBuf>,
    /// The folder being left for its parent.
    came_from: Option<PathBuf>,
    /// Several files were opened together, the folder does not matter.
    fixed: bool,
    listing: u64,
    listed: bool,
    relist_at: Option<f64>,
    relist_first: f64,
    /// Something changed while the first listing was running.
    relist_pending: bool,
    /// Counts readings of the folder, an older one may end later.
    relists: u64,
    /// The latest reading that was used.
    relisted: u64,
    /// The size of thumbnails before rounding.
    grid_exact: f64,

    display: Option<Display>,
    visible: bool,
    show_by: Option<f64>,
    hud_until: Option<f64>,
    trashing: HashSet<FileId>,
    trashed: Vec<Undo>,
    /// What can be taken back, and what was.
    steps: Vec<history::Step>,
    undone: Vec<PathBuf>,
    /// Steps of photos. `edits` are always their present states.
    history: HashMap<PathBuf, Past>,
    /// Photos with a history in this run. What is on the disk about them is older.
    known: HashSet<PathBuf>,
    /// Changes of files that another program wrote meanwhile.
    outdated: HashMap<PathBuf, Past>,
    closer: history::Closer,
    /// Photos whose changes are not on the disk yet, and when they will be written.
    unwritten: HashSet<PathBuf>,
    write_at: Option<f64>,
    /// What the background is writing, with the number of the writing.
    in_flight: HashMap<PathBuf, u64>,
    /// Counts writings.
    writing: u64,
    history_open: bool,
    /// The folder remembered for the next start.
    last_folder: Option<PathBuf>,
    /// Opened because the right one is not available.
    substitute: Option<PathBuf>,
    /// Copies of all changed photos are being saved.
    batch: Option<batch::Batch>,
    /// The panel with light and colours is open.
    adjusting: bool,
    /// The curve being edited: all channels, red, green, blue.
    channel: usize,
    /// Counts drags of sliders.
    gesture: u64,
    dragging: bool,
    /// The image on screen with its colours and straightening.
    developed: Option<(Key, u64, Developed)>,
    retouched: Option<studio::Retouched>,
    /// Retouching goes on in the background.
    retouching: bool,
    updates: setup::State,
    /// What waits for healing to find its sources.
    healed: Vec<Box<dyn FnOnce(&'static App)>>,
    /// Lines, shapes and texts as they were drawn last.
    drawing: Option<Drawing>,
    /// The brushes are out.
    studio: Option<studio::Studio>,
    tools: studio::Tools,
    /// A huge image is being changed in the background.
    developing: bool,
    /// When the slideshow goes on.
    slide_at: Option<f64>,
    /// Undo was asked for while the file was still on its way to the Trash.
    undo_next: bool,
    infos: HashMap<FileId, Info>,
    reading: HashSet<FileId>,
    /// An ordinary window instead of the full screen.
    windowed: bool,
    /// The window shows folders and thumbnails, not the photo.
    grid: bool,
    /// The same for the next time the window appears.
    want_grid: bool,
    /// Size of thumbnails in the settings file.
    grid_saved: f64,
    /// Pinned panels of the other kind of window.
    other_pins: [bool; 4],
    window_frame: Option<NSRect>,
    zoomed_with_right: bool,
    cursor: Point,
}

struct Ui {
    window: Retained<Window>,
    stage: Retained<Stage>,
    metal: Retained<ui::widgets::Plain>,
    top: Top,
    left: Left,
    right: Right,
    bottom: Bottom,
    hud: Hud,
    text: PhotoText,
    video: Retained<ui::widgets::Plain>,
    motion: MotionButton,
    film: ui::film::FilmBar,
    words: ui::film::Words,
    tip: Tip,
    crop: Crop,
    studio: StudioBar,
    adjust: Adjust,
    history: History,
    browser: Browser,
    empty: Empty,
    help: Help,
    link: Retained<CADisplayLink>,
    timer: Retained<NSTimer>,
}

pub struct App {
    mtm: MainThreadMarker,
    m: RefCell<Model>,
    ui: Ui,
    canvas: Canvas,
    loader: Arc<Loader>,
    thumbs: Arc<Thumbs>,
    dirty: Cell<bool>,
    /// The browser stays where the user scrolled it.
    calm: Cell<bool>,
    idle_frames: Cell<u32>,
    event: Cell<f64>,
    watcher: RefCell<Option<notify::RecommendedWatcher>>,
    settings: PathBuf,
    playing: RefCell<Option<edits::Playing>>,
    /// The video that moves in its thumbnail.
    preview: RefCell<Option<browse::Previewing>>,
    previews: Cell<u64>,
    /// The thumbnail under the mouse.
    hover: Cell<Option<FileId>>,
    /// The loudness of videos changed and is not in the settings yet.
    film_sound_changed: Cell<bool>,
    /// The video file that was started by itself, or is about to be. Once for each coming.
    auto_played: Cell<Option<FileId>>,
    /// The panels were laid out for a video or a sound, which has only the thumbnails.
    film_panels: Cell<bool>,
    /// The video that the menu of tracks was made for.
    track_menu: Cell<u64>,
    /// The panel for choosing files while it is open, and whether it asks for the start folder.
    choosing: RefCell<Option<(bool, Retained<NSOpenPanel>)>>,
    /// The sound that plays because the one before it ended, whatever the setting for videos.
    continued: Cell<Option<FileId>>,
    /// Keeps the display on during the slideshow.
    awake: RefCell<Option<Retained<ProtocolObject<dyn NSObjectProtocol>>>>,
    /// Applications in the menu that is open.
    apps: RefCell<Vec<PathBuf>>,
    /// Kinds of files in the open question about them, videos marked.
    type_boxes: RefCell<Vec<(Retained<NSButton>, setup::Sort)>>,
    /// Requests to copy the image, only the last one counts.
    copies: Cell<u32>,
    /// The last change of the window, and how many movements of the mouse came since then.
    moves: Cell<(f64, u32)>,
    /// Since when the application looks for the cursor by itself, and the next time.
    look: Cell<Option<(f64, f64)>>,
}

/// Folders next to the images.
#[derive(Clone, Debug, Default, PartialEq)]
struct Around {
    up: Option<FoundFolder>,
    inside: Vec<FoundFolder>,
}

impl Around {
    fn new(dir: &Path, name: fn(&Path) -> String) -> Around {
        let up = dir.parent().map(|p| FoundFolder {
            path: p.to_path_buf(),
            name: name(p),
            modified: None,
        });
        Around { up, inside: vec![] }
    }

    /// Runs off the main thread.
    fn read(dir: &Path) -> Around {
        let mut a = Around::new(dir, files::shown_name);
        a.inside = files::subfolders(dir);
        a
    }
}

/// Changes remembered for the files of a folder. Runs off the main thread.
fn remember(memory: Option<PathBuf>, files: Option<&[FoundFile]>) -> Vec<Remembered> {
    match (memory, files) {
        (Some(d), Some(f)) => memory::load(&d, f),
        _ => vec![],
    }
}

/// Everything about a folder. Runs off the main thread.
fn read_all(dir: &Path, file: Option<&Path>) -> std::io::Result<(Listing, Around)> {
    let l = read_folder(dir, &FinderOrder, file)?;
    Ok((l, Around::read(dir)))
}

/// Where thumbnails are kept between starts. Next to the settings when those are elsewhere,
/// so that a test never touches the real ones.
fn thumbnails_path(settings: &Path) -> PathBuf {
    match std::env::var_os("SVIF_CONFIG") {
        Some(_) => settings.with_extension("thumbnails"),
        None => std::env::home_dir()
            .unwrap_or_default()
            .join("Library/Caches/Svif/thumbnails"),
    }
}

fn thumbnail_cache(settings: &Path, cfg: &Config) -> Option<(PathBuf, u64)> {
    let limit = (cfg.thumbnail_cache_gib * (1u64 << 30) as f64) as u64;
    cfg.thumbnail_cache.then(|| (thumbnails_path(settings), limit))
}

/// Where the places of videos are kept. Next to the settings, as they are a kind of them.
fn places_path(settings: &Path) -> PathBuf {
    match std::env::var_os("SVIF_CONFIG") {
        Some(_) => settings.with_extension("places"),
        None => settings.with_file_name("places.txt"),
    }
}

fn settings_path() -> PathBuf {
    match std::env::var_os("SVIF_CONFIG") {
        Some(p) => p.into(),
        None => std::env::home_dir()
            .unwrap_or_default()
            .join("Library/Application Support/Svif/settings.txt"),
    }
}

impl App {
    fn new(mtm: MainThreadMarker, gpu: Arc<Gpu>) -> App {
        let settings = settings_path();
        let cfg = Config::parse(&String::from_utf8_lossy(
            &std::fs::read(&settings).unwrap_or_default(),
        ));
        let loader = Loader::new(gpu.clone(), &cfg, Box::new(|e| on_main(move |a| a.loaded(e))));
        let waiting = Arc::new(AtomicBool::new(false));
        let thumbs = Thumbs::new(move |_| {
            // Many arrive at once, one refresh is enough for all of them.
            if !waiting.swap(true, Ordering::AcqRel) {
                let w = waiting.clone();
                on_main(move |a| {
                    w.store(false, Ordering::Release);
                    a.thumbs_ready();
                });
            }
        });
        thumbs.set_cache(thumbnail_cache(&settings, &cfg));

        let canvas = Canvas::new(gpu);
        let (window, stage) = stage::window(mtm);
        let metal = stage::metal_view(mtm, &canvas.layer);
        let ui = {
            let link = unsafe { stage.displayLinkWithTarget_selector(&stage, sel!(svifFrame:)) };
            link.setPaused(true);
            unsafe { link.addToRunLoop_forMode(&NSRunLoop::mainRunLoop(), NSRunLoopCommonModes) };
            let tick = RcBlock::new(|_: NonNull<NSTimer>| {
                with(|a| a.tick());
            });
            let timer = unsafe { NSTimer::timerWithTimeInterval_repeats_block(1e9, true, &tick) };
            unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };
            Ui {
                top: Top::new(mtm),
                left: Left::new(mtm),
                right: Right::new(mtm),
                bottom: Bottom::new(mtm),
                hud: Hud::new(mtm),
                text: PhotoText::new(mtm),
                video: {
                    let v = ui::widgets::Plain::new(mtm, ui::rect(0.0, 0.0, 10.0, 10.0));
                    v.setWantsLayer(true);
                    v.setHidden(true);
                    v
                },
                motion: MotionButton::new(mtm),
                film: ui::film::FilmBar::new(mtm),
                words: ui::film::Words::new(mtm),
                tip: Tip::new(mtm),
                crop: Crop::new(mtm),
                studio: StudioBar::new(mtm),
                adjust: Adjust::new(mtm),
                history: History::new(mtm),
                browser: Browser::new(mtm),
                empty: Empty::new(mtm),
                help: Help::new(mtm),
                window,
                stage,
                metal,
                link,
                timer,
            }
        };
        let views: [&NSView; 23] = [
            &ui.metal,
            &ui.video,
            &ui.words.view,
            &ui.text.view,
            &ui.motion.view,
            &ui.film.view,
            &ui.crop.view,
            &ui.studio.view,
            &ui.studio.field,
            &ui.adjust.lines,
            &ui.browser.view,
            ui.hud.view(),
            &ui.empty.view,
            &ui.top.slide.view,
            &ui.left.slide.view,
            &ui.right.slide.view,
            &ui.bottom.slide.view,
            &ui.adjust.slide.view,
            &ui.history.slide.view,
            &ui.crop.bar.view,
            &ui.studio.bar.view,
            &ui.help.view,
            &ui.tip.island.view,
        ];
        for v in views {
            ui.stage.addSubview(v);
        }
        let m = Model {
            view: Viewport::new(&cfg),
            list: FileList::default(),
            panels: Panels::default(),
            pointer: Pointer::default(),
            scroller: Scroller::default(),
            edits: HashMap::new(),
            crop: None,
            saving: vec![],
            shown: None,
            refined: None,
            refine_at: None,
            failed: false,
            holding: false,
            hold_until: None,
            stepped_at: 0.0,
            wheel_at: 0.0,
            folder: None,
            all: vec![],
            around: Around::default(),
            kind: Kind::All,
            search: String::new(),
            anchor: None,
            folders: vec![],
            folder_ids: HashMap::new(),
            mark: None,
            mark_auto: false,
            mark_pending: false,
            folder_next: 0,
            entered: HashSet::new(),
            came_from: None,
            fixed: false,
            listing: 0,
            listed: false,
            relist_at: None,
            relist_first: 0.0,
            relist_pending: false,
            relists: 0,
            relisted: 0,
            grid_exact: cfg.grid_size,
            display: None,
            visible: false,
            show_by: None,
            hud_until: None,
            trashing: HashSet::new(),
            trashed: vec![],
            steps: vec![],
            undone: vec![],
            history: HashMap::new(),
            known: HashSet::new(),
            outdated: HashMap::new(),
            closer: history::Closer::default(),
            unwritten: HashSet::new(),
            write_at: None,
            in_flight: HashMap::new(),
            writing: 0,
            history_open: false,
            last_folder: None,
            substitute: None,
            batch: None,
            adjusting: false,
            channel: 0,
            gesture: 0,
            dragging: false,
            developed: None,
            retouched: None,
            retouching: false,
            updates: Default::default(),
            healed: vec![],
            drawing: None,
            studio: None,
            tools: Default::default(),
            developing: false,
            slide_at: None,
            undo_next: false,
            infos: HashMap::new(),
            reading: HashSet::new(),
            windowed: false,
            grid: false,
            want_grid: true,
            grid_saved: cfg.grid_size,
            other_pins: [true, false, false, false],
            window_frame: None,
            zoomed_with_right: false,
            cursor: Point::default(),
            cfg,
        };
        let a = App {
            mtm,
            m: RefCell::new(m),
            ui,
            canvas,
            loader,
            thumbs,
            dirty: Cell::new(false),
            calm: Cell::new(false),
            idle_frames: Cell::new(0),
            event: Cell::new(0.0),
            watcher: RefCell::new(None),
            settings,
            playing: RefCell::new(None),
            preview: RefCell::new(None),
            previews: Cell::new(0),
            hover: Cell::new(None),
            film_sound_changed: Cell::new(false),
            auto_played: Cell::new(None),
            film_panels: Cell::new(false),
            track_menu: Cell::new(0),
            choosing: RefCell::new(None),
            continued: Cell::new(None),
            awake: RefCell::new(None),
            apps: RefCell::new(vec![]),
            type_boxes: RefCell::new(vec![]),
            copies: Cell::new(0),
            moves: Cell::new((0.0, 0)),
            look: Cell::new(None),
        };
        a.apply_blur();
        a
    }

    fn cfg<T>(&self, f: impl FnOnce(&Config) -> T) -> T {
        f(&self.m.borrow().cfg)
    }

    // ---- Opening ----------------------------------------------------------------------

    /// From Finder, by dropping or from the menu. A photo is there to be seen, so thumbnails
    /// give way to the full screen.
    pub fn open(&'static self, paths: Vec<PathBuf>) {
        self.stop_slides();
        // Nothing of it may be hidden by a filter chosen earlier.
        {
            let mut m = self.m.borrow_mut();
            if m.kind != Kind::Supported {
                m.kind = Kind::All;
            }
        }
        let photo = paths.first().is_some_and(|p| !p.is_dir());
        self.open_here(paths, false);
        if photo && self.m.borrow().grid {
            if self.m.borrow().visible {
                self.toggle_window();
            } else {
                // The browser was only on its way.
                self.set_windowed(false);
                self.sync_browser();
            }
        }
    }

    /// `folder` when it is known to be one, the disk is then asked only in the background.
    fn open_here(&'static self, paths: Vec<PathBuf>, folder: bool) {
        let Some(first) = paths.first() else { return };
        // Several folders have no photos to show together.
        if paths.len() > 1 && !folder && paths.iter().all(|p| p.is_dir()) {
            return self.open_here(vec![first.clone()], false);
        }
        // Reading the folder would make macOS ask, and the user wants to see this one file.
        let alone = !folder && paths.len() == 1 && files::is_app_data(first) && !first.is_dir();
        // A text being typed still belongs to the photo on screen.
        self.end_studio();
        self.attach_display();
        let generation = {
            let mut m = self.m.borrow_mut();
            m.listing += 1;
            m.closer.leave();
            m.listed = false;
            m.relist_at = None;
            m.relist_pending = false;
            m.undo_next = false;
            m.infos.clear();
            m.reading.clear();
            m.failed = false;
            m.fixed = paths.len() > 1 || alone;
            m.search.clear();
            m.mark = None;
            m.anchor = None;
            m.folders.clear();
            m.mark_pending = false;
            // Their pictures may be out of date.
            m.folder_ids.clear();
            m.around = Around::default();
            m.came_from = None;
            m.holding = false;
            m.hold_until = None;
            m.listing
        };
        *self.watcher.borrow_mut() = None;
        if !self.m.borrow().visible {
            // A slow image must not be preceded by the one from last time.
            {
                let mut m = self.m.borrow_mut();
                m.shown = None;
                m.refined = None;
            }
            self.loader.set_shown(None);
        }
        self.loader.resume();
        {
            let first = if folder {
                first.clone()
            } else {
                files::normalize(first)
            };
            let (dir, file) = if folder {
                (first, None)
            } else if first.is_dir() {
                let parent = first.parent().filter(|_| paths.len() > 1);
                let dir = match parent {
                    // Only photos count when more is opened together.
                    Some(p) => p.to_path_buf(),
                    None => std::fs::canonicalize(&first).unwrap_or(first),
                };
                (dir, None)
            } else {
                (
                    first.parent().unwrap_or(Path::new("/")).to_path_buf(),
                    Some(first),
                )
            };
            let first: Vec<FoundFile> = file.iter().map(|f| found(f)).collect();
            let remembered = self.memory().map(|d| memory::load_exact(&d, &first));
            {
                let mut m = self.m.borrow_mut();
                m.around = Around::new(&dir, file_name);
                m.folder = Some(dir.clone());
                m.list.reset(vec![], 0);
                let opened = file.is_some().then_some(0);
                m.adopt_all(first, opened);
                m.adopt_remembered(remembered.unwrap_or_default());
            }
            // The image itself does not wait for the listing, which may ask for permission.
            self.files_changed();
            if paths.len() > 1 || alone {
                self.read_chosen(generation, paths);
            } else {
                self.read_listing(generation, dir, file, folder);
            }
        }
        self.sync_arrangement();
        let dir = {
            let m = self.m.borrow();
            m.folder.clone().filter(|_| m.grid)
        };
        if let Some(d) = dir {
            self.tree().reveal(&d);
        }
        self.appear();
    }

    /// Photos opened together. The first one is already on its way to the screen.
    fn read_chosen(&self, generation: u64, paths: Vec<PathBuf>) {
        let memory = self.memory();
        in_background(move || {
            let all = paths.iter().map(|p| files::normalize(p)).filter(|p| !p.is_dir());
            // One file chosen twice is one file: two of a kind would get the same number.
            let mut once = HashSet::new();
            let all = all.filter(|p| once.insert(p.clone()));
            let mut files: Vec<FoundFile> = all.map(|p| found(&p)).collect();
            // Some of them may have been renamed since they were changed.
            let remembered = remember(memory, Some(&files));
            on_main(move |a| {
                let opened;
                {
                    let mut m = a.m.borrow_mut();
                    let first = files.first().map(|f| f.path.clone());
                    // Thrown away since then.
                    let gone = |f: &FoundFile| {
                        let mut all = m.trashed.iter().filter(|u| u.listing == generation);
                        all.any(|u| u.file.original == f.path)
                    };
                    files.retain(|f| !gone(f));
                    opened = files
                        .first()
                        .is_some_and(|f| Some(&f.path) == first.as_ref())
                        .then_some(0);
                    if m.listing == generation
                        && let Some(f) = files.first()
                    {
                        m.folder = f.path.parent().map(Path::to_path_buf);
                        // Everything chosen has to be seen, sounds among photos too.
                        m.kind = Kind::All;
                    }
                }
                a.listed(generation, Ok(Listing { files, opened }), None, remembered);
            });
        });
    }

    /// `resolve` when the folder may be a link to another one.
    fn read_listing(&self, generation: u64, dir: PathBuf, file: Option<PathBuf>, resolve: bool) {
        let memory = self.memory();
        in_background(move || {
            let real = std::fs::canonicalize(&dir).ok().filter(|r| resolve && *r != dir);
            let dir = match real {
                Some(real) => {
                    let to = real.clone();
                    on_main(move |a| {
                        let mut m = a.m.borrow_mut();
                        if m.listing == generation {
                            m.around = Around::new(&to, file_name);
                            // Chosen in place of the last folder, under its other name.
                            if m.substitute.is_some() && m.substitute == m.folder {
                                m.substitute = Some(to.clone());
                            }
                            m.folder = Some(to);
                        }
                    });
                    real
                }
                None => dir,
            };
            // Watching starts first, otherwise a change during the listing would be missed.
            let w = watch_folder(&dir);
            let l = read_folder(&dir, &FinderOrder, file.as_deref());
            let w = w.filter(|_| l.is_ok());
            let ok = l.is_ok();
            let remembered = remember(memory, l.as_ref().ok().map(|l| &l.files[..]));
            on_main(move |a| a.listed(generation, l, w, remembered));
            if ok {
                // Photos do not wait for this, a slow disk may need a while.
                let around = Around::read(&dir);
                on_main(move |a| a.found_around(generation, around));
            }
        });
    }

    fn listed(
        &'static self,
        generation: u64,
        l: std::io::Result<Listing>,
        w: Option<notify::RecommendedWatcher>,
        remembered: Vec<Remembered>,
    ) {
        // The user may have left in the meantime. Then only the list is kept.
        let (wanted, again) = {
            let mut m = self.m.borrow_mut();
            if m.listing != generation {
                return;
            }
            m.listed = true;
            (
                m.visible || m.show_by.is_some(),
                std::mem::take(&mut m.relist_pending),
            )
        };
        *self.watcher.borrow_mut() = w;
        match l {
            Ok(l) => {
                let before = self.edit_here();
                {
                    let mut m = self.m.borrow_mut();
                    if let Some(d) = m.folder.clone() {
                        m.entered.insert(d);
                    }
                    m.adopt_all(l.files, l.opened);
                    m.adopt_remembered(remembered);
                    m.mark_pending = m.grid && l.opened.is_none();
                }
                self.remember_folder();
                self.sync_arrangement();
                self.files_changed();
                self.place_if_changed(before);
                if wanted {
                    self.appear();
                }
                if again {
                    self.relist();
                }
            }
            Err(e) if wanted => {
                self.show_window();
                self.sync_empty();
                // It would say that it is loading.
                self.refresh_grid();
                self.folder_error(&e);
            }
            Err(_) => {}
        }
    }

    fn found_around(&'static self, generation: u64, around: Around) {
        {
            let mut m = self.m.borrow_mut();
            if m.listing != generation {
                return;
            }
            m.around = around;
            m.arrange();
            if std::mem::take(&mut m.mark_pending) {
                m.mark_first();
            }
        }
        if self.m.borrow().grid {
            self.refresh_grid();
            self.refresh_position(true);
        }
    }

    fn folder_error(&'static self, e: &std::io::Error) {
        match e.kind() {
            std::io::ErrorKind::PermissionDenied => self.message(tr().no_access, true),
            std::io::ErrorKind::NotFound => self.message(tr().folder_gone, false),
            _ => self.message(tr().folder_unreadable, false),
        }
    }

    /// Something happened in the folder. Waits for quiet, but not forever.
    fn folder_event(&'static self) {
        let t = now();
        {
            let mut m = self.m.borrow_mut();
            if m.relist_at.is_none() {
                m.relist_first = t;
            }
            m.relist_at = Some((t + 0.15).min(m.relist_first + 0.5));
        }
        self.arm();
    }

    fn relist(&'static self) {
        let (generation, dir) = {
            let mut m = self.m.borrow_mut();
            m.relist_at = None;
            if m.fixed {
                return;
            }
            if !m.listed {
                m.relist_pending = true;
                return;
            }
            let Some(d) = m.folder.clone() else { return };
            (m.listing, d)
        };
        // Missing when the folder was not accessible at first.
        let unwatched = self.watcher.borrow().is_none();
        let memory = self.memory();
        let turn = {
            let mut m = self.m.borrow_mut();
            m.relists += 1;
            m.relists
        };
        in_background(move || {
            let w = if unwatched { watch_folder(&dir) } else { None };
            let l = read_all(&dir, None);
            let remembered = remember(memory, l.as_ref().ok().map(|l| &l.0.files[..]));
            on_main(move |a| {
                // A later reading knows more, whichever ends first.
                let latest = {
                    let mut m = a.m.borrow_mut();
                    let latest = m.relisted < turn;
                    m.relisted = m.relisted.max(turn);
                    latest
                };
                if a.m.borrow().listing == generation && latest {
                    if l.is_ok() && w.is_some() {
                        *a.watcher.borrow_mut() = w;
                    }
                    a.relisted(l, remembered);
                }
            });
        });
    }

    fn relisted(&'static self, l: std::io::Result<(Listing, Around)>, remembered: Vec<Remembered>) {
        let (mut l, around) = match l {
            Ok(l) => l,
            // The images already loaded stay, so there is something to look at.
            Err(e) => return self.folder_error(&e),
        };
        let before = self.edit_here();
        {
            let mut m = self.m.borrow_mut();
            m.keep_unusual(&mut l.files);
            if m.all == l.files && m.around == around {
                // An original on another disk may have been removed since the last look.
                m.closer.look_for_arrivals();
                drop(m);
                return self.check_files();
            }
            m.all = l.files;
            m.around = around;
            m.arrange();
            m.adopt_remembered(remembered);
        }
        // The browser does not scroll back to the marked photo because of a change elsewhere.
        let same = self.edit_here().map(|e| e.0) == before.as_ref().map(|b| b.0);
        self.calm.set(same);
        self.files_changed();
        self.calm.set(false);
        self.place_if_changed(before);
    }

    /// The photo on screen and its changes.
    fn edit_here(&self) -> Option<(FileId, Edit)> {
        let m = self.m.borrow();
        m.list.current().map(|c| (c.id, m.edit(c.id)))
    }

    /// Its remembered changes were found only after it was shown.
    fn place_if_changed(&'static self, before: Option<(FileId, Edit)>) {
        let now = self.edit_here();
        if now != before && now.map(|n| n.0) == before.map(|b| b.0) {
            self.place_again();
        }
    }

    /// Hands a new list to everybody.
    fn files_changed(&'static self) {
        let (files, index, dir, holding) = {
            let m = self.m.borrow();
            let f: Vec<_> = m
                .list
                .entries()
                .iter()
                .map(|e| (e.id, e.file.path.clone()))
                .collect();
            (f, m.list.index(), m.list.direction(), m.holding)
        };
        self.loader.set_files(files, index, dir, holding);
        self.check_crop();
        self.refresh_strip();
        self.show_current(0.0);
        self.request_thumbs();
        self.m.borrow_mut().closer.look_for_arrivals();
        self.look_closer();
    }

    // ---- Window -------------------------------------------------------------------------

    /// Shows the window once there is something in it, or after a moment without it.
    fn appear(&'static self) {
        {
            let mut m = self.m.borrow_mut();
            if m.visible {
                drop(m);
                self.ui.window.deminiaturize(None);
                return self.sync_empty();
            }
            let ready = m
                .shown
                .as_ref()
                .is_some_and(|s| m.list.current().is_some_and(|c| c.id == s.key.0))
                || (m.list.is_empty() && m.listed);
            if !ready {
                if m.show_by.is_none() {
                    m.show_by = Some(now() + SHOW_PATIENCE);
                }
                drop(m);
                return self.arm();
            }
        }
        self.show_window();
    }

    /// The display with the mouse.
    fn attach_display(&self) {
        if self.m.borrow().visible {
            return;
        }
        let at = NSEvent::mouseLocation();
        let all = NSScreen::screens(self.mtm);
        #[cfg(feature = "selftest")]
        if let Some(s) = crate::selftest::screen().and_then(|i| all.iter().nth(i)) {
            return self.use_screen(&s);
        }
        let here = all
            .iter()
            .find(|s| ui::from_ns(s.frame()).contains(ui::point(at)));
        if let Some(s) = here.or_else(|| NSScreen::mainScreen(self.mtm)) {
            self.use_screen(&s);
        }
    }

    fn use_screen(&self, s: &NSScreen) {
        if self.m.borrow().windowed {
            return self.layout_window();
        }
        let frames: Vec<Rect> = NSScreen::screens(self.mtm)
            .iter()
            .map(|s| ui::from_ns(s.frame()))
            .collect();
        let d = Display {
            id: s.CGDirectDisplayID(),
            frame: ui::from_ns(s.frame()),
            scale: s.backingScaleFactor(),
            safe_top: s.safeAreaInsets().top,
            image_top: 0.0,
        };
        let index = frames.iter().position(|f| *f == d.frame).unwrap_or(0);
        self.ui.window.setFrame_display(s.frame(), false);
        self.arrange(d, EdgeMap::new(&frames, index));
    }

    /// The content of an ordinary window. Thumbnails stay above the image, not over it.
    fn layout_window(&self) {
        let Some(s) = self.ui.window.screen().or_else(|| NSScreen::mainScreen(self.mtm)) else {
            return;
        };
        let frame = ui::from_ns(self.ui.stage.frame());
        let strip = {
            let m = self.m.borrow();
            m.panels.is_pinned(Edge::Top) && !m.list.is_empty() && m.is_free()
        };
        let d = Display {
            id: s.CGDirectDisplayID(),
            frame,
            scale: self.ui.window.backingScaleFactor(),
            safe_top: 0.0,
            image_top: if strip {
                ui::top::HEIGHT + 2.0 * ui::GAP
            } else {
                0.0
            },
        };
        self.arrange(d, EdgeMap::window(Size::new(frame.w, frame.h)));
    }

    pub fn window_resized(&'static self) {
        let before = {
            // Also called from inside of our own changes of the window, which end with a layout.
            let Ok(m) = self.m.try_borrow() else { return };
            if !m.windowed || !m.visible {
                return;
            }
            m.display.clone()
        };
        self.layout_window();
        if !self.ui.stage.inLiveResize() {
            self.prepare_for_size();
        }
        if self.m.borrow().display != before {
            self.view_changed(0.0);
        }
    }

    /// Previews are made for the size of the screen.
    fn prepare_for_size(&self) {
        let s = self.m.borrow().view.screen();
        self.loader.set_screen(s);
    }

    fn toggle_window(&'static self) {
        if !self.m.borrow().visible {
            return;
        }
        self.cancel_input();
        self.end_crop();
        self.end_studio();
        let on = !self.m.borrow().windowed;
        self.set_windowed(on);
        self.ui.window.makeKeyAndOrderFront(None);
        self.sync_browser();
    }

    fn set_windowed(&'static self, on: bool) {
        let w = &self.ui.window;
        let screen = w.screen().or_else(|| NSScreen::mainScreen(self.mtm));
        let Some(screen) = screen else { return };
        if !on {
            self.m.borrow_mut().window_frame = Some(w.frame());
        }
        let frame = {
            let mut m = self.m.borrow_mut();
            let m = &mut *m;
            m.windowed = on;
            m.grid = on && m.want_grid;
            m.panels.swap_pinned(&mut m.other_pins);
            m.display = None;
            m.window_frame
        };
        let visible = self.m.borrow().visible;
        self.set_bars(visible);
        stage::set_framed(w, &self.ui.stage, on);
        if on {
            let s = ui::from_ns(screen.frame());
            // The same place as last time, unless it was on another display.
            let frame = frame
                .filter(|f| {
                    let f = ui::from_ns(*f);
                    s.contains(Point::new(f.x + f.w / 2.0, f.y + f.h / 2.0))
                })
                .unwrap_or(ui::rect(
                    (s.x + s.w * 0.1).round(),
                    (s.y + s.h * 0.1).round(),
                    (s.w * 0.8).round(),
                    (s.h * 0.8).round(),
                ));
            w.setFrame_display(frame, false);
        }
        self.use_screen(&screen);
        self.refresh_text();
        self.look_for_mouse();
    }

    /// The menu bar and the Dock are only in the way of the full screen.
    fn set_bars(&self, visible: bool) {
        let hide = visible && !self.m.borrow().windowed;
        NSApplication::sharedApplication(self.mtm).setPresentationOptions(if hide {
            NSApplicationPresentationOptions::HideDock | NSApplicationPresentationOptions::HideMenuBar
        } else {
            NSApplicationPresentationOptions::empty()
        });
    }

    fn arrange(&self, d: Display, map: EdgeMap) {
        let size = NSSize::new(d.frame.w, d.frame.h);
        let area = Size::new(d.frame.w, (d.frame.h - d.image_top).max(1.0));
        let pixels = Size::new((area.w * d.scale).round(), (area.h * d.scale).round());
        {
            let mut m = self.m.borrow_mut();
            m.panels.map = map;
            // The system reports a change every time the menu bar is hidden.
            if m.display.as_ref() == Some(&d) {
                return;
            }
            m.display = Some(d.clone());
            m.view.set_screen(pixels);
            m.refined = None;
            let m = &mut *m;
            m.panels.entered(now(), &m.cfg);
        }
        if !self.ui.stage.inLiveResize() {
            self.loader.set_screen(pixels);
        }
        self.canvas.resize(pixels, d.scale);
        self.ui.metal.setFrame(ui::rect(0.0, d.image_top, area.w, area.h));
        self.ui.top.layout(size, d.safe_top);
        self.ui.left.layout(size);
        self.ui.right.layout(size);
        self.ui.bottom.layout(size);
        self.ui.empty.layout(size);
        self.ui.crop.layout(size);
        self.ui.studio.layout(size);
        self.place_adjust();
        self.place_history();
        self.ui.browser.layout(size);
        self.ui.help.layout(size);
        self.ui.hud.place(size, self.ui.bottom.slide.open.get());
        self.place_over_photo();
    }

    fn show_window(&'static self) {
        {
            let mut m = self.m.borrow_mut();
            m.show_by = None;
            if std::mem::replace(&mut m.visible, true) {
                return;
            }
            let m = &mut *m;
            m.panels.entered(now(), &m.cfg);
        }
        self.sync_empty();
        self.draw(0.0);
        self.sync_autoplay();
        #[cfg(feature = "selftest")]
        if crate::selftest::hidden() {
            // Under the desktop picture. Nobody sees it and nothing loses the focus.
            self.ui.window.setLevel(-2_147_483_000);
            self.ui.window.orderFrontRegardless();
            self.sync_panels();
            return self.touch();
        }
        let app = NSApplication::sharedApplication(self.mtm);
        self.set_bars(true);
        self.ui.window.makeKeyAndOrderFront(None);
        self.ui.window.makeFirstResponder(Some(&self.ui.stage));
        app.activate();
        if !app.isActive() {
            #[allow(deprecated)]
            app.activateIgnoringOtherApps(true);
        }
        self.sync_panels();
        self.touch();
        self.look_for_mouse();
    }

    pub fn leave(&'static self) {
        if !self.m.borrow().visible {
            return;
        }
        self.cancel_input();
        self.end_crop();
        self.end_studio();
        self.end_adjust();
        self.stop_slides();
        self.stop_video();
        {
            let mut m = self.m.borrow_mut();
            m.developed = None;
            m.retouched = None;
            m.drawing = None;
            if m.windowed {
                // Its thumbnails stay for the next time, the full screen starts clean.
                m.panels.close_hot();
                m.other_pins = [false; 4];
            } else {
                m.panels.close_all();
            }
            m.visible = false;
            m.hud_until = None;
            // A video that is there the next time has come on screen anew.
            self.auto_played.set(None);
            m.refine_at = None;
            m.refined = None;
            if !m.view.locked() {
                m.view.fit();
            }
        }
        self.ui.help.view.setHidden(true);
        self.ui.hud.hide(false);
        self.sync_panels();
        // Black, so that the next image is not preceded by a flash of this one.
        self.present(Frame {
            scene: None,
            refine: None,
            develop: None,
            event: 0.0,
        });
        self.loader.pause(HIDDEN_BYTES);
        self.set_bars(false);
        after(0.05, |a| {
            if a.m.borrow().visible {
                return;
            }
            a.ui.window.orderOut(None);
            // The next image opens over the whole display again.
            if a.m.borrow().windowed {
                a.set_windowed(false);
                a.ui.browser.view.setHidden(true);
            }
            let app = NSApplication::sharedApplication(a.mtm);
            // Without a bundle there is no icon to come back with.
            if NSBundle::mainBundle().bundleIdentifier().is_none() && cfg!(not(feature = "selftest")) {
                app.terminate(None);
            } else {
                app.hide(None);
            }
        });
    }

    /// Back to the last image, or to the empty state.
    pub fn come_back(&'static self) {
        if self.m.borrow().visible {
            return self.ui.window.deminiaturize(None);
        }
        if self.m.borrow().show_by.is_some() {
            return;
        }
        self.attach_display();
        self.loader.resume();
        if self.m.borrow().list.is_empty() {
            if self.start_in_browser() {
                return;
            }
            self.m.borrow_mut().listed = true;
        } else {
            self.show_current(0.0);
        }
        self.appear();
        self.relist();
    }

    fn screens_changed(&'static self) {
        let Some(id) = self.m.borrow().display.as_ref().map(|d| d.id) else {
            return;
        };
        let screens = NSScreen::screens(self.mtm);
        let s = screens
            .iter()
            .find(|s| s.CGDirectDisplayID() == id)
            .or_else(|| NSScreen::mainScreen(self.mtm));
        let before = self.m.borrow().display.clone();
        if let Some(s) = s {
            self.use_screen(&s);
        }
        if self.m.borrow().display != before && self.m.borrow().visible {
            self.view_changed(0.0);
        }
    }

    /// The press or hold goes on in another application and would never end here.
    fn cancel_input(&'static self) {
        let end = {
            let mut m = self.m.borrow_mut();
            m.panels.close_hot();
            m.zoomed_with_right = false;
            m.pointer.cancel()
        };
        self.end_holding();
        self.act(end, 0.0);
        self.sync_panels();
    }

    // ---- Showing the current image --------------------------------------------------------

    /// Puts the best available version of the current image on screen.
    fn show_current(&'static self, event: f64) {
        // The video of a file that is gone or no longer the current one.
        let current = self.m.borrow().list.current().map(|c| c.id);
        self.stop_video_of_other(current);
        let Some(id) = current else {
            self.m.borrow_mut().shown = None;
            self.loader.set_shown(None);
            self.sync_autoplay();
            return self.sync_empty();
        };
        let best = self.loader.best(id);
        let broken = best.is_none() && self.loader.is_broken(id);
        let key = best.as_ref().map(|b| b.0);
        let (mut other, mut misfit) = (true, false);
        let changed = {
            let mut m = self.m.borrow_mut();
            let m = &mut *m;
            m.failed = broken;
            match best {
                Some((key, _)) if m.shown.as_ref().is_some_and(|s| s.key == key) => false,
                Some((key, picture)) => {
                    let new = m.shown.as_ref().is_none_or(|s| s.key.0 != id);
                    if new {
                        let image = picture.orientation.apply(picture.stored);
                        let mut edit = m.edit(id);
                        if !edit.suits(image) {
                            // Another program replaced the file. The changes wait.
                            edit = Edit::default();
                            if let Some(p) = m.list.current().map(|c| c.file.path.clone()) {
                                m.set_aside(&p);
                                misfit = true;
                            }
                        }
                        m.view.set_image(edit.result(image));
                    }
                    m.refined = None;
                    m.shown = Some(Shown { key, picture });
                    other = new;
                    true
                }
                // The previous image stays until this one is ready, unless it never will be.
                None if broken => m.shown.take().is_some(),
                None => false,
            }
        };
        if changed {
            self.loader.set_shown(key);
            if other {
                self.view_changed(event);
            } else {
                // Only a better version, a video over it goes on.
                self.picture_changed(event);
            }
        }
        if broken {
            let big = self.loader.is_too_big(id);
            self.message(if big { tr().too_big } else { tr().unreadable }, false);
        }
        self.sync_empty();
        if self.m.borrow().show_by.is_some() {
            self.appear();
        }
        if misfit {
            self.message(tr().edits_misfit, false);
        } else if changed && other {
            self.tell_outdated();
        }
        // The panels of photos go away for a video and come back after it.
        let film = self.m.borrow().film_current();
        if self.film_panels.replace(film) != film {
            self.sync_panels();
        }
        self.sync_autoplay();
    }

    fn loaded(&'static self, e: Event) {
        let current = self.m.borrow().list.current().map(|c| c.id);
        let id = match e {
            Event::Ready(k) | Event::Failed(k) | Event::TooBig(k) => k.0,
            Event::Blocked(id) => id,
        };
        if current != Some(id) {
            return;
        }
        match e {
            Event::Ready(_) => self.show_current(0.0),
            Event::Failed((_, Tier::Full)) => self.show_current(0.0),
            Event::TooBig((_, Tier::Full)) => self.show_current(0.0),
            // A preview is better than nothing.
            Event::Blocked(_) if self.loader.best(id).is_none() => {
                {
                    let mut m = self.m.borrow_mut();
                    m.shown = None;
                    m.refined = None;
                }
                self.loader.set_shown(None);
                self.draw(0.0);
            }
            _ => {}
        }
    }

    /// The image or its placement changed because of one event: draw now.
    fn view_changed(&'static self, event: f64) {
        self.move_video();
        self.picture_changed(event);
    }

    /// The same image in the same place, only its pixels are different.
    fn picture_changed(&'static self, event: f64) {
        self.draw_crop();
        self.draw_studio();
        self.draw(event);
        self.touch();
        self.sync_bottom();
        self.sync_cursor();
    }

    /// It changes continuously: draw with the next refresh of the display.
    fn view_moving(&'static self, event: f64) {
        self.move_video();
        self.draw_crop();
        self.draw_studio();
        self.event.set(event);
        self.schedule();
        self.touch();
        self.sync_bottom();
    }

    /// Full quality comes once the view has settled.
    fn touch(&'static self) {
        {
            let mut m = self.m.borrow_mut();
            m.refine_at = m.visible.then(|| now() + m.cfg.refine_delay);
        }
        self.arm();
    }

    fn schedule(&self) {
        self.dirty.set(true);
        self.idle_frames.set(0);
        self.ui.link.setPaused(false);
    }

    pub fn frame_due(&'static self) {
        if self.dirty.get() {
            self.draw(self.event.replace(0.0));
        } else {
            self.idle_frames.set(self.idle_frames.get() + 1);
            if self.idle_frames.get() > 30 {
                self.ui.link.setPaused(true);
            }
        }
    }

    fn draw(&'static self, event: f64) {
        if self.m.borrow().grid {
            // The photo is covered. It is drawn again when it comes back.
            return self.dirty.set(false);
        }
        if self.canvas.is_busy() {
            self.event.set(event);
            return self.schedule();
        }
        self.dirty.set(false);
        self.draw_frame(event, false);
    }

    fn draw_frame(&self, event: f64, refine: bool) {
        let (scene_parts, refined, develop) = {
            let mut m = self.m.borrow_mut();
            let moving = m.refine_at.is_some_and(|t| t > now()) && !refine;
            let refined = m.refined.take();
            let m = &mut *m;
            let old = m.developed.take();
            let (mut develop, mut kept) = (None, None);
            let mut developing = m.developing;
            let hidden = m.hidden_mark();
            let now = m.shown.take();
            let parts = now.as_ref().map(|s| {
                let edit = m.edit(s.key.0);
                let (mut picture, base) = self.retouched(s, &edit, &mut m.retouched, &mut m.retouching);
                if let Some(r) = edit.recipe(picture.orientation) {
                    match old {
                        Some((k, b, d)) if k == s.key && b == base && d.recipe == r => {
                            picture = d.picture.clone();
                            kept = Some((k, b, d));
                        }
                        old if matches!(picture.content, Content::Huge { .. }) => {
                            if !std::mem::replace(&mut developing, true) {
                                self.develop_huge(s.key, base, picture.clone(), r);
                            }
                            // The previous version stays until this one is ready.
                            if let Some((k, b, d)) = old.filter(|o| o.0.0 == s.key.0) {
                                picture = d.picture.clone();
                                kept = Some((k, b, d));
                            }
                        }
                        old => develop = Some((s.key, base, r, old.map(|o| o.2))),
                    }
                }
                let shown = m.view.draw_rect();
                let image = s.picture.orientation.apply(s.picture.stored);
                let marks = edit.marks.iter().enumerate();
                let marks = marks.filter(|(i, _)| Some(*i) != hidden).map(|(_, k)| k.clone());
                let marks: Vec<_> = marks.collect();
                m.drawing = if marks.is_empty() {
                    None
                } else {
                    let place = edit.placement(s.picture.stored, s.picture.orientation);
                    Drawing::new(
                        &self.canvas.gpu,
                        m.drawing.take(),
                        marks,
                        (place, edit.result(image)),
                        (shown, m.view.screen()),
                        moving,
                    )
                };
                let over = m.drawing.as_ref().map(|d| (d.texture.clone(), d.area(shown)));
                (
                    picture,
                    edit.whole(shown, image),
                    edit.orient(s.picture.orientation),
                    shown,
                    m.cfg.pixel_zoom,
                    moving,
                    edit.canvas.map(marks::light),
                    over,
                )
            });
            m.shown = now;
            (m.developed, m.developing) = (kept, developing);
            (parts, refined, develop)
        };
        let scene = scene_parts
            .as_ref()
            .map(|(p, image, o, clip, z, moving, canvas, over)| Scene {
                picture: p,
                image: *image,
                clip: *clip,
                orientation: *o,
                refined: refined.as_ref(),
                pixel_zoom: *z,
                moving: *moving,
                canvas: *canvas,
                over: over.as_ref().map(|(t, r)| (t, *r)),
            });
        let wish = scene_parts.as_ref().filter(|_| refine).map(|p| (p.1, p.2));
        let key = develop.as_ref().map(|d| (d.0, d.1));
        let new = self.present(Frame {
            scene,
            refine: wish,
            develop: develop.map(|d| (d.2, d.3)),
            event,
        });
        let mut m = self.m.borrow_mut();
        m.refined = new.refined.or(refined);
        if let Some(((k, b), mut d)) = key.zip(new.developed) {
            if !m.dragging {
                d.trim();
            }
            m.developed = Some((k, b, d));
        }
    }

    /// Images larger than a texture take a while.
    fn develop_huge(&self, key: Key, base: u64, picture: Pic, r: Recipe) {
        let gpu = self.canvas.gpu.clone();
        in_background(move || {
            let d = gpu.develop_huge(&picture, &r);
            on_main(move |a| {
                {
                    let mut m = a.m.borrow_mut();
                    m.developing = false;
                    let Some(d) = d.filter(|_| m.visible) else { return };
                    if m.shown.as_ref().is_none_or(|s| s.key != key) {
                        // Another image may be waiting for its turn.
                        drop(m);
                        return a.draw(0.0);
                    }
                    m.developed = Some((key, base, d));
                    m.refined = None;
                }
                a.picture_changed(0.0);
            });
        });
    }

    fn present(&self, f: Frame) -> Drawn {
        let d = self.canvas.draw(f);
        if !d.ok {
            self.schedule();
        }
        d
    }

    // ---- Timer ------------------------------------------------------------------------------

    /// Sets the one timer to the nearest deadline.
    fn arm(&self) {
        let next = {
            let m = self.m.borrow();
            [
                m.panels.deadline(&m.cfg),
                m.pointer.deadline(&m.cfg),
                m.refine_at,
                m.hold_until,
                m.relist_at,
                m.show_by,
                m.hud_until,
                m.slide_at,
                m.write_at,
                self.look.get().map(|l| l.1),
            ]
            .into_iter()
            .flatten()
            .fold(f64::INFINITY, f64::min)
        };
        let wait = if next.is_finite() {
            (next - now()).max(0.0)
        } else {
            1e9
        };
        self.ui
            .timer
            .setFireDate(&NSDate::dateWithTimeIntervalSinceNow(wait));
    }

    pub fn tick(&'static self) {
        let t = now();
        let due = |d: Option<f64>| d.is_some_and(|d| d <= t + 1e-4);
        let (panels, act, refine, hold, relist, show, hud, slide, write) = {
            let mut m = self.m.borrow_mut();
            let m = &mut *m;
            let panels = m.panels.tick(t + 1e-4, &m.cfg);
            let act = m.pointer.tick(t + 1e-4, &m.cfg);
            let refine = due(m.refine_at);
            if refine {
                m.refine_at = None;
            }
            let hud = due(m.hud_until);
            if hud {
                m.hud_until = None;
            }
            (
                panels,
                act,
                refine && m.visible && !m.holding && !m.grid,
                due(m.hold_until),
                due(m.relist_at),
                due(m.show_by),
                hud,
                due(m.slide_at),
                due(m.write_at),
            )
        };
        if panels {
            self.sync_panels();
        }
        self.act(act, 0.0);
        if hold {
            self.end_holding();
        }
        if show {
            self.show_window();
        }
        if relist {
            self.relist();
        }
        if hud {
            self.ui.hud.hide(!reduce_motion());
        }
        if slide {
            self.next_slide();
        }
        if write {
            self.write_edits();
        }
        if due(self.look.get().map(|l| l.1)) {
            self.look();
        }
        if refine {
            if self.canvas.is_busy() {
                self.touch();
            } else {
                self.dirty.set(false);
                self.draw_frame(0.0, true);
            }
        }
        self.arm();
    }

    // ---- Browsing ---------------------------------------------------------------------------

    fn step(&'static self, forward: bool, repeat: bool, event: f64) {
        let t = now();
        {
            let mut m = self.m.borrow_mut();
            let waiting = m.shown.as_ref().map(|s| s.key.0) != m.list.current().map(|c| c.id) && !m.failed;
            // A held key does not run ahead of the images, but does not get stuck either.
            if repeat && waiting && t - m.stepped_at < m.cfg.hold_patience {
                m.hold_until = Some(t + m.cfg.hold_delay);
                drop(m);
                return self.arm();
            }
        }
        self.advance(forward, repeat, event);
    }

    fn advance(&'static self, forward: bool, repeat: bool, event: f64) {
        let t = now();
        {
            let mut m = self.m.borrow_mut();
            if !m.list.step(forward, !repeat) {
                return;
            }
            m.stepped_at = t;
            if repeat {
                m.holding = true;
                m.hold_until = Some(t + m.cfg.hold_delay);
            }
        }
        self.moved(event);
    }

    pub fn select(&'static self, i: usize) {
        if self.m.borrow_mut().list.select(i) {
            self.moved(0.0);
        }
    }

    /// The position in the list changed.
    fn moved(&'static self, event: f64) {
        let (index, dir, holding, n) = {
            let mut m = self.m.borrow_mut();
            m.failed = false;
            m.mark = None;
            m.mark_pending = false;
            m.anchor = m.list.current().map(|c| c.file.path.clone());
            (m.list.index(), m.list.direction(), m.holding, m.list.len())
        };
        self.check_crop();
        self.stop_video();
        if self.m.borrow().grid {
            self.prepare_soon();
            self.refresh_position(true);
            return self.arm();
        }
        self.loader.focus(index, dir, holding);
        {
            // A step by hand gives the photo its whole time.
            let mut m = self.m.borrow_mut();
            if m.slide_at.is_some() {
                m.slide_at = Some(now() + m.cfg.slideshow_time);
            }
        }
        if !self.is_sliding() {
            self.hud(&position(index + 1, n));
        }
        self.show_current(event);
        NSCursor::setHiddenUntilMouseMoves(true);
        self.refresh_position(!holding);
        self.arm();
    }

    fn end_holding(&'static self) {
        let was = {
            let mut m = self.m.borrow_mut();
            m.hold_until = None;
            std::mem::replace(&mut m.holding, false)
        };
        if was {
            let (i, d) = {
                let m = self.m.borrow();
                (m.list.index(), m.list.direction())
            };
            self.loader.focus(i, d, false);
            self.touch();
            self.refresh_position(true);
        }
    }

    // ---- Panels -------------------------------------------------------------------------------

    fn slides(&self) -> [(Edge, &Slide); 4] {
        [
            (Edge::Top, &self.ui.top.slide),
            (Edge::Left, &self.ui.left.slide),
            (Edge::Right, &self.ui.right.slide),
            (Edge::Bottom, &self.ui.bottom.slide),
        ]
    }

    fn sync_panels(&'static self) {
        if !self.ui.top.slide.open.get() {
            self.ui.top.fit(None);
        }
        // The thumbnails take or give back their place above the image.
        if self.m.borrow().windowed && self.m.borrow().visible {
            let before = self.m.borrow().display.clone();
            self.layout_window();
            if self.m.borrow().display != before {
                self.view_changed(0.0);
            }
        }
        self.place_adjust();
        let (open, pinned, times, adjusting, history) = {
            let mut m = self.m.borrow_mut();
            let usable = m.visible && !m.list.is_empty() && !m.grid && m.is_free();
            let still = reduce_motion() || !m.visible;
            let adjusting = usable && m.adjusting;
            // Both would be in the same place.
            if adjusting && m.panels.hot() == Some(Edge::Right) {
                m.panels.close_hot();
            }
            // A video or a sound has its own bar, and nothing to do with the tools of photos.
            let film = m.film_current();
            if film && m.panels.hot().is_some_and(|e| e != Edge::Top) {
                m.panels.close_hot();
            }
            (
                Edge::ALL.map(|e| {
                    usable
                        && m.panels.is_open(e)
                        && !(adjusting && e == Edge::Right)
                        && !(film && e != Edge::Top)
                }),
                Edge::ALL.map(|e| m.panels.is_pinned(e)),
                if still {
                    (0.0, 0.0)
                } else {
                    (m.cfg.panel_in, m.cfg.panel_out)
                },
                adjusting,
                usable && m.history_open && m.slide_at.is_none(),
            )
        };
        self.ui
            .adjust
            .slide
            .set_open(adjusting, if adjusting { times.0 } else { times.1 });
        for (e, s) in self.slides() {
            let on = open[e.index()];
            let opening = on && !s.open.get();
            s.set_open(on, if on { times.0 } else { times.1 });
            // Both happen before the screen is updated, so the panel never slides in empty.
            if opening {
                self.fill_panel(e);
            }
        }
        let time = if history { times.0 } else { times.1 };
        self.ui.history.slide.set_open(history, time);
        self.sync_history();
        self.place_history();
        let pins = [
            (Edge::Top, &self.ui.top.pin),
            (Edge::Left, &self.ui.left.pin),
            (Edge::Right, &self.ui.right.pin),
            (Edge::Bottom, &self.ui.bottom.pin),
        ];
        for (e, b) in pins {
            b.set_on(pinned[e.index()]);
        }
        let size = self.ui.stage.frame().size;
        let raised = open[Edge::Bottom.index()] || !self.m.borrow().is_free();
        self.ui.hud.place(size, raised);
        self.sync_motion();
        self.sync_cursor();
        self.arm();
    }

    /// Next to the tools when they are open, and under the thumbnails.
    fn place_history(&self) {
        let size = self.ui.stage.frame().size;
        let (tools, strip) = (&self.ui.left.slide, self.ui.top.slide.frame());
        let left = if tools.open.get() {
            tools.frame().right()
        } else {
            0.0
        };
        let pinned = self.m.borrow().panels.is_pinned(Edge::Top);
        let under = pinned && strip.x < left + HISTORY_PLACE;
        self.ui
            .history
            .layout(size, left, if under { strip.bottom() } else { 0.0 });
    }

    /// Under the pinned thumbnails when both would not fit next to each other.
    fn place_adjust(&self) {
        let size = self.ui.stage.frame().size;
        let strip = self.ui.top.slide.frame();
        let top = if self.m.borrow().panels.is_pinned(Edge::Top) && strip.right() > size.width - ADJUST_PLACE
        {
            strip.bottom()
        } else {
            0.0
        };
        self.ui.adjust.layout(size, top);
    }

    fn fill_panel(&'static self, e: Edge) {
        match e {
            Edge::Top => {
                self.refresh_title();
                self.ui
                    .top
                    .strip
                    .set_current(self.m.borrow().list.index(), true, false);
                self.request_thumbs();
                self.thumbs_ready();
            }
            Edge::Left => {}
            Edge::Right => self.refresh_info(),
            Edge::Bottom => self.update_bottom(),
        }
    }

    /// The panel opened by the mouse, as the state machine needs it.
    fn hot_frame(&self) -> Option<Rect> {
        let e = self.m.borrow().panels.hot()?;
        Some(if e == Edge::Bottom {
            self.ui.bottom.frame()
        } else {
            self.slides()[e.index()].1.frame()
        })
    }

    fn over_panel(&self, p: Point) -> bool {
        let adjust = &self.ui.adjust.slide;
        if adjust.open.get() && adjust.frame().contains(p) {
            return true;
        }
        let history = &self.ui.history.slide;
        if history.open.get() && history.frame().contains(p) {
            return true;
        }
        let motion = &self.ui.motion.view;
        if !motion.isHidden() && ui::from_ns(motion.frame()).contains(p) {
            return true;
        }
        self.slides().iter().any(|(e, s)| {
            s.open.get()
                && if *e == Edge::Bottom {
                    self.ui.bottom.frame()
                } else {
                    s.frame()
                }
                .contains(p)
        }) || !self.ui.help.view.isHidden() && ui::from_ns(self.ui.help.view.frame()).contains(p)
    }

    fn sync_cursor(&self) {
        let m = self.m.borrow();
        if !m.visible || m.grid || !m.is_free() {
            return;
        }
        // Outside of an ordinary window the cursor belongs to somebody else.
        if m.windowed && m.cursor.x < 0.0 {
            return;
        }
        let (at, pan, dragging) = (
            m.cursor,
            m.shown.is_some() && m.view.can_pan(),
            m.pointer.is_dragging(),
        );
        drop(m);
        if pan && dragging {
            NSCursor::closedHandCursor().set();
        } else if pan && !self.over_panel(at) {
            NSCursor::openHandCursor().set();
        } else {
            NSCursor::arrowCursor().set();
        }
    }

    fn refresh_strip(&'static self) {
        let (items, i) = {
            let m = self.m.borrow();
            (
                m.list
                    .entries()
                    .iter()
                    .map(|e| Item {
                        id: e.id,
                        turn: m
                            .edits
                            .get(e.path())
                            .map(|e| e.orient(Orientation::default()))
                            .unwrap_or_default(),
                        edited: m.edits.contains_key(e.path()),
                    })
                    .collect(),
                m.list.index(),
            )
        };
        self.ui.top.strip.set_items(items, i);
        self.fit_strip();
        self.refresh_grid();
        self.refresh_position(true);
        // The changes may have to be written.
        self.arm();
    }

    /// The widths of thumbnails are known only after they are read.
    fn fit_strip(&'static self) {
        let hot = self.m.borrow().panels.hot() == Some(Edge::Top);
        let at = self.m.borrow().cursor;
        let slide = &self.ui.top.slide;
        let over = hot || slide.open.get() && slide.frame().contains(at);
        self.ui.top.fit(over.then_some(at.x));
        self.place_adjust();
        self.place_over_photo();
    }

    fn refresh_title(&self) {
        let m = self.m.borrow();
        let folder = m.folder.as_deref().map(file_name).unwrap_or_default();
        let count = if m.list.is_empty() {
            String::new()
        } else {
            position(m.list.index() + 1, m.list.len())
        };
        drop(m);
        self.ui.top.set_title(&folder, &count);
    }

    /// `resting`: also what is not worth doing while running through the folder.
    fn refresh_position(&'static self, resting: bool) {
        if self.ui.top.slide.open.get() {
            self.refresh_title();
            let i = self.m.borrow().list.index();
            self.ui
                .top
                .strip
                .set_current(i, true, resting && !reduce_motion());
            self.thumbs_ready();
        }
        self.refresh_text();
        if self.m.borrow().grid {
            return self.grid_position();
        }
        if resting {
            self.request_thumbs();
            self.refresh_info();
        }
        self.sync_bottom();
    }

    pub fn request_thumbs(&'static self) {
        let m = self.m.borrow();
        let mut ids: Vec<FileId> = vec![];
        // The navigator and the histogram use the thumbnail of the current image.
        ids.extend(m.list.current().map(|c| c.id));
        let grid = m.grid;
        drop(m);
        if grid {
            ids = self.ui.browser.grid.needed();
        } else if self.ui.top.slide.open.get() {
            ids.extend(self.ui.top.strip.needed());
        }
        let m = self.m.borrow();
        let jobs: HashMap<FileId, Job> = m
            .list
            .entries()
            .iter()
            .filter(|e| ids.contains(&e.id))
            .map(|e| (e.id, Job::Image(e.file.path.clone())))
            .chain(m.folders.iter().map(|f| (f.id, f.job())))
            .collect();
        let mut seen = HashSet::new();
        let files = ids
            .into_iter()
            .filter(|i| seen.insert(*i))
            .filter_map(|i| Some((i, jobs.get(&i)?.clone())))
            .collect();
        drop(m);
        let need = if grid {
            self.grid_need()
        } else {
            crate::thumbs::STRIP
        };
        self.thumbs.request(files, need);
    }

    pub fn thumbs_ready(&'static self) {
        if self.m.borrow().grid {
            self.ui.browser.grid.update(&|id| self.thumbs.get(id));
            // What is inside a folder is known together with its picture.
            return self.refresh_status();
        }
        if self.ui.top.slide.open.get() && self.ui.top.strip.update(&|id| self.thumbs.get(id)) {
            // Many arrive one after another.
            after(0.3, |a| a.fit_strip());
        }
        self.sync_bottom();
        self.show_info();
    }

    /// Read even when nothing shows it, so that a panel never slides in half empty. The
    /// neighbours come along, otherwise the text over the photo would blink at every step.
    fn refresh_info(&'static self) {
        let wanted: Vec<(FileId, PathBuf)> = {
            let mut m = self.m.borrow_mut();
            let m = &mut *m;
            let i = m.list.index();
            [Some(i), i.checked_add(1), i.checked_sub(1)]
                .into_iter()
                .flatten()
                .filter_map(|i| m.list.entries().get(i))
                .filter(|e| !m.infos.contains_key(&e.id) && m.reading.insert(e.id))
                .map(|e| (e.id, e.file.path.clone()))
                .collect()
        };
        self.show_info();
        if wanted.is_empty() {
            return;
        }
        let generation = self.m.borrow().listing;
        in_background(move || {
            for (id, path) in wanted {
                let info = load_info(&path).unwrap_or_default();
                on_main(move |a| {
                    {
                        let mut m = a.m.borrow_mut();
                        if m.listing != generation {
                            return;
                        }
                        m.reading.remove(&id);
                        m.infos.insert(id, info);
                        if m.list.current().is_none_or(|c| c.id != id) {
                            return;
                        }
                    }
                    a.refresh_text();
                    a.show_info();
                    a.refresh_status();
                });
            }
        });
    }

    fn show_info(&'static self) {
        if !self.m.borrow().panels.is_open(Edge::Right) {
            return;
        }
        let (name, mut info, id) = {
            let m = self.m.borrow();
            let Some(c) = m.list.current() else { return };
            let Some(info) = m.infos.get(&c.id) else { return };
            (c.name(), info.clone(), c.id)
        };
        info.histogram = self.thumbs.get(id).map(|t| *t.histogram);
        self.ui.right.set(&name, &info);
    }

    /// The text over the photo, and the title of an ordinary window.
    fn refresh_text(&self) {
        let title = {
            let m = self.m.borrow();
            let text = m
                .list
                .current()
                .filter(|_| m.cfg.photo_text && !m.windowed)
                .map(|c| Info::overlay(&c.name(), m.list.index() + 1, m.list.len(), m.infos.get(&c.id)));
            let title = if m.grid {
                m.folder.as_deref().map(file_name)
            } else {
                m.list.current().filter(|_| m.windowed).map(|c| c.name())
            };
            let edit = m.list.current().filter(|_| !m.grid && m.is_free());
            let edit = edit.and_then(|c| m.edit(c.id).describe());
            let edit = edit.map(|e| fill(tr().unsaved, &[("changes", &e)]));
            self.ui
                .text
                .set(text.as_deref().filter(|_| m.is_free()), edit.as_deref());
            title
        };
        self.sync_motion();
        self.ui
            .window
            .setTitle(&NSString::from_str(title.as_deref().unwrap_or("Svif")));
    }

    /// The text on the left and the button on the right give way to pinned thumbnails.
    fn place_over_photo(&self) {
        let size = self.ui.stage.frame().size;
        let (top, strip) = {
            let m = self.m.borrow();
            let pinned = !m.windowed && m.panels.is_pinned(Edge::Top) && m.is_free();
            (
                m.display.as_ref().map_or(0.0, |d| d.image_top),
                pinned.then(|| self.ui.top.slide.frame()),
            )
        };
        let under = |left: f64, right: f64| match strip {
            Some(s) if s.x < right && s.right() > left => s.bottom(),
            _ => top,
        };
        self.ui
            .text
            .place(under(0.0, 14.0 + self.ui.text.view.frame().size.width));
        let mut x = size.width - ui::GAP - motion::SIDE;
        let y = under(x, size.width) + ui::GAP;
        for s in [&self.ui.adjust.slide, &self.ui.right.slide] {
            let f = s.frame();
            if s.open.get() && f.y < y + motion::SIDE && f.bottom() > y {
                x = x.min(f.x - ui::GAP - motion::SIDE);
            }
        }
        self.ui.motion.view.setFrameOrigin(NSPoint::new(x, y));
        let seen = !self.ui.motion.view.isHidden();
        self.m.borrow_mut().panels.keep_out = seen.then(|| Rect::new(x, y, motion::SIDE, motion::SIDE));
    }

    /// The button is there whenever the photo has a video. A video file has its bar.
    fn sync_motion(&self) {
        let on = {
            let m = self.m.borrow();
            let free = m.visible && !m.grid && m.is_free() && m.slide_at.is_none();
            let info = m.list.current().and_then(|c| m.infos.get(&c.id));
            free && info.is_some_and(|i| i.motion.is_some())
        };
        let b = &self.ui.motion;
        b.set_playing(
            self.is_playing() && !self.film_stands(),
            on && !b.view.isHidden() && !reduce_motion(),
        );
        b.view.setHidden(!on);
        self.place_over_photo();
        self.sync_film();
    }

    fn sync_bottom(&'static self) {
        self.sync_adjust();
        self.sync_history();
        if self.ui.bottom.slide.open.get() {
            self.update_bottom();
        }
    }

    fn update_bottom(&'static self) {
        let id = self.m.borrow().shown.as_ref().map(|s| s.key.0);
        let thumb = id.and_then(|id| self.thumbs.get(id));
        let s = {
            let m = self.m.borrow();
            let edit = id.map(|id| m.edit(id)).unwrap_or_default();
            bottom::State {
                zoom: m.view.zoom(),
                slider: m.view.slider(),
                fit: m.view.mode() == Mode::Fit,
                fill: m.view.mode() == Mode::Fill,
                locked: m.view.locked(),
                visible: (m.shown.is_some() && m.view.is_zoomed() && edit.crop.is_none())
                    .then(|| m.view.visible()),
                thumb: thumb.as_ref(),
                turn: edit.orient(Orientation::default()),
            }
        };
        self.ui.bottom.set(&s);
    }

    fn sync_empty(&'static self) {
        let empty = {
            let m = self.m.borrow();
            m.list.is_empty() && m.listed && !m.grid
        };
        if self.ui.empty.view.isHidden() == empty {
            self.ui.empty.view.setHidden(!empty);
            self.sync_panels();
            if empty && self.m.borrow().folder.is_some() && self.m.borrow().visible {
                let partial = self.m.borrow().arrangement().is_partial();
                self.message(
                    if partial {
                        tr().nothing_found
                    } else {
                        tr().no_images
                    },
                    false,
                );
            }
            self.draw(0.0);
        }
    }

    fn apply_blur(&self) {
        let on = self.cfg(|c| c.panel_blur);
        for i in [
            &self.ui.crop.bar,
            &self.ui.adjust.island,
            &self.ui.history.island,
            &self.ui.studio.bar,
            &self.ui.top.island,
            &self.ui.left.island,
            &self.ui.right.island,
            &self.ui.bottom.bar,
            &self.ui.bottom.nav,
            &self.ui.tip.island,
        ] {
            i.set_blur(on);
        }
        self.ui.hud.set_blur(on);
    }

    fn hud(&'static self, text: &str) {
        self.say(text, None, self.cfg(|c| c.hud_time));
    }

    fn message(&'static self, text: &str, allow: bool) {
        self.say(
            text,
            allow.then_some(Command::Allow),
            if allow { 30.0 } else { READ_TIME },
        );
    }

    fn say(&'static self, text: &str, button: Option<Command>, seconds: f64) {
        self.ui.hud.show(text, button);
        self.m.borrow_mut().hud_until = Some(now() + seconds);
        self.arm();
    }

    // ---- Commands -----------------------------------------------------------------------------

    pub fn run(&'static self, c: Command, event: f64) {
        use Command::*;
        if self.is_sliding() && !matches!(c, Prev | Next | First | Last | PhotoText) {
            self.stop_slides();
            if c == Slideshow {
                return;
            }
        }
        if self.is_cropping() {
            match c {
                CropFree | Crop11 | Crop43 | Crop34 | Crop32 | Crop23 | Crop169 | Crop916 | CropSizes
                | CropSwap | CropApply | CropCancel => return self.run_crop(c),
                ZoomIn | ZoomOut | Full | Fit | Fill | FitWidth | FitHeight | Crop => {}
                // Taking a step back takes back the rectangle, not also an older change.
                Undo | Redo => return self.end_crop(),
                _ => self.end_crop(),
            }
        }
        if self.is_in_studio() {
            match c {
                ToolSelect | ToolHeal | ToolClone | ToolRedEye | ToolPen | ToolLine | ToolArrow | ToolBox
                | ToolOval | ToolText | Ink0 | Ink1 | Ink2 | Ink3 | Ink4 | Ink5 | Ink6 | Ink7 | Filled
                | StudioDone => return self.run_studio(c),
                ZoomIn | ZoomOut | Full | Fit | Fill | FitWidth | FitHeight | Retouch | Draw => {}
                Undo | Redo => {
                    // What is just being drawn is the first thing to go.
                    self.end_typing(true);
                    self.studio_up();
                }
                _ => self.end_studio(),
            }
        }
        if Self::changes_picture(c) && self.on_video() {
            return self.hud(tr().not_for_video);
        }
        match c {
            Open => return self.choose(),
            Grid => {
                let on = !self.m.borrow().grid;
                return self.show_grid(on);
            }
            Leave => {
                let key = NSApplication::sharedApplication(self.mtm).keyWindow();
                if let Some(w) = key
                    .filter(|w| self.m.borrow().visible && w.windowNumber() != self.ui.window.windowNumber())
                {
                    return w.performClose(None);
                }
                return self.leave();
            }
            Window => return self.toggle_window(),
            PhotoText => {
                let on = !self.cfg(|c| c.photo_text);
                self.configure(move |c| c.photo_text = on);
                return self.refresh_text();
            }
            WheelBrowses => return self.configure(|c| c.wheel_zooms = false),
            WheelZooms => return self.configure(|c| c.wheel_zooms = true),
            DeviceAuto => return self.configure(|c| c.scroll_device = ScrollDevice::Auto),
            DeviceMouse => return self.configure(|c| c.scroll_device = ScrollDevice::Mouse),
            DeviceTrackpad => return self.configure(|c| c.scroll_device = ScrollDevice::Trackpad),
            Memory2 => return self.configure(|c| c.memory_cap_gib = 2.0),
            Memory4 => return self.configure(|c| c.memory_cap_gib = 4.0),
            Memory8 => return self.configure(|c| c.memory_cap_gib = 8.0),
            KeepThumbs => {
                let on = !self.cfg(|c| c.thumbnail_cache);
                self.configure(move |c| c.thumbnail_cache = on);
                let (cfg, dir) = (self.cfg(|c| c.clone()), thumbnails_path(&self.settings));
                self.thumbs.set_cache(thumbnail_cache(&self.settings, &cfg));
                // The setting stays as it was when the file cannot be read.
                if !cfg.thumbnail_cache {
                    in_background(move || crate::thumbcache::remove_all(&dir));
                }
                return;
            }
            Blur => {
                let on = !self.cfg(|c| c.panel_blur);
                return self.configure(move |c| c.panel_blur = on);
            }
            AutoUpdate => return self.toggle_update_check(),
            Subtitles => return self.toggle_texts(),
            NextSubtitles => return self.next_text(),
            NextSound => return self.next_voice(),
            ChooseSubtitles => return self.ask_track(false),
            ChooseSound => return self.ask_track(true),
            AutoPlay => {
                let on = !self.cfg(|c| c.video_autoplay);
                self.configure(move |c| c.video_autoplay = on);
                return self.sync_autoplay();
            }
            Resume => {
                let on = !self.cfg(|c| c.video_resume);
                self.configure(move |c| c.video_resume = on);
                if !on {
                    // What was watched is nobody's business any more, the video that plays too.
                    self.forget_place();
                    let _ = std::fs::remove_file(places_path(&self.settings));
                }
                return;
            }
            RememberEdits => return self.toggle_remembering(),
            StartLast => return self.set_start(StartIn::Last),
            StartPictures => return self.set_start(StartIn::Pictures),
            StartFolder => return self.choose_start(),
            StartNothing => return self.set_start(StartIn::Nothing),
            UseEdits => return self.use_outdated(),
            SaveAll => return self.ask_save_all(),
            SettingsFile => return self.show_settings_file(),
            Allow => {
                let u = ns_string!(
                    "x-apple.systempreferences:com.apple.preference.security?Privacy_FilesAndFolders"
                );
                if let Some(u) = NSURL::URLWithString(u) {
                    NSWorkspace::sharedWorkspace().openURL(&u);
                }
                return;
            }
            Undo => return self.undo(),
            Redo => return self.redo(),
            Install => return self.ask_install(),
            Update => return self.ask_update(),
            FileTypes => return self.ask_types(),
            Help => {
                let v = &self.ui.help.view;
                v.setHidden(!v.isHidden());
                return;
            }
            SortName => return self.sort(|c| c.sort_by = SortBy::Name),
            SortDate => return self.sort(|c| c.sort_by = SortBy::Date),
            SortSize => return self.sort(|c| c.sort_by = SortBy::Size),
            SortType => return self.sort(|c| c.sort_by = SortBy::Type),
            SortReverse => {
                let on = !self.cfg(|c| c.sort_descending);
                return self.sort(move |c| c.sort_descending = on);
            }
            ShowAll => return self.show_kind(Kind::All),
            ShowPictures => return self.show_kind(Kind::Pictures),
            ShowRaw => return self.show_kind(Kind::Raw),
            ShowDrawings => return self.show_kind(Kind::Drawings),
            ShowVideos => return self.show_kind(Kind::Videos),
            ShowSounds => return self.show_kind(Kind::Sounds),
            ShowSupported => return self.show_kind(Kind::Supported),
            SoundContinue => {
                let on = !self.cfg(|c| c.sound_continue);
                return self.configure(move |c| c.sound_continue = on);
            }
            Find => return self.start_search(),
            Parent => return self.open_parent(),
            _ => {}
        }
        if self.m.borrow().grid && self.run_in_grid(c) {
            return;
        }
        self.m.borrow_mut().keep_current();
        if self.m.borrow().list.is_empty() {
            return;
        }
        match c {
            Prev | Next => return self.step(c == Next, false, event),
            First => return self.select(0),
            Last => {
                let n = self.m.borrow().list.len();
                return self.select(n - 1);
            }
            PinTop | PinLeft | PinRight | PinBottom => {
                let e = Edge::ALL[[PinTop, PinLeft, PinRight, PinBottom]
                    .iter()
                    .position(|x| *x == c)
                    .unwrap_or(0)];
                // Over a video only the thumbnails come out, the other pins are for photos.
                let film = self.m.borrow().film_current();
                if film && e != Edge::Top {
                    return;
                }
                self.m.borrow_mut().panels.toggle_pin(e);
                return self.sync_panels();
            }
            AllPanels => {
                {
                    let mut m = self.m.borrow_mut();
                    if m.film_current() {
                        m.panels.toggle_pin(Edge::Top);
                    } else {
                        m.panels.toggle_all();
                    }
                }
                return self.sync_panels();
            }
            Trash => return self.trash(),
            Crop => return self.start_crop(),
            Resize => return self.ask_size(),
            Canvas => return self.ask_canvas(),
            Retouch | Draw => return self.toggle_studio(c == Retouch),
            Save => return self.ask_save(),
            History => return self.toggle_history(),
            Revert => return self.revert(),
            Play => return self.play(),
            Mute => {
                let muted = self.cfg(|c| c.video_muted);
                return self.film_sound(None, Some(!muted));
            }
            Copy => return self.copy(),
            CopyImage => return self.copy_image(),
            Print => return self.print(),
            OpenWith => return self.ask_application(),
            Slideshow => return self.start_slides(),
            FlipAcross | FlipDown => return self.turn_over(c == FlipDown),
            Adjust => return self.toggle_adjust(),
            AdjustReset | Auto | ToneColor | ToneMono | ToneSepia | Negative | CurveAll | CurveRed
            | CurveGreen | CurveBlue => return self.run_adjust(c),
            Reveal => return self.reveal(),
            RotateLeft | RotateRight => return self.rotate(if c == RotateLeft { 3 } else { 1 }, event),
            _ => {}
        }
        if self.m.borrow().grid {
            self.show_grid(false);
        }
        // Everything below changes the view of the image on screen.
        let text = {
            let mut m = self.m.borrow_mut();
            if m.shown.is_none() {
                return;
            }
            let center = m.view.screen().center();
            match c {
                ZoomIn => m.view.zoom_step(1, center),
                ZoomOut => m.view.zoom_step(-1, center),
                Full => m.view.zoom_to(1.0, center),
                Fit => m.view.fit(),
                Fill => m.view.fill(),
                FitWidth | FitHeight => m.view.fit_side(c == FitWidth),
                Lock => {
                    let on = !m.view.locked();
                    m.view.set_locked(on);
                }
                _ => return,
            }
            match c {
                Fit => tr().whole_image.into(),
                Fill => tr().fill_on.into(),
                FitWidth => tr().fit_width_on.into(),
                FitHeight => tr().fit_height_on.into(),
                Lock => if m.view.locked() {
                    tr().zoom_locked
                } else {
                    tr().zoom_unlocked
                }
                .into(),
                _ => percent(m.view.zoom()),
            }
        };
        self.view_changed(event);
        self.hud(&text);
    }

    fn trash(&'static self) {
        // Holding the shortcut must not empty the folder.
        if NSApplication::sharedApplication(self.mtm)
            .currentEvent()
            .is_some_and(|e| e.r#type() == NSEventType::KeyDown && e.isARepeat())
        {
            return;
        }
        let current = self.m.borrow().list.current().map(|c| (c.id, c.file.clone()));
        let Some((id, file)) = current else {
            return;
        };
        let path = file.path.clone();
        // The previous image stays on screen until the next one is ready. Never delete a
        // file the user has not seen.
        let seen = {
            let m = self.m.borrow();
            m.grid || m.failed || m.shown.as_ref().is_some_and(|s| s.key.0 == id)
        };
        if !seen {
            return self.hud(tr().still_loading);
        }
        if cfg!(feature = "selftest") {
            return self.trash_now(id, file);
        }
        let a = NSAlert::new(self.mtm);
        a.setMessageText(&ns(&fill(tr().trash_question, &[("name", &file_name(&path))])));
        a.setInformativeText(&ns(tr().trash_note));
        a.addButtonWithTitle(&ns(tr().to_trash));
        a.addButtonWithTitle(&ns(tr().cancel))
            .setKeyEquivalent(ns_string!("\u{1b}"));
        self.sheet(&a, move |i| {
            if i == 0 {
                with(|a| a.trash_now(id, file.clone()));
            }
        });
    }

    pub(super) fn trash_now(&'static self, id: FileId, file: FoundFile) {
        // The folder may have changed while the question was open.
        if self.m.borrow().list.position(id).is_none() || !self.m.borrow_mut().trashing.insert(id) {
            return;
        }
        let seen = memory::stamp(&file);
        let listing = self.m.borrow().listing;
        in_background(move || {
            // Not another photo that has come under the same name since then.
            let now = memory::stamp_of(&file.path);
            let path = file.path;
            let same =
                now.is_none_or(|s| s.same_content(&seen) && (s.inode == seen.inode || seen.inode == 0));
            let r = if same {
                files::trash(&path)
            } else {
                on_main({
                    let path = path.clone();
                    move |a| a.look_again(path)
                });
                Err(tr().file_changed.into())
            };
            on_main(move |a| a.trash_done(id, listing, r));
        });
    }

    /// `listing` is the one the photo was thrown away from, the user may be elsewhere now.
    fn trash_done(&'static self, id: FileId, listing: u64, r: Result<Trashed, String>) {
        let undo = {
            let mut m = self.m.borrow_mut();
            m.trashing.remove(&id);
            m.trashing.is_empty() && std::mem::take(&mut m.undo_next) && r.is_ok()
        };
        match r {
            Ok(file) => {
                {
                    let mut m = self.m.borrow_mut();
                    let here = m.listing == listing;
                    let all = m.all.iter().filter(|_| here);
                    let index = all.into_iter().position(|f| f.path == file.original).unwrap_or(0);
                    // The changes come back with the file.
                    let past = m.take_history(&file.original);
                    if here {
                        m.all.retain(|f| f.path != file.original);
                    }
                    m.trashed.push(Undo {
                        file,
                        index,
                        listing,
                        past,
                    });
                    m.steps.push(history::Step::Trash);
                    if here {
                        m.list.remove(id);
                        m.settle_mark();
                    }
                }
                self.files_changed();
                if undo {
                    self.undo();
                } else {
                    self.message(tr().trashed, false);
                }
            }
            Err(e) => self.message(&e, false),
        }
    }

    fn untrash(&'static self) {
        let last = { self.m.borrow_mut().trashed.pop() };
        let Some(u) = last else {
            return self.hud(tr().nothing_to_undo);
        };
        in_background(move || {
            let r = files::restore(&u.file);
            let still_there = u.file.is_in_place();
            on_main(move |a| match r {
                Ok(()) => a.restored(u),
                Err(e) => {
                    // Another attempt makes sense, but only after the older files.
                    if still_there {
                        let mut m = a.m.borrow_mut();
                        m.trashed.insert(0, u);
                        m.steps.insert(0, history::Step::Trash);
                    }
                    a.message(&e, false);
                }
            });
        });
    }

    fn restored(&'static self, u: Undo) {
        let path = u.file.original;
        self.hud(tr().restored);
        self.m.borrow_mut().return_history(path.clone(), u.past);
        let (fixed, here, generation) = {
            let m = self.m.borrow();
            (m.fixed, m.folder.as_deref() == path.parent(), m.listing)
        };
        if fixed && generation == u.listing {
            {
                let mut m = self.m.borrow_mut();
                let i = u.index.min(m.all.len());
                if !m.all.iter().any(|f| f.path == path) {
                    m.all.insert(i, found(&path));
                }
                m.arrange();
                m.go_to(&path);
            }
            return self.files_changed();
        }
        if !fixed && here {
            self.show_file(path);
        }
    }

    /// Reads the folder again and goes to a file that was just added to it.
    fn show_file(&'static self, path: PathBuf) {
        let (generation, memory) = (self.m.borrow().listing, self.memory());
        let dir = path.parent().unwrap_or(Path::new("/")).to_path_buf();
        let turn = {
            let mut m = self.m.borrow_mut();
            m.relists += 1;
            m.relists
        };
        in_background(move || {
            let l = read_all(&dir, Some(&path));
            let remembered = remember(memory, l.as_ref().ok().map(|l| &l.0.files[..]));
            on_main(move |a| {
                if a.m.borrow().listing != generation {
                    return;
                }
                // A later reading has the file too, and knows more.
                let late = {
                    let mut m = a.m.borrow_mut();
                    let late = m.relisted > turn;
                    m.relisted = m.relisted.max(turn);
                    late
                };
                if late {
                    let found = {
                        let mut m = a.m.borrow_mut();
                        let found = m.all.iter().any(|f| f.path == path);
                        if found {
                            m.go_to(&path);
                        }
                        found
                    };
                    return if found {
                        a.files_changed()
                    } else {
                        a.show_file(path)
                    };
                }
                if let Ok((l, around)) = l {
                    {
                        let mut m = a.m.borrow_mut();
                        let path = l.opened.map(|i| l.files[i].path.clone());
                        let mut files = l.files;
                        m.keep_unusual(&mut files);
                        m.all = files;
                        m.around = around;
                        m.arrange();
                        m.adopt_remembered(remembered);
                        if let Some(p) = path {
                            m.go_to(&p);
                        }
                    }
                    a.files_changed();
                }
            });
        });
    }

    fn reveal(&self) {
        // Finder comes forward during the call, the model must be free by then.
        let Some(u) = self.m.borrow().target().and_then(|p| files::url(&p)) else {
            return;
        };
        NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[u]));
    }

    /// A new panel for choosing, or nothing when one is open already. That one comes forward:
    /// behind a window over the whole screen it could not be reached.
    pub(super) fn open_panel(&self, start: bool) -> Option<Retained<NSOpenPanel>> {
        let open = self.choosing.borrow().clone();
        if let Some((was, p)) = open {
            if was == start {
                p.makeKeyAndOrderFront(None);
                return None;
            }
            // It asks about something else, and the new question takes its place.
            unsafe { p.cancel(None) };
        }
        let p = NSOpenPanel::openPanel(self.mtm);
        *self.choosing.borrow_mut() = Some((start, p.clone()));
        Some(p)
    }

    /// The panel has been answered or closed.
    pub(super) fn panel_closed(&self, p: &NSOpenPanel) {
        let mut c = self.choosing.borrow_mut();
        if c.as_ref().is_some_and(|(_, open)| std::ptr::eq(&**open, p)) {
            *c = None;
        }
    }

    fn copy(&'static self) {
        let Some(u) = self.m.borrow().target().and_then(|p| files::url(&p)) else {
            return;
        };
        let board = NSPasteboard::generalPasteboard();
        board.clearContents();
        let u: Retained<ProtocolObject<dyn NSPasteboardWriting>> = ProtocolObject::from_retained(u);
        let ok = board.writeObjects(&NSArray::from_retained_slice(&[u]));
        self.hud(if ok { tr().copied } else { tr().copy_failed });
    }

    fn choose(&'static self) {
        let Some(p) = self.open_panel(false) else {
            return;
        };
        p.setCanChooseFiles(true);
        p.setCanChooseDirectories(true);
        p.setAllowsMultipleSelection(true);
        p.setPrompt(Some(&ns(tr().open)));
        let panel = p.clone();
        p.beginWithCompletionHandler(&RcBlock::new(move |r: NSModalResponse| {
            with(|a| a.panel_closed(&panel));
            if r == NSModalResponseOK {
                let files: Vec<PathBuf> = panel.URLs().iter().filter_map(|u| files::path(&u)).collect();
                with(|a| a.open(files));
            }
        }));
    }

    fn configure(&'static self, f: impl Fn(&mut Config)) {
        // The user may have edited the file meanwhile. Those values apply after a restart,
        // but this change must not throw them away.
        // A damaged line is skipped like any other that says nothing, the rest counts.
        let on_disk = match std::fs::read(&self.settings) {
            Ok(t) => Some(Config::parse(&String::from_utf8_lossy(&t))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return self.message(tr().settings_failed, false),
        };
        let cfg = {
            let mut m = self.m.borrow_mut();
            f(&mut m.cfg);
            m.cfg.clone()
        };
        self.loader.set_config(&cfg);
        self.apply_blur();
        let mut file = on_disk.unwrap_or_else(|| cfg.clone());
        f(&mut file);
        if !self.save(&file) {
            self.message(tr().settings_failed, false);
        }
    }

    fn save(&self, cfg: &Config) -> bool {
        let new = self.settings.with_extension("tmp");
        self.settings
            .parent()
            .is_none_or(|d| std::fs::create_dir_all(d).is_ok())
            && std::fs::write(&new, cfg.to_text()).is_ok()
            && std::fs::rename(&new, &self.settings).is_ok()
    }

    fn show_settings_file(&'static self) {
        if !self.settings.exists() {
            let cfg = self.cfg(Config::clone);
            self.save(&cfg);
        }
        if let Some(u) = files::url(&self.settings) {
            NSWorkspace::sharedWorkspace()
                .activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[u]));
        }
    }

    /// Check marks and availability of menu items.
    pub fn validate(&self, i: &NSMenuItem) -> bool {
        use Command::*;
        let Some(c) = Command::from_tag(i.tag()) else {
            return true;
        };
        if c == Update {
            let name = menu::update_name(self.new_version().as_deref());
            i.setTitle(&NSString::from_str(&name));
        }
        if c == StartFolder {
            let folder = self.cfg(|c| (c.start_in == StartIn::Folder).then(|| file_name(&c.start_folder)));
            i.setTitle(&NSString::from_str(&menu::start_folder_name(folder.as_deref())));
        }
        let m = self.m.borrow();
        // Shortcuts work in the whole application. In the Open panel they belong to its text.
        // The self test runs in a window that never gets the keyboard.
        let mine = !m.visible || self.ui.window.isKeyWindow() || cfg!(feature = "selftest");
        let any = m.visible && !m.list.is_empty() && mine;
        let pin = |e| Some(m.panels.is_pinned(e));
        let on = match c {
            Fit => Some(m.view.mode() == Mode::Fit),
            Fill => Some(m.view.mode() == Mode::Fill),
            FitWidth => Some(m.view.mode() == Mode::Width),
            FitHeight => Some(m.view.mode() == Mode::Height),
            AutoPlay => Some(m.cfg.video_autoplay),
            Subtitles => Some(m.cfg.video_subtitles),
            Resume => Some(m.cfg.video_resume),
            Lock => Some(m.view.locked()),
            PinTop => pin(Edge::Top),
            PinLeft => pin(Edge::Left),
            PinRight => pin(Edge::Right),
            PinBottom => pin(Edge::Bottom),
            WheelBrowses => Some(!m.cfg.wheel_zooms),
            WheelZooms => Some(m.cfg.wheel_zooms),
            DeviceAuto => Some(m.cfg.scroll_device == ScrollDevice::Auto),
            DeviceMouse => Some(m.cfg.scroll_device == ScrollDevice::Mouse),
            DeviceTrackpad => Some(m.cfg.scroll_device == ScrollDevice::Trackpad),
            Memory2 => Some(m.cfg.memory_cap_gib == 2.0),
            Memory4 => Some(m.cfg.memory_cap_gib == 4.0),
            Memory8 => Some(m.cfg.memory_cap_gib == 8.0),
            Blur => Some(m.cfg.panel_blur),
            AutoUpdate => Some(m.cfg.update_check),
            RememberEdits => Some(m.cfg.remember_edits),
            KeepThumbs => Some(m.cfg.thumbnail_cache),
            StartLast => Some(m.cfg.start_in == StartIn::Last),
            StartPictures => Some(m.cfg.start_in == StartIn::Pictures),
            StartFolder => Some(m.cfg.start_in == StartIn::Folder),
            StartNothing => Some(m.cfg.start_in == StartIn::Nothing),
            History => Some(m.history_open),
            PhotoText => Some(m.cfg.photo_text),
            Window => Some(m.windowed),
            Grid => Some(m.grid),
            SortName => Some(m.cfg.sort_by == SortBy::Name),
            SortDate => Some(m.cfg.sort_by == SortBy::Date),
            SortSize => Some(m.cfg.sort_by == SortBy::Size),
            SortType => Some(m.cfg.sort_by == SortBy::Type),
            SortReverse => Some(m.cfg.sort_descending),
            ShowAll => Some(m.kind == Kind::All),
            ShowPictures => Some(m.kind == Kind::Pictures),
            ShowRaw => Some(m.kind == Kind::Raw),
            ShowDrawings => Some(m.kind == Kind::Drawings),
            ShowVideos => Some(m.kind == Kind::Videos),
            ShowSounds => Some(m.kind == Kind::Sounds),
            ShowSupported => Some(m.kind == Kind::Supported),
            SoundContinue => Some(m.cfg.sound_continue),
            Adjust => Some(m.adjusting),
            Retouch => Some(m.studio.is_some() && m.tools.is_retouching()),
            Draw => Some(m.studio.is_some() && !m.tools.is_retouching()),
            ToneColor | ToneMono | ToneSepia | Negative => {
                let l = m.list.current().map(|c| m.edit(c.id).look).unwrap_or_default();
                Some(match c {
                    ToneColor => l.tone == Tone::Color,
                    ToneMono => l.tone == Tone::Mono,
                    ToneSepia => l.tone == Tone::Sepia,
                    _ => l.negative,
                })
            }
            _ => None,
        };
        let enabled = match c {
            Undo => mine && m.can_undo(),
            Redo => mine && m.can_redo(),
            Open | WheelBrowses | WheelZooms | DeviceAuto | DeviceMouse | DeviceTrackpad | Memory2
            | Memory4 | Memory8 | Blur | AutoUpdate | AutoPlay | Subtitles | Resume | RememberEdits
            | KeepThumbs | StartLast | StartPictures | StartFolder | StartNothing | PhotoText
            | SettingsFile => true,
            SortName | SortDate | SortSize | SortType | SortReverse | ShowAll | ShowPictures | ShowRaw
            | ShowDrawings | ShowVideos | ShowSounds | ShowSupported | SoundContinue => true,
            Window | Grid | Install | Update | FileTypes | Help | Find => m.visible && mine,
            Parent => m.visible && mine && m.around.up.is_some(),
            Next | Prev | First | Last => m.visible && mine && !(m.list.is_empty() && m.folders.is_empty()),
            Copy | Reveal => m.visible && mine && m.target().is_some(),
            Trash | Crop | Resize | Canvas | Retouch | Draw | RotateLeft | RotateRight | Play | Save
            | Revert | Full | Fit | Fill | FitWidth | FitHeight | Lock | PinTop | PinLeft | PinRight
            | PinBottom | FlipAcross | FlipDown | Adjust | AdjustReset | Auto | ToneColor | ToneMono
            | ToneSepia | Negative | CopyImage | Print | OpenWith | Slideshow | History
                if m.marked().is_some() =>
            {
                false
            }
            _ if Self::changes_picture(c)
                && m.list
                    .current()
                    .is_some_and(|f| svif_core::list::is_played(&f.file.path)) =>
            {
                false
            }
            Save | Revert => any && m.list.current().is_some_and(|c| !m.edit(c.id).is_empty()),
            Leave => m.visible || !mine,
            SaveAll => m.visible && mine && m.batch.is_none() && m.changed_here().next().is_some(),
            _ => any,
        };
        drop(m);
        i.setState(if on == Some(true) {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });
        enabled
    }

    /// What works with the pixels of a photo, a video has none to work with.
    fn changes_picture(c: Command) -> bool {
        use Command::*;
        matches!(
            c,
            Crop | Resize
                | Canvas
                | Retouch
                | Draw
                | RotateLeft
                | RotateRight
                | FlipAcross
                | FlipDown
                | Adjust
                | AdjustReset
                | Auto
                | ToneColor
                | ToneMono
                | ToneSepia
                | Negative
                | Save
                | Revert
                | History
                | CopyImage
                | Print
        )
    }

    fn on_video(&self) -> bool {
        let m = self.m.borrow();
        // Also its tile in the window with folders, but not a folder that is marked there.
        m.marked().is_none()
            && m.list
                .current()
                .is_some_and(|f| svif_core::list::is_played(&f.file.path))
    }

    // ---- Keys -----------------------------------------------------------------------------------

    pub fn key_equivalent(&'static self, e: &NSEvent) -> bool {
        if self.edit_search(e) {
            return true;
        }
        let mods = e.modifierFlags() & NSEventModifierFlags::DeviceIndependentFlagsMask;
        let extra = NSEventModifierFlags::Control | NSEventModifierFlags::Option;
        if !mods.contains(NSEventModifierFlags::Command) || mods.intersects(extra) {
            return false;
        }
        let c = match e.keyCode() {
            29 => Command::Full,
            25 => Command::Fit,
            24 | 69 => Command::ZoomIn,
            27 | 78 => Command::ZoomOut,
            _ => return false,
        };
        self.run(c, e.timestamp());
        true
    }

    pub fn key_down(&'static self, e: &NSEvent) {
        let t = e.timestamp();
        let repeat = e.isARepeat();
        let mods = e.modifierFlags();
        if mods.intersects(NSEventModifierFlags::Command | NSEventModifierFlags::Control) {
            return;
        }
        if self.is_cropping() {
            return self.crop_key(e);
        }
        if self.is_in_studio() {
            return self.studio_key(e);
        }
        if self.m.borrow().grid && self.grid_key(e) {
            return;
        }
        if self.film_key(e) {
            return;
        }
        let shift = mods.contains(NSEventModifierFlags::Shift);
        let once = |c| {
            if !repeat {
                self.run(c, t);
            }
        };
        let pan = |x: f64, y: f64| {
            let mut m = self.m.borrow_mut();
            if m.shown.is_none()
                || !if x != 0.0 {
                    m.view.can_pan_x()
                } else {
                    m.view.can_pan()
                }
            {
                return false;
            }
            let (s, k) = (m.view.screen(), m.cfg.key_pan);
            m.view.pan(x * s.w * k, y * s.h * k);
            true
        };
        use Command::*;
        match e.keyCode() {
            123 | 124 => {
                let next = e.keyCode() == 124;
                if pan(if next { -1.0 } else { 1.0 }, 0.0) {
                    self.view_changed(t);
                } else {
                    self.step(next, repeat, t);
                }
            }
            125 | 126 => {
                if pan(0.0, if e.keyCode() == 125 { -1.0 } else { 1.0 }) {
                    self.view_changed(t);
                }
            }
            49 => self.step(!shift, repeat, t),
            121 => self.step(true, repeat, t),
            116 => self.step(false, repeat, t),
            51 | 117 => once(Trash),
            115 => once(First),
            119 => once(Last),
            53 => {
                if !repeat {
                    self.escape();
                }
            }
            36 | 76 => once(Window),
            // By position, a Czech keyboard has letters here.
            18 => once(PinTop),
            19 => once(PinLeft),
            20 => once(PinRight),
            21 => once(PinBottom),
            29 => once(AllPanels),
            24 | 69 => self.run(ZoomIn, t),
            27 | 78 => self.run(ZoomOut, t),
            _ => {
                let c = e
                    .charactersIgnoringModifiers()
                    .map(|s| s.to_string().to_lowercase())
                    .unwrap_or_default();
                match c.as_str() {
                    "+" => self.run(ZoomIn, t),
                    "-" => self.run(ZoomOut, t),
                    "a" => once(Full),
                    "b" => once(Fit),
                    "v" => once(Fill),
                    "x" => once(FitWidth),
                    "y" => once(FitHeight),
                    "k" => once(Lock),
                    "d" => once(PhotoText),
                    "l" => once(if shift { RotateRight } else { RotateLeft }),
                    "c" => once(Crop),
                    "r" => once(if shift { Canvas } else { Resize }),
                    "j" => once(Retouch),
                    "n" => once(Draw),
                    "s" => once(if shift { SaveAll } else { Save }),
                    "u" => once(History),
                    "z" => once(Revert),
                    "p" => once(Play),
                    "m" if self.is_film() => once(Mute),
                    "m" => once(if shift { FlipDown } else { FlipAcross }),
                    "e" => once(if shift { Auto } else { Adjust }),
                    "w" => once(OpenWith),
                    "t" if shift && self.is_film() => once(NextSound),
                    "t" if self.is_video() => once(NextSubtitles),
                    "t" => once(Slideshow),
                    "g" => once(Grid),
                    "i" => once(PinRight),
                    "f" => once(Leave),
                    "?" | "h" => once(Help),
                    _ => {}
                }
            }
        }
    }

    pub fn key_up(&'static self, _e: &NSEvent) {
        if self.m.borrow().holding {
            self.end_holding();
            self.arm();
        }
    }

    fn escape(&'static self) {
        if !self.ui.help.view.isHidden() {
            return self.ui.help.view.setHidden(true);
        }
        let holding = self.m.borrow().pointer.is_holding();
        if holding {
            let a = self.m.borrow_mut().pointer.cancel();
            return self.act(a, 0.0);
        }
        // The short video of a photo was started on purpose and ends first. A video file plays
        // by itself and is left like a photo.
        if self.is_playing() && !self.is_film() {
            return self.end_video(None);
        }
        if self.stop_slides() {
            return;
        }
        // With no photo there are no panels on the screen, and the key must not be spent on them.
        let empty = self.m.borrow().list.is_empty();
        if self.is_adjusting() {
            self.end_adjust();
            if !empty {
                return;
            }
        }
        if self.ui.history.slide.open.get() {
            return self.toggle_history();
        }
        let closed = !empty && {
            let mut m = self.m.borrow_mut();
            // In an ordinary window the thumbnails are a part of it.
            if m.windowed {
                m.panels.close_hot()
            } else if m.film_current() {
                // Only the thumbnails can be on screen, the other panels wait for a photo.
                let pinned = m.panels.is_pinned(Edge::Top);
                if pinned {
                    m.panels.toggle_pin(Edge::Top);
                }
                m.panels.close_hot() | pinned
            } else {
                m.panels.close_all()
            }
        };
        if closed {
            return self.sync_panels();
        }
        if cfg!(feature = "selftest") {
            return self.leave();
        }
        NSApplication::sharedApplication(self.mtm).terminate(None);
    }

    // ---- Mouse ------------------------------------------------------------------------------------

    fn at(&self, e: &NSEvent) -> Point {
        ui::point(self.ui.stage.convertPoint_fromView(e.locationInWindow(), None))
    }

    /// A place in the stage as pixels of the image area.
    fn image_pixels(&self, p: Point) -> Point {
        let top = self.m.borrow().display.as_ref().map_or(0.0, |d| d.image_top);
        self.pixels(Point::new(p.x, p.y - top))
    }

    fn pixels(&self, p: Point) -> Point {
        let k = self.m.borrow().display.as_ref().map_or(1.0, |d| d.scale);
        Point::new(p.x * k, p.y * k)
    }

    /// After a change of the window the system may not report the mouse for a while, and panels
    /// would not open. Until its events come, the cursor is looked for.
    fn look_for_mouse(&'static self) {
        self.moves.set((now(), 0));
        self.look.set(Some((now(), now())));
        // Where the cursor rests now, so that the first change is known to be a movement.
        if let Some(p) = self.cursor_place(false).filter(|_| !self.m.borrow().windowed) {
            self.pointer_at(now(), p, NSEvent::pressedMouseButtons() != 0);
        }
        self.arm();
    }

    /// Nobody sees the window any more.
    /// The window got the keyboard or lost it, perhaps in the middle of something else.
    pub fn key_changed(&'static self) {
        after(0.05, |a| {
            if !a.has_keyboard() {
                a.look_under(None);
            }
            a.sync_preview();
        });
    }

    pub fn out_of_sight(&'static self) {
        self.stop_slides();
        self.stop_video();
        self.sync_preview();
    }

    fn look(&'static self) {
        let t = now();
        let Some((start, _)) = self.look.get() else { return };
        let full = {
            let m = self.m.borrow();
            m.visible && !m.windowed
        };
        // One event may be a late one from the time before.
        let reported = self.moves.get().1 >= 3;
        if t > start + 20.0 || !full || reported || !self.has_keyboard() {
            return self.look.set(None);
        }
        let at = self.cursor_place(true);
        let moved = at.is_some_and(|p| p != self.m.borrow().cursor);
        let wait = match t - start {
            _ if moved => 0.016,
            s if s < 3.0 => 0.05,
            _ => 0.25,
        };
        self.look.set(Some((start, t + wait)));
        if let Some(p) = at.filter(|_| moved) {
            self.pointer_at(t, p, NSEvent::pressedMouseButtons() != 0);
            self.hover_tip(p);
        }
    }

    fn has_keyboard(&self) -> bool {
        #[cfg(feature = "selftest")]
        if crate::selftest::hidden() {
            return true;
        }
        self.ui.window.isKeyWindow()
    }

    /// The cursor over our window, with `key` only when nothing else has the keyboard.
    fn cursor_place(&self, key: bool) -> Option<Point> {
        #[cfg(feature = "selftest")]
        if crate::selftest::hidden() {
            return crate::selftest::CURSOR.get();
        }
        let w = &self.ui.window;
        let at = NSEvent::mouseLocation();
        if key && !self.has_keyboard() || !ui::from_ns(w.frame()).contains(ui::point(at)) {
            return None;
        }
        let p = w.convertPointFromScreen(at);
        Some(ui::point(self.ui.stage.convertPoint_fromView(p, None)))
    }

    /// Shows the help of the control at `p` a moment later.
    pub fn hover_tip(&'static self, p: Point) {
        let stage = &self.ui.stage;
        let at = stage.convertPoint_toView(NSPoint::new(p.x, p.y), None);
        if let Some((wait, turn)) = self.ui.tip.over(stage.hitTest(at), stage, now()) {
            after(wait, move |a| a.ui.tip.show(turn, &a.ui.stage));
        }
    }

    pub fn hide_tip(&self) {
        self.ui.tip.hide(now());
    }

    pub fn mouse_moved(&'static self, e: &NSEvent) {
        let (since, n) = self.moves.get();
        if e.r#type() == NSEventType::MouseMoved && e.timestamp() > since {
            self.moves.set((since, n.saturating_add(1)));
        }
        self.hover_tip(self.at(e));
        self.look_under(Some(self.at(e)));
        self.stir_film();
        self.pointer_at(e.timestamp(), self.at(e), NSEvent::pressedMouseButtons() != 0);
        self.ui
            .top
            .strip
            .set_hover(self.ui.top.slide.open.get().then(|| e.locationInWindow()));
    }

    pub fn pointer_at(&'static self, t: f64, p: Point, button: bool) {
        if self.is_in_studio() {
            self.m.borrow_mut().cursor = p;
            return self.studio_cursor(p);
        }
        if self.m.borrow().grid || self.is_cropping() {
            self.m.borrow_mut().cursor = p;
            return self.crop_cursor(p);
        }
        let frame = self.hot_frame();
        let changed = {
            let mut m = self.m.borrow_mut();
            let m = &mut *m;
            m.cursor = p;
            m.panels.mouse_moved(t, p, button, frame, &m.cfg)
        };
        if changed {
            self.sync_panels();
        } else {
            self.sync_cursor();
            self.arm();
        }
    }

    pub fn mouse_left(&'static self) {
        // The event may still carry the last position inside.
        let w = &self.ui.window;
        let p = w.convertPointFromScreen(NSEvent::mouseLocation());
        let p = ui::point(self.ui.stage.convertPoint_fromView(p, None));
        let opened = {
            let mut m = self.m.borrow_mut();
            let m = &mut *m;
            m.cursor = Point::new(-1.0, -1.0);
            let photo = !m.grid && m.is_free() && !m.list.is_empty();
            let p = if photo { p } else { Point::new(0.0, 0.0) };
            m.panels.mouse_left(now(), p, &m.cfg)
        };
        if opened {
            self.sync_panels();
        }
        self.draw_studio();
        self.look_under(None);
        self.ui.top.strip.set_hover(None);
        self.ui.tip.leave(now());
        self.arm();
    }

    pub fn mouse_down(&'static self, e: &NSEvent) {
        let p = self.at(e);
        self.pointer_at(e.timestamp(), p, true);
        if !self.ui.help.view.isHidden() {
            return self.ui.help.view.setHidden(true);
        }
        if self.stop_slides() {
            return;
        }
        if self.is_cropping() {
            return self.crop_down(p);
        }
        if self.is_in_studio() {
            let option = e.modifierFlags().contains(NSEventModifierFlags::Option);
            return self.studio_down(p, option, e.clickCount());
        }
        if self.m.borrow().grid {
            // The bar and gaps between the views; the photo is covered.
            return;
        }
        let hot = self.m.borrow_mut().panels.close_hot();
        if hot {
            // This click only put the panel away.
            return self.sync_panels();
        }
        if self.m.borrow().shown.is_none() {
            return;
        }
        let at = self.image_pixels(p);
        {
            let mut m = self.m.borrow_mut();
            let whole = !m.view.is_zoomed();
            let slop = m.cfg.click_slop * m.display.as_ref().map_or(1.0, |d| d.scale);
            m.pointer.down(e.timestamp(), at, whole, slop);
        }
        self.arm();
    }

    pub fn mouse_dragged(&'static self, e: &NSEvent) {
        let p = self.at(e);
        if self.is_cropping() {
            return self.crop_drag(p);
        }
        if self.is_in_studio() {
            let shift = e.modifierFlags().contains(NSEventModifierFlags::Shift);
            return self.studio_drag(p, shift);
        }
        let at = self.image_pixels(p);
        let act = {
            let mut m = self.m.borrow_mut();
            let m = &mut *m;
            m.cursor = p;
            m.pointer.moved(e.timestamp(), at, &m.cfg)
        };
        self.act(act, e.timestamp());
        self.sync_cursor();
    }

    pub fn mouse_up(&'static self, e: &NSEvent) {
        if self.is_cropping() {
            self.crop_up();
            return self.crop_cursor(self.at(e));
        }
        if self.is_in_studio() {
            self.studio_up();
            return self.studio_cursor(self.at(e));
        }
        let act = {
            let mut m = self.m.borrow_mut();
            let m = &mut *m;
            m.pointer.up(e.timestamp(), &m.cfg)
        };
        self.act(act, e.timestamp());
        self.pointer_at(e.timestamp(), self.at(e), false);
    }

    fn act(&'static self, a: pointer::Act, event: f64) {
        match a {
            pointer::Act::None => {}
            pointer::Act::Click(p) => {
                let z = {
                    let mut m = self.m.borrow_mut();
                    m.view.toggle_detail(p);
                    percent(m.view.zoom())
                };
                self.view_changed(event);
                self.hud(&z);
            }
            pointer::Act::Hold(p) => {
                self.m.borrow_mut().view.loupe(p);
                self.view_moving(event);
            }
            pointer::Act::HoldEnd => {
                self.m.borrow_mut().view.fit();
                self.view_changed(event);
            }
            pointer::Act::Pan { dx, dy } => {
                self.m.borrow_mut().view.pan(dx, dy);
                self.view_moving(event);
            }
        }
    }

    pub fn right_down(&'static self, e: &NSEvent) {
        // A command from the menu belongs to the photo that was clicked.
        self.stop_slides();
        self.pointer_at(e.timestamp(), self.at(e), true);
        self.m.borrow_mut().zoomed_with_right = false;
    }

    pub fn right_up(&'static self, e: &NSEvent) {
        let zoomed = std::mem::replace(&mut self.m.borrow_mut().zoomed_with_right, false);
        if !zoomed {
            let menu = menu::context_menu(self.mtm);
            let p = self.ui.stage.convertPoint_fromView(e.locationInWindow(), None);
            menu.popUpMenuPositioningItem_atLocation_inView(None, p, Some(&self.ui.stage));
        }
        self.pointer_at(now(), self.at(e), false);
    }

    pub fn other_down(&'static self, e: &NSEvent) {
        match e.buttonNumber() {
            3 => self.run(Command::Prev, e.timestamp()),
            4 => self.run(Command::Next, e.timestamp()),
            _ => {}
        }
    }

    pub fn scroll(&'static self, e: &NSEvent) {
        let right = NSEvent::pressedMouseButtons() & 2 != 0;
        let mods = e
            .modifierFlags()
            .intersects(NSEventModifierFlags::Command | NSEventModifierFlags::Control);
        let none = NSEventPhase::None;
        let s = ScrollEvent {
            dx: e.scrollingDeltaX(),
            dy: e.scrollingDeltaY(),
            precise: e.hasPreciseScrollingDeltas(),
            gesture: e.phase() != none || e.momentumPhase() != none,
            began: e.phase() == NSEventPhase::Began,
            momentum: e.momentumPhase() != none,
            inverted: e.isDirectionInvertedFromDevice(),
            modifier: right || mods,
            time: e.timestamp(),
        };
        self.scrolled(s, right, self.at(e), e.timestamp());
    }

    pub fn scrolled(&'static self, s: ScrollEvent, right: bool, p: Point, t: f64) {
        let at = self.image_pixels(p);
        let act = {
            let mut m = self.m.borrow_mut();
            let m = &mut *m;
            if m.grid || m.list.is_empty() || m.pointer.is_holding() {
                return;
            }
            let can_pan = m.shown.is_some() && m.view.can_pan();
            m.zoomed_with_right |= right;
            let act = m.scroller.handle(s, can_pan, &m.cfg);
            match act {
                // Another image would throw the rectangle away.
                scroll::Act::Step(n) if !m.is_free() => {
                    if s.gesture {
                        scroll::Act::None
                    } else {
                        scroll::Act::Notch(-n)
                    }
                }
                a => a,
            }
        };
        match act {
            scroll::Act::None => {}
            scroll::Act::Step(n) => {
                let fast = t - std::mem::replace(&mut self.m.borrow_mut().wheel_at, t) < 0.12;
                // Unlike a held key, every notch is a decision and none may be dropped.
                self.advance(n > 0, fast, t);
            }
            scroll::Act::Pan { dx, dy } => {
                let d = self.pixels(Point::new(dx, dy));
                self.m.borrow_mut().view.pan(d.x, d.y);
                self.view_moving(t);
            }
            scroll::Act::Notch(n) => self.zoom_at(t, true, |v| v.zoom_step(n, at)),
            scroll::Act::Zoom(f) => self.zoom_at(t, false, |v| v.zoom_by(f, at)),
        }
    }

    fn zoom_at(&'static self, t: f64, single: bool, f: impl FnOnce(&mut Viewport)) {
        let z = {
            let mut m = self.m.borrow_mut();
            if m.shown.is_none() {
                return;
            }
            f(&mut m.view);
            percent(m.view.zoom())
        };
        if single {
            self.view_changed(t)
        } else {
            self.view_moving(t)
        }
        self.hud(&z);
    }

    pub fn magnify(&'static self, e: &NSEvent) {
        let (at, f) = (self.image_pixels(self.at(e)), 1.0 + e.magnification());
        if f > 0.1 && !self.m.borrow().grid {
            self.zoom_at(e.timestamp(), false, |v| v.zoom_by(f, at));
        }
    }

    pub fn smart_magnify(&'static self, e: &NSEvent) {
        if self.m.borrow().grid {
            return;
        }
        let at = self.image_pixels(self.at(e));
        self.zoom_at(e.timestamp(), true, |v| v.toggle_detail(at));
    }

    fn slider_moved(&'static self, v: f64) {
        self.zoom_at(0.0, false, |view| {
            let (z, c) = (view.zoom_for_slider(v), view.screen().center());
            view.zoom_to(z, c);
        });
    }

    /// Navigator: moves the given place of the image to the middle.
    pub fn look_at(&'static self, u: f64, v: f64) {
        {
            let mut m = self.m.borrow_mut();
            let (r, c) = (m.view.image_rect(), m.view.screen().center());
            m.view.pan(
                c.x - (r.x + u.clamp(0.0, 1.0) * r.w),
                c.y - (r.y + v.clamp(0.0, 1.0) * r.h),
            );
        }
        self.view_moving(0.0);
    }
}

/// Called on a background thread, the first access may ask for permission.
fn watch_folder(dir: &Path) -> Option<notify::RecommendedWatcher> {
    let waiting = Arc::new(AtomicBool::new(false));
    files::watch(dir, move || {
        if !waiting.swap(true, Ordering::AcqRel) {
            let w = waiting.clone();
            on_main(move |a| {
                w.store(false, Ordering::Release);
                a.folder_event();
            });
        }
    })
}

fn found(p: &Path) -> FoundFile {
    FoundFile::read(p)
}

fn reduce_motion() -> bool {
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

// ---- Application delegate ------------------------------------------------------------------------

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SvifDelegate"]
    pub struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSApplicationDelegate for Delegate {
        /// Comes before the launch is finished when the application was started by a file.
        #[unsafe(method(application:openURLs:))]
        fn open_urls(&self, _a: &NSApplication, urls: &NSArray<NSURL>) {
            let paths: Vec<PathBuf> = urls.iter().filter_map(|u| files::path(&u)).collect();
            start(self.mtm());
            with(|a| a.open(paths));
        }

        #[unsafe(method(applicationDidFinishLaunching:))]
        fn launched(&self, _n: &NSNotification) {
            start(self.mtm());
            let paths = arguments();
            with(|a| {
                #[cfg(feature = "selftest")]
                if crate::selftest::start(a) {
                    return;
                }
                if !paths.is_empty() {
                    a.open(paths);
                } else {
                    a.come_back();
                }
            });
        }

        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopen(&self, _a: &NSApplication, _v: bool) -> bool {
            with(|a| a.come_back());
            false
        }

        #[unsafe(method(applicationDidBecomeActive:))]
        fn active(&self, _n: &NSNotification) {
            // Opening a file activates first and hands the file over a moment later.
            with(|a| {
                a.apply_blur();
                a.sync_preview();
            });
            after(0.1, |a| {
                if a.m.borrow().visible {
                    a.look_for_mouse();
                    a.relist()
                } else {
                    a.come_back()
                }
            });
            // The photo comes first.
            after(1.5, |a| a.watch_updates());
            after(5.0, |a| a.clean_memory());
            after(8.0, |a| {
                let t = a.thumbs.clone();
                // Turned off in the file, or something was written while it was turned off.
                let off = (!a.cfg(|c| c.thumbnail_cache)).then(|| thumbnails_path(&a.settings));
                in_background(move || match off {
                    Some(dir) => crate::thumbcache::remove_all(&dir),
                    None => t.clean_cache(),
                });
            });
        }

        #[unsafe(method(applicationDidResignActive:))]
        fn inactive(&self, _n: &NSNotification) {
            with(|a| {
                a.cancel_input();
                a.look_under(None);
                a.sync_preview();
            });
        }

        #[unsafe(method(applicationDidHide:))]
        fn hidden(&self, _n: &NSNotification) {
            with(|a| a.out_of_sight());
        }

        #[unsafe(method(applicationDidChangeScreenParameters:))]
        fn screens(&self, _n: &NSNotification) {
            with(|a| a.screens_changed());
        }

        #[unsafe(method(applicationSupportsSecureRestorableState:))]
        fn restorable(&self, _a: &NSApplication) -> bool {
            true
        }

        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _a: &NSApplication) -> NSApplicationTerminateReply {
            if with(|a| a.may_quit()).unwrap_or(true) {
                NSApplicationTerminateReply::TerminateNow
            } else {
                NSApplicationTerminateReply::TerminateCancel
            }
        }

        #[unsafe(method(applicationWillTerminate:))]
        fn terminating(&self, _n: &NSNotification) {
            // Nothing that is put off runs any more.
            with(|a| {
                a.stop_video();
                a.keep_film_sound();
            });
            NSApplication::sharedApplication(self.mtm()).setPresentationOptions(NSApplicationPresentationOptions::empty());
        }
    }

    impl Delegate {
        #[unsafe(method(svifCommand:))]
        fn command(&self, sender: &AnyObject) {
            let tag: isize = unsafe { msg_send![sender, tag] };
            if let Some(c) = Command::from_tag(tag) {
                with(|a| {
                    a.hide_tip();
                    a.run(c, 0.0);
                    // The system flipped the button by itself, put it back in line.
                    a.sync_panels();
                    a.sync_bottom();
                });
            }
        }

        #[unsafe(method(svifFilmPlace:))]
        fn film_place(&self, sender: &NSSlider) {
            let v = sender.doubleValue() / ui::film::STEPS;
            // The last one comes when the button goes up.
            let last = NSApplication::sharedApplication(self.mtm())
                .currentEvent()
                .is_some_and(|e| e.r#type() == NSEventType::LeftMouseUp);
            with(|a| a.film_slider(v, last));
        }

        #[unsafe(method(svifFilmVolume:))]
        fn film_volume(&self, sender: &NSSlider) {
            let v = sender.doubleValue();
            // It shows nothing while the sound is off, any place on it turns the sound on.
            with(|a| a.film_sound(Some(v), (v > 0.0).then_some(false)));
        }

        #[unsafe(method(svifZoom:))]
        fn zoom(&self, sender: &NSSlider) {
            let v = sender.doubleValue();
            with(|a| a.slider_moved(v));
        }

        #[unsafe(method(svifAdjust:))]
        fn adjust(&self, sender: &NSSlider) {
            // The last call of a drag comes with the release of the button. Keys and VoiceOver
            // make steps of their own.
            let e = NSApplication::sharedApplication(self.mtm()).currentEvent();
            let moving = e.is_some_and(|e| {
                matches!(e.r#type(), NSEventType::LeftMouseDown | NSEventType::LeftMouseDragged)
            });
            let (tag, v) = (sender.tag(), sender.doubleValue());
            with(|a| a.slider_changed(tag, v, !moving));
        }

        #[unsafe(method(svifAdjustReset:))]
        fn adjust_reset(&self, sender: &NSButton) {
            let tag = sender.tag();
            with(|a| a.slider_reset(tag));
        }

        #[unsafe(method(svifHistory:))]
        fn history(&self, sender: &NSButton) {
            let tag = sender.tag();
            with(|a| {
                a.hide_tip();
                a.go_to_step(tag.max(0) as usize);
                // The system flipped the button by itself, put it back in line.
                a.sync_history();
            });
        }

        /// The usual window, with the notice that the license of FFmpeg asks for.
        #[unsafe(method(svifAbout:))]
        fn about(&self, _sender: &AnyObject) {
            let (version, license) = crate::media::ffmpeg();
            let text = format!("{}\nFFmpeg {version}, {license}", tr().uses_ffmpeg);
            let text = NSAttributedString::from_nsstring(&ns(&text));
            let options = NSDictionary::<NSString, AnyObject>::from_slices(
                &[unsafe { NSAboutPanelOptionCredits }],
                &[&*text as &AnyObject],
            );
            let app = NSApplication::sharedApplication(self.mtm());
            unsafe { app.orderFrontStandardAboutPanelWithOptions(&options) };
        }

        /// The licenses of everything inside, they are files of the application.
        #[unsafe(method(svifLicenses:))]
        fn licenses(&self, _sender: &AnyObject) {
            let file = NSBundle::mainBundle()
                .resourceURL()
                .and_then(|u| u.URLByAppendingPathComponent(ns_string!("THIRD_PARTY_LICENSES.txt")));
            let found = file.is_some_and(|f| {
                f.path().is_some_and(|p| std::path::Path::new(&p.to_string()).exists())
                    && NSWorkspace::sharedWorkspace().openURL(&f)
            });
            if !found {
                with(|a| a.hud(tr().no_licenses));
            }
        }

        #[unsafe(method(svifTypesAll:))]
        fn types_all(&self, sender: &NSButton) {
            let tag = sender.tag();
            with(|a| a.choose_types(tag));
        }

        #[unsafe(method(svifTrack:))]
        fn track(&self, sender: &NSMenuItem) {
            let tag = sender.tag();
            with(|a| a.choose_track(tag));
        }

        #[unsafe(method(svifOpenWith:))]
        fn open_with(&self, sender: &NSMenuItem) {
            let tag = sender.tag();
            with(|a| a.open_with(tag));
        }

        #[unsafe(method(svifGridSize:))]
        fn grid_size(&self, sender: &NSSlider) {
            let v = sender.doubleValue();
            with(|a| a.set_grid_size(v));
        }

        #[unsafe(method(svifSearch:))]
        fn search(&self, sender: &NSSearchField) {
            let s = sender.stringValue().to_string();
            with(|a| a.set_search(s));
        }

        /// Enter, the down arrow and Esc leave the search field.
        #[unsafe(method(control:textView:doCommandBySelector:))]
        fn search_command(&self, c: &NSControl, t: &NSTextView, s: objc2::runtime::Sel) -> bool {
            if with(|a| a.is_typed_in(c)) == Some(true) {
                with(|a| a.typing_command(t, s)).unwrap_or(false)
            } else {
                let clear = s == sel!(cancelOperation:);
                let leave = clear || s == sel!(insertNewline:) || s == sel!(moveDown:);
                if leave {
                    with(|a| a.end_search(clear));
                }
                leave
            }
        }

        /// The field over the photo grows with its text.
        #[unsafe(method(controlTextDidChange:))]
        fn text_changed(&self, _n: &NSNotification) {
            with(|a| a.typed());
        }

        #[unsafe(method(svifToolSize:))]
        fn tool_size(&self, sender: &NSSlider) {
            let e = NSApplication::sharedApplication(self.mtm()).currentEvent();
            let moving = e.is_some_and(|e| {
                matches!(e.r#type(), NSEventType::LeftMouseDown | NSEventType::LeftMouseDragged)
            });
            let v = sender.doubleValue();
            with(|a| a.tool_size_changed(v, !moving));
        }

        #[unsafe(method(svifCropSize:))]
        fn crop_size(&self, sender: &NSMenuItem) {
            with(|a| a.crop_size(sender.tag()));
        }

        #[unsafe(method(svifLanguage:))]
        fn language(&self, sender: &NSMenuItem) {
            menu::choose_language(sender.tag());
            with(|a| a.message(tr().language_later, false));
        }

        #[unsafe(method(validateMenuItem:))]
        fn validate(&self, i: &NSMenuItem) -> bool {
            if [sel!(svifOpenWith:), sel!(svifTrack:), sel!(svifAbout:), sel!(svifLicenses:)].iter().any(|s| i.action() == Some(*s)) {
                true
            } else if i.action() == Some(sel!(svifLanguage:)) {
                menu::mark_language(i);
                true
            } else {
                with(|a| a.validate(i)).unwrap_or(true)
            }
        }
    }
);

/// Receiver of all commands.
pub fn target(mtm: MainThreadMarker) -> &'static AnyObject {
    DELEGATE.with(|d| {
        let d = d.get_or_init(|| unsafe { msg_send![Delegate::alloc(mtm), init] });
        // It lives in a thread local of the main thread and is never replaced.
        unsafe { &*(Retained::as_ptr(d) as *const AnyObject) }
    })
}

/// Copy, paste and the like for text in a sheet or a panel. The menu gives those keys to the photo,
/// and a text outside the main window would never get them.
fn text_key(mtm: MainThreadMarker, e: &NSEvent) -> bool {
    let app = NSApplication::sharedApplication(mtm);
    let Some(key) = app.keyWindow() else {
        return false;
    };
    let main = with(|a| Retained::as_ptr(&a.ui.window) as *const AnyObject);
    if main.is_none_or(|w| w == Retained::as_ptr(&key) as *const AnyObject) {
        return false;
    }
    let mods = e.modifierFlags() & NSEventModifierFlags::DeviceIndependentFlagsMask;
    let extra = NSEventModifierFlags::Control | NSEventModifierFlags::Option;
    if !mods.contains(NSEventModifierFlags::Command) || mods.intersects(extra) {
        return false;
    }
    let shift = mods.contains(NSEventModifierFlags::Shift);
    let typed = e
        .charactersIgnoringModifiers()
        .map(|s| s.to_string().to_lowercase());
    let action = match (typed.as_deref(), shift) {
        (Some("c"), false) => sel!(copy:),
        (Some("x"), false) => sel!(cut:),
        (Some("v"), false) => sel!(paste:),
        (Some("a"), false) => sel!(selectAll:),
        (Some("z"), false) => sel!(undo:),
        (Some("z"), true) => sel!(redo:),
        _ => return false,
    };
    // Nobody takes it: the key goes on as before.
    unsafe { app.sendAction_to_from(action, None, None) }
}

fn serve_text_keys(mtm: MainThreadMarker) {
    let block = RcBlock::new(move |e: NonNull<NSEvent>| -> *mut NSEvent {
        // The event lives for the whole call.
        if text_key(mtm, unsafe { e.as_ref() }) {
            std::ptr::null_mut()
        } else {
            e.as_ptr()
        }
    });
    // It serves until the application ends.
    let monitor =
        unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &block) };
    std::mem::forget(monitor);
}

fn start(mtm: MainThreadMarker) {
    if APP.with(|a| a.get().is_some()) {
        return;
    }
    serve_text_keys(mtm);
    let Some(gpu) = Gpu::new() else {
        let a = NSAlert::new(mtm);
        a.setMessageText(&ns(tr().needs_metal));
        a.runModal();
        std::process::exit(1);
    };
    let app = Box::leak(Box::new(App::new(mtm, gpu)));
    APP.with(|a| {
        let _ = a.set(app);
    });
}

/// What the self test needs to see.
#[cfg(feature = "selftest")]
impl App {
    pub fn probe(&self) -> Probe {
        let m = self.m.borrow();
        Probe {
            shown: m.shown.as_ref().map(|s| s.key),
            current: m.list.current().map(|c| c.id),
            name: m.list.current().map(|c| c.name()).unwrap_or_default(),
            index: m.list.index(),
            len: m.list.len(),
            visible: m.visible,
            failed: m.failed,
            refined: m.refined.is_some(),
            zoom: m.view.zoom(),
            open: Edge::ALL.map(|e| m.panels.is_open(e)),
            window: self.ui.window.windowNumber(),
            windowed: m.windowed,
            grid: m.grid,
            size: m.view.image(),
            text: !self.ui.text.view.isHidden(),
            frame: ui::from_ns(self.ui.window.frame()),
            display: m.display.as_ref().map(|d| (d.frame, d.scale, d.safe_top)),
            panel: self.slides().map(|s| s.1.frame()),
            used: self.loader.used(),
        }
    }
    pub fn strip(&self) -> &crate::ui::top::StripView {
        &self.ui.top.strip
    }
    pub fn film_bar_for_test(&self) -> (bool, bool, String, f64) {
        self.ui.film.state()
    }
    pub fn film_sound_for_test(&self) -> (f64, bool) {
        self.cfg(|c| (c.video_volume, c.video_muted))
    }
    pub fn is_cropping_for_test(&self) -> bool {
        self.is_cropping()
    }
    pub fn motion_for_test(&self) -> (bool, bool, NSRect) {
        self.ui.motion.state()
    }
    pub fn tip_for_test(&self) -> Option<(String, Rect)> {
        self.ui.tip.state()
    }
    /// How many controls there are and which have no help.
    pub fn helpless(&self) -> (usize, Vec<String>) {
        let (mut found, mut seen) = (vec![], 0);
        ui::tip::without_help(&self.ui.stage, &mut found, &mut seen);
        (seen, found)
    }
    pub fn resize_for_test(&self, w: f64, h: f64) {
        self.ui.window.setContentSize(NSSize::new(w, h));
    }
    pub fn empty(&self) -> bool {
        !self.ui.empty.view.isHidden()
    }
    pub fn samples(&self) -> Vec<crate::canvas::Sample> {
        std::mem::take(
            &mut *self
                .canvas
                .samples
                .as_ref()
                .expect("on in this build")
                .lock()
                .unwrap(),
        )
    }
}

#[cfg(feature = "selftest")]
#[derive(Debug, Clone)]
pub struct Probe {
    pub shown: Option<Key>,
    pub current: Option<FileId>,
    pub name: String,
    pub index: usize,
    pub len: usize,
    pub visible: bool,
    pub failed: bool,
    pub refined: bool,
    pub zoom: f64,
    pub open: [bool; 4],
    pub window: isize,
    pub windowed: bool,
    pub grid: bool,
    pub size: Size,
    pub text: bool,
    pub frame: Rect,
    pub display: Option<(Rect, f64, f64)>,
    pub panel: [Rect; 4],
    pub used: u64,
}

/// Files given on the command line. The system only delivers those from Finder.
fn arguments() -> Vec<PathBuf> {
    std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .filter(|p| p.exists())
        .collect()
}

pub fn run() {
    let mtm = MainThreadMarker::new().expect("main runs on the main thread");
    menu::use_language();
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    #[cfg(feature = "selftest")]
    if crate::selftest::hidden() {
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    }
    app.setAppearance(NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }).as_deref());
    target(mtm);
    DELEGATE.with(|d| app.setDelegate(d.get().map(|d| ProtocolObject::from_ref(&**d))));
    app.setMainMenu(Some(&menu::main_menu(mtm)));
    app.run();
}
