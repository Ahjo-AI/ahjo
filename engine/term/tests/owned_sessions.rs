#![cfg(unix)]
use ahjo_term::backend::Backend;
use ahjo_term::{Engine, SessionSpec};
use ahjo_testkit::tmux::{Server, capture, eventually};

fn spec(name: &str) -> SessionSpec {
    SessionSpec {
        name: name.to_owned(),
        cwd: std::env::temp_dir(),
        env: [("AHJO_OWNED_TEST".into(), "yes".into())].into(),
        command: vec![
            "sh".into(),
            "-c".into(),
            "printf '\\033[2mghost\\033[22mtyped %s' \"$AHJO_OWNED_TEST\"; exec sleep 120".into(),
        ],
        cols: 160,
        rows: 48,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn owned_screen_pin_and_generation() {
    let Some(server) = Server::start() else {
        return;
    };
    let engine = Engine::start(server.socket());
    let owned = engine.create_session(spec("owned")).await.unwrap();
    engine.verify_session(&owned).await.unwrap();
    assert_eq!(
        engine.find_session("owned").await.unwrap(),
        Some(owned.clone())
    );
    assert_eq!(engine.find_session("own").await.unwrap(), None);
    // What it created is a seat; a session that only has a name is not,
    // nor one renamed to a seat's name.
    assert_eq!(
        engine.find_seat("owned").await.unwrap(),
        Some(owned.clone())
    );
    server.new_session("theirs", 80, 24);
    assert!(engine.find_session("theirs").await.unwrap().is_some());
    assert_eq!(engine.find_seat("theirs").await.unwrap(), None);
    server.run(&["rename-session", "-t", "owned", "moved"]);
    assert_eq!(engine.find_seat("moved").await.unwrap(), None);
    server.run(&["rename-session", "-t", "theirs", "owned"]);
    assert_eq!(engine.find_seat("owned").await.unwrap(), None);
    server.run(&["rename-session", "-t", "owned", "theirs"]);
    server.run(&["rename-session", "-t", "moved", "owned"]);
    let screen = eventually("styled screen", || {
        let screen = engine.read_screen(owned.pane_id)?;
        (screen.rows[0][0].text == "g"
            && screen.rows[0][5].text == "t"
            && screen.rows[0][11].text == "y")
            .then_some(screen)
    })
    .await;
    assert!(screen.rows[0][0].dim);
    assert!(!screen.rows[0][5].dim);
    let cursor = server.display(&owned.session_id, "#{cursor_x} #{cursor_y}");
    assert_eq!(
        cursor,
        format!("{} {}", screen.cursor.column, screen.cursor.row)
    );
    assert_eq!(server.window_size(&owned.session_id), "160x48");
    let error = engine.claim(owned.pane_id, 1, 90, 25).await.unwrap_err();
    assert!(error.to_string().contains("pinned"), "{error:#}");
    assert_eq!(server.window_size(&owned.session_id), "160x48");
    assert!(
        engine
            .sessions()
            .iter()
            .all(|session| session.seat.is_none())
    );
    engine.kill_session(&owned).await.unwrap();
    assert_eq!(engine.find_session("owned").await.unwrap(), None);
    engine.stop().await;
}

/// A relay seat looks for its session before creating one; on a node
/// whose tmux server has not started yet, or exited with its last session,
/// there is none to find.
#[tokio::test(flavor = "multi_thread")]
async fn finds_no_session_when_no_server_runs() {
    let Some(server) = Server::start() else {
        return;
    };
    let engine = Engine::start(server.socket());
    assert_eq!(engine.find_session("owned").await.unwrap(), None);
    // tmux leaves its socket file behind when the server exits.
    server.new_session("bootstrap", 80, 24);
    server.kill();
    assert_eq!(engine.find_session("owned").await.unwrap(), None);
    engine.stop().await;
}

/// A server the node cannot reach may hold the session, so creating another
/// would duplicate it: only an absent server means no session.
#[tokio::test(flavor = "multi_thread")]
async fn an_unreachable_server_is_an_error_not_no_session() {
    use std::os::unix::fs::PermissionsExt;
    // The path holds tmux's words for a missing session; they are not the reason.
    let Some(server) = Server::start_in("can't find session: owned") else {
        return;
    };
    server.new_session("owned", 80, 24);
    let dir = server.socket().path().parent().unwrap().to_owned();
    let engine = Engine::start(server.socket());
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).unwrap();
    let found = engine.find_session("owned").await;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let error = found.unwrap_err();
    assert!(error.to_string().contains("Permission denied"), "{error:#}");
    engine.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn refuses_to_kill_a_replacement_server() {
    let Some(server) = Server::start() else {
        return;
    };
    let engine = Engine::start(server.socket());
    let old = engine.create_session(spec("old")).await.unwrap();
    server.kill();
    server.new_session("replacement", 80, 24);
    assert_eq!(
        old.session_id,
        server.display("replacement", "#{session_id}")
    );
    let error = engine.kill_session(&old).await.unwrap_err();
    assert!(error.to_string().contains("generation"), "{error:#}");
    assert!(engine.verify_session(&old).await.is_err());
    assert_eq!(
        server.display("replacement", "#{session_name}"),
        "replacement"
    );
    engine.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn seeded_cursor_visibility_matches_tmux() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("hidden", 80, 24);
    server.run(&["send-keys", "-t", "hidden", "printf '\\033[?25l'", "Enter"]);
    eventually("tmux hides its cursor", || {
        (server.display("hidden", "#{cursor_flag}") == "0").then_some(())
    })
    .await;
    let pane: u32 = server
        .display("hidden", "#{pane_id}")
        .trim_start_matches('%')
        .parse()
        .unwrap();
    let engine = Engine::start(server.socket());
    let screen = eventually("hidden cursor seeded", || engine.read_screen(pane)).await;
    assert!(!screen.cursor.visible);
    server.run(&["send-keys", "-t", "hidden", "printf '\\033[?25h'", "Enter"]);
    eventually("cursor shown", || {
        engine.read_screen(pane)?.cursor.visible.then_some(())
    })
    .await;
    engine.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn output_keeps_active_style_after_attach_and_resize_reseed() {
    use ahjo_term::engine::PaneUpdate;
    use std::time::Duration;

    let Some(server) = Server::start() else {
        return;
    };
    server.run(&[
        "new-session",
        "-d",
        "-s",
        "styled",
        "-x",
        "80",
        "-y",
        "24",
        "stty -echo; printf '\\033[2mBEFORE'; read x; printf AFTER; read x; printf THIRD; sleep 60",
    ]);
    eventually("first styled text in tmux", || {
        capture(&server, "styled").contains("BEFORE").then_some(())
    })
    .await;
    let pane: u32 = server
        .display("styled", "#{pane_id}")
        .trim_start_matches('%')
        .parse()
        .unwrap();
    let engine = Engine::start(server.socket());
    eventually("styled screen seeded", || {
        engine
            .read_screen(pane)
            .filter(|s| s.rows[0][0].text == "B")
    })
    .await;
    let mut stream = engine.subscribe(pane).unwrap();
    let Some(PaneUpdate::Screen { cols, rows, bytes }) = stream.screen.take() else {
        panic!("seeded screen")
    };
    let mut viewer = vt100::Parser::new(rows.try_into().unwrap(), cols.try_into().unwrap(), 0);
    viewer.process(&bytes);
    assert!(viewer.screen().dim(), "viewer seed lost active dim style");
    engine.send_input(pane, b"\r".to_vec()).await.unwrap();
    let screen = eventually("output after attach", || {
        engine
            .read_screen(pane)
            .filter(|s| s.rows[0][6].text == "A")
    })
    .await;
    assert!(
        screen.rows[0][6].dim,
        "output after attachment lost dim style"
    );
    server.run(&["set-option", "-w", "-t", "styled", "window-size", "manual"]);
    server.run(&["resize-window", "-t", "styled", "-x", "100", "-y", "30"]);
    let (cols, rows, bytes) = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let PaneUpdate::Screen {
                cols: 100,
                rows: 30,
                bytes,
            } = stream.updates.recv().await.unwrap()
            {
                break (100, 30, bytes);
            }
        }
    })
    .await
    .expect("resize reseed");
    let mut viewer = vt100::Parser::new(rows.try_into().unwrap(), cols.try_into().unwrap(), 0);
    viewer.process(&bytes);
    assert!(viewer.screen().dim(), "viewer reseed lost active dim style");
    engine.send_input(pane, b"\r".to_vec()).await.unwrap();
    let screen = eventually("output after resize reseed", || {
        engine
            .read_screen(pane)
            .filter(|s| s.rows[0][11].text == "T")
    })
    .await;
    assert!(
        screen.rows[0][11].dim,
        "output after reseeding lost dim style"
    );
    engine.stop().await;
}

