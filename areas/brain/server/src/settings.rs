//! Where a brain's files are.

use std::path::{Path, PathBuf};

use ahjo_core::Error;
use ahjo_node_kit::Config;
use serde::Deserialize;

/// The area's section of the instance's file.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Section {
    pages: Option<PathBuf>,
    sources: Option<PathBuf>,
}

/// The folders of one brain, on the machine it is on.
#[derive(Clone, Debug, PartialEq)]
pub struct Places {
    pub pages: PathBuf,
    pub sources: PathBuf,
    /// What is worked out from the pages. It may be deleted at any time.
    pub index: PathBuf,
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
            is_named: section.pages.is_some(),
        })
    }

    /// Makes the folder of a brain that has none yet.
    pub(crate) fn prepare(&self) -> Result<(), Error> {
        let pages = self.pages.display();
        if self.is_named && !self.pages.is_dir() {
            let message = format!("there is no folder {pages}, which [brain] pages names");
            return Err(Error::new("no_pages_folder", message));
        }
        std::fs::create_dir_all(&self.pages)
            .map_err(|error| Error::new("no_pages_folder", format!("{pages}: {error}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(own.pages.is_dir());

        let named = read("[brain]\npages = \"notes\"\n").unwrap();
        assert_eq!(named.pages, dir.path().join("notes"));
        assert_eq!(named.prepare().unwrap_err().code, "no_pages_folder");
        assert!(!named.pages.exists());
        assert!(read("[brain]\npage = \"notes\"\n").is_err());
    }
}
