use waykit::{
    App, Context, IntoElement, Render, Window, WindowOptions, application, div, prelude::*,
};

struct Hello;

impl Render for Hello {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child("Hello from waykit")
    }
}

fn main() {
    application().run(|cx: &mut App| {
        cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| Hello))
            .expect("a window could not be opened");
    });
}
