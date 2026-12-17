//! A box to type text in, of one line or several.

use super::{ButtonSize, Surface};
use crate::theme::ActiveTheme as _;
use gpui::{
    App, Context, Entity, EntityInputHandler as _, EventEmitter, FocusHandle, Focusable, Hsla,
    IntoElement, KeyDownEvent, MotionDurationExt as _, Render, ScrollHandle, SharedString,
    Subscription, Window, div, ease_in_out, prelude::*, px, scrollbar,
};
use palette::IntoColor;
use gpui_elements::editable_text::{
    EditableTextState, StringStorage, TextChanged, text_area, text_input,
};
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
}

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

    /// Empties it.
    pub fn clear(&self, cx: &mut App) {
        self.set_text("", cx);
    }

    /// Puts the keyboard's focus in it.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        let focus = self.focus_handle(cx);
        window.focus(&focus, cx);
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key != "enter" || self.disabled {
            return;
        }
        let keys = &event.keystroke.modifiers;
        let sends = match self.submit {
            Submit::Never => false,
            Submit::Enter => !keys.shift && !keys.control && !keys.alt && !keys.platform,
            Submit::CtrlEnter => keys.control && !keys.shift && !keys.alt,
        };
        if !sends {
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
