//! A command step: one command line and no seat. The command runs as
//! `sh -c '<command>'` in the step's folder, in a process group of its own,
//! with the relay's inputs as environment variables of their names (and
//! `issue`, the run's issue, unless an input takes that name) and the text
//! routed to the step on stdin. Inputs are never written into the command
//! line, so no value is read as shell code.
//!
//! What it printed and how it exited are the step's output, the same text
//! on every output port: stdout, then stderr after a `stderr:` line, then
//! a last line `exit code: N` (128 + the signal when a signal ended it).
//! A code gate's `exit_code` check reads the exit code `command_ended`
//! recorded, not the text ([`recorded_exit_code`]). Each stream keeps its first
//! and last [`STDOUT_KEPT`] or [`STDERR_KEPT`] bytes, with a line saying
//! how much was cut between them, and `command_ended` records the sizes and
//! that it was cut.
//!
//! The command ends the attempt early only when Ahjo stops it: at its
//! timeout (the step fails, `command_timed_out`), when a Limit card runs
//! out, when the run is aborted and when the node shuts down. Ahjo then
//! signals the whole process group, TERM and, after [`GRACE`], KILL. A
//! stop of the node kills the group. A crash of the node kills only the
//! group's leader, the shell (on Linux, by the parent-death signal), and
//! what it started lives on: `command_started` records the group and when
//! its leader started, before the command runs its first word ([`held`]),
//! and the next node kills what is left of the group of every command the
//! crash cut short before it takes the run up again ([`stop_left_running`]),
//! so a new attempt never overlaps the one cut short. A command a stop or
//! crash cut short runs again from the start, as a new attempt, once the
//! node is back. It waits for a person instead where the next node cannot
//! tell whether a group is still the command's, as anywhere but on Linux
//! after a crash; and once it was cut short [`CUTS`] times in a row, for it
//! may never outlast the next restart ([`cut_too_often`]).

use crate::coordinator::Control;
use crate::run_worker::{append_live, event};
use crate::{Coordinator, RunEvent, StepExecution, StepResult};
use ahjo_relay_model::{CommandStop, Relay, RunInput, Step};
use serde_json::{Map, Value, json};
use std::io;
#[cfg(unix)]
use std::io::Read;
#[cfg(unix)]
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// How much of stdout a command step's output keeps: its first and last
/// halves.
#[cfg(unix)]
pub(crate) const STDOUT_KEPT: usize = 16 << 10;
/// How much of stderr it keeps, the same way.
#[cfg(unix)]
pub(crate) const STDERR_KEPT: usize = 8 << 10;
/// The prefix of the output's last line.
const EXIT_LINE: &str = "exit code: ";
/// How long a stopped command has between TERM and KILL.
#[cfg(unix)]
const GRACE: Duration = Duration::from_secs(2);
/// How long a command that exited may leave its output open: longer, and
/// what it left running in its group is killed.
#[cfg(unix)]
const PIPE_GRACE: Duration = Duration::from_secs(1);
#[cfg(unix)]
const POLL: Duration = Duration::from_millis(20);

/// The exit code `command_ended` recorded for the command step attempt a
/// gate's input came from, or `None` when that input came from no command
/// that exited.
pub(crate) fn recorded_exit_code(events: &[RunEvent], input: &crate::RoutedInput) -> Option<i64> {
    let origin = input.origin.as_ref()?;
    events
        .iter()
        .rev()
        .find(|event| {
            event.kind == "command_ended"
                && event.card_id == origin.card_id
                && event.attempt == origin.attempt
        })?
        .data
        .get("exit_code")?
        .as_i64()
}

/// One output stream: its first and last bytes and how many it had.
#[derive(Default)]
struct Kept {
    #[cfg(unix)]
    keep: usize,
    head: Vec<u8>,
    tail: std::collections::VecDeque<u8>,
    total: u64,
}

impl Kept {
    #[cfg(unix)]
    fn new(keep: usize) -> Self {
        Self {
            keep,
            ..Self::default()
        }
    }

