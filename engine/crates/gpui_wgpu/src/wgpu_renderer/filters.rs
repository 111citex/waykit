use gpui::{Bounds, Corners, ScaledPixels, point, size};
use smallvec::SmallVec;
use gpui_render::shaders::interface as shader_interface;
use gpui_render::{
    blur::{
        BlurAxis, BlurKernel, FilterCompositeClip, FilterCompositeParameters,
        GAUSSIAN_CUTOFF_STANDARD_DEVIATIONS, ScissorRectangle, downsampled_dimension,
    },
    shaders::blur::BlurUniforms,
};

use super::{WgpuRenderer, begin_color_render_pass, pipelines};

pub(super) const FILTER_UNIFORMS_PER_COMPOSITE: u64 = 4;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct FrameUniformRequirements {
    pub(super) filter_count: u64,
    pub(super) surface_count: u64,
}

const _: () = assert!(std::mem::size_of::<BlurUniforms>() == 528);

/// Glass that only has to be drawn.
pub(super) struct PreparedGlass {
    bind_group: wgpu::BindGroup,
    /// Whether each has one shape alone, and where its settings are.
    parts: SmallVec<[(bool, u32); 8]>,
}

/// How often what's behind is read for a pixel where the glass bends. Phones' pixels are too small
/// for more to show.
const GLASS_TAPS: f32 = if cfg!(target_os = "android") { 4.0 } else { 8.0 };

/// The most parts one glass is cut into. More would be no faster.
pub(super) const MOST_GLASS_PARTS: usize = 48;

/// Cuts glass into rectangles that each have only the shapes that matter there. Most have one,
/// which is drawn far faster, and what's empty isn't drawn at all.
fn glass_parts(bounds: Bounds<ScaledPixels>, glass: &gpui::ScaledGlass) -> Vec<(Bounds<ScaledPixels>, gpui::ScaledGlass)> {
    let count = glass.look[3] as usize;
    let (width, height) = (bounds.size.width.0, bounds.size.height.0);
    // Shapes flow into each other up to the melt apart, and the shadow goes about as far.
    let reach = glass.lens[3].max(34.0 * glass.corners[0][2]);
    let around: Vec<[f32; 4]> = glass.shapes[..count]
        .iter()
        .map(|[x, y, w, h]| [(x - reach).floor().max(0.0), (y - reach).floor().max(0.0), (x + w + reach).ceil().min(width), (y + h + reach).ceil().min(height)])
        .collect();
    let lines = |low: usize, high: usize| {
        let mut lines: Vec<f32> = around.iter().flat_map(|part| [part[low], part[high]]).collect();
        lines.sort_by(f32::total_cmp);
        lines.dedup();
        lines
    };
    let (across, down) = (lines(0, 2), lines(1, 3));
    let mut parts: Vec<([f32; 4], u32)> = Vec::new();
    for rows in down.windows(2) {
        let row = parts.len();
        for columns in across.windows(2) {
            let here = (0..count).filter(|at| around[*at][0] <= columns[0] && around[*at][2] >= columns[1] && around[*at][1] <= rows[0] && around[*at][3] >= rows[1]).fold(0, |all, at| all | 1 << at);
            match parts[row..].last_mut() {
                // Goes on from the one beside it.
                Some((part, shapes)) if *shapes == here && part[2] == columns[0] => part[2] = columns[1],
                _ if here != 0 => parts.push(([columns[0], rows[0], columns[1], rows[1]], here)),
                _ => {}
            }
        }
    }
    let all = (1u32 << count) - 1;
    if parts.len() > MOST_GLASS_PARTS {
        parts = vec![([0.0, 0.0, width, height], all)];
    }
    parts
        .into_iter()
        .map(|([left, top, right, bottom], shapes)| {
            let mut own = *glass;
            let mut to = 0;
            for at in (0..count).filter(|at| shapes & 1 << at != 0) {
                (own.shapes[to], own.corners[to]) = (glass.shapes[at], glass.corners[at]);
                to += 1;
            }
            own.look[3] = to as f32;
            // Where the shapes are measured from, which is no longer where the part begins.
            own.corners[0][3] = bounds.origin.x.0;
            own.corners[1][3] = bounds.origin.y.0;
            own.corners[1][2] = GLASS_TAPS;
            let part = Bounds::new(point(bounds.origin.x + ScaledPixels(left), bounds.origin.y + ScaledPixels(top)), size(ScaledPixels(right - left), ScaledPixels(bottom - top)));
            (part, own)
        })
        .collect()
}

/// Whether glass blurs so little that it's better not to: blurring starts from half as many
/// pixels, which shows more than this does.
pub(super) fn is_sharp(blur_radius: f32) -> bool {
    blur_radius < 2.5
}

