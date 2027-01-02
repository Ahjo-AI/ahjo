//! The attention area: `attention_show`, one read of what needs attention across
//! the node's sessions, relay runs, scheduled prompts and issues, and the
//! Desk's open asks. It keeps nothing. Each answer is worked out when it is
//! asked from the owning areas' own list commands, run through the node's one
//! API ([`ahjo_node_kit::Commands`]) at once, and from what the Desk says
//! waits ([`DeskWaiting`]), each given [`WAIT`]; a part whose
//! area is off, fails or does not answer in time is named under
//! `unavailable`, never left out unsaid.
//!
//! It has no config of its own beyond `[attention] enabled`, and no page.

mod shape;

use std::sync::Arc;
use std::time::Duration;

use ahjo_attention_contract::{AttentionShow, AttentionShown, Unavailable};
use ahjo_core::{Error, TypedCommand};
use ahjo_desk_contract::{DeskWaiting, Waiting};
use ahjo_issue_contract::commands::{IssuesListed, ListIssues};
use ahjo_node_kit::{Area, Built, Command, Commands, Effect, Listing, Setup};

use ahjo_node_kit::mcp;
pub use shape::{MOST_LINES, Most, Read, WHOLE, shape};

pub const LISTING: Listing = Listing {
    name: "attention",
    kinds: &[],
    commands: ahjo_attention_contract::NAMES,
    build: &build,
};

/// How long each owning area has to answer.
pub const WAIT: Duration = Duration::from_secs(5);

/// The name the call log gives the attention area's calls.
const CALLER: &str = "attention";

pub fn build(setup: &Setup) -> anyhow::Result<Built> {
    let commands = setup.commands.clone();
    let node = setup.node.id.to_string();
    Built::then(move |provided| {
        Ok(Arc::new(Attention {
            commands,
            // None where the connectors have no Desk.
            desk: provided.get::<dyn DeskWaiting>().ok(),
            node,
        }) as Arc<dyn Area>)
    })
}

struct Attention {
    commands: Commands,
    desk: Option<Arc<dyn DeskWaiting>>,
    node: String,
}

impl Area for Attention {
    fn commands(&self) -> Vec<Command> {
        let commands = self.commands.clone();
        let desk = self.desk.clone();
        let node = self.node.clone();
        vec![Command::for_request::<AttentionShow, _, _>(
            Effect::Reads,
            move |request| show(commands.clone(), desk.clone(), node.clone(), request),
        )]
    }
}

async fn show(
    commands: Commands,
    desk: Option<Arc<dyn DeskWaiting>>,
    node: String,
    request: AttentionShow,
) -> Result<AttentionShown, Error> {
    let since = match request.since.as_deref() {
        None => None,
        Some(since) => Some(since.parse::<jiff::Timestamp>().map_err(|error| {
            Error::new(
                "invalid_argument",
                format!("since is not an RFC 3339 time ({since}): {error}"),
            )
        })?),
    };
    let is_summary = mcp::summary(request.full);
    let limit = match request.limit {
        None => None,
        Some(limit) if (1..=MOST_LINES).contains(&(limit as usize)) => Some(limit as usize),
        Some(_) => {
            let message = format!("limit is from 1 to {MOST_LINES}");
            return Err(Error::new("invalid_argument", message));
        }
    };
    let now = jiff::Timestamp::now();
    let mut unavailable = Vec::new();
    // A connector of the config's own reaches no Desk, so it is told of none.
    let desk = desk.filter(|_| mcp::connector_files().is_none());
    let (sessions, runs, scheduled, issues, asks) = tokio::join!(
        ask(
            &commands,
            ahjo_terminals_contract::commands::SessionList::every()
        ),
        ask(
            &commands,
            ahjo_relays_contract::run_commands::RunList::every()
        ),
        ask(
            &commands,
            // Built with this node, so it reads what the node writes.
            ahjo_scheduled_contract::commands::ScheduledList {
                full: Some(true),
                reads: Some(vec![ahjo_scheduled_contract::CHANGED_SENDS.into()]),
            }
        ),
        every_open_issue(&commands),
        open_asks(desk.as_deref()),
    );
    // The rest are shown, and these as they were.
    if let (command, Ok(listed)) = &sessions {
        unavailable.extend((listed.unlisted.iter()).map(|server| Unavailable {
            part: "sessions".to_owned(),
            command: (*command).to_owned(),
            code: "unlisted".to_owned(),
            message: format!("{server}: those told are of that listing"),
        }));
    }
    if let (command, Ok(listed)) = &runs
        && let Some(first) = listed.unread.first()
    {
        let which = match listed.unread.len() {
            1 => format!("run {} is not told", first.run_id),
            n => format!("{n} runs are not told, {} the first", first.run_id),
        };
        unavailable.push(Unavailable {
            part: "runs".to_owned(),
            command: (*command).to_owned(),
            code: "unread".to_owned(),
            message: format!("{which}: {}", first.why),
        });
    }
    if let (command, Ok(listed)) = &issues {
        unavailable.extend((listed.earlier.iter()).map(|project| Unavailable {
            part: "issues".to_owned(),
            command: (*command).to_owned(),
            code: "earlier".to_owned(),
            message: format!(
                "{project} is still being read: told as last read, and may have changed"
            ),
        }));
    }
    let read = Read {
        sessions: kept("sessions", sessions, &mut unavailable),
        runs: kept("runs", runs, &mut unavailable),
        scheduled: kept("scheduled", scheduled, &mut unavailable),
        issues: kept("issues", issues, &mut unavailable),
        asks: asks.and_then(|asks| kept("asks", asks, &mut unavailable)),
    };
    let mut shown = shape(read, now, since, &Most::new(is_summary, limit));
    if is_summary {
        shape::shorten(&mut shown);
    }
    shown.node = node;
    shown.unavailable = unavailable;
    Ok(shown)
}

