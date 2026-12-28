//! Send's timing against a real tmux (issue #63): Enter waits for the paste
//! to settle, goes only to the process the text went to, and a session's
//! sends never interleave. A send into a just-launched pane waits until the
//! pane is ready for a paste (#242).
//!
//! `agent_seats_submit` drives a real Claude Code or Codex seat and needs a
//! signed-in harness, so it runs only when asked:
//! `AHJO_AGENT_SEATS=claude,codex cargo test -p ahjo-terminals agent_seats_submit`.
//! Linux and macOS only, as tmux is.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ahjo_term::backend::tmux::Socket;
use ahjo_term::backend::{Attaching, Backend, Reply, Stream};
use ahjo_term::engine::{Asked, Engine, NotReady, NotSubmitted, PaneInputBlocked};
use ahjo_testkit::fresh_dir;
use ahjo_testkit::tmux::{Server, eventually, write_script};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Notify, Semaphore};

/// The pane of the only session, once seeded.
async fn seeded_pane(engine: &Engine) -> u32 {
    // The session was made behind the engine's back, and nobody looks.
    engine.fresh().await;
    eventually("the pane seeded", || {
        let snapshot = engine.snapshot();
        let pane = snapshot.sessions.first()?.panes.first()?.clone();
        pane.synced.then_some(pane.id)
    })
    .await
}

/// A session `agent` whose program writes what it reads, `cat -v`, to `file`.
fn cat_session(server: &Server, file: &std::path::Path) {
    server.run(&[
        "new-session",
        "-d",
        "-s",
        "agent",
        "-x",
        "100",
        "-y",
        "30",
        &format!("exec cat -v > {}", file.display()),
    ]);
    server.run(&["set-option", "-w", "-t", "agent", "remain-on-exit", "on"]);
}

/// Ends the pane's `cat` and returns what it read.
async fn read_back(server: &Server, engine: &Engine, pane: u32, file: &std::path::Path) -> String {
    // Ctrl-D twice ends cat even after a line without a newline.
    engine.send_input(pane, b"\x04\x04".to_vec()).await.unwrap();
    eventually("cat to finish", || {
        (server.display("agent", "#{pane_dead}") == "1").then_some(())
    })
    .await;
    let read = std::fs::read_to_string(file).expect("cat wrote the file");
    let _ = std::fs::remove_file(file);
    read
}

fn scratch_file(server: &Server, what: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("{}-63-{what}", server.name))
}

