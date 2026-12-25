//! A brain of a test's own, served by Ahjo Brain's server, or read through
//! Ahjo Swarm's node with a stand-in for Context Citadel beside it.

use super::Brain;
use ahjo_node_kit::product::{BRAIN, Instance};
use ahjo_testkit::app::{Served, Started, serve};
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

pub const INBOX: &str = "notes/_inbox";
/// Texts that Context Citadel's stand-in refuses with these words.
pub const HELD: &str = "an uncommitted change by another writer";
pub const BROKEN: &str = "the commit hook failed";

/// The pages of a brain, in Git, in a folder that goes when it drops.
pub struct Made {
    pub dir: PathBuf,
}

impl Made {
    pub fn of(pages: &[(&str, &str)]) -> Made {
        let made = Made::begun(pages);
        made.commit("First pages");
        made
    }

    /// Its pages, committed on `day`, such as 2031-02-03.
    pub fn of_day(day: &str, pages: &[(&str, &str)]) -> Made {
        let made = Made::begun(pages);
        made.commit_on(day, "First pages");
        made
    }

    fn begun(pages: &[(&str, &str)]) -> Made {
        let made = Made {
            dir: ahjo_testkit::fresh_dir("ahjo-app-brain"),
        };
        std::fs::create_dir_all(made.pages()).unwrap();
        made.git(&["init", "-q", "-b", "main"]);
        made.git(&["config", "user.name", "Robin"]);
        made.git(&["config", "user.email", "robin@example.org"]);
        made.write("brain.toml", &format!("inbox = \"{INBOX}\"\n"));
        for (path, text) in pages {
            made.write(path, text);
        }
        made
    }

    /// Commits all there is as if on `day`, at noon in UTC.
    fn commit_on(&self, day: &str, message: &str) {
        self.git(&["add", "-A"]);
        let time = format!("{day}T12:00:00Z");
        let ran = ahjo_testkit::git()
            .arg("-C")
            .arg(self.pages())
            .args(["commit", "-qm", message, "--date", &time])
            .env("GIT_COMMITTER_DATE", &time)
            .output()
            .unwrap();
        assert!(ran.status.success(), "{ran:?}");
    }

    /// Someone else writes the page at `path` on `day`, saying `message`.
    pub fn put_on(&self, day: &str, path: &str, text: &str, message: &str) {
        self.write(path, text);
        self.commit_on(day, message);
    }

    /// Someone else takes the page at `path` out on `day`.
    pub fn take_on(&self, day: &str, path: &str) {
        std::fs::remove_file(self.pages().join(path)).unwrap();
        self.commit_on(day, &format!("Remove {path}"));
    }

    pub fn pages(&self) -> PathBuf {
        self.dir.join("pages")
    }

    pub fn cache(&self) -> PathBuf {
        self.dir.join("cache")
    }

    pub fn git(&self, args: &[&str]) {
        git(&self.pages(), args);
    }

