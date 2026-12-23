//! The least a phone has to provide for waykit's engine to show a window and take taps.
//! Everything else answers "no" or does nothing.

use crate::keyboard;
use android_activity::{AndroidApp, AndroidAppWaker, InputStatus, MainEvent, PollEvent, input::{InputEvent, MotionAction}};
use anyhow::{Result, anyhow};
use futures::channel::oneshot;
use gpui::*;
use gpui_parley::ParleyTextSystem;
use gpui_render::SwashGlyphRasterizer;
use gpui_wgpu::{FrameBudget, FramePacer, GpuContext, ThreadedRenderer, WgpuSurfaceConfig};
use ndk::native_window::NativeWindow;
use raw_window_handle as rwh;
use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex, mpsc},
    thread::ThreadId,
    time::{Duration, Instant},
};

// Running work.

struct Dispatcher {
    main: ThreadId,
    to_main: mpsc::Sender<RunnableVariant>,
    to_background: mpsc::Sender<RunnableVariant>,
    waker: AndroidAppWaker,
}

impl Dispatcher {
    fn new(waker: AndroidAppWaker) -> (Self, mpsc::Receiver<RunnableVariant>) {
        let (to_main, main_work) = mpsc::channel();
        let (to_background, background_work) = mpsc::channel::<RunnableVariant>();
        let background_work = Arc::new(Mutex::new(background_work));
        for _ in 0..4 {
            let work = background_work.clone();
            std::thread::spawn(move || {
                loop {
                    let next = work.lock().unwrap().recv();
                    let Ok(runnable) = next else { return };
                    runnable.run();
                }
            });
        }
        (Self { main: std::thread::current().id(), to_main, to_background, waker }, main_work)
    }
}

impl PlatformDispatcher for Dispatcher {
    fn is_main_thread(&self) -> bool {
        std::thread::current().id() == self.main
    }
    fn dispatch(&self, runnable: RunnableVariant, _: Priority) {
        if let Err(unsent) = self.to_background.send(runnable) {
            std::mem::forget(unsent);
        }
    }
    fn dispatch_on_main_thread(&self, runnable: RunnableVariant, _: Priority) {
        if let Err(unsent) = self.to_main.send(runnable) {
            std::mem::forget(unsent);
        }
        self.waker.wake();
    }
    fn dispatch_after(&self, duration: Duration, runnable: RunnableVariant) {
        let to_background = self.to_background.clone();
        std::thread::spawn(move || {
            std::thread::sleep(duration);
            if let Err(unsent) = to_background.send(runnable) {
                std::mem::forget(unsent);
            }
        });
    }
    fn spawn_realtime(&self, f: Box<dyn FnOnce() + Send>) {
        std::thread::spawn(f);
    }
}

// The screen and the window.

#[derive(Debug)]
struct Screen(Bounds<Pixels>);

impl PlatformDisplay for Screen {
    fn id(&self) -> DisplayId {
        DisplayId::new(1)
    }
    fn uuid(&self) -> Result<uuid::Uuid> {
        Ok(uuid::Uuid::nil())
    }
    fn bounds(&self) -> Bounds<Pixels> {
        self.0
    }
}

#[derive(Clone, Debug)]
struct Surface(NativeWindow);

impl rwh::HasWindowHandle for Surface {
    fn window_handle(&self) -> Result<rwh::WindowHandle<'_>, rwh::HandleError> {
        self.0.window_handle()
    }
}

impl rwh::HasDisplayHandle for Surface {
    fn display_handle(&self) -> Result<rwh::DisplayHandle<'_>, rwh::HandleError> {
        Ok(rwh::DisplayHandle::android())
    }
}

/// Nothing here moves without this thread, so the drawing one never waits for a frame on its own.
struct Pacer;

impl FramePacer for Pacer {
    fn request_frame(&mut self) {}
    fn wait_for_frame(&mut self, timeout: Duration) {
        std::thread::sleep(timeout.min(Duration::from_millis(8)));
    }
}

