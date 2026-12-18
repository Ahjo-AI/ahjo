//! What the Relays panel shows beside any page, apart from how it is drawn:
//! which of its three views stands (every relay and the runs going now, one
//! relay and its runs, one run), the way Back goes, the order of the runs
//! going now, and a run's steps as one line each in the order the run meets
//! them.

use super::Feed;
use super::run_state::{self, CardState};
use super::words;
use ahjo_relays_contract::flow::{self, FlowStepKind, Target};
use ahjo_relays_contract::{Relay, RunProjection as Run};
use std::collections::{BTreeMap, VecDeque};

/// One of the panel's views.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum View {
    /// The runs going now, then every relay.
    List,
    /// One relay: Start and its runs, newest first.
    Relay { node: String, slug: String },
    /// One run: its steps, what came out, Open on Relays.
    Run { node: String, run: String },
}

/// The views the user came through, the one showing last. Back goes to the
/// one before, so a run opened from the list goes back to the list and one
/// opened from its relay goes back to the relay. Putting the panel away
/// keeps it, so reopening shows what was showing.
#[derive(Clone, Debug, Default)]
pub struct Trail {
    views: Vec<View>,
}

impl Trail {
    /// The view showing.
    pub fn now(&self) -> &View {
        self.views.last().unwrap_or(&View::List)
    }

    /// `view` shows next, Back leading to the one showing now. Opening the
    /// view that shows changes nothing; the list starts the trail over.
    pub fn open(&mut self, view: View) {
        if *self.now() == view {
            return;
        }
        if view == View::List {
            self.views.clear();
        } else {
            self.views.push(view);
        }
    }

    pub fn can_go_back(&self) -> bool {
        !self.views.is_empty()
    }

    pub fn back(&mut self) {
        self.views.pop();
    }

    /// Whether one of the views is run `run` on `node`.
    pub fn holds_run(&self, node: &str, run: &str) -> bool {
        self.views
            .iter()
            .any(|v| matches!(v, View::Run { node: n, run: r } if n == node && r == run))
    }

    /// Takes out every view of a run or relay that is gone, so Back never
    /// leads to nothing.
    pub fn keep(&mut self, exists: impl Fn(&View) -> bool) {
        self.views.retain(|v| exists(v));
        self.views.dedup();
    }
}

/// A run on its node.
pub type RunKey = (String, String);

/// How many runs' relays stay read beyond those the panel may draw now.
const FROZEN_KEPT: usize = 32;

/// Each run's relay as the run froze it, or why it could not be read, for
/// the runs the panel showed last.
#[derive(Default)]
pub struct Frozen {
    read: BTreeMap<RunKey, Result<Relay, String>>,
    /// The same runs, the one looked at longest ago first.
    recent: VecDeque<RunKey>,
}

impl Frozen {
    pub fn get(&self, key: &RunKey) -> Option<&Result<Relay, String>> {
        self.read.get(key)
    }

    /// Whether `key` was read, or failed to be; it is then the one looked at
    /// last.
    pub fn touch(&mut self, key: &RunKey) -> bool {
        if !self.read.contains_key(key) {
            return false;
        }
        if self.recent.back() != Some(key) {
            self.recent.retain(|k| k != key);
            self.recent.push_back(key.clone());
        }
        true
    }

    /// Keeps what reading `key` gave, and lets go of the ones looked at
    /// longest ago past [`FROZEN_KEPT`], but none that is `needed`: one let
    /// go while it is drawn would be read again at every draw.
    pub fn insert(
        &mut self,
        key: RunKey,
        read: Result<Relay, String>,
        needed: impl Fn(&RunKey) -> bool,
    ) {
        self.read.insert(key.clone(), read);
        self.touch(&key);
        let mut over = self.recent.len().saturating_sub(FROZEN_KEPT);
        let read = &mut self.read;
        self.recent.retain(|k| {
            let go = over > 0 && *k != key && !needed(k);
            if go {
                over -= 1;
                read.remove(k);
            }
            !go
        });
    }

    pub fn forget(&mut self, key: &RunKey) {
        self.read.remove(key);
        self.recent.retain(|k| k != key);
    }

    /// Forgets the failed reads, of `node` alone if named, so they are asked
    /// again.
    pub fn forget_failed(&mut self, node: Option<&str>) {
        self.read
            .retain(|(n, _), read| read.is_ok() || node.is_some_and(|node| node != n));
        let read = &self.read;
        self.recent.retain(|k| read.contains_key(k));
    }

