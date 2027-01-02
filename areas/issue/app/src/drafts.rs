//! What the user writes on items and has not saved: the texts being
//! edited, the comments, and why one is finished. One store for the page,
//! its panel and every card, so a draft is the same wherever its item
//! shows, and a save is answered whether or not anything shows it. Drafts
//! are kept with the page's settings: only a save that arrived, Discard, or
//! taking the other text ends one.
use crate::store::issue::Board;
use ahjo_app_kit::Host;
use ahjo_app_kit::frame::Status;
use ahjo_app_kit::widgets::merge::{Kind, Merge, Side};
use ahjo_core::unanswered::may_have_arrived;
use ahjo_core::{Error, NodeId};
use ahjo_issue_contract::commands::{
    CommentIssue, EditIssue, IssueChanged, IssueComment, IssueWritten, WriteIssue, WriteOutcome,
};
use ahjo_issue_contract::{CHANGE_MADE, CHANGE_UNKNOWN, TextPart};
use ahjo_terminals_contract::commands::SessionSend;
use ahjo_terminals_contract::sent;
use gpui::{Context, EventEmitter};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::time::SystemTime;

/// The settings key the drafts are kept under.
const KEPT: &str = "drafts";

/// What a draft is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Field {
    Text(TextPart),
    Comment,
    /// Why the item is finished; saving it closes the item.
    Finish,
}

/// The item a draft or a change is on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Target {
    pub reference: String,
    pub node: String,
    /// Its id as the user reads it.
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Draft {
    #[serde(flatten)]
    pub target: Target,
    pub field: Field,
    /// What the text said when the edit started; nothing for a comment.
    pub was: String,
    pub text: String,
    /// A comment on its way, out of the field so the next can be written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent: Option<String>,
    #[serde(skip)]
    pub state: State,
    /// Why the last save did not arrive, until it is sent again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
    /// Asked whether to discard what is written.
    #[serde(skip)]
    pub asks_discard: bool,
    /// Each Save both of this edit, the first `joined` of them in its text:
    /// the rest were undone.
    #[serde(skip)]
    joins: Vec<Joined>,
    #[serde(skip)]
    joined: usize,
}

/// Their change put into an edit: the edit's text without and with it, and
/// what the edit began from without and with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Joined {
    pub mine: String,
    pub both: String,
    merge: Merge,
    was: String,
    theirs: String,
}

impl Joined {
    /// Where byte `at` of the edit went.
    pub fn moved(&self, at: usize) -> usize {
        self.merge.moved(at)
    }
}

/// An edit and somebody else's change to the text it began from, compared
/// line by line. An ending the store left off the last line is no change.
fn merge_of(was: &str, mine: &str, theirs: &str) -> Merge {
    let whole = |text: &str| match text.trim_end() {
        "" => String::new(),
        text => format!("{text}\n"),
    };
    Merge::of(&whole(was), &whole(mine), &whole(theirs))
}

impl Draft {
    fn new(target: Target, field: Field, was: String) -> Self {
        Self {
            target,
            field,
            text: was.clone(),
            was,
            sent: None,
            state: State::Open,
            said: None,
            asks_discard: false,
            joins: vec![],
            joined: 0,
        }
    }
    /// The text was written in: over an undone or redone Save both, the
    /// edit begins from what it did then, so a save never takes their
    /// change out unasked.
    fn wrote(&mut self, text: &str) {
        self.text = text.to_owned();
        self.asks_discard = false;
        // Not what was shown any more: a save compares again.
        if matches!(self.state, State::Clash(_)) {
            self.state = State::Open;
        }
        if self.joined > 0 && self.joins[self.joined - 1].mine == text {
            self.joined -= 1;
            self.was = self.joins[self.joined].was.clone();
        } else if let Some(join) = self.joins.get(self.joined).filter(|j| j.both == text) {
            self.was = join.theirs.clone();
            self.joined += 1;
        }
    }
    /// The Save both that made the text what it is: a step to undo in a
    /// field that held the text before it, and in no other.
    pub fn joined(&self) -> Option<&Joined> {
        let last = self.joins.get(self.joined.checked_sub(1)?)?;
        (last.both == self.text).then_some(last)
    }
    fn is_changed(&self) -> bool {
        self.text != self.was || self.sent.is_some() || self.state != State::Open
    }
    /// Puts a comment that did not arrive back before what was written since.
    fn take_back(&mut self) {
        if let Some(sent) = self.sent.take() {
            self.text = match self.text.trim() {
                "" => sent,
                since => format!("{sent}\n\n{since}"),
            };
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum State {
    #[default]
    Open,
    Saving,
    /// Somebody changed the text since the edit started: both, and the
    /// sides picked. Shared by every place that shows the item.
    Clash(Box<Merge>),
}

/// A fact a menu changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Fact {
    State,
    Kind,
    Priority,
}

impl Fact {
    fn name(self) -> &'static str {
        match self {
            Fact::State => "state",
            Fact::Kind => "type",
            Fact::Priority => "priority",
        }
    }
}

/// A comment that was saved and did not reach the session it was for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Untold {
    pub target: Target,
    pub session: String,
    message: String,
    pub why: String,
    /// It may be in the session all the same, from this send or an earlier.
    pub may_be_there: bool,
}

