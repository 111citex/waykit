#[wgsl_rs::wgsl]
pub mod surface {
    use super::super::common::*;
    use super::super::corner_smoothing::*;
    use wgsl_rs::std::*;

    #[repr(C)]
    #[derive(Clone, Copy, Wgsl)]
    pub struct SurfaceUniforms {
        pub bounds: Bounds,
        pub content_mask: ContentMask,
        pub color_format: SurfaceColorFormat,
        pub opacity: f32,
        pub padding0: u32,
        pub padding1: u32,
        pub padding2: u32,
        pub padding3: u32,
        pub padding4: u32,
        pub padding5: u32,
    }
    uniform!(group(1), binding(0), SURFACE_LOCALS: SurfaceUniforms);
    texture!(group(1), binding(1), SURFACE_TEXTURE: Texture2D<f32>);
    texture!(group(1), binding(2), SURFACE_CHROMA_TEXTURE: Texture2D<f32>);
    sampler!(group(1), binding(3), SURFACE_SAMPLER: Sampler);

    pub const YCBCR_TO_LINEAR_RGB: Mat4x4f = mat4x4f(
        vec4f(1.0000, 1.0000, 1.0000, 0.0),
        vec4f(0.0000, -0.3441, 1.7720, 0.0),
        vec4f(1.4020, -0.7141, 0.0000, 0.0),
        vec4f(-0.7010, 0.5291, -0.8860, 1.0),
    );

    pub fn sample_yuv_surface(texture_position: Vec2f) -> Vec4f {
        let luma = texture_sample_level(SURFACE_TEXTURE, SURFACE_SAMPLER, texture_position, 0.0).x;
        let chroma = texture_sample_level(
            SURFACE_CHROMA_TEXTURE,
            SURFACE_SAMPLER,
            texture_position,
            0.0,
        )
        .xy();
        YCBCR_TO_LINEAR_RGB * vec4f(luma, chroma.x, chroma.y, 1.0)
    }

    #[derive(Wgsl)]
    pub struct SurfaceVarying {
        #[builtin(position)]
        pub position: Vec4f,
        #[location(0)]
        pub texture_position: Vec2f,
        #[location(3)]
        pub clip_distances: Vec4f,
    }

    #[vertex]
    pub fn vertex_surface(#[builtin(vertex_index)] vertex_id: u32) -> SurfaceVarying {
        let vertex = rectangle_vertex(vertex_id, get!(SURFACE_LOCALS).bounds);
        SurfaceVarying {
            position: vertex.clip_position,
            texture_position: vertex.unit_position,
            clip_distances: clip_distances(
                vertex.viewport_position,
                get!(SURFACE_LOCALS).content_mask.bounds,
            ),
        }
    }

    #[fragment]
    pub fn fragment_surface(input: SurfaceVarying) -> Vec4f {
        if is_clipped(input.clip_distances) {
            return transparent();
        }
        let locals = get!(SURFACE_LOCALS);
        let fade = mask_alpha(locals.content_mask, input.position.xy());
        if locals.color_format == SurfaceColorFormat::Yuv {
            return sample_yuv_surface(input.texture_position) * locals.opacity * fade;
        }
        texture_sample_level(
            SURFACE_TEXTURE,
            SURFACE_SAMPLER,
            input.texture_position,
            0.0,
        ) * locals.opacity
            * fade
    }
}

#[wgsl_rs::wgsl]
pub mod blur {
    use super::super::common::*;
    use super::super::corner_smoothing::*;
    use wgsl_rs::std::*;

