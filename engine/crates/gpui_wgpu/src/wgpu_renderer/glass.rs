//! What keeps glass fast: how it's cut up, what's worked out only once, and how much is done for
//! each frame.

use gpui::{Bounds, ScaledGlass, ScaledPixels, point, size};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

/// How often what's behind is read for a pixel where the glass bends. Phones' pixels are too small
/// for more to show.
const MOST_TAPS: f32 = if cfg!(target_os = "android") { 4.0 } else { 8.0 };

/// How well glass is drawn. Anything but the best is for while things move.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassQuality {
    /// How often what's behind is read for a pixel where the glass bends. At least 2, or some
    /// colors would be missing.
    pub(super) taps: f32,
    /// From which blur, in device pixels, a quarter of the size is enough to start from.
    pub(super) coarse_from: f32,
    /// Whether what's blurred may be that of the frame before, every other time.
    pub(super) may_be_late: bool,
}

impl Default for GlassQuality {
    fn default() -> Self {
        Self::at(0)
    }
}

impl GlassQuality {
    /// The lowest level.
    pub const LAST: u8 = 3;

    /// From 0, the best, to [`Self::LAST`].
    pub fn at(level: u8) -> Self {
        Self {
            taps: if level == 0 { MOST_TAPS } else { 2.0 },
            coarse_from: if level < 2 { 12.0 } else { 5.0 },
            may_be_late: level >= Self::LAST,
        }
    }
}

/// Finds how well glass can be drawn with every frame still in time for the display, whatever its
/// refresh rate. It learns from the frames themselves: when some come late, less is done, and after
/// a while without any, more is tried again.
#[derive(Debug)]
pub struct FrameBudget {
    level: u8,
    /// One bit for each of the latest frames: whether it was late.
    late: u16,
    /// Frames in time since the level last changed.
    in_time: u32,
    /// How many it takes to try more. Longer each time that turned out to be too much.
    patience: u32,
    /// The level was raised, and it isn't known yet whether that holds.
    is_trying: bool,
    before: Option<Instant>,
}

impl Default for FrameBudget {
    fn default() -> Self {
        Self { level: 0, late: 0, in_time: 0, patience: Self::PATIENCE, is_trying: false, before: None }
    }
}

impl FrameBudget {
    const PATIENCE: u32 = 180;
    const MOST_PATIENCE: u32 = 7200;
    /// So many late frames of the latest are too many. One alone can be anything.
    const TOO_MANY: u32 = 3;
    const LATEST: u16 = 0x0fff;

    /// A frame went to the display `at` this time, which shows one every `period`.
    pub fn frame(&mut self, at: Instant, period: Duration) {
        let Some(before) = self.before.replace(at) else { return };
        let passed = at.saturating_duration_since(before);
        if passed > period * 5 {
            // Nothing moved in between: that's no late frame.
            self.late = 0;
            return;
        }
        let is_late = passed > period.mul_f32(1.45);
        self.late = (self.late << 1 | u16::from(is_late)) & Self::LATEST;
        if self.late.count_ones() >= Self::TOO_MANY {
            self.late = 0;
            self.in_time = 0;
            if self.is_trying {
                self.patience = (self.patience * 2).min(Self::MOST_PATIENCE);
                self.is_trying = false;
            }
            self.level = (self.level + 1).min(GlassQuality::LAST);
            return;
        }
        self.in_time += 1;
        if self.in_time < self.patience {
            return;
        }
        self.in_time = 0;
        // It held for as long as that takes.
        self.is_trying = self.level > 0;
        self.level = self.level.saturating_sub(1);
    }

    /// How well to draw while things move.
    pub fn level(&self) -> u8 {
        self.level
    }
}

/// What decides glass's shape, bit by bit: with the same, the same map does.
type Shape = Vec<u32>;

fn shape_of(glass: &ScaledGlass, size: [u32; 2]) -> Shape {
    let count = glass.look[3] as usize;
    let mut shape = vec![size[0], size[1], glass.lens[1].to_bits(), glass.lens[3].to_bits()];
    for at in 0..count {
        shape.extend(glass.shapes[at].map(f32::to_bits));
        shape.extend(glass.corners[at][..2].iter().map(|value| value.to_bits()));
    }
    shape
}

struct Map {
    /// None as long as it was only seen once: it may be moving, and different every frame.
    view: Option<wgpu::TextureView>,
    used: u64,
}

