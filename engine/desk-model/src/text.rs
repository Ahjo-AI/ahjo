//! Asks as an agent reads them: one thing a line, in the fewest words.

use std::collections::BTreeMap;
use std::fmt;

use crate::answer::option_text;
use crate::{Ask, AskLine, Choice, Mark, MarkKind, Media, Question, Round, Status, one_line};

/// Agents read the counts by their place.
impl fmt::Display for AskLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (id, kind, bead, status) = (&self.id, &self.kind, &self.bead, self.status.word());
        let (says, comments, marks) = (&self.says, self.comments, self.marks);
        write!(
            f,
            "{id} {kind} {bead} {status}: {says} · {comments} comments · {marks} marks"
        )
    }
}

/// Who reads an ask in words, which settles what its words name to see more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadBy {
    CommandLine,
    Chat,
}

impl Ask {
    /// Its round `number`, when it had one.
    pub fn round(&self, number: i64) -> Option<&Round> {
        self.rounds().find(|round| round.round == number)
    }

    /// Its rounds, the current one first.
    pub fn rounds(&self) -> impl Iterator<Item = &Round> {
        std::iter::once(&self.now).chain(self.history.iter().rev())
    }

    /// One of its rounds, in full.
    pub fn text(&self, round: &Round, reader: ReadBy) -> String {
        let posted = &round.posted;
        let (id, number, kind, bead) = (&self.id, round.round, &posted.kind, &self.bead);
        let (status, title) = (round.status.word(), one_line(&posted.title));
        let mut lines = vec![format!(
            "{id} round {number} {kind} {bead} {status}: {title}"
        )];
        if !posted.question.is_empty() && posted.question != posted.title {
            lines.push(one_line(&posted.question));
        }
        if let Some(notice) = &posted.notice {
            let follows = match &notice.follows {
                Some(id) => format!(" (follows {id})"),
                None => String::new(),
            };
            lines.push(format!("Ending: {}{follows}", notice.ending.word()));
            lines.push(format!("Outcome: {}", one_line(&notice.outcome)));
            lines.push(format!("Evidence: {}", one_line(&notice.evidence)));
            lines.push(format!("Retro: {}", one_line(&notice.retro)));
        }
        for Choice { name, why, .. } in &posted.options {
            lines.push(format!("Option {}: {}", one_line(name), one_line(why)));
        }
        if !posted.recommend.is_empty() {
            lines.push(format!("Recommend: {}", one_line(&posted.recommend)));
        }
        job(round, &mut lines);
        let marked = round.media_mark_lines();
        for (at, question) in (1..).zip(&posted.questions) {
            self.question(round, at, question, &marked, &mut lines);
        }
        answered(round, &mut lines);
        document(round, reader, &mut lines);
        media(round, &marked, &mut lines);
        for reply in &posted.replies {
            let was = &reply.was;
            let said = match (one_line(&was.text), was.stamp) {
                (said, _) if !said.is_empty() => said,
                (_, Some(stamp)) => stamp.word().into(),
                _ => was.kind.word().into(),
            };
            let on = reply.media.as_ref().map(|media| format!(" on {media}"));
            let (mark, on) = (&reply.mark, on.unwrap_or_default());
            let done = if reply.done { " (done)" } else { "" };
            let text = one_line(&reply.text);
            let before = number - 1;
            lines.push(format!(
                "Reply to round {before} mark {mark} (\"{said}\"){on}{done}: {text}"
            ));
        }
        if let Some(compare) = posted.compare {
            lines.push(format!("Compared by {}", compare.word()));
        }
        if number == self.now.round && !self.history.is_empty() {
            lines.push(match reader {
                ReadBy::CommandLine => {
                    format!("Older rounds: desk show {id} --all-rounds (or --round N)")
                }
                ReadBy::Chat => format!("Older rounds: ask_read with round, 1 to {}", number - 1),
            });
        }
        lines.join("\n")
    }

    /// The question of an earlier round that `question`, asked in `round`,
    /// follows up: the one it names, else the one with its title.
    pub fn followed_up(&self, round: &Round, question: &Question) -> Option<(&Round, &Question)> {
        let before = (self.rounds())
            .find(|old| old.round < round.round && !old.posted.questions.is_empty())?;
        let old = before
            .posted
            .questions
            .iter()
            .find(|old| match &question.was {
                Some(was) => old.id == *was,
                None => old.title.trim() == question.title.trim(),
            })?;
        Some((before, old))
    }

