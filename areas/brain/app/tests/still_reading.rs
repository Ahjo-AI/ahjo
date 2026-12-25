//! The Brain panel while the brain's own server has not read every page: it
//! says so, and shows what the search finds once the page is read, with
//! nothing typed again (ahjo-80jk). The same while it checks a word's spelling
//! (ahjo-olvo), and while it answers no search.
use ahjo_app_kit::link::client::LinkState;
use ahjo_brain_contract::pages::{FoundPage, PageLine, PageSearch, PagesFound, PartialIndex};
use ahjo_core::Error;
use ahjo_node_kit::product::{self, BRAIN, Instance};
use ahjo_node_kit::{Area, Built, Command, Effect, Listing};
use ahjo_testkit::app::{Served, Started, serve, until};
use ahjo_testkit::{fresh_dir, node::Node};
use gpui::TestAppContext;
use serde_json::json;
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Whether the brain has read the page that the words are on.
static HAS_READ: AtomicBool = AtomicBool::new(false);
/// Whether it refuses every search.
static IS_REFUSING: AtomicBool = AtomicBool::new(false);

/// Whether the brain has checked the spelling of [`MISSPELT`].
static HAS_CHECKED: AtomicBool = AtomicBool::new(false);

const MISSPELT: &str = "lagoonn";

/// A stand-in for the brain's server, which reads when the test says.
struct Reading;

impl Area for Reading {
    fn commands(&self) -> Vec<Command> {
        let search = |asked: PageSearch| async move {
            if IS_REFUSING.load(Ordering::Relaxed) {
                return Err(Error::new("unavailable", "The brain is starting."));
            }
            let is_misspelt = asked.words == MISSPELT;
            let has_read = HAS_READ.load(Ordering::Relaxed);
            let has_checked = !is_misspelt || HAS_CHECKED.load(Ordering::Relaxed);
            let page = PageLine {
                path: "notes/lagoon.md".into(),
                title: "Lagoon".into(),
                ..PageLine::default()
            };
            let found = FoundPage {
                page,
                ..FoundPage::default()
            };
            Ok(PagesFound {
                found: (has_read && has_checked)
                    .then_some(found)
                    .into_iter()
                    .collect(),
                partial: (!has_read).then_some(PartialIndex {
                    done: 1,
                    of: 2,
                    was_damaged: false,
                }),
                unmended: (!has_checked)
                    .then(|| MISSPELT.into())
                    .into_iter()
                    .collect(),
                ..PagesFound::default()
            })
        };
        vec![Command::for_request(Effect::Reads, search)]
    }
}

const READING: Listing = Listing {
    name: "brain",
    kinds: &[],
    commands: &["page_search"],
    build: &|_| Built::now(Reading),
};

/// A node connected to that brain.
fn start() -> Served<()> {
    serve(move || async move {
        let dir = fresh_dir("brain-still-reading");
        let home = dir.join("home");
        ahjo_testkit::home(&home);
        let config = home.join(".config/ahjo/brain");
        fs::create_dir_all(&config).unwrap();
        let data = home.join("brain");
        let text = format!("[server]\ndata = {data:?}\nlisten = \"127.0.0.1:0\"\n");
        fs::write(config.join("main.toml"), text).unwrap();
        let on = json!({"schema": 1, "connections": {"brain": {"instance": "main", "on": true}}});
        fs::write(dir.join("connections.json"), on.to_string()).unwrap();
        let brain = Instance::find(BRAIN, Some("main")).unwrap();
        let server = product::serve(&brain, &[READING]).await.unwrap();
        let node = Node::start_in(dir, &[ahjo_brain::LISTING], "")
            .await
            .unwrap();
        Started::new(node, ()).then(move || drop(server))
    })
}

#[gpui::test]
fn what_the_brain_reads_later_is_found_with_nothing_typed_again(cx: &mut TestAppContext) {
    let running = start();
    let settings = fresh_dir("brain-still-reading-settings");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (shell, cx) = cx.add_window_view(|window, cx| {
        let url = Some(running.url.clone());
        let path = Some(settings.join("app.json"));
        ahjo_app_shell::start(&[ahjo_brain_app::build], url, path, window, cx)
    });
    until(cx, "node link", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub().read(cx).fleet.here().state == LinkState::Open
        })
    });
    cx.simulate_keystrokes("ctrl-shift-b");
    until(cx, "the Brain panel", |cx| {
        cx.debug_bounds("panel-right").is_some()
    });
    cx.simulate_input("lagoon");
    cx.executor().advance_clock(Duration::from_millis(250));
    until(cx, "nothing found yet", |cx| {
        cx.debug_bounds("brain-nothing-yet").is_some()
    });

    HAS_READ.store(true, Ordering::Relaxed);
    until(cx, "the page, read now", |cx| {
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.debug_bounds("brain-result-0").is_some()
    });

    // Every page is read now, and one more letter is a word it does not know.
    cx.simulate_input("n");
    cx.executor().advance_clock(Duration::from_millis(250));
    until(cx, "nothing found yet for the misspelt word", |cx| {
        cx.debug_bounds("brain-nothing-yet").is_some()
    });
    HAS_CHECKED.store(true, Ordering::Relaxed);
    until(cx, "the page, by the word as it is spelt", |cx| {
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.debug_bounds("brain-result-0").is_some()
    });

    // Refused, other words show why and none of the last words' pages; the
    // brain answering again, they are searched with nothing typed (ahjo-kbn6).
    IS_REFUSING.store(true, Ordering::Relaxed);
    cx.simulate_input("s");
    cx.executor().advance_clock(Duration::from_millis(250));
    until(cx, "why not", |cx| {
        cx.debug_bounds("brain-search-error").is_some()
    });
    assert!(cx.debug_bounds("brain-result-0").is_none());
    IS_REFUSING.store(false, Ordering::Relaxed);
    until(cx, "searched again", |cx| {
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.debug_bounds("brain-result-0").is_some()
            && cx.debug_bounds("brain-search-error").is_none()
    });
}
