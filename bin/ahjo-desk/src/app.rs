//! The Desk's window: the shared surface where an agent's ask is shown (its
//! pictures, clips, page or document) and the user answers it in his
//! own words, marking what he sees. Every desk's open asks in one queue; the
//! one in front, its rounds as a dialogue, what he has written and marked
//! on it so far, and the surface that shows and takes marks.

use crate::answer::{self, Draft, DraftKey, Said, Verdict};
use crate::desk::{self, Place};
use crate::marks::{self, Tool};
use crate::model::{self, Ask, Compare, Form, Mark, Media, MediaKind, Reply};
use crate::page::{self, FromPage};
use crate::player::{Out, Player};
use crate::sending::Leave;
use crate::tokens;
use crate::video::Clip;
use crate::world::World;
use ahjo_app_kit::Error;
use ahjo_app_kit::connections::Connected;
use ahjo_app_kit::frame::{self, AppFrame, Cover, FrameEvent, Layer, Status};
use ahjo_app_kit::menu::MenuRow;
use ahjo_app_kit::popup::Spot;
use ahjo_app_kit::settings_file::{self, KeepsSettings, SettingsFile};
use ahjo_app_kit::web_view::WebSurface;
use ahjo_app_kit::widgets::cursor;
use ahjo_app_kit::widgets::field::{self, AttachmentEvent, FieldEvent, TextField};
use ahjo_app_kit::widgets::theme_picker::{self, Picker};
use gpui::{
    App, AppContext, AsyncApp, Bounds, ClipboardEntry, ClipboardItem, Context, Entity, FocusHandle,
    Focusable, ImageFormat, KeyDownEvent, Pixels, Point, RenderImage, Subscription, WeakEntity,
    Window,
};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

/// Where a desk's asks stand.
pub enum Reach {
    Loading,
    Ok,
    /// Nothing answered: its server is not running, or its home is away.
    /// Not an error while another desk answers; the settings button says it
    /// quietly, and the list when it shows asks as last read.
    Away(Error),
    /// The desk answered wrongly: an error he sees.
    Failed(Error),
}

/// How the desks stand together: at least one read, none read while some
/// are still being reached, or none answering at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reached {
    Some,
    Waiting,
    None,
}

/// What a set of desks comes to.
pub fn reached<'a>(each: impl Iterator<Item = &'a Reach>) -> Reached {
    let mut waiting = false;
    for r in each {
        match r {
            Reach::Ok => return Reached::Some,
            Reach::Loading => waiting = true,
            Reach::Away(_) | Reach::Failed(_) => {}
        }
    }
    if waiting {
        Reached::Waiting
    } else {
        Reached::None
    }
}

pub struct DeskState {
    pub place: Place,
    pub asks: Vec<Ask>,
    /// The answers he stored on it and has not sent.
    pub stored: Vec<desk::Stored>,
    pub reach: Reach,
    /// What its asks wear, once the desk has said; none for a desk that
    /// declares no world.
    pub world: Option<World>,
    /// Its world has been asked for: once, when the desk first answers.
    world_asked: bool,
    /// The answers, by ask and round, whose session was still to be told when
    /// it was last asked.
    untold: HashMap<(String, u32), desk::Telling>,
    /// The sessions of asks answered elsewhere are being told.
    telling: bool,
    /// Something changed meanwhile: once more after that.
    tell_again: bool,
    /// When he was told that they wait for a node that does not answer, while
    /// they do.
    silence: Option<SystemTime>,
    /// How many times its asks were asked for: only the last read counts.
    reads: u64,
    /// What was read of it is about to be kept on disk.
    keeping: bool,
    /// Its project's status in the register (`paused`, `retired`); none
    /// for an active one, or one whose status is not known.
    pub status: Option<String>,
    /// Shown and read: on by his choice in Settings, else unless its
    /// project is paused or retired. A desk off is never asked anything.
    pub shown: bool,
}

/// How many times in a row the node was asked what runs there, for the sessions
/// to be told of an answer, and did not say, or not all; and since when an
/// answer another app sent is seen whose session is not there.
#[derive(Default)]
struct Tries {
    failed: usize,
    partial: usize,
    strange: HashMap<String, usize>,
    /// How often a minute was waited.
    waited: usize,
}

/// Where an answer can go whose session is gone: what runs on the node, its
/// projects and its agents.
type Whereto = (desk::Live, Vec<desk::Project>, Vec<String>);

/// How a session is told of an answer.
struct Way {
    /// The desk that keeps the telling until it is done, if it does.
    kept: Option<String>,
    /// He said to tell it again, though the session may have heard.
    again: Option<Doubt>,
    config: desk::Config,
    /// The session, when it is known; without, the one the ask came from, or
    /// the one of its name.
    to: Option<desk::Running>,
    /// See [`DeskApp::where_to`].
    quit: Vec<String>,
}

/// The session that asked may have heard his answer.
#[derive(Clone)]
struct Doubt {
    why: String,
    /// What names it on the desk that keeps the telling: his word to tell it
    /// again, or somebody else, counts for this one only.
    claim: String,
    /// He is told of it with an offer. Not of one where the failure itself says
    /// that the session is gone.
    is_said: bool,
}

/// What came of trying to tell a session.
enum Tried {
    Told,
    /// Another app tells it or has, or he is asked whether to.
    Elsewhere,
    /// The ask went to another session meanwhile, which is to be told.
    Moved,
    /// It takes no words until what this says.
    Waits(&'static str),
    /// It may be among those the node could not list.
    Unlisted,
    /// The node did not say.
    Away(Error),
    /// The desk did not say whether this app is to tell it.
    DeskAway(Error),
    /// It is gone, or its agent is; and its note may have come there all the
    /// same, if there is a doubt.
    Gone(Whereto, Option<Doubt>),
    /// The note failed.
    Failed {
        why: Error,
        /// Why the node did not say whether the session is there, if it did not.
        unsaid: Option<Error>,
        /// The session it was for, where it was seen.
        to: Option<desk::Running>,
        doubt: Doubt,
    },
}

/// Whether he answered `ask` somewhere else than in an app: in a chat, or on
/// the browser page.
fn is_elsewhere(ask: &Ask) -> bool {
    (ask.answer.as_ref()).is_some_and(|answer| answer.via.is_some())
}

/// How handing an answer to `whom` ended, for the desk that keeps the telling.
/// That nothing went there leaves the `doubt` whether its own session heard.
fn ended(sent: &Result<String, Error>, whom: &str, doubt: Option<&Doubt>) -> Result<(), Error> {
    let Err(e) = sent else { return Ok(()) };
    let is_unsure = desk::outcome(e) == desk::Outcome::Unsure;
    match (is_unsure, doubt) {
        (true, _) => Err(Error::new(
            &e.code,
            format!("sent to {whom}: {}", e.message),
        )),
        (false, Some(doubt)) => Err(Error::new("in_doubt", &doubt.why)),
        (false, None) => Err(e.clone()),
    }
}

/// Whether `ask` was answered by a Done from an app, whose check passed.
fn is_done(ask: &Ask) -> bool {
    let its = |answer: &model::Answer| answer.via.is_none() && answer.verdict == "acknowledge";
    ask.answer.as_ref().is_some_and(its)
}

impl DeskState {
    pub fn new(place: Place) -> Self {
        DeskState {
            asks: vec![],
            stored: vec![],
            reach: Reach::Loading,
            world: None,
            world_asked: false,
            untold: HashMap::new(),
            telling: false,
            tell_again: false,
            silence: None,
            reads: 0,
            keeping: false,
            status: None,
            // One named by its repository waits for its status first.
            shown: place.repo.is_empty(),
            place,
        }
    }

    /// How it stands, in a few words.
    pub fn state(&self) -> String {
        let waiting = self.asks.iter().filter(|ask| ask.is_open()).count();
        match &self.reach {
            Reach::Ok if waiting == 0 => "nothing waiting".into(),
            Reach::Ok => format!("{waiting} waiting"),
            Reach::Loading => "reaching…".into(),
            Reach::Away(e) if e.code == "not_running" => "not running".into(),
            Reach::Away(_) => "cannot be reached".into(),
            Reach::Failed(_) => "answers wrongly".into(),
        }
    }

    /// Its name as configured, else the project its asks name, else where
    /// it listens.
    pub fn name(&self) -> String {
        if !self.place.name.is_empty() {
            return self.place.name.clone();
        }
        self.asks
            .iter()
            .find(|a| !a.project.is_empty())
            .map(|a| a.project.clone())
            .unwrap_or_else(|| self.place.url.trim_start_matches("http://").to_string())
    }
}

/// An ask: its desk and its number.
pub type Key = (usize, String);

/// Where an answer goes instead whose session is gone, or its agent.
#[derive(Clone, Debug)]
pub enum Handing {
    /// The live session that works on the ask's project's asks.
    Owner(String),
    /// A fresh session in the ask's project's folder.
    /// A fresh session in the ask's project's folder, running the agent
    /// named (a launcher harness id).
    Start(desk::Project, String),
}

/// Which asks the list on the left shows: those waiting on him, or those
/// he answered, to look at again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum List {
    #[default]
    Waiting,
    Answered,
}

/// One thing the surface can show: a picture, clip or page and what it
/// belongs to, or the ask's document.
#[derive(Clone, Debug)]
pub struct Item {
    pub media: Media,
    /// The option it shows, if it is one's.
    pub option: Option<usize>,
    /// The option's letter, or empty for the ask's own.
    pub tag: String,
    /// The ask's document rather than a media file.
    pub doc: bool,
}

impl Item {
    pub fn kind(&self) -> Option<MediaKind> {
        (!self.doc).then(|| self.media.kind())
    }

    /// It can stand beside another picture; what is read (the document, a
    /// page, a text) has the surface to itself.
    pub fn compares(&self) -> bool {
        !matches!(self.kind(), None | Some(MediaKind::Page | MediaKind::Text))
    }

    /// He can write a note on it as a whole.
    pub fn takes_notes(&self) -> bool {
        matches!(
            self.kind(),
            Some(MediaKind::Image | MediaKind::Video | MediaKind::Page)
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// The item shown, and whether it is compared with the one beside it.
    pub item: usize,
    pub side: bool,
    /// How it is compared, when he chose; else as the ask says.
    pub compare: Option<Compare>,
    /// Swiping, where the line stands across the room; fading, how far
    /// the other picture shows over this one (0 to 1).
    pub split: f32,
    pub fade: f32,
    /// Fit to the room, or `scale` device pixels to an image pixel.
    pub fit: bool,
    pub scale: f32,
    pub pan: (f32, f32),
    /// With all pictures in one view, the one in front opened from it.
    pub opened: bool,
}

impl Default for View {
    fn default() -> Self {
        Self {
            item: 0,
            side: false,
            compare: None,
            split: 0.5,
            fade: 0.5,
            fit: true,
            scale: 1.,
            pan: (0., 0.),
            opened: false,
        }
    }
}

pub enum Pic {
    Loading,
    /// Decoded, its size in pixels, and whether it is the whole file or
    /// the desk's preview.
    Ready {
        image: Arc<RenderImage>,
        w: f32,
        h: f32,
        full: bool,
    },
    /// Not a picture: a file of words, to read.
    Written(Rc<crate::written::Written>),
    Failed(String),
}

/// A mark being drawn: with what, on which media, through which points.
#[derive(Clone, Debug)]
pub struct Drawing {
    pub tool: Tool,
    pub media: String,
    pub points: Vec<[f64; 2]>,
    /// The clip's time and frame it is drawn on.
    pub at: Option<(f64, u64)>,
}

/// A column edge he drags: the list's or the answer's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grip {
    List,
    Talk,
}

/// Where the keyboard goes once the window is drawn next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Aim {
    Words,
    MarkNote,
    /// The pen on the paper, writing a rewrite or a note.
    Pen,
    Surface,
    /// Find, over the Answered list.
    Find,
}

/// What owns the Desk's popups and layers on its frame.
const SETTINGS: &str = "desk-settings";
const MENU: &str = "desk-menu";
const THEME: &str = "desk-theme";
/// What moved, on the frame's stack.
const MOVED: &str = "desk-moved";

pub struct DeskApp {
    pub focus: FocusHandle,
    /// The theme chosen, as the app wears it outside any world: the ground
    /// each world is laid over.
    pub base: ahjo_app_kit::theme::Theme,
    /// The desk whose world the whole window wears now, the ask in front
    /// being one of its; none wears `base`.
    worn: Option<usize>,
    /// The window's popups, menus and layers, its status line and toasts.
    pub frame: Entity<AppFrame>,
    /// Tracks the compact file count across redraws.
    pub(crate) files_opener: ahjo_app_kit::popup::Opener,
    /// Its updates from the node it was installed from, if it was.
    pub updates: gpui::Entity<ahjo_app_kit::update::Updates>,
    /// The versions this build reaches, newest first: Settings' Version row
    /// and What moved.
    pub versions: Vec<ahjo_app_kit::versions::Version>,
    pub desks: Vec<DeskState>,
    pub current: Option<Key>,
    /// Where the conversation is scrolled, read to fade the edge that has
    /// more beyond it: its children are the rounds, the earliest first.
    pub turns: gpui::ScrollHandle,
    /// The ask and round the conversation was last brought to: another
    /// one in front starts at its own top, the earlier rounds above it.
    landed: Option<(Key, u32)>,
    /// He wrote since his words were last drawn: the conversation follows
    /// their caret.
    wrote: bool,
    /// The ask and question his words were on and their caret's byte when
    /// they were last drawn: a caret moved there since is followed too.
    caret_at: Option<(Option<Key>, Option<usize>, usize)>,
    /// The conversation's words as drawn, for selecting and copying them
    /// and finding the link under the pointer.
    pub prose: Rc<RefCell<ahjo_app_kit::widgets::select::Selectable>>,
    /// Where the list is scrolled, read the same way.
    pub rail: gpui::ScrollHandle,
    /// The strip under one picture, kept on the one in front; and all the
    /// pictures in one view, its rows of `grid_cols`.
    pub film_scroll: gpui::ScrollHandle,
    pub grid_scroll: gpui::ScrollHandle,
    pub grid_cols: Rc<Cell<usize>>,
    pub grid_at: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// An attached text's words, selected apart from the conversation's,
    /// and where it is scrolled.
    pub written: Rc<RefCell<ahjo_app_kit::widgets::select::Selectable>>,
    pub written_scroll: gpui::ScrollHandle,
    /// Which text those two are of.
    written_key: String,
    /// Where the document is scrolled.
    pub doc_scroll: gpui::ScrollHandle,
    pub drafts: HashMap<DraftKey, Draft>,
    /// Where the drafts are kept between launches (none when the file
    /// there did not read: it is left as it is), whether they changed
    /// since, and whether a write is on its way.
    drafts_at: Option<std::path::PathBuf>,
    /// The folder of the desks as last read; none when nothing is kept.
    read_at: Option<std::path::PathBuf>,
    pub(crate) drafts_changed: bool,
    drafts_keeping: bool,
    pub view: View,
    pub pictures: HashMap<String, Pic>,
    picture_order: VecDeque<String>,
    pub player: Option<(String, Player)>,
    pub clip_failed: HashMap<String, String>,
    clip_loading: Option<String>,
    /// His words: always there, the keyboard's home.
    pub words: Entity<TextField>,
    _words: Vec<Subscription>,
    /// Enter changed what it does outside the Desk: his words' field is
    /// made anew as the window draws next.
    words_stale: bool,
    /// How he set the Desk up (`desk.json`), read again as it changes.
    pub config: SettingsFile<desk::Config>,
    /// The surface alone in the window, to look and mark at its largest.
    pub full: bool,
    /// How the list slides as it is put away and brought back.
    pub list_slide: ahjo_app_kit::panel::Slide,
    /// What has the keyboard while it is in the list.
    pub list_focus: FocusHandle,
    /// Find, over the Answered list: what he typed narrows it (AH124).
    pub find: Entity<TextField>,
    pub find_words: String,
    /// Settings' field for the node that reaches sessions.
    pub node_field: Entity<TextField>,
    /// The agent a fresh session for an answer runs, as Settings show it.
    pub agent_field: Entity<TextField>,
    /// What the node said when last checked from Settings.
    pub node_check: Option<Result<String, Error>>,
    /// Uploads belong to the round they started on, even after navigation.
    uploading: HashMap<DraftKey, usize>,
    /// Hands jobs he pressed Done on, until their check comes out, each with
    /// whether its desk has the Done: a check read before that is an old one.
    pub checking: HashMap<Key, bool>,
    /// The window is behind another app's.
    pub(crate) behind: bool,
    /// The asks whose answer is on its way to another session, once
    /// pressed: a second press starts nothing more.
    pub handing: std::collections::HashSet<Key>,
    /// The answers handed on, by desk, ask and round: a press after that
    /// sends nothing again.
    pub handed: std::collections::HashSet<(String, String, u32)>,
    /// The answers this app is telling a session of now, or waits to.
    telling_now: std::collections::HashSet<DraftKey>,
    /// The answers sent from this app since it started.
    pub(crate) answered_here: std::collections::HashSet<DraftKey>,
    /// The last key pressed, and when it last said so, until it is let go.
    down: Option<(gpui::Keystroke, std::time::Instant)>,
    /// The key that is now heard was heard before and not let go since: one
    /// press answers one ask.
    pub(crate) is_held: bool,
    /// The offer made last for an answer its desk still has to tell, until he
    /// takes or closes it.
    offer: Option<(DraftKey, Status)>,
    /// Whether another offer waits for what he has to see now.
    offers_wait: bool,
    /// The answer he just asked to have told: no other is offered before it.
    wanted: Option<DraftKey>,
    /// What he has not read yet of the answers that did not reach their
    /// sessions, the first said first ([`DeskApp::say`]).
    unread: VecDeque<Status>,
    /// When it was said of a note that it waits for a node that does not answer.
    silences: Vec<SystemTime>,
    /// What Close work would end, by notice and round, as the node last
    /// said; those it is being asked about, and the notices whose sessions
    /// are ending.
    pub(crate) ends: HashMap<(Key, u32), crate::closing::Ends>,
    pub(crate) ends_reading: std::collections::HashSet<(Key, u32)>,
    pub(crate) ending: std::collections::HashSet<Key>,
    /// The selected mark's words.
    pub mark_note: Entity<TextField>,
    pub selected: Option<String>,
    pub tool: Tool,
    pub drawing: Option<Drawing>,
    /// A page takes clicks as marks rather than following them.
    pub page_comment: bool,
    aim: Option<Aim>,
    /// The whole app's size in percent, by the one zoom rule: Ctrl+wheel
    /// anywhere but a picture, and the zoom keys.
    pub app_size: u16,
    app_wheel: Rc<Cell<ahjo_app_kit::zoom::Wheel>>,
    /// His answers on their way to the desk.
    pub outgoing: crate::sending::Outgoing,
    /// The answers he stored, as their group in the list has them.
    pub(crate) group: crate::stored::Group,
    /// When the status line said why an answer could not be sent as it
    /// stood: the answer that goes takes it back.
    pub(crate) unready: Option<SystemTime>,
    /// What moves now, and where the last frame drawn has what may move.
    pub(crate) gesture: Option<crate::moving::Gesture>,
    pub places: crate::moving::Seen,
    /// A picture the last frame drawn may hold is gone.
    pub(crate) pictures_dropped: bool,
    /// What the empty field asks for.
    pub(crate) words_hint: String,
    pub(crate) unsent: crate::carried::Unsent,
    live: Arc<AtomicU64>,
    /// Where each surface panel was laid out, where its picture was drawn
    /// in it, and the clip's track.
    pub rooms: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    /// Where the pictures' surface was drawn last frame, in the window:
    /// what a mark's card is placed inside.
    pub stage_at: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub drawn_at: Rc<RefCell<Vec<Option<Bounds<Pixels>>>>>,
    /// The pictures on the surface, the one in front first.
    pub(crate) staged: Vec<crate::stage::Staged>,
    /// The shape (width over height) of the picture in front, as last
    /// shown: how the pictures compared at once are laid out.
    pub last_shape: Rc<Cell<f32>>,
    pub track: Rc<RefCell<Option<Bounds<Pixels>>>>,
    pub held: Option<(Point<Pixels>, (f32, f32))>,
    /// The reply pin held down: the round before shows through around it.
    pub lens: Option<String>,
    /// When the world's air woke and was last stirred.
    pub air: Rc<crate::air::Clock>,
    /// The stage at rest, moving.
    pub(crate) rest: crate::rest::Rest,
    play_gen: u64,
    /// He has chosen an ask; until then the queue's first is in front.
    chosen: bool,
    /// The one desk whose asks the list shows, chosen on the rail; none
    /// shows every desk's.
    pub only: Option<usize>,
    /// The projects paused or retired in the register, by folder, as the
    /// node said; none until it has answered, empty when it could not.
    statuses: Option<Vec<(String, String)>>,
    /// What each desk server is connected to, by its address.
    pub connections: ahjo_app_kit::connections::Connections,
    /// Ahjo Swarm's node has answered.
    pub(crate) swarm_found: bool,
    /// The list on the left.
    pub list: List,
    /// The document as a paper to grade, read once per ask and round.
    pub paper: Option<(String, Rc<crate::paper::Paper>)>,
    /// What he has in hand on the paper.
    pub grading: crate::paper::Grading,
    /// How wide the paper was last drawn.
    pub paper_width: Rc<Cell<f32>>,
    /// How tall his marks and words in the answer were last drawn, where
    /// a drag of its top edge starts.
    pub answer_seen: Rc<Cell<f32>>,
    /// How tall each question's field was last drawn.
    pub(crate) fields_seen: Rc<RefCell<HashMap<usize, f32>>>,
    /// How tall he dragged the fields under a round's questions, for this
    /// sitting; the others are as tall as his words.
    pub(crate) fields_dragged: HashMap<(DraftKey, usize), f32>,
    /// The pen's words on the paper: a rewrite or a note.
    pub pen: Entity<TextField>,
    /// The page view and what the page says to the app.
    pub page: WebSurface,
    pub page_said: async_channel::Sender<String>,
    /// A native drop is independent of page IPC: a script cannot supply a path.
    pub(crate) page_files: async_channel::Sender<Vec<std::path::PathBuf>>,
}

