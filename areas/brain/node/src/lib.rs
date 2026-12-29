//! The brain's commands, asked of the Ahjo Brain this node is connected to,
//! and the brain's own MCP tools, which a tool set forwards (`ahjo`'s
//! assistant set).
//!
//! `[brain]`: `bridge`, where the brain's server serves its MCP tools
//! (`http://127.0.0.1:7331/mcp/agent` on the user's machine), which a tool
//! set lists and calls as the brain serves them to every client.
pub mod brain;
mod commands;

use ahjo_node_kit::{Area, Built, Command, Listing, Setup};
use anyhow::Result;
use serde::Deserialize;
use std::sync::Arc;

pub const LISTING: Listing = Listing {
    name: "brain",
    kinds: &[],
    commands: ahjo_brain_contract::commands::NAMES,
    build: &build,
};

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Section {
    bridge: Option<String>,
}

pub fn build(setup: &Setup) -> Result<Built> {
    let section: Section = setup.config.section("brain")?;
    let brain = brain::Brain::new(&setup.dir);
    let bridge = section
        .bridge
        .as_deref()
        .map(|url| ahjo_node_kit::mcp::Upstream::new(url, "the brain's MCP bridge"))
        .transpose()?
        .map(Arc::new);
    let node = setup.node.id.to_string();
    Built::then(move |provided| {
        Ok(Arc::new(BrainArea {
            brain: Arc::new(brain),
            bridge,
            node,
            sessions: provided.get::<dyn ahjo_term::Sessions>().ok(),
        }) as Arc<dyn Area>)
    })
}
struct BrainArea {
    brain: Arc<brain::Brain>,
    bridge: Option<Arc<ahjo_node_kit::mcp::Upstream>>,
    node: String,
    sessions: Option<Arc<dyn ahjo_term::Sessions>>,
}
impl Area for BrainArea {
    fn unset(&self) -> Vec<ahjo_core::commands::Unset> {
        self.brain.unset()
    }

    fn commands(&self) -> Vec<Command> {
        commands::commands(self.brain.clone(), self.node.clone(), self.sessions.clone())
    }

    fn upstream(&self) -> Option<Arc<ahjo_node_kit::mcp::Upstream>> {
        self.bridge.clone()
    }
}
