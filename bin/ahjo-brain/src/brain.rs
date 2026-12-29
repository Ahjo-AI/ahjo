//! The brain the app shows. Its home is one server, here or on another
//! machine: Ahjo Brain's ([`ahjo`]), or Ahjo Swarm's node, which reads a
//! brain that has not moved to one yet ([`before`]). Which of the two it is,
//! nothing outside this module asks, but for what the older cannot tell.
//!
//! What was read is kept on this machine ([`kept`]): the app opens with it at
//! once, then asks only for what changed, and shows it, read only, while the
//! home is away.

mod ahjo;
mod before;
mod kept;

pub use before::NODE;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use ahjo_app_kit::Error;
pub use ahjo_app_kit::link::server::is_away;
use ahjo_app_kit::link::server::{self, host};
use ahjo_app_kit::release::Greeting;
use ahjo_brain_contract::NOT_FOUND;
use ahjo_brain_contract::pages::{
    DaySpan, DaysListed, FiledListed, PORT, PageMark, PagesSynced, PartialIndex, SpanShown,
    SpanSummed, SyncedPage, UNKNOWN_PAGE,
};
use futures_util::stream::{FuturesOrdered, StreamExt};
use serde::{Deserialize, Serialize};

use crate::sky::Placement;

/// A machine whose brain is read.
#[derive(Clone, Debug, PartialEq)]
pub struct Remote {
    /// As Swarm or a person names it.
    pub name: String,
    /// Its Ahjo Brain server, or its Ahjo Swarm node: `http://host:port`.
    pub url: String,
}

/// Where a brain is served.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Home {
    url: String,
    /// What Ahjo Brain's server said it is. None for Swarm's node.
    brain: Option<Greeting>,
}

/// All that was read of a brain's pages.
#[derive(Clone, Debug, Default)]
pub struct Pages {
    /// By path.
    pub all: Vec<SyncedPage>,
    /// The folder of the notes that wait for a place. None when the brain has
    /// none.
    pub inbox: Option<String>,
    mark: PageMark,
}

/// How the brain's home is, as last asked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct News {
    pub pushes: Pushes,
    /// Its index does not hold every page yet, so others will come.
    pub partial: Option<PartialIndex>,
}

/// Whether the brain and its remote keep up with each other, and the originals
/// with their backup.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Pushes {
    /// They do, or there is no remote.
    #[default]
    Fine,
    /// Some commits are not pushed: all of it in a line, and what to do.
    Failed(String),
    /// Every commit is, but a lock that Git left stands in the way of pulls:
    /// which, and what to do.
    Locked(String),
    /// Only a lock that Git left keeps it from packing the history: which,
    /// and what to do.
    Unpacked(String),
    /// Only the backup of the originals has not succeeded for two days: since
    /// when, and what to look at.
    NotBackedUp(String),
    /// A node cannot tell.
    Untold,
}

/// A page the search found.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub path: String,
    /// Where the words are, each between » and «.
    pub snippet: String,
    /// It holds the words and may not be about them.
    pub is_weak: bool,
}

/// A page's file, and where its links lead.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Shown {
    pub path: String,
    /// Its file, on the machine the brain is on.
    pub file: String,
    pub text: String,
    /// How many lines of the text are its header.
    front_lines: usize,
    /// What names this version of it.
    pub version: String,
    /// The path of the page that each link leads to, by how it is written.
    links: BTreeMap<String, String>,
}

impl Shown {
    /// Its words, without its header.
    pub fn body(&self) -> &str {
        let lines = self.text.split_inclusive('\n').take(self.front_lines);
        &self.text[lines.map(str::len).sum()..]
    }

    /// The path of the page that the link `written` leads to.
    pub fn linked(&self, written: &str) -> Option<&str> {
        self.links.get(written).map(String::as_str)
    }
}

/// A page as it was read.
#[derive(Clone, Debug, PartialEq)]
pub struct Read {
    pub shown: Shown,
    /// It is as kept here, its home being away.
    pub is_kept: bool,
}

/// Whether `error` says that there is no such page in the brain.
pub fn is_gone(error: &Error) -> bool {
    matches!(error.code.as_str(), UNKNOWN_PAGE | NOT_FOUND)
}

