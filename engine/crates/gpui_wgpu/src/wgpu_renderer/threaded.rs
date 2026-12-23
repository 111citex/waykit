//! Draws and presents frames on a thread of their own, so a slow driver or a wait for a free
//! surface image doesn't hold up the main thread.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use gpui::{DevicePixels, GpuSpecs, Scene, Size};
use parking_lot::Mutex;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};

use super::{GlassQuality, GpuContext, WgpuRenderer, WgpuSurfaceConfig};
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

/// Tells the render thread when the compositor wants another frame, without the main thread.
pub trait FramePacer: Send {
    /// Asks to hear about the frame after the next commit. An unanswered request still holds.
    fn request_frame(&mut self);
    /// Blocks until it's heard about, for `timeout` at most.
    fn wait_for_frame(&mut self, timeout: Duration);
}

/// A hidden window hears about no frames, so a glide there moves on after just over 1/30 s.
const LONGEST_FRAME_WAIT: Duration = Duration::from_millis(34);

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
    /// How well glass is drawn: see [`GlassQuality::at`].
    glass_level: AtomicU8,
    drew_glass: AtomicBool,
    /// When frames went to the display, and how long drawing them took.
    shown: Mutex<Vec<(Instant, Duration)>>,
}

impl Shared {
    /// Runs `present` on `frame`, or gives it back if it was painted before the surface changed.
    fn present<F>(&self, generation: u64, frame: F, present: impl FnOnce(F)) -> Result<(), F> {
        let _surface = self.surface.lock();
        if generation != self.surface_generation.load(Ordering::Acquire) {
            return Err(frame);
        }
        present(frame);
        self.presented.store(true, Ordering::Release);
        Ok(())
    }

    fn post(&self, mailbox: &FrameMailbox<FramePacket>, mut frame: FramePacket) {
        frame.surface_generation = self.surface_generation.load(Ordering::Acquire);
        frame.device_generation = self.device_generation.load(Ordering::Acquire);
        frame.number = self.posted.fetch_add(1, Ordering::AcqRel) + 1;
        self.frame_failed.store(false, Ordering::Release);
        mailbox.post(frame, |older, newer| {
            if older.device_generation == newer.device_generation {
                newer.atlas.take_uploads_from(&mut older.atlas);
            }
            older.reset();
        });
    }

    fn invalidate_frames(&self) {
        let _surface = self.surface.lock();
        self.surface_generation.fetch_add(1, Ordering::AcqRel);
    }

    fn frame_in_flight(&self) -> bool {
        // Asked for first, so a frame finishing in between can't be missed.
        self.wake_when_finished.store(true, Ordering::SeqCst);
        let in_flight = self.finished.load(Ordering::SeqCst) < self.posted.load(Ordering::SeqCst);
        if !in_flight {
            self.wake_when_finished.store(false, Ordering::SeqCst);
        }
        in_flight
    }
}

/// What the renderer needs to know about the frame it's drawing for another thread.
pub(super) struct ThreadedFrame {
    shared: Arc<Shared>,
    surface_generation: u64,
}

impl ThreadedFrame {
    pub(super) fn present(&self, frame: wgpu::SurfaceTexture) -> Result<(), wgpu::SurfaceTexture> {
        self.shared.present(
            self.surface_generation,
            frame,
            wgpu::SurfaceTexture::present,
        )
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
    frames_shown: Arc<std::sync::atomic::AtomicU64>,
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
        pacer: Box<dyn FramePacer>,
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
        Self::with_renderer(renderer, threaded, pacer, wake)
    }

