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
/// Gives a tracker that does not answer up within the test.
fn build_impatient(setup: &Setup) -> anyhow::Result<Built> {
    ahjo_issue::build_with(
        setup,
        ahjo_issue::Bd::new(BD.get().unwrap())
            .giving_up_after(ahjo_testkit::timeout(Duration::from_secs(4))),
        ahjo_issue::Gh::new("gh-is-not-used"),
    )
}
const IMPATIENT: &[Listing] = &[
    ahjo_terminals::LISTING,
    Listing {
        build: &build_impatient,
        ..ahjo_issue::LISTING
    },
];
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
    /// Says the store changed, after a test wrote in it by itself: the node
    /// reads it again only when its manifest has changed.
    fn changed(&self) {
        let mut text = std::fs::read_to_string(manifest(&self.dir)).unwrap();
        text.push_str("by the test\n");
        std::fs::write(manifest(&self.dir), text).unwrap();
    }
}

fn manifest(dir: &Path) -> PathBuf {
    dir.join(".beads/embeddeddolt/demo/.dolt/noms/manifest")
}

fn start(name: &str) -> Option<Served<Fixture>> {
    start_with(name, AREAS)
}
fn start_with(name: &str, areas: &'static [Listing]) -> Option<Served<Fixture>> {
    let tmux = Server::start_in(name)?;
    let name = name.to_owned();
    Some(serve(move || async move {
        tmux.new_session("alpha", 100, 30);
        let dir = ahjo_testkit::fresh_dir(&format!("{name}-store"));
        let issue = dir.join(".beads/demo-1");
        std::fs::create_dir_all(&issue).unwrap();
        std::fs::write(dir.join(".beads/prefix"), "demo").unwrap();
        std::fs::create_dir_all(manifest(&dir).parent().unwrap()).unwrap();
        std::fs::write(manifest(&dir), "made\n").unwrap();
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
        let node = Node::start(areas, &config).await.unwrap();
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

/// Swarm on the node, its settings at `settings`, the issue chosen.
fn open<'a>(cx: &'a mut TestAppContext, url: &str, settings: &Path) -> &'a mut VisualTestContext {
    let cx = launch(cx, url, settings);
    click(cx, "issue-row-demo-1");
    until(cx, "the issue's text", |cx| {
        shows(cx, "issue-part-description")
    });
    cx
}

/// Swarm on the node, the Issues page shown.
fn launch<'a>(cx: &'a mut TestAppContext, url: &str, settings: &Path) -> &'a mut VisualTestContext {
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
    running.changed();
    click(cx, "issue-save");
    until(cx, "both texts", |cx| shows(cx, "issue-both"));
    assert_eq!(running.stored("description"), "The agent's.");
    // Escape goes back to his words, nothing saved, and a save asks again.
    cx.simulate_keystrokes("escape");
    until(cx, "his words again", |cx| {
        shows(cx, "issue-field-description")
    });
    assert_eq!(running.stored("description"), "The agent's.");
    cx.simulate_keystrokes("ctrl-enter");
    until(cx, "both texts again", |cx| shows(cx, "issue-both"));
    // Changed once more, replacing it asks again.
    std::fs::write(running.issue().join("description"), "The agent's second.").unwrap();
    running.changed();
    click(cx, "conflict-overwrite");
    until(cx, "asked again", |cx| shows(cx, "issue-both"));
    assert_eq!(running.stored("description"), "The agent's second.");
    click(cx, "conflict-overwrite");
    until(cx, "his saved", |cx| shows(cx, "issue-part-description"));
    assert_eq!(running.stored("description"), "Mine.");

    // Or he takes the other text, and his ends.
    click(cx, "issue-part-notes");
    write(cx, "My notes.");
    std::fs::write(running.issue().join("notes"), "The agent's notes.").unwrap();
    running.changed();
    click(cx, "issue-save");
    until(cx, "both notes", |cx| shows(cx, "issue-both"));
    assert!(!shows(cx, "conflict-both"), "a side is picked first");
    click(cx, "keep-theirs-0");
    until(cx, "picked", |cx| shows(cx, "conflict-both"));
    click(cx, "conflict-both");
    until(cx, "the agent's notes", |cx| shows(cx, "issue-part-notes"));
    assert_eq!(running.stored("notes"), "The agent's notes.");

    // The title, in the head.
    click(cx, "issue-card-title-Read the notes");
    until(cx, "the title's field", |cx| shows(cx, "issue-field-title"));
    write(cx, "Read them");
    // Escape and the keyboard elsewhere keep the draft; so does a store
    // that refuses it.
    cx.simulate_keystrokes("escape");
    click(cx, "issue-field-comment");
    assert!(shows(cx, "issue-field-title"));
    let refuses = running.dir.join(".beads/refuses");
    std::fs::write(&refuses, "").unwrap();
    click(cx, "issue-field-title");
    cx.simulate_keystrokes("end");
    cx.simulate_input(" all");
    cx.simulate_keystrokes("enter");
    until(cx, "the title not saved", |cx| {
        shows(cx, "issue-not-saved") && shows(cx, "issue-save")
    });
    assert_eq!(running.stored("title"), "Read the notes");
    // Said where it was written, not over the buttons as well.
    until(cx, "said in one place", |cx| !shows(cx, "status"));
    std::fs::remove_file(&refuses).unwrap();
    cx.simulate_keystrokes("enter");
    until(cx, "the new title", |cx| {
        shows(cx, "issue-card-title-Read them all")
    });
    assert_eq!(running.stored("title"), "Read them all");
    // Saved at last, nothing says it was not (ahjo-0q4o).
    assert!(!shows(cx, "status"));
    std::fs::remove_dir_all(settings).unwrap();
}