/// What a page is written over.
#[derive(Clone, Debug, PartialEq)]
pub enum Over {
    /// There is none yet.
    Nothing,
    /// This version, as it was read.
    Version(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Written {
    pub path: String,
    pub version: String,
    /// The commit that has it: none when the page read so already, and empty
    /// when its home could not tell which one it is.
    pub commit: Option<String>,
}

/// Why a page was not written.
#[derive(Clone, Debug, PartialEq)]
pub enum NotWritten {
    /// It is no longer what it was to be written over.
    Changed,
    Refused(Error),
}

/// The brain at one place, and what this machine keeps of it.
#[derive(Clone)]
pub struct Brain {
    /// Another machine, or none for the brain this one uses.
    from: Option<Remote>,
    /// Where it is looked for, the first that answers being it.
    places: Vec<String>,
    /// Where what was read of it is kept.
    folder: Option<PathBuf>,
    home: Arc<Mutex<Option<Home>>>,
}

impl PartialEq for Brain {
    fn eq(&self, other: &Brain) -> bool {
        Arc::ptr_eq(&self.home, &other.home)
    }
}

impl Brain {
    /// The brain of `from`, or the one this machine uses: its own server's, or
    /// that of the machine whose node Ahjo Swarm is set to, `node`.
    pub fn new(from: Option<Remote>, node: &str, cache: Option<&Path>) -> Brain {
        let places = match &from {
            Some(remote) => beside(&remote.url).to_vec(),
            None => {
                let [node, brain] = beside(node);
                vec![format!("http://127.0.0.1:{PORT}"), brain, node]
            }
        };
        Brain::at(places, from, cache)
    }

    fn at(mut places: Vec<String>, from: Option<Remote>, cache: Option<&Path>) -> Brain {
        let mut seen = Vec::new();
        places.retain(|place| {
            let is_new = !seen.contains(place);
            seen.push(place.clone());
            is_new
        });
        Brain {
            folder: cache.map(|cache| kept::folder(cache, from.as_ref().map(|it| &*it.url))),
            from,
            places,
            home: Arc::default(),
        }
    }

    pub fn from(&self) -> Option<&Remote> {
        self.from.as_ref()
    }

    /// Where it keeps what it read, and drafts.
    pub fn folder(&self) -> Option<&Path> {
        self.folder.as_deref()
    }

    /// Where it is served, as last found; else where it is looked for.
    pub fn served(&self) -> String {
        let home = self.known();
        home.map_or_else(|| self.places.join(" or "), |home| home.url)
    }

    /// The pages as last read, and where the sky had them. Blocking.
    pub fn kept(&self) -> Option<(Pages, Placement)> {
        let kept = kept::read(self.folder()?)?;
        *self.lock() = Some(kept.home);
        let pages = Pages {
            all: kept.pages,
            inbox: kept.inbox,
            mark: kept.mark,
        };
        Some((pages, kept.placement))
    }

    /// Keeps `pages` for the next start. Blocking.
    pub fn keep(&self, pages: &Pages, placement: &Placement) -> Result<(), Error> {
        let (Some(folder), Some(home)) = (self.folder(), self.known()) else {
            return Ok(());
        };
        kept::write(folder, &home, pages, placement)
    }

    /// Asks for what changed since `known` was read: the pages as they are
    /// now, when any did.
    pub async fn refresh(&self, known: Option<Arc<Pages>>) -> Result<(Option<Pages>, News), Error> {
        let home = self.find().await?;
        let mut after = known
            .as_ref()
            .map_or_else(PageMark::default, |it| it.mark.clone());
        let mut now: Option<BTreeMap<String, SyncedPage>> = None;
        let mut gone: Vec<String> = Vec::new();
        let mut is_whole = false;
        loop {
            let said = home.synced(after).await?;
            let is_first = known.is_none() && now.is_none();
            // An empty brain has an inbox too, and may get another.
            let is_other = !(said.pages.is_empty() && said.gone.is_empty())
                || known
                    .as_ref()
                    .is_some_and(|known| known.inbox != said.inbox);
            if said.is_whole || is_first {
                now = Some(BTreeMap::new());
                gone.clear();
                is_whole = true;
            } else if now.is_none() && is_other {
                let known = known.iter().flat_map(|known| known.all.iter());
                now = Some(known.map(|it| (it.page.path.clone(), it.clone())).collect());
            }
            if let Some(now) = &mut now {
                for path in said.gone {
                    now.remove(&path);
                    gone.push(path);
                }
                now.extend((said.pages.into_iter()).map(|it| (it.page.path.clone(), it)));
            }
            after = said.mark;
            if said.has_more {
                continue;
            }
            if let Some(folder) = self.folder() {
                // The marks are another brain's, and so may the texts be.
                match is_whole {
                    true => kept::forget_all(folder),
                    false => kept::forget(folder, &gone),
                }
            }
            let news = News {
                pushes: home.pushes().await?,
                partial: said.partial,
            };
            let pages = now.map(|now| Pages {
                all: now.into_values().collect(),
                inbox: said.inbox,
                mark: after,
            });
            return Ok((pages, news));
        }
    }

    pub async fn search(&self, words: &str) -> Result<Vec<Hit>, Error> {
        self.home().await?.search(words).await
    }

    /// The page at `path`, as its home has it now.
    pub async fn show(&self, path: &str) -> Result<Shown, Error> {
        let shown = self.home().await?.show(path).await?;
        if let Some(folder) = self.folder()
            && let Err(e) = kept::keep_page(folder, &shown)
        {
            log::warn!(
                "{path} is not kept for when the brain is away: {}",
                e.message
            );
        }
        Ok(shown)
    }

    /// The page at `path` to read: as its home has it, or, while that is away,
    /// as it was when it was last shown here.
    pub async fn read(&self, path: &str) -> Result<Read, Error> {
        match self.show(path).await {
            Ok(shown) => Ok(Read {
                shown,
                is_kept: false,
            }),
            Err(error) if is_away(&error) => {
                let kept = self.folder().and_then(|folder| kept::page(folder, path));
                let shown = kept.ok_or_else(|| {
                    let why = "it was not opened here while the brain could be reached";
                    Error::new(error.code, why)
                })?;
                Ok(Read {
                    shown,
                    is_kept: true,
                })
            }
            Err(error) => Err(error),
        }
    }

    /// Writes all of the page at `path` and commits it as `message`.
    pub async fn write(
        &self,
        path: &str,
        text: &str,
        message: &str,
        over: Over,
    ) -> Result<Written, NotWritten> {
        let home = self.home().await.map_err(NotWritten::Refused)?;
        home.write(path, text, message, over).await
    }

    /// What was done to the pages on each day of the time zone `zone`, the
    /// oldest first. A node that reads the brain itself lists only the
    /// days pages were worked on, as they are in UTC.
    pub async fn days(&self, zone: &str) -> Result<DaysListed, Error> {
        self.home().await?.days(zone).await
    }

    /// What came of the pages in `span`; with `page`, of that one, with its
    /// text at the two ends. A home that cannot tell yet refuses it as
    /// [`server::OLDER`].
    pub async fn span(&self, span: DaySpan, page: Option<String>) -> Result<SpanShown, Error> {
        self.home().await?.span(span, page).await
    }

    /// What the changes in `span` add up to, as the user's own coding agent
    /// writes it. The agent works for as long as this call is kept.
    pub async fn sum_up(&self, span: DaySpan) -> Result<SpanSummed, Error> {
        self.home().await?.sum_up(span).await
    }

    /// What became of the pages that were in the inbox, the last first.
    pub async fn filed(&self) -> Result<FiledListed, Error> {
        self.home().await?.filed().await
    }

    // ---- Where it is.

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Home>> {
        self.home.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn known(&self) -> Option<Home> {
        self.lock().clone()
    }

    async fn home(&self) -> Result<Home, Error> {
        match self.known() {
            Some(home) => Ok(home),
            None => self.find().await,
        }
    }

    /// The first of its places that Ahjo Brain serves, else that a node does.
    /// All are asked at once, and none is waited for that comes after it.
    /// A server it was found at before and that is away is waited for: what
    /// else answers may be another brain, such as the one it was moved from.
    async fn find(&self) -> Result<Home, Error> {
        let last = self.known().filter(|last| last.brain.is_some());
        let asked = self
            .places
            .iter()
            .map(|place| async move { (place, Home::at(place).await) });
        let mut asked: FuturesOrdered<_> = asked.collect();
        let (mut found, mut away) = (None, None);
        while let Some((place, said)) = asked.next().await {
            let is_last = last.as_ref().is_some_and(|last| last.url == *place);
            match said {
                Ok(Some(home)) if home.brain.is_some() => {
                    found = Some(home);
                    break;
                }
                Ok(Some(home)) => found = found.or(Some(home)),
                Ok(None) => {}
                Err(error) if is_last || !is_away(&error) => return Err(error),
                Err(error) => away = Some(error),
            }
        }
        if let Some(home) = found {
            *self.lock() = Some(home.clone());
            return Ok(home);
        }
        Err(away.unwrap_or_else(|| {
            let why = format!("no brain is served at {}", self.places.join(" or "));
            Error::new("no_brain", why)
        }))
    }
}

/// `url`, and where the machine that serves it would serve its Ahjo Brain.
fn beside(url: &str) -> [String; 2] {
    let url = url.trim_end_matches('/');
    [url.to_owned(), format!("http://{}:{PORT}", host(url))]
}

impl Home {
    /// What serves a brain at `url`. None when what answers there does not.
    async fn at(url: &str) -> Result<Option<Home>, Error> {
        let brain = match ahjo::BRAIN.greet(url).await {
            Ok(said) => Some(said),
            Err(error) if error.code == server::NOT_ONE => {
                if !before::is_node(url).await? {
                    return Ok(None);
                }
                None
            }
            Err(error) => return Err(error),
        };
        Ok(Some(Home {
            url: url.to_owned(),
            brain,
        }))
    }

    async fn synced(&self, after: PageMark) -> Result<PagesSynced, Error> {
        match &self.brain {
            Some(said) => ahjo::At(&self.url, said).synced(after).await,
            None => before::synced(&self.url, after).await,
        }
    }

    async fn pushes(&self) -> Result<Pushes, Error> {
        match &self.brain {
            Some(said) => ahjo::At(&self.url, said).pushes().await,
            None => Ok(Pushes::Untold),
        }
    }

    async fn search(&self, words: &str) -> Result<Vec<Hit>, Error> {
        match &self.brain {
            Some(said) => ahjo::At(&self.url, said).search(words).await,
            None => before::search(&self.url, words).await,
        }
    }

    async fn show(&self, path: &str) -> Result<Shown, Error> {
        match &self.brain {
            Some(said) => ahjo::At(&self.url, said).show(path).await,
            None => before::show(&self.url, path).await,
        }
    }

    async fn write(
        &self,
        path: &str,
        text: &str,
        message: &str,
        over: Over,
    ) -> Result<Written, NotWritten> {
        match &self.brain {
            Some(said) => {
                let at = ahjo::At(&self.url, said);
                at.write(path, text, message, over).await
            }
            None => before::write(&self.url, path, text, message, over).await,
        }
    }

    async fn days(&self, zone: &str) -> Result<DaysListed, Error> {
        match &self.brain {
            Some(said) => ahjo::At(&self.url, said).days(zone).await,
            None => before::days(&self.url).await,
        }
    }

    async fn span(&self, span: DaySpan, page: Option<String>) -> Result<SpanShown, Error> {
        match &self.brain {
            Some(said) => ahjo::At(&self.url, said).span(span, page).await,
            None => Err(before::no_spans(&self.url)),
        }
    }

    async fn sum_up(&self, span: DaySpan) -> Result<SpanSummed, Error> {
        match &self.brain {
            Some(said) => ahjo::At(&self.url, said).sum_up(span).await,
            None => Err(before::no_spans(&self.url)),
        }
    }

    async fn filed(&self) -> Result<FiledListed, Error> {
        match &self.brain {
            Some(said) => ahjo::At(&self.url, said).filed().await,
            None => before::filed(&self.url).await,
        }
    }
}

#[cfg(test)]
pub mod made;
#[cfg(test)]
mod tests;
