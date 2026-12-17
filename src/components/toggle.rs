//! Switches, checkboxes, radio buttons and segmented controls: ways to pick, as Apple's guide
//! describes them.

use super::ButtonSize;
use crate::theme::ActiveTheme as _;
use gpui::{
    App, BoxShadow, ClickEvent, ElementId, FocusHandle, IntoElement, MotionDurationExt as _,
    RenderOnce, SharedString, Window, div, ease_in_out, prelude::*, px, svg,
};
use gpui_elements::switch::{BaseSwitch, BaseSwitchThumb};
use std::{rc::Rc, time::Duration};

/// How long a switch's knob, a segmented control's highlight or a box's fill takes to move.
const MOVE: Duration = Duration::from_millis(200);

type OnChange<T> = Rc<dyn Fn(T, &mut Window, &mut App)>;

/// The focus ring's shadow, in the accent color, which doesn't move anything around it.
fn focus_ring(cx: &App) -> BoxShadow {
    let mut ring = cx.theme().accent;
    ring.alpha *= 0.5;
    BoxShadow::new(px(0.), px(0.), ring).spread_radius(px(3.))
}

/// A focus handle kept for `id` across frames, that Tab reaches unless `disabled`.
fn kept_focus(id: &ElementId, disabled: bool, window: &mut Window, cx: &mut App) -> FocusHandle {
    let focus = window.use_keyed_state(SharedString::from(format!("{id:?}-focus")), cx, |_, cx| {
        cx.focus_handle()
    });
    focus.read(cx).clone().tab_stop(!disabled)
}

/// A switch that turns something on or off, which happens right away.
///
/// Click it, drag its knob, or reach it with Tab and press Space.
#[derive(IntoElement)]
pub struct Toggle {
    id: ElementId,
    on: bool,
    size: ButtonSize,
    disabled: bool,
    on_change: Option<OnChange<bool>>,
}

impl Toggle {
    /// A switch, on or off.
    pub fn new(id: impl Into<ElementId>, on: bool) -> Self {
        Self {
            id: id.into(),
            on,
            size: ButtonSize::default(),
            disabled: false,
            on_change: None,
        }
    }

    /// Sets how big it is: it's as tall as a button of the same size, give or take.
    pub fn size(mut self, size: ButtonSize) -> Self {
        self.size = size;
        self
    }

    /// Sets whether it can't be used now.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Runs `on_change` with whether it's on, when it's switched.
    pub fn on_change(mut self, on_change: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(on_change));
        self
    }
}

impl RenderOnce for Toggle {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (button_height, ..) = self.size.metrics();
        let height = (button_height * 0.92).round();
        let width = (height * 1.66).round();
        let inset = 2.;
        let knob = height - inset * 2.;
        let (on_color, off_color) = (theme.accent, theme.control_active);
        let ring = focus_ring(cx);
        let mut knob_shadow = gpui::black();
        knob_shadow.alpha = 0.25;
        let on_change = self.on_change;
        BaseSwitch::new(self.id)
            .checked(self.on)
            .disabled(self.disabled)
            .on_change(move |on, window, cx| {
                if let Some(on_change) = &on_change {
                    on_change(*on, window, cx);
                }
            })
            .with_state(move |base, on, disabled| {
                base.relative()
                    .flex_none()
                    .w(px(width))
                    .h(px(height))
                    .rounded_full()
                    .bg(if on { on_color } else { off_color })
                    .transitions(|transitions| transitions.bg(MOVE.with_easing(ease_in_out)))
                    .focus_visible_style(move |style| style.shadow(vec![ring.clone()]))
                    .when(disabled, |this| this.opacity(0.4))
                    .child(
                        BaseSwitchThumb::new("knob")
                            .absolute()
                            .top(px(inset))
                            .left(px(if on { width - knob - inset } else { inset }))
                            .size(px(knob))
                            .rounded_full()
                            .bg(gpui::white())
                            .shadow(vec![
                                BoxShadow::new(px(0.), px(1.), knob_shadow).blur_radius(px(2.)),
                            ])
                            .transitions(|transitions| {
                                transitions.left(MOVE.with_easing(ease_in_out))
                            }),
                    )
            })
    }
}

/// A check mark, drawn for waykit.
const CHECK: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M5 12.6l4.4 4.4L19 7.4" fill="none" stroke="#000" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

/// A box that's checked or not, with a label after it. Click it or its label, or reach it with
/// Tab and press Space.
#[derive(IntoElement)]
pub struct Checkbox {
    id: ElementId,
    label: SharedString,
    checked: bool,
    disabled: bool,
    radio: bool,
    on_change: Option<OnChange<bool>>,
}

