//! A dropdown menu: a small glass panel with a list of choices, opened from a button.

use super::Surface;
use crate::theme::ActiveTheme as _;
use gpui::{
    Anchor, App, ElementId, FocusHandle, FontWeight, IntoElement, KeyDownEvent, RenderOnce, Rgba,
    SharedString, Window, anchored, deferred, div, point, prelude::*, px, rgba, svg,
};
use std::{
    rc::Rc,
    time::{Duration, Instant},
};

/// How long a menu takes to appear.
const APPEAR: Duration = Duration::from_millis(180);

const CHECK: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M5 12.5l4.5 4.5L19 7.5" fill="none" stroke="#000" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

type Action = Rc<dyn Fn(&mut Window, &mut App)>;

/// Where the keyboard is in an open menu, kept while it's open.
struct MenuFocus {
    /// The menu's own focus, which it takes when it opens, before a choice is highlighted.
    panel: FocusHandle,
    /// One for each choice: the highlighted one has the focus.
    items: Vec<FocusHandle>,
    /// What had the focus before the menu opened, to give it back.
    before: Option<FocusHandle>,
    /// Whether the menu has taken the focus yet.
    took_focus: bool,
}

/// Highlights the choice `by` away from the highlighted one, going round, or the first or last
/// when none is.
fn step(keys: &gpui::Entity<MenuFocus>, by: isize, window: &mut Window, cx: &mut App) {
    let items = keys.read(cx).items.clone();
    let count = items.len() as isize;
    if count == 0 {
        return;
    }
    let to = match items.iter().position(|item| item.is_focused(window)) {
        Some(now) => (now as isize + by).rem_euclid(count),
        None if by > 0 => 0,
        None => count - 1,
    };
    window.focus(&items[to as usize], cx);
}

/// Gives the focus back to what had it before the menu opened.
fn give_back(keys: &gpui::Entity<MenuFocus>, window: &mut Window, cx: &mut App) {
    if let Some(before) = keys.read(cx).before.clone() {
        window.focus(&before, cx);
    }
}

/// One choice in a [`Menu`].
pub struct MenuItem {
    label: SharedString,
    checked: bool,
    icon: Option<MenuIcon>,
    on_select: Action,
}

/// A menu item's icon: an SVG drawn in the text's color, or a picture (an app's icon).
enum MenuIcon {
    Glyph(&'static [u8]),
    Picture(std::path::PathBuf),
}

impl MenuItem {
    /// A choice that does `on_select` when it's picked.
    pub fn new(
        label: impl Into<SharedString>,
        on_select: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            checked: false,
            icon: None,
            on_select: Rc::new(on_select),
        }
    }

    /// An icon before the label: an SVG's bytes, drawn in the label's color.
    pub fn icon(mut self, svg: &'static [u8]) -> Self {
        self.icon = Some(MenuIcon::Glyph(svg));
        self
    }

    /// A picture before the label, from a file: an app's icon, say.
    pub fn icon_image(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        self.icon = Some(MenuIcon::Picture(path.into()));
        self
    }

    /// Shows a check mark, for the choice that's picked now.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }
}

/// Where a [`Menu`] opens, next to what it's put in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MenuPlacement {
    /// Above.
    #[default]
    Above,
    /// Below.
    Below,
}

/// Which edge of what it's put in a [`Menu`] lines up with, as Apple's do: the edge on the side
/// with more room, so a menu from a button at the left lines up with its left edge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MenuAlign {
    /// The left edge, for what's at the left.
    Start,
    /// The right edge, for what's at the right.
    #[default]
    End,
}

/// How a [`Menu`] looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MenuLook {
    /// The app's theme.
    #[default]
    Theme,
    /// Dark glass whatever the theme, for over videos and pictures.
    Dark,
}

