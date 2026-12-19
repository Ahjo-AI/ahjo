//! What is asked of the store, and what it refuses. An agent acts on a
//! refusal's words, so they are those of the desk before this one.

use ahjo_core::Error;

use crate::ask::{Ask, Choice, Posted, Session, Tmux, Verdict};

/// The most characters a long text holds.
const TEXT: usize = 100_000;
/// The kinds an ask may have, as an unknown one is told.
const KINDS: &str = "look, decide, do, grill, hands or completion";

/// A round to post. What a round of an ask leaves out it takes from the
/// round before.
#[derive(Clone, Debug, Default)]
pub struct Draft {
    pub bead: Option<String>,
    pub kind: Option<String>,
    pub title: Option<String>,
    pub question: Option<String>,
    pub recommend: Option<String>,
    pub project: Option<String>,
    pub asked_by: Option<String>,
    pub session: Option<Session>,
    pub options: Vec<DraftChoice>,
}

#[derive(Clone, Debug, Default)]
pub struct DraftChoice {
    pub name: Option<String>,
    pub why: Option<String>,
}

#[derive(Clone, Debug)]
pub struct DraftAnswer {
    /// The round the user was looking at: an older one is refused.
    pub round: i64,
    pub by: String,
    pub via: Option<String>,
    pub verdict: Verdict,
    pub options: Vec<String>,
    pub comment: String,
}

pub(crate) fn bad(message: impl Into<String>) -> Error {
    Error::new("bad_ask", message)
}

/// `value` if it is text a record may hold.
fn text(value: &str, field: &str, limit: usize) -> Result<(), Error> {
    if value.contains('\0') || value.chars().count() > limit {
        return Err(bad(format!(
            "{field} must be text up to {limit} characters"
        )));
    }
    Ok(())
}

fn required(value: Option<&str>, field: &str, limit: usize) -> Result<String, Error> {
    let value =
        value.ok_or_else(|| bad(format!("{field} must be text up to {limit} characters")))?;
    text(value, field, limit)?;
    if value.trim().is_empty() {
        return Err(bad(format!("{field} cannot be empty")));
    }
    Ok(value.to_owned())
}

impl Draft {
    /// The Bead and the round this makes, after `previous` when it is a
    /// round of an ask, on the desk called `desk`.
    pub(crate) fn checked(
        self,
        previous: Option<&Ask>,
        desk: &str,
    ) -> Result<(String, Posted), Error> {
        let before = previous.map(|ask| &ask.now.posted);
        let bead = match previous {
            Some(ask) if self.bead.as_ref().is_some_and(|bead| *bead != ask.bead) => {
                return Err(bad("A new round must keep the same Bead"));
            }
            Some(ask) => Some(ask.bead.clone()),
            None => self.bead,
        };
        let title = required(self.title.as_deref(), "Title", 2000)?;
        let bead = required(bead.as_deref(), "Bead", 200)?;
        if !is_bead(&bead) {
            return Err(bad("Invalid Bead ID"));
        }
        for (field, value) in [
            ("question", &self.question),
            ("recommend", &self.recommend),
            ("project", &self.project),
            ("asked_by", &self.asked_by),
        ] {
            text(value.as_deref().unwrap_or(""), field, TEXT)?;
        }
        if let Some(session) = &self.session {
            check_session(session)?;
        }
        let kind = self
            .kind
            .or(before.map(|before| before.kind.clone()))
            .unwrap_or_else(|| "look".into());
        match kind.as_str() {
            "look" | "decide" | "do" => {}
            "grill" | "hands" | "completion" => {
                return Err(Error::new(
                    "not_yet",
                    format!("This desk does not take a {kind} ask yet"),
                ));
            }
            _ => return Err(bad(format!("Kind must be {KINDS}"))),
        }
        let mut options: Vec<Choice> = Vec::new();
        for option in self.options {
            let name = required(option.name.as_deref(), "Option name", 2000)?;
            let why = option.why.unwrap_or_default();
            text(&why, "Option reason", TEXT)?;
            options.push(Choice { name, why });
        }
        for (at, option) in options.iter().enumerate() {
            if options[..at].iter().any(|other| other.name == option.name) {
                return Err(bad("Option names must be unique"));
            }
        }
        let posted = Posted {
            kind,
            question: self.question.unwrap_or_else(|| title.clone()),
            title,
            recommend: self.recommend.unwrap_or_default(),
            project: self
                .project
                .or(before.map(|before| before.project.clone()))
                .unwrap_or_else(|| desk.to_owned()),
            asked_by: self
                .asked_by
                .or(before.map(|before| before.asked_by.clone()))
                .unwrap_or_else(|| "agent".into()),
            session: self
                .session
                .or(before.and_then(|before| before.session.clone())),
            options,
        };
        Ok((bead, posted))
    }
}

impl DraftAnswer {
    /// Refuses what the round `ask` is at does not take.
    pub(crate) fn check(&self, ask: &Ask) -> Result<(), Error> {
        if self.round != ask.now.number {
            return Err(Error::new(
                "old_round",
                format!(
                    "Ask round changed; reload before saving: {} is at round {}, not {}",
                    ask.id, ask.now.number, self.round
                ),
            ));
        }
        let offered = &ask.now.posted.options;
        if !(self.options.iter()).all(|name| offered.iter().any(|option| option.name == *name)) {
            return Err(bad("Unknown selected option"));
        }
        text(&self.comment, "Answer comment", TEXT)?;
        text(self.via.as_deref().unwrap_or(""), "via", 200)?;
        let (has_pick, has_words) = (!self.options.is_empty(), !self.comment.trim().is_empty());
        let refused = match self.verdict {
            Verdict::Pick if !has_pick => "Choose at least one option",
            Verdict::SendBack if !has_words => "Send back needs a reason",
            Verdict::Marks if has_pick => "Marks alone carry no option; pick instead",
            Verdict::Elsewhere if has_pick => "An answer given elsewhere carries no option",
            Verdict::Marks if !has_words => {
                "Mark something or write a word to send without a verdict"
            }
            _ => return Ok(()),
        };
        Err(bad(refused))
    }
}

fn is_bead(bead: &str) -> bool {
    bead.starts_with(|c: char| c.is_ascii_alphanumeric())
        && (bead.chars()).all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

fn check_session(session: &Session) -> Result<(), Error> {
    text(&session.name, "Session", 200)?;
    if session.name.is_empty()
        || session
            .name
            .contains(|c: char| c < ' ' || c == ':' || c == '.')
    {
        return Err(bad("A session is a tmux session name"));
    }
    let is_numbered = |id: &str, sign: char| {
        id.strip_prefix(sign)
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    let is_known = |tmux: &Tmux| {
        tmux.socket.starts_with('/')
            && tmux.socket.chars().count() <= 500
            && is_numbered(&tmux.id, '$')
            && is_numbered(&tmux.pane, '%')
    };
    match &session.tmux {
        Some(tmux) if !is_known(tmux) => Err(bad(
            "tmux is the session's socket, id, created and pane, beside its name",
        )),
        _ => Ok(()),
    }
}
