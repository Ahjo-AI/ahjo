//! Operations against a node with the area it reads besides its own: the
//! host's timers, through fake `systemctl` and `journalctl` the test writes.
//! The page shows the user's timer with the command it runs and a prompt
//! that sends every minute as a band; the system's timers, which cannot be
//! read, are said and leave the rest shown. The page's clock reads a
//! timer that has started again only while the window is active, and a
//! node out of reach shows nothing as current; when and what is read is
//! the readings' policy, tested there. Linux and macOS only.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use ahjo_app_kit::link::client::LinkState;
use ahjo_app_kit::link::socket::Event;
use ahjo_app_shell::Shell;
use ahjo_node_kit::Listing;
use ahjo_testkit::app::{Served, Started, click, right_click, serve, until};
use ahjo_testkit::node::Node;
use ahjo_testkit::sessions;
use ahjo_testkit::tmux::{stubbed_path, write_script};
use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::{Value, json};

mod toy_files;
use toy_files::{Asked, press_link, toy_files};

const AREAS: &[Listing] = &[
    sessions::LISTING,
    ahjo_scheduled::LISTING,
    ahjo_host::LISTING,
];

/// How often the page moves now while it is shown in the active window.
const TICK: Duration = Duration::from_secs(30);

/// The user's fake systemd answers from the files beside it; the system's
/// refuses to list its timers. It holds the units `user.show` has a block
/// for and shows each unit asked for by its block. Each list of the user's
/// timers is counted in `calls`. It answers `user.list`, or,
/// while `overdue` is there, with a next start two minutes gone that is
/// later on each call (one listed in the same second as the last is still
/// a new one), written to `served` in Unix ms.
const SYSTEMCTL: &str = r#"#!/bin/sh
here=$(dirname "$0")
if [ "$1" != --user ]; then echo 'Failed to connect to bus' >&2; exit 1; fi
shift
case "$1" in
list-timers)
  echo >> "$here/calls"
  if [ -e "$here/overdue" ]; then
    now=$(date +%s)
    next=$((now - 120 + $(wc -l < "$here/calls")))
    echo "${next}000" > "$here/served"
    printf '[{"next":%s000000,"last":%s000000,"unit":"backup.timer","activates":"backup.service"}]' \
      $next $((now - 86400))
  else cat "$here/user.list"
  fi ;;
list-unit-files|list-units)
  key=unit_file; [ "$1" = list-units ] && key=unit
  printf '['
  sed -n "s/^Id=\(.*\)/{\"$key\":\"\1\"}/p" "$here/user.show" | paste -sd, -
  printf ']\n' ;;
show)
  shift
  for a; do
    case "$a" in -*) continue ;; esac
    awk -v id="Id=$a" 'BEGIN { RS = ""; ORS = "\n\n" }
      index($0 "\n", id "\n") == 1 { print; found = 1 }
      END { if (!found) print id "\nLoadState=not-found" }' "$here/user.show"
  done ;;
*) exit 1 ;;
esac
"#;
/// The user's journal; asked for one activation's lines, it logs two, the
/// second naming the activation.
const JOURNALCTL: &str = r#"#!/bin/sh
here=$(dirname "$0")
[ "$1" = --user ] && shift
if [ "$1" = -n ]; then
  for id; do :; done
  echo "${id#*=}" >> "$here/activations"
  printf '{"__REALTIME_TIMESTAMP":"1796000000000000","MESSAGE":"copying","PRIORITY":"6"}\n'
  printf '{"__REALTIME_TIMESTAMP":"1796000001000000","MESSAGE":"disk full in %s","PRIORITY":"3"}\n' "${id#*=}"
  exit 0
fi
cat "$here/user.journal"
"#;

/// The journal's entries for a start of the user's backup.
fn entry(at_ms: u64, id: &str, more: Value) -> String {
    let mut e = json!({
        "__REALTIME_TIMESTAMP": (at_ms * 1000).to_string(),
        "MESSAGE_ID": id,
        "USER_UNIT": "backup.service",
        "USER_INVOCATION_ID": "a",
    });
    e.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    e.to_string()
}

fn now_ms() -> u64 {
    jiff::Timestamp::now().as_millisecond() as u64
}

