//! The connections between the servers installed here, and `ahjo connect`.
//!
//! A server that uses another product keeps its connection to it and is its
//! only writer (`ahjo_node_kit::connection`); this only asks it. Two are a
//! pair when they have the same instance name in this machine's config
//! folder, Swarm's node counting as main: Ahjo Desk "grove" and Ahjo Brain
//! "grove", or Swarm and Ahjo Brain "main". Others are connected only by
//! hand, through the server's own `connection_edit`. Desk and Swarm are
//! connected by the Desk app's own setting, not here.
//!
//! `ahjo install` and `ahjo upgrade` offer each pair whose using server is
//! served here ([`offer`]): the server connects only when it has no
//! connection to that product yet, on or off, so neither ever changes one.
//! They say what they connected in one line, naming the app just installed,
//! whose `ahjo connect <app> off` undoes every connection the line names.

use std::time::Duration;

use ahjo_core::connection::{
    ConnectionCreate, ConnectionEdit, ConnectionEdited, ConnectionList, ConnectionsListed,
};
use ahjo_core::{Error, TypedCommand};
use ahjo_node_kit::NodeClient;
use ahjo_node_kit::connection::SWARM_USES;
use ahjo_node_kit::identity::Identity;
use ahjo_node_kit::product::{Instance, PRODUCTS, Place, Product};
use axum::http::Method;
use serde_json::{Value, json};

use super::product::{files, folder, well_named};

pub const USAGE: &str = "usage: ahjo connect swarm|desk|brain [NAME] on|off [--json]";

pub const HELP: &str = "usage: ahjo connect swarm|desk|brain [NAME] on|off [--json]
Turn on or off every connection between that app and the apps installed
here with the same NAME (default main; Swarm is main): Ahjo Desk and Swarm
each use an Ahjo Brain. ahjo install connects them once, and says this is
how to undo it; install and upgrade never turn one back on. The server
that uses a connection keeps it, so it must be running. A connection to
an instance of another name is left as it is. Desk and Swarm connect in
the Desk app's settings.

  --json  the answer as JSON";

/// How long a server has to answer an offer or a change.
const WAIT: Duration = Duration::from_secs(5);

/// An app whose server is installed by `ahjo install`.
#[derive(Clone, Copy, Debug)]
pub(super) enum App {
    Swarm,
    Product(Product),
}

impl App {
    fn named(word: &str) -> Option<App> {
        match word {
            "swarm" => Some(App::Swarm),
            _ => (PRODUCTS.iter())
                .find(|product| product.name == word)
                .map(|product| App::Product(*product)),
        }
    }

    fn name(self) -> &'static str {
        match self {
            App::Swarm => "swarm",
            App::Product(product) => product.name,
        }
    }

    fn title(self) -> &'static str {
        match self {
            App::Swarm => "Ahjo Swarm",
            App::Product(product) => product.title,
        }
    }

    fn uses(self) -> &'static [Product] {
        match self {
            App::Swarm => SWARM_USES,
            App::Product(product) => product.uses,
        }
    }

    fn is(self, other: App) -> bool {
        self.name() == other.name()
    }
}

/// A server installed here that uses `product`'s instance of its own name.
struct Pair {
    user: User,
    product: Product,
}

/// A server served here: Swarm's node, at its address while it runs, or
/// an instance.
#[derive(Clone)]
enum User {
    Swarm(Option<String>),
    Instance(Box<Instance>),
}

impl User {
    fn app(&self) -> App {
        match self {
            User::Swarm(_) => App::Swarm,
            User::Instance(instance) => App::Product(instance.product),
        }
    }

    fn name(&self) -> &str {
        match self {
            User::Swarm(_) => "main",
            User::Instance(instance) => &instance.name,
        }
    }

    /// As a line names it.
    fn who(&self) -> String {
        match self {
            User::Swarm(_) => "Ahjo Swarm".into(),
            User::Instance(instance) => {
                format!("{} \"{}\"", instance.product.title, instance.name)
            }
        }
    }