/// The store says `text` for `field`, as an agent wrote it.
fn agent_writes(running: &Served<Fixture>, field: &str, text: &str) {
    std::fs::write(running.issue().join(field), text).unwrap();
    running.changed();
}

#[gpui::test]
fn both_changes_are_saved_together_and_undo_never_drops_theirs(cx: &mut TestAppContext) {
    let Some(running) = start("issue-writing-both") else {
        return;
    };
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let settings = ahjo_testkit::fresh_dir("issue-writing-both-settings");
    std::fs::write(running.issue().join("description"), "One.\nTwo.\nThree.").unwrap();
    let kept = settings.join("app.json");
    {
        let cx = open(cx, &running.url, &kept);
        click(cx, "issue-part-description");
        write(cx, "Mine.\nTwo.\nThree.");
        agent_writes(&running, "description", "One.\nTwo.\nTheirs.");
        cx.simulate_keystrokes("ctrl-enter");
        until(cx, "both changes", |cx| shows(cx, "conflict-both"));

        // Their text changes again, and the store refuses the next save.
        agent_writes(&running, "description", "One.\nNew.\nTheirs.");
        click(cx, "conflict-both");
        until(cx, "both again", |cx| shows(cx, "conflict-both"));
        let refuses = running.dir.join(".beads/refuses");
        std::fs::write(&refuses, "").unwrap();
        click(cx, "conflict-both");
        until(cx, "not saved", |cx| {
            shows(cx, "issue-field-description") && shows(cx, "issue-save")
        });
        assert_eq!(running.stored("description"), "One.\nNew.\nTheirs.");
        std::fs::remove_file(&refuses).unwrap();

        // Undone, the edit has his words alone: saving asks, as before.
        cx.simulate_keystrokes("ctrl-z");
        cx.simulate_keystrokes("ctrl-z");
        cx.simulate_keystrokes("ctrl-enter");
        until(cx, "both once more", |cx| shows(cx, "conflict-both"));
        assert_eq!(running.stored("description"), "One.\nNew.\nTheirs.");
        // The app closes with the choice open.
        until(cx, "his words kept", |cx| {
            cx.executor().advance_clock(Duration::from_millis(300));
            std::fs::read_to_string(&kept).is_ok_and(|s| s.contains("Mine."))
        });
        cx.update(|window, _| window.remove_window());
    }
    let cx = launch(cx, &running.url, &kept);
    click(cx, "issue-row-demo-1");
    until(cx, "his words in the field", |cx| {
        shows(cx, "issue-field-description")
    });
    click(cx, "issue-save");
    until(cx, "both after a restart", |cx| shows(cx, "conflict-both"));
    click(cx, "conflict-both");
    until(cx, "saved together", |_| {
        running.stored("description") == "Mine.\nNew.\nTheirs."
    });

    // Discard asks before it drops what was written.
    until(cx, "the text", |cx| shows(cx, "issue-part-notes"));
    click(cx, "issue-part-notes");
    write(cx, "My notes.");
    click(cx, "issue-discard");
    click(cx, "issue-keep-editing");
    // His words are there still, with the keyboard in them.
    cx.simulate_input(" And more.");
    click(cx, "issue-discard");
    assert!(shows(cx, "issue-confirm-discard"));
    cx.simulate_keystrokes("escape");
    until(cx, "Escape keeps them", |cx| {
        shows(cx, "issue-field-notes") && !shows(cx, "issue-confirm-discard")
    });
    cx.simulate_keystrokes("ctrl-enter");
    until(cx, "his notes saved", |cx| {
        running.stored("notes") == "My notes. And more." && shows(cx, "issue-part-notes")
    });
    click(cx, "issue-part-notes");
    write(cx, "Not these.");
    click(cx, "issue-discard");
    click(cx, "issue-confirm-discard");
    until(cx, "the notes as they were", |cx| {
        shows(cx, "issue-part-notes")
    });
    assert_eq!(running.stored("notes"), "My notes. And more.");
    std::fs::remove_dir_all(settings).unwrap();
}

