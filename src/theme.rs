//! Colors, and the theme an application is using.

use gpui::{App, Global, Rgba, Window, rgb, rgba};

/// The colors of an application.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    /// What it's called.
    pub name: &'static str,
    /// Whether it's light text on dark.
    pub is_dark: bool,
    /// The window's own background.
    pub window: Rgba,
    /// Content on the window, such as a list.
    pub content: Rgba,
    /// What's raised above content, such as a card or a menu.
    pub raised: Rgba,
    /// The surface of a control.
    pub control: Rgba,
    /// A control under the pointer.
    pub control_hover: Rgba,
    /// A control held down.
    pub control_active: Rgba,
    /// Primary text.
    pub label: Rgba,
    /// Secondary text.
    pub secondary_label: Rgba,
    /// Text of lesser importance still.
    pub tertiary_label: Rgba,
    /// Lines between things.
    pub separator: Rgba,
    /// What stands out, such as the default button or a selected row.
    pub accent: Rgba,
    /// The accent under the pointer.
    pub accent_hover: Rgba,
    /// The accent held down.
    pub accent_active: Rgba,
    /// Text on the accent.
    pub on_accent: Rgba,
    /// Behind selected text.
    pub selection: Rgba,
    /// Glass over content.
    pub glass: Rgba,
    /// What destroys something.
    pub red: Rgba,
    /// A button that destroys something.
    pub destructive: Rgba,
    /// A button that destroys something, under the pointer.
    pub destructive_hover: Rgba,
    /// A button that destroys something, held down.
    pub destructive_active: Rgba,
    /// Text on a button that destroys something.
    pub on_destructive: Rgba,
    /// A scroll bar's thumb.
    pub scroll_thumb: Rgba,
    /// A scroll bar's thumb under the pointer, or dragged.
    pub scroll_thumb_active: Rgba,
}

impl Global for Theme {}

impl Theme {
    /// Dark gray, with Apple's dark grays.
    pub fn meteorite_gray() -> Self {
        Self {
            name: "Meteorite Gray",
            window: rgb(0x1c1c1e),
            content: rgb(0x242426),
            raised: rgb(0x2c2c2e),
            control: rgb(0x3a3a3c),
            control_hover: rgb(0x48484a),
            control_active: rgb(0x636366),
            glass: rgba(0x3a3a3c99),
            ..Self::dark()
        }
    }

    /// Black.
    pub fn black() -> Self {
        Self {
            name: "Black",
            window: rgb(0x000000),
            content: rgb(0x0c0c0d),
            raised: rgb(0x1c1c1e),
            control: rgb(0x2c2c2e),
            control_hover: rgb(0x3a3a3c),
            control_active: rgb(0x48484a),
            glass: rgba(0x1c1c1e99),
            ..Self::dark()
        }
    }

    /// White, with Apple's light grays and blue.
    pub fn white() -> Self {
        Self {
            name: "White",
            is_dark: false,
            window: rgb(0xf2f2f7),
            content: rgb(0xffffff),
            raised: rgb(0xffffff),
            control: rgb(0xe5e5ea),
            control_hover: rgb(0xd1d1d6),
            control_active: rgb(0xc7c7cc),
            label: rgba(0x000000ff),
            secondary_label: rgba(0x3c3c43cc),
            tertiary_label: rgba(0x3c3c4399),
            separator: rgba(0x3c3c4349),
            accent: rgb(0x0088ff),
            accent_hover: rgb(0x007ae6),
            accent_active: rgb(0x006ccc),
            on_accent: rgb(0xffffff),
            selection: rgba(0x0088ff4d),
            glass: rgba(0xffffff99),
            red: rgb(0xff383c),
            destructive: rgb(0xf8e3e4),
            destructive_hover: rgb(0xf4d6d8),
            destructive_active: rgb(0xefc8cb),
            on_destructive: rgb(0x9b1c26),
            scroll_thumb: rgba(0x00000040),
            scroll_thumb_active: rgba(0x00000080),
        }
    }

