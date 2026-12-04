use crate::theme::{ActiveTheme as _, Theme};
use gpui::{
    AnyDrag, App, Context, CursorStyle, IntoElement, Pixels, Point, Render, SharedString, Window,
    div, point, prelude::*, px, svg,
};

/// Where the label is from the cursor.
const FROM_CURSOR: Pixels = px(10.);

/// What's shown at the cursor while something is dragged: a glass pill with a name.
///
/// It's blurred in the application's own windows, and see-through outside of them.
#[derive(Clone)]
pub struct DragLabel {
    name: SharedString,
    icon: Option<SharedString>,
    count: usize,
}

impl DragLabel {
    /// A label that says `name`.
    pub fn new(name: impl Into<SharedString>) -> Self {
        Self {
            name: name.into(),
            icon: None,
            count: 1,
        }
    }

    /// Adds an icon, the path of an SVG in the application's assets.
    pub fn icon(mut self, path: impl Into<SharedString>) -> Self {
        self.icon = Some(path.into());
        self
    }

    /// Sets how many things are dragged. The number is shown if there's more than one.
    pub fn count(mut self, count: usize) -> Self {
        self.count = count;
        self
    }

    /// A drag of `value` with this label, for `on_drag_alt()`.
    pub fn drag<T: Clone + 'static>(
        self,
        value: T,
    ) -> impl Fn(Point<Pixels>, Option<CursorStyle>, &mut Window, &mut App) -> AnyDrag + 'static
    {
        move |_, cursor_style, _, cx| {
            let label = self.clone();
            // The colors stay the ones that it started with.
            let theme = cx.theme();
            let view = cx.new(|_| DragLabelView { label, theme });
            let mut drag = AnyDrag::new(value.clone(), view);
            drag.cursor_offset = point(-FROM_CURSOR, -FROM_CURSOR);
            drag.cursor_style = cursor_style;
            drag
        }
    }
}

struct DragLabelView {
    label: DragLabel,
    theme: Theme,
}

impl Render for DragLabelView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = &self.theme;
        let icon_color = theme.accent;
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(32.))
            .px(px(12.))
            .rounded_full()
            .bg(theme.glass)
            .backdrop_blur(px(20.))
            .border_1()
            .border_color(theme.separator)
            .text_size(px(13.))
            .line_height(px(16.))
            .text_color(theme.label)
            .when_some(self.label.icon.clone(), |this, path| {
                this.child(svg().path(path).size(px(16.)).text_color(icon_color))
            })
            .child(
                div()
                    .max_w(px(220.))
                    .truncate()
                    .child(self.label.name.clone()),
            )
            .when(self.label.count > 1, |this| {
                this.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .h(px(18.))
                        .min_w(px(18.))
                        .px(px(5.))
                        .rounded_full()
                        .bg(theme.accent)
                        .text_size(px(11.))
                        .line_height(px(14.))
                        .text_color(theme.on_accent)
                        .child(self.label.count.to_string()),
                )
            })
    }
}
