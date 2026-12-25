//! The quota readings behind the dials at the rail's foot: each provider's
//! last good reading, apart from its last failure, and which are due to be
//! read again. Kept across restarts, so the dials show at start.

use ahjo_harness_contract::quota::{Quota, Quotas};
use serde::{Deserialize, Serialize};

/// A reading older than this, in seconds, is read again.
const STALE: i64 = 15 * 60;
/// The providers themselves are asked for again after this: one added to or
/// taken from the node's list shows within a day.
const LIST_STALE: i64 = 24 * 60 * 60;

/// The readings as the app keeps them, of the serving node `node`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    pub node: String,
    pub listed_at: i64,
    pub rows: Vec<KeptRow>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeptRow {
    pub quota: Quota,
    pub at: i64,
}

/// A failed ask: why, and when (Unix seconds).
#[derive(Clone, Debug, PartialEq)]
pub struct Failed {
    pub why: String,
    pub at: i64,
}

/// One provider's row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    /// The last good reading; only its harness is set before the first.
    pub quota: Quota,
    /// When the app got it, Unix seconds.
    pub at: i64,
    /// Why the latest ask failed, if it did.
    pub failed: Option<Failed>,
    pub reading: bool,
    /// Just read by its arrow, which shows a check for a moment.
    pub confirmed: bool,
}

#[derive(Debug, Default)]
pub struct QuotaState {
    node: String,
    listed_at: i64,
    pub rows: Vec<Row>,
    /// The node is being asked which providers it reads.
    pub listing: bool,
    /// Why the latest such ask failed, if it did.
    pub failed: Option<Failed>,
}

/// Whether `span` seconds have passed since `at`. A clock set back counts as
/// passed, so a reading from the future is not kept for good.
fn passed(at: i64, span: i64, now: i64) -> bool {
    !(0..span).contains(&now.saturating_sub(at))
}

/// How long a failure rests before the pointer asks again: agy takes longest.
fn rest(provider: &str) -> i64 {
    if provider == "agy" { 120 } else { 60 }
}

impl Row {
    fn due(&self, now: i64, opened: bool) -> bool {
        if self.reading {
            return false;
        }
        if let Some(failed) = &self.failed {
            return opened || passed(failed.at, rest(&self.quota.harness), now);
        }
        let filled = [self.quota.week, self.quota.five_hours]
            .into_iter()
            .flatten()
            .filter_map(|w| w.resets_at)
            .any(|at| self.at < at && at <= now);
        filled || passed(self.at, STALE, now)
    }

    fn take(&mut self, answer: Result<Quota, String>, now: i64) -> bool {
        let answer = answer.and_then(|q| match q.error {
            Some(why) => Err(why),
            None => Ok(q),
        });
        match answer {
            Ok(quota) => {
                self.quota = quota;
                self.at = now;
                self.failed = None;
                true
            }
            Err(why) => {
                self.failed = Some(Failed { why, at: now });
                false
            }
        }
    }
}

impl QuotaState {
    pub fn new(kept: Kept) -> Self {
        Self {
            node: kept.node,
            listed_at: kept.listed_at,
            rows: (kept.rows.into_iter())
                .map(|k| Row {
                    quota: k.quota,
                    at: k.at,
                    ..Row::default()
                })
                .collect(),
            ..Self::default()
        }
    }

    pub fn kept(&self) -> Kept {
        Kept {
            node: self.node.clone(),
            listed_at: self.listed_at,
            rows: (self.rows.iter())
                .map(|r| KeptRow {
                    quota: r.quota.clone(),
                    at: r.at,
                })
                .collect(),
        }
    }

    /// The readings are `node`'s; another node's are let go.
    pub fn of(&mut self, node: &str) {
        if self.node != node {
            *self = Self {
                node: node.into(),
                ..Self::default()
            };
        }
    }

    pub fn is_of(&self, node: &str) -> bool {
        self.node == node
    }

