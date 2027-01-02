//! A desk server of the test's own: Ahjo Desk's as the app uses it
//! (`areas/desk/contract`), holding the asks a test gives it and keeping
//! every write the app makes, so a test reads what the agents would. The
//! server itself is in `home`.

#![allow(dead_code)]

use ahjo_app_desk::app::DeskApp;
use ahjo_app_desk::desk::{Config, Loaded, Place};
use ahjo_app_kit::settings_file::SettingsFile;
use ahjo_desk_contract::{ATTACHED_PATH, PAINTING_PATH, SHOWN_PATH};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, point};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct State {
    /// What he calls it, and its project's folder.
    pub name: String,
    pub repo: String,
    /// Its asks. What a test leaves out of one is empty.
    pub asks: Vec<Value>,
    /// The answers stored on it, as each read in turn finds them; the last
    /// stay so.
    pub stored: Vec<Value>,
    /// Every write is refused.
    pub refuse: bool,
    /// Every write waits for its answer until this is let go.
    pub held: bool,
    /// Every write as it came, answered or not: its command and its ask.
    pub came: Vec<String>,
    /// Every write taken: the same, and the rest of what it said.
    pub posts: Vec<(String, Value)>,
    /// The project's world, if it has one.
    pub world: Option<Value>,
    /// How often its asks were read, so a test sees whether it was asked.
    pub read: usize,
    /// What a media id serves instead of the plain picture.
    pub files: std::collections::HashMap<String, Vec<u8>>,
    /// The asks whose session an app is to tell, and how far that is.
    tellings: std::collections::BTreeMap<String, Telling>,
}

#[derive(Default)]
struct Telling {
    /// `free`, or what became of the last try.
    is: String,
    why: String,
    tries: usize,
}

/// A server and its desks, by key.
#[derive(Default)]
struct Host {
    desks: Mutex<Vec<(String, Arc<Mutex<State>>)>>,
    /// It stands behind a proxy with nothing running: every request
    /// answers 502, as Tailscale serve does.
    down: AtomicBool,
}

pub struct FakeDesk {
    pub url: String,
    pub state: Arc<Mutex<State>>,
    host: Arc<Host>,
}

impl FakeDesk {
    /// The one desk of a server.
    pub fn start(asks: Vec<Value>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let server = format!("http://{}", listener.local_addr().expect("its address"));
        let host = Arc::new(Host::default());
        let shared = host.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let host = shared.clone();
                std::thread::spawn(move || serve(stream, &host));
            }
        });
        Self::on(&server, host, "test", asks)
    }

    fn on(server: &str, host: Arc<Host>, key: &str, asks: Vec<Value>) -> Self {
        let state = Arc::new(Mutex::new(State {
            name: key.into(),
            asks,
            ..Default::default()
        }));
        let its = (key.to_owned(), state.clone());
        host.desks.lock().unwrap().push(its);
        let url = format!("{server}/{key}");
        Self { url, state, host }
    }

    /// Another desk of the same server, called `name`, of the project in
    /// `repo`.
    pub fn beside(&self, name: &str, repo: &str, asks: Vec<Value>) -> Self {
        let (server, _) = self.url.rsplit_once('/').unwrap();
        let desk = Self::on(server, self.host.clone(), &name.to_lowercase(), asks);
        {
            let mut state = desk.state.lock().unwrap();
            (state.name, state.repo) = (name.into(), repo.into());
        }
        desk
    }

    /// Its server stops, behind a proxy that goes on.
    pub fn goes_down(&self) {
        self.host.down.store(true, Ordering::Relaxed);
    }

    /// A desk whose project declares a world, with a painting for each
    /// place.
    pub fn in_world(name: &str, asks: Vec<Value>) -> Self {
        let desk = Self::start(asks);
        {
            let mut state = desk.state.lock().unwrap();
            state.name = name.into();
            state.world = Some(json!({
                "ground": "#0e1712", "raised": "#15211a", "line": "#25362a",
                "ink": "#ede6d4", "dim": "#9eaa92", "display": ["No Such Type"], "light": "#f2b66a",
                "paintings": ["tile", "band", "row1", "row2", "row3", "stage"],
            }));
        }
        desk
    }

    /// Its world has clips of its stage too, by the names it gives them.
    pub fn moves(self, clips: &[&str]) -> Self {
        if let Some(world) = &mut self.state.lock().unwrap().world {
            let paintings = world["paintings"].as_array_mut().unwrap();
            paintings.extend(clips.iter().map(|clip| json!(clip)));
        }
        self
    }

    /// Every write it took: its command and ask, and the rest of what it said.
    pub fn posts(&self) -> Vec<(String, Value)> {
        self.state.lock().unwrap().posts.clone()
    }

    /// Whether `command` was sent and taken.
    pub fn took(&self, command: &str) -> bool {
        let posts = self.posts();
        posts.iter().any(|(it, _)| it.starts_with(command))
    }

    /// Whether it keeps every write waiting.
    pub fn hold(&self, held: bool) {
        self.state.lock().unwrap().held = held;
    }

    /// Every write as it came, answered or not.
    pub fn came(&self) -> Vec<String> {
        self.state.lock().unwrap().came.clone()
    }

    /// How often its asks were read.
    pub fn read(&self) -> usize {
        self.state.lock().unwrap().read
    }
}

