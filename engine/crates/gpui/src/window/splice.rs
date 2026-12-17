//! What it takes to draw a view from last frame around the views nested in it that are built
//! again: last frame's drawing copied stretch by stretch, and the context each nested view was
//! drawn in, to build it where it was.
//!
//! The design follows the retained mode of gpui-fast (<https://github.com/longbridge/gpui-fast>,
//! Apache-2.0), adapted to how this engine keeps views.

use super::*;

/// What a view inherited where it was prepainted or painted, from the elements around it.
#[derive(Clone)]
pub(crate) struct Inherited {
    text_style_stack: Vec<TextStyleRefinement>,
    rem_size_override_stack: SmallVec<[Pixels; 8]>,
    element_offset: Point<Pixels>,
    content_mask: ContentMask<Pixels>,
    scroll_layer_clip: Option<ContentMask<Pixels>>,
    clip_to_corners: Option<bool>,
    style_transition_containing_bounds: Option<Bounds<Pixels>>,
}

/// The window's context, set aside while a nested view is drawn where it was.
pub(crate) struct SetAside {
    element_id_stack: SmallVec<[ElementId; 32]>,
    text_style_stack: Vec<TextStyleRefinement>,
    rem_size_override_stack: SmallVec<[Pixels; 8]>,
    element_offset_stack: Vec<Point<Pixels>>,
    content_mask_stack: Vec<ContentMask<Pixels>>,
    scroll_layer_clip: Option<ContentMask<Pixels>>,
    clip_to_corners: Option<bool>,
    style_transition_containing_bounds: Option<Bounds<Pixels>>,
    current_inline_fragments: Option<Arc<[Bounds<Pixels>]>>,
}

/// Dispatch nodes copied from last frame in stretches, with the nodes each stretch entered left
/// open for what follows to hang off them.
#[derive(Default)]
pub(crate) struct OpenCopy {
    /// Last frame's nodes open, outermost first.
    open: Vec<DispatchNodeId>,
    /// Each stretch copied, and where its copy begins.
    stretches: Vec<(Range<usize>, usize)>,
}

impl OpenCopy {
    /// Where last frame's node `node` was copied to, if it was.
    fn copied(&self, node: DispatchNodeId) -> Option<DispatchNodeId> {
        self.stretches
            .iter()
            .find(|(range, _)| range.contains(&node.index()))
            .map(|(range, start)| DispatchNodeId::new(node.index() - range.start + start))
    }
}

impl Window {
    /// What a view drawn here inherits, or `None` if something it inherits can't be set again
    /// later on its own.
    pub(crate) fn inherited(&self) -> Option<Inherited> {
        if !self.image_cache_stack.is_empty()
            || self.collecting_inline
            || self.current_inline_fragments.is_some()
        {
            return None;
        }
        Some(Inherited {
            text_style_stack: self.text_style_stack.clone(),
            rem_size_override_stack: self.rem_size_override_stack.clone(),
            element_offset: self
                .element_offset_stack
                .last()
                .copied()
                .unwrap_or_default(),
            content_mask: self.content_mask(),
            scroll_layer_clip: self.scroll_layer_clip.clone(),
            clip_to_corners: self.clip_to_corners,
            style_transition_containing_bounds: self.style_transition_containing_bounds,
        })
    }

    /// Puts the window where an element with id `id` inherited `inherited`, returning what to
    /// put back with [`Self::put_back`].
    pub(crate) fn set_inherited(
        &mut self,
        id: &GlobalElementId,
        inherited: &Inherited,
    ) -> SetAside {
        SetAside {
            element_id_stack: mem::replace(
                &mut self.element_id_stack,
                id.0.iter().cloned().collect(),
            ),
            text_style_stack: mem::replace(
                &mut self.text_style_stack,
                inherited.text_style_stack.clone(),
            ),
            rem_size_override_stack: mem::replace(
                &mut self.rem_size_override_stack,
                inherited.rem_size_override_stack.clone(),
            ),
            element_offset_stack: mem::replace(
                &mut self.element_offset_stack,
                vec![inherited.element_offset],
            ),
            content_mask_stack: mem::replace(
                &mut self.content_mask_stack,
                vec![inherited.content_mask.clone()],
            ),
            scroll_layer_clip: mem::replace(
                &mut self.scroll_layer_clip,
                inherited.scroll_layer_clip.clone(),
            ),
            clip_to_corners: mem::replace(&mut self.clip_to_corners, inherited.clip_to_corners),
            style_transition_containing_bounds: mem::replace(
                &mut self.style_transition_containing_bounds,
                inherited.style_transition_containing_bounds,
            ),
            current_inline_fragments: self.current_inline_fragments.take(),
        }
    }

