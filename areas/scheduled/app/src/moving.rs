//! Moving a send by dragging it on the week (AH84 Q5): whether a send
//! drags, what its drop proposes, the question Only this send or Every
//! send at the drop with the week previewing each answer, and the one
//! command the answer makes. A prompt that sends once moves with no
//! question. Escape or a press outside makes no command, and the week is
//! drawn from what the node said again.
//!
//! The preview is the prompt as the answer would leave it, gathered as
//! the page gathers any prompt, so what the week shows is what the
//! command saves.

use std::rc::Rc;

use ahjo_app_kit::frame::Status;
use ahjo_app_kit::popup::{self, CardAct, Popup, PopupId, Spot};
use ahjo_app_kit::theme::{size, theme};
use ahjo_app_kit::widgets::calendar::Dropped;
use ahjo_core::NodeId;
use ahjo_core::unanswered::NotConfirmed;
use ahjo_scheduled_contract::commands::{ScheduledEdit, ScheduledMoveSend, ScheduledPromptResult};
use ahjo_scheduled_contract::schedule::{self, FARTHEST_MOVE, SendChange};
use ahjo_scheduled_contract::{ChangedSend, ScheduledPrompt, USER};
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Styled,
    Window, div, px,
};
use jiff::{SignedDuration, Timestamp, Zoned};

use crate::form::{Mode, PromptForm, Save, ScheduleForm, describe};
use crate::ops::{Kind, Occurrence, OperationKey, Ops};
use crate::page::ScheduledPage;

/// The two answers to a drop of a repeating prompt's send.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Choice {
    /// Only the dropped send goes at the new time.
    Only,
    /// The schedule moves, and every send with it.
    Every,
}

impl Choice {
    fn words(self) -> &'static str {
        match self {
            Choice::Only => "Only this send",
            Choice::Every => "Every send",
        }
    }
}

/// What a drop proposes.
#[derive(Debug)]
pub(crate) enum Proposed {
    /// Dropped where it was: nothing to do.
    Nothing,
    /// A prompt that sends once: its schedule, moved, with no question.
    Once(Box<ScheduleForm>),
    /// A repeating prompt's send: the question, and what each answer does.
    Ask(Box<Proposal>),
}

/// A drop of one send of a repeating prompt, and what each answer would
/// do, or why it cannot.
#[derive(Clone, Debug)]
pub(crate) struct Proposal {
    pub key: OperationKey,
    /// The prompt as read when it was dropped.
    pub prompt: ScheduledPrompt,
    /// The send: its own time, and where it went before the drop.
    pub nominal: Timestamp,
    pub from: Timestamp,
    /// Where it was dropped, in the calendar's zone.
    pub to: Zoned,
    /// Only this send: the prompt's changed sends with it moved.
    pub only: Result<Vec<ChangedSend>, String>,
    /// Every send: the schedule, moved.
    pub every: Result<ScheduleForm, String>,
}

/// What a move depends on of the prompt's node.
#[derive(Clone, Copy)]
pub(crate) struct OnNode<'a> {
    /// It moves a single send.
    pub moves: bool,
    /// Its own time zone, where it says.
    pub zone: Option<&'a str>,
}

/// What a drop of `prompt`'s send (its own time `nominal`, going at
/// `from`) on `dropped` proposes, on `node`. Refused with the words why
/// when the drop names no one time (the clock skips it or shows it
/// twice), a time gone, or a time neither answer can make.
pub(crate) fn propose(
    key: &OperationKey,
    prompt: &ScheduledPrompt,
    nominal: Timestamp,
    from: Timestamp,
    dropped: &Dropped,
    node: OnNode<'_>,
    now: Timestamp,
) -> Result<Proposed, String> {
    let to = dropped.instant()?;
    let at = to.timestamp();
    if at == from {
        return Ok(Proposed::Nothing);
    }
    if at <= now {
        return Err(format!("{} has passed", to.strftime("%H:%M on %a %-d %b")));
    }
    let form = ScheduleForm::of(&prompt.schedule, node.zone);
    if form.mode == Mode::Once {
        return form
            .moved(from, at)
            .map(|form| Proposed::Once(Box::new(form)))
            .ok_or_else(|| "its schedule is edited, not dragged".into());
    }
    let proposal = Proposal {
        key: key.clone(),
        prompt: prompt.clone(),
        nominal,
        from,
        only: only(prompt, nominal, at, node.moves, now),
        every: every(prompt, &form, nominal, at),
        to,
    };
    if let (Err(only), Err(every)) = (&proposal.only, &proposal.every) {
        return Err(format!("only this send: {only}; every send: {every}"));
    }
    Ok(Proposed::Ask(Box::new(proposal)))
}

