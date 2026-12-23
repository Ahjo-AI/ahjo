//! A shell that outlives the test that starts it, to end what the test
//! leaves behind however the test ends.

use std::ffi::OsStr;
use std::io::{Read, Write};
use std::process::{ChildStdin, ChildStdout, Command, Stdio};

/// Waits on a pipe that only this process writes to. Once the pipe closes,
/// when this drops or the test process dies, its script runs. The pipe's
/// end here closes on exec, so no process the test starts holds it.
///
/// It is no descendant of the test and in a process group of its own, so
/// neither nextest's signal to the test's group nor whoever stops a run by
/// killing its process tree ends it (ahjo-w2rs, ahjo-twd5).
pub struct Warden {
    tells: Option<ChildStdin>,
    /// Closes when the script has ended: the shell is not this process's
    /// child to wait for.
    ended: ChildStdout,
}

/// Starts the script, `$0`, in a shell of its own and leaves, so that shell
/// has no parent in the test's tree. A background command's stdin is
/// /dev/null unless it is given another.
const LEAVE: &str = r#"exec 3<&0; sh -c "$0" warden "$@" <&3 3<&- &"#;

impl Warden {
    /// `script` is POSIX shell; it has `args` as `$1` and on, and must
    /// leave stdout alone.
    pub fn new(script: &str, args: &[&OsStr]) -> Warden {
        use std::os::unix::process::CommandExt;
        let mut leaves = Command::new("sh")
            .args(["-c", LEAVE])
            // A line, rather than the pipe's end, dismisses it.
            .arg(format!("read _ && exit\n{script}"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .expect("start the test's warden");
        let tells = leaves.stdin.take();
        let ended = leaves.stdout.take().unwrap();
        let left = leaves.wait().expect("wait for the warden to start");
        assert!(left.success(), "the test's warden did not start: {left}");
        Warden { tells, ended }
    }

    /// Ends it without running its script.
    pub fn dismiss(&mut self) {
        if let Some(mut tells) = self.tells.take() {
            let _ = tells.write_all(b"\n");
        }
        self.wait();
    }

    fn wait(&mut self) {
        let _ = self.ended.read_to_end(&mut Vec::new());
    }
}

impl Drop for Warden {
    /// Runs the script, unless dismissed, and returns once it is done.
    fn drop(&mut self) {
        drop(self.tells.take());
        self.wait();
    }
}
