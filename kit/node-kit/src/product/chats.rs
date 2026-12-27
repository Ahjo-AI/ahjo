//! A product server's door for chats outside this machine (SECURITY.md, A
//! Brain server's door for chats): `[server] connectors` is an address of
//! its own, which answers MCP at `/mcp` and nothing else. Every message needs
//! the token of a connector, which the user makes with a command on the
//! server's own address and may end at once. A connector is offered only the
//! tools for what it may do: those that read, that ask the user's agent, or
//! that write.
//!
//! The data folder has the list, `connectors.json`, with each token's hash
//! only, and the record of the calls, `connector-calls.jsonl`, which never
//! has what was asked or answered. This server is the only writer of both.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ahjo_core::connector::{
    Connector, ConnectorAdd, ConnectorAdded, ConnectorList, ConnectorRevoke, ConnectorRevoked,
    ConnectorsListed, May,
};
use ahjo_core::{Error, NodeId};
use axum::Router;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use super::{Product, well_named};
use crate::config::NodeSection;
use crate::mcp::{self, Mcp, Once};
use crate::{AgentTools, Command, Effect};

/// What their commands begin with, which no area may be called.
pub(crate) const GROUP: &str = "connector";

const LIST: &str = "connectors.json";
const CALLS: &str = "connector-calls.jsonl";
const SCHEMA: u32 = 1;

/// How many calls, and how many questions among them, all connectors have
/// under way at most.
const MOST_CALLS: usize = 8;
const MOST_ASKS: usize = 1;
/// How many of those calls one connector has at most, so that it alone never
/// shuts the others out.
const MOST_EACH: usize = 6;
/// How many messages of any kind they have under way at most, and how many
/// connections the door has.
const MOST_MESSAGES: usize = 32;
pub(super) const MOST_CONNECTIONS: usize = 64;
/// How many idempotency keys are kept for each connector.
const MOST_KEYS: usize = 256;
/// The largest message, and how long it may take to come.
const MOST_BYTES: usize = 1 << 20;
pub(super) const COMES_WITHIN: Duration = Duration::from_secs(30);
/// Messages without a token that counts are told in one line for each of
/// these, so that nobody fills the disk with them.
const REFUSED_EACH: Duration = Duration::from_secs(60);
const DAYS: u32 = 365;
const MOST_DAYS: u32 = 3650;

/// The connectors of one server, whether or not it has the door.
pub(crate) struct Chats {
    product: Product,
    instance: String,
    node: NodeId,
    data: PathBuf,
    /// Every tool that some connector may be offered.
    offered: Vec<AgentTools>,
    /// The list, or why it does not read: then nobody is let in, and
    /// nothing is written over it.
    list: Mutex<Result<Vec<Arc<One>>, String>>,
    limits: Arc<Limits>,
    refused: Mutex<Refused>,
    /// Where the door is, once it is open.
    url: std::sync::OnceLock<String>,
}

/// What every connector's calls share.
struct Limits {
    title: &'static str,
    messages: Semaphore,
    calls: Arc<Semaphore>,
    asks: Arc<Semaphore>,
    record: Record,
}

/// One connector and the tools it is offered.
struct One {
    status: Arc<Status>,
    mcp: Mcp,
}

struct Status {
    kept: Kept,
    now: Mutex<Now>,
    /// Its own part of [`Limits::calls`].
    calls: Arc<Semaphore>,
    /// Kept here, within the limits and the record: a repeat is a call too.
    once: Once,
}

#[derive(Default)]
struct Now {
    revoked: Option<Timestamp>,
    used: Option<Timestamp>,
    /// It was revoked, and the record does not say so yet.
    is_untold: bool,
}

/// One connector in the file.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    name: String,
    /// The hash of its token. The token is random, so it needs no slow one.
    sha256: String,
    may: Vec<May>,
    made: Timestamp,
    expires: Timestamp,
    revoked: Option<Timestamp>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Listed {
    schema: u32,
    connectors: Vec<Kept>,
}

#[derive(Default)]
struct Refused {
    /// Since the last line of them.
    count: u64,
    told: Option<Instant>,
}

impl Chats {
    pub(crate) fn open(
        product: Product,
        instance: &str,
        node: NodeId,
        data: &Path,
        offered: Vec<AgentTools>,
    ) -> Result<Arc<Chats>, Error> {
        let chats = Chats {
            product,
            instance: instance.to_owned(),
            node,
            data: data.to_owned(),
            offered,
            list: Mutex::new(Ok(Vec::new())),
            limits: Arc::new(Limits::new(product.title, data.join(CALLS))),
            refused: Mutex::default(),
            url: std::sync::OnceLock::new(),
        };
        let used = last_used(&data.join(CALLS));
        let list = match load(&data.join(LIST)) {
            Ok(kept) => Ok((kept.into_iter())
                .map(|kept| chats.one(kept, &used).map(Arc::new))
                .collect::<Result<_, _>>()?),
            Err(why) => Err(why),
        };
        *lock(&chats.list) = list;
        Ok(Arc::new(chats))
    }