/// systemd's list of the user's backup timer, times in Unix ms.
fn listed(next: u64, last: u64) -> String {
    json!([{"next": next * 1000, "last": last * 1000,
            "unit": "backup.timer", "activates": "backup.service"}])
    .to_string()
}

/// The user's backup timer: it ran as the node started, so its run is in
/// the week the test shows, and runs again in a minute.
fn fake_systemd(dir: &Path) -> PathBuf {
    let fakes = dir.join("fakes");
    std::fs::create_dir_all(&fakes).unwrap();
    let ran = now_ms() - 2000;
    let config = std::env::var("HOME").unwrap() + "/.config";
    let write = |name: &str, text: String| std::fs::write(fakes.join(name), text).unwrap();
    write("user.list", listed(ran + 62_000, ran));
    write(
        "user.show",
        format!(
            "Id=backup.timer\nLoadState=loaded\nActiveState=active\nTriggers=backup.service\n\
             Description=Nightly backup\nFragmentPath={config}/systemd/user/backup.timer\n\
             TimersMonotonic={{ OnUnitActiveUSec=2min ; next_elapse=0 }}\n\n\
             Id=backup.service\nLoadState=loaded\nActiveState=inactive\nDescription=Back up\nType=oneshot\n\
             ExecStart={{ path=/usr/local/bin/backup ; argv[]=/usr/local/bin/backup --nightly ; ignore_errors=no ; start_time=[n/a] ; stop_time=[n/a] ; pid=0 ; code=(null) ; status=0/0 }}\n"
        ),
    );
    write(
        "user.journal",
        [
            entry(
                ran,
                "7d4958e842da4a758f6c1cdc7b36dcc5",
                json!({"JOB_TYPE": "start"}),
            ),
            entry(
                ran + 2000,
                "39f53479d3a045ac8e11786248231fbf",
                json!({"JOB_TYPE": "start", "JOB_RESULT": "done"}),
            ),
        ]
        .join("\n")
            + "\n",
    );
    write_script(&fakes.join("systemctl"), SYSTEMCTL);
    write_script(&fakes.join("journalctl"), JOURNALCTL);
    fakes
}

/// What the test reaches on the node: its fake systemd's folder.
struct Fixture {
    fakes: PathBuf,
}

/// The whole-hour zone in which now is 12:xx, so the timer's run and next
/// start the tests list around now fall well inside one day on the week,
/// whenever they run. Near midnight its run, drawn at the day's end, is
/// cut to a sliver a click misses (ahjo-fsaz). An `Etc/GMT` name, as the
/// page draws in the system zone's IANA name; its sign is the reverse of
/// the offset.
fn midday_zone() -> String {
    let hour = jiff::Timestamp::now()
        .to_zoned(jiff::tz::TimeZone::UTC)
        .hour();
    match 12 - hour {
        0 => "Etc/GMT".into(),
        east if east > 0 => format!("Etc/GMT-{east}"),
        west => format!("Etc/GMT+{}", -west),
    }
}

/// A node with a paused prompt every minute and the user's fake systemd,
/// with now at midday.
fn start() -> Served<Fixture> {
    // SAFETY: set before anything reads the zone; this test process runs
    // this test alone.
    unsafe { std::env::set_var("TZ", midday_zone()) };
    serve(move || async move {
        let prompts = ahjo_testkit::fresh_dir("operations-prompts");
        // Paused, so it sends nowhere; it still shows when it would. Its
        // target's session is kept by id, so a full list looks the
        // sessions up.
        std::fs::write(
            prompts.join("tsk_minutely.json"),
            r#"{"id":"tsk_minutely","name":"Every minute","prompt":"echo hi",
                "targets":[{"sessionName":"alpha"}],"sessionIds":{"alpha":"$1"},
                "schedule":{"type":"interval","everyMinutes":1,"timezone":"UTC"},
                "enabled":true,"paused":true,"createdAt":"2026-06-27T14:00:00Z",
                "updatedAt":"2026-06-27T14:00:00Z"}"#,
        )
        .unwrap();
        // No workspace is private: the list names none.
        let lists = ahjo_testkit::fresh_dir("operations-private");
        let private = lists.join("private-workspaces.json");
        std::fs::write(&private, r#"{"roots": []}"#).unwrap();
        let config = format!(
            "[scheduled]\ndir = {prompts:?}\n[host]\nsetup = \"\"\nprivate_workspaces = {private:?}\n"
        );
        let node = Node::start(AREAS, &config).await.expect("a node");
        let fakes = fake_systemd(node.dir());
        // SAFETY: set before the node runs any program; this test process
        // runs this test alone.
        unsafe { std::env::set_var("PATH", stubbed_path(&fakes)) };
        Started::new(node, Fixture { fakes }).then(move || {
            let _ = std::fs::remove_dir_all(prompts);
            let _ = std::fs::remove_dir_all(lists);
        })
    })
}