/// The id a file sent to a desk has in the answer being written.
pub fn sent_file(name: &str, bytes: &[u8]) -> String {
    format!("{}-{}-{name}", hash_of(bytes), bytes.len())
}

fn hash_of(mut bytes: &[u8]) -> String {
    ahjo_desk_server::hash(&mut bytes, &mut std::io::sink()).unwrap()
}

fn serve(mut stream: std::net::TcpStream, host: &Host) {
    let mut reader = BufReader::new(stream.try_clone().expect("a stream"));
    let mut head = String::new();
    if reader.read_line(&mut head).is_err() {
        return;
    }
    let mut parts = head.split_whitespace();
    let (method, address) = (
        parts.next().unwrap_or("").to_string(),
        parts.next().unwrap_or("").to_string(),
    );
    let mut length = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            length = v.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0; length];
    let _ = reader.read_exact(&mut body);
    let (path, query) = address.split_once('?').unwrap_or((&address, ""));
    let (status, kind, bytes) = if host.down.load(Ordering::Relaxed) {
        (502, "text/plain", vec![])
    } else if method == "GET" && path != "/api/health" {
        shown(path, host)
    } else {
        let done = match path.strip_prefix("/api/call/") {
            Some(command) => {
                let asked = serde_json::from_slice(&body).unwrap_or(Value::Null);
                call(command, asked, host)
            }
            None if path == ATTACHED_PATH => {
                let name = query.trim_start_matches("name=");
                attach(name, &body, host)
            }
            None => Ok(json!({
                "product": "desk", "instance": "test",
                "version": env!("CARGO_PKG_VERSION"), "serves": "0.0.1",
            })),
        };
        let (status, reply) = match done {
            Ok(reply) => (200, reply),
            Err((code, message)) => (400, json!({"error": {"code": code, "message": message}})),
        };
        (status, "application/json", reply.to_string().into_bytes())
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status} Said\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        bytes.len()
    );
    let _ = stream.write_all(&bytes);
}

/// What it shows at `path`: a test's own file, or else the same plain
/// picture for each, and a painting or a clip for a world's.
fn shown(path: &str, host: &Host) -> (u16, &'static str, Vec<u8>) {
    let (rest, last) = path.rsplit_once('/').unwrap_or_default();
    let is_painting = rest.starts_with(PAINTING_PATH);
    let within = if is_painting {
        PAINTING_PATH
    } else {
        SHOWN_PATH
    };
    let its = rest
        .strip_prefix(within)
        .and_then(|its| its.split('/').nth(1));
    let desk = its.and_then(|key| desk_at(host, key));
    let own = desk.and_then(|desk| desk.lock().unwrap().files.get(last).cloned());
    match own {
        Some(own) => (200, "text/plain", own),
        None if is_painting && last.starts_with("loop") => (200, "video/mp4", RAMP.to_vec()),
        None if is_painting => (200, "image/jpeg", PAINTING.to_vec()),
        None if its.is_some() || rest == ATTACHED_PATH => (200, "image/png", SLATE.to_vec()),
        None => (404, "text/plain", vec![]),
    }
}

fn desk_at(host: &Host, key: &str) -> Option<Arc<Mutex<State>>> {
    let desks = host.desks.lock().unwrap();
    let desk = desks.iter().find(|(its, _)| its == key);
    desk.map(|(_, state)| state.clone())
}

type Refused = (&'static str, &'static str);

