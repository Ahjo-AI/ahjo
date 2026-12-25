//! Force the orders tmux can give replies and notifications in against a
//! real scratch tmux: output between a pause reseed's capture and cursor
//! replies, or from after the capture but before its reply, a claim's
//! resize between a follower's first listing and its capture, and a pause
//! told after the reply to the command that asked for it. The proxies gate,
//! hold or move lines; they do not fake screens.
#![cfg(unix)]

use std::collections::VecDeque;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use ahjo_term::backend::{Attaching, Backend, ControlClient, Reply, Stream, tmux::Socket};
use ahjo_term::control::{Event, Notification, Parser};
use ahjo_term::engine::{Engine, EngineTimings, PaneUpdate};
use ahjo_testkit::tmux::{Server, capture, eventually, normalise, write_script};
use anyhow::Result;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Notify, mpsc};

#[derive(Debug, PartialEq, Eq)]
enum Step {
    CursorHeld,
    Capture,
    LateOutput,
}

/// What a [`Gated`] reseed waits for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Hold {
    /// The cursor's command, until the test lets it go.
    Cursor,
    /// The capture's reply and those after it, until the output that came
    /// since has gone on: tmux's order while another pane's output holds the
    /// replies up (`control_write_pending` in its `control.c`).
    Replies,
}

#[derive(Clone)]
struct Gated {
    socket: Socket,
    hold: Hold,
    armed: Arc<AtomicBool>,
    steps: mpsc::UnboundedSender<Step>,
    release: Arc<Notify>,
}

impl Backend for Gated {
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
            let ControlClient {
                mut reader,
                mut writer,
                watcher,
                parser,
            } = self.socket.attach(session).await?;
            let (app_read, mut proxy_write) = tokio::io::duplex(64 * 1024);
            let (proxy_read, app_write) = tokio::io::duplex(64 * 1024);
            let armed = self.armed.clone();
            let steps = self.steps.clone();
            let release = self.release.clone();
            let hold = self.hold;
            tokio::spawn(async move {
                let mut input = BufReader::new(proxy_read);
                let mut line = String::new();
                let mut capture_seen = false;
                let mut gated = false;
                loop {
                    line.clear();
                    if input.read_line(&mut line).await.unwrap() == 0 {
                        break;
                    }
                    if armed.load(Ordering::SeqCst)
                        && hold == Hold::Cursor
                        && !gated
                        && line.starts_with("capture-pane -p -e -J ")
                    {
                        capture_seen = true;
                    }
                    if capture_seen && line.starts_with("display-message -p -t ") {
                        gated = true;
                        capture_seen = false;
                        let _ = steps.send(Step::CursorHeld);
                        release.notified().await;
                    }
                    if writer.write_all(line.as_bytes()).await.is_err() {
                        break;
                    }
                    if writer.flush().await.is_err() {
                        break;
                    }
                }
                let _ = writer.shutdown().await;
            });
            let armed = self.armed.clone();
            let steps = self.steps.clone();
            tokio::spawn(async move {
                let mut parser = Parser::new();
                let mut line = Vec::new();
                let mut block = Vec::new();
                let mut held = Vec::new();
                let mut captured = false;
                let mut late = Vec::new();
                loop {
                    line.clear();
                    match reader.read_until(b'\n', &mut line).await {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                    block.extend_from_slice(&line);
                    let Some(event) = parser.line(line.strip_suffix(b"\n").unwrap_or(&line)) else {
                        continue;
                    };
                    let mut raw = std::mem::take(&mut block);
                    let is_capture = armed.load(Ordering::SeqCst)
                        && matches!(&event, Event::Reply { from_us: true, lines, .. }
                            if lines.iter().any(|s| s.contains("BEFORE")));
                    if hold == Hold::Replies
                        && (is_capture || !held.is_empty())
                        && matches!(event, Event::Reply { .. })
                    {
                        held.append(&mut raw);
                    }
                    if proxy_write.write_all(&raw).await.is_err() {
                        break;
                    }
                    if proxy_write.flush().await.is_err() {
                        break;
                    }
                    if !armed.load(Ordering::SeqCst) {
                        continue;
                    }
                    match event {
                        Event::Reply { .. } if is_capture && !captured => {
                            captured = true;
                            let _ = steps.send(Step::Capture);
                        }
                        Event::Notification(Notification::Output { data, .. }) if captured => {
                            late.extend_from_slice(&data);
                            if late.windows(5).any(|w| w == b"FINAL") {
                                if proxy_write
                                    .write_all(&std::mem::take(&mut held))
                                    .await
                                    .is_err()
                                {
                                    break;
                                }
                                let _ = steps.send(Step::LateOutput);
                                captured = false;
                            }
                        }
                        _ => {}
                    }
                }
            });
            Ok(ControlClient {
                reader: Box::pin(BufReader::new(app_read)),
                writer: Box::pin(app_write),
                watcher,
                parser,
            })
        })
    }
}

