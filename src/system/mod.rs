//! The colors of the user's GTK or Qt theme. Only its colors, not its widgets.

mod css;
mod gresource;
mod settings;

use crate::theme::{Theme, contrast};
pub(crate) use css::mix;
use css::{Colors, hex_color, rgba};
use gpui::Rgba;
pub(crate) use settings::Follower;
use std::{
    collections::HashMap,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    time::SystemTime,
};

/// Which of the user's themes is followed. If it has no colors, the other one is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SystemTheme {
    /// The GTK theme.
    #[default]
    Gtk,
    /// The Qt theme.
    Qt,
}

/// The few colors that a theme is made of.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Palette {
    window: Rgba,
    content: Rgba,
    text: Rgba,
    accent: Rgba,
    on_accent: Option<Rgba>,
}

/// Where the user's settings are.
#[derive(Clone)]
pub(crate) struct Places {
    config: PathBuf,
    /// Folders with themes in them.
    themes: Vec<PathBuf>,
    kvantum: Vec<PathBuf>,
    gtk_theme: Option<String>,
    qt_platform: String,
    /// Whether to ask the desktop's own settings.
    ask: bool,
}

impl Places {
    pub(crate) fn of_user() -> Self {
        let home = PathBuf::from(env::var_os("HOME").unwrap_or_default());
        let folder = |name: &str, default: &str| {
            env::var_os(name)
                .filter(|value| !value.is_empty())
                .map_or_else(|| home.join(default), PathBuf::from)
        };
        let config = folder("XDG_CONFIG_HOME", ".config");
        let data = folder("XDG_DATA_HOME", ".local/share");
        let shared = env::var("XDG_DATA_DIRS")
            .ok()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        let shared: Vec<PathBuf> = shared.split(':').map(PathBuf::from).collect();
        let mut themes = vec![home.join(".themes"), data.join("themes")];
        themes.extend(shared.iter().map(|folder| folder.join("themes")));
        let mut kvantum = vec![config.join("Kvantum")];
        kvantum.extend(shared.iter().map(|folder| folder.join("Kvantum")));
        let named = |name: &str| env::var(name).ok().filter(|value| !value.is_empty());
        Self {
            themes,
            kvantum,
            gtk_theme: named("GTK_THEME"),
            qt_platform: format!(
                "{} {}",
                named("QT_STYLE_OVERRIDE").unwrap_or_default(),
                named("QT_QPA_PLATFORMTHEME").unwrap_or_default()
            ),
            config,
            ask: true,
        }
    }

    /// Changes whenever one of the files that colors come from does.
    pub(crate) fn fingerprint(&self) -> Vec<Option<(SystemTime, u64)>> {
        let mut files = vec![
            self.config.join("dconf/user"),
            self.config.join("kdeglobals"),
            self.config.join("Kvantum/kvantum.kvconfig"),
        ];
        for name in ["gtk-3.0", "gtk-4.0"] {
            files.push(self.config.join(name).join("settings.ini"));
            files.push(self.config.join(name).join("gtk.css"));
        }
        for name in ["qt5ct", "qt6ct"] {
            files.push(self.config.join(name).join(format!("{name}.conf")));
        }
        files
            .iter()
            .map(|file| {
                let about = fs::metadata(file).ok()?;
                Some((about.modified().ok()?, about.len()))
            })
            .collect()
    }

    /// The user's theme, or Meteorite Gray or White if it can't be read.
    pub(crate) fn theme(&self, which: SystemTheme) -> Theme {
        let settings = self.gtk_settings();
        let palette = match which {
            SystemTheme::Gtk => self.gtk(&settings).or_else(|| self.qt()),
            SystemTheme::Qt => self.qt().or_else(|| self.gtk(&settings)),
        };
        match palette {
            Some(palette) => palette.theme(),
            None if settings.is_dark => Theme::meteorite_gray(),
            None => Theme::white(),
        }
    }

