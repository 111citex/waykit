//! The colors the user chose for every app: `~/.config/waykit/theme.toml`.

use super::{
    Places, SystemTheme,
    css::{hex_color, mix, rgba},
    opaque, with_alpha,
};
use crate::theme::{Theme, contrast};
use gpui::{BackgroundExecutor, Rgba};
use rustix::{
    fs::inotify::{self, CreateFlags, WatchFlags},
    io::Errno,
};
use smol::Async;
use std::{
    collections::HashSet,
    ffi::OsString,
    fs, io,
    mem::MaybeUninit,
    os::{fd::OwnedFd, unix::ffi::OsStringExt},
    path::Path,
    thread,
    time::{Duration, SystemTime},
};

/// How often the system's settings are looked at for changes.
const LOOK_EVERY: Duration = Duration::from_secs(1);

/// How long the file has to stay the same before it's believed. An editor may be in the middle of
/// writing it, or of putting another one in its place.
const SETTLE: Duration = Duration::from_millis(100);

/// Finds the theme to use, and when to look again.
pub(crate) struct Follower {
    places: Places,
    source: Source,
    /// The system's theme as it was read last, and what its files were like then.
    system: Option<(SystemTheme, Fingerprint, Theme)>,
}

type Fingerprint = Vec<Option<(SystemTime, u64)>>;

enum Source {
    System(SystemTheme),
    File(File),
}

struct File {
    /// The theme where the file names none.
    default: Theme,
    /// What was in the file last. An error if it couldn't be read.
    text: Option<Result<String, String>>,
    /// What the file said when it last made sense.
    settings: Settings,
    /// If there can't be one, the file is looked at like the system's settings are.
    watch: Option<Watch>,
}

impl Follower {
    pub(crate) fn of_system(which: SystemTheme) -> Self {
        Self::new(Places::of_user(), Source::System(which))
    }

    pub(crate) fn of_file(default: Theme) -> Self {
        Self::of_file_in(Places::of_user(), default)
    }

    fn of_file_in(places: Places, default: Theme) -> Self {
        Self::new(
            places,
            Source::File(File {
                default,
                text: None,
                settings: Settings::default(),
                watch: None,
            }),
        )
    }

    fn new(places: Places, source: Source) -> Self {
        Self {
            places,
            source,
            system: None,
        }
    }

    /// The theme as things are now. It reads files and may ask the desktop, so only the first
    /// time belongs on the main thread.
    pub(crate) fn theme(&mut self) -> Theme {
        let which = match &mut self.source {
            Source::System(which) => *which,
            Source::File(file) => {
                file.read(&self.places.config.join("waykit/theme.toml"));
                match &file.settings.theme {
                    Some(Choice::System(which)) => *which,
                    Some(Choice::Own(theme)) => return file.settings.on(theme.clone()),
                    None => return file.settings.on(file.default.clone()),
                }
            }
        };
        let now = self.places.fingerprint();
        let theme = match &self.system {
            Some((last, seen, theme)) if *last == which && *seen == now => theme.clone(),
            _ => {
                let theme = self.places.theme(which);
                self.system = Some((which, now, theme.clone()));
                theme
            }
        };
        match &self.source {
            Source::System(_) => theme,
            Source::File(file) => file.settings.on(theme),
        }
    }

    /// Waits until the theme may be another one. An app that doesn't follow the system sleeps
    /// until the file changes.
    pub(crate) async fn changed(&mut self, executor: &BackgroundExecutor) {
        let look = || executor.timer(LOOK_EVERY);
        let Source::File(file) = &mut self.source else {
            return look().await;
        };
        let Some(watch) = &file.watch else {
            return look().await;
        };
        let file_changed = async {
            watch.changed().await;
            true
        };
        let it_did = if matches!(file.settings.theme, Some(Choice::System(_))) {
            let look = async {
                look().await;
                false
            };
            smol::future::or(file_changed, look).await
        } else {
            file_changed.await
        };
        if it_did {
            file.watch = None;
        }
    }
}

impl File {
    /// Reads the file, unless it's certain that it's still the same.
    fn read(&mut self, path: &Path) {
        if self.watch.is_some() {
            return;
        }
        // Before reading, so that no change is missed in between.
        self.watch = Watch::new(path).ok();
        let mut text = read(path);
        if self.text.as_ref() == Some(&text) {
            return;
        }
        if self.text.is_some() {
            for _ in 0..10 {
                thread::sleep(SETTLE);
                let again = read(path);
                if again == text {
                    break;
                }
                text = again;
            }
        }
        match text
            .as_deref()
            .map_err(Clone::clone)
            .and_then(Settings::parse)
        {
            Ok(settings) => self.settings = settings,
            Err(_) if self.text.as_ref() == Some(&text) => {}
            Err(problem) => eprintln!(
                "waykit: {}: {problem}. The colors stay as they were.",
                path.display()
            ),
        }
        self.text = Some(text);
    }
}

