//! Boxes drawn by the light shaders look as they do from the one that can draw every box.
#![cfg(feature = "test-support")]

use gpui::{
    Bounds, ContentMask, Corners, DevicePixels, Edges, Hsla, PlatformHeadlessRenderer, Quad, QuadWeight, RoundedClip,
    ScaledPixels, Scene, Size, hsla, point, size, solid_background,
};
use gpui_ce_wgpu::WgpuHeadlessRenderer;

const TARGET: Size<DevicePixels> = Size { width: DevicePixels(160), height: DevicePixels(120) };

fn bounds(x: f32, y: f32, width: f32, height: f32) -> Bounds<ScaledPixels> {
    Bounds { origin: point(ScaledPixels(x), ScaledPixels(y)), size: size(ScaledPixels(width), ScaledPixels(height)) }
}

/// Cuts nothing, but only the full shader knows round cuts.
fn drawn_in_full(mut quad: Quad) -> Quad {
    quad.content_mask.clips[0] =
        RoundedClip { bounds: bounds(-900., -900., 2000., 2000.), corner_radii: Corners::all(ScaledPixels(1.)), ..Default::default() };
    assert_eq!(quad.weight(), QuadWeight::Full);
    quad
}

fn picture(renderer: &mut WgpuHeadlessRenderer, quad: Quad) -> image::RgbaImage {
    let mut scene = Scene::default();
    scene.insert_primitive(Quad {
        bounds: bounds(0., 0., 160., 120.),
        content_mask: ContentMask { bounds: bounds(0., 0., 160., 120.), ..Default::default() },
        background: solid_background(hsla(0.6, 0.5, 0.8, 1.)),
        ..Default::default()
    });
    scene.insert_primitive(quad);
    scene.finish();
    renderer.render_scene_to_image(&scene, TARGET).expect("a picture")
}

#[test]
fn light_boxes_look_like_full_ones() {
    let mut renderer = WgpuHeadlessRenderer::new().expect("headless renderer");
    let corners = |a: f32, b: f32, c: f32, d: f32| Corners {
        top_left: ScaledPixels(a),
        top_right: ScaledPixels(b),
        bottom_right: ScaledPixels(c),
        bottom_left: ScaledPixels(d),
    };
    let edges = |a: f32, b: f32, c: f32, d: f32| Edges {
        top: ScaledPixels(a),
        right: ScaledPixels(b),
        bottom: ScaledPixels(c),
        left: ScaledPixels(d),
    };
    let fills: [Hsla; 3] = [hsla(0.1, 0.8, 0.4, 1.), hsla(0.1, 0.8, 0.4, 0.5), hsla(0., 0., 0., 0.)];
    let lines: [Hsla; 2] = [hsla(0.9, 0.9, 0.3, 1.), hsla(0.9, 0.9, 0.3, 0.4)];
    let (mut worst, mut wrong, mut seen) = (0, Vec::new(), std::collections::HashMap::new());
    for radii in [corners(0., 0., 0., 0.), corners(16., 16., 16., 16.), corners(20., 20., 0., 0.), corners(6., 14., 22., 10.), corners(30., 30., 30., 30.), corners(12.5, 12.5, 12.5, 12.5)] {
        for smoothing in [0., 0.6, 1.] {
            for widths in [edges(0., 0., 0., 0.), edges(1., 1., 1., 1.), edges(3., 3., 3., 3.), edges(2., 0., 0., 0.), edges(1., 2., 3., 4.)] {
                for cut in [bounds(0., 0., 160., 120.), bounds(24., 18., 70., 60.)] {
                    for fill in fills {
                        for line in lines {
                            let quad = Quad {
                                bounds: bounds(12., 9., 131., 90.),
                                content_mask: ContentMask { bounds: cut, ..Default::default() },
                                background: solid_background(fill),
                                border_color: solid_background(line),
                                corner_radii: radii,
                                border_widths: widths,
                                corner_smoothing: smoothing,
                                ..Default::default()
                            };
                            *seen.entry(format!("{:?}", quad.weight())).or_insert(0) += 1;
                            if quad.weight() == QuadWeight::Full {
                                continue;
                            }
                            let (light, full) = (picture(&mut renderer, quad), picture(&mut renderer, drawn_in_full(quad)));
                            let (mut most, mut place, mut count) = (0, (0, 0), 0);
                            for (x, y, a) in light.enumerate_pixels() {
                                let b = full.get_pixel(x, y);
                                let off = (0..4).map(|at| a.0[at].abs_diff(b.0[at])).max().unwrap();
                                count += usize::from(off > 12);
                                if off > most {
                                    (most, place) = (off, (x, y));
                                }
                            }
                            worst = worst.max(most);
                            if most > 12 {
                                wrong.push(format!("{:?} off by {most} at {place:?}, {count} pixels: radii {:?} smoothing {smoothing} widths {:?} fill {:.1} line {:.1} cut {}", quad.weight(), [radii.top_left.0, radii.top_right.0, radii.bottom_right.0, radii.bottom_left.0], [widths.top.0, widths.right.0, widths.bottom.0, widths.left.0], fill.alpha, line.alpha, cut.origin.x.0));
                            }
                        }
                    }
                }
            }
        }
    }
    println!("{seen:?}, worst {worst}, {} wrong", wrong.len());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