#[tokio::test(flavor = "multi_thread")]
async fn enter_waits_for_the_paste_to_settle() {
    let Some(server) = Server::start() else {
        return;
    };
    let file = scratch_file(&server, "settle");
    cat_session(&server, &file);
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    let started = Instant::now();
    let delivered = engine.deliver(pane, "hello".into(), true).await.unwrap();
    // The text is on the screen, echoed by the terminal, long before Enter.
    eventually("the paste", || {
        server
            .run(&["capture-pane", "-p", "-t", "agent"])
            .contains("hello")
            .then_some(())
    })
    .await;
    delivered.await.expect("tmux took the text and the Enter");
    assert!(
        started.elapsed() >= Duration::from_millis(1200),
        "Enter came {:?} after the send",
        started.elapsed()
    );
    assert_eq!(read_back(&server, &engine, pane, &file).await, "hello\n");
    engine.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pane_modes_and_disabled_input_leave_the_existing_draft_alone() {
    let Some(server) = Server::start() else {
        return;
    };
    let file = scratch_file(&server, "blocked");
    cat_session(&server, &file);
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    server.run(&["send-keys", "-t", "agent", "-l", "draft the user typed"]);
    eventually("the draft on the pane", || {
        server
            .run(&["capture-pane", "-p", "-t", "agent"])
            .contains("draft the user typed")
            .then_some(())
    })
    .await;
    for (command, expected) in [("copy-mode", "copy-mode"), ("choose-tree", "tree-mode")] {
        server.run(&[command, "-t", "agent"]);
        assert_eq!(
            engine.input_blocked(pane).await.unwrap().as_deref(),
            Some(expected)
        );
        for (text, enter) in [
            ("unwanted paste", false),
            ("unwanted prompt", true),
            ("", true),
        ] {
            let error = engine
                .deliver(pane, text.into(), enter)
                .await
                .unwrap()
                .await
                .unwrap_err();
            assert!(error.is::<PaneInputBlocked>(), "{error:#}");
            assert!(format!("{error:#}").contains(expected), "{error:#}");
        }
        assert_eq!(server.display("agent", "#{pane_mode}"), expected);
        server.run(&["send-keys", "-t", "agent", "q"]);
    }
    server.run(&["select-pane", "-t", "agent", "-d"]);
    assert_eq!(
        engine.input_blocked(pane).await.unwrap().as_deref(),
        Some("input-disabled")
    );
    let error = engine
        .deliver(pane, "unwanted prompt".into(), true)
        .await
        .unwrap()
        .await
        .unwrap_err();
    assert!(error.is::<PaneInputBlocked>(), "{error:#}");
    assert_eq!(server.display("agent", "#{pane_input_off}"), "1");
    server.run(&["select-pane", "-t", "agent", "-e"]);
    assert_eq!(
        read_back(&server, &engine, pane, &file).await,
        "draft the user typed"
    );
    engine.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mode_entered_after_the_paste_leaves_the_text_without_enter() {
    let Some(server) = Server::start() else {
        return;
    };
    let file = scratch_file(&server, "mode-after-paste");
    cat_session(&server, &file);
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    // tmux runs this hook after the paste and before Ahjo's distinct submit.
    server.run(&[
        "set-hook",
        "-t",
        "agent",
        "after-paste-buffer",
        "copy-mode -t agent",
    ]);
    let error = engine
        .deliver(pane, "keep this draft".into(), true)
        .await
        .unwrap()
        .await
        .unwrap_err();
    assert!(error.is::<NotSubmitted>(), "{error:#}");
    assert!(error.to_string().contains("withheld Enter"), "{error:#}");
    assert!(error.to_string().contains("copy-mode"), "{error:#}");
    assert_eq!(server.display("agent", "#{pane_mode}"), "copy-mode");
    server.run(&["send-keys", "-t", "agent", "-X", "cancel"]);
    assert_eq!(
        read_back(&server, &engine, pane, &file).await,
        "keep this draft"
    );
    engine.stop().await;
}

/// A recorded screen of a harness, drawn after `first` by a program that
/// writes what it reads, `cat -v`, to `file`.
fn asking_session(server: &Server, fixture: &str, first: &str, file: &std::path::Path) {
    let screen = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../engine/term/tests/fixtures/waiting")
        .join(fixture);
    let program = format!(
        "{first} cat '{}'; stty raw -echo; exec cat -v > '{}'",
        screen.display(),
        file.display()
    );
    // Taller than the recordings, so that none scrolls off.
    let size = ["-x", "120", "-y", "50"];
    let new = ["new-session", "-d", "-s", "agent"];
    server.run(&[&new[..], &size, &[&program]].concat());
    server.run(&["set-option", "-w", "-t", "agent", "remain-on-exit", "on"]);
}

/// The only session's pane, whose screen the engine may not have read.
async fn unread_pane(engine: &Engine) -> u32 {
    engine.fresh().await;
    eventually("the pane listed", || {
        Some(engine.sessions().first()?.panes.first()?.id)
    })
    .await
}

/// ahjo-s06v: a send's Enter chose the marked option, in the user's name.
#[tokio::test(flavor = "multi_thread")]
async fn a_send_with_enter_never_answers_what_a_harness_asks() {
    for (fixture, question) in [
        ("claude-permission.txt", "Do you want to"),
        ("claude-ask.txt", "?"),
        ("claude-trust-unnumbered.txt", "?"),
        ("codex-exec.txt", "?"),
        ("codex-update.txt", "Update available"),
        ("codex-question-words.txt", "Share details."),
        ("codex-form.txt", "Complete your order"),
        ("antigravity-trust.txt", "Do you trust"),
        ("freehand-trust.txt", "Do you trust"),
    ] {
        let Some(server) = Server::start() else {
            return;
        };
        let file = scratch_file(&server, "asks");
        asking_session(&server, fixture, "", &file);
        eventually("the program to read", || {
            (server.display("agent", "#{pane_current_command}") == "cat" && file.exists())
                .then_some(())
        })
        .await;
        let engine = Engine::start(server.socket());
        let pane = unread_pane(&engine).await;
        for text in ["carry on", ""] {
            let sent = engine.deliver(pane, text.into(), true).await.unwrap();
            let error = sent.await.expect_err(fixture);
            assert!(error.is::<Asked>(), "{fixture}: {error:#}");
            assert!(error.to_string().contains(question), "{fixture}: {error:#}");
        }
        // The answer meant for it goes in, and so do the user's keys.
        let answer = engine.deliver_answer(pane, "blue".into()).await.unwrap();
        answer.await.expect(fixture);
        engine.send_input(pane, b"x\r".to_vec()).await.unwrap();
        let read = eventually("the keys", || {
            let read = std::fs::read_to_string(&file).ok()?;
            read.contains('x').then_some(read)
        })
        .await;
        assert!(read.starts_with("blue^Mx"), "{fixture}: {read:?}");
        let _ = std::fs::remove_file(&file);
        engine.stop().await;
    }
}

/// A numbered message in the history, over the composer, holds nothing back.
#[tokio::test(flavor = "multi_thread")]
async fn a_send_goes_in_under_a_numbered_message_already_sent() {
    for (fixture, first) in [
        ("claude-working.txt", "❯ 1. No"),
        ("codex-working.txt", "› 1. Yes"),
        ("antigravity-idle.txt", "❯ 1. No"),
    ] {
        let Some(server) = Server::start() else {
            return;
        };
        let recorded = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../engine/term/tests/fixtures/waiting")
            .join(fixture);
        let recorded = std::fs::read_to_string(recorded).unwrap();
        let mut rows: Vec<&str> = recorded.lines().collect();
        let composer = (rows.iter())
            .rposition(|row| row.contains(['❯', '›']) || row.contains("m>"))
            .unwrap();
        rows.splice(composer - 1..composer - 1, [first, "", "● Understood."]);
        let screen = scratch_file(&server, "answered-screen");
        std::fs::write(&screen, rows.join("\n")).unwrap();
        let file = scratch_file(&server, "answered");
        // Joined to a folder, a full path stands for itself.
        asking_session(&server, screen.to_str().unwrap(), "", &file);
        eventually("the program to read", || {
            let command = server.display("agent", "#{pane_current_command}");
            (command == "cat" && file.exists()).then_some(())
        })
        .await;
        let engine = Engine::start(server.socket());
        let pane = unread_pane(&engine).await;
        let sent = engine.deliver(pane, "carry on".into(), true).await.unwrap();
        sent.await.expect(fixture);
        eventually("the text and its Enter", || {
            (std::fs::read_to_string(&file).ok()? == "carry on^M").then_some(())
        })
        .await;
        for file in [screen, file] {
            let _ = std::fs::remove_file(file);
        }
        engine.stop().await;
    }
}

/// The same for a question that is drawn once the text is in.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_after_the_paste_gets_no_enter() {
    let Some(server) = Server::start() else {
        return;
    };
    let file = scratch_file(&server, "asks-late");
    let first = "stty raw -echo; echo ready; head -c 5 > /dev/null; stty sane;";
    asking_session(&server, "claude-permission.txt", first, &file);
    eventually("the program to read", || {
        let screen = server.run(&["capture-pane", "-p", "-t", "agent"]);
        screen.contains("ready").then_some(())
    })
    .await;
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    let sent = engine.deliver(pane, "hello".into(), true).await.unwrap();
    let error = sent.await.unwrap_err();
    assert!(error.is::<NotSubmitted>(), "{error:#}");
    assert!(error.to_string().contains("Do you want to"), "{error:#}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "");
    let _ = std::fs::remove_file(&file);
    engine.stop().await;
}

/// A question that a harness which has gone left above its shell's prompt is
/// nobody's: the shell takes its line.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_question_left_above_a_shells_prompt_holds_nothing_back() {
    let Some(server) = Server::start() else {
        return;
    };
    let screen = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../engine/term/tests/fixtures/waiting/claude-permission.txt");
    let bash = format!(
        "cat '{}'; PS1='$ ' exec bash --noprofile --norc -i",
        screen.display()
    );
    let new = ["new-session", "-d", "-s", "agent", "-x", "120", "-y", "40"];
    server.run(&[&new[..], &[&bash]].concat());
    eventually("the prompt", || {
        let screen = server.run(&["capture-pane", "-p", "-t", "agent"]);
        screen.contains("Esc to cancel$").then_some(())
    })
    .await;
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    let line = "echo sent-$((6*7))".to_owned();
    let sent = engine.deliver(pane, line, true).await.unwrap();
    sent.await.expect("the shell's own line");
    eventually("the line to run", || {
        let screen = server.run(&["capture-pane", "-p", "-t", "agent"]);
        screen.contains("sent-42").then_some(())
    })
    .await;
    engine.stop().await;
}

/// A second send waits for the first one's Enter, so neither paste lands
/// inside the other's prompt.
#[tokio::test(flavor = "multi_thread")]
async fn sends_to_one_session_never_interleave() {
    let Some(server) = Server::start() else {
        return;
    };
    let file = scratch_file(&server, "order");
    cat_session(&server, &file);
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    let first = engine.deliver(pane, "first".into(), true).await.unwrap();
    let second = engine.deliver(pane, "second".into(), true).await.unwrap();
    let (first, second) = tokio::join!(first, second);
    first.expect("first delivered");
    second.expect("second delivered");
    assert_eq!(
        read_back(&server, &engine, pane, &file).await,
        "first\nsecond\n"
    );
    engine.stop().await;
}

/// A pane respawned while the paste settles runs another process: it gets no
/// Enter, and the send reports its outcome unknown: the text is in the pane.
#[tokio::test(flavor = "multi_thread")]
async fn a_respawned_pane_gets_no_enter() {
    let Some(server) = Server::start() else {
        return;
    };
    let file = scratch_file(&server, "before");
    let after = scratch_file(&server, "after");
    cat_session(&server, &file);
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    let delivered = engine.deliver(pane, "stale".into(), true).await.unwrap();
    eventually("the paste", || {
        server
            .run(&["capture-pane", "-p", "-t", "agent"])
            .contains("stale")
            .then_some(())
    })
    .await;
    server.run(&[
        "respawn-pane",
        "-k",
        "-t",
        "agent",
        &format!("exec cat -v > {}", after.display()),
    ]);
    let error = delivered.await.expect_err("the send reported success");
    // The text went in, its Enter did not: unknown, not refused (#183).
    assert!(error.is::<NotSubmitted>(), "{error:#}");
    assert_eq!(read_back(&server, &engine, pane, &after).await, "");
    let _ = std::fs::remove_file(&file);
    engine.stop().await;
}

/// A fake harness, written to `dir`: it starts slowly, then reads its
/// prompt raw, writing what it reads, `cat -v`, to the file it is given.
/// `prompt` is what it draws first: with `\033[?2004h` it asks for
/// bracketed paste, as Claude Code and Codex do.
fn fake_harness(dir: &std::path::Path, prompt: &str) -> std::path::PathBuf {
    let path = dir.join("fake-agent");
    write_script(
        &path,
        format!(
            "#!/bin/sh\nsleep 1\nprintf 'fake agent starting\\r\\n'\nsleep 0.5\nstty raw -echo\nprintf '{prompt}'\nexec cat -v > \"$1\"\n"
        ),
    );
    path
}

/// As a launch does: a session whose shell is then typed the harness's
/// command line, and its pane once seeded.
async fn launched(
    server: &Server,
    engine: &Engine,
    harness: &std::path::Path,
    file: &std::path::Path,
) -> u32 {
    server.run(&[
        "new-session",
        "-d",
        "-s",
        "agent",
        "-x",
        "100",
        "-y",
        "30",
        "env INPUTRC=/dev/null PS1='$ ' bash --norc --noprofile",
    ]);
    let pane = seeded_pane(engine).await;
    let line = format!("{} {}", harness.display(), file.display());
    server.run(&["send-keys", "-t", "agent", "-l", &line]);
    server.run(&["send-keys", "-t", "agent", "Enter"]);
    pane
}

/// What the fake harness has read so far.
fn read(file: &std::path::Path) -> String {
    std::fs::read_to_string(file).unwrap_or_default()
}

/// Start through the real launch path with a controlled interactive shell.
async fn launched_shell(server: &Server, engine: &Engine, startup: &str) -> u32 {
    server.new_session("bootstrap", 80, 24);
    let rc = server.dir().join("bashrc");
    std::fs::write(&rc, startup).unwrap();
    let shell = server.dir().join("shell");
    write_script(
        &shell,
        format!(
            "#!/bin/sh\nif [ \"$1\" = -c ]; then exec /bin/bash \"$@\"; fi\nexec /bin/bash --noprofile --rcfile '{}' -i\n",
            rc.display()
        ),
    );
    server.run(&["set-option", "-g", "default-shell", shell.to_str().unwrap()]);
    let launch = crate::launch::Launch {
        harness: "shell".into(),
        folder: server.dir().to_string_lossy().into_owned(),
        name: "fresh".into(),
        flags: String::new(),
        user: String::new(),
        install_completion_hooks: false,
        size: None,
        issue: None,
    };
    let result = crate::launch::launch(
        engine,
        &crate::launch::Config::default(),
        &launch,
        Err("none"),
        None,
    )
    .await
    .unwrap();
    engine
        .snapshot()
        .sessions
        .iter()
        .find(|session| session.id == result.id)
        .unwrap()
        .panes[0]
        .id
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paste_into_a_fresh_shell_stays_unsubmitted() {
    let Some(server) = Server::start() else {
        return;
    };
    let engine = Engine::start(server.socket());
    let pane = launched_shell(&server, &engine, "PS1='$ '\n").await;
    let marker = server.dir().join("executed");
    engine
        .deliver_when_ready(
            pane,
            format!("touch {}\nsecond line", marker.display()),
            false,
            Duration::from_secs(10),
        )
        .await
        .unwrap()
        .await
        .unwrap();
    eventually("both lines unsubmitted", || {
        let screen = server.run(&["capture-pane", "-p", "-t", "fresh"]);
        (screen.contains("touch ") && screen.contains("second line")).then_some(())
    })
    .await;
    assert!(!marker.exists());
    engine.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unbracketed_startup_question_gets_no_enter() {
    let Some(server) = Server::start() else {
        return;
    };
    let engine = Engine::start(server.socket());
    let marker = server.dir().join("answered");
    let pane = launched_shell(
        &server,
        &engine,
        &format!(
            "read -p '[Y/n]' answer\nprintf '%s' \"$answer\" > '{}'\n",
            marker.display()
        ),
    )
    .await;
    eventually("startup question", || {
        server
            .run(&["capture-pane", "-p", "-t", "fresh"])
            .contains("[Y/n]")
            .then_some(())
    })
    .await;
    let error = engine
        .deliver_when_ready(
            pane,
            "hello\ntouch bad".into(),
            true,
            Duration::from_secs(3),
        )
        .await
        .unwrap()
        .await
        .unwrap_err();
    assert!(error.is::<NotReady>());
    assert!(!marker.exists());
    engine.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn unready_shell_preserves_half_typed_input() {
    let Some(server) = Server::start() else {
        return;
    };
    server.run(&[
        "new-session",
        "-d",
        "-s",
        "agent",
        "env INPUTRC=/dev/null PS1='$ ' bash --norc --noprofile",
    ]);
    eventually("shell prompt", || {
        server
            .run(&["capture-pane", "-p", "-t", "agent"])
            .lines()
            .any(|l| l.trim_end() == "$")
            .then_some(())
    })
    .await;
    let marker = server.dir().join("executed");
    server.run(&[
        "send-keys",
        "-t",
        "agent",
        "-l",
        &format!("touch {}", marker.display()),
    ]);
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    let error = engine
        .deliver_when_ready(pane, "hello".into(), false, Duration::from_secs(3))
        .await
        .unwrap()
        .await
        .unwrap_err();
    assert!(error.is::<NotReady>());
    assert!(!marker.exists());
    assert!(
        server
            .run(&["capture-pane", "-p", "-t", "agent"])
            .contains("touch ")
    );
    engine.stop().await;
}

/// An unready shell with a background child must remain unchanged.
#[tokio::test(flavor = "multi_thread")]
async fn unready_shell_with_background_child_is_unchanged() {
    let Some(server) = Server::start() else {
        return;
    };
    server.run(&[
        "new-session",
        "-d",
        "-s",
        "agent",
        "env INPUTRC=/dev/null PS1='$ ' bash --norc --noprofile",
    ]);
    server.run(&["send-keys", "-t", "agent", "sleep 30 &", "Enter"]);
    eventually("the shell prompt after starting a child", || {
        let screen = server.run(&["capture-pane", "-p", "-t", "agent"]);
        (screen.contains("sleep 30") && screen.lines().any(|line| line.trim_end() == "$"))
            .then_some(())
    })
    .await;
    let before = server.run(&["capture-pane", "-p", "-t", "agent"]);
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    let error = engine
        .deliver_when_ready(pane, "hello".into(), false, Duration::from_secs(3))
        .await
        .unwrap()
        .await
        .unwrap_err();
    assert!(error.is::<NotReady>());
    assert_eq!(server.run(&["capture-pane", "-p", "-t", "agent"]), before);
    server.run(&["send-keys", "-t", "agent", "kill %1", "Enter"]);
    engine.stop().await;
}

/// #242: a message sent into a just-launched agent waits until the agent
/// has asked for bracketed paste, then arrives whole in its prompt as one
/// paste, unsubmitted. Pasted into the shell before the agent starts, its
/// line break would have run its first line.
#[tokio::test(flavor = "multi_thread")]
async fn a_paste_into_a_fresh_agent_waits_until_it_is_ready() {
    let Some(server) = Server::start() else {
        return;
    };
    let dir = fresh_dir("ahjo-242-ready");
    let harness = fake_harness(&dir, "\\033[?2004h> ");
    let file = dir.join("read");
    let engine = Engine::start(server.socket());
    let pane = launched(&server, &engine, &harness, &file).await;
    let started = Instant::now();
    engine
        .deliver_when_ready(
            pane,
            "line one\nline two".into(),
            false,
            Duration::from_secs(10),
        )
        .await
        .unwrap()
        .await
        .expect("delivered once the agent was ready");
    assert!(
        started.elapsed() >= Duration::from_millis(1500),
        "pasted {:?} after the launch, before the agent was up",
        started.elapsed()
    );
    let whole = "^[[200~line one^Mline two^[[201~";
    eventually("the agent to read the paste", || {
        (read(&file) == whole).then_some(())
    })
    .await;
    engine.stop().await;
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

/// #242: a pane whose program never asks for bracketed paste is never
/// ready: it gets nothing, and the sender hears that it was not ready.
#[tokio::test(flavor = "multi_thread")]
async fn a_fresh_pane_that_never_gets_ready_gets_nothing() {
    let Some(server) = Server::start() else {
        return;
    };
    let dir = fresh_dir("ahjo-242-never");
    let harness = fake_harness(&dir, "> ");
    let file = dir.join("read");
    let engine = Engine::start(server.socket());
    let pane = launched(&server, &engine, &harness, &file).await;
    let started = Instant::now();
    let error = engine
        .deliver_when_ready(pane, "hello".into(), true, Duration::from_secs(4))
        .await
        .unwrap()
        .await
        .expect_err("a pane that never got ready took the paste");
    assert!(error.is::<NotReady>(), "{error:#}");
    assert!(started.elapsed() >= Duration::from_secs(4));
    // The fake has been reading since well before the deadline.
    assert_eq!(read(&file), "");
    engine.stop().await;
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

/// #242: a fresh agent that opens on a question, such as whether to trust
/// the folder, gets nothing: the paste and its line breaks would answer
/// it. The sender hears at once, not at the deadline.
#[tokio::test(flavor = "multi_thread")]
async fn a_fresh_agent_asking_a_question_gets_nothing() {
    let Some(server) = Server::start() else {
        return;
    };
    let dir = fresh_dir("ahjo-242-asks");
    let question = "\\033[?2004h Do you trust the files in this folder?\\r\\n\\r\\n ❯ 1. Yes, proceed\\r\\n   2. No, exit\\r\\n\\r\\n Enter to confirm · Esc to cancel\\r\\n";
    let harness = fake_harness(&dir, question);
    let file = dir.join("read");
    let engine = Engine::start(server.socket());
    let pane = launched(&server, &engine, &harness, &file).await;
    let started = Instant::now();
    let error = engine
        .deliver_when_ready(pane, "yes\nplease".into(), true, Duration::from_secs(20))
        .await
        .unwrap()
        .await
        .expect_err("a question took the paste");
    assert!(error.is::<NotReady>(), "{error:#}");
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "heard only at the deadline: {:?}",
        started.elapsed()
    );
    assert_eq!(read(&file), "");
    engine.stop().await;
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unrecognised_harness_question_receives_nothing() {
    let Some(server) = Server::start() else {
        return;
    };
    let dir = fresh_dir("ahjo-242-unrecognised");
    let harness = fake_harness(&dir, "Continue? [y/N] ");
    let file = dir.join("read");
    let engine = Engine::start(server.socket());
    launched_shell(&server, &engine, "PS1='$ '\n").await;
    let config =
        crate::launch::Config::parse(&format!("harness fake {}", harness.display())).unwrap();
    let request = crate::launch::Launch {
        harness: "fake".into(),
        folder: dir.to_string_lossy().into_owned(),
        name: "agent".into(),
        flags: file.to_string_lossy().into_owned(),
        user: String::new(),
        install_completion_hooks: false,
        size: None,
        issue: None,
    };
    let result = crate::launch::launch(&engine, &config, &request, Err("none"), None)
        .await
        .unwrap();
    assert!(result.warning.is_none(), "{:?}", result.warning);
    let pane = engine
        .snapshot()
        .sessions
        .iter()
        .find(|s| s.id == result.id)
        .unwrap()
        .panes[0]
        .id;
    eventually("question", || {
        server
            .run(&["capture-pane", "-p", "-t", "agent"])
            .contains("[y/N]")
            .then_some(())
    })
    .await;
    let error = engine
        .deliver_when_ready(pane, "yes\nplease".into(), true, Duration::from_secs(3))
        .await
        .unwrap()
        .await
        .unwrap_err();
    assert!(error.is::<NotReady>());
    assert_eq!(read(&file), "");
    engine.stop().await;
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}

/// ahjo-6h05: a text that waits for a launched harness is never for the
/// shell a harness that quit leaves; a launched shell still takes it.
#[tokio::test(flavor = "multi_thread")]
async fn a_text_for_a_harness_that_quit_is_not_run_by_its_shell() {
    let Some(server) = Server::start() else {
        return;
    };
    let engine = Engine::start(server.socket());
    let shell = launched_shell(&server, &engine, "PS1='$ '\n").await;
    let config = crate::launch::Config::parse("harness quits false").unwrap();
    let request = crate::launch::Launch {
        harness: "quits".into(),
        folder: server.dir().to_string_lossy().into_owned(),
        name: "agent".into(),
        flags: String::new(),
        user: String::new(),
        install_completion_hooks: false,
        size: None,
        issue: None,
    };
    let result = crate::launch::launch(&engine, &config, &request, Err("none"), None)
        .await
        .unwrap();
    let sessions = engine.snapshot().sessions;
    let left = sessions.iter().find(|s| s.id == result.id).unwrap().panes[0].id;
    let send = async |pane, name: &str| {
        let marker = server.dir().join(name);
        let line = format!("touch '{}'", marker.display());
        let wait = Duration::from_secs(20);
        let sent = engine.deliver_when_ready(pane, line, true, wait).await;
        (sent.unwrap().await, marker)
    };
    let (sent, ran) = send(left, "ran-in-the-left-shell").await;
    let error = sent.unwrap_err();
    assert!(error.is::<ahjo_term::engine::HarnessGone>(), "{error:#}");
    let (sent, runs) = send(shell, "ran-in-the-asked-shell").await;
    sent.unwrap();
    eventually("the launched shell to run it", || {
        runs.exists().then_some(())
    })
    .await;
    assert!(!ran.exists());
    engine.stop().await;
}

/// ahjo-z6xf: the shell a harness left is known by what read the terminal
/// as the harness was started: one inside the pane's first shell, or one
/// Ahjo has no name for.
#[tokio::test(flavor = "multi_thread")]
async fn a_harness_that_quit_is_told_from_any_shell_it_was_started_in() {
    let Some(server) = Server::start() else {
        return;
    };
    let engine = Engine::start(server.socket());
    let other = server.dir().join("elvish");
    std::fs::copy("/bin/bash", &other).unwrap();
    let config = crate::launch::Config::parse("harness quits false").unwrap();
    for (name, start) in [
        ("inside", "/bin/bash".to_owned()),
        ("unknown", format!("exec '{}'", other.display())),
    ] {
        let rc = server.dir().join("bashrc");
        let startup = format!(
            "PS1='$ '\nif [ -z \"$IN\" ]; then IN=1 {start} --noprofile --rcfile '{}' -i; fi\n",
            rc.display()
        );
        if name == "inside" {
            launched_shell(&server, &engine, &startup).await;
        } else {
            std::fs::write(&rc, &startup).unwrap();
        }
        let request = crate::launch::Launch {
            harness: "quits".into(),
            folder: server.dir().to_string_lossy().into_owned(),
            name: name.into(),
            flags: String::new(),
            user: String::new(),
            install_completion_hooks: false,
            size: None,
            issue: None,
        };
        let result = crate::launch::launch(&engine, &config, &request, Err("none"), None)
            .await
            .unwrap();
        assert_eq!(result.warning, None, "{name}");
        let sessions = engine.snapshot().sessions;
        let pane = sessions.iter().find(|s| s.id == result.id).unwrap().panes[0].id;
        let marker = server.dir().join(format!("ran-{name}"));
        let line = format!("touch '{}'", marker.display());
        let sent = engine
            .deliver_when_ready(pane, line, true, Duration::from_secs(20))
            .await
            .unwrap()
            .await;
        let error = sent.expect_err(name);
        assert!(
            error.is::<ahjo_term::engine::HarnessGone>(),
            "{name}: {error:#}"
        );
        assert!(!marker.exists(), "{name}");
    }
    engine.stop().await;
}

/// ahjo-z6xf: a shell without job control keeps what it runs in its own
/// process group. A harness at work there is not taken for one that quit.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_harness_at_work_in_a_shell_without_job_control_gets_its_text() {
    let Some(server) = Server::start() else {
        return;
    };
    let engine = Engine::start(server.socket());
    let other = server.dir().join("elvish");
    std::fs::copy("/bin/bash", &other).unwrap();
    let harness = server.dir().join("works");
    write_script(
        &harness,
        "#!/bin/sh\nprintf '\\033[?2004h'\nexec cat > \"$1\"\n",
    );
    let rc = server.dir().join("bashrc");
    // At the prompt: bash takes it back after its startup file.
    let known = "PS1='$ '\nPROMPT_COMMAND='set +m'\n".to_owned();
    let unknown = format!(
        "{known}if [ -z \"$IN\" ]; then export IN=1; exec '{}' --noprofile --rcfile '{}' -i; fi\n",
        other.display(),
        rc.display()
    );
    for (name, startup) in [("known", known), ("unknown", unknown)] {
        if name == "known" {
            launched_shell(&server, &engine, &startup).await;
        } else {
            std::fs::write(&rc, &startup).unwrap();
        }
        let file = server.dir().join(format!("read-{name}"));
        let line = format!("harness works {}", harness.display());
        let config = crate::launch::Config::parse(&line).unwrap();
        let request = crate::launch::Launch {
            harness: "works".into(),
            folder: server.dir().to_string_lossy().into_owned(),
            name: name.into(),
            flags: format!("'{}'", file.display()),
            user: String::new(),
            install_completion_hooks: false,
            size: None,
            issue: None,
        };
        let result = crate::launch::launch(&engine, &config, &request, Err("none"), None)
            .await
            .unwrap();
        assert_eq!(result.warning, None, "{name}");
        eventually("the harness at work", || file.exists().then_some(())).await;
        let sessions = engine.snapshot().sessions;
        let pane = sessions.iter().find(|s| s.id == result.id).unwrap().panes[0].id;
        let wait = Duration::from_secs(20);
        let sent = engine.deliver_when_ready(pane, "a brief".into(), true, wait);
        let sent = sent.await.unwrap().await;
        sent.unwrap_or_else(|error| panic!("{name}: {error:#}"));
        eventually("the brief", || {
            read(&file).contains("a brief").then_some(())
        })
        .await;
    }
    engine.stop().await;
}

/// ahjo-5hx9: a harness that a shell's script runs gets its text. Once it has
/// quit, a `read` the script is left at gets none: later lines of that text
/// could reach the shell the script was started from.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_harness_in_a_shells_script_gets_its_text_and_the_script_none() {
    let Some(server) = Server::start() else {
        return;
    };
    let engine = Engine::start(server.socket());
    let harness = server.dir().join("works");
    write_script(
        &harness,
        "#!/bin/sh\nprintf '\\033[?2004h'\n: > \"$1\"\nIFS= read -r line\nprintf '%s' \"$line\" > \"$1\"\n",
    );
    let script = server.dir().join("wrapper.sh");
    write_script(
        &script,
        format!(
            "'{}' \"$1\"\n: > \"$1.over\"\nIFS= read -r line\nprintf '%s' \"$line\" > \"$1.over\"\n",
            harness.display()
        ),
    );
    launched_shell(&server, &engine, "PS1='$ '\n").await;
    let file = server.dir().join("read-by-harness");
    let over = server.dir().join("read-by-harness.over");
    let config = crate::launch::Config::parse("harness script bash").unwrap();
    let request = crate::launch::Launch {
        harness: "script".into(),
        folder: server.dir().to_string_lossy().into_owned(),
        name: "script".into(),
        flags: format!("'{}' '{}'", script.display(), file.display()),
        user: String::new(),
        install_completion_hooks: false,
        size: None,
        issue: None,
    };
    let result = crate::launch::launch(&engine, &config, &request, Err("none"), None)
        .await
        .unwrap();
    eventually("the harness at work", || file.exists().then_some(())).await;
    let sessions = engine.snapshot().sessions;
    let pane = sessions.iter().find(|s| s.id == result.id).unwrap().panes[0].id;
    let wait = Duration::from_secs(20);
    let sent = engine.deliver_when_ready(pane, "a brief".into(), true, wait);
    sent.await.unwrap().await.unwrap();
    eventually("the brief", || {
        read(&file).contains("a brief").then_some(())
    })
    .await;

    eventually("the script without its harness", || {
        over.exists().then_some(())
    })
    .await;
    let sent = engine.deliver_when_ready(pane, "another".into(), true, wait);
    let error = sent.await.unwrap().await.expect_err("the script got it");
    assert!(error.is::<ahjo_term::engine::HarnessGone>(), "{error:#}");
    assert_eq!(read(&over), "");
    engine.stop().await;
}

/// ahjo-z6xf: a session marked as a harness's before the engine has listed
/// it, as a launch that did not attach marks it, is one all the same. Which
/// shell it was started from is not known then; a shell inside the pane's
/// first one is told by its name.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_marked_before_it_is_listed_still_runs_a_harness() {
    let Some(server) = Server::start() else {
        return;
    };
    let engine = Engine::start(server.socket());
    engine.ready().await;
    let shell = "/bin/bash --noprofile --norc -i";
    for (name, shell) in [
        ("first", format!("exec {shell}")),
        #[cfg(target_os = "linux")]
        ("inside", format!("/bin/bash -c '{shell}; true'")),
    ] {
        let id = server.run(&["new-session", "-d", "-P", "-F", "#{session_id}", &shell]);
        let id = id.trim();
        engine.runs_harness(id);
        engine.fresh().await;
        let pane = eventually("its pane", || {
            let sessions = engine.snapshot().sessions;
            let pane = sessions.iter().find(|s| s.id == id)?.panes.first()?.id;
            engine.text(pane).map(|_| pane)
        })
        .await;
        // Its prompt again, now that it is followed: it could take a paste.
        server.run(&["send-keys", "-t", id, "Enter"]);
        let marker = server.dir().join(name);
        let line = format!("touch '{}'", marker.display());
        let error = engine
            .deliver_when_ready(pane, line, true, Duration::from_secs(20))
            .await
            .unwrap()
            .await
            .expect_err(name);
        assert!(
            error.is::<ahjo_term::engine::HarnessGone>(),
            "{name}: {error:#}"
        );
        assert!(!marker.exists(), "{name}");
    }
    engine.stop().await;
}

/// A tmux server whose followers are held back or lost.
pub(super) struct Interrupted {
    socket: Socket,
    /// No follower attaches until it has a permit.
    opens: Arc<Semaphore>,
    /// The next follower to press Enter is lost before tmux's answer. Its
    /// own client stays until `lets_go` has a permit, so tmux does press it.
    ends_at_enter: Arc<AtomicBool>,
    lets_go: Arc<Semaphore>,
    /// The server answers no listing, which `unheard` counts, and lets no
    /// follower attach.
    is_silent: Arc<AtomicBool>,
    unheard: Arc<AtomicUsize>,
    /// Each listing says in `begun` that tmux has answered it, and is told
    /// that answer once `replies` has a permit for it.
    is_slow: Arc<AtomicBool>,
    begun: Arc<Notify>,
    replies: Arc<Semaphore>,
    /// Runs once tmux has made the next session, before that is told.
    pub(super) once_made: Arc<Mutex<Option<OnceMade>>>,
}

type OnceMade = Box<dyn FnOnce() + Send>;

impl Interrupted {
    pub(super) fn new(server: &Server) -> Interrupted {
        Interrupted {
            socket: server.socket(),
            opens: Arc::new(Semaphore::new(1)),
            ends_at_enter: Arc::default(),
            lets_go: Arc::new(Semaphore::new(0)),
            is_silent: Arc::default(),
            unheard: Arc::default(),
            is_slow: Arc::default(),
            begun: Arc::default(),
            replies: Arc::new(Semaphore::new(0)),
            once_made: Arc::default(),
        }
    }
}

impl Backend for Interrupted {
    fn launch_gate(&self, channel: &str) -> Option<String> {
        self.socket.launch_gate(channel)
    }
    fn has_pane_modes(&self) -> bool {
        self.socket.has_pane_modes()
    }
    fn create_session<'a>(
        &'a self,
        spec: &'a ahjo_term::SessionSpec,
    ) -> Reply<'a, ahjo_term::SessionRef> {
        self.socket.create_session(spec)
    }
    fn kill_session<'a>(&'a self, session: &'a ahjo_term::SessionRef) -> Reply<'a, ()> {
        self.socket.kill_session(session)
    }
    fn command<'a>(&'a self, args: &'a [&'a str]) -> Reply<'a, String> {
        if args[0] == "list-sessions" && self.is_silent.load(Ordering::SeqCst) {
            self.unheard.fetch_add(1, Ordering::SeqCst);
            return Box::pin(async { anyhow::bail!("no answer") });
        }
        if args[0] == "new-session" {
            return Box::pin(async move {
                let made = self.socket.command(args).await;
                if let Some(then) = self.once_made.lock().unwrap().take() {
                    then();
                }
                made
            });
        }
        if args[0] == "list-sessions" && self.is_slow.load(Ordering::SeqCst) {
            return Box::pin(async move {
                let reply = self.socket.command(args).await;
                self.begun.notify_one();
                self.replies.acquire().await?.forget();
                reply
            });
        }
        self.socket.command(args)
    }
    fn size<'a>(&'a self, session: &'a str, cols: u16, rows: u16) -> Reply<'a, ()> {
        self.socket.size(session, cols, rows)
    }
    fn stream<'a>(&'a self, args: &'a [&'a str]) -> Reply<'a, Stream> {
        self.socket.stream(args)
    }
    fn attach<'a>(&'a self, session: &'a str) -> Attaching<'a> {
        Box::pin(async move {
            drop(self.opens.acquire().await?);
            anyhow::ensure!(!self.is_silent.load(Ordering::SeqCst), "no answer");
            let mut client = self.socket.attach(session).await?;
            if !self.ends_at_enter.load(Ordering::SeqCst) {
                return Ok(client);
            }
            let (app_read, mut to_app) = tokio::io::duplex(64 * 1024);
            let (from_app, app_write) = tokio::io::duplex(64 * 1024);
            let mut reader =
                std::mem::replace(&mut client.reader, Box::pin(BufReader::new(app_read)));
            let mut writer = std::mem::replace(&mut client.writer, Box::pin(app_write));
            let watcher = client.watcher.take();
            let (ends, lets_go) = (self.ends_at_enter.clone(), self.lets_go.clone());
            tokio::spawn(async move {
                let _watcher = watcher;
                let mut asked = BufReader::new(from_app);
                let (mut line, mut answer) = (Vec::new(), Vec::new());
                loop {
                    tokio::select! {
                        read = asked.read_until(b'\n', &mut line) => {
                            if read.unwrap_or(0) == 0 {
                                break;
                            }
                            let presses = String::from_utf8_lossy(&line).contains(" Enter'");
                            if presses && ends.swap(false, Ordering::SeqCst) {
                                drop(to_app);
                                let _ = writer.write_all(&line).await;
                                let _ = writer.flush().await;
                                let _ = lets_go.acquire().await;
                                return;
                            }
                            if writer.write_all(&line).await.is_err() || writer.flush().await.is_err() {
                                break;
                            }
                            line.clear();
                        }
                        read = reader.read_until(b'\n', &mut answer) => {
                            if read.unwrap_or(0) == 0 || to_app.write_all(&answer).await.is_err() {
                                break;
                            }
                            answer.clear();
                        }
                    }
                }
                let _ = writer.shutdown().await;
            });
            Ok(client)
        })
    }
}

