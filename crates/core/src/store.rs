//! What to decode next, what to keep and what to throw away. The payload type is up to the
//! platform; this module only counts bytes. Shared by worker threads behind a mutex.

use crate::list::{Direction, FileId};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tier {
    /// Decoded at reduced size, enough to cover the screen.
    Fit,
    Full,
}

pub type Key = (FileId, Tier);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Job {
    pub key: Key,
    pub epoch: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reserve {
    Granted,
    /// No room right now. The job is retried when something else finishes.
    Denied,
    /// Would not fit even into an empty cache.
    TooBig,
}

struct Item<T> {
    payload: T,
    bytes: u64,
    epoch: u64,
}

pub struct Store<T> {
    cap: u64,
    epoch: u64,
    ids: Vec<FileId>,
    places: HashMap<FileId, usize>,
    current: usize,
    holding: bool,
    plan: Vec<Key>,
    ranks: HashMap<Key, usize>,
    items: HashMap<Key, Item<T>>,
    inflight: HashMap<Key, u64>,
    /// Used elsewhere for a while.
    lent: u64,
    denied: HashSet<Key>,
    /// Keys that will never produce anything: broken files, too big, or a fit tier that would
    /// equal the full one.
    dead: HashSet<Key>,
    /// The part of `dead` that is not the fault of the file.
    too_big: HashSet<Key>,
    /// On screen now. Never evicted, even when the user already moved on.
    shown: Option<Key>,
}

/// Priority order for decoding. Only the current file comes in both tiers.
pub fn plan(ids: &[FileId], current: usize, dir: Direction, holding: bool) -> Vec<Key> {
    let n = ids.len() as i64;
    if current as i64 >= n {
        return vec![];
    }
    let sign = if dir == Direction::Forward { 1 } else { -1 };
    let full: &[i64] = if holding { &[] } else { &[0, 1, 2, -1] };
    let fit: &[i64] = if holding {
        &[1, 2, 3, 4, 5, 6, 7, 8, -1]
    } else {
        &[1, 2, -1, 3, 4, 5, 6, 7, 8, -2, -3, -4]
    };
    let mut seen = HashSet::new();
    [(0, Tier::Fit)]
        .into_iter()
        .chain(full.iter().map(|o| (*o, Tier::Full)))
        .chain(fit.iter().map(|o| (*o, Tier::Fit)))
        .filter_map(|(o, tier)| {
            // The list goes around its ends, and so does prefetching.
            let i = (current as i64 + o * sign).rem_euclid(n) as usize;
            seen.insert((i, tier)).then(|| (ids[i], tier))
        })
        .collect()
}

impl<T: Clone> Store<T> {
    pub fn new(cap: u64) -> Self {
        Self {
            cap,
            epoch: 0,
            ids: vec![],
            places: HashMap::new(),
            current: 0,
            holding: false,
            plan: vec![],
            ranks: HashMap::new(),
            items: HashMap::new(),
            inflight: HashMap::new(),
            lent: 0,
            denied: HashSet::new(),
            dead: HashSet::new(),
            too_big: HashSet::new(),
            shown: None,
        }
    }

    pub fn used(&self) -> u64 {
        let items: u64 = self.items.values().map(|i| i.bytes).sum();
        items + self.inflight.values().sum::<u64>() + self.lent
    }
    pub fn cap(&self) -> u64 {
        self.cap
    }
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Returned payloads should be dropped after the lock is released.
    #[must_use]
    pub fn set_cap(&mut self, cap: u64) -> Vec<T> {
        self.cap = cap;
        self.denied.clear();
        self.dead.retain(|k| k.1 == Tier::Fit);
        self.too_big.clear();
        self.shrink_to(cap)
    }

    /// A new listing. Payloads of files that are gone are returned.
    #[must_use]
    pub fn set_files(&mut self, ids: Vec<FileId>) -> Vec<T> {
        self.plan.clear();
        self.ranks.clear();
        self.denied.clear();
        self.places = ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
        self.ids = ids;
        self.dead.retain(|k| self.places.contains_key(&k.0));
        self.too_big.retain(|k| self.places.contains_key(&k.0));
        let gone: Vec<Key> = self
            .items
            .keys()
            .filter(|k| !self.places.contains_key(&k.0) && self.shown != Some(**k))
            .copied()
            .collect();
        gone.into_iter()
            .filter_map(|k| self.items.remove(&k))
            .map(|i| i.payload)
            .collect()
    }

    pub fn focus(&mut self, current: usize, dir: Direction, holding: bool) {
        self.current = current;
        self.holding = holding;
        let mut seen = HashSet::new();
        self.plan = plan(&self.ids, current, dir, holding)
            .into_iter()
            // A reduced size that does not exist is replaced by the full one.
            .map(|k| {
                if self.dead.contains(&k) {
                    (k.0, Tier::Full)
                } else {
                    k
                }
            })
            .filter(|k| seen.insert(*k))
            .collect();
        self.ranks = self.plan.iter().enumerate().map(|(i, k)| (*k, i)).collect();
        self.denied.clear();
    }

    pub fn set_shown(&mut self, key: Option<Key>) {
        if self.shown != key {
            self.shown = key;
            self.denied.clear();
        }
    }

    /// The screen size changed: reduced images no longer match and running jobs are stale.
    #[must_use]
    pub fn invalidate_fit(&mut self) -> Vec<T> {
        self.epoch += 1;
        self.dead.retain(|k| k.1 == Tier::Full);
        self.denied.clear();
        let keys: Vec<Key> = self
            .items
            .keys()
            .filter(|k| k.1 == Tier::Fit && self.shown != Some(**k))
            .copied()
            .collect();
        keys.into_iter()
            .filter_map(|k| self.items.remove(&k))
            .map(|i| i.payload)
            .collect()
    }

    pub fn get(&self, key: Key) -> Option<&T> {
        self.items.get(&key).map(|i| &i.payload)
    }

    /// The better of the tiers that are ready.
    pub fn best(&self, id: FileId) -> Option<(Key, &T)> {
        [Tier::Full, Tier::Fit]
            .into_iter()
            .find_map(|t| self.get((id, t)).map(|p| ((id, t), p)))
    }

    pub fn is_dead(&self, key: Key) -> bool {
        self.dead.contains(&key)
    }

    /// Next thing to decode. `current_only` keeps one worker free for the image on screen.
    pub fn next_job(&mut self, current_only: bool) -> Option<Job> {
        let cur = self.ids.get(self.current).copied()?;
        let key = *self.plan.iter().find(|k| {
            (!current_only || k.0 == cur)
                && self
                    .items
                    .get(k)
                    .is_none_or(|i| k.1 == Tier::Fit && i.epoch != self.epoch)
                && !self.inflight.contains_key(k)
                && !self.denied.contains(k)
                && !self.dead.contains(k)
                && (k.1 == Tier::Full
                    || (!self.items.contains_key(&(k.0, Tier::Full))
                        && (k.0 == cur || !self.inflight.contains_key(&(k.0, Tier::Full)))))
        })?;
        self.inflight.insert(key, 0);
        Some(Job {
            key,
            epoch: self.epoch,
        })
    }

    /// Is the result of a running job still useful? Checked before expensive steps.
    pub fn wanted(&self, job: &Job) -> bool {
        (job.key.1 == Tier::Full || job.epoch == self.epoch) && self.ranks.contains_key(&job.key)
    }

    /// The reduced size of this image would be its full size. Turns the job into a full one,
    /// or returns None when somebody else has it.
    pub fn promote(&mut self, job: Job) -> Option<Job> {
        self.inflight.remove(&job.key);
        self.dead.insert(job.key);
        let key = (job.key.0, Tier::Full);
        if self.items.contains_key(&key) || self.inflight.contains_key(&key) || self.dead.contains(&key) {
            return None;
        }
        // It inherits the place in the queue, so that `wanted` holds for a distant neighbour.
        if let Some(r) = self.ranks.get(&job.key).copied() {
            self.ranks.entry(key).or_insert(r);
        }
        self.inflight.insert(key, 0);
        Some(Job {
            key,
            epoch: job.epoch,
        })
    }

    /// The reduced version is not worth decoding now, the full one comes next. Unlike
    /// `promote` this is not remembered: later it may be useful for a distant neighbour.
    pub fn skip(&mut self, job: &Job) {
        self.inflight.remove(&job.key);
        self.denied.insert(job.key);
    }

    /// The image on screen, and nothing is keeping the user moving. It goes straight to full size.
    pub fn is_resting_on(&self, id: FileId) -> bool {
        !self.holding && self.ids.get(self.current) == Some(&id)
    }

    /// The current image waits for memory that only the image on screen can free. Asked after
    /// every job, because the refusal may have come while another job was still running.
    pub fn blocked(&self) -> Option<FileId> {
        let id = *self.ids.get(self.current)?;
        let key = (id, Tier::Full);
        (self.is_idle()
            && self.is_resting_on(id)
            && self.denied.contains(&key)
            && !self.items.contains_key(&key))
        .then_some(id)
    }

    /// Like `fail`, but the file itself is fine.
    pub fn too_big(&mut self, job: &Job) {
        self.fail(job);
        self.too_big.insert(job.key);
    }
    pub fn is_too_big(&self, key: Key) -> bool {
        self.dead.contains(&key) && self.too_big.contains(&key)
    }

    /// No job is running, so nothing will free memory by itself.
    pub fn is_idle(&self) -> bool {
        self.inflight.is_empty()
    }

    /// Smaller is more valuable.
    fn rank(&self, k: &Key) -> usize {
        if let Some(r) = self.ranks.get(k) {
            return *r;
        }
        let n = self.ids.len();
        match self.places.get(&k.0) {
            Some(p) => {
                let d = p.abs_diff(self.current);
                100 + d.min(n.saturating_sub(d)) * 2 + (k.1 == Tier::Full) as usize
            }
            None => usize::MAX,
        }
    }

    /// Books memory for a job, throwing out less valuable images when needed.
    pub fn reserve(&mut self, job: &Job, bytes: u64, evicted: &mut Vec<T>) -> Reserve {
        if bytes > self.cap {
            return Reserve::TooBig;
        }
        let mine = self.rank(&job.key);
        let mut victims: Vec<(usize, Key, u64)> = self
            .items
            .iter()
            .filter(|(k, _)| self.shown != Some(**k))
            .map(|(k, i)| (self.rank(k), *k, i.bytes))
            .filter(|v| v.0 > mine)
            .collect();
        let booked = self.inflight.get(&job.key).copied().unwrap_or(0);
        // The photo on screen does not wait for what is made elsewhere.
        let here = self.ids.get(self.current) == Some(&job.key.0);
        let used = self.used() - booked - if here { self.lent } else { 0 };
        let free: u64 = victims.iter().map(|v| v.2).sum();
        if used - free + bytes > self.cap {
            self.inflight.remove(&job.key);
            self.denied.insert(job.key);
            return Reserve::Denied;
        }
        victims.sort_by_key(|v| v.0);
        let mut used = used;
        while used + bytes > self.cap {
            let v = victims.pop().expect("checked above that the victims are enough");
            used -= v.2;
            evicted.extend(self.items.remove(&v.1).map(|i| i.payload));
        }
        self.inflight.insert(job.key, bytes);
        Reserve::Granted
    }

    /// Memory used by others for a while. What is less valuable leaves. At least a half stays, so
    /// that the photo on screen is not stopped.
    #[must_use]
    pub fn lend(&mut self, bytes: u64) -> Vec<T> {
        self.lent = bytes.min(self.cap / 2);
        self.denied.clear();
        self.shrink_to(self.cap)
    }

    /// Stores a result. Gives it back when it is stale.
    pub fn finish(&mut self, job: &Job, payload: T, bytes: u64) -> Result<(), T> {
        self.inflight.remove(&job.key);
        self.denied.clear();
        let stale =
            !self.places.contains_key(&job.key.0) || (job.key.1 == Tier::Fit && job.epoch != self.epoch);
        if stale {
            return Err(payload);
        }
        self.items.insert(
            job.key,
            Item {
                payload,
                bytes,
                epoch: job.epoch,
            },
        );
        Ok(())
    }

    /// The job was dropped because nobody needs it now.
    pub fn abandon(&mut self, job: &Job) {
        self.inflight.remove(&job.key);
        self.denied.clear();
    }

    /// The job can never succeed.
    pub fn fail(&mut self, job: &Job) {
        self.abandon(job);
        self.dead.insert(job.key);
    }

    #[must_use]
    pub fn shrink_to(&mut self, bytes: u64) -> Vec<T> {
        let mut victims: Vec<(usize, Key)> = self
            .items
            .keys()
            .filter(|k| self.shown != Some(**k))
            .map(|k| (self.rank(k), *k))
            .collect();
        victims.sort_by_key(|v| v.0);
        let mut out = vec![];
        while self.used() > bytes
            && let Some(v) = victims.pop()
        {
            out.extend(self.items.remove(&v.1).map(|i| i.payload));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Direction::*;
    use Tier::*;

    fn store(cap: u64, n: u64, cur: usize) -> Store<u64> {
        let mut s = Store::new(cap);
        let _ = s.set_files((0..n).collect());
        s.focus(cur, Forward, false);
        s
    }

    /// Runs jobs one after another until nothing is left to do.
    fn drain(s: &mut Store<u64>, size: u64) -> Vec<Key> {
        let mut done = vec![];
        while let Some(j) = s.next_job(false) {
            let mut ev = vec![];
            let bytes = if j.key.1 == Full { size } else { 1 };
            if s.reserve(&j, bytes, &mut ev) == Reserve::Granted {
                assert!(s.used() <= s.cap());
                s.finish(&j, j.key.0, bytes).unwrap();
                done.push(j.key);
            }
        }
        done
    }

    #[test]
    fn plan_order() {
        let ids: Vec<u64> = (0..100).collect();
        let p = plan(&ids, 50, Forward, false);
        assert_eq!(
            p[..5],
            [(50, Fit), (50, Full), (51, Full), (52, Full), (49, Full)]
        );
        assert_eq!(p[5..9], [(51, Fit), (52, Fit), (49, Fit), (53, Fit)]);
        let p = plan(&ids, 50, Backward, false);
        assert_eq!(p[2..5], [(49, Full), (48, Full), (51, Full)]);
        let p = plan(&ids, 50, Forward, true);
        assert!(p.iter().all(|k| k.1 == Fit));
        assert_eq!(p[..2], [(50, Fit), (51, Fit)]);
    }

    #[test]
    fn plan_on_tiny_lists() {
        assert!(plan(&[], 0, Forward, false).is_empty());
        assert_eq!(plan(&[7], 0, Forward, false), [(7, Fit), (7, Full)]);
        let p = plan(&[7, 8], 1, Forward, false);
        assert_eq!(p, [(8, Fit), (8, Full), (7, Full), (7, Fit)]);
    }

    #[test]
    fn lent_memory_comes_back() {
        let mut s = store(1000, 20, 5);
        drain(&mut s, 200);
        s.set_shown(Some((5, Full)));
        let full = s.used();
        // More than a half is never lent, and the image on screen stays.
        assert!(!s.lend(5000).is_empty() && s.used() <= 1000);
        assert!(s.best(5).is_some());
        drain(&mut s, 200);
        assert!(s.used() <= 1000);
        // The next one to look at gets its place in any case.
        let mut t = store(1000, 20, 5);
        let _ = t.lend(5000);
        let j = t.next_job(true).unwrap();
        assert_eq!(t.reserve(&j, 900, &mut vec![]), Reserve::Granted);
        assert!(s.lend(0).is_empty());
        drain(&mut s, 200);
        assert!(s.used() >= full);
    }

    #[test]
    fn reserved_worker_takes_only_current() {
        let mut s = store(1000, 10, 3);
        assert_eq!(s.next_job(true).unwrap().key, (3, Fit));
        assert_eq!(s.next_job(true).unwrap().key, (3, Full));
        assert_eq!(s.next_job(true), None);
        assert_eq!(s.next_job(false).unwrap().key, (4, Full));
    }

    #[test]
    fn never_exceeds_cap_while_browsing() {
        // Four full images do not fit, so the least important ones are skipped.
        let mut s = store(330, 200, 0);
        for i in 0..150 {
            s.focus(i, Forward, false);
            let done = drain(&mut s, 100);
            assert!(s.get((i as u64, Full)).is_some(), "current {i} is there");
            assert!(s.used() <= 330);
            assert!(done.len() < 20);
            s.set_shown(Some((i as u64, Full)));
        }
    }

    #[test]
    fn inflight_counts_and_denied_retries() {
        let mut s = store(250, 10, 0);
        let mut ev = vec![];
        let _fit = s.next_job(false).unwrap();
        let a = s.next_job(false).unwrap();
        assert_eq!(s.reserve(&a, 200, &mut ev), Reserve::Granted);
        let b = s.next_job(false).unwrap();
        assert_eq!(s.reserve(&b, 200, &mut ev), Reserve::Denied);
        assert_ne!(
            s.next_job(false).map(|j| j.key),
            Some(b.key),
            "not retried at once"
        );
        s.finish(&a, 0, 100).unwrap();
        let again = s.next_job(false).unwrap();
        assert_eq!(again.key, b.key);
        assert_eq!(s.reserve(&again, 100, &mut ev), Reserve::Granted);
        assert_eq!(s.reserve(&again, 9999, &mut ev), Reserve::TooBig);
    }

    #[test]
    fn eviction_prefers_distant_and_keeps_shown() {
        let mut s = store(1000, 100, 50);
        drain(&mut s, 100);
        s.set_shown(Some((50, Full)));
        s.focus(80, Forward, false);
        let mut ev = vec![];
        let j = s.next_job(false).unwrap();
        s.finish(&j, 0, 1).unwrap();
        let j = s.next_job(false).unwrap();
        assert_eq!(s.reserve(&j, 890, &mut ev), Reserve::Granted);
        assert!(!ev.is_empty());
        assert!(s.get((50, Full)).is_some());
    }

    #[test]
    fn stale_results_are_refused() {
        let mut s = store(1000, 10, 0);
        let fit = s.next_job(false).unwrap();
        let full = s.next_job(false).unwrap();
        let _ = s.invalidate_fit();
        assert!(!s.wanted(&fit));
        assert_eq!(s.finish(&fit, 5, 1), Err(5));
        assert!(
            s.finish(&full, 5, 1).is_ok(),
            "full size does not depend on the screen"
        );
        let j = s.next_job(false).unwrap();
        let _ = s.set_files(vec![100]);
        assert!(s.finish(&j, 5, 1).is_err());
    }

    #[test]
    fn promote_small_images() {
        let mut s = store(1000, 10, 0);
        let fit = s.next_job(false).unwrap();
        let full = s.promote(fit).unwrap();
        assert_eq!(full.key, (0, Full));
        assert!(s.wanted(&full));
        // Nobody starts the same file twice.
        assert_eq!(s.next_job(false).unwrap().key, (1, Full));
        s.focus(5, Forward, true);
        let j = s.next_job(false).unwrap();
        assert_eq!(j.key, (5, Fit));
        let j = s.promote(j).unwrap();
        assert!(s.wanted(&j));
    }

    #[test]
    fn skipped_preview_goes_to_full() {
        let mut s = store(1000, 10, 0);
        let fit = s.next_job(false).unwrap();
        assert!(s.is_resting_on(0) && !s.is_resting_on(1));
        s.skip(&fit);
        assert_eq!(s.next_job(false).unwrap().key, (0, Full));
        s.focus(5, Forward, true);
        assert!(!s.is_resting_on(5));
        assert!(!s.is_dead((0, Fit)));
    }

    #[test]
    fn failed_file_is_not_retried() {
        let mut s = store(1000, 1, 0);
        let j = s.next_job(false).unwrap();
        s.fail(&j);
        let j = s.next_job(false).unwrap();
        assert_eq!(j.key, (0, Full));
        s.fail(&j);
        assert_eq!(s.next_job(false), None);
    }

    #[test]
    fn shrink_keeps_the_nearest() {
        let mut s = store(10_000, 100, 50);
        drain(&mut s, 100);
        s.set_shown(Some((50, Full)));
        let out = s.shrink_to(200);
        assert!(!out.is_empty() && s.used() <= 200);
        assert!(s.get((50, Full)).is_some() && s.get((51, Full)).is_none() | (s.used() <= 200));
    }
}
