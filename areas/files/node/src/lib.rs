//! Local files and resumable copies within this node's configured roots.
//!
//! Its `config.toml` section:
//!
//! ```toml
//! [files]
//! roots = ["~"]            # the folders it serves; the home folder by default
//! scratch = ["/tmp/claude-1000"]  # agents' working folders, served by path
//! drops = "/path"          # where attachments for sessions land
//! guards = ["/srv/ops/doc-guard/doc-guard"]
//! ```
//!
//! `scratch` folders are where agents keep working files whose paths they
//! print in a session (Claude Code's scratchpad is under `/tmp/claude-<uid>`).
//! A path under one opens as under a root, so a printed path clicked in a
//! terminal shows its file; the folder itself is in no tree, find or list
//! of what changed, and may be missing ([`roots`]). None by default.
//!
//! `guards` are programs asked before an agent's command (MCP, and the
//! `ahjo` command line, which speaks it) creates or replaces a path: a
//! write, a move's or copy's destination, a new folder. The app's own calls
//! are the user's and are not asked. None by default; each is an absolute
//! path, `~/` or one from the config's folder, and [`guard`] says what it
//! is given and how it answers.
mod access;
pub mod bridge;
pub mod diff;
pub mod disk;
pub mod error;
pub mod find;
pub mod guard;
mod identity;
mod images;
mod index;
mod place;
mod receive;
mod recent;
pub mod roots;
#[cfg(test)]
mod scratch;
pub mod status;

use ahjo_desk_contract::DeskFolders;
use ahjo_files_contract::OUTSIDE_ROOTS;
pub use ahjo_files_contract::{Listing, Matches, Progress, Root};
use ahjo_node_kit::events::Log;
pub use disk::version;
pub use error::FilesError;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Files on one node. The area integration supplies its roots and event log.
pub struct Files {
    node: String,
    events: Arc<Log>,
    roots: roots::Roots,
    home: Option<PathBuf>,
    jobs: bridge::Jobs,
    receiving: Mutex<()>,
    index: Arc<index::Index>,
    guards: guard::Guards,
    /// The Desk's folders while they are not known, else none.
    unknown: Mutex<Option<Arc<dyn DeskFolders>>>,
}

impl Files {
    pub fn new(node: String, roots: &[PathBuf], home: Option<&Path>) -> io::Result<Self> {
        Ok(Self {
            node,
            events: Arc::default(),
            roots: roots::Roots::new(roots, home)?,
            home: home.map(Path::to_path_buf),
            jobs: Mutex::default(),
            receiving: Mutex::default(),
            index: Arc::default(),
            guards: guard::Guards::default(),
            unknown: Mutex::default(),
        })
    }

    /// Serves `folders` by path too, as scratch folders ([`roots`]).
    pub fn with_scratch(mut self, folders: Vec<PathBuf>) -> Self {
        self.roots = self.roots.with_scratch(folders);
        self
    }

    /// Never serves anything under `folders` ([`roots::Roots::withholding`]).
    pub fn withholding(mut self, folders: Vec<PathBuf>) -> Self {
        self.roots = self.roots.withholding(folders);
        self
    }

    /// Withholds `withheld` from chats, except `served`
    /// ([`roots::Roots::withholding_from_connectors`]).
    pub fn withholding_from_connectors(
        mut self,
        withheld: Vec<PathBuf>,
        served: Vec<PathBuf>,
    ) -> Result<Self, String> {
        self.roots = self.roots.withholding_from_connectors(withheld, served)?;
        Ok(self)
    }

    /// Withholds `path` from chats whatever the config serves them
    /// ([`roots::Roots::keeping_from_connectors`]).
    pub fn keeping_from_connectors(mut self, path: PathBuf) -> Self {
        self.roots = self.roots.keeping_from_connectors(path);
        self
    }

    /// Withholds the Desk's `folders` from chats too, and every file until
    /// they are known ([`Files::check_known`]).
    pub fn keeping_the_desks(self, folders: Arc<dyn DeskFolders>) -> Self {
        *self.unknown.lock().unwrap() = Some(folders);
        self
    }