/// A write to `desk` comes: its answer waits while the desk is held.
fn comes(desk: &Mutex<State>, what: String, said: Value) -> Result<(), Refused> {
    desk.lock().unwrap().came.push(what.clone());
    while desk.lock().unwrap().held {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let mut desk = desk.lock().unwrap();
    if desk.refuse {
        return Err(("store_failed", "The desk's disk is full"));
    }
    desk.posts.push((what, said));
    Ok(())
}

/// A file is sent to the server, which no desk of it is named with: the first
/// keeps that it came.
fn attach(name: &str, bytes: &[u8], host: &Host) -> Result<Value, Refused> {
    let desk = host.desks.lock().unwrap()[0].1.clone();
    let text = String::from_utf8_lossy(bytes);
    comes(&desk, format!("attached {name}"), json!(text))?;
    Ok(json!({"name": name, "hash": hash_of(bytes), "size": bytes.len()}))
}

fn call(command: &str, mut asked: Value, host: &Host) -> Result<Value, Refused> {
    let key = asked["desk"].as_str().map(str::to_owned);
    if command == "connection_list" {
        return Ok(json!({"connections": []}));
    }
    if command == "desk_list" {
        let desks = host.desks.lock().unwrap();
        let line = |(key, state): &(String, Arc<Mutex<State>>)| {
            let state = state.lock().unwrap();
            json!({"key": key, "name": state.name, "prefix": "T", "repo": state.repo,
                   "world": state.world})
        };
        let is_meant = |it: &&(String, _)| key.as_ref().is_none_or(|key| *key == it.0);
        let lines: Vec<Value> = desks.iter().filter(is_meant).map(line).collect();
        return Ok(json!({"desks": lines}));
    }
    let desk = key.and_then(|key| desk_at(host, &key));
    let desk = desk.ok_or(("unknown_desk", "no such desk"))?;
    let id = asked["id"].as_str().unwrap_or_default().to_owned();
    match command {
        "ask_sync" => {
            let mut s = desk.lock().unwrap();
            s.read += 1;
            let asks: Vec<Value> = s.asks.iter().map(whole).collect();
            return Ok(json!({"asks": asks, "change": 1, "started": "once"}));
        }
        "stored_list" => {
            let mut s = desk.lock().unwrap();
            let stored = match s.stored.len() {
                0 => json!([]),
                1 => s.stored[0].clone(),
                _ => s.stored.remove(0),
            };
            return Ok(json!({"stored": stored, "change": 0}));
        }
        // Its tests say when to read it again.
        "desk_wait" => {
            if asked["after"] == 1 {
                std::thread::sleep(std::time::Duration::from_secs(20));
            }
            return Ok(json!({"change": 1, "stored": 0, "started": "once", "page": ""}));
        }
        "ask_show" => {}
        "untold_list" => {
            let s = desk.lock().unwrap();
            let is_answered = |ask: &&Value| ask["status"] != "open";
            let line = |ask: &Value| {
                let telling = s.tellings.get(ask["id"].as_str()?)?;
                Some(json!({
                    "id": ask["id"], "round": ask["round"], "session": ask["session"],
                    "tmux": whole(ask)["tmux"], "telling": telling.is, "why": telling.why,
                    "claim": format!("try {}", telling.tries),
                }))
            };
            let asks: Vec<Value> = s.asks.iter().filter(is_answered).filter_map(line).collect();
            return Ok(json!({"asks": asks}));
        }
        "untold_take" => {
            let mut s = desk.lock().unwrap();
            let ask = s.asks.iter().find(|ask| ask["id"] == *id).map(whole);
            let its = s.tellings.get_mut(&id).filter(|its| {
                let again = asked["again"] == format!("try {}", its.tries);
                its.is == "free" || (its.is == "unsure" && again)
            });
            let Some(its) = its else {
                return Ok(json!({}));
            };
            its.is = "held".into();
            its.tries += 1;
            return Ok(json!({"ask": ask, "claim": format!("try {}", its.tries)}));
        }
        "untold_end" => {
            let mut s = desk.lock().unwrap();
            let Some(its) = s.tellings.get_mut(&id) else {
                return Ok(json!({"ended": false}));
            };
            match asked["outcome"].as_str() {
                Some("told") => drop(s.tellings.remove(&id)),
                Some("unsure") => {
                    its.is = "unsure".into();
                    its.why = asked["why"].as_str().unwrap_or_default().into();
                }
                _ => its.is = "free".into(),
            }
            return Ok(json!({"ended": true}));
        }
        "ask_answer" | "ask_done" | "ask_end" | "ask_take" => {
            let ids = asked["ids"][0].as_str().unwrap_or(&id).to_owned();
            let said = asked.as_object_mut().unwrap();
            for name in ["desk", "id", "ids"] {
                said.remove(name);
            }
            comes(&desk, format!("{command} {ids}"), asked.clone())?;
            return write(&mut desk.lock().unwrap(), command, &ids, &asked);
        }
        _ => return Err(("unknown_command", "the stand-in has no such command")),
    }
    let s = desk.lock().unwrap();
    let ask = s.asks.iter().find(|ask| ask["id"] == *id);
    ask.map(whole).ok_or(("unknown_ask", "Unknown ask"))
}

/// Does what `command` says to the ask `id`.
fn write(s: &mut State, command: &str, id: &str, said: &Value) -> Result<Value, Refused> {
    let ask = s.asks.iter_mut().find(|ask| ask["id"] == id);
    let ask = ask.ok_or(("unknown_ask", "Unknown ask"))?;
    if said["to_tell"] == true && ask["session"].as_str().is_some_and(|it| !it.is_empty()) {
        let free = Telling {
            is: "free".into(),
            ..Default::default()
        };
        s.tellings.insert(id.to_owned(), free);
    }
    match command {
        "ask_answer" => {
            if said["marks"].is_array() {
                ask["marks"] = said["marks"].clone();
            }
            ask["answer"] = said.clone();
            ask["answer"]["at"] = json!("2026-11-23T10:00:00+00:00");
            let closed = said["verdict"] == "close work";
            ask["status"] = json!(if closed { "closed" } else { "answered" });
        }
        // Its check starts; a test says how it comes out.
        "ask_done" => ask["check"] = json!({"running": true}),
        // Dropped, unanswered, his words kept (desk-whq).
        "ask_end" => {
            ask["status"] = json!("dropped");
            ask["dropped"] = json!({
                "at": "2026-12-14T10:00:00+00:00",
                "comment": said["comment"].as_str().unwrap_or(""),
            });
        }
        // The desk keeps the tie by name (desk-enl).
        _ => ask["session"] = said["session"].clone(),
    }
    let revision = ask["revision"].as_u64().unwrap_or(1) + 1;
    ask["revision"] = json!(revision);
    match command {
        "ask_take" => Ok(json!({"asks": []})),
        _ => Ok(whole(ask)),
    }
}

/// Gives what `it` lacks its value of `empty`.
fn fill(it: &mut Value, empty: Value) {
    if let (Value::Object(it), Value::Object(empty)) = (it, empty) {
        for (name, empty) in empty {
            let held = it.entry(name).or_insert(Value::Null);
            if held.is_null() {
                *held = empty;
            }
        }
    }
}

fn each<'a>(it: &'a mut Value, list: &str) -> impl Iterator<Item = &'a mut Value> {
    let list = it.get_mut(list).and_then(Value::as_array_mut);
    list.into_iter().flatten()
}

