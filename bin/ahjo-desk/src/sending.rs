//! His answers on their way to the desk. An answer leaves the column on the
//! key press and the next ask is in front at once; answers are posted one at
//! a time, in the order he gave them. One that says nothing of its own
//! (Answered elsewhere, Drop, Close work) waits out a short undo first: a
//! slip would close a round on nothing.
//!
//! The last one stands as a card at the foot of the list, or, with the list
//! out of sight, in a line over the answer's head, which moves nothing under
//! it. One the desk refused is on its ask's row again, with everything he
//! wrote; he stays where he is.

use crate::answer::{self, Draft, DraftKey, Gist, Verdict};
use crate::app::{DeskApp, Key, List};
use crate::desk;
use crate::model::{self, Ask};
use crate::moving::{Card, settle};
use crate::tokens::{self, CAP_TEXT, GAP, GAP_SMALL, META};
use crate::views::button;
use ahjo_app_kit::Error;
use ahjo_app_kit::frame::Status;
use ahjo_app_kit::theme::{Theme, alpha};
use ahjo_app_kit::widgets::kit::{self, Kind};
use gpui::{
    AnyElement, AnyWindowHandle, App, ClickEvent, Context, FontWeight, Hsla, IntoElement,
    PathBuilder, Window, canvas, div, point, prelude::*, px,
};
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant, SystemTime};

/// How he put an ask away.
#[derive(Clone, Debug, PartialEq)]
enum Way {
    Sent,
    Elsewhere,
    /// Unanswered: no answer goes, and no session is told.
    Dropped,
    /// Close work, and the sessions he was shown it would end.
    Closed(Vec<String>),
}

impl Way {
    fn waits_out_undo(&self) -> bool {
        *self != Way::Sent
    }

    /// What happened, once the desk has it.
    fn done(&self) -> &'static str {
        match self {
            Way::Sent => "Sent",
            Way::Elsewhere => "Answered elsewhere",
            Way::Dropped => "Dropped",
            Way::Closed(_) => "Closed",
        }
    }

    /// What happens while it can be taken back: not "Closed", which the desk
    /// does not have yet.
    fn undoable(&self) -> &'static str {
        match self {
            Way::Closed(_) => "Closing",
            way => way.done(),
        }
    }

    fn refused(&self) -> &'static str {
        match self {
            Way::Sent | Way::Elsewhere => "Not sent",
            Way::Dropped => "Not dropped",
            Way::Closed(_) => "Not closed",
        }
    }
}

/// An answer made and not yet on the desk.
struct Answer {
    key: Key,
    draft: DraftKey,
    revision: u64,
    marks: Vec<model::Mark>,
    /// His marks differ from the desk's, so they go first.
    changed: bool,
    payload: serde_json::Value,
    way: Way,
}

enum Stage {
    Undo(Instant),
    Sending,
    Sent {
        since: Instant,
        /// The session that was told.
        told: Option<String>,
    },
}

/// The last answer of this sitting, as the foot of the list shows it.
struct Latest {
    key: Key,
    draft: DraftKey,
    title: String,
    gist: Gist,
    way: Way,
    stage: Stage,
    /// When its card is at the foot of the list.
    lands: Instant,
}

/// What of his is on its way, and what came back.
#[derive(Default)]
pub struct Outgoing {
    undoable: Option<Answer>,
    /// Which undo is under way: the time of one before it ends nothing.
    undo: u64,
    line: VecDeque<Answer>,
    /// One at a time to each desk.
    posting: Vec<DraftKey>,
    /// Why the desk did not take an answer, until he sends it again.
    refused: HashMap<DraftKey, String>,
    latest: Option<Latest>,
    /// What follows answers the desks have, under way: their sessions told,
    /// a closed work's sessions ended.
    following: usize,
    /// Those of them that are a note to a session.
    notes: usize,
    /// He is leaving, once what is on its way is done.
    leaving: Option<Leaving>,
}

