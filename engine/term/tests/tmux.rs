//! Tests against a real tmux on scratch sockets. Linux and macOS only.
//!
//! Without tmux these tests skip, unless `AHJO_REQUIRE_TMUX=1` (set in CI),
//! where a missing tmux fails them.
#![cfg(unix)]

use std::time::Duration;

use ahjo_term::engine::{Engine, PaneUpdate, Sent, Typed, Typist, Untaken};
use ahjo_term::search::Target;
use ahjo_testkit::tmux::*;

/// A pane can already be in a full-screen mouse application when the first
/// viewer joins. The first frame and a later frame must retain its modes.
#[tokio::test(flavor = "multi_thread")]
async fn an_existing_alternate_screen_keeps_its_mouse_modes_on_attach() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 80, 20);
    server.run(&[
        "send-keys",
        "-t",
        "alpha",
        r"printf '\033[?1049h\033[?1002h\033[?1006hFULLSCREEN'",
        "Enter",
    ]);
    eventually("tmux sees the alternate screen and mouse", || {
        (server.display(
            "alpha",
            "#{alternate_on} #{mouse_button_flag} #{mouse_sgr_flag}",
        ) == "1 1 1")
            .then_some(())
    })
    .await;
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    let mut stream = engine.subscribe(pane).unwrap();
    for update in [stream.screen.take(), engine.screen(pane)] {
        let Some(PaneUpdate::Screen { cols, rows, bytes }) = update else {
            panic!("expected a screen snapshot");
        };
        let mut restored =
            vt100::Parser::new(rows.try_into().unwrap(), cols.try_into().unwrap(), 0);
        restored.process(&bytes);
        let screen = restored.screen();
        assert!(screen.alternate_screen());
        assert_eq!(
            screen.mouse_protocol_mode(),
            vt100::MouseProtocolMode::ButtonMotion
        );
        assert_eq!(
            screen.mouse_protocol_encoding(),
            vt100::MouseProtocolEncoding::Sgr
        );
        assert!(screen.contents().contains("FULLSCREEN"));
    }
    server.run(&[
        "send-keys",
        "-t",
        "alpha",
        r"printf '\033[?1002l\033[?1006l\033[?1049lBACK'",
        "Enter",
    ]);
    eventually("return to the normal screen", || {
        let PaneUpdate::Screen { cols, rows, bytes } = engine.screen(pane)? else {
            return None;
        };
        let mut restored = vt100::Parser::new(rows.try_into().ok()?, cols.try_into().ok()?, 0);
        restored.process(&bytes);
        let screen = restored.screen();
        (!screen.alternate_screen()
            && screen.mouse_protocol_mode() == vt100::MouseProtocolMode::None
            && screen.contents().contains("BACK"))
        .then_some(())
    })
    .await;
    engine.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn broken_utf8_before_clear_matches_tmux() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 80, 10);
    let engine = Engine::start(server.socket());
    eventually("alpha seeded", || {
        all_synced(&engine.snapshot(), &["alpha"]).then_some(())
    })
    .await;
    for (number, broken) in ["\\303", "\\343\\303"].into_iter().enumerate() {
        let marker = format!("clean-{number}");
        let command = format!("printf '{broken}\\033[H\\033[J{marker}\\n'");
        server.run(&["send-keys", "-t", "alpha", &command, "Enter"]);
        eventually("the final output to match tmux", || {
            let theirs = normalise(&capture(&server, "alpha"));
            let ours = normalise(&pane_text(&engine, "alpha")?);
            (theirs
                .lines()
                .any(|line| line.ends_with(&marker) && !line.contains("printf"))
                && ours == theirs)
                .then_some(())
        })
        .await;
    }
    engine.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelled_escape_after_incomplete_utf8_matches_tmux() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 80, 10);
    let engine = Engine::start(server.socket());
    eventually("alpha seeded", || {
        all_synced(&engine.snapshot(), &["alpha"]).then_some(())
    })
    .await;
    for (number, sequence) in [
        "\\033[31\\030",
        "\\033[31\\032",
        "\\033[31\\033]0;title\\007",
        "\\033[31\\033\\033[0m",
        "\\033]0;title\\030",
        "\\033]0;title\\033[0m",
        "\\033\\030",
        "\\033(\\032",
        "\\033P1\\030",
    ]
    .into_iter()
    .enumerate()
    {
        let marker = format!("cancel-{number}");
        let command = format!("printf '\\033[H\\033[J\\303{sequence}{marker}\\n'");
        server.run(&["send-keys", "-t", "alpha", &command, "Enter"]);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let theirs = normalise(&capture(&server, "alpha"));
            let ours = pane_text(&engine, "alpha").map(|text| normalise(&text));
            if theirs
                .lines()
                .any(|line| line.ends_with(&marker) && !line.contains("printf"))
                && ours.as_deref() == Some(theirs.as_str())
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "{marker}: ours={ours:?}, tmux={theirs:?}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    engine.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn holds_every_pane_and_matches_tmux() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 100, 30);
    server.new_session("beta", 80, 24);
    server.run(&[
        "send-keys",
        "-t",
        "alpha",
        "printf 'before %s\\n' start",
        "Enter",
    ]);

    let engine = Engine::start(server.socket());
    eventually("both sessions seeded", || {
        all_synced(&engine.snapshot(), &["alpha", "beta"]).then_some(())
    })
    .await;

    // Output after seeding arrives through %output.
    server.run(&[
        "send-keys",
        "-t",
        "alpha",
        "printf '\\033[1mafter\\033[0m %s\\n' seeding",
        "Enter",
    ]);
    server.run(&["send-keys", "-t", "beta", "seq 1 40", "Enter"]);
    for session in ["alpha", "beta"] {
        eventually(&format!("{session} to match capture-pane"), || {
            let ours = normalise(&pane_text(&engine, session)?);
            let theirs = normalise(&capture(&server, session));
            (ours == theirs).then_some(())
        })
        .await;
    }
    assert!(
        pane_text(&engine, "alpha")
            .unwrap()
            .contains("after seeding")
    );
    assert!(pane_text(&engine, "beta").unwrap().contains("40"));

    // Sessions come and go without a restart.
    server.new_session("gamma", 90, 20);
    server.run(&["kill-session", "-t", "beta"]);
    eventually("gamma to appear and beta to go", || {
        let snapshot = engine.snapshot();
        let names: Vec<&str> = snapshot.sessions.iter().map(|s| s.name.as_str()).collect();
        (all_synced(&snapshot, &["alpha", "gamma"]) && !names.contains(&"beta")).then_some(())
    })
    .await;

    // A split adds a pane, and both panes are followed.
    server.run(&["split-window", "-t", "alpha", "-h", "env PS1='$ ' sh"]);
    eventually("alpha's second pane", || {
        let snapshot = engine.snapshot();
        let alpha = snapshot.sessions.iter().find(|s| s.name == "alpha")?;
        (alpha.panes.len() == 2 && alpha.panes.iter().all(|p| p.synced)).then_some(())
    })
    .await;

    engine.stop().await;
}

/// A line tmux wrapped before the pane was first seen is still one line
/// once seeded, so a viewer selects and finds links across the wrap (#186).
#[tokio::test(flavor = "multi_thread")]
async fn a_line_wrapped_before_seeding_stays_one_line() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 20, 6);
    server.run(&["send-keys", "-t", "alpha", "printf '%030d\\n' 7", "Enter"]);
    eventually("the long line in tmux", || {
        capture(&server, "alpha")
            .contains("0000000007")
            .then_some(())
    })
    .await;
    let engine = Engine::start(server.socket());
    let text = eventually("alpha seeded", || pane_text(&engine, "alpha")).await;
    let long = format!("{:030}", 7);
    assert!(
        text.lines().any(|line| line.ends_with(&long)),
        "the wrapped line was split: {text:?}"
    );
    engine.stop().await;
}

/// Sessions coming and going while we attach and detach never take tmux
/// down. tmux 3.4 crashes if a client detaches while another is halfway
/// through identifying, which the in-process client's handshake avoids.
#[tokio::test(flavor = "multi_thread")]
async fn churn_never_takes_tmux_down() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("keep", 80, 24);
    let engine = Engine::start(server.socket());
    eventually("keep seeded", || {
        all_synced(&engine.snapshot(), &["keep"]).then_some(())
    })
    .await;
    for round in 0..40u64 {
        server.new_session(&format!("a{round}"), 80, 24);
        server.new_session(&format!("b{round}"), 80, 24);
        tokio::time::sleep(Duration::from_millis(round % 5 * 2)).await;
        server.run(&["kill-session", "-t", &format!("a{round}")]);
        server.run(&["kill-session", "-t", &format!("b{round}")]);
    }
    eventually("only keep left", || {
        let snapshot = engine.snapshot();
        (snapshot.sessions.len() == 1 && all_synced(&snapshot, &["keep"])).then_some(())
    })
    .await;
    engine.stop().await;
}

/// Issue #24: when tmux pauses a pane because we fell behind, we continue it
/// and start it over from a capture, which viewers get as a fresh screen.
/// Pausing it by hand stands in for falling behind.
#[tokio::test(flavor = "multi_thread")]
async fn a_paused_pane_is_continued_and_reseeded() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 80, 24);
    let engine = Engine::start(server.socket());
    let pane = eventually("alpha seeded", || {
        let snapshot = engine.snapshot();
        let pane = snapshot.sessions.first()?.panes.first()?.clone();
        pane.synced.then_some(pane.id)
    })
    .await;
    let mut stream = engine.subscribe(pane).unwrap();
    assert!(stream.screen.is_some());

    let client = server.run(&["list-clients", "-F", "#{client_name}"]);
    server.run(&[
        "refresh-client",
        "-t",
        client.trim(),
        "-A",
        &format!("%{pane}:pause"),
    ]);
    let reseeded = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let PaneUpdate::Screen { .. } = stream.updates.recv().await.unwrap() {
                break;
            }
        }
    })
    .await;
    assert!(reseeded.is_ok(), "no fresh screen after the pause");

    // Output flows again, so the pane was continued.
    server.run(&["send-keys", "-t", "alpha", "seq 1 30", "Enter"]);
    eventually("alpha to match capture-pane after the pause", || {
        let ours = normalise(&pane_text(&engine, "alpha")?);
        let theirs = normalise(&capture(&server, "alpha"));
        (ours == theirs && ours.contains("30")).then_some(())
    })
    .await;
    engine.stop().await;
}

/// A history comes among a pane's updates at the place it was read at, also
/// while another pane of the session floods, which lets tmux send output
/// from after the read in front of it (ahjo-nsmw): its last rows are the
/// screen the updates before it draw.
#[tokio::test(flavor = "multi_thread")]
async fn a_history_comes_in_step_with_the_output_around_it() {
    histories_beside("i=0; while :; do i=$((i+1)); echo beside-$i; done").await;
}