/// ahjo-z6xf: a launch the engine did not attach to in time types no command,
/// so no agent is there to wait for. A text for it goes into no shell, one
/// Ahjo has no name for either.
#[tokio::test(flavor = "multi_thread")]
async fn a_text_for_an_agent_that_was_never_started_goes_into_no_shell() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("bootstrap", 80, 24);
    let other = server.dir().join("elvish");
    std::fs::copy("/bin/bash", &other).unwrap();
    let shell = server.dir().join("shell");
    write_script(
        &shell,
        format!(
            "#!/bin/sh\nif [ \"$1\" = -c ]; then exec /bin/bash \"$@\"; fi\nexec '{}' --noprofile --norc -i\n",
            other.display()
        ),
    );
    server.run(&["set-option", "-g", "default-shell", shell.to_str().unwrap()]);
    let mut held_back = Interrupted::new(&server);
    let opens = Arc::new(Semaphore::new(0));
    held_back.opens = opens.clone();
    let engine = Engine::start(held_back);
    let config = crate::launch::Config::parse("harness works cat").unwrap();
    let request = crate::launch::Launch {
        harness: "works".into(),
        folder: server.dir().to_string_lossy().into_owned(),
        name: "agent".into(),
        flags: String::new(),
        user: String::new(),
        install_completion_hooks: false,
        size: None,
        issue: None,
    };
    let result = crate::launch::launch(&engine, &config, &request, Err("none"), None)
        .await
        .unwrap();
    let warning = result.warning.unwrap();
    assert!(warning.contains("works did not start"), "{warning}");

    opens.add_permits(1);
    let pane = eventually("its pane", || {
        let sessions = engine.snapshot().sessions;
        let pane = sessions
            .iter()
            .find(|s| s.id == result.id)?
            .panes
            .first()?
            .id;
        engine.text(pane).map(|_| pane)
    })
    .await;
    // Its prompt again, now that it is followed: it could take a paste.
    server.run(&["send-keys", "-t", &result.id, "Enter"]);
    let marker = server.dir().join("ran");
    let line = format!("touch '{}'", marker.display());
    let sent = engine.deliver_when_ready(pane, line, true, Duration::from_secs(20));
    let error = sent
        .await
        .unwrap()
        .await
        .expect_err("it went into the shell");
    assert!(error.is::<ahjo_term::engine::HarnessGone>(), "{error:#}");
    assert!(!marker.exists());
    engine.stop().await;
}