/// Runs `C`, given [`WAIT`] to answer.
async fn ask<C: TypedCommand>(
    commands: &Commands,
    request: C,
) -> (&'static str, Result<C::Output, Error>) {
    let answer = tokio::time::timeout(WAIT, commands.call(CALLER, &request))
        .await
        .unwrap_or_else(|_| {
            Err(Error::new(
                "timeout",
                format!("{} did not answer in {} s", C::NAME, WAIT.as_secs()),
            ))
        });
    (C::NAME, answer)
}

/// Every open issue: issue_list answers a page at a time, so this follows
/// its cursor to the end, all of it given [`WAIT`].
async fn every_open_issue(commands: &Commands) -> (&'static str, Result<IssuesListed, Error>) {
    let every = async {
        let mut request = ListIssues {
            limit: Some(500),
            ..ListIssues::default()
        };
        let mut every: Option<IssuesListed> = None;
        loop {
            let page = commands.call(CALLER, &request).await?;
            request.cursor = page.next_cursor.clone();
            match &mut every {
                None => every = Some(page),
                Some(every) => join(every, page),
            }
            if request.cursor.is_none() {
                break;
            }
        }
        Ok(every.expect("one page at least"))
    };
    let answer = tokio::time::timeout(WAIT, every).await.unwrap_or_else(|_| {
        Err(Error::new(
            "timeout",
            format!(
                "{} did not answer in {} s",
                ListIssues::NAME,
                WAIT.as_secs()
            ),
        ))
    });
    (ListIssues::NAME, answer)
}

/// The Desk's open asks, given [`WAIT`]; none where there is no Desk.
async fn open_asks(
    desk: Option<&dyn DeskWaiting>,
) -> Option<(&'static str, Result<Waiting, Error>)> {
    let command = "ask_list";
    let answer = tokio::time::timeout(WAIT, desk?.waiting()).await;
    let answer = answer.unwrap_or_else(|_| {
        Err(Error::new(
            "timeout",
            format!("the Desk did not answer in {} s", WAIT.as_secs()),
        ))
    });
    Some((command, answer))
}

/// Adds a later page of issue_list to the pages before it, each project's
/// items to the same project by name: a project can appear or vanish
/// between pages when a store is added, removed or fails to read.
fn join(every: &mut IssuesListed, page: IssuesListed) {
    for project in page.earlier {
        if !every.earlier.contains(&project) {
            every.earlier.push(project);
        }
    }
    for more in page.projects {
        match every
            .projects
            .iter_mut()
            .find(|p| p.project == more.project)
        {
            Some(kept) => kept.items.extend(more.items),
            None => every.projects.push(more),
        }
    }
}

/// The answer, or none with the part named as unavailable.
fn kept<T>(
    part: &str,
    (command, answer): (&'static str, Result<T, Error>),
    unavailable: &mut Vec<Unavailable>,
) -> Option<T> {
    match answer {
        Ok(answer) => Some(answer),
        Err(error) => {
            unavailable.push(Unavailable {
                part: part.into(),
                command: command.into(),
                code: error.code.to_string(),
                message: error.message.to_string(),
            });
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use ahjo_issue_contract::list::{Line, Listed};

    use super::*;

    fn page(projects: &[(&str, &[&str])]) -> IssuesListed {
        IssuesListed {
            node: "n".into(),
            projects: projects
                .iter()
                .map(|(project, ids)| Listed {
                    project: (*project).into(),
                    total: ids.len(),
                    items: ids
                        .iter()
                        .map(|id| Line {
                            id: (*id).into(),
                            ..Line::default()
                        })
                        .collect(),
                    ..Listed::default()
                })
                .collect(),
            earlier: Vec::new(),
            none: None,
            next_cursor: None,
        }
    }

    fn ids(every: &IssuesListed) -> Vec<(String, Vec<String>)> {
        every
            .projects
            .iter()
            .map(|p| {
                let ids = p.items.iter().map(|i| i.id.clone()).collect();
                (p.project.clone(), ids)
            })
            .collect()
    }

    /// ahjo-wlia: a project that appears or vanishes between pages moves
    /// no item to another project.
    #[test]
    fn pages_join_by_project_name_not_position() {
        let mut every = page(&[("/srv/a", &["a-1"]), ("/srv/b", &["b-1"])]);
        every.earlier = vec!["/srv/a".into()];
        // /srv/a vanished and /srv/c appeared ahead of /srv/b.
        join(
            &mut every,
            IssuesListed {
                earlier: vec!["/srv/a".into(), "/srv/b".into()],
                ..page(&[("/srv/c", &["c-1"]), ("/srv/b", &["b-2"])])
            },
        );
        assert_eq!(every.earlier, ["/srv/a", "/srv/b"]);
        let own = |project: &str, items: &[&str]| {
            let items = items.iter().map(|i| (*i).to_owned()).collect();
            (project.to_owned(), items)
        };
        assert_eq!(
            ids(&every),
            vec![
                own("/srv/a", &["a-1"]),
                own("/srv/b", &["b-1", "b-2"]),
                own("/srv/c", &["c-1"]),
            ]
        );
    }
}
