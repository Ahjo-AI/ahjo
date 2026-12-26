//! A plugin's page in the panel (ADR 0007), against a testkit node whose
//! config names two plugins: one whose program takes connections and one
//! whose does not. On Linux the page opens in the browser, so this shows
//! the panel's head, a tab per plugin, what it says and Ctrl+Shift+U; the web view and
//! what it tells the page are seen in the Windows app.

use ahjo_app_kit::link::client::LinkState;
use ahjo_testkit::app::{Started, click, serve, until};
use ahjo_testkit::{fresh_dir, node::Node};
use gpui::{TestAppContext, VisualTestContext};
use serde_json::Value;
use std::net::TcpListener;
use std::time::{Duration, Instant};
use tokio::net::TcpSocket;

/// A stand-in for the terminals, shown first.
struct Toy;
impl ahjo_app_kit::Page for Toy {
    const ID: &'static str = "sessions";
    const TITLE: &'static str = "Terminals";
}
impl gpui::Render for Toy {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        gpui::div()
    }
}
fn toy(
    host: ahjo_app_kit::Host,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> ahjo_app_kit::Mounted {
    ahjo_app_kit::mount(host, window, cx, |_, _, _| Toy)
}

/// `ahjo plugin <args> --json` against `url`, run while the app runs.
fn ahjo(cx: &mut VisualTestContext, url: &str, args: &[&str]) -> (i32, Value) {
    let mut args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    args.extend(["--json".into(), "--node".into(), url.into()]);
    let running = std::thread::spawn(move || {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(async move {
                let mut out = Vec::new();
                let code = ahjo_node_kit::cli::run("plugin", &args, &mut out)
                    .await
                    .expect("the command runs");
                (code, serde_json::from_slice(&out).unwrap_or(Value::Null))
            })
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while !running.is_finished() {
        cx.run_until_parked();
        assert!(Instant::now() < deadline, "ahjo plugin did not finish");
        std::thread::sleep(Duration::from_millis(10));
    }
    running.join().unwrap()
}

#[gpui::test]
fn a_plugin_shows_in_the_panel_and_one_that_does_not_answer_says_so(cx: &mut TestAppContext) {
    let alive = TcpListener::bind("127.0.0.1:0").unwrap();
    let alive_page = format!("http://127.0.0.1:{}/", alive.local_addr().unwrap().port());
    // Bound and not listening, so it refuses, and no other test gets its port.
    let silent = TcpSocket::new_v4().unwrap();
    silent.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let silent_page = format!("http://127.0.0.1:{}/", silent.local_addr().unwrap().port());
    let config =
        format!("[plugins.alpha]\npage = {alive_page:?}\n[plugins.beta]\npage = {silent_page:?}\n");
    let running = serve(move || async move {
        Started::new(
            Node::start(&[ahjo_plugins::LISTING], &config)
                .await
                .unwrap(),
            (),
        )
    });
    // Selectors live as long as the test.
    let opened_alpha: &'static str =
        format!("empty-alpha opened in the browser: {alive_page}").leak();
    let alpha_silent: &'static str = format!("empty-alpha does not answer at {alive_page}.").leak();
    let beta_silent: &'static str = format!("empty-beta does not answer at {silent_page}.").leak();
    let settings = fresh_dir("plugins-panel-settings");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (shell, cx) = cx.add_window_view(|window, cx| {
        ahjo_app_shell::start(
            &[toy, ahjo_plugins_app::build],
            Some(running.url.clone()),
            Some(settings.join("app.json")),
            window,
            cx,
        )
    });
    until(cx, "node link", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub().read(cx).fleet.here().state == LinkState::Open
        })
    });
    assert!(
        cx.debug_bounds("tab-plugins").is_none(),
        "plugins have no tab"
    );

    // Ctrl+Shift+U shows the first plugin beside the page, its program reached.
    cx.simulate_keystrokes("ctrl-shift-u");
    until(cx, "alpha in the panel", |cx| {
        cx.debug_bounds("panel-right").is_some() && cx.debug_bounds(opened_alpha).is_some()
    });
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("sessions"));

    // The plus lists the other by name: it opens in a tab of its own, and
    // its program does not answer.
    click(cx, "panel-plus");
    click(cx, "menu-label-Beta");
    until(cx, "beta does not answer", |cx| {
        cx.debug_bounds(beta_silent).is_some()
    });
    assert!(cx.debug_bounds("panel-tab-plugins/plugin-alpha").is_some());

    // With the keyboard in it, Ctrl+Shift+U hides the panel. An agent's
    // plugin open leaves it hidden, with a mark on its name, and a press
    // there shows the plugin.
    cx.simulate_keystrokes("ctrl-shift-u");
    until(cx, "the panel put away", |cx| {
        cx.debug_bounds("panel-right").is_none()
    });
    let (code, opened) = ahjo(cx, &running.url, &["open", "Alpha"]);
    assert_eq!(code, 0, "{opened}");
    assert_eq!(opened["plugin"]["name"], "alpha");
    until(cx, "something new waits", |cx| {
        cx.debug_bounds("panel-news-0").is_some()
    });
    assert!(cx.debug_bounds("panel-right").is_none(), "it stays hidden");
    click(cx, "panel-name-0");
    until(cx, "alpha again", |cx| {
        cx.debug_bounds("panel-right").is_some() && cx.debug_bounds(opened_alpha).is_some()
    });
    assert!(cx.debug_bounds("panel-news-0").is_none());
    // Open, the panel shows what an agent opens.
    let (code, opened) = ahjo(cx, &running.url, &["open", "beta"]);
    assert_eq!(code, 0, "{opened}");
    until(cx, "beta in the open panel", |cx| {
        cx.debug_bounds(beta_silent).is_some()
    });
    let (code, _) = ahjo(cx, &running.url, &["open", "alpha"]);
    assert_eq!(code, 0);
    until(cx, "alpha in the open panel", |cx| {
        cx.debug_bounds(opened_alpha).is_some()
    });
    // Its program stopped meanwhile: the key takes the keyboard there and
    // asks again, and pressed once more it hides the panel.
    drop(alive);
    cx.simulate_keystrokes("ctrl-shift-u");
    until(cx, "alpha no longer answers", |cx| {
        cx.debug_bounds(alpha_silent).is_some()
    });
    cx.simulate_keystrokes("ctrl-shift-u");
    until(cx, "the panel put away again", |cx| {
        cx.debug_bounds("panel-right").is_none()
    });
    drop(running);
    let _ = std::fs::remove_dir_all(settings);
}

