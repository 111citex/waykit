//! An alert: a question in a glass panel over the window, with buttons, like Apple's.
//!
//! The rest of the window dims and can't be used until a button is picked. Enter picks the main
//! button, and Escape the cancel button.

use super::{Button, ButtonSize, ButtonStyle};
use crate::theme::ActiveTheme as _;
use gpui::{
    AnyElement, App, ElementId, FocusHandle, FontWeight, IntoElement, KeyDownEvent, RenderOnce, SharedString,
    Window, anchored, deferred, div, hsla, point, prelude::*, px,
};
use std::{
    rc::Rc,
    time::{Duration, Instant},
};

/// How long an alert takes to appear, and to go.
const APPEAR: Duration = Duration::from_millis(200);
const LEAVE: Duration = Duration::from_millis(180);

type Action = Rc<dyn Fn(&mut Window, &mut App)>;

/// What a button in an [`Alert`] is for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AlertRole {
    /// An ordinary choice.
    #[default]
    Normal,
    /// The main choice, picked with Enter. It stands out.
    Main,
    /// Says no, picked with Escape.
    Cancel,
    /// Destroys something. It's shown in red.
    Destructive,
}

/// A button in an [`Alert`].
pub struct AlertButton {
    label: SharedString,
    role: AlertRole,
    on_click: Action,
}

impl AlertButton {
    /// A button that does `on_click`. Close the alert there.
    pub fn new(
        label: impl Into<SharedString>,
        role: AlertRole,
        on_click: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            role,
            on_click: Rc::new(on_click),
        }
    }
}

/// What an alert keeps between frames.
struct AlertState {
    focus: FocusHandle,
    opened: Instant,
    /// When a button was picked. It fades away, and then the button's action runs.
    closing: Option<Instant>,
}

/// An alert. Put it anywhere in the window while it's open: it's drawn over everything. The app
/// keeps whether it's open, and closes it in its buttons.
#[derive(IntoElement)]
pub struct Alert {
    id: ElementId,
    title: SharedString,
    message: Option<SharedString>,
    content: Option<AnyElement>,
    width: f32,
    focus_first: Option<FocusHandle>,
    buttons: Vec<AlertButton>,
}

impl Alert {
    /// An alert asking `title`.
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            message: None,
            content: None,
            width: 280.,
            focus_first: None,
            buttons: Vec::new(),
        }
    }

    /// Anything more, under the message: a text box, choices.
    pub fn content(mut self, content: impl IntoElement) -> Self {
        self.content = Some(content.into_any_element());
        self
    }

    /// How wide it is: 280 unless it holds more.
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// What takes the keys when it opens, in place of the alert itself: a text box in it.
    /// Enter and Escape still reach the alert's buttons from there.
    pub fn focus_first(mut self, focus: FocusHandle) -> Self {
        self.focus_first = Some(focus);
        self
    }

    /// More about the question, under the title.
    pub fn message(mut self, message: impl Into<SharedString>) -> Self {
        self.message = Some(message.into());
        self
    }

    /// Adds a button. With two, they sit side by side; with more, one above the other.
    pub fn button(mut self, button: AlertButton) -> Self {
        self.buttons.push(button);
        self
    }
}

/// How far along `opened` an animation `length` long is, eased, from 0 to 1.
fn appeared(opened: Instant, now: Instant, length: Duration) -> f32 {
    let gone = (now.duration_since(opened).as_secs_f32() / length.as_secs_f32()).min(1.);
    1. - (1. - gone).powi(3)
}

impl RenderOnce for Alert {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus_first = self.focus_first.clone();
        let state = window.use_keyed_state(self.id.clone(), cx, |window, cx| {
            let focus = cx.focus_handle();
            // Takes the keys as soon as it's shown.
            let first = focus_first.unwrap_or_else(|| focus.clone());
            window.on_next_frame(move |window, cx| first.focus(window, cx));
            AlertState {
                focus,
                opened: Instant::now(),
                closing: None,
            }
        });
        let (focus, opened, closing) = state.read_with(cx, |state, _| {
            (state.focus.clone(), state.opened, state.closing)
        });
        let now = Instant::now();
        let mut shown = appeared(opened, now, APPEAR);
        if let Some(closing) = closing {
            shown *= 1. - appeared(closing, now, LEAVE);
        }
        if shown < 1. && shown > 0. || closing.is_some() {
            window.request_animation_frame();
        }

