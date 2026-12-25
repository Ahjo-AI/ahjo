//! What could be cleared away: tags whose session has ended, and sessions
//! quiet for a day or more. The page offers them once, quietly; its list
//! shows each quiet session as one that can end or one that is kept, with
//! why, and kills the ones the user leaves selected. Only live work keeps
//! a session (desk AH96): its agent works, it waits for an answer in its
//! terminal, it is the session being typed into, a program other than its
//! shell or agent runs in it, or a scheduled prompt or a running relay
//! sends to it, or the Completion notice of the issue it was started for is
//! still open. An open desk ask does not: when the user answers, a fresh
//! session starts on the ask. What was offered and waved away is not
//! offered again until something new joins it.

use super::selection::Pick;
use super::sessions::{HeldBy, Key, waiting};
use super::workspace::Workspace;
use ahjo_terminals_contract::Session;
use ahjo_terminals_contract::session_copy::harness_index;
use std::collections::HashSet;

/// How long a session sits quiet before it is offered for ending.
pub const IDLE_LONG_MS: u64 = 24 * 60 * 60 * 1000;

/// Why a quiet session is kept.
#[derive(Clone, Debug, PartialEq)]
pub enum Keep {
    /// Its agent is working: never killed from the list.
    Working,
    /// It waits for the user's answer in its terminal.
    Asks,
    /// It is the session the user types into: the focused window's.
    Typing,
    /// This program, neither its shell nor an agent, runs in it: a job
    /// that may be quiet while it works.
    Runs(String),
    /// The scheduled prompt of this name sends to it.
    Scheduled(String),
    /// A running relay of this name has a seat in it.
    Relay(String),
    /// The Completion notice of this id, on the issue it was started for,
    /// is open: Close work ends it.
    Notice(String),
    /// Who sends to sessions on its node could not be read: never killed
    /// from the list.
    Unread,
}

impl Keep {
    /// The reason, in a few words, beside the session in the list.
    pub fn words(&self) -> String {
        match self {
            Keep::Working => "its agent is working".into(),
            Keep::Asks => "waits for your answer".into(),
            Keep::Typing => "you are typing in it".into(),
            Keep::Runs(program) => format!("runs {program}"),
            Keep::Scheduled(name) => format!("scheduled prompt \u{201c}{name}\u{201d} sends to it"),
            Keep::Relay(name) => format!("relay \u{201c}{name}\u{201d} is running in it"),
            Keep::Notice(id) => format!("its Completion notice {id} is open"),
            Keep::Unread => "its device could not be read".into(),
        }
    }

    /// Whether the user may select it to kill it anyway.
    pub fn may_end(&self) -> bool {
        !matches!(self, Keep::Working | Keep::Unread)
    }
}

/// A quiet session in the list.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub key: Key,
    /// What tells it from a later session of its name.
    pub held: HeldBy,
    /// How long it has been quiet, in ms.
    pub quiet: u64,
    /// Why it is kept; none when it can end.
    pub keep: Option<Keep>,
}

impl Row {
    /// Whether the user may select it to kill it.
    pub fn may_end(&self) -> bool {
        self.keep.as_ref().is_none_or(Keep::may_end)
    }
}

/// A scheduled prompt that sends to a session: the session's node, the
/// session as the prompt names it (`Target::label`) and the prompt's name.
#[derive(Clone, Debug, PartialEq)]
pub struct Scheduled {
    pub node: String,
    pub session: String,
    pub name: String,
}

/// A running relay's seat: the node the seat's session is on, which may
/// not be the relay's, the session's tmux id there, and the relay's name.
#[derive(Clone, Debug, PartialEq)]
pub struct Seat {
    pub node: String,
    pub session_id: String,
    pub relay: String,
}

/// An open Completion notice: the node its issue was read on, the issue's
/// reference and the notice's id.
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub node: String,
    pub issue: String,
    pub id: String,
}

/// Who sends to sessions, as the nodes listed them when the list opened:
/// scheduled prompts that will send again, running relays' seats, the open
/// notices of issues that sessions were started for, and the nodes that could not be read, where nobody can say.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Senders {
    pub scheduled: Vec<Scheduled>,
    pub seats: Vec<Seat>,
    pub notices: Vec<Notice>,
    pub unread: Vec<String>,
}

