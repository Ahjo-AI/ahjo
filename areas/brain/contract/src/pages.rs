//! Ahjo Brain's own commands: what its server does with the pages. The
//! server may be on another machine, so an answer holds all a reader shows.

use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Where an Ahjo Brain's server listens unless its file says otherwise.
pub const PORT: u16 = 7330;

/// No page goes by that name.
pub const UNKNOWN_PAGE: &str = "unknown_page";
/// The page is there and its file does not read.
pub const UNREADABLE_PAGE: &str = "unreadable_page";

/// No coding agent is set up to answer with.
pub const NO_AGENT: &str = "no_agent";
/// The coding agent gave no answer that can be used.
pub const AGENT_FAILED: &str = "agent_failed";

/// A named file is staged in Git in another version than it is.
pub const STAGED_OTHERWISE: &str = "staged_otherwise";
/// Another program, or a merge under way, kept the repository too long.
pub const GIT_BUSY: &str = "git_busy";
/// An earlier commit was interrupted, and only a person can settle it.
pub const COMMIT_UNCLEAR: &str = "commit_unclear";

/// A page was not written: the version named is no longer what it is.
pub const PAGE_CHANGED: &str = "page_changed";
/// The page is there, and the writer did not say which version they read.
pub const BASE_REQUIRED: &str = "base_required";
/// There is a page where a new one was to be.
pub const PAGE_EXISTS: &str = "page_exists";
/// Somebody's uncommitted change is in the way.
pub const PAGE_EDITED: &str = "page_edited";
/// Not exactly one section of the page has that name.
pub const SECTION_UNCLEAR: &str = "section_unclear";
/// A text to replace is not in the page exactly once.
pub const EDIT_UNCLEAR: &str = "edit_unclear";
/// An interrupted write has files that nobody has settled.
pub const WRITE_STOPPED: &str = "write_stopped";
/// No write that was stopped has that id.
pub const UNKNOWN_WRITE: &str = "unknown_write";
/// No edit that is kept has that id.
pub const UNKNOWN_EDIT: &str = "unknown_edit";
/// No page has a sign with that id now.
pub const UNKNOWN_SIGN: &str = "unknown_sign";
/// The file with the signs that somebody has judged does not read, and is
/// left as it is.
pub const JUDGED_UNREADABLE: &str = "judged_unreadable";
/// The page has no version of that commit.
pub const UNKNOWN_VERSION: &str = "unknown_version";

/// Show a page: its text, and what it names and what names it.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct PageShow {
    /// Its slug, its path in the brain, its title or an alias.
    pub page: String,
    /// Only the section of this name, as a search gives it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
}

/// Find pages by word, the best first. A misspelt word finds the nearest ones.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct PageSearch {
    /// What to find. Each word counts, in any order.
    pub words: String,
    /// Only pages of this kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Only the pages of this facet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facet: Option<String>,
    /// Only pages in this folder at the top of the brain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection: Option<String>,
    /// Search the pages that no longer hold, and no others.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub expired: bool,
    /// How many pages at most: 12 when omitted, and no more than 100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 100))]
    pub limit: Option<usize>,
}

/// Answer a question from the pages, each claim with the words it rests on,
/// or say that the brain does not hold it. The user's own coding agent on the
/// server's machine reads the pages, and the server checks every quote.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct QuestionAsk {
    pub question: String,
}

/// List the typed relationships around a page.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct RelationList {
    /// Its slug, its path in the brain, its title or an alias.
    pub page: String,
    /// Only those it holds, or only those that name it. Omit it for both.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<Direction>,
    /// How many steps from the page: 1, the default, or 2.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 2))]
    pub hops: Option<u8>,
}

/// List the pages that declare an Entity.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct EntityList {
    /// Only Entities of this type, such as person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity: Option<String>,
}

/// Show the Entities of one name, with the pages that link to each.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct EntityShow {
    /// Its page's slug or title, or an alias.
    pub name: String,
    /// Only Entities of this type, such as person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity: Option<String>,
}

/// Show the map: the brain's pages by facet, with their summaries.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct MapShow {
    /// Only the pages of this facet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facet: Option<String>,
}

/// Check the brain's pages: links, front matter, dates and its own rules.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct PageCheck {
    /// Only what involves the pages at these paths in the brain, deleted
    /// ones included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paths: Option<Vec<String>>,
}

/// Commit changed files of the brain to Git, once the check finds no problem
/// in them. Other files, and what is staged of them, stay as they are.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct PageCommit {
    /// What the change is.
    pub message: String,
    /// The changed files' paths in the brain, deleted ones included. Name only
    /// your own: others may be at work on the rest.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    /// Commit all that changed in the brain, in place of paths.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub all: bool,
    /// Do not push it for its own sake: it goes with the next commit that is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub local: bool,
}

