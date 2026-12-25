//! The one page skeleton every page is drawn from (DESIGN.md, One app): a
//! list on the left, the thing on the right, one header line across both,
//! and the rows, tables, section labels, empty states and the Send button
//! that go in them. A page composes these; it does not draw its own frame,
//! card or table.
//!
//! ```text
//! ┌ list ───────────────────┬ detail ─────────────────────────────┐
//! │ head: filter   ≤3 acts  │ head: the thing's name   Send  acts │
//! ├─────────────────────────┼─────────────────────────────────────┤
//! │ label                   │ section label                       │
//! │ row                     │ table / lines                       │
//! └─────────────────────────┴─────────────────────────────────────┘
//! ```
//!
//! The list's head and the detail's head stand on one line, so the page has
//! one bar of chrome. A page without a list draws the detail alone, head
//! and all; a page without anything chosen fills the detail with [`empty`].

use crate::ask::Ask;
use crate::frame::{self, Status};
use crate::host::Host;
use crate::theme::{Theme, art, size, theme, ty};
use crate::widgets::field;
use gpui::{
    AnyElement, App, Axis, Bounds, CursorStyle, DispatchPhase, Div, Element, ElementId,
    FocusHandle, FontWeight, GlobalElementId, HitboxBehavior, Hsla, InspectorElementId, LayoutId,
    MouseButton, MouseDownEvent, Pixels, Point, ScrollHandle, SharedString, Stateful, UniformList,
    UniformListDecoration, UniformListScrollHandle, Window, canvas, div, fill, img, point,
    prelude::*, px, relative, uniform_list,
};

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

/// A scroll area, the one every page scrolls in. It lays its children out
/// in a column (a row would stretch them to its height, so what runs past
/// it would never be measured or reached), gives way in a parent column
/// (`min_h_0`), and shows where it is and that it scrolls: a thin thumb at
/// its right edge, over its rows, sized to the share shown. The thumb is
/// dragged, and a press in the track beside it pages toward the press.
/// Nothing shows while it fits. It keeps the wheel while it has more to
/// show, so what it stands in does not scroll with it. Size it as its place needs (`flex_1`,
/// `size_full`, a `max_h`); it keeps its own place in the list unless the
/// page holds it with [`Scroll::track_scroll`].
pub fn scroll(id: impl Into<ElementId>) -> Scroll {
    Scroll::new(id.into(), Axis::Vertical)
        .flex()
        .flex_col()
        .min_h_0()
        .overflow_y_scroll()
}

/// Put in a thing that scrolls in `scrolled`, over all of it: when `asked`
/// is set and the thing has the keyboard, it is brought into view, as after
/// a key that moved the keyboard to it.
pub fn follow_focus(
    scrolled: &ScrollHandle,
    focus: &FocusHandle,
    asked: &Rc<Cell<bool>>,
) -> impl IntoElement {
    let (scrolled, focus, asked) = (scrolled.clone(), focus.clone(), asked.clone());
    canvas(
        move |b, window, cx| {
            if !asked.get() || !focus.is_focused(window) {
                return;
            }
            asked.set(false);
            let view = scrolled.bounds();
            // One taller than the view shows from its top. Whole pixels and
            // one to spare, so no edge of it is cut by a fraction.
            let by = if b.top() < view.top() || b.size.height > view.size.height {
                (view.top() - b.top()).ceil() + px(1.)
            } else if b.bottom() > view.bottom() {
                (view.bottom() - b.bottom()).floor() - px(1.)
            } else {
                return;
            };
            let at = scrolled.offset();
            scrolled.set_offset(point(at.x, at.y + by));
            window.defer(cx, |window, _| window.refresh());
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

/// A long list of equal-height rows. Only visible rows are rendered, with
/// the same thumb as [`scroll`]. The page holds the handle to reveal rows.
pub fn long_list<R: IntoElement>(
    id: impl Into<ElementId>,
    count: usize,
    handle: &UniformListScrollHandle,
    rows: impl 'static + Fn(Range<usize>, &mut Window, &mut App) -> Vec<R>,
) -> UniformList {
    let id = id.into();
    let base = handle.0.borrow().base_handle.clone();
    base.keep_place();
    let thumb = ListThumb(base.clone(), id.clone());
    uniform_list(id, count, rows)
        .track_scroll(handle)
        .with_decoration(thumb)
        .on_scroll(keeps_wheel(base, &[Axis::Vertical], false))
}

/// A scroll area keeps a turn of the wheel it could move with: it moves
/// alone, and what it stands in (a form that scrolls too, a board that
/// zooms) stays still. A turn past its end, or over an area that shows
/// all it holds, passes on to what it stands in, as a browser chains a
/// scroll; the turn that brings it to its end is still its own. With
/// `contain` it keeps every turn while it has more to show, even past its
/// end, as a browser's `overscroll-behavior: contain` does: a pick list's
/// field stays where it is however the list is turned.
///
/// The area's own scroll has moved its offset by the turn before this
/// hears it, unclamped, so where it stood is the offset less the turn.
fn keeps_wheel(
    handle: ScrollHandle,
    axes: &'static [Axis],
    contain: bool,
) -> impl Fn(&gpui::ScrollEvent, &mut Window, &mut App) + 'static {
    move |e, window, cx| {
        let most = handle.max_offset();
        let turn = e.delta.pixel_delta(window.line_height());
        let now = handle.offset();
        let keeps = axes.iter().any(|axis| {
            let room = along(*axis, most);
            if room <= px(0.5) {
                return false;
            }
            if contain {
                return true;
            }
            // A strip alone turns with the upright wheel too.
            let by = match axis {
                Axis::Vertical => turn.y,
                Axis::Horizontal if turn.x == px(0.) && axes.len() == 1 => turn.y,
                Axis::Horizontal => turn.x,
            };
            let stood = along(*axis, now) - by;
            if by > px(0.) {
                stood < px(-0.5)
            } else if by < px(0.) {
                stood > -room + px(0.5)
            } else {
                false
            }
        });
        if keeps {
            cx.stop_propagation();
        }
    }
}

/// A long list's thumb: its scroll, and the list's id, which keeps the
/// thumb's grip from one frame to the next.
struct ListThumb(ScrollHandle, ElementId);

impl UniformListDecoration for ListThumb {
    fn compute(
        &self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: Point<Pixels>,
        _: Pixels,
        _: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let held = held(self.1.clone(), window, cx);
        scrollbar(self.0.clone(), &[Axis::Vertical], held).into_any_element()
    }
}

/// [`scroll`] across: a strip of tabs or pictures laid out in a row,
/// giving way in a parent row (`min_w_0`), its thumb along its bottom.
pub fn scroll_x(id: impl Into<ElementId>) -> Scroll {
    Scroll::new(id.into(), Axis::Horizontal)
        .flex()
        .flex_row()
        .min_w_0()
        .overflow_x_scroll()
}

/// [`scroll`] both ways, for what is panned rather than read down: a
/// picture larger than its pane, a board. A thumb on each edge it
/// scrolls along.
pub fn scroll_both(id: impl Into<ElementId>) -> Scroll {
    let mut both = Scroll::new(id.into(), Axis::Vertical)
        .flex()
        .flex_col()
        .min_h_0()
        .min_w_0()
        .overflow_scroll();
    both.axes = &[Axis::Vertical, Axis::Horizontal];
    both
}

/// A scroll area ([`scroll`], [`scroll_x`], [`scroll_both`]), styled and
/// filled as a `div`.
#[derive(IntoElement)]
pub struct Scroll {
    id: ElementId,
    div: Stateful<Div>,
    axes: &'static [Axis],
    handle: Option<ScrollHandle>,
    contain: bool,
}

impl Scroll {
    fn new(id: ElementId, axis: Axis) -> Self {
        Self {
            div: div().id(id.clone()),
            id,
            axes: match axis {
                Axis::Vertical => &[Axis::Vertical],
                Axis::Horizontal => &[Axis::Horizontal],
            },
            handle: None,
            contain: false,
        }
    }

    /// The page holds where it is scrolled, to bring a row into view or go
    /// back to the top.
    pub fn track_scroll(mut self, handle: &ScrollHandle) -> Self {
        self.handle = Some(handle.clone());
        self
    }

    /// It keeps every turn of the wheel while it has more to show, even
    /// past its end ([`keeps_wheel`]): a pick list's own scroll.
    pub fn contain(mut self) -> Self {
        self.contain = true;
        self
    }
}

impl Styled for Scroll {
    fn style(&mut self) -> &mut gpui::StyleRefinement {
        self.div.style()
    }
}

impl ParentElement for Scroll {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.div.extend(elements)
    }
}

impl InteractiveElement for Scroll {
    fn interactivity(&mut self) -> &mut gpui::Interactivity {
        self.div.interactivity()
    }
}

impl StatefulInteractiveElement for Scroll {}

impl RenderOnce for Scroll {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle = match self.handle {
            Some(handle) => handle,
            None => window
                .use_keyed_state(self.id.clone(), cx, |_, _| ScrollHandle::new())
                .read(cx)
                .clone(),
        };
        // As the area is resized (a column dragged, the window), the reader
        // keeps their place: the row or paragraph at the top stays there,
        // and an area at its end stays at its end (AH157, ahjo-nwcx.1).
        handle.keep_place();
        let held = held(self.id, window, cx);
        // Last, so it is drawn over the rows; it paints where the area
        // is, wherever its own place among the rows scrolled to.
        self.div
            .track_scroll(&handle)
            .on_scroll(keeps_wheel(handle.clone(), self.axes, self.contain))
            .child(scrollbar(handle, self.axes, held))
    }
}

