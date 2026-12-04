//! A slider: drag a knob along a track to pick a value, like Apple's.
//!
//! It can show tick marks and stop only on them. The knob glides briefly to where it goes,
//! except while dragged freely, where it follows the pointer exactly.

use crate::theme::ActiveTheme as _;
use gpui::{
    App, BoxShadow, DispatchPhase, ElementId, FocusHandle, HitboxBehavior, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, RenderOnce,
    Window, canvas, div, hsla, point, prelude::*, px, relative,
};
use std::{rc::Rc, time::Instant};

/// How quickly the knob glides: it gets 95% of the way in about three times this.
const CATCH_UP: f32 = 0.03;

type OnChange = Rc<dyn Fn(f32, &mut Window, &mut App)>;

/// How big a [`Slider`] is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SliderSize {
    /// The smallest.
    Mini,
    /// Smaller than usual.
    Small,
    /// The usual one.
    #[default]
    Regular,
}

impl SliderSize {
    /// The knob's size and the track's thickness.
    fn metrics(self) -> (f32, f32) {
        match self {
            Self::Mini => (12., 3.),
            Self::Small => (16., 4.),
            Self::Regular => (20., 4.),
        }
    }
}

/// What a slider keeps between frames.
struct SliderState {
    focus: FocusHandle,
    dragging: bool,
    /// Where the knob is drawn, from 0 to 1, and when that was worked out.
    shown: Option<(f32, Instant)>,
}

/// A slider. The app keeps the value: change it in [`Slider::on_change`].
#[derive(IntoElement)]
pub struct Slider {
    id: ElementId,
    value: f32,
    min: f32,
    max: f32,
    step: Option<f32>,
    ticks: usize,
    only_ticks: bool,
    size: SliderSize,
    disabled: bool,
    on_change: Option<OnChange>,
}

impl Slider {
    /// A slider from 0 to 1, showing `value`.
    pub fn new(id: impl Into<ElementId>, value: f32) -> Self {
        Self {
            id: id.into(),
            value,
            min: 0.,
            max: 1.,
            step: None,
            ticks: 0,
            only_ticks: false,
            size: SliderSize::default(),
            disabled: false,
            on_change: None,
        }
    }

    /// The smallest and the biggest value.
    pub fn range(mut self, min: f32, max: f32) -> Self {
        (self.min, self.max) = (min, max.max(min));
        self
    }

    /// How much the arrow keys change it. A hundredth of the range unless told otherwise, or
    /// one tick when it stops only on ticks.
    pub fn step(mut self, step: f32) -> Self {
        self.step = Some(step.abs()).filter(|step| *step > 0.);
        self
    }

    /// Shows `count` tick marks spread evenly, the ends included. Fewer than 2 shows none.
    pub fn ticks(mut self, count: usize) -> Self {
        self.ticks = count;
        self
    }

    /// Whether it stops only on its tick marks.
    pub fn only_ticks(mut self, only_ticks: bool) -> Self {
        self.only_ticks = only_ticks;
        self
    }

    /// How big it is.
    pub fn size(mut self, size: SliderSize) -> Self {
        self.size = size;
        self
    }

    /// Whether it can't be used now.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Called with the new value while it's dragged or changed with the keys.
    pub fn on_change(mut self, on_change: impl Fn(f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(on_change));
        self
    }
}

/// The settings that turn a place along the track into a value.
#[derive(Clone, Copy)]
struct Scale {
    min: f32,
    max: f32,
    ticks: usize,
    only_ticks: bool,
}

impl Scale {
    /// Where `value` is along the track, from 0 to 1.
    fn fraction(self, value: f32) -> f32 {
        if self.max <= self.min {
            return 0.;
        }
        ((value - self.min) / (self.max - self.min)).clamp(0., 1.)
    }

    /// The value at `fraction` along the track, on a tick if it stops only on them.
    fn value(self, fraction: f32) -> f32 {
        let mut fraction = fraction.clamp(0., 1.);
        if self.only_ticks && self.ticks >= 2 {
            let gaps = (self.ticks - 1) as f32;
            fraction = (fraction * gaps).round() / gaps;
        }
        self.min + fraction * (self.max - self.min)
    }

