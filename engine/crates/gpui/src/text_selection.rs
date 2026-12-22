//! Selecting text that isn't an input, turned on with `text_selectable`.
//!
//! Each selectable text says where it is as it paints. One selection for the window runs from an
//! anchor to a focus, each a text and a byte index in it. Texts are kept in the order they were
//! painted in, along with their content, so rows that scrolled away still count.

use crate::{
    App, Bounds, ClipboardItem, Hitbox, Hsla, LineLayout, LongPressEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, ResolvedDirection, SelectionStyle,
    SharedString, TextSelectionKind, TouchPhase, Window, px,
};
use collections::FxHashMap;
use std::{any::Any, ops::Range, sync::Arc};
use unicode_segmentation::UnicodeSegmentation as _;

/// How far the pointer moves before a press is a selection rather than a click.
const DRAG_START: f32 = 4.;

/// A selectable text in a frame.
#[derive(Clone)]
pub(crate) struct SelectableText {
    pub(crate) key: u64,
    pub(crate) hitbox: Hitbox,
    pub(crate) text: SharedString,
    pub(crate) layout: Arc<LineLayout>,
    /// Where the layout's own coordinates start.
    pub(crate) origin: Point<Pixels>,
    pub(crate) bounds: Bounds<Pixels>,
    pub(crate) line_height: Pixels,
    pub(crate) copyable: bool,
    pub(crate) middle_click: bool,
    pub(crate) style: SelectionStyle,
    /// Part of a paragraph, whose lines have heights of their own.
    pub(crate) inline: bool,
}

impl SelectableText {
    /// Where `ranges` of it are, by line.
    fn geometry(&self, ranges: &[Range<usize>]) -> Vec<Vec<(usize, Bounds<Pixels>)>> {
        let layout = &self.layout.platform_layout;
        if self.inline {
            return layout
                .inline_geometry_for_ranges(ranges)
                .into_iter()
                .map(|parts| {
                    parts
                        .into_iter()
                        .map(|part| (part.visual_line_index, part.bounds))
                        .collect()
                })
                .collect();
        }
        ranges
            .iter()
            .map(|range| {
                layout
                    .selection_bounds(range.clone(), self.line_height)
                    .into_iter()
                    .map(|bounds| ((bounds.top() / self.line_height).round() as usize, bounds))
                    .collect()
            })
            .collect()
    }

    /// The words that `seen` touches, along with `first`, whole. Spaces between them come along.
    fn whole_words(
        &self,
        seen: &[Range<usize>],
        first: Option<&Range<usize>>,
    ) -> Vec<Range<usize>> {
        let overlaps = |a: &Range<usize>, b: &Range<usize>| a.start < b.end && b.start < a.end;
        let segments: Vec<(Range<usize>, bool)> = self
            .text
            .split_word_bound_indices()
            .map(|(index, segment)| {
                let is_word = segment.chars().any(char::is_alphanumeric);
                (index..index + segment.len(), is_word)
            })
            .collect();
        let is_first = |segment: &Range<usize>| first.is_some_and(|first| overlaps(first, segment));
        let touched = |segment: &Range<usize>| seen.iter().any(|seen| overlaps(seen, segment));
        let words = segments
            .iter()
            .filter(|(segment, is_word)| *is_word && (is_first(segment) || touched(segment)))
            .count();
        let mut ranges: Vec<Range<usize>> = Vec::new();
        for (segment, is_word) in segments {
            // A hand that shakes past the end of one word doesn't take the space after it.
            let takes = is_first(&segment) || (touched(&segment) && (is_word || words > 1));
            if !takes {
                continue;
            }
            match ranges.last_mut() {
                Some(last) if last.end == segment.start => last.end = segment.end,
                _ => ranges.push(segment),
            }
        }
        ranges
    }