#[gpui::test]
fn a_save_both_undone_on_its_way_asks_again(cx: &mut TestAppContext) {
    let Some(running) = start("issue-writing-undone") else {
        return;
    };
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let settings = ahjo_testkit::fresh_dir("issue-writing-undone-settings");
    agent_writes(&running, "description", "One.\nTwo.\nThree.");
    let cx = open(cx, &running.url, &settings.join("app.json"));
    click(cx, "issue-part-description");
    write(cx, "Mine.\nTwo.\nThree.");
    agent_writes(&running, "description", "One.\nTwo.\nTheirs.");
    cx.simulate_keystrokes("ctrl-enter");
    until(cx, "both changes", |cx| shows(cx, "conflict-both"));
    let held = running.dir.join(".beads/held");
    std::fs::write(&held, "").unwrap();
    click(cx, "conflict-both");
    until(cx, "on its way", |cx| {
        shows(cx, "issue-field-description") && !shows(cx, "issue-save")
    });
    cx.simulate_keystrokes("ctrl-z");
    std::fs::remove_file(&held).unwrap();
    until(cx, "both saved, his words alone in the field", |cx| {
        running.stored("description") == "Mine.\nTwo.\nTheirs." && shows(cx, "issue-save")
    });
    cx.simulate_keystrokes("ctrl-enter");
    until(cx, "asked, not written over", |cx| shows(cx, "issue-both"));
    assert_eq!(running.stored("description"), "Mine.\nTwo.\nTheirs.");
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
        // Escape leaves the words, Discard takes them out.
        cx.simulate_input("Not this");
        cx.simulate_keystrokes("escape");
        assert!(shows(cx, "issue-comment"));
        click(cx, "issue-comment-discard");
        cx.simulate_keystrokes("escape");
        assert!(shows(cx, "issue-comment"), "Escape keeps them");
        click(cx, "issue-comment-discard");
        click(cx, "issue-confirm-discard");
        assert!(!shows(cx, "issue-comment"));
        click(cx, "issue-field-comment");
        cx.simulate_input("Look at");
        cx.simulate_keystrokes("shift-enter");
        cx.simulate_input("his");
        // Ctrl+Home and Ctrl+End reach the whole text's ends, not the line's.
        cx.simulate_keystrokes("ctrl-home delete");
        cx.simulate_input("L");
        cx.simulate_keystrokes("ctrl-end left left left");
        cx.simulate_input("t");
        // With Shift they select on the way.
        cx.simulate_keystrokes("ctrl-shift-home delete");
        cx.simulate_input("Look at");
        cx.simulate_keystrokes("shift-enter");
        cx.simulate_input("t");
        cx.simulate_keystrokes("ctrl-shift-end");
        cx.simulate_input("his");
        until(cx, "the session to tell", |cx| {
            shows(cx, "issue-comment-tell")
        });
        click(cx, "issue-comment-tell");
        until(cx, "the comment in the session", |_| {
            let text = running.in_session();
            text.contains("My comment on bead demo-1: Read the notes") && text.contains("Look at")
        });
        assert_eq!(running.stored("comments/2/text"), "Look at\nthis");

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
                && shows(cx, "issue-comment-text-said")
        });
        until(cx, "said in one place", |cx| !shows(cx, "status"));
        // Tried again it arrives, and nothing says it did not (ahjo-0q4o).
        std::fs::remove_file(&refuses).unwrap();
        cx.simulate_keystrokes("enter");
        until(cx, "the comment saved after all", |cx| {
            shows(cx, "issue-comment-2") && !shows(cx, "issue-comment")
        });
        assert_eq!(running.stored("comments/3/text"), "Not lost");
        assert!(!shows(cx, "status"));

        std::fs::write(&refuses, "").unwrap();
        cx.simulate_input("Kept");
        cx.simulate_keystrokes("enter");
        until(cx, "the next one kept", |cx| {
            cx.executor().advance_clock(Duration::from_millis(300));
            std::fs::read_to_string(&kept).is_ok_and(|s| s.contains("Kept"))
                && shows(cx, "issue-comment-text-said")
        });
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
        running.stored("comments/4/text") == "Kept"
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
        choose(cx, word, choice);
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
    // Stored is not yet answered: until the state put back is, the app says
    // to try again and keeps the words.
    until(cx, "finished", |cx| {
        if shows(cx, "issue-field-finish") {
            cx.simulate_keystrokes("enter");
        }
        running.stored("status") == "closed" && !shows(cx, "issue-field-finish")
    });
    assert_eq!(running.stored("reason"), "It reads well");
    std::fs::remove_dir_all(settings).unwrap();
}