    #[repr(C)]
    #[derive(Clone, Copy, Wgsl)]
    pub struct BlurUniforms {
        pub bounds: Bounds,
        pub content_mask: Bounds,
        pub corner_radii: Corners,
        pub direction: Vec2f,
        pub standard_deviation: f32,
        pub opacity: f32,
        pub sample_count: u32,
        pub sample_step: f32,
        pub composite_clip: BlurCompositeClip,
        pub downsample_mode: DownsampleMode,
        pub source_size: Vec2f,
        pub target_size: Vec2f,
        pub corner_smoothing: f32,
        pub padding0: u32,
        pub padding1: u32,
        pub padding2: u32,
        pub clip0: RoundedClip,
        pub clip1: RoundedClip,
        /// Liquid glass alone: bend, edge, light, melt.
        pub glass_lens: Vec4f,
        /// Fringe, saturation, shadow, how many shapes.
        pub glass_look: Vec4f,
        pub glass_tint: Vec4f,
        /// Where it's touched, how far that glows, how strong.
        pub glass_touch: Vec4f,
        /// Origin, from the bounds' own, and size.
        pub glass_shapes: [Vec4f; 8],
        /// Radius, smoothing, how many pixels a point has.
        pub glass_corners: [Vec4f; 8],
    }
    uniform!(group(1), binding(0), BLUR_LOCALS: BlurUniforms);
    texture!(group(1), binding(1), BLUR_TEXTURE: Texture2D<f32>);
    sampler!(group(1), binding(2), BLUR_SAMPLER: Sampler);
    /// For glass that has one: each pixel's distance from the edge, and which way is out.
    texture!(group(1), binding(3), GLASS_MAP: Texture2D<f32>);

    #[derive(Clone, Copy, Wgsl)]
    pub struct BlurCompositeVertexData {
        pub position: Vec4f,
        pub texture_coordinates: Vec2f,
        pub clip_distances: Vec4f,
    }

    pub fn prepare_blur_composite_vertex(vertex_id: u32) -> BlurCompositeVertexData {
        let vertex = rectangle_vertex(vertex_id, get!(BLUR_LOCALS).bounds);
        BlurCompositeVertexData {
            position: vertex.clip_position,
            texture_coordinates: vertex.unit_position,
            clip_distances: clip_distances(
                vertex.viewport_position,
                get!(BLUR_LOCALS).content_mask,
            ),
        }
    }

    pub fn blur_composite_color(position: Vec2f, coverage: f32) -> Vec4f {
        let blurred = texture_sample_level(
            BLUR_TEXTURE,
            BLUR_SAMPLER,
            position / get!(BLUR_LOCALS).target_size,
            0.0,
        );
        let factor = coverage
            * get!(BLUR_LOCALS).opacity
            * rounded_clip_coverage(get!(BLUR_LOCALS).clip0, position)
            * rounded_clip_coverage(get!(BLUR_LOCALS).clip1, position);
        vec4f(
            blurred.x * factor,
            blurred.y * factor,
            blurred.z * factor,
            blurred.w * factor,
        )
    }

    #[derive(Wgsl)]
    pub struct BlurVarying {
        #[builtin(position)]
        pub position: Vec4f,
        #[location(0)]
        pub texture_coordinates: Vec2f,
        #[location(3)]
        pub clip_distances: Vec4f,
    }

    #[vertex]
    pub fn vertex_blur_fullscreen(#[builtin(vertex_index)] vertex_id: u32) -> BlurVarying {
        let vertex = fullscreen_vertex(vertex_id);
        BlurVarying {
            position: vertex.clip_position,
            texture_coordinates: vertex.texture_coordinates,
            clip_distances: unclipped_distances(),
        }
    }

