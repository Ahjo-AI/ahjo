//! What a round may hold, worked out from what was asked. An agent acts on a
//! refusal's words, so they are those of the desk before this one.

use std::path::Path;

use ahjo_core::Error;
use ahjo_desk_model::{
    AN_AGENT, Ask, Choice, Compare, Copied, Doc, Draft, DraftChoice, DraftDoc, DraftMedia,
    DraftQuestion, DraftReply, Ending, KINDS, Media, Notice, Posted, Question, Reply, Round,
    Status, Tmux,
};

use crate::copies::is_hash;
use crate::store::Desk;

/// The most characters a long text, and a document, hold.
pub(crate) const TEXT: usize = 100_000;
const DOC: usize = 200_000;
const TMUX: &str = "tmux is the session's socket, id, created and pane, beside its name";

pub(crate) fn bad(message: impl Into<String>) -> Error {
    Error::new("bad_ask", message)
}

/// `value` if it is text a record may hold.
pub(crate) fn text(value: &str, field: &str, limit: usize) -> Result<(), Error> {
    if value.contains('\0') || value.chars().count() > limit {
        return Err(bad(format!(
            "{field} must be text up to {limit} characters"
        )));
    }
    Ok(())
}

/// The text given, or none, checked.
fn optional(value: Option<String>, field: &str, limit: usize) -> Result<String, Error> {
    let value = value.unwrap_or_default();
    text(&value, field, limit)?;
    Ok(value)
}

pub(crate) fn required(value: Option<&str>, field: &str, limit: usize) -> Result<String, Error> {
    let value =
        value.ok_or_else(|| bad(format!("{field} must be text up to {limit} characters")))?;
    text(value, field, limit)?;
    if value.trim().is_empty() {
        return Err(bad(format!("{field} cannot be empty")));
    }
    Ok(value.to_owned())
}

/// What a draft is a round of, and beside.
pub(crate) struct Around<'a> {
    pub previous: Option<&'a Ask>,
    /// The other completion notices on its Bead, oldest first.
    pub notices: &'a [Ask],
    pub desk: &'a Desk,
}