/// What a failure said on the status line was about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum About {
    Write(Field),
    Fact(Fact),
    Told,
}

/// What the board may still say, and what stands in its place until the
/// board says something else.
struct Landed {
    /// Oldest first. More than one after a save over another's change: the
    /// board may have been read before that change or after it.
    was: Vec<String>,
    now: String,
}

impl Landed {
    /// `now` in place of `was`, and of what `before` stood in place of when
    /// it led to `was`.
    fn new(before: Option<Self>, was: String, now: String) -> Self {
        let before = before.filter(|before| before.now == was);
        let mut all = before.map_or_else(Vec::new, |before| before.was);
        all.push(was);
        Self { was: all, now }
    }
    /// Whether it stands in place of `read`.
    fn covers(&self, read: &str) -> bool {
        self.was.iter().any(|was| was.trim() == read.trim())
    }
    /// The board was read again and says `read`: whether this still stands.
    fn outlasts(&self, read: &str) -> bool {
        self.now.trim() != read.trim() && self.covers(read)
    }
}

pub(crate) enum Said {
    /// A comment arrived: the item's latest, and how many came before them.
    Commented {
        reference: String,
        comments: Vec<IssueComment>,
        earlier: usize,
    },
    /// The item changed; with `comments`, one on it may have arrived.
    Changed { reference: String, comments: bool },
}

#[derive(Default)]
pub(crate) struct Drafts {
    host: Option<Host>,
    drafts: Vec<Draft>,
    /// Kept drafts this version cannot read, kept on as they are.
    unread: Vec<serde_json::Value>,
    texts: HashMap<(String, TextPart), Landed>,
    facts: HashMap<(String, Fact), Landed>,
    /// The facts whose change is not answered yet: a second one waits for
    /// it, as two at once could arrive in either order.
    changing: HashSet<(String, Fact)>,
    untold: HashMap<String, Untold>,
    /// When each failure was said on the status line: tried again or given
    /// up, it is taken back.
    reported: HashMap<(String, About), SystemTime>,
}

impl EventEmitter<Said> for Drafts {}

impl Drafts {
    /// Reads the drafts kept by the last run, the first time a page asks.
    pub fn attach(&mut self, host: &Host, cx: &mut Context<Self>) {
        if self.host.is_some() {
            return;
        }
        let settings: serde_json::Value = host.setting(cx).unwrap_or_default();
        for kept in settings[KEPT].as_array().into_iter().flatten() {
            match serde_json::from_value::<Draft>(kept.clone()) {
                Ok(mut draft) => {
                    if draft.sent.is_some() {
                        draft.take_back();
                        draft.said = Some(
                            "Swarm closed before it was answered: it may have been saved. Look at the comments before sending it again.".into(),
                        );
                    }
                    self.drafts.push(draft);
                }
                Err(error) => {
                    log::warn!("A kept draft did not read: {error}");
                    self.unread.push(kept.clone());
                }
            }
        }
        self.host = Some(host.clone());
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        let kept = self.drafts.iter().filter(|d| d.is_changed());
        let kept: Vec<serde_json::Value> = kept
            .map(|d| serde_json::json!(d))
            .chain(self.unread.iter().cloned())
            .collect();
        if let Some(host) = &self.host {
            crate::keep(host, KEPT, serde_json::json!(kept), cx);
        }
        cx.notify();
    }