    /// The letters seen from `start` to `end`, in its own coordinates. Without one of them, from
    /// its beginning or to its end.
    fn seen_between(
        &self,
        start: Option<Point<Pixels>>,
        end: Option<Point<Pixels>>,
    ) -> Vec<Range<usize>> {
        let letters: Vec<Range<usize>> = self
            .text
            .grapheme_indices(true)
            .map(|(index, letter)| index..index + letter.len())
            .collect();
        let geometry = self.geometry(&letters);
        let rtl = ResolvedDirection::from_first_strong(&self.text)
            .is_some_and(|direction| direction.is_rtl());
        // The line a point is on, or the closest one.
        let line_of = |point: Point<Pixels>| {
            geometry
                .iter()
                .flatten()
                .min_by(|(_, a), (_, b)| {
                    let away = |bounds: &Bounds<Pixels>| {
                        f32::from((bounds.top() - point.y).max(point.y - bounds.bottom()))
                    };
                    away(a).total_cmp(&away(b))
                })
                .map_or(0, |(line, _)| *line)
        };
        let mut start = start.map(|point| (line_of(point), point.x));
        let mut end = end.map(|point| (line_of(point), point.x));
        if let (Some(first), Some(last)) = (start, end)
            && first.0 > last.0
        {
            (start, end) = (end, start);
        }
        let on_one_line = match (start, end) {
            (Some(start), Some(end)) if start.0 == end.0 => {
                Some(start.1.min(end.1)..start.1.max(end.1))
            }
            _ => None,
        };
        let taken = |line: usize, x: Pixels| {
            if let (Some(across), Some(start)) = (&on_one_line, start) {
                return line == start.0 && across.contains(&x);
            }
            let after = start.is_none_or(|(at, from)| {
                line > at || (line == at && if rtl { x <= from } else { x >= from })
            });
            let before = end.is_none_or(|(at, to)| {
                line < at || (line == at && if rtl { x >= to } else { x <= to })
            });
            after && before
        };
        let mut ranges: Vec<Range<usize>> = Vec::new();
        for (letter, parts) in letters.into_iter().zip(&geometry) {
            // Letters with nothing to see, such as a line break, go with the one before.
            let takes = match parts.first() {
                Some((line, bounds)) => taken(*line, bounds.center().x),
                None => ranges.last().is_some_and(|last| last.end == letter.start),
            };
            if !takes {
                continue;
            }
            match ranges.last_mut() {
                Some(last) if last.end == letter.start => last.end = letter.end,
                _ => ranges.push(letter),
            }
        }
        ranges
    }

    fn index_at(&self, position: Point<Pixels>) -> usize {
        if position.y < self.bounds.top() {
            return 0;
        }
        if position.y >= self.bounds.bottom() {
            return self.text.len();
        }
        self.layout
            .platform_layout
            .byte_index_from_pixel_point(position - self.origin, self.line_height)
            .unwrap_or_else(|index| index)
            .min(self.text.len())
    }

    fn unit_at(&self, position: Point<Pixels>, kind: TextSelectionKind) -> Range<usize> {
        self.layout.platform_layout.selection_from_pixel_point(
            position - self.origin,
            self.line_height,
            kind,
        )
    }
}

/// What's kept of a text after it's gone from the screen.
#[derive(Clone)]
struct Known {
    text: SharedString,
    copyable: bool,
    middle_click: bool,
    /// Continues the line of the text before it.
    beside: bool,
}

type End = (u64, usize);

/// The window's selection.
#[derive(Default)]
pub(crate) struct TextSelection {
    /// Pressed here, not yet dragged.
    pressed: Option<(End, Point<Pixels>)>,
    /// Where the ends are in their texts.
    anchor_at: Point<Pixels>,
    focus_at: Point<Pixels>,
    style: SelectionStyle,
    anchor: Option<End>,
    focus: Option<End>,
    /// The word or line a double or triple click took, which a drag only adds whole ones to.
    unit: Option<(TextSelectionKind, u64, Range<usize>)>,
    dragging: bool,
    /// By a finger held on it.
    held: bool,
    /// Every text seen since the press, in order.
    order: Vec<u64>,
    known: FxHashMap<u64, Known>,
    /// The selected part of each text.
    ranges: FxHashMap<u64, Vec<Range<usize>>>,
}