    #[fragment]
    pub fn fragment_blur_downsample(input: BlurVarying) -> Vec4f {
        if get!(BLUR_LOCALS).downsample_mode == DownsampleMode::HalfResolution {
            let destination = floor(input.position.xy());
            let source_coordinates = min(
                (destination + 0.5) / get!(BLUR_LOCALS).target_size,
                (get!(BLUR_LOCALS).source_size - 0.5) / get!(BLUR_LOCALS).source_size,
            );
            return texture_sample_level(BLUR_TEXTURE, BLUR_SAMPLER, source_coordinates, 0.0);
        }
        if get!(BLUR_LOCALS).downsample_mode == DownsampleMode::QuarterResolution {
            // Four readings between four pixels each: all sixteen that this one stands for.
            let source_size = get!(BLUR_LOCALS).source_size;
            let middle = input.position.xy() / get!(BLUR_LOCALS).target_size * source_size;
            let last = source_size - 0.5;
            let first = vec2f(0.5, 0.5);
            let sum = sample_blur_texture(clamp(middle + vec2f(-1.0, -1.0), first, last) / source_size)
                + sample_blur_texture(clamp(middle + vec2f(1.0, -1.0), first, last) / source_size)
                + sample_blur_texture(clamp(middle + vec2f(-1.0, 1.0), first, last) / source_size)
                + sample_blur_texture(clamp(middle + vec2f(1.0, 1.0), first, last) / source_size);
            return sum * 0.25;
        }
        texture_sample_level(BLUR_TEXTURE, BLUR_SAMPLER, input.texture_coordinates, 0.0)
    }

    pub fn sample_blur_texture(texture_coordinates: Vec2f) -> Vec4f {
        texture_sample_level(BLUR_TEXTURE, BLUR_SAMPLER, texture_coordinates, 0.0)
    }

    pub fn gaussian_blur(texture_coordinates: Vec2f) -> Vec4f {
        let uniforms = get!(BLUR_LOCALS);
        let center_weight = gaussian(0.0, uniforms.standard_deviation);
        let mut weighted_color = sample_blur_texture(texture_coordinates) * center_weight;
        let mut weight_sum = center_weight;
        let mut sample_index = 1u32;

        while sample_index <= uniforms.sample_count {
            let distance = sample_index as f32 * uniforms.sample_step;
            let weight = gaussian(distance, uniforms.standard_deviation);
            let coordinate_offset = uniforms.direction * distance;
            let symmetric_pair = sample_blur_texture(texture_coordinates - coordinate_offset)
                + sample_blur_texture(texture_coordinates + coordinate_offset);
            weighted_color = weighted_color + symmetric_pair * weight;
            weight_sum += 2.0 * weight;
            sample_index += 1u32;
        }
        weighted_color / max(weight_sum, MIN_NORMALIZED_WEIGHT)
    }

    #[fragment]
    pub fn fragment_blur(input: BlurVarying) -> Vec4f {
        gaussian_blur(input.texture_coordinates)
    }

    #[vertex]
    pub fn vertex_blur_composite(#[builtin(vertex_index)] vertex_id: u32) -> BlurVarying {
        let vertex = prepare_blur_composite_vertex(vertex_id);
        BlurVarying {
            position: vertex.position,
            texture_coordinates: vertex.texture_coordinates,
            clip_distances: vertex.clip_distances,
        }
    }

    #[fragment]
    pub fn fragment_blur_composite(input: BlurVarying) -> Vec4f {
        if is_clipped(input.clip_distances) {
            return transparent();
        }
        let coverage = select(
            1.0,
            antialiased_coverage(rounded_rectangle_signed_distance(
                input.position.xy(),
                get!(BLUR_LOCALS).bounds,
                get!(BLUR_LOCALS).corner_radii,
            )),
            get!(BLUR_LOCALS).composite_clip == BlurCompositeClip::RoundedBounds,
        );
        blur_composite_color(input.position.xy(), coverage)
    }

    #[derive(Wgsl)]
    pub struct SmoothedBlurVarying {
        #[builtin(position)]
        pub position: Vec4f,
        #[location(0)]
        pub texture_coordinates: Vec2f,
        #[location(1)]
        #[interpolate(flat)]
        pub horizontal_corner_reaches: Vec4f,
        #[location(2)]
        #[interpolate(flat)]
        pub vertical_corner_reaches: Vec4f,
        #[location(3)]
        pub clip_distances: Vec4f,
        #[location(4)]
        #[interpolate(flat)]
        pub smoothing_factors: Vec4f,
        #[location(5)]
        #[interpolate(flat)]
        pub superellipse_power: f32,
    }