    /// Runs `request` on this server.
    async fn ask<C: TypedCommand>(&self, request: &C) -> Result<C::Output, Error> {
        match self {
            User::Instance(instance) => instance.call(request).await,
            User::Swarm(None) => Err(Error::new("no_server", "Ahjo Swarm is not running")),
            User::Swarm(Some(at)) => {
                let body = serde_json::to_value(request)
                    .map_err(|e| Error::new("internal", format!("{}: {e}", C::NAME)))?;
                let silent = |why: String| {
                    Error::new(
                        "no_server",
                        format!("Swarm's node does not answer at {at}: {why}"),
                    )
                };
                let client = NodeClient::new(Some(&format!("http://{at}/")))
                    .map_err(|e| silent(format!("{e:#}")))?;
                let path = format!("/api/call/{}", C::NAME);
                let asked = client.request(Method::POST, &path, Some(body), None);
                let answer = match tokio::time::timeout(WAIT, asked).await {
                    Ok(Ok((answer, _))) => answer,
                    Ok(Err(error)) => {
                        return Err(match error.downcast::<ahjo_node_kit::NodeError>() {
                            Ok(refused) => Error::new(refused.code, refused.message),
                            Err(error) => silent(format!("{error:#}")),
                        });
                    }
                    Err(_) => return Err(silent(format!("nothing within {} s", WAIT.as_secs()))),
                };
                serde_json::from_value(answer)
                    .map_err(|e| Error::new("internal", format!("{} answer: {e}", C::NAME)))
            }
        }
    }
}

impl Pair {
    fn names(&self, app: App) -> bool {
        self.user.app().is(app) || App::Product(self.product).is(app)
    }

    fn json(&self) -> Value {
        json!({
            "user": self.user.app().name(),
            "instance": self.user.name(),
            "product": self.product.name,
        })
    }
}

/// The pairs installed here whose using server is served here, and the
/// instance files that do not read, which may be of one. Swarm's node is
/// the one whose folder is this config folder: it records its address there
/// while it runs. With `peer_here`, only pairs whose used instance has its
/// file here; without, also those whose file is gone, for an undo.
struct Found {
    pairs: Vec<Pair>,
    unread: Vec<String>,
}

fn pairs(peer_here: bool) -> Result<Found, Error> {
    let config = Identity::config_dir().map_err(|e| Error::new("no_home", format!("{e:#}")))?;
    let mut users = Vec::new();
    let mut unread = Vec::new();
    match ahjo_node_kit::address::recorded(&config) {
        Some(at) => users.push(User::Swarm(Some(at))),
        None if Identity::made_in(&config) => users.push(User::Swarm(None)),
        None => {}
    }
    for product in PRODUCTS.iter().filter(|product| !product.uses.is_empty()) {
        for file in files(&folder(*product)?)? {
            match Instance::load(*product, &file) {
                Ok(instance) if matches!(instance.place, Place::Here(_)) => {
                    users.push(User::Instance(Box::new(instance)));
                }
                Ok(_) => {}
                Err(error) => unread.push(error.message),
            }
        }
    }
    let mut pairs = Vec::new();
    for user in users {
        for product in user.app().uses() {
            let file = folder(*product)?.join(format!("{}.toml", user.name()));
            if !peer_here || file.exists() {
                let user = user.clone();
                let product = *product;
                pairs.push(Pair { user, product });
            }
        }
    }
    Ok(Found { pairs, unread })
}

/// The pairs `app`'s instance `name` is one side of.
fn pairs_of(app: App, name: &str, peer_here: bool) -> Result<Found, Error> {
    let mut found = pairs(peer_here)?;
    (found.pairs).retain(|pair| pair.names(app) && pair.user.name() == name);
    Ok(found)
}

/// What offering the connections did: the lines to print, and the pairs
/// connected and not.
#[derive(Default)]
pub(super) struct Offered {
    pub lines: Vec<String>,
    pub connected: Vec<Value>,
    pub not_connected: Vec<Value>,
}

impl Offered {
    /// Nothing was offered: what is installed here could not be read.
    fn failed(error: Error) -> Offered {
        Offered {
            lines: vec![format!("Nothing was connected: {}", error.message)],
            connected: Vec::new(),
            not_connected: vec![json!({ "why": error.message })],
        }
    }

    /// Instance files that do not read, whose servers may use another
    /// product: said, since they were offered nothing.
    fn unread(&mut self, unread: &[String]) {
        for why in unread {
            self.lines.push(format!("Not offered a connection: {why}"));
            self.not_connected.push(json!({ "why": why }));
        }
    }
}

