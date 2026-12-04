//! Reads the colors that a GTK stylesheet names.

use super::gresource;
use gpui::Rgba;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

const MOST_BYTES: u64 = 16 << 20;
const DEEPEST: usize = 16;

pub(super) fn rgba(red: f32, green: f32, blue: f32, alpha: f32) -> Rgba {
    let mut color = gpui::rgb(0);
    (color.red, color.green, color.blue) = (red, green, blue);
    color.alpha = alpha;
    color
}

/// A color between two, `part` of the way to `b`.
pub(super) fn mix(a: Rgba, b: Rgba, part: f32) -> Rgba {
    let part = part.clamp(0., 1.);
    let between = |a: f32, b: f32| a + (b - a) * part;
    rgba(
        between(a.red, b.red),
        between(a.green, b.green),
        between(a.blue, b.blue),
        between(a.alpha, b.alpha),
    )
}

/// The colors that a stylesheet names.
#[derive(Default)]
pub(super) struct Colors(HashMap<String, String>);

impl Colors {
    /// Adds those of the stylesheet at `path`, and of the ones that it imports.
    pub(super) fn add_file(&mut self, path: &Path) -> bool {
        self.add_file_at(path, 0)
    }

    fn add_file_at(&mut self, path: &Path, depth: usize) -> bool {
        // Themes are often linked to, with what they import beside the real one.
        let Ok(path) = fs::canonicalize(path) else {
            return false;
        };
        let Some(css) = read_small(&path) else {
            return false;
        };
        let folder = path.parent().unwrap_or(Path::new("/")).to_path_buf();
        self.add(&String::from_utf8_lossy(&css), &folder, depth);
        true
    }

    fn add(&mut self, css: &str, folder: &Path, depth: usize) {
        if depth > DEEPEST {
            return;
        }
        let css = without_comments(css);
        for statement in css.split([';', '{', '}']) {
            let statement = statement.trim();
            if let Some(rest) = statement.strip_prefix("@define-color") {
                if let Some((name, value)) = rest.trim().split_once(char::is_whitespace) {
                    self.0.insert(name.to_string(), value.trim().to_string());
                }
            } else if let Some(rest) = statement.strip_prefix("@import") {
                let target = rest.trim();
                let target = target
                    .strip_prefix("url(")
                    .and_then(|target| target.split(')').next())
                    .unwrap_or(target)
                    .trim_matches(|letter: char| {
                        letter.is_whitespace() || letter == '"' || letter == '\''
                    });
                if let Some(resource) = target.strip_prefix("resource://") {
                    if let Some(css) = read_resource(folder, resource) {
                        self.add(&String::from_utf8_lossy(&css), folder, depth + 1);
                    }
                } else if !target.contains("://") {
                    self.add_file_at(&folder.join(target), depth + 1);
                }
            }
        }
    }

    /// The color called `name`.
    pub(super) fn get(&self, name: &str) -> Option<Rgba> {
        self.value(self.0.get(name)?, 0)
    }

