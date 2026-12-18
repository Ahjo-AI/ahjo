//! `event_list` through a testkit node, against fake `journalctl`,
//! `systemctl` and `git` the test writes, a setup folder and a private
//! workspace planted in the test's own folder: no real journal, systemd
//! or repository is read.
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};

use ahjo_host_contract::events::{EventsListed, MachineEventKind, MachineEventSource};
use ahjo_testkit::{
    node::Node,
    tmux::{stubbed_path, write_script},
};
use serde_json::{Value, json};

const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;

const FAILED: &str = "d9b373ed55a64feb8242e02dbe79a49c";
const EXITED: &str = "98e322203f7a4ed290d09fe03c09fe15";
const RESTART: &str = "5eb03494b6584870a536b337290809b3";
const JOB_DONE: &str = "39f53479d3a045ac8e11786248231fbf";

/// The journals, as journalctl matches them: only lines from `--since`
/// to `--until` whose `MESSAGE_ID` is one of those asked and that hold
/// every other field match asked, with only the fields `--output-fields`
/// names (and the `__` ones). A journal the test wrote no file for may
/// not be read. Its lines are flat objects of strings with no comma.
const JOURNALCTL: &str = r#"#!/bin/sh
here=$(dirname "$0")
scope=system
if [ "$1" = --user ]; then scope=user; shift; fi
echo "$scope $*" >>"$here/journalctl.calls"
if [ "$1" = --system ]; then shift; fi
if [ ! -f "$here/$scope.journal" ]; then
  echo 'No journal files were opened due to insufficient permissions.' >&2
  exit 1
fi
for a; do
  if [ "$a" = --list-boots ]; then cat "$here/$scope.boots"; exit 0; fi
done
since=0
until=99999999999
ids=
matches=
fields=
for a; do
  case "$a" in
  --since=@*) since=${a#--since=@} ;;
  --until=@*) until=${a#--until=@} ;;
  --output-fields=*) fields=$(echo "${a#--output-fields=}" | tr , ' ') ;;
  MESSAGE_ID=*) ids="$ids ${a#MESSAGE_ID=}" ;;
  [A-Z_]*=*) matches="$matches $a" ;;
  esac
done
[ -n "$ids" ] || { echo 'a whole journal was asked for' >&2; exit 1; }
[ -n "$fields" ] || { echo 'every field was asked for' >&2; exit 1; }
awk -v since="$since" -v until="$until" -v ids="$ids" -v matches="$matches" -v fields="$fields" '
function only(line,   body, n, parts, i, key, out) {
  body = substr(line, 3, length(line) - 4)
  n = split(body, parts, "\",\"")
  out = ""
  for (i = 1; i <= n; i++) {
    key = parts[i]
    sub(/":".*/, "", key)
    if (key ~ /^__/ || index(" " fields " ", " " key " ")) out = out (out == "" ? "" : "\",\"") parts[i]
  }
  return "{\"" out "\"}"
}
{
  if (!match($0, /"__REALTIME_TIMESTAMP":"[0-9]+"/)) next
  at = substr($0, RSTART + 24, RLENGTH - 25) / 1000000
  if (!match($0, /"MESSAGE_ID":"[0-9a-f]+"/)) next
  id = substr($0, RSTART + 14, RLENGTH - 15)
  if (at < since || at > until || !index(ids, id)) next
  n = split(matches, m, " ")
  for (i = 1; i <= n; i++) {
    eq = index(m[i], "=")
    if (!index($0, "\"" substr(m[i], 1, eq - 1) "\":\"" substr(m[i], eq + 1) "\"")) next
  }
  print only($0)
}' "$here/$scope.journal"
"#;

