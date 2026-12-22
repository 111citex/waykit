//! Pulling a scrolled area past its ends with a finger: it follows less and less the further it
//! goes, and springs back when it's let go. A flick that reaches an end bounces a little.

use crate::{Pixels, Point, Window, px};
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
    time::Instant,
};

/// How much of the finger's way it follows at first.
const FOLLOWS: f32 = 0.55;
/// How quickly it springs back: with 14, it's all but there in 0.4 seconds.
const STIFFNESS: f32 = 14.;
/// The fastest a flick bounces off an end, in pixels a second.
const FASTEST_BOUNCE: f32 = 2400.;

/// What's scrolling: a finger on it, or the glide after a flick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum TouchScroll {
    Finger,
    Glide,
}

struct Spring {
    since: Instant,
    from: f32,
    speed: f32,
}

impl Spring {
    /// Where it is, and whether it's back. Critically damped: it doesn't swing past.
    fn at(&self, now: Instant) -> (f32, bool) {
        let time = now.duration_since(self.since).as_secs_f32();
        let place = (self.from + (self.speed + STIFFNESS * self.from) * time) * (-STIFFNESS * time).exp();
        (place, time > 0.1 && place.abs() < 0.3)
    }
}

/// One area being pulled, or springing back.
pub(crate) struct Overscroll {
    /// The area's scroll offset, which also says which area it is.
    area: Weak<RefCell<Point<Pixels>>>,
    /// How far past the end the finger went: down past the start, up (negative) past the end.
    pulled: f32,
    height: f32,
    spring: Option<Spring>,
    glided: Instant,
}

/// How far an area of `height` moves for a finger `pulled` past its end: never more than `height`.
fn resisted(pulled: f32, height: f32) -> f32 {
    let height = height.max(1.);
    pulled.signum() * height * (1. - 1. / (pulled.abs() * FOLLOWS / height + 1.))
}

/// How far a finger is past the end when the area has moved `shown`.
fn pulled_for(shown: f32, height: f32) -> f32 {
    let height = height.max(1.);
    let part = (shown.abs() / height).min(0.99);
    shown.signum() * (1. / (1. - part) - 1.) * height / FOLLOWS
}

impl Overscroll {
    fn shown(&self, now: Instant) -> (f32, bool) {
        match &self.spring {
            Some(spring) => spring.at(now),
            None => (resisted(self.pulled, self.height), self.pulled == 0.),
        }
    }

    fn release(&mut self, now: Instant, speed: f32) {
        let from = self.shown(now).0;
        self.pulled = 0.;
        self.spring = Some(Spring { since: now, from, speed: speed.clamp(-FASTEST_BOUNCE, FASTEST_BOUNCE) });
    }
}

impl Window {
    /// How far past its end an area is shown now. Draws on while it springs back.
    pub(crate) fn overscrolled(&mut self, area: &Rc<RefCell<Point<Pixels>>>) -> Pixels {
        let now = Instant::now();
        let Some(at) = self.overscrolls.iter().position(|o| std::ptr::eq(o.area.as_ptr(), Rc::as_ptr(area))) else {
            return px(0.);
        };
        let (shown, done) = self.overscrolls[at].shown(now);
        if self.overscrolls[at].spring.is_some() {
            if done {
                self.overscrolls.remove(at);
                return px(0.);
            }
            self.request_animation_frame();
        }
        // On whole pixels of the screen, so text stays sharp.
        let scale = self.scale_factor();
        px((shown * scale).round() / scale)
    }

    /// Takes a finger's or a glide's scroll of `delta` into account. Returns how much of it moves
    /// the area itself; the rest pulls it past its end.
    pub(crate) fn overscroll(&mut self, area: &Rc<RefCell<Point<Pixels>>>, delta: Pixels, max: Pixels, height: Pixels, how: TouchScroll, ended: bool) -> Pixels {
        let now = Instant::now();
        let (delta, max, offset) = (f32::from(delta), f32::from(max), f32::from(area.borrow().y));
        self.overscrolls.retain(|o| o.area.strong_count() > 0);
        let found = self.overscrolls.iter().position(|o| std::ptr::eq(o.area.as_ptr(), Rc::as_ptr(area)));
        if found.is_none() && (max <= 0. || (-max..=0.).contains(&(offset + delta))) {
            return px(delta);
        }
        let at = found.unwrap_or_else(|| {
            self.overscrolls.push(Overscroll { area: Rc::downgrade(area), pulled: 0., height: f32::from(height), spring: None, glided: now });
            self.overscrolls.len() - 1
        });
        let pull = &mut self.overscrolls[at];
        pull.height = f32::from(height);
        match how {
            TouchScroll::Finger => {
                if pull.spring.is_some() {
                    // Caught on its way back.
                    pull.pulled = pulled_for(pull.shown(now).0, pull.height);
                    pull.spring = None;
                }
                let mut left = delta;
                if pull.pulled != 0. {
                    let to = pull.pulled + delta;
                    let same_side = to * pull.pulled > 0.;
                    pull.pulled = if same_side { to } else { 0. };
                    left = if same_side { 0. } else { to };
                }
                let to = (offset + left).clamp(-max, 0.);
                pull.pulled += offset + left - to;
                if ended {
                    pull.release(now, 0.);
                } else if pull.pulled == 0. {
                    self.overscrolls.remove(at);
                }
                px(to - offset)
            }
            TouchScroll::Glide => {
                let to = (offset + delta).clamp(-max, 0.);
                if pull.spring.is_none() {
                    // Let go while pulled: straight back. Gliding into the end: on a little, first.
                    let speed = if pull.pulled == 0. { delta / self.touch_gestures.glide_step().max(0.004) } else { 0. };
                    pull.release(now, speed * 0.5);
                }
                pull.glided = now;
                self.touch_gestures.stop_glide();
                px(to - offset)
            }
        }
    }
}

impl Window {
    /// Whether what scrolls now is the glide after a flick, and no longer a finger.
    pub fn is_gliding(&self) -> bool {
        self.touch_scroll == Some(TouchScroll::Glide)
    }

    /// How fast the finger let go, in pixels a second, for as long as it glides on.
    pub fn glide_speed(&self) -> Option<Point<f32>> {
        self.touch_gestures.glide_speed()
    }

    /// Ends the glide after a flick, for those that go on from there on their own.
    pub fn stop_gliding(&mut self) {
        self.touch_gestures.stop_glide();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn it_follows_less_and_less() {
        let steps: Vec<f32> = [100., 200., 300., 5000.].map(|p| resisted(p, 600.)).into();
        assert!(steps[0] > 45. && steps[0] < 60., "{steps:?}");
        assert!(steps[1] - steps[0] > steps[2] - steps[1], "{steps:?}");
        assert!(steps[3] < 600.);
        assert_eq!(resisted(-100., 600.), -steps[0]);
        for pulled in [30., -250., 900.] {
            assert!((pulled_for(resisted(pulled, 600.), 600.) - pulled).abs() < 0.5);
        }
    }

    #[test]
    fn it_springs_back_without_swinging_past() {
        let since = Instant::now();
        let spring = Spring { since, from: 80., speed: 0. };
        let places: Vec<f32> = (0..30).map(|i| spring.at(since + Duration::from_millis(20 * i)).0).collect();
        assert!(places.windows(2).all(|w| w[1] <= w[0]) && places.iter().all(|p| *p >= 0.), "{places:?}");
        assert!(spring.at(since + Duration::from_millis(600)).1);
    }
}