    fn value(&self, value: &str, depth: usize) -> Option<Rgba> {
        if depth > DEEPEST {
            return None;
        }
        let value = value.trim();
        if let Some(name) = value.strip_prefix('@') {
            return self.value(self.0.get(name)?, depth + 1);
        }
        if let Some(hex) = value.strip_prefix('#') {
            return hex_color(hex);
        }
        let Some((name, arguments)) = value
            .strip_suffix(')')
            .and_then(|value| value.split_once('('))
        else {
            return match value {
                "white" => Some(rgba(1., 1., 1., 1.)),
                "black" => Some(rgba(0., 0., 0., 1.)),
                "transparent" => Some(rgba(0., 0., 0., 0.)),
                _ => None,
            };
        };
        let parts = arguments_of(arguments);
        let color = |ix: usize| self.value(parts.get(ix)?, depth + 1);
        let factor = |ix: usize| amount(parts.get(ix)?);
        match name.trim() {
            "rgb" | "rgba" => {
                let parts: Vec<&str> = if parts.len() == 1 {
                    parts[0]
                        .split([' ', '/'])
                        .filter(|part| !part.is_empty())
                        .collect()
                } else {
                    parts
                };
                let channel = |ix: usize| -> Option<f32> {
                    let part = parts.get(ix)?;
                    let value = amount(part)?;
                    Some(if part.trim().ends_with('%') {
                        value
                    } else {
                        value / 255.
                    })
                };
                let alpha = match parts.get(3) {
                    Some(part) => amount(part)?,
                    None => 1.,
                };
                Some(rgba(
                    channel(0)?.clamp(0., 1.),
                    channel(1)?.clamp(0., 1.),
                    channel(2)?.clamp(0., 1.),
                    alpha.clamp(0., 1.),
                ))
            }
            "alpha" => {
                let mut color = color(0)?;
                color.alpha = (color.alpha * factor(1)?).clamp(0., 1.);
                Some(color)
            }
            "mix" => Some(mix(color(0)?, color(1)?, factor(2)?)),
            "shade" => {
                let (color, factor) = (color(0)?, factor(1)?);
                let part = |part: f32| (part * factor).clamp(0., 1.);
                Some(rgba(
                    part(color.red),
                    part(color.green),
                    part(color.blue),
                    color.alpha,
                ))
            }
            "lighter" => Some(mix(color(0)?, rgba(1., 1., 1., 1.), 0.2)),
            "darker" => Some(mix(color(0)?, rgba(0., 0., 0., 1.), 0.2)),
            "color-mix" => {
                let share = |ix: usize| -> Option<(Rgba, Option<f32>)> {
                    let part = parts.get(ix)?.trim();
                    Some(match part.rsplit_once(char::is_whitespace) {
                        Some((color, share)) if share.ends_with('%') => {
                            (self.value(color, depth + 1)?, Some(amount(share)?))
                        }
                        _ => (self.value(part, depth + 1)?, None),
                    })
                };
                let ((a, a_share), (b, b_share)) = (share(1)?, share(2)?);
                let part = match (a_share, b_share) {
                    (Some(a), Some(b)) if a + b > 0. => b / (a + b),
                    (Some(a), _) => 1. - a,
                    (None, Some(b)) => b,
                    (None, None) => 0.5,
                };
                // Mixing with nothing only makes it see-through.
                let keep = |of: Rgba, alpha: f32| rgba(of.red, of.green, of.blue, alpha);
                let mixed = mix(a, b, part);
                Some(if b.alpha == 0. {
                    keep(a, mixed.alpha)
                } else if a.alpha == 0. {
                    keep(b, mixed.alpha)
                } else {
                    mixed
                })
            }
            _ => None,
        }
    }
}

fn read_small(path: &Path) -> Option<Vec<u8>> {
    let about = fs::metadata(path).ok()?;
    (about.is_file() && about.len() <= MOST_BYTES)
        .then(|| fs::read(path).ok())
        .flatten()
}

fn read_resource(folder: &Path, resource: &str) -> Option<Vec<u8>> {
    let mut bundles: Vec<PathBuf> = fs::read_dir(folder)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|kind| kind == "gresource"))
        .collect();
    bundles.sort();
    bundles
        .iter()
        .find_map(|bundle| gresource::read(&read_small(bundle)?, resource))
}

fn without_comments(css: &str) -> String {
    let mut kept = String::with_capacity(css.len());
    let mut rest = css;
    while let Some((before, after)) = rest.split_once("/*") {
        kept.push_str(before);
        rest = after.split_once("*/").map_or("", |(_, after)| after);
    }
    kept.push_str(rest);
    kept
}