/// The other pane writes so much more that nearly every read of the running
/// pane has output from after it in front (ahjo-nsmw).
#[tokio::test(flavor = "multi_thread")]
async fn a_history_comes_while_another_pane_floods() {
    histories_beside("yes beside").await;
}

/// A resize seeds the pane again, also in the middle of a read of its
/// history. The history still comes, and is not told as failed (ahjo-nsmw).
#[tokio::test(flavor = "multi_thread")]
async fn a_history_comes_while_its_window_is_resized_beside_a_flood() {
    let Some(server) = Server::start() else {
        return;
    };
    let print = "i=0; while :; do i=$((i+1)); echo read-$i; done";
    server.run(&[
        "new-session",
        "-d",
        "-s",
        "alpha",
        "-x",
        "80",
        "-y",
        "24",
        print,
    ]);
    server.run(&["new-window", "-d", "-t", "alpha", "yes beside"]);
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    let mut stream = engine.subscribe(pane).unwrap();
    for read in 0_u8..20 {
        // One resize a history, so a slow machine is not resized faster than
        // it reads. It comes part-way through the read, at another moment
        // each time: one before the read has begun does not disturb it.
        engine.history(pane).await.unwrap();
        let part_way = tokio::time::sleep(Duration::from_millis(40 * u64::from(read % 10)));
        tokio::pin!(part_way);
        let mut is_resized = false;
        let reading = async {
            loop {
                let update = tokio::select! {
                    () = &mut part_way, if !is_resized => {
                        resize_alpha(&server, read.into());
                        is_resized = true;
                        continue;
                    }
                    update = stream.updates.recv() => update,
                };
                match update {
                    Ok(PaneUpdate::History(text)) => break text.expect("the pane's history"),
                    Ok(_) => {}
                    // Fell behind: start over, as a client does.
                    Err(_) => {
                        stream = engine.subscribe(pane).unwrap();
                        engine.history(pane).await.unwrap();
                    }
                }
            }
        };
        let text = in_time(&format!("history {read}"), reading).await;
        assert!(text.contains("read-"), "{text}");
        if !is_resized {
            resize_alpha(&server, read.into());
        }
    }
    engine.stop().await;
}

/// A pane seeded again and again while it writes beside a flood runs on
/// without a gap or a repeat, against a real tmux. The order that lost lines
/// (ahjo-30yq) is rare here: `reseed_order.rs` forces it and guards the fix.
#[tokio::test(flavor = "multi_thread")]
async fn a_pane_seeded_beside_a_flood_keeps_every_line() {
    let Some(server) = Server::start() else {
        return;
    };
    let print = "i=0; while :; do i=$((i+1)); echo read-$i; done";
    server.run(&[
        "new-session",
        "-d",
        "-s",
        "alpha",
        "-x",
        "80",
        "-y",
        "24",
        print,
    ]);
    server.run(&["new-window", "-d", "-t", "alpha", "yes beside"]);
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    let mut stream = engine.subscribe(pane).unwrap();
    let mut next = stream.screen.take();
    let mut viewer: Option<vt100::Parser> = None;
    let mut height = 24;
    for seed in 0..20 {
        // The seed at the height last given, and then enough output to see
        // that it runs on. A screen of the height before does not count
        // (this stream fell behind, or tmux paused the pane): the next resize
        // could then come before the engine heard of the last, and a window
        // back at its old height is not seeded again (ahjo-3lpu).
        let (mut is_seeded, mut wrote, mut heard) = (false, 0, 0);
        let seeding = async {
            while wrote < 5 {
                let update = match next.take() {
                    Some(update) => Ok(update),
                    None => stream.updates.recv().await,
                };
                match update {
                    Ok(PaneUpdate::Screen { cols, rows, bytes }) => {
                        is_seeded |= rows == height;
                        let (rows, cols) = (rows.try_into().unwrap(), cols.try_into().unwrap());
                        let mut fresh = vt100::Parser::new(rows, cols, 0);
                        fresh.process(&bytes);
                        viewer = Some(fresh);
                    }
                    Ok(PaneUpdate::Output(bytes)) => {
                        let viewer = viewer.as_mut().expect("a screen first");
                        viewer.process(&bytes);
                        assert_runs_on(&viewer.screen().contents(), "seed", seed);
                        wrote += i32::from(is_seeded);
                        heard += 1;
                    }
                    Ok(PaneUpdate::History(_)) => {}
                    // Fell behind: start over, as a client does.
                    Err(_) => {
                        stream = engine.subscribe(pane).unwrap();
                        next = stream.screen.take();
                    }
                }
            }
        };
        let most = ahjo_testkit::timeout(Duration::from_secs(60));
        let done = tokio::time::timeout(most, seeding).await;
        // Whether the pane stood still or only was not seeded.
        assert!(
            done.is_ok(),
            "seed {seed}, {height} rows high, never came; output heard {heard} times"
        );
        // Each resize seeds the pane again. One a seed, so a slow machine is
        // not resized faster than it seeds.
        height = resize_alpha(&server, seed);
    }
    engine.stop().await;
}

/// Gives alpha's first window another height than its last, its `turn`th, and
/// says which.
fn resize_alpha(server: &Server, turn: i32) -> u16 {
    let rows = if turn % 2 == 0 { 30 } else { 24 };
    let height = rows.to_string();
    server.run(&["resize-window", "-t", "alpha:0", "-x", "80", "-y", &height]);
    rows
}

/// What `does` gives. One that never ends fails, naming `what`; each step has
/// its own time, so a slow machine takes as long as its steps need.
async fn in_time<T>(what: &str, does: impl Future<Output = T>) -> T {
    let most = ahjo_testkit::timeout(Duration::from_secs(60));
    let done = tokio::time::timeout(most, does).await;
    done.unwrap_or_else(|_| panic!("{what} never came"))
}

/// 30 histories of a printing pane, with `beside` running in another.
async fn histories_beside(beside: &str) {
    let Some(server) = Server::start() else {
        return;
    };
    // Both go on until the server is gone, however fast the machine is.
    let print = "i=0; while :; do i=$((i+1)); echo read-$i; done";
    server.run(&[
        "new-session",
        "-d",
        "-s",
        "alpha",
        "-x",
        "80",
        "-y",
        "24",
        print,
    ]);
    server.run(&["new-window", "-d", "-t", "alpha", beside]);
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    let (mut read, mut wrote) = (0, 0);
    while read < 30 {
        let mut stream = engine.subscribe(pane).unwrap();
        let mut viewer = None;
        let mut next = stream.screen.take();
        // Output seen since the history, whose lines have to run on.
        let mut since = None;
        engine.history(pane).await.unwrap();
        let reading = async {
            loop {
                let update = match next.take() {
                    Some(update) => update,
                    None => match stream.updates.recv().await {
                        Ok(update) => update,
                        // Fell behind: start over, as a client does.
                        Err(_) => break,
                    },
                };
                match update {
                    PaneUpdate::Screen { cols, rows, bytes } => {
                        let mut fresh = vt100::Parser::new(
                            rows.try_into().unwrap(),
                            cols.try_into().unwrap(),
                            0,
                        );
                        fresh.process(&bytes);
                        viewer = Some(fresh);
                    }
                    PaneUpdate::Output(bytes) => {
                        wrote += 1;
                        let viewer = viewer.as_mut().expect("a screen first");
                        viewer.process(&bytes);
                        if let Some(since) = &mut since {
                            assert_runs_on(&viewer.screen().contents(), "history", read);
                            *since += 1;
                            if *since == 20 {
                                break;
                            }
                        }
                    }
                    PaneUpdate::History(text) => {
                        let text = text.expect("the pane's history");
                        let lines: Vec<&str> = text.lines().collect();
                        let last = lines[lines.len() - 24..].join("\n");
                        let shown = viewer.as_ref().expect("a screen first").screen().contents();
                        assert_eq!(normalise(&last), normalise(&shown), "history {read}");
                        read += 1;
                        since = Some(0);
                    }
                }
            }
        };
        in_time("a history and the output after it", reading).await;
    }
    assert!(wrote > 0, "nothing was printed as they were read");
    engine.stop().await;
}

/// Every line of a screen of `read-<i>` is the one after the line above it.
/// The last may be half written.
fn assert_runs_on(screen: &str, after: &str, count: i32) {
    let lines = screen.lines().filter(|line| !line.is_empty());
    let mut lines: Vec<&str> = lines.collect();
    lines.pop();
    let number = |line: &str| line.strip_prefix("read-")?.parse::<u64>().ok();
    let numbers: Vec<Option<u64>> = lines.iter().map(|line| number(line)).collect();
    assert!(
        numbers
            .windows(2)
            .all(|two| two[0].is_some() && two[1] == two[0].map(|n| n + 1)),
        "after {after} {count}: {screen}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn typing_reaches_the_pane() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 100, 30);
    let engine = Engine::start(server.socket());
    let pane = eventually("alpha seeded", || {
        let snapshot = engine.snapshot();
        let pane = snapshot.sessions.first()?.panes.first()?.clone();
        pane.synced.then_some(pane.id)
    })
    .await;
    engine
        .send_input(pane, b"echo typed-$((40+2))\r".to_vec())
        .await
        .unwrap();
    eventually("typed output", || {
        capture(&server, "alpha").contains("typed-42").then_some(())
    })
    .await;
    eventually("typed output in our screen", || {
        pane_text(&engine, "alpha")?
            .contains("typed-42")
            .then_some(())
    })
    .await;
    engine.stop().await;
}

/// Issue #4, check 1: following a session nobody is viewing leaves its size
/// and options exactly as they were, during and after.
#[tokio::test(flavor = "multi_thread")]
async fn leaves_unviewed_sessions_alone() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("wide", 200, 50);
    server.new_session("default", 80, 24);
    server.new_session("odd", 133, 41);
    let sessions = ["wide", "default", "odd"];
    let before: Vec<String> = sessions.iter().map(|s| server.fingerprint(s)).collect();
    eprintln!("before: {before:#?}");
    eprintln!(
        "attached before: {}",
        server.display("wide", "#{session_attached} #{session_last_attached}")
    );

    let engine = Engine::start(server.socket());
    eventually("all seeded", || {
        all_synced(&engine.snapshot(), &sessions).then_some(())
    })
    .await;
    // Give tmux time to apply any resize it was going to make.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let during: Vec<String> = sessions.iter().map(|s| server.fingerprint(s)).collect();
    eprintln!("clients during: {:#?}", server.clients());
    eprintln!(
        "attached during: {}",
        server.display("wide", "#{session_attached} #{session_last_attached}")
    );
    assert_eq!(before, during, "following changed a session");
    for snapshot in engine.snapshot().sessions {
        let pane = &snapshot.panes[0];
        let size = format!("{}x{}", pane.cols, pane.rows);
        assert_eq!(size, server.window_size(&snapshot.name));
    }

    engine.stop().await;
    eventually("our clients to leave", || {
        server.clients().is_empty().then_some(())
    })
    .await;
    let after: Vec<String> = sessions.iter().map(|s| server.fingerprint(s)).collect();
    assert_eq!(before, after, "detaching changed a session");
}

