//! The sessions and runs a Bead's standing rests on, asked of the areas
//! that own them through the node's one API.

use std::time::Duration;

use ahjo_core::{Error, TypedCommand};
use ahjo_issue_contract::{Live, OpenRun, Worker};
use ahjo_node_kit::Commands;
use ahjo_relays_contract::run_commands::RunList;
use ahjo_terminals_contract::commands::{SessionList, SessionState};
use jiff::Timestamp;

/// How long each has to answer: less than attention gives issue_list, which
/// asks these in turn.
const WAIT: Duration = Duration::from_secs(3);

/// The name the call log gives these calls.
const CALLER: &str = "issue";

pub async fn read(commands: &Commands) -> Live {
    let (sessions, runs) = tokio::join!(
        ask(commands, SessionList::every(), WAIT),
        ask(commands, RunList::every(), WAIT)
    );
    let sessions = sessions.ok().map(|listed| {
        let worker = |s: ahjo_terminals_contract::commands::SessionSummary| Worker {
            name: s.name,
            issue: s.issue,
            working: matches!(s.state, SessionState::Working),
            last_output: s
                .last_output
                .and_then(|at| Timestamp::from_second(i64::try_from(at).ok()?).ok()),
        };
        listed.whole().map(worker).collect()
    });
    let runs = match runs {
        Ok(listed) => {
            let open = listed.runs.into_iter().filter(|run| !run.r#final);
            let open = open.map(|run| OpenRun {
                name: format!("{} {}", run.relay_slug, run.number),
                status: if run.needs_you() {
                    run.status.clone()
                } else {
                    "running".into()
                },
                issue: run.issue,
            });
            Some(open.collect())
        }
        // A node without relays runs none.
        Err(error) if error.code == "area_off" => Some(Vec::new()),
        Err(_) => None,
    };
    Live { sessions, runs }
}

/// `request`'s answer, or a refusal once `wait` has passed.
pub async fn ask<C: TypedCommand>(
    commands: &Commands,
    request: C,
    wait: Duration,
) -> Result<C::Output, Error> {
    tokio::time::timeout(wait, commands.call(CALLER, &request))
        .await
        .unwrap_or_else(|_| Err(Error::new("timeout", "no answer in time")))
}
