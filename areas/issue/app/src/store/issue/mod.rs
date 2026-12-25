//! The Issue page's rules: every item across the node's projects, the
//! links between them across stores, and what the page lists of them
//! ([`outline`]). Plain data, tested without a window; the snapshot comes
//! from the node's Issue channel.

pub mod links;
pub mod outline;
pub mod prose;
pub mod timeline;
pub mod when;

#[cfg(test)]
pub mod tests;

pub use links::Links;

use ahjo_issue_contract::text::haystack;
use ahjo_issue_contract::{Family, ProjectView as Project, Snapshot};
use std::collections::HashMap;

/// The status partition, in the order a sort ranks it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Status {
    Open,
    InProgress,
    Blocked,
    Deferred,
    Closed,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Open => "open",
            Status::InProgress => "in progress",
            Status::Blocked => "blocked",
            Status::Deferred => "deferred",
            Status::Closed => "closed",
        }
    }

    /// A tracker's own status, partitioned. A custom Beads status reads as
    /// open; GitHub's draft as open and merged as closed.
    fn of(raw: &str) -> Status {
        match raw {
            "in_progress" => Status::InProgress,
            "blocked" => Status::Blocked,
            "deferred" => Status::Deferred,
            "closed" | "merged" => Status::Closed,
            _ => Status::Open,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tracker {
    Beads,
    Github,
}

/// One configured project as last read, and how that went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectInfo {
    pub tracker: Tracker,
    /// What the page calls it: a store's prefix (with its folder when two
    /// share it), a repository's `owner/name`.
    pub label: String,
    /// A store's folder; a repository's name.
    pub path: String,
    pub checkout: Option<String>,
    pub url: Option<String>,
    /// Milliseconds since the epoch of the last read that worked.
    pub synced: Option<u64>,
    pub error: Option<String>,
    /// Why the node cannot see the store change.
    pub unwatched: Option<String>,
    /// A read has worked: its rows are on the board.
    pub read: bool,
    pub total: usize,
}

/// A pull request's own facts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PullFacts {
    pub head: String,
    pub base: String,
    pub additions: u32,
    pub deletions: u32,
    pub closes: Vec<u32>,
    pub checks: Option<ahjo_issue_contract::Checks>,
}

/// One item: a Bead, an issue or a pull request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub project: usize,
    /// The canonical reference (docs/work.md, References).
    pub reference: String,
    /// `ctx-12`, or `#12` for GitHub.
    pub id: String,
    pub number: Option<u32>,
    /// A Bead's type; `issue` or `pull` for GitHub.
    pub kind: String,
    pub title: String,
    /// The tracker's own words.
    pub raw_status: String,
    pub status: Status,
    pub priority: Option<u8>,
    pub url: Option<String>,
    pub author: Option<String>,
    pub assignees: Vec<String>,
    pub labels: Vec<String>,
    pub created: Option<u64>,
    pub updated: Option<u64>,
    pub closed: Option<u64>,
    /// A Bead's own date to wait for, as its store writes it.
    pub until: Option<String>,
    pub body: String,
    /// How many comments a Bead has.
    pub comments: u32,
    pub family: Family,
    /// An issue's pull requests, by number.
    pub pulls: Vec<u32>,
    pub pull: Option<PullFacts>,
    haystack: String,
}

impl Row {
    /// The id as written to be found again: a Bead's own, an issue's with
    /// its repository (`o/r#12`), as Copy id puts it on the clipboard.
    pub fn written_id(&self, board: &Board) -> String {
        match board.projects[self.project].tracker {
            Tracker::Beads => self.id.clone(),
            Tracker::Github => format!("{}{}", board.projects[self.project].path, self.id),
        }
    }

    /// The line that hands the item to an agent (docs/work.md, Name).
    pub fn line(&self, board: &Board) -> String {
        let p = &board.projects[self.project];
        match p.tracker {
            Tracker::Beads => {
                // The receiver runs bd in the folder; the id alone would not
                // say which store when another has its prefix or holds it.
                let elsewhere = board.holders(&self.id).len() > 1;
                if board.shared_prefix(self.project) || elsewhere {
                    format!("bead {} ({}): {}", self.id, p.path, self.title)
                } else {
                    format!("bead {}: {}", self.id, self.title)
                }
            }
            Tracker::Github => {
                let what = if self.pull.is_some() { "pull" } else { "issue" };
                format!("{what} {}{}: {}", p.path, self.id, self.title)
            }
        }
    }
}