/// ahjo-z6xf: a launch can fail after its Enter was sent, when the client
/// that sent it is lost before tmux answers. The agent comes up all the same,
/// and a text that waits for it gets there.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_that_came_up_though_its_launch_failed_gets_its_text() {
    let Some(server) = Server::start() else {
        return;
    };
    let lost = Interrupted::new(&server);
    lost.ends_at_enter.store(true, Ordering::SeqCst);
    let (ends, lets_go) = (lost.ends_at_enter.clone(), lost.lets_go.clone());
    let engine = Engine::start(lost);
    launched_shell(&server, &engine, "PS1='$ '\n").await;
    // It says that it takes a paste with each line it reads.
    let harness = server.dir().join("works");
    write_script(
        &harness,
        "#!/bin/sh\n: > \"$1\"\nwhile IFS= read -r line; do printf '\\033[?2004h'; printf '%s\\n' \"$line\" >> \"$1\"; done\n",
    );
    let file = server.dir().join("read");
    let config = format!("harness works {}", harness.display());
    let config = crate::launch::Config::parse(&config).unwrap();
    let request = crate::launch::Launch {
        harness: "works".into(),
        folder: server.dir().to_string_lossy().into_owned(),
        name: "agent".into(),
        flags: format!("'{}'", file.display()),
        user: String::new(),
        install_completion_hooks: false,
        size: None,
        issue: None,
    };
    let result = crate::launch::launch(&engine, &config, &request, Err("none"), None)
        .await
        .unwrap();
    let warning = result.warning.unwrap();
    assert!(warning.contains("works did not start"), "{warning}");
    assert!(!ends.load(Ordering::SeqCst), "lost at its Enter");
    eventually("the agent, up all the same", || file.exists().then_some(())).await;
    lets_go.add_permits(1);

    engine.fresh().await;
    let pane = eventually("its pane, followed anew", || {
        let sessions = engine.snapshot().sessions;
        let pane = sessions
            .iter()
            .find(|s| s.id == result.id)?
            .panes
            .first()?
            .id;
        engine.text(pane).map(|_| pane)
    })
    .await;
    server.run(&["send-keys", "-t", &result.id, "Enter"]);
    let wait = Duration::from_secs(20);
    let sent = engine.deliver_when_ready(pane, "a brief".into(), true, wait);
    sent.await.unwrap().await.unwrap();
    eventually("the brief", || {
        read(&file).contains("a brief").then_some(())
    })
    .await;
    engine.stop().await;
}