async fn next(steps: &mut mpsc::UnboundedReceiver<Step>) -> Step {
    tokio::time::timeout(Duration::from_secs(10), steps.recv())
        .await
        .expect("control step timed out")
        .expect("proxy closed")
}

#[tokio::test(flavor = "multi_thread")]
async fn late_output_after_pause_capture_is_not_lost() -> Result<()> {
    late_output_is_kept(Hold::Cursor).await
}

/// What a pane writes after the capture can come before its reply; the seed
/// does not take it for older than the capture (ahjo-30yq).
#[tokio::test(flavor = "multi_thread")]
async fn output_after_the_capture_that_comes_before_its_reply_is_not_lost() -> Result<()> {
    late_output_is_kept(Hold::Replies).await
}

async fn late_output_is_kept(hold: Hold) -> Result<()> {
    let Some(server) = Server::start_in("ahjo-reseed-order") else {
        return Ok(());
    };
    let script = server.dir().join("producer");
    write_script(
        &script,
        "#!/bin/sh\nprintf '\\033[2J\\033[HBEFORE'\nIFS= read -r trigger\nprintf '\\033[2J\\033[HFINAL'\nIFS= read -r finish\n",
    );
    server.run(&[
        "new-session",
        "-d",
        "-s",
        "race",
        "-x",
        "80",
        "-y",
        "24",
        script.to_str().unwrap(),
    ]);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let armed = Arc::new(AtomicBool::new(false));
    let release = Arc::new(Notify::new());
    let engine = Engine::start(Gated {
        socket: server.socket(),
        hold,
        armed: armed.clone(),
        steps: tx,
        release: release.clone(),
    });
    let mut changes = engine.watch();
    let pane = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(p) = engine
                .snapshot()
                .sessions
                .iter()
                .find(|s| s.name == "race")
                .and_then(|s| s.panes.first())
                .filter(|p| p.synced && p.text.contains("BEFORE"))
            {
                break p.id;
            }
            changes.changed().await.unwrap();
        }
    })
    .await
    .expect("initial screen");
    let mut viewer = engine.subscribe(pane).unwrap();
    assert!(viewer.screen.is_some());
    armed.store(true, Ordering::SeqCst);
    let client = server.run(&["list-clients", "-F", "#{client_name}"]);
    server.run(&[
        "refresh-client",
        "-t",
        client.trim(),
        "-A",
        &format!("%{pane}:pause"),
    ]);
    let (mut held, mut captured) = (hold == Hold::Replies, false);
    while !held || !captured {
        match next(&mut rx).await {
            Step::CursorHeld => held = true,
            Step::Capture => captured = true,
            other => panic!("unexpected {other:?}"),
        }
    }
    server.run(&["send-keys", "-t", &format!("%{pane}"), "go", "Enter"]);
    assert_eq!(next(&mut rx).await, Step::LateOutput);
    let final_screen = normalise(&capture(&server, "race"));
    assert!(final_screen.contains("FINAL"), "{final_screen:?}");
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if matches!(
                viewer.updates.recv().await.unwrap(),
                PaneUpdate::Screen { .. }
            ) {
                break;
            }
        }
    })
    .await
    .expect("reseeded screen");
    let held = normalise(&engine.text(pane).expect("pane seeded"));
    assert_eq!(
        held, final_screen,
        "held screen must match tmux after the late output"
    );
    engine.stop().await;
    Ok(())
}

