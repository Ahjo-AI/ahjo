//! CHROTE's scheduler and API tests (`scheduled/scheduler_test.go`,
//! `api/scheduled_test.go`), in Rust, against a fake runner.

use super::*;
use ahjo_scheduled_contract::{ERROR, PARTIAL, SUBMIT_KEY_DISPATCHED, SUCCESS};

const T0: &str = "2026-06-27T14:00:00Z";

fn at(text: &str) -> Timestamp {
    text.parse().unwrap()
}

fn target(session: &str) -> Target {
    Target {
        session_name: session.into(),
        unix_user: "alice".into(),
    }
}

/// Knows the sessions it was told about and records what it sent.
#[derive(Default)]
struct Fake {
    allowed: Mutex<HashSet<Target>>,
    sent: Mutex<Vec<(Target, String)>>,
    /// Sessions that refuse the paste.
    dead: HashSet<String>,
    /// Sessions closed and started again under the same name: a new id.
    reopened: Mutex<HashSet<String>>,
    /// Holds a send until released, and says it has begun.
    gate: Option<(tokio::sync::mpsc::UnboundedSender<()>, Arc<Notify>)>,
    validate_delay: Duration,
    /// Calls in flight now, and the most there ever were at once.
    busy: Mutex<(usize, usize)>,
}

impl Fake {
    /// Holds one call open briefly and counts how many overlap.
    async fn overlap(&self) {
        {
            let mut b = self.busy.lock().unwrap();
            b.0 += 1;
            b.1 = b.1.max(b.0);
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
        self.busy.lock().unwrap().0 -= 1;
    }
    fn most_at_once(&self) -> usize {
        self.busy.lock().unwrap().1
    }
}

impl Fake {
    fn allow(self, sessions: &[&str]) -> Fake {
        self.allowed
            .lock()
            .unwrap()
            .extend(sessions.iter().map(|s| target(s)));
        self
    }
    fn sends(&self) -> usize {
        self.sent.lock().unwrap().len()
    }
}

impl Runner for Fake {
    fn validate<'a>(&'a self, t: &'a Target) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move {
            self.overlap().await;
            tokio::time::sleep(self.validate_delay).await;
            if t.unix_user == "intruder" {
                return Err(format!("unix user {:?} is not allowed", t.unix_user));
            }
            if self.allowed.lock().unwrap().contains(t) {
                let again = self.reopened.lock().unwrap().contains(&t.session_name);
                Ok(format!(
                    "${}{}",
                    t.session_name,
                    if again { "-2" } else { "" }
                ))
            } else {
                Err(format!("no session {}", t.label()))
            }
        })
    }

    fn holding<'a>(
        &'a self,
        t: &'a Target,
        _pane: &'a str,
        _sent: Timestamp,
    ) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move { Ok(format!("${}", t.session_name)) })
    }

    fn send<'a>(
        &'a self,
        t: &'a Target,
        _session: Option<&'a str>,
        prompt: &'a str,
        _deadline: Duration,
    ) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move {
            self.overlap().await;
            self.sent.lock().unwrap().push((t.clone(), prompt.into()));
            if let Some((entered, release)) = &self.gate {
                let _ = entered.send(());
                release.notified().await;
            }
            if self.dead.contains(&t.session_name) {
                return Err("session is gone".into());
            }
            Ok("%7".into())
        })
    }
}

