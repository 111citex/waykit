//! Progress bars and spinners: how far something has got, or that it's under way.

use super::ButtonSize;
use crate::theme::ActiveTheme as _;
use gpui::{
    Animation, AnimationExt as _, App, ElementId, IntoElement, MotionDurationExt as _, RenderOnce,
    Transformation, Window, div, ease_in_out, ease_out_quint, prelude::*, px, radians, relative,
    svg,
};
use std::time::Duration;

/// How long a bar takes to fill up to a new value.
const GLIDE: Duration = Duration::from_millis(300);

/// A bar that fills as something gets done, or shows a piece moving along it while there's no
/// telling how far it has got.
#[derive(IntoElement)]
pub struct ProgressBar {
    id: ElementId,
    /// How much is done, from 0 to 1. `None` while there's no telling.
    done: Option<f32>,
}

impl ProgressBar {
    /// A bar `done` full, from 0 to 1.
    pub fn new(id: impl Into<ElementId>, done: f32) -> Self {
        Self {
            id: id.into(),
            done: Some(if done.is_nan() {
                0.
            } else {
                done.clamp(0., 1.)
            }),
        }
    }

    /// A bar with a piece moving along it, for something under way that can't tell how far
    /// it has got.
    pub fn indeterminate(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            done: None,
        }
    }
}

impl RenderOnce for ProgressBar {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let fill = div()
            .absolute()
            .top_0()
            .bottom_0()
            .rounded_full()
            .bg(theme.accent);
        let fill = match self.done {
            // Glides to each new value, so progress that comes in steps still moves smoothly.
            Some(done) => fill
                .left_0()
                .w(relative(done))
                .transitions(|transitions| transitions.w(GLIDE.with_easing(ease_out_quint())))
                .into_any_element(),
            None => fill
                .w(relative(0.3))
                .with_animation(
                    "moving",
                    Animation::new(Duration::from_millis(1400))
                        .repeat()
                        .with_easing(ease_in_out),
                    // From just off the start to just past the end.
                    |fill, delta| fill.left(relative(-0.3 + 1.3 * delta)),
                )
                .into_any_element(),
        };
        div()
            .id(self.id)
            .role(gpui::Role::ProgressIndicator)
            .when_some(self.done, |this, done| {
                // Screen readers say how far, in percent.
                this.aria_min_numeric_value(0.)
                    .aria_max_numeric_value(100.)
                    .aria_numeric_value((done * 100.).round() as f64)
            })
            .relative()
            .w_full()
            .h(px(6.))
            .rounded_full()
            .overflow_hidden()
            .bg(theme.control_active)
            .child(fill)
    }
}

/// The spinner: 8 spokes, each fainter than the one before it.
const SPOKES: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2.2" stroke-linecap="round"><path d="M12 2.5v4.6" opacity="1"/><path d="M18.7 5.3l-3.2 3.2" opacity="0.88"/><path d="M21.5 12h-4.6" opacity="0.76"/><path d="M18.7 18.7l-3.2-3.2" opacity="0.64"/><path d="M12 21.5v-4.6" opacity="0.52"/><path d="M5.3 18.7l3.2-3.2" opacity="0.4"/><path d="M2.5 12h4.6" opacity="0.3"/><path d="M5.3 5.3l3.2 3.2" opacity="0.22"/></svg>"##;

/// A spinner, as Apple's, that says something is under way.
#[derive(IntoElement)]
pub struct Spinner {
    id: ElementId,
    size: ButtonSize,
}

impl Spinner {
    /// A spinner as big as a button's text.
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            size: ButtonSize::default(),
        }
    }

    /// Sets how big it is: about as tall as a button of the same size.
    pub fn size(mut self, size: ButtonSize) -> Self {
        self.size = size;
        self
    }
}

impl RenderOnce for Spinner {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let (height, ..) = self.size.metrics();
        let side = (height * 0.75).round();
        let spinner = svg()
            .data(SPOKES)
            .flex_none()
            .size(px(side))
            .text_color(cx.theme().secondary_label)
            .with_animation(
                "turning",
                Animation::new(Duration::from_millis(800)).repeat(),
                // A step of one spoke at a time, as Apple's turns.
                |spinner, delta| {
                    let step = (delta * 8.).floor() / 8.;
                    spinner.with_transformation(Transformation::rotate(radians(
                        step * std::f32::consts::TAU,
                    )))
                },
            );
        // Screen readers hear that something is under way.
        div()
            .id(self.id)
            .role(gpui::Role::ProgressIndicator)
            .aria_label("In progress")
            .flex_none()
            .child(spinner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bar_is_never_more_than_full_or_less_than_empty() {
        assert_eq!(ProgressBar::new("bar", 1.5).done, Some(1.));
        assert_eq!(ProgressBar::new("bar", -0.2).done, Some(0.));
        assert_eq!(ProgressBar::new("bar", f32::NAN).done, Some(0.));
        assert_eq!(ProgressBar::new("bar", 0.25).done, Some(0.25));
        assert_eq!(ProgressBar::indeterminate("bar").done, None);
    }
}
