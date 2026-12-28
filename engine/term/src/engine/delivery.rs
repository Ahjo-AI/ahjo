//! Send: text pasted into a pane as one paste, then Enter if asked.
//!
//! Agent TUIs can swallow a submit key that arrives in the same burst as a
//! large bracketed paste, so Enter waits until the paste has settled, as
//! CHROTE's does (`tmux_send.go`, "harden prompt submit"). Before pressing
//! it, the pane must still run the process the text went to: a respawned pane
//! keeps its id but not its pid. The server and the pane id cannot change
//! under us, because the control client that sends is attached to that server
//! and tmux never reuses a pane id within one server.
//!
//! A session delivers one text at a time, in the order asked, so a second
//! paste never lands between the first and its Enter. Typing keeps its place
//! in that order: keys typed while a delivery is in flight or waiting go to
//! the pane after it, so they never become part of the submitted text.
//! A delivery whose waiter has gone before its text goes in is dropped
//! unsent, so one given up on (a deadline passed) never pastes late; one
//! whose text is going in finishes, and its waiter can tell which it was
//! ([`Delivering`]).
//!
//! A text that went in without its Enter is neither delivered nor refused:
//! the user must look before sending it again, so it is
//! [`NotSubmitted`], which a waiter can tell from a refusal.
//!
//! A pane that was just launched may not be ready for a paste (#242): a
//! paste before its program has asked for bracketed paste arrives as typed
//! lines, so each line break submits part of the text. A delivery asked to
//! wait first waits, up to its limit, until the pane's program has turned
//! bracketed paste on, its screen has been quiet for [`READY_QUIET`], and
//! nothing on it asks the user a question (a paste would answer it). A
//! pane that never gets there gets nothing, and its waiter hears
//! [`NotReady`]. Bracketed paste is the signal because it is what makes a
//! multi-line paste one paste: shells (bash, zsh, fish) and agent TUIs
//! (Claude Code, Codex) turn it on while they read a prompt, and a shell
//! turns it off while the command it started runs.
//!
//! That a shell is ready too is wrong for an agent's brief: a harness that
//! has exited leaves its shell reading a prompt, which would run the brief.
//! A brief therefore names the pane's first process, and goes in only while
//! that shell does not have the terminal; its waiter hears [`HarnessGone`].
//! So does any text that waits for a pane launched with a harness, such as
//! the words typed while it started.
//!
//! Keys a person types while such a text waits are for the harness too, from
//! whichever client they come. When it has gone they go nowhere, with the
//! rest of what is typed without a pause ([`TYPING_PAUSE`]), and each client
//! is told ([`Typist`]). Keys a command sent stay: it has reported them sent.
//!
//! Ctrl+C typed into a pane that a delivery still waits on gives that
//! delivery up, and what was typed since with it, so the user is never
//! locked out of a pane by a wait.
//!
//! After a lone Escape, bash takes the next byte as part of the same key,
//! however late it comes: a paste would lose the ESC it opens with and be
//! read as typed, and an Enter would not run the line. So where Escape was
//! the last key sent to a pane, what goes into bash follows a Ctrl+G, which
//! ends that key and keeps the line ([`end_escape`]).
//!
//! A program may also put a question up after it looked ready, as Codex
//! draws its composer first and its update menu over it later. So a delivery
//! that waited looks once more before its Enter, and withholds it.
//!
//! A send that presses Enter would answer a question that is open, in the
//! user's name. So every one looks before its text goes in, and before its
//! Enter as one that waited does; its waiter hears [`Asked`], with nothing
//! typed. An answer meant for the question does not look
//! ([`super::Engine::deliver_answer`]), and a person's keys never do.
//!
//! A text from an agent or from Ahjo itself would also be glued to what the
//! user has half written in the harness's composer, and its Enter would send
//! both. So that send looks for a draft too, before its text goes in, and its
//! waiter hears [`Drafted`]. It does not wait for the draft to go: keys typed
//! meanwhile would wait behind it, the draft's own Enter among them.

use std::collections::{HashSet, VecDeque};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use anyhow::{Result, bail};

use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use super::{LineReader, Pending, Start, send, shell_reads};
use crate::control::{self, PaneId};
use crate::waiting::harness::Harness;

/// How long a paste settles before Enter: CHROTE's proven delay.
pub(super) const SUBMIT_SETTLE: Duration = Duration::from_millis(1200);

/// How long a pane waited on must have written nothing before it counts as
/// ready: a program that has just turned bracketed paste on is still
/// drawing its first screen.
pub(super) const READY_QUIET: Duration = Duration::from_millis(800);

/// How long a brief's harness may take to show itself before the shell's
/// prompt means that it has gone. One already seen is not waited for. A
/// harness that is a shell function works in the shell itself at first, and
/// counts as gone if that is quiet for longer.
pub(super) const HARNESS_STARTS: Duration = Duration::from_secs(5);

/// How long a send waits to see a pane whose screen is not read yet, as one
/// nobody followed. Then it goes in unseen. It is well within the 5 s a
/// scheduled prompt has before it is withdrawn.
pub const SCREEN_WAIT: Duration = Duration::from_secs(3);

/// How long someone typing for a harness that has gone must stop before what
/// they type is for its shell: time to be told, and to stop.
pub(super) const TYPING_PAUSE: Duration = Duration::from_secs(2);

/// Why keys a person typed went nowhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Untaken {
    /// The harness they were for has gone.
    HarnessGone,
    /// They waited behind a text that someone else gave up with Ctrl+C.
    GivenUp,
    /// The terminal's server did not answer, and no more could wait for it.
    NoAnswer,
    /// tmux would not paste it: a mode such as copy mode takes the pane's
    /// input, or the pane takes none.
    Refused,
}

/// The client a person typed keys at, told when the keys go nowhere.
#[derive(Clone, Debug)]
pub struct Typist {
    /// The pane as the client knows it.
    pub pane: PaneId,
    /// Hears that pane's id and why.
    pub untaken: mpsc::UnboundedSender<(PaneId, Untaken)>,
}

impl Typist {
    /// Whether both are the same client.
    fn is(&self, other: &Typist) -> bool {
        self.untaken.same_channel(&other.untaken)
    }

    fn tell(&self, why: Untaken) {
        let _ = self.untaken.send((self.pane, why));
    }
}

/// A paste keeps its place among keys until tmux can put it in whole.
pub enum Typed {
    Keys(Vec<u8>),
    Paste(String),
}

impl Typed {
    pub(super) fn is_ctrl_c(&self) -> bool {
        matches!(self, Self::Keys(keys) if keys == &[0x03])
    }
}

/// Input for a pane. `by` is none for a command's, which has already
/// answered that they were sent.
pub(super) struct Input {
    pub pane: PaneId,
    pub data: Typed,
    pub by: Option<Typist>,
}

/// How a delivery paces itself: an agent's TUI needs its screen quiet
/// before a paste and a settled paste before Enter; a shell that was just
/// started for a launch needs neither, since its line editor reads the
/// moment it turns bracketed paste on and takes a paste and Enter in one
/// burst.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Pace {
    Agent,
    FreshShell,
}

impl Pace {
    fn quiet(self) -> Duration {
        match self {
            Pace::Agent => READY_QUIET,
            Pace::FreshShell => Duration::ZERO,
        }
    }

    fn settle(self) -> Duration {
        match self {
            Pace::Agent => SUBMIT_SETTLE,
            Pace::FreshShell => Duration::ZERO,
        }
    }
}

/// What became of a delivery.
#[derive(Debug)]
pub(super) enum Heard {
    /// tmux took the text, and the Enter if asked.
    Delivered,
    /// Nothing went in, or only the Enter of an empty text failed.
    Refused,
    /// The text was pasted and its Enter was not pressed.
    Pasted(Option<Withheld>),
    /// A tmux mode would intercept input before any text went in.
    Blocked(PaneInputBlocked),
    /// The pane asks this, which the Enter would answer: nothing went in.
    Asked(String),
    /// The user has something half written in the composer: nothing went in.
    Drafted,
    /// The pane never got ready for the paste: nothing went in.
    NotReady,
    /// The harness a brief was for has exited: nothing went in.
    HarnessGone,
}

/// tmux names its active pane mode, or reports that input is disabled.
#[derive(Debug)]
pub struct PaneInputBlocked(String);

impl std::fmt::Display for PaneInputBlocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0.as_str() {
            "input-disabled" => f.write_str("tmux pane input is disabled"),
            mode => write!(f, "tmux pane is in {mode}"),
        }
    }
}

impl std::error::Error for PaneInputBlocked {}

/// Why a pasted text did not get its Enter.
#[derive(Debug)]
pub(super) enum Withheld {
    Blocked(PaneInputBlocked),
    /// The screen asks `question` (empty when that is not on it), with the
    /// numbered option `marked`.
    Asks {
        question: String,
        marked: Option<String>,
    },
    HarnessGone,
}

impl std::fmt::Display for Withheld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Withheld::Blocked(blocker) => blocker.fmt(f),
            Withheld::Asks { question, .. } if question.is_empty() => {
                f.write_str("the pane asks something Enter would answer")
            }
            Withheld::Asks { question, .. } => {
                write!(
                    f,
                    "the pane asks something Enter would answer: {question:?}"
                )
            }
            Withheld::HarnessGone => f.write_str("the harness has exited to its shell"),
        }
    }
}