/// Issue #4, checks 2, 3 and 5: a viewer keeps sizing its session while we
/// follow it, nobody is detached, and the size survives the viewer leaving.
#[tokio::test(flavor = "multi_thread")]
async fn leaves_a_viewers_size_and_attachment_alone() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 200, 50);
    let mut viewer = server.viewer("alpha", 120, 40);
    eventually("the viewer to size the window", || {
        (server.window_size("alpha") == "120x40").then_some(())
    })
    .await;
    assert_eq!(server.clients().len(), 1);

    let engine = Engine::start(server.socket());
    eventually("alpha seeded", || {
        all_synced(&engine.snapshot(), &["alpha"]).then_some(())
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let clients = server.clients();
    eprintln!("clients with viewer and follower: {clients:#?}");
    assert_eq!(
        clients.len(),
        2,
        "the viewer was detached or we attached twice"
    );
    assert_eq!(server.window_size("alpha"), "120x40");

    // The viewer still decides the size, and we follow it.
    viewer.resize(100, 30);
    eventually("the window to follow the viewer", || {
        (server.window_size("alpha") == "100x30").then_some(())
    })
    .await;
    eventually("our pane to follow the resize", || {
        let snapshot = engine.snapshot();
        let pane = snapshot.sessions.first()?.panes.first()?.clone();
        (pane.synced && (pane.cols, pane.rows) == (100, 30)).then_some(())
    })
    .await;

    // The viewer leaves; the size stays where it left it.
    viewer.detach();
    eventually("the viewer to leave", || {
        (server.clients().len() == 1).then_some(())
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(server.window_size("alpha"), "100x30");

    engine.stop().await;
    eventually("our client to leave", || {
        server.clients().is_empty().then_some(())
    })
    .await;
    assert_eq!(server.window_size("alpha"), "100x30");
}

/// What a pane's program read, through `cat -v` into a file, after a send.
async fn delivered_text(text: &str, enter: bool, bracketed: bool) -> String {
    let server = Server::start().expect("tmux is installed");
    let file = std::env::temp_dir().join(format!("{}-sent", server.name));
    let program = format!(
        "printf '{}ready'; exec cat -v > {}",
        if bracketed { "\\033[?2004h" } else { "" },
        file.display()
    );
    server.run(&[
        "new-session",
        "-d",
        "-s",
        "agent",
        "-x",
        "100",
        "-y",
        "30",
        &program,
    ]);
    server.run(&["set-option", "-w", "-t", "agent", "remain-on-exit", "on"]);
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    // Until tmux has read the program ask for bracketed paste, it pastes
    // plain text.
    read_text(&engine, pane, "ready").await;
    engine
        .deliver(pane, text.to_owned(), enter)
        .await
        .unwrap()
        .await
        .expect("tmux took the text");
    // Ctrl-D twice ends cat even after a line without a newline.
    engine.send_input(pane, b"\x04\x04".to_vec()).await.unwrap();
    eventually("cat to finish", || {
        (server.display("agent", "#{pane_dead}") == "1").then_some(())
    })
    .await;
    let read = std::fs::read_to_string(&file).expect("cat wrote the file");
    engine.stop().await;
    let _ = std::fs::remove_file(&file);
    read
}

/// Issue #19: multi-line text with characters tmux, the shell and JSON all
/// treat specially arrives exactly, as one paste, then Enter.
#[tokio::test(flavor = "multi_thread")]
async fn sent_text_arrives_intact() {
    if Server::start().is_none() {
        return;
    }
    let text = "fix \"this\" $HOME \\ back; #{pane_id} ~ é 💡\n  second line\nthird";
    assert_eq!(
        delivered_text(text, true, false).await,
        "fix \"this\" $HOME \\ back; #{pane_id} ~ M-CM-) M-pM-^_M-^RM-!\n  second line\nthird\n"
    );
    // A program that asked for bracketed paste gets it as one paste.
    assert_eq!(
        delivered_text("one\ntwo", true, true).await,
        "^[[200~one\ntwo^[[201~\n"
    );
    // Without Enter, nothing after the text.
    assert_eq!(delivered_text("no enter", false, false).await, "no enter");
}

async fn paste(engine: &Engine, pane: u32, text: &str) {
    let (untaken, _rx) = tokio::sync::mpsc::unbounded_channel();
    engine
        .type_input(pane, Typed::Paste(text.into()), Typist { pane, untaken })
        .await
        .unwrap();
}

/// ahjo-hc9t: control characters in the text ended the paste early, and what
/// followed them was read as keys. Read raw: `cat -v` would hide the change.
#[tokio::test(flavor = "multi_thread")]
async fn pasted_text_cannot_end_its_paste_or_press_a_key() {
    let Some(server) = Server::start() else {
        return;
    };
    let file = std::env::temp_dir().join(format!("{}-pasted", server.name));
    let program = format!(
        "stty raw -echo; printf '\\033[?2004hready'; exec cat > {}",
        file.display()
    );
    server.run(&["new-session", "-d", "-s", "agent", "-x", "80", &program]);
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    read_text(&engine, pane, "ready").await;
    let plain = "[from a (b) · claude · high · x-1]\tåäö ✓ 日本 👩\u{200d}💻 e\u{301}\u{a0}~";
    let text = format!("{plain}\none\r\ntwo\rthree\x1b[201~\x03\x08\x7f\u{9b}201~\u{85}end");
    let sent = engine.deliver(pane, text.clone(), false).await;
    sent.unwrap().await.expect("tmux took the text");
    paste(&engine, pane, &text).await;
    let read = eventually("both pastes to end", || {
        let read = std::fs::read_to_string(&file).ok()?;
        (read.matches("end\x1b[201~").count() == 2).then_some(read)
    })
    .await;
    engine.stop().await;
    let _ = std::fs::remove_file(&file);
    // tmux turns each line feed into a carriage return.
    let whole = format!("{plain}\rone\rtwo\rthree^[[201~^C^H^?M-^[201~M-^Eend");
    assert_eq!(read, format!("\x1b[200~{whole}\x1b[201~").repeat(2));
}

/// ahjo-p2kw: bash takes the byte after a lone Escape as part of the same
/// key, however late, so a paste arrived as `[200~text~` and did not run.
#[tokio::test(flavor = "multi_thread")]
async fn text_sent_to_bash_after_escape_arrives_whole() {
    let Some(server) = Server::start() else {
        return;
    };
    let bash = "PS1='$ ' exec bash --noprofile --norc -i";
    server.run(&["new-session", "-d", "-s", "shell", "-x", "80", bash]);
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    read_text(&engine, pane, "$ ").await;
    // The line typed before the Escape is kept.
    engine.send_input(pane, b"echo a".to_vec()).await.unwrap();
    engine.send_input(pane, vec![0x1b]).await.unwrap();
    let sent = engine.deliver(pane, "b-$((40+2))".into(), true).await;
    sent.unwrap().await.expect("tmux took the text");
    read_text(&engine, pane, "\nab-42").await;
    engine.stop().await;
}

/// A pane in copy mode takes no paste: whoever pasted hears of it, and the
/// next one lands once the mode is left.
#[tokio::test(flavor = "multi_thread")]
async fn a_paste_that_a_tmux_mode_keeps_out_is_told() {
    let Some(server) = Server::start() else {
        return;
    };
    let program = "stty raw -echo; printf ready; exec cat";
    server.run(&["new-session", "-d", "-s", "modes", "-x", "80", program]);
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    read_text(&engine, pane, "ready").await;
    server.run(&["copy-mode", "-t", "modes"]);
    let (untaken, mut told) = tokio::sync::mpsc::unbounded_channel();
    let by = Typist { pane, untaken };
    let kept_out = Typed::Paste("lost".into());
    engine.type_input(pane, kept_out, by.clone()).await.unwrap();
    assert_eq!(told.recv().await, Some((pane, Untaken::Refused)));
    server.run(&["send-keys", "-t", "modes", "-X", "cancel"]);
    let taken = Typed::Paste("landed".into());
    engine.type_input(pane, taken, by).await.unwrap();
    read_text(&engine, pane, "readylanded").await;
    assert!(told.try_recv().is_err());
    engine.stop().await;
}

/// Without bracketed paste the program gets plain terminal line endings.
#[tokio::test(flavor = "multi_thread")]
async fn a_plain_reader_gets_the_users_paste_without_marks() {
    let Some(server) = Server::start() else {
        return;
    };
    let file = server.dir().join("plain");
    let program = format!(
        "stty raw -echo; printf 'ready'; exec cat > {}",
        file.display()
    );
    server.run(&["new-session", "-d", "-s", "plain", &program]);
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    read_text(&engine, pane, "ready").await;
    paste(&engine, pane, "a\r\nb\nc\x03").await;
    engine.send_input(pane, b"!".to_vec()).await.unwrap();
    let read = eventually("the key after the paste", || {
        let read = std::fs::read(&file).ok()?;
        read.ends_with(b"!").then_some(read)
    })
    .await;
    engine.stop().await;
    assert_eq!(read, b"a\rb\rc^C!");
}

/// Enter alone after a lone Escape was taken as part of the key too.
#[tokio::test(flavor = "multi_thread")]
async fn enter_alone_after_escape_runs_the_line_in_bash() {
    let Some(server) = Server::start() else {
        return;
    };
    let bash = "PS1='$ ' exec bash --noprofile --norc -i";
    server.run(&["new-session", "-d", "-s", "shell", "-x", "80", bash]);
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    read_text(&engine, pane, "$ ").await;
    let line = b"echo a-$((40+2))".to_vec();
    engine.send_input(pane, line).await.unwrap();
    engine.send_input(pane, vec![0x1b]).await.unwrap();
    let sent = engine.deliver(pane, String::new(), true).await;
    sent.unwrap().await.expect("tmux took the Enter");
    read_text(&engine, pane, "\na-42").await;
    engine.stop().await;
}

/// Agents and editors bind Ctrl+G, so only bash gets it, and not for a
/// program that a bash script waits for, which tmux names bash too.
#[tokio::test(flavor = "multi_thread")]
async fn a_program_other_than_bash_gets_only_the_text_after_escape() {
    let Some(server) = Server::start() else {
        return;
    };
    for (name, cat) in [("cat", "exec cat -v"), ("bash", "cat -v; true")] {
        let script = format!("stty raw -echo; printf \"\\033[?2004hready\"; {cat}");
        let program = format!("exec bash -c '{script}'");
        server.run(&["new-session", "-d", "-s", name, "-x", "80", &program]);
    }
    let engine = Engine::start(server.socket());
    for name in ["cat", "bash"] {
        let pane = eventually("the pane to be seeded", || {
            let sessions = engine.snapshot().sessions;
            let session = sessions.iter().find(|session| session.name == name)?;
            let pane = session.panes.first()?;
            pane.synced.then_some(pane.id)
        })
        .await;
        read_text(&engine, pane, "ready").await;
        eventually("cat to run", || {
            (server.display(name, "#{pane_current_command}") == name).then_some(())
        })
        .await;
        engine.send_input(pane, vec![0x1b]).await.unwrap();
        // Shown by cat, so it reads by now.
        read_text(&engine, pane, "ready^[").await;
        let sent = engine.deliver(pane, "text".into(), false).await;
        sent.unwrap().await.expect("tmux took the text");
        read_text(&engine, pane, "ready^[^[[200~text^[[201~").await;
        engine.send_input(pane, vec![0x1b]).await.unwrap();
        paste(&engine, pane, "own").await;
        engine.send_input(pane, b"x".to_vec()).await.unwrap();
        read_text(&engine, pane, "text^[[201~^[^[[200~own^[[201~x").await;
    }
    engine.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sending_to_a_missing_pane_fails() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 80, 24);
    let engine = Engine::start(server.socket());
    seeded_pane(&engine).await;
    assert!(engine.deliver(99_999, "x".into(), true).await.is_err());
    engine.stop().await;
}

fn facts_of(engine: &Engine) -> Option<ahjo_term::engine::Facts> {
    engine.sessions().first()?.facts.clone()
}

/// Issue #33: each badge condition set on a scratch session shows in its
/// facts, and output makes it active, then idle with the time it last wrote
/// and the program it now runs.
#[tokio::test(flavor = "multi_thread")]
async fn sees_each_badge_condition_and_activity() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 100, 30);
    // tmux 3.8 turns the mouse on by default.
    server.run(&["set-option", "-g", "mouse", "off"]);
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    let plain = eventually("first facts", || facts_of(&engine)).await;
    assert_eq!(
        (
            plain.windows,
            plain.foreign_clients,
            plain.pinned,
            plain.mouse
        ),
        (1, 0, false, false)
    );
    assert_eq!(plain.command, "sh");
    assert!(!plain.path.is_empty(), "the pane's folder");
    assert_eq!(
        plain.launch_folder,
        server.display("alpha", "#{session_path}")
    );

    server.run(&["new-window", "-d", "-t", "alpha"]);
    eventually("two windows", || {
        (facts_of(&engine)?.windows == 2).then_some(())
    })
    .await;
    // Options set by hand send no event; they show when a browser connects.
    server.run(&["set-option", "-w", "-t", "alpha", "window-size", "manual"]);
    engine.refresh_facts();
    eventually("pinned", || facts_of(&engine)?.pinned.then_some(())).await;
    server.run(&["set-option", "-t", "alpha", "mouse", "on"]);
    engine.refresh_facts();
    eventually("mouse on", || facts_of(&engine)?.mouse.then_some(())).await;
    let viewer = server.observer("alpha", 80, 24);
    eventually("a foreign client", || {
        (facts_of(&engine)?.foreign_clients == 1).then_some(())
    })
    .await;
    viewer.detach();
    eventually("no foreign client", || {
        (facts_of(&engine)?.foreign_clients == 0).then_some(())
    })
    .await;

    let before = std::time::SystemTime::now();
    engine
        .send_input(pane, b"echo busy; sleep 60\r".to_vec())
        .await
        .unwrap();
    eventually("active", || {
        engine.sessions()[0].activity.active.then_some(())
    })
    .await;
    let idle = eventually("idle again", || {
        let activity = engine.sessions()[0].activity;
        (!activity.active).then_some(activity)
    })
    .await;
    let wrote = idle.last_output.expect("the time it last wrote");
    assert!(
        wrote >= before - Duration::from_secs(1),
        "{wrote:?} is before the output"
    );
    assert!(
        wrote.elapsed().unwrap() >= Duration::from_secs(4),
        "idle only after a quiet spell"
    );
    // Going quiet reads the facts again: the program it now runs shows.
    eventually("the program it runs", || {
        (facts_of(&engine)?.command == "sleep").then_some(())
    })
    .await;
    engine.stop().await;
}

