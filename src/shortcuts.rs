//! Keyboard shortcuts, in three scopes:
//!
//! - [`Scope::Focused`]: only while a component, or something in it, has focus.
//! - [`Scope::Local`]: anywhere in the app, whatever has focus.
//! - [`Scope::Global`]: even while another app is in front. It goes through the desktop, which
//!   asks people once whether to allow it, and lets them change the keys.
//!
//! Add one with [`AddShortcut::add_shortcut`]. Its handler gets the component's own state and
//! context. When several match, the focused one wins over the local one.

use gpui::{
    App, AppContext as _, Context, FocusHandle, Global, InvalidKeystrokeError, Keystroke,
    Subscription, Window,
};
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

/// One key combination, such as Ctrl + Shift + I. Make one with [`keys!`](crate::keys) or
/// [`Keys::parse`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keys(Keystroke);

impl Keys {
    /// Reads combinations like `"ctrl-shift-i"` or `"f12"`. The modifiers are `ctrl`, `alt`,
    /// `shift` and `super`.
    pub fn parse(keys: &str) -> Result<Self, InvalidKeystrokeError> {
        // Lowercase, since a capital letter would be read as holding Shift.
        Ok(Self(Keystroke::parse(&keys.to_lowercase())?))
    }

    /// Whether `keystroke` is this combination.
    pub fn matches(&self, keystroke: &Keystroke) -> bool {
        keystroke.modifiers == self.0.modifiers && keystroke.key.eq_ignore_ascii_case(&self.0.key)
    }

    /// For the desktop's global shortcuts, such as `CTRL+SHIFT+i`.
    #[cfg_attr(not(feature = "global-shortcuts"), allow(dead_code))]
    fn trigger(&self) -> String {
        let modifiers = &self.0.modifiers;
        let mut parts = Vec::new();
        if modifiers.control {
            parts.push("CTRL".to_string());
        }
        if modifiers.alt {
            parts.push("ALT".to_string());
        }
        if modifiers.shift {
            parts.push("SHIFT".to_string());
        }
        if modifiers.platform {
            parts.push("LOGO".to_string());
        }
        parts.push(self.0.key.clone());
        parts.join("+")
    }
}

/// A key combination, written like `keys!(Ctrl + Shift + I)` or `keys!(F12)`.
///
/// Panics if a key's name isn't known, which shows up the first time the line runs.
#[macro_export]
macro_rules! keys {
    ($($key:tt)+) => {
        $crate::shortcuts::Keys::parse(
            &stringify!($($key)+).replace(' ', "").replace('+', "-"),
        )
        .expect("a key in keys!() isn't known")
    };
}

/// Where a shortcut works.
#[derive(Clone)]
pub enum Scope {
    /// Only while this, or something in it, has focus.
    Focused(FocusHandle),
    /// Anywhere in the app, whatever has focus.
    Local,
    /// Even while another app is in front. `id` names it for the desktop, and `description` is
    /// what people see when the desktop asks them about it. Needs [`set_app_id`] first, and the
    /// app installed with a `.desktop` file of that name.
    ///
    /// Inside the app, its keys always work, like a [`Scope::Local`] one.
    ///
    /// **On Hyprland, people must assign the key themselves**: Hyprland lists the shortcut
    /// (`hyprctl globalshortcuts` shows it as `app-id:id`) but ignores the keys the app
    /// suggests, so it does nothing until a bind in Hyprland's config points at it. KDE and
    /// GNOME ask people to approve it instead, offering the suggested keys.
    Global {
        /// Stays the same between runs, such as `"play-pause"`.
        id: &'static str,
        /// Such as "Play or pause".
        description: &'static str,
    },
}

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

/// How close together the desktop and the app may both see one press of a global shortcut.
const SAME_PRESS: Duration = Duration::from_millis(150);

/// The app's name for the desktop.
struct AppId(String);

impl Global for AppId {}