/// Offers each connection `app`'s instance `name`, just installed, is one
/// side of, and says in one line what it connected.
pub(super) async fn offer(app: App, name: &str) -> Offered {
    let found = match pairs_of(app, name, true) {
        Ok(found) => found,
        Err(error) => return Offered::failed(error),
    };
    let mut offered = Offered::default();
    offered.unread(&found.unread);
    let pairs: Vec<&Pair> = found.pairs.iter().collect();
    if offer_each(&pairs, &mut offered).await {
        offered.lines.insert(0, announce(app, name));
    }
    offered
}

/// Offers every pair installed here, as an upgrade does: one line for each
/// product instance used that it connected something to.
pub(super) async fn offer_every() -> Offered {
    let found = match pairs(true) {
        Ok(found) => found,
        Err(error) => return Offered::failed(error),
    };
    let mut offered = Offered::default();
    offered.unread(&found.unread);
    let mut used: Vec<(Product, &str)> = Vec::new();
    for pair in &found.pairs {
        let at = (pair.product, pair.user.name());
        if !used.iter().any(|(p, n)| p.name == at.0.name && *n == at.1) {
            used.push(at);
        }
    }
    for (product, name) in used {
        let these: Vec<&Pair> = (found.pairs.iter())
            .filter(|pair| pair.product.name == product.name && pair.user.name() == name)
            .collect();
        let mut one = Offered::default();
        if offer_each(&these, &mut one).await {
            offered.lines.push(announce(App::Product(product), name));
        }
        offered.lines.extend(one.lines);
        offered.connected.extend(one.connected);
        offered.not_connected.extend(one.not_connected);
    }
    offered
}

/// Offers each of `pairs`; whether any was connected.
async fn offer_each(pairs: &[&Pair], offered: &mut Offered) -> bool {
    let mut any = false;
    for pair in pairs {
        let request = ConnectionCreate {
            product: pair.product.name.to_owned(),
            instance: pair.user.name().to_owned(),
        };
        match pair.user.ask(&request).await {
            Ok(answer) if answer.connected => {
                any = true;
                offered.connected.push(pair.json());
            }
            Ok(_) => {}
            Err(error) => {
                offered.lines.push(format!(
                    "{} is not connected to {} \"{}\": {}. ahjo upgrade tries again.",
                    pair.user.who(),
                    pair.product.title,
                    pair.user.name(),
                    error.message
                ));
                let mut row = pair.json();
                row["why"] = json!(error.message);
                offered.not_connected.push(row);
            }
        }
    }
    any
}

/// The one line that says `app`'s instance `name` was connected.
fn announce(app: App, name: &str) -> String {
    let (title, named) = match name {
        "main" => (app.title().to_owned(), String::new()),
        name => (format!("{} \"{name}\"", app.title()), format!(" {name}")),
    };
    format!(
        "{title} found and connected. Undo: ahjo connect {}{named} off, or turn it off in settings.",
        app.name()
    )
}

/// The connections the servers here have, on or off, as each says itself:
/// a line and a record of each. A server that does not answer has its own
/// line in `ahjo installed`, and none here. All are asked at once: each may
/// wait for the server it uses.
pub(super) async fn listed() -> Result<Vec<(String, Value)>, Error> {
    let asked: Vec<_> = (pairs(false)?.pairs.into_iter())
        .map(|pair| {
            tokio::spawn(async move {
                let said = pair.user.ask(&ConnectionList {}).await;
                (pair, said)
            })
        })
        .collect();
    let mut listed = Vec::new();
    for asked in asked {
        let (pair, said) = asked
            .await
            .map_err(|e| Error::new("internal", format!("asking for connections: {e}")))?;
        let said = match said {
            Ok(said) => said,
            Err(error) if error.code == "no_server" => continue,
            Err(error) => {
                let line = format!(
                    "{}: its connections did not read: {}",
                    pair.user.who(),
                    error.message
                );
                let mut record = pair.json();
                record["error"] = json!(error);
                listed.push((line, record));
                continue;
            }
        };
        let row = (said.connections.into_iter()).find(|row| row.product == pair.product.name);
        let Some((row, to)) = row.and_then(|row| row.instance.clone().map(|to| (row, to))) else {
            continue;
        };
        let state = match (row.on, row.working, &row.why) {
            (false, ..) => "off".to_owned(),
            (true, true, _) => "working".to_owned(),
            (true, false, Some(why)) => format!("not working: {why}"),
            (true, false, None) => "not working".to_owned(),
        };
        let line = format!(
            "{} uses {} \"{to}\": {state}",
            pair.user.who(),
            pair.product.title
        );
        listed.push((
            line,
            json!({
                "user": pair.user.app().name(),
                "instance": pair.user.name(),
                "product": pair.product.name,
                "to": to,
                "on": row.on,
                "working": row.working,
                "why": row.why,
            }),
        ));
    }
    Ok(listed)
}

