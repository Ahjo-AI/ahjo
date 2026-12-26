//! What a run's tokens cost, from the prices the user keeps in Settings.
//! A model without a price is said so by name; nothing is ever guessed.

use ahjo_app_kit::declared::{Cell, Column, Setting};
use ahjo_relays_contract::{AttemptSeat, AttemptTokens, RunAttempts, StepAttempt};
use serde::Deserialize;
use std::collections::BTreeSet;

/// The setting's key in the page's section.
pub const KEY: &str = "model_prices";

const fn column(key: &'static str, label: &'static str, cell: Cell) -> Column {
    Column { key, label, cell }
}

pub const SETTING: Setting = Setting::table(
    KEY,
    "Model prices",
    &[
        column("model", "Model", Cell::Text),
        column("from", "From", Cell::Date),
        column("input", "Input", Cell::Number),
        column("cache_write", "Cache write", Cell::Number),
        column("cache_read", "Cache read", Cell::Number),
        column("output", "Output", Cell::Number),
    ],
)
.note(
    "US dollars for a million tokens, by the model's name as a run shows it. A price counts for attempts started on its day or later, until the model's next one. A model without a price shows its tokens and no cost. Older runs did not record what a Claude agent's subagents spent on another model, so all of it is priced at the agent's own.",
);

/// One row of the setting. What is left empty has no price, unlike 0.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
struct Price {
    model: String,
    /// The first day it counts for, as 2026-12-25.
    from: String,
    input: Option<f64>,
    cache_write: Option<f64>,
    cache_read: Option<f64>,
    output: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Prices(Vec<Price>);

/// What some tokens cost, and the models whose part of them has no price.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cost {
    dollars: Option<f64>,
    unpriced: BTreeSet<String>,
    /// Seats some or all of whose tokens are not known.
    uncounted: usize,
}

impl Prices {
    /// The prices in the page's settings; a row that does not read prices
    /// nothing.
    pub fn read(section: &serde_json::Value) -> Self {
        let rows = section[KEY].as_array().into_iter().flatten();
        Self(
            rows.filter_map(|row| Price::deserialize(row).ok())
                .filter(|p| !p.model.trim().is_empty() && !p.from.is_empty())
                .collect(),
        )
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The price of `model` on `day`: the latest that had begun.
    fn of(&self, model: &str, day: &str) -> Option<&Price> {
        self.0
            .iter()
            .filter(|p| p.model.trim() == model && p.from.as_str() <= day)
            .max_by(|a, b| a.from.cmp(&b.from))
    }

    fn spent(&self, model: &str, tokens: AttemptTokens, day: &str) -> Option<f64> {
        let price = self.of(model, day)?;
        [
            (tokens.input, price.input),
            (tokens.cache_write, price.cache_write),
            (tokens.cache_read, price.cache_read),
            (tokens.output, price.output),
        ]
        .into_iter()
        .filter(|(n, _)| *n != 0)
        .try_fold(0., |sum, (n, price)| Some(sum + n as f64 * price? / 1e6))
    }

    /// What `seat` cost in `attempt`, by the prices of the day it started.
    pub fn seat(&self, seat: &AttemptSeat, attempt: &StepAttempt) -> Cost {
        let day = day(&attempt.started_at);
        let mut cost = Cost::default();
        let mut add = |model: &str, tokens| match self.spent(model, tokens, &day) {
            Some(dollars) => *cost.dollars.get_or_insert(0.) += dollars,
            // Without any price set, money is not spoken of.
            None if self.is_empty() => {}
            None => {
                let name = if model.is_empty() { "its model" } else { model };
                cost.unpriced.insert(name.to_owned());
            }
        };
        if seat.by_model.is_empty() {
            if let Some(tokens) = seat.tokens {
                add(&seat.model, tokens);
            }
        } else {
            for part in &seat.by_model {
                add(&part.model, part.tokens);
            }
        }
        let is_whole = seat.tokens.is_some() && seat.uncounted_turns == 0;
        // What works still tells its tokens when its turn ends.
        cost.uncounted = usize::from(!is_whole && attempt.status != "running");
        cost
    }

    pub fn attempt(&self, attempt: &StepAttempt) -> Cost {
        let mut cost = Cost::default();
        for seat in &attempt.seats {
            cost.add(self.seat(seat, attempt));
        }
        cost
    }

    pub fn run(&self, run: &RunAttempts) -> Cost {
        let mut cost = Cost::default();
        for attempt in run.steps.iter().flat_map(|step| &step.attempts) {
            cost.add(self.attempt(attempt));
        }
        cost
    }
}

impl Cost {
    fn add(&mut self, more: Cost) {
        if let Some(dollars) = more.dollars {
            *self.dollars.get_or_insert(0.) += dollars;
        }
        self.unpriced.extend(more.unpriced);
        self.uncounted += more.uncounted;
    }

    /// `$1.23`, `$1.23, no price for gpt-6-luna`, `no price for
    /// gpt-6-luna`; nothing where no tokens were counted.
    pub fn price_words(&self) -> Option<String> {
        let mut parts: Vec<String> = self.dollars.map(money).into_iter().collect();
        if !self.unpriced.is_empty() {
            let names: Vec<&str> = self.unpriced.iter().map(String::as_str).collect();
            parts.push(format!("no price for {}", names.join(", ")));
        }
        (!parts.is_empty()).then(|| parts.join(", "))
    }