/// A thumb being dragged: along which edge, and how far into the thumb
/// the press was.
#[derive(Clone, Copy)]
struct Held {
    axis: Axis,
    grab: Pixels,
}

/// The area's grip on its thumb, kept from one frame to the next.
fn held(area: ElementId, window: &mut Window, cx: &mut App) -> super::drag::Held<Held> {
    let key = ElementId::NamedChild(std::sync::Arc::new(area), "thumb".into());
    super::drag::held(key, window, cx)
}

/// What a thumb shows and moves: a scroll area's handle, or what scrolls
/// without one, such as a text area's own text ([`scroll_thumb`]).
pub trait Scrolled: Clone + 'static {
    /// The box shown; the thumb runs along its right and bottom edges.
    fn view(&self, cx: &App) -> Bounds<Pixels>;
    /// How much further it scrolls each way.
    fn most(&self, cx: &App) -> Point<Pixels>;
    /// How far it is scrolled, negative going down or right.
    fn offset(&self, cx: &App) -> Point<Pixels>;
    fn set_offset(&self, offset: Point<Pixels>, cx: &mut App);
}

impl Scrolled for ScrollHandle {
    fn view(&self, _: &App) -> Bounds<Pixels> {
        self.bounds()
    }
    fn most(&self, _: &App) -> Point<Pixels> {
        self.max_offset()
    }
    fn offset(&self, _: &App) -> Point<Pixels> {
        ScrollHandle::offset(self)
    }
    fn set_offset(&self, offset: Point<Pixels>, _: &mut App) {
        ScrollHandle::set_offset(self, offset)
    }
}

/// Scrolls `scrolled` the least that shows `item` (window coordinates,
/// as last drawn) whole with a little room around it, its top when it is taller than the view: a field
/// the keyboard reached below a short form's fold comes up into it.
pub fn reveal(scrolled: &impl Scrolled, item: Bounds<Pixels>, cx: &mut App) {
    let at = scrolled.offset(cx);
    // Room around it, for a field's border and padding outside its text.
    let item = item.dilate(px(8.));
    let y = revealed(scrolled.view(cx), item, at.y, scrolled.most(cx).y);
    if y != at.y {
        scrolled.set_offset(point(at.x, y), cx);
    }
}

/// [`reveal`]'s offset: `y` moved by the least that brings `item` into
/// `view`, within `0` and `-most`.
fn revealed(view: Bounds<Pixels>, item: Bounds<Pixels>, y: Pixels, most: Pixels) -> Pixels {
    let below = (item.bottom() - view.bottom()).max(px(0.));
    let above = (view.top() - (item.top() - below)).max(px(0.));
    (y - below + above).clamp(-most, px(0.))
}

/// The thumb [`scroll`] draws, for what scrolls by its own means: at the
/// right edge of `scrolled`'s view, dragged, paging toward a press in its
/// track, and nothing while it fits. `id` keeps its grip from one frame to
/// the next. Put it last among the children, so it is drawn on top.
pub fn scroll_thumb(
    scrolled: impl Scrolled,
    id: impl Into<ElementId>,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let held = held(id.into(), window, cx);
    scrollbar(scrolled, &[Axis::Vertical], held)
}

fn scrollbar(
    handle: impl Scrolled,
    axes: &'static [Axis],
    held: super::drag::Held<Held>,
) -> impl IntoElement {
    let measured = handle.clone();
    canvas(
        // Where the area is this frame is read once: the strip along each
        // edge a press takes for the thumb (not the rows' beneath it) and
        // the thumb drawn in it come from the same reading, so what is
        // seen is what a press takes.
        move |_, window, cx| {
            let (view, most, offset) = (measured.view(cx), measured.most(cx), measured.offset(cx));
            (axes.iter())
                .filter_map(|axis| {
                    let track = track(*axis, view, most)?;
                    let thumb = thumb(*axis, view, most, offset)?;
                    let hitbox = window.insert_hitbox(track, HitboxBehavior::Normal);
                    Some((*axis, view, thumb, hitbox))
                })
                .collect::<Vec<_>>()
        },
        move |_, tracks, window, cx| {
            let dim = theme(cx).dim;
            let grabbed = held.state(cx);
            for (axis, view, thumb, hitbox) in tracks {
                let lit = hitbox.is_hovered(window) || grabbed.is_some_and(|h| h.axis == axis);
                let colour = crate::theme::alpha(dim, if lit { 0.9 } else { 0.55 });
                window.paint_quad(fill(thumb, colour).corner_radii(px(SCROLLBAR_W / 2.)));
                window.set_cursor_style(CursorStyle::Arrow, &hitbox);
                // A press on the strip is the thumb's even where something
                // stands over it without hiding it, as a grip on the edge
                // beside it does: marked in the capture phase, before any
                // bubble listener acts, which a grip yields to
                // ([`super::kit::grip`]). What hides the
                // strip (a popup, a cover) leaves it unhovered.
                let marked = hitbox.clone();
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, _| {
                    if phase == DispatchPhase::Capture
                        && e.button == MouseButton::Left
                        && marked.is_hovered(window)
                    {
                        window.prevent_default();
                    }
                });
                let (handle, held) = (handle.clone(), held.clone());
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble
                        || e.button != MouseButton::Left
                        || !hitbox.is_hovered(window)
                    {
                        return;
                    }
                    cx.stop_propagation();
                    let at = along(axis, e.position);
                    let (start, end) =
                        (along(axis, thumb.origin), along(axis, thumb.bottom_right()));
                    if (start..end).contains(&at) {
                        let grab = at - start;
                        held.start(Held { axis, grab }, e.position, window, cx);
                    } else {
                        // A page toward the press, as a desktop's track does.
                        let page = extent(axis, view.size);
                        let by = if at < start { page } else { -page };
                        let now = along(axis, handle.offset(cx));
                        scroll_to(&handle, axis, now + by, cx);
                        window.refresh();
                    }
                });
            }
            // While held, the drag is the window's, so the pointer may
            // leave the thin strip.
            let handle = handle.clone();
            held.follow(
                window,
                move |grip, at, _, cx| {
                    let (view, most) = (handle.view(cx), handle.most(cx));
                    let Some(thumb) = thumb(grip.axis, view, most, handle.offset(cx)) else {
                        return;
                    };
                    let room = extent(grip.axis, view.size) - extent(grip.axis, thumb.size);
                    if room <= px(0.) {
                        return;
                    }
                    let start = along(grip.axis, at) - along(grip.axis, view.origin) - grip.grab;
                    let share = (start / room).clamp(0., 1.);
                    scroll_to(&handle, grip.axis, -along(grip.axis, most) * share, cx);
                },
                |_, _, _, _| {},
            );
        },
    )
    // No room of its own where the rows start, so it adds nothing to what
    // the area measures: across the area, it would make every padded area
    // scroll by its padding.
    .absolute()
    .size_0()
}

/// A point's part along `axis`.
fn along(axis: Axis, p: Point<Pixels>) -> Pixels {
    match axis {
        Axis::Vertical => p.y,
        Axis::Horizontal => p.x,
    }
}

/// A size's length along `axis`.
fn extent(axis: Axis, size: gpui::Size<Pixels>) -> Pixels {
    match axis {
        Axis::Vertical => size.height,
        Axis::Horizontal => size.width,
    }
}