/// Names the app for the desktop, which global shortcuts need. Use a reverse domain name, such
/// as `"io.github.someone.MyApp"`, the same as the app's `.desktop` file if it has one. Set it
/// once, before adding a global shortcut.
pub fn set_app_id(cx: &mut App, app_id: impl Into<String>) {
    cx.set_global(AppId(app_id.into()));
}

struct Entry {
    keys: Vec<Keys>,
    focus: Option<FocusHandle>,
    handler: Handler,
    /// Off once its subscription is dropped.
    alive: Rc<Cell<bool>>,
}

#[derive(Default)]
struct Shortcuts {
    entries: Vec<Entry>,
    _intercept: Option<Subscription>,
}

impl Global for Shortcuts {}

/// Adds keyboard shortcuts.
pub trait AddShortcut<V> {
    /// Runs `handler` when any of `keys` is pressed, where `scope` says. It stops once the
    /// returned subscription is dropped, or the component is gone. For a global one, `keys`
    /// are only what the app suggests: the desktop may let people choose others.
    fn add_shortcut(
        &mut self,
        scope: Scope,
        keys: impl IntoIterator<Item = Keys>,
        handler: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    ) -> Subscription;
}

impl<V: 'static> AddShortcut<V> for Context<'_, V> {
    fn add_shortcut(
        &mut self,
        scope: Scope,
        keys: impl IntoIterator<Item = Keys>,
        handler: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    ) -> Subscription {
        let this = self.entity().downgrade();
        let handler: Handler = Rc::new(move |window, cx| {
            this.update(cx, |this, cx| handler(this, window, cx)).ok();
        });
        let keys: Vec<Keys> = keys.into_iter().collect();
        match scope {
            Scope::Focused(focus) => add(keys, Some(focus), handler, self),
            Scope::Local => add(keys, None, handler, self),
            Scope::Global { id, description } => {
                // Inside the app it works like a local one, even before the desktop has keys for
                // it. A press both see runs it once.
                let last_run: Rc<Cell<Option<Instant>>> = Rc::default();
                let once = |handler: Handler| -> Handler {
                    let last_run = last_run.clone();
                    Rc::new(move |window, cx| {
                        let now = Instant::now();
                        if last_run
                            .get()
                            .is_some_and(|last| now.duration_since(last) < SAME_PRESS)
                        {
                            return;
                        }
                        last_run.set(Some(now));
                        handler(window, cx);
                    })
                };
                let local = add(keys.clone(), None, once(handler.clone()), self);
                let desktop = global(id, description, keys, once(handler), self);
                Subscription::new(move || {
                    drop(local);
                    drop(desktop);
                })
            }
        }
    }
}

/// Adds a local shortcut that belongs to the app rather than to a component.
pub(crate) fn add_app_shortcut(
    keys: Vec<Keys>,
    handler: Rc<dyn Fn(&mut Window, &mut App)>,
    cx: &mut App,
) -> Subscription {
    add(keys, None, handler, cx)
}

/// Adds a focused or local shortcut.
fn add(
    keys: Vec<Keys>,
    focus: Option<FocusHandle>,
    handler: Handler,
    cx: &mut App,
) -> Subscription {
    if cx.try_global::<Shortcuts>().is_none() {
        // One look at each key press for all of them, so the focused ones can win.
        let intercept = cx.intercept_keystrokes(|event, window, cx| {
            if let Some(handler) = pick(&event.keystroke, window, cx) {
                cx.stop_propagation();
                handler(window, cx);
            }
        });
        cx.set_global(Shortcuts {
            _intercept: Some(intercept),
            ..Shortcuts::default()
        });
    }
    let shortcuts = cx.global_mut::<Shortcuts>();
    let alive = Rc::new(Cell::new(true));
    shortcuts.entries.push(Entry {
        keys,
        focus,
        handler,
        alive: alive.clone(),
    });
    Subscription::new(move || alive.set(false))
}

