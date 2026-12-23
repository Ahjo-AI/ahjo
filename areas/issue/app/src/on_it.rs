//! What stands on an open item, above its text: what it waits on, who leads
//! it, and the other sessions and runs on it, each opening what it names.

use ahjo_app_kit::ask::Ask;
use ahjo_app_kit::hub::now_ms;
use ahjo_app_kit::theme::{Theme, size};
use ahjo_app_kit::widgets::{kit, pane};
use ahjo_core::NodeId;
use ahjo_issue_contract::{Stand, Worker};
use gpui::{AnyElement, ClickEvent, Context, Div, SharedString, Window, div, prelude::*, px};

use crate::Issue;
use crate::live::NodeLive;
use crate::store::issue::{Row, RowKey, Status, Tracker, when};
use crate::tokens::ON_IT_W;
use crate::view::{Place, mark};

/// A row's label, what it names and what is said of it.
struct Line {
    label: &'static str,
    /// For selectors: what the row is known by.
    id: String,
    /// The state of an issue it names.
    mark: Option<(Stand, bool)>,
    name: String,
    said: String,
    opens: Option<Opens>,
}

enum Opens {
    Session(String),
    Run(String),
    Address(String),
    Row(usize),
}

impl Issue {
    /// The lines for `row`, by the node it is on. None for done work.
    fn on_it_lines(&self, row: usize, live: Option<&NodeLive>) -> Vec<Line> {
        let r = &self.board.rows[row];
        let mut lines = Vec::new();
        let sessions = live.and_then(|l| l.live.sessions.as_deref());
        let runs = live.and_then(|l| l.live.runs.as_deref()).unwrap_or(&[]);
        let is_on = |issue: &str| issue == r.reference || issue == r.id;
        let run = |label, run: &ahjo_issue_contract::OpenRun, said: &str| Line {
            label,
            id: format!("run-{}", run.name),
            mark: None,
            name: run.name.clone(),
            said: said.into(),
            opens: live
                .and_then(|l| l.run_ids.get(&run.name))
                .map(|id| Opens::Run(id.clone())),
        };

        for ask in r.labels.iter().filter_map(|l| l.strip_prefix("ask-")) {
            let desk = live.and_then(|l| l.desk.as_ref());
            lines.push(Line {
                label: "Waits on",
                id: format!("ask-{ask}"),
                mark: Some((Stand::Waits, true)),
                name: match desk {
                    Some(_) => format!("{ask} ↗"),
                    None => ask.to_string(),
                },
                said: String::new(),
                opens: desk.map(|desk| Opens::Address(format!("{desk}/ask/{ask}"))),
            });
        }
        for gate in runs
            .iter()
            .filter(|run| is_on(&run.issue) && run.status == "waiting_user")
        {
            lines.push(Line {
                mark: Some((Stand::Waits, true)),
                ..run("Waits on", gate, "waits on you")
            });
        }
        for reference in &r.family.blockers {
            let found = self.board.find(reference);
            if found.is_some_and(|i| self.board.rows[i].status == Status::Closed) {
                continue;
            }
            lines.push(Line {
                label: "Waits on",
                id: match found {
                    Some(i) => self.board.rows[i].id.clone(),
                    None => reference.clone(),
                },
                mark: found.map(|i| (self.stands[i].stand, self.stands[i].is_on_user())),
                name: match found {
                    Some(i) => self.board.rows[i].title.clone(),
                    None => reference.clone(),
                },
                said: found.map_or_else(String::new, |i| self.state_word(i).to_string()),
                opens: found.map(Opens::Row),
            });
        }
        if let Some(until) = r.until.as_deref().filter(|_| r.status != Status::Deferred)
            && when::parse(until).is_some_and(|at| at > now_ms())
        {
            lines.push(Line {
                label: "Waits on",
                id: "until".into(),
                mark: None,
                name: until.get(..10).unwrap_or(until).to_string(),
                said: String::new(),
                opens: None,
            });
        }

        let on: Vec<&Worker> = sessions
            .unwrap_or_default()
            .iter()
            .filter(|s| s.issue.as_deref().is_some_and(is_on))
            .collect();
        let named = named(r);
        let lead = match (&named, on.as_slice()) {
            (Some(name), _) => Some(name.clone()),
            (None, [only]) => Some(only.name.clone()),
            (None, _) => None,
        };
        if let Some(name) = &lead {
            let found = sessions.and_then(|s| s.iter().find(|s| &s.name == name));
            lines.push(match (found, sessions) {
                (Some(worker), _) => Line {
                    label: "Lead",
                    ..session(worker, &r.reference)
                },
                (None, read) => Line {
                    label: "Lead",
                    id: format!("session-{name}"),
                    mark: None,
                    name: name.clone(),
                    said: match read {
                        Some(_) => "no longer running".into(),
                        None => String::new(),
                    },
                    opens: None,
                },
            });
        }
        let others = on.iter().filter(|s| Some(&s.name) != lead.as_ref());
        lines.extend(others.map(|s| session(s, &r.reference)));
        for other in runs
            .iter()
            .filter(|run| is_on(&run.issue) && run.status != "waiting_user")
        {
            lines.push(run("Runs", other, &other.status));
        }
        lines
    }

