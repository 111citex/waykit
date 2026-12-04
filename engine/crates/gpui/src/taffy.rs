use crate::{
    AbsoluteLength, App, Bounds, DefiniteLength, Display, Edges, GridTemplate, InlineContent,
    LayoutDirection, Length, Pixels, Point, Position, ResolvedDirection, SharedString, Size, Style,
    UnicodeBidi, VerticalAlign, Window, size,
    util::{
        ceil_to_device_pixel, round_half_toward_zero, round_stroke_to_device_pixel,
        round_to_device_pixel,
    },
};
use collections::{FxHashMap, FxHashSet};
use std::{cell::Cell, fmt::Debug, ops::Range, rc::Rc, sync::Arc};
use taffy::{
    TaffyTree, TraversePartialTree as _,
    geometry::{Point as TaffyPoint, Rect as TaffyRect, Size as TaffySize},
    prelude::{max_content, min_content},
    style::AvailableSpace as TaffyAvailableSpace,
    tree::NodeId,
};

#[cfg(feature = "stacker")]
type StackSafe<T> = stacksafe::StackSafe<T>;
#[cfg(not(feature = "stacker"))]
type StackSafe<T> = T;

type MeasureFn =
    dyn FnMut(Size<Option<Pixels>>, Size<AvailableSpace>, &mut Window, &mut App) -> Size<Pixels>;
type NodeMeasureFn = StackSafe<Box<MeasureFn>>;

struct NodeContext {
    measure: NodeMeasureFn,
    unicode_bidi: UnicodeBidi,
}

#[derive(Clone)]
pub(crate) struct LayoutDirectionHandle(Rc<Cell<ResolvedDirection>>);

impl LayoutDirectionHandle {
    fn new() -> Self {
        Self(Rc::new(Cell::new(ResolvedDirection::LeftToRight)))
    }

    pub(crate) fn get(&self) -> ResolvedDirection {
        self.0.get()
    }

    fn set(&self, direction: ResolvedDirection) {
        self.0.set(direction);
    }
}

/// What was recorded for nodes as they were asked for, by node.
#[derive(Default)]
struct NodeRecords {
    vertical_alignments: FxHashMap<LayoutId, VerticalAlign>,
    inline_content: FxHashMap<LayoutId, Arc<InlineContent>>,
    display_and_position: FxHashMap<LayoutId, (Display, Position)>,
    directions: FxHashMap<LayoutId, DirectionMetadata>,
}

struct DirectionMetadata {
    authored: LayoutDirection,
    unicode_bidi: UnicodeBidi,
    source_direction: Option<ResolvedDirection>,
    auto_direction_hint: Option<ResolvedDirection>,
    logical_children: Option<Vec<LayoutId>>,
    resolved: LayoutDirectionHandle,
}

/// Computes element layout with Taffy, a flexbox and grid engine, for one frame.
///
/// Window code creates one node per element with [`Self::request_layout`] or
/// [`Self::request_measured_layout`], then calls [`Self::compute_layout`] on the root and
/// [`Self::layout_bounds`] to read each node's position. Nodes are kept between frames for elements
/// that ask for layout again under the same key, so unchanged subtrees use Taffy's cache. A
/// [`LayoutId`] is still valid only in the frame that returned it.
pub struct TaffyLayoutEngine {
    taffy: TaffyTree<NodeContext>,
    absolute_layout_bounds: FxHashMap<LayoutId, Bounds<Pixels>>,
    /// Unrounded absolute border-box top-left per-node coordinate in device pixels.
    absolute_outer_origins: FxHashMap<LayoutId, Point<f32>>,
    computed_available_spaces: FxHashMap<LayoutId, Size<AvailableSpace>>,
    vertical_alignments: FxHashMap<LayoutId, VerticalAlign>,
    pub(crate) inline_content: FxHashMap<LayoutId, Arc<InlineContent>>,
    pub(crate) inline_fragments: FxHashMap<LayoutId, Arc<[Bounds<Pixels>]>>,
    display_and_position: FxHashMap<LayoutId, (Display, Position)>,
    directions: FxHashMap<LayoutId, DirectionMetadata>,
    layout_bounds_scratch_space: Vec<LayoutId>,
    /// Last frame's nodes, by the key their element asked for layout under.
    by_key: FxHashMap<u64, NodeId>,
    next_by_key: FxHashMap<u64, NodeId>,
    /// The key each node was asked for under.
    key_of: FxHashMap<NodeId, u64>,
    /// What last frame recorded for each node as it was asked for, for subtrees kept whole.
    last_frame: NodeRecords,
    /// Nodes kept whole with their subtree this frame that no element asked for yet. See
    /// [`Self::keep_subtree`].
    kept: FxHashSet<NodeId>,
    /// Kept measured nodes asked for again, whose new elements haven't measured anything yet.
    adopted_measured: Vec<NodeId>,
    /// Kept nodes asked for again this frame, in order.
    adopted: Vec<NodeId>,
    /// Counts nodes made, restyled or given new children. Asking for kept nodes again as they
    /// were leaves it as it was.
    pub(crate) changes: usize,
    /// Nodes requested this frame. Other nodes in `alive` are removed when it ends.
    used: FxHashSet<NodeId>,
    alive: Vec<NodeId>,
    /// Every question a measured node was asked since it was last laid out from scratch, in
    /// order, with its answers. Measuring also leaves text its lines to paint, so the order
    /// matters.
    last_asked: FxHashMap<NodeId, Vec<Asked>>,
    /// Kept measured nodes already asked again this frame.
    checked: FxHashSet<NodeId>,
    /// Nodes whose own style changed this frame. Leaves under them are laid out from scratch
    /// right away, since they'd likely be asked something new and need a second pass.
    restyled: FxHashSet<NodeId>,
    /// The styles of stretched roots, across frames.
    stretched: FxHashMap<NodeId, taffy::Style>,
    /// The space each root was last laid out in, across frames.
    root_spaces: FxHashMap<NodeId, Size<AvailableSpace>>,
    /// `GPUI_LAYOUT_CHECK=1`: compare every layout with one made from scratch.
    check: bool,
    /// `GPUI_LAYOUT_FRESH=1`: keep nothing between frames.
    fresh: bool,
    #[cfg(test)]
    pub(crate) nodes_kept: usize,
}

type Asked = (Size<Option<Pixels>>, Size<AvailableSpace>, Size<Pixels>);

const EXPECT_MESSAGE: &str = "we should avoid taffy layout errors by construction if possible";

impl TaffyLayoutEngine {
    /// Creates an engine with no nodes.
    pub fn new() -> Self {
        let mut taffy = TaffyTree::new();
        taffy.disable_rounding();
        TaffyLayoutEngine {
            taffy,
            absolute_layout_bounds: FxHashMap::default(),
            absolute_outer_origins: FxHashMap::default(),
            computed_available_spaces: FxHashMap::default(),
            vertical_alignments: FxHashMap::default(),
            inline_content: FxHashMap::default(),
            inline_fragments: FxHashMap::default(),
            display_and_position: FxHashMap::default(),
            directions: FxHashMap::default(),
            layout_bounds_scratch_space: Vec::new(),
            by_key: FxHashMap::default(),
            next_by_key: FxHashMap::default(),
            key_of: FxHashMap::default(),
            last_frame: NodeRecords::default(),
            kept: FxHashSet::default(),
            adopted_measured: Vec::new(),
            adopted: Vec::new(),
            changes: 0,
            used: FxHashSet::default(),
            alive: Vec::new(),
            last_asked: FxHashMap::default(),
            checked: FxHashSet::default(),
            restyled: FxHashSet::default(),
            stretched: FxHashMap::default(),
            root_spaces: FxHashMap::default(),
            check: std::env::var("GPUI_LAYOUT_CHECK").is_ok_and(|v| v == "1"),
            fresh: std::env::var("GPUI_LAYOUT_FRESH").is_ok_and(|v| v == "1"),
            #[cfg(test)]
            nodes_kept: 0,
        }
    }