/// How he leaves the Desk.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Leave {
    /// He closed its window.
    Close,
    /// He took an update, which starts it anew.
    Restart,
}

struct Leaving {
    how: Leave,
    window: AnyWindowHandle,
    /// What says so, and when it was said.
    words: &'static str,
    said: SystemTime,
}

impl Leave {
    /// What he hears when he leaves and something of his is not finished: the
    /// desk has all of it, and `only_notes` to sessions wait, or not.
    fn words(self, only_notes: bool) -> &'static str {
        match (self, only_notes) {
            (Leave::Close, false) => {
                "Finishing with your last answers, then closing. Close again to leave without them."
            }
            (Leave::Restart, false) => {
                "Finishing with your last answers, then restarting. Restart again to leave without them."
            }
            (Leave::Close, true) => {
                "The desk has your answers. Closing once their sessions are told. Close again to leave now, and they are not told."
            }
            (Leave::Restart, true) => {
                "The desk has your answers. Restarting once their sessions are told. Restart again to leave now, and they are not told."
            }
        }
    }
}

impl Outgoing {
    /// The answer drafted as `key` is being sent, or can still be undone.
    pub fn has(&self, key: &DraftKey) -> bool {
        self.posting.contains(key)
            || (self.line.iter().chain(&self.undoable)).any(|answer| answer.draft == *key)
    }

    /// Something of his is still to be done: an answer can be undone or is
    /// on its way, or what follows one is.
    pub fn is_busy(&self) -> bool {
        self.undoable.is_some()
            || !self.posting.is_empty()
            || !self.line.is_empty()
            || self.following > 0
    }

    /// The desks have all of his, and notes to sessions are still to go.
    fn has_only_notes(&self) -> bool {
        let is_sent = self.undoable.is_none() && self.posting.is_empty() && self.line.is_empty();
        is_sent && self.notes > 0 && self.following == self.notes
    }

    /// His last answer can still be taken back.
    pub fn can_undo(&self) -> bool {
        self.undoable.is_some()
    }
}

impl DeskApp {
    /// Sends his answer (his marks first when he changed them), and opens
    /// the next ask at once.
    pub fn send(&mut self, verdict: Verdict, cx: &mut Context<Self>) {
        if self.uploading() > 0 {
            return self.fail("Wait for the files to finish uploading", cx);
        }
        let Some((key, ask, at)) = self.answerable() else {
            return;
        };
        let draft = self.draft();
        let marks = draft.marks(&ask).to_vec();
        let payload = match answer::payload(&ask, &draft, verdict, marks.len()) {
            Ok(payload) => payload,
            Err(why) => {
                let why = Status::failure(why.message);
                self.unready = Some(why.at);
                return self.frame.update(cx, |f, cx| f.report(why, cx));
            }
        };
        let way = match verdict {
            Verdict::Elsewhere => Way::Elsewhere,
            Verdict::CloseWork => Way::Closed(self.ends().map(|e| e.shown()).unwrap_or_default()),
            _ => Way::Sent,
        };
        let answer = Answer {
            changed: draft.marks.as_ref().is_some_and(|m| *m != ask.marks),
            key,
            draft: at,
            revision: ask.revision,
            marks,
            payload,
            way,
        };
        self.put_away(answer, &ask, &draft, cx);
    }

    /// Drops the ask in front, unanswered: it leaves his list and nobody
    /// is told; its lead ends it later (ahjo-q1zg). His words, if he wrote
    /// any, go with it.
    pub fn drop_ask(&mut self, cx: &mut Context<Self>) {
        if self.uploading() > 0 {
            return self.fail("Wait for the files to finish uploading", cx);
        }
        // The desk takes no drop of a notice.
        let Some((key, ask, at)) = self.answerable().filter(|(_, ask, _)| !ask.is_notice()) else {
            return;
        };
        let draft = self.draft();
        let answer = Answer {
            changed: false,
            key,
            draft: at,
            revision: ask.revision,
            marks: vec![],
            payload: serde_json::Value::String(draft.words.trim().to_string()),
            way: Way::Dropped,
        };
        self.put_away(answer, &ask, &draft, cx);
    }

