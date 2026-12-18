//! Plays a video with controls, and says how well it goes. Give it a file's path or a URL.

use std::time::{Duration, Instant};
use waykit::{
    ActiveTheme as _, App, Bounds, Context, Entity, IntoElement, Render, Window, WindowBounds,
    WindowOptions, application,
    components::{Button, ButtonStyle, Surface},
    div,
    prelude::*,
    px, size, theme_window,
    video::{ControlsLook, QualityChosen, VideoControls, VideoPlayer},
};

/// Counts the memory the app takes, for the performance inspector (Ctrl + Shift + I or F12).
#[global_allocator]
static ALLOCATOR: waykit::inspector::CountingAllocator = waykit::inspector::CountingAllocator;

struct Page {
    controls: Entity<VideoControls>,
    /// The look picked here. Kept rather than read from the controls, which change every frame
    /// while the video plays: the page reading them would be built again with them.
    look: ControlsLook,
}

impl Render for Page {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        theme_window(window, cx);
        let theme = cx.theme();
        let look = self.look;
        let page = cx.entity().downgrade();
        let look_button = |id: &'static str, label: &'static str, this_look: ControlsLook| {
            let controls = self.controls.clone();
            let page = page.clone();
            Button::new(id, label)
                .style(if look == this_look {
                    ButtonStyle::Prominent
                } else {
                    ButtonStyle::Standard
                })
                .surface(Surface::Glass)
                .on_click(move |_, _, cx| {
                    controls.update(cx, |controls, cx| controls.set_look(this_look, cx));
                    page.update(cx, |page, cx| {
                        page.look = this_look;
                        cx.notify();
                    })
                    .ok();
                })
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
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .rounded(px(20.))
                    .rounded_smoothing(1.)
                    .overflow_hidden()
                    // Reused as it was when only the controls change, such as the playback bar
                    // moving, so the rest of the page isn't rebuilt with them.
                    .child(
                        self.controls
                            .clone()
                            .cached(waykit::StyleRefinement::default().size_full()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child("Look out of fullscreen:")
                    .child(look_button("compact", "Compact", ControlsLook::Compact))
                    .child(look_button("cinema", "Cinema", ControlsLook::Cinema)),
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
    application()
        .performance_inspector(None)
        .run(move |cx: &mut App| {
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
                    let (decoder, conversion, late) = stats.unwrap_or(("none", "none", 0));
                    let seconds = last.0.elapsed().as_secs_f64();
                    println!(
                        "{state} at {:.1} s: {:.1} frames a second, {} late, decoded by {decoder} ({conversion})",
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
                |_, cx| {
                    cx.new(|cx| {
                        let controls = cx.new(|cx| {
                            let mut controls = VideoControls::new(player, cx);
                            controls.set_title(Some("A test video"), cx);
                            controls.set_description(
                                Some("Plays from your computer. Hover the bar to see pictures."),
                                cx,
                            );
                            // Only shows the menu: this example plays one file whatever is picked.
                            controls.set_qualities(["2160p", "1440p", "1080p", "720p"], None, cx);
                            controls
                        });
                        cx.subscribe(&controls, |_, _, chosen: &QualityChosen, _| {
                            println!("Quality picked: {:?}", chosen.0);
                        })
                        .detach();
                        let look = controls.read(cx).look();
                        Page { controls, look }
                    })
                },
            )
            .expect("a window could not be opened");
        });
}