/// A dropdown menu. Put it in the button that opens it, while it's open; the button should be
/// `.relative()`. It's drawn over everything and never cut by round corners around it.
///
/// The app keeps whether it's open: close it in [`Menu::on_dismiss`] and after a choice.
#[derive(IntoElement)]
pub struct Menu {
    id: ElementId,
    title: Option<SharedString>,
    items: Vec<MenuItem>,
    placement: MenuPlacement,
    align: MenuAlign,
    look: MenuLook,
    surface: Surface,
    opened_at: Option<Instant>,
    on_dismiss: Option<Action>,
    max_height: Option<f32>,
}

impl Menu {
    /// An empty menu.
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            title: None,
            items: Vec::new(),
            placement: MenuPlacement::default(),
            align: MenuAlign::default(),
            look: MenuLook::default(),
            surface: Surface::Glass,
            opened_at: None,
            on_dismiss: None,
            max_height: None,
        }
    }

    /// A heading over the choices.
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Adds a choice.
    pub fn item(mut self, item: MenuItem) -> Self {
        self.items.push(item);
        self
    }

    /// Adds choices.
    pub fn items(mut self, items: impl IntoIterator<Item = MenuItem>) -> Self {
        self.items.extend(items);
        self
    }

    /// Where it opens.
    pub fn placement(mut self, placement: MenuPlacement) -> Self {
        self.placement = placement;
        self
    }

    /// Which edge it lines up with. The right one unless told otherwise.
    pub fn align(mut self, align: MenuAlign) -> Self {
        self.align = align;
        self
    }

    /// How it looks.
    pub fn look(mut self, look: MenuLook) -> Self {
        self.look = look;
        self
    }

    /// Whether it's glass or solid. Glass unless told otherwise.
    pub fn surface(mut self, surface: Surface) -> Self {
        self.surface = surface;
        self
    }

    /// When it opened, so it fades in and slides a little from the button.
    pub fn opened_at(mut self, opened_at: Instant) -> Self {
        self.opened_at = Some(opened_at);
        self
    }

    /// Called when people click outside it.
    /// How tall it may be: past that, its items scroll, smoothly, with a scroll bar shown
    /// while the pointer is over them.
    pub fn max_height(mut self, height: f32) -> Self {
        self.max_height = Some(height);
        self
    }

    pub fn on_dismiss(mut self, on_dismiss: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(on_dismiss));
        self
    }
}

/// Colors: the panel, its edge, the title, the text, the check mark, a choice under the
/// pointer, and the text on it.
struct Colors {
    panel: Rgba,
    edge: Rgba,
    title: Rgba,
    text: Rgba,
    check: Rgba,
    hover: Rgba,
    hover_text: Rgba,
}

