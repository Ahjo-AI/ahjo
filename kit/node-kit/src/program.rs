//! Running another program to its end, with all that it starts: an agent
//! that reads an ask, a project's own check of a job.

use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

/// The most it may print, on either output.
const MOST: usize = 64 << 20;

/// How a program ended, and what it printed.
pub struct Ran {
    pub status: ExitStatus,
    pub said: Vec<u8>,
    pub complained: Vec<u8>,
}

/// Runs `command` (`name` is it in a failure) with `input`, for at most
/// `within`. Whatever way this ends, in time, late or dropped, what the
/// program started ends with it. A failure is one that kept it from ending
/// by itself.
pub async fn run(
    mut command: Command,
    name: &str,
    input: &[u8],
    within: Duration,
) -> Result<Ran, String> {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn().map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => format!("{name} is not on PATH"),
        _ => format!("{name} did not start: {error}"),
    })?;
    #[cfg(unix)]
    let group = Group(child.id());
    let mut stdin = child.stdin.take().expect("piped");
    let mut stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    let (mut said, mut complained) = (Vec::new(), Vec::new());
    let ended = async {
        let asked = async {
            // One that ends without reading says why itself.
            let _ = stdin.write_all(input).await;
            drop(stdin);
            Ok(())
        };
        let ended = async {
            #[cfg(unix)]
            {
                group.ended().await;
                // What it left running would hold its output open.
                drop(group);
            }
            child.wait().await
        };
        let reads = (
            read(&mut stdout, &mut said),
            read(&mut stderr, &mut complained),
        );
        // The first failure ends the rest, and the program with them.
        tokio::try_join!(asked, reads.0, reads.1, ended).map(|(.., status)| status)
    };
    let status = tokio::select! {
        status = ended => status.map_err(|error| format!("{name}: {error}"))?,
        () = tokio::time::sleep(within) => {
            return Err(format!("{name} did not answer within {} s", within.as_secs()));
        }
    };
    Ok(Ran {
        status,
        said,
        complained,
    })
}

async fn read(output: impl AsyncRead + Unpin, into: &mut Vec<u8>) -> std::io::Result<()> {
    output.take(MOST as u64 + 1).read_to_end(into).await?;
    match into.len() > MOST {
        true => Err(std::io::Error::other("it printed more than 64 MB")),
        false => Ok(()),
    }
}

/// A program and all it started, which may be the program itself: some are
/// installed as a script that starts it. They end with this. Windows has no
/// such group: only the program itself is ended there.
#[cfg(unix)]
struct Group(Option<u32>);

#[cfg(unix)]
impl Group {
    /// Waits for the program to end and leaves it to be collected, so that
    /// no other process can have its number when the group is killed.
    async fn ended(&self) {
        if let Some(id) = self.id() {
            use rustix::process::{WaitId, WaitIdOptions, waitid};
            let ended = move || {
                let only_look = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
                rustix::io::retry_on_intr(|| waitid(WaitId::Pid(id), only_look)).map(drop)
            };
            let _ = tokio::task::spawn_blocking(ended).await;
        }
    }

    fn id(&self) -> Option<rustix::process::Pid> {
        rustix::process::Pid::from_raw(i32::try_from(self.0?).ok()?)
    }
}

#[cfg(unix)]
impl Drop for Group {
    fn drop(&mut self) {
        if let Some(id) = self.id() {
            // Most have ended already.
            let _ = rustix::process::kill_process_group(id, rustix::process::Signal::KILL);
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_program_that_never_stops_printing_is_ended() {
        let long = Duration::from_secs(600);
        let ran = run(Command::new("yes"), "yes", b"", long).await;
        assert_eq!(ran.err().unwrap(), "yes: it printed more than 64 MB");
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_program_may_leave_its_input_unread_and_what_it_started_ends_with_it() {
        // More than a pipe holds, so that one that reads none of it ends
        // while it is still written.
        let input = "b".repeat(1 << 20);
        let shell = async |script: &str, within: Duration| {
            let mut command = Command::new("sh");
            command.args(["-c", script]);
            run(command, "sh", input.as_bytes(), within).await
        };
        let long = Duration::from_secs(120);
        for (script, code) in [
            ("cat > /dev/null", 0),
            ("exit 0", 0),
            ("cat > /dev/null; exit 75", 75),
        ] {
            let ran = shell(script, long).await.ok().unwrap();
            assert_eq!(ran.status.code(), Some(code), "{script}");
        }

        let scratch = tempfile::tempdir().unwrap();
        let started = scratch.path().join("started");
        let hangs = format!("sleep 600 & echo $! > '{}'; wait", started.display());
        assert!(shell(&hangs, Duration::from_secs(1)).await.is_err());
        let pid = std::fs::read_to_string(&started).unwrap();
        let runs = || {
            // One that has ended may still wait to be collected.
            std::fs::read_to_string(format!("/proc/{}/stat", pid.trim()))
                .is_ok_and(|stat| !stat.contains(") Z "))
        };
        for _ in 0..100 {
            if !runs() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("what the program started still runs");
    }
}