impl DeskApp {
    pub fn new(
        loaded: desk::Loaded,
        notice: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let desk::Loaded { config, places, .. } = loaded;
        let frame = cx.new(|_| AppFrame::default());
        let focus = cx.focus_handle();
        frame::keep_keyboard(focus.clone(), window, cx).detach();
        cx.observe(&frame, |app, _, cx| {
            app.tell_unsent(cx);
            app.tell_connections(cx);
            if app.frame.read(cx).status_shown().is_none() {
                app.say_unread(cx);
                app.offer_unread(cx);
            }
            cx.notify();
        })
        .detach();
        cx.subscribe_in(&frame, window, |app, frame, e, window, cx| {
            let FrameEvent::Layers { closed } = e;
            // What closed runs its dismiss, which may reach the app: done
            // once the app is no longer being updated.
            let (frame, closed, focus) = (frame.clone(), closed.clone(), app.focus.clone());
            window.defer(cx, move |window, cx| {
                frame::settle(&frame, &closed, &focus, |_| focus.clone(), window, cx);
            });
        })
        .detach();
        // Before a field takes its keys as actions, which do not say that a
        // key is held; nor does X11.
        let me = cx.weak_entity();
        cx.intercept_keystrokes(move |e, _, cx| {
            let _ = me.update(cx, |app, cx| app.press(&e.keystroke, cx));
        })
        .detach();
        let (words, _words) = Self::words_field(config.enter_sends, window, cx);
        let node_field = cx.new(|cx| {
            let mut f = TextField::new(cx, &config.node());
            f.set(&config.node, false, cx);
            f
        });
        cx.subscribe_in(&node_field, window, |app, f, e, _, cx| {
            if let FieldEvent::Changed | FieldEvent::Submit = e {
                let text = f.read(cx).text.trim().to_string();
                if app.config.node != text {
                    app.config.node = text;
                    app.node_check = None;
                    app.keep_config(cx);
                }
                if *e == FieldEvent::Submit {
                    app.check_node(cx);
                }
            }
        })
        .detach();
        let find = cx.new(|cx| TextField::new(cx, "Find what you decided"));
        cx.subscribe_in(&find, window, |app, f, e, _, cx| {
            if let FieldEvent::Changed = e {
                app.find_words = f.read(cx).text.clone();
                cx.notify();
            }
        })
        .detach();
        let agent_field = cx.new(|cx| {
            let mut f = TextField::new(cx, "the launcher's first");
            f.set(&config.agent, false, cx);
            f
        });
        cx.subscribe_in(&agent_field, window, |app, f, e, _, cx| {
            if let FieldEvent::Changed | FieldEvent::Submit = e {
                let text = f.read(cx).text.trim().to_string();
                if app.config.agent != text {
                    app.config.agent = text;
                    app.keep_config(cx);
                }
            }
        })
        .detach();
        let read = ahjo_app_kit::theme::theme(cx).ty.read;
        let mark_note = cx.new(|cx| {
            TextField::new(cx, "")
                .bare()
                .multiline()
                .min_lines(1)
                .reading()
                .text_size(read)
        });
        cx.subscribe_in(&mark_note, window, Self::on_mark_note)
            .detach();
        let pen = cx.new(|cx| {
            TextField::new(cx, "")
                .bare()
                .multiline()
                .min_lines(1)
                .face(
                    tokens::paper::HAND,
                    ahjo_app_kit::theme::rgb(tokens::paper::GRADE),
                )
                .text_size(tokens::paper::HAND_TEXT)
        });
        cx.subscribe_in(&pen, window, Self::on_pen).detach();
        cx.observe_window_activation(window, |this, window, cx| {
            this.behind = !window.is_window_active();
            this.follow(cx);
            if window.is_window_active() {
                this.refresh_all(cx);
                this.read_connections(cx);
                this.updates.update(cx, |u, cx| u.check(cx));
            }
        })
        .detach();
        let versions =
            ahjo_app_kit::versions::parse(include_str!(concat!(env!("OUT_DIR"), "/versions.txt")));
        let updates =
            cx.new(|_| ahjo_app_kit::update::Updates::new(env!("AHJO_VERSION"), &versions));
        // Update restarted the Desk into a newer version: what moved, once.
        if let Some(moved) = updates.update(cx, |u, _| u.moved()) {
            let notice = ahjo_app_kit::widgets::what_moved::notice(&frame, MOVED, moved);
            frame.update(cx, |f, cx| f.report(notice, cx));
        }
        let me = cx.weak_entity();
        updates.update(cx, |u, cx| {
            // What he answered is done before the restart, as at closing.
            u.set_guard(std::rc::Rc::new(move |window, cx| {
                me.update(cx, |app, cx| app.leaves(Leave::Restart, window, cx))
                    .unwrap_or(true)
            }));
            u.check(cx);
        });
        cx.observe(&updates, |_, _, cx| cx.notify()).detach();
        let (page_files, drops) = async_channel::unbounded::<Vec<std::path::PathBuf>>();
        cx.spawn(async move |this, cx| {
            while let Ok(paths) = drops.recv().await {
                if this
                    .update(cx, |app, cx| app.drop_files(&paths, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let (page_said, heard) = async_channel::unbounded::<String>();
        cx.spawn(async move |this, cx| {
            while let Ok(message) = heard.recv().await {
                if this
                    .update(cx, |app, cx| app.on_page(&message, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        // What he had written and marked when the window last closed.
        let read_at = config.path().map(desk::read_path);
        let mut desks = Vec::new();
        for place in places {
            let folder = read_at.as_deref();
            let kept = folder.map_or_else(Vec::new, |folder| desk::kept(folder, &place));
            if kept.is_empty() {
                desks.push(DeskState::new(place));
            }
            for (place, asks, stored) in kept {
                desks.push(DeskState {
                    asks,
                    stored,
                    ..DeskState::new(place)
                });
            }
        }
        let (drafts, drafts_at, notice) = match config.path().map(desk::drafts_path) {
            Some(path) => match desk::read_drafts(&path) {
                Ok(drafts) => (drafts, Some(path), notice),
                Err(e) => (
                    HashMap::new(),
                    None,
                    Some(format!(
                        "Your unsent answers did not read, and are left as they were: {}",
                        e.message
                    )),
                ),
            },
            None => (HashMap::new(), None, notice),
        };
        if let Some(notice) = notice {
            frame.update(cx, |f, cx| f.report(Status::failure(notice), cx));
        }
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            this.update(cx, |app, cx| app.leaves(Leave::Close, window, cx))
                .unwrap_or(true)
        });
        let mut app = Self {
            base: ahjo_app_kit::theme::theme(cx).clone(),
            worn: None,
            focus,
            files_opener: Default::default(),
            frame,
            updates,
            versions,
            desks,
            read_at,
            current: None,
            turns: gpui::ScrollHandle::new(),
            landed: None,
            wrote: false,
            caret_at: None,
            prose: Rc::new(RefCell::new(
                ahjo_app_kit::widgets::select::Selectable::on_text_only(),
            )),
            rail: gpui::ScrollHandle::new(),
            film_scroll: gpui::ScrollHandle::new(),
            grid_scroll: gpui::ScrollHandle::new(),
            grid_cols: Rc::new(Cell::new(1)),
            grid_at: Rc::new(Cell::new(None)),
            written: Default::default(),
            written_scroll: gpui::ScrollHandle::new(),
            written_key: String::new(),
            doc_scroll: gpui::ScrollHandle::new(),
            drafts,
            drafts_at,
            drafts_changed: false,
            drafts_keeping: false,
            view: View::default(),
            pictures: HashMap::new(),
            picture_order: VecDeque::new(),
            player: None,
            clip_failed: HashMap::new(),
            clip_loading: None,
            words,
            _words,
            words_stale: false,
            config,
            full: false,
            list_slide: Default::default(),
            list_focus: cx.focus_handle(),
            find,
            find_words: String::new(),
            node_field,
            agent_field,
            node_check: None,
            uploading: HashMap::new(),
            behind: false,
            checking: Default::default(),
            handing: Default::default(),
            handed: Default::default(),
            telling_now: Default::default(),
            answered_here: Default::default(),
            down: None,
            is_held: false,
            offer: None,
            offers_wait: false,
            wanted: None,
            unread: Default::default(),
            silences: vec![],
            ends: Default::default(),
            ends_reading: Default::default(),
            ending: Default::default(),
            mark_note,
            selected: None,
            tool: Tool::Look,
            drawing: None,
            page_comment: false,
            aim: Some(Aim::Words),
            app_size: (window.ui_scale() * 100.).round() as u16,
            app_wheel: Rc::default(),
            outgoing: Default::default(),
            group: Default::default(),
            unready: None,
            gesture: None,
            places: Default::default(),
            pictures_dropped: false,
            words_hint: String::new(),
            unsent: Default::default(),
            live: Arc::new(AtomicU64::new(0)),
            rooms: Rc::new(RefCell::new(vec![])),
            stage_at: Rc::new(Cell::new(None)),
            drawn_at: Rc::new(RefCell::new(vec![])),
            staged: vec![],
            last_shape: Rc::new(Cell::new(16. / 9.)),
            track: Rc::new(RefCell::new(None)),
            held: None,
            lens: None,
            air: Rc::default(),
            rest: Default::default(),
            play_gen: 0,
            chosen: false,
            only: None,
            statuses: None,
            connections: Default::default(),
            swarm_found: false,
            list: List::Waiting,
            paper: None,
            grading: Default::default(),
            paper_width: Rc::default(),
            answer_seen: Rc::default(),
            fields_seen: Rc::default(),
            fields_dragged: HashMap::new(),
            pen,
            page: WebSurface::default(),
            page_said,
            page_files,
        };
        // As last read, at once: whether its home is there shows in a moment.
        if let Some(first) = app.listed().first().cloned() {
            app.show(Some(first), cx);
        }
        app.read_statuses(cx);
        app.discover(cx);
        app.refresh_all(cx);
        app.follow(cx);
        settings_file::watch(&mut app, cx);
        app
    }

    // ---- The queue ----

    /// Whether the node has said which projects are paused or retired.
    pub fn statuses_known(&self) -> bool {
        self.statuses.is_some()
    }

    /// The desks shown, each with its place in [`Self::desks`].
    pub fn on(&self) -> impl Iterator<Item = (usize, &DeskState)> {
        self.desks.iter().enumerate().filter(|(_, d)| d.shown)
    }

    pub fn reached(&self) -> Reached {
        reached(self.on().map(|(_, d)| &d.reach))
    }

    /// Every open ask on the desks the list shows, in the order he chose:
    /// by default the newest first.
    pub fn queue(&self) -> Vec<Key> {
        let mut open: Vec<(&Ask, usize)> = self
            .on()
            .filter(|(d, _)| self.only.is_none_or(|o| o == *d))
            .flat_map(|(d, s)| s.asks.iter().filter(|a| a.is_open()).map(move |a| (a, d)))
            .filter(|(a, d)| !self.is_put_away(*d, a))
            .collect();
        match self.config.order {
            desk::Order::Quickest => open.sort_by(|(a, _), (b, _)| {
                model::effort(a)
                    .cmp(&model::effort(b))
                    .then_with(|| a.created_at.cmp(&b.created_at))
            }),
            desk::Order::Oldest => open.sort_by(|(a, _), (b, _)| a.created_at.cmp(&b.created_at)),
            desk::Order::Newest => open.sort_by(|(a, _), (b, _)| b.created_at.cmp(&a.created_at)),
            desk::Order::ByProject => open.sort_by(|(a, da), (b, db)| {
                da.cmp(db).then_with(|| b.created_at.cmp(&a.created_at))
            }),
        }
        open.into_iter().map(|(a, d)| (d, a.id.clone())).collect()
    }

    /// Every answered ask, the last answered first: what he said stays
    /// where he can find it again.
    pub fn answered(&self) -> Vec<Key> {
        let words = self.find_words.trim();
        let mut done: Vec<(&Ask, usize)> = self
            .on()
            .filter(|(d, _)| self.only.is_none_or(|o| o == *d))
            .flat_map(|(d, s)| s.asks.iter().filter(|a| !a.is_open()).map(move |a| (a, d)))
            .filter(|(a, d)| {
                let mut fields = a.found_in();
                fields.push(self.desks[*d].name());
                words.is_empty() || ahjo_app_kit::text::fuzzy::matches(words, &fields).is_some()
            })
            .collect();
        done.sort_by(|(a, _), (b, _)| b.left_at().cmp(a.left_at()));
        done.into_iter().map(|(a, d)| (d, a.id.clone())).collect()
    }

    /// The asks the list on the left scrolls now.
    pub fn rows(&self) -> Vec<Key> {
        match self.list {
            List::Waiting => self.queue(),
            List::Answered => self.answered(),
        }
    }

    /// The asks the list on the left shows now: those, and under what waits
    /// the ones whose answers he stored.
    pub fn listed(&self) -> Vec<Key> {
        let mut listed = self.rows();
        if self.list == List::Waiting {
            listed.extend(self.stored_asks());
        }
        listed
    }

    /// The ask that opens by itself. One whose answer is stored waits for him
    /// to open it.
    pub(crate) fn first_listed(&self) -> Option<Key> {
        self.rows().into_iter().next()
    }

    /// Shows one desk's asks alone, or, chosen again or with none, every
    /// desk's. The ask in front stays when it is still listed.
    pub fn set_only(&mut self, only: Option<usize>, cx: &mut Context<Self>) {
        self.only = if self.only == only { None } else { only };
        let listed = self.listed();
        if self.current.as_ref().is_none_or(|k| !listed.contains(k)) {
            self.chosen = false;
            self.show(self.first_listed(), cx);
        }
        cx.notify();
    }

    /// The desk whose world every desk shown wears, when they all wear
    /// one and the same (by its name): the world an empty window wears.
    /// Desks of several worlds, or one without, share none.
    pub fn one_world(&self) -> Option<usize> {
        let mut on = self.on();
        let (first, desk) = on.next()?;
        let name = &desk.world.as_ref()?.name;
        on.all(|(_, d)| d.world.as_ref().is_some_and(|w| &w.name == name))
            .then_some(first)
    }

    /// The world desk `d`'s asks wear, if it declares one.
    pub fn world(&self, d: usize) -> Option<&World> {
        self.desks.get(d)?.world.as_ref()
    }

    /// The theme desk `d`'s rows and head are drawn in, in a window that
    /// wears `worn`: its world's. A desk without one keeps the faces of the
    /// theme chosen, in the colours of the ground it stands on, which may be
    /// another desk's world.
    pub fn theme_of(
        &self,
        d: usize,
        worn: &ahjo_app_kit::theme::Theme,
    ) -> ahjo_app_kit::theme::Theme {
        match self.world(d) {
            Some(world) => world.theme(&self.base),
            None => ahjo_app_kit::theme::Theme {
                ty: self.base.ty.clone(),
                ..worn.clone()
            },
        }
    }

    /// Open asks on desk `d`. A notice asks nothing and is not counted.
    pub fn waiting_on(&self, d: usize) -> usize {
        let asks = self.desks[d].asks.iter();
        asks.filter(|a| a.is_waiting() && !self.is_put_away(d, a))
            .count()
    }

    /// His answer to `ask` on desk `d` has left the column, or is stored: it
    /// is no longer among those that wait.
    fn is_put_away(&self, d: usize, ask: &Ask) -> bool {
        if self.desks[d].stored.iter().any(|it| it.id == ask.id) {
            return true;
        }
        let desk = self.desks[d].place.url.clone();
        self.outgoing.has(&(desk, ask.id.clone(), ask.round()))
    }

    /// The asks the list counts as waiting on him.
    pub fn waiting(&self) -> usize {
        self.queue()
            .iter()
            .filter(|k| self.ask(k).is_some_and(Ask::is_waiting))
            .count()
    }

    /// Shows the asks waiting, or those answered, with the first in front.
    pub fn set_list(&mut self, list: List, cx: &mut Context<Self>) {
        if self.list == list {
            return;
        }
        self.list = list;
        self.chosen = false;
        self.show(self.first_listed(), cx);
        self.aim(Aim::Words, cx);
    }

    /// The ask in front was answered: it is shown as it was sent, and
    /// nothing on it changes.
    pub fn read_only(&self) -> bool {
        self.current_ask().is_some_and(|a| !a.is_open())
    }

    pub fn ask(&self, key: &Key) -> Option<&Ask> {
        self.desks.get(key.0)?.asks.iter().find(|a| a.id == key.1)
    }

    pub fn current_ask(&self) -> Option<&Ask> {
        self.current.as_ref().and_then(|k| self.ask(k))
    }

    pub(crate) fn draft_key(&self) -> Option<DraftKey> {
        let k = self.current.as_ref()?;
        let desk = self.desks.get(k.0)?.place.url.clone();
        Some((desk, k.1.clone(), self.ask(k)?.round()))
    }

    /// The answer drafted as `key` is being sent, or waits out its undo.
    pub(crate) fn is_on_its_way(&self, key: &DraftKey) -> bool {
        self.outgoing.has(key)
    }

    pub fn draft(&self) -> Draft {
        self.draft_key()
            // One left on an ask since closed is no part of what was sent.
            .filter(|_| !self.read_only())
            .and_then(|k| {
                let stored = || self.stored_draft(self.current.as_ref()?);
                self.drafts.get(&k).cloned().or_else(stored)
            })
            .unwrap_or_default()
    }

    pub fn draft_mut(&mut self) -> Option<&mut Draft> {
        if self.read_only() {
            return None;
        }
        let k = self.draft_key()?;
        // What he changes begins as it stands: as he stored it, if he did.
        let now = self.draft();
        self.drafts_changed = true;
        Some(self.drafts.entry(k).or_insert(now))
    }

    /// Keeps the drafts on disk a moment after they change, so a window
    /// closed or a machine gone down loses at most that moment.
    pub fn keep_drafts(&mut self, cx: &mut Context<Self>) {
        if !self.drafts_changed || self.drafts_keeping || self.drafts_at.is_none() {
            return;
        }
        self.drafts_keeping = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(tokens::KEEP_DRAFTS_MS))
                .await;
            let _ = this.update(cx, |app, cx| {
                if let Err(e) = app.keep_drafts_now() {
                    app.fail(e.message, cx);
                }
                app.drafts_keeping = false;
                cx.notify();
            });
        })
        .detach();
    }

    /// Writes the drafts as they are now.
    fn keep_drafts_now(&mut self) -> Result<(), Error> {
        let Some(path) = &self.drafts_at else {
            return Ok(());
        };
        if !self.drafts_changed {
            return Ok(());
        }
        self.drafts_changed = false;
        desk::write_drafts(path, &answer::keep(&self.drafts)).map_err(|e| {
            Error::new(
                "drafts_unwritable",
                format!("Your unsent answers could not be kept: {}", e.message),
            )
        })
    }

    /// The drafts kept as the window closes or the app restarts: what
    /// fails then has no window left to say it in, so it goes to the log.
    pub(crate) fn keep_drafts_last(&mut self) {
        if let Err(e) = self.keep_drafts_now() {
            log::error!("{e}");
        }
    }

    /// Opens the ask he chose, with the keyboard in his words.
    pub fn open(&mut self, key: Option<Key>, cx: &mut Context<Self>) {
        self.chosen = true;
        self.show(key, cx);
        self.aim(Aim::Words, cx);
    }

    /// Where the keyboard goes when the window is next drawn.
    pub fn aim(&mut self, aim: Aim, cx: &mut Context<Self>) {
        self.aim = Some(aim);
        cx.notify();
    }

    /// Moves the keyboard where it was aimed; the window calls it as it
    /// draws.
    pub fn take_aim(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.words_stale {
            self.remake_words(window, cx);
        }
        // Find put away with the list keeps no keys: they would go nowhere.
        if self.config.fold_list && self.find.read(cx).is_focused(window) {
            window.focus(&self.focus, cx);
        }
        match self.aim.take() {
            // Alone in the window, the surface has no words beside it.
            Some(Aim::Words) if self.full => window.focus(&self.focus, cx),
            Some(Aim::Words) => field::focus(&self.words, window, cx),
            Some(Aim::MarkNote) => field::focus(&self.mark_note, window, cx),
            Some(Aim::Pen) => field::focus(&self.pen, window, cx),
            Some(Aim::Surface) => window.focus(&self.focus, cx),
            Some(Aim::Find) => field::focus(&self.find, window, cx),
            None => {}
        }
    }

    /// Points his words at what they answer: a grill's question, or the
    /// ask (a grill's whole round).
    pub(crate) fn point_words(&mut self, cx: &mut Context<Self>) {
        let draft = self.draft();
        let ask = self.current_ask().cloned();
        let (text, hint) = match (ask, draft.at) {
            (Some(a), Some(i)) if a.form() == Form::Grill && i < a.questions.len() => {
                let q = &a.questions[i];
                (draft.said(q).words, String::new())
            }
            (Some(a), _) if a.form() == Form::Grill => (draft.words, round_hint(&a).into()),
            (Some(a), _) if a.form() == Form::Hands => (
                draft.words,
                "What stops the job, or a note on how it went".into(),
            ),
            (Some(a), _) if a.is_notice() => (
                draft.words,
                "A word to keep, or what is not done yet".into(),
            ),
            // A document: his words go with his marks, or alone.
            (Some(a), _) if a.is_paper() => (
                draft.words,
                "Words for the agent, with your marks or alone".into(),
            ),
            _ => (draft.words, "Your words for the agent".into()),
        };
        self.words.update(cx, |f, cx| {
            f.set_placeholder(&hint);
            f.set(&text, false, cx);
        });
        self.words_hint = hint;
    }

    /// Puts an ask in front: its draft, its first picture, and the next
    /// ask's pictures fetched behind it so moving on is instant.
    fn show(&mut self, key: Option<Key>, cx: &mut Context<Self>) {
        if self.current != key {
            self.doc_scroll
                .set_offset(gpui::point(gpui::px(0.), gpui::px(0.)));
            self.grading = Default::default();
        }
        self.gesture = None;
        self.current = key;
        self.view = View::default();
        self.held = None;
        self.drawing = None;
        self.selected = None;
        self.page_comment = false;
        self.point_words(cx);
        let queue = self.listed();
        // The ask in front stands in sight in the list, however it came
        // to the front (J, K, Ctrl+PgDn, the next after Send).
        if let Some(i) = self
            .current
            .as_ref()
            .and_then(|k| queue.iter().position(|q| q == k))
        {
            let rows = self.rows().len();
            match i.checked_sub(rows) {
                Some(stored) => self.group.scroll.scroll_to_item(stored),
                None => self.rail.scroll_to_item(i),
            }
        }
        let next = self
            .current
            .as_ref()
            .and_then(|k| queue.iter().position(|q| q == k))
            .and_then(|i| queue.get(i + 1).cloned());
        let keys: Vec<Key> = self.current.iter().cloned().chain(next).collect();
        for k in keys {
            if let Some(ask) = self.ask(&k).cloned() {
                for m in ask.all_media() {
                    if m.kind() == MediaKind::Image {
                        self.picture(k.0, &ask, m, cx);
                    }
                }
            }
        }
        self.sync_player(cx);
        self.read_ends(cx);
        cx.notify();
    }

    /// Opens the ask `step` from the one in front, the keyboard in his
    /// reply to it, as any ask opened.
    pub fn step_ask(&mut self, step: cursor::Step, cx: &mut Context<Self>) {
        let queue = self.listed();
        if let Some(to) = cursor::step(&queue, self.current.as_ref(), step) {
            self.open(Some(to), cx);
        }
    }

    // ---- What the surface shows ----

    /// What is in front of the user: the ask's document, its own
    /// media, then each option's; in a grill, the chosen question's and its
    /// options' after the ask's own.
    pub fn items(&self) -> Vec<Item> {
        let Some(ask) = self.current_ask() else {
            return vec![];
        };
        let question = (ask.form() == Form::Grill)
            .then(|| {
                let at = self.draft().at.unwrap_or(0);
                ask.questions
                    .get(at.min(ask.questions.len().saturating_sub(1)))
            })
            .flatten();
        let options = question.map_or(&ask.options, |q| &q.options);
        let own = question.into_iter().flat_map(|q| &q.media);
        let mut items = vec![];
        if let Some(doc) = &ask.doc {
            items.push(Item {
                media: Media {
                    id: "doc".into(),
                    path: doc.name.clone(),
                    caption: String::new(),
                },
                option: None,
                tag: String::new(),
                doc: true,
            });
        }
        items.extend(ask.media.iter().chain(own).map(|m| Item {
            media: m.clone(),
            option: None,
            tag: String::new(),
            doc: false,
        }));
        for (i, o) in options.iter().enumerate() {
            for m in &o.media {
                items.push(Item {
                    media: m.clone(),
                    option: Some(i),
                    tag: model::letter(options, i),
                    doc: false,
                });
            }
        }
        items
    }

    pub fn shown_item(&self) -> Option<Item> {
        let items = self.items();
        items
            .get(self.view.item.min(items.len().saturating_sub(1)))
            .cloned()
    }

    /// The item beside the shown one, of those that `may` be: the next that
    /// shows another option, else the next.
    pub fn partner(&self, items: &[Item], may: impl Fn(&Item) -> bool) -> Option<usize> {
        if items.len() < 2 {
            return None;
        }
        let at = self.view.item.min(items.len() - 1);
        let n = items.len();
        let next = || (1..n).map(|k| (at + k) % n).filter(|&j| may(&items[j]));
        next()
            .find(|&j| items[j].option != items[at].option)
            .or(next().next())
    }

    /// The document's blocks, parsed once per ask and round.
    /// The ask's document as a paper, with the round he marked before.
    pub fn paper(&mut self) -> Option<Rc<crate::paper::Paper>> {
        let ask = self.current_ask()?;
        let doc = ask.doc.as_ref()?;
        let key = format!("{}/{}", ask.id, ask.round());
        if self.paper.as_ref().map(|(k, _)| k) != Some(&key) {
            let before = ask
                .history
                .iter()
                .rev()
                .find(|r| r.doc.is_some() && r.marks.iter().any(|m| m.on_text()))
                .and_then(|r| Some((r.round(), r.doc.as_ref()?.text.as_str(), r.marks.as_slice())));
            let paper = Rc::new(crate::paper::Paper::new(&doc.text, before));
            self.paper = Some((key, paper));
        }
        self.paper.as_ref().map(|(_, p)| p.clone())
    }

    // ---- Marks ----

    /// His marks on this round as they stand.
    pub fn marks(&self) -> Vec<Mark> {
        match self.current_ask() {
            Some(a) => self.draft().marks(a).to_vec(),
            None => vec![],
        }
    }

    pub fn edit_marks(&mut self, f: impl FnOnce(&mut Vec<Mark>)) {
        let Some(ask) = self.current_ask().cloned() else {
            return;
        };
        if let Some(d) = self.draft_mut() {
            let marks = d.marks.get_or_insert_with(|| ask.marks.clone());
            f(marks);
        }
    }

    /// A new mark: selected, with the keyboard in its words.
    pub fn add_mark(&mut self, mut mark: Mark, cx: &mut Context<Self>) {
        let id = marks::next_id(&self.marks());
        mark.id = id.clone();
        self.edit_marks(|m| m.push(mark));
        self.select_mark(Some(id), false, cx);
        self.aim(Aim::MarkNote, cx);
    }

    /// Selects a mark (none: none), and with `jump` shows where it is: its
    /// picture or page, its clip at its frame.
    pub fn select_mark(&mut self, id: Option<String>, jump: bool, cx: &mut Context<Self>) {
        self.selected = id.clone();
        let mark = id.and_then(|id| self.marks().into_iter().find(|m| m.id == id));
        let text = mark.as_ref().map(|m| m.text.clone()).unwrap_or_default();
        self.mark_note.update(cx, |f, cx| f.set(&text, false, cx));
        if jump
            && let Some(m) = &mark
            && let Some(media) = &m.media
            && let Some(i) = self.items().iter().position(|it| &it.media.id == media)
        {
            // One of the pictures compared stays where it is, uncovered.
            if !self.uncover(i, m) && i != self.view.item {
                self.show_item(i, cx);
            }
            if let (Some(f), Some((_, p))) = (m.frame, self.player.as_mut()) {
                p.seek(f as usize);
            }
        }
        if jump
            && mark.as_ref().is_some_and(Mark::on_text)
            && let Some(i) = self.items().iter().position(|it| it.doc)
            && i != self.view.item
        {
            self.show_item(i, cx);
        }
        self.tell_page();
        cx.notify();
    }

    pub fn delete_mark(&mut self, id: &str, cx: &mut Context<Self>) {
        self.edit_marks(|m| m.retain(|m| m.id != id));
        if self.selected.as_deref() == Some(id) {
            self.select_mark(None, false, cx);
        }
        self.tell_page();
        cx.notify();
    }

    /// The marks numbered as the list shows them.
    pub fn numbered(&self) -> Vec<(usize, Mark)> {
        self.marks()
            .into_iter()
            .enumerate()
            .map(|(i, m)| (i + 1, m))
            .collect()
    }

    /// Picks the tool; a page takes Comment for any drawing tool.
    pub fn set_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        self.tool = tool;
        self.drawing = None;
        let page = self.shown_item().and_then(|i| i.kind()) == Some(MediaKind::Page);
        if page {
            self.page_comment = tool != Tool::Look;
            self.tell_page();
        }
        cx.notify();
    }

    /// Where the clip is, when the shown item is a clip: seconds and frame.
    pub fn clip_at(&self) -> Option<(f64, u64)> {
        let (_, p) = self.player.as_ref()?;
        Some((p.seconds(p.at), p.at as u64))
    }

    /// Where the clip is when `media` is that clip: a picture compared with
    /// one has no moment.
    pub fn clip_of(&self, media: &str) -> Option<(f64, u64)> {
        let front = self.shown_item()?;
        (front.media.id == media && front.kind() == Some(MediaKind::Video))
            .then(|| self.clip_at())
            .flatten()
    }

    /// Starts a mark on `media` at `n` (0 to 1 across it).
    pub fn draw_start(&mut self, media: &str, n: [f64; 2], cx: &mut Context<Self>) {
        if self.read_only() {
            return;
        }
        if let Some((_, p)) = self.player.as_mut()
            && p.playing
        {
            p.pause();
        }
        self.drawing = Some(Drawing {
            tool: self.tool,
            media: media.to_string(),
            points: vec![n],
            at: self.clip_of(media),
        });
        cx.notify();
    }

    pub fn draw_move(&mut self, n: [f64; 2], cx: &mut Context<Self>) {
        let Some(d) = self.drawing.as_mut() else {
            return;
        };
        match d.tool {
            Tool::Pen => {
                let last = d.points.last().copied().unwrap_or(n);
                if (last[0] - n[0]).hypot(last[1] - n[1]) > 0.002 {
                    d.points.push(n);
                }
            }
            _ => {
                d.points.truncate(1);
                d.points.push(n);
            }
        }
        cx.notify();
    }

    pub fn draw_end(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.drawing.take() else {
            return;
        };
        if let Some(mark) = marks::drawn(String::new(), d.tool, &d.media, &d.points, d.at) {
            self.add_mark(mark, cx);
        }
    }

    /// A note on the whole of what is shown (`note_on`): fading, of the
    /// picture that shows more.
    pub fn note(&mut self, cx: &mut Context<Self>) {
        if let Some(item) = self.facing_item(None) {
            self.note_on(&item, cx);
        }
    }

    /// A note on the whole of `item`, its words taking the keyboard: one to
    /// a picture or page, one to a clip's frame; asked again, the one there
    /// opens.
    pub fn note_on(&mut self, item: &Item, cx: &mut Context<Self>) {
        if self.read_only() {
            return;
        }
        if self.is_covered(&item.media.id) {
            return self.no_marks_on_his(cx);
        }
        if item.doc || item.kind() == Some(MediaKind::Text) {
            // The document is marked by its words, an attached text not at
            // all; a word on all of it is his answer.
            return self.aim(Aim::Words, cx);
        }
        if let Some((_, p)) = self.player.as_mut()
            && p.playing
        {
            p.pause();
        }
        let at = self.clip_of(&item.media.id);
        let there = self.marks().into_iter().find(|m| {
            marks::is_whole(m)
                && m.media.as_deref() == Some(item.media.id.as_str())
                && m.frame == at.map(|a| a.1)
        });
        match there {
            Some(m) => {
                self.select_mark(Some(m.id), false, cx);
                self.aim(Aim::MarkNote, cx);
            }
            None => self.add_mark(marks::whole(String::new(), &item.media.id, at), cx),
        }
    }

    // ---- The page ----

    /// The page's URL on its desk.
    pub fn page_url(&self, item: &Item) -> Option<String> {
        let key = self.current.as_ref()?;
        let ask = self.ask(key)?;
        Some(self.media_url(key.0, ask, &item.media))
    }

    fn on_page(&mut self, message: &str, cx: &mut Context<Self>) {
        match page::parse(message) {
            Some(FromPage::Ready) => self.tell_page(),
            Some(FromPage::Mark {
                selector,
                quote,
                x,
                y,
            }) => {
                let Some(item) = self
                    .shown_item()
                    .filter(|i| i.kind() == Some(MediaKind::Page))
                else {
                    return;
                };
                let mark = marks::on_page(String::new(), &item.media.id, &selector, &quote, x, y);
                self.add_mark(mark, cx);
            }
            None => log::warn!("the page said something the app does not read: {message}"),
        }
    }

    /// Draws the page's marks on it and sets its mode.
    pub fn tell_page(&self) {
        let Some(item) = self
            .shown_item()
            .filter(|i| i.kind() == Some(MediaKind::Page))
        else {
            return;
        };
        let numbered = self.numbered();
        let on: Vec<(usize, &Mark)> = numbered
            .iter()
            .filter(|(_, m)| m.media.as_deref() == Some(item.media.id.as_str()))
            .map(|(n, m)| (*n, m))
            .collect();
        let script = page::show_script(&on, self.selected.as_deref(), self.page_comment);
        self.page.run(&script);
    }

    pub fn media_key(&self, desk: usize, ask: &Ask, m: &Media) -> String {
        format!("{desk}/{}/{}/{}", ask.id, ask.round(), m.id)
    }

    pub fn media_url(&self, desk: usize, ask: &Ask, m: &Media) -> String {
        let base = &self.desks[desk].place.url;
        desk::media_url(base, &ask.id, ask.round(), &m.id, false)
    }

    /// A picture as it stands, fetched (the desk's preview first, then the
    /// whole file) when not yet asked for.
    pub fn picture(
        &mut self,
        desk: usize,
        ask: &Ask,
        m: &Media,
        cx: &mut Context<Self>,
    ) -> Option<&Pic> {
        let key = self.media_key(desk, ask, m);
        if !self.pictures.contains_key(&key) {
            self.pictures.insert(key.clone(), Pic::Loading);
            self.picture_order.push_back(key.clone());
            let slot = key.clone();
            let base = &self.desks[desk].place.url;
            let thumb = desk::media_url(base, &ask.id, ask.round(), &m.id, true);
            let full = desk::media_url(base, &ask.id, ask.round(), &m.id, false);
            let format = image_format(&m.path);
            cx.spawn(async move |this, cx| {
                let svg = cx.update(|cx| cx.svg_renderer());
                if let Ok(bytes) = desk::off(desk::media(thumb)).await
                    && let Some((image, w, h)) =
                        decode(cx, ImageFormat::Jpeg, bytes, svg.clone()).await
                {
                    Self::put(
                        &this,
                        cx,
                        &slot,
                        Pic::Ready {
                            image,
                            w,
                            h,
                            full: false,
                        },
                    );
                }
                let got = match desk::off(desk::media(full)).await {
                    Ok(bytes) => match decode(cx, format, bytes, svg).await {
                        Some((image, w, h)) => Pic::Ready {
                            image,
                            w,
                            h,
                            full: true,
                        },
                        None => Pic::Failed("The picture does not decode".into()),
                    },
                    Err(e) => Pic::Failed(e.message),
                };
                Self::put(&this, cx, &slot, got);
            })
            .detach();
        }
        self.pictures.get(&key)
    }

    /// An attached text, fetched when not yet asked for; kept with the
    /// pictures.
    pub fn text(
        &mut self,
        desk: usize,
        ask: &Ask,
        m: &Media,
        cx: &mut Context<Self>,
    ) -> Option<&Pic> {
        let key = self.media_key(desk, ask, m);
        if !self.pictures.contains_key(&key) {
            self.pictures.insert(key.clone(), Pic::Loading);
            self.picture_order.push_back(key.clone());
            let slot = key.clone();
            let url = self.media_url(desk, ask, m);
            let name = m.file_name().to_string();
            cx.spawn(async move |this, cx| {
                let got = match desk::off(desk::media(url)).await {
                    Ok(bytes) => match crate::written::Written::read(&name, &bytes) {
                        Ok(w) => Pic::Written(Rc::new(w)),
                        Err(why) => Pic::Failed(why),
                    },
                    Err(e) => Pic::Failed(e.message),
                };
                Self::put(&this, cx, &slot, got);
            })
            .detach();
        }
        self.pictures.get(&key)
    }

    /// `m` is the text in front: one that was not is shown from its top,
    /// nothing of it selected, however it came there.
    pub fn text_in_front(&mut self, desk: usize, ask: &Ask, m: &Media) {
        let key = self.media_key(desk, ask, m);
        if self.written_key == key {
            return;
        }
        self.written_key = key;
        self.written_scroll
            .set_offset(gpui::point(gpui::px(0.), gpui::px(0.)));
        self.written.borrow_mut().clear();
    }

    fn put(this: &WeakEntity<Self>, cx: &mut AsyncApp, key: &str, pic: Pic) {
        let _ = this.update(cx, |app, cx| {
            // A preview never replaces the whole picture.
            if matches!(app.pictures.get(key), Some(Pic::Ready { full: true, .. })) {
                if let Pic::Ready { image, .. } = pic {
                    app.drop_picture(image, cx);
                }
                return;
            }
            if let Some(Pic::Ready { image, .. }) = app.pictures.insert(key.to_string(), pic) {
                app.drop_picture(image, cx);
            }
            app.trim_pictures(cx);
            cx.notify();
        });
    }

    /// Pictures and clips that did not come are asked for again when next
    /// shown: a desk that was away answers.
    fn ask_media_again(&mut self) {
        self.clip_failed.clear();
        self.pictures
            .retain(|_, pic| !matches!(pic, Pic::Failed(_)));
        let pictures = &self.pictures;
        self.picture_order.retain(|key| pictures.contains_key(key));
    }

    /// Lets the oldest pictures go once they pass the budget.
    fn trim_pictures(&mut self, cx: &mut Context<Self>) {
        let size = |p: &Pic| match p {
            Pic::Ready { w, h, .. } => (*w * *h * 4.) as usize,
            Pic::Written(w) => w.source.len(),
            _ => 0,
        };
        let mut total: usize = self.pictures.values().map(size).sum();
        while total > tokens::PICTURE_CACHE && self.picture_order.len() > 1 {
            let Some(old) = self.picture_order.pop_front() else {
                break;
            };
            if let Some(p) = self.pictures.remove(&old) {
                total -= size(&p);
                if let Pic::Ready { image, .. } = p {
                    self.drop_picture(image, cx);
                }
            }
        }
    }

    // ---- Clips ----

    /// The stage's clip playing in the player, loaded when it changed.
    pub fn sync_player(&mut self, cx: &mut Context<Self>) {
        let items = self.items();
        let Some(key) = self.current.clone() else {
            self.stop_player(cx);
            return;
        };
        let Some(ask) = self.ask(&key).cloned() else {
            return;
        };
        let Some(item) = items.get(self.view.item.min(items.len().saturating_sub(1))) else {
            self.stop_player(cx);
            return;
        };
        if item.media.kind() != MediaKind::Video {
            self.stop_player(cx);
            return;
        }
        let mkey = self.media_key(key.0, &ask, &item.media);
        if self.player.as_ref().is_some_and(|(k, _)| *k == mkey)
            || self.clip_loading.as_deref() == Some(&mkey)
            || self.clip_failed.contains_key(&mkey)
        {
            return;
        }
        self.stop_player(cx);
        self.clip_loading = Some(mkey.clone());
        let url = self.media_url(key.0, &ask, &item.media);
        cx.spawn(async move |this, cx| {
            let bytes = match desk::off(desk::media(url)).await {
                Ok(b) => b,
                Err(e) => return Self::clip_failed(&this, cx, &mkey, e),
            };
            let opened = cx
                .background_executor()
                .spawn(async move {
                    let clip = Clip::open(&bytes)?;
                    // A clip whose sound does not read still plays, and
                    // says why it is silent.
                    Ok::<_, Error>((clip, crate::sound::decode(bytes)))
                })
                .await;
            let (clip, pcm) = match opened {
                Ok((c, pcm)) => (Arc::new(c), pcm),
                Err(e) => return Self::clip_failed(&this, cx, &mkey, e),
            };
            let (mut player, frames) = Player::start(clip);
            (player.sound, player.silent) =
                crate::sound::hear(pcm, crate::sound::SPEAKS, crate::sound::speaker);
            let ok = this.update(cx, |app, cx| {
                if app.clip_loading.as_deref() != Some(&mkey) {
                    return false;
                }
                app.clip_loading = None;
                app.player = Some((mkey.clone(), player));
                cx.notify();
                true
            });
            if !matches!(ok, Ok(true)) {
                return;
            }
            while let Ok(out) = frames.recv().await {
                let alive = this.update(cx, |app, cx| {
                    let Some((k, p)) = app.player.as_mut() else {
                        return false;
                    };
                    if *k != mkey {
                        return false;
                    }
                    match out {
                        Out::Frame(i, image) => {
                            for gone in p.keep(i, image) {
                                app.drop_picture(gone, cx);
                            }
                        }
                        Out::Failed(e) => p.failed = Some(e.message),
                    }
                    cx.notify();
                    true
                });
                if !matches!(alive, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn clip_failed(this: &WeakEntity<Self>, cx: &mut AsyncApp, key: &str, why: Error) {
        let _ = this.update(cx, |app, cx| {
            app.clip_loading = None;
            app.clip_failed.insert(key.to_string(), why.message);
            cx.notify();
        });
    }

    fn stop_player(&mut self, cx: &mut Context<Self>) {
        self.clip_loading = None;
        if let Some((_, mut p)) = self.player.take() {
            for f in p.release() {
                self.drop_picture(f, cx);
            }
        }
    }

    pub fn toggle_play(&mut self, cx: &mut Context<Self>) {
        let Some((_, p)) = self.player.as_mut() else {
            return;
        };
        if p.playing {
            p.pause();
        } else {
            p.play();
            self.play_gen += 1;
            let generation = self.play_gen;
            let tick = Duration::from_secs_f64(1. / p.clip.fps.clamp(1., 120.));
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(tick).await;
                    let going = this.update(cx, |app, cx| {
                        if app.play_gen != generation {
                            return false;
                        }
                        let Some((_, p)) = app.player.as_mut() else {
                            return false;
                        };
                        if !p.playing {
                            return false;
                        }
                        p.tick();
                        cx.notify();
                        true
                    });
                    if !matches!(going, Ok(true)) {
                        break;
                    }
                }
            })
            .detach();
        }
        cx.notify();
    }

    pub fn step_frames(&mut self, by: i64, cx: &mut Context<Self>) {
        if let Some((_, p)) = self.player.as_mut() {
            p.step(by);
            cx.notify();
        }
    }

    pub fn seek_fraction(&mut self, f: f32, cx: &mut Context<Self>) {
        if let Some((_, p)) = self.player.as_mut() {
            let n = p.frames();
            p.seek(((f.clamp(0., 1.) * n as f32) as usize).min(n.saturating_sub(1)));
            cx.notify();
        }
    }

    // ---- The stage's view ----

    pub fn show_item(&mut self, i: usize, cx: &mut Context<Self>) {
        let n = self.items().len();
        if n == 0 {
            return;
        }
        self.view.item = i.min(n - 1);
        self.film_scroll.scroll_to_item(self.view.item);
        let cols = self.grid_cols.get().max(1);
        self.grid_scroll.scroll_to_item(self.view.item / cols);
        self.sync_player(cx);
        cx.notify();
    }

    /// Every picture in one view is showing, rather than one in front:
    /// he chose all, has not opened one from it, and there are several.
    pub fn grid_showing(&self) -> bool {
        self.config.pictures == desk::Pictures::All
            && !self.view.opened
            && !self.view.side
            && self.items().len() > 1
    }

    /// One picture with the strip, or all of them in one view; kept.
    pub fn set_pictures(&mut self, pictures: desk::Pictures, cx: &mut Context<Self>) {
        self.config.pictures = pictures;
        self.view.opened = false;
        self.keep_config(cx);
        cx.notify();
    }

    /// From all in one view, the picture `i` in front, as large as the
    /// room allows; Escape goes back to all of them.
    pub fn open_item(&mut self, i: usize, cx: &mut Context<Self>) {
        self.view.opened = true;
        self.show_item(i, cx);
    }

    pub fn step_item(&mut self, by: i64, cx: &mut Context<Self>) {
        let n = self.items().len() as i64;
        if n == 0 {
            return;
        }
        let i = (self.view.item as i64 + by).rem_euclid(n) as usize;
        self.show_item(i, cx);
    }

    /// How pictures are compared now: as he chose, else as the ask's
    /// question or the ask says, else side by side.
    pub fn compare_mode(&self) -> Compare {
        let ask = self.current_ask();
        let question = ask.and_then(|a| {
            (a.form() == Form::Grill)
                .then(|| a.questions.get(self.draft().at.unwrap_or(0)))
                .flatten()
        });
        self.view
            .compare
            .or(question.and_then(|q| q.compare))
            .or(ask.and_then(|a| a.compare))
            .unwrap_or_default()
    }

    /// Compares the pictures in `mode`.
    pub fn set_compare(&mut self, mode: Compare, cx: &mut Context<Self>) {
        self.view.compare = Some(mode);
        self.view.side = self.items().len() > 1;
        cx.notify();
    }

    /// The agent's replies on `media` in this round, each with the number
    /// his mark had in the round before.
    pub fn replies_on(&self, media: &str) -> Vec<(usize, Reply)> {
        let Some(ask) = self.current_ask() else {
            return vec![];
        };
        let before = ask
            .history
            .last()
            .map(|r| r.marks.as_slice())
            .unwrap_or(&[]);
        ask.replies
            .iter()
            .filter(|r| r.media.as_deref() == Some(media) && !r.was.points.is_empty())
            .map(|r| {
                let n = before
                    .iter()
                    .position(|m| m.id == r.mark)
                    .map_or(0, |i| i + 1);
                (n, r.clone())
            })
            .collect()
    }

    /// The pictures compared, or the one in front alone.
    pub fn toggle_side(&mut self, cx: &mut Context<Self>) {
        self.view.side = !self.view.side && self.items().len() > 1;
        cx.notify();
    }

    /// The picture fitted to its room.
    pub fn fit(&mut self, cx: &mut Context<Self>) {
        self.view.fit = true;
        self.view.scale = 1.;
        self.view.pan = (0., 0.);
        cx.notify();
    }

    /// The picture at its own size, one of its pixels to one of the
    /// screen's.
    pub fn actual_size(&mut self, cx: &mut Context<Self>) {
        self.view.fit = false;
        self.view.scale = 1.;
        self.view.pan = (0., 0.);
        cx.notify();
    }

    /// Swaps the shown item with the one beside it: the quickest way to see
    /// what changed between two.
    pub fn flip(&mut self, cx: &mut Context<Self>) {
        let items = self.items();
        if let Some(p) = self.partner(&items, |_| true) {
            self.show_item(p, cx);
        }
    }

    /// The scale the first panel shows at now, device pixels to an image
    /// pixel.
    pub fn scale_now(&self, natural: (f32, f32), window: &Window) -> f32 {
        if !self.view.fit {
            return self.view.scale;
        }
        let rooms = self.rooms.borrow();
        let Some(b) = rooms.first() else { return 1. };
        fit_scale(*b, natural, window.scale_factor())
    }

    /// Zooms by `factor` about a point in the window, as a wheel does.
    pub fn zoom_at(
        &mut self,
        factor: f32,
        at: Option<Point<Pixels>>,
        natural: (f32, f32),
        window: &Window,
    ) {
        let s = self.scale_now(natural, window);
        let to = (s * factor).clamp(tokens::ZOOM_MIN, tokens::ZOOM_MAX);
        let rooms = self.rooms.borrow().clone();
        let room = at
            .and_then(|p| rooms.iter().find(|b| b.contains(&p)).copied())
            .or_else(|| rooms.first().copied());
        let pan = if self.view.fit {
            (0., 0.)
        } else {
            self.view.pan
        };
        let (cx_, cy) = match (at, room) {
            (Some(p), Some(b)) => (f32::from(p.x - b.center().x), f32::from(p.y - b.center().y)),
            _ => (0., 0.),
        };
        let k = to / s;
        self.view.pan = (cx_ - (cx_ - pan.0) * k, cy - (cy - pan.1) * k);
        self.view.scale = to;
        self.view.fit = false;
    }

    pub fn natural_of_shown(&mut self, cx: &mut Context<Self>) -> Option<(f32, f32)> {
        let items = self.items();
        let item = items.get(self.view.item)?.clone();
        // What is read has no size of its own, and is not fetched as a picture.
        if !item.compares() {
            return None;
        }
        if item.media.kind() == MediaKind::Video {
            return self
                .player
                .as_ref()
                .map(|(_, p)| (p.clip.width as f32, p.clip.height as f32));
        }
        let key = self.current.clone()?;
        let ask = self.ask(&key)?.clone();
        match self.picture(key.0, &ask, &item.media, cx)? {
            Pic::Ready { w, h, full, .. } if *full => Some((*w, *h)),
            Pic::Ready { w, h, .. } => {
                // The preview stands in at the whole picture's size.
                Some((*w, *h))
            }
            _ => None,
        }
    }

    // ---- Answering ----

    /// The key that sends an answer; on a notice, which asks for none, it
    /// closes the work.
    fn send_or_close(&mut self, cx: &mut Context<Self>) {
        let closes = self.current_ask().is_some_and(Ask::is_notice);
        let verdict = if closes {
            Verdict::CloseWork
        } else {
            Verdict::Send
        };
        self.send(verdict, cx);
    }

    fn on_words(
        &mut self,
        _: &Entity<TextField>,
        e: &FieldEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match e {
            FieldEvent::Changed => self.words_changed(cx),
            FieldEvent::Moved => self.follow_caret(cx),
            // Enter sends when he chose it (the field is then not prose).
            FieldEvent::SubmitAlt | FieldEvent::Submit if !self.is_held => self.send_or_close(cx),
            _ => {}
        }
    }

    /// Notes whether the key heard now is one still held down. A key whose
    /// letting go was not seen, as when the window lost the keyboard, counts
    /// as let go once it is silent for longer than a held one is.
    fn press(&mut self, key: &gpui::Keystroke, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let longest = Duration::from_millis(tokens::KEY_REPEATS_MS);
        self.is_held = (self.down.as_ref())
            .is_some_and(|(down, at)| down.key == key.key && now - *at < longest);
        self.down = Some((key.clone(), now));
    }

    pub(crate) fn let_key_go(&mut self) {
        self.down = None;
        self.is_held = false;
    }

    /// His words' field: one line until he writes more, it grows with what
    /// he writes up to a dozen lines,
    /// then scrolls inside itself with the caret always in sight. Enter
    /// starts a new line, or sends when he chose that in Settings.
    fn words_field(
        enter_sends: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<TextField>, Vec<Subscription>) {
        let read = ahjo_app_kit::theme::theme(cx).ty.read;
        let words = cx.new(|cx| {
            let f = TextField::new(cx, "Your thoughts, in your words")
                .bare()
                .min_lines(1)
                .reading()
                .text_size(read)
                .max_lines(tokens::WORDS_LINES)
                .attachments();
            if enter_sends {
                f.multiline()
            } else {
                f.prose()
            }
        });
        let subs = vec![
            cx.subscribe_in(&words, window, Self::on_words),
            cx.subscribe_in(&words, window, |app, _, e: &AttachmentEvent, _, cx| {
                app.paste_pictures(e.0.clone(), cx)
            }),
        ];
        (words, subs)
    }

    /// His words, kept with what they answer.
    fn words_changed(&mut self, cx: &mut Context<Self>) {
        let text = self.words.read(cx).text.clone();
        let at = self.draft().at;
        let question = self
            .current_ask()
            .filter(|a| a.form() == Form::Grill)
            .and_then(|a| at.and_then(|i| a.questions.get(i)))
            .map(|q| q.id.clone());
        if let Some(d) = self.draft_mut() {
            match question {
                Some(q) => d.grill.entry(q).or_default().words = text,
                None => d.words = text,
            }
        }
        self.wrote = true;
        cx.notify();
    }

    /// Starts the conversation at the round in front: the rounds before it
    /// stand above, a scroll away. The views call it as they draw.
    pub fn land(&mut self, ask: &Ask, cx: &mut Context<Self>) {
        let at = self.current.clone().map(|key| (key, ask.round()));
        if self.landed == at {
            return;
        }
        // What was selected was in other words.
        self.prose.borrow_mut().clear();
        self.turns.scroll_to_top_of_item(ask.history.len());
        if self.turns.bounds().size.height > gpui::px(0.) {
            self.landed = at;
        } else {
            // Never drawn, the column has no place to scroll against yet:
            // it lands once more when it has been (a notify while drawing
            // is lost).
            cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
    }

    /// Keeps the line he is writing in sight while his words stand in the
    /// conversation, on a grill's question: the field grows down as he
    /// writes, out of the scrolled column unless the column follows. A
    /// caret he moves on the same question (the arrow keys, Home, End) is
    /// followed too; one that moved to another question is not, so a
    /// click on another question's card leaves the column where it is.
    fn follow_caret(&mut self, cx: &mut Context<Self>) {
        let at = (
            self.current.clone(),
            self.draft().at,
            self.words.read(cx).caret_index(),
        );
        let moved = self
            .caret_at
            .replace(at.clone())
            .is_some_and(|was| (&was.0, was.1) == (&at.0, at.1) && was.2 != at.2);
        if !std::mem::take(&mut self.wrote) && !moved {
            return;
        }
        let on_question = self.draft().at.is_some()
            && self
                .current_ask()
                .is_some_and(|a| a.is_open() && a.form() == Form::Grill);
        let Some(caret) = self.words.read(cx).caret().filter(|_| on_question) else {
            return;
        };
        let column = self.turns.bounds();
        let clear = gpui::px(tokens::FADE);
        let mut offset = self.turns.offset();
        if caret.bottom() + clear > column.bottom() {
            offset.y -= caret.bottom() + clear - column.bottom();
        } else if caret.top() - clear < column.top() {
            offset.y += column.top() - (caret.top() - clear);
        }
        // Only as far as the column goes: past its end it would be drawn
        // again after every letter, to stand where it stood (ahjo-i8y1).
        offset.y = offset.y.clamp(-self.turns.max_offset().y, gpui::px(0.));
        if offset == self.turns.offset() {
            return;
        }
        self.turns.set_offset(offset);
        cx.notify();
    }

    fn on_mark_note(
        &mut self,
        _: &Entity<TextField>,
        e: &FieldEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match e {
            FieldEvent::Changed => {
                let text = self.mark_note.read(cx).text.clone();
                if let Some(id) = self.selected.clone() {
                    self.edit_marks(|m| {
                        if let Some(m) = m.iter_mut().find(|m| m.id == id) {
                            m.text = text;
                        }
                    });
                }
                cx.notify();
            }
            // Enter: the mark is said and its card closes; back to his
            // words, or, the surface alone, back to it.
            FieldEvent::Submit => {
                self.select_mark(None, false, cx);
                self.aim(if self.full { Aim::Surface } else { Aim::Words }, cx);
            }
            FieldEvent::SubmitAlt if !self.is_held => self.send(Verdict::Send, cx),
            _ => {}
        }
    }

    fn on_pen(
        &mut self,
        _: &Entity<TextField>,
        e: &FieldEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match e {
            FieldEvent::Submit | FieldEvent::SubmitAlt => self.put_pen_down(cx),
            _ => {}
        }
    }

    /// Leans to option `i` (again: no longer), of the ask or of the grill's
    /// question his words are on.
    pub fn pick(&mut self, i: usize, cx: &mut Context<Self>) {
        self.gesture = None;
        let Some(ask) = self.current_ask().cloned() else {
            return;
        };
        match ask.form() {
            Form::Open if i < ask.options.len() => {
                if let Some(d) = self.draft_mut() {
                    d.pick = if d.pick == Some(i) { None } else { Some(i) };
                }
                if let Some(at) = self.items().iter().position(|it| it.option == Some(i)) {
                    self.show_item(at, cx);
                }
            }
            Form::Grill => {
                let at = self.draft().at.unwrap_or(0);
                let Some(q) = ask.questions.get(at) else {
                    return;
                };
                if i >= q.options.len() {
                    return;
                }
                if let Some(d) = self.draft_mut() {
                    d.at = Some(at);
                    let s = d.grill.entry(q.id.clone()).or_default();
                    s.pick = if s.pick == Some(i) { None } else { Some(i) };
                    s.rec = false;
                    s.unclear = false;
                }
                if let Some(at) = self.items().iter().position(|it| it.option == Some(i)) {
                    self.show_item(at, cx);
                }
            }
            _ => {}
        }
        // A pick is part of answering: what he types next is his words,
        // not a tool key on the picture.
        self.aim(Aim::Words, cx);
        cx.notify();
    }

    /// Puts his words on a grill's question (none: on the whole round).
    pub fn goto_question(&mut self, at: Option<usize>, cx: &mut Context<Self>) {
        let Some(ask) = self.current_ask().cloned() else {
            return;
        };
        if ask.questions.is_empty() {
            return;
        }
        let at = at.map(|i| i.min(ask.questions.len() - 1));
        if self.draft().at != at {
            if let Some(d) = self.draft_mut() {
                d.at = at;
            }
            // What the whole ask shows stands first for every question, and
            // stays as he has it; a question's own comes to the front.
            let shared = usize::from(ask.doc.is_some()) + ask.media.len();
            let has_own = self.items().len() > shared;
            if has_own || self.view.item >= shared {
                self.view = View {
                    item: if has_own { shared } else { 0 },
                    ..View::default()
                };
            }
            self.sync_player(cx);
        }
        self.point_words(cx);
        self.aim(Aim::Words, cx);
    }

    pub fn toggle_unclear(&mut self, cx: &mut Context<Self>) {
        let Some(ask) = self.current_ask().cloned() else {
            return;
        };
        let Some(q) = self.draft().at.and_then(|i| ask.questions.get(i)).cloned() else {
            return;
        };
        if let Some(d) = self.draft_mut() {
            let s = d.grill.entry(q.id.clone()).or_default();
            s.unclear = !s.unclear;
            if s.unclear {
                s.pick = None;
            }
        }
        self.aim(Aim::Words, cx);
        cx.notify();
    }

    /// The question's state as he has answered it.
    pub fn said(&self, q: &model::Question) -> Said {
        self.draft().said(q)
    }

    /// The whole app `n` steps bigger or smaller, or back to 100%; kept,
    /// and said.
    pub fn zoom_app(
        &mut self,
        z: ahjo_app_kit::zoom::Zoom,
        n: i32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use ahjo_app_kit::zoom::app;
        let Some(to) = app::zoomed(self.app_size, z, n) else {
            return;
        };
        self.app_size = to;
        window.set_ui_scale(app::scale(to), cx);
        match self
            .config
            .path()
            .map(|p| desk::write_size(&desk::size_path(p), to))
        {
            Some(Err(e)) => self.fail(
                format!("{} · not kept: {}", app::words(to, cx), e.message),
                cx,
            ),
            _ => self.toast(app::words(to, cx), cx),
        }
    }

    pub fn app_wheel_handle(&self) -> Rc<Cell<ahjo_app_kit::zoom::Wheel>> {
        self.app_wheel.clone()
    }

    /// A moment's word, fading on its own.
    pub fn toast(&mut self, words: impl Into<String>, cx: &mut Context<Self>) {
        let words = words.into();
        self.frame.update(cx, |f, cx| f.toast(&words, cx));
    }

    /// Something that went wrong: it stays until he closes it or another
    /// replaces it.
    pub fn fail(&mut self, words: impl Into<String>, cx: &mut Context<Self>) {
        let words = words.into();
        self.frame
            .update(cx, |f, cx| f.report(Status::failure(words), cx));
    }

    // ---- The desks ----

    pub fn refresh_all(&mut self, cx: &mut Context<Self>) {
        for d in 0..self.desks.len() {
            self.refresh(d, cx);
        }
    }

    pub(crate) fn refresh(&mut self, d: usize, cx: &mut Context<Self>) {
        if !self.desks[d].shown {
            return;
        }
        let base = self.desks[d].place.url.clone();
        self.desks[d].reads += 1;
        let asked = (base.clone(), self.desks[d].reads);
        // A desk that did not answer is being asked again: say so, or
        // trying again looks like nothing happened until it times out. A
        // desk away while others answer stays quiet.
        let away = matches!(self.desks[d].reach, Reach::Away(_));
        if matches!(self.desks[d].reach, Reach::Failed(_))
            || (away && self.reached() != Reached::Some)
        {
            self.desks[d].reach = Reach::Loading;
            cx.notify();
        }
        cx.spawn(async move |this, cx| {
            let got = desk::runtime()
                .spawn(desk::asks(base))
                .await
                .unwrap_or_else(|e| {
                    let failed = Error::new("task_failed", e.to_string());
                    Err(desk::Unread::Wrong(failed))
                });
            let _ = this.update(cx, |app, cx| {
                if (&app.desks[d].place.url, app.desks[d].reads) != (&asked.0, asked.1) {
                    return;
                }
                match got {
                    Ok(asks) => {
                        app.desks[d].asks = asks;
                        app.take_stored(d, cx);
                        if !matches!(app.desks[d].reach, Reach::Ok) {
                            app.ask_media_again();
                            app.read_connections_at(d, cx);
                        }
                        app.desks[d].reach = Reach::Ok;
                        app.keep_read(d, cx);
                        if !std::mem::replace(&mut app.desks[d].world_asked, true) {
                            app.read_world(d, cx);
                        }
                        app.carry_drafts(d, cx);
                        app.checked(d, cx);
                    }
                    Err(desk::Unread::Away(e)) => app.desks[d].reach = Reach::Away(e),
                    Err(desk::Unread::Wrong(e)) => {
                        if e.code == "unknown_desk" {
                            app.desks[d].asks.clear();
                            if let Some(folder) = &app.read_at {
                                desk::forget(folder, &app.desks[d].place);
                            }
                        }
                        app.desks[d].reach = Reach::Failed(e);
                    }
                    Err(desk::Unread::Many(listed)) => app.spread(d, &listed, cx),
                }
                // Also after a read that failed: the desk calls an answer read
                // once any read brought it, and one dropped for this may have.
                app.tell_elsewhere(d, cx);
                // The first answerable ask opens by itself; an ask answered
                // elsewhere (the phone) lets the next one in.
                let listed = app.listed();
                let gone = app.current.as_ref().is_some_and(|k| !listed.contains(k));
                let first = app.first_listed();
                if app.current != first && (app.current.is_none() || gone || !app.chosen) {
                    // He did not choose the one that opens then.
                    let gesture = gone.then(|| app.gesture_from_here(cx)).flatten();
                    app.show(first, cx);
                    app.begin(gesture, true, crate::moving::Card::Stays);
                } else if app.current.as_ref().is_some_and(|k| k.0 == d) {
                    app.read_ends(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Keeps what was last read of desk `d` on disk, a moment later: one
    /// write for changes that come together.
    fn keep_read(&mut self, d: usize, cx: &mut Context<Self>) {
        let Some(folder) = self.read_at.clone() else {
            return;
        };
        if std::mem::replace(&mut self.desks[d].keeping, true) {
            return;
        }
        let place = self.desks[d].place.clone();
        cx.spawn(async move |this, cx| {
            let moment = Duration::from_millis(tokens::KEEP_DRAFTS_MS);
            cx.background_executor().timer(moment).await;
            let _ = this.update(cx, |app, _| app.desks[d].keeping = false);
            let keeps = cx.background_executor();
            let kept = keeps.spawn(async move { desk::keep(&folder, &place) });
            if let Err(e) = kept.await {
                let why = format!("What was read could not be kept: {}", e.message);
                let _ = this.update(cx, |app, cx| app.fail(why, cx));
            }
        })
        .detach();
    }

    /// What was desk `d` is a server of many: its desks stand in its place.
    fn spread(&mut self, d: usize, listed: &[desk::Listed], cx: &mut Context<Self>) {
        let base = self.desks[d].place.url.clone();
        let known: Vec<String> = (self.desks.iter().map(|d| d.place.url.clone())).collect();
        let known: Vec<&str> = known.iter().map(String::as_str).collect();
        let mut found = desk::siblings(&base, listed, &known).into_iter();
        let Some(first) = found.next() else {
            if listed.is_empty() {
                let none = Error::new("no_desks", format!("the server at {base} has no desk yet"));
                self.desks[d].reach = Reach::Failed(none);
            } else {
                self.desks[d].shown = false;
            }
            return;
        };
        self.desks[d] = DeskState::new(first);
        self.settle(d, cx);
        for place in found {
            self.desks.push(DeskState::new(place));
            self.settle(self.desks.len() - 1, cx);
        }
        self.follow(cx);
    }

    /// Desk `d`'s world, worn at once, then each of its paintings as it
    /// comes. A world that does not come is said: its asks wear the theme
    /// meanwhile.
    fn read_world(&mut self, d: usize, cx: &mut Context<Self>) {
        let base = self.desks[d].place.url.clone();
        cx.spawn(async move |this, cx| {
            let given = desk::off(desk::world(base.clone())).await;
            let places = this
                .update(cx, |app, cx| {
                    let name = app.desks[d].name();
                    let given = match given {
                        Ok(g) => g,
                        Err(e) => {
                            app.fail(format!("{name}'s world: {}", e.message), cx);
                            return vec![];
                        }
                    };
                    let installed = cx.text_system().all_font_names();
                    app.desks[d].world = World::of(&given, &installed);
                    cx.notify();
                    app.desks[d]
                        .world
                        .as_ref()
                        .map(|w| w.places.clone())
                        .unwrap_or_default()
                })
                .unwrap_or_default();
            for place in places {
                let svg = cx.update(|cx| cx.svg_renderer());
                let got =
                    match desk::off(desk::media(desk::painting_url(&base, &place.key()))).await {
                        Ok(bytes) => decode(cx, ImageFormat::Jpeg, bytes, svg)
                            .await
                            .map(|(image, ..)| image)
                            .ok_or_else(|| format!("its {} painting does not decode", place.key())),
                        Err(e) => Err(e.message),
                    };
                let _ = this.update(cx, |app, cx| match got {
                    Ok(p) => {
                        if let Some(w) = app.desks[d].world.as_mut() {
                            w.paintings.set(place, p);
                            cx.notify();
                        }
                    }
                    Err(e) => {
                        let name = app.desks[d].name();
                        app.fail(format!("{name}'s world: {e}"), cx)
                    }
                });
            }
        })
        .detach();
    }

    /// Follows every desk's changes. With the window behind another, unless he
    /// is leaving, nothing is read or drawn: a desk is only waited on, for
    /// what he answers in the window in front, whose session is to be told.
    pub(crate) fn follow(&mut self, cx: &mut Context<Self>) {
        let generation = self.live.fetch_add(1, Ordering::Relaxed) + 1;
        let reads = !self.behind || self.is_leaving();
        if !reads && !self.config.tell_session {
            return;
        }
        for d in 0..self.desks.len() {
            if !self.desks[d].shown {
                continue;
            }
            let (tx, rx) = async_channel::unbounded::<()>();
            let base = self.desks[d].place.url.clone();
            desk::runtime().spawn(desk::follow(
                base,
                self.live.clone(),
                generation,
                reads,
                move || {
                    let _ = tx.try_send(());
                },
            ));
            cx.spawn(async move |this, cx| {
                while rx.recv().await.is_ok() {
                    while rx.try_recv().is_ok() {}
                    let heard = this.update(cx, |app, cx| match reads {
                        true => app.refresh(d, cx),
                        false => app.tell_elsewhere(d, cx),
                    });
                    if heard.is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    // ---- Answer attachments ----

    /// The files on their way to the answer in front. One he added on the
    /// round before comes to this one's answer too (`carry_drafts`).
    pub(crate) fn uploading(&self) -> usize {
        let Some((url, id, _)) = self.draft_key() else {
            return 0;
        };
        let its = |(key, _): &(&DraftKey, &usize)| key.0 == url && key.1 == id;
        self.uploading
            .iter()
            .filter(its)
            .map(|(_, left)| left)
            .sum()
    }

    pub(crate) fn drop_files(&mut self, paths: &[std::path::PathBuf], cx: &mut Context<Self>) {
        self.drop_at(None, paths, cx);
    }

    /// Files dropped on the compared picture `place`: they go with his
    /// answer, and the first picture of them is compared in its place until
    /// he sends it.
    pub(crate) fn drop_at(
        &mut self,
        place: Option<String>,
        paths: &[std::path::PathBuf],
        cx: &mut Context<Self>,
    ) {
        let files = paths.iter().cloned().map(Pasted::File).collect();
        self.attach(files, place, cx);
    }

    fn paste_pictures(&mut self, item: ClipboardItem, cx: &mut Context<Self>) {
        let mut pasted = vec![];
        for entry in item.entries() {
            match entry {
                ClipboardEntry::Image(i) => pasted.push(Pasted::Bytes(i.format, i.bytes.clone())),
                ClipboardEntry::ExternalPaths(p) => {
                    pasted.extend(p.paths().iter().cloned().map(Pasted::File))
                }
                _ => {}
            }
        }
        self.attach(pasted, None, cx);
    }

    fn attach(&mut self, pasted: Vec<Pasted>, mut place: Option<String>, cx: &mut Context<Self>) {
        let Some(draft) = self.draft_key() else {
            return;
        };
        if pasted.is_empty() {
            return;
        }
        if self.read_only() {
            return self.fail("This answer is already sent", cx);
        }
        if self.draft().attachments.len() + self.uploading() + pasted.len() > 20 {
            return self.fail("An answer can have up to 20 files", cx);
        }
        let (base, id, _) = draft.clone();
        *self.uploading.entry(draft.clone()).or_default() += pasted.len();
        cx.notify();
        cx.spawn(async move |this, cx| {
            for p in pasted {
                let ready = cx
                    .background_executor()
                    .spawn(async move { p.ready() })
                    .await;
                let got = match ready {
                    Ok((bytes, name)) => {
                        desk::off(desk::attach(base.clone(), id.clone(), bytes, name)).await
                    }
                    Err(e) => Err(e),
                };
                let _ = this.update(cx, |app, cx| {
                    if let Some(left) = app.uploading.get_mut(&draft) {
                        *left -= 1;
                        if *left == 0 {
                            app.uploading.remove(&draft);
                        }
                    }
                    match got {
                        Ok(a) => {
                            // One he stored and did not change is kept whole.
                            let d = app.desks.iter().position(|d| d.place.url == draft.0);
                            let stored = d.and_then(|d| {
                                let key: Key = (d, draft.1.clone());
                                let is_now = app.ask(&key)?.round() == draft.2;
                                is_now.then(|| app.stored_draft(&key)).flatten()
                            });
                            let answer = (app.drafts.entry(draft.clone()))
                                .or_insert_with(|| stored.unwrap_or_default());
                            let is_picture = a.name.is_none();
                            if let Some(name) = a.name {
                                answer.file_names.insert(a.id.clone(), name);
                            }
                            let is_there = answer.attachments.contains(&a.id);
                            if place.is_none() || !is_there {
                                answer.attachments.push(a.id.clone());
                            }
                            if is_picture && let Some(media) = place.take() {
                                answer.stand_in(media, &a.id);
                            }
                            app.drafts_changed = true;
                            // The round may be over since.
                            let d = app.desks.iter().position(|d| d.place.url == draft.0);
                            if let Some(d) = d {
                                app.carry_drafts(d, cx);
                            }
                        }
                        Err(e) => app.fail(format!("The file did not go: {}", e.message), cx),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Takes an attachment out of his answer. The desk keeps the file;
    /// it goes nowhere unless sent.
    pub fn unpaste(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(d) = self.draft_mut() {
            d.take_out(id);
        }
        cx.notify();
    }

    /// A picture he pasted into an answer to ask `ask` on desk `desk`, as
    /// it stands, fetched when not yet asked for.
    pub fn pasted_picture(
        &mut self,
        desk: usize,
        ask: &str,
        id: &str,
        cx: &mut Context<Self>,
    ) -> Option<&Pic> {
        let key = desk::attachment_url(&self.desks.get(desk)?.place.url, ask, id);
        if !self.pictures.contains_key(&key) {
            self.pictures.insert(key.clone(), Pic::Loading);
            self.picture_order.push_back(key.clone());
            let (slot, format) = (key.clone(), image_format(id));
            cx.spawn(async move |this, cx| {
                let svg = cx.update(|cx| cx.svg_renderer());
                let got = match desk::off(desk::media(slot.clone())).await {
                    Ok(bytes) => match decode(cx, format, bytes, svg).await {
                        Some((image, w, h)) => Pic::Ready {
                            image,
                            w,
                            h,
                            full: true,
                        },
                        None => Pic::Failed("The picture does not decode".into()),
                    },
                    Err(e) => Pic::Failed(e.message),
                };
                Self::put(&this, cx, &slot, got);
            })
            .detach();
        }
        self.pictures.get(&key)
    }

    // ---- Hands jobs ----

    /// Done on the hands job in front: the desk checks `out/`; his words
    /// go with it.
    pub fn hands_done(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.current.clone() else {
            return;
        };
        let Some(ask) = self.ask(&key).cloned() else {
            return;
        };
        let is_on_its_way = self.checking.get(&key) == Some(&false);
        if !ask.is_open() || is_on_its_way || ask.check.as_ref().is_some_and(|c| c.running) {
            return;
        }
        let base = self.desks[key.0].place.url.clone();
        let words = self.draft().words.trim().to_string();
        self.checking.insert(key.clone(), false);
        let tells = self.config.tell_session;
        cx.spawn(async move |this, cx| {
            let got = desk::off(desk::done(base, ask.id.clone(), ask.round(), words, tells)).await;
            let _ = this.update(cx, |app, cx| {
                match got {
                    Ok(()) => {
                        app.checking.insert(key.clone(), true);
                    }
                    Err(e) => {
                        app.checking.remove(&key);
                        app.stays(cx);
                        app.fail(format!("The check did not start: {}", e.message), cx);
                    }
                }
                app.refresh(key.0, cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// The checks he started on desk `d` that came out: a pass is sent,
    /// and its agent told; a fail says why.
    fn checked(&mut self, d: usize, cx: &mut Context<Self>) {
        let mine: Vec<Key> = (self.checking.iter())
            .filter(|(key, desk_has_it)| key.0 == d && **desk_has_it)
            .map(|(key, _)| key.clone())
            .collect();
        for key in mine {
            let Some(ask) = self.ask(&key).cloned() else {
                self.checking.remove(&key);
                continue;
            };
            match &ask.check {
                Some(c) if c.running => {}
                // It ended otherwise meanwhile: whoever sent that has told of
                // it, or `tell_elsewhere` does.
                Some(_) if !ask.is_open() && !is_done(&ask) => {
                    self.checking.remove(&key);
                }
                Some(c) if c.ok || !ask.is_open() => {
                    self.checking.remove(&key);
                    self.toast(format!("Done · {} · {}", ask.title, c.summary), cx);
                    self.tell(d, &ask, cx);
                }
                Some(c) => {
                    self.checking.remove(&key);
                    self.stays(cx);
                    self.fail(format!("The check did not pass: {}", c.summary), cx);
                }
                None => {}
            }
        }
        self.leave_when_done(cx);
    }

    // ---- Telling the agent ----

    /// Sessions of asks he answered elsewhere are being told, or wait for
    /// the node.
    pub fn tells(&self) -> bool {
        self.desks.iter().any(|desk| desk.telling)
    }

    /// Tells the sessions of desk `d`'s asks that its desk keeps to be told: he
    /// answered in a chat, on the browser page or in an app that ended since.
    /// The desk gives each to one app at a time. One is taken only when its
    /// session runs on this node: until then it stays with the desk, for the
    /// app that can tell it. While the node does not say what runs, or another
    /// app is telling one, it is asked again. One that may have been told is
    /// offered to him, and never told again by itself.
    pub(crate) fn tell_elsewhere(&mut self, d: usize, cx: &mut Context<Self>) {
        if !self.config.tell_session || !self.desks[d].shown {
            return;
        }
        if self.desks[d].telling {
            // What was answered since may be missing from what is told now.
            self.desks[d].tell_again = true;
            return;
        }
        self.desks[d].telling = true;
        cx.spawn(async move |this, cx| {
            let mut tries = Tries::default();
            loop {
                let starts = this.update(cx, |app, _| {
                    app.desks[d].tell_again = false;
                    (app.desks[d].place.url.clone(), app.config.node())
                });
                let Ok((base, node)) = starts else { return };
                if Self::tell_untold(&this, d, base, node, &mut tries, cx).await {
                    let while_away = Duration::from_millis(tokens::TELL_AGAIN_MS);
                    cx.background_executor().timer(while_away).await;
                    tries.waited += 1;
                    let _ = this.update(cx, |app, _| app.desks[d].tell_again = true);
                }
                let goes_on = this.update(cx, |app, cx| {
                    let tells = app.config.tell_session && app.desks[d].shown;
                    let again = tells && app.desks[d].tell_again;
                    app.desks[d].telling = again;
                    if !again {
                        app.end_silence(d, cx);
                    }
                    again
                });
                if !matches!(goes_on, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Tells what there is to tell now; whether some of it waits for the desk,
    /// or for the node, which he hears of after some `tries`.
    async fn tell_untold(
        this: &gpui::WeakEntity<Self>,
        d: usize,
        base: String,
        node: String,
        tries: &mut Tries,
        cx: &mut gpui::AsyncApp,
    ) -> bool {
        // That a desk is away its list says. Nothing else asks this one again
        // before its next change.
        let Ok((untold, discussions)) = desk::off(desk::untold(base.clone())).await else {
            return true;
        };
        let left = this.update(cx, |app, cx| {
            app.forget_told(&base, &untold, cx);
            let kept = untold
                .iter()
                .map(|it| ((it.id.clone(), it.round), it.telling));
            app.desks[d].untold = kept.collect();
            cx.notify();
            let is_here = |it: &desk::Untold| {
                let at = (base.clone(), it.id.clone(), it.round);
                app.telling_now.contains(&at)
            };
            untold.into_iter().filter(|it| !is_here(it)).collect()
        });
        let Ok::<Vec<desk::Untold>, _>(untold) = left else {
            return false;
        };
        let (held, untold): (Vec<_>, Vec<_>) =
            (untold.into_iter()).partition(|it| it.telling == desk::Telling::Held);
        // Its app may end before it says what came of it.
        let is_held = !held.is_empty();
        if untold.is_empty() && discussions.is_empty() {
            return is_held;
        }
        let live = match desk::off(desk::live(node.clone())).await {
            Ok(live) => live,
            Err(e) => {
                tries.failed += 1;
                if tries.failed >= tokens::TELL_TRIES {
                    let _ = this.update(cx, |app, cx| app.say_silence(d, &untold, &e, cx));
                }
                return true;
            }
        };
        tries.partial = if live.is_partial {
            tries.partial + 1
        } else {
            0
        };
        let (mut waits, mut offers) = (is_held, vec![]);
        for it in discussions {
            waits |= Self::tell_thinking(this, &base, &node, it, &live, cx).await;
        }
        for it in untold {
            let Some(asker) = live.asker(&it.session, it.tmux.as_ref()) else {
                waits |= live.is_partial;
                if !live.is_partial || tries.partial >= tokens::TELL_TRIES {
                    offers.push(it);
                }
                continue;
            };
            if !asker.runs_agent || it.telling == desk::Telling::Unsure {
                offers.push(it);
                continue;
            }
            // It is told once what it asks him itself is answered.
            if asker.asks {
                waits = true;
                continue;
            }
            let got = desk::off(desk::ask(base.clone(), it.id.clone())).await;
            // A later round, or none: the desk keeps nothing to tell of it.
            let Some(ask) = got.ok().filter(|ask| ask.round == it.round) else {
                waits = true;
                continue;
            };
            let to = Some(asker.clone());
            let _ = this.update(cx, |app, cx| {
                // On its way to another session, what comes of that says more: this
                // list may still have an agent that has just quit.
                if app.config.tell_session && !app.handing.contains(&(d, ask.id.clone())) {
                    app.tell_to(d, &ask, to, vec![], None, cx);
                }
            });
        }
        let mut failed = None;
        for it in offers {
            // The app that sent it may have the session on its own node, and
            // wait to tell it.
            let is_strange = this.update(cx, |app, _| {
                let at: DraftKey = (base.clone(), it.id.clone(), it.round);
                let ask = app.ask(&(d, it.id.clone()));
                it.telling == desk::Telling::Free
                    && !app.answered_here.contains(&at)
                    && ask.is_some_and(|ask| ask.answer.is_some() && !is_elsewhere(ask))
            });
            if is_strange.unwrap_or_default() {
                let since = *tries.strange.entry(it.id.clone()).or_insert(tries.waited);
                if tries.waited - since < tokens::TELL_TRIES {
                    waits = true;
                    continue;
                }
            }
            if let Err(e) = Self::offer_untold(this, d, &it, node.clone(), cx).await {
                failed = Some((it, e));
                break;
            }
        }
        let Some((it, e)) = failed else {
            tries.failed = 0;
            let _ = this.update(cx, |app, cx| app.end_silence(d, cx));
            return waits;
        };
        tries.failed += 1;
        if tries.failed >= tokens::TELL_TRIES {
            let _ = this.update(cx, |app, cx| app.say_silence(d, &[it], &e, cx));
        }
        true
    }

    /// The session to be told of his answer to `it` does not run on this node,
    /// or may have been told: where the answer can go instead, or to tell it
    /// again, is offered when he is here, one at a time, until he takes the
    /// offer or closes it. The desk keeps the telling meanwhile. Fails when the
    /// node does not say where it can go.
    async fn offer_untold(
        this: &gpui::WeakEntity<Self>,
        d: usize,
        it: &desk::Untold,
        node: String,
        cx: &mut gpui::AsyncApp,
    ) -> Result<(), Error> {
        let key: Key = (d, it.id.clone());
        let answered = this.update(cx, |app, cx| {
            let at: DraftKey = (app.desks[d].place.url.clone(), it.id.clone(), it.round);
            let ask = (app.ask(&key)).filter(|ask| ask.round == it.round && !ask.is_open());
            let ask = ask.cloned()?;
            (!app.behind && app.may_offer_or_waits(&key, &at, cx)).then_some((at, ask))
        });
        let Ok(Some((at, ask))) = answered else {
            return Ok(());
        };
        let (live, projects, agents) = desk::off(Self::where_to(node, &[])).await?;
        let _ = this.update(cx, |app, cx| {
            let asker = live.asker(&ask.session, ask.tmux.as_ref());
            let runs = asker.is_some_and(|it| it.runs_agent);
            let is_unsure = it.telling == desk::Telling::Unsure;
            let why = match it.why.is_empty() {
                true => "the Desk that was telling it ended before it heard whether it arrived",
                false => &it.why,
            };
            let doubt = Doubt {
                why: why.to_owned(),
                claim: it.claim.clone(),
                is_said: true,
            };
            if !app.may_offer_or_waits(&key, &at, cx) {
                return;
            }
            if !runs {
                let doubt = is_unsure.then_some(doubt);
                app.offer(d, &ask, &(live, projects, agents), doubt, cx);
            } else if is_unsure {
                let to = asker.cloned();
                app.offer_again(d, &ask, to, "may not have been told", doubt, cx);
            }
        });
        Ok(())
    }

    /// Whether the session of his answered `ask` on desk `d` has heard: said
    /// while this app is to tell it, until it has.
    pub(crate) fn untold(&self, d: usize, ask: &Ask) -> Option<desk::Telling> {
        let is_said = self.config.tell_session && !ask.is_open();
        let kept = self.desks[d].untold.get(&(ask.id.clone(), ask.round));
        kept.copied().filter(|_| is_said)
    }

    /// He asks for `key`'s answer to be told, whatever offer for it he closed:
    /// its session is told if it runs, and else he is offered what can be done.
    pub fn tell_now(&mut self, key: Key, cx: &mut Context<Self>) {
        let Some(round) = self.ask(&key).map(|ask| ask.round) else {
            return;
        };
        let (d, id) = key;
        let base = self.desks[d].place.url.clone();
        if (self.config.aside).remove(&desk::aside_line(&base, &id, round)) {
            self.keep_config(cx);
        }
        let at: DraftKey = (base.clone(), id.clone(), round);
        if self.telling_now.contains(&at) {
            return self.toast(format!("{id} · its session is told once it can be"), cx);
        }
        // Another offer that stands gives way, and is made again after this one.
        self.wanted = Some(at);
        self.withdraw_offer(|_| true, cx);
        let node = self.config.node();
        cx.spawn(async move |this, cx| {
            let (at, there) = (base.clone(), node.clone());
            let read = desk::off(async move {
                let (untold, _) = desk::untold(at).await?;
                Ok::<_, Error>((untold, desk::live(there).await?))
            });
            let found = match read.await {
                Ok((untold, live)) => {
                    let it = untold
                        .into_iter()
                        .find(|it| it.id == id && it.round == round);
                    Ok(it.map(|it| (it, live)))
                }
                Err(e) => Err(e),
            };
            let done = match found {
                Ok(Some((it, _))) if it.telling == desk::Telling::Held => {
                    let _ = this.update(cx, |app, cx| {
                        app.toast(format!("{id} · being told now"), cx);
                    });
                    Ok(())
                }
                Ok(Some((it, live))) => {
                    let asker = live.asker(&it.session, it.tmux.as_ref());
                    let asker =
                        asker.filter(|asker| asker.runs_agent && it.telling == desk::Telling::Free);
                    match asker.cloned() {
                        Some(asker) => {
                            let _ = this.update(cx, |app, cx| {
                                let ask = app.ask(&(d, id.clone())).cloned();
                                if let Some(ask) = ask.filter(|ask| ask.round == round) {
                                    app.tell_to(d, &ask, Some(asker), vec![], None, cx);
                                }
                            });
                            Ok(())
                        }
                        None => Self::offer_untold(&this, d, &it, node, cx).await,
                    }
                }
                Ok(None) => {
                    let _ = this.update(cx, |app, cx| {
                        app.toast(format!("{id} · told meanwhile"), cx);
                        app.tell_elsewhere(d, cx);
                    });
                    Ok(())
                }
                Err(e) => Err(e),
            };
            let _ = this.update(cx, |app, cx| {
                app.wanted = None;
                if let Err(e) = done {
                    app.fail(format!("{id} is not told yet: {}", e.message), cx);
                }
                app.tell_all_elsewhere(cx);
            });
        })
        .detach();
    }

    /// The node has not answered for a while, and the sessions of `untold`
    /// wait for it: he hears so once, when nothing else he has to see stands.
    fn say_silence(
        &mut self,
        d: usize,
        untold: &[desk::Untold],
        why: &Error,
        cx: &mut Context<Self>,
    ) {
        let url = &self.desks[d].place.url;
        let is_aside = |it: &&desk::Untold| {
            let line = desk::aside_line(url, &it.id, it.round);
            self.config.aside.contains(&line)
        };
        let ids: Vec<&str> = (untold.iter().filter(|it| !is_aside(it)))
            .map(|it| it.id.as_str())
            .collect();
        if ids.is_empty() || self.desks[d].silence.is_some() || self.stands(cx) {
            return;
        }
        let who = match ids[..] {
            [_] => "the session that asked is",
            _ => "the sessions that asked are",
        };
        let status = Status::failure(format!(
            "{} answered, but {who} not told yet: {}. The node is asked again every minute",
            ids.join(", "),
            why.message
        ));
        self.desks[d].silence = Some(status.at);
        self.frame.update(cx, |f, cx| f.report(status, cx));
    }

    /// The sessions of desk `d`'s asks wait for the node no more.
    fn end_silence(&mut self, d: usize, cx: &mut Context<Self>) {
        if let Some(at) = self.desks[d].silence.take() {
            self.frame.update(cx, |f, cx| f.withdraw(at, cx));
        }
    }

    /// Whether a failure or an offer stands that other words would take the
    /// place of.
    fn stands(&self, cx: &App) -> bool {
        (self.frame.read(cx).status_shown())
            .is_some_and(|said| said.failure || said.action.is_some())
    }

    /// Takes back the standing offer if its answer `is` told now, or no longer
    /// to be told.
    fn withdraw_offer(&mut self, is: impl Fn(&DraftKey) -> bool, cx: &mut Context<Self>) {
        if let Some((_, said)) = self.offer.take_if(|(offered, _)| is(offered)) {
            self.frame.update(cx, |f, cx| f.withdraw(said.at, cx));
        }
    }

    /// Whether the answer `at` can be offered now: he has not put it aside, it
    /// is not on its way, and no failure or other offer would be lost to it.
    fn may_offer(&self, key: &Key, at: &DraftKey, cx: &App) -> bool {
        let line = desk::aside_line(&at.0, &at.1, at.2);
        // That the node was silent gives way to what it says now.
        let shown = self.frame.read(cx).status_shown().map(|said| said.at);
        let is_silence = shown
            .is_some_and(|at| self.desks[key.0].silence == Some(at) || self.silences.contains(&at));
        (is_silence || !self.stands(cx))
            && self.wanted.as_ref().is_none_or(|wanted| wanted == at)
            && !self.handing.contains(key)
            // What comes of that says where it can go, from newer news.
            && !self.telling_now.contains(at)
            && !self.config.aside.contains(&line)
    }

    /// Whether the answer `at` can be offered now, or else once he has read what
    /// stands ([`Self::offer_unread`]).
    fn may_offer_or_waits(&mut self, key: &Key, at: &DraftKey, cx: &App) -> bool {
        let may = self.may_offer(key, at, cx);
        self.offers_wait |= !may && self.stands(cx);
        may
    }

    /// Nothing shows: the offer that other words took the place of does again,
    /// or the next one that waited for them.
    fn offer_unread(&mut self, cx: &mut Context<Self>) {
        if !self.unread.is_empty() {
            return;
        }
        if let Some((_, offer)) = self.offer.clone() {
            self.frame.update(cx, |f, cx| f.report(offer, cx));
        } else if std::mem::take(&mut self.offers_wait) {
            self.tell_all_elsewhere(cx);
        }
    }

    /// He closed the offer for the answer `at`: it is not made again here,
    /// and the next one is.
    fn put_aside(&mut self, at: &DraftKey, cx: &mut Context<Self>) {
        self.withdraw_offer(|offered| offered == at, cx);
        (self.config.aside).insert(desk::aside_line(&at.0, &at.1, at.2));
        self.keep_config(cx);
        self.tell_all_elsewhere(cx);
    }

    /// Keeps of what he put aside, and of the offer that stands, only what the
    /// desk at `base` still has `untold`: another Desk may have told it.
    fn forget_told(&mut self, base: &str, untold: &[desk::Untold], cx: &mut Context<Self>) {
        let kept: std::collections::HashSet<String> = (untold.iter())
            .map(|it| desk::aside_line(base, &it.id, it.round))
            .collect();
        let of_desk = format!("{base} ");
        let before = self.config.aside.len();
        (self.config.aside).retain(|line| !line.starts_with(&of_desk) || kept.contains(line));
        if self.config.aside.len() != before {
            self.keep_config(cx);
        }
        let is_over =
            |at: &DraftKey| at.0 == base && !kept.contains(&desk::aside_line(&at.0, &at.1, at.2));
        self.withdraw_offer(is_over, cx);
    }

    fn tell_all_elsewhere(&mut self, cx: &mut Context<Self>) {
        for d in 0..self.desks.len() {
            self.tell_elsewhere(d, cx);
        }
    }

    /// Where an answer can go whose session is gone, or its agent. Not to those
    /// that `quit`: the node just said that they run no agent, and its list may
    /// say so a moment later.
    async fn where_to(node: String, quit: &[String]) -> Result<Whereto, Error> {
        let mut live = desk::live(node.clone()).await?;
        for it in &mut live.sessions {
            let has_quit = quit.iter().any(|quit| it.id == *quit || it.name == *quit);
            it.runs_agent &= !has_quit;
        }
        let projects = desk::projects(node.clone()).await?;
        Ok((live, projects, desk::harnesses(node).await?))
    }

    /// He answered `ask` on desk `d`: its session hears so through Ahjo
    /// Swarm, when he wants that and the ask says where it came from. A
    /// note that does not arrive is said, not hidden; when its session is
    /// gone, the failure offers where the answer can go instead.
    pub fn tell(&mut self, d: usize, ask: &Ask, cx: &mut Context<Self>) {
        let at: DraftKey = (self.desks[d].place.url.clone(), ask.id.clone(), ask.round);
        self.answered_here.insert(at);
        if self.config.tell_session && !ask.session.trim().is_empty() {
            self.tell_to(d, ask, None, vec![], None, cx);
        }
    }

    /// Tells the session `to`; without, the one the ask came from, or the one
    /// of its name. The note waits while the session asks him something itself,
    /// since its Enter would answer that, while the node does not answer, and a
    /// while for a tmux server that cannot be listed. A session whose agent has
    /// quit is as one that is gone. `quit`: see [`Self::where_to`], for the
    /// first look alone, as an agent may be started there while the note waits.
    /// `again`: he said to tell it once more, though it may have heard. Then its
    /// name is not enough, as another may bear it by now. A desk that keeps the telling is asked for it just before the note
    /// goes, and told what came of it: until then it is any app's to tell.
    fn tell_to(
        &mut self,
        d: usize,
        ask: &Ask,
        to: Option<desk::Running>,
        quit: Vec<String>,
        again: Option<Doubt>,
        cx: &mut Context<Self>,
    ) {
        let url = self.desks[d].place.url.clone();
        let at: DraftKey = (url.clone(), ask.id.clone(), ask.round);
        if !self.telling_now.insert(at.clone()) {
            return;
        }
        self.withdraw_offer(|offered| *offered == at, cx);
        let is_kept = desk::keeps_tellings(&url);
        let mut way = Way {
            kept: is_kept.then_some(url),
            again,
            config: self.config.clone(),
            to,
            quit,
        };
        let mut ask = ask.clone();
        self.note_begins();
        cx.spawn(async move |this, cx| {
            let (mut tries, mut silence, mut has_said) = (Tries::default(), None, false);
            let tried = loop {
                let Ok(node) = this.update(cx, |app, _| app.config.node()) else {
                    return;
                };
                let waits_for_list = tries.partial + 1 < tokens::TELL_TRIES;
                let tried = Self::try_tell(node, &mut ask, &way, waits_for_list).await;
                way.quit.clear();
                let until = match &tried {
                    Tried::Moved => {
                        way.to = None;
                        continue;
                    }
                    Tried::Waits(until) => {
                        tries = Tries::default();
                        *until
                    }
                    Tried::Unlisted => {
                        tries.failed = 0;
                        tries.partial += 1;
                        "the node can list all its sessions"
                    }
                    Tried::Away(why) => {
                        tries.failed += 1;
                        match why.code == desk::OLDER {
                            true => "its node is upgraded",
                            false => "the node answers",
                        }
                    }
                    Tried::DeskAway(_) => {
                        tries.failed += 1;
                        "the desk answers"
                    }
                    _ => break tried,
                };
                let _ = this.update(cx, |app, cx| {
                    match &tried {
                        Tried::Away(why) if tries.failed >= tokens::TELL_TRIES => {
                            silence = silence.or_else(|| app.say_note_waits(&ask, "node", why, cx));
                        }
                        Tried::DeskAway(why) if tries.failed >= tokens::TELL_TRIES => {
                            silence = silence.or_else(|| app.say_note_waits(&ask, "desk", why, cx));
                        }
                        Tried::Away(_) | Tried::DeskAway(_) => {}
                        _ => app.end_note_waits(silence.take(), cx),
                    }
                    if !has_said {
                        let words = format!("{} · {} is told once {until}", ask.id, ask.session);
                        app.toast(words, cx);
                    }
                });
                has_said = true;
                let while_away = Duration::from_millis(tokens::TELL_AGAIN_MS);
                cx.background_executor().timer(while_away).await;
            };
            let _ = this.update(cx, |app, cx| {
                app.end_note_waits(silence, cx);
                app.telling_now.remove(&at);
                let is_done = matches!(tried, Tried::Told | Tried::Elsewhere);
                if matches!(tried, Tried::Told) {
                    app.desks[d].untold.remove(&(ask.id.clone(), ask.round));
                    app.told(d, &ask, ask.session.clone(), cx);
                }
                app.note_ended(is_done, cx);
                // Told, it has nothing left to put aside, and the desk may be
                // asked only in a minute. Sent, it may have arrived: he has not
                // closed an offer for that, whatever he closed before.
                let is_sent = matches!(
                    tried,
                    Tried::Told | Tried::Failed { .. } | Tried::Gone(_, Some(_))
                );
                if is_sent {
                    let line = desk::aside_line(&at.0, &at.1, at.2);
                    if app.config.aside.remove(&line) {
                        app.keep_config(cx);
                    }
                }
                match tried {
                    // Another answer may have taken the place of this one, and
                    // another app may end before it has told it.
                    Tried::Told | Tried::Elsewhere if is_kept => app.tell_elsewhere(d, cx),
                    Tried::Gone(found, doubt) => {
                        let doubt = doubt.or(way.again);
                        app.offer_if_he_may(d, &ask, is_kept, cx, |app, cx| {
                            app.offer(d, &ask, &found, doubt, cx);
                        });
                    }
                    Tried::Failed {
                        why,
                        unsaid,
                        to,
                        mut doubt,
                    } => {
                        let is_told = match desk::may_have_arrived(&why) {
                            true => "may not have been told",
                            false => "was not told",
                        };
                        if let Some(e) = unsaid {
                            let and = "; and the node could not say where it went: ";
                            doubt.why.push_str(and);
                            doubt.why.push_str(&e.message);
                        }
                        app.offer_if_he_may(d, &ask, is_kept, cx, |app, cx| {
                            app.offer_again(d, &ask, to, is_told, doubt, cx);
                        });
                    }
                    _ => {}
                }
            });
        })
        .detach();
    }

    /// Makes an offer for his answer to `ask` now, unless its desk keeps the
    /// telling and he cannot be asked yet: [`Self::tell_untold`] does so then.
    fn offer_if_he_may(
        &mut self,
        d: usize,
        ask: &Ask,
        is_kept: bool,
        cx: &mut Context<Self>,
        offer: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        let at: DraftKey = (self.desks[d].place.url.clone(), ask.id.clone(), ask.round);
        if !is_kept || self.may_offer_or_waits(&(d, ask.id.clone()), &at, cx) {
            offer(self, cx);
        }
    }

    /// The session of `ask` `is_told` or not, nobody knows: he can have it told
    /// again, `to` the very session that was seen, where one was.
    fn offer_again(
        &mut self,
        d: usize,
        ask: &Ask,
        to: Option<desk::Running>,
        is_told: &str,
        doubt: Doubt,
        cx: &mut Context<Self>,
    ) {
        let (id, session) = (&ask.id, &ask.session);
        let why = &doubt.why;
        let words = format!("{id} is answered, but {session} {is_told}: {why}");
        let status = Status::failure(words);
        // The program before Ahjo Desk's server keeps nothing to tell again.
        if !desk::keeps_tellings(&self.desks[d].place.url) {
            return self.make_offer(d, ask, status, cx);
        }
        let (me, again) = (cx.weak_entity(), ask.clone());
        let status = status.action("Tell again", move |_, cx| {
            let (to, doubt) = (to.clone(), doubt.clone());
            let _ = me.update(cx, |app, cx| {
                app.tell_to(d, &again, to, vec![], Some(doubt), cx);
            });
        });
        self.make_offer(d, ask, status, cx);
    }

    /// Shows him the offer `status` for his answer to `ask`: until its desk
    /// has it told, when it keeps that, or else until he has read it.
    fn make_offer(&mut self, d: usize, ask: &Ask, status: Status, cx: &mut Context<Self>) {
        let at: DraftKey = (self.desks[d].place.url.clone(), ask.id.clone(), ask.round);
        if !desk::keeps_tellings(&at.0) {
            return self.say(status, cx);
        }
        let me = cx.weak_entity();
        let its = at.clone();
        let status = status.on_close(move |_, cx| {
            let _ = me.update(cx, |app, cx| app.put_aside(&its, cx));
        });
        self.offer = Some((at, status.clone()));
        self.frame.update(cx, |f, cx| f.report(status, cx));
    }

    /// Tells `ask`'s session through `node`, as [`Self::tell_to`] says, if it can
    /// be told now. `waits_for_list`: one that is missing from a list that is
    /// not whole is not taken for gone yet.
    async fn try_tell(node: String, ask: &mut Ask, way: &Way, waits_for_list: bool) -> Tried {
        let (to, quit) = (way.to.as_ref(), &way.quit);
        let whereto = |quit: Vec<String>| {
            let node = node.clone();
            async move {
                match desk::off(async move { Self::where_to(node, &quit).await }).await {
                    Ok(found) => Tried::Gone(found, None),
                    Err(e) => Tried::Away(e),
                }
            }
        };
        let live = match desk::off(desk::live(node.clone())).await {
            Ok(live) => live,
            Err(e) => return Tried::Away(e),
        };
        let asker = match to {
            // A tmux server started anew gives its ids out again.
            Some(to) => {
                (live.sessions.iter()).find(|it| it.id == to.id && it.created == to.created)
            }
            None => live.asker(&ask.session, ask.tmux.as_ref()),
        };
        if asker.is_none() && live.is_partial && waits_for_list {
            return Tried::Unlisted;
        }
        // An ask that says no more than its session's name goes by that; not one
        // answered elsewhere, as another Desk may have it, nor one told again,
        // as the session that may have heard is meant.
        let goes_by_name =
            ask.tmux.is_none() && to.is_none() && way.again.is_none() && !is_elsewhere(ask);
        let asked_by = (ask.session.clone(), ask.tmux.clone());
        let seen = asker.cloned();
        let session = match &seen {
            Some(now) => {
                ask.session = now.name.clone();
                if now.runs_agent && now.asks {
                    return Tried::Waits("what it asks you is answered");
                }
                now.runs_agent.then(|| now.id.clone())
            }
            // Several have its name: the node says so.
            None => {
                let has_it = goes_by_name && live.agents().contains(&ask.session);
                has_it.then(|| ask.session.clone())
            }
        };
        let Some(session) = session else {
            return whereto(quit.to_vec()).await;
        };
        let taken = match &way.kept {
            Some(desk) => {
                let again = way.again.as_ref().map(|doubt| doubt.claim.clone());
                let (desk, id) = (desk.clone(), ask.id.clone());
                match desk::off(desk::take_telling(desk, id, ask.round, again)).await {
                    Ok(Some(taken)) => Some(taken),
                    Ok(None) => return Tried::Elsewhere,
                    Err(e) => return Tried::DeskAway(e),
                }
            }
            None => None,
        };
        if let Some(taken) = &taken {
            let now = (taken.ask.session.clone(), taken.ask.tmux.clone());
            // What it is called now stays: it is what he knows it by.
            let called = std::mem::replace(ask, taken.ask.clone()).session;
            if now != asked_by {
                let error = Error::new(desk::UNLISTED, "the ask is another session's now");
                Self::end_telling(taken, Err(error)).await;
                return Tried::Moved;
            }
            ask.session = called;
        }
        let note = desk::note(&way.config, ask);
        let created = seen.as_ref().map_or(0, |it| it.created);
        let once = desk::once(ask, &session, created, &note);
        let sent = desk::tell(node.clone(), session.clone(), note, Some(once));
        let sent = desk::off(sent).await;
        let stood = match &taken {
            Some(taken) => Self::end_telling(taken, sent.clone()).await,
            None => true,
        };
        let error = match sent {
            Ok(()) => return Tried::Told,
            // What failed is not to be told any more: what is now, the desk says.
            Err(_) if !stood => return Tried::Elsewhere,
            Err(e) if e.code == desk::TAKES_NOTHING => {
                return Tried::Waits("it takes words again");
            }
            // Its agent quit since the list was read.
            Err(e) if e.code == desk::NO_AGENT => {
                return whereto([&quit[..], &[session]].concat()).await;
            }
            Err(e) if desk::is_unsent(&e) => return Tried::Away(e),
            Err(e) => e,
        };
        // Gone, or there and not reached: only the node can say.
        // An agent that quit with the note in its composer, unsent, may be in
        // the list for a moment still.
        let lag = match error.code == desk::NOT_SUBMITTED {
            true => tokens::LIST_LAG_MS,
            false => 0,
        };
        let looked = desk::off(async move {
            tokio::time::sleep(Duration::from_millis(lag)).await;
            let live = desk::live(node.clone()).await?;
            let is_it = |it: &desk::Running| it.id == session || it.name == session;
            if (live.sessions.iter()).any(|it| it.runs_agent && is_it(it)) {
                return Ok(None);
            }
            Self::where_to(node, &[]).await.map(Some)
        });
        let doubt = Doubt {
            why: error.message.clone(),
            claim: taken.map(|taken| taken.claim).unwrap_or_default(),
            is_said: desk::may_have_arrived(&error),
        };
        let unsaid = match looked.await {
            Ok(Some(found)) => return Tried::Gone(found, Some(doubt)),
            Ok(None) => None,
            Err(e) => Some(e),
        };
        Tried::Failed {
            why: error,
            unsaid,
            to: seen,
            doubt,
        }
    }

    /// Says to the desk how a telling that was `taken` `ended`: see
    /// [`desk::Taken::end`].
    async fn end_telling(taken: &desk::Taken, ended: Result<(), Error>) -> bool {
        let taken = taken.clone();
        let stood = desk::off(async move { Ok(taken.end(&ended).await) });
        stood.await.unwrap_or(true)
    }

    /// The node, or the desk, `who`, has not answered for a while, and the note
    /// of `ask` waits for it: he hears so once, when nothing else he has to see
    /// stands. When it was said.
    fn say_note_waits(
        &mut self,
        ask: &Ask,
        who: &str,
        why: &Error,
        cx: &mut Context<Self>,
    ) -> Option<SystemTime> {
        if self.stands(cx) {
            return None;
        }
        let status = Status::failure(format!(
            "{} is answered, but {} is not told yet: {}. The {who} is asked again every minute",
            ask.id, ask.session, why.message
        ));
        let at = status.at;
        self.silences.push(at);
        self.frame.update(cx, |f, cx| f.report(status, cx));
        Some(at)
    }

    /// The node answers again, as was said `at` that it did not.
    fn end_note_waits(&mut self, at: Option<SystemTime>, cx: &mut Context<Self>) {
        if let Some(at) = at {
            self.silences.retain(|said| *said != at);
            self.frame.update(cx, |f, cx| f.withdraw(at, cx));
        }
    }

    /// Says that an answer did not reach its session. Several stand one after
    /// the other, each until he closes it or takes its action: other words
    /// that take its place only put it off.
    pub(crate) fn say(&mut self, mut status: Status, cx: &mut Context<Self>) {
        let at = status.at;
        let me = cx.weak_entity();
        let offers = [&mut status.action, &mut status.other];
        for (_, run) in offers.into_iter().flatten() {
            let (me, does) = (me.clone(), run.clone());
            *run = Rc::new(move |window, cx| {
                let _ = me.update(cx, |app, cx| app.has_read(at, cx));
                does(window, cx);
            });
        }
        self.unread.push_back(status.on_close(move |_, cx| {
            let _ = me.update(cx, |app, cx| {
                app.has_read(at, cx);
                // An offer may have waited behind it.
                if app.unread.is_empty() {
                    app.tell_all_elsewhere(cx);
                }
            });
        }));
        self.say_unread(cx);
    }

    /// He has read what was said `at`.
    fn has_read(&mut self, at: SystemTime, cx: &mut Context<Self>) {
        self.unread.retain(|said| said.at != at);
        self.frame.update(cx, |f, cx| f.withdraw(at, cx));
    }

    /// Shows the first of what he has not read, unless one of it shows.
    fn say_unread(&mut self, cx: &mut Context<Self>) {
        let shown = self.frame.read(cx).status_shown().map(|said| said.at);
        if self.unread.iter().any(|said| Some(said.at) == shown) {
            return;
        }
        if let Some(first) = self.unread.front().cloned() {
            self.frame.update(cx, |f, cx| f.report(first, cx));
        }
    }

    /// `ask`'s session is not among the node's `live` ones, or its agent has
    /// quit: the failure offers to send his answer to the live session that
    /// works on the ask's project's asks, or else to start one in the
    /// project's folder. One session per project: a live owner is offered first.
    /// `doubt`: it may have been told all the same.
    fn offer(
        &mut self,
        d: usize,
        ask: &Ask,
        whereto: &Whereto,
        doubt: Option<Doubt>,
        cx: &mut Context<Self>,
    ) {
        let mut status = self.offered(d, ask, whereto, doubt.clone(), cx);
        if let Some(doubt) = doubt.filter(|doubt| doubt.is_said) {
            let words = format!(". The note may have arrived all the same: {}", doubt.why);
            status.text.push_str(&words);
        }
        self.make_offer(d, ask, status, cx);
    }

    fn offered(
        &self,
        d: usize,
        ask: &Ask,
        (live, projects, agents): &Whereto,
        doubt: Option<Doubt>,
        cx: &mut Context<Self>,
    ) -> Status {
        let gone = ask.session.clone();
        let asker = live.asker(&gone, ask.tmux.as_ref());
        let via = ask.answer.as_ref().and_then(|answer| answer.via.as_ref());
        // Another has its name: the same agent brought back after a restart, or
        // one that knows nothing of the ask. Only he can say.
        let namesake = (asker.is_none().then(|| live.asker(&gone, None)).flatten())
            .filter(|it| via.is_none() || it.runs_agent);
        let asker = asker.or(namesake);
        // One answered elsewhere may have its session on another node.
        let is_away = match (via, asker) {
            (_, Some(it)) if it.runs_agent => "is another session now",
            (_, Some(_)) => "runs no agent now",
            (None, None) => "is gone",
            (Some(_), None) if live.is_partial => "is not among the sessions this node could list",
            (Some(_), None) => "is not on this node",
        };
        let said = match via {
            Some(via) => format!("{} answered on {via}, but {gone} {is_away}", ask.id),
            None => format!("{} sent, but {gone} {is_away}", ask.id),
        };
        if let Some(it) = namesake.filter(|it| it.runs_agent) {
            let words = format!("{said}. It may be the same agent, brought back after a restart");
            let (key, to) = ((d, ask.id.clone()), Handing::Owner(it.name.clone()));
            return Self::hands(Status::failure(words), key, to, doubt, cx);
        }
        let Some(project) = desk::project_of(&ask.bead, projects) else {
            let words = format!(
                "{said}, and no project on this node keeps {}: start its session by hand",
                if ask.bead.is_empty() {
                    "an issue it names"
                } else {
                    &ask.bead
                }
            );
            return Status::failure(words);
        };
        let owner = desk::owner(&self.desks[d].asks, &project.prefix, &gone, &live.agents());
        let key: Key = (d, ask.id.clone());
        let to = match &owner {
            Some(owner) => Handing::Owner(owner.clone()),
            None => match desk::agent_for(&self.config.agent, agents) {
                Ok(agent) => Handing::Start(project.clone(), agent),
                Err(why) => {
                    let words = format!(
                        "{said}, and no session works on {}'s asks; none can be started: {why}",
                        project.name
                    );
                    return Status::failure(words);
                }
            },
        };
        let words = match &to {
            Handing::Owner(owner) => {
                format!("{said}. {owner} works on {}'s asks now", project.name)
            }
            Handing::Start(project, _) => {
                format!("{said}, and no session works on {}'s asks", project.name)
            }
        };
        Self::hands(Status::failure(words), key, to, doubt, cx)
    }

    /// `status` with the button that hands his answer to `key`'s ask `to`
    /// another session. `doubt`: the one that asked may have heard it.
    fn hands(
        status: Status,
        key: Key,
        to: Handing,
        doubt: Option<Doubt>,
        cx: &mut Context<Self>,
    ) -> Status {
        let act = match &to {
            Handing::Owner(owner) => format!("Send to {owner}"),
            Handing::Start(project, agent) => format!(
                "Start a {} session in {}",
                desk::agent_name(agent),
                project.name
            ),
        };
        let me = cx.weak_entity();
        status.action(act, move |_, cx| {
            let (key, to, doubt) = (key.clone(), to.clone(), doubt.clone());
            let _ = me.update(cx, |app, cx| app.hand(key, to, doubt, cx));
        })
    }

    /// Handing his answer to `key`'s ask `to` a session failed: the same can
    /// be tried again from what says so, or the answer would be lost.
    fn hand_failed(
        &mut self,
        key: Key,
        to: Handing,
        doubt: Option<Doubt>,
        e: &Error,
        cx: &mut Context<Self>,
    ) {
        let went = match desk::may_have_arrived(e) {
            true => "may not have arrived",
            false => "went nowhere",
        };
        let words = format!("{} {went}: {}", key.1, e.message);
        let status = Self::hands(Status::failure(words), key, to, doubt, cx);
        self.say(status, cx);
    }

    /// Sends the `brief` on his answer to `ask` `to` another session, whose name
    /// it gives.
    async fn hand_to(
        node: String,
        desk: &str,
        to: Handing,
        ask: &Ask,
        brief: String,
    ) -> Result<String, Error> {
        match to {
            Handing::Owner(owner) => {
                // The offer may have stood for hours.
                let live = desk::live(node.clone()).await;
                let live = live.map_err(|e| Error::new(desk::UNLISTED, e.message))?;
                if live.is_partial && !live.sessions.iter().any(|it| it.name == owner) {
                    let words = format!("the node cannot say now whether {owner} runs");
                    return Err(Error::new(desk::UNLISTED, words));
                }
                let is_it = |it: &&desk::Running| it.name == owner && it.runs_agent;
                let Some(created) = live.sessions.iter().find(is_it).map(|it| it.created) else {
                    let words = format!("{owner} runs no agent now");
                    return Err(Error::new(desk::NO_AGENT, words));
                };
                let once = desk::once(ask, &owner, created, &brief);
                desk::tell(node, owner.clone(), brief, Some(once)).await?;
                Ok(owner)
            }
            Handing::Start(project, agent) => {
                // One start per ask and round, however often pressed.
                let once = format!("desk {desk} {} r{}", ask.id, ask.round);
                desk::launch(node, project.path, agent, brief, ask.bead.clone(), once).await
            }
        }
    }

    /// Hands his answer to `key`'s ask to another session, and ties the
    /// ask to it on its desk: the desk keeps the tie; the session is
    /// Ahjo Swarm's to start.
    fn hand(&mut self, key: Key, to: Handing, doubt: Option<Doubt>, cx: &mut Context<Self>) {
        let Some(ask) = self.ask(&key).cloned() else {
            return;
        };
        let desk = self.desks[key.0].place.clone();
        let answer = (desk.url.clone(), ask.id.clone(), ask.round);
        if self.handed.contains(&answer) || !self.handing.insert(key.clone()) {
            return;
        }
        let is_kept = desk::keeps_tellings(&answer.0);
        self.withdraw_offer(|offered| *offered == answer, cx);
        let node = self.config.node();
        let doing = match &to {
            Handing::Owner(owner) => format!("Sending {} to {owner}…", ask.id),
            Handing::Start(project, agent) => format!(
                "Starting a {} session in {} for {}…",
                desk::agent_name(agent),
                project.name,
                ask.id
            ),
        };
        let doing = Status::new(doing);
        let said = doing.at;
        self.frame.update(cx, |f, cx| f.report(doing, cx));
        cx.spawn(async move |this, cx| {
            let id = ask.id.clone();
            let base = desk.url.clone();
            // The desk keeps the telling still: it is taken first, so that nobody
            // else tells it too. He said to, whoever may have heard until then.
            let taken = match is_kept {
                true => {
                    let again = doubt.as_ref().map(|doubt| doubt.claim.clone());
                    let take = desk::take_telling(base.clone(), id.clone(), ask.round, again);
                    match desk::off(take).await {
                        Ok(Some(taken)) => Ok(Some(taken)),
                        Ok(None) => Err(None),
                        Err(e) => Err(Some(e)),
                    }
                }
                false => Ok(None),
            };
            let (taken, ask) = match taken {
                Ok(Some(taken)) => (Some(taken.clone()), Ok(taken.ask)),
                Ok(None) => (None, Ok(ask.clone())),
                Err(why) => (None, Err(why)),
            };
            let brief = this.update(cx, |app, cx| {
                match ask {
                    // A fresh session takes a brief of lines; a running one a
                    // note on one.
                    Ok(ask) => {
                        let brief = match &to {
                            Handing::Owner(_) => {
                                desk::handover_note(&app.config, &ask, &ask.session)
                            }
                            Handing::Start(..) => desk::handover(&app.config, &ask, &ask.session),
                        };
                        Some((brief, ask))
                    }
                    Err(why) => {
                        app.handing.remove(&key);
                        app.frame.update(cx, |f, cx| f.withdraw(said, cx));
                        match why {
                            Some(e) => {
                                app.stays(cx);
                                let doubt = doubt.clone();
                                app.hand_failed(key.clone(), to.clone(), doubt, &e, cx);
                            }
                            None => app.toast(
                                format!("{} · told meanwhile, or being told now", key.1),
                                cx,
                            ),
                        }
                        app.leave_when_done(cx);
                        app.tell_all_elsewhere(cx);
                        None
                    }
                }
            });
            let Ok(Some((brief, ask))) = brief else {
                return;
            };
            let (again, asked) = (to.clone(), ask.clone());
            let (sent, doubt, stood) = desk::off(async move {
                let whom = match &to {
                    Handing::Owner(owner) => owner.clone(),
                    Handing::Start(..) => "a new session".into(),
                };
                let sent = Self::hand_to(node, &desk.url, to, &ask, brief).await;
                // What the desk makes of it, which the next try goes on from.
                let ended = ended(&sent, &whom, doubt.as_ref());
                let (mut stood, mut doubt) = (true, None);
                if let Some(taken) = taken {
                    stood = taken.end(&ended).await;
                    let unsure = ended.err().filter(|e| desk::outcome(e) == desk::Outcome::Unsure);
                    doubt = unsure.map(|e| Doubt {
                        why: e.message,
                        claim: taken.claim,
                        is_said: true,
                    });
                }
                let done = match sent {
                    Ok(session) => {
                        let tied = desk::tie(base, id, session.clone()).await;
                        Ok((session, tied))
                    }
                    Err(e) => Err(e),
                };
                Ok::<_, Error>((done, doubt, stood))
            })
            .await
            .unwrap_or_else(|e| (Err(e), None, true));
            let _ = this.update(cx, |app, cx| {
                app.handing.remove(&key);
                app.frame.update(cx, |f, cx| f.withdraw(said, cx));
                if !matches!(sent, Ok((_, Ok(_)))) {
                    app.stays(cx);
                }
                app.leave_when_done(cx);
                if sent.is_ok() {
                    app.handed.insert(answer);
                }
                match sent {
                    Ok((session, Ok(now))) => {
                        if let Some(a) = app.desks[key.0].asks.iter_mut().find(|a| a.id == now.id) {
                            *a = now;
                        }
                        app.toast(format!("{} · {session} has it", key.1), cx);
                    }
                    Ok((session, Err(e))) => app.fail(
                        format!("{session} has {}, but the desk still ties it to the session that is gone: {}", key.1, e.message),
                        cx,
                    ),
                    // Another answer took its place: the desk says what is to be told.
                    Err(_) if !stood => {}
                    // As it is when its own session may have heard: from the desk's
                    // list, as nobody tells that one by itself.
                    Err(e) if e.code == desk::NO_AGENT && doubt.is_some() => {}
                    // Where it can go now is offered anew.
                    Err(e) if e.code == desk::NO_AGENT => {
                        let quit = match again {
                            Handing::Owner(owner) => vec![owner],
                            Handing::Start(..) => vec![],
                        };
                        app.tell_to(key.0, &asked, None, quit, None, cx);
                    }
                    Err(e) => app.hand_failed(key.clone(), again, doubt, &e, cx),
                }
                app.tell_all_elsewhere(cx);
                cx.notify();
            });
        })
        .detach();
    }

    // ---- Settings ----

    /// Settings stand in front of the asks.
    pub fn settings_open(&self, cx: &App) -> bool {
        self.frame.read(cx).has_open(SETTINGS)
    }

    /// Opens Settings over the window, or closes them: a layer on the
    /// frame, which Escape closes.
    pub fn toggle_settings(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.settings_open(cx) {
            self.frame.update(cx, |f, cx| f.close(SETTINGS, cx));
            return;
        }
        self.read_connections(cx);
        let app = cx.entity();
        let view = cx.new(|cx| crate::settings::SettingsLayer::new(app, cx));
        let focus = view.read(cx).focus.clone();
        let me = cx.weak_entity();
        let layer = Layer::new(SETTINGS, view)
            .cover(Cover::Window)
            .focus(focus)
            .on_dismiss(move |_, cx| {
                let _ = me.update(cx, |app, cx| app.aim(Aim::Words, cx));
            });
        self.frame
            .update(cx, |f, cx| f.open(frame::Surface::Layer(layer), cx));
        cx.notify();
    }

    /// Writes the settings a moment after a change.
    pub(crate) fn keep_config(&mut self, cx: &mut Context<Self>) {
        settings_file::save(self, cx);
    }

    /// Every version's notes this build reaches, beside `spot`.
    pub fn show_moved(&mut self, spot: Spot, window: &mut Window, cx: &mut Context<Self>) {
        let versions = self.versions.clone();
        ahjo_app_kit::widgets::what_moved::open(&self.frame, MOVED, spot, versions, window, cx);
    }

    /// Opens the theme picker beside the theme's control.
    pub fn pick_theme(&mut self, spot: Spot, window: &mut Window, cx: &mut Context<Self>) {
        let now = ahjo_app_kit::theme::Direction::from_key(&self.config.theme);
        let me = cx.weak_entity();
        theme_picker::open(
            &self.frame,
            THEME,
            spot,
            Picker::new(now, true),
            move |d, _, cx| {
                let _ = me.update(cx, |app, cx| app.set_theme(d, cx));
            },
            window,
            cx,
        );
    }

    /// Draws the whole app in theme `d` and keeps it; none, as in Ahjo
    /// Swarm.
    pub fn set_theme(&mut self, d: Option<ahjo_app_kit::theme::Direction>, cx: &mut Context<Self>) {
        self.config.theme = d.map(|d| d.key().to_string()).unwrap_or_default();
        self.draw_theme(cx);
        self.keep_config(cx);
    }

    /// Draws the whole app in the theme the settings name.
    fn draw_theme(&mut self, cx: &mut Context<Self>) {
        let d = ahjo_app_kit::theme::Direction::from_key(&self.config.theme);
        self.base = theme_picker::drawn(d);
        self.worn = None;
        cx.set_global(self.base.clone());
        self.fit_reading(cx);
        cx.refresh_windows();
    }

    /// The whole window in the world of the ask in front (`DESIGN.md`,
    /// Desk): rail, list, answer, stage frame, menus, fields. Settings
    /// stand in the theme chosen, where its picker tries the others.
    /// With no ask in front, the window wears the world every desk it
    /// shows shares (`one_world`), so an empty window for one project's
    /// desk is still that project's.
    pub fn wear_world(&mut self, cx: &mut Context<Self>) {
        let want = match (self.settings_open(cx), &self.current) {
            (true, _) => None,
            (false, Some(k)) => Some(k.0).filter(|d| self.world(*d).is_some()),
            (false, None) => self.one_world(),
        };
        if want == self.worn {
            return;
        }
        self.worn = want;
        let t = match want.and_then(|d| self.world(d)) {
            Some(w) => w.theme(&self.base),
            None => self.base.clone(),
        };
        cx.set_global(t);
        self.fit_reading(cx);
    }

    /// His words are written at the size the worn reading face reads at:
    /// Korpi's Garamond at the kit's body size read as small print.
    fn fit_reading(&mut self, cx: &mut Context<Self>) {
        let read = ahjo_app_kit::theme::theme(cx).ty.read;
        for f in [&self.words, &self.mark_note] {
            f.update(cx, |f, cx| {
                f.set_text_size(read);
                cx.notify();
            });
        }
    }

    pub fn set_order(&mut self, order: desk::Order, cx: &mut Context<Self>) {
        self.config.order = order;
        self.keep_config(cx);
        cx.notify();
    }

    /// Puts the list of asks away, or brings it back; kept.
    pub fn toggle_fold(&mut self, cx: &mut Context<Self>) {
        self.config.fold_list = !self.config.fold_list;
        self.keep_config(cx);
        cx.notify();
    }

    /// The surface alone in the window, or back beside the list and the
    /// answer.
    pub fn toggle_full(&mut self, cx: &mut Context<Self>) {
        self.full = !self.full && self.current.is_some();
        self.frame.update(cx, |f, cx| f.close_menu(cx));
        cx.notify();
    }

    /// The list's and the answer's widths in a window `wide`.
    pub fn columns(&self, wide: f32) -> (f32, f32) {
        tokens::columns(
            wide,
            !self.config.fold_list,
            self.config.list_w,
            self.config.talk_w,
        )
    }

    /// The least and most a column is dragged to in a window `wide`,
    /// leaving the surface its least beside the other column.
    pub fn column_range(&self, grip: Grip, wide: f32) -> (f32, f32) {
        let (list, talk) = self.columns(wide);
        match grip {
            Grip::List => (
                tokens::LIST_MIN,
                tokens::dragged(
                    tokens::LIST_MAX,
                    tokens::LIST_MIN,
                    tokens::LIST_MAX,
                    wide,
                    talk,
                ),
            ),
            Grip::Talk => (
                tokens::TALK_MIN,
                tokens::dragged(
                    tokens::TALK_MAX,
                    tokens::TALK_MIN,
                    tokens::TALK_MAX,
                    wide,
                    list,
                ),
            ),
        }
    }

    /// A column dragged to `width` (none: back at the share of the window
    /// it takes before he drags it); kept once let go.
    pub fn size_column(
        &mut self,
        grip: Grip,
        width: Option<f32>,
        keep: bool,
        cx: &mut Context<Self>,
    ) {
        match grip {
            Grip::List => self.config.list_w = width,
            Grip::Talk => self.config.talk_w = width,
        }
        if keep {
            self.keep_config(cx);
        }
        cx.notify();
    }

    /// His marks and words in the answer as tall as he dragged them;
    /// none puts them back at their share of the window.
    pub fn size_answer(&mut self, tall: Option<f32>, keep: bool, cx: &mut Context<Self>) {
        self.config.answer_h = tall;
        if keep {
            self.keep_config(cx);
        }
        cx.notify();
    }

    /// Question `at`'s field as tall as he dragged it; none leaves it as
    /// tall as his words.
    pub(crate) fn size_field(
        &mut self,
        at: (DraftKey, usize),
        tall: Option<f32>,
        cx: &mut Context<Self>,
    ) {
        match tall {
            Some(tall) => self.fields_dragged.insert(at, tall),
            None => self.fields_dragged.remove(&at),
        };
        cx.notify();
    }

    pub fn toggle_tell(&mut self, cx: &mut Context<Self>) {
        self.config.tell_session = !self.config.tell_session;
        self.config.told.insert(crate::connections::SWARM.into());
        self.keep_config(cx);
        self.tell_all_elsewhere(cx);
        cx.notify();
    }

    /// Enter sends, or starts a new line: his words' field is made anew,
    /// with what he had written in it.
    pub fn toggle_enter_sends(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.config.enter_sends = !self.config.enter_sends;
        self.remake_words(window, cx);
        self.keep_config(cx);
        cx.notify();
    }

    /// His words' field made anew for what Enter does now, with what he
    /// had written in it.
    pub fn remake_words(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.words_stale = false;
        let (words, subs) = Self::words_field(self.config.enter_sends, window, cx);
        self.words = words;
        self._words = subs;
        self.point_words(cx);
    }

    /// Opens the settings menu from `spot`: the desks and how they stand,
    /// the list's order, and the few things done to the whole Desk.
    pub fn open_menu(&mut self, spot: Spot, cx: &mut Context<Self>) {
        let me = cx.weak_entity();
        let act = |run: fn(&mut DeskApp, &mut Window, &mut Context<DeskApp>)| {
            let me = me.clone();
            move |window: &mut Window, cx: &mut App| {
                let _ = me.update(cx, |app, cx| run(app, window, cx));
            }
        };
        let mut rows = vec![MenuRow::note("Desks")];
        for (_, d) in self.on() {
            let row = MenuRow::note(d.name()).chord(&d.state());
            rows.push(match &d.reach {
                Reach::Failed(e) => row.hint(e.message.clone()),
                _ => row.hint(d.place.url.clone()),
            });
        }
        rows.push(MenuRow::rule());
        rows.extend(self.order_rows(cx));
        rows.push(MenuRow::rule());
        let fold = if self.config.fold_list {
            "Show the list"
        } else {
            "Put the list away"
        };
        rows.push(MenuRow::new(fold, act(|app, _, cx| app.toggle_fold(cx))).chord("Ctrl B"));
        rows.push(
            MenuRow::new(
                "Read the desks again",
                act(|app, _, cx| app.refresh_all(cx)),
            )
            .chord("R"),
        );
        rows.push(
            MenuRow::new(
                "Settings",
                act(|app, window, cx| app.toggle_settings(window, cx)),
            )
            .chord("Ctrl ,"),
        );
        self.frame
            .update(cx, |f, cx| f.menu_on(MENU, rows, spot, false, cx));
    }

    /// The settings menu is open.
    pub fn menu_open(&self, cx: &App) -> bool {
        self.frame
            .read(cx)
            .stack
            .iter()
            .any(|s| matches!(s, frame::Surface::Popup(p) if p.name().starts_with(MENU)))
    }

    /// Asks the node whether it is there, for Settings to say.
    pub fn check_node(&mut self, cx: &mut Context<Self>) {
        let node = self.config.node();
        self.node_check = None;
        cx.spawn(async move |this, cx| {
            let got = desk::off(desk::node_health(node)).await;
            let _ = this.update(cx, |app, cx| {
                app.node_check = Some(got.map(|device| match device.as_str() {
                    "" => "Reached".to_string(),
                    d => format!("Reached · {d}"),
                }));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Asks the node which projects are paused or retired, to know which
    /// desks are off unless he turned them on. A node that does not answer
    /// leaves every desk on.
    fn read_statuses(&mut self, cx: &mut Context<Self>) {
        let node = self.config.node();
        cx.spawn(async move |this, cx| {
            let got = desk::off(desk::statuses(node)).await;
            let _ = this.update(cx, |app, cx| {
                if let Err(e) = &got {
                    log::warn!("the desks' projects are not known: {}", e.message);
                }
                app.swarm_found = got.is_ok();
                app.tell_connections(cx);
                app.statuses = Some(got.unwrap_or_default());
                for d in 0..app.desks.len() {
                    app.settle(d, cx);
                }
                app.follow(cx);
            });
        })
        .detach();
    }

    /// Decides whether desk `d` is shown, once its project's status is
    /// known, and reads it when it is. His choice in Settings stands over
    /// the register's: a paused or retired project's desk is off unless he
    /// turned it on.
    fn settle(&mut self, d: usize, cx: &mut Context<Self>) {
        let desk = &self.desks[d];
        let status = match (&self.statuses, desk.place.repo.as_str()) {
            (_, "") => None,
            (None, _) => return,
            (Some(known), repo) => (known.iter())
                .find(|(path, _)| path.trim_end_matches('/') == repo.trim_end_matches('/'))
                .map(|(_, status)| status.clone()),
        };
        let chosen = self.config.shown.get(&desk.place.url).copied();
        let shown = chosen.unwrap_or(status.is_none());
        let was = desk.shown;
        let desk = &mut self.desks[d];
        desk.status = status;
        desk.shown = shown;
        if !shown && self.only == Some(d) {
            self.only = None;
        }
        if shown && (!was || matches!(desk.reach, Reach::Loading)) {
            self.refresh(d, cx);
        }
        if was && !shown {
            self.leave_when_done(cx);
        }
        cx.notify();
    }

    /// Turns desk `d` on or off, as he chose in Settings, and keeps the
    /// choice. A desk turned off is not asked anything more.
    pub fn toggle_desk(&mut self, d: usize, cx: &mut Context<Self>) {
        let on = !self.desks[d].shown;
        let url = self.desks[d].place.url.clone();
        self.config.shown.insert(url, on);
        self.keep_config(cx);
        self.desks[d].shown = on;
        if on {
            self.desks[d].reach = Reach::Loading;
            self.refresh(d, cx);
        } else {
            if self.only == Some(d) {
                self.only = None;
            }
            let listed = self.listed();
            if self.current.as_ref().is_some_and(|k| !listed.contains(k)) {
                self.chosen = false;
                self.show(listed.first().cloned(), cx);
            }
            self.leave_when_done(cx);
        }
        self.follow(cx);
        cx.notify();
    }

    /// Adds the desks the configured ones name (`/api/desks`) on the same
    /// host, so naming one desk finds the rest.
    fn discover(&mut self, cx: &mut Context<Self>) {
        let given: Vec<String> = self.desks.iter().map(|d| d.place.url.clone()).collect();
        for base in given {
            cx.spawn(async move |this, cx| {
                let got = desk::off(desk::desks(base.clone())).await;
                let Ok(found) = got else {
                    // An older desk has no list: the configured ones stand.
                    return;
                };
                let _ = this.update(cx, |app, cx| {
                    // One it was read from is a server, and spread by now.
                    if !app.desks.iter().any(|d| d.place.url == base) {
                        return;
                    }
                    let known: Vec<String> =
                        app.desks.iter().map(|d| d.place.url.clone()).collect();
                    let known: Vec<&str> = known.iter().map(String::as_str).collect();
                    for place in desk::siblings(&base, &found, &known) {
                        app.desks.push(DeskState::new(place));
                        let d = app.desks.len() - 1;
                        app.settle(d, cx);
                    }
                    app.follow(cx);
                });
            })
            .detach();
        }
    }

    pub fn open_on_web(&mut self, cx: &mut Context<Self>) {
        if let Some(k) = self.current.clone() {
            let url = format!("{}/#{}", self.desks[k.0].place.url, k.1);
            cx.open_url(&url);
        }
    }

    /// Opens the shown media (a page, a clip the app does not play) in the
    /// browser.
    pub fn open_media(&mut self, cx: &mut Context<Self>) {
        if let Some(url) = self.shown_item().and_then(|i| self.page_url(&i)) {
            cx.open_url(&url);
        }
    }

    // ---- Keys ----

    /// The window's keys. In his words or a mark's, keys type; Escape gives
    /// the keyboard to the surface, where letters pick tools and arrows
    /// step. Ctrl+Enter sends from anywhere.
    pub fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // The zoom keys size the whole app, wherever the keyboard is: the
        // picture zooms by its own keys and the wheel.
        if let Some(z) = ahjo_app_kit::zoom::from_key(&e.keystroke, window, cx) {
            cx.stop_propagation();
            return self.zoom_app(z, 1, window, cx);
        }
        let key = e.keystroke.key.as_str();
        let m = &e.keystroke.modifiers;
        if m.control && !m.alt && key == "," {
            return self.toggle_settings(window, cx);
        }
        // Settings, or a popup, stand in front of the asks: their keys
        // wait.
        if !self.frame.read(cx).stack.is_empty() {
            return;
        }
        // The rail: Ctrl+1 and on show one desk's asks alone and the same
        // key again every desk's, as Ctrl and a number picks a tab in Swarm
        // (AH73); Ctrl+0 is zoom's.
        let on: Vec<usize> = self.on().map(|(d, _)| d).collect();
        if m.control && !m.alt && !m.shift && on.len() > 1 {
            let d = key
                .parse::<usize>()
                .ok()
                .filter(|n| (1..=9).contains(n))
                .and_then(|n| on.get(n - 1).copied());
            if let Some(d) = d {
                cx.stop_propagation();
                return self.set_only(Some(d), cx);
            }
        }
        if m.control && !m.alt {
            match key {
                // The next or previous ask, wherever the keys are.
                "pagedown" => return self.step_ask(cursor::Step::By(1), cx),
                "pageup" => return self.step_ask(cursor::Step::By(-1), cx),
                "b" => return self.toggle_fold(cx),
                // A field takes back its own words first.
                "z" if !m.shift && self.outgoing.can_undo() => return self.undo_answer(cx),
                // A field keeps its own selection. A new passage clears
                // prose, so any selected conversation words are newer.
                "c" if !self.typing(window, cx) => {
                    let prose = self.prose.borrow().copied();
                    let prose = prose.or_else(|| self.written.borrow().copied());
                    if let Some(words) = prose.or_else(|| {
                        let r = self.grading.chosen.clone()?;
                        Some(self.paper()?.copy_passage(&r))
                    }) {
                        ahjo_app_kit::widgets::select::copy(words, cx);
                    }
                    return;
                }
                "enter" if !self.typing(window, cx) => {
                    if self.is_held {
                        return;
                    }
                    return self.send_or_close(cx);
                }
                "s" if !m.shift => {
                    cx.stop_propagation();
                    if self.is_held {
                        return;
                    }
                    return self.store(cx);
                }
                // Pasted anywhere, a picture goes with the answer and words
                // go into it.
                "v" if !self.typing(window, cx) && !self.read_only() => {
                    if let Some(item) = cx.read_from_clipboard() {
                        let picture = item.entries().iter().any(|e| {
                            matches!(
                                e,
                                ClipboardEntry::Image(_) | ClipboardEntry::ExternalPaths(_)
                            )
                        });
                        if picture {
                            self.paste_pictures(item, cx);
                        } else if let Some(text) = item.text() {
                            self.words.update(cx, |f, cx| {
                                let text = f.text.clone() + &text.replace("\r\n", "\n");
                                f.set(&text, false, cx);
                            });
                            self.words_changed(cx);
                            self.aim(Aim::Words, cx);
                        }
                    }
                    return;
                }
                _ => {}
            }
        }
        if key == "f11" {
            return self.toggle_full(cx);
        }
        if self.typing(window, cx) {
            if key == "escape" {
                if self.mark_note.read(cx).is_focused(window) {
                    // The mark is said; its card closes, the keys go back
                    // to the surface.
                    self.select_mark(None, false, cx);
                    self.aim(Aim::Surface, cx);
                } else {
                    self.lift_pen(cx);
                }
            }
            return;
        }
        if m.control || m.alt || m.platform {
            return;
        }
        // All the pictures in one view: the arrows move through them and
        // Enter opens the one lit, answered or not.
        if self.grid_showing() {
            if matches!(key, "left" | "right" | "up" | "down") {
                let n = self.items().len();
                if let Some(to) = cursor::grid(n, self.grid_cols.get(), self.view.item, key) {
                    self.show_item(to, cx);
                }
                return;
            }
            if key == "enter" {
                let i = self.view.item;
                return self.open_item(i, cx);
            }
        }
        let video = self.player.is_some();
        // In what he decided, the one place to type is Find.
        if key == "tab" && self.list == List::Answered && !self.config.fold_list {
            return self.aim(Aim::Find, cx);
        }
        // An answered ask is looked at, not answered again: its keys move
        // and look, nothing marks or writes.
        if self.read_only()
            && matches!(
                key,
                "p" | "b" | "a" | "d" | "n" | "delete" | "backspace" | "enter" | "tab"
            )
        {
            return;
        }
        // A passage chosen on the paper: the grader's pens.
        if self.grading.chosen.is_some() && self.paper_key(key, cx) {
            return;
        }
        let writes = self.read_only() && e.keystroke.key_char.is_some();
        match key {
            "j" => self.step_ask(cursor::Step::By(1), cx),
            "k" => self.step_ask(cursor::Step::By(-1), cx),
            "pagedown" | "pageup" | "home" | "end" => {
                // The rail's children are its asks, one each.
                let page = cursor::page_in(&self.rail, 0..self.rows().len());
                if let Some(step) = cursor::Step::of_key(key, page) {
                    self.step_ask(step, cx);
                }
            }
            "v" => self.set_tool(Tool::Look, cx),
            "p" => self.set_tool(Tool::Pin, cx),
            "b" => self.set_tool(Tool::Box, cx),
            "a" => self.set_tool(Tool::Arrow, cx),
            "d" => self.set_tool(Tool::Pen, cx),
            "n" => self.note(cx),
            "r" => self.refresh_all(cx),
            "o" => self.open_on_web(cx),
            "c" => self.toggle_side(cx),
            "f" => self.flip(cx),
            "z" => self.fit(cx),
            "0" => self.actual_size(cx),
            "=" | "+" | "-" => {
                if let Some(n) = self.natural_of_shown(cx) {
                    self.zoom_at(
                        if key == "-" {
                            1. / tokens::ZOOM_STEP
                        } else {
                            tokens::ZOOM_STEP
                        },
                        None,
                        n,
                        window,
                    );
                    cx.notify();
                }
            }
            "[" => self.step_item(-1, cx),
            "]" => self.step_item(1, cx),
            "space" if video => self.toggle_play(cx),
            // Fading, Space shows the one, then the other, wholly.
            "space" if self.view.side && self.compare_mode() == Compare::Fade => {
                self.view.fade = if self.view.fade < 0.5 { 1. } else { 0. };
                cx.notify();
            }
            "left" | "," if video => {
                self.step_frames(if m.shift { -self.fps_frames() } else { -1 }, cx)
            }
            "right" | "." if video => {
                self.step_frames(if m.shift { self.fps_frames() } else { 1 }, cx)
            }
            "left" => self.step_item(-1, cx),
            "right" => self.step_item(1, cx),
            "delete" | "backspace" => {
                if let Some(id) = self.selected.clone() {
                    self.delete_mark(&id, cx);
                }
            }
            "escape" => {
                if self.drawing.is_some() {
                    self.drawing = None;
                } else if self.tool != Tool::Look {
                    self.set_tool(Tool::Look, cx);
                } else if self.view.side {
                    self.view.side = false;
                } else if self.selected.is_some() {
                    self.select_mark(None, false, cx);
                } else if self.view.opened && self.config.pictures == desk::Pictures::All {
                    self.view.opened = false;
                } else if self.full {
                    self.full = false;
                }
                cx.notify();
            }
            // Anything else is him starting to write.
            "enter" | "tab" => self.aim(Aim::Words, cx),
            _ if writes || self.full => {}
            _ => {
                if let Some(ch) = e.keystroke.key_char.clone() {
                    self.words.update(cx, |f, cx| {
                        let text = f.text.clone() + &ch;
                        f.set(&text, false, cx);
                    });
                    self.words_changed(cx);
                    self.aim(Aim::Words, cx);
                }
            }
        }
    }

    fn typing(&self, window: &Window, cx: &App) -> bool {
        self.words.read(cx).is_focused(window)
            || self.find.read(cx).is_focused(window)
            || self.mark_note.read(cx).is_focused(window)
            || self.pen.read(cx).is_focused(window)
    }

    fn fps_frames(&self) -> i64 {
        self.player
            .as_ref()
            .map(|(_, p)| p.clip.fps.round() as i64)
            .unwrap_or(1)
            .max(1)
    }
}

impl KeepsSettings for DeskApp {
    type Value = desk::Config;

    fn settings_file(&mut self) -> &mut SettingsFile<desk::Config> {
        &mut self.config
    }

    fn settings_failed(&mut self, error: Error, cx: &mut Context<Self>) {
        self.fail(error.message, cx);
    }

    /// `desk.json` was edited outside the Desk: what it changed applies
    /// now. The desks it names are read at the next start, as `--desk`
    /// and `AHJO_DESK_DESKS` may stand in for them.
    fn settings_reloaded(&mut self, old: desk::Config, cx: &mut Context<Self>) {
        if old.theme != self.config.theme {
            self.draw_theme(cx);
        }
        if old.enter_sends != self.config.enter_sends {
            self.words_stale = true;
        }
        if old.node != self.config.node {
            let node = self.config.node.clone();
            self.node_field.update(cx, |f, cx| f.set(&node, false, cx));
            self.node_check = None;
        }
        if old.shown != self.config.shown {
            for d in 0..self.desks.len() {
                self.settle(d, cx);
            }
            self.follow(cx);
        }
        if old.agent != self.config.agent {
            let agent = self.config.agent.clone();
            self.agent_field
                .update(cx, |f, cx| f.set(&agent, false, cx));
        }
        let path = self.config.path().map(|p| p.display().to_string());
        self.toast(
            format!("Settings read again from {}", path.unwrap_or_default()),
            cx,
        );
        cx.notify();
    }
}

impl Focusable for DeskApp {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The scale that fits `natural` image pixels into a room, in device
/// pixels to an image pixel, never past [`tokens::FIT_MAX`].
pub fn fit_scale(room: Bounds<Pixels>, natural: (f32, f32), sf: f32) -> f32 {
    let pad = 2. * tokens::STAGE_PAD;
    let w = (f32::from(room.size.width) - pad).max(1.) * sf;
    let h = (f32::from(room.size.height) - pad).max(1.) * sf;
    (w / natural.0.max(1.))
        .min(h / natural.1.max(1.))
        .min(tokens::FIT_MAX)
}

/// When an ask was answered, as the desk dates it (RFC 3339, which sorts
/// as text).
/// Where a grill's own words go: on the whole round, and on its document
/// when it has one, so a word on the document as a whole has a place
/// (ahjo-oaw0).
pub fn round_hint(ask: &Ask) -> &'static str {
    if ask.doc.is_some() {
        "On the document or the whole round"
    } else {
        "On the whole round"
    }
}

fn image_format(path: &str) -> ImageFormat {
    match path
        .rsplit('.')
        .next()
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg" | "jpeg") => ImageFormat::Jpeg,
        Some("webp") => ImageFormat::Webp,
        Some("gif") => ImageFormat::Gif,
        Some("bmp") => ImageFormat::Bmp,
        Some("tif" | "tiff") => ImageFormat::Tiff,
        _ => ImageFormat::Png,
    }
}

/// A dropped file or clipboard item.
enum Pasted {
    Bytes(ImageFormat, Vec<u8>),
    File(std::path::PathBuf),
}

impl Pasted {
    /// The picture as the desk takes it: PNG, JPEG, GIF or WebP as they
    /// are, any other picture (a bitmap from a Windows screenshot) as PNG.
    fn ready(self) -> Result<(Vec<u8>, Option<String>), Error> {
        const LIMIT: u64 = 25_000_000;
        let refused = |words: String| Error::new("attachment_unready", words);
        let picture = |bytes: Vec<u8>| {
            if bytes.len() as u64 > LIMIT {
                return Err(refused("The picture exceeds 25 MB".into()));
            }
            Ok((bytes, None))
        };
        let (format, bytes) = match self {
            Pasted::Bytes(f, b) => (f, b),
            Pasted::File(path) => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                use std::io::Read;

                let read = |e| refused(format!("{name}: {e}"));
                if !path.metadata().map_err(read)?.is_file() {
                    return Err(refused(format!("{name} is not a regular file")));
                }
                let mut bytes = vec![];
                std::fs::File::open(&path)
                    .map_err(read)?
                    .take(LIMIT + 1)
                    .read_to_end(&mut bytes)
                    .map_err(read)?;
                if bytes.len() as u64 > LIMIT {
                    return Err(refused(format!("{name} exceeds 25 MB")));
                }
                let ext = path
                    .extension()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_ascii_lowercase();
                if !matches!(
                    ext.as_str(),
                    "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff"
                ) {
                    return Ok((bytes, Some(name)));
                }
                (image_format(&name), bytes)
            }
        };
        match format {
            ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::Webp => {
                picture(bytes)
            }
            ImageFormat::Svg => Err(refused("a drawing (SVG) does not go as a picture".into())),
            _ => {
                let decoded = image::load_from_memory(&bytes)
                    .map_err(|e| refused(format!("the picture does not read: {e}")))?;
                let mut png = std::io::Cursor::new(vec![]);
                decoded
                    .write_to(&mut png, image::ImageFormat::Png)
                    .map_err(|e| refused(format!("the picture does not turn to PNG: {e}")))?;
                picture(png.into_inner())
            }
        }
    }
}

async fn decode(
    cx: &mut AsyncApp,
    format: ImageFormat,
    bytes: Vec<u8>,
    svg: gpui::SvgRenderer,
) -> Option<(Arc<RenderImage>, f32, f32)> {
    cx.background_executor()
        .spawn(async move {
            let image = gpui::Image::from_bytes(format, bytes)
                .to_image_data(svg)
                .ok()?;
            let s = image.size(0);
            Some((image, s.width.0 as f32, s.height.0 as f32))
        })
        .await
}
