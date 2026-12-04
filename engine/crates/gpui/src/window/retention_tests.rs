//! A window that reuses what it drew last frame must draw exactly what it would draw from scratch.
//!
//! Two windows hold the same page and go through the same random changes. One draws as an app
//! would. The other is refreshed before every frame, so it draws every view from scratch. After
//! every frame, both must have painted the same shapes and text in the same places, and left the
//! same hitboxes.

use super::*;
use crate::{
    self as gpui, Context, Entity, IntoElement, ParentElement, Render, Styled, TestAppContext,
    WindowHandle, div, hsla, prelude::*, px,
};
use rand::{Rng as _, SeedableRng as _, rngs::StdRng};

const COLORS: [Hsla; 4] = [
    hsla(0.0, 0.0, 0.2, 1.0),
    hsla(0.6, 0.7, 0.5, 1.0),
    hsla(0.3, 0.6, 0.4, 1.0),
    hsla(0.0, 0.8, 0.6, 0.5),
];

/// Data several panels show, without being views themselves.
struct Shared {
    count: usize,
}

/// A view inside the page.
struct Panel {
    shared: Entity<Shared>,
    words: Vec<String>,
    color: usize,
    wide: bool,
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.shared.read(cx).count;
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .w(px(if self.wide { 220. } else { 160. }))
            .bg(COLORS[self.color])
            .child(format!("shared {count}"))
            .children(self.words.iter().enumerate().map(|(index, word)| {
                div()
                    .id(index)
                    .h(px(14.))
                    .bg(COLORS[(self.color + index) % COLORS.len()])
                    .child(word.clone())
            }))
    }
}

/// The window's view: rows of its own, and panels that are views of their own.
struct Page {
    panels: Vec<Entity<Panel>>,
    rows: Vec<String>,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .children(self.rows.iter().enumerate().map(|(index, row)| {
                div()
                    .id(("row", index))
                    .h(px(16.))
                    .bg(COLORS[index % COLORS.len()])
                    .child(row.clone())
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .children(self.panels.iter().cloned()),
            )
    }
}

fn open(cx: &mut TestAppContext) -> WindowHandle<Page> {
    let window = cx.add_window(|_, cx| {
        let shared = cx.new(|_| Shared { count: 0 });
        let panels = (0..6)
            .map(|panel| {
                cx.new(|_| Panel {
                    shared: shared.clone(),
                    words: (0..3).map(|word| format!("panel {panel} word {word}")).collect(),
                    color: panel % COLORS.len(),
                    wide: panel % 2 == 0,
                })
            })
            .collect();
        Page {
            panels,
            rows: (0..4).map(|row| format!("row {row}")).collect(),
        }
    });
    cx.run_until_parked();
    window
}

/// What a frame painted and where its hitboxes are, in the order it paints.
#[derive(Debug, PartialEq)]
struct Painted {
    quads: Vec<(Bounds<ScaledPixels>, ContentMask<ScaledPixels>, Background)>,
    text: Vec<(Bounds<ScaledPixels>, ContentMask<ScaledPixels>)>,
    hitboxes: Vec<Bounds<Pixels>>,
}

fn painted(window: &Window) -> Painted {
    let scene = &window.rendered_frame.scene;
    let mut quads: Vec<_> = scene.quads.iter().collect();
    quads.sort_by_key(|quad| quad.order);
    let mut text: Vec<_> = scene
        .monochrome_sprites
        .iter()
        .map(|sprite| (sprite.order, sprite.bounds, sprite.content_mask))
        .chain(
            scene
                .subpixel_sprites
                .iter()
                .map(|sprite| (sprite.order, sprite.bounds, sprite.content_mask)),
        )
        .collect();
    text.sort_by_key(|(order, ..)| *order);
    Painted {
        quads: quads
            .into_iter()
            .map(|quad| (quad.bounds, quad.content_mask, quad.background))
            .collect(),
        text: text
            .into_iter()
            .map(|(_, bounds, mask)| (bounds, mask))
            .collect(),
        hitboxes: window
            .rendered_frame
            .hitboxes
            .iter()
            .map(|hitbox| hitbox.bounds)
            .collect(),
    }
}

/// One random change, made the same way in both windows.
#[derive(Clone, Debug)]
enum Change {
    /// A panel's word, changed and the panel notified.
    Word { panel: usize, word: usize, text: String },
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
}

impl Change {
    fn random(rng: &mut StdRng) -> Self {
        let panel = rng.random_range(0..6);
        match rng.random_range(0..6) {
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
            _ => Change::Nothing { panel },
        }
    }

    fn apply(&self, window: WindowHandle<Page>, cx: &mut TestAppContext) {
        window
            .update(cx, |page, _, cx| {
                let panel = |index: usize| page.panels[index].clone();
                match self.clone() {
                    Change::Word { panel: index, word, text } => {
                        panel(index).update(cx, |panel, cx| {
                            panel.words[word] = text;
                            cx.notify();
                        })
                    }
                    Change::Color { panel: index, color } => {
                        panel(index).update(cx, |panel, cx| {
                            panel.color = color;
                            cx.notify();
                        })
                    }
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
    fresh
        .update(cx, |_, window, _| window.refresh())
        .unwrap();
    cx.run_until_parked();
    let reused = reusing
        .update(cx, |_, window, _| painted(window))
        .unwrap();
    let from_scratch = fresh.update(cx, |_, window, _| painted(window)).unwrap();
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