/// Every project and every row, as the node last said.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Board {
    pub projects: Vec<ProjectInfo>,
    pub rows: Vec<Row>,
    /// The links between rows, across stores.
    pub links: Links,
    /// Row index by reference, and by bare Bead id where it is unique.
    by_ref: HashMap<String, usize>,
    /// Bead rows by (project, id), and every Bead row holding an id.
    by_store: HashMap<(usize, String), usize>,
    by_id: HashMap<String, Vec<usize>>,
}

fn prefix(id: &str) -> &str {
    id.rsplit_once('-').map_or(id, |(p, _)| p)
}

/// What the app calls a project listed by `issue_list`, which does not say
/// its tracker: a repository (its items' ids carry `#`, or its path is a
/// bare `owner/name`) by its path, else as [`store_label`] names a store.
pub fn label(path: &str, ids: &[&str]) -> String {
    let repository = ids.iter().any(|id| id.contains('#'))
        || (!path.starts_with('/') && !path.contains('\\') && path.matches('/').count() == 1);
    match repository {
        true => path.to_owned(),
        false => store_label(path, ids),
    }
}

/// What the app calls a Beads store: the prefix most of its ids carry (a
/// Bead moved in from another store keeps its own), else its folder's name.
pub fn store_label(folder: &str, ids: &[&str]) -> String {
    let mut n: HashMap<&str, usize> = HashMap::new();
    for id in ids {
        *n.entry(prefix(id)).or_default() += 1;
    }
    n.into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(a.0)))
        .map_or_else(|| base_name(folder).to_string(), |(p, _)| p.to_string())
}

/// A project as a chooser lists it.
pub struct Choosable<'a> {
    pub label: &'a str,
    pub path: &'a str,
    pub open: usize,
}

/// The projects `needle` names (by name or folder, a slipped letter
/// forgiven), the best match first, then most open work, then by name:
/// the order every project chooser lists them in.
pub fn ranked(needle: &str, projects: &[Choosable]) -> Vec<usize> {
    let mut found = ahjo_app_kit::text::fuzzy::filter(needle, projects, |p| vec![p.label, p.path]);
    found.sort_by(|a, b| {
        let (pa, pb) = (&projects[a.index], &projects[b.index]);
        b.score
            .cmp(&a.score)
            .then_with(|| pb.open.cmp(&pa.open))
            .then_with(|| pa.label.cmp(pb.label))
    });
    found.into_iter().map(|f| f.index).collect()
}

fn base_name(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
}