    /// The commands that change and list them, for the user's own programs.
    pub(crate) fn commands(self: &Arc<Self>) -> Vec<Command> {
        let (adds, lists, revokes) = (self.clone(), self.clone(), self.clone());
        vec![
            Command::for_request(Effect::Writes, move |asked: ConnectorAdd| {
                let answer = adds.add(&asked);
                async move { answer }
            }),
            Command::for_request(Effect::Reads, move |_: ConnectorList| {
                let answer = lists.listed();
                async move { answer }
            }),
            Command::for_request(Effect::Sets, move |asked: ConnectorRevoke| {
                let answer = revokes.revoke(&asked.name);
                async move { answer }
            }),
        ]
    }

    /// Waits until no call is under way. A write whose chat left goes on
    /// after its connection.
    pub(super) async fn rest(&self) {
        let _ = self.limits.calls.acquire_many(MOST_CALLS as u32).await;
    }

    /// What needs the user.
    pub(crate) fn needs(&self) -> Vec<String> {
        let list = lock(&self.list);
        (list.as_ref().err())
            .map(|why| format!("No chat is let in: {why}."))
            .into_iter()
            .collect()
    }

    /// The door's one route, which is served at `address`.
    pub(crate) fn routes(self: &Arc<Self>, address: SocketAddr) -> Router {
        let _ = self.url.set(format!("http://{address}{}", mcp::PATH));
        Router::new()
            .route(mcp::PATH, any(message))
            .with_state(self.clone())
    }

    fn one(&self, kept: Kept, used: &HashMap<String, Timestamp>) -> Result<One, Error> {
        let status = Arc::new(Status {
            now: Mutex::new(Now {
                revoked: kept.revoked,
                used: used.get(&kept.name).copied(),
                is_untold: false,
            }),
            kept,
            calls: Arc::new(Semaphore::new(MOST_EACH)),
            once: Once::of(MOST_KEYS),
        });
        let may = &status.kept.may;
        let mut offered = Vec::new();
        for area in &self.offered {
            let tools: Vec<Command> = (area.tools.iter())
                .filter(|tool| needed(tool).is_some_and(|needed| may.contains(&needed)))
                .map(|tool| self.limits.clone().held(tool, status.clone()))
                .collect();
            let mut instructions = area.instructions.clone();
            if tools.len() < area.tools.len() {
                let names: Vec<&str> = tools.iter().map(|tool| tool.name).collect();
                instructions = format!(
                    "Of the tools named here you have only {}. {instructions}",
                    names.join(", ")
                );
            }
            offered.push(AgentTools {
                instructions,
                tools,
                renamed: area.renamed,
            });
        }
        let server = mcp::Server::Product {
            product: self.product,
            instance: self.instance.clone(),
        };
        let empty = Mcp::new(
            server,
            self.node.clone(),
            Vec::new(),
            Vec::new(),
            &[],
            &[],
            &NodeSection::default(),
        )
        .unkeyed();
        Ok(One {
            mcp: empty.with_set(&status.kept.name, offered)?,
            status,
        })
    }

    fn add(&self, asked: &ConnectorAdd) -> Result<ConnectorAdded, Error> {
        let bad = |why: String| Err(Error::new("bad_request", why));
        let name = &asked.name;
        if !well_named(name) || name.len() > 40 {
            return bad(format!(
                "{name:?}: a connector's name is at most 40 lowercase letters, digits and hyphens"
            ));
        }
        let mut may = asked.may.clone();
        may.sort_unstable();
        may.dedup();
        if may.is_empty() {
            return bad("say what it may do: read, ask, write, or several of them".into());
        }
        let days = asked.days.unwrap_or(DAYS);
        if !(1..=MOST_DAYS).contains(&days) {
            return bad(format!("days is from 1 to {MOST_DAYS}"));
        }
        let failed = |why: String| Error::new("connectors_failed", why);
        let mut random = [0; 32];
        getrandom::fill(&mut random).map_err(|error| failed(error.to_string()))?;
        let token = format!("ahjo_{}_{}", self.product.name, hex(&random));
        let made = Timestamp::now();
        let kept = Kept {
            name: name.clone(),
            sha256: hex(&Sha256::digest(&token)),
            may,
            made,
            expires: made + SignedDuration::from_hours(24 * i64::from(days)),
            revoked: None,
        };
        let mut list = lock(&self.list);
        let list = self.reads(&mut list)?;
        if list.iter().any(|one| one.status.kept.name == *name) {
            // A name in the record and in the history stays that chat's.
            return Err(Error::new(
                "already_exists",
                format!("there is a connector {name} already, or was one; take another name"),
            ));
        }
        let one = Arc::new(self.one(kept, &HashMap::new())?);
        self.limits.record.add(&event(name, "added"))?;
        list.push(one.clone());
        if let Err(error) = self.store(list) {
            list.pop();
            return Err(error);
        }
        Ok(ConnectorAdded {
            connector: one.status.told(),
            token,
            url: self.url.get().cloned(),
        })
    }

