//! A server's connections to the servers of other products
//! (`ahjo_core::connection`): Ahjo Desk's server and Swarm's node each use
//! an Ahjo Brain. The server that uses a connection keeps it, in its data
//! folder's `connections.json`, and is its only writer: only its commands
//! change it, and only while it holds the folder. One entry for each product
//! it uses, naming that product's instance and whether it is on:
//!
//! ```json
//! {"schema": 1, "connections": {"brain": {"instance": "main", "on": true}}}
//! ```
//!
//! An instance is found by its name in this machine's config folder
//! ([`Instance::find`]), which says where its server is. One that is gone
//! is a connection that does not work, never a reason to use another.
//!
//! `connection_create` connects only a product with no entry, so `ahjo
//! install` and `ahjo upgrade`, which offer, never change one: what the user
//! turned off stays off.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ahjo_core::Error;
use ahjo_core::connection::{
    Connection, ConnectionCreate, ConnectionCreated, ConnectionEdit, ConnectionEdited,
    ConnectionList, ConnectionListed, ConnectionsListed,
};
use serde::{Deserialize, Serialize};

use crate::product::{BRAIN, Instance, Product};
use crate::{Command, Effect};

/// The products Swarm's node uses.
pub const SWARM_USES: &[Product] = &[BRAIN];

/// The group a product's server serves these commands in, beside its
/// areas'; Swarm's node serves them among its own.
pub const GROUP: &str = "connection";

/// The file in a server's data folder that keeps its connections.
pub const FILE: &str = "connections.json";

const SCHEMA: u32 = 1;

#[derive(Default, Deserialize, Serialize)]
struct Kept {
    schema: u32,
    connections: BTreeMap<String, Entry>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Entry {
    instance: String,
    on: bool,
}

/// The connection to `product` the server with data folder `data` keeps:
/// none when it never had one.
pub fn read(data: &Path, product: Product) -> Result<Option<Connection>, Error> {
    let kept = load(data)?;
    Ok(kept.connections.get(product.name).map(|entry| Connection {
        product: product.name.to_owned(),
        instance: entry.instance.clone(),
        on: entry.on,
    }))
}

/// The instance of `product` the server with data folder `data` is
/// connected to: none when off or never connected; `no_instance` when this
/// machine has no instance of that name now. Never another instance.
pub fn peer(data: &Path, product: Product) -> Result<Option<Instance>, Error> {
    match read(data, product)? {
        Some(connection) if connection.on => {
            Instance::find(product, Some(&connection.instance)).map(Some)
        }
        _ => Ok(None),
    }
}

/// [`peer`] with the product's instances in `folder`.
#[cfg(test)]
fn peer_in(data: &Path, product: Product, folder: &Path) -> Result<Option<Instance>, Error> {
    match read(data, product)? {
        Some(connection) if connection.on => {
            crate::product::find_in(product, folder, Some(&connection.instance)).map(Some)
        }
        _ => Ok(None),
    }
}

/// The commands of the server `who` (as the user calls it), which uses
/// `uses` and keeps everything in `data`.
pub(crate) fn commands(who: &'static str, data: PathBuf, uses: &'static [Product]) -> Vec<Command> {
    let store = Arc::new(Store {
        who,
        data,
        uses,
        writing: Mutex::new(()),
    });
    let listed = store.clone();
    let offered = store.clone();
    vec![
        Command::for_request(Effect::Reads, move |_: ConnectionList| {
            let store = listed.clone();
            async move { store.list().await }
        }),
        Command::for_request(Effect::Writes, move |asked: ConnectionCreate| {
            let answer = offered.offer(&asked.product, &asked.instance);
            async move { answer }
        }),
        Command::for_request(Effect::Sets, move |asked: ConnectionEdit| {
            let answer = store.set(&asked.product, &asked.instance, asked.on);
            async move { answer }
        }),
    ]
}

struct Store {
    who: &'static str,
    data: PathBuf,
    uses: &'static [Product],
    /// Held across each read and write, so two changes never cross.
    writing: Mutex<()>,
}

impl Store {
    async fn list(&self) -> Result<ConnectionsListed, Error> {
        let kept = load(&self.data)?;
        let mut connections = Vec::new();
        for product in self.uses {
            let entry = kept.connections.get(product.name);
            let mut row = ConnectionListed {
                product: product.name.to_owned(),
                instance: entry.map(|entry| entry.instance.clone()),
                on: entry.is_some_and(|entry| entry.on),
                working: false,
                why: None,
            };
            if let Some(entry) = entry.filter(|entry| entry.on) {
                let answered = match Instance::find(*product, Some(&entry.instance)) {
                    Ok(instance) => instance.answers().await,
                    Err(error) => Err(error),
                };
                match answered {
                    Ok(()) => row.working = true,
                    Err(error) => row.why = Some(error.message),
                }
            }
            connections.push(row);
        }
        Ok(ConnectionsListed { connections })
    }

