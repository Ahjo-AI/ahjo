use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Answer, Mark};

/// What an ask may be: its [`Posted::kind`].
pub const KINDS: [&str; 6] = ["look", "decide", "do", "grill", "hands", "completion"];

/// One ask at its current round, with the rounds before.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Ask {
    /// Its desk's prefix and its number, such as `Q12`: never used again.
    pub id: String,
    pub bead: String,
    #[serde(flatten)]
    pub now: Round,
    /// The earlier rounds, oldest first, each as it was left.
    pub history: Vec<Round>,
    /// The desk's change number when anything last happened to the ask.
    pub revision: i64,
    /// Where the user works on a hands job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub links: Option<Links>,
}

/// A hands job's folders and its guide, as the user opens them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Links {
    /// What the job starts from.
    #[serde(default, rename = "in", skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// Where what was made goes.
    #[serde(default, rename = "out", skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guide: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Round {
    pub round: i64,
    pub status: Status,
    #[serde(flatten)]
    pub posted: Posted,
    /// The newest answer.
    pub answer: Option<Answer>,
    /// What the user marked, in the order it was drawn.
    pub marks: Vec<Mark>,
    /// What was said under it, oldest first.
    pub comments: Vec<Comment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped: Option<Dropped>,
    /// Of a hands job the user said is done: the newest check of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<JobCheck>,
    /// When it was posted, and when anything last happened to it (RFC 3339).
    pub created_at: String,
    pub updated_at: String,
}

/// What the project's own check says of a hands job.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct JobCheck {
    /// It has not ended, and the rest is empty.
    pub running: bool,
    pub ok: bool,
    pub summary: String,
    pub lines: Vec<CheckLine>,
    /// When it started, then when it ended.
    pub at: String,
}

/// One thing it looked at.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct CheckLine {
    pub ok: bool,
    pub text: String,
}

/// What a round shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Posted {
    /// look, decide, do, grill, hands or completion.
    pub kind: String,
    pub title: String,
    pub question: String,
    pub recommend: String,
    pub project: String,
    pub asked_by: String,
    /// The tmux session it came from or was taken by, where its answer is told.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// What finds that session after it is renamed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmux: Option<Tmux>,
    pub media: Vec<Media>,
    pub options: Vec<Choice>,
    /// A document to read and mark.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc: Option<Doc>,
    /// A hands job's: `in/` and `out/` are in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// A grilling round's, each answered on its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<Question>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compare: Option<Compare>,
    /// What the agent says to the marks of the round before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replies: Vec<Reply>,
    /// What a completion notice says in place of a question.
    #[serde(flatten)]
    pub notice: Option<Notice>,
    /// The ask is kept from chats, all its rounds: [`Ask::is_kept_from_chats`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_for_chats: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Choice {
    pub name: String,
    pub why: String,
    pub media: Vec<Media>,
}

/// A picture, a clip or a rendered page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Media {
    /// What a mark on it names.
    pub id: String,
    pub path: String,
    /// The folder of a page that is more than one file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// The desk's own copies: first the one to show, then the rest of a
    /// page, or a clip as it was posted where the first was made from it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<Copied>,
    /// Why a clip is kept only as it was posted, though a browser may not
    /// play that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unconverted: Option<String>,
}

/// A file the desk has a copy of.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Copied {
    /// Where it was beside the others: `index.html`, `fonts/plain.woff2`.
    pub name: String,
    /// The SHA-256 of what is in it, which is what its copy is called.
    pub hash: String,
    pub size: u64,
}

/// A document, whole in the round: a mark quotes what was asked.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Doc {
    pub name: String,
    /// Where it was read from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Question {
    /// q1, q2, ... in the order they are asked.
    pub id: String,
    pub title: String,
    pub question: String,
    pub recommend: String,
    pub media: Vec<Media>,
    pub options: Vec<Choice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compare: Option<Compare>,
    /// The question of the round before that this one follows; else the one with its title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<String>,
}

/// How two pictures are best compared.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Compare {
    /// A line dragged across shows both: one spot, judged in detail.
    Swipe,
    /// One over the other: two takes that differ a little.
    Fade,
    /// Side by side: two compositions.
    Side,
}

impl Compare {
    pub fn word(self) -> &'static str {
        match self {
            Compare::Swipe => "swipe",
            Compare::Fade => "fade",
            Compare::Side => "side",
        }
    }
}

/// What the agent says to one mark of the round before.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Reply {
    /// The mark's id.
    pub mark: String,
    pub text: String,
    /// Whether the mark is dealt with.
    pub done: bool,
    /// The mark as it was left, and the picture it was on.
    pub was: Mark,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was_path: Option<String>,
    /// The picture of this round that took that one's place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Notice {
    pub ending: Ending,
    /// What came of the work, or what stands in its way.
    pub outcome: String,
    /// What shows it.
    pub evidence: String,
    /// What the work taught.
    pub retro: String,
    /// The last notice on the same Bead, when the work went on after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follows: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Ending {
    Finished,
    Failed,
    Blocked,
}

