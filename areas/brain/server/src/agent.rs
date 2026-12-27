//! The brain as an agent has it over MCP: the pages that the commands read and
//! write, through the same engine, in the answers that agents' tools had in the
//! program before this one, whose names for them still answer. What a brain
//! sorts its pages by is its own, so a tool offers the collections, kinds and
//! Entity types that this brain has now.

use std::sync::Arc;

use ahjo_brain_contract::CHECK_REFUSED;
use ahjo_brain_contract::pages::{
    COMMIT_UNCLEAR, Claim, EDIT_UNCLEAR, Finding, PageEdit, PageWrite, PageWritten,
    QuestionAnswered, TextEdit, UnsupportedClaim, WRITE_STOPPED,
};
use ahjo_brain_engine::{
    Brain, Document, NotReady, POLICY_FILE, Page, Results, Search as Asked, Shown, Sorts, Unread,
};
use ahjo_core::Error;
use ahjo_node_kit::mcp::Renamed;
use ahjo_node_kit::{AgentTools, Command, Effect, mcp};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Server, by, changed_on, one_section, wire};

/// How many results a tool gives when not told, and at most.
const RESULTS: usize = 12;
const MOST_RESULTS: usize = 50;
/// How far into what a search found a cursor may point.
const MOST_FOUND: usize = 1_000;
/// How many letters of a text a tool gives when not told, and at most.
const LETTERS: usize = 100_000;
const MOST_LETTERS: usize = 200_000;
/// The most bytes of a page that a chat which may not read writes: checking
/// them holds up all other changes. The longest page of the user's brain had
/// 199 KB in December 2026.
const MOST_WRITTEN: usize = 256 * 1024;
/// What a chat gets of a search and of a page when it names no limit: a search
/// was 8 KB and a page 10 KB, before the chat could tell whether it is the
/// one it wants (ahjo-k1dq.14). Of 207 pages found, 55% fit whole, and of the
/// rest the start says whether to go on; of each line, enough to choose by.
const CHAT_RESULTS: usize = 8;
const CHAT_LETTERS: usize = 6_000;
/// The most bytes that such an answer of a page takes, but for its own words
/// on what it left out: quotes, new lines and letters outside ASCII take more
/// than one each, and what is said of the page goes with its text.
const CHAT_BYTES: usize = 9_600;
/// The least of a page's text that is given, whatever else there is.
const LEAST_LETTERS: usize = 1_000;
const CHAT_RELATED: usize = 8;
const CHAT_LINE: usize = 120;
/// How many topics the map names at most.
const TOPICS: usize = 500;

const INSTRUCTIONS: &str = "Ahjo Brain: what the user and their agents know, as pages of Markdown \
    that link to each other. brain_search finds pages by word, brain_show reads one with what it \
    links to and what links to it, brain_entity finds the page of a person, a project or a thing, \
    and brain_map lists the topics. brain_edit_page corrects a page and brain_write_page makes \
    one. brain_propose_context hands over what you do not know the place of, and \
    brain_ingest_source a whole document. Each write is a Git commit, so brain_page_history \
    shows it and it can be undone.";

/// Ask the Brain a question that needs several pages. An agent reads them, which takes a minute or
/// more: brain_search is faster when a page would do. Each claim quotes the page it rests on.
/// `missing` is what the Brain does not hold.
#[derive(Deserialize, Serialize, JsonSchema)]
struct AskContext {
    /// A specific question to answer from the Brain.
    question: String,
    /// Any unique string, so that a slow answer is not lost: the call then answers within 25 s,
    /// with `running` when the question still runs. Call again with the same question and key to
    /// wait for that answer, which is kept for an hour. A question nobody waits for ends after 2
    /// minutes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<String>,
}

/// The answer to a question, or word that it still runs.
#[derive(Default, Deserialize, Serialize, JsonSchema)]
struct AskAnswer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    claims: Option<Vec<Claim>>,
    /// What was asked and the Brain does not hold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    missing: Option<String>,
    /// What the agent claimed and no page bears out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    unsupported: Option<Vec<UnsupportedClaim>>,
    /// There is no answer yet: what to call to wait for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    running: Option<String>,
}

impl From<QuestionAnswered> for AskAnswer {
    fn from(answer: QuestionAnswered) -> AskAnswer {
        AskAnswer {
            claims: Some(answer.claims),
            missing: Some(answer.missing),
            unsupported: Some(answer.unsupported),
            running: None,
        }
    }
}

/// Search what is known across projects and domains (methods, research, lessons) and the records
/// behind it. Gives pages best first, each with a summary and the slug that brain_show takes. If
/// has_match is false, there are weak leads at most.
#[derive(Deserialize, Serialize, JsonSchema)]
struct Search {
    /// Words to search for. Try aliases and plain synonyms if the first words find nothing.
    query: String,
    /// One facet from the brain's facet list (brain_map returns it).
    facet: Option<String>,
    /// Only pages of this kind.
    kind: Option<String>,
    /// Omit for every current collection, or name one.
    collection: Option<String>,
    /// Maximum results: 12, for a chat 8.
    #[schemars(range(min = 1, max = 50))]
    limit: Option<usize>,
    /// An answer's next_cursor.
    cursor: Option<String>,
    /// In full.
    full: Option<bool>,
}

/// Read one brain page by slug, title or alias, with one-line summaries of the pages it links to
/// and those that link to it. If it has superseded_by, read the newer page. A very long page is
/// cut: go on from next_offset.
#[derive(Deserialize, Serialize, JsonSchema)]
struct Show {
    /// Page slug from brain_search or brain_map, such as a [[slug]] link target.
    slug: String,
    /// A commit from brain_page_history, to show the page as of then.
    revision: Option<String>,
    /// Where to go on, as next_offset gives it.
    offset: Option<usize>,
    /// Only the section of this name, as brain_search gives it.
    section: Option<String>,
    /// Maximum characters: 100000, for a chat 6000.
    limit: Option<usize>,
    /// In full.
    full: Option<bool>,
}

/// Find the one canonical page for a person, organization, project, product, system, place or
/// concept by its slug, title or alias, with summaries of the pages that link to it: "what do we
/// know about X" in one call. Without a name, lists every declared Entity, optionally of one type.
/// A name several Entities share returns them all with ambiguous true; ask again by slug or with a
/// type. Not every subject is an Entity: brain_search when nothing is found.
#[derive(Deserialize, Serialize, JsonSchema)]
struct Entity {
    /// A slug, title or alias. Omit to list Entities.
    name: Option<String>,
    /// Only Entities of this type.
    #[serde(rename = "type")]
    entity: Option<String>,
    /// Maximum results: 50 when omitted.
    #[schemars(range(min = 1, max = 50))]
    limit: Option<usize>,
}

