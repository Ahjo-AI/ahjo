//! Ahjo Swarm's native app: the shell (`ahjo-app-shell`) in a window, holding
//! the pages listed here. Each area's page is listed here, and nowhere else.

mod capture;
mod global_key;
#[cfg(target_os = "linux")]
mod x11;
#[cfg(target_os = "linux")]
mod x11_keyboard;

use ahjo_app_kit::Build;
use ahjo_app_shell::start;
use gpui::{App, AppContext, Bounds, WindowBounds, WindowOptions, point, px, size};
use std::borrow::Cow;
use std::path::Path;

/// The first page is the one the app opens on: the terminals, where the
/// user spends the day.
pub const PAGES: &[Build] = &[
    ahjo_terminals_app::build,
    ahjo_files_app::build,
    ahjo_harness_app::build,
    ahjo_harness_app::build_agents,
    ahjo_issue_app::build,
    ahjo_brain_app::build,
    ahjo_relays_app::build,
    ahjo_scheduled_app::build,
    ahjo_host_app::build_processes,
    ahjo_host_app::build,
    ahjo_plugins_app::build,
];

fn fonts() -> Vec<Cow<'static, [u8]>> {
    ahjo_app_kit::theme::FONT_FILES
        .iter()
        .map(|f| Cow::Borrowed(*f))
        .collect()
}

/// `AHJO_SWARM_BOUNDS=x,y,w,h` places the window exactly (tests on an
/// invisible display); otherwise it opens centred.
fn bounds(cx: &App) -> Bounds<gpui::Pixels> {
    let given: Option<Vec<f32>> = std::env::var("AHJO_SWARM_BOUNDS")
        .ok()
        .map(|v| v.split(',').filter_map(|n| n.trim().parse().ok()).collect());
    match given.as_deref() {
        Some([x, y, w, h]) => Bounds::new(point(px(*x), px(*y)), size(px(*w), px(*h))),
        _ => Bounds::centered(None, size(px(1440.), px(900.)), cx),
    }
}

/// Retain saved choices when a page gets a new id.
fn migrate_page_preferences(path: &Path) -> std::io::Result<()> {
    use ahjo_app_kit::settings::Settings;
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if let Some(mut settings) = Settings::parse(&text) {
        let mut changed = false;
        for (old, new) in [("agents", "harness"), ("work", "issue")] {
            if !settings.sections.contains_key(new)
                && let Some(previous) = settings.sections.remove(old)
            {
                settings.sections.insert(new.into(), previous);
                changed = true;
            }
        }
        if changed {
            ahjo_app_kit::settings_file::write(
                path,
                &ahjo_app_kit::settings_file::text(&settings),
            )?;
        }
    }
    Ok(())
}

/// The app: `ahjo-swarm [--node http://host:port]`.
pub fn run() {
    ahjo_app_kit::screen::require("ahjo-swarm");
    let node = {
        let args: Vec<String> = std::env::args().collect();
        args.iter()
            .position(|a| a == "--node")
            .and_then(|i| args.get(i + 1).cloned())
    };
    let settings = ahjo_app_kit::settings::path();
    ahjo_app_kit::app_log::install(
        "ahjo-swarm",
        settings.as_ref().map(|p| p.with_file_name("app.log")),
    );
    if let Some(path) = settings.as_deref()
        && let Err(error) = migrate_page_preferences(path)
    {
        log::warn!(
            "could not migrate Swarm page preferences at {}: {error}",
            path.display()
        );
    }
    gpui_platform::application().run(move |cx: &mut App| {
        if let Err(e) = cx.text_system().add_fonts(fonts()) {
            panic!("the bundled fonts did not load: {e}");
        }
        ahjo_app_shell::prepare(cx);
        // Desktop notifications need the app named before they are posted.
        cx.set_app_identity("io.ahjo.swarm", "Ahjo Swarm");
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds(cx))),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("Ahjo Swarm".into()),
                    ..Default::default()
                }),
                app_id: Some("ahjo-swarm".into()),
                ..Default::default()
            },
            |window, cx| {
                cx.new(|cx| {
                    let mut shell = start(PAGES, node, settings, window, cx);
                    let listing = include_str!(concat!(env!("OUT_DIR"), "/versions.txt"));
                    shell.hub().update(cx, |hub, _| {
                        hub.build = env!("AHJO_VERSION");
                        hub.versions = ahjo_core::versions::parse(listing);
                        // A try on the user's desktop (try-windows) reads
                        // no pixels: a report then opens over the page, not
                        // over a picture of his screen with his keyboard.
                        if std::env::var_os("AHJO_SWARM_NO_CAPTURE").is_none() {
                            hub.capture = capture::window;
                            hub.capture_screen = capture::screen;
                        }
                    });
                    shell.offer_updates(env!("AHJO_VERSION"), window, cx);
                    shell
                })
            },
        );
        let shell = match opened {
            Ok(window) => window,
            Err(e) => panic!("the window did not open: {e}"),
        };
        #[cfg(target_os = "linux")]
        cx.set_global(ahjo_app_kit::pin_layer::TakesKeyboard(x11_keyboard::take));
        let followed = shell.update(cx, |shell, window, cx| {
            shell.follow_global_key(
                ahjo_issue_app::REPORT_ID,
                ahjo_issue_app::REPORT,
                global_key::holder(),
                window,
                cx,
            );
        });
        if let Err(e) = followed {
            log::error!("the global key is not followed: {e}");
        }
        let main = shell.window_id();
        // Swarm ends with its own window, not with one it opened over it
        // (the frozen screen of a report).
        cx.on_window_closed(move |cx, closed| {
            if closed == main {
                cx.quit();
            }
        })
        .detach();
    });
}
