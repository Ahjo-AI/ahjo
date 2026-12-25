//! View control, the node's side (docs/protocol.md, View): each connected
//! app reports the page it shows (0xb0); `view_open` and `view_send` send it
//! a view command (0xb8) and answer with the app's answer (0xb1), and so do
//! `setting_list` and `setting_edit` for the app's own settings.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ahjo_core::view::{self, DONE, SHOWN};
use ahjo_core::{
    Error, NodeId,
    commands::{
        AppSettings, AppView, SettingEdit, SettingEdited, SettingList, SettingShown,
        SettingsListed, View, ViewOpen, ViewSend, ViewShow, ViewsShown,
    },
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::{BoxFuture, Channel, Client, Command, Effect};

/// How long `view_open` waits for the app.
const WAIT: Duration = Duration::from_secs(5);

/// Pages Ahjo Swarm no longer has, and where what they showed is now. The
/// node answers these itself, app or none, so an agent is told where to go
/// rather than that the app has no such page.
const MOVED: &[(&str, &str)] = &[(
    "brain",
    "Ahjo Swarm has no brain page: the brain lives in the Ahjo Brain app. \
     From here, ahjo brain search and ahjo brain read reach it.",
)];

/// The connected apps, by their client.
#[derive(Default)]
pub(crate) struct Views {
    apps: Mutex<BTreeMap<u64, App>>,
    next: AtomicU32,
}

/// An app that has said what it shows.
struct App {
    shown: View,
    down: mpsc::UnboundedSender<Vec<u8>>,
    /// Who waits for the answer to each view command sent to it.
    waiting: HashMap<u32, mpsc::UnboundedSender<Result<Value, Error>>>,
}

impl Views {
    /// One client's side of view control: an app becomes one when it first
    /// says what it shows, and is one until it goes.
    pub(crate) fn channel(self: &Arc<Self>, client: Client) -> Box<dyn Channel> {
        let (down, pushed) = mpsc::unbounded_channel();
        Box::new(Link {
            client: client.id,
            views: self.clone(),
            down,
            pushed,
        })
    }

    fn show(&self) -> ViewsShown {
        let apps = self.apps.lock().expect("views");
        ViewsShown {
            apps: apps
                .iter()
                .map(|(&app, view)| AppView {
                    app,
                    view: view.shown.clone(),
                })
                .collect(),
        }
    }

    /// Sends `command` to every app and answers what the first to answer
    /// shows.
    async fn open(&self, command: Value) -> Result<View, Error> {
        let mut answer = self.ask(command, None).await?;
        read(answer["view"].take(), "what it shows")
    }

    /// Every app's settings, or those of `only`.
    async fn settings(&self, only: Option<u64>) -> Result<SettingsListed, Error> {
        let asked = match only {
            Some(app) => vec![app],
            None => self.connected(),
        };
        if asked.is_empty() {
            return Err(no_app());
        }
        let apps = asked.into_iter().map(async |app| {
            let answer = self.ask(json!({ "do": "settings" }), Some(app)).await;
            let settings: Result<Vec<SettingShown>, Error> =
                answer.and_then(|mut answer| read(answer["settings"].take(), "its settings"));
            match settings {
                Ok(settings) => Ok(AppSettings {
                    app,
                    settings,
                    error: None,
                }),
                Err(error) if only.is_some() => Err(error),
                Err(error) => Ok(AppSettings {
                    app,
                    settings: Vec::new(),
                    error: Some(error.message),
                }),
            }
        });
        let apps = futures_util::future::try_join_all(apps).await?;
        Ok(SettingsListed { apps })
    }

    /// Changes a setting in the app `edit` names, else in the only one.
    async fn set(&self, edit: SettingEdit) -> Result<SettingEdited, Error> {
        let app = match (edit.app, self.connected().as_slice()) {
            (Some(app), _) => app,
            (None, []) => return Err(no_app()),
            (None, [app]) => *app,
            (None, several) => {
                let several: Vec<String> = several.iter().map(u64::to_string).collect();
                return Err(Error::new(
                    "several_apps",
                    format!(
                        "Several Ahjo Swarm apps are connected; give app, one of {} \
                         (view show says which page each is on).",
                        several.join(", ")
                    ),
                ));
            }
        };
        let command = json!({ "do": "set", "setting": edit.setting, "value": edit.value });
        let mut answer = self.ask(command, Some(app)).await?;
        let setting = read(answer["setting"].take(), "the setting it changed")?;
        Ok(SettingEdited { app, setting })
    }

    /// The apps' numbers.
    fn connected(&self) -> Vec<u64> {
        self.apps.lock().expect("views").keys().copied().collect()
    }

    /// Sends `command` to every app, or to `only`, and answers the first
    /// answer.
    async fn ask(&self, command: Value, only: Option<u64>) -> Result<Value, Error> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (answer, mut answered) = mpsc::unbounded_channel();
        let frame = view::command(id, &command);
        let sent = {
            let mut apps = self.apps.lock().expect("views");
            let mut sent = 0;
            let asked = apps
                .iter_mut()
                .filter(|(id, _)| only.is_none_or(|only| only == **id));
            for (_, app) in asked {
                if app.down.send(frame.clone()).is_ok() {
                    app.waiting.insert(id, answer.clone());
                    sent += 1;
                }
            }
            sent
        };
        drop(answer);
        if sent == 0 {
            return Err(match only {
                Some(app) if !self.connected().is_empty() => Error::new(
                    "no_app",
                    format!("No app {app} is connected; view show lists those that are."),
                ),
                _ => no_app(),
            });
        }
        let got = tokio::time::timeout(WAIT, answered.recv()).await;
        for app in self.apps.lock().expect("views").values_mut() {
            app.waiting.remove(&id);
        }
        match got {
            Ok(Some(answer)) => answer,
            Ok(None) => Err(Error::new("no_app", "The app went before it answered.")),
            Err(_) => Err(Error::new(
                "timeout",
                format!("The app did not answer within {} s.", WAIT.as_secs()),
            )),
        }
    }
}