    #[cfg(unix)]
    fn push(&mut self, mut bytes: &[u8]) {
        self.total += bytes.len() as u64;
        let half = self.keep / 2;
        let room = half.saturating_sub(self.head.len());
        let (head, rest) = bytes.split_at(room.min(bytes.len()));
        self.head.extend_from_slice(head);
        bytes = rest;
        let tail = self.keep - half;
        if bytes.len() >= tail {
            self.tail.clear();
            bytes = &bytes[bytes.len() - tail..];
        }
        let over = (self.tail.len() + bytes.len()).saturating_sub(tail);
        self.tail.drain(..over);
        self.tail.extend(bytes);
    }

    fn cut(&self) -> u64 {
        self.total - (self.head.len() + self.tail.len()) as u64
    }

    fn text(&self) -> String {
        let head = String::from_utf8_lossy(&self.head);
        let tail: Vec<u8> = self.tail.iter().copied().collect();
        let tail = String::from_utf8_lossy(&tail);
        match self.cut() {
            0 => format!("{head}{tail}"),
            cut => {
                let open = if head.ends_with('\n') { "" } else { "\n" };
                format!("{head}{open}[ahjo cut {cut} bytes here]\n{tail}")
            }
        }
    }
}

/// What a command printed: stdout, then stderr after a `stderr:` line,
/// each ending its last line.
fn printed(stdout: &str, stderr: &str) -> String {
    let mut text = String::from(stdout);
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    if !stderr.is_empty() {
        text.push_str("stderr:\n");
        text.push_str(stderr);
        if !stderr.ends_with('\n') {
            text.push('\n');
        }
    }
    text
}

/// The step's output text: what the command printed, then the exit code
/// on the last line.
fn output_text(stdout: &str, stderr: &str, code: i64) -> String {
    format!("{}{EXIT_LINE}{code}", printed(stdout, stderr))
}

/// How a command ran.
struct Ran {
    stdout: Kept,
    stderr: Kept,
    /// Its exit code, or 128 + the signal that ended it.
    code: i64,
    signal: Option<i32>,
    stopped: Option<CommandStop>,
}

/// The command's process group as `command_started` records it: the
/// group's id, which is its leader's process id, and on Linux when the
/// leader started (clock ticks after boot) on which boot, so a later node
/// can tell the group is still the command's.
#[derive(Default)]
struct Leader {
    group: i64,
    started: Option<u64>,
    boot: Option<String>,
}

/// What a command step's command gets in its environment: each supplied
/// input by its name, and `issue` unless an input takes that name.
pub(crate) fn environment(inputs: &[RunInput], issue: &str) -> Vec<(String, String)> {
    let mut env: Vec<_> = inputs
        .iter()
        .map(|input| (input.name.clone(), input.value.clone()))
        .collect();
    if !issue.is_empty()
        && !inputs
            .iter()
            .any(|input| input.name == crate::run_inputs::ISSUE_REFERENCE)
    {
        env.push((crate::run_inputs::ISSUE_REFERENCE.into(), issue.into()));
    }
    env
}

