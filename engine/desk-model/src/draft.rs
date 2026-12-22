//! What an agent asks, before it is numbered and checked. A field left out
//! is `None`: the desk says which of them an ask needs.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Copied, Tmux};

/// A round to post. A new round of an ask takes from the one before it: bead, kind, project, asked_by and session, where they are left out.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Draft {
    /// The Bead the ask is about: required for a new ask.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bead: Option<String>,
    /// look, decide, do, grill, hands or completion; look when left out, grill with questions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Required.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The title when left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    /// What the asker recommends, and why.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recommend: Option<String>,
    /// The desk's name when left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asked_by: Option<String>,
    /// The tmux session to tell of the answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// What finds that session after it is renamed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tmux: Option<Tmux>,
    /// Pictures of the whole ask.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub media: Vec<DraftMedia>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<DraftChoice>,
    /// A document to read and mark.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc: Option<DraftDoc>,
    /// A hands job's folder, with `in/` and `out/` in it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// A grilling round's questions.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<DraftQuestion>,
    /// How two pictures are best compared: swipe, fade or side.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compare: Option<String>,
    /// To the marks of the round before.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub replies: Vec<DraftReply>,
    /// A completion notice's: finished, failed or blocked. It needs all four, and asks nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ending: Option<String>,
    /// What came of the work, or what stands in its way.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    /// What shows it, such as the checks that ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
    /// What the work taught, and what was done about it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retro: Option<String>,
    /// Keep the ask from the user's chats: none finds, reads or answers it, in any round. Once a round says so it stays, whatever later ones say.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub not_for_chats: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct DraftChoice {
    /// Required, and unlike the others'.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub media: Vec<DraftMedia>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct DraftMedia {
    /// Required, and absolute.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// m1, m2, ... when left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The folder of a page that is more than one file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    /// What it shows, in a line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// Required: what the desk is to keep, sent to it before.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<Copied>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unconverted: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct DraftDoc {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Where it was read from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Required: Markdown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct DraftQuestion {
    /// Required.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recommend: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub media: Vec<DraftMedia>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<DraftChoice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compare: Option<String>,
    /// The question of the round before that this one follows, such as q2; else the one with its title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub was: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct DraftReply {
    /// The mark's id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mark: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Whether the mark is dealt with.
    pub done: bool,
}

impl Draft {
    /// Every picture of it, its options' and its questions' too.
    pub fn all_media(&self) -> impl Iterator<Item = &DraftMedia> {
        fn within<'a>(
            media: &'a [DraftMedia],
            options: &'a [DraftChoice],
        ) -> impl Iterator<Item = &'a DraftMedia> {
            (media.iter()).chain(options.iter().flat_map(|option| &option.media))
        }
        let questions = self.questions.iter();
        within(&self.media, &self.options)
            .chain(questions.flat_map(|asked| within(&asked.media, &asked.options)))
    }

    /// The same, to say what is in them.
    pub fn all_media_mut(&mut self) -> impl Iterator<Item = &mut DraftMedia> {
        fn within<'a>(
            media: &'a mut [DraftMedia],
            options: &'a mut [DraftChoice],
        ) -> impl Iterator<Item = &'a mut DraftMedia> {
            (media.iter_mut()).chain(options.iter_mut().flat_map(|option| &mut option.media))
        }
        let questions = self.questions.iter_mut();
        within(&mut self.media, &mut self.options)
            .chain(questions.flat_map(|asked| within(&mut asked.media, &mut asked.options)))
    }
}