    /// Ends the frame: removes nodes it didn't request and its cached results.
    ///
    /// Any [`LayoutId`] from before the call is invalid afterwards.
    pub fn clear(&mut self) {
        for node in std::mem::take(&mut self.alive) {
            if self.used.contains(&node) {
                continue;
            }
            // Detach surviving children first, or removing this node would clear the parent of
            // a child wherever it is now.
            for child in self.taffy.children(node).expect(EXPECT_MESSAGE) {
                if self.used.contains(&child) {
                    self.taffy.remove_child(node, child).expect(EXPECT_MESSAGE);
                }
            }
            self.taffy.remove(node).expect(EXPECT_MESSAGE);
            self.key_of.remove(&node);
            self.last_asked.remove(&node);
            self.root_spaces.remove(&node);
            self.stretched.remove(&node);
        }
        self.alive.extend(self.used.drain());
        self.by_key = std::mem::take(&mut self.next_by_key);
        self.checked.clear();
        self.restyled.clear();
        self.kept.clear();
        self.adopted.clear();
        self.adopted_measured.clear();
        self.absolute_layout_bounds.clear();
        self.absolute_outer_origins.clear();
        self.computed_available_spaces.clear();
        self.inline_fragments.clear();
        // Kept for subtrees kept whole next frame.
        self.last_frame.vertical_alignments = std::mem::take(&mut self.vertical_alignments);
        self.last_frame.inline_content = std::mem::take(&mut self.inline_content);
        self.last_frame.display_and_position = std::mem::take(&mut self.display_and_position);
        self.last_frame.directions = std::mem::take(&mut self.directions);
    }

    /// Keeps last frame's node `root` for this frame with everything under it, as it was, without
    /// any element asking for them. Returns whether it could: `root` must have been asked for
    /// last frame, and nothing under it asked for yet this frame.
    ///
    /// An element asking for a kept node later this frame, under the same key, gets it as it is.
    pub(crate) fn keep_subtree(&mut self, root: LayoutId) -> bool {
        if self.fresh {
            return false;
        }
        let root = root.0;
        // Kept whole already, with the subtree of a node around it, and not asked for since.
        if self.kept.contains(&root) {
            return true;
        }
        let Some(&key) = self.key_of.get(&root) else {
            return false;
        };
        if self.by_key.get(&key) != Some(&root) {
            return false;
        }
        let mut nodes = vec![root];
        let mut ix = 0;
        while ix < nodes.len() {
            let node = nodes[ix];
            if self.used.contains(&node)
                || self
                    .key_of
                    .get(&node)
                    .is_some_and(|key| self.next_by_key.contains_key(key))
            {
                return false;
            }
            let Ok(children) = self.taffy.children(node) else {
                return false;
            };
            nodes.extend(children);
            if let Some(logical) = self
                .last_frame
                .directions
                .get(&LayoutId(node))
                .and_then(|metadata| metadata.logical_children.as_ref())
            {
                nodes.extend(logical.iter().map(|child| child.0));
            }
            ix += 1;
        }
        for node in nodes {
            self.used.insert(node);
            if let Some(&key) = self.key_of.get(&node) {
                self.next_by_key.insert(key, node);
            }
            let id = LayoutId(node);
            let last = &mut self.last_frame;
            if let Some(align) = last.vertical_alignments.remove(&id) {
                self.vertical_alignments.insert(id, align);
            }
            if let Some(content) = last.inline_content.remove(&id) {
                self.inline_content.insert(id, content);
            }
            if let Some(display) = last.display_and_position.remove(&id) {
                self.display_and_position.insert(id, display);
            }
            if let Some(direction) = last.directions.remove(&id) {
                self.directions.insert(id, direction);
            }
            if self.taffy.get_node_context(node).is_some() {
                // Measures what it measured last frame: no need to ask it again.
                self.checked.insert(node);
            }
            self.kept.insert(node);
        }
        true
    }

    #[cfg(test)]
    pub(crate) fn set_fresh(&mut self, fresh: bool) {
        self.fresh = fresh;
    }

    /// Last frame's node for `key`, if it is the same kind and not taken yet this frame.
    fn reuse(&mut self, key: Option<u64>, measured: bool) -> Option<NodeId> {
        if self.fresh {
            return None;
        }
        let key = key?;
        let node = *self.by_key.get(&key)?;
        if self.kept.contains(&node) {
            if self.taffy.get_node_context(node).is_some() != measured {
                return None;
            }
            self.kept.remove(&node);
            self.adopted.push(node);
            if measured {
                // Its new element measures nothing until it's asked again.
                self.checked.remove(&node);
                self.adopted_measured.push(node);
            }
            return Some(node);
        }
        if self.used.contains(&node)
            || self.next_by_key.contains_key(&key)
            || self.taffy.get_node_context(node).is_some() != measured
        {
            return None;
        }
        self.used.insert(node);
        self.next_by_key.insert(key, node);
        #[cfg(test)]
        {
            self.nodes_kept += 1;
        }
        Some(node)
    }

    fn adopt(&mut self, key: Option<u64>, node: NodeId) {
        self.changes += 1;
        self.used.insert(node);
        if let Some(key) = key
            && let std::collections::hash_map::Entry::Vacant(entry) = self.next_by_key.entry(key)
        {
            entry.insert(node);
            self.key_of.insert(node, key);
        }
    }

    fn set_style_if_changed(&mut self, node: NodeId, mut style: taffy::Style) {
        let current = self.taffy.style(node).expect(EXPECT_MESSAGE);
        // `resolve_directions` owns this field, and sets it before every layout.
        style.direction = current.direction;
        if *current != style {
            self.changes += 1;
            self.restyled.insert(node);
            self.taffy.set_style(node, style).expect(EXPECT_MESSAGE);
        }
    }

    /// Adds a node styled by `style`, with `children` as its child nodes, and returns its id.
    ///
    /// `rem_size` and `scale_factor` resolve the style's lengths. Lengths in `rem` use
    /// `rem_size`; layout is snapped to device pixels using `scale_factor`.
    pub fn request_layout(
        &mut self,
        style: Style,
        rem_size: Pixels,
        scale_factor: f32,
        children: &[LayoutId],
        key: Option<u64>,
    ) -> LayoutId {
        let taffy_style = style.to_taffy(rem_size, scale_factor);
        let children = LayoutId::to_taffy_slice(children);

        let node = if let Some(node) = self.reuse(key, false) {
            self.set_style_if_changed(node, taffy_style);
            node
        } else {
            let node = self.taffy.new_leaf(taffy_style).expect(EXPECT_MESSAGE);
            self.adopt(key, node);
            node
        };
        // `set_children` rather than `new_with_children`, which would leave a kept child listed
        // under its old parent too.
        if self.taffy.children(node).expect(EXPECT_MESSAGE) != children {
            self.changes += 1;
            self.taffy
                .set_children(node, children)
                .expect(EXPECT_MESSAGE);
        }
        let node_id = node.into();

        self.record_style(node_id, &style);

        node_id
    }

    /// Adds a leaf node whose size comes from `measure`, and returns its id.
    ///
    /// Use it for content whose size depends on the space it gets, such as text. Taffy calls
    /// `measure` during [`Self::compute_layout`] with the known width and height, if any, and
    /// the available space along each axis. `measure` returns the content's size in logical
    /// pixels.
    pub fn request_measured_layout(
        &mut self,
        style: Style,
        rem_size: Pixels,
        scale_factor: f32,
        measure: impl FnMut(
            Size<Option<Pixels>>,
            Size<AvailableSpace>,
            &mut Window,
            &mut App,
        ) -> Size<Pixels>
        + 'static,
        key: Option<u64>,
    ) -> LayoutId {
        let taffy_style = style.to_taffy(rem_size, scale_factor);
        let measure = Box::new(measure) as Box<MeasureFn>;
        #[cfg(feature = "stacker")]
        let measure = StackSafe::new(measure);

        let unicode_bidi = style.effective_unicode_bidi();
        let node = if let Some(node) = self.reuse(key, true) {
            self.set_style_if_changed(node, taffy_style);
            let context = self
                .taffy
                .get_node_context_mut(node)
                .expect("reuse checked that the node is measured");
            // Not marked dirty: asking it again before layout finds out whether it changed.
            context.measure = measure;
            let bidi_changed = context.unicode_bidi != unicode_bidi;
            context.unicode_bidi = unicode_bidi;
            if bidi_changed {
                self.changes += 1;
                self.taffy.mark_dirty(node).expect(EXPECT_MESSAGE);
            }
            node
        } else {
            let node = self
                .taffy
                .new_leaf_with_context(
                    taffy_style,
                    NodeContext {
                        measure,
                        unicode_bidi,
                    },
                )
                .expect(EXPECT_MESSAGE);
            self.adopt(key, node);
            node
        };
        let node_id = node.into();
        self.record_style(node_id, &style);

        node_id
    }

