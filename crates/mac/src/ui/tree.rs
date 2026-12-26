//! Folders of the home folder and of all disks. Subfolders are read in the background and
//! only when somebody opens their parent, so no permission is asked for in advance.

use super::widgets::*;
use super::*;
use crate::app;
use crate::files::FinderOrder;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use svif_core::lang::tr;
use svif_core::list::{NameOrder, file_name, merge_sort};

struct Node {
    /// The outline identifies items by this object.
    item: Retained<NSString>,
    name: String,
    children: Option<Vec<PathBuf>>,
}

pub struct TreeState {
    nodes: RefCell<HashMap<PathBuf, Node>>,
    roots: RefCell<Vec<PathBuf>>,
    outline: Retained<NSOutlineView>,
    /// Folder to be selected once all its parents are read.
    wanted: RefCell<Option<PathBuf>>,
    quiet: Cell<bool>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "SvifTree"]
    #[ivars = TreeState]
    pub struct Tree;

    unsafe impl NSObjectProtocol for Tree {}
    unsafe impl NSControlTextEditingDelegate for Tree {}

    unsafe impl NSOutlineViewDataSource for Tree {
        #[unsafe(method(outlineView:numberOfChildrenOfItem:))]
        fn count(&self, _o: &NSOutlineView, item: Option<&AnyObject>) -> isize {
            self.children(item).len() as isize
        }
        #[unsafe(method_id(outlineView:child:ofItem:))]
        fn child(&self, _o: &NSOutlineView, i: isize, item: Option<&AnyObject>) -> Retained<AnyObject> {
            let p = self.children(item)[i as usize].clone();
            let s: Retained<NSString> = self.ivars().nodes.borrow()[&p].item.clone();
            s.into_super().into_super()
        }
        #[unsafe(method(outlineView:isItemExpandable:))]
        fn expandable(&self, _o: &NSOutlineView, item: &AnyObject) -> bool {
            let nodes = self.ivars().nodes.borrow();
            // Not read yet: maybe.
            nodes
                .get(&path_of(item))
                .is_none_or(|n| n.children.as_ref().is_none_or(|c| !c.is_empty()))
        }
    }

    unsafe impl NSOutlineViewDelegate for Tree {
        #[unsafe(method_id(outlineView:viewForTableColumn:item:))]
        fn cell(
            &self,
            _o: &NSOutlineView,
            _c: Option<&NSTableColumn>,
            item: &AnyObject,
        ) -> Option<Retained<NSView>> {
            let mtm = self.mtm();
            let v = Plain::new(mtm, rect(0.0, 0.0, 200.0, 24.0));
            if let Some(i) = NSImage::imageNamed(unsafe { NSImageNameFolder }) {
                let i = NSImageView::imageViewWithImage(&i, mtm);
                i.setFrame(rect(0.0, 4.0, 16.0, 16.0));
                v.addSubview(&i);
            }
            let l = label(mtm, &font(13.0, Weight::Regular), &ink());
            let name = self
                .ivars()
                .nodes
                .borrow()
                .get(&path_of(item))
                .map(|n| n.name.clone());
            set_text(&l, &name.unwrap_or_default());
            l.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
            l.setFrame(rect(20.0, 4.0, 178.0, 17.0));
            l.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
            v.addSubview(&l);
            Some(v.into_super())
        }
        #[unsafe(method(outlineViewSelectionDidChange:))]
        fn selected(&self, _n: &NSNotification) {
            let v = self.ivars();
            if v.quiet.get() {
                return;
            }
            let row = v.outline.selectedRow();
            if let Some(i) = v.outline.itemAtRow(row) {
                // The user chose something else than what was being looked for.
                *v.wanted.borrow_mut() = None;
                let p = path_of(&i);
                app::with(|a| a.open_folder(p));
            }
        }
        #[unsafe(method(outlineViewItemDidExpand:))]
        fn expanded(&self, n: &NSNotification) {
            let item = n.userInfo().and_then(|u| u.objectForKey(ns_string!("NSObject")));
            if let Some(i) = item {
                self.read(path_of(&i));
            }
        }
    }

    impl Tree {
        /// Also comes for the row that is already selected: the folder shown may be another one.
        #[unsafe(method(svifFolder:))]
        fn clicked(&self, _s: &AnyObject) {
            let o = &self.ivars().outline;
            if let Some(i) = o.itemAtRow(o.clickedRow()) {
                let p = path_of(&i);
                app::with(|a| a.open_folder(p));
            }
        }
    }
);

fn in_background(f: impl FnOnce() + Send + 'static) {
    DispatchQueue::global_queue(dispatch2::GlobalQueueIdentifier::QualityOfService(
        dispatch2::DispatchQoS::UserInitiated,
    ))
    .exec_async(f);
}

fn path_of(item: &AnyObject) -> PathBuf {
    item.downcast_ref::<NSString>()
        .map(|s| PathBuf::from(s.to_string()))
        .unwrap_or_default()
}