    pub(crate) fn put_back(&mut self, set_aside: SetAside) {
        self.element_id_stack = set_aside.element_id_stack;
        self.text_style_stack = set_aside.text_style_stack;
        self.rem_size_override_stack = set_aside.rem_size_override_stack;
        self.element_offset_stack = set_aside.element_offset_stack;
        self.content_mask_stack = set_aside.content_mask_stack;
        self.scroll_layer_clip = set_aside.scroll_layer_clip;
        self.clip_to_corners = set_aside.clip_to_corners;
        self.style_transition_containing_bounds = set_aside.style_transition_containing_bounds;
        self.current_inline_fragments = set_aside.current_inline_fragments;
    }

    /// The element state of type `S` for `id`, wherever it is this frame, without counting it
    /// as used.
    pub(crate) fn element_state_mut<S: 'static>(&mut self, id: &GlobalElementId) -> Option<&mut S> {
        let key = (id.clone(), TypeId::of::<S>());
        let state = if self.next_frame.element_states.contains_key(&key) {
            self.next_frame.element_states.get_mut(&key)
        } else {
            self.rendered_frame.element_states.get_mut(&key)
        }?;
        state.inner.downcast_mut::<Option<S>>()?.as_mut()
    }

    /// Copies last frame's prepaint of `range` as [`Self::reuse_prepaint`] does, but leaves the
    /// dispatch nodes it enters open in `open`, for what follows to hang off them.
    pub(crate) fn copy_prepaint_stretch(
        &mut self,
        range: Range<PrepaintStateIndex>,
        open: &mut OpenCopy,
    ) {
        self.next_frame.hitboxes.extend(
            self.rendered_frame.hitboxes[range.start.hitboxes_index..range.end.hitboxes_index]
                .iter()
                .cloned(),
        );
        self.next_frame.tooltip_requests.extend(
            self.rendered_frame.tooltip_requests
                [range.start.tooltips_index..range.end.tooltips_index]
                .iter_mut()
                .map(|request| request.take()),
        );
        self.next_frame.accessed_element_states.extend(
            self.rendered_frame.accessed_element_states[range.start.accessed_element_states_index
                ..range.end.accessed_element_states_index]
                .iter()
                .map(|(id, type_id)| (id.clone(), *type_id)),
        );
        self.text_system
            .reuse_layouts(range.start.line_layout_index..range.end.line_layout_index);

        let nodes = range.start.dispatch_tree_index..range.end.dispatch_tree_index;
        let start = self.next_frame.dispatch_tree.len();
        let mut contains_focus = false;
        for old in nodes.clone() {
            let parent = self
                .rendered_frame
                .dispatch_tree
                .node_parent(DispatchNodeId::new(old));
            while let Some(&top) = open.open.last() {
                if parent == Some(top) {
                    break;
                }
                open.open.pop();
                self.next_frame.dispatch_tree.pop_node();
            }
            open.open.push(DispatchNodeId::new(old));
            contains_focus |= self.next_frame.dispatch_tree.copy_node(
                &mut self.rendered_frame.dispatch_tree,
                DispatchNodeId::new(old),
                self.focus,
            );
        }
        open.stretches.push((nodes, start));
        if contains_focus {
            self.next_frame.focus = self.focus;
        }

        let active = self.next_frame.dispatch_tree.active_node_id();
        for index in range.start.deferred_draws_index..range.end.deferred_draws_index {
            let deferred_draw = &self.rendered_frame.deferred_draws[index];
            let parent_node = open
                .copied(deferred_draw.parent_node)
                .or(active)
                .unwrap_or(deferred_draw.parent_node);
            self.next_frame.deferred_draws.push(DeferredDraw {
                in_scroll_layer: deferred_draw.in_scroll_layer,
                current_view: deferred_draw.current_view,
                parent_node,
                element_id_stack: deferred_draw.element_id_stack.clone(),
                text_style_stack: deferred_draw.text_style_stack.clone(),
                content_mask: deferred_draw.content_mask,
                rem_size: deferred_draw.rem_size,
                priority: deferred_draw.priority,
                element: None,
                absolute_offset: deferred_draw.absolute_offset,
                prepaint_range: deferred_draw.prepaint_range.clone(),
                paint_range: deferred_draw.paint_range.clone(),
                reads: deferred_draw.reads.clone(),
            });
        }
    }

    /// The element states used since `start`, as [`Self::accessed_element_states_len`] gave it.
    pub(crate) fn accessed_element_states_since(
        &self,
        start: usize,
    ) -> Rc<[(GlobalElementId, TypeId)]> {
        self.next_frame.accessed_element_states[start..].into()
    }

    /// Counts `states` as used this frame, so they're kept for the next.
    pub(crate) fn keep_element_states(&mut self, states: &[(GlobalElementId, TypeId)]) {
        self.next_frame
            .accessed_element_states
            .extend(states.iter().cloned());
    }

    /// Closes the copied dispatch nodes open down to last frame's `node`, and returns where it
    /// was copied to, if it's open.
    pub(crate) fn open_copy_down_to(
        &mut self,
        node: DispatchNodeId,
        open: &mut OpenCopy,
    ) -> Option<DispatchNodeId> {
        if !open.open.contains(&node) {
            return None;
        }
        while open.open.last() != Some(&node) {
            open.open.pop();
            self.next_frame.dispatch_tree.pop_node();
        }
        open.copied(node)
    }

    /// Closes every copied dispatch node still open.
    pub(crate) fn close_open_copy(&mut self, open: &mut OpenCopy) {
        while open.open.pop().is_some() {
            self.next_frame.dispatch_tree.pop_node();
        }
    }

    pub(crate) fn push_dispatch_node(&mut self) -> DispatchNodeId {
        self.next_frame.dispatch_tree.push_node()
    }

    pub(crate) fn pop_dispatch_node(&mut self) {
        self.next_frame.dispatch_tree.pop_node();
    }

    pub(crate) fn set_active_dispatch_node(&mut self, node: DispatchNodeId) {
        self.next_frame.dispatch_tree.set_active_node(node);
    }

    /// How many kept layout nodes were asked for again so far. See
    /// [`TaffyLayoutEngine::give_back_adopted`].
    pub(crate) fn adopted_layout_nodes(&self) -> usize {
        self.layout_engine.as_ref().unwrap().adopted_len()
    }

    /// Keeps again the kept layout nodes asked for again since `since`, for other elements to
    /// ask for them.
    pub(crate) fn give_back_adopted_layout_nodes(&mut self, since: usize) {
        self.layout_engine
            .as_mut()
            .unwrap()
            .give_back_adopted(since);
    }

    /// Whether anything last frame's deferred draws in `range` read changed since.
    pub(crate) fn deferred_changed(&self, range: &Range<PrepaintStateIndex>, cx: &App) -> bool {
        let in_notified = self.in_notified_view();
        self.rendered_frame.deferred_draws[range.start.deferred_draws_range(&range.end)]
            .iter()
            .any(|draw| self.reads_changed_in(&draw.reads, in_notified, cx))
    }

    /// Whether `view` was marked dirty because it was notified, not only because a view in it
    /// was.
    pub(crate) fn notified_itself(&self, view: EntityId) -> bool {
        self.notified_views.contains(&view)
    }

    /// Whether the view being drawn, or one around it, was notified.
    pub(crate) fn in_notified_view(&self) -> bool {
        self.rendered_entity_stack
            .iter()
            .any(|view| self.notified_views.contains(view))
    }
}
