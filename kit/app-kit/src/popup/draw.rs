//! How an open popup is drawn (AH84 Q1): the thing it came from outlined,
//! the popup flush against it ([`super::beside`]) in a plain frame, never
//! larger than the window, over a cover that takes every press outside it.
//! It stands where it will stay from its first frame, with no fade. A menu
//! or a confirm has no close control (Escape or a press outside lets it
//! go); any other popup has one at its top right. What a press outside or
//! the close control does is the stack's ([`crate::frame::ask_close`]); the
//! content (a page's view, or a menu's rows) comes drawn.

use super::{Open, Outside};
use crate::theme::{size, theme};
use crate::widgets::{kit, pane};
use gpui::{
    AnyElement, App, IntoElement, MouseButton, Window, anchored, deferred, div, prelude::*, px,
};
use std::rc::Rc;

/// The room between a close control and its frame's corner.
pub(crate) const CLOSE_INSET: f32 = 2.;

/// What closing from the popup itself does: a press outside it (when it
/// closes on one) or on its close control.
pub(crate) type AskClose = Rc<dyn Fn(&mut Window, &mut App)>;

/// `open` drawn over everything at `priority`, showing `content`, with
/// `record` (what keeps where it was drawn) filling its frame.
pub(crate) fn draw(
    open: &Open,
    content: AnyElement,
    record: impl IntoElement,
    ask_close: AskClose,
    priority: usize,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let id = open.id();
    let viewport = window.viewport_size();
    let t = theme(cx).clone();
    let close = (!open.is_menu()).then(|| {
        let ask = ask_close.clone();
        kit::close(&t, "popup-close", None)
            .m(px(CLOSE_INSET))
            .on_click(move |_, window, cx| ask(window, cx))
    });
    let close_room = if close.is_some() {
        size::CLOSE + 2. * CLOSE_INSET
    } else {
        0.
    };
    // What it came from, outlined in the light (a world's, inside one)
    // while it is open; it takes no press.
    let outline = open.popup.spot.outlined().map(|thing| {
        anchored().position(thing.origin).child(
            div()
                .debug_selector(|| "popup-origin".into())
                .w(thing.size.width)
                .h(thing.size.height)
                .border_1()
                .border_color(t.accent)
                .rounded(px(size::RADIUS)),
        )
    });
    let mut cover = div().absolute().inset_0().occlude();
    if open.popup.outside == Outside::Close {
        for button in [MouseButton::Left, MouseButton::Right] {
            let ask = ask_close.clone();
            // A click that follows a hover is still on the control, not outside.
            let opener = open
                .popup
                .leave
                .as_ref()
                .and_then(|_| open.popup.spot.outlined());
            let origin_click = (button == MouseButton::Left)
                .then(|| open.popup.origin_click.clone())
                .flatten();
            cover = cover.on_mouse_down(button, move |event, window, cx| {
                if !opener.is_some_and(|bounds| bounds.contains(&event.position)) {
                    ask(window, cx);
                } else if let Some(run) = &origin_click {
                    ask(window, cx);
                    run(window, cx);
                }
            });
        }
    }
    if let Some(away) = open.popup.leave.clone() {
        let origin = open.popup.spot.outlined();
        let ask = ask_close.clone();
        cover = cover.on_mouse_move(move |e, window, cx| {
            if origin.is_some_and(|b| b.contains(&e.position)) {
                away.take();
            } else if away.borrow().is_none() {
                let ask = ask.clone();
                away.replace(Some(window.spawn(cx, async move |cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(220))
                        .await;
                    let _ = cx.update(|window, cx| ask(window, cx));
                })));
            }
        });
    }
    deferred(
        cover.children(outline).child(
            super::beside(open.popup.spot, viewport).child(
                // The shell's frame, its content and its close control
                // at the top right, where it stays as the content scrolls.
                kit::panel(&t)
                    .relative()
                    .child(record)
                    .id(id.element("popup-frame"))
                    .debug_selector(|| "popup".into())
                    .occlude()
                    .when_some(open.popup.leave.clone(), |d, away| {
                        d.on_mouse_move(move |_, _, cx| {
                            away.take();
                            cx.stop_propagation();
                        })
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .flex()
                    .items_start()
                    .child(
                        pane::scroll(id.element("popup"))
                            // Never larger than the window it is kept
                            // inside: a drawn popup gives way to it
                            // ([`super::form`] keeps its actions in
                            // view), and anything else taller scrolls
                            // there.
                            .max_w(viewport.width - px(2. * size::POPUP_EDGE + close_room))
                            .max_h(viewport.height - px(2. * size::POPUP_EDGE))
                            .child(content),
                    )
                    .children(close),
            ),
        ),
    )
    .with_priority(priority)
    .into_any_element()
}