/// Scrolls along `axis` to `offset` (negative going down or right), within
/// what the area scrolls, leaving the other axis where it is.
fn scroll_to(handle: &impl Scrolled, axis: Axis, offset: Pixels, cx: &mut App) {
    let most = along(axis, handle.most(cx));
    let offset = offset.clamp(-most, px(0.));
    let mut now = handle.offset(cx);
    match axis {
        Axis::Vertical => now.y = offset,
        Axis::Horizontal => now.x = offset,
    }
    handle.set_offset(now, cx);
}

const SCROLLBAR_W: f32 = 4.;
const SCROLLBAR_LEAST: f32 = 24.;

/// The strip along `axis` that a press takes for the thumb, while the area
/// scrolls `most` further along it.
fn track(axis: Axis, view: Bounds<Pixels>, most: Point<Pixels>) -> Option<Bounds<Pixels>> {
    if along(axis, most) <= px(0.5) {
        return None;
    }
    let hit = px(size::THUMB_HIT);
    Some(match axis {
        Axis::Vertical => Bounds::new(
            point(view.right() - hit, view.top()),
            gpui::size(hit, view.size.height),
        ),
        Axis::Horizontal => Bounds::new(
            point(view.left(), view.bottom() - hit),
            gpui::size(view.size.width, hit),
        ),
    })
}

/// The thumb of what is shown in `view` along `axis`, which scrolls `most`
/// further, now scrolled by `offset` (negative going down or right).
fn thumb(
    axis: Axis,
    view: Bounds<Pixels>,
    most: Point<Pixels>,
    offset: Point<Pixels>,
) -> Option<Bounds<Pixels>> {
    let (len, most, offset) = match axis {
        Axis::Vertical => (view.size.height, most.y, offset.y),
        Axis::Horizontal => (view.size.width, most.x, offset.x),
    };
    if most <= px(0.5) || len <= px(0.) {
        return None;
    }
    let long = (len * (len / (len + most)))
        .max(px(SCROLLBAR_LEAST))
        .min(len);
    let start = (len - long) * ((-offset).clamp(px(0.), most) / most);
    let edge = px(SCROLLBAR_W + 2.);
    Some(match axis {
        Axis::Vertical => Bounds::new(
            point(view.right() - edge, view.top() + start),
            gpui::size(px(SCROLLBAR_W), long),
        ),
        Axis::Horizontal => Bounds::new(
            point(view.left() + start, view.bottom() - edge),
            gpui::size(long, px(SCROLLBAR_W)),
        ),
    })
}

/// The page: the list beside the detail, filling the page's area.
pub fn page(t: &Theme, list: impl IntoElement, detail: impl IntoElement) -> Div {
    div().size_full().flex().bg(t.bg).child(list).child(detail)
}

/// The list column: [`size::LIST`] wide, its head on top, its rows under
/// it scrolling. `id` names its scroll.
pub fn list(t: &Theme, id: impl Into<ElementId>, head: Div, rows: impl IntoElement) -> Div {
    list_frame(t, head, scrolling(id, rows))
}

/// The list column around a body that scrolls itself, such as a uniform
/// list of many rows.
pub fn list_frame(t: &Theme, head: Div, body: impl IntoElement) -> Div {
    frame(t, size::LIST, head, body)
}

/// A list whose rows are sentences rather than names (work items, search
/// results), around a body that scrolls itself: [`size::LIST_WIDE`] wide
/// where the page has the room. In a narrow page the detail wins: the list
/// takes a third of it at most, and never less than [`size::LIST`].
pub fn list_wide_frame(t: &Theme, head: Div, body: impl IntoElement) -> Div {
    frame(t, size::LIST_WIDE, head, body)
        .max_w(relative(1. / 3.))
        .min_w(px(size::LIST))
}

fn scrolling(id: impl Into<ElementId>, rows: impl IntoElement) -> Scroll {
    scroll(id).flex_1().child(rows)
}

fn frame(t: &Theme, width: f32, head: Div, body: impl IntoElement) -> Div {
    div()
        .w(px(width))
        .flex_none()
        .h_full()
        .flex()
        .flex_col()
        .bg(t.surface)
        .border_r_1()
        .border_color(t.divider)
        .child(head)
        .child(
            div()
                .flex_1()
                .min_h_0()
                .py(px(size::ROW_INSET))
                .flex()
                .flex_col()
                .child(body),
        )
}

/// The detail column: its head on top, its body under it scrolling. The
/// body is [`size::READING`] at most, starting at the detail's left; the
/// head spans the detail, so a detail's actions stand at its right edge on
/// every page, however wide the body. `id` names its scroll.
pub fn detail(t: &Theme, id: impl Into<ElementId>, head: Div, body: impl IntoElement) -> Div {
    reading(t, head, scroll(id), body)
}

/// [`detail`] whose body uses the detail's whole width: for what is
/// read as lines that are long by nature (paths, addresses), not prose.
pub fn detail_wide(t: &Theme, id: impl Into<ElementId>, head: Div, body: impl IntoElement) -> Div {
    framed(t, Some(head), scroll(id), body, None)
}

/// [`detail`] whose scroll the page holds, to go back to the top or to a
/// heading.
pub fn detail_scrolled(
    t: &Theme,
    id: impl Into<ElementId>,
    held: &ScrollHandle,
    head: Div,
    body: impl IntoElement,
) -> Div {
    reading(t, head, scroll(id).track_scroll(held), body)
}

/// [`detail_wide`] whose scroll the page holds, to bring a part into view
/// ([`reveal`]).
pub fn detail_wide_scrolled(
    t: &Theme,
    id: impl Into<ElementId>,
    held: &ScrollHandle,
    head: Div,
    body: impl IntoElement,
) -> Div {
    framed(t, Some(head), scroll(id).track_scroll(held), body, None)
}

/// [`detail`] with a second column: `body` is what the thing says, kept to
/// a reading measure ([`size::MEASURE`]); `aside` is what it stands among
/// (its relations, its runs, its history). Where the detail has room for
/// both, the aside stands beside the body; where it has not, above or
/// below it as `narrow` says. Wrapping does it, so the layout needs no
/// measure of its own and holds at every width. Its scroll is held by the
/// page when it names one.
pub fn detail_beside(
    t: &Theme,
    id: impl Into<ElementId>,
    held: Option<&ScrollHandle>,
    head: Div,
    body: impl IntoElement,
    aside: Option<AnyElement>,
    narrow: Narrow,
) -> Div {
    framed(
        t,
        Some(head),
        held_scroll(id, held),
        beside(body, aside, narrow),
        Some(size::MEASURE + size::ASIDE_GAP + size::ASIDE_MAX),
    )
}

/// [`detail_beside`]'s two columns on their own, for a detail that puts
/// something across its whole width above them.
pub fn beside(body: impl IntoElement, aside: Option<AnyElement>, narrow: Narrow) -> Div {
    let main = div()
        .flex_grow(1.)
        .flex_shrink(1.)
        .flex_basis(px(size::MEASURE_MIN))
        .min_w_0()
        .max_w(px(size::MEASURE))
        .flex()
        .flex_col()
        .gap(px(size::SECTION_GAP))
        .child(body);
    let pair = div().w_full().flex();
    match narrow {
        // Reversed, the aside's line stands above the body's when the two
        // do not fit side by side.
        Narrow::Above => pair.flex_wrap_reverse(),
        Narrow::Below => pair.flex_wrap(),
    }
    .gap(px(size::ASIDE_GAP))
    .child(main)
    .children(aside.map(|aside| {
        div()
            .debug_selector(|| "pane-aside".into())
            .flex_grow(1.)
            .flex_shrink(1.)
            .flex_basis(px(size::ASIDE))
            .min_w_0()
            .max_w(px(size::ASIDE_MAX))
            .flex()
            .flex_col()
            .gap(px(size::SECTION_GAP))
            .child(aside)
    }))
}

/// Where a [`detail_beside`]'s aside goes when the detail is too narrow
/// for it to stand beside the body: above, when it says what to read the
/// body by (what an item is part of and waits on); below, when it is
/// history.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Narrow {
    Above,
    Below,
}

fn reading(t: &Theme, head: Div, scroller: Scroll, body: impl IntoElement) -> Div {
    framed(t, Some(head), scroller, body, Some(size::READING))
}

/// [`detail`] in the window's panel, whose header carries the detail's
/// head ([`crate::panel::PanelView::head`]); its scroll held by the page
/// when it names one.
pub fn panel_detail(
    t: &Theme,
    id: impl Into<ElementId>,
    held: Option<&ScrollHandle>,
    body: impl IntoElement,
) -> Div {
    framed(t, None, held_scroll(id, held), body, Some(size::READING))
}