#[derive(Default)]
struct Callbacks {
    frame: Option<Box<dyn FnMut(RequestFrameOptions)>>,
    input: Option<Box<dyn FnMut(PlatformInput) -> DispatchEventResult>>,
    active: Option<Box<dyn FnMut(bool)>>,
    resize: Option<Box<dyn FnMut(Size<Pixels>, f32)>>,
}

struct WindowState {
    /// Draws on a thread of its own, while the next frame is made here.
    renderer: RefCell<ThreadedRenderer>,
    size: Cell<Size<DevicePixels>>,
    scale: f32,
    /// Android takes the surface away while the app isn't in front.
    has_surface: Cell<bool>,
    pointer: Cell<Point<Pixels>>,
    input_handler: RefCell<Option<PlatformInputHandler>>,
    callbacks: RefCell<Callbacks>,
    /// Frames drawn since the last report, and the time giving them to the graphics chip took.
    drawn: Cell<u32>,
    drawing: Cell<Duration>,
    /// Finds how much there's time for in a frame.
    budget: RefCell<FrameBudget>,
    /// How long the display shows a frame.
    period: Cell<Duration>,
    /// This frame is for looking at, not for moving: it's drawn as well as can be.
    at_rest: Cell<bool>,
    /// A field got or lost the focus, since the last time round.
    focused: Cell<Option<bool>>,
    /// The field's text or selection changed.
    edited: Cell<bool>,
}

impl WindowState {
    fn bounds(&self) -> Bounds<Pixels> {
        let size = self.size.get();
        let side = |length: DevicePixels| px(length.0 as f32 / self.scale);
        Bounds { origin: Point::default(), size: Size { width: side(size.width), height: side(size.height) } }
    }

    /// Calls one of the callbacks without holding on to it, as it may come back here.
    fn call<F: ?Sized>(&self, which: fn(&mut Callbacks) -> &mut Option<Box<F>>, with: impl FnOnce(&mut F)) {
        let taken = which(&mut self.callbacks.borrow_mut()).take();
        if let Some(mut callback) = taken {
            with(&mut callback);
            which(&mut self.callbacks.borrow_mut()).get_or_insert(callback);
        }
    }

    fn input(&self, input: PlatformInput) {
        self.call(|c| &mut c.input, |callback| {
            callback(input);
        });
    }
}

struct AndroidWindow(Rc<WindowState>, Rc<Screen>);

impl rwh::HasWindowHandle for AndroidWindow {
    fn window_handle(&self) -> Result<rwh::WindowHandle<'_>, rwh::HandleError> {
        Err(rwh::HandleError::Unavailable)
    }
}

impl rwh::HasDisplayHandle for AndroidWindow {
    fn display_handle(&self) -> Result<rwh::DisplayHandle<'_>, rwh::HandleError> {
        Ok(rwh::DisplayHandle::android())
    }
}