/// Write a whole page and commit it, if the check finds no problem in it.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct PageWrite {
    /// Its path in the brain.
    pub path: String,
    /// All of its file.
    pub text: String,
    /// What the change is.
    pub message: String,
    /// The version the text was made from, as showing the page gives it. Say
    /// this, new or replace, or new and replace together.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// It is a new page.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub new: bool,
    /// Write over whatever the page is now; with new, also where there is
    /// none.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replace: bool,
    /// Do not push it for its own sake: it goes with the next commit that is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub local: bool,
}

/// Replace parts of a page and commit it, if the check finds no problem in it.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct PageEdit {
    /// Its slug, its path in the brain, its title or an alias.
    pub page: String,
    /// What to replace, in order: from 1 to 20.
    pub edits: Vec<TextEdit>,
    /// What the change is.
    pub message: String,
    /// Do not push it for its own sake: it goes with the next commit that is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub local: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextEdit {
    /// The text as it is, which must be in the page exactly once.
    pub old_text: String,
    pub new_text: String,
}

/// Delete a page and commit that. A page that others link to is refused.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct PageDelete {
    /// Its slug, its path in the brain, its title or an alias.
    pub page: String,
    /// What the change is.
    pub message: String,
    /// The version that was read, as showing the page gives it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// Do not push it for its own sake: it goes with the next commit that is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub local: bool,
}

/// Move or rename a page, with every link to it, in one commit.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct PageMove {
    /// Its slug, its path in the brain, its title or an alias.
    pub page: String,
    /// The path it is to have.
    pub to: String,
    /// What the change is.
    pub message: String,
    /// The version that was read, as showing the page gives it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// Do not push it for its own sake: it goes with the next commit that is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub local: bool,
}

/// Make a page to fill in. Commit it once it is written.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct PageNew {
    pub kind: String,
    /// What it is about: the folder it goes in.
    pub subject: String,
    pub title: String,
    /// What else it says of itself.
    #[serde(default)]
    #[schemars(extend("additionalProperties" = false))]
    pub about: NewFields,
}

/// Store a file once and make the page that says what it is. Commit the page
/// once it is written.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct SourceAdd {
    /// What it is about: the folder its page goes in.
    pub subject: String,
    /// A web address, or the whole path of a file or a folder on the machine
    /// the brain is on.
    pub target: String,
    /// Its page's title: the file's name when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Name the file where it is, and do not copy it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub external: bool,
    /// What else its page says of itself.
    #[serde(default)]
    #[schemars(extend("additionalProperties" = false))]
    pub about: NewFields,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct NewFields {
    /// One line on what it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub facets: Vec<String>,
    /// Other names it goes by.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// The last day it holds, such as 2031-02-03, or for how many days, such as 90d.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<String>,
}

/// List the versions of a page in Git, the newest first, also from before it
/// was moved.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct PageHistory {
    /// Its slug, its path in the brain, its title or an alias; its path when
    /// it is deleted.
    pub page: String,
    /// How many at most: 20 when omitted, and no more than 1000.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 1000))]
    pub limit: Option<usize>,
}

/// List the days on which pages were worked on, the oldest first, as Git
/// remembers them.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct DayList {
    /// Only these days, each of them, also those with nothing. A server
    /// from before spans refuses it, having done nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<DaySpan>,
}

/// Days of the user's, both ends included.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DaySpan {
    /// Such as 2031-02-03; the day of the first commit when not said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// Today when not said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// The time zone whose days they are, such as Europe/Helsinki.
    pub zone: String,
}

/// Show what came of the pages between the start of one day and the end of
/// another: those made, changed, moved and deleted, with who did it.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct SpanShow {
    pub span: DaySpan,
    /// Only this page, with its text at the two ends: its slug, its path in
    /// the brain, its title or an alias; its path when it is deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
}

/// Write what the changes between the start of one day and the end of another
/// add up to: what they made untrue, and what is new. The user's own coding
/// agent on the server's machine reads the words that changed, and the server
/// checks every quote. Nothing is written into the brain. A caller that leaves
/// ends the agent, unless it gave a key.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct SpanSumUp {
    pub span: DaySpan,
    /// Any unique string, so that a slow answer is not lost: the call then
    /// answers within 25 s, with `running` when it is still being written.
    /// The same call again waits for that answer, which is kept for an hour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

/// The last commits that touched the brain, the newest first.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct ChangeList {
    /// How many, 30 when not said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 200))]
    pub limit: Option<usize>,
}

/// List the pages that were in the inbox and were given their place, the
/// last one first.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct FiledList {}

/// Show a page as one commit made it.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct PageVersionShow {
    /// Its slug, its path in the brain, its title or an alias; its path when
    /// it is deleted.
    pub page: String,
    /// The commit's hash, or the start of it.
    pub commit: String,
}