impl TextSelection {
    fn is_in_use(&self) -> bool {
        self.pressed.is_some() || self.anchor.is_some()
    }

    pub(crate) fn ranges_in(&self, key: u64) -> Vec<Range<usize>> {
        self.ranges.get(&key).cloned().unwrap_or_default()
    }

    /// Takes in the texts of a frame, where they belong among those seen before.
    pub(crate) fn see(&mut self, texts: &[SelectableText]) {
        if !self.is_in_use() {
            return;
        }
        let ranks: FxHashMap<u64, usize> = self
            .order
            .iter()
            .enumerate()
            .map(|(rank, key)| (*key, rank))
            .collect();
        // New texts go after the one painted before them, or before the first one known.
        let mut before: Vec<u64> = Vec::new();
        let mut after: FxHashMap<u64, Vec<u64>> = FxHashMap::default();
        let mut last_known = None;
        for text in texts {
            if ranks.contains_key(&text.key) {
                last_known = Some(text.key);
            } else {
                match last_known {
                    Some(known) => after.entry(known).or_default().push(text.key),
                    None => before.push(text.key),
                }
            }
        }
        if !before.is_empty() || !after.is_empty() {
            let first = texts.iter().find_map(|text| ranks.get(&text.key).copied());
            let mut order = Vec::with_capacity(self.order.len() + texts.len());
            for (rank, key) in self.order.iter().enumerate() {
                if Some(rank) == first {
                    order.append(&mut before);
                }
                order.push(*key);
                order.extend(after.remove(key).unwrap_or_default());
            }
            order.append(&mut before);
            self.order = order;
        }
        let mut last: Option<Bounds<Pixels>> = None;
        for text in texts {
            let beside = last.is_some_and(|last| {
                text.bounds.top() < last.bottom()
                    && last.top() < text.bounds.bottom()
                    && text.bounds.left() >= last.right()
            });
            last = Some(text.bounds);
            let known = Known {
                text: text.text.clone(),
                copyable: text.copyable,
                middle_click: text.middle_click,
                beside,
            };
            self.known.insert(text.key, known);
        }
        self.update_ranges(texts);
    }

    fn update_ranges(&mut self, texts: &[SelectableText]) {
        let old = std::mem::take(&mut self.ranges);
        let (Some(anchor), Some(focus)) = (self.anchor, self.focus) else {
            return;
        };
        let rank = |key: u64| self.order.iter().position(|known| *known == key);
        let (Some(anchor_rank), Some(focus_rank)) = (rank(anchor.0), rank(focus.0)) else {
            return;
        };
        let (start, end) = if (anchor_rank, anchor.1) <= (focus_rank, focus.1) {
            ((anchor_rank, anchor.1), (focus_rank, focus.1))
        } else {
            ((focus_rank, focus.1), (anchor_rank, anchor.1))
        };
        for rank in start.0..=end.0 {
            let key = self.order[rank];
            let Some(len) = self.known.get(&key).map(|known| known.text.len()) else {
                continue;
            };
            let is_end = key == anchor.0 || key == focus.0;
            // Lines are whole either way.
            let by_lines = self
                .unit
                .as_ref()
                .is_some_and(|(kind, ..)| *kind != TextSelectionKind::Word);
            if is_end && self.style == SelectionStyle::Visual && !by_lines {
                let ranges = match texts.iter().find(|text| text.key == key) {
                    Some(text) => {
                        let first = (rank == anchor_rank).then_some(self.anchor_at);
                        let last = (rank == focus_rank).then_some(self.focus_at);
                        // Whichever text comes first is taken from its end on.
                        let (first, last) = if anchor_rank <= focus_rank {
                            (first, last)
                        } else {
                            (last, first)
                        };
                        let seen = text.seen_between(first, last);
                        match &self.unit {
                            Some((_, unit_key, unit)) => {
                                text.whole_words(&seen, (*unit_key == key).then_some(unit))
                            }
                            None => seen,
                        }
                    }
                    // Scrolled away, it keeps what was taken of it.
                    None => old.get(&key).cloned().unwrap_or_default(),
                };
                if !ranges.is_empty() {
                    self.ranges.insert(key, ranges);
                }
                continue;
            }
            let from = if rank == start.0 { start.1 } else { 0 };
            let to = if rank == end.0 { end.1.min(len) } else { len };
            if from < to {
                self.ranges.insert(key, vec![from..to]);
            }
        }
    }