fn service(dir: &std::path::Path, fake: Arc<Fake>, now: Arc<Mutex<Timestamp>>) -> Scheduled {
    let mut s = Scheduled::new(dir.to_path_buf(), fake);
    s.now = Box::new(move || *now.lock().unwrap());
    s
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ahjo-scheduled-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn persisted(id: &str, every: i64, next: Option<&str>) -> ScheduledPrompt {
    ScheduledPrompt {
        id: id.into(),
        name: "persisted".into(),
        prompt: "hello from scheduler".into(),
        targets: vec![target("ops")],
        session_ids: Default::default(),
        schedule: Schedule {
            kind: "interval".into(),
            every_minutes: every,
            timezone: "UTC".into(),
            ..Schedule::default()
        },
        changed_sends: vec![],
        enabled: true,
        paused: false,
        next_send: next.map(at),
        last_send: None,
        last_status: String::new(),
        created_by: String::new(),
        updated_by: String::new(),
        created_at: at("2026-06-27T13:00:00Z"),
        updated_at: at("2026-06-27T13:00:00Z"),
        recent_sends: vec![],
        audit: vec![],
        held: String::new(),
        sending: None,
        replaced: vec![],
    }
}

/// TestSchedulerTickReloadsTasksComputesNextRunAndFiresDueTasks.
#[tokio::test]
async fn the_timer_computes_next_sends_and_fires_due_prompts_once() {
    let dir = scratch("tick");
    let now = Arc::new(Mutex::new(at(T0)));
    let fake = Arc::new(Fake::default().allow(&["ops"]));
    let s = service(&dir, fake.clone(), now.clone());
    s.store.save(&persisted("tsk_manual", 10, None)).unwrap();
    s.prime().unwrap();
    let want = at("2026-06-27T14:10:00Z");
    assert_eq!(s.get("tsk_manual").unwrap().next_send, Some(want));
    assert!(s.send_due().await.unwrap().is_empty());

    *now.lock().unwrap() = at("2026-06-27T14:05:00Z");
    assert!(s.send_due().await.unwrap().is_empty(), "not due yet");
    assert_eq!(
        s.get("tsk_manual").unwrap().next_send,
        Some(want),
        "no drift"
    );
    assert_eq!(fake.sends(), 0);

    *now.lock().unwrap() = want;
    assert_eq!(s.send_due().await.unwrap().len(), 1);
    let fired = s.get("tsk_manual").unwrap();
    assert_eq!(fake.sent.lock().unwrap()[0].1, "hello from scheduler");
    assert_eq!(fired.last_status, SUCCESS);
    assert_eq!(fired.recent_sends.len(), 1);
    assert_eq!(fired.next_send, Some(at("2026-06-27T14:20:00Z")));
    assert!(s.send_due().await.unwrap().is_empty(), "fires once");
    std::fs::remove_dir_all(dir).unwrap();
}

/// TestSchedulerDoesNotResurrectTaskDeletedDuringFire.
/// A prompt made before sessions were known by id learns its session's id at
/// its first send; when another session later has that name, the timer
/// sends nothing and holds the prompt, saying why.
#[tokio::test]
async fn the_timer_holds_a_prompt_whose_session_was_replaced() {
    let dir = scratch("replaced");
    let now = Arc::new(Mutex::new(at(T0)));
    let fake = Arc::new(Fake::default().allow(&["ops"]));
    let s = service(&dir, fake.clone(), now.clone());
    s.store.save(&persisted("tsk_aimed", 10, None)).unwrap();
    s.prime().unwrap();
    *now.lock().unwrap() = at("2026-06-27T14:10:00Z");
    assert_eq!(s.send_due().await.unwrap().len(), 1);
    assert_eq!(s.get("tsk_aimed").unwrap().session_ids["alice/ops"], "$ops");

    fake.reopened.lock().unwrap().insert("ops".into());
    *now.lock().unwrap() = at("2026-06-27T14:20:00Z");
    assert!(s.send_due().await.unwrap().is_empty());
    assert_eq!(fake.sends(), 1, "nothing typed into the newcomer");
    let held = s.get("tsk_aimed").unwrap().held;
    assert!(held.contains("alice/ops is another session"), "{held}");
}

#[tokio::test]
async fn a_prompt_deleted_while_it_fires_stays_deleted() {
    let dir = scratch("resurrect");
    let now = Arc::new(Mutex::new(at(T0)));
    let release = Arc::new(Notify::new());
    let (entered, mut began) = tokio::sync::mpsc::unbounded_channel();
    let fake = Arc::new(
        Fake {
            gate: Some((entered, release.clone())),
            ..Fake::default()
        }
        .allow(&["ops"]),
    );
    let s = Arc::new(service(&dir, fake, now));
    s.store
        .save(&persisted("tsk_gone", 10, Some("2026-06-27T13:59:00Z")))
        .unwrap();
    s.prime().unwrap();
    let firing = tokio::spawn({
        let s = s.clone();
        async move { s.send_due().await }
    });
    began.recv().await.unwrap();
    assert!(
        s.store.delete("tsk_gone").unwrap(),
        "deleted by hand mid-fire"
    );
    release.notify_one();
    firing.await.unwrap().unwrap();
    assert!(matches!(s.get("tsk_gone"), Err(Error::NotFound)));
    std::fs::remove_dir_all(dir).unwrap();
}

/// TestFireTaskFansOutToEveryTargetAndSurvivesOneDeadSession.
#[tokio::test]
async fn a_send_fans_out_and_survives_one_dead_session() {
    let dir = scratch("fanout");
    let now = Arc::new(Mutex::new(at(T0)));
    let fake = Arc::new(
        Fake {
            dead: ["worker-2".to_string()].into(),
            ..Fake::default()
        }
        .allow(&["worker-1", "worker-2", "worker-3"]),
    );
    let s = service(&dir, fake.clone(), now);
    let mut prompt = persisted("tsk_fan", 10, None);
    prompt.targets = vec![target("worker-1"), target("worker-2"), target("worker-3")];
    let send = s.fire(&mut prompt, "manual").await.unwrap();
    assert_eq!(fake.sends(), 3, "a dead session does not stop the rest");
    assert_eq!(send.status, PARTIAL);
    assert_eq!(send.message, "alice/worker-2: session is gone");
    let order: Vec<_> = send
        .targets
        .iter()
        .map(|t| t.session_name.as_str())
        .collect();
    assert_eq!(
        order,
        ["worker-1", "worker-2", "worker-3"],
        "in the prompt's order"
    );
    assert!(send.targets[0].submit_key_dispatched);
    assert_eq!(send.targets[0].message, SUBMIT_KEY_DISPATCHED);
    assert_eq!(send.targets[1].status, ERROR);
    assert_eq!(prompt.last_status, PARTIAL);
    let _ = std::fs::remove_dir_all(dir);
}

/// TestFireTaskBoundsConcurrentFanOutAndPreservesTargetOrder and
/// TestCreateBoundsConcurrentTargetValidation.
#[tokio::test]
async fn checks_and_sends_overlap_at_most_eight_at_a_time() {
    let dir = scratch("bounded");
    let names: Vec<String> = (0..32).map(|i| format!("worker-{i}")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let fake = Arc::new(Fake::default().allow(&refs));
    let s = service(&dir, fake.clone(), Arc::new(Mutex::new(at(T0))));
    let mut prompt = persisted("tsk_wide", 10, None);
    prompt.targets = names.iter().map(|n| target(n)).collect();
    s.prepare(&mut prompt, true).await.unwrap();
    assert_eq!(fake.most_at_once(), CONCURRENT_DELIVERIES, "validation");
    *fake.busy.lock().unwrap() = (0, 0);
    let send = s.fire(&mut prompt, "manual").await.unwrap();
    assert_eq!(send.status, SUCCESS);
    assert_eq!(fake.most_at_once(), CONCURRENT_DELIVERIES, "delivery");
    let order: Vec<_> = send.targets.iter().map(|t| &t.session_name).collect();
    assert_eq!(
        order,
        names.iter().collect::<Vec<_>>(),
        "in the prompt's order"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// TestConcurrentRunNowCannotDispatchTwiceOrLoseReceipt,
/// TestRunNowBlocksConcurrentTaskMutation and
/// TestManualRunClaimPreventsConcurrentScheduledDispatch.
#[tokio::test]
async fn a_running_prompt_refuses_every_other_mutation_and_the_timer() {
    let dir = scratch("claims");
    let now = Arc::new(Mutex::new(at(T0)));
    let release = Arc::new(Notify::new());
    let (entered, mut began) = tokio::sync::mpsc::unbounded_channel();
    let fake = Arc::new(
        Fake {
            gate: Some((entered, release.clone())),
            ..Fake::default()
        }
        .allow(&["ops"]),
    );
    let s = Arc::new(service(&dir, fake.clone(), now));
    s.store
        .save(&persisted("tsk_busy", 10, Some("2026-06-27T13:59:00Z")))
        .unwrap();
    s.prime().unwrap();
    let manual = tokio::spawn({
        let s = s.clone();
        async move { s.send_now("tsk_busy", "first").await.map(|_| ()) }
    });
    began.recv().await.unwrap();
    let conflict = |r: Result<()>| matches!(r, Err(Error::Conflict(_)));
    assert!(conflict(s.send_now("tsk_busy", "second").await.map(|_| ())));
    let rename = Patch {
        name: Some("stale patch".into()),
        ..Patch::default()
    };
    assert!(conflict(s.patch("tsk_busy", rename).await.map(|_| ())));
    assert!(conflict(s.pause("tsk_busy", "pauser").map(|_| ())));
    assert!(conflict(s.resume("tsk_busy", "resumer").await.map(|_| ())));
    assert!(conflict(s.delete("tsk_busy")));
    assert!(
        s.send_due().await.unwrap().is_empty(),
        "the timer leaves it"
    );
    assert!(
        Error::Conflict("tsk_busy".into())
            .to_string()
            .contains("already being modified")
    );
    release.notify_one();
    manual.await.unwrap().unwrap();
    let prompt = s.get("tsk_busy").unwrap();
    assert_eq!((prompt.recent_sends.len(), fake.sends()), (1, 1));
    std::fs::remove_dir_all(dir).unwrap();
}

/// TestDeliveryRunTimeoutIncludesValidation.
#[tokio::test]
async fn one_deadline_covers_validation_and_the_paste() {
    let dir = scratch("deadline");
    let fake = Arc::new(
        Fake {
            validate_delay: Duration::from_millis(60),
            ..Fake::default()
        }
        .allow(&["worker-1"]),
    );
    let mut s = service(&dir, fake.clone(), Arc::new(Mutex::new(at(T0))));
    s.send_timeout = Duration::from_millis(20);
    let mut prompt = persisted("tsk_budget", 10, None);
    prompt.targets = vec![target("worker-1")];
    let send = s.fire(&mut prompt, "manual").await.unwrap();
    assert_eq!(fake.sends(), 0, "no fresh deadline after validation");
    assert_eq!(send.status, ERROR);
    assert!(send.targets[0].message.contains("deadline"), "{send:?}");
}

#[tokio::test]
async fn the_timer_sleeps_to_the_earliest_prompt_and_wakes_on_a_change() {
    let dir = scratch("timer");
    let fake = Arc::new(Fake::default().allow(&["ops"]));
    let s = Arc::new(Scheduled::new(dir.clone(), fake.clone()));
    let later = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(1);
    let mut prompt = persisted("tsk_later", 120, None);
    prompt.next_send = Some(later);
    s.save(&prompt).unwrap();
    let timer = tokio::spawn(s.clone().run());
    // The timer runs until it sleeps towards the later prompt, so only the
    // next save can wake it in time.
    tokio::task::yield_now().await;
    let soon = jiff::Timestamp::now() + jiff::SignedDuration::from_millis(150);
    let mut prompt = persisted("tsk_soon", 10, None);
    prompt.next_send = Some(soon);
    s.save(&prompt).unwrap();
    // A send is written to disk before and after it goes, which a busy disk
    // makes slow: wait for its record, not for a time (ahjo-467k).
    let recorded = async {
        while s.get("tsk_soon").unwrap().recent_sends.is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(ahjo_testkit::timeout(Duration::from_secs(10)), recorded)
        .await
        .expect("the save woke the timer, which sent it");
    let sent = s.get("tsk_soon").unwrap();
    assert!(
        sent.recent_sends[0].started_at >= soon,
        "not before its time"
    );
    assert!(sent.next_send.unwrap() > soon);
    assert_eq!(fake.sends(), 1, "once, and the later prompt not at all");
    timer.abort();
    std::fs::remove_dir_all(dir).unwrap();
}

/// Review 13: a send whose record would not save kept its past due time,
/// so the timer sent the same prompt again and again.
#[cfg(unix)]
#[tokio::test]
async fn a_send_that_cannot_be_recorded_is_held_back_not_sent_again() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("unsaved");
    let release = Arc::new(Notify::new());
    let (entered, mut began) = tokio::sync::mpsc::unbounded_channel();
    let fake = Arc::new(
        Fake {
            gate: Some((entered, release.clone())),
            ..Fake::default()
        }
        .allow(&["ops"]),
    );
    let s = Arc::new(service(&dir, fake.clone(), Arc::new(Mutex::new(at(T0)))));
    s.store
        .save(&persisted("tsk_full", 10, Some("2026-06-27T13:59:00Z")))
        .unwrap();
    s.prime().unwrap();
    let firing = tokio::spawn({
        let s = s.clone();
        async move { s.send_due().await }
    });
    began.recv().await.unwrap();
    // The disk fills (here: the folder turns read-only) while it sends.
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    release.notify_one();
    assert!(firing.await.unwrap().is_err(), "said, not swallowed");
    assert_eq!(fake.sends(), 1);
    assert!(s.send_due().await.unwrap().is_empty(), "never sent again");
    assert_eq!(fake.sends(), 1);
    let held = s.get("tsk_full").unwrap().held;
    assert!(held.contains("could not be saved"), "{held}");
    let (events, _) = s.events.listen();
    assert!(
        events
            .iter()
            .any(|e| e.failure && e.text.contains("tsk_full"))
    );
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    // Resumed, it saves again and is no longer held.
    s.resume("tsk_full", "op").await.unwrap();
    assert!(s.get("tsk_full").unwrap().held.is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

/// Review 13: a prompt file that stopped reading was read again on every
/// wake, making no progress.
#[tokio::test]
async fn a_due_prompt_whose_file_does_not_read_is_held_back() {
    let dir = scratch("unreadable");
    let fake = Arc::new(Fake::default().allow(&["ops"]));
    let s = service(&dir, fake.clone(), Arc::new(Mutex::new(at(T0))));
    s.save(&persisted("tsk_torn", 10, Some("2026-06-27T13:59:00Z")))
        .unwrap();
    std::fs::write(dir.join("tsk_torn.json"), "{ torn").unwrap();
    assert!(s.send_due().await.is_err());
    assert!(
        !s.due.lock().unwrap().contains_key("tsk_torn"),
        "not tried again"
    );
    assert!(s.send_due().await.unwrap().is_empty());
    assert_eq!(fake.sends(), 0);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Review 17: a node stopped mid-send left the prompt due at the time it
/// was sending for, so the restarted node sent the same prompt again.
#[tokio::test]
async fn a_send_cut_short_by_a_restart_is_held_unconfirmed_not_sent_again() {
    let dir = scratch("restart");
    let release = Arc::new(Notify::new());
    let (entered, mut began) = tokio::sync::mpsc::unbounded_channel();
    let fake = Arc::new(
        Fake {
            gate: Some((entered, release.clone())),
            ..Fake::default()
        }
        .allow(&["ops"]),
    );
    let now = Arc::new(Mutex::new(at(T0)));
    let first = Arc::new(service(&dir, fake.clone(), now.clone()));
    first
        .store
        .save(&persisted("tsk_cut", 10, Some("2026-06-27T13:59:00Z")))
        .unwrap();
    first.prime().unwrap();
    let firing = tokio::spawn({
        let s = first.clone();
        async move { s.send_due().await }
    });
    began.recv().await.unwrap();
    // The node stops while the prompt is going out.
    firing.abort();
    let _ = firing.await;
    drop(first);
    assert_eq!(fake.sends(), 1);

    let again = Arc::new(Fake::default().allow(&["ops"]));
    let s = service(&dir, again.clone(), now.clone());
    s.prime().unwrap();
    assert!(s.send_due().await.unwrap().is_empty());
    *now.lock().unwrap() = at("2026-06-27T15:00:00Z");
    assert!(
        s.send_due().await.unwrap().is_empty(),
        "not at its next time either"
    );
    assert_eq!(again.sends(), 0, "never sent again");
    let held = s.get("tsk_cut").unwrap().held;
    assert!(
        held.contains("unconfirmed") && held.contains("check the agent"),
        "{held}"
    );
    assert!(s.list().unwrap()[0].held.contains("unconfirmed"));

    // The user checks the agent and resumes it: it sends again.
    s.resume("tsk_cut", "op").await.unwrap();
    let prompt = s.get("tsk_cut").unwrap();
    assert!(prompt.held.is_empty() && prompt.sending.is_none());
    let unsent: Vec<_> = prompt.unsent().into_iter().flat_map(|u| u.due).collect();
    assert_eq!(unsent[0], at("2026-06-27T14:09:00Z"), "13:59 may have gone");
    *now.lock().unwrap() = prompt.next_send.unwrap();
    assert_eq!(s.send_due().await.unwrap().len(), 1);
    assert_eq!(again.sends(), 1);
    assert!(
        s.get("tsk_cut").unwrap().sending.is_none(),
        "recorded, settled"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

/// Review 17: a send that cannot be written ahead is not sent at all,
/// scheduled or manual.
#[cfg(unix)]
#[tokio::test]
async fn a_send_that_cannot_be_written_ahead_sends_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("ahead");
    let fake = Arc::new(Fake::default().allow(&["ops"]));
    let s = service(&dir, fake.clone(), Arc::new(Mutex::new(at(T0))));
    s.save(&persisted("tsk_ro", 10, Some("2026-06-27T13:59:00Z")))
        .unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    assert!(s.send_due().await.is_err(), "said, not swallowed");
    assert!(s.send_now("tsk_ro", "op").await.is_err());
    assert!(s.send_due().await.unwrap().is_empty());
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(fake.sends(), 0);
    let held = s.get("tsk_ro").unwrap().held;
    assert!(held.contains("nothing was sent"), "{held}");
    std::fs::remove_dir_all(dir).unwrap();
}

/// Review 17: a manual send whose record would not save left the prompt as
/// it was, due, so the timer sent it again.
#[cfg(unix)]
#[tokio::test]
async fn a_manual_send_that_cannot_be_recorded_is_held_back() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("manual-unsaved");
    let release = Arc::new(Notify::new());
    let (entered, mut began) = tokio::sync::mpsc::unbounded_channel();
    let fake = Arc::new(
        Fake {
            gate: Some((entered, release.clone())),
            ..Fake::default()
        }
        .allow(&["ops"]),
    );
    let s = Arc::new(service(&dir, fake.clone(), Arc::new(Mutex::new(at(T0)))));
    s.save(&persisted("tsk_hand", 10, Some("2026-06-27T13:59:00Z")))
        .unwrap();
    let manual = tokio::spawn({
        let s = s.clone();
        async move { s.send_now("tsk_hand", "op").await }
    });
    began.recv().await.unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    release.notify_one();
    assert!(manual.await.unwrap().is_err());
    assert!(s.send_due().await.unwrap().is_empty(), "not sent again");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(fake.sends(), 1);
    let held = s.get("tsk_hand").unwrap().held;
    assert!(
        held.contains("manual send") && held.contains("could not be saved"),
        "{held}"
    );
    // A restart does not resend it either: its send was written ahead.
    let again = Arc::new(Fake::default().allow(&["ops"]));
    let restarted = service(&dir, again.clone(), Arc::new(Mutex::new(at(T0))));
    restarted.prime().unwrap();
    assert!(restarted.send_due().await.unwrap().is_empty());
    assert_eq!(again.sends(), 0);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Review 17: one prompt file that did not read failed the whole list and
/// stopped the node from starting.
#[tokio::test]
async fn one_unreadable_file_neither_hides_the_rest_nor_stops_the_node() {
    let dir = scratch("broken");
    let fake = Arc::new(Fake::default().allow(&["ops"]));
    let s = service(&dir, fake.clone(), Arc::new(Mutex::new(at(T0))));
    s.store
        .save(&persisted("tsk_good", 10, Some("2026-06-27T13:59:00Z")))
        .unwrap();
    std::fs::write(dir.join("tsk_bad.json"), "{ torn").unwrap();
    s.prime().expect("the node starts");
    let prompts = s.list().unwrap();
    assert_eq!(prompts.len(), 2, "{prompts:?}");
    assert_eq!(prompts[0].id, "tsk_good");
    assert!(prompts[0].held.is_empty());
    assert_eq!(prompts[1].id, "tsk_bad");
    assert!(
        prompts[1].held.contains("does not read"),
        "{}",
        prompts[1].held
    );
    assert!(!prompts[1].enabled && prompts[1].next_send.is_none());
    let sends = s.send_due().await.unwrap();
    assert_eq!(sends.len(), 1, "the healthy prompt still sends");
    assert_eq!(fake.sends(), 1);
    // Through the commands too.
    let api = commands_on(Arc::new(s), fake, dir.clone());
    let listed = api.ok("scheduled_list", json!({"full": true})).await;
    assert_eq!(
        listed["scheduled_prompts"].as_array().unwrap().len(),
        2,
        "{listed}"
    );
    assert_eq!(listed["scheduled_prompts"][1]["id"], "tsk_bad");
    std::fs::remove_dir_all(dir).unwrap();
}

/// Review 13: a due prompt held by a manual send made the timer retry at
/// once, over and over, until the claim went.
#[tokio::test]
async fn a_claimed_due_prompt_waits_for_its_claim_without_spinning() {
    let dir = scratch("claimed");
    let fake = Arc::new(Fake::default().allow(&["ops"]));
    let looks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut s = Scheduled::new(dir.clone(), fake.clone());
    s.now = Box::new({
        let looks = looks.clone();
        move || {
            looks.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            at(T0)
        }
    });
    let s = Arc::new(s);
    s.save(&persisted("tsk_busy", 10, Some("2026-06-27T13:59:00Z")))
        .unwrap();
    let claim = s.claim("tsk_busy").unwrap();
    let timer = tokio::spawn(s.clone().run());
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(fake.sends(), 0, "left to its claim");
    let idle = looks.load(std::sync::atomic::Ordering::SeqCst);
    assert!(idle <= 2, "the timer waits, it does not spin: {idle} looks");
    drop(claim);
    // Waits on the send, not a fixed time: a loaded machine may take
    // longer, and a lost wakeup never sends (claimed alone, the timer
    // waits only for a change).
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while fake.sends() == 0 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(fake.sends(), 1, "the claim's release woke it");
    timer.abort();
    std::fs::remove_dir_all(dir).unwrap();
}

// The commands, as the app and the command line call them: CHROTE's
// api/scheduled_test.go, on commands.

struct Api {
    commands: Vec<ahjo_node_kit::Command>,
    fake: Arc<Fake>,
    dir: PathBuf,
}

fn commands_on(s: Arc<Scheduled>, fake: Arc<Fake>, dir: PathBuf) -> Api {
    commands_moving(s, fake, dir, false)
}

/// The commands of a node whose `[scheduled] moves` is `moves`.
fn commands_moving(s: Arc<Scheduled>, fake: Arc<Fake>, dir: PathBuf, moves: bool) -> Api {
    let ctx = Arc::new(crate::commands::Ctx {
        node: ahjo_core::NodeId("n1".into()),
        scheduled: s,
        moves,
    });
    Api {
        commands: crate::commands::commands(&ctx),
        fake,
        dir,
    }
}

fn api(name: &str, sessions: &[&str]) -> Api {
    let dir = scratch(name);
    let fake = Arc::new(Fake::default().allow(sessions));
    let s = Arc::new(service(&dir, fake.clone(), Arc::new(Mutex::new(at(T0)))));
    commands_on(s, fake, dir)
}

impl Api {
    async fn call(&self, name: &str, args: Value) -> Result<Value, ahjo_core::Error> {
        let command = self.commands.iter().find(|c| c.name == name).unwrap();
        (command.call)(args).await
    }
    async fn ok(&self, name: &str, args: Value) -> Value {
        match self.call(name, args).await {
            Ok(answer) => answer,
            Err(error) => panic!("{name}: {error}"),
        }
    }
}

use serde_json::{Value, json};

/// TestScheduledTasksAPIEnvelopeAndLifecycle.
#[tokio::test]
async fn a_prompt_lives_through_the_commands() {
    let a = api("api-life", &["ops"]);
    let created = a
        .ok(
            "scheduled_create",
            json!({"name": "Standup nudge", "prompt": "hello; rm -rf / $(whoami)",
                "sessions": ["alice/ops"], "every": 15, "timezone": "UTC", "by": "agent:test"}),
        )
        .await;
    let prompt = &created["scheduled_prompt"];
    let id = prompt["id"].as_str().unwrap().to_string();
    assert!(id.starts_with("tsk_"));
    assert_eq!(prompt["enabled"], true);
    assert_eq!(prompt["paused"], false);
    assert_eq!(prompt["next_send"], "2026-06-27T14:15:00Z");
    assert_eq!(
        (prompt["created_by"].as_str(), prompt["updated_by"].as_str()),
        (Some("agent:test"), Some("agent:test"))
    );

    let listed = a.ok("scheduled_list", json!({"full": true})).await;
    assert_eq!(listed["scheduled_prompts"][0]["id"], id.as_str());
    assert_eq!(
        listed["scheduled_prompts"][0]["prompt"],
        "hello; rm -rf / $(whoami)"
    );
    let summary = a.ok("scheduled_list", json!({})).await;
    assert_eq!(
        summary["scheduled_prompts"][0]["sessions"],
        json!(["alice/ops"])
    );
    assert!(summary["scheduled_prompts"][0].get("prompt").is_none());
    let read = a.ok("scheduled_show", json!({"id": id})).await;
    assert_eq!(read["scheduled_prompt"]["id"], id.as_str());

    let patched = a
        .ok(
            "scheduled_edit",
            json!({"id": id, "name": "Renamed nudge", "prompt": "patched literal prompt",
                "every": 30, "timezone": "UTC", "by": "agent:patch"}),
        )
        .await;
    assert_eq!(patched["scheduled_prompt"]["name"], "Renamed nudge");
    assert_eq!(patched["scheduled_prompt"]["schedule"]["every_minutes"], 30);
    assert_eq!(patched["scheduled_prompt"]["updated_by"], "agent:patch");

    let paused = a.ok("scheduled_pause", json!({"id": id})).await;
    assert_eq!(paused["scheduled_prompt"]["paused"], true);
    assert!(paused["scheduled_prompt"].get("next_send").is_none());
    let resumed = a.ok("scheduled_resume", json!({"id": id})).await;
    assert_eq!(resumed["scheduled_prompt"]["paused"], false);
    assert!(resumed["scheduled_prompt"]["next_send"].is_string());

    let ran = a
        .ok("scheduled_send", json!({"id": id, "by": "user"}))
        .await;
    assert!(ran["send"].is_object());
    assert_eq!(ran["scheduled_prompt"]["last_status"], "success");
    assert_eq!(
        ran["scheduled_prompt"]["recent_sends"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        ran["scheduled_prompt"]["audit"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()["actor"],
        "user"
    );
    assert_eq!(a.fake.sent.lock().unwrap()[0].1, "patched literal prompt");

    let deleted = a.ok("scheduled_delete", json!({"id": id})).await;
    assert_eq!(deleted["deleted"], id.as_str());
    let gone = a
        .call("scheduled_show", json!({"id": id}))
        .await
        .unwrap_err();
    assert_eq!(gone.code, NOT_FOUND);
    std::fs::remove_dir_all(&a.dir).unwrap();
}

/// TestScheduledTasksAPIFansOneTaskOutToManySessions.
#[tokio::test]
async fn one_prompt_fans_out_to_many_sessions() {
    let a = api("api-fan", &["worker-1", "worker-2", "worker-3"]);
    let created = a
        .ok(
            "scheduled_create",
            json!({"name": "Continue work", "prompt": "Continue if work is clear",
                "sessions": ["alice/worker-1", "alice/worker-2", "alice/worker-3"],
                "cron": "0 16 * * *", "timezone": "Europe/Helsinki"}),
        )
        .await;
    let id = created["scheduled_prompt"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        created["scheduled_prompt"]["targets"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let ran = a.ok("scheduled_send", json!({"id": id})).await;
    assert_eq!(ran["scheduled_prompt"]["last_status"], "success");
    assert_eq!(a.fake.sends(), 3);
    assert_eq!(
        ran["scheduled_prompt"]["recent_sends"][0]["targets"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let patched = a
        .ok(
            "scheduled_edit",
            json!({"id": id, "sessions": ["alice/worker-2"], "by": "agent:patch"}),
        )
        .await;
    assert_eq!(
        patched["scheduled_prompt"]["targets"],
        json!([{"session_name":"worker-2","unix_user":"alice"}])
    );
    std::fs::remove_dir_all(&a.dir).unwrap();
}

/// TestScheduledTasksAPIValidationRejectsUnsafeOrInvalidRequests, less
/// what only the HTTP route took (a socket, the retired single target).
#[tokio::test]
async fn invalid_prompts_are_refused_and_send_nothing() {
    for (args, code, mention) in [
        (
            json!({"prompt": "   ", "sessions": ["alice/ops"], "every": 15}),
            BAD_REQUEST,
            "",
        ),
        (
            json!({"prompt": "hello", "sessions": [], "every": 15}),
            BAD_REQUEST,
            "at least one target",
        ),
        (
            json!({"prompt": "hello", "sessions": ["alice/ops"], "every": 0}),
            BAD_REQUEST,
            "",
        ),
        (
            json!({"prompt": "hello", "sessions": ["alice/ops"], "cron": "61 * * * *"}),
            BAD_REQUEST,
            "",
        ),
        (
            json!({"prompt": "hello", "sessions": ["alice/ops"]}),
            BAD_REQUEST,
            "every, cron or at",
        ),
        (
            json!({"prompt": "hello", "sessions": ["alice/missing"], "every": 15}),
            TARGET_NOT_FOUND,
            "target",
        ),
        (
            json!({"prompt": "hello", "sessions": ["intruder/ops"], "every": 15}),
            TARGET_NOT_FOUND,
            "not allowed",
        ),
    ] {
        let a = api("api-invalid", &["ops"]);
        let mut args = args;
        args["name"] = json!("bad");
        let refused = a.call("scheduled_create", args.clone()).await.unwrap_err();
        assert_eq!(refused.code, code, "{args}: {refused:?}");
        assert!(refused.message.contains(mention), "{args}: {refused:?}");
        assert_eq!(a.fake.sends(), 0, "a refused prompt sent nothing");
        let _ = std::fs::remove_dir_all(&a.dir);
    }
}

/// TestWriteScheduledErrorReportsTaskMutationConflict.
#[test]
fn a_conflict_answers_409() {
    let coded: ahjo_core::Error = Error::Conflict("tsk_x".into()).into();
    assert_eq!(
        crate::commands::failure_status(&coded).map(|s| s.as_u16()),
        Some(409)
    );
}

/// #237: a renamed session keeps its prompts, and only the server it is on
/// is followed.
#[tokio::test]
async fn a_renamed_session_keeps_its_prompts() {
    let dir = scratch("rename");
    let now = Arc::new(Mutex::new(at(T0)));
    let s = service(&dir, Arc::new(Fake::default()), now);
    let mut both = persisted("tsk_both", 10, None);
    both.targets = vec![target("ops"), target("build")];
    let mut other = persisted("tsk_other", 10, None);
    other.targets = vec![Target {
        session_name: "ops".into(),
        unix_user: "bob".into(),
    }];
    s.store.save(&both).unwrap();
    s.store.save(&other).unwrap();
    assert_eq!(
        s.follow_rename("alice", "ops", "ops-2").await.unwrap(),
        ["tsk_both"]
    );
    let both = s.get("tsk_both").unwrap();
    let names: Vec<_> = both
        .targets
        .iter()
        .map(|t| t.session_name.as_str())
        .collect();
    assert_eq!(names, ["ops-2", "build"]);
    assert_eq!(
        both.audit.last().unwrap().message,
        "session ops renamed to ops-2"
    );
    assert_eq!(
        s.get("tsk_other").unwrap().targets[0].session_name,
        "ops",
        "bob's ops is another session"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// A session is the one a target was tied to while its server is the same
/// one; a restarted server gives ids from the start again, so there the
/// name decides. A tie kept before servers were kept compares by id.
#[test]
fn a_tie_follows_the_name_only_onto_a_restarted_server() {
    assert_eq!(tie("$3 41:100", "$3 41:100"), Tie::Same);
    assert_eq!(tie("$3 41:100", "$5 41:100"), Tie::Other);
    assert_eq!(tie("$3 41:100", "$0 77:200"), Tie::Moved);
    assert_eq!(tie("$3 41:100", "$3 77:200"), Tie::Moved);
    assert_eq!(tie("$3", "$3 41:100"), Tie::Moved);
    assert_eq!(tie("$3", "$0 41:100"), Tie::Other);
}

/// Review of ahjo-b5j.1: a copy is made paused and keeps whether its
/// original was switched off, so duplicating a disabled prompt never starts
/// it sending; and `by` names an actor as the relays do.
#[tokio::test]
async fn a_copy_of_a_disabled_prompt_stays_off_and_actors_are_agents() {
    let dir = scratch("copy-off");
    let fake = Arc::new(Fake::default().allow(&["ops"]));
    let s = Arc::new(service(&dir, fake.clone(), Arc::new(Mutex::new(at(T0)))));
    let mut off = persisted("tsk_off", 10, None);
    off.enabled = false;
    s.store.save(&off).unwrap();
    let a = commands_on(s, fake, dir);

    let copy = a
        .ok("scheduled_copy", json!({"id": "tsk_off", "by": "writer"}))
        .await;
    let copy = &copy["scheduled_prompt"];
    assert_eq!(copy["enabled"], false, "{copy}");
    assert_eq!(copy["paused"], true);
    assert_eq!(copy["created_by"], "agent:writer");
    let unnamed = a.ok("scheduled_pause", json!({"id": "tsk_off"})).await;
    assert_eq!(unnamed["scheduled_prompt"]["updated_by"], "agent:ahjo");
    let refused = a
        .call(
            "scheduled_pause",
            json!({"id": "tsk_off", "by": "two words"}),
        )
        .await
        .unwrap_err();
    assert!(
        refused.message.contains("is no actor"),
        "{}",
        refused.message
    );
}

/// A once is sent at its time and never again; afterwards it keeps its send
/// and has no next one, Resume and an edit that keeps the time leave it so,
/// and an edit to a new time schedules it again. A time already passed is
/// refused.
#[tokio::test]
async fn a_once_sends_one_time_and_stays_with_its_send() {
    let dir = scratch("once");
    let now = Arc::new(Mutex::new(at(T0)));
    let fake = Arc::new(Fake::default().allow(&["ops"]));
    let s = Arc::new(service(&dir, fake.clone(), now.clone()));
    let a = commands_on(s.clone(), fake.clone(), dir.clone());
    let created = a
        .ok(
            "scheduled_create",
            json!({"name": "review", "prompt": "Review the night", "sessions": ["alice/ops"],
                "at": "2026-06-27T18:30", "timezone": "Europe/Helsinki"}),
        )
        .await;
    let id = created["scheduled_prompt"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        created["scheduled_prompt"]["next_send"],
        "2026-06-27T15:30:00Z"
    );

    *now.lock().unwrap() = at("2026-06-27T15:30:00Z");
    assert_eq!(s.send_due().await.unwrap().len(), 1);
    *now.lock().unwrap() = at("2026-07-04T15:30:00Z");
    assert!(s.send_due().await.unwrap().is_empty(), "sends one time");
    assert_eq!(fake.sends(), 1);

    let file: ScheduledPrompt =
        serde_json::from_slice(&std::fs::read(dir.join(format!("{id}.json"))).unwrap()).unwrap();
    assert_eq!(file.next_send, None);
    assert_eq!(file.recent_sends.len(), 1);

    a.ok("scheduled_pause", json!({"id": id})).await;
    let resumed = a.ok("scheduled_resume", json!({"id": id})).await;
    assert!(resumed["scheduled_prompt"].get("next_send").is_none());
    let renamed = a
        .ok("scheduled_edit", json!({"id": id, "name": "night review"}))
        .await;
    assert!(renamed["scheduled_prompt"].get("next_send").is_none());

    let past = a
        .call(
            "scheduled_edit",
            json!({"id": id, "at": "2026-07-01T09:00:00Z"}),
        )
        .await
        .unwrap_err();
    assert_eq!(past.code, BAD_REQUEST, "{past}");
    let again = a
        .ok(
            "scheduled_edit",
            json!({"id": id, "at": "2026-07-05T09:00:00Z"}),
        )
        .await;
    assert_eq!(
        again["scheduled_prompt"]["next_send"],
        "2026-07-05T09:00:00Z"
    );

    // A copy of a once that has sent is kept, paused, with its time.
    *now.lock().unwrap() = at("2026-07-06T00:00:00Z");
    let copy = a.ok("scheduled_copy", json!({"id": id})).await;
    assert_eq!(copy["scheduled_prompt"]["paused"], true);
    assert_eq!(
        copy["scheduled_prompt"]["schedule"]["at"],
        "2026-07-05T09:00:00Z"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

/// A local time the clock skips or shows twice is not one instant, so a
/// once named by it is refused; with its offset it is taken.
#[tokio::test]
async fn a_once_at_a_clock_change_needs_its_offset() {
    let a = api("once-dst", &["ops"]);
    let create = |at: &str| {
        json!({"name": "n", "prompt": "p", "sessions": ["alice/ops"], "at": at,
            "timezone": "Europe/Helsinki"})
    };
    for (skipped_or_twice, why) in [
        ("2027-03-28T03:30", "skipped"),
        ("2026-10-25T03:30", "twice"),
    ] {
        let refused = a
            .call("scheduled_create", create(skipped_or_twice))
            .await
            .unwrap_err();
        assert_eq!(refused.code, BAD_REQUEST, "{why}: {refused}");
    }
    let later = a
        .ok("scheduled_create", create("2026-10-25T03:30+02:00"))
        .await;
    assert_eq!(
        later["scheduled_prompt"]["next_send"],
        "2026-10-25T01:30:00Z"
    );
    let _ = std::fs::remove_dir_all(&a.dir);
}

/// A daily 09:00 Helsinki prompt, due Tuesday 2026-12-01, whose Tuesday
/// send was moved to Thursday afternoon and whose Wednesday send is
/// skipped.
/// A cron prompt in UTC with `changes` as its file would hold them,
/// next due at `next` as the node that wrote it left it.
fn changed(id: &str, cron: &str, next: &str, changes: serde_json::Value) -> ScheduledPrompt {
    let mut prompt = persisted(id, 0, Some(next));
    prompt.schedule = Schedule {
        kind: "cron".into(),
        expression: cron.into(),
        timezone: "UTC".into(),
        ..Schedule::default()
    };
    prompt.changed_sends = serde_json::from_value(changes).unwrap();
    prompt
}

/// Sets the clock and fires what is due: how many went out.
async fn at_time(s: &Scheduled, now: &Mutex<Timestamp>, when: &str) -> usize {
    *now.lock().unwrap() = at(when);
    s.send_due().await.unwrap().len()
}

fn next_wake(s: &Scheduled, id: &str) -> Option<Timestamp> {
    s.due.lock().unwrap().get(id).copied()
}

/// The restart oracle (plan-v2 O7): Monday's send moved to Thursday, a
/// Tuesday send as usual, a manual one on Wednesday, the node restarted
/// before Thursday and again after. Monday sends nothing, Thursday sends
/// once, named as the Monday send it is, and the change goes only once
/// both its times have passed.
#[tokio::test]
async fn a_moved_send_goes_once_at_its_new_time_across_sends_and_restarts() {
    let dir = scratch("moved-later");
    let now = Arc::new(Mutex::new(at("2026-12-06T12:00:00Z")));
    let fake = Arc::new(Fake::default().allow(&["ops"]));
    let s = service(&dir, fake.clone(), now.clone());
    s.store
        .save(&changed(
            "tsk_m",
            "0 10 * * 1,2",
            "2026-12-07T10:00:00Z",
            json!([{"nominal": "2026-12-07T10:00:00Z", "change": {"move_to": "2026-12-10T15:00:00Z"}}]),
        ))
        .unwrap();
    s.prime().unwrap();
    assert!(s.get("tsk_m").unwrap().held.is_empty());
    assert_eq!(next_wake(&s, "tsk_m"), Some(at("2026-12-08T10:00:00Z")));

    assert_eq!(
        at_time(&s, &now, "2026-12-07T10:00:00Z").await,
        0,
        "Monday moved"
    );
    assert_eq!(
        at_time(&s, &now, "2026-12-08T10:00:00Z").await,
        1,
        "Tuesday"
    );
    let p = s.get("tsk_m").unwrap();
    assert_eq!(p.next_send, Some(at("2026-12-10T15:00:00Z")));
    assert_eq!(p.changed_sends.len(), 1, "still to go");
    let said = &p
        .audit
        .iter()
        .rfind(|a| a.action == "scheduled-send")
        .unwrap()
        .message;
    assert!(!said.contains("its "), "Tuesday's own send: {said}");

    *now.lock().unwrap() = at("2026-12-09T12:00:00Z");
    s.send_now("tsk_m", "op").await.unwrap();
    let p = s.get("tsk_m").unwrap();
    assert_eq!(
        p.next_send,
        Some(at("2026-12-10T15:00:00Z")),
        "a manual send takes nothing from the schedule"
    );
    assert_eq!(p.changed_sends.len(), 1);
    drop(s);

    let s = service(&dir, fake.clone(), now.clone());
    *now.lock().unwrap() = at("2026-12-09T13:00:00Z");
    s.prime().unwrap();
    assert_eq!(at_time(&s, &now, "2026-12-09T13:00:00Z").await, 0);
    assert_eq!(next_wake(&s, "tsk_m"), Some(at("2026-12-10T15:00:00Z")));
    assert_eq!(
        at_time(&s, &now, "2026-12-10T15:00:00Z").await,
        1,
        "Thursday"
    );
    let p = s.get("tsk_m").unwrap();
    let said = &p
        .audit
        .iter()
        .rfind(|a| a.action == "scheduled-send")
        .unwrap()
        .message;
    assert!(
        said.ends_with("; its 2026-12-07T10:00:00Z send, moved to 2026-12-10T15:00:00Z"),
        "named as the send it is: {said}"
    );
    assert!(p.changed_sends.is_empty(), "both its times have passed");
    assert_eq!(p.next_send, Some(at("2026-12-14T10:00:00Z")));
    drop(s);

    let s = service(&dir, fake.clone(), now.clone());
    *now.lock().unwrap() = at("2026-12-10T16:00:00Z");
    s.prime().unwrap();
    assert_eq!(at_time(&s, &now, "2026-12-10T16:00:00Z").await, 0);
    let sent = fake.sent.lock().unwrap().len();
    assert_eq!(sent, 3, "Tuesday, Wednesday by hand, Thursday once");
    std::fs::remove_dir_all(dir).unwrap();
}

/// A send moved earlier goes at its new time, and its own time stays
/// quiet through a restart, until it has passed.
#[tokio::test]
async fn a_send_moved_earlier_keeps_its_own_time_quiet_through_a_restart() {
    let dir = scratch("moved-earlier");
    let now = Arc::new(Mutex::new(at("2026-12-07T12:00:00Z")));
    let fake = Arc::new(Fake::default().allow(&["ops"]));
    let s = service(&dir, fake.clone(), now.clone());
    s.store
        .save(&changed(
            "tsk_e",
            "0 10 * * 2,4",
            "2026-12-08T10:00:00Z",
            json!([{"nominal": "2026-12-10T10:00:00Z", "change": {"move_to": "2026-12-08T15:00:00Z"}}]),
        ))
        .unwrap();
    s.prime().unwrap();
    assert_eq!(
        at_time(&s, &now, "2026-12-08T10:00:00Z").await,
        1,
        "Tuesday's own"
    );
    assert_eq!(
        at_time(&s, &now, "2026-12-08T15:00:00Z").await,
        1,
        "Thursday's, early"
    );
    let p = s.get("tsk_e").unwrap();
    assert_eq!(p.changed_sends.len(), 1, "it keeps Thursday quiet");
    assert_eq!(p.next_send, Some(at("2026-12-15T10:00:00Z")));
    drop(s);

    let s = service(&dir, fake.clone(), now.clone());
    *now.lock().unwrap() = at("2026-12-09T12:00:00Z");
    s.prime().unwrap();
    assert_eq!(
        at_time(&s, &now, "2026-12-10T10:00:00Z").await,
        0,
        "Thursday quiet"
    );
    assert_eq!(at_time(&s, &now, "2026-12-15T10:00:00Z").await, 1);
    assert!(s.get("tsk_e").unwrap().changed_sends.is_empty());
    assert_eq!(fake.sends(), 3);
    std::fs::remove_dir_all(dir).unwrap();
}

/// A node down for days sends the earliest send it missed once, passes
/// over the rest, says so, and goes on from now: a moved send it slept
/// through does not come back, a skip still to come stays.
#[tokio::test]
async fn a_node_back_after_days_sends_once_and_passes_over_the_rest() {
    let dir = scratch("missed");
    let now = Arc::new(Mutex::new(at("2026-12-11T12:00:00Z")));
    let fake = Arc::new(Fake::default().allow(&["ops"]));
    let s = service(&dir, fake.clone(), now.clone());
    s.store
        .save(&changed(
            "tsk_x",
            "0 10 * * *",
            "2026-12-07T10:00:00Z",
            json!([
                {"nominal": "2026-12-09T10:00:00Z", "change": {"move_to": "2026-12-09T15:00:00Z"}},
                {"nominal": "2026-12-12T10:00:00Z", "change": "skip"},
            ]),
        ))
        .unwrap();
    s.prime().unwrap();
    assert_eq!(at_time(&s, &now, "2026-12-11T12:00:00Z").await, 1, "once");
    assert_eq!(
        at_time(&s, &now, "2026-12-11T12:00:00Z").await,
        0,
        "no burst"
    );
    let p = s.get("tsk_x").unwrap();
    assert_eq!(
        p.next_send,
        Some(at("2026-12-13T10:00:00Z")),
        "Saturday skipped"
    );
    assert_eq!(
        serde_json::to_value(&p.changed_sends).unwrap(),
        json!([{"nominal": "2026-12-12T10:00:00Z", "change": "skip"}]),
        "the slept-through move let go, the skip to come kept"
    );
    let missed = p.audit.iter().find(|a| a.action == "missed").expect("said");
    assert!(
        missed
            .message
            .starts_with("4 sends came due while it waited"),
        "{}",
        missed.message
    );
    let unsent = p.unsent();
    assert_eq!((unsent.len(), unsent[0].due.len()), (1, 4));
    assert_eq!(unsent[0].due[0], at("2026-12-08T10:00:00Z"));
    assert_eq!(
        p.late(&p.recent_sends[0].id),
        Some(at("2026-12-07T10:00:00Z")),
        "Monday's, late"
    );
    assert_eq!(next_wake(&s, "tsk_x"), Some(at("2026-12-13T10:00:00Z")));
    std::fs::remove_dir_all(dir).unwrap();
}

/// A prompt every five minutes on a node down for a week: every send it
/// missed is counted, and those named fall in step with the one due.
#[tokio::test]
async fn an_intervals_missed_sends_are_counted_to_the_end_and_in_step() {
    let dir = scratch("missed-interval");
    let now = Arc::new(Mutex::new(at("2026-06-20T10:00:00Z")));
    let fake = Arc::new(Fake::default().allow(&["ops"]));
    let s = service(&dir, fake, now.clone());
    s.store
        .save(&persisted("tsk_i", 5, Some("2026-06-20T10:00:00Z")))
        .unwrap();
    s.prime().unwrap();
    assert_eq!(at_time(&s, &now, "2026-06-27T10:00:00Z").await, 1);
    let unsent = s.get("tsk_i").unwrap().unsent().remove(0);
    assert_eq!(unsent.count, 7 * 288);
    assert_eq!(unsent.due[0], at("2026-06-20T10:05:00Z"));
    assert_eq!(unsent.due.last(), Some(&at("2026-06-27T10:00:00Z")));
    std::fs::remove_dir_all(dir).unwrap();
}

/// An edit or pause that moves a prompt past sends it never made (the
/// node was down, or the prompt held) says so in its audit; a pause's
/// own sends are not counted again on resume.
#[tokio::test]
async fn an_edit_or_pause_past_unsent_sends_says_they_were_missed() {
    let dir = scratch("missed-edit");
    let now = Arc::new(Mutex::new(at("2026-12-09T12:00:00Z")));
    let fake = Arc::new(Fake::default().allow(&["ops"]));
    let s = Arc::new(service(&dir, fake.clone(), now.clone()));
    s.store
        .save(&changed(
            "tsk_e",
            "0 10 * * *",
            "2026-12-08T10:00:00Z",
            json!([]),
        ))
        .unwrap();
    s.store
        .save(&changed(
            "tsk_f",
            "0 10 * * *",
            "2026-12-09T10:00:00Z",
            json!([]),
        ))
        .unwrap();
    let a = commands_on(s.clone(), fake.clone(), dir.clone());
    a.ok(
        "scheduled_edit",
        json!({"id": "tsk_e", "prompt": "other words"}),
    )
    .await;
    let p = s.get("tsk_e").unwrap();
    assert_eq!(p.next_send, Some(at("2026-12-10T10:00:00Z")));
    let missed = p.audit.iter().find(|a| a.action == "missed").expect("said");
    assert_eq!(
        missed.message,
        "2 sends came due and were not sent before the edit: \
         2026-12-08T10:00:00Z, 2026-12-09T10:00:00Z"
    );

    let p = s.pause("tsk_f", "op").unwrap();
    let missed = p.audit.iter().find(|a| a.action == "missed").expect("said");
    assert_eq!(
        missed.message,
        "1 send came due and was not sent before the pause: 2026-12-09T10:00:00Z"
    );
    *now.lock().unwrap() = at("2026-12-11T12:00:00Z");
    let p = s.resume("tsk_f", "op").await.unwrap();
    assert_eq!(p.audit.iter().filter(|a| a.action == "missed").count(), 1);
    assert_eq!(fake.sends(), 0);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Paused, a prompt keeps the changes still to come; resumed, it goes on
/// from now without sending what the pause passed over. Edits that leave
/// the schedule alone keep the changes; a new cadence is refused while
/// any are still to come.
#[tokio::test]
async fn pause_resume_and_edits_keep_changes_still_to_come() {
    let dir = scratch("changed-pause");
    let now = Arc::new(Mutex::new(at("2026-12-08T12:00:00Z")));
    let fake = Arc::new(Fake::default().allow(&["ops"]));
    let s = Arc::new(service(&dir, fake.clone(), now.clone()));
    s.store
        .save(&changed(
            "tsk_p",
            "0 10 * * *",
            "2026-12-09T10:00:00Z",
            json!([
                {"nominal": "2026-12-09T10:00:00Z", "change": "skip"},
                {"nominal": "2026-12-11T10:00:00Z", "change": {"move_to": "2026-12-11T15:00:00Z"}},
            ]),
        ))
        .unwrap();
    s.prime().unwrap();
    s.pause("tsk_p", "op").unwrap();
    assert_eq!(s.get("tsk_p").unwrap().changed_sends.len(), 2);
    *now.lock().unwrap() = at("2026-12-10T12:00:00Z");
    let p = s.resume("tsk_p", "op").await.unwrap();
    assert_eq!(p.next_send, Some(at("2026-12-11T15:00:00Z")), "on from now");
    assert_eq!(p.changed_sends.len(), 1, "the passed skip let go");
    assert_eq!(fake.sends(), 0, "the pause is not replayed");

    let a = commands_on(s.clone(), fake.clone(), dir.clone());
    a.ok(
        "scheduled_edit",
        json!({"id": "tsk_p", "reads": [READS], "prompt": "other words"}),
    )
    .await;
    assert_eq!(s.get("tsk_p").unwrap().changed_sends.len(), 1);
    let refused = a
        .call(
            "scheduled_edit",
            json!({"id": "tsk_p", "reads": [READS], "cron": "0 11 * * *", "timezone": "UTC"}),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, BAD_REQUEST, "{refused}");
    assert!(refused.message.contains("put them back"), "{refused}");
    assert_eq!(s.get("tsk_p").unwrap().schedule.expression, "0 10 * * *");
    assert_eq!(at_time(&s, &now, "2026-12-11T15:00:00Z").await, 1);
    std::fs::remove_dir_all(dir).unwrap();
}

/// A moved send cut short by a restart is held and never sent again on
/// its own: not at the next wake, not at the next send.
#[tokio::test]
async fn a_moved_send_cut_short_by_a_restart_is_held_not_sent_again() {
    let dir = scratch("moved-cut");
    let release = Arc::new(Notify::new());
    let (entered, mut began) = tokio::sync::mpsc::unbounded_channel();
    let fake = Arc::new(
        Fake {
            gate: Some((entered, release.clone())),
            ..Fake::default()
        }
        .allow(&["ops"]),
    );
    let now = Arc::new(Mutex::new(at("2026-12-08T15:00:00Z")));
    let first = Arc::new(service(&dir, fake.clone(), now.clone()));
    first
        .store
        .save(&changed(
            "tsk_c",
            "0 10 * * 1,2",
            "2026-12-08T15:00:00Z",
            json!([{"nominal": "2026-12-07T10:00:00Z", "change": {"move_to": "2026-12-08T15:00:00Z"}}]),
        ))
        .unwrap();
    first.prime().unwrap();
    let firing = tokio::spawn({
        let s = first.clone();
        async move { s.send_due().await }
    });
    began.recv().await.unwrap();
    firing.abort();
    let _ = firing.await;
    drop(first);

    let again = Arc::new(Fake::default().allow(&["ops"]));
    let s = service(&dir, again.clone(), now.clone());
    s.prime().unwrap();
    let held = s.get("tsk_c").unwrap().held;
    assert!(held.contains("unconfirmed"), "{held}");
    assert_eq!(at_time(&s, &now, "2026-12-08T15:00:01Z").await, 0);
    assert_eq!(at_time(&s, &now, "2026-12-14T10:00:00Z").await, 0);
    assert_eq!(again.sends(), 0, "never sent again");
    std::fs::remove_dir_all(dir).unwrap();
}

/// Changes that do not suit their schedule are not guessed at: the prompt
/// is held, sends nothing, and refuses every change but deletion; a copy
/// starts without them.
#[tokio::test]
async fn changes_that_do_not_read_hold_the_prompt() {
    let dir = scratch("changed-unread");
    let now = Arc::new(Mutex::new(at("2026-12-06T12:00:00Z")));
    let fake = Arc::new(Fake::default().allow(&["ops"]));
    let s = Arc::new(service(&dir, fake.clone(), now.clone()));
    s.store
        .save(&changed(
            "tsk_u",
            "0 10 * * *",
            "2026-12-07T10:00:00Z",
            json!([{"nominal": "2026-12-07T11:00:00Z", "change": "skip"}]),
        ))
        .unwrap();
    let file = dir.join("tsk_u.json");
    let seeded = std::fs::read(&file).unwrap();
    s.prime().unwrap();
    let held = s.get("tsk_u").unwrap().held;
    assert!(held.contains("do not read"), "{held}");
    let a = commands_on(s.clone(), fake.clone(), dir.clone());
    for (name, args) in [
        (
            "scheduled_edit",
            json!({"id": "tsk_u", "reads": [READS], "prompt": "other"}),
        ),
        ("scheduled_pause", json!({"id": "tsk_u", "reads": [READS]})),
        ("scheduled_resume", json!({"id": "tsk_u", "reads": [READS]})),
        ("scheduled_send", json!({"id": "tsk_u", "reads": [READS]})),
    ] {
        let refused = a.call(name, args).await.unwrap_err();
        assert_eq!(refused.code, CONFLICT, "{name}: {refused}");
    }
    for when in [
        "2026-12-07T10:00:00Z",
        "2026-12-07T11:00:00Z",
        "2026-12-08T10:00:00Z",
    ] {
        assert_eq!(at_time(&s, &now, when).await, 0, "{when}");
    }
    assert_eq!(fake.sends(), 0);
    assert_eq!(std::fs::read(&file).unwrap(), seeded, "its file as it was");
    let copy = a.ok("scheduled_copy", json!({"id": "tsk_u"})).await;
    assert!(copy["scheduled_prompt"].get("changed_sends").is_none());
    a.ok("scheduled_delete", json!({"id": "tsk_u"})).await;
    assert!(!file.exists());
    std::fs::remove_dir_all(dir).unwrap();
}

// O8: moving one send, gated per node, and callers that do not read
// changed sends.

const READS: &str = "changed_sends";

/// A daily 10:00 UTC prompt, next sending Wednesday, on a node whose
/// moves are `moves`, at Tuesday noon.
fn daily(name: &str, moves: bool) -> (Api, Arc<Scheduled>, Arc<Mutex<Timestamp>>) {
    let dir = scratch(name);
    let now = Arc::new(Mutex::new(at("2026-12-08T12:00:00Z")));
    let fake = Arc::new(Fake::default().allow(&["ops"]));
    let s = Arc::new(service(&dir, fake.clone(), now.clone()));
    s.store
        .save(&changed(
            "tsk_d",
            "0 10 * * *",
            "2026-12-09T10:00:00Z",
            json!([]),
        ))
        .unwrap();
    s.prime().unwrap();
    (commands_moving(s.clone(), fake, dir, moves), s, now)
}

/// The move of `nominal`'s send, as last seen at `effective`, to `to`.
fn move_of(id: &str, nominal: &str, effective: &str, updated_at: &str, to: &str) -> Value {
    json!({"id": id, "nominal": nominal, "effective": effective,
        "updated_at": updated_at, "to": to, "by": "user"})
}

const SEEN: &str = "2026-06-27T13:00:00Z";

/// Moves are off by default and a node that does not move refuses the
/// command itself, changing nothing; it says what it reads either way.
#[tokio::test]
async fn a_node_with_moves_off_says_so_and_refuses_a_move() {
    let (a, _, _) = daily("move-off", false);
    let caps = a.ok("scheduled_list_capabilities", json!({})).await;
    assert_eq!(caps["moves"], json!(false));
    assert_eq!(caps["reads"], json!([READS]));
    let before = std::fs::read(a.dir.join("tsk_d.json")).unwrap();
    let refused = a
        .call(
            "scheduled_move_send",
            move_of(
                "tsk_d",
                "2026-12-10T10:00:00Z",
                "2026-12-10T10:00:00Z",
                SEEN,
                "2026-12-10T15:00:00Z",
            ),
        )
        .await
        .unwrap_err();
    assert_eq!(
        refused.code,
        ahjo_scheduled_contract::MOVES_OFF,
        "{refused}"
    );
    assert_eq!(std::fs::read(a.dir.join("tsk_d.json")).unwrap(), before);
    assert_eq!(
        crate::commands::failure_status(&refused).map(|s| s.as_u16()),
        Some(403)
    );
    assert!(!crate::Section::default().moves, "off unless turned on");
    std::fs::remove_dir_all(&a.dir).unwrap();
}

/// A send moved before the next one pulls the next send back; a reader
/// that reads changed sends sees what the runner then sends, and a node
/// restarted with moves off still sends the committed move, once.
#[tokio::test]
async fn a_moved_send_goes_as_read_even_once_moves_are_off() {
    let (a, _, now) = daily("move-go", true);
    let caps = a.ok("scheduled_list_capabilities", json!({})).await;
    assert_eq!(caps["moves"], json!(true));
    // Thursday's send to Wednesday 08:00, before Wednesday's own.
    let moved = a
        .ok(
            "scheduled_move_send",
            move_of(
                "tsk_d",
                "2026-12-10T10:00:00Z",
                "2026-12-10T10:00:00Z",
                SEEN,
                "2026-12-09T08:00:00Z",
            ),
        )
        .await;
    let p = &moved["scheduled_prompt"];
    assert_eq!(p["next_send"], json!("2026-12-09T08:00:00Z"), "pulled back");
    assert_eq!(
        p["changed_sends"],
        json!([{"nominal": "2026-12-10T10:00:00Z", "change": {"move_to": "2026-12-09T08:00:00Z"}}])
    );
    let said = p["audit"].as_array().unwrap().last().unwrap();
    assert_eq!(said["action"], json!("moved"));
    assert_eq!(said["actor"], json!("user"));
    let shown = a
        .ok("scheduled_show", json!({"id": "tsk_d", "reads": [READS]}))
        .await;
    assert_eq!(
        shown["scheduled_prompt"]["next_send"],
        json!("2026-12-09T08:00:00Z")
    );
    let listed = a
        .ok("scheduled_list", json!({"full": true, "reads": [READS]}))
        .await;
    assert_eq!(
        listed["scheduled_prompts"][0]["changed_sends"],
        p["changed_sends"]
    );

    // Restarted, with moves off.
    let fake = Arc::new(Fake::default().allow(&["ops"]));
    let s = Arc::new(service(&a.dir, fake.clone(), now.clone()));
    s.prime().unwrap();
    let off = commands_moving(s.clone(), fake.clone(), a.dir.clone(), false);
    assert_eq!(next_wake(&s, "tsk_d"), Some(at("2026-12-09T08:00:00Z")));
    assert_eq!(at_time(&s, &now, "2026-12-09T08:00:00Z").await, 1, "moved");
    assert_eq!(
        at_time(&s, &now, "2026-12-09T10:00:00Z").await,
        1,
        "Wednesday's own"
    );
    assert_eq!(
        at_time(&s, &now, "2026-12-10T10:00:00Z").await,
        0,
        "Thursday went early"
    );
    assert_eq!(next_wake(&s, "tsk_d"), Some(at("2026-12-11T10:00:00Z")));
    assert_eq!(fake.sends(), 2);
    let refused = off
        .call(
            "scheduled_move_send",
            move_of(
                "tsk_d",
                "2026-12-12T10:00:00Z",
                "2026-12-12T10:00:00Z",
                SEEN,
                "2026-12-12T15:00:00Z",
            ),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, ahjo_scheduled_contract::MOVES_OFF);
    std::fs::remove_dir_all(&a.dir).unwrap();
}

/// A caller that does not say it reads changed sends (an app from before
/// them) is given a prompt that has some without them, held with words
/// to update and no next send claimed, so an older decoder reads it; a
/// prompt without them reads as before; changing or sending the first is
/// refused before anything is done.
#[tokio::test]
async fn a_caller_that_does_not_read_changed_sends_is_told_to_update_and_changes_nothing() {
    let (a, s, _) = daily("move-old-reader", true);
    s.store
        .save(&changed(
            "tsk_e",
            "0 9 * * *",
            "2026-12-09T09:00:00Z",
            json!([]),
        ))
        .unwrap();
    a.ok(
        "scheduled_move_send",
        move_of(
            "tsk_d",
            "2026-12-10T10:00:00Z",
            "2026-12-10T10:00:00Z",
            SEEN,
            "2026-12-10T15:00:00Z",
        ),
    )
    .await;
    let file = a.dir.join("tsk_d.json");
    let before = std::fs::read(&file).unwrap();

    let listed = a.ok("scheduled_list", json!({"full": true})).await;
    let prompts = listed["scheduled_prompts"].as_array().unwrap();
    let moved = prompts.iter().find(|p| p["id"] == "tsk_d").unwrap();
    assert!(moved.get("changed_sends").is_none(), "{moved}");
    assert_eq!(moved["next_send"], Value::Null);
    assert_eq!(moved["held"], json!(ahjo_scheduled_contract::UPDATE_AHJO));
    let plain = prompts.iter().find(|p| p["id"] == "tsk_e").unwrap();
    assert_eq!(plain["next_send"], json!("2026-12-09T09:00:00Z"));
    assert!(plain.get("held").is_none(), "not held: {plain}");
    let shown = a.ok("scheduled_show", json!({"id": "tsk_d"})).await;
    assert!(shown["scheduled_prompt"].get("changed_sends").is_none());

    for (name, args) in [
        ("scheduled_send", json!({"id": "tsk_d"})),
        ("scheduled_pause", json!({"id": "tsk_d"})),
        ("scheduled_resume", json!({"id": "tsk_d"})),
        (
            "scheduled_edit",
            json!({"id": "tsk_d", "prompt": "other words"}),
        ),
    ] {
        let refused = a.call(name, args).await.unwrap_err();
        assert_eq!(
            refused.code,
            ahjo_scheduled_contract::UPDATE_REQUIRED,
            "{name}"
        );
        assert!(refused.message.contains("update Ahjo"), "{name}: {refused}");
    }
    assert_eq!(a.fake.sends(), 0, "nothing sent");
    assert_eq!(std::fs::read(&file).unwrap(), before, "nothing changed");
    // The unaffected prompt changes as before.
    a.ok("scheduled_pause", json!({"id": "tsk_e"})).await;
    // A read the node does not know is refused, not ignored.
    let refused = a
        .call(
            "scheduled_show",
            json!({"id": "tsk_d", "reads": ["colours"]}),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, BAD_REQUEST);
    // Saying it reads them, it is given them and may change it.
    let shown = a
        .ok("scheduled_show", json!({"id": "tsk_d", "reads": [READS]}))
        .await;
    assert_eq!(
        shown["scheduled_prompt"]["changed_sends"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    a.ok("scheduled_pause", json!({"id": "tsk_d", "reads": [READS]}))
        .await;
    std::fs::remove_dir_all(&a.dir).unwrap();
}

/// A move made on a prompt that changed since it was read, on a send
/// that moved since, twice, while another change holds the prompt, onto
/// another send's time, past the most changes, into the past or on a
/// schedule v1 does not move, is refused and changes nothing.
#[tokio::test]
async fn stale_duplicate_concurrent_colliding_and_excessive_moves_are_refused() {
    let (a, s, _) = daily("move-refused", true);
    let file = a.dir.join("tsk_d.json");
    let refuse = |args: Value, code: &'static str| {
        let a = &a;
        let file = file.clone();
        async move {
            let before = std::fs::read(&file).unwrap();
            let refused = a
                .call("scheduled_move_send", args.clone())
                .await
                .unwrap_err();
            assert_eq!(refused.code, code, "{args}: {refused}");
            assert_eq!(std::fs::read(&file).unwrap(), before, "{args}");
            refused
        }
    };
    let thu = "2026-12-10T10:00:00Z";
    // Read before a change it did not see.
    let stale = refuse(
        move_of(
            "tsk_d",
            thu,
            thu,
            "2026-06-27T12:00:00Z",
            "2026-12-10T15:00:00Z",
        ),
        CONFLICT,
    )
    .await;
    assert!(stale.message.contains("read it again"), "{stale}");
    // Moved once; the same move again finds it changed.
    let first = a
        .ok(
            "scheduled_move_send",
            move_of("tsk_d", thu, thu, SEEN, "2026-12-10T15:00:00Z"),
        )
        .await;
    let seen = first["scheduled_prompt"]["updated_at"]
        .as_str()
        .unwrap()
        .to_string();
    refuse(
        move_of("tsk_d", thu, thu, SEEN, "2026-12-10T15:00:00Z"),
        CONFLICT,
    )
    .await;
    // Where the send stands is not where it was read.
    refuse(
        move_of("tsk_d", thu, thu, &seen, "2026-12-10T16:00:00Z"),
        CONFLICT,
    )
    .await;
    // Another change under way.
    {
        let _claim = s.claim("tsk_d").unwrap();
        refuse(
            move_of(
                "tsk_d",
                thu,
                "2026-12-10T15:00:00Z",
                &seen,
                "2026-12-10T16:00:00Z",
            ),
            CONFLICT,
        )
        .await;
    }
    // Onto Friday's own send, or onto where Thursday's now goes.
    let fri = "2026-12-11T10:00:00Z";
    refuse(
        move_of("tsk_d", thu, "2026-12-10T15:00:00Z", &seen, fri),
        BAD_REQUEST,
    )
    .await;
    refuse(
        move_of("tsk_d", fri, fri, &seen, "2026-12-10T15:00:00Z"),
        BAD_REQUEST,
    )
    .await;
    // Into the past, or a send whose time has gone.
    refuse(
        move_of("tsk_d", fri, fri, &seen, "2026-12-08T11:00:00Z"),
        BAD_REQUEST,
    )
    .await;
    refuse(
        move_of(
            "tsk_d",
            "2026-12-08T10:00:00Z",
            "2026-12-08T10:00:00Z",
            &seen,
            "2026-12-08T15:00:00Z",
        ),
        BAD_REQUEST,
    )
    .await;
    // Further than FARTHEST_MOVE from its own time.
    refuse(
        move_of("tsk_d", fri, fri, &seen, "2026-12-19T10:00:00Z"),
        BAD_REQUEST,
    )
    .await;
    // At most MOST_CHANGES at once.
    let mut seen = seen;
    let mut day = at("2026-12-11T10:00:00Z");
    for _ in 1..schedule::MOST_CHANGES {
        let (nominal, to) = (
            day.to_string(),
            (day + jiff::SignedDuration::from_hours(1)).to_string(),
        );
        let moved = a
            .ok(
                "scheduled_move_send",
                move_of("tsk_d", &nominal, &nominal, &seen, &to),
            )
            .await;
        seen = moved["scheduled_prompt"]["updated_at"]
            .as_str()
            .unwrap()
            .to_string();
        day += jiff::SignedDuration::from_hours(24);
    }
    let (nominal, to) = (
        day.to_string(),
        (day + jiff::SignedDuration::from_hours(1)).to_string(),
    );
    refuse(
        move_of("tsk_d", &nominal, &nominal, &seen, &to),
        BAD_REQUEST,
    )
    .await;
    assert_eq!(
        s.get("tsk_d").unwrap().changed_sends.len(),
        schedule::MOST_CHANGES
    );

    // Schedules v1 does not move: an interval, a raw cron, the node's own
    // zone, and a paused prompt.
    let interval = persisted("tsk_i", 60, Some("2026-12-08T13:00:00Z"));
    let raw = changed("tsk_r", "*/5 * * * *", "2026-12-08T12:05:00Z", json!([]));
    let mut local = changed("tsk_l", "0 10 * * *", "2026-12-09T10:00:00Z", json!([]));
    local.schedule.timezone = "Local".into();
    let mut paused = changed("tsk_p", "0 10 * * *", "2026-12-09T10:00:00Z", json!([]));
    paused.paused = true;
    for p in [interval, raw, local, paused] {
        let id = p.id.clone();
        s.store.save(&p).unwrap();
        let wed = "2026-12-09T10:00:00Z";
        let refused = a
            .call(
                "scheduled_move_send",
                move_of(&id, wed, wed, SEEN, "2026-12-09T15:00:00Z"),
            )
            .await
            .unwrap_err();
        assert_eq!(refused.code, BAD_REQUEST, "{id}: {refused}");
    }
    std::fs::remove_dir_all(&a.dir).unwrap();
}

/// A send put back at its own time goes there once, whether it had been
/// moved earlier or later; the cursor does not keep the moved time.
#[tokio::test]
async fn a_send_put_back_goes_once_at_its_own_time_either_way() {
    let (a, s, now) = daily("move-back", true);
    let wed = "2026-12-09T10:00:00Z";
    let put = |nominal: &'static str, from: &'static str, to: &'static str| {
        let a = &a;
        let s = s.clone();
        async move {
            let seen = s.get("tsk_d").unwrap().updated_at.to_string();
            a.ok(
                "scheduled_move_send",
                move_of("tsk_d", nominal, from, &seen, to),
            )
            .await["scheduled_prompt"]
                .clone()
        }
    };
    // Later, then back.
    let moved = put(wed, wed, "2026-12-09T12:00:00Z").await;
    assert_eq!(moved["next_send"], json!("2026-12-09T12:00:00Z"));
    let back = put(wed, "2026-12-09T12:00:00Z", wed).await;
    assert_eq!(back["next_send"], json!(wed));
    assert!(back.get("changed_sends").is_none(), "{back}");
    assert_eq!(at_time(&s, &now, wed).await, 1);
    assert_eq!(at_time(&s, &now, "2026-12-09T12:00:00Z").await, 0);
    // Earlier, then back.
    let thu = "2026-12-10T10:00:00Z";
    let moved = put(thu, thu, "2026-12-10T08:00:00Z").await;
    assert_eq!(moved["next_send"], json!("2026-12-10T08:00:00Z"));
    let back = put(thu, "2026-12-10T08:00:00Z", thu).await;
    assert_eq!(back["next_send"], json!(thu));
    assert_eq!(at_time(&s, &now, "2026-12-10T08:00:00Z").await, 0);
    assert_eq!(at_time(&s, &now, thu).await, 1);
    assert_eq!(a.fake.sends(), 2, "each once, at its own time");
    std::fs::remove_dir_all(&a.dir).unwrap();
}

/// With moves turned off, a moved send can still be put back (the undo
/// stays), and nothing else is moved.
#[tokio::test]
async fn with_moves_off_a_send_can_still_be_put_back() {
    let (on, s, _) = daily("move-back-off", true);
    let thu = "2026-12-10T10:00:00Z";
    let moved = on
        .ok(
            "scheduled_move_send",
            move_of("tsk_d", thu, thu, SEEN, "2026-12-10T12:00:00Z"),
        )
        .await;
    let seen = moved["scheduled_prompt"]["updated_at"]
        .as_str()
        .unwrap()
        .to_string();
    let off = commands_moving(s.clone(), on.fake.clone(), on.dir.clone(), false);
    let fri = "2026-12-11T10:00:00Z";
    let refused = off
        .call(
            "scheduled_move_send",
            move_of("tsk_d", fri, fri, &seen, "2026-12-11T12:00:00Z"),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, ahjo_scheduled_contract::MOVES_OFF);
    off.ok(
        "scheduled_move_send",
        move_of("tsk_d", thu, "2026-12-10T12:00:00Z", &seen, thu),
    )
    .await;
    let p = s.get("tsk_d").unwrap();
    assert!(p.changed_sends.is_empty());
    assert_eq!(p.next_send, Some(at("2026-12-09T10:00:00Z")));
    std::fs::remove_dir_all(&on.dir).unwrap();
}

/// A prompt held for another reason keeps saying it to a caller that
/// does not read changed sends, beside the words to update.
#[tokio::test]
async fn an_older_reader_is_told_every_reason_a_prompt_is_held() {
    let mut p = changed(
        "tsk_h",
        "0 10 * * *",
        "2026-12-09T10:00:00Z",
        json!([{"nominal": "2026-12-10T10:00:00Z", "change": {"move_to": "2026-12-10T12:00:00Z"}}]),
    );
    p.held = "unconfirmed: a send began".into();
    reading(false, async { for_reader(&mut p) }).await;
    assert_eq!(
        p.held,
        format!(
            "unconfirmed: a send began; {}",
            ahjo_scheduled_contract::UPDATE_AHJO
        )
    );
}

/// An edit that names the updated_at it saw is refused once the prompt
/// has changed since, changing nothing; one that saw it as it is applies,
/// and what it does not name stays as it is.
#[tokio::test]
async fn an_edit_that_saw_an_older_prompt_is_refused() {
    let (a, s, _) = daily("edit-seen", true);
    let before = std::fs::read(a.dir.join("tsk_d.json")).unwrap();
    let refused = a
        .call(
            "scheduled_edit",
            json!({ "id": "tsk_d", "cron": "0 11 * * *", "updated_at": "2026-01-01T00:00:00Z",
                "reads": [READS] }),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, ahjo_scheduled_contract::CONFLICT);
    assert!(
        refused.message.contains("read it again"),
        "{}",
        refused.message
    );
    assert_eq!(std::fs::read(a.dir.join("tsk_d.json")).unwrap(), before);
    let seen = s.get("tsk_d").unwrap();
    let edited = a
        .ok(
            "scheduled_edit",
            json!({ "id": "tsk_d", "cron": "0 11 * * *", "updated_at": seen.updated_at,
                "reads": [READS] }),
        )
        .await;
    let p = &edited["scheduled_prompt"];
    assert_eq!(p["schedule"]["expression"], json!("0 11 * * *"));
    assert_eq!(p["prompt"], json!(seen.prompt));
    assert_eq!(p["name"], json!(seen.name));
    std::fs::remove_dir_all(&a.dir).unwrap();
}
