//! The Desk as a chat has it over MCP: ChatGPT, Grok or Muse, through the
//! node's connectors, which forward these tools. An answer is small until
//! `full` asks for the rest, an ask is found on whichever desk it is on, and
//! what a chat writes is recorded as the chat's (`ahjo_node_kit::mcp::chat`):
//! its comments under its own name, and the user's answer as given on it. A
//! chat takes no answer to what it cannot show the user, ends no work and
//! changes no answer there is. `[desk] chats_answer = false` leaves out the
//! tool that answers: chats then read and comment.

use std::collections::BTreeMap;

use ahjo_core::{Error, TypedCommand};
use ahjo_desk_contract::{
    Ask, GrillAnswer, Posted, ReadBy, Round, Status, Verdict, one_line, recommended,
};
use ahjo_desk_engine::{DraftAnswer, DraftComment, Seen, Store, check_is_open, verdicts};
use ahjo_node_kit::{AgentTools, Command, Effect, mcp};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::settings::Settings;
use crate::{Desk, pictures, round_of, status};

/// How many asks a list or a search gives when not told, and at most.
const ASKS: usize = 10;
const MOST_ASKS: usize = 100;
/// How much of a text an ask's summary gives, in characters.
const LONG: usize = 1_000;
const SHORT: usize = 300;
/// How many marks and comments it gives, the newest.
const LAST: usize = 5;
/// How much of a round's words are given without `full`, in characters.
const WORDS: usize = 4_000;

const INSTRUCTIONS: &str = "Ahjo Desk: what the user's agents ask the user to decide. ask_list \
    gives the asks that wait, ask_search finds one by its words, ask_show gives what is needed to \
    answer one, and ask_read a round in words. ask_comment says something in your own name.";

const ANSWERING: &str = " ask_answer records an answer the user gave you: only what the user said, \
    never your own guess.";

/// List the desk's open questions, the asks waiting for the user to decide, newest first, on every
/// desk; completion notices, which say how work came out, are among them. status lists others.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct List {
    /// Only this desk's, by its key.
    #[serde(skip_serializing_if = "Option::is_none")]
    desk: Option<String>,
    /// open when omitted.
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<Status>,
    /// Only one kind: look, decide, do, grill, hands or completion.
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    /// Maximum asks: 10 when omitted.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 100))]
    limit: Option<usize>,
}

/// Find asks on the user's desks by the words in them: what was asked, answered, marked, commented
/// or written in their documents, in any round.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Search {
    /// An ask is found when it holds each of these words, in any case.
    words: String,
    /// Only this desk's, by its key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    desk: Option<String>,
    /// Maximum asks: 10 when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 100))]
    limit: Option<usize>,
}

/// Show one ask of the desk as it stands: the question, its options, the answer if there is one,
/// and what answering it needs. A completion notice is shown so too.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Show {
    /// Such as AH194.
    id: String,
    /// Its desk's key, needed only when the id alone does not find it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    desk: Option<String>,
    /// true gives every text whole, and every mark and comment.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    full: bool,
}

/// Read one round of an ask in words: what was asked, the user's answer, marks and captions, and
/// the comments. full adds the whole document, and the document_read that answering it needs.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Read {
    /// Such as AH194.
    id: String,
    /// The current one when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    round: Option<i64>,
    /// Its desk's key, needed only when the id alone does not find it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    desk: Option<String>,
    /// true gives the whole round and its document's text.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    full: bool,
}

/// Say something under an ask on the desk, in your own name and never as the user. Who asked sees
/// it; the ask still waits for its answer.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Say {
    /// Such as AH194.
    id: String,
    text: String,
    /// The round it is about: refused if a newer one has come.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    round: Option<i64>,
    /// Its desk's key, needed only when the id alone does not find it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    desk: Option<String>,
}

/// Submit the user's answer to an ask on the desk: only what the user said in this chat, nothing
/// you infer. Then repeat it back to the user. Call ask_show first: it says what this needs.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Give {
    /// Such as AH194.
    id: String,
    /// As ask_show gave it: refused if a newer round has come.
    round: i64,
    /// As ask_show gave it: refused if the ask changed since.
    revision: i64,
    /// Of an ask with a document: as ask_read with full gave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    document_read: Option<String>,
    /// One that ask_show names, such as pick, accept or send back. marks is an answer in words
    /// alone, in comment.
    #[schemars(with = "String")]
    verdict: Verdict,
    /// With pick: the names of the options the user chose.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    options: Vec<String>,
    /// The user's own words.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    comment: String,
    /// With grill: each question's answer, by its id. One the user skipped is left out.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    answers: BTreeMap<String, GrillAnswer>,
    /// Its desk's key, needed only when the id alone does not find it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    desk: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
