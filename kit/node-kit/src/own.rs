//! The node's own commands, which every node has whatever areas
//! it serves: no area may list one ([`crate::listing::check`]). They show its
//! config, what the apps connected to it show (view control), and its
//! connections to other products' servers ([`crate::connection`]).

use std::sync::Arc;

use crate::{Command, Effect};
use ahjo_core::{
    Error, NodeId,
    commands::{
        AreaList, AreaListed, AreaState, AreasListed, ConfigShow, ConfigShown, VersionList,
        VersionsListed,
    },
};

use crate::closed::Closed;
use crate::config::Config;
use crate::serve::BuiltAreas;
use crate::view::{self, Views};

/// The names of the node's own commands.
pub const COMMANDS: &[&str] =
    ahjo_core::command_names!(ahjo_core::commands::NAMES, ahjo_core::connection::NAMES);

/// What the node's own commands read.
pub(crate) struct Own {
    pub config: Config,
    /// Every listed area's name: the sections the config may have.
    pub areas: Vec<&'static str>,
    /// The areas this node serves, asked how they are set up: a connection
    /// changes that while the node runs.
    pub built: BuiltAreas,
    /// The areas it could not open, with why.
    pub closed: Vec<Closed>,
    pub node: NodeId,
    /// The apps connected to this node, for view control.
    pub views: Arc<Views>,
    /// Its data folder, which keeps its connections.
    pub dir: std::path::PathBuf,
}

impl Own {
    fn config(&self, section: Option<&str>) -> Result<ConfigShown, Error> {
        self.config.show(section, &self.areas)
    }
}

pub(crate) fn commands(own: &Arc<Own>) -> Vec<Command> {
    let shown = own.clone();
    let mut commands = vec![Command::for_request(
        Effect::Reads,
        move |args: ConfigShow| {
            let answer = shown.config(args.section.as_deref());
            async move { answer }
        },
    )];
    let set_up = own.clone();
    commands.push(Command::for_request(Effect::Reads, move |_: AreaList| {
        let areas = standings(&set_up);
        async move { Ok::<_, Error>(AreasListed { areas }) }
    }));
    commands.extend(view::commands(&own.views, own.node.clone()));
    commands.push(Command::for_request(
        Effect::Reads,
        |_: VersionList| async { Ok::<_, Error>(listed()) },
    ));
    commands.extend(crate::connection::commands(
        "Ahjo Swarm",
        own.dir.clone(),
        crate::connection::SWARM_USES,
    ));
    commands
}

/// How each of `names` is set up: what each area built says it lacks
/// ([`crate::Area::unset`]), why a closed one is, and off for any other not
/// built.
fn standings(own: &Own) -> Vec<AreaListed> {
    let standing = |name: &&'static str| {
        let closed = own.closed.iter().find(|closed| closed.area == *name);
        let area = own.built.iter().find(|(listed, _)| listed.name == *name);
        let unset = area.map(|(_, area)| area.unset()).unwrap_or_default();
        AreaListed {
            name: (*name).to_owned(),
            state: match (area, unset.is_empty()) {
                (None, _) if closed.is_some() => AreaState::Closed,
                (None, _) => AreaState::Off,
                (Some(_), true) => AreaState::Ready,
                (Some(_), false) => AreaState::Unconfigured,
            },
            unset,
            why: closed.map(|closed| closed.said.why.clone()),
        }
    };
    own.areas.iter().map(standing).collect()
}

/// The versions this build reaches, and which one it is.
pub fn listed() -> VersionsListed {
    let versions = crate::versions();
    VersionsListed {
        build: crate::VERSION.to_owned(),
        current: ahjo_core::versions::of(&versions, crate::VERSION).map(|v| v.number),
        versions,
    }
}

#[cfg(test)]
mod tests {
    /// Every build script that embeds the versions lists them with the one
    /// listing `ahjo_core::versions::parse` reads.
    #[test]
    fn the_build_lists_the_tags_as_core_reads_them() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        for script in [
            "kit/node-kit/build.rs",
            "bin/ahjo-swarm/build.rs",
            "bin/ahjo-desk/build.rs",
            "bin/ahjo-brain/build.rs",
        ] {
            let text = std::fs::read_to_string(format!("{root}/{script}")).unwrap();
            assert!(text.contains("/core/build/versions.rs\");"), "{script}");
            assert!(text.contains("embed_versions("), "{script}");
        }
    }
}
