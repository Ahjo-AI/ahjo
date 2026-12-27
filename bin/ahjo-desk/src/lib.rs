//! The Desk: the shared surface where an agent publishes something (a
//! picture, a clip, a page, a document, a question) and the user
//! answers it freely, in his words and by marking what he sees, in a window
//! of its own over Ahjo Desk's server or the desk program before it. `model` is
//! a desk's asks as the app has them, `desk` every call to a server, `answer` what
//! an answer says, `marks` his marks, `page` a published page inside the
//! window, `video` and `player` the clips, `app` the window's state, and
//! `stage`, `views` and `icons` how it is drawn, and `world` what it
//! wears around each project's asks.

pub mod air;
pub mod answer;
pub mod app;
pub mod carried;
pub mod closing;
pub mod connections;
pub mod desk;
pub mod icons;
pub mod marks;
pub mod menus;
pub mod model;
pub mod moving;
pub mod page;
pub mod panel;
pub mod paper;
pub mod player;
pub mod rest;
pub mod sending;
pub mod settings;
pub mod sheet;
pub mod sound;
pub mod stage;
pub mod stored;
pub mod tokens;
pub mod video;
pub mod views;
pub mod world;
pub mod written;

use gpui::{App, AppContext, Bounds, WindowBounds, WindowOptions, point, px, size};

use ahjo_app_kit::theme::{Direction, Theme};
use ahjo_app_kit::widgets::field;
use std::borrow::Cow;

/// `AHJO_DESK_BOUNDS=x,y,w,h` places the window exactly (runs on an
/// invisible display); otherwise it opens centred.
fn bounds(cx: &App) -> Bounds<gpui::Pixels> {
    let given: Option<Vec<f32>> = std::env::var("AHJO_DESK_BOUNDS")
        .ok()
        .map(|v| v.split(',').filter_map(|n| n.trim().parse().ok()).collect());
    match given.as_deref() {
        Some([x, y, w, h]) => Bounds::new(point(px(*x), px(*y)), size(px(*w), px(*h))),
        _ => Bounds::centered(None, size(px(1440.), px(900.)), cx),
    }
}

/// The app: `ahjo-desk [--profile <name>] [--desk [Name=]http://127.0.0.1:8774]...`.
pub fn run() {
    ahjo_app_kit::screen::require("ahjo-desk");
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Which Desk this is comes first: its log, settings, drafts, size and
    // window are all its own (`Profile`).
    let launch = desk::Launch::read(&args);
    let settings = launch.settings.clone();
    ahjo_app_kit::app_log::install(
        "ahjo-desk",
        settings.as_ref().map(|p| p.with_file_name("desk.log")),
    );
    let loaded = desk::load(&launch);
    let profile = launch.profile;
    let title = desk::title(&loaded.config, &profile);
    let icon = settings
        .as_ref()
        .and_then(|p| desk::icon_path(&loaded.config, p));
    let relaunch = profile.relaunch();
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx: &mut App| {
            let fonts = ahjo_app_kit::theme::FONT_FILES
                .iter()
                .chain([&tokens::paper::HAND_FILE])
                .map(|f| Cow::Borrowed(*f))
                .collect();
            if let Err(e) = cx.text_system().add_fonts(fonts) {
                panic!("the bundled fonts did not load: {e}");
            }
            // Its own theme once chosen here, else the one chosen in Ahjo Swarm.
            let (theme, unknown) = match Direction::from_key(&loaded.config.theme) {
                Some(d) => (Theme::new(d), None),
                None => ahjo_app_kit::theme::chosen(),
            };
            let notice = loaded
                .notice
                .as_ref()
                .map(|e| e.message.clone())
                .or(unknown);
            cx.set_global(theme);
            field::bind_keys(cx);
            let app_identity = profile.app_identity(&desk::APP);
            cx.set_app_identity(&app_identity, &title);
            let opened = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds(cx))),
                    titlebar: Some(gpui::TitlebarOptions {
                        title: Some(title.clone().into()),
                        ..Default::default()
                    }),
                    app_id: Some(profile.app_id(&desk::APP)),
                    window_min_size: Some(size(px(tokens::WINDOW_MIN.0), px(tokens::WINDOW_MIN.1))),
                    ..Default::default()
                },
                |window, cx| {
                    // Its own size once zoomed here, else the one chosen in
                    // Ahjo Swarm.
                    let own = settings
                        .as_ref()
                        .map(|p| desk::read_size(&desk::size_path(p)));
                    let scale = match &own {
                        Some(Ok(Some(size))) => ahjo_app_kit::zoom::app::scale(*size),
                        _ => ahjo_app_kit::theme::chosen_scale(),
                    };
                    window.set_ui_scale(scale, cx);
                    use ahjo_app_kit::window_identity as identity;
                    let unset = icon
                        .as_ref()
                        .and_then(|p| identity::set_icon(window, p).err());
                    // A profile's window pinned to the taskbar starts the
                    // profile again, under its name and icon.
                    let unpinned = relaunch.as_ref().and_then(|command| {
                        let relaunch = identity::Relaunch {
                            app_identity: &app_identity,
                            command,
                            name: &title,
                            icon: icon.as_deref(),
                        };
                        identity::set_relaunch(window, &relaunch).err()
                    });
                    let notice = [own.and_then(Result::err), unset, unpinned]
                        .into_iter()
                        .flatten()
                        .fold(notice, |n, e| {
                            Some(n.map_or(e.message.clone(), |n| format!("{n} · {}", e.message)))
                        });
                    cx.new(|cx| app::DeskApp::new(loaded, notice, window, cx))
                },
            );
            if let Err(e) = opened {
                panic!("the window did not open: {e}");
            }
            cx.on_window_closed(|cx, _| cx.quit()).detach();
        });
}
