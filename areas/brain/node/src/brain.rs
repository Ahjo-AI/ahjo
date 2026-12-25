//! Brain: the user's pages. A node connected to an Ahjo Brain asks its server
//! for everything ([`server`]).
//!
//! Until the pages are in one, search goes through Context Citadel; pages are
//! read from the corpus checkout, with the links they make, the pages that
//! link to them and their history in git. The user's own edits and
//! removals are written by Citadel, that brain's one writer, each a commit
//! that `brain check` passed. Either half may be left unconfigured, and
//! then says so; without Citadel the corpus is only read.

mod citadel;
mod corpus;
mod history;
mod refusal;
mod server;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ahjo_brain_contract::pages::{DaysListed, FiledListed, PageMark, PagesSynced, PartialIndex};
use ahjo_core::commands::Unset;
use ahjo_node_kit::{connection, product};

use anyhow::Result;
use axum::http::StatusCode;

pub use ahjo_brain_contract::{
    Change, Collection, Commit, File, Found, Listed, Page, PageRef, Text,
};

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

/// A write Citadel answered.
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

/// Where this node's corpus and search are.
pub struct Brain {
    /// The node's folder, which keeps its connections.
    dir: PathBuf,
    corpus: Option<Arc<corpus::Corpus>>,
    citadel: Option<citadel::Citadel>,
    /// One write at a time, held until Citadel answers, so the commit read
    /// back after a write is that write's.
    saving: Arc<tokio::sync::Mutex<()>>,
}

/// What git could read, and why not the rest: a corpus git refused and one
/// with nothing in it differ only by `error`.
#[derive(Debug)]
pub struct Read<T> {
    pub found: T,
    pub error: Option<String>,
}

impl Brain {
    /// The Brain over the corpus checkout at `corpus`, searched through the
    /// Citadel at `citadel` (`http://host:port`), for the node that keeps its
    /// files in `dir`. A root that is not a directory or a URL Ahjo cannot
    /// reach is an error now rather than at the first search.
    pub fn new(dir: &Path, corpus: Option<&Path>, citadel: Option<&str>) -> Result<Brain> {
        let index = dir.join("brain-index");
        let corpus = corpus.map(|root| corpus::Corpus::open(root, &index));
        Ok(Brain {
            dir: dir.to_owned(),
            corpus: corpus.transpose()?.map(Arc::new),
            citadel: citadel.map(citadel::Citadel::new).transpose()?,
            saving: Arc::default(),
        })
    }

    /// The server of the Ahjo Brain this node is connected to.
    fn server(&self) -> Result<Option<server::Server>, Refusal> {
        let peer = connection::peer(&self.dir, product::BRAIN)?;
        Ok(peer.map(server::Server))
    }

    /// The pages matching `query`.
    pub async fn search(&self, query: &str) -> Result<Searched, Refusal> {
        if let Some(server) = self.server()? {
            return match query.trim() {
                "" => Ok(Searched::default()),
                query => server.search(query).await,
            };
        }
        let Some(citadel) = &self.citadel else {
            return Err(self.without("No Citadel is configured for search ([brain].citadel)"));
        };
        if query.trim().is_empty() {
            return Ok(Searched::default());
        }
        let (found, is_cut) = citadel.search(query.trim()).await?;
        Ok(Searched {
            found,
            is_cut,
            partial: None,
            unmended: Vec::new(),
        })
    }

    /// One page of the corpus, as the Brain tab's reader shows it, with its
    /// history.
    pub async fn page(&self, path: &str) -> Result<Page, Refusal> {
        if let Some(server) = self.server()? {
            return server.page(path).await;
        }
        let corpus = self.corpus()?;
        let read = |path: String| blocking(corpus.clone(), move |c| c.page(&path));
        let found = read(path.to_owned()).await?.path;
        // The text is read last: with a commit that came in between it would
        // be old, and an editor would write it over that commit unawares.
        let (history, error) = history::page(corpus.root(), &found).await;
        let mut page = read(found).await?;
        if let Some(last) = history.first() {
            page.updated = last.time.clone();
            page.author = last.author.clone();
        }
        page.history = history;
        page.history_error = error;
        Ok(page)
    }

