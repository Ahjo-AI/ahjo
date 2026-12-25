use super::*;

const NOW: &str = "2026-12-18T20:00:00Z";
const LONG_AGO: &str = "2026-12-18T02:00:00Z";
const JUST_NOW: &str = "2026-12-18T19:00:00Z";

fn at(written: &str) -> Timestamp {
    written.parse().unwrap()
}

fn reference(id: &str) -> String {
    format!("bead:n1:/p#{id}")
}

fn bead(id: &str, status: &str) -> Item {
    Item {
        reference: reference(id),
        id: id.into(),
        title: id.into(),
        status: status.into(),
        kind: Some("task".into()),
        updated: LONG_AGO.into(),
        started: (status == "in_progress").then(|| LONG_AGO.into()),
        ..serde_json::from_value(serde_json::json!({
            "reference": "", "id": "", "title": "", "status": "", "kind": null, "priority": null,
            "url": null, "author": null, "assignees": [], "labels": [], "created": "",
            "updated": "", "closed": null, "body": "", "family": crate::Family::default(),
        }))
        .unwrap()
    }
}

/// `item` led by the session `name`, written as an agent signs.
fn led(mut item: Item, name: &str) -> Item {
    item.assignees = vec![format!("{name} · claude-code · some-model · medium · 1a2b")];
    item
}

fn labelled(mut item: Item, label: &str) -> Item {
    item.labels.push(label.into());
    item
}

fn blocked_by(mut item: Item, blockers: &[&str]) -> Item {
    item.family.blockers = blockers.iter().map(|b| reference(b)).collect();
    item
}

fn session(name: &str, mark: Option<&str>, last: &str) -> Worker {
    Worker {
        name: name.into(),
        issue: mark.map(reference),
        working: false,
        last_output: Some(at(last)),
    }
}

fn working(name: &str, mark: Option<&str>) -> Worker {
    Worker {
        working: true,
        ..session(name, mark, NOW)
    }
}

fn run(issue: &str, status: &str) -> OpenRun {
    OpenRun {
        name: "verified-change 3".into(),
        issue: reference(issue),
        status: status.into(),
    }
}

fn live(sessions: Vec<Worker>, runs: Vec<OpenRun>) -> Live {
    Live {
        sessions: Some(sessions),
        runs: Some(runs),
    }
}

/// How the first of `items` stands, as its words and its why.
fn stands(items: &[Item], live: &Live) -> (&'static str, String) {
    let standing = Board::of(items, "needs-anna", live, at(NOW)).standing(&items[0]);
    (standing.words(), standing.why)
}

#[track_caller]
fn check(items: &[Item], live: &Live, words: &str, why: &str) {
    assert_eq!(stands(items, live), (words, why.to_owned()));
}

#[test]
fn the_cases_of_the_audit_of_2026_12_18() {
    let started = |id| bead(id, "in_progress");
    let quiet = live(vec![session("lead", None, LONG_AGO)], vec![]);
    let stopped = "lead quiet since 2026-12-18 02:00 UTC";
    // Stopped under two hours ago, then for longer.
    let recent = live(vec![session("lead", None, JUST_NOW)], vec![]);
    check(&[led(started("a"), "lead")], &recent, "moving", "lead");
    check(&[led(started("a"), "lead")], &quiet, "stopped", stopped);
    // An open ask.
    let asked = labelled(led(started("a"), "lead"), "ask-AH155");
    check(&[asked], &quiet, "waits", "on you: AH155");
    // Its blocker closed, and its lead did not go on.
    let mut blocker = bead("b", "closed");
    blocker.closed = Some("2026-12-17T10:00:00Z".into());
    let released = blocked_by(led(started("a"), "lead"), &["b"]);
    check(&[released, blocker], &quiet, "stopped", stopped);
    // An epic whose children carry it, and one that has none left.
    let mut epic = led(started("a"), "gone");
    epic.kind = Some("epic".into());
    epic.family.children = vec![reference("b")];
    check(
        &[epic.clone(), bead("b", "open")],
        &quiet,
        "through its children",
        "1 open",
    );
    check(
        &[epic, bead("b", "closed")],
        &quiet,
        "nobody on it",
        "gone has no live session",
    );
    // A lead never recorded, and work never started.
    check(&[started("a")], &quiet, "nobody on it", "");
    check(&[bead("a", "open")], &quiet, "not started", "");
}

