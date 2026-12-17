//! Wheel scrolling that glides, along the same curve as Chrome's.

use crate::{App, EntityId, LiveScroll, Pixels, Point, ScrollLayerId, ScrollMotion, Window, px};
use parking_lot::Mutex;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// How far a wheel's line is: 120 pixels for a notch of three, as in Chrome.
pub(crate) const PIXELS_PER_LINE: Pixels = px(40.);

/// Distances under this are treated as nothing left to scroll.
const EPSILON: f64 = 0.01;

/// A cubic bezier from (0, 0) to (1, 1).
#[derive(Clone, Copy, Debug)]
struct Bezier {
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
}

impl Bezier {
    /// Ease in and out, starting with `slope`.
    fn with_initial_slope(slope: f64) -> Self {
        let x1 = 0.42;
        Self {
            x1,
            y1: x1 * slope.clamp(-1000., 1000.),
            x2: 0.58,
            y2: 1.,
        }
    }

    fn at(a: f64, b: f64, t: f64) -> f64 {
        let u = 1. - t;
        3. * u * u * t * a + 3. * u * t * t * b + t * t * t
    }

    fn derivative(a: f64, b: f64, t: f64) -> f64 {
        let u = 1. - t;
        3. * u * u * a + 6. * u * t * (b - a) + 3. * t * t * (1. - b)
    }

    /// The parameter where the curve has `x`. `x` only ever grows along these curves.
    fn parameter(&self, x: f64) -> f64 {
        let (mut low, mut high) = (0., 1.);
        for _ in 0..50 {
            let middle = (low + high) / 2.;
            if Self::at(self.x1, self.x2, middle) < x {
                low = middle;
            } else {
                high = middle;
            }
        }
        (low + high) / 2.
    }

    fn value(&self, x: f64) -> f64 {
        if x <= 0. {
            0.
        } else if x >= 1. {
            1.
        } else {
            Self::at(self.y1, self.y2, self.parameter(x))
        }
    }

    fn slope(&self, x: f64) -> f64 {
        let t = self.parameter(x.clamp(0., 1.));
        let dx = Self::derivative(self.x1, self.x2, t);
        if dx.abs() < 1e-9 {
            0.
        } else {
            Self::derivative(self.y1, self.y2, t) / dx
        }
    }
}

/// How long a glide over `distance` takes: longer ones are quicker for their length.
fn duration_for(distance: f64) -> f64 {
    const SHORT: f64 = 120.;
    const LONG: f64 = 480.;
    const SLOWEST: f64 = 12. / 60.;
    const QUICKEST: f64 = 6. / 60.;
    let along = ((distance.abs() - SHORT) / (LONG - SHORT)).clamp(0., 1.);
    SLOWEST + (QUICKEST - SLOWEST) * along
}

/// The steepest a glide starts by itself, against one that takes its time all the way.
const QUICKEST_START: f64 = 1.5;

/// The least slope to start a long way with. Two notches still start as they always did.
fn eagerness(distance: f64) -> f64 {
    QUICKEST_START * ((distance.abs() - 240.) / 360.).clamp(0., 1.)
}

/// One axis of a glide. Positions are in logical pixels.
#[derive(Clone, Copy, Debug)]
pub struct ScrollGlide {
    start: f64,
    target: f64,
    began: Duration,
    duration: f64,
    curve: Bezier,
}

impl ScrollGlide {
    /// A glide from `position` to `target`, beginning at `now`.
    pub fn new(position: f64, target: f64, now: Duration) -> Self {
        Self {
            start: position,
            target,
            began: now,
            duration: duration_for(target - position),
            // Ease in and out, starting from rest.
            curve: Bezier::with_initial_slope(0.),
        }
    }

    /// Where it ends.
    pub fn target(&self) -> f64 {
        self.target
    }

    fn progress(&self, now: Duration) -> f64 {
        if self.duration <= 0. {
            return 1.;
        }
        (now.saturating_sub(self.began).as_secs_f64() / self.duration).clamp(0., 1.)
    }

    /// Where it is at `now`.
    pub fn position(&self, now: Duration) -> f64 {
        self.start + (self.target - self.start) * self.curve.value(self.progress(now))
    }

    /// Pixels per second at `now`.
    pub fn velocity(&self, now: Duration) -> f64 {
        if self.is_done(now) {
            return 0.;
        }
        self.curve.slope(self.progress(now)) * (self.target - self.start) / self.duration
    }

    /// Whether it has ended by `now`.
    pub fn is_done(&self, now: Duration) -> bool {
        self.progress(now) >= 1.
    }

    /// Glides on to a new target, keeping its speed unless it has to turn around.
    ///
    /// Unlike Chrome, it turns at once, and starts quicker the further it has to go: a fast spin
    /// shouldn't have to pull the page along.
    pub fn retarget(&mut self, target: f64, now: Duration) {
        self.retarget_with_start(target, now, 0.);
    }

    /// Gets to the same target sooner, for notches that ask for more than there is.
    fn hurry(&mut self, now: Duration) {
        /// Quick enough to feel done, without jumping.
        const SHORTEST: f64 = 0.04;
        if self.is_done(now) {
            return;
        }
        let position = self.position(now);
        let distance = self.target - position;
        if distance.abs() < EPSILON {
            return;
        }
        let left = self.duration * (1. - self.progress(now));
        let duration = (left * 0.5).max(SHORTEST).min(left);
        let velocity = self.velocity(now);
        *self = Self {
            start: position,
            target: self.target,
            began: now,
            duration,
            curve: Bezier::with_initial_slope((velocity * duration / distance).max(QUICKEST_START)),
        };
    }

