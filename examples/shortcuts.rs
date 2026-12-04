//! Shortcuts in each scope. Ctrl + K works anywhere in the window, but the box below takes it
//! over while it's focused. Ctrl + Alt + H is offered to the desktop as a global shortcut.

use waykit::{
    ActiveTheme as _, App, Bounds, Context, FocusHandle, IntoElement, Render, Subscription, Window,
    WindowBounds, WindowOptions, application,
    components::{ShowToast, Toast, ToastKind, toasts},
    div, keys,
    prelude::*,
    px,
    shortcuts::{AddShortcut, Scope},
    size, theme_window,
};

struct Page {
    focus: FocusHandle,
    _shortcuts: Vec<Subscription>,
}

impl Page {
    fn new(cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let shortcuts = vec![
            cx.add_shortcut(Scope::Local, [keys!(Ctrl + K)], |_, _, cx| {
                cx.show_toast(Toast::new("Local: Ctrl + K, anywhere in the window"))
            }),
            cx.add_shortcut(
                Scope::Focused(focus.clone()),
                [keys!(Ctrl + K), keys!(F2)],
                |_, _, cx| {
                    cx.show_toast(Toast::new("Focused: the box has focus").kind(ToastKind::Info))
                },
            ),
            cx.add_shortcut(
                Scope::Global {
                    id: "say-hi",
                    description: "Say hi from the waykit example",
                },
                [keys!(Ctrl + Alt + H)],
                |_, _, cx| {
                    cx.show_toast(
                        Toast::new("Global: pressed from anywhere").kind(ToastKind::Success),
                    )
                },
            ),
        ];
        Self {
            focus,
            _shortcuts: shortcuts,
        }
    }
}

impl Render for Page {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        theme_window(window, cx);
        let theme = cx.theme();
        let focused = self.focus.is_focused(window);
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(16.))
            .p(px(32.))
            .bg(theme.window)
            .text_color(theme.label)
            .text_size(px(13.))
            .child("Press Ctrl + K anywhere: the local shortcut runs.")
            .child(
                div()
                    .id("box")
                    .track_focus(&self.focus)
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(120.))
                    .rounded(px(16.))
                    .rounded_smoothing(1.)
                    .bg(theme.raised)
                    .border_2()
                    .border_color(if focused {
                        theme.accent
                    } else {
                        theme.separator
                    })
                    .child(if focused {
                        "Focused: Ctrl + K or F2 runs this box's shortcut instead"
                    } else {
                        "Click to focus this box"
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.focus.focus(window, cx);
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .text_color(theme.secondary_label)
                    .child("Ctrl + Alt + H is offered to the desktop as a global shortcut."),
            )
            .child(toasts())
    }
}

fn main() {
    application().run(|cx: &mut App| {
        waykit::shortcuts::set_app_id(cx, "io.github.waykit.Shortcuts");
        let bounds = Bounds::centered(None, size(px(560.), px(360.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                app_id: Some("waykit-shortcuts".into()),
                ..Default::default()
            },
            |_, cx| cx.new(Page::new),
        )
        .expect("a window could not be opened");
    });
}