impl PlatformWindow for AndroidWindow {
    fn bounds(&self) -> Bounds<Pixels> {
        self.0.bounds()
    }
    fn is_maximized(&self) -> bool {
        true
    }
    fn window_bounds(&self) -> WindowBounds {
        WindowBounds::Fullscreen(self.0.bounds())
    }
    fn content_size(&self) -> Size<Pixels> {
        self.0.bounds().size
    }
    fn resize(&mut self, _: Size<Pixels>) {}
    fn scale_factor(&self) -> f32 {
        self.0.scale
    }
    fn appearance(&self) -> WindowAppearance {
        WindowAppearance::Dark
    }
    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        Some(self.1.clone())
    }
    fn mouse_position(&self) -> Point<Pixels> {
        self.0.pointer.get()
    }
    fn modifiers(&self) -> Modifiers {
        Modifiers::default()
    }
    fn capslock(&self) -> Capslock {
        Capslock::default()
    }
    fn set_input_handler(&mut self, handler: PlatformInputHandler) {
        *self.0.input_handler.borrow_mut() = Some(handler);
    }
    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.0.input_handler.borrow_mut().take()
    }
    fn prompt(&self, _: PromptLevel, _: &str, _: Option<&str>, _: &[PromptButton]) -> Option<oneshot::Receiver<usize>> {
        None
    }
    fn activate(&self, _: Option<&str>) -> bool {
        true
    }
    fn is_active(&self) -> bool {
        true
    }
    fn is_hovered(&self) -> bool {
        true
    }
    fn background_appearance(&self) -> WindowBackgroundAppearance {
        WindowBackgroundAppearance::Opaque
    }
    fn set_title(&mut self, _: &str) {}
    fn set_background_appearance(&self, _: WindowBackgroundAppearance) {}
    fn minimize(&self) {}
    fn zoom(&self) {}
    fn toggle_fullscreen(&self) {}
    fn is_fullscreen(&self) -> bool {
        true
    }
    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        self.0.callbacks.borrow_mut().frame = Some(callback);
    }
    fn on_input(&self, callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        self.0.callbacks.borrow_mut().input = Some(callback);
    }
    fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.0.callbacks.borrow_mut().active = Some(callback);
    }
    fn on_hover_status_change(&self, _: Box<dyn FnMut(bool)>) {}
    fn on_resize(&self, callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        self.0.callbacks.borrow_mut().resize = Some(callback);
    }
    fn on_moved(&self, _: Box<dyn FnMut()>) {}
    fn on_should_close(&self, _: Box<dyn FnMut() -> bool>) {}
    fn on_hit_test_window_control(&self, _: Box<dyn FnMut() -> Option<WindowControlArea>>) {}
    fn on_close(&self, _: Box<dyn FnOnce()>) {}
    fn on_appearance_changed(&self, _: Box<dyn FnMut()>) {}
    fn draw(&self, scene: &Scene) {
        if self.0.has_surface.get() {
            let level = if self.0.at_rest.get() { 0 } else { self.0.budget.borrow().level() };
            let mut renderer = self.0.renderer.borrow_mut();
            renderer.set_glass_level(level);
            renderer.draw(scene);
            self.0.drawn.set(self.0.drawn.get() + 1);
        }
    }
    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.0.renderer.borrow().sprite_atlas().clone()
    }
    fn is_subpixel_rendering_supported(&self) -> bool {
        false
    }
    fn gpu_specs(&self) -> Option<GpuSpecs> {
        None
    }
    fn text_input_state_changed(&self, change: TextInputStateChange) {
        match change {
            TextInputStateChange::FocusGained => self.0.focused.set(Some(true)),
            TextInputStateChange::FocusLost => self.0.focused.set(Some(false)),
            TextInputStateChange::SelectionChanged | TextInputStateChange::ContentChanged => self.0.edited.set(true),
        }
    }
    fn update_ime_position(&self, _: Bounds<Pixels>) {}
}

// The platform.

/// Asks for the screen's highest refresh rate: apps get 60 a second unless they do.
fn fastest(window: &NativeWindow) {
    if let Err(error) = window.set_frame_rate(120., ndk::native_window::FrameRateCompatibility::Default) {
        log::warn!("the refresh rate stays as it is: {error}");
    }
}

static APP: std::sync::OnceLock<AndroidApp> = std::sync::OnceLock::new();

/// Keeps the screen on while the app is in front, or lets it turn off as usual.
pub fn keep_awake(awake: bool) {
    use android_activity::WindowManagerFlags;
    if let Some(app) = APP.get() {
        let (keep, none) = (WindowManagerFlags::KEEP_SCREEN_ON, WindowManagerFlags::empty());
        if awake { app.set_window_flags(keep, none) } else { app.set_window_flags(none, keep) }
    }
}

/// `adb shell setprop debug.waykit.free 1`: draws as fast as it can instead of with the screen, to
/// see what drawing costs.
fn unpaced() -> Option<gpui_wgpu::wgpu::PresentMode> {
    let free = std::process::Command::new("getprop").arg("debug.waykit.free").output().is_ok_and(|o| o.stdout.starts_with(b"1"));
    free.then_some(gpui_wgpu::wgpu::PresentMode::Mailbox)
}

