//! `timer_list` through a testkit node, against fake `systemctl`,
//! `journalctl` and `systemd-analyze` the test writes: no real systemd.
#![cfg(target_os = "linux")]

use std::path::Path;

use ahjo_host_contract::{
    HostTimer, HostTimerResult, HostTimerScope, ProcessState, commands::TimersListed,
};
use ahjo_node_kit::cli;
use ahjo_testkit::{
    node::Node,
    tmux::{stubbed_path, write_script},
};
use serde_json::{Value, json};

const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;
/// systemd's next start of the calendar timer: 2026-12-05 05:30:00 UTC.
const NEXT: u64 = 1_796_448_600_000;
const FROM: u64 = NEXT - 3 * DAY;
/// Holds the calendar's next two days and not its third.
const UNTIL: u64 = NEXT + 2 * DAY + HOUR;

/// Each fake answers from the files beside it, by scope, and notes how it
/// was called. systemctl holds the units `$scope.show` has a block for,
/// each of the kinds `--type` asks listed as having a file and as loaded,
/// and shows each unit asked for by its block, whatever properties are
/// asked.
const SYSTEMCTL: &str = r#"#!/bin/sh
here=$(dirname "$0")
scope=system
if [ "$1" = --user ]; then scope=user; shift; fi
echo "$scope $*" >>"$here/systemctl.calls"
show="$here/$scope.show"
[ -f "$show" ] || : >"$show"
case "$1" in
list-timers) cat "$here/$scope.list" ;;
list-unit-files|list-units)
  key=unit_file; [ "$1" = list-units ] && key=unit
  kinds='service|timer|path'
  for a; do case "$a" in --type=*) kinds=$(echo "${a#--type=}" | tr , '|') ;; esac; done
  printf '['
  sed -n "s/^Id=\(.*\)/\1/p" "$show" | grep -E "\.($kinds)\$" \
    | sed "s/.*/{\"$key\":\"&\"}/" | paste -sd, -
  printf ']\n' ;;
show)
  shift
  for a; do
    case "$a" in -*) continue ;; esac
    awk -v id="Id=$a" 'BEGIN { RS = ""; ORS = "\n\n" }
      index($0 "\n", id "\n") == 1 { print; found = 1 }
      END { if (!found) print id "\nLoadState=not-found" }' "$show"
  done ;;
*) exit 1 ;;
esac
"#;

const JOURNALCTL: &str = r#"#!/bin/sh
here=$(dirname "$0")
scope=system
if [ "$1" = --user ]; then scope=user; shift; fi
echo "$scope $*" >>"$here/journalctl.calls"
# A unit's log: a line naming it.
if [ "$1" = -n ]; then
  for unit; do :; done
  case "$unit" in *INVOCATION_ID=*) unit="$scope activation ${unit#*=}" ;; esac
  printf '{"__REALTIME_TIMESTAMP":"1796000000000000","MESSAGE":"%s ran","PRIORITY":"6"}\n' "$unit"
  exit 0
fi
if [ "$1" = --system ]; then
  echo 'No journal files were opened due to insufficient permissions.' >&2
  exit 1
fi
# As journalctl does: only entries from --since to --until, both included.
since=0
until=99999999999
for a; do
  case "$a" in
  --since=@*) since=${a#--since=@} ;;
  --until=@*) until=${a#--until=@} ;;
  esac
done
awk -v since="$since" -v until="$until" '{
  if (!match($0, /"__REALTIME_TIMESTAMP":"[0-9]+"/)) next
  at = substr($0, RSTART + 24, RLENGTH - 25) / 1000000
  if (at >= since && at <= until) print
}' "$here/user.journal"
"#;

const ANALYZE: &str = r#"#!/bin/sh
here=$(dirname "$0")
echo "$*" >>"$here/analyze.calls"
for spec; do :; done
[ "$spec" = '*-*-* 05:30:00' ] || { echo "Failed to parse calendar specification '$spec'" >&2; exit 1; }
cat "$here/calendar.out"
"#;

/// The journal's entries for an invocation of a user unit.
fn entry(at: u64, id: &str, unit: &str, invocation: &str, more: Value) -> String {
    let mut e = json!({
        "__REALTIME_TIMESTAMP": (at * 1000).to_string(),
        "MESSAGE_ID": id,
        "USER_UNIT": unit,
        "USER_INVOCATION_ID": invocation,
    });
    e.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    e.to_string()
}

/// A node whose private workspaces' list names `hideaway`, a folder of
/// the test's own; the list is `private-workspaces.json` beside it.
async fn a_node() -> (Node, std::path::PathBuf) {
    let here = ahjo_testkit::fresh_dir("timers-private");
    let hideaway = here.join("hideaway");
    std::fs::create_dir_all(&hideaway).unwrap();
    let list = here.join("private-workspaces.json");
    std::fs::write(&list, json!({"roots": [{"path": hideaway}]}).to_string()).unwrap();
    let config = format!(
        "[host]\nsetup = \"\"\nprivate_workspaces = {:?}\n",
        list.display().to_string()
    );
    let node = Node::start(&[ahjo_host::LISTING], &config).await.unwrap();
    (node, hideaway)
}

fn write(fakes: &Path, name: &str, text: impl AsRef<str>) {
    std::fs::write(fakes.join(name), text.as_ref()).unwrap();
}

/// A unit file's block as `systemctl show` gives it, loaded.
fn unit(id: &str, more: &str) -> String {
    format!("Id={id}\nLoadState=loaded\n{more}\n\n")
}

/// A timer or path unit that starts `service`, waiting or watching.
fn trigger(id: &str, service: &str, more: &str) -> String {
    unit(
        id,
        &format!("ActiveState=active\nSubState=waiting\nTriggers={service}\n{more}"),
    )
}

