//! Ahjo Brain's own commands: what its server does with the pages. The
//! server may be on another machine, so an answer holds all a reader shows.

use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// No page goes by that name.
pub const UNKNOWN_PAGE: &str = "unknown_page";
/// The page is there and its file does not read.
pub const UNREADABLE_PAGE: &str = "unreadable_page";

/// A named file is staged in Git in another version than it is.
pub const STAGED_OTHERWISE: &str = "staged_otherwise";
/// Another program, or a merge under way, kept the repository too long.
pub const GIT_BUSY: &str = "git_busy";
/// An earlier commit was interrupted, and only a person can settle it.
pub const COMMIT_UNCLEAR: &str = "commit_unclear";

/// Show a page: its text, and what it names and what names it.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct PageShow {
    /// Its slug, its path in the brain, its title or an alias.
    pub page: String,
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Out,
    In,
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
    /// The index does not hold every page yet, so more may be found later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partial: Option<PartialIndex>,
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

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct PageShown {
    pub page: PageLine,
    /// Its file, on the machine the brain is on.
    pub file: String,
    /// The whole file as it is.
    pub text: String,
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
}

/// A check reads every page that changed, so it may take longer than an
/// answer about one.
const CHECKING: Duration = Duration::from_secs(60);
/// A commit also waits for other programs to let go of the repository, which
/// the server gives half a minute.
const COMMITTING: Duration = Duration::from_secs(120);

ahjo_core::typed_commands! {
    names NAMES;
    PageShow => "page_show", PageShown;
    PageSearch => "page_search", PagesFound;
    RelationList => "relation_list", RelationsListed;
    EntityList => "entity_list", EntitiesListed;
    EntityShow => "entity_show", EntitiesShown;
    MapShow => "map_show", MapShown;
    PageCheck => "page_check", PagesChecked, timeout CHECKING;
    PageCommit => "page_commit", PagesCommitted, timeout COMMITTING;
}
