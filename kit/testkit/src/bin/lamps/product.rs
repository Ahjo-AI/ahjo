//! Ahjo Lamps, a made-up product for tests of a product's own server: one
//! area and its commands, in three releases ([`release`]). Between them
//! lighting a lamp changed for real: the first has `lamp_light`, the second
//! `lamp_set` beside it, and the third only `lamp_set`.

use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use ahjo_core::{Error, typed_commands};
use ahjo_node_kit::product::{Product, Release};
use ahjo_node_kit::{Area, BoxFuture, Build, Built, Command, Effect, Listing, Setup};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const LAMPS: Product = Product {
    name: "lamps",
    title: "Ahjo Lamps",
    app: "ahjo-lamps",
    port: 7399,
    release: Release {
        version: "1.0.0",
        serves: "1.0.0",
    },
    uses: &[],
    door: true,
};

/// Lamps as its release `number`, 1 to 3, has it; 0 is the first release
/// as this build, for a test that needs a server of its own release.
pub fn release(number: usize) -> (Product, &'static [Listing]) {
    let (version, serves, areas) = match number {
        0 => (Release::THIS.version, Release::THIS.serves, AREAS),
        1 => ("1.0.0", "1.0.0", AREAS),
        2 => ("1.1.0", "1.0.0", SECOND),
        _ => ("1.2.0", "1.1.0", THIRD),
    };
    let release = Release { version, serves };
    (Product { release, ..LAMPS }, areas)
}

/// Light one lamp.
#[derive(Serialize, Deserialize, JsonSchema)]
pub struct LightLamp {
    pub lamp: String,
}

/// Light one lamp as brightly as asked.
#[derive(Serialize, Deserialize, JsonSchema)]
pub struct SetLamp {
    pub lamp: String,
    pub percent: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shade: Option<Shade>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct Shade {
    pub colour: String,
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
    LightLamp => "lamp_light", LampLit;
    WaitLamp => "lamp_wait", LampLit, timeout Duration::from_millis(50);
    SetLamp => "lamp_set", LampLit;
}

/// Told when a [`WaitLamp`] that tells is under way.
pub static WAITING: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// The file in its data folder with a line for each lamp lit.
pub const LIT: &str = "lit";

/// The file the area writes in its data folder as it stops.
pub const STOPPED: &str = "stopped";

struct Lamps {
    names: &'static [&'static str],
    data: PathBuf,
    room: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LampsSection {
    room: String,
}

impl Lamps {
    fn light(&self) -> impl Fn(String) -> Result<LampLit, Error> + Clone + 'static {
        let (room, lit) = (self.room.clone(), self.data.join(LIT));
        move |lamp| {
            if lamp == "broken" {
                return Err(Error::new("not_found", "no lamp is called broken"));
            }
            let mut lit = std::fs::File::options()
                .create(true)
                .append(true)
                .open(&lit)
                .unwrap();
            writeln!(lit, "{lamp}").unwrap();
            if lamp == "cracked" {
                // After the write, in the words of a request not taken.
                return Err(Error::new("invalid_argument", "unknown arguments: lamp"));
            }
            let room = room.clone();
            Ok(LampLit { lamp, room })
        }
    }
}

impl Area for Lamps {
    fn stop(&self) -> BoxFuture<'_, ()> {
        let written = std::fs::write(self.data.join(STOPPED), "");
        Box::pin(async move { written.unwrap() })
    }

    fn commands(&self) -> Vec<Command> {
        let (light, set) = (self.light(), self.light());
        let mut commands = vec![
            Command::for_request(Effect::Sets, move |asked: LightLamp| {
                let lit = light(asked.lamp);
                async move { lit }
            }),
            Command::for_request(Effect::Sets, move |asked: SetLamp| {
                let lit = set(asked.lamp);
                async move { lit }
            }),
            Command::for_request(Effect::Reads, |asked: WaitLamp| async move {
                if asked.tells {
                    WAITING.notify_one();
                }
                std::future::pending::<Result<LampLit, Error>>().await
            }),
        ];
        commands.retain(|command| self.names.contains(&command.name));
        commands
    }
}

fn lamps(setup: &Setup, names: &'static [&'static str]) -> anyhow::Result<Built> {
    let section: LampsSection = setup.config.section("lamps")?;
    Built::now(Lamps {
        names,
        data: setup.dir.clone(),
        room: section.room,
    })
}

pub const NAMES: &[&str] = &["lamp_light", "lamp_wait"];
const BOTH: &[&str] = &["lamp_light", "lamp_set", "lamp_wait"];
const SET_ONLY: &[&str] = &["lamp_set", "lamp_wait"];

/// The first release's.
pub const AREAS: &[Listing] = &[area(NAMES, &|setup| lamps(setup, NAMES))];
const SECOND: &[Listing] = &[area(BOTH, &|setup| lamps(setup, BOTH))];
const THIRD: &[Listing] = &[area(SET_ONLY, &|setup| lamps(setup, SET_ONLY))];

const fn area(commands: &'static [&'static str], build: Build) -> Listing {
    Listing {
        name: "lamps",
        kinds: &[],
        commands,
        build,
    }
}
