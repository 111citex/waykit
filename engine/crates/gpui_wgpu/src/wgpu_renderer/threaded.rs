//! Draws and presents frames on a thread of their own, so a slow driver or a wait for a free
//! surface image doesn't hold up the main thread.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::JoinHandle,
};

use gpui::{DevicePixels, GpuSpecs, Scene, Size};
use parking_lot::Mutex;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};

use super::{GpuContext, WgpuRenderer, WgpuSurfaceConfig};
use crate::{
    CompositorGpuHint, WgpuAtlas, WgpuContextHandle, WgpuDeviceRequirements,
    frame_mailbox::FrameMailbox, wgpu_atlas::AtlasFrame,
};

/// A finished frame on its way to the render thread.
#[derive(Default)]
struct FramePacket {
    scene: Scene,
    atlas: AtlasFrame,
    surface_generation: u64,
    device_generation: u64,
    number: u64,
}

/// What both threads use. Lock order: the renderer, then `surface`.
#[derive(Default)]
struct Shared {
    /// Held to present, and by the main thread for its own commits. A commit in the middle of
    /// a present could be a protocol error.
    surface: Mutex<()>,
    /// Goes up when frames painted before must not be presented, as after a resize.
    surface_generation: AtomicU64,
    /// Goes up when the GPU device is replaced.
    device_generation: AtomicU64,
    presented: AtomicBool,
    frame_failed: AtomicBool,
    /// The failed frame was painted before the surface changed.
    frame_stale: AtomicBool,
    /// The last frame handed over, and the last one dealt with.
    posted: AtomicU64,
    finished: AtomicU64,
    wake_when_finished: AtomicBool,
    redraw_wanted: AtomicBool,
    atlas_reset_wanted: AtomicBool,
}

/// What the renderer needs to know about the frame it's drawing for another thread.
pub(super) struct ThreadedFrame {
    shared: Arc<Shared>,
    surface_generation: u64,
}

impl ThreadedFrame {
    pub(super) fn present(&self, frame: wgpu::SurfaceTexture) -> Result<(), wgpu::SurfaceTexture> {
        let _surface = self.shared.surface.lock();
        if self.surface_generation != self.shared.surface_generation.load(Ordering::Acquire) {
            return Err(frame);
        }
        frame.present();
        self.shared.presented.store(true, Ordering::Release);
        Ok(())
    }

    /// Tiles are handed out by the main thread, so that's where the atlas is emptied.
    pub(super) fn request_atlas_reset(&self) -> bool {
        self.shared
            .atlas_reset_wanted
            .store(true, Ordering::Release);
        true
    }
}

/// A window's renderer. Its methods belong to the main thread; frames are drawn on another,
/// unless `GPUI_RENDER_THREAD=0`.
pub struct ThreadedRenderer {
    renderer: Arc<Mutex<WgpuRenderer>>,
    shared: Arc<Shared>,
    mailbox: Arc<FrameMailbox<FramePacket>>,
    thread: Option<JoinHandle<()>>,
    // Read often, so kept off the renderer's lock.
    atlas: Arc<WgpuAtlas>,
    device_lost: Arc<AtomicBool>,
    max_texture_size: u32,
    gpu_specs: GpuSpecs,
}

impl ThreadedRenderer {
    /// `wake` is called from the render thread when [`Self::take_failed_frame`] or
    /// [`Self::needs_redraw`] has news.
    pub fn new<W>(
        gpu_context: GpuContext,
        window: &W,
        config: WgpuSurfaceConfig,
        compositor_gpu: Option<CompositorGpuHint>,
        extra_requirements: Option<WgpuDeviceRequirements>,
        wake: impl Fn() + Send + 'static,
    ) -> anyhow::Result<Self>
    where
        W: HasWindowHandle + HasDisplayHandle + std::fmt::Debug + Send + Sync + Clone + 'static,
    {
        let renderer = WgpuRenderer::new(
            gpu_context,
            window,
            config,
            compositor_gpu,
            extra_requirements,
        )?;
        let threaded = !std::env::var("GPUI_RENDER_THREAD").is_ok_and(|value| value == "0");
        Self::with_renderer(renderer, threaded, wake)
    }

