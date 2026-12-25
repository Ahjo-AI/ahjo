//! What a session's menu and the rail's pick do beyond rename (#184): copy
//! a session, kill one session or the picked rows with one receipt, and
//! turn tmux's mouse mode on or off on a device. CHROTE's `SessionItem`,
//! `SessionPanel` and `tmux_mouse.go` are the spec.

use super::launcher::notify_offered;
use super::page::{Act, Lands, Terminals};
use crate::store::selection::{Receipt, Sent};
use crate::store::session_copy;
use crate::store::sessions::{HeldBy, Key};
use ahjo_app_kit::ask::LaunchIssue;
use ahjo_app_kit::menu::MenuRow;
use ahjo_terminals_contract::session_name;
use gpui::{App, Context, KeyDownEvent, Pixels, Point, Window};

/// How a click on a rail row changes the pick: Ctrl (or Cmd) flips it,
/// Shift adds a range, a plain click empties it and peeks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gesture {
    Toggle,
    Range,
    Plain,
}

impl Gesture {
    pub fn of(m: &gpui::Modifiers) -> Gesture {
        if m.control || m.platform {
            Gesture::Toggle
        } else if m.shift {
            Gesture::Range
        } else {
            Gesture::Plain
        }
    }
}

impl Terminals {
    /// Why Copy session is refused for this session, if it is.
    pub fn copy_refused(&self, k: &Key) -> Option<&'static str> {
        let s = self.fleet.session(k)?;
        let harnesses = self
            .fleet
            .get(&k.node)
            .and_then(|c| c.launcher.as_ref())
            .map(|l| &l.harnesses[..])
            .unwrap_or(&[]);
        session_copy::harness(s, harnesses).err()
    }

    /// Copy session as a menu row: refused, saying why, when it cannot.
    pub fn copy_row(&self, k: &Key) -> MenuRow {
        let acts = self.acts();
        let row = acts.row("Copy session", Act::Copy(k.clone()));
        match self.copy_refused(k) {
            Some(why) => row.refused(why),
            None => row,
        }
    }

    /// The row that kills the session `key` is now.
    pub(super) fn kill_row(&self, key: &Key) -> Option<MenuRow> {
        let held = HeldBy::of(self.fleet.session(key)?);
        let kill = Act::Kill(key.clone(), held);
        Some(self.acts().row("Kill session", kill).danger())
    }

    /// Launches what the session runs again, in its folder, on its node and
    /// Unix user, named next in its family: the node's `session copy`, which
    /// knows the folder the session is in now.
    pub fn copy_session(&mut self, k: &Key, cx: &App) {
        let Some(s) = self.fleet.session(k).cloned() else {
            self.report(
                &format!("Could not copy {}: it is gone", k.name),
                true,
                None,
            );
            return;
        };
        let Some(c) = self.fleet.get(&k.node) else {
            return;
        };
        let conf = c.launcher.clone();
        let harnesses = conf.as_ref().map(|l| &l.harnesses[..]).unwrap_or(&[]);
        let harness = match session_copy::harness(&s, harnesses) {
            Ok(h) => h.clone(),
            Err(why) => {
                self.report(&format!("Could not copy {}: {why}", k.name), true, None);
                return;
            }
        };
        let taken: Vec<&str> = (c.sessions.iter())
            .filter(|o| o.user.as_deref().unwrap_or("") == k.user)
            .map(|o| o.name.as_str())
            .collect();
        let name = session_copy::next_name(&k.name, &taken);
        let launch = ahjo_terminals_contract::Launch {
            harness: harness.id.clone(),
            folder: s.cwd.clone().unwrap_or_default(),
            name: name.clone(),
            flags: harness.flags.clone(),
            user: k.user.clone(),
            install_completion_hooks: self.settings.install_completion_hooks
                && notify_offered(&harness.command, &k.user)
                && conf.as_ref().is_some_and(|l| l.notify_off.is_none()),
            size: self.launch_grids.borrow()[self.settings.workspace.focus],
            issue: None,
        };
        let hooks = launch.install_completion_hooks;
        match self.fleet.copy_on(&k.node, &s.id, hooks, launch.size) {
            Some(id) => {
                self.report(&format!("Copying {} as {name}…", k.name), false, None);
                self.track_launch(&k.node, id, launch, Lands::Stays, cx);
            }
            None => self.report(
                &format!("Could not copy {}: its device is away", k.name),
                true,
                None,
            ),
        }
    }

    /// A quick shell (Ctrl+Shift+T, desk AH105): a shell with no form, in
    /// the focused session's folder on its node (else in the home folder
    /// here), named `shell` or the next free `shell-N`, beside the focused
    /// window once it starts, or in Peek when another page shows. Its
    /// tile's × takes it out like any other.
    pub fn quick_shell(&mut self, cx: &App) {
        let focused = self
            .focused_key()
            .and_then(|k| self.fleet.session(&k).cloned());
        let node = match &focused {
            Some(s) => s.node.clone(),
            None => match self.fleet.here_id() {
                Some(here) => here.to_string(),
                None => {
                    self.report("No shell: this device's node is not linked", true, None);
                    return;
                }
            },
        };
        let Some(c) = self.fleet.get(&node) else {
            self.report(&format!("No shell: {node} is away"), true, None);
            return;
        };
        let Some(conf) = c.launcher.as_ref() else {
            let why = "the node has not said what it can launch yet";
            self.report(&format!("No shell: {why}"), true, None);
            return;
        };
        let Some(shell) = conf
            .harnesses
            .iter()
            .find(|h| h.command.is_empty())
            .cloned()
        else {
            self.report("No shell: the node lists none", true, None);
            return;
        };
        let taken: Vec<&str> = (c.sessions.iter())
            .filter(|s| s.user.as_deref().unwrap_or("").is_empty())
            .map(|s| s.name.as_str())
            .collect();
        let name = if taken.contains(&"shell") {
            session_copy::next_name("shell", &taken)
        } else {
            "shell".to_string()
        };
        let folder = (focused.and_then(|s| s.cwd)).unwrap_or_else(|| "~".to_string());
        let launch = ahjo_terminals_contract::Launch {
            harness: shell.id.clone(),
            folder: folder.clone(),
            name: name.clone(),
            flags: String::new(),
            user: String::new(),
            install_completion_hooks: false,
            size: self.launch_grids.borrow()[self.settings.workspace.focus],
            issue: None,
        };
        match self.fleet.launch_on(&node, launch.clone(), None) {
            Some(id) => {
                self.report(&format!("Starting {name} in {folder}…"), false, None);
                // Beside the focused window here; from another page, in
                // Peek where the user is.
                let lands = if self.shown {
                    Lands::Beside
                } else {
                    Lands::Peek { form: false }
                };
                self.track_launch(&node, id, launch, lands, cx);
            }
            None => self.report(&format!("No shell: {node} is away"), true, None),
        }
    }

    /// Starts a session another page asked for (`Ask::Launch`): on `node`,
    /// in `folder`, named for its issue or else its folder, with the harness
    /// last launched (else the node's first) and its kept flags; once
    /// started it opens in Peek over the page that asked.
    pub fn launch_asked(&mut self, node: &str, folder: &str, issue: Option<LaunchIssue>, cx: &App) {
        let Some(c) = self.fleet.get(node) else {
            let why = match self.where_is(node) {
                Some(p) => format!("{} is away", p.device),
                None => "its node is not in the fleet".into(),
            };
            self.report(
                &format!("Could not start a session in {folder}: {why}"),
                true,
                None,
            );
            return;
        };
        let Some(conf) = c.launcher.clone() else {
            let why = "the node has not said what it can launch yet";
            self.report(
                &format!("Could not start a session in {folder}: {why}"),
                true,
                None,
            );
            return;
        };
        let Some(harness) = (self.settings.last_harness.as_ref())
            .and_then(|id| conf.harnesses.iter().find(|h| &h.id == id))
            .or_else(|| conf.harnesses.first())
            .cloned()
        else {
            let why = "the node lists no harness";
            self.report(
                &format!("Could not start a session in {folder}: {why}"),
                true,
                None,
            );
            return;
        };
        let taken: Vec<&str> = (c.sessions.iter())
            .filter(|s| s.user.as_deref().unwrap_or("").is_empty())
            .map(|s| s.name.as_str())
            .collect();
        let named = session_name::Harness {
            id: &harness.id,
            command: &harness.command,
        };
        let name = (issue.as_ref())
            .and_then(|issue| session_name::from_title(named, &issue.title, &taken))
            .unwrap_or_else(|| {
                // The projects its sessions are grouped under.
                let projects: Vec<&str> = (c.sessions.iter())
                    .filter_map(|s| Some(s.project.as_ref()?.folder.as_str()))
                    .collect();
                session_name::from_folder(named, folder, &projects, conf.home.as_deref(), &taken)
            });
        let flags = (self.settings.flags.get(&harness.id).cloned())
            .unwrap_or_else(|| harness.flags.clone());
        let launch = ahjo_terminals_contract::Launch {
            harness: harness.id.clone(),
            folder: folder.to_string(),
            name: name.clone(),
            flags,
            user: String::new(),
            install_completion_hooks: self.settings.install_completion_hooks
                && notify_offered(&harness.command, "")
                && conf.notify_off.is_none(),
            size: self.launch_grids.borrow()[self.settings.workspace.focus],
            issue: issue.map(|issue| issue.reference),
        };
        match self.fleet.launch_on(node, launch.clone(), None) {
            Some(id) => {
                self.report(&format!("Starting {name} in {folder}…"), false, None);
                // Started from another page, it opens in Peek there.
                let lands = if self.shown {
                    Lands::Stays
                } else {
                    Lands::Peek { form: false }
                };
                self.track_launch(node, id, launch, lands, cx);
            }
            None => self.report(
                &format!("Could not start {name}: its device is away"),
                true,
                None,
            ),
        }
    }

    /// Kills exactly these sessions, whatever they are called now, and
    /// reports once they have all answered. `left` (name, why) are left alone
    /// and named with them, as is one not known to be the session meant.
    /// `picked`: rows picked together, counted in the receipt.
    pub fn kill_sessions(
        &mut self,
        meant: &[(Key, HeldBy)],
        left: Vec<(String, String)>,
        picked: bool,
    ) {
        let (mut sent, mut refused) = (vec![], left);
        for (k, held) in meant {
            let s = match self.fleet.surely(&k.node, held) {
                Ok(s) if held.is_older_than_its_time(s) => {
                    let again = match picked {
                        true => {
                            "it was picked before its device said when it started, pick it again"
                        }
                        false => "its device has only now said when it started, try again",
                    };
                    refused.push((k.name.clone(), again.to_string()));
                    continue;
                }
                Ok(s) => s.clone(),
                Err(lost) => {
                    refused.push((k.name.clone(), lost.words().to_string()));
                    continue;
                }
            };
            match self.fleet.delete(&k.node, &s.id) {
                Some(id) => sent.push(Sent {
                    node: k.node.clone(),
                    id,
                    key: Key::of(&s).text(),
                    name: s.name.clone(),
                }),
                None => refused.push((s.name.clone(), "its device is away".to_string())),
            }
        }
        let text = match (picked, &sent[..]) {
            (false, [one]) => format!("Killing {}…", one.name),
            (_, []) => String::new(),
            (_, many) => format!("Killing {} sessions…", many.len()),
        };
        if !text.is_empty() {
            self.report(&text, false, None);
        }
        if let Some(r) = self.kills.start(picked, sent, refused) {
            self.kill_receipt(r);
        }
    }

    /// A node answered a kill.
    pub fn killed(&mut self, node: &str, id: u32, ok: bool, text: &str, cx: &mut Context<Self>) {
        if let Some(r) = self.kills.answered(node, id, ok, text) {
            self.kill_receipt(r);
            self.sync(cx);
            self.save(cx);
            cx.notify();
        }
    }

    /// A kill the user made is done: what it killed leaves the rail's
    /// pick and every window, where a session that ended on its own would
    /// stay as Ended (DESIGN.md, Sessions).
    fn kill_receipt(&mut self, r: Receipt) {
        self.pick.without(&r.killed);
        let ws = &mut self.settings.workspace;
        let keys: Vec<Key> = (ws.tabs.iter())
            .flat_map(|t| &t.windows)
            .flat_map(|w| &w.sessions)
            .map(|b| b.key.clone())
            .filter(|k| r.killed.contains(&k.text()))
            .collect();
        if ws.clear_ended(&keys) > 0 {
            self.histories.clear();
        }
        self.report(&r.text, r.error, None);
    }

    /// The pick's rows the rail shows, in its order: what Kill N kills.
    pub fn pick_targets(&self) -> Vec<(Key, HeldBy)> {
        self.pick.targets(&self.rail_shown)
    }

    /// The pick's menu: Kill N sessions, armed in place by the first click.
    pub fn pick_menu(&self) -> Vec<MenuRow> {
        let acts = self.acts();
        let targets = self.pick_targets();
        let n = targets.len();
        let what = if n == 1 {
            "1 session".to_string()
        } else {
            format!("{n} sessions")
        };
        vec![
            acts.row(format!("Kill {what}"), Act::KillPicked(targets))
                .danger(),
        ]
    }

    /// A click on a rail row, on any page: the pick changes, and a plain
    /// click peeks over the page shown, or closes Peek on the session it
    /// showed (the click's `down` closed it).
    pub fn rail_click(
        &mut self,
        k: &Key,
        gesture: Gesture,
        down: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = k.text();
        let closed_here = self
            .peek_left
            .take()
            .is_some_and(|(left, at)| left == *k && Some(at) == down);
        // On every page a click peeks where the user is: Swarm stays on
        // the page they were working on (desk AH138).
        match gesture {
            Gesture::Plain => {
                self.pick.plain(&key);
                if !closed_here {
                    self.open_peek(k.clone(), window, cx);
                }
            }
            Gesture::Toggle => {
                if let Some(s) = self.fleet.session(k) {
                    self.pick.toggle(&key, &HeldBy::of(s));
                }
            }
            Gesture::Range => {
                let held = |k: &Key| Some((k.text(), HeldBy::of(self.fleet.session(k)?)));
                let shown: Vec<_> = self.rail_shown.iter().filter_map(held).collect();
                self.pick.range(&key, &shown);
            }
        }
        if gesture != Gesture::Plain {
            // The rail holds the keys for the pick: Delete and Escape.
            window.focus(&self.rail_focus, cx);
        }
        cx.notify();
    }

    /// The rail's keys while it has focus: Escape empties the pick, Delete
    /// opens its menu armed.
    pub fn rail_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.modifiers.modified() {
            return;
        }
        let searching = !self.rail_search.read(cx).text.is_empty();
        match e.keystroke.key.as_str() {
            "escape" if !self.pick.keys.is_empty() => self.pick.clear(),
            // Escape empties the filter, then leaves it for the terminal.
            "escape" if searching => self.clear_rail_search(cx),
            "escape" if self.rail_search.read(cx).is_focused(window) => {
                window.focus(&self.term_focus, cx);
            }
            "delete" if !self.pick_targets().is_empty() => {
                // From the row the pick grew from.
                let (row, rows) = (self.pick_row.clone(), self.pick_menu());
                self.menu_when_drawn(row, rows, Some(0), "the picked row", cx);
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Turns tmux's mouse mode on or off on every tmux server of a device's
    /// node, only now that the user asked (CHROTE never replays it).
    pub fn set_mouse(&mut self, node: &str, on: bool) {
        let device = self
            .where_is(node)
            .map(|p| p.device.to_uppercase())
            .unwrap_or_else(|| "the device".into());
        match self.fleet.mouse(node, on) {
            Some(id) => {
                self.mice.insert((node.to_string(), id), device);
            }
            None => self.report(
                &format!("Could not set the mouse on {device}: it is away"),
                true,
                None,
            ),
        }
    }

    /// A node answered a mouse change: on how many of its servers it took.
    pub fn moused(&mut self, node: &str, id: u32, ok: bool, text: &str) {
        let Some(device) = self.mice.remove(&(node.to_string(), id)) else {
            return;
        };
        let text = if text.is_empty() {
            "the node refused"
        } else {
            text
        };
        self.report(&format!("{device}: {text}"), !ok, None);
    }
}