impl Around<'_> {
    /// The Bead and the round that `draft` makes here.
    pub fn checked(&self, draft: Draft) -> Result<(String, Posted), Error> {
        let before = self.previous.map(|ask| &ask.now.posted);
        let bead = match self.previous {
            Some(ask) if draft.bead.as_ref().is_some_and(|bead| *bead != ask.bead) => {
                return Err(bad("A new round must keep the same Bead"));
            }
            Some(ask) => Some(ask.bead.clone()),
            None => draft.bead.clone(),
        };
        let kind = (draft.kind.clone())
            .or(before.map(|before| before.kind.clone()))
            .unwrap_or_else(|| "look".into());
        if let Some(before) = self.previous {
            keeps_to_notices(before, kind == "completion")?;
        }
        let title = required(draft.title.as_deref(), "Title", 2000)?;
        let bead = required(bead.as_deref(), "Bead", 200)?;
        if !is_bead(&bead) {
            return Err(bad("Invalid Bead ID"));
        }
        for (field, value) in [
            ("question", &draft.question),
            ("recommend", &draft.recommend),
            ("project", &draft.project),
            ("asked_by", &draft.asked_by),
        ] {
            text(value.as_deref().unwrap_or(""), field, TEXT)?;
        }
        check_session(draft.session.as_deref(), draft.tmux.as_ref())?;
        if !KINDS.contains(&kind.as_str()) {
            let [first @ .., last] = KINDS;
            return Err(bad(format!("Kind must be {} or {last}", first.join(", "))));
        }
        let given = draft.folder.as_deref();
        let folder = match kind == "hands" {
            true => {
                Some(self.job_folder(given.or(before.and_then(|before| before.folder.as_deref())))?)
            }
            false if given.is_some() => {
                return Err(bad("Only a hands ask has a job folder"));
            }
            false => None,
        };
        let notice = self.notice(&draft, &kind)?;

        let mut numbers = Numbers(0);
        let media = numbers.media(draft.media)?;
        let options = numbers.options(draft.options, "")?;
        let doc = draft.doc.map(document).transpose()?;
        let is_grill = kind == "grill" || !draft.questions.is_empty();
        if is_grill && draft.questions.is_empty() {
            return Err(bad("A grilling round needs a list of questions"));
        }
        let questions = (1..)
            .zip(draft.questions)
            .map(|(at, question)| numbers.question(at, question))
            .collect::<Result<Vec<_>, Error>>()?;
        // A round that names another session drops what found the one before.
        let draft_session_named = draft.session.is_some();
        let (session, tmux) = match draft.session {
            Some(session) => (Some(session), draft.tmux),
            None => before.map_or((None, None), |before| {
                (before.session.clone(), before.tmux.clone())
            }),
        };
        // The session posting this round may have taken over from another.
        // Old rounds used the login as a default. Never carry that label on.
        let asked_by = draft.asked_by.or_else(|| {
            if draft_session_named {
                return None;
            }
            let last = &before?.asked_by;
            let login = std::env::var("USER").ok();
            (login.as_ref() != Some(last) && last != AN_AGENT).then(|| last.clone())
        });
        let mut posted = Posted {
            // A hands job may ask questions beside what is to be made.
            kind: match is_grill && folder.is_none() {
                true => "grill".into(),
                false => kind,
            },
            question: draft.question.unwrap_or_else(|| title.clone()),
            title,
            recommend: draft.recommend.unwrap_or_default(),
            project: (draft.project)
                .or(before.map(|before| before.project.clone()))
                .unwrap_or_else(|| self.desk.name.clone()),
            asked_by: asked_by
                .or(session.clone().filter(|name| !name.trim().is_empty()))
                .unwrap_or_else(|| AN_AGENT.into()),
            session,
            tmux,
            media,
            options,
            doc,
            folder,
            questions,
            compare: compare(draft.compare.as_deref())?,
            replies: Vec::new(),
            notice,
        };
        if is_repeated(posted.all_media().map(|item| item.id.as_str())) {
            return Err(bad("Media IDs must be unique within an ask"));
        }
        posted.replies = match self.previous {
            Some(ask) => replies(draft.replies, &ask.now, &posted)?,
            None if draft.replies.is_empty() => Vec::new(),
            None => {
                return Err(bad(
                    "Replies answer the marks of the round before: post them with --round",
                ));
            }
        };
        Ok((bead, posted))
    }

    /// A hands job's folder, links resolved: in the desk's work folder, with
    /// what the job starts from in `in/` and what is made in `out/`.
    fn job_folder(&self, given: Option<&str>) -> Result<String, Error> {
        let Some(jobs) = &self.desk.jobs else {
            return Err(bad(format!(
                "The desk {} takes no hands jobs: its settings name no check for them",
                self.desk.key
            )));
        };
        let given = path(Some(given.unwrap_or_default()), "Job folder")?;
        let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_owned());
        let folder = real(Path::new(&given));
        if !folder.starts_with(real(&jobs.work)) {
            let work = jobs.work.display();
            return Err(bad(format!("The job folder must be under {work}")));
        }
        if !["in", "out"].iter().all(|side| folder.join(side).is_dir()) {
            let folder = folder.display();
            return Err(bad(format!("{folder} needs in/ and out/ folders")));
        }
        Ok(folder.to_string_lossy().into_owned())
    }

    /// How a Bead's work ended. A notice sits among the asks but asks
    /// nothing, and only the user closes it.
    fn notice(&self, draft: &Draft, kind: &str) -> Result<Option<Notice>, Error> {
        let given = [
            ("ending", &draft.ending),
            ("outcome", &draft.outcome),
            ("evidence", &draft.evidence),
            ("retro", &draft.retro),
        ];
        if kind != "completion" {
            let given = given.iter().filter(|(_, value)| value.is_some());
            let given: Vec<&str> = given.map(|(field, _)| *field).collect();
            return match given.is_empty() {
                true => Ok(None),
                false => Err(bad(format!(
                    "Only a completion notice has {}",
                    given.join(", ")
                ))),
            };
        }
        let ending = match draft.ending.as_deref() {
            Some("finished") => Ending::Finished,
            Some("failed") => Ending::Failed,
            Some("blocked") => Ending::Blocked,
            _ => {
                return Err(bad(
                    "A completion notice says its ending: finished, failed or blocked",
                ));
            }
        };
        let notice = Notice {
            ending,
            outcome: required(
                Some(draft.outcome.as_deref().unwrap_or_default()),
                "Outcome",
                TEXT,
            )?,
            evidence: required(
                Some(draft.evidence.as_deref().unwrap_or_default()),
                "Evidence",
                TEXT,
            )?,
            retro: required(
                Some(draft.retro.as_deref().unwrap_or_default()),
                "Retro",
                TEXT,
            )?,
            follows: self.notices.last().map(|last| last.id.clone()),
        };
        let has = |value: &Option<String>| value.as_ref().is_some_and(|value| !value.is_empty());
        let asking: Vec<&str> = [
            ("question", has(&draft.question)),
            ("options", !draft.options.is_empty()),
            ("questions", !draft.questions.is_empty()),
            ("recommend", has(&draft.recommend)),
            ("doc", draft.doc.is_some()),
            ("folder", draft.folder.is_some()),
            ("compare", has(&draft.compare)),
        ]
        .into_iter()
        .filter_map(|(field, is_given)| is_given.then_some(field))
        .collect();
        if !asking.is_empty() {
            return Err(bad(format!(
                "A completion notice asks nothing, so it has no {}; post a question as its own ask",
                asking.join(", ")
            )));
        }
        match (self.notices.iter()).find(|other| other.now.status != Status::Closed) {
            Some(Ask { id, bead, .. }) => Err(bad(format!(
                "{id} is already the notice on {bead}: post a round of it (--round {id})"
            ))),
            None => Ok(Some(notice)),
        }
    }
}

