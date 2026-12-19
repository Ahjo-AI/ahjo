//! A desk's records while its server is stopped, for what is done to them
//! whole: a desk of the program before Ahjo Desk brought in, or written back
//! as one.

use std::path::Path;

use ahjo_core::Error;
use ahjo_desk_engine::{Copies, Imported, Old, Store};
use ahjo_node_kit::Config;

use crate::settings::Settings;

/// The records of one desk. Whoever opens them holds the data folder.
pub struct Records {
    store: Store,
    settings: Settings,
    desk: String,
    /// The desk's own copies of what its asks show.
    pub copies: Copies,
}

impl Records {
    /// Those in `data` of the desk called `named` in the settings, else of
    /// the only one.
    pub fn open(config: &Config, data: &Path, named: Option<&str>) -> Result<Records, Error> {
        let settings = Settings::read(config)?;
        let desk = settings.meant(named)?.to_owned();
        Ok(Records {
            store: Store::open(data, settings.desks())?,
            copies: Copies::open(data, settings.media.clone())?,
            settings,
            desk,
        })
    }

    /// The desk's key.
    pub fn desk(&self) -> &str {
        &self.desk
    }

    /// The desk in `folder`, to be brought in; nothing when it has been.
    pub fn read_old(&self, folder: &Path) -> Result<Option<Old>, Error> {
        let old = Old::read(folder, &self.settings.user)?;
        let is_here = self.store.has_imported(&self.desk, &old)?;
        Ok((!is_here).then_some(old))
    }

    /// Brings it in, once the copies of what it shows are kept.
    pub fn import(&self, old: Old) -> Result<Imported, Error> {
        self.store.import(&self.desk, &self.copies, old)
    }

    /// Writes the desk to `folder` as the program before kept it, and says
    /// what it left out.
    pub fn export(&self, folder: &Path) -> Result<Vec<String>, Error> {
        self.store.export(&self.desk, &self.copies, folder)
    }
}
