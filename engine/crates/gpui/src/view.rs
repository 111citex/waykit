use crate::{
    AnyElement, AnyEntity, AnyWeakEntity, App, Bounds, ContentMask, Context, Element, ElementId,
    Entity, EntityId, GlobalElementId, InspectorElementId, IntoElement, LayoutId, PaintIndex,
    Pixels, PrepaintStateIndex, Render, RenderOnce, ResolvedDirection, Style, StyleRefinement,
    TextStyle, UnicodeBidi, WeakEntity,
    app::{Reads, Recorded},
    key_dispatch::DispatchNodeId,
    window::{Inherited, LayoutPathEntry, OpenCopy},
};
use crate::{Empty, Window};
use anyhow::Result;
use collections::FxHashSet;
use refineable::Refineable;
use std::mem;
use std::rc::Rc;
use std::{any::TypeId, fmt, ops::Range};

/// A type-erased handle to a view.
///
/// It pairs an [`Entity`] with its render function, so a field or collection can hold views of
/// different types. Convert an entity with `AnyView::from` or `.into()`, and recover its type with
/// [`AnyView::downcast`]. An `AnyView` can be a child wherever a view is accepted. Two `AnyView`s
/// compare equal when they refer to the same entity.
///
/// # Example
///
/// ```
/// use gpui::{AnyView, Context, Render, TestApp, Window, div, prelude::*};
///
/// struct First;
/// struct Second;
///
/// impl Render for First {
///     fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
///         div().child("First")
///     }
/// }
///
/// impl Render for Second {
///     fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
///         div().child("Second")
///     }
/// }
///
/// let mut app = TestApp::new();
/// let (first, second) = app.update(|cx| (cx.new(|_| First), cx.new(|_| Second)));
/// let views: Vec<AnyView> = vec![first.into(), second.into()];
///
/// assert!(views[0].clone().downcast::<First>().is_ok());
/// assert!(views[1].clone().downcast::<First>().is_err());
/// ```
#[derive(Clone, Debug)]
pub struct AnyView {
    entity: AnyEntity,
    render: fn(&AnyView, &mut Window, &mut App) -> AnyElement,
}

impl<V: Render> From<Entity<V>> for AnyView {
    fn from(value: Entity<V>) -> Self {
        AnyView {
            entity: value.into_any(),
            render: any_view::render::<V>,
        }
    }
}

impl AnyView {
    /// Returns this view as an element that reuses its last frame's output, laid out at `style`.
    ///
    /// The rendered subtree is reused until [`Context::notify`] is called on the view's entity,
    /// or until its bounds, content mask, text style, text direction, or Unicode bidirectional
    /// text mode changes. [`Window::refresh`] redraws everything. If the view reads another
    /// entity, observe that entity and notify this view when its value changes. Caching needs a
    /// definite size from `style`, because the contents aren't rendered to measure them. See
    /// [`Entity::cached`].
    pub fn cached(self, style: StyleRefinement) -> ViewElement<AnyView> {
        ViewElement::new(self).cached(style)
    }

    /// Returns a weak handle to this view. The weak handle doesn't keep the view alive.
    ///
    /// Call [`AnyWeakView::upgrade`] on it to get an `AnyView` back, or `None` once the view has
    /// been dropped.
    pub fn downgrade(&self) -> AnyWeakView {
        AnyWeakView {
            entity: self.entity.downgrade(),
            render: self.render,
        }
    }

    /// Converts this handle into an [`Entity`] of type `T`.
    ///
    /// Returns `Err` with the unchanged `AnyView` when the view isn't a `T`.
    pub fn downcast<T: 'static>(self) -> Result<Entity<T>, Self> {
        match self.entity.downcast() {
            Ok(entity) => Ok(entity),
            Err(entity) => Err(Self {
                entity,
                render: self.render,
            }),
        }
    }

    /// Returns the [`TypeId`] of the view's type.
    pub fn entity_type(&self) -> TypeId {
        self.entity.entity_type
    }

    /// Returns the [`EntityId`] of the entity that backs this view.
    pub fn entity_id(&self) -> EntityId {
        self.entity.entity_id()
    }
}

impl PartialEq for AnyView {
    fn eq(&self, other: &Self) -> bool {
        self.entity == other.entity
    }
}

impl Eq for AnyView {}

/// `AnyView` is the type-erased [`View`]. Its render is a function pointer rather than a
/// concrete type, so it takes part in the reactive graph like any other view, with the same
/// identity as its entity.
impl View for AnyView {
    fn entity_id(&self) -> Option<EntityId> {
        Some(self.entity.entity_id())
    }

    fn depends_only_on_reads(&self) -> bool {
        true
    }

    fn any_view(&self) -> Option<AnyView> {
        Some(self.clone())
    }

    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        (self.render)(&self, window, cx)
    }
}

impl<V: 'static + Render> IntoElement for Entity<V> {
    type Element = ViewElement<Entity<V>>;

    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl IntoElement for AnyView {
    type Element = ViewElement<AnyView>;

    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

/// A weak, type-erased handle to a view.
///
/// It does not keep the view alive. Create one with [`AnyView::downgrade`] or convert a
/// [`WeakEntity`].
pub struct AnyWeakView {
    entity: AnyWeakEntity,
    render: fn(&AnyView, &mut Window, &mut App) -> AnyElement,
}

impl AnyWeakView {
    /// Returns a strong [`AnyView`] if the view is still alive, or `None` if it has been dropped.
    pub fn upgrade(&self) -> Option<AnyView> {
        let entity = self.entity.upgrade()?;
        Some(AnyView {
            entity,
            render: self.render,
        })
    }
}

impl<V: 'static + Render> From<WeakEntity<V>> for AnyWeakView {
    fn from(view: WeakEntity<V>) -> Self {
        AnyWeakView {
            entity: view.into(),
            render: any_view::render::<V>,
        }
    }
}

