//! Small pictures of a video at moments spread along it, for hovering the playback bar.
//!
//! A second player, without sound, jumps to each moment in the background and keeps a small
//! frame. The moment being hovered is made first, then the rest, spread out evenly.

use alhazen_core::{Player, PlayerConfig, Source, VideoFrame, audio::AudioOutputConfig};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// How many pictures a video gets at most.
pub(crate) const MOST: u32 = 100;

/// The closest two pictures may be.
const CLOSEST: Duration = Duration::from_secs(1);

/// How big a picture may be, in pixels.
pub(crate) const SIZE: (u32, u32) = (320, 180);

/// How long to wait for one picture before giving up on it.
const GIVE_UP_AFTER: Duration = Duration::from_secs(3);

/// How far from the moment asked for a picture may be.
const NEAR_ENOUGH: Duration = Duration::from_millis(500);

/// No moment is asked for first.
const NOTHING: usize = usize::MAX;

/// How far apart the pictures of a video `length` long are, and how many there are.
pub(crate) fn spacing(length: Duration) -> (Duration, usize) {
    let apart = (length / MOST).max(CLOSEST);
    let count = (length.as_secs_f64() / apart.as_secs_f64()).ceil().max(1.) as usize;
    (apart, count)
}

/// The order pictures are made in when none is asked for: first, middle, then halves of
/// halves, so the whole bar soon has pictures somewhere near.
pub(crate) fn spread_order(count: usize) -> Vec<usize> {
    let mut order = Vec::with_capacity(count);
    let mut taken = vec![false; count];
    let mut parts = 1;
    while order.len() < count {
        for part in 0..parts {
            let index = part * count / parts;
            if index < count && !taken[index] {
                taken[index] = true;
                order.push(index);
            }
        }
        if parts >= count {
            order.extend((0..count).filter(|&index| !std::mem::replace(&mut taken[index], true)));
        }
        parts *= 2;
    }
    order
}

#[derive(Default)]
struct Shared {
    /// How far apart the pictures are; set once the video is open.
    apart: Mutex<Option<Duration>>,
    pictures: Mutex<Vec<Option<VideoFrame>>>,
    /// The picture to make next.
    wanted: AtomicUsize,
    stop: AtomicBool,
}

/// Makes and keeps the pictures. They stop being made when this is dropped.
pub(crate) struct Previews {
    shared: Arc<Shared>,
}

impl Previews {
    /// Starts making pictures of `source` in the background.
    pub(crate) fn start(source: String) -> Self {
        let shared = Arc::new(Shared {
            wanted: AtomicUsize::new(NOTHING),
            ..Shared::default()
        });
        let making = shared.clone();
        thread::Builder::new()
            .name("video-previews".into())
            .spawn(move || make(source, &making))
            .ok();
        Self { shared }
    }

    /// The picture closest to `at`, and which one it is. Asks for it first if it isn't made.
    pub(crate) fn at(&self, at: Duration) -> Option<(usize, VideoFrame)> {
        let apart = (*self.shared.apart.lock().ok()?)?;
        let pictures = self.shared.pictures.lock().ok()?;
        let index = ((at.as_secs_f64() / apart.as_secs_f64()).round() as usize)
            .min(pictures.len().checked_sub(1)?);
        match &pictures[index] {
            Some(picture) => Some((index, picture.clone())),
            None => {
                self.shared.wanted.store(index, Ordering::Relaxed);
                // Otherwise the nearest that's made.
                (1..pictures.len()).find_map(|distance| {
                    [index.checked_sub(distance), Some(index + distance)]
                        .into_iter()
                        .flatten()
                        .find_map(|near| Some((near, pictures.get(near)?.clone()?)))
                })
            }
        }
    }
}

impl Drop for Previews {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

fn make(source: String, shared: &Shared) {
    let config = PlayerConfig {
        prefer_hardware: true,
        audio_output: AudioOutputConfig::Disabled,
        max_output_size: Some(SIZE),
        ..PlayerConfig::default()
    };
    let Ok(player) = Source::parse(&source).and_then(|source| Player::open(source, config)) else {
        return;
    };
    let Some(length) = player.duration().filter(|_| player.is_seekable()) else {
        return;
    };
    let (apart, count) = spacing(length);
    *shared.pictures.lock().unwrap() = vec![None; count];
    *shared.apart.lock().unwrap() = Some(apart);
    let mut tried = vec![false; count];
    let mut order = spread_order(count).into_iter();
    while !shared.stop.load(Ordering::Relaxed) {
        let wanted = shared.wanted.swap(NOTHING, Ordering::Relaxed);
        let next = if wanted < count && !tried[wanted] {
            Some(wanted)
        } else {
            order.find(|&index| !tried[index])
        };
        let Some(index) = next else {
            break;
        };
        tried[index] = true;
        let at = apart * index as u32;
        if let Some(picture) = picture_at(&player, at, shared) {
            shared.pictures.lock().unwrap()[index] = Some(picture);
        }
    }
}

/// Jumps to `at`, and waits for its frame.
fn picture_at(player: &Player, at: Duration, shared: &Shared) -> Option<VideoFrame> {
    player.seek(at);
    let start = Instant::now();
    while start.elapsed() < GIVE_UP_AFTER && !shared.stop.load(Ordering::Relaxed) {
        if let Some(frame) = player.current_frame()
            && frame.pts().abs_diff(at) <= NEAR_ENOUGH
            && matches!(frame, VideoFrame::Bgra { .. })
        {
            return Some(frame);
        }
        thread::sleep(Duration::from_millis(2));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_videos_get_the_most_pictures_short_ones_one_a_second() {
        assert_eq!(
            spacing(Duration::from_secs(1000)),
            (Duration::from_secs(10), 100)
        );
        assert_eq!(
            spacing(Duration::from_secs(30)),
            (Duration::from_secs(1), 30)
        );
        assert_eq!(
            spacing(Duration::from_millis(500)),
            (Duration::from_secs(1), 1)
        );
        let (apart, count) = spacing(Duration::from_secs(665));
        assert_eq!(count, 100);
        assert!(apart * 99 < Duration::from_secs(665));
    }

    #[test]
    fn every_picture_is_made_once_first_ones_spread_out() {
        for count in [1, 2, 3, 7, 30, 100] {
            let order = spread_order(count);
            let mut sorted = order.clone();
            sorted.sort();
            assert_eq!(sorted, (0..count).collect::<Vec<_>>(), "{count}");
        }
        assert_eq!(&spread_order(100)[..4], &[0, 50, 25, 75]);
    }
}
