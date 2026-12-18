//! A quick report over whichever page the user is using. What the
//! window showed as it opened goes with it ([`evidence`]): a picture of
//! the window taken before the report drew, the builds, the page, panel
//! and open surfaces, and the focused session's last lines, so whoever
//! takes the issue up needs to ask nothing. A focused session in a private
//! workspace, as its node lists it, is not named or read, and the picture,
//! which may show it, is not kept (ADR 0008). The node keeps the report
//! whole in a folder of its own (`report_create`) and files it in a
//! project at once, so its lead reads it: the one guessed from the pinned
//! window, or the one the user picks; with none, filing lists the projects
//! first (ADR 0008). Another page may ask for one (`Ask::Report`), about
//! a thing it shows: its words go with the report, and the project it
//! names is the one guessed.
use crate::{Issue, tokens::*};
use ahjo_app_kit::Host;
use ahjo_app_kit::ask::Ask;
use ahjo_app_kit::capture::Picture;
use ahjo_app_kit::frame::{Layer, Status};
use ahjo_app_kit::host::{Request, WindowState};
use ahjo_app_kit::pin_layer::{self, Mark, PinLayer, PinLayerEvent};
use ahjo_app_kit::theme::Theme;
use ahjo_app_kit::theme::{FAMILY, theme};
use ahjo_app_kit::widgets::cursor::Step;
use ahjo_app_kit::widgets::field::{self, FieldEvent, TextField};
use ahjo_app_kit::widgets::kit::{self, Kind};
use ahjo_app_kit::widgets::pane;
use ahjo_app_kit::widgets::pick::{Highlight, Pick};
use ahjo_core::NodeId;
use ahjo_issue_contract::commands::{FileReport, ListIssues};
use gpui::{
    App, AppContext, Context, Div, Entity, Focusable, FontWeight, Render, Task, Window, div,
    prelude::*, px,
};
use std::sync::Arc;
use std::time::Duration;

const LAYER: &str = "report";
/// How many of the focused session's newest lines a report carries.
const SESSION_LINES: usize = 40;
/// How long the picture may take to be written on the node.
const DROP_WITHIN: Duration = Duration::from_secs(60);
/// The least a pin's close picture shows, in the screenshot's pixels.
const CLOSE: (u32, u32) = (640, 480);

/// What a report attaches, gathered silently as it opened.
#[derive(Clone)]
struct Evidence {
    state: WindowState,
    /// The window before the report drew, or why there is none.
    picture: Result<Arc<Picture>, String>,
    focused: Option<ahjo_terminals_contract::FocusedSession>,
    /// Why the focused session is not named or read, and the picture,
    /// which may show it, not kept: it is in a private workspace, or its
    /// node does not list it, so nothing says it is not.
    why_focused_left_out: Option<&'static str>,
    /// The focused session's last lines; `None` while they are read.
    screen: Option<Result<String, String>>,
}

#[derive(Clone, PartialEq, Eq)]
struct Project {
    node: NodeId,
    /// As `report_create` takes it: a store's folder, or `owner/name`.
    name: String,
    /// What the Issues page calls it.
    label: String,
    /// How much open work it has.
    open: usize,
    /// Why its last read failed.
    error: Option<String>,
}

/// A row of the project list: a project by its place in the projects.
type Choice = Option<usize>;

pub(crate) struct Report {
    host: Host,
    field: Entity<TextField>,
    sessions: Option<Entity<ahjo_terminals_contract::SessionList>>,
    projects: Vec<Project>,
    /// The project it is filed in; none yet while `None`.
    selected: Option<Project>,
    /// The projects are listed, for one to be picked: by name, as on the
    /// Issues page, with the row Enter takes lit.
    choosing: bool,
    /// Enter was pressed on the search before any project matched, while
    /// some were still coming: the best match takes it when they come.
    submitted: bool,
    /// The text gets the keyboard back when next drawn: a choice made as
    /// the projects came, where no window was at hand.
    refocus: bool,
    /// Filing was asked for with no project: the list opens when next
    /// drawn, where the search can take the keyboard.
    choose: bool,
    search: Entity<TextField>,
    lit: Highlight<Choice>,
    /// The user picked where it goes: no guess replaces that.
    picked: bool,
    /// The title of the window the project was guessed from.
    guessed_from: Option<String>,
    pending_projects: usize,
    /// What goes with the report; `None` once the user removed it.
    evidence: Option<Evidence>,
    /// The frozen screen the report stands on, while it is open there.
    layer: Option<Entity<PinLayer>>,
    error: Option<String>,
    filing: bool,
    /// What another page asked the report to be about, in its words, and
    /// the project it named.
    about: Option<About>,
}

