//! The terminals area on the socket against a real tmux: a headless client
//! connects to a node holding only terminals, watches a pane and types into
//! it. Linux and macOS only; skips without tmux unless `AHJO_REQUIRE_TMUX=1`.
#![cfg(unix)]

use std::time::{Duration, Instant};

use ahjo_core::Hello;
use ahjo_terminals_contract::{self as protocol, Up};
use ahjo_testkit::node::Node;
use ahjo_testkit::tmux::Server as Tmux;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

/// A node with only terminals, following `tmux`'s server, with `launch` as
/// its launcher's file.
async fn node(tmux: &Tmux, launch: &str) -> Node {
    let file = tmux.dir().join("launch.conf");
    std::fs::write(&file, launch).unwrap();
    let config = format!(
        "[terminals]\nsocket = {:?}\nlaunch = {:?}\n",
        tmux.socket_path(),
        file
    );
    Node::start(&[ahjo_terminals::LISTING], &config)
        .await
        .unwrap()
}

/// Listing through an already running node must not disturb any session,
/// including one with another node and an ordinary attached terminal.
#[tokio::test(flavor = "multi_thread")]
async fn listing_does_not_touch_sessions_with_other_clients() {
    use ahjo_testkit::tmux::{capture, eventually};
    use std::os::fd::FromRawFd;

    struct Viewer {
        child: std::process::Child,
        _master: std::fs::File,
    }
    impl Drop for Viewer {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    let Some(tmux) = Tmux::start_in("list-with-other-clients") else {
        return;
    };
    let program = "sh -c 'trap \"printf WINCH\" WINCH; printf \"\\033[?1049hREADY\"; while :; do sleep 1; done'";
    // tmux's own server log records commands, including commands on control
    // clients, without instrumenting the node or relying on a mock backend.
    let output = tmux
        .command()
        .current_dir(tmux.dir())
        .args([
            "-vv",
            "new-session",
            "-d",
            "-s",
            "alpha",
            "-x",
            "100",
            "-y",
            "30",
            program,
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    tmux.run(&[
        "new-session",
        "-d",
        "-s",
        "beta",
        "-x",
        "100",
        "-y",
        "30",
        program,
    ]);
    tmux.run(&["set-option", "-g", "focus-events", "on"]);

    let (mut master, mut slave) = (-1, -1);
    let size = libc::winsize {
        ws_row: 45,
        ws_col: 140,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: openpty initializes both descriptors, each owned exactly once.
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
    // SAFETY: both descriptors came from the successful call above.
    let master = unsafe { std::fs::File::from_raw_fd(master) };
    let slave = unsafe { std::fs::File::from_raw_fd(slave) };
    let child = tmux
        .command()
        .args(["attach-session", "-t", "alpha"])
        .env("TERM", "xterm")
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave)
        .spawn()
        .unwrap();
    let _viewer = Viewer {
        child,
        _master: master,
    };
    let first = node(&tmux, "").await;
    let first_sessions = first.sessions();
    eventually("first node follows both sessions", || {
        let listed = first_sessions.list();
        (listed.len() == 2
            && listed.iter().all(|s| {
                s.panes
                    .first()
                    .and_then(|p| first_sessions.screen(p.id))
                    .is_some()
            }))
        .then_some(())
    })
    .await;
    let second = node(&tmux, "").await;
    eventually("first node and the terminal attached", || {
        (tmux.clients().len() == 3).then_some(())
    })
    .await;
    eventually("full-screen programs ready", || {
        ["alpha", "beta"]
            .iter()
            .all(|s| capture(&tmux, s).contains("READY"))
            .then_some(())
    })
    .await;
    // Let attach and resize effects finish before taking the baseline.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let snapshot = || {
        ["alpha", "beta"].map(|s| {
            (
                tmux.display(s, "#{session_activity}"),
                tmux.window_size(s),
                capture(&tmux, s),
            )
        })
    };
    let before = snapshot();
    tokio::time::sleep(Duration::from_secs(2)).await;
    let log = std::fs::read_dir(tmux.dir())
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("tmux-server-")
        })
        .unwrap();
    let offset = std::fs::metadata(&log).unwrap().len() as usize;
    let (mut ws, _) = tokio_tungstenite::connect_async(second.ws()).await.unwrap();
    until(&mut ws, "both sessions", |f| {
        f[0] == protocol::SESSIONS
            && std::str::from_utf8(&f[1..]).is_ok_and(|s| s.contains("alpha") && s.contains("beta"))
    })
    .await;
    eventually("facts refresh commands logged", || {
        let text = std::fs::read_to_string(&log).ok()?;
        let trace = text.get(offset..)?;
        (trace.matches("cmdq_fire_command").count() >= 4 && trace.contains("list-clients"))
            .then_some(())
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let log_text = std::fs::read_to_string(&log).unwrap();
    let trace = &log_text[offset..];
    let commands: Vec<_> = trace
        .lines()
        .filter(|line| line.contains("cmdq_fire_command"))
        .collect();
    assert!(
        commands.iter().any(|line| line.contains("list-sessions")),
        "{commands:?}"
    );
    assert!(
        commands.iter().any(|line| line.contains("list-clients")),
        "{commands:?}"
    );
    assert!(
        commands
            .iter()
            .all(|line| !line.contains("refresh-client") && !line.contains("resize-window")),
        "{commands:?}"
    );
    assert_eq!(before, snapshot(), "listing changed tmux session state");
    assert_eq!(
        tmux.clients().len(),
        3,
        "listing attached an unopened session"
    );
    drop(ws);
    second.stop().await;
    first.stop().await;
}

/// The sessions `session_list` lists.
async fn listed(node: &Node) -> Vec<Value> {
    let list = node.call("session_list", json!({})).await.unwrap();
    list["sessions"].as_array().unwrap().clone()
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// The next binary frame, or a panic after five seconds.
async fn next_frame(ws: &mut Ws) -> Vec<u8> {
    loop {
        let message = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("timed out waiting for a frame")
            .expect("socket closed")
            .unwrap();
        if let Message::Binary(bytes) = message {
            return bytes.to_vec();
        }
    }
}

/// Reads frames until one satisfies `check`.
async fn until(ws: &mut Ws, what: &str, mut check: impl FnMut(&[u8]) -> bool) -> Vec<u8> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        let frame = next_frame(ws).await;
        if check(&frame) {
            return frame;
        }
    }
}

fn pane_of(frame: &[u8]) -> u32 {
    u32::from_le_bytes(frame[1..5].try_into().unwrap())
}

/// How many others the session list in `frame` says are attached to
/// `session`: `None` in the list if it does not say, `None` for a frame
/// that lists no such session.
fn attached(frame: &[u8], session: &str) -> Option<Option<u64>> {
    if frame[0] != protocol::SESSIONS {
        return None;
    }
    let list: Vec<Value> = serde_json::from_slice(&frame[1..]).unwrap();
    let listed = list.iter().find(|listed| listed["name"] == session)?;
    Some(listed["foreign"].as_u64())
}

/// The first number of others that `ws` is told `session` has.
async fn first_count(ws: &mut Ws, session: &str) -> u64 {
    let told = until(ws, "a count of its clients", |f| {
        attached(f, session).flatten().is_some()
    });
    attached(&told.await, session).flatten().unwrap()
}

/// A client is told how many others are attached to a session only as
/// counted since it connected: its app may size one that nobody is attached
/// to. The node lists alpha with nobody there; someone attaches while no
/// client is connected, so it lists nothing again. The first number a new
/// client hears has them.
#[tokio::test(flavor = "multi_thread")]
async fn a_client_is_told_no_count_from_before_it_connected() {
    let Some(tmux) = Tmux::start_in("counted-since") else {
        return;
    };
    tmux.run(&["new-session", "-d", "-s", "alpha", "-x", "100", "-y", "30"]);
    let node = node(&tmux, "").await;
    assert_eq!(listed(&node).await.len(), 1);
    let _attached = tmux.viewer("alpha", 91, 23);
    ahjo_testkit::tmux::window_becomes(&tmux, "alpha", "91x23").await;

    let (mut ws, _) = tokio_tungstenite::connect_async(node.ws()).await.unwrap();
    assert_eq!(first_count(&mut ws, "alpha").await, 1);
    node.stop().await;
}

/// The count comes to each new client though it is what it was, whether the
/// node only lists the session or follows it for another client.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_client_is_told_a_count_that_did_not_change() {
    let Some(tmux) = Tmux::start_in("counted-again") else {
        return;
    };
    tmux.run(&["new-session", "-d", "-s", "alpha", "-x", "100", "-y", "30"]);
    let pane = tmux.run(&["display-message", "-p", "-t", "alpha", "#{pane_id}"]);
    let pane: u32 = pane.trim().trim_start_matches('%').parse().unwrap();
    let node = node(&tmux, "").await;
    assert_eq!(listed(&node).await.len(), 1);

    let (mut first, _) = tokio_tungstenite::connect_async(node.ws()).await.unwrap();
    assert_eq!(first_count(&mut first, "alpha").await, 0);

    let watch = protocol::encode_up(&Up::Subscribe(pane));
    first.send(Message::Binary(watch.into())).await.unwrap();
    until(&mut first, "alpha's screen", |f| f[0] == protocol::SCREEN).await;
    let (mut second, _) = tokio_tungstenite::connect_async(node.ws()).await.unwrap();
    assert_eq!(first_count(&mut second, "alpha").await, 0);
    node.stop().await;
}