/// A shell that hangs up its background jobs when it is hung up. `sh` need
/// not: dash leaves them running.
const BASH: [&str; 4] = ["bash", "--noprofile", "--norc", "-i"];

/// Starts a job in the background of `session`'s shell and answers its pid.
async fn background_job(server: &Server, session: &str) -> String {
    let file = server.dir().join(format!("{session}.pid"));
    let line = format!("sleep 100 & echo $! > {}", file.display());
    server.run(&["send-keys", "-t", &format!("={session}:"), &line, "Enter"]);
    eventually(&format!("the background job in {session}"), || {
        let pid = std::fs::read_to_string(&file).ok()?;
        (!pid.trim().is_empty()).then(|| pid.trim().to_owned())
    })
    .await
}

fn bash_session(server: &Server, name: &str) {
    server.run(&["new-session", "-d", "-s", name, &BASH.join(" ")]);
}

fn runs(pid: &str) -> bool {
    let kill = std::process::Command::new("kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status();
    kill.unwrap().success()
}

/// Holds every `kill-session` on the server until its file exists. Dropped,
/// it lets go, so a failed test's server can end.
struct Held(std::path::PathBuf);

impl Held {
    fn new(server: &Server) -> Held {
        let release = server.dir().join("release");
        let hold = format!(
            "kill-session=run-shell 'until [ -e {} ]; do sleep 0.05; done' ; kill-session",
            release.display()
        );
        server.run(&["set-option", "-s", "command-alias[100]", &hold]);
        Held(release)
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let _ = std::fs::write(&self.0, "");
    }
}

/// The kernel wakes a shell whose terminal closes before it hangs it up,
/// and one that exits in between leaves its background jobs running
/// (ahjo-1vye). Here the terminal is held open until the job is gone, so
/// only a hangup sent before the session is killed can end it.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_ends_with_its_shells_background_jobs() {
    let Some(server) = Server::start() else {
        return;
    };
    bash_session(&server, "keep");
    let kept = background_job(&server, "keep").await;
    // The session outlives its shell, so that `kill-session` has one to end.
    server.run(&["set-option", "-g", "remain-on-exit", "on"]);
    let engine = Engine::start(server.socket());
    let shell = SessionSpec {
        command: BASH.map(Into::into).into(),
        ..spec("owned")
    };
    let owned = engine.create_session(shell).await.unwrap();
    bash_session(&server, "theirs");
    let theirs = server.display("=theirs:", "#{session_id}");
    let socket = server.socket();
    for name in ["owned", "theirs"] {
        let _ = std::fs::remove_file(server.dir().join("release"));
        let held = Held::new(&server);
        let job = background_job(&server, name).await;
        let ending = async {
            match name {
                "owned" => engine.kill_session(&owned).await,
                _ => socket.end_session(&theirs, None).await,
            }
        };
        let released = async {
            let what = format!("the job in {name} to end before its terminal closes");
            eventually(&what, || (!runs(&job)).then_some(())).await;
            drop(held);
        };
        let (ended, ()) = tokio::join!(ending, released);
        ended.unwrap();
        let left = server.run(&["list-sessions", "-F", "#{session_name}"]);
        assert!(!left.lines().any(|left| left == name), "{left}");
    }
    assert!(runs(&kept), "another session's job is left alone");
    engine.stop().await;
}

