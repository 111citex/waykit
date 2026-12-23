//! Controls over a video: play, skip, volume, speed, quality, subtitles, fullscreen, a title,
//! and a playback bar with pictures while hovering it.
//!
//! Two looks: a compact glass panel, and a cinema look for fullscreen, like Apple's TV app.
//! Both follow Apple's style. The icons and the code are waykit's own.

use super::{VideoPlayer, icons, video};
use crate::components::{Menu, MenuItem, MenuLook, MenuPlacement};
use alhazen_core::{PlayerState, VideoFrame, subtitle::SubtitleTrack};
use gpui::{
    App, Bounds, Context, Corners, DispatchPhase, Div, Entity, EventEmitter, FocusHandle,
    Focusable, FontFeatures, FontWeight, Hitbox, HitboxBehavior, Hsla, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, PaintQuad, Pixels,
    Render, SharedString, Size, Stateful, Subscription, VideoFrameParams, WeakEntity, Window,
    anchored, canvas, deferred, div, hsla, linear_color_stop, linear_gradient, point, prelude::*,
    px, relative, size, svg,
};
use std::{
    cell::Cell,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// How long the controls stay after the pointer stops, while playing.
const STAY_FOR: Duration = Duration::from_millis(2500);

/// How long the controls take to fade in or out.
const FADE: Duration = Duration::from_millis(220);

/// How long switching between the two looks takes.
const SWITCH_LOOKS: Duration = Duration::from_millis(420);

/// How quickly the playback bar catches up with the video: it gets 95% of the way in about
/// three times this, about 90 ms. Apple doesn't publish a number for this.
const CATCH_UP: f32 = 0.03;

/// How far the skip buttons and the arrow keys jump.
const SKIP: Duration = Duration::from_secs(10);
const ARROW_SKIP: Duration = Duration::from_secs(5);

/// How often the video jumps while the playback bar is dragged.
const SEEK_EVERY: Duration = Duration::from_millis(80);

/// The speeds in the speed menu, fastest first.
const SPEEDS: [f64; 6] = [2., 1.5, 1.25, 1., 0.75, 0.5];

/// How wide the hover picture is.
const PICTURE_WIDTH: f32 = 176.;

fn white(opacity: f32) -> Hsla {
    hsla(0., 0., 1., opacity)
}

fn numbers() -> FontFeatures {
    FontFeatures(Arc::new(vec![("tnum".into(), 1)]))
}

/// How the controls look.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ControlsLook {
    /// A glass panel at the bottom, with the buttons in the middle.
    #[default]
    Compact,
    /// Like Apple's TV app: the title over a playback bar as wide as the video, with the
    /// buttons at the right. Fullscreen uses it unless told otherwise.
    Cinema,
}

/// A quality was picked in the quality menu. `None` is Auto.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QualityChosen(pub Option<usize>);

/// Subtitles were picked in the subtitles menu, or with C. `None` is Off. Answer it with
/// [`VideoControls::set_subtitles`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubtitlesChosen(pub Option<usize>);

/// Which bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bar {
    Time,
    Volume,
}

/// Which menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuKind {
    Speed,
    Quality,
    Subtitles,
}

/// Something that fades between hidden (0) and shown (1).
struct Fade {
    shown: bool,
    from: f32,
    start: Instant,
    length: Duration,
}

impl Fade {
    fn new(shown: bool, length: Duration) -> Self {
        Self {
            shown,
            from: if shown { 1. } else { 0. },
            start: Instant::now() - length,
            length,
        }
    }

    fn set(&mut self, shown: bool, now: Instant) {
        if shown != self.shown {
            self.from = self.value(now);
            self.start = now;
            self.shown = shown;
        }
    }

    /// Eased, starting quickly and settling softly.
    fn value(&self, now: Instant) -> f32 {
        let gone = self.progress(now);
        let eased = 1. - (1. - gone).powi(3);
        let to = if self.shown { 1. } else { 0. };
        self.from + (to - self.from) * eased
    }

    fn progress(&self, now: Instant) -> f32 {
        (now.duration_since(self.start).as_secs_f32() / self.length.as_secs_f32()).min(1.)
    }

    fn moving(&self, now: Instant) -> bool {
        self.progress(now) < 1.
    }
}

/// What a bar shows, following what it's told with a short glide.
#[derive(Clone, Copy, Default)]
struct Glide {
    value: f32,
    thickness: f32,
    at: Option<Instant>,
}

impl Glide {
    /// Moves toward `value` and `thickness`, or jumps to the value if `jump`. Whether it's
    /// still moving.
    fn go(&mut self, value: f32, thickness: f32, jump: bool, now: Instant) -> bool {
        let Some(at) = self.at.replace(now) else {
            (self.value, self.thickness) = (value, thickness);
            return false;
        };
        let step = 1. - (-now.duration_since(at).as_secs_f32() / CATCH_UP).exp();
        self.value = if jump {
            value
        } else {
            self.value + (value - self.value) * step
        };
        self.thickness += (thickness - self.thickness) * step;
        let settled_value = (value - self.value).abs() < 0.0005;
        let settled_thickness = (thickness - self.thickness).abs() < 0.05;
        if settled_value {
            self.value = value;
        }
        if settled_thickness {
            self.thickness = thickness;
        }
        !(settled_value && settled_thickness)
    }
}