/// After a restart a plugin's tab says where its page is; the browser opens
/// on a press, not by itself.
#[cfg(not(windows))]
#[gpui::test]
fn after_a_restart_the_browser_waits_to_be_asked(cx: &mut TestAppContext) {
    let alive = TcpListener::bind("127.0.0.1:0").unwrap();
    let page = format!("http://127.0.0.1:{}/", alive.local_addr().unwrap().port());
    let config = format!("[plugins.alpha]\npage = {page:?}\n");
    let running = serve(move || async move {
        let node = Node::start(&[ahjo_plugins::LISTING], &config).await;
        Started::new(node.unwrap(), ())
    });
    let settings = fresh_dir("plugins-come-back-settings");
    let tab = serde_json::json!({ "page": "plugins", "name": "plugin-alpha" });
    let path = ahjo_testkit::app::left_open(&settings, vec![tab], 0);
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (_, cx) = cx.add_window_view(|window, cx| {
        let url = Some(running.url.clone());
        ahjo_app_shell::start(&[toy, ahjo_plugins_app::build], url, Some(path), window, cx)
    });
    until(cx, "Open", |cx| cx.debug_bounds("plugin-open").is_some());
    assert_eq!(cx.opened_url(), None);
    click(cx, "plugin-open");
    until(cx, "the browser", |cx| {
        cx.opened_url() == Some(page.clone())
    });
}