/// ahjo-z6xf: a session is still an agent's once the client that followed it
/// is gone and another follows. One marked that no listing holds is not kept:
/// a tmux that starts again gives its id to another.
#[tokio::test(flavor = "multi_thread")]
async fn the_mark_of_a_harness_lasts_as_long_as_its_session() {
    let Some(server) = Server::start() else {
        return;
    };
    let shell = "exec /bin/bash --noprofile --norc -i";
    let new = || {
        let id = server.run(&["new-session", "-d", "-P", "-F", "#{session_id}", shell]);
        id.trim().to_owned()
    };
    let first = new();
    let engine = Engine::start(server.socket());
    // The engine's own process attaches each time: only when tells them apart.
    let followed_since = || {
        let args = ["list-clients", "-t", &first, "-F", "#{client_created}"];
        server.run(&args).trim().parse::<u64>().ok()
    };
    let pane_of = |id: String| {
        let engine = &engine;
        async move {
            eventually("its pane", || {
                let sessions = engine.snapshot().sessions;
                let pane = sessions.iter().find(|s| s.id == id)?.panes.first()?.id;
                engine.text(pane).map(|_| pane)
            })
            .await
        }
    };
    pane_of(first.clone()).await;
    engine.runs_harness(&first);
    let before = eventually("a follower", followed_since).await;
    eventually("the next second", || {
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
        (now > before).then_some(())
    })
    .await;
    server.run(&["detach-client", "-s", &first]);
    eventually("another follower", || {
        followed_since().filter(|since| *since > before)
    })
    .await;
    let pane = pane_of(first.clone()).await;
    let wait = Duration::from_secs(20);
    let brief = engine.deliver_when_ready(pane, "true".into(), true, wait);
    let error = brief.await.unwrap().await.unwrap_err();
    assert!(error.is::<ahjo_term::engine::HarnessGone>(), "{error:#}");

    // The id of the next session to come.
    let number: u32 = first.trim_start_matches('$').parse().unwrap();
    let next = format!("${}", number + 1);
    engine.runs_harness(&next);
    engine.fresh().await;
    assert_eq!(new(), next);
    engine.fresh().await;
    let pane = pane_of(next.clone()).await;
    // Its prompt again, now that it is followed: it turns bracketed paste on.
    server.run(&["send-keys", "-t", &next, "Enter"]);
    let marker = server.dir().join("ran");
    let line = format!("touch '{}'", marker.display());
    let sent = engine.deliver_when_ready(pane, line, true, wait);
    sent.await.unwrap().await.unwrap();
    eventually("the shell runs it", || marker.exists().then_some(())).await;
    engine.stop().await;
}

