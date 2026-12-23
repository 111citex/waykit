//! Toasts: short messages in a small glass pill that slide in and go away by themselves.
//!
//! Apple has no toasts of its own, so these are waykit's, in Apple's style. Put [`toasts`] in
//! each window once, then show one from anywhere with [`ShowToast::show_toast`]. A toast stays
//! while the pointer is over it, and clicking it sends it away.

use crate::theme::ActiveTheme as _;
use gpui::{
    App, FontWeight, Global, IntoElement, RenderOnce, SharedString, Window, anchored, deferred,
    div, point, prelude::*, px, svg,
};
use std::{
    rc::Rc,
    time::{Duration, Instant},
};

/// How long a toast takes to slide in, and to go.
const ARRIVE: Duration = Duration::from_millis(320);
const LEAVE: Duration = Duration::from_millis(220);

/// How long a toast stays unless told otherwise.
const STAYS: Duration = Duration::from_secs(4);

/// How many show at once. Older ones wait.
const MOST_SHOWN: usize = 3;

const SUCCESS: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9.5" fill="none" stroke="#000" stroke-width="2"/><path d="M7.8 12.3l2.9 2.9 5.6-5.8" fill="none" stroke="#000" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const INFO: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9.5" fill="none" stroke="#000" stroke-width="2"/><path d="M12 11v5.5" fill="none" stroke="#000" stroke-width="2.2" stroke-linecap="round"/><circle cx="12" cy="7.6" r="1.4" fill="#000"/></svg>"##;
const WARNING: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M10.3 4.2a2 2 0 0 1 3.4 0l7.6 13.2a2 2 0 0 1-1.7 3H4.4a2 2 0 0 1-1.7-3z" fill="none" stroke="#000" stroke-width="2" stroke-linejoin="round"/><path d="M12 9.5v4.5" fill="none" stroke="#000" stroke-width="2.2" stroke-linecap="round"/><circle cx="12" cy="17" r="1.3" fill="#000"/></svg>"##;
const ERROR: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9.5" fill="none" stroke="#000" stroke-width="2"/><path d="M9 9l6 6M15 9l-6 6" fill="none" stroke="#000" stroke-width="2.2" stroke-linecap="round"/></svg>"##;

type Action = Rc<dyn Fn(&mut Window, &mut App)>;

/// The icon at the start of a [`Toast`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToastKind {
    /// No icon.
    #[default]
    Plain,
    /// Something worked.
    Success,
    /// Something to know.
    Info,
    /// Something to watch out for.
    Warning,
    /// Something failed.
    Error,
}

/// A short message. Show it with [`ShowToast::show_toast`].
#[derive(Clone)]
pub struct Toast {
    text: SharedString,
    kind: ToastKind,
    stays: Duration,
    action: Option<(SharedString, Action)>,
}

impl Toast {
    /// A toast saying `text`.
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            kind: ToastKind::default(),
            stays: STAYS,
            action: None,
        }
    }

    /// Which icon it has.
    pub fn kind(mut self, kind: ToastKind) -> Self {
        self.kind = kind;
        self
    }

    /// How long it stays. Four seconds unless told otherwise.
    pub fn stays(mut self, stays: Duration) -> Self {
        self.stays = stays;
        self
    }

    /// A button in it, such as Undo. Picking it sends the toast away too.
    pub fn action(
        mut self,
        label: impl Into<SharedString>,
        action: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.action = Some((label.into(), Rc::new(action)));
        self
    }
}

struct Shown {
    id: u64,
    toast: Toast,
    arrived: Instant,
    leaving: Option<Instant>,
    hovered: bool,
}

#[derive(Default)]
struct Toasts {
    shown: Vec<Shown>,
    next_id: u64,
}

impl Global for Toasts {}

/// Shows toasts.
pub trait ShowToast {
    /// Shows `toast` at the top of every window that has [`toasts`].
    fn show_toast(&mut self, toast: Toast);
}

impl ShowToast for App {
    fn show_toast(&mut self, toast: Toast) {
        let toasts = self.default_global::<Toasts>();
        let id = toasts.next_id;
        toasts.next_id += 1;
        let stays = toast.stays;
        toasts.shown.push(Shown {
            id,
            toast,
            arrived: Instant::now(),
            leaving: None,
            hovered: false,
        });
        self.refresh_windows();
        // Sends it away once its time is up, but not while the pointer is over it.
        self.spawn(async move |cx| {
            let mut wait = stays;
            loop {
                cx.background_executor().timer(wait).await;
                let hovered = cx.update(|cx| {
                    cx.try_global::<Toasts>()
                        .and_then(|toasts| toasts.shown.iter().find(|shown| shown.id == id))
                        .is_some_and(|shown| shown.hovered)
                });
                if !hovered {
                    break;
                }
                wait = Duration::from_millis(500);
            }
            cx.update(|cx| dismiss(id, cx));
        })
        .detach();
    }
}

/// Starts sending a toast away, and forgets it once it's gone.
fn dismiss(id: u64, cx: &mut App) {
    let Some(toasts) = cx.try_global::<Toasts>() else {
        return;
    };
    if !toasts
        .shown
        .iter()
        .any(|shown| shown.id == id && shown.leaving.is_none())
    {
        return;
    }
    cx.global_mut::<Toasts>()
        .shown
        .iter_mut()
        .filter(|shown| shown.id == id)
        .for_each(|shown| shown.leaving = Some(Instant::now()));
    cx.refresh_windows();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(LEAVE).await;
        cx.update(|cx| {
            cx.global_mut::<Toasts>()
                .shown
                .retain(|shown| shown.id != id);
            cx.refresh_windows();
        });
    })
    .detach();
}

