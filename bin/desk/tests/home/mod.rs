//! A fresh folder with one desk server's file in it, as a test's home.
#![allow(dead_code, reason = "each test file uses its own part of it")]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use ahjo_core::{Error, TypedCommand};
use ahjo_node_kit::product::{DESK, Instance};

/// How long a step may take on a busy machine.
pub const PATIENCE: Duration = Duration::from_secs(60);

/// A home of the test's own with one desk server's file in it.
pub struct Home {
    pub dir: tempfile::TempDir,
}

/// What a command printed, its error output and its exit code.
pub type Ran = (String, String, i32);

impl Home {
    pub fn new(file: &str) -> Home {
        Home::with(&format!(
            "[server]\ndata = \"data\"\nlisten = \"127.0.0.1:0\"\n{file}"
        ))
    }

    pub fn with(text: &str) -> Home {
        let home = Home {
            dir: tempfile::tempdir().unwrap(),
        };
        let folder = home.config();
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("main.toml"), text).unwrap();
        home
    }

    /// Another machine of the user's, which has only `desk` and the address
    /// of this one's server.
    pub fn device(&self) -> Home {
        let at = std::fs::read_to_string(self.config().join("data/listen")).unwrap();
        Home::with(&format!("[server]\nhome = \"{}\"\n", at.trim()))
    }

    pub fn config(&self) -> PathBuf {
        self.dir.path().join(".config/ahjo/desk")
    }

    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_desk"));
        command
            .args(args)
            .current_dir(self.dir.path())
            .env_clear()
            .env("HOME", self.dir.path())
            .env("XDG_CONFIG_HOME", self.dir.path().join(".config"))
            .env("APPDATA", self.dir.path().join(".config"))
            .env("USER", "robin");
        let own = self.dir.path().join("bin");
        if ["bd", "ahjo"]
            .iter()
            .any(|own_program| own.join(own_program).is_file())
        {
            command.env("PATH", format!("{}:/usr/bin:/bin", own.display()));
        }
        // Windows opens no socket without it.
        if let Some(root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", root);
        }
        command
    }

    /// Writes a file in this home, in folders made for it.
    pub fn file(&self, name: &str, text: impl AsRef<[u8]>) -> PathBuf {
        let path = self.dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    /// A program of this home's own, a shell script, in its folder `bin`. A
    /// child writes it under another name and moves it into place: a file open
    /// for writing here, or in what another test forks meanwhile, does not
    /// run, and one a server is starting cannot be written over (ETXTBSY).
    #[cfg(unix)]
    pub fn program(&self, name: &str, script: &str) {
        let text = self.file(&format!("bin/{name}.txt"), format!("#!/bin/sh\n{script}\n"));
        let wrote = Command::new("/bin/sh")
            .args([
                "-c",
                "cp \"$1\" \"$2.new\" && chmod 755 \"$2.new\" && mv \"$2.new\" \"$2\"",
                "sh",
            ])
            .args([&text, &text.with_file_name(name)])
            .status()
            .unwrap();
        assert!(wrote.success());
    }

    /// An Ahjo Swarm, whose `ahjo` adds what it is asked to the file `told`, a
    /// line each time. It fails as [`fails`](Self::fails) says, and
    /// hangs while there is a file `ahjo-hangs`.
    #[cfg(unix)]
    pub fn swarm(&self) {
        self.file(".config/ahjo/node", "test");
        self.program(
            "ahjo",
            r#"cd "$HOME"; echo "$*" >> told
while [ -e ahjo-hangs ]; do sleep 0.1; done
[ -e ahjo-fails ] || exit 0
cat ahjo-fails; exit 1"#,
        );
    }

    /// From now on a session's node refuses each line, with this error.
    #[cfg(unix)]
    pub fn fails(&self, code: &str, message: &str) {
        let error = serde_json::json!({ "error": { "code": code, "message": message } });
        self.file("ahjo-fails", error.to_string());
    }

    /// The lines of the file `told`.
    pub fn typed(&self) -> Vec<String> {
        let told = std::fs::read_to_string(self.dir.path().join("told"));
        let lines = told.unwrap_or_default();
        lines.lines().map(str::to_owned).collect()
    }

    /// A `bd` whose store, wherever it runs, holds `beads`. It keeps each
    /// one's comments, labels and status in the folder `beads`, fails with
    /// what the file `bd-fails` says, fails one time with what
    /// `bd-fails-once` says, and once ends what started it, when it
    /// has added a comment, if there is a file `bd-kills`.
    /// Its list is the file `bd-list`, and each read of it adds a line to `bd-reads`.
    /// It adds no comment while there is a file `comments-fail`, and hangs in
    /// a store for as long as that holds a file `bd-hangs`: not past the test.
    #[cfg(unix)]
    pub fn beads(&self, beads: &[&str]) {
        for bead in beads {
            self.file(&format!("beads/{bead}/comments"), "");
        }
        self.program(
            "bd",
            r#"if [ -e bd-hangs ]; then : > bd-hung; while [ -e bd-hangs ]; do sleep 0.1; done; exit 1; fi
cd "$HOME"
if [ -e bd-fails ]; then cat bd-fails >&2; exit 1; fi
if [ -e bd-fails-once ]; then cat bd-fails-once >&2; rm bd-fails-once; exit 1; fi
known() { [ -d "beads/$1" ] || { echo "no issue found matching "$1"" >&2; exit 1; }; }
case "$1 $2" in
"comments add")
    [ -e comments-fail ] && exit 1
    known "$3"; cat "$5" >> "beads/$3/comments"; echo >> "beads/$3/comments"
    if [ -e bd-kills ]; then rm bd-kills; kill -9 $PPID; fi ;;
"comments "*) known "$2"; cat "beads/$2/comments" ;;
"list "*) cat bd-list; echo read >> bd-reads ;;
"show "*) known "$2" ;;
"update "*)
    known "$2"; bead="beads/$2"; shift 2
    while [ $# -gt 0 ]; do
        case "$1" in
        --add-label) : > "$bead/$2" ;;
        --remove-label) rm -f "$bead/$2" ;;
        --status) echo "$2" >> "$bead/status" ;;
        esac
        shift 2
    done ;;
