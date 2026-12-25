//! Issues's tracker readers, commands and watched snapshot channel, and
//! reference resolution for other areas ([`ahjo_issue_contract::Resolver`]).
//!
//! Its config section, `[issue]`, names what it reads: each project's Beads
//! store by the folder holding `.beads`, and each GitHub repository with
//! where it is checked out on this node, if it is:
//!
//! ```toml
//! [issue]
//! projects = ["beads /srv/games/korpi", "beads ~/notes"]
//! repositories = ["github owner/name /srv/name"]
//! waits_on_user = "needs-user"  # the label of work that waits on the user;
//!                               # this one when not named
//! ```
mod end;
mod issues;
mod live;
mod page;
mod reports;
mod summary;

use ahjo_core::{Error, NodeId};
use ahjo_issue_contract::commands::*;
use ahjo_issue_contract::{Found, Item, List, Resolver, Resolving};
use ahjo_node_kit::mcp;
use ahjo_node_kit::{Area, BoxFuture, Built, Channel, Client, Command, Effect, Listing, Setup};
use anyhow::Result;
pub use issues::{Bd, Gh};
use issues::{Config, Issues};
use serde::Deserialize;
use std::sync::Arc;
use std::time::Duration;

pub const LISTING: Listing = Listing {
    name: "issue",
    kinds: ahjo_issue_contract::KINDS,
    commands: ahjo_issue_contract::commands::NAMES,
    build: &build,
};

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Section {
    /// The projects' Beads stores: `beads <folder>` lines.
    projects: Vec<String>,
    /// GitHub repositories: `github <owner>/<name> [checkout folder]` lines.
    repositories: Vec<String>,
    /// The label of a Bead that waits on the user, where it is not
    /// [`ahjo_issue_contract::WAITS_ON_USER`].
    waits_on_user: Option<String>,
}

pub fn build(setup: &Setup) -> Result<Built> {
    build_with(setup, Bd::default(), Gh::default())
}

/// Build with tracker programs supplied by a test or embedding node.
pub fn build_with(setup: &Setup, bd: Bd, gh: Gh) -> Result<Built> {
    let section: Section = setup.config.section("issue")?;
    let config = Config::parse(&section.projects, &section.repositories)?
        .with_waits_on_user(section.waits_on_user)?;
    let reads = migrate_reads(&setup.dir)?;
    let work = Issues::keeping(config, setup.node.id.as_str(), gh, bd, Some(reads));
    setup
        .provided
        .provide::<dyn Resolver>(Arc::new(Provided(work.clone())))?;
    Built::now(WorkArea {
        work,
        node: setup.node.id.clone(),
        reports: reports::Reports::new(setup.dir.join("reports")),
        commands: setup.commands.clone(),
    })
}