    fn record_style(&mut self, node_id: LayoutId, style: &Style) {
        if style.vertical_align != VerticalAlign::Baseline {
            self.vertical_alignments
                .insert(node_id, style.vertical_align);
        }

        self.display_and_position
            .insert(node_id, (style.display, style.position));
        // A node kept whole was laid out already, and keeps the direction it resolved to.
        let resolved = self
            .directions
            .get(&node_id)
            .map(|metadata| metadata.resolved.clone())
            .unwrap_or_else(LayoutDirectionHandle::new);
        self.directions.insert(
            node_id,
            DirectionMetadata {
                authored: style.direction,
                unicode_bidi: style.effective_unicode_bidi(),
                source_direction: None,
                auto_direction_hint: None,
                logical_children: None,
                resolved,
            },
        );
    }

    pub(crate) fn set_logical_children(&mut self, node_id: LayoutId, children: &[LayoutId]) {
        let actual_children = self.taffy.children(node_id.into()).expect(EXPECT_MESSAGE);
        let logical_children = (actual_children.as_slice() != LayoutId::to_taffy_slice(children))
            .then(|| children.to_vec());

        if let Some(metadata) = self.directions.get_mut(&node_id) {
            metadata.logical_children = logical_children;
        }
    }

    pub(crate) fn set_direction_text(&mut self, node_id: LayoutId, text: SharedString) {
        if let Some(metadata) = self.directions.get_mut(&node_id) {
            metadata.source_direction = ResolvedDirection::from_first_strong(&text);
        }
    }

    pub(crate) fn set_auto_direction_hint(
        &mut self,
        node_id: LayoutId,
        direction: Option<ResolvedDirection>,
    ) {
        if let Some(metadata) = self.directions.get_mut(&node_id) {
            metadata.auto_direction_hint = direction;
        }
    }

    pub(crate) fn auto_direction_contribution(
        &self,
        node_id: LayoutId,
    ) -> Option<ResolvedDirection> {
        let metadata = self.directions.get(&node_id)?;

        (metadata.authored == LayoutDirection::Inherit)
            .then(|| self.auto_direction(node_id))
            .flatten()
    }

    pub(crate) fn direction_handle(&self, node_id: LayoutId) -> LayoutDirectionHandle {
        self.directions[&node_id].resolved.clone()
    }

    pub(crate) fn directionality(&self, node_id: LayoutId) -> (ResolvedDirection, UnicodeBidi) {
        let metadata = &self.directions[&node_id];

        (metadata.resolved.get(), metadata.unicode_bidi)
    }

    fn auto_direction(&self, node_id: LayoutId) -> Option<ResolvedDirection> {
        let metadata = self.directions.get(&node_id)?;

        if let Some(direction) = metadata.source_direction.or(metadata.auto_direction_hint) {
            return Some(direction);
        }

        if let Some(children) = &metadata.logical_children {
            return children
                .iter()
                .find_map(|child| self.auto_direction_contribution(*child));
        }

        self.taffy
            .children(node_id.into())
            .expect(EXPECT_MESSAGE)
            .into_iter()
            .find_map(|child| self.auto_direction_contribution(child.into()))
    }

    fn resolve_directions(
        &mut self,
        root_id: LayoutId,
        inherited: ResolvedDirection,
    ) -> Vec<LayoutId> {
        let mut visited = FxHashSet::default();
        let mut changed = Vec::new();
        self.resolve_direction_subtree(root_id, inherited, &mut visited, &mut changed);
        changed
    }

    fn resolve_direction_subtree(
        &mut self,
        node_id: LayoutId,
        inherited: ResolvedDirection,
        visited: &mut FxHashSet<LayoutId>,
        changed: &mut Vec<LayoutId>,
    ) {
        if !visited.insert(node_id) {
            return;
        }

        let Some(metadata) = self.directions.get(&node_id) else {
            return;
        };
        let resolved = match metadata.authored {
            LayoutDirection::Inherit => inherited,
            LayoutDirection::LeftToRight => ResolvedDirection::LeftToRight,
            LayoutDirection::RightToLeft => ResolvedDirection::RightToLeft,
            LayoutDirection::Auto => self
                .auto_direction(node_id)
                .unwrap_or(ResolvedDirection::LeftToRight),
        };
        let actual_children = self.taffy.children(node_id.into()).expect(EXPECT_MESSAGE);
        let logical_children = metadata.logical_children.clone().unwrap_or_default();
        if metadata.resolved.get() != resolved {
            changed.push(node_id);
        }
        metadata.resolved.set(resolved);

        let taffy_direction = match resolved {
            ResolvedDirection::LeftToRight => taffy::style::Direction::Ltr,
            ResolvedDirection::RightToLeft => taffy::style::Direction::Rtl,
        };
        if self
            .taffy
            .style(node_id.into())
            .expect(EXPECT_MESSAGE)
            .direction
            != taffy_direction
        {
            let mut style = self
                .taffy
                .style(node_id.into())
                .expect(EXPECT_MESSAGE)
                .clone();
            style.direction = taffy_direction;
            self.taffy
                .set_style(node_id.into(), style)
                .expect(EXPECT_MESSAGE);
        }

        for child_id in actual_children
            .into_iter()
            .map(LayoutId::from)
            .chain(logical_children)
        {
            self.resolve_direction_subtree(child_id, resolved, visited, changed);
        }
    }

    pub(crate) fn vertical_align(&self, node_id: LayoutId) -> VerticalAlign {
        self.vertical_alignments
            .get(&node_id)
            .copied()
            .unwrap_or_default()
    }

    pub(crate) fn display_and_position(&self, node_id: LayoutId) -> (Display, Position) {
        self.display_and_position[&node_id]
    }

    /// Places a detached inline box, invalidating cached positions of its descendants.
    pub(crate) fn place_inline(&mut self, node_id: LayoutId, bounds: Bounds<Pixels>, scale: f32) {
        self.clear_cached_bounds(node_id);

        self.absolute_layout_bounds.insert(node_id, bounds);
        self.absolute_outer_origins.insert(
            node_id,
            bounds.origin.map(|position| f32::from(position) * scale),
        );
    }

    /// Treats any `auto` dimension of the given node's style as filling `size`.
    ///
    /// This is applied to window roots before layout so they behave like the
    /// root element on the web, which stretches to fill the initial containing
    /// block (the viewport) unless given an explicit size. Explicitly styled
    /// dimensions are preserved.
    pub fn stretch_auto_size_to_fill(
        &mut self,
        id: LayoutId,
        size: Size<Pixels>,
        scale_factor: f32,
    ) {
        let style = self.taffy.style(id.0).expect(EXPECT_MESSAGE);
        let stretch_width = style.size.width.is_auto();
        let stretch_height = style.size.height.is_auto();
        if !stretch_width && !stretch_height {
            return;
        }
        let before = style.clone();
        let mut style = before.clone();
        if stretch_width {
            style.size.width =
                taffy::style::Dimension::length(round_to_device_pixel(size.width.0, scale_factor));
        }
        if stretch_height {
            style.size.height =
                taffy::style::Dimension::length(round_to_device_pixel(size.height.0, scale_factor));
        }
        // It was set to `auto` and stretched again: not a change if it ends up the same.
        if self.stretched.get(&id.0) == Some(&style) {
            self.restyled.remove(&id.0);
        } else {
            self.stretched.insert(id.0, style.clone());
        }
        if style != before {
            self.taffy.set_style(id.0, style).expect(EXPECT_MESSAGE);
        }
    }