/// A paste may be in the pane and its submission has not been confirmed.
#[derive(Debug)]
pub struct NotSubmitted(Option<Withheld>);

impl std::fmt::Display for NotSubmitted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(why) = &self.0 {
            write!(
                f,
                "the text is in the pane, unsent: Ahjo withheld Enter because {why}"
            )?;
        } else {
            f.write_str("the text may be in the pane and submission could not be confirmed")?;
        }
        f.write_str(". Inspect the pane before sending again")
    }
}

impl std::error::Error for NotSubmitted {}

// Keep the guard and the diagnostic read on the same tmux format.
pub(super) const INPUT_BLOCKER: &str =
    "#{?pane_input_off,input-disabled,#{?pane_in_mode,#{?pane_mode,#{pane_mode},pane-mode},}}";

fn guarded_input(pane: PaneId, pid: Option<&str>, command: &str) -> String {
    let available = format!("#{{==:{INPUT_BLOCKER},}}");
    let condition = match pid {
        Some(pid) => format!("#{{&&:{available},#{{==:#{{pane_pid}},{pid}}}}}"),
        None => available,
    };
    format!(
        "if-shell -F -t %{pane} '{condition}' '{command}' 'display-message -p -t %{pane} \"#{{?{INPUT_BLOCKER},blocked:{INPUT_BLOCKER},target-changed}}\"'"
    )
}

/// `text` with nothing in it that a program would take as the end of the
/// paste, or in a bracketed paste as a key; a program that did not ask for
/// one still gets each line break as Enter. A carriage return ends a line,
/// as a line feed does. Other control characters but tab are shown as
/// `cat -v` shows them (`^[`), not left out, so that a reader sees what was
/// there; tmux 3.8 does the same with most of them, 3.6 with none.
fn shown(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for c in text.replace("\r\n", "\n").chars() {
        match c {
            '\n' | '\t' => shown.push(c),
            '\r' => shown.push('\n'),
            '\0'..='\x1f' | '\x7f' => shown.extend(['^', caret(c)]),
            '\u{80}'..='\u{9f}' => shown.extend(['M', '-', '^', caret(c)]),
            _ => shown.push(c),
        }
    }
    shown
}

/// The letter that stands for a control character after `^`.
fn caret(c: char) -> char {
    char::from((c as u8 & 0x7f) ^ 0x40)
}

/// Presses Ctrl+G if tmux names the pane bash. Only bash: agents and editors
/// bind the key. tmux also says bash of a script that waits for an agent it
/// started, so this is asked only where [`shell_reads`]; that is false off
/// Linux, where the Escape stays. A bash script in its own `read` looks like a
/// prompt and gets the key too. Either branch answers once.
fn end_escape(pane: PaneId) -> String {
    let bash = "#{==:#{pane_current_command},bash}";
    format!(
        "if-shell -F -t %{pane} '#{{&&:#{{==:{INPUT_BLOCKER},}},{bash}}}' 'send-keys -t %{pane} C-g' 'display-message -p other'"
    )
}

/// Whether bash waits for the rest of a key after `data`, given whether it
/// did before: a second Escape ends the first.
fn leaves_escape(data: &[u8], before: bool) -> bool {
    let escapes = data.iter().rev().take_while(|byte| **byte == 0x1b).count();
    (escapes % 2 == 1) != (before && escapes == data.len())
}

/// The error of a delivery that waited for its pane to get ready for a
/// paste, which did not in time or asks the user something. Nothing
/// was pasted, but the pane is not as the sender expected: look at it
/// before sending again.
#[derive(Debug)]
pub struct NotReady;

impl std::fmt::Display for NotReady {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the pane did not get ready for a paste; nothing was pasted")
    }
}

impl std::error::Error for NotReady {}

/// The error of a send whose Enter would answer what the pane asks (empty
/// when the question is not on its screen). Nothing went in.
#[derive(Debug)]
pub struct Asked(String);

impl std::fmt::Display for Asked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("nothing was sent: the pane asks something Enter would answer")?;
        if !self.0.is_empty() {
            write!(f, ": {:?}", self.0)?;
        }
        f.write_str(". It needs its own answer first")
    }
}

impl std::error::Error for Asked {}

/// The error of a send that found something the user has half written in the
/// composer, which its Enter would have sent too. Nothing went in.
#[derive(Debug)]
pub struct Drafted;

impl std::fmt::Display for Drafted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "nothing was sent: a half-written message is in the composer, and Enter would send \
             it too. Leave it to the user, and send again once it is gone",
        )
    }
}

impl std::error::Error for Drafted {}

/// The error of a brief whose harness exited before it went in, or of a send
/// for an agent alone that found none. Nothing was pasted.
#[derive(Debug)]
pub struct HarnessGone;

impl std::fmt::Display for HarnessGone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("no coding agent runs in the pane now; nothing was pasted")
    }
}

impl std::error::Error for HarnessGone {}

/// What a delivery waiting on its pane saw when it looked.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Readiness {
    /// Bracketed paste is on, and the screen asks nothing.
    Ready,
    /// The screen asks the user this; a paste would answer it.
    Asking(String),
    /// The user has something half written in its composer.
    Drafted,
    /// It is the shell that reads, where a harness should.
    Shell,
    /// Bracketed paste is off.
    NotYet,
    /// Its screen has not been read yet.
    Unread,
    /// The pane is gone.
    Gone,
}

/// A text to deliver. `done` hears whether tmux took the text, and pressed
/// Enter if asked, against the pane it was meant for.
pub(super) struct Delivery {
    pub pane: PaneId,
    pub text: String,
    pub enter: bool,
    /// Wait up to this long for the pane to get ready for a paste.
    pub ready: Option<Duration>,
    /// Do not wait, but let nothing in where the screen asks something.
    pub looks: bool,
    /// Let nothing in either where this harness's composer holds a draft.
    pub spares: Option<Harness>,
    /// For a harness's text, the pane's first process: the shell it runs in.
    /// With `looks` the harness runs already.
    pub shell: Option<String>,
    pub pace: Pace,
    pub done: oneshot::Sender<Heard>,
    /// [`WAITING`], then [`STARTED`] when its text goes in or [`WITHDRAWN`]
    /// if its waiter gives up first: whichever happens first holds.
    pub turn: Arc<AtomicU8>,
}

const WAITING: u8 = 0;
const STARTED: u8 = 1;
const WITHDRAWN: u8 = 2;

/// Whether a delivery's text may go in: its waiter had not given up.
fn starts(turn: &AtomicU8) -> bool {
    turn.compare_exchange(WAITING, STARTED, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
}

impl Delivery {
    /// A delivery and what its waiter holds.
    pub fn new(
        pane: PaneId,
        text: String,
        enter: bool,
        ready: Option<Duration>,
    ) -> (Delivery, Delivering) {
        Delivery::paced(pane, text, enter, ready, Pace::Agent)
    }

    /// A delivery into a shell just started for a launch: it waits up to
    /// `wait` for the shell's line editor, then pastes and submits at once.
    pub fn into_fresh_shell(pane: PaneId, text: String, wait: Duration) -> (Delivery, Delivering) {
        Delivery::paced(pane, text, true, Some(wait), Pace::FreshShell)
    }

    /// A text for the harness started in the shell `shell` (its pid).
    pub fn for_harness(
        pane: PaneId,
        text: String,
        enter: bool,
        wait: Duration,
        shell: String,
    ) -> (Delivery, Delivering) {
        let (mut delivery, delivering) = Delivery::new(pane, text, enter, Some(wait));
        delivery.shell = Some(shell);
        (delivery, delivering)
    }

    fn paced(
        pane: PaneId,
        text: String,
        enter: bool,
        ready: Option<Duration>,
        pace: Pace,
    ) -> (Delivery, Delivering) {
        let (done, heard) = oneshot::channel();
        let turn = Arc::new(AtomicU8::new(WAITING));
        let delivering = Delivering {
            heard,
            turn: turn.clone(),
            then: None,
        };
        (
            Delivery {
                pane,
                text,
                enter,
                ready,
                looks: false,
                spares: None,
                shell: None,
                pace,
                done,
                turn,
            },
            delivering,
        )
    }
}

/// A queued delivery's outcome: whether tmux took the text, and pressed
/// Enter if asked, against the pane it was meant for. Dropping it before
/// the text goes in withdraws the delivery.
pub struct Delivering {
    heard: oneshot::Receiver<Heard>,
    turn: Arc<AtomicU8>,
    /// What to do once it went in.
    then: Option<Box<dyn FnOnce() + Send + Sync>>,
}

impl Delivering {
    /// This delivery, with `then` done when it is heard to have gone in.
    pub fn then(mut self, then: impl FnOnce() + Send + Sync + 'static) -> Delivering {
        self.then = Some(Box::new(then));
        self
    }

    /// A delivery already over, taken or refused: what a stand-in for the
    /// engine answers, so its callers can be tested without a pane.
    pub fn settled(delivered: bool) -> Delivering {
        let (done, heard) = oneshot::channel();
        let _ = done.send(if delivered {
            Heard::Delivered
        } else {
            Heard::Refused
        });
        Delivering {
            heard,
            turn: Arc::new(AtomicU8::new(STARTED)),
            then: None,
        }
    }

    /// Whether tmux has been asked yet.
    pub fn started(&self) -> bool {
        self.turn.load(Ordering::Acquire) == STARTED
    }

    /// Withdraws the delivery if its text is not going in yet, as while it
    /// waits for its pane to get ready: true if it will never be sent, false
    /// if it has started and runs to its end.
    pub fn withdraw(&self) -> bool {
        match self
            .turn
            .compare_exchange(WAITING, WITHDRAWN, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => true,
            Err(now) => now == WITHDRAWN,
        }
    }
}

impl Drop for Delivering {
    fn drop(&mut self) {
        self.withdraw();
    }
}

impl Future for Delivering {
    type Output = Result<()>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        Pin::new(&mut self.heard).poll(cx).map(|heard| match heard {
            Ok(Heard::Delivered) => {
                if let Some(then) = self.then.take() {
                    then();
                }
                Ok(())
            }
            Ok(Heard::Refused) => bail!("tmux refused the text"),
            Ok(Heard::Pasted(why)) => Err(NotSubmitted(why).into()),
            Ok(Heard::Blocked(blocker)) => {
                Err(anyhow::Error::new(blocker).context(
                    "no input was sent. Inspect the pane and let the user leave the mode or restore input",
                ))
            }
            Ok(Heard::Asked(question)) => Err(Asked(question).into()),
            Ok(Heard::Drafted) => Err(Drafted.into()),
            Ok(Heard::NotReady) => Err(NotReady.into()),
            Ok(Heard::HarnessGone) => Err(HarnessGone.into()),
            Err(_) => bail!("the connection to the session has ended"),
        })
    }
}