    fn listed(&self) -> Result<ConnectorsListed, Error> {
        let mut list = lock(&self.list);
        Ok(ConnectorsListed {
            connectors: (self.reads(&mut list)?.iter())
                .map(|one| one.status.told())
                .collect(),
            url: self.url.get().cloned(),
        })
    }

    fn revoke(&self, name: &str) -> Result<ConnectorRevoked, Error> {
        let mut list = lock(&self.list);
        let list = self.reads(&mut list)?;
        let one = (list.iter())
            .find(|one| one.status.kept.name == name)
            .cloned()
            .ok_or_else(|| Error::new("not_found", format!("there is no connector {name}")))?;
        // From here on no call begins, also when the file cannot be written:
        // then the refusal says that a restart would let it in again.
        {
            let mut now = lock(&one.status.now);
            now.is_untold |= now.revoked.is_none();
            now.revoked.get_or_insert_with(Timestamp::now);
        }
        self.store(list).map_err(|error| {
            Error::new(
                error.code,
                format!(
                    "{name} is shut out until this server starts again, and not for good: {}",
                    error.message
                ),
            )
        })?;
        if lock(&one.status.now).is_untold {
            (self.limits.record.add(&event(name, "revoked"))).map_err(|error| {
                let why = error.message;
                let message = format!(
                    "{name} is revoked for good, but the record does not say so; revoke it again \
                     to have that written: {why}"
                );
                Error::new(error.code, message)
            })?;
            lock(&one.status.now).is_untold = false;
        }
        Ok(ConnectorRevoked {
            connector: one.status.told(),
        })
    }

    fn reads<'a>(
        &self,
        list: &'a mut Result<Vec<Arc<One>>, String>,
    ) -> Result<&'a mut Vec<Arc<One>>, Error> {
        (list.as_mut()).map_err(|why| Error::new("connectors_failed", why.clone()))
    }

    /// Writes the whole file anew, so that a stop leaves the old or the new.
    fn store(&self, list: &[Arc<One>]) -> Result<(), Error> {
        let path = self.data.join(LIST);
        let kept = Listed {
            schema: SCHEMA,
            connectors: (list.iter())
                .map(|one| Kept {
                    revoked: lock(&one.status.now).revoked,
                    ..one.status.kept.clone()
                })
                .collect(),
        };
        let written = || -> std::io::Result<()> {
            // Made for the user alone.
            let mut next = tempfile::NamedTempFile::new_in(&self.data)?;
            serde_json::to_writer_pretty(&mut next, &kept)?;
            next.write_all(b"\n")?;
            next.as_file().sync_all()?;
            next.persist(&path)?;
            // Else a power cut could bring back the file from before, and a
            // revoked token with it. Windows opens no folder.
            #[cfg(unix)]
            File::open(&self.data)?.sync_all()?;
            Ok(())
        };
        written().map_err(|error| {
            let why = format!("writing {}: {error}", path.display());
            Error::new("connectors_failed", why)
        })
    }

    /// The connector whose token `sent` is, when it may call now.
    fn who(&self, sent: Option<&str>) -> Option<Arc<One>> {
        let (scheme, token) = sent?.split_once(' ')?;
        if !scheme.eq_ignore_ascii_case("bearer") {
            return None;
        }
        let sent = hex(&Sha256::digest(token.trim()));
        let list = lock(&self.list);
        let mut found = None;
        for one in list.as_ref().ok()? {
            if is_same(sent.as_bytes(), one.status.kept.sha256.as_bytes()) {
                found = Some(one.clone());
            }
        }
        found.filter(|one| one.status.works())
    }

    /// Says nothing of why: a token that is wrong, ended or missing is one.
    fn refuse(&self, peer: Option<SocketAddr>) -> Response {
        let mut refused = lock(&self.refused);
        refused.count += 1;
        if (refused.told).is_none_or(|told| told.elapsed() >= REFUSED_EACH) {
            let line = json!({
                "time": Timestamp::now(), "event": "refused",
                "peer": peer.map(|peer| peer.ip().to_string()), "count": refused.count,
            });
            // One that could not be written waits its minute too.
            refused.told = Some(Instant::now());
            if self.limits.record.add(&line).is_ok() {
                refused.count = 0;
            }
        }
        (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
            "a token is needed",
        )
            .into_response()
    }
}

