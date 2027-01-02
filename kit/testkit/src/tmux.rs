//! A real tmux server on a scratch socket, for tests: only ever the test's
//! own, stopped by its own process id.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use ahjo_term::backend::tmux::{Socket, program};

use crate::fresh_dir;
use crate::warden::Warden;
use ahjo_term::engine::{Engine, Snapshot};

/// The start of the name of every private directory `Server::start` makes.
pub const SERVER_DIR: &str = "ahjo-tmux";

/// A tmux server on a socket in a private directory this test created, so
/// the test can only ever reach its own server. Runs `AHJO_TMUX` (default
/// `tmux`). When the test ends its server is stopped by its process id and,
/// once that process has exited, the directory is removed. A server that
/// cannot be confirmed stopped fails the test and keeps its directory.
///
/// A test process killed outright (nextest's timeout) drops nothing, and
/// tmux runs its server apart from the test, so a warden stops it then:
/// once the test is gone it ends the server and removes its directory
/// (ahjo-w2rs).
/// Left running, the server would hold the build's heavy reservation.
pub struct Server {
    /// Unique to this server; tests name their own scratch files after it.
    pub name: String,
    dir: PathBuf,
    warden: Warden,
}

impl Server {
    /// Starts a server with no config file. `None` means tmux isn't installed
    /// and the test should skip.
    pub fn start() -> Option<Server> {
        Server::start_in(SERVER_DIR)
    }

    /// Like `start`, in a private directory whose name begins with `label`,
    /// which may hold any words: a test can put tmux's diagnostics in its path.
    pub fn start_in(label: &str) -> Option<Server> {
        if Command::new(program()).arg("-V").output().is_err() {
            assert!(
                std::env::var_os("AHJO_REQUIRE_TMUX").is_none(),
                "tmux is required but not installed"
            );
            eprintln!("skipping: tmux is not installed");
            return None;
        }
        let dir = fresh_dir(label);
        // Shells in this server find these before any real harness, so a
        // test that types a bare `claude` or `codex` fails loudly instead of
        // starting the user's agent (#215). Tests run fakes by path.
        let stubs = dir.join("no-harness");
        std::fs::create_dir(&stubs).unwrap();
        for harness in HARNESSES {
            write_script(
                &stubs.join(harness),
                "#!/bin/sh\necho \"ahjo test: $0 is a stub; run a fake harness by its path\" >&2\nexit 97\n",
            );
        }
        // A launch needs the shell's bracketed-paste signal. Readline
        // takes this file even when bash skips its profile and rc files.
        std::fs::write(dir.join("inputrc"), "set enable-bracketed-paste on\n").unwrap();
        std::fs::create_dir(dir.join(HOME)).unwrap();
        write_script(&dir.join(SHELL), PLAIN_SHELL);
        // A node or engine this test starts may start the server itself,
        // with the process's environment: that home is a test's own too.
        let own = std::env::var_os("HOME").is_some_and(|home| {
            let home = Path::new(&home);
            home.starts_with(std::env::temp_dir()) && home.is_dir()
        });
        if !own {
            crate::home(&dir.join("process-home"));
        }
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        let warden = warden(&dir);
        Some(Server { name, dir, warden })
    }

    /// The private directory holding this server's socket. Removed, with
    /// everything in it, once the server has stopped.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The socket the server listens on.
    pub fn socket_path(&self) -> PathBuf {
        self.dir.join("tmux")
    }

    pub fn socket(&self) -> Socket {
        Socket::Path(self.socket_path())
    }

    pub fn command(&self) -> Command {
        let mut command = Command::new(program());
        command
            .arg("-f")
            .arg("/dev/null")
            .arg("-S")
            .arg(self.socket_path())
            .env_remove("TMUX")
            // A server keeps the environment it started with for every
            // shell it runs: what one writes under `~` or the XDG folders,
            // such as its history, stays in this server's folder
            // (ahjo-4c6).
            .env("HOME", self.dir.join(HOME))
            .env_remove("HISTFILE")
            // What a POSIX shell runs as it starts.
            .env_remove("ENV")
            .env("SHELL", self.dir.join(SHELL))
            .env("PATH", stubbed_path(&self.dir.join("no-harness")));
        for (name, under) in crate::XDG {
            command.env(name, self.dir.join(HOME).join(under));
        }
        command
    }