/// A test's ask as the server sends it: with all that a test left out.
fn whole(ask: &Value) -> Value {
    let mut ask = ask.clone();
    fill(&mut ask, json!({"revision": 1, "history": []}));
    let bead = ask["bead"].clone();
    for old in each(&mut ask, "history") {
        whole_round(old);
        fill(old, json!({"bead": bead}));
    }
    whole_round(&mut ask);
    ask
}

fn whole_round(it: &mut Value) {
    let choices = |it: &mut Value| {
        for option in each(it, "options") {
            fill(option, json!({"why": "", "media": []}));
        }
    };
    fill(
        it,
        json!({
            "round": 1, "status": "open", "kind": "look", "title": "", "question": "",
            "recommend": "", "project": "", "asked_by": "", "media": [], "options": [],
            "marks": [], "comments": [], "created_at": "", "updated_at": "",
        }),
    );
    choices(it);
    for question in each(it, "questions") {
        fill(
            question,
            json!({"question": "", "recommend": "", "media": [], "options": []}),
        );
        choices(question);
    }
    for comment in each(it, "comments") {
        fill(comment, json!({"is_user": false}));
    }
    if it["tmux"].is_object() {
        fill(&mut it["tmux"], json!({"socket": "", "pane": ""}));
    }
    if it["answer"].is_object() {
        fill(
            &mut it["answer"],
            json!({"by": "WisQi", "options": [], "comment": ""}),
        );
    }
}

/// The picture every media path serves: 160 by 100, one grey.
const SLATE: &[u8] = include_bytes!("../fixtures/slate.png");
/// A world's painting, as the desk sends it: a JPEG.
const PAINTING: &[u8] = include_bytes!("../fixtures/painting.jpg");
/// A clip of 48 frames, for a stage that moves.
const RAMP: &[u8] = include_bytes!("../fixtures/ramp.mp4");

/// An ask about one picture, with two options.
pub fn picture_ask(id: &str) -> Value {
    json!({
        "id": id, "bead": "ahjo-test", "kind": "look", "title": format!("{id} to look at"),
        "question": "Which way?", "status": "open", "round": 1, "revision": 1,
        "media": [{"id": "m1", "path": "slate.png", "caption": ""}],
        "options": [{"name": "Moss", "why": "Quiet"}, {"name": "Ember", "why": "Warm"}],
        "recommend": "Moss", "comments": [], "marks": [], "answer": null,
        "created_at": "2026-11-23T09:00:00+00:00", "updated_at": "2026-11-23T09:00:00+00:00",
    })
}

/// A Completion notice, open, as the desk keeps one.
pub fn notice(id: &str, ending: &str) -> Value {
    let mut ask = picture_ask(id);
    for (k, v) in [
        ("kind", "completion"),
        ("ending", ending),
        ("title", "The hut keeps the rain out"),
        ("outcome", "Rain stops at the walls."),
        ("evidence", "The weather tests pass."),
        ("retro", "The roof was fitted twice."),
        ("session", "hut-lead"),
        ("question", ""),
        ("recommend", ""),
    ] {
        ask[k] = json!(v);
    }
    ask["options"] = json!([]);
    ask
}