/// Holds a follower's lines in the order a claim made at once can meet
/// them: its first listing's reply waits until the claim's resize has gone
/// to tmux, so the first capture is taken at the new size, and tmux's
/// layout change and the program's redraw come only after that capture's
/// cursor reply, as tmux sent them in CI (ahjo-a0l9).
#[derive(Clone)]
struct ClaimFirst {
    socket: Socket,
    /// Set once the held layout change and output have gone on.
    told: Arc<AtomicBool>,
}

/// Where a [`ClaimFirst`] follower is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Held {
    /// Before the first listing's reply.
    Listing,
    /// Holding replies until the claim's resize has been sent.
    Replies,
    /// Holding notifications until the first capture's cursor reply.
    Notifications,
    /// Passing everything.
    Done,
}

impl Backend for ClaimFirst {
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
            let ControlClient {
                mut reader,
                mut writer,
                watcher,
                parser,
            } = self.socket.attach(session).await?;
            let (app_read, mut proxy_write) = tokio::io::duplex(64 * 1024);
            let (proxy_read, app_write) = tokio::io::duplex(64 * 1024);
            // The commands sent, in order, for their replies to be told by.
            let sent: Arc<Mutex<VecDeque<String>>> = Arc::default();
            let resized = Arc::new(AtomicBool::new(false));
            let (commands, claimed) = (sent.clone(), resized.clone());
            let told = self.told.clone();
            tokio::spawn(async move {
                let mut input = BufReader::new(proxy_read);
                let mut line = String::new();
                loop {
                    line.clear();
                    if input.read_line(&mut line).await.unwrap() == 0 {
                        break;
                    }
                    commands.lock().unwrap().push_back(line.clone());
                    // Before it goes, so its reply cannot come first. The
                    // capture the release lets the engine ask for is
                    // written after it.
                    if line.starts_with("refresh-client -C ") {
                        claimed.store(true, Ordering::SeqCst);
                    }
                    if writer.write_all(line.as_bytes()).await.is_err()
                        || writer.flush().await.is_err()
                    {
                        break;
                    }
                }
                let _ = writer.shutdown().await;
            });
            tokio::spawn(async move {
                let mut parser = Parser::new();
                let mut line = Vec::new();
                let mut block = Vec::new();
                let mut replies = Vec::new();
                let (mut layouts, mut notifications) = (Vec::new(), Vec::new());
                let mut held = Held::Listing;
                loop {
                    line.clear();
                    match reader.read_until(b'\n', &mut line).await {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                    block.extend_from_slice(&line);
                    let Some(event) = parser.line(line.strip_suffix(b"\n").unwrap_or(&line)) else {
                        continue;
                    };
                    let raw = std::mem::take(&mut block);
                    if held == Held::Replies && resized.load(Ordering::SeqCst) {
                        held = Held::Notifications;
                        if proxy_write
                            .write_all(&std::mem::take(&mut replies))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    let mut pass = Vec::new();
                    match event {
                        Event::Reply { from_us: true, .. } => {
                            let command = sent.lock().unwrap().pop_front().unwrap_or_default();
                            if held == Held::Listing && command.starts_with("list-panes ") {
                                held = Held::Replies;
                            }
                            if held == Held::Replies {
                                replies.extend_from_slice(&raw);
                            } else {
                                pass.extend_from_slice(&raw);
                            }
                            if held == Held::Notifications && command.contains("#{cursor_x}") {
                                held = Held::Done;
                                // The layout first, as tmux tells it before
                                // the program has redrawn.
                                pass.append(&mut layouts);
                                pass.append(&mut notifications);
                            }
                        }
                        _ if matches!(held, Held::Replies | Held::Notifications) => {
                            if raw.starts_with(b"%layout-change") {
                                layouts.extend_from_slice(&raw);
                            } else {
                                notifications.extend_from_slice(&raw);
                            }
                        }
                        _ => pass = raw,
                    }
                    if proxy_write.write_all(&pass).await.is_err()
                        || proxy_write.flush().await.is_err()
                    {
                        break;
                    }
                    if held == Held::Done {
                        told.store(true, Ordering::SeqCst);
                    }
                }
            });
            Ok(ControlClient {
                reader: Box::pin(BufReader::new(app_read)),
                writer: Box::pin(app_write),
                watcher,
                parser,
            })
        })
    }
}

