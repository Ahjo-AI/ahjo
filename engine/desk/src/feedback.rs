//! What may be said of a round: the user's answer and marks, and comments.

use std::collections::{BTreeMap, BTreeSet};

use ahjo_core::Error;
use ahjo_desk_model::{
    Answer, Ask, Comment, Copied, GrillAnswer, Mark, MarkKind, Posted, Round, Status, Verdict,
};

use crate::copies::is_hash;
use crate::draft::{TEXT, bad, check_session, is_id, required, text};

/// How many characters around a marked text it keeps.
const AROUND: usize = 40;

/// How many files one answer takes.
const FILES: usize = 20;

/// What whoever writes had in front of them. A write meant for another round
/// is refused, and one that replaces what is there is refused when anything
/// changed since.
#[derive(Clone, Copy, Debug, Default)]
pub struct Seen {
    pub round: Option<i64>,
    pub revision: Option<i64>,
    /// The stored answer, by its change; 0 for none.
    pub stored: i64,
}

#[derive(Clone, Debug)]
pub struct DraftAnswer {
    pub by: String,
    pub via: Option<String>,
    pub verdict: Verdict,
    pub options: Vec<String>,
    pub comment: String,
    /// To a grilling round's questions, by their ids.
    pub answers: BTreeMap<String, GrillAnswer>,
    pub attachments: Vec<Copied>,
}

/// Something said under an ask, by the user or an agent.
#[derive(Clone, Debug)]
pub struct DraftComment {
    pub author: String,
    pub is_user: bool,
    pub session: Option<String>,
    pub text: String,
}

impl Seen {
    pub(crate) fn check(self, ask: &Ask) -> Result<(), Error> {
        match (self.round, self.revision) {
            (Some(round), _) if round != ask.now.round => Err(Error::new(
                "old_round",
                format!(
                    "Ask round changed; reload before saving: {} is at round {}, not {round}",
                    ask.id, ask.now.round
                ),
            )),
            (_, Some(revision)) if revision != ask.revision => Err(Error::new(
                "ask_changed",
                format!(
                    "Ask changed; reload before saving: {} is at change {}, not {revision}",
                    ask.id, ask.revision
                ),
            )),
            _ => Ok(()),
        }
    }
}

/// Refuses what changes a notice the user closed.
pub(crate) fn check_is_not_over(ask: &Ask) -> Result<(), Error> {
    match ask.now.posted.is_notice() && ask.now.status == Status::Closed {
        true => Err(bad(format!("The work on {} is closed", ask.id))),
        false => Ok(()),
    }
}

/// Refuses an ask that no longer waits for an answer.
pub fn check_is_open(ask: &Ask) -> Result<(), Error> {
    let why = match ask.now.status {
        Status::Open => return Ok(()),
        Status::Answered => {
            "is answered: only the user changes an answer, on the Desk itself".into()
        }
        status => format!("is {}: it takes no answer", status.word()),
    };
    Err(Error::new("not_open", format!("{} {why}", ask.id)))
}

impl DraftAnswer {
    /// The answer, if the round `ask` is at takes it.
    pub(crate) fn checked(self, ask: &Ask) -> Result<Answer, Error> {
        check_is_not_over(ask)?;
        let round = &ask.now;
        self.check_kind(ask)?;
        let offered = &round.posted.options;
        if !(self.options.iter()).all(|name| offered.iter().any(|option| option.name == *name)) {
            return Err(bad("Unknown selected option"));
        }
        text(&self.comment, "Answer comment", TEXT)?;
        text(self.via.as_deref().unwrap_or(""), "via", 200)?;
        let answers = self.grill_answers(round)?;
        files(&self.attachments)?;
        let has_files = !self.attachments.is_empty();
        let (has_pick, has_words) = (!self.options.is_empty(), !self.comment.trim().is_empty());
        let has_marks = !round.marks.is_empty();
        let has_reason = has_words
            || round.marks.iter().any(|mark| mark.kind.is_on_text())
            || (round.posted.is_notice() && has_marks);
        let refused = match self.verdict {
            Verdict::Pick if !has_pick => "Choose at least one option",
            Verdict::SendBack if !has_reason => "Send back needs a reason",
            Verdict::Marks if has_pick => "Marks alone carry no option; pick instead",
            Verdict::Elsewhere if has_pick => "An answer given elsewhere carries no option",
            verdict if has_pick && verdict != Verdict::Pick => "Only pick carries an option",
            Verdict::Marks
                if !has_words
                    && !has_marks
                    && !has_files
                    && !round.comments.iter().any(|c| c.is_user) =>
            {
                "Mark something or write a word to send without a verdict"
            }
            Verdict::Grill if answers.is_empty() && !has_words && !has_marks && !has_files => {
                "Answer at least one question, mark something or write a word"
            }
            _ => {
                return Ok(Answer {
                    by: self.by,
                    via: self.via,
                    verdict: self.verdict,
                    options: self.options,
                    comment: self.comment,
                    answers,
                    attachments: self.attachments,
                    at: String::new(),
                });
            }
        };
        Err(bad(refused))
    }

