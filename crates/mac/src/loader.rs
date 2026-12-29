//! Worker threads that keep the neighbourhood of the current image decoded.

use crate::decode::{Format, Source};
use crate::gpu::{Buffer, Gpu, Picture};
use objc2::rc::autoreleasepool;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use svif_core::config::Config;
use svif_core::geom::Size;
use svif_core::list::{Direction, FileId};
use svif_core::store::{Job, Key, Reserve, Store, Tier};

pub type Pic = Arc<Picture>;
type Notify = Box<dyn Fn(Event) + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Ready(Key),
    Failed(Key),
    TooBig(Key),
    /// The current image only fits once the previous one leaves the screen.
    Blocked(FileId),
}

struct State {
    store: Store<Pic>,
    paths: HashMap<FileId, PathBuf>,
    screen: Size,
    preview_above: f64,
    heif_running: usize,
    /// The viewer is hidden: nothing new is decoded.
    paused: bool,
    quit: bool,
}

pub struct Loader {
    gpu: Arc<Gpu>,
    state: Mutex<State>,
    wake: Condvar,
    /// Called from a worker thread.
    notify: Notify,
}

/// Memory for a picture made elsewhere.
pub struct Room(Arc<Loader>);

/// Drawings are walked by recursion, and what one element refers to nests deeper than the file
/// shows. The usual stack of a thread would not be enough for the deepest ones.
pub const STACK: usize = 32 << 20;

impl Drop for Room {
    fn drop(&mut self) {
        self.0.lend(0);
    }
}

enum Outcome {
    Done(Job, Picture),
    Failed(Job),
    TooBig(Job),
    /// The store already knows.
    Settled,
}

/// Room for what the budget cannot see: buffers kept by workers, resampling, thumbnails.
fn store_cap(cfg: &Config) -> u64 {
    cfg.memory_cap() / 100 * 85
}