    /// The relay whose names `run`'s card uses: the one the run froze, else
    /// one another run of that relay froze, the same version if it is here.
    pub fn names(&self, node: &str, run: &Run) -> Option<&Relay> {
        let own = self.read.get(&(node.to_owned(), run.run_id.clone()));
        own.and_then(|read| read.as_ref().ok()).or_else(|| {
            self.read
                .iter()
                .filter(|((n, _), _)| n == node)
                .filter_map(|(_, read)| read.as_ref().ok())
                .filter(|relay| relay.slug == run.relay_slug)
                .max_by_key(|relay| (relay.rev == run.relay_rev, relay.rev))
        })
    }
}

/// A run that is not over, and on which node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Live {
    pub node: String,
    pub run: String,
}

/// The runs going now on every node: those that need the user first
/// (blocked), then the rest, each group newest first.
pub fn live<'a>(nodes: impl IntoIterator<Item = (&'a String, &'a Feed)>) -> Vec<Live> {
    let mut runs: Vec<(&String, &Run)> = nodes
        .into_iter()
        .flat_map(|(node, feed)| feed.runs.values().map(move |run| (node, run)))
        .filter(|(_, run)| !run.r#final)
        .collect();
    runs.sort_by(|(_, a), (_, b)| {
        words::needs_you(b)
            .cmp(&words::needs_you(a))
            .then_with(|| b.started_at.cmp(&a.started_at))
            .then_with(|| a.run_id.cmp(&b.run_id))
    });
    runs.into_iter()
        .map(|(node, run)| Live {
            node: node.clone(),
            run: run.run_id.clone(),
        })
        .collect()
}

/// A relay's runs on its node, newest first.
pub fn runs_of<'a>(feed: &'a Feed, slug: &str) -> Vec<&'a Run> {
    let mut runs: Vec<&Run> = feed
        .runs
        .values()
        .filter(|r| r.relay_slug == slug)
        .collect();
    runs.sort_by(|a, b| {
        b.started_at
            .cmp(&a.started_at)
            .then_with(|| b.run_id.cmp(&a.run_id))
    });
    runs
}

/// Each run's number within its relay on its node, counted from its first
/// run, as the Relays page numbers them.
pub fn numbers(feed: &Feed) -> BTreeMap<String, usize> {
    let mut by_relay: BTreeMap<&str, Vec<&Run>> = BTreeMap::new();
    for run in feed.runs.values() {
        by_relay.entry(&run.relay_slug).or_default().push(run);
    }
    let mut numbers = BTreeMap::new();
    for runs in by_relay.values_mut() {
        runs.sort_by(|a, b| {
            a.started_at
                .cmp(&b.started_at)
                .then_with(|| a.run_id.cmp(&b.run_id))
        });
        for (i, run) in runs.iter().enumerate() {
            numbers.insert(run.run_id.clone(), i + 1);
        }
    }
    numbers
}

/// A step or gate as one line of a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepLine {
    pub id: String,
    pub title: String,
    pub gate: bool,
    /// None: the run has not reached it.
    pub state: Option<CardState>,
    /// How many attempts it has had; 0 before its first.
    pub attempts: i64,
    /// The earlier step a gate sends the work back to when it fails it.
    pub back_to: Option<String>,
    /// A gate whose latest verdict sent the work back: on which attempt,
    /// and why.
    pub sent_back: Option<(i64, String)>,
    /// A running step's latest seat, to peek at: its node and session.
    pub session: Option<(String, String)>,
}