    fn gtk_settings(&self) -> GtkSettings {
        let mut settings = GtkSettings {
            names: Vec::new(),
            is_dark: true,
        };
        if let Some(name) = &self.gtk_theme {
            let (name, dark) = match name.split_once(':') {
                Some((name, variant)) => (name, variant == "dark"),
                None => (name.as_str(), false),
            };
            settings.names.push((name.to_string(), dark));
        }
        let mut prefers_dark = None;
        if self.ask {
            let ask = |key: &str| {
                let answer = Command::new("gsettings")
                    .args(["get", "org.gnome.desktop.interface", key])
                    .output()
                    .ok()?;
                let answer = String::from_utf8(answer.stdout).ok()?;
                let answer = answer.trim().trim_matches('\'').to_string();
                (!answer.is_empty()).then_some(answer)
            };
            prefers_dark = match ask("color-scheme").as_deref() {
                Some("prefer-dark") => Some(true),
                Some("prefer-light" | "default") => Some(false),
                _ => None,
            };
            if let Some(name) = ask("gtk-theme") {
                settings.names.push((name, prefers_dark == Some(true)));
            }
        }
        for folder in ["gtk-3.0", "gtk-4.0"] {
            let file = ini(&self.config.join(folder).join("settings.ini"));
            let dark = file
                .get("Settings/gtk-application-prefer-dark-theme")
                .map(|value| value == "1" || value == "true");
            prefers_dark = prefers_dark.or(dark);
            if let Some(name) = file.get("Settings/gtk-theme-name") {
                let dark = dark.or(prefers_dark) == Some(true);
                settings.names.push((name.clone(), dark));
            }
        }
        settings.is_dark = prefers_dark.unwrap_or(true);
        settings
    }

    fn gtk(&self, settings: &GtkSettings) -> Option<Palette> {
        for (name, dark) in &settings.names {
            // It's the name of a folder, and nothing else.
            if name.is_empty() || name.contains('/') || name.starts_with('.') {
                continue;
            }
            for folder in &self.themes {
                for version in ["gtk-3.0", "gtk-4.0"] {
                    let folder = folder.join(name).join(version);
                    let mut colors = Colors::default();
                    let found = *dark && colors.add_file(&folder.join("gtk-dark.css"))
                        || colors.add_file(&folder.join("gtk.css"));
                    if !found {
                        continue;
                    }
                    if let Some(palette) = gtk_palette(&colors) {
                        return Some(palette);
                    }
                }
            }
        }
        // What libadwaita's applications look like.
        let mut colors = Colors::default();
        colors.add_file(&self.config.join("gtk-4.0/gtk.css"));
        gtk_palette(&colors)
    }

    fn qt(&self) -> Option<Palette> {
        let readers: [(&str, fn(&Self) -> Option<Palette>); 3] = [
            ("kvantum", Self::kvantum),
            ("qt", Self::qtct),
            ("kde", Self::kde),
        ];
        let platform = self.qt_platform.to_lowercase();
        let (named, others): (Vec<_>, Vec<_>) = readers
            .into_iter()
            .partition(|(name, _)| platform.contains(name));
        named.iter().chain(&others).find_map(|(_, read)| read(self))
    }

    fn kvantum(&self) -> Option<Palette> {
        let settings = ini(&self.config.join("Kvantum/kvantum.kvconfig"));
        let name = settings.get("General/theme")?;
        let name = name.trim_end_matches('#');
        if name.is_empty() || name.contains('/') || name.starts_with('.') {
            return None;
        }
        // A dark one is usually in the folder of the light one.
        let base = name.strip_suffix("Dark").unwrap_or(name);
        let file = self.kvantum.iter().find_map(|folder| {
            [name, base]
                .map(|of| folder.join(of).join(format!("{name}.kvconfig")))
                .into_iter()
                .find(|file| file.is_file())
        })?;
        let file = ini(&file);
        let color = |name: &str| {
            let value = file.get(&format!("GeneralColors/{name}"))?;
            hex_color(value.strip_prefix('#')?)
        };
        let window = color("window.color")?;
        Some(Palette {
            window,
            content: color("base.color").unwrap_or(window),
            text: color("window.text.color").or_else(|| color("text.color"))?,
            accent: color("highlight.color")?,
            on_accent: color("highlight.text.color"),
        })
    }