    /// Like [`Self::retarget`], starting with at least slope `start`.
    fn retarget_with_start(&mut self, target: f64, now: Duration, start: f64) {
        if (self.target - target).abs() < EPSILON {
            self.target = target;
            return;
        }
        let position = self.position(now);
        let distance = target - position;
        let mut velocity = self.velocity(now);
        // Pushing off quickly when it turns, or it would feel stuck.
        let turns = velocity * distance < 0.;
        if turns {
            velocity = 0.;
        }
        if self.is_done(now) {
            *self = Self::new(position, target, now);
            return;
        }
        let mut duration = duration_for(distance);
        // A short way left at high speed would bounce if it took the usual time.
        if velocity.abs() >= EPSILON {
            let bound = distance / velocity * 2.5;
            if bound >= 0. {
                duration = duration.min(bound);
            }
        }
        if distance.abs() < EPSILON || duration < EPSILON {
            duration = 0.;
        }
        let slope = if duration > 0. {
            (velocity * duration / distance).max(if turns {
                QUICKEST_START
            } else {
                eagerness(distance).max(start)
            })
        } else {
            0.
        };
        *self = Self {
            start: if duration > 0. { position } else { target },
            target,
            began: now,
            duration,
            curve: Bezier::with_initial_slope(slope),
        };
    }
}

/// The glide of one scroll area, stepped by whichever thread moves it. Its positions count from
/// wherever it was first used.
#[derive(Default)]
struct WheelMotion(Mutex<WheelState>);

#[derive(Default)]
struct WheelState {
    glide: Option<ScrollGlide>,
    /// Only runs while there are steps, so a wait in between doesn't skip any movement.
    time: Duration,
    position: f64,
    /// The last notch's direction.
    direction: f64,
    /// The first notch the other way came in, at this time, and may be the start of a spin.
    turned_at: Option<Instant>,
}

/// Notches closer together than this are a spin.
const SPIN: Duration = Duration::from_millis(120);

impl WheelMotion {
    /// Adds `delta`, with `before` and `after` left to scroll. `false` if that's nothing.
    fn add(&self, delta: f64, before: f64, after: f64) -> bool {
        self.add_at(delta, before, after, Instant::now())
    }

    fn add_at(&self, delta: f64, before: f64, after: f64, at: Instant) -> bool {
        let mut state = self.0.lock();
        // A spin the other way, even from a stop, starts fast instead of easing in. One notch
        // alone keeps its usual start, so this takes a second one right behind it.
        let direction = delta.signum();
        let turned = state.direction != 0. && state.direction != direction;
        state.direction = direction;
        let spins = state
            .turned_at
            .is_some_and(|turned_at| at.saturating_duration_since(turned_at) < SPIN);
        state.turned_at = if turned { Some(at) } else { None };
        let start = if spins && !turned { QUICKEST_START } else { 0. };
        let (now, position) = (state.time, state.position);
        // Turning back counts from here: what was left of the other way is called off.
        let from = match &state.glide {
            Some(glide) if (glide.target() - position) * delta >= 0. => glide.target(),
            _ => position,
        };
        let target = (from + delta).clamp(position - before.max(0.), position + after.max(0.));
        if (target - from).abs() < EPSILON {
            // It's on its way to the end already, and can only get there sooner.
            return match &mut state.glide {
                Some(glide) if (glide.target() - position).abs() >= EPSILON => {
                    glide.hurry(now);
                    true
                }
                _ => false,
            };
        }
        match &mut state.glide {
            Some(glide) => glide.retarget_with_start(target, now, start),
            None => state.glide = Some(ScrollGlide::new(position, target, now)),
        }
        true
    }

    /// Pixels still to go, negative when up.
    fn remaining(&self) -> f64 {
        let state = self.0.lock();
        state
            .glide
            .as_ref()
            .map_or(0., |glide| glide.target() - state.position)
    }

    fn stop(&self) {
        self.0.lock().glide = None;
    }
}

impl ScrollMotion for WheelMotion {
    fn step(&self, measured: Option<Duration>) -> f32 {
        let mut state = self.0.lock();
        state.time += measured.unwrap_or_default();
        let Some(glide) = state.glide else {
            return 0.;
        };
        let position = glide.position(state.time);
        let moved = position - state.position;
        state.position = position;
        if glide.is_done(state.time) {
            state.glide = None;
        }
        moved as f32
    }

    fn is_active(&self) -> bool {
        self.0.lock().glide.is_some()
    }
}

/// What a glide scrolls.
pub(crate) enum ScrollTarget {
    /// A scroll offset, along one axis.
    Offset(Rc<RefCell<Point<Pixels>>>, crate::Axis),
    List(crate::WeakListState),
}

impl ScrollTarget {
    /// How far it's scrolled along its axis, from its start.
    fn top(&self) -> Pixels {
        match self {
            Self::Offset(offset, crate::Axis::Vertical) => -offset.borrow().y,
            Self::Offset(offset, crate::Axis::Horizontal) => -offset.borrow().x,
            Self::List(list) => list.upgrade().map_or(px(0.), |list| list.glide_top()),
        }
    }

