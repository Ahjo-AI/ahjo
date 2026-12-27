//! The plugins area, the node's side (ADR 0007): the plugins its config
//! names, and showing one in the open Swarm app's panel.
//!
//! `[plugins]` holds a table per plugin, named by its key, with the address
//! of the page its program serves as the app's computer reaches it:
//!
//! ```toml
//! [plugins.totem]
//! page = "http://127.0.0.1:8417/"
//! ```
//!
//! The node never starts, stops or watches a plugin's program. A plugin
//! with no page, a page that is not an http or https address, or a key the
//! table does not have stops the node, as any config typo does.

use std::collections::BTreeMap;
use std::sync::Arc;

use ahjo_core::{Error, commands::ViewOpen};
use ahjo_node_kit::{Area, Built, Command, Commands, Effect, Listing, Setup};
use ahjo_plugins_contract::{
    AREA, Plugin, PluginList, PluginOpen, PluginOpened, PluginsListed, find, host,
};
use serde::Deserialize;

pub const LISTING: Listing = Listing {
    name: AREA,
    kinds: &[],
    commands: ahjo_plugins_contract::NAMES,
    build: &build,
};

/// One plugin's table in `[plugins]`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Section {
    page: String,
}

pub fn build(setup: &Setup) -> anyhow::Result<Built> {
    let sections: BTreeMap<String, Section> = setup.config.section(AREA)?;
    let plugins = sections
        .into_iter()
        .map(|(name, section)| checked(name, section.page))
        .collect::<Result<Vec<_>, _>>()?;
    Built::now(Plugins {
        plugins: Arc::new(plugins),
        commands: setup.commands.clone(),
    })
}

/// A plugin as the config names it, refused when its name or page could
/// not be used.
fn checked(name: String, page: String) -> Result<Plugin, Error> {
    let bad = |why: String| Error::new("bad_config", format!("[plugins.{name}]: {why}"));
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(bad(
            "a plugin's name is letters, digits, - and _".to_string()
        ));
    }
    match host(&page) {
        Some((_, host)) if !host.is_empty() => Ok(Plugin { name, page }),
        _ => Err(bad(format!(
            "page is the http or https address of the page the plugin serves, not {page:?}"
        ))),
    }
}

struct Plugins {
    plugins: Arc<Vec<Plugin>>,
    commands: Commands,
}

impl Area for Plugins {
    fn commands(&self) -> Vec<Command> {
        let listed = self.plugins.clone();
        let opened = self.plugins.clone();
        let commands = self.commands.clone();
        vec![
            Command::for_request(Effect::Reads, move |_: PluginList| {
                let plugins = listed.as_ref().clone();
                async move { Ok(PluginsListed { plugins }) }
            }),
            Command::for_request(Effect::Sets, move |args: PluginOpen| {
                let found = find(&opened, &args.name).cloned();
                let commands = commands.clone();
                async move { open(&commands, found?).await }
            }),
        ]
    }
}

/// Puts `plugin` in the open app's panel, through view control; a hidden
/// panel stays hidden.
async fn open(commands: &Commands, plugin: Plugin) -> Result<PluginOpened, Error> {
    let view = commands
        .call(
            AREA,
            &ViewOpen {
                page: AREA.into(),
                plugin: Some(plugin.name.clone()),
                ..ViewOpen::default()
            },
        )
        .await?;
    Ok(PluginOpened {
        plugin,
        page: view.page,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_an_http_address() {
        assert!(checked("totem".into(), "http://127.0.0.1:8417/".into()).is_ok());
        assert!(checked("t".into(), "https://example.test".into()).is_ok());
        for page in ["127.0.0.1:8417", "file:///c/x.html", "http://", "http:///x"] {
            let refused = checked("totem".into(), page.into()).unwrap_err();
            assert_eq!(refused.code, "bad_config", "{page}");
            assert!(
                refused.message.contains("[plugins.totem]"),
                "{}",
                refused.message
            );
        }
        assert!(checked("to tem".into(), "http://a/".into()).is_err());
    }
}
