//! A content view in its own window, with the same frame as the app.

use crate::{
    frame::{self, AppFrame, FrameEvent},
    theme::{self, size},
    zoom::{self, Zoom},
};
use ahjo_core::Error;
use gpui::{
    AnyView, App, Bounds, Context, Entity, FocusHandle, IntoElement, KeyDownEvent, Pixels, Render,
    Size, Styled, Subscription, TitlebarOptions, Window, WindowBounds, WindowOptions, div,
    prelude::*, px,
};
use std::{cell::Cell, rc::Rc};

/// The share of its parent's size a window opens at.
const OPENS_AT: f32 = 0.6;

/// Open content in its own window. Closing the parent closes this window.
/// The content handles its own double-click fullscreen gesture; `build`
/// gets the window's own frame, where its popups, menus and toasts stand.
pub fn open(
    title: String,
    parent: &mut Window,
    cx: &mut App,
    build: impl FnOnce(Entity<AppFrame>, &mut Window, &mut App) -> AnyView + 'static,
) -> Result<(), Error> {
    let parent_id = parent.window_handle().window_id();
    let scale = parent.ui_scale();
    // Over its parent and smaller, so where it came from stays in sight
    // until the user moves it.
    let screen = parent.display(cx);
    let bounds = opens_at(parent.bounds(), screen.as_ref().map(|s| s.bounds()));
    let child = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                // Unsaid, Windows takes the main screen, and a size of its
                // own for a place that is not on it.
                display_id: screen.map(|s| s.id()),
                titlebar: Some(TitlebarOptions {
                    title: Some(title.into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
                hold_size(window, bounds.size);
                window.set_ui_scale(scale, cx);
                let frame = cx.new(|_| AppFrame::default());
                let content = build(frame.clone(), window, cx);
                cx.new(|cx| {
                    let focus = cx.focus_handle();
                    frame::keep_keyboard(focus.clone(), window, cx).detach();
                    cx.observe(&frame, |_, _, cx| cx.notify()).detach();
                    cx.subscribe_in(
                        &frame,
                        window,
                        |view: &mut OwnWindow, frame, event, window, cx| {
                            let FrameEvent::Layers { closed } = event;
                            let (frame, closed, focus) =
                                (frame.clone(), closed.clone(), view.focus.clone());
                            window.defer(cx, move |window, cx| {
                                frame::settle(
                                    &frame,
                                    &closed,
                                    &focus,
                                    |_| focus.clone(),
                                    window,
                                    cx,
                                );
                            });
                        },
                    )
                    .detach();
                    if window.focused(cx).is_none() {
                        window.focus(&focus, cx);
                    }
                    OwnWindow {
                        content,
                        frame,
                        focus,
                        wheel: Rc::default(),
                        percent: (scale * 100.).round() as u16,
                        parent_closed: None,
                    }
                })
            },
        )
        .map_err(failed)?;
    let subscription = cx.on_window_closed(move |cx, closed| {
        if closed == parent_id {
            let _ = child.update(cx, |_, window, _| window.remove_window());
        }
    });
    child
        .update(cx, |view, _, _| view.parent_closed = Some(subscription))
        .map_err(failed)
}

/// Where a window opens from a parent at `parent` on `screen`: over its
/// middle, or the screen's when the parent's own is off it, since Windows
/// would then size the window itself.
fn opens_at(parent: Bounds<Pixels>, screen: Option<Bounds<Pixels>>) -> Bounds<Pixels> {
    let middle = match screen {
        Some(screen) if !screen.contains(&parent.center()) => screen.center(),
        _ => parent.center(),
    };
    Bounds::centered_at(middle, parent.size.map(|d| d * OPENS_AT))
}

/// Gives a window just opened, not yet zoomed, the size it was asked at.
/// Windows makes it on a screen of its own choice and scales it once more
/// when it then moves to one of another scale.
pub(crate) fn hold_size(window: &mut Window, asked: Size<Pixels>) {
    if cfg!(windows) && window.bounds().size != asked {
        window.resize(asked);
    }
}

fn failed(e: impl std::fmt::Display) -> Error {
    Error::new("own_window_failed", e.to_string())
}

struct OwnWindow {
    content: AnyView,
    frame: Entity<AppFrame>,
    focus: FocusHandle,
    wheel: Rc<Cell<zoom::Wheel>>,
    percent: u16,
    parent_closed: Option<Subscription>,
}

impl OwnWindow {
    fn zoom(&mut self, z: Zoom, steps: i32, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(to) = zoom::app::zoomed(self.percent, z, steps) {
            self.percent = to;
            window.set_ui_scale(zoom::app::scale(to), cx);
            cx.notify();
        }
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if frame::key(&self.frame, e, window, cx) {
            cx.stop_propagation();
            cx.notify();
        } else if e.keystroke.key == "escape"
            && e.keystroke.modifiers == Default::default()
            && window.is_fullscreen()
        {
            window.toggle_fullscreen();
            cx.stop_propagation();
        }
    }

    fn zoom_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(z) = zoom::from_key(&e.keystroke, window, cx) {
            self.zoom(z, 1, window, cx);
            cx.stop_propagation();
        }
    }
}

impl Render for OwnWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::theme(cx).clone();
        let me = cx.entity().downgrade();
        div()
            .id("own-window")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .text_color(t.text)
            .font_family(theme::FAMILY)
            .text_size(px(size::TEXT))
            .capture_key_down(cx.listener(Self::key))
            .on_key_down(cx.listener(Self::zoom_key))
            .on_key_down(cx.listener(|view, e, window, cx| {
                if frame::tab_key(&view.frame, e, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(self.content.clone())
                    .children(frame::over_page(&self.frame, window, cx)),
            )
            .children(frame::over_window(&self.frame, window, cx))
            .child(zoom::app_catch(self.wheel.clone(), move |n, window, cx| {
                let _ = me.update(cx, |this, cx| {
                    this.zoom(
                        if n > 0 { Zoom::In } else { Zoom::Out },
                        n.abs(),
                        window,
                        cx,
                    )
                });
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    struct Content;
    impl Render for Content {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[test]
    fn a_window_opens_over_its_parent_on_the_same_screen() {
        let at = |x: f32, y: f32, w: f32, h: f32| Bounds {
            origin: gpui::point(px(x), px(y)),
            size: gpui::size(px(w), px(h)),
        };
        let second = Some(at(2000., 0., 2000., 1000.));
        let parent = at(2500., 100., 1000., 500.);
        assert_eq!(opens_at(parent, second), at(2700., 200., 600., 300.));
        assert_eq!(opens_at(parent, None), at(2700., 200., 600., 300.));
        // Dragged mostly off the screen: the size holds, on that screen.
        let off = at(3900., 100., 1000., 500.);
        assert_eq!(opens_at(off, second), at(2700., 350., 600., 300.));
    }

    #[gpui::test]
    fn closing_parent_closes_its_window(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(theme::Theme::default()));
        let parent = cx.add_window(|_, _| Content);
        parent
            .update(cx, |_, window, cx| {
                window.set_ui_scale(1.25, cx);
                open("Example".into(), window, cx, |_, _, cx| {
                    cx.new(|_| Content).into()
                })
                .unwrap();
            })
            .unwrap();
        assert_eq!(cx.windows().len(), 2);
        parent
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        assert!(cx.windows().is_empty());
    }
}
