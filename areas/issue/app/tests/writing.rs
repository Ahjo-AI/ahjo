//! Writing on an issue as the user does, against a node whose tracker is a
//! small bd that keeps its store in files: a text opened by a click and
//! saved, one an agent changed meanwhile, comments, one told to the session
//! on the issue, the facts changed from their words, and a draft that
//! outlives a failed save and the app.
#![cfg(unix)]

use ahjo_app_kit::link::client::LinkState;
use ahjo_node_kit::{Built, Listing, Setup};
use ahjo_testkit::app::{Served, Started, click, serve, until};
use ahjo_testkit::node::Node;
use ahjo_testkit::tmux::Server;
use gpui::{TestAppContext, VisualTestContext};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

static BD: OnceLock<String> = OnceLock::new();
fn build_work(setup: &Setup) -> anyhow::Result<Built> {
    ahjo_issue::build_with(
        setup,
        ahjo_issue::Bd::new(BD.get().unwrap()),
        ahjo_issue::Gh::new("gh-is-not-used"),
    )
}
const WORK: Listing = Listing {
    build: &build_work,
    ..ahjo_issue::LISTING
};
const AREAS: &[Listing] = &[ahjo_terminals::LISTING, WORK];

struct Fixture {
    dir: PathBuf,
    socket: PathBuf,
}
impl Fixture {
    /// One field of the issue as the store holds it.
    fn stored(&self, field: &str) -> String {
        std::fs::read_to_string(self.issue().join(field)).unwrap_or_default()
    }
    /// What the session alpha shows.
    fn in_session(&self) -> String {
        let tmux = std::env::var("AHJO_TMUX").unwrap_or_else(|_| "tmux".into());
        let shown = std::process::Command::new(tmux)
            .args(["-f", "/dev/null", "-S"])
            .arg(&self.socket)
            .env_remove("TMUX")
            .args(["capture-pane", "-p", "-J", "-t", "alpha"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&shown.stdout).into_owned()
    }
    fn issue(&self) -> PathBuf {
        self.dir.join(".beads/demo-1")
    }
}

fn start(name: &str) -> Option<Served<Fixture>> {
    let tmux = Server::start_in(name)?;
    let name = name.to_owned();
    Some(serve(move || async move {
        tmux.new_session("alpha", 100, 30);
        let dir = ahjo_testkit::fresh_dir(&format!("{name}-store"));
        let issue = dir.join(".beads/demo-1");
        std::fs::create_dir_all(&issue).unwrap();
        std::fs::write(dir.join(".beads/prefix"), "demo").unwrap();
        for (field, text) in [
            ("title", "Read the notes"),
            ("description", "First words."),
            ("notes", "Some notes."),
            ("type", "task"),
            ("status", "in_progress"),
            ("assignee", "alpha · claude-code · medium"),
            ("priority", "2"),
            ("labels", ""),
        ] {
            std::fs::write(issue.join(field), text).unwrap();
        }
        let script =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../node/tests/fixtures/work/fake-bd.sh");
        let bd = dir.join("fake-bd");
        ahjo_testkit::tmux::write_script(&bd, std::fs::read_to_string(script).unwrap());
        BD.set(bd.to_string_lossy().into_owned()).unwrap();
        let config = format!(
            "[terminals]\nsocket = {:?}\n[issue]\nprojects = [{:?}]\n",
            tmux.socket_path(),
            format!("beads {}", dir.display()),
        );
        let node = Node::start(AREAS, &config).await.unwrap();
        let fixture = Fixture {
            dir: dir.clone(),
            socket: tmux.socket_path(),
        };
        Started::new(node, fixture).then(move || {
            std::fs::remove_dir_all(dir).unwrap();
            drop(tmux);
        })
    }))
}

/// Swarm on the node, its settings at `settings`, the issue shown.
fn open<'a>(cx: &'a mut TestAppContext, url: &str, settings: &Path) -> &'a mut VisualTestContext {
    let (url, path) = (url.to_owned(), settings.to_owned());
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[ahjo_issue_app::build], Some(url), Some(path), window, cx)
    });
    cx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(1000.)));
    until(cx, "link", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub().read(cx).fleet.here().state == LinkState::Open
        })
    });
    click(cx, "tab-issue");
    until(cx, "the issue's row", |cx| shows(cx, "issue-row-demo-1"));
    click(cx, "issue-row-demo-1");
    until(cx, "the issue's text", |cx| {
        shows(cx, "issue-part-description")
    });
    cx
}

