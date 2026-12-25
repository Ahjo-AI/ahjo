//! Each harness's quota: how much of its plan is left in each window and
//! when the window fills again, as the node reads it from the harness's
//! own sources. Plain data; the node reads, the Sessions rail shows.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Read the quota left on this node's harnesses: the week, and the five
/// hours where the harness has that window.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShowQuota {
    /// Read only this configured provider. For agy this skips an account's
    /// three hours of rest, but not the limit of one check an hour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh: Option<String>,
    /// Only for a person's own press on refresh: ask a provider even while
    /// it rests after saying it was asked too often.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pressed: bool,
    /// Only name the configured providers, at once and with nothing read.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub names: bool,
}

/// Every harness the node reads a quota for, in its configured order.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct Quotas {
    pub harnesses: Vec<Quota>,
}

/// One harness's quota.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct Quota {
    /// The harness id: claude, openai, codex, agy or grok.
    pub harness: String,
    /// The weekly window. For agy, every account it counts taken together.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub week: Option<Window>,
    /// The five-hour window, where the harness has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub five_hours: Option<Window>,
    /// The accounts behind the harness, where it has several (agy).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accounts: Vec<Account>,
    /// When the source last measured it, Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_at: Option<i64>,
    /// Why the quota could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A window of a plan: the percent left and when it fills again.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct Window {
    /// Percent of the window left, 0 to 100.
    pub left: f64,
    /// When the window fills again, Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<i64>,
}

/// One account of a harness with several.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, JsonSchema)]
pub struct Account {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub week: Option<Window>,
    /// When the account was last measured, Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_at: Option<i64>,
    /// The one use the account is kept for; such an account is not counted
    /// in the harness's week.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept_for: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Quota {
    /// The window that says whether the harness can work now: the five
    /// hours when they are spent, else the week.
    pub fn binding(&self) -> Option<(Window, bool)> {
        match (self.five_hours, self.week) {
            (Some(five), _) if five.left <= 0.0 => Some((five, true)),
            (_, Some(week)) => Some((week, false)),
            (Some(five), None) => Some((five, true)),
            (None, None) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(left: f64) -> Option<Window> {
        Some(Window {
            left,
            resets_at: None,
        })
    }

    #[test]
    fn the_five_hours_bind_only_when_spent() {
        let mut quota = Quota {
            week: window(40.),
            five_hours: window(3.),
            ..Quota::default()
        };
        assert_eq!(quota.binding(), Some((window(40.).unwrap(), false)));
        quota.five_hours = window(0.);
        assert_eq!(quota.binding(), Some((window(0.).unwrap(), true)));
    }
}
