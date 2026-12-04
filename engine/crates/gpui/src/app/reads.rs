//! What views read while they are drawn, and whether it changed since.
//!
//! A view drawn last frame can be drawn again from what it drew, without rendering it, while
//! nothing it read has changed since. The app stamps every entity it updates or notifies, and
//! every global it writes, with the count of changes so far, which only goes up. While a window
//! draws, every entity and global read is logged with that count, and each view keeps the
//! stretch of the log it made. What a view read changed when it was stamped after it was read.
//!
//! Scroll handles and list states can be changed without an entity, so a view also keeps a
//! fingerprint of each one its elements tracked, taken when they were painted, and is changed
//! when one differs.
//!
//! A view that writes what it reads as it is built, as every view does to itself while it
//! renders, reads it again after its write, so it is not changed by its own writes.
//!
//! The design follows the retained mode of gpui-fast (<https://github.com/longbridge/gpui-fast>,
//! Apache-2.0), simplified.

use collections::{FxHashMap, TypeIdHashMap};
use std::{
    any::TypeId,
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use crate::EntityId;

/// What a stretch of drawing read, each with the latest count of changes it was read at, sorted.
#[derive(Clone, Default)]
pub(crate) struct Reads {
    pub entities: Rc<[(EntityId, u64)]>,
    pub globals: Rc<[(TypeId, u64)]>,
    /// Each state tracked, with its fingerprint when it was last painted.
    pub states: Rc<[(TrackedState, u64)]>,
}

/// Shared state that can change without an entity, as a scroll handle's.
pub(crate) trait Fingerprint {
    /// What drawing it depends on, as a number that changes when that does. `None` while it
    /// can't be read.
    fn fingerprint(&self) -> Option<u64>;
}

/// State an element tracks that can change without an entity, as a scroll handle's.
#[derive(Clone)]
pub(crate) struct TrackedState {
    /// Tells it apart from others: the address of what it shares.
    key: usize,
    state: Weak<dyn Fingerprint>,
}

impl TrackedState {
    pub fn new<T: Fingerprint + 'static>(state: &Rc<T>) -> Self {
        Self {
            key: Rc::as_ptr(state) as *const () as usize,
            state: Rc::downgrade(state) as Weak<dyn Fingerprint>,
        }
    }

    /// Its fingerprint now. `None` once it's gone.
    fn fingerprint(&self) -> Option<u64> {
        self.state.upgrade()?.fingerprint()
    }
}

/// A fingerprint of `value`, for [`TrackedState`].
pub(crate) fn fingerprint_of(value: impl std::hash::Hash) -> u64 {
    use std::hash::{BuildHasher as _, BuildHasherDefault};
    BuildHasherDefault::<collections::FxHasher>::default().hash_one(value)
}

/// The latest fingerprint of each state, by key.
fn latest_states(mut items: Vec<(TrackedState, u64)>) -> Rc<[(TrackedState, u64)]> {
    // Stable, so the last of each key stays last.
    items.sort_by_key(|(state, _)| state.key);
    let mut kept: Vec<(TrackedState, u64)> = Vec::with_capacity(items.len());
    for item in items {
        match kept.last_mut() {
            Some(last) if last.0.key == item.0.key => *last = item,
            _ => kept.push(item),
        }
    }
    kept.into()
}

impl Reads {
    /// Everything either read.
    pub fn union(&self, other: &Reads) -> Reads {
        if other.entities.is_empty() && other.globals.is_empty() && other.states.is_empty() {
            return self.clone();
        }
        Reads {
            entities: latest(self.entities.iter().chain(other.entities.iter()).copied().collect()),
            globals: latest(self.globals.iter().chain(other.globals.iter()).copied().collect()),
            states: latest_states(
                self.states.iter().chain(other.states.iter()).cloned().collect(),
            ),
        }
    }
}

/// Sorts `items` by key and keeps the latest stamp of each.
fn latest<K: Copy + Ord>(mut items: Vec<(K, u64)>) -> Rc<[(K, u64)]> {
    items.sort_unstable();
    // Sorted by key, then stamp: the last of each key is its latest.
    items.dedup_by(|later, earlier| {
        if later.0 == earlier.0 {
            earlier.1 = later.1;
            true
        } else {
            false
        }
    });
    items.into()
}

/// Where a window's log stood when a stretch of drawing began.
#[derive(Clone, Copy, Default)]
pub(crate) struct ReadMark {
    entities: usize,
    globals: usize,
    states: usize,
}

#[derive(Default)]
pub(crate) struct ReadLog {
    /// On while a window draws.
    logging: Cell<bool>,
    entities: RefCell<Vec<(EntityId, u64)>>,
    globals: RefCell<Vec<(TypeId, u64)>>,
    states: RefCell<Vec<(TrackedState, u64)>>,
    /// Counts changes. Every change is stamped with the count after it.
    count: u64,
    entity_changes: FxHashMap<EntityId, u64>,
    global_changes: TypeIdHashMap<u64>,
}

impl ReadLog {
    /// Starts logging for a window's frame, forgetting what earlier frames read.
    pub fn begin_frame(&mut self) {
        self.entities.get_mut().clear();
        self.globals.get_mut().clear();
        self.states.get_mut().clear();
        self.logging.set(true);
    }