    /// The part above an open Bead's text; none when there is nothing to
    /// say and nobody to start.
    pub(crate) fn on_it(
        &self,
        t: &Theme,
        row: usize,
        place: Place,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let r = &self.board.rows[row];
        let project = &self.board.projects[r.project];
        if r.status == Status::Closed || project.tracker != Tracker::Beads {
            return None;
        }
        let node = self.node_for_project(r.project);
        let live = node.as_ref().and_then(|n| self.live.get(n));
        let lines = self.on_it_lines(row, live);
        // Somebody is on it when a session it names is live.
        let somebody = lines
            .iter()
            .any(|l| matches!(l.opens, Some(Opens::Session(_))));
        let startable = matches!(self.stands[row].stand, Stand::Look | Stand::NotStarted)
            && live.is_some_and(|l| l.live.sessions.is_some())
            && !somebody
            && project.checkout.is_some();
        if lines.is_empty() && !startable {
            return None;
        }
        let mut part = div()
            .debug_selector(|| "issue-on-it".into())
            .flex()
            .flex_col()
            .mx(px(-size::ROW_PAD));
        let mut before = "";
        for line in lines {
            // Said once for the lines under it.
            let label = if line.label == before { "" } else { line.label };
            before = line.label;
            part = part.child(self.on_it_row(t, label, line, node.clone(), place, cx));
        }
        if startable {
            let key = RowKey::of(r);
            part = part.child(
                div()
                    .flex()
                    .px(px(size::ROW_PAD))
                    .pt(px(size::HEAD_GAP))
                    .child(
                        kit::button(t, "issue-start", "Start a session on it", kit::Kind::Plain)
                            .debug_selector(|| "issue-start".into())
                            .on_click(cx.listener(move |w, _, _, cx| w.start_session_on(&key, cx))),
                    ),
            );
        }
        Some(part)
    }

    fn on_it_row(
        &self,
        t: &Theme,
        label: &'static str,
        line: Line,
        node: Option<String>,
        place: Place,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selector = format!("issue-on-it-{}", line.id);
        let name = pane::cell(line.name).text_color(match &line.opens {
            Some(_) => t.accent,
            None => t.dim,
        });
        let opens = line.opens;
        let id = SharedString::from(selector.clone());
        let row = match opens {
            Some(_) => pane::row(t, id, false),
            // The row without its pointer and hover: nothing opens here.
            None => div()
                .id(id)
                .flex_none()
                .min_h(px(size::ROW))
                .px(px(size::ROW_PAD))
                .flex()
                .items_center()
                .gap(px(size::HEAD_GAP)),
        };
        let row = row
            .debug_selector(move || selector)
            .child(
                div()
                    .flex_none()
                    .w(px(ON_IT_W))
                    .text_size(px(size::SMALL))
                    .text_color(t.dim)
                    .child(label),
            )
            .children(line.mark.map(|(stand, on_user)| mark(t, stand, on_user)))
            .child(name)
            .child(pane::meta(t, line.said, None));
        let Some(opens) = opens else {
            return row.into_any_element();
        };
        row.on_click(
            cx.listener(move |w, _: &ClickEvent, _: &mut Window, cx| match &opens {
                Opens::Address(url) => cx.open_url(url),
                Opens::Row(i) => w.go(*i, place, cx),
                // A session shows in Peek over this page (desk AH138).
                Opens::Session(id) => w.reveal_live("session", id, node.clone(), true, cx),
                Opens::Run(id) => w.reveal_live("run", id, node.clone(), false, cx),
            }),
        )
        .into_any_element()
    }

    fn reveal_live(
        &self,
        what: &str,
        id: &str,
        node: Option<String>,
        beside: bool,
        cx: &mut Context<Self>,
    ) {
        let ask = Ask::Reveal {
            what: what.into(),
            id: id.into(),
            node: node.map(NodeId),
            part: None,
            beside,
        };
        if let Err(error) = self.host.ask(ask, cx) {
            self.host.toast(&error.message, cx);
        }
    }
}

/// The session an item is assigned to, by its name: an assignee is written
/// `<session> · <harness> · …`.
pub(crate) fn named(r: &Row) -> Option<String> {
    let assignee = r.assignees.first()?;
    let name = assignee.split(" · ").next()?;
    Some(name.trim().to_string())
}

/// A live session on `reference`'s item, or its lead gone to another.
fn session(worker: &Worker, reference: &str) -> Line {
    let other = worker.issue.as_deref().filter(|issue| *issue != reference);
    let quiet = worker.last_output.map(|at| {
        let ago = when::short_age(at.as_millisecond().max(0) as u64, now_ms());
        match ago.as_str() {
            "now" => "quiet".to_string(),
            _ => format!("quiet {ago}"),
        }
    });
    let pace = if worker.working {
        "working".to_string()
    } else {
        quiet.unwrap_or_default()
    };
    Line {
        label: "Sessions",
        id: format!("session-{}", worker.name),
        mark: None,
        name: worker.name.clone(),
        said: match other {
            Some(other) => {
                let id = other.rsplit('#').next().unwrap_or(other);
                format!("on {id}, {pace}")
            }
            None => pace,
        },
        opens: Some(Opens::Session(worker.name.clone())),
    }
}
