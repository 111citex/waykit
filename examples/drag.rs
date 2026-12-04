//! Files to drag, within the window and out of it.

use std::{borrow::Cow, path::PathBuf};
use waykit::{
    ActiveTheme as _, App, AssetSource, Bounds, Context, ExternalDragPayload, FileDragPaths,
    IntoElement, Render, Result, SharedString, Theme, Window, WindowBounds, WindowOptions,
    application,
    components::{Button, ButtonStyle, DragLabel},
    div,
    prelude::*,
    px, size, theme_window,
};

const FILE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M4 1h5l4 4v9a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V2a1 1 0 0 1 1-1z"/></svg>"#;

struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok((path == "file.svg").then(|| Cow::Borrowed(FILE.as_bytes())))
    }

    fn list(&self, _: &str) -> Result<Vec<SharedString>> {
        Ok(vec!["file.svg".into()])
    }
}

struct Drag {
    folder: PathBuf,
    dropped: String,
}

impl Render for Drag {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        theme_window(window, cx);
        let theme = cx.theme();
        let current = theme.name;
        let things = [
            ("One file", vec!["notes.txt"]),
            ("Three files", vec!["notes.txt", "photo.txt", "list.txt"]),
            (
                "A long name",
                vec!["a very long name that does not fit in the label at all.txt"],
            ),
            ("Arabic", vec!["ملاحظات.txt"]),
        ];
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_4()
            .p_5()
            .bg(theme.window)
            .text_color(theme.label)
            .text_size(px(13.))
            .child(div().flex().gap_3().children(Theme::all().map(|choice| {
                let name = choice.name;
                Button::new(name, name)
                    .style(if name == current {
                        ButtonStyle::Prominent
                    } else {
                        ButtonStyle::Standard
                    })
                    .on_click(move |_, _, cx| choice.clone().apply(cx))
            })))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .children(things.map(|(title, names)| {
                        let paths: Vec<PathBuf> =
                            names.iter().map(|name| self.folder.join(name)).collect();
                        let label = DragLabel::new(names[0]).icon("file.svg").count(names.len());
                        div()
                            .id(title)
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(130.))
                            .h(px(90.))
                            .rounded(px(18.))
                            .rounded_smoothing(1.)
                            .bg(theme.raised)
                            .border_1()
                            .border_color(theme.separator)
                            .child(title)
                            .on_drag_alt(label.drag(paths))
                            .external_drag_payload(|paths: &Vec<PathBuf>, _, _| {
                                let files = paths.iter().map(|path| (path.clone(), false));
                                Some(ExternalDragPayload::Files(FileDragPaths::new(files)))
                            })
                    })),
            )
            .child(
                div()
                    .id("drop")
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .rounded(px(20.))
                    .rounded_smoothing(1.)
                    .bg(theme.content)
                    .border_1()
                    .border_color(theme.separator)
                    .child(self.dropped.clone())
                    .on_drop(cx.listener(|this, paths: &Vec<PathBuf>, _, cx| {
                        this.dropped = format!("Dropped {} file(s)", paths.len());
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("no bar")
                    .flex_none()
                    .h(px(110.))
                    .overflow_y_scroll()
                    .smooth_scroll()
                    .rounded(px(18.))
                    .rounded_smoothing(1.)
                    .bg(theme.raised)
                    .children((1..=30).map(|row| {
                        div()
                            .flex()
                            .px_4()
                            .py_1()
                            .child(format!("Scrolls without a bar, row {row}"))
                    })),
            )
    }
}

fn main() {
    let folder = std::env::temp_dir().join(format!("waykit-drag-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("the folder could not be made");
    for name in [
        "notes.txt",
        "photo.txt",
        "list.txt",
        "ملاحظات.txt",
        "a very long name that does not fit in the label at all.txt",
    ] {
        std::fs::write(folder.join(name), "A waykit test file.\n")
            .expect("a file could not be made");
    }
    application().with_assets(Assets).run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(700.), px(620.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|_| Drag {
                    folder,
                    dropped: "Drop here".into(),
                })
            },
        )
        .expect("a window could not be opened");
    });
}
