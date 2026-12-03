//! Rows that lists keep from the frame before, for a frame that only scrolled.

use crate::{
    App, Bounds, ContentMask, PaintIndex, Pixels, Point, PrepaintStateIndex, TextStyle, Window, px,
    window::SceneRange as _,
};
use collections::FxHashMap;
use std::{mem, ops::Range};

/// A row as the last frame drew it.
#[derive(Clone)]
pub(super) struct KeptRow {
    pub(super) bounds: Bounds<Pixels>,
    pub(super) prepaint: Range<PrepaintStateIndex>,
    pub(super) paint: Range<PaintIndex>,
}

/// What a list keeps of the frame it drew.
#[derive(Default)]
pub(super) struct KeptRows {
    frame: u64,
    pub(super) rows: FxHashMap<usize, KeptRow>,
    mask: ContentMask<Pixels>,
    hitbox_mask: ContentMask<Pixels>,
    pointer: Point<Pixels>,
    item_count: usize,
    text_style: Option<TextStyle>,
}

impl KeptRows {
    /// For the frame being drawn, with no rows yet. Called where the rows are prepainted.
    pub(super) fn begin(item_count: usize, window: &Window) -> Self {
        Self {
            frame: window.frames_drawn,
            rows: FxHashMap::default(),
            mask: window.content_mask(),
            hitbox_mask: window.hitbox_mask(),
            pointer: window.mouse_position(),
            item_count,
            text_style: Some(window.text_style()),
        }
    }

    pub(super) fn mask(&self) -> ContentMask<Pixels> {
        self.mask
    }

    /// Whether rows of this, the last frame, can be kept in `next`.
    pub(super) fn can_be_kept_in(&self, next: &Self, window: &Window, cx: &App) -> bool {
        window.can_keep_rows(cx) && self.follows(next)
    }

    /// Whether `next` is the frame after this one, with nothing different around its rows.
    pub(super) fn follows(&self, next: &Self) -> bool {
        self.frame + 1 == next.frame
            && self.item_count == next.item_count
            && self.hitbox_mask == next.hitbox_mask
            && self.text_style == next.text_style
    }

    /// Row `ix`, as long as it could be kept somewhere.
    pub(super) fn row(&self, ix: usize) -> Option<&KeptRow> {
        // At the edge it wasn't painted whole, and under the pointer it may have looked another way.
        self.rows.get(&ix).filter(|row| {
            row.bounds.intersect(&self.mask.bounds) == row.bounds
                && !is_near(row.bounds, self.pointer)
        })
    }

    /// How far row `ix` goes to `origin`, if it can be kept there.
    pub(super) fn moved(
        &self,
        ix: usize,
        origin: Point<Pixels>,
        next: &Self,
        scale: f32,
    ) -> Option<(KeptRow, Point<Pixels>)> {
        let row = self.row(ix)?;
        let delta = origin - row.bounds.origin;
        let whole = |pixels: Pixels| {
            let scaled = f32::from(pixels) * scale;
            (scaled - scaled.round()).abs() < 0.05
        };
        let moved = Bounds::new(origin, row.bounds.size);
        let pointed_at = is_near(row.bounds, next.pointer) || is_near(moved, next.pointer);
        (!pointed_at && whole(delta.x) && whole(delta.y)).then(|| (row.clone(), delta))
    }
}

/// Whether the pointer is in `bounds`, give or take a pixel for rounding.
fn is_near(bounds: Bounds<Pixels>, pointer: Point<Pixels>) -> bool {
    bounds.dilate(px(1.)).contains(&pointer)
}

impl KeptRow {
    /// Prepaints this row again, `delta` from where it was.
    pub(super) fn prepaint_moved(self, delta: Point<Pixels>, window: &mut Window) -> Self {
        let start = window.prepaint_index();
        let mask = window.hitbox_mask();
        window.reuse_moved_prepaint(self.prepaint, delta, mask);
        Self {
            bounds: Bounds::new(self.bounds.origin + delta, self.bounds.size),
            prepaint: start..window.prepaint_index(),
            paint: self.paint,
        }
    }

    /// Paints this row again, `delta` from where `old_mask` clipped it.
    pub(super) fn paint_moved(
        &self,
        delta: Point<Pixels>,
        old_mask: ContentMask<Pixels>,
        window: &mut Window,
    ) -> Self {
        let start = window.paint_index();
        window.reuse_moved_paint(self.paint.clone(), delta, old_mask);
        Self {
            paint: start..window.paint_index(),
            ..self.clone()
        }
    }
}

/// A row that's prepainted, and may be kept once it's painted.
pub(super) struct BuiltRow {
    bounds: Bounds<Pixels>,
    prepaint: Range<PrepaintStateIndex>,
    pinned: bool,
}

impl BuiltRow {
    /// Prepaints a row with `f`, noting whether anything in it can't be moved as it is.
    pub(super) fn prepaint(
        bounds: Bounds<Pixels>,
        window: &mut Window,
        f: impl FnOnce(&mut Window),
    ) -> Self {
        let start = window.prepaint_index();
        let first_hitbox = window.next_frame.hitboxes.len();
        let hitbox_mask = window.hitbox_mask();
        let outer = mem::replace(&mut window.row_is_pinned, false);
        f(window);
        let own = window.row_is_pinned;
        window.row_is_pinned = outer || own;
        let end = window.prepaint_index();
        let masked = window.next_frame.hitboxes[first_hitbox..]
            .iter()
            .any(|hitbox| hitbox.content_mask != hitbox_mask);
        Self {
            bounds,
            pinned: own || masked || !start.same_windows(&end),
            prepaint: start..end,
        }
    }

    /// Paints it with `f`, and gives it back if it can be kept.
    pub(super) fn paint(
        &self,
        window: &mut Window,
        f: impl FnOnce(&mut Window),
    ) -> Option<KeptRow> {
        let start = window.paint_index();
        f(window);
        let paint = start..window.paint_index();
        let can_move = !self.pinned
            && paint.start.same_handlers(&paint.end)
            && window.next_frame.scene.can_move(paint.scene_range());
        can_move.then(|| KeptRow {
            bounds: self.bounds,
            prepaint: self.prepaint.clone(),
            paint,
        })
    }
}
