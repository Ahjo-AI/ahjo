//! Ahjo Desk's own server for a test, with the desks its file names.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use ahjo_app_desk::app::DeskApp;
use ahjo_app_desk::desk::Place;
use ahjo_app_kit::Error;
use ahjo_app_kit::link::http;
use ahjo_desk_contract::{AskCreate, AskShow, Copied, Draft, DraftMedia, MEDIA_PATH, TypedCommand};
use ahjo_node_kit::product::{DESK, Instance};
use gpui::{Entity, VisualTestContext};

use crate::support::{FakeNode, open_at};

/// A desk server on a thread of its own, stopped when dropped. The `ahjo` it
/// tells sessions with is the test's own.
pub struct Server {
    pub url: String,
    dir: PathBuf,
    stop: Option<(
        tokio::sync::oneshot::Sender<()>,
        std::thread::JoinHandle<()>,
    )>,
}

impl Server {
    /// One whose file and data are in `dir`, at the address it had before.
    pub fn start(dir: &Path, desks: &str) -> Server {
        let at = std::fs::read_to_string(dir.join("at")).unwrap_or("127.0.0.1:0".into());
        let file = dir.join("home.toml");
        let text = format!("[server]\ndata = \"data\"\nlisten = \"{at}\"\n{desks}");
        std::fs::write(&file, text).unwrap();
        has_swarm(dir);
        let instance = Instance::load(DESK, &file).unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let (says, said) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Runtime::new().unwrap();
            runtime.block_on(async {
                let areas = [ahjo_desk_server::LISTING];
                let server = ahjo_node_kit::product::serve(&instance, &areas);
                let server = server.await.unwrap();
                says.send(server.address).unwrap();
                let _ = stopped.await;
                server.stop().await.unwrap();
            });
        });
        let at = said.recv().unwrap().to_string();
        std::fs::write(dir.join("at"), &at).unwrap();
        Server {
            url: format!("http://{at}"),
            dir: dir.to_owned(),
            stop: Some((stop, thread)),
        }
    }

    pub fn send(
        &self,
        method: &str,
        path: &str,
        kind: &str,
        body: &[u8],
    ) -> Result<Vec<u8>, Error> {
        let within = Duration::from_secs(30);
        let asked = http::send(&self.url, method, path, &[], Some((kind, body)), within);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (status, answer) = runtime.block_on(asked).unwrap();
        match status {
            200..300 => Ok(answer),
            _ => Err(Error::new("refused", String::from_utf8_lossy(&answer))),
        }
    }

    pub fn call<C: TypedCommand>(&self, request: &C) -> C::Output {
        let path = format!("/api/call/{}", C::NAME);
        let body = serde_json::to_vec(request).unwrap();
        let answer = self.send("POST", &path, "application/json", &body);
        serde_json::from_slice(&answer.unwrap()).unwrap()
    }

    pub fn post(&self, desk: &str, round_of: Option<&str>, ask: Draft) -> String {
        let bead = Some("lamps-1".into());
        let created = self.call(&AskCreate {
            desk: Some(desk.into()),
            round_of: round_of.map(str::to_owned),
            ask: Draft { bead, ..ask },
        });
        created.ask.id
    }

    /// A picture the desk has.
    pub fn picture(&self, name: &str) -> DraftMedia {
        let slate = include_bytes!("../fixtures/slate.png");
        let hash = ahjo_desk_server::hash(&mut &slate[..], &mut std::io::sink()).unwrap();
        let path = format!("{MEDIA_PATH}/{hash}");
        self.send("PUT", &path, "application/octet-stream", slate)
            .unwrap();
        DraftMedia {
            path: Some(format!("/work/{name}")),
            files: vec![Copied {
                name: name.into(),
                hash,
                size: slate.len() as u64,
            }],
            ..Default::default()
        }
    }

    pub fn ask(&self, desk: &str, id: &str) -> ahjo_desk_contract::Ask {
        let (desk, id) = (Some(desk.into()), id.into());
        self.call(&AskShow { desk, id })
    }
}

impl Server {
    /// What it had typed: the session and the line, each time it tried.
    pub fn told(&self) -> Vec<(String, String)> {
        let said = std::fs::read_to_string(self.dir.join("told")).unwrap_or_default();
        let lines = said.split_terminator('\u{1e}');
        let owned = |(to, text): (&str, &str)| (to.to_owned(), text.to_owned());
        lines
            .map(|line| owned(line.split_once('\u{1f}').expect("both")))
            .collect()
    }

    /// From now on no session takes its words, for this reason; or each does.
    pub fn refuses(&self, why: Option<&str>) {
        let at = self.dir.join("refuses");
        match why {
            Some(why) => std::fs::write(at, why).unwrap(),
            None => std::fs::remove_file(at).unwrap(),
        }
    }
}

/// Makes this process's home one in `dir` where a node has run, with an
/// `ahjo` that keeps what it is to type.
fn has_swarm(dir: &Path) {
    let (home, bin) = (dir.join("user"), dir.join("bin"));
    ahjo_testkit::home(&home);
    std::fs::create_dir_all(home.join(".config/ahjo")).unwrap();
    std::fs::write(home.join(".config/ahjo/node"), "test").unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    let script = format!(
        "#!/bin/sh\ncd '{}'\nprintf '%s\\037%s\\036' \"$3\" \"$4\" >> told\n\
         [ -e refuses ] || exit 0\n\
         printf '{{\"error\":{{\"code\":\"session_failed\",\"message\":\"%s\"}}}}' \"$(cat refuses)\"\nexit 1\n",
        dir.display()
    );
    let ahjo = bin.join("ahjo");
    if !ahjo.exists() {
        std::fs::write(&ahjo, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&ahjo, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = std::env::var_os("PATH").unwrap_or_default();
        let paths = std::iter::once(bin).chain(std::env::split_paths(&path));
        // SAFETY: the test has started nothing yet that reads it.
        unsafe { std::env::set_var("PATH", std::env::join_paths(paths).unwrap()) };
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let (stop, thread) = self.stop.take().unwrap();
        let _ = stop.send(());
        thread.join().unwrap();
    }
}

pub fn titled(title: &str) -> Draft {
    Draft {
        title: Some(title.into()),
        ..Default::default()
    }
}

pub fn open<'a>(
    server: &Server,
    node: Option<&FakeNode>,
    dir: &Path,
    cx: &'a mut gpui::TestAppContext,
) -> (Entity<DeskApp>, &'a mut VisualTestContext) {
    open_at(vec![Place::parse(&server.url)], node, dir, true, cx)
}

/// Opens the ask `id`, wherever it is.
pub fn show(app: &Entity<DeskApp>, cx: &mut VisualTestContext, id: &str) {
    app.update(cx, |a, cx| {
        let key = a.queue().into_iter().find(|key| key.1 == id);
        a.open(Some(key.unwrap_or_else(|| panic!("{id} waits"))), cx);
    });
    cx.run_until_parked();
}