/// ahjo-6h05: a harness that never started leaves a shell that may read
/// with bracketed paste off. It is told from a harness still to come.
#[tokio::test(flavor = "multi_thread")]
async fn a_shell_without_bracketed_paste_counts_as_the_harness_gone() {
    let Some(server) = Server::start() else {
        return;
    };
    let engine = Engine::start(server.socket());
    let rc = "PS1='$ '\nbind 'set enable-bracketed-paste off'\n";
    let pane = launched_shell(&server, &engine, rc).await;
    let sessions = engine.snapshot().sessions;
    let session = sessions.iter().find(|s| s.name == "fresh").unwrap();
    engine.runs_harness(&session.id);
    let marker = server.dir().join("ran");
    let line = format!("touch '{}'", marker.display());
    let error = engine
        .deliver_when_ready(pane, line, true, Duration::from_secs(20))
        .await
        .unwrap()
        .await
        .unwrap_err();
    assert!(error.is::<ahjo_term::engine::HarnessGone>(), "{error:#}");
    assert!(!marker.exists());
    engine.stop().await;
}

/// ahjo-zj1r: a text for the agent in a pane looks at the pane itself just
/// before the paste and before its Enter: the shell gets neither.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_text_for_the_agent_there_never_goes_to_its_shell() {
    let Some(server) = Server::start() else {
        return;
    };
    let engine = Engine::start(server.socket());
    let pane = launched_shell(&server, &engine, "PS1='$ '\n").await;
    let screen = || server.run(&["capture-pane", "-p", "-t", "fresh"]);
    let runs = |program: &str| {
        let is_it = server.display("fresh", "#{pane_current_command}") == program;
        is_it.then_some(())
    };
    eventually("the shell", || screen().contains('$').then_some(())).await;
    let ran = server.dir().join("ran");
    let line = format!("touch '{}'", ran.display());
    for enter in [true, false] {
        let sent = engine
            .deliver_to_agent(pane, line.clone(), enter, None)
            .await;
        let error = sent.unwrap().await.unwrap_err();
        assert!(error.is::<ahjo_term::engine::HarnessGone>(), "{error:#}");
        assert!(!screen().contains("touch"), "{}", screen());
    }

    let file = scratch_file(&server, "agent-only");
    let agent = format!("cat > '{}'", file.display());
    server.run(&["send-keys", "-t", "fresh", &agent, "Enter"]);
    eventually("the agent", || runs("cat")).await;
    let sent = engine
        .deliver_to_agent(pane, "a note".into(), true, None)
        .await;
    sent.unwrap().await.unwrap();
    eventually("the note", || {
        (std::fs::read_to_string(&file).ok()? == "a note\n").then_some(())
    })
    .await;

    // It quits with the text in it, before the Enter.
    let sent = engine
        .deliver_to_agent(pane, line, true, None)
        .await
        .unwrap();
    eventually("the paste", || screen().contains("touch").then_some(())).await;
    server.run(&["send-keys", "-t", "fresh", "C-c"]);
    let error = sent.await.unwrap_err();
    assert!(error.is::<NotSubmitted>(), "{error:#}");
    assert!(!ran.exists());
    let _ = std::fs::remove_file(&file);
    engine.stop().await;
}