    /// The selected text that `wanted` takes: lines apart, or a space apart on one line.
    fn text(&self, wanted: impl Fn(&Known) -> bool) -> Option<String> {
        let mut all = String::new();
        for key in &self.order {
            let (Some(ranges), Some(known)) = (self.ranges.get(key), self.known.get(key)) else {
                continue;
            };
            if !wanted(known) {
                continue;
            }
            let part: String = ranges
                .iter()
                .filter_map(|range| known.text.get(range.clone()))
                .collect();
            if !all.is_empty() {
                let spaced = all.ends_with(char::is_whitespace);
                match known.beside {
                    true if spaced => {}
                    true => all.push(' '),
                    false => all.push('\n'),
                }
            }
            all.push_str(&part);
        }
        (!all.is_empty()).then_some(all)
    }
}

/// The text under `position`, or the one before it, for a drag between texts.
fn text_near(texts: &[SelectableText], position: Point<Pixels>) -> Option<&SelectableText> {
    texts
        .iter()
        .rev()
        .find(|text| text.bounds.contains(&position))
        .or_else(|| {
            // On its line, the closest one.
            texts
                .iter()
                .filter(|text| (text.bounds.top()..text.bounds.bottom()).contains(&position.y))
                .min_by(|a, b| {
                    let distance = |text: &SelectableText| {
                        (text.bounds.left() - position.x)
                            .max(position.x - text.bounds.right())
                            .max(px(0.))
                    };
                    f32::from(distance(a)).total_cmp(&f32::from(distance(b)))
                })
        })
        .or_else(|| {
            texts
                .iter()
                .filter(|text| text.bounds.bottom() <= position.y)
                .max_by(|a, b| {
                    f32::from(a.bounds.bottom()).total_cmp(&f32::from(b.bounds.bottom()))
                })
        })
        .or_else(|| {
            texts
                .iter()
                .min_by(|a, b| f32::from(a.bounds.top()).total_cmp(&f32::from(b.bounds.top())))
        })
}

impl Window {
    /// Sets the color behind selected text.
    pub fn set_text_selection_color(&mut self, color: impl palette::IntoColor<Hsla>) {
        self.text_selection_color = Some(color.into_color());
    }

    /// The text that's selected, as copying takes it.
    pub fn selected_text(&self) -> Option<String> {
        self.text_selection.text(|known| known.copyable)
    }

    /// Lets go of the selected text.
    pub fn clear_text_selection(&mut self) {
        if self.text_selection.is_in_use() {
            self.text_selection = TextSelection::default();
            self.refresh();
        }
    }

    /// Paints `text`'s share of the selection, and takes it in for the next one.
    pub(crate) fn paint_selectable_text(
        &mut self,
        hitbox: &Hitbox,
        text: SharedString,
        layout: Arc<LineLayout>,
        origin: Point<Pixels>,
        line_height: Pixels,
        inline: bool,
    ) {
        let key = self.next_selectable_key();
        let style = self.text_style();
        self.set_cursor_style(crate::CursorStyle::IBeam, hitbox);
        let selectable = SelectableText {
            key,
            bounds: hitbox.bounds,
            hitbox: hitbox.clone(),
            text,
            layout,
            origin,
            line_height,
            copyable: style.selection_copyable,
            middle_click: style.selection_middle_click,
            style: style.selection_style,
            inline,
        };
        let len = selectable.text.len();
        let ranges: Vec<Range<usize>> = self
            .text_selection
            .ranges_in(key)
            .into_iter()
            .map(|range| range.start.min(len)..range.end.min(len))
            .collect();
        let color = self
            .text_selection_color
            .unwrap_or_else(|| crate::hsla(0.604, 0.91, 0.6, 0.5));
        for (_, bounds) in selectable.geometry(&ranges).into_iter().flatten() {
            self.paint_quad(PaintQuad::new(bounds + origin).background(color));
        }
        self.next_frame.selectable_texts.push(selectable);
    }