/// What a command of a delivery was, so its reply can be handled.
pub(super) enum Step {
    /// The pane's pid before the paste.
    Pid,
    /// Loading and pasting the buffer.
    Paste,
    /// The tmux guard and its selected branch each reply in control mode.
    Guard,
    GuardResult,
    /// The pane's pid, to see what an Escape was left with.
    Escaped,
    /// The Ctrl+G, if it is bash; its branch replies too.
    EndEscape,
    Submit,
}

enum Phase {
    /// Waiting for the pane to get ready for the paste, until `deadline`.
    /// The pane last wrote at `quiet_since`; the next look is at `check`.
    Readying {
        deadline: Instant,
        quiet_since: Instant,
        check: Instant,
    },
    /// Finding out what reads the pane, after a lone Escape.
    Escaped,
    Pasting,
    /// Waiting until then to press Enter.
    Settling(Instant),
    Submitting,
}

struct Current {
    pane: PaneId,
    text: String,
    enter: bool,
    /// It waits, or waited, for its pane to get ready, from then on.
    waited: Option<Instant>,
    /// See [`Delivery::looks`].
    looks: bool,
    /// See [`Delivery::spares`].
    spares: Option<Harness>,
    /// See [`Delivery::shell`].
    shell: Option<String>,
    /// A brief's harness has been seen reading.
    harness_seen: bool,
    pace: Pace,
    done: oneshot::Sender<Heard>,
    /// Who pasted it, for a person's own paste: nobody waits on `done`.
    by: Option<Typist>,
    /// See [`Delivery::turn`].
    turn: Arc<AtomicU8>,
    phase: Phase,
    /// Replies still to come in this phase.
    outstanding: usize,
    pid: Option<String>,
    failed: bool,
    /// Text was asked to be pasted and tmux took it.
    pasting: bool,
    paste_failed: bool,
    blocked: Option<PaneInputBlocked>,
}

impl Current {
    /// How long its pane must have written nothing before the paste.
    fn quiet(&self) -> Duration {
        match self.looks {
            true => Duration::ZERO,
            false => self.pace.quiet(),
        }
    }

    fn heard(&mut self) -> Heard {
        if !self.failed {
            Heard::Delivered
        } else if self.pasting && !self.paste_failed {
            Heard::Pasted(self.blocked.take().map(Withheld::Blocked))
        } else if let Some(blocker) = self.blocked.take() {
            Heard::Blocked(blocker)
        } else {
            Heard::Refused
        }
    }

    /// Sends the text, or just Enter for an empty one. After a lone
    /// Escape it first asks what reads the pane.
    fn begin(
        &mut self,
        session: &str,
        has_pane_modes: bool,
        escaped: &mut HashSet<PaneId>,
        out: &mut String,
        pending: &mut VecDeque<Pending>,
    ) {
        if escaped.remove(&self.pane) && has_pane_modes {
            self.phase = Phase::Escaped;
            self.outstanding = 1;
            let step = Pending::Delivery(Step::Escaped);
            send(out, pending, pid_command(self.pane), step);
        } else {
            self.put_in(session, has_pane_modes, false, out, pending);
        }
    }

    fn put_in(
        &mut self,
        session: &str,
        has_pane_modes: bool,
        ends_escape: bool,
        out: &mut String,
        pending: &mut VecDeque<Pending>,
    ) {
        if !self.text.is_empty() {
            self.paste(session, has_pane_modes, ends_escape, out, pending);
            return;
        }
        // Nothing pasted, so nothing to settle.
        self.phase = Phase::Submitting;
        self.outstanding = 1;
        let pane = self.pane;
        if ends_escape {
            self.outstanding += 1;
            let step = Pending::Delivery(Step::EndEscape);
            send(out, pending, end_escape(pane), step);
        }
        let enter = format!("send-keys -t %{pane} Enter");
        let (command, step) = if has_pane_modes {
            (guarded_input(pane, None, &enter), Step::Guard)
        } else {
            (enter, Step::Submit)
        };
        send(out, pending, command, Pending::Delivery(step));
    }

    /// Asks tmux for the pane's pid and to paste the text, from the
    /// session's own buffer, so sessions delivering at once never paste
    /// each other's text.
    fn paste(
        &mut self,
        session: &str,
        has_pane_modes: bool,
        ends_escape: bool,
        out: &mut String,
        pending: &mut VecDeque<Pending>,
    ) {
        let pane = self.pane;
        let buffer = buffer_name(session);
        let paste = format!("paste-buffer -p -d -b {buffer} -t %{pane}");
        let paste = if has_pane_modes {
            (guarded_input(pane, None, &paste), Step::Guard)
        } else {
            (paste, Step::Paste)
        };
        let mut steps = vec![
            (pid_command(pane), Step::Pid),
            (
                format!(
                    "set-buffer -b {buffer} -- {}",
                    control::quote(&shown(&self.text))
                ),
                Step::Paste,
            ),
        ];
        if ends_escape {
            steps.push((end_escape(pane), Step::EndEscape));
        }
        steps.push(paste);
        self.phase = Phase::Pasting;
        self.pasting = true;
        self.outstanding = steps.len();
        for (command, step) in steps {
            send(out, pending, command, Pending::Delivery(step));
        }
    }
}

/// What waits its turn behind the delivery in flight.
enum Queued {
    Delivery(Delivery),
    /// Keys typed into a pane, held so they keep their place.
    Input(Input),
}

/// A pane some of whose keys went nowhere, as its harness has gone or its
/// server did not answer, while someone may still be typing the rest.
pub(super) struct Left {
    pane: PaneId,
    why: Untaken,
    /// Until when what a client not in `typing` types goes nowhere too.
    until: Instant,
    typing: Vec<Typing>,
}

/// A client that has typed since.
struct Typing {
    by: Typist,
    until: Instant,
    /// When it was last told.
    told: Instant,
}

impl Left {
    /// No key of a pane went nowhere yet, at `now`, for want of an answer.
    pub fn unanswered(pane: PaneId, now: Instant) -> Left {
        Left {
            pane,
            why: Untaken::NoAnswer,
            until: now,
            typing: vec![],
        }
    }

    /// Keys of `by` went nowhere at `now`: it is told, and what it types on
    /// goes nowhere too ([`Left::takes`]).
    pub fn refuse(&mut self, by: &Typist, now: Instant) {
        self.typing.retain(|typing| !typing.by.is(by));
        self.typing.push(Typing {
            by: by.clone(),
            until: now + TYPING_PAUSE,
            told: now,
        });
        by.tell(self.why);
    }

    /// Whether whoever typed there has paused since.
    pub fn is_over(&self, now: Instant) -> bool {
        self.typing.iter().all(|typing| typing.until <= now)
    }

    /// Whether what `by` types at `now` belongs to what went nowhere, and
    /// goes there too. It hears so, again after each [`TYPING_PAUSE`] it
    /// types on.
    pub fn takes(&mut self, by: &Typist, is_ctrl_c: bool, now: Instant) -> bool {
        let known = (self.typing.iter_mut()).find(|typing| typing.by.is(by));
        let until = known.as_ref().map_or(self.until, |typing| typing.until);
        let takes = !is_ctrl_c && now < until;
        // After Ctrl+C or a pause what it types is a new line.
        let until = if takes { now + TYPING_PAUSE } else { now };
        let tells = match known {
            Some(typing) => {
                typing.until = until;
                let tells = takes && now >= typing.told + TYPING_PAUSE;
                if tells {
                    typing.told = now;
                }
                tells
            }
            None => {
                let by = by.clone();
                let told = now;
                self.typing.push(Typing { by, until, told });
                takes
            }
        };
        if tells {
            by.tell(self.why);
        }
        takes
    }
}

/// A session's deliveries: the one in flight and what waits its turn.
#[derive(Default)]
pub(super) struct Deliveries {
    has_pane_modes: bool,
    queue: VecDeque<Queued>,
    current: Option<Current>,
    left: Option<Left>,
    start: Start,
    /// The panes whose last key from us was a lone Escape.
    escaped: HashSet<PaneId>,
}

