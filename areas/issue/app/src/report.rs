//! A quick report over whichever page the user is using. What the
//! window showed as it opened goes with it ([`evidence`]): a picture of
//! the window taken before the report drew, the builds, the page, panel
//! and open surfaces, and the sessions whose words the window drew, so
//! whoever takes the issue up needs to ask nothing. No conversation's text
//! is ever read for it. The user decides what goes: only the areas he
//! marks, the whole picture, or his words alone; the screen lights it and
//! the button that sends it names it ([`Sends`], ADR 0008).
//! The user chooses the type of issue it becomes, a task unless changed.
//! The node keeps the report whole in a folder of its own
//! (`report_create`) and files it in a project at once, so its lead reads
//! it: the one guessed from the pinned window, or the one the user picks;
//! with none, filing lists the projects first (ADR 0008). Another page may ask for one (`Ask::Report`), about
//! a thing it shows: its words go with the report, and the project it
//! names is the one guessed.
use crate::{Issue, tokens::*};
use ahjo_app_kit::Host;
use ahjo_app_kit::ask::Ask;
use ahjo_app_kit::capture::Picture;
use ahjo_app_kit::frame::{self, Layer, Status};
use ahjo_app_kit::host::{Request, WindowState};
use ahjo_app_kit::pin_layer::{self, Mark, PinLayer, PinLayerEvent, Sends};
use ahjo_app_kit::theme::Theme;
use ahjo_app_kit::theme::{FAMILY, theme};
use ahjo_app_kit::widgets::cursor::Step;
use ahjo_app_kit::widgets::field::{self, FieldEvent, TextField};
use ahjo_app_kit::widgets::kit::{self, Kind};
use ahjo_app_kit::widgets::pane;
use ahjo_app_kit::widgets::pick::{Highlight, Pick};
use ahjo_core::NodeId;
use ahjo_issue_contract::commands::{EditIssue, FileReport, IssueKind, ListIssues, Report as Kept};
use ahjo_terminals_contract::drawn::{Drawn, SeatsDrawn, SessionsDrawn, Showing};
use gpui::{
    App, AppContext, ClipboardItem, Context, Div, Entity, FocusHandle, Focusable, FontWeight,
    Image, ImageFormat, Render, SharedString, Stateful, Window, div, prelude::*, px,
};
use std::sync::Arc;
use std::time::Duration;

const LAYER: &str = "report";
/// The types of issue a report can become, the one it opens on first.
const KINDS: [IssueKind; 4] = [
    IssueKind::Task,
    IssueKind::Bug,
    IssueKind::Feature,
    IssueKind::Chore,
];
/// How long the picture may take to be written on the node.
const DROP_WITHIN: Duration = Duration::from_secs(60);
/// What a spot's close picture shows, in the screenshot's pixels.
const CLOSE: (u32, u32) = (640, 480);
/// How many small pictures of what was sent the status line shows.
const SHOWN: usize = 3;

