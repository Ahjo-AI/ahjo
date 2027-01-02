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
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::time::{Duration, Instant, SystemTime};

/// How he put an ask away.
#[derive(Clone, Debug, PartialEq)]
enum Way {
    Sent,
    /// Kept on the desk, and nobody told.
    Stored,
    Elsewhere,
    /// Unanswered: no answer goes, and no session is told.
    Dropped,
    /// Close work, and the sessions he was shown it would end.
    Closed(Vec<String>),
    /// No answer at all: the one he had stored is dropped.
    Unstored,
}

impl Way {
    fn waits_out_undo(&self) -> bool {
        !matches!(self, Way::Sent | Way::Stored)
    }

    /// What happened, once the desk has it.
    fn done(&self) -> &'static str {
        match self {
            Way::Sent => "Sent",
            Way::Stored => "Stored",
            Way::Elsewhere => "Answered elsewhere",
            Way::Dropped => "Dropped",
            Way::Unstored => "Stored answer dropped",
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
            Way::Stored => "Not stored",
            Way::Dropped | Way::Unstored => "Not dropped",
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
    /// The stored answer it began on or he chose it over, by its change; 0
    /// for none.
    stored: i64,
    /// His marks differ from the desk's, so they go with it.
    changed: bool,
    payload: serde_json::Value,
    way: Way,
}

/// What the desk has once it took his answer.
enum Now {
    Ask(Box<Ask>),
    Stored(Box<desk::Stored>),
    Unstored,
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
    /// What it stands for, and whether the desk has it. One the desk refused
    /// is taken out.
    answers: Vec<(DraftKey, bool)>,
    /// Stored answers dropped together, which its title counts.
    together: bool,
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
    /// The last one, or the stored ones dropped together.
    undoable: Vec<Answer>,
    /// Which undo is under way: the time of one before it ends nothing.
    undo: u64,
    line: VecDeque<Answer>,
    /// One at a time to each desk.
    posting: Vec<DraftKey>,
    /// The asks whose stored answers are among them, to be dropped.
    drops: Vec<Key>,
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
        !self.undoable.is_empty()
            || !self.posting.is_empty()
            || !self.line.is_empty()
            || self.following > 0
    }

    /// The desks have all of his, and notes to sessions are still to go.
    fn has_only_notes(&self) -> bool {
        let is_sent = self.undoable.is_empty() && self.posting.is_empty() && self.line.is_empty();
        is_sent && self.notes > 0 && self.following == self.notes
    }

    /// His last answer can still be taken back.
    pub fn can_undo(&self) -> bool {
        !self.undoable.is_empty()
    }
}

impl DeskApp {
    /// Sends his answer (his marks first when he changed them), and opens
    /// the next ask at once.
    pub fn send(&mut self, verdict: Verdict, cx: &mut Context<Self>) {
        let way = match verdict {
            Verdict::Elsewhere => Way::Elsewhere,
            Verdict::CloseWork => Way::Closed(self.ends().map(|e| e.shown()).unwrap_or_default()),
            _ => Way::Sent,
        };
        self.give(verdict, way, cx);
    }

    /// Stores what Send answer would send, and opens the next ask at once.
    pub fn store(&mut self, cx: &mut Context<Self>) {
        if self.current_ask().is_some_and(|ask| self.stores(ask)) {
            self.give(Verdict::Send, Way::Stored, cx);
        }
    }

