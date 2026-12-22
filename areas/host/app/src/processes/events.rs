//! The events beside the processes: what failed, restarted, came, went or
//! changed on each machine, newest first, as `event_list` reads them from
//! the sources that keep them (90 days, or as far as those reach). A
//! search finds one by its words, its kind or its unit, and a kind's flag
//! keeps that kind alone. Pointing at a row shows its whole line; a click
//! opens its card beside it, with what happened, whose it is, the last
//! lines its unit logged, and Ahjo's two acts on a thing shown: Send to
//! Session and Report. A private workspace's unit is told by its name and
//! state alone: its card reads no log, and Send and Report carry only
//! what the node said of it, which never holds what it logged.

use super::ProcessesPage;
use crate::tokens;
use ahjo_app_kit::{
    Ask,
    frame::Status,
    popup::{self, CardAct, OpensPopupOnClick, Popup, PopupId, Spot},
    text::fuzzy,
    theme::{Theme, size},
    widgets::{
        field::{FieldEvent, TextField},
        kit, pane,
    },
};
use ahjo_core::NodeId;
use ahjo_host_contract::{
    commands::ServiceRead,
    events::{
        EVENTS_MOST, EventList, EventsListed, MachineEvent, MachineEventKind, MachineEventSource,
    },
};
use gpui::{
    AnyElement, AppContext, Context, Entity, FocusHandle, Focusable, SharedString,
    UniformListScrollHandle, Window, div, prelude::*, px,
};
use std::collections::BTreeMap;
use std::rc::Rc;

/// How many lines of a unit's log its card shows.
const LOG_LINES: usize = 8;

/// One node's events, as last read.
#[derive(Default)]
pub(crate) struct NodeEvents {
    pub listed: Option<EventsListed>,
    pub error: Option<String>,
    /// The node reads no events at all (off Linux, or too old to have
    /// `event_list`): said quietly, as nothing went wrong.
    pub none_here: bool,
    pub reading: bool,
    pub reread: bool,
}

/// The events shown, each by its node and its place in the node's list.
type Shown = Rc<Vec<(String, usize)>>;

/// An event on the panel: its node and its id.
pub(crate) type EventKey = (String, String);

/// The panel's state on the page.
pub(crate) struct Events {
    pub nodes: BTreeMap<String, NodeEvents>,
    pub search: Entity<TextField>,
    /// The one kind kept, when a flag was pressed.
    pub kind: Option<MachineEventKind>,
    pub list: UniformListScrollHandle,
    /// The event whose card is open, its popup and where it stands.
    pub open: Option<(EventKey, PopupId)>,
    /// The open card's unit's last lines, or why they are not shown;
    /// `None` while they are read.
    pub lines: Option<Result<Vec<String>, String>>,
    pub card_focus: FocusHandle,
    /// The open card is put away by Escape or Report, which give the
    /// search the keyboard; a click elsewhere leaves it where it went.
    back_to_search: bool,
    /// The row Up and Down from the search stand on, which Enter opens.
    pub chosen: Option<EventKey>,
    /// Opens a card from the keyboard against its row as it is drawn.
    opener: popup::Opener,
    cards_opened: u64,
    /// Bumped as events land, so what is shown is worked out again.
    generation: u64,
    /// What is shown, for the search, the kind and the events it was
    /// worked out for: not again on every frame.
    cached: Option<(String, Option<MachineEventKind>, u64, Shown)>,
}

impl Events {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<ProcessesPage>) -> Self {
        let search = cx.new(|cx| TextField::new(cx, "Find an event"));
        cx.subscribe_in(
            &search,
            window,
            |p: &mut ProcessesPage, _, e, window, cx| match e {
                FieldEvent::Changed => cx.notify(),
                FieldEvent::Up => p.choose_event(-1, cx),
                FieldEvent::Down => p.choose_event(1, cx),
                FieldEvent::Submit => p.open_chosen(window, cx),
                _ => {}
            },
        )
        .detach();
        Self {
            nodes: BTreeMap::new(),
            search,
            kind: None,
            list: UniformListScrollHandle::new(),
            open: None,
            lines: None,
            card_focus: cx.focus_handle(),
            back_to_search: false,
            chosen: None,
            opener: popup::Opener::default(),
            cards_opened: 0,
            generation: 0,
            cached: None,
        }
    }
}

/// What a kind is called on its flag.
pub(crate) fn kind_word(kind: MachineEventKind) -> &'static str {
    match kind {
        MachineEventKind::Failure => "failure",
        MachineEventKind::Restart => "restart",
        MachineEventKind::Added => "added",
        MachineEventKind::Removed => "removed",
        MachineEventKind::Changed => "changed",
        MachineEventKind::Boot => "boot",
        MachineEventKind::Job => "job",
        MachineEventKind::Software => "software",
    }
}