/// A press of the right button at `at`.
pub fn right_click(cx: &mut VisualTestContext, at: gpui::Point<gpui::Pixels>) {
    cx.simulate_mouse_down(at, gpui::MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, gpui::MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
}

/// A document ask as the desk keeps one.
pub fn doc_ask(id: &str, text: &str) -> Value {
    json!({
        "id": id, "bead": "ahjo-test", "kind": "look", "title": format!("{id} to read"),
        "question": "Mark what is wrong.", "status": "open", "round": 1, "revision": 1,
        "media": [], "options": [], "comments": [], "marks": [], "answer": null,
        "doc": {"name": "doc.md", "text": text},
        "created_at": "2026-11-23T09:00:00+00:00", "updated_at": "2026-11-23T09:00:00+00:00",
    })
}

/// A grilling ask on its `round`th round, each round three questions (the
/// last answered in words only) and every earlier one answered.
pub fn grill_ask(id: &str, round: u32) -> Value {
    let one = |n: u32, answered: bool| {
        json!({
            "id": id, "bead": "ahjo-test", "kind": "grill", "title": format!("Round {n} of the grilling"),
            "question": "Three questions.", "status": if answered { "answered" } else { "open" },
            "round": n, "revision": n, "media": [], "options": [], "comments": [], "marks": [],
            "questions": [
                {"id": "q1", "title": format!("Round {n}: which way?"), "options": [
                    {"name": "One", "why": "The first way"}, {"name": "Other", "why": "The second way"}],
                 "recommend": "One"},
                {"id": "q2", "title": format!("Round {n}: how many?"), "options": [
                    {"name": "Few", "why": "Enough to tell"}, {"name": "Many", "why": "A long sitting"}],
                 "recommend": "Few"},
                {"id": "q3", "title": format!("Round {n}: anything else?")},
            ],
            "answer": if answered {
                json!({"verdict": "grill", "options": [], "comment": "", "at": "2026-11-23T09:30:00+00:00",
                       "answers": {"q1": {"pick": "One", "comment": ""}, "q3": {"pick": null, "comment": "Nothing more."}}})
            } else {
                Value::Null
            },
            "created_at": "2026-11-23T09:00:00+00:00", "updated_at": "2026-11-23T09:00:00+00:00",
        })
    };
    let mut ask = one(round, false);
    ask["history"] = (1..round).map(|n| one(n, true)).collect();
    ask
}

/// A scratch folder for what the app keeps (its settings and drafts), so
/// nothing of the user's is read or written.
pub fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("ahjo-desk-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch folder");
    dir
}

/// The Desk in a test window on `desk`, its settings in `dir`.
pub fn open<'a>(
    desk: &FakeDesk,
    dir: &std::path::Path,
    cx: &'a mut TestAppContext,
) -> (Entity<DeskApp>, &'a mut VisualTestContext) {
    open_desks(&[("Test", desk)], dir, cx)
}

/// The Desk in a test window on several desks, each by its name.
pub fn open_desks<'a>(
    desks: &[(&str, &FakeDesk)],
    dir: &std::path::Path,
    cx: &'a mut TestAppContext,
) -> (Entity<DeskApp>, &'a mut VisualTestContext) {
    open_with(desks, None, dir, true, cx)
}

/// The Desk on desks that may have nothing waiting: it waits for every
/// desk to answer, not for an ask.
pub fn open_quiet<'a>(
    desks: &[(&str, &FakeDesk)],
    dir: &std::path::Path,
    cx: &'a mut TestAppContext,
) -> (Entity<DeskApp>, &'a mut VisualTestContext) {
    open_with(desks, None, dir, false, cx)
}

/// The Desk on `desk`, telling sessions through `node`, as it does when
/// he answers.
pub fn open_told<'a>(
    desk: &FakeDesk,
    node: &FakeNode,
    dir: &std::path::Path,
    cx: &'a mut TestAppContext,
) -> (Entity<DeskApp>, &'a mut VisualTestContext) {
    open_with(&[("Test", desk)], Some(node), dir, true, cx)
}

/// The Desk on `desks`, telling sessions through `node` if there is one.
pub fn open_with<'a>(
    desks: &[(&str, &FakeDesk)],
    node: Option<&FakeNode>,
    dir: &std::path::Path,
    asks: bool,
    cx: &'a mut TestAppContext,
) -> (Entity<DeskApp>, &'a mut VisualTestContext) {
    let place = |(name, desk): &(&str, &FakeDesk)| Place::parse(&format!("{name}={}", desk.url));
    open_at(desks.iter().map(place).collect(), node, dir, asks, cx)
}