    /// Names a text by the ids around it and its place among the others with those.
    fn next_selectable_key(&mut self) -> u64 {
        let around = crate::window::layout_hash(&&self.element_id_stack[..]);
        let count = self.next_frame.selectable_counts.entry(around).or_default();
        *count += 1;
        crate::window::layout_hash(&(around, *count))
    }

    /// A selection being dragged keeps its release from being a click.
    pub(crate) fn text_selection_takes_release(&self, event: &dyn Any) -> bool {
        self.text_selection.dragging
            && event
                .downcast_ref::<MouseUpEvent>()
                .is_some_and(|event| event.button == MouseButton::Left)
    }

    pub(crate) fn handle_text_selection(&mut self, event: &dyn Any, cx: &mut App) {
        if let Some(event) = event.downcast_ref::<MouseDownEvent>() {
            if event.button == MouseButton::Left && cx.propagate_event {
                self.press_text(event);
            }
        } else if let Some(event) = event.downcast_ref::<MouseMoveEvent>() {
            if event.pressed_button == Some(MouseButton::Left) {
                self.drag_text(event.position, cx);
            } else if self.text_selection.dragging || self.text_selection.pressed.is_some() {
                // Let go where this window couldn't see it.
                self.release_text(cx);
            }
        } else if let Some(event) = event.downcast_ref::<MouseUpEvent>()
            && event.button == MouseButton::Left
        {
            self.release_text(cx);
        } else if let Some(event) = event.downcast_ref::<LongPressEvent>() {
            self.hold_text(event, cx);
        }
    }

    /// A finger held on a word selects it, and going on from there takes in more words: what a
    /// double click does with the button kept down.
    fn hold_text(&mut self, event: &LongPressEvent, cx: &mut App) {
        match event.phase {
            TouchPhase::Started => {
                if !cx.propagate_event || self.default_prevented() {
                    return;
                }
                self.press_text(&MouseDownEvent {
                    button: MouseButton::Left,
                    position: event.start_position,
                    click_count: 2,
                    ..Default::default()
                });
                if self.text_selection.dragging {
                    // It's ours: not a scroll, nor a tap when it ends.
                    self.prevent_default();
                    self.text_selection.held = true;
                }
            }
            TouchPhase::Moved if self.text_selection.held => self.drag_text(event.position, cx),
            TouchPhase::Ended | TouchPhase::Cancelled if self.text_selection.held => {
                self.text_selection.held = false;
                self.release_text(cx);
            }
            _ => {}
        }
    }

    fn press_text(&mut self, event: &MouseDownEvent) {
        let had = self.text_selection.anchor.is_some();
        let pressed = self
            .rendered_frame
            .selectable_texts
            .iter()
            .rev()
            .find(|text| text.bounds.contains(&event.position) && text.hitbox.is_hovered(self))
            .cloned();
        let extends = event.modifiers.shift && had;
        if !extends {
            self.text_selection = TextSelection::default();
        }
        if let Some(text) = pressed {
            let index = text.index_at(event.position);
            let selection = &mut self.text_selection;
            if !extends {
                selection.style = text.style;
                selection.anchor_at = event.position - text.origin;
            }
            selection.focus_at = event.position - text.origin;
            if extends {
                selection.focus = Some((text.key, index));
                selection.dragging = true;
            } else {
                let kind = match event.click_count {
                    0 | 1 => None,
                    2 => Some(TextSelectionKind::Word),
                    _ => Some(TextSelectionKind::HardLine),
                };
                match kind {
                    None => selection.pressed = Some(((text.key, index), event.position)),
                    Some(kind) => {
                        let unit = text.unit_at(event.position, kind);
                        selection.anchor = Some((text.key, unit.start));
                        selection.focus = Some((text.key, unit.end));
                        selection.unit = Some((kind, text.key, unit));
                        selection.dragging = true;
                    }
                }
            }
            self.text_selection
                .see(&self.rendered_frame.selectable_texts);
        }
        if had || self.text_selection.anchor.is_some() {
            self.refresh();
        }
    }

