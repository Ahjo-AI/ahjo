//! A drag: the pointer held from a press until it is let go, followed
//! across the whole window. The kit's drag for every drag that holds the
//! pointer: a scroll area's thumb, a grip, the terminals' divider and
//! selection, the Relays board and a range of days hold it here; the pin
//! layer still catches its own moves and release. How a drag goes on
//! and ends is decided once: it follows the pointer wherever it goes, a
//! move is the drag's alone, and it ends one way, where the button came up
//! or, when that release never arrived (focus taken away during the drag),
//! where the pointer was last seen. What starts a drag stays the press's
//! own (a double click, the thumb or its track, a slop), and so does what a
//! move means.
//!
//! Each drag once held the pointer by its own copy of this, and the copies
//! differed in what they got right: one followed the pointer after a
//! release the window never heard, another heard the release only over
//! itself and lost a card let go elsewhere. With one ending, every owner
//! writes one end, and one test covers a lost release. A drag that carries
//! a value from one place to another (a session's tag, a file) is a
//! different gesture and stays GPUI's `on_drag` and `on_drop`.
//!
//! What places a press strip (a thumb, a grip, a hitbox a drag starts from)
//! reads where its owner stands in the same frame and draws from that same
//! reading, so what is seen is what a press takes. A text area that kept its
//! box from the frame before broke this (`widgets::field`).

use gpui::{
    App, AppContext, DispatchPhase, ElementId, Entity, MouseButton, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, Window,
};

/// A drag that may be held: what its press knew, kept from one frame to the
/// next under the key it was made with, and where the pointer was last
/// seen.
pub struct Held<D: 'static>(Entity<Option<(D, Point<Pixels>)>>);

impl<D: 'static> Clone for Held<D> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

/// The drag kept under `key`, held or not.
pub fn held<D: Clone + 'static>(
    key: impl Into<ElementId>,
    window: &mut Window,
    cx: &mut App,
) -> Held<D> {
    Held(window.use_keyed_state(key.into(), cx, |_, _| None))
}