fn fakes(dir: &Path, hideaway: &Path) -> std::path::PathBuf {
    let fakes = dir.join("fakes");
    std::fs::create_dir_all(&fakes).unwrap();
    let config = std::env::var("HOME").unwrap() + "/.config";
    let us = |ms: u64| ms * 1000;
    let hideaway = hideaway.display();
    // The user's: a calendar backup and a monotonic squire of the user's
    // own, a transient timer `systemd-run` made, a private workspace's
    // two, path units (the inbox's, and a private workspace's) that no
    // timer list shows, and the distribution's launchpadlib cleaner.
    write(
        &fakes,
        "user.list",
        json!([
            {"next": us(NEXT), "last": us(FROM + 25 * HOUR), "unit": "backup.timer", "activates": "backup.service"},
            {"next": us(FROM + 3 * HOUR), "last": 0, "unit": "squire.timer", "activates": "squire.service"},
            {"next": us(FROM + 4 * HOUR), "last": 0, "unit": "run-r1.timer", "activates": "run-r1.service"},
            {"next": us(NEXT), "last": us(FROM + 8 * HOUR), "unit": "sweep.timer", "activates": "sweep.service"},
            {"next": us(FROM + 6 * HOUR), "last": 0, "unit": "run-r7.timer", "activates": "run-r7.service"},
            {"next": us(NEXT), "last": 0, "unit": "hideaway-tidy.timer", "activates": "tidy.service"},
            {"next": us(FROM + 5 * HOUR), "last": us(FROM + 2 * HOUR), "unit": "launchpadlib-cache-clean.timer", "activates": "launchpadlib-cache-clean.service"},
        ])
        .to_string(),
    );
    let blocks = [
        trigger(
            "backup.timer",
            "backup.service",
            &format!(
                "Description=Nightly backup\nFragmentPath={config}/systemd/user/backup.timer\n\
                 TimersCalendar={{ OnCalendar=*-*-* 05:30:00 ; next_elapse=Sat 2026-12-05 07:30:00 EET }}"
            ),
        ),
        unit(
            "backup.service",
            "Description=Back up\nType=oneshot\nActiveState=inactive\nResult=success\n\
             ExecStart={ path=/usr/local/bin/backup ; argv[]=/usr/local/bin/backup --nightly ; ignore_errors=no ; start_time=[n/a] ; stop_time=[n/a] ; pid=0 ; code=(null) ; status=0/0 }",
        ),
        trigger(
            "squire.timer",
            "squire.service",
            &format!(
                "Description=The squire every half hour\nFragmentPath={config}/systemd/user/squire.timer\n\
                 TimersMonotonic={{ OnUnitActiveUSec=30min ; next_elapse=0 }}"
            ),
        ),
        trigger(
            "run-r1.timer",
            "run-r1.service",
            "Description=/usr/bin/true\nTransient=yes\n\
             FragmentPath=/run/user/1000/systemd/transient/run-r1.timer\n\
             TimersMonotonic={ OnActiveUSec=3h ; next_elapse=0 }",
        ),
        unit(
            "run-r1.service",
            "Description=/usr/bin/true\nTransient=yes\nType=simple\nActiveState=inactive\n\
             ExecStart={ path=/usr/bin/true ; argv[]=/usr/bin/true ; ignore_errors=no }",
        ),
        // A transient timer made for a command in a private workspace: its
        // description, the command, is not said.
        trigger(
            "run-r7.timer",
            "run-r7.service",
            &format!(
                "Description={hideaway}/bin/sweep --all\nTransient=yes\n\
                 FragmentPath=/run/user/1000/systemd/transient/run-r7.timer\n\
                 TimersMonotonic={{ OnActiveUSec=6h ; next_elapse=0 }}"
            ),
        ),
        unit(
            "run-r7.service",
            &format!(
                "Description={hideaway}/bin/sweep --all\nTransient=yes\nType=simple\n\
                 ActiveState=inactive\nWorkingDirectory={hideaway}\n\
                 ExecStart={{ path={hideaway}/bin/sweep ; argv[]={hideaway}/bin/sweep --all ; ignore_errors=no }}"
            ),
        ),
        trigger(
            "inbox.path",
            "inbox.service",
            &format!(
                "Description=Sort the inbox\nFragmentPath={config}/systemd/user/inbox.path\n\
                 Paths=/srv/inbox (PathChanged)"
            ),
        ),
        unit(
            "inbox.service",
            "Description=Sort\nType=oneshot\nActiveState=inactive\nResult=success\n\
             ExecStart={ path=/usr/local/bin/sort-inbox ; argv[]=/usr/local/bin/sort-inbox ; ignore_errors=no }",
        ),
        // A private workspace's timer, by where its service works, and one
        // named for it whose service works elsewhere.
        trigger(
            "sweep.timer",
            "sweep.service",
            &format!(
                "Description=Sweep /srv/drop nightly\nFragmentPath={config}/systemd/user/sweep.timer\n\
                 TimersCalendar={{ OnCalendar=*-*-* 05:30:00 ; next_elapse=Sat 2026-12-05 07:30:00 EET }}"
            ),
        ),
        trigger(
            "hideaway-tidy.timer",
            "tidy.service",
            &format!(
                "Description=Tidy up\nFragmentPath={config}/systemd/user/hideaway-tidy.timer\n\
                 TimersCalendar={{ OnCalendar=*-*-* 05:30:00 ; next_elapse=Sat 2026-12-05 07:30:00 EET }}"
            ),
        ),
        unit(
            "tidy.service",
            "Description=Tidy\nType=oneshot\nActiveState=inactive\nResult=success\n\
             ExecStart={ path=/usr/local/bin/tidy ; argv[]=/usr/local/bin/tidy --old ; ignore_errors=no }",
        ),
        // Private by where it works; it watches a path outside the root.
        trigger(
            "sweep.path",
            "sweep.service",
            &format!(
                "Description=Sweep the drop\nFragmentPath={config}/systemd/user/sweep.path\n\
                 Paths=/srv/drop (PathChanged)"
            ),
        ),
        unit(
            "sweep.service",
            &format!(
                "Description=Sweep\nType=oneshot\nActiveState=failed\nResult=exit-code\n\
                 WorkingDirectory={hideaway}\n\
                 ExecStart={{ path={hideaway}/sweep ; argv[]={hideaway}/sweep --all ; ignore_errors=no }}"
            ),
        ),
        unit(
            "launchpadlib-cache-clean.timer",
            "ActiveState=active\nTriggers=launchpadlib-cache-clean.service\n\
             Description=Clean up old files in the Launchpadlib cache\n\
             FragmentPath=/usr/lib/systemd/user/launchpadlib-cache-clean.timer\n\
             TimersMonotonic={ OnUnitActiveUSec=1d ; next_elapse=0 }",
        ),
    ];
    write(&fakes, "user.show", blocks.concat());
    // The system's: the host's own landmass backup and the distribution's
    // apt-daily.
    write(
        &fakes,
        "system.list",
        json!([
            {"next": us(NEXT), "last": us(FROM + 2 * HOUR), "unit": "landmass-backup.timer", "activates": "landmass-backup.service"},
            {"next": us(NEXT + HOUR), "last": us(FROM + 4 * HOUR), "unit": "apt-daily.timer", "activates": "apt-daily.service"},
        ])
        .to_string(),
    );
    let blocks = [
        trigger(
            "landmass-backup.timer",
            "landmass-backup.service",
            "Description=Nightly landmass backup\n\
             FragmentPath=/etc/systemd/system/landmass-backup.timer\n\
             TimersCalendar={ OnCalendar=*-*-* 05:30:00 ; next_elapse=Sat 2026-12-05 07:30:00 EET }",
        ),
        unit(
            "landmass-backup.service",
            "Type=oneshot\nActiveState=inactive\nSubState=dead",
        ),
        trigger(
            "apt-daily.timer",
            "apt-daily.service",
            "Description=Daily apt download activities\n\
             FragmentPath=/usr/lib/systemd/system/apt-daily.timer\n\
             TimersCalendar={ OnCalendar=*-*-* 06,18:00:00 ; next_elapse=Sat 2026-12-05 08:00:00 EET }",
        ),
    ];
    write(&fakes, "system.show", blocks.concat());
    let (done, failed) = (FROM + HOUR, FROM + 25 * HOUR);
    let journal = [
        // Began before the window: its start is not read.
        entry(
            FROM + 60_000,
            "ae8f7b866b0347b9af31fe1c80b127c0",
            "backup.service",
            "early",
            json!({}),
        ),
        entry(
            done,
            "7d4958e842da4a758f6c1cdc7b36dcc5",
            "backup.service",
            "a",
            json!({"JOB_TYPE": "start"}),
        ),
        // A oneshot's `Finished` is its end; a short one logs no
        // `Consumed` after it.
        entry(
            done + 9000,
            "39f53479d3a045ac8e11786248231fbf",
            "backup.service",
            "a",
            json!({"JOB_TYPE": "start", "JOB_RESULT": "done"}),
        ),
        entry(
            failed,
            "7d4958e842da4a758f6c1cdc7b36dcc5",
            "backup.service",
            "b",
            json!({"JOB_TYPE": "start"}),
        ),
        entry(
            failed + 6000,
            "98e322203f7a4ed290d09fe03c09fe15",
            "backup.service",
            "b",
            json!({"EXIT_CODE": "exited", "EXIT_STATUS": "1"}),
        ),
        entry(
            failed + 6200,
            "d9b373ed55a64feb8242e02dbe79a49c",
            "backup.service",
            "b",
            json!({"UNIT_RESULT": "exit-code"}),
        ),
        entry(
            failed + 6200,
            "be02cf6855d2428ba40df7e9d022f03d",
            "backup.service",
            "b",
            json!({"JOB_TYPE": "start", "JOB_RESULT": "failed"}),
        ),
        entry(
            failed + 6200,
            "ae8f7b866b0347b9af31fe1c80b127c0",
            "backup.service",
            "b",
            json!({}),
        ),
    ];
    let (inbox, swept) = (FROM + 7 * HOUR, FROM + 8 * HOUR);
    let journal = journal.into_iter().chain([
        entry(
            inbox,
            "7d4958e842da4a758f6c1cdc7b36dcc5",
            "inbox.service",
            "c",
            json!({"JOB_TYPE": "start"}),
        ),
        entry(
            inbox + 2000,
            "39f53479d3a045ac8e11786248231fbf",
            "inbox.service",
            "c",
            json!({"JOB_TYPE": "start", "JOB_RESULT": "done"}),
        ),
        entry(
            swept,
            "7d4958e842da4a758f6c1cdc7b36dcc5",
            "sweep.service",
            "d",
            json!({"JOB_TYPE": "start"}),
        ),
        entry(
            swept + 1000,
            "d9b373ed55a64feb8242e02dbe79a49c",
            "sweep.service",
            "d",
            json!({"UNIT_RESULT": "exit-code"}),
        ),
    ]);
    let journal: Vec<String> = journal.collect();
    write(&fakes, "user.journal", journal.join("\n") + "\n");
    // As systemd-analyze says it on a host in Helsinki: each time in UTC
    // on the line after it.
    write(
        &fakes,
        "calendar.out",
        "Normalized form: *-*-* 05:30:00\n\
         \x20   Next elapse: Sat 2026-12-05 07:30:00 EET\n\
         \x20      (in UTC): Sat 2026-12-05 05:30:00 UTC\n\
         \x20      From now: 2 days left\n\
         \x20  Iteration #2: Sun 2026-12-06 07:30:00 EET\n\
         \x20      (in UTC): Sun 2026-12-06 05:30:00 UTC\n\
         \x20      From now: 3 days left\n\
         \x20  Iteration #3: Mon 2026-12-07 07:30:00 EET\n\
         \x20      (in UTC): Mon 2026-12-07 05:30:00 UTC\n\
         \x20      From now: 4 days left\n\
         \x20  Iteration #4: Tue 2026-12-08 07:30:00 EET\n\
         \x20      (in UTC): Tue 2026-12-08 05:30:00 UTC\n\
         \x20      From now: 5 days left\n",
    );
    write_script(&fakes.join("systemctl"), SYSTEMCTL);
    write_script(&fakes.join("journalctl"), JOURNALCTL);
    write_script(&fakes.join("systemd-analyze"), ANALYZE);
    fakes
}