    fn move_by(&self, delta: Pixels, max: Pixels) {
        match self {
            Self::Offset(offset, axis) => {
                let mut offset = offset.borrow_mut();
                let along = match axis {
                    crate::Axis::Vertical => &mut offset.y,
                    crate::Axis::Horizontal => &mut offset.x,
                };
                *along = (*along - delta).clamp(-max, px(0.));
            }
            Self::List(list) => {
                if let Some(list) = list.upgrade() {
                    list.glide_by(delta);
                }
            }
        }
    }
}

/// What a scroll area with `smooth_scroll` keeps between frames.
pub(crate) struct SmoothScroll {
    pub(crate) layer: ScrollLayerId,
    motion: Arc<WheelMotion>,
    live: Arc<LiveScroll>,
    target: ScrollTarget,
    /// Whether there are rows above and below that haven't been measured.
    unmeasured: Cell<(bool, bool)>,
    max: Cell<Pixels>,
    height: Cell<Pixels>,
    /// How much to paint above and below the view in this frame.
    overscan: Cell<(Pixels, Pixels)>,
    running: Cell<bool>,
    last_step: Cell<Option<Instant>>,
}

impl SmoothScroll {
    pub(crate) fn new(target: ScrollTarget) -> Rc<Self> {
        let motion = Arc::new(WheelMotion::default());
        Rc::new(Self {
            layer: ScrollLayerId::new(),
            live: LiveScroll::new(motion.clone()),
            motion,
            target,
            unmeasured: Cell::default(),
            max: Cell::default(),
            height: Cell::default(),
            overscan: Cell::default(),
            running: Cell::default(),
            last_step: Cell::default(),
        })
    }

    /// Whether it scrolls `offset` along `axis`.
    pub(crate) fn scrolls(&self, offset: &Rc<RefCell<Point<Pixels>>>, axis: crate::Axis) -> bool {
        matches!(&self.target, ScrollTarget::Offset(own, own_axis) if Rc::ptr_eq(own, offset) && *own_axis == axis)
    }

    /// The way it scrolls.
    pub(crate) fn axis(&self) -> crate::Axis {
        match &self.target {
            ScrollTarget::Offset(_, axis) => *axis,
            ScrollTarget::List(_) => crate::Axis::Vertical,
        }
    }

    pub(crate) fn set_unmeasured(&self, above: bool, below: bool) {
        self.unmeasured.set((above, below));
    }

    /// Called from each prepaint, with how far it can scroll and how long the view is, along
    /// its axis.
    pub(crate) fn update(self: &Rc<Self>, max: Pixels, height: Pixels, window: &mut Window) {
        self.max.set(max);
        self.height.set(height);
        let this = self.clone();
        window.keep_scroll_layer_live(self.layer, &self.live, move |scale| this.follow(scale));
    }

    /// Decides how much to paint past the view: room for a notch, and more where a glide is
    /// going. Once a frame, since the render thread may move on in the middle of one.
    pub(crate) fn plan_overscan(&self) {
        let little = px(160.);
        let most = (self.height.get() * 1.5).max(little);
        let remaining = px(self.motion.remaining() as f32);
        self.overscan.set((
            (-remaining).clamp(little, most),
            remaining.clamp(little, most),
        ));
    }

    /// How much to paint above and below the view.
    pub(crate) fn overscan(&self) -> (Pixels, Pixels) {
        self.overscan.get()
    }

    /// Takes over what the render thread has moved.
    fn follow(&self, scale: f32) {
        let old_scale = self.live.scale();
        let moved = self.live.take_unsynced();
        if moved != 0 {
            self.target
                .move_by(px(moved as f32 / old_scale), self.max.get());
        }
        self.live.set_room(
            f32::from(self.target.top()),
            f32::from(self.max.get()),
            scale,
        );
    }

    /// Scrolls down by `delta`. `false` at the end.
    pub(crate) fn scroll_by(
        self: &Rc<Self>,
        delta: Pixels,
        view: EntityId,
        window: &mut Window,
    ) -> bool {
        self.follow(window.scale_factor());
        // Past what's measured there's no telling, so the way is left open.
        let far = px(1e6);
        let (above, below) = self.unmeasured.get();
        let top = self.target.top();
        let left = self.max.get() - top + if below { far } else { px(0.) };
        let top = top + if above { far } else { px(0.) };
        if !self
            .motion
            .add(f64::from(delta), f64::from(top), f64::from(left))
        {
            return false;
        }
        self.live.wake();
        if !self.running.replace(true) {
            self.last_step.set(None);
            self.schedule(view, window);
        }
        true
    }

    /// Ends a glide where it is, for a touchpad or a jump to take over.
    pub(crate) fn stop(&self, scale: f32) {
        self.motion.stop();
        self.live.drop_waiting();
        self.follow(scale);
    }

    fn schedule(self: &Rc<Self>, view: EntityId, window: &mut Window) {
        let this = self.clone();
        window.on_next_frame(move |window, cx| this.frame(view, window, cx));
    }

