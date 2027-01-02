//! The answers he stored and has not sent: in a group of their own under
//! what waits, over all desks. There he ticks some and sends them, each as
//! an answer sent at once goes, drops them, or shares them with one session
//! to discuss them. The desk keeps them: none is an agent's to see before that.

use crate::answer::{Draft, Gist, Said, UNCLEAR};
use crate::app::{DeskApp, Key, List};
use crate::carried;
use crate::desk::{self, Beside, Live, Running, Shown, Stored};
use crate::menus::Target;
use crate::model::{Ask, Choice, Form};
use crate::tokens::{self, CAP_TEXT, GAP, GAP_SMALL, META};
use crate::views::button;
use ahjo_app_kit::Error;
use ahjo_app_kit::frame::Status;
use ahjo_app_kit::popup::{self, OpensPopup, OpensPopupOnClick, Popup, PopupId, Spot};
use ahjo_app_kit::theme::{Theme, theme};
use ahjo_app_kit::widgets::field::{self, FieldEvent, TextField};
use ahjo_app_kit::widgets::finder::{self, Finder, FinderEvent, Lead};
use ahjo_app_kit::widgets::kit::{self, GripEdge, Kind, Phase};
use ahjo_app_kit::widgets::pane;
use ahjo_desk_contract::Discussion;
use gpui::{
    AnyElement, App, ClickEvent, ClipboardItem, Context, Entity, Focusable, MouseButton,
    SharedString, Subscription, Window, div, prelude::*, px,
};
use std::cell::Cell;
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;

/// Another answer was stored on another device while he was writing one.
const ELSEWHERE: &str = "Stored elsewhere since you began yours";

const TICK_FIRST: &str = "Tick the answers first";

/// The stored answers' group in the list.
#[derive(Default)]
pub struct Group {
    /// The ones he ticked, by their desk's address and their ask.
    ticked: HashSet<(String, String)>,
    /// Those on their way: they are neither ticked nor sent again.
    going: HashSet<(String, String)>,
    pub(crate) scroll: gpui::ScrollHandle,
    /// How tall it is drawn.
    seen: Rc<Cell<f32>>,
    /// While its edge is dragged, how it stood before.
    dragged: Option<Dragged>,
    discuss: Option<Discuss>,
}

#[derive(Clone, Copy)]
struct Dragged {
    /// The height kept then.
    kept: Option<f32>,
    /// How tall it was drawn.
    tall: f32,
    /// How tall it is with every row in sight.
    whole: f32,
}

impl Dragged {
    /// The height to keep with the edge dragged to `h`: as before where he
    /// saw nothing change, back where it began or every row in sight all along.
    fn to(self, h: f32) -> Option<f32> {
        let is_back = (h - self.tall).abs() < 1.;
        let shows_all = self.tall > self.whole - 1. && h > self.whole - 1.;
        if is_back || shows_all {
            self.kept
        } else {
            Some(h)
        }
    }
}

/// The popup he picks a session in, to discuss what he ticked.
struct Discuss {
    asked: Vec<Shown>,
    /// The sessions running, once the node has said.
    live: Option<Result<Live, Error>>,
    /// The one he picked, by its id on the node.
    picked: Option<SharedString>,
    sessions: Entity<Finder>,
    note: Entity<TextField>,
    popup: PopupId,
    _heard: [Subscription; 2],
}

impl Stored {
    /// The answer as he would have it in front of him in `ask`, as it is now:
    /// whole on the round it was for. A later round takes in only its words and
    /// files, since what he picked and marked was on what the old one showed.
    pub(crate) fn draft(&self, ask: &Ask) -> Draft {
        let at = |options: &[Choice], name: &str| options.iter().position(|it| it.name == name);
        let answer = &self.answer;
        let mut draft = Draft {
            words: answer.comment.clone(),
            attachments: answer.attachments.iter().map(|it| it.id.clone()).collect(),
            file_names: (answer.attachments.iter())
                .filter_map(|it| Some((it.id.clone(), it.name.clone()?)))
                .collect(),
            on: self.change,
            ..Draft::default()
        };
        let mut grill = BTreeMap::new();
        for (id, said) in &answer.answers {
            let options = ask.questions.iter().find(|q| q.id == *id);
            let options = options.map_or(&[][..], |q| &q.options);
            let rest = said.comment.strip_prefix(UNCLEAR);
            let said = Said {
                pick: said.pick.as_deref().and_then(|name| at(options, name)),
                words: rest.unwrap_or(&said.comment).trim().to_owned(),
                rec: said.rec,
                unclear: rest.is_some(),
            };
            grill.insert(id.clone(), said);
        }
        draft.grill = grill;
        if self.round == ask.round() {
            let picked = answer.options.first();
            draft.pick = picked.and_then(|name| at(&ask.options, name));
            draft.marks = (self.marks != ask.marks).then(|| self.marks.clone());
            return draft;
        }
        draft.marks = Some(self.marks.clone());
        let mut carried = Draft::default();
        carried::take_in(
            &mut carried,
            carried::written(&draft, ask.at_round(self.round)),
            draft,
        );
        carried
    }