fn shows(cx: &mut VisualTestContext, selector: &'static str) -> bool {
    cx.debug_bounds(selector).is_some()
}

/// Replaces what the field in hand holds.
fn write(cx: &mut VisualTestContext, text: &str) {
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input(text);
}

#[gpui::test]
fn a_text_is_edited_where_it_stands_and_never_written_over(cx: &mut TestAppContext) {
    let Some(running) = start("issue-writing-text") else {
        return;
    };
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let settings = ahjo_testkit::fresh_dir("issue-writing-text-settings");
    let cx = open(cx, &running.url, &settings.join("app.json"));

    // A click opens that text alone; Escape with nothing changed closes it.
    click(cx, "issue-part-description");
    until(cx, "the description's field", |cx| {
        shows(cx, "issue-field-description")
    });
    assert!(shows(cx, "issue-part-notes"));
    cx.simulate_keystrokes("escape");
    until(cx, "the field closed", |cx| {
        shows(cx, "issue-part-description")
    });

    // Written and saved, only that text changes.
    click(cx, "issue-part-description");
    write(cx, "Second words.");
    assert!(shows(cx, "issue-save"));
    cx.simulate_keystrokes("ctrl-enter");
    until(cx, "the text saved", |cx| {
        shows(cx, "issue-part-description")
    });
    assert_eq!(running.stored("description"), "Second words.");
    assert_eq!(running.stored("notes"), "Some notes.");

    // An agent changes the text while he writes: neither is lost.
    click(cx, "issue-part-description");
    write(cx, "Mine.");
    std::fs::write(running.issue().join("description"), "The agent's.").unwrap();
    click(cx, "issue-save");
    until(cx, "both texts", |cx| shows(cx, "issue-clash"));
    assert!(shows(cx, "issue-field-description"));
    assert_eq!(running.stored("description"), "The agent's.");
    // Changed once more, replacing it asks again.
    std::fs::write(running.issue().join("description"), "The agent's second.").unwrap();
    click(cx, "issue-mine");
    until(cx, "asked again", |cx| shows(cx, "issue-clash"));
    assert_eq!(running.stored("description"), "The agent's second.");
    click(cx, "issue-mine");
    until(cx, "his saved", |cx| shows(cx, "issue-part-description"));
    assert_eq!(running.stored("description"), "Mine.");

    // Or he takes the other text, and his ends.
    click(cx, "issue-part-notes");
    write(cx, "My notes.");
    std::fs::write(running.issue().join("notes"), "The agent's notes.").unwrap();
    click(cx, "issue-save");
    until(cx, "both notes", |cx| shows(cx, "issue-clash"));
    click(cx, "issue-theirs");
    until(cx, "the agent's notes", |cx| shows(cx, "issue-part-notes"));
    assert_eq!(running.stored("notes"), "The agent's notes.");

    // The title, in the head.
    click(cx, "issue-card-title-Read the notes");
    until(cx, "the title's field", |cx| shows(cx, "issue-field-title"));
    write(cx, "Read them all");
    cx.simulate_keystrokes("enter");
    until(cx, "the new title", |cx| {
        shows(cx, "issue-card-title-Read them all")
    });
    assert_eq!(running.stored("title"), "Read them all");
    std::fs::remove_dir_all(settings).unwrap();
}

