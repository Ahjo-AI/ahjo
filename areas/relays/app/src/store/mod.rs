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
    Layout, RUNS_SNAPSHOT, Relay, RelayListing, RelaySnapshot, RunProjection, SNAPSHOT,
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
    /// The node has sent its runs at least once, so an empty `runs` means
    /// none rather than not yet read.
    pub runs_read: bool,
    errors: BTreeMap<u8, String>,
}

pub(crate) enum Frame {
    Relays(RelaySnapshot),
    Runs(Vec<RunProjection>),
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
            SNAPSHOT => serde_json::from_slice(body).map(Frame::Relays),
            RUNS_SNAPSHOT => serde_json::from_slice(body).map(Frame::Runs),
            _ => return None,
        };
        let feed = self.nodes.entry(node.to_owned()).or_default();
        match read {
            Ok(frame) => {
                feed.errors.remove(&kind);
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

    pub(crate) fn frame_errors(&self) -> impl Iterator<Item = &String> {
        self.nodes.values().flat_map(|feed| feed.errors.values())
    }

    pub(crate) fn apply_frame(&mut self, node: &str, frame: Frame) {
        let room = self.room;
        let feed = self.nodes.entry(node.to_owned()).or_default();
        match frame {
            Frame::Relays(snapshot) => {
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
            Frame::Runs(runs) => {
                feed.runs_read = true;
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