    fn question(
        &self,
        round: &Round,
        at: usize,
        question: &Question,
        marked: &[(&Mark, String)],
        lines: &mut Vec<String>,
    ) {
        let mut asked = format!("Q{at} {}", one_line(&question.title));
        if !question.question.is_empty() {
            asked += &format!(" — {}", one_line(&question.question));
        }
        lines.push(asked);
        for (at, option) in question.options.iter().enumerate() {
            let name = one_line(&option_text(&question.options, at));
            lines.push(match option.why.is_empty() {
                true => format!("  {name}"),
                false => format!("  {name}: {}", one_line(&option.why)),
            });
        }
        if !question.recommend.is_empty() {
            lines.push(format!("  Recommend: {}", one_line(&question.recommend)));
        }
        if let Some((before, old)) = self.followed_up(round, question) {
            let (number, title) = (before.round, one_line(&old.title));
            let said = match &before.answer {
                Some(answer) => format!("{} {}", answer.by, one_line(&before.grill_words(old))),
                None if before.question_marks(old).is_empty() => "not answered".into(),
                None => before.grill_words(old),
            };
            lines.push(format!("  Round {number} ({title}): {said}"));
        }
        if let Some(answer) = &round.answer {
            let said = one_line(&round.grill_words(question));
            lines.push(format!("  {}: {said}", answer.by));
        }
        // The marks on its pictures belong with its answer, where they are
        // read.
        let its = marked.iter().filter(|(mark, _)| is_on(mark, question));
        lines.extend(its.map(|(_, line)| format!("  {line}")));
    }
}

/// A hands job's folder, and what its check found wrong.
fn job(round: &Round, lines: &mut Vec<String>) {
    if let Some(folder) = &round.posted.folder {
        lines.push(format!("Job folder: {folder} (in/, out/)"));
    }
    let Some(check) = &round.check else {
        return;
    };
    lines.push(match check.running {
        true => format!("Check: running since {}", check.at),
        false => format!("Check: {}", one_line(&check.summary)),
    });
    let wrong = check.lines.iter().filter(|line| !line.ok);
    lines.extend(wrong.map(|line| format!("  FAIL {}", one_line(&line.text))));
}

fn is_on(mark: &Mark, question: &Question) -> bool {
    (mark.media.as_deref()).is_some_and(|media| question.shows(media))
}

/// The answer, and what was said under the round.
fn answered(round: &Round, lines: &mut Vec<String>) {
    if let (Some(answer), Some(words)) = (&round.answer, round.answer_words()) {
        let comment = match answer.comment.is_empty() {
            true => String::new(),
            false => format!(" — \"{}\"", one_line(&answer.comment)),
        };
        lines.push(format!(
            "{}: {}{comment}",
            answer.signed(),
            one_line(&words)
        ));
        if answer.verdict == crate::Verdict::Marks {
            lines.push("No verdict: the marks, words and comments below are the answer.".into());
        }
        let files = answer.attachments.iter();
        lines.extend(files.map(|file| format!("Attached: {}", file.name)));
    }
    if let Some(dropped) = &round.dropped
        && !dropped.comment.is_empty()
    {
        lines.push(format!("Dropped: {}", one_line(&dropped.comment)));
    }
    for said in &round.comments {
        // An agent may give itself another name than its session's.
        let from = match &said.session {
            Some(session) if *session != said.author => format!(" ({session})"),
            _ => String::new(),
        };
        let (author, text) = (one_line(&said.author), one_line(&said.text));
        lines.push(format!("{author}{from}: {text}"));
    }
}

/// The document, and the marks on its words.
fn document(round: &Round, reader: ReadBy, lines: &mut Vec<String>) {
    let Some(doc) = &round.posted.doc else {
        return;
    };
    let from = doc.path.as_ref().map(|path| format!(" ({path})"));
    let more = match reader {
        ReadBy::CommandLine => "--json",
        ReadBy::Chat => "full",
    };
    lines.push(format!(
        "Document: {}{}, {} lines as posted this round; {more} has the text.",
        doc.name,
        from.unwrap_or_default(),
        doc.text.lines().count()
    ));
    for (at, mark) in (1..).zip(round.text_marks()) {
        let quote = one_line(mark.quote.as_deref().unwrap_or_default());
        let (line, kind) = (mark.line.unwrap_or_default(), mark.kind.word());
        let text = one_line(&mark.text);
        let said = match mark.kind {
            MarkKind::Rewrite => format!(" → \"{text}\""),
            _ if text.is_empty() => String::new(),
            _ => format!(" — \"{text}\""),
        };
        lines.push(format!("#{at} line {line} {kind}: \"{quote}\"{said}"));
    }
}