async fn message(State(chats): State<Arc<Chats>>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let sent = parts.headers.get(header::AUTHORIZATION);
    let Some(one) = chats.who(sent.and_then(|sent| sent.to_str().ok())) else {
        let peer = parts.extensions.get::<ConnectInfo<SocketAddr>>();
        return chats.refuse(peer.map(|peer| peer.0));
    };
    if parts.method != axum::http::Method::POST {
        let allowed = [(header::ALLOW, "POST")];
        return (StatusCode::METHOD_NOT_ALLOWED, allowed).into_response();
    }
    let Ok(_turn) = chats.limits.messages.try_acquire() else {
        let words = "too much is under way; try again in a while";
        return (StatusCode::TOO_MANY_REQUESTS, words).into_response();
    };
    let body = axum::body::to_bytes(body, MOST_BYTES);
    let body = match tokio::time::timeout(COMES_WITHIN, body).await {
        Ok(Ok(body)) => body,
        Ok(Err(_)) => {
            return (StatusCode::PAYLOAD_TOO_LARGE, "the message is too large").into_response();
        }
        Err(_) => return StatusCode::REQUEST_TIMEOUT.into_response(),
    };
    // It came with a token that counted, which may have ended meanwhile. Any
    // message is a use of it, so that a token in wrong hands shows.
    if !one.status.begins() {
        return chats.refuse(None);
    }
    if let Some(sent) = mcp::called(&body)
        && !one.mcp.offers(&sent)
    {
        // Its name is the chat's own words, which the record never has.
        let line = json!({
            "time": Timestamp::now(), "connector": one.status.kept.name,
            "tool": null, "outcome": "unknown_tool",
        });
        let _ = chats.limits.record.add(&line);
    }
    one.mcp.answers_chat(&parts, &body).await
}

/// What a connector must be let do to have `tool`: none for one that no
/// connector has.
fn needed(tool: &Command) -> Option<May> {
    match tool.effect {
        // Its answer is worked out by the user's own agent.
        Effect::Reads if tool.open_world => Some(May::Ask),
        Effect::Reads => Some(May::Read),
        Effect::Writes | Effect::Sets => Some(May::Write),
        Effect::Destroys => None,
    }
}

impl Status {
    fn works(&self) -> bool {
        lock(&self.now).revoked.is_none() && Timestamp::now() < self.kept.expires
    }

    /// Whether a message or a call that begins now is taken: none is, once a
    /// revoke has answered.
    fn begins(&self) -> bool {
        let mut now = lock(&self.now);
        let time = Timestamp::now();
        let is_taken = now.revoked.is_none() && time < self.kept.expires;
        if is_taken {
            now.used = Some(time);
        }
        is_taken
    }

    fn told(&self) -> Connector {
        let works = self.works();
        let now = lock(&self.now);
        Connector {
            name: self.kept.name.clone(),
            may: self.kept.may.clone(),
            made: self.kept.made.to_string(),
            expires: self.kept.expires.to_string(),
            revoked: now.revoked.map(|at| at.to_string()),
            used: now.used.map(|at| at.to_string()),
            works,
        }
    }
}

impl Limits {
    fn new(title: &'static str, record: PathBuf) -> Limits {
        Limits {
            title,
            messages: Semaphore::new(MOST_MESSAGES),
            calls: Arc::new(Semaphore::new(MOST_CALLS)),
            asks: Arc::new(Semaphore::new(MOST_ASKS)),
            record: Record {
                path: record,
                file: Mutex::default(),
            },
        }
    }

    /// `tool` for one connector: within what all of them may have under way,
    /// and recorded.
    fn held(self: Arc<Self>, tool: &Command, status: Arc<Status>) -> Command {
        let mut held = tool.clone();
        let tool = tool.clone();
        held.call = Arc::new(move |args| {
            let (limits, status, tool) = (self.clone(), status.clone(), tool.clone());
            Box::pin(limits.call(status, tool, args))
        });
        held
    }