/// Opens the menu of `word` and chooses `choice` there. What is stored may not
/// be answered yet, and until it is the app refuses another change of the same
/// fact and says to try again: then it is chosen again, as a person does. A
/// choice that is lost without a word is not.
fn choose(cx: &mut VisualTestContext, word: &str, choice: &'static str) {
    until(cx, choice, |cx| {
        if !shows(cx, choice) {
            click(cx, word);
        }
        if !shows(cx, choice) {
            return false;
        }
        click(cx, choice);
        !is_refused(cx)
    });
}

/// Whether the window says the last change must wait; it is told once.
fn is_refused(cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| {
        let shell = window.root::<ahjo_app_shell::Shell>().flatten().unwrap();
        let frame = shell.read(cx).hub().read(cx).frame.clone();
        frame.update(cx, |frame, _| {
            let is_told = (frame.status.as_ref()).is_some_and(|said| {
                said.text
                    .ends_with("still being changed; try again in a moment")
            });
            if is_told {
                frame.status = None;
            }
            is_told
        })
    })
}

fn choose_state(cx: &mut VisualTestContext, choice: &'static str) {
    choose(cx, "issue-what-state", choice);
}

#[gpui::test]
fn why_it_is_finished_is_kept_until_it_is_stored(cx: &mut TestAppContext) {
    let Some(running) = start("issue-writing-finish") else {
        return;
    };
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let settings = ahjo_testkit::fresh_dir("issue-writing-finish-settings");
    let cx = open(cx, &running.url, &settings.join("app.json"));

    // Another change of its state leaves the words alone.
    choose_state(cx, "menu-label-Finish…");
    until(cx, "why", |cx| shows(cx, "issue-field-finish"));
    cx.simulate_input("It reads well");
    choose_state(cx, "menu-label-Put off");
    until(cx, "put off", |_| running.stored("status") == "deferred");

    // Words typed while it is being finished are not dropped with it.
    let held = running.dir.join(".beads/held");
    std::fs::write(&held, "").unwrap();
    // It is taken once the other change was answered.
    until(cx, "on its way", |cx| {
        if shows(cx, "issue-finish") {
            click(cx, "issue-finish");
        }
        !shows(cx, "issue-finish")
    });
    assert!(shows(cx, "issue-field-finish"));
    click(cx, "issue-field-finish");
    cx.simulate_keystrokes("end");
    cx.simulate_input(" and more");
    std::fs::remove_file(&held).unwrap();
    until(cx, "finished, the rest still there", |cx| {
        running.stored("status") == "closed" && shows(cx, "issue-finish")
    });
    assert_eq!(running.stored("reason"), "It reads well");
    // It is closed already: saying so keeps the words too.
    click(cx, "issue-finish");
    until(cx, "refused", |cx| {
        shows(cx, "issue-finish") && shows(cx, "issue-not-saved")
    });
    assert!(shows(cx, "issue-field-finish"));
    assert_eq!(running.stored("reason"), "It reads well");
    until(cx, "said in one place", |cx| !shows(cx, "status"));
    // Given up, nothing says it was refused (ahjo-0q4o).
    click(cx, "issue-finish-discard");
    click(cx, "issue-confirm-discard");
    assert!(!shows(cx, "issue-field-finish"));
    assert!(!shows(cx, "status"));
    std::fs::remove_dir_all(settings).unwrap();
}

#[gpui::test]
fn a_comment_only_not_read_back_is_saved_and_told_once(cx: &mut TestAppContext) {
    let Some(running) = start_with("issue-writing-unread", IMPATIENT) else {
        return;
    };
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let settings = ahjo_testkit::fresh_dir("issue-writing-unread-settings");
    let cx = open(cx, &running.url, &settings.join("app.json"));
    std::fs::write(running.dir.join(".beads/busy-after-change"), "comments\n").unwrap();
    click(cx, "issue-field-comment");
    cx.simulate_input("Only once");
    until(cx, "the session to tell", |cx| {
        shows(cx, "issue-comment-tell")
    });
    click(cx, "issue-comment-tell");
    until(cx, "the session told", |_| {
        running.in_session().contains("Only once")
    });
    // Not back in the field to be sent again.
    until(cx, "the field empty", |cx| !shows(cx, "issue-comment"));
    assert_eq!(running.stored("comments/1/text"), "Only once");
    assert_eq!(running.stored("comments/2/text"), "");
    std::fs::remove_dir_all(settings).unwrap();
}