    /// What its row says of it.
    pub(crate) fn gist(&self, ask: &Ask) -> Gist {
        Gist::of_answer(&self.answer, &self.answered(ask))
    }

    /// All he wrote in it, to copy.
    fn words(&self, ask: &Ask) -> String {
        let mut draft = self.draft(&self.answered(ask));
        draft.marks = Some(self.marks.clone());
        carried::written(&draft, ask.at_round(self.round))
    }

    /// The round of `ask` it is for, answered as stored, to show it as his
    /// answers are shown.
    fn answered(&self, ask: &Ask) -> Ask {
        let round = ask.at_round(self.round);
        Ask {
            answer: Some(self.answer.clone()),
            marks: self.marks.clone(),
            ..round.unwrap_or(ask).clone()
        }
    }
}

impl DeskApp {
    /// What he stored for `ask` on desk `d`.
    pub fn stored(&self, key: &Key) -> Option<&Stored> {
        let desk = self.desks.get(key.0)?;
        desk.stored.iter().find(|it| it.id == key.1)
    }

    /// The asks whose answers he stored, on every desk shown, the first stored
    /// first.
    pub fn stored_asks(&self) -> Vec<Key> {
        let mut all: Vec<(&str, Key)> = (self.on())
            .flat_map(|(d, desk)| desk.stored.iter().map(move |it| (d, it)))
            .map(|(d, it)| (it.answer.at.as_str(), (d, it.id.clone())))
            .filter(|(_, key)| self.ask(key).is_some() && !self.is_dropping(key))
            .collect();
        all.sort();
        all.into_iter().map(|(_, key)| key).collect()
    }

    /// What he stored for the ask `key`, as an answer to its round now.
    pub(crate) fn stored_draft(&self, key: &Key) -> Option<Draft> {
        Some(self.stored(key)?.draft(self.ask(key)?))
    }

    /// Whether the ask in front takes an answer that is stored: a job for his
    /// hands is done, and a notice closed, or they are sent back.
    pub fn stores(&self, ask: &Ask) -> bool {
        ask.is_open() && matches!(ask.form(), Form::Open | Form::Grill)
    }

    /// Takes the answers stored on desk `d` as they are now.
    pub(crate) fn take_stored(&mut self, d: usize, cx: &mut Context<Self>) {
        let url = self.desks[d].place.url.clone();
        let before = self.draft();
        let old = std::mem::replace(&mut self.desks[d].stored, desk::stored(&url));
        // One he wrote in and emptied again says nothing of its own.
        let stored = &self.desks[d].stored;
        self.drafts.retain(|at, draft| {
            let is_empty = || {
                let (at, on) = (draft.at, draft.on);
                let empty = Draft {
                    at,
                    on,
                    ..Draft::default()
                };
                on == 0 && *draft == empty
            };
            at.0 != url || !stored.iter().any(|it| it.id == at.1) || !is_empty()
        });
        for was in old {
            let key: Key = (d, was.id.clone());
            let Some(ask) = self.ask(&key) else { continue };
            // One opened and left as it was follows what is stored since.
            let at = (url.clone(), key.1, ask.round());
            let is_as_stored = self.drafts.get(&at).is_some_and(|draft| {
                let at = draft.at;
                *draft
                    == Draft {
                        at,
                        ..was.draft(ask)
                    }
            });
            if is_as_stored {
                self.drafts.remove(&at);
                self.drafts_changed = true;
            }
        }
        let desk = &self.desks[d];
        let is_there =
            |it: &(String, String)| it.0 != url || desk.stored.iter().any(|s| s.id == it.1);
        self.group.ticked.retain(is_there);
        if self.draft() != before {
            self.point_words(cx);
        }
    }

    /// He opened the stored answer to `key` and changed it, and neither stored
    /// it again nor sent it.
    fn is_changed_since(&self, key: &Key) -> bool {
        let (Some(ask), Some(stored)) = (self.ask(key), self.stored(key)) else {
            return false;
        };
        let at = (
            self.desks[key.0].place.url.clone(),
            key.1.clone(),
            ask.round(),
        );
        let draft = self.drafts.get(&at);
        draft.is_some_and(|draft| {
            let at = draft.at;
            *draft
                != Draft {
                    at,
                    ..stored.draft(ask)
                }
        })
    }

    /// He was writing an answer to the open ask `key` when another was stored
    /// elsewhere.
    fn is_stored_elsewhere(&self, key: &Key) -> bool {
        let (Some(ask), Some(stored)) = (self.ask(key), self.stored(key)) else {
            return false;
        };
        let (url, id) = self.at(key);
        let draft = self.drafts.get(&(url, id, ask.round()));
        ask.is_open() && draft.is_some_and(|draft| draft.on != stored.change)
    }