    fn with_renderer(
        mut renderer: WgpuRenderer,
        threaded: bool,
        mut pacer: Box<dyn FramePacer>,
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
        let frames_shown = renderer.frames_shown.clone();
        let renderer = Arc::new(Mutex::new(renderer));
        let thread = if threaded {
            let (renderer, shared, mailbox) = (renderer.clone(), shared.clone(), mailbox.clone());
            Some(
                std::thread::Builder::new()
                    .name("gpui-render".into())
                    .spawn(move || {
                        let mut composed = Scene::default();
                        render_thread(&shared, &mailbox, &wake, pacer.as_mut(), |frame| {
                            let mut renderer = renderer.lock();
                            let started = Instant::now();
                            renderer.set_glass_quality(GlassQuality::at(shared.glass_level.load(Ordering::Acquire)));
                            let presented = renderer.draw_packet(frame, &mut composed, &shared);
                            if renderer.take_drew_glass() {
                                shared.drew_glass.store(true, Ordering::Release);
                            }
                            let mut shown = shared.shown.lock();
                            // Only for those that ask.
                            if presented && shown.len() < 64 {
                                shown.push((Instant::now(), started.elapsed()));
                            }
                            drop(shown);
                            (presented, renderer.needs_redraw())
                        })
                    })?,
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
            frames_shown,
        })
    }

    /// How many frames reached the screen, from whichever thread drew them.
    pub fn frames_shown(&self) -> u64 {
        self.frames_shown.load(Ordering::Relaxed)
    }

    /// Whether scroll layers are placed and moved.
    pub fn supports_scroll_layers(&self) -> bool {
        self.thread.is_some()
    }

    /// Has the render thread look for layers to move.
    pub fn scroll_layer_waker(&self) -> Option<Arc<dyn Fn() + Send + Sync>> {
        let mailbox = self.mailbox.clone();
        self.thread
            .is_some()
            .then(|| Arc::new(move || mailbox.nudge()) as _)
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
        self.shared.post(&self.mailbox, frame);
        true
    }