/// What a page that asked for the report said it is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct About {
    pub what: String,
    pub project: Option<String>,
    /// The node whose thing it is: its projects come first.
    pub node: Option<NodeId>,
}

impl Report {
    fn new(host: Host, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| TextField::new(cx, "What is wrong or wanted here?").multiline());
        cx.subscribe_in(
            &field,
            window,
            |report: &mut Self, _, event: &FieldEvent, _, cx| {
                if matches!(event, FieldEvent::Submit | FieldEvent::SubmitAlt) {
                    report.file(cx);
                }
            },
        )
        .detach();
        let search = cx.new(|cx| TextField::new(cx, "Find a project"));
        cx.subscribe_in(
            &search,
            window,
            |report: &mut Self, _, event, window, cx| report.search_event(event, window, cx),
        )
        .detach();
        let sessions = host.model::<ahjo_terminals_contract::SessionList>(cx);
        Self {
            search,
            lit: Highlight::new(),
            host,
            field,
            sessions,
            projects: Vec::new(),
            selected: None,
            choosing: false,
            picked: false,
            guessed_from: None,
            pending_projects: 0,
            submitted: false,
            refocus: false,
            choose: false,
            evidence: None,
            layer: None,
            error: None,
            filing: false,
            about: None,
        }
    }

    fn open(
        &mut self,
        picture: Result<Picture, String>,
        state: WindowState,
        cx: &mut Context<Self>,
    ) {
        let focused = self
            .sessions
            .as_ref()
            .and_then(|s| s.read(cx).focused.clone());
        let why_focused_left_out = focused.as_ref().and_then(|f| match self.listed(f, cx) {
            None => Some("not listed by its node"),
            Some(s) => match s.private {
                Some(false) => None,
                Some(true) => Some("in a private workspace"),
                None => Some("on a node too old to say whether it is private"),
            },
        });
        self.evidence = Some(Evidence {
            state,
            picture: picture.map(Arc::new),
            focused: focused.clone(),
            why_focused_left_out,
            screen: None,
        });
        if let Some(focused) = focused.filter(|_| why_focused_left_out.is_none()) {
            self.read_screen(focused, cx);
        }
        self.error = None;
        self.projects.clear();
        self.selected = None;
        self.choosing = false;
        self.submitted = false;
        self.picked = false;
        self.guessed_from = None;
        let nodes = self.host.nodes(cx);
        self.pending_projects = nodes.len();
        for node in nodes {
            let task = self.host.call(node.id.clone(), ListIssues::default(), cx);
            cx.spawn(async move |this, cx| {
                let result = task.await;
                let _ = this.update(cx, |report, cx| {
                    let parsed = result.ok();
                    if let Some(list) = parsed {
                        report.projects.extend(list.projects.into_iter().map(|p| {
                            let ids: Vec<&str> = p.items.iter().map(|i| i.id.as_str()).collect();
                            Project {
                                node: node.id.clone(),
                                label: crate::store::issue::label(&p.project, &ids),
                                open: p.total,
                                error: p.error,
                                name: p.project,
                            }
                        }));
                    } else {
                        report.error = Some("Could not read projects from the node.".into());
                    }
                    report.pending_projects = report.pending_projects.saturating_sub(1);
                    let choices = report.choices(cx);
                    if report.choosing && report.lit.lit_in(&choices).is_none() {
                        report.lit.set(choices.first().copied());
                    }
                    report.guess(cx);
                    report.take_when_they_come(cx);
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// The project list's rows as they stand: those the search names, in
    /// the Issues page's order.
    fn choices(&self, cx: &App) -> Vec<Choice> {
        let needle = self.search.read(cx).text.trim().to_lowercase();
        let projects: Vec<crate::store::issue::Choosable> = (self.projects.iter())
            .map(|p| crate::store::issue::Choosable {
                label: &p.label,
                path: &p.name,
                open: p.open,
            })
            .collect();
        let ranked = crate::store::issue::ranked(&needle, &projects);
        ranked.into_iter().map(Some).collect()
    }

    /// What the list and the line call `project`: its name, and the node
    /// it is on when another node has a project of that name too.
    fn shown(&self, project: &Project) -> String {
        let twice =
            (self.projects.iter()).any(|p| p.label == project.label && p.node != project.node);
        match twice {
            true => format!("{} on {}", project.label, project.node),
            false => project.label.clone(),
        }
    }

    /// Lists the projects, the one it goes to lit, and gives the search
    /// the keyboard.
    fn start_choosing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.choosing = true;
        self.search.update(cx, |f, cx| f.set("", false, cx));
        let at = (self.selected.as_ref()).and_then(|s| self.projects.iter().position(|p| p == s));
        let first = self.choices(cx).first().copied();
        self.lit.set(at.map(Some).or(first));
        field::focus(&self.search, window, cx);
        cx.notify();
    }

    /// Puts the list away and gives the text the keyboard back.
    fn stop_choosing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.choosing = false;
        self.submitted = false;
        field::focus(&self.field, window, cx);
        cx.notify();
    }

    /// The report goes to `choice`, as the user picked.
    fn take(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        self.pick(choice);
        self.stop_choosing(window, cx);
    }

    fn pick(&mut self, choice: Choice) {
        self.selected = choice.and_then(|i| self.projects.get(i).cloned());
        self.picked = true;
        self.guessed_from = None;
        self.submitted = false;
    }

    /// Enter pressed before the projects came takes the best match once
    /// some match; when the last have come and none does, it lapses.
    fn take_when_they_come(&mut self, cx: &mut Context<Self>) {
        if !self.submitted || !self.choosing {
            return;
        }
        match self.choices(cx).first() {
            Some(&choice) => {
                self.pick(choice);
                self.choosing = false;
                self.refocus = true;
            }
            None if self.pending_projects == 0 => self.submitted = false,
            None => {}
        }
    }

    fn search_event(&mut self, event: &FieldEvent, window: &mut Window, cx: &mut Context<Self>) {
        let choices = self.choices(cx);
        match event {
            FieldEvent::Changed => {
                self.submitted = false;
                self.lit.set(choices.first().copied());
            }
            FieldEvent::Up => self.lit.step(&choices, Step::By(-1)),
            FieldEvent::Down => self.lit.step(&choices, Step::By(1)),
            // Enter takes the lit row, else the best match: the projects
            // may have come after what was typed.
            FieldEvent::Submit => match self.lit.lit_in(&choices).or(choices.first()) {
                Some(&choice) => self.take(choice, window, cx),
                None => self.submitted = self.pending_projects > 0,
            },
            // Ctrl+Enter files from here too, as from the text.
            FieldEvent::SubmitAlt => self.file(cx),
            _ => return,
        }
        cx.notify();
    }

    /// Reads the focused session's last lines into the evidence.
    fn read_screen(
        &mut self,
        focused: ahjo_terminals_contract::FocusedSession,
        cx: &mut Context<Self>,
    ) {
        let task = self.screen(&focused, cx);
        cx.spawn(async move |this, cx| {
            let screen = task.await;
            let _ = this.update(cx, |report, cx| {
                if let Some(evidence) = report
                    .evidence
                    .as_mut()
                    .filter(|e| e.focused.as_ref() == Some(&focused))
                {
                    evidence.screen = Some(screen);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// `focused` as its node lists it.
    fn listed<'a>(
        &self,
        focused: &ahjo_terminals_contract::FocusedSession,
        cx: &'a App,
    ) -> Option<&'a ahjo_terminals_contract::Session> {
        self.sessions.as_ref()?.read(cx).sessions.iter().find(|s| {
            s.node == focused.node
                && s.name == focused.name
                && s.user.as_deref().unwrap_or("") == focused.user
        })
    }

    /// The last lines of `focused`'s screen, or why they were not read.
    fn screen(
        &self,
        focused: &ahjo_terminals_contract::FocusedSession,
        cx: &mut App,
    ) -> Task<Result<String, String>> {
        // The list's id names a session on another Unix user's server too.
        let session = self
            .listed(focused, cx)
            .map(|s| s.id.clone())
            .unwrap_or_else(|| focused.name.clone());
        let task = self.host.call(
            NodeId(focused.node.clone()),
            ahjo_terminals_contract::commands::SessionRead {
                session,
                pane: None,
                lines: Some(SESSION_LINES),
                all: None,
            },
            cx,
        );
        cx.background_executor()
            .spawn(async move { task.await.map(|r| r.text).map_err(|e| e.message) })
    }

    /// What each pin on the frozen screen marks, in the screenshot's
    /// pixels, and the window it stands on: none while the report is not
    /// on one.
    fn pins(&self, cx: &App) -> Vec<String> {
        let Some(layer) = &self.layer else {
            return Vec::new();
        };
        let layer = layer.read(cx);
        layer
            .marks()
            .iter()
            .enumerate()
            .map(|(i, mark)| {
                let on = layer
                    .window_at(mark.centre())
                    .map(|w| match w.program.is_empty() {
                        true => format!(", on {}", w.title),
                        false => format!(", on {} ({})", w.title, w.program),
                    })
                    .unwrap_or_default();
                match (mark, mark.in_picture(layer.scale())) {
                    (Mark::Spot(_), (x, y, _, _)) => {
                        format!("Pin {}: the spot at {x},{y}{on}", i + 1)
                    }
                    (Mark::Area(_), (x, y, w, h)) => {
                        format!("Pin {}: the area {w}×{h} at {x},{y}{on}", i + 1)
                    }
                }
            })
            .collect()
    }

    /// Names the project of the first pinned window, when the user has
    /// picked none and exactly one project is named in that window's title
    /// or program (ADR 0008).
    fn guess(&mut self, cx: &App) {
        if self.picked {
            return;
        }
        let window = self
            .layer
            .as_ref()
            .and_then(|l| l.read(cx).windows_marked().into_iter().next());
        // The project the asking page named comes first: it knows whose
        // its thing is; then the window pinned.
        let named = self.about.as_ref().and_then(|a| {
            let name = a.project.as_deref()?;
            named(&self.projects, name, a.node.as_ref()).map(|p| (p, a_page(name)))
        });
        let guess = named.or_else(|| {
            window.as_ref().and_then(|w| {
                guessed(&self.projects, &format!("{} {}", w.title, w.program))
                    .map(|p| (p, w.title.to_string()))
            })
        });
        (self.selected, self.guessed_from) = guess.unzip();
    }

    /// Puts the report away: the frozen screen it stands on, or its layer.
    fn close(&mut self, cx: &mut Context<Self>) {
        match self.layer.take() {
            Some(layer) => pin_layer::close(&layer, cx),
            None => self.host.close_layer(LAYER, cx),
        }
    }

    fn file(&mut self, cx: &mut Context<Self>) {
        if self.filing {
            return;
        }
        // A report goes to a project, whose lead reads it: with none
        // chosen, the user chooses first (ADR 0008).
        let Some(project) = self.selected.clone() else {
            self.choose = true;
            cx.notify();
            return;
        };
        let node = project.node.clone();
        let text = self.field.read(cx).text.trim().to_owned();
        // What it is about goes with it, under the user's words.
        let text = match &self.about {
            Some(about) if text.is_empty() => format!("About: {}", about.what),
            Some(about) => format!("{text}\n\nAbout: {}", about.what),
            None => text,
        };
        let evidence = self.evidence.clone();
        let pins = self.pins(cx);
        let marked: Vec<(u32, u32, u32, u32)> = self.layer.as_ref().map_or(Vec::new(), |l| {
            let layer = l.read(cx);
            let scale = layer.scale();
            layer.marks().iter().map(|m| m.in_picture(scale)).collect()
        });
        self.filing = true;
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (mut picture, mut attached, mut crops) = (None, String::new(), Vec::new());
            if let Some(mut evidence) = evidence {
                // Filed before the screen was read: it is read now.
                if let Some(focused) = evidence.focused.clone().filter(|_| {
                    evidence.screen.is_none() && evidence.why_focused_left_out.is_none()
                }) {
                    let Ok(task) = this.update(cx, |report, cx| report.screen(&focused, cx)) else {
                        return;
                    };
                    evidence.screen = Some(task.await);
                }
                let kept = match &evidence.picture {
                    // It may show the focused session.
                    Ok(_) if let Some(why) = evidence.why_focused_left_out => {
                        Err(format!("left out, the focused session is {why}"))
                    }
                    Ok(picture) => keep_picture(&this, &node, picture, cx).await,
                    Err(why) => Err(format!("not taken: {why}")),
                };
                attached = evidence_text(&evidence, kept.as_ref().err());
                picture = kept.ok();
                // A close picture of each pin: a model reads it better
                // than a spot on a whole screen. One that is not kept is
                // left out, and those after it, so they stay in order.
                if let (Some(_), Ok(whole)) = (&picture, &evidence.picture) {
                    for mark in marked {
                        let close = Arc::new(close_up(whole, mark));
                        match keep_picture(&this, &node, &close, cx).await {
                            Ok(path) => crops.push(path),
                            Err(why) => {
                                log::warn!("a pin's close picture was {why}");
                                break;
                            }
                        }
                    }
                }
            }
            let Ok(task) = this.update(cx, |report, cx| {
                report.host.call(
                    node.clone(),
                    FileReport {
                        text,
                        pins,
                        evidence: attached,
                        picture,
                        crops,
                        project: Some(project.name.clone()),
                    },
                    cx,
                )
            }) else {
                return;
            };
            let result = task.await;
            let _ = this.update(cx, |report, cx| {
                report.filing = false;
                match result {
                    Ok(kept) => {
                        report
                            .field
                            .update(cx, |field, cx| field.set("", false, cx));
                        report.close(cx);
                        let status = match kept.reference {
                            Some(reference) => {
                                let id = reference
                                    .rsplit('#')
                                    .next()
                                    .unwrap_or(&reference)
                                    .to_owned();
                                let host = report.host.clone();
                                Status::new(format!("Filed {id}")).action("Show", move |_, cx| {
                                    let _ = host.ask(
                                        Ask::Reveal {
                                            what: "item".into(),
                                            id: reference.clone(),
                                            node: Some(node.clone()),
                                            part: None,
                                            beside: false,
                                        },
                                        cx,
                                    );
                                })
                            }
                            None => Status::new("Report kept, not filed"),
                        };
                        report.host.report(status, cx);
                    }
                    Err(error) => report.error = Some(error.message),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// Where a guess from the asking page's project came from, as the line
/// says it.
fn a_page(project: &str) -> String {
    format!("the page's {project}")
}

/// The project named in `shown` (a window's title and program): the one
/// whose name, by its last part, stands there as words of its own. None
/// when no project or several do.
fn guessed(projects: &[Project], shown: &str) -> Option<Project> {
    let words = |text: &str| {
        let spaced: String = text
            .to_lowercase()
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { ' ' })
            .collect();
        format!(
            " {} ",
            spaced.split_whitespace().collect::<Vec<_>>().join(" ")
        )
    };
    let shown = words(shown);
    let mut named = projects.iter().filter(|p| {
        let name = words(p.name.rsplit(['/', '\\']).next().unwrap_or(&p.name));
        !name.trim().is_empty() && shown.contains(&name)
    });
    match (named.next(), named.next()) {
        (Some(project), None) => Some(project.clone()),
        _ => None,
    }
}

/// The one project a page named by its name: the last part of its folder,
/// whatever the case, on `node` when the page named one, so a name two
/// nodes share is not in doubt and no other node's list, landing first,
/// takes the guess. A name two projects share names none.
fn named(projects: &[Project], name: &str, node: Option<&NodeId>) -> Option<Project> {
    let mut found = projects
        .iter()
        .filter(|p| node.is_none_or(|n| p.node == *n))
        .filter(|p| {
            let last = p.name.rsplit(['/', '\\']).next().unwrap_or(&p.name);
            !last.is_empty() && last.eq_ignore_ascii_case(name.trim())
        });
    match (found.next(), found.next()) {
        (Some(project), None) => Some(project.clone()),
        _ => None,
    }
}

/// The part of `whole` around a pin at `(x, y)` of size `(w, h)` in its
/// pixels (a spot has none): the pin in the middle with room around it,
/// at least [`CLOSE`] wide and high, kept inside the picture.
fn close_up(whole: &Picture, (x, y, w, h): (u32, u32, u32, u32)) -> Picture {
    let span = |at: u32, size: u32, least: u32, most: u32| {
        let long = (size + least / 4).max(least).min(most);
        let from = (at + size / 2).saturating_sub(long / 2).min(most - long);
        (from, long)
    };
    let (left, width) = span(x, w, CLOSE.0, whole.width);
    let (top, height) = span(y, h, CLOSE.1, whole.height);
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for row in top..top + height {
        let from = ((row * whole.width + left) * 4) as usize;
        rgba.extend_from_slice(&whole.rgba[from..from + (width * 4) as usize]);
    }
    Picture {
        rgba,
        width,
        height,
    }
}

/// Writes the picture as a PNG on `node`, where an agent on that machine
/// reads it: its path there, or why it is not kept.
async fn keep_picture(
    this: &gpui::WeakEntity<Report>,
    node: &NodeId,
    picture: &Arc<Picture>,
    cx: &mut gpui::AsyncApp,
) -> Result<String, String> {
    let picture = picture.clone();
    let png = cx
        .background_executor()
        .spawn(async move { picture.png() })
        .await
        .map_err(|e| format!("not written: {}", e.message))?;
    let path = format!("{}?name=report.png", ahjo_files_contract::DROPS_PATH);
    let mut request = Request::new("POST", node.clone(), path).within(DROP_WITHIN);
    request.body = Some(("application/octet-stream".into(), png));
    let answer = this
        .update(cx, |report, cx| report.host.request(request, cx))
        .map_err(|_| "not kept: the report closed".to_string())?
        .await;
    match answer {
        Ok(a) if a.ok() => serde_json::from_slice::<ahjo_files_contract::Dropped>(&a.body)
            .map(|d| d.path.display().to_string())
            .map_err(|e| format!("not kept: the node's answer did not read: {e}")),
        Ok(a) => Err(format!("not kept on the node: {}", a.error_text())),
        Err(e) => Err(format!("not kept on the node: {}", e.message)),
    }
}

/// What the filed issue says of what went with it: where the picture is
/// kept (`picture`, its path on the project's node or why there is none)
/// and what the window showed.
fn evidence_text(evidence: &Evidence, no_picture: Option<&String>) -> String {
    let state = &evidence.state;
    let or = |text: &str, none: &str| {
        if text.is_empty() {
            none.to_string()
        } else {
            text.to_string()
        }
    };
    let mut lines = vec!["Filed from Ahjo Swarm's report.".to_string()];
    lines.extend(no_picture.map(|why| format!("Screenshot: {why}")));
    lines.push(format!(
        "App: ahjo-swarm {}",
        or(state.app_build, "(build unknown)")
    ));
    lines.push(format!(
        "Node: {} at {}, build {}",
        or(&state.node_id, "(not connected)"),
        state.node_url,
        or(&state.node_build, "unknown")
    ));
    lines.push(format!(
        "Window: {}×{} at scale {}",
        state.width.round(),
        state.height.round(),
        state.scale
    ));
    lines.push(format!("Page: {}", state.page.unwrap_or("(none)")));
    lines.push(match &state.panel {
        Some(panel) if state.panel_is_open => format!("Panel: {panel} (open)"),
        Some(panel) => format!("Panel: closed (last showed {panel})"),
        None => "Panel: closed".into(),
    });
    lines.push(format!(
        "Left column: {}",
        if state.side_is_open {
            "open"
        } else {
            "put away"
        }
    ));
    lines.push(if state.surfaces.is_empty() {
        "Popups and layers: none".into()
    } else {
        format!("Popups and layers: {}", state.surfaces.join(", "))
    });
    match &evidence.focused {
        None => lines.push("Focused session: none".into()),
        Some(_) if let Some(why) = evidence.why_focused_left_out => {
            lines.push(format!("Focused session: left out, {why}"))
        }
        Some(focused) => {
            let user = if focused.user.is_empty() {
                String::new()
            } else {
                format!(", user {}", focused.user)
            };
            lines.push(format!(
                "Focused session: {} on node {}{user}",
                focused.name, focused.node
            ));
            match &evidence.screen {
                Some(Ok(text)) => {
                    let text = text.trim_end();
                    // A fence longer than any run of backticks in the screen.
                    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
                    let fence = "`".repeat(longest.max(2) + 1);
                    lines.push(format!(
                        "Its screen, up to {SESSION_LINES} newest lines:\n{fence}text\n{text}\n{fence}"
                    ));
                }
                Some(Err(why)) => lines.push(format!("Its screen was not read: {why}")),
                None => lines.push("Its screen was still being read.".into()),
            }
        }
    }
    lines.join("\n")
}

impl Render for Report {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.refocus) {
            field::focus(&self.field, window, cx);
        }
        if std::mem::take(&mut self.choose) && !self.choosing {
            self.start_choosing(window, cx);
        }
        let t = theme(cx).clone();
        // Where it goes, in one quiet line: a click lists the projects.
        let goes = match (&self.selected, self.filing) {
            (_, true) => "Filing…".to_string(),
            (Some(project), _) => match &self.guessed_from {
                Some(title) => {
                    let title: String = title.chars().take(40).collect();
                    format!("To {}, from {title}", self.shown(project))
                }
                None => format!("To {}", self.shown(project)),
            },
            (None, _) => "Choose where it goes".to_string(),
        };
        let projects = self.choosing.then(|| self.project_list(&t, cx));
        // In the shell's card, which draws its frame and close control.
        div().child(
            div()
                .id("report-box")
                .debug_selector(|| "report-box".into())
                // Escape puts the list away before it closes the report.
                // The layer leaves Escape to it; on the frozen screen it
                // comes here before the screen's.
                .on_key_down(cx.listener(|r, e: &gpui::KeyDownEvent, window, cx| {
                    let k = &e.keystroke.modifiers;
                    if e.keystroke.key != "escape" || k.control || k.alt || k.shift {
                        return;
                    }
                    cx.stop_propagation();
                    if r.choosing {
                        r.stop_choosing(window, cx);
                    } else {
                        r.close(cx);
                    }
                }))
                .w(px(CARD_W))
                .p(px(SPACE_4XL))
                .font_family(FAMILY)
                .flex()
                .flex_col()
                .gap(px(SPACE_XL))
                .when_some(self.about.clone(), |d, about| {
                    d.child(
                        div()
                            .debug_selector(|| "report-about".into())
                            .text_color(t.text2)
                            .whitespace_normal()
                            .child(about.what),
                    )
                })
                .child(
                    div()
                        .debug_selector(|| "report-field".into())
                        .child(self.field.clone()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(SPACE_XS))
                        .when_some(self.selected.as_ref(), |d, p| {
                            let to = format!("report-goes-to-{}", p.name);
                            d.debug_selector(move || to)
                        })
                        .child(
                            kit::button(&t, "report-goes", goes, Kind::Quiet)
                                .debug_selector(|| "report-goes".into())
                                .on_click(cx.listener(|r, _, window, cx| {
                                    if r.choosing {
                                        r.stop_choosing(window, cx);
                                    } else {
                                        r.start_choosing(window, cx);
                                    }
                                })),
                        )
                        .child(kit::note(
                            &t,
                            if self.evidence.is_none() {
                                "Text only · Enter files"
                            } else {
                                "Enter files"
                            },
                            None,
                        )),
                )
                .children(projects)
                .when_some(self.error.clone(), |d, error| {
                    d.child(kit::note(&t, error, Some(t.error)))
                }),
        )
    }
}

impl Report {
    /// The projects to file in, as the Issues page lists them when you
    /// choose one there: a search, then each project by name with its
    /// open work, most first.
    fn project_list(&self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let rows = self
            .lit
            .rows(
                "report-pick",
                cx,
                cx.listener(|r, pick: &Pick<Choice>, window, cx| match pick {
                    Pick::Point(choice) => {
                        if r.lit.point(*choice) {
                            cx.notify();
                        }
                    }
                    Pick::Take(choice) => r.take(*choice, window, cx),
                    Pick::Act(_) => {}
                }),
            )
            .keeps(&self.search.read(cx).focus_handle(cx));
        let mut list = div().flex().flex_col();
        for choice in self.choices(cx) {
            let project = choice.and_then(|i| self.projects.get(i));
            let (label, meta, colour) = match project {
                None => continue,
                Some(p) if p.error.is_some() => (self.shown(p), "not read".into(), Some(t.error)),
                Some(p) => (self.shown(p), p.open.to_string(), None),
            };
            let chosen = project == self.selected.as_ref();
            let selector = format!("report-pick-{label}");
            let why = project.and_then(|p| p.error.clone());
            list = list.child(
                pane::pick_row(t, &rows, choice)
                    .debug_selector(move || selector)
                    .child(pane::cell(label).when(chosen, |d| d.font_weight(FontWeight::SEMIBOLD)))
                    .child(pane::meta(t, meta, colour))
                    .when_some(why, |d, why| d.tooltip(kit::tip(why))),
            );
        }
        div()
            .debug_selector(|| "report-pick".into())
            .flex()
            .flex_col()
            .gap(px(SPACE_XS))
            .child(self.search.clone())
            .child(rows.scroll().max_h(px(PICK_MAX_H)).child(list))
    }
}

impl Issue {
    /// Opens the report over what shows, `about` what another page asked
    /// it to be about, if one did.
    pub(crate) fn open_report(
        &mut self,
        about: Option<About>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let on_screen = self
            .report
            .as_ref()
            .is_some_and(|r| r.read(cx).layer.is_some());
        if self.host.is_open(LAYER, cx) || on_screen {
            return;
        }
        let report = self
            .report
            .get_or_insert_with(|| cx.new(|cx| Report::new(self.host.clone(), window, cx)))
            .clone();
        // Before the report draws: the monitor as he saw it where the app
        // can read the screen, else its own window.
        let (picture, bounds, windows) = match self.host.capture_screen(cx) {
            Ok(screen) => (Ok(screen.picture), screen.bounds, screen.windows),
            Err(e) => {
                if e.code != "capture_unsupported" {
                    log::warn!("the report stands on the window: {}", e.message);
                }
                (
                    self.host.capture(window, cx).map_err(|e| e.message),
                    window.bounds(),
                    Vec::new(),
                )
            }
        };
        let state = self.host.window_state(window, cx);
        report.update(cx, |report, cx| {
            report.about = about;
            report.open(picture, state, cx)
        });
        let focus = report.read(cx).field.read(cx).focus_handle(cx);
        // On the frozen window, where the user points at what it is about
        // (ADR 0008); without a picture, over the page as before.
        if let Some(Ok(picture)) = report.read(cx).evidence.as_ref().map(|e| e.picture.clone()) {
            match pin_layer::open(bounds, &picture, windows, cx) {
                Ok(layer) => {
                    let view = report.clone().into();
                    layer.update(cx, |l, cx| l.set_report(view, focus.clone(), cx));
                    let watcher = report.clone();
                    cx.subscribe(&layer, move |_, _, event: &PinLayerEvent, cx| {
                        watcher.update(cx, |report, cx| {
                            match event {
                                PinLayerEvent::Left => report.layer = None,
                                PinLayerEvent::Marked => report.guess(cx),
                                PinLayerEvent::WithoutScreenshot => {
                                    report.evidence = None;
                                    report.guess(cx);
                                }
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                    report.update(cx, |r, _| r.layer = Some(layer));
                    return;
                }
                Err(e) => log::warn!("the report opens over the page: {}", e.message),
            }
        }
        let opener = window.focused(cx);
        self.host.layer(
            Layer::new(LAYER, report)
                .card()
                .keeps_escape()
                .focus(focus.clone())
                .on_dismiss(move |window, cx| {
                    if let Some(opener) = &opener {
                        window.focus(opener, cx);
                    }
                }),
            cx,
        );
        window.focus(&focus, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(name: &str) -> Project {
        Project {
            node: NodeId("n".into()),
            name: name.into(),
            label: crate::store::issue::label(name, &[]),
            open: 0,
            error: None,
        }
    }

    #[test]
    fn a_project_is_guessed_only_when_one_is_named_in_the_window() {
        let projects = [
            project("/srv/games/korpi"),
            project("/srv/ahjo"),
            project("/srv/keepsake-book-studio"),
        ];
        let named = |shown: &str| guessed(&projects, shown).map(|p| p.name);
        assert_eq!(
            named("Korpi - Google Chrome chrome.exe").as_deref(),
            Some("/srv/games/korpi")
        );
        assert_eq!(
            named("Keepsake Book Studio – proof").as_deref(),
            Some("/srv/keepsake-book-studio")
        );
        // Part of a word names nothing, and two projects named leave it open.
        assert_eq!(named("Korpimaa.txt - Notepad"), None);
        assert_eq!(named("korpi and ahjo side by side"), None);
    }

    #[test]
    fn a_page_names_its_project_by_its_whole_name() {
        let projects = [
            project("/srv/landmass-host"),
            project("/srv/host"),
            project("/srv/games/korpi"),
        ];
        let named = |name: &str| named(&projects, name, None).map(|p| p.name);
        assert_eq!(
            named("landmass-host").as_deref(),
            Some("/srv/landmass-host")
        );
        assert_eq!(named("Korpi").as_deref(), Some("/srv/games/korpi"));
        // A name is a whole name: part of one names nothing.
        assert_eq!(named("landmass"), None);
        assert_eq!(named(""), None);
    }

    #[test]
    fn a_name_on_two_nodes_is_the_named_nodes() {
        let on = |node: &str| Project {
            node: NodeId(node.into()),
            ..project("/srv/landmass-host")
        };
        let projects = [on("a"), on("b")];
        let b = NodeId("b".into());
        assert!(
            named(&projects, "landmass-host", None).is_none(),
            "in doubt"
        );
        let chosen = named(&projects, "landmass-host", Some(&b)).map(|p| p.node);
        assert_eq!(chosen, Some(b.clone()));
        // Until the named node's list lands, no other node's takes it.
        assert!(named(&projects[..1], "landmass-host", Some(&b)).is_none());
    }

    #[test]
    fn a_close_up_keeps_the_pin_in_sight_and_stays_inside_the_picture() {
        let whole = Picture {
            rgba: (0..800u32 * 600)
                .flat_map(|i| [(i % 800 / 4) as u8, (i / 800 / 4) as u8, 0, 255])
                .collect(),
            width: 800,
            height: 600,
        };
        // A spot in the corner: the least size, pushed inside.
        let corner = close_up(&whole, (790, 590, 0, 0));
        assert_eq!((corner.width, corner.height), (640, 480));
        assert_eq!(corner.rgba.len(), 640 * 480 * 4);
        assert_eq!(corner.rgba[..2], [(160 / 4) as u8, (120 / 4) as u8]);
        // An area larger than the least size comes whole, with room.
        let area = close_up(&whole, (40, 40, 700, 500));
        assert_eq!((area.width, area.height), (800, 600));
        // A picture smaller than the least size comes as it is.
        let small = Picture {
            rgba: vec![7; 4 * 3 * 4],
            width: 4,
            height: 3,
        };
        assert_eq!(close_up(&small, (1, 1, 0, 0)).rgba.len(), 4 * 3 * 4);
    }
}