/// A harness the user has signed in, and how to get past its first screen.
struct Harness {
    name: &'static str,
    /// On screen once the prompt takes text.
    ready: &'static str,
    trust: Trust,
}

/// The harness's question whether to trust the folder.
struct Trust {
    /// On screen while it asks.
    asks: &'static str,
    /// The tmux key that moves to yes, if yes is not the default.
    to_yes: Option<&'static str>,
    /// On screen once yes is chosen.
    yes: &'static str,
}

const HARNESSES: [Harness; 2] = [
    Harness {
        name: "claude",
        ready: "❯",
        trust: Trust {
            asks: "trust this folder",
            to_yes: Some("Down"),
            yes: "❯ Yes",
        },
    },
    Harness {
        name: "codex",
        ready: "›",
        trust: Trust {
            asks: "Trust this folder",
            to_yes: None,
            yes: "› 1. Trust",
        },
    },
];

/// Polls the pane's screen until `check` passes, for up to `limit`.
async fn screen_until(
    server: &Server,
    limit: Duration,
    what: &str,
    check: impl Fn(&str) -> bool,
) -> String {
    let deadline = Instant::now() + limit;
    loop {
        let screen = server.run(&["capture-pane", "-p", "-t", "seat"]);
        if check(&screen) {
            return screen;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {what}; screen:\n{screen}"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// Starts the harness in a scratch tmux and leaves it at an empty prompt.
async fn seat(server: &Server, harness: &Harness, folder: &std::path::Path) {
    server.run(&[
        "new-session",
        "-d",
        "-s",
        "seat",
        "-x",
        "120",
        "-y",
        "40",
        "-c",
        &folder.display().to_string(),
        harness.name,
    ]);
    let trust = &harness.trust;
    let screen = screen_until(server, Duration::from_secs(60), "the harness", |s| {
        s.contains(trust.asks) || s.contains(harness.ready)
    })
    .await;
    if screen.contains(trust.asks) {
        // The question is drawn a moment before it takes keys, and Enter on
        // the default answer may quit.
        let deadline = Instant::now() + Duration::from_secs(30);
        while let Some(key) = trust.to_yes
            && !server
                .run(&["capture-pane", "-p", "-t", "seat"])
                .contains(trust.yes)
        {
            assert!(
                Instant::now() < deadline,
                "{} never chose yes",
                harness.name
            );
            server.run(&["send-keys", "-t", "seat", key]);
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        screen_until(server, Duration::from_secs(10), "yes", |s| {
            s.contains(trust.yes)
        })
        .await;
        server.run(&["send-keys", "-t", "seat", "Enter"]);
        screen_until(server, Duration::from_secs(60), "the prompt", |s| {
            !s.contains(trust.asks) && s.contains(harness.ready)
        })
        .await;
    }
    // The prompt is drawn a moment before it takes input.
    tokio::time::sleep(Duration::from_secs(2)).await;
}

/// Asks for a sum the text does not contain, so the answer on screen proves
/// the prompt was submitted and read.
fn prompt(round: u32, padding: usize) -> (String, String) {
    let mut text = format!("Do not use any tools. Reply with only the result of 6300 + {round}.");
    for line in 1..=padding {
        text.push_str(&format!(
            "\nPadding line {line}: ignore this line, it only makes the paste large."
        ));
    }
    (text, format!("{}", 6300 + round))
}

/// Issue #63: Send submits to a real agent seat every time, a large
/// bracketed paste included.
#[tokio::test(flavor = "multi_thread")]
async fn agent_seats_submit() {
    let Ok(wanted) = std::env::var("AHJO_AGENT_SEATS") else {
        eprintln!("skipping: set AHJO_AGENT_SEATS=claude,codex to drive real agent seats");
        return;
    };
    for name in wanted.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        let harness = HARNESSES
            .iter()
            .find(|h| h.name == name)
            .unwrap_or_else(|| panic!("no harness called {name}"));
        let server = Server::start().expect("tmux is installed");
        let folder = std::env::temp_dir().join(format!("{}-63-seat", server.name));
        std::fs::create_dir_all(&folder).unwrap();
        seat(&server, harness, &folder).await;
        let engine = Engine::start(server.socket());
        let pane = seeded_pane(&engine).await;
        // A large paste, a one-liner, and a few lines.
        for (round, padding) in [(1, 800), (2, 0), (3, 12)] {
            let (text, answer) = prompt(round, padding);
            engine
                .deliver(pane, text, true)
                .await
                .unwrap()
                .await
                .unwrap_or_else(|e| panic!("{name}: round {round}: {e:#}"));
            screen_until(
                &server,
                Duration::from_secs(120),
                &format!("{name} to answer round {round} with {answer}"),
                |s| s.contains(&answer),
            )
            .await;
        }
        engine.stop().await;
        drop(server);
        let _ = std::fs::remove_dir_all(&folder);
    }
}

/// ahjo-72ri: a session whose control client ends while its server answers no
/// listing may well live. It stays listed until a listing lacks it.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_stays_listed_until_a_listing_lacks_it() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("agent", 80, 24);
    let silent = Interrupted::new(&server);
    let (is_silent, unheard) = (silent.is_silent.clone(), silent.unheard.clone());
    let engine = Engine::start(silent);
    seeded_pane(&engine).await;
    let names = || -> Vec<String> {
        let sessions = engine.sessions().into_iter();
        sessions.map(|session| session.name).collect()
    };

    is_silent.store(true, Ordering::SeqCst);
    server.run(&["detach-client", "-s", "agent"]);
    // Nothing else asks for a listing: the engine has heard that its client
    // ended, and has asked in vain.
    eventually("a listing in vain", || {
        (unheard.load(Ordering::SeqCst) > 0 && engine.unlisted().is_some()).then_some(())
    })
    .await;
    assert_eq!(names(), ["agent"]);

    is_silent.store(false, Ordering::SeqCst);
    let pane = seeded_pane(&engine).await;
    assert!(engine.unlisted().is_none());
    engine.send_input(pane, b"x".to_vec()).await.unwrap();

    let heard = unheard.load(Ordering::SeqCst);
    is_silent.store(true, Ordering::SeqCst);
    server.run(&["new-session", "-d", "-s", "other", "sleep 600"]);
    server.run(&["kill-session", "-t", "agent"]);
    eventually("a listing in vain", || {
        (unheard.load(Ordering::SeqCst) > heard && engine.unlisted().is_some()).then_some(())
    })
    .await;
    assert_eq!(names(), ["agent"]);
    is_silent.store(false, Ordering::SeqCst);
    engine.fresh().await;
    eventually("the one that ended off the list", || {
        (names() == ["other"]).then_some(())
    })
    .await;
    engine.stop().await;
}

/// ahjo-72ri: a session listed just before its server falls silent has no
/// panes yet and gets none. Whoever waits for the others is not kept.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_that_could_not_be_followed_keeps_nobody_waiting() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("agent", 80, 24);
    let mut silent = Interrupted::new(&server);
    let opens = Arc::new(Semaphore::new(0));
    silent.opens = opens.clone();
    let is_silent = silent.is_silent.clone();
    let engine = Engine::start(silent);
    eventually("the session listed", || {
        (engine.sessions().len() == 1).then_some(())
    })
    .await;

    is_silent.store(true, Ordering::SeqCst);
    // It waits already when the follower fails to attach.
    let waits = tokio::time::timeout(Duration::from_secs(20), engine.ready());
    let (waited, ()) = tokio::join!(waits, async { opens.add_permits(1) });
    waited.expect("nothing is left to wait for");
    eventually("a listing in vain", || engine.unlisted()).await;
    assert_eq!(engine.sessions().len(), 1);

    is_silent.store(false, Ordering::SeqCst);
    seeded_pane(&engine).await;
    engine.stop().await;
}

/// ahjo-5cua: a server may answer each listing in time and still not whoever
/// asks while one is under way, who waits for two. That fails no command for
/// the other servers, and it is asked again though nobody looks.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_is_slow_twice_fails_no_command_for_the_others() {
    let (Some(own), Some(other)) = (Server::start(), Server::start()) else {
        return;
    };
    own.new_session("mine", 80, 24);
    other.new_session("theirs", 80, 24);
    let slow = Interrupted::new(&other);
    let (is_slow, begun, replies) = (
        slow.is_slow.clone(),
        slow.begun.clone(),
        slow.replies.clone(),
    );
    let server = |user: Option<&str>, engine| crate::hub::Server {
        user: user.map(str::to_owned),
        engine: Arc::new(engine),
    };
    let hub = crate::hub::Hub::new(vec![
        server(None, Engine::start_lazy(own.socket())),
        server(Some("guest"), Engine::start_lazy(slow)),
    ])
    .unwrap();
    hub.ready().await.unwrap();
    let sessions = hub.sessions();
    let id = |name: &str| sessions.iter().find(|s| s.name == name).unwrap().id.clone();
    let (mine, theirs) = (id("mine"), id("theirs"));

    is_slow.store(true, Ordering::SeqCst);
    let second = async {
        begun.notified().await;
        let asked = hub.ready();
        let answers = async {
            tokio::time::sleep(Duration::from_secs(3)).await;
            // The sessions, and then what is known of each.
            replies.add_permits(2);
        };
        tokio::join!(asked, answers).0
    };
    let (first, second) = tokio::join!(hub.ready(), second);
    first.unwrap();
    second.unwrap();
    hub.session(&mine).unwrap();
    let refused = hub.session(&theirs).map(|_| ()).unwrap_err().to_string();
    assert!(refused.contains("did not answer within"), "{refused}");

    is_slow.store(false, Ordering::SeqCst);
    replies.add_permits(2);
    eventually("the server listed again, unasked", || {
        hub.unlisted().is_empty().then_some(())
    })
    .await;
    hub.ready().await.unwrap();
    hub.session(&theirs).unwrap();
}

