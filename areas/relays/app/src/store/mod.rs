//! Channel state and the selected relay, independent of the page's views.
pub mod attempts;
pub mod attempts_grid;
pub mod board_links;
pub mod canvas;
pub mod conversation;
pub mod evidence;
pub mod gate;
pub mod gate_art;
pub mod history;
pub mod navigator;
pub mod panel;
pub mod prices;
pub mod run_state;
pub mod seats;
pub mod staffing;
pub mod step_columns;
pub mod timeline;
pub mod undo;
pub mod validation;
pub mod words;

use ahjo_relays_contract::{
    Layout, RUNS_SNAPSHOT, Relay, RelayListing, RelaysRead, RunProjection, RunsRead, SNAPSHOT,
};
use std::collections::BTreeMap;

#[derive(Default)]
pub struct Feed {
    /// Each board's small graph by slug, with the shape it was routed from.
    /// Routed again only when that shape or the board's room changes, never while typing or
    /// following a run; the shape, not the revision, decides, since a file
    /// edited by hand can keep its revision.
    miniatures: BTreeMap<
        String,
        (
            ahjo_relays_contract::flow::BoardShape,
            std::rc::Rc<canvas::Board>,
        ),
    >,
    pub relays: Option<Vec<RelayListing>>,
    pub runs: BTreeMap<String, RunProjection>,
    /// The node has listed its runs, so one it neither sent nor named as
    /// unread is gone rather than not yet read.
    pub runs_read: bool,
    /// The runs the node has but cannot read, with why.
    unread: BTreeMap<String, String>,
    /// Why the last frame of each kind did not bring all it should.
    errors: BTreeMap<u8, String>,
    /// Why the node closed its relays as it started: it sends neither frame.
    closed: Option<String>,
}

pub(crate) enum Frame {
    Relays(RelaysRead),
    Runs(RunsRead),
}

impl Frame {
    /// What the node could not read, in words.
    fn unread(&self) -> Option<String> {
        match self {
            Self::Relays(RelaysRead::All(_)) | Self::Runs(RunsRead::All(_)) => None,
            Self::Relays(RelaysRead::Failed { error }) => {
                Some(format!("The node's relays could not be read: {error}"))
            }
            Self::Runs(RunsRead::Failed { error }) => {
                Some(format!("The node's runs could not be read: {error}"))
            }
            Self::Runs(RunsRead::Part { unread, .. }) => {
                let first = unread.first()?;
                let (id, why) = (&first.run_id, &first.why);
                Some(match unread.len() {
                    1 => format!("Run {id} could not be read: {why}"),
                    n => format!("{n} of the node's runs could not be read. Run {id}: {why}"),
                })
            }
        }
    }
}

impl Feed {
    /// Its relays or runs are still on their way: none came, and nothing
    /// failed.
    pub fn is_reading(&self) -> bool {
        if self.closed.is_some() {
            return false;
        }
        (self.relays.is_none() && !self.errors.contains_key(&SNAPSHOT))
            || (!self.runs_read && !self.errors.contains_key(&RUNS_SNAPSHOT))
    }

    /// Why run `id` is not shown as it is now, or at all: the node could not
    /// read it, or could not list its runs.
    pub fn run_unread(&self, id: &str) -> Option<String> {
        if let Some(why) = self.unread.get(id) {
            return Some(format!("This run could not be read: {why}"));
        }
        // Another run that cannot be read says nothing of this one.
        if !self.unread.is_empty() {
            return None;
        }
        (self.closed.as_ref())
            .or(self.errors.get(&RUNS_SNAPSHOT))
            .cloned()
    }

    /// The node has run `id`, whether or not it could be read.
    pub fn has_run(&self, id: &str) -> bool {
        self.runs.contains_key(id) || self.unread.contains_key(id)
    }

