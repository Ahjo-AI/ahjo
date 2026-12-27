//! View control (docs/protocol.md, View): each node is told which
//! page the window shows, when its link opens and after each change, and
//! an agent's `open` command arrives from its own node and is answered there. The command
//! names a page by its id and at most one thing to show on it, which goes
//! to the page as an ask to reveal it. A `send` command (another app's
//! Send, through the node) goes as an ask to send to the page that sends to
//! sessions, which comes forward with the window. `settings` and `set` read
//! and change the app's settings where it stands, as the Settings page does.

use crate::kept;
use crate::shell::Shell;
use ahjo_app_kit::Ask;
use ahjo_app_kit::frame::Status;
use ahjo_app_kit::link::client::LinkState;
use ahjo_app_kit::link::socket::LinkId;
use ahjo_app_kit::offers::{self, Offer};
use ahjo_app_kit::page::{BY_AGENT, Meta};
use ahjo_app_kit::widgets;
use ahjo_core::view as frames;
use ahjo_core::{
    NodeId,
    commands::{SettingShown, View},
};
use gpui::{Context, Task, Window};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// A node hears of changes at most this often.
const EVERY: Duration = Duration::from_millis(250);

/// An `open` command: the page, and what to reveal on it.
#[derive(Debug, PartialEq, Eq)]
pub struct Open {
    pub by_user: bool,
    pub page: String,
    pub reveal: Option<Ask>,
}

/// Reads a view command. `open` takes `page`, then at most one thing to
/// show (`path`, `item`, `run`, …) on `node`, at `step` of it.
pub fn command(json: &[u8]) -> Result<Open, String> {
    let mut v: Map<String, Value> =
        serde_json::from_slice(json).map_err(|e| format!("not a view command: {e}"))?;
    let text = |v: &mut Map<String, Value>, k: &str| match v.remove(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(format!("{k} is not text")),
    };
    let what = text(&mut v, "do")?.unwrap_or_default();
    if what != "open" {
        return Err(format!("this app does not do \"{what}\""));
    }
    let by_user = v.remove("by_user") == Some(Value::Bool(true));
    let page = text(&mut v, "page")?.ok_or("open names a page")?;
    let node = text(&mut v, "node")?;
    let part = text(&mut v, "step")?;
    let mut things = v.into_iter();
    let reveal = match (things.next(), things.next()) {
        (None, _) => None,
        (Some((what, Value::String(id))), None) => Some(Ask::Reveal {
            what,
            id,
            node: node.map(NodeId),
            part,
            beside: false,
        }),
        (Some((what, _)), None) => return Err(format!("{what} is not text")),
        (Some(_), Some(_)) => return Err("open shows one thing at a time".into()),
    };
    Ok(Open {
        by_user,
        page,
        reveal,
    })
}

/// A `send` command: the text, and whether the user pressed Send in another
/// app. One that does not say so is an agent's.
#[derive(Debug, PartialEq, Eq)]
pub struct Send {
    pub reference: String,
    pub by_user: bool,
}

/// A `send` command, or `None` for any other.
pub fn send(json: &[u8]) -> Result<Option<Send>, String> {
    let v: Value = serde_json::from_slice(json).map_err(|e| format!("not a view command: {e}"))?;
    if v["do"] != "send" {
        return Ok(None);
    }
    match v["reference"].as_str() {
        Some(r) if !r.trim().is_empty() => Ok(Some(Send {
            reference: r.to_string(),
            by_user: v["by_user"] == true,
        })),
        _ => Err("send names what to send".into()),
    }
}

/// A command about the app's settings.
#[derive(Debug, PartialEq, Eq)]
pub enum Settings {
    List,
    Set { setting: String, value: String },
}

/// A `settings` or `set` command, or `None` for any other.
pub fn setting(json: &[u8]) -> Result<Option<Settings>, String> {
    let v: Value = serde_json::from_slice(json).map_err(|e| format!("not a view command: {e}"))?;
    match v["do"].as_str() {
        Some("settings") => Ok(Some(Settings::List)),
        Some("set") => match (v["setting"].as_str(), v["value"].as_str()) {
            (Some(setting), Some(value)) => Ok(Some(Settings::Set {
                setting: setting.into(),
                value: value.into(),
            })),
            _ => Err("set names a setting and its value".into()),
        },
        _ => Ok(None),
    }
}

#[derive(Default)]
pub struct ViewControl {
    /// What each node was last told, by its link.
    told: HashMap<LinkId, View>,
    at: Option<Instant>,
    /// A change waiting out the time since the last report.
    waiting: Option<Task<()>>,
}

impl Shell {
    fn view_snapshot(&self) -> View {
        View {
            page: self.shown_page().map(str::to_string),
        }
    }

