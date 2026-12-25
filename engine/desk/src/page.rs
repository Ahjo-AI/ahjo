//! An answered ask as a page for a brain: what each round asked and showed,
//! and what the user answered, in Markdown. It is written anew from the
//! records whenever a round is answered, so it always holds every one.
//! Ahjo Brain reads from its lines, and from the message it is committed
//! with, whose words are whose and of which day (`engine/brain`, said.rs):
//! change them together.

use std::collections::BTreeMap;

use ahjo_desk_model::{
    Answer, Ask, Choice, Mark, MarkKind, Media, Question, Round, Verdict, one_line, option_text,
};
use serde_json::Value;

/// The longest a summary may be, in characters.
const SUMMARY: usize = 400;

/// What a desk's pages say beside the ask.
#[derive(Clone, Debug, Default)]
pub struct About {
    /// What the user calls the desk.
    pub project: String,
    pub user: String,
    pub facets: Vec<String>,
    /// More front matter, as that brain's own rules want it.
    pub fields: BTreeMap<String, Value>,
}

/// The page of every answered round of `ask`, the last one first; `None`
/// while no round has an answer.
pub fn page(ask: &Ask, about: &About) -> Option<String> {
    let rounds: Vec<&Round> = ask
        .rounds()
        .filter(|round| round.answer.is_some())
        .collect();
    let last = rounds.first()?;
    let (id, bead, project, user) = (&ask.id, &ask.bead, &about.project, &about.user);
    let mut lines = vec![
        "---".into(),
        "kind: note".into(),
        format!("summary: {}", quoted(&summary(ask, last, about))),
    ];
    if !about.facets.is_empty() {
        lines.push(format!("facets: [{}]", about.facets.join(", ")));
    }
    lines.push(format!(
        "aliases: [{id}, {}]",
        quoted(&format!("{project} {id}"))
    ));
    lines.push("origin: desk".into());
    lines.push(format!("updated: {}", day(&answered_at(last))));
    for (name, value) in &about.fields {
        let value = match value {
            Value::String(text) => quoted(text),
            other => other.to_string(),
        };
        lines.push(format!("{name}: {value}"));
    }
    lines.extend([
        "---".into(),
        String::new(),
        format!("# {id}: {}", one_line(&ask.now.posted.title)),
        String::new(),
        format!(
            "{user}'s answers on the {project} decision desk, as text: what each round asked and \
             showed, and the answer to it. The desk writes this page anew each time a round is \
             answered. It keeps the pictures, which are named here by where they were posted from \
             and described by the asker's captions. Bead `{bead}`; `desk show {id} --all-rounds` \
             has the rest."
        ),
        String::new(),
    ]);
    for round in rounds {
        add_round(ask, round, user, &mut lines);
    }
    // Quoted words may hold links, which a brain would look for beside this
    // page. They are not this page's, so they stay words.
    let text = lines.join("\n");
    Some(
        text.trim_end()
            .replace("[[", "\\[\\[")
            .replace("](", "]\\(")
            + "\n",
    )
}

fn summary(ask: &Ask, last: &Round, about: &About) -> String {
    let (project, user) = (&about.project, &about.user);
    let (id, bead, number) = (&ask.id, &ask.bead, last.round);
    let mut said = answer(last).replace("**", "");
    let each = (1..)
        .zip(&last.posted.questions)
        .filter_map(|(at, question)| {
            let given = last.answer.as_ref()?;
            let is_answered = given.answers.contains_key(&question.id);
            (is_answered || !last.question_marks(question).is_empty())
                .then(|| format!("Q{at} {}", last.grill_words(question)))
        });
    let each: Vec<String> = each.collect();
    if !last.posted.questions.is_empty() {
        said += &format!(": {}", each.join("; "));
    }
    let comment = last
        .answer
        .as_ref()
        .map_or("", |given| given.comment.trim());
    if !comment.is_empty() {
        said += &format!(": \"{comment}\"");
    }
    let (day, title) = (day(&answered_at(last)).to_owned(), &last.posted.title);
    let on = (last.answer.as_ref()).map_or_else(String::new, Answer::given_on);
    let text = format!(
        "{project} decision desk {id} ({bead}), round {number}, {day}: {title} {user}{on} {said}"
    );
    match text.chars().count() > SUMMARY {
        true => {
            let cut: String = text.chars().take(SUMMARY - 1).collect();
            format!("{}…", cut.trim_end())
        }
        false => text,
    }
}

