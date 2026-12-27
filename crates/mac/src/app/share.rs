//! What leaves the viewer: slideshow, the image on the clipboard, printing, other applications.

use super::*;
use crate::save::Work;
use crate::ui::widgets::more;
use objc2::{AnyThread, DefinedClass};
use objc2_core_foundation::{CFMutableData, CFRetained};
use objc2_core_graphics::CGImage;
use objc2_uniform_type_identifiers::UTType;

/// Finished pictures never change, so another thread may take them over.
struct Sent<T>(T);
unsafe impl<T> Send for Sent<T> {}
impl<T> Sent<T> {
    fn take(self) -> T {
        self.0
    }
}

/// Free place around a printed photo, in points.
const MARGIN: f64 = 18.0;
/// Tag of the last item in the menu with applications.
pub const OTHER: isize = 100_000;

define_class!(
    /// One page with one picture, for any paper chosen in the print dialog.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "SvifPage"]
    #[ivars = Retained<NSImage>]
    struct Page;

    impl Page {
        #[unsafe(method(knowsPageRange:))]
        fn pages(&self, range: *mut NSRange) -> bool {
            unsafe { *range = NSRange::new(1, 1) };
            true
        }

        #[unsafe(method(rectForPage:))]
        fn page(&self, _n: isize) -> NSRect {
            if let Some(o) = NSPrintOperation::currentOperation(self.mtm()) {
                self.setFrameSize(o.printInfo().paperSize());
            }
            self.bounds()
        }

        /// The system would centre the paper in what the printer can reach.
        #[unsafe(method(locationOfPrintRect:))]
        fn place(&self, _r: NSRect) -> NSPoint {
            NSPoint::ZERO
        }

        #[unsafe(method(drawRect:))]
        fn draw(&self, _r: NSRect) {
            let paper = self.bounds().size;
            // The printer may need more on one side, the photo stays in the middle anyway.
            let (mut mx, mut my) = (MARGIN, MARGIN);
            if let Some(o) = NSPrintOperation::currentOperation(self.mtm()) {
                let a = o.printInfo().imageablePageBounds();
                mx = mx.max(a.origin.x).max(paper.width - a.origin.x - a.size.width);
                my = my.max(a.origin.y).max(paper.height - a.origin.y - a.size.height);
            }
            let image = self.ivars().size();
            let k = ((paper.width - 2.0 * mx) / image.width).min((paper.height - 2.0 * my) / image.height);
            let (w, h) = (image.width * k, image.height * k);
            self.ivars()
                .drawInRect(ui::rect((paper.width - w) / 2.0, (paper.height - h) / 2.0, w, h));
        }
    }
);

impl Page {
    fn new(mtm: MainThreadMarker, i: &CGImage, paper: NSSize) -> Retained<Self> {
        let image = NSImage::initWithCGImage_size(NSImage::alloc(), i, NSSize::ZERO);
        let v = Self::alloc(mtm).set_ivars(image);
        unsafe { msg_send![super(v), initWithFrame: ui::rect(0.0, 0.0, paper.width, paper.height)] }
    }
}

impl App {
    // ---- Slideshow ----------------------------------------------------------------------------

    pub(super) fn is_sliding(&self) -> bool {
        self.m.borrow().slide_at.is_some()
    }