/// Runs the step's command for one attempt and records how it went. The
/// outer error is the ledger's; the inner is the attempt's failure.
pub(crate) fn run(
    c: &Coordinator,
    id: &str,
    control: &Control,
    call: &StepExecution,
    env: &[(String, String)],
) -> io::Result<Result<StepResult, crate::Error>> {
    let step = &call.step;
    let name = if step.title.trim().is_empty() {
        step.id.as_str()
    } else {
        step.title.as_str()
    };
    let timeout = step.command_timeout();
    let started = |leader: &Leader| {
        let mut data = json!({"command":step.command,"timeout_seconds":timeout,"folder":call.cwd});
        if leader.group > 0 {
            data["group"] = leader.group.into();
        }
        if let Some(started) = leader.started {
            data["leader_started"] = started.into();
        }
        if let Some(boot) = &leader.boot {
            data["boot_id"] = boot.as_str().into();
        }
        event("command_started", &step.id, call.attempt, data)
    };
    let began = Instant::now();
    let ran = execute(
        call,
        env,
        Duration::from_secs(timeout.max(1) as u64),
        |leader| append_live(c, id, control, started(leader)),
    )?;
    let wall_ms = began.elapsed().as_millis() as u64;
    let ran = match ran {
        Ok(ran) => ran,
        Err(error) => {
            if !append_live(c, id, control, started(&Leader::default()))? {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "run canceled"));
            }
            let message = format!("step {name:?} could not start its command: {error}");
            let ended = event(
                "command_ended",
                &step.id,
                call.attempt,
                json!({"error":message,"wall_ms":wall_ms}),
            );
            append_live(c, id, control, ended)?;
            return Ok(Err(crate::Error::new("command_failed_to_start", message)));
        }
    };
    let (stdout, stderr) = (ran.stdout.text(), ran.stderr.text());
    let truncated = ran.stdout.cut() > 0 || ran.stderr.cut() > 0;
    let mut data =
        json!({"stdout_bytes":ran.stdout.total,"stderr_bytes":ran.stderr.total,"wall_ms":wall_ms});
    if truncated {
        data["truncated"] = true.into();
    }
    if let Some(signal) = ran.signal {
        data["signal"] = signal.into();
    }
    match ran.stopped {
        None => data["exit_code"] = ran.code.into(),
        Some(stop) => {
            data["stopped"] = stop.as_str().into();
            // What it printed before it was stopped; no output carries it.
            data["output"] = printed(&stdout, &stderr).into();
        }
    }
    let ended = event("command_ended", &step.id, call.attempt, data);
    if !append_live(c, id, control, ended)? {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "run canceled"));
    }
    match ran.stopped {
        None => {}
        Some(CommandStop::Timeout) => {
            return Ok(Err(crate::Error::new(
                "command_timed_out",
                format!(
                    "step {name:?} ran its command past its {timeout} s timeout; Ahjo stopped it and what it started. Raise timeout_seconds or fix the command, then resume to run it again"
                ),
            )));
        }
        // The caller names the limit, the abort or the shutdown.
        Some(stop) => {
            return Ok(Err(crate::Error::new(
                "command_stopped",
                format!("step {name:?}'s command was stopped ({})", stop.as_str()),
            )));
        }
    }
    let text = output_text(&stdout, &stderr, ran.code);
    let outputs: Map<String, Value> = step
        .outputs
        .iter()
        .map(|port| (port.id.clone(), json!({"text":text})))
        .collect();
    Ok(Ok(StepResult {
        status: "done".into(),
        text,
        outputs,
    }))
}

/// Reads one stream into `kept` until it closes, then says so.
#[cfg(unix)]
fn drain(mut from: impl Read + Send + 'static, kept: Arc<Mutex<Kept>>) -> mpsc::Receiver<()> {
    let (done, closed) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buffer = [0; 8192];
        loop {
            match from.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => kept.lock().unwrap().push(&buffer[..n]),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        let _ = done.send(());
    });
    closed
}

/// The command's process group, killed and its leader reaped however the
/// attempt ends: an error while it runs leaves nothing behind.
#[cfg(unix)]
struct Group {
    child: std::process::Child,
    id: libc::pid_t,
    reaped: bool,
}

#[cfg(unix)]
impl Group {
    fn reap(&mut self) -> io::Result<std::process::ExitStatus> {
        let status = self.child.wait()?;
        self.reaped = true;
        Ok(status)
    }
}

#[cfg(unix)]
impl Drop for Group {
    fn drop(&mut self) {
        if !self.reaped {
            signal_group(self.id, libc::SIGKILL);
            let _ = self.child.wait();
        }
    }
}