/// The app on Operations against `url`, its link open. An `active` window
/// is brought forward first, as the user's is.
fn open<'a>(
    cx: &'a mut TestAppContext,
    url: &str,
    active: bool,
) -> (Entity<Shell>, &'a mut VisualTestContext) {
    let settings = ahjo_testkit::fresh_dir("operations-app").join("app.json");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    cx.update(|cx| {
        if !cx.has_global::<Asked>() {
            cx.set_global(Asked::default())
        }
    });
    let url = url.to_string();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_scheduled_app::build, toy_files],
            Some(url),
            Some(settings),
            window,
            cx,
        )
    });
    if active {
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert!(cx.update(|window, _| window.is_window_active()));
    }
    until(cx, "the link to open", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub().read(cx).fleet.here().state == LinkState::Open
        })
    });
    until(cx, "the Operations page to show", |cx| {
        shell.read_with(cx, |s, _| s.shown_page()) == Some("scheduled")
    });
    (shell, cx)
}

/// How many times the node listed the user's timers.
fn calls(fakes: &Path) -> usize {
    std::fs::read_to_string(fakes.join("calls"))
        .map(|text| text.lines().count())
        .unwrap_or(0)
}

/// The next start the overdue fake listed last, Unix ms.
fn served(fakes: &Path) -> u64 {
    std::fs::read_to_string(fakes.join("served"))
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(0)
}

/// A selector made at run time, as `debug_bounds` takes them.
fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

/// Now moves on by one tick of the page's clock.
fn tick(cx: &mut VisualTestContext) {
    cx.executor().advance_clock(TICK);
    cx.run_until_parked();
}

/// The user's backup timer on the week, as done or coming.
fn timer_shown(cx: &mut VisualTestContext) -> Option<&'static str> {
    [
        "occurrence-backup.timer-Done",
        "occurrence-backup.timer-Coming",
    ]
    .into_iter()
    .find(|s| cx.debug_bounds(s).is_some())
}

/// The user's timer, once on the week, shown in its details card.
fn inspect_timer(cx: &mut VisualTestContext) {
    until(cx, "the user's timer on the week", |cx| {
        timer_shown(cx).is_some()
    });
    let shown = timer_shown(cx).unwrap();
    click(cx, shown);
    until(cx, "the timer's command in its card", |cx| {
        cx.debug_bounds("timer-command-0").is_some()
    });
}

/// Waits until the page shows the overdue fake's latest reading, and
/// gives its next start (Unix ms): its answer has landed and been gathered.
fn shows_latest(cx: &mut VisualTestContext, fakes: &Path) -> u64 {
    until(cx, "the latest reading shown", |cx| {
        cx.debug_bounds(leak(format!("timer-next-{}", served(fakes))))
            .is_some()
    });
    served(fakes)
}