/// The events shown, newest first across the nodes, each by its node and
/// its place in the node's list: those of `kind` when one is kept, that
/// `query` finds by their words, kind, unit or owner.
pub(crate) fn shown(
    nodes: &BTreeMap<String, NodeEvents>,
    query: &str,
    kind: Option<MachineEventKind>,
) -> Vec<(String, usize)> {
    let mut all: Vec<(&str, usize, &MachineEvent)> = nodes
        .iter()
        .filter_map(|(n, e)| e.listed.as_ref().map(|l| (n.as_str(), l)))
        .flat_map(|(n, l)| l.events.iter().enumerate().map(move |(i, e)| (n, i, e)))
        .filter(|(_, _, e)| kind.is_none_or(|k| e.kind == k))
        .collect();
    if !query.trim().is_empty() {
        let found = fuzzy::filter(query, &all, |(_, _, e)| {
            vec![
                e.text.as_str(),
                kind_word(e.kind),
                e.unit.as_deref().unwrap_or_default(),
                e.owner.as_deref().unwrap_or_default(),
            ]
        });
        let mut kept: Vec<usize> = found.into_iter().map(|f| f.index).collect();
        kept.sort_unstable();
        all = kept.into_iter().map(|i| all[i]).collect();
    }
    all.sort_by(|a, b| b.2.at.cmp(&a.2.at).then_with(|| a.2.id.cmp(&b.2.id)));
    all.into_iter().map(|(n, i, _)| (n.to_owned(), i)).collect()
}

/// The event at `place` in what [`shown`] gave.
fn at<'a>(
    nodes: &'a BTreeMap<String, NodeEvents>,
    place: &(String, usize),
) -> Option<&'a MachineEvent> {
    nodes.get(&place.0)?.listed.as_ref()?.events.get(place.1)
}

/// When an event was, as short as says it beside `now`: `hh:mm` today,
/// the weekday and day within the week (`Wed 16`), else the day and month
/// (`4 Oct`).
pub(crate) fn when(at: u64, now: u64) -> String {
    let local = |ms: u64| {
        jiff::Timestamp::from_millisecond(ms as i64)
            .ok()
            .map(|t| t.to_zoned(jiff::tz::TimeZone::system()))
    };
    let (Some(at), Some(now)) = (local(at), local(now)) else {
        return "--".into();
    };
    if at.date() == now.date() {
        return format!("{:02}:{:02}", at.hour(), at.minute());
    }
    let days = (now.date() - at.date()).get_days();
    if (0..7).contains(&days) {
        format!("{} {}", at.strftime("%a"), at.day())
    } else {
        at.strftime("%-d %b").to_string()
    }
}

