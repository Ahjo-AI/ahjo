use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::option::own_label;
use crate::{Choice, Copied, Mark, MarkKind, Question, Round, Status, one_line};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Answer {
    /// The user's name.
    pub by: String,
    /// What it was given in, as that said of itself: no proof of who typed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    pub verdict: Verdict,
    /// The names of the options picked.
    pub options: Vec<String>,
    pub comment: String,
    /// To a grilling round: each answered question's, by its id. One left out was skipped.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub answers: BTreeMap<String, GrillAnswer>,
    /// Files the user sent with it, which the desk has copies of.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Copied>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub at: String,
}

/// The answer to one question: an option, words, or both.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
#[schemars(deny_unknown_fields)]
pub struct GrillAnswer {
    /// The option's name.
    pub pick: Option<String>,
    pub comment: String,
    /// Whether it was picked by taking every recommendation left, not on its own.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub rec: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Verdict {
    /// Of a document: move on.
    #[serde(rename = "accept")]
    Accept,
    /// Another round, with a comment or marks saying why.
    #[serde(rename = "send back")]
    SendBack,
    /// One or more of the options.
    #[serde(rename = "pick")]
    Pick,
    #[serde(rename = "acknowledge")]
    Acknowledge,
    #[serde(rename = "reject")]
    Reject,
    /// No verdict: the marks and words are the answer.
    #[serde(rename = "marks")]
    Marks,
    /// A grilling round's answers.
    #[serde(rename = "grill")]
    Grill,
    /// Given in the agent's session or by voice.
    #[serde(rename = "elsewhere")]
    Elsewhere,
    /// Of a completion notice: the work is over.
    #[serde(rename = "close work")]
    CloseWork,
}

impl Answer {
    /// Whose it is, and what it was given in when that said so: `Robin (on
    /// ChatGPT)`.
    pub fn signed(&self) -> String {
        format!("{}{}", self.by, self.given_on())
    }

    /// What it was given in, to follow the user's name: ` (on ChatGPT)`.
    /// Nothing where the user pressed it on the desk itself.
    pub fn given_on(&self) -> String {
        given_on(self.via.as_deref())
    }

    /// What it makes of the ask.
    pub fn status(&self) -> Status {
        match self.verdict {
            Verdict::CloseWork => Status::Closed,
            _ => Status::Answered,
        }
    }
}

/// What an answer that an agent records in a terminal for the user says it was
/// given in: whoever recorded it tells the session that asked.
pub const COMMAND_LINE: &str = "the command line";

/// How every reader is told that an answer was not pressed on the desk
/// itself: ` (on ChatGPT)`, or nothing where it was.
pub fn given_on(via: Option<&str>) -> String {
    via.map_or_else(String::new, |via| format!(" (on {})", one_line(via)))
}

impl Round {
    /// What its line in a list says: its answer, else its title.
    pub fn says(&self) -> String {
        one_line(&match (self.answer_words(), &self.answer) {
            (Some(words), Some(answer)) => words + &answer.given_on(),
            _ => self.posted.title.clone(),
        })
    }

    /// Of an answer without a verdict: what is the answer, and what is not.
    pub fn without_verdict(&self) -> Option<String> {
        let answer = self.answer.as_ref()?;
        (answer.verdict == Verdict::Marks).then(|| {
            let others = match self.comments.iter().all(|said| said.is_user) {
                true => "",
                false => "; what others said is no part of it",
            };
            let by = one_line(&answer.by);
            format!(
                "No verdict: the marks and {by}'s own words and comments are the answer{others}."
            )
        })
    }