/// The Desk on the desks at `places`, whichever server has them.
pub fn open_at<'a>(
    places: Vec<Place>,
    node: Option<&FakeNode>,
    dir: &std::path::Path,
    asks: bool,
    cx: &'a mut TestAppContext,
) -> (Entity<DeskApp>, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        cx.set_global(ahjo_app_kit::theme::Theme::default());
        ahjo_app_kit::widgets::field::bind_keys(cx);
    });
    let (mut config, notice) = SettingsFile::<Config>::load(Some(dir.join("desk.json")));
    assert!(notice.is_none(), "{notice:?}");
    config.tell_session = node.is_some();
    // Named as on landmass, whose words the tests read (ahjo-lo6p.2).
    config.user = "WisQi".into();
    config.desk_command = "desk".into();
    if let Some(node) = node {
        config.node = node.url.clone();
    }
    // Told of Swarm before: its notice stands over no test's words.
    config.told.insert(ahjo_app_desk::connections::SWARM.into());
    let loaded = Loaded {
        config,
        places,
        notice: None,
    };
    let (app, cx) = cx.add_window_view(move |window, cx| DeskApp::new(loaded, None, window, cx));
    if asks {
        until(cx, "the asks", |cx| {
            app.read_with(cx, |a, _| a.current_ask().is_some())
        });
    } else {
        until(cx, "every desk", |cx| {
            app.read_with(cx, |a, _| {
                a.reached() != ahjo_app_desk::app::Reached::Waiting
            })
        });
    }
    (app, cx)
}

pub use ahjo_testkit::app::until;

/// The centre of what `selector` draws, in the platform's pixels.
pub fn centre(cx: &mut VisualTestContext, selector: &'static str) -> gpui::Point<gpui::Pixels> {
    cx.run_until_parked();
    let ui = cx.update(|window, _| window.ui_scale());
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not drawn"))
        .center()
        .map(|v| v * ui)
}

/// Puts the window in front, and then behind another: one that never was in
/// front cannot go behind.
pub fn put_behind(cx: &mut VisualTestContext) {
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    cx.deactivate_window();
}

pub fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let at = centre(cx, selector);
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

/// Presses `key` and lets it go.
pub fn press(cx: &mut VisualTestContext, key: &'static str) {
    cx.simulate_keystrokes(key);
    let keystroke = gpui::Keystroke::parse(key).unwrap();
    cx.simulate_event(gpui::KeyUpEvent { keystroke });
    cx.run_until_parked();
}

/// A wheel notch down (`lines` of them) at `at`.
pub fn wheel(cx: &mut VisualTestContext, at: gpui::Point<gpui::Pixels>, lines: f32) {
    cx.simulate_event(gpui::ScrollEvent {
        position: at,
        delta: gpui::ScrollDelta::Lines(point(0., -lines)),
        ..Default::default()
    });
    cx.run_until_parked();
}

/// What the fake node was asked to do.
#[derive(Default)]
pub struct NodeState {
    /// The sessions running: a send to another fails as the node's does.
    pub live: Vec<String>,
    /// Its projects: path, name and prefix.
    pub projects: Vec<(String, String, String)>,
    /// Sessions where he has something half written: no Enter goes in with a
    /// text, as the node has it.
    pub drafted: Vec<String>,
    /// The sends that pressed no Enter, and those that were only that.
    pub pasted: Vec<String>,
    pub entered: Vec<String>,
    /// Sessions listed whose sends fail all the same.
    pub deaf: Vec<String>,
    /// How often its sessions were listed, and whether a list is kept waiting.
    pub lists: usize,
    pub holds_lists: bool,
    /// How many of the next lists fail.
    pub fails_lists: usize,
    /// Its projects cannot be read.
    pub fails_projects: bool,
    /// It cannot list one of its tmux servers, alice's.
    pub is_partial: bool,
    /// The sessions on alice's server: they stay in the list, and take
    /// nothing, while that cannot be listed.
    pub on_alice: Vec<String>,
    /// Sessions that ask the user something: a send to one is refused.
    pub asking: Vec<String>,
    /// How many sends were refused for that.
    pub refused: usize,
    /// Its list has not seen yet that they ask.
    pub hides_asking: bool,
    /// Sessions whose agent has quit: what is sent to one its shell runs.
    pub shells: Vec<String>,
    /// Its list has not seen yet that they have quit.
    pub hides_shells: bool,
    /// Agents that quit once a note is typed, before its Enter, and when one
    /// did: the list sees it a second later.
    pub quits_at_enter: Vec<String>,
    pub quit_at: Option<std::time::Instant>,
    /// Its tmux server was started anew: other sessions have the ids now.
    pub is_anew: bool,
    /// It is older than `agent_only`, and refuses a send that has it.
    pub is_old: bool,
    /// It has not read yet what its sessions run, as just after its start.
    pub is_unread: bool,
    /// It takes a send and its answer is lost.
    pub loses_answers: bool,
    /// How many of the next sends it takes and loses the answers of.
    pub loses_next: usize,
    /// It answers no send until this is over, and how many wait.
    pub holds_sends: bool,
    pub sending: usize,
    /// How many of the next launches fail.
    pub fails_launches: usize,
    /// The keys of the sends it took: a repeat of one it does not type again.
    pub keys: Vec<Value>,
    /// Every send: the session's name and the text.
    pub sent: Vec<(String, String)>,
    /// Every launch's arguments.
    pub launched: Vec<Value>,
    /// The launcher's agents, in its order.
    pub harnesses: Vec<String>,
    /// Projects paused or retired in the register: path and status. The
    /// list names them only when asked for the retired too, as the
    /// node's does for a retired one.
    pub statuses: Vec<(String, String)>,
    /// The sessions started for an issue's work: name, and why it stays
    /// (empty for one that ends).
    pub work: Vec<(String, String)>,
    /// Every `issue_end_work`: the issue, and whether only checked.
    pub end_calls: Vec<(String, bool)>,
    /// It refuses `issue_end_work` with these words.
    pub end_fails: Option<String>,
}