    // Used to understand performance
    #[allow(dead_code)]
    fn count_all_children(&self, parent: LayoutId) -> anyhow::Result<u32> {
        let mut count = 0;

        for child in self.taffy.children(parent.0)? {
            // Count this child.
            count += 1;

            // Count all of this child's children.
            count += self.count_all_children(LayoutId(child))?
        }

        Ok(count)
    }

    // Used to understand performance
    #[allow(dead_code)]
    fn max_depth(&self, depth: u32, parent: LayoutId) -> anyhow::Result<u32> {
        println!(
            "{parent:?} at depth {depth} has {} children",
            self.taffy.child_count(parent.0)
        );

        let mut max_child_depth = 0;

        for child in self.taffy.children(parent.0)? {
            max_child_depth = std::cmp::max(max_child_depth, self.max_depth(0, LayoutId(child))?);
        }

        Ok(depth + 1 + max_child_depth)
    }

    // Used to understand performance
    #[allow(dead_code)]
    fn get_edges(&self, parent: LayoutId) -> anyhow::Result<Vec<(LayoutId, LayoutId)>> {
        let mut edges = Vec::new();

        for child in self.taffy.children(parent.0)? {
            edges.push((parent, LayoutId(child)));

            edges.extend(self.get_edges(LayoutId(child))?);
        }

        Ok(edges)
    }

    /// Lays out the subtree under `id` for the given available space.
    ///
    /// Call it on the root node with the space the window offers. It calls each measured node's
    /// `measure` closure as needed. Read the results with [`Self::layout_bounds`] afterwards.
    /// Calling it again with a different available space recomputes the subtree.
    #[cfg_attr(feature = "stacker", stacksafe::stacksafe)]
    pub fn compute_layout(
        &mut self,
        id: LayoutId,
        available_space: Size<AvailableSpace>,
        inherited_direction: ResolvedDirection,
        window: &mut Window,
        cx: &mut App,
    ) {
        // Leaving this here until we have a better instrumentation approach.
        // println!("Laying out {} children", self.count_all_children(id)?);
        // println!("Max layout depth: {}", self.max_depth(0, id)?);

        // Output the edges (branches) of the tree in Mermaid format for visualization.
        // println!("Edges:");
        // for (a, b) in self.get_edges(id)? {
        //     println!("N{} --> N{}", u64::from(a), u64::from(b));
        // }
        //

        let changed_ids = self.resolve_directions(id, inherited_direction);

        for changed_id in changed_ids {
            if changed_id == id {
                continue;
            }

            let Some(available_space) = self.computed_available_spaces.get(&changed_id).copied()
            else {
                continue;
            };

            self.clear_cached_bounds(changed_id);
            self.compute_resolved_layout(changed_id, available_space, window, cx);
        }

        let previous_space = self.computed_available_spaces.insert(id, available_space);

        if previous_space.is_some() {
            self.clear_cached_bounds(id);
        }

        self.compute_resolved_layout(id, available_space, window, cx);
    }

    fn clear_cached_bounds(&mut self, id: LayoutId) {
        let stack = &mut self.layout_bounds_scratch_space;
        stack.push(id);
        while let Some(id) = stack.pop() {
            self.absolute_layout_bounds.remove(&id);
            self.absolute_outer_origins.remove(&id);
            stack.extend(
                self.taffy
                    .children(id.into())
                    .expect(EXPECT_MESSAGE)
                    .into_iter()
                    .map(LayoutId::from),
            );
        }
    }

    fn compute_resolved_layout(
        &mut self,
        id: LayoutId,
        available_space: Size<AvailableSpace>,
        window: &mut Window,
        cx: &mut App,
    ) {
        // A root that was a child last frame must not be positioned from its old parent.
        if let Some(parent) = self.taffy.parent(id.0)
            && !self.used.contains(&parent)
        {
            self.taffy.remove_child(parent, id.0).expect(EXPECT_MESSAGE);
        }

        let scale_factor = window.scale_factor();
        let nodes = self.subtree(id.0);
        let space_changed = self.root_spaces.insert(id.0, available_space) != Some(available_space);
        let mut under_restyled = FxHashSet::default();
        if space_changed {
            under_restyled.insert(id.0);
        }
        if !under_restyled.is_empty() || !self.restyled.is_empty() {
            // Parents come before their children in `nodes`.
            for &node in &nodes {
                if !self.restyled.contains(&node) && !under_restyled.contains(&node) {
                    continue;
                }
                for child in self.taffy.children(node).expect(EXPECT_MESSAGE) {
                    // What's in a child of fixed width is likely asked the same as before.
                    let width = self.taffy.style(child).expect(EXPECT_MESSAGE).size.width;
                    if width.into_option().is_none() {
                        under_restyled.insert(child);
                    }
                }
            }
        }
        let mut dirty = FxHashSet::default();
        for &node in &nodes {
            if self.taffy.get_node_context(node).is_none() {
                continue;
            }
            let unchecked = self.checked.insert(node);
            let unchanged = !under_restyled.contains(&node)
                && !self.taffy.dirty(node).expect(EXPECT_MESSAGE)
                && (!unchecked || self.answers_match(node, window, cx));
            if !unchanged {
                self.taffy.mark_dirty(node).expect(EXPECT_MESSAGE);
                dirty.insert(node);
            }
        }

        // A kept node asked something new would be left with the lines of that question, not of
        // its final size. Lay such nodes out from scratch, so they're asked everything in order.
        loop {
            let asked = self.run_layout(id, available_space, scale_factor, window, cx);
            let mut again = false;
            for (node, calls) in asked {
                if dirty.insert(node) {
                    self.taffy.mark_dirty(node).expect(EXPECT_MESSAGE);
                    again = true;
                } else {
                    self.last_asked.insert(node, calls);
                }
            }
            if !again {
                break;
            }
            // Nodes laid out in this pass start over too, to record their questions once.
            for node in &dirty {
                self.taffy.mark_dirty(*node).expect(EXPECT_MESSAGE);
            }
        }

        if self.check {
            self.check_against_fresh(id, &nodes, available_space, scale_factor, window, cx);
        }
    }

    /// `root` and everything under it.
    fn subtree(&self, root: NodeId) -> Vec<NodeId> {
        let mut nodes = vec![root];
        let mut ix = 0;
        while ix < nodes.len() {
            for child in 0..self.taffy.child_count(nodes[ix]) {
                nodes.push(
                    self.taffy
                        .child_at_index(nodes[ix], child)
                        .expect(EXPECT_MESSAGE),
                );
            }
            ix += 1;
        }
        nodes
    }

    pub(crate) fn adopted_len(&self) -> usize {
        self.adopted.len()
    }

    /// Keeps again the kept nodes asked for again since `since`, as if they hadn't been, for
    /// other elements to ask for them.
    pub(crate) fn give_back_adopted(&mut self, since: usize) {
        for node in self.adopted.drain(since..) {
            self.kept.insert(node);
            if self.taffy.get_node_context(node).is_some() {
                self.checked.insert(node);
            }
        }
        self.adopted_measured
            .retain(|node| !self.kept.contains(node));
    }

    /// Asks the kept measured nodes asked for again everything they were asked when they were
    /// laid out, so their new elements measure what the old ones did. A node that answers
    /// otherwise counts as a change.
    pub(crate) fn settle_adopted(&mut self, window: &mut Window, cx: &mut App) {
        for node in std::mem::take(&mut self.adopted_measured) {
            // Never measured, as when its size comes from its style: nothing to ask again.
            if !self.last_asked.contains_key(&node) {
                continue;
            }
            if !self.answers_match(node, window, cx) {
                self.changes += 1;
            }
        }
    }

    /// Asks a kept node everything it was asked before, and whether it answers the same.
    fn answers_match(&mut self, node: NodeId, window: &mut Window, cx: &mut App) -> bool {
        let Some(calls) = self.last_asked.get(&node) else {
            return false;
        };
        let direction = self.taffy.style(node).expect(EXPECT_MESSAGE).direction;
        let Some(context) = self.taffy.get_node_context_mut(node) else {
            return false;
        };
        calls.iter().all(|(known, space, answer)| {
            measure_node(context, direction, *known, *space, window, cx) == *answer
        })
    }