fn held_scroll(id: impl Into<ElementId>, held: Option<&ScrollHandle>) -> Scroll {
    match held {
        Some(handle) => scroll(id).track_scroll(handle),
        None => scroll(id),
    }
}

/// The detail's head across the detail, over its scrolling body, `widest`
/// at most and starting at the detail's left.
fn framed(
    t: &Theme,
    head: Option<Div>,
    scroller: Scroll,
    body: impl IntoElement,
    widest: Option<f32>,
) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .children(head.map(|head| {
            div()
                .flex_none()
                .w_full()
                .h(px(size::TAB_BAR))
                .border_b_1()
                .border_color(t.divider)
                .child(head.border_0().h_full().w_full().px(px(size::PAD)))
        }))
        .child(
            scroller.flex_1().child(
                div()
                    .w_full()
                    .when_some(widest, |d, w| d.max_w(px(w)))
                    .p(px(size::PAD))
                    .flex()
                    .flex_col()
                    .gap(px(size::SECTION_GAP))
                    .child(body),
            ),
        )
}

/// The detail column around a body that fills it and scrolls itself, such
/// as code or a picture: no reading width, no padding.
pub fn detail_frame(head: Div, body: impl IntoElement) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .child(head)
        .child(div().flex_1().min_h_0().relative().child(body))
}

/// The header line: as high as the tab bar, a rule under it. A list's
/// head comes from [`list_head`]; a detail's holds the thing's [`title`],
/// then [`send`] and its actions. Tab goes from a field in it to its
/// buttons, by the rule of [`frame::tab_key`].
pub fn head(t: &Theme) -> Div {
    let tab = |back: bool, window: &mut Window, cx: &mut App| {
        if frame::tab_on(frame::of(window, cx).as_ref(), back, window, cx) {
            cx.stop_propagation();
        }
    };
    div()
        .capture_action(move |_: &field::Tab, window, cx| tab(false, window, cx))
        .capture_action(move |_: &field::TabBack, window, cx| tab(true, window, cx))
        .flex_none()
        .h(px(size::TAB_BAR))
        .px(px(size::HEAD_PAD))
        .flex()
        .items_center()
        .gap(px(size::HEAD_GAP))
        .border_b_1()
        .border_color(t.divider)
}

/// A list's head, the same on every page: the list's filter on the left,
/// filling, when the list has one, and nothing there when it has not; then
/// the list's actions (at most three [`act`]s) on the right. The tab names
/// the page, so the list's head does not name it again.
pub fn list_head(t: &Theme, filter: Option<AnyElement>) -> Div {
    let left = div().flex_1().min_w_0();
    head(t).child(match filter {
        Some(f) => left.child(f),
        None => left,
    })
}

/// A thing's name in a head: weighted, shortened at its end when it does
/// not fit, the actions after it pushed to the right. Its words select and
/// copy as a [`select::label`](crate::widgets::select::label)'s do.
pub fn title(t: &Theme, text: impl Into<SharedString>) -> Div {
    title_words(t, text)
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
}

/// The same title where it has little room: whole, on as many lines as it
/// takes, in a bar that wraps.
pub fn title_whole(t: &Theme, text: impl Into<SharedString>) -> Div {
    title_words(t, text)
        .flex_none()
        .max_w_full()
        .whitespace_normal()
}

fn title_words(t: &Theme, text: impl Into<SharedString>) -> Div {
    let text: SharedString = text.into();
    let selector = format!("pane-title-{text}");
    div()
        .debug_selector(move || selector)
        .text_size(px(ty::TITLE))
        .font_weight(FontWeight::BOLD)
        .text_color(t.text)
        .child(crate::widgets::select::words(text))
}

/// A decision asked where it is made: `words` with its `acts` at their end,
/// or under them, all together, where the two do not fit on one line.
pub fn asks(
    t: &Theme,
    words: impl Into<SharedString>,
    acts: impl IntoIterator<Item = AnyElement>,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(size::HEAD_GAP))
        .child(
            div()
                .flex_auto()
                .max_w_full()
                .text_color(t.text)
                .child(words.into()),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .max_w_full()
                .gap(px(size::HEAD_GAP))
                .children(acts),
        )
}

/// An action in a head or on a row: words, quiet until hovered. The one
/// primary action of a page uses `kit::button` with `Kind::Primary`.
pub fn act(t: &Theme, id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    crate::widgets::kit::button(t, id, text, crate::widgets::kit::Kind::Quiet)
}

/// The actions of a head that go into its "…" menu when it is narrow,
/// as [`folding`] drew them last. A page keeps one per head and names its
/// actions with `T`, so the menu offers each by what it is.
pub struct Fold<T> {
    drawn: std::rc::Rc<std::cell::RefCell<FoldDrawn<T>>>,
}

struct FoldDrawn<T> {
    /// Where the actions' row stood, and where each action did.
    row: Option<Bounds<Pixels>>,
    acts: Vec<(T, Option<Bounds<Pixels>>)>,
}

impl<T> Default for Fold<T> {
    fn default() -> Self {
        Fold {
            drawn: std::rc::Rc::new(std::cell::RefCell::new(FoldDrawn {
                row: None,
                acts: Vec::new(),
            })),
        }
    }
}

impl<T> Clone for Fold<T> {
    fn clone(&self) -> Self {
        Fold {
            drawn: self.drawn.clone(),
        }
    }
}

impl<T> FoldDrawn<T> {
    /// Whether an action that stands `at` has no room in the row.
    fn is_out(&self, at: Option<Bounds<Pixels>>) -> bool {
        self.row.is_some_and(|row| {
            at.is_none_or(|at| at.top() >= row.bottom() || at.right() > row.right())
        })
    }
}

impl<T: Copy + 'static> Fold<T> {
    /// What had no room in the head as it was last drawn, in its order.
    fn folded(&self) -> Vec<T> {
        let drawn = self.drawn.borrow();
        let out = drawn.acts.iter().filter(|(_, at)| drawn.is_out(*at));
        out.map(|(act, _)| *act).collect()
    }

    /// A head's menu: first, together, what had no room in the head, as
    /// `row` offers each, then a rule and the menu's own `rows`.
    pub fn menu(
        &self,
        row: impl Fn(T) -> crate::menu::MenuRow,
        rows: Vec<crate::menu::MenuRow>,
    ) -> Vec<crate::menu::MenuRow> {
        let mut menu: Vec<_> = self.folded().into_iter().map(row).collect();
        if !menu.is_empty() && !rows.is_empty() {
            menu.push(crate::menu::MenuRow::rule());
        }
        menu.extend(rows);
        menu
    }
}

/// An action of a [`folding`] row, laid out always and drawn only where the
/// row has room for it, so Tab does not stop at one that does not show.
struct Foldable<T> {
    act: AnyElement,
    index: usize,
    drawn: std::rc::Rc<std::cell::RefCell<FoldDrawn<T>>>,
}

impl<T: 'static> IntoElement for Foldable<T> {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl<T: 'static> Element for Foldable<T> {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.act.request_layout(window, cx), ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(slot) = self.drawn.borrow_mut().acts.get_mut(self.index) {
            slot.1 = Some(bounds);
        }
        self.act.prepaint(window, cx);
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if !self.drawn.borrow().is_out(Some(bounds)) {
            self.act.paint(window, cx);
        }
    }
}

/// How much faster [`folding`]'s actions give way than the title beside
/// them: all of them go before the title loses more than a pixel.
const FOLD_FIRST: f32 = 1000.;