/// The prompt's changed sends with the one at `nominal` going at `to`, as
/// the node would keep them, or why it would refuse.
fn only(
    prompt: &ScheduledPrompt,
    nominal: Timestamp,
    to: Timestamp,
    moves: bool,
    now: Timestamp,
) -> Result<Vec<ChangedSend>, String> {
    if !moves {
        return Err("this node does not move one send alone".into());
    }
    schedule::movable(&prompt.schedule).map_err(|e| e.0)?;
    let far = to.duration_since(nominal).abs();
    if far > FARTHEST_MOVE {
        return Err(format!(
            "a send moves at most {} days from its own time",
            FARTHEST_MOVE.as_hours() / 24
        ));
    }
    let mut changes = prompt.send_changes().map_err(|e| e.0)?;
    changes
        .set(&prompt.schedule, nominal, SendChange::MoveTo(to), now)
        .map_err(|e| e.0)?;
    Ok(changes
        .iter()
        .map(|(nominal, change)| ChangedSend { nominal, change })
        .collect())
}

/// The schedule moved as its preset reads the drop, or why not: it has
/// moved sends a new schedule would leave behind, it is not a preset, or
/// as moved it would not send at the time dropped on (a weekday schedule
/// dropped on a Saturday).
fn every(
    prompt: &ScheduledPrompt,
    form: &ScheduleForm,
    nominal: Timestamp,
    to: Timestamp,
) -> Result<ScheduleForm, String> {
    if !prompt.changed_sends.is_empty() {
        return Err("its moved sends would be left behind; put them back first".into());
    }
    let moved = form
        .moved(nominal, to)
        .ok_or("its schedule is edited, not dragged")?;
    if moved == *form {
        return Err("every send already goes at that time of day".into());
    }
    if let Some(why) = moved.error() {
        return Err(why.trim_end_matches('.').to_lowercase());
    }
    let s = moved
        .read_schedule()
        .ok_or("its node does not say its time zone")?;
    let before = to.checked_sub(SignedDuration::from_secs(1)).unwrap_or(to);
    if schedule::next_send(&s, before).ok() != Some(to) {
        return Err(format!("{} does not send then", describe(&s)));
    }
    Ok(moved)
}

/// The edit that moves `prompt`'s schedule to `moved` and nothing else:
/// its name, text and sessions stay as they are on the node, not as read
/// here, and the node refuses it if the prompt changed since it was read.
fn every_edit(
    node: &str,
    prompt: &ScheduledPrompt,
    moved: &ScheduleForm,
) -> Result<ScheduledEdit, &'static str> {
    let mut form = PromptForm::edit(node, prompt, moved.node_zone.as_deref());
    if *moved == form.schedule {
        return Err("its schedule would not change");
    }
    if let Some(why) = moved.error() {
        return Err(why);
    }
    form.schedule = moved.clone();
    let Save::Edit(mut edit) = form.save() else {
        return Err("the prompt read is not one to edit");
    };
    edit.name = None;
    edit.prompt = None;
    edit.sessions = None;
    edit.updated_at = Some(prompt.updated_at);
    Ok(edit)
}

impl Proposal {
    /// The prompt as `choice` would leave it; an answer that cannot be
    /// made leaves it as it is.
    pub(crate) fn preview(&self, choice: Choice, now: Timestamp) -> ScheduledPrompt {
        let mut p = self.prompt.clone();
        match (choice, &self.only, &self.every) {
            (Choice::Only, Ok(changes), _) => p.changed_sends = changes.clone(),
            (Choice::Every, _, Ok(form)) => {
                p.schedule = form.schedule();
                p.next_send = form
                    .read_schedule()
                    .and_then(|s| schedule::next_send(&s, now).ok());
            }
            _ => {}
        }
        p
    }

    /// The drop in a line: the send's day and time, where it goes, and
    /// its schedule ("Wed 9 Dec · 07:30 → 10:00 · Weekdays at 07:30").
    pub(crate) fn words(&self) -> String {
        let from = self.from.to_zoned(self.to.time_zone().clone());
        let to = if from.date() == self.to.date() {
            self.to.strftime("%H:%M").to_string()
        } else {
            self.to.strftime("%a %-d %b %H:%M").to_string()
        };
        format!(
            "{} → {to} · {}",
            from.strftime("%a %-d %b · %H:%M"),
            describe(&self.prompt.schedule)
        )
    }