    fn qtct(&self) -> Option<Palette> {
        ["qt6ct", "qt5ct"].iter().find_map(|name| {
            let settings = ini(&self.config.join(name).join(format!("{name}.conf")));
            if settings.get("Appearance/custom_palette")? != "true" {
                return None;
            }
            let scheme = ini(Path::new(settings.get("Appearance/color_scheme_path")?));
            let colors: Vec<Option<Rgba>> = scheme
                .get("ColorScheme/active_colors")?
                .split(',')
                .map(|color| {
                    // The alpha comes first.
                    let color = hex_color(color.trim().strip_prefix('#')?)?;
                    Some(rgba(color.green, color.blue, color.alpha, color.red))
                })
                .collect();
            let color = |ix: usize| colors.get(ix).copied().flatten();
            Some(Palette {
                window: color(10)?,
                content: color(9)?,
                text: color(0)?,
                accent: color(12)?,
                on_accent: color(13),
            })
        })
    }

    fn kde(&self) -> Option<Palette> {
        let file = ini(&self.config.join("kdeglobals"));
        let color = |name: &str| {
            let parts: Vec<f32> = file
                .get(name)?
                .split(',')
                .map(|part| part.trim().parse::<u8>().ok())
                .map(|part| part.map(|part| f32::from(part) / 255.))
                .collect::<Option<_>>()?;
            (parts.len() >= 3).then(|| rgba(parts[0], parts[1], parts[2], 1.))
        };
        Some(Palette {
            window: color("Colors:Window/BackgroundNormal")?,
            content: color("Colors:View/BackgroundNormal")?,
            text: color("Colors:Window/ForegroundNormal")?,
            accent: color("Colors:Selection/BackgroundNormal")?,
            on_accent: color("Colors:Selection/ForegroundNormal"),
        })
    }
}

struct GtkSettings {
    /// Themes in the order they're tried in, and whether the dark form of each is wanted.
    names: Vec<(String, bool)>,
    is_dark: bool,
}

fn gtk_palette(colors: &Colors) -> Option<Palette> {
    let any = |names: &[&str]| names.iter().find_map(|name| colors.get(name));
    Some(Palette {
        window: any(&["theme_bg_color", "window_bg_color", "bg_color"])?,
        content: any(&["theme_base_color", "view_bg_color", "base_color"])?,
        text: any(&["theme_fg_color", "window_fg_color", "fg_color"])?,
        accent: any(&[
            "theme_selected_bg_color",
            "accent_bg_color",
            "selected_bg_color",
        ])?,
        on_accent: any(&[
            "theme_selected_fg_color",
            "accent_fg_color",
            "selected_fg_color",
        ]),
    })
}

/// The values of an INI file, by "section/name".
fn ini(path: &Path) -> HashMap<String, String> {
    let text = fs::metadata(path)
        .ok()
        .filter(|about| about.is_file() && about.len() < 1 << 20)
        .and_then(|_| fs::read(path).ok())
        .unwrap_or_default();
    let mut section = String::new();
    let mut values = HashMap::new();
    for line in String::from_utf8_lossy(&text).lines() {
        let line = line.trim();
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|line| line.strip_suffix(']'))
        {
            section = name.to_string();
        } else if let Some((name, value)) = line.split_once('=') {
            values.insert(
                format!("{section}/{}", name.trim()),
                value.trim().trim_matches('"').to_string(),
            );
        }
    }
    values
}

pub(crate) fn opaque(color: Rgba, behind: Rgba) -> Rgba {
    let mut mixed = mix(behind, color, color.alpha);
    mixed.alpha = 1.;
    mixed
}

fn with_alpha(mut color: Rgba, alpha: f32) -> Rgba {
    color.alpha = alpha;
    color
}

