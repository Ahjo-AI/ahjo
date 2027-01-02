//! The answer worked out from what the owning areas answered: which lines
//! need attention, what each part holds, bounded, newest or soonest first.

use ahjo_attention_contract::{
    AttentionIssues, AttentionLine, AttentionRuns, AttentionScheduled, AttentionSessions,
    AttentionShown, Lines, ProjectCounts,
};
use ahjo_desk_contract::{Waiting, WaitingAsk};
use ahjo_issue_contract::commands::IssuesListed;
use ahjo_issue_contract::{Stand, list::Line};
use ahjo_node_kit::mcp::shortened;
use ahjo_relays_contract::RunSummary;
use ahjo_relays_contract::run_commands::RunsListed;
use ahjo_scheduled_contract::commands::{ListedPrompt, ScheduledListed};
use ahjo_terminals_contract::commands::{
    ReportKind, SessionHarness, SessionState, SessionSummary, SessionsListed,
};
use jiff::{SignedDuration, Timestamp};

/// The most lines each list shows; the rest are counted in `left_out`.
pub struct Most {
    attention: usize,
    agents_working: usize,
    runs: usize,
    scheduled: usize,
    in_progress: usize,
    /// Apart from the attention list: work left standing is many lines, and
    /// would crowd out a session that asks.
    look: usize,
    asks: usize,
    projects: usize,
}

/// What everyone but a chat gets.
pub const WHOLE: Most = Most {
    attention: 10,
    agents_working: 6,
    runs: 4,
    scheduled: 6,
    in_progress: 8,
    look: 10,
    asks: 6,
    projects: 20,
};

/// What a chat gets: what needs attention as everyone does, and the first few
/// of the rest, which were three quarters of the answer (ahjo-k1dq.14).
const SHORT: Most = Most {
    attention: 10,
    agents_working: 3,
    runs: 2,
    scheduled: 2,
    in_progress: 4,
    look: 4,
    asks: 5,
    projects: 5,
};

/// The most lines a caller may ask of each list.
pub const MOST_LINES: usize = 100;

impl Most {
    pub fn new(is_summary: bool, limit: Option<usize>) -> Most {
        match limit {
            Some(most) => Most {
                attention: most,
                agents_working: most,
                runs: most,
                scheduled: most,
                in_progress: most,
                look: most,
                asks: most,
                projects: most,
            },
            None if is_summary => SHORT,
            None => WHOLE,
        }
    }
}

/// The longest name or why a line carries, in characters.
const TEXT: usize = 80;
/// How long an ended run stays in the answer without since.
const RECENT: SignedDuration = SignedDuration::from_hours(24);

/// What each owning area answered; none for a part that is unavailable.
#[derive(Default)]
pub struct Read {
    pub sessions: Option<SessionsListed>,
    pub runs: Option<RunsListed>,
    pub scheduled: Option<ScheduledListed>,
    pub issues: Option<IssuesListed>,
    pub asks: Option<Waiting>,
}

/// One line before it is bounded: whether it needs attention, and what
/// orders it.
struct Found {
    line: AttentionLine,
    at: Option<Timestamp>,
}