    /// Compares kept layouts with ones made from scratch, for `GPUI_LAYOUT_CHECK=1`.
    fn check_against_fresh(
        &mut self,
        root: LayoutId,
        nodes: &[NodeId],
        available_space: Size<AvailableSpace>,
        scale_factor: f32,
        window: &mut Window,
        cx: &mut App,
    ) {
        let kept: Vec<taffy::Layout> = nodes
            .iter()
            .map(|node| *self.taffy.layout(*node).expect(EXPECT_MESSAGE))
            .collect();
        for node in nodes {
            self.taffy.mark_dirty(*node).expect(EXPECT_MESSAGE);
        }
        let asked = self.run_layout(root, available_space, scale_factor, window, cx);
        self.last_asked.extend(asked);

        let close = |a: f32, b: f32| (a - b).abs() < 0.01;
        let wrong = nodes
            .iter()
            .zip(&kept)
            .filter(|(node, kept)| {
                let fresh = self.taffy.layout(**node).expect(EXPECT_MESSAGE);
                !(close(fresh.location.x, kept.location.x)
                    && close(fresh.location.y, kept.location.y)
                    && close(fresh.size.width, kept.size.width)
                    && close(fresh.size.height, kept.size.height))
            })
            .count();
        if wrong > 0 {
            log::warn!(
                "layout check: {wrong} of {} nodes differ from a fresh layout",
                nodes.len()
            );
            #[cfg(test)]
            panic!("{wrong} nodes differ from a fresh layout");
        }
    }

    /// Runs Taffy on `id`, and returns what the measured nodes were asked.
    fn run_layout(
        &mut self,
        id: LayoutId,
        available_space: Size<AvailableSpace>,
        scale_factor: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> FxHashMap<NodeId, Vec<Asked>> {
        let mut asked: FxHashMap<NodeId, Vec<Asked>> = FxHashMap::default();

        let transform = |v: AvailableSpace| match v {
            AvailableSpace::Definite(pixels) => {
                AvailableSpace::Definite(Pixels(pixels.0 * scale_factor))
            }
            AvailableSpace::MinContent => AvailableSpace::MinContent,
            AvailableSpace::MaxContent => AvailableSpace::MaxContent,
        };
        let available_space = size(
            transform(available_space.width),
            transform(available_space.height),
        );

        self.taffy
            .compute_layout_with_measure(
                id.into(),
                available_space.into(),
                |known_dimensions, available_space, node_id, node_context, style| {
                    let Some(node_context) = node_context else {
                        return taffy::geometry::Size::default();
                    };

                    let known_dimensions = Size {
                        width: known_dimensions.width.map(|e| Pixels(e / scale_factor)),
                        height: known_dimensions.height.map(|e| Pixels(e / scale_factor)),
                    };

                    let available_space: Size<AvailableSpace> = available_space.into();
                    let untransform = |ev: AvailableSpace| match ev {
                        AvailableSpace::Definite(pixels) => {
                            AvailableSpace::Definite(Pixels(pixels.0 / scale_factor))
                        }
                        AvailableSpace::MinContent => AvailableSpace::MinContent,
                        AvailableSpace::MaxContent => AvailableSpace::MaxContent,
                    };
                    let available_space = size(
                        untransform(available_space.width),
                        untransform(available_space.height),
                    );

                    let measured_size = measure_node(
                        node_context,
                        style.direction,
                        known_dimensions,
                        available_space,
                        window,
                        cx,
                    );
                    asked.entry(node_id).or_default().push((
                        known_dimensions,
                        available_space,
                        measured_size,
                    ));

                    snap_measured_size_to_device_pixels(measured_size, scale_factor).into()
                },
            )
            .expect(EXPECT_MESSAGE);

        asked
    }

    // Pixel snapping
    //
    // Painting primitives at non-integer pixel coordinates produces blurry
    // output. Pixel snapping converts layout coordinates into integer
    // device-pixel coordinates so painted edges land exactly on physical
    // pixel boundaries.
    //
    // Non-integer coordinates can arise for several reasons, including:
    //   - flex distribution, percentages, centering, and text measurement
    //     can produce fractional element sizes and positions;
    //   - at fractional scale factors (for example 125% or 150%), integer
    //     logical-pixel values can map to non-integer device-pixel values.
    //
    // We pixel-snap by rounding in device-pixel space, after multiplying
    // by `scale_factor`, so that snapping targets physical pixels. Bounds
    // are divided by `scale_factor` before being returned to GPUI.
    //
    // Midpoints are rounded toward zero. This is a stylistic choice: a
    // 1-logical-pixel line at 150% scale should render as 1 dp rather than
    // 2 dp.
    //
    // Pixel snapping is done in two phases:
    //
    //  1. Pre-layout metric snapping. Before Taffy computes layout, all
    //     authored absolute lengths are rounded in `to_taffy`. This
    //     includes borders, padding, gaps, and explicit sizes.
    //     Custom-measured leaf nodes have their measured sizes rounded up
    //     to integer device-pixel lengths.
    //
    //  2. Post-layout edge snapping. After Taffy resolves the tree, layout
    //     relationships such as flex shares, grid tracks, percentages, and
    //     centering can produce new fractional edge positions. Boxes now
    //     have edges in absolute coordinates, and snapping must decide
    //     where those edges land on the device-pixel grid.
    //
    // Ideally, post-layout snapping would satisfy:
    //
    //  - Edge closure. Two raw layout edges at the same absolute position
    //    should snap to the same pixel column.
    //  - Translation stability. A component's internal geometry should not
    //    change when it moves to a new absolute position.
    //
    // These goals are in tension because rounding is not associative.
    // The simple local schemes make different tradeoffs:
    //
    //  - Absolute edge rounding gives each window coordinate one answer,
    //    so coincident edges always close globally. But a span's snapped
    //    length is `round(far) - round(near)`, which may change by 1 dp
    //    as its absolute origin moves.
    //
    //  - Parent-relative edge rounding rounds each child inside its
    //    parent's coordinate space. This guarantees translation stability,
    //    but a shared edge reached through different parents can
    //    accumulate different rounding, causing non-closure between
    //    cousins.
    //
    //  - Length rounding rounds each width, height, and thickness
    //    independently and then places boxes from those rounded lengths.
    //    Sizes stay stable under translation, but neighboring boxes derive
    //    their shared boundary from different sources, so closure is not
    //    guaranteed.
    //
    // We apply absolute edge rounding for each element's outer box in
    // post-layout rounding to preserve closure. Border and padding widths
    // are not touched by post-layout rounding; they keep their pre-layout
    // rounded value so that they remain stable under translation.
    //
    // This gives both closure and translation stability in the case that
    // all local metrics are integer device-pixel lengths. Pre-layout
    // rounding covers that in most cases. The exception is metrics
    // resolved by layout relationships, such as percentages. Outer box
    // edges will still close globally, and painted border widths are still
    // snapped independently, but the raw content-box origin can carry a
    // 1dp residual into descendants.

    /// Returns the node's bounds in logical pixels, relative to the window.
    ///
    /// Call [`Self::compute_layout`] first. The result is cached until the next layout and is
    /// returned in logical pixels after device-pixel snapping, so neighboring boxes meet exactly.
    pub fn layout_bounds(&mut self, id: LayoutId, scale_factor: f32) -> Bounds<Pixels> {
        if let Some(layout) = self.absolute_layout_bounds.get(&id).cloned() {
            return layout;
        }

        let layout = self.taffy.layout(id.into()).expect(EXPECT_MESSAGE);
        let layout_location = layout.location;
        let layout_size = layout.size;
        let parent = self.taffy.parent(id.0);

        let absolute_outer_origin = match parent {
            Some(parent_id) => {
                let parent_id = LayoutId::from(parent_id);
                self.layout_bounds(parent_id, scale_factor);
                let parent_origin = *self
                    .absolute_outer_origins
                    .get(&parent_id)
                    .expect("parent absolute outer origin should be cached");
                parent_origin + Point::from(layout_location)
            }
            None => Point::from(layout_location),
        };
        self.absolute_outer_origins
            .insert(id, absolute_outer_origin);

        let absolute_far = absolute_outer_origin + Point::from(Size::from(layout_size));
        let snapped_bounds = Bounds::from_corners(
            absolute_outer_origin.map(round_half_toward_zero),
            absolute_far.map(round_half_toward_zero),
        );

        let bounds = (snapped_bounds / scale_factor).map(Pixels);
        self.absolute_layout_bounds.insert(id, bounds);
        bounds
    }

    /// Returns bounds whose origin and size are snapped in the coordinate space of the parent.
    ///
    /// Text uses this placement so its offset within a containing element remains stable when the
    /// element moves across the device-pixel grid. Other layout boxes continue to use absolute edge
    /// snapping through [`Self::layout_bounds`] so coincident edges still close.
    pub(crate) fn parent_relative_layout_bounds(
        &mut self,
        node_id: LayoutId,
        scale_factor: f32,
    ) -> Bounds<Pixels> {
        if self.inline_fragments.contains_key(&node_id) {
            return self.layout_bounds(node_id, scale_factor);
        }

        let Some(parent_id) = self.taffy.parent(node_id.0).map(LayoutId::from) else {
            return self.layout_bounds(node_id, scale_factor);
        };
        let parent_bounds = self.layout_bounds(parent_id, scale_factor);
        let layout = self.taffy.layout(node_id.into()).expect(EXPECT_MESSAGE);
        let local_origin = Point::from(layout.location).map(round_half_toward_zero);
        let local_size = Size::from(layout.size).map(round_half_toward_zero);

        Bounds::new(
            parent_bounds.origin + (local_origin / scale_factor).map(Pixels),
            (local_size / scale_factor).map(Pixels),
        )
    }
}

/// An id for a node in the layout tree of the current frame.
///
/// [`Window::request_layout`](crate::Window::request_layout) returns one for each element. Pass
/// the ids of an element's children when you request its layout, and read a node's position
/// with the window's layout bounds methods. An id is valid only in the frame that created it.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
#[repr(transparent)]
pub struct LayoutId(NodeId);

impl LayoutId {
    fn to_taffy_slice(node_ids: &[Self]) -> &[taffy::NodeId] {
        // SAFETY: LayoutId is repr(transparent) to taffy::tree::NodeId.
        unsafe { std::mem::transmute::<&[LayoutId], &[taffy::NodeId]>(node_ids) }
    }
}

impl std::hash::Hash for LayoutId {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        u64::from(self.0).hash(state);
    }
}