/// A head's actions that give way when it is narrow, between the head's
/// [`title`] and what always stays (its primary action and "…"). Each that
/// has no room is left out of the head, the last first, and
/// [`Fold::menu`] offers it in the "…" menu instead: no action's words are
/// cut off at the window's edge. The head lays them out as it places them
/// (a row that wraps, its later lines hidden), so even the first frame at
/// a new width shows only what fits. They give way before the head's
/// title does, down to the title's basis (`flex_basis`): the least of the
/// name a head keeps while it still has actions to fold.
pub fn folding<T: Copy + 'static>(fold: &Fold<T>, acts: Vec<(T, Stateful<Div>)>) -> Div {
    {
        let mut drawn = fold.drawn.borrow_mut();
        drawn.row = None;
        drawn.acts = acts.iter().map(|(act, _)| (*act, None)).collect();
    }
    let at = fold.drawn.clone();
    let mut line = div()
        .relative()
        .min_w_0()
        // Narrowing takes from these, until all are gone, before the title.
        .flex_shrink(FOLD_FIRST)
        // Each action brings its gap before it, so a line with none shown
        // takes no room from the head, not even the head's gap.
        .ml(px(-size::HEAD_GAP))
        .h_full()
        .overflow_hidden()
        .flex()
        .flex_wrap()
        .justify_end()
        .content_start()
        .child(
            canvas(
                move |bounds, _, _| at.borrow_mut().row = Some(bounds),
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        // Nothing on the line but this, so even the first action wraps
        // away when it alone has no room.
        .child(div().flex_none().w_0().h_full());
    for (index, (_, act)) in acts.into_iter().enumerate() {
        line = line.child(
            div()
                .flex_none()
                .h_full()
                .ml(px(size::HEAD_GAP))
                .flex()
                .items_center()
                .child(Foldable {
                    act: act.into_any_element(),
                    index,
                    drawn: fold.drawn.clone(),
                }),
        );
    }
    line
}

/// Send: hands `reference` to a session (the focused one, as Send to
/// Session aims) through [`Ask::Send`]. The same words in the same place
/// on every page: last before a head's own actions, or at a row's end.
/// The page stays shown, with Send in the panel beside it.
pub fn send(t: &Theme, id: impl Into<ElementId>, host: &Host, reference: String) -> Stateful<Div> {
    let host = host.clone();
    act(t, id, "Send to session")
        .tooltip(crate::widgets::kit::tip("Send it to a session"))
        .on_click(move |_, _, cx| ask_send(&host, reference.clone(), cx))
}

/// What [`send`] does when clicked, for the same act in a menu.
pub fn ask_send(host: &Host, reference: String, cx: &mut gpui::App) {
    let ask = Ask::Send {
        reference,
        target: None,
    };
    if let Err(e) = host.ask(ask, cx) {
        host.report(Status::failure(format!("Not sent: {}", e.message)), cx);
    }
}

/// A group's label in a list, or a section's over part of a detail: the
/// theme's group label ([`crate::widgets::kit::group_label`]).
pub fn label(t: &Theme, text: impl Into<SharedString>) -> Div {
    // Standing on its foot, the label keeps its own height where a list
    // gives its row a fixed one.
    div()
        .flex_none()
        .flex()
        .items_end()
        .px(px(size::ROW_PAD))
        .pt(px(size::LABEL_TOP))
        .pb(px(size::LABEL_BOTTOM))
        .child(crate::widgets::kit::group_label(t, text))
}

/// A section of a detail: its [`label`] over its parts.
pub fn section(t: &Theme, title: impl Into<SharedString>) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .child(label(t, title).px_0().pt_0())
}

/// A tile: one thing among others of its kind (a run, a result), on the
/// raised surface with a hairline edge and the kit's corners, its lines in
/// a column. `asks` marks the one that waits on the user, edged and tinted
/// in the attention colour. Put a [`row`] or [`pick_row`] in it to make it
/// a link; lay several out with [`grid`] or one under another.
pub fn tile(t: &Theme, asks: bool) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .bg(if asks { t.needs_soft() } else { t.surface })
        .border_1()
        .border_color(if asks { t.needs } else { t.divider })
        .rounded(px(size::RADIUS))
}

/// Columns of equal width across `room` (the width the grid stands in):
/// as many as fit at `least` wide each, at most `most`, never fewer than
/// one; `items` fill them row by row, and a short row (or a grid of
/// fewer items than columns) keeps the columns' width rather than
/// stretching. Each item is a column of its own, such as a heading over
/// its [`tile`]s.
pub fn grid(room: f32, least: f32, most: usize, items: Vec<AnyElement>) -> Div {
    let count = ((room / least).floor() as usize).clamp(1, most.max(1));
    let mut grid = div().flex().flex_col().gap(px(size::SECTION_GAP));
    let mut items = items.into_iter().peekable();
    while items.peek().is_some() {
        let mut line = div().flex().gap(px(size::SECTION_GAP));
        let mut filled = 0;
        for item in items.by_ref().take(count) {
            line = line.child(div().min_w_0().flex_1().child(item));
            filled += 1;
        }
        for _ in filled..count {
            line = line.child(div().flex_1());
        }
        grid = grid.child(line);
    }
    grid
}

/// [`grid`]'s columns for items of differing heights, such as cards of
/// rows: as many columns as fit at `least` wide each across `room`, at
/// most `most`, and each item, in order, goes to the column that is
/// shortest so far by its `weight` (its rows, say), so the columns end
/// near one another. Items keep their order down each column.
pub fn columns(room: f32, least: f32, most: usize, items: Vec<(f32, AnyElement)>) -> Div {
    let count = ((room / least).floor() as usize).clamp(1, most.max(1));
    let mut heights = vec![0f32; count];
    let mut cols: Vec<Vec<AnyElement>> = (0..count).map(|_| Vec::new()).collect();
    for (weight, item) in items {
        let shortest = (0..count)
            .min_by(|a, b| heights[*a].total_cmp(&heights[*b]))
            .unwrap_or(0);
        heights[shortest] += weight;
        cols[shortest].push(item);
    }
    div()
        .w_full()
        .flex()
        .items_start()
        .gap(px(size::SECTION_GAP))
        .children(cols.into_iter().map(|col| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(size::SECTION_GAP))
                .children(col)
        }))
}

/// One row of a list: [`size::ROW`] high, inset from the list's sides. The
/// chosen one on a quiet fill with its name in weight; never a strip or a
/// bar. Give it a [`cell`] for the name and [`meta`] for what follows.
pub fn row(t: &Theme, id: impl Into<ElementId>, chosen: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .min_h(px(size::ROW))
        .mx(px(size::ROW_INSET))
        .px(px(size::ROW_PAD - size::ROW_INSET))
        .flex()
        .items_center()
        .gap(px(size::HEAD_GAP))
        .rounded(px(size::RADIUS))
        .cursor_pointer()
        .text_color(if chosen { t.text } else { t.text2 })
        .when(chosen, |d| d.bg(t.raised).font_weight(FontWeight::SEMIBOLD))
        .hover(|d| d.bg(t.accent_soft()))
}

/// [`row`] in a pick list ([`crate::widgets::pick`]): the same row,
/// known by `key`, lit by the pointer's motion or the keys with the pick
/// list's fill and no hover tint of its own, and taken by a click.
pub fn pick_row<K: Clone + PartialEq + std::hash::Hash + 'static>(
    t: &Theme,
    rows: &crate::widgets::pick::Rows<K>,
    key: K,
) -> Stateful<Div> {
    let lit = rows.is_lit(&key);
    rows.row(key)
        .flex_none()
        .min_h(px(size::ROW))
        .mx(px(size::ROW_INSET))
        .px(px(size::ROW_PAD - size::ROW_INSET))
        .flex()
        .items_center()
        .gap(px(size::HEAD_GAP))
        .rounded(px(size::RADIUS))
        .text_color(if lit { t.text } else { t.text2 })
}

/// A row's or a table cell's words: one line, shortened at the end, taking
/// the room left.
pub fn cell(text: impl Into<SharedString>) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .child(text.into())
}

/// What follows a row's name: small, in `colour` (dim unless it is a state
/// that needs the user), never shrinking.
pub fn meta(t: &Theme, text: impl Into<SharedString>, colour: Option<Hsla>) -> Div {
    div()
        .flex_none()
        .text_size(px(size::SMALL))
        .text_color(colour.unwrap_or(t.dim))
        .child(text.into())
}

/// A table column: its label and its width, fixed in pixels or sharing
/// what is left with the other filling columns.
#[derive(Clone, Copy)]
pub struct Col {
    pub label: &'static str,
    /// Pixels, or `None` to fill.
    pub width: Option<f32>,
}

impl Col {
    pub const fn fixed(label: &'static str, px: f32) -> Self {
        Self {
            label,
            width: Some(px),
        }
    }
    pub const fn fill(label: &'static str) -> Self {
        Self { label, width: None }
    }
}

fn sized(d: Div, w: Option<f32>) -> Div {
    match w {
        Some(w) => d.flex_none().w(px(w)),
        None => d.flex_1().min_w_0(),
    }
}