/// A video with controls over it. Put it where the video goes; it fills its parent.
///
/// Keys, once it's clicked: Space or K plays and pauses, Left and Right jump 5 seconds, J and L
/// jump 10, Up and Down change the volume, M mutes, C turns subtitles on and off, F goes
/// fullscreen, and Escape leaves it.
pub struct VideoControls {
    player: Entity<VideoPlayer>,
    focus: FocusHandle,
    /// When the pointer last moved or a control was used.
    woke_at: Instant,
    panel: Fade,
    /// The title and the pause sign while paused, in the compact look.
    paused: Fade,
    /// Toward the cinema look.
    cinema: Fade,
    over_panel: bool,
    over_video: bool,
    pointer_hidden: bool,
    /// The bar under the pointer and where along it, from 0 to 1.
    hovered: Option<(Bar, f32)>,
    /// The bar being dragged and where along it.
    dragged: Option<(Bar, f32)>,
    /// Whether it played before the playback bar was grabbed.
    played_before_drag: bool,
    last_drag_seek: Option<Instant>,
    time_glide: Rc<Cell<Glide>>,
    volume_glide: Rc<Cell<Glide>>,
    /// Whether it asked to go fullscreen.
    fullscreen: bool,
    look: ControlsLook,
    fullscreen_look: ControlsLook,
    title: Option<SharedString>,
    description: Option<SharedString>,
    qualities: Vec<SharedString>,
    quality: Option<usize>,
    /// The subtitles there are to pick from.
    subtitle_names: Vec<SharedString>,
    subtitle: Option<usize>,
    /// What C turns back on.
    last_subtitle: usize,
    subtitles: Option<SubtitleTrack>,
    menu: Option<(MenuKind, Instant)>,
    /// The menu that just closed, so the click that closed it doesn't open it again.
    menu_closed: Option<(MenuKind, Instant)>,
    _window_bounds: Option<Subscription>,
}

impl EventEmitter<QualityChosen> for VideoControls {}
impl EventEmitter<SubtitlesChosen> for VideoControls {}

impl Focusable for VideoControls {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl VideoControls {
    /// Controls for `player`. Pictures for hovering the playback bar start being made.
    pub fn new(player: Entity<VideoPlayer>, cx: &mut Context<Self>) -> Self {
        player.update(cx, |player, _| player.make_previews());
        cx.observe(&player, |_, _, cx| cx.notify()).detach();
        Self {
            player,
            focus: cx.focus_handle(),
            woke_at: Instant::now(),
            panel: Fade::new(true, FADE),
            paused: Fade::new(false, FADE),
            cinema: Fade::new(false, SWITCH_LOOKS),
            over_panel: false,
            over_video: false,
            pointer_hidden: false,
            hovered: None,
            dragged: None,
            played_before_drag: false,
            last_drag_seek: None,
            time_glide: Rc::default(),
            volume_glide: Rc::default(),
            fullscreen: false,
            look: ControlsLook::Compact,
            fullscreen_look: ControlsLook::Cinema,
            title: None,
            description: None,
            qualities: Vec::new(),
            quality: None,
            subtitle_names: Vec::new(),
            subtitle: None,
            last_subtitle: 0,
            subtitles: None,
            menu: None,
            menu_closed: None,
            _window_bounds: None,
        }
    }

    /// The player it controls.
    pub fn player(&self) -> &Entity<VideoPlayer> {
        &self.player
    }

    /// Controls another player from now on, such as for the next video. The title, the qualities
    /// and the subtitles were the last one's, so they go.
    pub fn set_player(&mut self, player: Entity<VideoPlayer>, cx: &mut Context<Self>) {
        player.update(cx, |player, _| player.make_previews());
        cx.observe(&player, |_, _, cx| cx.notify()).detach();
        self.player = player;
        self.title = None;
        self.description = None;
        self.qualities.clear();
        self.quality = None;
        self.subtitle_names.clear();
        self.subtitle = None;
        self.last_subtitle = 0;
        self.subtitles = None;
        self.menu = None;
        self.hovered = None;
        self.dragged = None;
        self.time_glide = Rc::default();
        self.wake(cx);
        cx.notify();
    }

    /// The subtitles there are to pick from, and which are on. The menu for them is there once
    /// there are any. Picking some emits [`SubtitlesChosen`].
    pub fn set_subtitle_names(
        &mut self,
        names: impl IntoIterator<Item = impl Into<SharedString>>,
        chosen: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        self.subtitle_names = names.into_iter().map(Into::into).collect();
        self.subtitle = chosen.filter(|index| *index < self.subtitle_names.len());
        self.last_subtitle = self.subtitle.unwrap_or(0);
        cx.notify();
    }

    /// The subtitles shown over the video, or none.
    pub fn set_subtitles(&mut self, subtitles: Option<SubtitleTrack>, cx: &mut Context<Self>) {
        self.subtitles = subtitles;
        cx.notify();
    }

    /// Which subtitles are picked.
    pub fn subtitle(&self) -> Option<usize> {
        self.subtitle
    }

    fn choose_subtitles(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        self.subtitle = index;
        if let Some(index) = index {
            self.last_subtitle = index;
        } else {
            self.subtitles = None;
        }
        self.menu = None;
        cx.emit(SubtitlesChosen(index));
        self.wake(cx);
        cx.notify();
    }

    /// The words of the moment, `up` pixels over the bottom.
    fn subtitle_text(&self, up: f32, window: &Window, cx: &App) -> Option<Div> {
        let player = self.player.read(cx);
        let words = self
            .subtitles
            .as_ref()?
            .active_at(player.position())
            .map(|cue| plain_text(&cue.text))
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if words.is_empty() {
            return None;
        }
        // As large as the video asks for, so it reads the same in a small window and fullscreen.
        let height =
            player.shown_size.map_or(720., |(_, height)| height as f32) / window.scale_factor();
        let text = (height * 0.045).clamp(14., 64.);
        Some(
            div()
                .absolute()
                .left(px(24.))
                .right(px(24.))
                .bottom(px(up))
                .flex()
                .justify_center()
                .child(
                    div()
                        .max_w(relative(0.85))
                        .px(px(text * 0.5))
                        .py(px(text * 0.2))
                        .rounded(px(text * 0.4))
                        .bg(hsla(0., 0., 0., 0.6))
                        .text_color(gpui::white())
                        .text_size(px(text))
                        .line_height(relative(1.3))
                        .font_weight(FontWeight::MEDIUM)
                        .text_center()
                        // Each line by its own words: Arabic goes from the right.
                        .unicode_bidi(gpui::UnicodeBidi::Plaintext)
                        .child(words),
                ),
        )
    }

    /// How the controls look out of fullscreen. Compact unless told otherwise.
    pub fn set_look(&mut self, look: ControlsLook, cx: &mut Context<Self>) {
        self.look = look;
        cx.notify();
    }

    /// How the controls look in fullscreen. Cinema unless told otherwise.
    pub fn set_fullscreen_look(&mut self, look: ControlsLook, cx: &mut Context<Self>) {
        self.fullscreen_look = look;
        cx.notify();
    }

