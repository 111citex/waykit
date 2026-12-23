//! A box to type text in, of one line or several.

use super::{ButtonSize, Surface};
use crate::theme::ActiveTheme as _;
use gpui::{
    App, Context, Entity, EntityInputHandler as _, EventEmitter, FocusHandle, Focusable, Hsla,
    IntoElement, KeyDownEvent, MotionDurationExt as _, Render, ScrollHandle, SharedString,
    Subscription, Window, div, ease_in_out, prelude::*, px, scrollbar,
};
use gpui_elements::editable_text::{
    EditableTextState, StringStorage, TextChanged, text_area, text_input,
};
use palette::IntoColor;
use std::time::Duration;

/// Which keys send what's typed in a [`TextArea`], as [`TextAreaEvent::Submitted`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Submit {
    /// No key does. Enter starts a new line in a text area.
    #[default]
    Never,
    /// Enter does, and Shift + Enter starts a new line, as in a chat.
    Enter,
    /// Ctrl + Enter does, and Enter starts a new line.
    CtrlEnter,
}

/// What a [`TextArea`] tells the view it's in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextAreaEvent {
    /// The text changed: typed, pasted, cut, deleted or set.
    Changed,
    /// The keys chosen with [`TextArea::submit`] were pressed, with this text.
    Submitted(SharedString),
    /// Tab, or Shift + Tab when `backwards`, was pressed and stayed in it, as
    /// [`TextArea::keep_tab_when`] asked, to accept a suggestion or indent, say.
    Tab {
        /// Whether Shift was held.
        backwards: bool,
    },
}

type KeepTab = std::rc::Rc<dyn Fn(&str) -> bool>;

/// A box to type text in: one line, or several that it grows to fit before it scrolls.
///
/// It's a view: make it with `cx.new(|cx| TextArea::new(cx))` and put the entity in the view
/// it's in. Listen to it with `cx.subscribe`, for a [`TextAreaEvent`].
pub struct TextArea {
    state: Entity<EditableTextState>,
    scroll: ScrollHandle,
    multiline: bool,
    placeholder: Option<SharedString>,
    max_lines: usize,
    submit: Submit,
    surface: Surface,
    size: ButtonSize,
    disabled: bool,
    keep_tab: Option<KeepTab>,
    types_tab: bool,
    _changed: Subscription,
}