impl From<NodeId> for LayoutId {
    fn from(node_id: NodeId) -> Self {
        Self(node_id)
    }
}

impl From<LayoutId> for NodeId {
    fn from(layout_id: LayoutId) -> NodeId {
        layout_id.0
    }
}

/// Measures a node with its own text direction set on the window.
fn measure_node(
    context: &mut NodeContext,
    direction: taffy::style::Direction,
    known_dimensions: Size<Option<Pixels>>,
    available_space: Size<AvailableSpace>,
    window: &mut Window,
    cx: &mut App,
) -> Size<Pixels> {
    let resolved_direction = match direction {
        taffy::style::Direction::Ltr => ResolvedDirection::LeftToRight,
        taffy::style::Direction::Rtl => ResolvedDirection::RightToLeft,
    };
    let previous_direction =
        std::mem::replace(&mut window.measurement_direction, resolved_direction);
    let previous_unicode_bidi =
        std::mem::replace(&mut window.measurement_unicode_bidi, context.unicode_bidi);
    let measured_size = (context.measure)(known_dimensions, available_space, window, cx);
    window.measurement_direction = previous_direction;
    window.measurement_unicode_bidi = previous_unicode_bidi;
    measured_size
}

fn snap_measured_size_to_device_pixels(size: Size<Pixels>, scale_factor: f32) -> Size<f32> {
    size.map(|d| ceil_to_device_pixel(d.0.max(0.0), scale_factor))
}

fn border_widths_to_taffy(
    widths: &Edges<AbsoluteLength>,
    rem_size: Pixels,
    scale_factor: f32,
) -> TaffyRect<taffy::style::LengthPercentage> {
    let snap = |w: &AbsoluteLength| {
        taffy::style::LengthPercentage::length(round_stroke_to_device_pixel(
            w.to_pixels(rem_size).0,
            scale_factor,
        ))
    };
    TaffyRect {
        top: snap(&widths.top),
        right: snap(&widths.right),
        bottom: snap(&widths.bottom),
        left: snap(&widths.left),
    }
}

// Converts padding, snapping each auto-sized axis as a proportional pair.
fn padding_to_taffy(
    padding: &Edges<DefiniteLength>,
    rem_size: Pixels,
    scale_factor: f32,
    proportional_horizontal: bool,
    proportional_vertical: bool,
) -> TaffyRect<taffy::style::LengthPercentage> {
    // Snaps the combined length, then divides it by the authored ratio.
    fn snap_absolute_pair(
        first: AbsoluteLength,
        second: AbsoluteLength,
        rem_size: Pixels,
        scale_factor: f32,
    ) -> (f32, f32) {
        let first = first.to_pixels(rem_size).0;
        let second = second.to_pixels(rem_size).0;
        let total = first + second;

        if first < 0.0 || second < 0.0 || total == 0.0 {
            return (
                round_to_device_pixel(first, scale_factor),
                round_to_device_pixel(second, scale_factor),
            );
        }

        let snapped_total = round_to_device_pixel(total, scale_factor);
        let snapped_first = snapped_total * (first / total);

        (snapped_first, snapped_total - snapped_first)
    }

    // Keeps normal per-edge conversion for explicit axes and percentage padding.
    fn convert_pair(
        first: &DefiniteLength,
        second: &DefiniteLength,
        rem_size: Pixels,
        scale_factor: f32,
        proportional: bool,
    ) -> (
        taffy::style::LengthPercentage,
        taffy::style::LengthPercentage,
    ) {
        if proportional
            && let (DefiniteLength::Absolute(first), DefiniteLength::Absolute(second)) =
                (*first, *second)
        {
            let (first, second) = snap_absolute_pair(first, second, rem_size, scale_factor);

            (
                taffy::style::LengthPercentage::length(first),
                taffy::style::LengthPercentage::length(second),
            )
        } else {
            (
                first.to_taffy(rem_size, scale_factor),
                second.to_taffy(rem_size, scale_factor),
            )
        }
    }

    let (left, right) = convert_pair(
        &padding.left,
        &padding.right,
        rem_size,
        scale_factor,
        proportional_horizontal,
    );
    let (top, bottom) = convert_pair(
        &padding.top,
        &padding.bottom,
        rem_size,
        scale_factor,
        proportional_vertical,
    );

    TaffyRect {
        top,
        right,
        bottom,
        left,
    }
}

trait ToTaffy<Output> {
    fn to_taffy(&self, rem_size: Pixels, scale_factor: f32) -> Output;
}