/// Waits until `until` for the streams that have not yet said they closed,
/// and says whether all have. A stream that said so, or whose reader is
/// gone, is closed; only running out of time leaves one open.
#[cfg(unix)]
fn wait_closed(closed: &[mpsc::Receiver<()>], reported: &mut [bool], until: Instant) -> bool {
    for (closed, reported) in closed.iter().zip(reported.iter_mut()) {
        if *reported {
            continue;
        }
        match closed.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => *reported = true,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    reported.iter().all(|reported| *reported)
}

/// The shell for `command`, held until a line comes on its stdin; what
/// follows that line is the command's own stdin. A node that crashes before
/// it has recorded the start closes the pipe instead, and the shell leaves
/// without running anything, so a start nobody recorded did nothing and may
/// be made again.
#[cfg(unix)]
fn held(command: &str) -> std::process::Command {
    // The line is read in a shell of its own, so no variable is set in the
    // command's environment. `read` takes no byte past the line's end.
    const HOLD: &str = r#"(read -r _) && exec /bin/sh -c "$1""#;
    let mut shell = std::process::Command::new("/bin/sh");
    shell.args(["-c", HOLD, "/bin/sh", command]);
    shell
}

/// Runs the command. `announce` records its start while the command is
/// still [`held`] and says whether the run still wants it; the outer error is
/// the ledger's or the system's, the inner one says the command could not
/// start.
#[cfg(unix)]
fn execute(
    call: &StepExecution,
    env: &[(String, String)],
    timeout: Duration,
    announce: impl FnOnce(&Leader) -> io::Result<bool>,
) -> io::Result<io::Result<Ran>> {
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::Stdio;
    use std::sync::atomic::Ordering;

    let mut command = held(&call.step.command);
    command
        .current_dir(&call.cwd)
        .envs(env.iter().map(|(name, value)| (name, value)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    #[cfg(target_os = "linux")]
    // SAFETY: prctl is async-signal-safe and touches only the child.
    unsafe {
        command.pre_exec(|| {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = match command.spawn() {
        Ok(child) => child,
        Err(error) => return Ok(Err(error)),
    };
    let id = child.id() as libc::pid_t;
    let mut group = Group {
        child,
        id,
        reaped: false,
    };
    let leader = Leader {
        group: i64::from(id),
        started: leader_started(id),
        boot: boot_id(),
    };
    if !announce(&leader)? {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "run canceled"));
    }
    let stdout = Arc::new(Mutex::new(Kept::new(STDOUT_KEPT)));
    let stderr = Arc::new(Mutex::new(Kept::new(STDERR_KEPT)));
    let closed = [
        drain(group.child.stdout.take().expect("piped"), stdout.clone()),
        drain(group.child.stderr.take().expect("piped"), stderr.clone()),
    ];
    let mut input = group.child.stdin.take().expect("piped");
    let text = call.input_text.clone();
    // A command that never reads its stdin closes it unread.
    std::thread::spawn(move || {
        use std::io::Write;
        // Its start is recorded: the line that lets it run.
        let _ = input
            .write_all(b"\n")
            .and_then(|()| input.write_all(text.as_bytes()));
    });
    let deadline = Instant::now() + timeout;
    let mut stopped = None;
    while !exited(id)? {
        stopped = if call.canceled.load(Ordering::Acquire) {
            Some(CommandStop::Abort)
        } else if call.stopping.load(Ordering::Acquire) {
            Some(CommandStop::Shutdown)
        } else if call.limits.is_spent() {
            Some(CommandStop::Limit)
        } else if Instant::now() >= deadline {
            Some(CommandStop::Timeout)
        } else {
            None
        };
        if stopped.is_some() {
            signal_group(id, libc::SIGTERM);
            let grace = Instant::now() + GRACE;
            while !exited(id)? && Instant::now() < grace {
                std::thread::sleep(POLL);
            }
            signal_group(id, libc::SIGKILL);
            break;
        }
        std::thread::sleep(POLL);
    }
    // The group leader is not reaped yet, so its group id still names
    // only what the command started.
    let mut reported = [false; 2];
    if !wait_closed(&closed, &mut reported, Instant::now() + PIPE_GRACE) {
        // It left something running that holds its output open.
        signal_group(id, libc::SIGKILL);
        // Something that left the group may still hold it: keep what came.
        wait_closed(&closed, &mut reported, Instant::now() + GRACE);
    }
    let status = group.reap()?;
    let signal = status.signal();
    let code = status
        .code()
        .map(i64::from)
        .unwrap_or_else(|| 128 + i64::from(signal.unwrap_or(0)));
    let take = |kept: &Arc<Mutex<Kept>>| std::mem::take(&mut *kept.lock().unwrap());
    Ok(Ok(Ran {
        stdout: take(&stdout),
        stderr: take(&stderr),
        code,
        signal,
        stopped,
    }))
}

/// When a process started, in clock ticks after boot, as `/proc` says.
#[cfg(target_os = "linux")]
fn leader_started(pid: libc::pid_t) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The name in parentheses may hold spaces; the fields after it do not.
    // starttime is the 22nd field, the 20th after the name.
    stat.rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(19)?
        .parse()
        .ok()
}

#[cfg(all(unix, not(target_os = "linux")))]
fn leader_started(_: libc::pid_t) -> Option<u64> {
    None
}

/// Which boot this is, so a start time from another boot never matches.
fn boot_id() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .ok()
            .map(|id| id.trim().to_owned())
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Whether the group's leader has exited, leaving it unreaped.
#[cfg(unix)]
fn exited(pid: libc::pid_t) -> io::Result<bool> {
    // SAFETY: waitid writes only into `info`, which outlives the call.
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        if libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, flags) != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info.si_pid() != 0)
    }
}

