//! Where a brain's files are.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ahjo_brain_contract::pages::ANSWERING;
use ahjo_core::Error;
use ahjo_node_kit::Config;
use ahjo_node_kit::agent::Kind;
use jiff::civil::Time;
use serde::Deserialize;

/// The area's section of the instance's file.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Section {
    pages: Option<PathBuf>,
    sources: Option<PathBuf>,
    model: Option<PathBuf>,
    ask: Ask,
    gardener: Tending,
    backup: Backup,
}

/// What the brain knows of its backup, which is another program's.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Backup {
    take_out: Option<PathBuf>,
    succeeded: Option<PathBuf>,
}

/// How long the backup of the originals may go without a success.
const BACKED_UP_WITHIN: Duration = Duration::from_secs(48 * 60 * 60);

impl Backup {
    /// The file whose date is the backup's last success, if one is named.
    pub fn succeeded(config: &Config) -> Result<Option<PathBuf>, Error> {
        let set = config.section::<Section>(crate::SECTION)?.backup;
        Ok(set.succeeded.map(|named| config.path(&named)))
    }

    /// What is wrong when that was too long ago, and what to look at.
    pub fn fault(succeeded: &Path) -> Option<String> {
        let last = succeeded.metadata().and_then(|file| file.modified());
        let since = match last {
            Ok(last) if last.elapsed().unwrap_or_default() <= BACKED_UP_WITHIN => return None,
            Ok(last) => {
                let last = jiff::Zoned::try_from(last)
                    .map(|last| last.strftime("%Y-%m-%d %H:%M").to_string())
                    .unwrap_or_default();
                format!("has not succeeded since {last}")
            }
            Err(_) => "has no success on record".to_owned(),
        };
        Some(format!(
            "The backup of the originals {since}: newer originals may be only on this disk. Look \
             at the log of the program that makes the backup; each success of it dates {}",
            succeeded.display()
        ))
    }

    /// Where the user names that program.
    pub fn setting(config: &Config) -> String {
        format!(
            "take_out under [brain.backup] in {}",
            config.file().display()
        )
    }

    /// The program that takes a file out of the backup, if one is named.
    pub fn read(config: &Config) -> Result<Option<PathBuf>, Error> {
        let set = config.section::<Section>(crate::SECTION)?.backup;
        let Some(program) = set.take_out.map(|named| config.path(&named)) else {
            return Ok(None);
        };
        match program.is_file() {
            true => Ok(Some(program)),
            false => {
                let program = program.display();
                let message = format!(
                    "{} names {program}, which is no file",
                    Backup::setting(config)
                );
                Err(Error::new("bad_config", message))
            }
        }
    }
}

/// When the brain is tended, and by whom where that takes judgement.
#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Tending {
    at: Option<String>,
    /// The one that is installed when left out, Claude Code before Codex.
    pub agent: Option<Kind>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// How long it may take for one instruction.
    pub minutes: Option<u64>,
}

/// The longest that one instruction may take.
const MINUTES: u64 = 240;

impl Tending {
    /// The time of day comes with it, if there is one.
    pub fn read(config: &Config) -> Result<(Tending, Option<Time>), Error> {
        let set = config.section::<Section>(crate::SECTION)?.gardener;
        let bad = |message: String| Error::new("bad_config", message);
        if (set.minutes).is_some_and(|given| !(1..=MINUTES).contains(&given)) {
            return Err(bad(format!(
                "[brain.gardener] minutes is from 1 to {MINUTES}"
            )));
        }
        let time = set.at.as_ref().map(|at| {
            Time::strptime("%H:%M", at).map_err(|_| {
                bad(format!(
                    "[brain.gardener] at is a time such as 03:30, not {at}"
                ))
            })
        });
        let time = time.transpose()?;
        Ok((set, time))
    }
}

/// Who answers questions: the user's coding agent on this machine.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Ask {
    /// The one that is installed when left out, Claude Code before Codex. With
    /// both, Codex also answers while Claude Code's limit is used up, with its
    /// own model and effort.
    pub agent: Option<Kind>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// How long it may take.
    pub seconds: Option<u64>,
}

