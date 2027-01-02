//! Send to Session, the one way to send a reference (CHROTE's `SendDrawer`, S22–S32): what
//! the drawer hands over, what the user is told became of it, and how
//! wide it stands. A surface opens the drawer with a reference, the one line
//! naming the object it was looking at; the reference is shown, not edited,
//! because an edited reference names nothing. The message under it is the
//! user's. Files attached land on the target's node first, and their
//! paths follow the message.

use crate::store::sessions::Key;
use crate::store::sessions::Running;
use ahjo_terminals_contract::{Outcome, Session};

/// The most lines a paste into a terminal goes straight into its program
/// as; a longer paste is a message for the session (AH40, the user's "more
/// than like 5 lines").
pub const PASTE_LINES: usize = 5;

/// A paste into a terminal (Ctrl+V, a middle click) of `text`, with
/// `files` when the clipboard holds files or a picture, opens Send with
/// it: more than [`PASTE_LINES`] lines, or any file. A word, a password or
/// a command goes straight in.
pub fn paste_opens_send(text: Option<&str>, files: bool) -> bool {
    files || text.is_some_and(|t| t.lines().count() > PASTE_LINES)
}

/// What the session receives: the reference, the message, then
/// the attached files' paths there, as CHROTE composes it.
pub fn message(reference: Option<&str>, text: &str, files: &[String]) -> String {
    let mut parts = vec![];
    if let Some(line) = reference.map(str::trim).filter(|l| !l.is_empty()) {
        parts.push(line.to_string());
    }
    let text = text.trim_end_matches('\n');
    if !text.is_empty() {
        parts.push(text.to_string());
    }
    if !files.is_empty() {
        let list: Vec<String> = files.iter().map(|p| format!("- {p}")).collect();
        parts.push(format!("Files:\n{}", list.join("\n")));
    }
    parts.join("\n\n")
}

/// What of the message `now` was not in `sent`, which has arrived: what was
/// written on after it, or, changed in any other way, all of it.
pub fn unsent<'a>(sent: &str, now: &'a str) -> &'a str {
    match now.strip_prefix(sent) {
        Some("") => "",
        Some(rest) if rest.starts_with(char::is_whitespace) => rest.trim_start(),
        _ => now,
    }
}

/// The reference as `target` receives it. A session handed over is named
/// by a line (`session_reference`) for the agent that reads it; a shell
/// would run that line as a command, so a shell gets the message alone. Any
/// other reference is the thing sent, and goes as it is.
///
/// `anyway` is the user's Send anyway: the line goes to a shell too.
pub fn reference_for<'a>(
    reference: Option<&'a str>,
    names_a_session: bool,
    target: Option<&Session>,
    anyway: bool,
) -> Option<&'a str> {
    reference.filter(|_| anyway || !(names_a_session && at_prompt(target)))
}

/// The target is at a shell prompt: a line naming a session would run
/// there as a command.
fn at_prompt(target: Option<&Session>) -> bool {
    target.is_some_and(|s| crate::store::sessions::running(s) == Running::Nothing)
}

/// The targets that would get the message without the line naming a session
/// (`reference_for`), by name.
pub fn left_out(
    names_a_session: bool,
    targets: &[Option<&Session>],
    names: &[String],
) -> Vec<String> {
    if !names_a_session {
        return vec![];
    }
    targets
        .iter()
        .zip(names)
        .filter(|(t, _)| at_prompt(**t))
        .map(|(_, n)| n.clone())
        .collect()
}