#[test]
fn a_blocked_issue_says_what_it_waits_for_whoever_works_on_it() {
    let helper = live(
        vec![working("helper", Some("a"))],
        vec![run("a", "running")],
    );
    let root = blocked_by(bead("a", "blocked"), &["b"]);
    check(
        &[root.clone(), bead("b", "in_progress")],
        &helper,
        "waits",
        "on b",
    );
    let mut closed = bead("b", "closed");
    closed.closed = Some("2026-12-17T10:00:00Z".into());
    let since = "since 2026-12-17";
    check(&[root.clone(), closed.clone()], &helper, "can go on", since);
    // A question still open holds it.
    let asked = labelled(root.clone(), "ask-AH9");
    let on_you = "on you: AH9";
    check(&[asked, closed.clone()], &helper, "waits", on_you);
    let told = labelled(root, "notice-AH170");
    check(&[told, closed], &helper, "can go on", since);
    let bare = bead("a", "blocked");
    check(
        std::slice::from_ref(&bare),
        &helper,
        "names no condition",
        "",
    );
    let by_hand = labelled(bare, "needs-anna");
    check(std::slice::from_ref(&by_hand), &helper, "no open ask", "");
    // Another label than the node's own says nothing of it.
    let other = labelled(bead("a", "blocked"), crate::WAITS_ON_USER);
    check(&[other], &helper, "names no condition", "");
    let asked = labelled(by_hand, "ask-AH9");
    check(&[asked], &helper, "waits", "on you: AH9");
}

#[test]
fn a_wait_says_when_nothing_will_end_it() {
    let nobody = live(vec![], vec![]);
    let mut root = blocked_by(bead("a", "blocked"), &["b", "c", "elsewhere-1"]);
    root.family.children = vec![reference("c")];
    check(
        &[root, bead("b", "open"), bead("c", "in_progress")],
        &nobody,
        "waits",
        "on b (nobody has it), on c (its own child), on elsewhere-1",
    );
}

#[test]
fn a_date_waits_until_it_passes() {
    let nobody = live(vec![], vec![]);
    let dated = |status, until: &str| Item {
        until: Some(until.into()),
        ..bead("a", status)
    };
    let (future, past) = ("2026-12-21T00:00:00Z", "2026-12-16T19:00:00Z");
    let until = "until 2026-12-21";
    check(&[dated("deferred", future)], &nobody, "put off", until);
    check(&[dated("in_progress", future)], &nobody, "waits", until);
    check(&[dated("blocked", future)], &nobody, "waits", until);
    let since = "since 2026-12-16";
    check(&[dated("deferred", past)], &nobody, "due", since);
    check(&[dated("blocked", past)], &nobody, "due", since);
    check(&[bead("a", "deferred")], &nobody, "put off", "");
}

#[test]
fn the_mark_says_what_a_lead_is_on() {
    let a = || led(bead("a", "in_progress"), "lead");
    // At work, on something else.
    let elsewhere = live(vec![working("lead", Some("b"))], vec![]);
    check(
        &[a(), bead("b", "in_progress")],
        &elsewhere,
        "lead is on something else",
        "lead is on b",
    );
    // Another session took it over.
    let sessions = vec![working("lead", Some("b")), working("next", Some("a"))];
    let items = [a(), bead("b", "in_progress")];
    check(&items, &live(sessions, vec![]), "moving", "next");
    // It went over only now.
    let touched = Item {
        updated: JUST_NOW.into(),
        ..a()
    };
    check(&[touched], &elsewhere, "moving", "lead");
    // On a child of it, or on what it is part of.
    let mut child = bead("b", "in_progress");
    child.family.parent = Some(reference("a"));
    check(&[a(), child], &elsewhere, "moving", "lead");
    let mut part = a();
    part.family.parent = Some(reference("b"));
    check(
        &[part, bead("b", "in_progress")],
        &elsewhere,
        "moving",
        "lead",
    );
}

