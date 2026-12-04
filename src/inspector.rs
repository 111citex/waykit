//! A performance inspector: a small window showing how fast a window draws, which views it
//! rebuilds, and the app's memory, CPU and threads.
//!
//! Only the app can turn it on, when it starts, with
//! [`Application::performance_inspector`](crate::Application::performance_inspector). It costs
//! nothing until it's opened.

use crate::{
    shortcuts::{self, Keys},
    theme::ActiveTheme as _,
};
use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, FontWeight, Global, IntoElement,
    Render, SharedString, Task, Window, WindowBounds, WindowHandle, WindowOptions, div, prelude::*,
    px, size,
};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    collections::HashMap,
    fs,
    rc::Rc,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::{Duration, Instant},
};

/// How often the inspector looks again.
const LOOK_EVERY: Duration = Duration::from_millis(500);

/// How many recent frames the graph shows.
const GRAPH_FRAMES: usize = 120;

/// How many times a second Linux counts CPU time in `/proc`. It's 100 on every usual Linux.
const TICKS_A_SECOND: f64 = 100.;

/// The keys that open it unless the app gives others: Ctrl + Shift + I, or F12.
pub fn default_keys() -> Vec<Keys> {
    vec![crate::keys!(Ctrl + Shift + I), crate::keys!(F12)]
}

/// Counts the memory the app takes, for the inspector. Without it, the inspector shows only how
/// much memory the system gave the app. Opt in, in the app's `main.rs`:
///
/// ```ignore
/// #[global_allocator]
/// static ALLOCATOR: waykit::inspector::CountingAllocator = waykit::inspector::CountingAllocator;
/// ```
pub struct CountingAllocator;

static COUNTING: AtomicBool = AtomicBool::new(false);
static IN_USE: AtomicU64 = AtomicU64::new(0);
static TAKEN: AtomicU64 = AtomicU64::new(0);

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        COUNTING.store(true, Ordering::Relaxed);
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            IN_USE.fetch_add(layout.size() as u64, Ordering::Relaxed);
            TAKEN.fetch_add(1, Ordering::Relaxed);
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { System.dealloc(pointer, layout) };
        IN_USE.fetch_sub(layout.size() as u64, Ordering::Relaxed);
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let moved = unsafe { System.realloc(pointer, layout, new_size) };
        if !moved.is_null() {
            IN_USE.fetch_add(new_size as u64, Ordering::Relaxed);
            IN_USE.fetch_sub(layout.size() as u64, Ordering::Relaxed);
            TAKEN.fetch_add(1, Ordering::Relaxed);
        }
        moved
    }
}

/// The open inspector, if any.
#[derive(Default)]
struct Open(Option<WindowHandle<Inspector>>);

impl Global for Open {}

/// Opens the inspector with `keys`. Called once, when the app starts.
pub(crate) fn install(keys: Vec<Keys>, cx: &mut App) {
    let toggle: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(|window, cx| {
        let target = window.window_handle();
        toggle(target, cx);
    });
    let subscription = shortcuts::add_app_shortcut(keys, toggle, cx);
    // Kept for as long as the app runs.
    std::mem::forget(subscription);
}

/// Opens the inspector for `target`, or closes it if it's open.
pub fn toggle(target: AnyWindowHandle, cx: &mut App) {
    if let Some(open) = cx.default_global::<Open>().0.take() {
        // Afterwards, since the inspector may be busy now, with the key press that closes it.
        cx.defer(move |cx| {
            open.update(cx, |_, window, _| window.remove_window()).ok();
        });
        return;
    }
    let bounds = Bounds::centered(None, size(px(420.), px(680.)), cx);
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            app_id: Some("waykit-performance-inspector".into()),
            ..Default::default()
        },
        |window, cx| {
            window.set_window_title("Performance");
            cx.new(|cx| Inspector::new(target, cx))
        },
    );
    if let Ok(opened) = opened {
        cx.set_global(Open(Some(opened)));
    }
}

