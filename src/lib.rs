//! A native UI toolkit for Wayland.
//!
//! The engine's items are here at the top, and waykit's own components in [`components`].

pub use gpui::*;

/// Starts an application.
///
/// With the `onest-font` feature, which is on by default, its font is Onest, which comes with
/// waykit. Without the feature Onest isn't included, and the font is the system's.
pub fn application() -> Application {
    let application = gpui_platform::application();
    #[cfg(feature = "onest-font")]
    let application = {
        let onest: &[u8] = include_bytes!("../assets/fonts/onest/Onest.ttf");
        application.with_default_font("Onest", vec![onest.into()])
    };
    application
}

pub mod components;
mod system;
pub mod shortcuts;
pub mod theme;
#[cfg(feature = "video")]
pub mod video;

pub use system::SystemTheme;
pub use theme::{ActiveTheme, Theme, theme_window};