/// Refuses a round that makes an ask a notice or a notice an ask, and one of
/// a notice whose work the user closed.
fn keeps_to_notices(before: &Ask, is_notice: bool) -> Result<(), Error> {
    let was_notice = before.now.posted.is_notice();
    if was_notice != is_notice {
        return Err(bad(
            "A Completion notice and an ask are not rounds of each other",
        ));
    }
    if was_notice && before.now.status == Status::Closed {
        return Err(bad(format!(
            "The work on {} is closed: post a new notice, which will name it",
            before.id
        )));
    }
    Ok(())
}

/// Numbers the pictures of an ask m1, m2, ... through all of it.
struct Numbers(usize);

impl Numbers {
    fn media(&mut self, drafts: Vec<DraftMedia>) -> Result<Vec<Media>, Error> {
        let one = |draft: DraftMedia| {
            self.0 += 1;
            let id = draft.id.unwrap_or_else(|| format!("m{}", self.0));
            if !is_id(&id) {
                return Err(bad("Invalid media ID"));
            }
            let caption = optional(draft.caption, "Media caption", 2000)?;
            Ok(Media {
                id,
                path: path(draft.path.as_deref(), "Media path")?,
                root: (draft.root.as_deref())
                    .map(|root| path(Some(root), "Media root"))
                    .transpose()?,
                caption: Some(caption.trim().to_owned()).filter(|caption| !caption.is_empty()),
                files: files(draft.files)?,
                unconverted: draft.unconverted,
            })
        };
        drafts.into_iter().map(one).collect()
    }

    /// The options of the ask, or `within` one of its questions.
    fn options(&mut self, drafts: Vec<DraftChoice>, within: &str) -> Result<Vec<Choice>, Error> {
        let one = |draft: DraftChoice| {
            Ok(Choice {
                name: required(draft.name.as_deref(), "Option name", 2000)?,
                why: optional(draft.why, "Option reason", TEXT)?,
                media: self.media(draft.media)?,
            })
        };
        let options: Vec<Choice> = drafts.into_iter().map(one).collect::<Result<_, Error>>()?;
        if is_repeated(options.iter().map(|option| option.name.as_str())) {
            return Err(bad(format!("Option names must be unique{within}")));
        }
        Ok(options)
    }

    fn question(&mut self, at: usize, draft: DraftQuestion) -> Result<Question, Error> {
        let is_id = |was: &str| {
            was.strip_prefix('q')
                .is_some_and(|n| !n.starts_with('0') && is_number(n))
        };
        if draft.was.as_deref().is_some_and(|was| !is_id(was)) {
            return Err(bad(
                "\"was\" names a question of the previous round: q1, q2, ...",
            ));
        }
        Ok(Question {
            id: format!("q{at}"),
            title: required(draft.title.as_deref(), "Question title", 2000)?,
            question: optional(draft.question, "Question question", TEXT)?,
            recommend: optional(draft.recommend, "Question recommend", TEXT)?,
            options: self.options(draft.options, " within a question")?,
            media: self.media(draft.media)?,
            compare: compare(draft.compare.as_deref())?,
            was: draft.was,
        })
    }
}

fn document(draft: DraftDoc) -> Result<Doc, Error> {
    let text = required(draft.text.as_deref(), "Document text", DOC)?;
    Ok(Doc {
        name: required(
            Some(draft.name.as_deref().unwrap_or("document")),
            "Document name",
            200,
        )?,
        path: (draft.path.as_deref())
            .map(|from| path(Some(from), "Document path"))
            .transpose()?,
        text: text.replace("\r\n", "\n"),
    })
}