    pub fn of<'a>(&'a self, reference: &'a str) -> impl Iterator<Item = &'a Draft> {
        self.drafts
            .iter()
            .filter(move |d| d.target.reference == reference)
    }
    pub fn get(&self, reference: &str, field: Field) -> Option<&Draft> {
        self.drafts
            .iter()
            .find(|d| d.target.reference == reference && d.field == field)
    }
    fn get_mut(&mut self, reference: &str, field: Field) -> Option<&mut Draft> {
        self.drafts
            .iter_mut()
            .find(|d| d.target.reference == reference && d.field == field)
    }
    pub fn is_unsaved(&self, reference: &str) -> bool {
        self.of(reference).any(Draft::is_changed)
    }
    /// A change of its state, type or priority is on its way.
    pub fn is_changing(&self, reference: &str) -> bool {
        self.changing.iter().any(|(r, _)| r == reference)
    }
    pub fn untold(&self, reference: &str) -> Option<&Untold> {
        self.untold.get(reference)
    }

    /// Starts an edit of a text that says `was`, or goes on with the one
    /// there is; edits of the item that changed nothing close.
    pub fn open(&mut self, target: &Target, field: Field, was: &str, cx: &mut Context<Self>) {
        self.drafts.retain(|d| {
            d.target.reference != target.reference || d.field == field || d.is_changed()
        });
        if self.get(&target.reference, field).is_none() {
            self.drafts
                .push(Draft::new(target.clone(), field, was.to_owned()));
        }
        self.changed(cx);
    }

    /// Closes the item's edits that changed nothing.
    pub fn close_unchanged(&mut self, reference: &str, cx: &mut Context<Self>) {
        let unchanged: Vec<Field> = self
            .of(reference)
            .filter(|d| !d.is_changed())
            .map(|d| d.field)
            .collect();
        for field in unchanged {
            self.discard(reference, field, cx);
        }
    }

    pub fn typed(&mut self, target: &Target, field: Field, text: &str, cx: &mut Context<Self>) {
        match self.get_mut(&target.reference, field) {
            Some(draft) if draft.text == text => return,
            Some(draft) => draft.wrote(text),
            // Only the comment's field stands without a draft.
            None if field == Field::Comment && !text.is_empty() => {
                let mut draft = Draft::new(target.clone(), field, String::new());
                draft.text = text.to_owned();
                self.drafts.push(draft);
            }
            None => return,
        }
        self.changed(cx);
    }

    pub fn discard(&mut self, reference: &str, field: Field, cx: &mut Context<Self>) {
        self.withdraw(reference, About::Write(field), cx);
        // A refused finish is told as the state that did not change.
        if field == Field::Finish {
            self.withdraw(reference, About::Fact(Fact::State), cx);
        }
        self.drafts
            .retain(|d| d.target.reference != reference || d.field != field);
        self.changed(cx);
    }

    /// Discard pressed: a text that changed asks first.
    pub fn ask_discard(&mut self, reference: &str, field: Field, cx: &mut Context<Self>) {
        match self.get_mut(reference, field) {
            Some(draft) if draft.text != draft.was => {
                draft.asks_discard = true;
                cx.notify();
            }
            _ => self.discard(reference, field, cx),
        }
    }
    /// Keep editing: nothing is asked, and nothing was saved.
    pub fn keep_editing(&mut self, reference: &str, field: Field, cx: &mut Context<Self>) {
        if let Some(draft) = self.get_mut(reference, field) {
            draft.asks_discard = false;
            if matches!(draft.state, State::Clash(_)) {
                draft.state = State::Open;
            }
            cx.notify();
        }
    }