    /// Refuses a chat's call while the Desk's folders are not known: any
    /// file may be the Desk's then. Why is told on the user's machine, as
    /// it may quote the Desk's settings.
    fn check_known(&self) -> Result<(), ahjo_core::Error> {
        if !ahjo_node_kit::mcp::through_connectors() {
            return Ok(());
        }
        let mut unknown = self.unknown.lock().unwrap();
        let Some(desk) = unknown.as_ref() else {
            return Ok(());
        };
        let Ok(folders) = desk.folders() else {
            let why = "A settings file of the Desk on the user's machine cannot be read, so no \
                       file is open to chats: ahjo area list there says which and why";
            return Err(ahjo_core::Error::new(OUTSIDE_ROOTS, why));
        };
        self.roots.keep_from_connectors(folders);
        *unknown = None;
        Ok(())
    }

    /// Whether the current call is shown `path` in a listing, a find or a
    /// repository's changes: what is withheld from a chat it is not. Every
    /// listing the Files methods give passes through here; reading,
    /// writing and opening are refused in [`roots::Roots::contains`], and
    /// what changed recently is filtered before it is summed up
    /// (`index::newest`).
    fn shown(&self, path: &Path) -> bool {
        !self.roots.withheld_from_connectors(path)
    }

    /// Refuses a chat's move or delete of a folder that holds something
    /// withheld from it, which would carry that out of the withheld path.
    fn movable(&self, path: &str) -> Result<(), FilesError> {
        let path = self.roots.local(path);
        match self
            .roots
            .holds_withheld_from_connectors(Path::new(path.as_ref()))
        {
            true => Err(FilesError::Outside),
            false => Ok(()),
        }
    }

    /// The programs asked before an agent's command writes a path.
    pub fn with_guards(mut self, programs: Vec<PathBuf>) -> Self {
        self.guards = guard::Guards::new(programs);
        self
    }

    pub fn with_events(mut self, events: Arc<Log>) -> Self {
        self.events = events;
        self
    }

    pub fn roots(&self) -> Vec<Root> {
        self.roots.list()
    }
    pub fn list(&self, path: &str) -> Result<Listing, FilesError> {
        let mut listing = disk::list(&self.roots, path)?;
        let folder = PathBuf::from(&listing.path);
        listing
            .entries
            .retain(|e| self.shown(&folder.join(&e.name)));
        Ok(listing)
    }
    pub fn read(&self, path: &str, limit: u64) -> Result<(Vec<u8>, String), FilesError> {
        let bytes = disk::read(&self.roots, path, limit)?;
        let version = disk::version(&bytes);
        Ok((bytes, version))
    }
    pub fn save(&self, path: &str, bytes: &[u8], base: Option<&str>) -> Result<(), FilesError> {
        disk::save(&self.roots, path, bytes, base)
    }
    pub fn create(&self, path: &str, bytes: &[u8]) -> Result<(), FilesError> {
        disk::upload(&self.roots, path, bytes)
    }
    pub fn create_folder(&self, path: &str) -> Result<(), FilesError> {
        disk::create_folder(&self.roots, path)
    }
    pub fn rename(&self, from: &str, to: &str) -> Result<(), FilesError> {
        self.movable(from)?;
        disk::rename(&self.roots, from, to)
    }
    /// The PNG, JPEG and WebP images under `folder`, newest first.
    pub fn images(
        &self,
        folder: &str,
        limit: Option<usize>,
    ) -> Result<ahjo_files_contract::commands::FileImages, ahjo_core::Error> {
        let mut found = images::list(&self.roots, &self.node, folder, limit)?;
        let root = PathBuf::from(&found.folder);
        found.images.retain(|i| self.shown(&root.join(&i.path)));
        Ok(found)
    }
    /// One image from `folder`, by its path from there, checked and whole.
    pub fn image(
        &self,
        folder: &str,
        path: &str,
    ) -> Result<ahjo_files_contract::commands::FileImage, ahjo_core::Error> {
        images::read(&self.roots, &self.node, folder, path)
    }
    pub fn delete(&self, path: &str) -> Result<(), FilesError> {
        self.movable(path)?;
        disk::delete(&self.roots, path)
    }
    /// Files and folders under `path` by their path from it.
    pub fn find(&self, path: &str, query: &str) -> Result<Matches, FilesError> {
        let mut found = find::search(&self.roots, path, query)?;
        found.matches.retain(|m| self.shown(Path::new(&m.path)));
        Ok(found)
    }
    /// Lines holding `query` under `path`, in path order, from after
    /// `cursor`; and the cursor to go on from when more may follow. Best
    /// effort: a file changed between pages is read as it is then.
    pub fn find_text(
        &self,
        path: &str,
        query: &str,
        cursor: Option<&str>,
    ) -> Result<(Matches, Option<String>), ahjo_core::Error> {
        let after = cursor
            .map(|cursor| {
                find::After::parse(cursor).ok_or_else(|| {
                    ahjo_core::Error::new(
                        "bad_request",
                        "cursor is not one a search gave: pass its next_cursor as it is",
                    )
                })
            })
            .transpose()?;
        let (mut found, next) = find::search_text(&self.roots, path, query, after.as_ref())?;
        found.matches.retain(|m| self.shown(Path::new(&m.path)));
        Ok((found, next.map(|after| after.cursor())))
    }
    /// Files under every root by the words of `query` in their path. A
    /// query that is itself a path (absolute, or from `~`) answers the file
    /// it names, or the files it could go on to name. `near` is the folder
    /// the asker stands in: its files come first, and it is covered even
    /// where the roots' walk leaves it out. With `beside`, only its files
    /// are answered, at once: nothing waits for a walk of the roots.
    pub fn locate(&self, query: &str, near: Option<&str>, beside: bool) -> Matches {
        let mut found = self.located(query, near, beside);
        found.matches.retain(|m| self.shown(Path::new(&m.path)));
        found
    }

