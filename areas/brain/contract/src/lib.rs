pub use ahjo_core::TypedCommand;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub mod commands;
pub mod pages;

/// Stable error codes returned by Brain.
pub const BAD_REQUEST: &str = "bad_request";
pub const FORBIDDEN: &str = "forbidden";
pub const NOT_FOUND: &str = "not_found";
pub const CONFLICT: &str = "conflict";
pub const TOO_LARGE: &str = "too_large";
pub const UNAVAILABLE: &str = "unavailable";
/// The node is connected to an Ahjo Brain whose server does not answer.
pub const NO_SERVER: &str = "no_server";
pub const BRAIN_ERROR: &str = "brain_error";
/// Citadel's brain check refused the change (a broken link, missing front
/// matter); the message says what to fix.
pub const CHECK_REFUSED: &str = "check_refused";
/// A change to an existing page named neither the commit it was read at
/// (base) nor replace; the message names the page's newest commit.
pub const BASE_REQUIRED: &str = "base_required";

/// One hit, in Citadel's order: best first. The snippet marks matched words
/// between `»` and `«`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, JsonSchema)]
pub struct Found {
    pub path: String,
    pub title: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub collection: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub snippet: String,
    /// It holds words of the search and may not be about it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_weak: bool,
}

/// One page as the reader shows it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, JsonSchema)]
#[serde(default)]
pub struct Page {
    pub path: String,
    /// The page's file on its node, which an agent there can open.
    pub file: String,
    pub title: String,
    pub kind: String,
    pub summary: String,
    /// The front matter as written, delimiters included; with the body it
    /// is the whole file, which is what an edit starts from.
    pub front: String,
    /// The text after the front matter.
    pub body: String,
    /// Each link target the page writes, once, in order.
    pub links: Vec<Link>,
    /// Pages one link or shared tag away.
    pub related: Vec<PageRef>,
    /// The pages linking here, by title.
    pub backlinks: Vec<PageRef>,
    /// When the page last changed and who changed it, from its history.
    pub updated: String,
    pub author: String,
    /// The commits that touched it, newest first.
    pub history: Vec<Commit>,
    /// Why there is no history, when git would not read the corpus.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history_error: Option<String>,
}

/// A top-level folder of the corpus and how many pages it holds.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, JsonSchema)]
pub struct Collection {
    pub name: String,
    pub pages: usize,
}

/// A link target as written, and the page it names when there is one.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, JsonSchema)]
pub struct Link {
    pub target: String,
    pub page: Option<PageRef>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, JsonSchema)]
#[serde(default)]
pub struct PageRef {
    pub path: String,
    pub title: String,
    pub kind: String,
}

/// One commit of a page's history.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Commit {
    pub hash: String,
    /// When it was committed, ISO 8601.
    pub time: String,
    pub author: String,
    pub message: String,
}

/// A commit and the pages it touched that are still there.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Change {
    #[serde(flatten)]
    pub commit: Commit,
    #[serde(default)]
    pub pages: Vec<PageRef>,
}

/// A collection's page and its last change.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, JsonSchema)]
#[serde(default)]
pub struct Listed {
    #[serde(flatten)]
    pub page: PageRef,
    pub updated: String,
    pub author: String,
}

impl Page {
    pub fn text(&self) -> String {
        format!("{}{}", self.front, self.body)
    }
}

/// A page file of the corpus as it stands: what an app reading the brain
/// from another machine lists before it asks for the texts that changed.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, JsonSchema)]
pub struct File {
    pub path: String,
    pub size: u64,
    /// When it last changed, in nanoseconds since 1970.
    pub modified: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, JsonSchema)]
pub struct Text {
    pub path: String,
    pub text: String,
}