    /// The answer, if the round `ask` is at takes it with `marks` in place of
    /// those there, which `ask` then has.
    pub(crate) fn checked_with(
        self,
        ask: &mut Ask,
        marks: Option<Vec<Mark>>,
    ) -> Result<Answer, Error> {
        if let Some(given) = marks {
            check_is_not_over(ask)?;
            ask.now.marks = self::marks(given, &ask.now)?;
        }
        self.checked(ask)
    }

    /// The answer to a hands job whose check passed.
    pub(crate) fn of_a_job(self) -> Answer {
        Answer {
            by: self.by,
            via: self.via,
            verdict: Verdict::Acknowledge,
            options: Vec::new(),
            comment: self.comment.trim().to_owned(),
            answers: BTreeMap::new(),
            attachments: self.attachments,
            at: String::new(),
        }
    }

    /// Refuses a verdict that another kind of ask takes ([`verdicts`]).
    fn check_kind(&self, ask: &Ask) -> Result<(), Error> {
        let posted = &ask.now.posted;
        let is_closing = self.verdict == Verdict::CloseWork;
        if posted.is_notice() {
            if !is_closing && self.verdict != Verdict::SendBack {
                return Err(bad(
                    "A completion notice takes Close work or Send back: reload the page",
                ));
            }
            return match ask.now.status {
                Status::Open => Ok(()),
                status => {
                    let how = match status {
                        Status::Answered => "sent back",
                        other => other.word(),
                    };
                    Err(bad(format!(
                        "{} is {how}: its next round can be answered",
                        ask.id
                    )))
                }
            };
        }
        if is_closing {
            return Err(bad("Close work answers a completion notice"));
        }
        let is_grill = !posted.questions.is_empty();
        let is_made = matches!(self.verdict, Verdict::SendBack | Verdict::Elsewhere)
            || (is_grill && self.verdict == Verdict::Grill);
        if posted.folder.is_some() && !is_made {
            return Err(bad(
                "A hands job is answered with Done, which checks out/ first",
            ));
        }
        if is_grill && !matches!(self.verdict, Verdict::Grill | Verdict::Elsewhere) {
            return Err(bad(
                "This page is out of date and does not show the questions: reload it",
            ));
        }
        if self.verdict == Verdict::Grill && !is_grill {
            return Err(bad("Grill answers need a grilling round"));
        }
        Ok(())
    }

    /// What was answered to each question, without those skipped.
    fn grill_answers(&self, round: &Round) -> Result<BTreeMap<String, GrillAnswer>, Error> {
        if self.verdict != Verdict::Grill {
            return match self.answers.is_empty() {
                true => Ok(BTreeMap::new()),
                false => Err(bad("Grill answers need a grilling round")),
            };
        }
        let mut answers = BTreeMap::new();
        for (id, given) in &self.answers {
            let question = (round.posted.questions.iter())
                .find(|question| question.id == *id)
                .ok_or_else(|| bad(format!("Unknown question {id}")))?;
            if let Some(pick) = &given.pick
                && !question.options.iter().any(|option| option.name == *pick)
            {
                return Err(bad(format!("Unknown option for {id}")));
            }
            text(&given.comment, "Answer comment", TEXT)?;
            let comment = given.comment.trim().to_owned();
            if given.pick.is_some() || !comment.is_empty() {
                let answer = GrillAnswer {
                    pick: given.pick.clone(),
                    comment,
                    rec: given.rec && given.pick.is_some(),
                };
                answers.insert(id.clone(), answer);
            }
        }
        Ok(answers)
    }
}

/// The verdicts that an ask like `posted` takes, as [`DraftAnswer`] checks
/// them, without the one of a job whose check passed.
pub fn verdicts(posted: &Posted) -> &'static [Verdict] {
    use Verdict::{
        Accept, Acknowledge, CloseWork, Elsewhere, Grill, Marks, Pick, Reject, SendBack,
    };
    if posted.is_notice() {
        &[CloseWork, SendBack]
    } else if !posted.questions.is_empty() {
        &[Grill, Elsewhere]
    } else if posted.folder.is_some() {
        &[SendBack, Elsewhere]
    } else if posted.options.is_empty() {
        &[Accept, SendBack, Reject, Acknowledge, Marks, Elsewhere]
    } else {
        &[
            Pick,
            Accept,
            SendBack,
            Reject,
            Acknowledge,
            Marks,
            Elsewhere,
        ]
    }
}

