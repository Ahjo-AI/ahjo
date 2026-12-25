//! Ahjo Desk in the connectors: the tools of the Desk's own server, which a
//! tool set forwards (`ahjo`'s assistant set). The node has no command for
//! the Desk: agents on this machine use `desk`.
//!
//! `[desk]`: `bridge`, where the Desk's server gives its tools for agents
//! (`http://127.0.0.1:7325/mcp/agent`).

use std::sync::Arc;

use ahjo_core::commands::Unset;
use ahjo_node_kit::mcp::Upstream;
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
}

fn build(setup: &Setup) -> anyhow::Result<Built> {
    let section: Section = setup.config.section("desk")?;
    let bridge = (section.bridge.as_deref())
        .map(|url| Upstream::new(url, "the Desk's server"))
        .transpose()?
        .map(Arc::new);
    Built::now(Desk { bridge })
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