/// The run's steps and gates in the order the run meets them, from the
/// relay as the run froze it, each in its state from the run's events.
/// Judges stand under their gate, so they are not lines of their own.
pub fn step_lines(relay: &Relay, run: &Run) -> Vec<StepLine> {
    let flow = flow::build(relay);
    let section = flow
        .sections
        .iter()
        .find(|s| s.input.as_deref() == Some(run.input_card_id.as_str()))
        .or_else(|| flow.sections.first());
    let Some(section) = section else {
        return Vec::new();
    };
    let projected = run_state::project(&run.events);
    section
        .steps
        .iter()
        .flat_map(|step| {
            std::iter::once(&step.id)
                .chain(step.parallel.iter().skip(1))
                .map(move |id| (id, step))
        })
        .map(|(id, step)| {
            let (gate, back_to) = match &step.kind {
                FlowStepKind::Gate { fail, .. } => (
                    true,
                    fail.iter().find_map(|t| match t {
                        Target::Step {
                            title, back: true, ..
                        } => Some(title.clone()),
                        _ => None,
                    }),
                ),
                FlowStepKind::Step { .. } => (false, None),
            };
            let state = projected.states.get(id.as_str()).copied();
            let mine = || run.events.iter().rev().filter(|e| &e.card_id == id);
            let sent_back = mine()
                .find(|e| e.kind == "gate_verdict")
                .filter(|e| e.verdict == "fail")
                .map(|e| (e.attempt, e.detail.clone()));
            let session = (state == Some(CardState::Running))
                .then(|| mine().find(|e| e.kind == "seat_created"))
                .flatten()
                .filter(|e| !e.session_name.is_empty())
                .map(|e| (e.seat_node.clone(), e.session_name.clone()));
            StepLine {
                id: id.clone(),
                title: relay.card_name(id).to_owned(),
                gate,
                state,
                attempts: projected.attempts.get(id.as_str()).copied().unwrap_or(0),
                back_to,
                sent_back,
                session,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(id: &str, slug: &str, status: &str, fin: bool, started: &str) -> Run {
        serde_json::from_value(serde_json::json!({
            "run_id": id, "status": status, "final": fin, "resume_allowed": false,
            "epoch": 1, "relay_slug": slug, "relay_id": "m", "relay_rev": 1,
            "input_card_id": "i", "issue": "", "cwd": "", "repository": "", "base": "",
            "context_paths": [], "inputs": [], "outputs": [], "event_count": 1,
            "started_by": "", "started_at": started, "updated_at": started,
            "waiting_gates": [], "events": []
        }))
        .unwrap()
    }

    fn feed(runs: Vec<Run>) -> Feed {
        let mut feed = Feed::default();
        for r in runs {
            feed.runs.insert(r.run_id.clone(), r);
        }
        feed
    }

    #[test]
    fn the_relays_read_stay_few_but_never_lose_one_in_view() {
        let key = |n: usize| ("n".to_owned(), format!("r{n}"));
        let mut frozen = Frozen::default();
        for n in 0..FROZEN_KEPT * 3 {
            frozen.insert(key(n), Ok(Relay::default()), |k| *k == key(0));
        }
        assert!(frozen.get(&key(0)).is_some(), "one in view stays");
        assert!(frozen.get(&key(1)).is_none(), "the oldest goes");
        assert_eq!(frozen.read.len(), FROZEN_KEPT);
        assert_eq!(frozen.recent.len(), FROZEN_KEPT);
        // Looked at again, one outlives those read after it.
        let old = key(FROZEN_KEPT * 2 + 1);
        assert!(frozen.touch(&old));
        for n in 200..200 + FROZEN_KEPT - 1 {
            frozen.insert(key(n), Ok(Relay::default()), |_| false);
        }
        assert!(frozen.get(&old).is_some());
        // With more in view than are kept, every one stays.
        for n in 300..300 + FROZEN_KEPT * 2 {
            frozen.insert(key(n), Ok(Relay::default()), |_| true);
        }
        assert!((300..300 + FROZEN_KEPT * 2).all(|n| frozen.get(&key(n)).is_some()));
    }

    #[test]
    fn a_failed_read_stands_until_it_is_forgotten() {
        let (here, there) = (("a".into(), "r".into()), ("b".into(), "r".into()));
        let mut frozen = Frozen::default();
        frozen.insert(here, Err("refused".into()), |_| false);
        frozen.insert(there, Err("refused".into()), |_| false);
        let (here, there) = (("a".into(), "r".into()), ("b".into(), "r".into()));
        assert!(frozen.touch(&here), "drawing again does not ask again");
        frozen.forget_failed(Some("a"));
        assert!(!frozen.touch(&here));
        assert!(frozen.touch(&there), "another node's stands");
        frozen.forget_failed(None);
        assert!(!frozen.touch(&there));
    }

    #[test]
    fn a_card_takes_its_names_from_its_own_version_first() {
        let relay = |rev| Relay {
            slug: "a".into(),
            rev,
            ..Default::default()
        };
        let mut frozen = Frozen::default();
        for rev in 1..=3 {
            frozen.insert(("n".into(), format!("r{rev}")), Ok(relay(rev)), |_| true);
        }
        let mut other = run("other", "a", "running", false, "");
        other.relay_rev = 2;
        assert_eq!(frozen.names("n", &other).unwrap().rev, 2);
        other.relay_rev = 9;
        assert_eq!(frozen.names("n", &other).unwrap().rev, 3);
        assert!(frozen.names("elsewhere", &other).is_none());
    }

    #[test]
    fn back_goes_where_the_user_came_from() {
        let mut trail = Trail::default();
        assert_eq!(trail.now(), &View::List);
        assert!(!trail.can_go_back());
        let run = View::Run {
            node: "n".into(),
            run: "r4".into(),
        };
        // A run opened from the list goes back to the list, not its relay.
        trail.open(run.clone());
        trail.back();
        assert_eq!(trail.now(), &View::List);
        // One opened from its relay goes back to the relay.
        let relay = View::Relay {
            node: "n".into(),
            slug: "verified-change".into(),
        };
        trail.open(relay.clone());
        trail.open(run.clone());
        trail.open(run.clone());
        assert_eq!(trail.now(), &run);
        trail.back();
        assert_eq!(trail.now(), &relay);
        // The list starts over.
        trail.open(View::List);
        assert!(!trail.can_go_back());
    }

    #[test]
    fn a_gone_run_leaves_the_trail() {
        let mut trail = Trail::default();
        let relay = View::Relay {
            node: "n".into(),
            slug: "s".into(),
        };
        trail.open(relay.clone());
        trail.open(View::Run {
            node: "n".into(),
            run: "gone".into(),
        });
        trail.keep(|v| !matches!(v, View::Run { run, .. } if run == "gone"));
        assert_eq!(trail.now(), &relay);
    }

    #[test]
    fn runs_needing_the_user_come_first_then_newest() {
        let mut nodes = BTreeMap::new();
        nodes.insert(
            "n".to_string(),
            feed(vec![
                run("old", "a", "running", false, "2026-12-16T10:00:00Z"),
                run("new", "a", "running", false, "2026-12-16T12:00:00Z"),
                run("stuck", "b", "blocked", false, "2026-12-16T09:00:00Z"),
                run("done", "b", "succeeded", true, "2026-12-16T13:00:00Z"),
            ]),
        );
        let order: Vec<String> = live(&nodes).into_iter().map(|l| l.run).collect();
        assert_eq!(order, ["stuck", "new", "old"]);
    }

    #[test]
    fn runs_are_numbered_from_each_relays_first() {
        let f = feed(vec![
            run("r2", "a", "succeeded", true, "2026-12-02T00:00:00Z"),
            run("r1", "a", "succeeded", true, "2026-12-01T00:00:00Z"),
            run("x1", "b", "running", false, "2026-12-03T00:00:00Z"),
        ]);
        let n = numbers(&f);
        assert_eq!((n["r1"], n["r2"], n["x1"]), (1, 2, 1));
        let ids: Vec<&str> = runs_of(&f, "a").iter().map(|r| r.run_id.as_str()).collect();
        assert_eq!(ids, ["r2", "r1"]);
    }

    #[test]
    fn a_runs_steps_read_in_run_order_with_their_states() {
        let relay = crate::store::flow_tests::delivery();
        let mut r = run("r", "delivery", "running", false, "2026-12-16T10:00:00Z");
        r.input_card_id = relay.input_cards[0].id.clone();
        let lines = step_lines(&relay, &r);
        let ids: Vec<&str> = lines.iter().map(|l| l.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "fmn_plan",
                "fmn_beads",
                "gate_beads_review",
                "fmn_execution",
                "fmn_final_review"
            ]
        );
        assert!(lines[2].gate && !lines[0].gate);
        assert!(lines.iter().all(|l| l.state.is_none() && l.attempts == 0));
    }

    /// A gate that sent the work back says so, with why; a running step
    /// names its seat's session to peek at.
    #[test]
    fn a_gate_says_why_it_sent_back_and_a_running_step_its_session() {
        let relay = crate::store::flow_tests::delivery();
        let mut r = run("r", "delivery", "running", false, "2026-12-16T10:00:00Z");
        r.input_card_id = relay.input_cards[0].id.clone();
        r.events = serde_json::from_value(serde_json::json!([
            {"seq": 1, "type": "card_started", "card_id": "fmn_beads", "attempt": 1},
            {"seq": 2, "type": "card_output", "card_id": "fmn_beads", "attempt": 1, "status": "done"},
            {"seq": 3, "type": "card_started", "card_id": "gate_beads_review", "attempt": 1},
            {"seq": 4, "type": "gate_verdict", "card_id": "gate_beads_review", "attempt": 1,
             "verdict": "fail", "detail": "Two Beads lack acceptance."},
            {"seq": 5, "type": "card_started", "card_id": "fmn_beads", "attempt": 2},
            {"seq": 6, "type": "seat_created", "card_id": "fmn_beads", "attempt": 2,
             "seat_node": "n1", "session_name": "delivery-beads-2"}
        ]))
        .unwrap();
        let lines = step_lines(&relay, &r);
        let gate = lines.iter().find(|l| l.id == "gate_beads_review").unwrap();
        assert_eq!(
            gate.sent_back,
            Some((1, "Two Beads lack acceptance.".into()))
        );
        let beads = lines.iter().find(|l| l.id == "fmn_beads").unwrap();
        assert_eq!(beads.state, Some(CardState::Running));
        assert_eq!(
            beads.session,
            Some(("n1".into(), "delivery-beads-2".into()))
        );
        let plan = lines.iter().find(|l| l.id == "fmn_plan").unwrap();
        assert_eq!(plan.session, None);
    }
}