impl PartialEq for AnyWeakView {
    fn eq(&self, other: &Self) -> bool {
        self.entity == other.entity
    }
}

impl std::fmt::Debug for AnyWeakView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AnyWeakView")
            .field("entity_id", &self.entity.entity_id)
            .finish_non_exhaustive()
    }
}

mod any_view {
    use crate::{AnyElement, AnyView, App, IntoElement, Render, Window};

    pub(crate) fn render<V: 'static + Render>(
        view: &AnyView,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let view = view.clone().downcast::<V>().unwrap();
        // Record the view's Render type name so the accessibility debug dump can
        // attribute nodes to the view that produced them.
        #[cfg(debug_assertions)]
        window
            .a11y
            .view_type_names
            .insert(view.entity_id(), std::any::type_name::<V>());
        let started = cx.recording_stats.then(std::time::Instant::now);
        let element = view.update(cx, |view, cx| {
            #[cfg(all(
                feature = "hot-patching",
                debug_assertions,
                not(target_family = "wasm")
            ))]
            let element = subsecond::HotFn::current(V::render).call((view, window, cx));
            #[cfg(not(all(
                feature = "hot-patching",
                debug_assertions,
                not(target_family = "wasm")
            )))]
            let element = view.render(window, cx);
            element.into_any_element()
        });
        if let Some(started) = started {
            window
                .stats
                .view_rebuilt(std::any::type_name::<V>(), started.elapsed());
        }
        element
    }
}

/// A value that renders into elements and may carry an entity identity.
///
/// Every [`Entity`] of a [`Render`] type is a `View`, and so is every [`RenderOnce`] component.
/// Implement `View` directly when a component needs both props from its parent and an entity
/// identity. Otherwise, use [`Render`] for an entity-backed view or [`RenderOnce`] for a stateless
/// component.
///
/// When [`View::entity_id`] returns `Some`, that entity is the view's identity. GPUI gives the
/// view its own space for element ids, so state inside it can't collide with its siblings. A
/// [`Context::notify`] on that entity redraws only this view's subtree. When it returns `None`,
/// the view is stateless. GPUI scopes it under its type name, and it has no entity to notify.
pub trait View: 'static + Sized {
    /// Returns the entity that identifies this view, or `None` for a stateless view.
    ///
    /// A view that holds its entity as a field returns the entity's id here. The id becomes the
    /// view's [`ElementId`]. Place views backed by the same entity under distinct element ID
    /// paths to keep their state separate. Unkeyed parents do not create a separate ID scope.
    fn entity_id(&self) -> Option<EntityId>;

    /// Whether what it renders depends on nothing but the entities and globals it reads, so it
    /// can be drawn as it was last frame while none of those changed. A view given props by its
    /// parent depends on them too, and is built whenever its parent is.
    #[doc(hidden)]
    fn depends_only_on_reads(&self) -> bool {
        false
    }

    /// The view as an [`AnyView`], for one that can be rendered on its own, without its parent.
    #[doc(hidden)]
    fn any_view(&self) -> Option<AnyView> {
        None
    }

    /// Renders this view into elements. Takes `self` by value, so the view is used up.
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement;
}

fn render_view<V: View>(view: V, window: &mut Window, cx: &mut App) -> AnyElement {
    #[cfg(all(
        feature = "hot-patching",
        debug_assertions,
        not(target_family = "wasm")
    ))]
    let element = subsecond::HotFn::current(V::render).call((view, window, cx));
    #[cfg(not(all(
        feature = "hot-patching",
        debug_assertions,
        not(target_family = "wasm")
    )))]
    let element = view.render(window, cx);
    element.into_any_element()
}

/// A stateless component (`RenderOnce`) is a [`View`] with no entity identity.
impl<T: RenderOnce> View for T {
    fn entity_id(&self) -> Option<EntityId> {
        None
    }

    #[inline]
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        #[cfg(all(
            feature = "hot-patching",
            debug_assertions,
            not(target_family = "wasm")
        ))]
        let element = subsecond::HotFn::current(<T as RenderOnce>::render).call((self, window, cx));
        #[cfg(not(all(
            feature = "hot-patching",
            debug_assertions,
            not(target_family = "wasm")
        )))]
        let element = RenderOnce::render(self, window, cx);
        element
    }
}

/// An entity that renders itself (`Render`) is a [`View`] keyed by its own id.
impl<T: Render> View for Entity<T> {
    fn entity_id(&self) -> Option<EntityId> {
        Some(Entity::entity_id(self))
    }

    fn depends_only_on_reads(&self) -> bool {
        true
    }

    fn any_view(&self) -> Option<AnyView> {
        Some(self.clone().into())
    }

    #[inline]
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let started = cx.recording_stats.then(std::time::Instant::now);
        let element = self.update(cx, |this, cx| {
            #[cfg(all(
                feature = "hot-patching",
                debug_assertions,
                not(target_family = "wasm")
            ))]
            let element = subsecond::HotFn::current(T::render).call((this, window, cx));
            #[cfg(not(all(
                feature = "hot-patching",
                debug_assertions,
                not(target_family = "wasm")
            )))]
            let element = Render::render(this, window, cx);
            element.into_any_element()
        });
        if let Some(started) = started {
            window
                .stats
                .view_rebuilt(std::any::type_name::<T>(), started.elapsed());
        }
        element
    }
}

