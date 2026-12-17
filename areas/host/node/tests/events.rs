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

/// The user's journal, as journalctl matches it: only lines from
/// `--since` to `--until` whose `MESSAGE_ID` is one of those asked. The
/// system's journal and the system's list of boots may not be read.
const JOURNALCTL: &str = r#"#!/bin/sh
here=$(dirname "$0")
scope=system
if [ "$1" = --user ]; then scope=user; shift; fi
echo "$scope $*" >>"$here/journalctl.calls"
if [ "$1" = --system ]; then
  echo 'No journal files were opened due to insufficient permissions.' >&2
  exit 1
fi
for a; do
  if [ "$a" = --list-boots ]; then cat "$here/user.boots"; exit 0; fi
done
since=0
until=99999999999
ids=
for a; do
  case "$a" in
  --since=@*) since=${a#--since=@} ;;
  --until=@*) until=${a#--until=@} ;;
  MESSAGE_ID=*) ids="$ids ${a#MESSAGE_ID=}" ;;
  esac
done
[ -n "$ids" ] || { echo 'a whole journal was asked for' >&2; exit 1; }
awk -v since="$since" -v until="$until" -v ids="$ids" '{
  if (!match($0, /"__REALTIME_TIMESTAMP":"[0-9]+"/)) next
  at = substr($0, RSTART + 24, RLENGTH - 25) / 1000000
  if (!match($0, /"MESSAGE_ID":"[0-9a-f]+"/)) next
  id = substr($0, RSTART + 14, RLENGTH - 15)
  if (at >= since && at <= until && index(ids, id)) print
}' "$here/user.journal"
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
    echo "Id=$a"
    [ -f "$here/$scope/$a" ] && cat "$here/$scope/$a"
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

/// A line of the user's journal.
fn line(cursor: &str, at: u64, id: &str, unit: &str, run: &str, more: Value) -> String {
    let mut e = json!({
        "__CURSOR": cursor,
        "__REALTIME_TIMESTAMP": (at * 1000).to_string(),
        "MESSAGE_ID": id,
        "USER_UNIT": unit,
        "USER_INVOCATION_ID": run,
        "MESSAGE": format!("{unit}: said {cursor}"),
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
    ];
    m.write("user.journal", journal.join("\n") + "\n");
    m.boots(40 * DAY);

    // boot.toml's history: made with web.service, then a private desk
    // added and a unit gone, then a desk renamed.
    let user = me();
    let secs = |ms: u64| ms / 1000;
    let hidden_source = format!("{}/desk@.service", m.hideaway.display());
    let log = format!(
        "\u{1e}c3333333 {t3}\n\ndiff --git a/boot.toml b/boot.toml\n@@ -1,4 +1,4 @@\n [{user}]\n \
         \"web.service\" = {{ source = \"units/web.service\", boot = true }}\n\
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
            (
                K::Software,
                S::BootCheck,
                None,
                "unit gone.service: not linked"
            ),
            (
                K::Software,
                S::BootCheck,
                None,
                "file wsl.conf: differs from wsl/wsl.conf"
            ),
            (
                K::Changed,
                S::SetupHistory,
                Some("desk@two.service"),
                "one desk renamed two desk"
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
                Some("desk@hideaway.service"),
                "hideaway desk failed"
            ),
            (
                K::Failure,
                S::SystemdJournal,
                Some("backup.service"),
                "backup failed: exit-code"
            ),
            (
                K::Failure,
                S::SystemdJournal,
                Some("web.service"),
                "web failed: signal"
            ),
            (
                K::Restart,
                S::SystemdJournal,
                Some("web.service"),
                "web failed (exit-code) and was restarted"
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
        "setup:c2222222:user/desk@hideaway.service",
    ] {
        let e = listed
            .events
            .iter()
            .find(|e| e.id == *id)
            .unwrap_or_else(|| panic!("{id}"));
        assert!(e.is_private, "{id}");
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

    // The journal is read by message id and time, never whole.
    let calls = std::fs::read_to_string(m.fakes.join("journalctl.calls")).unwrap();
    for asked in calls.lines().filter(|l| !l.contains("--list-boots")) {
        assert!(
            asked.contains(&format!("MESSAGE_ID={FAILED}"))
                && asked.contains(&format!("MESSAGE_ID={RESTART}"))
                && asked.contains("--since=@"),
            "{asked}"
        );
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
    assert_eq!(by_name.events.len(), 3, "its failures and its setup entry");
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

    let cut = list(&node, json!({"limit": 3})).await;
    assert_eq!((cut.events.len(), cut.left_out), (3, 12));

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
}