    pub fn errors(&self) -> impl Iterator<Item = &String> {
        self.closed.iter().chain(self.errors.values())
    }
}
#[derive(Default)]
pub struct Store {
    pub nodes: BTreeMap<String, Feed>,
    pub selected: Option<(String, String)>,
    pub relay: Option<Relay>,
    pub relay_etag: Option<String>,
    pub layout_etag: Option<String>,
    pub layout: Option<Layout>,
    /// The places are Arrange's own (or none): the board lays its cards out
    /// for the room it is shown in until a card is placed by hand.
    pub layout_arranged: bool,
    pub error: Option<String>,
    pub unread: Unread,
    /// The room a board opens in, which small graphs are laid out for as the
    /// board itself is.
    room: (f32, f32),
}

/// Why the open relay or its layout could not be read, until a read of it
/// succeeds.
#[derive(Default)]
pub struct Unread {
    pub relay: Option<String>,
    pub layout: Option<String>,
}

impl Unread {
    pub fn any(&self) -> bool {
        self.relay.is_some() || self.layout.is_some()
    }

    /// Each in words that name what was asked for.
    pub fn said(&self) -> impl Iterator<Item = String> {
        let said = |what: &str, why: &Option<String>| {
            why.as_ref()
                .map(|why| format!("{what} could not be read: {why}"))
        };
        [
            said("This relay", &self.relay),
            said("This relay's layout", &self.layout),
        ]
        .into_iter()
        .flatten()
    }
}
impl Store {
    /// A board placed by hand keeps its places; Arrange's own give way
    /// to rows laid out for the room.
    pub fn set_layout(&mut self, layout: Layout, etag: String) {
        self.layout_etag = Some(etag);
        self.layout_arranged = !layout.by_hand;
        self.layout = Some(layout);
    }
    /// Relay `slug` was renamed here, before its node lists it so.
    pub fn set_listed_title(&mut self, node: &str, slug: &str, title: &str, rev: i64) {
        let listed = (self.nodes.get_mut(node))
            .and_then(|feed| feed.relays.as_mut())
            .and_then(|relays| relays.iter_mut().find(|r| r.slug == slug));
        if let Some(relay) = listed {
            relay.title = title.to_owned();
            relay.rev = Some(rev);
        }
    }
    /// Boards open in this much room now: the small graphs follow.
    pub fn set_room(&mut self, room: (f32, f32)) {
        if self.room == room {
            return;
        }
        self.room = room;
        for feed in self.nodes.values_mut() {
            for (shape, board) in feed.miniatures.values_mut() {
                *board = std::rc::Rc::new(canvas::miniature(shape, room));
            }
        }
    }
    pub fn has_room(&self) -> bool {
        self.room != (0., 0.)
    }
    pub fn clear_layout(&mut self) {
        self.layout_etag = None;
        self.layout = None;
        self.layout_arranged = false;
    }
    /// Resolves a reveal on a named node, or across nodes in live-node order.
    pub fn find_reveal(
        &self,
        what: &str,
        id: &str,
        node: Option<&str>,
        live: &[String],
    ) -> Option<(String, String)> {
        let mut nodes = if let Some(node) = node {
            vec![node.to_owned()]
        } else {
            live.to_vec()
        };
        if node.is_none() {
            for n in self.nodes.keys() {
                if !nodes.contains(n) {
                    nodes.push(n.clone());
                }
            }
        }
        nodes.into_iter().find_map(|n| {
            let feed = self.nodes.get(&n)?;
            match what {
                "relay" => feed
                    .relays
                    .as_ref()?
                    .iter()
                    .any(|m| m.slug == id)
                    .then(|| (n, id.to_owned())),
                "run" => feed.runs.get(id).map(|r| (n, r.relay_slug.clone())),
                _ => None,
            }
        })
    }
    pub(crate) fn read_frame(&mut self, node: &str, kind: u8, body: &[u8]) -> Option<Frame> {
        let read = match kind {
            SNAPSHOT => RelaysRead::decode(body).map(Frame::Relays),
            RUNS_SNAPSHOT => RunsRead::decode(body).map(Frame::Runs),
            _ => return None,
        };
        let feed = self.nodes.entry(node.to_owned()).or_default();
        match read {
            Ok(frame) => {
                match frame.unread() {
                    Some(words) => feed.errors.insert(kind, words),
                    None => feed.errors.remove(&kind),
                };
                Some(frame)
            }
            Err(error) => {
                log::warn!("Relays frame {kind:#04x} from {node} did not read: {error}");
                feed.errors.insert(
                    kind,
                    format!(
                        "The node sent relays data this app cannot read: {error}. Update the app."
                    ),
                );
                None
            }
        }
    }

