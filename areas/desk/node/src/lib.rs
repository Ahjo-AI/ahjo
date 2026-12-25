//! Ahjo Desk in the connectors: the tools of the Desk's own server, which a
//! tool set forwards (`ahjo`'s assistant set). The node has no command for
//! the Desk: agents on this machine use `desk`.
//!
//! `[desk]`: `bridge`, where the Desk's server gives its tools for agents
//! (`http://127.0.0.1:7325/mcp/agent`). While it is set, the folders of the
//! Desk's instances on this machine are withheld from the connectors' file
//! tools, with nothing to configure ([`DeskFolders`]). While an instance's
//! file cannot be read, the folders it names are not known, and every file is
//! withheld from them: the node says so as it starts, and `ahjo area list`.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use ahjo_core::commands::Unset;
use ahjo_desk_contract::DeskFolders;
use ahjo_node_kit::mcp::{self, Upstream};
use ahjo_node_kit::product::{DESK, Instance, Place};
use ahjo_node_kit::{Area, Built, Command, Listing, Setup};
use serde::Deserialize;

pub const LISTING: Listing = Listing {
    name: "desk",
    kinds: &[],
    commands: &[],
    build: &build,
};

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Section {
    bridge: Option<String>,
}

struct Desk {
    bridge: Option<Arc<Upstream>>,
    kept: Arc<Kept>,
}

fn build(setup: &Setup) -> anyhow::Result<Built> {
    let section: Section = setup.config.section("desk")?;
    let bridge = (section.bridge.as_deref())
        .map(agents_address)
        .transpose()?
        .map(Arc::new);
    let kept = Arc::new(Kept::default());
    if bridge.is_some() {
        if let Err(why) = kept.folders() {
            eprintln!("ahjo: {WITHHELD} until this is put right: {why}");
        }
        setup.provided.provide::<dyn DeskFolders>(kept.clone())?;
    }
    Built::now(Desk { bridge, kept })
}

/// The Desk's server at `url`, which must be where it gives its tools for
/// agents: another of its addresses gives other tools, or none.
fn agents_address(url: &str) -> anyhow::Result<Upstream> {
    let upstream = Upstream::new(url, "the Desk's server")?;
    let path = format!("/mcp/{}", mcp::AGENT);
    let given = url.trim_start_matches("http://").find('/').map(|at| {
        // After the host.
        &url["http://".len() + at..]
    });
    anyhow::ensure!(
        given == Some(&path),
        "[desk] bridge {url:?} is not where the Desk's server gives its tools for agents: \
         that ends in {path} after the host, such as http://127.0.0.1:7325{path}"
    );
    Ok(upstream)
}

/// What follows from a Desk file that cannot be read.
const WITHHELD: &str = "the connectors' file tools reach no file";

/// The folders withheld, once they are known.
#[derive(Default)]
struct Kept(OnceLock<Vec<PathBuf>>);

impl DeskFolders for Kept {
    fn folders(&self) -> Result<Vec<PathBuf>, String> {
        if let Some(known) = self.0.get() {
            return Ok(known.clone());
        }
        let read = kept().map_err(|error| format!("{error:#}"))?;
        Ok(self.0.get_or_init(|| read).clone())
    }
}

/// What an instance's file says of its folders besides its data.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Elsewhere {
    media: Option<PathBuf>,
    backup: Option<Backup>,
}

#[derive(Deserialize)]
struct Backup {
    folder: PathBuf,
}

/// The folder that holds the files of the Desk's instances here, and every
/// folder those name for their own files.
fn kept() -> anyhow::Result<Vec<PathBuf>> {
    let (folder, instances) = Instance::every(DESK)?;
    let mut folders = vec![folder];
    for instance in instances {
        if let Place::Here(here) = &instance.place {
            folders.push(here.data.clone());
        }
        let elsewhere: Elsewhere = instance.config.section(DESK.name)?;
        let backup = elsewhere.backup.map(|it| it.folder);
        let named = elsewhere.media.into_iter().chain(backup);
        folders.extend(named.map(|folder| instance.config.path(&folder)));
    }
    Ok(folders)
}

impl Area for Desk {
    fn commands(&self) -> Vec<Command> {
        Vec::new()
    }

    fn unset(&self) -> Vec<Unset> {
        match self.bridge {
            Some(_) => {
                let unread = self.kept.folders().err();
                let unset = |why: String| {
                    // The reason may quote the settings, so no chat has it.
                    let why = match mcp::through_connectors() {
                        true => "a settings file of the Desk that reads",
                        false => &*why,
                    };
                    Unset::new(why, &format!("files in chats: {WITHHELD}"))
                };
                unread.map(unset).into_iter().collect()
            }
            None => vec![Unset::new(
                "[desk] bridge",
                "the Desk's asks in the connectors; the address of its server's tools",
            )],
        }
    }

    fn upstream(&self) -> Option<Arc<Upstream>> {
        self.bridge.clone()
    }
}