impl RenderOnce for Menu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let glass = self.surface == Surface::Glass;
        let colors = match self.look {
            MenuLook::Dark => Colors {
                panel: if glass {
                    rgba(0x1f1f1f9e)
                } else {
                    rgba(0x2c2c2eff)
                },
                edge: rgba(0xffffff1a),
                title: rgba(0xffffff99),
                text: rgba(0xfffffff0),
                check: rgba(0xfffffff0),
                hover: rgba(0xffffff29),
                hover_text: rgba(0xffffffff),
            },
            MenuLook::Theme => {
                let theme = cx.theme();
                Colors {
                    panel: if glass { theme.glass } else { theme.raised },
                    edge: theme.separator,
                    title: theme.secondary_label,
                    text: theme.label,
                    check: theme.label,
                    hover: theme.accent,
                    hover_text: theme.on_accent,
                }
            }
        };

        // Fades in while sliding a few pixels away from the button.
        let shown = self.opened_at.map_or(1., |opened| {
            (opened.elapsed().as_secs_f32() / APPEAR.as_secs_f32()).min(1.)
        });
        if shown < 1. {
            window.request_animation_frame();
        }
        let eased = 1. - (1. - shown).powi(3);
        let slide = (1. - eased) * 6.;
        let (anchor, gap) = match (self.placement, self.align) {
            (MenuPlacement::Above, MenuAlign::End) => (Anchor::BottomRight, -(8. + slide)),
            (MenuPlacement::Above, MenuAlign::Start) => (Anchor::BottomLeft, -(8. + slide)),
            (MenuPlacement::Below, MenuAlign::End) => (Anchor::TopRight, 8. + slide),
            (MenuPlacement::Below, MenuAlign::Start) => (Anchor::TopLeft, 8. + slide),
        };

        // The keyboard moves through the choices: see the key handler below.
        let count = self.items.len();
        let keys = window.use_keyed_state(
            (self.id.clone(), SharedString::from(format!("keys-{count}"))),
            cx,
            move |_, cx| MenuFocus {
                panel: cx.focus_handle(),
                items: (0..count).map(|_| cx.focus_handle()).collect(),
                before: None,
                took_focus: false,
            },
        );
        if !keys.read(cx).took_focus {
            // Takes the focus as it opens, keeping what had it.
            let keys = keys.clone();
            window.defer(cx, move |window, cx| {
                let before = window.focused(cx);
                let panel = keys.update(cx, |keys, _| {
                    keys.took_focus = true;
                    keys.before = before;
                    keys.panel.clone()
                });
                window.focus(&panel, cx);
            });
        }
        let (panel_focus, item_focus) = {
            let keys = keys.read(cx);
            (keys.panel.clone(), keys.items.clone())
        };
        let any_checked = self.items.iter().any(|item| item.checked);

        let on_dismiss = self.on_dismiss.clone();
        let on_escape = self.on_dismiss.clone();
        let keys_for_keys = keys.clone();
        // Where the items are scrolled to, kept while the menu's open.
        let scroll_name: SharedString = format!("menu-{:?}", self.id).into();
        let scroll = window
            .use_keyed_state(ElementId::Name(scroll_name.clone()), cx, |_, _| gpui::ScrollHandle::new())
            .read(cx)
            .clone();
        let max_height = self.max_height;
        let panel = div()
            .id(self.id)
            .role(gpui::Role::Menu)
            .when_some(self.title.clone(), |panel, title| panel.aria_label(title))
            .track_focus(&panel_focus)
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                let items = keys_for_keys.read(cx).items.clone();
                let to = match event.keystroke.key.as_str() {
                    "down" => {
                        cx.stop_propagation();
                        return step(&keys_for_keys, 1, window, cx);
                    }
                    "up" => {
                        cx.stop_propagation();
                        return step(&keys_for_keys, -1, window, cx);
                    }
                    "home" => 0,
                    "end" => items.len().saturating_sub(1),
                    "escape" => {
                        cx.stop_propagation();
                        give_back(&keys_for_keys, window, cx);
                        if let Some(on_escape) = &on_escape {
                            on_escape(window, cx);
                        }
                        return;
                    }
                    _ => return,
                };
                cx.stop_propagation();
                if let Some(item) = items.get(to) {
                    window.focus(item, cx);
                }
            })
            // Tab and Shift + Tab move through the menu, and don't leave it.
            .on_action({
                let keys = keys.clone();
                move |_: &crate::FocusNext, window, cx| step(&keys, 1, window, cx)
            })
            .on_action({
                let keys = keys.clone();
                move |_: &crate::FocusPrevious, window, cx| step(&keys, -1, window, cx)
            })
            .flex()
            .flex_col()
            .min_w(px(196.))
            .p(px(5.))
            .rounded(px(14.))
            .rounded_smoothing(1.)
            .bg(colors.panel)
            .when(glass, |panel| panel.backdrop_blur(px(30.)))
            .border_1()
            .border_color(colors.edge)
            .shadow_lg()
            .opacity(eased)
            .occlude()
            .text_size(px(13.))
            .line_height(px(16.))
            .on_mouse_down_out(move |_, window, cx| {
                if let Some(on_dismiss) = &on_dismiss {
                    on_dismiss(window, cx);
                }
            })
            .when_some(self.title, |panel, title| {
                panel.child(
                    div()
                        .px(px(9.))
                        .pt(px(5.))
                        .pb(px(6.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(colors.title)
                        .child(title),
                )
            })
            ;
        let items: Vec<gpui::AnyElement> = self.items.into_iter().enumerate().map(|(index, item)| {
                let hover = (colors.hover, colors.hover_text);
                let on_select = item.on_select.clone();
                let focus = item_focus[index].clone();
                let hovered_focus = focus.clone();
                let keys = keys.clone();
                div()
                    .id(index)
                    .role(if any_checked {
                        gpui::Role::MenuItemRadio
                    } else {
                        gpui::Role::MenuItem
                    })
                    .aria_label(item.label.clone())
                    .when(any_checked, |this| {
                        this.aria_toggled(gpui::Toggled::from(item.checked))
                    })
                    .aria_position_in_set(index + 1)
                    .aria_size_of_set(count)
                    .track_focus(&focus)
                    // The highlighted choice looks as the one under the pointer does.
                    .focus_style(move |style| style.bg(hover.0).text_color(hover.1))
                    // The pointer moves the highlight, so keys go on from where it is.
                    .on_hover(move |hovered, window, cx| {
                        if *hovered {
                            window.focus(&hovered_focus, cx);
                        }
                    })
                    .group("menu-item")
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .h(px(28.))
                    .pl(px(5.))
                    .pr(px(12.))
                    .rounded(px(8.))
                    .rounded_smoothing(1.)
                    .text_color(colors.text)
                    .hover_style(move |style| style.bg(hover.0).text_color(hover.1))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .size(px(18.))
                            .when(item.checked, |mark| {
                                mark.child(
                                    svg()
                                        .data(CHECK)
                                        .size(px(14.))
                                        .m(px(2.))
                                        .text_color(colors.check)
                                        .group_hover_style("menu-item", move |style| {
                                            style.text_color(hover.1)
                                        }),
                                )
                            })
                            // An icon, where there's no check mark.
                            .when(!item.checked, |slot| match item.icon {
                                Some(MenuIcon::Glyph(glyph)) => slot.child(
                                    svg()
                                        .data(glyph)
                                        .size(px(15.))
                                        .m(px(1.5))
                                        .text_color(colors.text)
                                        .group_hover_style("menu-item", move |style| {
                                            style.text_color(hover.1)
                                        }),
                                ),
                                Some(MenuIcon::Picture(path)) => {
                                    slot.child(gpui::img(path).size(px(16.)).m(px(1.)))
                                }
                                None => slot,
                            }),
                    )
                    .child(item.label)
                    .on_click(move |_, window, cx| {
                        give_back(&keys, window, cx);
                        on_select(window, cx)
                    })
                    .into_any_element()
            }).collect();
        // Past its height, the items scroll, the title staying.
        let panel = match max_height {
            Some(height) => panel.child(
                div()
                    .relative()
                    .group(scroll_name.clone())
                    .child(
                        div()
                            .id(ElementId::Name(format!("{scroll_name}-items").into()))
                            .max_h(px(height))
                            .overflow_y_scroll()
                            .smooth_scroll()
                            .track_scroll(&scroll)
                            .flex()
                            .flex_col()
                            .children(items),
                    )
                    .child(super::hover_scrollbar(scroll_name, &scroll, cx)),
            ),
            None => panel.children(items),
        };

        let corner = match self.placement {
            MenuPlacement::Above => div().absolute().top_0(),
            MenuPlacement::Below => div().absolute().bottom_0(),
        };
        let corner = match self.align {
            MenuAlign::Start => corner.left_0(),
            MenuAlign::End => corner.right_0(),
        };
        corner.child(
            deferred(
                anchored()
                    .anchor(anchor)
                    .offset(point(px(0.), px(gap)))
                    .snap_to_window_with_margin(px(8.))
                    .child(panel),
            )
            .priority(2_000),
        )
    }
}