/// What a report attaches, gathered silently as it opened.
#[derive(Clone)]
struct Evidence {
    state: WindowState,
    /// The window before the report drew, or why there is none.
    picture: Result<Arc<Picture>, String>,
    /// What the picture is of, as the buttons name it: "screen".
    whole: &'static str,
    /// The sessions whose words the window drew.
    sessions: Vec<Drawn>,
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
    drawn: Option<Entity<SessionsDrawn>>,
    seats: Option<Entity<SeatsDrawn>>,
    /// Counts the reports opened: an answer to an earlier one's question is
    /// not taken for this one's.
    opened: u64,
    /// The user put it away, filed or not.
    away: bool,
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
    /// Has the keyboard while it is sent, when nothing in it changes.
    still: FocusHandle,
    /// Filing was asked for with no project: the list opens when next
    /// drawn, where the search can take the keyboard.
    choose: bool,
    /// The type of issue it becomes.
    kind: IssueKind,
    search: Entity<TextField>,
    lit: Highlight<Choice>,
    /// The user picked where it goes: no guess replaces that.
    picked: bool,
    /// The title of the window the project was guessed from.
    guessed_from: Option<String>,
    pending_projects: usize,
    /// What can go with the report, of which [`Report::sends`] goes.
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
        let drawn = host.model::<SessionsDrawn>(cx);
        let seats = host.model::<SeatsDrawn>(cx);
        Self {
            search,
            kind: KINDS[0],
            lit: Highlight::new(),
            host,
            field,
            drawn,
            seats,
            opened: 0,
            away: false,
            projects: Vec::new(),
            selected: None,
            choosing: false,
            picked: false,
            guessed_from: None,
            pending_projects: 0,
            submitted: false,
            refocus: false,
            still: cx.focus_handle(),
            choose: false,
            evidence: None,
            layer: None,
            error: None,
            filing: false,
            about: None,
        }
    }

    /// A new report, with nothing of one put away unfiled: its words would
    /// go with a picture they are not about (ahjo-35lo).
    fn open(
        &mut self,
        picture: Result<Picture, String>,
        whole: &'static str,
        state: WindowState,
        cx: &mut Context<Self>,
    ) {
        self.opened += 1;
        self.filing = false;
        self.away = false;
        self.field.update(cx, |field, cx| field.set("", false, cx));
        let areas = (self.drawn.as_ref().map(|drawn| drawn.read(cx)).into_iter())
            .chain(self.seats.as_ref().map(|seats| &seats.read(cx).0));
        let mut sessions: Vec<Drawn> = Vec::new();
        for area in areas {
            let shown = area.shown(Showing {
                page: state.page,
                left_column: state.side_is_open,
                layers: &state.surfaces,
                panel: if state.panel_is_open {
                    &state.panel
                } else {
                    &[]
                },
            });
            // A session both pages draw is named once.
            let new = |s: &Drawn| {
                !sessions
                    .iter()
                    .any(|d| d.node == s.node && d.name == s.name)
            };
            let new: Vec<Drawn> = shown.into_iter().filter(new).collect();
            sessions.extend(new);
        }
        self.evidence = Some(Evidence {
            state,
            picture: picture.map(Arc::new),
            whole,
            sessions,
        });
        self.error = None;
        self.kind = KINDS[0];
        self.projects.clear();
        self.selected = None;
        self.choosing = false;
        self.submitted = false;
        self.picked = false;
        self.guessed_from = None;
        let nodes = self.host.nodes(cx);
        self.pending_projects = nodes.len();
        let opened = self.opened;
        for node in nodes {
            let task = self.host.call(node.id.clone(), ListIssues::default(), cx);
            cx.spawn(async move |this, cx| {
                let result = task.await;
                let _ = this.update(cx, |report, cx| {
                    if report.opened != opened {
                        return;
                    }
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

    /// What goes as it stands; `None` while the user has not chosen. Over
    /// the page there is nothing to mark, and all of it goes.
    fn sends(&self, cx: &App) -> Option<Sends> {
        match &self.layer {
            Some(layer) => layer.read(cx).sends(),
            None => Some(Sends::Whole),
        }
    }

    /// What each pin on the frozen screen marks, in the screenshot's
    /// pixels, and the window it stands on: none while the report is not
    /// on one. When only areas go no window is named, as its title stands
    /// outside them.
    fn pins(&self, cx: &App) -> Vec<String> {
        let Some(layer) = &self.layer else {
            return Vec::new();
        };
        let layer = layer.read(cx);
        let whole = layer.sends() == Some(Sends::Whole);
        layer
            .marks()
            .iter()
            .enumerate()
            .map(|(i, mark)| {
                let on = layer
                    .window_at(mark.centre())
                    .filter(|_| whole)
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

    /// Says on the status line how a report no longer open failed, and offers
    /// its words, which its box no longer holds.
    fn not_filed(&self, said: String, words: String, cx: &mut Context<Self>) {
        let status = Status::failure(said);
        let status = status.action("Copy its text", move |_, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(words.clone()));
        });
        self.host.report(status, cx);
    }

    /// The user's words, with what the report is about under them.
    fn words(&self, cx: &App) -> String {
        let text = self.field.read(cx).text.trim().to_owned();
        match &self.about {
            Some(about) if text.is_empty() => format!("About: {}", about.what),
            Some(about) => format!("{text}\n\nAbout: {}", about.what),
            None => text,
        }
    }

    /// Puts the report away: the frozen screen it stands on, or its layer.
    fn close(&mut self, cx: &mut Context<Self>) {
        self.away = true;
        match self.layer.take() {
            Some(layer) => pin_layer::close(&layer, cx),
            None => self.host.close_layer(LAYER, cx),
        }
    }

    fn file(&mut self, cx: &mut Context<Self>) {
        let Some(sends) = self.sends(cx).filter(|_| !self.filing) else {
            return;
        };
        // A report goes to a project, whose lead reads it: with none
        // chosen, the user chooses first (ADR 0008).
        let Some(project) = self.selected.clone() else {
            self.choose = true;
            cx.notify();
            return;
        };
        let node = project.node.clone();
        let text = self.words(cx);
        let evidence = self.evidence.clone().filter(|_| sends != Sends::Note);
        let mut pins = self.pins(cx);
        let kind = self.kind;
        let (marks, scale) = (self.layer.as_ref()).map_or((Vec::new(), gpui::point(1., 1.)), |l| {
            let layer = l.read(cx);
            (layer.marks().to_vec(), layer.scale())
        });
        self.filing = true;
        self.error = None;
        let (opened, words) = (self.opened, text.clone());
        if let Some(layer) = &self.layer {
            layer.update(cx, |l, cx| l.set_carrying(true, cx));
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (mut picture, mut attached, mut crops) = (None, String::new(), Vec::new());
            // The pictures he chose to send that did not reach the node.
            let mut lost = Vec::new();
            // Small ones of those that did.
            let mut sent = Vec::new();
            let mut areas = 0;
            if let Some(evidence) = evidence {
                let areas_only = matches!(sends, Sends::Areas(_));
                let kept = match &evidence.picture {
                    Err(why) => Err(format!("not taken: {why}")),
                    Ok(_) if areas_only => Err("not sent, only what was marked on it".into()),
                    Ok(whole) => {
                        let kept = keep_picture(&this, &node, whole, cx).await;
                        sent.extend(kept.is_ok().then(|| small(whole)).flatten());
                        lost.extend(
                            kept.as_ref()
                                .err()
                                .map(|why| format!("the screenshot {why}")),
                        );
                        kept
                    }
                };
                // Session names go only with a picture he saw them on.
                let names = !areas_only && evidence.picture.is_ok();
                attached = evidence_text(&evidence, kept.as_ref().err(), names);
                picture = kept.ok();
                if let Ok(whole) = &evidence.picture
                    && (picture.is_some() || areas_only)
                {
                    let mut kept = Vec::new();
                    for close in close_pictures(whole, &marks, scale) {
                        kept.push(match close {
                            Some(close) => {
                                let close = Arc::new(close);
                                let one = keep_picture(&this, &node, &close, cx).await;
                                if areas_only && one.is_ok() {
                                    areas += 1;
                                    if sent.len() < SHOWN {
                                        sent.extend(small(&close));
                                    }
                                }
                                Some(one)
                            }
                            None => None,
                        });
                    }
                    let (paths, not_kept) = name_pictures(&mut pins, kept);
                    crops = paths;
                    lost.extend(not_kept);
                }
            }
            let request = FileReport {
                text,
                pins,
                evidence: attached,
                picture,
                crops,
                project: Some(project.name.clone()),
                kind: Some(kind),
            };
            let Some((result, untyped)) = send(&this, &node, request, kind, cx).await else {
                return;
            };
            let _ = this.update(cx, |report, cx| {
                // Another report may have been opened since.
                let is_this = report.opened == opened;
                if is_this {
                    report.filing = false;
                }
                match result {
                    Ok(kept) => {
                        if is_this {
                            report
                                .field
                                .update(cx, |field, cx| field.set("", false, cx));
                            report.close(cx);
                        }
                        // The pictures shown are not all that went.
                        let more = (areas > SHOWN).then(|| format!("{areas} areas sent"));
                        let and = |said: String| -> String {
                            std::iter::once(said)
                                .chain(more)
                                .chain(lost)
                                .collect::<Vec<_>>()
                                .join(", ")
                        };
                        let status = match kept.reference {
                            Some(reference) => {
                                let id = reference
                                    .rsplit('#')
                                    .next()
                                    .unwrap_or(&reference)
                                    .to_owned();
                                let host = report.host.clone();
                                let said = match &untyped {
                                    Some(why) => {
                                        format!("Filed {id}, its type not set: {why}")
                                    }
                                    None => format!("Filed {id}"),
                                };
                                Status::new(and(said)).action("Show", move |_, cx| {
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
                            None => Status::new(and("Report kept, not filed".into())),
                        };
                        report.host.report(status.pictures(sent), cx);
                    }
                    Err(error) if is_this && !report.away => {
                        report.error = Some(error.message);
                        report.refocus = true;
                        if let Some(layer) = &report.layer {
                            layer.update(cx, |l, cx| l.set_carrying(false, cx));
                        }
                    }
                    Err(error) => {
                        let what = if error.code == ahjo_issue_contract::CHANGE_UNKNOWN {
                            "Report may not have been filed"
                        } else {
                            "Report not filed"
                        };
                        report.not_filed(format!("{what}: {}", error.message), words, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// Files `request` on `node`: its answer, and why the issue did not get
/// its type, if it did not. A node from before the choice refuses the type
/// before it keeps anything, so the report goes again with the type in its
/// text, all a GitHub issue can hold, and the issue gets its type after. `None` when the report is gone.
async fn send(
    this: &gpui::WeakEntity<Report>,
    node: &NodeId,
    mut request: FileReport,
    kind: IssueKind,
    cx: &mut gpui::AsyncApp,
) -> Option<(Result<Kept, ahjo_core::Error>, Option<String>)> {
    let call = |request: FileReport, cx: &mut gpui::AsyncApp| {
        this.update(cx, |r, cx| r.host.call(node.clone(), request, cx))
    };
    let result = call(request.clone(), cx).ok()?.await;
    if !result.as_ref().is_err_and(refuses_type) {
        return Some((result, None));
    }
    request.kind = None;
    request.evidence = format!("{}\n\nType: {}", request.evidence, kind.as_str());
    let result = call(request, cx).ok()?.await;
    let Some(reference) = result.as_ref().ok().and_then(|k| k.reference.clone()) else {
        return Some((result, None));
    };
    let edit = EditIssue {
        reference,
        kind: Some(kind.as_str().into()),
        ..Default::default()
    };
    let edited = this
        .update(cx, |r, cx| r.host.call(node.clone(), edit, cx))
        .ok()?
        .await;
    Some((result, edited.err().map(|e| e.message)))
}

/// Whether a node refused a report only because it does not know its type.
fn refuses_type(error: &ahjo_core::Error) -> bool {
    error.code == "invalid_argument" && error.message.starts_with("unknown arguments: type;")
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

/// A small picture of `sent`, as the status line shows it.
fn small(sent: &Picture) -> Option<Arc<Image>> {
    let png = sent.small(frame::PICTURE_PIXELS).png();
    match png {
        Ok(png) => Some(Arc::new(Image::from_bytes(ImageFormat::Png, png))),
        Err(e) => {
            log::warn!("no small picture of what was sent: {}", e.message);
            None
        }
    }
}

/// The picture that goes for each of `marks`, if one does: an area's own,
/// and a spot's surroundings beside the whole picture.
fn close_pictures(
    whole: &Picture,
    marks: &[Mark],
    scale: gpui::Point<f32>,
) -> Vec<Option<Picture>> {
    (marks.iter())
        .map(|mark| match (mark, mark.in_picture(scale)) {
            (Mark::Area(_), area) => part(whole, area),
            (Mark::Spot(_), (x, y, _, _)) => close_up(whole, x, y),
        })
        .collect()
}

/// Ends each pin's line with which picture is its own, by what became of
/// the one that goes for it: not every pin has one, and the node only counts
/// them. Answers the paths of those kept, in order, and what to say of
/// those that were not.
fn name_pictures(
    pins: &mut [String],
    kept: Vec<Option<Result<String, String>>>,
) -> (Vec<String>, Vec<String>) {
    let (mut paths, mut lost) = (Vec::new(), Vec::new());
    for (i, (line, kept)) in pins.iter_mut().zip(kept).enumerate() {
        match kept {
            None => line.push_str(", no picture"),
            Some(Ok(path)) => {
                paths.push(path);
                let n = paths.len();
                line.push_str(&format!(", picture {n} (pin-{n}.png)"));
            }
            Some(Err(why)) => {
                line.push_str(&format!(", its picture {why}"));
                lost.push(format!("pin {}'s picture {why}", i + 1));
            }
        }
    }
    (paths, lost)
}

/// The words of the button that sends the report, which say what goes, and
/// its name for tests. `whole` is what the picture is of, when there is one.
fn send_words(whole: Option<&str>, sends: Sends) -> (&'static str, String) {
    match (whole, sends) {
        (_, Sends::Note) => ("report-sends-note", "Send only the note".into()),
        (None, _) => ("report-sends-none", "Send without a picture".into()),
        (_, Sends::Areas(1)) => ("report-sends-areas", "Send this area".into()),
        (_, Sends::Areas(n)) => ("report-sends-areas", format!("Send these {n} areas")),
        (Some(whole), Sends::Whole) => ("report-sends-whole", format!("Send the whole {whole}")),
    }
}

/// The part of `whole` around the spot at `(x, y)` in its pixels, the spot
/// in the middle: [`CLOSE`] wide and high, kept inside the picture.
fn close_up(whole: &Picture, x: u32, y: u32) -> Option<Picture> {
    let span = |at: u32, long: u32, most: u32| {
        let long = long.min(most);
        (at.saturating_sub(long / 2).min(most - long), long)
    };
    let (left, width) = span(x, CLOSE.0, whole.width);
    let (top, height) = span(y, CLOSE.1, whole.height);
    part(whole, (left, top, width, height))
}

/// `whole` cut to `(x, y, width, height)`, what of it is inside the
/// picture; `None` when nothing is.
fn part(whole: &Picture, (x, y, width, height): (u32, u32, u32, u32)) -> Option<Picture> {
    let (right, bottom) = ((x + width).min(whole.width), (y + height).min(whole.height));
    if x >= right || y >= bottom {
        return None;
    }
    let mut rgba = Vec::with_capacity(((right - x) * (bottom - y) * 4) as usize);
    for row in y..bottom {
        let at = |column: u32| ((row * whole.width + column) * 4) as usize;
        rgba.extend_from_slice(&whole.rgba[at(x)..at(right)]);
    }
    Some(Picture {
        rgba,
        width: right - x,
        height: bottom - y,
    })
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
/// and what the window showed. It names the sessions only with `names`:
/// one may stand outside what the user marked, or saw.
fn evidence_text(evidence: &Evidence, no_picture: Option<&String>, names: bool) -> String {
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
    let panel = state.panel.join(", ");
    lines.push(match state.panel_is_open {
        _ if panel.is_empty() => "Panel: closed".into(),
        true => format!("Panel: {panel} (open)"),
        false => format!("Panel: closed (last showed {panel})"),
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
    if !names {
        return lines.join("\n");
    }
    // Which session had the keyboard says nothing of what the report is
    // about; which ones he saw may.
    let sessions: Vec<String> = (evidence.sessions.iter())
        .map(|s| format!("{} on node {}", s.name, s.node))
        .collect();
    lines.push(match sessions.is_empty() {
        true => "Sessions in the window: none".into(),
        false => format!("Sessions in the window: {}", sessions.join(", ")),
    });
    lines.join("\n")
}

impl Render for Report {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.refocus) {
            field::focus(&self.field, window, cx);
        }
        // What goes was read when it was sent: nothing here changes until
        // the node answers. Escape still puts it away.
        let sending = self.filing;
        if sending && !self.still.is_focused(window) {
            window.focus(&self.still, cx);
        }
        if std::mem::take(&mut self.choose) && !self.choosing {
            self.start_choosing(window, cx);
        }
        let t = theme(cx).clone();
        // Where it goes, in one quiet line: a click lists the projects.
        let goes = match &self.selected {
            Some(project) => format!("To {}", self.shown(project)),
            None => "Choose where it goes".to_string(),
        };
        let from = self.selected.as_ref().and(self.guessed_from.clone());
        let projects = self.choosing.then(|| self.project_list(&t, cx));
        // In the shell's card, which draws its frame and close control.
        div().child(
            div()
                .id("report-box")
                .debug_selector(|| "report-box".into())
                .track_focus(&self.still)
                .relative()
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
                .child(self.kinds(&t, cx))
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
                                .when_some(from, |d, title| {
                                    d.tooltip(kit::tip(format!("Taken from {title}")))
                                })
                                .on_click(cx.listener(|r, _, window, cx| {
                                    if r.choosing {
                                        r.stop_choosing(window, cx);
                                    } else {
                                        r.start_choosing(window, cx);
                                    }
                                })),
                        )
                        .child(self.send_button(&t, cx)),
                )
                .children(projects)
                .when_some(self.error.clone(), |d, error| {
                    d.child(kit::note(&t, error, Some(t.error)))
                })
                .when(sending, |d| d.child(div().absolute().inset_0().occlude())),
        )
    }
}

impl Report {
    /// The button that sends it, which names what goes.
    fn send_button(&self, t: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let evidence = self.evidence.as_ref().filter(|e| e.picture.is_ok());
        let sends = self.sends(cx).unwrap_or(Sends::Note);
        let (selector, words) = send_words(evidence.map(|e| e.whole), sends);
        let words = match self.filing {
            true => "Sending…".into(),
            false => words,
        };
        kit::button(t, "report-send", words, Kind::Primary)
            .debug_selector(move || selector.into())
            .tooltip(kit::tip("Enter"))
            .on_click(cx.listener(|r, _, _, cx| r.file(cx)))
    }

    /// The types of issue as a choice, the one it becomes filled. The
    /// keyboard goes back to the text, or the search while that shows.
    fn kinds(&self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let mut row = div()
            .debug_selector(|| "report-kinds".into())
            .flex()
            .items_center()
            .gap(px(SPACE_XS));
        for kind in KINDS {
            let (word, means) = crate::words::kind(kind.as_str());
            let chosen = kind == self.kind;
            let selector = format!("report-kind-{word}");
            let mut name = word;
            name[..1].make_ascii_uppercase();
            row = row.child(
                kit::option(t, SharedString::from(selector.clone()), name, chosen)
                    .debug_selector(move || selector)
                    .when_some(means, |d, means| d.tooltip(kit::tip(means)))
                    .on_click(cx.listener(move |r, _, window, cx| {
                        r.kind = kind;
                        let typed = if r.choosing { &r.search } else { &r.field };
                        field::focus(typed, window, cx);
                        cx.notify();
                    })),
            );
        }
        row
    }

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
        let (picture, whole, bounds, display, windows) = match self.host.capture_screen(cx) {
            Ok(screen) => (
                Ok(screen.picture),
                "screen",
                screen.bounds,
                screen.display,
                screen.windows,
            ),
            Err(e) => {
                if e.code != "capture_unsupported" {
                    log::warn!("the report stands on the window: {}", e.message);
                }
                (
                    self.host.capture(window, cx).map_err(|e| e.message),
                    "window",
                    window.bounds(),
                    window.display(cx).map(|d| d.id()),
                    Vec::new(),
                )
            }
        };
        let state = self.host.window_state(window, cx);
        report.update(cx, |report, cx| {
            report.about = about;
            report.open(picture, whole, state, cx)
        });
        let focus = report.read(cx).field.read(cx).focus_handle(cx);
        // On the frozen window, where the user points at what it is about
        // (ADR 0008); without a picture, over the page as before.
        if let Some(Ok(picture)) = report.read(cx).evidence.as_ref().map(|e| e.picture.clone()) {
            match pin_layer::open(bounds, display, &picture, whole, windows, cx) {
                Ok(layer) => {
                    let view = report.clone().into();
                    layer.update(cx, |l, cx| l.set_report(view, focus.clone(), cx));
                    let watcher = report.clone();
                    let opened = report.read(cx).opened;
                    cx.subscribe(&layer, move |_, _, event: &PinLayerEvent, cx| {
                        watcher.update(cx, |report, cx| {
                            // A frozen window goes a while after its report
                            // is put away: another may be open by then.
                            if report.opened != opened {
                                return;
                            }
                            match event {
                                PinLayerEvent::Left => {
                                    report.layer = None;
                                    report.away = true;
                                }
                                PinLayerEvent::Marked => report.guess(cx),
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                    report.update(cx, |r, _| r.layer = Some(layer));
                    return;
                }
                Err(e) => {
                    log::warn!("the report opens over the page: {}", e.message);
                    // Nobody has seen this picture, so it does not go.
                    report.update(cx, |r, _| {
                        if let Some(evidence) = &mut r.evidence {
                            evidence.picture = Err(format!("it could not be shown: {}", e.message));
                        }
                    });
                }
            }
        }
        let opener = window.focused(cx);
        let put_away = report.downgrade();
        self.host.layer(
            Layer::new(LAYER, report)
                .card()
                .keeps_escape()
                .focus(focus.clone())
                .on_dismiss(move |window, cx| {
                    let _ = put_away.update(cx, |r, _| r.away = true);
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

    /// A picture whose every pixel holds its own column and row.
    fn numbered(width: u32, height: u32) -> Picture {
        let rgba = (0..height)
            .flat_map(|y| (0..width).flat_map(move |x| [x as u8, y as u8, 0, 255]))
            .collect();
        Picture {
            rgba,
            width,
            height,
        }
    }

    fn area(x: f32, y: f32, w: f32, h: f32) -> Mark {
        Mark::Area(gpui::Bounds::new(
            gpui::point(px(x), px(y)),
            gpui::size(px(w), px(h)),
        ))
    }

    fn even(scale: f32) -> gpui::Point<f32> {
        gpui::point(scale, scale)
    }

    /// The first and last pixel of a picture [`part`] cut from [`numbered`].
    fn corners(p: &Picture) -> [(u8, u8); 2] {
        assert_eq!(p.rgba.len() as u32, p.width * p.height * 4);
        let last = p.rgba.len() - 4;
        [(p.rgba[0], p.rgba[1]), (p.rgba[last], p.rgba[last + 1])]
    }

    #[test]
    fn a_marked_area_is_cut_to_its_edges() {
        let whole = numbered(200, 100);
        let spot = Mark::Spot(gpui::point(px(5.), px(5.)));
        let close = close_pictures(&whole, &[area(10., 20., 30., 40.)], even(1.));
        let cut = close[0].as_ref().unwrap();
        assert_eq!((cut.width, cut.height), (30, 40));
        assert_eq!(corners(cut), [(10, 20), (39, 59)]);
        assert!(close_pictures(&whole, &[spot], even(1.))[0].is_some());
        assert!(close_pictures(&whole, &[], even(1.)).is_empty());
    }

    #[test]
    fn an_area_is_cut_at_its_edges_at_any_scale_and_inside_the_picture() {
        let whole = numbered(200, 100);
        let cut = |mark, scale| close_pictures(&whole, &[mark], even(scale)).remove(0);
        // Edges at 15.75, 30.75 and 33, 63.75: the nearest pixels' edges.
        let scaled = cut(area(10.5, 22., 10., 20.5), 1.5).unwrap();
        assert_eq!(corners(&scaled), [(16, 33), (30, 63)]);
        // To the picture's last pixel, and dragged past each edge.
        let whole_of_it = cut(area(0., 0., 100., 50.), 2.).unwrap();
        assert_eq!(corners(&whole_of_it), [(0, 0), (199, 99)]);
        let past_the_end = cut(area(190., 90., 30., 30.), 1.).unwrap();
        assert_eq!(corners(&past_the_end), [(190, 90), (199, 99)]);
        let past_the_start = cut(area(-20., -5., 30., 30.), 1.).unwrap();
        assert_eq!(corners(&past_the_start), [(0, 0), (9, 24)]);
        assert!(cut(area(200., 0., 30., 30.), 1.).is_none());
        // A picture stretched more one way than the other.
        let stretched = [area(10., 10., 20., 20.)];
        let cut = close_pictures(&whole, &stretched, gpui::point(2., 3.)).remove(0);
        assert_eq!(corners(&cut.unwrap()), [(20, 30), (59, 89)]);
    }

    /// Pictures are numbered by those that reached the node, as it names
    /// its files, whatever pins lie between.
    #[test]
    fn each_pin_names_its_own_picture_and_a_lost_one_is_told() {
        let mut pins: Vec<String> = (1..=4).map(|n| format!("Pin {n}")).collect();
        let kept = |path: &str| Some(Ok(path.to_string()));
        let lost = Some(Err("not kept on the node: full".to_string()));
        let (paths, lost) = name_pictures(&mut pins, vec![kept("/a"), None, lost, kept("/b")]);
        assert_eq!(paths, ["/a", "/b"]);
        assert_eq!(
            pins,
            [
                "Pin 1, picture 1 (pin-1.png)",
                "Pin 2, no picture",
                "Pin 3, its picture not kept on the node: full",
                "Pin 4, picture 2 (pin-2.png)",
            ]
        );
        assert_eq!(lost, ["pin 3's picture not kept on the node: full"]);
    }

    #[test]
    fn the_button_says_what_goes() {
        let words = |of, sends| send_words(of, sends).1;
        let screen = Some("screen");
        assert_eq!(words(screen, Sends::Whole), "Send the whole screen");
        assert_eq!(words(screen, Sends::Areas(1)), "Send this area");
        assert_eq!(words(screen, Sends::Areas(2)), "Send these 2 areas");
        assert_eq!(words(screen, Sends::Note), "Send only the note");
        assert_eq!(words(None, Sends::Note), "Send only the note");
        assert_eq!(words(None, Sends::Whole), "Send without a picture");
    }

    #[test]
    fn only_a_node_that_does_not_know_the_type_is_sent_it_without() {
        let error = |code: &str, message: &str| ahjo_core::Error::new(code, message);
        let fields = "accepted fields: text, pins";
        assert!(refuses_type(&error(
            "invalid_argument",
            &format!("unknown arguments: type; {fields}")
        )));
        assert!(!refuses_type(&error(
            "invalid_argument",
            &format!("unknown arguments: crops, type; {fields}")
        )));
        assert!(!refuses_type(&error("tracker_error", "type")));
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
        // A spot in the corner: the full size, pushed inside.
        let corner = close_up(&whole, 790, 590).unwrap();
        assert_eq!((corner.width, corner.height), (640, 480));
        assert_eq!(corner.rgba.len(), 640 * 480 * 4);
        assert_eq!(corner.rgba[..2], [(160 / 4) as u8, (120 / 4) as u8]);
        // A picture smaller than that comes as it is.
        let small = Picture {
            rgba: vec![7; 4 * 3 * 4],
            width: 4,
            height: 3,
        };
        assert_eq!(close_up(&small, 1, 1).unwrap().rgba.len(), 4 * 3 * 4);
    }
}
