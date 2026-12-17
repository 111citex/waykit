//! Boxes to type in. A chat's message box that grows as you type and sends with Enter (Shift +
//! Enter starts a new line), single-line fields in every size, glass and disabled ones, and a
//! note that sends with Ctrl + Enter.

use waykit::{
    ActiveTheme as _, App, Bounds, Context, Entity, IntoElement, Render, SharedString, Window,
    WindowBounds, WindowOptions, application,
    components::{ButtonSize, Submit, Surface, TextArea, TextAreaEvent},
    div,
    prelude::*,
    px, size, theme_window,
};

struct Texts {
    message: Entity<TextArea>,
    fields: Vec<Entity<TextArea>>,
    glass: Entity<TextArea>,
    disabled: Entity<TextArea>,
    note: Entity<TextArea>,
    sent: Vec<SharedString>,
    note_sent: SharedString,
}

impl Texts {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let message = cx.new(|cx| {
            TextArea::new(cx)
                .placeholder("Message")
                .submit(Submit::Enter)
                .max_lines(6)
        });
        cx.subscribe(&message, |this, message, event: &TextAreaEvent, cx| {
            if let TextAreaEvent::Submitted(text) = event
                && !text.trim().is_empty()
            {
                this.sent.push(text.clone());
                message.update(cx, |message, cx| message.clear(cx));
                cx.notify();
            }
        })
        .detach();
        message.update(cx, |message, cx| message.focus(window, cx));

        let fields = ButtonSize::ALL
            .into_iter()
            .map(|size| {
                cx.new(|cx| {
                    TextArea::single_line(cx)
                        .size(size)
                        .placeholder(format!("{size:?}"))
                })
            })
            .collect();
        let glass = cx.new(|cx| {
            TextArea::single_line(cx)
                .surface(Surface::Glass)
                .placeholder("Glass")
        });
        let disabled = cx.new(|cx| {
            let field = TextArea::single_line(cx).disabled(true);
            field.set_text("Disabled: can be selected and copied", cx);
            field
        });
        let note = cx.new(|cx| {
            TextArea::new(cx)
                .placeholder("A note. Ctrl + Enter saves it, Enter starts a new line")
                .submit(Submit::CtrlEnter)
                .max_lines(4)
        });
        cx.subscribe(&note, |this, _, event: &TextAreaEvent, cx| {
            if let TextAreaEvent::Submitted(text) = event {
                this.note_sent = format!("Saved {} characters", text.chars().count()).into();
                cx.notify();
            }
        })
        .detach();

        Self {
            message,
            fields,
            glass,
            disabled,
            note,
            sent: Vec::new(),
            note_sent: "Nothing saved yet".into(),
        }
    }
}

impl Render for Texts {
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
            .child(heading("FIELDS, IN EVERY SIZE"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .children(self.fields.iter().cloned()),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(div().flex_1().child(self.glass.clone()))
                    .child(div().flex_1().child(self.disabled.clone())),
            )
            .child(heading("A NOTE"))
            .child(self.note.clone())
            .child(
                div()
                    .text_color(theme.secondary_label)
                    .child(self.note_sent.clone()),
            )
            .child(heading("A CHAT"))
            .child(
                div()
                    .id("sent")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .overflow_y_scroll()
                    .smooth_scroll()
                    .children(self.sent.iter().map(|text| {
                        div()
                            .px_3()
                            .py_2()
                            .rounded(px(14.))
                            .rounded_smoothing(1.)
                            .bg(theme.raised)
                            .text_selectable(true)
                            .child(text.clone())
                    })),
            )
            .child(self.message.clone())
    }
}

fn main() {
    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(720.), px(640.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| Texts::new(window, cx)),
        )
        .expect("a window could not be opened");
    });
}
