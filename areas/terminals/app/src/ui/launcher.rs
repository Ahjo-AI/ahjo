//! The launcher an empty window shows: where (which node),
//! harness, folder, user, flags and name, then one button. Its rules live in
//! `store::launch`; what the chosen node offers comes in its launcher frame.

use super::folder_field::{FolderEvent, FolderField};
use super::node_mark;
use super::page::{Lands, Terminals};
use crate::remote::Remote;
use crate::store::settings::launched_in;
use crate::store::workspace::LinkState;
use crate::store::{devices, launch, launch_flags};
use crate::theme::{away, size, theme};
use ahjo_app_kit::host::Host;
use ahjo_app_kit::text::fuzzy;
use ahjo_app_kit::widgets::field::{FieldEvent, TextField};
use ahjo_app_kit::widgets::kit::{self, Kind};
use ahjo_app_kit::widgets::pane;
use ahjo_core::NodeId;
use ahjo_terminals_contract::{Launch, commands::SessionListLaunchFlags};
use gpui::{
    Context, Entity, FocusHandle, Focusable, ScrollHandle, WeakEntity, Window, div, prelude::*, px,
};

/// The launcher in the Send drawer, after the windows': its session is
/// pasted into rather than put in a window.
pub const SEND: usize = crate::store::workspace::MAX_WINDOWS;
/// The start form another page opens over itself (`Surface::Start`): its
/// session opens in Peek there.
pub const PEEK: usize = SEND + 1;

/// The launch the launcher shows and would send now: one value, read by
/// the button, the fields and [`Launcher::launch`] alike.
struct Plan {
    node: String,
    harness: String,
    /// The harness's command; empty for a shell.
    command: String,
    folder: String,
    flags: String,
    /// What the Name field shows: its text, else the suggestion.
    name: String,
    /// The name the folder gives, free on the node for the chosen user.
    suggested: String,
}

pub struct Launcher {
    index: usize,
    shell: WeakEntity<Terminals>,
    /// The node picked to launch on; the first node until one is.
    picked: Option<String>,
    pub harness: Option<String>,
    pub user: String,
    folder: Entity<FolderField>,
    flags: Entity<TextField>,
    name: Entity<TextField>,
    /// The user typed a name: stop suggesting one.
    named: bool,
    flags_touched: bool,
    /// The name of the launch sent and not yet answered.
    pending: Option<String>,
    problem: Option<String>,
    host: Host,
    catalogue_key: Option<(String, String)>,
    catalogue: Option<Result<Vec<launch_flags::Flag>, String>>,
    panel_open: bool,
    search: Entity<TextField>,
    draft: Entity<TextField>,
    editing: Option<launch_flags::Flag>,
    /// The fields' scroll: how much of them a short window would hide.
    pub fields_scroll: ScrollHandle,
    /// A click anywhere in the launcher gives it the keyboard.
    focus: FocusHandle,
}

impl Launcher {
    pub fn new(
        index: usize,
        shell: WeakEntity<Terminals>,
        host: Host,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let folder = cx.new(|cx| FolderField::new(index, host.clone(), window, cx));
        let flags = cx.new(|cx| TextField::new(cx, "No flags"));
        let search = cx.new(|cx| TextField::new(cx, "Search flags"));
        let draft = cx.new(|cx| TextField::new(cx, "Value"));
        let name = cx.new(|cx| TextField::new(cx, "session-name"));
        cx.subscribe_in(&folder, window, |l: &mut Self, _, ev, window, cx| {
            // Reaching the field leaves a refusal to be read; acting in it
            // answers it.
            if let FolderEvent::Focused(bounds) = ev {
                l.reveal(*bounds, cx);
                return;
            }
            l.problem = None;
            match ev {
                FolderEvent::Submit => l.launch(window, cx),
                FolderEvent::Next => {
                    ahjo_app_kit::widgets::field::focus(&l.flags, window, cx);
                }
                FolderEvent::Back => l.focus_name(window, cx),
                FolderEvent::Focused(_) | FolderEvent::Changed => {}
            }
            cx.notify();
        })
        .detach();
        for f in [&flags, &name] {
            cx.subscribe_in(f, window, |l: &mut Self, f, ev, window, cx| match ev {
                FieldEvent::Submit => l.launch(window, cx),
                // Tab goes round the fields: folder, flags, name.
                FieldEvent::Tab => {
                    if *f == l.flags {
                        l.focus_name(window, cx);
                    } else {
                        l.focus_first(window, cx);
                    }
                }
                FieldEvent::TabBack => {
                    if *f == l.flags {
                        l.focus_first(window, cx);
                    } else {
                        ahjo_app_kit::widgets::field::focus(&l.flags, window, cx);
                    }
                }
                FieldEvent::Focused => l.reveal(f.read(cx).bounds(), cx),
                FieldEvent::Changed => {
                    if *f == l.name {
                        l.named = !l.name.read(cx).text.is_empty();
                    }
                    if *f == l.flags {
                        l.flags_touched = true;
                    }
                    l.problem = None;
                    cx.notify();
                }
                _ => {}
            })
            .detach();
        }
        for field in [&search, &draft] {
            cx.subscribe_in(field, window, |l: &mut Self, field, ev, _, cx| {
                if matches!(ev, FieldEvent::Changed) {
                    cx.notify();
                }
                if matches!(ev, FieldEvent::Submit) && *field == l.draft {
                    l.commit_flag(cx);
                }
            })
            .detach();
        }
        Self {
            index,
            shell,
            picked: None,
            harness: None,
            user: String::new(),
            folder,
            flags,
            name,
            named: false,
            flags_touched: false,
            pending: None,
            problem: None,
            host,
            catalogue_key: None,
            catalogue: None,
            panel_open: false,
            search,
            draft,
            editing: None,
            fields_scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
        }
    }

