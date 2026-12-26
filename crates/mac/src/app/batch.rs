//! Saving copies of all changed photos of the folder.

use super::*;
use crate::ui::widgets::more;
use std::collections::VecDeque;
use svif_core::lang::{fill, tr};

/// Names of failed files in the message.
const LISTED: usize = 8;

pub struct Batch {
    todo: VecDeque<PathBuf>,
    /// None is next to the photo.
    dir: Option<PathBuf>,
    count: usize,
    done: usize,
    failed: Vec<String>,
    /// How many the user did not want to wait for.
    left: usize,
    then_quit: bool,
}

impl App {
    pub(super) fn ask_save_all(&'static self) {
        if self.m.borrow().batch.is_some() {
            return self.message(tr().still_saving, false);
        }
        // Another folder may be opened before the answer.
        let files: Vec<PathBuf> = self.m.borrow().changed_here().map(|f| f.path.clone()).collect();
        let n = files.len();
        if n == 0 {
            return self.hud(tr().save_all_nothing);
        }
        let a = NSAlert::new(self.mtm);
        a.setMessageText(&ns(tr().save_all_question));
        a.setInformativeText(&ns(&fill(tr().save_all_note, &[("count", &n)])));
        a.addButtonWithTitle(&ns(tr().save_all_apply));
        a.addButtonWithTitle(&ns(&more(tr().save_all_folder)));
        a.addButtonWithTitle(&ns(tr().cancel))
            .setKeyEquivalent(ns_string!("\u{1b}"));
        self.sheet(&a, move |i| {
            let files = files.clone();
            match i {
                0 => {
                    with(|a| a.save_all(files, None));
                }
                // Once this question is gone.
                1 => after(0.05, move |a| a.choose_for_all(files)),
                _ => {}
            }
        });
    }

    fn choose_for_all(&'static self, all: Vec<PathBuf>) {
        let p = NSOpenPanel::openPanel(self.mtm);
        p.setCanChooseFiles(false);
        p.setCanChooseDirectories(true);
        p.setCanCreateDirectories(true);
        p.setPrompt(Some(&ns(tr().save_all_apply)));
        let dir = self.m.borrow().folder.clone();
        if let Some(u) = dir.and_then(|d| files::url(&d)) {
            p.setDirectoryURL(Some(&u));
        }
        let panel = p.clone();
        let done = RcBlock::new(move |r: NSModalResponse| {
            let dir = panel.URL().and_then(|u| files::path(&u));
            if let Some(d) = dir.filter(|_| r == NSModalResponseOK) {
                with(|a| a.save_all(all.clone(), Some(files::normalize(&d))));
            }
        });
        p.beginSheetModalForWindow_completionHandler(&self.ui.window, &done);
    }

    /// One after another, a decoded photo takes a lot of memory.
    fn save_all(&'static self, files: Vec<PathBuf>, dir: Option<PathBuf>) {
        {
            let mut m = self.m.borrow_mut();
            if m.batch.is_some() {
                return;
            }
            m.batch = Some(Batch {
                count: files.len(),
                todo: files.into(),
                dir,
                done: 0,
                failed: vec![],
                left: 0,
                then_quit: false,
            });
        }
        self.save_next();
    }