impl TextArea {
    /// A text area, which starts a new line where the text doesn't fit and grows with it, up to
    /// 8 lines, then scrolls.
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self::make(true, cx)
    }

    /// A field of a single line, which scrolls sideways where the text doesn't fit. Enter
    /// sends what's typed.
    pub fn single_line(cx: &mut Context<Self>) -> Self {
        Self::make(false, cx).submit(Submit::Enter)
    }

    fn make(multiline: bool, cx: &mut Context<Self>) -> Self {
        let state = cx.new(|cx| EditableTextState::new(StringStorage::default(), cx));
        let changed = cx.subscribe(&state, |_, _, _: &TextChanged, cx| {
            cx.emit(TextAreaEvent::Changed);
            cx.notify();
        });
        Self {
            state,
            scroll: ScrollHandle::new(),
            multiline,
            placeholder: None,
            max_lines: 8,
            submit: Submit::Never,
            surface: Surface::default(),
            size: ButtonSize::default(),
            disabled: false,
            keep_tab: None,
            types_tab: false,
            _changed: changed,
        }
    }

    /// Sets the text shown while it's empty.
    pub fn placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = Some(placeholder.into());
        self
    }

    /// Sets how many lines a text area grows to before it scrolls. 8 unless told otherwise.
    pub fn max_lines(mut self, lines: usize) -> Self {
        self.max_lines = lines.max(1);
        self
    }

    /// Sets which keys send what's typed. See [`Submit`].
    pub fn submit(mut self, submit: Submit) -> Self {
        self.submit = submit;
        self
    }

    /// Sets whether it's solid or glass. Solid unless told otherwise.
    pub fn surface(mut self, surface: Surface) -> Self {
        self.surface = surface;
        self
    }

    /// Sets how big it is: the same sizes as buttons, so they line up.
    pub fn size(mut self, size: ButtonSize) -> Self {
        self.size = size;
        self
    }

    /// Sets whether it can't be typed in now. Its text can still be selected and copied.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Keeps Tab and Shift + Tab in it while `keep` says so, given the text, instead of
    /// moving to the next control. Then it tells the view, with [`TextAreaEvent::Tab`].
    ///
    /// ```ignore
    /// // Tab accepts a suggestion while there's one to accept.
    /// TextArea::new(cx).keep_tab_when(|text| text.starts_with('/'))
    /// ```
    pub fn keep_tab_when(mut self, keep: impl Fn(&str) -> bool + 'static) -> Self {
        self.keep_tab = Some(std::rc::Rc::new(keep));
        self
    }

    /// Sets whether Tab types a tab, as in a code editor, instead of moving to the next
    /// control. Shift + Tab still moves back.
    pub fn types_tab(mut self, types_tab: bool) -> Self {
        self.types_tab = types_tab;
        self
    }

    /// Tab or Shift + Tab was pressed in it: keeps it, or lets it move on.
    fn on_tab(&mut self, backwards: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        let keep = self
            .keep_tab
            .as_ref()
            .is_some_and(|keep| keep(self.state.read(cx).as_str()));
        if keep {
            cx.stop_propagation();
            cx.emit(TextAreaEvent::Tab { backwards });
        } else if self.types_tab && !backwards {
            cx.stop_propagation();
            self.state.update(cx, |state, cx| {
                state.replace_text_in_range(None, "\t", window, cx)
            });
        }
    }

    /// Sets whether it can't be typed in now, once it's made.
    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        self.disabled = disabled;
        cx.notify();
    }

    /// The text.
    pub fn text(&self, cx: &App) -> String {
        self.state.read(cx).as_str().to_string()
    }

    /// Whether there's no text.
    pub fn is_empty(&self, cx: &App) -> bool {
        self.state.read(cx).as_str().is_empty()
    }

    /// Replaces the text, with the caret at its end. It can be undone, as typing can.
    pub fn set_text(&self, text: &str, cx: &mut App) {
        self.state.update(cx, |state, cx| state.emplace(text, cx));
    }

    /// Selects the text from byte `start` to byte `end`, with the caret at `end`.
    pub fn select_range(&self, start: usize, end: usize, cx: &mut App) {
        self.state.update(cx, |state, cx| {
            state.move_to(start, cx);
            state.select_to(end, cx);
        });
    }

    /// The selected text's place, in bytes: empty, at the caret, if none is.
    pub fn selection(&self, window: &mut Window, cx: &mut App) -> std::ops::Range<usize> {
        self.state.update(cx, |state, cx| {
            let range = state.selected_text_range(true, window, cx).map_or(0..0, |selection| selection.range);
            let bytes = |utf16: usize| {
                let mut left = utf16;
                let text = state.as_str();
                text.char_indices()
                    .find(|(_, letter)| {
                        let here = left == 0;
                        left = left.saturating_sub(letter.len_utf16());
                        here
                    })
                    .map_or(text.len(), |(at, _)| at)
            };
            bytes(range.start.min(range.end))..bytes(range.start.max(range.end))
        })
    }

    /// Empties it.
    pub fn clear(&self, cx: &mut App) {
        self.set_text("", cx);
    }

    /// Puts the keyboard's focus in it.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        let focus = self.focus_handle(cx);
        window.focus(&focus, cx);
    }

    /// Enter, which the text box would take as a new line.
    fn on_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.submit == Submit::Enter {
            self.send(window, cx);
        }
    }

    /// Shift + Enter: a new line in a text area, where Enter may send.
    fn on_new_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.multiline && !self.disabled {
            cx.stop_propagation();
            self.state.update(cx, |state, cx| {
                state.replace_text_in_range(None, "\n", window, cx)
            });
        }
    }

    /// Ctrl + Enter, which no binding takes.
    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = &event.keystroke.modifiers;
        if event.keystroke.key == "enter"
            && self.submit == Submit::CtrlEnter
            && keys.control
            && !keys.shift
            && !keys.alt
        {
            self.send(window, cx);
        }
    }

    /// Sends what's typed, unless a character is still being composed.
    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        // Enter while a character is still being composed finishes it, rather than sending.
        let composing = self
            .state
            .update(cx, |state, cx| state.marked_text_range(window, cx))
            .is_some();
        if composing {
            return;
        }
        cx.stop_propagation();
        let text = self.text(cx);
        cx.emit(TextAreaEvent::Submitted(text.into()));
    }
}

impl Focusable for TextArea {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.state.read(cx).focus_handle(cx)
    }
}

impl EventEmitter<TextAreaEvent> for TextArea {}

