//! Tests for zooming a window and for its pixel mode.

use super::*;
use crate::{
    Context, InteractiveElement, MouseButton, MouseDownEvent, ParentElement, Render, Styled,
    TestAppContext, div, px,
};

struct Target {
    presses: Rc<Cell<usize>>,
}

impl Render for Target {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let presses = self.presses.clone();
        div().size_full().child(
            div()
                .absolute()
                .left(px(40.))
                .top(px(40.))
                .size(px(20.))
                .on_mouse_down(MouseButton::Left, move |_, _, _| {
                    presses.set(presses.get() + 1)
                }),
        )
    }
}

/// Presses at `at`, in the desktop's pixels.
fn press(window: &mut Window, at: Point<Pixels>, cx: &mut App) {
    window.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position: at,
            click_count: 1,
            ..Default::default()
        }),
        cx,
    );
}

#[gpui::test]
fn a_zoomed_window_is_bigger_and_takes_presses_where_things_are_shown(cx: &mut TestAppContext) {
    let presses = Rc::new(Cell::new(0));
    let window = cx.add_window({
        let presses = presses.clone();
        move |_, _| Target { presses }
    });
    let (system_scale, viewport) = window
        .update(cx, |_, window, _| {
            (window.scale_factor(), window.viewport_size())
        })
        .unwrap();

    let any = window.into();
    cx.update_window(any, |_, window, cx| {
        window.set_zoom(2., cx);
        assert_eq!(window.scale_factor(), system_scale * 2.);
        // Half as many of its pixels fit.
        assert_eq!(window.viewport_size(), viewport.map(|length| length / 2.));
    })
    .unwrap();
    cx.run_until_parked();
    // The box at 40 to 60 is shown at 80 to 120 of the desktop's pixels.
    cx.update_window(any, |_, window, cx| {
        press(window, point(px(50.), px(50.)), cx)
    })
    .unwrap();
    assert_eq!(
        presses.get(),
        0,
        "a press where the box was before zooming missed it"
    );
    cx.update_window(any, |_, window, cx| {
        press(window, point(px(100.), px(100.)), cx)
    })
    .unwrap();
    assert_eq!(presses.get(), 1);

    cx.update_window(any, |_, window, cx| {
        window.set_zoom(1., cx);
        assert_eq!(window.viewport_size(), viewport);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(any, |_, window, cx| {
        press(window, point(px(50.), px(50.)), cx)
    })
    .unwrap();
    assert_eq!(presses.get(), 2);
}

#[gpui::test]
fn physical_pixels_ignore_the_desktops_scale(cx: &mut TestAppContext) {
    let window = cx.add_window(|_, _| Target {
        presses: Rc::default(),
    });
    window
        .update(cx, |_, window, cx| {
            window.set_scale_factor(2.);
            let viewport = window.viewport_size();
            window.set_pixel_mode(PixelMode::Physical, cx);
            // Each of its pixels is one of the screen's, so twice as many fit.
            assert_eq!(window.scale_factor(), 1.);
            assert_eq!(window.from_system(), 2.);
            window.set_pixel_mode(PixelMode::Logical, cx);
            assert_eq!(window.scale_factor(), 2.);
            assert_eq!(window.viewport_size(), viewport);
        })
        .unwrap();
}

#[gpui::test]
fn the_apps_zoom_reaches_every_window_and_stays_in_bounds(cx: &mut TestAppContext) {
    let window = cx.add_window(|_, _| Target {
        presses: Rc::default(),
    });
    cx.update(|cx| cx.set_zoom(1.5));
    window
        .update(cx, |_, window, _| assert_eq!(window.zoom(), 1.5))
        .unwrap();
    cx.update(|cx| cx.set_zoom(100.));
    assert_eq!(cx.update(|cx| cx.zoom()), 5.);
    cx.update(|cx| cx.set_zoom(f32::NAN));
    assert_eq!(cx.update(|cx| cx.zoom()), 1.);
}

#[gpui::test]
fn zooming_the_app_from_inside_a_window_zooms_that_window(cx: &mut TestAppContext) {
    let window = cx.add_window(|_, _| Target {
        presses: Rc::default(),
    });
    let any = window.into();
    // Like a button in the window: it's busy handling the click while the zoom changes.
    cx.update_window(any, |_, _, cx| {
        cx.set_zoom(2.);
        cx.set_pixel_mode(PixelMode::Physical);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(any, |_, window, _| {
        assert_eq!(window.zoom(), 2.);
        assert_eq!(window.pixel_mode(), PixelMode::Physical);
    })
    .unwrap();
}
