//! The grip: the edge the user drags to size what it edges (a panel, a
//! list, an answer), and the one place that says what a drag of it chooses.
//! Its owner says how large the thing is drawn, what size was chosen for it
//! and how far it goes ([`Sizing`]), and keeps what it is handed. A chosen
//! size is not always the one drawn, as a small window may have room for
//! less, so a press, or a drag that changes nothing the user sees, leaves it
//! as it was. A double click unchooses it.

use super::kit::second_press;
use crate::theme::{Theme, size};
use gpui::{App, ElementId, SharedString, Window, div, prelude::*, px};

/// Which edge of what it sizes a grip stands on. Dragged away from what it
/// sizes, it widens it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    /// The top edge of what stands at the bottom (an answer under its
    /// question): dragged up, it grows taller.
    Top,
    /// The bottom edge of what grows downward (a field among others in a
    /// column): dragged down, it grows taller.
    Bottom,
}

/// The width of what an upright edge sizes, or the height of what a lying
/// one does.
#[derive(Clone, Copy, Debug)]
pub struct Sizing {
    /// As it is drawn: where a drag starts.
    pub drawn: f32,
    /// As the user chose it; `None` while it has its first size.
    pub kept: Option<f32>,
    /// The least and the most it is dragged to now. Where it is drawn
    /// outside them, as a small window may have it, it is not dragged
    /// further out of them, nor made to jump into them.
    pub range: (f32, f32),
}

impl Sizing {
    /// Whether a drag has anywhere to take the edge.
    fn can_move(&self) -> bool {
        let (least, most) = self.range;
        self.drawn - least >= 1. || most - self.drawn >= 1.
    }

    /// The size chosen with the edge dragged `by` outwards.
    fn dragged(&self, by: f32) -> Option<f32> {
        let (least, most) = self.range;
        let to = (self.drawn + by).clamp(least.min(self.drawn), most.max(self.drawn));
        // The pointer back where it began, or the edge held at its end.
        let is_as_before = by.abs() < 1. || (to - self.drawn).abs() < 1.;
        if is_as_before { self.kept } else { Some(to) }
    }
}

/// What the press on a grip knew.
#[derive(Clone, Copy)]
struct Press {
    from: f32,
    sizing: Sizing,
    has_moved: bool,
}

/// The one grip for an edge dragged to size what it edges. An edge that can
/// go neither way offers nothing, and a press on it does nothing. One that
/// can is lit along the edge while hovered or held, and caught half
/// [`size::GRIP_HIT`] on one side of the edge only. A scroll area's thumb
/// runs along its right and bottom edges, so the grip is caught right of an
/// upright edge and below a lying one: along a thumb beside the edge, the
/// pointer finds the thumb or the grip, never both, and the grip reaches no
/// further over its neighbour than a centred grip would.
///
/// It also stops a thumb's strip short of the edge's bottom or right end,
/// where the thumb of an area beyond the edge runs into the corner; its
/// line is still drawn the whole way (ahjo-nwcx.2). Should a grip lie over
/// a thumb elsewhere (an area beyond an upright edge whose bottom is above
/// the edge's), a press on the thumb is the thumb's: the thumb marks it in
/// the capture phase (`prevent_default`) and the grip lets a marked press
/// pass. A handle on a line drawn over a picture, with no thumb beside it,
/// is [`centred`].
///
/// `on` hears the size chosen at each move, and whether to keep it for the
/// next run: once the pointer is let go, wherever on the window that
/// happens, and on a double click, which hands it `None` for the first
/// size. The grip stands absolutely at
/// `edge` of the relative box it is put in: over what lies beyond a right
/// or bottom edge, over the box's own content at a left or top edge. It is drawn
/// after both (deferred). `name` names it and is its debug selector.
pub fn grip(
    t: &Theme,
    name: impl Into<SharedString>,
    edge: Edge,
    sizing: Sizing,
    window: &mut Window,
    cx: &mut App,
    on: impl Fn(Option<f32>, bool, &mut Window, &mut App) + 'static,
) -> gpui::Deferred {
    gpui::deferred(within(t, name, edge, sizing, window, cx, on))
}