/// What needs attention in `read` at `now`, with only the lines changed after
/// `since` when it is given. Its node and unavailable parts are the
/// caller's to fill.
pub fn shape(read: Read, now: Timestamp, since: Option<Timestamp>, most: &Most) -> AttentionShown {
    let changed = |at: Option<Timestamp>| match (since, at) {
        (Some(since), Some(at)) => at > since,
        _ => true,
    };
    let mut attention = Vec::new();
    // The agents that stand still until somebody answers.
    let mut asking = Vec::new();

    let mut sessions = AttentionSessions::default();
    if let Some(listed) = read.sessions {
        let mut working = Vec::new();
        for session in listed.whole() {
            sessions.total += 1;
            match session.state {
                SessionState::Working => sessions.working += 1,
                SessionState::NeedsInput => sessions.needs_input += 1,
                SessionState::Idle => sessions.idle += 1,
            }
            if let Some(found) = session_attention(&session) {
                match is_asking(&session) {
                    true => asking.push(found),
                    false => attention.push(found),
                }
            }
            if matches!(session.state, SessionState::Working)
                && !matches!(session.harness, SessionHarness::None)
            {
                let at = session.last_output.and_then(seconds);
                working.push(Found {
                    line: session_line(&session, String::new(), at),
                    at,
                });
            }
        }
        working.retain(|found| changed(found.at));
        working.sort_by(|a, b| a.line.name.cmp(&b.line.name));
        sessions.agents_working = bounded(working, most.agents_working);
    }

    let mut runs = AttentionRuns::default();
    if let Some(listed) = read.runs {
        let (mut running, mut waiting, mut ended) = (Vec::new(), Vec::new(), Vec::new());
        for run in &listed.runs {
            let at = run.updated_at.parse::<Timestamp>().ok();
            let found = |why: String| Found {
                line: run_line(run, why, at),
                at,
            };
            match run.status.as_str() {
                "running" => running.push(found(String::new())),
                // Ahjo goes on with it by itself.
                "blocked" if !run.needs_you() => {
                    running.push(found(format!("waits until {}", run.resume_at)));
                }
                "blocked" => {
                    let why = match run.block_code.as_str() {
                        "" => "blocked".to_owned(),
                        code => format!("blocked: {code}"),
                    };
                    attention.push(found(why.clone()));
                    waiting.push(found(why));
                }
                status => {
                    let recent =
                        at.is_some_and(|at| since.is_some() || now.duration_since(at) < RECENT);
                    if run.r#final && recent {
                        if status == "failed" {
                            attention.push(found("failed".into()));
                        }
                        ended.push(found(status.to_owned()));
                    }
                }
            }
        }
        for list in [&mut running, &mut waiting, &mut ended] {
            list.retain(|found| changed(found.at));
            newest_first(list);
        }
        runs.running = bounded(running, most.runs);
        runs.waiting = bounded(waiting, most.runs);
        runs.ended = bounded(ended, most.runs);
    }

    let mut scheduled = AttentionScheduled::default();
    if let Some(listed) = read.scheduled {
        let mut active = Vec::new();
        for prompt in &listed.scheduled_prompts {
            let ListedPrompt::Full(prompt) = prompt else {
                continue;
            };
            let at = Some(
                prompt
                    .last_send
                    .map_or(prompt.updated_at, |sent| sent.max(prompt.updated_at)),
            );
            let line = |why: String| AttentionLine {
                reference: prompt.id.clone(),
                name: cut(&prompt.name),
                why: cut(&why),
                at: at.map(rfc3339),
                next: format!("ahjo scheduled show {}", shell_word(&prompt.id)),
            };
            if !prompt.held.is_empty() {
                // A hold is a standing state with no time of its own.
                attention.push(Found {
                    line: AttentionLine {
                        at: None,
                        ..line(format!("held: {}", prompt.held))
                    },
                    at: None,
                });
            } else if matches!(
                prompt.last_status.as_str(),
                ahjo_scheduled_contract::ERROR | ahjo_scheduled_contract::PARTIAL
            ) {
                attention.push(Found {
                    line: line(format!("last send: {}", prompt.last_status)),
                    at,
                });
            }
            if prompt.paused || !prompt.enabled {
                scheduled.paused += 1;
            } else if let Ok(Some(send)) = prompt.next_scheduled_send(now) {
                let next = send.effective;
                active.push((
                    next,
                    Found {
                        line: line(format!("sends {next}")),
                        at,
                    },
                ));
            }
        }
        active.retain(|(_, found)| changed(found.at));
        active.sort_by_key(|(next, _)| *next);
        scheduled.active = bounded(
            active.into_iter().map(|(_, found)| found).collect(),
            most.scheduled,
        );
    }

    let mut issues = AttentionIssues::default();
    if let Some(listed) = read.issues {
        let mut projects = Vec::new();
        let mut in_progress = Vec::new();
        let mut look = Vec::new();
        for project in &listed.projects {
            let mut counts = ProjectCounts {
                project: project.project.clone(),
                error: project.error.as_deref().map(cut),
                ..ProjectCounts::default()
            };
            for item in &project.items {
                counts.open += 1;
                if item.status == "in_progress" {
                    counts.in_progress += 1;
                    in_progress.push((
                        item.priority.unwrap_or(u8::MAX),
                        issue_line(
                            item,
                            &match item.assignees.as_slice() {
                                [] => String::new(),
                                held => format!("held by {}", held.join(", ")),
                            },
                        ),
                    ));
                }
                let standing = item.standing.as_ref();
                if let Some(standing) = standing.filter(|s| s.stand == Stand::Look) {
                    let why = match standing.why.as_str() {
                        "" => standing.words().to_owned(),
                        why => format!("{}: {why}", standing.words()),
                    };
                    look.push((item.priority.unwrap_or(u8::MAX), issue_line(item, &why)));
                }
                if item.status == "blocked" || !item.blocked_by.is_empty() {
                    counts.blocked += 1;
                }
            }
            if counts.open > 0 || counts.error.is_some() {
                projects.push(counts);
            }
        }
        projects.sort_by(|a, b| {
            (b.error.is_some(), b.in_progress, b.open).cmp(&(
                a.error.is_some(),
                a.in_progress,
                a.open,
            ))
        });
        issues.projects_left_out = projects.len().saturating_sub(most.projects);
        projects.truncate(most.projects);
        issues.projects = projects;
        issues.in_progress = bounded(by_priority(in_progress), most.in_progress);
        issues.look = bounded(by_priority(look), most.look);
    }

    let asks = read.asks.map(|waiting| {
        let past = waiting.total.saturating_sub(waiting.asks.len());
        let (notices, questions): (Vec<_>, Vec<_>) =
            (waiting.asks.iter()).partition(|ask| ask.kind == "completion");
        let found = questions.into_iter().chain(notices).map(ask_found);
        let found = found.filter(|found| changed(found.at)).collect();
        let mut asks = bounded(found, most.asks);
        asks.left_out += past;
        asks
    });

    attention.retain(|found| changed(found.at));
    asking.retain(|found| changed(found.at));
    newest_first(&mut asking);
    // Standing states first, then the agents that ask, which newer reports
    // would otherwise push out of the list unanswered, then the newest.
    attention.sort_by_key(|found| (found.at.is_some(), std::cmp::Reverse(found.at)));
    let standing = attention.iter().take_while(|found| found.at.is_none());
    let standing = standing.count();
    attention.splice(standing..standing, asking);
    AttentionShown {
        node: String::new(),
        at: now.to_string(),
        attention: bounded(attention, most.attention),
        asks,
        sessions,
        runs,
        scheduled,
        issues,
        unavailable: Vec::new(),
        shortened: None,
    }
}