    /// Saves an edited text over the one it started from.
    pub fn save(&mut self, reference: &str, part: TextPart, cx: &mut Context<Self>) {
        let Some(host) = self.host.clone() else {
            return;
        };
        let field = Field::Text(part);
        let Some(draft) = self.get_mut(reference, field) else {
            return;
        };
        if draft.state != State::Open {
            return;
        }
        if draft.text.trim() == draft.was.trim() {
            return self.discard(reference, field, cx);
        }
        draft.state = State::Saving;
        draft.said = None;
        draft.asks_discard = false;
        let (target, was, sent) = (draft.target.clone(), draft.was.clone(), draft.text.clone());
        let write = WriteIssue {
            reference: target.reference.clone(),
            part,
            text: sent.clone(),
            was: was.clone(),
        };
        self.withdraw(reference, About::Write(field), cx);
        let answer = host.call(NodeId(target.node.clone()), write, cx);
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |d, cx| d.saved(&target, part, was, sent, answer, cx));
        })
        .detach();
        self.changed(cx);
    }

    fn saved(
        &mut self,
        target: &Target,
        part: TextPart,
        was: String,
        sent: String,
        answer: Result<IssueWritten, Error>,
        cx: &mut Context<Self>,
    ) {
        let field = Field::Text(part);
        let mut failed = None;
        // Made, though the node could not read it back.
        let answer = match answer {
            Err(error) if error.code == CHANGE_MADE => Ok(IssueWritten {
                outcome: WriteOutcome::Written,
                now: sent.clone(),
            }),
            answer => answer,
        };
        match answer {
            Ok(IssueWritten {
                outcome: WriteOutcome::Written,
                now,
            }) => {
                self.land(&target.reference, part, was.clone(), now.clone());
                if let Some(draft) = self.get_mut(&target.reference, field) {
                    draft.state = State::Open;
                    // A Save both undone while it was on its way begins
                    // from the text before it, so the next save asks.
                    if draft.was == was {
                        draft.was = now.clone();
                    }
                    if let Some(join) = draft.joins.iter_mut().rfind(|j| j.theirs == was) {
                        join.theirs = now;
                    }
                    // What was typed while it was on its way is unsaved.
                    if draft.text == sent {
                        self.drafts
                            .retain(|d| d.target != *target || d.field != field);
                    }
                }
                cx.emit(Said::Changed {
                    reference: target.reference.clone(),
                    comments: false,
                });
            }
            Ok(IssueWritten {
                outcome: WriteOutcome::Changed,
                now,
            }) => {
                if let Some(draft) = self.get_mut(&target.reference, field) {
                    draft.state = State::Clash(Box::new(merge_of(&draft.was, &draft.text, &now)));
                    draft.asks_discard = false;
                }
            }
            Err(error) => {
                let why = not_saved(&error, "Save again to make sure.");
                if let Some(draft) = self.get_mut(&target.reference, field) {
                    draft.state = State::Open;
                    draft.said = Some(why.clone());
                }
                failed = Some(why);
            }
        }
        self.changed(cx);
        if let Some(why) = failed {
            self.report(target, About::Write(field), &why, cx);
        }
    }

    /// The board may still say `was` where `now` stands: the text shown
    /// until it is read again.
    fn land(&mut self, reference: &str, part: TextPart, was: String, now: String) {
        let key = (reference.to_owned(), part);
        let landed = Landed::new(self.texts.remove(&key), was, now);
        self.texts.insert(key, landed);
    }

    /// Takes `side` where both changed the same lines.
    pub fn pick(
        &mut self,
        reference: &str,
        part: TextPart,
        piece: usize,
        side: Side,
        cx: &mut Context<Self>,
    ) {
        if let Some(draft) = self.get_mut(reference, Field::Text(part))
            && let State::Clash(merge) = &mut draft.state
            && let Some(piece) = merge.pieces.get_mut(piece)
            && piece.kind == Kind::Both
        {
            piece.pick = Some(side);
            cx.notify();
        }
    }

    /// Puts their change into the edit, as one step to undo, and saves it.
    pub fn save_both(&mut self, reference: &str, part: TextPart, cx: &mut Context<Self>) {
        let Some(draft) = self.get_mut(reference, Field::Text(part)) else {
            return;
        };
        let State::Clash(merge) = &draft.state else {
            return;
        };
        let Some(both) = merge.text() else {
            return;
        };
        let merge = Merge::clone(merge);
        let (both, theirs) = (
            both.trim_end().to_owned(),
            merge.theirs().trim_end().to_owned(),
        );
        let was = std::mem::replace(&mut draft.was, theirs.clone());
        draft.state = State::Open;
        if draft.text != both {
            draft.joins.truncate(draft.joined);
            draft.joins.push(Joined {
                mine: std::mem::replace(&mut draft.text, both.clone()),
                both,
                merge,
                was: was.clone(),
                theirs: theirs.clone(),
            });
            draft.joined += 1;
        }
        self.land(reference, part, was, theirs);
        self.save(reference, part, cx);
    }

    /// Saves over the other text just shown; one changed again clashes again.
    pub fn overwrite(&mut self, reference: &str, part: TextPart, cx: &mut Context<Self>) {
        let Some(draft) = self.get_mut(reference, Field::Text(part)) else {
            return;
        };
        let State::Clash(merge) = &draft.state else {
            return;
        };
        let theirs = merge.theirs().trim_end().to_owned();
        let was = std::mem::replace(&mut draft.was, theirs.clone());
        draft.state = State::Open;
        self.land(reference, part, was, theirs);
        self.save(reference, part, cx);
    }

    /// Saves the comment written, and once it is saved gives it to
    /// `session`, introduced by `about`, when one is named.
    pub fn comment(
        &mut self,
        reference: &str,
        tell: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        let Some(host) = self.host.clone() else {
            return;
        };
        let Some(draft) = self.get_mut(reference, Field::Comment) else {
            return;
        };
        if draft.state != State::Open || draft.text.trim().is_empty() {
            return;
        }
        let text = std::mem::take(&mut draft.text).trim().to_owned();
        draft.sent = Some(text.clone());
        draft.state = State::Saving;
        draft.said = None;
        let target = draft.target.clone();
        let comment = CommentIssue {
            reference: target.reference.clone(),
            text: text.clone(),
            author: None,
            full: None,
        };
        self.withdraw(reference, About::Write(Field::Comment), cx);
        let answer = host.call(NodeId(target.node.clone()), comment, cx);
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |d, cx| {
                let saved = answer.as_ref().err().is_none_or(is_made);
                d.commented(&target, answer, cx);
                if let Some((session, about)) = tell.filter(|_| saved) {
                    let message = format!("{about}\n\n{text}");
                    d.tell(target, session, message, false, cx);
                }
            });
        })
        .detach();
        self.changed(cx);
    }

    fn commented(
        &mut self,
        target: &Target,
        answer: Result<IssueChanged, Error>,
        cx: &mut Context<Self>,
    ) {
        let reference = target.reference.clone();
        let draft = self.get_mut(&reference, Field::Comment);
        let answer = match answer {
            Err(error) if !is_made(&error) => Err(error),
            Ok(IssueChanged::Full(shown)) => Ok(Some(shown)),
            // Made, and its comments are to be read.
            Ok(IssueChanged::Summary(_)) | Err(_) => Ok(None),
        };
        match answer {
            Ok(shown) => {
                if let Some(draft) = draft {
                    draft.state = State::Open;
                    draft.sent = None;
                    if draft.text.is_empty() {
                        self.discard(&reference, Field::Comment, cx);
                    }
                }
                cx.emit(match shown {
                    Some(shown) => Said::Commented {
                        reference,
                        comments: shown.comments,
                        earlier: shown.earlier_comments,
                    },
                    None => Said::Changed {
                        reference,
                        comments: true,
                    },
                });
                self.changed(cx);
            }
            Err(error) => {
                // Sent again, a comment that did arrive stands twice.
                let why = not_saved(&error, "Look at the comments before sending it again.");
                if let Some(draft) = draft {
                    draft.state = State::Open;
                    draft.take_back();
                    draft.said = Some(why.clone());
                }
                cx.emit(Said::Changed {
                    reference,
                    comments: true,
                });
                self.changed(cx);
                self.report(target, About::Write(Field::Comment), &why, cx);
            }
        }
    }

    /// Sends `message` to `session`, where it `may_be_there` from before.
    fn tell(
        &mut self,
        target: Target,
        session: String,
        message: String,
        may_be_there: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(host) = self.host.clone() else {
            return;
        };
        self.untold.remove(&target.reference);
        self.withdraw(&target.reference, About::Told, cx);
        cx.notify();
        let send = SessionSend {
            session: session.clone(),
            text: message.clone(),
            pane: None,
            enter: None,
            agent_only: Some(true),
            wait_for_draft: None,
            issue: None,
            created: None,
        };
        let answer = host.call(NodeId(target.node.clone()), send, cx);
        cx.spawn(async move |this, cx| {
            let Err(error) = answer.await else {
                return;
            };
            let said = sent::said(&session, &error, may_be_there);
            let said = format!("The comment is saved. {said}");
            let _ = this.update(cx, |d, cx| {
                d.report(&target, About::Told, &said, cx);
                let untold = Untold {
                    session,
                    message,
                    why: said,
                    may_be_there: may_be_there || sent::may_be_there(&error),
                    target: target.clone(),
                };
                d.untold.insert(target.reference, untold);
                cx.notify();
            });
        })
        .detach();
    }

    /// Gives a saved comment to its session once more.
    pub fn tell_again(&mut self, reference: &str, cx: &mut Context<Self>) {
        if let Some(untold) = self.untold.remove(reference) {
            let Untold {
                target,
                session,
                message,
                may_be_there,
                ..
            } = untold;
            self.tell(target, session, message, may_be_there, cx);
        }
    }
    pub fn leave_untold(&mut self, reference: &str, cx: &mut Context<Self>) {
        self.untold.remove(reference);
        self.withdraw(reference, About::Told, cx);
        cx.notify();
    }

    /// Changes one fact as `edit` says; `now` stands in place of the
    /// board's `was` until the board says something else.
    pub fn change(
        &mut self,
        target: &Target,
        fact: Fact,
        was: String,
        now: String,
        edit: EditIssue,
        cx: &mut Context<Self>,
    ) {
        let Some(host) = self.host.clone() else {
            return;
        };
        let key = (target.reference.clone(), fact);
        if !self.changing.insert(key.clone()) {
            let why = format!(
                "its {} is still being changed; try again in a moment",
                fact.name()
            );
            return self.report(target, About::Fact(fact), &why, cx);
        }
        self.withdraw(&target.reference, About::Fact(fact), cx);
        // Closing it with the draft's words is the draft's own save.
        let finish = (edit.status.as_deref() == Some("closed"))
            .then(|| self.get_mut(&target.reference, Field::Finish))
            .flatten()
            .map(|draft| {
                draft.state = State::Saving;
                draft.said = None;
                draft.asks_discard = false;
                draft.text.clone()
            });
        self.facts.insert(key.clone(), Landed::new(None, was, now));
        let answer = host.call(NodeId(target.node.clone()), edit, cx);
        let target = target.clone();
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |d, cx| {
                d.changing.remove(&key);
                let failed = answer.err().filter(|error| !is_made(error));
                let why = failed.map(|error| not_saved(&error, "Look at the issue again."));
                if why.is_some() {
                    d.facts.remove(&key);
                }
                // Refused too: the item may stand otherwise than it shows.
                cx.emit(Said::Changed {
                    reference: target.reference.clone(),
                    comments: false,
                });
                if let Some(sent) = finish
                    && let Some(draft) = d.get_mut(&target.reference, Field::Finish)
                {
                    draft.state = State::Open;
                    draft.said = why.clone();
                    if why.is_none() && draft.text == sent {
                        d.discard(&target.reference, Field::Finish, cx);
                    } else if why.is_none() {
                        draft.said = Some(
                            "It is finished, with what was written before you went on. Add the rest as a comment."
                                .into(),
                        );
                    }
                }
                if let Some(why) = why {
                    let why = format!("its {}: {why}", fact.name());
                    d.report(&target, About::Fact(fact), &why, cx);
                }
                d.changed(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Closes the item with the reason written, if any.
    pub fn finish(&mut self, reference: &str, was: String, cx: &mut Context<Self>) {
        let Some(draft) = self.get_mut(reference, Field::Finish) else {
            return;
        };
        if draft.state != State::Open {
            return;
        }
        let reason = Some(draft.text.trim().to_owned()).filter(|r| !r.is_empty());
        let target = draft.target.clone();
        let edit = EditIssue {
            reference: target.reference.clone(),
            status: Some("closed".into()),
            reason,
            ..EditIssue::default()
        };
        self.change(&target, Fact::State, was, "Finishing…".into(), edit, cx);
    }

    /// `read`, or what was saved in its place since it was read.
    pub fn text(&self, reference: &str, part: TextPart, read: &str) -> String {
        match self.texts.get(&(reference.to_owned(), part)) {
            Some(landed) if landed.covers(read) => landed.now.clone(),
            _ => read.to_owned(),
        }
    }
    /// What stands in place of the board's `read` while a change is on its
    /// way.
    pub fn fact(&self, reference: &str, fact: Fact, read: &str) -> Option<&str> {
        self.facts
            .get(&(reference.to_owned(), fact))
            .filter(|landed| landed.covers(read))
            .map(|landed| landed.now.as_str())
    }

    /// The board was read again: what it says now stands.
    pub fn board_read(&mut self, board: &Board) {
        self.facts.retain(|(reference, fact), landed| {
            board
                .find(reference)
                .is_none_or(|row| landed.outlasts(&fact_of(&board.rows[row], *fact)))
        });
        self.texts.retain(|(reference, part), landed| {
            *part != TextPart::Title
                || board
                    .find(reference)
                    .is_none_or(|row| landed.outlasts(&board.rows[row].title))
        });
    }
    /// The item's text was read again: what it says now stands.
    pub fn text_read(&mut self, reference: &str, read: impl Fn(TextPart) -> String) {
        self.texts.retain(|(r, part), landed| {
            r != reference || *part == TextPart::Title || landed.outlasts(&read(*part))
        });
    }

    fn report(&mut self, target: &Target, about: About, why: &str, cx: &mut Context<Self>) {
        if let Some(host) = &self.host {
            let status = Status::failure(format!("{}: {why}", target.id));
            self.reported
                .insert((target.reference.clone(), about), status.at);
            host.report(status, cx);
        }
    }

    /// The status line says this failure.
    pub fn is_reported(&self, reference: &str, about: About) -> bool {
        self.reported.contains_key(&(reference.to_owned(), about))
    }
    /// Takes back what was said of a failure that is no longer how it is.
    pub fn withdraw(&mut self, reference: &str, about: About, cx: &mut Context<Self>) {
        if let Some(at) = self.reported.remove(&(reference.to_owned(), about))
            && let Some(host) = &self.host
        {
            host.withdraw(at, cx);
        }
    }
}

/// A fact as the board's row says it.
pub(crate) fn fact_of(row: &crate::store::issue::Row, fact: Fact) -> String {
    match fact {
        Fact::State => row.raw_status.clone(),
        Fact::Kind => row.kind.clone(),
        Fact::Priority => row.priority.map(|p| p.to_string()).unwrap_or_default(),
    }
}

/// The change was made, and only reading it back failed.
fn is_made(error: &Error) -> bool {
    error.code == CHANGE_MADE
}

/// The node waited for its tracker in vain, or the app for the node: it may
/// have been saved.
fn is_unanswered(error: &Error) -> bool {
    error.code == CHANGE_UNKNOWN || may_have_arrived(error)
}

/// Why a save failed, and for one that may have arrived `then`, what to do.
fn not_saved(error: &Error, then: &str) -> String {
    if is_unanswered(error) {
        format!("It may have been saved, but no answer came. {then}")
    } else {
        format!("Not saved: {}", error.message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_saved_over_anothers_shows_wherever_the_board_was_read() {
        let landed = |before, was: &str, now: &str| Landed::new(before, was.into(), now.into());
        let theirs = landed(None, "First.", "Theirs.");
        let both = landed(Some(theirs), "Theirs.", "Both.");
        for read in ["First.", "Theirs.\n"] {
            assert!(both.covers(read) && both.outlasts(read), "{read}");
        }
        for read in ["Both.", "Later."] {
            assert!(!both.outlasts(read), "{read}");
        }
        // Set back to what it was, it is as the board says.
        let back = landed(Some(both), "Both.", "First.");
        assert!(back.covers("Both.") && !back.outlasts("First."));
        // One that does not follow on forgets what was before.
        assert!(!landed(Some(back), "Later.", "Mine.").covers("Theirs."));
    }
}