/// systemctl as it answers this node's user: the unit files it lists, and
/// `show` a block for each unit asked, from the file of its name.
const SYSTEMCTL: &str = r#"#!/bin/sh
here=$(dirname "$0")
scope=system
if [ "$1" = --user ]; then scope=user; shift; fi
echo "$scope $*" >>"$here/systemctl.calls"
case "$1" in
list-unit-files) cat "$here/$scope.files" ;;
list-units) echo '[]' ;;
show)
  shift
  for a; do
    case "$a" in -*) continue ;; esac
    # As systemd does for a unit it cannot find.
    [ -f "$here/$scope/$a" ] || printf 'Id=%s\nLoadState=not-found\n' "$a"
    [ -f "$here/$scope/$a" ] && { grep -qs '^Id=' "$here/$scope/$a" || echo "Id=$a"; cat "$here/$scope/$a"; }
    echo
  done ;;
*) exit 1 ;;
esac
"#;

/// git in the setup folder: when `boot.toml` began, and its history.
const GIT: &str = r#"#!/bin/sh
here=$(dirname "$0")
echo "$*" >>"$here/git.calls"
case "$*" in
*--diff-filter=A*) cat "$here/began" ;;
*" log "*|log*) cat "$here/boot.log" ;;
*) exit 1 ;;
esac
"#;

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

fn me() -> String {
    let out = std::process::Command::new("id")
        .arg("-un")
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// A line the user's systemd logged in its journal.
fn line(cursor: &str, at: u64, id: &str, unit: &str, run: &str, more: Value) -> String {
    let mut e = json!({
        "__CURSOR": cursor,
        "__REALTIME_TIMESTAMP": (at * 1000).to_string(),
        "MESSAGE_ID": id,
        "USER_UNIT": unit,
        "USER_INVOCATION_ID": run,
        "MESSAGE": format!("{unit}: said {cursor}"),
        "_SYSTEMD_USER_UNIT": "init.scope",
        "_COMM": "systemd",
    });
    e.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    e.to_string()
}

struct Machine {
    dir: PathBuf,
    fakes: PathBuf,
    hideaway: PathBuf,
    now: u64,
}

impl Machine {
    fn write(&self, name: &str, text: impl AsRef<str>) {
        let path = self.fakes.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text.as_ref()).unwrap();
    }

    /// The user's list of boots: the oldest kept `oldest` ago.
    fn boots(&self, oldest: u64) {
        let us = |ms: u64| ms * 1000;
        let now = self.now;
        self.write(
            "user.boots",
            json!([
                {"index": -2, "boot_id": "aaaaaaaa11", "first_entry": us(now - oldest), "last_entry": us(now - 9 * DAY)},
                {"index": -1, "boot_id": "bbbbbbbb22", "first_entry": us(now - 8 * DAY), "last_entry": us(now - 5 * DAY)},
                {"index": 0, "boot_id": "cccccccc33", "first_entry": us(now - 5 * DAY + HOUR), "last_entry": us(now)},
            ])
            .to_string(),
        );
    }
}