    #[vertex]
    pub fn vertex_smoothed_blur_composite(
        #[builtin(vertex_index)] vertex_id: u32,
    ) -> SmoothedBlurVarying {
        let vertex = prepare_blur_composite_vertex(vertex_id);
        let prepared = prepare_corners(
            get!(BLUR_LOCALS).bounds.size,
            get!(BLUR_LOCALS).corner_radii,
            get!(BLUR_LOCALS).corner_smoothing,
            true,
        );
        SmoothedBlurVarying {
            position: vertex.position,
            texture_coordinates: vertex.texture_coordinates,
            horizontal_corner_reaches: prepared.horizontal_reaches,
            vertical_corner_reaches: prepared.vertical_reaches,
            clip_distances: vertex.clip_distances,
            smoothing_factors: prepared.smoothing_factors,
            superellipse_power: prepared.superellipse_power,
        }
    }

    #[fragment]
    pub fn fragment_smoothed_blur_composite(input: SmoothedBlurVarying) -> Vec4f {
        if is_clipped(input.clip_distances) {
            return transparent();
        }
        let coverage = select(
            1.0,
            antialiased_coverage(prepared_corner_signed_distance(
                input.position.xy(),
                get!(BLUR_LOCALS).bounds,
                get!(BLUR_LOCALS).corner_radii,
                get!(BLUR_LOCALS).corner_smoothing,
                PreparedCorners {
                    horizontal_reaches: input.horizontal_corner_reaches,
                    vertical_reaches: input.vertical_corner_reaches,
                    smoothing_factors: input.smoothing_factors,
                    superellipse_power: input.superellipse_power,
                },
            )),
            get!(BLUR_LOCALS).composite_clip == BlurCompositeClip::RoundedBounds,
        );
        blur_composite_color(input.position.xy(), coverage)
    }

    /// How far a point is outside a shape, negative inside, and which way is out.
    pub fn glass_shape_field(place: Vec2f, shape: Vec4f, corner: Vec4f, edge: f32) -> Vec3f {
        let half_size = vec2f(shape.z * 0.5, shape.w * 0.5);
        let from_middle = place - vec2f(shape.x, shape.y) - half_size;
        let side = vec2f(
            select(1.0, -1.0, from_middle.x < 0.0),
            select(1.0, -1.0, from_middle.y < 0.0),
        );
        let reach = max(corner.x * (1.0 + corner.y), 0.001);
        let beyond = abs(from_middle) - half_size + reach;
        if min(beyond.x, beyond.y) <= 0.0 {
            // Next to a straight edge.
            let is_side = beyond.x > beyond.y;
            let normal = select(vec2f(0.0, side.y), vec2f(side.x, 0.0), is_side);
            return vec3f(max(beyond.x, beyond.y) - reach, normal.x, normal.y);
        }
        // Capsules and circles, which most glass is, and what's far from any edge: a plain circle
        // does, and phones are slow at powers.
        let circle = length(beyond);
        if corner.y <= 0.0 || reach - circle > edge * 2.0 {
            let normal = beyond / max(circle, 0.001) * side;
            return vec3f(circle - reach, normal.x, normal.y);
        }
        let power = normalized_superellipse_power(corner.y);
        let along = beyond / reach;
        let length_there = pow(pow(along.x, power) + pow(along.y, power), 1.0 / power);
        let slope = vec2f(
            pow(along.x / length_there, power - 1.0),
            pow(along.y / length_there, power - 1.0),
        );
        let steep = max(length(slope), 0.001);
        let normal = slope / steep * side;
        vec3f((length_there - 1.0) * reach / steep, normal.x, normal.y)
    }