struct Gestures;

impl PlatformGestures for Gestures {
    fn tuning(&self) -> GestureTuning {
        GestureTuning { scroll_physics: ScrollPhysics::android(), ..GestureTuning::default() }
    }
}

struct Layout;

impl PlatformKeyboardLayout for Layout {
    fn id(&self) -> &str {
        "us"
    }
    fn name(&self) -> &str {
        "US"
    }
}

pub struct AndroidPlatform {
    app: AndroidApp,
    background: BackgroundExecutor,
    foreground: ForegroundExecutor,
    text: Arc<dyn PlatformTextSystem>,
    work: mpsc::Receiver<RunnableVariant>,
    gpu: GpuContext,
    window: RefCell<Option<(AnyWindowHandle, Rc<WindowState>)>>,
    /// The field as the keyboard knows it, while one has the focus.
    typing: RefCell<Option<keyboard::Field>>,
    quit: Cell<bool>,
}

impl AndroidPlatform {
    pub fn new(app: AndroidApp) -> Self {
        keyboard::start(&app);
        APP.set(app.clone()).ok();
        if let Some(folder) = app.internal_data_path() {
            gpui_wgpu::keep_pipelines_in(folder.join("pipelines"));
        }
        let (dispatcher, work) = Dispatcher::new(app.create_waker());
        let dispatcher = Arc::new(dispatcher);
        let text = Arc::new(ParleyTextSystem::new(SwashGlyphRasterizer::default()).with_system_fallback_family("Roboto").with_fallback_families(["Roboto", "Noto Naskh Arabic UI"]));
        let fonts: Vec<_> = ["Roboto-Regular.ttf", "NotoNaskhArabicUI-Regular.ttf"].iter().filter_map(|name| std::fs::read(Path::new("/system/fonts").join(name)).ok()).map(std::borrow::Cow::Owned).collect();
        log::info!("{} fonts", fonts.len());
        if let Err(error) = text.add_fonts(fonts) {
            log::error!("fonts: {error:#}");
        }
        Self {
            app,
            background: BackgroundExecutor::new(dispatcher.clone()),
            foreground: ForegroundExecutor::new(dispatcher),
            text,
            work,
            gpu: GpuContext::default(),
            window: RefCell::new(None),
            typing: RefCell::new(None),
            quit: Cell::new(false),
        }
    }

    /// How long the display shows each frame now.
    fn period(&self) -> Duration {
        let rate = crate::java::call(&self.app, "refreshRate", |env, activity| env.call_method(activity, "refreshRate", "()F", &[])?.f());
        Duration::from_secs_f32(1. / rate.unwrap_or(60.).clamp(24., 480.))
    }

    fn scale(&self) -> f32 {
        // Android's "density" counts from 160 dots an inch.
        self.app.config().density().map_or(2., |density| density as f32 / 160.)
    }

    fn screen(&self) -> Rc<Screen> {
        let scale = self.scale();
        let size = self.app.native_window().map_or((720, 1600), |w| (w.width(), w.height()));
        Rc::new(Screen(Bounds { origin: Point::default(), size: Size { width: px(size.0 as f32 / scale), height: px(size.1 as f32 / scale) } }))
    }

    fn state(&self) -> Option<Rc<WindowState>> {
        self.window.borrow().as_ref().map(|(_, state)| state.clone())
    }

    /// The surface changed size: the phone was turned.
    fn resized(&self) {
        if let (Some(state), Some(native)) = (self.state(), self.app.native_window()) {
            let size = Size { width: DevicePixels(native.width()), height: DevicePixels(native.height()) };
            if size != state.size.get() && size.width.0 > 0 {
                state.size.set(size);
                state.renderer.borrow_mut().update_drawable_size(size);
                let bounds = state.bounds();
                state.call(|c| &mut c.resize, |callback| callback(bounds.size, state.scale));
            }
        }
    }