impl Checkbox {
    /// A checkbox that says `label`.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, checked: bool) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            checked,
            disabled: false,
            radio: false,
            on_change: None,
        }
    }

    /// Sets whether it can't be used now.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Runs `on_change` with whether it's checked, when it's clicked.
    pub fn on_change(mut self, on_change: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(on_change));
        self
    }
}

impl RenderOnce for Checkbox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = kept_focus(&self.id, self.disabled, window, cx);
        let theme = cx.theme();
        let ring = focus_ring(cx);
        let (checked, radio) = (self.checked, self.radio);
        let box_size = 16.;
        let mark = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(box_size))
            .when(radio, |this| this.rounded_full())
            .when(!radio, |this| this.rounded(px(4.)).rounded_smoothing(1.))
            .bg(if checked { theme.accent } else { theme.raised })
            .border_1()
            .border_color(if checked {
                theme.accent
            } else {
                theme.separator
            })
            .transitions(|transitions| transitions.bg(MOVE.with_easing(ease_in_out)))
            .when(checked && !radio, |this| {
                this.child(svg().data(CHECK).size(px(12.)).text_color(theme.on_accent))
            })
            .when(checked && radio, |this| {
                this.child(div().size(px(6.)).rounded_full().bg(theme.on_accent))
            });
        let on_change = self.on_change;
        div()
            .id(self.id)
            .track_focus(&focus)
            .flex()
            .items_center()
            .gap(px(7.))
            .text_selectable(false)
            .child(
                div()
                    .rounded(px(if radio { box_size / 2. } else { 4. }))
                    .focus_visible_style(move |style| style.shadow(vec![ring.clone()]))
                    .child(mark),
            )
            .child(self.label)
            .when(self.disabled, |this| this.opacity(0.4))
            .when(!self.disabled, |this| {
                this.when_some(on_change, |this, on_change| {
                    this.on_click(move |_: &ClickEvent, window, cx| {
                        // A radio button is picked, never unpicked, by clicking it.
                        on_change(radio || !checked, window, cx)
                    })
                })
            })
    }
}

/// One of a few choices, with a label after it: picking it unpicks the others. Make one for each
/// choice, picked where it's the one chosen, or use [`radio_group`].
pub struct RadioButton;

impl RadioButton {
    /// A radio button that says `label`. `on_pick` runs when it's picked.
    #[allow(clippy::new_ret_no_self)]
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, picked: bool) -> Checkbox {
        Checkbox {
            radio: true,
            ..Checkbox::new(id, label, picked)
        }
    }
}

/// Radio buttons for `choices`, one under the other, with `picked` picked. `on_pick` runs with
/// the index of the one picked.
pub fn radio_group(
    id: impl Into<ElementId>,
    choices: impl IntoIterator<Item = impl Into<SharedString>>,
    picked: usize,
    on_pick: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let on_pick = Rc::new(on_pick);
    div()
        .id(id.into())
        .flex()
        .flex_col()
        .gap(px(8.))
        .children(choices.into_iter().enumerate().map(|(index, label)| {
            let on_pick = on_pick.clone();
            RadioButton::new(index, label, index == picked)
                .on_change(move |_, window, cx| on_pick(index, window, cx))
        }))
}

/// A row of a few choices, with the one picked highlighted, as Apple's segmented controls.
/// The highlight slides to a new choice.
#[derive(IntoElement)]
pub struct SegmentedControl {
    id: ElementId,
    choices: Vec<SharedString>,
    picked: usize,
    size: ButtonSize,
    segment_width: Option<f32>,
    disabled: bool,
    on_pick: Option<OnChange<usize>>,
}

impl SegmentedControl {
    /// A control for `choices`, with `picked` picked.
    pub fn new(
        id: impl Into<ElementId>,
        choices: impl IntoIterator<Item = impl Into<SharedString>>,
        picked: usize,
    ) -> Self {
        Self {
            id: id.into(),
            choices: choices.into_iter().map(Into::into).collect(),
            picked,
            size: ButtonSize::default(),
            segment_width: None,
            disabled: false,
            on_pick: None,
        }
    }

    /// Sets how big it is: as tall as a button of the same size.
    pub fn size(mut self, size: ButtonSize) -> Self {
        self.size = size;
        self
    }

    /// Sets each choice's width. Otherwise it's worked out from the longest choice.
    pub fn segment_width(mut self, width: f32) -> Self {
        self.segment_width = Some(width);
        self
    }