/// An agent given its brief at launch draws without a pause: the session
/// names it while it writes, and does not wait for it to go quiet.
#[tokio::test(flavor = "multi_thread")]
async fn a_program_that_never_goes_quiet_is_named() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 80, 24);
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    let tty = server.display("alpha", "#{pane_tty}");
    let writing = tokio::spawn(async move {
        loop {
            std::fs::write(&tty, b"drawing\r\n").unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });
    eventually("active", || {
        engine.sessions()[0].activity.active.then_some(())
    })
    .await;
    engine
        .send_input(pane, b"sleep 60\r".to_vec())
        .await
        .unwrap();
    eventually("the program it runs", || {
        (facts_of(&engine)?.command == "sleep").then_some(())
    })
    .await;
    assert!(!writing.is_finished(), "it wrote all along");
    writing.abort();
    engine.stop().await;
}

/// The flags tmux shows for the client that isn't ours.
#[tokio::test(flavor = "multi_thread")]
async fn thumbnails_send_each_first_pane_once_per_change() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 60, 10);
    server.new_session("beta", 40, 8);
    server.run(&["split-window", "-t", "beta", "env PS1='$ ' sh"]);
    let engine = Engine::start(server.socket());
    eventually("both sessions seeded", || {
        all_synced(&engine.snapshot(), &["alpha", "beta"]).then_some(())
    })
    .await;

    // The first look sends every session's first pane, and only that one;
    // with a limit, the rest wait for the next look.
    let mut limited = Sent::default();
    let one = engine.thumbnails(&mut limited, 1);
    let other = engine.thumbnails(&mut limited, 1);
    assert_eq!(one.len() + other.len(), 2);
    assert_ne!(one[0].pane, other[0].pane);
    let mut seen = Sent::default();
    let first = engine.thumbnails(&mut seen, 50);
    let snapshot = engine.snapshot();
    let first_panes: Vec<u32> = snapshot.sessions.iter().map(|s| s.panes[0].id).collect();
    assert_eq!(
        first.iter().map(|t| t.pane).collect::<Vec<_>>(),
        first_panes
    );
    let alpha = first_panes[0];
    assert_eq!((first[0].cols, first[0].rows), (60, 10));
    assert_eq!(first[0].text.split('\n').count(), 10);

    // Nothing changed, nothing sent.
    assert!(engine.thumbnails(&mut seen, 50).is_empty());

    server.run(&["send-keys", "-t", "alpha", "echo thumb-marker", "Enter"]);
    let changed = eventually("alpha's change", || {
        let fresh = engine.thumbnails(&mut seen, 50);
        fresh
            .iter()
            .any(|t| t.text.contains("thumb-marker"))
            .then_some(fresh)
    })
    .await;
    assert!(changed.iter().all(|t| t.pane == alpha));

    // A session that goes is forgotten.
    server.run(&["kill-session", "-t", "alpha"]);
    eventually("alpha forgotten", || {
        engine.thumbnails(&mut seen, 50);
        (!seen.has(alpha)).then_some(())
    })
    .await;
    assert_eq!(seen.len(), 1);
}
#[tokio::test(flavor = "multi_thread")]
async fn search_finds_a_line_that_scrolled_off_screen() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("old", 80, 10);
    server.new_session("other", 80, 10);
    server.run(&[
        "send-keys",
        "-t",
        "old",
        "echo Scrolled-Marker; seq 1 300",
        "Enter",
    ]);
    let history = || server.display("old", "#{history_size}");
    eventually("the marker to scroll into history", || {
        (history().trim().parse::<u32>().ok()? > 250).then_some(())
    })
    .await;
    let pane: u32 = server
        .display("old", "#{pane_id}")
        .trim()
        .trim_start_matches('%')
        .parse()
        .unwrap();
    let other: u32 = server
        .display("other", "#{pane_id}")
        .trim()
        .trim_start_matches('%')
        .parse()
        .unwrap();

    let (found, mut matches) = tokio::sync::mpsc::channel(16);
    let socket = server.socket();
    let targets = [pane, other, 9999]
        .map(|p| Target::own(&socket, p))
        .to_vec();
    let summary = ahjo_term::search::search(targets, "scrolled-marker", found).await;
    let mut all = Vec::new();
    while let Ok(m) = matches.try_recv() {
        all.push(m);
    }
    // The typed command line and its output both say it; the output line is
    // the one followed by seq's first number. Keys typed before the shell's
    // first prompt leave that prompt in front of the output.
    let output = all
        .iter()
        .find(|m| m.context[1].ends_with("Scrolled-Marker") && m.context[2] == "1")
        .expect("the marker's output line");
    assert_eq!(output.pane, pane);
    let history: u32 = history().trim().parse().unwrap();
    assert!(
        output.line < history,
        "line {} is in history ({history})",
        output.line
    );
    // The missing pane is skipped; the other two were read.
    assert_eq!(summary.panes, 2);
    assert!(!summary.truncated);
    assert_eq!(summary.matches as usize, all.len());

    // The escaped capture has the same rows, so the line finds it there.
    let escaped = ahjo_term::search::capture(&server.socket(), pane)
        .await
        .unwrap();
    let row = escaped.lines().nth(output.line as usize).unwrap();
    assert!(row.contains("Scrolled-Marker"), "{row:?}");

    // A capital letter makes case matter.
    let (found, _matches) = tokio::sync::mpsc::channel(16);
    let summary =
        ahjo_term::search::search(vec![Target::own(&socket, pane)], "SCROLLED", found).await;
    assert_eq!(summary.matches, 0);
}
fn viewer_flags(server: &Server) -> String {
    server
        .clients()
        .into_iter()
        .find(|client| !client.contains("pause-after"))
        .expect("the viewer is attached")
}

fn our_flags(server: &Server) -> String {
    server
        .clients()
        .into_iter()
        .find(|client| client.contains("pause-after"))
        .expect("our client is attached")
}

async fn seeded_pane(engine: &Engine) -> u32 {
    eventually("the pane seeded", || {
        let snapshot = engine.snapshot();
        let pane = snapshot.sessions.first()?.panes.first()?.clone();
        pane.synced.then_some(pane.id)
    })
    .await
}

/// Waits until the engine holds `text` in `pane`. A program that sets its
/// WINCH handler and then writes `text` hears a resize made after this; one
/// made sooner can reach it before the handler and be lost (ahjo-vswq).
async fn read_text(engine: &Engine, pane: u32, text: &str) {
    eventually(&format!("the engine read {text:?}"), || {
        engine.text(pane)?.contains(text).then_some(())
    })
    .await;
}