    /// The command Only this send makes.
    fn only_command(&self) -> ScheduledMoveSend {
        ScheduledMoveSend {
            id: self.prompt.id.clone(),
            nominal: self.nominal,
            effective: self.from,
            updated_at: self.prompt.updated_at,
            to: self.to.timestamp(),
            by: Some(USER.into()),
        }
    }
}

/// A drop being asked about: the proposal, the answer pointed at, and the
/// week as each answer would leave it.
pub(crate) struct Moving {
    pub proposal: Proposal,
    /// The answer the keyboard points at, and the one under the pointer,
    /// which goes first while it is there: leaving it points where the
    /// keyboard did.
    keyed: Option<Choice>,
    hovered: Option<Choice>,
    only: Rc<Ops>,
    every: Option<Rc<Ops>>,
    popup: Option<PopupId>,
    opened: u64,
}

impl Moving {
    /// The answer pointed at: under the pointer, else where the keyboard
    /// points.
    pub(crate) fn pointed(&self) -> Option<Choice> {
        self.hovered.or(self.keyed)
    }
}

impl ScheduledPage {
    /// Whether a prompt's send at `start` drags: it is coming, will go
    /// out (on, not paused, not held), no other drop is being asked
    /// about, and an answer could move it: a once to its new time, or a
    /// repeating prompt's send alone (where its node moves single sends)
    /// or with every send (where its schedule is a preset with no moved
    /// sends).
    pub(crate) fn moves(&self, key: &OperationKey, start: Timestamp) -> bool {
        if key.kind != Kind::Prompt || start <= Timestamp::now() || self.moving.is_some() {
            return false;
        }
        let Some(p) = self.readings.prompt(&key.node, &key.id) else {
            return false;
        };
        // Only a send that will go out moves: a save clears a hold, so
        // dragging a held send would release it.
        if !p.live() || !p.held.is_empty() {
            return false;
        }
        let form = ScheduleForm::of(&p.schedule, self.readings.node_zone(&key.node));
        let preset = form.moved(start, start).is_some();
        let alone = self.capable.get(&key.node).is_some_and(|c| c.moves)
            && schedule::movable(&p.schedule).is_ok();
        match form.mode {
            Mode::Once => preset,
            _ => alone || (preset && p.changed_sends.is_empty()),
        }
    }

    /// The operations the views draw: the week as the pointed answer
    /// would leave it while a drop is asked about, else as read.
    pub(crate) fn shown_ops(&self) -> Rc<Ops> {
        match &self.moving {
            Some(m) if m.pointed() == Some(Choice::Every) && m.every.is_some() => {
                m.every.clone().expect("checked")
            }
            Some(m) => m.only.clone(),
            None => self.readings.ops(),
        }
    }

    /// Whether `o` is drawn where the answer pointed at would put it, not
    /// where it goes now.
    pub(crate) fn proposed(&self, o: &Occurrence) -> bool {
        self.moving
            .as_ref()
            .is_some_and(|m| m.proposal.key == o.key)
            && !self
                .readings
                .ops()
                .occurrences
                .iter()
                .any(|a| a.key == o.key && a.start == o.start)
    }

    /// While a move is asked about, its prompt's sends as read that `shown`
    /// (the week as the answer pointed at would leave it) does not have:
    /// where they were.
    pub(crate) fn ghosts(&self, read: &Ops, shown: &Ops) -> Vec<Occurrence> {
        let Some(m) = &self.moving else {
            return vec![];
        };
        read.occurrences
            .iter()
            .filter(|o| o.key == m.proposal.key && o.nominal.is_some())
            .filter(|o| {
                !shown
                    .occurrences
                    .iter()
                    .any(|s| s.key == o.key && s.start == o.start)
            })
            .cloned()
            .collect()
    }