/// Every connection hears the hello before anything else: which node, device
/// and environment answered, and which protocol it speaks. Needs no tmux
/// server: a node with no sessions still says hello.
#[tokio::test(flavor = "multi_thread")]
async fn every_connection_starts_with_the_hello() {
    let dir = ahjo_testkit::fresh_dir("ahjo-hello");
    let config = format!(
        "[node]\ndevice = \"test-rig\"\n[terminals]\nsocket = {:?}\n",
        dir.join("tmux")
    );
    let node = Node::start(&[ahjo_terminals::LISTING], &config)
        .await
        .unwrap();
    for _ in 0..2 {
        let (mut ws, _) = tokio_tungstenite::connect_async(node.ws()).await.unwrap();
        let hello = next_frame(&mut ws).await;
        assert_eq!(hello[0], ahjo_core::frame::HELLO, "the hello comes first");
        let hello = Hello::decode(&hello).unwrap();
        assert_eq!(hello.node, node.id());
        assert_eq!(hello.device, "test-rig");
        assert_eq!(hello.version, ahjo_node_kit::VERSION);
        assert_eq!(hello.protocol, ahjo_core::PROTOCOL);
        assert_eq!(next_frame(&mut ws).await[0], protocol::SESSIONS);
    }
    node.stop().await;
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_watches_and_types_into_a_pane() {
    let Some(tmux) = Tmux::start() else { return };
    tmux.run(&[
        "new-session",
        "-d",
        "-s",
        "alpha",
        "-x",
        "100",
        "-y",
        "30",
        "env PS1='$ ' sh",
    ]);
    tmux.run(&["send-keys", "-t", "alpha", "echo seeded-marker", "Enter"]);
    let pane: u32 = tmux
        .run(&["display-message", "-p", "-t", "alpha", "#{pane_id}"])
        .trim()
        .trim_start_matches('%')
        .parse()
        .unwrap();

    let node = node(&tmux, "").await;
    let addr = node.address();

    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
        .await
        .unwrap();

    // The session list arrives on connect and again as the engine finds panes.
    until(&mut ws, "alpha in the session list", |f| {
        f[0] == protocol::SESSIONS
            && serde_json::from_slice::<Vec<Value>>(&f[1..]).is_ok_and(|sessions| {
                sessions.iter().any(|session| {
                    session["name"] == "alpha"
                        && session["panes"].as_array().is_some_and(|panes| {
                            panes.iter().any(|entry| {
                                entry["id"] == pane && entry["cols"] == 100 && entry["rows"] == 30
                            })
                        })
                })
            })
    })
    .await;

    // Subscribing gives the whole screen first, at the pane's own size.
    ws.send(Message::Binary(
        protocol::encode_up(&Up::Subscribe(pane)).into(),
    ))
    .await
    .unwrap();
    let screen = until(&mut ws, "the screen", |f| f[0] == protocol::SCREEN).await;
    assert_eq!(pane_of(&screen), pane);
    assert_eq!(u16::from_le_bytes([screen[5], screen[6]]), 100);
    assert_eq!(u16::from_le_bytes([screen[7], screen[8]]), 30);
    let mut seen = vt100::Parser::new(30_u16.try_into().unwrap(), 100_u16.try_into().unwrap(), 0);
    seen.process(&screen[9..]);
    assert!(seen.screen().contents().contains("seeded-marker"));

    // Typing arrives as output frames; time each keystroke's round trip.
    let mut round_trips = Vec::new();
    for (i, key) in "echo hi-$((6*7))".bytes().enumerate() {
        let sent = Instant::now();
        ws.send(Message::Binary(
            protocol::encode_up(&Up::Input(pane, vec![key])).into(),
        ))
        .await
        .unwrap();
        let echoed = until(&mut ws, &format!("the echo of key {i}"), |f| {
            f[0] == protocol::OUTPUT && pane_of(f) == pane
        })
        .await;
        round_trips.push(sent.elapsed());
        seen.process(&echoed[5..]);
    }
    ws.send(Message::Binary(
        protocol::encode_up(&Up::Input(pane, b"\r".to_vec())).into(),
    ))
    .await
    .unwrap();
    while !seen.screen().contents().contains("hi-42") {
        let frame = until(&mut ws, "hi-42", |f| f[0] == protocol::OUTPUT).await;
        seen.process(&frame[5..]);
    }
    round_trips.sort();
    eprintln!(
        "FINDING keystroke round trip, client socket to echo (n={}): p50 {:?}, max {:?}",
        round_trips.len(),
        round_trips[round_trips.len() / 2],
        round_trips.last().unwrap()
    );

    // A killed pane is reported gone.
    tmux.run(&["new-session", "-d", "-s", "keep"]);
    tmux.run(&["kill-session", "-t", "alpha"]);
    until(&mut ws, "pane gone", |f| {
        f[0] == protocol::PANE_GONE && pane_of(f) == pane
    })
    .await;

    // And the client never changed the window's size.
    assert!(
        tmux.run(&["list-sessions", "-F", "#{session_name}"])
            .contains("keep")
    );
    drop(ws);
    node.stop().await;
}

/// Issue #15 over the socket: a client claims a pane's seat at its grid, the
/// session list tells it and every other client who holds the seat, and the
/// seat is given back when the client goes.
#[tokio::test(flavor = "multi_thread")]
async fn a_client_claims_the_seat_and_gives_it_back_when_it_goes() {
    let Some(tmux) = Tmux::start() else {
        return;
    };
    tmux.run(&["new-session", "-d", "-s", "alpha", "-x", "100", "-y", "30"]);
    let pane: u32 = tmux
        .run(&["display-message", "-p", "-t", "alpha", "#{pane_id}"])
        .trim()
        .trim_start_matches('%')
        .parse()
        .unwrap();
    let node = node(&tmux, "").await;
    let addr = node.address();
    let connect = move || async move {
        let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
            .await
            .unwrap();
        until(&mut ws, "the pane listed", |f| {
            f[0] == protocol::SESSIONS && std::str::from_utf8(&f[1..]).unwrap().contains("\"cols\"")
        })
        .await;
        ws
    };
    let seat = |frame: &[u8], seat: &str| {
        frame[0] == protocol::SESSIONS && std::str::from_utf8(&frame[1..]).unwrap().contains(seat)
    };
    let mut claimer = connect().await;
    let mut other = connect().await;

    claimer
        .send(Message::Binary(
            protocol::encode_up(&Up::Claim(pane, 90, 25)).into(),
        ))
        .await
        .unwrap();
    until(&mut claimer, "seat mine", |f| seat(f, "\"seat\":\"mine\"")).await;
    until(&mut other, "seat other", |f| seat(f, "\"seat\":\"other\"")).await;
    let size = || {
        tmux.run(&[
            "display-message",
            "-p",
            "-t",
            "alpha",
            "#{window_width}x#{window_height}",
        ])
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while size().trim() != "90x25" {
        assert!(Instant::now() < deadline, "the window never took the claim");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    drop(claimer);
    // The key: a session's folder may have the word in its name.
    until(&mut other, "the seat free", |f| {
        f[0] == protocol::SESSIONS && !std::str::from_utf8(&f[1..]).unwrap().contains("\"seat\":")
    })
    .await;
    let ours = tmux.run(&["list-clients", "-F", "#{client_flags}"]);
    assert!(
        ours.contains("ignore-size"),
        "our client stopped sizing: {ours}"
    );

    tmux.run(&["set-option", "-w", "-t", "alpha", "window-size", "manual"]);
    let before = size();
    other
        .send(Message::Binary(
            protocol::encode_up(&Up::Claim(pane, 40, 10)).into(),
        ))
        .await
        .unwrap();
    let refused = until(&mut other, "pinned claim refused", |f| {
        f[0] == protocol::CLAIM_REFUSED
    })
    .await;
    assert_eq!(pane_of(&refused), pane);
    assert!(
        std::str::from_utf8(&refused[5..])
            .unwrap()
            .contains("pinned")
    );
    assert_eq!(size(), before);

    drop(other);
    node.stop().await;
}

/// Issue #17 over the socket: the overview sends thumbnails while it is on,
/// at most twice a second per pane, and nothing once it is off.
#[tokio::test(flavor = "multi_thread")]
async fn the_overview_sends_thumbnails_until_it_stops() {
    let Some(tmux) = Tmux::start() else {
        return;
    };
    tmux.run(&[
        "new-session",
        "-d",
        "-s",
        "busy",
        "-x",
        "60",
        "-y",
        "10",
        "while :; do echo busy-$RANDOM; sleep 0.05; done",
    ]);
    tmux.run(&[
        "new-session",
        "-d",
        "-s",
        "quiet",
        "-x",
        "50",
        "-y",
        "8",
        "env PS1='$ ' sh",
    ]);
    tmux.run(&["send-keys", "-t", "quiet", "echo quiet-marker", "Enter"]);
    let node = node(&tmux, "").await;
    let addr = node.address();
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
        .await
        .unwrap();
    let on = |on| Message::Binary(protocol::encode_up(&Up::Overview(on)).into());

    ws.send(on(true)).await.unwrap();
    let quiet = until(&mut ws, "the quiet session's thumbnail", |f| {
        f[0] == protocol::THUMBNAIL
            && std::str::from_utf8(&f[9..])
                .unwrap()
                .contains("quiet-marker")
    })
    .await;
    assert_eq!(u16::from_le_bytes([quiet[5], quiet[6]]), 50);
    assert_eq!(u16::from_le_bytes([quiet[7], quiet[8]]), 8);

    // Over two seconds the busy pane, writing twenty times a second, is sent
    // at most five times (two a second, plus one for the tick in flight); the
    // quiet one, which has not changed, not again.
    let quiet_pane = pane_of(&quiet);
    let mut busy = 0;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while let Ok(Some(Ok(message))) = tokio::time::timeout_at(deadline, ws.next()).await {
        if let Message::Binary(f) = message
            && f[0] == protocol::THUMBNAIL
        {
            assert_ne!(pane_of(&f), quiet_pane, "an unchanged pane was sent again");
            busy += 1;
        }
    }
    assert!((2..=5).contains(&busy), "busy thumbnails in 2 s: {busy}");

    // Off means off, once what was already on its way has arrived.
    ws.send(on(false)).await.unwrap();
    let settle = tokio::time::Instant::now() + Duration::from_millis(200);
    while let Ok(Some(_)) = tokio::time::timeout_at(settle, ws.next()).await {}
    let deadline = tokio::time::Instant::now() + Duration::from_millis(1500);
    while let Ok(Some(Ok(message))) = tokio::time::timeout_at(deadline, ws.next()).await {
        if let Message::Binary(f) = message {
            assert_ne!(
                f[0],
                protocol::THUMBNAIL,
                "a thumbnail after the overview stopped"
            );
        }
    }

    drop(ws);
    node.stop().await;
}
/// Issue #20 over the socket: the client gets the launcher on connect, a
/// launch answers with the new session's id once it is listed, and a delete
/// answers once the session is gone.
#[tokio::test(flavor = "multi_thread")]
async fn a_client_launches_and_deletes_a_session() {
    let Some(tmux) = Tmux::start() else {
        return;
    };
    tmux.run(&["new-session", "-d", "-s", "keep"]);
    // Its own folder: the node looks for projects three levels under it, and
    // a shared one such as /tmp may hold tens of thousands (ahjo-zhbn).
    let folder = tmux.dir().display().to_string();
    let node = node(&tmux, &format!("folder {folder}")).await;
    let addr = node.address();
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
        .await
        .unwrap();
    let config = until(&mut ws, "the launcher", |f| f[0] == protocol::LAUNCHER).await;
    assert!(
        std::str::from_utf8(&config[1..])
            .unwrap()
            .contains(&format!("\"folders\":[\"{folder}\"]"))
    );

    // The grid of the window it is launched into (#161).
    let launched = node
        .call(
            "session_launch",
            json!({"harness": "shell", "folder": folder, "name": "fresh",
                "cols": 90, "rows": 28}),
        )
        .await
        .unwrap();
    let session = launched["session"].as_str().unwrap().to_owned();
    assert!(
        listed(&node)
            .await
            .iter()
            .any(|s| s["id"] == session.as_str() && s["name"] == "fresh"),
        "listed before the answer"
    );
    assert_eq!(tmux.window_size("fresh"), "90x28");

    let killed = node
        .call("session_delete", json!({"session": session}))
        .await
        .unwrap();
    assert_eq!(killed["killed"], true);
    assert_eq!(
        tmux.run(&["list-sessions", "-F", "#{session_name}"]).trim(),
        "keep"
    );

    drop(ws);
    node.stop().await;
}
/// The app's Send carries its own threshold: text longer than it reaches
/// the pane as a file, though the node's own threshold (16 KiB) is higher,
/// and a send without one keeps the node's.
#[tokio::test(flavor = "multi_thread")]
async fn a_send_frame_carries_its_own_threshold() {
    use ahjo_testkit::tmux::{capture, eventually};
    let Some(tmux) = Tmux::start() else { return };
    tmux.new_session("alpha", 100, 30);
    let pane: u32 = tmux
        .run(&["display-message", "-p", "-t", "alpha", "#{pane_id}"])
        .trim()
        .trim_start_matches('%')
        .parse()
        .unwrap();
    let node = node(&tmux, "").await;
    let (mut ws, _) = tokio_tungstenite::connect_async(node.ws()).await.unwrap();
    until(&mut ws, "alpha's pane listed", |f| {
        f[0] == protocol::SESSIONS && std::str::from_utf8(&f[1..]).unwrap().contains("alpha")
    })
    .await;
    let send = |id, above, text: &str| {
        Message::Binary(
            protocol::encode_up(&Up::Send {
                pane,
                id,
                enter: false,
                ready: false,
                above,
                text: text.into(),
            })
            .into(),
        )
    };
    let delivered =
        |id: u32| move |f: &[u8]| f[0] == protocol::DELIVERED && f[5..9] == id.to_le_bytes();
    let text = "y".repeat(2048);
    ws.send(send(1, Some(1024), &text)).await.unwrap();
    let answer = until(&mut ws, "the first send delivered", delivered(1)).await;
    assert_eq!(answer[9], protocol::Outcome::Delivered as u8);
    let sends = node.dir().join("sends");
    let folders: Vec<_> = std::fs::read_dir(&sends).unwrap().collect();
    assert_eq!(folders.len(), 1);
    let file = folders[0].as_ref().unwrap().path().join("message.txt");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    eventually("the line naming the file", || {
        let screen = capture(&tmux, "alpha").replace('\n', "");
        screen.contains(&file.display().to_string()).then_some(())
    })
    .await;
    assert!(!capture(&tmux, "alpha").contains("yyyy"));

    tmux.run(&["send-keys", "-t", "alpha", "C-u"]);
    ws.send(send(2, None, &text)).await.unwrap();
    until(&mut ws, "the second send delivered", delivered(2)).await;
    eventually("the text pasted itself", || {
        let screen = capture(&tmux, "alpha").replace('\n', "");
        screen.contains(&text).then_some(())
    })
    .await;
    assert_eq!(std::fs::read_dir(&sends).unwrap().count(), 1);
    drop(ws);
    node.stop().await;
}

/// Issue #22 over the socket: matches stream and then the end, and the
/// history behind a match comes back read-only.
#[tokio::test(flavor = "multi_thread")]
async fn a_client_searches_scrollback_and_reads_history() {
    let Some(tmux) = Tmux::start() else {
        return;
    };
    tmux.new_session("alpha", 80, 10);
    // Wait for the shell before typing: otherwise its first prompt can be
    // drawn into the command's output, merging the marker with the command.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let screen = tmux.run(&["capture-pane", "-p", "-t", "alpha"]);
        if screen.lines().any(|line| line.trim_end().ends_with('$')) {
            break;
        }
        assert!(Instant::now() < deadline, "shell did not become ready");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tmux.run(&[
        "send-keys",
        "-t",
        "alpha",
        "echo found-me; seq 1 100",
        "Enter",
    ]);
    let node = node(&tmux, "").await;
    let addr = node.address();
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
        .await
        .unwrap();
    until(&mut ws, "alpha listed", |f| {
        f[0] == protocol::SESSIONS && std::str::from_utf8(&f[1..]).unwrap().contains("\"cols\"")
    })
    .await;
    // Search tmux's history only after seq has scrolled the marker off.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let screen = tmux.run(&["capture-pane", "-p", "-t", "alpha"]);
        if screen.lines().any(|line| line.trim() == "100") {
            break;
        }
        assert!(Instant::now() < deadline, "seq did not finish");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let search = |query: &str| {
        Message::Binary(
            protocol::encode_up(&Up::Search {
                id: 1,
                query: query.into(),
            })
            .into(),
        )
    };
    ws.send(search("found-me")).await.unwrap();
    let mut lines = Vec::new();
    let end = loop {
        let f = until(&mut ws, "search frames", |f| {
            f[0] == protocol::MATCH || f[0] == protocol::SEARCHED
        })
        .await;
        if f[0] == protocol::SEARCHED {
            break f;
        }
        assert_eq!(&f[1..5], &[1, 0, 0, 0]);
        let pane = u32::from_le_bytes(f[5..9].try_into().unwrap());
        let line = u32::from_le_bytes(f[9..13].try_into().unwrap());
        lines.push((pane, line, String::from_utf8(f[13..].to_vec()).unwrap()));
    };
    let matches = u32::from_le_bytes(end[5..9].try_into().unwrap());
    assert_eq!(matches as usize, lines.len());
    let (pane, line, _) = lines
        .iter()
        // The output line, not the typed one.
        .find(|(_, _, text)| {
            text.split('\n')
                .nth(1)
                .is_some_and(|l| l.ends_with("found-me") && !l.contains("echo"))
        })
        .expect("the marker's output line")
        .clone();

    ws.send(Message::Binary(
        protocol::encode_up(&Up::History { pane, id: 2 }).into(),
    ))
    .await
    .unwrap();
    let history = until(&mut ws, "the history", |f| f[0] == protocol::HISTORY).await;
    assert_eq!(&history[1..5], &[2, 0, 0, 0]);
    assert_eq!(history[9], 1);
    let text = String::from_utf8(history[10..].to_vec()).unwrap();
    assert!(
        text.lines()
            .nth(line as usize)
            .unwrap()
            .contains("found-me")
    );

    drop(ws);
    node.stop().await;
}

/// A history of a watched pane that is printing comes where the output
/// before it leaves the client's screen, however many are asked for, and one
/// is answered also when the client stops watching or starts over
/// (ahjo-nsmw).
#[tokio::test(flavor = "multi_thread")]
async fn a_history_comes_in_step_with_the_output() {
    let Some(tmux) = Tmux::start() else {
        return;
    };
    let print = "i=0; while :; do i=$((i+1)); echo line-$i; sleep 0.001; done";
    tmux.run(&[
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
    let node = node(&tmux, "").await;
    let (mut ws, _) = tokio_tungstenite::connect_async(node.ws()).await.unwrap();
    let pane = ahjo_testkit::tmux::eventually("alpha's pane", || {
        Some(node.sessions().list().first()?.panes.first()?.id)
    })
    .await;
    let say = |up: Up| Message::Binary(protocol::encode_up(&up).into());
    let ask = |id: u32| say(Up::History { pane, id });
    ws.send(say(Up::Subscribe(pane))).await.unwrap();
    let mut screen = None;
    let mut read = 0;
    for id in 1..=20 {
        ws.send(ask(id)).await.unwrap();
        until(&mut ws, "a history in step", |f| {
            match f[0] {
                protocol::SCREEN if pane_of(f) == pane => {
                    let size = |at: usize| u16::from_le_bytes([f[at], f[at + 1]]);
                    let (cols, rows) = (size(5), size(7));
                    let mut fresh =
                        vt100::Parser::new(rows.try_into().unwrap(), cols.try_into().unwrap(), 0);
                    fresh.process(&f[9..]);
                    screen = Some(fresh);
                }
                protocol::OUTPUT if pane_of(f) == pane => {
                    screen.as_mut().expect("a screen first").process(&f[5..]);
                }
                protocol::HISTORY => {
                    read += 1;
                    assert_eq!(u32::from_le_bytes(f[1..5].try_into().unwrap()), read);
                    let text = std::str::from_utf8(&f[10..]).unwrap();
                    let lines: Vec<&str> = text.lines().collect();
                    let last = lines[lines.len() - 24..].join("\n");
                    let shown = screen.as_ref().expect("a screen first").screen().contents();
                    assert_eq!(last.trim_end(), shown.trim_end(), "history {read}");
                }
                _ => {}
            }
            f[0] == protocol::HISTORY
        })
        .await;
    }
    // Each that is asked for is answered, once.
    for up in [
        ask(30),
        say(Up::Subscribe(pane)),
        ask(31),
        say(Up::Unsubscribe(pane)),
        ask(32),
    ] {
        ws.send(up).await.unwrap();
    }
    let mut answered = Vec::new();
    until(&mut ws, "an answer to each", |f| {
        if f[0] == protocol::HISTORY {
            assert_eq!(f[9], 1, "it was read");
            answered.push(u32::from_le_bytes(f[1..5].try_into().unwrap()));
        }
        answered.len() == 3
    })
    .await;
    answered.sort();
    assert_eq!(answered, [30, 31, 32]);

    drop(ws);
    node.stop().await;
}

/// Issue #39 over the socket: two tmux servers, the service user's and
/// another user's, show as one list; a launch, a pane's input, a search and
/// a delete each reach the right one. Both scratch servers run as whoever
/// runs the test, so that user plays the other user too.
#[tokio::test(flavor = "multi_thread")]
async fn a_client_sees_and_uses_another_users_server() {
    let (Some(own), Some(other)) = (Tmux::start(), Tmux::start()) else {
        return;
    };
    own.run(&["new-session", "-d", "-s", "mine", "env PS1='$ ' sh"]);
    other.run(&["new-session", "-d", "-s", "theirs", "env PS1='$ ' sh"]);
    let user = ahjo_testkit::tmux::whoami();
    let launch = own.dir().join("launch.conf");
    std::fs::write(&launch, format!("folder {}", own.dir().display())).unwrap();
    let config = format!(
        "[terminals]\nsocket = {:?}\nlaunch = {:?}\nusers = {{ {user} = {:?} }}\n",
        own.socket_path(),
        launch,
        other.socket_path()
    );
    let node = Node::start(&[ahjo_terminals::LISTING], &config)
        .await
        .unwrap();
    let addr = node.address();
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
        .await
        .unwrap();
    // The session list comes before the launcher on connect, and it already
    // holds both servers' panes when the engines synced first.
    let mut launcher = None;
    let mut both_listed = false;
    let mut other_pane = None;
    until(&mut ws, "the launcher and both servers' sessions", |f| {
        let json = std::str::from_utf8(&f[1..]).unwrap();
        match f[0] {
            protocol::LAUNCHER => launcher = Some(json.to_owned()),
            protocol::SESSIONS => {
                let sessions: Vec<Value> = serde_json::from_str(json).unwrap();
                other_pane = sessions
                    .iter()
                    .find(|session| session["name"] == "theirs")
                    .and_then(|session| session["panes"].as_array())
                    .and_then(|panes| panes.first())
                    .filter(|pane| pane["command"] == "sh")
                    .cloned();
                both_listed |= json.contains(r#"{"id":"$0","name":"mine","panes":[{"#)
                    && json.contains(&format!(
                        r#"{{"id":"$0@{user}","name":"theirs","user":"{user}","panes":[{{"#
                    ))
            }
            _ => {}
        }
        launcher.is_some() && both_listed && other_pane.is_some()
    })
    .await;
    assert!(
        launcher
            .unwrap()
            .contains(&format!("\"users\":[\"{user}\"]"))
    );
    let theirs = listed(&node)
        .await
        .into_iter()
        .find(|s| s["name"] == "theirs")
        .unwrap();
    let pane = theirs["panes"][0]["id"].as_u64().unwrap() as u32;
    assert_eq!(pane >> 24, 1, "the other server's pane carries its index");
    let other_pane = other_pane.unwrap();
    assert_eq!(other_pane["id"], pane);
    assert_eq!(
        other_pane["command"], "sh",
        "command follows the remapped pane"
    );

    // Typing into their pane reaches their server.
    ws.send(Message::Binary(
        protocol::encode_up(&Up::Subscribe(pane)).into(),
    ))
    .await
    .unwrap();
    until(&mut ws, "their pane's screen", |f| {
        f[0] == protocol::SCREEN && pane_of(f) == pane
    })
    .await;
    ws.send(Message::Binary(
        protocol::encode_up(&Up::Input(pane, b"echo hub-typed\r".to_vec())).into(),
    ))
    .await
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !other
        .run(&["capture-pane", "-p", "-t", "theirs"])
        .lines()
        .any(|l| l.ends_with("hub-typed") && !l.contains("echo"))
    {
        assert!(Instant::now() < deadline, "the input reached their pane");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // A search finds it under the hub's id for their pane.
    ws.send(Message::Binary(
        protocol::encode_up(&Up::Search {
            id: 3,
            query: "hub-typed".into(),
        })
        .into(),
    ))
    .await
    .unwrap();
    let found = until(&mut ws, "a match", |f| f[0] == protocol::MATCH).await;
    assert_eq!(u32::from_le_bytes(found[5..9].try_into().unwrap()), pane);

    // A launch for them lands on their server only.
    let launched = node
        .call(
            "session_launch",
            json!({"harness": "shell", "folder": own.dir(), "name": "fresh", "user": user}),
        )
        .await
        .unwrap();
    let session = launched["session"].as_str().unwrap().to_owned();
    assert_eq!(session, format!("$1@{user}"));
    let names = |tmux: &Tmux| tmux.run(&["list-sessions", "-F", "#{session_name}"]);
    assert_eq!(
        names(&other).lines().collect::<Vec<_>>(),
        ["fresh", "theirs"]
    );
    assert_eq!(names(&own).trim(), "mine");

    // Renaming it by the hub's id (#184) renames it there, even though the
    // service user's server has a session of that name.
    node.call(
        "session_edit",
        json!({"session": session.clone(), "name": "mine"}),
    )
    .await
    .unwrap();
    assert_eq!(
        names(&other).lines().collect::<Vec<_>>(),
        ["mine", "theirs"]
    );
    assert_eq!(names(&own).trim(), "mine");
    assert!(
        listed(&node)
            .await
            .iter()
            .any(|s| s["id"] == session.as_str() && s["name"] == "mine"),
        "listed under the new name before the answer"
    );

    // The mouse toggle (#184) reaches every server the hub follows.
    for word in ["on", "off"] {
        let set = node
            .call("session_edit_mouse", json!({"mouse": word}))
            .await
            .unwrap();
        assert_eq!(
            (set["applied"].as_u64(), set["total"].as_u64()),
            (Some(2), Some(2))
        );
        for tmux in [&own, &other] {
            assert_eq!(tmux.run(&["show-options", "-gv", "mouse"]).trim(), word);
        }
    }

    // Deleting it by the hub's id kills it there.
    node.call("session_delete", json!({"session": session}))
        .await
        .unwrap();
    assert_eq!(names(&other).trim(), "theirs");
    assert_eq!(names(&own).trim(), "mine");

    drop(ws);
    node.stop().await;
}

/// Two people type behind a text that waits for its agent. One gives it up
/// with Ctrl+C: the other is told that its typing went too, the one who
/// pressed it is not (ahjo-z6xf).
#[tokio::test(flavor = "multi_thread")]
async fn a_client_is_told_that_another_gave_up_its_typing() {
    let Some(tmux) = Tmux::start() else { return };
    tmux.new_session("keep", 80, 24);
    let node = node(&tmux, "harness slow sleep 600").await;
    node.call(
        "session_launch",
        json!({"harness": "slow", "folder": tmux.dir(), "name": "slow"}),
    )
    .await
    .unwrap();
    let sessions = listed(&node).await;
    let slow = sessions.iter().find(|s| s["name"] == "slow").unwrap();
    let pane = u32::try_from(slow["panes"][0]["id"].as_u64().unwrap()).unwrap();
    let (mut one, _) = tokio_tungstenite::connect_async(node.ws()).await.unwrap();
    let (mut two, _) = tokio_tungstenite::connect_async(node.ws()).await.unwrap();
    let frame = |up: Up| Message::Binary(protocol::encode_up(&up).into());
    let is_history = |f: &[u8]| f[0] == protocol::HISTORY;
    let is_untaken = |f: &[u8]| f[0] == protocol::INPUT_UNTAKEN;
    // A client's frames are taken in order, so once its history is answered
    // what it sent before is in.
    let text = Up::Send {
        pane,
        id: 7,
        enter: true,
        ready: true,
        above: None,
        text: "touch held".into(),
    };
    one.send(frame(text)).await.unwrap();
    one.send(frame(Up::Input(pane, b"mine".to_vec())))
        .await
        .unwrap();
    one.send(frame(Up::History { pane, id: 1 })).await.unwrap();
    until(&mut one, "the text to be in", is_history).await;
    let typed = Up::Input(pane, b"touch typed\r".to_vec());
    two.send(frame(typed)).await.unwrap();
    two.send(frame(Up::History { pane, id: 1 })).await.unwrap();
    until(&mut two, "the typing to be in", is_history).await;

    one.send(frame(Up::Input(pane, b"\x03".to_vec())))
        .await
        .unwrap();
    let told = until(&mut two, "told that its typing went", is_untaken).await;
    let given_up = protocol::input_untaken(pane, protocol::Untaken::GivenUp);
    assert_eq!(told, given_up);
    one.send(frame(Up::History { pane, id: 2 })).await.unwrap();
    until(&mut one, "its own history", |f| {
        assert!(!is_untaken(f), "who pressed it knows");
        is_history(f)
    })
    .await;
    assert!(!tmux.dir().join("typed").exists());
    node.stop().await;
}

/// Keys a client types for an agent that turns out to have quit go nowhere,
/// and the client is told (ahjo-z6xf). A command's keys, answered as sent,
/// still arrive.
#[tokio::test(flavor = "multi_thread")]
async fn a_client_is_told_that_its_keys_were_for_an_agent_that_quit() {
    use ahjo_testkit::tmux::eventually;
    let Some(tmux) = Tmux::start() else { return };
    let shell = tmux.dir().join("shell");
    ahjo_testkit::tmux::write_script(
        &shell,
        "#!/bin/sh\n[ \"$1\" = -c ] && exec /bin/bash \"$@\"\nexec /bin/bash --noprofile --norc -i\n",
    );
    tmux.new_session("keep", 80, 24);
    tmux.run(&["set-option", "-g", "default-shell", shell.to_str().unwrap()]);
    let node = node(&tmux, "harness quits false").await;
    node.call(
        "session_launch",
        json!({"harness": "quits", "folder": tmux.dir(), "name": "left"}),
    )
    .await
    .unwrap();
    let sessions = listed(&node).await;
    let left = sessions.iter().find(|s| s["name"] == "left").unwrap();
    let pane = u32::try_from(left["panes"][0]["id"].as_u64().unwrap()).unwrap();
    let (mut ws, _) = tokio_tungstenite::connect_async(node.ws()).await.unwrap();
    let frame = |up: Up| Message::Binary(protocol::encode_up(&up).into());
    let text = Up::Send {
        pane,
        id: 7,
        enter: true,
        ready: true,
        above: None,
        text: "touch held".into(),
    };
    // Taken in the order one client sends them.
    ws.send(frame(text)).await.unwrap();
    let typed = Up::Input(pane, b"touch typed\r".to_vec());
    ws.send(frame(typed)).await.unwrap();
    let mut told = vec![
        protocol::input_untaken(pane, protocol::Untaken::AgentQuit),
        protocol::delivered(pane, 7, protocol::Outcome::Failed),
    ];
    until(&mut ws, "told that neither went in", |f| {
        told.retain(|expected| expected != f);
        told.is_empty()
    })
    .await;
    node.call(
        "session_send_keys",
        json!({"session": "left", "keys": ["touch sent", "Enter"]}),
    )
    .await
    .unwrap();
    eventually("the command's keys", || {
        tmux.dir().join("sent").exists().then_some(())
    })
    .await;
    assert!(!tmux.dir().join("typed").exists());
    assert!(!tmux.dir().join("held").exists());
    node.stop().await;
}