#[gpui::test]
fn operations_shows_timers_beside_prompts(cx: &mut TestAppContext) {
    let running = start();
    let (_shell, cx) = open(cx, &running.url, false);

    // The prompt every minute is a band, not 10,080 marks.
    until(cx, "the minutely prompt's band", |cx| {
        cx.debug_bounds("band-tsk_minutely").is_some()
    });
    // The user's timer, beside the system's timers that could not be read.
    until(cx, "the user's timer on the week", |cx| {
        timer_shown(cx).is_some()
    });
    assert!(
        cx.debug_bounds("operations-problem").is_some(),
        "the system's timers, unread, are said"
    );
    // What systemd said of it is behind Why.
    assert!(cx.debug_bounds("operations-problem-detail").is_none());
    click(cx, "operations-problem-why");
    until(cx, "what the node said", |cx| {
        cx.debug_bounds("operations-problem-detail").is_some()
    });
    click(cx, "operations-problem-why");
    until(cx, "it put away", |cx| {
        cx.debug_bounds("operations-problem-detail").is_none()
    });
    // The paused prompt is told by its mark.
    assert!(cx.debug_bounds("paused-mark-tsk_minutely").is_some());

    // The timer's card says what its service runs, its program a link
    // that opens it in Files on the timer's node.
    inspect_timer(cx);
    let asked = cx.update(|_, cx| cx.global::<Asked>().clone());
    press_link(cx, "timer-command-0", &asked);
    assert_eq!(
        asked.last().unwrap(),
        ahjo_app_kit::Ask::OpenPath {
            node: ahjo_core::NodeId(running.id.clone()),
            path: "/usr/local/bin/backup".into(),
            beside: true,
        }
    );
    until(cx, "the panel beside the week", |cx| {
        cx.debug_bounds("panel-right").is_some()
    });

    // Its menu only opens it: the host owns its schedule, so nothing
    // here edits, sends, pauses or deletes it.
    cx.simulate_keystrokes("escape");
    let timer = timer_shown(cx).unwrap();
    right_click(cx, timer);
    until(cx, "the timer's menu", |cx| {
        cx.debug_bounds("menu-label-Open").is_some()
    });
    for act in ["Edit", "Send now", "Pause", "Duplicate", "Delete"] {
        let label = leak(format!("menu-label-{act}"));
        assert!(cx.debug_bounds(label).is_none(), "a timer offers no {act}");
    }
    cx.simulate_keystrokes("o");
    until(cx, "O opens its card", |cx| {
        cx.debug_bounds("timer-command-0").is_some()
    });
}

/// The page's clock and the window's activation, for real: a timer always
/// overdue is read again as now moves while the window is active; with the
/// window back, nothing ticks, and coming forward reads it at once.
#[gpui::test]
fn the_clock_reads_only_while_the_window_is_active(cx: &mut TestAppContext) {
    let running = start();
    let fakes = running.fakes.clone();
    std::fs::write(fakes.join("overdue"), "").unwrap();
    let (_shell, cx) = open(cx, &running.url, true);
    inspect_timer(cx);
    let first = shows_latest(cx, &fakes);

    let before = calls(&fakes);
    tick(cx);
    until(cx, "the overdue timer read again", |_| {
        calls(&fakes) == before + 1 && served(&fakes) > first
    });
    shows_latest(cx, &fakes);

    cx.deactivate_window();
    assert!(!cx.update(|window, _| window.is_window_active()));
    let read = calls(&fakes);
    for _ in 0..4 {
        tick(cx);
    }
    assert_eq!(calls(&fakes), read, "no read while the window is back");
    cx.update(|window, _| window.activate_window());
    until(cx, "coming forward reads the overdue timer", |_| {
        calls(&fakes) > read
    });
    shows_latest(cx, &fakes);
    assert_eq!(
        calls(&fakes),
        read + 1,
        "nothing was read while the window was back"
    );
}

/// One start of the user's backup, `Starting` then `Finished` or a
/// failure, as invocation `invocation`.
fn backup_start(at_ms: u64, invocation: &str, failed: bool) -> [String; 2] {
    let started = entry(
        at_ms,
        "7d4958e842da4a758f6c1cdc7b36dcc5",
        json!({"JOB_TYPE": "start", "USER_INVOCATION_ID": invocation}),
    );
    let ended = if failed {
        entry(
            at_ms + 2000,
            "d9b373ed55a64feb8242e02dbe79a49c",
            json!({"UNIT_RESULT": "exit-code", "USER_INVOCATION_ID": invocation}),
        )
    } else {
        entry(
            at_ms + 2000,
            "39f53479d3a045ac8e11786248231fbf",
            json!({"JOB_TYPE": "start", "JOB_RESULT": "done", "USER_INVOCATION_ID": invocation}),
        )
    };
    [started, ended]
}