impl Board {
    /// The board of a snapshot.
    pub fn from_snapshot(s: &Snapshot) -> Board {
        let mut b = Board::default();
        for (pi, p) in s.projects.iter().enumerate() {
            match p {
                Project::Beads(st) => {
                    let items = st.items.clone().unwrap_or_default();
                    let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
                    let label = store_label(&st.folder, &ids);
                    b.projects.push(ProjectInfo {
                        tracker: Tracker::Beads,
                        label,
                        path: st.folder.clone(),
                        checkout: Some(st.folder.clone()),
                        url: None,
                        synced: st.synced,
                        error: st.error.clone(),
                        unwatched: st.unwatched.clone(),
                        read: st.items.is_some(),
                        total: items.len(),
                    });
                    for i in items {
                        b.rows.push(Row {
                            project: pi,
                            haystack: haystack(&i.id, &i.title, &i.body, &i.labels),
                            reference: i.reference,
                            id: i.id,
                            number: None,
                            kind: i.kind.unwrap_or_else(|| "task".into()),
                            title: i.title,
                            status: Status::of(&i.status),
                            raw_status: i.status,
                            priority: i.priority,
                            url: i.url,
                            author: i.author,
                            assignees: i.assignees,
                            labels: i.labels,
                            created: when::parse(&i.created),
                            updated: when::parse(&i.updated),
                            closed: i.closed.as_deref().and_then(when::parse),
                            until: i.until,
                            body: i.body,
                            comments: i.comment_count,
                            family: i.family,
                            pulls: vec![],
                            pull: None,
                        });
                    }
                }
                Project::Github(r) => {
                    let issues = r
                        .issues
                        .as_ref()
                        .map(|w| w.issues.clone())
                        .unwrap_or_default();
                    let pulls = r
                        .issues
                        .as_ref()
                        .map(|w| w.pulls.clone())
                        .unwrap_or_default();
                    b.projects.push(ProjectInfo {
                        tracker: Tracker::Github,
                        label: r.name.clone(),
                        path: r.name.clone(),
                        checkout: r.checkout.clone(),
                        url: r.issues.as_ref().map(|w| w.url.clone()),
                        synced: r.synced,
                        error: r.error.clone(),
                        unwatched: None,
                        read: r.issues.is_some(),
                        total: issues.len() + pulls.len(),
                    });
                    let reference =
                        |n: u32| ahjo_issue_contract::text::github_reference(&r.name, n);
                    for i in issues {
                        let n = i.number;
                        b.rows.push(Row {
                            project: pi,
                            haystack: haystack(&format!("#{n}"), &i.title, &i.body, &i.labels),
                            reference: reference(n),
                            id: format!("#{n}"),
                            number: Some(n),
                            kind: "issue".into(),
                            status: Status::of(match i.state {
                                ahjo_issue_contract::IssueState::Open => "open",
                                ahjo_issue_contract::IssueState::Closed => "closed",
                            }),
                            raw_status: match i.state {
                                ahjo_issue_contract::IssueState::Open => "open",
                                ahjo_issue_contract::IssueState::Closed => "closed",
                            }
                            .into(),
                            title: i.title,
                            priority: None,
                            url: Some(i.url),
                            author: i.author,
                            assignees: i.assignees,
                            labels: i.labels,
                            created: when::parse(&i.created),
                            updated: when::parse(&i.updated),
                            closed: None,
                            until: None,
                            body: i.body,
                            comments: 0,
                            family: Family {
                                pulls: i.pulls.iter().map(|p| reference(*p)).collect(),
                                ..Family::default()
                            },
                            pulls: i.pulls,
                            pull: None,
                        });
                    }
                    for p in pulls {
                        let n = p.number;
                        b.rows.push(Row {
                            project: pi,
                            haystack: haystack(&format!("#{n}"), &p.title, &p.body, &p.labels),
                            reference: reference(n),
                            id: format!("#{n}"),
                            number: Some(n),
                            kind: "pull".into(),
                            status: Status::of(match p.state {
                                ahjo_issue_contract::PullState::Open => "open",
                                ahjo_issue_contract::PullState::Draft => "draft",
                                ahjo_issue_contract::PullState::Merged => "merged",
                                ahjo_issue_contract::PullState::Closed => "closed",
                            }),
                            raw_status: match p.state {
                                ahjo_issue_contract::PullState::Open => "open",
                                ahjo_issue_contract::PullState::Draft => "draft",
                                ahjo_issue_contract::PullState::Merged => "merged",
                                ahjo_issue_contract::PullState::Closed => "closed",
                            }
                            .into(),
                            title: p.title,
                            priority: None,
                            url: Some(p.url),
                            author: p.author,
                            assignees: p.assignees,
                            labels: p.labels,
                            created: when::parse(&p.created),
                            updated: when::parse(&p.updated),
                            closed: None,
                            until: None,
                            body: p.body,
                            comments: 0,
                            family: Family {
                                blocking: p.closes.iter().map(|c| reference(*c)).collect(),
                                ..Family::default()
                            },
                            pulls: vec![],
                            pull: Some(PullFacts {
                                head: p.head,
                                base: p.base,
                                additions: p.additions,
                                deletions: p.deletions,
                                closes: p.closes,
                                checks: p.checks,
                            }),
                        });
                    }
                }
            }
        }
        b.name_shared_prefixes();
        b.index();
        b.links = Links::of(&b);
        b.block();
        b
    }

    /// A board for one item read on demand, with the projects that hold
    /// the rows its family names. The item read wins over an older copy.
    pub fn from_item(item: ahjo_issue_contract::Item, projects: &[Project]) -> Board {
        let reference = item.reference.clone();
        let github = reference
            .strip_prefix("gh:")
            .and_then(|r| r.rsplit_once('#'))
            .map(|(r, _)| r.to_owned());
        let folder = reference
            .strip_prefix("bead:")
            .and_then(|r| r.split_once(':'))
            .and_then(|(_, r)| r.rsplit_once('#'))
            .map(|(f, _)| f.to_owned())
            .unwrap_or_default();
        let snapshot = Snapshot {
            refreshed: 0,
            waits_on_user: None,
            projects: vec![Project::Beads(ahjo_issue_contract::StoreView {
                folder,
                items: Some(vec![item]),
                ..Default::default()
            })],
        };
        let mut board = Board::from_snapshot(&snapshot);
        if let Some(repo) = github {
            let project = &mut board.projects[0];
            project.tracker = Tracker::Github;
            project.label = repo.clone();
            project.path = repo.clone();
            project.checkout = projects.iter().find_map(|p| match p {
                Project::Github(r) if r.name.eq_ignore_ascii_case(&repo) => r.checkout.clone(),
                _ => None,
            });
            project.url = Some(format!("https://github.com/{repo}"));
            let row = &mut board.rows[0];
            row.id = format!("#{}", row.id.trim_start_matches('#'));
            row.kind = "issue".into();
            board.index();
        }
        let listed = Board::from_snapshot(&Snapshot {
            refreshed: 0,
            waits_on_user: None,
            projects: projects.to_vec(),
        });
        let mut project_map = Vec::with_capacity(listed.projects.len());
        for project in listed.projects {
            if project.tracker == board.projects[0].tracker
                && project.path == board.projects[0].path
            {
                project_map.push(0);
            } else {
                project_map.push(board.projects.len());
                board.projects.push(project);
            }
        }
        for mut row in listed.rows {
            if row.reference != reference || row.pull.is_some() {
                row.project = project_map[row.project];
                board.rows.push(row);
            }
        }
        board.name_shared_prefixes();
        board.index();
        board.links = Links::of(&board);
        // The one-item board provisionally marked unknown blockers as
        // unfinished. Recompute from the trackers once their rows arrive.
        for row in &mut board.rows {
            row.status = Status::of(&row.raw_status);
        }
        board.block();
        board
    }