    /// The same for all shapes together, which flow into each other where they're close.
    pub fn glass_field(place: Vec2f) -> Vec3f {
        let count = get!(BLUR_LOCALS).glass_look.w as u32;
        let melt = max(get!(BLUR_LOCALS).glass_lens.w, 0.001);
        let edge = get!(BLUR_LOCALS).glass_lens.y;
        let mut field = glass_shape_field(
            place,
            get!(BLUR_LOCALS).glass_shapes[0usize],
            get!(BLUR_LOCALS).glass_corners[0usize],
            edge,
        );
        let mut index = 1u32;
        while index < count {
            let other = glass_shape_field(
                place,
                get!(BLUR_LOCALS).glass_shapes[index as usize],
                get!(BLUR_LOCALS).glass_corners[index as usize],
                edge,
            );
            let near = max(melt - abs(field.x - other.x), 0.0) / melt;
            let is_nearer = other.x < field.x;
            let nearest = select(field, other, is_nearer);
            let further = select(other, field, is_nearer);
            let blended = mix(nearest.yz(), further.yz(), vec2f(near * 0.5, near * 0.5));
            field = vec3f(nearest.x - near * near * melt * 0.25, blended.x, blended.y);
            index += 1u32;
        }
        field
    }

    pub fn glass_backdrop(position: Vec2f, size: Vec2f) -> Vec4f {
        let inside = clamp(position, vec2f(1.0, 1.0), size - 1.0);
        texture_sample_level(BLUR_TEXTURE, BLUR_SAMPLER, inside / size, 0.0)
    }

    /// How much of the bend there is at a distance from the edge, inside: 1 right at it, 0 where
    /// the glass is flat, along a quarter circle.
    pub fn glass_slope(distance: f32, edge: f32) -> f32 {
        let rise = clamp(1.0 + min(distance, 0.0) / edge, 0.0, 1.0);
        1.0 - sqrt(max(1.0 - 0.985 * rise * rise, 0.0))
    }

    /// What's seen through the glass at a pixel. Near the edge one pixel shows many of those
    /// behind, so it's the mean of several across its width. They're bent a little differently,
    /// each with its share of the colors, as light is.
    pub fn glass_seen(position: Vec2f, field: Vec3f, lens: Vec4f, fringe: f32, size: Vec2f, taps: u32) -> Vec3f {
        let slope = glass_slope(field.x, lens.y);
        if slope <= 0.0 {
            return glass_backdrop(position, size).rgb();
        }
        let outward = field.yz();
        let bend = lens.x;
        // Where it hardly bends, pixels are about as far apart behind it as they are here.
        if slope < 0.1 {
            return glass_backdrop(position - outward * (bend * slope), size).rgb();
        }
        let spread = fringe * 0.3;
        let mut color = vec3f(0.0, 0.0, 0.0);
        let mut weights = vec3f(0.0, 0.0, 0.0);
        let mut index = 0u32;
        while index < taps {
            let across = (index as f32 + 0.5) / taps as f32 - 0.5;
            // In another order than across the pixel, or its two sides would be colored.
            let hue = ((index * 3u32) % taps) as f32 / max(taps as f32 - 1.0, 1.0);
            let shift = across - bend * glass_slope(field.x + across, lens.y) * (1.0 + spread * (hue - 0.5));
            let weight = vec3f(
                max(1.0 - 1.6 * hue, 0.0),
                1.0 - abs(2.0 * hue - 1.0) * 0.9,
                max(1.6 * hue - 0.6, 0.0),
            );
            color += glass_backdrop(position + outward * shift, size).rgb() * weight;
            weights += weight;
            index += 1u32;
        }
        color / weights
    }

    pub fn glass_colored(seen: Vec3f, saturation: f32, tint: Vec4f) -> Vec3f {
        let gray = dot(seen, vec3f(0.2126, 0.7152, 0.0722));
        let strong = clamp(
            mix(vec3f(gray, gray, gray), seen, vec3f(saturation, saturation, saturation)),
            vec3f(0.0, 0.0, 0.0),
            vec3f(1.0, 1.0, 1.0),
        );
        mix(strong, tint.rgb(), vec3f(tint.w, tint.w, tint.w))
    }

