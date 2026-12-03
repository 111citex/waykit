use std::{fs::File, io::Write as _, os::fd::AsFd as _};

use anyhow::{Context as _, Result, ensure};
use gpui::{DragImage, Point};
use wayland_client::{
    Proxy as _,
    protocol::{wl_buffer, wl_shm, wl_surface},
};

use super::client::Globals;

/// The surface that shows a picture under the cursor during a drag.
pub(crate) struct DragIcon {
    pub surface: wl_surface::WlSurface,
    buffer: wl_buffer::WlBuffer,
    offset: Point<i32>,
    scale: i32,
    /// Holds the pixels for as long as the compositor may read them.
    _pixels: File,
}

impl DragIcon {
    pub fn new(image: &DragImage, globals: &Globals) -> Result<Self> {
        let size = image.image.size(0);
        let (width, height) = (i32::from(size.width), i32::from(size.height));
        let scale = buffer_scale(width, height, image.scale)?;
        let mut pixels = image
            .image
            .as_bytes(0)
            .context("drag image has no pixels")?
            .to_vec();
        premultiply(&mut pixels);
        let len = i32::try_from(pixels.len()).context("drag image is too large")?;

        let mut file = memfd::MemfdOptions::new()
            .create("drag-icon")
            .context("creating drag image memory")?
            .into_file();
        file.write_all(&pixels)
            .context("writing drag image memory")?;

        let pool = globals.shm.create_pool(file.as_fd(), len, &globals.qh, ());
        let buffer = pool.create_buffer(
            0,
            width,
            height,
            width * 4,
            wl_shm::Format::Argb8888,
            &globals.qh,
            (),
        );
        // The buffer keeps the pool's memory.
        pool.destroy();

        Ok(Self {
            surface: globals.compositor.create_surface(&globals.qh, ()),
            buffer,
            offset: image
                .hotspot
                .map(|position| -f32::from(position).round() as i32),
            scale,
            _pixels: file,
        })
    }

    /// Shows the picture. Call after the drag started, which makes the surface a drag icon.
    pub fn show(&self) {
        let Point { x, y } = self.offset;
        if self.surface.version() >= wl_surface::REQ_OFFSET_SINCE {
            self.surface.attach(Some(&self.buffer), 0, 0);
            self.surface.offset(x, y);
        } else {
            self.surface.attach(Some(&self.buffer), x, y);
        }
        self.surface.set_buffer_scale(self.scale);
        self.surface.damage(0, 0, i32::MAX, i32::MAX);
        self.surface.commit();
    }
}

impl Drop for DragIcon {
    fn drop(&mut self) {
        self.surface.destroy();
        self.buffer.destroy();
    }
}

/// Checks the size, since the compositor ends the whole app's connection over a wrong one.
fn buffer_scale(width: i32, height: i32, scale: u32) -> Result<i32> {
    let scale = i32::try_from(scale).context("drag image scale is too large")?;
    ensure!(scale > 0, "drag image scale must be at least 1");
    ensure!(width > 0 && height > 0, "drag image is empty");
    ensure!(
        width % scale == 0 && height % scale == 0,
        "drag image of {width}x{height} is not divisible by its scale of {scale}"
    );
    Ok(scale)
}

/// Multiplies BGRA colors by their alpha, as Wayland expects.
fn premultiply(pixels: &mut [u8]) {
    for pixel in pixels.chunks_exact_mut(4) {
        let alpha = u16::from(pixel[3]);
        for color in &mut pixel[..3] {
            *color = ((u16::from(*color) * alpha + 127) / 255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_are_multiplied_by_alpha() {
        let mut pixels = [255, 100, 0, 255, 255, 100, 0, 128, 255, 100, 0, 0];
        premultiply(&mut pixels);
        assert_eq!(pixels, [255, 100, 0, 255, 128, 50, 0, 128, 0, 0, 0, 0]);
    }

    #[test]
    fn sizes_the_compositor_would_reject_are_refused() {
        assert_eq!(buffer_scale(64, 32, 2).unwrap(), 2);
        assert!(buffer_scale(63, 32, 2).is_err());
        assert!(buffer_scale(64, 32, 0).is_err());
        assert!(buffer_scale(0, 32, 1).is_err());
    }
}