struct Listed {
    asks: Vec<Line>,
    /// How many there are, with those past the limit.
    total: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    left_out: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
struct Line {
    id: String,
    /// Its desk's name.
    desk: String,
    kind: String,
    status: Status,
    title: String,
    /// The answer in a few words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    answer: Option<String>,
    /// Where the words searched for are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    found: Option<String>,
    updated_at: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
struct Shown {
    id: String,
    desk: String,
    kind: String,
    status: Status,
    round: i64,
    revision: i64,
    /// The issue it is about.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    issue: String,
    title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    question: String,
    /// What the agent recommends.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    recommend: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    options: Vec<Offered>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    questions: Vec<Asked>,
    /// Of a completion notice: how the work ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ending: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    outcome: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    evidence: Option<String>,
    /// Its pictures and clips, by their captions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pictures: Vec<String>,
    /// The name of its document, whose text ask_read gives with full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    document: Option<String>,
    /// What the user marked, in words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    marks: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    comments: Vec<String>,
    /// The answer it has, and what it was given on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    answer: Option<String>,
    /// How many rounds came before: ask_read gives each.
    #[serde(default, skip_serializing_if = "is_none")]
    earlier_rounds: usize,
    /// The verdicts ask_answer takes for it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    verdicts: Vec<Verdict>,
    /// Why no chat answers it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refused: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    left_out: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
struct Offered {
    name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    why: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
struct Asked {
    id: String,
    title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    question: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    recommend: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    options: Vec<Offered>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
struct Words {
    text: String,
    /// Given with the whole document: ask_answer takes it as the sign that it was read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    document_read: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    left_out: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
struct Said {
    id: String,
    round: i64,
    /// Whose name it is under.
    author: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
struct Recorded {
    id: String,
    /// Its desk's name.
    desk: String,
    title: String,
    round: i64,
    revision: i64,
    /// The answer as the desk has it: repeat it back to the user.
    recorded: String,
    status: Status,
    /// Whether the session that asked was told of it: tell the user.
    told: String,
}

ahjo_core::typed_commands! {
    List => "ask_list", Listed;
    Search => "ask_search", Listed;
    Show => "ask_show", Shown;
    Read => "ask_read", Words;
    Say => "ask_comment", Said;
    Give => "ask_answer", Recorded;
}

pub(crate) fn tools(desk: &Desk) -> AgentTools {
    let mut instructions = INSTRUCTIONS.to_owned();
    let mut tools = vec![
        desk.tool(Effect::Reads, list),
        desk.tool(Effect::Reads, search),
        desk.tool(Effect::Reads, show),
        desk.tool(Effect::Reads, read),
        desk.tool(Effect::Writes, say),
    ];
    if desk.settings.chats_answer {
        instructions += ANSWERING;
        tools.push(desk.tool(Effect::Writes, give));
    }
    AgentTools {
        instructions,
        tools,
        renamed: &[],
    }
}

impl Desk {
    /// The tool whose answer `run` works out from the records.
    fn tool<C, F>(&self, effect: Effect, run: F) -> Command
    where
        C: TypedCommand<Output: JsonSchema> + JsonSchema + Send + 'static,
        F: Fn(&Store, &Settings, C) -> Result<C::Output, Error> + Copy + Send + Sync + 'static,
    {
        let (store, settings) = (self.store.clone(), self.settings.clone());
        Command::for_request(effect, move |asked: C| {
            let (store, settings) = (store.clone(), settings.clone());
            async move {
                // The chat that a call is from goes with it.
                mcp::blocking(move || run(&store, &settings, asked))
                    .await
                    .unwrap_or_else(|error| Err(Error::new("store_failed", error.to_string())))
            }
        })
        .with_error_status(status)
    }
}

fn list(store: &Store, settings: &Settings, asked: List) -> Result<Listed, Error> {
    let status = asked.status.unwrap_or(Status::Open);
    let mut found = Vec::new();
    for desk in settings.listed(asked.desk.as_deref())? {
        let (asks, _) = store.list(&desk.key)?;
        let wanted = asks.iter().filter(|ask| {
            ask.now.status == status
                && (asked.kind.as_ref()).is_none_or(|kind| *kind == ask.now.posted.kind)
        });
        found.extend(wanted.map(|ask| line(&ask.line(), &desk.name, None)));
    }
    listed(found, asked.limit)
}

fn search(store: &Store, settings: &Settings, asked: Search) -> Result<Listed, Error> {
    if asked.words.trim().is_empty() {
        return Err(Error::new("bad_search", "Name the words to find"));
    }
    let mut found = Vec::new();
    for desk in settings.listed(asked.desk.as_deref())? {
        let asks = store.search(&desk.key, &asked.words)?;
        found.extend((asks.iter()).map(|it| line(&it.ask, &desk.name, Some(&it.text))));
    }
    listed(found, asked.limit)
}

fn line(ask: &ahjo_desk_contract::AskLine, desk: &str, found: Option<&str>) -> Line {
    let title = one_line(&ask.title);
    Line {
        id: ask.id.clone(),
        desk: desk.to_owned(),
        kind: ask.kind.clone(),
        status: ask.status,
        answer: (ask.says != title).then(|| short(&ask.says, SHORT)),
        found: found.map(|text| text.trim().to_owned()),
        title: short(&title, SHORT),
        updated_at: ask.updated_at.clone(),
    }
}

/// The last changed first, as many as are asked for.
fn listed(mut asks: Vec<Line>, limit: Option<usize>) -> Result<Listed, Error> {
    let limit = limit.unwrap_or(ASKS);
    if !(1..=MOST_ASKS).contains(&limit) {
        let why = format!("limit is from 1 to {MOST_ASKS}");
        return Err(Error::new("invalid_argument", why));
    }
    asks.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    let total = asks.len();
    asks.truncate(limit);
    let left_out = (total > limit).then(|| {
        let older = total - limit;
        match total <= MOST_ASKS {
            true => format!("{older} older: limit {total} gives them too"),
            false => format!("{older} older: a higher limit gives more, {MOST_ASKS} at most"),
        }
    });
    Ok(Listed {
        asks,
        total,
        left_out,
    })
}

/// The ask called `id`, with its desk's key and name: on the desk `named`,
/// else on the one whose asks are called so.
fn found(
    store: &Store,
    settings: &Settings,
    id: &str,
    named: Option<&str>,
) -> Result<(String, String, Ask), Error> {
    let id = id.trim().to_uppercase();
    let is_its = |prefix: &str| {
        let number = id.strip_prefix(prefix);
        number.is_some_and(|it| !it.is_empty() && it.bytes().all(|b| b.is_ascii_digit()))
    };
    let mut desks = settings.listed(named)?;
    desks.retain(|desk| named.is_some() || is_its(&desk.prefix));
    let desk = match desks.len() {
        1 => desks.remove(0),
        0 => {
            let why = format!("No desk has an ask {id}; ask_search finds one by its words");
            return Err(Error::new("unknown_ask", why));
        }
        _ => {
            let keys: Vec<&str> = desks.iter().map(|desk| &*desk.key).collect();
            let why = format!(
                "Several desks have a {id}; name one in desk: {}",
                keys.join(", ")
            );
            return Err(Error::new("which_desk", why));
        }
    };
    let ask = store.ask(&desk.key, &id)?;
    Ok((desk.key, desk.name, ask))
}

/// Why no chat answers `ask` as it stands, if none does.
fn refused(settings: &Settings, ask: &Ask) -> Option<String> {
    if !settings.chats_answer {
        let why = "Chats read and comment here: the user answers on the Desk itself";
        return Some(why.into());
    }
    let over = check_is_open(ask).err();
    over.map(|error| error.message)
        .or_else(|| only_in_the_app(ask))
}

/// Why the user answers `ask` in the app alone, if so.
fn only_in_the_app(ask: &Ask) -> Option<String> {
    let id = &ask.id;
    let posted = &ask.now.posted;
    if posted.is_notice() {
        return Some(format!(
            "{id} is a completion notice: closing the work or sending it back is the user's own \
             press in the Desk app. You may comment on it with ask_comment"
        ));
    }
    let replies = posted.replies.iter();
    let is_seen = posted.all_media().next().is_some()
        || tells_of_pictures(posted)
        || ask.now.media_marks().next().is_some()
        || (replies.map(|reply| &reply.was)).any(|mark| !mark.kind.is_on_text());
    is_seen.then(|| {
        format!(
            "{id} shows or links to pictures, or has marks on them, which you cannot see: the \
             user looks at them and answers in the Desk app"
        )
    })
}

/// Whether a text of `posted` shows a picture or links to one.
fn tells_of_pictures(posted: &Posted) -> bool {
    let options = posted.options.iter();
    let options = options.chain(posted.questions.iter().flat_map(|it| &it.options));
    let questions = posted.questions.iter();
    let texts = [&posted.question, &posted.recommend].into_iter();
    let mut texts = texts
        .chain(questions.flat_map(|it| [&it.question, &it.recommend]))
        .chain(options.map(|it| &it.why))
        .chain(posted.doc.as_ref().map(|doc| &doc.text));
    texts.any(|text| pictures::are_in(text))
}

/// What the document of `round` of the ask `id` is known by once it was
/// read there. A hash of the text alone is told elsewhere, as the version of
/// a file with the same text, so whose it is goes in too.
fn mark_of(desk: &str, id: &str, round: i64, text: &str) -> String {
    let whose = format!("{desk}\0{id}\0{round}\0");
    let hash = Sha256::new().chain_update(whose).chain_update(text);
    let hash = hash.finalize();
    let start = hash.iter().take(8);
    start.map(|byte| format!("{byte:02x}")).collect()
}

/// Cuts texts short unless all is asked for, and keeps what it cut.
struct Cut {
    full: bool,
    out: Vec<String>,
}

impl Cut {
    fn text(&mut self, what: &str, text: &str, most: usize) -> String {
        if self.full || text.chars().count() <= most {
            return text.to_owned();
        }
        if !self.out.iter().any(|it| it == what) {
            self.out.push(what.to_owned());
        }
        short(text, most)
    }