/// The app attaching a session nobody followed claims its window at once,
/// and tmux can resize it before the follower's first capture and tell of
/// the new layout only after that capture. The pane is seeded at the size
/// the capture was taken at, so its text stays on screen, and the
/// program's redraw for the size, showing only that text again, leaves the
/// session idle with its last output where it was (ahjo-a0l9).
#[tokio::test(flavor = "multi_thread")]
async fn a_claim_before_the_first_capture_seeds_its_size_and_leaves_the_session_idle() {
    let Some(server) = Server::start_in("ahjo-claim-first") else {
        return;
    };
    server.new_session("alpha", 100, 30);
    // A prompt that the program draws again for a new size, two lines
    // lower, once told to: after tmux has told of the layout. Its handler is
    // set before the prompt shows, so the claim's resize finds it.
    let script = server.dir().join("prompt.sh");
    write_script(
        &script,
        "#!/bin/sh\nstty -echo\ntrap 'read go; printf \"\\033[5;1Hprompt\\$ ready\"' WINCH\nprintf '\\033[3;1Hprompt$ ready'\nwhile :; do sleep 0.1; done\n",
    );
    server.run(&[
        "respawn-pane",
        "-k",
        "-t",
        "alpha",
        script.to_str().unwrap(),
    ]);
    eventually("the prompt on screen", || {
        capture(&server, "alpha")
            .contains("prompt$ ready")
            .then_some(())
    })
    .await;
    let told = Arc::new(AtomicBool::new(false));
    let engine = Engine::start_lazy_timed(
        ClaimFirst {
            socket: server.socket(),
            told: told.clone(),
        },
        EngineTimings {
            active_for: Duration::from_secs(1),
        },
    );
    let looking = engine.look();
    let pane = eventually("alpha listed and idle", || {
        let session = engine.sessions().into_iter().next()?;
        let pane = session.panes.first()?.id;
        (!session.activity.active && session.activity.last_output.is_some()).then_some(pane)
    })
    .await;
    let idle = engine.sessions()[0].activity.last_output;
    // A view starts the follower; the claim comes at once.
    let _view = engine.subscribe(pane).expect("a listed pane");
    engine.claim(pane, 1, 204, 51).await.unwrap();
    eventually("the layout change told", || {
        told.load(Ordering::SeqCst).then_some(())
    })
    .await;
    assert_eq!(server.window_size("alpha"), "204x51");
    server.run(&["send-keys", "-t", "alpha", "go", "Enter"]);
    eventually("the redraw read at the new size", || {
        let snapshot = engine.snapshot();
        let seeded = snapshot.sessions.first()?.panes.first()?.clone();
        let lines: Vec<&str> = seeded.text.lines().map(str::trim_end).collect();
        (seeded.synced
            && (seeded.cols, seeded.rows) == (204, 51)
            && lines.get(2) == Some(&"prompt$ ready")
            && lines.get(4) == Some(&"prompt$ ready"))
        .then_some(())
    })
    .await;
    assert_eq!(
        normalise(&engine.text(pane).expect("pane seeded")),
        normalise(&capture(&server, "alpha")),
        "the held screen must match tmux's"
    );
    // The redraw has been read: what it did to the session shows now.
    let session = &engine.sessions()[0];
    assert!(!session.activity.active, "the redraw made alpha active");
    assert_eq!(
        session.activity.last_output, idle,
        "the redraw moved alpha's last output"
    );
    drop(looking);
    engine.stop().await;
}