impl Palette {
    /// A whole theme of these colors, in which text can be read.
    fn theme(self) -> Theme {
        let (white, black) = (rgba(1., 1., 1., 1.), rgba(0., 0., 0., 1.));
        let window = {
            let is_light = contrast(self.text, black) > contrast(self.text, white);
            let behind = if is_light { black } else { white };
            opaque(self.window, behind)
        };
        let content = opaque(self.content, window);
        let is_dark = contrast(white, window) > contrast(black, window);
        let end = if is_dark { white } else { black };
        let raised = if is_dark {
            mix(window, white, 0.04)
        } else {
            mix(window, white, 0.6)
        };
        let surfaces = [window, content, raised];

        let readable = |color: Rgba, least: f32| {
            surfaces
                .iter()
                .all(|surface| contrast(color, *surface) >= least)
        };
        // Towards `to` in steps, until it's good enough.
        let until = |from: Rgba, to: Rgba, good: &dyn Fn(Rgba) -> bool| {
            (0..=20)
                .map(|step| mix(from, to, step as f32 / 20.))
                .find(|color| good(*color))
                .unwrap_or(to)
        };
        let label = until(opaque(self.text, window), end, &|color| readable(color, 7.));
        let fainter = |alpha: f32, least: f32| {
            until(with_alpha(label, alpha), label, &|color| {
                readable(color, least)
            })
        };

        let plain = opaque(self.accent, window);
        let on_accent = self
            .on_accent
            .filter(|color| color.alpha == 1.)
            .unwrap_or(white);
        let (accent, on_accent) = if contrast(on_accent, plain) >= 4.5 {
            (plain, on_accent)
        } else if contrast(black, plain) >= 9. {
            // So bright that darkening it would make another color of it.
            (plain, black)
        } else {
            let away = if contrast(on_accent, black) > contrast(on_accent, white) {
                black
            } else {
                white
            };
            let good = |color| contrast(on_accent, color) >= 4.5;
            (until(plain, away, &good), on_accent)
        };
        let control = mix(window, end, 0.12);
        let base = if is_dark {
            Theme::meteorite_gray()
        } else {
            Theme::white()
        };
        Theme {
            name: "System",
            is_dark,
            window,
            content,
            raised,
            control,
            control_hover: mix(window, end, 0.18),
            control_active: mix(window, end, 0.28),
            label,
            secondary_label: fainter(0.75, 4.5),
            tertiary_label: fainter(0.5, 3.),
            separator: with_alpha(end, 0.15),
            accent,
            accent_hover: mix(accent, end, 0.1),
            accent_active: mix(accent, black, 0.15),
            on_accent,
            selection: with_alpha(accent, 0.5),
            glass: with_alpha(raised, 0.6),
            ..base
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places(folder: &Path) -> Places {
        Places {
            config: folder.join("config"),
            themes: vec![folder.join("themes")],
            kvantum: vec![folder.join("config/Kvantum")],
            gtk_theme: None,
            qt_platform: String::new(),
            ask: false,
        }
    }

    fn write(folder: &Path, name: &str, text: &str) {
        let path = folder.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    const GTK: &str = "@define-color theme_bg_color #282828; @define-color theme_fg_color #dedede;
        @define-color theme_base_color #1f1f1f; @define-color theme_selected_bg_color #8c8c8c;
        @define-color theme_selected_fg_color #ffffff;";
    const KVANTUM: &str = "[GeneralColors]\nwindow.color=#242424\nbase.color=#252525\n\
        highlight.color=#204080\nwindow.text.color=#dedede\nhighlight.text.color=#ffffff\n";

    #[test]
    fn gtk_wins_unless_qt_is_asked_for() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let places = places(folder);
        assert_eq!(places.theme(SystemTheme::Gtk), Theme::meteorite_gray());

        write(
            folder,
            "config/Kvantum/kvantum.kvconfig",
            "[General]\ntheme=SomeDark\n",
        );
        write(folder, "config/Kvantum/Some/SomeDark.kvconfig", KVANTUM);
        let qt = hex_color("242424").unwrap();
        // The only one there is.
        assert_eq!(places.theme(SystemTheme::Gtk).window, qt);

        let before = places.fingerprint();
        write(
            folder,
            "config/gtk-3.0/settings.ini",
            "[Settings]\ngtk-theme-name=Mine\n",
        );
        assert_ne!(places.fingerprint(), before);
        write(folder, "themes/Mine/gtk-3.0/gtk.css", GTK);
        let gtk = hex_color("282828").unwrap();
        assert_eq!(places.theme(SystemTheme::Gtk).window, gtk);
        assert_eq!(places.theme(SystemTheme::Qt).window, qt);
    }

    #[test]
    fn other_qt_settings_are_read() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let places = places(folder);
        write(
            folder,
            "config/kdeglobals",
            "[Colors:Window]\nBackgroundNormal=10,20,30\nForegroundNormal=250,250,250\n\
            [Colors:View]\nBackgroundNormal=5,10,15\n[Colors:Selection]\nBackgroundNormal=0,60,160\n",
        );
        let window = places.theme(SystemTheme::Qt).window;
        assert_eq!(window, rgba(10. / 255., 20. / 255., 30. / 255., 1.));

        let scheme = folder.join("mine.conf");
        let mut colors = vec!["#ff000000"; 21];
        (colors[0], colors[9], colors[10], colors[12]) =
            ("#ff111111", "#ffffffff", "#ffeeddcc", "#ff003388");
        fs::write(
            &scheme,
            format!("[ColorScheme]\nactive_colors={}\n", colors.join(", ")),
        )
        .unwrap();
        let settings = |custom: bool| {
            format!(
                "[Appearance]\ncustom_palette={custom}\ncolor_scheme_path={}\n",
                scheme.display()
            )
        };
        write(folder, "config/qt6ct/qt6ct.conf", &settings(false));
        assert_eq!(places.theme(SystemTheme::Qt).window, window);
        write(folder, "config/qt6ct/qt6ct.conf", &settings(true));
        let theme = places.theme(SystemTheme::Qt);
        assert_eq!(theme.window, hex_color("eeddcc").unwrap());
        assert!(!theme.is_dark);
    }

    #[test]
    fn theme_names_do_not_lead_elsewhere() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        write(folder, "elsewhere/gtk-3.0/gtk.css", GTK);
        fs::create_dir_all(folder.join("themes/real")).unwrap();
        for name in ["../elsewhere", "real/../../elsewhere", "..", "", "/"] {
            write(
                folder,
                "config/gtk-3.0/settings.ini",
                &format!("[Settings]\ngtk-theme-name={name}\n"),
            );
            assert_eq!(
                places(folder).theme(SystemTheme::Gtk),
                Theme::meteorite_gray()
            );
        }
    }

    #[test]
    fn text_can_be_read_whatever_the_colors_are() {
        let some = [
            "000000", "282828", "777777", "8c8c8c", "a0b4f8", "ff0000", "ffff00", "ffffff",
        ]
        .map(|hex| hex_color(hex).unwrap());
        for window in some {
            for content in some {
                // Both are light or dark in any theme that makes sense.
                let is_dark = |color| contrast(some[7], color) > contrast(some[0], color);
                if is_dark(window) != is_dark(content) {
                    continue;
                }
                for text in some {
                    for accent in some {
                        for on_accent in [None, Some(some[0]), Some(some[7])] {
                            let palette = Palette {
                                window,
                                content,
                                text,
                                accent,
                                on_accent,
                            };
                            let theme = palette.theme();
                            let on = contrast(theme.on_accent, theme.accent);
                            assert!(on >= 4.5, "{palette:?} {on}");
                            for behind in [theme.window, theme.content] {
                                let label = contrast(theme.label, behind);
                                assert!(label >= 4.5, "{palette:?} {label}");
                            }
                        }
                    }
                }
            }
        }
    }
}
