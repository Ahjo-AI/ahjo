//! Ending the sessions started for an issue (`issue end-work`): the
//! ones marked as dedicated to it or to an issue under it, and no others.
//! Everything that could keep one is read first; when any of it cannot be,
//! none ends. The terminals area checks each again as it ends it.

use std::collections::HashSet;
use std::time::Duration;

use ahjo_core::Error;
use ahjo_issue_contract::commands::{EndOutcome, EndWork, SessionEnd, WorkEnded};
use ahjo_issue_contract::{Item, standing::assigned_session};
use ahjo_node_kit::Commands;
use ahjo_relays_contract::run_commands::{RunList, RunShow};
use ahjo_scheduled_contract::Target;
use ahjo_scheduled_contract::commands::{ListedPrompt, ScheduledList};
use ahjo_terminals_contract::commands::{SessionDelete, SessionList, SessionSummary};

use crate::issues::Issues;
use crate::live::ask;

/// How long each read and each ending has.
const WAIT: Duration = Duration::from_secs(10);

/// The code when something that could keep a session could not be read.
const NOT_READ: &str = "not_read";

pub async fn end(
    work: &Issues,
    commands: &Commands,
    node: String,
    args: EndWork,
) -> Result<WorkEnded, Error> {
    let reference = work.place(&args.reference).await?;
    let issue = work.read(&reference).await?.reference;
    let stores = work.beads_now().await;
    let stores = stores.map_err(|error| unread("the issues", format!("{error:#}")))?;
    let beads: Vec<&Item> = stores.iter().flat_map(|items| items.iter()).collect();
    let family = family(&issue, &beads);
    let listed = ask(commands, SessionList::every(), WAIT).await;
    let listed = listed.map_err(|error| unread("the sessions", error.message))?;
    if let Some(server) = listed.unlisted.first() {
        return Err(unread("the sessions", server.to_string()));
    }
    let started: Vec<(SessionSummary, String)> = listed
        .whole()
        .filter(|session| session.dedicated)
        .filter_map(|session| {
            let issue = session.issue.clone()?;
            family.contains(issue.as_str()).then_some((session, issue))
        })
        .collect();
    let mut sessions = Vec::new();
    if started.is_empty() {
        return Ok(WorkEnded {
            node,
            issue,
            sessions,
        });
    }
    let (prompts, seats) = tokio::join!(prompts(commands), seats(commands, &node));
    let (prompts, seats) = (prompts?, seats?);
    for (session, issue) in started {
        let label = Target {
            session_name: session.name.clone(),
            unix_user: session.user.clone().unwrap_or_default(),
        }
        .label();
        let other = beads.iter().find(|bead| {
            bead.status != "closed"
                && !family.contains(bead.reference.as_str())
                && (bead.assignees.iter()).any(|a| assigned_session(a) == session.name)
        });
        let unnamed = (args.only.as_ref()).is_some_and(|only| !only.contains(&session.id));
        let why = if unnamed {
            Some("it was not named".to_owned())
        } else if let Some(other) = other {
            Some(format!("it has {}, which is not finished", other.id))
        } else if let Some((_, prompt)) = prompts.iter().find(|(to, _)| *to == label) {
            Some(format!("the scheduled prompt {prompt} sends to it"))
        } else if let Some((_, run)) = seats.iter().find(|(id, _)| *id == session.id) {
            Some(format!("the relay run {run} has a seat in it"))
        } else {
            // It says why it stays, and ends nothing yet.
            let asked = ask(commands, ending(&session.id, &issue, true), WAIT).await;
            asked
                .map_err(|error| unread(&session.name, error.message))?
                .kept
        };
        sessions.push(SessionEnd {
            session: session.id,
            name: session.name,
            issue,
            outcome: match why {
                Some(_) => EndOutcome::Stays,
                None => EndOutcome::WouldEnd,
            },
            why,
        });
    }
    if !args.check {
        for session in &mut sessions {
            if session.outcome == EndOutcome::WouldEnd {
                let request = ending(&session.session, &session.issue, false);
                // The others are read and may end whatever comes of this one.
                session.why = match ask(commands, request, WAIT).await {
                    Ok(answer) => answer.kept,
                    Err(error) => Some(format!("it could not be ended: {}", error.message)),
                };
                session.outcome = match session.why {
                    Some(_) => EndOutcome::Stays,
                    None => EndOutcome::Ended,
                };
            }
        }
    }
    Ok(WorkEnded {
        node,
        issue,
        sessions,
    })
}

