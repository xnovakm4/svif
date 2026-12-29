//! What opens when Svif starts without a photo.

use super::*;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::OpenOptionsExt;
use svif_core::config::StartIn;
use svif_core::lang::tr;

impl App {
    fn last_folder_file(&self) -> PathBuf {
        self.settings.with_file_name("folder.txt")
    }

    /// The browser in the folder from the settings. False when only the empty screen should be
    /// shown.
    pub(super) fn start_in_browser(&'static self) -> bool {
        let (start, chosen, open) = {
            let m = self.m.borrow();
            let open = m.folder.clone().filter(|p| !files::is_app_data(p));
            (m.cfg.start_in, m.cfg.start_folder.clone(), open)
        };
        // Svif was only hidden with an empty folder.
        if start == StartIn::Nothing && open.is_none() {
            return false;
        }
        self.m.borrow_mut().want_grid = true;
        if !self.m.borrow().windowed {
            self.set_windowed(true);
        }
        {
            let mut m = self.m.borrow_mut();
            m.grid = true;
            m.listed = false;
        }
        self.sync_browser();
        // The window comes with the folder, or without it when a disk takes long.
        self.appear();
        let listing = self.m.borrow().listing;
        let file = self.last_folder_file();
        in_background(move || {
            let last = std::fs::read(file).ok().filter(|b| !b.is_empty());
            let last = last.map(|b| PathBuf::from(std::ffi::OsString::from_vec(b)));
            // Written by versions up to 0.9.1.
            let last = last.filter(|p| !files::is_app_data(p));
            let home = std::env::home_dir().unwrap_or_default();
            let all = start.folders(last, &chosen, &home);
            let wanted = open.or_else(|| all.first().cloned());
            let found = wanted.iter().chain(&all).find(|p| p.is_dir()).cloned();
            on_main(move |a| a.start_folder_found(listing, wanted, found));
        });
        true
    }

    fn start_folder_found(&'static self, listing: u64, wanted: Option<PathBuf>, found: Option<PathBuf>) {
        {
            // Somebody opened something else or closed the window meanwhile.
            let m = self.m.borrow();
            if m.listing != listing || !(m.visible || m.show_by.is_some()) {
                return;
            }
        }
        let Some(dir) = found else {
            self.m.borrow_mut().listed = true;
            self.appear();
            return self.refresh_grid();
        };
        let other = wanted.as_ref() != Some(&dir);
        self.open_here(vec![dir], true);
        {
            let mut m = self.m.borrow_mut();
            m.substitute = m.folder.clone().filter(|_| other);
        }
        // The photos folder is nobody's choice, unlike the others.
        if other && self.cfg(|c| c.start_in) != StartIn::Pictures {
            self.message(tr().folder_gone, false);
        }
    }

    /// For the next start.
    pub(super) fn remember_folder(&'static self) {
        let dir = {
            let mut m = self.m.borrow_mut();
            let Some(d) = m.folder.clone().filter(|_| m.cfg.start_in == StartIn::Last) else {
                return;
            };
            // Only for a while there, and macOS would ask at every start.
            if files::is_app_data(&d) {
                return;
            }
            // The disk with the last folder may be back the next time.
            if m.substitute.as_ref() == Some(&d) || m.last_folder.as_ref() == Some(&d) {
                return;
            }
            m.substitute = None;
            m.last_folder = Some(d.clone());
            d
        };
        use std::io::Write;
        let file = self.last_folder_file();
        let new = file.with_extension(format!("{}.tmp", std::process::id()));
        let write = || {
            if let Some(d) = file.parent() {
                std::fs::create_dir_all(d)?;
            }
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&new)?;
            f.write_all(dir.as_os_str().as_bytes())?;
            std::fs::rename(&new, &file)
        };
        if write().is_err() {
            let _ = std::fs::remove_file(&new);
        }
    }

    pub(super) fn set_start(&'static self, s: StartIn) {
        self.configure(move |c| c.start_in = s);
        if s == StartIn::Last {
            self.remember_folder();
        } else {
            // Nobody needs it now.
            self.m.borrow_mut().last_folder = None;
            let _ = std::fs::remove_file(self.last_folder_file());
        }
    }

    #[cfg(feature = "selftest")]
    pub fn nothing_for_test(&self) {
        let mut m = self.m.borrow_mut();
        m.list.reset(vec![], 0);
        m.all.clear();
        m.folder = None;
        m.shown = None;
    }

    pub(super) fn choose_start(&'static self) {
        let Some(p) = self.open_panel(true) else {
            return;
        };
        p.setCanChooseFiles(false);
        p.setCanChooseDirectories(true);
        p.setPrompt(Some(&ns(tr().start_folder_use)));
        let dir = {
            let m = self.m.borrow();
            let chosen = Some(m.cfg.start_folder.clone()).filter(|p| p.is_absolute());
            chosen.or_else(|| m.folder.clone())
        };
        if let Some(u) = dir.and_then(|d| files::url(&d)) {
            p.setDirectoryURL(Some(&u));
        }
        let panel = p.clone();
        p.beginWithCompletionHandler(&RcBlock::new(move |r: NSModalResponse| {
            with(|a| a.panel_closed(&panel));
            let dir = panel.URL().and_then(|u| files::path(&u));
            if let Some(d) = dir.filter(|_| r == NSModalResponseOK) {
                with(|a| {
                    let d = d.clone();
                    a.configure(move |c| c.start_folder = d.clone());
                    a.set_start(StartIn::Folder);
                });
            }
        }));
    }
}