impl WgpuRenderer {
    /// Gets everything ready to draw a filter: what it's drawn from is blurred or copied. The
    /// drawing itself is left for a pass that goes on after it, as starting one more is what costs
    /// phones the most.
    pub(super) fn prepare_glass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::TextureView,
        parameters: &FilterCompositeParameters,
    ) -> Option<PreparedGlass> {
        let glass = parameters.glass.as_ref()?;
        let full_size = [self.target.width() as f32, self.target.height() as f32];
        let from = if is_sharp(parameters.blur_radius) {
            let copy = self.resources().backdrop_snapshot_view.clone()?;
            // It may be that copy already.
            if *source != copy {
                self.copy_part(encoder, source, &copy, parameters.bounds);
            }
            (copy, full_size)
        } else {
            self.blurred(encoder, source, parameters)?
        };
        let resources = self.resources();
        let is_cut = parameters.opacity < 1.0 || parameters.clips != <[gpui::RoundedClip<ScaledPixels>; 2]>::default();
        let parts = glass_parts(parameters.bounds, glass)
            .into_iter()
            .map(|(bounds, glass)| {
                let is_single = glass.look[3] == 1.0 && !is_cut;
                let uniforms = BlurUniforms::composite(
                    bounds,
                    parameters.content_mask,
                    parameters.corner_radii,
                    0.0,
                    parameters.opacity,
                    parameters.clip,
                    from.1,
                    full_size,
                )
                .with_clips(parameters.clips)
                .with_glass(&glass);
                (is_single, resources.filter_uniforms.write(&uniforms))
            })
            .collect();
        Some(PreparedGlass { bind_group: resources.blur_bind_group(&from.0), parts })
    }

    pub(super) fn draw_glass(&self, pass: &mut wgpu::RenderPass<'_>, glass: &PreparedGlass) {
        let pipelines = &self.resources().pipelines;
        for (is_single, uniform_offset) in &glass.parts {
            let pipeline = if *is_single { &pipelines.single_glass } else { &pipelines.liquid_glass };
            pass.set_pipeline(pipeline);
            pass.set_bind_group(shader_interface::DATA_BIND_GROUP, &glass.bind_group, &[*uniform_offset]);
            pass.draw(0..pipeline.fixed_vertex_count(), 0..1);
        }
    }

    /// Copies what glass at `bounds` can show, without a pass.
    fn copy_part(&self, encoder: &mut wgpu::CommandEncoder, source: &wgpu::TextureView, to: &wgpu::TextureView, bounds: Bounds<ScaledPixels>) {
        let (width, height) = (self.target.width(), self.target.height());
        let start = |at: f32, most: u32| (at.floor().max(0.0) as u32).min(most);
        let end = |at: f32, most: u32| (at.ceil().max(0.0) as u32).min(most);
        let (x, y) = (start(bounds.origin.x.0, width), start(bounds.origin.y.0, height));
        let size = wgpu::Extent3d {
            width: end(bounds.origin.x.0 + bounds.size.width.0, width) - x,
            height: end(bounds.origin.y.0 + bounds.size.height.0, height) - y,
            depth_or_array_layers: 1,
        };
        if size.width == 0 || size.height == 0 {
            return;
        }
        let part = |texture| wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d { x, y, z: 0 }, aspect: wgpu::TextureAspect::All };
        encoder.copy_texture_to_texture(part(source.texture()), part(to.texture()), size);
    }

    fn draw_filter_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        label: &str,
        pipeline: &pipelines::WgpuRenderPipeline,
        target: &wgpu::TextureView,
        source: &wgpu::TextureView,
        uniforms: BlurUniforms,
        load: wgpu::LoadOp<wgpu::Color>,
        scissor: Option<ScissorRectangle>,
    ) {
        let resources = self.resources();
        let uniform_offset = resources.filter_uniforms.write(&uniforms);
        let bind_group = resources.blur_bind_group(source);
        let mut pass = begin_color_render_pass(encoder, label, target, load);
        pass.set_pipeline(pipeline);
        pass.set_bind_group(
            shader_interface::GLOBAL_BIND_GROUP,
            &resources.globals_bind_group,
            &[],
        );
        pass.set_bind_group(
            shader_interface::DATA_BIND_GROUP,
            &bind_group,
            &[uniform_offset],
        );

        if let Some(scissor) = scissor {
            pass.set_scissor_rect(scissor.x, scissor.y, scissor.width, scissor.height);
        }

        pass.draw(0..pipeline.fixed_vertex_count(), 0..1);
    }

    pub(super) fn blur_and_composite(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::TextureView,
        target: &wgpu::TextureView,
        parameters: FilterCompositeParameters,
    ) {
        if parameters.blur_radius <= 0.0
            && matches!(parameters.clip, FilterCompositeClip::RoundedBounds)
        {
            return;
        }

        let full_size = [self.target.width() as f32, self.target.height() as f32];

        if BlurKernel::for_radius(parameters.blur_radius).is_none() {
            self.composite_texture(encoder, source, target, parameters, full_size);

            return;
        }
        if let Some((blurred, size)) = self.blurred(encoder, source, &parameters) {
            self.composite_texture(encoder, &blurred, target, parameters, size);
        }
    }

    /// What's in `source` around the bounds, blurred, and that texture's size.
    fn blurred(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::TextureView,
        parameters: &FilterCompositeParameters,
    ) -> Option<(wgpu::TextureView, [f32; 2])> {
        let kernel = BlurKernel::for_radius(parameters.blur_radius)?;
        let full_width = self.target.width();
        let full_height = self.target.height();
        let blur_size = [
            downsampled_dimension(full_width) as f32,
            downsampled_dimension(full_height) as f32,
        ];
        let dilation = GAUSSIAN_CUTOFF_STANDARD_DEVIATIONS * parameters.blur_radius;
        let scissor = ScissorRectangle::for_blurred_bounds(
            parameters.bounds,
            dilation,
            full_width,
            full_height,
        );
        if scissor.is_empty() {
            return None;
        }

        let (horizontal_target, vertical_target) = {
            let resources = self.resources();
            match (
                resources.blur_ping_view.as_ref(),
                resources.blur_pong_view.as_ref(),
            ) {
                (Some(horizontal), Some(vertical)) => (horizontal.clone(), vertical.clone()),
                _ => return None,
            }
        };

        self.draw_filter_pass(
            encoder,
            "blur_downsample",
            &self.resources().pipelines.blur_downsample,
            &horizontal_target,
            source,
            BlurUniforms::downsample([full_width as f32, full_height as f32], blur_size),
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            Some(scissor),
        );
        self.draw_filter_pass(
            encoder,
            "blur_horizontal",
            &self.resources().pipelines.blur,
            &vertical_target,
            &horizontal_target,
            BlurUniforms::gaussian(BlurAxis::Horizontal, blur_size, kernel),
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            Some(scissor),
        );
        self.draw_filter_pass(
            encoder,
            "blur_vertical",
            &self.resources().pipelines.blur,
            &horizontal_target,
            &vertical_target,
            BlurUniforms::gaussian(BlurAxis::Vertical, blur_size, kernel),
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            Some(scissor),
        );

        Some((horizontal_target, blur_size))
    }

    fn composite_texture(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::TextureView,
        target: &wgpu::TextureView,
        parameters: FilterCompositeParameters,
        source_size: [f32; 2],
    ) {
        let clips_to_bounds = matches!(parameters.clip, FilterCompositeClip::RoundedBounds);
        let composite_bounds = if clips_to_bounds {
            parameters.bounds
        } else {
            parameters.bounds.dilate(ScaledPixels(
                GAUSSIAN_CUTOFF_STANDARD_DEVIATIONS * parameters.blur_radius,
            ))
        };
        let uniforms = BlurUniforms::composite(
            composite_bounds,
            parameters.content_mask,
            parameters.corner_radii,
            parameters.corner_smoothing,
            parameters.opacity,
            parameters.clip,
            source_size,
            [self.target.width() as f32, self.target.height() as f32],
        )
        .with_clips(parameters.clips);
        let resources = self.resources();
        let pipeline = if uniforms.corner_smoothing > 0.0 {
            &resources.pipelines.smoothed_blur_composite
        } else {
            &resources.pipelines.blur_composite
        };

        self.draw_filter_pass(
            encoder,
            "blur_composite",
            pipeline,
            target,
            source,
            uniforms,
            wgpu::LoadOp::Load,
            None,
        );
    }

    pub(super) fn snapshot_backdrop<'a>(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        sources: impl Iterator<Item = &'a wgpu::TextureView>,
    ) -> wgpu::TextureView {
        let target = self
            .resources()
            .backdrop_snapshot_view
            .as_ref()
            .expect("backdrop snapshot was prepared")
            .clone();
        let full_size = [self.target.width() as f32, self.target.height() as f32];
        let bounds = Bounds::new(
            point(ScaledPixels(0.0), ScaledPixels(0.0)),
            size(ScaledPixels(full_size[0]), ScaledPixels(full_size[1])),
        );
        drop(begin_color_render_pass(
            encoder,
            "clear_backdrop_snapshot",
            &target,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        ));

        for source in sources {
            self.composite_texture(
                encoder,
                source,
                &target,
                FilterCompositeParameters {
                    bounds,
                    content_mask: bounds,
                    clips: Default::default(),
                    corner_radii: Corners::default(),
                    corner_smoothing: 0.0,
                    blur_radius: 0.0,
                    opacity: 1.0,
                    clip: FilterCompositeClip::ContentShape,
                    glass: None,
                },
                full_size,
            );
        }

        target
    }

    pub(super) fn blit_to_frame(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::TextureView,
        frame_view: &wgpu::TextureView,
    ) {
        let size = [self.target.width() as f32, self.target.height() as f32];

        self.draw_filter_pass(
            encoder,
            "scene_blit",
            &self.resources().pipelines.blur_downsample,
            frame_view,
            source,
            BlurUniforms::copy(size),
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            None,
        );
    }
}