    /// Has Citadel write the page at `path` and commit it, with `summary` as
    /// its message (`Edit <path>` when empty), as `precondition` allows. Citadel
    /// holds the preconditions (ctx-1hm): a new page only where there is none, a
    /// change only from the page's newest commit (`Precondition::Base`) or over
    /// whatever it holds (`Precondition::Replace`), otherwise base_required naming
    /// that commit; text the page already holds is no change, whatever the
    /// precondition, so a retry of a write that landed answers that nothing changed.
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
        if let Some(server) = self.server()? {
            return server.save(path, text, message, precondition).await;
        }
        let corpus = self.corpus()?;
        let citadel = self.writer()?;
        if text.len() as u64 > corpus::PAGE_LIMIT {
            let why = "A page is at most 1 MiB, which the reader reads";
            return Err(Refusal::new(StatusCode::PAYLOAD_TOO_LARGE, why));
        }
        let owned = path.to_owned();
        // A page in the corpus, whether or not it is there yet.
        blocking(corpus.clone(), move |c| c.exists(&owned)).await?;
        let one = self.saving.clone().lock_owned().await;
        let (path, text) = (path.to_owned(), text.to_owned());
        finished(async move {
            let _one = one;
            let root = corpus.root().to_owned();
            let changed = citadel
                .write(&root, &path, &text, &message, &precondition)
                .await?;
            let commit = match changed.revision {
                // Citadel reads it after the commit, when it may already be
                // somebody else's: this one's has the text written.
                Some(made) => {
                    // From this folder, which may be one of a larger repository.
                    let at = format!("{made}:./{path}");
                    match history::git(&root, &["show", &at]).await {
                        Ok(there) if there == text => history::made(&root, &made).await,
                        _ => Commit::default(),
                    }
                }
                None => {
                    let newest = latest(&root, &path).await?.unwrap_or_default();
                    let now = blocking(corpus.clone(), move |c| c.page(&path)).await;
                    // The caller saves its next text over the commit named,
                    // so it is named only while it reads as this text does.
                    match now.is_ok_and(|now| now.front + &now.body == text) {
                        true => newest,
                        false => Commit::default(),
                    }
                }
            };
            Ok(Saved {
                path: changed.path,
                committed: changed.committed,
                commit,
            })
        })
        .await
    }

    /// Has Citadel remove the page at `path` and commit the removal alone,
    /// with `summary` as its message, from `base`, the page's newest commit
    /// as the caller read it; without one Citadel answers base_required,
    /// naming it. Citadel refuses it while another page links to it (its
    /// brain check), and the refusal says which.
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
        if let Some(server) = self.server()? {
            return server.delete(path, summary.trim(), base).await;
        }
        let corpus = self.corpus()?;
        let citadel = self.writer()?;
        let owned = path.to_owned();
        blocking(corpus.clone(), move |c| c.existing(&owned)).await?;
        let one = self.saving.clone().lock_owned().await;
        let (root, path, message, base) = (
            corpus.root().to_owned(),
            path.to_owned(),
            summary.trim().to_owned(),
            base.map(str::to_owned),
        );
        finished(async move {
            let _one = one;
            let changed = citadel
                .delete(&root, &path, &message, base.as_deref())
                .await?;
            // The newest that took it out: somebody may have made the page
            // again since.
            let page = format!(":(literal){path}");
            let args = ["log", "-1", "--diff-filter=D", "--format=%H", "--", &page];
            let removed = history::git(&root, &args).await.unwrap_or_default();
            let commit = match removed.trim() {
                "" => Commit::default(),
                hash => history::made(&root, hash).await,
            };
            Ok((changed.path, commit))
        })
        .await
    }

    /// The Citadel that writes the corpus.
    fn writer(&self) -> Result<citadel::Citadel, Refusal> {
        self.citadel.clone().ok_or_else(|| {
            self.without(
                "Brain writes go through Citadel, and none is configured ([brain].citadel)",
            )
        })
    }

    /// The corpus's collections with their page counts.
    pub async fn collections(&self) -> Result<Vec<Collection>, Refusal> {
        if let Some(server) = self.server()? {
            return server.collections().await;
        }
        blocking(self.corpus()?, |c| c.collections()).await
    }

    /// One collection's pages, each with when it last changed and by whom.
    pub async fn collection(&self, name: &str) -> Result<Read<Vec<Listed>>, Refusal> {
        if let Some(server) = self.server()? {
            let found = server.collection(name).await?;
            return Ok(Read { found, error: None });
        }
        let corpus = self.corpus()?;
        let owned = name.to_owned();
        let pages = blocking(corpus.clone(), move |c| c.collection(&owned)).await?;
        let (last, error) = history::last_changes(corpus.root(), name).await;
        let found = pages
            .into_iter()
            .map(|page| {
                let commit = last.get(&page.path).cloned().unwrap_or_default();
                Listed {
                    page,
                    updated: commit.time,
                    author: commit.author,
                }
            })
            .collect();
        Ok(Read { found, error })
    }

    /// The newest `limit` commits, each with the pages it touched that are
    /// still in the corpus, by title.
    pub async fn changes(&self, limit: Option<usize>) -> Result<Read<Vec<Change>>, Refusal> {
        let limit = limit.unwrap_or(CHANGES_DEFAULT).min(CHANGES_LIMIT);
        if let Some(server) = self.server()? {
            let found = server.changes(limit).await?;
            return Ok(Read { found, error: None });
        }
        let corpus = self.corpus()?;
        let (log, error) = history::changes(corpus.root(), limit).await;
        let found = blocking(corpus, move |c| {
            let pages = c.references()?;
            Ok(log
                .into_iter()
                .map(|change| Change {
                    pages: (change.files.iter())
                        .filter_map(|file| pages.get(file).cloned())
                        .collect(),
                    commit: change.commit,
                })
                .collect())
        })
        .await?;
        Ok(Read { found, error })
    }

    /// Every page file with its size and when it last changed.
    pub async fn files(&self) -> Result<Vec<File>, Refusal> {
        self.only_before()?;
        blocking(self.corpus()?, |c| c.listing()).await
    }

    /// The whole texts of the pages at `paths`, at most
    /// [`corpus::TEXTS_LIMIT`] at a time; one not there is left out.
    pub async fn texts(&self, paths: Vec<String>) -> Result<Vec<Text>, Refusal> {
        self.only_before()?;
        blocking(self.corpus()?, move |c| c.texts(&paths)).await
    }

    /// The settings left out that something here refuses without: none when
    /// the brain's own server does it all.
    pub fn unset(&self) -> Vec<Unset> {
        if !matches!(self.server(), Ok(None)) {
            return Vec::new();
        }
        if !self.is_before() {
            let gives = "searching, reading and changing the brain's pages";
            return vec![match connection::read(&self.dir, product::BRAIN) {
                Ok(Some(off)) => Unset::new(
                    &format!("the connection to Ahjo Brain \"{}\"", off.instance),
                    &format!("{gives}; it is turned off, and Settings turns it on"),
                ),
                _ => Unset::new(
                    "a connection to an Ahjo Brain",
                    &format!("{gives}; ahjo install brain makes both"),
                ),
            }];
        }
        let corpus = Unset::new(
            "[brain] corpus",
            "reading the brain's pages; the folder of its checkout",
        );
        let citadel = Unset::new(
            "[brain] citadel",
            "searching and changing the brain's pages; Context Citadel's address",
        );
        [
            (self.corpus.is_none(), corpus),
            (self.citadel.is_none(), citadel),
        ]
        .into_iter()
        .filter_map(|(is_unset, unset)| is_unset.then_some(unset))
        .collect()
    }

    /// An app from before Ahjo Brain copies every file; its server has none
    /// to hand out.
    fn only_before(&self) -> Result<(), Refusal> {
        match self.server()? {
            None => Ok(()),
            Some(_) => Err(unconfigured(
                "The brain is in Ahjo Brain now, and this app is from before that: update the app",
            )),
        }
    }

    /// What changed since `after`, for an app that keeps the pages.
    pub async fn synced(&self, after: PageMark) -> Result<PagesSynced, Refusal> {
        match self.server()? {
            Some(server) => server.synced(after).await,
            None => blocking(self.corpus()?, |c| c.synced(after)).await,
        }
    }

    /// Which pages were worked on, day by day.
    pub async fn worked(&self) -> Result<DaysListed, Refusal> {
        match self.server()? {
            Some(server) => server.worked().await,
            None => blocking(self.corpus()?, |c| c.worked()).await,
        }
    }

    /// What became of the pages that were in the inbox.
    pub async fn filed(&self) -> Result<FiledListed, Refusal> {
        match self.server()? {
            Some(server) => server.filed().await,
            None => blocking(self.corpus()?, |c| c.filed()).await,
        }
    }

    fn corpus(&self) -> Result<Arc<corpus::Corpus>, Refusal> {
        self.corpus
            .clone()
            .ok_or_else(|| self.without("No corpus is configured ([brain].corpus)"))
    }

    /// Whether this node reads or searches a brain from before Ahjo Brain.
    pub fn is_before(&self) -> bool {
        self.corpus.is_some() || self.citadel.is_some()
    }

    /// The refusal of what no brain here can do: `lacks` names the setting
    /// left out beside the brain from before, and a user who never had that
    /// one is told of Ahjo Brain alone.
    fn without(&self, lacks: &str) -> Refusal {
        if self.is_before() {
            return unconfigured(lacks);
        }
        match connection::read(&self.dir, product::BRAIN) {
            Ok(Some(off)) => unconfigured(&format!(
                "The connection to Ahjo Brain \"{}\" is turned off",
                off.instance
            )),
            Ok(None) => unconfigured("No Ahjo Brain is connected"),
            Err(error) => error.into(),
        }
    }
}