impl Ending {
    pub fn word(self) -> &'static str {
        match self {
            Ending::Finished => "finished",
            Ending::Failed => "failed",
            Ending::Blocked => "blocked",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Comment {
    pub author: String,
    /// Whether these are the user's own words.
    pub is_user: bool,
    /// The session an agent wrote it in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    pub text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub at: String,
}

/// That the user set the ask aside, and why when the user said.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Dropped {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub at: String,
    pub comment: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Tmux {
    pub socket: String,
    pub id: String,
    pub created: i64,
    pub pane: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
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

/// An ask in a list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AskLine {
    pub id: String,
    pub kind: String,
    pub bead: String,
    pub status: Status,
    pub round: i64,
    pub title: String,
    /// The answer in a few words, else the title.
    pub says: String,
    /// The name of its document.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
    pub questions: usize,
    pub options: usize,
    /// The id of the first picture it shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
    /// How the work ended, of a completion notice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ending: Option<Ending>,
    /// How many its current round has.
    pub comments: usize,
    pub marks: usize,
    pub revision: i64,
    pub updated_at: String,
}

impl Ask {
    /// Whether no chat is to know of it: one round that says so is enough,
    /// so a later one does not open those before it. To be asked of an ask
    /// read with its history.
    pub fn is_kept_from_chats(&self) -> bool {
        self.rounds().any(|round| round.posted.not_for_chats)
    }

    pub fn line(&self) -> AskLine {
        let posted = &self.now.posted;
        AskLine {
            id: self.id.clone(),
            kind: self.now.posted.kind.clone(),
            bead: self.bead.clone(),
            status: self.now.status,
            round: self.now.round,
            title: posted.title.clone(),
            says: self.now.says(),
            doc: posted.doc.as_ref().map(|doc| doc.name.clone()),
            questions: posted.questions.len(),
            options: posted.options.len(),
            picture: (posted.all_media().find(|media| media.is_picture()))
                .map(|media| media.id.clone()),
            ending: posted.notice.as_ref().map(|notice| notice.ending),
            comments: self.now.comments.len(),
            marks: self.now.marks.len(),
            revision: self.revision,
            updated_at: self.now.updated_at.clone(),
        }
    }
}

impl Media {
    /// Whether it is a still picture, as against a clip or a page.
    pub fn is_picture(&self) -> bool {
        const PICTURES: [&str; 8] = ["png", "jpg", "jpeg", "gif", "webp", "avif", "bmp", "svg"];
        let end = self
            .path
            .rsplit_once('.')
            .map(|(_, end)| end.to_lowercase());
        end.is_some_and(|end| PICTURES.contains(&&*end))
    }
}

impl Posted {
    pub fn is_notice(&self) -> bool {
        self.notice.is_some()
    }

    /// Every picture it shows: its own, its options', its questions'.
    pub fn all_media(&self) -> impl Iterator<Item = &Media> {
        (self.media.iter())
            .chain(self.options.iter().flat_map(|option| &option.media))
            .chain(self.questions.iter().flat_map(Question::all_media))
    }

    /// The same, to say which files they are.
    pub fn all_media_mut(&mut self) -> impl Iterator<Item = &mut Media> {
        let asked = self.questions.iter_mut().flat_map(|asked| {
            (asked.media.iter_mut()).chain(asked.options.iter_mut().flat_map(|it| &mut it.media))
        });
        (self.media.iter_mut())
            .chain(self.options.iter_mut().flat_map(|option| &mut option.media))
            .chain(asked)
    }
}

impl Question {
    /// Its pictures and its options'.
    pub fn all_media(&self) -> impl Iterator<Item = &Media> {
        (self.media.iter()).chain(self.options.iter().flat_map(|option| &option.media))
    }

    pub fn shows(&self, media: &str) -> bool {
        self.all_media().any(|item| item.id == media)
    }
}

impl Round {
    /// The marks on pictures, as against a document's words.
    pub fn media_marks(&self) -> impl Iterator<Item = &Mark> {
        self.marks.iter().filter(|mark| !mark.kind.is_on_text())
    }

    /// The marks on the document's words, in reading order.
    pub fn text_marks(&self) -> Vec<&Mark> {
        let mut marks: Vec<&Mark> = (self.marks.iter())
            .filter(|mark| mark.kind.is_on_text())
            .collect();
        marks.sort_by_key(|mark| (mark.start, mark.end));
        marks
    }

    /// The marks on one question's pictures.
    pub fn question_marks(&self, question: &Question) -> Vec<&Mark> {
        self.media_marks()
            .filter(|mark| (mark.media.as_deref()).is_some_and(|media| question.shows(media)))
            .collect()
    }
}