impl Render for TextArea {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (height, padding, text_size, line_height) = self.size.metrics();
        let focused = self.focus_handle(cx).is_focused(window);
        let vertical = (height - line_height) / 2.;
        let border = if focused {
            let mut accent = theme.accent;
            accent.alpha *= 0.55;
            accent
        } else {
            theme.separator
        };
        let field = if self.multiline {
            text_area("text")
                .whitespace_normal()
                .max_h(px(line_height * self.max_lines as f32))
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .smooth_scroll()
        } else {
            text_input("text").whitespace_nowrap().overflow_x_scroll()
        }
        .state(self.state.downgrade())
        .when_some(self.placeholder.clone(), |field, placeholder| {
            field.placeholder(placeholder)
        })
        .placeholder_color(theme.tertiary_label)
        .caret_color(IntoColor::<Hsla>::into_color(theme.accent))
        .selection_color(IntoColor::<Hsla>::into_color(theme.selection))
        .caret_blink_interval_500ms()
        .accepts_input(!self.disabled)
        .w_full()
        .text_size(px(text_size))
        .line_height(px(line_height))
        .text_color(theme.label);

        // Tab skips it while it's disabled.
        let tab_stop = !self.disabled;
        if self.focus_handle(cx).tab_stop != tab_stop {
            let state = self.state.clone();
            window.defer(cx, move |_, cx| {
                state.update(cx, |state, cx| {
                    state.set_tab_stop(tab_stop);
                    cx.notify();
                })
            });
        }

        let scroll = self.scroll.clone();
        let glass = self.surface == Surface::Glass;
        div()
            .id("text-area")
            .relative()
            .flex()
            .items_center()
            .w_full()
            .min_h(px(height))
            .px(px(padding))
            .py(px(vertical))
            .rounded(px(height / 2.))
            .rounded_smoothing(1.)
            .bg(if glass { theme.glass } else { theme.raised })
            .when(glass, |this| this.backdrop_blur(px(20.)))
            .border_1()
            .border_color(border)
            .transitions(|transitions| {
                transitions.border_color(Duration::from_millis(220).with_easing(ease_in_out))
            })
            .when(self.disabled, |this| this.opacity(0.4))
            .capture_key_down(cx.listener(Self::on_key_down))
            .capture_action(cx.listener(
                |this, _: &gpui_elements::editable_text::actions::Enter, window, cx| {
                    this.on_enter(window, cx)
                },
            ))
            .capture_action(
                cx.listener(|this, _: &crate::NewLine, window, cx| this.on_new_line(window, cx)),
            )
            .capture_action(
                cx.listener(|this, _: &crate::FocusNext, window, cx| {
                    this.on_tab(false, window, cx)
                }),
            )
            .capture_action(cx.listener(|this, _: &crate::FocusPrevious, window, cx| {
                this.on_tab(true, window, cx)
            }))
            .child(field)
            .when(self.multiline, |this| {
                this
                    // Scrolling the text doesn't scroll what's around it, while it can scroll.
                    .on_scroll_wheel(move |_, _, cx| {
                        if scroll.max_offset().y > px(0.5) {
                            cx.stop_propagation();
                        }
                    })
                    .child(
                        div()
                            .absolute()
                            .top(px(vertical))
                            .bottom(px(vertical))
                            .right(px(2.))
                            .child(
                                scrollbar("text-area-bar", &self.scroll)
                                    .colors(theme.scroll_thumb, theme.scroll_thumb_active),
                            ),
                    )
            })
    }
}

#[cfg(all(test, feature = "test-support"))]
mod tests {
    use super::*;
    use crate::components::Button;
    use gpui::{TestAppContext, VisualTestContext};

