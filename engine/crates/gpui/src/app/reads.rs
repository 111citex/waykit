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
//! A view's stretch of the log holds what the views nested in it read too. Each nested view's
//! own stretch is noted as it ends, so what a view read itself can be told from what views in
//! it read: a view that read nothing that changed itself can be drawn from last frame around
//! the views in it that changed.
//!
//! An entity updated outside drawing without being notified, as every `cx.observe` or
//! `cx.subscribe` handler updates its subscriber whether it cares or not, only counts as
//! changed for views drawn inside a view that was notified, which is built again anyway. Notified,
//! or updated while a window draws, it counts as changed for every view that read it.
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

use crate::{EntityId, HitboxId};

/// A hitbox asked whether it's hovered while drawing: whether keyboard input since counted, and
/// the answer.
pub(crate) type HoverRead = (HitboxId, bool, bool);

/// What a stretch of drawing read, each with the latest count of changes it was read at, sorted.
#[derive(Clone, Default)]
pub(crate) struct Reads {
    pub entities: Rc<[(EntityId, u64)]>,
    pub globals: Rc<[(TypeId, u64)]>,
    /// Each state tracked, with its fingerprint when it was last painted.
    pub states: Rc<[(TrackedState, u64)]>,
    /// Each hitbox asked whether it's hovered, with its last answer.
    pub hovers: Rc<[HoverRead]>,
}