    async fn call(
        self: Arc<Self>,
        status: Arc<Status>,
        tool: Command,
        args: Value,
    ) -> Result<Value, Error> {
        let is_write = !tool.effect.reads();
        let mut ended = Ended {
            limits: self.clone(),
            started: Instant::now(),
            line: json!({
                "connector": status.kept.name, "tool": tool.name, "call": mcp::call_id(),
                "in": args.to_string().len(),
            }),
            // What stands when nobody waits for the answer any more.
            outcome: "left".into(),
            is_added: false,
        };
        let busy = |ended: &mut Ended| {
            ended.outcome = "busy".into();
            Err(Error::new(
                "busy",
                "too much is under way; try again in a while",
            ))
        };
        let Ok(own) = status.calls.clone().try_acquire_owned() else {
            return busy(&mut ended);
        };
        let Ok(turn) = self.calls.clone().try_acquire_owned() else {
            return busy(&mut ended);
        };
        let needed = needed(&tool);
        let asks = match needed {
            Some(May::Ask) => match self.asks.clone().try_acquire_owned() {
                Ok(turn) => Some(turn),
                Err(_) => return busy(&mut ended),
            },
            _ => None,
        };
        if !status.begins() {
            ended.outcome = "ended".into();
            return Err(Error::new("forbidden", "this connector no longer works"));
        }
        // So that no change, and nothing spent of the user's quota, is
        // without a line, whatever stops it.
        if is_write || asks.is_some() {
            let mut line = ended.line.clone();
            line["outcome"] = "began".into();
            line["time"] = json!(Timestamp::now());
            if self.record.add(&line).is_err() {
                ended.outcome = "record_failed".into();
                return Err(Error::new(
                    "record_failed",
                    "nothing was done: this server cannot record the call",
                ));
            }
        }
        if is_write {
            // It is waited for to its end, so this stands only when the
            // server stopped under it.
            ended.outcome = "cut_off".into();
        }
        let title = self.title;
        let whole = async move {
            let _turns = (own, turn, asks);
            let may_read = status.kept.may.contains(&May::Read);
            let run = |args| mcp::reading(may_read, (tool.call)(args));
            let answer = status.once.run(&tool, args, run).await;
            ended.outcome = match &answer {
                Ok(_) => "ok".into(),
                Err(error) => error.code.clone(),
            };
            if let Ok(answer) = &answer {
                ended.line["out"] = answer.to_string().len().into();
                if is_write {
                    ended.line["page"] = answer["path"].clone();
                    ended.line["commit"] = answer["revision"].clone();
                }
            }
            if ended.add().is_err() && answer.is_ok() && !is_write {
                return Err(Error::new(
                    "record_failed",
                    "nothing is answered: this server cannot record the call",
                ));
            }
            answer.map_err(|error| outside(title, &tool, error))
        };
        match needed {
            // Ended when nobody waits for it, as the user's quota is spent.
            Some(May::Ask) => whole.await,
            // One that began is done and recorded to its end.
            _ => tokio::spawn(mcp::carry(whole))
                .await
                .unwrap_or_else(|_| Err(Error::new("internal", "the call broke off"))),
        }
    }
}

/// `error` as it leaves this machine: a refusal in its own words, and of a
/// fault only the code, as its words may have paths or what Git said.
fn outside(title: &str, tool: &Command, error: Error) -> Error {
    let status = (tool.error_status)(&error).unwrap_or_else(|| mcp::status(&error));
    if status.is_client_error() || error.code == mcp::IDEMPOTENCY_CONFLICT {
        return error;
    }
    let message = match tool.effect.reads() {
        true => format!("{title} could not do this ({})", error.code),
        // A fault may come after the change was made.
        false => format!(
            "{title} broke off ({}), and this may have been done or not; look before you try again",
            error.code
        ),
    };
    Error::new(error.code, message)
}

/// The line that a call leaves, however it ends.
struct Ended {
    limits: Arc<Limits>,
    started: Instant,
    line: Value,
    outcome: String,
    is_added: bool,
}

impl Ended {
    fn add(&mut self) -> Result<(), Error> {
        self.is_added = true;
        self.line["outcome"] = std::mem::take(&mut self.outcome).into();
        self.line["ms"] = (self.started.elapsed().as_millis() as u64).into();
        self.line["time"] = json!(Timestamp::now());
        self.limits.record.add(&self.line)
    }
}

impl Drop for Ended {
    fn drop(&mut self) {
        if !self.is_added {
            let _ = self.add();
        }
    }
}

fn event(name: &str, what: &str) -> Value {
    json!({"time": Timestamp::now(), "connector": name, "event": what})
}

/// The file of the calls, which only grows.
struct Record {
    path: PathBuf,
    file: Mutex<Writing>,
}

#[derive(Default)]
struct Writing {
    file: Option<File>,
    /// The last line could not be written, which the log says once.
    is_failing: bool,
}

impl Record {
    fn add(&self, line: &Value) -> Result<(), Error> {
        let mut writing = lock(&self.file);
        let mut add = || -> std::io::Result<()> {
            let file = match &mut writing.file {
                Some(file) => file,
                none => none.insert(self.open()?),
            };
            // In one piece.
            file.write_all(format!("{line}\n").as_bytes())?;
            file.sync_data()
        };
        let added = add();
        let was_failing = std::mem::replace(&mut writing.is_failing, added.is_err());
        added.map_err(|error| {
            writing.file = None;
            let why = format!("writing {}: {error}", self.path.display());
            if !was_failing {
                eprintln!("ahjo: {why}");
            }
            Error::new("connectors_failed", why)
        })
    }