#[gpui::test]
fn comments_are_written_told_and_kept_until_they_arrive(cx: &mut TestAppContext) {
    let Some(running) = start("issue-writing-comments") else {
        return;
    };
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let settings = ahjo_testkit::fresh_dir("issue-writing-comments-settings");
    let kept = settings.join("app.json");
    {
        let cx = open(cx, &running.url, &kept);
        assert!(!shows(cx, "issue-comments"));
        click(cx, "issue-field-comment");
        cx.simulate_input("A first comment");
        cx.simulate_keystrokes("enter");
        until(cx, "the comment under the text", |cx| {
            shows(cx, "issue-comment-0") && !shows(cx, "issue-comment")
        });
        assert_eq!(running.stored("comments/1/text"), "A first comment");
        until(cx, "the way to the comments", |cx| {
            shows(cx, "issue-to-comments")
        });

        // The session on the issue is told too, once the comment is saved.
        click(cx, "issue-field-comment");
        cx.simulate_input("Look at this");
        until(cx, "the session to tell", |cx| {
            shows(cx, "issue-comment-tell")
        });
        click(cx, "issue-comment-tell");
        until(cx, "the comment in the session", |_| {
            let text = running.in_session();
            text.contains("My comment on bead demo-1: Read the notes")
                && text.contains("Look at this")
        });
        assert_eq!(running.stored("comments/2/text"), "Look at this");

        // One that did not arrive is back in its field, saying so.
        let refuses = running.dir.join(".beads/refuses");
        std::fs::write(&refuses, "").unwrap();
        click(cx, "issue-field-comment");
        cx.simulate_input("Not lost");
        cx.simulate_keystrokes("enter");
        until(cx, "the comment kept", |cx| {
            // The settings are written once changes settle.
            cx.executor().advance_clock(Duration::from_millis(300));
            std::fs::read_to_string(&kept).is_ok_and(|s| s.contains("Not lost"))
                && shows(cx, "issue-comment")
        });
        assert!(shows(cx, "issue-not-saved"));
        std::fs::remove_file(&refuses).unwrap();
        cx.update(|window, _| window.remove_window());
    }
    // The next run of the app still has it.
    let cx = open(cx, &running.url, &kept);
    until(cx, "the comments read", |cx| {
        cx.executor().advance_clock(Duration::from_millis(300));
        shows(cx, "issue-comment-0") && shows(cx, "issue-comment-1")
    });
    until(cx, "the comment still written", |cx| {
        shows(cx, "issue-comment")
    });
    click(cx, "issue-comment");
    until(cx, "the comment saved", |_| {
        running.stored("comments/3/text") == "Not lost"
    });
    std::fs::remove_dir_all(settings).unwrap();
}

#[gpui::test]
fn state_type_and_priority_change_from_their_words(cx: &mut TestAppContext) {
    let Some(running) = start("issue-writing-facts") else {
        return;
    };
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let settings = ahjo_testkit::fresh_dir("issue-writing-facts-settings");
    let cx = open(cx, &running.url, &settings.join("app.json"));
    for (word, choice, field, stored) in [
        ("issue-what-priority", "menu-label-Urgent", "priority", "0"),
        ("issue-what-kind", "menu-label-Bug", "type", "bug"),
        (
            "issue-what-state",
            "menu-label-Put off",
            "status",
            "deferred",
        ),
        ("issue-what-state", "menu-label-Put back", "status", "open"),
    ] {
        until(cx, choice, |cx| {
            if !shows(cx, choice) {
                click(cx, word);
            }
            shows(cx, choice)
        });
        click(cx, choice);
        until(cx, stored, |_| running.stored(field) == stored);
    }
    // Finishing asks why first.
    until(cx, "the way to finish", |cx| {
        if !shows(cx, "menu-label-Finish…") {
            click(cx, "issue-what-state");
        }
        shows(cx, "menu-label-Finish…")
    });
    click(cx, "menu-label-Finish…");
    until(cx, "why", |cx| shows(cx, "issue-field-finish"));
    cx.simulate_input("It reads well");
    cx.simulate_keystrokes("enter");
    until(cx, "finished", |cx| {
        running.stored("status") == "closed" && !shows(cx, "issue-field-finish")
    });
    assert_eq!(running.stored("reason"), "It reads well");
    std::fs::remove_dir_all(settings).unwrap();
}