    /// Android gave a new surface: the app is in front again.
    fn back(&self) {
        let (Some(state), Some(native)) = (self.state(), self.app.native_window()) else { return };
        let size = Size { width: DevicePixels(native.width()), height: DevicePixels(native.height()) };
        let config = WgpuSurfaceConfig { size, transparent: false, preferred_present_mode: unpaced() };
        fastest(&native);
        let done = match self.gpu.borrow().as_ref() {
            Some(gpu) => state.renderer.borrow().replace_surface(&Surface(native), config, &gpu.instance),
            None => Err(anyhow!("no graphics")),
        };
        match done {
            Ok(()) => {
                state.has_surface.set(true);
                self.resized();
                state.call(|c| &mut c.frame, |callback| callback(RequestFrameOptions { force_render: true, ..Default::default() }));
                log::info!("back in front");
            }
            Err(error) => log::error!("couldn't draw again: {error:#}"),
        }
    }

    /// Passes text between the keyboard and the focused field.
    fn typing(&self) {
        let Some(state) = self.state() else { return };
        let focused = state.focused.take();
        if focused == Some(false) {
            *self.typing.borrow_mut() = None;
            keyboard::hide(&self.app);
        }
        let typed = keyboard::typed();
        let edited = state.edited.take();
        if focused != Some(true) && typed.is_none() && !edited {
            return;
        }
        // Taken out while it's used: it calls back into the window.
        let Some(mut handler) = state.input_handler.borrow_mut().take() else {
            // It comes with the next frame.
            if focused == Some(true) {
                state.focused.set(focused);
            }
            return;
        };
        if let Some(now) = keyboard::read(&mut handler) {
            let known = self.typing.borrow().clone();
            if focused == Some(true) {
                keyboard::show(&self.app, &now);
                *self.typing.borrow_mut() = Some(now);
            } else if let (Some(typed), Some(_)) = (typed, &known) {
                keyboard::write(&mut handler, &now, &typed);
                *self.typing.borrow_mut() = Some(typed);
            } else if known.is_some_and(|known| known != now) {
                keyboard::changed(&self.app, &now);
                *self.typing.borrow_mut() = Some(now);
            }
        }
        state.input_handler.borrow_mut().get_or_insert(handler);
    }

    fn touches(&self) {
        let Some(state) = self.state() else { return };
        let Ok(mut events) = self.app.input_events_iter() else { return };
        let mut touches = Vec::new();
        // Android counts nanoseconds on the clock `Instant` uses, which doesn't say its number.
        let (now, mut clock) = (Instant::now(), libc::timespec { tv_sec: 0, tv_nsec: 0 });
        // SAFETY: `clock` outlives the call.
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut clock) };
        let now_ns = clock.tv_sec as i64 * 1_000_000_000 + clock.tv_nsec as i64;
        let when = |ns: i64| now.checked_sub(Duration::from_nanos((now_ns - ns).max(0) as u64)).unwrap_or(now);
        while events.next(|event| {
            let InputEvent::MotionEvent(motion) = event else { return InputStatus::Unhandled };
            let phase = match motion.action() {
                MotionAction::Down | MotionAction::PointerDown => TouchPhase::Started,
                MotionAction::Up | MotionAction::PointerUp => TouchPhase::Ended,
                MotionAction::Move => TouchPhase::Moved,
                MotionAction::Cancel => TouchPhase::Cancelled,
                _ => return InputStatus::Unhandled,
            };
            // A finger going down or up is one of them; moving can be all.
            let all = matches!(phase, TouchPhase::Moved | TouchPhase::Cancelled);
            for (at, pointer) in motion.pointers().enumerate() {
                if all || at == motion.pointer_index() {
                    // Where it was since the last event: a flick's speed is in these.
                    for past in pointer.history() {
                        let position = point(px(past.x() / state.scale), px(past.y() / state.scale));
                        touches.push(TouchEvent { id: TouchId(pointer.pointer_id() as u64), phase: TouchPhase::Moved, position, time: Some(when(past.event_time())), ..Default::default() });
                    }
                    let position = point(px(pointer.x() / state.scale), px(pointer.y() / state.scale));
                    touches.push(TouchEvent { id: TouchId(pointer.pointer_id() as u64), phase, position, time: Some(when(motion.event_time())), ..Default::default() });
                }
            }
            InputStatus::Handled
        }) {}
        drop(events);
        for touch in touches {
            state.pointer.set(touch.position);
            state.input(PlatformInput::Touch(touch));
        }
    }
}