fn add_round(ask: &Ask, round: &Round, user: &str, lines: &mut Vec<String>) {
    let (posted, number) = (&round.posted, round.round);
    let Some(given) = &round.answer else {
        return;
    };
    let mut add = |line: String| {
        lines.push(line);
        lines.push(String::new());
    };
    add(format!("## Round {number}: {}", one_line(&posted.title)));
    let by = match posted.asked_by.is_empty() {
        true => "an agent",
        false => &posted.asked_by,
    };
    add(format!(
        "Asked {} by {} ({}); answered {}.",
        day(&round.created_at),
        one_line(by),
        posted.kind,
        day(&given.at)
    ));
    if !posted.question.is_empty() && posted.question != posted.title {
        let question = given_text(&posted.question, user);
        add(format!("**Question:** {question}"));
    }
    if let Some(notice) = &posted.notice {
        let follows = notice.follows.as_ref().map(|id| format!(" (follows {id})"));
        let (ending, follows) = (notice.ending.word(), follows.unwrap_or_default());
        add(format!("**Ending:** {ending}{follows}"));
        add(format!(
            "**Outcome:** {}",
            given_text(&notice.outcome, user)
        ));
        add(format!(
            "**Evidence:** {}",
            given_text(&notice.evidence, user)
        ));
        add(format!("**Retro:** {}", given_text(&notice.retro, user)));
    }
    if let Some(doc) = &posted.doc {
        let path = doc
            .path
            .as_ref()
            .map(|path| format!(" `{}`", one_line(path)));
        add(format!(
            "**Document to mark:** {}{}, {} lines as posted (the posted text is in the desk: \
             `desk show {} --round {number} --json`).",
            one_line(&doc.name),
            path.unwrap_or_default(),
            doc.text.lines().count(),
            ask.id
        ));
    }
    add_shown(&posted.media, lines);
    add_options(&posted.options, lines);
    if !posted.recommend.is_empty() {
        let recommend = one_line(&posted.recommend);
        lines.extend([format!("**Recommended:** {recommend}"), String::new()]);
    }
    for (at, question) in (1..).zip(&posted.questions) {
        add_question(ask, round, at, question, user, lines);
    }
    let comment = match given.comment.trim() {
        "" => String::new(),
        comment => format!(": \"{comment}\""),
    };
    let on = given.given_on();
    lines.push(format!("**{user}{on}:** {}{comment}", answer(round)));
    lines.extend(round.without_verdict());
    let files = given.attachments.iter();
    lines.extend(files.map(|file| format!("Attached: {}", one_line(&file.name))));
    lines.push(String::new());
    add_marks(round, lines);
    if !round.comments.is_empty() {
        lines.push("**Conversation:**".into());
        for said in &round.comments {
            let from = match &said.session {
                Some(session) if *session != said.author => format!(" ({})", one_line(session)),
                _ => String::new(),
            };
            let (author, text) = (one_line(&said.author), one_line(&said.text));
            lines.push(format!("- {author}{from}: {text}"));
        }
        lines.push(String::new());
    }
}

/// A grilling round's question: what was asked and shown, and the answer.
fn add_question(
    ask: &Ask,
    round: &Round,
    at: usize,
    question: &Question,
    user: &str,
    lines: &mut Vec<String>,
) {
    lines.extend([
        format!("### Q{at}. {}", one_line(&question.title)),
        String::new(),
    ]);
    if !question.question.is_empty() {
        lines.extend([given_text(&question.question, user), String::new()]);
    }
    add_shown(&question.media, lines);
    add_options(&question.options, lines);
    if !question.recommend.is_empty() {
        let recommend = one_line(&question.recommend);
        lines.extend([format!("**Recommended:** {recommend}"), String::new()]);
    }
    if let Some((before, old)) = ask.followed_up(round, question) {
        let (number, title) = (before.round, one_line(&old.title));
        let said = one_line(&before.grill_words(old));
        let on = (before.answer.as_ref()).map_or_else(String::new, Answer::given_on);
        lines.extend([
            format!("Follows round {number}'s \"{title}\", where {user}{on} {said}."),
            String::new(),
        ]);
    }
    let said = one_line(&round.grill_words(question));
    let on = (round.answer.as_ref()).map_or_else(String::new, Answer::given_on);
    lines.extend([format!("**{user}{on}:** {said}"), String::new()]);
}

/// The marks, each so that it reads alone.
fn add_marks(round: &Round, lines: &mut Vec<String>) {
    let on_text = round.text_marks();
    if !on_text.is_empty() {
        lines.push(
            "**Marks on the document** (the words marked, then them in context between « and »):"
                .into(),
        );
        for (at, mark) in (1..).zip(on_text) {
            lines.extend(on_words(at, mark));
        }
        lines.push(String::new());
    }
    let on_media = round.media_mark_lines();
    if !on_media.is_empty() {
        lines.push(
            "**Marks on the pictures** (where, as percent of width and height from the top left):"
                .into(),
        );
        for (mark, line) in on_media {
            let of = |media: &&Media| Some(&media.id) == mark.media.as_ref();
            let caption = (round.posted.all_media().find(of))
                .and_then(|media| media.caption.as_deref())
                .filter(|caption| !caption.is_empty())
                .map(|caption| format!(" (shows: {})", one_line(caption)));
            lines.push(format!("- {line}{}", caption.unwrap_or_default()));
        }
        lines.push(String::new());
    }
}