/// The fakes, the setup folder and the private workspace, in `dir`.
fn machine(dir: &Path) -> Machine {
    let fakes = dir.join("fakes");
    let setup = dir.join("host-setup");
    let hideaway = dir.join("hideaway");
    for d in [&fakes, &setup.join(".git"), &hideaway] {
        std::fs::create_dir_all(d).unwrap();
    }
    let m = Machine {
        dir: dir.to_owned(),
        fakes,
        hideaway,
        now: now_ms(),
    };
    write_script(&m.fakes.join("journalctl"), JOURNALCTL);
    write_script(&m.fakes.join("systemctl"), SYSTEMCTL);
    write_script(&m.fakes.join("git"), GIT);
    std::fs::write(
        dir.join("private-workspaces.json"),
        json!({"roots": [{"path": m.hideaway}]}).to_string(),
    )
    .unwrap();
    let files = json!(
        [
            "web.service",
            "backup.timer",
            "backup.service",
            "quiet.service",
            "desk@hideaway.service"
        ]
        .iter()
        .map(|n| json!({"unit_file": n, "state": "enabled", "preset": null}))
        .collect::<Vec<_>>()
    );
    m.write("user.files", files.to_string());
    m.write("system.files", "[]");
    let unit = |id: &str, more: &str| {
        format!(
            "Description={id} does its work\nLoadState=loaded\nActiveState=active\nSubState=running\n\
             Result=success\nUnitFileState=enabled\nFragmentPath=/etc/systemd/user/{id}\nTransient=no\n{more}"
        )
    };
    m.write("user/web.service", unit("web.service", ""));
    m.write(
        "user/backup.timer",
        unit("backup.timer", "Triggers=backup.service\n"),
    );
    m.write("user/backup.service", unit("backup.service", ""));
    // Private by a path in what systemd says of it.
    m.write(
        "user/quiet.service",
        unit(
            "quiet.service",
            &format!("WorkingDirectory={}/desk\n", m.hideaway.display()),
        ),
    );
    // Private by its name.
    m.write(
        "user/desk@hideaway.service",
        unit("desk@hideaway.service", ""),
    );
    // Asked by an alias whose own name says nothing: private by the
    // unit's other name.
    m.write(
        "user/sync.service",
        "Id=hideaway-sync.service\nNames=hideaway-sync.service sync.service\n\
         FragmentPath=/etc/systemd/user/hideaway-sync.service\n",
    );

    let now = m.now;
    let secret = format!("cannot open {}/notes.txt", m.hideaway.display());
    let journal = [
        // Before the window: never read.
        line(
            "c0",
            now - 100 * DAY,
            FAILED,
            "web.service",
            "old",
            json!({"UNIT_RESULT": "exit-code"}),
        ),
        // One run that exited, failed and was restarted: one event.
        line(
            "c1",
            now - 3 * DAY,
            EXITED,
            "web.service",
            "a",
            json!({"EXIT_CODE": "exited", "EXIT_STATUS": "1"}),
        ),
        line(
            "c2",
            now - 3 * DAY + 1,
            FAILED,
            "web.service",
            "a",
            json!({"UNIT_RESULT": "exit-code"}),
        ),
        line(
            "c3",
            now - 3 * DAY + 100,
            RESTART,
            "web.service",
            "a",
            json!({"N_RESTARTS": "1"}),
        ),
        // Not a message the reader asks for.
        line(
            "c4",
            now - 3 * DAY + 200,
            JOB_DONE,
            "web.service",
            "a2",
            json!({}),
        ),
        line(
            "c5",
            now - 2 * DAY,
            FAILED,
            "web.service",
            "b",
            json!({"UNIT_RESULT": "signal"}),
        ),
        line(
            "c6",
            now - DAY,
            FAILED,
            "backup.service",
            "d",
            json!({"UNIT_RESULT": "exit-code"}),
        ),
        line(
            "c7",
            now - 12 * HOUR,
            FAILED,
            "desk@hideaway.service",
            "e",
            json!({"UNIT_RESULT": "exit-code", "MESSAGE": secret}),
        ),
        line(
            "c8",
            now - 6 * HOUR,
            RESTART,
            "quiet.service",
            "f",
            json!({"N_RESTARTS": "4", "MESSAGE": secret}),
        ),
        // A program of the user's that logs a line as if systemd did:
        // not systemd's, never read.
        line(
            "c9",
            now - 5 * HOUR,
            FAILED,
            "web.service",
            "x",
            json!({"UNIT_RESULT": "exit-code", "_SYSTEMD_USER_UNIT": "forger.service"}),
        ),
        // A heavy job's scope, which Host's records tell.
        line(
            "c10",
            now - 7 * HOUR,
            FAILED,
            "heavy-abc.scope",
            "h",
            json!({"UNIT_RESULT": "oom-kill"}),
        ),
        // An alias of a private workspace's unit.
        line(
            "c12",
            now - 9 * HOUR,
            FAILED,
            "sync.service",
            "s",
            json!({"UNIT_RESULT": "exit-code", "MESSAGE": secret}),
        ),
        // A terminal pane's scope: no scope is a unit's failure.
        line(
            "c11",
            now - 8 * HOUR,
            FAILED,
            "tmux-spawn-1234.scope",
            "p",
            json!({"UNIT_RESULT": "exit-code"}),
        ),
    ];
    m.write("user.journal", journal.join("\n") + "\n");
    m.boots(40 * DAY);

    // boot.toml's history: made with web.service, then a private desk
    // added and a unit gone, then a desk renamed, quiet.service added
    // (private by where systemd says it works) and web.service no longer
    // started at boot.
    let user = me();
    let secs = |ms: u64| ms / 1000;
    let hidden_source = format!("{}/desk@.service", m.hideaway.display());
    let log = format!(
        "\u{1e}c3333333 {t3}\n\ndiff --git a/boot.toml b/boot.toml\n@@ -1,4 +1,5 @@\n [{user}]\n\
         -\"web.service\" = {{ source = \"units/web.service\", boot = true }}\n\
         +\"web.service\" = {{ source = \"units/web.service\", boot = false }}\n\
         +\"quiet.service\" = {{ source = \"units/quiet.service\" }}\n\
         -\"desk@one.service\" = {{ source = \"/srv/desk/desk@.service\", boot = true }}\n\
         +\"desk@two.service\" = {{ source = \"/srv/desk/desk@.service\", boot = true }}\n \
         \"desk@hideaway.service\" = {{ source = \"{hidden_source}\", boot = true }}\n\
         \u{1e}c2222222 {t2}\n\ndiff --git a/boot.toml b/boot.toml\n@@ -1,4 +1,4 @@\n [{user}]\n \
         \"web.service\" = {{ source = \"units/web.service\", boot = true }}\n \
         \"desk@one.service\" = {{ source = \"/srv/desk/desk@.service\", boot = true }}\n\
         -\"gone.service\" = {{ source = \"units/gone.service\" }}\n\
         +\"desk@hideaway.service\" = {{ source = \"{hidden_source}\", boot = true }}\n\
         \u{1e}c1111111 {t1}\n\ndiff --git a/boot.toml b/boot.toml\n@@ -0,0 +1,4 @@\n+[{user}]\n\
         +\"web.service\" = {{ source = \"units/web.service\", boot = true }}\n\
         +\"desk@one.service\" = {{ source = \"/srv/desk/desk@.service\", boot = true }}\n\
         +\"gone.service\" = {{ source = \"units/gone.service\" }}\n",
        t3 = secs(now - 4 * HOUR),
        t2 = secs(now - 10 * DAY),
        t1 = secs(now - 20 * DAY),
    );
    m.write("boot.log", log);
    std::fs::write(
        setup.join("boot.toml"),
        format!("[{user}]\n\"web.service\" = {{ source = \"units/web.service\", boot = true }}\n"),
    )
    .unwrap();
    m.write("began", format!("{}\n", secs(now - 20 * DAY)));
    std::fs::write(
        dir.join("boot-check.txt"),
        "unit gone.service: not linked\nfile wsl.conf: differs from wsl/wsl.conf\n",
    )
    .unwrap();
    // SAFETY: nextest runs each test in a process of its own, and this is
    // set before the node runs any program.
    unsafe { std::env::set_var("PATH", stubbed_path(&m.fakes)) };
    m
}

