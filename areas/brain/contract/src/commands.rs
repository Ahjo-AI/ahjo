//! Brain command arguments and their answers.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::time::Duration;

use crate::pages::{DaysListed, FiledListed, PageMark, PagesSynced, PartialIndex};
use crate::{Collection, Commit, File, Found, Listed, Page, PageRef, Text};

/// Search the brain for pages.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrainSearch {
    /// Words to search for.
    pub query: String,
}

/// Read a brain page.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrainRead {
    /// Page path relative to the corpus.
    pub path: String,
}

/// Create or change a page as one commit. Create a page with new: true; change one with base, its newest commit as you read it (the first in brain read's history), or with replace: true to overwrite whatever it holds. The text a page already holds changes nothing and answers committed false, so a retry is safe. brain_search finds the page at once.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrainWrite {
    /// Page path relative to the corpus, a .md file in a collection.
    pub path: String,
    /// The page's full text, including its front matter.
    pub text: String,
    /// Commit message. Omit it to use the page's path in the message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// The page's newest commit as you read it: the first in brain read's history. Refused (conflict) when the page has changed since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// Create the page; refused when it exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new: Option<bool>,
    /// Overwrite the page whatever it holds now, without a base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replace: Option<bool>,
}

/// Remove a page as one commit. base, the page's newest commit as you read it (the first in brain read's history), is required, and a page changed since is refused. Refused while other pages still link to it.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrainDelete {
    /// Page path relative to the corpus.
    pub path: String,
    /// Commit message: why the page goes (superseded by, abandoned, merged into).
    pub summary: String,
    /// The page's newest commit as you read it: the first in brain read's history. Required.
    pub base: Option<String>,
}

/// List the brain's collections and page counts.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrainListCollections {}

/// List recent commits, newest first, with their pages.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrainListChanges {
    /// Maximum commits to read. Defaults to 30 and is capped at 200.
    #[schemars(range(min = 1))]
    pub limit: Option<usize>,
}

/// Send a page reference to a session.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrainSend {
    /// Page path relative to the corpus.
    pub path: String,
    /// Session id or name. Use user/name for another Unix user's session.
    pub session: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct BrainSearchResults {
    pub node: String,
    pub results: Vec<Found>,
    /// The search found more than it gave: narrow the words to see the rest.
    #[serde(default)]
    pub truncated: bool,
    /// The brain has not read every page yet, so more may be found in a moment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partial: Option<PartialIndex>,
    /// Words that no page holds and whose spelling could not be checked yet,
    /// so more may be found in a moment.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unmended: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct BrainPage {
    pub node: String,
    #[serde(flatten)]
    pub page: Page,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct BrainSaved {
    pub node: String,
    /// The page's path as the corpus names it.
    pub path: String,
    /// False when the page already read that way and nothing changed.
    pub committed: bool,
    /// The commit that wrote it, or the page's newest when nothing changed.
    pub commit: Commit,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct BrainDeleted {
    pub node: String,
    /// The page's path as the corpus names it.
    pub path: String,
    /// The commit that removed it.
    pub commit: Commit,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct BrainCollectionsResult {
    pub node: String,
    pub collections: Vec<Collection>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct BrainChangesResult {
    pub node: String,
    pub changes: Vec<BrainChange>,
    pub error: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct BrainChange {
    #[serde(flatten)]
    pub commit: Commit,
    /// Paths of the pages in this commit, joined by commas.
    pub paths: String,
    pub pages: Vec<PageRef>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct BrainSent {
    pub node: String,
    pub session: String,
    pub reference: String,
    pub sent: bool,
}

/// List the page files of this node's brain.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrainListFiles {}

/// Read the full text of selected page files.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrainReadTexts {
    /// Corpus-relative page paths.
    pub paths: Vec<String>,
}

/// List the pages in one collection and their latest changes.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrainListCollection {
    /// Collection name, as brain list collections gives it, e.g. projects.
    pub name: String,
    /// The most pages to give, by path. Defaults to 200 and is capped at 1000.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1))]
    pub limit: Option<usize>,
    /// The next_cursor of the answer before, to go on from there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct BrainFilesResult {
    pub node: String,
    pub files: Vec<File>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct BrainTextsResult {
    pub node: String,
    pub texts: Vec<Text>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct BrainCollectionResult {
    pub node: String,
    pub pages: Vec<Listed>,
    pub error: Option<String>,
    /// There are more pages: pass this as cursor for the next ones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

/// What changed in the brain's pages, for an app that keeps them. Without
/// `after`, all of them.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrainSync {
    /// The mark of the answer before this one.
    #[serde(default)]
    #[schemars(extend("additionalProperties" = false))]
    pub after: PageMark,
}

/// Which pages were worked on, day by day.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrainListDays {}

/// What became of the pages that were in the brain's inbox.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrainListFiled {}

/// The first answer reads every page, and the others what Git holds.
const READING: Duration = Duration::from_secs(60);

ahjo_core::typed_commands! {
    names NAMES;
    BrainSearch => "brain_search", BrainSearchResults;
    BrainRead => "brain_read", BrainPage;
    BrainWrite => "brain_write", BrainSaved;
    BrainDelete => "brain_delete", BrainDeleted;
    BrainListCollections => "brain_list_collections", BrainCollectionsResult;
    BrainListChanges => "brain_list_changes", BrainChangesResult;
    BrainListFiles => "brain_list_files", BrainFilesResult;
    BrainReadTexts => "brain_read_texts", BrainTextsResult;
    BrainListCollection => "brain_list_collection", BrainCollectionResult;
    BrainSend => "brain_send", BrainSent;
    BrainSync => "brain_sync", PagesSynced, timeout READING;
    BrainListDays => "brain_list_days", DaysListed, timeout READING;
    BrainListFiled => "brain_list_filed", FiledListed, timeout READING;
}