    fn give(&mut self, verdict: Verdict, way: Way, cx: &mut Context<Self>) {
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
        let answer = Answer {
            changed: draft.marks.as_ref().is_some_and(|m| *m != ask.marks),
            stored: draft.on,
            key,
            draft: at,
            revision: ask.revision,
            marks,
            payload,
            way,
        };
        let gist = Gist::of_draft(&draft, &ask);
        self.put_away(vec![answer], ask.title, gist, cx);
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
            stored: 0,
            key,
            draft: at,
            revision: ask.revision,
            marks: vec![],
            payload: serde_json::Value::String(draft.words.trim().to_string()),
            way: Way::Dropped,
        };
        let gist = Gist::of_draft(&draft, &ask);
        self.put_away(vec![answer], ask.title, gist, cx);
    }

    /// Drops the answers stored for `keys` without sending them: his words
    /// go with them, so they can be undone first, all at once.
    pub fn unstore(&mut self, keys: &[Key], cx: &mut Context<Self>) {
        let mut answers = vec![];
        let mut last = None;
        for key in keys {
            let (Some(ask), Some(stored)) = (self.ask(key), self.stored(key)) else {
                continue;
            };
            let url = self.desks[key.0].place.url.clone();
            let at = (url, ask.id.clone(), ask.round());
            if self.outgoing.has(&at) {
                continue;
            }
            last = Some((ask.title.clone(), stored.gist(ask)));
            answers.push(Answer {
                changed: false,
                stored: stored.change,
                key: key.clone(),
                draft: at,
                revision: ask.revision,
                marks: vec![],
                payload: serde_json::Value::Null,
                way: Way::Unstored,
            });
        }
        let Some((title, gist)) = last else {
            return;
        };
        for answer in &answers {
            self.untick(&answer.key);
        }
        let (title, gist) = match answers.len() {
            1 => (title, gist),
            n => (stored_answers(n), Gist::default()),
        };
        self.put_away(answers, title, gist, cx);
    }

    /// The stored answer to `key` is being dropped, or can still be kept.
    pub(crate) fn is_dropping(&self, key: &Key) -> bool {
        self.outgoing.drops.contains(key)
    }

    /// The ask in front, when it takes an answer.
    fn answerable(&self) -> Option<(Key, Ask, DraftKey)> {
        let (key, ask) = (self.current.clone()?, self.current_ask()?.clone());
        let at = self.draft_key()?;
        (ask.is_open() && !self.outgoing.has(&at)).then_some((key, ask, at))
    }

    /// Puts asks away with their `answers`, all given the same way, and, when
    /// one of them is in front, opens the one after it in the list, or else
    /// the one before. Its card says `title` and `gist`.
    fn put_away(
        &mut self,
        answers: Vec<Answer>,
        title: String,
        gist: Gist,
        cx: &mut Context<Self>,
    ) {
        let Some(first) = answers.first() else {
            return;
        };
        let (key, way) = (first.key.clone(), first.way.clone());
        let goes = |key: &Key| answers.iter().any(|answer| answer.key == *key);
        if let Some(at) = self.unready.take() {
            self.frame.update(cx, |f, cx| f.withdraw(at, cx));
        }
        // Its neighbour among what waits, or among the stored ones.
        let front = self.current.as_ref().filter(|key| goes(key));
        let beside = |all: Vec<Key>| {
            let i = all.iter().position(|k| Some(k) == front)?;
            let mut near = all[i..].iter().chain(all[..i].iter().rev());
            near.find(|k| !goes(k)).cloned()
        };
        let next = beside(self.queue()).or_else(|| beside(self.stored_asks()));
        let next = next.or_else(|| self.queue().into_iter().find(|k| !goes(k)));
        let in_front = front.is_some();
        if way == Way::Unstored {
            let keys = answers.iter().map(|answer| answer.key.clone());
            self.outgoing.drops.extend(keys);
        }
        // Answering on before the undo ran out lets the waiting one go.
        self.let_go();
        let gesture = self.gesture_from_here(cx);
        for answer in &answers {
            self.outgoing.refused.remove(&answer.draft);
        }
        let now = cx.background_executor().now();
        let undoable = way.waits_out_undo();
        self.outgoing.latest = Some(Latest {
            key,
            answers: (answers.iter())
                .map(|answer| (answer.draft.clone(), false))
                .collect(),
            together: answers.len() > 1,
            title,
            gist,
            way,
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
            self.outgoing.undoable = answers;
            self.wait_out(cx);
        } else {
            self.outgoing.line.extend(answers);
        }
        if in_front {
            self.open(next, cx);
        }
        let card = if undoable { Card::Down } else { Card::Thrown };
        self.begin(gesture, in_front, card);
        self.post_next(cx);
    }

    /// What could be undone goes now.
    fn let_go(&mut self) {
        let answers = std::mem::take(&mut self.outgoing.undoable);
        if let Some(latest) = &mut self.outgoing.latest
            && answers.iter().any(|answer| latest.is_of(&answer.draft))
        {
            latest.stage = Stage::Sending;
        }
        self.outgoing.line.extend(answers);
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
                    if outgoing.undo != undo || outgoing.undoable.is_empty() {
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

    /// Takes back what can still be undone, and opens its ask again as he
    /// left it: the first, of several.
    pub fn undo_answer(&mut self, cx: &mut Context<Self>) {
        let answers = std::mem::take(&mut self.outgoing.undoable);
        let back: Vec<Key> = answers.into_iter().map(|answer| answer.key).collect();
        let Some(first) = back.first().cloned() else {
            return;
        };
        self.stays(cx);
        self.outgoing.drops.retain(|key| !back.contains(key));
        let gesture = self.gesture_from_here(cx);
        self.outgoing.latest = None;
        self.list = List::Waiting;
        (self.only).take_if(|only| back.iter().any(|key| key.0 != *only));
        self.open(Some(first), cx);
        for d in back.iter().map(|key| key.0).collect::<BTreeSet<_>>() {
            self.carry_drafts(d, cx);
        }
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
            stored,
            changed,
            payload,
            way,
        } = answer;
        let dropping = way == Way::Dropped;
        let tells = self.config.tell_session;
        let (storing, unstoring) = (way == Way::Stored, way == Way::Unstored);
        cx.spawn(async move |this, cx| {
            let sent = desk::off(async move {
                if dropping {
                    let words = payload.as_str().unwrap_or_default().to_string();
                    return desk::drop_ask(base, id, round, words)
                        .await
                        .map(Box::new)
                        .map(Now::Ask);
                }
                if unstoring {
                    let shown = vec![(base, id, stored)];
                    return desk::drop_stored(shown).await.map(|()| Now::Unstored);
                }
                if storing {
                    let now = desk::store_answer(base, id, payload, &marks, stored).await;
                    return now.map(Box::new).map(Now::Stored);
                }
                let marks = changed.then_some((&*marks, revision));
                desk::answer(base, id, payload, stored, marks, tells)
                    .await
                    .map(Box::new)
                    .map(Now::Ask)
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
                    Ok(Now::Ask(now)) => app.answered_on_desk(&key, &draft, way, *now, cx),
                    Ok(Now::Stored(now)) => app.stored_on_desk(&key, &draft, *now, cx),
                    Ok(Now::Unstored) => app.dropped_on_desk(&key, &draft, stored, cx),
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
        self.take_now(key.0, now);
        self.has_arrived(draft, cx);
        match way {
            // A dropped ask wakes nobody: no note to its session.
            Way::Dropped => self.drop_stored(key, cx),
            Way::Closed(shown) => self.end_work(key.clone(), shown, cx),
            Way::Sent | Way::Elsewhere | Way::Stored | Way::Unstored => {
                self.desks[key.0].stored.retain(|it| it.id != key.1);
                if let Some(ask) = self.ask(key).cloned() {
                    self.tell(key.0, &ask, cx);
                }
            }
        }
    }

    /// The desk stored his answer, and nobody is told.
    fn stored_on_desk(
        &mut self,
        key: &Key,
        draft: &DraftKey,
        now: desk::Stored,
        cx: &mut Context<Self>,
    ) {
        let stored = &mut self.desks[key.0].stored;
        stored.retain(|it| it.id != now.id);
        stored.push(now);
        self.has_arrived(draft, cx);
    }

    /// The desk dropped the answer he had stored, the one of that `change`:
    /// its ask, if it is open, waits for him again.
    fn dropped_on_desk(
        &mut self,
        key: &Key,
        draft: &DraftKey,
        change: i64,
        cx: &mut Context<Self>,
    ) {
        self.outgoing.drops.retain(|it| it != key);
        let opened = self.stored_draft(key);
        let its = &mut self.desks[key.0].stored;
        its.retain(|it| it.id != key.1 || it.change != change);
        self.is_there(draft, cx);
        // Opened and left as it was, it says nothing of its own.
        if self.drafts.get(draft).is_some_and(|it| {
            let at = it.at;
            opened.is_some_and(|opened| *it == Draft { at, ..opened })
        }) {
            self.drafts.remove(draft);
            self.drafts_changed = true;
        }
    }

    /// The ask as desk `d` has it now. A later read may already show the next
    /// round.
    pub(crate) fn take_now(&mut self, d: usize, now: Ask) {
        if let Some(ask) = self.desks[d].asks.iter_mut().find(|a| a.id == now.id)
            && ask.revision <= now.revision
        {
            *ask = now;
        }
    }

    /// The desk has the answer drafted as `draft`.
    fn has_arrived(&mut self, draft: &DraftKey, cx: &mut Context<Self>) {
        self.drafts.remove(draft);
        self.drafts_changed = true;
        self.is_there(draft, cx);
    }

    /// What was on its way as `draft` is done.
    fn is_there(&mut self, draft: &DraftKey, cx: &mut Context<Self>) {
        self.outgoing.posting.retain(|at| at != draft);
        if let Some(latest) = &mut self.outgoing.latest {
            for (_, has_arrived) in latest.answers.iter_mut().filter(|it| it.0 == *draft) {
                *has_arrived = true;
            }
        }
        self.settle_latest(cx);
    }

    /// The last card says what came of its answers once the desks have said
    /// so of each.
    fn settle_latest(&mut self, cx: &mut Context<Self>) {
        if let Some(latest) = &mut self.outgoing.latest
            && matches!(latest.stage, Stage::Sending)
            && latest.answers.iter().all(|(_, has_arrived)| *has_arrived)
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
        self.outgoing.drops.retain(|it| it != key);
        if e.code == desk::STORED_CHANGED {
            // What was stored is shown beside what he wrote.
            self.refresh(key.0, cx);
        }
        self.stays(cx);
        if let Some(latest) = &mut self.outgoing.latest
            && latest.is_of(draft)
        {
            latest.answers.retain(|(at, _)| at != draft);
            match latest.answers.len() {
                0 => self.outgoing.latest = None,
                left => latest.title = stored_answers(left),
            }
        }
        self.settle_latest(cx);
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
                answers,
                stage: Stage::Sent { told, .. },
                ..
            }) if answers.iter().any(|it| it.0 == at) => {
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

    /// He settled what the desk refused his answer for.
    pub(crate) fn settle_refusal(&mut self, at: &DraftKey) {
        self.outgoing.refused.remove(at);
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
        // A stored one stands among the stored.
        if is_sent && latest.way == Way::Stored {
            return None;
        }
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
            .when(is_sent && rests && !latest.together, |d| {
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
        let words = latest.words();
        Some(
            line.text_color(t.text)
                .child(div().min_w_0().truncate().child(words))
                .children(self.undo_button(t, latest, now, cx))
                .into_any_element(),
        )
    }

    /// How far his last answer is, or those dropped together, in a line.
    pub fn latest_words(&self) -> Option<String> {
        self.outgoing.latest.as_ref().map(Latest::words)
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
            self.listed()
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

/// The title of `n` stored answers dropped together.
fn stored_answers(n: usize) -> String {
    let answers = if n == 1 { "answer" } else { "answers" };
    format!("{n} stored {answers}")
}

impl Latest {
    fn is_of(&self, draft: &DraftKey) -> bool {
        self.answers.iter().any(|it| it.0 == *draft)
    }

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

    fn words(&self) -> String {
        format!("{} · {}", self.way_now(), self.title)
    }

    fn way_now(&self) -> &'static str {
        match self.stage {
            // Its title says what of.
            Stage::Undo(_) | Stage::Sent { .. } if self.together => Way::Dropped.done(),
            Stage::Undo(_) => self.way.undoable(),
            Stage::Sending if matches!(self.way, Way::Dropped | Way::Unstored) => "Dropping",
            Stage::Sending if self.way == Way::Stored => "Storing",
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