/// [`grip`] caught [`size::GRIP_HIT`] wide centred on its line, for a
/// handle on a line over what does not scroll (a swipe between two
/// pictures), where both sides are the handle's.
pub fn centred(
    t: &Theme,
    name: impl Into<SharedString>,
    edge: Edge,
    sizing: Sizing,
    window: &mut Window,
    cx: &mut App,
    on: impl Fn(Option<f32>, bool, &mut Window, &mut App) + 'static,
) -> gpui::Deferred {
    let half = size::GRIP_HIT / 2.;
    let caught = Caught {
        back: half,
        past: half,
        short: 0.,
    };
    gpui::deferred(caught.grip(t, name.into(), edge, sizing, window, cx, on))
}

/// [`grip`] on what scrolls with a page: it is drawn in its place among
/// the rest and not over it, so that it is cut off where its scroll area
/// ends and catches no press there. Put it last in its box.
pub fn within(
    t: &Theme,
    name: impl Into<SharedString>,
    edge: Edge,
    sizing: Sizing,
    window: &mut Window,
    cx: &mut App,
    on: impl Fn(Option<f32>, bool, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let caught = Caught {
        back: 0.,
        past: size::GRIP_HIT / 2.,
        short: size::THUMB_HIT,
    };
    caught.grip(t, name.into(), edge, sizing, window, cx, on)
}

/// Where a grip is caught: from `back` left of (or above) its edge to `past`
/// right of (or below) it, whichever side of it the box is, and not in the
/// last `short` of its length.
struct Caught {
    back: f32,
    past: f32,
    short: f32,
}

impl Caught {
    #[allow(clippy::too_many_arguments)]
    fn grip(
        self,
        t: &Theme,
        name: SharedString,
        edge: Edge,
        sizing: Sizing,
        window: &mut Window,
        cx: &mut App,
        on: impl Fn(Option<f32>, bool, &mut Window, &mut App) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        let id = ElementId::Name(name.clone());
        let held = super::drag::held::<Press>(id.clone(), window, cx);
        let is_held = held.is_held(cx);
        let on = std::rc::Rc::new(on);
        // A side edge sizes a width along x; a lying edge a height along y.
        let across = matches!(edge, Edge::Top | Edge::Bottom);
        let along = move |p: gpui::Point<gpui::Pixels>| f32::from(if across { p.y } else { p.x });
        let dragged = move |press: &Press, at| {
            let moved = along(at) - press.from;
            let is_outwards = matches!(edge, Edge::Right | Edge::Bottom);
            press
                .sizing
                .dragged(if is_outwards { moved } else { -moved })
        };
        let (press, follow) = (held.clone(), held);
        let (on_moving, on_release, on_reset) = (on.clone(), on.clone(), on);
        // The zone starts `back` before the edge; the line is centred on it.
        let Self { back, past, short } = self;
        let line = div()
            .absolute()
            .when(!across, |d| {
                d.w(px(size::GRIP))
                    .top_0()
                    .bottom(px(-short))
                    .left(px(back - size::GRIP / 2.))
            })
            .when(across, |d| {
                d.h(px(size::GRIP))
                    .left_0()
                    .right(px(-short))
                    .top(px(back - size::GRIP / 2.))
            })
            .group_hover("grip", |d| d.bg(t.accent_soft()))
            .when(is_held, |d| d.bg(t.accent_soft()));
        let zone = div()
            .id(id)
            .debug_selector(move || name.to_string())
            .absolute()
            .when(!across, |d| d.top_0().bottom(px(short)).w(px(back + past)))
            .when(across, |d| d.left_0().right(px(short)).h(px(back + past)))
            .when(edge == Edge::Top, |d| d.top(px(-back)))
            .when(edge == Edge::Bottom, |d| d.bottom(px(-past)))
            .when(edge == Edge::Left, |d| d.left(px(-back)))
            .when(edge == Edge::Right, |d| d.right(px(-past)));
        if !sizing.can_move() && !is_held {
            // The press is the edge's still: what lies under it would take
            // the keyboard from where he writes.
            return zone.on_mouse_down(gpui::MouseButton::Left, |_, window, cx| {
                if !window.default_prevented() {
                    cx.stop_propagation();
                }
            });
        }
        zone.group("grip")
            .when(!across, |d| d.cursor_col_resize())
            .when(across, |d| d.cursor_row_resize())
            .child(line)
            .on_mouse_down(gpui::MouseButton::Left, move |e, window, cx| {
                // A thumb under the grip marked the press as its own.
                if window.default_prevented() {
                    return;
                }
                cx.stop_propagation();
                if second_press(e) {
                    on_reset(None, true, window, cx);
                    window.refresh();
                    return;
                }
                let pressed = Press {
                    from: along(e.position),
                    sizing,
                    has_moved: false,
                };
                press.start(pressed, e.position, window, cx);
            })
            // The drag and its release are the window's while held, so the
            // pointer may leave the thin edge without a cover over the window;
            // a release the window never heard keeps the size last shown.
            .child(
                gpui::canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        let (on_moving, on_release) = (on_moving.clone(), on_release.clone());
                        follow.follow(
                            window,
                            move |press, at, window, cx| {
                                press.has_moved = true;
                                on_moving(dragged(press, at), false, window, cx)
                            },
                            move |press, at, window, cx| {
                                let to = dragged(&press, at);
                                if press.has_moved || to != press.sizing.kept {
                                    on_release(to, true, window, cx)
                                }
                            },
                        );
                    },
                )
                .absolute()
                .size_full(),
            )
    }
}