/// Folders worth offering: no hidden ones and no packages, which Finder shows as files.
fn subfolders(dir: &Path) -> Vec<(PathBuf, String)> {
    use std::os::macos::fs::MetadataExt;
    const HIDDEN: u32 = 0x8000;
    const PACKAGES: &[&str] = &[
        "app",
        "photoslibrary",
        "photolibrary",
        "musiclibrary",
        "tvlibrary",
        "imovielibrary",
        "fcpbundle",
        "bundle",
        "framework",
        "pkg",
        "xcodeproj",
        "lrdata",
        "lrlibrary",
        "cocatalog",
        "rtfd",
        "plugin",
        "kext",
    ];
    let v: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| (file_name(&e.path()), e.path()))
        .filter(|(n, p)| {
            let ext = p
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            // Names the system cannot hand over exactly would lead nowhere.
            !n.starts_with('.') && !PACKAGES.contains(&&*ext) && p.to_str().is_some()
        })
        .filter(|(_, p)| std::fs::symlink_metadata(p).is_ok_and(|m| m.st_flags() & HIDDEN == 0))
        .collect();
    let v = v.into_iter().map(|(_, p)| (shown_name(&p), p)).collect();
    merge_sort(v, &|a: &(String, PathBuf), b| FinderOrder.compare(&a.0, &b.0))
        .into_iter()
        .map(|(n, p)| (p, n))
        .collect()
}

/// The way Finder names it, in the language of the system.
fn shown_name(p: &Path) -> String {
    NSFileManager::defaultManager()
        .displayNameAtPath(&NSString::from_str(&p.to_string_lossy()))
        .to_string()
}

