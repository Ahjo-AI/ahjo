//! Relay navigator rows: groups, stable run numbering and attention order.
use super::{Store, words};
use ahjo_app_kit::text::fuzzy;
use ahjo_relays_contract::RunProjection;

#[derive(Clone)]
pub struct Row {
    pub node: String,
    pub run: RunProjection,
    pub number: usize,
    pub about: String,
}
#[derive(Clone)]
pub struct Group {
    pub node: String,
    pub slug: String,
    pub title: String,
    /// Steps and gates; none marks a relay never filled in.
    pub steps: usize,
    pub miniature: Option<std::rc::Rc<super::canvas::Board>>,
    pub rev: Option<i64>,
    /// Why the relay cannot be read, when it cannot.
    pub broken: Option<String>,
    pub runs: Vec<Row>,
}
/// What comes first among a board's runs: one that needs the user, then
/// one still running, then the rest. It agrees with `words::needs_you`, so a
/// board whose first run is running has no run waiting on the user.
fn attention(run: &RunProjection) -> u8 {
    if words::needs_you(run) {
        0
    } else if run.status == "running" {
        1
    } else {
        2
    }
}
pub fn groups(store: &Store) -> Vec<Group> {
    let mut groups = Vec::new();
    for (node, feed) in &store.nodes {
        for relay in feed.relays.iter().flatten() {
            let mut runs: Vec<_> = feed
                .runs
                .values()
                .filter(|r| r.relay_slug == relay.slug)
                .cloned()
                .collect();
            runs.sort_by(|a, b| {
                let key = |run: &RunProjection| {
                    words::parse_time(&run.started_at).map(|time| time.unix_timestamp_nanos())
                };
                key(a).cmp(&key(b)).then_with(|| a.run_id.cmp(&b.run_id))
            });
            let mut runs: Vec<_> = runs
                .into_iter()
                .enumerate()
                .map(|(index, run)| {
                    let about = if run.issue.is_empty() {
                        words::input_excerpt(&run)
                    } else {
                        words::issue_label(&run.issue)
                    };
                    Row {
                        node: node.clone(),
                        run,
                        number: index + 1,
                        about,
                    }
                })
                .collect();
            runs.sort_by(|a, b| {
                (a.run.r#final, attention(&a.run))
                    .cmp(&(b.run.r#final, attention(&b.run)))
                    .then_with(|| {
                        words::parse_time(&b.run.started_at)
                            .cmp(&words::parse_time(&a.run.started_at))
                    })
                    .then_with(|| b.run.run_id.cmp(&a.run.run_id))
            });
            groups.push(Group {
                node: node.clone(),
                slug: relay.slug.clone(),
                title: if relay.title.is_empty() {
                    relay.slug.clone()
                } else {
                    relay.title.clone()
                },
                steps: relay.steps,
                miniature: feed
                    .miniatures
                    .get(&relay.slug)
                    .map(|(_, board)| board.clone()),
                rev: relay.rev,
                broken: relay.broken.clone(),
                runs,
            });
        }
    }
    groups.sort_by(|a, b| {
        a.title
            .to_lowercase()
            .cmp(&b.title.to_lowercase())
            .then_with(|| (&a.node, &a.slug).cmp(&(&b.node, &b.slug)))
    });
    groups
}
/// Keep board and run matches together. A typed query also finds older runs.
pub fn listing(store: &Store, query: &str) -> Vec<Group> {
    let mut groups = groups(store);
    groups.retain_mut(|g| {
        if fuzzy::matches(query, &[&g.title, &g.slug]).is_none() {
            g.runs.retain(|r| matches(query, r));
            return !g.runs.is_empty();
        }
        true
    });
    let recent = |g: &Group| {
        g.runs
            .first()
            .and_then(|r| words::parse_time(&r.run.updated_at))
    };
    groups.sort_by_key(|g| (section(g), std::cmp::Reverse(recent(g))));
    groups
}

pub fn section(g: &Group) -> usize {
    match g.runs.first() {
        Some(r) if words::needs_you(&r.run) => 0,
        Some(r) if !r.run.r#final => 1,
        Some(_) => 2,
        None => 3,
    }
}

/// Whether a run answers `query`: what it is about, its number, its id or
/// its state, a slipped letter forgiven.
pub fn matches(query: &str, row: &Row) -> bool {
    let number = format!("run {}", row.number);
    fuzzy::matches(
        query,
        &[
            row.about.as_str(),
            &number,
            &row.run.run_id,
            &row.run.status,
            words::state_word(&row.run.status),
        ],
    )
    .is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Feed;
    use serde_json::json;
    fn run(id: &str, when: &str, status: &str, final_: bool) -> RunProjection {
        serde_json::from_value(json!({"run_id":id,"status":status,"final":final_,"resume_allowed":false,"epoch":1,"relay_slug":"demo","relay_id":"m","relay_rev":1,"input_card_id":"i","issue":"","cwd":"","repository":"","base":"","context_paths":[],"inputs":[],"outputs":[],"event_count":1,"started_by":"","started_at":when,"updated_at":when,"waiting_gates":[],"events":[]})).unwrap()
    }
    #[test]
    fn groups_keep_run_numbers_in_time_order_but_put_attention_first() {
        let mut store = Store::default();
        let runs = [
            run("run_a", "2026-01-01T00:00:00Z", "succeeded", true),
            run("run_b", "2026-01-02T00:00:00Z", "blocked", false),
            run("run_c", "2026-01-03T00:00:00Z", "waiting_user", false),
        ];
        store.nodes.insert(
            "node".into(),
            Feed {
                relays: Some(vec![
                    serde_json::from_value(json!({"id":"m","slug":"demo","title":"Demo","rev":1}))
                        .unwrap(),
                ]),
                runs: runs
                    .into_iter()
                    .map(|run| (run.run_id.clone(), run))
                    .collect(),
                runs_read: true,
                ..Default::default()
            },
        );
        let groups = groups(&store);
        let rows = &groups[0].runs;
        assert_eq!(
            rows.iter()
                .map(|r| (r.run.run_id.as_str(), r.number))
                .collect::<Vec<_>>(),
            [("run_c", 3), ("run_b", 2), ("run_a", 1)]
        );
        assert!(matches("run 2", &rows[1]));
        assert!(!matches("run 2", &rows[0]));
    }

    /// A board with a blocked run and a newer running one waits on the user:
    /// it is filed under Needs you, with the blocked run first.
    #[test]
    fn a_blocked_run_puts_its_board_under_needs_you_before_a_running_one() {
        let mut store = Store::default();
        let runs = [
            run("run_old", "2026-01-01T00:00:00Z", "blocked", false),
            run("run_new", "2026-01-02T00:00:00Z", "running", false),
        ];
        store.nodes.insert(
            "node".into(),
            Feed {
                relays: Some(vec![
                    serde_json::from_value(json!({"id":"m","slug":"demo","title":"Demo","rev":1}))
                        .unwrap(),
                ]),
                runs: runs
                    .into_iter()
                    .map(|run| (run.run_id.clone(), run))
                    .collect(),
                runs_read: true,
                ..Default::default()
            },
        );
        let groups = listing(&store, "");
        assert_eq!(groups[0].runs[0].run.run_id, "run_old");
        assert_eq!(section(&groups[0]), 0);
    }
}