    /// A send of `key` that went at `from`, dropped: a once moves; a
    /// repeating prompt's send asks Only this send or Every send in a
    /// card at the drop. A drop that names no one time, or one neither
    /// answer can make, moves nothing, and the status line says why.
    pub(crate) fn dropped(
        &mut self,
        key: OperationKey,
        from: Timestamp,
        dropped: Dropped,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ops = self.readings.ops();
        let (Some(prompt), Some(sent)) = (
            self.readings.prompt(&key.node, &key.id).cloned(),
            ops.occurrences
                .iter()
                .find(|o| o.key == key && o.start == from),
        ) else {
            return;
        };
        let nominal = sent.nominal.unwrap_or(from);
        let moves = self.capable.get(&key.node).is_some_and(|c| c.moves);
        let zone = self.readings.node_zone(&key.node);
        let now = Timestamp::now();
        match propose(
            &key,
            &prompt,
            nominal,
            from,
            &dropped,
            OnNode { moves, zone },
            now,
        ) {
            Err(why) => self
                .host
                .report(Status::failure(format!("Not moved: {why}.")), cx),
            Ok(Proposed::Nothing) => {}
            Ok(Proposed::Once(form)) => self.move_every(key, &prompt, *form, cx),
            Ok(Proposed::Ask(proposal)) => {
                self.ask_move(*proposal, Spot::thing(dropped.bounds), window, cx)
            }
        }
        cx.notify();
    }

    /// Opens the question beside `spot`, the slot dropped on, the week
    /// showing the send there.
    fn ask_move(
        &mut self,
        proposal: Proposal,
        spot: Spot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = Timestamp::now();
        let gather = |choice| {
            Rc::new(
                self.readings
                    .gathered_with(&proposal.key.node, &proposal.preview(choice, now)),
            )
        };
        let only = gather(Choice::Only);
        let every = proposal.every.is_ok().then(|| gather(Choice::Every));
        self.moves_opened += 1;
        let opened = self.moves_opened;
        self.moving = Some(Moving {
            proposal,
            keyed: None,
            hovered: None,
            only,
            every,
            popup: None,
            opened,
        });
        let view = popup::drawn(&cx.entity(), |p: &mut Self, w, cx| p.move_card(w, cx), cx);
        let closed = cx.entity().downgrade();
        let id = self.host.popup(
            Popup::beside(spot, view)
                .focus(self.move_focus.clone())
                .on_dismiss(move |_, cx| {
                    let _ = closed.update(cx, |p, cx| p.move_closed(opened, cx));
                }),
            cx,
        );
        if let Some(m) = self.moving.as_mut() {
            m.popup = id;
        }
        window.focus(&self.move_focus, cx);
    }

    /// The question's popup closed (Escape, a press outside, an answer):
    /// the week is as read again.
    fn move_closed(&mut self, opened: u64, cx: &mut Context<Self>) {
        if self.moving.as_ref().is_some_and(|m| m.opened == opened) {
            self.moving = None;
        }
        cx.notify();
    }

    /// The keyboard points at `choice`, the week showing what it does.
    fn key_to(&mut self, choice: Option<Choice>, cx: &mut Context<Self>) {
        if let Some(m) = self.moving.as_mut() {
            m.keyed = choice;
            m.hovered = None;
            cx.notify();
        }
    }

    /// The pointer came onto `choice` (`on`) or left it.
    fn hover(&mut self, choice: Choice, on: bool, cx: &mut Context<Self>) {
        if let Some(m) = self.moving.as_mut() {
            match on {
                true => m.hovered = Some(choice),
                false if m.hovered == Some(choice) => m.hovered = None,
                false => return,
            }
            cx.notify();
        }
    }

    /// The answer, if it can be made: the question closes and one command
    /// goes. A prompt changed since the drop is not moved: the drop is
    /// asked again.
    fn choose(&mut self, choice: Choice, cx: &mut Context<Self>) {
        let Some(m) = self.moving.take() else {
            return;
        };
        let p = &m.proposal;
        if let Some(id) = m.popup {
            self.host.close_popup(id, cx);
        }
        // Each command carries the prompt as read at the drop: the node
        // refuses it if the prompt changed since.
        match (choice, &p.only, &p.every) {
            (Choice::Only, Ok(_), _) => self.move_only(m.proposal, cx),
            (Choice::Every, _, Ok(form)) => {
                let form = form.clone();
                self.move_every(p.key.clone(), &p.prompt.clone(), form, cx)
            }
            (choice, _, _) => self.host.report(
                Status::failure(format!(
                    "Not moved: {} cannot be made here.",
                    choice.words()
                )),
                cx,
            ),
        }
        cx.notify();
    }