impl Platform for AndroidPlatform {
    fn background_executor(&self) -> BackgroundExecutor {
        self.background.clone()
    }
    fn foreground_executor(&self) -> ForegroundExecutor {
        self.foreground.clone()
    }
    fn text_system(&self) -> Arc<dyn PlatformTextSystem> {
        self.text.clone()
    }
    fn gestures(&self) -> Option<Rc<dyn PlatformGestures>> {
        Some(Rc::new(Gestures))
    }

    fn run(&self, on_finish_launching: Box<dyn 'static + FnOnce()>) {
        let mut launch = Some(on_finish_launching);
        let (mut first_frame, mut moving) = (true, false);
        // When something last moved, if that was drawn less well than it could be.
        let (mut unrefined, mut asked_period) = (None, None::<Instant>);
        // The latest frame was one of those that are only for looking at.
        let mut is_refined = false;
        let (mut first_shown, mut last_shown, mut shown_since) = (true, None, 0);
        let (mut reported, mut making, mut slowest) = (Instant::now(), Duration::ZERO, Duration::ZERO);
        while !self.quit.get() {
            let mut events = Vec::new();
            // Wakes for touches and work, and when a frame is drawn; else about once a frame.
            let wait = match self.state() {
                Some(state) if !state.has_surface.get() => Duration::from_millis(200),
                Some(state) if moving && state.renderer.borrow().has_waiting_frame() => Duration::from_millis(1),
                Some(_) if moving => Duration::ZERO,
                _ => Duration::from_millis(8),
            };
            self.app.poll_events(Some(wait), |event| {
                if let PollEvent::Main(event) = event {
                    match event {
                        MainEvent::InitWindow { .. } => events.push("window"),
                        MainEvent::TerminateWindow { .. } => {
                            // Must be let go of before this returns.
                            if let Some(state) = self.state() {
                                state.has_surface.set(false);
                                state.renderer.borrow().unconfigure_surface();
                            }
                        }
                        MainEvent::WindowResized { .. } | MainEvent::ConfigChanged { .. } => events.push("size"),
                        MainEvent::Resume { .. } => events.push("front"),
                        MainEvent::Pause => events.push("away"),
                        MainEvent::Destroy => self.quit.set(true),
                        _ => {}
                    }
                }
            });
            for event in events {
                match (event, self.state()) {
                    ("window", None) => {
                        if let Some(launch) = launch.take() {
                            launch();
                        }
                    }
                    ("front" | "away", Some(state)) => {
                        let active = state.callbacks.borrow_mut().active.take();
                        if let Some(mut active) = active {
                            active(event == "front");
                            state.callbacks.borrow_mut().active.get_or_insert(active);
                        }
                    }
                    ("window", Some(_)) => self.back(),
                    _ => self.resized(),
                }
            }
            while let Ok(runnable) = self.work.try_recv() {
                runnable.run();
            }
            self.touches();
            self.typing();
            if let Some(state) = self.state()
                && state.has_surface.get()
            {
                // It changes: saving power, or with what's on the screen.
                if asked_period.is_none_or(|asked| asked.elapsed() > Duration::from_secs(2)) {
                    asked_period = Some(Instant::now());
                    state.period.set(self.period());
                }
                for (shown, took) in state.renderer.borrow().take_shown() {
                    state.drawing.set(state.drawing.get() + took);
                    slowest = slowest.max(last_shown.replace(shown).map_or(took, |last: Instant| shown - last).min(Duration::from_millis(400)));
                    shown_since += 1;
                    if !is_refined {
                        state.budget.borrow_mut().frame(shown, state.period.get());
                    }
                    if std::mem::take(&mut first_shown) {
                        log::info!("first frame");
                        crate::java::call(&self.app, "ready", |env, activity| env.call_method(activity, "ready", "()V", &[]).map(drop));
                        state.call(|c| &mut c.active, |callback| callback(true));
                    }
                }
                // The next one can be made while one is drawn, but not more than that.
                if !state.renderer.borrow().has_waiting_frame() {
                    let drew_glass = state.renderer.borrow().take_drew_glass();
                    if drew_glass && !is_refined && state.budget.borrow().level() > 0 {
                        unrefined = Some(Instant::now());
                    }
                    // Once it rests, one more frame has everything that was left out while it moved.
                    let refines = unrefined.is_some_and(|since: Instant| since.elapsed() > Duration::from_millis(90));
                    state.at_rest.set(refines);
                    let options = RequestFrameOptions { force_render: first_frame || refines, ..Default::default() };
                    let (started, before) = (Instant::now(), state.drawn.get());
                    state.call(|c| &mut c.frame, |callback| callback(options));
                    first_frame = false;
                    moving = state.drawn.get() != before;
                    if moving {
                        making += started.elapsed();
                        is_refined = refines;
                    }
                    if refines {
                        unrefined = None;
                    }
                }
                if !moving && shown_since == 0 {
                    last_shown = None;
                }
                if reported.elapsed() >= Duration::from_secs(1) {
                    let (made, passed) = (state.drawn.take(), reported.elapsed());
                    if shown_since > 0 {
                        let each = |time: Duration, count: u32| time.as_secs_f32() * 1000. / count.max(1) as f32;
                        log::info!("{:.0} frames a second; made in {:.1} ms, drawn in {:.1}; longest between two {:.1}; glass at {}", shown_since as f32 / passed.as_secs_f32(), each(making, made), each(state.drawing.take(), shown_since), slowest.as_secs_f32() * 1000., state.budget.borrow().level());
                    }
                    state.drawing.set(Duration::ZERO);
                    (reported, making, slowest, shown_since) = (Instant::now(), Duration::ZERO, Duration::ZERO, 0);
                }
            }
        }
    }

