//! The nodes the rail lists, those of one device together, each with the
//! sessions it listed. A node that does not answer
//! keeps its place and its last list, so nothing moves when it comes back.

use super::settings::Kept;
use ahjo_app_kit::settings::KnownNode;
use ahjo_terminals_contract::Session;
use std::collections::BTreeMap;

#[derive(Debug, PartialEq)]
pub struct NodeRows {
    pub node: String,
    /// What it is called on screen: [`label`].
    pub label: String,
    pub environment: String,
    /// The node answers now.
    pub live: bool,
    pub sessions: Vec<Session>,
}

#[derive(Debug, PartialEq)]
pub struct DeviceRows {
    pub device: String,
    /// Some environment of it answers.
    pub live: bool,
    pub nodes: Vec<NodeRows>,
}

/// What the app hears from a node now: whether it answers, and its
/// sessions if it has listed them on this link.
pub type Heard<'a> = (bool, Option<&'a [Session]>);

/// Whether a node has anything to show for a search. With no search,
/// retain empty and offline nodes so their status remains visible.
pub fn visible_in_search(node: &NodeRows, query: &str) -> bool {
    query.trim().is_empty() || !super::sessions::search(&node.sessions, query).is_empty()
}

/// What a remembered node is called: the name the user gave it, or else its
/// device's, with its environment where the device has another node, and the
/// start of its id where even that is the same.
pub fn label(nodes: &BTreeMap<String, KnownNode>, node: &str) -> String {
    let Some(known) = nodes.get(node) else {
        return String::new();
    };
    if !known.name.is_empty() {
        return known.name.clone();
    }
    let on_device = || nodes.values().filter(|n| n.device == known.device);
    if on_device().count() < 2 {
        return known.device.clone();
    }
    let label = format!("{} {}", known.device, known.environment);
    if on_device()
        .filter(|n| n.environment == known.environment)
        .count()
        < 2
    {
        return label;
    }
    let start: String = node.chars().take(4).collect();
    format!("{label} {start}")
}

