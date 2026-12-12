use std::{
    collections::BTreeSet,
    sync::{Condvar, Mutex, MutexGuard},
};

use rustc_hash::FxHashMap;

struct State<T> {
    targets: FxHashMap<u32, T>,
    dirty: BTreeSet<u32>,
    gone: Vec<u32>,
}

pub(crate) struct Queue<T> {
    state: Mutex<State<T>>,
    ready: Condvar,
}

pub(crate) type Next<T> = (Vec<u32>, Option<(u32, T)>);

impl<T> Default for Queue<T> {
    fn default() -> Self {
        let state = State { targets: FxHashMap::default(), dirty: BTreeSet::new(), gone: Vec::new() };
        Self { state: Mutex::new(state), ready: Condvar::new() }
    }
}

impl<T: Clone> Queue<T> {
    fn lock(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn redraw(&self, id: u32) {
        self.lock().dirty.insert(id);
        self.ready.notify_one();
    }

    pub(crate) fn show(&self, id: u32, target: T) {
        let mut state = self.lock();
        state.targets.insert(id, target);
        state.dirty.insert(id);
        drop(state);
        self.ready.notify_one();
    }

    pub(crate) fn forget(&self, id: u32) {
        let mut state = self.lock();
        if state.targets.remove(&id).is_some() {
            state.gone.push(id);
            drop(state);
            self.ready.notify_one();
        }
    }

    pub(crate) fn next(&self) -> Next<T> {
        let mut state = self.lock();
        loop {
            if !state.gone.is_empty() {
                return (std::mem::take(&mut state.gone), None);
            }
            while let Some(id) = state.dirty.pop_first() {
                if let Some(target) = state.targets.get(&id) {
                    return (Vec::new(), Some((id, target.clone())));
                }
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
}