    /// The look out of fullscreen.
    pub fn look(&self) -> ControlsLook {
        self.look
    }

    /// The video's title. The compact look shows it at the top left while paused, and the
    /// cinema look over the playback bar.
    pub fn set_title(&mut self, title: Option<impl Into<SharedString>>, cx: &mut Context<Self>) {
        self.title = title.map(Into::into);
        cx.notify();
    }

    /// A line or two about the video, shown with the title: under it in the compact look, and
    /// over it in the cinema look.
    pub fn set_description(
        &mut self,
        description: Option<impl Into<SharedString>>,
        cx: &mut Context<Self>,
    ) {
        self.description = description.map(Into::into);
        cx.notify();
    }

    /// The qualities people can pick from, such as "1080p", and which one is picked (`None` is
    /// Auto). With none, there's no quality menu. Picking one only emits [`QualityChosen`]:
    /// changing what's played is up to the app.
    pub fn set_qualities(
        &mut self,
        qualities: impl IntoIterator<Item = impl Into<SharedString>>,
        chosen: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        self.qualities = qualities.into_iter().map(Into::into).collect();
        self.quality = chosen.filter(|&index| index < self.qualities.len());
        cx.notify();
    }

    /// The quality picked, if not Auto.
    pub fn quality(&self) -> Option<usize> {
        self.quality
    }

    /// Shows the controls for a while.
    fn wake(&mut self, cx: &mut Context<Self>) {
        self.woke_at = Instant::now();
        self.pointer_hidden = false;
        if !self.panel.shown {
            cx.notify();
        }
    }

    fn toggle_play(&mut self, cx: &mut Context<Self>) {
        self.player.update(cx, |player, cx| {
            if player.wants_to_play() {
                player.pause(cx)
            } else {
                player.play(cx)
            }
        });
        self.wake(cx);
    }

    /// Jumps `by` forward, or back if `back`.
    fn skip(&mut self, by: Duration, back: bool, cx: &mut Context<Self>) {
        self.player.update(cx, |player, cx| {
            let now = player.position();
            let to = if back {
                now.saturating_sub(by)
            } else {
                let to = now + by;
                player.duration().map_or(to, |length| to.min(length))
            };
            player.seek(to, cx);
        });
        self.wake(cx);
    }

    fn change_volume(&mut self, by: f32, cx: &mut Context<Self>) {
        self.player.update(cx, |player, cx| {
            player.set_volume(player.volume() + by, cx);
            if player.is_muted() {
                player.set_muted(false, cx);
            }
        });
        self.wake(cx);
    }

    fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        self.player.update(cx, |player, cx| {
            if player.is_muted() || player.volume() == 0. {
                if player.volume() == 0. {
                    player.set_volume(0.5, cx);
                }
                player.set_muted(false, cx);
            } else {
                player.set_muted(true, cx);
            }
        });
        self.wake(cx);
    }