        let theme = cx.theme();
        let main = self
            .buttons
            .iter()
            .find(|button| button.role == AlertRole::Main)
            .map(|button| button.on_click.clone());
        let cancel = self
            .buttons
            .iter()
            .find(|button| button.role == AlertRole::Cancel)
            .map(|button| button.on_click.clone());
        let side_by_side = self.buttons.len() == 2;
        // Side by side, the cancel button goes first, so the main one is at the right.
        let mut buttons = self.buttons;
        if side_by_side {
            buttons.sort_by_key(|button| button.role != AlertRole::Cancel);
        }

        let key_state = state.clone();
        let panel = div()
            .id(self.id)
            .track_focus(&focus)
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                let close_state = &key_state;
                let action = match event.keystroke.key.as_str() {
                    "enter" => &main,
                    "escape" => &cancel,
                    _ => return,
                };
                cx.stop_propagation();
                if let Some(action) = action {
                    pick(&close_state, action.clone(), window, cx);
                }
            })
            .flex()
            .flex_col()
            .items_center()
            .w(px(self.width))
            .p(px(18.))
            .gap(px(4.))
            .rounded(px(18.))
            .rounded_smoothing(1.)
            .bg(theme.glass)
            .backdrop_blur(px(40.))
            .border_1()
            .border_color(theme.separator)
            .shadow_2xl()
            .opacity(shown)
            .mt(px((1. - shown) * 10.))
            .text_color(theme.label)
            .child(
                div()
                    .text_center()
                    .text_size(px(15.))
                    .line_height(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.title),
            )
            .when_some(self.message, |this, message| {
                this.child(
                    div()
                        .text_center()
                        .text_size(px(13.))
                        .line_height(px(17.))
                        .text_color(theme.secondary_label)
                        .child(message),
                )
            })
            .when_some(self.content, |this, content| {
                this.child(div().w_full().mt(px(8.)).child(content))
            })
            .child(
                div()
                    .flex()
                    .when(side_by_side, |row| row.flex_row())
                    .when(!side_by_side, |row| row.flex_col())
                    .w_full()
                    .gap(px(8.))
                    .mt(px(14.))
                    .children(buttons.into_iter().enumerate().map(|(index, button)| {
                        let on_click = button.on_click.clone();
                        div().flex_1().child(
                            Button::new(("alert-button", index), button.label)
                                .size(ButtonSize::Large)
                                .full_width(true)
                                .style(match button.role {
                                    AlertRole::Main => ButtonStyle::Prominent,
                                    AlertRole::Destructive => ButtonStyle::Destructive,
                                    AlertRole::Normal | AlertRole::Cancel => ButtonStyle::Standard,
                                })
                                .on_click({
                                    let state = state.clone();
                                    move |_, window, cx| pick(&state, on_click.clone(), window, cx)
                                }),
                        )
                    })),
            );

        // Covers the whole window, dimming it and taking every click.
        let viewport = window.viewport_size();
        deferred(
            anchored().position(point(px(0.), px(0.))).child(
                div()
                    .id("alert-backdrop")
                    .w(viewport.width)
                    .h(viewport.height)
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(hsla(0., 0., 0., 0.28 * shown))
                    .occlude()
                    .child(panel),
            ),
        )
        .priority(3_000)
    }
}

/// Picks a button: the alert fades away, and then `action` runs, as with Apple's alerts.
fn pick(state: &gpui::Entity<AlertState>, action: Action, window: &mut Window, cx: &mut App) {
    let already = state.read(cx).closing.is_some();
    if already {
        return;
    }
    state.update(cx, |state, cx| {
        state.closing = Some(Instant::now());
        cx.notify();
    });
    window
        .spawn(cx, async move |cx| {
            cx.background_executor().timer(LEAVE).await;
            cx.update(|window, cx| action(window, cx)).ok();
        })
        .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_eases_in_and_stops() {
        let opened = Instant::now();
        assert_eq!(appeared(opened, opened, APPEAR), 0.);
        let halfway = appeared(opened, opened + APPEAR / 2, APPEAR);
        assert!(halfway > 0.5 && halfway < 1., "{halfway}");
        assert_eq!(appeared(opened, opened + APPEAR * 2, APPEAR), 1.);
    }
}