/// Maps of glass: for each pixel, how far it is from the edge and which way is out. Working that
/// out for shapes that flow into each other is most of what glass costs, and as long as they stay
/// as they are, it's done once.
#[derive(Default)]
pub(super) struct GlassMaps {
    maps: HashMap<Shape, Map>,
    frame: u64,
}

pub(super) enum MapState {
    /// It's drawn already.
    Ready(wgpu::TextureView),
    /// It's worth drawing now, into this.
    Draw(wgpu::TextureView),
    /// Not yet.
    None,
}

impl GlassMaps {
    pub(super) const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
    /// Frames after which one that isn't used goes.
    const KEPT: u64 = 120;

    pub(super) fn next_frame(&mut self) {
        self.frame += 1;
        let frame = self.frame;
        self.maps.retain(|_, map| map.used + Self::KEPT > frame);
    }

    pub(super) fn find(&mut self, device: &wgpu::Device, glass: &ScaledGlass, size: [u32; 2]) -> MapState {
        // One shape alone is as quick to work out as to look up.
        if glass.look[3] < 2.0 {
            return MapState::None;
        }
        let frame = self.frame;
        let Some(map) = self.maps.get_mut(&shape_of(glass, size)) else {
            self.maps.insert(shape_of(glass, size), Map { view: None, used: frame });
            return MapState::None;
        };
        let was_before = map.used < frame;
        map.used = frame;
        if let Some(view) = &map.view {
            return MapState::Ready(view.clone());
        }
        if !was_before {
            return MapState::None;
        }
        let view = map_texture(device, size);
        map.view = Some(view.clone());
        MapState::Draw(view)
    }
}