/// Last week, the backup started 20 times on Tuesday, two of them failing,
/// and twice on Wednesday. The node says Tuesday is frequent: the page
/// draws it as one band with its counts and marks its failures, Wednesday
/// as a mark for each start, and the inspector gives Tuesday's counts.
#[gpui::test]
fn a_frequent_day_is_a_band_with_its_counts_and_a_listed_day_marks(cx: &mut TestAppContext) {
    let running = start();
    let fakes = running.fakes.clone();
    let now = now_ms();
    let zone = jiff::tz::TimeZone::system();
    let last_week =
        ahjo_app_kit::widgets::calendar::Days::week_of(jiff::Timestamp::now(), zone).shifted(-1);
    let noon = |day: usize| last_week.start_of(day).as_millisecond() as u64 + 12 * 3_600_000;
    let mut journal = vec![];
    for i in 0..20u64 {
        let failed = i == 3 || i == 7;
        journal.extend(backup_start(
            noon(1) + i * 300_000,
            &format!("{i:032x}"),
            failed,
        ));
    }
    for i in 0..2u64 {
        journal.extend(backup_start(
            noon(2) + i * 3_600_000,
            &format!("w{i}"),
            false,
        ));
    }
    std::fs::write(fakes.join("user.journal"), journal.join("\n") + "\n").unwrap();
    std::fs::write(
        fakes.join("user.list"),
        listed(now + 3_600_000, noon(2) + 3_600_000),
    )
    .unwrap();
    let (_shell, cx) = open(cx, &running.url, false);
    until(cx, "this week's read shown", |cx| {
        cx.debug_bounds("band-tsk_minutely").is_some()
    });

    click(cx, "operations-back");
    until(cx, "Tuesday's band with its counts", |cx| {
        cx.debug_bounds("band-counts-backup.timer-18-done-2-failed")
            .is_some()
    });
    assert!(
        cx.debug_bounds("occurrence-backup.timer-Failed").is_some(),
        "the frequent day's failures are marked"
    );
    assert!(
        cx.debug_bounds("occurrence-backup.timer-Done").is_some(),
        "the listed day's starts are marked"
    );

    click(cx, "band-backup.timer");
    until(cx, "Tuesday's counts in the card", |cx| {
        cx.debug_bounds("timer-day-18-done-2-failed-2-listed")
            .is_some()
    });
    // With what the day's newest failure logged, asked for by its own id
    // and once.
    until(cx, "the failure's last lines", |cx| {
        cx.debug_bounds("failure-lines").is_some()
    });
    assert_eq!(
        std::fs::read_to_string(fakes.join("activations")).unwrap(),
        format!("{:032x}\n", 7)
    );
    // A start that went well has no failure to say.
    cx.simulate_keystrokes("escape");
    click(cx, "occurrence-backup.timer-Done");
    until(cx, "the start's card", |cx| {
        cx.debug_bounds("card-pressed").is_some() && cx.debug_bounds("timer-command-0").is_some()
    });
    assert!(cx.debug_bounds("failure-lines").is_none());
    assert!(cx.debug_bounds("failure-reading").is_none());
}

/// The link to the node leaves Open: its prompts and timers leave the
/// page at once, and the open card no longer shows the timer as current.
/// Answers that land after are the readings' to drop, tested there.
#[gpui::test]
fn a_node_out_of_reach_shows_neither_its_prompts_nor_its_timers(cx: &mut TestAppContext) {
    let running = start();
    let (shell, cx) = open(cx, &running.url, true);
    until(cx, "the band", |cx| {
        cx.debug_bounds("band-tsk_minutely").is_some()
    });
    // The timer in its card, which stays open over the week.
    inspect_timer(cx);
    assert!(cx.debug_bounds("operations-count-Prompts-1").is_some());
    assert!(cx.debug_bounds("operations-count-Timers-1+").is_some());

    // The link closes, as when its socket drops.
    shell.update(cx, |s, cx| {
        s.hub().update(cx, |hub, cx| {
            let link = hub.fleet.here().link_id();
            hub.handle(Event::Closed(link, "the test cut it".into()), cx)
        })
    });
    cx.run_until_parked();
    assert_ne!(
        shell.read_with(cx, |s, cx| s.hub().read(cx).fleet.here().state),
        LinkState::Open
    );
    until(cx, "the node's operations gone", |cx| {
        cx.debug_bounds("operations-count-Prompts-0").is_some()
            && cx.debug_bounds("operations-count-Timers-0").is_some()
    });
    assert!(
        cx.debug_bounds("timer-command-0").is_none(),
        "the card no longer shows the timer as current"
    );
    assert!(cx.debug_bounds("band-tsk_minutely").is_none());
    assert!(timer_shown(cx).is_none());
}
