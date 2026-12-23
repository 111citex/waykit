<p align="center">
  <img src="assets/icon.png" alt="The waykit icon: a blue glass ribbon in the shape of a W" width="200">
</p>

<h1 align="center">waykit</h1>

<p align="center">A native UI toolkit for Wayland, written in Rust.</p>

waykit is for building desktop applications that stay responsive under load, look refined by
default, and fit in with the rest of the desktop. It is built on
[gpui-ce](https://github.com/gpui-ce/gpui-ce).

> [!WARNING]
> waykit is in early development. The rendering work described below is functional, but the
> component library has only just been started and nothing has been released.

## Contents

- [Goals](#goals)
- [Status](#status)
- [Example](#example)
- [Colors](#colors)
- [Performance](#performance)
- [Roadmap](#roadmap)
- [Platform support](#platform-support)
- [Design](#design)
- [License](#license)

## Goals

- **Responsive.** Render at the display's native refresh rate, including while resizing and
  scrolling.
- **Refined.** Continuous corners, backdrop blur, and components that follow Apple's Human
  Interface Guidelines as closely as possible. See [Design](#design).
- **Customizable.** Every behavior can be configured or disabled.
- **Integrated.** Adopt the user's GTK or Qt color scheme, without adopting their widgets.
- **International.** Treat right-to-left and mixed-direction text as a primary use case.

## Status

| Area | Feature | State |
|---|---|---|
| Rendering | Layout retained between frames | Working |
| | Rebuilding only the views that changed, automatically (`WAYKIT_VIEW_RETENTION=0` turns it off) | Working |
| | Dedicated render thread | Working |
| | Children clipped to rounded corners, including blur (`.clip_to_corners()`) | Working |
| | Zooming a whole application, and logical or physical pixels | Working |
| Scrolling | Smooth scrolling that continues while the application is busy, up and down or sideways | Working |
| | Page Up and Page Down | Working |
| | Scroll bars, vertical or sideways, synchronized with their content | Working |
| | Lists with rows of varying height | Working |
| | List rows reused while scrolling | Working |
| Text | Selection across elements, including mixed-direction text | Working |
| | [Onest](https://fonts.google.com/specimen/Onest) as the default font (`onest-font` feature, on by default) | Working |
| Data transfer | Clipboard: text, images, and files | Working |
| | Drag and drop: files in and out | Working |
| | Drag labels that look the same inside and outside the window, apart from blur | Working |
| Components | Buttons, with icons, in four styles and five sizes, reached with Tab | Working |
| | Text areas and one-line fields, growing with their text, sending with Enter or Ctrl + Enter | Working |
| | Switches, checkboxes, radio buttons and segmented controls | Working |
| | Progress bars, filling or moving, and spinners | Working |
| | Drag label | Working |
| | Menus, glass or solid, lined up with either edge of their button | Working |
| | Sliders, with tick marks they can stop on | Working |
| | Steppers | Working |
| | Alerts | Working |
| | Toasts, in Apple's style (Apple has none of its own) | Working |
| | Tables, date pickers | Planned |
| Tools | A performance inspector the app can turn on (frames, slowest views, memory, CPU, threads) | Working |
| Keyboard | Shortcuts for a focused component, the whole app, or from other apps (`global-shortcuts` feature, on by default) | Working |
| | Tab and Shift + Tab move between controls; menus work with the arrow keys, Enter and Escape | Working |
| Screen readers | Buttons, switches, checkboxes, radio buttons, segmented controls, progress and menus say what they are, what they're called and how they're set | Working |
| | Sliders, steppers, text areas, alerts, toasts and video controls | In progress |
| Theming | Meteorite Gray, Black, and White, switchable while running | Working |
| | Following GTK and Qt colors, including when they change | Working |
| | One file with the colors for every app, followed while they run ([Colors](#colors)) | Working |
| Media | Video and sound playback (`video` feature, on by default) | Working |
| | Video controls in two looks, with preview images while seeking, and fullscreen | Working |
| | Video drawn straight from the decoder's GPU memory, without copies (Linux, where the decoder can share it) | In progress |

## Example

The engine is part of waykit, so one dependency provides both:

```rust
use waykit::{div, prelude::*};       // the engine
use waykit::components::Button;      // waykit's own components

div()
    .id("messages")
    .overflow_y_scroll()
    .smooth_scroll()
    .text_selectable(true)
    .children(messages)
```

## Colors

An application can let the user choose its colors, together with those of every other one that
does:

```rust
Theme::follow_settings(Theme::black(), cx);
```

They are in `~/.config/waykit/theme.toml` (or in `$XDG_CONFIG_HOME/waykit`):

```toml
theme = "gtk"        # or "qt", "black", "gray", "white"
accent = "#5fe3d6"   # optional

[colors]             # optional: single colors, by their names in `Theme`
window = "#101418"
```

- Without the file, or without `theme` in it, an application keeps its own default.
- Open applications follow when the file changes. With `gtk` and `qt`, they also follow the
  system's theme when that changes.
- The accent works with every theme. Text on it turns black or white, whichever can be read. An
  accent that is hard to see on the window is changed a little where it colors text or an icon.
- Colors under `[colors]` are used as they are, so whether text can be read on them is up to you.
- If something in the file is wrong, the colors stay as they were, and the application says what
  is wrong in one line on its standard error.

## Performance

Median time to build a frame when nothing has changed, compared with unmodified gpui-ce:

| Scenario | gpui-ce | waykit | Difference |
|---|---|---|---|
| 60 rows | 2.19 ms | 1.11 ms | −49% |
| 500 rows | 27.0 ms | 15.9 ms | −41% |

Figures are the mean of two runs of a synthetic benchmark on a single machine, and cover
building the frame rather than GPU time. Frames in which the layout width changes take about as
long as they do in gpui-ce.

## Roadmap

1. Component library
2. A single example application demonstrating every feature

Two applications are planned on top of waykit: **Wayplorer**, a file explorer and file picker,
and **Wayemail**, a Gmail client.

## Platform support

waykit targets Linux on Wayland. It has been tested on Hyprland; other compositors have not been
tested. X11 is not supported.

Android works too, for apps of your own: `android/` has the window, touch, the keyboard, the
clipboard and a splash screen, and `android/apk.sh` builds an app into an APK.
[Waylary](https://github.com/waycollection/Waylary) and the phone's side of
[Waydrop](https://github.com/waycollection/Waydrop) are made with it. It has been tested on one
phone, with Android 15.

## Design

waykit follows Apple's [Human Interface Guidelines](https://developer.apple.com/design/human-interface-guidelines)
as closely as possible: colors, text sizes, spacing, and continuous corners. Where Apple does not
publish a value, waykit chooses its own, and where a guideline does not fit Wayland or makes text
harder to read, waykit departs from it. Current departures include the dark themes' accent and the
destructive button's colors. Button heights have not been checked against macOS yet. waykit is not
affiliated with or endorsed by Apple.

waykit was fully designed by me, Mohamed A. Every goal and every optimization was set by me, not
by AI. It builds on [gpui-ce](https://github.com/gpui-ce/gpui-ce), and its authors deserve the
credit for that foundation.

Rebuilding only the parts of an application that changed follows the design of the Retained Mode
in [gpui-fast](https://github.com/longbridge/gpui-fast). That is the only part of waykit taken
from gpui-fast. waykit's other optimizations were developed separately from it.

## License

waykit is under the [Mozilla Public License, version 2.0](LICENSE). Applications can use it
whatever their own license; changes to waykit's own files are shared under the same license.
Copyright © 2026 **Mohamed A.**

The engine is a modified version of gpui-ce, and remains under the Apache License, version 2.0.
Code adapted from gpui-fast is under the same license, and keeps gpui-fast's notices. The Onest
font is included under the SIL Open Font License, version 1.1.