async fn start(m: &Machine) -> Node {
    let config = format!(
        "[host]\nsetup = {:?}\nboot_check = {:?}\nprivate_workspaces = {:?}\n",
        m.dir.join("host-setup").display().to_string(),
        m.dir.join("boot-check.txt").display().to_string(),
        m.dir.join("private-workspaces.json").display().to_string(),
    );
    Node::start_in(m.dir.clone(), &[ahjo_host::LISTING], &config)
        .await
        .unwrap()
}

async fn list(node: &Node, args: Value) -> EventsListed {
    let answer = node.call("event_list", args).await.unwrap();
    serde_json::from_value(answer).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn events_are_read_from_their_sources_once_each_newest_first() {
    let m = machine(&ahjo_testkit::fresh_dir("host-events"));
    let node = start(&m).await;
    let listed = list(&node, json!({})).await;
    let seen: Vec<_> = listed
        .events
        .iter()
        .map(|e| (e.kind, e.source, e.unit.as_deref(), e.text.as_str()))
        .collect();
    let checked = listed.events[0].at;
    use MachineEventKind as K;
    use MachineEventSource as S;
    assert_eq!(
        seen,
        [
            (K::Software, S::BootCheck, None, "gone.service not linked"),
            (K::Software, S::BootCheck, None, "wsl.conf differs"),
            // One commit's, by id.
            (
                K::Changed,
                S::SetupHistory,
                Some("desk@two.service"),
                "one desk renamed two desk"
            ),
            (
                K::Added,
                S::SetupHistory,
                Some("quiet.service"),
                "quiet added to the host's setup"
            ),
            (
                K::Changed,
                S::SetupHistory,
                Some("web.service"),
                "web changed in the host's setup"
            ),
            (
                K::Restart,
                S::SystemdJournal,
                Some("quiet.service"),
                "quiet was restarted"
            ),
            (
                K::Failure,
                S::SystemdJournal,
                Some("sync.service"),
                "sync failed"
            ),
            (
                K::Failure,
                S::SystemdJournal,
                Some("desk@hideaway.service"),
                "hideaway desk failed"
            ),
            (
                K::Failure,
                S::SystemdJournal,
                Some("backup.service"),
                "backup failed"
            ),
            (
                K::Failure,
                S::SystemdJournal,
                Some("web.service"),
                "web failed: killed"
            ),
            (
                K::Restart,
                S::SystemdJournal,
                Some("web.service"),
                "web failed and was restarted"
            ),
            (
                K::Boot,
                S::BootList,
                None,
                "The machine started (boot cccccccc)"
            ),
            (
                K::Boot,
                S::BootList,
                None,
                "The machine started (boot bbbbbbbb)"
            ),
            (
                K::Added,
                S::SetupHistory,
                Some("desk@hideaway.service"),
                "hideaway desk added to the host's setup"
            ),
            (
                K::Removed,
                S::SetupHistory,
                Some("gone.service"),
                "gone removed from the host's setup"
            ),
            // One commit's, by id.
            (
                K::Added,
                S::SetupHistory,
                Some("desk@one.service"),
                "one desk added to the host's setup"
            ),
            (
                K::Added,
                S::SetupHistory,
                Some("gone.service"),
                "gone added to the host's setup"
            ),
            (
                K::Added,
                S::SetupHistory,
                Some("web.service"),
                "web added to the host's setup"
            ),
        ],
        "one event an occurrence, newest first; the boot check's at its report's time ({checked})"
    );
    assert_eq!(listed.left_out, 0);

    // A restart systemd logged in three lines is one event, named by its
    // first line's cursor.
    let restart = listed.events.iter().find(|e| e.id == "journal:c1").unwrap();
    assert_eq!(restart.at, m.now - 3 * DAY);
    assert!(
        restart.detail.contains("restart 1 in a row"),
        "{}",
        restart.detail
    );
    assert!(
        restart.detail.contains("web.service: said c3"),
        "{}",
        restart.detail
    );
    assert_eq!(restart.process.as_deref(), Some("user/web.service"));
    // A timer's service shows as the timer's row.
    let backup = listed.events.iter().find(|e| e.id == "journal:c6").unwrap();
    assert_eq!(backup.process.as_deref(), Some("user/backup.timer"));

    // A private workspace's unit, by name or by path: its name and state,
    // never what it logged or a path.
    let hidden = m.hideaway.display().to_string();
    for id in [
        "journal:c7",
        "journal:c8",
        "journal:c12",
        "setup:c2222222:user/desk@hideaway.service",
        "setup:c3333333:user/quiet.service",
    ] {
        let e = listed
            .events
            .iter()
            .find(|e| e.id == *id)
            .unwrap_or_else(|| panic!("{id}"));
        assert!(e.is_private, "{id}");
        assert_eq!(e.owner, None, "{id}");
        for words in [&e.text, &e.detail] {
            assert!(
                !words.contains("cannot open")
                    && !words.contains(&hidden)
                    && !words.contains("said"),
                "{id}: {words}"
            );
        }
    }
    let web = listed
        .events
        .iter()
        .find(|e| e.id == "setup:c1111111:user/web.service")
        .unwrap();
    assert!(!web.is_private);
    assert!(web.detail.contains("units/web.service"), "{}", web.detail);
    assert_eq!(web.owner.as_deref(), Some("host-setup"));
    let changed = listed
        .events
        .iter()
        .find(|e| e.id == "setup:c3333333:user/web.service")
        .unwrap();
    assert!(
        changed
            .detail
            .contains("changed web.service (started at boot to started when asked)"),
        "{}",
        changed.detail
    );

    // The journal is read by message id, time and systemd's own lines,
    // never whole.
    let calls = std::fs::read_to_string(m.fakes.join("journalctl.calls")).unwrap();
    for asked in calls.lines().filter(|l| !l.contains("--list-boots")) {
        assert!(
            asked.contains(&format!("MESSAGE_ID={FAILED}"))
                && asked.contains(&format!("MESSAGE_ID={RESTART}"))
                && asked.contains("--since=@"),
            "{asked}"
        );
    }
    assert!(
        calls.contains("user --output=json") && calls.contains("_SYSTEMD_USER_UNIT=init.scope"),
        "{calls}"
    );
    // systemctl is told where the names it is asked whether private
    // begin.
    let shown = std::fs::read_to_string(m.fakes.join("systemctl.calls")).unwrap();
    let asked: Vec<_> = shown
        .lines()
        .filter(|l| l.contains("--property=Id,Names,"))
        .collect();
    assert!(!asked.is_empty(), "{shown}");
    for show in asked {
        assert!(show.contains(" -- "), "{show}");
    }

    // What each source reaches: the user's journal from its oldest boot,
    // 40 days back; the system's could not be read and says so.
    let source = |s: MachineEventSource| listed.sources.iter().find(|r| r.source == s).unwrap();
    let journal = source(S::SystemdJournal);
    assert_eq!(journal.holds_from, Some(m.now - 40 * DAY));
    assert!(
        journal
            .not_read
            .as_deref()
            .unwrap()
            .contains("the system's journal")
    );
    assert_eq!(source(S::BootList).holds_from, Some(m.now - 40 * DAY));
    assert_eq!(
        source(S::SetupHistory).holds_from,
        Some(m.now / 1000 * 1000 - 20 * DAY)
    );
    assert!(
        source(S::JobRecords)
            .not_read
            .as_deref()
            .unwrap()
            .contains("[host] records")
    );
    assert!(source(S::SoftwareReading).not_read.is_some());

    // Read again, every event keeps its id.
    let again = list(&node, json!({})).await;
    let ids = |l: &EventsListed| l.events.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
    assert_eq!(ids(&again), ids(&listed));
}

#[tokio::test(flavor = "multi_thread")]
async fn events_are_filtered_by_kind_unit_time_and_limit() {
    let m = machine(&ahjo_testkit::fresh_dir("host-events-filters"));
    let node = start(&m).await;
    let kinds = |l: &EventsListed| l.events.iter().map(|e| e.kind).collect::<Vec<_>>();

    let boots = list(&node, json!({"kinds": ["boot"]})).await;
    assert_eq!(
        kinds(&boots),
        [MachineEventKind::Boot, MachineEventKind::Boot]
    );
    let read: Vec<_> = boots.sources.iter().map(|s| s.source).collect();
    assert_eq!(
        read,
        [MachineEventSource::BootList],
        "only the sources the kinds need"
    );
    let journal = std::fs::read_to_string(m.fakes.join("journalctl.calls")).unwrap();
    assert!(
        journal.lines().all(|l| l.contains("--list-boots")),
        "{journal}"
    );

    let web = list(
        &node,
        json!({"unit": "user/web.service", "kinds": ["failure", "restart"]}),
    )
    .await;
    let ids: Vec<_> = web.events.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["journal:c5", "journal:c1"]);
    let by_name = list(&node, json!({"unit": "web.service"})).await;
    assert_eq!(
        by_name.events.len(),
        4,
        "its failures and its setup's adding and changing"
    );
    let elsewhere = list(&node, json!({"unit": "system/web.service"})).await;
    assert!(
        elsewhere.events.is_empty(),
        "the system's web.service is another unit"
    );
    let timer = list(&node, json!({"unit": "user/backup.timer"})).await;
    assert_eq!(
        timer.events.len(),
        1,
        "a timer's row gives its service's failure"
    );

    let window = list(
        &node,
        json!({"from": m.now - 4 * DAY, "until": m.now - 2 * DAY + 1, "kinds": ["failure", "restart"]}),
    )
    .await;
    let ids: Vec<_> = window.events.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["journal:c5", "journal:c1"]);
    // A run that began before the window is not in it, though its later
    // lines are: one occurrence, one time, whatever the window.
    let later = list(
        &node,
        json!({"from": m.now - 3 * DAY + 50, "until": m.now - 2 * DAY + 1, "kinds": ["failure", "restart"]}),
    )
    .await;
    let ids: Vec<_> = later.events.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["journal:c5"]);

    let cut = list(&node, json!({"limit": 3})).await;
    assert_eq!((cut.events.len(), cut.left_out), (3, 15));
    let too_many = node
        .call("event_list", json!({"limit": 5001}))
        .await
        .unwrap_err();
    assert_eq!(too_many.code, ahjo_host_contract::BAD_REQUEST);
    assert!(too_many.message.contains("5000"), "{}", too_many.message);

    let refused = node
        .call("event_list", json!({"from": m.now, "until": m.now - 1}))
        .await
        .unwrap_err();
    assert_eq!(refused.code, ahjo_host_contract::BAD_REQUEST);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_holding_90_days_names_no_oldest_time() {
    let m = machine(&ahjo_testkit::fresh_dir("host-events-reach"));
    m.boots(120 * DAY);
    let node = start(&m).await;
    let listed = list(&node, json!({"kinds": ["failure", "boot"]})).await;
    for source in &listed.sources {
        assert_eq!(source.holds_from, None, "{source:?}");
    }
}