/// A claim sizes the window to the app's grid without detaching anyone or
/// touching another client's flags; typing in another client hands the
/// window to it (tmux's `window-size latest`), a claim at the same grid
/// takes it back, another holder takes the seat, and a release leaves the
/// window to the one other client at once.
#[tokio::test(flavor = "multi_thread")]
async fn a_claim_sizes_the_window_until_another_client_is_used() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 200, 50);
    let mut viewer = server.viewer("alpha", 120, 40);
    window_becomes(&server, "alpha", "120x40").await;
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;

    engine.claim(pane, 1, 90, 30).await.unwrap();
    window_becomes(&server, "alpha", "90x30").await;
    assert_eq!(server.clients().len(), 2, "nobody is detached");
    assert!(!viewer_flags(&server).contains("ignore-size"));
    assert!(!our_flags(&server).contains("ignore-size"));
    assert_eq!(engine.sessions()[0].seat, Some(1));

    // The app's grid follows the app.
    engine.claim(pane, 1, 100, 35).await.unwrap();
    window_becomes(&server, "alpha", "100x35").await;
    eventually("our pane at the claimed grid", || {
        let pane = engine.snapshot().sessions.first()?.panes.first()?.clone();
        (pane.synced && (pane.cols, pane.rows) == (100, 35)).then_some(())
    })
    .await;

    // The user types in the other client: it sizes the window while he
    // is there, and the app takes it back when used again.
    viewer.press("x");
    window_becomes(&server, "alpha", "120x40").await;
    engine.claim(pane, 1, 100, 35).await.unwrap();
    window_becomes(&server, "alpha", "100x35").await;

    // Another app takes the seat; the first can no longer release it.
    engine.claim(pane, 2, 80, 24).await.unwrap();
    window_becomes(&server, "alpha", "80x24").await;
    assert_eq!(engine.sessions()[0].seat, Some(2));
    engine.release(pane, 1).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(server.window_size("alpha"), "80x24");

    // Released: the other client sizes again, at once.
    engine.release(pane, 2).await.unwrap();
    window_becomes(&server, "alpha", "120x40").await;
    assert_eq!(engine.sessions()[0].seat, None);
    assert!(our_flags(&server).contains("ignore-size"));
    assert_eq!(server.clients().len(), 2);
    engine.stop().await;
}

/// With several other clients none was used last once the app lets go; the
/// window goes to the one used most recently, not left at the app's size.
#[tokio::test(flavor = "multi_thread")]
async fn a_release_hands_the_window_to_the_client_used_most_recently() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 200, 50);
    let mut early = server.viewer("alpha", 120, 40);
    let mut late = server.viewer("alpha", 110, 33);
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    early.press("x");
    // tmux keeps client activity in whole seconds.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    late.press("y");
    window_becomes(&server, "alpha", "110x33").await;

    engine.claim(pane, 1, 90, 30).await.unwrap();
    window_becomes(&server, "alpha", "90x30").await;
    engine.release(pane, 1).await.unwrap();
    window_becomes(&server, "alpha", "110x33").await;
    engine.stop().await;
}

/// With nobody else sizing, a release leaves the claimed size; and a node
/// that stops while holding the seat leaves the window to the other client.
#[tokio::test(flavor = "multi_thread")]
async fn a_release_with_nobody_else_keeps_the_size_and_stopping_gives_it_back() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 200, 50);
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    engine.claim(pane, 1, 90, 30).await.unwrap();
    window_becomes(&server, "alpha", "90x30").await;
    engine.release(pane, 1).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(server.window_size("alpha"), "90x30");
    assert!(our_flags(&server).contains("ignore-size"));

    let viewer = server.viewer("alpha", 120, 40);
    window_becomes(&server, "alpha", "120x40").await;
    engine.claim(pane, 1, 100, 35).await.unwrap();
    window_becomes(&server, "alpha", "100x35").await;
    engine.stop().await;
    eventually("our client to leave", || {
        (server.clients().len() == 1).then_some(())
    })
    .await;
    window_becomes(&server, "alpha", "120x40").await;
    viewer.detach();
}

fn client_named(server: &Server, sizing: bool) -> String {
    server
        .run(&["list-clients", "-F", "#{client_name} #{client_flags}"])
        .lines()
        .find(|line| line.contains("pause-after") != sizing)
        .and_then(|line| line.split(' ').next())
        .expect("the client is attached")
        .to_owned()
}

/// A follower that ends without being stopped (tmux let it go) gives the
/// window back: the viewer sizes it again.
#[tokio::test(flavor = "multi_thread")]
async fn a_follower_that_goes_without_stopping_gives_the_seat_back() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 200, 50);
    let viewer = server.viewer("alpha", 120, 40);
    window_becomes(&server, "alpha", "120x40").await;
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    engine.claim(pane, 1, 90, 30).await.unwrap();
    window_becomes(&server, "alpha", "90x30").await;

    server.run(&["detach-client", "-t", &client_named(&server, false)]);
    window_becomes(&server, "alpha", "120x40").await;
    engine.stop().await;
    viewer.detach();
}

/// Issue #4, check 4: with a sizing viewer and an `ignore-size` observer, the
/// window goes through exactly the same sizes whether we follow it or not. So
/// we never take, hold or block the sizing seat.
#[tokio::test(flavor = "multi_thread")]
async fn the_sizing_seat_behaves_as_if_we_were_not_there() {
    let Some(server) = Server::start() else {
        return;
    };
    // tmux exits with its last session, and the next one could still meet it.
    server.new_session("kept", 80, 24);
    let without = seat_scenario(&server, "without", false).await;
    let with = seat_scenario(&server, "with", true).await;
    eprintln!("sizes without us: {without:?}, with us: {with:?}");
    assert_eq!(without, with);
}

/// Viewer sizes, observer joins, viewer resizes, viewer leaves, observer
/// leaves. Returns the window size after each step.
async fn seat_scenario(server: &Server, session: &str, follow: bool) -> Vec<String> {
    server.new_session(session, 200, 50);
    let engine = follow.then(|| Engine::start(server.socket()));
    if let Some(engine) = &engine {
        eventually("seeded", || {
            all_synced(&engine.snapshot(), &[session]).then_some(())
        })
        .await;
    }
    let settle = || tokio::time::sleep(Duration::from_millis(300));
    let mut sizes = Vec::new();

    let mut viewer = server.viewer(session, 120, 40);
    settle().await;
    sizes.push(server.window_size(session));
    let observer = server.observer(session, 90, 20);
    settle().await;
    sizes.push(server.window_size(session));
    viewer.resize(110, 35);
    settle().await;
    sizes.push(server.window_size(session));
    viewer.detach();
    settle().await;
    sizes.push(server.window_size(session));
    observer.detach();
    settle().await;
    sizes.push(server.window_size(session));

    if let Some(engine) = engine {
        engine.stop().await;
    }
    server.run(&["kill-session", "-t", session]);
    sizes
}

/// Issue #4, check 6: side effects other tools can see, recorded rather than
/// asserted. On tmux 3.4: `session_attached` goes to 1, the client hooks fire,
/// and a focus-in reaches the active pane of the session's current window.
#[tokio::test(flavor = "multi_thread")]
async fn records_what_other_tools_can_see() {
    let Some(server) = Server::start() else {
        return;
    };
    let seen = follow_with_hooks_and_focus(&server).await;
    eprintln!(
        "FINDING session_attached: before={} during={}",
        seen.attached_before, seen.attached_during
    );
    eprintln!("FINDING hooks fired: {:?}", seen.hooks);
    eprintln!(
        "FINDING focus events the pane saw: {:?}",
        seen.focus_events()
    );
}

/// The goal from issue #4: following must not send focus events, because an
/// agent can read a focus-in as the user arriving. tmux 3.4 marks every
/// client focused on attach and only a terminal's focus report clears it, so
/// a control client can't avoid this. Run with `--ignored` to check a newer
/// tmux.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "fails on tmux 3.4: attaching focuses the active pane (issue #4)"]
async fn never_sends_focus_events() {
    let Some(server) = Server::start() else {
        return;
    };
    let seen = follow_with_hooks_and_focus(&server).await;
    assert_eq!(seen.focus_events(), Vec::<&str>::new());
}

struct Seen {
    attached_before: String,
    attached_during: String,
    hooks: Vec<String>,
    screen: String,
}

impl Seen {
    fn focus_events(&self) -> Vec<&str> {
        let mut events = Vec::new();
        for line in self.screen.lines() {
            let mut rest = line;
            while let Some(i) = rest.find("^[[") {
                match rest[i + 3..].chars().next() {
                    Some('I') => events.push("focus-in"),
                    Some('O') => events.push("focus-out"),
                    _ => {}
                }
                rest = &rest[i + 3..];
            }
        }
        events
    }
}

