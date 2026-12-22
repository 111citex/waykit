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

use super::glass::{MapState, glass_parts};
use super::resources::CoarseBlur;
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
    /// How each is drawn, and where its settings are.
    parts: SmallVec<[(GlassWay, u32); 8]>,
}

#[derive(Clone, Copy)]
enum GlassWay {
    /// All its shapes were worked out before.
    Mapped,
    /// There's one shape.
    Single,
    /// Any number of shapes, and whatever cuts them.
    Full,
}

/// Whether glass blurs so little that it's better not to: blurring starts from half as many
/// pixels, which shows more than this does.
pub(super) fn is_sharp(blur_radius: f32) -> bool {
    blur_radius < 2.5
}

impl WgpuRenderer {
    /// How well glass is drawn from now on.
    pub fn set_glass_quality(&self, quality: super::GlassQuality) {
        if let Some(resources) = &self.resources {
            resources.glass_quality.set(quality);
        }
    }

    /// Whether glass was drawn since this was last asked.
    pub fn take_drew_glass(&self) -> bool {
        self.resources.as_ref().is_some_and(|resources| resources.drew_glass.take())
    }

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
            self.blurred_for_glass(encoder, source, parameters)?
        };
        let resources = self.resources();
        let is_cut = parameters.opacity < 1.0 || parameters.clips != <[gpui::RoundedClip<ScaledPixels>; 2]>::default();
        let map = if is_cut { None } else { self.glass_map(encoder, parameters.bounds, glass) };
        let taps = resources.glass_quality.get().taps;
        resources.drew_glass.set(true);
        let parts = glass_parts(parameters.bounds, glass, map.is_some(), taps)
            .into_iter()
            .map(|(bounds, glass)| {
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
                let way = match (&map, glass.look[3] == 1.0 && !is_cut) {
                    (Some(_), _) => GlassWay::Mapped,
                    (None, true) => GlassWay::Single,
                    (None, false) => GlassWay::Full,
                };
                (way, resources.filter_uniforms.write(&uniforms))
            })
            .collect();
        let bind_group = match &map {
            Some(map) => resources.glass_bind_group(&from.0, map),
            None => resources.blur_bind_group(&from.0),
        };
        Some(PreparedGlass { bind_group, parts })
    }

    /// The glass's map, drawn if it's time for that. Shapes that move have none.
    fn glass_map(&self, encoder: &mut wgpu::CommandEncoder, bounds: Bounds<ScaledPixels>, glass: &gpui::ScaledGlass) -> Option<wgpu::TextureView> {
        let resources = self.resources();
        let size = [bounds.size.width.0.ceil() as u32, bounds.size.height.0.ceil() as u32];
        let most = resources.device.limits().max_texture_dimension_2d;
        if size.contains(&0) || size.iter().any(|length| *length > most) {
            return None;
        }
        let found = resources.glass_maps.borrow_mut().find(&resources.device, glass, size);
        let map = match found {
            MapState::Ready(map) => return Some(map),
            MapState::None => return None,
            MapState::Draw(map) => map,
        };
        let uniforms = BlurUniforms::copy([size[0] as f32, size[1] as f32]).with_glass(glass);
        // It reads nothing: the glass's own backdrop is only there to have something bound.
        let nothing = resources.backdrop_snapshot_view.as_ref().or(resources.scene_color_view.as_ref())?.clone();
        self.draw_filter_pass(encoder, "glass_map", &resources.pipelines.glass_map, &map, &nothing, uniforms, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), None);
        Some(map)
    }

    /// What glass blurs, which nobody sees the details of: a quarter of the size does for all but
    /// slight blurs.
    fn blurred_for_glass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::TextureView,
        parameters: &FilterCompositeParameters,
    ) -> Option<(wgpu::TextureView, [f32; 2])> {
        let resources = self.resources();
        let quality = resources.glass_quality.get();
        if parameters.blur_radius < quality.coarse_from {
            return self.blurred(encoder, source, parameters);
        }
        let (full_width, full_height) = (self.target.width(), self.target.height());
        let size = [full_width.div_ceil(4).max(1), full_height.div_ceil(4).max(1)];
        let [blurred, between] = resources
            .coarse_blur
            .borrow_mut()
            .get_or_insert_with(|| [0, 1].map(|_| super::resources::sampled_render_texture(&resources.device, source.texture().format(), size[0], size[1]).1))
            .clone();
        let size = size.map(|length| length as f32);
        let frame = resources.frame.get();
        let this = CoarseBlur { bounds: parameters.bounds, blur_radius: parameters.blur_radius, frame };
        let last = resources.coarse_blurred.get();
        if quality.may_be_late && last == Some(CoarseBlur { frame: frame.wrapping_sub(1), ..this }) {
            // Next time it's too old.
            resources.coarse_blurred.set(None);
            return Some((blurred, size));
        }
        // With a second one in the same frame, what's there afterwards is the second's.
        let is_second = last.is_some_and(|last| last.frame == frame);
        resources.coarse_blurred.set(Some(if is_second { CoarseBlur { blur_radius: -1.0, ..this } } else { this }));

        let kernel = BlurKernel::for_radius(parameters.blur_radius / 2.0)?;
        let dilation = GAUSSIAN_CUTOFF_STANDARD_DEVIATIONS * parameters.blur_radius;
        let scissor = ScissorRectangle::for_blurred_bounds(parameters.bounds, dilation, full_width, full_height).halved();
        if scissor.is_empty() {
            return None;
        }
        let clear = || wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT);
        let pipelines = &resources.pipelines;
        let smaller = BlurUniforms::downsample_to_quarter([full_width as f32, full_height as f32], size);
        self.draw_filter_pass(encoder, "glass_downsample", &pipelines.blur_downsample, &blurred, source, smaller, clear(), Some(scissor));
        self.draw_filter_pass(encoder, "glass_blur_horizontal", &pipelines.blur, &between, &blurred, BlurUniforms::gaussian(BlurAxis::Horizontal, size, kernel), clear(), Some(scissor));
        self.draw_filter_pass(encoder, "glass_blur_vertical", &pipelines.blur, &blurred, &between, BlurUniforms::gaussian(BlurAxis::Vertical, size, kernel), clear(), Some(scissor));
        Some((blurred, size))
    }

    pub(super) fn draw_glass(&self, pass: &mut wgpu::RenderPass<'_>, glass: &PreparedGlass) {
        let pipelines = &self.resources().pipelines;
        for (way, uniform_offset) in &glass.parts {
            let pipeline = match way {
                GlassWay::Mapped => &pipelines.mapped_glass,
                GlassWay::Single => &pipelines.single_glass,
                GlassWay::Full => &pipelines.liquid_glass,
            };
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
