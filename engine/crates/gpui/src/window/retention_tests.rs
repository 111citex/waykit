//! A window that reuses what it drew last frame must draw exactly what it would draw from scratch.
//!
//! Two windows hold the same page and go through the same random changes. One draws as an app
//! would. The other is refreshed before every frame, so it draws every view from scratch. After
//! every frame, both must have painted the same shapes and text in the same places, and left the
//! same hitboxes.
//!
//! The page has rows and words that look different hovered, panels in a scroll view, a popup
//! showing what nothing else reads, and a panel showing where the pointer is.
//!
//! Other tests check that what didn't change was drawn from last frame rather than built.

use super::*;
use crate::{
    self as gpui, AnyWindowHandle, Context, Entity, IntoElement, ParentElement, Render,
    ScrollHandle, Styled, TestAppContext, WindowHandle, anchored, deferred, div, hsla, point,
    prelude::*, px,
};
use rand::{Rng as _, SeedableRng as _, rngs::StdRng};
use std::{cell::Cell, rc::Rc};

const COLORS: [Hsla; 4] = [
    hsla(0.0, 0.0, 0.2, 1.0),
    hsla(0.6, 0.7, 0.5, 1.0),
    hsla(0.3, 0.6, 0.4, 1.0),
    hsla(0.0, 0.8, 0.6, 0.5),
];

/// Text, and a bar as wide as the text is long, since tests may not draw glyphs: text drawn
/// from a stale frame shows in the bar.
fn text(text: String) -> impl IntoElement {
    let width = text.len() as f32 * 3.;
    div()
        .child(div().h(px(2.)).w(px(width)).bg(COLORS[2]))
        .child(text)
}

/// Data several panels show, without being views themselves.
struct Shared {
    count: usize,
}

/// What only the popup shows.
struct Note {
    count: usize,
}

/// A view in a popup, which reads what nothing else does.
struct PopupBody {
    note: Entity<Note>,
}

impl Render for PopupBody {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.note.read(cx).count;
        div()
            .bg(COLORS[3])
            .child(text(format!("note {}", "#".repeat(count))))
    }
}

/// A view inside a panel.
struct Badge {
    label: String,
    renders: Rc<Cell<usize>>,
}

impl Render for Badge {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.renders.set(self.renders.get() + 1);
        div().bg(COLORS[1]).child(text(self.label.clone()))
    }
}

/// A view inside the page.
struct Panel {
    index: usize,
    shared: Entity<Shared>,
    badge: Entity<Badge>,
    popup: Option<Entity<PopupBody>>,
    words: Vec<String>,
    color: usize,
    wide: bool,
    renders: Rc<Cell<usize>>,
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders.set(self.renders.get() + 1);
        let count = self.shared.read(cx).count;
        // The last panel says where the pointer is, which no entity holds.
        let side = (self.index == 5).then(|| {
            if window.mouse_position().x > px(300.) {
                "pointer right"
            } else {
                "pointer left"
            }
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .w(px(if self.wide { 220. } else { 160. }))
            .bg(COLORS[self.color])
            .child(text(format!("shared {}", "#".repeat(count))))
            .child(self.badge.clone())
            .children(side.map(|side| text(side.into())))
            .children(self.words.iter().enumerate().map(|(index, word)| {
                let hovered = COLORS[(self.color + index + 1) % COLORS.len()];
                div()
                    .id(index)
                    .bg(COLORS[(self.color + index) % COLORS.len()])
                    .hover_style(move |style| style.bg(hovered))
                    .child(text(word.clone()))
            }))
            .children(
                self.popup
                    .clone()
                    .map(|body| deferred(anchored().child(body))),
            )
    }
}

/// The window's view: rows of its own, and panels that are views of their own.
struct Page {
    panels: Vec<Entity<Panel>>,
    note: Entity<Note>,
    scroll: ScrollHandle,
    rows: Vec<String>,
    renders: Rc<Cell<usize>>,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.renders.set(self.renders.get() + 1);
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .children(self.rows.iter().enumerate().map(|(index, row)| {
                let hovered = COLORS[(index + 2) % COLORS.len()];
                div()
                    .id(("row", index))
                    .bg(COLORS[index % COLORS.len()])
                    .hover_style(move |style| style.bg(hovered))
                    .child(text(row.clone()))
            }))
            .child(
                div()
                    .id("panels")
                    .h(px(400.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .children(self.panels.iter().cloned()),
            )
    }
}

fn open(cx: &mut TestAppContext) -> WindowHandle<Page> {
    open_with(6, cx)
}

fn open_with(panel_count: usize, cx: &mut TestAppContext) -> WindowHandle<Page> {
    let window = cx.add_window(|_, cx| {
        let shared = cx.new(|_| Shared { count: 0 });
        let note = cx.new(|_| Note { count: 0 });
        let panels = (0..panel_count)
            .map(|panel| {
                let badge = cx.new(|_| Badge {
                    label: format!("badge {panel}"),
                    renders: Rc::default(),
                });
                cx.new(|_| Panel {
                    index: panel,
                    shared: shared.clone(),
                    badge,
                    popup: None,
                    words: (0..3)
                        .map(|word| format!("panel {panel} word {word}"))
                        .collect(),
                    color: panel % COLORS.len(),
                    wide: panel % 2 == 0,
                    renders: Rc::default(),
                })
            })
            .collect();
        Page {
            panels,
            note,
            scroll: ScrollHandle::new(),
            rows: (0..4).map(|row| format!("row {row}")).collect(),
            renders: Rc::default(),
        }
    });
    cx.run_until_parked();
    window
}

/// What a frame painted and where its hitboxes are, in the order it paints.
#[derive(Debug, PartialEq)]
struct Painted {
    quads: Vec<(Bounds<ScaledPixels>, ContentMask<ScaledPixels>, Background)>,
    /// Each glyph's place, and the glyph: the same atlas tile is the same glyph.
    text: Vec<(Bounds<ScaledPixels>, ContentMask<ScaledPixels>, AtlasTile)>,