    /// Runs a tmux command and returns its stdout. Panics on failure.
    pub fn run(&self, args: &[&str]) -> String {
        let output = self.command().args(args).output().expect("run tmux");
        assert!(
            output.status.success(),
            "tmux {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    /// A detached session running a plain shell with a fixed prompt. It
    /// returns once the prompt shows: a line typed before then is echoed
    /// ahead of the prompt, and its output lands after `$ ` on that line.
    pub fn new_session(&self, name: &str, cols: u16, rows: u16) {
        self.run(&[
            "new-session",
            "-d",
            "-s",
            name,
            "-x",
            &cols.to_string(),
            "-y",
            &rows.to_string(),
            "env PS1='$ ' sh",
        ]);
        let deadline = Instant::now() + crate::timeout(Duration::from_secs(10));
        // The shell is ready once its prompt shows: `sh` is running a
        // moment before that, and a line typed in that moment is echoed
        // ahead of the prompt, so its output lands after `$ `.
        while !self
            .run(&["capture-pane", "-p", "-t", &format!("={name}:")])
            .starts_with('$')
        {
            assert!(
                Instant::now() < deadline,
                "the shell in {name} never started"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn window_size(&self, target: &str) -> String {
        self.display(target, "#{window_width}x#{window_height}")
    }

    pub fn display(&self, target: &str, format: &str) -> String {
        self.run(&["display-message", "-p", "-t", target, format])
            .trim()
            .to_owned()
    }

    /// Everything about a session that a careless client could change.
    pub fn fingerprint(&self, session: &str) -> String {
        format!(
            "size={} window-options=[{}] session-options=[{}]",
            self.window_size(session),
            self.run(&["show-options", "-w", "-t", session]).trim(),
            self.run(&["show-options", "-t", session]).trim(),
        )
    }

    pub fn clients(&self) -> Vec<String> {
        self.run(&[
            "list-clients",
            "-F",
            "#{client_session} control=#{client_control_mode} #{client_width}x#{client_height} #{client_flags}",
        ])
        .lines()
        .map(str::to_owned)
        .collect()
    }

    /// A viewer that sizes the window, like a browser tile or an SSH client:
    /// a control client that has told tmux its size.
    pub fn viewer(&self, session: &str, cols: u16, rows: u16) -> Viewer {
        self.viewer_with(session, cols, rows, &[])
    }

    /// A viewer that only watches while another client sizes the window, like
    /// a CHROTE 2 tile that found the sizing seat taken (ADR-0017).
    pub fn observer(&self, session: &str, cols: u16, rows: u16) -> Viewer {
        self.viewer_with(session, cols, rows, &["-f", "ignore-size"])
    }

    pub fn viewer_with(&self, session: &str, cols: u16, rows: u16, flags: &[&str]) -> Viewer {
        let mut child = self
            .command()
            .args(["-C", "attach-session"])
            .args(flags)
            .args(["-t", session])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .expect("start viewer");
        writeln!(
            child.stdin.as_mut().unwrap(),
            "refresh-client -C {cols},{rows}"
        )
        .unwrap();
        Viewer { child }
    }
}

impl Server {
    /// Ends the server as `kill-server` does, returning only once its
    /// process has exited and its socket refuses connections: `kill-server`
    /// answers before the server is gone, so a command sent right after it
    /// can reach the exiting server. The next command that needs a server
    /// starts a new one on the same socket.
    pub fn kill(&self) {
        if let Err(error) = self.stop() {
            panic!("tmux server in {}: {error}", self.dir.display());
        }
    }

    /// Whether its shells had a home of a test's own, whoever started it:
    /// this server (its own folder) or a node the test started (the
    /// process's test home, [`crate::home`]). A server started with the
    /// home of the user running the tests fails the test (ahjo-4c6).
    fn homed(&self) -> Result<(), String> {
        let output = self
            .command()
            .args(["show-environment", "-g"])
            .output()
            .map_err(|e| format!("running tmux: {e}"))?;
        let environment = String::from_utf8_lossy(&output.stdout);
        let temp = std::env::temp_dir();
        for (name, value) in environment.lines().filter_map(|l| l.split_once('=')) {
            let checked = name == "HOME" || crate::XDG.iter().any(|(xdg, _)| *xdg == name);
            if checked && !Path::new(value).starts_with(&temp) {
                return Err(format!(
                    "its shells had {name}={value}, outside the test's folders: start it with Server::command or after the node that sets the test's home"
                ));
            }
        }
        Ok(())
    }

    /// Stops this test's server, if one runs, and waits until its process has
    /// exited and nothing listens on its socket. The socket is in this test's
    /// private directory, so whatever answers there is this test's; it is
    /// stopped by its process id.
    fn stop(&self) -> Result<(), String> {
        let deadline = Instant::now() + crate::timeout(Duration::from_secs(10));
        // Its clients too: once told to stop, it answers nobody.
        let clients = "#{client_pid} #{client_name} on #{client_session}: #{client_flags}";
        let ask = ["display-message", "-p", "#{pid}", ";", "list-clients", "-F"];
        let (pid, clients) = loop {
            let output = self
                .command()
                .args(ask)
                .arg(clients)
                .output()
                .map_err(|e| format!("running tmux: {e}"))?;
            let error = String::from_utf8_lossy(&output.stderr);
            if output.status.success() {
                let said = String::from_utf8_lossy(&output.stdout);
                let (pid, clients) = said.split_once('\n').unwrap_or((&said, ""));
                let pid = pid
                    .parse::<libc::pid_t>()
                    .map_err(|e| format!("its pid {pid:?}: {e}"))?;
                break (pid, clients.to_owned());
            }
            if absent(&error) {
                return Ok(());
            }
            // A server exiting with its last session: ask again.
            if !exiting(&error) || Instant::now() > deadline {
                return Err(format!("cannot reach it to stop it: {error}"));
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let homed = self.homed();
        // SAFETY: kill(2) only sends a signal; the pid is this test's server.
        if unsafe { libc::kill(pid, libc::SIGTERM) } != 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::ESRCH) {
                return Err(format!("stopping server {pid}: {error}"));
            }
        }
        // The server exits after the signal is delivered, not before kill returns.
        loop {
            // SAFETY: signal 0 only asks whether the process exists.
            if unsafe { libc::kill(pid, 0) } != 0
                && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
            {
                break;
            }
            if Instant::now() > deadline {
                return Err(format!(
                    "server {pid} still runs after SIGTERM\n{}",
                    self.kept_by(pid, &clients)
                ));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        // A process the server forked (a pane's, on its way to exec) holds a
        // copy of the listening socket until it closes its descriptors, so
        // the socket may outlive the server. A client connecting meanwhile is queued on it
        // and told the server exited unexpectedly once that pane lets go.
        loop {
            match std::os::unix::net::UnixStream::connect(self.socket_path()) {
                Err(error)
                    if matches!(
                        error.raw_os_error(),
                        Some(libc::ECONNREFUSED | libc::ENOENT)
                    ) =>
                {
                    return homed;
                }
                Err(error) => return Err(format!("reaching its socket: {error}")),
                Ok(_) if Instant::now() > deadline => {
                    return Err(format!(
                        "its socket still listens after server {pid} exited"
                    ));
                }
                Ok(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }
}

impl Server {
    /// What can keep server `pid` from exiting: it waits for its clients and
    /// its jobs. `clients` as it listed them before the signal, one a line
    /// from its process id on; then the processes there are now, by id,
    /// parent, state and command: the server, all below it, its clients', and
    /// any that names its socket, as one waiting in `wait-for` does unlisted.
    fn kept_by(&self, pid: libc::pid_t, clients: &str) -> String {
        let processes = processes();
        let mut ids = below(pid as u32, &processes);
        ids.push(pid as u32);
        ids.extend(
            (clients.lines()).filter_map(|line| line.split(' ').next()?.parse::<u32>().ok()),
        );
        let socket = self.socket_path();
        let socket = socket.to_string_lossy();
        let listed = |lines: Vec<&str>| match lines.is_empty() {
            true => "  none".to_owned(),
            false => format!("  {}", lines.join("\n  ")),
        };
        let now = processes
            .iter()
            .filter(|p| ids.contains(&p.id) || p.line.contains(&*socket))
            .map(|p| p.line.as_str())
            .collect();
        format!(
            "its clients before the signal:\n{}\nprocesses now (id, parent, state, command):\n{}",
            listed(clients.lines().collect()),
            listed(now)
        )
    }
}

struct Process {
    id: u32,
    parent: u32,
    /// Its id, parent, state and command.
    line: String,
}

/// Every process on this machine.
fn processes() -> Vec<Process> {
    let listed = Command::new("ps")
        .args(["-A", "-ww", "-o", "pid=,ppid=,stat=,args="])
        .output()
        .expect("run ps");
    String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter_map(|line| {
            let mut ids = line.split_whitespace().map(str::parse);
            Some(Process {
                id: ids.next()?.ok()?,
                parent: ids.next()?.ok()?,
                line: line.trim().to_owned(),
            })
        })
        .collect()
}

/// The ids of all `processes` below `root`.
fn below(root: u32, processes: &[Process]) -> Vec<u32> {
    let mut found = vec![root];
    let mut next = 0;
    while let Some(&parent) = found.get(next) {
        found.extend(
            processes
                .iter()
                .filter(|p| p.parent == parent)
                .map(|p| p.id),
        );
        next += 1;
    }
    found.split_off(1)
}

impl Server {
    /// Stops the server as Ctrl+Z does: it takes questions and answers none.
    /// It goes on when the warden is dropped or the test process dies, so
    /// that it can be ended.
    pub fn hang(&self) -> Warden {
        let pid = self.run(&["display-message", "-p", "#{pid}"]);
        let goes_on = Warden::new(r#"kill -CONT "$1""#, &[pid.trim().as_ref()]);
        let mut stop = Command::new("kill");
        let stopped = stop.args(["-STOP", pid.trim()]).status();
        assert!(stopped.expect("run kill").success());
        goes_on
    }
}

/// Ends the server on the socket in `dir` and removes `dir` once the test
/// is gone. It ends it by its process id, as [`Server::stop`] does: a
/// host's `tmux` may be a wrapper that refuses `kill-server` (ahjo-q7j5).
fn warden(dir: &Path) -> Warden {
    let script = r#"pid=$("$2" -S "$1/tmux" display-message -p '#{pid}') && kill "$pid"; sleep 1; rm -rf -- "$1""#;
    Warden::new(script, &[dir.as_os_str(), program().as_ref()])
}

impl Drop for Server {
    fn drop(&mut self) {
        // The test ends its server itself; the warden is for when it can't.
        self.warden.dismiss();
        let stopped = self.stop().and_then(|()| {
            std::fs::remove_dir_all(&self.dir).map_err(|e| format!("removing it: {e}"))
        });
        if let Err(error) = stopped {
            let error = format!("tmux server in {}: {error}", self.dir.display());
            // A second panic while unwinding would abort the test run.
            if std::thread::panicking() {
                eprintln!("{error}");
            } else {
                panic!("{error}");
            }
        }
    }
}

/// Whether tmux found no server at the socket: no socket file, or a stale one
/// that refuses connections. Only the words around the path are read.
fn absent(error: &str) -> bool {
    let error = error.trim();
    error.starts_with("no server running on ")
        || (error.starts_with("error connecting to ")
            && error.ends_with(" (No such file or directory)"))
}

/// Whether tmux reached a server that closed the connection as it exited.
fn exiting(error: &str) -> bool {
    error.trim().trim_start_matches('[').trim_end_matches(']') == "server exited unexpectedly"
}

/// The file name of the plain shell a test server starts sessions with.
const SHELL: &str = "shell";

/// The folder a test server's shells have as their home.
const HOME: &str = "shell-home";

/// tmux passes `-c` for a session command. A launch then starts this shell
/// again with `-l`. Both invocations use the test's startup settings.
const PLAIN_SHELL: &str = r#"#!/bin/sh
unset ENV BASH_ENV PROMPT_COMMAND
export PS1='$ ' INPUTRC="${0%/*}/inputrc" HISTFILE=/dev/null
if [ -x /bin/bash ]; then
    case "$1" in -c) exec /bin/bash --noprofile --norc "$@" ;; esac
    exec /bin/bash --noprofile --norc -i
fi
case "$1" in -c) exec /bin/sh "$@" ;; esac
exec /bin/sh -i
"#;

/// The harnesses a test must never start for real.
pub const HARNESSES: [&str; 2] = ["claude", "codex"];

/// `PATH` with `stubs` first.
pub fn stubbed_path(stubs: &Path) -> String {
    let path = std::env::var("PATH").unwrap_or_default();
    format!("{}:{path}", stubs.display())
}

/// Writes an executable script without this process ever holding it
/// open for writing. A file written here and run at once fails with
/// ETXTBSY whenever another test's `Command` forks while the write
/// handle is open: the forked child holds a copy until it execs, and
/// Linux refuses to run a file open for writing anywhere. Here the only
/// write handle is `cat`'s, in a child that has exited before the run.
/// It is written beside `path` and moved there, as a script that is being
/// started cannot be written over (ETXTBSY again).
pub fn write_script(path: &Path, text: impl AsRef<str>) {
    const WRITE: &str = r#"new="$1.$$"; cat > "$new" && chmod 755 "$new" && mv -f "$new" "$1""#;
    let mut cat = Command::new("sh")
        .args(["-c", WRITE, "sh"])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    cat.stdin
        .take()
        .unwrap()
        .write_all(text.as_ref().as_bytes())
        .unwrap();
    assert!(cat.wait().unwrap().success(), "writing {}", path.display());
}

/// Compiles the Rust program `source` to the executable `path`, for a
/// stand-in that tmux must know by its own name (`claude`), which a
/// script run by its interpreter is not on every Unix.
pub fn compile_program(path: &Path, source: &str) {
    let file = path.with_extension("rs");
    std::fs::write(&file, source).unwrap();
    let compiled = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .arg(&file)
        .arg("-o")
        .arg(path)
        .output()
        .unwrap();
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
}

/// A stand-in Claude Code with its composer: what is typed or pasted stands
/// between two rules, and Enter writes it to `claude.said`, a line a message.
/// Ctrl+C ends it. For [`compile_program`].
pub const COMPOSING_CLAUDE: &str = r#"
use std::io::{self, Read, Write};

fn main() {
    let _ = std::process::Command::new("stty").args(["raw", "-echo"]).status();
    let said = std::env::current_exe().unwrap().with_file_name("claude.said");
    let mut said = std::fs::OpenOptions::new().create(true).append(true).open(said).unwrap();
    print!("\x1b[?2004h");
    let (mut draft, mut pasting) = (String::new(), false);
    let mut bytes = [0; 4096];
    loop {
        let rule = "\u{2500}".repeat(40);
        let shown = draft.replace('\n', "\r\n  ");
        print!("\x1b[2J\x1b[H{rule}\r\n\u{276f} {shown}\r\n{rule}");
        io::stdout().flush().unwrap();
        let read = io::stdin().read(&mut bytes).unwrap();
        if read == 0 {
            return;
        }
        let typed = String::from_utf8_lossy(&bytes[..read]);
        // A pasted line break comes as Enter does.
        for c in typed.replace("\x1b[200~", "\x01").replace("\x1b[201~", "\x02").chars() {
            match c {
                '\x01' | '\x02' => pasting = c == '\x01',
                '\x03' => {
                    print!("\x1b[?2004l\x1b[2J\x1b[H");
                    io::stdout().flush().unwrap();
                    let _ = std::process::Command::new("stty").arg("sane").status();
                    return;
                }
                '\r' if pasting => draft.push('\n'),
                '\r' => writeln!(said, "{:?}", std::mem::take(&mut draft)).unwrap(),
                c => draft.push(c),
            }
        }
    }
}
"#;

pub struct Viewer {
    child: Child,
}

impl Viewer {
    pub fn resize(&mut self, cols: u16, rows: u16) {
        writeln!(
            self.child.stdin.as_mut().unwrap(),
            "refresh-client -C {cols},{rows}"
        )
        .unwrap();
    }

    /// Presses a key in this client, as a person typing in it does: tmux
    /// counts it as the client used last.
    pub fn press(&mut self, key: &str) {
        writeln!(self.child.stdin.as_mut().unwrap(), "send-keys -K {key}").unwrap();
    }

    pub fn detach(mut self) {
        drop(self.child.stdin.take());
        self.child.wait().unwrap();
    }
}

/// Waits until `session`'s window is `size` (`COLSxROWS`).
pub async fn window_becomes(server: &Server, session: &str, size: &str) {
    eventually(&format!("the window at {size}"), || {
        (server.window_size(session) == size).then_some(())
    })
    .await;
}

/// Polls `check` until it returns `Some`, or panics after ten seconds
/// ([`crate::timeout`]).
pub async fn eventually<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    eventually_async(what, async || check()).await
}

/// [`eventually`], for a check that itself waits, as a call to a node does.
pub async fn eventually_async<T>(what: &str, mut check: impl AsyncFnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + crate::timeout(Duration::from_secs(10));
    loop {
        if let Some(value) = check().await {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Waits until the active pane of `target` runs in `folder`. tmux answers for
/// a new pane before its process has gone there, and then names the folder
/// the tmux server itself runs in.
pub async fn runs_in(server: &Server, target: &str, folder: &Path) {
    let folder = folder.to_string_lossy();
    eventually(&format!("{target} to run in {folder}"), || {
        let at = server.display(target, "#{pane_current_path}");
        (at.trim() == folder).then_some(())
    })
    .await;
}

pub fn all_synced(snapshot: &Snapshot, sessions: &[&str]) -> bool {
    sessions.iter().all(|name| {
        snapshot
            .sessions
            .iter()
            .any(|s| s.name == *name && !s.panes.is_empty() && s.panes.iter().all(|p| p.synced))
    })
}

/// Trailing blanks don't matter: tmux and the emulator disagree on them.
pub fn normalise(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    let end = lines
        .iter()
        .rposition(|line| !line.is_empty())
        .map_or(0, |i| i + 1);
    lines[..end].join("\n")
}

pub fn pane_text(engine: &Engine, session: &str) -> Option<String> {
    let snapshot = engine.snapshot();
    let session = snapshot.sessions.iter().find(|s| s.name == session)?;
    let pane = session.panes.first().filter(|p| p.synced)?;
    Some(pane.text.clone())
}

/// The first pane of the session named `session` as the node's sessions
/// read it, one line per row, once its screen is read.
pub fn session_text(sessions: &dyn ahjo_term::Sessions, session: &str) -> Option<String> {
    let listed = sessions.list();
    let pane = listed.iter().find(|s| s.name == session)?.panes.first()?.id;
    let screen = sessions.screen(pane)?;
    let rows: Vec<String> = (screen.rows.iter())
        .map(|row| {
            let line: String = (row.iter())
                .map(|cell| match (cell.text.as_str(), cell.width) {
                    ("", 1) => " ",
                    (text, _) => text,
                })
                .collect();
            line.trim_end().to_owned()
        })
        .collect();
    Some(rows.join("\n"))
}

pub fn capture(server: &Server, session: &str) -> String {
    server.run(&["capture-pane", "-p", "-t", session])
}

/// The user running the tests, who owns every scratch tmux server.
pub fn whoami() -> String {
    let out = Command::new("id").arg("-un").output().unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where `a_test_killed_outright_leaves_no_server` has its stand-in
    /// say which server it started.
    const ABANDON: &str = "AHJO_TESTKIT_ABANDON";

    /// A test nextest kills on its timeout drops nothing: its group gets
    /// SIGTERM, then SIGKILL. Whoever stops a run from outside kills all
    /// its processes at once. Its server still stops, and its folder goes,
    /// so nothing holds the run's heavy reservation (ahjo-w2rs, ahjo-twd5).
    #[test]
    fn a_test_killed_outright_leaves_no_server() {
        use std::os::unix::process::CommandExt;
        if Server::start().is_none() {
            return;
        }
        let said = crate::fresh_dir("abandon").join("said");
        let mut test = Command::new(std::env::current_exe().unwrap())
            .args([
                "tmux::tests::a_server_whose_test_is_killed",
                "--exact",
                "--ignored",
                "--nocapture",
            ])
            .env(ABANDON, &said)
            .stdout(Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap();
        let deadline = Instant::now() + crate::timeout(Duration::from_secs(20));
        let (pid, dir) = loop {
            let text = std::fs::read_to_string(&said).unwrap_or_default();
            if let Some((pid, dir)) = text.strip_suffix('\n').and_then(|t| t.split_once(' ')) {
                break (pid.parse::<libc::pid_t>().unwrap(), PathBuf::from(dir));
            }
            assert!(
                Instant::now() < deadline,
                "the stand-in never started its server"
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        for pid in below(test.id(), &processes()) {
            // SAFETY: signals only what the stand-in started.
            unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
        }
        // SAFETY: signals only the stand-in's own process group.
        assert_eq!(
            unsafe { libc::killpg(test.id() as libc::pid_t, libc::SIGKILL) },
            0
        );
        test.wait().unwrap();
        loop {
            // SAFETY: signal 0 only asks whether the process exists.
            let gone = unsafe { libc::kill(pid, 0) } != 0;
            if gone && !dir.exists() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "server {pid} or its folder outlived its killed test"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        std::fs::remove_dir_all(said.parent().unwrap()).unwrap();
    }

    /// The stand-in for a killed test: run only by the test above.
    #[test]
    #[ignore = "run by a_test_killed_outright_leaves_no_server"]
    fn a_server_whose_test_is_killed() {
        let Some(said) = std::env::var_os(ABANDON) else {
            return;
        };
        let server = Server::start().unwrap();
        server.new_session("left", 80, 24);
        let pid = server.run(&["display-message", "-p", "#{pid}"]);
        let line = format!("{} {}\n", pid.trim(), server.dir().display());
        std::fs::write(PathBuf::from(&said).with_extension("part"), line).unwrap();
        std::fs::rename(PathBuf::from(&said).with_extension("part"), &said).unwrap();
        loop {
            std::thread::sleep(Duration::from_secs(60));
        }
    }

    /// ahjo-ri66: a server that did not stop said only that it still ran.
    #[test]
    fn what_keeps_a_server_is_named() {
        let Some(server) = Server::start() else {
            return;
        };
        server.run(&["new-session", "-d", "-s", "held", "exec sleep 41"]);
        let viewer = server.viewer("held", 80, 24);
        let mut waits = server
            .command()
            .args(["wait-for", "never"])
            .spawn()
            .unwrap();
        let deadline = Instant::now() + crate::timeout(Duration::from_secs(10));
        let pid = server.display("held", "#{pid}").parse().unwrap();
        loop {
            let clients = server.run(&["list-clients", "-F", "#{client_pid} its viewer"]);
            let kept = server.kept_by(pid, &clients);
            let viewed = format!("{} its viewer", viewer.child.id());
            let named = [&viewed, "attach-session", "sleep 41", "wait-for never"];
            if named.iter().all(|named| kept.contains(named)) {
                break;
            }
            assert!(Instant::now() < deadline, "{kept}");
            std::thread::sleep(Duration::from_millis(20));
        }
        viewer.detach();
        waits.kill().unwrap();
        waits.wait().unwrap();
    }

    #[tokio::test]
    async fn a_launch_uses_only_the_test_shells_startup_settings() {
        let Some(server) = Server::start() else {
            return;
        };
        let home = server.dir();
        let user_inputrc = home.join("user-inputrc");
        // Only a shell inside the server counts: the client that starts it
        // may itself be a bash script (a host's tmux wrapper) that reads
        // `BASH_ENV` before tmux runs, and `command` clears `TMUX` for it.
        let startup = r#"[ -z "$TMUX" ] || : > "$HOME/startup-read""#;
        for file in [".bash_profile", ".bashrc", ".profile", "user-env"] {
            std::fs::write(home.join(file), startup).unwrap();
        }
        std::fs::write(&user_inputrc, "set enable-bracketed-paste off\n").unwrap();
        let output = server
            .command()
            .env("HOME", home)
            .env("BASH_ENV", home.join("user-env"))
            .env("ENV", home.join("user-env"))
            .env("PROMPT_COMMAND", startup)
            .env("HISTFILE", home.join("user-history"))
            .env("INPUTRC", user_inputrc)
            .args(["new-session", "-d", "-s", "launch", "-c"])
            .arg(home)
            .arg(r#"exec "$SHELL" -l"#)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        server.run(&[
            "send-keys",
            "-t",
            "launch",
            r#"printf '%s:%s\n' "$INPUTRC" "$HISTFILE" > startup-settings"#,
            "Enter",
        ]);
        let settings = eventually("the shell's startup settings", || {
            std::fs::read_to_string(home.join("startup-settings"))
                .ok()
                .filter(|contents| !contents.is_empty())
        })
        .await;
        assert_eq!(
            settings.trim(),
            format!("{}:/dev/null", home.join("inputrc").display())
        );
        assert!(!home.join("startup-read").exists());
    }

    /// A session is handed over once its shell shows its prompt: a line
    /// typed before then is echoed ahead of the prompt, and its output then
    /// follows `$ ` on one line instead of standing on its own.
    #[test]
    fn a_new_session_is_ready_for_typing() {
        let Some(server) = Server::start() else {
            return;
        };
        for n in 0..20 {
            let name = format!("s{n}");
            server.new_session(&name, 80, 24);
            server.run(&[
                "send-keys",
                "-t",
                &name,
                &format!("echo ready-{n}"),
                "Enter",
            ]);
            let said = format!("ready-{n}");
            let deadline = Instant::now() + crate::timeout(Duration::from_secs(10));
            let screen = loop {
                let screen = capture(&server, &name);
                // Its output, on a line of its own or after a prompt.
                if screen
                    .lines()
                    .any(|l| l.ends_with(&said) && !l.contains("echo"))
                {
                    break screen;
                }
                assert!(
                    Instant::now() < deadline,
                    "{name} never answered: {screen:?}"
                );
                std::thread::sleep(Duration::from_millis(10));
            };
            assert!(
                screen.lines().any(|l| l == said),
                "{name} was handed over before its prompt: {screen:?}"
            );
        }
    }

    /// A test may run its own shell in its server, as the launch tests do
    /// with an interactive bash. Whatever that shell writes under `~` (its
    /// history first of all) lands in the server's folder, never in the
    /// home of the user running the tests (ahjo-4c6).
    #[tokio::test]
    async fn a_shell_in_a_test_server_has_the_server_s_home() {
        let Some(server) = Server::start() else {
            return;
        };
        let seen = server.dir().join("home-seen");
        server.run(&[
            "new-session",
            "-d",
            "-s",
            "own",
            &format!(
                r#"printf '%s' "$HOME" > '{}'; exec sleep 30"#,
                seen.display()
            ),
        ]);
        let home = eventually("the shell's home", || {
            std::fs::read_to_string(&seen)
                .ok()
                .filter(|contents| !contents.is_empty())
        })
        .await;
        assert_eq!(Path::new(&home), server.dir().join(HOME));
    }
}