    pub(super) fn start_slides(&'static self) {
        if self.m.borrow().windowed {
            self.toggle_window();
        }
        self.end_adjust();
        self.stop_video();
        self.cancel_input();
        {
            let mut m = self.m.borrow_mut();
            m.panels.close_all();
            m.slide_at = Some(now() + m.cfg.slideshow_time);
        }
        self.ui.help.view.setHidden(true);
        self.sync_panels();
        // Otherwise the display would go to sleep in the middle.
        let awake = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
            NSActivityOptions::IdleDisplaySleepDisabled | NSActivityOptions::UserInitiated,
            &ns(tr().slideshow),
        );
        *self.awake.borrow_mut() = Some(awake);
        NSCursor::setHiddenUntilMouseMoves(true);
        self.message(tr().slideshow_on, false);
        self.arm();
    }

    /// Returns false when there was no slideshow.
    pub(super) fn stop_slides(&'static self) -> bool {
        if self.m.borrow_mut().slide_at.take().is_none() {
            return false;
        }
        if let Some(a) = self.awake.borrow_mut().take() {
            unsafe { NSProcessInfo::processInfo().endActivity(&a) };
        }
        self.sync_motion();
        // The history comes back.
        self.sync_panels();
        self.sync_autoplay();
        true
    }

    pub(super) fn next_slide(&'static self) {
        let ready = {
            let mut m = self.m.borrow_mut();
            let current = m.list.current().map(|c| c.id);
            let ready = m.failed || m.shown.as_ref().map(|s| s.key.0) == current;
            let wait = if ready { m.cfg.slideshow_time } else { 0.2 };
            m.slide_at = Some(now() + wait);
            ready
        };
        if ready {
            self.advance(true, false, 0.0);
        }
        self.arm();
    }

    // ---- Clipboard and printing -----------------------------------------------------------------

    /// The photo on screen as it is at this moment.
    fn current_work(&self) -> Option<Work> {
        let m = self.m.borrow();
        let c = m.list.current()?;
        Some(m.work(&c.file.path, m.edit(c.id)))
    }

    /// The picture itself with its changes, for pasting into a letter or another editor.
    pub(super) fn copy_image(&'static self) {
        let Some(w) = self.current_work() else {
            return;
        };
        self.message(tr().copying, false);
        // Whatever is copied meanwhile, here or elsewhere, is newer and stays.
        let count = NSPasteboard::generalPasteboard().changeCount();
        let turn = self.copies.get() + 1;
        self.copies.set(turn);
        self.copy_work(w, turn, count);
    }

    fn copy_work(&'static self, w: Work, turn: u32, count: isize) {
        let newer =
            move |a: &App| a.copies.get() != turn || NSPasteboard::generalPasteboard().changeCount() != count;
        if self.heals(&w) {
            return self.once_healed(move |a| a.copy_work(w, turn, count));
        }
        if newer(self) {
            return;
        }
        let w = self.healed(w);
        let press = self.press();
        in_background(move || {
            let r = crate::save::tiff(&press, &w).map(Sent);
            on_main(move |a| match r {
                Ok(_) if newer(a) => {}
                Ok(d) => a.put_image(d.take()),
                Err(e) => {
                    a.message(&e, false);
                    a.look_again(w.from);
                }
            });
        });
    }

    fn put_image(&'static self, d: CFRetained<CFMutableData>) {
        #[cfg(feature = "selftest")]
        {
            // The clipboard belongs to the user.
            crate::selftest::COPIED.set(d.length() as usize);
        }
        #[cfg(not(feature = "selftest"))]
        {
            let bytes = unsafe { d.as_bytes_unchecked() };
            let board = NSPasteboard::generalPasteboard();
            board.clearContents();
            let ok = board.setData_forType(Some(&NSData::with_bytes(bytes)), unsafe { NSPasteboardTypeTIFF });
            if !ok {
                return self.hud(tr().copy_failed);
            }
        }
        self.hud(tr().image_copied);
    }

    pub(super) fn print(&'static self) {
        if let Some(w) = self.current_work() {
            self.message(tr().printing, false);
            self.print_work(w);
        }
    }

    fn print_work(&'static self, w: Work) {
        if self.heals(&w) {
            return self.once_healed(move |a| a.print_work(w));
        }
        let w = self.healed(w);
        let press = self.press();
        in_background(move || {
            let r = crate::save::picture(&press, &w).map(Sent);
            on_main(move |a| match r {
                Ok(i) => a.print_image(&i.take(), &file_name(&w.from)),
                Err(e) => {
                    a.message(&e, false);
                    a.look_again(w.from);
                }
            });
        });
    }

    /// One page, as large as fits, turned like the photo.
    fn print_image(&'static self, i: &CGImage, name: &str) {
        self.ui.hud.hide(false);
        let info = NSPrintInfo::sharedPrintInfo().copy();
        let wide = CGImage::width(Some(i)) > CGImage::height(Some(i));
        info.setOrientation(if wide {
            NSPaperOrientation::Landscape
        } else {
            NSPaperOrientation::Portrait
        });
        // The view covers the whole paper and keeps the margins itself.
        info.setLeftMargin(0.0);
        info.setRightMargin(0.0);
        info.setTopMargin(0.0);
        info.setBottomMargin(0.0);
        let view = Page::new(self.mtm, i, info.paperSize());
        #[cfg(feature = "selftest")]
        {
            // Into a file, without any question.
            let to = crate::selftest::out().join("print.pdf");
            let url = files::url(&to).expect("a path");
            unsafe {
                info.setJobDisposition(NSPrintSaveJob);
                info.dictionary()
                    .setObject_forKey(&url, ProtocolObject::from_ref(NSPrintJobSavingURL));
            }
        }
        let op = NSPrintOperation::printOperationWithView_printInfo(&view, &info);
        op.setJobTitle(Some(&NSString::from_str(name)));
        if cfg!(feature = "selftest") {
            op.setShowsPrintPanel(false);
            op.setShowsProgressPanel(false);
            if !op.runOperation() {
                self.message(tr().print_failed, false);
            }
            return;
        }
        // The size of the paper is usually the first thing to choose for a photo.
        let panel = op.printPanel();
        panel.setOptions(
            panel.options() | NSPrintPanelOptions::ShowsPaperSize | NSPrintPanelOptions::ShowsOrientation,
        );
        self.cancel_input();
        unsafe {
            op.runOperationModalForWindow_delegate_didRunSelector_contextInfo(
                &self.ui.window,
                None,
                None,
                std::ptr::null_mut(),
            )
        };
    }

    // ---- Other applications -----------------------------------------------------------------------

    /// Those that say they can open the file, the usual one first. Without this one.
    pub fn applications(path: &Path) -> Vec<PathBuf> {
        let Some(u) = files::url(path) else { return vec![] };
        let w = NSWorkspace::sharedWorkspace();
        let me = files::path(&NSBundle::mainBundle().bundleURL());
        let first = w.URLForApplicationToOpenURL(&u);
        let mut all: Vec<PathBuf> = vec![];
        for a in first.into_iter().chain(w.URLsForApplicationsToOpenURL(&u).iter()) {
            if let Some(p) = files::path(&a)
                && Some(&p) != me.as_ref()
                && p.file_stem() != Some("Svif".as_ref())
                && !all.contains(&p)
            {
                all.push(p);
            }
        }
        all
    }

    /// A menu at the cursor.
    pub(super) fn ask_application(&'static self) {
        let Some(path) = self.current_work().map(|w| w.from) else {
            return;
        };
        self.cancel_input();
        let all = App::applications(&path);
        let m = NSMenu::new(self.mtm);
        let add = |name: &str, tag: isize| {
            let i = unsafe {
                m.addItemWithTitle_action_keyEquivalent(
                    &NSString::from_str(name),
                    Some(sel!(svifOpenWith:)),
                    ns_string!(""),
                )
            };
            i.setTag(tag);
            unsafe { i.setTarget(Some(target(self.mtm))) };
            i
        };
        for (i, a) in all.iter().enumerate() {
            let item = add(&files::shown_name(a), i as isize);
            let icon = NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(&a.to_string_lossy()));
            icon.setSize(NSSize::new(16.0, 16.0));
            item.setImage(Some(&icon));
        }
        if !all.is_empty() {
            m.addItem(&NSMenuItem::separatorItem(self.mtm));
        }
        add(&more(tr().open_other), OTHER);
        *self.apps.borrow_mut() = all;
        m.popUpMenuPositioningItem_atLocation_inView(None, NSEvent::mouseLocation(), None);
    }

    pub fn open_with(&'static self, tag: isize) {
        let known = self.apps.borrow().get(tag as usize).cloned();
        if let Some(a) = known {
            return self.open_in(&a);
        }
        let p = NSOpenPanel::openPanel(self.mtm);
        p.setDirectoryURL(files::url(Path::new("/Applications")).as_deref());
        if let Some(t) = UTType::typeWithIdentifier(ns_string!("com.apple.application-bundle")) {
            p.setAllowedContentTypes(&NSArray::from_retained_slice(&[t]));
        }
        p.setPrompt(Some(&ns(tr().open)));
        let panel = p.clone();
        p.beginSheetModalForWindow_completionHandler(
            &self.ui.window,
            &RcBlock::new(move |r: NSModalResponse| {
                let app = panel.URL().and_then(|u| files::path(&u));
                if let Some(a) = app.filter(|_| r == NSModalResponseOK) {
                    with(|s| s.open_in(&a));
                }
            }),
        );
    }

    fn open_in(&'static self, app: &Path) {
        let Some(Work { from: path, edit, .. }) = self.current_work() else {
            return;
        };
        let (Some(file), Some(app)) = (files::url(&path), files::url(app)) else {
            return;
        };
        let done = RcBlock::new(|_: *mut NSRunningApplication, e: *mut NSError| {
            if !e.is_null() {
                on_main(|a| a.message(tr().open_with_failed, false));
            }
        });
        NSWorkspace::sharedWorkspace().openURLs_withApplicationAtURL_configuration_completionHandler(
            &NSArray::from_retained_slice(&[file]),
            &app,
            &NSWorkspaceOpenConfiguration::configuration(),
            Some(&done),
        );
        if !edit.is_empty() {
            self.message(tr().opened_original, false);
        }
    }

    #[cfg(feature = "selftest")]
    pub fn slides_for_test(&'static self, seconds: f64) {
        self.m.borrow_mut().cfg.slideshow_time = seconds;
        self.run(Command::Slideshow, 0.0);
    }

    #[cfg(feature = "selftest")]
    pub fn slides_run(&self) -> bool {
        self.is_sliding()
    }
}
