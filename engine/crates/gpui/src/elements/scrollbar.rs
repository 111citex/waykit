use crate::smooth_scroll::SmoothScroll;
use crate::{
    App, AppContext as _, Bounds, DispatchPhase, Element, ElementId, GlobalElementId, Hitbox,
    HitboxBehavior, Hsla, InspectorElementId, IntoElement, LayoutId, ListState, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Position, ScrollHandle, Style,
    Window, point, px, relative, size,
};
use std::{cell::Cell, panic::Location, rc::Rc};

/// What a [`Scrollbar`] shows and drags.
#[derive(Clone)]
pub enum ScrollbarTarget {
    /// The area a handle tracks.
    Handle(ScrollHandle),
    /// A [`list`](crate::list). Rows that haven't been measured count as average ones.
    List(ListState),
}

impl From<&ScrollHandle> for ScrollbarTarget {
    fn from(handle: &ScrollHandle) -> Self {
        Self::Handle(handle.clone())
    }
}

impl From<&ListState> for ScrollbarTarget {
    fn from(list: &ListState) -> Self {
        Self::List(list.clone())
    }
}

impl ScrollbarTarget {
    pub(crate) fn max(&self) -> Pixels {
        match self {
            Self::Handle(handle) => handle.max_offset().y,
            Self::List(list) => list.estimated_max(),
        }
    }

    pub(crate) fn scrolled(&self) -> Pixels {
        match self {
            Self::Handle(handle) => -handle.offset().y,
            Self::List(list) => list.estimated_scrolled(),
        }
    }

    fn smooth_scroll(&self) -> Option<Rc<SmoothScroll>> {
        match self {
            Self::Handle(handle) => handle.smooth_scroll(),
            Self::List(list) => list.smooth_scroll(),
        }
    }

    pub(crate) fn scroll_to(&self, scrolled: Pixels) {
        match self {
            Self::Handle(handle) => {
                let mut offset = handle.offset();
                offset.y = -scrolled;
                handle.set_offset(offset);
            }
            Self::List(list) => list.scroll_to_estimated(scrolled),
        }
    }

    /// A list's heights change as rows are measured, so they hold still for a drag.
    pub(crate) fn drag_started(&self) {
        if let Self::List(list) = self {
            list.hold_average(true);
        }
    }

    pub(crate) fn drag_ended(&self) {
        if let Self::List(list) = self {
            list.hold_average(false);
        }
    }
}

/// A vertical scroll bar for the area that `target` tracks: a [`ScrollHandle`] or [`ListState`].
///
/// Make it a later sibling of that area, in a relatively positioned parent of the same height.
/// With `smooth_scroll` on the area, the thumb glides along wherever the content does.
pub fn scrollbar(id: impl Into<ElementId>, target: impl Into<ScrollbarTarget>) -> Scrollbar {
    Scrollbar {
        id: id.into(),
        target: target.into(),
        color: gpui_white(0.35),
        active_color: gpui_white(0.6),
    }
}

fn gpui_white(alpha: f32) -> Hsla {
    let mut color: Hsla = crate::white().into();
    color.alpha = alpha;
    color
}

/// See [`scrollbar`].
pub struct Scrollbar {
    id: ElementId,
    target: ScrollbarTarget,
    color: Hsla,
    active_color: Hsla,
}

impl Scrollbar {
    /// Sets the thumb's color, and its color under the pointer and while dragged.
    pub fn colors(
        mut self,
        color: impl palette::IntoColor<Hsla>,
        active: impl palette::IntoColor<Hsla>,
    ) -> Self {
        self.color = color.into_color();
        self.active_color = active.into_color();
        self
    }
}

const WIDTH: Pixels = px(12.);
const INSET: Pixels = px(2.);
const SHORTEST: Pixels = px(36.);

/// Where the thumb is in its track.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Thumb {
    top: Pixels,
    height: Pixels,
    /// How far it moves for each pixel scrolled.
    ratio: f32,
}

impl Thumb {
    fn new(track: Pixels, scrolled: Pixels, max: Pixels) -> Option<Self> {
        let room = track - INSET * 2.;
        if max <= px(0.) || room <= SHORTEST {
            return None;
        }
        let height = (room * (track / (track + max))).max(SHORTEST);
        let ratio = (room - height) / max;
        Some(Self {
            top: INSET + scrolled.clamp(px(0.), max) * ratio,
            height,
            ratio,
        })
    }

    /// How far it's scrolled with the thumb's top at `top`.
    fn scrolled(&self, top: Pixels, max: Pixels) -> Pixels {
        if self.ratio <= 0. {
            return px(0.);
        }
        ((top - INSET) / self.ratio).clamp(px(0.), max)
    }
}