impl ToTaffy<taffy::style::Style> for Style {
    fn to_taffy(&self, rem_size: Pixels, scale_factor: f32) -> taffy::style::Style {
        use taffy::style_helpers::{fr, length, minmax, repeat};

        fn to_grid_line(
            placement: &Range<crate::GridPlacement>,
        ) -> taffy::Line<taffy::GridPlacement> {
            taffy::Line {
                start: placement.start.into(),
                end: placement.end.into(),
            }
        }

        fn to_grid_repeat<T: taffy::style::CheapCloneStr>(
            unit: &Option<GridTemplate>,
        ) -> Vec<taffy::GridTemplateComponent<T>> {
            unit.map(|template| {
                match template.min_size {
                    // grid-template-*: repeat(<number>, minmax(0, 1fr));
                    crate::GridTemplateMinSize::Zero => {
                        vec![repeat(
                            template.repeat,
                            vec![minmax(length(0.0_f32), fr(1.0_f32))],
                        )]
                    }
                    // grid-template-*: repeat(<number>, minmax(min-content, 1fr));
                    crate::GridTemplateMinSize::MinContent => {
                        vec![repeat(
                            template.repeat,
                            vec![minmax(min_content(), fr(1.0_f32))],
                        )]
                    }
                    // grid-template-*: repeat(<number>, minmax(0, max-content))
                    crate::GridTemplateMinSize::MaxContent => {
                        vec![repeat(
                            template.repeat,
                            vec![minmax(length(0.0_f32), max_content())],
                        )]
                    }
                }
            })
            .unwrap_or_default()
        }

        taffy::style::Style {
            display: self.display.into(),
            direction: taffy::style::Direction::Ltr,
            overflow: self.overflow.into(),
            scrollbar_width: self.scrollbar_width.to_taffy(rem_size, scale_factor),
            position: self.position.into(),
            inset: self.inset.to_taffy(rem_size, scale_factor),
            size: self.size.to_taffy(rem_size, scale_factor),
            min_size: self.min_size.to_taffy(rem_size, scale_factor),
            max_size: self.max_size.to_taffy(rem_size, scale_factor),
            aspect_ratio: self.aspect_ratio,
            margin: self.margin.to_taffy(rem_size, scale_factor),
            padding: padding_to_taffy(
                &self.padding,
                rem_size,
                scale_factor,
                self.size.width == Length::Auto,
                self.size.height == Length::Auto,
            ),
            border: border_widths_to_taffy(&self.border_widths, rem_size, scale_factor),
            align_items: self.align_items.map(|x| x.into()),
            align_self: self.align_self.map(|x| x.into()),
            align_content: self.align_content.map(|x| x.into()),
            justify_content: self.justify_content.map(|x| x.into()),
            gap: self.gap.to_taffy(rem_size, scale_factor),
            flex_direction: self.flex_direction.into(),
            flex_wrap: self.flex_wrap.into(),
            flex_basis: self.flex_basis.to_taffy(rem_size, scale_factor),
            flex_grow: self.flex_grow,
            flex_shrink: self.flex_shrink,
            grid_template_rows: to_grid_repeat(&self.grid_rows),
            grid_template_columns: to_grid_repeat(&self.grid_cols),
            grid_row: self
                .grid_location
                .as_ref()
                .map(|location| to_grid_line(&location.row))
                .unwrap_or_default(),
            grid_column: self
                .grid_location
                .as_ref()
                .map(|location| to_grid_line(&location.column))
                .unwrap_or_default(),
            ..Default::default()
        }
    }
}

impl ToTaffy<f32> for AbsoluteLength {
    fn to_taffy(&self, rem_size: Pixels, scale_factor: f32) -> f32 {
        round_to_device_pixel(self.to_pixels(rem_size).0, scale_factor)
    }
}

impl ToTaffy<taffy::style::LengthPercentageAuto> for Length {
    fn to_taffy(
        &self,
        rem_size: Pixels,
        scale_factor: f32,
    ) -> taffy::prelude::LengthPercentageAuto {
        match self {
            Length::Definite(length) => length.to_taffy(rem_size, scale_factor),
            Length::Auto => taffy::prelude::LengthPercentageAuto::auto(),
        }
    }
}

impl ToTaffy<taffy::style::Dimension> for Length {
    fn to_taffy(&self, rem_size: Pixels, scale_factor: f32) -> taffy::prelude::Dimension {
        match self {
            Length::Definite(length) => length.to_taffy(rem_size, scale_factor),
            Length::Auto => taffy::prelude::Dimension::auto(),
        }
    }
}

impl ToTaffy<taffy::style::LengthPercentage> for DefiniteLength {
    fn to_taffy(&self, rem_size: Pixels, scale_factor: f32) -> taffy::style::LengthPercentage {
        match self {
            DefiniteLength::Absolute(length) => length.to_taffy(rem_size, scale_factor),
            DefiniteLength::Relative(relative) => {
                taffy::style::LengthPercentage::percent(relative.0)
            }
        }
    }
}

impl ToTaffy<taffy::style::LengthPercentageAuto> for DefiniteLength {
    fn to_taffy(&self, rem_size: Pixels, scale_factor: f32) -> taffy::style::LengthPercentageAuto {
        match self {
            DefiniteLength::Absolute(length) => length.to_taffy(rem_size, scale_factor),
            DefiniteLength::Relative(relative) => {
                taffy::style::LengthPercentageAuto::percent(relative.0)
            }
        }
    }
}

impl ToTaffy<taffy::style::Dimension> for DefiniteLength {
    fn to_taffy(&self, rem_size: Pixels, scale_factor: f32) -> taffy::style::Dimension {
        match self {
            DefiniteLength::Absolute(length) => length.to_taffy(rem_size, scale_factor),
            DefiniteLength::Relative(relative) => taffy::style::Dimension::percent(relative.0),
        }
    }
}

impl ToTaffy<taffy::style::LengthPercentage> for AbsoluteLength {
    fn to_taffy(&self, rem_size: Pixels, scale_factor: f32) -> taffy::style::LengthPercentage {
        taffy::style::LengthPercentage::length(self.to_taffy(rem_size, scale_factor))
    }
}

impl ToTaffy<taffy::style::LengthPercentageAuto> for AbsoluteLength {
    fn to_taffy(&self, rem_size: Pixels, scale_factor: f32) -> taffy::style::LengthPercentageAuto {
        taffy::style::LengthPercentageAuto::length(self.to_taffy(rem_size, scale_factor))
    }
}

impl ToTaffy<taffy::style::Dimension> for AbsoluteLength {
    fn to_taffy(&self, rem_size: Pixels, scale_factor: f32) -> taffy::style::Dimension {
        taffy::style::Dimension::length(self.to_taffy(rem_size, scale_factor))
    }
}

impl<T, T2> From<TaffyPoint<T>> for Point<T2>
where
    T: Into<T2>,
    T2: Clone + Debug + Default + PartialEq,
{
    fn from(point: TaffyPoint<T>) -> Point<T2> {
        Point {
            x: point.x.into(),
            y: point.y.into(),
        }
    }
}

impl<T, T2> From<Point<T>> for TaffyPoint<T2>
where
    T: Into<T2> + Clone + Debug + Default + PartialEq,
{
    fn from(val: Point<T>) -> Self {
        TaffyPoint {
            x: val.x.into(),
            y: val.y.into(),
        }
    }
}

impl<T, U> ToTaffy<TaffySize<U>> for Size<T>
where
    T: ToTaffy<U> + Clone + Debug + Default + PartialEq,
{
    fn to_taffy(&self, rem_size: Pixels, scale_factor: f32) -> TaffySize<U> {
        TaffySize {
            width: self.width.to_taffy(rem_size, scale_factor),
            height: self.height.to_taffy(rem_size, scale_factor),
        }
    }
}

impl<T, U> ToTaffy<TaffyRect<U>> for Edges<T>
where
    T: ToTaffy<U> + Clone + Debug + Default + PartialEq,
{
    fn to_taffy(&self, rem_size: Pixels, scale_factor: f32) -> TaffyRect<U> {
        TaffyRect {
            top: self.top.to_taffy(rem_size, scale_factor),
            right: self.right.to_taffy(rem_size, scale_factor),
            bottom: self.bottom.to_taffy(rem_size, scale_factor),
            left: self.left.to_taffy(rem_size, scale_factor),
        }
    }
}

impl<T, U> From<TaffySize<T>> for Size<U>
where
    T: Into<U>,
    U: Clone + Debug + Default + PartialEq,
{
    fn from(taffy_size: TaffySize<T>) -> Self {
        Size {
            width: taffy_size.width.into(),
            height: taffy_size.height.into(),
        }
    }
}

impl<T, U> From<Size<T>> for TaffySize<U>
where
    T: Into<U> + Clone + Debug + Default + PartialEq,
{
    fn from(size: Size<T>) -> Self {
        TaffySize {
            width: size.width.into(),
            height: size.height.into(),
        }
    }
}

/// How much space an element is given along one axis when it is laid out.
///
/// Measured elements receive one of these in their `measure` closure. A
/// [`Definite`](Self::Definite) amount is a fixed width or height. The other two ask for the
/// element's natural size, as CSS `min-content` and `max-content` do.
#[derive(Copy, Clone, Default, Debug, Eq, PartialEq)]
pub enum AvailableSpace {
    /// The element has exactly this many logical pixels of space.
    Definite(Pixels),
    /// The element is sized to its smallest possible content, as with CSS `min-content`.
    #[default]
    MinContent,
    /// The element is sized to its largest natural content, as with CSS `max-content`.
    MaxContent,
}