    /// The ask in front, when it takes an answer.
    fn answerable(&self) -> Option<(Key, Ask, DraftKey)> {
        let (key, ask) = (self.current.clone()?, self.current_ask()?.clone());
        let at = self.draft_key()?;
        (ask.is_open() && !self.outgoing.has(&at)).then_some((key, ask, at))
    }

    /// Puts the ask in front away with `answer`, and opens the one after it
    /// in the list, or else the one before.
    fn put_away(&mut self, answer: Answer, ask: &Ask, draft: &Draft, cx: &mut Context<Self>) {
        if let Some(at) = self.unready.take() {
            self.frame.update(cx, |f, cx| f.withdraw(at, cx));
        }
        let queue = self.queue();
        let next = queue
            .iter()
            .position(|k| *k == answer.key)
            .and_then(|i| queue.get(i + 1).or_else(|| queue.get(i.wrapping_sub(1))))
            .cloned();
        // Answering on before the undo ran out lets the waiting one go.
        self.let_go();
        let gesture = self.gesture_from_here(cx);
        self.outgoing.refused.remove(&answer.draft);
        let now = cx.background_executor().now();
        let undoable = answer.way.waits_out_undo();
        self.outgoing.latest = Some(Latest {
            key: answer.key.clone(),
            draft: answer.draft.clone(),
            title: ask.title.clone(),
            gist: Gist::of_draft(draft, ask),
            way: answer.way.clone(),
            stage: if undoable {
                Stage::Undo(now)
            } else {
                Stage::Sending
            },
            lands: match gesture {
                Some(_) if !undoable => now + Duration::from_millis(tokens::OPEN_MS),
                _ => now,
            },
        });
        if undoable {
            self.outgoing.undoable = Some(answer);
            self.wait_out(cx);
        } else {
            self.outgoing.line.push_back(answer);
        }
        self.open(next, cx);
        let card = if undoable { Card::Down } else { Card::Thrown };
        self.begin(gesture, true, card);
        self.post_next(cx);
    }

    /// The answer that could be undone goes now.
    fn let_go(&mut self) {
        let Some(answer) = self.outgoing.undoable.take() else {
            return;
        };
        if let Some(latest) = &mut self.outgoing.latest
            && latest.draft == answer.draft
        {
            latest.stage = Stage::Sending;
        }
        self.outgoing.line.push_back(answer);
    }