    /// Each draw: every node hears the view if it changed since it last did
    /// on its link, at most every 250 ms. Nothing waits while nothing changed.
    pub(crate) fn view_changed(&mut self, cx: &mut Context<Self>) {
        let open: Vec<LinkId> = (self.hub.read(cx).fleet.clients().iter())
            .filter(|c| c.state == LinkState::Open)
            .map(|c| c.link_id())
            .collect();
        // A node that went has forgotten this app: when the link opens
        // again, on the same link or not, it is told afresh.
        self.view.told.retain(|link, _| open.contains(link));
        let view = self.view_snapshot();
        let is_told = |link: &LinkId| self.view.told.get(link) == Some(&view);
        if open.iter().all(is_told) {
            return;
        }
        let new_link = open.iter().any(|l| !self.view.told.contains_key(l));
        let wait = match self.view.at {
            Some(t) if !new_link => EVERY.saturating_sub(t.elapsed()),
            _ => Duration::ZERO,
        };
        if wait.is_zero() {
            self.view.waiting = None;
            self.view_tell(cx);
            return;
        }
        if self.view.waiting.is_some() {
            return;
        }
        self.view.waiting = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |s, cx| {
                s.view.waiting = None;
                s.view_changed(cx);
            });
        }));
    }

    fn view_tell(&mut self, cx: &mut Context<Self>) {
        let view = self.view_snapshot();
        for c in self.hub.read(cx).fleet.clients() {
            if self.view.told.get(&c.link_id()) != Some(&view) && c.send(frames::shown(&view)) {
                self.view.told.insert(c.link_id(), view.clone());
                self.view.at = Some(Instant::now());
            }
        }
    }

    /// A view command from `node`: applied and answered on that node's
    /// link. What it names is on that node unless it says another.
    pub(crate) fn view_do(
        &mut self,
        node: &str,
        body: &[u8],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((id, json)) = frames::read_id(body) else {
            log::warn!("a view command frame too short to answer was ignored");
            return;
        };
        let done = match setting(json) {
            Ok(Some(Settings::List)) => Ok(json!({ "ok": true, "settings": self.settings(cx) })),
            Ok(Some(Settings::Set { setting, value })) => self
                .setting_edit(&setting, &value, window, cx)
                .map(|setting| json!({ "ok": true, "setting": setting })),
            Ok(None) => match send(json) {
                Ok(Some(send)) => self.view_send(send, window, cx),
                Ok(None) => command(json).and_then(|mut open| {
                    if let Some(Ask::Reveal { node: on, .. }) = &mut open.reveal {
                        on.get_or_insert_with(|| NodeId(node.to_string()));
                    }
                    self.view_open(open, window, cx)
                }),
                Err(e) => Err(e),
            }
            .map(|view| json!({ "ok": true, "view": view })),
            Err(e) => Err(e),
        };
        let answer = match done {
            Ok(answer) => answer,
            Err(error) => json!({ "ok": false, "error": error }),
        };
        self.hub
            .read(cx)
            .fleet
            .send(node, frames::done(id, &answer));
    }

    fn metas(&self) -> Vec<Meta> {
        self.pages.iter().map(|page| page.meta).collect()
    }

    /// Every setting of the app, with its value now.
    fn settings(&self, cx: &Context<Self>) -> Vec<SettingShown> {
        let hub = self.hub.read(cx);
        kept::declared(&self.metas())
            .map(|(owner, setting)| kept::shown(hub, owner, setting))
            .collect()
    }

    /// Keeps `text` for the setting `named`, and answers it as it is then.
    /// Nothing comes forward: the user sees the change where they are.
    fn setting_edit(
        &mut self,
        named: &str,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<SettingShown, String> {
        let (owner, setting, value) = kept::asked(&self.metas(), named, text)?;
        self.hub
            .update(cx, |hub, cx| kept::keep(hub, owner, setting.key, value, cx));
        // The Settings page's fields show what is kept now.
        if let Some(i) = self.index_of(crate::settings_page::ID) {
            self.pages[i].settings_changed(window, cx);
        }
        Ok(kept::shown(self.hub.read(cx), owner, setting))
    }

    /// Another app's Send: the page that sends to sessions comes forward,
    /// with the window, holding its text. An agent's opens no panel.
    fn view_send(
        &mut self,
        send: Send,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<View, String> {
        let ask = Ask::Send {
            reference: send.reference,
            target: None,
        };
        let i = self
            .pages
            .iter()
            .position(|p| p.meta.tab && p.meta.answers.iter().any(|a| ask.answered_by(a)))
            .ok_or("this app has no page that sends to a session")?;
        // Send stands beside any page, so an agent's need not take the
        // user from what they type.
        if send.by_user || !widgets::is_typing(window) {
            self.show_page(i, send.by_user, window, cx);
        }
        let from = if send.by_user { "" } else { BY_AGENT };
        self.pages[i].answer(ask, from, window, cx);
        // Another program may have the keyboard: only the user's press
        // brings this window to the front.
        if send.by_user {
            window.activate_window();
        }
        Ok(self.view_snapshot())
    }

    /// Shows the page `open` names and reveals its thing there. A page
    /// without a tab is never shown: it takes only a thing it reveals
    /// beside, in the panel, over the page that shows (ADR 0007). While the
    /// user types, another page is only offered.
    fn view_open(
        &mut self,
        open: Open,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<View, String> {
        let i = self
            .pages
            .iter()
            .position(|p| p.meta.id == open.page && (p.meta.tab || open.reveal.is_some()))
            .ok_or_else(|| {
                let pages: Vec<&str> = self
                    .pages
                    .iter()
                    .filter(|p| p.meta.tab)
                    .map(|p| p.meta.id)
                    .collect();
                format!(
                    "this app has no page {}; its pages are {}",
                    open.page,
                    pages.join(", ")
                )
            })?;
        let tab = self.pages[i].meta.tab;
        let mut reveal = open.reveal;
        if !tab && let Some(Ask::Reveal { beside, .. }) = &mut reveal {
            *beside = true;
        }
        if let Some(ask) = &reveal {
            let meta = &self.pages[i].meta;
            if !meta.answers.iter().any(|a| ask.answered_by(a)) {
                return Err(format!("{} cannot {}", meta.id, ask.describe()));
            }
        }
        let by_user = open.by_user;
        if tab && !by_user && self.shown != Some(i) && widgets::is_typing(window) {
            self.offer_page(i, reveal, cx);
            return Ok(self.view_snapshot());
        }
        if tab {
            self.show_page(i, by_user, window, cx);
        }
        if let Some(ask) = reveal {
            // What the page cannot show now it offers again itself.
            let page = self.pages[i].meta.id;
            let reveal = Some(ask.clone());
            self.hub
                .update(cx, |h, cx| h.forget_offer(&Offer { page, reveal }, cx));
            let from = if by_user { "" } else { BY_AGENT };
            self.pages[i].answer(ask, from, window, cx);
        }
        Ok(self.view_snapshot())
    }

    /// The user types on another page, which would lose the keyboard: page
    /// `i` with `reveal` waits on its name until they go to it, and the
    /// status line says so for a moment.
    fn offer_page(&mut self, i: usize, reveal: Option<Ask>, cx: &mut Context<Self>) {
        let meta = self.pages[i].meta;
        let said = offers::words(meta.title, reveal.as_ref());
        let offer = Offer {
            page: meta.id,
            reveal,
        };
        let me = cx.weak_entity();
        let waits = offer.clone();
        let status = Status::new(said).action("Open", move |window, cx| {
            let offer = waits.clone();
            let _ = me.update(cx, |s, cx| {
                s.hub.update(cx, |h, cx| h.forget_offer(&offer, cx));
                s.show(i, window, cx);
                if let Some(ask) = offer.reveal {
                    s.pages[i].take_offer(ask, window, cx);
                }
            });
        });
        self.hub.update(cx, |h, cx| {
            h.offer(offer, cx);
            h.report(status, cx);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_names_a_page_and_one_thing_to_reveal_on_it() {
        assert_eq!(
            command(br#"{"do":"open","page":"p"}"#),
            Ok(Open {
                by_user: false,
                page: "p".into(),
                reveal: None
            })
        );
        assert_eq!(
            command(br#"{"do":"open","page":"p","run":"r1","step":"build","node":"n"}"#),
            Ok(Open {
                by_user: false,
                page: "p".into(),
                reveal: Some(Ask::Reveal {
                    what: "run".into(),
                    id: "r1".into(),
                    node: Some("n".into()),
                    part: Some("build".into()),
                    beside: false,
                })
            })
        );
        assert!(command(br#"{"do":"open","page":"p","path":"/a","item":"x"}"#).is_err());
        assert!(command(br#"{"do":"open"}"#).is_err());
        let by_user = command(br#"{"do":"open","page":"p","by_user":true}"#);
        assert!(by_user.is_ok_and(|o| o.by_user && o.reveal.is_none()));
        assert_eq!(
            command(br#"{"do":"close","tab":1}"#),
            Err("this app does not do \"close\"".into())
        );
    }

    #[test]
    fn send_names_what_to_send() {
        assert_eq!(
            send(br#"{"do":"send","reference":"brain page a.md"}"#),
            Ok(Some(Send {
                reference: "brain page a.md".into(),
                by_user: false
            }))
        );
        let by_user = send(br#"{"do":"send","reference":"a","by_user":true}"#);
        assert!(by_user.is_ok_and(|s| s.is_some_and(|s| s.by_user)));
        assert_eq!(send(br#"{"do":"open","page":"p"}"#), Ok(None));
        assert!(send(br#"{"do":"send","reference":" "}"#).is_err());
    }
}
