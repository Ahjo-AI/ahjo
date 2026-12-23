//! The Brain's routes against a scratch corpus, with stand-ins for Context
//! Citadel that answer its search contract (`POST /v1/library/search`) and
//! its writes (`write`, `delete`). The browser test (`ui/e2e/brain.e2e.ts`)
//! runs the real Citadel.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ahjo_brain::brain::Brain;
use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// A scratch corpus, removed when the test ends.
struct Corpus(PathBuf);

impl Corpus {
    fn new(name: &str) -> Corpus {
        let root = std::env::temp_dir().join(format!("ahjo-80-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Corpus(root)
    }

    fn write(&self, path: &str, text: &str) {
        let file = self.0.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
}

impl Drop for Corpus {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Serves `router` on a free loopback port.
async fn serve(router: axum::Router) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    addr
}

async fn serve_brain(corpus: Option<&Path>, citadel: Option<&str>) -> SocketAddr {
    let mut config = String::from("[brain]\n");
    if let Some(path) = corpus {
        config.push_str(&format!("corpus = {:?}\n", path.to_str().unwrap()));
    }
    if let Some(url) = citadel {
        config.push_str(&format!("citadel = {url:?}\n"));
    }
    let node = ahjo_testkit::node::Node::start(&[ahjo_brain::LISTING], &config)
        .await
        .unwrap();
    let address = node.address();
    tokio::spawn(async move {
        std::future::pending::<()>().await;
        node.stop().await;
    });
    address
}

/// Call a read command, with its single argument in the test's compact notation.
async fn get(addr: SocketAddr, command: &str) -> (u16, Value) {
    let (name, argument) = command.split_once('?').unwrap_or((command, ""));
    let input = if argument.is_empty() {
        json!({})
    } else {
        let (key, value) = argument.split_once('=').unwrap();
        let value = value.replace("%20", " ").replace("%2F", "/");
        if key == "limit" {
            json!({"limit":value.parse::<u64>().unwrap()})
        } else {
            json!({key:value})
        }
    };
    request(addr, name, input).await
}

/// Call brain_write and present its commit for the save assertions.
async fn put(addr: SocketAddr, name: &str, mut body: Value) -> (u16, Value) {
    if let Some(content) = body.as_object_mut().unwrap().remove("content") {
        body["text"] = content;
    }
    let (status, answer) = request(addr, name, body).await;
    if status == 200 {
        (status, answer["commit"].clone())
    } else {
        (status, answer)
    }
}

async fn request(addr: SocketAddr, name: &str, body: Value) -> (u16, Value) {
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let body = body.to_string();
    let request = format!(
        "POST /api/call/{name} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.unwrap();
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

fn paths(list: &Value) -> Vec<&str> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|item| item["path"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn lists_the_page_files_and_reads_their_texts_for_another_machine() {
    let corpus = Corpus::new("files");
    corpus.write("knowledge/a.md", "# A\n\n[[b]]\n");
    corpus.write("knowledge/b.md", "# B\n");
    corpus.write("knowledge/notes.txt", "not a page");
    corpus.write(".git/stray.md", "# Stray\n");
    let addr = serve_brain(Some(&corpus.0), None).await;

    let (status, listed) = get(addr, "brain_list_files").await;
    assert_eq!(status, 200);
    assert_eq!(
        paths(&listed["files"]),
        ["knowledge/a.md", "knowledge/b.md"]
    );
    assert_eq!(listed["files"][1]["size"], 4);
    assert!(listed["files"][0]["modified"].as_u64().unwrap() > 0);

    let asked = serde_json::json!({"paths": ["knowledge/b.md", "knowledge/gone.md"]});
    let (status, read) = request(addr, "brain_read_texts", asked).await;
    assert_eq!(status, 200);
    assert_eq!(
        read["texts"],
        serde_json::json!([{"path": "knowledge/b.md", "text": "# B\n"}])
    );

    let outside = serde_json::json!({"paths": ["../secret.md"]});
    let (status, _) = request(addr, "brain_read_texts", outside).await;
    assert_eq!(status, 403, "a path out of the corpus is refused");
}

#[tokio::test]
async fn reads_a_page_with_its_links_and_backlinks() {
    let corpus = Corpus::new("read");
    corpus.write(
        "knowledge/upscaling/upscaling.md",
        "---\nkind: topic\nsummary: \"How example upscales big images\"\n---\n\
         # Tiled upscaling\n\nTiles overlap; see [[seams]], [[Bench results|the bench]] \
         and [the study](../../evidence/study/README.md#method).\n\
         Not yet written: [[vram-budget]].\n\n```toml\n[[steps]]\n```\n",
    );
    corpus.write(
        "knowledge/upscaling/seams.md",
        "---\nkind: note\nsummary: Blend seams\n---\n# Seam blending\n\nPart of [[upscaling]].\n",
    );
    corpus.write(
        "evidence/study/README.md",
        "---\nkind: research\n---\n# A study\n\nFor [[upscaling]] and again [[upscaling#tiles]].\n",
    );
    corpus.write("evidence/bench.md", "# Bench results\n\n41.2 img/s.\n");
    corpus.write(
        "knowledge/unrelated.md",
        "# Unrelated\n\n`[[upscaling]]` in code.\n",
    );
    corpus.write(".git/stray.md", "# Stray\n\n[[upscaling]]\n");
    let addr = serve_brain(Some(&corpus.0), None).await;

    let (status, page) = get(addr, "brain_read?path=knowledge/upscaling/upscaling.md").await;
    assert_eq!(status, 200, "{page}");
    assert_eq!(page["title"], "Tiled upscaling");
    assert_eq!(page["kind"], "topic");
    assert_eq!(page["summary"], "How example upscales big images");
    assert!(
        page["body"]
            .as_str()
            .unwrap()
            .starts_with("# Tiled upscaling")
    );
    let mut links: Vec<(&str, Option<&str>)> = page["links"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| (l["target"].as_str().unwrap(), l["page"]["path"].as_str()))
        .collect();
    links.sort();
    assert_eq!(
        links,
        [
            (
                "../../evidence/study/README.md",
                Some("evidence/study/README.md")
            ),
            ("Bench results", Some("evidence/bench.md")),
            ("seams", Some("knowledge/upscaling/seams.md")),
            ("vram-budget", None),
        ]
    );
    // By title, each once; code and dot-folders do not link.
    assert_eq!(
        paths(&page["backlinks"]),
        ["evidence/study/README.md", "knowledge/upscaling/seams.md"]
    );

    // Following a link reads the page it names.
    let (status, seams) = get(addr, "brain_read?path=knowledge/upscaling/seams.md").await;
    assert_eq!(status, 200);
    assert_eq!(seams["title"], "Seam blending");
    assert_eq!(
        paths(&seams["backlinks"]),
        ["knowledge/upscaling/upscaling.md"]
    );
}

#[tokio::test]
async fn save_route_rejects_a_stale_page_revision() {
    let corpus = Corpus::new("stale-route");
    corpus.write("notes/a.md", "# A\n");
    git(&corpus.0, &["init", "-q"]);
    git(&corpus.0, &["config", "user.name", "Fixture"]);
    git(&corpus.0, &["config", "user.email", "fixture@example.org"]);
    git(&corpus.0, &["add", "."]);
    git(&corpus.0, &["commit", "-qm", "Initial"]);
    let base = git(&corpus.0, &["rev-parse", "HEAD"]);
    let writes = citadel_writes(&corpus.0, Asked::default()).await;
    let addr = serve_brain(Some(&corpus.0), Some(&writes)).await;
    let (status, _) = put(addr, "brain_write", json!({"path":"notes/a.md", "content":"# Changed\n", "summary":"Changed", "base":base.trim()})).await;
    assert_eq!(status, 200);
    let (status, body) = put(
        addr,
        "brain_write",
        json!({"path":"notes/a.md", "content":"# Stale\n", "summary":"Stale", "base":base.trim()}),
    )
    .await;
    assert_eq!(status, 409);
    assert_eq!(body["error"]["code"], "conflict");
    assert_eq!(
        std::fs::read_to_string(corpus.0.join("notes/a.md")).unwrap(),
        "# Changed\n"
    );
}

/// The caller writes its next text over the commit a write is answered with,
/// so one that somebody else made right after it is never that commit.
#[tokio::test]
async fn a_write_is_never_answered_with_somebody_elses_later_commit() {
    let corpus = shelved("overtaken");
    let writes = citadel_writes(&corpus.0, Asked::default()).await;
    let addr = serve_brain(Some(&corpus.0), Some(&writes)).await;
    let tiles = "knowledge/tiles.md";
    let write = |over: Value| {
        let mut asked = json!({"path": tiles, "text": "# Mine\n", "summary": OVERTAKEN});
        asked
            .as_object_mut()
            .unwrap()
            .extend(over.as_object().unwrap().clone());
        asked
    };
    let log = || git(&corpus.0, &["log", "--format=%H", "--", tiles]);

    let (status, made) = request(addr, "brain_write", write(json!({"new": true}))).await;
    assert_eq!(status, 200, "{made}");
    let hash = made["commit"]["hash"].as_str().unwrap().to_owned();
    assert_eq!(log().lines().nth(1), Some(hash.as_str()), "its own commit");
    let mut next = write(json!({"base": hash}));
    next["text"] = "# Mine again\n".into();
    let (status, _) = request(addr, "brain_write", next).await;
    assert_eq!(status, 409, "theirs is not written over unseen");

    // Citadel itself may read the commit only after somebody else's.
    let mut late = write(json!({"replace": true}));
    late["text"] = "# Mine at last\n".into();
    late["summary"] = OVERTAKEN_EARLY.into();
    let (status, late) = request(addr, "brain_write", late).await;
    assert_eq!((status, &late["committed"]), (200, &json!(true)), "{late}");
    assert_eq!(late["commit"]["hash"], "", "theirs is not named");

    // One that changed nothing has no commit of its own to name.
    corpus.write(tiles, "# Mine\n");
    git(&corpus.0, &["commit", "-qam", "Mine"]);
    let (status, same) = request(addr, "brain_write", write(json!({"replace": true}))).await;
    assert_eq!(status, 200, "{same}");
    assert_eq!(
        (&same["committed"], &same["commit"]["hash"]),
        (&json!(false), &json!(""))
    );

    // Nor is the page made again by somebody the removal.
    let head = git(&corpus.0, &["rev-parse", "HEAD"]);
    let gone = json!({"path": tiles, "summary": OVERTAKEN, "base": head.trim()});
    let (status, gone) = request(addr, "brain_delete", gone).await;
    assert_eq!(status, 200, "{gone}");
    let own = log().lines().nth(1).unwrap().to_owned();
    assert_eq!(gone["commit"]["hash"], own.as_str(), "{gone}");
}

/// The pages may be a folder of a larger repository.
#[tokio::test]
async fn a_write_names_its_commit_also_in_a_folder_of_a_repository() {
    let corpus = shelved("inner");
    let inner = corpus.0.join("knowledge");
    let writes = citadel_writes(&inner, Asked::default()).await;
    let addr = serve_brain(Some(&inner), Some(&writes)).await;
    let asked = json!({"path": "tiles.md", "text": "# Mine\n", "summary": "Add", "new": true});
    let (status, made) = request(addr, "brain_write", asked).await;
    assert_eq!(status, 200, "{made}");
    let head = git(&corpus.0, &["rev-parse", "HEAD"]);
    assert_eq!(made["commit"]["hash"], head.trim());
}

#[tokio::test]
async fn related_pages_are_those_it_links_to_and_those_that_link_to_it() {
    let corpus = Corpus::new("related");
    corpus.write("notes/a.md", "# A\n\n[[b]] and [[a]] itself\n");
    corpus.write("notes/b.md", "# B\n\n[[a]]\n");
    corpus.write("notes/c.md", "# C\n");
    corpus.write("notes/d.md", "# D\n\n[[a]]\n");
    let addr = serve_brain(Some(&corpus.0), None).await;
    let (_, page) = get(addr, "brain_read?path=notes/a.md").await;
    assert_eq!(paths(&page["related"]), ["notes/b.md", "notes/d.md"]);
    let (_, page) = get(addr, "brain_read?path=notes/b.md").await;
    assert_eq!(paths(&page["related"]), ["notes/a.md"]);
}

/// The brain from before Ahjo Brain has no policy file, so the node says which
/// of its pages an app shows, which are records and which wait in the inbox.
#[tokio::test]
async fn an_app_keeps_the_pages_of_a_brain_from_before_by_its_old_rules() {
    let corpus = Corpus::new("sync");
    for (path, text) in [
        (
            "knowledge/tea/tea.md",
            "# Tea\n\nOf [[water]] and [[study]].\n",
        ),
        ("knowledge/tea/water.md", "# Water\n"),
        (
            "knowledge/_inbox/fog.md",
            "---\norigin: ahjo-brain\n---\n# Fog\n",
        ),
        ("knowledge/MAP.md", "# Map\n"),
        ("knowledge/maps/tea.md", "# Tea map\n"),
        ("evidence/study.md", "# Loose\n"),
        ("evidence/trials/study.md", "# Study\n"),
        ("projects/kite/project-kite.md", "# Kite\n"),
        ("projects/kite/README.md", "# Beside it\n"),
        ("self/pace.md", "# Pace\n"),
        ("drafts/x.md", "# Elsewhere\n"),
    ] {
        corpus.write(path, text);
    }
    git(&corpus.0, &["init", "-q"]);
    git(&corpus.0, &["add", "-A"]);
    git(&corpus.0, &["commit", "-q", "-m", "First"]);
    let addr = serve_brain(Some(&corpus.0), None).await;

    let first = synced(addr, json!({}), |said| said["partial"].is_null()).await;
    assert_eq!(first["is_whole"], true);
    let mut pages: Vec<(&str, bool, bool)> = (first["pages"].as_array().unwrap().iter())
        .map(|page| {
            let is = |name: &str| page[name].as_bool().unwrap();
            let path = page["page"]["path"].as_str().unwrap();
            (path, is("is_record"), is("is_inbox"))
        })
        .collect();
    pages.sort();
    assert_eq!(
        pages,
        [
            ("evidence/study.md", true, false),
            ("evidence/trials/study.md", true, false),
            ("knowledge/_inbox/fog.md", false, true),
            ("knowledge/tea/tea.md", false, false),
            ("knowledge/tea/water.md", false, false),
            ("projects/kite/project-kite.md", false, false),
            ("self/pace.md", false, false),
        ]
    );

    // Only what changed is told after that, and the inbox's page is told of
    // when it has a place.
    corpus.write(
        "knowledge/tea/fog.md",
        "---\norigin: ahjo-brain\n---\n# Fog\n",
    );
    std::fs::remove_file(corpus.0.join("knowledge/_inbox/fog.md")).unwrap();
    git(&corpus.0, &["add", "-A"]);
    git(&corpus.0, &["commit", "-q", "-m", "File the fog"]);
    let asked = json!({ "after": first["mark"] });
    let next = synced(addr, asked, |said| said["gone"] != json!([])).await;
    assert_eq!(next["is_whole"], false);
    assert_eq!(next["gone"], json!(["knowledge/_inbox/fog.md"]));
    assert_eq!(next["pages"][0]["page"]["path"], "knowledge/tea/fog.md");
    let (_, filed) = get(addr, "brain_list_filed").await;
    assert_eq!(filed["filed"][0]["path"], "knowledge/_inbox/fog.md");
    assert_eq!(filed["filed"][0]["to"], json!(["knowledge/tea/fog.md"]));
    let (_, days) = get(addr, "brain_list_days").await;
    assert_eq!(days["days"].as_array().unwrap().len(), 1);

    // Reading left nothing of its own with the pages.
    assert_eq!(git(&corpus.0, &["status", "--porcelain", "--ignored"]), "");
}

/// What `brain_sync` answers to `asked`, once `is_there` finds it told.
async fn synced(addr: SocketAddr, asked: Value, is_there: impl Fn(&Value) -> bool) -> Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let (status, said) = request(addr, "brain_sync", asked.clone()).await;
        assert_eq!(status, 200, "{said}");
        if is_there(&said) {
            return said;
        }
        assert!(std::time::Instant::now() < deadline, "{said}");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn refuses_paths_outside_the_corpus() {
    let corpus = Corpus::new("refuse");
    corpus.write("knowledge/a.md", "# A\n");
    corpus.write(".git/b.md", "# B\n");
    let outside = Corpus::new("outside");
    outside.write("secret.md", "# Secret\n");
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        outside.0.join("secret.md"),
        corpus.0.join("knowledge/link.md"),
    )
    .unwrap();
    let addr = serve_brain(Some(&corpus.0), None).await;

    let secret = outside.0.join("secret.md");
    let cases = [
        ("knowledge/a.md", 200),
        ("knowledge/missing.md", 404),
        ("knowledge/../knowledge/a.md", 403),
        ("../outside.md", 403),
        (secret.to_str().unwrap(), 403),
        (".git/b.md", 403),
        ("knowledge", 400),
        ("", 403),
        #[cfg(unix)]
        ("knowledge/link.md", 403),
    ];
    for (path, expected) in cases {
        let (status, body) = get(addr, &format!("brain_read?path={path}")).await;
        assert_eq!(status, expected, "{path}: {body}");
        if expected != 200 {
            assert!(body["error"]["message"].is_string(), "{path}: {body}");
        }
    }
}

/// What the stand-in Citadel was asked.
type Asked = Arc<Mutex<Vec<Value>>>;

async fn citadel(asked: Asked) -> SocketAddr {
    async fn search(State(asked): State<Asked>, Json(body): Json<Value>) -> Json<Value> {
        asked.lock().unwrap().push(body);
        // Citadel's order is its ranking; it carries more fields than Ahjo reads.
        Json(json!({ "results": [
            { "id": "upscaling", "slug": "upscaling", "path": "knowledge/upscaling/upscaling.md",
              "title": "Tiled upscaling", "kind": "topic", "collection": "knowledge",
              "summary": "How example upscales", "snippet": "»Tiles« overlap" },
            { "id": "bench", "slug": "bench", "path": "evidence/bench.md",
              "title": "Bench results", "kind": "", "collection": "evidence",
              "summary": "", "snippet": "»tiles« per second" },
        ], "truncated": true }))
    }
    let router = axum::Router::new()
        .route("/v1/library/search", post(search))
        .with_state(asked);
    serve(router).await
}

/// The message of a write that somebody else's commit follows before its
/// answer is read.
const OVERTAKEN: &str = "Overtaken";

/// The message of one that it follows before Citadel reads which commit it
/// made.
const OVERTAKEN_EARLY: &str = "Overtaken early";

/// A stand-in for Citadel's writes over the corpus at `root`, as Citadel
/// makes them: each page written or removed is a commit of its own, as
/// Citadel, its message followed by the caller's origin; refused when the
/// caller reads another checkout (`X-Brain-Root`) or another writer's change
/// to the page is uncommitted, and put back when git refuses the commit.
/// Citadel's brain check is not stood in for. Each body is kept as asked,
/// with its route and the root the caller named.
async fn citadel_writes(root: &Path, asked: Asked) -> String {
    #[derive(Clone)]
    struct Writes {
        root: PathBuf,
        asked: Asked,
    }
    async fn answer(
        w: Writes,
        headers: HeaderMap,
        body: Value,
        route: &str,
    ) -> (StatusCode, Json<Value>) {
        let claimed = headers
            .get("x-brain-root")
            .map(|v| v.to_str().unwrap().to_owned());
        let mut kept = body.clone();
        kept["route"] = json!(route);
        kept["root"] = json!(claimed);
        w.asked.lock().unwrap().push(kept);
        let removing = route == "delete";
        let (status, answer) = tokio::task::spawn_blocking(move || {
            let mut answer = apply(&w.root, claimed, &body, removing);
            let is_early = body["message"] == OVERTAKEN_EARLY;
            if is_early || body["message"] == OVERTAKEN {
                let page = body["path"].as_str().unwrap();
                std::fs::write(w.root.join(page), "# Theirs\n").unwrap();
                git(&w.root, &["add", "--", page]);
                git(&w.root, &["commit", "-qam", "Theirs", "--allow-empty"]);
            }
            if is_early {
                answer.1["revision"] = git(&w.root, &["rev-parse", "HEAD"]).trim().into();
            }
            answer
        })
        .await
        .unwrap();
        (status, Json(answer))
    }
    async fn write(
        State(w): State<Writes>,
        h: HeaderMap,
        Json(b): Json<Value>,
    ) -> (StatusCode, Json<Value>) {
        answer(w, h, b, "write").await
    }
    async fn delete(
        State(w): State<Writes>,
        h: HeaderMap,
        Json(b): Json<Value>,
    ) -> (StatusCode, Json<Value>) {
        answer(w, h, b, "delete").await
    }
    fn apply(
        root: &Path,
        claimed: Option<String>,
        body: &Value,
        removing: bool,
    ) -> (StatusCode, Value) {
        let refuse = |status: u16, error: String| {
            (
                StatusCode::from_u16(status).unwrap(),
                json!({ "error": error }),
            )
        };
        if let Some(claimed) = &claimed
            && Path::new(claimed).canonicalize().ok() != root.canonicalize().ok()
        {
            return refuse(
                409,
                format!(
                    "this Citadel writes the brain at {}, not at {claimed}",
                    root.display()
                ),
            );
        }
        let run = |args: &[&str]| {
            ahjo_testkit::git()
                .current_dir(root)
                .args(args)
                .output()
                .unwrap()
        };
        let rel = body["path"].as_str().unwrap();
        let message = format!("{} (local)", body["message"].as_str().unwrap());
        if !run(&["status", "--porcelain", "--", rel]).stdout.is_empty() {
            return refuse(
                409,
                format!("{rel} has an uncommitted change by another writer; try again shortly"),
            );
        }
        let newest = String::from_utf8(run(&["log", "-1", "--format=%H", "--", rel]).stdout)
            .unwrap()
            .trim()
            .to_owned();
        let file = root.join(rel);
        let before = std::fs::read_to_string(&file).ok();
        // Citadel's preconditions, as context-citadel's lib/library.js holds them
        // (ctx-1hm): text the page holds is no change; then one of new,
        // base and replace, or base_required naming the newest commit.
        let base = body.get("base").and_then(Value::as_str);
        let flag = |name: &str| body.get(name).and_then(Value::as_bool) == Some(true);
        let content = body["content"].as_str();
        if !removing && before.is_some() && before.as_deref() == content {
            return (StatusCode::OK, json!({ "path": rel, "committed": false }));
        }
        let required = |what: &str| {
            (
                StatusCode::PRECONDITION_REQUIRED,
                json!({ "error": format!("{what} {rel} needs base: now {newest}"),
                        "code": "base_required" }),
            )
        };
        if removing && base.is_none() && !run(&["ls-files", "--", rel]).stdout.is_empty() {
            return required("removing");
        }
        if !removing {
            if [flag("new"), flag("replace"), base.is_some()]
                .iter()
                .filter(|given| **given)
                .count()
                > 1
            {
                return refuse(400, "pass one of new, base and replace".to_owned());
            }
            let absent = || refuse(404, format!("no page {rel}: write with new: true"));
            if flag("new") {
                if before.is_some() {
                    return refuse(
                        409,
                        format!("{rel} exists, its newest commit {newest}: base or replace: true"),
                    );
                }
            } else if base.is_some() {
                if before.is_none() && base != Some(newest.as_str()) {
                    return absent();
                }
            } else if before.is_none() {
                return absent();
            } else if !flag("replace") {
                return required("writing");
            }
        }
        if let Some(base) = base
            && newest != base
        {
            return refuse(
                409,
                format!("{rel} changed since the base revision; its newest commit is now {newest}"),
            );
        }
        if removing {
            if run(&["ls-files", "--", rel]).stdout.is_empty() {
                return refuse(404, format!("{rel} is not a page in the brain"));
            }
            run(&["rm", "-q", "--", rel]);
        } else {
            std::fs::write(&file, content.unwrap()).unwrap();
            run(&["add", "--", rel]);
        }
        let identity = [
            "-c",
            "user.name=Citadel",
            "-c",
            "user.email=citadel@example.org",
        ];
        let committed =
            run(&[&identity[..], &["commit", "-q", "-m", &message, "--", rel]].concat());
        if !committed.status.success() {
            run(&["reset", "-q", "--", rel]);
            match before {
                Some(before) => std::fs::write(&file, before).unwrap(),
                None => drop(std::fs::remove_file(&file)),
            }
            // Citadel's brain check refusal is 422; any other failed
            // commit, such as a hook's, 502.
            let why = String::from_utf8_lossy(&committed.stderr).into_owned();
            let status = if why.contains("brain check refuses this commit") {
                422
            } else {
                502
            };
            return refuse(status, why);
        }
        let revision = String::from_utf8(run(&["rev-parse", "HEAD"]).stdout).unwrap();
        (
            StatusCode::OK,
            json!({ "path": rel, "committed": true, "revision": revision.trim() }),
        )
    }
    let router = axum::Router::new()
        .route("/v1/library/write", post(write))
        .route("/v1/library/delete", post(delete))
        .with_state(Writes {
            root: root.to_owned(),
            asked,
        });
    format!("http://{}", serve(router).await)
}

/// The corpus root as the node names it to Citadel.
fn named(root: &Path) -> Value {
    json!(root.canonicalize().unwrap().to_str().unwrap())
}

#[tokio::test]
async fn searches_through_citadel_keeping_its_ranking() {
    let asked = Asked::default();
    let url = format!("http://{}", citadel(asked.clone()).await);
    let addr = serve_brain(None, Some(&url)).await;

    let (status, answer) = get(addr, "brain_search?query=tiles%20overlap").await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        paths(&answer["results"]),
        ["knowledge/upscaling/upscaling.md", "evidence/bench.md"]
    );
    assert_eq!(answer["results"][0]["snippet"], "»Tiles« overlap");
    assert_eq!(answer["results"][1]["collection"], "evidence");
    assert_eq!(answer["truncated"], true, "Citadel had more than it gave");
    assert_eq!(
        *asked.lock().unwrap(),
        [json!({ "query": "tiles overlap", "limit": 50 })]
    );

    // An empty search asks nothing.
    let (status, answer) = get(addr, "brain_search?query=%20").await;
    assert_eq!(status, 200);
    assert_eq!(answer["results"], json!([]));
    assert_eq!(asked.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn says_what_is_missing() {
    let unconfigured = serve_brain(None, None).await;
    let (status, body) = get(unconfigured, "brain_search?query=x").await;
    assert_eq!(status, 503);
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("[brain].citadel")
    );
    let (status, body) = get(unconfigured, "brain_read?path=a.md").await;
    assert_eq!(status, 503);
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("[brain].corpus")
    );
    // A corpus without a Citadel is read, never written: Citadel is the
    // brain's one writer.
    let corpus = Corpus::new("no-writer");
    corpus.write("knowledge/a.md", "# A\n");
    let reader = serve_brain(Some(&corpus.0), None).await;
    let (status, body) = put(
        reader,
        "brain_write",
        json!({ "path": "knowledge/a.md", "content": "# B\n" }),
    )
    .await;
    assert_eq!(status, 503, "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("[brain].citadel")
    );
    let (status, _) = put(
        reader,
        "brain_delete",
        json!({ "path": "knowledge/a.md", "summary": "Gone" }),
    )
    .await;
    assert_eq!(status, 503);
    assert_eq!(
        std::fs::read_to_string(corpus.0.join("knowledge/a.md")).unwrap(),
        "# A\n"
    );
    let (status, body) = get(unconfigured, "brain_read?path=a.md").await;
    assert_eq!(status, 503);
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("[brain].corpus")
    );

    // A Citadel that is not there is a bad gateway, not an empty answer.
    let gone = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", gone.local_addr().unwrap());
    drop(gone);
    let addr = serve_brain(None, Some(&url)).await;
    let (status, body) = get(addr, "brain_search?query=x").await;
    assert_eq!(status, 502);
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Citadel")
    );

    let nowhere = Path::new("/nonexistent/ahjo-80");
    assert!(Brain::new(nowhere, Some(nowhere), None).is_err());
}

/// Runs git in `dir` as the Librarian, who writes the corpus between edits.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = ahjo_testkit::git()
        .current_dir(dir)
        .args([
            "-c",
            "user.name=Librarian",
            "-c",
            "user.email=librarian@example.org",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// A page is removed through Citadel as one commit of its own, only with a
/// reason; Citadel's refusals (a stale base, a dirty page, its brain check
/// finding a page that still links to it) come back with its reason.
#[tokio::test]
async fn a_delete_is_one_commit_and_says_why_citadel_refuses_one() {
    let corpus = shelved("delete");
    corpus.write("knowledge/tiles.md", "# Tiles\n\nSee [[seams]].\n");
    git(&corpus.0, &["add", "-A"]);
    git(&corpus.0, &["commit", "-q", "-m", "Link the seams"]);
    let asked = Asked::default();
    let writes = citadel_writes(&corpus.0, asked.clone()).await;
    let addr = serve_brain(Some(&corpus.0), Some(&writes)).await;
    let delete = |path: &str, base: &str| json!({ "path": path, "summary": "Superseded by tiles", "base": base });
    let head = git(&corpus.0, &["rev-parse", "HEAD"]);
    let head = head.trim();

    // Not from its newest commit: Citadel refuses, and the base reached it.
    let (status, body) = put(addr, "brain_delete", delete("knowledge/tiles.md", "f00")).await;
    assert_eq!(status, 409, "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("changed since the base"),
        "{body}"
    );
    assert_eq!(asked.lock().unwrap().last().unwrap()["base"], "f00");
    // No reason given: refused by the node.
    let (status, _) = request(
        addr,
        "brain_delete",
        json!({ "path": "knowledge/tiles.md", "summary": " " }),
    )
    .await;
    assert_eq!(status, 400);

    // Somebody's uncommitted change: refused, and left as it is.
    corpus.write("self/pace.md", "# Pace\n\nFast now.\n");
    let (status, body) = put(addr, "brain_delete", delete("self/pace.md", "")).await;
    assert_eq!(status, 409, "{body}");
    assert!(corpus.0.join("self/pace.md").exists());

    let (status, commit) = put(addr, "brain_delete", delete("knowledge/tiles.md", head)).await;
    assert_eq!(status, 200, "{commit}");
    assert_eq!(commit["message"], "Superseded by tiles (local)");
    assert_eq!(commit["author"], "Citadel");
    assert_eq!(
        asked.lock().unwrap().last().unwrap(),
        &json!({ "route": "delete", "path": "knowledge/tiles.md", "base": head,
                 "message": "Superseded by tiles", "root": named(&corpus.0) }),
    );
    assert_eq!(
        commit["hash"],
        git(&corpus.0, &["rev-parse", "HEAD"]).trim()
    );
    assert!(!corpus.0.join("knowledge/tiles.md").exists());
    let log = git(
        &corpus.0,
        &["log", "-1", "--format=%an <%ae>|%s", "--name-status"],
    );
    assert_eq!(
        log.trim(),
        "Citadel <citadel@example.org>|Superseded by tiles (local)\n\nD\tknowledge/tiles.md"
    );
    assert_eq!(
        git(&corpus.0, &["status", "--porcelain"]).trim(),
        "M self/pace.md",
        "only the removal is committed"
    );

    // No base: refused, naming the commit to remove it from.
    let seams = git(
        &corpus.0,
        &["log", "-1", "--format=%H", "--", "knowledge/seams.md"],
    );
    let seams = seams.trim();
    let merged = json!({ "path": "knowledge/seams.md", "summary": "Merged into upscaling" });
    let (status, body) = put(addr, "brain_delete", merged).await;
    assert_eq!(status, 428, "{body}");
    assert_eq!(body["error"]["code"], "base_required");
    assert!(
        body["error"]["message"].as_str().unwrap().contains(seams),
        "{body}"
    );
    assert!(corpus.0.join("knowledge/seams.md").exists());
    let merged =
        json!({ "path": "knowledge/seams.md", "summary": "Merged into upscaling", "base": seams });
    let (status, commit) = put(addr, "brain_delete", merged).await;
    assert_eq!(status, 200, "{commit}");
    for (path, expected) in [("../x.md", 403), ("knowledge/seams.md", 404)] {
        let (status, body) = put(addr, "brain_delete", delete(path, "")).await;
        assert_eq!(status, expected, "{path}: {body}");
    }

    // A removal Citadel's check refuses (here a page still linking to it)
    // says Citadel's reason under its own code, and the page is as it was.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let hook = corpus.0.join(".git/hooks/pre-commit");
        std::fs::write(
            &hook,
            "#!/bin/sh\necho 'brain check refuses this commit' >&2\n\
             echo 'broken link [[upscaling]] in self/elsewhere.md' >&2\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        let base = git(
            &corpus.0,
            &["log", "-1", "--format=%H", "--", "knowledge/upscaling.md"],
        );
        let linked =
            json!({ "path": "knowledge/upscaling.md", "summary": "Gone", "base": base.trim() });
        let (status, body) = put(addr, "brain_delete", linked).await;
        assert_eq!(status, 422, "{body}");
        assert_eq!(body["error"]["code"], "check_refused", "{body}");
        let message = body["error"]["message"].as_str().unwrap();
        assert!(
            message.contains("broken link [[upscaling]] in self/elsewhere.md"),
            "{message}"
        );
        assert!(corpus.0.join("knowledge/upscaling.md").exists());
        assert_eq!(
            git(&corpus.0, &["status", "--porcelain"]).trim(),
            "M self/pace.md",
            "the page is back, neither removed nor staged"
        );
    }
}

/// A corpus in git: two commits by the Librarian.
fn shelved(name: &str) -> Corpus {
    let corpus = Corpus::new(name);
    git(&corpus.0, &["init", "-q"]);
    corpus.write(
        "knowledge/upscaling.md",
        "---\nkind: topic\n---\n# Tiled upscaling\n\nTiles.\n",
    );
    corpus.write("self/pace.md", "# Pace\n\nSlow.\n");
    corpus.write("knowledge/notes.txt", "not a page\n");
    git(&corpus.0, &["add", "-A"]);
    git(&corpus.0, &["commit", "-q", "-m", "Shelve the first pages"]);
    corpus.write("knowledge/seams.md", "# Seam blending\n");
    corpus.write(
        "knowledge/upscaling.md",
        "---\nkind: topic\n---\n# Tiled upscaling\n\nTiles overlap.\n",
    );
    git(&corpus.0, &["add", "-A"]);
    git(&corpus.0, &["commit", "-q", "-m", "File seams"]);
    corpus
}

#[tokio::test]
async fn lists_collections_arrivals_and_a_pages_history() {
    let corpus = shelved("shelves");
    corpus.write(".hidden/x.md", "# Hidden\n");
    corpus.write("evidence/.keep", "");
    let addr = serve_brain(Some(&corpus.0), None).await;

    let (status, body) = get(addr, "brain_list_collections").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["collections"],
        json!([
            { "name": "evidence", "pages": 0 },
            { "name": "knowledge", "pages": 2 },
            { "name": "self", "pages": 1 },
        ])
    );

    // Newest first, each with the pages it touched, by title.
    let (status, body) = get(addr, "brain_list_changes").await;
    assert_eq!(status, 200, "{body}");
    let changes = body["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0]["message"], "File seams");
    assert_eq!(changes[0]["author"], "Librarian");
    assert_eq!(
        paths(&changes[0]["pages"]),
        ["knowledge/seams.md", "knowledge/upscaling.md"]
    );
    assert_eq!(changes[0]["pages"][0]["title"], "Seam blending");
    // The text file was in the commit, and is no page.
    assert_eq!(
        paths(&changes[1]["pages"]),
        ["knowledge/upscaling.md", "self/pace.md"]
    );
    assert!(body["error"].is_null());
    let (_, one) = get(addr, "brain_list_changes?limit=1").await;
    assert_eq!(one["changes"].as_array().unwrap().len(), 1);
    let (status, _) = get(addr, "brain_list_changes?limit=0").await;
    assert_eq!(status, 400);

    let (status, body) = get(addr, "brain_list_collection?name=knowledge").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        paths(&body["pages"]),
        ["knowledge/seams.md", "knowledge/upscaling.md"]
    );
    assert_eq!(body["pages"][1]["title"], "Tiled upscaling");
    assert_eq!(body["pages"][1]["kind"], "topic");
    assert_eq!(body["pages"][1]["author"], "Librarian");
    assert!(
        body["pages"][1]["updated"]
            .as_str()
            .unwrap()
            .starts_with("20")
    );
    // A page at a time: the cursor goes on after the last path given.
    let one = json!({"name": "knowledge", "limit": 1});
    let (_, first) = request(addr, "brain_list_collection", one).await;
    assert_eq!(paths(&first["pages"]), ["knowledge/seams.md"]);
    assert_eq!(first["next_cursor"], "knowledge/seams.md");
    let on = json!({"name": "knowledge", "limit": 1, "cursor": first["next_cursor"]});
    let (_, last) = request(addr, "brain_list_collection", on).await;
    assert_eq!(paths(&last["pages"]), ["knowledge/upscaling.md"]);
    assert!(last.get("next_cursor").is_none(), "{last}");
    let none = json!({"name": "knowledge", "limit": 0});
    assert_eq!(request(addr, "brain_list_collection", none).await.0, 400);
    for (name, status) in [("missing", 404), (".hidden", 403), ("../x", 403), ("", 403)] {
        let (got, body) = get(addr, &format!("brain_list_collection?name={name}")).await;
        assert_eq!(got, status, "{name}: {body}");
    }

    let (status, page) = get(addr, "brain_read?path=knowledge/upscaling.md").await;
    assert_eq!(status, 200, "{page}");
    let messages: Vec<&str> = page["history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["message"].as_str().unwrap())
        .collect();
    assert_eq!(messages, ["File seams", "Shelve the first pages"]);
    assert_eq!(page["author"], "Librarian");
    assert_eq!(page["updated"], page["history"][0]["time"]);
    assert_eq!(page["front"], "---\nkind: topic\n---\n");
    assert!(page.get("history_error").is_none());
}

/// An edit is written through Citadel, the brain's one writer, as one
/// commit, and read back from the corpus.
#[tokio::test]
async fn an_edit_is_one_commit_through_citadel() {
    let corpus = shelved("save");
    let asked = Asked::default();
    let writes = citadel_writes(&corpus.0, asked.clone()).await;
    let addr = serve_brain(Some(&corpus.0), Some(&writes)).await;
    // Somebody else's change elsewhere stays theirs.
    corpus.write("self/pace.md", "# Pace\n\nFast now.\n");

    let text = "---\nkind: topic\n---\n# Tiled upscaling\n\nTiles overlap by 64 px.\n";
    let save = json!({ "path": "knowledge/upscaling.md", "content": text,
                       "summary": "Say the overlap", "replace": true });
    let (status, commit) = put(addr, "brain_write", save.clone()).await;
    assert_eq!(status, 200, "{commit}");
    assert_eq!(commit["message"], "Say the overlap (local)");
    assert_eq!(commit["author"], "Citadel");
    assert_eq!(
        asked.lock().unwrap()[0],
        json!({ "route": "write", "path": "knowledge/upscaling.md", "content": text,
                "message": "Say the overlap", "replace": true, "root": named(&corpus.0) })
    );
    let log = git(
        &corpus.0,
        &["log", "-1", "--format=%an <%ae>|%s", "--name-only"],
    );
    assert_eq!(
        log.trim(),
        "Citadel <citadel@example.org>|Say the overlap (local)\n\nknowledge/upscaling.md"
    );
    let (_, page) = get(addr, "brain_read?path=knowledge/upscaling.md").await;
    assert_eq!(
        page["body"],
        "# Tiled upscaling\n\nTiles overlap by 64 px.\n"
    );
    assert_eq!(page["history"][0]["hash"], commit["hash"]);
    assert_eq!(page["author"], "Citadel");
    assert_eq!(
        git(&corpus.0, &["status", "--porcelain"]).trim(),
        "M self/pace.md",
        "only the edited page is committed"
    );

    // The same text again commits nothing and answers the last commit.
    let (status, again) = put(addr, "brain_write", save).await;
    assert_eq!((status, &again["hash"]), (200, &commit["hash"]));
    // No summary: Edit and the path.
    let plain = json!({ "path": "knowledge/seams.md", "content": "# Seam blending\n\nFeather.\n",
                        "replace": true });
    let (_, commit) = put(addr, "brain_write", plain).await;
    assert_eq!(commit["message"], "Edit knowledge/seams.md (local)");

    // A Citadel writing another checkout is refused, and says so.
    let elsewhere = shelved("save-elsewhere");
    let other = citadel_writes(&elsewhere.0, Asked::default()).await;
    let astray = serve_brain(Some(&corpus.0), Some(&other)).await;
    let edit = json!({ "path": "knowledge/seams.md", "content": "# Seams\n", "replace": true });
    let (status, body) = put(astray, "brain_write", edit).await;
    assert_eq!(status, 409, "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("writes the brain at"),
        "{body}"
    );

    // A page already changed in the corpus is refused, and left as it is.
    let dirty = json!({ "path": "self/pace.md", "content": "# Pace\n", "replace": true });
    let (status, body) = put(addr, "brain_write", dirty).await;
    assert_eq!(status, 409, "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("uncommitted")
    );
    let pace = std::fs::read_to_string(corpus.0.join("self/pace.md")).unwrap();
    assert_eq!(pace, "# Pace\n\nFast now.\n");

    for (path, expected) in [
        ("../x.md", 403),
        ("knowledge/new.md", 404),
        (".git/config", 403),
    ] {
        let (status, body) =
            put(addr, "brain_write", json!({ "path": path, "content": "x" })).await;
        assert_eq!(status, expected, "{path}: {body}");
    }
    let (status, _) = put(addr, "brain_write", json!({ "content": "x" })).await;
    assert_eq!(status, 400);
}

/// A write creates only a page that is not there and changes one only
/// from the commit it was read at, or over whatever it holds when asked to
/// replace it; a write of the text a page already holds changes nothing,
/// so a retry of one that landed is safe.
#[tokio::test]
async fn a_write_creates_new_pages_and_changes_one_only_from_its_newest_commit() {
    let corpus = shelved("preconditions");
    let asked = Asked::default();
    let writes = citadel_writes(&corpus.0, asked.clone()).await;
    let addr = serve_brain(Some(&corpus.0), Some(&writes)).await;
    let newest = |path: &str| {
        git(&corpus.0, &["log", "-1", "--format=%H", "--", path])
            .trim()
            .to_owned()
    };
    let error = |body: &Value| body["error"]["message"].as_str().unwrap().to_owned();
    let tiles = "knowledge/tiles.md";

    // Create: a page git never had is written from no commit at all.
    let create = json!({"path": tiles, "text": "# Tiles\n", "summary": "File tiles", "new": true});
    let (status, created) = request(addr, "brain_write", create.clone()).await;
    assert_eq!(status, 200, "{created}");
    assert_eq!(
        (&created["path"], &created["committed"]),
        (&json!(tiles), &json!(true))
    );
    assert_eq!(created["commit"]["hash"], newest(tiles));
    assert_eq!(asked.lock().unwrap().last().unwrap()["new"], true);
    // Its retry finds it written and changes nothing.
    let (status, again) = request(addr, "brain_write", create).await;
    assert_eq!(status, 200, "{again}");
    assert_eq!(again["committed"], false);
    assert_eq!(again["commit"]["hash"], created["commit"]["hash"]);
    // Creating over a page that is there is refused, naming its commit.
    let over = json!({"path": tiles, "text": "# Other tiles\n", "new": true});
    let (status, body) = request(addr, "brain_write", over).await;
    assert_eq!(
        (status, body["error"]["code"].as_str()),
        (409, Some("conflict")),
        "{body}"
    );
    assert!(
        error(&body).contains(&newest(tiles)) && error(&body).contains("replace"),
        "{body}"
    );
    // A change with no base or replace is refused, naming the commit.
    let no_precondition = json!({"path": tiles, "text": "# Tiles\n\nOverlap.\n"});
    let (status, body) = request(addr, "brain_write", no_precondition).await;
    assert_eq!(status, 428, "{body}");
    assert_eq!(body["error"]["code"], "base_required");
    assert!(error(&body).contains(&newest(tiles)), "{body}");
    // From its newest commit, a change is written.
    let read_at = newest(tiles);
    let edit = json!({"path": tiles, "text": "# Tiles\n\nOverlap.\n", "base": read_at});
    let (status, edited) = request(addr, "brain_write", edit.clone()).await;
    assert_eq!(
        (status, &edited["committed"]),
        (200, &json!(true)),
        "{edited}"
    );
    // Its retry, from a base now old, changes nothing and is no conflict.
    let (status, again) = request(addr, "brain_write", edit).await;
    assert_eq!(
        (status, &again["committed"]),
        (200, &json!(false)),
        "{again}"
    );
    // Other text from that old base is refused, naming the commit now, and
    // the newer page stays.
    let stale = json!({"path": tiles, "text": "# Tiles\n\nGone.\n", "base": read_at});
    let (status, body) = request(addr, "brain_write", stale).await;
    assert_eq!(
        (status, body["error"]["code"].as_str()),
        (409, Some("conflict")),
        "{body}"
    );
    assert!(error(&body).contains(&newest(tiles)), "{body}");
    let held = std::fs::read_to_string(corpus.0.join(tiles)).unwrap();
    assert_eq!(held, "# Tiles\n\nOverlap.\n");
    // Replace overwrites whatever it holds.
    let replace = json!({"path": tiles, "text": "# Tiles\n\nReplaced.\n", "replace": true});
    let (status, replaced) = request(addr, "brain_write", replace).await;
    assert_eq!(
        (status, &replaced["committed"]),
        (200, &json!(true)),
        "{replaced}"
    );
    assert_eq!(replaced["commit"]["hash"], newest(tiles));
    assert_eq!(asked.lock().unwrap().last().unwrap()["replace"], true);

    // A page that is not there is changed by nothing but new.
    for precondition in [
        json!({"base": read_at}),
        json!({"replace": true}),
        json!({}),
    ] {
        let mut write = json!({"path": "knowledge/none.md", "text": "# None\n"});
        write
            .as_object_mut()
            .unwrap()
            .extend(precondition.as_object().unwrap().clone());
        let (status, body) = request(addr, "brain_write", write).await;
        assert_eq!(status, 404, "{body}");
        assert!(error(&body).contains("new: true"), "{body}");
    }
    // One precondition at a time.
    let both = json!({"path": tiles, "text": "# T\n", "new": true, "replace": true});
    assert_eq!(request(addr, "brain_write", both).await.0, 400);
    let both = json!({"path": tiles, "text": "# T\n", "base": read_at, "replace": true});
    assert_eq!(request(addr, "brain_write", both).await.0, 400);
    // A new page is still a page in the corpus.
    let outside = json!({"path": "../x.md", "text": "# X\n", "new": true});
    assert_eq!(request(addr, "brain_write", outside).await.0, 403);
    assert!(!corpus.0.join("knowledge/none.md").exists());
}

#[tokio::test]
async fn typed_save_accepts_a_page_at_the_size_limit_and_refuses_more() {
    let corpus = shelved("save-limit");
    let writes = citadel_writes(&corpus.0, Asked::default()).await;
    let addr = serve_brain(Some(&corpus.0), Some(&writes)).await;
    let text = "x".repeat(1 << 20);
    let input =
        json!({"path":"self/pace.md", "text":text, "summary":"At the limit", "replace":true});
    assert!(input.to_string().len() > 1 << 20);
    let (status, saved) = request(addr, "brain_write", input).await;
    assert_eq!(status, 200, "{saved}");
    assert_eq!(saved["commit"]["message"], "At the limit (local)");
    assert_eq!(
        std::fs::read_to_string(corpus.0.join("self/pace.md")).unwrap(),
        text
    );

    let too_large = "x".repeat((1 << 20) + 1);
    let (status, refusal) = request(
        addr,
        "brain_write",
        json!({"path":"self/pace.md", "text":too_large, "replace":true}),
    )
    .await;
    assert_eq!(status, 413, "{refusal}");
    assert_eq!(refusal["error"]["code"], "too_large");
    assert_eq!(
        std::fs::read_to_string(corpus.0.join("self/pace.md")).unwrap(),
        text
    );
}

#[tokio::test]
async fn a_write_citadel_refuses_says_why_and_leaves_the_page() {
    let corpus = shelved("refused");
    // A hook that refuses every commit, set locally so no global hook path wins.
    let script = "#!/bin/sh\necho 'refused by the hook' >&2\nexit 1\n";
    #[cfg(unix)]
    {
        std::fs::create_dir_all(corpus.0.join("hooks")).unwrap();
        ahjo_testkit::tmux::write_script(&corpus.0.join("hooks/pre-commit"), script);
    }
    #[cfg(not(unix))]
    corpus.write("hooks/pre-commit", script);
    git(&corpus.0, &["config", "core.hooksPath", "hooks"]);
    let writes = citadel_writes(&corpus.0, Asked::default()).await;
    let addr = serve_brain(Some(&corpus.0), Some(&writes)).await;
    let before = std::fs::read_to_string(corpus.0.join("self/pace.md")).unwrap();

    let save =
        json!({ "path": "self/pace.md", "content": "# Pace\n\nChanged.\n", "replace": true });
    let (status, body) = put(addr, "brain_write", save).await;
    assert_eq!(status, 502, "{body}");
    assert_eq!(
        body["error"]["code"], "brain_error",
        "a hook is no check to fix"
    );
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("refused by the hook"),
        "{body}"
    );
    let after = std::fs::read_to_string(corpus.0.join("self/pace.md")).unwrap();
    assert_eq!(after, before);
    let status = git(&corpus.0, &["status", "--porcelain", "--", "self/pace.md"]);
    assert_eq!(status, "", "the page is clean again");

    git(&corpus.0, &["config", "--unset", "core.hooksPath"]);
    let save =
        json!({ "path": "self/pace.md", "content": "# Pace\n\nChanged.\n", "replace": true });
    let (status, commit) = put(addr, "brain_write", save).await;
    assert_eq!((status, commit["author"].as_str()), (200, Some("Citadel")));
}

#[cfg(unix)]
#[tokio::test]
async fn a_disconnected_editor_does_not_cancel_a_commit_halfway() {
    let corpus = shelved("disconnected");
    std::fs::create_dir_all(corpus.0.join("hooks")).unwrap();
    ahjo_testkit::tmux::write_script(
        &corpus.0.join("hooks/pre-commit"),
        "#!/bin/sh\ntouch ready\nwhile [ ! -e release ]; do sleep 0.05; done\n",
    );
    git(&corpus.0, &["config", "core.hooksPath", "hooks"]);
    let writes = citadel_writes(&corpus.0, Asked::default()).await;
    let addr = serve_brain(Some(&corpus.0), Some(&writes)).await;
    let content = "# Pace\n\nSaved despite the disconnect.\n";
    let body =
        json!({"path":"self/pace.md", "content":content, "summary":"Keep pace", "replace":true});
    let first = tokio::spawn(put(addr, "brain_write", body.clone()));
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !corpus.0.join("ready").exists() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("commit hook did not start");
    first.abort();
    let _ = first.await;
    corpus.write("release", "go\n");
    // A second save waits for the first lock, then sees the committed text.
    let response = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        put(addr, "brain_write", body),
    )
    .await
    .expect("save did not finish");
    assert_eq!(response.0, 200);
    assert_eq!(
        std::fs::read_to_string(corpus.0.join("self/pace.md")).unwrap(),
        content
    );
    assert_eq!(
        git(
            &corpus.0,
            &["log", "-1", "--format=%s", "--", "self/pace.md"]
        )
        .trim(),
        "Keep pace (local)"
    );
    assert!(git(&corpus.0, &["status", "--porcelain", "--", "self/pace.md"]).is_empty());
}

#[tokio::test]
async fn a_corpus_git_will_not_read_says_why() {
    let corpus = Corpus::new("nogit");
    corpus.write("knowledge/a.md", "# A\n");
    let addr = serve_brain(Some(&corpus.0), None).await;
    let (status, page) = get(addr, "brain_read?path=knowledge/a.md").await;
    assert_eq!(status, 200);
    assert_eq!(page["history"], json!([]));
    assert!(
        page["history_error"].as_str().unwrap().contains("git"),
        "{page}"
    );
    let (status, body) = get(addr, "brain_list_changes").await;
    assert_eq!(status, 200);
    assert_eq!(body["changes"], json!([]));
    assert!(body["error"].is_string());
    let (status, _) = put(
        addr,
        "brain_write",
        json!({ "path": "knowledge/a.md", "content": "# B\n" }),
    )
    .await;
    assert_eq!(status, 503);
    assert_eq!(
        std::fs::read_to_string(corpus.0.join("knowledge/a.md")).unwrap(),
        "# A\n"
    );
}

/// A Citadel that does not let the node write says the node's setting is
/// the cause, as a refusal, not as the caller's missing sign-in.
#[tokio::test]
async fn a_citadel_that_will_not_let_the_node_write_names_the_setting() {
    let corpus = shelved("unlet");
    for refused in [401u16, 403] {
        let router = axum::Router::new().route(
            "/v1/library/write",
            post(move || async move {
                (
                    StatusCode::from_u16(refused).unwrap(),
                    Json(json!({ "error": "this caller may not write" })),
                )
            }),
        );
        let citadel = format!("http://{}", serve(router).await);
        let addr = serve_brain(Some(&corpus.0), Some(&citadel)).await;
        let save =
            json!({ "path": "self/pace.md", "content": "# Pace\n\nChanged.\n", "replace": true });
        let (status, body) = put(addr, "brain_write", save).await;
        assert_eq!(status, 403, "{refused}: {body}");
        let message = body["error"]["message"].as_str().unwrap();
        assert!(message.contains("this caller may not write"), "{message}");
        assert!(message.contains("[brain].citadel"), "{message}");
        assert!(message.contains(&citadel), "{message}");
    }
}
