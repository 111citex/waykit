//! Buttons: every style and size, with icons or only an icon, glass and disabled ones, and menus
//! that line up with the edge of their button on the side with more room. Press Tab to move
//! between them, and Space or Enter to press one.

use waykit::{
    ActiveTheme as _, App, Bounds, ClickEvent, Context, IntoElement, Render, SharedString, Window,
    WindowBounds, WindowOptions, application,
    components::{
        Button, ButtonSize, ButtonStyle, Menu, MenuAlign, MenuItem, MenuPlacement, Surface,
    },
    div,
    prelude::*,
    px, size, theme_window,
};

/// Icons drawn for this example, filled with the label's color.
macro_rules! icon {
    ($name:ident, $body:literal) => {
        const $name: &[u8] = concat!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="#000">"##,
            $body,
            "</svg>"
        )
        .as_bytes();
    };
}

icon!(
    PLUS,
    r#"<rect x="10.8" y="4" width="2.4" height="16" rx="1.2"/><rect x="4" y="10.8" width="16" height="2.4" rx="1.2"/>"#
);
icon!(
    BIN,
    r#"<rect x="4" y="5" width="16" height="2.2" rx="1.1"/><rect x="9.5" y="3" width="5" height="2.6" rx="1"/><path d="M6.2 8.6h11.6l-.9 10.6a1.8 1.8 0 0 1-1.8 1.6H8.9a1.8 1.8 0 0 1-1.8-1.6z"/>"#
);
icon!(
    MORE,
    r#"<circle cx="5.5" cy="12" r="2"/><circle cx="12" cy="12" r="2"/><circle cx="18.5" cy="12" r="2"/>"#
);

/// Which menu is open.
#[derive(Clone, Copy, PartialEq)]
enum Open {
    Left,
    Right,
}

struct Buttons {
    pressed: SharedString,
    open: Option<Open>,
}

impl Buttons {
    fn press(&mut self, what: &str, cx: &mut Context<Self>) {
        self.pressed = format!("Pressed: {what}").into();
        cx.notify();
    }

    fn menu(&self, open: Open, cx: &mut Context<Self>) -> Menu {
        let this = cx.entity().downgrade();
        let close = {
            let this = this.clone();
            move |_: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| {
                    this.open = None;
                    cx.notify();
                })
                .ok();
            }
        };
        let pick = move |name: &'static str| {
            let this = this.clone();
            MenuItem::new(name, move |_, cx| {
                this.update(cx, |this, cx| {
                    this.open = None;
                    this.press(name, cx);
                })
                .ok();
            })
        };
        Menu::new(match open {
            Open::Left => "left-menu",
            Open::Right => "right-menu",
        })
        .placement(MenuPlacement::Below)
        .align(match open {
            Open::Left => MenuAlign::Start,
            Open::Right => MenuAlign::End,
        })
        .items([pick("Rename"), pick("Duplicate"), pick("Move to Trash")])
        .on_dismiss(close)
    }

    fn menu_button(&self, open: Open, cx: &mut Context<Self>) -> impl IntoElement {
        let id = match open {
            Open::Left => "left",
            Open::Right => "right",
        };
        div()
            .relative()
            .child(Button::icon_only(id, MORE, "More").on_click(cx.listener(
                move |this, _, _, cx| {
                    this.open = if this.open == Some(open) {
                        None
                    } else {
                        Some(open)
                    };
                    cx.notify();
                },
            )))
            .when(self.open == Some(open), |this| {
                this.child(self.menu(open, cx))
            })
    }
}

impl Render for Buttons {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        theme_window(window, cx);
        let theme = cx.theme();
        let heading = |text: &'static str| {
            div()
                .text_size(px(11.))
                .text_color(theme.secondary_label)
                .child(text)
        };
        let row = || div().flex().items_center().gap_2().flex_wrap();
        let page = cx.entity().downgrade();
        let press = move |what: &'static str| {
            let page = page.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                page.update(cx, |page, cx| page.press(what, cx)).ok();
            }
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
                    .flex()
                    .justify_between()
                    .child(self.menu_button(Open::Left, cx))
                    .child(div().text_color(theme.secondary_label).child(
                        "Menus line up with the edge of their button on the side with more room",
                    ))
                    .child(self.menu_button(Open::Right, cx)),
            )
            .child(heading("STYLES"))
            .child(
                row()
                    .child(Button::new("standard", "Standard").on_click(press("Standard")))
                    .child(
                        Button::new("prominent", "Prominent")
                            .style(ButtonStyle::Prominent)
                            .on_click(press("Prominent")),
                    )
                    .child(
                        Button::new("destructive", "Delete")
                            .style(ButtonStyle::Destructive)
                            .on_click(press("Delete")),
                    )
                    .child(
                        Button::new("plain", "Plain")
                            .style(ButtonStyle::Plain)
                            .on_click(press("Plain")),
                    )
                    .child(
                        Button::new("glass", "Glass")
                            .surface(Surface::Glass)
                            .on_click(press("Glass")),
                    )
                    .child(Button::new("disabled", "Disabled").disabled(true)),
            )
            .child(heading("ICONS"))
            .child(
                row()
                    .child(
                        Button::new("new", "New")
                            .icon(PLUS)
                            .style(ButtonStyle::Prominent)
                            .on_click(press("New")),
                    )
                    .child(
                        Button::new("bin", "Move to Trash")
                            .icon(BIN)
                            .on_click(press("Move to Trash")),
                    )
                    .child(Button::icon_only("add", PLUS, "Add").on_click(press("Add")))
                    .child(
                        Button::icon_only("add-plain", PLUS, "Add")
                            .style(ButtonStyle::Plain)
                            .on_click(press("Add, plain")),
                    ),
            )
            .child(heading("SIZES"))
            .child(row().children(ButtonSize::ALL.into_iter().map(|size| {
                let label: &'static str = match size {
                    ButtonSize::Mini => "Mini",
                    ButtonSize::Small => "Small",
                    ButtonSize::Regular => "Regular",
                    ButtonSize::Large => "Large",
                    ButtonSize::ExtraLarge => "Extra Large",
                };
                Button::new(label, label)
                    .size(size)
                    .icon(PLUS)
                    .on_click(press(label))
            })))
            .child(
                div()
                    .text_color(theme.secondary_label)
                    .child(self.pressed.clone()),
            )
    }
}

fn main() {
    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(760.), px(420.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|_| Buttons {
                    pressed: "Nothing pressed yet. Tab moves between buttons".into(),
                    open: None,
                })
            },
        )
        .expect("a window could not be opened");
    });
}