/// What's in the file, which is nothing if there's none.
fn read(path: &Path) -> Result<String, String> {
    let about = match fs::metadata(path) {
        Ok(about) => about,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(String::new()),
        Err(error) => return Err(error.to_string()),
    };
    if !about.is_file() || about.len() > 1 << 16 {
        return Err("it isn't a small text file".into());
    }
    match fs::read_to_string(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        text => text.map_err(|error| error.to_string()),
    }
}

/// What the file says.
#[derive(Clone, Debug, Default, PartialEq)]
struct Settings {
    theme: Option<Choice>,
    accent: Option<Rgba>,
    colors: Vec<(String, Rgba)>,
}

#[derive(Clone, Debug, PartialEq)]
enum Choice {
    System(SystemTheme),
    Own(Theme),
}

impl Settings {
    /// Says what's wrong in one line if anything is. Then nothing of it counts.
    fn parse(text: &str) -> Result<Self, String> {
        let table: toml::Table = text.parse().map_err(|error: toml::de::Error| {
            let message = error.message().lines().next().unwrap_or_default();
            match error.span().and_then(|span| text.get(..span.start)) {
                Some(before) => {
                    format!("line {}: {message}", before.matches('\n').count() + 1)
                }
                None => message.to_string(),
            }
        })?;
        let mut settings = Self::default();
        for (name, value) in &table {
            match name.as_str() {
                "theme" => {
                    settings.theme = Some(match value.as_str() {
                        Some("gtk") => Choice::System(SystemTheme::Gtk),
                        Some("qt") => Choice::System(SystemTheme::Qt),
                        Some("black") => Choice::Own(Theme::black()),
                        Some("gray") => Choice::Own(Theme::meteorite_gray()),
                        Some("white") => Choice::Own(Theme::white()),
                        _ => {
                            return Err(format!(
                                "theme is {value}, not \"gtk\", \"qt\", \"black\", \"gray\" or \"white\""
                            ));
                        }
                    });
                }
                "accent" => settings.accent = Some(color(name, value)?),
                "colors" => {
                    let colors = value.as_table().ok_or("colors isn't a [colors] section")?;
                    for (name, value) in colors {
                        if Theme::black().color_mut(name).is_none() {
                            return Err(format!("there's no color called {name:?}"));
                        }
                        settings.colors.push((name.clone(), color(name, value)?));
                    }
                }
                _ => return Err(format!("there's no setting called {name:?}")),
            }
        }
        Ok(settings)
    }

    /// The theme with what the user changed about it.
    fn on(&self, mut theme: Theme) -> Theme {
        if let Some(accent) = self.accent {
            theme = with_accent(theme, accent);
        }
        for (name, value) in &self.colors {
            if let Some(color) = theme.color_mut(name) {
                *color = *value;
            }
        }
        theme
    }
}

fn color(name: &str, value: &toml::Value) -> Result<Rgba, String> {
    value
        .as_str()
        .and_then(|text| hex_color(text.strip_prefix('#')?))
        .ok_or_else(|| format!("{name} is {value}, not a color like \"#5fe3d6\""))
}

/// The theme with another accent. Text on it can be read whatever the accent is, also while it's
/// pointed at or held.
fn with_accent(theme: Theme, accent: Rgba) -> Theme {
    let (white, black) = (rgba(1., 1., 1., 1.), rgba(0., 0., 0., 1.));
    let accent = opaque(accent, theme.window);
    // One of the two always reaches 4.5.
    let (on_accent, other) = if contrast(white, accent) >= 4.5 {
        (white, black)
    } else {
        (black, white)
    };
    // Away from the text, unless the accent is so close to that end that it would hardly change.
    let to = if contrast(on_accent, accent) > 14. {
        on_accent
    } else {
        other
    };
    // Selected text keeps its own color, so what's behind it can't be too strong.
    let mut selection = with_alpha(accent, theme.selection.alpha);
    while selection.alpha > 0.1 && contrast(theme.label, opaque(selection, theme.content)) < 4.5 {
        selection.alpha -= 0.05;
    }
    Theme {
        accent,
        accent_hover: mix(accent, to, 0.12),
        accent_active: mix(accent, to, 0.24),
        on_accent,
        selection,
        ..theme
    }
}

/// Tells when a file changes, appears or goes away. Nothing runs until then.
struct Watch {
    events: Async<OwnedFd>,
    /// What the file is called, and the folders on the way that aren't there yet.
    names: HashSet<OsString>,
}