    /// Sets whether it can't be used now.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Runs `on_pick` with the index of the choice picked.
    pub fn on_pick(mut self, on_pick: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Some(Rc::new(on_pick));
        self
    }
}

impl RenderOnce for SegmentedControl {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = kept_focus(&self.id, self.disabled, window, cx);
        let theme = cx.theme();
        let ring = focus_ring(cx);
        let (height, padding, text, line) = self.size.metrics();
        let inset = 2.;
        // Equal segments, as wide as the longest choice needs, roughly.
        let longest = self
            .choices
            .iter()
            .map(|choice| choice.chars().count())
            .max()
            .unwrap_or(0) as f32;
        let segment = self
            .segment_width
            .unwrap_or_else(|| (longest * text * 0.6 + padding * 2.).max(height * 2.));
        let count = self.choices.len().max(1);
        let picked = self.picked.min(count - 1);
        let mut shadow = gpui::black();
        shadow.alpha = 0.15;
        let highlight = if theme.is_dark {
            theme.control_active
        } else {
            theme.raised
        };
        let on_pick = self.on_pick;
        let disabled = self.disabled;
        let last = count - 1;
        div()
            .id(self.id)
            .track_focus(&focus)
            .focus_visible_style(move |style| style.shadow(vec![ring.clone()]))
            .relative()
            .flex()
            .flex_none()
            .w(px(segment * count as f32 + inset * 2.))
            .h(px(height))
            .p(px(inset))
            .rounded(px(height / 2.))
            .rounded_smoothing(1.)
            .bg(theme.control)
            .text_size(px(text))
            .line_height(px(line))
            .text_color(theme.label)
            .text_selectable(false)
            .when(disabled, |this| this.opacity(0.4))
            .when(!disabled, |this| {
                // Left and right move the pick, as with the keyboard on Apple's.
                let on_pick = on_pick.clone();
                this.on_key_down(move |event, window, cx| {
                    let Some(on_pick) = &on_pick else { return };
                    let to = match event.keystroke.key.as_str() {
                        "left" if picked > 0 => picked - 1,
                        "right" if picked < last => picked + 1,
                        _ => return,
                    };
                    cx.stop_propagation();
                    on_pick(to, window, cx);
                })
            })
            .child(
                div()
                    .absolute()
                    .top(px(inset))
                    .left(px(inset + segment * picked as f32))
                    .w(px(segment))
                    .h(px(height - inset * 2.))
                    .rounded(px((height - inset * 2.) / 2.))
                    .rounded_smoothing(1.)
                    .bg(highlight)
                    .shadow(vec![
                        BoxShadow::new(px(0.), px(1.), shadow).blur_radius(px(3.)),
                    ])
                    .transitions(|transitions| transitions.left(MOVE.with_easing(ease_in_out))),
            )
            .children(self.choices.into_iter().enumerate().map(|(index, choice)| {
                let on_pick = on_pick.clone();
                div()
                    .id(index)
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .w(px(segment))
                    .h_full()
                    .child(choice)
                    .when(!disabled, |this| {
                        this.when_some(on_pick, |this, on_pick| {
                            this.on_click(move |_: &ClickEvent, window, cx| {
                                on_pick(index, window, cx)
                            })
                        })
                    })
            }))
    }
}

#[cfg(all(test, feature = "test-support"))]
mod tests {
    use super::*;
    use gpui::{Context, Modifiers, Render, TestAppContext, point};

