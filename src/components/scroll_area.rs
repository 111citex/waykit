//! Areas that scroll up and down smoothly, with a scroll bar that shows while the pointer is
//! over them: what lists, panels and dialogs want, in one call.

use crate::theme::ActiveTheme as _;
use gpui::{
    App, Div, ElementId, IntoElement, MotionDurationExt as _, ScrollHandle, SharedString, Stateful, div,
    ease_in_out, prelude::*, px, scrollbar,
};
use std::time::Duration;

/// A scroll bar for an area scrolled by `handle`, hidden until the pointer is over the area's
/// parent, then fading in. Put it in a relatively positioned parent of the area's size, made a
/// [`group`](gpui::StatefulInteractiveElement::group) named `group`; being part of that parent,
/// it stays while the pointer is on the bar itself.
pub fn hover_scrollbar(group: impl Into<SharedString>, handle: &ScrollHandle, cx: &App) -> Div {
    let theme = cx.theme();
    let group: SharedString = group.into();
    div()
        .absolute()
        .top(px(4.))
        .bottom(px(4.))
        .right(px(2.))
        .opacity(0.)
        .group_hover_style(group.clone(), |style| style.opacity(1.))
        .transitions(|transitions| transitions.opacity(Duration::from_millis(220).with_easing(ease_in_out)))
        .child(
            scrollbar(ElementId::Name(group), handle)
                .colors(theme.scroll_thumb, theme.scroll_thumb_active)
                // Over the bar is still over its area: it stays.
                .hover_through(),
        )
}

/// An area that scrolls up and down smoothly, with a [`hover_scrollbar`]: `content` in a
/// scrolling box filling the returned element, which takes the area's size and place (give it
/// a size, or a `max_h` with `scroll_area_max`).
pub fn scroll_area(id: impl Into<SharedString>, handle: &ScrollHandle, content: impl IntoElement, cx: &App) -> Div {
    let id: SharedString = id.into();
    div()
        .relative()
        .group(id.clone())
        .child(inner(&id, handle).size_full().child(content))
        .child(hover_scrollbar(id, handle, cx))
}

/// A [`scroll_area`] as tall as its content, up to `most` pixels, scrolling past that: for
/// dialogs and popovers.
pub fn scroll_area_max(
    id: impl Into<SharedString>,
    most: f32,
    handle: &ScrollHandle,
    content: impl IntoElement,
    cx: &App,
) -> Div {
    let id: SharedString = id.into();
    div()
        .relative()
        .group(id.clone())
        .child(inner(&id, handle).max_h(px(most)).child(content))
        .child(hover_scrollbar(id, handle, cx))
}

fn inner(id: &SharedString, handle: &ScrollHandle) -> Stateful<Div> {
    div()
        .id(ElementId::Name(format!("{id}-scroll").into()))
        .overflow_y_scroll()
        .smooth_scroll()
        .track_scroll(handle)
}
