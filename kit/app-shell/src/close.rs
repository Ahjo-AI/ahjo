//! The close guard: the window closes only when no guarded view holds
//! unsaved work, or when the user chose to leave it (CHROTE's
//! leave-page guard). The shell owns the window's one close handler; pages
//! guard their views through `Host::guard_close`.

use crate::shell::Shell;
use ahjo_app_kit::Host;
use ahjo_app_kit::theme::{board, size, theme};
use ahjo_app_kit::widgets::kit::{self, Kind};
use gpui::{Context, FocusHandle, WeakEntity, Window, div, prelude::*, px};

/// The guard's layer on the stack.
pub const LAYER: &str = "close-guard";

/// What it asks: leave the unsaved work, or keep editing.
pub struct CloseGuard {
    shell: WeakEntity<Shell>,
    host: Host,
    /// What each guarded view holds unsaved.
    unsaved: Vec<String>,
    focus: FocusHandle,
}

impl CloseGuard {
    pub fn new(
        shell: WeakEntity<Shell>,
        host: Host,
        unsaved: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            shell,
            host,
            unsaved,
            focus: cx.focus_handle(),
        }
    }

    pub fn focus(&self) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for CloseGuard {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let title = match self.unsaved.as_slice() {
            [one] => format!("{one} is not saved."),
            all => format!("{} things are not saved.", all.len()),
        };
        let loses = format!("Closing Ahjo Swarm now loses: {}.", self.unsaved.join(", "));
        let stay = self.host.clone();
        let shell = self.shell.clone();
        // In the shell's card, which draws its frame and close control.
        div()
            .id("close-guard")
            .debug_selector(|| "close-guard".into())
            .track_focus(&self.focus)
            .child(
                div()
                    .w(px(size::NOTICE))
                    .p(px(board::GAP))
                    .flex()
                    .flex_col()
                    .gap(px(board::GAP))
                    .child(title)
                    .child(kit::note(&t, loses, None))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(board::GAP))
                            .child(
                                kit::button(&t, "close-leave", "Close without saving", Kind::Plain)
                                    .debug_selector(|| "close-leave".into())
                                    .on_click(move |_, window, cx| {
                                        let _ = shell.update(cx, |s, cx| s.leave(window, cx));
                                    }),
                            )
                            .child(
                                kit::button(&t, "close-stay", "Keep editing", Kind::Primary)
                                    .debug_selector(|| "close-stay".into())
                                    .on_click(move |_, _, cx| stay.close_layer(LAYER, cx)),
                            ),
                    ),
            )
    }
}