    fn offer(&self, product: &str, instance: &str) -> Result<ConnectionCreated, Error> {
        let product = self.used(product, instance)?;
        let _writing = self.writing.lock().unwrap_or_else(|e| e.into_inner());
        let mut kept = load(&self.data)?;
        if let Some(entry) = kept.connections.get(product.name) {
            return Ok(ConnectionCreated {
                connected: false,
                connection: entry.of(product),
            });
        }
        let entry = Entry {
            instance: instance.to_owned(),
            on: true,
        };
        kept.connections
            .insert(product.name.to_owned(), entry.clone());
        store(&self.data, &kept)?;
        Ok(ConnectionCreated {
            connected: true,
            connection: entry.of(product),
        })
    }

    fn set(&self, product: &str, instance: &str, on: bool) -> Result<ConnectionEdited, Error> {
        let product = self.used(product, instance)?;
        let _writing = self.writing.lock().unwrap_or_else(|e| e.into_inner());
        let mut kept = load(&self.data)?;
        // Off for an instance it is not connected to leaves the one it is.
        if let Some(was) = kept.connections.get(product.name)
            && !on
            && was.instance != instance
        {
            return Ok(ConnectionEdited {
                changed: false,
                connection: was.of(product),
            });
        }
        let entry = Entry {
            instance: instance.to_owned(),
            on,
        };
        let changed = (kept.connections.get(product.name))
            .is_none_or(|was| was.instance != entry.instance || was.on != on);
        if changed {
            kept.connections
                .insert(product.name.to_owned(), entry.clone());
            store(&self.data, &kept)?;
        }
        Ok(ConnectionEdited {
            changed,
            connection: entry.of(product),
        })
    }

    /// The product named, if this server uses it, and an instance's name.
    fn used(&self, product: &str, instance: &str) -> Result<Product, Error> {
        if !crate::product::well_named(instance) {
            return Err(Error::new(
                "bad_arguments",
                format!(
                    "{instance:?}: an instance's name is lowercase letters, digits and hyphens"
                ),
            ));
        }
        let names: Vec<&str> = self.uses.iter().map(|used| used.name).collect();
        (self.uses.iter().find(|used| used.name == product).copied()).ok_or_else(|| {
            Error::new(
                "unknown_product",
                match names.is_empty() {
                    true => format!("{} connects to no other product", self.who),
                    false => format!(
                        "{} connects to {}, not {product}",
                        self.who,
                        names.join(" and ")
                    ),
                },
            )
        })
    }
}

impl Entry {
    fn of(&self, product: Product) -> Connection {
        Connection {
            product: product.name.to_owned(),
            instance: self.instance.clone(),
            on: self.on,
        }
    }
}

fn load(data: &Path) -> Result<Kept, Error> {
    let path = data.join(FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Kept {
                schema: SCHEMA,
                ..Kept::default()
            });
        }
        Err(error) => {
            return Err(Error::new(
                "io",
                format!("reading {}: {error}", path.display()),
            ));
        }
    };
    let kept: Kept = serde_json::from_str(&text).map_err(|error| {
        Error::new(
            "bad_connections",
            format!("{} does not read: {error}", path.display()),
        )
    })?;
    // A name that is no instance's would be read as a path, or as none.
    if let Some((product, entry)) =
        (kept.connections.iter()).find(|(_, entry)| !crate::product::well_named(&entry.instance))
    {
        return Err(Error::new(
            "bad_connections",
            format!(
                "{} names {:?} for {product}, which is no instance's name",
                path.display(),
                entry.instance
            ),
        ));
    }
    if kept.schema != SCHEMA {
        return Err(Error::new(
            "bad_connections",
            format!(
                "{} is of schema {}, which this build does not read; upgrade it",
                path.display(),
                kept.schema
            ),
        ));
    }
    Ok(kept)
}