    /// The link to `node` is open, and its hello says why its relays are
    /// closed, or nothing when they are not.
    pub(crate) fn set_closed(&mut self, node: &str, why: Option<String>) {
        if why.is_none() && !self.nodes.contains_key(node) {
            return;
        }
        let feed = self.nodes.entry(node.to_owned()).or_default();
        feed.closed = why;
        if feed.closed.is_some() {
            feed.errors.clear();
        }
    }

    pub(crate) fn frame_errors(&self) -> impl Iterator<Item = &String> {
        self.nodes.values().flat_map(Feed::errors)
    }

    pub(crate) fn apply_frame(&mut self, node: &str, frame: Frame) {
        let room = self.room;
        let feed = self.nodes.entry(node.to_owned()).or_default();
        match frame {
            // What it sent before stays, beside why there is nothing newer.
            Frame::Relays(RelaysRead::Failed { .. }) => {}
            Frame::Relays(RelaysRead::All(snapshot)) => {
                feed.miniatures = snapshot
                    .relays
                    .iter()
                    .filter_map(|relay| {
                        let shape = relay.shape.as_ref()?;
                        let kept = feed
                            .miniatures
                            .remove(&relay.slug)
                            .filter(|(was, _)| was == shape);
                        let routed = kept.unwrap_or_else(|| {
                            let board = canvas::miniature(shape, room);
                            (shape.clone(), std::rc::Rc::new(board))
                        });
                        Some((relay.slug.clone(), routed))
                    })
                    .collect();
                feed.relays = Some(snapshot.relays);
            }
            Frame::Runs(read) => {
                feed.runs_read = !matches!(read, RunsRead::Failed { .. });
                feed.unread.clear();
                let runs = match read {
                    RunsRead::All(runs) => runs,
                    RunsRead::Part { runs, unread } => {
                        let unread = unread.into_iter().map(|run| (run.run_id, run.why));
                        feed.unread.extend(unread);
                        runs
                    }
                    RunsRead::Failed { .. } => return,
                };
                for run in runs {
                    if feed
                        .runs
                        .get(&run.run_id)
                        .is_none_or(|old| run.event_count >= old.event_count)
                    {
                        feed.runs.insert(run.run_id.clone(), run);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn unreadable_frames_set_errors_until_the_same_feed_recovers() {
        let mut store = Store::default();
        for kind in [SNAPSHOT, RUNS_SNAPSHOT] {
            assert!(store.read_frame("node", kind, b"{").is_none());
            assert!(
                store.nodes["node"].errors[&kind]
                    .starts_with("The node sent relays data this app cannot read:")
            );
        }
        assert!(store.read_frame("other", RUNS_SNAPSHOT, b"[]").is_some());
        assert_eq!(store.frame_errors().count(), 2);
        assert!(store.read_frame("node", RUNS_SNAPSHOT, b"[]").is_some());
        assert_eq!(store.frame_errors().count(), 1);
        assert!(store.nodes["node"].errors.contains_key(&SNAPSHOT));
    }

    #[test]
    fn a_node_that_closed_its_relays_is_not_read_until_it_opens_them() {
        let mut store = Store::default();
        store.set_closed("node", None);
        assert!(store.nodes.is_empty());
        store.set_closed("node", Some("a torn file".into()));
        assert!(!store.nodes["node"].is_reading());
        assert_eq!(store.frame_errors().count(), 1);
        assert!(store.nodes["node"].run_unread("run_a").is_some());
        store.set_closed("node", None);
        assert!(store.nodes["node"].is_reading());
        assert_eq!(store.frame_errors().count(), 0);
    }

    /// Once the runs are listed, one neither read nor named as unread is
    /// gone; while they cannot be listed, none is.
    #[test]
    fn only_a_run_the_node_does_not_name_is_gone() {
        let mut store = Store::default();
        let mut take = |body: &str| {
            let frame = store.read_frame("node", RUNS_SNAPSHOT, body.as_bytes());
            store.apply_frame("node", frame.expect("it reads"));
            let feed = &store.nodes["node"];
            let gone = |id| feed.runs_read && !feed.has_run(id);
            let why = (feed.run_unread("a"), feed.run_unread("b"));
            ((gone("a"), gone("b")), why)
        };
        let failed = Some("The node's runs could not be read: denied".to_owned());
        assert_eq!(
            take(r#"{"error":"denied"}"#),
            ((false, false), (failed.clone(), failed))
        );
        let (gone, (a, b)) = take(r#"{"runs":[],"unread":[{"run_id":"a","why":"cut off"}]}"#);
        assert_eq!(gone, (false, true));
        assert_eq!(a.unwrap(), "This run could not be read: cut off");
        assert_eq!(b, None);
        assert_eq!(take("[]"), ((true, true), (None, None)));
    }

    /// A small graph is routed again when its board's shape changes, even
    /// at the same revision, and reused while the shape holds.
    #[test]
    fn small_graphs_follow_the_shape_not_the_revision() {
        let shaped = |shape: &ahjo_relays_contract::flow::BoardShape| RelayListing {
            slug: "demo".into(),
            id: "m".into(),
            title: "Demo".into(),
            rev: Some(1),
            shape: Some(shape.clone()),
            steps: 0,
            broken: None,
        };
        let shape = ahjo_relays_contract::flow::shape(&flow_tests::delivery()).unwrap();
        let mut longer = shape.clone();
        longer
            .columns
            .push(vec![ahjo_relays_contract::flow::CardKind::End]);
        let mut store = Store::default();
        let mut send = |listing: RelayListing| {
            let frame = serde_json::to_vec(&json!({"relays": [listing]})).unwrap();
            let frame = store.read_frame("node", SNAPSHOT, &frame).unwrap();
            store.apply_frame("node", frame);
            store.nodes["node"].miniatures["demo"].1.clone()
        };
        let first = send(shaped(&shape));
        assert!(std::rc::Rc::ptr_eq(&first, &send(shaped(&shape))));
        assert!(!std::rc::Rc::ptr_eq(&first, &send(shaped(&longer))));
    }

    #[test]
    fn reveals_use_named_node_or_serving_node_first() {
        let mut s = Store::default();
        let listed = |title: &str| {
            vec![RelayListing {
                slug: "same".into(),
                id: title.into(),
                title: title.into(),
                rev: Some(1),
                shape: None,
                steps: 0,
                broken: None,
            }]
        };
        s.nodes.insert(
            "remote".into(),
            Feed {
                relays: Some(listed("Remote")),
                ..Default::default()
            },
        );
        s.nodes.insert(
            "local".into(),
            Feed {
                relays: Some(listed("Local")),
                ..Default::default()
            },
        );
        let run: RunProjection = serde_json::from_value(json!({"run_id":"r", "status":"running", "final":false, "resume_allowed":false,"epoch":1,"relay_slug":"same","relay_id":"m","relay_rev":1,"input_card_id":"i","issue":"","cwd":"","repository":"","base":"","context_paths":[],"inputs":[],"outputs":[],"event_count":1,"started_by":"","started_at":"","updated_at":"","waiting_gates":[],"events":[]})).unwrap();
        s.nodes
            .get_mut("remote")
            .unwrap()
            .runs
            .insert("r".into(), run);
        assert_eq!(
            s.find_reveal("relay", "same", None, &["local".into(), "remote".into()]),
            Some(("local".into(), "same".into()))
        );
        assert_eq!(
            s.find_reveal("relay", "same", Some("remote"), &["local".into()]),
            Some(("remote".into(), "same".into()))
        );
        assert_eq!(
            s.find_reveal("run", "r", None, &["local".into()]),
            Some(("remote".into(), "same".into()))
        );
        assert_eq!(
            s.find_reveal("run", "r", Some("local"), &["remote".into()]),
            None
        );
    }
    #[test]
    fn an_older_projection_never_replaces_a_newer_one() {
        let mut store = Store::default();
        let mut run = json!({"run_id":"r", "status":"running", "final":false, "resume_allowed":false,
          "epoch":1, "relay_slug":"hello", "relay_id":"m", "relay_rev":1,
          "input_card_id":"i", "issue":"", "cwd":"", "repository":"", "base":"",
          "request_id":"", "context_paths":[], "inputs":[], "outputs":[], "event_count":9,
          "started_by":"", "started_at":"", "updated_at":"", "ended_by":"", "waiting_gates":[], "events":[]});
        let frame = store
            .read_frame(
                "node",
                RUNS_SNAPSHOT,
                &serde_json::to_vec(&vec![&run]).unwrap(),
            )
            .unwrap();
        store.apply_frame("node", frame);
        run["event_count"] = json!(3);
        run["status"] = json!("blocked");
        let frame = store
            .read_frame(
                "node",
                RUNS_SNAPSHOT,
                &serde_json::to_vec(&vec![&run]).unwrap(),
            )
            .unwrap();
        store.apply_frame("node", frame);
        assert_eq!(store.nodes["node"].runs["r"].status, "running");
    }
}

/// The relay flow the page reads, checked on Archon's delivery relay.
#[cfg(test)]
pub(crate) mod flow_tests {
    use ahjo_relays_contract::{
        Relay,
        flow::{Decider, FlowStepKind, Target, build},
    };

    /// Archon's delivery relay, as the node serves it.
    pub fn delivery() -> Relay {
        let json = include_str!("testdata/delivery.json");
        serde_json::from_str::<ahjo_relays_contract::commands::RelayDefinition>(json)
            .unwrap()
            .relay
    }

    #[test]
    fn delivery_reads_in_run_order_with_its_judge_nested() {
        let flow = build(&delivery());
        let ids: Vec<(&str, usize)> = flow.sections[0]
            .steps
            .iter()
            .map(|s| (s.id.as_str(), s.number))
            .collect();
        assert_eq!(
            ids,
            [
                ("fmn_plan", 1),
                ("fmn_beads", 2),
                ("gate_beads_review", 3),
                ("fmn_execution", 4),
                ("fmn_final_review", 5)
            ]
        );
        assert_eq!(flow.judge_of["fmn_beads_reviewer"], "gate_beads_review");
        let FlowStepKind::Gate {
            deciders,
            judges,
            fail,
            ..
        } = &flow.sections[0].steps[2].kind
        else {
            panic!("a gate")
        };
        assert_eq!(deciders, &[Decider::Judge]);
        assert_eq!(judges, &["fmn_beads_reviewer"]);
        assert!(matches!(
            &fail[0],
            Target::Step {
                back: true,
                number: Some(2),
                ..
            }
        ));
        let FlowStepKind::Step { next } = &flow.sections[0].steps[4].kind else {
            panic!("a step")
        };
        assert!(
            matches!(&next[0], Target::End { outcome, .. } if *outcome == ahjo_relays_contract::EndOutcome::Done)
        );
    }
}
