//! Plays video and sound, with [alhazen](https://github.com/alhazen-rs/alhazen-core).

mod controls;
mod icons;
mod previews;

pub use controls::{ControlsLook, QualityChosen, SubtitlesChosen, VideoControls};
use previews::Previews;

use alhazen_core::{FrameFormat, Player, PlayerConfig, Source, VideoFrame};
pub use alhazen_core::{PlayerEvent, PlayerState, subtitle::SubtitleTrack};
use gpui::{
    App, AppContext, Bounds, Context, Corners, DevicePixels, Element, ElementId, Entity, EntityId,
    EventEmitter, GlobalElementId, InspectorElementId, IntoElement, LayoutId, ObjectFit, Pixels,
    Refineable as _, Size, Style, StyleRefinement, Styled, Task, VideoFrameParams, VideoPixels,
    Window, size,
};
use std::{
    collections::HashSet,
    mem, panic,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

/// How often a due frame is looked for while playing. Display frames are longer than this.
const LOOK_FOR_FRAME_EVERY: Duration = Duration::from_millis(2);

/// How often what happened to a player is looked for.
const LOOK_EVERY: Duration = Duration::from_millis(16);

/// Plays one video. Show it with [`video`].
pub struct VideoPlayer {
    /// Names the video's texture.
    id: u64,
    player: Option<Arc<Player>>,
    state: PlayerState,
    frame: Option<VideoFrame>,
    /// The frame, when it's in the decoder's GPU memory, as the renderer draws it.
    #[cfg(target_os = "linux")]
    gpu_frame: Option<Arc<gpui::GpuVideoFrame>>,
    /// Whether frames are copied through the CPU even where the GPU could draw them as they
    /// are: for HDR video, which is tone-mapped on the way, or once the GPU couldn't.
    copies: bool,
    /// Goes up with each frame shown.
    number: u64,
    shown_size: Option<(u32, u32)>,
    plays: bool,
    /// Where to go once it's open.
    start: Option<Duration>,
    volume: f32,
    muted: bool,
    speed: f64,
    /// What shows it, to be drawn again for the next frame.
    views: HashSet<EntityId>,
    source: String,
    /// Names the texture of the hover pictures.
    preview_id: u64,
    previews: Option<Previews>,
    _open: Task<()>,
    _watch: Option<Task<()>>,
}

impl EventEmitter<PlayerEvent> for VideoPlayer {}

impl VideoPlayer {
    /// Opens a file's path or a URL, without blocking.
    pub fn new(source: impl Into<String>, cx: &mut Context<Self>) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let id = NEXT_ID.fetch_add(2, Ordering::Relaxed);
        let preview_id = id + 1;
        cx.on_release(move |_, cx| {
            cx.drop_video(id, None);
            cx.drop_video(preview_id, None);
        })
        .detach();
        let source = source.into();
        let mut this = Self {
            id,
            player: None,
            state: PlayerState::Loading,
            frame: None,
            #[cfg(target_os = "linux")]
            gpu_frame: None,
            copies: false,
            number: 0,
            shown_size: None,
            plays: false,
            start: None,
            volume: 1.,
            muted: false,
            speed: 1.,
            views: HashSet::new(),
            source,
            preview_id,
            previews: None,
            _open: Task::ready(()),
            _watch: None,
        };
        this.open(None, cx);
        this
    }

    /// Opens the source, from `at` if given, without blocking. Frames come from the decoder's
    /// GPU memory where the renderer can draw them so, unless `copies` says otherwise.
    fn open(&mut self, at: Option<Duration>, cx: &mut Context<Self>) {
        #[cfg(target_os = "linux")]
        let frame_formats = if gpui::gpu_video_frames_supported() && !self.copies {
            vec![FrameFormat::DmaBuf, FrameFormat::Bgra]
        } else {
            vec![FrameFormat::Bgra]
        };
        #[cfg(not(target_os = "linux"))]
        let frame_formats = vec![FrameFormat::Bgra];
        let opened_source = self.source.clone();
        let open = cx.spawn(async move |this, cx| {
            let opened = cx
                .background_executor()
                .spawn(async move {
                    let config = PlayerConfig {
                        prefer_hardware: true,
                        frame_formats,
                        ..PlayerConfig::default()
                    };
                    Player::open(Source::parse(&opened_source)?, config).map(Arc::new)
                })
                .await;
            let player = match opened {
                Ok(player) => player,
                Err(error) => {
                    let error = Arc::new(error);
                    this.update(cx, |this, cx| {
                        this.state = PlayerState::Error(error.clone());
                        cx.emit(PlayerEvent::Error(error));
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };
            let events = player.events();
            let ready = this.update(cx, |this, cx| {
                player.set_volume(this.volume);
                player.set_muted(this.muted);
                player.set_speed(this.speed);
                player.set_max_output_size(this.shown_size);
                if let Some(at) = this.start.take().or(at) {
                    player.seek(at);
                }
                if this.plays {
                    player.play();
                }
                this.state = player.state();
                this.watch(player.clone(), cx);
                this.player = Some(player);
                cx.notify();
            });
            if ready.is_err() {
                return;
            }
            loop {
                let happened: Vec<_> = events.try_iter().collect();
                if !happened.is_empty() {
                    let updated = this.update(cx, |this, cx| {
                        for event in happened {
                            if let PlayerEvent::StateChanged(state) = &event {
                                this.state = state.clone();
                            }
                            cx.emit(event);
                        }
                        cx.notify();
                    });
                    if updated.is_err() {
                        break;
                    }
                }
                cx.background_executor().timer(LOOK_EVERY).await;
            }
        });
        self._open = open;
    }

    /// Plays, or goes on. It may be called before the video is open.
    pub fn play(&mut self, cx: &mut Context<Self>) {
        self.plays = true;
        if let Some(player) = &self.player {
            player.play();
        }
        cx.notify();
    }

    /// Pauses.
    pub fn pause(&mut self, cx: &mut Context<Self>) {
        self.plays = false;
        if let Some(player) = &self.player {
            player.pause();
        }
        cx.notify();
    }

    /// Goes to a moment. It may be called before the video is open.
    pub fn seek(&mut self, to: Duration, cx: &mut Context<Self>) {
        if let Some(player) = &self.player {
            player.seek(to);
        } else {
            self.start = Some(to);
        }
        cx.notify();
    }

    /// Sets the volume, from 0 to 1.
    pub fn set_volume(&mut self, volume: f32, cx: &mut Context<Self>) {
        self.volume = volume.clamp(0., 1.);
        if let Some(player) = &self.player {
            player.set_volume(self.volume);
        }
        cx.notify();
    }

    /// Sets whether it's silent.
    pub fn set_muted(&mut self, muted: bool, cx: &mut Context<Self>) {
        self.muted = muted;
        if let Some(player) = &self.player {
            player.set_muted(muted);
        }
        cx.notify();
    }

    /// Sets how fast it plays. 1 is as it was recorded.
    pub fn set_speed(&mut self, speed: f64, cx: &mut Context<Self>) {
        self.speed = speed;
        if let Some(player) = &self.player {
            player.set_speed(speed);
        }
        cx.notify();
    }

    /// Starts making small pictures of moments along the video in the background, for hovering
    /// a playback bar. [`VideoControls`] does this itself.
    pub fn make_previews(&mut self) {
        if self.previews.is_none() {
            self.previews = Some(Previews::start(self.source.clone()));
        }
    }

    /// The picture made nearest to `at`, and which one it is, once [`Self::make_previews`] was
    /// called. Asks for it to be made next if it isn't yet.
    pub(crate) fn preview(&self, at: Duration) -> Option<(usize, VideoFrame)> {
        self.previews.as_ref()?.at(at)
    }

    /// How loud it is, from 0 to 1.
    pub fn volume(&self) -> f32 {
        self.volume
    }

    /// Whether it's silent.
    pub fn is_muted(&self) -> bool {
        self.muted
    }

    /// How fast it plays.
    pub fn speed(&self) -> f64 {
        self.speed
    }

    /// Whether it was asked to play, even if it's still loading.
    pub fn wants_to_play(&self) -> bool {
        self.plays && !matches!(self.state, PlayerState::Ended | PlayerState::Error(_))
    }

    /// What it's doing.
    pub fn state(&self) -> &PlayerState {
        &self.state
    }

    /// Whether it's playing now.
    pub fn is_playing(&self) -> bool {
        matches!(self.state, PlayerState::Playing)
    }

    /// Where it is.
    pub fn position(&self) -> Duration {
        self.player
            .as_ref()
            .map_or(Duration::ZERO, |player| player.position())
    }

    /// How long it is, if that's known.
    pub fn duration(&self) -> Option<Duration> {
        self.player.as_ref().and_then(|player| player.duration())
    }

    /// What's decoding it, how its frames get to the screen (`zero-copy` when they're drawn
    /// straight from the decoder's GPU memory, `gpu` or `cpu` where they're converted and
    /// copied), and how many frames came too late to be shown.
    pub fn stats(&self) -> Option<(&'static str, &'static str, u64)> {
        let stats = self.player.as_ref()?.stats();
        Some((
            stats.video_backend.unwrap_or("none"),
            stats.conversion,
            stats.frames_dropped,
        ))
    }

    /// How many frames were shown.
    pub fn frames_shown(&self) -> u64 {
        self.number
    }

    /// Has what shows it drawn again whenever another frame is due, and not before.
    fn watch(&mut self, player: Arc<Player>, cx: &mut Context<Self>) {
        self._watch = Some(cx.spawn(async move |this, cx| {
            let mut last = None;
            loop {
                let executor = cx.background_executor().clone();
                let player = player.clone();
                // Not on the main thread, which has other things to do.
                let due = cx
                    .background_executor()
                    .spawn(async move {
                        loop {
                            let every = if matches!(player.state(), PlayerState::Playing) {
                                LOOK_FOR_FRAME_EVERY
                            } else {
                                LOOK_EVERY
                            };
                            executor.timer(every).await;
                            let due = player.current_frame().map(|frame| frame.pts());
                            if due != last {
                                break due;
                            }
                        }
                    })
                    .await;
                last = due;
                let updated = this.update(cx, |this, cx| {
                    for view in mem::take(&mut this.views) {
                        AppContext::notify(&mut **cx, view);
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        }));
    }

    /// Takes the frame that's due now. Whether it's another one than before.
    fn take_due_frame(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(due) = self
            .player
            .as_ref()
            .and_then(|player| player.current_frame())
        else {
            return false;
        };
        let is_new = match (&self.frame, &due) {
            (Some(VideoFrame::Bgra { bgra: old, .. }), VideoFrame::Bgra { bgra, .. }) => {
                !Arc::ptr_eq(old, bgra)
                    || self.frame.as_ref().map(VideoFrame::pts) != Some(due.pts())
            }
            (Some(old), due) => {
                old.pts() != due.pts() || std::mem::discriminant(old) != std::mem::discriminant(due)
            }
            (None, _) => true,
        };
        if !is_new {
            return false;
        }
        #[cfg(target_os = "linux")]
        {
            self.gpu_frame = None;
            if let VideoFrame::DmaBuf(picture) = &due {
                let drawable = gpui::gpu_video_frames_supported()
                    && !picture.color().transfer.is_hdr()
                    && picture.color().matrix != alhazen_core::color::ColorMatrix::Bt2020;
                self.gpu_frame = drawable.then(|| gpu_frame(picture)).flatten();
                if self.gpu_frame.is_none() {
                    // Copied from now on, from where it is. The old player stops first, so its
                    // sound doesn't go on next to the new one's.
                    self.copies = true;
                    let at = self.position();
                    if let Some(old) = self.player.take() {
                        old.pause();
                    }
                    self._watch = None;
                    self.frame = None;
                    self.open(Some(at), cx);
                    return false;
                }
            }
        }
        self.frame = Some(due);
        self.number += 1;
        true
    }

    fn set_shown_size(&mut self, shown: (u32, u32)) {
        if self.shown_size != Some(shown) {
            self.shown_size = Some(shown);
            if let Some(player) = &self.player {
                player.set_max_output_size(Some(shown));
            }
        }
    }

    fn is_busy(&self) -> bool {
        matches!(self.state, PlayerState::Playing | PlayerState::Buffering)
    }
}

/// Shows what `player` plays. Style it like a `div`.
pub fn video(player: &Entity<VideoPlayer>) -> Video {
    Video {
        player: player.clone(),
        style: StyleRefinement::default(),
        fit: ObjectFit::Contain,
    }
}

/// Shows what a [`VideoPlayer`] plays. Made by [`video`].
pub struct Video {
    player: Entity<VideoPlayer>,
    style: StyleRefinement,
    fit: ObjectFit,
}

impl Video {
    /// Sets how the picture fills its place. It's all shown unless this says otherwise.
    pub fn object_fit(mut self, fit: ObjectFit) -> Self {
        self.fit = fit;
        self
    }
}

impl Styled for Video {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl IntoElement for Video {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Video {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.refine(&self.style);
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let scale = window.scale_factor();
        let device = |length: Pixels| (f32::from(length) * scale).round().max(1.) as u32;
        let shown = (device(bounds.size.width), device(bounds.size.height));
        let mut style = Style::default();
        style.refine(&self.style);
        let corners: Corners<Pixels> = style
            .corner_radii
            .to_pixels(window.rem_size())
            .clamp_radii_for_quad_size(bounds.size);
        let fit = &self.fit;
        let view = window.current_view();
        let (id, number, frame) = self.player.update(cx, |player, cx| {
            player.set_shown_size(shown);
            player.views.insert(view);
            player.take_due_frame(cx);
            (player.id, player.number, player.frame.clone())
        });
        #[cfg(target_os = "linux")]
        let gpu_frame = self.player.read(cx).gpu_frame.clone();
        let pixels = match &frame {
            Some(VideoFrame::Bgra {
                width,
                height,
                bgra,
                ..
            }) => Some((*width, *height, VideoPixels::Bgra(bgra))),
            #[cfg(target_os = "linux")]
            Some(VideoFrame::DmaBuf(_)) => gpu_frame
                .as_ref()
                .map(|gpu| (gpu.width, gpu.height, VideoPixels::Gpu(gpu))),
            _ => None,
        };
        if let Some((width, height, pixels)) = pixels {
            let frame_size: Size<DevicePixels> =
                size(DevicePixels(width as i32), DevicePixels(height as i32));
            let place = fit.get_bounds(bounds, frame_size);
            window.paint_video(
                bounds,
                place,
                corners,
                style.corner_smoothing.unwrap_or(0.),
                VideoFrameParams {
                    video: id,
                    size: frame_size,
                    number,
                    pixels,
                },
            );
        }
        if self.player.read(cx).is_busy() {
            window.request_full_frame_rate();
        }
    }
}

/// A decoder's picture in GPU memory, as the renderer draws it. `None` if its memory couldn't be
/// shared.
#[cfg(target_os = "linux")]
fn gpu_frame(picture: &alhazen_core::dmabuf::DmaBufFrame) -> Option<Arc<gpui::GpuVideoFrame>> {
    let objects = picture
        .objects()
        .iter()
        .map(|object| {
            Some((
                object.fd().try_clone_to_owned().ok()?,
                u64::from(object.size),
                object.modifier,
            ))
        })
        .collect::<Option<Vec<_>>>()?;
    let planes = picture
        .planes()
        .iter()
        .map(|plane| {
            (
                plane.object,
                u64::from(plane.offset),
                u64::from(plane.pitch),
            )
        })
        .collect();
    let color = picture.color();
    Some(Arc::new(gpui::GpuVideoFrame {
        width: picture.width(),
        height: picture.height(),
        drm_format: picture.drm_format(),
        objects,
        planes,
        bt709: color.matrix == alhazen_core::color::ColorMatrix::Bt709,
        full_range: color.full_range,
        keep: Box::new(picture.clone()),
    }))
}