fn named<'a>(listed: &'a TimersListed, unit: &str) -> &'a HostTimer {
    listed.timers.iter().find(|t| t.unit == unit).unwrap()
}

/// A manager that does not answer is named, and the other's timers are
/// still listed (ahjo-30ci).
#[tokio::test(flavor = "multi_thread")]
async fn a_manager_that_cannot_be_read_is_named_and_the_other_listed() {
    let (node, hideaway) = a_node().await;
    let fakes = fakes(node.dir(), &hideaway);
    let refusing = "#!/bin/sh\n[ \"$1\" = --user ] || { echo 'no bus' >&2; exit 1; }\n";
    let script = SYSTEMCTL.replacen("#!/bin/sh\n", refusing, 1);
    write_script(&fakes.join("systemctl"), script);
    // SAFETY: set before the node runs any program; nothing else in this
    // test process reads the environment meanwhile.
    unsafe { std::env::set_var("PATH", stubbed_path(&fakes)) };
    let answer = node
        .call(
            "timer_list",
            json!({"from": FROM, "until": UNTIL, "zone": "UTC"}),
        )
        .await
        .unwrap();
    let listed: TimersListed = serde_json::from_value(answer).unwrap();
    assert_eq!(listed.unread, Some(vec![HostTimerScope::System]));
    assert_eq!(named(&listed, "backup.timer").scope, HostTimerScope::User);
}

