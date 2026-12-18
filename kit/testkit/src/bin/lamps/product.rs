//! Ahjo Lamps, a made-up product for tests of a product's own server: one
//! area and its commands.

use std::time::Duration;

use ahjo_core::{Error, typed_commands};
use ahjo_node_kit::product::Product;
use ahjo_node_kit::{Area, Built, Command, Effect, Listing, Setup};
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
pub struct WaitLamp {}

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

/// Told when a [`WaitLamp`] is under way.
pub static WAITING: tokio::sync::Notify = tokio::sync::Notify::const_new();

struct Lamps {
    room: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LampsSection {
    room: String,
}

impl Area for Lamps {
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
            Command::for_request(Effect::Reads, |_: WaitLamp| async {
                WAITING.notify_one();
                std::future::pending::<Result<LampLit, Error>>().await
            }),
        ]
    }
}

fn lamps(setup: &Setup) -> anyhow::Result<Built> {
    let section: LampsSection = setup.config.section("lamps")?;
    Built::now(Lamps { room: section.room })
}

pub const AREAS: &[Listing] = &[Listing {
    name: "lamps",
    kinds: &[],
    commands: NAMES,
    build: &lamps,
}];