    fn frame(self: &Rc<Self>, view: EntityId, window: &mut Window, cx: &mut App) {
        if let ScrollTarget::List(list) = &self.target
            && let Some(list) = list.upgrade()
        {
            self.follow(window.scale_factor());
            list.glided(window, cx);
        }
        if !self.live.is_active() {
            self.running.set(false);
            // Hitboxes and what's under the pointer catch up with where it ended.
            window.notify_scrolled(view, cx);
            return;
        }
        if self.live.render_driven() {
            self.last_step.set(None);
            // More rows before the painted ones run out.
            let (above, below) = self.overscan.get();
            let ahead = if self.motion.remaining() < 0. {
                above
            } else {
                below
            };
            if self.live.distance_from_painted() > f32::from(ahead) / 4. {
                window.notify_scrolled(view, cx);
            }
            window.present_this_frame();
        } else {
            let now = Instant::now();
            let measured = self.last_step.replace(Some(now)).map(|last| now - last);
            let moved = px(self.motion.step(measured));
            self.target.move_by(moved, self.max.get());
            window.notify_scrolled(view, cx);
        }
        self.schedule(view, window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn durations_follow_distance() {
        assert!((duration_for(10.) - 0.2).abs() < 1e-9);
        assert!((duration_for(-120.) - 0.2).abs() < 1e-9);
        assert!((duration_for(300.) - 0.15).abs() < 1e-9);
        assert!((duration_for(5000.) - 0.1).abs() < 1e-9);
    }

    #[test]
    fn a_glide_starts_and_ends_exactly_and_is_halfway_in_the_middle() {
        let glide = ScrollGlide::new(50., 150., ms(1000));
        assert_eq!(glide.position(ms(1000)), 50.);
        assert!((glide.position(ms(1100)) - 100.).abs() < 1e-6);
        assert_eq!(glide.position(ms(1200)), 150.);
        assert!(glide.is_done(ms(1200)));
        assert_eq!(glide.velocity(ms(1200)), 0.);
    }

    #[test]
    fn a_glide_never_goes_backward() {
        let glide = ScrollGlide::new(0., 400., ms(0));
        let mut last = 0.;
        for at in 0..250 {
            let position = glide.position(ms(at));
            assert!(position >= last);
            last = position;
        }
    }

    #[test]
    fn retargeting_keeps_place_and_speed() {
        for at in [20, 60, 100, 140] {
            let before = ScrollGlide::new(0., 100., ms(0));
            let mut after = before;
            after.retarget(200., ms(at));
            assert!((after.position(ms(at)) - before.position(ms(at))).abs() < 1e-6);
            let (old, new) = (before.velocity(ms(at)), after.velocity(ms(at)));
            assert!((old - new).abs() < old.abs() * 0.01 + 1., "{old} {new}");
            assert_eq!(after.position(ms(at + 250)), 200.);
        }
    }

    #[test]
    fn a_fast_spin_back_turns_at_once_and_loses_no_notch() {
        let motion = WheelMotion::default();
        motion.add(120., 5000., 5000.);
        motion.step(None);
        let mut moved = 0.;
        for _ in 0..10 {
            motion.step(Some(ms(6)));
        }
        for notch in 0..15 {
            motion.add(-120., 5000., 5000.);
            for _ in 0..7 {
                let step = motion.step(Some(ms(6)));
                assert!(step <= 0.001, "went on the wrong way in notch {notch}");
                moved += step;
            }
            if notch == 2 {
                assert!(moved < -100., "only {moved} after three notches");
            }
        }
        for _ in 0..60 {
            moved += motion.step(Some(ms(6)));
        }
        assert!((moved + 1800.).abs() < 0.1, "{moved}");
    }

    #[test]
    fn the_first_notch_back_is_felt_at_once() {
        for at in [3, 8, 15, 25] {
            let motion = WheelMotion::default();
            motion.add(120., 5000., 5000.);
            motion.step(None);
            for _ in 0..at {
                motion.step(Some(ms(6)));
            }
            motion.add(-120., 5000., 5000.);
            let moved: f32 = (0..5).map(|_| motion.step(Some(ms(6)))).sum();
            assert!(moved < -18., "only {moved} in 30 ms, turned at frame {at}");
        }
    }

    /// How far a spin of four notches 25 ms apart gets in 80 ms, after a notch of `first` that
    /// came to rest.
    fn spin_up_after(first: f64) -> f32 {
        let motion = WheelMotion::default();
        let start = Instant::now();
        motion.add_at(first, 5000., 5000., start);
        motion.step(None);
        for _ in 0..60 {
            motion.step(Some(ms(6)));
        }
        assert!(!motion.is_active());
        let mut moved = 0.;
        for frame in 0..16 {
            if frame % 5 == 0 {
                let at = start + ms(1000 + frame * 5);
                motion.add_at(-120., 5000., 5000., at);
            }
            moved += motion.step(Some(ms(5)));
        }
        -moved
    }

    #[test]
    fn a_spin_the_other_way_from_a_stop_starts_faster() {
        let (same_way, other_way) = (spin_up_after(-120.), spin_up_after(120.));
        assert!(other_way > same_way * 1.4, "{other_way} after {same_way}");
    }

    /// Frames of 5 ms that it takes to go the one notch that's left, for `notches` 25 ms apart.
    fn frames_to_the_end(notches: usize) -> usize {
        let motion = WheelMotion::default();
        let mut moved = 0f32;
        for frame in 0..100 {
            if frame % 5 == 0 && frame / 5 < notches {
                motion.add(-120., f64::from(120. + moved), 5000.);
            }
            moved += motion.step(Some(ms(5)));
            assert!(moved > -120.01, "went past the end");
            if moved < -119.9 {
                return frame;
            }
        }
        panic!("never got there: {moved}");
    }

    #[test]
    fn notches_past_the_end_get_there_sooner() {
        let (one, three) = (frames_to_the_end(1), frames_to_the_end(3));
        assert!(three * 10 < one * 7, "{three} of {one} frames");
    }

    #[test]
    fn single_notches_either_way_keep_their_usual_start() {
        let first_steps = |first: f64| -> Vec<f32> {
            let motion = WheelMotion::default();
            let start = Instant::now();
            motion.add_at(first, 5000., 5000., start);
            motion.step(None);
            for _ in 0..60 {
                motion.step(Some(ms(6)));
            }
            motion.add_at(-120., 5000., 5000., start + ms(1000));
            (0..10).map(|_| motion.step(Some(ms(6)))).collect()
        };
        for (same, other) in first_steps(-120.).iter().zip(first_steps(120.)) {
            assert!((same - other).abs() < 0.01, "{same} {other}");
        }
    }

    #[test]
    fn turning_back_and_retargeting_after_the_end_arrive() {
        let mut glide = ScrollGlide::new(0., 300., ms(0));
        glide.retarget(-100., ms(50));
        assert_eq!(glide.position(ms(1000)), -100.);
        glide.retarget(40., ms(2000));
        assert_eq!(glide.position(ms(2000)), -100.);
        assert_eq!(glide.position(ms(3000)), 40.);
    }

    #[test]
    fn a_target_almost_reached_at_speed_is_soon_done() {
        let mut glide = ScrollGlide::new(0., 400., ms(0));
        let position = glide.position(ms(50));
        glide.retarget(position + 1., ms(50));
        assert!(glide.is_done(ms(80)));
        assert_eq!(glide.position(ms(80)), position + 1.);
    }

    #[test]
    fn wheel_steps_add_up_to_what_was_asked_and_stop_at_the_ends() {
        let motion = WheelMotion::default();
        assert!(motion.add(60., 0., 1000.));
        assert!(motion.add(60., 0., 1000.));
        let mut total = motion.step(None);
        for _ in 0..100 {
            total += motion.step(Some(ms(5)));
        }
        assert!((total - 120.).abs() < 0.01, "{total}");
        assert!(!motion.is_active());
        // 120 above and 30 below are left.
        assert!(motion.add(500., 120., 30.));
        // More of it only gets there sooner.
        assert!(motion.add(500., 120., 30.));
        // Turning back starts right away, from where it is.
        assert!(motion.add(-10., 120., 30.));
        let mut more = 0.;
        for _ in 0..100 {
            more += motion.step(Some(ms(5)));
        }
        assert!((more + 10.).abs() < 0.01, "{more}");
        assert!(motion.add(-1000., 140., 10.));
        for _ in 0..100 {
            motion.step(Some(ms(5)));
        }
        assert!(!motion.add(-1., 0., 150.));
    }

    #[test]
    fn more_is_painted_where_a_glide_is_going() {
        let smooth = SmoothScroll::new(ScrollTarget::Offset(Rc::default(), crate::Axis::Vertical));
        smooth.height.set(px(800.));
        smooth.plan_overscan();
        assert_eq!(smooth.overscan(), (px(160.), px(160.)));
        smooth.motion.add(5000., 0., 9000.);
        smooth.plan_overscan();
        assert_eq!(smooth.overscan(), (px(160.), px(1200.)));
        smooth.motion.stop();
        smooth.motion.add(-400., 9000., 0.);
        smooth.plan_overscan();
        assert_eq!(smooth.overscan(), (px(400.), px(160.)));
    }

    use crate::{
        self as gpui, Context, FocusHandle, Render, ScrollDelta, ScrollHandle, ScrollWheelEvent,
        TestAppContext, VisualTestContext, div, point, prelude::*,
    };

    struct Areas {
        outer: ScrollHandle,
        inner: ScrollHandle,
        focus: FocusHandle,
        smooth: bool,
        typed: bool,
    }

    impl Render for Areas {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let typed = self.typed;
            div()
                .id("outer")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&self.outer)
                .when(self.smooth, |this| this.smooth_scroll())
                .child(
                    div()
                        .id("inner")
                        .track_focus(&self.focus)
                        .on_key_down(cx.listener(move |_, _, _, cx| {
                            if typed {
                                cx.stop_propagation();
                            }
                        }))
                        .w_full()
                        .h(px(100.))
                        .overflow_y_scroll()
                        .track_scroll(&self.inner)
                        .when(self.smooth, |this| this.smooth_scroll())
                        .child(div().w_full().h(px(250.))),
                )
                .child(div().w_full().h(px(5000.)))
        }
    }