/// The whole moment, for the card: `Wed 16 Dec 2026 21:46`.
fn moment(at: u64) -> String {
    jiff::Timestamp::from_millisecond(at as i64)
        .map(|t| {
            t.to_zoned(jiff::tz::TimeZone::system())
                .strftime("%a %-d %b %Y %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| "--".into())
}

/// How far back one source holds, across the nodes.
pub(crate) struct Held {
    pub source: MachineEventSource,
    /// None when it holds the whole 90 days.
    pub from: Option<u64>,
    pub unread: bool,
}

/// The panel's foot, a line each: how far back the histories hold, when
/// any holds under 90 days (`Holds from 4 Oct; job records from 14 Dec`),
/// and which sources were not read. The boot check and the software
/// reading tell what they found last, not a history: they reach nowhere.
pub(crate) fn reach(held: &[Held]) -> (Option<String>, Option<String>) {
    use MachineEventSource as S;
    let histories: Vec<&Held> = (held.iter())
        .filter(|h| !h.unread && !matches!(h.source, S::BootCheck | S::SoftwareReading))
        .collect();
    let short = histories.iter().any(|h| h.from.is_some());
    let reach = short.then(|| {
        let whole = histories.iter().any(|h| h.from.is_none());
        let oldest = histories.iter().filter_map(|h| h.from).min();
        let latest = (histories.iter())
            .filter_map(|h| h.from.map(|f| (f, h.source)))
            .max_by_key(|(f, _)| *f);
        let mut line = match (whole, oldest) {
            (false, Some(oldest)) => format!("Holds from {}", day(oldest)),
            _ => "Holds 90 days".to_owned(),
        };
        if let Some((from, source)) = latest
            && (whole || Some(day(from)) != oldest.map(day))
        {
            line.push_str(&format!("; {} from {}", short_word(source), day(from)));
        }
        line
    });
    let unread: Vec<&str> = (held.iter())
        .filter(|h| h.unread)
        .map(|h| short_word(h.source))
        .collect();
    let unread = (!unread.is_empty()).then(|| capital(&format!("{} not read", unread.join(", "))));
    (reach, unread)
}

/// A source's short name, for the panel's foot.
fn short_word(source: MachineEventSource) -> &'static str {
    use MachineEventSource as S;
    match source {
        S::SystemdJournal => "journal",
        S::BootList => "boot list",
        S::SetupHistory => "setup history",
        S::JobRecords => "job records",
        S::BootCheck => "boot check",
        S::SoftwareReading => "software reading",
    }
}

/// A day, for how far back a source holds: `4 Oct`.
fn day(at: u64) -> String {
    jiff::Timestamp::from_millisecond(at as i64)
        .map(|t| {
            t.to_zoned(jiff::tz::TimeZone::system())
                .strftime("%-d %b")
                .to_string()
        })
        .unwrap_or_else(|_| "--".into())
}

/// `text` with its first letter a capital.
fn capital(text: &str) -> String {
    let mut c = text.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// What a source is called in a sentence.
fn source_word(source: MachineEventSource) -> &'static str {
    use MachineEventSource as S;
    match source {
        S::SystemdJournal => "the systemd journal",
        S::BootList => "the journal's list of boots",
        S::SetupHistory => "the host setup's history",
        S::JobRecords => "Host's job records",
        S::BootCheck => "the boot check",
        S::SoftwareReading => "the software reading",
    }
}

/// The service whose log an event's card shows, as `service read` knows
/// it: the event's own unit when it is a service of the system's or the
/// node user's, else the process it shows as when that is a service.
/// None for a private workspace's unit: what it logged is never read.
pub(crate) fn log_of(e: &MachineEvent) -> Option<String> {
    use ahjo_host_contract::process::ProcessManager as M;
    if e.is_private {
        return None;
    }
    let service = |id: &str| id.ends_with(".service");
    match (&e.manager, &e.unit) {
        (Some(m @ (M::System | M::User)), Some(unit)) if service(unit) => {
            Some(format!("{}/{unit}", m.word()))
        }
        _ => e.process.clone().filter(|p| service(p)),
    }
}

/// What Send hands a session, and Report files: which event, on which
/// machine (`landmass (WSL)`), what the node said of it, never a line its
/// unit logged.
pub(crate) fn reference(machine: &str, e: &MachineEvent) -> String {
    let mut out = format!(
        "Event on {machine} at {} ({}, from {}): {}\n{}",
        moment(e.at),
        kind_word(e.kind),
        source_word(e.source),
        e.text,
        e.detail
    );
    if let Some(unit) = e.unit.as_deref().or(e.process.as_deref()) {
        out.push_str(&format!("\nUnit: {unit}"));
    }
    if let Some(owner) = &e.owner {
        out.push_str(&format!("\nOwner: {owner}"));
    }
    out.push_str(&format!("\nEvent id: {}", e.id));
    out
}

/// What Send hands a session: the event's reference alone.
pub(crate) fn send_ask(reference: String) -> Ask {
    Ask::Send {
        reference,
        target: None,
    }
}

/// What Report asks: a report about the event, to its owner's project on
/// its node.
pub(crate) fn report_ask(about: String, owner: Option<String>, node: &str) -> Ask {
    Ask::Report {
        about,
        project: owner,
        node: Some(NodeId(node.to_owned())),
    }
}

impl ProcessesPage {
    /// Up (-1) or Down (1) from the search: the row above or below the one
    /// chosen, the first when none is, kept in sight.
    fn choose_event(&mut self, by: isize, cx: &mut Context<Self>) {
        let Some((_, _, _, rows)) = &self.events.cached else {
            return;
        };
        let rows = rows.clone();
        let keys: Vec<EventKey> = rows
            .iter()
            .filter_map(|place| Some((place.0.clone(), at(&self.events.nodes, place)?.id.clone())))
            .collect();
        if keys.is_empty() {
            return;
        }
        let now = (self.events.chosen.as_ref()).and_then(|c| keys.iter().position(|k| k == c));
        let next = match now {
            None => 0,
            Some(i) => (i as isize + by).clamp(0, keys.len() as isize - 1) as usize,
        };
        self.events.chosen = Some(keys[next].clone());
        self.events
            .list
            .scroll_to_item(next, gpui::ScrollStrategy::Center);
        cx.notify();
    }

    /// Enter in the search: the chosen row's card, against the row as it
    /// is next drawn.
    fn open_chosen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.events.chosen.clone() else {
            return;
        };
        let page = cx.entity().downgrade();
        self.events.opener.when_drawn(
            cx,
            move |spot, window, cx| {
                let _ = page.update(cx, |p, cx| p.open_event(key, spot, window, cx));
            },
            |_| {},
        );
        window.refresh();
        cx.notify();
    }

    pub(crate) fn read_events_of(&mut self, node: &str, cx: &mut Context<Self>) {
        let state = self.events.nodes.entry(node.to_owned()).or_default();
        if state.reading {
            state.reread = true;
            return;
        }
        state.reading = true;
        let at = node.to_owned();
        let asked = self.host.call(
            NodeId(at.clone()),
            EventList {
                limit: Some(EVENTS_MOST),
                ..EventList::default()
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let answer = asked.await;
            let _ = this.update(cx, |page, cx| {
                let state = page.events.nodes.entry(at.clone()).or_default();
                state.reading = false;
                match answer {
                    Ok(listed) => {
                        state.listed = Some(listed);
                        page.events.generation += 1;
                        state.error = None;
                        state.none_here = false;
                    }
                    Err(e) => {
                        state.none_here = e.code == ahjo_host_contract::UNAVAILABLE
                            || e.code == "unknown_command";
                        state.error = Some(e.message);
                    }
                }
                if std::mem::take(&mut state.reread) {
                    page.read_events_of(&at, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The event `key`, as last read.
    fn event(&self, key: &EventKey) -> Option<&MachineEvent> {
        let listed = self.events.nodes.get(&key.0)?.listed.as_ref()?;
        listed.events.iter().find(|e| e.id == key.1)
    }

    /// Opens `key`'s card beside `spot`, the row pressed; one at a time.
    fn open_event(
        &mut self,
        key: EventKey,
        spot: Spot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((_, old)) = self.events.open.take() {
            self.host.close_popup(old, cx);
        }
        let Some(event) = self.event(&key).cloned() else {
            return;
        };
        self.events.cards_opened += 1;
        let opened = self.events.cards_opened;
        self.events.lines = None;
        // The last lines its service logged, read as it opens; none for a
        // private workspace's unit, nor for what is no service.
        match log_of(&event) {
            None => {
                self.events.lines = Some(Err(match event.is_private {
                    // Its detail says so already.
                    true => String::new(),
                    false => "It has no service here to read a log of.".into(),
                }))
            }
            // A service gone is not in the list `service read` reads
            // from; one a timer or path unit starts is, by its row.
            Some(id) if self.processes.working(&key.0, &id).is_none() => {
                self.events.lines = Some(Err(format!(
                    "Its log is not read: {id} is not among the processes here now."
                )))
            }
            Some(id) => {
                let asked = self.host.call(
                    NodeId(key.0.clone()),
                    ServiceRead {
                        id,
                        lines: Some(LOG_LINES),
                        invocation: None,
                    },
                    cx,
                );
                cx.spawn(async move |this, cx| {
                    let answer = asked.await;
                    let _ = this.update(cx, |page, cx| {
                        if page.events.cards_opened != opened {
                            return;
                        }
                        page.events.lines = Some(match answer {
                            Ok(logged) => {
                                Ok(logged.log.lines.into_iter().map(|l| l.text).collect())
                            }
                            Err(e) => Err(format!("Its log was not read: {}", e.message)),
                        });
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        let view = popup::drawn(
            &cx.entity(),
            |p: &mut Self, w, cx| Some(p.event_card(w, cx)),
            cx,
        );
        let closed = cx.entity().downgrade();
        let escaped = closed.clone();
        self.events.chosen = Some(key.clone());
        self.events.back_to_search = false;
        let id = self.host.popup(
            Popup::beside(spot.to_left(px(tokens::EVENT_CARD_W)), view)
                .focus(self.events.card_focus.clone())
                .on_escape(move |_, cx| {
                    let _ = escaped.update(cx, |p, _| p.events.back_to_search = true);
                })
                // Closed, it leaves its row chosen; put away by Escape or
                // Report, it also gives the search the keyboard, so Up,
                // Down and Enter go on from there. A click elsewhere keeps
                // the keyboard where the click put it.
                .on_dismiss(move |window, cx| {
                    let _ = closed.update(cx, |p, cx| {
                        if p.events.cards_opened == opened {
                            p.events.open = None;
                            p.events.lines = None;
                            if std::mem::take(&mut p.events.back_to_search) {
                                let search = p.events.search.read(cx).focus_handle(cx);
                                window.focus(&search, cx);
                            }
                        }
                        cx.notify();
                    });
                }),
            cx,
        );
        if let Some(id) = id {
            self.events.open = Some((key, id));
        }
        window.focus(&self.events.card_focus, cx);
        cx.notify();
    }

    /// Closes the open card.
    fn close_event(&mut self, cx: &mut Context<Self>) {
        if let Some((_, id)) = self.events.open.take() {
            self.host.close_popup(id, cx);
        }
        self.events.lines = None;
        cx.notify();
    }

    /// The open event's card: what happened, when, whose, its last log
    /// lines, and Send and Report.
    fn event_card(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = ahjo_app_kit::theme::theme(cx).clone();
        let Some((key, _)) = self.events.open.clone() else {
            return div().into_any_element();
        };
        let Some(e) = self.event(&key).cloned() else {
            return div()
                .w(px(tokens::EVENT_CARD_W))
                .p(px(size::PAD))
                .text_color(t.text2)
                .child("This event is not in the list any more.")
                .into_any_element();
        };
        let failed = e.kind == MachineEventKind::Failure;
        let head = div()
            .flex()
            .items_start()
            .gap(px(size::HEAD_GAP))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .font_weight(gpui::FontWeight::BOLD)
                    .when(failed, |d| d.text_color(t.error))
                    .debug_selector(|| "event-card-title".into())
                    .child(e.text.clone()),
            )
            .child(flag(&t, &e, "event-card-kind"));
        let several = self.host.nodes(cx).len() > 1;
        let named = (self.host.nodes(cx).into_iter())
            .find(|n| n.id.as_str() == key.0)
            .map(|n| format!("{} ({})", n.device, n.environment));
        let mut lines = div().flex().flex_col();
        lines = lines.child(pane::line(&t, "When", div().child(moment(e.at))));
        if several {
            let node = named.clone().unwrap_or_else(|| key.0.clone());
            lines = lines.child(pane::line(&t, "Machine", div().child(node)));
        }
        if let Some(unit) = e.unit.as_deref().or(e.process.as_deref()) {
            lines = lines.child(pane::line(&t, "Unit", div().child(unit.to_owned())));
        }
        lines = lines.child(pane::line(
            &t,
            "Owner",
            div().child(e.owner.clone().unwrap_or_else(|| "not known".into())),
        ));
        lines = lines.child(pane::line(&t, "From", div().child(source_word(e.source))));
        let detail = div()
            .whitespace_normal()
            .text_color(t.text2)
            .debug_selector(|| "event-card-detail".into())
            .child(e.detail.clone());
        let log: AnyElement = match &self.events.lines {
            None => kit::note(&t, "Reading its last lines…", None).into_any_element(),
            // A private workspace's unit: no log was asked for, and its
            // detail says so already.
            Some(Err(why)) if why.is_empty() => div()
                .absolute()
                .debug_selector(|| "event-card-reads-no-log".into())
                .into_any_element(),
            Some(Err(why)) => kit::note(&t, why.clone(), None)
                .debug_selector(|| "event-card-no-log".into())
                .into_any_element(),
            Some(Ok(lines)) if lines.is_empty() => {
                kit::note(&t, "It logged nothing lately.", None).into_any_element()
            }
            Some(Ok(lines)) => div()
                .debug_selector(|| "event-card-log".into())
                .p(px(size::ROW_PAD))
                .rounded(px(size::RADIUS))
                .border_1()
                .border_color(t.divider)
                .bg(t.bg)
                .text_size(px(size::SMALL))
                .flex()
                .flex_col()
                .children(lines.iter().map(|l| {
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(l.clone())
                }))
                .into_any_element(),
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(size::HEAD_PAD))
            .child(lines)
            .child(detail)
            .child(log);
        let machine = named.unwrap_or_else(|| format!("node {}", key.0));
        let reference = reference(&machine, &e);
        let (send_host, report_host) = (self.host.clone(), self.host.clone());
        let send_text = reference.clone();
        let me = cx.entity().downgrade();
        let owner = e.owner.clone();
        let node = key.0.clone();
        let acts = vec![
            CardAct::new("event-send", "Send to session", move |_, cx| {
                let ask = send_ask(send_text.clone());
                if let Err(e) = send_host.ask(ask, cx) {
                    send_host.report(Status::failure(format!("Not sent: {}", e.message)), cx);
                }
            })
            .key('s'),
            CardAct::new("event-report", "Report", move |window, cx| {
                // The report stands on the page, not on the card: it is
                // asked for once a frame without the card is drawn, so its
                // picture of the window shows the page. Best effort; a
                // public card's lines are allowed (ADR 0008). A frame's
                // callback runs before that frame draws, so this waits for
                // the second.
                let _ = me.update(cx, |p, cx| {
                    p.events.back_to_search = true;
                    p.close_event(cx)
                });
                let ask = report_ask(reference.clone(), owner.clone(), &node);
                let host = report_host.clone();
                window.refresh();
                window.on_next_frame(move |window, _| {
                    window.on_next_frame(move |window, _| {
                        window.on_next_frame(move |_, cx| {
                            if let Err(e) = host.ask(ask, cx) {
                                host.report(
                                    Status::failure(format!("Not reported: {}", e.message)),
                                    cx,
                                );
                            }
                        });
                    });
                });
            })
            .key('r'),
        ];
        popup::card(
            &t,
            "event-card",
            &self.events.card_focus,
            head,
            body,
            None,
            acts,
        )
        .debug_selector(|| "event-card".into())
        .w(px(tokens::EVENT_CARD_W))
        .text_color(t.text)
        .into_any_element()
    }

    /// The panel: its head with the search and the kind kept, the events,
    /// and how far back what it reads reaches.
    pub(crate) fn events_panel(
        &mut self,
        t: &Theme,
        beside: Option<f32>,
        now: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // A node that left the fleet takes its events with it.
        let fleet: Vec<String> = (self.host.nodes(cx).into_iter())
            .map(|n| n.id.to_string())
            .collect();
        let before = self.events.nodes.len();
        self.events.nodes.retain(|id, _| fleet.contains(id));
        if self.events.nodes.len() != before {
            self.events.generation += 1;
        }
        let query = self.events.search.read(cx).text.clone();
        let kind = self.events.kind;
        let generation = self.events.generation;
        let rows = match &self.events.cached {
            Some((q, k, g, rows)) if *q == query && *k == kind && *g == generation => rows.clone(),
            _ => {
                let rows = Rc::new(shown(&self.events.nodes, &query, kind));
                self.events.cached = Some((query.clone(), kind, generation, rows.clone()));
                rows
            }
        };
        let mut head = div()
            .flex()
            .items_center()
            .gap(px(size::HEAD_GAP))
            .child(pane::label(t, "Events").flex_1());
        if let Some(k) = kind {
            head = head.child(
                kit::button(
                    t,
                    "events-kind-kept",
                    format!("{} ×", kind_word(k)),
                    kit::Kind::Quiet,
                )
                .debug_selector(move || format!("events-kind-kept-{}", kind_word(k)))
                .tooltip(kit::tip("Show every kind again"))
                .on_click(cx.listener(|p, _, _, cx| {
                    p.events.kind = None;
                    cx.notify();
                })),
            );
        }
        let mut troubles = vec![];
        let mut left_out = 0;
        let mut held: Vec<Held> = vec![];
        let reading = self
            .events
            .nodes
            .values()
            .any(|n| n.reading && n.listed.is_none());
        for (node, n) in &self.events.nodes {
            if let Some(error) = &n.error {
                let words = match n.none_here {
                    true => format!("No events are read on {node}: {error}"),
                    false => format!("The events on {node} were not read: {error}"),
                };
                troubles.push((words, n.none_here));
            }
            left_out += n.listed.as_ref().map_or(0, |l| l.left_out);
            for source in n.listed.iter().flat_map(|l| &l.sources) {
                // Across nodes, a source holds from the latest of its
                // starts, and is unread where any node did not read it.
                let unread = source.not_read.is_some();
                match held.iter_mut().find(|h| h.source == source.source) {
                    Some(h) => {
                        h.from = h.from.max(source.holds_from);
                        h.unread |= unread;
                    }
                    None => held.push(Held {
                        source: source.source,
                        from: source.holds_from,
                        unread,
                    }),
                }
            }
        }
        let (reach, unread) = reach(&held);
        let sources_tip = held
            .iter()
            .map(|h| {
                let how = match (h.unread, h.from) {
                    (true, _) => "not read".to_owned(),
                    (false, Some(from)) => format!("from {}", day(from)),
                    (false, None) => "90 days".to_owned(),
                };
                format!("{}: {how}", capital(short_word(h.source)))
            })
            .collect::<Vec<_>>()
            .join("\n");
        let page = cx.entity().downgrade();
        let opener = page.clone();
        let t2 = t.clone();
        let count = rows.len();
        let shown_rows = rows.clone();
        let list = pane::long_list(
            "events-list",
            count,
            &self.events.list,
            move |range, _, cx| {
                let Some(page) = page.upgrade() else {
                    return vec![];
                };
                let p = page.read(cx);
                let open = p.events.open.as_ref().map(|(k, _)| k.clone());
                let chosen = p.events.chosen.clone();
                let tracker = p.events.opener.clone();
                range
                    .filter_map(|i| {
                        let place = shown_rows.get(i)?;
                        Some((place.0.as_str(), at(&p.events.nodes, place)?))
                    })
                    .map(|(node, e)| {
                        let is = |k: &Option<EventKey>| {
                            k.as_ref().is_some_and(|(n, id)| n == node && *id == e.id)
                        };
                        // The chosen row looks chosen; the open one also
                        // has its edge drawn.
                        let row =
                            event_row(&t2, node, e, now, is(&chosen), is(&open), opener.clone());
                        match is(&chosen) {
                            true => div()
                                .relative()
                                .w_full()
                                .debug_selector(|| "event-chosen".into())
                                .child(row)
                                .child(tracker.track())
                                .into_any_element(),
                            false => row,
                        }
                    })
                    .collect()
            },
        )
        .w_full()
        .flex_1()
        .min_h_0();
        let empty = (count == 0).then(|| {
            let words = if reading {
                "Reading the events…"
            } else if query.trim().is_empty() && kind.is_none() {
                "Nothing happened here in the time the sources hold."
            } else {
                "No event matches."
            };
            pane::empty(t, words, None)
        });
        let panel = match beside {
            Some(width) => div().w(px(width)).flex_none().h_full().border_l_1(),
            None => div().w_full().flex_1().min_h_0().border_t_1(),
        };
        panel
            .debug_selector(|| "events-panel".into())
            .flex()
            .flex_col()
            .gap(px(size::HEAD_GAP))
            .border_color(t.divider)
            .pt(px(size::PAD))
            .pl(px(size::PAD - size::ROW_INSET))
            .pr(px(size::PAD - size::ROW_INSET))
            .pb(px(size::PAD))
            .child(head)
            .child(
                div()
                    .debug_selector(|| "events-search".into())
                    .child(self.events.search.clone()),
            )
            .children(troubles.into_iter().map(|(w, quiet)| {
                let colour = if quiet { t.dim } else { t.error };
                kit::note(t, w, Some(colour))
                    .whitespace_normal()
                    .debug_selector(move || {
                        if quiet {
                            "events-none-here"
                        } else {
                            "events-unread"
                        }
                        .into()
                    })
            }))
            .children(empty)
            .when(count > 0, |d| d.child(list))
            .when(left_out > 0, |d| {
                d.child(
                    kit::note(
                        t,
                        format!("{left_out} more; narrow the search"),
                        Some(t.dim),
                    )
                    .debug_selector(|| "events-left-out".into()),
                )
            })
            .when(reach.is_some() || unread.is_some(), |d| {
                d.child(
                    div()
                        .id("events-reach")
                        .debug_selector(|| "events-reach".into())
                        .flex()
                        .flex_col()
                        .children(reach.map(|r| kit::note(t, r, None)))
                        .children(unread.map(|u| kit::note(t, u, Some(t.dim))))
                        .tooltip(kit::tip(sources_tip)),
                )
            })
            .into_any_element()
    }
}

/// A kind's flag: its word in a hairline box, the failed colour for a
/// failure.
fn flag(t: &Theme, e: &MachineEvent, id: &str) -> gpui::Stateful<gpui::Div> {
    let word = kind_word(e.kind);
    let selector = format!("{id}-{}", e.id);
    let b = kit::badge(
        t,
        SharedString::from(selector.clone()),
        word,
        format!("Only the {word} events"),
    )
    .debug_selector(move || selector);
    match e.kind {
        MachineEventKind::Failure => b.text_color(t.error),
        _ => b,
    }
}

/// One event's row: when, its line cut to the panel, and its kind's flag,
/// which keeps that kind alone. Pointing shows the whole line; a click
/// opens its card.
fn event_row(
    t: &Theme,
    node: &str,
    e: &MachineEvent,
    now: u64,
    chosen: bool,
    open: bool,
    page: gpui::WeakEntity<ProcessesPage>,
) -> AnyElement {
    let key = (node.to_owned(), e.id.clone());
    let selector = format!("event-row-{}", e.id);
    let kind = e.kind;
    let keeper = page.clone();
    let failed = kind == MachineEventKind::Failure;
    let row = pane::row(t, SharedString::from(selector.clone()), chosen || open)
        .mx(px(0.))
        .w_full()
        .debug_selector(move || selector)
        .when(open, |d| d.border_1().border_color(t.accent))
        .child(
            div()
                .flex_none()
                .w(px(tokens::EVENT_WHEN_W))
                .whitespace_nowrap()
                .text_color(t.dim)
                .child(when(e.at, now)),
        )
        .child(pane::cell(e.text.clone()).when(failed, |d| d.text_color(t.error)))
        .child(flag(t, e, "event-kind").on_click(move |_, _, cx| {
            cx.stop_propagation();
            let _ = keeper.update(cx, |p, cx| {
                p.events.kind = Some(kind);
                cx.notify();
            });
        }))
        .tooltip(kit::tip(e.text.clone()))
        .on_popup_click(move |spot, window, cx| {
            let key = key.clone();
            let _ = page.update(cx, |p, cx| p.open_event(key, spot, window, cx));
        });
    // The row takes the list's width, so its words give way to the time
    // and the flag and end in an ellipsis.
    div().w_full().child(row).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(id: &str, at: u64, kind: MachineEventKind, text: &str) -> MachineEvent {
        MachineEvent {
            id: id.into(),
            source: MachineEventSource::SystemdJournal,
            at,
            kind,
            unit: Some(format!("{id}.service")),
            manager: None,
            process: None,
            owner: Some("landmass-host".into()),
            text: text.into(),
            detail: format!("{text}, said whole."),
            is_private: false,
        }
    }

    fn nodes(events: Vec<MachineEvent>) -> BTreeMap<String, NodeEvents> {
        let mut nodes = BTreeMap::new();
        nodes.insert(
            "n".to_owned(),
            NodeEvents {
                listed: Some(EventsListed {
                    node: "n".into(),
                    from: 0,
                    until: 10,
                    events,
                    left_out: 0,
                    sources: vec![],
                }),
                ..NodeEvents::default()
            },
        );
        nodes
    }

    #[test]
    fn events_are_found_by_words_and_kind_newest_first() {
        let nodes = nodes(vec![
            event("a", 1, MachineEventKind::Failure, "backup failed"),
            event("b", 3, MachineEventKind::Restart, "web was restarted"),
            event(
                "c",
                2,
                MachineEventKind::Added,
                "gallery added to the host's setup",
            ),
        ]);
        let ids = |q: &str, k| -> Vec<String> {
            let shown = shown(&nodes, q, k);
            shown
                .iter()
                .filter_map(|p| at(&nodes, p))
                .map(|e| e.id.clone())
                .collect()
        };
        assert_eq!(ids("", None), ["b", "c", "a"]);
        assert_eq!(ids("", Some(MachineEventKind::Failure)), ["a"]);
        // A slip of a letter still finds it, and a kind's word finds its kind.
        assert_eq!(ids("bakup", None), ["a"]);
        assert_eq!(ids("restart", None), ["b"]);
        assert_eq!(
            ids("web", Some(MachineEventKind::Failure)),
            Vec::<String>::new()
        );
    }

    #[test]
    fn the_foot_says_in_a_line_how_far_back_the_histories_hold() {
        use MachineEventSource as S;
        let at = |day: i64| {
            jiff::civil::date(2026, 12, 1)
                .at(12, 0, 0, 0)
                .to_zoned(jiff::tz::TimeZone::system())
                .unwrap()
                .checked_add(jiff::Span::new().days(day))
                .unwrap()
                .timestamp()
                .as_millisecond() as u64
        };
        let held = |source, from, unread| Held {
            source,
            from,
            unread,
        };
        let (reach_line, unread) = reach(&[
            held(S::SystemdJournal, Some(at(-58)), false),
            held(S::SetupHistory, Some(at(-24)), false),
            held(S::JobRecords, Some(at(13)), false),
            held(S::BootCheck, Some(at(16)), false),
            held(S::SoftwareReading, None, true),
        ]);
        assert_eq!(
            reach_line.as_deref(),
            Some("Holds from 4 Oct; job records from 14 Dec")
        );
        assert_eq!(unread.as_deref(), Some("Software reading not read"));
        // Where the histories hold 90 days, the foot says nothing.
        let (reach_line, unread) = reach(&[held(S::SystemdJournal, None, false)]);
        assert_eq!((reach_line, unread), (None, None));
    }

    #[test]
    fn a_card_reads_the_log_of_a_service_and_never_a_private_ones() {
        use ahjo_host_contract::process::ProcessManager as M;
        let mut e = event("a", 0, MachineEventKind::Failure, "x failed");
        e.unit = Some("x.service".into());
        e.manager = Some(M::System);
        e.process = Some("system/x.timer".into());
        assert_eq!(log_of(&e).as_deref(), Some("system/x.service"));
        e.manager = None;
        assert_eq!(log_of(&e), None, "a timer has no log of its own here");
        e.process = Some("user/x.service".into());
        assert_eq!(log_of(&e).as_deref(), Some("user/x.service"));
        e.is_private = true;
        assert_eq!(log_of(&e), None);
    }

    #[test]
    fn what_is_sent_names_the_event_and_never_more_than_the_node_said() {
        let mut e = event("a", 0, MachineEventKind::Failure, "desk failed");
        e.is_private = true;
        e.detail = "desk@x.service failed. It is a private workspace's unit.".into();
        let r = reference("landmass (WSL)", &e);
        assert!(
            r.contains("desk failed") && r.contains("Event id: a"),
            "{r}"
        );
        assert!(r.contains(&e.detail));
        assert!(r.contains("Owner: landmass-host"));
    }
}