/// Follows a session whose pane asks for focus reports, with every client hook
/// logging to a file, then stops following and reports what was seen.
async fn follow_with_hooks_and_focus(server: &Server) -> Seen {
    let log = std::env::temp_dir().join(format!("{}-hooks", server.name));
    let _ = std::fs::remove_file(&log);
    server.new_session("alpha", 100, 30);
    server.run(&["set-option", "-g", "focus-events", "on"]);
    for hook in [
        "client-attached",
        "client-detached",
        "client-session-changed",
        "client-focus-in",
        "client-focus-out",
    ] {
        server.run(&[
            "set-hook",
            "-g",
            hook,
            &format!("run-shell 'echo {hook} >> {}'", log.display()),
        ]);
    }
    // A program that asks for focus reports; the tty echoes them as ^[[I/^[[O.
    server.run(&[
        "send-keys",
        "-t",
        "alpha",
        "printf '\\033[?1004h'; cat -v",
        "Enter",
    ]);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let attached_before = server.display("alpha", "#{session_attached}");

    let engine = Engine::start(server.socket());
    eventually("seeded", || {
        all_synced(&engine.snapshot(), &["alpha"]).then_some(())
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let attached_during = server.display("alpha", "#{session_attached}");
    engine.stop().await;
    eventually("our client to leave", || {
        server.clients().is_empty().then_some(())
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;

    let hooks = std::fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    let _ = std::fs::remove_file(&log);
    Seen {
        attached_before,
        attached_during,
        hooks,
        screen: capture(server, "alpha"),
    }
}

/// The fake prompt: Claude Code's shape, then a clear screen once answered.
const PROMPT: &str = "clear; printf 'Do you want to proceed?\\n\\342\\235\\257 1. Yes\\n  2. No\\n\\nEsc to cancel\\n'; read answer; clear; echo answered-$answer";

fn waiting_in(engine: &Engine, name: &str) -> Option<Vec<(u32, String)>> {
    let sessions = engine.sessions();
    Some(sessions.into_iter().find(|s| s.name == name)?.waiting)
}

#[tokio::test(flavor = "multi_thread")]
async fn sees_a_prompt_wait_and_clear() {
    let Some(server) = Server::start() else {
        return;
    };
    // One prompt is up before we start, one comes after.
    server.new_session("early", 80, 24);
    server.new_session("late", 80, 24);
    server.run(&["send-keys", "-t", "early", PROMPT, "Enter"]);
    eventually("the early prompt on screen", || {
        capture(&server, "early")
            .contains("Esc to cancel")
            .then_some(())
    })
    .await;

    let engine = Engine::start(server.socket());
    eventually("both seeded", || {
        all_synced(&engine.snapshot(), &["early", "late"]).then_some(())
    })
    .await;
    let early = eventually("the early prompt waits", || {
        let waiting = waiting_in(&engine, "early")?;
        (!waiting.is_empty()).then_some(waiting)
    })
    .await;
    assert_eq!(early[0].1, "Do you want to proceed?");
    assert_eq!(waiting_in(&engine, "late"), Some(vec![]));

    server.run(&["send-keys", "-t", "late", PROMPT, "Enter"]);
    eventually("the late prompt waits", || {
        (!waiting_in(&engine, "late")?.is_empty()).then_some(())
    })
    .await;

    // Answered, the screen moves on and the wait clears.
    server.run(&["send-keys", "-t", "late", "1", "Enter"]);
    eventually("the late prompt clears", || {
        waiting_in(&engine, "late")?.is_empty().then_some(())
    })
    .await;
    assert!(!waiting_in(&engine, "early").unwrap().is_empty());
    engine.stop().await;
}

/// ahjo-ufz: an agent that asks in a session nobody has opened shows as
/// waiting, and stops when answered, without the node attaching to it.
#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_in_a_session_nobody_follows_waits_and_clears() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("early", 80, 24);
    server.new_session("late", 80, 24);
    server.run(&["send-keys", "-t", "early", PROMPT, "Enter"]);
    eventually("the early prompt on screen", || {
        capture(&server, "early")
            .contains("Esc to cancel")
            .then_some(())
    })
    .await;

    let engine = Engine::start_lazy(server.socket());
    let looking = engine.look();
    let early = eventually("the early prompt waits", || {
        let waiting = waiting_in(&engine, "early")?;
        (!waiting.is_empty()).then_some(waiting)
    })
    .await;
    assert_eq!(early[0].1, "Do you want to proceed?");
    assert_eq!(waiting_in(&engine, "late"), Some(vec![]));

    server.run(&["send-keys", "-t", "late", PROMPT, "Enter"]);
    eventually("the late prompt waits", || {
        (!waiting_in(&engine, "late")?.is_empty()).then_some(())
    })
    .await;
    server.run(&["send-keys", "-t", "late", "1", "Enter"]);
    eventually("the late prompt clears", || {
        waiting_in(&engine, "late")?.is_empty().then_some(())
    })
    .await;
    assert!(!waiting_in(&engine, "early").unwrap().is_empty());
    assert!(
        server.clients().is_empty(),
        "reading for a prompt attached to a session"
    );
    drop(looking);
    engine.stop().await;
}

/// ahjo-m97: a session a test server starts with its default shell, as a
/// launch does, reads no profile and shows a fixed prompt, whoever runs it.
#[tokio::test(flavor = "multi_thread")]
async fn a_test_servers_shell_reads_no_profile() {
    let Some(server) = Server::start() else {
        return;
    };
    let home = server.dir().join("home");
    std::fs::create_dir(&home).unwrap();
    for profile in [".profile", ".bash_profile", ".bashrc"] {
        std::fs::write(home.join(profile), "echo PROFILE-READ\nPS1='profile> '\n").unwrap();
    }
    let started = server
        .command()
        .env("HOME", &home)
        .args(["new-session", "-d", "-s", "plain", "-x", "80", "-y", "24"])
        .status()
        .unwrap();
    assert!(started.success());
    let shell = server.run(&["show-options", "-gv", "default-shell"]);
    server.run(&[
        "new-session",
        "-d",
        "-s",
        "login",
        &format!("exec '{}' -l", shell.trim()),
    ]);
    for session in ["plain", "login"] {
        let screen = eventually("the shell's prompt", || {
            let screen = capture(&server, session);
            (!screen.trim().is_empty()).then_some(screen)
        })
        .await;
        assert_eq!(screen.trim(), "$", "{session} shows {screen:?}");
    }
}

/// A streamed command that tmux refuses says why, as other commands do.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_stream_reports_what_tmux_said() {
    use ahjo_term::backend::Backend;
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 80, 10);
    let socket = server.socket();
    let mut stream = socket
        .stream(&["capture-pane", "-p", "-t", "%999"])
        .await
        .unwrap();
    let error = (&mut stream.completion).await.unwrap().unwrap_err();
    assert!(error.to_string().contains("can't find pane"), "{error:#}");
}

/// Right after start the engine has not listed anything; once ready, every
/// session the server held is there with its panes (ahjo-iay).
#[tokio::test(flavor = "multi_thread")]
async fn ready_lists_every_session_with_its_panes() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 80, 24);
    server.new_session("beta", 80, 24);
    let engine = Engine::start(server.socket());
    engine.ready().await;
    let mut listed: Vec<_> = engine
        .sessions()
        .into_iter()
        .map(|s| (s.name, s.panes.len()))
        .collect();
    listed.sort();
    assert_eq!(listed, [("alpha".to_string(), 1), ("beta".to_string(), 1)]);
    engine.stop().await;
}

/// With no server running, the engine is ready with no sessions.
#[tokio::test(flavor = "multi_thread")]
async fn ready_with_no_server_lists_nothing() {
    let Some(server) = Server::start() else {
        return;
    };
    let engine = Engine::start(server.socket());
    engine.ready().await;
    assert!(engine.sessions().is_empty());
    engine.stop().await;
}

/// Other Ahjo followers use control mode with pause-after; they do not own a
/// sizing seat. A viewer that actually sizes the session still counts.
#[tokio::test(flavor = "multi_thread")]
async fn another_follower_is_not_a_foreign_viewer() {
    let Some(server) = Server::start_in("terminal-other-follower") else {
        return;
    };
    server.new_session("alpha", 200, 50);
    let first = Engine::start(server.socket());
    let second = Engine::start(server.socket());
    seeded_pane(&first).await;
    seeded_pane(&second).await;
    eventually("both followers attached", || {
        (server.clients().len() == 2).then_some(())
    })
    .await;
    eventually("followers excluded from foreign clients", || {
        first
            .sessions()
            .first()?
            .facts
            .as_ref()
            .filter(|f| f.foreign_clients == 0)
            .map(|_| ())
    })
    .await;
    use std::os::fd::FromRawFd;
    struct Viewer(std::process::Child, std::fs::File);
    impl Drop for Viewer {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let (mut master, mut slave) = (-1, -1);
    let size = libc::winsize {
        ws_row: 40,
        ws_col: 120,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: openpty initializes both descriptors, and each is owned once below.
    assert_eq!(
        unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null(),
                &size,
            )
        },
        0
    );
    // SAFETY: the successful openpty call returned fresh owned descriptors.
    let master = unsafe { std::fs::File::from_raw_fd(master) };
    // SAFETY: the slave descriptor is separate from master and also freshly owned.
    let slave = unsafe { std::fs::File::from_raw_fd(slave) };
    let process = std::process::Command::new(ahjo_term::backend::tmux::program())
        .args([
            "-S",
            server.socket_path().to_str().unwrap(),
            "attach-session",
            "-t",
            "alpha",
        ])
        .env("TERM", "xterm")
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave)
        .spawn()
        .unwrap();
    let viewer = Viewer(process, master);
    eventually("real terminal client attached", || {
        (server.clients().len() == 3).then_some(())
    })
    .await;
    eventually("real viewer counted", || {
        first
            .sessions()
            .first()?
            .facts
            .as_ref()
            .filter(|f| f.foreign_clients == 1)
            .map(|_| ())
    })
    .await;
    let _ = &viewer.1;
    drop(viewer);
    first.stop().await;
    second.stop().await;
}

