use super::Surface;
use crate::theme::ActiveTheme as _;
use gpui::{
    App, ClickEvent, ElementId, FontWeight, IntoElement, RenderOnce, SharedString, Window, div,
    prelude::*, px,
};

/// How much a [`Button`] stands out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonStyle {
    /// An ordinary button.
    #[default]
    Standard,
    /// The one people most likely want.
    Prominent,
    /// One that destroys something.
    Destructive,
}

/// How big a [`Button`] is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonSize {
    /// The smallest.
    Mini,
    /// Smaller than usual.
    Small,
    /// The usual one.
    #[default]
    Regular,
    /// Bigger than usual.
    Large,
    /// The biggest.
    ExtraLarge,
}

impl ButtonSize {
    /// Every size, the smallest first.
    pub const ALL: [Self; 5] = [
        Self::Mini,
        Self::Small,
        Self::Regular,
        Self::Large,
        Self::ExtraLarge,
    ];

    /// The height, the padding at the sides, the text's size and its line height.
    pub(crate) fn metrics(self) -> (f32, f32, f32, f32) {
        match self {
            Self::Mini => (16., 8., 10., 13.),
            Self::Small => (20., 10., 11., 14.),
            Self::Regular => (24., 12., 13., 16.),
            Self::Large => (28., 14., 13., 16.),
            Self::ExtraLarge => (36., 18., 15., 20.),
        }
    }
}

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// A push button.
pub struct Button {
    id: ElementId,
    label: SharedString,
    style: ButtonStyle,
    size: ButtonSize,
    surface: Surface,
    full_width: bool,
    disabled: bool,
    on_click: Option<OnClick>,
}

impl Button {
    /// A button that says `label`.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            style: ButtonStyle::default(),
            size: ButtonSize::default(),
            surface: Surface::default(),
            full_width: false,
            disabled: false,
            on_click: None,
        }
    }

    /// Sets how much it stands out.
    pub fn style(mut self, style: ButtonStyle) -> Self {
        self.style = style;
        self
    }

    /// Sets how big it is.
    pub fn size(mut self, size: ButtonSize) -> Self {
        self.size = size;
        self
    }

    /// Sets whether a standard button is solid or glass. Solid unless told otherwise. Prominent
    /// and destructive buttons are always solid, in their color.
    pub fn surface(mut self, surface: Surface) -> Self {
        self.surface = surface;
        self
    }

    /// Sets whether it stretches to fill the width it's given.
    pub fn full_width(mut self, full_width: bool) -> Self {
        self.full_width = full_width;
        self
    }

    /// Sets whether it can't be used now.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Runs `listener` when it's clicked.
    pub fn on_click(
        mut self,
        listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(listener));
        self
    }
}

impl IntoElement for Button {
    type Element = gpui::ViewElement<Self>;

    fn into_element(self) -> Self::Element {
        gpui::ViewElement::new(self)
    }
}

impl RenderOnce for Button {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (surface, hover, active, label) = match self.style {
            ButtonStyle::Prominent => (
                theme.accent,
                theme.accent_hover,
                theme.accent_active,
                theme.on_accent,
            ),
            ButtonStyle::Standard => (
                theme.control,
                theme.control_hover,
                theme.control_active,
                theme.label,
            ),
            ButtonStyle::Destructive => (
                theme.destructive,
                theme.destructive_hover,
                theme.destructive_active,
                theme.on_destructive,
            ),
        };
        let glass = self.style == ButtonStyle::Standard && self.surface == Surface::Glass;
        let surface = if glass { theme.glass } else { surface };
        let (height, padding, text, line) = self.size.metrics();
        div()
            .id(self.id)
            .flex()
            .flex_none()
            .when(self.full_width, |this| this.w_full())
            .items_center()
            .justify_center()
            .h(px(height))
            .px(px(padding))
            .rounded_full()
            .bg(surface)
            .when(glass, |this| this.backdrop_blur(px(20.)))
            .text_size(px(text))
            .line_height(px(line))
            .font_weight(if self.style == ButtonStyle::Prominent {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .text_color(label)
            .text_selectable(false)
            .child(self.label)
            .when(self.disabled, |this| this.opacity(0.4))
            .when(!self.disabled, |this| {
                this.hover_style(move |style| style.bg(hover))
                    .active_style(move |style| style.bg(active))
                    .when_some(self.on_click, |this, on_click| this.on_click(on_click))
            })
    }
}