impl Senders {
    fn keep(&self, s: &Session, k: &Key) -> Option<Keep> {
        let label = ahjo_scheduled_contract::Target {
            session_name: k.name.clone(),
            unix_user: k.user.clone(),
        }
        .label();
        if let Some(p) = (self.scheduled.iter()).find(|p| p.node == k.node && p.session == label) {
            return Some(Keep::Scheduled(p.name.clone()));
        }
        if let Some(seat) =
            (self.seats.iter()).find(|seat| seat.node == k.node && seat.session_id == s.id)
        {
            return Some(Keep::Relay(seat.relay.clone()));
        }
        let notice = self.notices.iter().find(|notice| {
            s.dedicated && notice.node == k.node && s.issue.as_ref() == Some(&notice.issue)
        });
        if let Some(notice) = notice {
            return Some(Keep::Notice(notice.id.clone()));
        }
        self.unread.contains(&k.node).then_some(Keep::Unread)
    }
}

/// What the user chose to kill in the list: the rows picked, and among
/// them the kept ones the user put in themselves. A picked row that gains
/// a reason to be kept while the list is open drops out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Selection {
    pub pick: Pick,
    /// Kept rows the user selected anyway, as `Key::text`.
    pub anyway: HashSet<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tidy {
    /// Bound tags whose session has ended, each once.
    pub ended: Vec<Key>,
    /// Sessions quiet a day or more: those that can end, the longest
    /// quiet first, then those kept, the same way.
    pub rows: Vec<Row>,
}

impl Tidy {
    pub fn is_empty(&self) -> bool {
        self.ended.is_empty() && self.rows.is_empty()
    }

    /// The rows that can end.
    pub fn can_end(&self) -> impl Iterator<Item = &Row> {
        self.rows.iter().filter(|r| r.keep.is_none())
    }

    /// The rows kept.
    pub fn kept(&self) -> impl Iterator<Item = &Row> {
        self.rows.iter().filter(|r| r.keep.is_some())
    }

    /// The keys of the rows the user may select, as `Key::text`, in the
    /// order drawn: where a Shift+click range runs.
    pub fn selectable(&self) -> Vec<String> {
        (self.rows.iter().filter(|r| r.may_end()))
            .map(|r| r.key.text())
            .collect()
    }

    /// The selection the list opens with: every row that can end.
    pub fn opening(&self) -> Selection {
        Selection {
            pick: Pick {
                keys: (self.can_end())
                    .map(|r| (r.key.text(), r.held.clone()))
                    .collect(),
                anchor: None,
            },
            anyway: HashSet::new(),
        }
    }

    /// Whether `row` is selected: the session picked, and if kept, put in by the user
    /// while it was.
    pub fn selected(&self, row: &Row, sel: &Selection) -> bool {
        let key = row.key.text();
        let picked = sel.pick.keys.get(&key);
        row.may_end()
            && picked.is_some_and(|held| held.may_be(&row.held))
            && (row.keep.is_none() || sel.anyway.contains(&key))
    }

    /// Changes `sel` for a click on row `key`: a plain or Ctrl+click flips
    /// it, a Shift+click selects from the last clicked row to it. A row
    /// that may not end is never selected; a kept one the user selects is
    /// theirs to kill.
    pub fn click(&self, sel: &mut Selection, key: &str, range: bool) {
        let shown = self.selectable();
        if !shown.iter().any(|k| k == key) {
            return;
        }
        let rows: Vec<(String, HeldBy)> = (self.rows.iter().filter(|r| r.may_end()))
            .map(|r| (r.key.text(), r.held.clone()))
            .collect();
        let kept: HashSet<String> = self.kept().map(|r| r.key.text()).collect();
        let row = self.rows.iter().find(|r| r.key.text() == key);
        if range {
            let before = sel.pick.keys.clone();
            sel.pick.range(key, &rows);
            let joined = (sel.pick.keys.keys()).filter(|k| !before.contains_key(*k));
            sel.anyway
                .extend(joined.filter(|k| kept.contains(*k)).cloned());
        } else if row.is_some_and(|r| self.selected(r, sel)) {
            sel.pick.keys.remove(key);
            sel.anyway.remove(key);
            sel.pick.anchor = Some(key.to_string());
        } else if let Some(row) = row {
            sel.pick.keys.insert(key.to_string(), row.held.clone());
            if kept.contains(key) {
                sel.anyway.insert(key.to_string());
            }
            sel.pick.anchor = Some(key.to_string());
        }
    }