    /// Draws `scene` into memory, and gives back the RGBA pixels of its top left corner. Waits for
    /// a frame that's being drawn.
    pub fn render_picture(
        &self,
        scene: &Scene,
        size: Size<DevicePixels>,
    ) -> anyhow::Result<Vec<u8>> {
        let mut renderer = self.renderer.lock();
        if self.thread.is_none() {
            return renderer.render_picture(scene, size);
        }
        anyhow::ensure!(renderer.resources.is_some(), "the GPU is gone");
        let mut atlas = AtlasFrame::default();
        self.atlas.capture_frame(&mut atlas);
        atlas.flush_uploads(&renderer.resources().queue);
        std::mem::swap(&mut renderer.frame_atlas, &mut atlas);
        let picture = renderer.render_picture(scene, size);
        std::mem::swap(&mut renderer.frame_atlas, &mut atlas);
        picture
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
        self.shared.frame_in_flight()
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
        self.shared.invalidate_frames();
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

    /// Whether a frame waits for the render thread to begin with it. Until then, another one would
    /// only take its place.
    pub fn has_waiting_frame(&self) -> bool {
        self.mailbox.has_pending()
    }

    /// When frames went to the display since this was last asked, and how long each took to draw.
    pub fn take_shown(&self) -> Vec<(Instant, Duration)> {
        std::mem::take(&mut *self.shared.shown.lock())
    }

    /// How well glass is drawn from the next frame on: see [`GlassQuality::at`].
    pub fn set_glass_level(&self, level: u8) {
        self.shared.glass_level.store(level, Ordering::Release);
    }

    /// Whether glass was drawn since this was last asked.
    pub fn take_drew_glass(&self) -> bool {
        self.shared.drew_glass.swap(false, Ordering::AcqRel)
    }

    /// Lets go of a surface that's about to be gone. Waits for a frame that's being drawn on it.
    pub fn unconfigure_surface(&self) {
        self.discard_frames();
        self.renderer.lock().unconfigure_surface();
    }

    pub fn replace_surface<W: HasWindowHandle>(&self, window: &W, config: WgpuSurfaceConfig, instance: &wgpu::Instance) -> anyhow::Result<()> {
        self.invalidate_frames();
        self.renderer.lock().replace_surface(window, config, instance)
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
    shared: &Shared,
    mailbox: &FrameMailbox<FramePacket>,
    wake: &dyn Fn(),
    pacer: &mut dyn FramePacer,
    // Whether it was presented, and whether another frame should follow.
    mut draw: impl FnMut(&mut FramePacket) -> (bool, bool),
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

    // The frame on screen, kept for as long as its layers may have to move.
    let mut shown: Option<FramePacket> = None;
    let mut gliding = false;
    loop {
        let arrived = if gliding {
            pacer.wait_for_frame(LONGEST_FRAME_WAIT);
            if mailbox.is_closed() {
                return;
            }
            mailbox.take_pending()
        } else {
            match mailbox.wait_or_nudge() {
                Some(arrived) => arrived,
                None => return,
            }
        };
        let fresh = arrived.is_some();
        if let Some(frame) = arrived
            && let Some(older) = shown.replace(frame)
        {
            recycle(older, mailbox);
        }
        let is_stale = |frame: &FramePacket| {
            frame.surface_generation != shared.surface_generation.load(Ordering::Acquire)
                || frame.device_generation != shared.device_generation.load(Ordering::Acquire)
        };
        // Painted for a surface that's gone: only the next paint can show anything.
        if !fresh && let Some(frame) = shown.take_if(|frame| is_stale(frame)) {
            recycle(frame, mailbox);
        }
        let Some(frame) = shown.as_mut() else {
            gliding = false;
            continue;
        };

        let advance = frame.scene.advance_live_layers(Instant::now());
        gliding = advance.active;
        if !fresh && !advance.changed {
            continue;
        }
        if gliding {
            pacer.request_frame();
        }
        let (presented, redraw) = draw(frame);
        let number = frame.number;
        let stale = is_stale(frame);
        if !frame.scene.has_live_layers()
            && let Some(frame) = shown.take()
        {
            recycle(frame, mailbox);
        }
        if redraw {
            shared.redraw_wanted.store(true, Ordering::Release);
        }
        if !fresh {
            // The main thread isn't waiting for a frame that's shown again.
            if redraw {
                wake();
            }
            continue;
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

fn recycle(mut frame: FramePacket, mailbox: &FrameMailbox<FramePacket>) {
    frame.reset();
    mailbox.recycle(frame);
}

/// How long the steps of a frame take, for finding out what to make faster.
static STEPS: [std::sync::atomic::AtomicU64; 6] = [const { std::sync::atomic::AtomicU64::new(0) }; 6];

pub(super) fn step(which: usize, since: Instant) {
    STEPS[which].fetch_add(since.elapsed().as_nanos() as u64, Ordering::Relaxed);
    static THIS: [std::sync::atomic::AtomicU64; 6] = [const { std::sync::atomic::AtomicU64::new(0) }; 6];
    THIS[which].store(since.elapsed().as_micros() as u64, Ordering::Relaxed);
    if which == 5 {
        let each = [0, 1, 2, 3, 4, 5].map(|at: usize| THIS[at].swap(0, Ordering::Relaxed) as f32 / 1000.);
        if each.iter().sum::<f32>() > 28. {
            log::debug!("slow frame: pictures {:.1}, wait {:.1}, prepare {:.1}, encode {:.1}, submit {:.1}, present {:.1}", each[0], each[1], each[2], each[3], each[4], each[5]);
        }
    }
    if which == 5 {
        static FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        if FRAMES.fetch_add(1, Ordering::Relaxed) % 60 == 59 {
            let each = [0, 1, 2, 3, 4, 5].map(|at: usize| STEPS[at].swap(0, Ordering::Relaxed) as f32 / 60e6);
            log::debug!("steps: pictures {:.2}, wait {:.2}, prepare {:.2}, encode {:.2}, submit {:.2}, present {:.2}", each[0], each[1], each[2], each[3], each[4], each[5]);
        }
    }
}

impl WgpuRenderer {
    fn draw_packet(
        &mut self,
        frame: &mut FramePacket,
        composed: &mut Scene,
        shared: &Shared,
    ) -> bool {
        if self.resources.is_none()
            || frame.device_generation != shared.device_generation.load(Ordering::Acquire)
        {
            return false;
        }
        // Later frames count on these even if this one isn't shown.
        let began = Instant::now();
        let (device, queue) = (self.resources().device.clone(), self.resources().queue.clone());
        let generation = frame.device_generation;
        // A new device needs a new one.
        let belt = match &mut self.upload_belt {
            Some((made, belt)) if *made == generation => belt,
            other => &mut other.insert((generation, crate::wgpu_atlas::UploadBelt::new(&device))).1,
        };
        frame.atlas.flush_uploads_with(&queue, belt);
        step(0, began);
        if frame.surface_generation != shared.surface_generation.load(Ordering::Acquire)
            || self.device_lost()
        {
            return false;
        }
        if let Some(threaded) = &mut self.threaded {
            threaded.surface_generation = frame.surface_generation;
        }
        std::mem::swap(&mut self.frame_atlas, &mut frame.atlas);
        let presented = if frame.scene.has_scroll_layers() {
            frame.scene.copy_for_rendering(composed);
            composed.compose_scroll_layers();
            self.draw(composed)
        } else {
            self.draw(&frame.scene)
        };
        std::mem::swap(&mut self.frame_atlas, &mut frame.atlas);
        presented
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver, Sender, channel};

    const SOON: Duration = Duration::from_secs(5);

    struct NoPacer;

    impl FramePacer for NoPacer {
        fn request_frame(&mut self) {}
        fn wait_for_frame(&mut self, _: Duration) {}
    }

    /// A render thread that presents when told to.
    struct Harness {
        shared: Arc<Shared>,
        mailbox: Arc<FrameMailbox<FramePacket>>,
        started: Receiver<u64>,
        go: Option<Sender<bool>>,
        shown: Receiver<u64>,
        woken: Receiver<()>,
        thread: Option<JoinHandle<()>>,
    }

    impl Harness {
        fn new() -> Self {
            let shared = Arc::new(Shared::default());
            let mailbox = Arc::new(FrameMailbox::new());
            let (start, started) = channel();
            let (go, going) = channel::<bool>();
            let (show, shown) = channel();
            let (wake, woken) = channel();
            let thread = {
                let (shared, mailbox) = (shared.clone(), mailbox.clone());
                std::thread::spawn(move || {
                    let wake = move || {
                        wake.send(()).ok();
                    };
                    render_thread(&shared, &mailbox, &wake, &mut NoPacer, |frame| {
                        start.send(frame.number).ok();
                        if !going.recv().unwrap_or(false) {
                            return (false, false);
                        }
                        let presented = shared
                            .present(frame.surface_generation, frame.number, |number| {
                                show.send(number).ok();
                            })
                            .is_ok();
                        (presented, false)
                    })
                })
            };
            Self {
                shared,
                mailbox,
                started,
                go: Some(go),
                shown,
                woken,
                thread: Some(thread),
            }
        }

        fn post(&self) {
            self.shared.post(&self.mailbox, FramePacket::default());
        }

        fn go(&self, present: bool) {
            self.go.as_ref().unwrap().send(present).unwrap();
        }

        fn started(&self) -> u64 {
            self.started.recv_timeout(SOON).unwrap()
        }

        fn shown(&self) -> u64 {
            self.shown.recv_timeout(SOON).unwrap()
        }

        fn woken(&self) {
            self.woken.recv_timeout(SOON).unwrap();
        }

        fn finished(&self, number: u64) {
            let start = std::time::Instant::now();
            while self.shared.finished.load(Ordering::SeqCst) < number {
                assert!(start.elapsed() < SOON, "frame {number} never finished");
                std::thread::yield_now();
            }
        }
    }

    impl Drop for Harness {
        fn drop(&mut self) {
            self.mailbox.close();
            self.go.take();
            if let Some(thread) = self.thread.take() {
                let result = thread.join();
                if !std::thread::panicking() {
                    result.unwrap();
                }
            }
        }
    }

    #[test]
    fn posting_never_waits_and_the_newest_frame_is_next() {
        let harness = Harness::new();
        harness.post();
        assert_eq!(harness.started(), 1);
        for _ in 0..3 {
            harness.post();
        }
        harness.go(true);
        assert_eq!(harness.shown(), 1);
        assert_eq!(harness.started(), 4);
        harness.go(true);
        assert_eq!(harness.shown(), 4);
    }

    #[test]
    fn a_frame_painted_before_the_surface_changed_is_not_shown() {
        let harness = Harness::new();
        harness.post();
        harness.started();
        harness.shared.invalidate_frames();
        harness.go(true);
        harness.woken();
        harness.finished(1);
        assert!(harness.shown.try_recv().is_err());
        assert!(harness.shared.frame_failed.load(Ordering::Acquire));
        assert!(harness.shared.frame_stale.load(Ordering::Acquire));
        assert!(!harness.shared.presented.load(Ordering::Acquire));

        harness.post();
        harness.started();
        harness.go(true);
        assert_eq!(harness.shown(), 2);
    }

    #[test]
    fn a_failed_frame_wakes_the_main_thread_and_is_not_stale() {
        let harness = Harness::new();
        harness.post();
        harness.started();
        harness.go(false);
        harness.woken();
        harness.finished(1);
        assert!(harness.shared.frame_failed.load(Ordering::Acquire));
        assert!(!harness.shared.frame_stale.load(Ordering::Acquire));
    }

    #[test]
    fn a_resize_waits_for_the_frame_in_flight_and_is_woken_after() {
        let harness = Harness::new();
        assert!(!harness.shared.frame_in_flight());
        harness.post();
        harness.started();
        assert!(harness.shared.frame_in_flight());
        harness.go(true);
        assert_eq!(harness.shown(), 1);
        harness.woken();
        assert!(!harness.shared.frame_in_flight());
    }

    #[test]
    fn a_shown_frame_wakes_nobody_who_did_not_ask() {
        let harness = Harness::new();
        harness.post();
        harness.started();
        harness.go(true);
        harness.shown();
        harness.finished(1);
        assert!(
            harness
                .woken
                .recv_timeout(Duration::from_millis(50))
                .is_err()
        );
    }

    #[test]
    fn surface_changes_wait_for_a_present_to_end() {
        let shared = Arc::new(Shared::default());
        let (entered, inside) = channel();
        let (leave, leaving) = channel::<()>();
        let presenting = {
            let shared = shared.clone();
            std::thread::spawn(move || {
                shared
                    .present(0, (), |()| {
                        entered.send(()).unwrap();
                        leaving.recv().unwrap();
                    })
                    .is_ok()
            })
        };
        inside.recv_timeout(SOON).unwrap();
        assert!(shared.surface.try_lock().is_none());
        leave.send(()).unwrap();
        assert!(presenting.join().unwrap());
        shared.invalidate_frames();
        assert!(shared.present(0, (), |()| panic!("stale")).is_err());
    }

    #[test]
    fn closing_ends_the_thread_after_the_frame_being_drawn() {
        let harness = Harness::new();
        harness.post();
        harness.started();
        harness.post();
        harness.mailbox.close();
        harness.go(true);
        assert_eq!(harness.shown(), 1);
        drop(harness);
    }

    #[test]
    fn a_panic_wakes_the_main_thread() {
        let shared = Arc::new(Shared::default());
        let mailbox = Arc::new(FrameMailbox::new());
        let (wake, woken) = channel();
        let thread = {
            let (shared, mailbox) = (shared.clone(), mailbox.clone());
            std::thread::spawn(move || {
                render_thread(
                    &shared,
                    &mailbox,
                    &move || {
                        wake.send(()).ok();
                    },
                    &mut NoPacer,
                    |_| panic!("expected by this test"),
                )
            })
        };
        shared.post(&mailbox, FramePacket::default());
        woken.recv_timeout(SOON).unwrap();
        assert!(thread.join().is_err());
        assert!(shared.redraw_wanted.load(Ordering::Acquire));
    }

    #[test]
    fn fast_resizing_never_starves_or_shows_an_old_size() {
        let harness = Harness::new();
        for number in 1..=500 {
            // What a configure does: waits for the frame on its way, then changes the size.
            if harness.shared.frame_in_flight() {
                harness.woken();
            }
            harness.shared.invalidate_frames();
            harness.post();
            assert_eq!(harness.started(), number);
            harness.go(true);
            assert_eq!(harness.shown(), number);
        }
    }

    #[cfg(feature = "test-support")]
    mod glides {
        use super::*;
        use gpui::{LiveScroll, ScrollMotion};
        use std::sync::atomic::AtomicUsize;

        /// Moves 10 pixels a frame for as many frames as are left.
        struct Steps(AtomicUsize);

        impl ScrollMotion for Steps {
            fn step(&self, _: Option<Duration>) -> f32 {
                let left = self.0.load(Ordering::SeqCst);
                self.0.store(left.saturating_sub(1), Ordering::SeqCst);
                if left > 0 { 10. } else { 0. }
            }

            fn is_active(&self) -> bool {
                self.0.load(Ordering::SeqCst) > 0
            }
        }

        struct Glide {
            live: Arc<LiveScroll>,
            steps: Arc<Steps>,
            shared: Arc<Shared>,
            mailbox: Arc<FrameMailbox<FramePacket>>,
            /// What each frame was drawn with: its number, and how far it had moved.
            drawn: Receiver<(u64, i64)>,
            thread: Option<JoinHandle<()>>,
        }

        impl Glide {
            fn new() -> Self {
                let steps = Arc::new(Steps(AtomicUsize::new(0)));
                let live = LiveScroll::new(steps.clone());
                let (shared, mailbox) =
                    (Arc::new(Shared::default()), Arc::new(FrameMailbox::new()));
                let (draw, drawn) = channel();
                let thread = {
                    let (shared, mailbox, live) = (shared.clone(), mailbox.clone(), live.clone());
                    std::thread::spawn(move || {
                        render_thread(&shared, &mailbox, &|| (), &mut NoPacer, |frame| {
                            draw.send((frame.number, live.moved())).ok();
                            (true, false)
                        })
                    })
                };
                live.set_render_waker(Some({
                    let mailbox = mailbox.clone();
                    Arc::new(move || mailbox.nudge())
                }));
                live.set_room(0., 10_000., 1.);
                Self {
                    live,
                    steps,
                    shared,
                    mailbox,
                    drawn,
                    thread: Some(thread),
                }
            }

            fn post(&self) {
                let scene = Scene::with_live_layer_for_test(&self.live);
                self.shared.post(
                    &self.mailbox,
                    FramePacket {
                        scene,
                        ..Default::default()
                    },
                );
                self.live.set_may_move(true);
            }

            fn scroll(&self, steps: usize) {
                self.steps.0.store(steps, Ordering::SeqCst);
                self.live.wake();
            }

            fn drawn(&self) -> (u64, i64) {
                self.drawn.recv_timeout(SOON).unwrap()
            }

            fn nothing_more_is_drawn(&self) {
                assert!(self.drawn.recv_timeout(Duration::from_millis(50)).is_err());
            }
        }

        impl Drop for Glide {
            fn drop(&mut self) {
                self.mailbox.close();
                if let Some(thread) = self.thread.take() {
                    thread.join().ok();
                }
            }
        }

        #[test]
        fn a_glide_goes_on_by_itself_and_then_rests() {
            let glide = Glide::new();
            glide.post();
            assert_eq!(glide.drawn(), (1, 0));
            glide.scroll(5);
            for step in 1..=5 {
                assert_eq!(glide.drawn(), (1, step * 10));
            }
            glide.nothing_more_is_drawn();
        }

        #[test]
        fn a_glide_stops_where_the_painted_rows_do_and_goes_on_with_more() {
            let glide = Glide::new();
            glide.post();
            glide.drawn();
            glide.scroll(80);
            while glide.live.moved() < 500 {
                glide.drawn();
            }
            std::thread::sleep(Duration::from_millis(20));
            assert_eq!(glide.live.moved(), 500);
            glide.live.take_unsynced();
            glide.live.set_room(500., 10_000., 1.);
            glide.post();
            let start = Instant::now();
            while glide.live.moved() < 800 {
                assert!(start.elapsed() < SOON, "stuck at {}", glide.live.moved());
                std::thread::yield_now();
            }
        }

        #[test]
        fn a_glide_does_not_go_on_over_a_surface_that_changed() {
            let glide = Glide::new();
            glide.post();
            glide.drawn();
            glide.shared.invalidate_frames();
            glide.scroll(5);
            glide.nothing_more_is_drawn();
            glide.post();
            assert_eq!(glide.drawn().0, 2);
        }

        #[test]
        fn closing_in_the_middle_of_a_glide_ends_the_thread() {
            let glide = Glide::new();
            glide.post();
            glide.drawn();
            glide.scroll(usize::MAX);
            glide.drawn();
            drop(glide);
        }
    }
}