    /// Glass as a thick piece with a rounded edge: flat in the middle, and near the edge what's
    /// seen through it comes from further in. `place` is where the pixel is from the bounds' own
    /// origin, as the touch is.
    pub fn glass_pixel(
        position: Vec2f,
        place: Vec2f,
        field: Vec3f,
        lens: Vec4f,
        look: Vec4f,
        tint: Vec4f,
        touch: Vec4f,
        scale: f32,
        size: Vec2f,
        taps: u32,
    ) -> Vec4f {
        // Over a pixel and a half: over one, curves still show steps.
        let coverage = smoothstep(0.75, -0.75, field.x);
        // A little lower than the glass, softer the further out.
        let below = field.x - 5.0 * scale * field.z;
        let fade = clamp(1.0 - max(below, 0.0) / (28.0 * scale), 0.0, 1.0);
        let shadow = look.z * fade * fade * fade * (1.0 - coverage);
        if coverage <= 0.0 {
            return vec4f(0.0, 0.0, 0.0, shadow);
        }

        let color = glass_colored(glass_seen(position, field, lens, look.x, size, taps), look.y, tint);
        let mut glow = 0.0;
        if touch.w > 0.0 {
            let near = clamp(1.0 - length(place - vec2f(touch.x, touch.y)) / touch.z, 0.0, 1.0);
            glow = touch.w * near * near * 0.45;
        }
        // The flat middle.
        if field.x < -max(lens.y, 4.0 * scale) {
            let lit = mix(color, vec3f(1.0, 1.0, 1.0), vec3f(glow, glow, glow));
            return vec4f(lit.x, lit.y, lit.z, 1.0);
        }

        // Light from the upper left catches that side of the rim, and the far side from within.
        let outward = field.yz();
        let facing = dot(outward, vec2f(-0.55, -0.835));
        let caught = 0.22 + 0.78 * facing * facing * sqrt(abs(facing)) * select(0.6, 1.0, facing > 0.0);
        let from_rim = (field.x + 0.9 * scale) / max(0.75 * scale, 0.95);
        let rim = exp(-from_rim * from_rim);
        let bevel = glass_slope(field.x, lens.y) * 0.16 * max(facing, 0.0);
        let shine = clamp((rim * caught + bevel) * lens.z + glow, 0.0, 1.0);
        let lit = mix(color, vec3f(1.0, 1.0, 1.0), vec3f(shine, shine, shine)) * coverage;
        vec4f(lit.x, lit.y, lit.z, coverage + shadow)
    }

    /// Where several shapes may flow into each other, or something cuts the glass.
    #[fragment]
    pub fn fragment_liquid_glass(input: BlurVarying) -> Vec4f {
        if is_clipped(input.clip_distances) {
            return transparent();
        }
        let position = input.position.xy();
        let origin = vec2f(get!(BLUR_LOCALS).glass_corners[0usize].w, get!(BLUR_LOCALS).glass_corners[1usize].w);
        let place = position - origin;
        let opacity = get!(BLUR_LOCALS).opacity
            * rounded_clip_coverage(get!(BLUR_LOCALS).clip0, position)
            * rounded_clip_coverage(get!(BLUR_LOCALS).clip1, position);
        glass_pixel(
            position,
            place,
            glass_field(place),
            get!(BLUR_LOCALS).glass_lens,
            get!(BLUR_LOCALS).glass_look,
            get!(BLUR_LOCALS).glass_tint,
            get!(BLUR_LOCALS).glass_touch,
            get!(BLUR_LOCALS).glass_corners[0usize].z,
            get!(BLUR_LOCALS).target_size,
            get!(BLUR_LOCALS).glass_corners[1usize].z as u32,
        ) * opacity
    }

