//! Reads `bd --json list --status all`'s answer into [`Item`]s, with each
//! Bead's family worked out from the whole store.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use ahjo_issue_contract::TextPart;
use ahjo_issue_contract::issue_ref::IssueRef;
use anyhow::{Context, Result};
use serde::Deserialize;

use super::item::{Family, Item};

/// Every Bead in the store at `folder` on `node`, newest update first.
pub fn parse(json: &str, node: &str, folder: &str) -> Result<Vec<Item>> {
    let raw: Vec<RawBead> = serde_json::from_str(json).context("bd's answer is not a Bead list")?;
    let ids: HashSet<&str> = raw.iter().map(|b| b.id.as_str()).collect();
    let reference = |id: &str| -> String {
        if ids.contains(id) {
            IssueRef::Bead {
                node: node.into(),
                folder: folder.into(),
                id: id.into(),
            }
            .to_string()
        } else {
            id.to_owned()
        }
    };
    // Each Bead's family from both ends of every link: a link is kept on
    // the Bead it starts from, so the other end learns of it here.
    let mut families: HashMap<&str, Family> = HashMap::new();
    for bead in &raw {
        if let Some(parent) = &bead.parent {
            families
                .entry(parent)
                .or_default()
                .children
                .push(reference(&bead.id));
        }
        for dep in &bead.dependencies {
            let (from, to) = (reference(&bead.id), reference(&dep.depends_on_id));
            let (forward, back): (Side, Side) = match dep.kind.as_str() {
                "blocks" => (|f| &mut f.blockers, |f| &mut f.blocking),
                "related" | "relates-to" => (|f| &mut f.related, |f| &mut f.related),
                "supersedes" => (|f| &mut f.superseded_by, |f| &mut f.supersedes),
                "duplicates" => (|f| &mut f.duplicates, |f| &mut f.duplicated_by),
                "discovered-from" => (|f| &mut f.discovered_from, |f| &mut f.discovered),
                _ => continue,
            };
            push_once(forward(families.entry(&bead.id).or_default()), to);
            push_once(back(families.entry(&dep.depends_on_id).or_default()), from);
        }
    }
    let mut items: Vec<Item> = raw
        .iter()
        .map(|bead| {
            let (body, parts) = body(bead);
            Item {
                reference: reference(&bead.id),
                id: bead.id.clone(),
                title: bead.title.clone(),
                status: bead.status.clone(),
                kind: bead.issue_type.clone(),
                priority: bead.priority,
                url: None,
                author: bead.created_by.clone(),
                // An empty assignee is nobody.
                assignees: bead
                    .assignee
                    .iter()
                    .filter(|a| !a.trim().is_empty())
                    .cloned()
                    .collect(),
                labels: bead.labels.clone(),
                created: bead.created_at.clone(),
                updated: bead.updated_at.clone(),
                closed: bead.closed_at.clone(),
                started: bead.started_at.clone(),
                until: bead.defer_until.clone(),
                body,
                parts,
                comment_count: bead.comment_count,
                family: Family {
                    parent: bead.parent.as_deref().map(reference),
                    ..families.remove(bead.id.as_str()).unwrap_or_default()
                },
            }
        })
        .collect();
    items.sort_by(|a, b| b.updated.cmp(&a.updated));
    Ok(items)
}

/// One of a family's lists of items.
type Side = fn(&mut Family) -> &mut Vec<String>;

fn push_once(list: &mut Vec<String>, reference: String) {
    if !list.contains(&reference) {
        list.push(reference);
    }
}

/// The description, then the other written fields under headings, and where
/// each stands in it.
fn body(bead: &RawBead) -> (String, Vec<(TextPart, Range<usize>)>) {
    let mut body = bead.description.trim().to_owned();
    let mut parts = Vec::new();
    if !body.is_empty() {
        parts.push((TextPart::Description, 0..body.len()));
    }
    for (part, heading, text) in [
        (TextPart::Design, "Design", &bead.design),
        (
            TextPart::Acceptance,
            "Acceptance criteria",
            &bead.acceptance_criteria,
        ),
        (TextPart::Notes, "Notes", &bead.notes),
        (TextPart::Reason, "Close reason", &bead.close_reason),
    ] {
        if let Some(text) = text.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            if !body.is_empty() {
                body.push_str("\n\n");
            }
            body.push_str(&format!("## {heading}\n\n"));
            parts.push((part, body.len()..body.len() + text.len()));
            body.push_str(text);
        }
    }
    (body, parts)
}