#[cfg(unix)]
fn signal_group(group: libc::pid_t, signal: libc::c_int) {
    // SAFETY: a negative pid signals the group; an empty group is no error
    // worth reporting.
    unsafe {
        libc::kill(-group, signal);
    }
}

#[cfg(not(unix))]
fn execute(
    _: &StepExecution,
    _: &[(String, String)],
    _: Duration,
    _: impl FnOnce(&Leader) -> io::Result<bool>,
) -> io::Result<io::Result<Ran>> {
    Ok(Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "command steps run only on a Linux or macOS node",
    )))
}

/// The `command_started` of each command step a stop or crash of the node
/// cut short: its card is still open and its command started in that
/// attempt.
fn cut_short<'a>(relay: &Relay, events: &'a [RunEvent]) -> Vec<&'a RunEvent> {
    let replay = crate::run_replay::Replay::read(relay, events);
    let commands = (replay.open.values())
        .filter(|open| relay.step(&open.card_id).is_some_and(Step::is_command));
    commands
        .filter_map(|open| of_attempt(events, open, "command_started"))
        .collect()
}

/// The latest event of this kind in the attempt that `start` belongs to,
/// after it.
fn of_attempt<'a>(events: &'a [RunEvent], start: &RunEvent, kind: &str) -> Option<&'a RunEvent> {
    events.iter().rev().find(|event| {
        event.kind == kind
            && event.card_id == start.card_id
            && event.attempt == start.attempt
            && event.seq > start.seq
    })
}

/// How many times in a row a restart may cut a command short before its run
/// waits for a person.
const CUTS: usize = 3;

/// A command step that is not started again until a person says so: its id,
/// and why the run waits.
pub(crate) type Held = (String, String);

/// A command step a stop or crash of the node cut short, once that has
/// happened to it [`CUTS`] times in a row since a person last resumed the
/// run.
pub(crate) fn cut_too_often(relay: &Relay, events: &[RunEvent]) -> Option<Held> {
    let resumed = events
        .iter()
        .rposition(|e| e.kind == "run_resumed" && !crate::run_resume::by_ahjo(&e.actor))
        .unwrap_or(0);
    let cuts = |step: &str| {
        let starts = (resumed..events.len())
            .rev()
            .filter(|&at| events[at].kind == "card_started" && events[at].card_id == step);
        // The latest is the one cut short now.
        let earlier = starts
            .skip(1)
            .take_while(|&at| crate::limits::cut_short_by_restart(events, at));
        1 + earlier.count()
    };
    let step = &(cut_short(relay, events).into_iter())
        .find(|started| cuts(&started.card_id) >= CUTS)?
        .card_id;
    let reason = format!(
        "Ahjo stopped {CUTS} times in a row while step {:?} ran its command, so it was not started again. Resume to run it again from the start",
        relay.card_name(step)
    );
    Some((step.clone(), reason))
}

/// What a crash left running of the commands it cut short.
#[derive(Default)]
pub(crate) struct LeftRunning {
    /// Whether there was any, which is killed now.
    pub killed: bool,
    /// A command that waits for a person: here, one of which that cannot be
    /// told.
    pub held: Option<Held>,
}

