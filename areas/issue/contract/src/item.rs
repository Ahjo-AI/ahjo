//! One work item in the shape every tracker shares: what Relays, Send,
//! MCP and terminal links read through the issue reader, and what a
//! Beads store's view lists.

use serde::{Deserialize, Serialize};

/// A Bead or a GitHub issue.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct Item {
    // docs/work.md, References.
    /// The canonical reference.
    pub reference: String,
    /// The id within its tracker: `ctx-12`, or the issue's number.
    pub id: String,
    pub title: String,
    /// The tracker's own status: Beads' `open`, `in_progress`, `blocked`,
    /// `deferred`, `closed` and any custom one; GitHub's `open` or `closed`.
    pub status: String,
    /// Beads' issue type, such as `task` or `epic`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Beads' priority, 0 the highest.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    pub assignees: Vec<String>,
    pub labels: Vec<String>,
    pub created: String,
    pub updated: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closed: Option<String>,
    // Plain comments: every tool that answers an issue carries these docs.
    // When a Bead was last started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<String>,
    // The date a Bead is put off to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
    /// Markdown: the description, then a Bead's design, acceptance criteria,
    /// notes and close reason under their own headings.
    pub body: String,
    pub family: Family,
}

/// The items an item is linked with, by canonical reference; a Bead in
/// another store by its bare id.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Family {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    pub children: Vec<String>,
    /// What must finish before this can.
    pub blockers: Vec<String>,
    /// What waits on this.
    pub blocking: Vec<String>,
    /// Pull requests that close this issue when merged.
    pub pulls: Vec<String>,
    /// See also, either way.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related: Vec<String>,
    /// What this replaces.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supersedes: Vec<String>,
    /// What replaces this.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub superseded_by: Vec<String>,
    /// What this repeats.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub duplicates: Vec<String>,
    /// What repeats this.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub duplicated_by: Vec<String>,
    /// What this was found while working on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub discovered_from: Vec<String>,
    /// What was found while working on this.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub discovered: Vec<String>,
}

impl Family {
    /// Every item named, each once, in field order.
    pub fn members(&self) -> Vec<&String> {
        let mut all: Vec<&String> = Vec::new();
        for member in self
            .parent
            .iter()
            .chain(&self.children)
            .chain(&self.blockers)
            .chain(&self.blocking)
            .chain(&self.related)
            .chain(&self.supersedes)
            .chain(&self.superseded_by)
            .chain(&self.duplicates)
            .chain(&self.duplicated_by)
            .chain(&self.discovered_from)
            .chain(&self.discovered)
        {
            if !all.contains(&member) {
                all.push(member);
            }
        }
        all
    }
}

impl Item {
    /// The one line that names the item to an agent, as CHROTE's Send
    /// writes it: `bead <id>: <title>`, with the store's folder after the id
    /// when `store` is given because the id alone does not place it, or
    /// `issue <owner>/<repo>#<n>: <title>`.
    pub fn reference_line(&self, store: Option<&str>) -> String {
        let name = match ahjo_issue_ref::parse_resolved(&self.reference) {
            Ok(r @ ahjo_issue_ref::IssueRef::Issue { .. }) => format!("issue {}", r.short()),
            _ => match store {
                Some(folder) => format!("bead {} ({folder})", self.id),
                None => format!("bead {}", self.id),
            },
        };
        match self.title.trim() {
            "" => name,
            title => format!("{name}: {title}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_an_item_as_chrote_sends_it() {
        let bead = Item {
            reference: "bead:n:/srv/x#x-1".into(),
            id: "x-1".into(),
            title: " Read stores ".into(),
            ..Item::default()
        };
        assert_eq!(bead.reference_line(None), "bead x-1: Read stores");
        assert_eq!(
            bead.reference_line(Some("/srv/x")),
            "bead x-1 (/srv/x): Read stores"
        );
        let issue = Item {
            reference: "gh:a/b#3".into(),
            id: "3".into(),
            ..Item::default()
        };
        assert_eq!(issue.reference_line(None), "issue a/b#3");
    }
}
