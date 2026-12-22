use gpui::{
    AtlasTextureId, MonochromeSprite, Path, PolychromeSprite, Quad, QuadWeight, ScaledPixels, Shadow,
    SubpixelSprite, Underline,
};

use crate::WgpuTextureInfo;
use gpui_render::shaders::interface::{self as shader_interface, BufferData};

use super::{
    WgpuRenderer,
    buffers::{InstanceSlice, InstanceUpload},
    frame, path_types, pipelines,
};

impl WgpuRenderer {
    pub(super) fn draw_quads(
        &self,
        quads: &[Quad],
        smoothed: bool,
        instances: &mut InstanceUpload,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> frame::DrawResult {
        if quads.is_empty() {
            return Ok(());
        }
        let resources = self.resources();
        let pipelines = &resources.pipelines;
        // Given to the graphics chip once, and drawn a part at a time: what a frame may use is
        // planned from the scene, one copy of each box.
        let Some(slice) = instances.write(quads) else {
            return Err(frame::DrawError::CapacityPlanningInvariant);
        };
        slice.set_data_bind_group(pass, resources.instances.bind_group());
        let mut first = slice.range().start;
        let mut draw = |pipeline: &pipelines::WgpuRenderPipeline, first: u32, count: u32| {
            pass.set_pipeline(pipeline);
            pass.draw(0..pipeline.fixed_vertex_count(), first..first + count);
        };
        // Boxes in a row that can use the same shader go together, in the order they're drawn.
        // Corners are drawn after what's between them, so only boxes that can't overlap (those of
        // the same order) go together.
        for run in quads.chunk_by(|a, b| {
            a.weight() == b.weight()
                && a.is_solid() == b.is_solid()
                && (a.weight() != QuadWeight::Rounded
                    || (a.order == b.order && (a.corner_smoothing > 0.) == (b.corner_smoothing > 0.)))
        }) {
            let count = run.len() as u32;
            let pieces = if run[0].is_solid() { &pipelines.solid_pieces } else { &pipelines.flat_pieces };
            match run[0].weight() {
                QuadWeight::Flat => draw(pieces, first, count),
                QuadWeight::Rounded => {
                    draw(pieces, first, count);
                    let corners =
                        if run[0].corner_smoothing > 0. { &pipelines.smoothed_corners } else { &pipelines.round_corners };
                    draw(corners, first, count);
                }
                QuadWeight::Light => draw(&pipelines.light_quads, first, count),
                QuadWeight::Full if smoothed => draw(&pipelines.smoothed_quads, first, count),
                QuadWeight::Full => draw(&pipelines.quads, first, count),
            }
            first += count;
        }
        Ok(())
    }

    pub(super) fn draw_shadows(
        &self,
        shadows: &[Shadow],
        smoothed: bool,
        instances: &mut InstanceUpload,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> frame::DrawResult {
        let pipelines = &self.resources().pipelines;
        let pipeline = if smoothed {
            &pipelines.smoothed_shadows
        } else {
            &pipelines.shadows
        };
        self.draw_instances(shadows, pipeline, instances, pass)
    }

    pub(super) fn draw_underlines(
        &self,
        underlines: &[Underline],
        instances: &mut InstanceUpload,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> frame::DrawResult {
        self.draw_instances(
            underlines,
            &self.resources().pipelines.underlines,
            instances,
            pass,
        )
    }

    pub(super) fn draw_monochrome_sprites(
        &self,
        sprites: &[MonochromeSprite],
        texture_id: AtlasTextureId,
        instances: &mut InstanceUpload,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> frame::DrawResult {
        // A cached view can replay a paint from before its image was dropped.
        let Some(texture) = self.frame_atlas.texture_info(texture_id) else {
            return Ok(());
        };
        self.draw_instances_with_texture(
            sprites,
            texture_id,
            texture,
            &self.resources().pipelines.monochrome_sprites,
            instances,
            pass,
        )
    }

    pub(super) fn draw_subpixel_sprites(
        &self,
        sprites: &[SubpixelSprite],
        texture_id: AtlasTextureId,
        instances: &mut InstanceUpload,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> frame::DrawResult {
        // A cached view can replay a paint from before its image was dropped.
        let Some(texture) = self.frame_atlas.texture_info(texture_id) else {
            return Ok(());
        };
        let resources = self.resources();
        let pipeline = resources
            .pipelines
            .subpixel_sprites
            .as_ref()
            .unwrap_or(&resources.pipelines.monochrome_sprites);
        self.draw_instances_with_texture(sprites, texture_id, texture, pipeline, instances, pass)
    }

    pub(super) fn draw_polychrome_sprites(
        &self,
        sprites: &[PolychromeSprite],
        texture_id: AtlasTextureId,
        smoothed: bool,
        instances: &mut InstanceUpload,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> frame::DrawResult {
        // A cached view can replay a paint from before its image was dropped.
        let Some(texture) = self.frame_atlas.texture_info(texture_id) else {
            return Ok(());
        };
        let pipelines = &self.resources().pipelines;
        let pipeline = if sprites.iter().all(PolychromeSprite::is_light) {
            &pipelines.light_pictures
        } else if smoothed {
            &pipelines.smoothed_polychrome_sprites
        } else {
            &pipelines.polychrome_sprites
        };
        self.draw_instances_with_texture(sprites, texture_id, texture, pipeline, instances, pass)
    }

    fn draw_instances<T: BufferData>(
        &self,
        values: &[T],
        pipeline: &pipelines::WgpuRenderPipeline,
        instances: &mut InstanceUpload,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> frame::DrawResult {
        if values.is_empty() {
            return Ok(());
        }
        let resources = self.resources();
        self.draw_bound_instances(
            values,
            pipeline,
            resources.instances.bind_group(),
            instances,
            pass,
        )
    }

    fn draw_bound_instances<T: BufferData>(
        &self,
        values: &[T],
        pipeline: &pipelines::WgpuRenderPipeline,
        bind_group: &wgpu::BindGroup,
        instances: &mut InstanceUpload,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> frame::DrawResult {
        let Some(slice) = instances.write(values) else {
            return Err(frame::DrawError::CapacityPlanningInvariant);
        };
        self.draw_bound_slice(pipeline, bind_group, &slice, pass);
        Ok(())
    }

    fn draw_bound_slice<T>(
        &self,
        pipeline: &pipelines::WgpuRenderPipeline,
        bind_group: &wgpu::BindGroup,
        slice: &InstanceSlice<T>,
        pass: &mut wgpu::RenderPass<'_>,
    ) {
        pass.set_pipeline(pipeline);
        slice.set_data_bind_group(pass, bind_group);
        pass.draw(0..pipeline.fixed_vertex_count(), slice.range());
    }

    fn draw_instances_with_texture<T: BufferData>(
        &self,
        values: &[T],
        texture_id: AtlasTextureId,
        texture: &WgpuTextureInfo,
        pipeline: &pipelines::WgpuRenderPipeline,
        instances: &mut InstanceUpload,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> frame::DrawResult {
        if values.is_empty() {
            return Ok(());
        }
        let resources = self.resources();
        let bind_group = resources.instances.textured_bind_group(
            &resources.device,
            &resources.bind_group_layouts,
            pipeline.data_layout(),
            texture_id,
            texture.identity,
            &texture.view,
            &resources.atlas_sampler,
        );
        self.draw_bound_instances(values, pipeline, &bind_group, instances, pass)
    }

    pub(super) fn draw_paths_from_intermediate(
        &self,
        paths: &[Path<ScaledPixels>],
        instances: &mut InstanceUpload,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> frame::DrawResult {
        let sprite_count = path_types::sprite_count(paths);
        let Some(sprite_slice) = instances.write_iter(sprite_count, path_types::sprites(paths))
        else {
            return Err(frame::DrawError::CapacityPlanningInvariant);
        };
        let resources = self.resources();
        let Some(path_intermediate_view) = resources.path_intermediate_view.as_ref() else {
            return Err(frame::DrawError::MissingIntermediateTarget);
        };
        let bind_group = resources.instances.path_bind_group(
            &resources.device,
            &resources.bind_group_layouts,
            resources.pipelines.paths.data_layout(),
            path_intermediate_view,
            &resources.atlas_sampler,
        );
        self.draw_bound_slice(&resources.pipelines.paths, &bind_group, &sprite_slice, pass);
        Ok(())
    }

    pub(super) fn draw_paths_to_intermediate(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        paths: &[Path<ScaledPixels>],
        instances: &mut InstanceUpload,
    ) -> frame::DrawResult {
        let vertex_count = path_types::rasterization_vertex_count(paths);
        if vertex_count == 0 {
            return Ok(());
        }

        let Some(vertex_slice) =
            instances.write_iter(vertex_count, path_types::rasterization_vertices(paths))
        else {
            return Err(frame::DrawError::CapacityPlanningInvariant);
        };
        let resources = self.resources();
        let Some(path_intermediate_view) = resources.path_intermediate_view.as_ref() else {
            return Err(frame::DrawError::MissingIntermediateTarget);
        };
        let (target_view, resolve_target) = if let Some(msaa_view) = &resources.path_msaa_view {
            (msaa_view, Some(path_intermediate_view))
        } else {
            (path_intermediate_view, None)
        };

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("path_rasterization_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target_view,
                resolve_target,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    // Only the resolved texture is sampled later. The MSAA
                    // attachment is transient and cannot use StoreOp::Store.
                    store: if resolve_target.is_some() {
                        wgpu::StoreOp::Discard
                    } else {
                        wgpu::StoreOp::Store
                    },
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            ..Default::default()
        });
        pass.set_pipeline(&resources.pipelines.path_rasterization);
        pass.set_bind_group(
            shader_interface::GLOBAL_BIND_GROUP,
            &resources.path_globals_bind_group,
            &[],
        );
        vertex_slice.set_data_bind_group(&mut pass, resources.instances.bind_group());
        pass.draw(vertex_slice.range(), 0..1);
        Ok(())
    }
}