/// bash leaves its background jobs running when its terminal closes while it
/// deals with a hangup (ahjo-1vye), so the terminal waits for the shell. This
/// one takes its time, and then finds its terminal still there. A program
/// that ignores the hangup does not keep its session.
#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_stays_open_until_its_shell_has_dealt_with_the_hangup() {
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("keep", 80, 24);
    let engine = Engine::start(server.socket());
    let (ready, size) = (server.dir().join("ready"), server.dir().join("size"));
    let slow = format!(
        "trap 'sleep 0.5; stty size > {}; exit' HUP; : > {}; while :; do sleep 0.05; done",
        size.display(),
        ready.display()
    );
    // It outlives its session, so it ends by itself soon after.
    let deaf = format!("trap '' HUP; : > {}; exec sleep 10", ready.display());
    for (name, script) in [("slow", slow), ("deaf", deaf)] {
        let _ = std::fs::remove_file(&ready);
        let shell = SessionSpec {
            command: vec!["sh".into(), "-c".into(), script],
            ..spec(name)
        };
        let owned = engine.create_session(shell).await.unwrap();
        eventually("the shell to be ready", || ready.exists().then_some(())).await;
        engine.kill_session(&owned).await.unwrap();
        assert_eq!(engine.find_session(name).await.unwrap(), None);
    }
    let seen = std::fs::read_to_string(&size).unwrap();
    assert_eq!(seen.trim(), "48 160", "its terminal was open");
    engine.stop().await;
}