/// A texture for a map.
pub(super) fn map_texture(device: &wgpu::Device, [width, height]: [u32; 2]) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("glass_map"),
            size: wgpu::Extent3d { width: width.max(1), height: height.max(1), depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: GlassMaps::FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

/// The most parts one glass is cut into. More would be no faster.
pub(super) const MOST_GLASS_PARTS: usize = 48;

/// Cuts glass into rectangles that each have only the shapes that matter there. Most have one,
/// which is drawn far faster, and what's empty isn't drawn at all. With a map it doesn't matter
/// which shapes there are, only whether there are any.
pub(super) fn glass_parts(bounds: Bounds<ScaledPixels>, glass: &ScaledGlass, has_map: bool, taps: f32) -> Vec<(Bounds<ScaledPixels>, ScaledGlass)> {
    let count = glass.look[3] as usize;
    let (width, height) = (bounds.size.width.0, bounds.size.height.0);
    // Shapes flow into each other up to the melt apart, and the shadow goes about as far.
    let reach = glass.lens[3].max(34.0 * glass.corners[0][2]);
    let around: Vec<[f32; 4]> = glass.shapes[..count]
        .iter()
        .map(|[x, y, w, h]| [(x - reach).floor().max(0.0), (y - reach).floor().max(0.0), (x + w + reach).ceil().min(width), (y + h + reach).ceil().min(height)])
        .collect();
    let lines = |low: usize, high: usize| {
        let mut lines: Vec<f32> = around.iter().flat_map(|part| [part[low], part[high]]).collect();
        lines.sort_by(f32::total_cmp);
        lines.dedup();
        lines
    };
    let (across, down) = (lines(0, 2), lines(1, 3));
    let mut parts: Vec<([f32; 4], u32)> = Vec::new();
    for rows in down.windows(2) {
        let row = parts.len();
        for columns in across.windows(2) {
            let is_here = |at: &usize| around[*at][0] <= columns[0] && around[*at][2] >= columns[1] && around[*at][1] <= rows[0] && around[*at][3] >= rows[1];
            let here = (0..count).filter(is_here).fold(0, |all, at| all | 1 << at);
            let here = if has_map { here.min(1) } else { here };
            match parts[row..].last_mut() {
                // Goes on from the one beside it.
                Some((part, shapes)) if *shapes == here && part[2] == columns[0] => part[2] = columns[1],
                _ if here != 0 => parts.push(([columns[0], rows[0], columns[1], rows[1]], here)),
                _ => {}
            }
        }
    }
    if parts.len() > MOST_GLASS_PARTS {
        parts = vec![([0.0, 0.0, width, height], (1u32 << count) - 1)];
    }
    parts
        .into_iter()
        .map(|([left, top, right, bottom], shapes)| {
            let mut own = *glass;
            if has_map {
                // There only the map's size is needed.
                own.shapes[0] = [0.0, 0.0, width, height];
            } else {
                let mut to = 0;
                for at in (0..count).filter(|at| shapes & 1 << at != 0) {
                    (own.shapes[to], own.corners[to]) = (glass.shapes[at], glass.corners[at]);
                    to += 1;
                }
                own.look[3] = to as f32;
            }
            // Where the shapes are measured from, which is no longer where the part begins.
            own.corners[0][3] = bounds.origin.x.0;
            own.corners[1][3] = bounds.origin.y.0;
            own.corners[1][2] = taps;
            let part = Bounds::new(point(bounds.origin.x + ScaledPixels(left), bounds.origin.y + ScaledPixels(top)), size(ScaledPixels(right - left), ScaledPixels(bottom - top)));
            (part, own)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PERIOD: Duration = Duration::from_micros(11_111);

    /// Runs `count` frames that each take `periods` of the display's.
    fn run(budget: &mut FrameBudget, now: &mut Instant, count: u32, periods: f32) {
        for _ in 0..count {
            *now += PERIOD.mul_f32(periods);
            budget.frame(*now, PERIOD);
        }
    }

    #[test]
    fn frames_in_time_keep_the_best() {
        let (mut budget, mut now) = (FrameBudget::default(), Instant::now());
        run(&mut budget, &mut now, 1000, 1.0);
        assert_eq!(budget.level(), 0);
    }

    #[test]
    fn late_frames_do_less_and_time_brings_it_back() {
        let (mut budget, mut now) = (FrameBudget::default(), Instant::now());
        run(&mut budget, &mut now, 4, 2.0);
        assert_eq!(budget.level(), 1);
        run(&mut budget, &mut now, 40, 2.0);
        assert_eq!(budget.level(), GlassQuality::LAST);
        run(&mut budget, &mut now, FrameBudget::PATIENCE * 3 + 10, 1.0);
        assert_eq!(budget.level(), 0);
    }

    #[test]
    fn one_late_frame_and_a_rest_change_nothing() {
        let (mut budget, mut now) = (FrameBudget::default(), Instant::now());
        for _ in 0..20 {
            run(&mut budget, &mut now, 1, 2.0);
            run(&mut budget, &mut now, 12, 1.0);
            run(&mut budget, &mut now, 1, 90.0);
        }
        assert_eq!(budget.level(), 0);
    }

    #[test]
    fn what_was_too_much_is_tried_less_often() {
        let (mut budget, mut now) = (FrameBudget::default(), Instant::now());
        // The best is always too much here, and one less never is.
        let mut late = 0;
        for _ in 0..20_000 {
            let is_late = budget.level() == 0;
            late += u32::from(is_late);
            run(&mut budget, &mut now, 1, if is_late { 2.0 } else { 1.0 });
        }
        assert!(late < 40, "{late} of 20,000 late");
    }

    #[test]
    fn parts_cover_every_shape_once() {
        let mut glass = ScaledGlass { lens: [26.0, 20.0, 0.7, 24.0], look: [0.3, 1.0, 0.3, 3.0], ..Default::default() };
        glass.shapes[..3].copy_from_slice(&[[50.0, 50.0, 60.0, 60.0], [130.0, 60.0, 60.0, 60.0], [60.0, 300.0, 280.0, 44.0]]);
        glass.corners[0][2] = 1.0;
        let bounds = Bounds::new(point(ScaledPixels(7.0), ScaledPixels(9.0)), size(ScaledPixels(400.0), ScaledPixels(400.0)));
        for has_map in [false, true] {
            let parts = glass_parts(bounds, &glass, has_map, 4.0);
            assert!(parts.len() < MOST_GLASS_PARTS);
            for x in 0..400 {
                for y in 0..400 {
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    let near = glass.shapes[..3].iter().any(|[sx, sy, w, h]| px > sx - 34.0 && px < sx + w + 34.0 && py > sy - 34.0 && py < sy + h + 34.0);
                    let covered = parts
                        .iter()
                        .filter(|(part, _)| {
                            let (left, top) = (part.origin.x.0 - 7.0, part.origin.y.0 - 9.0);
                            px > left && px < left + part.size.width.0 && py > top && py < top + part.size.height.0
                        })
                        .count();
                    assert_eq!(covered, usize::from(near), "at {x}, {y}");
                }
            }
        }
    }
}