/// List the files that writes replaced and that are kept: edits somebody
/// saved too late for them, and writes that wait to be settled.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct KeptList {}

/// Remove kept files for good: those that are as they were committed, or one
/// edit.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct KeptClear {
    /// The id of the edit to remove, and nothing else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit: Option<String>,
}

/// What changed in the pages since an app last read them, for an app that
/// keeps them and asks on until there is no more.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct PageSync {
    /// `mark` of the answer before; nothing the first time.
    #[serde(default)]
    #[schemars(extend("additionalProperties" = false))]
    pub after: PageMark,
}

/// How far an app has read.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct PageMark {
    /// Which index of the brain it read.
    pub index: String,
    pub change: i64,
}

/// What needs a person: commits that are not pushed, writes that wait to be
/// settled and edits that are kept.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct StatusShow {}

/// Bring the commits that the remote has and this brain lacks, as a merge,
/// and push the brain's own.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct PagePull {}

/// Settle a write that was interrupted and then met somebody's edit.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
pub struct WriteSettle {
    /// Its id, as listing what is kept gives it.
    pub id: String,
    pub how: Settling,
    /// Do not push it for its own sake: it goes with the next commit that is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub local: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Settling {
    /// Write what was to be written, and commit it.
    Finish,
    /// Have the files as the last commit has them.
    Undo,
    /// Leave the files as they are.
    Keep,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Out,
    In,
}

/// What the brain says to a question. With no claims, it does not hold the
/// answer.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct QuestionAnswered {
    pub claims: Vec<Claim>,
    /// What was asked and the brain does not hold, as the agent put it.
    /// Nothing checks it.
    pub missing: String,
    /// What the agent claimed and no page bears out, left out of the claims.
    pub unsupported: Vec<UnsupportedClaim>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct Claim {
    pub text: String,
    /// At least one.
    pub sources: Vec<Citation>,
}

/// Words that a page has, as the server found them there.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct Citation {
    pub page: PageLine,
    pub quote: String,
    /// The day they were said or written, such as 2031-02-03, where the page
    /// or its history records it. None when it is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said_on: Option<String>,
    /// The day since which the page has had them, as Git remembers it. They
    /// may be older, so it is not when they were said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_page_since: Option<String>,
    #[serde(default)]
    pub whose: Whose,
    /// The agent or the chat whose words they are, where that is recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Whose words are quoted, as the brain records it. A program on this machine
/// can forge a desk record; this is no proof.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Whose {
    User,
    /// An agent's or a chat's.
    Agent,
    /// It is not known, or this release does not know the answer.
    #[default]
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct UnsupportedClaim {
    pub text: String,
    /// Why each source it named is none.
    pub why: Vec<String>,
}

/// A page as a list names it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct PageLine {
    pub slug: String,
    /// From the top of the brain.
    pub path: String,
    /// The folder at the top it is in; empty for a page in none.
    pub collection: String,
    pub kind: String,
    pub title: String,
    pub summary: String,
    /// The type of the Entity it declares; empty for most pages.
    pub entity: String,
    /// The last day it holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<String>,
    /// It no longer holds, and is in the archive.
    pub is_expired: bool,
    /// The day it was archived.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expired_on: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct PagesFound {
    /// Whether any of them is more than a weak match.
    pub has_match: bool,
    pub found: Vec<FoundPage>,
    /// Words that were searched as the term they are now, too.
    pub renamed: Vec<RenamedWord>,
    /// Words that no page holds and whose spelling could not be checked yet,
    /// so more may be found in a moment.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unmended: Vec<String>,
    /// The index does not hold every page yet, so more may be found later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partial: Option<PartialIndex>,
    /// Why a question was answered by its words alone, or by the meaning of
    /// only some pages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_by_meaning: Option<NotByMeaning>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct PagesSynced {
    /// These are from the beginning: what the app kept counts no more.
    pub is_whole: bool,
    /// The pages that came or changed, as they are now.
    pub pages: Vec<SyncedPage>,
    /// The paths of those that are gone.
    pub gone: Vec<String>,
    /// The folder of the pages that wait for a place. None when the brain has
    /// none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox: Option<String>,
    /// What to ask from next.
    pub mark: PageMark,
    /// There are more after these.
    pub has_more: bool,
    /// The index does not hold every page yet, so others will come.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partial: Option<PartialIndex>,
}