#[test]
fn a_stale_assignee_gives_way_to_the_sessions_marked_with_the_issue() {
    let a = || led(bead("a", "in_progress"), "old-name");
    // Renamed: its mark stayed.
    let renamed = live(vec![working("new-name", Some("a"))], vec![]);
    check(&[a()], &renamed, "moving", "new-name");
    let quiet = |name| session(name, Some("a"), LONG_AGO);
    check(
        &[a()],
        &live(vec![quiet("one")], vec![]),
        "stopped",
        "one quiet since 2026-12-18 02:00 UTC",
    );
    // Of several nobody can say which leads.
    check(
        &[a()],
        &live(vec![quiet("one"), quiet("two")], vec![]),
        "nobody on it",
        "started for it and quiet: one, two",
    );
    let one_works = live(vec![quiet("one"), working("two", Some("a"))], vec![]);
    check(&[a()], &one_works, "moving", "two");
}

#[test]
fn work_put_back_to_open_needs_a_look_and_work_never_started_does_not() {
    let nobody = live(vec![], vec![]);
    let put_back = Item {
        started: Some(LONG_AGO.into()),
        ..bead("a", "open")
    };
    check(&[put_back], &nobody, "started and put back", "");
    // An assignee at work is on this only when its mark says so.
    let open = led(bead("a", "open"), "lead");
    let unmarked = live(vec![working("lead", None)], vec![]);
    check(std::slice::from_ref(&open), &unmarked, "not started", "");
    let marked = live(vec![working("lead", Some("a"))], vec![]);
    check(&[open], &marked, "moving", "lead");
}

#[test]
fn a_run_moves_its_issue_waits_at_a_gate_and_is_flagged_when_blocked_with_its_lead_away() {
    let a = || led(bead("a", "in_progress"), "lead");
    let with = |worker: Worker, status| live(vec![worker], vec![run("a", status)]);
    let away = || session("lead", None, LONG_AGO);
    let named = "run verified-change 3";
    check(&[a()], &with(away(), "running"), "moving", named);
    // It moves though the issue names a wait as well.
    let asked = labelled(a(), "ask-AH9");
    check(&[asked], &with(away(), "running"), "moving", named);
    let gate = with(away(), "waiting_user");
    check(&[a()], &gate, "waits", "on you: run verified-change 3");
    check(&[a()], &with(away(), "blocked"), "run blocked", named);
    let at_work = with(working("lead", None), "blocked");
    check(&[a()], &at_work, "moving", "lead");
}

#[test]
fn what_could_not_be_read_flags_nothing_that_rests_on_it() {
    let a = || led(bead("a", "in_progress"), "lead");
    let blind = Live::default();
    let unread = "sessions and runs could not be read";
    check(&[a()], &blind, "not known", unread);
    let runs_only = Live {
        sessions: None,
        runs: Some(vec![run("a", "blocked")]),
    };
    let unread = "sessions could not be read";
    check(&[a()], &runs_only, "not known", unread);
    let by_hand = labelled(a(), "needs-anna");
    check(
        std::slice::from_ref(&by_hand),
        &runs_only,
        "not known",
        unread,
    );
    let sessions_only = Live {
        sessions: Some(vec![]),
        runs: None,
    };
    let unread = "runs could not be read";
    check(&[by_hand], &sessions_only, "not known", unread);
    // What the issues alone say stands.
    check(&[bead("a", "blocked")], &blind, "names no condition", "");
    check(&[bead("a", "open")], &blind, "not started", "");
    let waits = blocked_by(bead("a", "blocked"), &["b"]);
    check(&[waits, bead("b", "open")], &blind, "waits", "on b");
}
