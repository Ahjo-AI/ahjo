//! Brain: the user's pages. A node connected to an Ahjo Brain asks its server
//! for everything ([`server`]); one that is not says so.

mod refusal;
mod server;

use std::path::{Path, PathBuf};

use ahjo_brain_contract::pages::{DaysListed, FiledListed, PageMark, PagesSynced, PartialIndex};
use ahjo_core::commands::Unset;
use ahjo_node_kit::{connection, product};

use axum::http::StatusCode;

pub use ahjo_brain_contract::{Change, Collection, Commit, Found, Listed, Page, PageRef};

pub use refusal::Refusal;

/// What a write may change.
#[derive(Debug, PartialEq)]
pub enum Precondition {
    /// Create the page; there must be none.
    New,
    /// Change the page, whose newest commit as the caller read it this is.
    Base(String),
    /// Overwrite the page whatever it holds.
    Replace,
    /// Nothing given: only text the page already holds passes.
    None,
}

/// What a search found, best first.
#[derive(Debug, Default)]
pub struct Searched {
    pub found: Vec<Found>,
    /// There were more.
    pub is_cut: bool,
    /// The brain's server does not hold every page yet.
    pub partial: Option<PartialIndex>,
    /// Words whose spelling the brain's server could not check yet.
    pub unmended: Vec<String>,
}

/// A write the brain's server answered.
#[derive(Debug)]
pub struct Saved {
    pub path: String,
    /// False when the page already read that way.
    pub committed: bool,
    /// The write's commit, or the page's newest when nothing changed.
    pub commit: Commit,
}

/// How many commits the changes read when not asked, and at most.
const CHANGES_DEFAULT: usize = 30;
const CHANGES_LIMIT: usize = 200;

/// The brain this node is connected to.
pub struct Brain {
    /// The node's folder, which keeps its connections.
    dir: PathBuf,
}

impl Brain {
    /// The brain of the node that keeps its files in `dir`.
    pub fn new(dir: &Path) -> Brain {
        Brain {
            dir: dir.to_owned(),
        }
    }

    /// The server of the Ahjo Brain this node is connected to.
    fn server(&self) -> Result<server::Server, Refusal> {
        if let Some(peer) = connection::peer(&self.dir, product::BRAIN)? {
            return Ok(server::Server(peer));
        }
        let why = match connection::read(&self.dir, product::BRAIN)? {
            Some(off) => format!(
                "The connection to Ahjo Brain \"{}\" is turned off",
                off.instance
            ),
            None => "No Ahjo Brain is connected".to_owned(),
        };
        Err(Refusal::new(StatusCode::SERVICE_UNAVAILABLE, why))
    }

    /// The pages matching `query`.
    pub async fn search(&self, query: &str) -> Result<Searched, Refusal> {
        let server = self.server()?;
        match query.trim() {
            "" => Ok(Searched::default()),
            query => server.search(query).await,
        }
    }

    /// One page, as the Brain panel's reader shows it, with its history.
    pub async fn page(&self, path: &str) -> Result<Page, Refusal> {
        self.server()?.page(path).await
    }

    /// Writes the page at `path` and commits it, with `summary` as the message
    /// (`Edit <path>` when empty), as `precondition` allows: a new page only
    /// where there is none, a change only from the page's newest commit
    /// (`Precondition::Base`) or over whatever it holds
    /// (`Precondition::Replace`), otherwise base_required. Text the page
    /// already holds is no change, whatever the precondition, so a retry of a
    /// write that landed answers that nothing changed.
    pub async fn save(
        &self,
        path: &str,
        text: &str,
        summary: &str,
        precondition: Precondition,
    ) -> Result<Saved, Refusal> {
        let message = match summary.trim() {
            "" => format!("Edit {path}"),
            given => given.to_owned(),
        };
        let server = self.server()?;
        server.save(path, text, message, precondition).await
    }

    /// Removes the page at `path` and commits the removal alone, with
    /// `summary` as its message, from `base`, the page's newest commit as the
    /// caller read it.
    pub async fn delete(
        &self,
        path: &str,
        summary: &str,
        base: Option<&str>,
    ) -> Result<(String, Commit), Refusal> {
        if summary.trim().is_empty() {
            let why = "Say why the page goes (superseded by, abandoned, merged into)";
            return Err(Refusal::new(StatusCode::BAD_REQUEST, why));
        }
        self.server()?.delete(path, summary.trim(), base).await
    }

    /// The brain's collections with their page counts.
    pub async fn collections(&self) -> Result<Vec<Collection>, Refusal> {
        self.server()?.collections().await
    }

    /// One collection's pages, each with when it last changed.
    pub async fn collection(&self, name: &str) -> Result<Vec<Listed>, Refusal> {
        self.server()?.collection(name).await
    }

    /// The newest `limit` commits, each with the pages it touched.
    pub async fn changes(&self, limit: Option<usize>) -> Result<Vec<Change>, Refusal> {
        let limit = limit.unwrap_or(CHANGES_DEFAULT).min(CHANGES_LIMIT);
        self.server()?.changes(limit).await
    }

    /// What is left out that everything here refuses without.
    pub fn unset(&self) -> Vec<Unset> {
        if !matches!(connection::peer(&self.dir, product::BRAIN), Ok(None)) {
            return Vec::new();
        }
        let gives = "searching, reading and changing the brain's pages";
        vec![match connection::read(&self.dir, product::BRAIN) {
            Ok(Some(off)) => Unset::new(
                &format!("the connection to Ahjo Brain \"{}\"", off.instance),
                &format!("{gives}; it is turned off, and Settings turns it on"),
            ),
            _ => Unset::new(
                "a connection to an Ahjo Brain",
                &format!("{gives}; ahjo install brain makes both"),
            ),
        }]
    }

    /// What changed since `after`, for an app that keeps the pages.
    pub async fn synced(&self, after: PageMark) -> Result<PagesSynced, Refusal> {
        self.server()?.synced(after).await
    }

    /// Which pages were worked on, day by day.
    pub async fn worked(&self) -> Result<DaysListed, Refusal> {
        self.server()?.worked().await
    }

    /// What became of the pages that were in the inbox.
    pub async fn filed(&self) -> Result<FiledListed, Refusal> {
        self.server()?.filed().await
    }
}
