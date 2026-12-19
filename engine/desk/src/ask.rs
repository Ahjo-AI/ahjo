//! An ask as it reads: what its records add up to.

use serde::{Deserialize, Serialize};

/// One ask, with every round of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    /// Its desk's prefix and its number, such as `Q12`: never used again.
    pub id: String,
    pub bead: String,
    /// The current round.
    pub now: Round,
    /// The rounds before, oldest first, each as it was left.
    pub history: Vec<Round>,
    /// The desk's change number when anything last happened to it.
    pub revision: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Round {
    pub number: i64,
    pub status: Status,
    pub posted: Posted,
    /// When it was posted, and when anything last happened to it (RFC 3339).
    pub posted_at: String,
    pub updated_at: String,
    /// The newest answer, with when it was given.
    pub answer: Option<Answer>,
}

/// What a round shows. This is how it is stored, so a field added later is
/// one that older rounds may lack.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Posted {
    pub kind: String,
    pub title: String,
    pub question: String,
    pub recommend: String,
    pub project: String,
    pub asked_by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<Session>,
    pub options: Vec<Choice>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub name: String,
    pub why: String,
}

/// The tmux session an ask came from, where its answer is told.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub name: String,
    /// Finds the session after it is renamed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmux: Option<Tmux>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tmux {
    pub socket: String,
    pub id: String,
    pub created: i64,
    pub pane: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Open,
    Answered,
    Closed,
    Withdrawn,
    Dropped,
}

impl Status {
    pub fn word(self) -> &'static str {
        match self {
            Status::Open => "open",
            Status::Answered => "answered",
            Status::Closed => "closed",
            Status::Withdrawn => "withdrawn",
            Status::Dropped => "dropped",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    /// The user's name, as the server's config gives it.
    pub by: String,
    /// What it was given in, as that said of itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    pub verdict: Verdict,
    /// The names of the options picked.
    pub options: Vec<String>,
    pub comment: String,
    /// When it was given: the record's own time.
    #[serde(skip)]
    pub at: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Verdict {
    #[serde(rename = "accept")]
    Accept,
    #[serde(rename = "send back")]
    SendBack,
    #[serde(rename = "pick")]
    Pick,
    #[serde(rename = "acknowledge")]
    Acknowledge,
    #[serde(rename = "reject")]
    Reject,
    /// No verdict: the words are the answer.
    #[serde(rename = "marks")]
    Marks,
    /// Given in the agent's session or by voice.
    #[serde(rename = "elsewhere")]
    Elsewhere,
}

impl Answer {
    /// The answer in words, such as `picked Oak — "the lighter one"`.
    pub fn words(&self) -> String {
        let verdict = self.verdict_words();
        match self.comment.is_empty() {
            true => verdict,
            false => format!("{verdict} — \"{}\"", self.comment),
        }
    }

    /// The answer in words without its comment.
    pub fn verdict_words(&self) -> String {
        match self.verdict {
            Verdict::Accept => "accept".into(),
            Verdict::SendBack => "send back".into(),
            Verdict::Pick => format!("picked {}", self.options.join(", ")),
            Verdict::Acknowledge => "acknowledge".into(),
            Verdict::Reject => "reject".into(),
            Verdict::Marks => "words only".into(),
            Verdict::Elsewhere => "answered elsewhere".into(),
        }
    }
}

impl Ask {
    /// What its line in a list says: its answer, else its title.
    pub fn says(&self) -> String {
        one_line(&match &self.now.answer {
            Some(answer) => answer.verdict_words(),
            None => self.now.posted.title.clone(),
        })
    }
}

/// Every word of `text`, on one line.
pub fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
