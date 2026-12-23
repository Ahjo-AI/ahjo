//! Brain corpus, search, and commands, and the brain's own MCP bridge,
//! which a tool set forwards (`ahjo`'s assistant set).
//!
//! `[brain]`: `corpus`, the brain's checkout this node reads; `citadel`, the
//! brain service's `http://host:port` that searches and writes it; `bridge`,
//! the brain's MCP bridge (`http://127.0.0.1:3210/mcp` on the user's
//! machine), whose tools a tool set lists and calls as the brain serves
//! them to every client.
pub mod brain;
mod commands;

use ahjo_node_kit::{Area, Built, Command, Listing, Setup};
use anyhow::Result;
use serde::Deserialize;
use std::{path::PathBuf, sync::Arc};

pub const LISTING: Listing = Listing {
    name: "brain",
    kinds: &[],
    commands: ahjo_brain_contract::commands::NAMES,
    build: &build,
};

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Section {
    corpus: Option<PathBuf>,
    citadel: Option<String>,
    bridge: Option<String>,
}

pub fn build(setup: &Setup) -> Result<Built> {
    let section: Section = setup.config.section("brain")?;
    let corpus = section.corpus.as_ref().map(|p| setup.config.path(p));
    let brain = brain::Brain::new(&setup.dir, corpus.as_deref(), section.citadel.as_deref())?;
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
        let mut unset = self.brain.unset();
        if self.bridge.is_none() && self.brain.is_before() {
            unset.push(ahjo_core::commands::Unset::new(
                "[brain] bridge",
                "the brain's own tools in the connectors; its MCP bridge's address",
            ));
        }
        unset
    }

    fn commands(&self) -> Vec<Command> {
        commands::commands(self.brain.clone(), self.node.clone(), self.sessions.clone())
    }

    fn upstream(&self) -> Option<Arc<ahjo_node_kit::mcp::Upstream>> {
        self.bridge.clone()
    }
}