/// Ahjo Swarm's node as the Desk reaches it: its MCP's session and
/// project tools, answering from what the test gives it.
pub struct FakeNode {
    pub url: String,
    pub state: Arc<Mutex<NodeState>>,
}

impl FakeNode {
    pub fn start(live: &[&str], projects: &[(&str, &str, &str)]) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let url = format!("http://{}", listener.local_addr().expect("its address"));
        let state = Arc::new(Mutex::new(NodeState {
            live: live.iter().map(|s| s.to_string()).collect(),
            projects: projects
                .iter()
                .map(|(p, n, x)| (p.to_string(), n.to_string(), x.to_string()))
                .collect(),
            harnesses: vec!["claude-code".into(), "codex".into()],
            ..Default::default()
        }));
        let shared = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let state = shared.clone();
                std::thread::spawn(move || {
                    let Some(body) = read_body(&stream) else {
                        return;
                    };
                    let call: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                    let reply = node_call(&call["params"], &state);
                    let is_send = call["params"]["name"] == "session_send";
                    if is_send {
                        let mut state = state.lock().unwrap();
                        let is_next = state.loses_next > 0;
                        state.loses_next -= usize::from(is_next);
                        if is_next || state.loses_answers {
                            return;
                        }
                    }
                    let bytes = json!({"jsonrpc": "2.0", "id": 1, "result": reply}).to_string();
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{bytes}",
                        bytes.len()
                    );
                });
            }
        });
        Self { url, state }
    }

    pub fn sent(&self) -> Vec<(String, String)> {
        self.state.lock().unwrap().sent.clone()
    }

    pub fn launched(&self) -> Vec<Value> {
        self.state.lock().unwrap().launched.clone()
    }
}

/// A request's body, its head read past.
fn read_body(stream: &std::net::TcpStream) -> Option<Vec<u8>> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut length = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            length = v.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    Some(body)
}

