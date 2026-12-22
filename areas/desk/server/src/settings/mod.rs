//! The desks one server holds, and which one a command means.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ahjo_core::Error;
use ahjo_desk_contract::{Ask, DeskLine, Round};
use ahjo_desk_engine::{About, Desk, Jobs};
use ahjo_node_kit::Config;
use ahjo_node_kit::checkout;
use serde::Deserialize;

use crate::browser::TAKEN;
use crate::check::Checks;
use crate::job::JobChecker;

mod world;

use world::WorldSection;

/// The area's section of the instance's file.
#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub user: String,
    pub url: Option<String>,
    /// Where copies of what was shown are kept; else in the data folder.
    pub media: Option<PathBuf>,
    pub check: Checks,
    pub backup: Option<BackupSection>,
    desks: BTreeMap<String, DeskSection>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct DeskSection {
    name: Option<String>,
    prefix: String,
    first: Option<i64>,
    repo: Option<PathBuf>,
    sources: Vec<PathBuf>,
    work: Option<PathBuf>,
    stores: BTreeMap<String, PathBuf>,
    hands: Option<Hands>,
    world: Option<WorldSection>,
    brain: Option<BrainSection>,
    slice: Option<String>,
    theme: Option<PathBuf>,
    unlisted: bool,
    not_for_chats: bool,
}

/// The backups somebody makes with `desk backup`, as from a timer.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupSection {
    pub folder: PathBuf,
    /// How old the last one may be.
    #[serde(default = "two_days")]
    pub hours: u32,
}

fn two_days() -> u32 {
    48
}

/// Where a desk's answered asks are kept as a brain's pages.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrainSection {
    /// In the brain.
    pub folder: String,
    #[serde(default)]
    facets: Vec<String>,
    #[serde(default)]
    fields: BTreeMap<String, serde_json::Value>,
    /// A file of regular expressions: what they match is left out.
    pub redact: Option<PathBuf>,
    /// The folder of a brain that is not an Ahjo Brain, and what commits
    /// there; else the Ahjo Brain this desk is connected to.
    pub root: Option<PathBuf>,
    #[serde(default = "brain_commit")]
    pub commit: Vec<String>,
    /// No chat reads this brain, so asks kept from chats have pages in it.
    #[serde(default)]
    not_for_chats: bool,
}

impl BrainSection {
    /// Where in the brain the page of the ask `id` is.
    pub fn page_of(&self, id: &str) -> String {
        let folder = self.folder.trim_end_matches('/');
        let last = folder.rsplit('/').next().unwrap_or(folder);
        format!("{folder}/desk-{last}-{}.md", id.to_lowercase())
    }
}

fn brain_commit() -> Vec<String> {
    ["brain", "commit"].map(str::to_owned).into()
}

/// How a desk takes hands jobs.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Hands {
    check: Vec<String>,
    files: Option<String>,
    guide: Option<String>,
}

impl DeskSection {
    /// Whether its project has issues in Beads. A repo that is not there,
    /// as on a drive that is not, is taken to: that is then said.
    fn tells_beads(&self) -> bool {
        let has_store = |repo: &PathBuf| !repo.is_dir() || repo.join(".beads").exists();
        !self.stores.is_empty() || self.repo.as_ref().is_some_and(has_store)
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            user: "User".into(),
            url: None,
            media: None,
            check: Checks::default(),
            backup: None,
            desks: BTreeMap::new(),
        }
    }
}