/// Takes from `shown` what a chat does without, and says what went.
pub fn shorten(shown: &mut AttentionShown) {
    let AttentionShown {
        attention,
        asks,
        sessions,
        runs,
        scheduled,
        issues,
        ..
    } = shown;
    let mut rest = vec![
        &mut sessions.agents_working,
        &mut runs.running,
        &mut runs.waiting,
        &mut runs.ended,
        &mut scheduled.active,
        &mut issues.in_progress,
        &mut issues.look,
    ];
    rest.extend(asks.as_mut());
    let mut is_short = false;
    for line in rest.iter_mut().flat_map(|list| &mut list.lines) {
        is_short |= !std::mem::take(&mut line.next).is_empty();
    }
    let lines: usize = rest.iter().map(|list| list.left_out).sum();
    let lines = lines + attention.left_out + issues.projects_left_out;
    // Which command lists what no limit reaches.
    let is_past = |lists: &[&Lines]| {
        let mut lists = lists.iter();
        lists.any(|list| list.lines.len() + list.left_out > MOST_LINES)
    };
    let is_past_projects = issues.projects.len() + issues.projects_left_out > MOST_LINES;
    let past: Vec<&str> = [
        (is_past(&[&sessions.agents_working]), "session_list"),
        (
            is_past(&[&runs.running, &runs.waiting, &runs.ended]),
            "run_list",
        ),
        (is_past(&[&scheduled.active]), "scheduled_list"),
        (
            is_past(&[&issues.in_progress, &issues.look]) || is_past_projects,
            "issue_list",
        ),
        (
            asks.as_ref().is_some_and(|asks| is_past(&[asks])),
            "ask_list",
        ),
    ]
    .into_iter()
    .filter_map(|(is_past, command)| is_past.then_some(command))
    .collect();
    shown.shortened = shortened(
        [
            (lines > 0).then(|| {
                let past = match past.is_empty() {
                    true => String::new(),
                    false => format!(", to {MOST_LINES}, and all of them {}", past.join(", ")),
                };
                format!("{lines} more lines: limit, for each list{past}")
            }),
            is_short.then(|| "next outside attention: full".to_owned()),
        ]
        .into_iter()
        .flatten(),
    );
}