/// Read the preserved text bytes of a source page (kind source) in character windows; cite its
/// slug and sha256. Statuses: ok is readable; external is a reference only; binary, missing,
/// corrupt, secret and too_large are unreadable. External references are never dereferenced.
/// Offset defaults to 0.
#[derive(Deserialize, Serialize, JsonSchema)]
struct ReadSource {
    /// Source page slug from brain_search or brain_show.
    slug: String,
    /// Character offset into the stored text.
    offset: Option<usize>,
    /// Maximum characters: 100000 when omitted.
    #[schemars(range(min = 1, max = 200000))]
    limit: Option<usize>,
}

/// List current topics in the brain with their one-line summaries and facets, optionally for one
/// facet. Start here to browse.
#[derive(Deserialize, Serialize, JsonSchema)]
struct Map {
    /// One facet from the brain's facet list (brain_map returns it).
    facet: Option<String>,
}

/// Correct or extend one brain page in place: each edit replaces old_text, which must appear
/// exactly once in the page, with new_text. Use it to fix a wrong fact, update a stale line or add
/// a paragraph. Every edit is a Git commit, so it can be read back with brain_page_history and
/// undone. Read the page with brain_show first so old_text matches exactly.
#[derive(Deserialize, Serialize, JsonSchema)]
struct EditPage {
    /// The page to edit, as brain_show names it.
    slug: String,
    /// Replacements, applied in order: from 1 to 20.
    edits: Vec<TextEdit>,
    /// One line saying what this edit changes and why.
    message: String,
}

/// Create a page, or replace a whole page, at a path in the brain ending in .md. See an existing
/// page with brain_show for the frontmatter this brain asks of its pages, such as kind and summary.
/// Prefer brain_edit_page for a correction. Pass exactly one guard: new: true to create a page
/// where there is none; base, to change it from what you read; or replace: true to overwrite it
/// whatever it holds. Without one, an existing page is refused as base_required: read it with full.
/// Text the page already holds is no change. Every write is a Git commit and can be undone.
#[derive(Deserialize, Serialize, JsonSchema)]
struct WritePage {
    /// Page path from the top of the brain, such as sailing/boat-maintenance.md.
    path: String,
    /// The whole page as Markdown, frontmatter included.
    content: String,
    /// One line saying what this page is or what changed.
    message: String,
    /// Create the page; refused if it exists.
    new: Option<bool>,
    /// The page as you read it whole: brain_show's version, not a part's part_of. The write is refused if the page has changed since.
    base: Option<String>,
    /// Overwrite the page whatever it holds now.
    replace: Option<bool>,
}

/// List the commits that changed one page, newest first: revision, time, author and message. Pass a
/// revision to brain_show to read the page as it was, and write it back with brain_write_page to
/// undo a change.
#[derive(Deserialize, Serialize, JsonSchema)]
struct PageHistory {
    /// The page, as brain_show names it; its path when it is deleted.
    slug: String,
    /// Maximum results: 12 when omitted.
    #[schemars(range(min = 1, max = 50))]
    limit: Option<usize>,
}

/// Hand the brain one coherent piece of lasting knowledge whose place you do not know: a fact, a
/// lesson, a preference or a decision. It is filed as a note in the brain inbox, readable at once,
/// to be put in its place later. To correct a page you can see, use brain_edit_page instead. Do not
/// send task status, transcripts, or secrets.
#[derive(Deserialize, Serialize, JsonSchema)]
struct ProposeContext {
    /// The durable context to propose, in plain prose.
    text: String,
    /// Where this came from, such as the conversation or source it was stated in.
    provenance: Option<String>,
}

/// Record that the brain lacked context you needed. Files a note in the brain inbox for whoever
/// tends the brain. Send no secrets or transcripts.
#[derive(Deserialize, Serialize, JsonSchema)]
struct RecordContextGap {
    /// The bounded subject where context was missing.
    subject: String,
    /// What you were trying to find out.
    question: String,
    /// What information was missing and why it would help.
    missing: String,
}

/// Hand the brain a whole source document: a conversation export, an interview transcript, an
/// article, notes. The text is stored verbatim in the source store, and a source page lands in the
/// brain inbox, readable at once, to be filed under the subject you name. Use brain_propose_context
/// for a single fact.
#[derive(Deserialize, Serialize, JsonSchema)]
struct IngestSource {
    /// What the source is, in a few words.
    title: String,
    /// The complete source text.
    text: String,
    /// Optional original filename; its extension is kept when known.
    filename: Option<String>,
    /// Where the source came from and when.
    provenance: Option<String>,
    /// Optional brain subject the source belongs to.
    subject: Option<String>,
}