    fn save_next(&'static self) {
        let (w, dir, n, count) = {
            let mut m = self.m.borrow_mut();
            let m = &mut *m;
            let Some(b) = &mut m.batch else { return };
            let next = std::iter::from_fn(|| b.todo.pop_front())
                .find_map(|p| m.edits.get(&p).cloned().map(|e| (p, e)));
            let Some((from, edit)) = next else {
                return after(0.0, |a| a.all_saved());
            };
            // The file has to get the same sources of healing as the screen.
            if edit.is_healing() && m.retouching {
                b.todo.push_front(from);
                (None, None, 0, 0)
            } else {
                let dir = b.dir.clone().or_else(|| from.parent().map(Path::to_path_buf));
                let (n, count) = (b.count - b.todo.len(), b.count);
                (Some(m.work(&from, edit)), dir, n, count)
            }
        };
        let (Some(w), Some(dir)) = (w, dir) else {
            return self.once_healed(|a| a.save_next());
        };
        self.message(
            &fill(tr().save_all_progress, &[("n", &n), ("count", &count)]),
            false,
        );
        let press = self.press();
        let memory = self.memory();
        in_background(move || {
            let r = crate::save::save_new(&press, &w, &dir);
            if let (Some(m), Ok(to)) = (&memory, &r) {
                crate::memory::displace(m, to);
            }
            on_main(move |a| {
                if let Ok(to) = &r {
                    a.saved_in_batch(&w.from, &w.edit, to);
                } else {
                    a.look_again(w.from.clone());
                }
                if let Some(b) = &mut a.m.borrow_mut().batch {
                    match r {
                        Ok(_) => b.done += 1,
                        Err(e) => b.failed.push(format!("{}: {e}", file_name(&w.from))),
                    }
                }
                a.save_next();
            });
        });
    }

    fn all_saved(&'static self) {
        let Some(b) = self.m.borrow_mut().batch.take() else {
            return;
        };
        self.refresh_strip();
        let done = if b.left == 0 {
            fill(tr().save_all_done, &[("count", &b.done)])
        } else {
            fill(tr().save_all_stopped, &[("count", &b.done), ("left", &b.left)])
        };
        if b.failed.is_empty() {
            self.message(&done, false);
            if b.then_quit {
                NSApplication::sharedApplication(self.mtm).terminate(None);
            }
            return;
        }
        self.ui.hud.hide(false);
        let mut text = format!("{done}\n\n{}", b.failed[..b.failed.len().min(LISTED)].join("\n"));
        if b.failed.len() > LISTED {
            text.push_str("\n…");
        }
        self.note(tr().save_all_failed, &text);
    }

    /// The user wants to leave while copies are being saved. What was asked for is not dropped
    /// without a word, but nobody has to wait for all of it either.
    pub(super) fn finish_batch(&'static self) -> bool {
        if cfg!(feature = "selftest") {
            self.message(tr().still_saving, false);
            return false;
        }
        // The new answer counts, and copies go on while the question is open.
        if let Some(b) = &mut self.m.borrow_mut().batch {
            b.then_quit = false;
        }
        self.cancel_input();
        let a = NSAlert::new(self.mtm);
        a.setMessageText(&ns(tr().quit_saving));
        if self.memory().is_some() {
            a.setInformativeText(&ns(tr().quit_saving_note));
        }
        a.addButtonWithTitle(&ns(tr().quit_after));
        a.addButtonWithTitle(&ns(tr().quit_stop));
        a.addButtonWithTitle(&ns(tr().quit_stay))
            .setKeyEquivalent(ns_string!("\u{1b}"));
        let i = a.runModal() - NSAlertFirstButtonReturn;
        if i > 1 {
            return false;
        }
        {
            let mut m = self.m.borrow_mut();
            if let Some(b) = &mut m.batch {
                b.then_quit = true;
                if i == 1 {
                    // The photo being saved is finished, the others keep their changes.
                    b.left += b.todo.len();
                    b.todo.clear();
                }
                return false;
            }
        }
        // It ended while the question was open. A list of failed copies waits to be read.
        self.ui.window.attachedSheet().is_none() && self.may_quit()
    }

    #[cfg(feature = "selftest")]
    pub fn quit_for_test(&'static self) -> bool {
        self.may_quit()
    }

    #[cfg(feature = "selftest")]
    pub fn save_all_for_test(&'static self, dir: PathBuf) {
        let files = self.m.borrow().changed_here().map(|f| f.path.clone()).collect();
        self.save_all(files, Some(dir));
    }
}
