//! The picture of a drag's label, for outside of the window.

use crate::{
    App, AvailableSpace, Bounds, ContentMask, DevicePixels, DragImage, IntoElement as _, Pixels,
    Point, Quad, RenderImage, ScaledPixels, Scene, Size, Window, point, px, size, solid_background,
};
use anyhow::{Context as _, Result};
use image::{Frame, RgbaImage, imageops};
use std::{mem, sync::Arc};

/// Room around the label for its shadow.
const MARGIN: Pixels = px(24.);

/// The label of a drag as it was when the drag started. It's drawn away from the window's edges,
/// which would cut it off by the time that its picture is needed.
pub(crate) struct DragLabelScene {
    scene: Scene,
    size: Size<Pixels>,
    cursor_offset: Point<Pixels>,
    scale: f32,
}

impl Window {
    /// Draws the label of the drag that just started for its picture, if it could leave the window.
    /// That replaces the label on the screen, for this one frame.
    pub(crate) fn draw_drag_label_scene(&mut self, cx: &mut App) -> bool {
        let Some(drag) = cx.active_drag.as_ref() else {
            self.drag_label_scene = None;
            return false;
        };
        if self.drag_label_scene.is_some() || drag.external_payload_source.is_none() {
            return false;
        }
        let mut element = drag.view.clone().into_any_element();
        let cursor_offset = drag.cursor_offset;
        let label = element.layout_as_root(AvailableSpace::min_size(), self, cx);
        let first_hitbox = self.next_frame.hitboxes.len();
        element.prepaint_at(point(MARGIN, MARGIN), self, cx);
        self.next_frame.hitboxes.truncate(first_hitbox);
        self.drag_label_to_paint = Some((element, label, cursor_offset));
        true
    }

    /// Paints what [`Self::draw_drag_label_scene`] prepared.
    pub(crate) fn paint_drag_label_scene(&mut self, cx: &mut App) {
        let Some((mut element, label, cursor_offset)) = self.drag_label_to_paint.take() else {
            return;
        };
        let outer = mem::take(&mut self.next_frame.scene);
        element.paint(self, cx);
        let scene = mem::replace(&mut self.next_frame.scene, outer);
        self.drag_label_scene = Some(DragLabelScene {
            scene,
            size: label + size(MARGIN * 2., MARGIN * 2.),
            cursor_offset,
            scale: self.scale_factor(),
        });
        // The label itself comes with the next one.
        self.on_next_frame(|window, _| window.refresh());
    }

    /// The picture of the label of the drag in progress.
    pub(crate) fn drag_label_picture(&self) -> Result<DragImage> {
        let label = self
            .drag_label_scene
            .as_ref()
            .context("no label was drawn")?;
        let window = self.viewport_size;
        let pixels = |length: Pixels, most: Pixels| {
            let length = (f32::from(length) * label.scale).ceil();
            DevicePixels(length.min((f32::from(most) * label.scale).floor()) as i32)
        };
        let size = size(
            pixels(label.size.width, window.width),
            pixels(label.size.height, window.height),
        );
        let on = |white: f32| {
            let all = Bounds::new(
                Point::default(),
                size.map(|length| ScaledPixels(length.0 as f32)),
            );
            let mut scene = Scene::default();
            scene.insert_primitive(Quad {
                bounds: all,
                content_mask: ContentMask {
                    bounds: all,
                    ..Default::default()
                },
                background: solid_background(crate::hsla(0., 0., white, 1.)),
                ..Default::default()
            });
            scene.replay(0..label.scene.len(), &label.scene);
            scene.finish();
            self.platform_window.render_picture(&scene, size)
        };
        let bgra = see_through(&on(0.)?, &on(1.)?);
        let mut picture = RgbaImage::from_raw(size.width.0 as u32, size.height.0 as u32, bgra)
            .context("the picture has another size")?;

        // Wayland takes whole scales, so that a fractional one is drawn at the next whole one.
        let scale = label.scale.ceil().max(1.) as u32;
        let whole = |length: u32| {
            let logical = (length as f32 / label.scale).ceil() as u32;
            logical.max(1) * scale
        };
        if label.scale != scale as f32 {
            let (width, height) = (whole(picture.width()), whole(picture.height()));
            picture = imageops::resize(&picture, width, height, imageops::FilterType::Triangle);
        } else if picture.width() % scale != 0 || picture.height() % scale != 0 {
            let mut padded = RgbaImage::new(whole(picture.width()), whole(picture.height()));
            imageops::replace(&mut padded, &picture, 0, 0);
            picture = padded;
        }
        Ok(DragImage {
            image: Arc::new(RenderImage::new(vec![Frame::new(picture)])),
            scale,
            hotspot: label.cursor_offset + point(MARGIN, MARGIN),
        })
    }
}

