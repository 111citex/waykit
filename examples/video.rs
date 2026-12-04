//! Plays a video, and says how well it goes. Give it a file's path or a URL.

use std::time::{Duration, Instant};
use waykit::{
    ActiveTheme as _, App, Bounds, Context, Entity, IntoElement, Render, Window, WindowBounds,
    WindowOptions, application, div,
    prelude::*,
    px, size, theme_window,
    video::{VideoPlayer, video},
};

struct Page {
    player: Entity<VideoPlayer>,
}

impl Render for Page {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        theme_window(window, cx);
        let theme = cx.theme();
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_4()
            .p_5()
            .bg(theme.window)
            .text_color(theme.label)
            .text_size(px(13.))
            .child(
                div()
                    .id("video")
                    .flex_1()
                    .min_h_0()
                    .child(
                        video(&self.player)
                            .size_full()
                            .rounded(px(20.))
                            .rounded_smoothing(1.),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.player.update(cx, |player, cx| {
                            if player.is_playing() {
                                player.pause(cx)
                            } else {
                                player.play(cx)
                            }
                        })
                    })),
            )
            .child(
                div()
                    .id("rows")
                    .flex_none()
                    .h(px(140.))
                    .overflow_y_scroll()
                    .smooth_scroll()
                    .rounded(px(18.))
                    .rounded_smoothing(1.)
                    .bg(theme.raised)
                    .children((1..=200).map(|row| {
                        div()
                            .id(row)
                            .flex()
                            .px_4()
                            .py_1()
                            .hover_style({
                                let hover = theme.control_hover;
                                move |style| style.bg(hover)
                            })
                            .child(format!("Scroll me while it plays, row {row}"))
                    })),
            )
    }
}

fn main() {
    let source = std::env::args().nth(1).expect("say which video to play");
    application().run(move |cx: &mut App| {
        let player = cx.new(|cx| {
            let mut player = VideoPlayer::new(source, cx);
            player.play(cx);
            player
        });
        let watched = player.downgrade();
        cx.spawn(async move |cx| {
            let mut last = (Instant::now(), 0, 0);
            loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let Ok((shown, stats, position, state)) = watched.update(cx, |player, _| {
                    (
                        player.frames_shown(),
                        player.stats(),
                        player.position(),
                        format!("{:?}", player.state()),
                    )
                }) else {
                    break;
                };
                let (decoder, late) = stats.unwrap_or(("none", 0));
                let seconds = last.0.elapsed().as_secs_f64();
                println!(
                    "{state} at {:.1} s: {:.1} frames a second, {} late, decoded by {decoder}",
                    position.as_secs_f64(),
                    (shown - last.1) as f64 / seconds,
                    late - last.2,
                );
                last = (Instant::now(), shown, late);
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(1280.), px(920.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| cx.new(|_| Page { player }),
        )
        .expect("a window could not be opened");
    });
}