/// One client's view-control frames.
struct Link {
    client: u64,
    views: Arc<Views>,
    down: mpsc::UnboundedSender<Vec<u8>>,
    pushed: mpsc::UnboundedReceiver<Vec<u8>>,
}

impl Channel for Link {
    fn receive(&mut self, frame: Vec<u8>) -> BoxFuture<'_, ()> {
        let mut apps = self.views.apps.lock().expect("views");
        match frame.split_first() {
            Some((&SHOWN, json)) => match serde_json::from_slice(json) {
                Ok(shown) => {
                    if let Some(app) = apps.get_mut(&self.client) {
                        app.shown = shown;
                    } else {
                        apps.insert(
                            self.client,
                            App {
                                shown,
                                down: self.down.clone(),
                                waiting: HashMap::new(),
                            },
                        );
                    }
                }
                Err(e) => eprintln!("ahjo: an app's view is not JSON: {e}"),
            },
            Some((&DONE, body)) if body.len() >= 4 => {
                let (id, answer) = view::read_id(body).expect("four bytes");
                if let Some(waiting) = apps
                    .get_mut(&self.client)
                    .and_then(|app| app.waiting.remove(&id))
                {
                    let _ = waiting.send(read_answer(answer));
                }
            }
            _ => eprintln!("ahjo: a view-control frame the node does not take"),
        }
        Box::pin(async {})
    }

    fn next(&mut self) -> BoxFuture<'_, Option<Vec<u8>>> {
        Box::pin(self.pushed.recv())
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        if let Ok(mut apps) = self.views.apps.lock() {
            apps.remove(&self.client);
        }
    }
}

fn no_app() -> Error {
    Error::new("no_app", "No Ahjo Swarm app is connected to this node.")
}

/// An app's answer: what it answered, or why it refused.
fn read_answer(body: &[u8]) -> Result<Value, Error> {
    let answer: Value = serde_json::from_slice(body).map_err(|error| {
        Error::new(
            "view_refused",
            format!("The app's answer did not read: {error}"),
        )
    })?;
    if answer["ok"] == true {
        return Ok(answer);
    }
    let why = answer["error"].as_str().unwrap_or("The app refused it.");
    Err(Error::new("view_refused", why))
}

/// The part of an app's answer that says `what`.
fn read<T: DeserializeOwned>(part: Value, what: &str) -> Result<T, Error> {
    serde_json::from_value(part)
        .map_err(|_| Error::new("view_refused", format!("The app did not say {what}.")))
}

/// `view_show`, `view_open` and `view_send`, a thing opened being on
/// `node`, and `setting_list` and `setting_edit`.
pub(crate) fn commands(views: &Arc<Views>, node: NodeId) -> Vec<Command> {
    let shown = views.clone();
    let opening = views.clone();
    let sending = views.clone();
    let listing = views.clone();
    let setting = views.clone();
    vec![
        Command::for_request(Effect::Reads, move |_: ViewShow| {
            let answer = shown.show();
            async move { Ok(answer) }
        }),
        Command::for_request(Effect::Sets, move |args: ViewOpen| {
            let views = opening.clone();
            let command = open_command(args, &node);
            async move { views.open(command?).await }
        }),
        Command::for_request(Effect::Writes, move |args: ViewSend| {
            let views = sending.clone();
            async move {
                if args.text.trim().is_empty() {
                    return Err(Error::new(
                        "invalid_argument",
                        "view send needs the text to send",
                    ));
                }
                let mut command = json!({ "do": "send", "reference": args.text });
                // The app opens its panel for the user alone.
                if crate::from::by_user() {
                    command["by_user"] = json!(true);
                }
                views.open(command).await
            }
        }),
        Command::for_request(Effect::Reads, move |args: SettingList| {
            let views = listing.clone();
            async move { views.settings(args.app).await }
        }),
        Command::for_request(Effect::Sets, move |args: SettingEdit| {
            let views = setting.clone();
            async move { views.set(args).await }
        }),
    ]
}

/// What the app needs to open a page and reveal one thing.
fn open_command(args: ViewOpen, node: &NodeId) -> Result<Value, Error> {
    if let Some((_, moved)) = MOVED.iter().find(|(gone, _)| *gone == args.page) {
        return Err(Error::new("no_page", *moved));
    }
    let things = [
        ("path", args.path),
        ("item", args.item),
        ("run", args.run),
        ("relay", args.relay),
        ("session", args.session),
        ("setting", args.setting),
        ("service", args.service),
        ("agent", args.agent),
        ("plugin", args.plugin),
    ];
    let mut command = json!({ "do": "open", "page": args.page });
    let mut shown = Vec::new();
    for (what, id) in things {
        if let Some(id) = id {
            shown.push(what);
            command[what] = json!(id);
        }
    }
    if shown.len() > 1 {
        return Err(Error::new(
            "invalid_argument",
            format!(
                "view open shows one thing at a time, not {}",
                shown.join(" and ")
            ),
        ));
    }
    if let Some(step) = args.step {
        command["step"] = json!(step);
    }
    if !shown.is_empty() {
        command["node"] = json!(node);
    }
    // Only what the user opens may change what they see and its size.
    if crate::from::by_user() {
        command["by_user"] = json!(true);
    }
    Ok(command)
}
