//! Ahjo Lamps, a made-up product for tests of a product's own server: one
//! area and its commands.

use std::path::PathBuf;
use std::time::Duration;

use ahjo_core::{Error, typed_commands};
use ahjo_node_kit::product::Product;
use ahjo_node_kit::{Area, BoxFuture, Built, Command, Effect, Listing, Setup};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const LAMPS: Product = Product {
    name: "lamps",
    title: "Ahjo Lamps",
    port: 7399,
};

/// Light one lamp.
#[derive(Serialize, Deserialize, JsonSchema)]
pub struct LightLamp {
    pub lamp: String,
}

/// Wait longer than any command does.
#[derive(Serialize, Deserialize, JsonSchema)]
pub struct WaitLamp {
    /// Tell [`WAITING`] that it is under way.
    pub tells: bool,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LampLit {
    pub lamp: String,
    pub room: String,
}

typed_commands! {
    names NAMES;
    LightLamp => "lamp_light", LampLit;
    WaitLamp => "lamp_wait", LampLit, timeout Duration::from_millis(50);
}

/// Told when a [`WaitLamp`] that tells is under way.
pub static WAITING: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// The file the area writes in its data folder as it stops.
pub const STOPPED: &str = "stopped";

struct Lamps {
    data: PathBuf,
    room: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LampsSection {
    room: String,
}

impl Area for Lamps {
    fn stop(&self) -> BoxFuture<'_, ()> {
        let written = std::fs::write(self.data.join(STOPPED), "");
        Box::pin(async move { written.unwrap() })
    }

    fn commands(&self) -> Vec<Command> {
        let room = self.room.clone();
        vec![
            Command::for_request(Effect::Sets, move |asked: LightLamp| {
                let room = room.clone();
                async move {
                    match asked.lamp.as_str() {
                        "broken" => Err(Error::new("not_found", "no lamp is called broken")),
                        _ => Ok(LampLit {
                            lamp: asked.lamp,
                            room,
                        }),
                    }
                }
            }),
            Command::for_request(Effect::Reads, |asked: WaitLamp| async move {
                if asked.tells {
                    WAITING.notify_one();
                }
                std::future::pending::<Result<LampLit, Error>>().await
            }),
        ]
    }
}

fn lamps(setup: &Setup) -> anyhow::Result<Built> {
    let section: LampsSection = setup.config.section("lamps")?;
    Built::now(Lamps {
        data: setup.dir.clone(),
        room: section.room,
    })
}

pub const AREAS: &[Listing] = &[Listing {
    name: "lamps",
    kinds: &[],
    commands: NAMES,
    build: &lamps,
}];