    /// Lets the answer that can be undone go when its time is up, the ring
    /// round Undo running down until then.
    fn wait_out(&mut self, cx: &mut Context<Self>) {
        self.outgoing.undo += 1;
        let undo = self.outgoing.undo;
        let until = Duration::from_millis(tokens::UNDO_MS);
        let step = Duration::from_millis(tokens::UNDO_STEP_MS);
        cx.spawn(async move |this, cx| {
            let started = cx.background_executor().now();
            loop {
                let left = until.saturating_sub(cx.background_executor().now() - started);
                cx.background_executor().timer(step.min(left)).await;
                let waits = this.update(cx, |app, cx| {
                    let outgoing = &app.outgoing;
                    if outgoing.undo != undo || outgoing.undoable.is_none() {
                        return false;
                    }
                    cx.notify();
                    let over = cx.background_executor().now() - started >= until;
                    if over {
                        app.let_go();
                        app.post_next(cx);
                    }
                    !over
                });
                if !matches!(waits, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Takes back the answer that can still be undone, and opens its ask
    /// again as he left it.
    pub fn undo_answer(&mut self, cx: &mut Context<Self>) {
        let Some(answer) = self.outgoing.undoable.take() else {
            return;
        };
        self.stays(cx);
        let gesture = self.gesture_from_here(cx);
        self.outgoing.latest = None;
        self.list = List::Waiting;
        let d = answer.key.0;
        self.only = self.only.filter(|only| *only == d);
        self.open(Some(answer.key), cx);
        self.carry_drafts(d, cx);
        self.begin(gesture, true, Card::Stays);
    }

    /// Posts the first answer in line to each desk that has none on its way:
    /// a slow desk holds up no other.
    fn post_next(&mut self, cx: &mut Context<Self>) {
        let Outgoing { line, posting, .. } = &mut self.outgoing;
        let mut next = vec![];
        for answer in std::mem::take(line) {
            if posting.iter().any(|at| at.0 == answer.draft.0) {
                line.push_back(answer);
            } else {
                posting.push(answer.draft.clone());
                next.push(answer);
            }
        }
        for answer in next {
            self.post(answer, cx);
        }
        cx.notify();
    }

    fn post(&mut self, answer: Answer, cx: &mut Context<Self>) {
        let (base, id, round) = answer.draft.clone();
        let Answer {
            key,
            draft,
            revision,
            marks,
            changed,
            payload,
            way,
        } = answer;
        let dropping = way == Way::Dropped;
        cx.spawn(async move |this, cx| {
            let sent = desk::off(async move {
                if dropping {
                    let words = payload.as_str().unwrap_or_default().to_string();
                    return desk::drop_ask(base, id, round, words).await;
                }
                if changed {
                    let (base, id) = (base.clone(), id.clone());
                    desk::save_marks(base, id, round, &marks, revision).await?;
                }
                desk::answer(base, id, payload).await
            })
            .await;
            // A row comes back only once the list is still, and he may send
            // another meanwhile.
            while sent.is_err()
                && let Ok(left) = this.update(cx, |app, cx| app.gesture_left(cx))
                && !left.is_zero()
            {
                cx.background_executor().timer(left).await;
            }
            let _ = this.update(cx, |app, cx| {
                match sent {
                    Ok(now) => app.answered_on_desk(&key, &draft, way, now, cx),
                    Err(e) => app.refused_by_desk(&key, &draft, &way, e, cx),
                }
                // Its round may have ended meanwhile.
                app.carry_drafts(key.0, cx);
                app.post_next(cx);
                app.leave_when_done(cx);
            });
        })
        .detach();
    }

    /// He leaves the Desk: whether it goes now. What he answered is done
    /// first, unless he leaves the same way again.
    pub(crate) fn leaves(&mut self, how: Leave, window: &Window, cx: &mut Context<Self>) -> bool {
        self.keep_drafts_last();
        if (self.outgoing.leaving.as_ref()).is_some_and(|leaving| leaving.how == how) {
            self.stays(cx);
            return true;
        }
        self.let_go();
        self.post_next(cx);
        if !self.is_busy() {
            return true;
        }
        self.stays(cx);
        let words = how.words(self.has_only_notes());
        let said = Status::lasting(words);
        self.outgoing.leaving = Some(Leaving {
            how,
            window: window.window_handle(),
            words,
            said: said.at,
        });
        self.frame.update(cx, |f, cx| f.report(said, cx));
        // A check of his work is heard to come out with the window behind,
        // one that came out before he left too.
        self.follow(cx);
        self.refresh_all(cx);
        false
    }

    /// He is leaving once what he did here is finished.
    pub(crate) fn is_leaving(&self) -> bool {
        self.outgoing.leaving.is_some()
    }

    /// Something he did here is not finished: an answer, a check of his
    /// work, or an answer handed to another session.
    fn is_busy(&self) -> bool {
        self.outgoing.is_busy() || self.is_checked() || !self.handing.is_empty()
    }

    /// A check of his work runs. A desk he turned off says no more of its own.
    fn is_checked(&self) -> bool {
        (self.checking.keys()).any(|key| self.desks[key.0].shown)
    }

    /// All that is not finished are notes to sessions: the desk has the rest.
    fn has_only_notes(&self) -> bool {
        self.outgoing.has_only_notes() && !self.is_checked() && self.handing.is_empty()
    }

    /// He does not leave after all: something wants him here.
    pub(crate) fn stays(&mut self, cx: &mut Context<Self>) {
        if let Some(leaving) = self.outgoing.leaving.take() {
            self.frame.update(cx, |f, cx| f.withdraw(leaving.said, cx));
            if self.behind {
                self.follow(cx);
            }
        }
    }

    /// Leaves as he asked, now that nothing of his is to be done.
    pub(crate) fn leave_when_done(&mut self, cx: &mut Context<Self>) {
        if self.is_busy() {
            return self.say_leaving(cx);
        }
        let Some(leaving) = self.outgoing.leaving.take() else {
            return;
        };
        self.frame.update(cx, |f, cx| f.withdraw(leaving.said, cx));
        self.keep_drafts_last();
        let updates = self.updates.clone();
        cx.defer(move |cx| {
            let _ = leaving
                .window
                .update(cx, |_, window, cx| match leaving.how {
                    Leave::Close => window.remove_window(),
                    Leave::Restart => updates.update(cx, |u, cx| u.restart(window, cx)),
                });
        });
    }

    /// Says what he leaves without now, when that has changed since he heard.
    fn say_leaving(&mut self, cx: &mut Context<Self>) {
        let only_notes = self.has_only_notes();
        let Some(leaving) = &mut self.outgoing.leaving else {
            return;
        };
        let words = leaving.how.words(only_notes);
        // What was said after it stands.
        let shown = self.frame.read(cx).status_shown().map(|said| said.at);
        if words == leaving.words || shown != Some(leaving.said) {
            return;
        }
        let said = Status::lasting(words);
        (leaving.words, leaving.said) = (words, said.at);
        self.frame.update(cx, |f, cx| f.report(said, cx));
    }

    /// A note to a session begins.
    pub(crate) fn note_begins(&mut self) {
        self.outgoing.notes += 1;
        self.follows();
    }

    /// It ended, as [`Self::followed`].
    pub(crate) fn note_ended(&mut self, well: bool, cx: &mut Context<Self>) {
        self.outgoing.notes -= 1;
        self.followed(well, cx);
    }

    /// Something that follows an answer begins.
    pub(crate) fn follows(&mut self) {
        self.outgoing.following += 1;
    }

    /// It ended; when it did not go `well`, what says so needs him here.
    pub(crate) fn followed(&mut self, well: bool, cx: &mut Context<Self>) {
        self.outgoing.following -= 1;
        if !well {
            self.stays(cx);
        }
        self.leave_when_done(cx);
    }

    /// Says of the answers to desk `d` that it refused, whose rounds are over
    /// since, why: no row says it any more.
    pub(crate) fn tell_refusals_over(&mut self, d: usize, cx: &mut Context<Self>) {
        let url = &self.desks[d].place.url;
        let over: Vec<DraftKey> = (self.outgoing.refused.keys())
            .filter(|at| at.0 == *url)
            .filter(|at| {
                let ask = self.ask(&(d, at.1.clone()));
                !ask.is_some_and(|ask| ask.is_open() && ask.round() == at.2)
            })
            .cloned()
            .collect();
        let said: Vec<String> = over
            .iter()
            .filter_map(|at| {
                let why = self.outgoing.refused.remove(at)?;
                let ask = self.ask(&(d, at.1.clone()));
                let title = ask.map_or(&at.1, |ask| &ask.title);
                Some(format!("{why} · {title}"))
            })
            .collect();
        if !said.is_empty() {
            self.fail(said.join("\n"), cx);
        }
    }

    /// The desk has his answer: `now` is the ask as it keeps it.
    fn answered_on_desk(
        &mut self,
        key: &Key,
        draft: &DraftKey,
        way: Way,
        now: Ask,
        cx: &mut Context<Self>,
    ) {
        self.outgoing.posting.retain(|at| at != draft);
        // A later read may already show the next round.
        if let Some(ask) = self.desks[key.0].asks.iter_mut().find(|a| a.id == now.id)
            && ask.revision <= now.revision
        {
            *ask = now;
        }
        self.drafts.remove(draft);
        self.drafts_changed = true;
        if let Some(latest) = &mut self.outgoing.latest
            && latest.draft == *draft
        {
            let since = cx.background_executor().now();
            latest.stage = Stage::Sent { since, told: None };
            // With the list away it is said for a moment.
            cx.spawn(async move |this, cx| {
                let moment = Duration::from_millis(tokens::TOAST_MS);
                cx.background_executor().timer(moment).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
        match way {
            // A dropped ask wakes nobody: no note to its session.
            Way::Dropped => {}
            Way::Closed(shown) => self.end_work(key.clone(), shown, cx),
            Way::Sent | Way::Elsewhere => {
                if let Some(ask) = self.ask(key).cloned() {
                    self.tell(key.0, &ask, cx);
                }
            }
        }
    }

    /// The desk did not take his answer: its ask is in the list again, in
    /// its place, with why. Only with nothing in front does it open.
    fn refused_by_desk(
        &mut self,
        key: &Key,
        draft: &DraftKey,
        way: &Way,
        e: Error,
        cx: &mut Context<Self>,
    ) {
        let gesture = self.gesture_from_here(cx);
        self.outgoing.posting.retain(|at| at != draft);
        self.stays(cx);
        self.outgoing
            .latest
            .take_if(|latest| latest.draft == *draft);
        let why = format!("{} · {}", way.refused(), e.message);
        self.outgoing.refused.insert(draft.clone(), why);
        let opens = self.current.is_none() && self.list == List::Waiting;
        if opens {
            self.only = self.only.filter(|only| *only == key.0);
            self.open(Some(key.clone()), cx);
        }
        self.begin(gesture, opens, Card::Stays);
    }

    /// The session `session` was told of his answer to `ask` on desk `d`.
    pub(crate) fn told(&mut self, d: usize, ask: &Ask, session: String, cx: &mut Context<Self>) {
        let at: DraftKey = (self.desks[d].place.url.clone(), ask.id.clone(), ask.round());
        match &mut self.outgoing.latest {
            Some(Latest {
                draft,
                stage: Stage::Sent { told, .. },
                ..
            }) if *draft == at => {
                *told = Some(session);
                cx.notify();
            }
            // A job whose check passed says so in a moment's word.
            _ => {
                let said = self.frame.read(cx).toast.as_ref().map(|t| t.text.clone());
                let of_it = format!("Done · {} · ", ask.title);
                if let Some(words) = said.filter(|words| words.starts_with(&of_it)) {
                    self.toast(format!("{words} · {session} told"), cx);
                }
            }
        }
    }

    /// Why the desk did not take his answer to `ask` on desk `d`.
    pub fn refusal(&self, d: usize, ask: &Ask) -> Option<&str> {
        let at: DraftKey = (self.desks[d].place.url.clone(), ask.id.clone(), ask.round());
        self.outgoing.refused.get(&at).map(String::as_str)
    }

    /// Opens his last answer as the desk keeps it.
    fn open_latest(&mut self, cx: &mut Context<Self>) {
        let Some(latest) = &self.outgoing.latest else {
            return;
        };
        let key = latest.key.clone();
        if self.ask(&key).is_some_and(|ask| !ask.is_open()) {
            self.list = List::Answered;
            self.open(Some(key), cx);
        }
    }

    /// His last answer, at the foot of the asks waiting: lit while it is on
    /// its way, and cooling once it lies there and the desk has it. Only
    /// where it `rests` does it open the answer.
    pub(crate) fn latest_card(
        &self,
        t: &Theme,
        rests: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let latest = self.outgoing.latest.as_ref()?;
        let now = cx.background_executor().now();
        let is_sent = matches!(latest.stage, Stage::Sent { .. });
        let warm = if is_sent && cx.reduce_motion() {
            0.
        } else {
            latest.warmth(now)
        };
        if warm > 0. && is_sent {
            window.request_animation_frame();
        }
        let mix = |cold: Hsla, hot: Hsla| cold.blend(alpha(hot, hot.a * warm));
        let (words, places) = (&latest.gist.words, self.places.clone());
        let picks = &latest.gist.picks;
        // What he typed or chose, which the card is thrown by.
        let by_words = !words.is_empty();
        let line = move || {
            let places = places.clone();
            crate::moving::measured(move |at| places.borrow_mut().line = Some(at))
        };
        let row = || div().flex().items_center().gap(px(4.));
        let card = div()
            .id("latest")
            .debug_selector(|| "latest".into())
            .flex()
            .flex_col()
            .gap(px(4.))
            .px(px(GAP))
            .py(px(GAP_SMALL))
            .rounded(px(tokens::CARD_RADIUS))
            .border_1()
            .border_color(mix(t.divider, t.running))
            .bg(mix(t.raised, alpha(t.running, 0.14)))
            .text_color(t.text)
            .text_size(px(META))
            .child(
                div()
                    .relative()
                    .when(!by_words && picks.is_empty(), |d| d.child(line()))
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::BOLD)
                            .child(latest.title.clone()),
                    ),
            )
            .when(!picks.is_empty(), |d| {
                let check = mix(t.done, t.running);
                d.child(
                    row()
                        .relative()
                        .when(!by_words, |d| d.child(line()))
                        .child(div().flex_none().text_color(check).child("✓"))
                        .child(div().min_w_0().truncate().child(picks.join(" · "))),
                )
            })
            .when(by_words, |d| {
                d.child(
                    row()
                        .gap_0()
                        .text_color(t.text2)
                        .child(div().flex_none().child("“"))
                        .child(
                            div()
                                .relative()
                                .min_w_0()
                                .child(line())
                                .child(div().truncate().child(format!("{words}”"))),
                        ),
                )
            })
            .child(self.stage_line(t, latest, now, cx))
            .when(is_sent && rests, |d| {
                d.cursor_pointer()
                    .hover(|d| d.border_color(t.dim))
                    .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.open_latest(cx)))
            });
        Some(card.into_any_element())
    }

    /// How far his last answer is, with Undo while it can be taken back.
    fn stage_line(
        &self,
        t: &Theme,
        latest: &Latest,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let told = match &latest.stage {
            Stage::Sent {
                told: Some(name), ..
            } => Some(format!(" · {name} told")),
            _ => None,
        };
        div()
            .flex()
            .items_center()
            .gap(px(GAP_SMALL))
            .text_size(px(CAP_TEXT))
            .text_color(t.text2)
            .child(
                div()
                    .debug_selector(|| "latest-stage".into())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(format!("{}{}", latest.way_now(), told.unwrap_or_default())),
            )
            .children(self.undo_button(t, latest, now, cx))
            .into_any_element()
    }

    fn undo_button(
        &self,
        t: &Theme,
        latest: &Latest,
        now: Instant,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Stage::Undo(since) = latest.stage else {
            return None;
        };
        let left = 1. - (now - since).as_secs_f32() / (tokens::UNDO_MS as f32 / 1000.);
        let undo = button(t, "undo", "Undo", Kind::Quiet)
            .debug_selector(|| "undo".into())
            .tooltip(kit::tip(
                "Take it back and open it again as you left it · Ctrl+Z",
            ))
            .on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                app.undo_answer(cx)
            }));
        Some(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(ring(left.clamp(0., 1.), t.text2, t.divider))
                .child(undo)
                .into_any_element(),
        )
    }

    /// What is said over the answer's head while the list does not show it:
    /// an answer the desk refused, or how far his last one is.
    pub(crate) fn sent_line(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let shown = self.shows_waiting();
        let now = cx.background_executor().now();
        let latest = self.outgoing.latest.as_ref().filter(|_| !shown);
        let latest = latest.filter(|l| match l.stage {
            Stage::Sent { since, .. } => now - since < Duration::from_millis(tokens::TOAST_MS),
            _ => true,
        });
        let undoable = latest.is_some_and(|l| matches!(l.stage, Stage::Undo(_)));
        let refused = (!undoable).then(|| self.refusal_out_of_sight()).flatten();
        let line = div()
            .id("sent-line")
            .debug_selector(|| "sent-line".into())
            .flex()
            .items_center()
            .gap(px(GAP_SMALL))
            .min_w_0()
            .text_size(px(META));
        if let Some((key, title, why)) = refused {
            return Some(
                line.text_color(t.error)
                    .cursor_pointer()
                    .child(div().min_w_0().truncate().child(format!("{why} · {title}")))
                    .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                        app.list = List::Waiting;
                        app.only = app.only.filter(|only| *only == key.0);
                        app.open(Some(key.clone()), cx)
                    }))
                    .into_any_element(),
            );
        }
        let latest = latest?;
        let words = format!("{} · {}", latest.way_now(), latest.title);
        Some(
            line.text_color(t.text)
                .child(div().min_w_0().truncate().child(words))
                .children(self.undo_button(t, latest, now, cx))
                .into_any_element(),
        )
    }

    /// The window shows the list of what waits, with his last answer's card.
    fn shows_waiting(&self) -> bool {
        let is_full = self.full && !self.items().is_empty();
        !is_full && !self.config.fold_list && self.list == List::Waiting
    }

    /// An ask with an answer the desk refused, that is not in front and
    /// whose row does not say so.
    fn refusal_out_of_sight(&self) -> Option<(Key, String, String)> {
        let rows = if self.shows_waiting() {
            self.queue()
        } else {
            vec![]
        };
        let asks = self
            .on()
            .flat_map(|(d, desk)| desk.asks.iter().map(move |ask| (d, ask)));
        asks.filter(|(_, ask)| ask.is_open()).find_map(|(d, ask)| {
            let why = self.refusal(d, ask)?.to_string();
            let key = (d, ask.id.clone());
            let is_seen = self.current.as_ref() == Some(&key) || rows.contains(&key);
            (!is_seen).then(|| (key, ask.title.clone(), why))
        })
    }
}