    fn drag_text(&mut self, position: Point<Pixels>, cx: &mut App) {
        if cx.has_active_drag() {
            // Something itself is being dragged.
            self.text_selection.pressed = None;
            return;
        }
        if let Some((end, from)) = self.text_selection.pressed {
            let moved = position - from;
            if f32::from(moved.x).hypot(f32::from(moved.y)) < DRAG_START {
                return;
            }
            self.text_selection.pressed = None;
            self.text_selection.anchor = Some(end);
            self.text_selection.dragging = true;
        }
        if !self.text_selection.dragging {
            return;
        }
        let Some(text) = text_near(&self.rendered_frame.selectable_texts, position) else {
            return;
        };
        let (mut anchor, mut focus) = (
            self.text_selection.anchor,
            Some((text.key, text.index_at(position))),
        );
        if let Some((kind, key, unit)) = &self.text_selection.unit {
            let here = text.unit_at(position, *kind);
            let rank = |key: u64| {
                self.text_selection
                    .order
                    .iter()
                    .position(|known| *known == key)
            };
            let backward = if text.key == *key {
                here.start < unit.start
            } else {
                rank(text.key) < rank(*key)
            };
            if backward {
                anchor = Some((*key, unit.end));
                focus = Some((text.key, here.start));
            } else {
                anchor = Some((*key, unit.start));
                let end = if text.key == *key {
                    here.end.max(unit.end)
                } else {
                    here.end
                };
                focus = Some((text.key, end));
            }
        }
        let focus_at = position - text.origin;
        let moved = self.text_selection.style == SelectionStyle::Visual
            && self.text_selection.focus_at != focus_at;
        self.text_selection.focus_at = focus_at;
        if moved || (self.text_selection.anchor, self.text_selection.focus) != (anchor, focus) {
            self.text_selection.anchor = anchor;
            self.text_selection.focus = focus;
            self.text_selection
                .see(&self.rendered_frame.selectable_texts);
            self.refresh();
        }
    }

    fn release_text(&mut self, cx: &mut App) {
        self.text_selection.pressed = None;
        if !std::mem::take(&mut self.text_selection.dragging) {
            return;
        }
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if let Some(text) = self.text_selection.text(|known| known.middle_click) {
            cx.write_to_primary(ClipboardItem::new_string(text));
        }
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        let _ = cx;
    }

    /// Copies the selection for a key that nobody handled. Whether there was one to copy.
    pub(crate) fn copy_text_selection(&self, cx: &App) -> bool {
        let Some(text) = self.selected_text() else {
            return false;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        true
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        self as gpui, Context, Modifiers, MouseButton, Pixels, Point, Render, TestAppContext,
        VisualTestContext, Window, div, point, prelude::*, px,
    };

    #[derive(Default)]
    struct Texts {
        copyable: Option<bool>,
        middle_click: Option<bool>,
        covered: bool,
        visual: bool,
        hidden: usize,
        clicks: usize,
    }

    impl Render for Texts {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
            let row = |id: usize, text: &'static str| div().id(id).flex().h(px(40.)).child(text);
            let rows = [
                row(0, "first line"),
                row(1, "second line").on_click(cx.listener(|this, _, _, _| this.clicks += 1)),
                row(2, "not this one").text_selectable(false),
                row(3, "last line").text_selectable(None),
            ];
            div()
                .relative()
                .size_full()
                .text_selectable(true)
                .selection_copyable(self.copyable)
                .selection_middle_click(self.middle_click)
                .when(self.visual, |this| {
                    this.selection_style(gpui::SelectionStyle::Visual)
                })
                .children(rows.into_iter().skip(self.hidden))
                .child(div().id("paragraph").h(px(40.)).child("a paragraph"))
                .child(div().h(px(40.)).text_selectable(false).child("outside"))
                .when(self.covered, |this| {
                    this.child(
                        div()
                            .id("cover")
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full()
                            .occlude(),
                    )
                })
        }
    }