    /// The newest of `lines`.
    fn last(&mut self, what: &str, mut lines: Vec<String>) -> Vec<String> {
        if !self.full && lines.len() > LAST {
            let older = lines.len() - LAST;
            lines.drain(..older);
            self.out.push(format!("{older} earlier {what}"));
        }
        let cut = |line: &String| self.text(what, line, SHORT);
        lines.iter().map(cut).collect()
    }

    fn options(&mut self, options: &[ahjo_desk_contract::Choice]) -> Vec<Offered> {
        let offered = options.iter().map(|option| Offered {
            // Whole: an answer names it.
            name: option.name.clone(),
            why: self.text("reasons", &option.why, SHORT),
        });
        offered.collect()
    }

    /// What was left out, and which call gives it: what was cut, then `more`.
    fn said(self, more: Vec<String>) -> Option<String> {
        let cut = (!self.out.is_empty())
            .then(|| format!("Cut short: {}. full gives all of it", self.out.join(", ")));
        let said: Vec<String> = cut.into_iter().chain(more).collect();
        (!said.is_empty()).then(|| said.join(". "))
    }
}

fn short(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text.to_owned(),
    }
}

fn is_none(count: &usize) -> bool {
    *count == 0
}

fn show(store: &Store, settings: &Settings, asked: Show) -> Result<Shown, Error> {
    let (_, desk, ask) = found(store, settings, &asked.id, asked.desk.as_deref())?;
    let (now, posted) = (&ask.now, &ask.now.posted);
    let mut cut = Cut {
        full: asked.full,
        out: Vec::new(),
    };
    let questions = posted.questions.iter().map(|it| Asked {
        id: it.id.clone(),
        title: it.title.clone(),
        question: cut.text("questions", &it.question, SHORT),
        recommend: cut.text("recommendations", &it.recommend, SHORT),
        options: cut.options(&it.options),
    });
    let questions = questions.collect();
    let marks = now.text_marks().into_iter().map(|mark| {
        let quote = one_line(mark.quote.as_deref().unwrap_or_default());
        format!("{}: \"{quote}\" {}", mark.kind.word(), one_line(&mark.text))
    });
    let on_media = now.media_mark_lines().into_iter().map(|(_, line)| line);
    let marks: Vec<String> = marks.chain(on_media).collect();
    let comments = now.comments.iter();
    let comments = comments.map(|said| format!("{}: {}", said.author, one_line(&said.text)));
    let comments: Vec<String> = comments.collect();
    let pictures = posted.all_media().map(|media| {
        let caption = one_line(media.caption.as_deref().unwrap_or_default());
        match caption.is_empty() {
            true => media.id.clone(),
            false => format!("{}: {caption}", media.id),
        }
    });
    let pictures: Vec<String> = pictures.collect();
    let refused = refused(settings, &ask);
    let mut more = Vec::new();
    if let Some(doc) = &posted.doc {
        more.push(format!(
            "The text of the document {} is not shown: ask_read with full gives it, and the \
             document_read that answering needs",
            doc.name
        ));
    }
    match ask.history.len() {
        0 => {}
        1 => more.push("Round 1 and its answer: ask_read with round 1 gives them".into()),
        count => more.push(format!(
            "Rounds 1 to {count} and their answers: ask_read with round gives each"
        )),
    }
    let mut takes = Vec::new();
    if refused.is_none() {
        takes.extend_from_slice(verdicts(posted));
    }
    let question = match posted.question == posted.title {
        true => String::new(),
        false => cut.text("question", &posted.question, LONG),
    };
    let notice = posted.notice.as_ref();
    Ok(Shown {
        desk,
        kind: posted.kind.clone(),
        status: now.status,
        round: now.round,
        revision: ask.revision,
        issue: ask.bead.clone(),
        title: posted.title.clone(),
        question,
        recommend: cut.text("recommendation", &posted.recommend, LONG),
        options: cut.options(&posted.options),
        questions,
        ending: notice.map(|it| it.ending.word().to_owned()),
        outcome: notice.map(|it| cut.text("outcome", &it.outcome, LONG)),
        evidence: notice.map(|it| cut.text("evidence", &it.evidence, LONG)),
        pictures: cut.last("pictures", pictures),
        document: posted.doc.as_ref().map(|doc| doc.name.clone()),
        marks: cut.last("marks", marks),
        comments: cut.last("comments", comments),
        answer: answered(now).map(|said| cut.text("answer", &said, LONG)),
        earlier_rounds: ask.history.len(),
        verdicts: takes,
        refused,
        left_out: cut.said(more),
        id: ask.id,
    })
}

/// The answer of `round` with whose it is, what it was given on, and what
/// was answered to each question.
fn answered(round: &Round) -> Option<String> {
    let (answer, words) = (round.answer.as_ref()?, round.answer_words()?);
    let mut said = format!("{}: {words}", answer.signed());
    if !answer.comment.trim().is_empty() {
        said += &format!(" — \"{}\"", answer.comment.trim());
    }
    if answer.verdict == Verdict::Grill {
        for question in &round.posted.questions {
            let given = round.grill_words(question);
            said += &format!("\n{}: {given}", one_line(&question.title));
        }
    }
    Some(said)
}

fn read(store: &Store, settings: &Settings, asked: Read) -> Result<Words, Error> {
    let (desk, _, ask) = found(store, settings, &asked.id, asked.desk.as_deref())?;
    let round = round_of(&ask, asked.round)?;
    let mut text = ask.text(round, ReadBy::Chat);
    if asked.full {
        if let Some(doc) = &round.posted.doc {
            text += &format!("\n\n{}:\n{}", doc.name, doc.text);
        }
        return Ok(Words {
            text,
            document_read: (round.posted.doc.as_ref())
                .map(|doc| mark_of(&desk, &ask.id, round.round, &doc.text)),
            left_out: None,
        });
    }
    let more = text.chars().count().saturating_sub(WORDS);
    let more = (more > 0).then(|| format!("{more} more characters: full gives them"));
    let doc = round.posted.doc.as_ref();
    let doc = doc.map(|doc| format!("The text of the document {}: full gives it", doc.name));
    let left_out: Vec<String> = more.into_iter().chain(doc).collect();
    Ok(Words {
        text: short(&text, WORDS),
        document_read: None,
        left_out: (!left_out.is_empty()).then(|| left_out.join(". ")),
    })
}

/// The chat whose call this is. What it writes is recorded under the name
/// the connector gives it, so a caller without one writes nothing here.
fn chat() -> Result<String, Error> {
    mcp::chat().ok_or_else(|| {
        let why = "Only a chat that calls through Ahjo's connectors writes with these tools; on \
                   the user's machine use the desk command";
        Error::new("no_chat", why)
    })
}

fn say(store: &Store, settings: &Settings, asked: Say) -> Result<Said, Error> {
    let author = chat()?;
    let (desk, _, ask) = found(store, settings, &asked.id, asked.desk.as_deref())?;
    let said = DraftComment {
        author: author.clone(),
        is_user: false,
        session: None,
        text: asked.text,
    };
    let seen = Seen {
        round: asked.round,
        ..Seen::default()
    };
    let ask = store.comment(&desk, &ask.id, seen, said)?;
    Ok(Said {
        round: ask.now.round,
        id: ask.id,
        author,
    })
}

/// Refuses an answer that says it took the recommendation where the pick is
/// not the recommended option.
fn check_recommended(ask: &Ask, answers: &BTreeMap<String, GrillAnswer>) -> Result<(), Error> {
    for question in &ask.now.posted.questions {
        let Some(given) = answers.get(&question.id).filter(|given| given.rec) else {
            continue;
        };
        let names: Vec<&str> = question.options.iter().map(|it| &*it.name).collect();
        let named = recommended(&names, &question.recommend).map(|at| names[at]);
        if named.is_none() || named != given.pick.as_deref() {
            let id = &question.id;
            let why = format!("{id}'s pick is not what was recommended: leave rec out");
            return Err(Error::new("invalid_argument", why));
        }
    }
    Ok(())
}

/// Refuses an answer to an open ask whose document was not read as it
/// stands. One that is over is refused by the store, which says so.
fn check_document(desk: &str, ask: &Ask, read: Option<&str>) -> Result<(), Error> {
    let Some(doc) = ask.now.posted.doc.as_ref() else {
        return Ok(());
    };
    let mark = mark_of(desk, &ask.id, ask.now.round, &doc.text);
    if check_is_open(ask).is_err() || read == Some(&mark) {
        return Ok(());
    }
    let why = format!(
        "{} has a document, {}, to read before it is answered: ask_read with full gives its text, \
         and the document_read to send with the answer",
        ask.id, doc.name
    );
    Err(Error::new("document_unread", why))
}

fn give(store: &Store, settings: &Settings, asked: Give) -> Result<Recorded, Error> {
    let via = chat()?;
    let (desk, name, ask) = found(store, settings, &asked.id, asked.desk.as_deref())?;
    if let Some(why) = only_in_the_app(&ask) {
        return Err(Error::new("only_in_the_app", why));
    }
    check_document(&desk, &ask, asked.document_read.as_deref())?;
    check_recommended(&ask, &asked.answers)?;
    let answer = DraftAnswer {
        by: settings.user.clone(),
        via: Some(via),
        verdict: asked.verdict,
        options: asked.options,
        comment: asked.comment,
        answers: asked.answers,
        attachments: Vec::new(),
    };
    // A round with pictures that came since is a newer one, and refused.
    let seen = Seen {
        round: Some(asked.round),
        revision: Some(asked.revision),
        ..Seen::default()
    };
    let ask = store.answer_for_user(&desk, &ask.id, seen, answer)?;
    // Only the Desk app types into a session.
    let told = match ask.now.posted.session.as_deref() {
        Some(session) => format!(
            "Not told yet: the Desk app tells the session {session}, within moments when it is \
             open, else when it is next opened. The session also learns of this answer when it \
             looks at the desk, or now if it waits there"
        ),
        None => "Not told: the ask names no session. Whoever asked learns of this answer when \
                 they next look at the desk, or now if they wait there"
            .into(),
    };
    Ok(Recorded {
        desk: name,
        title: ask.now.posted.title.clone(),
        told,
        round: ask.now.round,
        revision: ask.revision,
        recorded: answered(&ask.now).unwrap_or_default(),
        status: ask.now.status,
        id: ask.id,
    })
}

#[cfg(test)]
mod tests {
    use super::mark_of;

    #[test]
    fn a_documents_mark_serves_one_round_of_one_ask() {
        let mark = mark_of("lamps", "L1", 1, "The hinge");
        for other in [
            mark_of("gates", "L1", 1, "The hinge"),
            mark_of("lamps", "L2", 1, "The hinge"),
            mark_of("lamps", "L1", 2, "The hinge"),
            mark_of("lamps", "L1", 1, "The hinges"),
        ] {
            assert_ne!(mark, other);
        }
    }
}