/// Writes the whole file anew, so a reader never meets half of it.
fn store(data: &Path, kept: &Kept) -> Result<(), Error> {
    let path = data.join(FILE);
    let next = data.join(format!("{FILE}.next"));
    let failed =
        |error: std::io::Error| Error::new("io", format!("writing {}: {error}", path.display()));
    let text = serde_json::to_string_pretty(kept).expect("connections encode");
    std::fs::create_dir_all(data).map_err(failed)?;
    std::fs::write(&next, format!("{text}\n")).map_err(failed)?;
    std::fs::rename(&next, &path).map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(data: &Path) -> Store {
        Store {
            who: "Ahjo Desk",
            data: data.to_owned(),
            uses: &[BRAIN],
            writing: Mutex::new(()),
        }
    }

    #[test]
    fn an_offer_connects_only_where_there_is_no_connection_on_or_off() {
        let dir = tempfile::tempdir().unwrap();
        let desk = store(dir.path());
        assert_eq!(read(dir.path(), BRAIN).unwrap(), None);

        let first = desk.offer("brain", "main").unwrap();
        assert!(first.connected);
        assert!(first.connection.on);
        // Offered again, or of another instance, it stays as it is.
        for instance in ["main", "grove"] {
            let again = desk.offer("brain", instance).unwrap();
            assert!(!again.connected);
            assert_eq!(again.connection.instance, "main");
        }

        // Turned off, an offer leaves it off.
        let off = desk.set("brain", "main", false).unwrap();
        assert!(off.changed);
        assert!(!desk.offer("brain", "main").unwrap().connected);
        let kept = read(dir.path(), BRAIN).unwrap().unwrap();
        assert_eq!((kept.instance.as_str(), kept.on), ("main", false));
        assert!(peer(dir.path(), BRAIN).unwrap().is_none());
        assert!(!desk.set("brain", "main", false).unwrap().changed);
        assert!(desk.set("brain", "main", true).unwrap().changed);

        // Off for another instance leaves this one; on for it moves there.
        let left = desk.set("brain", "grove", false).unwrap();
        assert!(!left.changed);
        assert_eq!(
            (left.connection.instance.as_str(), left.connection.on),
            ("main", true)
        );
        let moved = desk.set("brain", "grove", true).unwrap();
        assert!(moved.changed);
        assert_eq!(read(dir.path(), BRAIN).unwrap().unwrap().instance, "grove");
    }

    #[test]
    fn a_peer_is_the_instance_named_and_never_another() {
        let dir = tempfile::tempdir().unwrap();
        let (data, folder) = (dir.path().join("data"), dir.path().join("brain"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("grove.toml"), "[server]\ndata = \"grove\"\n").unwrap();
        let desk = store(&data);
        assert!(peer_in(&data, BRAIN, &folder).unwrap().is_none());
        desk.offer("brain", "main").unwrap();
        // main is gone and grove is the only brain here: still not grove.
        let gone = peer_in(&data, BRAIN, &folder).unwrap_err();
        assert_eq!(gone.code, "no_instance");
        assert!(gone.message.contains("main"), "{gone}");
        std::fs::write(folder.join("main.toml"), "[server]\ndata = \"main\"\n").unwrap();
        let found = peer_in(&data, BRAIN, &folder).unwrap().unwrap();
        assert_eq!(found.name, "main");
    }

    #[test]
    fn an_off_set_before_any_offer_keeps_the_offer_away() {
        let dir = tempfile::tempdir().unwrap();
        let desk = store(dir.path());
        desk.set("brain", "main", false).unwrap();
        let offered = desk.offer("brain", "main").unwrap();
        assert!(!offered.connected);
        assert!(!offered.connection.on);
    }

    #[test]
    fn only_a_product_it_uses_and_a_plain_name_are_taken() {
        let dir = tempfile::tempdir().unwrap();
        let desk = store(dir.path());
        assert_eq!(
            desk.offer("desk", "main").unwrap_err().code,
            "unknown_product"
        );
        for name in ["../main", "Main", "", "/tmp/brain.toml"] {
            assert_eq!(
                desk.offer("brain", name).unwrap_err().code,
                "bad_arguments",
                "{name}"
            );
        }
        let brain = Store {
            who: "Ahjo Brain",
            uses: &[],
            ..store(dir.path())
        };
        let refused = brain.offer("brain", "main").unwrap_err();
        assert!(refused.message.contains("no other product"), "{refused}");
        assert!(!dir.path().join(FILE).exists());
    }

    #[test]
    fn a_file_it_cannot_read_is_said_and_never_written_over() {
        let dir = tempfile::tempdir().unwrap();
        let desk = store(dir.path());
        std::fs::write(
            dir.path().join(FILE),
            "{\"schema\": 2, \"connections\": {}}",
        )
        .unwrap();
        assert_eq!(
            desk.offer("brain", "main").unwrap_err().code,
            "bad_connections"
        );
        for name in ["", "../brain/main", "/tmp/brain.toml"] {
            let text = format!(
                "{{\"schema\": 1, \"connections\": {{\"brain\": {{\"instance\": {name:?}, \"on\": true}}}}}}"
            );
            std::fs::write(dir.path().join(FILE), text).unwrap();
            assert_eq!(read(dir.path(), BRAIN).unwrap_err().code, "bad_connections");
            assert_eq!(peer(dir.path(), BRAIN).unwrap_err().code, "bad_connections");
        }
        std::fs::write(dir.path().join(FILE), "not json").unwrap();
        assert_eq!(
            desk.set("brain", "main", false).unwrap_err().code,
            "bad_connections"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join(FILE)).unwrap(),
            "not json"
        );
    }
}
