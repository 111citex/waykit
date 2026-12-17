//! Ways to pick: switches in every size, checkboxes, radio buttons and segmented controls. Tab
//! moves between them, Space switches, checks and picks, and Left and Right move a segmented
//! control's pick.

use waykit::{
    ActiveTheme as _, App, Bounds, Context, IntoElement, Render, Window, WindowBounds,
    WindowOptions, application,
    components::{ButtonSize, Checkbox, RadioButton, SegmentedControl, Toggle, radio_group},
    div,
    prelude::*,
    px, size, theme_window,
};

struct Choices {
    toggles: [bool; 5],
    wifi: bool,
    checks: [bool; 3],
    size: usize,
    view: usize,
    tab: usize,
}

const VIEWS: [&str; 3] = ["Icons", "List", "Columns"];

impl Render for Choices {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        theme_window(window, cx);
        let theme = cx.theme();
        let heading = |text: &'static str| {
            div()
                .text_size(px(11.))
                .text_color(theme.secondary_label)
                .child(text)
        };
        let page = cx.entity().downgrade();
        let change = move |update: fn(&mut Choices, usize, bool), at: usize| {
            let page = page.clone();
            move |value: bool, _: &mut Window, cx: &mut App| {
                page.update(cx, |page, cx| {
                    update(page, at, value);
                    cx.notify();
                })
                .ok();
            }
        };
        let pick = |update: fn(&mut Choices, usize)| {
            let page = cx.entity().downgrade();
            move |index: usize, _: &mut Window, cx: &mut App| {
                page.update(cx, |page, cx| {
                    update(page, index);
                    cx.notify();
                })
                .ok();
            }
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_4()
            .p_5()
            .bg(theme.window)
            .text_color(theme.label)
            .text_size(px(13.))
            .child(heading("SWITCHES, IN EVERY SIZE"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .children(ButtonSize::ALL.into_iter().enumerate().map(|(at, size)| {
                        Toggle::new(("toggle", at), self.toggles[at])
                            .size(size)
                            .on_change(change(|page, at, on| page.toggles[at] = on, at))
                    }))
                    .child(Toggle::new("disabled-toggle", true).disabled(true)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Toggle::new("wifi", self.wifi)
                            .on_change(change(|page, _, on| page.wifi = on, 0)),
                    )
                    .child(if self.wifi {
                        "Wi-Fi is on"
                    } else {
                        "Wi-Fi is off"
                    }),
            )
            .child(heading("CHECKBOXES"))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children(
                        [
                            "Show hidden files",
                            "Show file extensions",
                            "Open in new windows",
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(at, label)| {
                            Checkbox::new(("check", at), label, self.checks[at])
                                .on_change(change(|page, at, on| page.checks[at] = on, at))
                        }),
                    )
                    .child(
                        Checkbox::new("disabled-check", "Can't be changed", true).disabled(true),
                    ),
            )
            .child(heading("RADIO BUTTONS"))
            .child(radio_group(
                "sizes",
                ["Small", "Medium", "Large"],
                self.size,
                pick(|page, index| page.size = index),
            ))
            .child(RadioButton::new("disabled-radio", "Can't be picked", false).disabled(true))
            .child(heading("SEGMENTED CONTROLS"))
            .child(
                SegmentedControl::new("view", VIEWS, self.view)
                    .on_pick(pick(|page, index| page.view = index)),
            )
            .child(
                SegmentedControl::new("tab", ["Day", "Week", "Month", "Year"], self.tab)
                    .size(ButtonSize::Small)
                    .on_pick(pick(|page, index| page.tab = index)),
            )
            .child(
                div()
                    .text_color(theme.secondary_label)
                    .child(format!("Showing {}", VIEWS[self.view])),
            )
    }
}

fn main() {
    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(640.), px(620.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|_| Choices {
                    toggles: [false, true, false, true, false],
                    wifi: true,
                    checks: [false, true, false],
                    size: 1,
                    view: 0,
                    tab: 1,
                })
            },
        )
        .expect("a window could not be opened");
    });
}