/// The windows of a session that ends close together, though their shells
/// exit one by one: before 3.8 tmux may crash when they do not, with every
/// session on it (ahjo-w1e9). `kill-session` is held until the shells have
/// gone, and finds every window still there.
#[tokio::test(flavor = "multi_thread")]
async fn a_sessions_windows_stay_until_they_all_close() {
    let Some(server) = Server::start() else {
        return;
    };
    let engine = Engine::start(server.socket());
    bash_session(&server, "keep");
    let shell = SessionSpec {
        command: BASH.map(Into::into).into(),
        ..spec("owned")
    };
    let owned = engine.create_session(shell).await.unwrap();
    bash_session(&server, "theirs");
    let theirs = server.display("=theirs:", "#{session_id}");
    let socket = server.socket();
    for name in ["owned", "theirs"] {
        let _ = std::fs::remove_file(server.dir().join("release"));
        let target = format!("={name}:");
        let bash = BASH.join(" ");
        server.run(&["new-window", "-d", "-t", &target, &bash]);
        server.run(&["split-window", "-d", "-t", &target, &bash]);
        eventually("the engine to follow the session", || {
            (server.display(&target, "#{session_attached}") != "0").then_some(())
        })
        .await;
        let pids = server.run(&["list-panes", "-s", "-t", &target, "-F", "#{pane_pid}"]);
        assert_eq!(pids.lines().count(), 3);
        let held = Held::new(&server);
        let ending = async {
            match name {
                "owned" => engine.kill_session(&owned).await,
                _ => socket.end_session(&theirs, None).await,
            }
        };
        let released = async {
            eventually("the shells to exit", || {
                (!pids.lines().any(runs)).then_some(())
            })
            .await;
            // What closes a window comes to tmux a moment after its shell.
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            let left = server.run(&["list-panes", "-a", "-F", "#{session_name}"]);
            drop(held);
            left
        };
        tokio::pin!(ending);
        let left = tokio::select! {
            left = released => left,
            ended = &mut ending => panic!("{name} ended while it was held: {ended:?}"),
        };
        assert_eq!(left.lines().filter(|l| *l == name).count(), 3, "{left}");
        ending.await.unwrap();
        let left = server.run(&["list-sessions", "-F", "#{session_name}"]);
        assert!(!left.lines().any(|left| left == name), "{left}");
    }
    engine.stop().await;
}