/// Runs a read of the corpus off the async threads.
async fn blocking<T: Send + 'static>(
    corpus: Arc<corpus::Corpus>,
    read: impl FnOnce(&corpus::Corpus) -> Result<T, Refusal> + Send + 'static,
) -> Result<T, Refusal> {
    tokio::task::spawn_blocking(move || read(&corpus))
        .await
        .unwrap_or_else(|error| {
            Err(Refusal::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                error.to_string(),
            ))
        })
}

/// Runs a write to its end even when the caller stops waiting, so the
/// next write, waiting for the lock it holds, sees what it did.
async fn finished<T: Send + 'static>(
    write: impl std::future::Future<Output = Result<T, Refusal>> + Send + 'static,
) -> Result<T, Refusal> {
    tokio::spawn(write)
        .await
        .map_err(|error| Refusal::new(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
}

/// The newest commit to the page at `path`, as git now reads it.
async fn latest(root: &Path, path: &str) -> Result<Option<Commit>, Refusal> {
    match history::page(root, path).await {
        (_, Some(error)) => Err(Refusal::new(StatusCode::INTERNAL_SERVER_ERROR, error)),
        (history, None) => Ok(history.into_iter().next()),
    }
}

fn unconfigured(message: &str) -> Refusal {
    Refusal::new(StatusCode::SERVICE_UNAVAILABLE, message)
}