    fn areas<'a>(
        cx: &'a mut TestAppContext,
        smooth: bool,
        typed: bool,
        focused: bool,
    ) -> (ScrollHandle, ScrollHandle, f32, &'a mut VisualTestContext) {
        let (outer, inner) = (ScrollHandle::new(), ScrollHandle::new());
        let handles = (outer.clone(), inner.clone());
        let (view, cx) = cx.add_window_view(move |_, cx| Areas {
            outer: handles.0,
            inner: handles.1,
            focus: cx.focus_handle(),
            smooth,
            typed,
        });
        cx.update(|window, cx| {
            if focused {
                let focus = view.read(cx).focus.clone();
                window.focus(&focus, cx);
            }
        });
        cx.run_until_parked();
        let height = cx.update(|window, _| f32::from(window.viewport_size().height));
        (outer, inner, height, cx)
    }

    fn glide(cx: &mut VisualTestContext) {
        for _ in 0..80 {
            std::thread::sleep(ms(5));
            cx.update(|window, cx| window.simulate_next_frame(cx));
            cx.run_until_parked();
        }
    }

    fn top(handle: &ScrollHandle) -> f32 {
        f32::from(-handle.offset().y)
    }

    #[gpui::test]
    fn page_keys_scroll_the_focused_area_then_the_one_around_it(cx: &mut TestAppContext) {
        let (outer, inner, height, cx) = areas(cx, false, false, true);
        cx.simulate_keystrokes("pagedown");
        assert_eq!((top(&outer), top(&inner)), (0., 100.));
        cx.simulate_keystrokes("pagedown");
        assert_eq!((top(&outer), top(&inner)), (0., 150.));
        cx.simulate_keystrokes("pagedown");
        assert_eq!((top(&outer), top(&inner)), (height, 150.));
        cx.simulate_keystrokes("pageup");
        assert_eq!((top(&outer), top(&inner)), (height, 50.));
    }

    #[gpui::test]
    fn page_keys_belong_to_whoever_handles_them_first(cx: &mut TestAppContext) {
        let (outer, inner, _, cx) = areas(cx, false, true, true);
        cx.simulate_keystrokes("pagedown");
        assert_eq!((top(&outer), top(&inner)), (0., 0.));
    }

    #[gpui::test]
    fn page_keys_scroll_under_the_pointer_without_focus(cx: &mut TestAppContext) {
        let (outer, _, height, cx) = areas(cx, false, false, false);
        cx.simulate_mouse_move(point(px(50.), px(300.)), None, Default::default());
        cx.simulate_keystrokes("pagedown");
        assert_eq!(top(&outer), height);
        cx.simulate_keystrokes("shift-pagedown");
        assert_eq!(top(&outer), height);
    }

    #[gpui::test]
    fn smooth_pages_glide_and_add_up(cx: &mut TestAppContext) {
        let (outer, _, height, cx) = areas(cx, true, false, false);
        cx.simulate_mouse_move(point(px(50.), px(300.)), None, Default::default());
        cx.simulate_keystrokes("pagedown");
        assert_eq!(top(&outer), 0.);
        cx.simulate_keystrokes("pagedown");
        glide(cx);
        assert!((top(&outer) - 2. * height).abs() < 0.1, "{}", top(&outer));
    }

    #[gpui::test]
    fn the_wheel_glides_but_a_touchpad_does_not(cx: &mut TestAppContext) {
        let (outer, _, _, cx) = areas(cx, true, false, false);
        let position = point(px(50.), px(300.));
        cx.simulate_mouse_move(position, None, Default::default());
        let wheel = |delta| ScrollWheelEvent {
            position,
            delta,
            ..Default::default()
        };
        cx.simulate_event(wheel(ScrollDelta::Lines(point(0., -3.))));
        assert_eq!(top(&outer), 0.);
        glide(cx);
        let after = top(&outer);
        assert!((after - 120.).abs() < 0.1, "{after}");
        cx.simulate_event(wheel(ScrollDelta::Pixels(point(px(0.), px(-10.)))));
        assert!((top(&outer) - after - 10.).abs() < 0.1);
    }

    struct Rows {
        scroll: ScrollHandle,
        clicked: Vec<usize>,
        header_clicks: usize,
    }

    impl Render for Rows {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .flex()
                .flex_col()
                .size_full()
                .child(
                    div()
                        .id("header")
                        .flex_none()
                        .h(px(100.))
                        .w_full()
                        .on_click(cx.listener(|this, _, _, _| this.header_clicks += 1)),
                )
                .child(
                    div()
                        .id("rows")
                        .flex_none()
                        .h(px(200.))
                        .w_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .smooth_scroll()
                        .children((0..200).map(|ix| {
                            div()
                                .id(ix)
                                .h(px(20.))
                                .w_full()
                                .on_click(cx.listener(move |this, _, _, _| this.clicked.push(ix)))
                        })),
                )
        }
    }

    /// Rows in a layer that's been wheeled by a notch, and moved by the render thread alone.
    fn moved_rows(
        cx: &mut TestAppContext,
    ) -> (gpui::Entity<Rows>, ScrollHandle, &mut VisualTestContext) {
        let scroll = ScrollHandle::new();
        let handle = scroll.clone();
        let (view, cx) = cx.add_window_view(move |_, _| Rows {
            scroll: handle,
            clicked: Vec::new(),
            header_clicks: 0,
        });
        let window = cx.window_handle();
        cx.test_window(window).set_supports_scroll_layers(true);
        // The first draw makes it a layer, and the second one lets it move.
        for _ in 0..2 {
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
        }
        let position = point(px(50.), px(150.));
        cx.simulate_mouse_move(position, None, Default::default());
        cx.simulate_event(ScrollWheelEvent {
            position,
            delta: ScrollDelta::Lines(point(0., -3.)),
            ..Default::default()
        });
        cx.update(|window, _| render_thread_glide(window));
        (view, scroll, cx)
    }

    /// What the render thread does, with the main thread doing nothing.
    fn render_thread_glide(window: &mut Window) -> bool {
        let mut shown = crate::Scene::default();
        window.rendered_frame.scene.copy_for_rendering(&mut shown);
        let start = Instant::now();
        let mut moved = false;
        for frame in 0..100 {
            let advance = shown.advance_live_layers(start + ms(frame * 6));
            moved |= advance.changed;
            if !advance.active {
                break;
            }
        }
        moved
    }

    #[gpui::test]
    fn the_render_thread_moves_rows_with_the_main_thread_idle(cx: &mut TestAppContext) {
        let (_, scroll, cx) = moved_rows(cx);
        assert_eq!(top(&scroll), 0.);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert_eq!(top(&scroll), 120.);
    }

    #[gpui::test]
    fn a_click_hits_the_row_that_is_seen(cx: &mut TestAppContext) {
        let (view, _, cx) = moved_rows(cx);
        cx.simulate_click(point(px(50.), px(110.)), Default::default());
        assert_eq!(view.read_with(cx, |rows, _| rows.clicked.clone()), [6]);
    }

    #[gpui::test]
    fn rows_painted_past_the_view_cannot_be_clicked(cx: &mut TestAppContext) {
        let (view, _, cx) = moved_rows(cx);
        cx.simulate_click(point(px(50.), px(95.)), Default::default());
        cx.simulate_click(point(px(50.), px(305.)), Default::default());
        let (clicked, header) =
            view.read_with(cx, |rows, _| (rows.clicked.clone(), rows.header_clicks));
        assert_eq!((clicked, header), (vec![], 1));
    }

    #[gpui::test]
    fn the_wheel_does_not_make_moved_rows_redraw_first(cx: &mut TestAppContext) {
        let (_, scroll, cx) = moved_rows(cx);
        let position = point(px(50.), px(150.));
        cx.update(|window, _| {
            let layer = &window.rendered_frame.scene.scroll_layers[0];
            assert!(layer.has_moved());
        });
        cx.simulate_mouse_move(position, None, Default::default());
        cx.update(|window, _| {
            assert!(window.rendered_frame.scene.scroll_layers[0].has_moved());
        });
        // Looked at right away, since handling the press may redraw later anyway.
        cx.update(|window, cx| {
            let press = gpui::MouseDownEvent {
                position,
                click_count: 1,
                ..Default::default()
            };
            window.dispatch_event(gpui::PlatformInput::MouseDown(press), cx);
            assert!(!window.rendered_frame.scene.scroll_layers[0].has_moved());
            assert_eq!(top(&scroll), 120.);
        });
    }

    /// Rows of different heights: 20, 35, 50, 20, ...
    fn row_height(ix: usize) -> f32 {
        20. + (ix % 3) as f32 * 15.
    }

    struct Uneven {
        state: gpui::ListState,
        clicked: Rc<RefCell<Vec<usize>>>,
    }

    impl Render for Uneven {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let clicked = self.clicked.clone();
            gpui::list(self.state.clone(), move |ix, _, _| {
                let clicked = clicked.clone();
                div()
                    .id(ix)
                    .w_full()
                    .h(px(row_height(ix)))
                    .on_click(move |_, _, _| clicked.borrow_mut().push(ix))
                    .into_any_element()
            })
            .smooth_scroll()
            .w_full()
            .h(px(200.))
        }
    }

    fn uneven(
        cx: &mut TestAppContext,
        rows: usize,
        alignment: gpui::ListAlignment,
        layers: bool,
    ) -> (
        gpui::ListState,
        Rc<RefCell<Vec<usize>>>,
        &mut VisualTestContext,
    ) {
        let state = gpui::ListState::new(rows, alignment, px(50.));
        let clicked = Rc::new(RefCell::new(Vec::new()));
        let (list, clicks) = (state.clone(), clicked.clone());
        let (_, cx) = cx.add_window_view(move |_, _| Uneven {
            state: list,
            clicked: clicks,
        });
        let window = cx.window_handle();
        cx.test_window(window).set_supports_scroll_layers(layers);
        for _ in 0..2 {
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
        }
        cx.simulate_mouse_move(point(px(50.), px(100.)), None, Default::default());
        (state, clicked, cx)
    }

    /// A row that scrolls sideways only, with a scroll bar along its bottom.
    struct Row {
        handle: ScrollHandle,
    }

    impl Render for Row {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .relative()
                .w(px(300.))
                .h(px(60.))
                .child(
                    div()
                        .id("row")
                        .size_full()
                        .overflow_x_scroll()
                        .track_scroll(&self.handle)
                        .smooth_scroll()
                        .flex()
                        .children((0..20).map(|_| div().flex_none().w(px(100.)).h(px(60.)))),
                )
                .child(gpui::scrollbar("bar", &self.handle).horizontal())
        }
    }

    #[gpui::test]
    fn a_wheel_glides_a_row_that_scrolls_sideways(cx: &mut TestAppContext) {
        let handle = ScrollHandle::new();
        let shared = handle.clone();
        let (_, cx) = cx.add_window_view(move |_, _| Row { handle: shared });
        cx.run_until_parked();
        cx.simulate_mouse_move(point(px(50.), px(30.)), None, Default::default());
        cx.simulate_event(ScrollWheelEvent {
            position: point(px(50.), px(30.)),
            delta: ScrollDelta::Lines(point(0., -3.)),
            ..Default::default()
        });
        let started = -handle.offset().x;
        glide(cx);
        let ended = -handle.offset().x;
        assert_eq!(
            handle.offset().y,
            px(0.),
            "a sideways row doesn't scroll up or down"
        );
        assert!(started < ended, "it glides: from {started:?} to {ended:?}");
        assert!(
            (f32::from(ended) - 3. * f32::from(PIXELS_PER_LINE)).abs() < 1.,
            "three notches: {ended:?}"
        );
        let max = handle.max_offset().x;
        assert_eq!(max, px(1700.));
    }

    fn wheel(cx: &mut VisualTestContext, lines: f32) {
        cx.simulate_event(ScrollWheelEvent {
            position: point(px(50.), px(100.)),
            delta: ScrollDelta::Lines(point(0., lines)),
            ..Default::default()
        });
    }

    fn list_top(state: &gpui::ListState) -> f32 {
        let top = state.logical_scroll_top();
        (0..top.item_ix).map(row_height).sum::<f32>() + f32::from(top.offset_in_item)
    }

    #[gpui::test]
    fn uneven_rows_glide(cx: &mut TestAppContext) {
        let (state, _, cx) = uneven(cx, 300, gpui::ListAlignment::Top, false);
        wheel(cx, -3.);
        assert_eq!(list_top(&state), 0.);
        glide(cx);
        assert!(
            (list_top(&state) - 120.).abs() < 0.1,
            "{}",
            list_top(&state)
        );
        wheel(cx, 3.);
        glide(cx);
        assert!(list_top(&state).abs() < 0.1, "{}", list_top(&state));
    }

    #[gpui::test]
    fn a_scroll_bar_drags_uneven_rows(cx: &mut TestAppContext) {
        let (state, _, cx) = uneven(cx, 12, gpui::ListAlignment::Top, false);
        let target = gpui::ScrollbarTarget::from(&state);
        let all: f32 = (0..12).map(row_height).sum();
        target.drag_started();
        // Some rows are still unmeasured, so this is close rather than exact.
        assert!((f32::from(target.max(gpui::Axis::Vertical)) - (all - 200.)).abs() < 30.);
        target.scroll_to(px(90.), gpui::Axis::Vertical);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert!((list_top(&state) - 90.).abs() < 0.1);
        assert!((f32::from(target.scrolled(gpui::Axis::Vertical)) - 90.).abs() < 0.1);
        target.scroll_to(px(1e6), gpui::Axis::Vertical);
        target.drag_ended();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert!((list_top(&state) - (all - 200.)).abs() < 0.1);
    }

    #[gpui::test]
    fn a_scroll_bar_reaches_rows_that_were_never_seen(cx: &mut TestAppContext) {
        let (state, _, cx) = uneven(cx, 2000, gpui::ListAlignment::Top, false);
        let target = gpui::ScrollbarTarget::from(&state);
        target.drag_started();
        let max = target.max(gpui::Axis::Vertical);
        assert!(max > px(60_000.), "{max:?}");
        target.scroll_to(max / 2., gpui::Axis::Vertical);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let row = state.logical_scroll_top().item_ix;
        assert!((950..1050).contains(&row), "{row}");
        let part = target.scrolled(gpui::Axis::Vertical) / target.max(gpui::Axis::Vertical);
        assert!((part - 0.5).abs() < 0.02, "{part}");
        target.scroll_to(target.max(gpui::Axis::Vertical), gpui::Axis::Vertical);
        target.drag_ended();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert!(state.logical_scroll_top().item_ix > 1980);
    }

    #[gpui::test]
    fn uneven_rows_stop_at_both_ends(cx: &mut TestAppContext) {
        let (state, _, cx) = uneven(cx, 12, gpui::ListAlignment::Top, false);
        for _ in 0..10 {
            wheel(cx, -3.);
        }
        glide(cx);
        let all: f32 = (0..12).map(row_height).sum();
        assert!((list_top(&state) - (all - 200.)).abs() < 0.1);
        for _ in 0..10 {
            wheel(cx, 3.);
        }
        glide(cx);
        assert!(list_top(&state).abs() < 0.1);
    }

    #[gpui::test]
    fn page_keys_glide_uneven_rows(cx: &mut TestAppContext) {
        let (state, _, cx) = uneven(cx, 300, gpui::ListAlignment::Top, false);
        cx.simulate_keystrokes("pagedown");
        assert_eq!(list_top(&state), 0.);
        glide(cx);
        assert!(
            (list_top(&state) - 200.).abs() < 0.1,
            "{}",
            list_top(&state)
        );
    }

    #[gpui::test]
    fn rows_that_start_at_the_bottom_glide_up(cx: &mut TestAppContext) {
        let (state, _, cx) = uneven(cx, 60, gpui::ListAlignment::Bottom, false);
        let all: f32 = (0..60).map(row_height).sum();
        wheel(cx, 3.);
        glide(cx);
        let top = list_top(&state);
        assert!((top - (all - 200. - 120.)).abs() < 0.1, "{top} of {all}");
    }

    #[gpui::test]
    fn a_click_hits_the_uneven_row_that_is_seen(cx: &mut TestAppContext) {
        let (state, clicked, cx) = uneven(cx, 300, gpui::ListAlignment::Top, true);
        wheel(cx, -3.);
        assert!(cx.update(|window, _| render_thread_glide(window)));
        assert_eq!(list_top(&state), 0.);
        // Rows start at 0, 20, 55, 105, 125, 160 and 210, and the view at 120.
        cx.simulate_click(point(px(50.), px(10.)), Default::default());
        assert_eq!(*clicked.borrow(), [4]);
        assert!((list_top(&state) - 120.).abs() < 0.1);
        // Rows painted above the view keep the ones in it where they were.
        cx.simulate_click(point(px(50.), px(45.)), Default::default());
        assert_eq!(*clicked.borrow(), [4, 5]);
    }
}