/// A session whose ending fails on the way is left as it was: its windows
/// close again when what runs in them exits. One nobody waits for any more
/// still ends.
#[tokio::test(flavor = "multi_thread")]
async fn an_ending_is_finished_or_taken_back() {
    let Some(server) = Server::start() else {
        return;
    };
    let engine = Engine::start(server.socket());
    bash_session(&server, "keep");
    let ready = server.dir().join("ready");
    let deaf = format!("trap '' HUP; : > {}; exec sleep 20", ready.display());
    let shell = SessionSpec {
        command: vec!["sh".into(), "-c".into(), deaf],
        ..spec("owned")
    };
    let owned = engine.create_session(shell).await.unwrap();
    eventually("the shell to be ready", || ready.exists().then_some(())).await;
    let socket = server.socket();

    let refuse = "kill-session=has-session -t =none ; display-message";
    server.run(&["set-option", "-s", "command-alias[100]", refuse]);
    let keeps = || {
        let args = ["show-options", "-p", "-t", "=owned:", "remain-on-exit"];
        server.run(&args).trim().to_owned()
    };
    assert!(engine.kill_session(&owned).await.is_err());
    assert_eq!(keeps(), "");
    assert!(socket.end_session(&owned.session_id, None).await.is_err());
    assert_eq!(keeps(), "");
    server.run(&["set-option", "-s", "-u", "command-alias[100]"]);

    let ending = socket.end_session(&owned.session_id, None);
    let waited = tokio::time::timeout(std::time::Duration::from_millis(300), ending).await;
    assert!(waited.is_err(), "it is still waiting for the shell");
    eventually("the session to end", || {
        let left = server.run(&["list-sessions", "-F", "#{session_name}"]);
        (!left.lines().any(|name| name == "owned")).then_some(())
    })
    .await;
    engine.stop().await;
}

/// Ending a session closes no window that is in another session too, and
/// ending the server's last session is no failure.
#[tokio::test(flavor = "multi_thread")]
async fn a_window_shared_with_another_session_outlives_the_one_that_ends() {
    let Some(server) = Server::start() else {
        return;
    };
    let socket = server.socket();
    bash_session(&server, "ends");
    bash_session(&server, "other");
    let job = background_job(&server, "ends").await;
    server.run(&["link-window", "-d", "-s", "=ends:0", "-t", "=other:5"]);
    let id = |name: &str| server.display(&format!("={name}:"), "#{session_id}");
    let (ends, other) = (id("ends"), id("other"));
    socket.end_session(&ends, None).await.unwrap();
    // The shell answers, so no hangup is on its way to it.
    server.run(&["send-keys", "-t", "=other:5", "echo $((40 + 2))", "Enter"]);
    eventually("the shared window's shell to answer", || {
        let screen = server.run(&["capture-pane", "-p", "-t", "=other:5"]);
        screen.lines().any(|line| line == "42").then_some(())
    })
    .await;
    assert!(runs(&job));
    let keeps = ["show-options", "-p", "-t", "=other:5", "remain-on-exit"];
    assert_eq!(server.run(&keeps).trim(), "", "it closes with its shell");
    socket.end_session(&other, None).await.unwrap();
    eventually("the shared window's job ends with its last session", || {
        (!runs(&job)).then_some(())
    })
    .await;
}

/// tmux gives a command whose session is gone an attached client's session
/// instead, which must not be hung up in its place.
#[tokio::test(flavor = "multi_thread")]
async fn ending_a_session_that_is_gone_leaves_the_others_alone() {
    let Some(server) = Server::start() else {
        return;
    };
    let engine = Engine::start(server.socket());
    let gone = engine.create_session(spec("gone")).await.unwrap();
    bash_session(&server, "keep");
    let job = background_job(&server, "keep").await;
    engine.kill_session(&gone).await.unwrap();
    eventually("the engine to attach to the session that is left", || {
        (server.display("=keep:", "#{session_attached}") != "0").then_some(())
    })
    .await;
    let socket = server.socket();
    assert!(engine.kill_session(&gone).await.is_err());
    assert!(socket.end_session(&gone.session_id, None).await.is_err());
    server.run(&["send-keys", "-t", "=keep:", "echo $((40 + 2))", "Enter"]);
    eventually("the shell that is left to answer", || {
        let screen = server.run(&["capture-pane", "-p", "-t", "=keep:"]);
        screen.lines().any(|line| line == "42").then_some(())
    })
    .await;
    assert!(runs(&job));
    engine.stop().await;
}