impl Settings {
    pub fn read(config: &Config) -> Result<Settings, Error> {
        let mut settings: Settings = config.section(crate::SECTION)?;
        if settings.desks.is_empty() {
            let only = DeskSection {
                prefix: "Q".into(),
                name: Some("Desk".into()),
                ..DeskSection::default()
            };
            settings.desks.insert("desk".into(), only);
        }
        let bad = |message: String| Err(Error::new("bad_config", message));
        if settings.user.trim().is_empty() {
            return bad("[desk] user is the user's name, not empty".into());
        }
        settings.media = settings.media.as_deref().map(|media| config.path(media));
        if let Some(backup) = &mut settings.backup {
            backup.folder = config.path(&backup.folder);
        }
        for (key, desk) in &mut settings.desks {
            let is_plain = |c: char| c.is_ascii_alphanumeric() || "-_".contains(c);
            if key.is_empty() || !key.chars().all(is_plain) || TAKEN.contains(&key.as_str()) {
                return bad(format!(
                    "{key:?} cannot be a desk's key, which is in its address: use letters, \
                     digits, - and _, and none of {}",
                    TAKEN.join(", ")
                ));
            }
            if desk.prefix.is_empty() || !desk.prefix.bytes().all(|b| b.is_ascii_uppercase()) {
                return bad(format!(
                    "desk {key}'s prefix is capital letters, such as L, not {:?}",
                    desk.prefix
                ));
            }
            if desk.first.is_some_and(|first| first < 1) {
                return bad(format!("desk {key}'s first number is 1 or more"));
            }
            desk.repo = desk.repo.as_deref().map(|repo| config.path(repo));
            desk.work = desk.work.as_deref().map(|work| config.path(work));
            desk.theme = desk.theme.as_deref().map(|theme| config.path(theme));
            for store in desk.stores.values_mut() {
                *store = config.path(store);
            }
            if let Some(hands) = &desk.hands {
                if hands.check.first().is_none_or(String::is_empty) {
                    return bad(format!(
                        "desk {key}'s hands.check is the program that checks a job, and what it \
                         is given"
                    ));
                }
                if desk.work.is_none() {
                    return bad(format!(
                        "desk {key} takes hands jobs, whose folders are in its work folder: set \
                         work"
                    ));
                }
            }
            let is_told = |brain: &BrainSection| !brain.not_for_chats;
            if desk.not_for_chats && desk.brain.as_ref().is_some_and(is_told) {
                return bad(format!(
                    "desk {key} is kept from chats, and they read the brain its pages would be \
                     in: leave brain out, or set brain.not_for_chats = true if no chat reads \
                     that brain"
                ));
            }
            if let Some(brain) = &mut desk.brain {
                brain.redact = brain.redact.as_deref().map(|file| config.path(file));
                brain.root = brain.root.as_deref().map(|root| config.path(root));
                crate::deliver::check(brain)
                    .map_err(|why| Error::new("bad_config", format!("desk {key}'s {why}")))?;
            }
            if let Some(world) = &desk.world {
                let world = world.world();
                world.map_err(|why| {
                    Error::new("bad_config", format!("desk {key}'s world: {why}"))
                })?;
            }
            let sources = (desk.sources.iter()).map(|file| match &desk.repo {
                Some(repo) => repo.join(file),
                None => config.path(file),
            });
            settings.check.desks.insert(key.clone(), sources.collect());
        }
        settings.check.ready(config)?;
        Ok(settings)
    }

    pub(crate) fn desks(&self) -> Vec<Desk> {
        (self.desks.iter())
            .map(|(key, desk)| Desk {
                key: key.clone(),
                name: desk.name.clone().unwrap_or_else(|| key.clone()),
                prefix: desk.prefix.clone(),
                first: desk.first.unwrap_or(1),
                jobs: desk.hands.as_ref().map(|hands| Jobs {
                    work: desk.work.clone().unwrap_or_default(),
                    files: hands.files.clone(),
                    guide: hands.guide.clone(),
                }),
                tells_beads: desk.tells_beads(),
                tells_brain: desk.brain.is_some(),
                brain_not_for_chats: (desk.brain.as_ref()).is_some_and(|brain| brain.not_for_chats),
                not_for_chats: desk.not_for_chats,
            })
            .collect()
    }

    /// These settings as a chat is to know them: a desk kept from chats is
    /// not in them, so whatever is said from them does not name it.
    pub(crate) fn for_chats(&self) -> Settings {
        let mut settings = self.clone();
        settings.desks.retain(|_, desk| !desk.not_for_chats);
        settings
    }

    pub(crate) fn tells_beads(&self, desk: &str) -> bool {
        self.desks.get(desk).is_some_and(DeskSection::tells_beads)
    }

    /// The folder whose Beads store holds `bead`: the one named for its
    /// prefix, else the desk's repo.
    pub(crate) fn store_of(&self, desk: &str, bead: &str) -> Option<PathBuf> {
        let desk = self.desks.get(desk)?;
        let is_its =
            |prefix: &str| (bead.strip_prefix(prefix)).is_some_and(|rest| rest.starts_with('-'));
        let named = (desk.stores.iter())
            .filter(|(prefix, _)| is_its(prefix))
            .max_by_key(|(prefix, _)| prefix.len());
        named
            .map(|(_, folder)| folder.clone())
            .or(desk.repo.clone())
    }

    /// The folder of a desk's theme.
    pub(crate) fn theme_of(&self, desk: &str) -> Option<&Path> {
        self.desks.get(desk)?.theme.as_deref()
    }

    /// A desk's painting for `place`: its work folder, and the file in it.
    pub(crate) fn painting_of(&self, desk: &str, place: &str) -> Option<(&Path, &Path)> {
        let desk = self.desks.get(desk)?;
        Some((desk.work.as_deref()?, desk.world.as_ref()?.painting(place)?))
    }

    /// The folder whose Beads hold a desk's project, and the epic its work is
    /// counted under.
    pub(crate) fn work_of(&self, desk: &str) -> Option<(PathBuf, Option<String>)> {
        let desk = self.desks.get(desk)?;
        Some((desk.repo.clone()?, desk.slice.clone()))
    }