    pub fn end_frame(&mut self) {
        self.logging.set(false);
    }

    #[inline]
    pub fn entity_read(&self, entity: EntityId) {
        if self.logging.get() {
            let read = (entity, self.count);
            let mut entities = self.entities.borrow_mut();
            // Read again right away, as is common, it's logged once.
            if entities.last() != Some(&read) {
                entities.push(read);
            }
        }
    }

    #[inline]
    pub fn global_read(&self, global: TypeId) {
        if self.logging.get() {
            let read = (global, self.count);
            let mut globals = self.globals.borrow_mut();
            if globals.last() != Some(&read) {
                globals.push(read);
            }
        }
    }

    /// Logs `state` as it is now.
    pub fn state_read(&self, state: TrackedState) {
        if self.logging.get()
            && let Some(fingerprint) = state.fingerprint()
        {
            self.states.borrow_mut().push((state, fingerprint));
        }
    }

    pub fn entity_changed(&mut self, entity: EntityId) {
        self.count += 1;
        self.entity_changes.insert(entity, self.count);
    }

    pub fn global_changed(&mut self, global: TypeId) {
        self.count += 1;
        self.global_changes.insert(global, self.count);
    }

    pub fn entity_dropped(&mut self, entity: EntityId) {
        self.entity_changes.remove(&entity);
    }

    pub fn mark(&self) -> ReadMark {
        ReadMark {
            entities: self.entities.borrow().len(),
            globals: self.globals.borrow().len(),
            states: self.states.borrow().len(),
        }
    }

    /// What was read since `mark`.
    pub fn since(&self, mark: ReadMark) -> Reads {
        let entities = self.entities.borrow();
        let globals = self.globals.borrow();
        let states = self.states.borrow();
        Reads {
            entities: latest(entities[mark.entities.min(entities.len())..].to_vec()),
            globals: latest(globals[mark.globals.min(globals.len())..].to_vec()),
            states: latest_states(states[mark.states.min(states.len())..].to_vec()),
        }
    }

    /// Logs `reads` again, for something drawn from last frame inside a stretch being logged.
    pub fn replay(&self, reads: &Reads) {
        if self.logging.get() {
            self.entities.borrow_mut().extend_from_slice(&reads.entities);
            self.globals.borrow_mut().extend_from_slice(&reads.globals);
            self.states.borrow_mut().extend_from_slice(&reads.states);
        }
    }

    /// Whether anything in `reads` changed after it was read.
    pub fn changed(&self, reads: &Reads) -> bool {
        reads.entities.iter().any(|(entity, read_at)| {
            // An entity changed and dropped since is not drawn any more by what read it.
            self.entity_changes.get(entity).is_some_and(|at| at > read_at)
        }) || reads.globals.iter().any(|(global, read_at)| {
            self.global_changes.get(global).is_some_and(|at| at > read_at)
        }) || reads
            .states
            .iter()
            .any(|(state, fingerprint)| state.fingerprint() != Some(*fingerprint))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stretch_sees_changes_made_after_it_read() {
        let mut log = ReadLog::default();
        let [a, b, c]: [EntityId; 3] = [1u64, 2, 3].map(EntityId::from);
        log.entity_read(a);
        assert_eq!(log.mark().entities, 0, "nothing is logged outside frames");

        log.begin_frame();
        log.entity_read(a);
        let mark = log.mark();
        log.entity_read(b);
        log.entity_read(c);
        log.global_read(TypeId::of::<u8>());
        let reads = log.since(mark);
        assert_eq!(reads.entities.len(), 2);
        assert!(!log.changed(&reads));

        log.entity_changed(a);
        assert!(!log.changed(&reads), "a was read before the stretch");
        log.global_changed(TypeId::of::<u8>());
        assert!(log.changed(&reads));
    }

    #[test]
    fn writing_what_it_read_and_reading_it_again_is_no_change() {
        let mut log = ReadLog::default();
        let view = EntityId::from(1u64);
        log.begin_frame();
        let mark = log.mark();
        log.entity_read(view);
        log.entity_changed(view);
        log.entity_read(view);
        let reads = log.since(mark);
        assert_eq!(reads.entities.len(), 1);
        assert!(!log.changed(&reads));

        let both = reads.union(&Reads::default());
        assert!(!log.changed(&both));
        log.entity_changed(view);
        assert!(log.changed(&both));
    }

    #[test]
    fn a_tracked_state_changes_when_its_fingerprint_does() {
        let log = {
            let mut log = ReadLog::default();
            log.begin_frame();
            log
        };
        struct Value(Cell<u64>);
        impl Fingerprint for Value {
            fn fingerprint(&self) -> Option<u64> {
                Some(self.0.get())
            }
        }
        let value = Rc::new(Value(Cell::new(1)));
        let state = TrackedState::new;
        let mark = log.mark();
        log.state_read(state(&value));
        value.0.set(2);
        log.state_read(state(&value));
        let reads = log.since(mark);
        assert_eq!(reads.states.len(), 1, "the latest of each state is kept");
        assert!(!log.changed(&reads));
        value.0.set(3);
        assert!(log.changed(&reads));
    }
}
