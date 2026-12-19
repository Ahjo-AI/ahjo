//! Finding an ask again by the words in it.

use crate::{Ask, AskLine, Round, one_line};

/// How much of a text a find shows.
const SHOWN: usize = 160;
/// And how much of that stands before the word found.
const BEFORE: usize = 40;

impl Ask {
    /// Where this ask holds every word of `query`, in any of its rounds and
    /// in any case: the line that holds the most of them, cut short around
    /// the first. None when a word is nowhere in it.
    pub fn found(&self, query: &str) -> Option<String> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let mut missing: Vec<&str> = words.iter().map(String::as_str).collect();
        let mut best: Option<(usize, &str)> = None;
        let texts = (self.rounds().flat_map(Round::written)).chain([&*self.bead, &*self.id]);
        for line in texts.flat_map(str::lines) {
            let low = line.to_lowercase();
            let held = words.iter().filter(|word| low.contains(*word)).count();
            missing.retain(|word| !low.contains(word));
            if held > best.map_or(0, |(most, _)| most) {
                best = Some((held, line));
            }
        }
        let (_, line) = best.filter(|_| missing.is_empty())?;
        Some(around(&one_line(line), &words))
    }
}

/// `line` cut to what stands around the first of `words` in it.
fn around(line: &str, words: &[String]) -> String {
    let low = line.to_lowercase();
    let first = words.iter().filter_map(|word| low.find(word)).min();
    // Counted in characters: one may be longer in lower case.
    let first = first.map_or(0, |at| low[..at].chars().count());
    let length = line.chars().count();
    let from = match length > SHOWN {
        true => first.saturating_sub(BEFORE).min(length - SHOWN),
        false => 0,
    };
    let shown: String = line.chars().skip(from).take(SHOWN).collect();
    let (start, end) = (from > 0, from + SHOWN < length);
    let dots = |is_cut| if is_cut { "…" } else { "" };
    format!("{}{shown}{}", dots(start), dots(end))
}

impl Round {
    /// Every text that someone wrote in it.
    fn written(&self) -> Vec<&str> {
        let posted = &self.posted;
        let mut all = vec![&*posted.title, &posted.question, &posted.recommend];
        for option in &posted.options {
            all.extend([&*option.name, &option.why]);
        }
        for question in &posted.questions {
            all.extend([&*question.title, &question.question, &question.recommend]);
            for option in &question.options {
                all.extend([&*option.name, &option.why]);
            }
        }
        if let Some(notice) = &posted.notice {
            all.extend([&*notice.outcome, &notice.evidence, &notice.retro]);
        }
        all.extend(
            posted
                .all_media()
                .filter_map(|item| item.caption.as_deref()),
        );
        all.extend(posted.replies.iter().map(|reply| &*reply.text));
        if let Some(answer) = &self.answer {
            all.push(&answer.comment);
            all.extend(answer.attachments.iter().map(|file| &*file.name));
            all.extend(answer.answers.values().map(|given| &*given.comment));
        }
        all.extend(self.marks.iter().map(|mark| &*mark.text));
        all.extend(self.comments.iter().map(|said| &*said.text));
        all.extend(self.dropped.iter().map(|dropped| &*dropped.comment));
        all.extend(posted.doc.iter().map(|doc| &*doc.text));
        all
    }
}

/// An ask that holds the words looked for, and where.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct AskFound {
    pub ask: AskLine,
    /// The line that holds the most of the words, cut short around them.
    pub text: String,
}
