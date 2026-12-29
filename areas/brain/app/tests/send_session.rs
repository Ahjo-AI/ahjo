//! A page sent from the Brain panel travels through the real Send drawer
//! into a scratch tmux session.
#![cfg(unix)]
use ahjo_app_kit::{Host, Mounted, link::client::LinkState, mount};
use ahjo_node_kit::product::{self, BRAIN, Instance};
use ahjo_terminals_app::Terminals;
use ahjo_testkit::app::{Served, Started, click, serve, until};
use ahjo_testkit::brain::{connected, pages};
use ahjo_testkit::{fresh_dir, node::Node, tmux::Server};
use gpui::{Entity, TestAppContext, VisualTestContext, Window};
use std::cell::RefCell;

thread_local! { static TERMINALS: RefCell<Option<Entity<Terminals>>> = const { RefCell::new(None) }; }
fn terminals(host: Host, window: &mut Window, cx: &mut gpui::App) -> Mounted {
    mount(host, window, cx, |host, window, cx| {
        TERMINALS.with(|p| *p.borrow_mut() = Some(cx.entity()));
        Terminals::new(host, window, cx)
    })
}
fn start() -> Option<Served<()>> {
    let tmux = Server::start_in("brain-send-journey")?;
    Some(serve(move || async move {
        tmux.new_session("alpha", 100, 30);
        let pages = pages("brain-send-pages", &[("notes/page.md", "# Page\n")]);
        let dir = connected("brain-send", &pages);
        let brain = Instance::find(BRAIN, Some("main")).unwrap();
        let server = product::serve(&brain, &[ahjo_brain_server::LISTING]);
        let server = server.await.unwrap();
        let config = format!("[terminals]\nsocket = {:?}\n", tmux.socket_path());
        let areas = [ahjo_terminals::LISTING, ahjo_brain::LISTING];
        let node = Node::start_in(dir, &areas, &config).await.unwrap();
        Started::new(node, ()).then(move || {
            drop(server);
            std::fs::remove_dir_all(pages).unwrap();
            drop(tmux);
        })
    }))
}
fn shown(cx: &mut VisualTestContext) -> String {
    TERMINALS
        .with(|p| p.borrow().clone())
        .unwrap()
        .read_with(cx, |p, _| p.window_text(0))
        .unwrap_or_default()
}
#[gpui::test]
fn brain_send_reaches_a_real_session(cx: &mut TestAppContext) {
    let Some(running) = start() else {
        return;
    };
    let settings = fresh_dir("brain-send-settings");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (shell, cx) = cx.add_window_view(|window, cx| {
        ahjo_app_shell::start(
            &[terminals, ahjo_brain_app::build],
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
    let row = format!("row-{}::alpha", running.id);
    let selector = Box::leak(row.clone().into_boxed_str());
    until(cx, "session", |cx| cx.debug_bounds(selector).is_some());
    ahjo_testkit::app::right_click(cx, &row);
    ahjo_testkit::app::until(cx, "the session's menu", |cx| {
        cx.debug_bounds("menu-label-Attach to window").is_some()
    });
    ahjo_testkit::app::click(cx, "menu-label-Attach to window");
    until(cx, "session screen", |cx| !shown(cx).trim().is_empty());
    cx.simulate_keystrokes("ctrl-shift-b");
    until(cx, "the page among the arrivals", |cx| {
        cx.debug_bounds("brain-arrived-notes/page.md").is_some()
    });
    click(cx, "brain-arrived-notes/page.md");
    until(cx, "reader", |cx| {
        cx.debug_bounds("brain-reading-notes/page.md").is_some()
    });
    click(cx, "brain-send");
    until(cx, "send drawer", |cx| cx.debug_bounds("send-go").is_some());
    click(cx, "send-go");
    until(cx, "reference in session", |cx| {
        let text = shown(cx);
        text.contains("brain page /") && text.contains("/notes/page.md")
    });
    std::fs::remove_dir_all(settings).unwrap();
}
