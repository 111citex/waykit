//! waykit on Android: the window, touch, the keyboard and the clipboard.
//!
//! An app's activity extends `WaykitActivity` (in `java/`), and its `android_main` runs
//! `gpui::Application::with_platform` with an [`AndroidPlatform`].
#![cfg(target_os = "android")]

pub mod java;
mod keyboard;
mod platform;

pub use android_activity::AndroidApp;
pub use jni;
pub use platform::{AndroidPlatform, keep_awake};