    /// What to ask for now: a provider by name, or which there are (`None`).
    /// `opened` is the link just opening, which a failure does not rest for.
    pub fn due(&self, now: i64, opened: bool) -> Vec<Option<String>> {
        let rested = (self.failed.as_ref()).is_none_or(|f| opened || passed(f.at, 60, now));
        // A node that gave no provider has no foot to point at or press.
        let none = opened && self.rows.is_empty();
        let list = !self.listing && rested && (none || passed(self.listed_at, LIST_STALE, now));
        let rows = (self.rows.iter())
            .filter(|r| r.due(now, opened))
            .map(|r| Some(r.quota.harness.clone()));
        rows.chain(list.then_some(None)).collect()
    }

    /// Marks an ask as on its way; false when it already is.
    pub fn start(&mut self, provider: Option<&str>) -> bool {
        let reading = match provider {
            None => &mut self.listing,
            Some(name) => match self.row(name) {
                Some(row) => {
                    row.confirmed = false;
                    &mut row.reading
                }
                None => return false,
            },
        };
        !std::mem::replace(reading, true)
    }

    /// Takes the answer to an ask; true when it gave `provider`'s reading. A
    /// provider the list brings is then due, to be asked for alone, so that
    /// none waits for a slower one.
    pub fn finish(
        &mut self,
        provider: Option<&str>,
        answer: Result<Quotas, String>,
        now: i64,
    ) -> bool {
        let Some(name) = provider else {
            self.listing = false;
            match answer {
                Ok(all) => {
                    let mut old = std::mem::take(&mut self.rows);
                    for quota in all.harnesses {
                        let at = old.iter().position(|r| r.quota.harness == quota.harness);
                        let row = at.map(|i| old.remove(i)).unwrap_or_else(|| {
                            let mut row = Row::default();
                            row.quota.harness = quota.harness;
                            row
                        });
                        self.rows.push(row);
                    }
                    self.listed_at = now;
                    self.failed = None;
                }
                Err(why) => self.failed = Some(Failed { why, at: now }),
            }
            return false;
        };
        let Some(row) = self.row(name) else {
            return false;
        };
        row.reading = false;
        let answer = answer.and_then(|all| {
            (all.harnesses.into_iter())
                .find(|q| q.harness == name)
                .ok_or_else(|| "The node gave no reading".to_string())
        });
        row.take(answer, now)
    }