    fn open(&self) -> std::io::Result<File> {
        let mut options = File::options();
        options.create(true).append(true).read(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&self.path)?;
        // One that was cut off is no part of the next.
        if !ends_a_line(&mut file)? {
            file.write_all(b"\n")?;
        }
        Ok(file)
    }
}

fn ends_a_line(file: &mut File) -> std::io::Result<bool> {
    use std::io::{Read, Seek, SeekFrom};
    if file.metadata()?.len() == 0 {
        return Ok(true);
    }
    let mut last = [0];
    file.seek(SeekFrom::End(-1))?;
    file.read_exact(&mut last)?;
    Ok(last == *b"\n")
}

/// When each connector last called, as the record has it.
fn last_used(path: &Path) -> HashMap<String, Timestamp> {
    #[derive(Deserialize)]
    struct Line {
        time: Timestamp,
        connector: String,
        #[serde(default)]
        event: Option<String>,
    }
    let Ok(file) = File::open(path) else {
        return HashMap::new();
    };
    (BufReader::new(file).split(b'\n').map_while(Result::ok))
        .filter_map(|line| serde_json::from_slice::<Line>(&line).ok())
        .filter(|line| line.event.is_none())
        .map(|line| (line.connector, line.time))
        .collect()
}

/// The connectors in the file at `path`, or why it does not read.
fn load(path: &Path) -> Result<Vec<Kept>, String> {
    let wrong = |why: String| format!("{} does not read: {why}", path.display());
    let text = match std::fs::read(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(wrong(error.to_string())),
    };
    let file: Listed = serde_json::from_slice(&text).map_err(|error| wrong(error.to_string()))?;
    if file.schema != SCHEMA {
        return Err(wrong(format!("it is of schema {}", file.schema)));
    }
    let mut names = std::collections::HashSet::new();
    for one in &file.connectors {
        if !well_named(&one.name) || !names.insert(&one.name) || one.sha256.len() != 64 {
            return Err(wrong(format!("{:?} is no connector", one.name)));
        }
    }
    Ok(file.connectors)
}