/// A second issue in the store, demo-2, less urgent than the first.
fn second_issue(running: &Served<Fixture>) -> PathBuf {
    let other = running.dir.join(".beads/demo-2");
    std::fs::create_dir_all(&other).unwrap();
    for (field, text) in [
        ("title", "Later first"),
        ("description", "Other."),
        ("type", "task"),
        // As the first item stands, so that only priority orders them.
        ("status", "in_progress"),
        ("assignee", "alpha · claude-code · medium"),
        ("priority", "4"),
        ("labels", ""),
    ] {
        std::fs::write(other.join(field), text).unwrap();
    }
    other
}

#[gpui::test]
fn why_a_save_failed_is_on_the_status_line_until_it_is_seen_in_place(cx: &mut TestAppContext) {
    let Some(running) = start("issue-writing-seen") else {
        return;
    };
    second_issue(&running);
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let settings = ahjo_testkit::fresh_dir("issue-writing-seen-settings");
    let cx = open(cx, &running.url, &settings.join("app.json"));
    let (held, refuses) = (
        running.dir.join(".beads/held"),
        running.dir.join(".beads/refuses"),
    );
    std::fs::write(&held, "").unwrap();
    std::fs::write(&refuses, "").unwrap();
    click(cx, "issue-card-title-Read the notes");
    until(cx, "the title's field", |cx| shows(cx, "issue-field-title"));
    write(cx, "Read them");
    cx.simulate_keystrokes("enter");
    // It fails while another issue is shown.
    click(cx, "issue-row-demo-2");
    until(cx, "the other issue", |cx| {
        shows(cx, "issue-card-title-Later first")
    });
    std::fs::remove_file(&held).unwrap();
    until(cx, "the failure on the status line", |cx| {
        shows(cx, "status")
    });
    // The keyboard in the list, on the way back, does not take it as read.
    assert!(!shows(cx, "issue-not-saved"));
    click(cx, "issue-row-demo-1");
    until(cx, "said in place, and only there", |cx| {
        shows(cx, "issue-not-saved") && !shows(cx, "status")
    });
    assert_eq!(running.stored("title"), "Read the notes");
    std::fs::remove_dir_all(settings).unwrap();
}

#[gpui::test]
fn the_item_written_on_stays_and_closing_keeps_the_last_words(cx: &mut TestAppContext) {
    let Some(running) = start("issue-writing-close") else {
        return;
    };
    let other = second_issue(&running);
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let settings = ahjo_testkit::fresh_dir("issue-writing-close-settings");
    let kept = settings.join("app.json");
    // Shown as the list's first, never clicked in the list.
    let cx = launch(cx, &running.url, &kept);
    until(cx, "both rows", |cx| {
        shows(cx, "issue-row-demo-1") && shows(cx, "issue-row-demo-2")
    });
    until(cx, "the first item's text", |cx| {
        shows(cx, "issue-card-title-Read the notes") && shows(cx, "issue-part-description")
    });
    click(cx, "issue-field-comment");
    cx.simulate_input("The last");
    // The other becomes the more urgent, and the list's first.
    std::fs::write(running.issue().join("priority"), "4").unwrap();
    std::fs::write(other.join("priority"), "0").unwrap();
    running.changed();
    until(cx, "the list in its new order", |cx| {
        let first = cx.debug_bounds("issue-row-demo-1").unwrap().top();
        cx.debug_bounds("issue-row-demo-2").unwrap().top() < first
    });
    assert!(shows(cx, "issue-card-title-Read the notes"));
    cx.simulate_input(" words");
    // Nowhere to write them: it stays and says so, for new words anew, and
    // closes when asked once more.
    let aside = settings.with_extension("aside");
    std::fs::rename(&settings, &aside).unwrap();
    std::fs::write(&settings, "").unwrap();
    assert!(!cx.simulate_close());
    cx.simulate_input(" of all");
    assert!(!cx.simulate_close());
    assert!(cx.simulate_close());
    std::fs::remove_file(&settings).unwrap();
    std::fs::rename(&aside, &settings).unwrap();
    // At once: nothing waited for the settings to settle.
    assert!(cx.simulate_close());
    let settled = std::fs::read_to_string(&kept).unwrap();
    assert!(settled.contains("The last words of all"), "{settled}");
    std::fs::remove_dir_all(settings).unwrap();
}
