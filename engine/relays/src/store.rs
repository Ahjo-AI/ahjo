//! The relay state directory of a node, and its agents beside it:
//!
//! ```text
//! <node>/relays/relays/<slug>.relay.toml
//!               comments/<slug>.comments.toml
//!               layout/<slug>.layout.toml
//! <node>/agents/<id>.toml
//! ```
//!
//! Any of these directories and files may be a symlink, for example to a
//! relay kept in a repository. One file that cannot be read never hides the
//! rest: it is listed as broken, with the reason.

use ahjo_relay_model::{Comments, Layout, Relay, RelayListing};
use std::path::{Path, PathBuf};

use crate::Error;
use crate::SavedAgentStore;
use crate::links::{list_names, read_definition};
use crate::stored_upgrade::NotUpgraded;

const RELAY_SUFFIX: &str = ".relay.toml";

#[derive(Clone, Debug)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn new(root: impl Into<PathBuf>) -> Store {
        Store { root: root.into() }
    }

    /// Where a node keeps its relays and runs: `relays` in the node's own
    /// folder, the one place every area reads it from.
    pub fn root_in(node_dir: &Path) -> PathBuf {
        node_dir.join("relays")
    }

    /// Moves the relay folder and agents an older Ahjo left in the node's
    /// folder into place, before an area reads them (`state_upgrade`), and
    /// brings the agents to their current shape. Every area that reads
    /// agents calls it as it starts.
    pub fn upgrade_agents_in(node_dir: &Path) -> Result<(), Error> {
        crate::state_upgrade::upgrade(node_dir)?;
        Store::new(Self::root_in(node_dir)).saved_agents().upgrade()
    }

    /// [`Store::upgrade_agents_in`], then brings every stored relay,
    /// layout and comments file to the current schema (`stored_upgrade`),
    /// once per start of `build` (the node's version, which names its
    /// commit): the relays area calls it. Answers the files that would not
    /// upgrade.
    pub fn upgrade_in(node_dir: &Path, build: &str) -> Result<Vec<NotUpgraded>, Error> {
        // A relay's upgrade reads its seats' agents in their own shape.
        Self::upgrade_agents_in(node_dir)?;
        Ok(crate::stored_upgrade::upgrade(
            &Store::new(Self::root_in(node_dir)),
            build,
        ))
    }

    /// Which file or folder of `node_dir` kept [`Store::upgrade_in`] or the
    /// coordinator from opening, and why, for the user and for a chat
    /// (`unopened`).
    pub fn unopened_in(node_dir: &Path, error: &Error) -> String {
        crate::unopened::said(node_dir, error)
    }

    /// Whether that error is of a kind that passes by itself, such as too
    /// many open files, so that opening again may work.
    pub fn passes(error: &Error) -> bool {
        crate::unopened::passes(error)
    }

    /// Puts back the old copy of every stored file the running build's
    /// starts upgraded, for the build before it, which `ahjo upgrade`
    /// returns to when the new one fails. Answers the files put back; a
    /// file changed since its upgrade stays, and the error names it.
    pub fn put_back_upgrades_in(node_dir: &Path) -> Result<Vec<PathBuf>, Error> {
        crate::stored_upgrade::put_back(&Self::root_in(node_dir))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The agents, in `agents` beside this folder.
    pub fn saved_agents(&self) -> SavedAgentStore {
        SavedAgentStore::new(beside(&self.root, "agents"))
    }

    /// Every relay file by slug, the unreadable ones marked broken.
    pub fn list_relays(&self) -> Result<Vec<RelayListing>, Error> {
        self.listings(|_, relay| ahjo_relay_model::flow::shape(relay))
    }

    /// [`Self::list_relays`], each board's shape with the places its user
    /// gave its cards. A layout that cannot be read is said where the board
    /// is opened; here its board has no places.
    pub fn list_boards(&self) -> Result<Vec<RelayListing>, Error> {
        self.listings(|slug, relay| {
            let layout = crate::links::read_definition(&self.layout_path(slug))
                .ok()
                .and_then(|raw| ahjo_relay_model::Layout::parse(&raw).ok());
            ahjo_relay_model::flow::shape_placed(relay, layout.as_ref())
        })
    }

    pub(crate) fn layout_path(&self, slug: &str) -> PathBuf {
        self.root.join("layout").join(format!("{slug}.layout.toml"))
    }

    fn listings(
        &self,
        shape: impl Fn(&str, &Relay) -> Option<ahjo_relay_model::flow::BoardShape>,
    ) -> Result<Vec<RelayListing>, Error> {
        let names = list_names(&self.root.join("relays"), RELAY_SUFFIX)?;
        Ok(names
            .into_iter()
            .map(|slug| match self.read_relay(&slug) {
                Ok(relay) => RelayListing {
                    shape: shape(&slug, &relay),
                    steps: relay.steps.len(),
                    id: relay.id,
                    title: relay.title,
                    rev: Some(relay.rev),
                    broken: None,
                    slug,
                },
                Err(err) => RelayListing {
                    slug,
                    id: String::new(),
                    title: String::new(),
                    rev: None,
                    shape: None,
                    steps: 0,
                    broken: Some(if err.code == "broken_link" {
                        err.message
                    } else {
                        format!("{}: {}", err.code, err.message)
                    }),
                },
            })
            .collect())
    }

    pub fn read_relay(&self, slug: &str) -> Result<Relay, Error> {
        Relay::parse(&self.read_named("relays", slug, RELAY_SUFFIX)?)
    }

    /// The slug of the one relay whose slug or id is `selector`.
    pub fn resolve(&self, selector: &str) -> Result<String, Error> {
        check_slug(selector)?;
        let listings = self.list_relays()?;
        let matches: Vec<_> = (listings.iter())
            .filter(|listing| {
                listing.slug == selector || (!listing.id.is_empty() && listing.id == selector)
            })
            .collect();
        match matches.as_slice() {
            [listing] => Ok(listing.slug.clone()),
            [] => Err(Error::new(
                "not_found",
                format!("no relay {selector:?}; ahjo relay list shows them"),
            )),
            many => Err(Error::new(
                "ambiguous_selector",
                format!("relay {selector:?} matched {} relays", many.len()),
            )),
        }
    }

    /// A relay's comments; empty when it has none, or when its comments
    /// belong to a relay of another id.
    pub fn read_comments(&self, slug: &str) -> Result<Comments, Error> {
        let relay = self.read_relay(slug)?;
        match self.read_named("comments", slug, ".comments.toml") {
            Err(error) if error.code == "not_found" => Ok(Comments::empty(&relay.id)),
            Err(err) => Err(err),
            Ok(text) => {
                let comments = Comments::parse(&text)?;
                Ok(if comments.relay_id == relay.id {
                    comments
                } else {
                    Comments::empty(&relay.id)
                })
            }
        }
    }

    /// Where a relay's comments are kept.
    pub(crate) fn comments_path(&self, slug: &str) -> PathBuf {
        self.root
            .join("comments")
            .join(format!("{slug}.comments.toml"))
    }

    /// A relay's layout, or `None` when it has not been laid out.
    pub fn read_layout(&self, slug: &str) -> Result<Option<Layout>, Error> {
        match self.read_named("layout", slug, ".layout.toml") {
            Err(error) if error.code == "not_found" => Ok(None),
            Err(err) => Err(err),
            Ok(text) => Layout::parse(&text).map(Some),
        }
    }

    fn read_named(&self, dir: &str, slug: &str, suffix: &str) -> Result<String, Error> {
        check_slug(slug)?;
        read_definition(&self.root.join(dir).join(format!("{slug}{suffix}")))
    }
}

/// The folder `name` beside `dir`, in the same parent: a node's relays and
/// agents stand side by side in its folder.
pub(crate) fn beside(dir: &Path, name: &str) -> PathBuf {
    dir.parent().unwrap_or(dir).join(name)
}

/// A slug names one file in its directory.
pub(crate) fn check_slug(slug: &str) -> Result<(), Error> {
    if slug.is_empty() || slug.contains(['/', '\\']) || slug.contains("..") || slug == "." {
        return Err(Error::new("invalid_name", format!("relay slug {slug:?}")));
    }
    Ok(())
}

pub(crate) fn home_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    (!home.is_empty()).then(|| PathBuf::from(home))
}