    /// What he is writing is to take the place of the stored answer to `key`,
    /// which he is shown.
    fn keep_mine(&mut self, key: &Key, cx: &mut Context<Self>) {
        let (Some(ask), Some(stored)) = (self.ask(key), self.stored(key)) else {
            return;
        };
        let (round, change) = (ask.round(), stored.change);
        let (url, id) = self.at(key);
        let at = (url, id, round);
        if let Some(mine) = self.drafts.get_mut(&at) {
            mine.on = change;
            self.settle_refusal(&at);
            self.drafts_changed = true;
            cx.notify();
        }
    }

    /// Takes the stored answer to `key` in place of what he was writing.
    fn use_stored(&mut self, key: &Key, cx: &mut Context<Self>) {
        let Some(round) = self.ask(key).map(Ask::round) else {
            return;
        };
        let (url, id) = self.at(key);
        let at = (url, id, round);
        let Some(mine) = self.drafts.remove(&at) else {
            return;
        };
        self.settle_refusal(&at);
        self.drafts_changed = true;
        self.point_words(cx);
        let me = cx.weak_entity();
        let said = Status::new("What you were writing is put aside");
        let said = said.action("Undo", move |_, cx| {
            let (at, mine) = (at.clone(), mine.clone());
            let _ = me.update(cx, |app, cx| {
                app.drafts.insert(at, mine);
                app.drafts_changed = true;
                app.point_words(cx);
                cx.notify();
            });
        });
        self.frame.update(cx, |f, cx| f.report(said, cx));
        cx.notify();
    }

    /// Which desk and ask `key` is, whatever becomes of the desks' order.
    fn at(&self, key: &Key) -> (String, String) {
        (self.desks[key.0].place.url.clone(), key.1.clone())
    }

    /// The ticked ones, in the list's order.
    fn ticked(&self) -> Vec<Key> {
        let mut all = self.stored_asks();
        all.retain(|key| self.group.ticked.contains(&self.at(key)));
        all
    }

    pub fn tick(&mut self, key: &Key, cx: &mut Context<Self>) {
        let named = self.at(key);
        if !self.group.going.contains(&named) && !self.group.ticked.remove(&named) {
            self.group.ticked.insert(named);
        }
        cx.notify();
    }

    pub(crate) fn untick(&mut self, key: &Key) {
        let named = self.at(key);
        self.group.ticked.remove(&named);
    }

    fn tick_all(&mut self, cx: &mut Context<Self>) {
        let all = self.stored_asks();
        let all: HashSet<_> = (all.iter().map(|key| self.at(key)))
            .filter(|it| !self.group.going.contains(it))
            .collect();
        self.group.ticked = if self.group.ticked == all {
            HashSet::new()
        } else {
            all
        };
        cx.notify();
    }

    /// The ticked answers as he sees them, or why nothing can be done with
    /// them yet.
    fn chosen(&self) -> Result<Vec<Shown>, String> {
        let ticked = self.ticked();
        if ticked.is_empty() {
            return Err(TICK_FIRST.into());
        }
        let changed: Vec<&str> = (ticked.iter().filter(|key| self.is_changed_since(key)))
            .map(|key| key.1.as_str())
            .collect();
        if !changed.is_empty() {
            return Err(format!(
                "You changed your answer to {} since you stored it. Store it again first",
                changed.join(", ")
            ));
        }
        let shown = |key: &Key| {
            let (url, id) = self.at(key);
            Some((url, id, self.stored(key)?.change))
        };
        Ok(ticked.iter().filter_map(shown).collect())
    }

    /// Sends the ticked answers, each to the agent that asked. One the desk
    /// refuses stays, with why.
    pub fn send_ticked(&mut self, cx: &mut Context<Self>) {
        let asked = match self.chosen() {
            Ok(asked) => asked,
            Err(why) => return self.fail(why, cx),
        };
        let going: Vec<(String, String)> = (asked.iter())
            .map(|(url, id, _)| (url.clone(), id.clone()))
            .collect();
        for it in &going {
            self.group.ticked.remove(it);
            self.group.going.insert(it.clone());
        }
        self.follows();
        cx.notify();
        // The desk keeps whom to tell: the word that they went may be lost.
        let tells = self.config.tell_session;
        cx.spawn(async move |this, cx| {
            let done = desk::off(async move { Ok(desk::send_stored(asked, tells).await) }).await;
            let _ = this.update(cx, |app, cx| {
                for it in &going {
                    app.group.going.remove(it);
                }
                let went_well = match done {
                    Ok(done) => app.stored_sent(done, cx),
                    Err(e) => {
                        app.fail(format!("Not sent · {}", e.message), cx);
                        false
                    }
                };
                app.followed(went_well, cx);
            });
        })
        .detach();
    }

    /// Drops the ticked answers without sending them.
    fn drop_ticked(&mut self, cx: &mut Context<Self>) {
        let ticked = self.ticked();
        if ticked.is_empty() {
            return self.fail(TICK_FIRST, cx);
        }
        self.unstore(&ticked, cx);
    }