/// Asks that the session end if it is still dedicated to `issue` and idle.
fn ending(session: &str, issue: &str, check: bool) -> SessionDelete {
    SessionDelete {
        session: session.to_owned(),
        created: None,
        dedicated_to: Some(issue.to_owned()),
        check,
    }
}

fn unread(what: &str, why: String) -> Error {
    Error::new(
        NOT_READ,
        format!("no session was ended: {what} could not be read: {why}"),
    )
}

/// The references of `issue` and everything under it.
fn family<'a>(issue: &'a str, beads: &[&'a Item]) -> HashSet<&'a str> {
    let mut family = HashSet::from([issue]);
    loop {
        let before = family.len();
        for bead in beads {
            let parent = bead.family.parent.as_deref();
            if parent.is_some_and(|parent| family.contains(parent)) {
                family.insert(&bead.reference);
            }
        }
        if family.len() == before {
            return family;
        }
    }
}

/// The sessions scheduled prompts will send to, each as the prompt writes
/// it, with the prompt's name.
async fn prompts(commands: &Commands) -> Result<Vec<(String, String)>, Error> {
    let read = ScheduledList {
        full: None,
        reads: Some(vec![ahjo_scheduled_contract::CHANGED_SENDS.to_owned()]),
    };
    let listed = match ask(commands, read, WAIT).await {
        Ok(listed) => listed,
        Err(error) if error.code == "area_off" => return Ok(Vec::new()),
        Err(error) => return Err(unread("the scheduled prompts", error.message)),
    };
    let summaries = listed
        .scheduled_prompts
        .into_iter()
        .filter_map(|l| match l {
            ListedPrompt::Summary(prompt) => Some(prompt),
            ListedPrompt::Full(_) => None,
        });
    let sending = summaries.filter(|prompt| !prompt.paused && prompt.next_send.is_some());
    Ok(sending
        .flat_map(|prompt| {
            let name = prompt.name;
            let to = prompt.sessions.into_iter();
            to.map(move |session| (session, name.clone()))
        })
        .collect())
}

/// The sessions on this node that this node's running relays have seats
/// in, each by its id, with the run as a person calls it.
async fn seats(commands: &Commands, node: &str) -> Result<Vec<(String, String)>, Error> {
    let listed = match ask(commands, RunList::every(), WAIT).await {
        Ok(listed) => listed,
        Err(error) if error.code == "area_off" => return Ok(Vec::new()),
        Err(error) => return Err(unread("the relay runs", error.message)),
    };
    // It may be going, with a seat in any of the sessions.
    if let Some(first) = listed.unread.into_iter().next() {
        return Err(unread(
            &format!("the relay run {}", first.run_id),
            first.why,
        ));
    }
    let mut taken = Vec::new();
    for run in listed.runs.into_iter().filter(|run| !run.r#final) {
        let called = format!("{} {}", run.relay_slug, run.number);
        let read = RunShow {
            run: run.run_id,
            seats: true,
            ..Default::default()
        };
        let shown = ask(commands, read, WAIT).await;
        let shown = shown.map_err(|error| unread(&format!("the run {called}"), error.message))?;
        let seats = shown.seats.ok_or_else(|| {
            unread(
                &format!("the run {called}"),
                "its seats are missing".to_owned(),
            )
        })?;
        let here = seats
            .into_iter()
            .filter(|seat| seat.available && seat.node == node);
        taken.extend(here.map(|seat| (seat.session_id, called.clone())));
    }
    Ok(taken)
}