impl AvailableSpace {
    /// Returns a `Size` with both axes set to [`Self::MinContent`].
    pub const fn min_size() -> Size<Self> {
        Size {
            width: Self::MinContent,
            height: Self::MinContent,
        }
    }
}

impl From<AvailableSpace> for TaffyAvailableSpace {
    fn from(space: AvailableSpace) -> TaffyAvailableSpace {
        match space {
            AvailableSpace::Definite(Pixels(value)) => TaffyAvailableSpace::Definite(value),
            AvailableSpace::MinContent => TaffyAvailableSpace::MinContent,
            AvailableSpace::MaxContent => TaffyAvailableSpace::MaxContent,
        }
    }
}

impl From<TaffyAvailableSpace> for AvailableSpace {
    fn from(space: TaffyAvailableSpace) -> AvailableSpace {
        match space {
            TaffyAvailableSpace::Definite(value) => AvailableSpace::Definite(Pixels(value)),
            TaffyAvailableSpace::MinContent => AvailableSpace::MinContent,
            TaffyAvailableSpace::MaxContent => AvailableSpace::MaxContent,
        }
    }
}

impl From<Pixels> for AvailableSpace {
    fn from(pixels: Pixels) -> Self {
        AvailableSpace::Definite(pixels)
    }
}

impl From<Size<Pixels>> for Size<AvailableSpace> {
    fn from(size: Size<Pixels>) -> Self {
        Size {
            width: AvailableSpace::Definite(size.width),
            height: AvailableSpace::Definite(size.height),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::px;

    fn direction_style(direction: LayoutDirection) -> Style {
        Style {
            direction,
            ..Default::default()
        }
    }

    #[test]
    fn direction_defaults_to_ltr_and_inherits_through_overrides() {
        let mut engine = TaffyLayoutEngine::new();
        let inherited_grandchild = engine.request_layout(
            direction_style(LayoutDirection::Inherit),
            px(16.0),
            1.0,
            &[],
            None,
        );
        let rtl_child = engine.request_layout(
            direction_style(LayoutDirection::RightToLeft),
            px(16.0),
            1.0,
            &[inherited_grandchild],
            None,
        );
        let root = engine.request_layout(
            direction_style(LayoutDirection::Inherit),
            px(16.0),
            1.0,
            &[rtl_child],
            None,
        );

        let _ = engine.resolve_directions(root, ResolvedDirection::LeftToRight);

        assert_eq!(
            engine.direction_handle(root).get(),
            ResolvedDirection::LeftToRight
        );
        assert_eq!(
            engine.direction_handle(rtl_child).get(),
            ResolvedDirection::RightToLeft
        );
        assert_eq!(
            engine.taffy.style(rtl_child.into()).unwrap().direction,
            taffy::style::Direction::Rtl
        );
        assert_eq!(
            engine.direction_handle(inherited_grandchild).get(),
            ResolvedDirection::RightToLeft
        );
    }

    #[test]
    fn auto_direction_uses_first_eligible_strong_descendant() {
        let mut engine = TaffyLayoutEngine::new();
        let neutral = engine.request_layout(
            direction_style(LayoutDirection::Inherit),
            px(16.0),
            1.0,
            &[],
            None,
        );
        engine.set_direction_text(neutral, "123 …".into());
        let arabic = engine.request_layout(
            direction_style(LayoutDirection::Inherit),
            px(16.0),
            1.0,
            &[],
            None,
        );
        engine.set_direction_text(arabic, "مرحبا".into());
        let root = engine.request_layout(
            direction_style(LayoutDirection::Auto),
            px(16.0),
            1.0,
            &[neutral, arabic],
            None,
        );

        let _ = engine.resolve_directions(root, ResolvedDirection::LeftToRight);

        assert_eq!(
            engine.direction_handle(root).get(),
            ResolvedDirection::RightToLeft
        );
        assert_eq!(
            engine.direction_handle(neutral).get(),
            ResolvedDirection::RightToLeft
        );
    }

    #[test]
    fn auto_direction_excludes_directional_subtrees_and_falls_back_to_ltr() {
        let mut engine = TaffyLayoutEngine::new();
        let explicit_child = engine.request_layout(
            direction_style(LayoutDirection::RightToLeft),
            px(16.0),
            1.0,
            &[],
            None,
        );
        engine.set_direction_text(explicit_child, "مرحبا".into());
        let root = engine.request_layout(
            direction_style(LayoutDirection::Auto),
            px(16.0),
            1.0,
            &[explicit_child],
            None,
        );

        let _ = engine.resolve_directions(root, ResolvedDirection::LeftToRight);

        assert_eq!(
            engine.direction_handle(root).get(),
            ResolvedDirection::LeftToRight
        );
        assert_eq!(
            engine.direction_handle(explicit_child).get(),
            ResolvedDirection::RightToLeft
        );
    }

    #[test]
    fn auto_direction_updates_when_source_text_changes() {
        let mut engine = TaffyLayoutEngine::new();
        let text = engine.request_layout(
            direction_style(LayoutDirection::Inherit),
            px(16.0),
            1.0,
            &[],
            None,
        );
        let root = engine.request_layout(
            direction_style(LayoutDirection::Auto),
            px(16.0),
            1.0,
            &[text],
            None,
        );
        engine.set_direction_text(text, "English".into());
        let _ = engine.resolve_directions(root, ResolvedDirection::LeftToRight);
        assert_eq!(
            engine.direction_handle(root).get(),
            ResolvedDirection::LeftToRight
        );

        engine.set_direction_text(text, "مرحبا".into());
        let changed = engine.resolve_directions(root, ResolvedDirection::LeftToRight);
        assert!(changed.contains(&root));
        assert_eq!(
            engine.direction_handle(root).get(),
            ResolvedDirection::RightToLeft
        );
    }

    #[test]
    fn auto_sized_axes_snap_padding_proportionally() {
        use taffy::style::LengthPercentage;

        let mut style = Style {
            padding: Edges {
                top: Pixels(6.5).into(),
                right: Pixels(5.0).into(),
                bottom: Pixels(6.5).into(),
                left: Pixels(2.5).into(),
            },
            ..Default::default()
        };

        let padding = style.to_taffy(Pixels(16.0), 1.0).padding;
        let expected_left = 7.0 * (2.5 / 7.5);
        assert_eq!(padding.left, LengthPercentage::length(expected_left));
        assert_eq!(padding.right, LengthPercentage::length(7.0 - expected_left));
        assert_eq!(padding.top, LengthPercentage::length(6.5));
        assert_eq!(padding.bottom, LengthPercentage::length(6.5));

        style.size.width = Length::Definite(Pixels(100.0).into());
        let padding = style.to_taffy(Pixels(16.0), 1.0).padding;
        assert_eq!(padding.left, LengthPercentage::length(2.0));
        assert_eq!(padding.right, LengthPercentage::length(5.0));
        assert_eq!(padding.top, LengthPercentage::length(6.5));
        assert_eq!(padding.bottom, LengthPercentage::length(6.5));

        style.size.width = Length::Auto;
        style.padding.top = Pixels(6.75).into();
        style.padding.bottom = Pixels(6.75).into();
        let padding = style.to_taffy(Pixels(16.0), 2.0).padding;
        assert_eq!(padding.top, LengthPercentage::length(13.5));
        assert_eq!(padding.bottom, LengthPercentage::length(13.5));
    }

    #[test]
    fn border_widths_to_taffy_use_stroke_snapping() {
        let border_widths = Edges {
            top: Pixels(0.0).into(),
            right: Pixels(0.4).into(),
            bottom: Pixels(0.5).into(),
            left: Pixels(1.6).into(),
        };
        let taffy_border = border_widths_to_taffy(&border_widths, Pixels(16.0), 1.0);

        assert_eq!(
            taffy_border.top,
            taffy::style::LengthPercentage::length(0.0)
        );
        assert_eq!(
            taffy_border.right,
            taffy::style::LengthPercentage::length(1.0)
        );
        assert_eq!(
            taffy_border.bottom,
            taffy::style::LengthPercentage::length(1.0)
        );
        assert_eq!(
            taffy_border.left,
            taffy::style::LengthPercentage::length(2.0)
        );
    }
}