/// Tells of a pause the engine asked for as tmux does from 3.8: after the
/// reply to the command, where 3.7 and before say it within. While armed,
/// each reply also comes behind output of the pane and then of another, so a
/// running pane's history is never certain and the engine pauses it.
#[derive(Clone)]
struct PauseAfterReply {
    socket: Socket,
    /// The pane to have written, once armed.
    wrote: Arc<Mutex<Option<u32>>>,
    /// The pauses and continues the engine asked for.
    asked: Arc<Mutex<Vec<&'static str>>>,
    /// Instead, answer in step as Ahjo's holder does, which once armed
    /// pauses the pane again before its first reply to a continue goes out.
    is_holder: bool,
}

impl PauseAfterReply {
    fn new(socket: Socket, is_holder: bool) -> PauseAfterReply {
        PauseAfterReply {
            socket,
            wrote: Arc::default(),
            asked: Arc::default(),
            is_holder,
        }
    }
}

/// `reply` with a `%pause` said within it put after it.
fn pause_after(reply: &[u8]) -> Vec<u8> {
    let (mut said, mut pauses) = (Vec::new(), Vec::new());
    for line in reply.split_inclusive(|byte| *byte == b'\n') {
        match line.starts_with(b"%pause ") {
            true => pauses.extend_from_slice(line),
            false => said.extend_from_slice(line),
        }
    }
    said.append(&mut pauses);
    said
}

impl Backend for PauseAfterReply {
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
        self.socket.command(args)
    }
    fn size<'a>(&'a self, session: &'a str, cols: u16, rows: u16) -> Reply<'a, ()> {
        self.socket.size(session, cols, rows)
    }
    fn stream<'a>(&'a self, args: &'a [&'a str]) -> Reply<'a, Stream> {
        self.socket.stream(args)
    }
    fn replies_in_step(&self) -> bool {
        self.is_holder
    }
    fn attach<'a>(&'a self, session: &'a str) -> Attaching<'a> {
        Box::pin(async move {
            let ControlClient {
                mut reader,
                mut writer,
                watcher,
                parser,
            } = self.socket.attach(session).await?;
            let (app_read, mut proxy_write) = tokio::io::duplex(64 * 1024);
            let (proxy_read, app_write) = tokio::io::duplex(64 * 1024);
            let asked = self.asked.clone();
            // The commands sent, in order, for their replies to be told by.
            let sent: Arc<Mutex<VecDeque<String>>> = Arc::default();
            let commands = sent.clone();
            tokio::spawn(async move {
                let mut input = BufReader::new(proxy_read);
                let mut line = String::new();
                while input.read_line(&mut line).await.unwrap() > 0 {
                    for what in ["pause", "continue"] {
                        if line.contains(&format!(":{what}'")) {
                            asked.lock().unwrap().push(what);
                        }
                    }
                    commands.lock().unwrap().push_back(line.clone());
                    if writer.write_all(line.as_bytes()).await.is_err()
                        || writer.flush().await.is_err()
                    {
                        break;
                    }
                    line.clear();
                }
                let _ = writer.shutdown().await;
            });
            let wrote = self.wrote.clone();
            let is_holder = self.is_holder;
            tokio::spawn(async move {
                let mut parser = Parser::new();
                let (mut line, mut block) = (Vec::new(), Vec::new());
                while matches!(reader.read_until(b'\n', &mut line).await, Ok(read) if read > 0) {
                    block.extend_from_slice(&line);
                    let event = parser.line(line.strip_suffix(b"\n").unwrap_or(&line));
                    line.clear();
                    let Some(event) = event else { continue };
                    let mut raw = std::mem::take(&mut block);
                    if is_holder {
                        if matches!(event, Event::Reply { from_us: true, .. })
                            && let command = sent.lock().unwrap().pop_front().unwrap_or_default()
                            && command.contains(":continue'")
                            && let Some(pane) = wrote.lock().unwrap().take()
                        {
                            raw.splice(..0, format!("%pause %{pane}\n").into_bytes());
                        }
                    } else if matches!(event, Event::Reply { .. }) {
                        raw = pause_after(&raw);
                        if let Some(pane) = *wrote.lock().unwrap() {
                            let other = pane + 1;
                            let mut late = format!("%output %{pane} \n%output %{other} \n");
                            late.push_str(std::str::from_utf8(&raw).unwrap());
                            raw = late.into_bytes();
                        }
                    }
                    if proxy_write.write_all(&raw).await.is_err()
                        || proxy_write.flush().await.is_err()
                    {
                        break;
                    }
                }
            });
            Ok(ControlClient {
                reader: Box::pin(BufReader::new(app_read)),
                writer: Box::pin(app_write),
                watcher,
                parser,
            })
        })
    }
}