/// Kills what is left of the process group of every command a crash cut
/// short. A group is the command's only when this is the boot it started on
/// and either its leader is still the process that started then or no
/// process has the leader's id: Linux gives no new process the id of a group
/// that still has members. A command whose start does not record these
/// cannot be told from a stranger's, and is left alone.
pub(crate) fn stop_left_running(relay: &Relay, events: &[RunEvent]) -> LeftRunning {
    let mut left = LeftRunning::default();
    for started in cut_short(relay, events) {
        let number = |key: &str| started.data.get(key).and_then(Value::as_i64);
        // Without a group the command never started, and one that ended
        // left nothing.
        let Some(group) = number("group").filter(|group| *group > 1) else {
            continue;
        };
        if of_attempt(events, started, "command_ended").is_some() {
            continue;
        }
        let boot = started.data.get("boot_id").and_then(Value::as_str);
        let (Some(leader_started), Some(boot)) = (number("leader_started"), boot) else {
            let step = &started.card_id;
            let reason = format!(
                "Ahjo crashed while step {:?} ran its command. What the command started may still be running, and Ahjo cannot find it on this computer, so the command was not started again. Stop what is left of it, then resume to run it again from the start",
                relay.card_name(step)
            );
            left.held.get_or_insert((step.clone(), reason));
            continue;
        };
        if Some(boot) == boot_id().as_deref() {
            left.killed |= kill_left_group(group, leader_started as u64);
        }
    }
    left
}

#[cfg(target_os = "linux")]
fn kill_left_group(group: i64, leader_started: u64) -> bool {
    let Ok(group) = libc::pid_t::try_from(group) else {
        return false;
    };
    if leader_started_or_gone(group, leader_started) {
        // SAFETY: signal 0 only asks whether the group has a member.
        if unsafe { libc::kill(-group, 0) } == 0 {
            signal_group(group, libc::SIGKILL);
            return true;
        }
    }
    false
}

/// Whether the process with the group's id is the leader that started then,
/// or there is none.
#[cfg(target_os = "linux")]
fn leader_started_or_gone(group: libc::pid_t, then: u64) -> bool {
    match leader_started(group) {
        Some(started) => started == then,
        None => !std::path::Path::new(&format!("/proc/{group}")).exists(),
    }
}

