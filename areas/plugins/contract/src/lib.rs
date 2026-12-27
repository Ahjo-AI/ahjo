//! The plugins area's wire types (ADR 0007): the plugins the node's config
//! names in `[plugins]`, and showing one in the open Swarm app's panel.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The area's name, its config section and the page that shows a plugin.
pub const AREA: &str = "plugins";

/// What `view_open` reveals on the plugins page: a plugin by its name.
pub const REVEAL: &str = "plugin";

/// List the plugins the node's config names in [plugins]: other projects' programs whose page Swarm shows in its panel.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PluginList {}

#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
pub struct PluginsListed {
    pub plugins: Vec<Plugin>,
}

/// A plugin as the config names it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
pub struct Plugin {
    /// Its name, the key of its table in [plugins].
    pub name: String,
    /// The address of the page its program serves, as the app's computer reaches it.
    pub page: String,
}

/// Show a plugin's page in the open Swarm app's panel. In a hidden panel it
/// waits, marked, until the user opens the panel.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PluginOpen {
    /// The plugin's name, as plugin list gives it.
    pub name: String,
}

/// The plugin, and the page the app shows beside the panel.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct PluginOpened {
    pub plugin: Plugin,
    /// The page the app shows.
    pub page: Option<String>,
}

/// The plugin a name means: its own name in any case, or else the one
/// plugin whose name starts with it, or else the one that holds it.
pub fn find<'a>(plugins: &'a [Plugin], name: &str) -> Result<&'a Plugin, ahjo_core::Error> {
    let wanted = name.trim().to_lowercase();
    let named = |test: &dyn Fn(&str) -> bool| -> Vec<&'a Plugin> {
        plugins
            .iter()
            .filter(|p| test(&p.name.to_lowercase()))
            .collect()
    };
    if plugins.is_empty() {
        return Err(ahjo_core::Error::new(
            "no_plugins",
            "The node's config names no plugin: add [plugins.<name>] with page = \"<address>\" \
             to its config.toml (ahjo config show says where) and restart it.",
        ));
    }
    if !wanted.is_empty() {
        for matching in [
            named(&|n| n == wanted),
            named(&|n| n.starts_with(&wanted)),
            named(&|n| n.contains(&wanted)),
        ] {
            match matching.as_slice() {
                [one] => return Ok(one),
                [] => continue,
                several => {
                    let names: Vec<&str> = several.iter().map(|p| p.name.as_str()).collect();
                    return Err(ahjo_core::Error::new(
                        "ambiguous",
                        format!(
                            "{name} could be {}; give more of the name",
                            names.join(" or ")
                        ),
                    ));
                }
            }
        }
    }
    let names: Vec<&str> = plugins.iter().map(|p| p.name.as_str()).collect();
    Err(ahjo_core::Error::new(
        "unknown_plugin",
        format!("No plugin {name:?}; the plugins are {}.", names.join(", ")),
    ))
}

/// The host of a page's http or https address, with whether it is https;
/// `None` for any other address.
pub fn host(page: &str) -> Option<(bool, &str)> {
    let (secure, rest) = match page.strip_prefix("https://") {
        Some(rest) => (true, rest),
        None => (false, page.strip_prefix("http://")?),
    };
    Some((
        secure,
        rest.split(['/', '?', '#']).next().unwrap_or_default(),
    ))
}

ahjo_core::typed_commands! {
    names NAMES;
    PluginList => "plugin_list", PluginsListed;
    PluginOpen => "plugin_open", PluginOpened;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin(name: &str) -> Plugin {
        Plugin {
            name: name.into(),
            page: "http://127.0.0.1:1/".into(),
        }
    }

    #[test]
    fn a_natural_name_finds_its_plugin() {
        let plugins = [plugin("totem"), plugin("gallery"), plugin("korpi-tools")];
        assert_eq!(find(&plugins, "Totem").unwrap().name, "totem");
        assert_eq!(find(&plugins, "gal").unwrap().name, "gallery");
        assert_eq!(find(&plugins, "tools").unwrap().name, "korpi-tools");
        assert_eq!(find(&plugins, "desk").unwrap_err().code, "unknown_plugin");
        let two = [plugin("korpi-map"), plugin("korpi-tools")];
        assert_eq!(find(&two, "korpi").unwrap_err().code, "ambiguous");
        assert_eq!(find(&[], "totem").unwrap_err().code, "no_plugins");
    }
}