    hitboxes: Vec<Bounds<Pixels>>,
    /// Each dispatch node's parent, view, focus and listener count. Views and focus are told
    /// apart by the order they first appear in, since the windows have entities of their own.
    dispatch: Vec<(Option<usize>, Option<usize>, Option<usize>, usize)>,
    mouse_listeners: usize,
}

fn painted(window: &Window) -> Painted {
    let scene = &window.rendered_frame.scene;
    let mut quads: Vec<_> = scene.quads.iter().collect();
    quads.sort_by_key(|quad| quad.order);
    let mut text: Vec<_> = scene
        .monochrome_sprites
        .iter()
        .map(|sprite| {
            (
                sprite.order,
                sprite.bounds,
                sprite.content_mask,
                sprite.tile.clone(),
            )
        })
        .chain(scene.subpixel_sprites.iter().map(|sprite| {
            (
                sprite.order,
                sprite.bounds,
                sprite.content_mask,
                sprite.tile.clone(),
            )
        }))
        .collect();
    text.sort_by_key(|(order, ..)| *order);
    Painted {
        quads: quads
            .into_iter()
            .map(|quad| (quad.bounds, quad.content_mask, quad.background))
            .collect(),
        text: text
            .into_iter()
            .map(|(_, bounds, mask, tile)| (bounds, mask, tile))
            .collect(),
        hitboxes: window
            .rendered_frame
            .hitboxes
            .iter()
            .map(|hitbox| hitbox.bounds)
            .collect(),
        dispatch: {
            let mut views = Vec::new();
            let mut focus = Vec::new();
            fn order<T: PartialEq>(seen: &mut Vec<T>, item: T) -> usize {
                seen.iter()
                    .position(|known| *known == item)
                    .unwrap_or_else(|| {
                        seen.push(item);
                        seen.len() - 1
                    })
            }
            window
                .rendered_frame
                .dispatch_tree
                .shape()
                .into_iter()
                .map(|(parent, view, focus_id, listeners)| {
                    (
                        parent,
                        view.map(|view| order(&mut views, view)),
                        focus_id.map(|id| order(&mut focus, id)),
                        listeners,
                    )
                })
                .collect()
        },
        mouse_listeners: window
            .rendered_frame
            .mouse_listeners
            .iter()
            .filter(|listener| listener.is_some())
            .count(),
    }
}

/// One random change, made the same way in both windows.
#[derive(Clone, Debug)]
enum Change {
    /// A panel's word, changed and the panel notified.
    Word {
        panel: usize,
        word: usize,
        text: String,
    },
    /// A panel's color, changed and the panel notified.
    Color { panel: usize, color: usize },
    /// A panel's width, changed and the panel notified.
    Width { panel: usize },
    /// The data the panels show, changed and notified.
    Shared,
    /// A row of the page, changed and the page notified.
    Row { row: usize, text: String },
    /// A panel notified with nothing changed.
    Nothing { panel: usize },
    /// A badge's label, changed and the badge notified.
    Badge { panel: usize, text: String },
    /// The pointer moved, and then a panel notified so a frame is drawn either way.
    Pointer { x: f32, y: f32, panel: usize },
    /// The panels scrolled, without anything notified, and then another panel notified.
    Scroll { y: f32, panel: usize },
    /// A panel's popup shown or hidden, and the panel notified.
    Popup { panel: usize },
    /// What only popups show, changed and notified.
    Note,
}

impl Change {
    fn random(rng: &mut StdRng) -> Self {
        let panel = rng.random_range(0..6);
        match rng.random_range(0..11) {
            0 => Change::Word {
                panel,
                word: rng.random_range(0..3),
                text: format!("word {}", rng.random_range(0..1000)),
            },
            1 => Change::Color {
                panel,
                color: rng.random_range(0..COLORS.len()),
            },
            2 => Change::Width { panel },
            3 => Change::Shared,
            4 => Change::Row {
                row: rng.random_range(0..4),
                text: "x".repeat(rng.random_range(1..30)),
            },
            5 => Change::Badge {
                panel,
                text: format!("badge {}", rng.random_range(0..1000)),
            },
            6 => Change::Pointer {
                x: rng.random_range(0..600) as f32,
                y: rng.random_range(0..500) as f32,
                panel,
            },
            7 => Change::Scroll {
                y: rng.random_range(0..120) as f32,
                panel,
            },
            8 => Change::Popup { panel },
            9 => Change::Note,
            _ => Change::Nothing { panel },
        }
    }