/// A tool's result as the node's MCP gives it.
fn node_call(params: &Value, state: &Mutex<NodeState>) -> Value {
    if params["name"] == "session_list" {
        state.lock().unwrap().lists += 1;
        while state.lock().unwrap().holds_lists {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
    if params["name"] == "session_send" {
        state.lock().unwrap().sending += 1;
        while state.lock().unwrap().holds_sends {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        state.lock().unwrap().sending -= 1;
    }
    let mut s = state.lock().unwrap();
    let args = &params["arguments"];
    let done = |value: Value| json!({"content": [{"type": "text", "text": value.to_string()}], "isError": false, "structuredContent": value});
    let failed = |code: &str, message: String| {
        let text = json!({"code": code, "message": message}).to_string();
        json!({"content": [{"type": "text", "text": text}], "isError": true})
    };
    match params["name"].as_str().unwrap_or("") {
        "session_send" => {
            // By its id or its name, as the node takes it.
            let asked = args["session"].as_str().unwrap_or("");
            let by_id = asked
                .strip_prefix('$')
                .and_then(|n| n.parse::<usize>().ok());
            let named = by_id.and_then(|n| s.live.get(n).cloned());
            let session = named.unwrap_or_else(|| asked.to_string());
            if !s.live.contains(&session) {
                return failed("session_failed", format!("no session named {session}"));
            }
            if s.is_old && args.get("agent_only").is_some() {
                let words = "unknown arguments: agent_only; accepted fields: session, text, pane, enter, issue";
                return failed("invalid_argument", words.into());
            }
            if args["agent_only"] == true && s.shells.contains(&session) {
                return failed("no_agent", "no agent runs in the pane now".into());
            }
            if s.quits_at_enter.contains(&session) {
                s.quit_at = Some(std::time::Instant::now());
                return failed("not_submitted", "the text is in the pane, unsent".into());
            }
            if s.asking.contains(&session) {
                s.refused += 1;
                return failed("pane_input_blocked", "the pane asks something".into());
            }
            if s.is_partial && s.on_alice.contains(&session) {
                return failed("session_failed", "alice's server does not answer".into());
            }
            if s.deaf.contains(&session) {
                return failed("session_failed", format!("{session} did not take the text"));
            }
            let (words, enters) = (args["text"].as_str().unwrap_or(""), args["enter"] != false);
            if enters && words.is_empty() {
                assert_eq!(params["_meta"]["ahjo/by-user"], true, "only his own press");
                s.entered.push(session);
                return done(json!({"sent": true}));
            }
            if enters && s.drafted.contains(&session) {
                let why = "nothing was sent: the user has a half-written message in the composer";
                return failed("pane_input_blocked", why.into());
            }
            if !enters {
                s.pasted.push(session.clone());
            }
            let key = &args["idempotency_key"];
            if s.keys.contains(key) {
                return done(json!({"sent": true}));
            }
            s.keys.extend((!key.is_null()).then(|| key.clone()));
            s.sent
                .push((session, args["text"].as_str().unwrap_or("").to_string()));
            done(json!({"sent": true}))
        }
        "session_list" if s.fails_lists > 0 => {
            s.fails_lists -= 1;
            failed("failed", "no list now".into())
        }
        "session_list" => {
            let listed = |(i, name): (usize, &String)| {
                let is_seen = s.asking.contains(name) && !s.hides_asking;
                let has_quit =
                    (s.quit_at).is_some_and(|at| at.elapsed() > std::time::Duration::from_secs(1));
                let is_shell = s.is_unread
                    || (s.shells.contains(name) && !s.hides_shells)
                    || (s.quits_at_enter.contains(name) && has_quit);
                let mut session = json!({"id": format!("${i}"), "name": name,
                    "created": if s.is_anew { 8 } else { 7 },
                    "harness": if is_shell { "none" } else { "claude-code" },
                    "state": if is_seen { "needs-input" } else { "idle" }});
                if s.is_unread {
                    session["created"] = Value::Null;
                }
                if s.on_alice.contains(name) {
                    session["user"] = json!("alice");
                }
                session
            };
            let sessions: Vec<Value> = s.live.iter().enumerate().map(listed).collect();
            let unlisted = match s.is_partial {
                true => vec![json!({"user": "alice", "why": "no answer"})],
                false => vec![],
            };
            done(json!({"node": "test", "sessions": sessions, "unlisted": unlisted}))
        }
        "project_list" if s.fails_projects => failed("failed", "no projects now".into()),
        "project_list" => {
            let mut projects: Vec<Value> = (s.projects.iter())
                .map(|(p, n, x)| json!({"path": p, "name": n, "prefix": x, "git": true}))
                .collect();
            for (path, status) in &s.statuses {
                if status != "retired" || args["retired"] == true {
                    projects
                        .push(json!({"path": path, "name": path, "prefix": "x", "status": status}));
                }
            }
            done(json!({ "projects": projects }))
        }
        "launcher_list" => done(
            json!({"harnesses": s.harnesses.iter().map(|h| json!({"id": h, "command": h, "flags": ""})).collect::<Vec<_>>()}),
        ),
        "session_launch" if s.fails_launches > 0 => {
            s.fails_launches -= 1;
            failed("session_failed", "tmux started nothing".into())
        }
        "session_launch" => {
            // A repeat of the same key gets the first launch, as the node's does.
            let key = &args["idempotency_key"];
            if let Some(first) = s.launched.iter().position(|l| &l["idempotency_key"] == key) {
                return done(json!({"name": format!("fresh-{first}")}));
            }
            let name = format!("fresh-{}", s.launched.len());
            s.launched.push(args.clone());
            s.live.push(name.clone());
            done(json!({"node": "test", "session": name, "name": name, "folder": args["folder"]}))
        }
        "issue_end_work" => {
            let check = args["check"] == true;
            s.end_calls
                .push((args["ref"].as_str().unwrap_or("").to_string(), check));
            if let Some(why) = &s.end_fails {
                return failed("not_read", why.clone());
            }
            let unnamed = |name: &str| {
                let only = args["only"].as_array();
                only.is_some_and(|o| !o.contains(&json!(format!("${name}"))))
            };
            let sessions: Vec<Value> = (s.work.iter())
                .map(|(name, why)| {
                    let why = if unnamed(name) { "it was not named" } else { why };
                    let outcome = match (why.is_empty(), check) {
                        (false, _) => "stays",
                        (true, true) => "would_end",
                        (true, false) => "ended",
                    };
                    let mut one = json!({"session": format!("${name}"), "name": name, "issue": args["ref"], "outcome": outcome});
                    if !why.is_empty() {
                        one["why"] = json!(why);
                    }
                    one
                })
                .collect();
            if !check {
                s.work
                    .retain(|(name, why)| unnamed(name) || !why.is_empty());
            }
            done(json!({"node": "test", "issue": args["ref"], "sessions": sessions}))
        }
        other => failed("unknown_tool", format!("no tool {other}")),
    }
}