/// Starting a follower on an idle session reads the pre-existing activity
/// timestamp; a later real write still marks it active.
#[tokio::test(flavor = "multi_thread")]
async fn following_idle_sessions_preserves_their_old_activity() {
    let Some(server) = Server::start_in("terminal-idle-activity") else {
        return;
    };
    server.new_session("alpha", 100, 30);
    server.new_session("beta", 100, 30);
    let before: std::collections::BTreeMap<String, u64> = ["alpha", "beta"]
        .into_iter()
        .map(|name| {
            (
                name.to_string(),
                server.display(name, "#{window_activity}").parse().unwrap(),
            )
        })
        .collect();
    let latest = *before.values().max().unwrap();
    while std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        <= latest + 1
    {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let engine = Engine::start(server.socket());
    eventually("idle sessions seeded", || {
        let sessions = engine.sessions();
        (sessions.len() == 2
            && sessions
                .iter()
                .all(|s| s.activity.last_output.is_some() && !s.panes.is_empty()))
        .then_some(())
    })
    .await;
    for session in engine.sessions() {
        let last = session
            .activity
            .last_output
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert_eq!(
            last, before[&session.name],
            "{} acquired a new activity timestamp",
            session.name
        );
        assert!(
            !session.activity.active,
            "{} became active while followed",
            session.name
        );
    }
    server.run(&["send-keys", "-t", "alpha", "echo real-output", "Enter"]);
    eventually("real output marks active", || {
        engine
            .sessions()
            .iter()
            .find(|s| s.name == "alpha" && s.activity.active)
            .map(|_| ())
    })
    .await;
    engine.stop().await;
}

/// A program that repaints its whole screen when its window changes size,
/// as vim does, has not written anything new: the claim that resized it
/// leaves the session idle and its last output where it was. Writing later
/// is news again. Like Claude Code, it repaints all it has shown from the
/// top, so the taller window shows a banner that was above the screen. A
/// follower that starts later starts from the same last output.
#[tokio::test(flavor = "multi_thread")]
async fn a_repaint_for_a_new_size_is_not_activity() {
    let Some(server) = Server::start_in("terminal-repaint") else {
        return;
    };
    server.new_session("alpha", 100, 30);
    let script = server.dir().join("repaint.sh");
    write_script(
        &script,
        format!(
            "#!/bin/sh\npaint() {{ printf '\\033[H\\033[2Kbanner\\n'; seq 1 40; printf ready; }}\ntrap 'paint; touch {}' WINCH\npaint\nwhile :; do sleep 0.2; done\n",
            server.dir().join("repainted").display()
        ),
    );
    server.run(&[
        "respawn-pane",
        "-k",
        "-t",
        "alpha",
        script.to_str().unwrap(),
    ]);
    let wrote_at = || -> u64 {
        server
            .display("alpha", "#{window_activity}")
            .parse()
            .unwrap()
    };
    // Its handler is set by the time it has painted.
    eventually("the program painted", || {
        capture(&server, "alpha").contains("ready").then_some(())
    })
    .await;
    let before = wrote_at();
    while std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        <= before + 1
    {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    let last = |engine: &Engine| engine.sessions()[0].activity.last_output;
    let idle = eventually("seeded idle", || last(&engine)).await;

    engine.claim(pane, 1, 100, 50).await.unwrap();
    eventually("the program repainted", || {
        server.dir().join("repainted").exists().then_some(())
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let session = &engine.sessions()[0];
    assert!(!session.activity.active, "a repaint made it active");
    assert_eq!(
        session.activity.last_output,
        Some(idle),
        "a repaint moved its last output"
    );

    // tmux counted the repaint as activity. The next follower, as after a
    // node restarts, starts from the output this one kept as it left.
    let idle_secs = idle
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    engine.stop().await;
    assert!(wrote_at() > idle_secs, "tmux saw the repaint");
    let engine = Engine::start(server.socket());
    seeded_pane(&engine).await;
    let again = eventually("followed again", || last(&engine)).await;
    assert_eq!(again, idle, "a new follower took the repaint for output");

    // The same repaint with no new size is the program writing.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let pid = server.display("alpha", "#{pane_pid}");
    std::process::Command::new("kill")
        .args(["-WINCH", pid.trim()])
        .status()
        .unwrap();
    eventually("a later write is news", || {
        engine.sessions()[0].activity.active.then_some(())
    })
    .await;
    engine.stop().await;
}

/// A pane given a new size whose program writes late, as a shell on a
/// loaded machine redraws: its WINCH runs `trap` after 1.6 s, well past
/// the engine's one-second redraw window. Lets the session go idle, claims
/// the window larger and returns once the engine has read what `drawn`
/// looks for, with the session's last output from before.
async fn late_after_a_resize(
    server: &Server,
    trap: &str,
    drawn: impl Fn(&str) -> bool,
) -> (Engine, std::time::SystemTime) {
    server.new_session("alpha", 100, 30);
    let script = server.dir().join("late.sh");
    write_script(
        &script,
        format!(
            "#!/bin/sh\ntrap 'sleep 1.6; {trap}' WINCH\nprintf '\\033[H\\033[2Jprompt$ ready'\nwhile :; do sleep 0.1; done\n"
        ),
    );
    server.run(&[
        "respawn-pane",
        "-k",
        "-t",
        "alpha",
        script.to_str().unwrap(),
    ]);
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    read_text(&engine, pane, "prompt$ ready").await;
    eventually("idle", || {
        (!engine.sessions()[0].activity.active).then_some(())
    })
    .await;
    let idle = engine.sessions()[0]
        .activity
        .last_output
        .expect("it wrote once");
    engine.claim(pane, 1, 100, 50).await.unwrap();
    let read = tokio::time::timeout(ahjo_testkit::timeout(Duration::from_secs(10)), async {
        while !engine.text(pane).is_some_and(|text| drawn(&text)) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    assert!(
        read.is_ok(),
        "the engine did not read the late write; it holds {:?} and tmux {:?}",
        engine.text(pane),
        capture(server, "alpha")
    );
    (engine, idle)
}

/// A program slow to redraw for its new size has still written nothing
/// new: a redraw that comes well after tmux reported the size, showing
/// only what it showed before, leaves the session idle (ahjo-otk5).
#[tokio::test(flavor = "multi_thread")]
async fn a_late_redraw_for_a_new_size_is_not_activity() {
    let Some(server) = Server::start_in("terminal-late-redraw") else {
        return;
    };
    // The same prompt, two lines lower: the redraw has been read.
    let (engine, idle) = late_after_a_resize(
        &server,
        "printf \"\\033[H\\033[2J\\n\\nprompt\\$ ready\"",
        |text| {
            text.lines()
                .nth(2)
                .is_some_and(|l| l.starts_with("prompt$"))
        },
    )
    .await;
    let session = &engine.sessions()[0];
    assert!(!session.activity.active, "a late redraw made it active");
    assert_eq!(
        session.activity.last_output,
        Some(idle),
        "a late redraw moved its last output"
    );

    // tmux counted the redraw as activity. With the seat given back, only
    // the redraw is left to say that the next follower needs told.
    let pane = session.panes[0].id;
    engine.release(pane, 1).await.unwrap();
    engine.stop().await;
    let secs =
        |at: std::time::SystemTime| at.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let counted: u64 = server
        .display("alpha", "#{window_activity}")
        .parse()
        .unwrap();
    assert!(counted > secs(idle), "tmux saw the redraw");
    let engine = Engine::start(server.socket());
    seeded_pane(&engine).await;
    let again = eventually("followed again", || {
        engine.sessions()[0].activity.last_output
    })
    .await;
    assert_eq!(
        secs(again),
        secs(idle),
        "a new follower took the late redraw for output"
    );
    engine.stop().await;
}

/// New text that comes as late after a resize is news, even from a program
/// that clears its screen first, as a test watcher does when it reruns.
#[tokio::test(flavor = "multi_thread")]
async fn new_text_late_after_a_new_size_is_activity() {
    let Some(server) = Server::start_in("terminal-late-news") else {
        return;
    };
    let (engine, idle) = late_after_a_resize(
        &server,
        "printf \"\\033[H\\033[2Jtests passed: 42 fresh results\"",
        |text| text.contains("fresh results"),
    )
    .await;
    let session = &engine.sessions()[0];
    assert!(session.activity.active, "new text left it idle");
    assert_ne!(
        session.activity.last_output,
        Some(idle),
        "new text kept its last output"
    );
    engine.stop().await;
}

/// What changes as a window resizes still shows: a program that changes
/// folder in its redraw (or a `cd` typed in another client just then) is
/// read as a redraw, not news, yet the session's folder follows it. The
/// facts read for the layout change come before the program moves.
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_changed_during_a_redraw_shows() {
    let Some(server) = Server::start_in("terminal-redraw-folder") else {
        return;
    };
    server.new_session("alpha", 100, 30);
    let moved = server.dir().join("moved");
    std::fs::create_dir(&moved).unwrap();
    let script = server.dir().join("move.sh");
    write_script(
        &script,
        format!(
            "#!/bin/sh\ncd '{}'\ntrap 'sleep 0.2; cd {}; printf \"\\033[H\\033[2Kmoved\\n\"' WINCH\nprintf here\nwhile :; do sleep 0.1; done\n",
            server.dir().display(),
            moved.display()
        ),
    );
    server.run(&[
        "respawn-pane",
        "-k",
        "-t",
        "alpha",
        script.to_str().unwrap(),
    ]);
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    read_text(&engine, pane, "here").await;
    let here = server.dir().display().to_string();
    eventually("the first folder", || {
        (facts_of(&engine)?.path == here).then_some(())
    })
    .await;
    // Going quiet after news reads the facts too; none is due now.
    eventually("idle", || {
        (!engine.sessions()[0].activity.active).then_some(())
    })
    .await;

    engine.claim(pane, 1, 100, 50).await.unwrap();
    let want = moved.display().to_string();
    eventually("the folder the redraw moved to", || {
        (facts_of(&engine)?.path == want).then_some(())
    })
    .await;
    engine.stop().await;
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// A follower that only watched, while its program set a mode long after
/// it attached, leaves the session's options as they were: it neither
/// sized the window nor skipped a redraw.
#[tokio::test(flavor = "multi_thread")]
async fn a_watching_follower_keeps_no_output_for_a_later_mode_change() {
    let Some(server) = Server::start_in("terminal-modes") else {
        return;
    };
    server.new_session("alpha", 100, 30);
    let script = server.dir().join("modes.sh");
    write_script(
        &script,
        "#!/bin/sh\nprintf ready\nsleep 2\nprintf '\\033[?25l'\nwhile :; do sleep 1; done\n",
    );
    server.run(&[
        "respawn-pane",
        "-k",
        "-t",
        "alpha",
        script.to_str().unwrap(),
    ]);
    let engine = Engine::start(server.socket());
    seeded_pane(&engine).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    engine.stop().await;
    let kept = server.run(&["show-options", "-q", "-t", "alpha"]);
    assert!(!kept.contains("@ahjo-"), "a watcher wrote: {kept}");
}

/// A follower starts from the last output in any of the session's windows,
/// not only the one the user has open.
#[tokio::test(flavor = "multi_thread")]
async fn a_follower_starts_from_output_in_another_window() {
    let Some(server) = Server::start_in("terminal-windows") else {
        return;
    };
    server.new_session("alpha", 100, 30);
    server.run(&["new-window", "-d", "-t", "alpha"]);
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    // Sizing the window makes this follower keep the output as it leaves.
    engine.claim(pane, 1, 90, 30).await.unwrap();
    window_becomes(&server, "alpha", "90x30").await;
    engine.stop().await;
    let left: u64 = server
        .run(&["show-options", "-qv", "-t", "alpha", "@ahjo-left"])
        .trim()
        .parse()
        .expect("the follower kept its output");
    while now_secs() <= left + 6 {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let wrote = now_secs();
    server.run(&["send-keys", "-t", "alpha:1", "echo later", "Enter"]);
    eventually("the other window wrote", || {
        let text = server.run(&["capture-pane", "-p", "-t", "alpha:1"]);
        text.lines()
            .any(|line| line.trim() == "later")
            .then_some(())
    })
    .await;

    let engine = Engine::start(server.socket());
    seeded_pane(&engine).await;
    let last = eventually("followed again", || {
        engine.sessions().first()?.activity.last_output
    })
    .await;
    let last = last
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    assert!(
        last >= wrote,
        "started from {last}, before the output at {wrote}"
    );
    engine.stop().await;
}

/// ahjo-05qj: as a node is started again, its follower leaves word of the
/// session's last output, and what tmux counts in the seconds after is taken
/// for a redraw. A question asked in them still shows as waiting, and stops
/// when answered.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_asked_just_after_a_follower_left_waits_and_clears() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 100, 30);
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    // Sizing the window makes this follower keep the output as it leaves.
    engine.claim(pane, 1, 90, 30).await.unwrap();
    window_becomes(&server, "alpha", "90x30").await;
    engine.stop().await;
    let left = server.run(&["show-options", "-qv", "-t", "alpha", "@ahjo-left"]);
    assert!(!left.trim().is_empty(), "the follower kept nothing");
    // It left just now, however long the rest takes here.
    let left = (now_secs() + 600).to_string();
    server.run(&["set-option", "-t", "alpha", "@ahjo-left", &left]);
    // The second of the last output is over, so one read has seen it all.
    let wrote = || -> u64 {
        server
            .display("alpha", "#{window_activity}")
            .parse()
            .unwrap()
    };
    while now_secs() < wrote() + 2 {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let engine = Engine::start_lazy(server.socket());
    engine.fresh().await;
    assert_eq!(waiting_in(&engine, "alpha"), Some(vec![]));
    let looking = engine.look();
    server.run(&["send-keys", "-t", "alpha", PROMPT, "Enter"]);
    eventually("the question waits", || {
        (!waiting_in(&engine, "alpha")?.is_empty()).then_some(())
    })
    .await;
    server.run(&["send-keys", "-t", "alpha", "1", "Enter"]);
    eventually("the question clears", || {
        waiting_in(&engine, "alpha")?.is_empty().then_some(())
    })
    .await;
    drop(looking);
    engine.stop().await;
}

/// A tmux server's backend that counts the commands run on it.
struct Counting {
    inner: ahjo_term::backend::tmux::Socket,
    commands: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    hold: std::sync::Arc<Hold>,
}

/// Holds the reply of one session listing back, once armed.
#[derive(Default)]
struct Hold {
    armed: std::sync::atomic::AtomicBool,
    held: tokio::sync::Notify,
    /// Every read of the sessions' panes fails.
    is_unread: std::sync::atomic::AtomicBool,
    /// No listing of the sessions is answered.
    is_silent: std::sync::atomic::AtomicBool,
    /// No read of a pane's screen is answered.
    is_unseen: std::sync::atomic::AtomicBool,
    /// Nor any read of this pane's, `%0`, which `held` tells of.
    unseen: std::sync::Mutex<Option<String>>,
    /// No client that attaches is answered, which `held` tells of.
    is_unattached: std::sync::atomic::AtomicBool,
    release: tokio::sync::Notify,
}

impl ahjo_term::backend::Backend for Counting {
    fn launch_gate(&self, channel: &str) -> Option<String> {
        self.inner.launch_gate(channel)
    }
    fn create_session<'a>(
        &'a self,
        spec: &'a ahjo_term::SessionSpec,
    ) -> ahjo_term::backend::Reply<'a, ahjo_term::SessionRef> {
        self.inner.create_session(spec)
    }
    fn kill_session<'a>(
        &'a self,
        session: &'a ahjo_term::SessionRef,
    ) -> ahjo_term::backend::Reply<'a, ()> {
        self.inner.kill_session(session)
    }
    fn command<'a>(&'a self, args: &'a [&'a str]) -> ahjo_term::backend::Reply<'a, String> {
        self.commands
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Box::pin(async move {
            let is_unread = &self.hold.is_unread;
            if args[0] == "list-panes" && is_unread.load(std::sync::atomic::Ordering::SeqCst) {
                anyhow::bail!("lost server");
            }
            let unanswered = match args[0] {
                "list-sessions" => self
                    .hold
                    .is_silent
                    .load(std::sync::atomic::Ordering::SeqCst),
                "capture-pane" => {
                    let unseen = self.hold.unseen.lock().unwrap().clone();
                    let is_unseen = unseen.as_deref() == args.last().copied();
                    if is_unseen {
                        self.hold.held.notify_one();
                    }
                    is_unseen
                        || self
                            .hold
                            .is_unseen
                            .load(std::sync::atomic::Ordering::SeqCst)
                }
                _ => false,
            };
            if unanswered {
                std::future::pending::<()>().await;
            }
            let reply = self.inner.command(args).await;
            let armed = &self.hold.armed;
            if args[0] == "list-sessions" && armed.swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                self.hold.held.notify_one();
                self.hold.release.notified().await;
            }
            reply
        })
    }
    fn size<'a>(
        &'a self,
        session: &'a str,
        cols: u16,
        rows: u16,
    ) -> ahjo_term::backend::Reply<'a, ()> {
        self.inner.size(session, cols, rows)
    }
    fn stream<'a>(
        &'a self,
        args: &'a [&'a str],
    ) -> ahjo_term::backend::Reply<'a, ahjo_term::backend::Stream> {
        self.inner.stream(args)
    }
    fn attach<'a>(&'a self, session: &'a str) -> ahjo_term::backend::Attaching<'a> {
        let unattached = &self.hold.is_unattached;
        if unattached.load(std::sync::atomic::Ordering::SeqCst) {
            self.hold.held.notify_one();
            return Box::pin(std::future::pending());
        }
        self.inner.attach(session)
    }
}

