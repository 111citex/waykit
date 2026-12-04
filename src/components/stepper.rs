//! A stepper: buttons that make a number one step bigger or smaller, like Apple's.
//!
//! Holding a button keeps stepping, after a short wait, and faster the longer it's held.

use crate::theme::ActiveTheme as _;
use gpui::{
    App, ElementId, FocusHandle, IntoElement, KeyDownEvent, MouseButton, RenderOnce, Rgba, Task,
    Window, div, prelude::*, px, svg,
};
use std::{rc::Rc, time::Duration};

/// How long a button is held before it starts repeating.
const REPEAT_AFTER: Duration = Duration::from_millis(450);

/// How often it repeats at first, and at its quickest.
const SLOWEST_REPEAT: Duration = Duration::from_millis(110);
const QUICKEST_REPEAT: Duration = Duration::from_millis(35);

const UP: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M6.5 14.5L12 9l5.5 5.5" fill="none" stroke="#000" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const DOWN: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M6.5 9.5L12 15l5.5-5.5" fill="none" stroke="#000" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const MINUS: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M5.5 12h13" fill="none" stroke="#000" stroke-width="2.2" stroke-linecap="round"/></svg>"##;
const PLUS: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M5.5 12h13M12 5.5v13" fill="none" stroke="#000" stroke-width="2.2" stroke-linecap="round"/></svg>"##;

type OnChange = Rc<dyn Fn(f64, &mut Window, &mut App)>;

/// How a [`Stepper`] looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StepperLook {
    /// A narrow box with an up and a down arrow, like on a Mac.
    #[default]
    Arrows,
    /// A wide pill with − and +, like on an iPhone.
    Wide,
}

/// What a stepper keeps between frames.
struct StepperState {
    focus: FocusHandle,
    /// Which button is held: -1 or 1.
    held: Option<i8>,
    /// The value it last gave, so holding keeps going from there.
    last: f64,
    _repeat: Option<Task<()>>,
}

/// A stepper. The app keeps the value: change it in [`Stepper::on_change`].
#[derive(IntoElement)]
pub struct Stepper {
    id: ElementId,
    value: f64,
    min: f64,
    max: f64,
    step: f64,
    wraps: bool,
    look: StepperLook,
    disabled: bool,
    on_change: Option<OnChange>,
}

impl Stepper {
    /// A stepper showing `value`, from 0 to 100, one at a time.
    pub fn new(id: impl Into<ElementId>, value: f64) -> Self {
        Self {
            id: id.into(),
            value,
            min: 0.,
            max: 100.,
            step: 1.,
            wraps: false,
            look: StepperLook::default(),
            disabled: false,
            on_change: None,
        }
    }

    /// The smallest and the biggest value.
    pub fn range(mut self, min: f64, max: f64) -> Self {
        (self.min, self.max) = (min, max.max(min));
        self
    }

    /// How much one press changes it.
    pub fn step(mut self, step: f64) -> Self {
        if step.abs() > 0. {
            self.step = step.abs();
        }
        self
    }

    /// Whether going past one end starts again at the other.
    pub fn wraps(mut self, wraps: bool) -> Self {
        self.wraps = wraps;
        self
    }

    /// How it looks.
    pub fn look(mut self, look: StepperLook) -> Self {
        self.look = look;
        self
    }

    /// Whether it can't be used now.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Called with the new value.
    pub fn on_change(mut self, on_change: impl Fn(f64, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(on_change));
        self
    }
}

/// The settings that make one step.
#[derive(Clone, Copy)]
struct Steps {
    min: f64,
    max: f64,
    step: f64,
    wraps: bool,
}

impl Steps {
    /// One step up (`1`) or down (`-1`) from `value`.
    fn next(self, value: f64, direction: i8) -> f64 {
        let next = value + self.step * direction as f64;
        // Round away what adding fractions leaves behind, such as 0.30000000000000004.
        let next = (next / self.step).round() * self.step;
        let next = (next * 1e9).round() / 1e9;
        if next > self.max + self.step * 1e-6 {
            if self.wraps { self.min } else { self.max }
        } else if next < self.min - self.step * 1e-6 {
            if self.wraps { self.max } else { self.min }
        } else {
            next.clamp(self.min, self.max)
        }
    }

    /// Whether a step that way changes anything.
    fn can(self, value: f64, direction: i8) -> bool {
        self.wraps || self.next(value, direction) != value
    }
}

/// How long to wait before the `count`th repeat: quicker the longer it's held.
fn repeat_wait(count: u32) -> Duration {
    let quicker = SLOWEST_REPEAT.as_millis() as f64 * 0.88f64.powi(count as i32);
    Duration::from_millis(quicker.round() as u64).max(QUICKEST_REPEAT)
}