#[tokio::test(flavor = "multi_thread")]
async fn timers_are_the_hosts_own_with_what_the_journal_and_calendar_say() {
    let (node, hideaway) = a_node().await;
    let fakes = fakes(node.dir(), &hideaway);
    // SAFETY: set before the node runs any program; nothing else in this
    // test process reads the environment meanwhile.
    unsafe { std::env::set_var("PATH", stubbed_path(&fakes)) };

    let answer = node
        .call(
            "timer_list",
            json!({"from": FROM, "until": UNTIL, "zone": "UTC"}),
        )
        .await
        .unwrap();
    let listed: TimersListed = serde_json::from_value(answer.clone()).unwrap();
    assert_eq!((listed.from, listed.until), (FROM, UNTIL));
    assert_eq!(listed.errors, Vec::<String>::new());
    let units: Vec<&str> = listed.timers.iter().map(|t| t.unit.as_str()).collect();
    assert_eq!(
        units,
        [
            "backup.timer",
            "hideaway-tidy.timer",
            "landmass-backup.timer",
            "run-r1.timer",
            "run-r7.timer",
            "squire.timer",
            "sweep.timer",
        ],
        "what Processes lists as timers, transient ones too, and no path \
         unit; the distribution's, user or system, are left out"
    );

    let backup = named(&listed, "backup.timer");
    assert_eq!(backup.scope, HostTimerScope::User);
    assert_eq!(backup.state, Some(ProcessState::Waiting));
    assert!(!backup.transient && !backup.is_private);
    assert_eq!(backup.service, "backup.service");
    assert_eq!(backup.description, "Nightly backup");
    assert_eq!(backup.triggers, ["OnCalendar=*-*-* 05:30:00"]);
    assert_eq!(
        (backup.next, backup.last),
        (Some(NEXT), Some(FROM + 25 * HOUR))
    );
    assert_eq!(backup.journal_error, None);
    assert_eq!(backup.commands, ["/usr/local/bin/backup --nightly"]);
    // Once a day: each day listed, every activation in it, in UTC's days.
    let days: Vec<_> = backup
        .days
        .iter()
        .map(|d| (d.start, d.done, d.failed, d.frequent, d.activations.len()))
        .collect();
    let midnight = |ms: u64| ms - ms % DAY;
    assert_eq!(
        days,
        [
            (midnight(FROM), 1, 0, false, 1),
            (midnight(FROM) + DAY, 0, 1, false, 1),
            (midnight(NEXT), 0, 0, false, 1),
            (midnight(NEXT) + DAY, 0, 0, false, 1),
            (midnight(NEXT) + 2 * DAY, 0, 0, false, 1),
        ],
        "only days with an activation, none frequent"
    );
    let seen: Vec<_> = backup
        .days
        .iter()
        .flat_map(|d| &d.activations)
        .map(|a| {
            (
                a.start,
                a.end,
                a.result,
                a.exit_status,
                a.failure.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            (
                FROM + HOUR,
                Some(FROM + HOUR + 9000),
                HostTimerResult::Done,
                None,
                None
            ),
            (
                FROM + 25 * HOUR,
                Some(FROM + 25 * HOUR + 6200),
                HostTimerResult::Failed,
                Some(1),
                Some("exit-code")
            ),
            (NEXT, None, HostTimerResult::Coming, None, None),
            (NEXT + DAY, None, HostTimerResult::Coming, None, None),
            (NEXT + 2 * DAY, None, HostTimerResult::Coming, None, None),
        ],
        "past ones from the journal, then systemd's next and the calendar's after it"
    );

    let landmass = named(&listed, "landmass-backup.timer");
    assert_eq!(landmass.scope, HostTimerScope::System);
    let unread = landmass.journal_error.as_deref().unwrap();
    assert!(
        unread.contains("insufficient permissions"),
        "a journal the node cannot read is said, not shown as no history: {unread}"
    );
    let coming: Vec<_> = landmass.days.iter().flat_map(|d| &d.activations).collect();
    assert!(coming.iter().all(|a| a.result == HostTimerResult::Coming));
    assert_eq!(coming.len(), 3);

    let squire = named(&listed, "squire.timer");
    assert_eq!(squire.triggers, ["OnUnitActiveSec=30min"]);
    assert_eq!((squire.next, squire.last), (Some(FROM + 3 * HOUR), None));
    let seen: Vec<_> = squire
        .days
        .iter()
        .flat_map(|d| &d.activations)
        .map(|a| (a.start, a.result))
        .collect();
    assert_eq!(
        seen,
        [(FROM + 3 * HOUR, HostTimerResult::Coming)],
        "a monotonic timer has only systemd's next"
    );
    assert_eq!(
        squire.journal_error, None,
        "it never ran: nothing is missing"
    );

    // A transient timer `systemd-run` made, as one of the user's own.
    let made = named(&listed, "run-r1.timer");
    assert_eq!(made.service, "run-r1.service");
    assert_eq!(made.triggers, ["OnActiveSec=3h"]);
    assert_eq!(made.next, Some(FROM + 4 * HOUR));
    assert_eq!(made.commands, ["/usr/bin/true"]);

    assert!(made.transient && !made.is_private);

    // A private workspace's: its name, state, description and when it
    // ran, never its command or a path; whether its service works in the
    // workspace, or only the timer is named for it.
    let sweep = named(&listed, "sweep.timer");
    assert_eq!(sweep.state, Some(ProcessState::Failed));
    assert_eq!(
        sweep.description, "Sweep a private workspace's file nightly",
        "no path it names, a private root's or not"
    );
    let failed: Vec<_> = sweep
        .days
        .iter()
        .flat_map(|d| &d.activations)
        .filter(|a| a.result != HostTimerResult::Coming)
        .collect();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].result, HostTimerResult::Failed);
    assert!(failed[0].invocation.is_some(), "its lines can be asked for");
    assert_eq!(listed.unread, Some(vec![]), "both managers were read");
    // A private transient timer says no description: the app titles it by
    // its name.
    let hidden = named(&listed, "run-r7.timer");
    assert!(hidden.transient && hidden.is_private);
    assert_eq!(hidden.description, "");
    assert_eq!(hidden.next, Some(FROM + 6 * HOUR));
    let text = serde_json::to_string(hidden).unwrap();
    assert!(!text.contains("sweep"), "{text}");
    for timer in [sweep, named(&listed, "hideaway-tidy.timer"), hidden] {
        assert!(timer.is_private, "{}", timer.unit);
        assert_eq!(timer.commands, Vec::<String>::new(), "{}", timer.unit);
        let text = serde_json::to_string(timer).unwrap();
        assert!(!text.contains(&hideaway.display().to_string()), "{text}");
        assert!(!text.contains("/usr/local/bin/tidy"), "{text}");
    }

    // Only timers are listed, then shown with the services they start: no
    // other service, and no path unit, is read.
    let systemctl = std::fs::read_to_string(fakes.join("systemctl.calls")).unwrap();
    let lists: Vec<&str> = systemctl
        .lines()
        .filter(|l| l.contains(" list-unit"))
        .collect();
    assert!(!lists.is_empty());
    assert!(
        lists.iter().all(|l| l.ends_with("--type=timer")),
        "{systemctl}"
    );
    let shows = systemctl.lines().filter(|l| l.contains(" show "));
    assert!(
        shows.clone().any(|l| l.ends_with(
            "backup.service launchpadlib-cache-clean.service run-r1.service \
             run-r7.service squire.service sweep.service tidy.service"
        )),
        "{systemctl}"
    );
    assert!(!systemctl.contains("inbox"), "{systemctl}");

    // Each manager's journal is asked for its own timers' services only,
    // and the calendar after systemd's next.
    let journal = std::fs::read_to_string(fakes.join("journalctl.calls")).unwrap();
    let user = journal.lines().find(|l| l.starts_with("user ")).unwrap();
    assert!(user.contains("USER_UNIT=backup.service") && user.contains("USER_UNIT=squire.service"));
    assert!(!user.contains("launchpadlib"), "{user}");
    // From the window's start up to now, for the ends of activations that
    // began in it.
    assert!(
        user.contains(&format!("--since=@{} ", FROM / 1000)),
        "{user}"
    );
    assert!(!user.contains("--until"), "{user}");
    let system = journal.lines().find(|l| l.starts_with("system ")).unwrap();
    assert!(system.contains("UNIT=landmass-backup.service") && !system.contains("apt-daily"));
    let analyze = std::fs::read_to_string(fakes.join("analyze.calls")).unwrap();
    assert!(
        analyze
            .lines()
            .all(|l| l.contains(&format!("--base-time=@{}", NEXT / 1000))),
        "{analyze}"
    );

    // The command line gives the same answer.
    let args = [
        "list",
        "--from",
        &FROM.to_string(),
        "--until",
        &UNTIL.to_string(),
        "--zone",
        "UTC",
        "--node",
        &node.url(),
        "--json",
    ]
    .map(String::from);
    let mut out = Vec::new();
    assert_eq!(cli::run("timer", &args, &mut out).await.unwrap(), 0);
    assert_eq!(answer, serde_json::from_slice::<Value>(&out).unwrap());

    // Without a window: a day back and a week ahead, in the node's zone. A
    // window that ends before it starts is refused, and so is a zone the
    // node does not know, rather than read as its own.
    let default = node.call("timer_list", json!({})).await.unwrap();
    let span = default["until"].as_u64().unwrap() - default["from"].as_u64().unwrap();
    assert_eq!(span, 8 * DAY);
    let refused = node
        .call("timer_list", json!({"from": UNTIL, "until": FROM}))
        .await
        .unwrap_err();
    assert_eq!(refused.code, ahjo_host_contract::BAD_REQUEST);
    let refused = node
        .call("timer_list", json!({"zone": "Mars/Olympus"}))
        .await
        .unwrap_err();
    assert_eq!(refused.code, ahjo_host_contract::BAD_REQUEST);
    assert!(
        refused.message.contains("Mars/Olympus"),
        "{}",
        refused.message
    );
}