/// ahjo-jce6: a tmux started again gives the ids out from the start, so an
/// ending asked before the restart and run after it names another session.
#[tokio::test(flavor = "multi_thread")]
async fn an_ending_asked_before_a_restart_ends_no_session_from_after_it() {
    let Some(server) = Server::start() else {
        return;
    };
    let socket = server.socket();
    let listed = |name: &str| {
        let listed = server.display(&format!("={name}:"), "#{session_id} #{session_created}");
        let (id, created) = listed.trim().split_once(' ').unwrap();
        (id.to_owned(), created.parse::<i64>().unwrap())
    };
    bash_session(&server, "before");
    let (id, before) = listed("before");
    server.kill();
    // tmux tells the time by the second.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    bash_session(&server, "after");
    let (again, after) = listed("after");
    assert_eq!(id, again, "the same id, for another session");
    let job = background_job(&server, "after").await;

    let refused = socket.end_session(&id, Some(before)).await.unwrap_err();
    assert!(refused.to_string().contains("is gone"), "{refused:#}");
    assert!(runs(&job), "what runs in it was ended");
    let keeps = ["show-options", "-p", "-t", "=after:", "remain-on-exit"];
    assert_eq!(server.run(&keeps).trim(), "");

    socket.end_session(&id, Some(after)).await.unwrap();
    eventually("the job to end with its session", || {
        (!runs(&job)).then_some(())
    })
    .await;
}

/// ahjo-ri66: a follower that ended by an error or was aborted dropped its
/// client. tmux had a line for it that nobody would read, so it kept the
/// client, and the server did not exit.
#[tokio::test(flavor = "multi_thread")]
async fn a_client_dropped_before_its_answer_leaves_tmux() {
    use tokio::io::AsyncWriteExt;
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 80, 24);
    let mut client = server.socket().attach("alpha").await.unwrap();
    eventually("the client", || (server.clients().len() == 1).then_some(())).await;
    client.writer.write_all(b"list-keys\n").await.unwrap();
    client.writer.flush().await.unwrap();
    drop(client);
    eventually("the client to leave", || {
        server.clients().is_empty().then_some(())
    })
    .await;
}

/// ahjo-ri66: with nobody else on the session, the client tmux kept also
/// stopped the program whose output it had been getting, at its next long
/// output.
#[tokio::test(flavor = "multi_thread")]
async fn a_program_writes_on_after_its_only_client_was_dropped() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let Some(server) = Server::start() else {
        return;
    };
    server.new_session("alpha", 80, 24);
    let go = server.socket_path().with_file_name("go");
    let writes = format!(
        "until [ -e '{}' ]; do echo waiting; sleep 0.05; done; \
         yes 0123456789 | head -c 1000000; echo all written; exec sleep 120",
        go.display()
    );
    server.run(&["respawn-pane", "-k", "-t", "alpha", &writes]);
    let mut client = server.socket().attach("alpha").await.unwrap();
    let mut line = Vec::new();
    while !line.starts_with(b"%output") && !line.starts_with(b"%extended-output") {
        line.clear();
        let read = client.reader.read_until(b'\n', &mut line).await.unwrap();
        assert_ne!(read, 0, "tmux let the client go");
    }
    client.writer.write_all(b"list-keys\n").await.unwrap();
    client.writer.flush().await.unwrap();
    drop(client);
    std::fs::write(&go, "").unwrap();
    eventually("the program to write it all", || {
        capture(&server, "alpha")
            .contains("all written")
            .then_some(())
    })
    .await;
}

/// Who owns a seat waits for a server that stalls, past the limit others
/// have: to it "did not answer" would be an end, while the seat works on.
#[tokio::test(flavor = "multi_thread")]
async fn a_seats_owner_waits_for_a_server_that_does_not_answer() {
    let Some(server) = Server::start() else {
        return;
    };
    let engine = Engine::start(server.socket());
    let owned = engine.create_session(spec("owned")).await.unwrap();
    let hangs = server.hang();
    let asked = async {
        tokio::join!(
            engine.verify_session(&owned),
            engine.find_session("owned"),
            async {
                // Once it is known to be silent, too.
                engine.fresh().await;
                engine.find_seat("owned").await
            }
        )
    };
    let goes_on = async {
        tokio::time::sleep(std::time::Duration::from_secs(6)).await;
        assert!(engine.unlisted().is_some_and(|it| it.is_silent));
        drop(hangs);
    };
    let ((verified, found, seat), ()) = tokio::join!(asked, goes_on);
    verified.unwrap();
    assert_eq!(found.unwrap(), Some(owned.clone()));
    assert_eq!(seat.unwrap(), Some(owned));
    engine.stop().await;
}