    /// Two text boxes and a button after them.
    struct Page {
        first: Entity<TextArea>,
        second: Entity<TextArea>,
        tabs: Vec<bool>,
        sent: Vec<String>,
        _events: Subscription,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .child(self.first.clone())
                .child(self.second.clone())
                .child(Button::new("after", "After"))
        }
    }

    fn open(
        cx: &mut TestAppContext,
        first: impl FnOnce(TextArea) -> TextArea + 'static,
        second: impl FnOnce(TextArea) -> TextArea + 'static,
    ) -> (Entity<Page>, &mut VisualTestContext) {
        cx.update(|cx| {
            crate::bind_text_keys(cx);
            crate::bind_focus_keys(cx);
        });
        cx.add_window_view(|_, cx| {
            let first = cx.new(|cx| first(TextArea::new(cx)));
            let second = cx.new(|cx| second(TextArea::new(cx)));
            let events = cx.subscribe(&first, |page: &mut Page, _, event, _| match event {
                TextAreaEvent::Tab { backwards } => page.tabs.push(*backwards),
                TextAreaEvent::Submitted(text) => page.sent.push(text.to_string()),
                TextAreaEvent::Changed => {}
            });
            Page {
                first,
                second,
                tabs: Vec::new(),
                sent: Vec::new(),
                _events: events,
            }
        })
    }

    fn focused(page: &Entity<Page>, cx: &mut VisualTestContext) -> &'static str {
        cx.update(|window, cx| {
            let page = page.read(cx);
            if page.first.focus_handle(cx).is_focused(window) {
                "first"
            } else if page.second.focus_handle(cx).is_focused(window) {
                "second"
            } else if window.focused(cx).is_some() {
                "something else"
            } else {
                "nothing"
            }
        })
    }

    fn text(area: &Entity<TextArea>, cx: &mut VisualTestContext) -> String {
        cx.update(|_, cx| area.read(cx).text(cx))
    }

    #[gpui::test]
    fn the_selection_is_what_was_selected(cx: &mut TestAppContext) {
        let (page, cx) = open(cx, |field| field, |field| field);
        let field = page.read_with(cx, |page, _| page.first.clone());
        // Letters of one to four bytes, and one that's two in UTF-16.
        let text = "a\u{e9}\u{645}\u{1f427}b";
        cx.update(|_, cx| field.update(cx, |field, cx| field.set_text(text, cx)));
        let places: Vec<_> = text.char_indices().map(|(at, _)| at).chain([text.len()]).collect();
        for &from in &places {
            for &to in &places {
                let selected = cx.update(|window, cx| {
                    field.update(cx, |field, cx| {
                        field.select_range(from, to, cx);
                        field.selection(window, cx)
                    })
                });
                // Also when it was selected backwards.
                assert_eq!(selected, from.min(to)..from.max(to), "from {from} to {to}");
            }
        }
    }

    #[gpui::test]
    fn tab_moves_out_of_text_boxes(cx: &mut TestAppContext) {
        let (page, cx) = open(cx, |area| area, |area| area);
        cx.simulate_keystrokes("tab");
        assert_eq!(focused(&page, cx), "first");
        cx.simulate_keystrokes("a tab");
        assert_eq!(focused(&page, cx), "second");
        cx.simulate_keystrokes("tab");
        assert_eq!(focused(&page, cx), "something else", "the button after");
        cx.simulate_keystrokes("shift-tab shift-tab");
        assert_eq!(focused(&page, cx), "first");
        let first = page.read_with(cx, |page, _| page.first.clone());
        assert_eq!(text(&first, cx), "a", "Tab typed nothing");
    }

    #[gpui::test]
    fn keep_tab_when_keeps_tab_while_it_says_so(cx: &mut TestAppContext) {
        let (page, cx) = open(
            cx,
            |area| area.keep_tab_when(|text| text == "/"),
            |area| area,
        );
        cx.simulate_keystrokes("tab / tab shift-tab");
        assert_eq!(focused(&page, cx), "first");
        assert_eq!(
            page.read_with(cx, |page, _| page.tabs.clone()),
            [false, true]
        );
        cx.simulate_keystrokes("x tab");
        assert_eq!(
            focused(&page, cx),
            "second",
            "it lets Tab go once it says no"
        );
    }

    #[gpui::test]
    fn types_tab_types_a_tab(cx: &mut TestAppContext) {
        let (page, cx) = open(cx, |area| area.types_tab(true), |area| area);
        cx.simulate_keystrokes("tab a tab b");
        assert_eq!(focused(&page, cx), "first");
        let first = page.read_with(cx, |page, _| page.first.clone());
        assert_eq!(text(&first, cx), "a\tb");
        cx.simulate_keystrokes("shift-tab");
        assert_ne!(focused(&page, cx), "first", "Shift + Tab still leaves");
    }

    #[gpui::test]
    fn enter_sends_and_shift_enter_starts_a_line(cx: &mut TestAppContext) {
        let (page, cx) = open(cx, |area| area.submit(Submit::Enter), |area| area);
        cx.simulate_keystrokes("tab a shift-enter b enter");
        let first = page.read_with(cx, |page, _| page.first.clone());
        assert_eq!(page.read_with(cx, |page, _| page.sent.clone()), ["a\nb"]);
        assert_eq!(
            text(&first, cx),
            "a\nb",
            "sending leaves the text to the app"
        );
    }

    #[gpui::test]
    fn ctrl_enter_sends_where_enter_starts_a_line(cx: &mut TestAppContext) {
        let (page, cx) = open(cx, |area| area.submit(Submit::CtrlEnter), |area| area);
        cx.simulate_keystrokes("tab a enter b ctrl-enter");
        assert_eq!(page.read_with(cx, |page, _| page.sent.clone()), ["a\nb"]);
    }

    #[gpui::test]
    fn tab_skips_a_disabled_text_box(cx: &mut TestAppContext) {
        let (page, cx) = open(cx, |area| area.disabled(true), |area| area);
        cx.run_until_parked();
        cx.simulate_keystrokes("tab");
        assert_eq!(focused(&page, cx), "second");
    }
}