/// The shortcut `keystroke` runs: a focused one first, the innermost if several, then a local
/// one, the newest if several.
fn pick(keystroke: &Keystroke, window: &Window, cx: &mut App) -> Option<Handler> {
    cx.global_mut::<Shortcuts>()
        .entries
        .retain(|entry| entry.alive.get());
    let shortcuts = cx.global::<Shortcuts>();
    let matching = || {
        shortcuts
            .entries
            .iter()
            .rev()
            .filter(|entry| entry.keys.iter().any(|keys| keys.matches(keystroke)))
    };
    let focused = matching()
        .filter_map(|entry| Some((entry, entry.focus.as_ref()?)))
        .filter(|(_, focus)| focus.contains_focused(window, cx))
        // Innermost: one whose focus is inside another's.
        .reduce(|outer, inner| {
            if inner.1.contains(outer.1, window) {
                outer
            } else {
                inner
            }
        })
        .map(|(entry, _)| entry.handler.clone());
    focused.or_else(|| {
        matching()
            .find(|entry| entry.focus.is_none())
            .map(|entry| entry.handler.clone())
    })
}

#[cfg(not(feature = "global-shortcuts"))]
fn global(_: &str, _: &str, _: Vec<Keys>, _: Handler, _: &mut App) -> Subscription {
    Subscription::new(|| {})
}

#[cfg(feature = "global-shortcuts")]
fn global(
    id: &'static str,
    description: &'static str,
    keys: Vec<Keys>,
    handler: Handler,
    cx: &mut App,
) -> Subscription {
    use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
    use futures::StreamExt as _;

    let alive = Rc::new(Cell::new(true));
    let running = alive.clone();
    let trigger = keys.first().map(Keys::trigger);
    let app_id = cx.try_global::<AppId>().map(|app_id| app_id.0.clone());
    cx.spawn(async move |cx| {
        let Some(app_id) = app_id else {
            eprintln!(
                "waykit: the global shortcut {id:?} needs the app's name: call \
                 waykit::shortcuts::set_app_id first"
            );
            return;
        };
        let bound = async {
            let connection = register(&app_id).await?;
            let portal = GlobalShortcuts::with_connection(connection).await?;
            let session = portal.create_session(Default::default()).await?;
            let shortcut = NewShortcut::new(id, description).preferred_trigger(trigger.as_deref());
            portal
                .bind_shortcuts(&session, &[shortcut], None, Default::default())
                .await?
                .response()?;
            let activated = portal.receive_activated().await?;
            Ok::<_, ashpd::Error>((portal, session, activated))
        }
        .await;
        let (_portal, _session, mut activated) = match bound {
            Ok(bound) => bound,
            Err(error) => {
                eprintln!("waykit: the global shortcut {id:?} couldn't be added: {error}");
                return;
            }
        };
        while let Some(event) = activated.next().await {
            if !running.get() {
                break;
            }
            if event.shortcut_id() != id {
                continue;
            }
            // The app may be behind another one: its active window, or else its first.
            let window =
                cx.update(|cx| cx.active_window().or_else(|| cx.windows().first().copied()));
            let Some(window) = window else {
                continue;
            };
            let handler = handler.clone();
            cx.update_window(window, |_, window, cx| handler(window, cx))
                .ok();
        }
    })
    .detach();
    Subscription::new(move || alive.set(false))
}