    /// The same, then how many seats' tokens it leaves out.
    pub fn words(&self) -> Option<String> {
        let price = self.price_words()?;
        Some(match self.uncounted {
            0 => price,
            1 => format!("{price}, 1 seat\u{2019}s tokens not known"),
            n => format!("{price}, {n} seats\u{2019} tokens not known"),
        })
    }
}

fn money(dollars: f64) -> String {
    if dollars > 0. && dollars < 0.005 {
        "under $0.01".into()
    } else {
        format!("${dollars:.2}")
    }
}

/// The user's own day of a time as the node wrote it.
fn day(at: &str) -> String {
    use time::{OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};
    OffsetDateTime::parse(at, &Rfc3339).map_or_else(
        |_| String::new(),
        |at| {
            let offset = UtcOffset::local_offset_at(at).unwrap_or(UtcOffset::UTC);
            at.to_offset(offset).date().to_string()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn prices() -> Prices {
        Prices::read(&json!({"model_prices": [
            {"model":"opus","from":"2026-12-01","input":5,"cache_write":6.25,"cache_read":0.5,"output":25},
            {"model":"opus","from":"2026-12-20","input":10,"cache_write":12.5,"cache_read":1,"output":50},
            {"model":"luna","from":"2026-12-01","input":1,"output":4},
            {"model":"undated","input":1,"cache_write":1,"cache_read":1,"output":1},
            {},
        ]}))
    }
    fn attempt(day: &str, seats: serde_json::Value) -> StepAttempt {
        serde_json::from_value(json!({"attempt":1,"status":"done","started_seq":1,
            "started_at":format!("{day}T12:00:00Z"),"outputs":[],"verdicts":[],"seats":seats}))
        .unwrap()
    }
    fn seat(model: &str, tokens: [i64; 4]) -> serde_json::Value {
        let [input, cache_write, cache_read, output] = tokens;
        json!({"seat_id":"s","harness":"claude","model":model,"tokens":
            {"input":input,"cache_write":cache_write,"cache_read":cache_read,"output":output}})
    }
    fn said(day: &str, seats: serde_json::Value) -> Option<String> {
        prices().attempt(&attempt(day, seats)).words()
    }

    #[test]
    fn each_part_is_priced_by_the_price_of_the_attempts_day() {
        let million = [1_000_000; 4];
        let opus = json!([seat("opus", million)]);
        assert_eq!(said("2026-12-05", opus.clone()).as_deref(), Some("$36.75"));
        assert_eq!(said("2026-12-20", opus.clone()).as_deref(), Some("$73.50"));
        assert_eq!(
            said("2026-11-30", opus).as_deref(),
            Some("no price for opus"),
            "no price had begun"
        );
        assert_eq!(
            said("2026-12-05", json!([seat("opus", [1, 0, 0, 0])])).as_deref(),
            Some("under $0.01")
        );
    }

    #[test]
    fn a_model_without_a_price_is_named_and_never_guessed() {
        assert_eq!(
            said("2026-12-05", json!([seat("astra", [5, 0, 0, 5])])).as_deref(),
            Some("no price for astra")
        );
        assert_eq!(
            said("2026-12-05", json!([seat("undated", [5, 0, 0, 5])])).as_deref(),
            Some("no price for undated")
        );
        // One part without a price leaves the whole model without one.
        assert_eq!(
            said("2026-12-05", json!([seat("luna", [5, 0, 5, 5])])).as_deref(),
            Some("no price for luna")
        );
        let both = json!([
            seat("luna", [1_000_000, 0, 0, 0]),
            seat("astra", [5, 0, 0, 5])
        ]);
        assert_eq!(
            said("2026-12-05", both).as_deref(),
            Some("$1.00, no price for astra")
        );
        assert_eq!(said("2026-12-05", json!([])), None);
    }

    #[test]
    fn without_any_price_set_nothing_is_said_of_money() {
        let spent = attempt("2026-12-05", json!([seat("opus", [5, 0, 0, 5])]));
        let none = Prices::default();
        assert_eq!(none.attempt(&spent).words(), None);
        assert_eq!(none.seat(&spent.seats[0], &spent).price_words(), None);
    }

    #[test]
    fn a_cost_says_how_many_seats_tokens_it_leaves_out() {
        let spent = seat("opus", [1_000_000, 0, 0, 0]);
        // Lost in its first turn: its model was never learned.
        let lost = json!({"seat_id":"s","harness":"claude","uncounted_turns":1});
        assert_eq!(
            said("2026-12-05", json!([spent, lost])).as_deref(),
            Some("$5.00, 1 seat\u{2019}s tokens not known")
        );
        let mut partly = spent.clone();
        partly["uncounted_turns"] = json!(1);
        assert_eq!(
            said("2026-12-05", json!([spent, lost, partly])).as_deref(),
            Some("$10.00, 2 seats\u{2019} tokens not known")
        );
        assert_eq!(said("2026-12-05", json!([lost])), None);
        let mut working = attempt("2026-12-05", json!([spent, lost, partly]));
        working.status = "running".into();
        let cost = prices().attempt(&working).words();
        assert_eq!(cost.as_deref(), Some("$10.00"), "they work still");
    }

    #[test]
    fn tokens_two_models_spent_are_priced_each_at_its_own() {
        let mut two = seat("opus", [2_000_000, 0, 0, 0]);
        two["by_model"] = json!([
            {"model":"opus","tokens":{"input":1_000_000,"cache_write":0,"cache_read":0,"output":0}},
            {"model":"luna","tokens":{"input":1_000_000,"cache_write":0,"cache_read":0,"output":0}}]);
        assert_eq!(said("2026-12-05", json!([two])).as_deref(), Some("$6.00"));
    }
}
