//! Ahjo Desk in the connectors: the tools of the Desk's own server, which a
//! tool set forwards (`ahjo`'s assistant set). The node has no command for
//! the Desk: agents on this machine use `desk`.
//!
//! `[desk]`: `bridge`, where the Desk's server gives its tools for agents
//! (`http://127.0.0.1:7325/mcp/agent`). While it is set, the folders of the
//! Desk's instances on this machine are withheld from the connectors' file
//! tools, with nothing to configure ([`DeskFolders`]). The folders are read
//! as the node starts, which names a file that cannot be read in its log.

use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use ahjo_core::Error;
use ahjo_core::commands::Unset;
use ahjo_desk_contract::{DeskFolders, DeskWaiting, Waiting};
use ahjo_node_kit::mcp::{self, Upstream};
use ahjo_node_kit::product::{DESK, Instance, Place};
use ahjo_node_kit::{Area, Built, Command, Listing, Setup};
use serde::Deserialize;
use serde_json::json;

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
}

fn build(setup: &Setup) -> anyhow::Result<Built> {
    let section: Section = setup.config.section("desk")?;
    let bridge = (section.bridge.as_deref())
        .map(agents_address)
        .transpose()?
        .map(Arc::new);
    if let Some(bridge) = &bridge {
        (setup.provided).provide::<dyn DeskFolders>(Arc::new(Kept(kept()?)))?;
        (setup.provided).provide::<dyn DeskWaiting>(Arc::new(Asks(bridge.clone())))?;
    }
    Built::now(Desk { bridge })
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

/// The Desk's asks, by the tool agents list them with.
struct Asks(Arc<Upstream>);

/// The most asks its list gives at once.
const MOST_ASKS: usize = 100;

impl DeskWaiting for Asks {
    fn waiting(&self) -> Pin<Box<dyn Future<Output = Result<Waiting, Error>> + Send + '_>> {
        Box::pin(async {
            let asked = json!({ "limit": MOST_ASKS });
            let listed = self.0.ask("ask_list", asked).await?;
            serde_json::from_value(listed)
                .map_err(|error| Error::new("bad_answer", format!("the Desk's ask_list: {error}")))
        })
    }
}

/// The folders withheld.
struct Kept(Vec<PathBuf>);

impl DeskFolders for Kept {
    fn folders(&self) -> Vec<PathBuf> {
        self.0.clone()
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
/// folder those name for their own files. A file that cannot be read is named
/// in the node's log.
fn kept() -> anyhow::Result<Vec<PathBuf>> {
    let (folder, instances) = Instance::every(DESK)?;
    let mut folders = vec![folder];
    let unread = |why: &dyn std::fmt::Display| {
        eprintln!(
            "ahjo: folders that a Desk settings file names are open to chats until it is put \
             right and the node restarted: {why}"
        );
    };
    for instance in instances {
        let instance = match instance {
            Ok(instance) => instance,
            Err(error) => {
                unread(&error.message);
                continue;
            }
        };
        if let Place::Here(here) = &instance.place {
            folders.push(here.data.clone());
        }
        let elsewhere: Elsewhere = match instance.config.section(DESK.name) {
            Ok(elsewhere) => elsewhere,
            Err(error) => {
                unread(&error.message);
                continue;
            }
        };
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
            Some(_) => Vec::new(),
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