fn compare(given: Option<&str>) -> Result<Option<Compare>, Error> {
    match given {
        None => Ok(None),
        Some("swipe") => Ok(Some(Compare::Swipe)),
        Some("fade") => Ok(Some(Compare::Fade)),
        Some("side") => Ok(Some(Compare::Side)),
        Some(_) => Err(bad("compare is swipe, fade or side")),
    }
}

/// The agent's word on marks of the round `before`, each kept with the mark
/// it answers and the picture of `posted` where it stands now: the same
/// file, else the one in the same place.
fn replies(drafts: Vec<DraftReply>, before: &Round, posted: &Posted) -> Result<Vec<Reply>, Error> {
    let was: Vec<&Media> = before.posted.all_media().collect();
    let now: Vec<&Media> = posted.all_media().collect();
    let mut replies: Vec<Reply> = Vec::new();
    for draft in drafts {
        let named = draft.mark.unwrap_or_default();
        let Some(mark) = before.marks.iter().find(|mark| mark.id == named) else {
            let known: Vec<&str> = before.marks.iter().map(|mark| mark.id.as_str()).collect();
            let known = match known.is_empty() {
                true => "none".into(),
                false => known.join(", "),
            };
            return Err(bad(format!(
                "A reply names a mark of round {}: '{named}' is not one (its marks: {known})",
                before.round
            )));
        };
        if replies.iter().any(|reply| reply.mark == named) {
            return Err(bad(format!("Mark {named} has two replies")));
        }
        let text = required(draft.text.as_deref(), "Reply text", 8000)?;
        let at = (mark.media.as_ref()).and_then(|id| was.iter().position(|item| item.id == *id));
        let here = at.and_then(|at| {
            let same = now.iter().find(|item| item.path == was[at].path);
            same.or(now.get(at))
        });
        replies.push(Reply {
            mark: named,
            text: text.trim().to_owned(),
            done: draft.done,
            was: mark.clone(),
            was_path: at.map(|at| was[at].path.clone()),
            media: here.map(|item| item.id.clone()),
        });
    }
    Ok(replies)
}

/// A picture's files, as they are asked for by name once it is posted.
fn files(files: Vec<Copied>) -> Result<Vec<Copied>, Error> {
    if files.is_empty() {
        return Err(bad(
            "A picture comes with what is in it: post it with desk ask",
        ));
    }
    for file in &files {
        let is_name =
            |part: &str| !matches!(part, "" | "." | "..") && !part.contains(char::is_control);
        if !file.name.split('/').all(is_name) || file.name.contains('\\') || !is_hash(&file.hash) {
            return Err(bad(format!("{:?} is no file of a picture", file.name)));
        }
    }
    if is_repeated(files.iter().map(|file| file.name.as_str())) {
        return Err(bad("A picture has two files of one name"));
    }
    Ok(files)
}

fn path(value: Option<&str>, field: &str) -> Result<String, Error> {
    let value = required(value, field, 4096)?;
    if value.contains(|c: char| c < ' ') {
        return Err(bad(format!("{field} cannot contain control characters")));
    }
    if !Path::new(&value).is_absolute() {
        return Err(bad(format!(
            "{field} {value} is not a whole path on the desk's machine"
        )));
    }
    Ok(value)
}

fn is_repeated<'a>(names: impl Iterator<Item = &'a str>) -> bool {
    let mut seen = std::collections::BTreeSet::new();
    names.into_iter().any(|name| !seen.insert(name))
}

pub(crate) fn is_id(id: &str) -> bool {
    (1..=80).contains(&id.len())
        && (id.bytes()).all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn is_number(digits: &str) -> bool {
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

fn is_bead(bead: &str) -> bool {
    bead.starts_with(|c: char| c.is_ascii_alphanumeric())
        && (bead.chars()).all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// A tmux session's name, and what finds it once it is renamed.
pub(crate) fn check_session(name: Option<&str>, tmux: Option<&Tmux>) -> Result<(), Error> {
    if let Some(name) = name {
        text(name, "Session", 200)?;
        if name.is_empty() || name.contains(|c: char| c < ' ' || c == ':' || c == '.') {
            return Err(bad("A session is a tmux session name"));
        }
    }
    let is_numbered = |id: &str, sign: char| id.strip_prefix(sign).is_some_and(is_number);
    let is_known = |tmux: &Tmux| {
        tmux.socket.starts_with('/')
            && tmux.socket.chars().count() <= 500
            && is_numbered(&tmux.id, '$')
            && is_numbered(&tmux.pane, '%')
    };
    match tmux {
        Some(tmux) if name.is_none() || !is_known(tmux) => Err(bad(TMUX)),
        _ => Ok(()),
    }
}
