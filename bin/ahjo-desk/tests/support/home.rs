//! Ahjo Desk's own server for a test, with the desks its file names.

#![allow(dead_code)]

use std::path::Path;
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

/// A desk server on a thread of its own, stopped when dropped.
pub struct Server {
    pub url: String,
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
