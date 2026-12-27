//! Ahjo Swarm's app shell: the window around the pages a binary lists. It knows
//! the pages only through `ahjo_app_kit::Page`, so an area's tests drive it
//! with their own page without building any other area.

mod chrome;
mod close;
mod connections;
pub mod global_key;
mod kept;
mod keys;
mod nodes_table;
mod panel_names;
mod panel_tabs;
mod settings_page;
mod settings_table;
pub mod shell;
mod shortcuts;
mod update;
mod veil;
pub mod view_control;

pub use shell::Shell;

use ahjo_app_kit::link::socket::Net;
use ahjo_app_kit::theme::Theme;
use ahjo_app_kit::widgets::field;
use ahjo_app_kit::{Build, Hub};
use gpui::{App, AppContext, Context, Window};
use std::path::PathBuf;

/// What every window of the app needs before it opens.
pub fn prepare(cx: &mut App) {
    cx.set_global(Theme::default());
    field::bind_keys(cx);
}

/// The shell in `window`, its pages made from `builds` and its link
/// dialling `node` (or the settings' node). Settings are kept at
/// `settings` (none: not kept). Refuses to start, naming them, when two
/// pages clash.
pub fn start(
    builds: &[Build],
    node: Option<String>,
    settings: Option<PathBuf>,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> Shell {
    let (tx, rx) = async_channel::unbounded();
    let hub = cx.new(|cx| Hub::new(Net::start(), tx, settings, cx));
    hub.update(cx, |h, cx| h.apply_theme(cx));
    let weak = hub.downgrade();
    window
        .spawn(cx, async move |cx| {
            while let Ok(ev) = rx.recv().await {
                if weak.update(cx, |h, cx| h.handle(ev, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    follow_clicks(&hub, window, cx);
    let me = cx.weak_entity();
    window.on_window_should_close(cx, move |window, cx| {
        me.update(cx, |s, cx| s.may_close(window, cx) && s.saved(cx))
            .unwrap_or(true)
    });
    // Left over unsaved work, or restarted by an update, it ends without
    // being asked whether it may close. The handler holds no hub: it outlives
    // the window, and a hub it held would stay on its node.
    cx.on_app_quit(|s: &mut Shell, cx| {
        if let Err(why) = s.hub().clone().update(cx, |h, cx| h.save_now(cx)) {
            log::warn!("{}", why.message);
        }
        async {}
    })
    .detach();
    let pages = shell::mount(builds, &hub, window, cx)
        .unwrap_or_else(|e| panic!("Ahjo Swarm refuses to start: {e}"));
    let shell = Shell::new(hub.clone(), pages, window, cx);
    hub.update(cx, |h, cx| {
        if let Some(n) = node {
            h.settings.node = n;
        }
        h.connect(cx);
        h.watch(cx);
    });
    window.focus(&shell.focus, cx);
    shell
}

/// A click on a desktop notification brings this window forward and runs
/// what its page asked.
fn follow_clicks(hub: &gpui::Entity<Hub>, window: &Window, cx: &mut App) {
    let hub = hub.downgrade();
    let handle = window.window_handle();
    cx.on_system_notification_response(move |response, cx| {
        let Ok(Some(run)) = hub.update(cx, |h, _| h.clicked(&response.tag)) else {
            return;
        };
        let _ = handle.update(cx, |_, window, cx| {
            window.activate_window();
            run(window, cx);
        });
    });
}
