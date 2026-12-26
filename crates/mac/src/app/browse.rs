//! The browser in the ordinary window: folders and thumbnails instead of the photo.

use super::*;
use crate::ui::grid::Item;
use svif_core::grid::{LARGEST, SMALLEST};
use svif_core::info::position;
use svif_core::lang::tr;

/// After this pause the marked photo is prepared, so that opening it is immediate.
const PREPARE: f64 = 0.25;

impl App {
    pub fn tree(&self) -> &crate::ui::tree::Tree {
        &self.ui.browser.tree
    }

    /// Somebody chose a folder in the tree.
    pub fn open_folder(&'static self, dir: PathBuf) {
        let same = self.m.borrow().folder.as_deref() == Some(&dir) && !self.m.borrow().fixed;
        if !same {
            self.open_here(vec![dir]);
        }
    }

    /// Switches the content of the window. In the full screen it also changes to the window.
    pub(super) fn show_grid(&'static self, on: bool) {
        self.m.borrow_mut().want_grid = on;
        if !self.m.borrow().windowed {
            if on {
                self.toggle_window();
            }
            return;
        }
        self.cancel_input();
        self.m.borrow_mut().grid = on;
        self.sync_browser();
    }

    /// Makes the views match `grid`.
    pub(super) fn sync_browser(&'static self) {
        let on = self.m.borrow().grid;
        self.stop_video();
        self.ui.browser.view.setHidden(!on);
        if on {
            self.end_crop();
            self.ui.hud.hide(false);
            self.ui.help.view.setHidden(true);
            let (side, dir) = {
                let m = self.m.borrow();
                (m.cfg.grid_size, m.folder.clone())
            };
            self.ui.browser.set_side(side);
            let tree = self.tree();
            tree.refresh_roots();
            tree.reveal(&dir.or_else(std::env::home_dir).unwrap_or_default());
            self.refresh_grid();
            NSCursor::arrowCursor().set();
        } else {
            // Another photo may have been on screen before.
            let other = {
                let mut m = self.m.borrow_mut();
                let id = m.list.current().map(|c| c.id);
                let other = m.shown.as_ref().is_some_and(|s| Some(s.key.0) != id);
                if other {
                    m.shown = None;
                    m.refined = None;
                }
                other
            };
            if other {
                self.loader.set_shown(None);
            }
            self.prepare_current();
            self.show_current(0.0);
        }
        self.sync_empty();
        self.sync_panels();
        if !on {
            self.view_changed(0.0);
        }
        self.refresh_position(true);
    }

    fn prepare_current(&self) {
        let (i, d) = {
            let m = self.m.borrow();
            (m.list.index(), m.list.direction())
        };
        self.loader.focus(i, d, false);
    }

    pub(super) fn prepare_soon(&'static self) {
        let i = self.m.borrow().list.index();
        after(PREPARE, move |a| {
            let same = a.m.borrow().list.index() == i && a.m.borrow().grid;
            if same {
                a.prepare_current();
            }
        });
    }

    pub(super) fn refresh_grid(&'static self) {
        if !self.m.borrow().grid {
            return;
        }
        let (items, i, count, empty) = {
            let m = self.m.borrow();
            let items: Vec<Item> = m
                .list
                .entries()
                .iter()
                .map(|e| {
                    let edit = m.edits.get(e.path()).copied().unwrap_or_default();
                    Item {
                        id: e.id,
                        name: e.name(),
                        quarter: edit.turn,
                        edited: !edit.is_empty(),
                    }
                })
                .collect();
            let empty = if !m.list.is_empty() {
                ""
            } else if m.folder.is_none() {
                tr().choose_folder
            } else if m.listed {
                tr().no_images
            } else {
                tr().loading
            };
            (items, m.list.index(), self.grid_text(&m), empty)
        };
        self.ui.browser.set_count(&count);
        self.ui.browser.set_empty(empty);
        self.ui.browser.grid.set_items(items, i);
        self.grid_moved();
    }

    fn grid_text(&self, m: &Model) -> String {
        match m.list.current() {
            Some(c) => format!("{}   {}", position(m.list.index() + 1, m.list.len()), c.name()),
            None => String::new(),
        }
    }

    /// The marked photo changed.
    pub(super) fn grid_position(&'static self) {
        let (i, text) = {
            let m = self.m.borrow();
            (m.list.index(), self.grid_text(&m))
        };
        self.ui.browser.set_count(&text);
        self.ui.browser.grid.set_current(i);
        self.grid_moved();
    }

    /// Other thumbnails are visible now.
    pub fn grid_moved(&'static self) {
        if !self.m.borrow().grid {
            return;
        }
        self.ui.browser.grid.layout_tiles();
        self.request_thumbs();
        self.thumbs_ready();
    }

    /// Longer side of thumbnails in pixels, in steps, so that the slider does not decode
    /// everything again at every move.
    pub(super) fn grid_need(&self) -> i32 {
        let m = self.m.borrow();
        let px = m.cfg.grid_size * m.display.as_ref().map_or(1.0, |d| d.scale);
        [256, 512].into_iter().find(|s| px <= *s as f64).unwrap_or(1024)
    }

    pub fn scale_grid(&'static self, factor: f64) {
        self.set_grid_size(self.cfg(|c| c.grid_size) * factor);
    }

    pub fn set_grid_size(&'static self, side: f64) {
        let side = side.clamp(SMALLEST, LARGEST).round();
        self.m.borrow_mut().cfg.grid_size = side;
        self.ui.browser.set_side(side);
        self.grid_moved();
        // Written once the slider rests.
        after(0.6, move |a| {
            if a.cfg(|c| c.grid_size) == side && a.m.borrow().grid_saved != side {
                a.m.borrow_mut().grid_saved = side;
                a.configure(move |c| c.grid_size = side);
            }
        });
    }

    /// Returns false for keys that mean the same as with a photo.
    pub(super) fn grid_key(&'static self, e: &NSEvent) -> bool {
        let g = self.ui.browser.grid.grid();
        let i = self.m.borrow().list.index();
        let page = g.page(self.ui.browser.grid.window_part().1);
        let to = match e.keyCode() {
            123 => i.saturating_sub(1),
            124 => (i + 1).min(g.count.saturating_sub(1)),
            125 => g.row_step(i, 1),
            126 => g.row_step(i, -1),
            121 => g.row_step(i, page),
            116 => g.row_step(i, -page),
            24 | 69 => {
                self.scale_grid(1.15);
                return true;
            }
            27 | 78 => {
                self.scale_grid(1.0 / 1.15);
                return true;
            }
            49 => {
                if !e.isARepeat() {
                    self.run(Command::Window, e.timestamp());
                }
                return true;
            }
            _ => return false,
        };
        self.select(to);
        true
    }

    /// Visible thumbnails that are still to come.
    #[cfg(feature = "selftest")]
    pub fn missing_tiles(&self) -> usize {
        let v = self.ui.browser.grid.missing();
        v.into_iter().filter(|id| !self.thumbs.is_broken(*id)).count()
    }

    #[cfg(feature = "selftest")]
    pub fn browser(&self) -> &crate::ui::browser::Browser {
        &self.ui.browser
    }
}
