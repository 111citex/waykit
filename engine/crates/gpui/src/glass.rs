//! Glass that bends what's behind it, as a thick rounded piece of it would.

use crate::{BackdropFilter, Bounds, Corners, Pixels, Point, Rgba, ScaledFilter, Window, px};
use smallvec::{SmallVec, smallvec};

/// The most pieces of glass that can be one: see [`Window::paint_glass`].
pub const MOST_GLASS_SHAPES: usize = 8;

/// How glass looks. Start from [`Glass::regular`] or [`Glass::clear`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glass {
    /// How much what's behind is blurred. Under about 2 it stays sharp.
    pub blur: Pixels,
    /// How far what's behind is moved at the very edge.
    pub bend: Pixels,
    /// How wide the bent part is, from the edge inward. The rest is flat.
    pub edge: Pixels,
    /// How bright the rim shines, from 0 to 1.
    pub light: f32,
    /// How much colors come apart where it bends, from 0 to 1.
    pub fringe: f32,
    /// How close pieces are when they start to flow into each other.
    pub melt: Pixels,
    /// How strong the colors behind are: 1 leaves them as they are.
    pub saturation: f32,
    /// A color over it, as much as its alpha says.
    pub tint: Rgba,
    /// How dark the shadow around it is, from 0 to 1.
    pub shadow: f32,
    /// Where it's touched, and how much, from 0 to 1: it glows there.
    pub touch: Option<(Point<Pixels>, f32)>,
}

impl Glass {
    /// Text and controls stay readable on it, over anything.
    pub fn regular(is_dark: bool) -> Self {
        Self {
            blur: px(10.),
            tint: if is_dark { crate::rgba(0x1c1c1e8c) } else { crate::rgba(0xffffff99) },
            saturation: 1.6,
            ..Self::clear()
        }
    }

    /// Hardly there: for a few controls over pictures and video.
    pub fn clear() -> Self {
        Self {
            blur: px(0.),
            bend: px(26.),
            edge: px(20.),
            light: 0.7,
            fringe: 0.35,
            melt: px(12.),
            saturation: 1.15,
            tint: crate::rgba(0xffffff0f),
            shadow: 0.28,
            touch: None,
        }
    }
}

/// One piece of glass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassShape {
    /// Where it is.
    pub bounds: Bounds<Pixels>,
    /// How round its corners are. More than there's room for makes a capsule.
    pub corner_radius: Pixels,
    /// How smoothly they begin, from 0 to 1.
    pub corner_smoothing: f32,
}

/// [`Glass`] and its shapes in device pixels, as the renderer takes them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScaledGlass {
    /// Bend, edge, light, melt.
    pub lens: [f32; 4],
    /// Fringe, saturation, shadow, and how many shapes there are.
    pub look: [f32; 4],
    /// Red, green, blue and alpha.
    pub tint: [f32; 4],
    /// Where it's touched, from the primitive's origin, how far the glow goes, and how strong.
    pub touch: [f32; 4],
    /// Each shape's origin, from the primitive's, and its size.
    pub shapes: [[f32; 4]; MOST_GLASS_SHAPES],
    /// Each shape's corner radius and smoothing, and the pixel's size.
    pub corners: [[f32; 4]; MOST_GLASS_SHAPES],
}

/// How far around the glass its shadow goes.
const SHADOW_REACH: Pixels = px(36.);

impl Window {
    /// Paints glass over what's painted already. Several shapes are one piece of glass: those
    /// closer than [`Glass::melt`] flow into each other, and what's behind is only read once for
    /// all of them. No more than [`MOST_GLASS_SHAPES`] are painted.
    ///
    /// This method should only be called as part of the paint phase of element drawing.
    pub fn paint_glass(&mut self, shapes: &[GlassShape], glass: Glass) {
        let shapes = &shapes[..shapes.len().min(MOST_GLASS_SHAPES)];
        let Some(all) = shapes.iter().map(|shape| shape.bounds).reduce(|all, bounds| all.union(&bounds)) else { return };
        let scale = self.scale_factor();
        // Room for the shadow, and for what's between shapes that melt together.
        let bounds = self.snap_bounds(all.dilate(SHADOW_REACH.max(glass.melt / 4.)));
        let origin = bounds.origin;
        let place = |at: Point<Pixels>| [at.x.0 * scale - origin.x.0, at.y.0 * scale - origin.y.0];
        let mut scaled = ScaledGlass {
            lens: [glass.bend.0 * scale, (glass.edge.0 * scale).max(1.), glass.light, glass.melt.0 * scale],
            look: [glass.fringe, glass.saturation, glass.shadow, shapes.len() as f32],
            tint: [glass.tint.red, glass.tint.green, glass.tint.blue, glass.tint.alpha],
            ..Default::default()
        };
        if let Some((at, strength)) = glass.touch {
            let [x, y] = place(at);
            scaled.touch = [x, y, 90. * scale, strength];
        }
        for (at, shape) in shapes.iter().enumerate() {
            let [x, y] = place(shape.bounds.origin);
            let (width, height) = (shape.bounds.size.width.0 * scale, shape.bounds.size.height.0 * scale);
            let room = width.min(height) / 2.;
            let radius = (shape.corner_radius.0 * scale).min(room);
            // Smooth corners start earlier: as much as there's room for.
            let smoothing = shape.corner_smoothing.clamp(0., (room / radius.max(0.001) - 1.).max(0.));
            scaled.shapes[at] = [x, y, width, height];
            scaled.corners[at] = [radius, smoothing, scale, 0.];
        }
        let filters: SmallVec<[ScaledFilter; 4]> = smallvec![crate::Filter::Blur(glass.blur.max(px(0.01))).scale(scale)];
        let content_mask = self.snapped_content_mask();
        self.next_frame.scene.insert_primitive(BackdropFilter {
            bounds,
            content_mask,
            corner_radii: Corners::default(),
            filters,
            opacity: 1.0,
            glass: Some(Box::new(scaled)),
            ..Default::default()
        });
    }
}