    /// What became of the answers he sent; whether all of them went.
    fn stored_sent(&mut self, done: desk::SentStored, cx: &mut Context<Self>) -> bool {
        let place = |app: &Self, url: &str| app.desks.iter().position(|it| it.place.url == url);
        let count = done.sent.len();
        for (url, now) in done.sent {
            let Some(d) = place(self, &url) else { continue };
            self.desks[d].stored.retain(|it| it.id != now.id);
            self.drafts
                .remove(&(url.clone(), now.id.clone(), now.round()));
            self.drafts_changed = true;
            self.answered_here
                .insert((url, now.id.clone(), now.round()));
            self.take_now(d, now);
            self.tell_elsewhere(d, cx);
        }
        let mut whys = vec![];
        for (url, id, why) in done.refused {
            // Most whys name the ask themselves.
            whys.push(if why.contains(&id) {
                why.clone()
            } else {
                format!("{id}: {why}")
            });
            let its = place(self, &url).map(|d| &mut self.desks[d].stored);
            if let Some(it) = its.into_iter().flatten().find(|it| it.id == id) {
                it.refused = Some(why);
            }
        }
        if count > 0 {
            let answers = if count == 1 { "answer" } else { "answers" };
            self.toast(format!("{count} {answers} sent"), cx);
        }
        let went_well = whys.is_empty();
        if !went_well {
            self.fail(format!("Not sent · {}", whys.join("\n")), cx);
        }
        // He may have had one of them in front.
        let listed = self.listed();
        if self
            .current
            .as_ref()
            .is_some_and(|key| !listed.contains(key))
        {
            self.open(self.first_listed(), cx);
        }
        cx.notify();
        went_well
    }

    /// Drops the answer stored for `key`, whose ask he dropped.
    pub(crate) fn drop_stored(&mut self, key: &Key, cx: &mut Context<Self>) {
        let Some(change) = self.stored(key).map(|it| it.change) else {
            return;
        };
        let (url, id) = self.at(key);
        let key = key.clone();
        cx.spawn(async move |this, cx| {
            let done = desk::off(desk::drop_stored(vec![(url, id, change)])).await;
            let _ = this.update(cx, |app, cx| match done {
                Ok(()) => {
                    let its = &mut app.desks[key.0].stored;
                    its.retain(|it| it.id != key.1 || it.change != change);
                    let listed = app.listed();
                    if app.current.as_ref() == Some(&key) {
                        app.point_words(cx);
                        if !listed.contains(&key) {
                            app.open(app.first_listed(), cx);
                        }
                    }
                    cx.notify();
                }
                Err(e) => app.fail(format!("Not dropped · {}", e.message), cx),
            });
        })
        .detach();
    }

    // ---- Discuss with… ----