impl DraftComment {
    pub(crate) fn checked(self) -> Result<Comment, Error> {
        check_session(self.session.as_deref(), None)?;
        let author = required(Some(&self.author), "Author", 200)?;
        let said = required(Some(&self.text), "Comment", TEXT)?;
        Ok(Comment {
            author,
            is_user: self.is_user,
            session: self.session,
            text: said.trim().to_owned(),
            at: String::new(),
        })
    }
}

/// Refuses files that are too many, or whose names would not do as files'.
fn files(attachments: &[Copied]) -> Result<(), Error> {
    if attachments.len() > FILES {
        return Err(bad(format!("An answer takes {FILES} files at most")));
    }
    for Copied { name, hash, .. } in attachments {
        let is_plain = |c: char| !c.is_control() && !r#"/\<>:"|?*"#.contains(c);
        let is_name = name.len() <= 200 && name.chars().all(is_plain);
        if !is_name
            || name.is_empty()
            || name.ends_with(['.', ' '])
            || is_device(name)
            || !is_hash(hash)
        {
            return Err(bad(format!("{name:?} is no name for an attached file")));
        }
    }
    Ok(())
}

/// Whether Windows opens a device by this name, whatever follows its first dot.
fn is_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let stem = stem.to_ascii_uppercase();
    let is_port = |port: &str| {
        let number = stem.strip_prefix(port);
        number.is_some_and(|n| {
            matches!(n.chars().next(), Some('0'..='9' | '¹' | '²' | '³')) && n.chars().count() == 1
        })
    };
    matches!(&*stem, "CON" | "PRN" | "AUX" | "NUL") || is_port("COM") || is_port("LPT")
}

/// The marks, if they are on what `round` shows, those on its document with
/// the words they are on.
pub(crate) fn marks(mut marks: Vec<Mark>, round: &Round) -> Result<Vec<Mark>, Error> {
    let mut seen = BTreeSet::new();
    if !marks
        .iter()
        .all(|mark| is_id(&mark.id) && seen.insert(mark.id.as_str()))
    {
        return Err(bad("Marks need unique IDs"));
    }
    let doc: Option<Vec<char>> = (round.posted.doc.as_ref()).map(|doc| doc.text.chars().collect());
    for mark in &mut marks {
        text(&mark.text, "Mark text", 8000)?;
        let is_color = |color: &str| {
            color.strip_prefix('#').is_some_and(|digits| {
                digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit())
            })
        };
        if mark.color.as_deref().is_some_and(|color| !is_color(color)) {
            return Err(bad("Mark color must be #rrggbb"));
        }
        match (mark.kind.is_on_text(), &doc) {
            (true, Some(doc)) => anchor(mark, doc)?,
            (true, None) => return Err(bad("Text marks need a document")),
            (false, _) => check_on_media(mark, round)?,
        }
    }
    Ok(marks)
}

/// Adds the words a mark is on, their line and what stands around them, so
/// that the mark reads alone and is found again in a later text.
fn anchor(mark: &mut Mark, doc: &[char]) -> Result<(), Error> {
    let (start, end) = match (mark.start, mark.end) {
        (Some(start), Some(end)) if start < end && end <= doc.len() => (start, end),
        _ => {
            return Err(bad(
                "A text mark needs 0 <= start < end within the document",
            ));
        }
    };
    let words = |from: usize, to: usize| doc[from..to].iter().collect::<String>();
    let quote = words(start, end);
    if mark.quote.as_ref().is_some_and(|given| *given != quote) {
        return Err(bad("Mark quote does not match the document"));
    }
    mark.quote = Some(quote);
    mark.line = Some(doc[..start].iter().filter(|c| **c == '\n').count() + 1);
    mark.before = Some(words(start.saturating_sub(AROUND), start));
    mark.after = Some(words(end, doc.len().min(end + AROUND)));
    Ok(())
}

fn check_on_media(mark: &Mark, round: &Round) -> Result<(), Error> {
    if !(round.posted.all_media()).any(|item| Some(&item.id) == mark.media.as_ref()) {
        return Err(bad("Mark references unknown media"));
    }
    if (mark.kind == MarkKind::Stamp) != mark.stamp.is_some() {
        return Err(bad("A stamp mark says keep, lose or unclear in \"stamp\""));
    }
    text(
        mark.selector.as_deref().unwrap_or(""),
        "Mark selector",
        1000,
    )?;
    text(mark.quote.as_deref().unwrap_or(""), "Mark quote", 2000)?;
    let is_share = |value: &f64| (0. ..=1.).contains(value);
    if mark.points.is_empty() || !mark.points.iter().flatten().all(is_share) {
        return Err(bad("Mark points must be normalized 0..1 coordinate pairs"));
    }
    if (mark.time).is_some_and(|time| !(0. ..=1e12).contains(&time)) {
        return Err(bad("Video time must be nonnegative seconds"));
    }
    Ok(())
}