    fn with_renderer(
        mut renderer: WgpuRenderer,
        threaded: bool,
        wake: impl Fn() + Send + 'static,
    ) -> anyhow::Result<Self> {
        let shared = Arc::new(Shared::default());
        let mailbox = Arc::new(FrameMailbox::new());
        if threaded {
            renderer.threaded = Some(ThreadedFrame {
                shared: shared.clone(),
                surface_generation: 0,
            });
        }
        let atlas = renderer.atlas.clone();
        let device_lost = renderer.faults.device_lost.clone();
        let max_texture_size = renderer.max_texture_size();
        let gpu_specs = renderer.gpu_specs();
        let renderer = Arc::new(Mutex::new(renderer));
        let thread = if threaded {
            let (renderer, shared, mailbox) = (renderer.clone(), shared.clone(), mailbox.clone());
            Some(
                std::thread::Builder::new()
                    .name("gpui-render".into())
                    .spawn(move || render_thread(&renderer, &shared, &mailbox, &wake))?,
            )
        } else {
            None
        };
        Ok(Self {
            renderer,
            shared,
            mailbox,
            thread,
            atlas,
            device_lost,
            max_texture_size,
            gpu_specs,
        })
    }

    /// Draws `scene`, or hands it to the render thread. `false` if it's known not to reach the
    /// screen; with a thread, see [`Self::take_failed_frame`] too.
    pub fn draw(&mut self, scene: &Scene) -> bool {
        let Some(thread) = &self.thread else {
            let presented = self.renderer.lock().draw(scene);
            if presented {
                self.shared.presented.store(true, Ordering::Release);
            }
            return presented;
        };
        if thread.is_finished() {
            panic!("the render thread is gone");
        }
        if self.shared.atlas_reset_wanted.swap(false, Ordering::AcqRel) {
            // This scene still has the old tiles, so the next one is drawn instead.
            self.atlas.clear();
            self.shared.redraw_wanted.store(true, Ordering::Release);
            return false;
        }

        let mut frame = self.mailbox.take_spare().unwrap_or_default();
        scene.copy_for_rendering(&mut frame.scene);
        self.atlas.capture_frame(&mut frame.atlas);
        frame.surface_generation = self.shared.surface_generation.load(Ordering::Acquire);
        frame.device_generation = self.shared.device_generation.load(Ordering::Acquire);
        frame.number = self.shared.posted.fetch_add(1, Ordering::AcqRel) + 1;
        self.shared.frame_failed.store(false, Ordering::Release);
        self.mailbox.post(frame, |older, newer| {
            if older.device_generation == newer.device_generation {
                newer.atlas.take_uploads_from(&mut older.atlas);
            }
            older.reset();
        });
        true
    }

    /// Whether the last frame never reached the screen, with no newer one on its way.
    pub fn take_failed_frame(&self) -> bool {
        self.shared.frame_failed.swap(false, Ordering::AcqRel) && !self.mailbox.has_pending()
    }

    /// Whether the frame [`Self::take_failed_frame`] told of only came too late for a surface
    /// that had changed, so that painting again right away will do.
    pub fn take_stale_frame(&self) -> bool {
        self.shared.frame_stale.swap(false, Ordering::AcqRel)
    }

    /// Whether a frame is still on its way to the screen. If so, `wake` is called once it isn't.
    pub fn frame_in_flight(&self) -> bool {
        // Asked for first, so a frame finishing in between can't be missed.
        self.shared.wake_when_finished.store(true, Ordering::SeqCst);
        let in_flight =
            self.shared.finished.load(Ordering::SeqCst) < self.shared.posted.load(Ordering::SeqCst);
        if !in_flight {
            self.shared
                .wake_when_finished
                .store(false, Ordering::SeqCst);
        }
        in_flight
    }

    /// Whether any frame reached the screen since the start or [`Self::discard_frames`].
    pub fn has_presented(&self) -> bool {
        self.shared.presented.load(Ordering::Acquire)
    }

    pub fn needs_redraw(&mut self) -> bool {
        let wanted = self.shared.redraw_wanted.swap(false, Ordering::AcqRel)
            || self.shared.atlas_reset_wanted.load(Ordering::Acquire);
        if self.thread.is_some() {
            wanted
        } else {
            self.renderer.lock().needs_redraw() || wanted
        }
    }

    /// Runs `change`, which changes or commits the native surface, while nothing is presented.
    pub fn with_surface<R>(&self, change: impl FnOnce() -> R) -> R {
        let _surface = self.shared.surface.lock();
        change()
    }

    /// Frames painted so far won't be presented from here on.
    pub fn invalidate_frames(&self) {
        let _surface = self.shared.surface.lock();
        self.shared
            .surface_generation
            .fetch_add(1, Ordering::AcqRel);
    }

    /// Like [`Self::invalidate_frames`], for a surface that's being hidden.
    pub fn discard_frames(&self) {
        self.invalidate_frames();
        self.shared.presented.store(false, Ordering::Release);
        self.shared.frame_failed.store(false, Ordering::Release);
    }

    /// Waits for a frame that's being drawn. Those painted for the old size aren't presented.
    pub fn update_drawable_size(&mut self, size: Size<DevicePixels>) {
        self.invalidate_frames();
        self.renderer.lock().update_drawable_size(size);
    }

    pub fn update_transparency(&mut self, transparent: bool) {
        self.renderer.lock().update_transparency(transparent);
    }