    /// Opens the popup he picks a session in, from `spot`.
    pub fn open_discuss(&mut self, spot: Spot, window: &mut Window, cx: &mut Context<Self>) {
        let asked = match self.chosen() {
            Ok(asked) => asked,
            Err(why) => return self.fail(why, cx),
        };
        let sessions = cx.new(|cx| Finder::new("discuss", "Which session?", cx));
        let note = cx.new(|cx| TextField::new(cx, "A note, if you like"));
        let heard = [
            cx.subscribe_in(&sessions, window, |app, _, e, window, cx| {
                let Some(discuss) = &mut app.group.discuss else {
                    return;
                };
                if let FinderEvent::Take(id) = e {
                    discuss.picked = Some(id.clone());
                }
                field::focus(&discuss.note.clone(), window, cx);
                cx.notify();
            }),
            cx.subscribe_in(&note, window, |app, _, e, window, cx| match e {
                // Still down from picking the session.
                FieldEvent::Submit | FieldEvent::SubmitAlt if app.is_held => {}
                FieldEvent::Submit | FieldEvent::SubmitAlt => app.discuss(cx),
                FieldEvent::Tab | FieldEvent::TabBack => {
                    if let Some(discuss) = &app.group.discuss {
                        finder::focus(&discuss.sessions.clone(), window, cx);
                    }
                }
                _ => {}
            }),
        ];
        let drawn = popup::drawn(&cx.entity(), |app, _, cx| app.discuss_form(cx), cx);
        let focus = sessions.read(cx).query.read(cx).focus_handle(cx);
        let popup = self.frame.update(cx, |frame, cx| {
            frame.open_popup("discuss", Popup::beside(spot, drawn).focus(focus), cx)
        });
        finder::focus(&sessions, window, cx);
        self.group.discuss = Some(Discuss {
            asked,
            live: None,
            picked: None,
            sessions,
            note,
            popup,
            _heard: heard,
        });
        let node = self.config.node();
        cx.spawn(async move |this, cx| {
            let live = desk::off(desk::live(node)).await;
            let _ = this.update(cx, |app, cx| {
                if let Some(discuss) = app.group.discuss.as_mut().filter(|it| it.popup == popup) {
                    discuss.live = Some(live);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The note he is writing for a session, and what he searches it by.
    pub fn discussing(&self, cx: &App) -> Option<(String, String)> {
        let discuss = self.group.discuss.as_ref()?;
        let query = discuss.sessions.read(cx).query.read(cx).text.clone();
        Some((discuss.note.read(cx).text.clone(), query))
    }

    fn discuss_form(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = theme(cx).clone();
        let discuss = self.group.discuss.as_ref()?;
        let picked = discuss.picked.clone();
        let said = match &discuss.live {
            None => Some(("Reading which sessions run…".to_owned(), t.dim)),
            Some(Err(e)) => Some((e.message.clone(), t.error)),
            Some(Ok(live)) if live.agents().is_empty() => {
                Some(("No agent is running.".to_owned(), t.dim))
            }
            Some(Ok(_)) => None,
        };
        let running = |it: &Running| finder::Choice {
            id: it.id.clone().into(),
            label: it.name.clone(),
            detail: it.asks.then(|| "asks you something".to_owned()),
            lead: if it.asks { Lead::Waiting } else { Lead::None },
            ..Default::default()
        };
        let live = discuss.live.as_ref().and_then(|live| live.as_ref().ok());
        let choices: Vec<_> = live
            .iter()
            .flat_map(|it| &it.sessions)
            .filter(|it| it.runs_agent)
            .map(running)
            .collect();
        let name = live.and_then(|it| {
            it.sessions
                .iter()
                .find(|it| Some(&*it.id) == picked.as_deref())
        });
        let label = name.map_or("Discuss".into(), |it| format!("Discuss with {}", it.name));
        discuss.sessions.update(cx, |finder, _| {
            finder.offer(None, choices, vec![], picked.clone().into_iter().collect());
        });
        let fields = div()
            .flex()
            .flex_col()
            .gap(px(GAP_SMALL))
            .p(px(GAP))
            .child(discuss.sessions.clone())
            .children(said.map(|(words, ink)| kit::note(&t, words, Some(ink))))
            .child(discuss.note.clone());
        let kind = if picked.is_some() {
            Kind::Primary
        } else {
            Kind::Plain
        };
        let acts = div().flex().justify_end().p(px(GAP)).child(
            button(&t, "discuss-go", label, kind)
                .debug_selector(|| "discuss-go".into())
                .tooltip(kit::tip(
                    "They hear it as your thinking, not as decisions · Enter",
                ))
                .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.discuss(cx))),
        );
        let form = popup::form("discuss-fields", fields, acts);
        Some(
            form.w(px(tokens::DISCUSS_W))
                .text_color(t.text)
                .into_any_element(),
        )
    }

    /// Tells the session he picked what he ticked and his note, as thinking.
    fn discuss(&mut self, cx: &mut Context<Self>) {
        let Some(discuss) = &self.group.discuss else {
            return;
        };
        let live = discuss.live.as_ref().and_then(|live| live.as_ref().ok());
        let picked = live.and_then(|live| {
            let is_it = |it: &&Running| Some(&*it.id) == discuss.picked.as_deref();
            live.sessions.iter().find(is_it).cloned()
        });
        let Some(to) = picked else {
            return self.toast("Pick a session first", cx);
        };
        let (asked, popup) = (discuss.asked.clone(), discuss.popup);
        let note = discuss.note.read(cx).text.trim().to_owned();
        self.group.discuss = None;
        self.frame
            .update(cx, |frame, cx| frame.close_popup(popup, cx));
        self.discuss_with(to, asked, note, None, cx);
    }

    /// Tells `to`, `beside` what he has half written there if he chose that.
    fn discuss_with(
        &mut self,
        to: Running,
        asked: Vec<Shown>,
        note: String,
        beside: Option<Beside>,
        cx: &mut Context<Self>,
    ) {
        let (node, name) = (self.config.node(), to.name.clone());
        self.follows();
        cx.spawn(async move |this, cx| {
            let sent = desk::discuss(node, to.clone(), asked.clone(), note.clone(), beside);
            let told = desk::off(sent).await;
            let _ = this.update(cx, |app, cx| {
                app.followed(told.is_ok(), cx);
                if told.is_ok() {
                    app.group.ticked.clear();
                }
                app.thinking_told(&name, told, beside, cx, move |app, beside, cx| {
                    app.discuss_with(to.clone(), asked.clone(), note.clone(), Some(beside), cx);
                });
            });
        })
        .detach();
    }

    /// Puts `text`, begun on the browser page, `beside` what he has half
    /// written in the session `to`.
    fn tell_text(&mut self, to: Running, text: String, beside: Beside, cx: &mut Context<Self>) {
        let node = self.config.node();
        self.follows();
        cx.spawn(async move |this, cx| {
            let sent = desk::tell_beside(node, to.clone(), text.clone(), beside);
            let told = desk::off(sent).await;
            let _ = this.update(cx, |app, cx| {
                app.followed(told.is_ok(), cx);
                let name = to.name.clone();
                app.thinking_told(&name, told, Some(beside), cx, move |app, beside, cx| {
                    app.tell_text(to.clone(), text.clone(), beside, cx);
                });
            });
        })
        .detach();
    }

    /// Tells its session of a discussion begun on the browser page, if that
    /// runs here; whether it is to be told later.
    pub(crate) async fn tell_thinking(
        this: &gpui::WeakEntity<Self>,
        base: &str,
        node: &str,
        it: Discussion,
        live: &Live,
        cx: &mut gpui::AsyncApp,
    ) -> bool {
        let named = |to: &&Running| to.runs_agent && to.name == it.session;
        let to = live.sessions.iter().find(named);
        // One that asks him something is told once that is answered.
        if to.map_or(live.is_partial, |to| to.asks) {
            return true;
        }
        let Ok(()) = this.update(cx, |app, _| app.follows()) else {
            return false;
        };
        let base = base.to_owned();
        let to = to.cloned();
        let mut text = String::new();
        let told = match &to {
            None => Err(Error::new("not_running", "no agent runs in it now")),
            Some(to) => match desk::off(desk::take_discussion(base.clone(), it.id)).await {
                Ok(Some(taken)) => {
                    text = taken;
                    let sent = desk::tell(node.to_owned(), to.id.clone(), text.clone(), None);
                    desk::off(sent).await.map(|()| true)
                }
                // Another app tells it.
                Ok(None) => Ok(false),
                Err(e) => Err(e),
            },
        };
        if told.as_ref().is_err_and(|e| !desk::may_have_arrived(e))
            && let Err(e) = desk::off(desk::drop_discussion(base, it.id)).await
        {
            log::warn!("a discussion that was not told stays recorded: {e}");
        }
        let _ = this.update(cx, |app, cx| {
            app.followed(told.is_ok(), cx);
            match told {
                Ok(false) => {}
                told => {
                    let again = move |app: &mut Self, beside, cx: &mut Context<Self>| {
                        if let Some(to) = to.clone() {
                            app.tell_text(to, text.clone(), beside, cx);
                        }
                    };
                    app.thinking_told(&it.session, told.map(drop), None, cx, again);
                }
            }
        });
        false
    }

    /// Whether the session `name` heard what he wants to discuss, or has it
    /// `beside` his own words. Where those are half written and he has not
    /// chosen yet, he is offered to have it told `again` beside them.
    fn thinking_told(
        &mut self,
        name: &str,
        told: Result<(), Error>,
        beside: Option<Beside>,
        cx: &mut Context<Self>,
        again: impl Fn(&mut Self, Beside, &mut Context<Self>) + 'static,
    ) {
        match told {
            Ok(()) if beside == Some(Beside::Pasted) => {
                self.toast(format!("Pasted in {name}, not sent"), cx);
            }
            Ok(()) => {
                self.toast(format!("{name} told · your answers stay stored"), cx);
            }
            // Nothing went in, and his press can be made again once it can.
            Err(e)
                if desk::is_half_written(&e)
                    || beside.is_some() && (desk::is_unsent(&e) || e.code == desk::UNLISTED) =>
            {
                let status = match desk::is_half_written(&e) {
                    true => Status::lasting(format!(
                        "You have a half-written message in {name}. Nothing was sent."
                    )),
                    false => Status::failure(format!("{name} was not told: {}", e.message)),
                };
                let again = std::rc::Rc::new(again);
                let press = |beside| {
                    let (me, again) = (cx.weak_entity(), again.clone());
                    move |_: &mut gpui::Window, cx: &mut gpui::App| {
                        let _ = me.update(cx, |app, cx| again(app, beside, cx));
                    }
                };
                let status = status
                    .action("Send anyway", press(Beside::Sent))
                    .other("Just paste", press(Beside::Pasted));
                self.say(status, cx);
            }
            Err(e) => {
                let is_told = match desk::may_have_arrived(&e) {
                    true => "may not have been told",
                    false => "was not told",
                };
                let words = format!("{name} {is_told} what you want to discuss: {}", e.message);
                self.say(Status::failure(words), cx);
            }
        }
    }

    // ---- How they are drawn ----

    /// The group of stored answers, under what waits.
    pub(crate) fn stored_group(
        &mut self,
        t: &Theme,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.list != List::Waiting {
            return None;
        }
        let all = self.stored_asks();
        if all.is_empty() {
            return None;
        }
        let ticked = self.ticked().len();
        let is_going = |app: &Self, key: &Key| app.group.going.contains(&app.at(key));
        let width = width - tokens::TICK_ROOM;
        let mut rows = vec![];
        for key in &all {
            let (Some(ask), Some(stored)) = (self.ask(key).cloned(), self.stored(key).cloned())
            else {
                continue;
            };
            let (named, going) = (self.at(key), is_going(self, key));
            let on = self.group.ticked.contains(&named);
            let why = match (&stored.refused, self.is_changed_since(key)) {
                (Some(why), _) => Some((why.clone(), t.error)),
                // Its row says so already.
                (None, true) if self.refusal(key.0, &ask).is_some() => None,
                (None, true) if self.is_stored_elsewhere(key) => {
                    Some((ELSEWHERE.to_owned(), t.needs))
                }
                (None, true) => Some(("Changed since you stored it".to_owned(), t.needs)),
                (None, false) => None,
            };
            let lit = if self.current.as_ref() == Some(key) {
                1.
            } else {
                0.
            };
            let face = self.theme_of(key.0, t);
            let why = why.map(|(why, ink)| {
                div()
                    .debug_selector(|| "stored-why".into())
                    .flex_1()
                    .min_w_0()
                    .text_size(px(CAP_TEXT))
                    .text_color(ink)
                    .child(why)
            });
            // Its ask takes no answer any more: all that is left is to drop it.
            let drop = (!ask.is_open()).then(|| {
                let (its, at) = (key.clone(), format!("drop-{}", key.1));
                button(&face, "drop-row", "Drop", Kind::Plain)
                    // Its own ground, over whatever the row's painting shows.
                    .bg(face.raised)
                    .debug_selector(move || at.clone())
                    .on_click(cx.listener(move |app, e: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        // The next row comes under the second press of a double click.
                        if e.click_count() < 2 {
                            app.unstore(std::slice::from_ref(&its), cx)
                        }
                    }))
            });
            let foot = (why.is_some() || drop.is_some()).then(|| {
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(GAP_SMALL))
                    .children(why)
                    .children(drop)
            });
            let row = self
                .ask_row(t, &face, key, &ask, (width, lit, 1.), cx)
                .children(foot);
            let (ticks, opens) = (key.clone(), key.clone());
            let id = format!("{}-{}", key.0, key.1);
            let box_at = format!("tick-{}", key.1);
            let row_at = format!("stored-row-{}", key.1);
            rows.push(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .when(going, |d| d.opacity(tokens::GOING))
                    .child(
                        tick(t, SharedString::from(format!("tick-{id}")), on)
                            .debug_selector(move || box_at.clone())
                            .on_click(
                                cx.listener(move |app, _: &ClickEvent, _, cx| app.tick(&ticks, cx)),
                            ),
                    )
                    .child(
                        row.id(SharedString::from(format!("stored-{id}")))
                            .debug_selector(move || row_at.clone())
                            .flex_1()
                            .min_w_0()
                            .cursor_pointer()
                            .on_popup(
                                MouseButton::Right,
                                DeskApp::on_right(Target::Ask(key.clone()), cx),
                            )
                            .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                                app.open(Some(opens.clone()), cx)
                            })),
                    ),
            );
        }
        let head = div()
            .flex()
            .items_center()
            .child(
                tick(t, "tick-all", ticked == all.len())
                    .debug_selector(|| "tick-all".into())
                    .tooltip(kit::tip("All of them"))
                    .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.tick_all(cx))),
            )
            .child(kit::group_label(t, format!("Stored · {}", all.len())));
        let ready = ticked > 0;
        let acts = div()
            .flex()
            .flex_wrap()
            .gap(px(GAP_SMALL))
            .pt(px(GAP_SMALL))
            .child(
                button(
                    t,
                    "send-ticked",
                    "Send answers",
                    if ready { Kind::Primary } else { Kind::Plain },
                )
                .debug_selector(|| "send-ticked".into())
                .tooltip(kit::tip("Each to the agent that asked"))
                // A double click is one press: its second finds nothing ticked.
                .on_click(cx.listener(|app, e: &ClickEvent, _, cx| {
                    if e.click_count() < 2 {
                        app.send_ticked(cx);
                    }
                })),
            )
            .child(
                button(t, "discuss-with", "Discuss with…", Kind::Plain)
                    .debug_selector(|| "discuss-with".into())
                    .tooltip(kit::tip(
                        "One session hears them as your thinking, and they stay stored",
                    ))
                    .on_popup_click(popup::to_page(
                        cx.entity().downgrade(),
                        |app, spot, window, cx| app.open_discuss(spot, window, cx),
                    )),
            )
            .child(
                button(t, "drop-ticked", "Drop", Kind::Plain)
                    .debug_selector(|| "drop-ticked".into())
                    .on_click(cx.listener(|app, e: &ClickEvent, _, cx| {
                        if e.click_count() < 2 {
                            app.drop_ticked(cx);
                        }
                    })),
            );
        let grip = self.stored_grip(t, window, cx);
        let seen = self.group.seen.clone();
        let most = match self.config.stored_h {
            Some(kept) => px(kept.max(self.stored_least())).into(),
            None => gpui::relative(tokens::STORED_SHARE),
        };
        Some(
            div()
                .debug_selector(|| "stored-group".into())
                .relative()
                // It gives way before the asks over it lose their last row.
                .flex_initial()
                .min_h_0()
                .max_h(most)
                .flex()
                .flex_col()
                .border_t_1()
                .border_color(t.divider)
                .p(px(tokens::LIST_PAD))
                .text_size(px(META))
                .child(head)
                .child(
                    pane::scroll("stored")
                        .track_scroll(&self.group.scroll)
                        .flex_initial()
                        .gap(px(tokens::LIST_PAD / 2.))
                        .children(rows),
                )
                .child(acts)
                .child(
                    gpui::canvas(
                        move |at, window, cx| {
                            let tall = f32::from(at.size.height);
                            // The grip drags from what is drawn, not from
                            // what was before rows came or went.
                            if seen.replace(tall) != tall {
                                window.defer(cx, |window, _| window.refresh());
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_full(),
                )
                .child(grip)
                .into_any_element(),
        )
    }

    /// The least the group is dragged to: its head and buttons, and the
    /// tallest of its rows whole.
    fn stored_least(&self) -> f32 {
        let scroll = &self.group.scroll;
        let rows = (0..).map_while(|i| scroll.bounds_for_item(i));
        let row = rows
            .map(|row| f32::from(row.size.height))
            .fold(0., f32::max);
        self.group.seen.get() - f32::from(scroll.bounds().size.height) + row
    }

    /// The group's top edge, dragged to show more or fewer of its rows while
    /// the asks over it keep one; a double click puts it back at its share of
    /// the list.
    fn stored_grip(
        &self,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Deferred {
        let tall = self.group.seen.get();
        let whole = tall + f32::from(self.group.scroll.max_offset().y);
        let most = tall + f32::from(self.rail.bounds().size.height) - tokens::WAITING_MIN;
        let me = cx.entity().downgrade();
        kit::grip(
            t,
            "grip-stored",
            GripEdge::Top,
            tall,
            (self.stored_least(), most),
            window,
            cx,
            move |h, phase, _, cx| {
                let _ = me.update(cx, |app, cx| {
                    let began = app.group.dragged.take();
                    let kept = app.config.stored_h;
                    app.config.stored_h = match (phase, began) {
                        (Phase::Moving, began) => {
                            let began = began.unwrap_or(Dragged { kept, tall, whole });
                            app.group.dragged = Some(began);
                            began.to(h)
                        }
                        (Phase::Kept, Some(began)) => began.to(h),
                        // Pressed and let go where it was.
                        (Phase::Kept, None) => kept,
                        (Phase::Reset, _) => None,
                    };
                    let was = began.map_or(kept, |began| began.kept);
                    if phase != Phase::Moving && app.config.stored_h != was {
                        app.keep_config(cx);
                    }
                    cx.notify();
                });
            },
        )
    }

    /// What he stored for the ask in front, to read and copy: when that takes
    /// no answer any more, and when he was writing one as it was stored
    /// elsewhere.
    pub(crate) fn stored_beside(
        &mut self,
        t: &Theme,
        key: &Key,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (ask, stored) = (self.ask(key)?, self.stored(key)?);
        let is_open = ask.is_open();
        if is_open && !self.is_stored_elsewhere(key) {
            return None;
        }
        let said = stored.answered(ask);
        let says = if is_open {
            ELSEWHERE.to_owned()
        } else {
            format!(
                "Stored, not sent. {}",
                stored.refused.as_deref().unwrap_or_default()
            )
        };
        let words = stored.words(ask);
        let files = self.sent_pictures(t, key.0, &said, cx);
        let (key, mine) = (key.clone(), key.clone());
        Some(
            div()
                .debug_selector(|| "stored-beside".into())
                .flex()
                .flex_col()
                .gap(px(GAP_SMALL))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(GAP_SMALL))
                        .text_size(px(META))
                        .text_color(t.text2)
                        .child(div().flex_1().min_w_0().child(says))
                        // One to be used instead needs no copying.
                        .children((!is_open).then(|| {
                            button(t, "copy-stored", "Copy your words", Kind::Quiet).on_click(
                                move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(words.clone()))
                                },
                            )
                        }))
                        .child(if is_open {
                            button(t, "use-stored", "Use this one", Kind::Quiet)
                                .debug_selector(|| "use-stored".into())
                                .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                                    app.use_stored(&key, cx)
                                }))
                        } else {
                            button(t, "drop-stored", "Drop", Kind::Quiet)
                                .debug_selector(|| "drop-stored".into())
                                .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                                    app.unstore(std::slice::from_ref(&key), cx)
                                }))
                        })
                        .children(is_open.then(|| {
                            button(t, "keep-mine", "Keep mine", Kind::Quiet)
                                .debug_selector(|| "keep-mine".into())
                                .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                                    app.keep_mine(&mine, cx)
                                }))
                        })),
                )
                .child(self.said_turn(t, &said, files, cx))
                .into_any_element(),
        )
    }
}

/// The box that ticks a row, with room to press round it.
fn tick(t: &Theme, id: impl Into<gpui::ElementId>, on: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .w(px(tokens::TICK_ROOM))
        .py(px(GAP_SMALL))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .child(kit::tick(t, on))
}