    /// Where a desk's pages go, and what they say of it.
    pub(crate) fn brain_of(&self, desk: &str) -> Option<(&BrainSection, About)> {
        let (key, desk) = self.desks.get_key_value(desk)?;
        let brain = desk.brain.as_ref()?;
        let about = About {
            project: desk.name.clone().unwrap_or_else(|| key.clone()),
            user: self.user.clone(),
            facets: brain.facets.clone(),
            fields: brain.fields.clone(),
            not_for_chats: brain.not_for_chats,
        };
        Some((brain, about))
    }

    /// Where chats may still read what was answered before the last round of
    /// `ask` kept it from them; nowhere, unless that round is the first to.
    pub(crate) fn still_open(&self, desk: &str, ask: &Ask) -> Vec<String> {
        let is_kept = |round: &Round| round.posted.not_for_chats;
        let is_new = is_kept(&ask.now)
            && !ask.history.iter().any(is_kept)
            && ask.history.iter().any(|round| round.answer.is_some());
        let Some(its) = self.desks.get(desk).filter(|desk| !desk.not_for_chats) else {
            return Vec::new();
        };
        if !is_new {
            return Vec::new();
        }
        let page = its.brain.as_ref().filter(|brain| !brain.not_for_chats);
        let page = page.map(|brain| {
            let page = brain.page_of(&ask.id);
            let file = brain.root.as_ref().map(|root| root.join(&page));
            let shown = file.map_or(page, |file| file.display().to_string());
            format!("the brain page {shown}")
        });
        let told = its.tells_beads();
        let told = told.then(|| format!("the comments on the Bead {}", ask.bead));
        page.into_iter().chain(told).collect()
    }

    /// The check of a desk's hands jobs, which runs in its repo.
    pub(crate) fn job_checker(&self, desk: &str) -> Option<JobChecker> {
        let desk = self.desks.get(desk)?;
        Some(JobChecker {
            command: desk.hands.as_ref()?.check.clone(),
            within: desk.repo.clone().or(desk.work.clone())?,
        })
    }

    /// The desks to name: those listed, or the one called `named`.
    pub(crate) fn listed(&self, named: Option<&str>) -> Result<Vec<DeskLine>, Error> {
        let named = named.map(|named| self.meant(Some(named))).transpose()?;
        let line = |(key, desk): (&String, &DeskSection)| DeskLine {
            key: key.clone(),
            name: desk.name.clone().unwrap_or_else(|| key.clone()),
            prefix: desk.prefix.clone(),
            repo: desk.repo.as_ref().map(|repo| repo.display().to_string()),
            world: desk.world.as_ref().and_then(|world| world.world().ok()),
        };
        let is_wanted = |(key, desk): &(&String, &DeskSection)| match named {
            Some(named) => *key == named,
            None => !desk.unlisted,
        };
        Ok(self.desks.iter().filter(is_wanted).map(line).collect())
    }

    /// The desks to say there are, to one who named none of them.
    fn known(&self) -> String {
        let listed = self.desks.iter().filter(|(_, desk)| !desk.unlisted);
        let keys: Vec<&str> = listed.map(|(key, _)| key.as_str()).collect();
        keys.join(", ")
    }

    /// The desk called `named`, else the only one.
    pub fn meant(&self, named: Option<&str>) -> Result<&str, Error> {
        match named {
            Some(named) => match self.desks.get_key_value(named) {
                Some((key, _)) => Ok(key),
                None => Err(Error::new(
                    "unknown_desk",
                    format!("Unknown desk project '{named}'; known: {}", self.known()),
                )),
            },
            None if self.desks.len() > 1 => Err(Error::new(
                "which_desk",
                format!("Name a desk: {}", self.known()),
            )),
            None => (self.desks.keys().next())
                .map(String::as_str)
                .ok_or_else(|| Error::new("unknown_desk", "There is no desk")),
        }
    }

    /// The desk called `named`; else the one `folder` is of; else the only
    /// one, if it names no folder.
    pub fn meant_in(&self, named: Option<&str>, folder: &Path) -> Result<&str, Error> {
        if named.is_some() {
            return self.meant(named);
        }
        let folder = real(folder);
        // A Git worktree may be anywhere, and is its main checkout's project.
        let places = [checkout::in_main(&folder), Some(folder.clone())];
        let found = (places.iter().flatten()).find_map(|place| self.holding(place));
        let has_folders =
            (self.desks.values()).any(|desk| desk.repo.is_some() || desk.work.is_some());
        match found {
            Some(key) => Ok(key),
            None if !has_folders => self.meant(None),
            None => Err(Error::new(
                "which_desk",
                format!(
                    "No desk project for {}; run inside a project or pass --project ({})",
                    folder.display(),
                    self.known()
                ),
            )),
        }
    }