/// Every remembered node, by device: the serving node's device first, then
/// the others by name; environments by name. A node not heard from now
/// shows the sessions it listed last (`kept`).
pub fn devices<'a>(
    nodes: &BTreeMap<String, KnownNode>,
    kept: &BTreeMap<String, Vec<Kept>>,
    here: Option<&str>,
    heard: impl Fn(&str) -> Heard<'a>,
) -> Vec<DeviceRows> {
    let mut out: Vec<DeviceRows> = Vec::new();
    for (node, known) in nodes {
        let (live, listed) = heard(node);
        let sessions = match listed {
            Some(list) => list.to_vec(),
            None => kept
                .get(node)
                .into_iter()
                .flatten()
                .map(|k| Session {
                    node: node.clone(),
                    name: k.name.clone(),
                    user: (!k.user.is_empty()).then(|| k.user.clone()),
                    ..Default::default()
                })
                .collect(),
        };
        let rows = NodeRows {
            node: node.clone(),
            label: label(nodes, node),
            environment: known.environment.clone(),
            live,
            sessions,
        };
        match out.iter_mut().find(|d| d.device == known.device) {
            Some(d) => {
                d.live |= live;
                d.nodes.push(rows);
            }
            None => out.push(DeviceRows {
                device: known.device.clone(),
                live,
                nodes: vec![rows],
            }),
        }
    }
    let home = here.and_then(|h| nodes.get(h)).map(|p| p.device.clone());
    out.sort_by(|a, b| {
        (Some(&b.device) == home.as_ref(), &a.device)
            .cmp(&(Some(&a.device) == home.as_ref(), &b.device))
    });
    for d in &mut out {
        d.nodes.sort_by(|a, b| a.environment.cmp(&b.environment));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Remembered nodes, each (node, device, environment, sessions kept).
    type Fixture<'a> = &'a [(&'a str, &'a str, &'a str, &'a [&'a str])];

    fn fleet(fixture: Fixture) -> (BTreeMap<String, KnownNode>, BTreeMap<String, Vec<Kept>>) {
        let nodes = fixture
            .iter()
            .map(|(node, device, environment, _)| {
                let known = KnownNode {
                    device: device.to_string(),
                    environment: environment.to_string(),
                    ..Default::default()
                };
                (node.to_string(), known)
            })
            .collect();
        let kept = fixture
            .iter()
            .map(|(node, .., names)| {
                let kept = names
                    .iter()
                    .map(|n| Kept {
                        name: n.to_string(),
                        user: String::new(),
                    })
                    .collect();
                (node.to_string(), kept)
            })
            .collect();
        (nodes, kept)
    }

    #[test]
    fn an_away_device_keeps_its_place_and_last_sessions() {
        let (nodes, kept) = fleet(&[
            ("a-win", "rig", "windows", &["pwsh"]),
            ("a-wsl", "rig", "wsl", &["claude"]),
            ("b", "devbox", "wsl", &["stale"]),
        ]);
        let live = [Session {
            node: "b".into(),
            name: "shell".into(),
            ..Default::default()
        }];
        let heard = |n: &str| -> Heard<'_> {
            if n == "b" {
                (true, Some(&live[..]))
            } else {
                (false, None)
            }
        };
        let d = devices(&nodes, &kept, Some("b"), heard);
        let names = |d: &DeviceRows| -> Vec<(String, Vec<String>)> {
            d.nodes
                .iter()
                .map(|n| {
                    (
                        n.environment.clone(),
                        n.sessions.iter().map(|s| s.name.clone()).collect(),
                    )
                })
                .collect()
        };
        assert_eq!(
            d.iter()
                .map(|d| (d.device.as_str(), d.live))
                .collect::<Vec<_>>(),
            [("devbox", true), ("rig", false)],
            "the serving node's device first"
        );
        assert_eq!(
            names(&d[0]),
            [("wsl".to_string(), vec!["shell".to_string()])]
        );
        assert_eq!(
            names(&d[1]),
            [
                ("windows".to_string(), vec!["pwsh".to_string()]),
                ("wsl".to_string(), vec!["claude".to_string()])
            ],
            "an away device lists what it listed last"
        );
        assert!(
            d[1].nodes
                .iter()
                .all(|n| !n.live && n.sessions[0].node == n.node)
        );
    }

    #[test]
    fn a_node_is_called_what_the_user_named_it_or_else_what_tells_it_apart() {
        let (mut nodes, _) = fleet(&[
            ("win", "rig", "windows", &[]),
            ("wsl", "rig", "wsl", &[]),
            ("vps", "vps", "linux", &[]),
        ]);
        assert_eq!(label(&nodes, "vps"), "vps");
        assert_eq!(label(&nodes, "wsl"), "rig wsl");
        nodes.get_mut("wsl").unwrap().name = "workshop".into();
        assert_eq!(label(&nodes, "wsl"), "workshop");
        assert_eq!(label(&nodes, "win"), "rig windows");

        let (twins, _) = fleet(&[("3f2a77", "rig", "wsl", &[]), ("9c01de", "rig", "wsl", &[])]);
        assert_eq!(label(&twins, "3f2a77"), "rig wsl 3f2a");
        assert_eq!(label(&twins, "9c01de"), "rig wsl 9c01");
    }

    #[test]
    fn search_hides_nodes_without_matches_but_keeps_empty_nodes_when_cleared() {
        let (nodes, kept) = fleet(&[
            ("win", "rig", "windows", &["pwsh"]),
            ("wsl", "rig", "wsl", &["claude-2"]),
            ("vps", "vps", "linux", &["shell"]),
            ("empty", "empty", "linux", &[]),
        ]);
        let devices = devices(&nodes, &kept, None, |_| (false, None));
        let visible = |query: &str| {
            devices
                .iter()
                .flat_map(|d| &d.nodes)
                .filter(|n| visible_in_search(n, query))
                .map(|n| n.node.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(visible("CLAUDE 2"), ["wsl"]);
        assert_eq!(visible("missing"), Vec::<&str>::new());
        assert_eq!(visible("  "), ["empty", "win", "wsl", "vps"]);
    }
}