/// A table: the column labels on a line of their own, then `rows`, each
/// from [`table_row`]. No frame around it and no inset of its own, so its
/// first column lines up under its section's label; rules between rows.
pub fn table(t: &Theme, cols: &[Col], rows: Vec<AnyElement>) -> Div {
    let mut head = div()
        .flex()
        .items_center()
        .gap(px(size::HEAD_GAP))
        .h(px(size::ROW))
        .border_b_1()
        .border_color(t.divider)
        .text_size(px(size::SMALL))
        .text_color(t.dim);
    for c in cols {
        head =
            head.child(sized(div().overflow_hidden().whitespace_nowrap(), c.width).child(c.label));
    }
    div().w_full().flex().flex_col().child(head).children(rows)
}

/// A table's row: one cell per column, in the table's widths.
pub fn table_row(t: &Theme, cols: &[Col], cells: Vec<AnyElement>) -> Div {
    let mut r = div()
        .flex()
        .items_center()
        .gap(px(size::HEAD_GAP))
        .min_h(px(size::ROW))
        .border_b_1()
        .border_color(t.rule());
    for (c, cell) in cols.iter().zip(cells) {
        r = r.child(sized(div().overflow_hidden(), c.width).child(cell));
    }
    r
}

/// A named line in a detail: the name in its column, the value after it.
/// A value that wraps keeps its name on its first line; the name column
/// gives way to the value in a narrow detail.
pub fn line(t: &Theme, name: impl Into<SharedString>, value: impl IntoElement) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(size::HEAD_GAP))
        .child(
            div()
                .w(relative(NAME_SHARE))
                .max_w(px(size::NAME_COL))
                .flex_none()
                .min_h(px(size::ROW))
                .flex()
                .items_center()
                .text_color(t.text2)
                // A name longer than its column wraps instead of running
                // under the value (a narrow or zoomed window).
                .child(div().w_full().child(name.into())),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .min_h(px(size::ROW))
                .flex()
                .items_center()
                .child(div().w_full().child(value)),
        )
}

/// The most of a narrow line its name takes.
pub const NAME_SHARE: f32 = 0.3;

/// An empty list or detail, or one still loading: one short line in the
/// reading face, and the action that fills it if there is one.
pub fn empty(t: &Theme, words: impl Into<SharedString>, action: Option<AnyElement>) -> Div {
    let words: SharedString = words.into();
    let selector = format!("empty-{words}");
    div()
        .debug_selector(move || selector)
        .w_full()
        .p(px(size::PAD))
        .flex()
        .flex_col()
        .items_start()
        .gap(px(size::HEAD_GAP))
        .child(
            div()
                .font_family(t.ty.reading)
                .text_size(px(t.ty.read))
                .text_color(t.text2)
                .child(crate::widgets::select::label(words.clone(), words)),
        )
        .children(action)
}

/// The theme's raven, over an empty place.
pub fn raven(t: &Theme) -> gpui::Img {
    img(t.art.empty.clone())
        .flex_none()
        .size(px(art::EMPTY))
        .opacity(t.art.empty_show)
}

/// A whole detail with nothing in it (nothing chosen, nothing yet): the
/// theme's raven over its words, in the middle of the room, and the action
/// that fills it. In a room too small for the picture, the words alone.
pub fn vacant(t: &Theme, words: impl Into<SharedString>, action: Option<AnyElement>) -> Div {
    let words: SharedString = words.into();
    let selector = format!("empty-{words}");
    div()
        .debug_selector(move || selector)
        .size_full()
        .min_h(px(art::EMPTY_ROOM))
        .p(px(size::PAD))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(size::SECTION_GAP))
        .child(raven(t))
        .child(
            div()
                .max_w(px(size::NOTICE))
                .text_center()
                .font_family(t.ty.reading)
                .text_size(px(ty::EMPTY))
                .text_color(t.text2)
                .child(crate::widgets::select::label(words.clone(), words)),
        )
        .children(action)
}

/// A name shortened in its middle to `chars`, so both its start and its
/// end (a path's file) still read: `ahjo-own…/src/main.rs`.
pub fn middle(text: &str, chars: usize) -> String {
    let n = text.chars().count();
    if n <= chars || chars < 3 {
        return text.to_string();
    }
    let keep = chars - 1;
    let head = keep / 2;
    let tail = keep - head;
    let start: String = text.chars().take(head).collect();
    let end: String = text.chars().skip(n - tail).collect();
    format!("{start}…{end}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reveal_scrolls_the_least_that_shows_the_item() {
        let view = Bounds::new(point(px(0.), px(100.)), gpui::size(px(200.), px(300.)));
        let at =
            |top: f32, h: f32| Bounds::new(point(px(0.), px(top)), gpui::size(px(200.), px(h)));
        let most = px(500.);
        assert_eq!(
            revealed(view, at(150., 30.), px(-20.), most),
            px(-20.),
            "in view"
        );
        assert_eq!(
            revealed(view, at(420., 30.), px(0.), most),
            px(-50.),
            "below"
        );
        assert_eq!(
            revealed(view, at(80., 30.), px(-60.), most),
            px(-40.),
            "above"
        );
        assert_eq!(
            revealed(view, at(350., 400.), px(0.), most),
            px(-250.),
            "taller: its top"
        );
        assert_eq!(
            revealed(view, at(1000., 30.), px(0.), most),
            px(-500.),
            "no further than it goes"
        );
    }

    #[test]
    fn the_thumb_shows_the_share_shown_and_where() {
        let view = Bounds::new(point(px(0.), px(100.)), gpui::size(px(200.), px(400.)));
        let down = |most: f32, at: f32| {
            thumb(
                Axis::Vertical,
                view,
                point(px(0.), px(most)),
                point(px(0.), px(at)),
            )
        };
        assert_eq!(down(0., 0.), None, "a list that fits has none");
        let top = down(400., 0.).unwrap();
        assert_eq!((top.top(), top.size.height), (px(100.), px(200.)));
        let end = down(400., -400.).unwrap();
        assert_eq!(end.bottom(), px(500.));
        let long = down(40_000., -20_000.).unwrap();
        assert_eq!(
            long.size.height,
            px(SCROLLBAR_LEAST),
            "a long list's thumb stays findable"
        );
        let across = thumb(
            Axis::Horizontal,
            view,
            point(px(200.), px(0.)),
            point(px(-200.), px(0.)),
        )
        .unwrap();
        assert_eq!(
            (across.right(), across.size.width),
            (px(200.), px(100.)),
            "a strip's thumb runs along its bottom"
        );
    }

    /// A column of 2000 px in a 400 px scroll area, its scroll held by the
    /// test, with a row beneath that counts the presses it gets.
    struct Column {
        handle: ScrollHandle,
        row_presses: std::rc::Rc<std::cell::Cell<usize>>,
    }

    impl Render for Column {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            let presses = self.row_presses.clone();
            div().size_full().child(
                scroll("column")
                    .track_scroll(&self.handle)
                    .w(px(200.))
                    .h(px(400.))
                    .child(
                        div()
                            .id("row")
                            .flex_none()
                            .w_full()
                            .h(px(2000.))
                            .on_mouse_down(MouseButton::Left, move |_, _, _| {
                                presses.set(presses.get() + 1)
                            }),
                    ),
            )
        }
    }

    #[gpui::test]
    fn the_thumb_drags_and_the_track_pages(cx: &mut gpui::TestAppContext) {
        use gpui::Modifiers;
        cx.update(|cx| cx.set_global(crate::theme::Theme::default()));
        let handle = ScrollHandle::new();
        let presses = std::rc::Rc::new(std::cell::Cell::new(0));
        let (_, cx) = cx.add_window_view(|_, _| Column {
            handle: handle.clone(),
            row_presses: presses.clone(),
        });
        cx.run_until_parked();
        let y = |handle: &ScrollHandle| f32::from(handle.offset().y);
        assert_eq!(handle.max_offset().y, px(1600.));
        // The thumb is 80 px of the 400 at the top, 4 px from the edge.
        let edge = px(197.);
        let none = Modifiers::default();
        cx.simulate_mouse_down(point(edge, px(10.)), MouseButton::Left, none);
        cx.simulate_mouse_move(point(edge, px(170.)), MouseButton::Left, none);
        cx.run_until_parked();
        // 160 px of the thumb's 320 px of travel: half of what scrolls.
        assert_eq!(y(&handle), -800.);
        cx.simulate_mouse_move(point(px(20.), px(900.)), MouseButton::Left, none);
        cx.run_until_parked();
        assert_eq!(y(&handle), -1600., "held past the end, it stops there");
        cx.simulate_mouse_up(point(px(20.), px(900.)), MouseButton::Left, none);
        cx.simulate_mouse_move(point(edge, px(10.)), None, none);
        cx.run_until_parked();
        assert_eq!(y(&handle), -1600., "let go, it stays");
        // Above the thumb, now at the bottom, the track pages up once.
        cx.simulate_mouse_down(point(edge, px(10.)), MouseButton::Left, none);
        cx.simulate_mouse_up(point(edge, px(10.)), MouseButton::Left, none);
        cx.run_until_parked();
        assert_eq!(y(&handle), -1200.);
        assert_eq!(presses.get(), 0, "the rows never got the thumb's presses");
        cx.simulate_mouse_down(point(px(20.), px(10.)), MouseButton::Left, none);
        assert_eq!(
            presses.get(),
            1,
            "away from the edge, the press is the row's"
        );
    }

    /// A list that scrolls inside a form that scrolls too, as the
    /// launcher's folders do in its fields.
    struct Nested {
        outer: ScrollHandle,
        inner: ScrollHandle,
        inner_rows: f32,
        contain: bool,
    }

    impl Render for Nested {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div().size_full().child(
                scroll("form")
                    .track_scroll(&self.outer)
                    .w(px(200.))
                    .h(px(400.))
                    .child(
                        scroll("list")
                            .track_scroll(&self.inner)
                            .when(self.contain, |s| s.contain())
                            .flex_none()
                            .h(px(100.))
                            .child(div().flex_none().h(px(self.inner_rows))),
                    )
                    .child(div().flex_none().h(px(2000.))),
            )
        }
    }

    /// The wheel moves the innermost area under the pointer that can move
    /// with it, alone; past its end, or over an area that shows all it
    /// holds, the area around it moves. A pick list's area keeps even a
    /// turn past its end (ahjo-1b8b.3).
    #[gpui::test]
    fn the_wheel_moves_only_the_innermost_area_that_scrolls(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(crate::theme::Theme::default()));
        let (outer, inner) = (ScrollHandle::new(), ScrollHandle::new());
        let (view, cx) = cx.add_window_view(|_, _| Nested {
            outer: outer.clone(),
            inner: inner.clone(),
            inner_rows: 300.,
            contain: false,
        });
        cx.run_until_parked();
        let wheel = |cx: &mut gpui::VisualTestContext, dy: f32| {
            cx.simulate_event(gpui::ScrollEvent {
                position: point(px(50.), px(50.)),
                delta: gpui::ScrollDelta::Pixels(point(px(0.), px(dy))),
                ..Default::default()
            });
            cx.run_until_parked();
        };
        wheel(cx, -150.);
        assert_eq!(inner.offset().y, px(-150.), "the list moved");
        assert_eq!(outer.offset().y, px(0.), "the form stayed");
        wheel(cx, -150.);
        assert_eq!(inner.offset().y, px(-200.), "at its end");
        assert_eq!(
            outer.offset().y,
            px(0.),
            "the turn that brought the list to its end was the list's"
        );
        wheel(cx, -150.);
        assert_eq!(inner.offset().y, px(-200.), "still at its end");
        assert_eq!(
            outer.offset().y,
            px(-150.),
            "a turn past the list's end moves the form"
        );
        // The list moved up with the form, from under the pointer.
        wheel(cx, 150.);
        assert_eq!(outer.offset().y, px(0.), "the form moves back");
        view.update(cx, |v, cx| {
            v.contain = true;
            cx.notify();
        });
        cx.run_until_parked();
        wheel(cx, -300.);
        assert_eq!(
            outer.offset().y,
            px(0.),
            "a list that contains the wheel keeps a turn past its end"
        );
        view.update(cx, |v, cx| {
            v.contain = false;
            v.inner_rows = 50.;
            cx.notify();
        });
        cx.run_until_parked();
        wheel(cx, -150.);
        assert_eq!(
            outer.offset().y,
            px(-150.),
            "a list that fits lets the form scroll"
        );
    }

    use super::middle;

    #[test]
    fn a_long_name_keeps_its_start_and_end() {
        assert_eq!(middle("short", 10), "short");
        assert_eq!(middle("abcdefghij", 7), "abc…hij");
        assert_eq!(
            middle("/home/me/project/src/main.rs", 15).chars().count(),
            15
        );
        assert!(middle("/home/me/project/src/main.rs", 15).ends_with("main.rs"));
    }
}