    fn apply(&self, window: WindowHandle<Page>, cx: &mut TestAppContext) {
        if let Change::Pointer { x, y, panel } = *self {
            cx.update_window(AnyWindowHandle::from(window), |_, window, cx| {
                window.simulate_mouse_move(point(px(x), px(y)), cx)
            })
            .unwrap();
            return Change::Nothing { panel }.apply(window, cx);
        }
        window
            .update(cx, |page, _, cx| {
                let panel = |index: usize| page.panels[index].clone();
                match self.clone() {
                    Change::Word {
                        panel: index,
                        word,
                        text,
                    } => panel(index).update(cx, |panel, cx| {
                        panel.words[word] = text;
                        cx.notify();
                    }),
                    Change::Color {
                        panel: index,
                        color,
                    } => panel(index).update(cx, |panel, cx| {
                        panel.color = color;
                        cx.notify();
                    }),
                    Change::Width { panel: index } => panel(index).update(cx, |panel, cx| {
                        panel.wide = !panel.wide;
                        cx.notify();
                    }),
                    Change::Shared => {
                        let shared = page.panels[0].read(cx).shared.clone();
                        shared.update(cx, |shared, cx| {
                            shared.count += 1;
                            cx.notify();
                        })
                    }
                    Change::Row { row, text } => {
                        page.rows[row] = text;
                        cx.notify();
                    }
                    Change::Nothing { panel: index } => {
                        panel(index).update(cx, |_, cx| cx.notify())
                    }
                    Change::Pointer { .. } => unreachable!(),
                    Change::Scroll { y, panel: index } => {
                        page.scroll.set_offset(point(px(0.), px(-y)));
                        panel(index).update(cx, |_, cx| cx.notify())
                    }
                    Change::Popup { panel: index } => {
                        let note = page.note.clone();
                        panel(index).update(cx, |panel, cx| {
                            panel.popup = match panel.popup.take() {
                                Some(_) => None,
                                None => Some(cx.new(|_| PopupBody { note })),
                            };
                            cx.notify();
                        })
                    }
                    Change::Note => page.note.update(cx, |note, cx| {
                        note.count += 1;
                        cx.notify();
                    }),
                    Change::Badge { panel: index, text } => {
                        let badge = panel(index).read(cx).badge.clone();
                        badge.update(cx, |badge, cx| {
                            badge.label = text;
                            cx.notify();
                        })
                    }
                }
            })
            .unwrap();
    }
}

/// Draws both windows after the same change: one as an app would, the other from scratch.
fn draw_both(
    reusing: WindowHandle<Page>,
    fresh: WindowHandle<Page>,
    change: &Change,
    cx: &mut TestAppContext,
) {
    change.apply(reusing, cx);
    change.apply(fresh, cx);
    fresh.update(cx, |_, window, _| window.refresh()).unwrap();
    cx.run_until_parked();
    let reused = reusing.update(cx, |_, window, _| painted(window)).unwrap();
    let from_scratch = fresh.update(cx, |_, window, _| painted(window)).unwrap();
    assert_eq!(
        reused.mouse_listeners, from_scratch.mouse_listeners,
        "listeners after {change:?}"
    );
    if reused.dispatch != from_scratch.dispatch {
        for (index, (a, b)) in reused
            .dispatch
            .iter()
            .zip(&from_scratch.dispatch)
            .enumerate()
        {
            if a != b {
                panic!(
                    "dispatch node {index} after {change:?}: {a:?} vs {b:?}; lengths {} {}",
                    reused.dispatch.len(),
                    from_scratch.dispatch.len()
                );
            }
        }
        panic!(
            "dispatch lengths {} {}",
            reused.dispatch.len(),
            from_scratch.dispatch.len()
        );
    }
    if reused.quads != from_scratch.quads {
        let first = reused
            .quads
            .iter()
            .zip(&from_scratch.quads)
            .position(|(a, b)| a != b);
        panic!(
            "quads after {change:?}: {} vs {}, first differing {first:?}: {:?} vs {:?}",
            reused.quads.len(),
            from_scratch.quads.len(),
            first.map(|i| (&reused.quads[i].0, &reused.quads[i].2)),
            first.map(|i| (&from_scratch.quads[i].0, &from_scratch.quads[i].2)),
        );
    }
    assert_eq!(reused, from_scratch, "after {change:?}");
}

#[gpui::test]
fn random_changes_draw_what_drawing_from_scratch_draws(cx: &mut TestAppContext) {
    for seed in 0..8 {
        let mut rng = StdRng::seed_from_u64(seed);
        let reusing = open(cx);
        let fresh = open(cx);
        for _ in 0..40 {
            let change = Change::random(&mut rng);
            draw_both(reusing, fresh, &change, cx);
        }
    }
}

/// How many times each panel, then each badge, was rendered.
fn renders(window: WindowHandle<Page>, cx: &mut TestAppContext) -> (Vec<usize>, Vec<usize>) {
    window
        .update(cx, |page, _, cx| {
            page.panels
                .iter()
                .map(|panel| {
                    let panel = panel.read(cx);
                    (panel.renders.get(), panel.badge.read(cx).renders.get())
                })
                .unzip()
        })
        .unwrap()
}

#[gpui::test]
fn views_that_did_not_change_are_not_built_again(cx: &mut TestAppContext) {
    let window = open(cx);
    let before = renders(window, cx);

    // The page is built again to reach panel 2, but only panel 2 is.
    Change::Color { panel: 2, color: 3 }.apply(window, cx);
    cx.run_until_parked();
    let (panels, badges) = renders(window, cx);
    let built = |now: &[usize], then: &[usize]| -> Vec<usize> {
        now.iter().zip(then).map(|(now, then)| now - then).collect()
    };
    assert_eq!(built(&panels, &before.0), [0, 0, 1, 0, 0, 0]);
    assert_eq!(built(&badges, &before.1), [0, 0, 0, 0, 0, 0]);

    // Only badge 4 is: panel 4 and the page are drawn from last frame around it.
    let page_renders =
        |cx: &mut TestAppContext| window.update(cx, |page, _, _| page.renders.get()).unwrap();
    let (before, page_before) = (renders(window, cx), page_renders(cx));
    Change::Badge {
        panel: 4,
        text: "badge 9".into(),
    }
    .apply(window, cx);
    cx.run_until_parked();
    let (panels, badges) = renders(window, cx);
    assert_eq!(built(&panels, &before.0), [0; 6]);
    assert_eq!(built(&badges, &before.1), [0, 0, 0, 0, 1, 0]);
    assert_eq!(page_renders(cx) - page_before, 0);

    // A badge that needs more room has its panel built again, and the page, once each.
    let (before, page_before) = (renders(window, cx), page_renders(cx));
    Change::Badge {
        panel: 3,
        text: "a much longer badge".into(),
    }
    .apply(window, cx);
    cx.run_until_parked();
    let (panels, badges) = renders(window, cx);
    assert_eq!(built(&panels, &before.0)[3], 1);
    assert_eq!(built(&badges, &before.1), [0, 0, 0, 1, 0, 0]);
    assert_eq!(page_renders(cx) - page_before, 1);

    // The data every panel shows changed: every panel is built again, their badges aren't.
    let before = renders(window, cx);
    Change::Shared.apply(window, cx);
    cx.run_until_parked();
    let (panels, badges) = renders(window, cx);
    assert_eq!(built(&panels, &before.0), [1; 6]);
    assert_eq!(built(&badges, &before.1), [0; 6]);

    // Views that moved are built again where they are now.
    let before = renders(window, cx);
    Change::Width { panel: 0 }.apply(window, cx);
    cx.run_until_parked();
    let (panels, _) = renders(window, cx);
    let moved = built(&panels, &before.0);
    assert_eq!(moved[..2], [1, 1], "panel 1 moved over: {moved:?}");

    // A page reused whole, then built again, still reuses the panels inside it.
    cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))
        .unwrap();
    let before = renders(window, cx);
    Change::Row {
        row: 1,
        text: "x".into(),
    }
    .apply(window, cx);
    cx.run_until_parked();
    let (panels, badges) = renders(window, cx);
    assert_eq!(built(&panels, &before.0), [0; 6]);
    assert_eq!(built(&badges, &before.1), [0; 6]);
}