    fn toggle_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.fullscreen = !window.is_fullscreen();
        self.menu = None;
        window.toggle_fullscreen();
        self.wake(cx);
        cx.notify();
    }

    fn toggle_menu(&mut self, kind: MenuKind, cx: &mut Context<Self>) {
        let just_closed = self.menu_closed.is_some_and(|(closed, at)| {
            closed == kind && at.elapsed() < Duration::from_millis(250)
        });
        self.menu = match self.menu {
            Some((open, _)) if open == kind => None,
            _ if just_closed => None,
            _ => Some((kind, Instant::now())),
        };
        self.wake(cx);
        cx.notify();
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        if let Some((kind, _)) = self.menu.take() {
            self.menu_closed = Some((kind, Instant::now()));
            cx.notify();
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        if keystroke.modifiers.modified() {
            return;
        }
        match keystroke.key.as_str() {
            "escape" if self.menu.is_some() => self.close_menu(cx),
            "space" | "k" => self.toggle_play(cx),
            "left" => self.skip(ARROW_SKIP, true, cx),
            "right" => self.skip(ARROW_SKIP, false, cx),
            "j" => self.skip(SKIP, true, cx),
            "l" => self.skip(SKIP, false, cx),
            "up" => self.change_volume(0.05, cx),
            "down" => self.change_volume(-0.05, cx),
            "m" => self.toggle_mute(cx),
            "c" if !self.subtitle_names.is_empty() => {
                let on = self.subtitle.is_none().then_some(self.last_subtitle);
                self.choose_subtitles(on, cx);
            }
            "f" => self.toggle_fullscreen(window, cx),
            "escape" if window.is_fullscreen() => self.toggle_fullscreen(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The pointer moved over a bar, or while dragging one.
    fn bar_moved(&mut self, bar: Bar, at: f32, cx: &mut Context<Self>) {
        let at = at.clamp(0., 1.);
        if self.dragged.is_some_and(|(dragged, _)| dragged == bar) {
            self.dragged = Some((bar, at));
            self.apply(bar, at, false, cx);
        }
        self.hovered = Some((bar, at));
        self.wake(cx);
        cx.notify();
    }

    fn bar_pressed(&mut self, bar: Bar, at: f32, cx: &mut Context<Self>) {
        let at = at.clamp(0., 1.);
        self.dragged = Some((bar, at));
        self.menu = None;
        if bar == Bar::Time {
            self.played_before_drag = self.player.read(cx).wants_to_play();
            self.player.update(cx, |player, cx| player.pause(cx));
        }
        self.apply(bar, at, true, cx);
        cx.notify();
    }

    fn bar_released(&mut self, cx: &mut Context<Self>) {
        if let Some((bar, at)) = self.dragged.take() {
            self.apply(bar, at, true, cx);
            if bar == Bar::Time && self.played_before_drag {
                self.player.update(cx, |player, cx| player.play(cx));
            }
        }
        cx.notify();
    }

    fn bar_left(&mut self, bar: Bar, cx: &mut Context<Self>) {
        if self.hovered.is_some_and(|(hovered, _)| hovered == bar) {
            self.hovered = None;
            cx.notify();
        }
    }

    /// Sets what a bar controls. Jumps in the video are spaced out while dragging, unless `now`.
    fn apply(&mut self, bar: Bar, at: f32, now: bool, cx: &mut Context<Self>) {
        match bar {
            Bar::Time => {
                if !now
                    && self
                        .last_drag_seek
                        .is_some_and(|last| last.elapsed() < SEEK_EVERY)
                {
                    return;
                }
                self.last_drag_seek = Some(Instant::now());
                self.player.update(cx, |player, cx| {
                    if let Some(length) = player.duration() {
                        player.seek(length.mul_f32(at), cx);
                    }
                });
            }
            Bar::Volume => self.player.update(cx, |player, cx| {
                player.set_volume(at, cx);
                player.set_muted(at == 0., cx);
            }),
        }
    }

    /// A round button with an icon.
    fn button(
        &self,
        id: &'static str,
        icon: &'static [u8],
        icon_size: f32,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(icon_size + 14.))
            .rounded_full()
            .hover_style(|style| style.bg(white(0.12)))
            .active_style(|style| style.bg(white(0.2)))
            .child(svg().data(icon).size(px(icon_size)).text_color(white(0.94)))
            .on_click(cx.listener(move |this, _, window, cx| action(this, window, cx)))
    }

    /// A rounded button with a few words, which opens a menu.
    fn menu_button(
        &self,
        kind: MenuKind,
        text: String,
        height: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = match kind {
            MenuKind::Speed => "speed",
            MenuKind::Quality => "quality",
            MenuKind::Subtitles => "subtitles",
        };
        let open = self.menu.filter(|(open, _)| *open == kind);
        div()
            .id(id)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .h(px(height))
            .min_w(px(46.))
            .px(px(10.))
            .rounded_full()
            .text_size(px(13.))
            .font_weight(FontWeight::MEDIUM)
            .font_features(numbers())
            .text_color(white(0.94))
            .when(open.is_some(), |this| this.bg(white(0.16)))
            .hover_style(|style| style.bg(white(0.12)))
            .active_style(|style| style.bg(white(0.2)))
            .child(text)
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_menu(kind, cx)))
            .when_some(open, |this, (_, opened_at)| {
                this.child(self.menu(kind, opened_at, cx))
            })
    }

    fn menu(&self, kind: MenuKind, opened_at: Instant, cx: &mut Context<Self>) -> Menu {
        let this = cx.entity().downgrade();
        let close = {
            let this = this.clone();
            move |_: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| this.close_menu(cx)).ok();
            }
        };
        let menu = Menu::new(match kind {
            MenuKind::Speed => "speed-menu",
            MenuKind::Quality => "quality-menu",
            MenuKind::Subtitles => "subtitles-menu",
        })
        .look(MenuLook::Dark)
        .placement(MenuPlacement::Above)
        .opened_at(opened_at)
        .on_dismiss(close);
        match kind {
            MenuKind::Speed => {
                let now = self.player.read(cx).speed();
                menu.title("Playback Speed")
                    .items(SPEEDS.into_iter().map(|speed| {
                        let this = this.clone();
                        MenuItem::new(speed_text(speed), move |_, cx| {
                            this.update(cx, |this, cx| {
                                this.player
                                    .update(cx, |player, cx| player.set_speed(speed, cx));
                                this.menu = None;
                                this.wake(cx);
                                cx.notify();
                            })
                            .ok();
                        })
                        .checked((speed - now).abs() < 0.01)
                    }))
            }
            MenuKind::Quality => {
                let choices = std::iter::once((None, SharedString::from("Auto"))).chain(
                    self.qualities
                        .iter()
                        .enumerate()
                        .map(|(index, name)| (Some(index), name.clone())),
                );
                let chosen = self.quality;
                menu.title("Quality").items(choices.map(|(index, name)| {
                    let this = this.clone();
                    MenuItem::new(name, move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.quality = index;
                            this.menu = None;
                            cx.emit(QualityChosen(index));
                            this.wake(cx);
                            cx.notify();
                        })
                        .ok();
                    })
                    .checked(index == chosen)
                }))
            }
            MenuKind::Subtitles => {
                let choices = std::iter::once((None, SharedString::from("Off"))).chain(
                    self.subtitle_names
                        .iter()
                        .enumerate()
                        .map(|(index, name)| (Some(index), name.clone())),
                );
                let chosen = self.subtitle;
                menu.title("Subtitles").items(choices.map(|(index, name)| {
                    let this = this.clone();
                    MenuItem::new(name, move |_, cx| {
                        this.update(cx, |this, cx| this.choose_subtitles(index, cx))
                            .ok();
                    })
                    .checked(index == chosen)
                }))
            }
        }
    }

    fn sound_icon(&self, cx: &App) -> &'static [u8] {
        let volume = shown_volume(self.player.read(cx));
        if volume == 0. {
            icons::MUTED
        } else if volume < 0.5 {
            icons::QUIET
        } else {
            icons::SOUND
        }
    }

    /// The moment shown, which follows the pointer while dragging, and the video's length.
    fn moment(&self, cx: &App) -> (Duration, Option<Duration>) {
        let player = self.player.read(cx);
        let length = player.duration();
        let position = match self.dragged {
            Some((Bar::Time, at)) => length.map_or(Duration::ZERO, |length| length.mul_f32(at)),
            _ => player.position(),
        };
        (position, length)
    }

    fn time_hover(&self) -> Option<f32> {
        self.dragged
            .filter(|(bar, _)| *bar == Bar::Time)
            .or(self.hovered.filter(|(bar, _)| *bar == Bar::Time))
            .map(|(_, at)| at)
    }

    fn bar(
        &self,
        which: Bar,
        thin: f32,
        thick: f32,
        cx: &mut Context<Self>,
    ) -> gpui::Canvas<Hitbox> {
        let value = match which {
            Bar::Time => {
                let (position, length) = self.moment(cx);
                fraction(position, length)
            }
            Bar::Volume => shown_volume(self.player.read(cx)),
        };
        bar(BarSetup {
            controls: cx.entity().downgrade(),
            which,
            value,
            player: self.player.clone(),
            hovered: self.hovered,
            dragged: self.dragged,
            glide: match which {
                Bar::Time => self.time_glide.clone(),
                Bar::Volume => self.volume_glide.clone(),
            },
            thin,
            thick,
        })
    }

    /// The compact look: a glass panel at the bottom.
    fn compact(&self, cx: &mut Context<Self>) -> Div {
        let player = self.player.read(cx);
        let playing = player.wants_to_play();
        let speed = player.speed();
        let (position, length) = self.moment(cx);
        let remaining = length.map(|length| length.saturating_sub(position));
        let time_text = |text: String| {
            div()
                .flex_none()
                .min_w(px(46.))
                .text_size(px(12.))
                .line_height(px(16.))
                .font_features(numbers())
                .text_color(white(0.75))
                .child(text)
        };

        let top_row = div()
            .flex()
            .items_center()
            .h(px(44.))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .gap(px(2.))
                    .child(self.button(
                        "mute",
                        self.sound_icon(cx),
                        18.,
                        |this, _, cx| this.toggle_mute(cx),
                        cx,
                    ))
                    .child(self.bar(Bar::Volume, 4., 6., cx).w(px(84.)).h(px(24.))),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.))
                    .child(self.button(
                        "back",
                        icons::BACK,
                        20.,
                        |this, _, cx| this.skip(SKIP, true, cx),
                        cx,
                    ))
                    .child(self.button(
                        "play",
                        if playing { icons::PAUSE } else { icons::PLAY },
                        28.,
                        |this, _, cx| this.toggle_play(cx),
                        cx,
                    ))
                    .child(self.button(
                        "forward",
                        icons::FORWARD,
                        20.,
                        |this, _, cx| this.skip(SKIP, false, cx),
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_end()
                    .gap(px(4.))
                    .when(!self.qualities.is_empty(), |row| {
                        row.child(self.menu_button(MenuKind::Quality, self.quality_text(), 28., cx))
                    })
                    .when(!self.subtitle_names.is_empty(), |row| {
                        row.child(self.menu_button(MenuKind::Subtitles, "CC".into(), 28., cx))
                    })
                    .child(self.menu_button(MenuKind::Speed, speed_text(speed), 28., cx))
                    .child(self.fullscreen_button(18., cx)),
            );

        let bottom_row = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(24.))
            .child(time_text(clock(position)).flex().justify_end())
            .child(
                div()
                    .relative()
                    .flex_1()
                    .h_full()
                    .child(self.bar(Bar::Time, 5., 8., cx).size_full())
                    .when_some(self.time_hover().zip(length), |row, (at, length)| {
                        row.child(self.hover_picture(at, length.mul_f32(at), 30., cx))
                    }),
            )
            .child(time_text(
                remaining.map_or("--:--".into(), |left| format!("-{}", clock(left))),
            ));

        div()
            .absolute()
            .bottom(px(16.))
            .left(px(16.))
            .right(px(16.))
            .flex()
            .justify_center()
            .child(
                div()
                    .id("glass")
                    .flex()
                    .flex_col()
                    .w_full()
                    .max_w(px(760.))
                    .px(px(14.))
                    .pt(px(2.))
                    .pb(px(10.))
                    .rounded(px(22.))
                    .rounded_smoothing(1.)
                    .bg(hsla(0., 0., 0.1, 0.5))
                    .backdrop_blur(px(28.))
                    .border_1()
                    .border_color(white(0.1))
                    .occlude()
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        this.over_panel = *hovered;
                        cx.notify();
                    }))
                    .child(top_row)
                    .child(bottom_row),
            )
    }

    /// While paused in the compact look: the title at the top left, and a pause sign.
    fn compact_paused(&self, cx: &mut Context<Self>) -> Div {
        let has_words = self.title.is_some() || self.description.is_some();
        div()
            .absolute()
            .inset_0()
            .when(has_words, |this| {
                this.child(div().absolute().top_0().left_0().right_0().h(px(160.)).bg(
                    linear_gradient(
                        180.,
                        linear_color_stop(hsla(0., 0., 0., 0.55), 0.),
                        linear_color_stop(hsla(0., 0., 0., 0.), 1.),
                    ),
                ))
                .child(
                    div()
                        .absolute()
                        .top(px(24.))
                        .left(px(28.))
                        .right(px(28.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .when_some(self.title.clone(), |this, title| {
                            this.child(
                                div()
                                    .text_size(px(22.))
                                    .line_height(px(28.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(white(0.98))
                                    .truncate()
                                    .child(title),
                            )
                        })
                        .when_some(self.description.clone(), |this, description| {
                            this.child(
                                div()
                                    .max_w(px(560.))
                                    .text_size(px(14.))
                                    .line_height(px(19.))
                                    .text_color(white(0.75))
                                    .line_clamp(2)
                                    .child(description),
                            )
                        }),
                )
            })
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .id("paused-sign")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(76.))
                            .rounded_full()
                            .bg(hsla(0., 0., 0.1, 0.45))
                            .backdrop_blur(px(24.))
                            .border_1()
                            .border_color(white(0.1))
                            .hover_style(|style| style.bg(hsla(0., 0., 0.2, 0.5)))
                            .child(
                                svg()
                                    .data(icons::PAUSE)
                                    .size(px(32.))
                                    .text_color(white(0.94)),
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_play(cx))),
                    ),
            )
    }

    /// The cinema look: the title over a wide playback bar, with the buttons at the right.
    fn cinema(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let player = self.player.read(cx);
        let playing = player.wants_to_play();
        let speed = player.speed();
        let (position, length) = self.moment(cx);
        let remaining = length.map(|length| length.saturating_sub(position));
        let along = fraction(position, length);
        let side = (window.viewport_size().width * 0.05).max(px(32.));
        let glass =
            |button: Stateful<Div>| button.size(px(32.)).bg(white(0.14)).backdrop_blur(px(20.));

        let words = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(4.))
            .when_some(self.description.clone(), |this, description| {
                this.child(
                    div()
                        .max_w(px(640.))
                        .text_size(px(15.))
                        .line_height(px(20.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(white(0.72))
                        .line_clamp(2)
                        .child(description),
                )
            })
            .when_some(self.title.clone(), |this, title| {
                this.child(
                    div()
                        .text_size(px(34.))
                        .line_height(px(41.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(white(0.98))
                        .truncate()
                        .child(title),
                )
            });
        let buttons = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(32.))
                    .pr(px(12.))
                    .rounded_full()
                    .bg(white(0.14))
                    .backdrop_blur(px(20.))
                    .child(
                        self.button(
                            "mute",
                            self.sound_icon(cx),
                            18.,
                            |this, _, cx| this.toggle_mute(cx),
                            cx,
                        )
                        .size(px(32.)),
                    )
                    .child(self.bar(Bar::Volume, 4., 6., cx).w(px(90.)).h(px(24.))),
            )
            .when(!self.qualities.is_empty(), |row| {
                row.child(
                    self.menu_button(MenuKind::Quality, self.quality_text(), 32., cx)
                        .bg(white(0.14))
                        .backdrop_blur(px(20.)),
                )
            })
            .when(!self.subtitle_names.is_empty(), |row| {
                row.child(
                    self.menu_button(MenuKind::Subtitles, "CC".into(), 32., cx)
                        .bg(white(0.14))
                        .backdrop_blur(px(20.)),
                )
            })
            .child(
                self.menu_button(MenuKind::Speed, speed_text(speed), 32., cx)
                    .bg(white(0.14))
                    .backdrop_blur(px(20.)),
            )
            .child(glass(self.button(
                "back",
                icons::BACK,
                18.,
                |this, _, cx| this.skip(SKIP, true, cx),
                cx,
            )))
            .child(glass(self.button(
                "play",
                if playing { icons::PAUSE } else { icons::PLAY },
                18.,
                |this, _, cx| this.toggle_play(cx),
                cx,
            )))
            .child(glass(self.button(
                "forward",
                icons::FORWARD,
                18.,
                |this, _, cx| this.skip(SKIP, false, cx),
                cx,
            )))
            .child(glass(self.fullscreen_button(18., cx)));

        let time_style = |text: String| {
            div()
                .text_size(px(13.))
                .line_height(px(16.))
                .font_weight(FontWeight::MEDIUM)
                .font_features(numbers())
                .text_color(white(0.8))
                .child(text)
        };
        let times = div()
            .relative()
            .h(px(18.))
            .child(
                // Under the playhead.
                div().absolute().top_0().left(relative(along)).child(
                    div()
                        .absolute()
                        .top_0()
                        .left(px(-40.))
                        .w(px(80.))
                        .flex()
                        .justify_center()
                        .child(time_style(clock(position))),
                ),
            )
            .child(div().absolute().top_0().right_0().child(time_style(
                remaining.map_or("--:--".into(), |left| format!("-{}", clock(left))),
            )));

        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .h(relative(0.5))
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(hsla(0., 0., 0., 0.), 0.),
                        linear_color_stop(hsla(0., 0., 0., 0.7), 1.),
                    )),
            )
            .child(
                div()
                    .id("cinema")
                    .absolute()
                    .bottom(px(36.))
                    .left(side)
                    .right(side)
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .occlude()
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        this.over_panel = *hovered;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap(px(24.))
                            .child(words)
                            .child(buttons),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .relative()
                                    .h(px(20.))
                                    .child(self.bar(Bar::Time, 6., 10., cx).size_full())
                                    .when_some(
                                        self.time_hover().zip(length),
                                        |row, (at, length)| {
                                            row.child(self.hover_picture(
                                                at,
                                                length.mul_f32(at),
                                                28.,
                                                cx,
                                            ))
                                        },
                                    ),
                            )
                            .child(times),
                    ),
            )
    }

    fn fullscreen_button(&self, icon_size: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        self.button(
            "fullscreen",
            if self.fullscreen {
                icons::LEAVE_FULLSCREEN
            } else {
                icons::FULLSCREEN
            },
            icon_size,
            |this, window, cx| this.toggle_fullscreen(window, cx),
            cx,
        )
    }

    fn quality_text(&self) -> String {
        self.quality
            .and_then(|index| self.qualities.get(index))
            .map_or("Auto".into(), |name| name.to_string())
    }

    /// The picture and the moment at a point along the playback bar, `above` it.
    fn hover_picture(&self, at: f32, moment: Duration, above: f32, cx: &App) -> Div {
        let player = self.player.read(cx);
        let picture = player.preview(moment);
        let preview_id = player.preview_id;
        let height = picture
            .as_ref()
            .map(|(_, frame)| {
                let (width, height) = frame.size();
                PICTURE_WIDTH * height as f32 / width.max(1) as f32
            })
            .unwrap_or(PICTURE_WIDTH * 9. / 16.);
        div().absolute().bottom(px(above)).left(relative(at)).child(
            // Centered over the pointer.
            div()
                .absolute()
                .bottom_0()
                .left(px(-(PICTURE_WIDTH + 8.) / 2.))
                .w(px(PICTURE_WIDTH + 8.))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(6.))
                .p(px(4.))
                .rounded(px(16.))
                .rounded_smoothing(1.)
                .bg(hsla(0., 0., 0.1, 0.6))
                .backdrop_blur(px(28.))
                .border_1()
                .border_color(white(0.1))
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            if let Some((index, frame)) = &picture {
                                paint_picture(window, bounds, preview_id, *index, frame);
                            }
                        },
                    )
                    .w(px(PICTURE_WIDTH))
                    .h(px(height))
                    .rounded(px(12.))
                    .bg(white(0.06)),
                )
                .child(
                    div()
                        .pb(px(2.))
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .font_features(numbers())
                        .text_color(white(0.94))
                        .child(clock(moment)),
                ),
        )
    }

    fn content(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let now = Instant::now();
        let player = self.player.read(cx);
        let playing = player.wants_to_play();
        let state = player.state().clone();
        let idle = now.duration_since(self.woke_at) >= STAY_FOR;

        let in_fullscreen = self.fullscreen && window.is_fullscreen();
        let look = if in_fullscreen {
            self.fullscreen_look
        } else {
            self.look
        };
        self.cinema.set(look == ControlsLook::Cinema, now);
        self.panel.set(
            !playing || self.over_panel || self.dragged.is_some() || self.menu.is_some() || !idle,
            now,
        );
        let ready = matches!(
            state,
            PlayerState::Paused
                | PlayerState::Ended
                | PlayerState::Playing
                | PlayerState::Buffering
        );
        self.paused.set(!playing && ready, now);
        let moving = self.panel.moving(now) || self.paused.moving(now) || self.cinema.moving(now);
        if moving || (playing && !idle) {
            window.request_animation_frame();
        }

        // The pointer goes away over a playing video, until it moves.
        if playing
            && idle
            && self.over_video
            && !self.over_panel
            && self.menu.is_none()
            && self.dragged.is_none()
            && !self.pointer_hidden
        {
            self.pointer_hidden = true;
            cx.hide_cursor_until_mouse_moves();
        }

        let panel = self.panel.value(now);
        let cinema = self.cinema.value(now);
        let paused = self.paused.value(now) * (1. - cinema);
        let message: Option<SharedString> = match &state {
            PlayerState::Loading => Some("Loading…".into()),
            PlayerState::Error(error) => Some(format!("Can't play this video: {error}").into()),
            _ => None,
        };

        // Switching looks: the old one sinks a little and fades, the new one rises into place.
        let compact_opacity = panel * (1. - cinema);
        let cinema_opacity = panel * cinema;
        div()
            .id("video-controls")
            .relative()
            .size_full()
            .bg(gpui::black())
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_move(cx.listener(|this, _: &MouseMoveEvent, _, cx| this.wake(cx)))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.over_video = *hovered;
                cx.notify();
            }))
            .child(
                div()
                    .id("picture")
                    .size_full()
                    .child(video(&self.player).size_full())
                    .on_click(cx.listener(|this, event: &gpui::ClickEvent, window, cx| {
                        this.focus.focus(window, cx);
                        if this.menu.is_some() {
                            this.close_menu(cx);
                            return;
                        }
                        this.toggle_play(cx);
                        if event.click_count() == 2 {
                            this.toggle_fullscreen(window, cx);
                        }
                    })),
            )
            .when(paused > 0.01, |this| {
                this.child(self.compact_paused(cx).opacity(paused))
            })
            .when_some(message, |this, message| {
                this.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(15.))
                        .text_color(white(0.8))
                        .child(message),
                )
            })
            .when(compact_opacity > 0.01, |this| {
                this.child(
                    self.compact(cx)
                        .opacity(compact_opacity)
                        .mb(px(-14. * cinema)),
                )
            })
            .when(cinema_opacity > 0.01, |this| {
                this.child(
                    self.cinema(window, cx)
                        .opacity(cinema_opacity)
                        .mt(px(22. * (1. - cinema)))
                        .mb(px(-22. * (1. - cinema))),
                )
            })
            // Higher while the controls are there, and after them, so the cinema look's shade
            // doesn't darken it.
            .children(self.subtitle_text(24. + panel * (100. + 40. * cinema), window, cx))
    }
}