impl Tree {
    pub fn new(mtm: MainThreadMarker) -> (Retained<Tree>, Retained<NSScrollView>) {
        let o = NSOutlineView::new(mtm);
        let column = NSTableColumn::initWithIdentifier(NSTableColumn::alloc(mtm), ns_string!("folder"));
        column.setResizingMask(NSTableColumnResizingOptions::AutoresizingMask);
        o.addTableColumn(&column);
        o.setColumnAutoresizingStyle(NSTableViewColumnAutoresizingStyle::LastColumnOnlyAutoresizingStyle);
        unsafe { o.setOutlineTableColumn(Some(&column)) };
        o.setHeaderView(None);
        o.setRowHeight(24.0);
        o.setIndentationPerLevel(14.0);
        o.setStyle(NSTableViewStyle::SourceList);
        o.setBackgroundColor(&NSColor::clearColor());
        o.setAllowsMultipleSelection(false);
        // Keys stay with the photos.
        o.setRefusesFirstResponder(true);
        o.setAccessibilityLabel(Some(&ns(tr().folders)));
        let t = Tree::alloc(mtm).set_ivars(TreeState {
            nodes: RefCell::default(),
            roots: RefCell::default(),
            outline: o.clone(),
            wanted: RefCell::new(None),
            quiet: Cell::new(false),
        });
        let t: Retained<Tree> = unsafe { msg_send![super(t), init] };
        unsafe {
            o.setDataSource(Some(ProtocolObject::from_ref(&*t)));
            o.setDelegate(Some(ProtocolObject::from_ref(&*t)));
            o.setTarget(Some(&t));
            o.setAction(Some(sel!(svifFolder:)));
        }
        let s = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), rect(0.0, 0.0, 230.0, 100.0));
        s.setHasVerticalScroller(true);
        s.setAutohidesScrollers(true);
        s.setDrawsBackground(true);
        s.setBackgroundColor(&grey(32.0, 1.0));
        s.setDocumentView(Some(&o));
        (t, s)
    }

    /// Names get the whole width.
    pub fn widen(&self) {
        self.ivars().outline.sizeLastColumnToFit();
    }

    fn children(&self, item: Option<&AnyObject>) -> Vec<PathBuf> {
        let v = self.ivars();
        match item {
            None => v.roots.borrow().clone(),
            Some(i) => {
                let nodes = v.nodes.borrow();
                nodes
                    .get(&path_of(i))
                    .and_then(|n| n.children.clone())
                    .unwrap_or_default()
            }
        }
    }

    fn add(&self, p: &Path, name: &str) {
        self.ivars()
            .nodes
            .borrow_mut()
            .entry(p.to_path_buf())
            .or_insert_with(|| Node {
                item: NSString::from_str(&p.to_string_lossy()),
                name: name.into(),
                children: None,
            });
    }

    /// Disks come and go, so this is called every time the browser appears. A sleeping network
    /// disk can take seconds to answer, so nothing about them is asked on the main thread.
    pub fn refresh_roots(&self) {
        // Screenshots must not show folders of whoever makes them.
        #[cfg(feature = "selftest")]
        if let Some(p) = std::env::var_os("SVIF_ROOT").map(PathBuf::from) {
            let name = file_name(&p);
            return self.set_roots(vec![(p, name)]);
        }
        in_background(|| {
            let home = std::env::home_dir().unwrap_or_default();
            let mut roots: Vec<(PathBuf, String)> = [home, PathBuf::from("/")]
                .into_iter()
                .map(|p| (p.clone(), shown_name(&p)))
                .collect();
            // The start-up disk is there as a link.
            let mut disks: Vec<(PathBuf, String)> = std::fs::read_dir("/Volumes")
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| (e.path(), file_name(&e.path())))
                .filter(|(_, n)| !n.starts_with('.'))
                .collect();
            disks.sort_by_key(|d| d.1.to_lowercase());
            roots.extend(disks);
            DispatchQueue::main().exec_async(move || {
                app::with(|a| a.tree().set_roots(roots));
            });
        });
    }

    fn set_roots(&self, found: Vec<(PathBuf, String)>) {
        for (p, n) in &found {
            self.add(p, n);
        }
        let roots: Vec<PathBuf> = found.into_iter().map(|r| r.0).collect();
        let v = self.ivars();
        if *v.roots.borrow() != roots {
            *v.roots.borrow_mut() = roots;
            v.quiet.set(true);
            v.outline.reloadData();
            v.quiet.set(false);
        }
        self.go();
    }

    fn read(&self, dir: PathBuf) {
        in_background(move || {
            let found = subfolders(&dir);
            DispatchQueue::main().exec_async(move || {
                app::with(|a| a.tree().loaded(&dir, found));
            });
        });
    }

    fn loaded(&self, dir: &Path, found: Vec<(PathBuf, String)>) {
        let v = self.ivars();
        // One item cannot be in the outline twice and the home folder is already at the top.
        let found: Vec<PathBuf> = {
            let roots = v.roots.borrow();
            let new = found.into_iter().filter(|f| !roots.contains(&f.0));
            new.map(|(p, n)| {
                self.add(&p, &n);
                p
            })
            .collect()
        };
        let item = {
            let mut nodes = v.nodes.borrow_mut();
            let Some(n) = nodes.get_mut(dir) else { return };
            let same = n.children.as_ref() == Some(&found);
            n.children = Some(found);
            (!same).then(|| n.item.clone())
        };
        if let Some(i) = item {
            v.quiet.set(true);
            unsafe { v.outline.reloadItem_reloadChildren(Some(&i), true) };
            v.quiet.set(false);
        }
        self.go();
    }

    /// Opens the way to a folder and marks it.
    pub fn reveal(&self, dir: &Path) {
        *self.ivars().wanted.borrow_mut() = Some(dir.to_path_buf());
        self.go();
    }

    fn go(&self) {
        let v = self.ivars();
        let Some(to) = v.wanted.borrow().clone() else {
            return;
        };
        let root = {
            let roots = v.roots.borrow();
            let mut r: Vec<&PathBuf> = roots.iter().filter(|r| to.starts_with(r)).collect();
            r.sort_by_key(|r| std::cmp::Reverse(r.components().count()));
            r.first().map(|r| r.to_path_buf())
        };
        if v.roots.borrow().is_empty() {
            return;
        }
        let Some(mut at) = root else {
            *v.wanted.borrow_mut() = None;
            return;
        };
        let rest: Vec<_> = to
            .strip_prefix(&at)
            .map(|r| r.components().collect())
            .unwrap_or_default();
        for c in rest {
            let (item, children) = {
                let nodes = v.nodes.borrow();
                let Some(n) = nodes.get(&at) else { return };
                (n.item.clone(), n.children.clone())
            };
            let Some(children) = children else {
                // Continues in `loaded`.
                return self.read(at);
            };
            let next = at.join(c);
            // Hidden folders are not in the tree, the nearest parent has to do.
            if !children.contains(&next) {
                break;
            }
            if !unsafe { v.outline.isItemExpanded(Some(&item)) } {
                unsafe { v.outline.expandItem(Some(&item)) };
            }
            at = next;
        }
        *v.wanted.borrow_mut() = None;
        let item = v.nodes.borrow().get(&at).map(|n| n.item.clone());
        let Some(item) = item else { return };
        let row = unsafe { v.outline.rowForItem(Some(&item)) };
        if row >= 0 && v.outline.selectedRow() != row {
            v.quiet.set(true);
            v.outline
                .selectRowIndexes_byExtendingSelection(&NSIndexSet::indexSetWithIndex(row as usize), false);
            v.quiet.set(false);
            v.outline.scrollRowToVisible(row);
        }
    }

    #[cfg(feature = "selftest")]
    pub fn selected_for_test(&self) -> (PathBuf, isize) {
        let o = &self.ivars().outline;
        (
            o.itemAtRow(o.selectedRow())
                .map(|i| path_of(&i))
                .unwrap_or_default(),
            o.numberOfRows(),
        )
    }
}