#[derive(Default)]
struct DragState {
    /// Where in the thumb it's held.
    held: Cell<Option<Pixels>>,
    hovered: Cell<bool>,
}

impl IntoElement for Scrollbar {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Scrollbar {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style {
            position: Position::Absolute,
            ..Style::default()
        };
        style.inset.top = px(0.).into();
        style.inset.right = px(0.).into();
        style.size = size(WIDTH.into(), relative(1.).into());
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) -> Hitbox {
        window.insert_hitbox(bounds, HitboxBehavior::BlockMouseExceptScroll)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        hitbox: &mut Hitbox,
        window: &mut Window,
        _: &mut App,
    ) {
        let target = self.target.clone();
        let max = target.max();
        let Some(thumb) = Thumb::new(bounds.size.height, target.scrolled(), max) else {
            return;
        };
        let Some(id) = id else {
            return;
        };
        let state = window.with_element_state::<Rc<DragState>, _>(id, |state, _| {
            let state = state.unwrap_or_default();
            (state.clone(), state)
        });
        let active = state.held.get().is_some() || hitbox.is_hovered(window);
        state.hovered.set(hitbox.is_hovered(window));
        let color = if active {
            self.active_color
        } else {
            self.color
        };
        let width = if active { px(8.) } else { px(6.) };
        let layer = target.smooth_scroll().map(|smooth| smooth.layer);
        window.paint_scroll_link(layer, thumb.ratio, |window| {
            let origin = point(bounds.right() - INSET - width, bounds.top() + thumb.top);
            window.paint_quad(
                PaintQuad::new(Bounds::new(origin, size(width, thumb.height)))
                    .background(color)
                    .corner_radii(width / 2.),
            );
        });

        let view = window.current_view();
        let scroll_to = {
            let target = target.clone();
            move |top: Pixels, window: &mut Window, cx: &mut App| {
                if let Some(smooth) = target.smooth_scroll() {
                    smooth.stop(window.scale_factor());
                }
                target.scroll_to(thumb.scrolled(top, max));
                cx.notify(view);
            }
        };
        window.on_mouse_event({
            let (state, hitbox, scroll_to) = (state.clone(), hitbox.clone(), scroll_to.clone());
            let target = target.clone();
            move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble
                    || event.button != MouseButton::Left
                    || !hitbox.is_hovered(window)
                {
                    return;
                }
                let at = event.position.y - bounds.top();
                target.drag_started();
                if at >= thumb.top && at < thumb.top + thumb.height {
                    state.held.set(Some(at - thumb.top));
                } else {
                    // Pressed beside it, the thumb comes to the pointer.
                    state.held.set(Some(thumb.height / 2.));
                    scroll_to(at - thumb.height / 2., window, cx);
                }
                cx.stop_propagation();
                cx.notify(view);
            }
        });
        window.on_mouse_event({
            let (state, hitbox) = (state.clone(), hitbox.clone());
            let target = target.clone();
            move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                if let Some(held) = state.held.get() {
                    if event.pressed_button == Some(MouseButton::Left) {
                        scroll_to(event.position.y - bounds.top() - held, window, cx);
                        cx.stop_propagation();
                        return;
                    }
                    state.held.set(None);
                    target.drag_ended();
                    cx.notify(view);
                }
                if state.hovered.get() != hitbox.is_hovered(window) {
                    cx.notify(view);
                }
            }
        });
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture
                && event.button == MouseButton::Left
                && state.held.take().is_some()
            {
                target.drag_ended();
                cx.notify(view);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thumb_spans_its_track() {
        let (track, max) = (px(400.), px(1200.));
        let top = Thumb::new(track, px(0.), max).unwrap();
        assert_eq!((top.top, top.height), (px(2.), px(99.)));
        let end = Thumb::new(track, max, max).unwrap();
        assert!((end.top + end.height - px(398.)).abs() < px(0.01));
    }

    #[test]
    fn dragging_is_the_reverse_of_scrolling() {
        let (track, max) = (px(400.), px(90000.));
        for scrolled in [0., 1., 4500., 90000.] {
            let thumb = Thumb::new(track, px(scrolled), max).unwrap();
            assert!(thumb.height >= SHORTEST);
            let back = thumb.scrolled(thumb.top, max);
            assert!((back - px(scrolled)).abs() < px(1.), "{back:?} {scrolled}");
        }
    }

    #[test]
    fn there_is_no_thumb_with_nothing_to_scroll() {
        assert_eq!(Thumb::new(px(400.), px(0.), px(0.)), None);
    }
}
