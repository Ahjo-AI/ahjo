//! The desks one server holds, and which one a command means.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ahjo_core::Error;
use ahjo_desk_engine::Desk;
use ahjo_node_kit::Config;
use serde::Deserialize;

use crate::check::Checks;

/// The area's section of the instance's file.
#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub user: String,
    pub url: Option<String>,
    pub check: Checks,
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
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            user: "User".into(),
            url: None,
            check: Checks::default(),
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
        for (key, desk) in &mut settings.desks {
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
            })
            .collect()
    }

    /// The desk called `named`, else the only one.
    pub fn meant(&self, named: Option<&str>) -> Result<&str, Error> {
        let known = || self.desks.keys().cloned().collect::<Vec<_>>().join(", ");
        match named {
            Some(named) => match self.desks.get_key_value(named) {
                Some((key, _)) => Ok(key),
                None => Err(Error::new(
                    "unknown_desk",
                    format!("Unknown desk project '{named}'; known: {}", known()),
                )),
            },
            None if self.desks.len() > 1 => Err(Error::new(
                "which_desk",
                format!("Name a desk: {}", known()),
            )),
            None => Ok(self.desks.keys().next().map_or("", String::as_str)),
        }
    }

    /// The desk called `named`; else the one whose repo holds `folder`, the
    /// deepest if several do; else the only one, if it names no repo.
    pub fn meant_in(&self, named: Option<&str>, folder: &Path) -> Result<&str, Error> {
        if named.is_some() {
            return self.meant(named);
        }
        let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_owned());
        let folder = real(folder);
        let holds = (self.desks.iter())
            .filter_map(|(key, desk)| Some((key, real(desk.repo.as_deref()?))))
            .filter(|(_, repo)| folder.starts_with(repo))
            .max_by_key(|(_, repo)| repo.components().count());
        match holds {
            Some((key, _)) => Ok(key),
            None if self.desks.values().all(|desk| desk.repo.is_none()) => self.meant(None),
            None => Err(Error::new(
                "which_desk",
                format!(
                    "No desk project for {}; run inside a project or pass --project ({})",
                    folder.display(),
                    self.desks.keys().cloned().collect::<Vec<_>>().join(", ")
                ),
            )),
        }
    }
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
             [desk.desks.boats]\nprefix = \"B\"\nrepo = \"yard/boats\"\n",
        )
        .unwrap();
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
        for wrong in [
            "[desk.desks.lamps]\nprefix = \"L1\"\n",
            "[desk.desks.lamps]\nprefix = \"L\"\nfirst = 0\n",
            "[desk]\nuser = \" \"\n",
            "[desk]\nusr = \"Robin\"\n",
        ] {
            assert!(read(dir.path(), wrong).is_err(), "{wrong}");
        }
    }
}