    /// What the dark themes share: a vibrant blue that's darker than White's.
    fn dark() -> Self {
        Self {
            name: "",
            is_dark: true,
            window: rgb(0),
            content: rgb(0),
            raised: rgb(0),
            control: rgb(0),
            control_hover: rgb(0),
            control_active: rgb(0),
            label: rgb(0xffffff),
            secondary_label: rgba(0xebebf5b3),
            tertiary_label: rgba(0xebebf580),
            separator: rgba(0x54545899),
            accent: rgb(0x006feb),
            accent_hover: rgb(0x1a7ff0),
            accent_active: rgb(0x005cc4),
            on_accent: rgb(0xffffff),
            selection: rgba(0x006feb80),
            glass: rgba(0),
            red: rgb(0xff4245),
            destructive: rgb(0x46292c),
            destructive_hover: rgb(0x523034),
            destructive_active: rgb(0x5e373b),
            on_destructive: rgb(0xffb9b9),
            scroll_thumb: rgba(0xffffff59),
            scroll_thumb_active: rgba(0xffffff99),
        }
    }

    /// The themes that come with waykit, the default one first.
    pub fn all() -> [Self; 3] {
        [Self::meteorite_gray(), Self::black(), Self::white()]
    }

    /// Has the whole application use this theme from now on.
    pub fn apply(self, cx: &mut App) {
        cx.set_global(self);
        cx.refresh_windows();
    }
}

/// Gets the theme in use.
pub trait ActiveTheme {
    /// The theme in use: Meteorite Gray, unless another one was applied.
    fn theme(&self) -> Theme;
}

impl ActiveTheme for App {
    fn theme(&self) -> Theme {
        self.try_global::<Theme>()
            .cloned()
            .unwrap_or_else(Theme::meteorite_gray)
    }
}

/// Has the engine's own parts in `window` use the theme. Call it as the window renders.
pub fn theme_window(window: &mut Window, cx: &App) {
    window.set_text_selection_color(cx.theme().selection);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How bright a color is to the eye, on `behind` where it's see-through.
    fn luminance(color: Rgba, behind: Rgba) -> f32 {
        let alpha = color.alpha;
        let part = |color: f32, behind: f32| {
            let value = color * alpha + behind * (1. - alpha);
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * part(color.red, behind.red)
            + 0.7152 * part(color.green, behind.green)
            + 0.0722 * part(color.blue, behind.blue)
    }

    fn contrast(color: Rgba, behind: Rgba) -> f32 {
        let (a, b) = (luminance(color, behind), luminance(behind, behind));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn text_can_be_read_in_every_theme() {
        for theme in Theme::all() {
            for behind in [theme.window, theme.content, theme.raised] {
                let name = theme.name;
                assert!(contrast(theme.label, behind) >= 7., "{name} label");
                let secondary = contrast(theme.secondary_label, behind);
                assert!(secondary >= 4.5, "{name} secondary label {secondary}");
                let tertiary = contrast(theme.tertiary_label, behind);
                assert!(tertiary >= 3., "{name} tertiary label {tertiary}");
            }
            for behind in [
                theme.destructive,
                theme.destructive_hover,
                theme.destructive_active,
            ] {
                let destructive = contrast(theme.on_destructive, behind);
                assert!(
                    destructive >= 4.5,
                    "{} destructive {destructive}",
                    theme.name
                );
            }
            let accent = contrast(theme.on_accent, theme.accent);
            assert!(accent >= 3., "{} accent {accent}", theme.name);
        }
    }

    #[test]
    fn the_dark_accents_are_darker_than_whites() {
        let white = luminance(Theme::white().accent, rgb(0));
        for theme in [Theme::meteorite_gray(), Theme::black()] {
            assert!(luminance(theme.accent, rgb(0)) < white);
        }
    }

    #[test]
    fn a_held_control_stands_out_more_than_one_pointed_at() {
        for theme in Theme::all() {
            let away = |color| contrast(color, theme.control);
            assert!(away(theme.control_active) > away(theme.control_hover));
        }
    }
}
