//! Alerts and toasts. Open an alert and answer it with the mouse, Enter or Escape, or show a
//! toast of each kind.

use std::time::Duration;
use waykit::{
    ActiveTheme as _, App, Bounds, Context, IntoElement, Render, SharedString, Window,
    WindowBounds, WindowOptions, application,
    components::{
        Alert, AlertButton, AlertRole, Button, ButtonStyle, ShowToast, Toast, ToastKind, toasts,
    },
    div,
    prelude::*,
    px, size, theme_window,
};

/// Which alert is open.
#[derive(Clone, Copy, PartialEq)]
enum Open {
    Delete,
    Save,
}

struct Popups {
    open: Option<Open>,
    answer: SharedString,
}

impl Popups {
    fn answered(&mut self, answer: &str, cx: &mut Context<Self>) {
        self.open = None;
        self.answer = format!("You picked: {answer}").into();
        cx.notify();
    }

    fn alert(&self, open: Open, cx: &mut Context<Self>) -> Alert {
        let pick = |answer: &'static str, cx: &mut Context<Self>| {
            let this = cx.entity().downgrade();
            move |_: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| this.answered(answer, cx)).ok();
            }
        };
        match open {
            Open::Delete => Alert::new("delete", "Delete “Holiday photos”?")
                .message("This can't be undone.")
                .button(AlertButton::new(
                    "Cancel",
                    AlertRole::Cancel,
                    pick("Cancel", cx),
                ))
                .button(AlertButton::new(
                    "Delete",
                    AlertRole::Destructive,
                    pick("Delete", cx),
                )),
            Open::Save => Alert::new("save", "Save changes to “Notes” before closing?")
                .message("Your changes will be lost if you don't save them.")
                .button(AlertButton::new("Save", AlertRole::Main, pick("Save", cx)))
                .button(AlertButton::new(
                    "Don't Save",
                    AlertRole::Normal,
                    pick("Don't Save", cx),
                ))
                .button(AlertButton::new(
                    "Cancel",
                    AlertRole::Cancel,
                    pick("Cancel", cx),
                )),
        }
    }
}

impl Render for Popups {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        theme_window(window, cx);
        let theme = cx.theme();
        let page = cx.entity().downgrade();
        let open = |which: Open| {
            let page = page.clone();
            move |_: &waykit::ClickEvent, _: &mut Window, cx: &mut App| {
                page.update(cx, |this, cx| {
                    this.open = Some(which);
                    cx.notify();
                })
                .ok();
            }
        };
        let toast_button = |id: &'static str, label: &'static str, toast: Toast| {
            Button::new(id, label).on_click(move |_, _, cx| cx.show_toast(toast.clone()))
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(20.))
            .p(px(32.))
            .bg(theme.window)
            .text_color(theme.label)
            .text_size(px(13.))
            .child("Alerts")
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(Button::new("open-delete", "Two buttons").on_click(open(Open::Delete)))
                    .child(
                        Button::new("open-save", "Three buttons")
                            .style(ButtonStyle::Prominent)
                            .on_click(open(Open::Save)),
                    ),
            )
            .child(
                div()
                    .text_color(theme.secondary_label)
                    .child(self.answer.clone()),
            )
            .child("Toasts")
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(toast_button("plain", "Plain", Toast::new("Link copied")))
                    .child(toast_button(
                        "success",
                        "Success",
                        Toast::new("Saved to Downloads").kind(ToastKind::Success),
                    ))
                    .child(toast_button(
                        "info",
                        "Info",
                        Toast::new("3 new emails").kind(ToastKind::Info),
                    ))
                    .child(toast_button(
                        "warning",
                        "Warning",
                        Toast::new("Battery at 10%").kind(ToastKind::Warning),
                    ))
                    .child(toast_button(
                        "error",
                        "Error",
                        Toast::new("Couldn't connect").kind(ToastKind::Error),
                    ))
                    .child(toast_button(
                        "undo",
                        "With Undo",
                        Toast::new("Moved to Trash")
                            .stays(Duration::from_secs(6))
                            .action("Undo", |_, cx| {
                                cx.show_toast(Toast::new("Put back").kind(ToastKind::Success))
                            }),
                    )),
            )
            .when_some(self.open, |this, open| this.child(self.alert(open, cx)))
            .child(toasts())
    }
}

fn main() {
    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(640.), px(480.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|_| Popups {
                    open: None,
                    answer: "Nothing picked yet".into(),
                })
            },
        )
        .expect("a window could not be opened");
    });
}
