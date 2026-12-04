//! Sliders and steppers. Sliders: free ones, ones with tick marks, ones that stop only on their ticks, every size, and
//! a disabled one. Click one and use the arrow keys, Page Up and Down, Home and End too.
//! Steppers: hold a button to keep counting.

use waykit::{
    ActiveTheme as _, App, Bounds, Context, IntoElement, PixelMode, Render, SharedString, Window,
    WindowBounds, WindowOptions, application,
    components::{Button, ButtonStyle, Slider, SliderSize, Stepper, StepperLook},
    div,
    prelude::*,
    px, size, theme_window,
};

struct Sliders {
    values: [f32; 6],
    counts: [f64; 3],
}

impl Sliders {
    fn row(
        &self,
        index: usize,
        label: &'static str,
        shown: impl Fn(f32) -> String,
        slider: Slider,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let value = self.values[index];
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div().flex().justify_between().child(label).child(
                    div()
                        .text_color(theme.secondary_label)
                        .child(SharedString::from(shown(value))),
                ),
            )
            .child({
                let changed = cx.listener(move |this, value: &f32, _, cx| {
                    this.values[index] = *value;
                    cx.notify();
                });
                slider.on_change(move |value, window, cx| changed(&value, window, cx))
            })
    }
}

impl Sliders {
    fn stepper(
        &self,
        index: usize,
        label: &'static str,
        stepper: Stepper,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let changed = cx.listener(move |this, value: &f64, _, cx| {
            this.counts[index] = *value;
            cx.notify();
        });
        div().flex().flex_col().gap_2().child(label).child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(stepper.on_change(move |value, window, cx| changed(&value, window, cx)))
                .child(SharedString::from(format!("{}", self.counts[index]))),
        )
    }
}

impl Render for Sliders {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        theme_window(window, cx);
        let theme = cx.theme();
        let percent = |value: f32| format!("{:.0}%", value * 100.);
        let v = self.values;
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(28.))
            .p(px(32.))
            .bg(theme.window)
            .text_color(theme.label)
            .text_size(px(13.))
            .child({
                let zoom = cx.zoom();
                let physical = window.pixel_mode() == PixelMode::Physical;
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("smaller", "Zoom out")
                            .on_click(|_, _, cx| cx.set_zoom(cx.zoom() - 0.1)),
                    )
                    .child(
                        Button::new("actual", format!("{:.0}%", zoom * 100.))
                            .on_click(|_, _, cx| cx.set_zoom(1.)),
                    )
                    .child(
                        Button::new("bigger", "Zoom in")
                            .on_click(|_, _, cx| cx.set_zoom(cx.zoom() + 0.1)),
                    )
                    .child(
                        Button::new("pixels", "Physical pixels")
                            .style(if physical {
                                ButtonStyle::Prominent
                            } else {
                                ButtonStyle::Standard
                            })
                            .on_click(move |_, _, cx| {
                                cx.set_pixel_mode(if physical {
                                    PixelMode::Logical
                                } else {
                                    PixelMode::Physical
                                })
                            }),
                    )
            })
            .child(self.row(0, "Free", percent, Slider::new("free", v[0]), cx))
            .child(self.row(
                1,
                "Tick marks, stops anywhere",
                percent,
                Slider::new("ticks", v[1]).ticks(11),
                cx,
            ))
            .child(
                self.row(
                    2,
                    "Stops only on its 5 ticks, from 1 to 5",
                    |value| format!("{value:.0}"),
                    Slider::new("steps", v[2])
                        .range(1., 5.)
                        .ticks(5)
                        .only_ticks(true),
                    cx,
                ),
            )
            .child(self.row(
                3,
                "Small",
                percent,
                Slider::new("small", v[3]).size(SliderSize::Small),
                cx,
            ))
            .child(self.row(
                4,
                "Mini",
                percent,
                Slider::new("mini", v[4]).size(SliderSize::Mini),
                cx,
            ))
            .child(self.row(
                5,
                "Disabled",
                percent,
                Slider::new("disabled", v[5]).disabled(true),
                cx,
            ))
            .child(
                div()
                    .flex()
                    .gap(px(28.))
                    .items_center()
                    .child(self.stepper(
                        0,
                        "Arrows",
                        Stepper::new("arrows", self.counts[0]).range(0., 10.),
                        cx,
                    ))
                    .child(
                        self.stepper(
                            1,
                            "Wide, steps of 0.25",
                            Stepper::new("wide", self.counts[1])
                                .range(0., 5.)
                                .step(0.25)
                                .look(StepperLook::Wide),
                            cx,
                        ),
                    )
                    .child(self.stepper(
                        2,
                        "Wraps around at 0 and 100",
                        Stepper::new("wraps", self.counts[2]).wraps(true),
                        cx,
                    )),
            )
    }
}

fn main() {
    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(560.), px(720.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|_| Sliders {
                    values: [0.4, 0.7, 3., 0.5, 0.3, 0.6],
                    counts: [5., 1.5, 50.],
                })
            },
        )
        .expect("a window could not be opened");
    });
}
