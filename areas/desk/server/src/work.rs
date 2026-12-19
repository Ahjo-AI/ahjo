//! What the agents of a desk's project are doing, read from its issues in
//! Beads. Reading them all takes a while, so it is done only when somebody
//! looks, and kept for those who look again soon.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ahjo_core::Error;
use ahjo_desk_contract::{Issue, Slice, Work};
use serde::Deserialize;

use crate::deliver::bd;

/// How long what was read is enough.
const KEPT: Duration = Duration::from_secs(300);
/// How far back work that is done is told of.
const WEEK: Duration = Duration::from_secs(7 * 24 * 3600);

/// The last read of each desk's, held by the one read that goes on.
#[derive(Default)]
pub(crate) struct Works(Mutex<HashMap<String, Arc<tokio::sync::Mutex<Option<Read>>>>>);

struct Read {
    at: Instant,
    work: Work,
}

impl Works {
    /// The work of `desk`, whose project is in `repo`; `slice` is the epic
    /// to count.
    pub async fn read(
        &self,
        desk: &str,
        repo: PathBuf,
        slice: Option<String>,
        is_fresh: bool,
    ) -> Result<Work, Error> {
        let asked = Instant::now();
        let last = {
            let mut works = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            works.entry(desk.to_owned()).or_default().clone()
        };
        let mut last = last.lock().await;
        // Another's read that began after this was asked is fresh too.
        if let Some(read) = &*last
            && (read.at >= asked || !is_fresh && read.at.elapsed() < KEPT)
        {
            return Ok(read.work.clone());
        }
        let at = Instant::now();
        let args = ["list", "--all", "--limit", "0", "--json"];
        let said = bd(repo, args.map(str::to_owned).into()).await;
        let said = said.map_err(|why| Error::new("no_issues", why))?;
        let issues: Vec<Found> = serde_json::from_str(&said).map_err(|error| {
            Error::new("no_issues", format!("bd's list does not read: {error}"))
        })?;
        let since = jiff::Timestamp::now() - WEEK;
        let work = summed(issues, slice, &since);
        *last = Some(Read {
            at,
            work: work.clone(),
        });
        Ok(work)
    }
}

/// What `bd list --json` says of an issue.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Found {
    id: String,
    title: String,
    status: String,
    priority: Option<i64>,
    issue_type: String,
    assignee: Option<String>,
    updated_at: Option<String>,
    closed_at: Option<String>,
}

impl Found {
    fn told(&self, at: &Option<String>) -> Issue {
        Issue {
            id: self.id.clone(),
            title: self.title.clone(),
            assignee: self.assignee.clone().unwrap_or_default(),
            at: at.clone().unwrap_or_default(),
        }
    }
}

fn summed(mut issues: Vec<Found>, slice: Option<String>, since: &jiff::Timestamp) -> Work {
    let slice = slice.map(|id| {
        let epic = issues.iter().find(|issue| issue.id == id);
        let title = epic.map(|epic| epic.title.clone()).unwrap_or_default();
        let under = format!("{id}.");
        let mut slice = Slice {
            id,
            title,
            ..Slice::default()
        };
        for issue in &issues {
            if issue.id.starts_with(&under) && issue.issue_type != "epic" {
                match issue.status.as_str() {
                    "closed" => slice.done += 1,
                    "in_progress" => slice.working += 1,
                    _ => slice.waiting += 1,
                }
            }
        }
        slice
    });
    issues.sort_by_key(|issue| (issue.priority.unwrap_or(9), issue.id.clone()));
    let working = issues.iter().filter(|issue| issue.status == "in_progress");
    let working = working.map(|issue| issue.told(&issue.updated_at)).collect();
    let mut done: Vec<(jiff::Timestamp, Issue)> = (issues.iter())
        .filter(|issue| issue.status == "closed")
        .filter_map(|issue| {
            let at = issue.closed_at.as_deref()?.parse().ok()?;
            Some((at, issue.told(&issue.closed_at)))
        })
        .filter(|(at, _)| at > since)
        .collect();
    done.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    Work {
        slice,
        working,
        done: done.into_iter().map(|(_, issue)| issue).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issues_are_counted_under_the_epic_and_told_the_most_important_first() {
        let issues = serde_json::json!([
            {"id": "oak-1", "title": "Lamps", "status": "open", "issue_type": "epic"},
            {"id": "oak-1.1", "title": "Base", "status": "closed", "priority": 1,
             "closed_at": "2026-05-09T10:00:00Z"},
            {"id": "oak-1.2", "title": "Shade", "status": "in_progress", "priority": 2,
             "assignee": "Elm", "updated_at": "2026-05-09T11:00:00Z"},
            {"id": "oak-1.3", "title": "Later", "status": "open"},
            {"id": "oak-1.4", "title": "Parts", "status": "open", "issue_type": "epic"},
            {"id": "oak-12", "title": "Urgent", "status": "in_progress", "priority": 0},
            {"id": "oak-3", "title": "Old", "status": "closed",
             "closed_at": "2026-04-01T10:00:00Z"},
            {"id": "oak-4", "title": "Newest", "status": "closed",
             "closed_at": "2026-05-09T14:00:00+03:00"}
        ]);
        let issues = serde_json::from_value(issues).unwrap();
        let since = "2026-05-03T00:00:00Z".parse().unwrap();
        let work = summed(issues, Some("oak-1".into()), &since);
        let slice = work.slice.unwrap();
        assert_eq!((&*slice.title, slice.done), ("Lamps", 1));
        assert_eq!((slice.working, slice.waiting), (1, 1));
        let ids = |issues: &[Issue]| -> Vec<String> {
            issues.iter().map(|issue| issue.id.clone()).collect()
        };
        assert_eq!(ids(&work.working), ["oak-12", "oak-1.2"]);
        assert_eq!(work.working[1].assignee, "Elm");
        assert_eq!(ids(&work.done), ["oak-4", "oak-1.1"]);
    }
}