impl Latest {
    /// How lit its card is.
    fn warmth(&self, now: Instant) -> f32 {
        match self.stage {
            _ if self.way != Way::Sent => 0.,
            Stage::Undo(_) => 0.,
            Stage::Sending => 1.,
            Stage::Sent { since, .. } => {
                let cools = since.max(self.lands + Duration::from_millis(tokens::COOL_AFTER_MS));
                let of = Duration::from_millis(tokens::COOL_MS).as_secs_f32();
                let at = now.saturating_duration_since(cools).as_secs_f32() / of;
                1. - settle(tokens::COOL_SPRING, at.min(1.))
            }
        }
    }

    fn way_now(&self) -> &'static str {
        match self.stage {
            Stage::Undo(_) => self.way.undoable(),
            Stage::Sending => "Sending",
            Stage::Sent { .. } => self.way.done(),
        }
    }
}

/// A ring with `left` of it still to run.
fn ring(left: f32, ink: Hsla, ground: Hsla) -> impl IntoElement {
    let (across, line) = tokens::RING;
    canvas(
        |_, _, _| {},
        move |at, _, window: &mut Window, _: &mut App| {
            let r = (across - line) / 2.;
            for (share, ink) in [(1., ground), (left, ink)] {
                let steps = (share * 48.).ceil() as usize;
                if steps == 0 {
                    continue;
                }
                let mut path = PathBuilder::stroke(px(line));
                for step in 0..=steps {
                    let turn = share * step as f32 / steps as f32 * std::f32::consts::TAU;
                    let to = at.center() + point(px(r * turn.sin()), px(-r * turn.cos()));
                    if step == 0 {
                        path.move_to(to);
                    } else {
                        path.line_to(to);
                    }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, ink);
                }
            }
        },
    )
    .flex_none()
    .size(px(across))
}