#[gpui::test]
fn turned_off_every_view_is_built_again(cx: &mut TestAppContext) {
    let window = open(cx);
    window
        .update(cx, |_, window, _| window.view_retention = false)
        .unwrap();
    let before = renders(window, cx);
    Change::Color { panel: 2, color: 3 }.apply(window, cx);
    cx.run_until_parked();
    let (panels, badges) = renders(window, cx);
    let built: Vec<_> = panels.iter().zip(&before.0).map(|(a, b)| a - b).collect();
    assert_eq!(built, [1; 6]);
    let built: Vec<_> = badges.iter().zip(&before.1).map(|(a, b)| a - b).collect();
    assert_eq!(built, [1; 6]);
}

/// How long a frame takes with views drawn from the last frame and without, for a page of 60
/// panels. Run it with `cargo test --release -p gpui-ce --lib retention_bench -- --ignored
/// --nocapture`.
#[gpui::test]
#[ignore = "a benchmark"]
fn retention_bench(cx: &mut TestAppContext) {
    const FRAMES: usize = 300;
    let scenarios: [(&str, fn(usize) -> Change); 4] = [
        ("a badge in a panel changes", |frame| Change::Badge {
            panel: frame % 60,
            text: format!("badge {}", frame % 10),
        }),
        ("a panel changes", |frame| Change::Color {
            panel: frame % 60,
            color: frame % COLORS.len(),
        }),
        ("a row of the page changes", |frame| Change::Row {
            row: frame % 4,
            text: format!("row {}", frame % 10),
        }),
        ("the pointer moves over hovered words", |frame| {
            Change::Pointer {
                x: (frame * 37 % 1200) as f32,
                y: (frame * 53 % 400) as f32 + 120.,
                panel: frame % 60,
            }
        }),
    ];
    for (name, change) in scenarios {
        let mut took = [std::time::Duration::ZERO; 2];
        for (index, retention) in [false, true].into_iter().enumerate() {
            let window = open_with(60, cx);
            window
                .update(cx, |_, window, _| window.view_retention = retention)
                .unwrap();
            for frame in 0..20 {
                change(frame).apply(window, cx);
                cx.run_until_parked();
            }
            let started = std::time::Instant::now();
            for frame in 0..FRAMES {
                change(frame).apply(window, cx);
                cx.run_until_parked();
            }
            took[index] = started.elapsed() / FRAMES as u32;
        }
        println!(
            "{name}: {:?} a frame built from scratch, {:?} drawn from the last frame, {:.1}x",
            took[0],
            took[1],
            took[0].as_secs_f64() / took[1].as_secs_f64()
        );
    }
}