/// A unit systemd cannot find any more says nothing that tells it apart
/// from a private workspace's: its events are told as private.
#[tokio::test(flavor = "multi_thread")]
async fn a_unit_systemd_cannot_find_is_told_as_private() {
    let m = machine(&ahjo_testkit::fresh_dir("host-events-not-found"));
    let secret = format!("cannot open {}/notes.txt", m.hideaway.display());
    let journal = std::fs::read_to_string(m.fakes.join("user.journal")).unwrap()
        + &line(
            "c20",
            m.now - 10 * HOUR,
            FAILED,
            "vanished.service",
            "v",
            json!({"UNIT_RESULT": "exit-code", "MESSAGE": secret}),
        )
        + "\n";
    m.write("user.journal", journal);
    let node = start(&m).await;
    let listed = list(&node, json!({"kinds": ["failure"]})).await;
    let e = listed
        .events
        .iter()
        .find(|e| e.id == "journal:c20")
        .expect("the vanished unit's failure");
    assert!(e.is_private, "{e:?}");
    assert_eq!(e.owner, None);
    assert!(!e.detail.contains("cannot open"), "{e:?}");
    let web = listed.events.iter().find(|e| e.id == "journal:c6").unwrap();
    assert!(
        !web.is_private,
        "a unit systemd finds is told by what it says"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_private_list_every_unit_is_told_as_private() {
    let m = machine(&ahjo_testkit::fresh_dir("host-events-no-list"));
    std::fs::remove_file(m.dir.join("private-workspaces.json")).unwrap();
    let node = start(&m).await;
    let listed = list(
        &node,
        json!({"kinds": ["failure", "restart", "added", "removed", "changed"]}),
    )
    .await;
    assert!(!listed.events.is_empty());
    for e in &listed.events {
        assert!(e.is_private, "{e:?}");
        assert!(
            !e.detail.contains("said") && !e.detail.contains("units/"),
            "{e:?}"
        );
    }
    // Nor does the boot check's finding name its path.
    let software = list(&node, json!({"kinds": ["software"]})).await;
    let found = software
        .events
        .iter()
        .find(|e| e.text == "wsl.conf differs")
        .expect("the boot check's finding");
    assert_eq!(
        found.detail,
        "The boot check found: file wsl.conf: differs from [private]"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_systems_journal_is_read_by_its_own_fields() {
    let m = machine(&ahjo_testkit::fresh_dir("host-events-system"));
    let system = |cursor: &str, at: u64, pid: &str| {
        json!({
            "__CURSOR": cursor,
            "__REALTIME_TIMESTAMP": (at * 1000).to_string(),
            "MESSAGE_ID": FAILED,
            "UNIT": "web.service",
            "INVOCATION_ID": cursor,
            "UNIT_RESULT": "exit-code",
            "MESSAGE": "web.service: Failed with result 'exit-code'.",
            "_PID": pid,
        })
        .to_string()
    };
    let journal = [
        system("s1", m.now - 2 * HOUR, "1"),
        // Any other process's line is not systemd's.
        system("s2", m.now - HOUR, "4242"),
    ];
    m.write("system.journal", journal.join("\n") + "\n");
    let us = |ms: u64| ms * 1000;
    m.write(
        "system.boots",
        json!([
            {"index": -1, "boot_id": "bbbbbbbb22", "first_entry": us(m.now - 30 * DAY), "last_entry": us(m.now - 5 * DAY)},
            {"index": 0, "boot_id": "cccccccc33", "first_entry": us(m.now - 5 * DAY + HOUR), "last_entry": us(m.now)},
        ])
        .to_string(),
    );
    let node = start(&m).await;
    let listed = list(&node, json!({"unit": "system/web.service"})).await;
    let seen: Vec<_> = listed
        .events
        .iter()
        .map(|e| (e.id.as_str(), e.text.as_str(), e.manager.clone()))
        .collect();
    assert_eq!(
        seen,
        [(
            "journal:s1",
            "web failed",
            Some(ahjo_host_contract::ProcessManager::System)
        )]
    );
    assert!(
        listed.events[0].detail.contains("of the system's systemd"),
        "{}",
        listed.events[0].detail
    );
    let calls = std::fs::read_to_string(m.fakes.join("journalctl.calls")).unwrap();
    assert!(
        calls.contains("--system") && calls.contains("_PID=1"),
        "{calls}"
    );
    // Both journals are read: they hold all from the later of their
    // starts, the system's 30 days back.
    let journal = listed
        .sources
        .iter()
        .find(|s| s.source == MachineEventSource::SystemdJournal)
        .unwrap();
    assert_eq!(journal.not_read, None);
    assert_eq!(journal.holds_from, Some(m.now - 30 * DAY));
}
