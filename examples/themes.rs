//! The themes, and what they look like on what there is so far.

use waykit::{
    ActiveTheme as _, App, Bounds, Context, IntoElement, Render, ScrollHandle, SystemTheme, Theme,
    Window, WindowBounds, WindowOptions, application,
    components::{Button, ButtonSize, ButtonStyle},
    div,
    prelude::*,
    px, scrollbar, size, theme_window,
};

struct Themes {
    scroll: ScrollHandle,
    clicks: usize,
}

impl Themes {
    fn swatches(theme: &Theme) -> impl IntoElement {
        let colors = [
            ("window", theme.window),
            ("content", theme.content),
            ("raised", theme.raised),
            ("control", theme.control),
            ("accent", theme.accent),
            ("red", theme.red),
        ];
        let label = theme.secondary_label;
        let line = theme.separator;
        div()
            .flex()
            .flex_wrap()
            .gap_3()
            .children(colors.map(move |(name, color)| {
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .size(px(52.))
                            .rounded(px(14.))
                            .rounded_smoothing(1.)
                            .border_1()
                            .border_color(line)
                            .bg(color),
                    )
                    .child(
                        div()
                            .flex()
                            .text_size(px(11.))
                            .text_color(label)
                            .child(name),
                    )
            }))
    }
}

impl Render for Themes {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        theme_window(window, cx);
        let theme = cx.theme();
        let current = theme.name;
        let card = |theme: &Theme| {
            div()
                .flex()
                .flex_col()
                .gap_3()
                .p_4()
                .rounded(px(20.))
                .rounded_smoothing(1.)
                .bg(theme.raised)
                .border_1()
                .border_color(theme.separator)
        };
        div()
            .relative()
            .size_full()
            .bg(theme.window)
            .text_color(theme.label)
            .text_size(px(13.))
            .child(
                div()
                    .id("page")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .smooth_scroll()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .p_5()
                    .pt(px(90.))
                    .child(
                        card(&theme)
                            .child(
                                div()
                                    .flex()
                                    .text_size(px(22.))
                                    .line_height(px(26.))
                                    .child(current),
                            )
                            .child(Self::swatches(&theme)),
                    )
                    .child(
                        card(&theme)
                            .text_selectable(true)
                            .child(
                                div()
                                    .flex()
                                    .child("Primary text: the quick brown fox. نص أساسي."),
                            )
                            .child(
                                div()
                                    .flex()
                                    .text_color(theme.secondary_label)
                                    .child("Secondary text: select me."),
                            )
                            .child(
                                div()
                                    .flex()
                                    .text_color(theme.tertiary_label)
                                    .child("Tertiary text."),
                            ),
                    )
                    .child(
                        card(&theme)
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_3()
                                    .child(
                                        Button::new("ok", "Prominent")
                                            .style(ButtonStyle::Prominent)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.clicks += 1;
                                                cx.notify();
                                            })),
                                    )
                                    .child(Button::new("standard", "Standard"))
                                    .child(
                                        Button::new("delete", "Delete")
                                            .style(ButtonStyle::Destructive),
                                    )
                                    .child(Button::new("no", "Disabled").disabled(true)),
                            )
                            .children(
                                [
                                    ButtonStyle::Standard,
                                    ButtonStyle::Prominent,
                                    ButtonStyle::Destructive,
                                ]
                                .map(|style| {
                                    div().flex().flex_wrap().items_center().gap_3().children(
                                        ButtonSize::ALL.map(|size| {
                                            Button::new(
                                                format!("{style:?} {size:?}"),
                                                format!("{size:?}"),
                                            )
                                            .style(style)
                                            .size(size)
                                        }),
                                    )
                                }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .child(format!("Prominent was clicked {} times", self.clicks)),
                            ),
                    )
                    .children((0..20).map(|row| {
                        div()
                            .id(row)
                            .flex_none()
                            .flex()
                            .h(px(44.))
                            .items_center()
                            .px_4()
                            .rounded(px(12.))
                            .rounded_smoothing(1.)
                            .bg(theme.content)
                            .hover_style({
                                let hover = theme.control_hover;
                                move |style| style.bg(hover)
                            })
                            .child(format!("Row {row}"))
                    })),
            )
            .child(
                div()
                    .absolute()
                    .top(px(14.))
                    .left(px(20.))
                    .right(px(20.))
                    .flex()
                    .justify_center()
                    .gap_3()
                    .p_3()
                    .rounded(px(24.))
                    .rounded_smoothing(1.)
                    .bg(theme.glass)
                    .backdrop_blur(px(30.))
                    .border_1()
                    .border_color(theme.separator)
                    .children(
                        [
                            ("System: GTK", SystemTheme::Gtk),
                            ("System: Qt", SystemTheme::Qt),
                        ]
                        .map(|(name, which)| {
                            Button::new(name, name)
                                .on_click(move |_, _, cx| Theme::follow_system(which, cx))
                        }),
                    )
                    .children(Theme::all().map(|choice| {
                        let name = choice.name;
                        Button::new(name, name)
                            .style(if name == current {
                                ButtonStyle::Prominent
                            } else {
                                ButtonStyle::Standard
                            })
                            .on_click(move |_, _, cx| choice.clone().apply(cx))
                    })),
            )
            .child(
                scrollbar("bar", &self.scroll)
                    .colors(theme.scroll_thumb, theme.scroll_thumb_active),
            )
    }
}

fn main() {
    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(760.), px(820.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|_| Themes {
                    scroll: ScrollHandle::new(),
                    clicks: 0,
                })
            },
        )
        .expect("a window could not be opened");
    });
}