impl RenderOnce for Stepper {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let steps = Steps {
            min: self.min,
            max: self.max,
            step: self.step,
            wraps: self.wraps,
        };
        let value = self.value;
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| StepperState {
            focus: cx.focus_handle(),
            held: None,
            last: value,
            _repeat: None,
        });
        let (focus, held) = state.read_with(cx, |state, _| (state.focus.clone(), state.held));
        let colors = (theme.control, theme.control_hover, theme.control_active);
        let icon_color = theme.label;
        let ring = theme.accent;
        let separator = theme.separator;
        let disabled = self.disabled;
        let on_change = self.on_change.clone();
        let focused = focus.is_focused(window);

        let half = |id: &'static str, direction: i8, icon: &'static [u8], icon_size: f32| {
            let usable = !disabled && steps.can(value, direction);
            let state = state.clone();
            let on_change = on_change.clone();
            let pressed = held == Some(direction);
            half_button(id, icon, icon_size, icon_color, colors, usable, pressed).on_mouse_down(
                MouseButton::Left,
                move |_, window, cx| {
                    if !usable {
                        return;
                    }
                    cx.stop_propagation();
                    press(
                        &state,
                        direction,
                        value,
                        steps,
                        on_change.clone(),
                        window,
                        cx,
                    );
                },
            )
        };

        let (body, up, down) = match self.look {
            StepperLook::Arrows => (
                div()
                    .flex()
                    .flex_col()
                    .w(px(16.))
                    .h(px(24.))
                    .rounded(px(5.)),
                half("up", 1, UP, 10.).h(px(12.)).w_full(),
                half("down", -1, DOWN, 10.).h(px(12.)).w_full(),
            ),
            StepperLook::Wide => (
                div().flex().flex_row().w(px(94.)).h(px(32.)).rounded_full(),
                half("plus", 1, PLUS, 16.).w_full().h_full(),
                half("minus", -1, MINUS, 16.).w_full().h_full(),
            ),
        };
        let divider = match self.look {
            StepperLook::Arrows => div().h(px(1.)).mx(px(3.)).bg(separator),
            StepperLook::Wide => div().w(px(1.)).my(px(8.)).flex_none().bg(separator),
        };
        let (first, second) = match self.look {
            StepperLook::Arrows => (up, down),
            StepperLook::Wide => (down, up),
        };

        body.id(self.id)
            .flex_none()
            .overflow_hidden()
            .rounded_smoothing(1.)
            .bg(colors.0)
            .when(disabled, |this| this.opacity(0.4))
            .when(focused, |this| this.border_2().border_color(ring))
            .when(!disabled, |this| {
                this.track_focus(&focus).on_key_down({
                    let on_change = on_change.clone();
                    move |event: &KeyDownEvent, window, cx| {
                        let direction = match event.keystroke.key.as_str() {
                            "up" | "right" => 1,
                            "down" | "left" => -1,
                            _ => return,
                        };
                        cx.stop_propagation();
                        let next = steps.next(value, direction);
                        if let Some(on_change) = &on_change
                            && next != value
                        {
                            on_change(next, window, cx);
                        }
                    }
                })
            })
            .on_mouse_up_out(MouseButton::Left, {
                let state = state.clone();
                move |_, _, cx| release(&state, cx)
            })
            .on_mouse_up(MouseButton::Left, {
                let state = state.clone();
                move |_, _, cx| release(&state, cx)
            })
            .child(first)
            .child(divider)
            .child(second)
    }
}

/// One of the two buttons.
fn half_button(
    id: &'static str,
    icon: &'static [u8],
    icon_size: f32,
    color: Rgba,
    (_, hover, active): (Rgba, Rgba, Rgba),
    usable: bool,
    pressed: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .when(usable, |this| {
            this.hover_style(move |style| style.bg(hover))
        })
        .when(pressed, |this| this.bg(active))
        .child(
            svg()
                .data(icon)
                .size(px(icon_size))
                .text_color(color)
                .when(!usable, |icon| icon.opacity(0.35)),
        )
}

/// Steps once, then keeps stepping while the button is held.
fn press(
    state: &gpui::Entity<StepperState>,
    direction: i8,
    value: f64,
    steps: Steps,
    on_change: Option<OnChange>,
    window: &mut Window,
    cx: &mut App,
) {
    let focus = state.read(cx).focus.clone();
    focus.focus(window, cx);
    let first = steps.next(value, direction);
    if let Some(on_change) = &on_change {
        on_change(first, window, cx);
    }
    let held = state.clone();
    let repeat = window.spawn(cx, async move |cx| {
        cx.background_executor().timer(REPEAT_AFTER).await;
        let mut count = 0;
        loop {
            let going = cx
                .update(|window, cx| {
                    let (still, last) = held.read_with(cx, |state, _| (state.held, state.last));
                    if still != Some(direction) {
                        return false;
                    }
                    let next = steps.next(last, direction);
                    if next == last {
                        return false;
                    }
                    held.update(cx, |state, _| state.last = next);
                    if let Some(on_change) = &on_change {
                        on_change(next, window, cx);
                    }
                    true
                })
                .unwrap_or(false);
            if !going {
                break;
            }
            cx.background_executor().timer(repeat_wait(count)).await;
            count += 1;
        }
    });
    state.update(cx, |state, cx| {
        state.held = Some(direction);
        state.last = first;
        state._repeat = Some(repeat);
        cx.notify();
    });
}

fn release(state: &gpui::Entity<StepperState>, cx: &mut App) {
    state.update(cx, |state, cx| {
        if state.held.take().is_some() {
            state._repeat = None;
            cx.notify();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps(wraps: bool) -> Steps {
        Steps {
            min: 0.,
            max: 1.,
            step: 0.1,
            wraps,
        }
    }

    #[test]
    fn steps_stay_in_range_and_round() {
        assert_eq!(steps(false).next(0.2, 1), 0.3);
        assert_eq!(steps(false).next(1., 1), 1.);
        assert_eq!(steps(false).next(0., -1), 0.);
        assert!(!steps(false).can(1., 1));
        assert!(steps(false).can(1., -1));
    }

    #[test]
    fn it_wraps_when_asked() {
        assert_eq!(steps(true).next(1., 1), 0.);
        assert_eq!(steps(true).next(0., -1), 1.);
        assert!(steps(true).can(1., 1));
    }

    #[test]
    fn holding_gets_quicker_but_not_too_quick() {
        assert_eq!(repeat_wait(0), SLOWEST_REPEAT);
        assert!(repeat_wait(5) < repeat_wait(1));
        assert_eq!(repeat_wait(100), QUICKEST_REPEAT);
    }
}
