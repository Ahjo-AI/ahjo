//! Asks as an agent reads them: one thing a line, in the fewest words.

use ahjo_desk_contract::{Ask, AskLine, Round, Status, Verdict};

pub fn word(status: Status) -> &'static str {
    match status {
        Status::Open => "open",
        Status::Answered => "answered",
        Status::Closed => "closed",
        Status::Withdrawn => "withdrawn",
        Status::Dropped => "dropped",
    }
}

/// An ask's line in a list.
pub fn line(ask: &AskLine) -> String {
    one(&ask.id, &ask.kind, &ask.bead, ask.status, &ask.says)
}

/// The same line, of an ask just changed.
pub fn summary(ask: &Ask) -> String {
    one(&ask.id, &ask.now.kind, &ask.bead, ask.now.status, &ask.says)
}

/// Agents read the counts by their place. This desk takes no comments or
/// marks yet, so there are none.
fn one(id: &str, kind: &str, bead: &str, status: Status, says: &str) -> String {
    let status = word(status);
    format!("{id} {kind} {bead} {status}: {says} · 0 comments · 0 marks")
}

pub fn all_rounds(ask: &Ask) -> String {
    let rounds = std::iter::once(&ask.now).chain(ask.history.iter().rev());
    let shown: Vec<String> = rounds.map(|it| round(ask, it)).collect();
    shown.join("\n\n")
}

/// One round of `ask`.
pub fn round(ask: &Ask, round: &Round) -> String {
    let mut lines = vec![format!(
        "{} round {} {} {} {}: {}",
        ask.id,
        round.round,
        round.kind,
        ask.bead,
        word(round.status),
        one_line(&round.title)
    )];
    if !round.question.is_empty() && round.question != round.title {
        lines.push(one_line(&round.question));
    }
    for option in &round.options {
        let (name, why) = (one_line(&option.name), one_line(&option.why));
        lines.push(format!("Option {name}: {why}"));
    }
    if !round.recommend.is_empty() {
        lines.push(format!("Recommend: {}", one_line(&round.recommend)));
    }
    if let Some(answer) = &round.answer {
        let via = match &answer.via {
            Some(via) => format!(" (on {})", one_line(via)),
            None => String::new(),
        };
        lines.push(format!("{}{via}: {}", answer.by, one_line(&answer.words)));
        if answer.verdict == Verdict::Marks {
            lines.push("No verdict: the words are the answer.".into());
        }
    }
    if round.round == ask.now.round && !ask.history.is_empty() {
        lines.push(format!(
            "Older rounds: desk show {} --all-rounds (or --round N)",
            ask.id
        ));
    }
    lines.join("\n")
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
