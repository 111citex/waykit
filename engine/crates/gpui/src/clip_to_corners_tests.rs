use crate::{
    self as gpui, Bounds, Context, IntoElement, MouseButton, Overflow, Pixels, Render,
    ScaledPixels, ScrollDelta, ScrollWheelEvent, TestAppContext, VisualContext as _, Window, div,
    point, prelude::*, px,
};
use std::{cell::RefCell, rc::Rc};

#[derive(Clone, Copy, Default)]
struct Setting {
    outer: Option<bool>,
    own: Option<bool>,
    scrolls: bool,
}

struct Page {
    setting: Setting,
    clicked: Rc<RefCell<Vec<usize>>>,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let clicked = self.clicked.clone();
        div().size_full().clip_to_corners(self.setting.outer).child(
            div()
                .id("box")
                .w(px(200.))
                .h(px(100.))
                .rounded(px(30.))
                .clip_to_corners(self.setting.own)
                .when(self.setting.scrolls, |this| {
                    this.overflow_y_scroll().smooth_scroll()
                })
                .children((0..20).map(|row| {
                    let clicked = clicked.clone();
                    div()
                        .id(row)
                        .flex_none()
                        .w(px(200.))
                        .h(px(25.))
                        .bg(gpui::red())
                        .on_click(move |_, _, _| clicked.borrow_mut().push(row))
                })),
        )
    }
}

/// What cuts the rows: each one's clips, as they're drawn.
fn clips(window: &Window, layers: bool) -> Vec<Vec<Bounds<ScaledPixels>>> {
    let mut scene = gpui::Scene::default();
    window.rendered_frame.scene.copy_for_rendering(&mut scene);
    if layers {
        // As the render thread moves them, without painting them again.
        assert!(!scene.scroll_layers.is_empty());
        for layer in &mut scene.scroll_layers {
            layer.live_offset = ScaledPixels(-6.);
        }
        scene.compose_scroll_layers();
    }
    let clips = |mask: &gpui::ContentMask<ScaledPixels>| {
        let clips = mask.clips.iter();
        clips
            .filter(|clip| clip.corner_radii.top_left.0 > 0.)
            .map(|clip| clip.bounds)
            .collect()
    };
    scene
        .quads
        .iter()
        .map(|quad| clips(&quad.content_mask))
        .collect()
}

fn is_cut(cx: &mut TestAppContext, setting: Setting) -> bool {
    let (_, cx) = cx.add_window_view(|_, _| Page {
        setting,
        clicked: Default::default(),
    });
    cx.run_until_parked();
    cx.update(|window, _| clips(window, false).iter().any(|clips| !clips.is_empty()))
}

#[gpui::test]
fn the_setting_is_taken_from_the_parent_unless_it_is_set(cx: &mut TestAppContext) {
    let (yes, no) = (Some(true), Some(false));
    for (outer, own, scrolls, wanted) in [
        (None, None, true, true),
        (None, None, false, false),
        (None, yes, false, true),
        (None, no, true, false),
        (no, None, true, false),
        (no, yes, true, true),
        (yes, None, false, true),
        (yes, no, true, false),
    ] {
        let setting = Setting {
            outer,
            own,
            scrolls,
        };
        assert_eq!(is_cut(cx, setting), wanted, "{outer:?} {own:?} {scrolls}");
    }
}

#[gpui::test]
fn the_corners_stay_where_they_are_while_rows_scroll(cx: &mut TestAppContext) {
    for layers in [false, true] {
        let (_, cx) = cx.add_window_view(|_, _| Page {
            setting: Setting {
                scrolls: true,
                ..Default::default()
            },
            clicked: Default::default(),
        });
        let window = cx.window_handle();
        cx.test_window(window).set_supports_scroll_layers(layers);
        let scale = cx.update(|window, _| window.scale_factor());
        for _ in 0..7 {
            cx.simulate_event(ScrollWheelEvent {
                position: point(px(100.), px(50.)),
                delta: ScrollDelta::Pixels(point(px(0.), px(-13.))),
                ..Default::default()
            });
            cx.run_until_parked();
            let found = cx.update(|window, _| clips(window, layers));
            assert!(
                found.iter().any(|clips| !clips.is_empty()),
                "layers {layers}"
            );
            for bounds in found.into_iter().flatten() {
                assert_eq!(bounds.origin, point(ScaledPixels(0.), ScaledPixels(0.)));
                assert_eq!(bounds.size.height, ScaledPixels(100. * scale));
            }
        }
    }
}

#[gpui::test]
fn what_is_cut_off_cannot_be_clicked(cx: &mut TestAppContext) {
    for (own, at_corner) in [(None, 0), (Some(false), 1)] {
        let clicked = Rc::new(RefCell::new(Vec::new()));
        let seen = clicked.clone();
        let (_, cx) = cx.add_window_view(|_, _| Page {
            setting: Setting {
                own,
                scrolls: true,
                ..Default::default()
            },
            clicked: seen,
        });
        let mut click = |x: f32, y: f32| {
            clicked.borrow_mut().clear();
            let at: gpui::Point<Pixels> = point(px(x), px(y));
            cx.simulate_mouse_down(at, MouseButton::Left, Default::default());
            cx.simulate_mouse_up(at, MouseButton::Left, Default::default());
            clicked.borrow().len()
        };
        for (x, y) in [(2., 2.), (198., 2.), (2., 98.), (198., 98.)] {
            assert_eq!(click(x, y), at_corner, "{own:?} {x} {y}");
        }
        for (x, y) in [(100., 2.), (2., 50.), (198., 50.), (100., 98.), (12., 12.)] {
            assert_eq!(click(x, y), 1, "{own:?} {x} {y}");
        }
    }
}

struct Nested;

impl Render for Nested {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let mut outer = div().w(px(100.)).h(px(100.)).rounded(px(30.));
        outer.style().overflow = gpui::PointRefinement {
            x: Some(Overflow::Hidden),
            y: Some(Overflow::Hidden),
        };
        outer.child(
            div()
                .w(px(100.))
                .h(px(60.))
                .rounded(px(20.))
                .overflow_hidden()
                .child(div().size_full().bg(gpui::red())),
        )
    }
}

#[gpui::test]
fn boxes_in_boxes_both_cut(cx: &mut TestAppContext) {
    let (_, cx) = cx.add_window_view(|_, _| Nested);
    cx.run_until_parked();
    let found = cx.update(|window, _| clips(window, false));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].len(), 2);
}