    /// How much one press of an arrow key changes it.
    fn key_step(self, step: Option<f32>) -> f32 {
        if self.only_ticks && self.ticks >= 2 {
            return (self.max - self.min) / (self.ticks - 1) as f32;
        }
        step.unwrap_or((self.max - self.min) / 100.)
    }
}

impl RenderOnce for Slider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (knob, thickness) = self.size.metrics();
        let half = knob / 2.;
        let scale = Scale {
            min: self.min,
            max: self.max,
            ticks: self.ticks,
            only_ticks: self.only_ticks,
        };
        let target = scale.fraction(self.value);

        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| SliderState {
            focus: cx.focus_handle(),
            dragging: false,
            shown: None,
        });
        // The knob glides to where it goes, unless it follows the pointer while dragged.
        let now = Instant::now();
        let (dragging, focus, shown) = state.update(cx, |state, _| {
            let follow = state.dragging && !scale.only_ticks;
            let shown = match state.shown {
                Some((shown, at)) if !follow => {
                    let step = 1. - (-now.duration_since(at).as_secs_f32() / CATCH_UP).exp();
                    let next = shown + (target - shown) * step;
                    if (target - next).abs() < 0.001 {
                        target
                    } else {
                        next
                    }
                }
                _ => target,
            };
            state.shown = Some((shown, now));
            (state.dragging, state.focus.clone(), shown)
        });
        if shown != target {
            window.request_animation_frame();
        }

        let track_color = theme.control;
        let fill_color = if self.disabled {
            theme.tertiary_label
        } else {
            theme.accent
        };
        let tick_color = theme.tertiary_label;
        let focus_ring = theme.accent;
        let has_ticks = self.ticks >= 2;
        let height = knob + if has_ticks { 8. } else { 0. };
        let on_change = self.on_change.clone();
        let step = self.step;
        let disabled = self.disabled;
        let current = self.value;

        div()
            .id(self.id)
            .relative()
            .w_full()
            .min_w(px(knob * 3.))
            .h(px(height))
            .flex_none()
            .when(!disabled, |this| {
                this.track_focus(&focus).on_key_down({
                    let on_change = on_change.clone();
                    move |event: &KeyDownEvent, window, cx| {
                        let key_step = scale.key_step(step);
                        let page = (scale.max - scale.min) / 10.;
                        let next = match event.keystroke.key.as_str() {
                            "left" | "down" => current - key_step,
                            "right" | "up" => current + key_step,
                            "pagedown" => current - page.max(key_step),
                            "pageup" => current + page.max(key_step),
                            "home" => scale.min,
                            "end" => scale.max,
                            _ => return,
                        };
                        cx.stop_propagation();
                        let next = scale.value(scale.fraction(next));
                        if let Some(on_change) = &on_change {
                            on_change(next, window, cx);
                        }
                    }
                })
            })
            .when(disabled, |this| this.opacity(0.4))
            // The track, and the part of it before the knob.
            .child(
                div()
                    .absolute()
                    .top(px(half - thickness / 2.))
                    .left_0()
                    .right_0()
                    .h(px(thickness))
                    .rounded_full()
                    .bg(track_color),
            )
            // The filled part's round start. It ends exactly where the rest begins, so the two
            // never overlap: overlapping, a see-through color would show darker there.
            .child(
                div()
                    .absolute()
                    .top(px(half - thickness / 2.))
                    .left_0()
                    .h(px(thickness))
                    .w(px(half))
                    .rounded_l(px(thickness / 2.))
                    .bg(fill_color),
            )
            // Laid out between the knob's centers at the ends.
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(half))
                    .right(px(half))
                    .child(
                        div()
                            .absolute()
                            .top(px(half - thickness / 2.))
                            .left_0()
                            .w(relative(shown))
                            .h(px(thickness))
                            .bg(fill_color),
                    )
                    .when(has_ticks, |this| {
                        this.children((0..self.ticks).map(|index| {
                            let at = index as f32 / (self.ticks - 1) as f32;
                            div()
                                .absolute()
                                .top(px(knob + 2.))
                                .left(relative(at))
                                .child(
                                    div()
                                        .absolute()
                                        .left(px(-1.))
                                        .w(px(2.))
                                        .h(px(5.))
                                        .rounded_full()
                                        .bg(tick_color),
                                )
                        }))
                    })
                    .child(
                        div().absolute().top_0().left(relative(shown)).child(
                            div()
                                .id("knob")
                                .absolute()
                                .top_0()
                                .left(px(-half))
                                .size(px(knob))
                                .rounded_full()
                                .bg(gpui::white())
                                .border_1()
                                .border_color(hsla(0., 0., 0., 0.08))
                                .shadow(vec![BoxShadow {
                                    color: hsla(0., 0., 0., 0.25).into(),
                                    offset: point(px(0.), px(0.5)),
                                    blur_radius: px(2.),
                                    spread_radius: px(0.),
                                    inset: false,
                                }])
                                .when(dragging, |knob| knob.bg(gpui::rgb(0xf0f0f0)))
                                .when(focus.is_focused(window), |knob| {
                                    knob.border_2().border_color(focus_ring)
                                }),
                        ),
                    ),
            )
            // Takes the pointer: pressing anywhere on it moves the knob there.
            .when(!disabled, |this| {
                this.child(
                    canvas(
                        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                        move |bounds, hitbox, window, _| {
                            let along = move |x: Pixels| {
                                let start = bounds.origin.x + px(half);
                                let width = (bounds.size.width - px(knob)).max(px(1.));
                                f32::from(x - start) / f32::from(width)
                            };
                            let change = {
                                let on_change = on_change.clone();
                                move |x: Pixels, window: &mut Window, cx: &mut App| {
                                    if let Some(on_change) = &on_change {
                                        on_change(scale.value(along(x)), window, cx);
                                    }
                                }
                            };
                            window.on_mouse_event({
                                let state = state.clone();
                                let focus = focus.clone();
                                let change = change.clone();
                                move |event: &MouseDownEvent, phase, window, cx| {
                                    if phase == DispatchPhase::Bubble
                                        && event.button == MouseButton::Left
                                        && hitbox.is_hovered(window)
                                    {
                                        focus.focus(window, cx);
                                        state.update(cx, |state, cx| {
                                            state.dragging = true;
                                            cx.notify();
                                        });
                                        change(event.position.x, window, cx);
                                        cx.stop_propagation();
                                    }
                                }
                            });
                            if dragging {
                                window.on_mouse_event({
                                    let change = change.clone();
                                    move |event: &MouseMoveEvent, phase, window, cx| {
                                        if phase == DispatchPhase::Bubble {
                                            change(event.position.x, window, cx);
                                        }
                                    }
                                });
                                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                                    if phase == DispatchPhase::Bubble
                                        && event.button == MouseButton::Left
                                    {
                                        state.update(cx, |state, cx| {
                                            state.dragging = false;
                                            cx.notify();
                                        });
                                    }
                                });
                            }
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scale(ticks: usize, only_ticks: bool) -> Scale {
        Scale {
            min: 10.,
            max: 20.,
            ticks,
            only_ticks,
        }
    }

    #[test]
    fn values_and_places_along_the_track() {
        let scale = scale(0, false);
        assert_eq!(scale.fraction(15.), 0.5);
        assert_eq!(scale.fraction(30.), 1.);
        assert_eq!(scale.value(0.25), 12.5);
        assert_eq!(scale.value(-1.), 10.);
    }

    #[test]
    fn it_stops_on_ticks_only_when_asked() {
        // 5 ticks: 10, 12.5, 15, 17.5, 20.
        assert_eq!(scale(5, true).value(0.3), 12.5);
        assert_eq!(scale(5, true).value(0.4), 15.);
        assert_eq!(scale(5, false).value(0.3), 13.);
        assert_eq!(scale(5, true).key_step(Some(0.1)), 2.5);
        assert_eq!(scale(5, false).key_step(None), 0.1);
    }
}
