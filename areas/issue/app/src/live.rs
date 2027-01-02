//! How each piece of work stands (the contract's one rule), over the
//! sessions and runs its node lists, which the page reads itself.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use ahjo_app_kit::hub::now_ms;
use ahjo_core::commands::ConfigShow;
use ahjo_core::{Error, NodeId};
use ahjo_issue_contract::standing::{Board as Rule, Live, OpenRun, Stand, Standing, Worker};
use ahjo_issue_contract::{ProjectView, Snapshot};
use ahjo_relays_contract::run_commands::{RunList, RunsListed};
use ahjo_terminals_contract::commands::{
    SessionHarness, SessionList, SessionState, SessionsListed,
};
use gpui::Context;
use jiff::Timestamp;

use crate::Issue;
use crate::store::issue::{Board, Row, Status};

/// How often sessions and runs are read again while the page shows. Only
/// what crosses the rule's 2 hours or starts and ends changes a standing.
const AGAIN: Duration = Duration::from_secs(30);

/// What one node last said is live on it.
#[derive(Clone, Default)]
pub(crate) struct NodeLive {
    pub live: Live,
    /// The sessions that run an agent, by name. In a shell, as an agent
    /// leaves one behind, words for it would run as a command.
    pub agents: HashSet<String>,
    /// A run's id by the name the rule gives it: what opens it.
    pub run_ids: HashMap<String, String>,
    /// The desk's address, where the node names one.
    pub desk: Option<String>,
    pub read_at: u64,
}

impl NodeLive {
    fn of(
        sessions: Result<SessionsListed, Error>,
        runs: Result<RunsListed, Error>,
        desk: Option<String>,
    ) -> NodeLive {
        let mut agents = HashSet::new();
        let sessions = sessions.ok().map(|listed| {
            let worker = |s: ahjo_terminals_contract::commands::SessionSummary| {
                if !matches!(s.harness, SessionHarness::None) {
                    agents.insert(s.name.clone());
                }
                Worker {
                    name: s.name,
                    issue: s.issue,
                    working: matches!(s.state, SessionState::Working),
                    last_output: s
                        .last_output
                        .and_then(|at| Timestamp::from_second(i64::try_from(at).ok()?).ok()),
                }
            };
            listed.whole().map(worker).collect()
        });
        let mut run_ids = HashMap::new();
        let runs = match runs {
            Ok(listed) => {
                let mut open = Vec::new();
                for run in listed.runs.into_iter().filter(|run| !run.r#final) {
                    let name = format!("{} {}", run.relay_slug, run.number);
                    run_ids.insert(name.clone(), run.run_id.clone());
                    open.push(OpenRun {
                        name,
                        status: if run.needs_you() {
                            run.status.clone()
                        } else {
                            "running".into()
                        },
                        issue: run.issue,
                    });
                }
                Some(open)
            }
            // A node without relays runs none.
            Err(error) if error.code == "area_off" => Some(Vec::new()),
            Err(_) => None,
        };
        NodeLive {
            live: Live { sessions, runs },
            agents,
            run_ids,
            desk,
            read_at: now_ms(),
        }
    }
}

/// Every row's standing, in the board's order, by what is live on its own
/// node: `nodes` names each project's.
pub(crate) fn stands(
    board: &Board,
    nodes: &[Option<String>],
    snapshots: &BTreeMap<String, std::sync::Arc<Snapshot>>,
    live: &BTreeMap<String, NodeLive>,
    now: Timestamp,
) -> Vec<Standing> {
    let unread = Live::default();
    let mut said: HashMap<(&str, &str), Standing> = HashMap::new();
    for (node, snapshot) in snapshots {
        let live = live.get(node).map_or(&unread, |l| &l.live);
        let rule = Rule::new(snapshot, live, now);
        for project in &snapshot.projects {
            if let ProjectView::Beads(store) = project {
                for item in store.items.iter().flatten() {
                    said.insert((node, &item.reference), rule.standing(item));
                }
            }
        }
    }
    board
        .rows
        .iter()
        .map(|r| {
            let node = nodes.get(r.project).and_then(|n| n.as_deref());
            node.and_then(|node| said.remove(&(node, r.reference.as_str())))
                .unwrap_or_else(|| of(r))
        })
        .collect()
}

/// What a row's own status says, for what the rule does not cover: GitHub's
/// items, and a Bead read alone with its family.
fn of(r: &Row) -> Standing {
    Standing {
        stand: match r.status {
            Status::Open => Stand::NotStarted,
            Status::InProgress => Stand::NotKnown,
            Status::Blocked => Stand::Waits,
            Status::Deferred => Stand::PutOff,
            Status::Closed => Stand::Done,
        },
        reason: None,
        why: String::new(),
    }
}

impl Issue {
    /// Works out every standing again: after a new board, or a new reading
    /// of what is live.
    pub(crate) fn restand(&mut self) {
        let now = Timestamp::from_millisecond(now_ms() as i64).unwrap_or(Timestamp::UNIX_EPOCH);
        let nodes: Vec<_> = (0..self.board.projects.len())
            .map(|project| self.node_for_project(project))
            .collect();
        let mut stands = stands(&self.board, &nodes, &self.snapshots, &self.live, now);
        if let Some((reference, standing)) = &self.answered
            && let Some(i) = self.board.find(reference)
        {
            stands[i] = standing.clone();
        }
        self.stands = Rc::new(stands);
    }

    /// Reads what is live on every node whose last reading is older than
    /// [`AGAIN`]; each answer puts the list in its new order.
    pub(crate) fn read_live(&mut self, cx: &mut Context<Self>) {
        let old = now_ms().saturating_sub(AGAIN.as_millis() as u64);
        for node in self.snapshots.keys().cloned().collect::<Vec<_>>() {
            if self.live.get(&node).is_some_and(|l| l.read_at > old)
                || !self.reading_live.insert(node.clone())
            {
                continue;
            }
            let id = NodeId(node.clone());
            let sessions = self.host.call(id.clone(), SessionList::default(), cx);
            let runs = RunList {
                from: Some(now_ms()),
                ..RunList::default()
            };
            let runs = self.host.call(id.clone(), runs, cx);
            let section = Some("node".to_string());
            let config = self.host.call(id, ConfigShow { section }, cx);
            cx.spawn(async move |this, cx| {
                let (sessions, runs, config) = (sessions.await, runs.await, config.await);
                let desk = config.ok().and_then(|shown| {
                    let desk = shown.sections.get("node")?.get("desk")?.as_str()?;
                    Some(desk.trim_end_matches('/').to_string())
                });
                let _ = this.update(cx, |w, cx| {
                    w.reading_live.remove(&node);
                    if w.snapshots.contains_key(&node) {
                        w.live.insert(node, NodeLive::of(sessions, runs, desk));
                        w.restand();
                        // A card beside another page shows one item, no list.
                        if w.dated.len() == w.board.rows.len() {
                            w.relist(cx);
                        }
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// Reads what is live now, and again every [`AGAIN`] until the page
    /// goes behind another.
    pub(crate) fn follow_live(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.following = None;
        if !shown {
            return;
        }
        self.read_live(cx);
        self.following = Some(cx.spawn(async move |this, cx| {
            loop {
                // A moment over, so the last reading counts as old.
                let wait = AGAIN + Duration::from_millis(200);
                cx.background_executor().timer(wait).await;
                if this.update(cx, |w, cx| w.read_live(cx)).is_err() {
                    return;
                }
            }
        }));
    }
}