/// ahjo-5cua: the listing that finds a server answering again may have begun
/// before the command did, and says nothing of a session made in between.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_answers_again_is_listed_since_the_command_began() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("before", 80, 24);
    let slow = Interrupted::new(&server);
    let (is_slow, begun, replies) = (
        slow.is_slow.clone(),
        slow.begun.clone(),
        slow.replies.clone(),
    );
    let engine = Arc::new(Engine::start_lazy(slow));
    let hub = crate::hub::Hub::new(vec![crate::hub::Server { user: None, engine }]).unwrap();
    hub.ready().await.unwrap();
    is_slow.store(true, Ordering::SeqCst);
    hub.ready().await.unwrap();
    begun.notified().await;
    assert!(!hub.unlisted().is_empty(), "it is silent");

    // It is asked again, says what it holds, and then one more is made.
    begun.notified().await;
    server.new_session("since", 80, 24);
    let answers = async {
        replies.add_permits(2);
        eventually("the server answering again", || {
            hub.unlisted().is_empty().then_some(())
        })
        .await;
        // Past what a command gives a silent server.
        tokio::time::sleep(Duration::from_millis(500)).await;
        is_slow.store(false, Ordering::SeqCst);
        replies.add_permits(2);
    };
    let known = async {
        hub.ready().await.unwrap();
        hub.sessions().len()
    };
    assert_eq!(tokio::join!(known, answers).0, 2);
}