#[cfg(test)]
mod what_a_drag_chooses {
    //! What its owner hears of a grip, when the window has room for what
    //! was chosen and when it has not.
    use super::*;
    use gpui::{Context, Modifiers, MouseButton, TestAppContext, VisualTestContext, point};
    use std::{cell::RefCell, rc::Rc};

    /// A list, 200 wide until dragged, in a window that has room for `room`.
    struct List {
        kept: Option<f32>,
        room: f32,
        /// Each size it heard it is to keep.
        heard: Rc<RefCell<Vec<Option<f32>>>>,
    }

    impl Render for List {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let drawn = self.kept.map_or(200., |kept| kept.min(self.room));
            let sizing = Sizing {
                drawn,
                kept: self.kept,
                range: (150., self.room),
            };
            let keeps = cx.processor(|list: &mut Self, (size, keep), _, cx| {
                list.kept = size;
                if keep {
                    list.heard.borrow_mut().push(size);
                }
                cx.notify();
            });
            let on = move |size, keep, window: &mut Window, cx: &mut App| {
                keeps((size, keep), window, cx)
            };
            let t = Theme::default();
            let grip = grip(&t, "grip", Edge::Right, sizing, window, cx, on);
            div().relative().w(px(drawn)).h_full().child(grip)
        }
    }

    /// The list with `kept` chosen and `room`, pressed on its edge, dragged
    /// by each of `by` in turn and let go: what it was told to keep.
    fn dragged(
        kept: Option<f32>,
        room: f32,
        by: &[f32],
        cx: &mut TestAppContext,
    ) -> Vec<Option<f32>> {
        let (heard, from, cx) = open(kept, room, cx);
        let none = Modifiers::none();
        let to = |by: f32| from + point(px(by), px(0.));
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        for by in by {
            cx.simulate_mouse_move(to(*by), MouseButton::Left, none);
        }
        let end = to(by.last().copied().unwrap_or(0.));
        cx.simulate_mouse_up(end, MouseButton::Left, none);
        cx.run_until_parked();
        heard.take()
    }

    type Heard = Rc<RefCell<Vec<Option<f32>>>>;

    fn open(
        kept: Option<f32>,
        room: f32,
        cx: &mut TestAppContext,
    ) -> (Heard, gpui::Point<gpui::Pixels>, &mut VisualTestContext) {
        cx.update(|cx| cx.set_global(Theme::default()));
        let heard = Heard::default();
        let hears = heard.clone();
        let (_, cx) = cx.add_window_view(|_, _| List {
            kept,
            room,
            heard: hears,
        });
        cx.run_until_parked();
        let at = cx.debug_bounds("grip").expect("drawn").center();
        (heard, at, cx)
    }

    #[gpui::test]
    fn a_press_says_nothing(cx: &mut TestAppContext) {
        assert_eq!(dragged(None, 900., &[], cx), []);
        assert_eq!(dragged(Some(600.), 400., &[], cx), []);
    }

    #[gpui::test]
    fn a_drag_chooses_a_size_in_its_range(cx: &mut TestAppContext) {
        assert_eq!(dragged(None, 900., &[20., 50.], cx), [Some(250.)]);
        assert_eq!(dragged(None, 900., &[-120.], cx), [Some(150.)]);
        assert_eq!(dragged(Some(600.), 400., &[-50.], cx), [Some(350.)]);
    }

    #[gpui::test]
    fn a_drag_that_changes_nothing_seen_keeps_what_was_chosen(cx: &mut TestAppContext) {
        assert_eq!(dragged(None, 900., &[50., 0.], cx), [None]);
        // Small for what was chosen: out past the room, and back.
        assert_eq!(dragged(Some(600.), 400., &[80.], cx), [Some(600.)]);
        assert_eq!(dragged(Some(600.), 400., &[-80., 0.], cx), [Some(600.)]);
        // Drawn under its least: it can go neither way, and hears nothing.
        for by in [0.5, 30., -30., 90.] {
            assert_eq!(dragged(Some(600.), 100., &[by], cx), [], "{by}");
        }
        // Its first size over its most.
        assert_eq!(dragged(None, 195., &[30.], cx), [None]);
    }

    #[gpui::test]
    fn a_double_click_gives_back_the_first_size(cx: &mut TestAppContext) {
        let (heard, position, cx) = open(Some(600.), 400., cx);
        for click_count in [1, 2] {
            let (button, modifiers) = (MouseButton::Left, Modifiers::none());
            cx.simulate_event(gpui::MouseDownEvent {
                position,
                button,
                modifiers,
                click_count,
                first_mouse: false,
            });
            cx.simulate_mouse_up(position, button, modifiers);
        }
        assert_eq!(heard.take(), [None]);
    }
}