/// What an app draws a page from.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct SyncedPage {
    pub page: PageLine,
    pub aliases: Vec<String>,
    /// Who or what wrote it, where it says.
    pub origin: String,
    /// The day it says it was last gone over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated: Option<String>,
    /// When its file was last written, in nanoseconds since 1970.
    pub modified: u64,
    pub words: u32,
    /// Whether it is kept as it was received, and not written anew.
    pub is_record: bool,
    /// Whether it waits for somebody to give it a place.
    pub is_inbox: bool,
    /// The paths of the pages it links to, each once.
    pub links: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct FoundPage {
    pub page: PageLine,
    /// The section that matched best, where it did better than the page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    /// Where the words are in its text, each between » and «.
    pub excerpt: String,
    /// It holds words of the search and may not be about it.
    pub is_weak: bool,
    /// The share of the words it holds as written, from 0 to 1.
    pub coverage: f64,
    /// The slugs of pages that say they replace it.
    pub superseded_by: Vec<String>,
    /// The day of the last commit that changed it, such as 2031-02-03. None
    /// where Git has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_on: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct RenamedWord {
    pub word: String,
    /// The term it is now.
    pub term: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct PartialIndex {
    /// How many pages it holds.
    pub done: usize,
    pub of: usize,
    /// It is being made again because it was damaged.
    pub was_damaged: bool,
}

/// Searching by meaning is not ready: it has read `done` of `of` pages, or
/// has failed.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct NotByMeaning {
    pub done: usize,
    pub of: usize,
    /// What is wrong, when something is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fault: Option<String>,
    /// All of it in a sentence.
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct PageShown {
    pub page: PageLine,
    /// Its file, on the machine the brain is on.
    pub file: String,
    /// The whole file as it is, or the section asked for.
    pub text: String,
    /// How many lines its frontmatter is, which the text begins with.
    #[serde(default)]
    pub front_lines: usize,
    /// What names this version of it, to write the page from. Empty from a
    /// server that does not write pages.
    #[serde(default)]
    pub version: String,
    /// Parts of the text that hold until a day.
    pub dated: Vec<DatedPart>,
    /// Where an archived page was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expired_from: Option<String>,
    /// The paths of every page the name means, when that is several. This
    /// is the first.
    pub others: Vec<String>,
    /// Pages that say they replace it.
    pub superseded_by: Vec<PageLine>,
    /// Its typed relationships, then those that name it.
    pub relations: Vec<RelatedPage>,
    /// What its text links to.
    pub links: Vec<LinkedPage>,
    /// Pages whose text links to it, but for those it links to itself.
    pub linked_from: Vec<PageLine>,
    /// What part of the page the text is, where a section was asked for. The
    /// answer then has no version, and not what the page names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<ShownSection>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct ShownSection {
    pub name: String,
    /// The line of the file it begins at, from 0.
    pub line: usize,
    /// How many characters it has, of how many in the whole file.
    pub letters: usize,
    pub of: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct DatedPart {
    /// The marker's line in the text, from 0. The part is what follows it.
    pub line: usize,
    /// The last day it holds.
    pub until: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct RelatedPage {
    /// As it reads from the page shown: part_of, or has_part from the other
    /// side.
    pub relation: String,
    /// The other page as the link names it.
    pub target: String,
    /// None when no page goes by that name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<PageLine>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct LinkedPage {
    /// The page as the link names it.
    pub target: String,
    /// None when no page goes by that name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<PageLine>,
    /// The ways the text writes it, such as `../rig/knots.md`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub written: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct RelationsListed {
    /// The slug of the page asked about.
    pub slug: String,
    pub relations: Vec<Relationship>,
}

/// A typed relationship: the page that holds it, and the one it names.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct Relationship {
    pub from: String,
    #[serde(rename = "type")]
    pub relation: String,
    pub to: String,
    /// The path of the page that holds it.
    pub path: String,
    /// How many steps from the page asked about.
    pub depth: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct EntitiesListed {
    /// By type, then title.
    pub entities: Vec<PageLine>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct EntitiesShown {
    /// None when nothing has the name; several when they share it.
    pub entities: Vec<EntityShown>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct EntityShown {
    pub page: PageLine,
    /// Its page's file, on the machine the brain is on.
    pub file: String,
    /// Its other names, in lowercase.
    pub names: Vec<String>,
    /// Pages that link to it by any of its names.
    pub linked_from: Vec<PageLine>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct MapShown {
    /// The map as Markdown.
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct PagesChecked {
    /// What is wrong, and refuses a page.
    pub problems: Vec<Finding>,
    /// What to look at. It never refuses a page.
    pub warnings: Vec<Finding>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct Finding {
    /// The paths of the pages it is about.
    pub paths: Vec<String>,
    /// All of it in a line.
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct PagesCommitted {
    /// The commit's hash. None when nothing was committed: the files are as
    /// in the last commit, or there are problems.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The paths of the files it changed.
    pub files: Vec<String>,
    /// What is wrong in these files, which refused the commit.
    pub problems: Vec<Finding>,
    /// What to look at. It refused nothing.
    pub warnings: Vec<Finding>,
    /// Commits that could not be pushed, from before this one too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unpushed: Option<Unpushed>,
}

/// What became of a page that was to be written, moved or deleted.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct PageWritten {
    /// Its path now, or the one it had.
    pub path: String,
    /// The version it is now. None when it is deleted, or there are problems.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The commit's hash. None when nothing was committed: the page is like
    /// that already, or there are problems.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The paths of the files it changed.
    pub files: Vec<String>,
    /// The pages whose links to a moved page name it there now.
    pub relinked: Vec<RelinkedPage>,
    /// What is wrong, which refused the change. Nothing was changed then.
    pub problems: Vec<Finding>,
    /// What to look at. It refused nothing.
    pub warnings: Vec<Finding>,
    /// Commits that could not be pushed, from before this one too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unpushed: Option<Unpushed>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct RelinkedPage {
    pub path: String,
    pub links: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct PageMade {
    pub path: String,
    /// Its file, on the machine the brain is on.
    pub file: String,
    /// The source was stored before, and this is the page it has.
    #[serde(default)]
    pub was_there: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct PageVersions {
    pub path: String,
    pub versions: Vec<PageVersion>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct PageVersion {
    /// The hash of the commit that made it.
    pub commit: String,
    pub time: String,
    pub author: String,
    pub message: String,
    /// Where the page was then.
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct DaysListed {
    /// The time zone whose days they are; empty where no span was asked for,
    /// and from a server that knows none: then they are days in UTC.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub zone: String,
    pub days: Vec<DayWorked>,
    /// How many commits changed so many pages at once that they say nothing
    /// of any one of them. They are left out.
    pub reordered: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct DayWorked {
    /// Such as 2031-02-03.
    pub day: String,
    /// The paths the pages have now. Some may be gone since, and of a span
    /// one may be there twice: a page was deleted and another came there.
    pub pages: Vec<String>,
    /// The pages that were deleted that day, by the paths they had last.
    /// Told only of a span.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gone: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct SpanShown {
    /// The span that was shown, its two ends and its time zone.
    pub span: DaySpan,
    /// The pages that the span's days have, by path.
    pub pages: Vec<SpannedPage>,
    /// The commits that touched `pages`, the newest first.
    pub commits: Vec<SpannedCommit>,
    /// How many commits changed so many pages at once that they say nothing
    /// of any one of them. They are left out.
    pub reordered: usize,
}

/// What came of a page in a span.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct SpannedPage {
    /// The path it has now, or had last.
    pub path: String,
    /// Its title as the span ended; of a page deleted by then, the last one
    /// it had before the span, or none.
    pub title: String,
    pub became: Became,
    /// Where it was when the span began, if it was elsewhere then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_from: Option<String>,
    /// Ahjo Desk wrote it: a record of the user's answers.
    pub is_desk: bool,
    /// The hashes of the commits that touched it in the span, the newest
    /// first: as many as it has changes.
    pub commits: Vec<String>,
    /// Its text as the span began; none for a page that was not there. Only
    /// where one page was asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    /// Its text as the span ended; none for a page that was gone. Only where
    /// one page was asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

/// What the changes of a span add up to. With nothing in `changed`, `new` and
/// `unsupported` there is nothing to say, unless it is still `running`. With
/// something in `unsupported` alone, what was written could not be shown to be
/// true, which does not say that there is nothing.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct SpanSummed {
    /// Its two ends and its time zone.
    pub span: DaySpan,
    /// What was true when the span began and is no longer, the most important
    /// first.
    pub changed: Vec<ChangedBelief>,
    /// What is known since and was not before, the most important first.
    pub new: Vec<Statement>,
    /// What the agent stated and the pages do not bear out, left out of both.
    pub unsupported: Vec<UnsupportedClaim>,
    pub read: SpanRead,
    /// There is no answer yet: the same call with the same key waits for it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub running: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct ChangedBelief {
    /// What is no longer true, with words its page had when the span began
    /// and has no more.
    pub was: Statement,
    /// What is true in its place, with words its page had when the span
    /// ended. None when nothing is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now: Option<Statement>,
}

/// What the agent says, and the words of the page it rests on, as the server
/// found them there.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct Statement {
    pub text: String,
    /// The path its page has now, or had last.
    pub path: String,
    /// The page's title in the span.
    pub title: String,
    /// The page can be opened: it is there today.
    pub is_there: bool,
    pub quote: String,
}

/// What of a span the agent was given to read, and what not.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct SpanRead {
    /// How many pages' changed words it was given. With none, no agent was
    /// asked.
    pub pages: usize,
    /// The paths of those among them whose changed words had no room whole.
    pub cut: Vec<String>,
    /// The paths of the pages that there was no room for at all.
    pub left_out: Vec<String>,
    /// How many records of Ahjo Desk changed, which are not read.
    pub desk_records: usize,
    /// How many pages wait in the inbox, which are not read.
    pub inbox: usize,
    /// How many pages were touched, and say what they said.
    pub unchanged: usize,
    /// How many commits changed so many pages at once that they are left out.
    pub reordered: usize,
}

/// What a page is at the end of a span, beside what it was at the start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Became {
    Made,
    Changed,
    /// It has another path, and its text may have changed too.
    Moved,
    /// It may have been made in the span as well.
    Deleted,
    /// Something this release does not know.
    #[default]
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct SpannedCommit {
    pub commit: String,
    /// When, such as 2031-02-03T04:05:06Z.
    pub time: String,
    /// Its day in the span's time zone.
    pub day: String,
    /// Whose Git made it. The user's own also makes the commits of agents
    /// and chats.
    pub author: String,
    /// Who the commit says made the change, which nothing proves: the chat
    /// that signed it, the agent's session, or the co-authors it names. None
    /// when the commit does not say, so whether the user or an agent made the
    /// change is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    pub message: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct ChangesListed {
    pub changes: Vec<CommitListed>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct CommitListed {
    pub commit: String,
    /// When, such as 2031-02-03T04:05:06Z.
    pub time: String,
    pub author: String,
    pub message: String,
    /// The pages it made or changed that are there now, by path.
    pub pages: Vec<PageLine>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct FiledListed {
    pub filed: Vec<FiledPage>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct FiledPage {
    /// Where it was in the inbox.
    pub path: String,
    pub title: String,
    /// Who or what wrote it, where it said.
    pub origin: String,
    /// When it was given its place, such as 2031-02-03T04:05:06Z.
    pub time: String,
    /// The page it became, or those that changed as it was taken out. None
    /// when it was only taken out.
    pub to: Vec<String>,
    /// Whether it became the one page in `to`.
    pub is_moved: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct PageVersionShown {
    pub made: PageVersion,
    /// The whole file as it was.
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct KeptFiles {
    /// Edits saved into a file that a write had replaced. Each is kept until
    /// it is removed by its id.
    pub edits: Vec<KeptEdit>,
    pub stopped: Vec<StoppedWrite>,
    /// How many other files are kept, all as they were committed.
    pub others: usize,
    /// How much they hold together.
    pub others_bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct BrainStatus {
    /// None when every commit is on the remote or on its way, or there is no
    /// remote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unpushed: Option<Unpushed>,
    pub kept: KeptFiles,
    /// A lock that Git left and that stands in the way of pulls: which file,
    /// and what to do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock_fault: Option<String>,
    /// A maintenance lock that Git left and that keeps it from packing the
    /// brain's history: which file, and what to do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maintenance_fault: Option<String>,
    /// Why questions are answered by their words alone, when something is
    /// wrong.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meaning_fault: Option<String>,
    /// What the gardener's last work failed on, until it ends well.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tending_fault: Option<String>,
    /// An original that the user began to take out for good and that is not
    /// gone from everywhere yet: what is left, and what to do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taking_out_fault: Option<String>,
}

/// What the gardener does, and how each of its jobs last ended.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct TendingShow {}

/// Has the gardener work now.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct TendingRun {
    /// The one job to do; else all of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
    /// Say what it would do, and change nothing.
    #[serde(default)]
    pub trial: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct TendingShown {
    /// When it works each day, such as 03:30 by its machine's time. None when
    /// it is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    pub jobs: Vec<TendingJob>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct TendingJob {
    pub name: String,
    /// What it does, in a few words.
    pub does: String,
    /// Why it has nothing to do in this brain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle: Option<String>,
    /// None when it never ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<Tending>,
}

/// One time that a job was done.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct Tending {
    /// Such as 2026-12-19T05:30:00Z.
    pub began: String,
    /// None while it works, and when it was cut off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
    /// Why it did not end well.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fault: Option<String>,
    pub done: Vec<TendedPage>,
    pub left: Vec<LeftPage>,
    /// What its commits found beside these pages.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub told: Vec<String>,
}

/// A page, or parts of one, that the gardener moved or changed.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct TendedPage {
    pub path: String,
    pub to: String,
    /// How many parts of the page were moved. None when it was all of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parts: Option<usize>,
    /// The agent's reason, for a change that it proposed. `to` is `path` when
    /// the page did not move.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
}

/// A page that the gardener left as it is.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct LeftPage {
    pub path: String,
    pub why: String,
}

/// Commits that could not be pushed. It is shown until a push succeeds.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct Unpushed {
    /// Since when, such as 2026-12-19T05:30:00Z.
    pub since: String,
    /// The remote has commits that this brain lacks, and pulling brings them.
    pub behind: bool,
    /// All of it in a line, and what to do.
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct PagesPulled {
    /// How many commits came, the merge included.
    pub commits: usize,
    /// What to look at, such as what is wrong in the pages that came.
    pub warnings: Vec<Finding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unpushed: Option<Unpushed>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct KeptEdit {
    pub id: String,
    /// The page it is an edit of.
    pub path: String,
    /// Where it is kept, on the machine the brain is on.
    pub file: String,
    pub bytes: u64,
}

/// A write that was interrupted and then met somebody's edit. Its files are
/// not written to until it is settled.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct StoppedWrite {
    pub id: String,
    pub paths: Vec<String>,
    /// What the change was.
    pub message: String,
    /// All of it in a line, and how to settle it.
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct KeptCleared {
    pub files: usize,
    pub bytes: u64,
    /// The pages whose kept files somebody saved into meanwhile, so they stay.
    pub stayed: Vec<String>,
}

/// List the signs that a page may be wrong, but those somebody has judged.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct SignList {}

/// Say that a page still holds, whatever a sign on it says: the sign is
/// listed no more until its paragraph changes, or what it points at does.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct SignJudge {
    /// The sign's id.
    pub id: String,
    /// Who says so, where that is not the user of the server's computer. It
    /// is the caller's claim, which nobody has checked. A chat is named by
    /// its own name whatever this says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct SignsListed {
    /// By the path of their page and the line.
    pub signs: Vec<Sign>,
    /// Why signs that somebody has judged are listed too: the file that says
    /// so does not read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fault: Option<String>,
    /// What could not be looked at, each in words, so that what is a sign
    /// there is not known.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unseen: Vec<String>,
}

/// One sign that a page may be wrong. Each says what it is in `why`, so that
/// a kind that is not known can be shown as the others are.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct Sign {
    pub id: String,
    #[serde(default)]
    pub kind: SignKind,
    pub page: PageLine,
    /// The line of the page's file, from 1.
    pub line: usize,
    /// That line, or the start of a long one.
    pub text: String,
    /// The file or the page that it points at.
    pub target: String,
    /// Why the page may be wrong, in plain words.
    pub why: String,
    /// The day since which it may be, such as 2031-02-03. For what is gone it
    /// is the day of the line that links it, as nobody recorded when it went.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SignKind {
    /// It links a file or a page that is not there.
    Gone,
    /// It links a desk ask that was answered again after the line was
    /// written, and does not tell of the last answer yet.
    NewerRound,
    /// Something this release does not know.
    #[default]
    #[serde(other)]
    Unknown,
}

/// A check reads every page that changed, so it may take longer than an
/// answer about one.
const CHECKING: Duration = Duration::from_secs(60);
/// A commit also waits for other programs to let go of the repository, which
/// the server gives half a minute.
const COMMITTING: Duration = Duration::from_secs(120);
/// A pull waits for a push under way, then fetches and pushes, and the server
/// gives each two minutes.
const PULLING: Duration = Duration::from_secs(500);
/// A commit for each page, of what may be many, and an agent's hours for each
/// instruction.
const TENDING: Duration = Duration::from_secs(24 * 3600);
/// The most a coding agent may be given to answer a question in. Agents' tools
/// wait 300 s for any answer.
pub const ANSWERING: Duration = Duration::from_secs(270);
/// And the server checks what it said.
const ASKING: Duration = Duration::from_secs(300);

ahjo_core::typed_commands! {
    names NAMES;
    PageShow => "page_show", PageShown;
    PageSearch => "page_search", PagesFound;
    QuestionAsk => "question_ask", QuestionAnswered, timeout ASKING;
    PageSync => "page_sync", PagesSynced, timeout CHECKING;
    RelationList => "relation_list", RelationsListed;
    EntityList => "entity_list", EntitiesListed;
    EntityShow => "entity_show", EntitiesShown;
    MapShow => "map_show", MapShown;
    PageCheck => "page_check", PagesChecked, timeout CHECKING;
    PageCommit => "page_commit", PagesCommitted, timeout COMMITTING;
    PageWrite => "page_write", PageWritten, timeout COMMITTING;
    PageEdit => "page_edit", PageWritten, timeout COMMITTING;
    PageDelete => "page_delete", PageWritten, timeout COMMITTING;
    PageMove => "page_move", PageWritten, timeout COMMITTING;
    PageNew => "page_new", PageMade;
    SourceAdd => "source_add", PageMade, timeout COMMITTING;
    PageHistory => "page_history", PageVersions, timeout CHECKING;
    PageVersionShow => "page_version_show", PageVersionShown, timeout CHECKING;
    DayList => "day_list", DaysListed, timeout CHECKING;
    SpanShow => "span_show", SpanShown, timeout CHECKING;
    SpanSumUp => "span_sum_up", SpanSummed, timeout ASKING;
    ChangeList => "change_list", ChangesListed, timeout CHECKING;
    FiledList => "filed_list", FiledListed, timeout CHECKING;
    KeptList => "kept_list", KeptFiles, timeout CHECKING;
    SignList => "sign_list", SignsListed, timeout CHECKING;
    SignJudge => "sign_judge", SignsListed, timeout CHECKING;
    StatusShow => "status_show", BrainStatus, timeout CHECKING;
    TendingShow => "tending_show", TendingShown;
    TendingRun => "tending_run", TendingShown, timeout TENDING;
    PagePull => "page_pull", PagesPulled, timeout PULLING;
    KeptClear => "kept_clear", KeptCleared, timeout COMMITTING;
    WriteSettle => "write_settle", PageWritten, timeout COMMITTING;
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// The contract as it was before spans, to read answers with.
    #[derive(Debug, Deserialize, Serialize, PartialEq)]
    struct OlderDays {
        days: Vec<OlderDay>,
        reordered: usize,
    }

    #[derive(Debug, Deserialize, Serialize, PartialEq)]
    struct OlderDay {
        day: String,
        pages: Vec<String>,
    }

    #[test]
    fn days_are_read_by_an_older_app_and_from_an_older_server() {
        let older = json!({"days": [{"day": "2031-02-03", "pages": ["a.md"]}], "reordered": 2});
        let read: DaysListed = serde_json::from_value(older.clone()).unwrap();
        assert_eq!((read.zone.as_str(), read.reordered), ("", 2));
        assert!(read.days[0].gone.is_empty());
        // What is asked and answered without a span is what it was.
        assert_eq!(serde_json::to_value(&read).unwrap(), older);
        let asked = serde_json::to_value(DayList::default()).unwrap();
        assert_eq!(asked, json!({}));

        let newer = DaysListed {
            zone: "Europe/Helsinki".into(),
            days: vec![DayWorked {
                day: "2031-02-03".into(),
                pages: vec!["a.md".into()],
                gone: vec!["b.md".into()],
            }],
            reordered: 2,
        };
        let read: OlderDays = serde_json::from_value(serde_json::to_value(newer).unwrap()).unwrap();
        assert_eq!(serde_json::to_value(read).unwrap(), older);
    }

    #[test]
    fn a_citation_is_read_by_an_older_app_and_from_an_older_server() {
        #[derive(Debug, Deserialize, Serialize)]
        struct OlderCitation {
            page: PageLine,
            quote: String,
        }
        let page = serde_json::to_value(PageLine::default()).unwrap();
        let older = json!({"page": page, "quote": "Oak is cheap."});
        let read: Citation = serde_json::from_value(older.clone()).unwrap();
        assert_eq!((read.said_on, read.on_page_since), (None, None));
        assert_eq!((read.whose, read.name), (Whose::Unknown, None));

        let mut newer = json!({"page": page, "quote": "Oak is cheap.", "said_on": "2031-02-03",
            "on_page_since": "2031-02-04", "whose": "user"});
        let read: Citation = serde_json::from_value(newer.clone()).unwrap();
        assert_eq!(read.whose, Whose::User);
        assert_eq!(serde_json::to_value(read).unwrap(), newer);
        let read: OlderCitation = serde_json::from_value(newer.clone()).unwrap();
        assert_eq!(serde_json::to_value(read).unwrap(), older);
        newer["whose"] = json!("a_choir");
        let read: Citation = serde_json::from_value(newer).unwrap();
        assert_eq!(read.whose, Whose::Unknown);
    }

    #[test]
    fn a_page_that_became_something_newer_still_reads() {
        let page = json!({"path": "a.md", "title": "A", "became": "split", "is_desk": false,
            "commits": [], "halves": 2});
        let page: SpannedPage = serde_json::from_value(page).unwrap();
        assert_eq!(page.became, Became::Unknown);
    }

    #[test]
    fn a_sign_of_a_newer_kind_reads_and_still_says_why() {
        let page = serde_json::to_value(PageLine::default()).unwrap();
        let sign = json!({"id": "a1", "kind": "doubt", "page": page, "line": 3, "text": "Oak.",
            "target": "oak", "why": "Somebody doubted it.", "doubter": "Robin"});
        let read: SignsListed =
            serde_json::from_value(json!({"signs": [sign], "checked": 1})).unwrap();
        assert_eq!(read.signs[0].kind, SignKind::Unknown);
        assert_eq!(read.signs[0].why, "Somebody doubted it.");
        assert_eq!((&read.signs[0].since, &read.fault), (&None, &None));
        assert!(read.unseen.is_empty());
    }
}
