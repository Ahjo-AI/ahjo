//! The brain area of Ahjo Brain's server: the contract's commands over the
//! pages (`engine/brain`). Its section of the instance's file:
//!
//! ```toml
//! [brain]
//! pages = "~/notes"          # the folder of Markdown; else the server's own
//! sources = "~/sources"      # files kept beside it; else the server's own
//! ```

mod settings;
mod wire;

use std::sync::Arc;

use ahjo_brain_contract::pages::{
    COMMIT_UNCLEAR, EntitiesListed, EntitiesShown, EntityList, EntityShow, GIT_BUSY, MapShow,
    MapShown, NAMES, PageCheck, PageCommit, PageSearch, PageShow, PagesChecked, PagesCommitted,
    RelationList, RelationsListed, STAGED_OTHERWISE, UNKNOWN_PAGE, UNREADABLE_PAGE,
};
use ahjo_brain_engine::Brain;
use ahjo_core::{Error, TypedCommand};
use ahjo_node_kit::{Area, Built, Command, Effect, Listing, Setup};
use axum::http::StatusCode;
use schemars::JsonSchema;

pub use settings::Places;

/// Its section of the instance's file, and its name.
pub const SECTION: &str = "brain";

pub const LISTING: Listing = Listing {
    name: SECTION,
    kinds: &[],
    commands: NAMES,
    build: &build,
};

struct Server {
    brain: Arc<Brain>,
}

fn build(setup: &Setup) -> anyhow::Result<Built> {
    let places = Places::read(&setup.config, &setup.dir)?;
    places.prepare()?;
    Built::now(Server {
        brain: Arc::new(Brain::open(&ahjo_brain_engine::Places {
            pages: places.pages,
            sources: places.sources,
            index: places.index,
        })?),
    })
}

impl Area for Server {
    fn commands(&self) -> Vec<Command> {
        vec![
            self.reads(|brain, asked: PageShow| Ok(wire::shown(brain.show(&asked.page)?))),
            self.reads(|brain, asked: PageSearch| {
                if !(1..=100).contains(&asked.limit.unwrap_or(1)) {
                    return Err(Error::new("bad_request", "limit is from 1 to 100"));
                }
                Ok(wire::found(brain.search(&wire::search(asked))?))
            }),
            self.reads(|brain, asked: RelationList| {
                let hops = asked.hops.unwrap_or(1);
                if ![1, 2].contains(&hops) {
                    return Err(Error::new("bad_request", "hops is 1 or 2"));
                }
                let direction = wire::direction(asked.direction);
                let (slug, steps) = brain.relations(&asked.page, direction, hops)?;
                Ok(RelationsListed {
                    slug,
                    relations: steps.into_iter().map(wire::step).collect(),
                })
            }),
            self.reads(|brain, asked: EntityList| {
                let entities = brain.entities(asked.entity.as_deref())?;
                Ok(EntitiesListed {
                    entities: wire::lines(&entities),
                })
            }),
            self.reads(|brain, asked: EntityShow| {
                let found = brain.entity(&asked.name, asked.entity.as_deref())?;
                Ok(EntitiesShown {
                    entities: found.into_iter().map(wire::entity).collect(),
                })
            }),
            self.reads(|brain, asked: MapShow| {
                Ok(MapShown {
                    text: brain.map(asked.facet.as_deref())?,
                })
            }),
            self.reads(|brain, asked: PageCheck| {
                let checked = brain.check(asked.paths.as_deref())?;
                Ok(PagesChecked {
                    problems: wire::findings(checked.problems),
                    warnings: wire::findings(checked.warnings),
                })
            }),
            self.runs(Effect::Writes, |brain, asked: PageCommit| {
                let paths = match (asked.all, asked.paths.is_empty()) {
                    (true, true) => None,
                    (false, false) => Some(asked.paths.as_slice()),
                    (true, false) => {
                        return Err(Error::new("bad_request", "name files or say all, not both"));
                    }
                    (false, true) => return Err(unnamed(brain)),
                };
                let done = brain.commit(&asked.message, paths)?;
                Ok(PagesCommitted {
                    commit: done.commit,
                    files: done.files,
                    problems: wire::findings(done.checked.problems),
                    warnings: wire::findings(done.checked.warnings),
                })
            }),
        ]
    }
}

impl Server {
    /// The command whose answer `run` reads from the pages.
    fn reads<C, F>(&self, run: F) -> Command
    where
        C: TypedCommand + JsonSchema + Send,
        C::Output: JsonSchema,
        F: Fn(&Brain, C) -> Result<C::Output, Error> + Send + Sync + 'static,
    {
        self.runs(Effect::Reads, run)
    }

    /// The command that `run` does, off the server's own threads. One that
    /// began is done to its end, also when nobody waits for the answer.
    fn runs<C, F>(&self, effect: Effect, run: F) -> Command
    where
        C: TypedCommand + JsonSchema + Send,
        C::Output: JsonSchema,
        F: Fn(&Brain, C) -> Result<C::Output, Error> + Send + Sync + 'static,
    {
        let (brain, run) = (self.brain.clone(), Arc::new(run));
        Command::for_request(effect, move |asked: C| {
            let (brain, run) = (brain.clone(), run.clone());
            async move {
                tokio::task::spawn_blocking(move || run(&brain, asked))
                    .await
                    .unwrap_or_else(|error| Err(Error::new("brain_failed", error.to_string())))
            }
        })
        .with_error_status(status)
    }
}

/// A commit that names nothing hears what there is to name.
fn unnamed(brain: &Brain) -> Error {
    let changed = brain.uncommitted().unwrap_or_default();
    let mut message = "name the paths you changed: brain commit -m <message> <paths>".to_owned();
    if !changed.is_empty() {
        message.push_str("\nchanged in the brain now (may include other agents' work):");
        for path in changed.iter().take(LISTED) {
            message.push_str(&format!("\n{path}"));
        }
        if changed.len() > LISTED {
            message.push_str(&format!("\nand {} more", changed.len() - LISTED));
        }
    }
    Error::new("bad_request", message)
}

/// How many changed files a refusal names.
const LISTED: usize = 50;

/// Settles what an interrupted commit left in the brain at `places`, with no
/// server running, and says what that was.
pub fn repair(places: &Places) -> Result<Option<String>, Error> {
    ahjo_brain_engine::repair(&places.pages)
}

fn status(error: &Error) -> Option<StatusCode> {
    Some(match error.code.as_str() {
        UNKNOWN_PAGE => StatusCode::NOT_FOUND,
        STAGED_OTHERWISE | GIT_BUSY | COMMIT_UNCLEAR | "no_repository" => StatusCode::CONFLICT,
        UNREADABLE_PAGE | "no_pages_folder" | "index_failed" | "brain_failed" | "git_failed"
        | "commit_unfinished" => StatusCode::INTERNAL_SERVER_ERROR,
        _ => return None,
    })
}