    pub fn row(&mut self, provider: &str) -> Option<&mut Row> {
        self.rows.iter_mut().find(|r| r.quota.harness == provider)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_harness_contract::quota::Window;

    const NOW: i64 = 1_800_000_000;

    fn plan(name: &str, left: f64) -> Quota {
        Quota {
            harness: name.into(),
            week: Some(Window {
                left,
                resets_at: None,
            }),
            ..Quota::default()
        }
    }

    fn all(harnesses: Vec<Quota>) -> Result<Quotas, String> {
        Ok(Quotas { harnesses })
    }

    fn read(names: &[&str]) -> QuotaState {
        let mut state = QuotaState::default();
        state.of("node");
        assert_eq!(state.due(NOW, true), [None], "nothing kept: who is there");
        assert!(state.start(None));
        state.finish(None, listed(names), NOW);
        for name in names {
            state.start(Some(name));
            assert!(state.finish(Some(name), all(vec![plan(name, 50.)]), NOW));
        }
        state
    }

    /// The node's answer to which providers it reads.
    fn listed(names: &[&str]) -> Result<Quotas, String> {
        let named = names.iter().map(|n| Quota {
            harness: n.to_string(),
            ..Quota::default()
        });
        all(named.collect())
    }

    fn named(names: &[&str]) -> Vec<Option<String>> {
        names.iter().map(|n| Some(n.to_string())).collect()
    }

    #[test]
    fn at_first_contact_each_provider_is_asked_alone() {
        let mut state = QuotaState::default();
        state.of("node");
        state.start(None);
        state.finish(None, listed(&["claude", "agy"]), NOW);
        assert_eq!(state.due(NOW, false), named(&["claude", "agy"]));
        state.start(Some("claude"));
        state.start(Some("agy"));
        assert!(state.finish(Some("claude"), all(vec![plan("claude", 40.)]), NOW));
        assert_eq!(state.rows[0].quota, plan("claude", 40.));
        assert!(!state.rows[0].reading && state.rows[1].reading);
    }

    #[test]
    fn a_stale_row_is_asked_alone_and_not_twice() {
        let mut state = read(&["claude", "agy"]);
        assert_eq!(state.due(NOW + STALE - 1, false), []);
        let later = NOW + STALE;
        assert_eq!(state.due(later, false), named(&["claude", "agy"]));
        assert!(state.start(Some("agy")));
        assert!(!state.start(Some("agy")), "already on its way");
        assert_eq!(state.due(later, false), named(&["claude"]));
        // Claude lands while agy still reads.
        state.start(Some("claude"));
        assert!(state.finish(Some("claude"), all(vec![plan("claude", 40.)]), later));
        assert!(!state.rows[0].reading && state.rows[1].reading);
        assert_eq!(state.due(later, false), []);
    }

    #[test]
    fn a_failure_keeps_the_reading_and_rests_before_the_next_ask() {
        let mut state = read(&["claude", "openai", "agy"]);
        for name in ["openai", "agy"] {
            state.start(Some(name));
            assert!(!state.finish(Some(name), Err("offline".into()), NOW));
        }
        let openai = &state.rows[1];
        assert_eq!(openai.quota, plan("openai", 50.));
        assert_eq!(openai.failed.as_ref().unwrap().why, "offline");
        assert_eq!(state.due(NOW + 59, false), []);
        assert_eq!(state.due(NOW + 60, false), named(&["openai"]));
        assert_eq!(state.due(NOW + 120, false), named(&["openai", "agy"]));
        assert_eq!(state.due(NOW + 1, true), named(&["openai", "agy"]));
        state.start(Some("openai"));
        assert!(state.finish(Some("openai"), all(vec![plan("openai", 30.)]), NOW + 60));
        assert_eq!(state.rows[1].quota, plan("openai", 30.));
        assert_eq!(state.rows[1].failed, None);
    }

    #[test]
    fn a_failed_first_reading_is_asked_again() {
        let mut state = QuotaState::default();
        state.start(None);
        state.finish(None, Err("no answer".into()), NOW);
        assert!(state.rows.is_empty() && state.failed.is_some());
        assert_eq!(state.due(NOW + 59, false), []);
        assert_eq!(state.due(NOW + 60, false), [None]);
        assert_eq!(state.due(NOW + 1, true), [None]);
        // A node with no provider is asked again as its link opens.
        state.finish(None, all(vec![]), NOW);
        assert_eq!(state.due(NOW + 60, false), []);
        assert_eq!(state.due(NOW + 60, true), [None]);
    }

    #[test]
    fn a_window_that_filled_since_the_reading_is_read_again_once() {
        let mut state = read(&["codex"]);
        // Codex says what its last run saw: an old reset, read just now.
        state.rows[0].quota.week.as_mut().unwrap().resets_at = Some(NOW - 5);
        assert_eq!(state.due(NOW + 10, false), []);
        state.rows[0].quota.week.as_mut().unwrap().resets_at = Some(NOW + 5);
        assert_eq!(state.due(NOW + 4, false), []);
        assert_eq!(state.due(NOW + 5, false), named(&["codex"]));
    }

    #[test]
    fn kept_readings_come_back_for_their_node_and_the_list_is_asked_daily() {
        let state = read(&["claude"]);
        let mut again = QuotaState::new(state.kept());
        assert_eq!(again.rows, state.rows);
        again.of("node");
        assert_eq!(again.due(NOW + 1, true), []);
        let tomorrow = NOW + LIST_STALE;
        assert_eq!(again.due(tomorrow, true), [Some("claude".into()), None]);
        // The list names who is there and leaves a row's reading.
        again.start(Some("claude"));
        again.start(None);
        again.finish(Some("claude"), all(vec![plan("claude", 20.)]), tomorrow);
        again.finish(None, listed(&["openai", "claude"]), tomorrow + 20);
        let names: Vec<&str> = again.rows.iter().map(|r| &*r.quota.harness).collect();
        assert_eq!(
            names,
            ["openai", "claude"],
            "a new provider comes in its place"
        );
        assert_eq!(again.rows[1].quota, plan("claude", 20.));
        assert_eq!(again.due(tomorrow + 20, false), named(&["openai"]));
        again.finish(None, listed(&["openai"]), tomorrow + 30);
        assert_eq!(again.rows.len(), 1, "a provider taken off the node goes");
        again.of("other");
        assert!(again.rows.is_empty());
    }
}