/// With nobody looking at the session list, a node that follows no session
/// runs no tmux commands; it lists while someone looks, and once for an
/// ask that must be current.
#[tokio::test(flavor = "multi_thread")]
async fn nobody_looking_runs_nothing() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 100, 30);
    let commands = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = || commands.load(std::sync::atomic::Ordering::SeqCst);
    let engine = Engine::start_lazy(Counting {
        inner: server.socket(),
        commands: commands.clone(),
        hold: Default::default(),
    });
    engine.ready().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let before = count();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(count(), before, "polled tmux while nobody looked");

    server.new_session("beta", 100, 30);
    engine.fresh().await;
    assert_eq!(engine.sessions().len(), 2, "an ask lists the server now");

    let looking = engine.look();
    let before = count();
    eventually("a listing while someone looks", || {
        (count() > before).then_some(())
    })
    .await;
    drop(looking);
    engine.stop().await;
}

/// ahjo-loi2: a session whose panes could not be read keeps nobody waiting
/// for the others. It is listed without any until a listing can read them.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_whose_panes_could_not_be_read_keeps_nobody_waiting() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 100, 30);
    let hold = std::sync::Arc::new(Hold::default());
    let engine = Engine::start_lazy(Counting {
        inner: server.socket(),
        commands: Default::default(),
        hold: hold.clone(),
    });
    engine.ready().await;
    let panes = || -> Vec<(String, usize)> {
        let sessions = engine.sessions().into_iter();
        sessions.map(|s| (s.name, s.panes.len())).collect()
    };
    let is_unread = |is| {
        let unread = &hold.is_unread;
        unread.store(is, std::sync::atomic::Ordering::SeqCst);
    };

    is_unread(true);
    server.new_session("beta", 100, 30);
    let listed = async {
        engine.fresh().await;
        engine.ready().await;
    };
    (tokio::time::timeout(Duration::from_secs(20), listed).await).expect("nothing to wait for");
    assert_eq!(panes(), [("alpha".into(), 1), ("beta".into(), 0)]);
    let unlisted = engine.unlisted().expect("it is said");
    assert!(unlisted.why.contains("panes could not be read"));

    is_unread(false);
    engine.fresh().await;
    engine.ready().await;
    assert_eq!(panes(), [("alpha".into(), 1), ("beta".into(), 1)]);
    assert!(engine.unlisted().is_none());
    engine.stop().await;
}

/// ahjo-5cua: a server that did not answer once is known to answer as soon
/// as it does, though nobody looks or asks meanwhile and a screen of it
/// cannot be read, and then it is left alone again.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_answers_again_is_no_longer_silent_though_nobody_looks() {
    use std::sync::atomic::Ordering::SeqCst;
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 100, 30);
    let hold = std::sync::Arc::new(Hold::default());
    let commands = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let engine = Engine::start_lazy(Counting {
        inner: server.socket(),
        commands: commands.clone(),
        hold: hold.clone(),
    });
    engine.ready().await;
    let mut changes = engine.watch();
    changes.borrow_and_update();

    hold.is_silent.store(true, SeqCst);
    engine.fresh().await;
    assert!(engine.unlisted().expect("it is said").is_silent);
    assert!(changes.has_changed().unwrap(), "who watches is told");
    changes.borrow_and_update();

    // A new session's screen is read first thing.
    server.new_session("beta", 100, 30);
    hold.is_unseen.store(true, SeqCst);
    hold.is_silent.store(false, SeqCst);
    eventually("the server listed again, unasked", || {
        engine.unlisted().is_none().then_some(())
    })
    .await;
    assert!(changes.has_changed().unwrap(), "who watches is told");
    let asked = async {
        engine.fresh().await;
        engine.ready().await;
    };
    (tokio::time::timeout(Duration::from_secs(20), asked).await).expect("an answer");
    assert!(engine.unlisted().is_none(), "it answers");
    assert_eq!(engine.sessions().len(), 2);

    hold.is_unseen.store(false, SeqCst);
    engine.fresh().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let before = commands.load(SeqCst);
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(commands.load(SeqCst), before, "it is asked no more");
    engine.stop().await;
}

/// A session whose screen is never shown keeps no other's from being read,
/// however often the listing is asked for.
#[tokio::test(flavor = "multi_thread")]
async fn a_screen_that_is_never_shown_keeps_no_other_from_being_read() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 100, 30);
    let asks =
        "printf 'Do you want to proceed?\\n❯ 1. Yes\\n  2. No\\n\\nEsc to cancel\\n'; sleep 600";
    server.run(&["new-session", "-d", "-s", "beta", asks]);
    let hold = std::sync::Arc::new(Hold::default());
    *hold.unseen.lock().unwrap() = Some("%0".to_owned());
    let engine = Engine::start_lazy(Counting {
        inner: server.socket(),
        commands: Default::default(),
        hold: hold.clone(),
    });
    engine.ready().await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let asks = || engine.sessions().iter().any(|s| !s.waiting.is_empty());
    while !asks() {
        assert!(tokio::time::Instant::now() < deadline, "never read");
        // Each breaks off what the one before it still reads.
        engine.fresh().await;
    }
    engine.stop().await;
}

/// A stop does not wait for a screen the server does not show.
#[tokio::test]
async fn a_stop_waits_for_no_screen() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 100, 30);
    let hold = std::sync::Arc::new(Hold::default());
    *hold.unseen.lock().unwrap() = Some("%0".to_owned());
    let engine = Engine::start_lazy(Counting {
        inner: server.socket(),
        commands: Default::default(),
        hold: hold.clone(),
    });
    hold.held.notified().await;
    // From here the clock moves only when all there is to do is wait for it.
    tokio::time::pause();
    let begun = tokio::time::Instant::now();
    engine.stop().await;
    assert_eq!(begun.elapsed(), Duration::ZERO);
}

/// A listing that read the server before the question does not answer it,
/// though it finishes after.
#[tokio::test(flavor = "multi_thread")]
async fn a_listing_under_way_is_not_fresh() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 100, 30);
    let hold = std::sync::Arc::new(Hold::default());
    let engine = Engine::start_lazy(Counting {
        inner: server.socket(),
        commands: Default::default(),
        hold: hold.clone(),
    });
    engine.ready().await;
    hold.armed.store(true, std::sync::atomic::Ordering::SeqCst);
    drop(engine.look());
    hold.held.notified().await;
    server.new_session("beta", 100, 30);
    // Polled in this order: the question is asked, then the listing ends.
    tokio::join!(engine.fresh(), async { hold.release.notify_one() });
    let sessions = engine.sessions();
    let names: Vec<_> = sessions.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["alpha", "beta"]);
    engine.stop().await;
}

/// ahjo-6fxv: a stop ends though a follower waits on a server that hangs,
/// with more typed to it than its socket takes.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_does_not_wait_for_a_server_that_hangs() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 100, 30);
    let engine = Engine::start(server.socket());
    let pane = seeded_pane(&engine).await;
    let hangs = server.hang();
    // Until the queue is full too, so a stop finds no room in it.
    let mut typed = 0;
    while engine.send_input(pane, vec![b'a'; 16 << 10]).await.is_ok() {
        typed += 1;
        assert!(typed < 1000, "a hung server took it all");
    }
    let stopped = tokio::time::timeout(Duration::from_secs(20), engine.stop()).await;
    drop(hangs);
    stopped.expect("the engine to stop");
}

/// Nor for one that takes the client and says nothing.
#[tokio::test]
async fn a_stop_does_not_wait_for_an_attach_without_an_answer() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 100, 30);
    let hold = std::sync::Arc::new(Hold::default());
    hold.is_unattached
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let engine = Engine::start(Counting {
        inner: server.socket(),
        commands: Default::default(),
        hold: hold.clone(),
    });
    hold.held.notified().await;
    let stopped = tokio::time::timeout(Duration::from_secs(20), engine.stop()).await;
    stopped.expect("the engine to stop");
}