    /// The answer in a few words, without its comment: `picked Oak + 2 pins`.
    pub fn answer_words(&self) -> Option<String> {
        let answer = self.answer.as_ref()?;
        let files = match answer.attachments.len() {
            0 => String::new(),
            1 => " + 1 file".into(),
            count => format!(" + {count} files"),
        };
        let has_doc = self.posted.doc.is_some();
        let is_job = self.posted.folder.is_some();
        let words = match answer.verdict {
            Verdict::Pick => format!("picked {}", answer.options.join(", ")),
            Verdict::Accept if has_doc => "move on".into(),
            Verdict::Accept => "accept".into(),
            Verdict::SendBack if is_job => "can't do this".into(),
            Verdict::SendBack if has_doc => "another round".into(),
            Verdict::SendBack => "send back".into(),
            Verdict::Acknowledge if is_job => {
                let check = self.check.as_ref().map(|check| check.summary.as_str());
                format!("done, {}", check.unwrap_or("checked"))
            }
            Verdict::Acknowledge => "acknowledge".into(),
            Verdict::Reject => "reject".into(),
            Verdict::Grill => {
                let (given, asked) = (answer.answers.len(), self.posted.questions.len());
                format!("answered {given} of {asked} questions")
            }
            Verdict::Elsewhere => "answered elsewhere".into(),
            Verdict::CloseWork => "closed the work".into(),
            Verdict::Marks if self.marks.is_empty() => match answer.comment.trim() {
                "" if !files.is_empty() => return Some(files.trim_start_matches(" + ").into()),
                _ => "words only".into(),
            },
            Verdict::Marks => {
                let count = counted(self.media_marks());
                let marks = match count {
                    Some(count) => format!("marks only ({count})"),
                    None => "marks only".into(),
                };
                return Some(marks + &files);
            }
        };
        Some(words + &added(self.media_marks()) + &files)
    }

    /// What was answered to one question, and what was marked on its
    /// pictures.
    pub fn grill_words(&self, question: &Question) -> String {
        let marks = self.question_marks(question);
        let given = (self.answer.as_ref()).and_then(|answer| answer.answers.get(&question.id));
        let (given, marked) = (given, added(marks.iter().copied()));
        let Some(given) = given else {
            return match counted(marks.iter().copied()) {
                Some(count) => format!("{count} only"),
                None => "skipped".into(),
            };
        };
        let comment = one_line(&given.comment);
        let Some(pick) = &given.pick else {
            return format!("wrote \"{comment}\"{marked}");
        };
        let how = match given.rec {
            true => "took the recommendation, ",
            false => "picked ",
        };
        let picked = (question.options.iter())
            .position(|option| option.name == *pick)
            .map_or_else(|| pick.clone(), |at| option_text(&question.options, at));
        match comment.is_empty() {
            true => format!("{how}{picked}{marked}"),
            false => format!("{how}{picked}{marked} — \"{comment}\""),
        }
    }
}

/// `B. Oak` for the second option, or its name alone when that brings its
/// own letter or number: never both.
pub fn option_text(options: &[Choice], at: usize) -> String {
    let name = &options[at].name;
    if own_label(name).is_some() {
        return name.clone();
    }
    let letter = u8::try_from(at).ok().filter(|at| *at < 26);
    let label = letter.map_or('?', |at| char::from(b'A' + at));
    format!("{label}. {name}")
}

/// `5 pins`, or `3 marks` when not all are pins, given for each mark whether
/// it is one: an answer's line names them, so that no reader misses them.
pub fn marks_counted(marks: impl Iterator<Item = bool>) -> Option<String> {
    let (mut count, mut are_pins) = (0, true);
    for is_pin in marks {
        count += 1;
        are_pins &= is_pin;
    }
    let word = if are_pins { "pin" } else { "mark" };
    match count {
        0 => None,
        1 => Some(format!("1 {word}")),
        _ => Some(format!("{count} {word}s")),
    }
}

fn counted<'a>(marks: impl Iterator<Item = &'a Mark>) -> Option<String> {
    marks_counted(marks.map(|mark| mark.kind == MarkKind::Pin))
}

fn added<'a>(marks: impl Iterator<Item = &'a Mark>) -> String {
    counted(marks).map_or_else(String::new, |count| format!(" + {count}"))
}