impl Watch {
    fn new(path: &Path) -> io::Result<Self> {
        let events = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
        let mut names = HashSet::new();
        // If it's a link, the real file may change as well.
        for file in [Some(path.to_path_buf()), fs::canonicalize(path).ok()]
            .into_iter()
            .flatten()
        {
            // The closest folder there is.
            for path in file.ancestors() {
                let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
                    return Err(io::ErrorKind::NotFound.into());
                };
                names.insert(name.to_os_string());
                let mut flags = WatchFlags::ONLYDIR
                    | WatchFlags::CREATE
                    | WatchFlags::MOVED_TO
                    | WatchFlags::DELETE_SELF
                    | WatchFlags::MOVE_SELF;
                if path == file {
                    flags |= WatchFlags::CLOSE_WRITE
                        | WatchFlags::ATTRIB
                        | WatchFlags::MOVED_FROM
                        | WatchFlags::DELETE;
                }
                match inotify::add_watch(&events, folder, flags) {
                    Ok(_) => break,
                    Err(Errno::NOENT) => {}
                    Err(error) => return Err(error.into()),
                }
            }
        }
        Ok(Self {
            events: Async::new_nonblocking(events)?,
            names,
        })
    }

    async fn changed(&self) {
        let mut buffer = [MaybeUninit::uninit(); 4096];
        let mut reader = inotify::Reader::new(self.events.get_ref(), &mut buffer);
        loop {
            match reader.next() {
                Ok(event) => {
                    // Without a name it's about the folder itself.
                    let is_it = event.file_name().is_none_or(|name| {
                        self.names
                            .contains(&OsString::from_vec(name.to_bytes().to_vec()))
                    });
                    if is_it {
                        return;
                    }
                }
                Err(Errno::INTR) => {}
                Err(Errno::AGAIN) if self.events.readable().await.is_ok() => {}
                // Looking again makes another watch. Not at once, in case that goes on.
                Err(_) => {
                    smol::Timer::after(LOOK_EVERY).await;
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::ActiveTheme;
    use gpui::{TestAppContext, rgb};
    use std::time::Instant;

    fn places(folder: &Path) -> Places {
        Places {
            config: folder.join("config"),
            themes: vec![folder.join("themes")],
            kvantum: Vec::new(),
            gtk_theme: None,
            qt_platform: String::new(),
            ask: false,
        }
    }

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn theme(text: &str) -> Theme {
        Settings::parse(text).unwrap().on(Theme::black())
    }

    #[test]
    fn what_is_left_out_stays_as_it_is() {
        for text in ["", "# theme = \"white\"\n", "[colors]\n"] {
            assert_eq!(theme(text), Theme::black());
        }
        for (name, own) in [
            ("black", Theme::black()),
            ("gray", Theme::meteorite_gray()),
            ("white", Theme::white()),
        ] {
            let settings = Settings::parse(&format!("theme = \"{name}\"")).unwrap();
            assert_eq!(settings.theme, Some(Choice::Own(own)));
        }
    }

    #[test]
    fn single_colors_can_be_changed() {
        let theme = theme("accent = \"#5fe3d6\"\n[colors]\nwindow = \"#102030\"\nred = \"#f00\"\n");
        assert_eq!(theme.window, rgb(0x102030));
        assert_eq!(theme.red, rgb(0xff0000));
        assert_eq!(theme.accent, rgb(0x5fe3d6));
        assert_eq!(theme.content, Theme::black().content);
    }

    #[test]
    fn bad_content_is_told_in_one_line() {
        for (text, told) in [
            ("theme = \"gtk", "line 1"),
            ("\naccent = = 1", "line 2"),
            ("theme = \"purple\"", "purple"),
            ("theme = 1", "theme is 1"),
            ("accent = \"5fe3d6\"", "5fe3d6"),
            ("accent = \"#5fe3d\"", "#5fe3d"),
            ("accent = \"#\u{e9}12\"", "accent"),
            ("acent = \"#5fe3d6\"", "acent"),
            ("colors = 1", "[colors]"),
            ("[colors]\nwindows = \"#fff\"", "windows"),
            ("[colors]\nwindow = \"white\"", "white"),
        ] {
            let problem = Settings::parse(text).unwrap_err();
            assert!(problem.contains(told), "{problem}");
            assert_eq!(problem.lines().count(), 1, "{problem}");
        }
    }

    #[test]
    fn text_on_every_accent_can_be_read() {
        let steps = [0., 0.2, 0.4, 0.6, 0.8, 1.];
        for base in Theme::all() {
            for red in steps {
                for green in steps {
                    for blue in steps {
                        let accent = rgba(red, green, blue, 1.);
                        let theme = with_accent(base.clone(), accent);
                        assert!(contrast(theme.accent, accent) < 1.001);
                        for behind in [theme.accent, theme.accent_hover, theme.accent_active] {
                            let on = contrast(theme.on_accent, behind);
                            assert!(on >= 4.5, "{accent:?} {on}");
                        }
                        assert_ne!(theme.accent_hover, theme.accent);
                        assert_ne!(theme.accent_active, theme.accent_hover);
                        let selected = opaque(theme.selection, theme.content);
                        let on = contrast(theme.label, selected);
                        assert!(on >= 4.5, "selected on {accent:?} {on}");
                    }
                }
            }
        }
    }

    /// Lets real time pass until the theme is `right`. The file is watched by the real system.
    fn wait(cx: &mut TestAppContext, right: impl Fn(&Theme) -> bool) {
        let start = Instant::now();
        loop {
            cx.executor().advance_clock(LOOK_EVERY);
            cx.run_until_parked();
            let theme = cx.update(|cx| cx.theme());
            if right(&theme) {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "{theme:?}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Lets enough real time pass for a change to be noticed, and expects none.
    fn stays(cx: &mut TestAppContext, theme: &Theme) {
        for _ in 0..80 {
            cx.run_until_parked();
            assert_eq!(&cx.update(|cx| cx.theme()), theme);
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[gpui::test]
    fn open_apps_follow_the_file(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("config/waykit/theme.toml");
        let follower = Follower::of_file_in(places(folder.path()), Theme::black());
        cx.update(|cx| Theme::follow(follower, cx));
        assert_eq!(cx.update(|cx| cx.theme()), Theme::black());

        // Not even the folder was there.
        write(&file, "theme = \"white\"");
        wait(cx, |theme| *theme == Theme::white());
        write(&file, "theme = \"gray\"");
        wait(cx, |theme| *theme == Theme::meteorite_gray());

        // The way editors do it.
        let new = file.with_extension("new");
        write(&new, "accent = \"#5fe3d6\"");
        fs::rename(&new, &file).unwrap();
        let turquoise = with_accent(Theme::black(), rgb(0x5fe3d6));
        wait(cx, |theme| *theme == turquoise);

        for bad in ["theme = \"whi", "theme = \"purple\"", "accent = \"blue\""] {
            write(&file, bad);
            stays(cx, &turquoise);
        }
        // Gone for a moment, and empty for another.
        fs::remove_file(&file).unwrap();
        cx.run_until_parked();
        write(&file, "");
        write(&file, "accent = \"#5fe3d6\" # again");
        stays(cx, &turquoise);

        // A link to a file elsewhere.
        let real = folder.path().join("dotfiles/mine.toml");
        write(&real, "theme = \"white\"");
        fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(&real, &file).unwrap();
        wait(cx, |theme| *theme == Theme::white());
        write(&real, "theme = \"gray\"");
        wait(cx, |theme| *theme == Theme::meteorite_gray());

        fs::remove_dir_all(file.parent().unwrap()).unwrap();
        wait(cx, |theme| *theme == Theme::black());
        write(&file, "theme = \"white\"");
        wait(cx, |theme| *theme == Theme::white());

        // Another theme was applied, so the file doesn't count any more.
        cx.update(|cx| Theme::black().apply(cx));
        write(&file, "theme = \"gray\"");
        stays(cx, &Theme::black());
    }

    #[gpui::test]
    fn the_systems_changes_are_followed_too(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("config/waykit/theme.toml");
        let gtk = |window: &str| {
            write(
                &folder.path().join("config/gtk-4.0/gtk.css"),
                &format!(
                    "@define-color window_bg_color {window}; @define-color view_bg_color #111111;
                    @define-color window_fg_color #eeeeee; @define-color accent_bg_color #204080;"
                ),
            );
        };
        gtk("#222222");
        write(&file, "theme = \"gtk\"\naccent = \"#5fe3d6\"");
        let follower = Follower::of_file_in(places(folder.path()), Theme::black());
        cx.update(|cx| Theme::follow(follower, cx));
        let is = |window: u32, accent: u32| {
            move |theme: &Theme| theme.window == rgb(window) && theme.accent == rgb(accent)
        };
        wait(cx, is(0x222222, 0x5fe3d6));
        gtk("#1a1a1a ");
        wait(cx, is(0x1a1a1a, 0x5fe3d6));
        write(&file, "theme = \"gtk\"\naccent = \"#e8c890\"");
        wait(cx, is(0x1a1a1a, 0xe8c890));
        write(&file, "theme = \"black\"");
        wait(cx, |theme| *theme == Theme::black());
    }

    #[test]
    fn a_broken_file_at_the_start_is_the_default() {
        let folder = tempfile::tempdir().unwrap();
        write(&folder.path().join("config/waykit/theme.toml"), "theme = [");
        let mut follower = Follower::of_file_in(places(folder.path()), Theme::white());
        assert_eq!(follower.theme(), Theme::white());
        let file = folder.path().join("config/waykit/theme.toml");
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        let mut follower = Follower::of_file_in(places(folder.path()), Theme::black());
        assert_eq!(follower.theme(), Theme::black());
    }
}