/// A 5-minute timer's journal across the October clock change in
/// Helsinki, which makes Sunday 25 hours long.
mod frequent {
    use super::*;
    use jiff::Timestamp;

    const MINUTES_5: u64 = 300_000;
    /// The window: Saturday 2026-10-24 to Monday 2026-10-26 in Helsinki,
    /// as each day begins there.
    const SATURDAY: u64 = 1_792_789_200_000; // 2026-10-23T21:00:00Z
    const SUNDAY: u64 = SATURDAY + DAY; // 2026-10-24T21:00:00Z
    const MONDAY: u64 = SUNDAY + DAY + HOUR; // 2026-10-25T22:00:00Z, 25 hours on
    const TUESDAY: u64 = MONDAY + DAY;
    /// systemd's next start: Sunday 2026-10-25T12:00:00Z.
    const NEXT: u64 = SUNDAY + 15 * HOUR;
    /// Saturday's failures, by their place in its 288 starts.
    const FAILING: std::ops::Range<u64> = 100..114;
    /// Sunday's one failure: 00:30 on Sunday in Helsinki, Saturday in UTC.
    const SUNDAY_FAILURE: u64 = SUNDAY + 30 * 60_000;

    /// A finished start of the feedback service: `Starting`, then
    /// `Finished` or a failure.
    fn start(at: u64, invocation: &str, failed: bool) -> Vec<String> {
        let unit = "feedback.service";
        let mut lines = vec![entry(
            at,
            "7d4958e842da4a758f6c1cdc7b36dcc5",
            unit,
            invocation,
            json!({"JOB_TYPE": "start"}),
        )];
        lines.push(if failed {
            entry(
                at + 3000,
                "d9b373ed55a64feb8242e02dbe79a49c",
                unit,
                invocation,
                json!({"UNIT_RESULT": "exit-code"}),
            )
        } else {
            entry(
                at + 3000,
                "39f53479d3a045ac8e11786248231fbf",
                unit,
                invocation,
                json!({"JOB_TYPE": "start", "JOB_RESULT": "done"}),
            )
        });
        lines
    }

