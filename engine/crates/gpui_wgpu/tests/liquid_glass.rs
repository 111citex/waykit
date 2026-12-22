//! Glass cut into parts, most with a shader for one shape alone, looks as it does when all of it
//! is drawn at once.
#![cfg(feature = "test-support")]

use gpui::{BackdropFilter, Bounds, ContentMask, Corners, DevicePixels, PlatformHeadlessRenderer, Quad, RoundedClip, ScaledFilter, ScaledGlass, ScaledPixels, Scene, Size, hsla, point, size, solid_background};
use gpui_ce_wgpu::WgpuHeadlessRenderer;
use smallvec::smallvec;

const TARGET: Size<DevicePixels> = Size { width: DevicePixels(420), height: DevicePixels(300) };

fn bounds(x: f32, y: f32, width: f32, height: f32) -> Bounds<ScaledPixels> {
    Bounds { origin: point(ScaledPixels(x), ScaledPixels(y)), size: size(ScaledPixels(width), ScaledPixels(height)) }
}

fn picture(renderer: &mut WgpuHeadlessRenderer, glass: &ScaledGlass, blur: f32, all_at_once: bool) -> image::RgbaImage {
    let whole = ContentMask { bounds: bounds(0., 0., 420., 300.), ..Default::default() };
    let mut scene = Scene::default();
    for at in 0..42 {
        scene.insert_primitive(Quad { bounds: bounds(at as f32 * 10., 0., 10., 300.), content_mask: whole, background: solid_background(hsla((at * 7 % 42) as f32 / 42., 0.8, if at % 2 == 0 { 0.3 } else { 0.7 }, 1.)), ..Default::default() });
    }
    let mut mask = whole;
    if all_at_once {
        // Cuts nothing, but only the full shader knows cuts.
        mask.clips[0] = RoundedClip { bounds: bounds(-900., -900., 3000., 3000.), corner_radii: Corners::all(ScaledPixels(1.)), ..Default::default() };
    }
    scene.insert_primitive(BackdropFilter { bounds: bounds(10., 10., 400., 280.), content_mask: mask, filters: smallvec![ScaledFilter::Blur(ScaledPixels(blur))], opacity: 1., glass: Some(Box::new(*glass)), ..Default::default() });
    scene.finish();
    renderer.render_scene_to_image(&scene, TARGET).expect("a picture")
}

#[test]
fn parts_look_like_the_whole() {
    let mut renderer = WgpuHeadlessRenderer::new().expect("headless renderer");
    let all = [([50., 50., 120., 80.], 24., 0.6), ([200., 60., 50., 50.], 25., 0.), ([262., 70., 50., 50.], 25., 0.), ([60., 200., 280., 44.], 22., 0.)];
    for count in 1..=all.len() {
        for blur in [0., 9.] {
            for touch in [0., 1.] {
                let mut glass = ScaledGlass { lens: [26., 20., 0.7, 24.], look: [0.35, 1.2, 0.3, count as f32], tint: [1., 1., 1., 0.1], touch: [90., 80., 70., touch], ..Default::default() };
                for (at, (shape, radius, smoothing)) in all.iter().take(count).enumerate() {
                    glass.shapes[at] = *shape;
                    glass.corners[at] = [*radius, *smoothing, 1., 0.];
                }
                let parts = picture(&mut renderer, &glass, blur, false);
                // By the third time it's known that it stays as it is, so it has its map.
                let [_, mapped] = [(); 2].map(|()| picture(&mut renderer, &glass, blur, false));
                let whole = picture(&mut renderer, &glass, blur, true);
                for (way, drawn) in [("parts", &parts), ("map", &mapped)] {
                    let most = drawn.pixels().zip(whole.pixels()).map(|(a, b)| (0..4).map(|at| a.0[at].abs_diff(b.0[at])).max().unwrap()).max().unwrap();
                    println!("{count} shapes, blur {blur}, touch {touch}, {way}: off by at most {most}");
                    assert!(most <= 3, "{count} shapes, blur {blur}, {way}: off by {most}");
                }
                assert!(parts.get_pixel(110, 90).0 != picture(&mut renderer, &ScaledGlass { tint: [0., 0., 0., 1.], ..glass }, blur, false).get_pixel(110, 90).0, "the glass is there");
            }
        }
    }
}