/// Runs `ahjo connect ...`.
pub(super) async fn run(args: &[String]) -> Result<Value, Error> {
    let bad = |why: String| Error::new("bad_arguments", format!("{why}\n{USAGE}"));
    let words: Vec<&String> = args.iter().filter(|word| *word != "--json").collect();
    if let Some(flag) = words.iter().find(|word| word.starts_with("--")) {
        return Err(bad(format!("unknown flag {flag}")));
    }
    let (app, name, on) = match words[..] {
        [app, on] => (app, "main", on),
        [app, name, on] => (app, name.as_str(), on),
        _ => return Err(bad("name an app, and on or off".into())),
    };
    let app = App::named(app).ok_or_else(|| bad(format!("{app} is not swarm, desk or brain")))?;
    if matches!(app, App::Swarm) && name != "main" {
        return Err(bad("Swarm has no instances: name none".into()));
    }
    if !well_named(name) {
        return Err(bad(format!(
            "{name}: an instance's name is lowercase letters, digits and hyphens"
        )));
    }
    let on = match on.as_str() {
        "on" => true,
        "off" => false,
        other => return Err(bad(format!("{other}: on or off"))),
    };
    // An undo reaches a connection whose instance is gone too.
    let found = pairs_of(app, name, on)?;
    if let Some(why) = found.unread.first() {
        return Err(Error::new("bad_config", why.clone()));
    }
    if found.pairs.is_empty() {
        let who = match app {
            App::Swarm => app.title().to_owned(),
            App::Product(product) => format!("{} \"{name}\"", product.title),
        };
        return Err(Error::new(
            "nothing_to_connect",
            format!("nothing installed here connects with {who}"),
        ));
    }
    let mut lines = Vec::new();
    let mut rows = Vec::new();
    let mut failed = None;
    for pair in &found.pairs {
        let (who, used) = (
            pair.user.who(),
            format!("{} \"{}\"", pair.product.title, pair.user.name()),
        );
        let mut row = pair.json();
        match set(pair, on).await {
            Ok(Set::To(to)) => {
                lines.push(match (to.changed, on) {
                    (true, true) => format!("Connected {who} to {used}."),
                    (true, false) => format!("Disconnected {who} from {used}."),
                    (false, true) => format!("{who} was already connected to {used}."),
                    (false, false) => format!("{who} was already disconnected from {used}."),
                });
                row["on"] = json!(to.connection.on);
                row["changed"] = json!(to.changed);
            }
            Ok(Set::Left(other)) => {
                lines.push(format!(
                    "Left {who} as it is: it uses {} \"{other}\".",
                    pair.product.title
                ));
                row["left"] = json!(other);
            }
            Err(error) => {
                lines.push(format!("{who}: {}", error.message));
                row["error"] = json!(error);
                failed.get_or_insert(error.code);
            }
        }
        rows.push(row);
    }
    let summary = lines.join("\n");
    match failed {
        Some(code) => Err(Error::new(code, summary)),
        None => Ok(json!({ "summary": summary, "connections": rows })),
    }
}

enum Set {
    To(ConnectionEdited),
    /// Its connection names another instance, which this leaves.
    Left(String),
}

/// Turns `pair` on or off, leaving a connection to another instance: its
/// server turns off only the instance named, and before turning one on this
/// looks at which it has.
async fn set(pair: &Pair, on: bool) -> Result<Set, Error> {
    let name = pair.user.name();
    if on {
        let listed: ConnectionsListed = pair.user.ask(&ConnectionList {}).await?;
        let other = (listed.connections.iter())
            .find(|row| row.product == pair.product.name)
            .and_then(|row| row.instance.clone())
            .filter(|instance| instance != name);
        if let Some(other) = other {
            return Ok(Set::Left(other));
        }
    }
    let request = ConnectionEdit {
        product: pair.product.name.to_owned(),
        instance: name.to_owned(),
        on,
    };
    let edited = pair.user.ask(&request).await?;
    match edited.connection.instance == name {
        true => Ok(Set::To(edited)),
        false => Ok(Set::Left(edited.connection.instance)),
    }
}