/// The pictures, and the marks that are not shown under a question. Where
/// the marks say what matters, a picture without one is only named.
fn media(round: &Round, marked: &[(&Mark, String)], lines: &mut Vec<String>) {
    let has_paths = round.status == Status::Open || marked.is_empty();
    for Media {
        id,
        path,
        caption,
        unconverted,
        ..
    } in round.posted.all_media()
    {
        let caption = (caption.as_deref())
            .filter(|caption| !caption.is_empty())
            .map(|caption| format!(" — \"{}\"", one_line(caption)));
        let is_marked = (marked.iter()).any(|(mark, _)| mark.media.as_deref() == Some(id));
        let shown = match has_paths {
            true => path.as_str(),
            false if is_marked && caption.is_none() => continue,
            false => file_name(path),
        };
        let as_posted = (unconverted.as_ref())
            .map(|why| format!(" (kept as posted, and may not play everywhere: {why})"));
        lines.push(format!(
            "{id}: {shown}{}{}",
            caption.unwrap_or_default(),
            as_posted.unwrap_or_default()
        ));
    }
    let questions = &round.posted.questions;
    let rest = marked
        .iter()
        .filter(|(mark, _)| !questions.iter().any(|question| is_on(mark, question)));
    lines.extend(rest.map(|(_, line)| line.clone()));
}

impl Round {
    /// Each mark on a picture or clip in a line: which, where on it, when, and
    /// what the user wrote. Each has its number on its picture.
    pub fn media_mark_lines(&self) -> Vec<(&Mark, String)> {
        let mut numbers: BTreeMap<&str, usize> = BTreeMap::new();
        let lines = self.media_marks().map(|mark| {
            let id = mark.media.as_deref().unwrap_or_default();
            let number = numbers.entry(id).or_default();
            *number += 1;
            let item = self.posted.all_media().find(|item| item.id == id);
            let name = file_name(item.map_or(id, |item| &item.path));
            let when = mark.time.map(|time| {
                let minutes = (time / 60.).floor();
                format!(" at {minutes}:{:04.1}", time % 60.)
            });
            let frame = mark.frame.map(|frame| format!(" (frame {frame})"));
            let (when, frame) = (when.unwrap_or_default(), frame.unwrap_or_default());
            let place = place(mark);
            let kind = match mark.stamp {
                Some(stamp) => format!("stamp {}", stamp.word()),
                None => mark.kind.word().into(),
            };
            let text = one_line(&mark.text);
            let line =
                format!("{id} #{number} ({name}){when}{frame} at {place} {kind}: \"{text}\"");
            (mark, line)
        });
        lines.collect()
    }
}

/// Where on its picture a mark is, in percent of its width and height.
fn place(mark: &Mark) -> String {
    let at = |[x, y]: [f64; 2]| format!("{:.0}%,{:.0}%", x * 100., y * 100.);
    let points = &mark.points;
    let first = points.first().copied().unwrap_or_default();
    let mut place = match (mark.kind, points.last()) {
        (MarkKind::Pen | MarkKind::Ink, _) => {
            let edge = |pick: fn(f64, f64) -> f64| {
                points.iter().fold(first, |[x, y], point| {
                    [pick(x, point[0]), pick(y, point[1])]
                })
            };
            let (low, high) = (at(edge(f64::min)), at(edge(f64::max)));
            format!("{low} → {high} ({} points)", points.len())
        }
        (MarkKind::Box | MarkKind::Region | MarkKind::Arrow, Some(last)) if points.len() > 1 => {
            format!("{} → {}", at(first), at(*last))
        }
        _ => at(first),
    };
    if let Some(selector) = mark.selector.as_deref().filter(|it| !it.is_empty()) {
        place += &format!(" on `{selector}`");
        if let Some(quote) = mark.quote.as_deref().filter(|it| !it.is_empty()) {
            let quote: String = one_line(quote).chars().take(120).collect();
            place += &format!(" \"{quote}\"");
        }
    }
    place
}

fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}