    fn texts(
        cx: &mut TestAppContext,
        texts: Texts,
    ) -> (gpui::Entity<Texts>, &mut VisualTestContext) {
        let (view, cx) = cx.add_window_view(move |_, _| texts);
        cx.run_until_parked();
        (view, cx)
    }

    fn at(x: f32, row: usize) -> Point<Pixels> {
        point(px(x), px(row as f32 * 40. + 8.))
    }

    fn drag(cx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) {
        cx.simulate_mouse_move(from, None, Modifiers::default());
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    }

    fn selected(cx: &mut VisualTestContext) -> Option<String> {
        cx.update(|window, _| window.selected_text())
    }

    const FAR: f32 = 700.;

    #[gpui::test]
    fn dragging_selects_and_ctrl_c_copies(cx: &mut TestAppContext) {
        let (_, cx) = texts(cx, Texts::default());
        drag(cx, at(0., 0), at(FAR, 0));
        assert_eq!(selected(cx).unwrap(), "first line");
        cx.simulate_keystrokes("ctrl-c");
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().unwrap(),
            "first line"
        );
    }

    #[gpui::test]
    fn a_drag_runs_across_texts_and_skips_those_turned_off(cx: &mut TestAppContext) {
        let (_, cx) = texts(cx, Texts::default());
        drag(cx, at(0., 0), at(FAR, 3));
        assert_eq!(selected(cx).unwrap(), "first line\nsecond line\nlast line");
        // Upward is the same.
        drag(cx, at(20., 3), at(0., 0));
        let upward = selected(cx).unwrap();
        assert!(
            upward.starts_with("first line\nsecond line\nla"),
            "{upward}"
        );
    }

    #[gpui::test]
    fn paragraphs_are_selectable(cx: &mut TestAppContext) {
        let (_, cx) = texts(cx, Texts::default());
        drag(cx, at(0., 4), at(FAR, 4));
        assert_eq!(selected(cx).unwrap(), "a paragraph");
    }

    #[gpui::test]
    fn text_is_not_selectable_unless_turned_on(cx: &mut TestAppContext) {
        let (_, cx) = texts(cx, Texts::default());
        drag(cx, at(0., 5), at(60., 5));
        assert_eq!(selected(cx), None);
        drag(cx, at(0., 2), at(60., 2));
        assert_eq!(selected(cx), None);
    }

    #[gpui::test]
    fn a_click_selects_nothing_and_still_clicks(cx: &mut TestAppContext) {
        let (view, cx) = texts(cx, Texts::default());
        drag(cx, at(10., 1), at(11., 1));
        assert_eq!(selected(cx), None);
        assert_eq!(view.read_with(cx, |texts, _| texts.clicks), 1);
        // A drag is no click, and the next click lets go of what it selected.
        drag(cx, at(0., 1), at(60., 1));
        assert!(selected(cx).is_some());
        assert_eq!(view.read_with(cx, |texts, _| texts.clicks), 1);
        drag(cx, at(10., 5), at(10., 5));
        assert_eq!(selected(cx), None);
    }

    /// Presses `clicks` times at `from` and, still holding, moves to `to`.
    fn press_and_move(
        cx: &mut VisualTestContext,
        clicks: usize,
        from: Point<Pixels>,
        to: Point<Pixels>,
    ) {
        cx.simulate_mouse_move(from, None, Modifiers::default());
        cx.simulate_event(gpui::MouseDownEvent {
            position: from,
            button: MouseButton::Left,
            click_count: clicks,
            ..Default::default()
        });
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
        cx.simulate_event(gpui::MouseUpEvent {
            position: to,
            button: MouseButton::Left,
            click_count: clicks,
            ..Default::default()
        });
    }

    #[gpui::test]
    fn a_hand_that_shakes_keeps_the_whole_word_or_line(cx: &mut TestAppContext) {
        let (_, cx) = texts(cx, Texts::default());
        for clicks in [2, 3] {
            press_and_move(cx, clicks, at(10., 1), at(10., 1));
            let still = selected(cx).unwrap();
            for shake in [-3., -1., 1., 3.] {
                press_and_move(cx, clicks, at(10., 1), at(10. + shake, 1));
                assert_eq!(selected(cx).unwrap(), still, "{clicks} clicks, {shake} px");
            }
        }
    }

    #[gpui::test]
    fn by_what_is_seen_one_direction_comes_out_as_by_reading(cx: &mut TestAppContext) {
        let visual = Texts {
            visual: true,
            ..Default::default()
        };
        let (_, cx) = texts(cx, visual);
        drag(cx, at(0., 0), at(FAR, 3));
        assert_eq!(selected(cx).unwrap(), "first line\nsecond line\nlast line");
        drag(cx, at(20., 3), at(0., 0));
        let upward = selected(cx).unwrap();
        assert!(
            upward.starts_with("first line\nsecond line\nla"),
            "{upward}"
        );
        drag(cx, at(0., 4), at(FAR, 4));
        assert_eq!(selected(cx).unwrap(), "a paragraph");
    }

    #[gpui::test]
    fn by_what_is_seen_double_clicks_take_whole_words(cx: &mut TestAppContext) {
        let visual = Texts {
            visual: true,
            ..Default::default()
        };
        let (_, cx) = texts(cx, visual);
        press_and_move(cx, 2, at(10., 1), at(10., 1));
        assert_eq!(selected(cx).unwrap(), "second");
        press_and_move(cx, 2, at(10., 1), at(13., 1));
        assert_eq!(selected(cx).unwrap(), "second");
        press_and_move(cx, 2, at(10., 1), at(FAR, 1));
        assert_eq!(selected(cx).unwrap(), "second line");
        press_and_move(cx, 2, at(10., 1), at(10., 0));
        let upward = selected(cx).unwrap();
        assert!(upward.ends_with("line\nsecond"), "{upward}");
        press_and_move(cx, 3, at(10., 1), at(12., 1));
        assert_eq!(selected(cx).unwrap(), "second line");
    }

    #[gpui::test]
    fn what_covers_text_keeps_it_from_being_selected(cx: &mut TestAppContext) {
        let covered = Texts {
            covered: true,
            ..Default::default()
        };
        let (_, cx) = texts(cx, covered);
        drag(cx, at(0., 0), at(FAR, 0));
        assert_eq!(selected(cx), None);
    }

    #[gpui::test]
    fn copying_can_be_turned_off(cx: &mut TestAppContext) {
        let uncopyable = Texts {
            copyable: Some(false),
            ..Default::default()
        };
        let (_, cx) = texts(cx, uncopyable);
        drag(cx, at(0., 0), at(FAR, 0));
        cx.simulate_keystrokes("ctrl-c");
        assert!(cx.read_from_clipboard().is_none());
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    #[gpui::test]
    fn middle_click_gets_the_selection_unless_turned_off(cx: &mut TestAppContext) {
        let (view, cx) = texts(cx, Texts::default());
        drag(cx, at(0., 0), at(FAR, 0));
        let primary = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| cx.read_from_primary().and_then(|item| item.text()))
        };
        assert_eq!(primary(cx).unwrap(), "first line");
        view.update(cx, |texts, cx| {
            texts.middle_click = Some(false);
            cx.notify();
        });
        cx.run_until_parked();
        drag(cx, at(0., 1), at(FAR, 1));
        assert_eq!(primary(cx).unwrap(), "first line");
    }

    #[gpui::test]
    fn texts_that_scrolled_away_are_still_copied(cx: &mut TestAppContext) {
        let (view, cx) = texts(cx, Texts::default());
        drag(cx, at(0., 0), at(FAR, 3));
        view.update(cx, |texts, cx| {
            texts.hidden = 2;
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(selected(cx).unwrap(), "first line\nsecond line\nlast line");
    }
}