/// The last answer of each hitbox asked.
fn latest_hovers(items: Vec<HoverRead>) -> Rc<[HoverRead]> {
    let mut kept: Vec<HoverRead> = Vec::with_capacity(items.len());
    for item in items.into_iter().rev() {
        if !kept
            .iter()
            .any(|known| known.0 == item.0 && known.1 == item.1)
        {
            kept.push(item);
        }
    }
    kept.into()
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
        if other.entities.is_empty()
            && other.globals.is_empty()
            && other.states.is_empty()
            && other.hovers.is_empty()
        {
            return self.clone();
        }
        Reads {
            entities: latest(
                self.entities
                    .iter()
                    .chain(other.entities.iter())
                    .copied()
                    .collect(),
            ),
            globals: latest(
                self.globals
                    .iter()
                    .chain(other.globals.iter())
                    .copied()
                    .collect(),
            ),
            states: latest_states(
                self.states
                    .iter()
                    .chain(other.states.iter())
                    .cloned()
                    .collect(),
            ),
            hovers: latest_hovers(
                self.hovers
                    .iter()
                    .chain(other.hovers.iter())
                    .copied()
                    .collect(),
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

/// The window's pointer position, modifier keys and caps lock, read while a view was drawn.
/// Logged as a global, and changed when any of them is.
pub(crate) struct AmbientInput;

/// A stretch of the log being recorded for a view. See [`ReadLog::begin`].
#[must_use]
pub(crate) struct Recording {
    mark: ReadMark,
}

/// What a recorded stretch read.
pub(crate) struct Recorded {
    /// Everything, the views nested in it included.
    pub all: Reads,
    /// What it read itself, outside the views nested in it.
    pub own: Reads,
}

/// Where a window's log stood when a stretch of drawing began.
#[derive(Clone, Copy, Default)]
pub(crate) struct ReadMark {
    entities: usize,
    globals: usize,
    states: usize,
    hovers: usize,
}

#[derive(Default)]
pub(crate) struct ReadLog {
    /// On while a window draws.
    logging: Cell<bool>,
    entities: RefCell<Vec<(EntityId, u64)>>,
    globals: RefCell<Vec<(TypeId, u64)>>,
    states: RefCell<Vec<(TrackedState, u64)>>,
    hovers: RefCell<Vec<HoverRead>>,
    /// For each recording open, innermost last, the stretches the recordings nested in it took.
    open: RefCell<Vec<Vec<(ReadMark, ReadMark)>>>,
    /// Counts changes. Every change is stamped with the count after it.
    count: u64,
    entity_changes: FxHashMap<EntityId, u64>,
    /// When each entity was last updated outside drawing, without being notified.
    entity_updates: FxHashMap<EntityId, u64>,
    global_changes: TypeIdHashMap<u64>,
}

impl ReadLog {
    /// Starts logging for a window's frame, forgetting what earlier frames read.
    pub fn begin_frame(&mut self) {
        self.entities.get_mut().clear();
        self.globals.get_mut().clear();
        self.states.get_mut().clear();
        self.hovers.get_mut().clear();
        self.open.get_mut().clear();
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

    /// Logs hitboxes asked whether they're hovered.
    pub fn hovers_read(&self, hovers: impl IntoIterator<Item = HoverRead>) {
        if self.logging.get() {
            self.hovers.borrow_mut().extend(hovers);
        }
    }

    pub fn entity_changed(&mut self, entity: EntityId) {
        self.count += 1;
        self.entity_changes.insert(entity, self.count);
    }

    /// Notes `entity` updated: changed if a window is drawing, updated otherwise.
    pub fn entity_leased(&mut self, entity: EntityId) {
        if self.logging.get() {
            self.entity_changed(entity);
        } else {
            self.count += 1;
            self.entity_updates.insert(entity, self.count);
        }
    }

    pub fn global_changed(&mut self, global: TypeId) {
        self.count += 1;
        self.global_changes.insert(global, self.count);
    }

    pub fn entity_dropped(&mut self, entity: EntityId) {
        self.entity_changes.remove(&entity);
        self.entity_updates.remove(&entity);
    }

    pub fn mark(&self) -> ReadMark {
        ReadMark {
            entities: self.entities.borrow().len(),
            globals: self.globals.borrow().len(),
            states: self.states.borrow().len(),
            hovers: self.hovers.borrow().len(),
        }
    }

    /// What was read since `mark`.
    #[cfg(test)]
    fn since(&self, mark: ReadMark) -> Reads {
        self.between(mark, self.mark(), &[])
    }

    /// Starts recording a view's stretch, nested in any recording open.
    pub fn begin(&self) -> Recording {
        self.open.borrow_mut().push(Vec::new());
        Recording { mark: self.mark() }
    }

    /// Ends the innermost recording, which is `recording`.
    pub fn end(&self, recording: Recording) -> Recorded {
        let nested = self.open.borrow_mut().pop().unwrap_or_default();
        let end = self.mark();
        let recorded = Recorded {
            all: self.between(recording.mark, end, &[]),
            own: self.between(recording.mark, end, &nested),
        };
        self.nested_stretch(recording.mark, end);
        recorded
    }

    /// Notes a stretch as nested in the innermost recording open.
    fn nested_stretch(&self, start: ReadMark, end: ReadMark) {
        if let Some(parent) = self.open.borrow_mut().last_mut() {
            parent.push((start, end));
        }
    }

    /// What was read from `start` to `end`, but in `skip`.
    fn between(&self, start: ReadMark, end: ReadMark, skip: &[(ReadMark, ReadMark)]) -> Reads {
        fn pick<T: Clone>(
            log: &[T],
            range: (usize, usize),
            skip: impl Iterator<Item = (usize, usize)>,
        ) -> Vec<T> {
            let (start, end) = (range.0.min(log.len()), range.1.min(log.len()));
            let mut picked = Vec::with_capacity(end - start);
            let mut at = start;
            for (from, to) in skip {
                let (from, to) = (from.clamp(at, end), to.clamp(at, end));
                picked.extend_from_slice(&log[at..from]);
                at = to;
            }
            picked.extend_from_slice(&log[at..end]);
            picked
        }
        let entities = self.entities.borrow();
        let globals = self.globals.borrow();
        let states = self.states.borrow();
        let hovers = self.hovers.borrow();
        Reads {
            entities: latest(pick(
                &entities,
                (start.entities, end.entities),
                skip.iter().map(|(a, b)| (a.entities, b.entities)),
            )),
            globals: latest(pick(
                &globals,
                (start.globals, end.globals),
                skip.iter().map(|(a, b)| (a.globals, b.globals)),
            )),
            states: latest_states(pick(
                &states,
                (start.states, end.states),
                skip.iter().map(|(a, b)| (a.states, b.states)),
            )),
            hovers: latest_hovers(pick(
                &hovers,
                (start.hovers, end.hovers),
                skip.iter().map(|(a, b)| (a.hovers, b.hovers)),
            )),
        }
    }

    /// Logs `reads` again, for something drawn from last frame.
    fn replay(&self, reads: &Reads) {
        if self.logging.get() {
            self.entities
                .borrow_mut()
                .extend_from_slice(&reads.entities);
            self.globals.borrow_mut().extend_from_slice(&reads.globals);
            self.states.borrow_mut().extend_from_slice(&reads.states);
            self.hovers.borrow_mut().extend_from_slice(&reads.hovers);
        }
    }

    /// Logs again what a view drawn from last frame read, as nested in the recording open.
    pub fn replay_nested(&self, reads: &Reads) {
        let start = self.mark();
        self.replay(reads);
        self.nested_stretch(start, self.mark());
    }

    /// Logs again what the view being recorded read itself last frame.
    pub fn replay_own(&self, reads: &Reads) {
        self.replay(reads);
    }

    /// Whether anything in `reads` changed after it was read, for a view inside a view that
    /// was notified when `in_notified`.
    pub fn changed(
        &self,
        reads: &Reads,
        in_notified: bool,
        hovered: &dyn Fn(HitboxId, bool) -> bool,
    ) -> bool {
        reads.entities.iter().any(|(entity, read_at)| {
            // An entity changed and dropped since is not drawn any more by what read it.
            self.entity_changes
                .get(entity)
                .is_some_and(|at| at > read_at)
                || (in_notified
                    && self
                        .entity_updates
                        .get(entity)
                        .is_some_and(|at| at > read_at))
        }) || reads.globals.iter().any(|(global, read_at)| {
            self.global_changes
                .get(global)
                .is_some_and(|at| at > read_at)
        }) || reads
            .states
            .iter()
            .any(|(state, fingerprint)| state.fingerprint() != Some(*fingerprint))
            || reads
                .hovers
                .iter()
                .any(|&(hitbox, ignoring_keys, was)| hovered(hitbox, ignoring_keys) != was)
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
        assert!(!log.changed(&reads, true, &|_, _| false));

        log.entity_changed(a);
        assert!(
            !log.changed(&reads, true, &|_, _| false),
            "a was read before the stretch"
        );
        log.global_changed(TypeId::of::<u8>());
        assert!(log.changed(&reads, true, &|_, _| false));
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
        assert!(!log.changed(&reads, true, &|_, _| false));

        let both = reads.union(&Reads::default());
        assert!(!log.changed(&both, true, &|_, _| false));
        log.entity_changed(view);
        assert!(log.changed(&both, true, &|_, _| false));
    }

    #[test]
    fn what_a_view_read_itself_leaves_out_the_views_in_it() {
        let mut log = ReadLog::default();
        let [outer, inner, replayed, after]: [EntityId; 4] = [1u64, 2, 3, 4].map(EntityId::from);
        log.begin_frame();
        let recording = log.begin();
        log.entity_read(outer);
        let nested = log.begin();
        log.entity_read(inner);
        let nested = log.end(nested);
        assert_eq!(nested.own.entities.len(), 1);
        log.replay_nested(&Reads {
            entities: [(replayed, 0)].into(),
            ..Reads::default()
        });
        log.entity_read(after);
        let recorded = log.end(recording);
        let ids =
            |reads: &Reads| -> Vec<EntityId> { reads.entities.iter().map(|(id, _)| *id).collect() };
        assert_eq!(ids(&recorded.all), [outer, inner, replayed, after]);
        assert_eq!(ids(&recorded.own), [outer, after]);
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
        assert!(!log.changed(&reads, true, &|_, _| false));
        value.0.set(3);
        assert!(log.changed(&reads, true, &|_, _| false));
    }
}
