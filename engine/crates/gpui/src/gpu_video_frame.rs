//! Video pictures that stay on the GPU. A hardware decoder hands out each picture as DMA-BUF
//! memory; the renderer imports it and converts it from YUV there, so the picture never comes
//! back through the CPU.
//!
//! Adapted from the zero-copy video drawing written for rustcord's copy of gpui-fast.

use std::sync::atomic::{AtomicBool, Ordering};

/// The DRM fourcc of 8-bit pictures: a luma plane, then a plane of interleaved chroma.
pub const FOURCC_NV12: u32 = u32::from_le_bytes(*b"NV12");
/// The DRM fourcc of 10-bit pictures, laid out as NV12 with 16 bits a sample.
pub const FOURCC_P010: u32 = u32::from_le_bytes(*b"P010");

/// One decoded picture in a decoder's GPU memory, NV12 or P010, with what's needed to draw it.
/// Give it to [`crate::Window::paint_video`] as [`crate::VideoPixels::Gpu`].
pub struct GpuVideoFrame {
    /// How wide it is, in pixels.
    pub width: u32,
    /// How tall it is, in pixels.
    pub height: u32,
    /// [`FOURCC_NV12`] or [`FOURCC_P010`].
    pub drm_format: u32,
    /// Each memory object: its file descriptor, its size and its DRM format modifier.
    pub objects: Vec<(std::os::fd::OwnedFd, u64, u64)>,
    /// Each plane, luma then chroma: its memory object, its offset and its row pitch, in bytes.
    pub planes: Vec<(usize, u64, u64)>,
    /// Whether its colors are BT.709, else BT.601.
    pub bt709: bool,
    /// Whether it uses the full range of values, else the limited one most video uses.
    pub full_range: bool,
    /// Keeps the decoder from writing over the picture until the renderer is done with it.
    pub keep: Box<dyn std::any::Any + Send + Sync>,
}

impl std::fmt::Debug for GpuVideoFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuVideoFrame")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("drm_format", &self.drm_format)
            .finish_non_exhaustive()
    }
}

static SUPPORTED: AtomicBool = AtomicBool::new(false);

/// Whether the renderer can draw [`GpuVideoFrame`]s. It says so once its GPU is open, and
/// takes it back if one ever fails to be imported, so players go back to handing out pixels.
pub fn gpu_video_frames_supported() -> bool {
    SUPPORTED.load(Ordering::Relaxed)
}

/// Set by the renderer: see [`gpu_video_frames_supported`].
pub fn set_gpu_video_frames_supported(supported: bool) {
    SUPPORTED.store(supported, Ordering::Relaxed);
}
