//! Progress: a bar that fills as something gets done, one for when there's no telling how far it
//! has got, and spinners in every size.

use std::time::Duration;
use waykit::{
    ActiveTheme as _, App, Bounds, Context, IntoElement, Render, Window, WindowBounds,
    WindowOptions, application,
    components::{ButtonSize, ProgressBar, Spinner},
    div,
    prelude::*,
    px, size, theme_window,
};

struct Progress {
    done: f32,
}

impl Render for Progress {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        theme_window(window, cx);
        let theme = cx.theme();
        let heading = |text: &'static str| {
            div()
                .text_size(px(11.))
                .text_color(theme.secondary_label)
                .child(text)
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
            .child(heading("COPYING FILES"))
            .child(ProgressBar::new("copying", self.done))
            .child(
                div()
                    .text_color(theme.secondary_label)
                    .child(format!("{:.0}% done", self.done * 100.)),
            )
            .child(heading("WAITING FOR THE SERVER"))
            .child(ProgressBar::indeterminate("waiting"))
            .child(heading("SPINNERS, IN EVERY SIZE"))
            .child(
                div().flex().items_center().gap_4().children(
                    ButtonSize::ALL
                        .into_iter()
                        .enumerate()
                        .map(|(at, size)| Spinner::new(("spinner", at)).size(size)),
                ),
            )
    }
}

fn main() {
    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(520.), px(300.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|cx| {
                    // Fills over 8 seconds, then starts again.
                    cx.spawn(async move |this, cx| {
                        loop {
                            cx.background_executor()
                                .timer(Duration::from_millis(80))
                                .await;
                            let Ok(()) = this.update(cx, |this: &mut Progress, cx| {
                                this.done = if this.done >= 1. {
                                    0.
                                } else {
                                    this.done + 0.01
                                };
                                cx.notify();
                            }) else {
                                break;
                            };
                        }
                    })
                    .detach();
                    Progress { done: 0. }
                })
            },
        )
        .expect("a window could not be opened");
    });
}