    fn open_window(&self, handle: AnyWindowHandle, _: WindowParams) -> Result<Box<dyn PlatformWindow>> {
        let native = self.app.native_window().ok_or_else(|| anyhow!("Android hasn't given a window yet"))?;
        let size = Size { width: DevicePixels(native.width()), height: DevicePixels(native.height()) };
        fastest(&native);
        let config = WgpuSurfaceConfig { size, transparent: false, preferred_present_mode: unpaced() };
        let waker = self.app.create_waker();
        let renderer = ThreadedRenderer::new(self.gpu.clone(), &Surface(native), config, None, None, Box::new(Pacer), move || waker.wake())?;
        log::info!("window {}x{} at {}x", size.width.0, size.height.0, self.scale());
        let state = Rc::new(WindowState {
            renderer: RefCell::new(renderer),
            size: Cell::new(size),
            scale: self.scale(),
            has_surface: Cell::new(true),
            pointer: Cell::default(),
            input_handler: RefCell::new(None),
            callbacks: RefCell::default(),
            drawn: Cell::new(0),
            drawing: Cell::new(Duration::ZERO),
            budget: RefCell::default(),
            period: Cell::new(Duration::from_micros(16_667)),
            at_rest: Cell::new(false),
            focused: Cell::new(None),
            edited: Cell::new(false),
        });
        *self.window.borrow_mut() = Some((handle, state.clone()));
        Ok(Box::new(AndroidWindow(state, self.screen())))
    }