/// Names as a sentence reads them: `a`, `a and b`, `a, b and c`.
pub fn names(list: &[String]) -> String {
    match list {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// What the user is told once a send to several arrived everywhere.
pub fn arrived_all(names_sent: &[String], enter: bool) -> String {
    match names_sent {
        [one] => arrived(one, false, enter),
        _ if enter => format!("Sent to {}", names(names_sent)),
        _ => format!("Pasted into {}", names(names_sent)),
    }
}

/// What the Send button says: whom it sends to.
pub fn go_words(targets: &[String]) -> String {
    match targets {
        [] => "Pick a target".into(),
        [one] => format!("Send to {one}"),
        many => format!("Send to {} sessions", many.len()),
    }
}

/// The line naming a session handed over, in words the receiving agent can
/// act on: `ahjo session read <name> --node <device/environment>` reads
/// it. Where the device is not known the node's id stands in, which
/// `--node` takes as well.
pub fn session_reference(name: &str, named: Option<(&str, &str)>, node: &str) -> String {
    match named.filter(|(device, _)| !device.is_empty()) {
        Some((device, "")) => format!("session {name} on {device}"),
        Some((device, environment)) => format!("session {name} on {device}/{environment}"),
        None => format!("session {name} on node {node}"),
    }
}

/// What the drawer says when a send to `name` did not simply arrive. An
/// unknown outcome is not sent again from the drawer: the pane may hold it.
/// `asks` is what the session asks, if it does.
pub fn said(outcome: Outcome, name: &str, enter: bool, asks: Option<&str>) -> Option<String> {
    match outcome {
        Outcome::Delivered => None,
        Outcome::Failed if enter && asks.is_some() => {
            let asks = asks.filter(|asks| !asks.is_empty());
            let asks = asks.map_or("something".to_owned(), |asks| format!("“{asks}”"));
            Some(format!(
                "Not delivered: {name} asks {asks}, which Enter would answer. {name} is \
                 unchanged. Answer it, then send again."
            ))
        }
        Outcome::Failed => Some(format!(
            "Not delivered: the pane is gone, its agent has quit or tmux refused it. {name} is \
             unchanged."
        )),
        Outcome::Unknown => Some(format!(
            "Outcome unknown: the text may be in {name} without its Enter, a new \
             session never got ready for it, or the connection dropped first. \
             Look at the pane before sending again."
        )),
    }
}

/// What the user is told once a send to `name` arrived: a launch's
/// message waits on the new agent's line, unsubmitted; a send without
/// Enter was pasted; one with it was sent (#242).
pub fn arrived(name: &str, launched: bool, enter: bool) -> String {
    if launched {
        format!("Launched {name}; your message waits on its line. Press Enter there to send it.")
    } else if enter {
        format!("Sent to {name}")
    } else {
        format!("Pasted into {name}")
    }
}

/// What became of the drawer's launch, as a launch answer reads.
#[derive(Debug, PartialEq)]
pub enum Landed {
    /// Some other launcher's launch: not the drawer's business.
    NotOurs,
    /// The launch failed; its launcher says why.
    Failed,
    /// It launched as this session id: paste once it is listed with a pane.
    Wait(String),
}

/// The drawer awaits `awaited` (node, request); `node` answered request
/// `id` with the new session's id, or with none when the launch failed.
pub fn landed(
    awaited: Option<&(String, u32)>,
    node: &str,
    id: u32,
    session: Option<&str>,
) -> Landed {
    if awaited != Some(&(node.to_string(), id)) {
        return Landed::NotOurs;
    }
    match session {
        Some(session) => Landed::Wait(session.to_string()),
        None => Landed::Failed,
    }
}

/// Where and how the launched session `sid` on `node` gets its message,
/// once `all` lists it with a pane (a launch answer can come before its
/// panes are). Never with Enter: a new agent may still be starting and
/// would lose a submit, so the message waits on its line.
pub fn launch_paste(all: &[Session], node: &str, sid: &str) -> Option<(Key, bool)> {
    all.iter()
        .find(|s| s.node == node && s.id == sid && !s.panes.is_empty())
        .map(|s| (Key::of(s), false))
}

/// The session Send opens aimed at, by one rule the user can predict:
/// the session a page names when it asks for one (a run's own seat); with
/// none named, the session of the terminal window that last had focus.
/// Only a session still listed in `all`, and never one picked by the
/// list's order. A named session that has gone leaves no target, so Send
/// asks: sending elsewhere would be a guessed target.
///
/// Send opens from many pages (Files, Issues, Harness, the Brain, the
/// terminals), so its rule must be one the user can predict from any of
/// them. Other fallbacks (the terminal beside the asking view, the session
/// last sent to, the focused session in place of a named one that has
/// gone) were tried and dropped: they did not work in use, and a guessed
/// target sends somewhere the user did not mean.
pub fn first_target(all: &[Session], named: Option<&Key>, focused: Option<&Key>) -> Option<Key> {
    let live = |k: &&Key| crate::store::sessions::find(all, k).is_some();
    match named {
        Some(named) => Some(named).filter(live).cloned(),
        None => focused.filter(live).cloned(),
    }
}

/// An attachment's size in 1024s: B, KB, MB, GB, TB; one decimal below 10.
pub fn bytes(n: u64) -> String {
    if n == 0 {
        return "0 B".into();
    }
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024. && i < units.len() - 1 {
        v /= 1024.;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else if v < 10. {
        format!("{v:.1} {}", units[i])
    } else {
        format!("{v:.0} {}", units[i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_paste_of_more_than_five_lines_or_a_file_opens_send() {
        let lines = |n: usize| vec!["echo hi"; n].join("\n");
        assert!(
            !paste_opens_send(Some("hunter2"), false),
            "a password goes in"
        );
        assert!(!paste_opens_send(Some(&lines(5)), false));
        assert!(!paste_opens_send(Some(&format!("{}\n", lines(5))), false));
        assert!(paste_opens_send(Some(&lines(6)), false));
        assert!(paste_opens_send(
            Some(&lines(6).replace('\n', "\r\n")),
            false
        ));
        assert!(paste_opens_send(None, true), "a picture");
        assert!(paste_opens_send(Some("a.png"), true), "a file and its name");
        assert!(!paste_opens_send(None, false));
    }

    #[test]
    fn send_aims_at_the_named_session_else_with_none_named_the_focused_one() {
        let session = |name: &str| Session {
            node: "n".into(),
            name: name.into(),
            ..Default::default()
        };
        let all = [session("codex-srv"), session("mine"), session("seat")];
        let key = |name: &str| Key::of(&session(name));
        assert_eq!(
            first_target(&all, Some(&key("seat")), Some(&key("mine"))),
            Some(key("seat"))
        );
        assert_eq!(
            first_target(&all, None, Some(&key("mine"))),
            Some(key("mine"))
        );
        // No focused session, or it is gone: no target, not the first in
        // the list.
        assert_eq!(first_target(&all, None, None), None);
        assert_eq!(first_target(&all[..1], None, Some(&key("mine"))), None);
        // A named session that has gone: no target, not the focused one.
        assert_eq!(
            first_target(&all[..2], Some(&key("seat")), Some(&key("mine"))),
            None
        );
    }

    #[test]
    fn a_session_is_named_by_its_name_and_where_it_runs() {
        assert_eq!(
            session_reference("claude", Some(("landmass", "wsl")), "4cb9"),
            "session claude on landmass/wsl"
        );
        assert_eq!(
            session_reference("claude", Some(("pi", "")), "4cb9"),
            "session claude on pi"
        );
        assert_eq!(
            session_reference("claude", None, "4cb9"),
            "session claude on node 4cb9"
        );
    }

    #[test]
    fn sizes_read_in_1024s() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(8 * 1024 * 1024 * 1024 - 100 * 1024 * 1024), "7.9 GB");
        assert_eq!(bytes(280 * 1024u64.pow(3)), "280 GB");
    }

    #[test]
    fn only_what_was_sent_is_taken_from_the_message() {
        assert_eq!(unsent("look", "look"), "");
        assert_eq!(unsent("look", "look\n\nand this"), "and this");
        assert_eq!(unsent("look", "looks wrong"), "looks wrong");
        assert_eq!(unsent("look", "first look"), "first look");
        assert_eq!(unsent("", "typed since"), "typed since");
    }

    #[test]
    fn the_reference_comes_first_then_the_message_then_the_files() {
        assert_eq!(
            message(Some("path /srv/x.rs"), "look at this\n", &[]),
            "path /srv/x.rs\n\nlook at this"
        );
        assert_eq!(message(Some("library a/b"), "", &[]), "library a/b");
        assert_eq!(message(None, "just a line", &[]), "just a line");
        assert_eq!(
            message(
                Some("  "),
                "see",
                &["/d/1/a.png".into(), "/d/2/b.txt".into()]
            ),
            "see\n\nFiles:\n- /d/1/a.png\n- /d/2/b.txt"
        );
    }

    /// A shell ran `session shell-one on landmass/wsl` as a command: the
    /// line naming a session goes to what reads it, never to a shell.
    #[test]
    fn a_shell_gets_the_message_without_the_line_naming_a_session() {
        let with = |command: &str| Session {
            command: Some(command.into()),
            ..Default::default()
        };
        let line = Some("session shell-one on landmass/wsl");
        assert_eq!(
            reference_for(line, true, Some(&with("claude")), false),
            line
        );
        assert_eq!(reference_for(line, true, Some(&with("aider")), false), line);
        assert_eq!(reference_for(line, true, Some(&with("bash")), false), None);
        assert_eq!(
            reference_for(line, true, Some(&with("pwsh.exe")), false),
            None
        );
        assert_eq!(
            message(
                reference_for(line, true, Some(&with("bash")), false),
                "echo hi",
                &[]
            ),
            "echo hi"
        );
        // Send anyway: the user chose to have the shell get it too.
        assert_eq!(reference_for(line, true, Some(&with("bash")), true), line);
        // A file or an item handed over is what is sent, to a shell too.
        let path = Some("path /srv/x.rs");
        assert_eq!(reference_for(path, false, Some(&with("bash")), false), path);
        // Of several targets, the shells are named as left out.
        let (agent, shell) = (with("claude"), with("bash"));
        assert_eq!(
            left_out(
                true,
                &[Some(&agent), Some(&shell)],
                &["docs".into(), "shell-one".into()]
            ),
            ["shell-one"]
        );
        assert!(left_out(false, &[Some(&shell)], &["shell-one".into()]).is_empty());
    }

    #[test]
    fn several_targets_are_named_as_a_sentence_names_them() {
        let n = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(go_words(&[]), "Pick a target");
        assert_eq!(go_words(&n(&["alpha"])), "Send to alpha");
        assert_eq!(go_words(&n(&["a", "b", "c"])), "Send to 3 sessions");
        assert_eq!(arrived_all(&n(&["alpha"]), true), "Sent to alpha");
        assert_eq!(arrived_all(&n(&["a", "b"]), true), "Sent to a and b");
        assert_eq!(
            arrived_all(&n(&["a", "b", "c"]), false),
            "Pasted into a, b and c"
        );
    }

    #[test]
    fn each_outcome_says_what_to_do_and_unknown_says_look_first() {
        assert_eq!(said(Outcome::Delivered, "alpha", true, None), None);
        assert!(
            said(Outcome::Failed, "alpha", true, None)
                .unwrap()
                .contains("unchanged")
        );
        let asked = said(Outcome::Failed, "alpha", true, Some("Proceed?")).unwrap();
        assert!(asked.contains("asks “Proceed?”"), "{asked}");
        assert_eq!(
            said(Outcome::Failed, "alpha", false, Some("Proceed?")),
            said(Outcome::Failed, "alpha", false, None)
        );
        let unknown = said(Outcome::Unknown, "alpha", true, None).unwrap();
        assert!(unknown.contains("Look at the pane"), "{unknown}");
    }

    /// #242: Paste only said "Sent to"; it pasted, and sent nothing.
    #[test]
    fn an_arrival_says_whether_it_was_sent_or_only_pasted() {
        assert_eq!(arrived("alpha", false, true), "Sent to alpha");
        assert_eq!(arrived("alpha", false, false), "Pasted into alpha");
        assert!(arrived("alpha", true, false).starts_with("Launched alpha;"));
    }

    #[test]
    fn the_drawers_launch_gets_its_message_pasted_never_submitted() {
        let awaited = ("rig".to_string(), 4);
        let wait = Landed::Wait("$7".into());
        assert_eq!(landed(Some(&awaited), "rig", 4, Some("$7")), wait);
        assert_eq!(
            landed(Some(&awaited), "rig", 5, Some("$7")),
            Landed::NotOurs
        );
        assert_eq!(
            landed(Some(&awaited), "laptop", 4, Some("$7")),
            Landed::NotOurs
        );
        assert_eq!(landed(None, "rig", 4, Some("$7")), Landed::NotOurs);
        assert_eq!(landed(Some(&awaited), "rig", 4, None), Landed::Failed);

        // Listed before its panes: not yet; another node's twin: never.
        let mut new = Session {
            node: "rig".into(),
            id: "$7".into(),
            name: "agent-7".into(),
            ..Default::default()
        };
        let twin = Session {
            node: "laptop".into(),
            panes: vec![Default::default()],
            ..new.clone()
        };
        assert_eq!(
            launch_paste(&[twin.clone(), new.clone()], "rig", "$7"),
            None
        );
        new.panes = vec![Default::default()];
        assert_eq!(
            launch_paste(&[twin, new.clone()], "rig", "$7"),
            Some((Key::of(&new), false))
        );
        assert_eq!(launch_paste(&[new], "rig", "$8"), None);
    }
}