impl<T: Render> Entity<T> {
    /// Returns this entity as a cached element laid out at `style`.
    ///
    /// Use it for an expensive view that changes rarely. Its rendered subtree is reused until the
    /// entity is notified with [`Context::notify`]. It is also rendered again when its bounds,
    /// content mask, text style, text direction, or Unicode bidirectional text mode changes. If
    /// the view reads another entity, observe that entity and notify this one when its value
    /// changes.
    ///
    /// Caching needs a definite size. The view is laid out from `style`, and its contents are not
    /// rendered to measure them, so `style` must give the view a size. For a view that should size
    /// itself from its contents, pass the entity as a child instead, which isn't cached.
    ///
    /// See [ownership and data flow](crate::_documentation::concepts::ownership) and
    /// [the frame](crate::_documentation::concepts::the_frame) for when frames are redrawn.
    #[track_caller]
    pub fn cached(self, style: StyleRefinement) -> ViewElement<Entity<T>> {
        ViewElement::new(self).cached(style)
    }
}

/// The element that draws a [`View`].
///
/// It wraps the view and runs it through the three element phases. Its id is the view's entity
/// when the view has one. You rarely name this type: entities, [`AnyView`] and derived components
/// all convert into it. Create one with [`ViewElement::new`].
#[doc(hidden)]
pub struct ViewElement<V: View> {
    view: Option<V>,
    entity_id: Option<EntityId>,
    /// The view, to build it again on its own later. See [`View::any_view`].
    view_handle: Option<AnyView>,
    cached_style: Option<StyleRefinement>,
    #[cfg(debug_assertions)]
    source: &'static core::panic::Location<'static>,
}

impl<V: View> ViewElement<V> {
    /// Wraps `view` as an element. The element takes the view's entity id, if it has one.
    #[track_caller]
    pub fn new(view: V) -> Self {
        let entity_id = view.entity_id();
        ViewElement {
            entity_id,
            view_handle: view.any_view(),
            cached_style: None,
            view: Some(view),
            #[cfg(debug_assertions)]
            source: core::panic::Location::caller(),
        }
    }

    /// Enable caching of this view's rendered subtree, laid out at `style`.
    /// The composer supplies the layout style because caching skips rendering
    /// the contents to measure them.
    ///
    /// Crate-private on purpose: caching is only sound for entity-backed views,
    /// where [`Context::notify`] is the contract that busts the cache. A stateless
    /// view has no such contract, so a frozen subtree could never be invalidated.
    /// Reach this through [`Entity::cached`] or [`AnyView::cached`], which are
    /// entity-backed by construction.
    pub(crate) fn cached(mut self, style: StyleRefinement) -> Self {
        self.cached_style = Some(style);
        self
    }
}

impl<V: View> IntoElement for ViewElement<V> {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

/// What a view drawn in one frame keeps for the next, to be drawn again from it.
pub(crate) struct ViewElementState {
    prepaint_range: Range<PrepaintStateIndex>,
    paint_range: Range<PaintIndex>,
    cache_key: ViewElementCacheKey,
    /// What it read while it was drawn, the views in it included.
    reads: Reads,
    /// What it read itself, outside the views drawn in it that keep what they drew.
    own_reads: Reads,
    /// The frame its ranges point into.
    drawn_in: u64,
    /// Its root's layout node, for a view laid out with the elements around it.
    layout_root: Option<LayoutId>,
    /// The views drawn in it that keep what they drew, in the order they were drawn: each can
    /// be built again on its own, in the view drawn from last frame around it.
    nested: Rc<[GlobalElementId]>,
    /// How to build it again on its own, where it was drawn. `None` when it can't be.
    rebuild: Option<Rebuild>,
    /// The element states used while its layout was requested, by it and the views in it. Its
    /// prepaint copied from last frame doesn't hold them, so they're kept while it isn't built.
    layout_states: Rc<[ElementStateKey]>,
}

type ElementStateKey = (GlobalElementId, TypeId);

/// What it takes to build a view again on its own, where it was drawn last frame.
#[derive(Clone)]
struct Rebuild {
    view: AnyView,
    cached_style: Option<StyleRefinement>,
    /// Where it stood among the elements asking for layout.
    layout_entry: LayoutPathEntry,
    prepaint: Inherited,
    /// What it inherited where it was painted, once it was.
    paint: Option<Inherited>,
}

impl ViewElementState {
    /// Whether it was drawn last frame, and nothing it was drawn from changed since.
    fn unchanged(&self, entity_id: EntityId, window: &Window, cx: &App) -> bool {
        self.drawn_in + 1 == window.frames_drawn
            && !window.refreshing
            && !window.dirty_views.contains(&entity_id)
            && !window.reads_changed(&self.reads, cx)
            && !window.deferred_changed(&self.prepaint_range, cx)
    }

    /// Whether it can be drawn from last frame around the views in it that changed: it was
    /// drawn last frame, wasn't notified, and nothing it read itself changed.
    fn spliceable(&self, entity_id: EntityId, window: &Window, cx: &App) -> bool {
        self.drawn_in + 1 == window.frames_drawn
            && !window.refreshing
            && !window.notified_itself(entity_id)
            && !window.reads_changed(&self.own_reads, cx)
    }