impl Render for VideoControls {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self._window_bounds.is_none() {
            // Fullscreen comes and goes with the window's size.
            self._window_bounds = Some(cx.observe_window_bounds(window, |_, _, cx| cx.notify()));
        }
        if self.fullscreen
            && !window.is_fullscreen()
            && self.woke_at.elapsed() > Duration::from_secs(1)
        {
            // Left fullscreen some other way, such as through the desktop.
            self.fullscreen = false;
        }
        let content = self.content(window, cx);
        if self.fullscreen && window.is_fullscreen() {
            let viewport = window.viewport_size();
            // Over everything else in the window, and not cut by anything around it.
            div().size_full().bg(gpui::black()).child(
                deferred(
                    anchored()
                        .position(point(px(0.), px(0.)))
                        .child(div().w(viewport.width).h(viewport.height).child(content)),
                )
                .priority(1_000),
            )
        } else {
            div().size_full().child(content)
        }
    }
}

/// The volume a bar shows: none while muted.
fn shown_volume(player: &VideoPlayer) -> f32 {
    if player.is_muted() {
        0.
    } else {
        player.volume()
    }
}

/// Where `position` is along a video `length` long, from 0 to 1.
fn fraction(position: Duration, length: Option<Duration>) -> f32 {
    length
        .filter(|length| !length.is_zero())
        .map_or(0., |length| {
            (position.as_secs_f64() / length.as_secs_f64()).clamp(0., 1.) as f32
        })
}