impl<D: Clone + 'static> Held<D> {
    /// A drag its owner keeps in its own state, rather than under a key
    /// from one frame to the next.
    pub fn new(cx: &mut App) -> Self {
        Self(cx.new(|_| None))
    }

    /// A press at `at` holds the pointer, with what the drag needs to know
    /// (where it started, the size then). The drag goes on as soon as the
    /// window draws again.
    pub fn start(&self, state: D, at: Point<Pixels>, window: &mut Window, cx: &mut App) {
        self.0.update(cx, |h, _| *h = Some((state, at)));
        window.refresh();
    }

    /// What the press knew, while the drag is held.
    pub fn state(&self, cx: &App) -> Option<D> {
        self.0.read(cx).as_ref().map(|(d, _)| d.clone())
    }

    pub fn is_held(&self, cx: &App) -> bool {
        self.0.read(cx).is_some()
    }

    /// The owner lets go of the drag, which then ends without a word: what
    /// it moved went away (a window's history left while selecting in it).
    pub fn let_go(&self, cx: &mut App) {
        self.0.update(cx, |h, _| *h = None);
    }

    /// Follows the drag through this frame. Call it while painting, every
    /// frame, from what stays drawn while the drag goes on, held or not: a
    /// press may start it and its release come before the window draws
    /// again (a tap on a touchpad), and the release must still be heard.
    /// `moved` hears each move of the pointer, anywhere on the window, and
    /// no one else does; what it changes in the drag is kept for the next
    /// move and the end (how far a card has gone). `ended` hears once where
    /// it ended.
    pub fn follow(
        &self,
        window: &mut Window,
        moved: impl Fn(&mut D, Point<Pixels>, &mut Window, &mut App) + 'static,
        ended: impl Fn(D, Point<Pixels>, &mut Window, &mut App) + 'static,
    ) {
        let ended = std::rc::Rc::new(ended);
        let (moving, lost) = (self.0.clone(), ended.clone());
        // Heard while capturing, before anything drawn over or after the
        // drag's owner, so a move the drag takes reaches no one else.
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture {
                return;
            }
            if e.pressed_button != Some(MouseButton::Left) {
                // The button came up where the window never heard it.
                if let Some((state, last)) = moving.update(cx, |h, _| h.take()) {
                    lost(state, last, window, cx);
                    window.refresh();
                }
                return;
            }
            let Some(mut state) = moving.update(cx, |h, _| {
                h.as_mut().map(|(state, last)| {
                    *last = e.position;
                    state.clone()
                })
            }) else {
                return;
            };
            // Taken out while the move is heard, so `moved` may read or let
            // go of this drag; kept only if it is still held after.
            moved(&mut state, e.position, window, cx);
            moving.update(cx, |h, _| {
                if let Some((held, _)) = h {
                    *held = state;
                }
            });
            cx.stop_propagation();
            window.refresh();
        });
        let release = self.0.clone();
        window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || e.button != MouseButton::Left {
                return;
            }
            if let Some((state, _)) = release.update(cx, |h, _| h.take()) {
                ended(state, e.position, window, cx);
                window.refresh();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, Render, TestAppContext, canvas, div, point, prelude::*, px};
    use std::{cell::RefCell, rc::Rc};

    /// A 100 px square that starts a drag, beside a row that counts the
    /// moves it hears; what the drag heard is written down.
    struct Square {
        heard: Rc<RefCell<Vec<String>>>,
        row_moves: Rc<RefCell<usize>>,
    }

    impl Render for Square {
        fn render(
            &mut self,
            window: &mut Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            let held = held::<f32>("square", window, cx);
            let (start, follow) = (held.clone(), held);
            let (moves, ends) = (self.heard.clone(), self.heard.clone());
            let row = self.row_moves.clone();
            div()
                .size_full()
                .flex()
                .child(
                    div()
                        .id("square")
                        .size(px(100.))
                        .on_mouse_down(MouseButton::Left, move |e, window, cx| {
                            start.start(f32::from(e.position.x), e.position, window, cx)
                        })
                        .child(
                            canvas(
                                |_, _, _| (),
                                move |_, _, window, _| {
                                    let (moves, ends) = (moves.clone(), ends.clone());
                                    follow.follow(
                                        window,
                                        move |from, at, _, _| {
                                            moves.borrow_mut().push(format!(
                                                "moved {} from {from}",
                                                f32::from(at.x)
                                            ))
                                        },
                                        move |from, at, _, _| {
                                            ends.borrow_mut().push(format!(
                                                "ended {} from {from}",
                                                f32::from(at.x)
                                            ))
                                        },
                                    )
                                },
                            )
                            .absolute()
                            .size_0(),
                        ),
                )
                .child(
                    div()
                        .id("row")
                        .w(px(300.))
                        .h(px(100.))
                        .on_mouse_move(move |_, _, _| *row.borrow_mut() += 1),
                )
        }
    }

    type Heard = Rc<RefCell<Vec<String>>>;

    fn square(
        cx: &mut TestAppContext,
    ) -> (Heard, Rc<RefCell<usize>>, &mut gpui::VisualTestContext) {
        let heard = Rc::new(RefCell::new(vec![]));
        let row_moves = Rc::new(RefCell::new(0));
        let (_, cx) = cx.add_window_view(|_, _| Square {
            heard: heard.clone(),
            row_moves: row_moves.clone(),
        });
        cx.run_until_parked();
        (heard, row_moves, cx)
    }

    /// Held, the drag follows the pointer off what started it and over
    /// what lies beside, which hears none of it, and ends where the button
    /// comes up.
    #[gpui::test]
    fn a_drag_follows_the_pointer_across_the_window_and_ends_at_the_release(
        cx: &mut TestAppContext,
    ) {
        let (heard, row_moves, cx) = square(cx);
        let none = Modifiers::none();
        // No frame is drawn between the press, the move and the release.
        cx.simulate_mouse_down(point(px(10.), px(10.)), MouseButton::Left, none);
        cx.simulate_mouse_move(point(px(250.), px(50.)), MouseButton::Left, none);
        cx.simulate_mouse_up(point(px(260.), px(50.)), MouseButton::Left, none);
        cx.simulate_mouse_move(point(px(270.), px(50.)), None, none);
        cx.run_until_parked();
        assert_eq!(
            *heard.borrow(),
            ["moved 250 from 10", "ended 260 from 10"],
            "once let go, the drag hears nothing more"
        );
        assert_eq!(
            *row_moves.borrow(),
            1,
            "the row heard only the move after the release"
        );
    }

    /// A release the window never heard ends the drag once, where the
    /// pointer was last seen held, as soon as a move shows the button up.
    #[gpui::test]
    fn a_lost_release_ends_the_drag_where_it_was_last_seen(cx: &mut TestAppContext) {
        let (heard, _, cx) = square(cx);
        let none = Modifiers::none();
        cx.simulate_mouse_down(point(px(10.), px(10.)), MouseButton::Left, none);
        cx.run_until_parked();
        cx.simulate_mouse_move(point(px(80.), px(50.)), MouseButton::Left, none);
        cx.run_until_parked();
        cx.simulate_mouse_move(point(px(200.), px(50.)), None, none);
        cx.simulate_mouse_move(point(px(210.), px(50.)), None, none);
        cx.run_until_parked();
        assert_eq!(*heard.borrow(), ["moved 80 from 10", "ended 80 from 10"]);
    }
}