fn on_words(at: usize, mark: &Mark) -> [String; 2] {
    let text = one_line(&mark.text);
    let mut said = match mark.kind {
        MarkKind::Rewrite => format!(" → rewrite as \"{text}\""),
        MarkKind::Tick => " (keep)".into(),
        MarkKind::Strike => " (cut)".into(),
        _ => String::new(),
    };
    if mark.kind != MarkKind::Rewrite && !text.is_empty() {
        said += &format!(": \"{text}\"");
    }
    let quote = mark.quote.as_deref().unwrap_or_default();
    let before = spaced(mark.before.as_deref().unwrap_or_default());
    let after = spaced(mark.after.as_deref().unwrap_or_default());
    let (line, kind) = (mark.line.unwrap_or_default(), mark.kind.word());
    [
        format!("{at}. line {line}, {kind} \"{}\"{said}  ", one_line(quote)),
        format!("   in context: …{before}«{}»{after}…", spaced(quote)),
    ]
}

/// On one line, with the space at its ends that keeps words apart.
fn spaced(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c.is_whitespace() {
            true if out.ends_with(' ') => {}
            true => out.push(' '),
            false => out.push(c),
        }
    }
    out
}

fn add_shown(media: &[Media], lines: &mut Vec<String>) {
    if !media.is_empty() {
        lines.push("**Shown:**".into());
        lines.extend(media.iter().map(shown));
        lines.push(String::new());
    }
}

fn shown(media: &Media) -> String {
    let caption = (media.caption.as_deref())
        .filter(|caption| !caption.is_empty())
        .map(|caption| format!(": {}", one_line(caption)));
    let (id, path) = (&media.id, one_line(&media.path));
    format!("- {id} `{path}`{}", caption.unwrap_or_default())
}

fn add_options(options: &[Choice], lines: &mut Vec<String>) {
    if options.is_empty() {
        return;
    }
    lines.push("**Options:**".into());
    for (at, option) in options.iter().enumerate() {
        let why = match option.why.is_empty() {
            true => String::new(),
            false => format!(": {}", one_line(&option.why)),
        };
        lines.push(format!("- {}{why}", one_line(&option_text(options, at))));
        lines.extend(
            option
                .media
                .iter()
                .map(|media| format!("  {}", shown(media))),
        );
    }
    lines.push(String::new());
}

/// An agent's text as it gave it, but for a backslash that keeps a line of it
/// from reading as a round, a question, an answer or the conversation, which
/// only the desk itself writes.
fn given_text(text: &str, user: &str) -> String {
    let answer = format!("{user}:**");
    let mut out = String::with_capacity(text.len());
    for line in text.trim().split_inclusive(['\n', '\r']) {
        let words = line.trim_start();
        out.push_str(&line[..line.len() - words.len()]);
        let heading = words.trim_start_matches('#');
        let is_numbered = |name: &str| {
            let rest = heading.trim_start().strip_prefix(name);
            rest.is_some_and(|rest| rest.starts_with(|next: char| next.is_ascii_digit()))
        };
        let bold = words.strip_prefix("**");
        let is_said =
            |rest: &&str| rest.starts_with(&answer) || rest.starts_with("Conversation:**");
        if heading.len() < words.len() && (is_numbered("Round ") || is_numbered("Q")) {
            out.push('\\');
            out.push_str(words);
        } else if let Some(rest) = bold.filter(is_said) {
            out.push_str("\\*\\*");
            out.push_str(rest);
        } else {
            out.push_str(words);
        }
    }
    out
}

/// The answer in a few words on one line, what counts in bold.
fn answer(round: &Round) -> String {
    let Some(given) = &round.answer else {
        return String::new();
    };
    if given.verdict == Verdict::Pick {
        let options = &round.posted.options;
        let named = |name: &String| {
            (options.iter().position(|option| option.name == *name))
                .map_or_else(|| name.clone(), |at| option_text(options, at))
        };
        let picked: Vec<String> = given.options.iter().map(named).collect();
        return format!("picked **{}**", one_line(&picked.join(", ")));
    }
    let words = round.answer_words().unwrap_or_default();
    let past = match words.as_str() {
        "accept" => "accepted",
        "send back" => "sent back",
        "acknowledge" => "done",
        "reject" => "rejected",
        other => other,
    };
    format!("**{}**", one_line(past))
}

fn answered_at(round: &Round) -> String {
    let at = round.answer.as_ref().map(|answer| answer.at.clone());
    at.unwrap_or_default()
}

fn day(at: &str) -> &str {
    at.get(..10).unwrap_or(at)
}

/// Text as front matter holds it on one line: JSON's way is YAML's too.
fn quoted(text: &str) -> String {
    Value::String(one_line(text)).to_string()
}