impl Deliveries {
    pub fn new(has_pane_modes: bool, start: Start) -> Self {
        let mut new = Self::default();
        new.has_pane_modes = has_pane_modes;
        new.start = start;
        new
    }

    /// Queues a delivery, and starts it if none is in flight.
    pub fn push(
        &mut self,
        session: &str,
        delivery: Delivery,
        out: &mut String,
        pending: &mut VecDeque<Pending>,
    ) {
        self.queue.push_back(Queued::Delivery(delivery));
        if self.current.is_none() {
            self.start_next(session, out, pending);
        }
    }

    /// Keys typed into a pane at `now`: sent now when no delivery is in
    /// flight or waiting, else after them, in the order they came. Ctrl+C
    /// gives up a delivery that waits for the pane to get ready.
    pub fn input(
        &mut self,
        session: &str,
        input: Input,
        now: Instant,
        out: &mut String,
        pending: &mut VecDeque<Pending>,
    ) {
        let pane = input.pane;
        let is_ctrl_c = input.data.is_ctrl_c();
        if let Some(by) = &input.by
            && let Some(left) = self.left.as_mut().filter(|left| left.pane == pane)
            && left.takes(by, is_ctrl_c, now)
        {
            return;
        }
        // A launch's own command line is not given up: its caller would
        // blame the shell.
        let stops = is_ctrl_c
            && self.readying().is_some_and(|(at, _)| at == pane)
            && self.current.as_ref().is_some_and(|c| c.pace == Pace::Agent);
        if stops {
            // Who pressed it knows; anyone else who typed here is told.
            let mut told: Vec<Typist> = input.by.iter().cloned().collect();
            for by in self.take_typed(pane) {
                if !told.iter().any(|told| told.is(&by)) {
                    by.tell(Untaken::GivenUp);
                    told.push(by);
                }
            }
        }
        self.queue.push_back(Queued::Input(input));
        if stops {
            let current = self.current.take().expect("a delivery in flight");
            let _ = current.done.send(Heard::NotReady);
        }
        if self.current.is_none() {
            self.start_next(session, out, pending);
        }
    }

    fn send_keys(
        &mut self,
        pane: PaneId,
        data: &[u8],
        out: &mut String,
        pending: &mut VecDeque<Pending>,
    ) {
        if leaves_escape(data, self.escaped.contains(&pane)) {
            self.escaped.insert(pane);
        } else {
            self.escaped.remove(&pane);
        }
        let keys = control::send_keys_hex(pane, data);
        send(out, pending, keys, Pending::Input);
    }

    /// Takes the keys that people typed into `pane` out of the queue, and
    /// gives who typed them.
    fn take_typed(&mut self, pane: PaneId) -> Vec<Typist> {
        let mut by = vec![];
        self.queue.retain(|queued| match queued {
            Queued::Input(input) if input.pane == pane => {
                by.extend(input.by.clone());
                input.by.is_none()
            }
            _ => true,
        });
        by
    }

    /// The harness in `pane` had gone by `now`: what people typed for it goes
    /// nowhere, and so does what they go on typing.
    fn harness_gone(&mut self, pane: PaneId, now: Instant) {
        let mut left = Left {
            pane,
            why: Untaken::HarnessGone,
            until: now + TYPING_PAUSE,
            typing: vec![],
        };
        for by in self.take_typed(pane) {
            left.takes(&by, false, now);
        }
        self.left = Some(left);
    }

    /// When Enter is due, while a paste settles.
    pub fn due(&self) -> Option<Instant> {
        match self.current.as_ref()?.phase {
            Phase::Settling(at) => Some(at),
            _ => None,
        }
    }

    /// The pane whose Enter is due and is to be looked at first: that of a
    /// delivery that waited for its pane to get ready, or looked at it.
    pub fn submitting(&self) -> Option<PaneId> {
        let current = self.current.as_ref()?;
        let looks = current.waited.is_some() && current.pace == Pace::Agent;
        (looks && matches!(current.phase, Phase::Settling(_))).then_some(current.pane)
    }

    /// Whether the delivery in flight is for a harness ([`Delivery::shell`])
    /// and the shell that one ran in reads the terminal instead, as it does
    /// when none was ever started.
    pub fn shell_reads(&self) -> bool {
        let Some(current) = &self.current else {
            return false;
        };
        let start = self.start.lock().unwrap();
        let reader = start.readers.get(&current.pane);
        (current.shell.as_deref()).is_some_and(|shell| {
            // Where the shell is known its harness may have come up all the
            // same: tmux took the Enter and its answer was lost.
            // An agent someone started since a failed launch counts as one.
            let failed = start.failed && !current.looks;
            shell_reads(shell) || reader.map_or(failed, |reader| reader.reads(shell))
        })
    }

    /// The pane a delivery waits on to get ready, and when to look at it.
    pub fn readying(&self) -> Option<(PaneId, Instant)> {
        let current = self.current.as_ref()?;
        match current.phase {
            Phase::Readying { check, .. } => Some((current.pane, check)),
            _ => None,
        }
    }

    /// The harness whose composer the delivery in flight looks at for a draft.
    pub fn spares(&self) -> Option<Harness> {
        self.current.as_ref()?.spares
    }

    /// `pane` wrote at `now`: if a delivery waits on it, it is not quiet.
    pub fn heard_output(&mut self, pane: PaneId, now: Instant) {
        let Some(current) = self.current.as_mut().filter(|c| c.pane == pane) else {
            return;
        };
        let quiet = current.quiet();
        if let Phase::Readying {
            deadline,
            quiet_since,
            check,
        } = &mut current.phase
        {
            *quiet_since = now;
            *check = (now + quiet).min(*deadline);
        }
    }

    /// tmux answered at `now`, maybe with the screen that a send waits to see.
    pub fn heard_reply(&mut self, now: Instant) {
        if let Some(current) = self.current.as_mut().filter(|current| current.looks)
            && let Phase::Readying { check, .. } = &mut current.phase
        {
            *check = now;
        }
    }

    /// The pane waited on looked like `readiness` at `now`: paste once it is
    /// ready and has been quiet, give up when it asks a question or the
    /// time is up, or look again later.
    pub fn looked(
        &mut self,
        session: &str,
        readiness: Readiness,
        now: Instant,
        out: &mut String,
        pending: &mut VecDeque<Pending>,
    ) {
        let Some(current) = self.current.as_mut() else {
            return;
        };
        let Phase::Readying {
            deadline,
            quiet_since,
            ..
        } = current.phase
        else {
            return;
        };
        let quiet_for = current.quiet();
        let quiet = now >= quiet_since + quiet_for;
        current.harness_seen |= matches!(readiness, Readiness::Ready | Readiness::Asking(_));
        // A harness still to come may be slow to take the terminal.
        let shows_by = (!current.harness_seen)
            .then(|| current.waited.unwrap_or(now) + HARNESS_STARTS)
            .filter(|by| readiness == Readiness::Shell && *by > now);
        let readiness = match readiness {
            // It asks no more of its pane than that it asks nothing.
            Readiness::NotYet if current.looks => Readiness::Ready,
            // A screen that cannot be read holds nothing back.
            Readiness::Unread if current.looks && now >= deadline => Readiness::Ready,
            readiness => readiness,
        };
        let heard = match readiness {
            Readiness::Gone => Heard::Refused,
            Readiness::Asking(question) if current.looks => Heard::Asked(question),
            Readiness::Drafted => Heard::Drafted,
            Readiness::Ready if quiet && starts(&current.turn) => {
                current.begin(
                    session,
                    self.has_pane_modes,
                    &mut self.escaped,
                    out,
                    pending,
                );
                return;
            }
            // Its waiter gave up meanwhile, and hears nothing.
            Readiness::Ready if quiet => Heard::NotReady,
            Readiness::Asking(_) if quiet => Heard::NotReady,
            Readiness::Shell if quiet && shows_by.is_none() => Heard::HarnessGone,
            _ if now >= deadline => Heard::NotReady,
            _ => {
                // Only output changes what the pane shows, and output looks
                // again sooner.
                let next = if quiet {
                    shows_by.unwrap_or(deadline).min(deadline)
                } else {
                    (quiet_since + quiet_for).min(deadline)
                };
                current.phase = Phase::Readying {
                    deadline,
                    quiet_since,
                    check: next,
                };
                return;
            }
        };
        let current = self.current.take().expect("a delivery in flight");
        if matches!(heard, Heard::HarnessGone) {
            self.harness_gone(current.pane, now);
        }
        let _ = current.done.send(heard);
        self.start_next(session, out, pending);
    }

    /// The paste has settled: checks the pane, then presses Enter, unless
    /// what the pane shows now withholds it ([`Deliveries::submitting`]).
    pub fn settled(
        &mut self,
        session: &str,
        withheld: Option<Withheld>,
        out: &mut String,
        pending: &mut VecDeque<Pending>,
    ) {
        let Some(current) = self.current.as_mut() else {
            return;
        };
        if !matches!(current.phase, Phase::Settling(_)) {
            return;
        }
        // The text itself, in the composer now, may read as a menu.
        let own = |why: &Withheld| {
            matches!(why, Withheld::Asks { marked: Some(marked), .. }
                if crate::waiting::starts_with_option(&current.text, marked))
        };
        if let Some(why) = withheld.filter(|why| !own(why)) {
            let current = self.current.take().expect("a delivery in flight");
            if matches!(why, Withheld::HarnessGone) {
                self.harness_gone(current.pane, Instant::now());
            }
            let _ = current.done.send(Heard::Pasted(Some(why)));
            self.start_next(session, out, pending);
            return;
        }
        current.phase = Phase::Submitting;
        current.outstanding = 1;
        let Some(pid) = current
            .pid
            .as_deref()
            .filter(|pid| pid.bytes().all(|b| b.is_ascii_digit()) && !pid.is_empty())
        else {
            current.failed = true;
            current.outstanding = 0;
            return;
        };
        let pane = current.pane;
        let enter = format!("send-keys -t %{pane} Enter");
        let command = if self.has_pane_modes {
            guarded_input(pane, Some(pid), &enter)
        } else {
            format!(
                "if-shell -F -t %{pane} '#{{==:#{{pane_pid}},{pid}}}' '{enter}' 'display-message -p target-changed'"
            )
        };
        send(out, pending, command, Pending::Delivery(Step::Guard));
    }