/// Splits at the commas that aren't within parentheses.
fn arguments_of(text: &str) -> Vec<&str> {
    let (mut parts, mut depth, mut start) = (Vec::new(), 0usize, 0);
    for (ix, letter) in text.char_indices() {
        match letter {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&text[start..ix]);
                start = ix + 1;
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts
}

fn amount(text: &str) -> Option<f32> {
    let text = text.trim();
    let value: f32 = match text.strip_suffix('%') {
        Some(percent) => percent.parse::<f32>().ok()? / 100.,
        None => text.parse().ok()?,
    };
    value.is_finite().then_some(value)
}

/// `rgb`, `rgba`, `rrggbb` or `rrggbbaa`.
pub(super) fn hex_color(hex: &str) -> Option<Rgba> {
    let hex = hex.trim();
    if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let long: String = match hex.len() {
        3 | 4 => hex.chars().flat_map(|digit| [digit, digit]).collect(),
        6 | 8 => hex.to_string(),
        _ => return None,
    };
    let part = |ix: usize| -> Option<f32> {
        let byte = u8::from_str_radix(long.get(ix * 2..ix * 2 + 2)?, 16).ok()?;
        Some(f32::from(byte) / 255.)
    };
    Some(rgba(part(0)?, part(1)?, part(2)?, part(3).unwrap_or(1.)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn colors(css: &str) -> Colors {
        let mut colors = Colors::default();
        colors.add(css, Path::new("/nowhere"), 0);
        colors
    }

    fn bytes(color: Option<Rgba>) -> Option<[u8; 4]> {
        color.map(|color| {
            [color.red, color.green, color.blue, color.alpha]
                .map(|part| (part * 255.).round() as u8)
        })
    }

    #[test]
    fn colors_are_found_in_all_their_forms() {
        let colors = colors(
            "/* @define-color no #fff; */ a { color: red; }
            @define-color plain #102030;
            @define-color short #abc;
            @define-color clear #10203080;
            @define-color function rgba(16, 32, 48, 0.5);
            @define-color modern rgb(16 32 48 / 50%);
            @define-color named @plain;
            @define-color mixed mix(black, white, 0.2);
            @define-color faded alpha(@plain, 0.5);
            @define-color shaded shade(#646464, 0.5);
            @define-color nested mix(alpha(white, 1), @black_one, 0.4);
            @define-color black_one black;
            @define-color new color-mix(in srgb, @plain 96%, transparent);
            @define-color plain2 #111111; @define-color plain2 #222222;
            @define-color text currentColor;
            @define-color loop @loop2; @define-color loop2 @loop;
            @define-color broken mix(;
            @define-color odd #ééé;",
        );
        let get = |name| bytes(colors.get(name));
        assert_eq!(get("no"), None);
        assert_eq!(get("plain"), Some([16, 32, 48, 255]));
        assert_eq!(get("short"), Some([0xaa, 0xbb, 0xcc, 255]));
        for name in ["clear", "function", "modern", "faded"] {
            assert_eq!(get(name), Some([16, 32, 48, 128]), "{name}");
        }
        assert_eq!(get("named"), get("plain"));
        assert_eq!(get("mixed"), Some([51, 51, 51, 255]));
        assert_eq!(get("shaded"), Some([50, 50, 50, 255]));
        assert_eq!(get("nested"), Some([153, 153, 153, 255]));
        assert_eq!(get("new"), Some([16, 32, 48, 245]));
        assert_eq!(get("plain2"), Some([0x22, 0x22, 0x22, 255]));
        for name in ["text", "loop", "broken", "odd", "missing"] {
            assert_eq!(get(name), None, "{name}");
        }
    }

    #[test]
    fn imports_are_followed_into_bundles_and_through_links() {
        let folder = tempfile::tempdir().unwrap();
        let theme = folder.path().join("theme");
        fs::create_dir(&theme).unwrap();
        fs::write(
            theme.join("gtk.gresource"),
            gresource::tests::bundle(b"@define-color packed #123456;", true),
        )
        .unwrap();
        fs::write(
            theme.join("gtk.css"),
            "@import url(\"resource:///a/file\"); @import 'more.css'; @import url(\"gtk.css\");",
        )
        .unwrap();
        fs::write(theme.join("more.css"), "@define-color more #654321;").unwrap();
        let link = folder.path().join("gtk.css");
        std::os::unix::fs::symlink(theme.join("gtk.css"), &link).unwrap();
        let mut colors = Colors::default();
        assert!(colors.add_file(&link));
        assert_eq!(bytes(colors.get("packed")), Some([0x12, 0x34, 0x56, 255]));
        assert_eq!(bytes(colors.get("more")), Some([0x65, 0x43, 0x21, 255]));
        assert!(!colors.add_file(&folder.path().join("missing.css")));
    }
}