    pub fn set_subpixel_layout(&mut self, is_bgr: bool) {
        self.renderer.lock().set_subpixel_layout(is_bgr);
    }

    pub fn max_texture_size(&self) -> u32 {
        self.max_texture_size
    }

    pub fn sprite_atlas(&self) -> &Arc<WgpuAtlas> {
        &self.atlas
    }

    pub fn gpu_specs(&self) -> GpuSpecs {
        self.gpu_specs.clone()
    }

    pub fn gpu_context(&self) -> (Arc<wgpu::Device>, Arc<wgpu::Queue>) {
        self.renderer.lock().gpu_context()
    }

    pub fn gpu_context_info(&self) -> Option<WgpuContextHandle> {
        self.renderer.lock().gpu_context_info()
    }

    pub fn device_lost(&self) -> bool {
        self.device_lost.load(Ordering::Relaxed)
    }

    pub fn recover<W>(&mut self, window: &W) -> anyhow::Result<()>
    where
        W: HasWindowHandle + HasDisplayHandle + std::fmt::Debug + Send + Sync + Clone + 'static,
    {
        self.invalidate_frames();
        let mut renderer = self.renderer.lock();
        // Frames painted until now use textures of the lost device.
        self.shared.device_generation.fetch_add(1, Ordering::AcqRel);
        if let Some(mut frame) = self.mailbox.take_pending() {
            frame.reset();
            self.mailbox.recycle(frame);
        }
        renderer.frame_atlas = AtlasFrame::default();
        let threaded = renderer.threaded.take();
        let result = renderer.recover(window);
        renderer.threaded = threaded;
        result?;
        self.device_lost = renderer.faults.device_lost.clone();
        self.gpu_specs = renderer.gpu_specs();
        Ok(())
    }

    /// Ends the render thread and lets go of the surface, which may then be destroyed.
    pub fn destroy(&mut self) {
        self.mailbox.close();
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            log::error!("the render thread panicked");
        }
        self.renderer.lock().destroy();
    }
}

impl Drop for ThreadedRenderer {
    fn drop(&mut self) {
        self.destroy();
    }
}

impl FramePacket {
    fn reset(&mut self) {
        self.scene.clear();
        self.atlas.reset();
    }
}

fn render_thread(
    renderer: &Mutex<WgpuRenderer>,
    shared: &Shared,
    mailbox: &FrameMailbox<FramePacket>,
    wake: &dyn Fn(),
) {
    /// Lets the main thread find out about a panic, even when nothing else would wake it.
    struct WakeOnPanic<'a>(&'a Shared, &'a dyn Fn());
    impl Drop for WakeOnPanic<'_> {
        fn drop(&mut self) {
            if std::thread::panicking() {
                self.0.redraw_wanted.store(true, Ordering::Release);
                (self.1)();
            }
        }
    }
    let _wake_on_panic = WakeOnPanic(shared, wake);

    while let Some(arrived) = mailbox.wait_or_nudge() {
        let Some(mut frame) = arrived else {
            continue;
        };
        let (presented, redraw) = {
            let mut renderer = renderer.lock();
            (
                renderer.draw_packet(&mut frame, shared),
                renderer.needs_redraw(),
            )
        };
        let number = frame.number;
        let stale = frame.surface_generation != shared.surface_generation.load(Ordering::Acquire);
        frame.reset();
        mailbox.recycle(frame);
        if redraw {
            shared.redraw_wanted.store(true, Ordering::Release);
        }
        // No commit means no frame callback, so the main thread must hear of it from here.
        if !presented {
            shared.frame_stale.store(stale, Ordering::Release);
            shared.frame_failed.store(true, Ordering::Release);
        }
        shared.finished.store(number, Ordering::SeqCst);
        let awaited = shared.wake_when_finished.swap(false, Ordering::SeqCst);
        if redraw || !presented || awaited {
            wake();
        }
    }
}

impl WgpuRenderer {
    fn draw_packet(&mut self, frame: &mut FramePacket, shared: &Shared) -> bool {
        if self.resources.is_none()
            || frame.device_generation != shared.device_generation.load(Ordering::Acquire)
        {
            return false;
        }
        // Later frames count on these even if this one isn't shown.
        frame.atlas.flush_uploads(&self.resources().queue);
        if frame.surface_generation != shared.surface_generation.load(Ordering::Acquire)
            || self.device_lost()
        {
            return false;
        }
        if let Some(threaded) = &mut self.threaded {
            threaded.surface_generation = frame.surface_generation;
        }
        std::mem::swap(&mut self.frame_atlas, &mut frame.atlas);
        let presented = self.draw(&frame.scene);
        std::mem::swap(&mut self.frame_atlas, &mut frame.atlas);
        presented
    }
}