#[derive(Deserialize)]
struct RawBead {
    id: String,
    title: String,
    status: String,
    #[serde(default)]
    priority: Option<u8>,
    #[serde(default)]
    issue_type: Option<String>,
    #[serde(default)]
    created_by: Option<String>,
    #[serde(default)]
    assignee: Option<String>,
    #[serde(default)]
    labels: Vec<String>,
    created_at: String,
    updated_at: String,
    #[serde(default)]
    closed_at: Option<String>,
    #[serde(default)]
    started_at: Option<String>,
    #[serde(default)]
    defer_until: Option<String>,
    #[serde(default)]
    description: String,
    #[serde(default)]
    design: Option<String>,
    #[serde(default)]
    acceptance_criteria: Option<String>,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    close_reason: Option<String>,
    #[serde(default)]
    comment_count: u32,
    #[serde(default)]
    parent: Option<String>,
    #[serde(default)]
    dependencies: Vec<RawDependency>,
}

#[derive(Deserialize)]
struct RawDependency {
    depends_on_id: String,
    #[serde(rename = "type")]
    kind: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("../../tests/fixtures/work/beads.json");

    fn at(id: &str) -> String {
        format!("bead:n1:/srv/tst#{id}")
    }

    #[test]
    fn reads_every_bead_with_its_family() {
        let items = parse(FIXTURE, "n1", "/srv/tst").unwrap();
        let ids: Vec<_> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids.len(), 4);
        let find = |id: &str| items.iter().find(|i| i.id == id).unwrap();
        let epic = find("tst-qq9");
        assert_eq!(epic.reference, at("tst-qq9"));
        assert_eq!(epic.kind.as_deref(), Some("epic"));
        assert_eq!(epic.family.children, vec![at("tst-qq9.1"), at("tst-qq9.2")]);
        let reading = find("tst-qq9.1");
        assert_eq!(reading.status, "in_progress");
        assert_eq!(reading.assignees, vec!["agent-one"]);
        assert_eq!(reading.labels, vec!["beads", "work"]);
        assert_eq!(
            reading.family.parent.as_deref(),
            Some(at("tst-qq9").as_str())
        );
        assert_eq!(reading.family.blocking, vec![at("tst-qq9.2")]);
        let failed = find("tst-qq9.2");
        // A blocker in another store stays a bare id, placed by its prefix.
        assert_eq!(
            failed.family.blockers,
            vec![at("tst-qq9.1"), "ctx-5t7".into()]
        );
        let old = find("tst-1mt");
        assert_eq!(old.status, "closed");
        assert!(old.closed.is_some());
        assert!(
            old.body
                .ends_with("## Close reason\n\nSuperseded by the seam")
        );
        assert_eq!(old.written(TextPart::Reason), "Superseded by the seam");
        assert_eq!(old.written(TextPart::Notes), "");
        assert!(old.body.starts_with(old.written(TextPart::Description)));
        assert!(
            items.windows(2).all(|w| w[0].updated >= w[1].updated),
            "newest first"
        );
    }

    #[test]
    fn every_link_shows_at_both_ends() {
        let bead = |id: &str, links: &[(&str, &str)]| {
            serde_json::json!({
                "id": id, "title": id, "status": "open",
                "created_at": "", "updated_at": "",
                "dependencies": links.iter().map(|(to, kind)| serde_json::json!({
                    "issue_id": id, "depends_on_id": to, "type": kind,
                })).collect::<Vec<_>>(),
            })
        };
        let json = serde_json::json!([
            bead("t-old", &[("t-new", "supersedes")]),
            bead("t-dup", &[("t-new", "duplicates"), ("t-new", "related")]),
            bead(
                "t-new",
                &[("t-dup", "relates-to"), ("t-old", "discovered-from")]
            ),
        ]);
        let items = parse(&json.to_string(), "n1", "/srv/tst").unwrap();
        let family = |id: &str| items.iter().find(|i| i.id == id).unwrap().family.clone();
        let new = family("t-new");
        assert_eq!(new.supersedes, [at("t-old")]);
        assert_eq!(new.duplicated_by, [at("t-dup")]);
        assert_eq!(new.related, [at("t-dup")], "kept at both ends, shown once");
        assert_eq!(new.discovered_from, [at("t-old")]);
        let old = family("t-old");
        assert_eq!(old.superseded_by, [at("t-new")]);
        assert_eq!(old.discovered, [at("t-new")]);
        let dup = family("t-dup");
        assert_eq!(dup.duplicates, [at("t-new")]);
        assert_eq!(dup.related, [at("t-new")]);
        assert_eq!(new.members().len(), 2, "each member once");
    }

    #[test]
    fn a_wrong_answer_is_an_error_not_an_empty_store() {
        assert!(parse("{\"error\":\"x\"}", "n", "/x").is_err());
        assert!(parse("", "n", "/x").is_err());
    }
}