/// What the inspector last saw.
#[derive(Default)]
struct Look {
    /// Frames that reached the screen in the last second, if the platform counts them.
    shown_a_second: Option<f64>,
    frames_a_second: f64,
    /// The average and the slowest frame in the last second, in milliseconds.
    average_ms: f64,
    slowest_ms: f64,
    /// The recent frames, in milliseconds, oldest first.
    graph: Vec<f64>,
    frames_drawn: u64,
    views_a_second: f64,
    /// The views that took longest since the last look: name, rebuilds and milliseconds.
    views: Vec<(SharedString, u64, f64)>,
    memory: Option<u64>,
    counted: Option<(u64, u64)>,
    cpu: Option<f64>,
    /// Each thread: name and CPU.
    threads: Vec<(SharedString, f64)>,
}

/// The process's CPU time, and each thread's, in ticks.
#[derive(Default)]
struct CpuTime {
    at: Option<Instant>,
    process: u64,
    threads: HashMap<String, u64>,
}

struct Inspector {
    target: AnyWindowHandle,
    scroll: gpui::ScrollHandle,
    /// Frames shown when it last looked, and when.
    shown_before: Option<(u64, Instant)>,
    look: Look,
    cpu: CpuTime,
    taken_before: u64,
    _looking: Task<()>,
}

impl Inspector {
    fn new(target: AnyWindowHandle, cx: &mut Context<Self>) -> Self {
        cx.set_recording_stats(true);
        cx.on_release(|_, cx| {
            cx.set_recording_stats(false);
            cx.default_global::<Open>().0 = None;
        })
        .detach();
        let looking = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOK_EVERY).await;
                if this.update(cx, |this, cx| this.look_again(cx)).is_err() {
                    break;
                }
            }
        });
        Self {
            target,
            scroll: gpui::ScrollHandle::new(),
            shown_before: None,
            look: Look::default(),
            cpu: CpuTime::default(),
            taken_before: TAKEN.load(Ordering::Relaxed),
            _looking: looking,
        }
    }

    fn look_again(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let mut look = Look::default();
        let mut shown_now = None;
        let gone = self.target.update(cx, |_, window, _| {
            shown_now = window.frames_shown();
            let stats = window.stats();
            let frames: Vec<_> = stats.frames().copied().collect();
            let last_second: Vec<_> = frames
                .iter()
                .filter(|frame| now.duration_since(frame.at) <= Duration::from_secs(1))
                .collect();
            let ms = |took: Duration| took.as_secs_f64() * 1000.;
            look.frames_a_second = last_second.len() as f64;
            if !last_second.is_empty() {
                look.average_ms = last_second.iter().map(|frame| ms(frame.took)).sum::<f64>()
                    / last_second.len() as f64;
                look.slowest_ms = last_second
                    .iter()
                    .map(|frame| ms(frame.took))
                    .fold(0., f64::max);
            }
            look.views_a_second = last_second
                .iter()
                .map(|frame| frame.views_rebuilt as f64)
                .sum();
            look.graph = frames
                .iter()
                .rev()
                .take(GRAPH_FRAMES)
                .rev()
                .map(|frame| ms(frame.took))
                .collect();
            look.frames_drawn = stats.frames_drawn();
            let mut views: Vec<_> = stats
                .views()
                .map(|(name, record)| {
                    (
                        SharedString::from(short_name(name)),
                        record.rebuilds,
                        ms(record.took),
                    )
                })
                .collect();
            views.sort_by(|a, b| b.2.total_cmp(&a.2));
            views.truncate(8);
            look.views = views;
            window.stats_mut().clear_views();
        });
        if gone.is_err() {
            // The window it looked at was closed.
            self.look.frames_a_second = 0.;
            cx.notify();
            return;
        }

        if let Some(shown) = shown_now {
            if let Some((before, then)) = self.shown_before {
                let seconds = now.duration_since(then).as_secs_f64().max(0.001);
                look.shown_a_second = Some((shown.saturating_sub(before)) as f64 / seconds);
            }
            self.shown_before = Some((shown, now));
        }
        look.memory = memory();
        if COUNTING.load(Ordering::Relaxed) {
            let taken = TAKEN.load(Ordering::Relaxed);
            let seconds = LOOK_EVERY.as_secs_f64();
            let rate = ((taken - self.taken_before) as f64 / seconds) as u64;
            self.taken_before = taken;
            look.counted = Some((IN_USE.load(Ordering::Relaxed), rate));
        }
        (look.cpu, look.threads) = self.cpu_use(now);
        self.look = look;
        cx.notify();
    }

    /// The process's CPU use, and each thread's, since the last look, as a share of one core.
    fn cpu_use(&mut self, now: Instant) -> (Option<f64>, Vec<(SharedString, f64)>) {
        let process = cpu_ticks("/proc/self/stat");
        let mut threads = HashMap::new();
        if let Ok(tasks) = fs::read_dir("/proc/self/task") {
            for task in tasks.flatten() {
                let path = task.path();
                let name = fs::read_to_string(path.join("comm"))
                    .map(|name| name.trim().to_string())
                    .unwrap_or_default();
                let key = format!("{name} {}", task.file_name().to_string_lossy());
                if let Some(ticks) = cpu_ticks(&path.join("stat").to_string_lossy()) {
                    threads.insert(key, ticks);
                }
            }
        }
        let before = std::mem::replace(
            &mut self.cpu,
            CpuTime {
                at: Some(now),
                process: process.unwrap_or(0),
                threads: threads.clone(),
            },
        );
        let Some(then) = before.at else {
            return (None, Vec::new());
        };
        let seconds = now.duration_since(then).as_secs_f64().max(0.001);
        let share = |ticks: u64, earlier: u64| {
            ticks.saturating_sub(earlier) as f64 / TICKS_A_SECOND / seconds
        };
        let cpu = process.map(|ticks| share(ticks, before.process));
        let mut by_thread: Vec<_> = threads
            .iter()
            .map(|(key, ticks)| {
                let name = key.rsplit_once(' ').map_or(key.as_str(), |(name, _)| name);
                let earlier = before.threads.get(key).copied().unwrap_or(*ticks);
                (SharedString::from(name.to_string()), share(*ticks, earlier))
            })
            .collect();
        by_thread.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        (cpu, by_thread)
    }
}