    /// Whether one of its fields, or the launcher itself, has the keyboard,
    /// drawn or not: a launcher whose window closed can still hold it.
    pub fn holds_keyboard(&self, window: &Window, cx: &gpui::App) -> bool {
        self.focus.is_focused(window)
            || self.folder.read(cx).holds_keyboard(window, cx)
            || [&self.flags, &self.name, &self.search, &self.draft]
                .iter()
                .any(|f| f.read(cx).focus_handle(cx).is_focused(window))
    }

    /// Its first field's focus, where the keyboard goes when it opens.
    pub fn keyboard(&self, cx: &gpui::App) -> FocusHandle {
        self.folder.read(cx).keyboard(cx)
    }

    pub fn focus_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.folder.update(cx, |f, cx| f.focus(window, cx));
        cx.notify();
    }

    /// The name was made up, so typing replaces it.
    fn focus_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.name.update(cx, |n, cx| n.select_everything(cx));
        ahjo_app_kit::widgets::field::focus(&self.name, window, cx);
    }

    /// Points the launcher at a node: its harnesses, folders, users and
    /// flags are offered from then on. A folder or user chosen for another
    /// node is dropped, since it need not exist on this one.
    pub fn point_at(&mut self, node: &str, cx: &mut Context<Self>) {
        if self.picked.as_deref() == Some(node) {
            return;
        }
        self.picked = Some(node.to_string());
        self.panel_open = false;
        self.user.clear();
        self.flags_touched = false;
        self.problem = None;
        self.folder.update(cx, |f, cx| f.set("", cx));
        cx.notify();
    }

    /// The node a launch goes to now.
    pub fn node(&self, shell: &Terminals) -> Option<String> {
        launch::launch_node(self.picked.as_deref(), shell.fleet.first(), |n| {
            shell.fleet.get(n).is_some()
        })
    }

    /// The folders this device launched in on `node` for the chosen user,
    /// the latest first.
    fn launched<'a>(&self, shell: &'a Terminals, node: &str) -> &'a [String] {
        (shell.settings.launched_folders)
            .get(&launched_in(node, &self.user))
            .map_or(&[], Vec::as_slice)
    }

    /// The home folder `~` names for the chosen user, when the node said:
    /// its own user's only, since another user's home is theirs.
    fn home<'a>(&self, conf: &'a ahjo_terminals_contract::Launcher) -> Option<&'a str> {
        conf.home.as_deref().filter(|_| self.user.is_empty())
    }

    fn client<'a>(&self, shell: &'a Terminals) -> Option<&'a Remote> {
        shell.fleet.get(&self.node(shell)?)
    }

    pub fn done(&mut self, cx: &mut Context<Self>) {
        self.pending = None;
        self.problem = None;
        self.named = false;
        self.folder.update(cx, |f, _| f.reset_recent());
        self.name.update(cx, |f, cx| f.set("", false, cx));
        cx.notify();
    }

    /// A field the keyboard reached comes into view when the window is too
    /// short for every field.
    fn reveal(&self, bounds: Option<gpui::Bounds<gpui::Pixels>>, cx: &mut Context<Self>) {
        if let Some(b) = bounds {
            ahjo_app_kit::widgets::pane::reveal(&self.fields_scroll, b, cx);
            cx.notify();
        }
    }

    /// The node refused the launch: why, on the problem line, with the
    /// values kept.
    pub fn refused(&mut self, why: String, cx: &mut Context<Self>) {
        self.pending = None;
        self.problem = Some(why);
        cx.notify();
    }

    /// Back to the node's flags for this harness, forgetting the ones used.
    fn reset_flags(&mut self, harness: &str, default: &str, cx: &mut Context<Self>) {
        self.flags_touched = false;
        self.flags.update(cx, |f, cx| f.set(default, false, cx));
        if let Some(shell) = self.shell.upgrade() {
            shell.update(cx, |s, cx| {
                if s.settings.flags.remove(harness).is_some() {
                    s.save(cx);
                }
            });
        }
        cx.notify();
    }

    /// Alt+Down and Alt+Up choose the next and the previous harness, from
    /// whichever field has the keyboard.
    fn step_harness(&mut self, down: bool, now: &str, all: &[String], cx: &mut Context<Self>) {
        if let Some(next) = launch::neighbour(all, now, down) {
            self.choose(&next, cx);
        }
    }

    fn choose(&mut self, harness: &str, cx: &mut Context<Self>) {
        self.harness = Some(harness.to_string());
        self.panel_open = false;
        self.flags_touched = false;
        cx.notify();
    }

    fn fetch_flags(&mut self, node: String, harness: String, cx: &mut Context<Self>) {
        let key = (node, harness);
        if self.catalogue_key.as_ref() == Some(&key) {
            return;
        }
        self.catalogue_key = Some(key.clone());
        self.catalogue = None;
        self.editing = None;
        let task = self.host.call(
            NodeId(key.0.clone()),
            SessionListLaunchFlags {
                harness: key.1.clone(),
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let answer = task.await.map(|a| a.flags).map_err(|e| e.message);
            let _ = this.update(cx, |l, cx| {
                if l.catalogue_key.as_ref() == Some(&key) {
                    l.catalogue = Some(answer);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn commit_flag(&mut self, cx: &mut Context<Self>) {
        if let Some(flag) = self.editing.take() {
            let value = self.draft.read(cx).text.trim().to_string();
            let line = launch_flags::add(&self.flags.read(cx).text, &flag, &value);
            self.flags.update(cx, |f, cx| f.set(&line, false, cx));
            self.flags_touched = true;
            cx.notify();
        }
    }

    fn pick_flag(&mut self, flag: launch_flags::Flag, cx: &mut Context<Self>) {
        let line = self.flags.read(cx).text.clone();
        if launch_flags::has(&line, &flag) {
            let line = launch_flags::remove(&line, &flag);
            self.flags.update(cx, |f, cx| f.set(&line, false, cx));
            self.flags_touched = true;
            self.editing = None;
        } else if flag.value.is_some() {
            let default = flag.values.first().cloned().unwrap_or_default();
            self.draft.update(cx, |f, cx| f.set(&default, false, cx));
            self.editing = Some(flag);
        } else {
            let line = launch_flags::add(&line, &flag, "");
            self.flags.update(cx, |f, cx| f.set(&line, false, cx));
            self.flags_touched = true;
        }
        cx.notify();
    }

    /// Tells the Folder field the node, user and folders it serves, as
    /// they are now. Every plan is made after it.
    fn serve(&mut self, cx: &mut Context<Self>) {
        let Some(page) = self.shell.upgrade() else {
            return;
        };
        let shell = page.read(cx);
        let at = self.node(shell).unwrap_or_default();
        let client = shell.fleet.get(&at);
        let conf = client.and_then(|c| c.launcher.as_ref());
        let offered = match (client, conf) {
            (Some(c), Some(l)) => launch::folders(
                self.launched(shell, &c.node),
                &l.folders,
                &c.sessions,
                &self.user,
                self.home(l),
            ),
            _ => vec![],
        };
        let home = conf.and_then(|l| self.home(l)).map(str::to_string);
        self.folder
            .update(cx, |f, cx| f.serve(&at, &self.user, offered, home, cx));
    }

    /// The launch as it stands: what the fields show, each filled from the
    /// node and the settings where nothing was chosen.
    fn plan(&self, shell: &Terminals, window: &Window, cx: &gpui::App) -> Option<Plan> {
        let node = self.node(shell)?;
        let client = shell.fleet.get(&node)?;
        let l = client.launcher.as_ref()?;
        let harness = self
            .harness
            .clone()
            .or_else(|| shell.settings.last_harness.clone())
            .filter(|h| l.harnesses.iter().any(|x| &x.id == h))
            .or_else(|| l.harnesses.first().map(|h| h.id.clone()))?;
        let h = l.harnesses.iter().find(|x| x.id == harness)?;
        // What the Folder field shows: never a row only lit.
        let folder = self.folder.read(cx).chosen();
        let flags = if self.flags_touched {
            self.flags.read(cx).text.clone()
        } else {
            shell
                .settings
                .flags
                .get(&harness)
                .cloned()
                .unwrap_or_else(|| h.flags.clone())
        };
        // Names are per tmux server and user: another user may have mine.
        let taken: Vec<&str> = client
            .sessions
            .iter()
            .filter(|s| s.user.as_deref().unwrap_or("") == self.user)
            .map(|s| s.name.as_str())
            .collect();
        // A launch sent keeps its name: the node lists the new session
        // before it answers, which would take the name from its own launcher.
        let suggested = self.pending.clone().unwrap_or_else(|| {
            ahjo_terminals_contract::session_name::from_folder(
                ahjo_terminals_contract::session_name::Harness {
                    id: &h.id,
                    command: &h.command,
                },
                &folder,
                &self.folder.read(cx).projects(),
                self.home(l),
                &taken,
            )
        });
        // What the field shows, or will on the next frame: what it holds
        // while it has the keyboard or a name was typed, else the
        // suggestion it is filled with.
        let field = self.name.read(cx);
        let typed = field.text.trim();
        let name = if typed.is_empty() || !(self.named || field.is_focused(window)) {
            suggested.clone()
        } else {
            typed.to_string()
        };
        Some(Plan {
            node,
            harness,
            command: h.command.clone(),
            folder,
            flags,
            name,
            suggested,
        })
    }

    fn launch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // One launch at a time: a second Enter or click waits for its answer.
        if self.pending.is_some() {
            return;
        }
        let Some(shell) = self.shell.upgrade() else {
            return;
        };
        self.serve(cx);
        let Some(Plan {
            node,
            harness,
            command,
            folder,
            flags,
            name,
            ..
        }) = self.plan(shell.read(cx), window, cx)
        else {
            return;
        };
        if let Some(p) = launch::name_problem(&name).or_else(|| launch::folder_problem(&folder)) {
            self.problem = Some(p.into());
            cx.notify();
            return;
        }
        if shell.read(cx).fleet.get(&node).is_some_and(|c| {
            c.sessions
                .iter()
                .any(|s| s.name == name && s.user.as_deref().unwrap_or("") == self.user)
        }) {
            self.problem = Some(format!("{name} is taken."));
            cx.notify();
            return;
        }
        let index = self.index;
        if index == SEND && shell.read(cx).send_going.is_some() {
            let said = "Send is still sending; launch the new agent once it has.";
            shell.update(cx, |s, cx| {
                s.report(said, true, None);
                cx.notify();
            });
            return;
        }
        let user = self.user.clone();
        let sent = shell.update(cx, |s, cx| {
            let conf = s.fleet.get(&node).and_then(|c| c.launcher.clone());
            let l = Launch {
                harness: harness.clone(),
                folder: folder.clone(),
                name: name.clone(),
                flags: flags.clone(),
                user: user.clone(),
                install_completion_hooks: s.settings.install_completion_hooks
                    && notify_offered(&command, &user)
                    && conf.as_ref().is_some_and(|l| l.notify_off.is_none()),
                // Once Send closes, its new agent has the full focused tile.
                // Peek never sizes a session: one started there takes the
                // focused window's grid, as a quick shell does.
                size: match index {
                    SEND => s.send.launch_grid,
                    PEEK => s.launch_grids.borrow()[s.settings.workspace.focus],
                    w => s.launch_grids.borrow().get(w).copied().flatten(),
                },
                issue: None,
            };
            let id = s.fleet.launch_on(&node, l.clone(), None)?;
            let lands = match index {
                SEND => Lands::Stays,
                PEEK => Lands::Peek { form: true },
                w => Lands::Window {
                    tab: s.settings.workspace.active,
                    w,
                },
            };
            s.report(&format!("Launching {name}…"), false, None);
            s.track_launch(&node, id, l, lands, cx);
            s.remember_folder_of(&node, id);
            if index == SEND {
                s.send_launching(id, cx);
            }
            s.settings.last_harness = Some(harness.clone());
            let default = conf
                .as_ref()
                .and_then(|l| l.harnesses.iter().find(|h| h.id == harness))
                .map(|h| h.flags.clone());
            if default.as_deref() != Some(flags.as_str()) {
                s.settings.flags.insert(harness.clone(), flags.clone());
            } else {
                s.settings.flags.remove(&harness);
            }
            s.save(cx);
            cx.notify();
            Some(id)
        });
        if let Some(id) = sent {
            if index < SEND {
                // What is typed from here on is for the session.
                shell.update(cx, |s, cx| s.hold_typing(&node, id, window, cx));
            }
            self.pending = Some(name);
        } else {
            let away = shell.read(cx).node_called(&node);
            self.problem = Some(match away {
                Some(device) => format!("{device} is away; launch when it answers."),
                None => "Not connected to the node.".into(),
            });
        }
        cx.notify();
    }
}

impl Launcher {
    /// The launcher's first row: every node the app
    /// knows, the one launched on marked, an away one dimmed and still.
    /// One node alone has nothing to choose, and no row.
    fn nodes(
        &self,
        devices: &[devices::DeviceRows],
        target: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let t = theme(cx).clone();
        if devices.iter().map(|d| d.nodes.len()).sum::<usize>() < 2 {
            return None;
        }
        let quiet = away(&t);
        let i = self.index;
        let mut row = div().flex().flex_wrap().gap(px(6.));
        for d in devices {
            for n in &d.nodes {
                let chosen = target == Some(n.node.as_str());
                let node = n.node.clone();
                let ink = if n.live { &t } else { &quiet };
                let chip = div()
                    .id(gpui::SharedString::from(format!("node-{i}-{}", n.node)))
                    .h(px(28.))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .rounded(px(size::RADIUS))
                    .border_1()
                    .border_color(if chosen { t.accent } else { t.divider })
                    .when(chosen, |c| c.bg(t.accent_soft()))
                    .child(node_mark::name(ink, n.label.clone()));
                row = row.child(if n.live {
                    chip.cursor_pointer()
                        .on_click(cx.listener(move |l, _, _, cx| l.point_at(&node, cx)))
                } else {
                    let why = format!("{} is away", n.label);
                    chip.tooltip(move |_, cx| cx.new(|_| kit::Tip(why.clone().into())).into())
                });
            }
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .pb(px(6.))
                .child(kit::label(&t, "Where"))
                .child(row)
                .into_any_element(),
        )
    }
}

/// Every node the app knows, as the rail orders them,
/// each saying whether it answers now.
fn where_rows(shell: &Terminals) -> Vec<devices::DeviceRows> {
    let fleet = &shell.fleet;
    devices::devices(&shell.nodes, &shell.settings.kept, fleet.here_id(), |n| {
        (
            fleet.get(n).is_some_and(|c| c.state == LinkState::Open),
            None,
        )
    })
}

/// The node hooks a harness it knows, on its own tmux server only.
/// The height of the notify line: its toggle and top margin.
const NOTIFY_ROW: f32 = 26.;

pub(super) fn notify_offered(command: &str, user: &str) -> bool {
    user.is_empty() && launch::notify_label(command).is_some()
}

impl Render for Launcher {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let Some(page) = self.shell.upgrade() else {
            return div();
        };
        let shell = page.read(cx);
        let target = self.node(shell);
        let rows = where_rows(shell);
        let client = self.client(shell);
        let conf = client.and_then(|c| c.launcher.clone());
        let waiting = conf.is_none().then(|| {
            let open = client.is_some_and(|c| c.state == LinkState::Open);
            let device = target.as_deref().and_then(|n| shell.node_called(n));
            match (open, device) {
                (true, _) => "Waiting for the node's launcher…".to_string(),
                (false, Some(d)) => format!("Waiting for {d}; it comes back by itself."),
                (false, None) => "Not connected to the node.".to_string(),
            }
        });
        let notify_on = shell.settings.install_completion_hooks;
        self.serve(cx);
        let plan = self.plan(page.read(cx), window, cx);
        let nodes = self.nodes(&rows, target.as_deref(), cx);
        let alone = |nodes: Option<gpui::AnyElement>, note: String| {
            kit::panel(&t)
                .w(px(size::LAUNCHER))
                .max_w_full()
                .p(px(16.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(nodes)
                .child(kit::note(&t, note, None))
        };
        let Some(conf) = conf else {
            return alone(nodes, waiting.unwrap_or_default());
        };
        let Some(Plan {
            harness,
            command,
            folder,
            flags,
            suggested,
            ..
        }) = plan
        else {
            return alone(nodes, "The node offers no harness.".into());
        };
        // Keep the fields showing what a launch would use.
        if !self.flags_touched && self.flags.read(cx).text != flags {
            self.flags.update(cx, |f, cx| f.set(&flags, false, cx));
            self.flags_touched = false;
        }
        // The name the folder gives, until one is typed: shown dim in an
        // empty field, and written in while the field does not have the
        // keyboard, so it never changes under the user's hands.
        self.name.update(cx, |f, _| f.set_placeholder(&suggested));
        if !self.named
            && self.name.read(cx).text != suggested
            && !self.name.read(cx).is_focused(window)
        {
            self.name.update(cx, |f, cx| f.set(&suggested, false, cx));
        }
        let i = self.index;
        let mut harnesses = div().flex().flex_col().gap(px(8.));
        for h in &conf.harnesses {
            let selected = h.id == harness;
            let id = h.id.clone();
            harnesses = harnesses.child(
                div()
                    .id(gpui::ElementId::Name(
                        format!("harness-{i}-{}", h.id).into(),
                    ))
                    .debug_selector({
                        let id = h.id.clone();
                        move || format!("harness-{i}-{id}")
                    })
                    .h(px(32.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(size::RADIUS))
                    .border_1()
                    .border_color(if selected { t.accent } else { t.divider })
                    .when(selected, |d| d.bg(t.accent_soft()))
                    .cursor_pointer()
                    .children(crate::harness::harness_mark(&h.id, 14., cx))
                    .child(launch::harness_label(&h.id))
                    .tooltip(kit::tip("Alt+Up and Alt+Down choose"))
                    .on_click(cx.listener(move |l, _, _, cx| l.choose(&id, cx))),
            );
        }
        let users = (!conf.users.is_empty()).then(|| {
            let mut row = div().flex().gap(px(6.)).flex_wrap();
            let me = String::new();
            for u in std::iter::once(&me).chain(conf.users.iter()) {
                let chosen = *u == self.user;
                let value = u.clone();
                let label = if u.is_empty() {
                    "service user".to_string()
                } else {
                    u.clone()
                };
                row = row.child(
                    div()
                        .id(gpui::ElementId::Name(format!("user-{i}-{u}").into()))
                        .h(px(24.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .rounded(px(size::RADIUS))
                        .border_1()
                        .border_color(if chosen { t.accent } else { t.divider })
                        .when(chosen, |d| d.bg(t.accent_soft()))
                        .text_size(px(size::NOTE))
                        .cursor_pointer()
                        .when(!u.is_empty(), |d| d.child(kit::user_square(&t, u)))
                        .child(label)
                        .on_click(cx.listener(move |l, _, _, cx| {
                            l.user = value.clone();
                            cx.notify();
                        })),
                );
            }
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(kit::label(&t, "User"))
                .child(row)
        });
        let preview = launch::command_line(&command, &flags);
        let short = launch::short(&harness).to_string();
        let place = folder
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .filter(|x| !x.is_empty())
            .unwrap_or("~")
            .to_string();
        let button_label = if self.pending.is_some() {
            "Launching…".to_string()
        } else if command.is_empty() {
            format!("Open shell in {place}")
        } else {
            format!("Launch {short} in {place}")
        };
        let default_flags = conf
            .harnesses
            .iter()
            .find(|h| h.id == harness)
            .map(|h| h.flags.clone())
            .unwrap_or_default();
        let notify_off = conf.notify_off.clone();
        let notify = launch::notify_label(&command)
            .filter(|_| notify_offered(&command, &self.user))
            .map(|label| match notify_off {
                // The node can't install hooks: say so where Notify would be,
                // rather than promise a notice that never comes.
                Some(why) => div().mt(px(6.)).child(kit::note(
                    &t,
                    format!("No completion notices from this device: {why}"),
                    Some(t.error),
                )),
                None => div()
                    .mt(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        kit::toggle(&t, ("notify", i), notify_on).on_click(cx.listener(
                            |l, _, _, cx| {
                                if let Some(shell) = l.shell.upgrade() {
                                    shell.update(cx, |s, cx| {
                                        s.settings.install_completion_hooks =
                                            !s.settings.install_completion_hooks;
                                        s.save(cx);
                                    });
                                }
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        div()
                            .text_size(px(size::NOTE))
                            .text_color(t.text2)
                            .child(label),
                    ),
            });
        let reset = (flags.trim() != default_flags.trim()).then(|| {
            let h = harness.clone();
            kit::button(&t, ("flags-reset", i), "Reset", Kind::Quiet)
                .on_click(cx.listener(move |l, _, _, cx| l.reset_flags(&h, &default_flags, cx)))
        });
        let panel = self.panel_open.then(|| {
            let mut list = pane::scroll(("flag-list", i)).max_h(px(200.)).gap(px(4.));
            let query = self.search.read(cx).text.trim().to_lowercase();
            match &self.catalogue {
                None => {
                    list = list.child("Reading flags…");
                }
                Some(Err(error)) => {
                    list = list.child(format!("Could not read flags: {error}"));
                }
                Some(Ok(entries)) => {
                    // Best first while something is typed, a slip forgiven.
                    let found = fuzzy::filter(&query, entries, |flag| {
                        vec![
                            flag.name.clone(),
                            flag.short.clone().unwrap_or_default(),
                            flag.description.clone(),
                        ]
                    });
                    for n in found.into_iter().map(|found| found.index) {
                        let flag = &entries[n];
                        let selected = launch_flags::has(&flags, flag);
                        let chosen = flag.clone();
                        let name = format!(
                            "{}{}{}",
                            if selected { "✓ " } else { "  " },
                            flag.short
                                .as_ref()
                                .map(|short| format!("{short}, {}", flag.name))
                                .unwrap_or_else(|| flag.name.clone()),
                            if selected && flag.value.is_some() {
                                format!(" {}", launch_flags::value(&flags, flag))
                            } else {
                                flag.value
                                    .as_deref()
                                    .map(|v| format!(" {v}"))
                                    .unwrap_or_default()
                            }
                        );
                        list = list.child(
                            div()
                                .id(("catalogue-flag", i * 1000 + n))
                                .debug_selector({
                                    let name = flag.name.clone();
                                    move || format!("flag-{i}-{name}")
                                })
                                .cursor_pointer()
                                .p(px(4.))
                                .flex()
                                .flex_col()
                                .child(name)
                                .child(
                                    div()
                                        .text_size(px(size::SMALL))
                                        .text_color(t.dim)
                                        .child(flag.description.clone()),
                                )
                                .on_click(cx.listener(move |l, _, window, cx| {
                                    l.pick_flag(chosen.clone(), cx);
                                    if l.editing.is_some() {
                                        ahjo_app_kit::widgets::field::focus(&l.draft, window, cx);
                                    }
                                })),
                        );
                    }
                }
            }
            let editing = self.editing.as_ref().map(|flag| {
                let mut editor = div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(self.draft.clone());
                if !flag.values.is_empty() {
                    let mut choices = div().flex().flex_wrap().gap(px(4.));
                    for (n, value) in flag.values.iter().enumerate() {
                        let v = value.clone();
                        choices = choices.child(
                            kit::button(
                                &t,
                                ("flag-choice", i * 1000 + n),
                                value.clone(),
                                Kind::Quiet,
                            )
                            .on_click(cx.listener(
                                move |l, _, _, cx| {
                                    l.draft.update(cx, |f, cx| f.set(&v, false, cx));
                                    cx.notify();
                                },
                            )),
                        );
                    }
                    editor = editor.child(choices);
                }
                editor.child(
                    kit::button(&t, ("flag-add", i), "Add", Kind::Quiet)
                        .on_click(cx.listener(|l, _, _, cx| l.commit_flag(cx))),
                )
            });
            div()
                .on_key_down(cx.listener(|l, e: &gpui::KeyDownEvent, _, cx| {
                    if e.keystroke.key == "escape" {
                        l.panel_open = false;
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(self.search.clone())
                .child(list)
                .children(editing)
        });
        // The fields scroll inside the panel when the window is short; the
        // launch button stays at its foot, always in view.
        let fields = pane::scroll(("launcher-fields", i))
            .debug_selector(move || format!("launcher-fields-{i}"))
            // Its own height first, so the room above the panel gives way
            // before the fields scroll.
            .flex_auto()
            .track_scroll(&self.fields_scroll)
            .p(px(16.))
            .pb(px(8.))
            .gap(px(8.))
            .children(nodes)
            .child(kit::label(&t, "Launch"))
            .child(harnesses)
            .child(div().mt(px(6.)).child(kit::label(&t, "Folder")))
            .child(self.folder.clone())
            .children(users)
            .child(
                div()
                    .mt(px(6.))
                    .h(px(size::CONTROL))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(kit::label(&t, "Flags"))
                    // Reset comes and goes left of Browse, which stays put.
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .children(reset)
                            .child(
                                kit::button(
                                    &t,
                                    ("flags-browse", i),
                                    if self.panel_open { "Close" } else { "Browse" },
                                    Kind::Quiet,
                                )
                                .debug_selector(move || format!("flags-browse-{i}"))
                                .on_click(cx.listener({
                                    let node = target.clone().unwrap_or_default();
                                    let harness = harness.clone();
                                    move |l, _, window, cx| {
                                        l.panel_open = !l.panel_open;
                                        if l.panel_open {
                                            if matches!(l.catalogue, Some(Err(_))) {
                                                l.catalogue_key = None;
                                            }
                                            l.fetch_flags(node.clone(), harness.clone(), cx);
                                            ahjo_app_kit::widgets::field::focus(
                                                &l.search, window, cx,
                                            );
                                        }
                                        cx.notify();
                                    }
                                })),
                            ),
                    ),
            )
            .child(self.flags.clone())
            .children(panel)
            .child(
                div()
                    .h(px(16.))
                    .text_size(px(size::SMALL))
                    .text_color(t.dim)
                    .overflow_hidden()
                    .whitespace_nowrap()
                    // A long command gives way in its middle, its flags at
                    // the end still in view.
                    .text_ellipsis_middle()
                    .debug_selector({
                        let flags = flags.clone();
                        move || format!("flag-line-{i}-{flags}")
                    })
                    // The command a launch runs; a shell's says nothing,
                    // and its line keeps its room so nothing moves.
                    .when(!preview.is_empty(), |d| d.child(format!("Runs: {preview}"))),
            )
            .child(div().mt(px(6.)).child(kit::label(&t, "Name")))
            .child(
                div()
                    .debug_selector({
                        let text = self.name.read(cx).text.clone();
                        let shown = if text.is_empty() {
                            suggested.clone()
                        } else {
                            text
                        };
                        move || format!("launch-name-{i}-{shown}")
                    })
                    .child(self.name.clone()),
            )
            // The notify line keeps its room when a shell has none, so the
            // launch button stays where it was across harnesses.
            .child(div().min_h(px(NOTIFY_ROW)).children(notify));
        let ids: Vec<String> = conf.harnesses.iter().map(|h| h.id.clone()).collect();
        let now = harness.clone();
        kit::panel(&t)
            .track_focus(&self.focus)
            // A right click belongs to what is under the pointer: a
            // field's own edit menu, or nothing in the launcher; never
            // the layout menu of the window it stands in.
            .on_mouse_down(gpui::MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(move |l, e: &gpui::KeyDownEvent, window, cx| {
                let k = &e.keystroke;
                let plain_alt = k.modifiers.alt && !k.modifiers.control && !k.modifiers.shift;
                if plain_alt && (k.key == "down" || k.key == "up") {
                    l.step_harness(k.key == "down", &now, &ids, cx);
                    cx.stop_propagation();
                } else if k.key == "escape" && k.modifiers.number_of_modifiers() == 0 {
                    // A new session's launcher: Escape takes it back, and
                    // the session the window showed shows again.
                    let dropped = l.shell.update(cx, |s, cx| {
                        let new = s.settings.workspace.tab().windows.get(i);
                        let new = new.is_some_and(|w| w.new_session);
                        if new {
                            s.act(super::page::Act::DropNewSession(i), window, cx);
                        }
                        new
                    });
                    if dropped.unwrap_or(false) {
                        cx.stop_propagation();
                    }
                }
            }))
            .w(px(size::LAUNCHER))
            .max_w_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(fields)
            .children(self.problem.clone().map(|p| {
                kit::note(&t, p, Some(t.error))
                    .px(px(16.))
                    .debug_selector(move || format!("launch-problem-{i}"))
            }))
            .child(
                div()
                    .flex_none()
                    .px(px(16.))
                    .pt(px(8.))
                    .pb(px(16.))
                    .flex()
                    .justify_end()
                    .debug_selector({
                        let label = button_label.clone();
                        move || format!("launch-label-{i}-{label}")
                    })
                    .child(
                        kit::button(&t, ("launch", i), button_label, Kind::Primary)
                            .debug_selector(move || format!("launch-{i}"))
                            .on_click(cx.listener(|l, _, window, cx| l.launch(window, cx))),
                    ),
            )
    }
}