#[cfg(not(target_os = "linux"))]
fn kill_left_group(_: i64, _: u64) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two commands at once, of which only the second was cut three times.
    #[test]
    fn cuts_are_counted_for_each_command() {
        let step =
            |id: &str| format!("[[step]]\nid = \"{id}\"\ntitle = \"{id}\"\ncommand = \"true\"\n");
        let relay = Relay::parse(&format!(
            "schema = 9\nid = \"rel\"\nslug = \"two\"\ntitle = \"Two\"\nrev = 1\n{}{}",
            step("stp_a"),
            step("stp_b")
        ))
        .unwrap();
        let mut events = Vec::new();
        let mut add = |kind: &str, card: &str, attempt: i64| {
            let data = json!({"code":"coordinator_interrupted","card_kind":"step"});
            let mut event = event(kind, card, attempt, data);
            event.seq = events.len() as u64 + 1;
            if kind == "run_resumed" {
                event.actor = crate::run_recovery::RESTART.into();
            }
            events.push(event);
            cut_too_often(&relay, &events)
        };
        let mut start = |card: &str, attempt: i64| {
            add("card_started", card, attempt);
            add("command_started", card, attempt);
            add("error", "", 0);
            add("run_resumed", "", 0)
        };
        assert_eq!(start("stp_b", 1), None);
        assert_eq!(start("stp_b", 2), None);
        assert_eq!(start("stp_a", 1), None);
        let (step, reason) = start("stp_b", 3).unwrap();
        assert_eq!(step, "stp_b");
        assert!(reason.contains("\"stp_b\""), "{reason}");
    }

    #[test]
    fn a_stream_keeps_its_start_and_end_and_says_what_it_cut() {
        let mut kept = Kept::new(8);
        kept.push(b"abc");
        assert_eq!((kept.text().as_str(), kept.cut()), ("abc", 0));
        kept.push(b"defghij");
        kept.push(b"klmnop");
        assert_eq!(kept.total, 16);
        assert_eq!(kept.cut(), 8);
        assert_eq!(kept.text(), "abcd\n[ahjo cut 8 bytes here]\nmnop");
        let mut long = Kept::new(8);
        long.push(&[b'x'; 100]);
        long.push(b"yz");
        assert_eq!(long.text(), "xxxx\n[ahjo cut 94 bytes here]\nxxyz");
    }

    #[test]
    fn the_output_ends_with_the_exit_code() {
        let text = output_text("UI-CHECK: CLEAN", "warning\n", 0);
        assert_eq!(text, "UI-CHECK: CLEAN\nstderr:\nwarning\nexit code: 0");
        assert_eq!(output_text("", "", 3), "exit code: 3");
    }

    /// A stream that closed in the first wait still lets the second wait
    /// for the other one.
    #[test]
    fn the_wait_for_output_waits_for_each_open_stream() {
        let (first, first_closed) = mpsc::channel();
        let (second, second_closed) = mpsc::channel::<()>();
        first.send(()).unwrap();
        drop(first);
        let closed = [first_closed, second_closed];
        let mut reported = [false; 2];
        let soon = Instant::now() + Duration::from_millis(50);
        assert!(!wait_closed(&closed, &mut reported, soon));
        assert_eq!(reported, [true, false]);
        let late = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            second.send(()).unwrap();
        });
        let began = Instant::now();
        assert!(wait_closed(
            &closed,
            &mut reported,
            Instant::now() + Duration::from_secs(10)
        ));
        assert!(began.elapsed() >= Duration::from_millis(150));
        late.join().unwrap();
    }

    fn call(folder: &std::path::Path, command: &str) -> StepExecution {
        StepExecution {
            run_id: "run_1".into(),
            prefix: String::new(),
            keep_sessions: false,
            step: Step {
                id: "stp_run".into(),
                command: command.into(),
                ..Default::default()
            },
            bindings: crate::BindingsSnapshot {
                schema: 1,
                run_id: "run_1".into(),
                relay_id: String::new(),
                relay_slug: String::new(),
                relay_rev: 1,
                input_card_id: String::new(),
                bindings: Vec::new(),
                gate_bindings: Vec::new(),
            },
            cwd: folder.into(),
            turn: None,
            artifact_dir: folder.into(),
            context_paths: Vec::new(),
            issue: String::new(),
            inputs: Vec::new(),
            input_text: "first\nsecond\n".into(),
            placed: Vec::new(),
            attempt: 1,
            judge: false,
            pick_attempts: Vec::new(),
            pick_steps: Vec::new(),
            canceled: Default::default(),
            stopping: Default::default(),
            limits: Default::default(),
        }
    }

    /// Long enough for a command that is not held to have run.
    const WOULD_HAVE_RUN: Duration = Duration::from_millis(500);

    #[test]
    fn a_command_does_nothing_until_its_start_is_recorded() {
        let folder = ahjo_testkit::fresh_dir("cmd-held");
        let call = call(&folder, "echo ran > ran; cat");
        let ran = folder.join("ran");
        let lost = execute(&call, &[], Duration::from_secs(20), |_| {
            std::thread::sleep(WOULD_HAVE_RUN);
            assert!(!ran.exists(), "it ran before its start was recorded");
            Err(io::Error::other("the ledger could not be written"))
        });
        assert!(lost.is_err());
        assert!(!ran.exists());

        let done = execute(&call, &[], Duration::from_secs(20), |_| Ok(true))
            .unwrap()
            .unwrap();
        assert!(ran.exists());
        assert_eq!(
            (done.code, done.stdout.text().as_str()),
            (0, "first\nsecond\n")
        );
    }

    /// What a crash of the node leaves a held command: a stdin that closed
    /// without its line.
    #[test]
    fn a_held_command_whose_node_is_gone_never_runs() {
        let folder = ahjo_testkit::fresh_dir("cmd-orphan");
        let left = held("echo ran > ran")
            .current_dir(&folder)
            .stdin(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(!left.success());
        assert!(!folder.join("ran").exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_left_group_is_killed_only_while_its_leader_is_the_one_that_started() {
        use std::os::unix::process::CommandExt;
        let mut child = std::process::Command::new("sleep")
            .arg("300")
            .process_group(0)
            .spawn()
            .unwrap();
        let id = child.id() as libc::pid_t;
        let started = leader_started(id).unwrap();
        assert!(!kill_left_group(i64::from(id), started + 1));
        assert!(exited(id).map(|exited| !exited).unwrap());
        assert!(kill_left_group(i64::from(id), started));
        let status = child.wait().unwrap();
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(status.signal(), Some(libc::SIGKILL));
    }
}