/// `alpha`'s one pane, once its prompt is on the engine's screen.
async fn seeded(engine: &Engine) -> u32 {
    eventually("alpha's screen", || {
        let snapshot = engine.snapshot();
        let pane = snapshot.sessions.first()?.panes.first()?.clone();
        (pane.synced && pane.text.contains('$')).then_some(pane.id)
    })
    .await
}

/// What the pane writes now still reaches the engine.
async fn still_flows(server: &Server, engine: &Engine, pane: u32) {
    server.run(&[
        "send-keys",
        "-t",
        "alpha",
        "echo still-$((40 + 2))",
        "Enter",
    ]);
    eventually("output after the pause", || {
        engine.text(pane)?.contains("still-42").then_some(())
    })
    .await;
}

/// tmux 3.8 tells of a pause after the reply to the command that asked for
/// it. Taken for a pause of tmux's own, it started the pane over while its
/// history was read, again and again (ahjo-oee8).
#[tokio::test(flavor = "multi_thread")]
async fn a_pause_told_after_its_reply_is_answered_once() {
    let Some(server) = Server::start_in("ahjo-pause-order") else {
        return;
    };
    server.new_session("alpha", 80, 24);
    let backend = PauseAfterReply::new(server.socket(), false);
    let (wrote, asked) = (backend.wrote.clone(), backend.asked.clone());
    let engine = Engine::start(backend);
    let pane = seeded(&engine).await;
    let mut viewer = engine.subscribe(pane).unwrap();
    asked.lock().unwrap().clear();
    *wrote.lock().unwrap() = Some(pane);
    // The second's replies come after all the first led to.
    for read in 1..=2 {
        engine.history(pane).await.unwrap();
        let text = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let PaneUpdate::History(text) = viewer.updates.recv().await.unwrap() {
                    break text;
                }
            }
        });
        let text = text.await.expect("the pane's history").expect("read");
        assert!(text.contains('$'), "{text}");
        assert_eq!(
            *asked.lock().unwrap(),
            ["pause", "continue"].repeat(read),
            "each pause is continued once"
        );
    }
    *wrote.lock().unwrap() = None;
    still_flows(&server, &engine, pane).await;
    engine.stop().await;
}

/// A backend that answers in step can pause a pane again after it continued
/// it and before that reply goes out. That pause is another, and unanswered
/// it would keep the pane still for good.
#[tokio::test(flavor = "multi_thread")]
async fn a_pause_of_an_in_step_backend_before_its_reply_is_continued_too() {
    let Some(server) = Server::start_in("ahjo-pause-in-step") else {
        return;
    };
    server.new_session("alpha", 80, 24);
    let backend = PauseAfterReply::new(server.socket(), true);
    let (wrote, asked) = (backend.wrote.clone(), backend.asked.clone());
    let engine = Engine::start(backend);
    let pane = seeded(&engine).await;
    let _viewer = engine.subscribe(pane).unwrap();
    *wrote.lock().unwrap() = Some(pane);
    let client = server.run(&["list-clients", "-F", "#{client_name}"]);
    let pause = format!("%{pane}:pause");
    server.run(&["refresh-client", "-t", client.trim(), "-A", &pause]);
    eventually("both pauses continued", || {
        (*asked.lock().unwrap() == ["continue", "continue"]).then_some(())
    })
    .await;
    still_flows(&server, &engine, pane).await;
    engine.stop().await;
}