/// The time a process or thread has been running, from its `stat` file, in ticks.
fn cpu_ticks(path: &str) -> Option<u64> {
    let stat = fs::read_to_string(path).ok()?;
    parse_cpu_ticks(&stat)
}

/// User and system time, the 14th and 15th fields, counted after the name in parentheses,
/// which may hold spaces.
fn parse_cpu_ticks(stat: &str) -> Option<u64> {
    let after_name = &stat[stat.rfind(')')? + 2..];
    let fields: Vec<&str> = after_name.split_whitespace().collect();
    let user: u64 = fields.get(11)?.parse().ok()?;
    let system: u64 = fields.get(12)?.parse().ok()?;
    Some(user + system)
}

/// How much memory the system gave the app, in bytes.
fn memory() -> Option<u64> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    parse_memory(&status)
}

fn parse_memory(status: &str) -> Option<u64> {
    let line = status.lines().find(|line| line.starts_with("VmRSS:"))?;
    let kilobytes: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kilobytes * 1024)
}

/// A type's name without its path or its generics: `a::b::List<c::Row>` is `List`.
fn short_name(name: &str) -> &str {
    let name = name.split('<').next().unwrap_or(name);
    name.rsplit("::").next().unwrap_or(name)
}

fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1024. / 1024.)
}