/// Where in the window toasts show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToastPlacement {
    /// At the top, in the middle.
    #[default]
    Top,
    /// At the bottom, in the middle.
    Bottom,
}

/// Where toasts show in a window. Put it in the window's main view once.
#[derive(IntoElement)]
pub struct ToastLayer {
    placement: ToastPlacement,
}

/// Where toasts show in a window. Put it in the window's main view once.
pub fn toasts() -> ToastLayer {
    ToastLayer {
        placement: ToastPlacement::default(),
    }
}

impl ToastLayer {
    /// Where they show.
    pub fn placement(mut self, placement: ToastPlacement) -> Self {
        self.placement = placement;
        self
    }
}

/// How much a toast shows, from 0 to 1, as it arrives and leaves.
fn presence(arrived: Instant, leaving: Option<Instant>, now: Instant) -> f32 {
    let ease = |since: Instant, length: Duration| {
        let gone = (now.duration_since(since).as_secs_f32() / length.as_secs_f32()).min(1.);
        1. - (1. - gone).powi(3)
    };
    let arriving = ease(arrived, ARRIVE);
    match leaving {
        Some(leaving) => arriving * (1. - ease(leaving, LEAVE)),
        None => arriving,
    }
}

impl RenderOnce for ToastLayer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let now = Instant::now();
        let theme = cx.theme();
        let Some(toasts) = cx.try_global::<Toasts>() else {
            return div().into_any_element();
        };
        if toasts.shown.is_empty() {
            return div().into_any_element();
        }
        let top = self.placement == ToastPlacement::Top;
        let mut moving = false;
        // The newest nearest the edge.
        let pills: Vec<_> = toasts
            .shown
            .iter()
            .rev()
            .take(MOST_SHOWN)
            .map(|shown| {
                let amount = presence(shown.arrived, shown.leaving, now);
                moving |= amount < 1. || shown.leaving.is_some();
                let id = shown.id;
                let icon = match shown.toast.kind {
                    ToastKind::Plain => None,
                    ToastKind::Success => Some((SUCCESS, theme.readable(theme.accent))),
                    ToastKind::Info => Some((INFO, theme.readable(theme.accent))),
                    ToastKind::Warning => Some((WARNING, theme.label)),
                    ToastKind::Error => Some((ERROR, theme.red)),
                };
                // Slides in from the edge it's at.
                let slide = (1. - amount) * 14. * if top { -1. } else { 1. };
                div()
                    .id(("toast", id))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(40.))
                    .pl(px(if icon.is_some() { 12. } else { 18. }))
                    .pr(px(if shown.toast.action.is_some() {
                        6.
                    } else {
                        18.
                    }))
                    .rounded_full()
                    .bg(theme.glass)
                    .backdrop_blur(px(30.))
                    .border_1()
                    .border_color(theme.separator)
                    .shadow_lg()
                    .opacity(amount)
                    .mt(px(slide))
                    .mb(px(-slide))
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.label)
                    .on_hover(move |hovered: &bool, _, cx| {
                        let hovered = *hovered;
                        cx.global_mut::<Toasts>()
                            .shown
                            .iter_mut()
                            .filter(|shown| shown.id == id)
                            .for_each(|shown| shown.hovered = hovered);
                    })
                    .on_click(move |_, _, cx| dismiss(id, cx))
                    .when_some(icon, |pill, (icon, color)| {
                        pill.child(svg().data(icon).size(px(18.)).text_color(color))
                    })
                    .child(shown.toast.text.clone())
                    .when_some(shown.toast.action.clone(), |pill, (label, action)| {
                        let accent = theme.readable(theme.accent);
                        let hover = theme.control_hover;
                        pill.child(
                            div()
                                .id(("toast-action", id))
                                .flex()
                                .items_center()
                                .h(px(28.))
                                .px(px(12.))
                                .rounded_full()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(accent)
                                .hover_style(move |style| style.bg(hover))
                                .child(label)
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    action(window, cx);
                                    dismiss(id, cx);
                                }),
                        )
                    })
            })
            .collect();
        if moving {
            window.request_animation_frame();
        }

        let viewport = window.viewport_size();
        let (y, anchor) = if top {
            (px(14.), gpui::Anchor::TopCenter)
        } else {
            (viewport.height - px(14.), gpui::Anchor::BottomCenter)
        };
        deferred(
            anchored()
                .anchor(anchor)
                .position(point(viewport.width / 2., y))
                .child(
                    div()
                        .flex()
                        .when(top, |column| column.flex_col())
                        .when(!top, |column| column.flex_col_reverse())
                        .items_center()
                        .gap(px(8.))
                        .children(pills),
                ),
        )
        .priority(2_500)
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toasts_arrive_then_leave() {
        let arrived = Instant::now();
        assert_eq!(presence(arrived, None, arrived), 0.);
        assert_eq!(presence(arrived, None, arrived + ARRIVE), 1.);
        let leaving = arrived + Duration::from_secs(4);
        assert_eq!(presence(arrived, Some(leaving), leaving), 1.);
        let going = presence(arrived, Some(leaving), leaving + LEAVE / 2);
        assert!(going > 0. && going < 1., "{going}");
        assert_eq!(presence(arrived, Some(leaving), leaving + LEAVE), 0.);
    }
}