    /// The calendar's times, as `systemd-analyze` on a UTC host says them,
    /// from a list of every 5-minute time the test writes: the `n` after
    /// the base time.
    const ANALYZE: &str = r#"#!/bin/sh
here=$(dirname "$0")
echo "$*" >>"$here/analyze.calls"
# While `fail-second` is there, its second call fails, as one timing out.
if [ -e "$here/fail-second" ] && [ "$(wc -l < "$here/analyze.calls")" -eq 2 ]; then
  echo 'Failed to read the calendar: Connection timed out' >&2
  exit 1
fi
for a; do
  case "$a" in
  --base-time=@*) base=${a#--base-time=@} ;;
  --iterations=*) n=${a#--iterations=} ;;
  esac
done
awk -v base="$base" -v n="$n" '$1 > base && c < n {
  c++
  if (c == 1) label = "    Next elapse"; else label = "  Iteration #" c
  printf "%s: %s %s %s UTC\n", label, $2, $3, $4
}' "$here/times"
"#;

    fn fakes(dir: &Path, _hideaway: &Path) -> std::path::PathBuf {
        let fakes = dir.join("fakes");
        std::fs::create_dir_all(&fakes).unwrap();
        let config = std::env::var("HOME").unwrap() + "/.config";
        let us = |ms: u64| ms * 1000;
        write(
            &fakes,
            "user.list",
            json!([{"next": us(NEXT), "last": us(NEXT - MINUTES_5),
                    "unit": "feedback.timer", "activates": "feedback.service"}])
            .to_string(),
        );
        write(
            &fakes,
            "user.show",
            trigger(
                "feedback.timer",
                "feedback.service",
                &format!(
                    "Description=Feedback every 5 minutes\n\
                     FragmentPath={config}/systemd/user/feedback.timer\n\
                     TimersCalendar={{ OnCalendar=*:0/5 ; next_elapse=Sun 2026-10-25 14:00:00 EET }}"
                ),
            ) + &unit(
                "feedback.service",
                "Description=Feedback\nType=oneshot\nActiveState=activating",
            ),
        );
        write(&fakes, "system.list", "[]");
        // Every 5 minutes from Saturday's start up to the next, the last
        // one still running.
        let mut journal = vec![];
        let mut at = SATURDAY;
        let mut i = 0;
        while at < NEXT - MINUTES_5 {
            let failed = (at < SUNDAY && FAILING.contains(&i)) || at == SUNDAY_FAILURE;
            journal.extend(start(at, &format!("i{i}"), failed));
            at += MINUTES_5;
            i += 1;
        }
        journal.push(entry(
            at,
            "7d4958e842da4a758f6c1cdc7b36dcc5",
            "feedback.service",
            "running",
            json!({"JOB_TYPE": "start"}),
        ));
        write(&fakes, "user.journal", journal.join("\n") + "\n");
        // Every 5-minute time in the window, a little either side.
        let times: Vec<String> = (SATURDAY / MINUTES_5..=(TUESDAY + DAY) / MINUTES_5)
            .map(|k| {
                let t = Timestamp::from_millisecond((k * MINUTES_5) as i64).unwrap();
                format!("{} {}", t.as_second(), t.strftime("%a %Y-%m-%d %H:%M:%S"))
            })
            .collect();
        write(&fakes, "times", times.join("\n") + "\n");
        write_script(&fakes.join("systemctl"), SYSTEMCTL);
        write_script(&fakes.join("journalctl"), JOURNALCTL);
        write_script(&fakes.join("systemd-analyze"), ANALYZE);
        fakes
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_day_of_more_than_twelve_gives_exact_counts_and_what_needs_attention() {
        let (node, hideaway) = a_node().await;
        let fakes = fakes(node.dir(), &hideaway);
        // SAFETY: set before the node runs any program; nothing else in
        // this test process reads the environment meanwhile.
        unsafe { std::env::set_var("PATH", stubbed_path(&fakes)) };

        let read = async |zone: &str| -> TimersListed {
            let answer = node
                .call(
                    "timer_list",
                    json!({"from": SATURDAY, "until": TUESDAY, "zone": zone}),
                )
                .await
                .unwrap();
            serde_json::from_value(answer).unwrap()
        };
        let listed = read("Europe/Helsinki").await;
        assert_eq!(listed.errors, Vec::<String>::new());
        let feedback = &listed.timers[0];
        let days: Vec<_> = feedback
            .days
            .iter()
            .map(|d| (d.start, d.done, d.failed, d.frequent))
            .collect();
        assert_eq!(
            days,
            [
                (SATURDAY, 288 - 14, 14, true),
                // 00:00 to 14:55 in Helsinki: 180 starts, the 00:30 one
                // failed and the last still running.
                (SUNDAY, 178, 1, true),
                // Begins at midnight after the 25-hour Sunday.
                (MONDAY, 0, 0, true),
            ],
            "Helsinki's days, every one frequent, its counts exact"
        );

        // Saturday: its newest 12 failures and its newest start, which
        // ended well after them; not every start.
        let saturday: Vec<_> = feedback.days[0]
            .activations
            .iter()
            .map(|a| (a.start, a.result))
            .collect();
        let failure = |i: u64| (SATURDAY + i * MINUTES_5, HostTimerResult::Failed);
        let mut expected: Vec<_> = (FAILING.start + 2..FAILING.end).map(failure).collect();
        expected.push((SUNDAY - MINUTES_5, HostTimerResult::Done));
        assert_eq!(saturday, expected);

        // Sunday: its failure and the running one; nothing coming listed.
        let sunday: Vec<_> = feedback.days[1]
            .activations
            .iter()
            .map(|a| (a.start, a.result))
            .collect();
        assert_eq!(
            sunday,
            [
                (SUNDAY_FAILURE, HostTimerResult::Failed),
                (NEXT - MINUTES_5, HostTimerResult::Running),
            ]
        );
        assert!(feedback.days[2].activations.is_empty());

        // One calendar call fills Sunday from the next start, one fills
        // Monday, and one finds the window's end: not a call per start.
        let analyze = std::fs::read_to_string(fakes.join("analyze.calls")).unwrap();
        let bases: Vec<&str> = analyze
            .lines()
            .map(|l| l.split_whitespace().nth(1).unwrap())
            .collect();
        assert_eq!(
            bases,
            [
                format!("--base-time=@{}", NEXT / 1000),
                format!("--base-time=@{}", MONDAY / 1000 - 1),
                format!("--base-time=@{}", TUESDAY / 1000 - 1),
            ]
        );

        // In UTC the same starts fall in UTC's days: Sunday's 00:30
        // failure in Helsinki is Saturday's in UTC.
        let utc = read("UTC").await;
        let days: Vec<(u64, u32)> = utc.timers[0]
            .days
            .iter()
            .map(|d| (d.start, d.failed))
            .collect();
        let midnight = SUNDAY + 3 * HOUR - DAY;
        assert_eq!(
            days,
            [
                (midnight - DAY, 0),
                (midnight, 15),
                (midnight + DAY, 0),
                (midnight + 2 * DAY, 0),
            ]
        );
    }

    /// systemd logs nothing when a unit ends cleanly having used little
    /// CPU: every start here is a `Starting` with no end. Each that a later
    /// start followed has ended, done; the newest runs while the service is
    /// active, and is done once it is not.
    #[tokio::test(flavor = "multi_thread")]
    async fn starts_with_no_end_said_are_done_once_a_later_one_follows() {
        let (node, hideaway) = a_node().await;
        let fakes = fakes(node.dir(), &hideaway);
        let journal: Vec<String> = (0..)
            .map(|i| SATURDAY + i * MINUTES_5)
            .take_while(|at| *at <= NEXT - MINUTES_5)
            .enumerate()
            .map(|(i, at)| {
                entry(
                    at,
                    "7d4958e842da4a758f6c1cdc7b36dcc5",
                    "feedback.service",
                    &format!("q{i}"),
                    json!({"JOB_TYPE": "start"}),
                )
            })
            .collect();
        write(&fakes, "user.journal", journal.join("\n") + "\n");
        // SAFETY: set before the node runs any program; nothing else in
        // this test process reads the environment meanwhile.
        unsafe { std::env::set_var("PATH", stubbed_path(&fakes)) };
        let read = async || -> TimersListed {
            let answer = node
                .call(
                    "timer_list",
                    json!({"from": SATURDAY, "until": TUESDAY, "zone": "Europe/Helsinki"}),
                )
                .await
                .unwrap();
            serde_json::from_value(answer).unwrap()
        };
        let running = |listed: &TimersListed| -> Vec<u64> {
            listed.timers[0]
                .days
                .iter()
                .flat_map(|d| &d.activations)
                .filter(|a| a.result == HostTimerResult::Running)
                .map(|a| a.start)
                .collect()
        };
        let counts = |listed: &TimersListed| -> Vec<(u64, u32, u32)> {
            listed.timers[0]
                .days
                .iter()
                .map(|d| (d.start, d.done, d.failed))
                .collect()
        };

        // The service is starting now: only the newest runs.
        let listed = read().await;
        assert_eq!(running(&listed), [NEXT - MINUTES_5]);
        assert_eq!(
            counts(&listed),
            [(SATURDAY, 288, 0), (SUNDAY, 179, 0), (MONDAY, 0, 0)],
            "a frequent day counts every start a later one followed as done"
        );
        let saturday = &listed.timers[0].days[0].activations;
        assert_eq!(
            saturday
                .iter()
                .map(|a| (a.start, a.end, a.result))
                .collect::<Vec<_>>(),
            [(SUNDAY - MINUTES_5, None, HostTimerResult::Done)],
            "done with no end said"
        );

        // The service is no longer active: the newest has ended too.
        let config = std::env::var("HOME").unwrap() + "/.config";
        write(
            &fakes,
            "user.show",
            trigger(
                "feedback.timer",
                "feedback.service",
                &format!(
                    "Description=Feedback every 5 minutes\n\
                     FragmentPath={config}/systemd/user/feedback.timer\n\
                     TimersCalendar={{ OnCalendar=*:0/5 ; next_elapse=Sun 2026-10-25 14:00:00 EET }}"
                ),
            ) + &unit(
                "feedback.service",
                "Description=Feedback\nType=oneshot\nActiveState=inactive",
            ),
        );
        let listed = read().await;
        assert_eq!(running(&listed), Vec::<u64>::new());
        assert_eq!(
            counts(&listed),
            [(SATURDAY, 288, 0), (SUNDAY, 180, 0), (MONDAY, 0, 0)]
        );
    }

    /// Every two hours, so a day holds twelve; the calendar's second call
    /// fails, as one that times out does. The first call's times would
    /// make the next day look whole with two of its twelve: nothing coming
    /// is listed instead, and the error says why.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_calendar_that_fails_midway_lists_nothing_coming() {
        let (node, hideaway) = a_node().await;
        let fakes = fakes(node.dir(), &hideaway);
        let us = |ms: u64| ms * 1000;
        write(
            &fakes,
            "user.list",
            json!([{"next": us(SATURDAY), "last": 0,
                    "unit": "feedback.timer", "activates": "feedback.service"}])
            .to_string(),
        );
        write(&fakes, "user.journal", "");
        let times: Vec<String> = (0..48)
            .map(|k| {
                let ms = SATURDAY + k * 2 * HOUR;
                let t = Timestamp::from_millisecond(ms as i64).unwrap();
                format!("{} {}", t.as_second(), t.strftime("%a %Y-%m-%d %H:%M:%S"))
            })
            .collect();
        write(&fakes, "times", times.join("\n") + "\n");
        write(&fakes, "fail-second", "");
        // SAFETY: set before the node runs any program; nothing else in
        // this test process reads the environment meanwhile.
        unsafe { std::env::set_var("PATH", stubbed_path(&fakes)) };

        let answer = node
            .call(
                "timer_list",
                json!({"from": SATURDAY, "until": TUESDAY, "zone": "Europe/Helsinki"}),
            )
            .await
            .unwrap();
        let listed: TimersListed = serde_json::from_value(answer).unwrap();
        let analyze = std::fs::read_to_string(fakes.join("analyze.calls")).unwrap();
        assert_eq!(analyze.lines().count(), 2, "{analyze}");
        assert!(
            listed
                .errors
                .iter()
                .any(|e| e.contains("could not be read")),
            "{:?}",
            listed.errors
        );
        let feedback = &listed.timers[0];
        assert_eq!(feedback.next, Some(SATURDAY), "systemd's next stays");
        assert_eq!(
            feedback.days,
            vec![],
            "no day offered as every time it holds"
        );
    }
}