/// What's the same on black and on white, as BGRA that isn't multiplied by its alpha. What the
/// window's own alpha would be depends on its surface, and text on it may be drawn by subpixels.
fn see_through(on_black: &[u8], on_white: &[u8]) -> Vec<u8> {
    on_black
        .chunks_exact(4)
        .zip(on_white.chunks_exact(4))
        .flat_map(|(black, white)| {
            let shown: i32 = (0..3)
                .map(|ix| i32::from(white[ix]) - i32::from(black[ix]))
                .sum();
            let alpha = (255. - shown as f32 / 3.).clamp(0., 255.);
            let color = |ix: usize| {
                if alpha < 1. {
                    0
                } else {
                    (f32::from(black[ix]) * 255. / alpha).round().min(255.) as u8
                }
            };
            [color(2), color(1), color(0), alpha.round() as u8]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        self as gpui, AnyDrag, AnyView, AppContext as _, Context, ExternalDragPayload,
        FileDragPaths, InputEvent as _, InteractiveElement as _, IntoElement, MouseButton,
        MouseDownEvent, MouseMoveEvent, ParentElement as _, PlatformInput, Render, ScrollDelta,
        ScrollHandle, ScrollWheelEvent, StatefulInteractiveElement as _, Styled as _,
        TestAppContext, VisualContext as _, div,
    };
    use std::path::PathBuf;

    #[test]
    fn how_see_through_a_pixel_is_comes_from_black_and_white() {
        let over = |color: [f32; 3], alpha: f32, behind: f32| {
            let mix = |part: f32| ((part * alpha + behind * (1. - alpha)) * 255.).round() as u8;
            [mix(color[0]), mix(color[1]), mix(color[2]), 255]
        };
        for alpha in [0., 0.25, 0.6, 1.] {
            let color = [0.2, 0.5, 0.9];
            let found = see_through(&over(color, alpha, 0.), &over(color, alpha, 1.));
            assert!((f32::from(found[3]) - alpha * 255.).abs() <= 1.);
            if alpha > 0. {
                for (found, wanted) in found.iter().zip([0.9, 0.5, 0.2]) {
                    assert!((f32::from(*found) - wanted * 255.).abs() <= 4., "{alpha}");
                }
            }
        }
    }

    /// Has a box to drag, and something to scroll that no scroll bar was added to.
    struct Page {
        scroll: ScrollHandle,
    }

    struct Label;

    impl Render for Label {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(60.)).h(px(20.)).bg(crate::red())
        }
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(
                    div()
                        .id("file")
                        .size(px(40.))
                        .on_drag_alt(|_, cursor_style, _, cx| {
                            let label: AnyView = cx.new(|_| Label).into();
                            let mut drag = AnyDrag::new(PathBuf::from("/tmp/file"), label);
                            drag.cursor_offset = point(px(-12.), px(-8.));
                            drag.cursor_style = cursor_style;
                            drag.external_payload(|_, _| {
                                let path = (PathBuf::from("/tmp/file"), false);
                                Some(ExternalDragPayload::Files(FileDragPaths::new([path])))
                            })
                        }),
                )
                .child(
                    div()
                        .id("scrolls")
                        .w(px(100.))
                        .h(px(50.))
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .child(div().h(px(500.))),
                )
        }
    }

    fn mouse_move(x: f32, y: f32) -> PlatformInput {
        MouseMoveEvent {
            position: point(px(x), px(y)),
            pressed_button: Some(MouseButton::Left),
            modifiers: Default::default(),
        }
        .to_platform_input()
    }

    #[gpui::test]
    fn the_picture_is_whole_even_though_the_drag_is_at_the_edge(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Page {
            scroll: ScrollHandle::new(),
        });
        let window = cx.window_handle();
        cx.test_window(window).set_start_external_drag_result(true);
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            let down = MouseDownEvent {
                position: point(px(1.), px(1.)),
                button: MouseButton::Left,
                modifiers: Default::default(),
                click_count: 1,
                first_mouse: false,
            };
            window.dispatch_event(down.to_platform_input(), cx);
            window.dispatch_event(mouse_move(1., 10.), cx);
            assert!(cx.active_drag.is_some());
            let drawn = |window: &Window| {
                let red: Vec<_> = window.rendered_frame.scene.quads.iter().collect();
                red.len()
            };
            let before = drawn(window);
            // Drawn for the picture first, and on the screen from the next frame on.
            window.draw(cx).clear(cx);
            assert!(window.drag_label_scene.is_some());
            assert_eq!(drawn(window), before);
            window.draw(cx).clear(cx);
            assert_eq!(drawn(window), before + 1);

            let image = window.drag_label_picture().unwrap();
            let scale = window.scale_factor();
            assert_eq!(image.scale as f32, scale.ceil());
            assert_eq!(image.hotspot, point(MARGIN - px(12.), MARGIN - px(8.)));
            let size = image.image.size(0);
            let pixels = image.image.as_bytes(0).unwrap();
            let mut seen = 0;
            for pixel in pixels.chunks_exact(4) {
                match pixel {
                    [0, 0, 255, 255] => seen += 1,
                    other => assert_eq!(other[3], 0, "nothing else is drawn"),
                }
            }
            let side = |length: f32| (length * scale).ceil() as i32;
            assert_eq!(seen, side(60.) * side(20.));
            assert_eq!(size.width.0, side(60. + 48.));
            assert_eq!(size.height.0, side(20. + 48.));

            window.dispatch_event(mouse_move(-1., 10.), cx);
            assert!(cx.active_drag.is_none());
            window.draw(cx).clear(cx);
            assert!(window.drag_label_scene.is_none());
        });
        assert_eq!(cx.test_window(window).external_drag_files().len(), 1);
    }

    #[gpui::test]
    fn something_scrolls_without_a_scroll_bar(cx: &mut TestAppContext) {
        let scroll = ScrollHandle::new();
        let handle = scroll.clone();
        let (_, cx) = cx.add_window_view(|_, _| Page { scroll: handle });
        let wheel = ScrollWheelEvent {
            position: point(px(50.), px(60.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(-30.))),
            ..Default::default()
        };
        cx.simulate_event(wheel);
        assert_eq!(scroll.offset().y, px(-30.));
        // Nothing is drawn for it, either.
        cx.update(|window, _| assert!(window.rendered_frame.scene.quads.is_empty()));
    }
}
