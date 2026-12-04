//! Scenes drawn into memory rather than onto the screen.

use anyhow::Context as _;
use gpui::{DevicePixels, Scene, Size};

use super::WgpuRenderer;

impl WgpuRenderer {
    /// Draws `scene`, and gives back the RGBA pixels of its top left corner.
    pub(super) fn render_picture(
        &mut self,
        scene: &Scene,
        size: Size<DevicePixels>,
    ) -> anyhow::Result<Vec<u8>> {
        anyhow::ensure!(
            self.resources.is_some() && !self.device_lost(),
            "the GPU is gone"
        );
        let (full_width, full_height) = (self.target.width(), self.target.height());
        let (width, height) = (size.width.0 as u32, size.height.0 as u32);
        anyhow::ensure!(
            (1..=full_width).contains(&width) && (1..=full_height).contains(&height),
            "a picture of {width}x{height} does not fit in {full_width}x{full_height}"
        );
        let device = self.resources().device.clone();
        let format = self.target.format();
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gpui_picture"),
            size: wgpu::Extent3d {
                width: full_width,
                height: full_height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bytes_per_row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gpui_picture_readback"),
            size: u64::from(bytes_per_row) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let readback = super::frame::ReadbackCopy {
            texture: &texture,
            buffer: &buffer,
            bytes_per_row,
            width,
            height,
        };
        let submission = super::frame::render_to_view(self, scene, &view, Some(readback))
            .context("the picture could not be drawn")?;

        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        device.poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: None,
        })?;
        receiver.recv()??;
        let mapped = buffer.slice(..).get_mapped_range();
        let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
        for row in mapped.chunks_exact(bytes_per_row as usize) {
            pixels.extend_from_slice(&row[..width as usize * 4]);
        }
        drop(mapped);
        buffer.unmap();
        if matches!(
            format,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
        ) {
            for pixel in pixels.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
        }
        Ok(pixels)
    }
}