    /// The controls at known places, keeping what they were changed to.
    struct Page {
        checked: bool,
        picked: usize,
        segment: usize,
        disabled: bool,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let page = cx.entity().downgrade();
            let set = move |update: fn(&mut Page, usize)| {
                let page = page.clone();
                move |value: usize, _: &mut Window, cx: &mut App| {
                    page.update(cx, |page, cx| {
                        update(page, value);
                        cx.notify();
                    })
                    .ok();
                }
            };
            let checked = set(|page, value| page.checked = value == 1);
            div()
                .flex()
                .flex_col()
                .items_start()
                .child(
                    SegmentedControl::new("segments", ["One", "Two", "Three"], self.segment)
                        .segment_width(100.)
                        .disabled(self.disabled)
                        .on_pick(set(|page, value| page.segment = value)),
                )
                .child(
                    div().h(px(30.)).child(
                        Checkbox::new("check", "Check", self.checked)
                            .disabled(self.disabled)
                            .on_change(move |on, window, cx| checked(on as usize, window, cx)),
                    ),
                )
                .child(div().h(px(30.)).child(radio_group(
                    "radios",
                    ["A", "B"],
                    self.picked,
                    set(|page, value| page.picked = value),
                )))
        }
    }

    #[gpui::test]
    fn clicks_pick_check_and_choose(cx: &mut TestAppContext) {
        let (page, cx) = cx.add_window_view(|_, _| Page {
            checked: false,
            picked: 0,
            segment: 0,
            disabled: false,
        });
        let state = |cx: &mut gpui::VisualTestContext| {
            page.read_with(cx, |page, _| (page.segment, page.checked, page.picked))
        };
        // The segments are 100 wide, after an inset of 2.
        cx.simulate_click(point(px(2. + 250.), px(10.)), Modifiers::default());
        assert_eq!(state(cx), (2, false, 0));
        // The checkbox is the next row, and checks then unchecks.
        cx.simulate_click(point(px(8.), px(24. + 15.)), Modifiers::default());
        assert_eq!(state(cx), (2, true, 0));
        cx.simulate_click(point(px(8.), px(24. + 15.)), Modifiers::default());
        assert_eq!(state(cx), (2, false, 0));
        // The second radio button, below the first.
        let second = px(96.);
        cx.simulate_click(point(px(8.), second), Modifiers::default());
        assert_eq!(state(cx), (2, false, 1));
    }

    #[gpui::test]
    fn arrows_move_a_segmented_controls_pick(cx: &mut TestAppContext) {
        let (page, cx) = cx.add_window_view(|_, _| Page {
            checked: false,
            picked: 0,
            segment: 1,
            disabled: false,
        });
        cx.update(|_, cx| crate::bind_focus_keys(cx));
        cx.simulate_keystrokes("tab");
        cx.simulate_keystrokes("right");
        assert_eq!(page.read_with(cx, |page, _| page.segment), 2);
        cx.simulate_keystrokes("right");
        assert_eq!(
            page.read_with(cx, |page, _| page.segment),
            2,
            "it stops at the end"
        );
        cx.simulate_keystrokes("left left");
        assert_eq!(page.read_with(cx, |page, _| page.segment), 0);
    }

    /// A button and a checkbox, counting presses.
    struct Keys {
        pressed: usize,
        checked: bool,
    }

    impl Render for Keys {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let page = cx.entity().downgrade();
            div()
                .child(
                    super::super::Button::new("button", "Press").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.pressed += 1;
                            cx.notify();
                        },
                    )),
                )
                .child(
                    Checkbox::new("check", "Check", self.checked).on_change(move |on, _, cx| {
                        page.update(cx, |page, cx| {
                            page.checked = on;
                            cx.notify();
                        })
                        .ok();
                    }),
                )
        }
    }

    /// Presses and lets go of `key`, as a keyboard does.
    fn press_key(cx: &mut gpui::VisualTestContext, key: &str) {
        cx.simulate_keystrokes(key);
        let keystroke = gpui::Keystroke::parse(key).unwrap();
        cx.update(|window, cx| {
            window.dispatch_event(
                gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
                cx,
            );
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn tab_reaches_controls_and_space_or_enter_presses_them(cx: &mut TestAppContext) {
        let (page, cx) = cx.add_window_view(|_, _| Keys {
            pressed: 0,
            checked: false,
        });
        cx.update(|_, cx| crate::bind_focus_keys(cx));
        let state = |cx: &mut gpui::VisualTestContext| {
            page.read_with(cx, |page, _| (page.pressed, page.checked))
        };
        // Nothing has focus, so Space does nothing.
        press_key(cx, "space");
        assert_eq!(state(cx), (0, false));
        press_key(cx, "tab");
        press_key(cx, "space");
        assert_eq!(state(cx), (1, false), "Tab reaches the button first");
        press_key(cx, "enter");
        assert_eq!(state(cx), (2, false));
        press_key(cx, "tab");
        press_key(cx, "space");
        assert_eq!(state(cx), (2, true), "then the checkbox");
        press_key(cx, "shift-tab");
        press_key(cx, "enter");
        assert_eq!(state(cx), (3, true), "Shift + Tab goes back to the button");
    }

    #[gpui::test]
    fn disabled_controls_ignore_clicks(cx: &mut TestAppContext) {
        let (page, cx) = cx.add_window_view(|_, _| Page {
            checked: false,
            picked: 0,
            segment: 0,
            disabled: true,
        });
        cx.simulate_click(point(px(2. + 250.), px(10.)), Modifiers::default());
        cx.simulate_click(point(px(8.), px(24. + 15.)), Modifiers::default());
        assert_eq!(
            page.read_with(cx, |page, _| (page.segment, page.checked)),
            (0, false)
        );
    }
}