/// The names of the chats that were ever let use the server whose data is in
/// `data`, also of those that no longer may: what they changed stays signed.
pub fn chat_names(data: &Path) -> Result<Vec<String>, Error> {
    let kept = load(&data.join(LIST)).map_err(|why| Error::new("connectors_unread", why))?;
    Ok(kept.into_iter().map(|one| one.name).collect())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Whether they are the same, in a time that does not tell where they differ.
fn is_same(one: &[u8], other: &[u8]) -> bool {
    one.len() == other.len() && one.iter().zip(other).fold(0, |all, (a, b)| all | (a ^ b)) == 0
}

fn lock<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use schemars::JsonSchema;
    use tokio::sync::Notify;

    use super::*;

    #[derive(Deserialize, JsonSchema)]
    struct Nothing {}

    fn status() -> Arc<Status> {
        status_of("pine")
    }

    fn status_of(name: &str) -> Arc<Status> {
        let made = Timestamp::now();
        Arc::new(Status {
            kept: Kept {
                name: name.into(),
                sha256: String::new(),
                may: vec![May::Read, May::Write],
                made,
                expires: made + SignedDuration::from_hours(1),
                revoked: None,
            },
            now: Mutex::default(),
            calls: Arc::new(Semaphore::new(MOST_EACH)),
            once: Once::of(MOST_KEYS),
        })
    }

    fn limits() -> (tempfile::TempDir, Arc<Limits>) {
        let dir = tempfile::tempdir().unwrap();
        let limits = Limits::new("Lamps", dir.path().join(CALLS));
        (dir, Arc::new(limits))
    }

    fn outcomes(limits: &Limits) -> Vec<String> {
        let text = std::fs::read_to_string(&limits.record.path).unwrap();
        (text.lines())
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .map(|line| line["outcome"].as_str().unwrap().to_owned())
            .collect()
    }

    fn lamp(effect: Effect) -> Command {
        Command::named("lamp_light", effect, |_: Nothing| async { Ok(json!({})) })
    }

    #[tokio::test]
    async fn a_call_that_came_before_a_revoke_does_not_begin_after_it() {
        let (_dir, limits) = limits();
        let status = status();
        let tool = limits.clone().held(&lamp(Effect::Writes), status.clone());
        (tool.call)(json!({})).await.unwrap();
        lock(&status.now).revoked = Some(Timestamp::now());
        let refused = (tool.call)(json!({})).await.unwrap_err();
        assert_eq!(refused.code, "forbidden");
        assert_eq!(outcomes(&limits), ["began", "ok", "ended"]);
    }

    #[tokio::test]
    async fn so_many_calls_are_under_way_and_a_repeat_is_one_of_them() {
        let (_dir, limits) = limits();
        let (go, runs) = (Arc::new(Notify::new()), Arc::new(AtomicUsize::new(0)));
        let (waits, counts) = (go.clone(), runs.clone());
        let tool = Command::named("lamp_light", Effect::Writes, move |_: Nothing| {
            let (waits, counts) = (waits.clone(), counts.clone());
            async move {
                counts.fetch_add(1, Ordering::SeqCst);
                waits.notified().await;
                Ok(json!({"path": "lamp.md"}))
            }
        });
        let tool = limits.clone().held(&tool, status());
        // The same call again and again, which runs once.
        let asked = json!({"idempotency_key": "one"});
        let calls: Vec<_> = (0..MOST_EACH)
            .map(|_| tokio::spawn((tool.call)(asked.clone())))
            .collect();
        while limits.calls.available_permits() > MOST_CALLS - MOST_EACH
            || runs.load(Ordering::SeqCst) == 0
        {
            tokio::task::yield_now().await;
        }
        let refused = (tool.call)(asked.clone()).await.unwrap_err();
        assert_eq!(refused.code, "busy");
        go.notify_one();
        for call in calls {
            assert_eq!(call.await.unwrap().unwrap(), json!({"path": "lamp.md"}));
        }
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        let ok = outcomes(&limits).iter().filter(|it| *it == "ok").count();
        assert_eq!(ok, MOST_EACH, "each has its line");
        // And so has a repeat that is refused.
        let other = json!({"idempotency_key": 7});
        (tool.call)(other).await.unwrap_err();
        assert_eq!(outcomes(&limits).last().unwrap(), "invalid_argument");
    }

    #[tokio::test]
    async fn one_connector_with_all_it_can_have_leaves_room_for_another() {
        let (_dir, limits) = limits();
        let go = Arc::new(Semaphore::new(0));
        let waits = go.clone();
        let tool = Command::named("lamp_light", Effect::Reads, move |_: Nothing| {
            let waits = waits.clone();
            async move {
                waits.acquire().await.unwrap().forget();
                Ok(json!({}))
            }
        });
        let [pine, oak, elm] =
            ["pine", "oak", "elm"].map(|name| limits.clone().held(&tool, status_of(name)));
        // Each is asked once, so it has its place or is refused.
        let begin = |tool: &Command| {
            let mut call = Box::pin((tool.call)(json!({})));
            let asked = futures_util::FutureExt::now_or_never(&mut call);
            asked.map_or(Ok(call), |answer| Err(answer.unwrap_err().code))
        };
        let mut calls: Vec<_> = (0..MOST_EACH).map(|_| begin(&pine).ok().unwrap()).collect();
        assert_eq!(begin(&pine).err().unwrap(), "busy");
        for _ in MOST_EACH..MOST_CALLS {
            calls.push(begin(&oak).ok().unwrap());
        }
        assert_eq!(begin(&elm).err().unwrap(), "busy", "all have eight");
        go.add_permits(MOST_CALLS);
        for call in calls {
            call.await.unwrap();
        }
        // Every place is free again, its own and the shared one.
        go.add_permits(MOST_EACH);
        let calls: Vec<_> = (0..MOST_EACH).map(|_| begin(&pine).ok().unwrap()).collect();
        for call in calls {
            call.await.unwrap();
        }
    }

    #[tokio::test]
    async fn a_fault_is_told_outside_without_its_words() {
        let (_dir, limits) = limits();
        let tool = Command::named("lamp_light", Effect::Reads, |_: Nothing| async {
            Err::<Value, _>(Error::new("lamp_broke", "/home/robin/lamp is on fire"))
        });
        let tool = limits.clone().held(&tool, status());
        let error = (tool.call)(json!({})).await.unwrap_err();
        assert_eq!(error.code, "lamp_broke");
        assert!(!error.message.contains("robin"), "{}", error.message);
    }

    #[tokio::test]
    async fn nothing_is_done_or_answered_that_cannot_be_recorded() {
        let (_dir, limits) = limits();
        std::fs::create_dir(&limits.record.path).unwrap();
        for effect in [Effect::Reads, Effect::Writes] {
            let tool = limits.clone().held(&lamp(effect), status());
            let refused = (tool.call)(json!({})).await.unwrap_err();
            assert_eq!(refused.code, "record_failed");
        }
        // A question spends the user's quota, so it does not even begin.
        let asks = Command::named("lamp_ask", Effect::Reads, |_: Nothing| async {
            panic!("it began");
            #[allow(unreachable_code)]
            Ok(json!({}))
        });
        let tool = limits.clone().held(&asks.open_world(), status());
        let refused = (tool.call)(json!({})).await.unwrap_err();
        assert_eq!(refused.code, "record_failed");
    }

    fn chats(dir: &Path) -> Arc<Chats> {
        let node = NodeId("0123456789abcdef0123456789abcdef".into());
        Chats::open(super::super::BRAIN, "main", node, dir, Vec::new()).unwrap()
    }

    #[test]
    fn a_revoke_that_could_not_be_recorded_can_be_repeated() {
        let dir = tempfile::tempdir().unwrap();
        let chats = chats(dir.path());
        let asked = serde_json::from_value(json!({"name": "pine", "may": ["read"]})).unwrap();
        let token = format!("Bearer {}", chats.add(&asked).unwrap().token);
        assert!(chats.who(Some(&token)).is_some());
        let record = dir.path().join(CALLS);
        std::fs::remove_file(&record).unwrap();
        std::fs::create_dir(&record).unwrap();
        lock(&chats.limits.record.file).file = None;
        let refused = chats.revoke("pine").err().unwrap();
        assert!(refused.message.contains("revoke it again"), "{refused:?}");
        assert!(chats.who(Some(&token)).is_none());
        std::fs::remove_dir(&record).unwrap();
        for _ in 0..2 {
            chats.revoke("pine").unwrap();
        }
        let text = std::fs::read_to_string(&record).unwrap();
        assert_eq!(text.matches("revoked").count(), 1, "{text}");
    }

    #[test]
    fn those_refused_are_told_in_one_line_also_when_it_could_not_be_written() {
        let dir = tempfile::tempdir().unwrap();
        let chats = chats(dir.path());
        let record = dir.path().join(CALLS);
        std::fs::create_dir(&record).unwrap();
        chats.refuse(None);
        std::fs::remove_dir(&record).unwrap();
        chats.refuse(None);
        assert!(!record.exists(), "it waits its minute");
        lock(&chats.refused).told = None;
        chats.refuse(None);
        let line: Value = serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
        assert_eq!(line["count"], 3);
    }

    #[tokio::test]
    async fn so_many_messages_are_read_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let chats = chats(dir.path());
        let asked = serde_json::from_value(json!({"name": "pine", "may": ["read"]})).unwrap();
        let token = format!("Bearer {}", chats.add(&asked).unwrap().token);
        let all = (chats.limits.messages)
            .acquire_many(MOST_MESSAGES as u32)
            .await
            .unwrap();
        let sends = || {
            let request = axum::http::Request::post(mcp::PATH)
                .header(header::AUTHORIZATION, &token)
                .body(axum::body::Body::from("{}"))
                .unwrap();
            message(State(chats.clone()), request)
        };
        assert_eq!(sends().await.status(), StatusCode::TOO_MANY_REQUESTS);
        drop(all);
        assert_ne!(sends().await.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    /// A product may have no tool of the kinds a chat was given. Listing them
    /// is a use of the token too.
    #[tokio::test]
    async fn a_chat_with_no_tool_is_told_so() {
        let dir = tempfile::tempdir().unwrap();
        let chats = chats(dir.path());
        let asked = serde_json::from_value(json!({"name": "pine", "may": ["read"]})).unwrap();
        let token = format!("Bearer {}", chats.add(&asked).unwrap().token);
        let asked = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
        let request = axum::http::Request::post(mcp::PATH)
            .header(header::AUTHORIZATION, &token)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json, text/event-stream")
            .body(axum::body::Body::from(asked.to_string()))
            .unwrap();
        assert!(
            chats
                .who(Some(&token))
                .unwrap()
                .status
                .told()
                .used
                .is_none()
        );
        let answer = message(State(chats.clone()), request).await;
        assert!(
            chats
                .who(Some(&token))
                .unwrap()
                .status
                .told()
                .used
                .is_some()
        );
        assert_eq!(answer.status(), StatusCode::OK);
        let answer = axum::body::to_bytes(answer.into_body(), MOST_BYTES).await;
        let answer = String::from_utf8(answer.unwrap().to_vec()).unwrap();
        assert!(answer.contains(r#""tools":[]"#), "{answer}");
    }

    /// A server that stops waits for a write whose chat left.
    #[tokio::test]
    async fn a_write_under_way_is_waited_for() {
        let dir = tempfile::tempdir().unwrap();
        let chats = chats(dir.path());
        let turn = chats.limits.calls.clone().try_acquire_owned().unwrap();
        let mut rests = Box::pin(chats.rest());
        let soon = Duration::from_millis(20);
        assert!(tokio::time::timeout(soon, &mut rests).await.is_err());
        drop(turn);
        rests.await;
    }
}