impl Ask {
    pub fn read(config: &Config) -> Result<Ask, Error> {
        let ask = config.section::<Section>(crate::SECTION)?.ask;
        let most = ANSWERING.as_secs();
        if ask
            .seconds
            .is_some_and(|given| !(1..=most).contains(&given))
        {
            let message = format!("[brain.ask] seconds is from 1 to {most}");
            return Err(Error::new("bad_config", message));
        }
        Ok(ask)
    }
}

/// The folder of what it searches by meaning with (`scripts/brain-model`).
const MODEL: &str = "brain-model";

/// The folders of one brain, on the machine it is on.
#[derive(Clone, Debug, PartialEq)]
pub struct Places {
    pub pages: PathBuf,
    pub sources: PathBuf,
    /// What is worked out from the pages. It may be deleted at any time.
    pub index: PathBuf,
    /// What it searches by meaning with.
    pub model: PathBuf,
    /// The file names the pages' folder, so a missing one is a mistake.
    is_named: bool,
}

impl Places {
    /// As `config` says, with the rest in the area's own folder `dir`.
    pub fn read(config: &Config, dir: &Path) -> Result<Places, Error> {
        let section: Section = config.section(crate::SECTION)?;
        let place = |named: &Option<PathBuf>, own: &str| match named {
            Some(named) => config.path(named),
            None => dir.join(own),
        };
        Ok(Places {
            pages: place(&section.pages, "pages"),
            sources: place(&section.sources, "sources"),
            index: dir.join("index"),
            model: match &section.model {
                Some(named) => config.path(named),
                None => model(),
            },
            is_named: section.pages.is_some(),
        })
    }

    pub(crate) fn of_engine(self) -> ahjo_brain_engine::Places {
        ahjo_brain_engine::Places {
            pages: self.pages,
            sources: self.sources,
            index: self.index,
            model: Some(self.model),
            policy: String::new(),
        }
    }

    /// Makes the folder of a brain that has none yet, with the Git
    /// repository its history is kept in.
    pub(crate) fn prepare(&self) -> Result<(), Error> {
        let pages = self.pages.display();
        if self.is_named && !self.pages.is_dir() {
            let message = format!("there is no folder {pages}, which [brain] pages names");
            return Err(Error::new("no_pages_folder", message));
        }
        if self.pages.is_dir() {
            return Ok(());
        }
        ahjo_brain_engine::make_repository(&self.pages)
            .map_err(|error| Error::new("no_pages_folder", format!("{pages}: {}", error.message)))
    }
}

/// Where an install puts the model, one for every brain of the machine; or
/// beside the program, where an unpacked release has it.
fn model() -> PathBuf {
    let named = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    let data = (named("XDG_DATA_HOME").map(PathBuf::from))
        .or_else(|| Some(PathBuf::from(named("HOME")?).join(".local/share")));
    let installed = data.map(|data| data.join("ahjo").join(MODEL));
    let program = std::env::current_exe().and_then(std::fs::canonicalize);
    let beside = (program.ok()).and_then(|file| Some(file.parent()?.join(MODEL)));
    (installed.iter().chain(&beside))
        .find(|folder| folder.is_dir())
        .or(installed.as_ref())
        .cloned()
        .unwrap_or_else(|| MODEL.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_look_for_the_server_where_it_listens() {
        assert_eq!(
            ahjo_brain_contract::pages::PORT,
            ahjo_node_kit::product::BRAIN.port
        );
    }

    #[test]
    fn a_folder_the_file_names_must_be_there_and_its_own_is_made() {
        let dir = tempfile::tempdir().unwrap();
        let read = |text: &str| {
            let config = Config::parse(text, dir.path().to_owned()).unwrap();
            Places::read(&config, &dir.path().join("data"))
        };
        let own = read("").unwrap();
        assert_eq!(own.pages, dir.path().join("data/pages"));
        own.prepare().unwrap();
        assert!(own.pages.join(".git").is_dir());
        // One that is there stays as it is, in Git or not.
        std::fs::remove_dir_all(own.pages.join(".git")).unwrap();
        own.prepare().unwrap();
        assert!(!own.pages.join(".git").exists());

        let named = read("[brain]\npages = \"notes\"\n").unwrap();
        assert_eq!(named.pages, dir.path().join("notes"));
        assert_eq!(named.prepare().unwrap_err().code, "no_pages_folder");
        assert!(!named.pages.exists());
        assert!(read("[brain]\npage = \"notes\"\n").is_err());
    }
}