impl Loader {
    pub fn new(gpu: Arc<Gpu>, cfg: &Config, notify: Notify) -> Arc<Loader> {
        let state = State {
            store: Store::new(store_cap(cfg)),
            paths: HashMap::new(),
            screen: Size::new(1.0, 1.0),
            preview_above: cfg.preview_above,
            heif_running: 0,
            paused: false,
            quit: false,
        };
        let l = Arc::new(Loader {
            gpu,
            state: Mutex::new(state),
            wake: Condvar::new(),
            notify,
        });
        for i in 0..cfg.decode_threads as usize {
            let l = l.clone();
            // The first worker only takes the image on screen, so it is never stuck in a queue.
            std::thread::Builder::new()
                .name(format!("decode {i}"))
                .stack_size(STACK)
                .spawn(move || l.work(i == 0))
                .expect("a thread");
        }
        l
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_config(&self, cfg: &Config) {
        let mut s = self.lock();
        s.preview_above = cfg.preview_above;
        let out = s.store.set_cap(store_cap(cfg));
        self.release(s, out);
    }

    /// Large textures are dropped outside of the lock.
    fn release<T>(&self, guard: MutexGuard<'_, State>, out: Vec<T>) {
        drop(guard);
        self.wake.notify_all();
        drop(out);
    }

    pub fn set_screen(&self, screen: Size) {
        let mut s = self.lock();
        if s.screen == screen {
            return;
        }
        s.screen = screen;
        let out = s.store.invalidate_fit();
        self.release(s, out);
    }

    /// New listing and position in one step, workers never see them apart.
    pub fn set_files(&self, files: Vec<(FileId, PathBuf)>, current: usize, dir: Direction, holding: bool) {
        let mut s = self.lock();
        let out = s.store.set_files(files.iter().map(|f| f.0).collect());
        s.paths = files.into_iter().collect();
        s.store.focus(current, dir, holding);
        self.release(s, out);
    }

    pub fn focus(&self, current: usize, dir: Direction, holding: bool) {
        let mut s = self.lock();
        s.store.focus(current, dir, holding);
        self.release(s, Vec::<()>::new());
    }

    pub fn set_shown(&self, key: Option<Key>) {
        let mut s = self.lock();
        s.store.set_shown(key);
        self.release(s, Vec::<()>::new());
    }

    pub fn best(&self, id: FileId) -> Option<(Key, Pic)> {
        self.lock().store.best(id).map(|(k, p)| (k, p.clone()))
    }

    pub fn is_broken(&self, id: FileId) -> bool {
        self.lock().store.is_dead((id, Tier::Full))
    }

    pub fn is_too_big(&self, id: FileId) -> bool {
        self.lock().store.is_too_big((id, Tier::Full))
    }

    /// Hidden viewer: keep only a little for a quick return.
    pub fn pause(&self, bytes: u64) {
        let mut s = self.lock();
        s.paused = true;
        let out = s.store.shrink_to(bytes);
        self.release(s, out);
    }

    pub fn resume(&self) {
        self.lock().paused = false;
        self.wake.notify_all();
    }

    /// Until the result is dropped. One at a time.
    pub fn make_room(self: &Arc<Self>, bytes: u64) -> Room {
        self.lend(bytes);
        Room(self.clone())
    }

    fn lend(&self, bytes: u64) {
        let mut s = self.lock();
        let out = s.store.lend(bytes);
        self.release(s, out);
    }

    #[cfg(any(test, feature = "selftest"))]
    pub fn used(&self) -> u64 {
        self.lock().store.used()
    }

    #[cfg(test)]
    pub fn quit(&self) {
        self.lock().quit = true;
        self.wake.notify_all();
    }

    fn work(&self, current_only: bool) {
        let mut scratch: Option<Buffer> = None;
        loop {
            let (job, path, resting) = {
                let mut s = self.lock();
                loop {
                    if s.quit {
                        return;
                    }
                    if !s.paused
                        && let Some(j) = s.store.next_job(current_only)
                    {
                        match s.paths.get(&j.key.0).cloned() {
                            Some(p) => break (j, p, s.store.is_resting_on(j.key.0)),
                            None => s.store.fail(&j),
                        }
                        continue;
                    }
                    if scratch.is_some() {
                        // Nothing to do: do not sit on a hundred megabytes.
                        drop(s);
                        scratch = None;
                        s = self.lock();
                        continue;
                    }
                    s = self.wake.wait(s).unwrap_or_else(|e| e.into_inner());
                }
            };
            let outcome = autoreleasepool(|_| self.run(job, &path, resting, &mut scratch));
            let mut s = self.lock();
            let (told, rest) = match outcome {
                Outcome::Done(j, p) => {
                    let bytes = p.bytes;
                    match s.store.finish(&j, Arc::new(p), bytes) {
                        Ok(()) => (Some(Event::Ready(j.key)), None),
                        Err(p) => (None, Some(p)),
                    }
                }
                Outcome::Failed(j) => {
                    s.store.fail(&j);
                    (Some(Event::Failed(j.key)), None)
                }
                Outcome::TooBig(j) => {
                    s.store.too_big(&j);
                    (Some(Event::TooBig(j.key)), None)
                }
                Outcome::Settled => (None, None),
            };
            let told = told.or_else(|| s.store.blocked().map(Event::Blocked));
            drop(s);
            self.wake.notify_all();
            drop(rest);
            if let Some(e) = told {
                (self.notify)(e);
            }
        }
    }

    fn run(
        &self,
        mut job: Job,
        path: &std::path::Path,
        resting: bool,
        scratch: &mut Option<Buffer>,
    ) -> Outcome {
        let Some(source) = Source::open(path) else {
            return Outcome::Failed(job);
        };
        let mut reduce = 1;
        if job.key.1 == Tier::Fit {
            let mut s = self.lock();
            let slow = matches!(
                source.format,
                Format::Jpeg { progressive: true } | Format::Raw | Format::Vector
            ) || source.megapixels() > s.preview_above;
            if resting && !slow {
                // The full version is quick enough and starts right after this.
                s.store.skip(&job);
                return Outcome::Settled;
            }
            let screen = source.orientation.apply(s.screen);
            let zoom = (screen.w / source.size.w).min(screen.h / source.size.h).min(1.0);
            let need = Size::new(source.size.w * zoom, source.size.h * zoom);
            reduce = source.reduction(need, resting);
            if reduce == 1 {
                match s.store.promote(job) {
                    Some(j) => job = j,
                    None => return Outcome::Settled,
                }
            }
        }
        let mut evicted = vec![];
        {
            let mut s = self.lock();
            if !s.store.wanted(&job) {
                s.store.abandon(&job);
                return Outcome::Settled;
            }
            match s.store.reserve(&job, source.peak_bytes(reduce), &mut evicted) {
                Reserve::Granted => {}
                Reserve::Denied => return Outcome::Settled,
                Reserve::TooBig => return Outcome::TooBig(job),
            }
        }
        drop(evicted);

        // The hardware decoder saturates at two; more only delay the image on screen.
        let heif = source.format == Format::Heif;
        if heif {
            let mut s = self.lock();
            while s.heif_running >= 2 && !s.store.is_resting_on(job.key.0) && s.store.wanted(&job) && !s.quit
            {
                s = self.wake.wait(s).unwrap_or_else(|e| e.into_inner());
            }
            if !s.store.wanted(&job) {
                s.store.abandon(&job);
                return Outcome::Settled;
            }
            s.heif_running += 1;
        }
        let picture = source.decode(&self.gpu, path, reduce, scratch);
        if heif {
            self.lock().heif_running -= 1;
        }
        match picture {
            Some(p) => Outcome::Done(job, p),
            None => Outcome::Failed(job),
        }
    }
}

#[cfg(test)]
#[path = "loader_tests.rs"]
pub mod tests;