    /// Draws it in this frame from what it drew last frame.
    fn reuse_prepaint(&mut self, window: &mut Window, cx: &mut App) {
        let start = window.prepaint_index();
        let states = window.accessed_element_states_len();
        window.reuse_prepaint(self.prepaint_range.clone());
        // The views drawn in it last frame were copied along with it: they can still be drawn
        // again on their own, from where they are now.
        move_copied_views(window, states, &self.prepaint_range.clone(), &start);
        self.prepaint_range = start..window.prepaint_index();
        self.drawn_in = window.frames_drawn;
        replay_reads(&self.reads, true, cx);
    }
}

/// Moves the prepaint of the views drawn last frame in `range`, whose states were copied into
/// this frame's accessed states since `states` along with it, to where its copy begins, `to`.
fn move_copied_views(
    window: &mut Window,
    states: usize,
    range: &Range<PrepaintStateIndex>,
    to: &PrepaintStateIndex,
) {
    let frame = window.frames_drawn;
    let from = &range.start;
    window.copied_element_states::<Option<ViewElementState>>(
        states..window.accessed_element_states_len(),
        |nested| {
            if let Some(nested) = nested
                && nested.drawn_in + 1 == frame
                && range.start.holds(&nested.prepaint_range, &range.end)
            {
                nested.prepaint_range = nested.prepaint_range.start.moved(from, to)
                    ..nested.prepaint_range.end.moved(from, to);
                nested.drawn_in = frame;
            }
        },
    );
}

/// Like [`move_copied_views`], for paint.
fn move_copied_paint(
    window: &mut Window,
    states: usize,
    range: &Range<PaintIndex>,
    to: &PaintIndex,
) {
    let from = &range.start;
    window.copied_element_states::<Option<ViewElementState>>(
        states..window.accessed_element_states_len(),
        |nested| {
            if let Some(nested) = nested
                && range.start.holds(&nested.paint_range, &range.end)
            {
                nested.paint_range = nested.paint_range.start.moved(from, to)
                    ..nested.paint_range.end.moved(from, to);
            }
        },
    );
}

/// Starts recording what a stretch of drawing reads. See [`crate::app::Recording`].
fn begin_reads(window: &Window, cx: &App) -> crate::app::Recording {
    // What was read before belongs to the stretch around it.
    window.log_ambient_read(cx);
    cx.entities.reads.begin()
}

fn end_reads(recording: crate::app::Recording, window: &Window, cx: &App) -> Recorded {
    window.log_ambient_read(cx);
    cx.entities.reads.end(recording)
}

/// Counts `reads` as read again, by a view drawn from last frame: by a view nested in what's
/// being recorded, or by the view being recorded itself.
fn replay_reads(reads: &Reads, nested: bool, cx: &mut App) {
    cx.entities
        .extend_accessed(reads.entities.iter().map(|(entity, _)| *entity));
    if nested {
        cx.entities.reads.replay_nested(reads);
    } else {
        cx.entities.reads.replay_own(reads);
    }
}

fn with_view_state<R>(
    global_id: &GlobalElementId,
    window: &mut Window,
    f: impl FnOnce(&mut Option<ViewElementState>, &mut Window) -> R,
) -> R {
    window.with_element_state::<Option<ViewElementState>, _>(global_id, |state, window| {
        let mut state = state.flatten();
        let result = f(&mut state, window);
        (result, state)
    })
}

/// A view nested in a view drawn from last frame, built again where it was.
struct Gap {
    global_id: GlobalElementId,
    element: ViewElement<AnyView>,
    layout_id: LayoutId,
    request_layout: ViewElementRequestLayoutState,
    prepaint: Option<(Bounds<Pixels>, DispatchNodeId, ViewElementPrepaintState)>,
    rebuild: Rebuild,
    /// Where it was drawn in last frame.
    prepaint_range: Range<PrepaintStateIndex>,
    paint_range: Range<PaintIndex>,
}

/// A view built for a splice that didn't happen, which its element takes over.
struct Prebuilt {
    element: ViewElement<AnyView>,
    layout_id: LayoutId,
    request_layout: ViewElementRequestLayoutState,
}

/// Leaves the gaps built for a splice that didn't happen for their elements to take over.
fn keep_prebuilt(gaps: Vec<Gap>, window: &mut Window) {
    for gap in gaps {
        window.prebuilt_views.insert(
            gap.global_id,
            Box::new(Prebuilt {
                element: gap.element,
                layout_id: gap.layout_id,
                request_layout: gap.request_layout,
            }),
        );
    }
}

/// A view drawn from last frame around the views nested in it that are built again.
struct Splice {
    gaps: Vec<Gap>,
    /// Where the kept layout nodes the gaps asked for again begin. See
    /// [`Window::give_back_adopted_layout_nodes`].
    adopted: usize,
}

/// Builds again, at their own layout nodes, the views in `nested` that changed, as they'd be
/// built in the view around them, drawn from last frame. `None` when a view can't be built on
/// its own, or asks for another layout than it had: the view around it is built after all.
fn splice_layout(
    nested: &[GlobalElementId],
    range: &Range<PrepaintStateIndex>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Splice> {
    let adopted = window.adopted_layout_nodes();
    let mut gaps = Vec::new();
    for global_id in nested {
        let Some(ElementId::View(entity_id)) = global_id.0.last().cloned() else {
            return None;
        };
        let frame = window.frames_drawn;
        let dirty = window.dirty_views.contains(&entity_id);
        let (prepaint_range, paint_range, layout_root, rebuild, reads) = {
            let state = window
                .element_state_mut::<Option<ViewElementState>>(global_id)?
                .as_ref()?;
            if state.drawn_in + 1 != frame {
                return None;
            }
            (
                state.prepaint_range.clone(),
                state.paint_range.clone(),
                state.layout_root,
                state.rebuild.clone(),
                state.reads.clone(),
            )
        };
        if !dirty && !window.reads_changed_in(&reads, false, cx) {
            continue;
        }
        let rebuild = rebuild?;
        rebuild.paint.as_ref()?;

        let set_aside = window.set_inherited(global_id, &rebuild.prepaint);
        let changes = window.layout_changes();
        let mut element = ViewElement::new(rebuild.view.clone());
        if let Some(style) = rebuild.cached_style.clone() {
            element = element.cached(style);
        }
        let (layout_id, request_layout) = window
            .with_layout_path_entry(rebuild.layout_entry.clone(), |window| {
                element.request_layout(Some(global_id), None, window, cx)
            });
        window.settle_adopted_layout(cx);
        let same_layout = rebuild.cached_style.is_some()
            || (Some(layout_id) == layout_root && window.layout_changes() == changes);
        window.put_back(set_aside);
        gaps.push(Gap {
            global_id: global_id.clone(),
            element,
            layout_id,
            request_layout,
            prepaint: None,
            rebuild,
            prepaint_range,
            paint_range,
        });
        if !same_layout {
            keep_prebuilt(gaps, window);
            return None;
        }
    }
    // What it defers is drawn on its own after everything, so a view in it that changed
    // wouldn't be built again: what defers is built after all.
    let deferred = range.start.deferred_draws_between(&range.end)
        - gaps
            .iter()
            .map(|gap| {
                gap.prepaint_range
                    .start
                    .deferred_draws_between(&gap.prepaint_range.end)
            })
            .sum::<usize>();
    if deferred > 0 {
        keep_prebuilt(gaps, window);
        return None;
    }
    Some(Splice { gaps, adopted })
}

/// Prepaints the view whose state is `state`, drawn from last frame around `splice`'s gaps.
fn splice_prepaint(
    state: &mut ViewElementState,
    splice: &mut Splice,
    window: &mut Window,
    cx: &mut App,
) {
    let start = window.prepaint_index();
    let mut open = OpenCopy::default();
    let mut cursor = state.prepaint_range.start.clone();
    let gap_ids: FxHashSet<GlobalElementId> = splice
        .gaps
        .iter()
        .map(|gap| gap.global_id.clone())
        .collect();
    replay_reads(&state.own_reads, false, cx);
    // Last frame's drawing between the gaps holds the other views nested in it, as they were.
    let mut copy = |range: Range<PrepaintStateIndex>, open: &mut OpenCopy, window: &mut Window| {
        let to = window.prepaint_index();
        let states = window.accessed_element_states_len();
        window.copy_prepaint_stretch(range.clone(), open);
        move_copied_views(window, states, &range, &to);
    };
    for gap in &mut splice.gaps {
        copy(
            cursor.clone()..gap.prepaint_range.start.clone(),
            &mut open,
            window,
        );
        // The gap hangs off its element's own node, pushed just before the view began.
        let node = gap.prepaint_range.start.element_node();
        let copied = window.open_copy_down_to(node, &mut open);
        let set_aside = window.set_inherited(&gap.global_id, &gap.rebuild.prepaint);
        let node = copied.unwrap_or_else(|| window.push_dispatch_node());
        let bounds = window.layout_bounds(gap.layout_id);
        let prepaint = window.with_layout_direction_context(gap.layout_id, |window| {
            gap.element.prepaint(
                Some(&gap.global_id),
                None,
                bounds,
                &mut gap.request_layout,
                window,
                cx,
            )
        });
        if copied.is_none() {
            window.pop_dispatch_node();
        }
        window.put_back(set_aside);
        gap.prepaint = Some((bounds, node, prepaint));
        cursor = gap.prepaint_range.end.clone();
    }
    copy(cursor..state.prepaint_range.end.clone(), &mut open, window);
    window.close_open_copy(&mut open);

    // The views copied were drawn again from last frame, as nested.
    for id in state.nested.iter().filter(|id| !gap_ids.contains(id)) {
        if let Some(Some(nested)) = window.element_state_mut::<Option<ViewElementState>>(id) {
            let reads = nested.reads.clone();
            replay_reads(&reads, true, cx);
        }
    }
    state.prepaint_range = start..window.prepaint_index();
    state.drawn_in = window.frames_drawn;
}

/// Paints the view [`splice_prepaint`] prepainted: last frame's paint, copied around the gaps,
/// and the gaps painted where they were.
fn splice_paint(
    state: &mut ViewElementState,
    splice: &mut Splice,
    window: &mut Window,
    cx: &mut App,
) {
    let start = window.paint_index();
    let mut cursor = state.paint_range.start.clone();
    let copy = |range: Range<PaintIndex>, window: &mut Window| {
        let to = window.paint_index();
        let states = window.accessed_element_states_len();
        window.reuse_paint(range.clone());
        move_copied_paint(window, states, &range, &to);
    };
    for gap in &mut splice.gaps {
        copy(cursor.clone()..gap.paint_range.start.clone(), window);
        let (bounds, node, prepaint) = gap.prepaint.as_mut().expect("gaps are prepainted first");
        let inherited = gap
            .rebuild
            .paint
            .as_ref()
            .expect("checked as it was laid out");
        let set_aside = window.set_inherited(&gap.global_id, inherited);
        window.set_active_dispatch_node(*node);
        gap.element.paint(
            Some(&gap.global_id),
            None,
            *bounds,
            &mut gap.request_layout,
            prepaint,
            window,
            cx,
        );
        window.put_back(set_aside);
        cursor = gap.paint_range.end.clone();
    }
    copy(cursor..state.paint_range.end.clone(), window);
    state.paint_range = start..window.paint_index();
}

/// The state that a [`ViewElement`] passes from `request_layout` to `prepaint` and `paint`.
///
/// It holds the view's rendered element until prepaint takes it, and what rendering it read.
#[derive(Default)]
#[doc(hidden)]
pub struct ViewElementRequestLayoutState {
    element: Option<AnyElement>,
    detached_layout_id: Option<LayoutId>,
    /// What rendering it and asking for its layout read.
    reads: Option<Recorded>,
    /// The layout node of a view that keeps what it drew, laid out with the elements around it.
    layout_id: Option<LayoutId>,
    /// Where it stood among the elements asking for layout.
    layout_entry: Option<LayoutPathEntry>,
    /// The views nested in it built again, when it's drawn from last frame around them.
    splice: Option<Splice>,
    /// The view, built already for a splice that didn't happen.
    prebuilt: Option<Box<Prebuilt>>,
    /// The element states rendering it and asking for its layout used.
    layout_states: Option<Rc<[ElementStateKey]>>,
}

/// The state that a [`ViewElement`] passes from `prepaint` to `paint`.
#[doc(hidden)]
pub struct ViewElementPrepaintState {
    /// What it built this frame. `None` when drawn from last frame.
    element: Option<AnyElement>,
    /// Whether it keeps what it drew for the next frame.
    kept: bool,
    /// The views nested in it built again, when it's drawn from last frame around them.
    splice: Option<Splice>,
    /// What the view built already prepainted.
    prebuilt: Option<Box<ViewElementPrepaintState>>,
}

#[derive(Default)]
struct ViewDirectionState {
    known: bool,
    contribution: Option<ResolvedDirection>,
}

#[derive(PartialEq)]
struct ViewElementCacheKey {
    bounds: Bounds<Pixels>,
    content_mask: ContentMask<Pixels>,
    text_style: TextStyle,
    direction: ResolvedDirection,
    unicode_bidi: UnicodeBidi,
    rem_size: Pixels,
}

/// What a recording read, together with what another one did.
fn union_recorded(a: Option<Recorded>, b: Recorded) -> Recorded {
    match a {
        Some(a) => Recorded {
            all: a.all.union(&b.all),
            own: a.own.union(&b.own),
        },
        None => b,
    }
}

impl<V: View> Element for ViewElement<V> {
    type RequestLayoutState = ViewElementRequestLayoutState;
    type PrepaintState = ViewElementPrepaintState;

    fn moves_with_row(&self) -> bool {
        // A cached view keeps its own records of the frame, which wouldn't follow.
        self.cached_style.is_none()
    }

    fn id(&self) -> Option<ElementId> {
        self.entity_id.map(ElementId::View)
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        #[cfg(debug_assertions)]
        return Some(self.source);

        #[cfg(not(debug_assertions))]
        return None;
    }

    fn request_layout(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let entity_id = self.entity_id;
        if let Some(global_id) = global_id
            && let Some(prebuilt) = window.prebuilt_views.remove(global_id)
            && let Ok(prebuilt) = prebuilt.downcast::<Prebuilt>()
        {
            // What it read was recorded in a splice that didn't happen.
            if let Some(reads) = prebuilt.request_layout.reads.as_ref() {
                cx.entities.reads.replay_nested(&reads.all);
            }
            return (
                prebuilt.layout_id,
                ViewElementRequestLayoutState {
                    prebuilt: Some(prebuilt),
                    ..Default::default()
                },
            );
        }
        let request_layout = |window: &mut Window| {
            let caching_disabled = window.is_inspector_picking(cx);
            let layout_entry = window.layout_path_entry();

            if let (Some(entity_id), Some(style)) = (
                entity_id,
                self.cached_style.as_ref().filter(|_| !caching_disabled),
            ) {
                let mut root_style = Style::default();
                root_style.refine(style);
                let layout_id = window.request_layout(root_style, None, cx);
                let (known, contribution) = window.with_element_state::<ViewDirectionState, _>(
                    global_id.unwrap(),
                    |state, _window| {
                        let state = state.unwrap_or_default();
                        ((state.known, state.contribution), state)
                    },
                );
                let unchanged = with_view_state(global_id.unwrap(), window, |state, window| {
                    let state = state.as_ref()?;
                    state
                        .unchanged(entity_id, window, cx)
                        .then(|| state.layout_states.clone())
                });

                if !known || unchanged.is_none() {
                    let recording = begin_reads(window, cx);
                    let states = window.accessed_element_states_len();
                    let mut element = render_view(self.view.take().unwrap(), window, cx);
                    let detached_layout_id = element.request_layout(window, cx);
                    let layout_states = window.accessed_element_states_since(states);
                    let reads = end_reads(recording, window, cx);
                    window.set_layout_logical_children(
                        layout_id,
                        std::slice::from_ref(&detached_layout_id),
                    );

                    return (
                        layout_id,
                        ViewElementRequestLayoutState {
                            element: Some(element),
                            detached_layout_id: Some(detached_layout_id),
                            reads: Some(reads),
                            layout_entry,
                            layout_states: Some(layout_states),
                            ..Default::default()
                        },
                    );
                }

                window.set_layout_auto_direction_hint(layout_id, contribution);
                if let Some(states) = unchanged {
                    window.keep_element_states(&states);
                }

                return (
                    layout_id,
                    ViewElementRequestLayoutState {
                        layout_entry,
                        ..Default::default()
                    },
                );
            }

            // Accessibility trees are built anew every frame, from every element.
            if let Some(entity_id) = entity_id
                && window.view_retention
                && !caching_disabled
                && !window.a11y.is_active()
                && self
                    .view
                    .as_ref()
                    .is_some_and(|view| view.depends_only_on_reads())
            {
                enum Plan {
                    Keep(LayoutId, Rc<[ElementStateKey]>),
                    Splice(
                        LayoutId,
                        Rc<[GlobalElementId]>,
                        Range<PrepaintStateIndex>,
                        Rc<[ElementStateKey]>,
                    ),
                }
                let plan = with_view_state(global_id.unwrap(), window, |state, window| {
                    let state = state.as_ref()?;
                    let root = state.layout_root?;
                    if state.unchanged(entity_id, window, cx) {
                        Some(Plan::Keep(root, state.layout_states.clone()))
                    } else if state.spliceable(entity_id, window, cx) && state.rebuild.is_some() {
                        Some(Plan::Splice(
                            root,
                            state.nested.clone(),
                            state.prepaint_range.clone(),
                            state.layout_states.clone(),
                        ))
                    } else {
                        None
                    }
                });
                match plan {
                    Some(Plan::Keep(root, states)) if window.keep_layout_subtree(root) => {
                        window.keep_element_states(&states);
                        return (
                            root,
                            ViewElementRequestLayoutState {
                                layout_id: Some(root),
                                layout_entry,
                                ..Default::default()
                            },
                        );
                    }
                    Some(Plan::Splice(root, nested, range, states))
                        if window.keep_layout_subtree(root) =>
                    {
                        let recording = begin_reads(window, cx);
                        let splice = splice_layout(&nested, &range, window, cx);
                        let reads = end_reads(recording, window, cx);
                        if let Some(splice) = splice {
                            window.keep_element_states(&states);
                            return (
                                root,
                                ViewElementRequestLayoutState {
                                    layout_id: Some(root),
                                    layout_entry,
                                    reads: Some(reads),
                                    splice: Some(splice),
                                    ..Default::default()
                                },
                            );
                        }
                        // Built after all, at the nodes it kept: its gaps' are new.
                    }
                    _ => {}
                }

                let recording = begin_reads(window, cx);
                let states = window.accessed_element_states_len();
                let mut element = render_view(self.view.take().unwrap(), window, cx);
                let layout_id = element.request_layout(window, cx);
                let layout_states = window.accessed_element_states_since(states);
                let reads = end_reads(recording, window, cx);
                return (
                    layout_id,
                    ViewElementRequestLayoutState {
                        element: Some(element),
                        reads: Some(reads),
                        layout_id: Some(layout_id),
                        layout_entry,
                        layout_states: Some(layout_states),
                        ..Default::default()
                    },
                );
            }

            let mut element = render_view(self.view.take().unwrap(), window, cx);
            let layout_id = element.request_layout(window, cx);

            (
                layout_id,
                ViewElementRequestLayoutState {
                    element: Some(element),
                    ..Default::default()
                },
            )
        };

        if let Some(entity_id) = entity_id {
            window.with_rendered_view(entity_id, request_layout)
        } else {
            window.with_id(
                ElementId::Name(std::any::type_name::<V>().into()),
                request_layout,
            )
        }
    }

    fn prepaint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> ViewElementPrepaintState {
        if let Some(prebuilt) = request_layout.prebuilt.as_mut() {
            let prepaint = prebuilt.element.prepaint(
                global_id,
                None,
                bounds,
                &mut prebuilt.request_layout,
                window,
                cx,
            );
            return ViewElementPrepaintState {
                element: None,
                kept: false,
                splice: None,
                prebuilt: Some(Box::new(prepaint)),
            };
        }
        let Some(entity_id) = self.entity_id else {
            // Stateless path: just prepaint the element.
            window.with_id(
                ElementId::Name(std::any::type_name::<V>().into()),
                |window| {
                    request_layout
                        .element
                        .as_mut()
                        .unwrap()
                        .prepaint(window, cx);
                },
            );
            return ViewElementPrepaintState {
                element: request_layout.element.take(),
                kept: false,
                splice: None,
                prebuilt: None,
            };
        };

        window.set_view_id(entity_id);
        window.with_rendered_view(entity_id, |window| {
            let cached = self.cached_style.is_some();
            if !cached
                && request_layout.layout_id.is_none()
                && let Some(mut element) = request_layout.element.take()
            {
                // Built every frame.
                element.prepaint(window, cx);
                return ViewElementPrepaintState {
                    element: Some(element),
                    kept: false,
                    splice: None,
                    prebuilt: None,
                };
            }

            let global_id = global_id.unwrap();
            if let Some(nested_in) = window.view_children.last_mut() {
                nested_in.push(global_id.clone());
            }
            let inherited = window.inherited();

            with_view_state(global_id, window, |state, window| {
                let cache_key = ViewElementCacheKey {
                    bounds,
                    content_mask: window.content_mask(),
                    text_style: window.text_style(),
                    direction: window.resolved_direction(),
                    unicode_bidi: window.resolved_unicode_bidi(),
                    rem_size: window.rem_size(),
                };

                if let Some(mut splice) = request_layout.splice.take() {
                    if let Some(state) = state.as_mut()
                        && state.cache_key == cache_key
                    {
                        let recording = begin_reads(window, cx);
                        splice_prepaint(state, &mut splice, window, cx);
                        let reads = union_recorded(
                            request_layout.reads.take(),
                            end_reads(recording, window, cx),
                        );
                        state.reads = reads.all;
                        state.own_reads = state.own_reads.union(&reads.own);
                        return ViewElementPrepaintState {
                            element: None,
                            kept: true,
                            splice: Some(splice),
                            prebuilt: None,
                        };
                    }
                    // It moved: built after all, at the nodes it kept, its gaps' included.
                    window.give_back_adopted_layout_nodes(splice.adopted);
                    request_layout.reads = None;
                } else if request_layout.element.is_none()
                    && let Some(state) = state.as_mut()
                    && state.cache_key == cache_key
                    && state.unchanged(entity_id, window, cx)
                {
                    state.reuse_prepaint(window, cx);
                    return ViewElementPrepaintState {
                        element: None,
                        kept: true,
                        splice: None,
                        prebuilt: None,
                    };
                }

                let prepaint_start = window.prepaint_index();
                let recording = begin_reads(window, cx);
                window.view_children.push(Vec::new());
                let mut layout_root = request_layout.layout_id;
                let element = if cached {
                    let refreshing = mem::replace(&mut window.refreshing, true);
                    let mut element = request_layout
                        .element
                        .take()
                        .unwrap_or_else(|| render_view(self.view.take().unwrap(), window, cx));
                    element.layout_as_root(bounds.size.into(), window, cx);
                    element.prepaint_at(bounds.origin, window, cx);

                    if let Some(detached_layout_id) = request_layout.detached_layout_id.take() {
                        let contribution =
                            window.layout_auto_direction_contribution(detached_layout_id);
                        window.with_element_state::<ViewDirectionState, _>(
                            global_id,
                            |_state, _window| {
                                (
                                    (),
                                    ViewDirectionState {
                                        known: true,
                                        contribution,
                                    },
                                )
                            },
                        );
                    }
                    window.refreshing = refreshing;
                    element
                } else if let Some(mut element) = request_layout.element.take() {
                    // Built this frame, laid out with the elements around it.
                    element.prepaint(window, cx);
                    element
                } else {
                    // Its layout was kept, but it isn't drawn as it was: built again, at the
                    // nodes it kept, which were laid out where it is now.
                    let changes = window.layout_changes();
                    let mut element = render_view(self.view.take().unwrap(), window, cx);
                    let layout_id = match request_layout.layout_entry.clone() {
                        Some(entry) => window.with_layout_path_entry(entry, |window| {
                            element.request_layout(window, cx)
                        }),
                        None => element.request_layout(window, cx),
                    };
                    window.settle_adopted_layout(cx);
                    if Some(layout_id) != layout_root || window.layout_changes() != changes {
                        // Something it was built from wasn't recorded, and its layout changed
                        // with it. Everything is built again next frame.
                        log::debug!(
                            "{} asked for another layout than it kept",
                            std::any::type_name::<V>()
                        );
                        window.refresh_after_frame = true;
                        layout_root = None;
                    }
                    element.prepaint(window, cx);
                    element
                };
                let nested: Rc<[GlobalElementId]> =
                    window.view_children.pop().unwrap_or_default().into();
                let reads = union_recorded(
                    request_layout.reads.take(),
                    end_reads(recording, window, cx),
                );
                let rebuild = match (
                    self.view_handle.take(),
                    request_layout.layout_entry.take(),
                    inherited,
                ) {
                    (Some(view), Some(layout_entry), Some(prepaint)) => Some(Rebuild {
                        view,
                        cached_style: self.cached_style.clone(),
                        layout_entry,
                        prepaint,
                        paint: None,
                    }),
                    _ => None,
                };

                *state = Some(ViewElementState {
                    prepaint_range: prepaint_start..window.prepaint_index(),
                    paint_range: PaintIndex::default()..PaintIndex::default(),
                    cache_key,
                    reads: reads.all,
                    own_reads: reads.own,
                    drawn_in: window.frames_drawn,
                    layout_root: if cached { None } else { layout_root },
                    nested,
                    rebuild,
                    layout_states: request_layout.layout_states.take().unwrap_or_default(),
                });
                ViewElementPrepaintState {
                    element: Some(element),
                    kept: true,
                    splice: None,
                    prebuilt: None,
                }
            })
        })
    }

    fn paint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let (Some(prebuilt), Some(prebuilt_prepaint)) =
            (request_layout.prebuilt.as_mut(), prepaint.prebuilt.as_mut())
        {
            prebuilt.element.paint(
                global_id,
                None,
                bounds,
                &mut prebuilt.request_layout,
                prebuilt_prepaint,
                window,
                cx,
            );
            return;
        }
        let Some(entity_id) = self.entity_id else {
            // Stateless path: just paint the element.
            window.with_id(
                ElementId::Name(std::any::type_name::<V>().into()),
                |window| {
                    prepaint.element.as_mut().unwrap().paint(window, cx);
                },
            );
            return;
        };

        window.with_rendered_view(entity_id, |window| {
            if !prepaint.kept {
                prepaint.element.as_mut().unwrap().paint(window, cx);
                return;
            }
            let inherited = window.inherited();
            with_view_state(global_id.unwrap(), window, |state, window| {
                let state = state
                    .as_mut()
                    .expect("a view keeps its state from prepaint to paint");
                if let Some(rebuild) = state.rebuild.as_mut() {
                    rebuild.paint = inherited;
                }
                let paint_start = window.paint_index();
                if let Some(splice) = prepaint.splice.as_mut() {
                    let recording = begin_reads(window, cx);
                    splice_paint(state, splice, window, cx);
                    let reads = end_reads(recording, window, cx);
                    state.reads = state.reads.union(&reads.all);
                    return;
                }
                if let Some(element) = prepaint.element.as_mut() {
                    let recording = begin_reads(window, cx);
                    if self.cached_style.is_some() {
                        let refreshing = mem::replace(&mut window.refreshing, true);
                        element.paint(window, cx);
                        window.refreshing = refreshing;
                    } else {
                        element.paint(window, cx);
                    }
                    let reads = end_reads(recording, window, cx);
                    state.reads = state.reads.union(&reads.all);
                    state.own_reads = state.own_reads.union(&reads.own);
                } else {
                    let states = window.accessed_element_states_len();
                    window.reuse_paint(state.paint_range.clone());
                    move_copied_paint(window, states, &state.paint_range.clone(), &paint_start);
                }
                state.paint_range = paint_start..window.paint_index();
            });
        });
    }
}

/// A view that renders nothing.
///
/// Its `render` returns [`Empty`]. Use it as a placeholder view, for example as the root of a
/// window that has no content yet.
pub struct EmptyView;

impl Render for EmptyView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}