    /// Two stores with one prefix read as `prefix (folder)`.
    fn name_shared_prefixes(&mut self) {
        let mut seen: HashMap<String, usize> = HashMap::new();
        for p in &self.projects {
            if p.tracker == Tracker::Beads {
                *seen.entry(p.label.clone()).or_default() += 1;
            }
        }
        for p in &mut self.projects {
            if p.tracker == Tracker::Beads && seen[&p.label] > 1 {
                p.label = format!("{} ({})", p.label, base_name(&p.path));
            }
        }
    }

    fn shared_prefix(&self, project: usize) -> bool {
        self.projects[project].label.ends_with(')')
    }

    fn index(&mut self) {
        let mut bare: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, r) in self.rows.iter().enumerate() {
            // An issue and a pull request share GitHub's numbers; the issue
            // keeps the reference, the pull is found by its own.
            self.by_ref.entry(r.reference.clone()).or_insert(i);
            if self.projects[r.project].tracker == Tracker::Beads {
                bare.entry(r.id.clone()).or_default().push(i);
                self.by_store.insert((r.project, r.id.clone()), i);
            }
        }
        self.by_id = bare.clone();
        for (id, rows) in bare {
            if rows.len() == 1 {
                self.by_ref.entry(id).or_insert(rows[0]);
            }
        }
    }

    /// A Bead not finished or under way is blocked while any blocker, in
    /// any store, is unfinished; a blocker no store holds is unfinished
    /// (CHROTE's status partition). An issue is never blocked by its pull
    /// requests.
    fn block(&mut self) {
        let blocked: Vec<usize> = (0..self.rows.len())
            .filter(|&i| {
                let r = &self.rows[i];
                self.projects[r.project].tracker == Tracker::Beads
                    && matches!(r.status, Status::Open | Status::Deferred)
                    && (!self.links.unresolved[i].is_empty()
                        || self.links.blockers[i]
                            .iter()
                            .any(|&j| self.rows[j].status != Status::Closed))
            })
            .collect();
        for i in blocked {
            self.rows[i].status = Status::Blocked;
        }
    }

    /// The row a Bead id names from `project`: its own store's first, else
    /// the one row anywhere that holds it.
    pub fn find_from(&self, id: &str, project: usize) -> Option<usize> {
        if let Some(&i) = self.by_store.get(&(project, id.to_string())) {
            return Some(i);
        }
        match self.holders(id) {
            [one] => Some(*one),
            _ => None,
        }
    }

    /// Every Bead row holding `id`, in any store.
    pub fn holders(&self, id: &str) -> &[usize] {
        self.by_id.get(id).map_or(&[], Vec::as_slice)
    }

    /// The row a family reference names, if the node read it.
    pub fn find(&self, reference: &str) -> Option<usize> {
        self.by_ref.get(reference).copied()
    }

    /// A pull request of `project` by its number.
    pub fn pull(&self, project: usize, number: u32) -> Option<usize> {
        self.rows
            .iter()
            .position(|r| r.project == project && r.number == Some(number) && r.pull.is_some())
    }

    /// The row with this key (reference, and pull or not).
    pub fn position(&self, key: &RowKey) -> Option<usize> {
        self.rows
            .iter()
            .position(|r| r.reference == key.reference && r.pull.is_some() == key.pull)
    }
}

/// What a selection holds on to across snapshots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowKey {
    pub reference: String,
    pub pull: bool,
}

impl RowKey {
    pub fn of(r: &Row) -> RowKey {
        RowKey {
            reference: r.reference.clone(),
            pull: r.pull.is_some(),
        }
    }
}