/// Last week's run that started on its last day and ended days later,
/// after the window and a day past it, before now: it is read as ended,
/// and counted.
#[tokio::test(flavor = "multi_thread")]
async fn a_run_of_a_past_week_that_ended_since_is_read_as_ended() {
    let (node, hideaway) = a_node().await;
    let fakes = fakes(node.dir(), &hideaway);
    let now = jiff::Timestamp::now().as_millisecond() as u64;
    let until = now - now % DAY - 3 * DAY;
    let from = until - 7 * DAY;
    let (started, ended) = (until - HOUR, now - HOUR);
    let us = |ms: u64| ms * 1000;
    write(
        &fakes,
        "user.list",
        json!([{"next": us(now + HOUR), "last": us(started),
                "unit": "backup.timer", "activates": "backup.service"}])
        .to_string(),
    );
    let journal = [
        entry(
            started,
            "7d4958e842da4a758f6c1cdc7b36dcc5",
            "backup.service",
            "long",
            json!({"JOB_TYPE": "start"}),
        ),
        entry(
            ended,
            "39f53479d3a045ac8e11786248231fbf",
            "backup.service",
            "long",
            json!({"JOB_TYPE": "start", "JOB_RESULT": "done"}),
        ),
    ];
    write(&fakes, "user.journal", journal.join("\n") + "\n");
    // SAFETY: set before the node runs any program; nothing else in this
    // test process reads the environment meanwhile.
    unsafe { std::env::set_var("PATH", stubbed_path(&fakes)) };

    let answer = node
        .call(
            "timer_list",
            json!({"from": from, "until": until, "zone": "UTC"}),
        )
        .await
        .unwrap();
    let listed: TimersListed = serde_json::from_value(answer).unwrap();
    let backup = &listed.timers[0];
    assert_eq!(backup.unit, "backup.timer");
    let days: Vec<_> = backup
        .days
        .iter()
        .map(|d| {
            let a: Vec<_> = d
                .activations
                .iter()
                .map(|a| (a.start, a.end, a.result))
                .collect();
            (d.start, d.done, a)
        })
        .collect();
    assert_eq!(
        days,
        [(
            until - DAY,
            1,
            vec![(started, Some(ended), HostTimerResult::Done)]
        )],
        "ended, not running now"
    );
}

