//! A light record of how a window draws, for performance inspectors.
//!
//! Nothing is recorded until [`crate::App::set_recording_stats`] turns it on.

use collections::FxHashMap;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// How many frames are kept.
const FRAMES_KEPT: usize = 600;

/// One frame the window drew.
#[derive(Clone, Copy, Debug)]
pub struct FrameRecord {
    /// When it finished.
    pub at: Instant,
    /// How long building and laying it out took on the main thread.
    pub took: Duration,
    /// How many views were rebuilt for it.
    pub views_rebuilt: u32,
}

/// How much one kind of view was rebuilt.
#[derive(Clone, Copy, Debug, Default)]
pub struct ViewRecord {
    /// How many times.
    pub rebuilds: u64,
    /// How long its `render` took in all, not counting the views inside it.
    pub took: Duration,
}

/// How a window draws: its recent frames, and which kinds of view were rebuilt.
#[derive(Debug, Default)]
pub struct WindowStats {
    frames: VecDeque<FrameRecord>,
    views: FxHashMap<&'static str, ViewRecord>,
    frames_drawn: u64,
    rebuilt_this_frame: u32,
}

impl WindowStats {
    /// The recent frames, oldest first.
    pub fn frames(&self) -> impl ExactSizeIterator<Item = &FrameRecord> {
        self.frames.iter()
    }

    /// How many frames were drawn since recording started.
    pub fn frames_drawn(&self) -> u64 {
        self.frames_drawn
    }

    /// Each kind of view, by its type's name, since [`Self::clear_views`].
    pub fn views(&self) -> impl Iterator<Item = (&'static str, &ViewRecord)> {
        self.views.iter().map(|(name, record)| (*name, record))
    }

    /// Starts counting views anew.
    pub fn clear_views(&mut self) {
        self.views.clear();
    }

    pub(crate) fn view_rebuilt(&mut self, name: &'static str, took: Duration) {
        let record = self.views.entry(name).or_default();
        record.rebuilds += 1;
        record.took += took;
        self.rebuilt_this_frame += 1;
    }

    pub(crate) fn frame_drawn(&mut self, took: Duration) {
        if self.frames.len() == FRAMES_KEPT {
            self.frames.pop_front();
        }
        self.frames.push_back(FrameRecord {
            at: Instant::now(),
            took,
            views_rebuilt: std::mem::take(&mut self.rebuilt_this_frame),
        });
        self.frames_drawn += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Context, IntoElement, Render, TestAppContext, Window, div};

    struct Counted;

    impl Render for Counted {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[crate::test]
    fn windows_record_only_once_asked(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| Counted);
        let drawn = |cx: &mut crate::VisualTestContext| {
            cx.update(|window, _| {
                (
                    window.stats().frames_drawn(),
                    window.stats().views().count(),
                )
            })
        };
        assert_eq!(drawn(cx), (0, 0), "nothing is recorded unless asked");

        cx.update(|_, cx| cx.set_recording_stats(true));
        view.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        let (frames, views) = drawn(cx);
        assert!(frames >= 1, "{frames}");
        assert_eq!(views, 1);
        let name = cx.update(|window, _| window.stats().views().next().unwrap().0);
        assert!(name.ends_with("Counted"), "{name}");
    }

    #[test]
    fn frames_count_the_views_rebuilt_for_them_and_old_ones_go() {
        let mut stats = WindowStats::default();
        stats.view_rebuilt("Page", Duration::from_millis(2));
        stats.view_rebuilt("Row", Duration::from_millis(1));
        stats.view_rebuilt("Row", Duration::from_millis(1));
        stats.frame_drawn(Duration::from_millis(5));
        stats.frame_drawn(Duration::from_millis(1));
        let frames: Vec<_> = stats.frames().map(|frame| frame.views_rebuilt).collect();
        assert_eq!(frames, [3, 0]);
        let rows = stats.views().find(|(name, _)| *name == "Row").unwrap().1;
        assert_eq!((rows.rebuilds, rows.took), (2, Duration::from_millis(2)));

        for _ in 0..FRAMES_KEPT {
            stats.frame_drawn(Duration::ZERO);
        }
        assert_eq!(stats.frames().len(), FRAMES_KEPT);
        assert_eq!(stats.frames_drawn(), FRAMES_KEPT as u64 + 2);
    }
}
