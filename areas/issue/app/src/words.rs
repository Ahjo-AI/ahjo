//! The tracker's words as a person reads them: what a state, a kind and a
//! priority are, said so that someone who has never used Beads or GitHub
//! issues knows at first sight what an item is and how much it matters.

use crate::store::issue::Row;
use ahjo_issue_contract::{Stand, Standing};

/// How work can stand, in the order the facets list it.
pub(crate) const STANDS: [Stand; 8] = [
    Stand::Look,
    Stand::Moving,
    Stand::Waits,
    Stand::ThroughChildren,
    Stand::NotStarted,
    Stand::PutOff,
    Stand::Done,
    Stand::NotKnown,
];

/// How work stands in a word, as the facets say it; the item says the
/// standing's own.
pub(crate) fn stand(s: Stand) -> &'static str {
    match s {
        Stand::Look => "Needs a look",
        Stand::Moving => "Moving",
        Stand::Waits => "Waits",
        Stand::ThroughChildren => "In its children",
        Stand::NotStarted => "Not started",
        Stand::PutOff => "Put off",
        Stand::Done => "Done",
        Stand::NotKnown => "Not known",
    }
}

/// What standing so means, for its tooltip.
pub(crate) fn stand_means(s: Stand) -> &'static str {
    match s {
        Stand::Look => "Nothing moves it, and it names nothing it waits on",
        Stand::Moving => "A session or a run works on it, or its lead did in the last 2 hours",
        Stand::Waits => "On you, on other issues or until a date",
        Stand::ThroughChildren => "Nobody is on it itself; its open children carry it",
        Stand::NotStarted => "Ready for someone to pick up",
        Stand::PutOff => "Put off on purpose, for later",
        Stand::Done => "Finished, or closed without doing",
        Stand::NotKnown => "The sessions or runs on it could not be read",
    }
}

/// A row's own state: how it stands, why it needs a look, or the tracker's
/// word where it says more than done (GitHub's merged).
pub(crate) fn row_state(r: &Row, standing: &Standing) -> &'static str {
    if standing.is_on_user() {
        "waits on you"
    } else if r.raw_status == "merged" {
        "merged"
    } else {
        standing.words()
    }
}

/// A kind of work in a word, and what it is. A kind the tracker names
/// that is not one of these is said as it is written.
pub(crate) fn kind(kind: &str) -> (String, Option<&'static str>) {
    let means = match kind {
        "epic" => Some("A larger goal, made of the items under it"),
        "bug" => Some("Something that does not work as it should"),
        "feature" => Some("Something new to build"),
        "task" => Some("A piece of work to do"),
        "chore" => Some("Upkeep: tidying, updates, housekeeping"),
        "pull" => Some("A proposed change to the code, waiting to be merged"),
        "issue" => Some("A piece of work or a problem reported"),
        _ => None,
    };
    let word = match kind {
        "pull" => "pull request".to_string(),
        other => other.replace(['_', '-'], " "),
    };
    (word, means)
}

/// Whether the list says a row's kind: every kind but a tracker's one
/// plain kind (a GitHub issue), which would say the same on every row.
pub(crate) fn kind_in_list(kind: &str) -> bool {
    kind != "issue"
}

/// A priority in a word, and what it asks.
pub(crate) fn priority(p: u8) -> (&'static str, &'static str) {
    match p {
        0 => ("urgent", "P0, urgent: before anything else"),
        1 => ("high", "P1, high: next, after urgent work"),
        2 => ("normal", "P2, normal"),
        3 => ("low", "P3, low: when there is time"),
        _ => ("someday", "P4, someday: kept so it is not forgotten"),
    }
}

/// Whether the list says a priority: only what puts an item ahead of the
/// rest.
pub(crate) fn priority_in_list(p: u8) -> bool {
    p <= 1
}

/// How far a group of work has come: `3 of 7 done`.
pub(crate) fn progress(done: usize, all: usize) -> String {
    if done == all {
        format!("all {all} done")
    } else {
        format!("{done} of {all} done")
    }
}

/// The capital of a word that starts a line.
pub(crate) fn capital(word: &str) -> String {
    let mut c = word.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_trackers_words_read_as_plain_words() {
        assert_eq!(stand(Stand::PutOff), "Put off");
        assert_eq!(stand(Stand::NotStarted), "Not started");
        assert_eq!(kind("epic").0, "epic");
        assert!(kind("epic").1.unwrap().contains("items under it"));
        assert_eq!(kind("pull").0, "pull request");
        assert_eq!(kind("merge_request"), ("merge request".into(), None));
        assert_eq!(priority(0).0, "urgent");
        assert_eq!(priority(9).0, "someday");
        assert!(priority_in_list(1) && !priority_in_list(2));
        assert!(!kind_in_list("issue") && kind_in_list("bug"));
        assert_eq!(progress(3, 7), "3 of 7 done");
        assert_eq!(progress(2, 2), "all 2 done");
        assert_eq!(capital("bug"), "Bug");
    }
}