impl Render for Inspector {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::theme_window(window, cx);
        let theme = cx.theme();
        let look = &self.look;
        let heading = |text: &'static str| {
            div()
                .pt(px(14.))
                .pb(px(6.))
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.secondary_label)
                .child(text)
        };
        let row = |name: SharedString, value: String| {
            div()
                .flex()
                .justify_between()
                .gap_4()
                .py(px(3.))
                .child(div().truncate().child(name))
                .child(
                    div()
                        .flex_none()
                        .text_color(theme.secondary_label)
                        .child(value),
                )
        };
        let shown = look.shown_a_second.unwrap_or(look.frames_a_second);
        let idle = shown < 0.5 && look.frames_a_second == 0.;
        let big = |value: String, label: &'static str| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .p(px(10.))
                .rounded(px(12.))
                .rounded_smoothing(1.)
                .bg(theme.raised)
                .child(
                    div()
                        .text_size(px(22.))
                        .line_height(px(28.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(value),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.secondary_label)
                        .child(label),
                )
        };

        // One bar a frame; the line is a 60 frames a second frame, 16.7 ms.
        let tallest = look.graph.iter().copied().fold(16.7, f64::max);
        let graph_height = 60.;
        let budget = 16.7 / tallest * graph_height;
        let graph = div()
            .relative()
            .flex()
            .items_end()
            .gap(px(1.))
            .h(px(graph_height as f32))
            .p(px(0.))
            .children(look.graph.iter().map(|ms| {
                let over = *ms > 16.7;
                div()
                    .w(px(2.))
                    .h(px(((ms / tallest) * graph_height).max(1.) as f32))
                    .rounded(px(1.))
                    .bg(if over { theme.red } else { theme.accent })
            }))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(px(budget as f32))
                    .h(px(1.))
                    .bg(theme.separator),
            );

        let page = div()
            .id("inspector")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .smooth_scroll()
            .p(px(16.))
            .text_color(theme.label)
            .text_size(px(12.))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(big(
                        if idle {
                            "Idle".into()
                        } else {
                            format!("{shown:.0}")
                        },
                        "frames on screen a second",
                    ))
                    .child(big(
                        format!("{:.0}", look.frames_a_second),
                        "frames rebuilt a second",
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .pt(px(8.))
                    .child(big(format!("{:.1} ms", look.average_ms), "average rebuild"))
                    .child(big(format!("{:.1} ms", look.slowest_ms), "slowest rebuild")),
            )
            .child(div().pt(px(8.)).text_color(theme.secondary_label).child(
                "Scrolling and video reach the screen without rebuilding, so the \
                         screen can get more frames than are rebuilt.",
            ))
            .child(heading("RECENT REBUILDS, BUILDING AND LAYOUT"))
            .child(graph)
            .when(idle, |this| {
                this.child(
                    div()
                        .pt(px(6.))
                        .text_color(theme.secondary_label)
                        .child("Nothing changed, so nothing was drawn."),
                )
            })
            .child(heading("REDRAWS"))
            .child(row("Frames drawn".into(), look.frames_drawn.to_string()))
            .child(row(
                "Views rebuilt a second".into(),
                format!("{:.0}", look.views_a_second),
            ))
            .child(heading("SLOWEST VIEWS, LAST HALF SECOND"))
            .when(look.views.is_empty(), |this| {
                this.child(
                    div()
                        .text_color(theme.secondary_label)
                        .child("None were rebuilt."),
                )
            })
            .children(look.views.iter().map(|(name, rebuilds, ms)| {
                let each = ms / (*rebuilds).max(1) as f64;
                row(
                    name.clone(),
                    format!("{rebuilds} rebuilds, {each:.2} ms each"),
                )
            }))
            .child(heading("MEMORY"))
            .child(row(
                "Given by the system".into(),
                look.memory.map_or("Unknown".into(), megabytes),
            ))
            .child(match look.counted {
                Some((in_use, rate)) => div()
                    .child(row("Taken by the app".into(), megabytes(in_use)))
                    .child(row("Taken a second".into(), format!("{rate} times"))),
                None => div().py(px(3.)).text_color(theme.secondary_label).child(
                    "To count what the app takes, use waykit::inspector::CountingAllocator.",
                ),
            })
            .child(heading("CPU"))
            .child(row(
                "The whole app".into(),
                look.cpu
                    .map_or("Measuring…".into(), |cpu| format!("{:.0}%", cpu * 100.)),
            ))
            .child(heading("THREADS"))
            .children(
                look.threads
                    .iter()
                    .map(|(name, cpu)| row(name.clone(), format!("{:.0}%", cpu * 100.))),
            );
        div()
            .relative()
            .size_full()
            .bg(theme.window)
            .child(page)
            .child(
                gpui::scrollbar("inspector-bar", &self.scroll)
                    .colors(theme.scroll_thumb, theme.scroll_thumb_active),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_shortened() {
        assert_eq!(
            short_name("waykit::video::controls::VideoControls"),
            "VideoControls"
        );
        assert_eq!(short_name("a::List<b::Row>"), "List");
        assert_eq!(short_name("Page"), "Page");
    }

    #[test]
    fn cpu_time_is_read_even_with_spaces_in_the_name() {
        let stat = "1234 (video (main)) S 1 1234 1234 0 -1 4194560 100 0 0 0 250 50 0 0 20 0 9";
        assert_eq!(parse_cpu_ticks(stat), Some(300));
        assert_eq!(parse_cpu_ticks("nonsense"), None);
    }

    #[test]
    fn memory_is_read_from_the_status_file() {
        let status = "Name:\tvideo\nVmPeak:\t  900 kB\nVmRSS:\t  2048 kB\nThreads:\t9\n";
        assert_eq!(parse_memory(status), Some(2048 * 1024));
    }
}