#[cfg(all(test, feature = "test-support"))]
mod keyboard_tests {
    use super::*;
    use crate::components::Button;
    use gpui::{Context, Render, TestAppContext, VisualTestContext};

    /// A button that opens a menu of three, keeping what was picked.
    struct Page {
        open: bool,
        picked: Vec<usize>,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let page = cx.entity().downgrade();
            let close = {
                let page = page.clone();
                move |_: &mut Window, cx: &mut App| {
                    page.update(cx, |page, cx| {
                        page.open = false;
                        cx.notify();
                    })
                    .ok();
                }
            };
            div()
                .relative()
                .child(
                    Button::new("open", "Open").on_click(cx.listener(|page, _, _, cx| {
                        page.open = true;
                        cx.notify();
                    })),
                )
                .when(self.open, |this| {
                    this.child(
                        Menu::new("menu")
                            .title("Things")
                            .items((0..3).map(|index| {
                                let page = page.clone();
                                MenuItem::new(format!("Item {index}"), move |_, cx| {
                                    page.update(cx, |page, cx| {
                                        page.picked.push(index);
                                        page.open = false;
                                        cx.notify();
                                    })
                                    .ok();
                                })
                            }))
                            .on_dismiss(close),
                    )
                })
        }
    }

    /// Presses and lets go of `key`, as a keyboard does.
    fn press(cx: &mut VisualTestContext, key: &str) {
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
    fn the_keyboard_moves_through_a_menu_and_picks(cx: &mut TestAppContext) {
        let (page, cx) = cx.add_window_view(|_, _| Page {
            open: false,
            picked: Vec::new(),
        });
        cx.update(|_, cx| crate::bind_focus_keys(cx));
        let state = |cx: &mut VisualTestContext| {
            page.read_with(cx, |page, _| (page.open, page.picked.clone()))
        };

        press(cx, "tab");
        press(cx, "space");
        assert_eq!(state(cx), (true, vec![]), "the button opens it");
        // Down from nothing highlights the first, and it wraps around.
        for key in ["down", "down", "down", "down"] {
            press(cx, key);
        }
        press(cx, "enter");
        assert_eq!(state(cx), (false, vec![0]));

        // Focus went back to the button, so Space opens it again.
        press(cx, "space");
        assert_eq!(state(cx).0, true);
        press(cx, "up");
        press(cx, "enter");
        assert_eq!(
            state(cx),
            (false, vec![0, 2]),
            "up from nothing is the last"
        );

        press(cx, "space");
        for key in ["tab", "tab", "shift-tab", "tab"] {
            press(cx, key);
        }
        press(cx, "enter");
        assert_eq!(state(cx), (false, vec![0, 2, 1]), "Tab stays in it");

        press(cx, "space");
        press(cx, "end");
        press(cx, "home");
        press(cx, "space");
        assert_eq!(state(cx), (false, vec![0, 2, 1, 0]), "Home, End and Space");

        press(cx, "space");
        press(cx, "down");
        press(cx, "escape");
        assert_eq!(state(cx), (false, vec![0, 2, 1, 0]), "Escape closes it");
        press(cx, "space");
        assert_eq!(state(cx).0, true, "and gives the button the focus back");
    }

    #[gpui::test]
    fn a_menu_tells_screen_readers_what_it_is(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Page {
            open: true,
            picked: Vec::new(),
        });
        cx.update(|window, cx| {
            window.set_a11y_forced(true);
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
        let tree = cx.update(|window, _| window.debug_a11y_tree_json().unwrap());
        let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
        let nodes: Vec<_> = tree["nodes"].as_object().unwrap().values().collect();
        let menu = nodes
            .iter()
            .find(|node| node["aria"]["role"] == "Menu")
            .expect("a menu");
        assert_eq!(menu["aria"]["label"], "Things");
        let items: Vec<_> = nodes
            .iter()
            .filter(|node| node["aria"]["role"] == "MenuItem")
            .map(|node| node["aria"]["label"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(items.len(), 3);
        assert!(items.contains(&"Item 1".to_string()));
    }
}