    fn located(&self, query: &str, near: Option<&str>, beside: bool) -> Matches {
        if let Some(named) = find::named(&self.roots, self.home.as_deref(), query) {
            return named;
        }
        let near = near
            .and_then(|folder| self.roots.existing(folder).ok())
            .filter(|folder| folder.is_dir());
        match (beside, near.as_deref()) {
            (true, Some(folder)) => {
                (self.index).find_beside(&self.roots, query, folder, |p| self.shown(p))
            }
            (true, None) => Matches {
                matches: vec![],
                truncated: false,
            },
            (false, near) => (self.index).find(&self.roots, query, near, |p| self.shown(p)),
        }
    }
    /// The files changed most recently under the roots, or with a folder
    /// the files changed most recently under it, each as itself.
    pub fn recent(&self, under: Option<&str>) -> Result<ahjo_files_contract::Recent, FilesError> {
        let mut files = match under {
            Some(folder) => {
                let folder = self.roots.existing(folder)?;
                if !folder.is_dir() {
                    return Err(FilesError::NotFolder);
                }
                self.index
                    .recent_under(&self.roots, &folder, index::RECENT + 1)
            }
            None => self.index.recent(&self.roots, index::RECENT + 1),
        };
        // Asked for one more than shown, to tell whether more changed.
        let truncated = files.len() > index::RECENT;
        files.truncate(index::RECENT);
        Ok(ahjo_files_contract::Recent { files, truncated })
    }
    pub fn stat(&self, paths: &[String]) -> Vec<Option<u64>> {
        disk::stat(&self.roots, paths)
    }
    /// The file's diff against HEAD; `whole` gives every line of the file,
    /// not only the changed parts.
    pub fn diff(&self, path: &str, whole: bool) -> Result<ahjo_files_contract::Diff, FilesError> {
        diff::read(&self.roots, path, whole)
    }
    pub fn status(&self, folder: &str) -> Result<ahjo_files_contract::RepoStatus, FilesError> {
        let mut status = status::read(&self.roots, folder)?;
        status.files.retain(|f| self.shown(Path::new(&f.path)));
        for file in &mut status.files {
            // Renamed out of a withheld folder: where it came from is not
            // shown.
            if file
                .renamed_from
                .as_ref()
                .is_some_and(|from| !self.shown(Path::new(from)))
            {
                file.renamed_from = None;
            }
        }
        Ok(status)
    }
    pub fn copy(
        self: &Arc<Self>,
        path: &str,
        target: &str,
        folder: &str,
    ) -> Result<String, FilesError> {
        let id = ahjo_node_kit::identity::new_id();
        bridge::start(
            self.clone(),
            bridge::Start {
                path: path.into(),
                target_node: target.into(),
                folder: folder.into(),
                id: id.clone(),
            },
        )?;
        Ok(id)
    }
    pub fn resume(self: &Arc<Self>, id: &str) -> Result<(), FilesError> {
        bridge::resume(self.clone(), id)
    }
    pub fn transfer(&self, id: &str) -> Option<Progress> {
        bridge::watch(self, id).map(|p| p.borrow().clone())
    }
}