/// Opens a line to the desktop of its own, and tells the desktop the app's name on it. The
/// app's shared line can't be named any more once it was used, such as for the theme's colors.
#[cfg(feature = "global-shortcuts")]
async fn register(app_id: &str) -> Result<ashpd::zbus::Connection, ashpd::Error> {
    let app_id: ashpd::AppID = app_id.parse().map_err(|_| ashpd::Error::InvalidAppID)?;
    let connection = ashpd::zbus::Connection::session().await?;
    ashpd::register_host_app_with_connection(connection.clone(), app_id).await?;
    Ok(connection)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "test-support")]
    use gpui::{IntoElement, Render, TestAppContext, div, prelude::*};

    /// Counts which of its shortcuts ran.
    #[cfg(feature = "test-support")]
    struct Page {
        focus: FocusHandle,
        local: usize,
        focused: usize,
        shortcuts: Vec<Subscription>,
    }

    #[cfg(feature = "test-support")]
    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(div().track_focus(&self.focus).size_full())
        }
    }

    #[cfg(feature = "test-support")]
    #[gpui::test]
    fn focused_shortcuts_win_over_local_ones_and_stop_when_dropped(cx: &mut TestAppContext) {
        let (page, cx) = cx.add_window_view(|_, cx| {
            let focus = cx.focus_handle();
            let local = cx.add_shortcut(
                Scope::Local,
                [crate::keys!(Ctrl + K)],
                |this: &mut Page, _, _| this.local += 1,
            );
            let focused = cx.add_shortcut(
                Scope::Focused(focus.clone()),
                [crate::keys!(Ctrl + K), crate::keys!(F2)],
                |this: &mut Page, _, _| this.focused += 1,
            );
            Page {
                focus,
                local: 0,
                focused: 0,
                shortcuts: vec![local, focused],
            }
        });
        let counts = |cx: &mut gpui::VisualTestContext| {
            page.read_with(cx, |page, _| (page.local, page.focused))
        };

        // Nothing has focus: only the local one.
        cx.simulate_keystrokes("ctrl-k");
        assert_eq!(counts(cx), (1, 0));
        // Either of its keys.
        cx.simulate_keystrokes("f2");
        assert_eq!(counts(cx), (1, 0));

        page.update_in(cx, |page, window, cx| page.focus.focus(window, cx));
        cx.simulate_keystrokes("ctrl-k");
        assert_eq!(counts(cx), (1, 1));
        cx.simulate_keystrokes("f2");
        assert_eq!(counts(cx), (1, 2));
        // Other keys do nothing.
        cx.simulate_keystrokes("ctrl-j");
        assert_eq!(counts(cx), (1, 2));

        // Dropped, the local one takes over again, then neither runs.
        page.update(cx, |page, _| drop(page.shortcuts.pop()));
        cx.simulate_keystrokes("ctrl-k");
        assert_eq!(counts(cx), (2, 2));
        page.update(cx, |page, _| page.shortcuts.clear());
        cx.simulate_keystrokes("ctrl-k");
        assert_eq!(counts(cx), (2, 2));
    }

    #[cfg(feature = "test-support")]
    #[gpui::test]
    fn global_shortcuts_work_inside_the_app_before_the_desktop_has_them(cx: &mut TestAppContext) {
        let (page, cx) = cx.add_window_view(|_, cx| {
            let global = cx.add_shortcut(
                Scope::Global {
                    id: "test",
                    description: "A test",
                },
                [crate::keys!(Ctrl + G)],
                |this: &mut Page, _, _| this.local += 1,
            );
            Page {
                focus: cx.focus_handle(),
                local: 0,
                focused: 0,
                shortcuts: vec![global],
            }
        });
        cx.simulate_keystrokes("ctrl-g");
        assert_eq!(page.read_with(cx, |page, _| page.local), 1);
    }

    #[test]
    fn keys_are_read_and_matched() {
        let inspect = crate::keys!(Ctrl + Shift + I);
        assert!(inspect.matches(&Keystroke::parse("ctrl-shift-i").unwrap()));
        assert!(inspect.matches(&Keystroke::parse("ctrl-shift-I").unwrap()));
        assert!(!inspect.matches(&Keystroke::parse("ctrl-i").unwrap()));
        assert!(!inspect.matches(&Keystroke::parse("ctrl-shift-alt-i").unwrap()));
        assert!(crate::keys!(F12).matches(&Keystroke::parse("f12").unwrap()));
        assert!(Keys::parse("hyper-i").is_err());
    }

    #[test]
    fn the_desktop_gets_triggers_it_understands() {
        assert_eq!(crate::keys!(Ctrl + Shift + I).trigger(), "CTRL+SHIFT+i");
        assert_eq!(crate::keys!(Super + Space).trigger(), "LOGO+space");
    }
}