    /// The selected rows, in the order drawn.
    pub fn to_end(&self, sel: &Selection) -> Vec<(Key, HeldBy)> {
        (self.rows.iter())
            .filter(|r| self.selected(r, sel))
            .map(|r| (r.key.clone(), r.held.clone()))
            .collect()
    }

    /// Every key it holds, as `Key::text`, to remember it waved away.
    pub fn texts(&self) -> Vec<String> {
        let mut out: Vec<String> = self.ended.iter().map(Key::text).collect();
        out.extend(self.can_end().map(|r| r.key.text()));
        out.sort();
        out
    }

    /// Whether it holds anything not among `seen`.
    pub fn news(&self, seen: &[String]) -> bool {
        self.texts().iter().any(|k| !seen.contains(k))
    }

    /// The line that offers it: what there is, in a few words.
    pub fn line(&self) -> String {
        let mut parts = vec![];
        match self.ended.len() {
            0 => {}
            1 => parts.push("1 ended session".to_string()),
            n => parts.push(format!("{n} ended sessions")),
        }
        match self.can_end().count() {
            0 => {}
            1 => parts.push("1 session can end".to_string()),
            n => parts.push(format!("{n} sessions can end")),
        }
        parts.join(" \u{b7} ")
    }
}

/// What could be cleared: tags `ended` says have ended, and `sessions`
/// quiet since a day before `now_ms`, each kept or not. `harnesses` gives
/// a node's launcher commands, which say what runs as a shell or an agent
/// there (`session_copy::harness_index`), and `senders` who sends
/// to sessions, read when the list opened; before that, `None`: then a
/// session only they would keep counts as one that can end.
pub fn find(
    ws: &Workspace,
    ended: impl Fn(&Key) -> bool,
    sessions: &[Session],
    now_ms: u64,
    harnesses: impl Fn(&str) -> Vec<String>,
    senders: Option<&Senders>,
) -> Tidy {
    let mut out = Tidy::default();
    for b in ws.tabs[..ws.count]
        .iter()
        .flat_map(|t| t.shown())
        .flat_map(|w| &w.sessions)
    {
        if ended(&b.key) && !out.ended.contains(&b.key) {
            out.ended.push(b.key.clone());
        }
    }
    let typing = ws.shown(ws.focus).map(|b| b.key.clone());
    for s in sessions {
        let key = Key::of(s);
        let quiet = now_ms.saturating_sub(s.last.unwrap_or(now_ms));
        if quiet < IDLE_LONG_MS {
            continue;
        }
        let asks = waiting(s).is_some()
            || s.event.as_ref().is_some_and(|e| {
                !e.seen && e.kind == ahjo_terminals_contract::EventKind::NeedsInput
            });
        let launcher = harnesses(&s.node);
        let runs = (s.panes.iter().filter_map(|p| p.command.as_deref()))
            .chain(s.command.as_deref())
            .find(|c| harness_index(c, launcher.iter().map(String::as_str)).is_none());
        let keep = if s.active == Some(true) {
            Some(Keep::Working)
        } else if asks {
            Some(Keep::Asks)
        } else if typing.as_ref() == Some(&key) {
            Some(Keep::Typing)
        } else if let Some(program) = runs {
            Some(Keep::Runs(program.to_string()))
        } else {
            senders.and_then(|senders| senders.keep(s, &key))
        };
        out.rows.push(Row {
            key,
            held: HeldBy::of(s),
            quiet,
            keep,
        });
    }
    out.rows
        .sort_by_key(|r| (r.keep.is_some(), std::cmp::Reverse(r.quiet)));
    out
}