/// Preserve existing cache files if a previous startup already made the new directory.
fn migrate_reads(dir: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    let old = dir.join("work-reads");
    let new = dir.join("issue-reads");
    if old.is_dir() {
        if !new.exists() {
            std::fs::rename(&old, &new)?;
        } else {
            for entry in std::fs::read_dir(&old)? {
                let entry = entry?;
                if entry.file_type()?.is_file() {
                    let destination = new.join(entry.file_name());
                    match std::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(destination)
                    {
                        Ok(mut output) => {
                            std::io::copy(&mut std::fs::File::open(entry.path())?, &mut output)?;
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                        Err(error) => return Err(error),
                    }
                }
            }
        }
    }
    Ok(new)
}

/// Issues as other areas reach it ([`ahjo_issue_contract::Resolver`]).
struct Provided(Issues);

impl Resolver for Provided {
    fn resolve<'a>(&'a self, written: &'a str) -> Resolving<'a> {
        Box::pin(async move {
            self.0
                .resolve(written)
                .await
                .map_err(|error| Error::new(ahjo_issue_contract::BAD_REQUEST, format!("{error:#}")))
        })
    }

    fn existing<'a>(&'a self, written: &'a str) -> Resolving<'a, Found> {
        Box::pin(async move {
            let reference = self.resolve(written).await?;
            let item = (self.0.item(&reference).await).map_err(|error| {
                Error::new(ahjo_issue_contract::NOT_FOUND, format!("{error:#}"))
            })?;
            Ok(Found {
                reference,
                title: item.title,
            })
        })
    }
}

struct WorkArea {
    commands: ahjo_node_kit::Commands,
    work: Issues,
    node: NodeId,
    reports: reports::Reports,
}

/// Files `report` as an issue in `project` and records where it went.
async fn file_report(
    work: &Issues,
    reports: &reports::Reports,
    report: Report,
    project: String,
) -> Result<Report, Error> {
    let (title, mut description) = reports::issue(&report);
    let kind = report.kind.unwrap_or_default();
    // A GitHub issue has no type of its own to set: its text says it.
    if report.kind.is_some() && work.is_on_github(&project)? {
        description.push_str(&format!("\n\nType: {}", kind.as_str()));
    }
    let request = ahjo_issue_contract::Create {
        project: project.clone(),
        title,
        description,
        kind: kind.as_str().into(),
        acceptance: None,
        notes: None,
        design: None,
    };
    let reference = work.create(&request).await.map_err(|error| {
        if error.code != ahjo_issue_contract::CHANGE_UNKNOWN {
            return error;
        }
        Error::new(
            error.code,
            format!(
                "the Beads store in {project} is busy and did not say whether it made the issue. \
                 The report is kept as {}. Look for \"{}\" there in a minute; if it is missing, \
                 file the kept report with report_move, not a new one",
                report.id, request.title
            ),
        )
    })?;
    reports.filed(&report.id, &project, &reference)
}
impl Area for WorkArea {
    fn commands(&self) -> Vec<Command> {
        let (work, node) = (self.work.clone(), self.node.to_string());
        let commands = self.commands.clone();
        let list = Command::for_request(Effect::Reads, move |args: ListIssues| {
            let (work, node, commands) = (work.clone(), node.clone(), commands.clone());
            async move {
                let limit = page::limit(args.limit)?;
                let only = match &args.project {
                    Some(written) => Some(work.project(written)?.name().to_owned()),
                    None => None,
                };
                let read = async {
                    let (reading, live) =
                        tokio::join!(work.reading(args.cursor.is_some()), live::read(&commands));
                    let issues::Reading {
                        snapshot,
                        mut earlier,
                    } = reading;
                    let mut list = List::keeping(&snapshot, |_, status| match &args.status {
                        Some(wanted) => status == wanted,
                        None => args.all || !matches!(status, "closed" | "merged"),
                    });
                    if let Some(only) = &only {
                        list.projects.retain(|listed| &listed.project == only);
                        earlier.retain(|project| project == only);
                    }
                    if let Some(who) = &args.assignee {
                        for listed in &mut list.projects {
                            listed.items.retain(|line| match who.as_str() {
                                "" => line.assignees.is_empty(),
                                who => line.assignees.iter().any(|a| a == who),
                            });
                        }
                    }
                    let next_cursor =
                        page::page(&mut list.projects, limit, args.cursor.as_deref())?;
                    list.stand(&snapshot, &live, jiff::Timestamp::now());
                    let none = list.projects.is_empty().then(|| {
                        format!(
                            "this node reads no projects; to read one, {}",
                            issues::ADDING
                        )
                    });
                    Ok(IssuesListed {
                        node,
                        projects: list.projects,
                        earlier,
                        none,
                        next_cursor,
                    })
                };
                tokio::time::timeout(Duration::from_secs(30), read)
                    .await
                    .map_err(|_| Error::new("tracker_error", "the projects were not read in 30 s: a Beads store is busy or GitHub is slow; try again in a minute"))?
            }
        });
        let (work, node) = (self.work.clone(), self.node.to_string());
        let search = Command::for_request(Effect::Reads, move |args: SearchIssues| {
            let (work, node) = (work.clone(), node.clone());
            async move {
                let is_summary = mcp::summary(args.full);
                let usual = if is_summary && args.limit.is_none() {
                    Some(summary::MATCHES)
                } else {
                    args.limit
                };
                let limit = page::limit(usual)?;
                let terms = ahjo_issue_contract::text::terms(&args.query);
                let read = async {
                    let issues::Reading { snapshot, earlier } =
                        work.reading(args.cursor.is_some()).await;
                    let found = snapshot.matching(&terms);
                    let mut list = List::keeping(&snapshot, |reference, _| {
                        found.iter().any(|f| f == reference)
                    });
                    let next_cursor =
                        page::page(&mut list.projects, limit, args.cursor.as_deref())?;
                    let total = list.projects.iter().map(|listed| listed.total).sum();
                    let mut items: Vec<IssueMatch> = list
                        .projects
                        .into_iter()
                        .flat_map(|listed| {
                            listed.items.into_iter().map(move |item| IssueMatch {
                                project: listed.project.clone(),
                                item,
                            })
                        })
                        .collect();
                    let shortened = if is_summary {
                        summary::matches(&mut items, next_cursor.is_some())
                    } else {
                        None
                    };
                    Ok(IssuesFound {
                        node,
                        items,
                        earlier,
                        total,
                        next_cursor,
                        shortened,
                    })
                };
                tokio::time::timeout(Duration::from_secs(30), read)
                    .await
                    .map_err(|_| Error::new("tracker_error", "the projects were not read in 30 s: a Beads store is busy or GitHub is slow; try again in a minute"))?
            }
        });
        let (work, node) = (self.work.clone(), self.node.to_string());
        let commands = self.commands.clone();
        let show = Command::for_request(Effect::Reads, move |args: ShowIssue| {
            let (work, node, commands) = (work.clone(), node.clone(), commands.clone());
            async move {
                // Only a summary has a limit, so naming one asks for it.
                let is_summary = mcp::summary(args.full.or(args.limit.map(|_| false)));
                let limit = args.limit.map(|n| page::limit(Some(n))).transpose()?;
                let reference = work.place(&args.reference).await?;
                let (item, live) = tokio::join!(work.read(&reference), live::read(&commands));
                let item = item?;
                // bd takes as long to read them as to read the store, and
                // the store has their count.
                let comments = if is_summary && limit.is_none() {
                    (Vec::new(), item.comment_count as usize)
                } else {
                    work.comments(&item).await?
                };
                let shown = shown(&work, node, item, comments).await;
                let standing = work.standing(&shown.item, &live);
                let stands = IssueStands { shown, standing };
                Ok(if is_summary {
                    IssueAnswer::Summary(Box::new(summary::issue(stands, limit)))
                } else {
                    IssueAnswer::Full(Box::new(stands))
                })
            }
        });
        let (work, node) = (self.work.clone(), self.node.to_string());
        let edit = Command::for_request(Effect::Sets, move |args: EditIssue| {
            let (work, node) = (work.clone(), node.clone());
            async move {
                let item = work.edit(&args).await?;
                let change = summary::Change {
                    edited: edited(&args),
                    ..Default::default()
                };
                shown_changed(&work, node, item, args.full, change).await
            }
        });
        let (work, node) = (self.work.clone(), self.node.to_string());
        let claim = Command::for_request(Effect::Sets, move |args: ClaimIssue| {
            let (work, node) = (work.clone(), node.clone());
            async move {
                let item = work
                    .claim(&args.reference, args.assignee.as_deref())
                    .await?;
                shown_changed(&work, node, item, args.full, Default::default()).await
            }
        });
        let (work, node) = (self.work.clone(), self.node.to_string());
        let release = Command::for_request(Effect::Sets, move |args: ReleaseIssue| {
            let (work, node) = (work.clone(), node.clone());
            async move {
                let item = work.release(&args.reference).await?;
                shown_changed(&work, node, item, args.full, Default::default()).await
            }
        });
        let (work, node) = (self.work.clone(), self.node.to_string());
        let commands = self.commands.clone();
        let end = Command::for_request(Effect::Destroys, move |args: EndWork| {
            let (work, node, commands) = (work.clone(), node.clone(), commands.clone());
            async move { end::end(&work, &commands, node, args).await }
        });
        let (work, node) = (self.work.clone(), self.node.to_string());
        let comment = Command::for_request(Effect::Writes, move |args: CommentIssue| {
            let (work, node) = (work.clone(), node.clone());
            async move {
                let item = work
                    .comment(&args.reference, &args.text, args.author.as_deref())
                    .await?;
                let change = summary::Change {
                    is_comment: true,
                    ..Default::default()
                };
                shown_changed(&work, node, item, args.full, change).await
            }
        });
        let (work, node) = (self.work.clone(), self.node.to_string());
        let link = Command::for_request(Effect::Sets, move |args: LinkIssue| {
            let (work, node) = (work.clone(), node.clone());
            async move {
                let item = work.link(&args.reference, &args.to, args.kind).await?;
                let change = summary::Change {
                    linked: Some(args.to),
                    ..Default::default()
                };
                shown_changed(&work, node, item, args.full, change).await
            }
        });
        let (work, node) = (self.work.clone(), self.node.to_string());
        let unlink = Command::for_request(Effect::Sets, move |args: UnlinkIssue| {
            let (work, node) = (work.clone(), node.clone());
            async move {
                let item = work.unlink(&args.reference, &args.to, args.kind).await?;
                shown_changed(&work, node, item, args.full, Default::default()).await
            }
        });
        let work = self.work.clone();
        let create = Command::for_request(Effect::Writes, move |args: CreateIssue| {
            let work = work.clone();
            async move {
                let request = ahjo_issue_contract::Create {
                    project: args.project,
                    title: args.title,
                    description: args.description,
                    kind: args.kind.as_str().into(),
                    acceptance: args.acceptance,
                    notes: args.notes,
                    design: args.design,
                };
                Ok(IssueCreated {
                    reference: work.create(&request).await?,
                })
            }
        });
        let (work, reports) = (self.work.clone(), self.reports.clone());
        let report_file = Command::for_request(Effect::Writes, move |args: FileReport| {
            let (work, reports) = (work.clone(), reports.clone());
            async move {
                // A report with nowhere to go is never read (ADR 0008).
                let Some(project) = args.project.clone().filter(|p| !p.trim().is_empty()) else {
                    return Err(Error::new(
                        ahjo_issue_contract::BAD_REQUEST,
                        "a report needs a project: name one, as issue_create takes it",
                    ));
                };
                let report = reports.keep(&args)?;
                file_report(&work, &reports, report, project).await
            }
        });
        let (reports, node) = (self.reports.clone(), self.node.to_string());
        let report_list = Command::for_request(Effect::Reads, move |args: ListReports| {
            let (reports, node) = (reports.clone(), node.clone());
            async move {
                Ok(ReportsListed {
                    node,
                    reports: reports.list(args.all)?,
                })
            }
        });
        let (work, reports) = (self.work.clone(), self.reports.clone());
        let report_sort = Command::for_request(Effect::Writes, move |args: SortReport| {
            let (work, reports) = (work.clone(), reports.clone());
            async move {
                let report = reports.read(&args.id)?;
                if let Some(reference) = &report.reference {
                    return Err(Error::new(
                        "conflict",
                        format!("report {} is already filed as {reference}", report.id),
                    ));
                }
                file_report(&work, &reports, report, args.project).await
            }
        });
        let work = self.work.clone();
        let text = Command::for_request(Effect::Reads, move |args: ReadSnapshot| {
            let work = work.clone();
            async move {
                let last = work.last();
                if let Some(text) = last.text(&args.reference) {
                    return Ok(SnapshotTextRead {
                        text: text.to_owned(),
                        parts: last.parts(&args.reference),
                    });
                }
                let reference = work.place(&args.reference).await?;
                let item = work.read(&reference).await?;
                Ok(SnapshotTextRead {
                    parts: item.written_parts(),
                    text: item.body,
                })
            }
        });
        let work = self.work.clone();
        let write = Command::for_request(Effect::Sets, move |args: WriteIssue| {
            let work = work.clone();
            async move { work.write(&args).await }
        });
        let work = self.work.clone();
        let comments = Command::for_request(Effect::Reads, move |args: ListComments| {
            let work = work.clone();
            async move {
                let reference = work.place(&args.reference).await?;
                let item = work.read(&reference).await?;
                Ok(CommentsListed {
                    comments: work.all_comments(&item).await?,
                })
            }
        });
        let work = self.work.clone();
        let snapshot_search = Command::for_request(Effect::Reads, move |args: SearchSnapshot| {
            let snapshot = work.last();
            async move {
                let terms = ahjo_issue_contract::text::terms(&args.query);
                let references = tokio::task::spawn_blocking(move || snapshot.matching(&terms))
                    .await
                    .map_err(|error| Error::new("search_failed", error.to_string()))?;
                Ok(SnapshotMatches { references })
            }
        });
        // Tracker reads and writes may reach GitHub; the snapshot search
        // reads only what the node holds, and a Bead's owner, comments and
        // links are in its store alone.
        [
            list,
            search,
            show,
            create,
            edit,
            text,
            write,
            report_file,
            report_sort,
        ]
        .into_iter()
        .map(Command::open_world)
        .chain([
            snapshot_search,
            claim,
            release,
            end,
            comment,
            comments,
            link,
            unlink,
            report_list,
        ])
        .collect()
    }
    fn channel(&self, _: Client) -> Option<Box<dyn Channel>> {
        Some(Box::new(Socket(issues::Channel::new(self.work.clone()))))
    }
}
/// What `issue_show` answers for `item`: also the line that names it to an
/// agent, the items its family names and a Bead's latest comments.
async fn shown(
    work: &Issues,
    node: String,
    item: Item,
    (comments, earlier_comments): (Vec<IssueComment>, usize),
) -> IssueShown {
    let line = work.reference_line(&item).await;
    let family = work.family(&item);
    IssueShown {
        node,
        item,
        line,
        family,
        comments,
        earlier_comments,
    }
}
/// As [`shown`], for an item just changed, and in short for a chat that does
/// not ask for it in `full`: a failure here leaves the change made, and says so.
async fn shown_changed(
    work: &Issues,
    node: String,
    item: Item,
    full: Option<bool>,
    change: summary::Change,
) -> Result<IssueChanged, Error> {
    let is_summary = mcp::summary(full);
    let comments = if is_summary && !change.is_comment {
        (Vec::new(), item.comment_count as usize)
    } else {
        (work.comments(&item).await)
            .map_err(|error| issues::change_stands(&item.reference, &error))?
    };
    let shown = shown(work, node, item, comments).await;
    Ok(if is_summary {
        IssueChanged::Summary(Box::new(summary::changed(shown, change)))
    } else {
        IssueChanged::Full(Box::new(shown))
    })
}

/// The fields that `edit` gives, by the names its caller gave them.
fn edited(edit: &EditIssue) -> Vec<String> {
    let Ok(serde_json::Value::Object(given)) = serde_json::to_value(edit) else {
        return Vec::new();
    };
    (given.into_iter().map(|(field, _)| field))
        .filter(|field| !matches!(field.as_str(), "ref" | "full"))
        .collect()
}

struct Socket(issues::Channel);
impl Channel for Socket {
    fn receive(&mut self, frame: Vec<u8>) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let _ = self.0.receive(&frame);
        })
    }
    fn next(&mut self) -> BoxFuture<'_, Option<Vec<u8>>> {
        Box::pin(async move { Some(self.0.next().await) })
    }
}

#[cfg(test)]
mod migration_tests {
    #[test]
    fn kept_reads_move_once_and_existing_new_files_win() {
        let dir = ahjo_testkit::fresh_dir("issue-reads-migration");
        let old = dir.join("work-reads");
        let new = dir.join("issue-reads");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("prefixes.json"), "old").unwrap();
        assert_eq!(super::migrate_reads(&dir).unwrap(), new);
        assert_eq!(
            std::fs::read_to_string(new.join("prefixes.json")).unwrap(),
            "old"
        );
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("prefixes.json"), "stale").unwrap();
        std::fs::write(old.join("other.json"), "other").unwrap();
        super::migrate_reads(&dir).unwrap();
        super::migrate_reads(&dir).unwrap();
        assert_eq!(
            std::fs::read_to_string(new.join("prefixes.json")).unwrap(),
            "old"
        );
        assert_eq!(
            std::fs::read_to_string(new.join("other.json")).unwrap(),
            "other"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