/// A page in a list.
#[derive(Deserialize, Serialize, JsonSchema)]
struct Card {
    slug: String,
    title: String,
    kind: String,
    collection: String,
    summary: String,
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    expires: Option<String>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct SearchResults {
    results: Vec<Found>,
    /// There are more: search again with other words, a larger limit or next_cursor.
    truncated: bool,
    /// Where the next results start; absent at the end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    next_cursor: Option<String>,
    has_match: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    /// What this summary leaves out, and what gives it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    shortened: Option<String>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
enum Found {
    Full(SearchResult),
    Line(FoundLine),
}

/// A result in short.
#[derive(Deserialize, Serialize, JsonSchema)]
struct FoundLine {
    /// Its slug, which brain_show takes.
    id: String,
    title: String,
    kind: String,
    collection: String,
    summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    superseded_by: Vec<String>,
    weak: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    section: Option<String>,
    snippet: String,
    /// The day the page last changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    changed_on: Option<String>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct SearchResult {
    /// Its slug, which brain_show takes.
    id: String,
    #[serde(flatten)]
    card: Card,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    superseded_by: Vec<String>,
    weak: bool,
    term_coverage: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    section: Option<String>,
    snippet: String,
    /// The day the page last changed.
    #[serde(skip_serializing_if = "Option::is_none")]
    changed_on: Option<String>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct PageRead {
    /// None for a page that is deleted, read at a revision.
    #[serde(flatten)]
    now: Option<PageNow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    revision: Option<String>,
    /// Names the page as it is now: pass it to brain_write_page as base.
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    /// The part of the page that content is, where a section was asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    section: Option<PagePart>,
    /// What a part is of, in place of the version: another one on the next part says that the page
    /// changed in between, so read it again from the start. brain_write_page takes none as base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    part_of: Option<String>,
    content: String,
    truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_offset: Option<usize>,
    /// What this summary leaves out, and what gives it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    shortened: Option<String>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct PagePart {
    name: String,
    /// Where it begins in the page.
    offset: usize,
    characters: usize,
    /// The length of the whole page in characters.
    of: usize,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct PageNow {
    #[serde(flatten)]
    card: Card,
    facets: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    entity: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    superseded_by: Vec<String>,
    /// What to know before relying on it.
    #[serde(skip_serializing_if = "Option::is_none")]
    notice: Option<String>,
    /// The paths of other pages that go by the same name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    also: Vec<String>,
    related: Vec<Related>,
    related_truncated: bool,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct Related {
    slug: String,
    summary: String,
    kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    relation: Option<String>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct EntityAnswer {
    ambiguous: bool,
    entities: Vec<EntityCard>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    linked_from: Vec<Related>,
    truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct EntityCard {
    #[serde(flatten)]
    card: Card,
    entity: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    names: Vec<String>,
}

#[derive(Default, Deserialize, Serialize, JsonSchema)]
struct SourceText {
    slug: String,
    title: String,
    status: String,
    /// Where an external source is.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    reference: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    sha256: String,
    /// What its file's name ends in.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    media: String,
    /// The length of the whole text in characters.
    #[serde(skip_serializing_if = "Option::is_none")]
    characters: Option<usize>,
    offset: usize,
    content: String,
    truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_offset: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct MapAnswer {
    #[serde(skip_serializing_if = "Option::is_none")]
    facet: Option<String>,
    facets: Vec<String>,
    topics: Vec<Topic>,
    /// There are more: name a facet.
    truncated: bool,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct Topic {
    slug: String,
    summary: String,
    facets: Vec<String>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct Receipt {
    /// Absent when nothing changed and you may not read the brain.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    path: String,
    /// False when the page already read that way and nothing changed.
    committed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    revision: Option<String>,
    /// Names the page as it is now: pass it to brain_write_page as base.
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    /// The hash of a source's text.
    #[serde(skip_serializing_if = "Option::is_none")]
    sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    warnings: Vec<String>,
    /// What happened, and what to do.
    receipt: String,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct HistoryAnswer {
    path: String,
    commits: Vec<Revision>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
struct Revision {
    revision: String,
    time: String,
    author: String,
    message: String,
}

ahjo_core::typed_commands! {
    Search => "brain_search", SearchResults;
    Show => "brain_show", PageRead;
    Entity => "brain_entity", EntityAnswer;
    ReadSource => "brain_read_source", SourceText;
    Map => "brain_map", MapAnswer;
    AskContext => "brain_ask", AskAnswer;
    EditPage => "brain_edit_page", Receipt;
    WritePage => "brain_write_page", Receipt;
    PageHistory => "brain_page_history", HistoryAnswer;
    ProposeContext => "brain_propose_context", Receipt;
    RecordContextGap => "brain_record_context_gap", Receipt;
    IngestSource => "brain_ingest_source", Receipt;
}

/// What the tools were called in the program before this one.
const RENAMED: &[Renamed] = &[
    was("search", "brain_search"),
    was("show", "brain_show"),
    was("entity", "brain_entity"),
    was("read_source", "brain_read_source"),
    was("map", "brain_map"),
    was("ask_context", "brain_ask"),
    was("edit_page", "brain_edit_page"),
    was("write_page", "brain_write_page"),
    was("page_history", "brain_page_history"),
    was("propose_context", "brain_propose_context"),
    was("record_context_gap", "brain_record_context_gap"),
    was("ingest_source", "brain_ingest_source"),
];

const fn was(was: &'static str, now: &'static str) -> Renamed {
    Renamed {
        was,
        now,
        on: "2026-12-23",
        issue: "ahjo-k1dq.9",
    }
}

pub fn tools(server: &Server) -> AgentTools {
    let choosing = |command, field, of| choosing(&server.brain, command, field, of);
    let search = server.reads(search);
    let search = choosing(search, "collection", |sorts| sorts.collections);
    let search = choosing(search, "kind", |sorts| sorts.kinds);
    let entity = choosing(server.reads(entity), "type", |sorts| sorts.entities);
    let writes = Effect::Writes;
    AgentTools {
        instructions: INSTRUCTIONS.to_owned(),
        tools: vec![
            search,
            server.reads(show),
            entity,
            server.reads(read_source),
            server.reads(map),
            ask_context(server),
            server.runs(writes, |brain, asked: EditPage| {
                let name = asked.slug.clone();
                let request = PageEdit {
                    page: asked.slug,
                    edits: asked.edits,
                    message: asked.message,
                    local: false,
                };
                let done = crate::edit(brain, request).and_then(|done| {
                    // Edits that undo each other leave no commit to show for
                    // what they tell of the page.
                    let is_same = done.commit.is_none() && done.problems.is_empty();
                    match is_same && !mcp::may_read() {
                        true => Err(Error::new(EDIT_UNCLEAR, NOT_EDITED)),
                        false => written(done, &name, "Updated"),
                    }
                });
                done.map_err(|error| unplaced(brain, error, &name))
            }),
            server.runs(writes, |brain, asked: WritePage| {
                let length = asked.content.len();
                if length > MOST_WRITTEN && !mcp::may_read() {
                    return Err(bad(format!(
                        "a page written by a chat that may not read the brain has at most \
                         {MOST_WRITTEN} bytes, and this has {length}: make several pages of it"
                    )));
                }
                // An empty base is of a page that never was.
                let is_first = asked
                    .base
                    .as_deref()
                    .is_some_and(|base| base.trim().is_empty());
                let new = asked.new == Some(true) || is_first;
                // Together they write over a page an agent took to be new.
                if new && asked.replace == Some(true) {
                    let message = "pass exactly one of new, base and replace";
                    return Err(Error::new("bad_request", message));
                }
                if asked.base.as_deref().is_some_and(is_part) {
                    let message = "base is the version of a page read whole, and this is the \
                                   part_of of a part: read the page whole";
                    return Err(Error::new("bad_request", message));
                }
                let path = asked.path.clone();
                let request = PageWrite {
                    path: asked.path,
                    text: asked.content,
                    message: asked.message,
                    base: asked.base.filter(|_| !is_first),
                    new,
                    replace: asked.replace == Some(true),
                    local: false,
                };
                let did = if request.new { "Created" } else { "Updated" };
                let done = crate::write(brain, request);
                written(done?, &path, did)
            }),
            server.reads(|brain, asked: PageHistory| {
                let limit = limit(asked.limit, RESULTS)?;
                let (path, versions) = brain.history(&asked.slug, Some(limit))?;
                let commits = (versions.into_iter()).map(|version| Revision {
                    revision: version.commit,
                    time: version.time,
                    author: version.author,
                    message: version.message,
                });
                Ok(HistoryAnswer {
                    path,
                    commits: commits.collect(),
                })
            }),
            server.runs(writes, |brain, asked: ProposeContext| {
                let text = said("text", &asked.text)?;
                let origin = asked.provenance.as_deref();
                let done = brain.propose(first_sentence(text), text, text, origin, &by())?;
                filed(wire::written(brain, done), None)
            }),
            server.runs(writes, |brain, asked: RecordContextGap| {
                let subject = said("subject", &asked.subject)?;
                let body = format!(
                    "An agent found the brain missing context.\n\n## Question\n\n{}\n\n\
                     ## What was missing\n\n{}",
                    said("question", &asked.question)?,
                    said("missing", &asked.missing)?
                );
                let summary = format!("Missing context: {subject}");
                let title = format!("Gap: {subject}");
                let done = brain.propose(&title, &summary, &body, None, &by())?;
                filed(wire::written(brain, done), None)
            }),
            server.runs(writes, |brain, asked: IngestSource| {
                said("text", &asked.text)?;
                let (done, hash) = brain.ingest(&Document {
                    title: said("title", &asked.title)?.to_owned(),
                    text: asked.text,
                    name: asked.filename,
                    origin: asked.provenance,
                    subject: asked.subject,
                    by: by(),
                })?;
                filed(wire::written(brain, done), Some(hash))
            }),
        ],
        renamed: RENAMED,
    }
}

/// All that one who may not read hears of an edit that was not made. Were it
/// told which of these was wrong, it could test what the page says.
const NOT_EDITED: &str = "the edit was not made: an old text is not in the page exactly once, or \
                          the page as edited is the same or does not pass the brain check, which \
                          looks at its front matter (kind, summary, facets, aliases, entity) and \
                          at whether each link and relation leads to one page, or the brain \
                          cannot commit it now";

/// The refusals of an edit that come before its old text is looked for, or
/// from a write that a disk or Git broke off, which no caller can bring about.
/// Any other could tell that the text was found.
const NOT_OF_THE_TEXT: [&str; 7] = [
    "bad_request",
    "unknown_page",
    "unreadable_page",
    "no_repository",
    WRITE_STOPPED,
    "commit_unfinished",
    COMMIT_UNCLEAR,
];

/// `error`, which refused to edit the page `name`, without the paths of the
/// pages that name may mean when the caller may not read them: a title is no
/// way to learn a path.
fn unplaced(brain: &Brain, mut error: Error, name: &str) -> Error {
    if mcp::may_read() {
        return error;
    }
    if !NOT_OF_THE_TEXT.contains(&error.code.as_str()) {
        return Error::new(EDIT_UNCLEAR, NOT_EDITED);
    }
    match brain.paths(name).as_deref() {
        Ok([]) if error.code == "unknown_page" => {}
        Ok([path]) => error.message = error.message.replace(path, name),
        // Then it cannot be said what of the message is a path.
        Ok([]) | Err(_) => error.message = "nothing was changed; try again".into(),
        Ok(several) => {
            error.message = format!(
                "\"{name}\" is {} pages; name one by its path",
                several.len()
            );
        }
    }
    error
}

/// Answers a question; one with a key goes on when its caller leaves
/// ([`crate::keyed`]).
fn ask_context(server: &Server) -> Command {
    let (keyed, cancelled) = (server.keyed.clone(), server.keyed.clone());
    server
        .asking(move |asker, brain, asked: AskContext| {
            let keyed = keyed.clone();
            async move {
                let AskContext { question, key } = asked;
                let Some(key) = key else {
                    return asker.answer(brain, &question).await.map(AskAnswer::from);
                };
                let again = format!(
                    "the question still runs; call brain_ask again with the same question and \
                     the key {key}"
                );
                let work = {
                    let question = question.clone();
                    async move { asker.answer(brain, &question).await }
                };
                let key = (by().chat, key);
                let answer = keyed.ask(key, &question, work).await?;
                Ok(answer.map_or_else(
                    || AskAnswer {
                        running: Some(again),
                        ..AskAnswer::default()
                    },
                    AskAnswer::from,
                ))
            }
        })
        .on_cancel(move |asked: AskContext| {
            if let Some(key) = asked.key {
                cancelled.cancel(&(None, key), &asked.question);
            }
        })
}

/// `command`, whose argument `field` is one of what the brain has now. One
/// that has none to choose among takes any.
fn choosing(
    brain: &Arc<Brain>,
    mut command: Command,
    field: &'static str,
    of: fn(Sorts) -> Vec<String>,
) -> Command {
    let (brain, schema) = (brain.clone(), command.schema.clone());
    command.schema = Arc::new(move || {
        let mut schema = schema();
        let among = brain.sorts().map(of).unwrap_or_default();
        if !among.is_empty() {
            schema["properties"][field]["enum"] = among.into();
        }
        schema
    });
    command
}

fn bad(message: String) -> Error {
    Error::new("bad_request", message)
}

fn limit(asked: Option<usize>, usual: usize) -> Result<usize, Error> {
    match asked.unwrap_or(usual) {
        limit @ 1..=MOST_RESULTS => Ok(limit),
        _ => Err(bad(format!("limit is from 1 to {MOST_RESULTS}"))),
    }
}

fn said<'a>(name: &str, text: &'a str) -> Result<&'a str, Error> {
    match text.trim() {
        "" => Err(bad(format!("{name} is empty"))),
        text => Ok(text),
    }
}

fn first_sentence(text: &str) -> &str {
    let line = text.lines().next().unwrap_or(text);
    let end = line.match_indices(['.', '!', '?']).find_map(|(at, mark)| {
        let end = at + mark.len();
        line[end..].starts_with(char::is_whitespace).then_some(end)
    });
    &line[..end.unwrap_or(line.len())]
}

/// The part of `text` from its letter `offset`, `most` letters long, and where
/// the rest starts.
fn window(text: &str, offset: usize, most: usize) -> (String, Option<usize>) {
    let mut letters = text.chars().skip(offset);
    let part: String = letters.by_ref().take(most).collect();
    let next = letters.next().map(|_| offset + most);
    (part, next)
}

/// What a chat gets of `text` from its letter `offset`, as [`window`], but
/// the part ends before a code block that it would cut, and only a block that
/// it starts in, or with, is cut. Says of the part how it stands to one.
fn chat_window(text: &str, offset: usize, most: usize) -> (String, Option<usize>, CutBlock) {
    let from = letter(text, offset);
    let mut cut = CutBlock {
        is_at_start: mcp::open_block(&text[..from]).is_some(),
        is_at_end: false,
    };
    let (mut part, mut next) = window(text, offset, most);
    if next.is_some()
        && let Some(open) = mcp::open_block(&text[..from + part.len()])
    {
        if open.start > from {
            part.truncate(open.start - from);
            next = Some(offset + part.chars().count());
        } else {
            cut.is_at_end = true;
        }
    }
    (part, next, cut)
}

/// Whether a part of a page starts and ends inside a code block.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct CutBlock {
    is_at_start: bool,
    is_at_end: bool,
}

impl CutBlock {
    fn told(self) -> Option<String> {
        let place = match (self.is_at_start, self.is_at_end) {
            (false, false) => return None,
            (true, false) => "starts",
            (false, true) => "ends",
            (true, true) => "starts and ends",
        };
        Some(format!("this part {place} inside a code block"))
    }
}

/// Where the letter `offset` of `text` starts, in bytes.
fn letter(text: &str, offset: usize) -> usize {
    (text.char_indices().nth(offset)).map_or(text.len(), |(at, _)| at)
}

/// How many letters `text` starts with that take at most `bytes` in JSON.
fn letters_in(text: &str, bytes: usize) -> usize {
    let mut taken = 0;
    let fit = text.chars().take_while(|letter| {
        taken += match letter {
            '"' | '\\' | '\n' | '\r' | '\t' => 2,
            letter if letter.is_control() => 6,
            letter => letter.len_utf8(),
        };
        taken <= bytes
    });
    fit.count()
}

/// Its first `most`, and whether there were more.
fn first<T>(mut items: Vec<T>, most: usize) -> (Vec<T>, bool) {
    let is_cut = items.len() > most;
    items.truncate(most);
    (items, is_cut)
}

fn card(page: &Page) -> Card {
    Card {
        slug: page.slug.clone(),
        title: page.title.clone(),
        kind: page.kind.clone(),
        collection: page.collection.clone(),
        summary: page.summary.clone(),
        path: page.path.clone(),
        expires: page.expires.clone(),
    }
}

/// What a page says of itself in a line.
fn summary(page: &Page) -> String {
    match page.summary.as_str() {
        "" => page.title.clone(),
        summary => summary.to_owned(),
    }
}

fn related(page: &Page, relation: Option<&str>) -> Related {
    Related {
        slug: page.slug.clone(),
        summary: summary(page),
        kind: page.kind.clone(),
        relation: relation.map(str::to_owned),
    }
}

/// Where a search goes on: after how many results, of which search, and
/// which pages those were.
struct Cursor {
    start: usize,
    search: u64,
    before: u64,
}

impl Cursor {
    /// `found` is what the search finds now, from its first result on.
    fn new(start: usize, search: u64, found: &[ahjo_brain_engine::Found]) -> Self {
        let before = &found[..start.min(found.len())];
        let mut before: Vec<&str> = before.iter().map(|one| &*one.page.slug).collect();
        // Another order among them moves nothing after them.
        before.sort_unstable();
        Cursor {
            start,
            search,
            before: hashed(&before),
        }
    }

    fn read(told: &str) -> Option<Self> {
        let mut parts = told.split('.');
        let start = parts.next()?.parse().ok()?;
        let mut hash = || u64::from_str_radix(parts.next()?, 16).ok();
        let (search, before) = (hash()?, hash()?);
        (parts.next().is_none() && start <= MOST_FOUND).then_some(Cursor {
            start,
            search,
            before,
        })
    }
}

impl std::fmt::Display for Cursor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{:x}.{:x}", self.start, self.search, self.before)
    }
}

fn hashed(value: &impl std::hash::Hash) -> u64 {
    use std::hash::{DefaultHasher, Hasher};
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn search(brain: &Brain, asked: Search) -> Result<SearchResults, Error> {
    let is_summary = mcp::summary(asked.full);
    let limit = limit(asked.limit, if is_summary { CHAT_RESULTS } else { RESULTS })?;
    // What agents were told to say for every collection.
    let collection = asked.collection.filter(|name| name != "all");
    let search = hashed(&(&asked.query, &asked.kind, &asked.facet, &collection));
    let cursor = match &asked.cursor {
        None => None,
        Some(told) => {
            let cursor = Cursor::read(told).ok_or_else(|| {
                bad(format!(
                    "{told:?} is not a cursor a search gave: search again without a cursor"
                ))
            })?;
            if cursor.search != search {
                return Err(bad(
                    "this cursor is of another search: give it with the query, kind, facet and \
                     collection that search had, or search again without a cursor"
                        .into(),
                ));
            }
            Some(cursor)
        }
    };
    let start = cursor.as_ref().map_or(0, |cursor| cursor.start);
    let Results {
        found,
        renamed,
        unmended,
        partial,
        not_by_meaning,
    } = brain.search(&Asked {
        words: asked.query,
        kind: asked.kind,
        facet: asked.facet,
        collection,
        is_archive: false,
        limit: Some(start + limit + 1),
    })?;
    let has_match = found.iter().any(|found| !found.is_weak);
    let has_changed =
        (cursor.as_ref()).is_some_and(|c| c.before != Cursor::new(start, search, &found).before);
    let next = Cursor::new(start + limit, search, &found);
    let (found, truncated) = first(found.into_iter().skip(start).collect(), limit);
    let changed_on = changed_on(brain, &found);
    let mut told: Vec<String> = (renamed.iter())
        .map(|(word, term)| format!("{word} is called {term} now, which was searched too."))
        .collect();
    if has_changed {
        told.push(
            "What this search finds has changed since the answer before, so a result may be \
             missing here or come twice. Search without cursor for all of it as it is now."
                .into(),
        );
    }
    if !unmended.is_empty() {
        told.push(format!(
            "The spelling of {} could not be checked yet. Search again in a moment.",
            unmended.join(", ")
        ));
    }
    if let Some(partial) = partial {
        told.push(format!(
            "The index holds {} of {} pages so far, so more may be found later.",
            partial.done, partial.of
        ));
    }
    told.extend(not_by_meaning.map(|why| match why {
        // Its words name files of this machine.
        NotReady::Failed(_) if mcp::through_connectors() => {
            "Searching by meaning does not work, so this went by the words alone.".to_owned()
        }
        why => why.told(),
    }));
    if !has_match {
        told.push("Nothing matches closely. Try other words or an alias.".into());
    }
    let left_out = [
        (is_summary && truncated).then_some("more results: next_cursor as cursor, or limit"),
        (is_summary && !found.is_empty()).then_some(
            "paths, when a page expires, term coverage and the ends of long summaries and \
                 snippets: full",
        ),
    ];
    let result = |(found, changed_on): (ahjo_brain_engine::Found, _)| match is_summary {
        true => Found::Line(FoundLine {
            id: found.page.slug.clone(),
            title: found.page.title.clone(),
            kind: found.page.kind.clone(),
            collection: found.page.collection.clone(),
            summary: mcp::cut(&found.page.summary, CHAT_LINE),
            superseded_by: found.superseded_by,
            weak: found.is_weak,
            section: found.section,
            snippet: mcp::cut(&found.excerpt, CHAT_LINE),
            changed_on,
        }),
        false => Found::Full(SearchResult {
            id: found.page.slug.clone(),
            card: card(&found.page),
            superseded_by: found.superseded_by,
            weak: found.is_weak,
            term_coverage: found.coverage,
            section: found.section,
            snippet: found.excerpt,
            changed_on,
        }),
    };
    Ok(SearchResults {
        results: (found.into_iter().zip(changed_on)).map(result).collect(),
        truncated,
        next_cursor: truncated.then(|| next.to_string()),
        has_match,
        message: (!told.is_empty()).then(|| told.join(" ")),
        shortened: mcp::shortened(left_out.into_iter().flatten().map(str::to_owned)),
    })
}

fn show(brain: &Brain, asked: Show) -> Result<PageRead, Error> {
    if asked.offset.is_some() && asked.section.is_some() {
        return Err(bad("pass offset or section, not both".into()));
    }
    let is_summary = mcp::summary(asked.full);
    let is_chats = is_summary || mcp::summary(None);
    let most = match asked.limit {
        None if is_summary => CHAT_LETTERS,
        None => LETTERS,
        Some(most @ 1..=MOST_LETTERS) => most,
        Some(_) => return Err(bad(format!("limit is from 1 to {MOST_LETTERS}"))),
    };
    let read = |now: Option<PageNow>, revision, version, text: &str| -> Result<PageRead, Error> {
        let letters = |text: &str| text.chars().count();
        let length = letters(text);
        let part = (asked.section.as_deref())
            .map(|name| one_section(text, name, |before| format!("offset {}", letters(before))))
            .transpose()?;
        // A section is read as if the page ended with it.
        let (offset, within) = match &part {
            Some(part) => (
                letters(&text[..part.at]),
                &text[..part.at + part.text.len()],
            ),
            None => (asked.offset.unwrap_or(0), text),
        };
        if part.is_none() && offset > 0 && offset >= length {
            return Err(bad(format!(
                "there is nothing more: the page has {length} characters, and offset {offset} is \
                 at or past its end"
            )));
        }
        let mut read = PageRead {
            now,
            revision,
            version,
            section: part.as_ref().map(|part| PagePart {
                name: part.name.to_owned(),
                offset,
                characters: letters(part.text),
                of: length,
            }),
            part_of: None,
            content: String::new(),
            truncated: false,
            next_offset: None,
            shortened: None,
        };
        let mut less_said = Vec::new();
        if let Some(now) = &mut read.now {
            if is_summary {
                shorten(now, offset, &mut less_said);
            }
            // The rest of the page names them.
            if part.is_some() {
                now.related_truncated |= !now.related.is_empty();
                now.related.clear();
            }
        }
        let mut most = most;
        if is_summary && asked.limit.is_none() {
            let bytes = CHAT_BYTES.saturating_sub(mcp::size(&read));
            let fits = letters_in(&within[letter(within, offset)..], bytes);
            most = most.min(fits.max(LEAST_LETTERS));
        }
        let cut;
        (read.content, read.next_offset, cut) = match is_chats {
            true => chat_window(within, offset, most),
            false => {
                let (part, next) = window(within, offset, most);
                (part, next, CutBlock::default())
            }
        };
        read.truncated = read.next_offset.is_some();
        let mut left_out = Vec::new();
        if part.is_some() || (is_chats && (read.truncated || offset > 0)) {
            read.version = None;
            read.part_of = Some(part_of(text));
        }
        if is_chats && read.part_of.is_some() {
            left_out.push(rest(&read, offset, letters(within), length));
            left_out.extend(cut.told());
        }
        left_out.extend(less_said);
        read.shortened = mcp::shortened(left_out);
        Ok(read)
    };
    if let Some(revision) = asked.revision {
        let (_, text) = brain.version(&asked.slug, &revision)?;
        let now = match brain.show(&asked.slug) {
            Ok(shown) => Some(page_now(&shown)),
            Err(error) if error.code == "unknown_page" => None,
            Err(error) => return Err(error),
        };
        return read(now, Some(revision), None, &text);
    }
    let shown = brain.show(&asked.slug)?;
    let now = Some(page_now(&shown));
    read(now, None, Some(shown.version), &shown.text)
}

/// What the `part_of` of a part starts with, as no version does.
const PART: &str = "part-";

/// Names the page that a part is of. It is no version, and does not give the
/// version away: with that, a chat could write the part back over the page.
fn part_of(text: &str) -> String {
    let version = ahjo_brain_engine::version(format!("a part of\n{text}").as_bytes());
    format!("{PART}{version}")
}

fn is_part(base: &str) -> bool {
    base.trim().starts_with(PART)
}

/// Which part of a page of `length` letters `read` is, whose text it had to
/// `end`, and what gives the rest.
fn rest(read: &PageRead, offset: usize, end: usize, length: usize) -> String {
    let end = read.next_offset.unwrap_or(end);
    let part = match read.section {
        Some(_) => "section",
        None => "offset",
    };
    let next = match read.next_offset {
        Some(_) => "next_offset as offset, or ",
        None => "",
    };
    // A revision stays as it was, and is no base to write on.
    let (version, changed) = match read.revision {
        Some(_) => ("", ""),
        None => (
            ", which also gives the version",
            "; if part_of differs on the next part, the page has changed",
        ),
    };
    let whole = if length <= LETTERS {
        format!("{next}full without {part}{version}")
    } else if length <= MOST_LETTERS {
        format!("{next}limit {length} without {part}{version}")
    } else if next.is_empty() {
        "the parts before".to_owned()
    } else {
        "next_offset as offset; it is too long to give whole".to_owned()
    };
    format!("characters {offset} to {end} of {length}: {whole}{changed}")
}

/// Leaves of `now` what a chat gets. A later part has only what says which
/// page it is: the first gave the rest.
fn shorten(now: &mut PageNow, offset: usize, left_out: &mut Vec<String>) {
    if offset > 0 {
        now.facets.clear();
        now.entity.clear();
        now.also.clear();
        now.related_truncated |= !now.related.is_empty();
        now.related.clear();
        left_out.push("facets and related pages: the part without offset".to_owned());
        return;
    }
    let all = now.related.len();
    now.related.truncate(CHAT_RELATED);
    if all > CHAT_RELATED {
        now.related_truncated = true;
        left_out.push(format!(
            "{} of {all} related pages: full",
            all - CHAT_RELATED
        ));
    }
    let mut is_cut = false;
    for page in &mut now.related {
        let line = mcp::cut(&page.summary, CHAT_LINE);
        is_cut |= line != page.summary;
        page.summary = line;
    }
    if is_cut {
        left_out.push("the ends of related summaries: full".to_owned());
    }
}

fn page_now(shown: &Shown) -> PageNow {
    let page = &shown.page;
    let typed = (shown.relations.iter())
        .filter_map(|(relation, link)| Some((link.page.as_deref()?, *relation)));
    let links = (shown.links.iter()).filter_map(|link| Some((link.page.as_deref()?, "links_to")));
    let back = (shown.linked_from.iter()).map(|page| (&**page, "linked_from"));
    let all = (typed.chain(links).chain(back))
        .map(|(page, relation)| related(page, Some(relation)))
        .collect();
    let (related, related_truncated) = first(all, MOST_RESULTS);
    let superseded_by: Vec<String> = (shown.superseded_by.iter())
        .map(|page| page.slug.clone())
        .collect();
    let mut notice = Vec::new();
    if !superseded_by.is_empty() {
        let by: Vec<String> = superseded_by
            .iter()
            .map(|slug| format!("[[{slug}]]"))
            .collect();
        notice.push(format!("superseded by {}", by.join(", ")));
    }
    if page.is_archived {
        notice.push("in the archive: it no longer holds".into());
    }
    PageNow {
        card: card(page),
        facets: page.facets.clone(),
        entity: page.entity.clone(),
        superseded_by,
        notice: (!notice.is_empty()).then(|| notice.join("; ")),
        also: shown.others.iter().skip(1).cloned().collect(),
        related,
        related_truncated,
    }
}

fn entity(brain: &Brain, asked: Entity) -> Result<EntityAnswer, Error> {
    let limit = limit(asked.limit, MOST_RESULTS)?;
    let entry = |page: &Page, names| EntityCard {
        card: card(page),
        entity: page.entity.clone(),
        names,
    };
    let kind = asked.entity.as_deref();
    let Some(name) = asked.name else {
        let all = brain.entities(kind)?;
        let (entities, truncated) = first(all, limit);
        return Ok(EntityAnswer {
            ambiguous: false,
            entities: (entities.iter())
                .map(|page| entry(page, Vec::new()))
                .collect(),
            linked_from: Vec::new(),
            truncated,
            message: None,
        });
    };
    let mut found = brain.entity(&name, kind)?;
    if found.is_empty() {
        let of = kind.map_or_else(String::new, |kind| format!(" of type {kind}"));
        let message =
            format!("no Entity named \"{name}\"{of}; search finds pages that declare none");
        return Err(Error::new("unknown_page", message));
    }
    let ambiguous = found.len() > 1;
    let linked = match ambiguous {
        true => Vec::new(),
        false => std::mem::take(&mut found[0].linked_from),
    };
    let (linked, truncated) = first(linked, limit);
    Ok(EntityAnswer {
        ambiguous,
        entities: (found.into_iter())
            .map(|found| entry(&found.page, found.names))
            .collect(),
        linked_from: linked.iter().map(|page| related(page, None)).collect(),
        truncated,
        message: ambiguous.then(|| {
            "Several Entities have this name; ask again by slug or with a type.".to_owned()
        }),
    })
}

fn read_source(brain: &Brain, asked: ReadSource) -> Result<SourceText, Error> {
    let most = asked.limit.unwrap_or(LETTERS);
    if !(1..=MOST_LETTERS).contains(&most) {
        return Err(bad(format!("limit is from 1 to {MOST_LETTERS}")));
    }
    let source = brain.source(&asked.slug)?;
    let mut answer = SourceText {
        slug: source.page.slug.clone(),
        title: source.page.title.clone(),
        ..SourceText::default()
    };
    let Some(stored) = source.stored else {
        answer.status = "external".into();
        answer.reference = source.origin;
        return Ok(answer);
    };
    answer.sha256 = stored.sha256;
    answer.media = stored.kind;
    match stored.text {
        Ok(text) => {
            let offset = asked.offset.unwrap_or(0);
            let (content, next_offset) = window(&text, offset, most);
            answer.status = "ok".into();
            answer.characters = Some(text.chars().count());
            answer.offset = offset;
            answer.content = content;
            answer.truncated = next_offset.is_some();
            answer.next_offset = next_offset;
        }
        Err(unread) => {
            let (status, reason) = match unread {
                Unread::Missing => ("missing", "the stored file is not there"),
                Unread::Corrupt => ("corrupt", "the stored file is not the one that was stored"),
                Unread::Binary => ("binary", "the source is not a supported text format"),
                Unread::Secret => (
                    "secret",
                    "refused: the source seems to hold a password or a key",
                ),
                Unread::TooLarge => ("too_large", "the source exceeds the 5 MiB read limit"),
            };
            answer.status = status.into();
            answer.reason = Some(reason.into());
        }
    }
    Ok(answer)
}

fn map(brain: &Brain, asked: Map) -> Result<MapAnswer, Error> {
    let (facets, pages) = brain.topics(asked.facet.as_deref())?;
    let (pages, truncated) = first(pages, TOPICS);
    Ok(MapAnswer {
        facet: asked.facet,
        facets,
        topics: (pages.iter())
            .map(|page| Topic {
                slug: page.slug.clone(),
                summary: summary(page),
                facets: page.facets.clone(),
            })
            .collect(),
        truncated,
    })
}

/// Of what a check `found`, what the caller that wrote `path` hears: a chat
/// outside this machine nothing of what others wrote, nor what Git said.
fn heard(found: Vec<Finding>, path: &str) -> Vec<Finding> {
    match mcp::through_connectors() {
        true => about(found, path),
        false => found,
    }
}

fn about(mut found: Vec<Finding>, path: &str) -> Vec<Finding> {
    found.retain(|finding| finding.paths.iter().any(|it| it == path));
    found
}

/// What a write's answer says to whoever wrote: a problem is its refusal. One
/// who may not read hears the page called what they `named` it.
fn receipt(
    done: PageWritten,
    named: Option<&str>,
    sha256: Option<String>,
    told: impl FnOnce(&str, Option<&str>) -> String,
) -> Result<Receipt, Error> {
    let path = match named.filter(|_| !mcp::may_read()) {
        Some(name) => name.to_owned(),
        None => done.path.clone(),
    };
    let lines = |found: Vec<Finding>| -> Vec<String> {
        (found.into_iter())
            .map(|finding| finding.text.replace(&done.path, &path))
            .collect()
    };
    if !done.problems.is_empty() {
        let mut problems = lines(heard(done.problems, &done.path)).join("\n");
        if problems.is_empty() {
            problems = "it found what only the brain's user can see and mend".into();
        }
        let message = format!("brain check refuses this change; nothing was changed:\n{problems}");
        return Err(Error::new(CHECK_REFUSED, message));
    }
    let is_told = done.commit.is_some() || mcp::may_read();
    let mut receipt = match is_told {
        true => told(&path, done.commit.as_deref()),
        // The page may be one that others wrote, met by its title or its text.
        false => "No change: the brain has it already.".into(),
    };
    let found = heard(done.warnings, &done.path);
    // A fault of the brain's own file is not for whoever writes a page to fix.
    let (rules, pages): (Vec<_>, Vec<_>) = (found.into_iter())
        .partition(|finding| finding.paths.iter().any(|path| path == POLICY_FILE));
    let mut warnings = lines(pages);
    if !warnings.is_empty() {
        receipt.push_str(&format!(
            " The brain check warns, fix it now: {}",
            warnings.join("; ")
        ));
    }
    warnings.extend(lines(rules));
    // Why a push failed is the user's own, in Git's words.
    if !mcp::through_connectors() {
        warnings.extend(done.unpushed.map(|unpushed| unpushed.text));
    }
    Ok(Receipt {
        path: if is_told { path } else { String::new() },
        committed: done.commit.is_some(),
        revision: done.commit,
        version: done.version.filter(|_| is_told),
        sha256,
        warnings,
        receipt,
    })
}

fn written(done: PageWritten, named: &str, did: &str) -> Result<Receipt, Error> {
    receipt(done, Some(named), None, |path, commit| match commit {
        None => format!("No change: {path} already reads that way."),
        Some(commit) => format!(
            "{did} {path} as {}; page_history lists it and write_page can restore any earlier \
             version.",
            &commit[..commit.len().min(10)]
        ),
    })
}

fn filed(done: PageWritten, sha256: Option<String>) -> Result<Receipt, Error> {
    receipt(done, None, sha256, |path, commit| match commit {
        None => format!("No change: the brain has it already, at {path}."),
        Some(_) => format!("Filed at {path}; whoever tends the brain puts it in its place."),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_hears_what_a_check_says_of_its_page() {
        let finding = |paths: &[&str], text: &str| Finding {
            paths: paths.iter().map(ToString::to_string).collect(),
            text: text.into(),
        };
        let found = vec![
            finding(&["a.md"], "mine"),
            finding(&["b.md"], "theirs"),
            finding(&[], "nobody's"),
            finding(&["b.md", "a.md"], "of both"),
        ];
        let heard: Vec<String> = about(found, "a.md").into_iter().map(|it| it.text).collect();
        assert_eq!(heard, ["mine", "of both"]);
    }

    #[test]
    fn a_text_is_read_in_parts_that_meet() {
        let text = "höyläys";
        assert_eq!(window(text, 0, 7), (text.into(), None));
        assert_eq!(window(text, 0, 3), ("höy".into(), Some(3)));
        assert_eq!(window(text, 3, 9), ("läys".into(), None));
        assert_eq!(window(text, 9, 9), (String::new(), None));
    }

    #[test]
    fn a_chats_parts_keep_code_blocks_whole_and_join_up() {
        let text = "Näin:\n\n```sh\nls -l\n```\n\nand\n\n~~~\na long block of code\n~~~\nEnd.";
        let cut = |is_at_start, is_at_end| CutBlock {
            is_at_start,
            is_at_end,
        };
        // It ends before the block, though more would fit.
        let (part, next, how) = chat_window(text, 0, 15);
        assert_eq!((part.as_str(), next), ("Näin:\n\n", Some(7)));
        assert_eq!(how, cut(false, false));
        // One longer than a part is cut, and each part says so.
        let long = text.find("~~~").map(|at| text[..at].chars().count());
        let (part, next, how) = chat_window(text, long.unwrap(), 10);
        assert_eq!((part.as_str(), how), ("~~~\na long", cut(false, true)));
        let (part, _, how) = chat_window(text, next.unwrap(), 5);
        assert_eq!((part.as_str(), how), (" bloc", cut(true, true)));
        for most in 1..80 {
            let (mut whole, mut at) = (String::new(), Some(0));
            while let Some(offset) = at {
                let (part, next, how) = chat_window(text, offset, most);
                let is_open = mcp::open_block(&format!("{whole}{part}")).is_some();
                assert_eq!(is_open, how.is_at_end, "{most}: {part}");
                whole.push_str(&part);
                at = next;
            }
            assert_eq!(whole, text, "{most}");
        }
    }

    #[test]
    fn letters_are_counted_by_what_json_makes_of_them() {
        let text = "a\"\n\\ä–\u{1}\u{8}b";
        for bytes in 0..40 {
            let fit = letters_in(text, bytes);
            let part: String = text.chars().take(fit).collect();
            assert!(mcp::size(&part) - 2 <= bytes, "{bytes}: {part:?}");
        }
        assert_eq!(letters_in(text, 40), text.chars().count());
    }

    #[test]
    fn a_note_is_called_by_its_first_sentence() {
        for (text, title) in [
            (
                "Oak is 3.5 times dearer. So use pine.",
                "Oak is 3.5 times dearer.",
            ),
            ("Höylää! Aina.", "Höylää!"),
            ("No mark\nand more.", "No mark"),
        ] {
            assert_eq!(first_sentence(text), title);
        }
    }
}