*) echo "what is $1" >&2; exit 2 ;;
esac"#,
        );
    }

    /// Waits until `is_so`.
    pub fn until(&self, what: &str, is_so: impl Fn() -> bool) {
        let started = Instant::now();
        while !is_so() {
            assert!(started.elapsed() < PATIENCE, "not yet: {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Runs `desk` with only this home's own programs, so that what the
    /// machine has installed changes nothing.
    pub fn run_alone(&self, args: &[&str]) -> Ran {
        ran(self.command(args).env("PATH", self.dir.path().join("bin")))
    }

    pub fn run(&self, args: &[&str]) -> Ran {
        ran(&mut self.command(args))
    }

    /// What a command that must succeed printed.
    pub fn desk(&self, args: &[&str]) -> String {
        let (out, err, code) = self.run(args);
        assert_eq!((code, err.as_str()), (0, ""), "desk {args:?}: {out}");
        out
    }

    /// Asks this home's server as the app does.
    pub fn call<C: TypedCommand>(&self, request: &C) -> Result<C::Output, Error> {
        let file = self.config().join("main.toml");
        let instance = Instance::find(DESK, file.to_str()).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(instance.call(request))
    }

    pub fn serve(&self) -> Serving {
        self.until_it_answers(&["list"])
    }

    /// What a server that may refuse its file said, and its exit code: 0 for
    /// one that started, which is ended again.
    pub fn try_to_serve(&self) -> Ran {
        let mut command = self.command(&["serve"]);
        command.stdout(Stdio::null()).stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        let listen = self.config().join("data/listen");
        let started = Instant::now();
        while child.try_wait().unwrap().is_none() {
            if listen.exists() {
                drop(Serving(child));
                return Ran::default();
            }
            assert!(started.elapsed() < PATIENCE, "it neither started nor ended");
            std::thread::sleep(Duration::from_millis(10));
        }
        let done = child.wait_with_output().unwrap();
        let said = String::from_utf8(done.stderr).unwrap();
        (String::new(), said, done.status.code().unwrap())
    }

    /// The same, for a home of several desks.
    pub fn serve_on(&self, desk: &str) -> Serving {
        self.until_it_answers(&["list", "--project", desk])
    }

    /// The same, with these folders on its PATH.
    pub fn serve_with_path(&self, path: &str) -> Serving {
        let mut command = self.command(&["serve"]);
        command.env("PATH", path);
        self.answering(command, &["list"])
    }

    pub fn until_it_answers(&self, list: &[&str]) -> Serving {
        self.answering(self.command(&["serve"]), list)
    }

    pub fn answering(&self, mut server: Command, list: &[&str]) -> Serving {
        let child = server.stderr(Stdio::null()).spawn().unwrap();
        let serving = Serving(child);
        let started = Instant::now();
        while self.run(list).2 != 0 {
            assert!(started.elapsed() < PATIENCE, "the server never answered");
            std::thread::sleep(Duration::from_millis(10));
        }
        serving
    }
}

/// An answer of the server's: its status, its headers and its body.
pub struct Page {
    pub status: u16,
    pub head: String,
    pub body: Vec<u8>,
}

/// Asks the server as a browser does, one request to a connection.
pub fn http(home: &Home, request: &str, body: &[u8]) -> Page {
    let at = std::fs::read_to_string(home.config().join("data/listen")).unwrap();
    let at = at
        .trim()
        .trim_start_matches("http://")
        .trim_end_matches('/');
    let mut stream = TcpStream::connect(at).unwrap();
    stream.set_read_timeout(Some(PATIENCE)).unwrap();
    let (first, more) = request.split_once('\n').unwrap_or((request, ""));
    let more: String = more.lines().map(|line| format!("{line}\r\n")).collect();
    let head = format!("{first} HTTP/1.1\r\nHost: {at}\r\nConnection: close\r\n{more}\r\n");
    // At once: a server that refuses the head may close before a body sent
    // after it has come, and the answer is lost with the connection.
    let whole = [head.as_bytes(), body].concat();
    stream.write_all(&whole).unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).unwrap();
    let end = answer
        .windows(4)
        .position(|four| four == b"\r\n\r\n")
        .unwrap();
    let head = String::from_utf8(answer[..end].to_vec()).unwrap();
    Page {
        status: head.split(' ').nth(1).unwrap().parse().unwrap(),
        head,
        body: answer[end + 4..].to_vec(),
    }
}

pub fn ran(command: &mut Command) -> Ran {
    let done = command.output().unwrap();
    (
        String::from_utf8(done.stdout).unwrap(),
        String::from_utf8(done.stderr).unwrap(),
        done.status.code().unwrap(),
    )
}

/// A server process, killed outright when dropped.
pub struct Serving(pub Child);

impl Drop for Serving {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