#[cfg(test)]
mod keeps_place {
    //! A scroll area resized keeps the reader's place (AH157 Q2,
    //! ahjo-nwcx.1).
    use super::*;
    use gpui::{Context, size as sz};
    use std::cell::Cell;
    use std::rc::Rc;

    /// Paragraphs that wrap, in a scroll area `width` wide.
    struct Reading {
        width: Rc<Cell<f32>>,
        pad: f32,
        scroll: ScrollHandle,
    }

    impl Render for Reading {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let words = "the quick brown fox jumps over the lazy dog ".repeat(6);
            div().size_full().flex().child(
                div()
                    .w(px(self.width.get()))
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(
                        scroll("reading")
                            .track_scroll(&self.scroll)
                            .flex_1()
                            .p(px(self.pad))
                            .children(
                                (0..40).map(|n| div().pb(px(10.)).child(format!("{n}: {words}"))),
                            ),
                    ),
            )
        }
    }

    fn open(
        cx: &mut gpui::TestAppContext,
    ) -> (Rc<Cell<f32>>, ScrollHandle, &mut gpui::VisualTestContext) {
        open_padded(12., cx)
    }

    fn open_padded(
        pad: f32,
        cx: &mut gpui::TestAppContext,
    ) -> (Rc<Cell<f32>>, ScrollHandle, &mut gpui::VisualTestContext) {
        cx.update(|cx| cx.set_global(crate::theme::Theme::default()));
        let width = Rc::new(Cell::new(600.));
        let scroll = ScrollHandle::new();
        let (w, s) = (width.clone(), scroll.clone());
        let (_, cx) = cx.add_window_view(move |_, _| Reading {
            width: w,
            pad,
            scroll: s,
        });
        cx.simulate_resize(sz(px(900.), px(500.)));
        cx.run_until_parked();
        (width, scroll, cx)
    }

    fn redraw(cx: &mut gpui::VisualTestContext) {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }

    /// Where paragraph `n` stands below the view's top, as a share of it.
    fn at_top(scroll: &ScrollHandle, n: usize) -> f32 {
        let b = scroll.bounds_for_item(n).expect("laid out");
        let top = scroll.bounds().top() - scroll.offset().y;
        (top - b.top()) / b.size.height
    }

    #[gpui::test]
    fn a_narrowed_area_keeps_the_paragraph_at_its_top(cx: &mut gpui::TestAppContext) {
        let (width, scroll, cx) = open(cx);
        // A third of the way into paragraph 20.
        let b = scroll.bounds_for_item(20).unwrap();
        let y = scroll.bounds().top() - b.top() - b.size.height / 3.;
        scroll.set_offset(point(px(0.), y));
        redraw(cx);
        assert_eq!(scroll.top_item(), 20);
        let before = at_top(&scroll, 20);
        for w in [300., 800., 450.] {
            width.set(w);
            redraw(cx);
            assert_eq!(
                scroll.top_item(),
                20,
                "at {w}: the same paragraph at the top"
            );
            assert!(
                (at_top(&scroll, 20) - before).abs() < 0.01,
                "at {w}: as far into it as before"
            );
        }
    }

    #[gpui::test]
    fn an_area_at_its_end_stays_at_its_end(cx: &mut gpui::TestAppContext) {
        let (width, scroll, cx) = open(cx);
        assert!(scroll.max_offset().y > px(0.), "it scrolls");
        scroll.set_offset(point(px(0.), -scroll.max_offset().y));
        redraw(cx);
        let wide = scroll.max_offset().y;
        for w in [300., 800.] {
            width.set(w);
            redraw(cx);
            assert_ne!(scroll.max_offset().y, wide, "at {w}: it reflowed");
            assert_eq!(
                scroll.offset().y,
                -scroll.max_offset().y,
                "at {w}: the end in view"
            );
        }
        // A shorter window too: the end stays in view.
        cx.simulate_resize(sz(px(900.), px(300.)));
        cx.run_until_parked();
        assert_eq!(
            scroll.offset().y,
            -scroll.max_offset().y,
            "shorter: the end in view"
        );
    }

    /// A column folded to nothing and opened again shows what it showed.
    #[gpui::test]
    fn an_area_folded_to_nothing_comes_back_to_its_place(cx: &mut gpui::TestAppContext) {
        let (width, scroll, cx) = open_padded(0., cx);
        let b = scroll.bounds_for_item(20).unwrap();
        let y = scroll.bounds().top() - b.top() - b.size.height / 3.;
        scroll.set_offset(point(px(0.), y));
        redraw(cx);
        let before = at_top(&scroll, 20);
        width.set(0.);
        redraw(cx);
        assert_eq!(scroll.bounds().size.width, px(0.), "folded to nothing");
        width.set(600.);
        redraw(cx);
        assert_eq!(scroll.top_item(), 20);
        assert!((at_top(&scroll, 20) - before).abs() < 0.01);
    }

    /// A long list, its rows all one height.
    struct Rows(UniformListScrollHandle);

    impl Render for Rows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(
                long_list("rows", 200, &self.0, |range, _, _| {
                    range
                        .map(|n| div().h(px(20.)).child(format!("row {n}")))
                        .collect()
                })
                .size_full(),
            )
        }
    }

    #[gpui::test]
    fn a_long_list_keeps_its_end_or_its_top_row(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(crate::theme::Theme::default()));
        let handle = UniformListScrollHandle::new();
        let h = handle.clone();
        let (_, cx) = cx.add_window_view(move |_, _| Rows(h));
        let base = handle.0.borrow().base_handle.clone();
        cx.simulate_resize(sz(px(400.), px(500.)));
        cx.run_until_parked();
        base.set_offset(point(px(0.), -base.max_offset().y));
        redraw(cx);
        for height in [300., 600., 200.] {
            cx.simulate_resize(sz(px(400.), px(height)));
            cx.run_until_parked();
            assert_eq!(base.max_offset().y, px(200. * 20. - height));
            assert_eq!(
                base.offset().y,
                -base.max_offset().y,
                "at {height}: the end"
            );
        }
        base.set_offset(point(px(0.), px(-1010.)));
        redraw(cx);
        cx.simulate_resize(sz(px(300.), px(400.)));
        cx.run_until_parked();
        assert_eq!(base.offset().y, px(-1010.), "the same row at the top");
        // A row asked for as the list at its end resizes is shown.
        base.set_offset(point(px(0.), -base.max_offset().y));
        redraw(cx);
        handle.scroll_to_item(5, gpui::ScrollStrategy::Top);
        cx.simulate_resize(sz(px(300.), px(200.)));
        cx.run_until_parked();
        assert_eq!(base.offset().y, px(-100.), "row 5 at the top");
    }

    #[gpui::test]
    fn an_area_at_its_top_stays_at_its_top(cx: &mut gpui::TestAppContext) {
        let (width, scroll, cx) = open(cx);
        width.set(300.);
        redraw(cx);
        assert_eq!(scroll.offset().y, px(0.));
    }

    /// The top in the area's padding, above the first paragraph: the same
    /// sliver of padding shows after it reflows.
    #[gpui::test]
    fn a_top_in_the_padding_stays_in_the_padding(cx: &mut gpui::TestAppContext) {
        let (width, scroll, cx) = open(cx);
        scroll.set_offset(point(px(0.), px(-5.)));
        redraw(cx);
        width.set(300.);
        redraw(cx);
        assert_eq!(scroll.offset().y, px(-5.));
    }

    /// A page asking for a row in the frame the area resizes gets it.
    #[gpui::test]
    fn a_row_asked_for_while_resizing_wins(cx: &mut gpui::TestAppContext) {
        let (width, scroll, cx) = open(cx);
        let b = scroll.bounds_for_item(20).unwrap();
        scroll.set_offset(point(px(0.), scroll.bounds().top() - b.top()));
        redraw(cx);
        width.set(300.);
        scroll.scroll_to_top_of_item(5);
        redraw(cx);
        assert_eq!(scroll.top_item(), 5);
    }

    /// A page with a head: a field, two actions that fold, and "…".
    struct Headed {
        focus: FocusHandle,
        search: gpui::Entity<field::TextField>,
        frame: gpui::Entity<crate::frame::AppFrame>,
        fold: Fold<&'static str>,
        pressed: Vec<&'static str>,
        /// Enter as the page itself hears it.
        entered: usize,
    }

    impl gpui::Render for Headed {
        fn render(
            &mut self,
            window: &mut Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            let t = theme(cx).clone();
            let over = frame::over_window(&self.frame, window, cx);
            let act = |name: &'static str| {
                act(&t, name, name)
                    .debug_selector(move || name.into())
                    .on_click(cx.listener(move |page, _, _, _| page.pressed.push(name)))
            };
            let acts = ["one", "two"].map(|name| (name, act(name)));
            let more = act("more");
            div()
                .track_focus(&self.focus)
                .size_full()
                .on_key_down(cx.listener(|page, e: &gpui::KeyDownEvent, window, cx| {
                    page.entered += usize::from(e.keystroke.key == "enter");
                    crate::frame::tab_key(&page.frame, e, window, cx);
                }))
                .child(
                    head(&t)
                        .child(div().w(px(100.)).flex_none().child(self.search.clone()))
                        .child(folding(&self.fold, acts.into()))
                        .child(more),
                )
                .children(over)
        }
    }

    #[gpui::test]
    fn tab_reaches_every_button_a_head_shows_and_none_it_folds(cx: &mut gpui::TestAppContext) {
        use gpui::Focusable;
        cx.update(|cx| {
            cx.set_global(Theme::default());
            field::bind_keys(cx);
        });
        let (page, cx) = cx.add_window_view(|_, cx| Headed {
            focus: cx.focus_handle(),
            search: cx.new(|cx| field::TextField::new(cx, "Find")),
            frame: cx.new(|_| Default::default()),
            fold: Fold::default(),
            pressed: vec![],
            entered: 0,
        });
        let start = |cx: &mut gpui::VisualTestContext| {
            page.update_in(cx, |page, window, cx| {
                page.pressed.clear();
                window.focus(&page.focus, cx);
            });
            cx.run_until_parked();
        };
        let press = |cx: &mut gpui::VisualTestContext, key: &'static str| {
            cx.simulate_keystrokes(key);
            let keystroke = gpui::Keystroke::parse(key).unwrap();
            cx.simulate_event(gpui::KeyUpEvent { keystroke });
            cx.run_until_parked();
        };
        let pressed =
            |cx: &mut gpui::VisualTestContext| page.read_with(cx, |p, _| p.pressed.clone());

        cx.simulate_resize(gpui::size(px(800.), px(300.)));
        start(cx);
        // Through the field, which hears Tab itself, to each in turn.
        for key in ["tab", "tab", "enter", "tab", "space", "tab", "enter"] {
            press(cx, key);
        }
        assert_eq!(pressed(cx), ["one", "two", "more"]);
        press(cx, "shift-tab");
        press(cx, "enter");
        assert_eq!(pressed(cx).last(), Some(&"two"));
        assert_eq!(page.read_with(cx, |p, _| p.entered), 0, "the button's own");

        // Folded, the two are in the menu alone.
        cx.simulate_resize(gpui::size(px(190.), px(300.)));
        start(cx);
        assert_eq!(page.read_with(cx, |p, _| p.fold.folded()), ["one", "two"]);
        for key in ["tab", "tab", "enter"] {
            press(cx, key);
        }
        assert_eq!(pressed(cx), ["more"]);

        // A click presses it and leaves the keyboard with the page.
        start(cx);
        let at = cx.debug_bounds("more").unwrap().center();
        cx.simulate_click(at, gpui::Modifiers::none());
        assert_eq!(pressed(cx), ["more"]);
        assert!(page.update_in(cx, |p, window, _| p.focus.is_focused(window)));

        // With something open over the page, Tab leaves neither the page
        // nor a field in its head.
        page.update_in(cx, |page, window, cx| {
            let search = page.search.read(cx).focus_handle(cx);
            window.focus(&search, cx);
            let menu = crate::menu::Menu::new(vec![crate::menu::MenuRow::new("Row", |_, _| {})]);
            let popup = crate::popup::Popup::menu(crate::popup::Spot::default(), menu);
            page.frame
                .update(cx, |f, cx| f.open_popup("page", popup, cx));
        });
        cx.run_until_parked();
        for key in ["tab", "shift-tab"] {
            press(cx, key);
            assert!(page.update_in(cx, |p, window, cx| {
                p.search.read(cx).focus_handle(cx).is_focused(window)
            }));
        }
        start(cx);
        press(cx, "tab");
        assert!(page.update_in(cx, |p, window, _| p.focus.is_focused(window)));
    }
}