    fn write(&self, path: &str, text: &str) {
        let file = self.pages().join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    fn commit(&self, message: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", message]);
    }

    /// Someone else writes the page at `path` and commits it.
    pub fn put(&self, path: &str, text: &str) {
        self.write(path, text);
        self.commit(&format!("Write {path}"));
    }

    /// Someone else takes the page at `path` out.
    pub fn take(&self, path: &str) {
        std::fs::remove_file(self.pages().join(path)).unwrap();
        self.commit(&format!("Remove {path}"));
    }

    /// Its text as the last commit has it.
    pub fn committed(&self, path: &str) -> String {
        git(&self.pages(), &["show", &format!("HEAD:{path}")])
    }

    /// How many commits the page at `path` came by.
    pub fn commits(&self, path: &str) -> usize {
        let log = ["log", "--format=%H", "--", path];
        git(&self.pages(), &log).lines().count()
    }

    /// Serves it as Ahjo Brain does, at the address it had before.
    pub fn serve(&self) -> Server {
        // On a loopback address of this process: while it is not served, no
        // other test is given its port.
        let [_, a, b, c] = std::process::id().to_be_bytes();
        let new = format!("127.{}.{b}.{c}:0", 1 + a % 127);
        let at = std::fs::read_to_string(self.dir.join("at")).unwrap_or(new);
        let file = self.dir.join("main.toml");
        let text = format!(
            "[server]\ndata = \"data\"\nlisten = \"{at}\"\n[brain]\npages = {:?}\n",
            self.pages()
        );
        std::fs::write(&file, text).unwrap();
        let instance = Instance::load(BRAIN, &file).unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let (says, said) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Runtime::new().unwrap();
            runtime.block_on(async {
                let areas = [ahjo_brain_server::LISTING];
                let server = ahjo_node_kit::product::serve(&instance, &areas);
                let server = server.await.unwrap();
                says.send(server.address).unwrap();
                let _ = stopped.await;
                server.stop().await.unwrap();
            });
        });
        let at = said.recv().unwrap().to_string();
        std::fs::write(self.dir.join("at"), &at).unwrap();
        Server {
            url: format!("http://{at}"),
            stop: Some((stop, thread)),
        }
    }

    /// Serves it as Ahjo Swarm's node does.
    pub fn serve_as_before(&self) -> Served<()> {
        let pages = self.pages();
        serve(move || async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let at = listener.local_addr().unwrap();
            let config = format!("[brain]\ncorpus = {pages:?}\ncitadel = \"http://{at}\"\n");
            tokio::spawn(async move { axum::serve(listener, citadel(pages)).await.unwrap() });
            let node = ahjo_testkit::node::Node::start(&[ahjo_brain::LISTING], &config);
            Started::new(node.await.unwrap(), ())
        })
    }

    /// The brain as the app has it, looked for at `places` alone, so that a
    /// test never asks the servers of the machine it runs on.
    pub fn at(&self, places: &[&str]) -> Brain {
        let places = places.iter().map(|it| it.to_string()).collect();
        Brain::at(places, None, Some(&self.cache()))
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn git(pages: &Path, args: &[&str]) -> String {
    let ran = ahjo_testkit::git().arg("-C").arg(pages).args(args).output();
    let ran = ran.unwrap();
    assert!(ran.status.success(), "{ran:?}");
    String::from_utf8(ran.stdout).unwrap()
}

/// Context Citadel, as far as the node uses it: the pages that have the
/// words, and a page written and committed, over nothing or over its newest
/// commit, as the writer asks.
fn citadel(pages: PathBuf) -> Router {
    let search = {
        let pages = pages.clone();
        move |Json(asked): Json<Value>| async move {
            let words = asked["query"].as_str().unwrap().to_owned();
            let all = git(&pages, &["ls-files", "*.md"]);
            let found = all.lines().filter_map(|path| {
                let text = std::fs::read_to_string(pages.join(path)).ok()?;
                let at = text.contains(&words).then(|| format!("»{words}«"))?;
                Some(json!({"path": path, "title": path, "snippet": at}))
            });
            Json(json!({"results": found.collect::<Vec<_>>()}))
        }
    };
    let write = move |Json(asked): Json<Value>| async move {
        let (path, text) = (
            asked["path"].as_str().unwrap(),
            asked["content"].as_str().unwrap(),
        );
        let file = pages.join(path);
        let is_as_asked = match asked["base"].as_str() {
            Some(base) => git(&pages, &["log", "-1", "--format=%H", "--", path]).trim() == base,
            None => asked["new"] == json!(true) && !file.exists(),
        };
        let refused = |status, why: String| (status, Json(json!({"error": why})));
        if !is_as_asked {
            return refused(StatusCode::CONFLICT, format!("{path} is not what it was"));
        }
        // What it says of a page that somebody works on, and of a failure.
        if text.contains(HELD) {
            return refused(StatusCode::CONFLICT, HELD.into());
        }
        if text.contains(BROKEN) {
            return refused(StatusCode::INTERNAL_SERVER_ERROR, BROKEN.into());
        }
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
        git(&pages, &["add", path]);
        git(
            &pages,
            &["commit", "-qm", asked["message"].as_str().unwrap()],
        );
        (
            StatusCode::OK,
            Json(json!({"path": path, "committed": true})),
        )
    };
    Router::new()
        .route("/v1/library/search", post(search))
        .route("/v1/library/write", post(write))
}

/// Ahjo Brain's server on a thread of its own, stopped when dropped.
pub struct Server {
    pub url: String,
    stop: Option<(
        tokio::sync::oneshot::Sender<()>,
        std::thread::JoinHandle<()>,
    )>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let Some((stop, thread)) = self.stop.take() else {
            return;
        };
        let _ = stop.send(());
        let ended = thread.join();
        // A test already failing keeps its own message.
        if !std::thread::panicking() {
            ended.expect("the server stopped cleanly");
        }
    }
}