/// A moment written like 1:05, or 1:02:05 past an hour.
pub(crate) fn clock(moment: Duration) -> String {
    let seconds = moment.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// A subtitle's words without the marks for italics, colors and places: `<i>`, `{\\an8}`.
fn plain_text(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(['<', '{']) {
        let (before, mark) = rest.split_at(start);
        plain.push_str(before);
        let (close, is_mark) = if mark.starts_with('<') {
            let next = mark[1..].chars().next();
            (
                '>',
                next.is_some_and(|next| next == '/' || next.is_ascii_alphabetic()),
            )
        } else {
            ('}', mark[1..].starts_with('\\'))
        };
        match mark.find(close).filter(|_| is_mark) {
            Some(end) => rest = &mark[end + 1..],
            None => {
                plain.push_str(&mark[..1]);
                rest = &mark[1..];
            }
        }
    }
    plain.push_str(rest);
    plain.trim().to_owned()
}

#[cfg(test)]
mod subtitle_tests {
    use super::plain_text;

    #[test]
    fn marks_go_and_words_stay() {
        assert_eq!(plain_text("<i>Hello</i> there"), "Hello there");
        assert_eq!(plain_text("{\\an8}<font color=\"#fff\">Up</font>"), "Up");
        assert_eq!(
            plain_text("I <3 you, 1 < 2 {really}"),
            "I <3 you, 1 < 2 {really}"
        );
        assert_eq!(plain_text("مرحبا\n<b>بك</b>"), "مرحبا\nبك");
        assert_eq!(plain_text("<i>never closed"), "never closed");
        assert_eq!(plain_text("<i never ends"), "<i never ends");
    }
}

/// A speed written like 1.0× or 1.25×.
fn speed_text(speed: f64) -> String {
    let text = format!("{speed:.2}");
    let text = text.trim_end_matches('0');
    match text.strip_suffix('.') {
        Some(whole) => format!("{whole}.0×"),
        None => format!("{text}×"),
    }
}

/// Paints a hover picture into `bounds`.
fn paint_picture(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    id: u64,
    index: usize,
    frame: &VideoFrame,
) {
    let VideoFrame::Bgra {
        width,
        height,
        bgra,
        ..
    } = frame
    else {
        return;
    };
    let frame_size = size(
        gpui::DevicePixels(*width as i32),
        gpui::DevicePixels(*height as i32),
    );
    let place = ObjectFit::Cover.get_bounds(bounds, frame_size);
    window.paint_video(
        bounds,
        place,
        Corners::all(px(12.)),
        1.,
        VideoFrameParams {
            video: id,
            size: frame_size,
            number: index as u64 + 1,
            pixels: gpui::VideoPixels::Bgra(bgra),
        },
    );
}

struct BarSetup {
    controls: WeakEntity<VideoControls>,
    which: Bar,
    value: f32,
    player: Entity<VideoPlayer>,
    hovered: Option<(Bar, f32)>,
    dragged: Option<(Bar, f32)>,
    glide: Rc<Cell<Glide>>,
    /// How thick it is, and how thick under the pointer.
    thin: f32,
    thick: f32,
}

/// A bar that's dragged along: the playback bar or the volume.
fn bar(setup: BarSetup) -> gpui::Canvas<Hitbox> {
    let BarSetup {
        controls,
        which,
        value,
        player,
        hovered,
        dragged,
        glide,
        thin,
        thick,
    } = setup;
    let pressed = dragged.is_some_and(|(bar, _)| bar == which);
    let lit = pressed || hovered.is_some_and(|(bar, _)| bar == which);
    canvas(
        move |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, cx| {
            // The playback bar is read again for each display frame while playing.
            let mut target = value;
            if which == Bar::Time && !pressed {
                let player = player.read(cx);
                target = fraction(player.position(), player.duration());
                if player.wants_to_play() {
                    window.request_animation_frame();
                }
            }
            // It glides, except while it's dragged, where it follows the pointer exactly.
            let mut motion = glide.get();
            if motion.go(
                target,
                if lit { thick } else { thin },
                pressed,
                Instant::now(),
            ) {
                window.request_animation_frame();
            }
            glide.set(motion);

            let thickness = px(motion.thickness);
            let track = Bounds {
                origin: point(
                    bounds.origin.x,
                    bounds.origin.y + (bounds.size.height - thickness) / 2.,
                ),
                size: Size {
                    width: bounds.size.width,
                    height: thickness,
                },
            };
            let round = Corners::all(thickness / 2.);
            window.paint_quad(
                PaintQuad::new(track)
                    .background(white(0.25))
                    .corner_radii(round),
            );
            let filled = Bounds {
                origin: track.origin,
                size: Size {
                    width: track.size.width * motion.value,
                    height: track.size.height,
                },
            };
            window.with_content_mask(
                Some(gpui::ContentMask {
                    bounds: filled,
                    ..Default::default()
                }),
                |window| {
                    window.paint_quad(
                        PaintQuad::new(track)
                            .background(white(0.94))
                            .corner_radii(round),
                    )
                },
            );

            let along = move |x: Pixels| {
                f32::from(x - bounds.origin.x) / f32::from(bounds.size.width).max(1.)
            };
            window.on_mouse_event({
                let controls = controls.clone();
                let hitbox = hitbox.clone();
                move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let over = hitbox.is_hovered(window);
                    controls
                        .update(cx, |this, cx| {
                            if over || pressed {
                                this.bar_moved(which, along(event.position.x), cx);
                            } else {
                                this.bar_left(which, cx);
                            }
                        })
                        .ok();
                }
            });
            window.on_mouse_event({
                let controls = controls.clone();
                move |event: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble
                        && event.button == MouseButton::Left
                        && hitbox.is_hovered(window)
                    {
                        controls
                            .update(cx, |this, cx| {
                                this.bar_pressed(which, along(event.position.x), cx)
                            })
                            .ok();
                        cx.stop_propagation();
                    }
                }
            });
            if pressed {
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                        controls.update(cx, |this, cx| this.bar_released(cx)).ok();
                    }
                });
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moments_are_written_like_clocks() {
        assert_eq!(clock(Duration::from_secs(5)), "0:05");
        assert_eq!(clock(Duration::from_millis(65_900)), "1:05");
        assert_eq!(clock(Duration::from_secs(3725)), "1:02:05");
    }

    #[test]
    fn speeds_are_written_with_one_decimal_at_least() {
        assert_eq!(speed_text(1.), "1.0×");
        assert_eq!(speed_text(2.), "2.0×");
        assert_eq!(speed_text(1.25), "1.25×");
        assert_eq!(speed_text(1.5), "1.5×");
        assert_eq!(speed_text(0.5), "0.5×");
    }

    #[test]
    fn where_a_moment_is_along_the_bar() {
        let length = Some(Duration::from_secs(100));
        assert_eq!(fraction(Duration::from_secs(25), length), 0.25);
        assert_eq!(fraction(Duration::from_secs(200), length), 1.);
        assert_eq!(fraction(Duration::from_secs(5), None), 0.);
        assert_eq!(fraction(Duration::from_secs(5), Some(Duration::ZERO)), 0.);
    }

    #[test]
    fn bars_glide_unless_dragged() {
        let start = Instant::now();
        let mut glide = Glide::default();
        assert!(!glide.go(0.2, 5., false, start));
        // A jump of the video is caught up with in about 90 ms, not at once.
        assert!(glide.go(0.8, 5., false, start + Duration::from_millis(16)));
        assert!(glide.value > 0.2 && glide.value < 0.8);
        glide.go(0.8, 5., false, start + Duration::from_millis(110));
        assert!((glide.value - 0.8).abs() < 0.03, "{}", glide.value);
        // Dragged, it follows the pointer exactly.
        glide.go(0.1, 5., true, start + Duration::from_millis(126));
        assert_eq!(glide.value, 0.1);
    }

    #[test]
    fn fades_settle_where_they_go() {
        let start = Instant::now();
        let mut fade = Fade::new(true, FADE);
        fade.set(false, start);
        let halfway = fade.value(start + FADE / 2);
        assert!(halfway > 0. && halfway < 1.);
        assert_eq!(fade.value(start + FADE), 0.);
        assert!(!fade.moving(start + FADE));
    }
}