/// Whether a session's agent waits for an answer, by its screen or by a report
/// nobody has seen.
fn is_asking(session: &SessionSummary) -> bool {
    let report = session.report.as_ref().filter(|report| !report.seen);
    matches!(session.state, SessionState::NeedsInput)
        || report.is_some_and(|report| matches!(report.report.kind, ReportKind::NeedsInput))
}

/// Why a session needs attention: its agent asks something, or reported
/// something nobody has seen.
fn session_attention(session: &SessionSummary) -> Option<Found> {
    let report = session.report.as_ref().filter(|report| !report.seen);
    // A question on screen dates from the screen's last change.
    let at = report
        .and_then(|report| milliseconds(report.report.at))
        .or_else(|| session.last_output.and_then(seconds));
    let why = if matches!(session.state, SessionState::NeedsInput) {
        let question = session
            .panes
            .iter()
            .find_map(|pane| pane.waiting.as_deref());
        match (question, report) {
            (Some(question), _) => format!("needs input: {question}"),
            (None, Some(report)) => format!("needs input: {}", report.report.summary),
            (None, None) => "needs input".to_owned(),
        }
    } else {
        let report = report?;
        let kind = match report.report.kind {
            ReportKind::Finished => "finished",
            ReportKind::NeedsInput => "needs input",
        };
        format!("{kind}, not seen: {}", report.report.summary)
    };
    Some(Found {
        line: session_line(session, why, at),
        at,
    })
}

fn session_line(session: &SessionSummary, why: String, at: Option<Timestamp>) -> AttentionLine {
    AttentionLine {
        reference: session.id.clone(),
        name: cut(&session.name),
        why: cut(&why),
        at: at.map(rfc3339),
        next: format!("ahjo session show {}", shell_word(&session.id)),
    }
}

fn run_line(run: &RunSummary, why: String, at: Option<Timestamp>) -> AttentionLine {
    let why = match (why.is_empty(), run.issue.is_empty()) {
        (_, true) => why,
        (true, false) => format!("for {}", run.issue),
        (false, false) => format!("{why}, for {}", run.issue),
    };
    AttentionLine {
        reference: run.run_id.clone(),
        name: cut(&format!("{} #{}", run.relay_slug, run.number)),
        why: cut(&why),
        at: at.map(rfc3339),
        next: format!("ahjo run show {}", shell_word(&run.run_id)),
    }
}

fn issue_line(item: &Line, why: &str) -> AttentionLine {
    AttentionLine {
        reference: item.id.clone(),
        name: cut(&item.title),
        why: cut(why),
        at: None,
        next: format!("ahjo issue show {}", shell_word(&item.id)),
    }
}

fn ask_found(ask: &WaitingAsk) -> Found {
    let at = ask.updated_at.parse::<Timestamp>().ok();
    Found {
        line: AttentionLine {
            reference: ask.id.clone(),
            name: cut(&ask.title),
            why: cut(&format!("{}, on the desk {}", ask.kind, ask.desk)),
            at: at.map(rfc3339),
            next: format!("desk show {}", shell_word(&ask.id)),
        },
        at,
    }
}

fn by_priority(mut lines: Vec<(u8, AttentionLine)>) -> Vec<Found> {
    lines.sort_by(|a, b| (a.0, &a.1.reference).cmp(&(b.0, &b.1.reference)));
    let lines = lines.into_iter();
    lines.map(|(_, line)| Found { line, at: None }).collect()
}

fn newest_first(found: &mut [Found]) {
    found.sort_by_key(|found| std::cmp::Reverse(found.at));
}

fn bounded(found: Vec<Found>, most: usize) -> Lines {
    let left_out = found.len().saturating_sub(most);
    Lines {
        lines: found
            .into_iter()
            .take(most)
            .map(|found| found.line)
            .collect(),
        left_out,
    }
}

/// `at` to the second, as RFC 3339.
fn rfc3339(at: Timestamp) -> String {
    at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn seconds(at: u64) -> Option<Timestamp> {
    Timestamp::from_second(i64::try_from(at).ok()?).ok()
}

fn milliseconds(at: u64) -> Option<Timestamp> {
    Timestamp::from_millisecond(i64::try_from(at).ok()?).ok()
}

/// `text` on one line, cut to [`TEXT`] characters.
fn cut(text: &str) -> String {
    let line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(TEXT) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line,
    }
}

/// `word` as a shell reads it back: as it is when it is plain, else in
/// single quotes.
fn shell_word(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:@%+=,#".contains(c));
    if plain {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests;