    /// The desk whose repo or work folder holds `place`, the deepest if
    /// several do. A repo does not hold a project inside it that has issues
    /// of its own, in a store (`.beads`): that one asks on the desk that
    /// names its store, if one does.
    fn holding(&self, place: &Path) -> Option<&str> {
        let store = place.ancestors().find(|dir| dir.join(".beads").is_dir());
        let holds = |root: &Path, is_repo: bool| {
            let is_anothers = store.is_some_and(|store| store != root && store.starts_with(root));
            place.starts_with(root) && !(is_repo && is_anothers)
        };
        let deepest = (self.desks.iter())
            .flat_map(|(key, desk)| {
                let repo = desk.repo.as_deref().map(|repo| (key, real(repo), true));
                let work = desk.work.as_deref().map(|work| (key, real(work), false));
                repo.into_iter().chain(work)
            })
            .filter(|(_, root, is_repo)| holds(root, *is_repo))
            .max_by_key(|(_, root, _)| root.components().count());
        if let Some((key, ..)) = deepest {
            return Some(key);
        }
        let store = store?;
        let mut naming = (self.desks.iter())
            .filter(|(_, desk)| desk.stores.values().any(|named| real(named) == store));
        match (naming.next(), naming.next()) {
            (Some((key, _)), None) => Some(key),
            _ => None,
        }
    }
}

/// `path` with links resolved, where it is there.
fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(dir: &Path, text: &str) -> Result<Settings, Error> {
        Settings::read(&Config::parse(text, dir.to_owned()).unwrap())
    }

    #[test]
    fn a_folder_means_the_desk_of_the_nearest_repo_around_it() {
        let dir = tempfile::tempdir().unwrap();
        let inner = dir.path().join("yard/boats/hull");
        std::fs::create_dir_all(&inner).unwrap();
        let desks = read(
            dir.path(),
            "[desk.desks.yard]\nprefix = \"Y\"\nrepo = \"yard\"\n\
             [desk.desks.boats]\nprefix = \"B\"\nrepo = \"yard/boats\"\n\
             [desk.desks.den]\nprefix = \"D\"\nunlisted = true\n",
        )
        .unwrap();
        for error in [
            desks.meant(None),
            desks.meant(Some("sea")),
            desks.meant_in(None, dir.path()),
        ] {
            let said = error.unwrap_err().message;
            assert!(
                said.contains("boats, yard") && !said.contains("den"),
                "{said}"
            );
        }
        assert_eq!(desks.meant(Some("den")).unwrap(), "den");
        assert_eq!(desks.meant_in(None, &inner).unwrap(), "boats");
        assert_eq!(
            desks.meant_in(None, &dir.path().join("yard")).unwrap(),
            "yard"
        );
        assert_eq!(desks.meant_in(Some("yard"), &inner).unwrap(), "yard");
        assert_eq!(
            desks.meant_in(None, dir.path()).unwrap_err().code,
            "which_desk"
        );
        assert_eq!(
            desks.meant_in(Some("sea"), &inner).unwrap_err().code,
            "unknown_desk"
        );
    }

    #[test]
    fn a_file_without_desks_has_one_and_a_mistake_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let plain = read(dir.path(), "").unwrap();
        assert_eq!(plain.meant_in(None, dir.path()).unwrap(), "desk");
        let kept = |brain: &str| {
            let desk = "[desk.desks.lamps]\nprefix = \"L\"\nnot_for_chats = true\n";
            read(
                dir.path(),
                &format!("{desk}brain = {{ folder = \"a\"{brain} }}\n"),
            )
        };
        assert!(kept(", not_for_chats = true").is_ok());
        for brain in ["", ", not_for_chats = false", ", root = \"notes\""] {
            let why = kept(brain).unwrap_err().message;
            assert!(why.contains("brain.not_for_chats = true"), "{why}");
        }
        for wrong in [
            "[desk.desks.lamps]\nprefix = \"L1\"\n",
            "[desk.desks.lamps]\nprefix = \"L\"\nfirst = 0\n",
            "[desk.desks.lamps]\nprefix = \"L\"\nunlisted = \"no\"\n",
            "[desk.desks.lamps]\nprefix = \"L\"\nnot_for_chats = 1\n",
            "[desk.desks.lamps]\nprefix = \"L\"\nhands = { check = [\"check\"] }\n",
            "[desk.desks.lamps]\nprefix = \"L\"\nwork = \"w\"\nhands = { check = [] }\n",
            "[desk.desks.api]\nprefix = \"L\"\n",
            "[desk.desks.\"a/b\"]\nprefix = \"L\"\n",
            "[desk]\nuser = \" \"\n",
            "[desk]\nusr = \"Robin\"\n",
        ] {
            assert!(read(dir.path(), wrong).is_err(), "{wrong}");
        }
    }
}