    fn quit(&self) {
        self.quit.set(true);
    }
    fn restart(&self, _: Option<PathBuf>, _: Vec<std::ffi::OsString>) {}
    fn activate(&self, _: bool) {}
    fn hide(&self) {}
    fn hide_other_apps(&self) {}
    fn unhide_other_apps(&self) {}
    fn displays(&self) -> Vec<Rc<dyn PlatformDisplay>> {
        vec![self.screen()]
    }
    fn primary_display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        Some(self.screen())
    }
    fn active_window(&self) -> Option<AnyWindowHandle> {
        self.window.borrow().as_ref().map(|(handle, _)| *handle)
    }
    fn window_appearance(&self) -> WindowAppearance {
        WindowAppearance::Dark
    }
    fn open_url(&self, _: &str) {}
    fn on_open_urls(&self, _: Box<dyn FnMut(Vec<String>)>) {}
    fn register_url_scheme(&self, _: &str) -> Task<Result<()>> {
        Task::ready(Ok(()))
    }
    fn prompt_for_paths(&self, _: PathPromptOptions) -> oneshot::Receiver<Result<Option<Vec<PathBuf>>>> {
        oneshot::channel().1
    }
    fn prompt_for_new_path(&self, _: &Path, _: Option<&str>) -> oneshot::Receiver<Result<Option<PathBuf>>> {
        oneshot::channel().1
    }
    fn can_select_mixed_files_and_dirs(&self) -> bool {
        false
    }
    fn reveal_path(&self, _: &Path) {}
    fn open_with_system(&self, _: &Path) {}
    fn on_quit(&self, _: Box<dyn FnMut() -> bool>) {}
    fn on_reopen(&self, _: Box<dyn FnMut()>) {}
    fn on_system_wake(&self, _: Box<dyn FnMut()>) {}
    fn set_menus(&self, _: Vec<Menu>, _: &Keymap) {}
    fn set_dock_menu(&self, _: Vec<MenuItem>, _: &Keymap) {}
    fn on_app_menu_action(&self, _: Box<dyn FnMut(&dyn Action)>) {}
    fn on_will_open_app_menu(&self, _: Box<dyn FnMut()>) {}
    fn on_validate_app_menu_command(&self, _: Box<dyn FnMut(&dyn Action) -> bool>) {}
    fn thermal_state(&self) -> ThermalState {
        ThermalState::Nominal
    }
    fn on_thermal_state_change(&self, _: Box<dyn FnMut()>) {}
    fn app_path(&self) -> Result<PathBuf> {
        Err(anyhow!("no path on Android"))
    }
    fn path_for_auxiliary_executable(&self, _: &str) -> Result<PathBuf> {
        Err(anyhow!("no other programs on Android"))
    }
    fn set_cursor_style(&self, _: CursorStyle) {}
    fn hide_cursor_until_mouse_moves(&self) {}
    fn is_cursor_visible(&self) -> bool {
        false
    }
    fn should_auto_hide_scrollbars(&self) -> bool {
        true
    }
    fn read_from_clipboard(&self) -> Option<ClipboardItem> {
        crate::java::copied(&self.app).map(ClipboardItem::new_string)
    }
    fn write_to_clipboard(&self, item: ClipboardItem) {
        if let Some(text) = item.text() {
            crate::java::copy(&self.app, &text);
        }
    }
    fn write_credentials(&self, _: &str, _: &str, _: &[u8]) -> Task<Result<()>> {
        Task::ready(Err(anyhow!("not in this experiment")))
    }
    fn read_credentials(&self, _: &str) -> Task<Result<Option<(String, Vec<u8>)>>> {
        Task::ready(Ok(None))
    }
    fn delete_credentials(&self, _: &str) -> Task<Result<()>> {
        Task::ready(Ok(()))
    }
    fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout> {
        Box::new(Layout)
    }
    fn keyboard_mapper(&self) -> Rc<dyn PlatformKeyboardMapper> {
        Rc::new(DummyKeyboardMapper)
    }
    fn on_keyboard_layout_change(&self, _: Box<dyn FnMut()>) {}
}
