//! A dropdown menu: a small glass panel with a list of choices, opened from a button.

use super::Surface;
use crate::theme::ActiveTheme as _;
use gpui::{
    Anchor, App, ElementId, FontWeight, IntoElement, RenderOnce, Rgba, SharedString, Window,
    anchored, deferred, div, point, prelude::*, px, rgba, svg,
};
use std::{
    rc::Rc,
    time::{Duration, Instant},
};

/// How long a menu takes to appear.
const APPEAR: Duration = Duration::from_millis(180);

const CHECK: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M5 12.5l4.5 4.5L19 7.5" fill="none" stroke="#000" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

type Action = Rc<dyn Fn(&mut Window, &mut App)>;

/// One choice in a [`Menu`].
pub struct MenuItem {
    label: SharedString,
    checked: bool,
    on_select: Action,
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
            on_select: Rc::new(on_select),
        }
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

        let on_dismiss = self.on_dismiss.clone();
        let panel = div()
            .id(self.id)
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
            .children(self.items.into_iter().enumerate().map(|(index, item)| {
                let hover = (colors.hover, colors.hover_text);
                let on_select = item.on_select.clone();
                div()
                    .id(index)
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
                            }),
                    )
                    .child(item.label)
                    .on_click(move |_, window, cx| on_select(window, cx))
            }));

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