    /// The question at the drop: the two answers side by side, each with
    /// its letter; one that cannot be made says why instead. Pointing at
    /// Every send (the pointer on it, or Tab to it) shows every send
    /// moved; Enter takes the answer pointed at.
    pub(crate) fn move_card(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let m = self.moving.as_ref()?;
        let t = theme(cx).clone();
        let p = &m.proposal;
        let me = cx.entity().downgrade();
        let act = |choice: Choice, id: &'static str, label: &'static str, key: char| {
            let (run, hover) = (me.clone(), me.clone());
            CardAct::new(id, label, move |_, cx| {
                let _ = run.update(cx, |p, cx| p.choose(choice, cx));
            })
            .key(key)
            .pointed(m.pointed() == Some(choice))
            .on_hover(move |on, _, cx| {
                let _ = hover.update(cx, |p, cx| p.hover(choice, on, cx));
            })
        };
        let mut acts = vec![];
        let mut why = vec![];
        match &p.only {
            Ok(_) => acts.push(act(Choice::Only, "move-only", "Only this send", 'o')),
            Err(e) => why.push(format!("Only this send: {e}.")),
        }
        match &p.every {
            Ok(_) => acts.push(act(Choice::Every, "move-every", "Every send", 'e')),
            Err(e) => why.push(format!("Every send: {e}.")),
        }
        let open: Vec<Choice> = [
            (Choice::Only, p.only.is_ok()),
            (Choice::Every, p.every.is_ok()),
        ]
        .into_iter()
        .filter_map(|(c, ok)| ok.then_some(c))
        .collect();
        let head = div()
            .font_weight(gpui::FontWeight::BOLD)
            .child("Move only this send, or every send?");
        let body = div()
            .flex()
            .flex_col()
            .gap(px(size::HEAD_GAP))
            .text_size(px(size::SMALL))
            .child(
                div()
                    .debug_selector(|| "move-words".into())
                    .text_color(t.text2)
                    .child(p.words()),
            )
            .children(why.into_iter().map(|w| {
                div()
                    .debug_selector(|| "move-why".into())
                    .text_color(t.text2)
                    .child(w)
            }))
            .child(div().text_color(t.dim).child("Esc puts it back."));
        let keys = cx.entity().downgrade();
        let card = popup::card(&t, "move-card", &self.move_focus, head, body, None, acts)
            .debug_selector(|| "move-card".into())
            .w(px(crate::tokens::CARD_W))
            .text_color(t.text)
            .on_key_down(move |e: &KeyDownEvent, _, cx| {
                let key = e.keystroke.key.as_str();
                let _ = keys.update(cx, |page, cx| {
                    let pointed = page.moving.as_ref().and_then(Moving::pointed);
                    let at = pointed.and_then(|c| open.iter().position(|o| *o == c));
                    let step = |by: isize| {
                        let n = open.len() as isize;
                        let i = match at {
                            Some(i) => (i as isize + by).rem_euclid(n),
                            None if by > 0 => 0,
                            None => n - 1,
                        };
                        open.get(i as usize).copied()
                    };
                    match key {
                        "tab" if e.keystroke.modifiers.shift => page.key_to(step(-1), cx),
                        "tab" | "right" | "down" => page.key_to(step(1), cx),
                        "left" | "up" => page.key_to(step(-1), cx),
                        "enter" => match pointed {
                            Some(c) => page.choose(c, cx),
                            None => return,
                        },
                        _ => return,
                    }
                    cx.stop_propagation();
                });
            });
        Some(card.into_any_element())
    }

    /// Only this send: the node moves it ([`ScheduledMoveSend`]), and the
    /// prompt is shown as it answers; refused, the week stays as read and
    /// the status line says why.
    fn move_only(&mut self, proposal: Proposal, cx: &mut Context<Self>) {
        let node = proposal.key.node.clone();
        let words = proposal.words();
        let command = proposal.only_command();
        self.moves_asked += 1;
        let asked = self.moves_asked;
        let at = node.clone();
        self.change(
            &at,
            command,
            move |page: &mut Self, answer: Result<ScheduledPromptResult, NotConfirmed>, cx| {
                page.moved(
                    &node,
                    asked,
                    answer,
                    &format!("Moved this send: {words}."),
                    cx,
                )
            },
            cx,
        );
    }