    /// Handles the reply to a delivery's command. Returns the pane when
    /// that reply finished a delivery that went in whole.
    pub fn replied(
        &mut self,
        session: &str,
        step: Step,
        ok: bool,
        lines: &[String],
        out: &mut String,
        pending: &mut VecDeque<Pending>,
    ) -> Option<PaneId> {
        let current = self.current.as_mut()?;
        current.failed |= !ok;
        current.outstanding -= 1;
        match step {
            Step::Pid => {
                current.pid = lines.first().cloned().filter(|_| ok);
                // Its Enter waits for this reply, so its shell still reads.
                if current.pace == Pace::FreshShell
                    && let Some(reader) = current.pid.as_deref().and_then(LineReader::now)
                {
                    (self.start.lock().unwrap().readers).insert(current.pane, reader);
                }
            }
            Step::Guard if ok => {
                current.outstanding += 1;
                pending.push_front(Pending::Delivery(Step::GuardResult));
            }
            Step::Guard | Step::GuardResult => {
                if let Some(reason) = lines.first().and_then(|line| line.strip_prefix("blocked:")) {
                    current.blocked = Some(PaneInputBlocked(reason.to_owned()));
                }
                let branch_failed = !ok || !lines.is_empty();
                current.failed |= branch_failed;
                if branch_failed && matches!(current.phase, Phase::Pasting) {
                    current.paste_failed = true;
                    // A refusal leaves our named buffer behind. Remove only that buffer.
                    let buffer = buffer_name(session);
                    send(
                        out,
                        pending,
                        format!("delete-buffer -b {buffer}"),
                        Pending::Input,
                    );
                }
            }
            Step::Escaped if ok => {
                if self.shell_reads() {
                    // It left since the last look; its shell has the Escape still.
                    let current = self.current.take().expect("a delivery in flight");
                    self.escaped.insert(current.pane);
                    self.harness_gone(current.pane, Instant::now());
                    let _ = current.done.send(Heard::HarnessGone);
                    self.start_next(session, out, pending);
                    return None;
                }
                let reads = lines.first().is_some_and(|pid| shell_reads(pid));
                let current = self.current.as_mut().expect("a delivery in flight");
                current.put_in(session, self.has_pane_modes, reads, out, pending);
                return None;
            }
            Step::Escaped => {}
            // What its branch answers comes next, and says nothing.
            Step::EndEscape if ok => pending.push_front(Pending::Input),
            Step::EndEscape => {}
            Step::Paste => current.paste_failed |= !ok,
            Step::Submit => {}
        }
        if current.outstanding > 0 {
            return None;
        }
        if matches!(current.phase, Phase::Pasting) && current.enter && !current.failed {
            if !current
                .pid
                .as_ref()
                .is_some_and(|pid| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()))
            {
                current.failed = true;
            } else {
                current.phase = Phase::Settling(Instant::now() + current.pace.settle());
                return None;
            }
        }
        let mut current = self.current.take().expect("a delivery in flight");
        let heard = current.heard();
        let went_in = matches!(heard, Heard::Delivered).then_some(current.pane);
        if went_in.is_none()
            && let Some(by) = &current.by
        {
            by.tell(Untaken::Refused);
        }
        let _ = current.done.send(heard);
        self.start_next(session, out, pending);
        went_in
    }

    fn start_next(&mut self, session: &str, out: &mut String, pending: &mut VecDeque<Pending>) {
        while let Some(next) = self.queue.pop_front() {
            // Keep the receipt until the paste starts. Dropping it earlier
            // would withdraw the paste before its turn.
            let _receipt;
            let mut pasted_by = None;
            let delivery = match next {
                Queued::Delivery(delivery) => delivery,
                Queued::Input(Input {
                    pane,
                    data: Typed::Paste(text),
                    by,
                    ..
                }) => {
                    if text.is_empty() {
                        continue;
                    }
                    pasted_by = by;
                    let delivery;
                    (delivery, _receipt) = Delivery::new(pane, text, false, None);
                    delivery
                }
                Queued::Input(Input {
                    pane,
                    data: Typed::Keys(data),
                    ..
                }) => {
                    self.send_keys(pane, &data, out, pending);
                    continue;
                }
            };
            let Delivery {
                pane,
                text,
                enter,
                ready,
                looks,
                spares,
                shell,
                pace,
                done,
                turn,
            } = delivery;
            // One that waits for its pane can be withdrawn until then.
            let waits = match looks {
                true => Some(SCREEN_WAIT),
                false => ready.filter(|_| !text.is_empty()),
            };
            let is_withdrawn = match waits {
                Some(_) => turn.load(Ordering::Acquire) == WITHDRAWN,
                None => !starts(&turn),
            };
            if is_withdrawn {
                // Its waiter gave up before its text went in: never sent.
                continue;
            }
            if text.is_empty() && !enter {
                let _ = done.send(Heard::Delivered);
                continue;
            }
            let mut current = Current {
                pane,
                text,
                enter,
                waited: None,
                looks,
                spares,
                shell,
                // An agent that runs already is not waited for.
                harness_seen: looks,
                pace,
                done,
                by: pasted_by,
                turn,
                phase: Phase::Pasting,
                outstanding: 0,
                pid: None,
                failed: false,
                pasting: false,
                paste_failed: false,
                blocked: None,
            };
            if let Some(wait) = waits {
                let now = Instant::now();
                current.waited = Some(now);
                current.phase = Phase::Readying {
                    deadline: now + wait,
                    quiet_since: now,
                    check: now + current.quiet().min(wait),
                };
            } else {
                let modes = self.has_pane_modes;
                current.begin(session, modes, &mut self.escaped, out, pending);
            }
            self.current = Some(current);
            return;
        }
    }
}

/// The session's engine went (the node stopping, its server gone) with a
/// delivery in flight: once its paste was asked for, the text may be in
/// the pane, so its waiter hears it pasted unsubmitted, not refused. Those
/// still queued, or waiting for their pane to get ready, were never sent.
impl Drop for Deliveries {
    fn drop(&mut self) {
        if let Some(current) = self.current.take() {
            let heard = if current.pasting && !current.paste_failed {
                Heard::Pasted(None)
            } else {
                Heard::Refused
            };
            let _ = current.done.send(heard);
        }
    }
}

fn buffer_name(session: &str) -> String {
    format!("ahjo-send-{}", session.trim_start_matches('$'))
}

