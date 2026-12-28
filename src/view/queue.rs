use std::{
    collections::VecDeque,
    sync::{Condvar, Mutex, MutexGuard},
};

use rustc_hash::{FxHashMap, FxHashSet};

struct State<T> {
    targets: FxHashMap<u32, T>,
    dirty: VecDeque<u32>,
    dirty_set: FxHashSet<u32>,
    gone: Vec<u32>,
}

pub(crate) struct Queue<T> {
    state: Mutex<State<T>>,
    ready: Condvar,
}

pub(crate) type Next<T> = (Vec<u32>, Option<(u32, T)>);

impl<T> Default for Queue<T> {
    fn default() -> Self {
        let state = State {
            targets: FxHashMap::default(),
            dirty: VecDeque::new(),
            dirty_set: FxHashSet::default(),
            gone: Vec::new(),
        };
        Self { state: Mutex::new(state), ready: Condvar::new() }
    }
}

impl<T: Clone> Queue<T> {
    fn lock(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn redraw(&self, id: u32) {
        let mut state = self.lock();
        if state.targets.contains_key(&id) && state.dirty_set.insert(id) {
            state.dirty.push_back(id);
            drop(state);
            self.ready.notify_one();
        }
    }

    #[cfg_attr(not(any(target_os = "android", windows, test)), allow(dead_code))]
    pub(crate) fn redraw_all(&self) {
        let mut state = self.lock();
        let State { targets, dirty, dirty_set, .. } = &mut *state;
        dirty.extend(targets.keys().filter(|id| dirty_set.insert(**id)));
        drop(state);
        self.ready.notify_one();
    }

    pub(crate) fn show(&self, id: u32, target: T) {
        let mut state = self.lock();
        state.targets.insert(id, target);
        if state.dirty_set.insert(id) {
            state.dirty.push_back(id);
            drop(state);
            self.ready.notify_one();
        }
    }

    pub(crate) fn forget(&self, id: u32) {
        let mut state = self.lock();
        state.dirty_set.remove(&id);
        if state.targets.remove(&id).is_some() {
            state.gone.push(id);
            drop(state);
            self.ready.notify_one();
        }
    }

    pub(crate) fn next(&self) -> Next<T> {
        let mut state = self.lock();
        loop {
            let next = loop {
                let Some(id) = state.dirty.pop_front() else {
                    break None;
                };
                if !state.dirty_set.remove(&id) {
                    continue;
                }
                if let Some(target) = state.targets.get(&id) {
                    break Some((id, target.clone()));
                }
            };
            let gone = std::mem::take(&mut state.gone);
            if !gone.is_empty() || next.is_some() {
                return (gone, next);
            }
            state = self.ready.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_redraw_waits_for_its_target_and_a_forgotten_one_is_reported() {
        let queue = Queue::default();
        queue.redraw(1);
        queue.show(2, "b");
        assert_eq!(queue.next(), (vec![], Some((2, "b"))));
        queue.show(1, "a");
        assert_eq!(queue.next(), (vec![], Some((1, "a"))));
        queue.forget(1);
        queue.forget(3);
        assert_eq!(queue.next(), (vec![1], None));
    }

    #[test]
    fn repeated_redraws_do_not_starve_other_targets() {
        let queue = Queue::default();
        queue.show(1, "a");
        queue.show(2, "b");
        queue.redraw(1);
        assert_eq!(queue.next(), (vec![], Some((1, "a"))));
        queue.redraw(1);
        assert_eq!(queue.next(), (vec![], Some((2, "b"))));
        assert_eq!(queue.next(), (vec![], Some((1, "a"))));
    }

    #[test]
    fn redraw_skips_absent_and_already_dirty_targets() {
        let queue = Queue::default();
        queue.redraw(1);
        {
            let state = queue.lock();
            assert!(state.dirty.is_empty());
            assert!(state.dirty_set.is_empty());
        }
        queue.show(1, "a");
        queue.redraw(1);
        queue.redraw(1);
        queue.show(2, "b");
        assert_eq!(queue.lock().dirty.len(), 2);
        assert_eq!(queue.next(), (vec![], Some((1, "a"))));
        assert_eq!(queue.next(), (vec![], Some((2, "b"))));
        let state = queue.lock();
        assert!(state.dirty.is_empty());
        assert!(state.dirty_set.is_empty());
    }

    #[test]
    fn redraw_all_marks_every_target_once() {
        let queue = Queue::default();
        queue.show(1, "a");
        queue.show(2, "b");
        queue.next();
        queue.redraw_all();
        assert_eq!(queue.lock().dirty.len(), 2);
        let mut drawn = [queue.next().1, queue.next().1].map(|job| job.map(|(id, _)| id));
        drawn.sort_unstable();
        assert_eq!(drawn, [Some(1), Some(2)]);
    }

    #[test]
    fn next_returns_gone_together_with_next_target() {
        let queue = Queue::default();
        queue.show(1, "a");
        queue.show(2, "b");
        queue.forget(1);
        queue.show(1, "c");
        assert_eq!(queue.next(), (vec![1], Some((1, "c"))));
        assert_eq!(queue.next(), (vec![], Some((2, "b"))));
        assert!(queue.lock().dirty_set.is_empty());
    }
}
