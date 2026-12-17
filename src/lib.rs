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
    Application {
        inner: application,
        inspector: None,
    }
}

/// An application that hasn't started yet. Start it with [`Application::run`].
///
/// Settings only the app itself may choose, such as the performance inspector, are made here,
/// where components can't reach.
pub struct Application {
    inner: gpui::Application,
    inspector: Option<Vec<shortcuts::Keys>>,
}

impl Application {
    /// Lets people open the [performance inspector](inspector) with `keys`, or with Ctrl + Shift
    /// + I or F12 if `None`. It costs nothing until it's opened.
    pub fn performance_inspector(mut self, keys: Option<Vec<shortcuts::Keys>>) -> Self {
        self.inspector = Some(keys.unwrap_or_else(inspector::default_keys));
        self
    }

    /// Sets where images, fonts and icons the app loads by path come from.
    pub fn with_assets(mut self, assets: impl Into<gpui::AssetRegistry>) -> Self {
        self.inner = self.inner.with_assets(assets);
        self
    }

    /// Sets whether the app quits when its last window closes.
    pub fn with_quit_mode(mut self, mode: gpui::QuitMode) -> Self {
        self.inner = self.inner.with_quit_mode(mode);
        self
    }

    /// Starts the app, and calls `on_start` once it's ready.
    pub fn run(self, on_start: impl 'static + FnOnce(&mut App)) -> gpui::ApplicationHandle {
        let inspector = self.inspector;
        self.inner.run(move |cx| {
            bind_text_keys(cx);
            bind_focus_keys(cx);
            if let Some(keys) = inspector {
                inspector::install(keys, cx);
            }
            on_start(cx);
        })
    }
}

gpui::actions!(
    waykit,
    [
        /// Moves the keyboard's focus to the next control that takes it.
        FocusNext,
        /// Moves the keyboard's focus to the control before.
        FocusPrevious,
        /// Starts a new line in a text area, where Enter sends.
        NewLine
    ]
);

/// Tab and Shift + Tab move between controls, in every window. A text box that takes Tab
/// itself keeps it, as its own binding is closer to it.
pub(crate) fn bind_focus_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", FocusNext, None),
        KeyBinding::new("shift-tab", FocusPrevious, None),
    ]);
    // The window the key went to is busy dispatching it, so focus moves just after.
    fn move_focus(forward: bool, cx: &mut App) {
        let Some(id) = cx.updating_window() else {
            return;
        };
        cx.defer(move |cx| {
            let Some(window) = cx
                .windows()
                .into_iter()
                .find(|window| window.window_id() == id)
            else {
                return;
            };
            window
                .update(cx, |_, window, cx| {
                    if forward {
                        window.focus_next(cx)
                    } else {
                        window.focus_prev(cx)
                    }
                })
                .ok();
        });
    }
    cx.on_action(|_: &FocusNext, cx| move_focus(true, cx));
    cx.on_action(|_: &FocusPrevious, cx| move_focus(false, cx));
}

/// The keys that edit text, in every text box: the engine's, and Shift + Enter for a new line
/// where Enter sends.
pub(crate) fn bind_text_keys(cx: &mut App) {
    use gpui_elements::editable_text::actions::{DEFAULT_INPUT_CONTEXT, default_bindings};
    cx.bind_keys(default_bindings().as_keybindings(Some(DEFAULT_INPUT_CONTEXT)));
    cx.bind_keys([
        KeyBinding::new("shift-enter", NewLine, Some(DEFAULT_INPUT_CONTEXT)),
        // Tab leaves a text box for the next control, as in Apple's text fields, rather than
        // typing a tab.
        KeyBinding::new("tab", FocusNext, Some(DEFAULT_INPUT_CONTEXT)),
        KeyBinding::new("shift-tab", FocusPrevious, Some(DEFAULT_INPUT_CONTEXT)),
    ]);
}

pub mod components;
pub mod inspector;
pub mod shortcuts;
mod system;
pub mod theme;
#[cfg(feature = "video")]
pub mod video;

pub use system::SystemTheme;
pub use theme::{ActiveTheme, Theme, theme_window};