mod commands;
mod routes;
pub use routes::{MAX_BYTES, routes};

use ahjo_node_kit::{Area, Built, Listing as AreaListing, Setup};
use serde::Deserialize;

pub const NAME: &str = "files";
pub const LISTING: AreaListing = AreaListing {
    name: NAME,
    kinds: &[],
    commands: ahjo_files_contract::commands::NAMES,
    build: &build,
};

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Section {
    roots: Option<Vec<PathBuf>>,
    scratch: Vec<PathBuf>,
    drops: Option<PathBuf>,
    guards: Vec<PathBuf>,
    /// Paths a chat through the connectors' door never reaches, though a
    /// root holds them (ahjo-insq).
    withheld_from_connectors: Vec<PathBuf>,
    /// Paths inside those that a chat reaches all the same.
    served_to_connectors: Vec<PathBuf>,
}

struct FilesArea {
    files: Arc<Files>,
    drops: Arc<ahjo_node_kit::drops::Drops>,
}

pub fn build(setup: &Setup) -> anyhow::Result<Built> {
    let section: Section = setup.config.section(NAME)?;
    let roots: Vec<PathBuf> = match section.roots {
        Some(roots) => roots.iter().map(|p| setup.config.path(p)).collect(),
        None => setup.home.iter().cloned().collect(),
    };
    let guards = section
        .guards
        .iter()
        .map(|p| setup.config.path(p))
        .collect();
    let scratch = section
        .scratch
        .iter()
        .map(|p| setup.config.path(p))
        .collect();
    let mut files = Files::new(setup.node.id.to_string(), &roots, setup.home.as_deref())?
        .with_scratch(scratch)
        // The apps the node hands out run on other machines.
        .withholding(setup.apps.iter().cloned().collect())
        .with_events(setup.events.clone())
        .with_guards(guards)
        .withholding_from_connectors(
            (section.withheld_from_connectors.iter())
                .map(|p| setup.config.withheld_path(p))
                .collect::<anyhow::Result<_>>()?,
            (section.served_to_connectors.iter())
                .map(|p| setup.config.path(p))
                .collect(),
        )
        .map_err(|error| anyhow::anyhow!("[files] {error}"))?;
    for kept in ahjo_node_kit::mcp::KEPT_FROM_CHATS {
        files = files.keeping_from_connectors(setup.dir.join(kept));
    }
    // A misspelled path withholds only the misspelled name; one made later
    // counts, so this is said, not refused.
    for missing in files.roots.withheld_from_connectors_missing() {
        eprintln!(
            "ahjo: [files] withheld_from_connectors {} is not there. It is withheld by that name \
             all the same; if the name is misspelled, what was meant is not withheld",
            missing.display()
        );
    }
    files.roots.name_unlooked();
    let dir = section
        .drops
        .map(|p| setup.config.path(&p))
        .unwrap_or_else(|| setup.dir.join("drops"));
    Built::then(move |provided| {
        let users = provided
            .get::<dyn ahjo_term::Sessions>()
            .map(|sessions| sessions.users())
            .unwrap_or_default();
        // None where the connectors have no Desk.
        let files = match provided.get::<dyn DeskFolders>() {
            Ok(desk) => files.keeping_the_desks(desk),
            Err(_) => files,
        };
        Ok(Arc::new(FilesArea {
            files: Arc::new(files),
            drops: Arc::new(ahjo_node_kit::drops::Drops::new(dir, users)),
        }) as Arc<dyn Area>)
    })
}

impl Area for FilesArea {
    fn routes(&self) -> axum::Router {
        routes::routes(self.files.clone(), self.drops.clone())
    }
    fn commands(&self) -> Vec<ahjo_node_kit::Command> {
        commands::commands(self.files.clone())
    }
}
