//! Liquid glass: drag any piece of it. The two drops flow into each other when they're close, and
//! the sliders change how the glass is. A picture's path, if given, is what's behind.

use std::path::PathBuf;
use waykit::{
    App, Bounds, Context, Div, FontWeight, Glass, GlassShape, IntoElement, MouseButton, MouseMoveEvent, Pixels, Point, Render, Theme, Window, WindowBounds, WindowOptions, application, canvas,
    components::{Slider, Toggle},
    div, hsla, img, linear_color_stop, linear_gradient, point, prelude::*, px, rgb, rgba, size,
};

struct Piece {
    at: Point<Pixels>,
    size: (f32, f32),
    radius: f32,
    /// Pieces of the same group are one piece of glass.
    group: usize,
}

struct Demo {
    picture: Option<PathBuf>,
    pieces: Vec<Piece>,
    dragged: Option<(usize, Point<Pixels>)>,
    pointer: Point<Pixels>,
    /// How much it glows under the pointer.
    touch: f32,
    glass: Glass,
    is_regular: bool,
}

const LENS: usize = 0;
const DROPS: usize = 1;
const BAR: usize = 2;

impl Demo {
    fn set_kind(&mut self, is_regular: bool) {
        self.is_regular = is_regular;
        self.glass = if is_regular { Glass::regular(true) } else { Glass::clear() };
    }

    fn glass(&self, group: usize) -> Glass {
        let on_it = self.dragged.is_some_and(|(at, _)| self.pieces[at].group == group);
        Glass { touch: on_it.then_some((self.pointer, self.touch)), ..self.glass }
    }

    fn piece(&self, at: usize, cx: &mut Context<Self>) -> Div {
        let piece = &self.pieces[at];
        div().absolute().left(piece.at.x).top(piece.at.y).w(px(piece.size.0)).h(px(piece.size.1)).flex().items_center().justify_center().text_color(rgb(0xffffff)).font_weight(FontWeight::SEMIBOLD).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                this.dragged = Some((at, event.position - this.pieces[at].at));
                this.pointer = event.position;
                this.touch = 0.;
                cx.notify();
            }),
        )
    }

    fn setting(&self, name: &'static str, value: f32, most: f32, cx: &mut Context<Self>, set: fn(&mut Glass, f32)) -> Div {
        div().flex().items_center().gap(px(12.)).child(div().w(px(72.)).child(name)).child(div().flex_1().min_w_0().child(Slider::new(name, value).range(0., most).on_change(cx.processor(move |this: &mut Self, value: f32, _, cx| {
            set(&mut this.glass, value);
            cx.notify();
        }))))
    }
}

/// Something with colors, edges and text for the glass to bend.
fn scene() -> Div {
    let words = "Liquid glass bends what is behind it. الزجاج السائل يحني ما خلفه. ";
    div()
        .size_full()
        .bg(linear_gradient(160., linear_color_stop(hsla(0.62, 0.75, 0.32, 1.), 0.), linear_color_stop(hsla(0.93, 0.7, 0.5, 1.), 1.)))
        .children((0..7).map(|at| {
            let hue = (at as f32 * 0.137) % 1.;
            let (x, y, across) = ((at * 211 % 1000) as f32, (at * 157 % 640) as f32, 130. + (at * 53 % 150) as f32);
            div().absolute().left(px(x)).top(px(y)).size(px(across)).rounded_full().bg(hsla(hue, 0.85, 0.58, 1.))
        }))
        .child(div().absolute().inset_0().p(px(40.)).text_size(px(26.)).line_height(px(40.)).font_weight(FontWeight::BOLD).text_color(rgb(0xffffff)).child(words.repeat(30)))
}

impl Render for Demo {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The glow comes and goes softly.
        let wanted = if self.dragged.is_some() { 1. } else { 0. };
        if (self.touch - wanted).abs() > 0.01 {
            self.touch += (wanted - self.touch) * 0.16;
            window.request_animation_frame();
        }
        let groups: Vec<_> = [LENS, DROPS, BAR]
            .map(|group| {
                let shapes: Vec<_> = self.pieces.iter().filter(|piece| piece.group == group).map(|piece| GlassShape { bounds: Bounds::new(piece.at, size(px(piece.size.0), px(piece.size.1))), corner_radius: px(piece.radius), corner_smoothing: 1. }).collect();
                (shapes, self.glass(group))
            })
            .into();
        let glass = canvas(|_, _, _| {}, move |_, _, window, _| groups.iter().for_each(|(shapes, glass)| window.paint_glass(shapes, *glass))).absolute().inset_0();
        let behind = match &self.picture {
            Some(picture) => div().size_full().child(img(picture.clone()).size_full().object_fit(gpui::ObjectFit::Cover)),
            None => scene(),
        };
        let look = self.glass;
        div()
            .size_full()
            .relative()
            .overflow_hidden()
            .text_size(px(15.))
            .child(behind)
            .child(glass)
            .child(self.piece(0, cx))
            .child(self.piece(1, cx).text_size(px(26.)).child("+"))
            .child(self.piece(2, cx).text_size(px(26.)).child("−"))
            .child(self.piece(3, cx).gap(px(34.)).children(["Library", "Albums", "Search"]))
            .child(
                div().absolute().right(px(16.)).bottom(px(16.)).w(px(330.)).p(px(16.)).rounded(px(22.)).rounded_smoothing(1.).bg(rgba(0x101012e6)).text_color(rgb(0xffffff)).flex().flex_col().gap(px(10.)).occlude()
                    .child(div().flex().items_center().justify_between().child("Readable (regular)").child(Toggle::new("regular", self.is_regular).on_change(cx.processor(|this: &mut Self, on: bool, _, cx| {
                        this.set_kind(on);
                        cx.notify();
                    }))))
                    .child(self.setting("Bend", look.bend.into(), 80., cx, |glass, value| glass.bend = px(value)))
                    .child(self.setting("Edge", look.edge.into(), 60., cx, |glass, value| glass.edge = px(value.max(1.))))
                    .child(self.setting("Blur", look.blur.into(), 30., cx, |glass, value| glass.blur = px(value)))
                    .child(self.setting("Light", look.light, 1., cx, |glass, value| glass.light = value))
                    .child(self.setting("Fringe", look.fringe, 1., cx, |glass, value| glass.fringe = value))
                    .child(self.setting("Melt", look.melt.into(), 80., cx, |glass, value| glass.melt = px(value))),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.pointer = event.position;
                if let Some((at, held)) = this.dragged {
                    this.pieces[at].at = event.position - held;
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.dragged = None;
                cx.notify();
            }))
    }
}

fn main() {
    let picture = std::env::args_os().nth(1).map(PathBuf::from);
    application().run(move |cx: &mut App| {
        Theme::black().apply(cx);
        let bounds = Bounds::centered(None, size(px(1100.), px(720.)), cx);
        cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), app_id: Some("liquid-glass".into()), ..Default::default() }, |_, cx| {
            let piece = |x, y, size, radius, group| Piece { at: point(px(x), px(y)), size, radius, group };
            cx.new(|_| Demo {
                picture,
                pieces: vec![piece(90., 180., (280., 180.), 46., LENS), piece(470., 220., (84., 84.), 42., DROPS), piece(564., 236., (84., 84.), 42., DROPS), piece(300., 40., (380., 62.), 31., BAR)],
                dragged: None,
                pointer: Point::default(),
                touch: 0.,
                glass: Glass::clear(),
                is_regular: false,
            })
        })
        .expect("a window could not be opened");
    });
}