#[cfg(test)]
mod beside_a_thumb {
    //! A grip on an edge beside a scroll area's thumb: a press on the
    //! thumb scrolls, and a press on the grip's own side sizes (ahjo-nwcx).
    use super::*;
    use crate::widgets::pane;
    use gpui::{
        Context, Modifiers, MouseButton, Pixels, Point, ScrollHandle, Window, point, size as sz,
    };
    use std::cell::Cell;
    use std::rc::Rc;

    /// A column `width` wide with a grip on `edge`, beside or under an
    /// area that scrolls toward the edge.
    struct Edged {
        edge: Edge,
        width: Rc<Cell<f32>>,
        scroll: ScrollHandle,
        /// What scrolls under a lying edge, its thumb starting at the edge.
        answer: ScrollHandle,
        /// How far above the edge's end the area beyond it ends.
        foot: f32,
        /// Presses heard outside the sized column, as a selection that
        /// clears on a press elsewhere hears them.
        outside: Rc<Cell<usize>>,
    }

    fn rows() -> impl Iterator<Item = gpui::Div> {
        (0..60).map(|n| div().h(px(20.)).w(px(900.)).child(format!("row {n}")))
    }

    impl Render for Edged {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::default();
            let width = self.width.clone();
            let w = width.get();
            let grip = grip(
                &t,
                "grip",
                self.edge,
                Sizing {
                    drawn: w,
                    kept: Some(w),
                    range: (50., 500.),
                },
                window,
                cx,
                move |w, _, _, _| width.set(w.unwrap_or(200.)),
            );
            let area = |both: bool| {
                let s = if both {
                    pane::scroll_both("area")
                } else {
                    pane::scroll("area")
                };
                s.track_scroll(&self.scroll)
                    .debug_selector(|| "area".into())
                    .children(rows())
            };
            match self.edge {
                // The column sized is the one that scrolls, on the left.
                Edge::Right => div()
                    .size_full()
                    .flex()
                    .child(
                        div()
                            .relative()
                            .w(px(w))
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(area(false).flex_1())
                            .child(grip),
                    )
                    .child({
                        let outside = self.outside.clone();
                        // What lies beyond pans along its bottom, a line
                        // above the edge's end or right at it.
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .pb(px(self.foot))
                            .on_mouse_down_out(move |_, _, _| outside.set(outside.get() + 1))
                            .child(
                                pane::scroll_both("answer")
                                    .track_scroll(&self.answer)
                                    .debug_selector(|| "answer".into())
                                    .flex_1()
                                    .children(rows()),
                            )
                    }),
                // A panel on the right; what scrolls is beside it.
                Edge::Left => div()
                    .size_full()
                    .flex()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(area(false).flex_1()),
                    )
                    .child(div().relative().w(px(w)).h_full().child(grip)),
                Edge::Bottom => div()
                    .size_full()
                    .child(div().relative().h(px(w)).w_full().child(grip)),
                // An answer under what scrolls both ways above it.
                Edge::Top => div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .child(area(true).flex_1()),
                    )
                    .child(
                        div()
                            .relative()
                            .h(px(w))
                            .w_full()
                            .flex()
                            .flex_col()
                            .child(
                                pane::scroll("answer")
                                    .track_scroll(&self.answer)
                                    .debug_selector(|| "answer".into())
                                    .flex_1()
                                    .children(rows()),
                            )
                            .child(grip),
                    ),
            }
        }
    }

    fn drag(cx: &mut gpui::VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) {
        let none = Modifiers::none();
        cx.simulate_mouse_move(from, None, none);
        cx.run_until_parked();
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        cx.run_until_parked();
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        cx.run_until_parked();
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        cx.run_until_parked();
    }

    fn open(
        edge: Edge,
        cx: &mut gpui::TestAppContext,
    ) -> (Rc<Cell<f32>>, ScrollHandle, &mut gpui::VisualTestContext) {
        let (width, scroll, _, _, cx) = open_all(edge, 0., cx);
        (width, scroll, cx)
    }

    #[allow(clippy::type_complexity)]
    fn open_all(
        edge: Edge,
        foot: f32,
        cx: &mut gpui::TestAppContext,
    ) -> (
        Rc<Cell<f32>>,
        ScrollHandle,
        ScrollHandle,
        Rc<Cell<usize>>,
        &mut gpui::VisualTestContext,
    ) {
        cx.update(|cx| cx.set_global(Theme::default()));
        let width = Rc::new(Cell::new(200.));
        let (scroll, answer) = (ScrollHandle::new(), ScrollHandle::new());
        let outside = Rc::new(Cell::new(0));
        let (w, s, a, o) = (
            width.clone(),
            scroll.clone(),
            answer.clone(),
            outside.clone(),
        );
        let (_, cx) = cx.add_window_view(move |_, _| Edged {
            edge,
            width: w,
            scroll: s,
            answer: a,
            foot,
            outside: o,
        });
        cx.simulate_resize(sz(px(800.), px(600.)));
        cx.run_until_parked();
        (width, scroll, answer, outside, cx)
    }

    /// Upright edges: the thumb of the area left of the edge runs along
    /// it. A press on the thumb drags the rows; a press just right of the
    /// edge drags the edge.
    #[gpui::test]
    fn an_upright_edge_leaves_the_thumb_beside_it_to_the_thumb(cx: &mut gpui::TestAppContext) {
        for edge in [Edge::Right, Edge::Left] {
            let (width, scroll, cx) = open(edge, cx);
            let area = cx.debug_bounds("area").expect("drawn");
            // The thumb stands 2 to 6 px in from the area's right edge.
            let on_thumb = point(area.right() - px(4.), area.top() + px(10.));
            drag(cx, on_thumb, on_thumb + point(px(0.), px(200.)));
            assert!(scroll.offset().y < px(0.), "{edge:?}: the thumb scrolled");
            assert_eq!(width.get(), 200., "{edge:?}: the edge stayed");
            // Where the pointer finds the grip (its cursor, its light),
            // it never finds the thumb's strip.
            let caught = cx.debug_bounds("grip").expect("drawn");
            assert!(
                caught.left() >= area.right(),
                "{edge:?}: the grip is caught right of the edge, clear of the thumb"
            );
            let on_grip = point(area.right() + px(4.), area.center().y);
            drag(cx, on_grip, on_grip + point(px(40.), px(0.)));
            assert_ne!(width.get(), 200., "{edge:?}: the grip sized");
        }
    }

    /// A lying edge: the thumb along the bottom of the area above it. A
    /// press on the thumb pans; a press just below the edge drags it.
    #[gpui::test]
    fn a_lying_edge_leaves_the_thumb_above_it_to_the_thumb(cx: &mut gpui::TestAppContext) {
        let (width, scroll, cx) = open(Edge::Top, cx);
        let area = cx.debug_bounds("area").expect("drawn");
        let on_thumb = point(area.left() + px(100.), area.bottom() - px(4.));
        drag(cx, on_thumb, on_thumb + point(px(200.), px(0.)));
        assert!(scroll.offset().x < px(0.), "the thumb panned");
        assert_eq!(width.get(), 200., "the edge stayed");
        let caught = cx.debug_bounds("grip").expect("drawn");
        assert!(
            caught.top() >= area.bottom(),
            "the grip is caught below the edge, clear of the thumb"
        );
        let on_grip = point(area.center().x, area.bottom() + px(4.));
        drag(cx, on_grip, on_grip - point(px(0.), px(40.)));
        assert_eq!(width.get(), 240., "the grip sized");
    }

    /// Under what it sizes, the grip is caught below the edge, and dragged
    /// down makes it taller.
    #[gpui::test]
    fn a_bottom_edge_dragged_down_makes_it_taller(cx: &mut gpui::TestAppContext) {
        let (width, _, cx) = open(Edge::Bottom, cx);
        let on_grip = point(px(100.), px(200. + size::GRIP_HIT / 4.));
        drag(cx, on_grip, on_grip + point(px(0.), px(40.)));
        assert_eq!(width.get(), 240.);
    }

    /// A lying edge over an area: the area's thumb starts in the corner at
    /// the edge's right end, which is the thumb's, cursor and light too.
    #[gpui::test]
    fn a_lying_edge_leaves_the_corner_to_the_thumb_below_it(cx: &mut gpui::TestAppContext) {
        let (width, _, answer, _, cx) = open_all(Edge::Top, 0., cx);
        let area = cx.debug_bounds("answer").expect("drawn");
        let caught = cx.debug_bounds("grip").expect("drawn");
        assert_eq!(caught.right(), area.right() - px(size::THUMB_HIT));
        let corner = point(area.right() - px(4.), area.top() + px(6.));
        drag(cx, corner, corner + point(px(0.), px(60.)));
        assert!(answer.offset().y < px(0.), "the thumb scrolled");
        assert_eq!(width.get(), 200., "the edge stayed");
    }

    /// An upright edge beside an area that pans: the area's lower thumb
    /// starts in the corner at the edge's foot, which is the thumb's.
    #[gpui::test]
    fn an_upright_edge_leaves_the_corner_to_the_thumb_beyond_it(cx: &mut gpui::TestAppContext) {
        let (width, _, answer, _, cx) = open_all(Edge::Right, 0., cx);
        let area = cx.debug_bounds("answer").expect("drawn");
        let caught = cx.debug_bounds("grip").expect("drawn");
        assert_eq!(caught.bottom(), area.bottom() - px(size::THUMB_HIT));
        let corner = point(area.left() + px(6.), area.bottom() - px(4.));
        drag(cx, corner, corner + point(px(60.), px(0.)));
        assert!(answer.offset().x < px(0.), "the thumb panned");
        assert_eq!(width.get(), 200., "the edge stayed");
    }

    /// Where a grip still lies over a thumb (an area that ends above the
    /// edge's foot), a press there is the thumb's.
    #[gpui::test]
    fn a_thumb_under_a_grip_keeps_its_press(cx: &mut gpui::TestAppContext) {
        let (width, _, answer, _, cx) = open_all(Edge::Right, 30., cx);
        let area = cx.debug_bounds("answer").expect("drawn");
        let under_grip = point(area.left() + px(6.), area.bottom() - px(4.));
        let caught = cx.debug_bounds("grip").expect("drawn");
        assert!(caught.contains(&under_grip), "the grip lies over it");
        drag(cx, under_grip, under_grip + point(px(60.), px(0.)));
        assert!(answer.offset().x < px(0.), "the thumb panned");
        assert_eq!(width.get(), 200., "the edge stayed");
    }

    /// A press on a thumb is still a press outside what it is outside of:
    /// a selection elsewhere clears as it would for any press.
    #[gpui::test]
    fn a_press_on_a_thumb_is_heard_outside(cx: &mut gpui::TestAppContext) {
        let (_, scroll, _, outside, cx) = open_all(Edge::Right, 0., cx);
        let area = cx.debug_bounds("area").expect("drawn");
        let on_thumb = point(area.right() - px(4.), area.top() + px(10.));
        drag(cx, on_thumb, on_thumb + point(px(0.), px(100.)));
        assert!(scroll.offset().y < px(0.), "the thumb scrolled");
        assert_eq!(outside.get(), 1, "the press was heard outside");
    }
}