    /// Every send: the schedule moved through the node's edit, as a once
    /// moves too.
    fn move_every(
        &mut self,
        key: OperationKey,
        prompt: &ScheduledPrompt,
        moved: ScheduleForm,
        cx: &mut Context<Self>,
    ) {
        let mut edit = match every_edit(&key.node, prompt, &moved) {
            Ok(edit) => edit,
            Err(why) => {
                self.host.report(
                    Status::failure(format!("Not moved: {}.", why.trim_end_matches('.'))),
                    cx,
                );
                return;
            }
        };
        edit.reads = self.reads(&key.node);
        let when = describe(&moved.schedule());
        let node = key.node.clone();
        self.moves_asked += 1;
        let asked = self.moves_asked;
        let at = node.clone();
        self.change(
            &at,
            edit,
            move |page: &mut Self, answer: Result<ScheduledPromptResult, NotConfirmed>, cx| {
                page.moved(&node, asked, answer, &format!("Moved: {when}."), cx)
            },
            cx,
        );
    }

    /// A move's answer: the prompt as the node keeps it, or why not, the
    /// node read again so the week is its word. A move dropped again
    /// before this answer came is the one to show.
    fn moved(
        &mut self,
        node: &str,
        asked: u64,
        answer: Result<ScheduledPromptResult, NotConfirmed>,
        done: &str,
        cx: &mut Context<Self>,
    ) {
        if asked != self.moves_asked {
            self.read(node, cx);
            return;
        }
        match answer {
            Ok(saved) => {
                let asks = self
                    .readings
                    .put(node, saved.scheduled_prompt, Timestamp::now());
                self.host.toast(done, cx);
                self.ask(asks, cx);
            }
            Err(e) => {
                let status = Status::not_confirmed("Not moved", &e, &NodeId(node.into()));
                self.host.report(status, cx);
                self.read(node, cx);
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use ahjo_app_kit::widgets::calendar::Days;
    use gpui::{Bounds, point, px, size};
    use jiff::civil::{DateTime, date};
    use jiff::tz::TimeZone;

    use super::*;
    use crate::ops::{Read, Window};

    fn on(moves: bool) -> OnNode<'static> {
        OnNode { moves, zone: None }
    }

    fn helsinki() -> TimeZone {
        TimeZone::get("Europe/Helsinki").unwrap()
    }

    fn at(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    /// A prompt on `cron` in Helsinki, with `changed` sends.
    fn prompt(cron: &str, changed: &str) -> ScheduledPrompt {
        serde_json::from_str(&format!(
            r#"{{"id":"p","name":"p","prompt":"Say","targets":[{{"session_name":"ops"}}],
            "schedule":{{"type":"cron","expression":"{cron}","timezone":"Europe/Helsinki"}},
            "enabled":true,"paused":false,"changed_sends":{changed},
            "created_at":"2026-10-01T00:00:00Z","updated_at":"2026-10-01T00:00:00Z"}}"#
        ))
        .unwrap()
    }

    fn key() -> OperationKey {
        OperationKey {
            node: "n".into(),
            kind: Kind::Prompt,
            id: "p".into(),
        }
    }

    /// A drop on the wall-clock time `civil` in Helsinki.
    fn drop_on(civil: &str) -> Dropped {
        Dropped {
            at: civil.parse::<DateTime>().unwrap(),
            zone: helsinki(),
            bounds: Bounds::new(point(px(0.), px(0.)), size(px(10.), px(10.))),
        }
    }

    /// The week of 19 to 25 October 2026 in Helsinki, whose Sunday's
    /// summer time ends at 04:00 (03:00 to 04:00 comes twice).
    fn week() -> Days {
        Days::new(date(2026, 10, 19), 7, helsinki())
    }

    const NOW: &str = "2026-10-18T12:00:00Z";

    /// Where `p`'s sends go in the week, as the page draws them.
    fn sends(p: &ScheduledPrompt) -> Vec<Timestamp> {
        let read = Read {
            prompts: vec![("n", p)],
            ..Read::default()
        };
        Ops::gather(&read, Window::new(week(), at(NOW)))
            .occurrences
            .iter()
            .map(|o| o.start)
            .collect()
    }

    fn ask(p: &ScheduledPrompt, nominal: &str, to: &str, moves: bool) -> Proposal {
        match propose(
            &key(),
            p,
            at(nominal),
            at(nominal),
            &drop_on(to),
            on(moves),
            at(NOW),
        ) {
            Ok(Proposed::Ask(proposal)) => *proposal,
            other => panic!("{other:?}"),
        }
    }

    /// The fold's second 03:30 is its own send; Only this send moves it,
    /// by its own instant, and the first 03:30 stays.
    #[test]
    fn only_moves_the_second_fold_send_to_an_ordinary_slot() {
        let p = prompt("30 3 * * *", "[]");
        let (first, second) = ("2026-10-25T00:30:00Z", "2026-10-25T01:30:00Z");
        assert!(sends(&p).contains(&at(first)) && sends(&p).contains(&at(second)));
        let proposal = ask(&p, second, "2026-10-25T10:00", true);
        let command = proposal.only_command();
        assert_eq!(command.nominal, at(second));
        assert_eq!(command.to, at("2026-10-25T08:00:00Z"));
        let after = sends(&proposal.preview(Choice::Only, at(NOW)));
        assert!(after.contains(&at(first)), "{after:?}");
        assert!(!after.contains(&at(second)), "{after:?}");
        assert!(after.contains(&at("2026-10-25T08:00:00Z")), "{after:?}");
        assert_eq!(after.len(), sends(&p).len());
    }

    /// A drop on a time the clock skips or shows twice names no one time:
    /// nothing is proposed, and the words say which.
    #[test]
    fn a_gap_or_fold_destination_proposes_nothing() {
        let p = prompt("30 7 * * *", "[]");
        let send = "2026-10-21T04:30:00Z";
        let refused = |to: &str| {
            propose(
                &key(),
                &p,
                at(send),
                at(send),
                &drop_on(to),
                on(true),
                at(NOW),
            )
            .unwrap_err()
        };
        assert!(refused("2026-10-25T03:30").contains("twice"));
        let spring = "2026-03-29T03:30".parse::<DateTime>().unwrap();
        assert!(
            Dropped {
                at: spring,
                ..drop_on("2026-03-29T10:00")
            }
            .instant()
            .unwrap_err()
            .contains("skips")
        );
    }

    /// Every send previews the schedule the edit saves: the same rule in
    /// the schedule's zone, so its sends keep their wall-clock time across
    /// the change of summer time.
    #[test]
    fn every_previews_the_saved_rule_across_summer_time() {
        let p = prompt("30 7 * * *", "[]");
        let proposal = ask(&p, "2026-10-21T04:30:00Z", "2026-10-21T10:00", true);
        let form = proposal.every.clone().unwrap();
        let saved = every_edit("n", &p, &form).unwrap();
        assert_eq!(saved.cron.as_deref(), Some("0 10 * * *"));
        // The cadence alone, refused if the prompt changed since it was read.
        assert_eq!(
            (&saved.name, &saved.prompt, &saved.sessions),
            (&None, &None, &None)
        );
        assert_eq!(saved.updated_at, Some(p.updated_at));
        assert_eq!(saved.timezone.as_deref(), Some("Europe/Helsinki"));
        let preview = proposal.preview(Choice::Every, at(NOW));
        let after = sends(&preview);
        assert_eq!(after.len(), 7);
        for send in &after {
            let local = send.to_zoned(helsinki());
            assert_eq!((local.hour(), local.minute()), (10, 0), "{send}");
        }
        assert_eq!(after[6], at("2026-10-25T08:00:00Z"), "after the change");
        let (rule, _) = schedule::sends_between(
            &preview.schedule,
            None,
            at("2026-10-18T21:00:00Z"),
            at("2026-10-25T22:00:00Z"),
            10,
        );
        assert_eq!(after, rule);
    }

    /// An answer that cannot be made says why, and never becomes the
    /// other: a node that does not move one send, a weekday schedule
    /// dropped on a Saturday, moved sends a new schedule would leave, or a
    /// send taken further than a week.
    #[test]
    fn an_answer_that_cannot_be_made_says_why() {
        let weekdays = prompt("30 7 * * 1-5", "[]");
        let wed = "2026-10-21T04:30:00Z";
        let off = ask(&weekdays, wed, "2026-10-21T10:00", false);
        assert!(off.only.unwrap_err().contains("does not move one send"));
        assert!(off.every.is_ok());
        let saturday = ask(&weekdays, wed, "2026-10-24T10:00", true);
        assert!(saturday.only.is_ok());
        assert!(
            saturday.every.unwrap_err().contains("does not send then"),
            "a weekday rule promises no Saturday"
        );
        let moved = prompt(
            "30 7 * * *",
            r#"[{"nominal":"2026-10-22T04:30:00Z","change":{"move_to":"2026-10-22T09:00:00Z"}}]"#,
        );
        let both = ask(&moved, wed, "2026-10-21T10:00", true);
        assert!(both.every.unwrap_err().contains("left behind"));
        assert!(both.only.is_ok());
        let refused = propose(
            &key(),
            &moved,
            at(wed),
            at(wed),
            &drop_on("2026-10-21T10:00"),
            on(false),
            at(NOW),
        )
        .unwrap_err();
        assert!(refused.contains("only this send") && refused.contains("every send"));
        let daily = prompt("30 7 * * *", "[]");
        let far = ask(&daily, "2026-10-19T04:30:00Z", "2026-10-26T10:00", true);
        assert!(far.only.unwrap_err().contains("at most 7 days"));
    }

    /// A once moves with no question; dropped where it was, nothing.
    #[test]
    fn a_once_moves_without_asking_and_a_drop_in_place_does_nothing() {
        let mut once = prompt("30 7 * * *", "[]");
        once.schedule = ahjo_scheduled_contract::Schedule {
            kind: "once".into(),
            at: Some(at("2026-10-21T04:30:00Z")),
            timezone: "Europe/Helsinki".into(),
            ..Default::default()
        };
        let send = at("2026-10-21T04:30:00Z");
        let to = drop_on("2026-10-21T10:00");
        match propose(&key(), &once, send, send, &to, on(false), at(NOW)) {
            Ok(Proposed::Once(form)) => {
                assert_eq!(form.schedule().at, Some(at("2026-10-21T07:00:00Z")))
            }
            other => panic!("{other:?}"),
        }
        let daily = prompt("30 7 * * *", "[]");
        let here = drop_on("2026-10-21T07:30");
        assert!(matches!(
            propose(&key(), &daily, send, send, &here, on(true), at(NOW)),
            Ok(Proposed::Nothing)
        ));
    }

    /// A daily send dropped on another day at its own time: every send
    /// already goes then, and that day's own send is there, so neither
    /// answer moves anything and the drop says why.
    #[test]
    fn a_drop_that_changes_nothing_offers_nothing() {
        let daily = prompt("30 7 * * *", "[]");
        let wed = "2026-10-21T04:30:00Z";
        let refused = propose(
            &key(),
            &daily,
            at(wed),
            at(wed),
            &drop_on("2026-10-22T07:30"),
            on(true),
            at(NOW),
        )
        .unwrap_err();
        assert!(refused.contains("already goes"), "{refused}");
    }

    /// Every send previews the sends to come: those gone by, drawn from
    /// what happened, stay where they were.
    #[test]
    fn every_moves_only_the_sends_to_come() {
        let mut p = prompt("30 7 * * *", "[]");
        p.recent_sends = [
            "2026-10-19T04:30:00Z",
            "2026-10-20T04:30:00Z",
            "2026-10-21T04:30:00Z",
        ]
        .iter()
        .map(|t| {
            serde_json::from_value(serde_json::json!({
                "id": format!("s{t}"), "trigger": "schedule", "started_at": t,
                "finished_at": t, "status": "success"
            }))
            .unwrap()
        })
        .collect();
        let now = at("2026-10-21T12:00:00Z");
        let gathered = |p: &ScheduledPrompt| -> Vec<(Timestamp, crate::ops::State)> {
            let read = Read {
                prompts: vec![("n", p)],
                ..Read::default()
            };
            Ops::gather(&read, Window::new(week(), now))
                .occurrences
                .iter()
                .map(|o| (o.start, o.state))
                .collect()
        };
        let thu = at("2026-10-22T04:30:00Z");
        let proposal = match propose(
            &key(),
            &p,
            thu,
            thu,
            &drop_on("2026-10-22T10:00"),
            on(true),
            now,
        ) {
            Ok(Proposed::Ask(proposal)) => proposal,
            other => panic!("{other:?}"),
        };
        let (before, after) = (
            gathered(&p),
            gathered(&proposal.preview(Choice::Every, now)),
        );
        let gone = |v: &[(Timestamp, crate::ops::State)]| -> Vec<(Timestamp, crate::ops::State)> {
            v.iter().filter(|(t, _)| *t < now).copied().collect()
        };
        assert_eq!(gone(&before).len(), 3, "{before:?}");
        assert_eq!(gone(&after), gone(&before));
        for (t, _) in after.iter().filter(|(t, _)| *t >= now) {
            assert_eq!(t.to_zoned(helsinki()).hour(), 10, "{t}");
        }
    }
}