fn pid_command(pane: PaneId) -> String {
    format!("display-message -p -t %{pane} '#{{pane_pid}}'")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn what_follows_a_delivery_is_done_only_once_it_went_in() {
        for delivered in [true, false] {
            let done = Arc::new(AtomicU8::new(0));
            let count = done.clone();
            let delivering = Delivering::settled(delivered).then(move || {
                count.fetch_add(1, Ordering::SeqCst);
            });
            assert_eq!(done.load(Ordering::SeqCst), 0, "not before it is heard");
            assert_eq!(delivering.await.is_ok(), delivered);
            assert_eq!(done.load(Ordering::SeqCst), u8::from(delivered));
        }
    }

    #[test]
    fn guarded_submit_queues_branch_reply_before_later_commands() {
        let (delivery, result) = Delivery::new(4, "hello".into(), true, None);
        let mut deliveries = Deliveries::default();
        let mut out = String::new();
        let mut pending = VecDeque::new();
        deliveries.push("$1", delivery, &mut out, &mut pending);
        pending.clear();
        deliveries.replied(
            "$1",
            Step::Pid,
            true,
            &["123".into()],
            &mut out,
            &mut pending,
        );
        deliveries.replied("$1", Step::Paste, true, &[], &mut out, &mut pending);
        deliveries.replied("$1", Step::Paste, true, &[], &mut out, &mut pending);
        out.clear();
        deliveries.settled("$1", None, &mut out, &mut pending);
        assert!(out.contains("if-shell -F -t %4 '#{==:#{pane_pid},123}' 'send-keys -t %4 Enter'"));
        pending.pop_front();
        pending.push_back(Pending::Activity);
        deliveries.replied("$1", Step::Guard, true, &[], &mut out, &mut pending);
        assert!(matches!(
            pending.pop_front(),
            Some(Pending::Delivery(Step::GuardResult))
        ));
        deliveries.replied(
            "$1",
            Step::GuardResult,
            true,
            &["target-changed".into()],
            &mut out,
            &mut pending,
        );
        let error = futures_block(result).unwrap_err();
        assert!(error.is::<NotSubmitted>(), "pasted, not submitted: {error}");
        assert!(matches!(pending.pop_front(), Some(Pending::Activity)));
    }

    #[test]
    fn only_an_escape_that_nothing_followed_is_left() {
        for (data, before, left) in [
            (&b"\x1b"[..], false, true),
            (b"\x1b", true, false),
            (b"\x1b\x1b", false, false),
            (b"x\x1b", true, true),
            (b"\x1b[A", false, false),
            (b"x", true, false),
        ] {
            assert_eq!(leaves_escape(data, before), left, "{data:?} {before}");
        }
    }

    /// A paste tmux refused put nothing in the pane: refused, not unknown.
    #[test]
    fn a_refused_paste_is_a_refusal_not_an_unknown() {
        let (delivery, result) = Delivery::new(4, "hello".into(), true, None);
        let mut deliveries = Deliveries::default();
        let mut out = String::new();
        let mut pending = VecDeque::new();
        deliveries.push("$1", delivery, &mut out, &mut pending);
        let lines = ["123".to_string()];
        deliveries.replied("$1", Step::Pid, true, &lines, &mut out, &mut pending);
        deliveries.replied("$1", Step::Paste, true, &[], &mut out, &mut pending);
        deliveries.replied("$1", Step::Paste, false, &[], &mut out, &mut pending);
        let error = futures_block(result).unwrap_err();
        assert!(!error.is::<NotSubmitted>(), "nothing went in: {error}");
    }

    /// Lane 183, seen on screen: a node stopped while a send settled had
    /// pasted the text, yet said the session was gone and the pane
    /// unchanged. In flight is unknown; only the queued were never sent.
    #[test]
    fn a_send_in_flight_when_the_engine_goes_is_unknown() {
        let (first, in_flight) = Delivery::new(4, "hello".into(), true, None);
        let (second, queued) = Delivery::new(4, "later".into(), true, None);
        let mut deliveries = Deliveries::default();
        let mut out = String::new();
        let mut pending = VecDeque::new();
        deliveries.push("$1", first, &mut out, &mut pending);
        deliveries.push("$1", second, &mut out, &mut pending);
        drop(deliveries);
        let error = futures_block(in_flight).unwrap_err();
        assert!(error.is::<NotSubmitted>(), "may be in the pane: {error}");
        let error = futures_block(queued).unwrap_err();
        assert!(!error.is::<NotSubmitted>(), "never sent: {error}");
    }

    /// Review 13: a scheduled send given up at its deadline while queued
    /// behind another must never paste afterwards.
    #[test]
    fn a_delivery_given_up_before_its_turn_is_never_sent() {
        let mut deliveries = Deliveries::default();
        let mut out = String::new();
        let mut pending = VecDeque::new();
        let (first, first_heard) = Delivery::new(4, "first".into(), false, None);
        let (second, second_heard) = Delivery::new(4, "second".into(), true, None);
        let (third, third_heard) = Delivery::new(4, "third".into(), false, None);
        deliveries.push("$1", first, &mut out, &mut pending);
        deliveries.push("$1", second, &mut out, &mut pending);
        deliveries.push("$1", third, &mut out, &mut pending);
        assert!(first_heard.started());
        assert!(!second_heard.started());
        drop(second_heard);
        out.clear();
        for step in [Step::Pid, Step::Paste, Step::Paste] {
            let lines = ["7".to_string()];
            deliveries.replied("$1", step, true, &lines, &mut out, &mut pending);
        }
        assert!(futures_block(first_heard).is_ok());
        assert!(!out.contains("second"), "withdrawn, never pasted: {out}");
        assert!(out.contains("third"), "the next one in line goes: {out}");
        assert!(third_heard.started());
    }

    /// ahjo-nsb6: one waiting for its pane to get ready is not under way, so
    /// it can still be withdrawn; from its paste on it cannot.
    #[test]
    fn a_delivery_is_withdrawn_until_its_text_goes_in() {
        let quiet = Instant::now() + READY_QUIET;
        for gives_up in [true, false] {
            let mut deliveries = Deliveries::default();
            let mut out = String::new();
            let mut pending = VecDeque::new();
            let wait = Some(Duration::from_secs(30));
            let (first, first_heard) = Delivery::new(4, "first".into(), true, wait);
            let (next, next_heard) = Delivery::new(4, "next".into(), false, None);
            deliveries.push("$1", first, &mut out, &mut pending);
            deliveries.push("$1", next, &mut out, &mut pending);
            assert!(!first_heard.started(), "nothing has gone in");
            if gives_up {
                assert!(first_heard.withdraw());
            }
            let quiet = quiet + Duration::from_secs(1);
            deliveries.looked("$1", Readiness::Ready, quiet, &mut out, &mut pending);
            assert_eq!(out.contains("first"), !gives_up, "{out}");
            assert_eq!(next_heard.started(), gives_up, "the next in line: {out}");
            assert_eq!(first_heard.withdraw(), gives_up);
        }
    }

    /// ahjo-s06v: a send looks at a screen as soon as it is read, and one
    /// that cannot be read in time does not lose the send.
    #[test]
    fn a_send_that_looks_waits_for_the_screen_and_not_for_ever() {
        for (seen, after, goes_in) in [
            (Readiness::NotYet, Duration::ZERO, true),
            (Readiness::Asking("Proceed?".into()), Duration::ZERO, false),
            (Readiness::Unread, SCREEN_WAIT, true),
        ] {
            let mut deliveries = Deliveries::default();
            let mut out = String::new();
            let mut pending = VecDeque::new();
            let (mut delivery, heard) = Delivery::new(4, "hello".into(), true, None);
            delivery.looks = true;
            deliveries.push("$1", delivery, &mut out, &mut pending);
            let start = Instant::now();
            deliveries.looked("$1", Readiness::Unread, start, &mut out, &mut pending);
            assert!(out.is_empty(), "sent unseen: {out}");
            let read = start + Duration::from_millis(5);
            deliveries.heard_reply(read);
            assert_eq!(deliveries.readying().unwrap().1, read, "looked again");
            deliveries.looked("$1", seen, read + after, &mut out, &mut pending);
            assert_eq!(out.contains("paste-buffer"), goes_in, "{out}");
            if !goes_in {
                assert!(futures_block(heard).unwrap_err().is::<Asked>());
            }
        }
    }

    /// ahjo-6h05: a pane whose program never gets ready does not lock its
    /// user out; only Ctrl+C there gives the waiting text up.
    #[test]
    fn ctrl_c_gives_up_a_delivery_that_waits_for_its_pane() {
        let mut deliveries = Deliveries::default();
        let mut out = String::new();
        let mut pending = VecDeque::new();
        let wait = Some(Duration::from_secs(30));
        let (delivery, mut heard) = Delivery::new(4, "hello".into(), true, wait);
        deliveries.push("$1", delivery, &mut out, &mut pending);
        deliveries.input(
            "$1",
            keys(4, b"x".to_vec(), None),
            Instant::now(),
            &mut out,
            &mut pending,
        );
        deliveries.input(
            "$1",
            keys(5, vec![0x03], None),
            Instant::now(),
            &mut out,
            &mut pending,
        );
        assert!(out.is_empty(), "still waiting: {out}");
        assert!(heard.heard.try_recv().is_err());
        deliveries.input(
            "$1",
            keys(4, vec![0x03], None),
            Instant::now(),
            &mut out,
            &mut pending,
        );
        assert!(futures_block(heard).unwrap_err().is::<NotReady>());
        assert!(!out.contains("paste-buffer"), "never pasted: {out}");
        assert!(out.contains("send-keys -t %4 -H 03"), "it goes on: {out}");
    }

    /// Review: keys typed while a paste settled reached the pane before its
    /// Enter and were submitted with the text. They wait their turn now,
    /// and keys typed before the next delivery go before it.
    #[test]
    fn typing_during_a_delivery_goes_after_its_enter() {
        let mut deliveries = Deliveries::default();
        let mut out = String::new();
        let mut pending = VecDeque::new();
        deliveries.input(
            "$1",
            keys(4, b"a".to_vec(), None),
            Instant::now(),
            &mut out,
            &mut pending,
        );
        assert!(out.contains("send-keys -t %4 -H 61"), "at once: {out}");
        let (first, first_heard) = Delivery::new(4, "first".into(), true, None);
        let (second, _second_heard) = Delivery::new(4, "second".into(), false, None);
        deliveries.push("$1", first, &mut out, &mut pending);
        let lines = ["7".to_string()];
        for step in [Step::Pid, Step::Paste, Step::Paste] {
            deliveries.replied("$1", step, true, &lines, &mut out, &mut pending);
        }
        assert!(deliveries.due().is_some(), "settling");
        out.clear();
        deliveries.input(
            "$1",
            keys(4, b"x".to_vec(), None),
            Instant::now(),
            &mut out,
            &mut pending,
        );
        deliveries.push("$1", second, &mut out, &mut pending);
        deliveries.input(
            "$1",
            keys(4, b"y".to_vec(), None),
            Instant::now(),
            &mut out,
            &mut pending,
        );
        assert!(out.is_empty(), "held while the paste settles: {out}");
        deliveries.settled("$1", None, &mut out, &mut pending);
        deliveries.replied("$1", Step::Guard, true, &[], &mut out, &mut pending);
        deliveries.replied("$1", Step::GuardResult, true, &[], &mut out, &mut pending);
        assert!(futures_block(first_heard).is_ok());
        let enter = out.find("send-keys -t %4 Enter").expect("Enter");
        let x = out.find("-H 78").expect("x sent");
        let second = out.find("second").expect("second pasted");
        assert!(enter < x && x < second, "in order: {out}");
        assert!(!out.contains("-H 79"), "y waits for the second: {out}");
        for step in [Step::Pid, Step::Paste, Step::Paste] {
            deliveries.replied("$1", step, true, &lines, &mut out, &mut pending);
        }
        assert!(out.contains("-H 79"), "then y: {out}");
    }

    /// #242: a delivery that waits pastes nothing until its pane is ready
    /// and has been quiet, and output pushes the paste back.
    #[test]
    fn a_waiting_delivery_pastes_once_its_pane_is_ready_and_quiet() {
        let mut deliveries = Deliveries::default();
        let mut out = String::new();
        let mut pending = VecDeque::new();
        let wait = Duration::from_secs(30);
        let (delivery, _heard) = Delivery::new(4, "a\nb".into(), true, Some(wait));
        let start = Instant::now();
        deliveries.push("$1", delivery, &mut out, &mut pending);
        assert!(out.is_empty(), "nothing asked of tmux yet: {out}");
        let (pane, check) = deliveries.readying().expect("waits");
        assert_eq!(pane, 4);
        assert!(check >= start + READY_QUIET);

        // Ready already, but not yet quiet for long enough.
        let early = start + READY_QUIET / 2;
        deliveries.looked("$1", Readiness::Ready, early, &mut out, &mut pending);
        assert!(out.is_empty());
        // Output from another pane changes nothing; from this one, it does.
        deliveries.heard_output(5, early);
        assert_eq!(deliveries.readying().unwrap().1, check);
        deliveries.heard_output(4, early);
        let later = deliveries.readying().unwrap().1;
        assert_eq!(later, early + READY_QUIET);
        // Quiet now, but the program has not asked for bracketed paste.
        deliveries.looked("$1", Readiness::NotYet, later, &mut out, &mut pending);
        assert!(out.is_empty());
        assert!(deliveries.readying().unwrap().1 >= start + wait);
        deliveries.looked("$1", Readiness::Ready, later, &mut out, &mut pending);
        assert!(
            out.contains("paste-buffer -p -d -b ahjo-send-1 -t %4"),
            "{out}"
        );
        assert!(deliveries.readying().is_none());
    }

    /// ahjo-cdi: a launch's command line goes into its fresh shell the
    /// moment the line editor reads, and Enter follows at once.
    #[test]
    fn a_fresh_shell_takes_its_command_line_without_a_fixed_wait() {
        let mut deliveries = Deliveries::default();
        let mut out = String::new();
        let mut pending = VecDeque::new();
        let (delivery, heard) =
            Delivery::into_fresh_shell(4, "claude --x".into(), Duration::from_secs(30));
        let start = Instant::now();
        deliveries.push("$1", delivery, &mut out, &mut pending);
        assert!(
            deliveries.readying().unwrap().1 <= Instant::now(),
            "looked at once"
        );
        // The shell is still reading its rc files.
        deliveries.looked("$1", Readiness::NotYet, start, &mut out, &mut pending);
        assert!(out.is_empty());
        // Its prompt turns bracketed paste on: looked at with no quiet wait.
        deliveries.heard_output(4, start);
        assert_eq!(deliveries.readying().unwrap().1, start);
        deliveries.looked("$1", Readiness::Ready, start, &mut out, &mut pending);
        assert!(out.contains("claude --x"), "{out}");
        let lines = ["7".to_string()];
        for step in [Step::Pid, Step::Paste, Step::Paste] {
            deliveries.replied("$1", step, true, &lines, &mut out, &mut pending);
        }
        assert!(
            deliveries.due().is_some_and(|at| at <= Instant::now()),
            "Enter is due at once"
        );
        deliveries.settled("$1", None, &mut out, &mut pending);
        assert!(out.contains("send-keys -t %4 Enter"), "{out}");
        deliveries.replied("$1", Step::Guard, true, &[], &mut out, &mut pending);
        deliveries.replied("$1", Step::GuardResult, true, &[], &mut out, &mut pending);
        assert!(futures_block(heard).is_ok());
    }

    #[test]
    fn an_unready_pane_never_receives_a_prompt_refresh() {
        let mut deliveries = Deliveries::default();
        let mut out = String::new();
        let mut pending = VecDeque::new();
        let (delivery, _heard) =
            Delivery::new(4, "a\nb".into(), false, Some(Duration::from_secs(10)));
        deliveries.push("$1", delivery, &mut out, &mut pending);
        let check = deliveries.readying().unwrap().1;
        deliveries.looked("$1", Readiness::NotYet, check, &mut out, &mut pending);
        assert!(out.is_empty());
    }

    /// #242: a pane that never gets ready, or asks a question, gets nothing,
    /// and the waiter hears that; the next delivery in line goes.
    #[test]
    fn a_pane_that_never_gets_ready_gets_nothing() {
        for (readiness, at) in [
            (Readiness::NotYet, Duration::from_secs(4)),
            (
                Readiness::Asking(String::new()),
                READY_QUIET + Duration::from_millis(100),
            ),
        ] {
            let mut deliveries = Deliveries::default();
            let mut out = String::new();
            let mut pending = VecDeque::new();
            let wait = Some(Duration::from_secs(3));
            let (fresh, fresh_heard) = Delivery::new(4, "prompt".into(), true, wait);
            let (next, next_heard) = Delivery::new(4, "next".into(), false, None);
            let start = Instant::now();
            deliveries.push("$1", fresh, &mut out, &mut pending);
            deliveries.push("$1", next, &mut out, &mut pending);
            deliveries.looked("$1", readiness.clone(), start + at, &mut out, &mut pending);
            let error = futures_block(fresh_heard).unwrap_err();
            assert!(error.is::<NotReady>(), "{readiness:?}: {error}");
            assert!(
                !out.contains("prompt"),
                "{readiness:?}: nothing pasted: {out}"
            );
            assert!(out.contains("next"), "{readiness:?}: the next goes: {out}");
            assert!(next_heard.started());
        }
    }

    /// Pastes a delivery that waited, up to where its Enter is due.
    fn pasted(deliveries: &mut Deliveries, out: &mut String, pending: &mut VecDeque<Pending>) {
        let quiet = Instant::now() + READY_QUIET;
        deliveries.looked("$1", Readiness::Ready, quiet, out, pending);
        let lines = ["7".to_string()];
        for step in [Step::Pid, Step::Paste, Step::Paste] {
            deliveries.replied("$1", step, true, &lines, out, pending);
        }
        assert!(deliveries.due().is_some(), "Enter is due: {out}");
    }

    /// ahjo-jxtq: Codex draws its update menu over the composer that took
    /// the paste. Enter would answer it, so it is not pressed, and the
    /// waiter hears that the text may be in the pane. A brief that reads as
    /// a menu itself, its first line numbered, still goes.
    #[test]
    fn a_question_that_came_after_the_paste_gets_no_enter() {
        for (marked, goes) in [
            (Some("Update now"), false),
            (None, false),
            (Some("Normalise names"), true),
        ] {
            let mut deliveries = Deliveries::default();
            let (mut out, mut pending) = (String::new(), VecDeque::new());
            let text = "1. Normalise names, then\n2. Update now".to_string();
            let (brief, heard) =
                Delivery::for_harness(4, text, true, Duration::from_secs(30), "7".into());
            deliveries.push("$1", brief, &mut out, &mut pending);
            pasted(&mut deliveries, &mut out, &mut pending);
            assert_eq!(deliveries.submitting(), Some(4));
            let asks = Some(Withheld::Asks {
                question: String::new(),
                marked: marked.map(str::to_owned),
            });
            deliveries.settled("$1", asks, &mut out, &mut pending);
            assert_eq!(out.contains("Enter"), goes, "{marked:?}: {out}");
            if !goes {
                let error = futures_block(heard).unwrap_err();
                assert!(error.is::<NotSubmitted>(), "{marked:?}: {error}");
            }
        }
        // A plain send may be the answer to the question: it is not held.
        let mut deliveries = Deliveries::default();
        let (mut out, mut pending) = (String::new(), VecDeque::new());
        let (send, _heard) = Delivery::new(4, "1".into(), true, None);
        deliveries.push("$1", send, &mut out, &mut pending);
        for step in [Step::Pid, Step::Paste, Step::Paste] {
            deliveries.replied("$1", step, true, &["7".into()], &mut out, &mut pending);
        }
        assert!(deliveries.due().is_some());
        assert_eq!(deliveries.submitting(), None);
    }

    /// ahjo-jxtq: a brief never goes to the shell a harness ran in. One
    /// seen reading has exited once the shell's prompt is back; one not seen
    /// yet has a while to start.
    #[test]
    fn a_brief_whose_harness_exited_is_not_typed_into_its_shell() {
        for seen in [true, false] {
            let mut deliveries = Deliveries::default();
            let (mut out, mut pending) = (String::new(), VecDeque::new());
            let wait = Duration::from_secs(30);
            let (brief, heard) = Delivery::for_harness(4, "rm it".into(), true, wait, "7".into());
            let start = Instant::now();
            deliveries.push("$1", brief, &mut out, &mut pending);
            if seen {
                deliveries.looked("$1", Readiness::Ready, start, &mut out, &mut pending);
            }
            let quiet = start + READY_QUIET + Duration::from_millis(100);
            deliveries.looked("$1", Readiness::Shell, quiet, &mut out, &mut pending);
            if !seen {
                let (_, check) = deliveries.readying().expect("still waiting for it");
                assert!(check >= start + HARNESS_STARTS && check < start + wait);
                deliveries.looked("$1", Readiness::Shell, check, &mut out, &mut pending);
            }
            let error = futures_block(heard).unwrap_err();
            assert!(error.is::<HarnessGone>(), "seen {seen}: {error}");
            assert!(out.is_empty(), "seen {seen}: {out}");
        }
    }

    /// A pane that went away while a delivery waited on it got nothing:
    /// refused, as is one still waiting when the engine goes.
    #[test]
    fn a_waiting_delivery_whose_pane_or_engine_goes_is_refused() {
        let wait = Some(Duration::from_secs(3));
        let mut deliveries = Deliveries::default();
        let mut out = String::new();
        let mut pending = VecDeque::new();
        let (gone, gone_heard) = Delivery::new(4, "x".into(), false, wait);
        deliveries.push("$1", gone, &mut out, &mut pending);
        let now = Instant::now();
        deliveries.looked("$1", Readiness::Gone, now, &mut out, &mut pending);
        let error = futures_block(gone_heard).unwrap_err();
        assert!(!error.is::<NotSubmitted>() && !error.is::<NotReady>());

        let (stopped, stopped_heard) = Delivery::new(4, "x".into(), false, wait);
        deliveries.push("$1", stopped, &mut out, &mut pending);
        drop(deliveries);
        let error = futures_block(stopped_heard).unwrap_err();
        assert!(!error.is::<NotSubmitted>(), "never pasted: {error}");
    }

    fn keys(pane: PaneId, data: Vec<u8>, by: Option<&Typist>) -> Input {
        let by = by.cloned();
        Input {
            pane,
            data: Typed::Keys(data),
            by,
        }
    }

    /// ahjo-z6xf: what was typed at another client while a text waited for
    /// a harness that has gone is not typed into its shell, nor the rest of
    /// a line still being typed; the client is told, and again as it types on.
    /// What a command
    /// sent still arrives, and so does what is typed after a pause.
    #[test]
    fn keys_typed_for_a_harness_that_has_gone_are_not_for_its_shell() {
        let (untaken, mut told) = mpsc::unbounded_channel();
        let peek = Typist { pane: 104, untaken };
        let start = Instant::now();
        for pasted_first in [true, false] {
            let mut deliveries = Deliveries::default();
            let (mut out, mut pending) = (String::new(), VecDeque::new());
            let wait = Duration::from_secs(30);
            let (brief, _heard) = Delivery::for_harness(4, "hi".into(), true, wait, "7".into());
            deliveries.push("$1", brief, &mut out, &mut pending);
            if pasted_first {
                pasted(&mut deliveries, &mut out, &mut pending);
            }
            for (data, by) in [(b"a", Some(&peek)), (b"b", None), (b"\r", Some(&peek))] {
                let input = keys(4, data.to_vec(), by);
                deliveries.input("$1", input, start, &mut out, &mut pending);
            }
            let other = keys(5, b"c".to_vec(), Some(&peek));
            deliveries.input("$1", other, start, &mut out, &mut pending);
            assert!(!out.contains("-H"), "all wait: {out}");
            let mut gone = Instant::now() + HARNESS_STARTS;
            if pasted_first {
                let why = Some(Withheld::HarnessGone);
                deliveries.settled("$1", why, &mut out, &mut pending);
                gone = Instant::now();
            } else {
                deliveries.looked("$1", Readiness::Shell, gone, &mut out, &mut pending);
            }
            let sent = |out: &str| -> Vec<String> {
                (out.lines().filter_map(|l| l.split_once("-H ")))
                    .map(|(_, hex)| hex.trim().to_owned())
                    .collect()
            };
            assert_eq!(sent(&out), ["62", "63"], "{out}");
            assert_eq!(told.try_recv().ok(), Some((104, Untaken::HarnessGone)));

            // Still typing, twice as long as the pause; then after one.
            let step = TYPING_PAUSE / 2;
            for n in 1..5 {
                let input = keys(4, b"d".to_vec(), Some(&peek));
                deliveries.input("$1", input, gone + step * n, &mut out, &mut pending);
            }
            assert_eq!(sent(&out), ["62", "63"], "{out}");
            let again: Vec<_> = std::iter::from_fn(|| told.try_recv().ok()).collect();
            assert_eq!(again.len(), 2, "once a pause: {again:?}");

            // Another client's pause is its own.
            let (untaken, mut other_told) = mpsc::unbounded_channel();
            let other = Typist { pane: 4, untaken };
            let input = keys(4, b"g".to_vec(), Some(&other));
            let late = gone + step * 4;
            deliveries.input("$1", input, late, &mut out, &mut pending);
            assert_eq!(sent(&out), ["62", "63", "67"], "{out}");
            assert!(other_told.try_recv().is_err());
            let after = gone + step * 4 + TYPING_PAUSE;
            for data in [b"e", b"f"] {
                let input = keys(4, data.to_vec(), Some(&peek));
                deliveries.input("$1", input, after, &mut out, &mut pending);
            }
            assert_eq!(sent(&out), ["62", "63", "67", "65", "66"], "{out}");
        }
    }

    /// ahjo-z6xf: Ctrl+C gives up what was typed after the waiting text too,
    /// which a shell would otherwise run. Whoever else typed there is told,
    /// once; who pressed it knows.
    #[test]
    fn ctrl_c_gives_up_what_was_typed_behind_the_waiting_text() {
        let (untaken, mut told) = mpsc::unbounded_channel();
        let by = Typist { pane: 4, untaken };
        let (untaken, mut other_told) = mpsc::unbounded_channel();
        let other = Typist { pane: 104, untaken };
        let mut deliveries = Deliveries::default();
        let (mut out, mut pending) = (String::new(), VecDeque::new());
        let wait = Duration::from_secs(30);
        let (brief, _heard) = Delivery::for_harness(4, "hi".into(), true, wait, "7".into());
        deliveries.push("$1", brief, &mut out, &mut pending);
        for (data, by) in [(b"x", &by), (b"y", &other), (b"\r", &other), (b"\x03", &by)] {
            let input = keys(4, data.to_vec(), Some(by));
            deliveries.input("$1", input, Instant::now(), &mut out, &mut pending);
        }
        assert!(out.contains("-H 03") && !out.contains("-H 78"), "{out}");
        assert!(!out.contains("-H 0d") && !out.contains("-H 79"), "{out}");
        assert_eq!(other_told.try_recv().ok(), Some((104, Untaken::GivenUp)));
        assert!(other_told.try_recv().is_err() && told.try_recv().is_err());
    }

    /// Nothing to paste and no Enter to press: a delivery for the agent there
    /// presses none either, which would send what its composer holds.
    #[test]
    fn an_empty_text_without_enter_presses_nothing() {
        for looks in [true, false] {
            let mut deliveries = Deliveries::default();
            let (mut out, mut pending) = (String::new(), VecDeque::new());
            let (mut nothing, heard) = Delivery::new(4, String::new(), false, None);
            nothing.looks = looks;
            nothing.shell = looks.then(|| "7".into());
            deliveries.push("$1", nothing, &mut out, &mut pending);
            let now = Instant::now();
            deliveries.looked("$1", Readiness::Ready, now, &mut out, &mut pending);
            assert!(out.is_empty(), "looks {looks}: {out}");
            futures_block(heard).unwrap();
        }
    }

    /// ahjo-zj1r: the pane's last key was a lone Escape, and the agent quits
    /// while tmux is asked what reads it. The shell gets nothing of a text for
    /// the agent, and still gets one that is for whatever reads there.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_text_for_an_agent_that_left_an_escape_is_not_for_its_shell() {
        use ahjo_testkit::tmux::Server;
        let Some(server) = Server::start() else {
            return;
        };
        server.run(&["new-session", "-d", "-s", "left", "sh"]);
        let shell = server.display("left", "#{pane_pid}");
        let until = std::time::Instant::now() + ahjo_testkit::timeout(Duration::from_secs(10));
        while !shell_reads(&shell) {
            assert!(std::time::Instant::now() < until, "no shell reads");
            std::thread::sleep(Duration::from_millis(20));
        }
        for is_for_agent in [true, false] {
            let mut deliveries = Deliveries::new(true, Start::default());
            let (mut out, mut pending) = (String::new(), VecDeque::new());
            let now = Instant::now();
            let escape = keys(4, b"\x1b".to_vec(), None);
            deliveries.input("$1", escape, now, &mut out, &mut pending);
            let (mut note, heard) = Delivery::new(4, "rm it".into(), true, None);
            note.looks = true;
            note.shell = is_for_agent.then(|| shell.clone());
            deliveries.push("$1", note, &mut out, &mut pending);
            deliveries.looked(
                "$1",
                Readiness::Ready,
                Instant::now(),
                &mut out,
                &mut pending,
            );
            let pid = [shell.clone()];
            deliveries.replied("$1", Step::Escaped, true, &pid, &mut out, &mut pending);
            assert_eq!(out.contains("rm it"), !is_for_agent, "{out}");
            if is_for_agent {
                let error = futures_block(heard).unwrap_err();
                assert!(error.is::<HarnessGone>(), "{error}");
                assert!(deliveries.escaped.contains(&4), "the shell has it still");
            }
        }
    }

    fn futures_block(d: Delivering) -> Result<()> {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(d)
    }
}