    #[derive(Wgsl)]
    pub struct SingleGlassVarying {
        #[builtin(position)]
        pub position: Vec4f,
        #[location(0)]
        #[interpolate(flat)]
        pub lens: Vec4f,
        #[location(1)]
        #[interpolate(flat)]
        pub look: Vec4f,
        #[location(2)]
        #[interpolate(flat)]
        pub tint: Vec4f,
        #[location(3)]
        #[interpolate(flat)]
        pub touch: Vec4f,
        #[location(4)]
        #[interpolate(flat)]
        pub shape: Vec4f,
        #[location(5)]
        #[interpolate(flat)]
        pub corner: Vec4f,
        /// Where shapes are measured from, and the size of the target.
        #[location(6)]
        #[interpolate(flat)]
        pub frame: Vec4f,
        #[location(7)]
        pub clip_distances: Vec4f,
        #[location(8)]
        #[interpolate(flat)]
        pub taps: u32,
    }

    /// The same where there's one shape, with nothing to look up for every pixel: phones are far
    /// slower at that than at the glass itself.
    #[vertex]
    pub fn vertex_single_glass(#[builtin(vertex_index)] vertex_id: u32) -> SingleGlassVarying {
        let vertex = prepare_blur_composite_vertex(vertex_id);
        let size = get!(BLUR_LOCALS).target_size;
        SingleGlassVarying {
            position: vertex.position,
            lens: get!(BLUR_LOCALS).glass_lens,
            look: get!(BLUR_LOCALS).glass_look,
            tint: get!(BLUR_LOCALS).glass_tint,
            touch: get!(BLUR_LOCALS).glass_touch,
            shape: get!(BLUR_LOCALS).glass_shapes[0usize],
            corner: get!(BLUR_LOCALS).glass_corners[0usize],
            frame: vec4f(
                get!(BLUR_LOCALS).glass_corners[0usize].w,
                get!(BLUR_LOCALS).glass_corners[1usize].w,
                size.x,
                size.y,
            ),
            clip_distances: vertex.clip_distances,
            taps: get!(BLUR_LOCALS).glass_corners[1usize].z as u32,
        }
    }

    #[fragment]
    pub fn fragment_single_glass(input: SingleGlassVarying) -> Vec4f {
        if is_clipped(input.clip_distances) {
            return transparent();
        }
        let position = input.position.xy();
        let place = position - vec2f(input.frame.x, input.frame.y);
        glass_pixel(
            position,
            place,
            glass_shape_field(place, input.shape, input.corner, input.lens.y),
            input.lens,
            input.look,
            input.tint,
            input.touch,
            input.corner.z,
            vec2f(input.frame.z, input.frame.w),
            input.taps,
        )
    }

    /// Draws a map: the field of all shapes, once for as long as they stay as they are.
    #[fragment]
    pub fn fragment_glass_map(input: BlurVarying) -> Vec4f {
        let field = glass_field(input.position.xy());
        vec4f(field.x, field.y, field.z, 1.0)
    }

    /// Glass with a map. However many shapes flow into each other, it's one reading.
    #[fragment]
    pub fn fragment_mapped_glass(input: SingleGlassVarying) -> Vec4f {
        if is_clipped(input.clip_distances) {
            return transparent();
        }
        let position = input.position.xy();
        let place = position - vec2f(input.frame.x, input.frame.y);
        let map_size = vec2f(input.shape.z, input.shape.w);
        let field = texture_sample_level(GLASS_MAP, BLUR_SAMPLER, place / map_size, 0.0);
        glass_pixel(
            position,
            place,
            vec3f(field.x, field.y, field.z),
            input.lens,
            input.look,
            input.tint,
            input.touch,
            input.corner.z,
            vec2f(input.frame.z, input.frame.w),
            input.taps,
        )
    }
}