impl Workspace {
    /// Takes the tags of `ended` sessions out of every window; a window
    /// left empty closes, unless it is its tab's last. Returns how many
    /// tags went.
    pub fn clear_ended(&mut self, ended: &[Key]) -> usize {
        let mut gone = 0;
        let focused = self.shown(self.focus).map(|b| b.key.clone());
        for t in &mut self.tabs {
            for w in (0..t.count).rev() {
                let before = t.windows[w].sessions.len();
                t.windows[w].sessions.retain(|b| !ended.contains(&b.key));
                let after = t.windows[w].sessions.len();
                if after == before {
                    continue;
                }
                gone += before - after;
                let win = &mut t.windows[w];
                win.active = win.active.min(after.saturating_sub(1));
                if after == 0 {
                    t.hide(w);
                }
            }
        }
        let n = self.windows().len();
        self.focus = focused
            .and_then(|k| {
                self.windows()
                    .iter()
                    .position(|w| w.shown().is_some_and(|b| b.key == k))
            })
            .unwrap_or(self.focus)
            .min(n - 1);
        gone
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::layout::Side;

    const NOW: u64 = 10 * IDLE_LONG_MS;

    fn session(name: &str, idle: u64) -> Session {
        let mut s: Session = serde_json::from_value(serde_json::json!({
            "id": format!("${name}"), "name": name, "panes": [],
            "active": false, "last": NOW - idle,
        }))
        .unwrap();
        s.node = "n".into();
        s
    }

    fn key(name: &str) -> Key {
        Key {
            node: "n".into(),
            user: String::new(),
            name: name.into(),
        }
    }

    fn senders() -> Senders {
        Senders {
            scheduled: vec![Scheduled {
                node: "n".into(),
                session: "nightly".into(),
                name: "Nightly check".into(),
            }],
            seats: vec![Seat {
                node: "n".into(),
                session_id: "$seat".into(),
                relay: "daily".into(),
            }],
            notices: vec![Notice {
                node: "n".into(),
                issue: "bead:n:/p#a-1".into(),
                id: "AH170".into(),
            }],
            unread: vec![],
        }
    }

    /// A node whose launcher offers only the shell.
    fn shells(_: &str) -> Vec<String> {
        vec![String::new()]
    }

    fn names(keys: Vec<Key>) -> Vec<String> {
        keys.into_iter().map(|k| k.name).collect()
    }

    fn ending(t: &Tidy, sel: &Selection) -> Vec<String> {
        names(t.to_end(sel).into_iter().map(|(key, _)| key).collect())
    }

    #[test]
    fn quiet_sessions_can_end_unless_live_work_keeps_them() {
        let mut ws = Workspace::default();
        ws.bind(0, key("gone"), None);
        ws.split(0, Side::Right);
        ws.bind(1, key("shown"), None);
        ws.split(1, Side::Right);
        ws.bind(2, key("typing"), None);
        ws.focus = 2;
        let mut working = session("working", 3 * IDLE_LONG_MS);
        working.active = Some(true);
        let mut asking = session("asking", 3 * IDLE_LONG_MS);
        asking.event = serde_json::from_value(
            serde_json::json!({"kind": "needs-input", "at": 1, "seen": false}),
        )
        .unwrap();
        // A sleep loop prints nothing for days and is still at work; an
        // agent idle at its prompt, or a bare shell, is not.
        let mut sleeper = session("sleeper", 3 * IDLE_LONG_MS);
        sleeper.command = Some("sleep".into());
        let mut agent = session("agent", 3 * IDLE_LONG_MS);
        agent.command = Some("claude".into());
        let mut shell = session("shell", 3 * IDLE_LONG_MS);
        shell.command = Some("bash".into());
        let sessions = [
            session("old", 2 * IDLE_LONG_MS),
            session("fresh", IDLE_LONG_MS / 2),
            // Shown in a window but not typed into: it can end.
            session("shown", 4 * IDLE_LONG_MS),
            session("typing", 4 * IDLE_LONG_MS),
            session("nightly", 2 * IDLE_LONG_MS),
            session("seat", 2 * IDLE_LONG_MS),
            working,
            asking,
            sleeper,
            agent,
            shell,
        ];
        // The lead waits for Close work; one only marked with its issue does not.
        let on = |name: &str, dedicated| {
            let mut s = session(name, 2 * IDLE_LONG_MS);
            s.issue = Some("bead:n:/p#a-1".into());
            s.dedicated = dedicated;
            s
        };
        let sessions = [&sessions[..], &[on("lead", true), on("marked", false)]].concat();
        let agents = |_: &str| vec![String::new(), "claude".to_string()];
        let senders = senders();
        let t = find(
            &ws,
            |k| k.name == "gone",
            &sessions,
            NOW,
            agents,
            Some(&senders),
        );
        assert_eq!(t.ended, [key("gone")]);
        let can: Vec<&str> = t.can_end().map(|r| r.key.name.as_str()).collect();
        assert_eq!(
            can,
            ["shown", "agent", "shell", "old", "marked"],
            "the longest quiet first"
        );
        let kept: Vec<(&str, String)> = t
            .kept()
            .map(|r| (r.key.name.as_str(), r.keep.as_ref().unwrap().words()))
            .collect();
        assert_eq!(
            kept,
            [
                ("typing", "you are typing in it".to_string()),
                ("working", "its agent is working".to_string()),
                ("asking", "waits for your answer".to_string()),
                ("sleeper", "runs sleep".to_string()),
                (
                    "nightly",
                    "scheduled prompt \u{201c}Nightly check\u{201d} sends to it".to_string()
                ),
                (
                    "seat",
                    "relay \u{201c}daily\u{201d} is running in it".to_string()
                ),
                ("lead", "its Completion notice AH170 is open".to_string()),
            ]
        );
        assert_eq!(t.line(), "1 ended session \u{b7} 5 sessions can end");
        // Waved away, it stays quiet until something new joins it.
        let seen = t.texts();
        assert!(!t.news(&seen));
        let more = find(
            &ws,
            |k| k.name == "gone",
            &[session("other", 2 * IDLE_LONG_MS)],
            NOW,
            agents,
            None,
        );
        assert!(more.news(&seen));
        assert!(find(&Workspace::default(), |_| true, &[], NOW, shells, None).is_empty());
    }

    #[test]
    fn a_relay_seat_keeps_its_session_on_its_own_node_by_id() {
        // The relay runs on node "n" and its seat on "m": the seat names
        // its own node and the session's id there.
        let mut far = session("far", 2 * IDLE_LONG_MS);
        far.node = "m".into();
        far.id = "$7".into();
        let mut same_name = session("far", 2 * IDLE_LONG_MS);
        same_name.id = "$9".into();
        let senders = Senders {
            seats: vec![Seat {
                node: "m".into(),
                session_id: "$7".into(),
                relay: "daily".into(),
            }],
            ..Default::default()
        };
        let t = find(
            &Workspace::default(),
            |_| false,
            &[far, same_name],
            NOW,
            shells,
            Some(&senders),
        );
        let kept: Vec<&str> = t.kept().map(|r| r.key.node.as_str()).collect();
        assert_eq!(kept, ["m"]);
        let can: Vec<&str> = t.can_end().map(|r| r.key.node.as_str()).collect();
        assert_eq!(
            can,
            ["n"],
            "a session of the same name on another node is not the seat"
        );
    }

    #[test]
    fn a_node_not_read_keeps_its_quiet_sessions_out_of_reach() {
        let mut far = session("far", 2 * IDLE_LONG_MS);
        far.node = "m".into();
        let senders = Senders {
            unread: vec!["m".into()],
            ..Default::default()
        };
        let t = find(
            &Workspace::default(),
            |_| false,
            &[far, session("near", 2 * IDLE_LONG_MS)],
            NOW,
            shells,
            Some(&senders),
        );
        assert_eq!(
            names(t.can_end().map(|r| r.key.clone()).collect()),
            ["near"]
        );
        let mut sel = t.opening();
        let far = Key {
            node: "m".into(),
            ..key("far")
        };
        t.click(&mut sel, &far.text(), false);
        assert_eq!(
            ending(&t, &sel),
            ["near"],
            "an unread row cannot be selected"
        );
    }

    #[test]
    fn the_list_opens_with_what_can_end_and_a_working_session_is_never_ended() {
        let mut working = session("working", 3 * IDLE_LONG_MS);
        working.active = Some(true);
        let sessions = [
            session("a", 4 * IDLE_LONG_MS),
            session("b", 3 * IDLE_LONG_MS),
            session("c", 2 * IDLE_LONG_MS),
            session("nightly", 2 * IDLE_LONG_MS),
            working,
        ];
        let senders = senders();
        let t = find(
            &Workspace::default(),
            |_| false,
            &sessions,
            NOW,
            shells,
            Some(&senders),
        );
        let mut sel = t.opening();
        assert_eq!(ending(&t, &sel), ["a", "b", "c"]);
        // A click takes one out, and puts it back.
        t.click(&mut sel, &key("b").text(), false);
        assert_eq!(ending(&t, &sel), ["a", "c"]);
        // A kept session can be added; a working one cannot.
        t.click(&mut sel, &key("nightly").text(), false);
        t.click(&mut sel, &key("working").text(), false);
        assert_eq!(ending(&t, &sel), ["a", "c", "nightly"]);
        // Shift+click runs from the last clicked row over the rows that may end.
        let mut sel = Selection::default();
        t.click(&mut sel, &key("a").text(), false);
        t.click(&mut sel, &key("nightly").text(), true);
        assert_eq!(ending(&t, &sel), ["a", "b", "c", "nightly"]);
    }

    /// Another session under a selected one's name is not selected by it.
    #[test]
    fn a_session_that_takes_a_selected_ones_name_is_not_selected() {
        let listed = |sessions: &[Session]| {
            let ws = Workspace::default();
            find(&ws, |_| false, sessions, NOW, shells, None)
        };
        let a = session("a", 3 * IDLE_LONG_MS);
        let sel = listed(std::slice::from_ref(&a)).opening();
        let mut moved = a.clone();
        moved.name = "moved".into();
        let mut b = session("b", 2 * IDLE_LONG_MS);
        b.name = "a".into();
        let now = listed(&[moved, b]);
        let selected = now.rows.iter().filter(|r| now.selected(r, &sel));
        assert_eq!(selected.count(), 0);
    }

    #[test]
    fn a_selected_session_that_starts_asking_drops_out() {
        let sessions = [
            session("a", 3 * IDLE_LONG_MS),
            session("b", 2 * IDLE_LONG_MS),
        ];
        let t = find(
            &Workspace::default(),
            |_| false,
            &sessions,
            NOW,
            shells,
            None,
        );
        let sel = t.opening();
        assert_eq!(ending(&t, &sel), ["a", "b"]);
        // While the list is open, b's agent asks something.
        let mut asking = sessions[1].clone();
        asking.event = serde_json::from_value(
            serde_json::json!({"kind": "needs-input", "at": 1, "seen": false}),
        )
        .unwrap();
        let now = find(
            &Workspace::default(),
            |_| false,
            &[sessions[0].clone(), asking.clone()],
            NOW,
            shells,
            None,
        );
        assert_eq!(ending(&now, &sel), ["a"]);
        // The user may still put it back on purpose.
        let mut sel = sel;
        now.click(&mut sel, &key("b").text(), false);
        assert_eq!(
            ending(&now, &sel),
            ["a", "b"],
            "selected anyway, by the user"
        );
    }

    #[test]
    fn clearing_ended_tags_closes_the_windows_they_leave_empty() {
        let mut ws = Workspace::default();
        ws.bind(0, key("gone"), None);
        ws.split(0, Side::Right);
        ws.bind(1, key("kept"), None);
        ws.bind(1, key("gone-too"), None);
        ws.focus = 1;
        assert_eq!(ws.clear_ended(&[key("gone"), key("gone-too")]), 2);
        assert_eq!(ws.windows().len(), 1);
        assert_eq!(ws.shown(0).unwrap().key, key("kept"));
        assert_eq!(ws.focus, 0);
        // The last window of a tab stays, empty.
        assert_eq!(ws.clear_ended(&[key("kept")]), 1);
        assert_eq!(ws.windows().len(), 1);
        assert!(ws.windows()[0].is_empty());
    }
}