/// Without the private workspaces' list no unit can be told not to be
/// one: each says its name, state and description, and none what its
/// service runs or a path.
#[tokio::test(flavor = "multi_thread")]
async fn without_the_private_list_no_timer_says_what_it_runs() {
    let (node, hideaway) = a_node().await;
    let fakes = fakes(node.dir(), &hideaway);
    std::fs::remove_file(hideaway.parent().unwrap().join("private-workspaces.json")).unwrap();
    // SAFETY: set before the node runs any program; nothing else in this
    // test process reads the environment meanwhile.
    unsafe { std::env::set_var("PATH", stubbed_path(&fakes)) };

    let answer = node
        .call(
            "timer_list",
            json!({"from": FROM, "until": UNTIL, "zone": "UTC"}),
        )
        .await
        .unwrap();
    let listed: TimersListed = serde_json::from_value(answer).unwrap();
    assert_eq!(listed.timers.len(), 7, "every one is still listed");
    for timer in &listed.timers {
        assert_eq!(timer.commands, Vec::<String>::new(), "{}", timer.unit);
        assert!(timer.state.is_some());
        // A transient one says no description, and none names a path.
        assert_eq!(
            timer.description.is_empty(),
            timer.transient,
            "{}",
            timer.unit
        );
        assert!(!timer.description.contains('/'), "{}", timer.description);
    }
    assert!(listed.timers.iter().all(|t| t.is_private));
    assert_eq!(
        named(&listed, "backup.timer").triggers,
        ["OnCalendar=*-*-* 05:30:00"],
        "a calendar is no path"
    );
    // Nor is any log read.
    let refused = node
        .call("service_read", json!({"id": "user/inbox.service"}))
        .await
        .unwrap_err();
    assert_eq!(
        refused.code,
        ahjo_host_contract::PRIVATE,
        "{}",
        refused.message
    );
}

/// The log of a service a timer or path unit starts, which Processes
/// shows as that unit's row, is read by the service's own id, as an
/// event names it; a private workspace's is refused, the service's or
/// the timer's, and its journal never asked.
#[tokio::test(flavor = "multi_thread")]
async fn a_service_a_timer_starts_has_its_log_read_unless_private() {
    let (node, hideaway) = a_node().await;
    let fakes = fakes(node.dir(), &hideaway);
    // SAFETY: set before the node runs any program; nothing else in this
    // test process reads the environment meanwhile.
    unsafe { std::env::set_var("PATH", stubbed_path(&fakes)) };

    for (id, unit) in [
        ("user/inbox.service", "inbox.service"),
        ("user/run-r1.service", "run-r1.service"),
        ("user/backup.service", "backup.service"),
    ] {
        let read = node.call("service_read", json!({"id": id})).await.unwrap();
        let lines: Vec<&str> = read["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l["text"].as_str().unwrap())
            .collect();
        assert_eq!(lines, [format!("{unit} ran")], "{read}");
    }
    // A private workspace's service, and a service that is not one but
    // is started by a private workspace's timer.
    for id in ["user/sweep.service", "user/tidy.service"] {
        let refused = node
            .call("service_read", json!({"id": id}))
            .await
            .unwrap_err();
        assert_eq!(
            refused.code,
            ahjo_host_contract::PRIVATE,
            "{id}: {}",
            refused.message
        );
        assert!(!refused.message.contains(&hideaway.display().to_string()));
    }
    let calls = std::fs::read_to_string(fakes.join("journalctl.calls")).unwrap();
    assert!(
        !calls.contains("sweep") && !calls.contains("tidy"),
        "{calls}"
    );
    // Of one activation: only its own lines are asked for, of that unit.
    let id = "0123456789abcdef0123456789abcdef";
    let read = node
        .call(
            "service_read",
            json!({"id": "user/backup.service", "invocation": id}),
        )
        .await
        .unwrap();
    assert_eq!(
        read["lines"][0]["text"],
        format!("user activation {id} ran"),
        "{read}"
    );
    let calls = std::fs::read_to_string(fakes.join("journalctl.calls")).unwrap();
    assert!(
        calls.lines().last().unwrap().ends_with(&format!(
            "_SYSTEMD_USER_UNIT=backup.service _SYSTEMD_INVOCATION_ID={id} + \
             USER_UNIT=backup.service USER_INVOCATION_ID={id}"
        )),
        "{calls}"
    );
    // The system's own words on a service carry other fields.
    node.call(
        "service_read",
        json!({"id": "system/landmass-backup.service", "invocation": id}),
    )
    .await
    .unwrap();
    let calls = std::fs::read_to_string(fakes.join("journalctl.calls")).unwrap();
    assert!(
        calls.lines().last().unwrap().ends_with(&format!(
            "_SYSTEMD_UNIT=landmass-backup.service _SYSTEMD_INVOCATION_ID={id} + \
             UNIT=landmass-backup.service INVOCATION_ID={id}"
        )),
        "{calls}"
    );
    let refused = node
        .call(
            "service_read",
            json!({"id": "user/backup.service", "invocation": "--file=/etc/passwd"}),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, ahjo_host_contract::BAD_REQUEST);
    let refused = node
        .call(
            "service_read",
            json!({"id": "user/sweep.service", "invocation": id}),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, ahjo_host_contract::PRIVATE);
    // A service no shown unit starts is still no process.
    let gone = node
        .call(
            "service_read",
            json!({"id": "user/launchpadlib-cache-clean.service"}),
        )
        .await
        .unwrap_err();
    assert_eq!(gone.code, ahjo_host_contract::NOT_FOUND, "{}", gone.message);
}
