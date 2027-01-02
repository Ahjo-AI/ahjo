//! The page itself: its stores, the nodes' sessions and screens, and the
//! one place that decides what a frame, an act or a chord does on it. What
//! opens over it (Send, Overview, the scrollback search, Peek, the rename
//! fields) is a layer on the app's stack, drawn by [`super::surface`].

use super::launcher::Launcher;
use super::surface::{self, NameAt, Naming, Surface};
use crate::remote::Notice;
use crate::remotes::{PaneAt, Remotes};
use crate::store::launch;
use crate::store::layout::Side;
use crate::store::sessions::{self, HeldBy, Key, Lost};
use crate::store::settings::{Kept, Settings, launched_in};
use crate::store::sizing::Sizing;
use crate::store::workspace::{Arrange, LinkState, MAX_WINDOWS, TileState};
use crate::term::screen::{Grown, Screen};
use ahjo_app_kit::Host;
use ahjo_app_kit::chords::Chord;
use ahjo_app_kit::frame::Status;
use ahjo_app_kit::menu::MenuRow;
use ahjo_app_kit::page::BY_AGENT;
use ahjo_app_kit::popup::{self, Popup, Spot};
use ahjo_app_kit::settings::KnownNode;
use ahjo_app_kit::widgets::cursor;
use ahjo_app_kit::widgets::field::{self, FieldEvent, TextField};
use ahjo_app_kit::widgets::inline_edit::{InlineEdit, InlineEditEvent};
use ahjo_app_kit::{Answers, Ask, Page, Setting};
use ahjo_core::NodeId;
use ahjo_core::frame::Kinds;
use ahjo_terminals_contract::Session;
use ahjo_terminals_contract::{Launch, Outcome, SessionList, decode_down};
use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext, Bounds, Context, Entity, FocusHandle, Focusable,
    IntoElement, MouseDownEvent, Pixels, Point, Render, ScrollHandle, Task, WeakEntity, Window,
};
use parking_lot::Mutex;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::SystemTime;

/// What a menu row does.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    RenameTab(usize),
    /// Tab, and how many windows it shows.
    Windows(usize, usize),
    NewTab,
    CloseTab(usize),
    ClearTab(usize),
    /// Keeps the active tab's arrangement on a number key, asking its
    /// name.
    SaveView(u8),
    /// Lays the active tab out as the view on a number key keeps it.
    RecallView(u8),
    RenameView(u8),
    DeleteView(u8),
    /// The active tab's windows laid out afresh, or their sizes evened.
    Arrange(Arrange),
    EvenOut,
    Peek(Key),
    /// Peek offered in a menu or on the status line, where the session may be
    /// renamed and its name taken by another before it is clicked.
    PeekHeld(Key, HeldBy),
    /// A terminal's own text size goes: a window's, or Peek's.
    ResetZoom(usize),
    /// A new empty window beside window `n`, on a side.
    Split(usize, Side),
    /// Closes a window of the shown tab; its sessions run on.
    CloseWindow(usize),
    /// Starts a new session in a window: its launcher under a tag of its own.
    NewSession(usize),
    /// The new session a window was starting is not wanted.
    DropNewSession(usize),
    /// A window fills the shown tab, or gives the others their room back.
    Maximize(usize),
    /// Puts the session's folder on the clipboard.
    CopyPath(Key),
    /// Takes ended sessions' tags out of every window.
    ClearEnded(Vec<Key>),
    /// Picks these sessions in the rail, and only them.
    OpenTidy,
    /// The offer to tidy up waits until there is more.
    TidyLater,
    Send(Key),
    /// A new scheduled prompt for the session, in the panel beside it.
    Schedule(Key),
    Attach(Key, usize),
    Unassign(Key),
    Rename(Key, NameAt),
    /// Takes up a name that was refused after its field closed: the field
    /// opens on what was typed, where the session's name still shows.
    RenameAgain(Refused),
    /// The same harness again, in the session's folder (CHROTE's Copy).
    Copy(Key),
    /// The session as its menu was opened on it, whoever has the name now.
    Kill(Key, HeldBy),
    /// What shapes the agent started in the session's folder, on the
    /// Harness page.
    Sees(Key),
    /// Kills the rail's picked rows that it showed as the menu opened.
    KillPicked(Vec<(Key, HeldBy)>),
    /// Takes a session's tag out of a window of the shown tab.
    Remove(usize, Key),
    /// Puts a session's tag on screen in its window.
    ShowTag(usize, Key),
    /// A tag dragged along its window's strip onto the tag at a place.
    MoveTag(usize, Key, usize),
    Pane(usize, u32),
    WindowList(usize, Key),
    WindowPane(usize, Key, u32),
    History(usize),
    /// Makes an ended session again, under its name, in its windows.
    Restart(Key),
    /// Opens one of the places a printed path names.
    OpenPrinted(super::tiles::printed_path::Opening),
    /// Copies the whole path a printed one names, as its pane's device has it.
    CopyPrinted(PaneAt, crate::term::links::Link, gpui::Point<gpui::Pixels>),
    CopyText(String),
}

/// Makes the page's menu rows: a kit [`MenuRow`] whose click does an
/// [`Act`] on the page it was made for. The rows themselves (label, chord,
/// danger, refusal, sub-rows) are the kit's; this only binds the act.
#[derive(Clone)]
pub struct Acts(Rc<dyn Fn(Act) -> ahjo_app_kit::chords::Run>);

impl Acts {
    /// Acts done on `page`.
    pub fn on(page: WeakEntity<Terminals>) -> Self {
        Self(Rc::new(move |act| {
            let page = page.clone();
            Rc::new(move |window: &mut Window, cx: &mut App| {
                let _ = page.update(cx, |p, cx| p.act(act.clone(), window, cx));
            })
        }))
    }

    /// Acts bound by `bind`, as a test reads which act a row does.
    #[cfg(test)]
    pub fn with(bind: impl Fn(Act) -> ahjo_app_kit::chords::Run + 'static) -> Self {
        Self(Rc::new(bind))
    }

    /// A row that does `act` when picked.
    pub fn row(&self, label: impl Into<String>, act: Act) -> MenuRow {
        let mut row = MenuRow::note(label);
        row.run = Some((self.0)(act));
        row
    }
}

/// A window reading back: on the pane's live screen, with its lines grown
/// above it, or on the alternate screen a read-only copy of them.
pub struct History {
    pub pane: PaneAt,
    pub screen: Arc<Mutex<Screen>>,
    /// Where the view starts, counted from the oldest line: it stays as
    /// output arrives below (`Screen::view`).
    pub top: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum HistoryTarget {
    /// A window, or Peek at [`PEEK_SLOT`].
    Window { index: usize, line: Option<usize> },
}

/// Peek: one session over the page, used as in a window (typed into,
/// pasted, scrolled back, selected, clicked), and never sized: it shows the
/// grid the session has, at its own text size.
pub struct Peek {
    pub key: Key,
    pub pane: Option<u32>,
    /// It takes what is typed while it is on top. One that a command opened
    /// has the keyboard only once the user presses in it.
    pub has_keys: bool,
}

/// Peek's place among the windows' slots (their geometry, history, links):
/// it is a terminal as they are, after the last of them.
pub const PEEK_SLOT: usize = crate::store::workspace::MAX_WINDOWS;
/// The windows' slots and Peek's.
pub const SLOTS: usize = PEEK_SLOT + 1;

/// A terminal grid: columns, rows.
pub type Grid = (u16, u16);

/// Where each window's terminal was last painted, for the mouse.
#[derive(Clone, Copy, Default)]
pub struct Geo {
    pub body: Option<Bounds<Pixels>>,
    pub origin: Option<Point<Pixels>>,
    pub cell: Option<gpui::Size<Pixels>>,
    pub rows: usize,
    pub cols: usize,
    /// The text size it was drawn at: below its own when its grid, set
    /// elsewhere, only fits smaller.
    pub font: Option<f32>,
    pub display_offset: usize,
    /// Below a history: where the live input is docked.
    pub dock: Option<Bounds<Pixels>>,
    /// Reading back on the live screen: where its row 0 would lie, so a
    /// selection reaches the docked rows.
    pub dock_origin: Option<Point<Pixels>>,
    /// Peek zoomed past its room: the columns its view is moved right by,
    /// and the most it can be.
    pub pan: usize,
    pub pan_room: usize,
    /// Where the cursor was when the view last followed it: a pan by the
    /// wheel holds until the cursor moves.
    pub followed: Option<(usize, i32)>,
}

/// A name typed for a session and refused after its field closed, which the
/// status line offers to edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    key: Key,
    held: HeldBy,
    /// Where the name was typed.
    at: NameAt,
    name: String,
    why: String,
}

impl Refused {
    fn is_for(&self, node: &str, held: &HeldBy) -> bool {
        self.key.node == node && self.held.id == held.id
    }
}

/// A session's rename its node has yet to answer.
pub struct Renaming {
    /// The session's key as it was.
    pub key: Key,
    /// What it is known by, the same under each name.
    held: HeldBy,
    name: String,
    /// Where the name was typed.
    at: NameAt,
    /// A name typed since, asked for once this one is answered.
    next: Option<String>,
    /// A refused name whose offer this rename took the status line from, for
    /// this session or another: offered again once this one is answered.
    refused: Option<Refused>,
}

/// A launch awaiting its node's answer, including the status it started with.
pub struct PendingLaunch {
    launch: Launch,
    lands: Lands,
    /// The page that showed when it was asked for.
    over: Option<&'static str>,
    status_revision: u64,
    /// A launcher's launch: its folder joins the recent ones once it
    /// started, so a folder that failed is not offered again.
    pub remember_folder: bool,
}

/// Keys typed for a session a window's launcher has asked for, before the
/// session is there to take them (ahjo-zrjt).
pub struct TypedAhead {
    /// The tab and window it lands in.
    at: (usize, usize),
    session: Key,
    /// The launch, until the node has answered it.
    launch: Option<(String, u32)>,
    keys: launch::HeldKeys,
    /// The send that carries them to the agent, until it is answered.
    sent: Option<u32>,
    /// Where the keyboard was, for a launch that is refused.
    from: Option<FocusHandle>,
}

/// Where a session goes once its node says it started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lands {
    /// Window `w` of tab `tab`, whose launcher asked for it.
    Window { tab: usize, w: usize },
    /// Where Attach puts a session, beside the focused window: a quick
    /// shell started on this page.
    Beside,
    /// Peek, over whichever page shows: a start from another page, so the
    /// user stays where they were (desk AH138). From the start form
    /// (`form`), only while the form is still open; a quick shell's or one
    /// another page asked for (`Ask::Launch`), only while the page it was
    /// asked from still shows.
    Peek { form: bool },
    /// Nowhere: a restart or copy keeps its windows, Send pastes into its
    /// own, another page's ask only starts it.
    Stays,
}

impl Lands {
    /// The launcher that asked, which hears the answer.
    fn launcher(self) -> Option<usize> {
        match self {
            Lands::Window { w, .. } => Some(w),
            Lands::Peek { form: true } => Some(super::launcher::PEEK),
            _ => None,
        }
    }
}

/// How many launched-in folders a node keeps.
const LAUNCHED_KEPT: usize = 5;

pub struct Terminals {
    pub host: Host,
    pub me: WeakEntity<Self>,
    /// The window the page is in, where a command's answer is heard.
    pub(super) window: AnyWindowHandle,
    pub focus: FocusHandle,
    pub term_focus: FocusHandle,
    /// Peek needs its own focus while another surface is underneath it.
    pub peek_focus: FocusHandle,
    /// Keys held for sessions on their way.
    typed_ahead: Vec<TypedAhead>,
    pub fleet: Remotes,
    pub settings: Settings,
    /// The fleet as the app last saw it, by node.
    pub nodes: BTreeMap<String, KnownNode>,
    /// The page is the one shown.
    pub shown: bool,
    /// The quota at the rail's foot.
    pub quota: crate::store::quota::QuotaState,
    /// The quota row the pointer is on.
    pub(super) quota_tip: Option<super::quota::Pointed>,
    /// The diagram last shown in the window's panel, for its chip to take
    /// away again.
    pub diagram: Option<gpui::WeakEntity<super::diagram::DiagramView>>,
    /// The session that printed it, if known.
    pub diagram_of: Option<Key>,
    /// What the name field names, while it is open.
    pub naming: Option<Naming>,
    /// How many times the name field has been given something to name.
    namings: u64,
    /// Status lines said since the page last handed them to the app.
    said: Vec<Status>,
    pub geo: Rc<RefCell<[Geo; SLOTS]>>,
    /// The small pictures each window last drew, for the pointer.
    pub chips: Rc<RefCell<[Vec<super::tiles::pictures::Chip>; SLOTS]>>,
    /// Pictures the sessions named, read from their devices.
    pub pictures: crate::store::pictures::Pictures<std::sync::Arc<gpui::RenderImage>>,
    /// The grid each window's body would hold at the terminal font,
    /// as last painted: what a launch into it asks the node for (#161).
    pub launch_grids: Rc<RefCell<[Option<Grid>; MAX_WINDOWS]>>,
    /// The window a drag selection started in.
    pub(super) selecting: ahjo_app_kit::widgets::drag::Held<super::tiles::Selecting>,
    /// Lines a selection drag held outside its grid scrolls each tick, and
    /// the ticks while it does.
    pub drag_scroll: i32,
    /// The part of a line the wheel has moved window `.0` and not yet
    /// scrolled: a touchpad sends fractions.
    pub scroll_rest: (usize, f32),
    pub drag_scroll_task: Option<Task<()>>,
    pub mouse_down_in: Option<(usize, u8)>,
    /// The cell (window, column, row on screen) the pointer rests on, when
    /// a link is drawn there.
    pub link_hover: Option<(usize, usize, usize)>,
    /// What the input method composes for the focused pane, not yet sent.
    pub composing: Option<String>,
    pub histories: HashMap<usize, History>,
    /// Live screens with lines grown above them, dropped when no window
    /// reads them back any more (`tidy_histories`).
    pub grown: Vec<Arc<Mutex<Screen>>>,
    /// Grids waiting to be sent for panes this app sizes, by pane: the grid
    /// and the wait's number, so only the last wait sends.
    pub resizing: HashMap<PaneAt, ((u16, u16), u64)>,
    pub resize_seq: u64,
    /// What the windows held that only an act of the user's may size.
    pub sizing: Sizing,
    /// History requests in flight: request id → window, or Peek.
    pub history_wanted: HashMap<u32, HistoryTarget>,
    pub peek: Option<Peek>,
    /// The session Peek showed when a mouse-down outside closed it, and
    /// where: a click on that session's row, from that down, leaves Peek
    /// closed instead of opening it again.
    pub peek_left: Option<(Key, Point<Pixels>)>,
    pub launchers: Vec<Entity<Launcher>>,
    pub rail_search: Entity<TextField>,
    pub send_message: Entity<TextField>,
    /// Send's list of sessions to send to.
    pub send_finder: Entity<ahjo_app_kit::widgets::finder::Finder>,
    /// Where the To line is scrolled, with more on it than it shows.
    pub send_to_scroll: gpui::ScrollHandle,
    /// The sessions Send sends to, in the order they were chosen.
    pub send_targets: Vec<Key>,
    pub send: super::send::Draft,
    /// The drafts of the sessions Send is not open for now, each by the
    /// session it was opened for (`Draft::draft_for`).
    pub send_drafts: HashMap<Option<Key>, super::send::Kept>,
    pub send_waits: super::send::Waits,
    /// Send's area: a click in it that gives the keyboard to nothing
    /// there goes on with the draft.
    pub send_area: gpui::FocusHandle,
    pub find_query: Entity<TextField>,
    pub find_cursor: usize,
    /// The hit last opened, which Enter steps on from.
    pub find_shown: Option<usize>,
    /// A tab's or a session's name, edited where it is shown.
    pub name_edit: Entity<InlineEdit>,
    /// A view's name, in its popup.
    pub view_name: Entity<TextField>,
    pub overview_cursor: usize,
    /// Number of overview cards fitting in the last painted row.
    pub overview_columns: Rc<Cell<usize>>,
    /// The room Overview's cards were last laid out in, which sizes them.
    pub overview_room: Rc<Cell<gpui::Size<Pixels>>>,
    /// Overview's sessions in the rail's order, as last drawn: what the
    /// arrow keys and Enter count in.
    pub overview_order: Vec<Key>,
    pub overview_scroll: ScrollHandle,
    pub find_scroll: ScrollHandle,
    /// The Sessions tabs' strip, and the active tab, tab count and window
    /// width it last brought the active tab into view at.
    pub tab_scroll: ScrollHandle,
    pub tab_scrolled: Option<(usize, usize, i32)>,
    pub hover_row: Option<String>,
    /// Launches asked of a node, by node and request: the recipe, the window
    /// it goes to and that window's tab.
    pub launches: HashMap<(String, u32), PendingLaunch>,
    /// Changes whenever this page publishes a status: older async successes
    /// cannot replace a later status the user has already been shown.
    pub status_revision: u64,
    /// Kills asked of nodes, answered together (`store::selection`).
    pub kills: crate::store::selection::Kills,
    /// Rail rows picked to kill together; on this device only, never kept.
    pub pick: crate::store::selection::Pick,
    /// The tidy list while open: who sends to sessions, what is selected.
    pub tidy_list: super::tidy::TidyList,
    /// The rail's rows as last drawn, in order: what a Shift+click range
    /// and Kill N count from.
    pub rail_shown: Vec<Key>,
    /// The row Up and Down chose while the rail's filter holds words;
    /// none chosen means its first row. Enter peeks at it.
    pub rail_at: Option<Key>,
    /// The rail takes focus on a pick, to hold Delete and Escape.
    pub rail_focus: FocusHandle,
    /// Mouse changes asked of nodes, by node and request: the device's name.
    pub mice: HashMap<(String, u32), String>,
    /// Renames asked of a node, by node and request. One asked with the
    /// keyboard in the field keeps the field open until the node answers.
    pub renames: HashMap<(String, u32), Renaming>,
    /// The refused name offered last, and when it was said.
    refused: Option<(SystemTime, Refused)>,
    /// The rail's name field comes into view as it is next drawn.
    pub(super) reveal_name: Rc<Cell<bool>>,
    /// Each window of the shown tab as last laid out.
    pub tile_bounds: Rc<RefCell<[Option<Bounds<Pixels>>; MAX_WINDOWS]>>,
    /// Each window's head, which its menu hangs from when a key asks.
    pub heads: [popup::Opener; MAX_WINDOWS],
    /// The pick's anchor row in the rail, which the Delete key's menu
    /// hangs from.
    pub pick_row: popup::Opener,
    /// The window a drag is over, and where in it.
    pub drop_at: Option<(usize, super::tiles::Zone)>,
    /// What is being dragged over the windows.
    pub in_air: Option<super::tiles::Dragged>,
    /// A divider between windows being dragged.
    pub divider: ahjo_app_kit::widgets::drag::Held<super::tiles::DividerDrag>,
    /// Each group of the layout as last laid out, by its path, which a
    /// divider's drag is a share of.
    pub group_bounds: Rc<RefCell<HashMap<Vec<usize>, Bounds<Pixels>>>>,
    /// The rail's list, whose scrollbar shows where it is.
    pub rail_scroll: gpui::ScrollHandle,
    /// Where the last menu a row was picked from stood.
    pub menu_at: Spot,
    /// How many links were clicked: a printed path's answer from its
    /// device opens only if no link was clicked after it.
    pub(super) link_clicks: u64,
    /// Ended sessions being made again, until their node answers.
    pub restarting: HashSet<Key>,
    /// The wheel with Ctrl held, between its steps.
    pub zoom_wheel: ahjo_app_kit::zoom::Wheel,
    /// The agent event each session was last told seen for, by key text.
    pub seen_sent: HashMap<String, u64>,
    /// The session whose report the status line says, and when it said it.
    pub told: Option<(Key, std::time::SystemTime)>,
    /// The user pressed a key or a button on this page, or showed a
    /// session, since it last drew: he is looking at it.
    pub acted: bool,
    /// Wakes the page when the network thread fed a screen.
    _woken: Task<()>,
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl Terminals {
    pub fn new(host: Host, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut said = vec![];
        let settings = match Settings::load(&host, cx) {
            Ok(mut s) => {
                s.workspace.fold_empty();
                s
            }
            Err(e) => {
                said.push(Status::failure(format!(
                    "The Sessions settings did not read ({}): {}",
                    e.code, e.message
                )));
                Settings::default()
            }
        };
        let field = |cx: &mut Context<Self>, p: &str| cx.new(|cx| TextField::new(cx, p));
        let rail_search = field(cx, "Sessions…");
        let send_message = cx.new(|cx| {
            TextField::new(cx, "Message to send")
                .fill()
                .min_lines(2)
                .attachments()
        });
        let send_finder = cx.new(|cx| {
            ahjo_app_kit::widgets::finder::Finder::new("send-target", "", cx)
                .line(cx)
                .rows(crate::theme::size::SEND_TARGET_ROWS as usize)
        });
        let find_query = field(cx, "Search every session's output…");
        let name_edit = cx.new(|cx| InlineEdit::new("Name", window, cx));
        let view_name = field(cx, "Name");
        let weak = cx.weak_entity();
        // One per window, then the Send drawer's and the start form's.
        let launchers = (0..=super::launcher::PEEK)
            .map(|i| cx.new(|cx| Launcher::new(i, weak.clone(), host.clone(), window, cx)))
            .collect();
        let fleet = Remotes::default();
        let (wake, woken) = async_channel::bounded(1);
        host.tap(fleet.tap(wake), cx);
        let woken = cx.spawn(async move |this, cx| {
            while woken.recv().await.is_ok() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        // What the page asks of the nodes, and says, leaves as it redraws.
        // Whose words it draws is published then too, so no change of tab,
        // tile or Peek is missed.
        cx.observe_self(|p, cx| {
            p.flush(cx);
            p.publish_drawn(cx);
        })
        .detach();
        let nodes = host.known_nodes(cx);
        let quota = super::quota::kept(&host, cx);
        let mut s = Self {
            host,
            me: weak,
            window: window.window_handle(),
            focus: cx.focus_handle(),
            term_focus: cx.focus_handle(),
            typed_ahead: vec![],
            peek_focus: cx.focus_handle(),
            fleet,
            settings,
            nodes,
            shown: false,
            quota,
            quota_tip: None,
            diagram: None,
            diagram_of: None,
            send_area: cx.focus_handle(),
            naming: None,
            namings: 0,
            said,
            geo: Rc::new(RefCell::new([Geo::default(); SLOTS])),
            chips: Rc::default(),
            pictures: Default::default(),
            launch_grids: Rc::default(),
            selecting: ahjo_app_kit::widgets::drag::Held::new(cx),
            drag_scroll: 0,
            scroll_rest: (0, 0.),
            drag_scroll_task: None,
            mouse_down_in: None,
            link_hover: None,
            composing: None,
            histories: HashMap::new(),
            grown: Vec::new(),
            resizing: HashMap::new(),
            resize_seq: 0,
            sizing: Sizing::default(),
            history_wanted: HashMap::new(),
            peek: None,
            peek_left: None,
            launchers,
            rail_search,
            send_message,
            send_finder,
            send_to_scroll: gpui::ScrollHandle::new(),
            send_targets: vec![],
            send: Default::default(),
            send_drafts: HashMap::new(),
            send_waits: Default::default(),
            find_query,
            find_cursor: 0,
            find_shown: None,
            name_edit,
            view_name,
            overview_cursor: 0,
            overview_columns: Rc::new(Cell::new(1)),
            overview_room: Default::default(),
            overview_order: Vec::new(),
            overview_scroll: ScrollHandle::new(),
            find_scroll: ScrollHandle::new(),
            tab_scroll: ScrollHandle::new(),
            tab_scrolled: None,
            hover_row: None,
            launches: HashMap::new(),
            status_revision: 0,
            kills: Default::default(),
            pick: Default::default(),
            tidy_list: Default::default(),
            rail_shown: vec![],
            rail_at: None,
            rail_focus: cx.focus_handle(),
            mice: HashMap::new(),
            renames: HashMap::new(),
            refused: None,
            reveal_name: Rc::default(),
            tile_bounds: Rc::default(),
            heads: Default::default(),
            pick_row: popup::Opener::default(),
            drop_at: None,
            in_air: None,
            divider: ahjo_app_kit::widgets::drag::Held::new(cx),
            group_bounds: Default::default(),
            rail_scroll: Default::default(),
            menu_at: Spot::point(Point::default()),
            link_clicks: 0,
            restarting: HashSet::new(),
            zoom_wheel: Default::default(),
            seen_sent: HashMap::new(),
            told: None,
            acted: false,
            _woken: woken,
        };
        s.subscribe_fields(window, cx);
        // Nodes the app already reaches were opened before the page was made.
        for n in s.host.nodes(cx) {
            if let Some(state) = s.host.link(&n.id, cx) {
                s.link_changed(&n.id, Some(state), window, cx);
            }
        }
        // The rail is this page's section of the side panel, on every page.
        let page = cx.entity();
        let rail = cx.new(|cx| super::rail::Rail::new(&page, cx));
        s.host
            .lend_side(rail.into(), ahjo_app_kit::hub::SideOn::EveryPage, cx);
        s.publish_drawn(cx);
        s
    }

    fn subscribe_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.subscribe_in(
            &self.rail_search.clone(),
            window,
            |s, _, ev, window, cx| match ev {
                FieldEvent::Changed => {
                    s.rail_at = None;
                    cx.notify();
                }
                FieldEvent::Up | FieldEvent::Down => {
                    let step = cursor::Step::By(if matches!(ev, FieldEvent::Up) { -1 } else { 1 });
                    let at = s.rail_chosen();
                    s.rail_at = cursor::step(&s.rail_shown, at.as_ref(), step);
                    cx.notify();
                }
                FieldEvent::Submit => {
                    // Enter on a search peeks at the row it chose, as drawn.
                    if let Some(k) = s.rail_chosen() {
                        // The words found the session; the list comes back
                        // whole for the next look.
                        s.clear_rail_search(cx);
                        s.open_peek(k, window, cx);
                    }
                }
                _ => {}
            },
        )
        .detach();
        cx.subscribe_in(
            &self.send_message.clone(),
            window,
            |s, _, ev, window, cx| match ev {
                FieldEvent::Submit => s.send_now(true, window, cx),
                FieldEvent::SubmitAlt => s.send_now(false, window, cx),
                // Tab goes to the sessions it is sent to, and back.
                FieldEvent::Tab | FieldEvent::TabBack => s.send_to_line(window, cx),
                FieldEvent::Changed => cx.notify(),
                _ => {}
            },
        )
        .detach();
        cx.subscribe_in(
            &self.send_message.clone(),
            window,
            |s, _, ev: &field::AttachmentEvent, _, cx| {
                s.send_clipboard(ev.0.clone(), cx);
            },
        )
        .detach();
        let line = self.send_finder.read(cx).query.focus_handle(cx);
        // After the frame that says so, which would not draw the change.
        cx.on_blur(&line, window, |_, window, cx| {
            cx.defer_in(window, |s, window, cx| s.send_line_left(window, cx))
        })
        .detach();
        cx.subscribe_in(
            &self.send_finder.clone(),
            window,
            |s, _, ev: &ahjo_app_kit::widgets::finder::FinderEvent, window, cx| {
                s.send_finder_event(ev, window, cx);
            },
        )
        .detach();
        cx.subscribe_in(&self.find_query.clone(), window, |s, _, ev, window, cx| {
            let n = s.fleet.found().map_or(0, |(m, _)| m.len());
            match ev {
                FieldEvent::Changed => {
                    let q = s.find_query.read(cx).text.clone();
                    s.find_cursor = 0;
                    s.find_shown = None;
                    s.fleet.search(&q);
                }
                FieldEvent::Up => s.find_cursor = s.find_cursor.saturating_sub(1),
                FieldEvent::Down => s.find_cursor = (s.find_cursor + 1).min(n.saturating_sub(1)),
                FieldEvent::Submit => s.step_match(true, window, cx),
                _ => {}
            }
            cx.notify();
        })
        .detach();
        cx.subscribe_in(&self.view_name.clone(), window, |s, _, ev, _, cx| {
            if !matches!(ev, FieldEvent::Submit) {
                return;
            }
            let Some(Naming::View { popup, key, rename }) = s.naming.clone() else {
                return;
            };
            let name = s.view_name.read(cx).text.clone();
            s.naming = None;
            s.host.close_popup(popup, cx);
            if rename {
                s.settings.workspace.rename_view(key, &name);
                s.save(cx);
                cx.notify();
            } else {
                s.keep_view(key, Some(&name), cx);
            }
        })
        .detach();
        cx.subscribe_in(
            &self.name_edit.clone(),
            window,
            |s, edit, ev, window, cx| {
                let naming = match s.naming {
                    Some(Naming::Tab(_) | Naming::Session(..)) => s.naming.take(),
                    _ => None,
                };
                match (naming, ev) {
                    (Some(Naming::Tab(i)), InlineEditEvent::Committed(name)) => {
                        s.settings.workspace.rename_tab(i, name);
                        s.close(surface::RENAME_TAB, cx);
                        s.save(cx);
                    }
                    (Some(Naming::Session(k, at, held)), InlineEditEvent::Committed(name)) => {
                        let is_left = !edit.focus_handle(cx).is_focused(window);
                        let is_settled = !s.rename_session(&k, &held, at, name.trim(), is_left, cx);
                        // Refused, by the app or later by the node, the name is
                        // still there to change. Left by the keyboard, a field
                        // still open would take the next Escape from what has
                        // the keyboard now: the status line offers it again.
                        if !is_settled && !is_left {
                            s.naming = Some(Naming::Session(k, at, held));
                            edit.update(cx, |e, cx| e.resume(cx));
                            return cx.notify();
                        }
                        s.close(surface::RENAME_SESSION, cx);
                    }
                    (Some(Naming::Tab(_)), InlineEditEvent::Reverted) => {
                        s.close(surface::RENAME_TAB, cx);
                    }
                    (Some(Naming::Session(..)), InlineEditEvent::Reverted) => {
                        s.close(surface::RENAME_SESSION, cx);
                    }
                    _ => {}
                }
                cx.notify();
            },
        )
        .detach();
    }

    // ---- the nodes ----

    /// Hands the app what the page asked of the nodes and said since.
    pub fn flush(&mut self, cx: &mut Context<Self>) {
        for (node, action) in self.fleet.actions() {
            self.call_action(node, action, cx);
        }
        for (node, frames) in self.fleet.outbox() {
            let node = NodeId(node);
            for frame in frames {
                self.host.send(&node, frame, cx);
            }
        }
        for status in std::mem::take(&mut self.said) {
            self.host.report(status, cx);
        }
    }

    /// The link to `node` changed; `None` when the app no longer follows it.
    pub fn link_changed(
        &mut self,
        node: &NodeId,
        state: Option<LinkState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let first = self.host.here(cx).map(|n| n.0);
        // Another may be the first now, whose quota this is.
        if state.is_none() {
            self.read_quota(true, cx);
        }
        if state == Some(LinkState::Open) {
            self.finds_sessions(|key| key.node == node.as_str(), cx);
            // A look told while the link was down may not have arrived.
            self.seen_sent.clear();
            // The quota is read once its node answers.
            if self.host.first(cx).as_ref() == Some(node) {
                self.read_quota(true, cx);
            }
        }
        self.know_nodes(cx);
        for n in self.fleet.link(node.as_str(), state, first.as_deref()) {
            self.notice(node.as_str(), n, window, cx);
        }
        self.after_news(cx);
    }

    /// The windows' sessions of which `these` is true are there without an
    /// act of the user's now: they keep their size until there is one.
    fn finds_sessions(&mut self, these: impl Fn(&Key) -> bool, cx: &Context<Self>) {
        let ws = &self.settings.workspace;
        let in_view: Vec<&Key> = (ws.windows().iter())
            .filter_map(|window| Some(&window.shown()?.key))
            .collect();
        let held = (ws.tabs.iter().flat_map(|tab| &tab.windows)).flat_map(|w| &w.sessions);
        let keys = held.map(|binding| &binding.key).filter(|key| these(key));
        let keys = keys.map(|key| (key.clone(), in_view.contains(&key)));
        self.sizing.found(keys, self.host.acts(cx));
    }

    /// The user clicks or types in the session of pane `at`, in a window:
    /// it takes the window's size, back from another client that sized it
    /// since too. Nothing else does: not the pointer passing, not the wheel,
    /// and not typing in Peek.
    pub(super) fn uses_session(&mut self, at: &PaneAt, cx: &mut Context<Self>) {
        self.fleet.retake(&at.node, at.pane);
        let session = self
            .fleet
            .get(&at.node)
            .and_then(|c| c.session_of_pane(at.pane));
        if session
            .map(Key::of)
            .is_some_and(|key| self.sizing.used(&key))
        {
            cx.notify();
        }
    }

    /// A frame of the terminals' kinds from `node`.
    pub fn frame_from(
        &mut self,
        node: &NodeId,
        kind: u8,
        body: &[u8],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(down) = decode_down(kind, body) else {
            log::warn!("a terminals frame of kind {kind:#04x} from {node} did not read");
            return;
        };
        for n in self.fleet.frame(node.as_str(), down) {
            self.notice(node.as_str(), n, window, cx);
        }
        self.after_news(cx);
    }

    /// What follows anything a node said: its sessions remembered, a
    /// launched session's message delivered, and the panes watched.
    pub(super) fn after_news(&mut self, cx: &mut Context<Self>) {
        self.remember_sessions(cx);
        self.send_waited(cx);
        self.type_held(cx);
        self.sync(cx);
        cx.notify();
    }

    /// Tells other pages the sessions as now heard ([`SessionList`]).
    pub(super) fn publish_sessions(&mut self, cx: &mut Context<Self>) {
        let list = SessionList {
            sessions: self.fleet.all.clone(),
            focused: self
                .focused_key()
                .map(|k| ahjo_terminals_contract::FocusedSession {
                    node: k.node,
                    user: k.user,
                    name: k.name,
                }),
        };
        if let Err(e) = self.host.publish(list, cx) {
            self.report(&e.message, true, None);
        }
    }

    /// Takes the nodes as the settings hold them now: read as it draws too,
    /// since one renamed in Settings sends no news of it.
    pub(super) fn know_nodes(&mut self, cx: &App) {
        self.nodes = self.host.known_nodes(cx);
    }

    /// What a node the app remembers is called on screen.
    pub fn node_called(&self, node: &str) -> Option<String> {
        (self.nodes.contains_key(node)).then(|| ahjo_app_kit::settings::label(&self.nodes, node))
    }

    /// Where a node is, as it said last.
    pub fn where_is(&self, node: &str) -> Option<KnownNode> {
        self.nodes.get(node).cloned()
    }

    /// When a node that does not answer now was last heard, as a clock
    /// time; `None` while it answers or if it never went.
    pub fn away_since(&self, node: &str) -> Option<String> {
        if self
            .fleet
            .get(node)
            .is_some_and(|c| c.state == LinkState::Open)
        {
            return None;
        }
        self.nodes.get(node)?.seen.map(ahjo_app_kit::clock::hhmm)
    }

    /// Keeps each node's session names, so an away device keeps its rows
    /// and windows, named, until it answers again; nodes the app no longer
    /// knows go.
    fn remember_sessions(&mut self, cx: &mut Context<Self>) {
        let kept = &mut self.settings.kept;
        let before = kept.clone();
        for c in self.fleet.clients().iter().filter(|c| c.known) {
            let list = c
                .sessions
                .iter()
                .map(|s| Kept {
                    name: s.name.clone(),
                    user: s.user.clone().unwrap_or_default(),
                })
                .collect();
            kept.insert(c.node.clone(), list);
        }
        if !self.nodes.is_empty() {
            kept.retain(|n, _| self.nodes.contains_key(n));
        }
        let changed = *kept != before;
        let before_restarts = self.settings.restarts.clone();
        for session in &self.fleet.all {
            let key = Key::of(session).text();
            let record = self.settings.restarts.entry(key).or_default();
            if record.id != session.id {
                *record = crate::store::settings::Restart {
                    id: session.id.clone(),
                    ..Default::default()
                };
            }
            if record.harness.is_none()
                && let Some(cwd) = &session.cwd
                && !cwd.is_empty()
            {
                record.folder.clone_from(cwd);
            }
        }
        if changed || self.settings.restarts != before_restarts {
            self.save(cx);
        }
    }

    pub(super) fn notice(
        &mut self,
        node: &str,
        n: Notice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match n {
            Notice::Reported(list) => self.reported(list, window, cx),
            Notice::Waiting(names) => {
                let text = match names.as_slice() {
                    [one] => format!("{one} is waiting"),
                    many => format!("{} sessions are waiting", many.len()),
                };
                self.report(&text, false, None);
            }
            Notice::Launched { id, answer } => {
                let session = answer.as_ref().ok().map(|s| s.session.as_str());
                self.send_launched(node, id, session, cx);
                let Some(PendingLaunch {
                    launch,
                    lands,
                    over,
                    status_revision,
                    remember_folder,
                }) = self.launches.remove(&(node.to_string(), id))
                else {
                    return;
                };
                let name = launch.name.clone();
                self.typing_answered(node, id, answer.is_ok(), window, cx);
                // A restart answered: its windows were bound all along.
                self.restarting
                    .retain(|k| !(k.node == node && k.name == name));
                match answer {
                    Ok(started) => {
                        if remember_folder {
                            let launched = self
                                .settings
                                .launched_folders
                                .entry(launched_in(node, &launch.user))
                                .or_default();
                            sessions::remember(launched, &launch.folder, LAUNCHED_KEPT);
                        }
                        let key = Key {
                            node: node.to_string(),
                            user: launch.user.clone(),
                            name: name.clone(),
                        };
                        self.settings.restarts.insert(
                            key.text(),
                            crate::store::settings::Restart {
                                id: started.session.clone(),
                                folder: started.folder.clone(),
                                harness: Some(launch.harness.clone()),
                                flags: launch.flags.clone(),
                                install_completion_hooks: launch.install_completion_hooks,
                            },
                        );
                        self.save(cx);
                        // The user it launched as: the launcher's may have
                        // changed while it waited.
                        let peeked = self.land_started(lands, over, key.clone(), window, cx);
                        let peek = (!peeked && matches!(lands, Lands::Peek { .. })).then(|| {
                            let held = HeldBy::started(started.session, name.clone());
                            ("Peek".to_string(), Act::PeekHeld(key, held))
                        });
                        match started.warning {
                            Some(warning) => {
                                self.report(&format!("Launched {name}, but {warning}"), true, peek)
                            }
                            // Whatever was said meanwhile, a session not
                            // shown is told of: this is the way to it.
                            None if peek.is_some() || self.status_revision == status_revision => {
                                self.report(&format!("Launched {name}"), false, peek)
                            }
                            None => {}
                        }
                    }
                    Err(why) => {
                        let why = if why.is_empty() {
                            "the node refused".to_string()
                        } else {
                            why
                        };
                        let why = format!("Could not launch {name}: {why}");
                        // A window's launcher says so on its problem line
                        // and keeps what was typed, to change and try again.
                        // The start form says so only while it is open.
                        let form = lands.launcher().filter(|_| {
                            lands != (Lands::Peek { form: true })
                                || self.is_open(surface::START, cx)
                        });
                        match form.and_then(|w| self.launchers.get(w)) {
                            Some(l) => l.update(cx, |l, cx| l.refused(why, cx)),
                            None => self.report(&why, true, None),
                        }
                        return;
                    }
                }
                if let Some(w) = lands.launcher()
                    && let Some(l) = self.launchers.get(w)
                {
                    l.update(cx, |l, cx| l.done(cx));
                }
            }
            Notice::Deleted { id, ok, text } => self.killed(node, id, ok, &text, cx),
            Notice::Moused { id, ok, text } => self.moused(node, id, ok, &text),
            Notice::Renamed { id, ok, text } => {
                let Some(asked) = self.renames.remove(&(node.to_string(), id)) else {
                    return;
                };
                let (old, name) = (asked.key, asked.name);
                let is_open = matches!(&self.naming, Some(Naming::Session(k, _, held))
                    if k.node == node && held.id == asked.held.id);
                // Refused, it still has its old name: nothing to ask for.
                let next = asked.next.filter(|next| ok || *next != old.name);
                let is_own = |r: &Refused| r.is_for(node, &asked.held);
                let refused = self.refused_on_show(cx).or(asked.refused);
                // Its field, open again, has the name.
                let refused = refused.filter(|r| !is_open || !is_own(r));
                let (key, said) = if ok {
                    let new = Key {
                        name: name.clone(),
                        ..old.clone()
                    };
                    // Its field stayed open for the answer, and stays for a
                    // name typed since.
                    let is_at_old =
                        matches!(&self.naming, Some(Naming::Session(k, ..)) if *k == old);
                    if is_at_old && self.name_edit.read(cx).text(cx).trim() == name {
                        self.close(surface::RENAME_SESSION, cx);
                    } else if is_open && let Some(Naming::Session(k, ..)) = &mut self.naming {
                        *k = new.clone();
                    }
                    self.settings.workspace.rename_session(&old, &name);
                    if let Some(record) = self.settings.restarts.remove(&old.text()) {
                        self.settings.restarts.insert(new.text(), record);
                    }
                    if let Some(p) = self.peek.as_mut().filter(|p| p.key == old) {
                        p.key = new.clone();
                    }
                    self.send_renamed(&old, &new);
                    self.save(cx);
                    (new, format!("Renamed {} to {name}", old.name))
                } else {
                    let said = format!("Could not rename {} to {name}: {text}", old.name);
                    (old, said)
                };
                if let Some(next) = next {
                    if ok {
                        self.report(&said, false, None);
                    }
                    self.ask_rename(key, asked.held, asked.at, next, refused, !is_open);
                } else if let Some(typed) = refused.clone().filter(is_own) {
                    let but = if ok { "but could not rename it" } else { "nor" };
                    let said = format!("{said}, {but} to {}: {}", typed.name, typed.why);
                    self.say_rename(&said, true, Some(Refused { key, ..typed }), None);
                } else {
                    let own = (!ok && !is_open).then_some(Refused {
                        key,
                        held: asked.held,
                        at: asked.at,
                        name,
                        why: text,
                    });
                    self.say_rename(&said, !ok, own, refused);
                }
            }
            Notice::Delivered { id, outcome } => {
                if !self.held_delivered(node, id, outcome, cx) {
                    self.send_delivered(id, outcome, cx);
                }
            }
            Notice::History { id, pane, text } => {
                let at = PaneAt {
                    node: node.to_string(),
                    pane,
                };
                self.history_arrived(id, at, text, cx)
            }
            Notice::HistoryLost { id } => {
                self.history_wanted.remove(&id);
            }
            Notice::ClaimRefused(why) => {
                self.report(&format!("tmux kept its size: {why}"), true, None)
            }
            Notice::InputUntaken { pane, why } => {
                let session = self.fleet.session_of_pane(node, pane);
                let name = session.map_or("The session", |s| s.name.as_str());
                self.report(&launch::untyped(why, name), true, None)
            }
        }
    }

    /// Subscriptions follow the bindings (every tab, so a tab switch shows
    /// a live screen at once) and Peek.
    pub fn sync(&mut self, cx: &mut Context<Self>) {
        let bindings = self
            .settings
            .workspace
            .tabs
            .iter()
            .flat_map(|tab| &tab.windows)
            .flat_map(|window| &window.sessions)
            .map(|binding| binding.key.clone())
            .collect();
        self.fleet.retain_ended_screens(&bindings);
        let mut panes: HashMap<String, HashSet<u32>> = HashMap::new();
        let ws = &self.settings.workspace;
        for b in ws.on_screen() {
            if let Some(s) = self.fleet.session(&b.key)
                && let Some(p) = s
                    .panes
                    .iter()
                    .find(|p| Some(p.id) == b.pane)
                    .or(s.panes.first())
            {
                panes.entry(b.key.node.clone()).or_default().insert(p.id);
            }
        }
        if let Some(p) = &mut self.peek
            && let Some(s) = sessions::find(&self.fleet.all, &p.key)
        {
            let pane = p
                .pane
                .filter(|id| s.panes.iter().any(|x| x.id == *id))
                .or(s.panes.first().map(|x| x.id));
            p.pane = pane;
            if let Some(id) = pane {
                panes.entry(p.key.node.clone()).or_default().insert(id);
            }
        }
        // Overview draws every session as it is, colours and all: their
        // screens stream while it is open, sizing nothing, as Peek's does.
        if self.host.is_open(surface::OVERVIEW, cx) {
            for s in &self.fleet.all {
                if let Some(p) = s.panes.first() {
                    panes.entry(s.node.clone()).or_default().insert(p.id);
                }
            }
        }
        // A window whose session went stops sizing it.
        self.fleet.watch(&panes);
        self.publish_sessions(cx);
        self.forget_seen_offers(cx);
    }

    // ---- reporting ----

    /// Says something on the app's status line, with a button that does
    /// `action` on this page.
    pub fn report(&mut self, text: &str, failure: bool, action: Option<(String, Act)>) {
        self.say(text, failure, action);
    }

    /// Says `text` on the status line; returns when, to take it back by.
    pub fn say(
        &mut self,
        text: &str,
        failure: bool,
        action: Option<(String, Act)>,
    ) -> std::time::SystemTime {
        self.status_revision = self.status_revision.wrapping_add(1);
        let mut status = if failure {
            Status::failure(text)
        } else {
            Status::new(text)
        };
        if let Some((label, act)) = action {
            let page = self.me.clone();
            status = status.action(label, move |window, cx| {
                let _ = page.update(cx, |p, cx| p.act(act.clone(), window, cx));
            });
        }
        let at = status.at;
        self.said.push(status);
        at
    }

    pub(super) fn track_launch(
        &mut self,
        node: &str,
        id: u32,
        launch: Launch,
        lands: Lands,
        cx: &App,
    ) {
        self.launches.insert(
            (node.to_string(), id),
            PendingLaunch {
                launch,
                lands,
                over: self.host.shown_page(cx),
                status_revision: self.status_revision,
                remember_folder: false,
            },
        );
    }

    /// The keyboard goes to the window whose launcher sent launch `id`: what
    /// is typed there is held until its session can take it.
    pub(super) fn hold_typing(
        &mut self,
        node: &str,
        id: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let launch = (node.to_string(), id);
        let Some(PendingLaunch {
            launch: asked,
            lands: Lands::Window { tab, w },
            ..
        }) = self.launches.get(&launch)
        else {
            return;
        };
        let launcher = self.fleet.get(node).and_then(|n| n.launcher.as_ref());
        let shell = launcher.is_some_and(|l| {
            (l.harnesses.iter()).any(|h| h.id == asked.harness && h.command.is_empty())
        });
        self.typed_ahead.push(TypedAhead {
            at: (*tab, *w),
            session: Key {
                node: launch.0.clone(),
                user: asked.user.clone(),
                name: asked.name.clone(),
            },
            launch: Some(launch),
            keys: launch::HeldKeys::new(shell),
            sent: None,
            from: window.focused(cx),
        });
        window.focus(&self.term_focus, cx);
    }

    /// The keys held for the window that has the keyboard, if any are.
    fn held_here(&self, cx: &App) -> Option<usize> {
        if self.peek_has_keys(cx) {
            return None;
        }
        let ws = &self.settings.workspace;
        let here = (ws.active, ws.focus);
        // Another session put in the window meanwhile takes its own keys.
        let shown = ws.shown(ws.focus).map(|b| &b.key);
        (self.typed_ahead.iter())
            .position(|t| t.at == here && shown.is_none_or(|k| *k == t.session))
    }

    /// Whether what is typed now is held for a session on its way.
    pub fn holds_typing(&self, cx: &App) -> bool {
        self.held_here(cx).is_some()
    }

    pub(super) fn hold_paste(&mut self, line: &str, cx: &App) {
        if let Some(i) = self.held_here(cx) {
            let held = &mut self.typed_ahead[i];
            held.keys.paste(line, held.sent.is_some());
        }
    }

    fn send_held(&mut self, node: &str, pane: u32, rest: Vec<launch::HeldInput>) {
        if let Some(client) = self.fleet.get_mut(node) {
            for input in rest {
                match input {
                    launch::HeldInput::Keys(keys) => client.input(pane, &keys),
                    launch::HeldInput::Paste(text) => client.paste(pane, text),
                }
            }
        }
    }

    /// Holds `bytes` for the session on its way to the focused window.
    pub(super) fn hold(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        if let Some(i) = self.held_here(cx) {
            let held = &mut self.typed_ahead[i];
            let node = held.session.node.clone();
            // The node gives up the waiting text for a Ctrl+C.
            if held.keys.hold(bytes, held.sent.is_some())
                && let Some(pane) = self.pane_of_held(i)
            {
                self.fleet.input(&node, pane, bytes);
                self.flush(cx);
            }
        }
    }

    /// The node answered launch `id`: its keys go once its session is
    /// listed. Refused, they go nowhere, and the keyboard goes back to the
    /// launcher.
    fn typing_answered(
        &mut self,
        node: &str,
        id: u32,
        started: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let launch = (node.to_string(), id);
        let Some(i) = (self.typed_ahead.iter()).position(|t| t.launch.as_ref() == Some(&launch))
        else {
            return;
        };
        if started {
            self.typed_ahead[i].launch = None;
            self.type_held(cx);
            return;
        }
        let here = self.held_here(cx) == Some(i);
        let refused = self.typed_ahead.remove(i);
        if here
            && self.term_focus.is_focused(window)
            && let Some(from) = refused.from
        {
            window.focus(&from, cx);
        }
    }

    /// The pane of the session held entry `i` is for, once it is there.
    fn pane_of_held(&self, i: usize) -> Option<u32> {
        let session = self.fleet.session(&self.typed_ahead[i].session)?;
        session.panes.first().map(|p| p.id)
    }

    /// Sends what was held to each session that is there now. An agent's
    /// goes as a text the node holds until the agent is ready, and never
    /// types into the shell an agent left (ahjo-6h05).
    pub(super) fn type_held(&mut self, cx: &mut Context<Self>) {
        let mut i = 0;
        while i < self.typed_ahead.len() {
            let held = &self.typed_ahead[i];
            let waits = held.launch.is_some() || held.sent.is_some();
            let Some(pane) = self.pane_of_held(i).filter(|_| !waits) else {
                i += 1;
                continue;
            };
            let (node, name) = (held.session.node.clone(), held.session.name.clone());
            if held.keys.shell {
                let keys = self.typed_ahead.remove(i).keys.rest;
                self.send_held(&node, pane, keys);
            } else {
                let Some((text, enter)) = self.typed_ahead[i].keys.send() else {
                    self.typed_ahead.remove(i);
                    continue;
                };
                let above = self.settings.send_file_above();
                match self.fleet.paste_to(&node, pane, &text, enter, true, above) {
                    Ok(id) => {
                        self.typed_ahead[i].sent = Some(id);
                        i += 1;
                    }
                    Err(why) => {
                        self.typed_ahead.remove(i);
                        let why = format!("{name} did not get what you typed: {why}");
                        self.report(&why, true, None);
                    }
                }
            }
            self.flush(cx);
        }
    }

    /// The node answered send `id`: true if it carried held words. Keys
    /// typed since follow words that went in; otherwise they are dropped
    /// with them, as the rest of the same line.
    fn held_delivered(
        &mut self,
        node: &str,
        id: u32,
        outcome: Outcome,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(i) =
            (self.typed_ahead.iter()).position(|t| t.sent == Some(id) && t.session.node == node)
        else {
            return false;
        };
        let pane = self.pane_of_held(i);
        let held = self.typed_ahead.remove(i);
        match launch::untaken(outcome, &held.session.name) {
            Some(why) => self.report(&why, true, None),
            None => {
                if let Some(pane) = pane {
                    self.send_held(node, pane, held.keys.rest);
                }
            }
        }
        self.flush(cx);
        cx.notify();
        true
    }

    /// Puts a session that just started where `lands` says, the keyboard
    /// following it into a window only while this page shows. True when it
    /// opened in Peek.
    fn land_started(
        &mut self,
        lands: Lands,
        over: Option<&'static str>,
        key: Key,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match lands {
            Lands::Window { tab, w } => {
                self.settings.workspace.bind_in(tab, w, key, None);
                self.save(cx);
            }
            Lands::Beside => self.place(key, window, cx),
            Lands::Peek { form } => {
                let wanted = if form {
                    self.is_open(surface::START, cx)
                } else {
                    // A start can take seconds: once the user is on another
                    // page, Peek would cover it and take what they type
                    // there. The notice offers Peek instead.
                    over == self.host.shown_page(cx)
                };
                if !wanted {
                    return false;
                }
                self.close(surface::START, cx);
                self.open_peek(key, window, cx);
                return true;
            }
            // What the user goes on writing in Send is not for a terminal.
            Lands::Stays if self.send_area.contains_focused(window, cx) => {
                self.send_keep_keyboard(window, cx);
                return false;
            }
            Lands::Stays => {}
        }
        if self.shown {
            window.focus(&self.term_focus, cx);
        }
        false
    }

    /// The launch `id` on `node` came from a launcher: see
    /// [`PendingLaunch::remember_folder`].
    pub(super) fn remember_folder_of(&mut self, node: &str, id: u32) {
        if let Some(p) = self.launches.get_mut(&(node.to_string(), id)) {
            p.remember_folder = true;
        }
    }

    pub fn toast(&mut self, text: &str, cx: &mut Context<Self>) {
        self.host.toast(text, cx);
    }

    /// Keeps the page's settings in the app's.
    pub fn save(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = self.host.set_setting(&self.settings, cx) {
            self.report(
                &format!("The Sessions settings were not kept: {}", e.message),
                true,
                None,
            );
        }
    }

    // ---- surfaces ----

    /// Has another page show what `ask` names. Peek goes, which would stand
    /// over that page.
    fn ask_page(&mut self, ask: ahjo_app_kit::Ask, cx: &mut Context<Self>) {
        match self.host.ask(ask, cx) {
            Ok(()) => self.close(surface::PEEK, cx),
            Err(e) => self.report(&e.message, true, None),
        }
    }

    /// This page's layer `name` is on the app's stack.
    pub fn is_open(&self, name: &str, cx: &App) -> bool {
        self.host.is_open(name, cx)
    }

    /// The name field now names `naming`; what it named before closes. That
    /// one's dismiss comes later and must not end this one, so each is
    /// numbered.
    fn name_in_field(&mut self, naming: Naming, cx: &mut Context<Self>) {
        self.namings += 1;
        match self.naming.replace(naming) {
            Some(Naming::Tab(_)) => self.host.close_layer(surface::RENAME_TAB, cx),
            Some(Naming::Session(..)) => self.host.close_layer(surface::RENAME_SESSION, cx),
            Some(Naming::View { popup, .. }) => self.host.close_popup(popup, cx),
            None => {}
        }
    }

    /// Opens `s` over the page, as a layer on the app's stack.
    pub fn open(&mut self, s: Surface, window: &mut Window, cx: &mut Context<Self>) {
        let name = s.name();
        let focus = match &s {
            Surface::Overview => self.focus.clone(),
            Surface::Peek => self.peek_focus.clone(),
            Surface::Tidy => self.tidy_focus(cx),
            Surface::Start => self.launchers[super::launcher::PEEK].read(cx).keyboard(cx),
            Surface::RenameTab(i) => {
                self.name_in_field(Naming::Tab(*i), cx);
                self.name_edit.focus_handle(cx)
            }
            Surface::RenameSession(key, at) => {
                let held = self.fleet.session(key).map(HeldBy::of);
                let naming = Naming::Session(key.clone(), *at, held.unwrap_or_default());
                self.name_in_field(naming, cx);
                self.name_edit.focus_handle(cx)
            }
        };
        let view = surface::view(self.me.clone(), name, cx);
        let (page, naming) = (self.me.clone(), self.namings);
        let leaves_keys =
            matches!(s, Surface::Peek) && self.peek.as_ref().is_some_and(|p| !p.has_keys);
        let mut layer = ahjo_app_kit::frame::Layer::new(name, view)
            .focus(focus.clone())
            .on_dismiss(move |_, cx| {
                let _ = page.update(cx, |p, cx| p.closed(name, naming, cx));
            });
        // Peek is a terminal: Escape is its program's. A rename is an
        // edit in its own field, which Enter and Escape settle.
        match s {
            Surface::Peek => layer = layer.keeps_escape().see_through(),
            Surface::RenameTab(_) | Surface::RenameSession(..) => layer = layer.in_place(),
            Surface::Tidy | Surface::Start => layer = layer.card().middle().closes_outside(),
            Surface::Overview => {}
        }
        if leaves_keys {
            layer = layer.leaves_keyboard();
        }
        self.host.layer(layer, cx);
        if matches!(s, Surface::Overview) {
            self.host
                .channel(ahjo_terminals_contract::OVERVIEW, true, cx);
            self.overview_cursor = 0;
            self.overview_scroll.scroll_to_item(1);
            self.sync(cx);
        }
        if !leaves_keys {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    /// Names the view kept on number `key` in a popup beside the menu it
    /// was asked for from: keeping the arrangement on screen there, or
    /// only renaming it.
    fn open_view_name(&mut self, key: u8, rename: bool, cx: &mut Context<Self>) {
        let view = popup::drawn(
            &cx.entity(),
            move |p: &mut Self, _, cx| p.render_view_name(key, rename, cx),
            cx,
        );
        let page = self.me.clone();
        let Some(id) = self.host.popup(
            Popup::beside(self.menu_at, view)
                .focus(self.view_name.focus_handle(cx))
                .on_dismiss(move |_, cx| {
                    let _ = page.update(cx, |p, cx| {
                        if matches!(p.naming, Some(Naming::View { key: k, .. }) if k == key) {
                            p.naming = None;
                            cx.notify();
                        }
                    });
                }),
            cx,
        ) else {
            return;
        };
        self.name_in_field(
            Naming::View {
                popup: id,
                key,
                rename,
            },
            cx,
        );
        cx.notify();
    }

    /// Closes the surface named `name`, and whatever opened above it. A tab
    /// rename open above it keeps what was typed, as on blur; only Esc,
    /// which closes the rename itself, drops it.
    pub fn close(&mut self, name: &'static str, cx: &mut Context<Self>) {
        if name != surface::RENAME_TAB
            && self.is_open(name, cx)
            && self.host.is_top(surface::RENAME_TAB, cx)
        {
            self.keep_tab_name(cx);
        }
        self.host.close_layer(name, cx);
    }

    /// Shows Send or the output search (`name`) in the window's panel,
    /// beside whatever page shows, its field taking the keys.
    pub fn show_in_panel(
        &mut self,
        name: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus = match name {
            surface::FIND => {
                self.find_cursor = 0;
                self.find_shown = None;
                self.find_query
                    .update(cx, |f, cx| f.set(&f.text.clone(), true, cx));
                self.find_query.focus_handle(cx)
            }
            _ if self.send_targets.is_empty() && !self.send.new_agent => {
                self.send_finder.read(cx).query.focus_handle(cx)
            }
            _ => self.send_message.focus_handle(cx),
        };
        let panel = self.panel_of(name, cx);
        self.host.show_panel(panel, cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Send or the search (`name`) as the window's panel holds it.
    pub(super) fn panel_of(
        &self,
        name: &'static str,
        cx: &mut Context<Self>,
    ) -> ahjo_app_kit::panel::Panel {
        let view = surface::view(self.me.clone(), name, cx);
        if name == surface::SEND {
            cx.observe_release(&view, |page, _, cx| page.send_left(cx))
                .detach();
        }
        let panel = ahjo_app_kit::panel::Panel::new(name, view);
        // Send is there for one message, and goes when it is sent.
        if name == surface::SEND {
            panel.passing()
        } else {
            panel
        }
    }

    /// Send or the search (`name`) shows in the window's panel.
    pub fn in_panel(&self, name: &str, cx: &gpui::App) -> bool {
        self.host.panel_shows(name, cx)
    }

    /// The app closed the surface named `name`, opened when `naming` was the
    /// name field's latest use.
    fn closed(&mut self, name: &str, naming: u64, cx: &mut Context<Self>) {
        match name {
            surface::OVERVIEW => {
                self.host
                    .channel(ahjo_terminals_contract::OVERVIEW, false, cx);
                self.fleet.overview_off();
                self.sync(cx);
            }
            surface::PEEK => {
                self.peek = None;
                self.leave_history(PEEK_SLOT, cx);
                if self.mouse_down_in.is_some_and(|(i, _)| i == PEEK_SLOT) {
                    self.mouse_down_in = None;
                }
                self.geo.borrow_mut()[PEEK_SLOT] = Geo::default();
                self.chips.borrow_mut()[PEEK_SLOT].clear();
                self.sync(cx);
            }
            // Another name has the field now.
            surface::RENAME_TAB | surface::RENAME_SESSION if naming != self.namings => {}
            // Escape closed the rename: the name stays as it was.
            surface::RENAME_TAB if matches!(self.naming, Some(Naming::Tab(_))) => {
                self.name_edit.update(cx, |e, cx| e.revert(cx));
            }
            surface::RENAME_SESSION if matches!(self.naming, Some(Naming::Session(..))) => {
                self.name_edit.update(cx, |e, cx| e.revert(cx));
            }
            _ => {}
        }
        cx.notify();
    }

    /// Opens the app's menu at `at` with these rows.
    pub fn menu(&mut self, rows: Vec<MenuRow>, at: Spot, cx: &mut Context<Self>) {
        self.menu_at = at;
        self.host.menu_on(rows, at, cx);
    }

    /// A menu a key opens against `opener`'s thing as next drawn
    /// ([`popup::Opener::when_drawn`]), `armed` on a danger row if asked;
    /// one whose thing is not drawn says so.
    pub fn menu_when_drawn(
        &mut self,
        opener: popup::Opener,
        rows: Vec<MenuRow>,
        armed: Option<usize>,
        what: &'static str,
        cx: &mut Context<Self>,
    ) {
        let (open, missed) = (self.me.clone(), self.me.clone());
        opener.when_drawn(
            cx,
            move |spot, _, cx| {
                let _ = open.update(cx, |p, cx| {
                    p.menu_at = spot;
                    match armed {
                        Some(row) => p.host.menu_armed(rows, spot, row, cx),
                        // The keyboard is in the menu from its first row.
                        None => p.host.menu_keyed(rows, spot, cx),
                    }
                });
            },
            move |cx| {
                let _ = missed.update(cx, |p, cx| {
                    p.report(&format!("No menu: {what} was not drawn."), true, None);
                    cx.notify();
                });
            },
        );
        cx.notify();
    }

    /// A menu opened by a press, against what was pressed
    /// ([`Host::menu_from`]), kept as where the next popup from it opens.
    pub fn press_opens_menu(
        &self,
        rows: impl Fn(&mut Self, &mut Context<Self>) -> Vec<MenuRow> + 'static,
    ) -> impl Fn(Spot, &mut Window, &mut App) + 'static {
        self.host.menu_from(self.me.clone(), move |p, spot, cx| {
            p.menu_at = spot;
            rows(p, cx)
        })
    }

    /// Rows whose acts run on this page.
    pub fn acts(&self) -> Acts {
        Acts::on(self.me.clone())
    }

    // ---- actions ----

    pub fn act(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        let ws = &mut self.settings.workspace;
        match act {
            Act::RenameTab(i) => {
                let name = ws
                    .tabs
                    .get(i)
                    .and_then(|t| t.name.clone())
                    .unwrap_or_default();
                self.open(Surface::RenameTab(i), window, cx);
                self.name_edit
                    .update(cx, |e, cx| e.start(&name, window, cx));
                return;
            }
            Act::Windows(tab, n) => {
                ws.set_windows(tab, n);
                if tab == ws.active {
                    self.histories.retain(|w, _| *w < n);
                }
            }
            Act::NewTab => {
                if !ws.add_tab() {
                    self.report("Six Sessions tabs is the most.", false, None);
                }
                self.host.show(cx);
            }
            Act::CloseTab(i) => {
                ws.close_tab(i);
                self.histories.clear();
            }
            Act::ClearTab(i) => {
                if i == ws.active {
                    let shown: Vec<PaneAt> = self.window_panes().into_iter().flatten().collect();
                    for p in shown {
                        self.fleet.release(&p.node, p.pane);
                    }
                    self.histories.clear();
                }
                self.settings.workspace.clear(i);
            }
            Act::SaveView(key) | Act::RenameView(key) => {
                let rename = matches!(act, Act::RenameView(_));
                let name = match ws.view(key) {
                    Some(v) => v.name.clone(),
                    None => ws.view_name(),
                };
                self.view_name.update(cx, |f, cx| f.set(&name, true, cx));
                self.open_view_name(key, rename, cx);
                return;
            }
            Act::RecallView(key) => {
                self.recall_view(key, cx);
                return;
            }
            Act::DeleteView(key) => {
                if let Some(name) = ws.delete_view(key) {
                    self.report(&format!("View {key} ({name}) deleted"), false, None);
                }
            }
            Act::Arrange(how) => {
                ws.arrange(how);
                self.histories.clear();
            }
            Act::EvenOut => ws.even_out(),
            Act::Split(w, side) => {
                if !ws.split(w, side) {
                    self.report("Eight windows is the most a tab holds.", false, None);
                }
            }
            Act::CloseWindow(w) => {
                if let Some(Some(p)) = self.window_panes().get(w) {
                    self.fleet.release(&p.node, p.pane);
                }
                if self.settings.workspace.close_window(w) {
                    self.histories.clear();
                }
            }
            Act::NewSession(w) => {
                if let Some(Some(p)) = self.window_panes().get(w) {
                    self.fleet.release(&p.node, p.pane);
                }
                let ws = &mut self.settings.workspace;
                if ws.start_session(w) {
                    // The launcher starts where the window's sessions run.
                    let near = ws.windows()[w].sessions.first().map(|b| b.key.node.clone());
                    self.histories.remove(&w);
                    self.launchers[w].clone().update(cx, |l, cx| {
                        if let Some(node) = &near {
                            l.point_at(node, cx);
                        }
                        l.focus_first(window, cx);
                    });
                }
            }
            Act::DropNewSession(w) => {
                if ws.drop_new_session(w) {
                    window.focus(&self.term_focus, cx);
                }
            }
            Act::Maximize(w) => {
                if ws.toggle_maximized(w) {
                    window.focus(&self.term_focus, cx);
                }
            }
            Act::ClearEnded(keys) => {
                let n = ws.clear_ended(&keys);
                self.histories.clear();
                let text = match n {
                    1 => "Cleared 1 ended session from its window".to_string(),
                    n => format!("Cleared {n} ended sessions from their windows"),
                };
                self.report(&text, false, None);
            }
            Act::OpenTidy => {
                self.open_tidy(window, cx);
                return;
            }
            Act::TidyLater => self.settings.tidy_seen = self.tidy().texts(),
            Act::CopyPath(k) => {
                match self.fleet.session(&k).and_then(|s| s.cwd.clone()) {
                    Some(path) => {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(path.clone()));
                        self.report(&format!("Copied {path}"), false, None);
                    }
                    None => self.report(&format!("{} has no folder to copy", k.name), true, None),
                }
                return;
            }
            Act::Peek(k) => {
                self.open_peek(k, window, cx);
                return;
            }
            Act::PeekHeld(k, held) => {
                match self.key_now(&k, &held) {
                    Some(k) => self.open_peek(k, window, cx),
                    // Just started and not listed yet, or ended.
                    None if self.fleet.session(&k).is_none() => self.open_peek(k, window, cx),
                    None => {
                        let why = format!("Could not peek at {}: it is gone", k.name);
                        self.report(&why, true, None);
                        self.flush(cx);
                    }
                }
                return;
            }
            Act::Send(k) => {
                self.open_send(k, window, cx);
                return;
            }
            Act::Sees(k) => {
                let Some(session) = self.fleet.session(&k) else {
                    return;
                };
                let Some(folder) = session.cwd.clone() else {
                    self.report(&format!("{} has no folder to read", k.name), true, None);
                    return;
                };
                // The Harness page names harnesses by the tools report's ids.
                let harness = match crate::store::sessions::running(session) {
                    crate::store::sessions::Running::Harness("claude-code") => Some("claude"),
                    crate::store::sessions::Running::Harness("codex") => Some("codex"),
                    _ => None,
                };
                let ask = ahjo_app_kit::Ask::Reveal {
                    what: "agent".into(),
                    id: folder,
                    node: Some(ahjo_core::NodeId(k.node.clone())),
                    part: harness.map(str::to_string),
                    beside: false,
                };
                self.ask_page(ask, cx);
                return;
            }
            Act::Schedule(k) => {
                let ask = ahjo_app_kit::Ask::Reveal {
                    what: "new-prompt".into(),
                    id: k.name,
                    node: Some(ahjo_core::NodeId(k.node)),
                    part: Some(k.user).filter(|user| !user.is_empty()),
                    beside: true,
                };
                self.ask_page(ask, cx);
                return;
            }
            Act::Attach(k, w) => self.attach(k, w, window, cx),
            Act::Unassign(k) => {
                self.settings.workspace.unbind_everywhere(&k);
                if let Some(s) = self.fleet.session(&k) {
                    let panes: Vec<u32> = s.panes.iter().map(|p| p.id).collect();
                    for p in panes {
                        self.fleet.release(&k.node, p);
                    }
                }
            }
            Act::Rename(k, at) => {
                let name = k.name.clone();
                self.open(Surface::RenameSession(k, at), window, cx);
                self.name_edit
                    .update(cx, |e, cx| e.start(&name, window, cx));
                return;
            }
            Act::RenameAgain(refused) => {
                // A name being typed is kept first, as when its field is
                // left, and what comes of it is said before this one opens.
                if self.name_edit.read(cx).is_editing() {
                    window.blur(cx);
                    self.name_edit.update(cx, |e, cx| e.commit(cx));
                }
                cx.defer_in(window, move |p, window, cx| {
                    p.rename_again(refused, window, cx);
                });
                return;
            }
            Act::Copy(k) => self.copy_session(&k, cx),
            Act::Kill(k, held) => self.kill_sessions(&[(k, held)], vec![], false),
            Act::KillPicked(targets) => self.kill_sessions(&targets, vec![], true),
            Act::Remove(w, k) => {
                if self.settings.workspace.shown(w).is_some_and(|b| b.key == k) {
                    if let Some(Some(p)) = self.window_panes().get(w) {
                        self.fleet.release(&p.node, p.pane);
                    }
                    self.histories.remove(&w);
                }
                self.settings.workspace.unbind(w, &k);
            }
            Act::ShowTag(w, k) => {
                if let Some(Some(p)) = self.window_panes().get(w) {
                    self.fleet.release(&p.node, p.pane);
                }
                if self.settings.workspace.show_tag(w, &k) {
                    self.histories.remove(&w);
                }
                self.settings.workspace.focus = w;
            }
            Act::MoveTag(w, k, to) => {
                self.settings.workspace.move_tag(w, &k, to);
            }
            Act::Pane(w, p) => {
                self.settings.workspace.choose_pane(w, p);
                self.histories.remove(&w);
            }
            Act::WindowList(w, key) => self.window_list(w, key, cx),
            Act::WindowPane(w, key, pane) => {
                if self
                    .settings
                    .workspace
                    .shown(w)
                    .is_some_and(|b| b.key == key)
                    && self
                        .fleet
                        .session(&key)
                        .is_some_and(|s| s.panes.iter().any(|p| p.id == pane))
                {
                    self.settings.workspace.choose_pane(w, pane);
                    self.histories.remove(&w);
                }
            }
            Act::History(w) => self.open_history(w, cx),
            Act::ResetZoom(w) => {
                self.zoom_slot(w, ahjo_app_kit::zoom::Zoom::Reset, 1, cx);
                return;
            }
            Act::Restart(k) => self.restart(k, cx),
            Act::OpenPrinted(opening) => return self.ask_link(opening.ask(), cx),
            Act::CopyPrinted(pane, link, at) => {
                self.link_clicks = self.link_clicks.wrapping_add(1);
                return self.follow_printed(
                    pane,
                    link,
                    at,
                    super::tiles::printed_path::Follow::Copy,
                    cx,
                );
            }
            Act::CopyText(text) => return self.copy_text(text, cx),
        }
        self.sync(cx);
        self.save(cx);
        cx.notify();
    }

    // ---- sessions ----

    pub fn focused_key(&self) -> Option<Key> {
        let ws = &self.settings.workspace;
        ws.shown(ws.focus).map(|b| b.key.clone())
    }

    /// Peek is open and on top.
    pub fn peek_on_top(&self, cx: &App) -> bool {
        self.peek.is_some() && self.host.is_top(surface::PEEK, cx)
    }

    /// Peek is on top and takes what is typed.
    pub fn peek_has_keys(&self, cx: &App) -> bool {
        self.peek.as_ref().is_some_and(|p| p.has_keys) && self.peek_on_top(cx)
    }

    /// The windows take what is typed: nothing of this page's is open over
    /// them but a Peek without the keyboard.
    pub(super) fn windows_have_keys(&self, cx: &App) -> bool {
        !self.host.has_open(cx) || (self.peek_on_top(cx) && !self.peek_has_keys(cx))
    }

    /// The user pressed in Peek: the keyboard is its.
    pub(super) fn give_peek_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(peek) = &mut self.peek else {
            return;
        };
        if !std::mem::replace(&mut peek.has_keys, true) {
            window.focus(&self.peek_focus, cx);
            cx.notify();
        }
    }

    /// The terminal that takes what is typed: Peek while it has the
    /// keyboard, else the focused window.
    pub fn active_slot(&self, cx: &App) -> usize {
        if self.peek_has_keys(cx) {
            PEEK_SLOT
        } else {
            self.settings.workspace.focus
        }
    }

    /// The live pane a slot shows: a window's, or Peek's.
    pub fn slot_pane(&self, i: usize) -> Option<PaneAt> {
        if i == PEEK_SLOT {
            let p = self.peek.as_ref()?;
            // To a server that does not answer nothing is typed.
            self.fleet.session(&p.key).filter(|s| !s.silent)?;
            return Some(PaneAt {
                node: p.key.node.clone(),
                pane: p.pane?,
            });
        }
        self.window_panes().get(i).cloned().flatten()
    }

    /// The session a slot shows.
    pub fn slot_key(&self, i: usize) -> Option<Key> {
        if i == PEEK_SLOT {
            return self.peek.as_ref().map(|p| p.key.clone());
        }
        self.settings.workspace.shown(i).map(|b| b.key.clone())
    }

    /// The pane each window of the active tab shows, if live.
    pub fn window_panes(&self) -> Vec<Option<PaneAt>> {
        self.settings
            .workspace
            .windows()
            .iter()
            .map(|w| match self.fleet.tile(w.shown()) {
                TileState::Live { session, pane } => Some(PaneAt {
                    node: session.node.clone(),
                    pane,
                }),
                _ => None,
            })
            .collect()
    }

    /// Keeps the name typed in the tab bar for the tab being renamed.
    fn keep_tab_name(&mut self, cx: &mut Context<Self>) {
        if matches!(self.naming, Some(Naming::Tab(_))) {
            self.name_edit.update(cx, |e, cx| e.commit(cx));
        }
    }

    /// Makes an ended session again under the same name and user. A witnessed
    /// launch keeps its recipe; other sessions use a shell in their last folder.
    fn restart(&mut self, k: Key, cx: &App) {
        if self.restarting.contains(&k) {
            return;
        }
        let ws = &self.settings.workspace;
        let target = ws
            .bound(&k)
            .filter(|(tab, _)| *tab == ws.active)
            .map_or(ws.focus, |(_, w)| w);
        let mut launch = restart_launch(&k, self.settings.restarts.get(&k.text()));
        launch.size = self.launch_grids.borrow()[target];
        match self.fleet.launch_on(&k.node, launch.clone(), None) {
            Some(id) => {
                self.report(&format!("Restarting {}…", k.name), false, None);
                self.track_launch(&k.node, id, launch, Lands::Stays, cx);
                self.restarting.insert(k);
            }
            None => self.report(
                &format!("Could not restart {}: its device is away", k.name),
                true,
                None,
            ),
        }
    }

    /// Whether `at` is a window on screen that has a tag of `key`.
    fn names_in_window(&self, at: NameAt, key: &Key, cx: &App) -> bool {
        let NameAt::Window(i) = at else {
            return false;
        };
        let window = self.settings.workspace.windows().get(i);
        self.host.shown_page(cx) == Some(self.host.page())
            && window.is_some_and(|w| w.sessions.iter().any(|b| b.key == *key))
    }

    /// What the session that was `held` as `k` is called now; `None` once it
    /// is gone, whoever has its name.
    fn key_now(&self, k: &Key, held: &HeldBy) -> Option<Key> {
        self.fleet.held(&k.node, held).map(Key::of)
    }

    /// The status line's offer to peek at session `key`.
    pub(super) fn peek_offer(&self, key: Key) -> (String, Act) {
        let held = self.fleet.session(&key).map(HeldBy::of);
        let act = match held {
            Some(held) => Act::PeekHeld(key, held),
            None => Act::Peek(key),
        };
        ("Peek".into(), act)
    }

    /// The refused name whose offer the status line still shows.
    fn refused_on_show(&self, cx: &App) -> Option<Refused> {
        let (at, refused) = self.refused.as_ref()?;
        let shown = match self.said.last() {
            Some(status) => Some(status.at),
            None => self.host.said_at(cx),
        };
        (shown == Some(*at)).then(|| refused.clone())
    }

    /// Says how a rename went, with a refused name to edit: its `own`, else
    /// `other`, whose offer this takes the place of.
    fn say_rename(
        &mut self,
        said: &str,
        failure: bool,
        own: Option<Refused>,
        other: Option<Refused>,
    ) {
        let said = match &other {
            Some(r) if own.is_none() => {
                let (key, name, why) = (&r.key.name, &r.name, &r.why);
                format!("{said}. Could not rename {key} to {name}: {why}")
            }
            _ => said.to_string(),
        };
        let refused = own.or(other);
        let edit = (refused.clone()).map(|r| ("Edit name".into(), Act::RenameAgain(r)));
        let at = self.say(&said, failure || refused.is_some(), edit);
        self.refused = refused.map(|r| (at, r));
    }

    /// Opens the field of a refused name's session on that name.
    fn rename_again(&mut self, refused: Refused, window: &mut Window, cx: &mut Context<Self>) {
        let (k, held) = (&refused.key, &refused.held);
        // Taken up here, it is not offered again.
        for asked in self.renames.values_mut() {
            asked.refused.take_if(|r| r.is_for(&k.node, held));
        }
        let other = (self.refused_on_show(cx)).filter(|r| !r.is_for(&k.node, held));
        self.refused.take_if(|(_, r)| r.is_for(&k.node, held));
        let now = match self.fleet.surely(&k.node, held) {
            Ok(s) => Key::of(s),
            Err(lost) => {
                let (name, to, why) = (&k.name, &refused.name, lost.words());
                let said = format!("Could not rename {name} to {to}: {why}");
                let own = (lost == Lost::Unsure).then_some(refused);
                self.say_rename(&said, true, own, other);
                return self.flush(cx);
            }
        };
        // Its window may be out of sight or have let the session go; the
        // rail lists every session, on every page.
        let at = if self.names_in_window(refused.at, &now, cx) {
            refused.at
        } else {
            self.show_row(&now, cx);
            self.reveal_name.set(true);
            NameAt::Rail
        };
        self.open(Surface::RenameSession(now, at), window, cx);
        self.name_edit
            .update(cx, |e, cx| e.start(&refused.name, window, cx));
    }

    /// Why `k`, known by `held`, can't be called `name`, where it shows
    /// before its node is asked; an empty or unchanged name changes nothing,
    /// so it can.
    fn refuses_name(&self, k: &Key, held: &HeldBy, name: &str) -> Option<String> {
        if name.is_empty() || name == k.name {
            return None;
        }
        if let Some(rule) = ahjo_terminals_contract::session_name::refused(name) {
            return Some(rule.to_string());
        }
        let taken = Key {
            name: name.to_string(),
            ..k.clone()
        };
        let taken = self.fleet.session(&taken).filter(|s| s.id != held.id);
        taken.map(|_| format!("another session is named {name}"))
    }

    /// Asks the node to rename the session that was `held` as `k` when its
    /// field opened; its windows follow once the node answers. An empty or
    /// unchanged name changes nothing. True when the name is not settled yet:
    /// it is refused, the node is asked, or could not be. With the field
    /// `is_left`, a refusal offers the name again.
    fn rename_session(
        &mut self,
        k: &Key,
        held: &HeldBy,
        at: NameAt,
        name: &str,
        is_left: bool,
        cx: &App,
    ) -> bool {
        let mut asked = self.renames.iter();
        let asked = asked.find(|(_, asked)| asked.key.node == k.node && asked.held.id == held.id);
        let asked =
            asked.map(|(request, asked)| (request.clone(), asked.key.clone(), asked.name.clone()));
        if name.is_empty() || (asked.is_none() && name == k.name) {
            return false;
        }
        // What this says takes the place of another session's offer.
        let is_own = |r: &Refused| r.is_for(&k.node, held);
        let other = self.refused_on_show(cx).filter(|r| !is_own(r));
        let own = |key: &Key, why: &str| {
            is_left.then(|| Refused {
                key: key.clone(),
                held: held.clone(),
                at,
                name: name.into(),
                why: why.into(),
            })
        };
        // Another client may have renamed it while its name was typed.
        let now = match &asked {
            Some((_, key, _)) => Ok(key.clone()),
            None => self.fleet.surely(&k.node, held).map(Key::of),
        };
        let now = match now {
            Ok(now) => now,
            Err(lost) => {
                let is_unsure = lost == Lost::Unsure;
                let said = format!("Could not rename {}: {}", k.name, lost.words());
                let own = own(k, lost.words()).filter(|_| is_unsure);
                self.say_rename(&said, true, own, other);
                return is_unsure;
            }
        };
        // The list may have the name being asked for already.
        let is_on_its_way = asked.as_ref().is_some_and(|(.., first)| first == name);
        let refused = (!is_on_its_way).then(|| self.refuses_name(&now, held, name));
        if let Some(why) = refused.flatten() {
            let said = format!("Could not rename {}: {why}", now.name);
            let own = own(&now, &why);
            if let Some((request, ..)) = asked
                && let Some(asked) = self.renames.get_mut(&request)
            {
                // With its field still open, its own is there.
                asked.refused.take_if(|r| is_own(r));
                asked.refused = own.clone().or(asked.refused.take());
            }
            self.say_rename(&said, true, own, other);
            return true;
        }
        // One name at a time: a later one waits for the node's answer.
        if let Some((request, _, first)) = asked {
            if !is_on_its_way {
                let said = format!("Renaming {} to {first}, then to {name}…", now.name);
                self.report(&said, false, None);
            }
            if let Some(asked) = self.renames.get_mut(&request) {
                asked.next = (!is_on_its_way).then(|| name.into());
                asked.refused.take_if(|r| is_own(r));
                asked.refused = other.or(asked.refused.take());
                asked.at = at;
            }
            return true;
        }
        self.ask_rename(now, held.clone(), at, name.into(), other, is_left);
        true
    }

    /// Asks the node for a name while it has no other to answer for.
    /// `refused` is another to offer once this is answered.
    fn ask_rename(
        &mut self,
        key: Key,
        held: HeldBy,
        at: NameAt,
        name: String,
        refused: Option<Refused>,
        is_left: bool,
    ) {
        let Some(id) = self.fleet.rename(&key.node, &held, &name) else {
            let why = "its device is away".to_string();
            let said = format!("Could not rename {} to {name}: {why}", key.name);
            let own = is_left.then_some(Refused {
                key,
                held,
                at,
                name,
                why,
            });
            return self.say_rename(&said, true, own, refused);
        };
        self.report(&format!("Renaming {}…", key.name), false, None);
        let request = (key.node.clone(), id);
        let asked = Renaming {
            key,
            held,
            name,
            at,
            next: None,
            refused,
        };
        self.renames.insert(request, asked);
    }

    pub fn attach(&mut self, k: Key, w: usize, window: &mut Window, cx: &mut Context<Self>) {
        let ws = &mut self.settings.workspace;
        if w >= ws.windows().len() {
            return;
        }
        if let Some(Some(p)) = self.window_panes().get(w) {
            self.fleet.release(&p.node, p.pane);
        }
        self.settings.workspace.bind(w, k, None);
        self.histories.remove(&w);
        self.host.show(cx);
        self.sync(cx);
        self.save(cx);
        window.focus(&self.term_focus, cx);
        cx.notify();
    }

    /// A session goes where it is wanted: the focused window if empty, else
    /// the first empty one, else a new window, else the focused one.
    pub fn place(&mut self, k: Key, window: &mut Window, cx: &mut Context<Self>) {
        self.acted = true;
        if let Some((t, w)) = self.settings.workspace.bound(&k) {
            self.settings.workspace.show_tab(t);
            self.settings.workspace.focus = w;
            if self.settings.workspace.show_tag(w, &k) {
                self.histories.remove(&w);
            }
            self.sync(cx);
            self.host.show(cx);
            window.focus(&self.term_focus, cx);
            self.save(cx);
            cx.notify();
            return;
        }
        let ws = &mut self.settings.workspace;
        let w = match ws.empty_window() {
            Some(w) => w,
            None if ws.add_window() => ws.focus,
            None => ws.focus,
        };
        self.attach(k, w, window, cx);
    }

    /// Bring a session and optional immutable pane id into view: in a
    /// window here, or `beside` the page that asked, in Peek over it. For a
    /// command (`by_agent`) no window changes what it shows, as that sizes a
    /// session: one that no window shows is in Peek. Nor does the keyboard
    /// leave where the user types. Resolve the whole request before changing the workspace, including a bad pane.
    pub(super) fn reveal_session(
        &mut self,
        id: &str,
        node: Option<NodeId>,
        part: Option<&str>,
        (beside, by_agent): (bool, bool),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let node = node
            .map(|n| n.to_string())
            .or_else(|| self.fleet.here_id().map(str::to_owned))
            .unwrap_or_else(|| "here".into());
        let candidates: Vec<_> = self.fleet.all.iter().filter(|s| s.node == node).collect();
        let by_id = candidates.iter().copied().find(|s| s.id == id);
        let names: Vec<_> = candidates
            .iter()
            .copied()
            .filter(|s| s.name == id)
            .collect();
        let session = by_id.or_else(|| (names.len() == 1).then(|| names[0]));
        let Some(session) = session else {
            let why = if names.len() > 1 {
                format!("several sessions named {id} on {node}; use a session id")
            } else {
                format!("no session {id} on {node}")
            };
            self.report(&why, true, None);
            self.flush(cx);
            cx.notify();
            return;
        };
        let pane = match part {
            None => None,
            Some(part) => match part
                .strip_prefix('%')
                .unwrap_or(part)
                .parse::<u32>()
                .ok()
                .filter(|p| session.panes.iter().any(|pane| pane.id == *p))
            {
                Some(pane) => Some(pane),
                None => {
                    self.report(
                        &format!("no pane {part} in session {id} on {node}"),
                        true,
                        None,
                    );
                    self.flush(cx);
                    cx.notify();
                    return;
                }
            },
        };
        let key = Key::of(session);
        // Asked beside another page, it opens in Peek there: the user
        // stays where they were (desk AH138). Asked beside the Sessions
        // page (a panel there), its window comes forward as before.
        if beside && !self.shown {
            if by_agent {
                self.offer_peek(key, pane, window, cx);
            } else {
                self.open_peek_at(key, pane, true, window, cx);
            }
            return;
        }
        if by_agent {
            let panes = self.window_panes();
            let shows = (0..panes.len()).find(|w| {
                let shown = self.settings.workspace.shown(*w);
                shown.is_some_and(|b| b.key == key)
                    && (pane.is_none() || panes[*w].as_ref().map(|at| at.pane) == pane)
            });
            let Some(w) = shows else {
                self.offer_peek(key, pane, window, cx);
                return;
            };
            // It is in view already. The focused window is where typing
            // goes, so it changes only when nothing has the keyboard.
            if window.focused(cx).is_none() {
                self.settings.workspace.focus = w;
                self.sync(cx);
                self.save(cx);
                window.focus(&self.term_focus, cx);
                cx.notify();
            }
            return;
        }
        // Bindings in hidden windows and tabs remain the user's intent.
        let bound = self
            .settings
            .workspace
            .tabs
            .iter()
            .enumerate()
            .find_map(|(tab, t)| {
                t.windows
                    .iter()
                    .enumerate()
                    .find(|(_, w)| w.sessions.iter().any(|b| b.key == key))
                    .map(|(w, _)| (tab, w))
            });
        let w = if let Some((tab, w)) = bound {
            let ws = &mut self.settings.workspace;
            ws.count = ws.count.max(tab + 1);
            if ws.tabs[tab].count <= w {
                ws.set_windows(tab, w + 1);
            }
            ws.show_tab(tab);
            ws.focus = w;
            if ws.show_tag(w, &key) {
                self.histories.remove(&w);
            }
            w
        } else {
            let w = self.settings.workspace.focus;
            self.attach(key, w, window, cx);
            w
        };
        if let Some(pane) = pane {
            self.settings.workspace.choose_pane(w, pane);
            self.histories.remove(&w);
        }
        self.sync(cx);
        self.save(cx);
        self.host.show(cx);
        window.focus(&self.term_focus, cx);
        cx.notify();
    }

    /// A mouse-down outside Peek's card, anywhere in the window, closes it
    /// while it is on top; whatever the down lands on still takes it.
    pub fn peek_down_outside(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) {
        if !self.host.is_top(surface::PEEK, cx) {
            return;
        }
        self.peek_left = self.peek.as_ref().map(|p| (p.key.clone(), e.position));
        self.close(surface::PEEK, cx);
    }

    /// The start form over the page shown, for a session that opens in
    /// Peek there once it starts: New and Ctrl+Shift+N from another page.
    pub fn open_start(
        &mut self,
        near: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open(Surface::Start, window, cx);
        self.launchers[super::launcher::PEEK].update(cx, |l, cx| {
            if let Some(node) = &near {
                l.point_at(node, cx);
            }
            l.focus_first(window, cx);
        });
    }

    pub fn open_peek(&mut self, k: Key, window: &mut Window, cx: &mut Context<Self>) {
        self.open_peek_at(k, None, true, window, cx);
    }

    /// Peek at session `k` for a command: the keyboard stays where it is,
    /// unless nothing has it. While the user types, or has something open (a
    /// menu, a Peek), the session is offered instead: it waits on its row
    /// and on the page's name.
    fn offer_peek(
        &mut self,
        k: Key,
        pane: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut peeked = self.peek.iter();
        if peeked.any(|p| p.key == k && (pane.is_none() || p.pane == pane)) {
            return;
        }
        if self.host.nothing_open(cx) && !ahjo_app_kit::widgets::is_typing(window) {
            let takes_keys = window.focused(cx).is_none();
            self.open_peek_at(k, pane, takes_keys, window, cx);
            return;
        }
        if let Some(session) = self.fleet.session(&k) {
            let ask = Ask::Reveal {
                what: "session".into(),
                id: session.id.clone(),
                node: Some(NodeId(k.node.clone())),
                part: pane.map(|p| p.to_string()),
                beside: false,
            };
            self.host.offer(ask, cx);
        }
        let said = format!("A command asks to show the session {}.", k.name);
        let offer = self.peek_offer(k);
        self.report(&said, false, Some(offer));
        self.flush(cx);
        cx.notify();
    }

    /// The session a command's `ask` would show, while it is listed.
    fn offered_session(&self, ask: &Ask) -> Option<&Session> {
        let Ask::Reveal { what, id, node, .. } = ask else {
            return None;
        };
        let node = match node {
            Some(node) => node.as_str(),
            None => self.fleet.here_id()?,
        };
        let named = |s: &&Session| s.node == node && (s.id == *id || s.name == *id);
        (what == "session").then(|| self.fleet.all.iter().find(named))?
    }

    /// Whether a command asked to show `s` and the user has not seen it.
    pub(super) fn is_offered(&self, s: &Session, cx: &App) -> bool {
        let offers = self.host.offers(cx);
        let mut sessions = offers.iter().filter_map(|ask| self.offered_session(ask));
        sessions.any(|o| Key::of(o) == Key::of(s))
    }

    /// The names of the sessions offered that are found in tab `tab`: those
    /// its windows show, and on the tab shown those no tab does.
    pub(super) fn offered_in(&self, tab: usize, cx: &App) -> Vec<String> {
        let ws = &self.settings.workspace;
        let offers = self.host.offers(cx);
        let sessions = offers.iter().filter_map(|ask| self.offered_session(ask));
        sessions
            .filter(|s| {
                let key = Key::of(s);
                let shows = |t: &crate::store::workspace::Tab| {
                    let mut all = t.shown().iter().flat_map(|w| &w.sessions);
                    all.any(|b| b.key == key)
                };
                let at = ws.shown_tabs().iter().position(shows);
                at.unwrap_or(ws.active) == tab
            })
            .map(|s| s.name.clone())
            .collect()
    }

    /// Sessions in view, in Peek or in a window, wait no longer.
    fn forget_seen_offers(&self, cx: &mut Context<Self>) {
        for ask in self.host.offers(cx) {
            let Some(key) = self.offered_session(&ask).map(Key::of) else {
                continue;
            };
            let ws = &self.settings.workspace;
            let mut windows = (0..ws.windows().len()).filter(|_| self.shown);
            if self.peek.as_ref().is_some_and(|p| p.key == key)
                || windows.any(|w| ws.shown(w).is_some_and(|b| b.key == key))
            {
                self.host.forget_offer(ask, cx);
            }
        }
    }

    /// Peek at session `k`, at its `pane` (else its first), with the
    /// keyboard or without.
    fn open_peek_at(
        &mut self,
        k: Key,
        pane: Option<u32>,
        has_keys: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Another session's history does not carry over.
        self.leave_history(PEEK_SLOT, cx);
        self.acted |= has_keys;
        self.peek = Some(Peek {
            key: k,
            pane,
            has_keys,
        });
        self.open(Surface::Peek, window, cx);
        self.sync(cx);
    }

    pub fn open_match(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self
            .fleet
            .found()
            .and_then(|(matches, _)| matches.get(i).map(|m| (*m).clone()))
        else {
            return;
        };
        let live = m.of.as_ref().filter(|_| !m.ended).and_then(|of| {
            let sessions = &self.fleet.get(&m.node)?.sessions;
            sessions.iter().find(|s| of.is(s) == Some(true))
        });
        let Some(k) = live.map(Key::of) else {
            // Enter goes on from here to the next, as from one that opened.
            self.find_cursor = i;
            self.find_shown = Some(i);
            self.find_scroll.scroll_to_item(i);
            let why = match &m.of {
                Some(of) if !m.ended => format!(
                    "whether {} is still the session it was in is not known yet. Try again.",
                    of.name
                ),
                Some(of) => format!(
                    "the pane of {} it was in has ended, and its output with it.",
                    of.name
                ),
                None => "the pane it was in has ended, and its output with it.".to_string(),
            };
            self.report(&format!("Cannot open this match: {why}"), true, None);
            self.flush(cx);
            cx.notify();
            return;
        };
        self.place(k, window, cx);
        // The hits stay open, the query keeps the keys: Enter goes on to
        // the next, Shift+Enter back. From another page, the sessions
        // page shows the hit.
        if !self.shown {
            self.host.for_page(crate::PAGE, &[]).show(cx);
        }
        self.find_cursor = i;
        self.find_shown = Some(i);
        self.find_scroll.scroll_to_item(i);
        field::focus(&self.find_query, window, cx);
        let w = self.settings.workspace.focus;
        self.settings.workspace.choose_pane(w, m.pane);
        self.histories.remove(&w);
        // Watched before it is asked for, so the node sends it in step with
        // the pane's output.
        self.sync(cx);
        let pane = PaneAt {
            node: m.node.clone(),
            pane: m.pane,
        };
        let line = Some(m.line as usize);
        self.want_history(&pane, HistoryTarget::Window { index: w, line });
        cx.notify();
    }

    /// Empties the rail's filter, so the whole list shows again.
    /// The rail's row Enter in its filter takes: the one Up and Down chose,
    /// else the first drawn; none while the filter is empty.
    pub fn rail_chosen(&self) -> Option<Key> {
        self.rail_at
            .clone()
            .filter(|k| self.rail_shown.contains(k))
            .or_else(|| self.rail_shown.first().cloned())
    }

    pub fn clear_rail_search(&mut self, cx: &mut Context<Self>) {
        self.rail_search.update(cx, |f, cx| f.set("", false, cx));
    }

    /// Opens the scrollback search for `words`, from the session search.
    /// The words move there: the rail's filter empties.
    pub fn search_inside(&mut self, words: &str, window: &mut Window, cx: &mut Context<Self>) {
        let words = words.trim().to_string();
        self.clear_rail_search(cx);
        self.find_query.update(cx, |f, cx| f.set(&words, false, cx));
        self.show_in_panel(surface::FIND, window, cx);
        self.fleet.search(&words);
        cx.notify();
    }

    /// Enter (`forward`) or Shift+Enter in the scrollback search: the
    /// lit hit first, then the next or the one before, round the ends.
    pub fn step_match(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.fleet.found().map_or(0, |(m, _)| m.len());
        if let Some(i) = crate::store::find::step(n, self.find_cursor, self.find_shown, forward) {
            self.open_match(i, window, cx);
        }
    }

    // ---- history ----

    pub fn open_history(&mut self, w: usize, cx: &mut Context<Self>) {
        let Some(pane) = self.slot_pane(w) else {
            return;
        };
        if self.histories.get(&w).is_some_and(|h| h.pane == pane)
            || self
                .history_wanted
                .values()
                .any(|x| matches!(x, HistoryTarget::Window { index, .. } if *index == w))
        {
            return;
        }
        let line = None;
        self.want_history(&pane, HistoryTarget::Window { index: w, line });
        cx.notify();
    }

    fn want_history(&mut self, pane: &PaneAt, target: HistoryTarget) {
        if let Some(id) = self.fleet.history(&pane.node, pane.pane) {
            self.history_wanted.insert(id, target);
        }
    }

    fn history_arrived(
        &mut self,
        id: u32,
        pane: PaneAt,
        text: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let live = self.fleet.screen(&pane.node, pane.pane);
        // The live screen keeps rows for the history until it is grown.
        let forget = || {
            if let Some(live) = &live {
                live.lock().forget_history(id);
            }
        };
        let Some(target) = self.history_wanted.remove(&id) else {
            forget();
            return;
        };
        let Some(text) = text else {
            self.report("The pane is gone; its history went with it.", true, None);
            return;
        };
        let (cols, rows) = live
            .as_ref()
            .map(|s| {
                let s = s.lock();
                (s.cols, s.rows)
            })
            .or_else(|| {
                self.fleet
                    .session_of_pane(&pane.node, pane.pane)
                    .and_then(|s| s.panes.iter().find(|p| p.id == pane.pane))
                    .map(|p| (p.cols as usize, p.rows as usize))
            })
            .unwrap_or((80, 24));
        let query = self.find_query.read(cx).text.clone();
        match target {
            HistoryTarget::Window { index: w, line } => {
                if self.slot_pane(w).as_ref() != Some(&pane) {
                    forget();
                    return;
                }
                // On the live screen, so output goes on arriving below;
                // a window already reading it back keeps the lines it has,
                // unless a search result needs its line counted afresh.
                let grown = live.as_ref().map(|l| {
                    let mut l = l.lock();
                    if l.has_history() && line.is_none() {
                        l.forget_history(id);
                        Grown::Above
                    } else {
                        l.grow_history(id, &text)
                    }
                });
                let screen = match live.filter(|_| grown != Some(Grown::Alternate)) {
                    Some(_) if grown == Some(Grown::Missed) => {
                        self.want_history(&pane, target);
                        cx.notify();
                        return;
                    }
                    Some(l) => {
                        if !self.grown.iter().any(|g| Arc::ptr_eq(g, &l)) {
                            self.grown.push(l.clone());
                        }
                        l
                    }
                    None => Arc::new(Mutex::new(Screen::history(&text, cols, rows, None))),
                };
                let top = {
                    let mut s = screen.lock();
                    if let Some(line) = line {
                        select_line(&mut s, line, &query);
                    } else {
                        // One screen up from the bottom: the wheel asked to go back.
                        s.term
                            .scroll_display(alacritty_terminal::grid::Scroll::Delta(3));
                    }
                    let top = s.top();
                    s.live_view();
                    top
                };
                self.histories.insert(w, History { pane, screen, top });
            }
        }
        cx.notify();
    }
}

impl Page for Terminals {
    const ID: &'static str = crate::PAGE;
    const FIXED_KEYS: &'static [(&'static str, &'static str)] = &[
        ("ctrl+shift+c", "Copy"),
        ("ctrl+v", "Paste"),
        ("ctrl+shift+v", "Paste"),
        ("alt+up", "the launcher's harness before"),
        ("alt+down", "the launcher's next harness"),
        ("alt+enter", "Send anyway"),
    ];
    const TITLE: &'static str = "Sessions";
    const F_KEY: Option<u8> = Some(1);
    const AREA: Option<&'static str> = Some(crate::AREA);
    const KINDS: Kinds = ahjo_terminals_contract::KINDS;
    const ANSWERS: &'static [Answers] =
        &[Answers::Send, Answers::Launch, Answers::Reveal("session")];
    const SETTINGS: &'static [Setting] = crate::store::settings::DECLARED;

    /// The Settings page changed one of ours: taken, the rest as it is.
    fn settings_changed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        match Settings::load(&self.host, cx) {
            Ok(fresh) => self.settings.take_declared(fresh),
            Err(e) => self.report(
                &format!("The Sessions settings did not read: {}", e.message),
                true,
                None,
            ),
        }
        self.flush(cx);
        cx.notify();
    }

    fn frame(
        &mut self,
        node: &NodeId,
        kind: u8,
        body: &[u8],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.frame_from(node, kind, body, window, cx);
    }

    fn link(
        &mut self,
        node: &NodeId,
        state: Option<LinkState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.link_changed(node, state, window, cx);
    }

    fn tabs(
        &mut self,
        shown: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        Some(self.render_tabs(shown, window, cx))
    }

    /// Peek and Overview are a glance at this page's sessions, so leaving
    /// the page closes them. Send and the search stand in the window's
    /// panel, beside any page.
    fn shown(&mut self, shown: bool, _: &mut Window, cx: &mut Context<Self>) {
        self.shown = shown;
        match self.host.shown_by_user(cx) {
            _ if !shown => {}
            true => self.sizing.shown_by_user(),
            false => self.finds_sessions(|_| true, cx),
        }
        self.forget_seen_offers(cx);
        // The rail may go without telling its rows the pointer left.
        self.quota_tip = None;
        if !shown {
            for glance in [surface::PEEK, surface::OVERVIEW] {
                if self.is_open(glance, cx) {
                    self.close(glance, cx);
                }
            }
        }
        cx.notify();
    }

    /// The session a command asked to show opens in Peek, for the user.
    fn take_offer(&mut self, ask: Ask, window: &mut Window, cx: &mut Context<Self>) {
        match self.offered_session(&ask).map(Key::of) {
            Some(key) => {
                let part = match &ask {
                    Ask::Reveal { part, .. } => part.as_deref(),
                    _ => None,
                };
                let pane = part.and_then(|p| p.trim_start_matches('%').parse().ok());
                self.open_peek_at(key, pane, true, window, cx);
            }
            None => self.answer(ask, "", window, cx),
        }
    }

    /// Send to Session with what another page hands over, aimed at the
    /// session the ask names (with no target if it has gone), or with none
    /// named at the focused window's; or a launch another page asks for.
    fn answer(
        &mut self,
        ask: Ask,
        from: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ask {
            Ask::Send { reference, target } => {
                let named = target.map(|t| Key {
                    node: t.node.to_string(),
                    user: t.user,
                    name: t.name,
                });
                let target = crate::store::send::first_target(
                    &self.fleet.all,
                    named.as_ref(),
                    self.focused_key().as_ref(),
                );
                if from == BY_AGENT {
                    self.offer_send(reference, target, window, cx);
                } else {
                    self.open_send_with(Some(reference), target, window, cx);
                }
            }
            Ask::Reveal {
                what,
                id,
                node,
                part,
                beside,
            } if what == "session" => {
                let how = (beside, from == BY_AGENT);
                self.reveal_session(&id, node, part.as_deref(), how, window, cx);
            }
            Ask::Launch {
                node,
                folder,
                issue,
            } => {
                self.launch_asked(node.as_str(), &folder, issue, cx);
                self.flush(cx);
                cx.notify();
            }
            _ => {}
        }
    }

    fn chords(&self, _cx: &App) -> Vec<Chord> {
        self.chord_list()
    }

    /// The terminal, or the rail while rows are picked there: it holds
    /// Delete and Escape, as CHROTE's panel does once its menu closes.
    fn focus(&self, cx: &App) -> Option<FocusHandle> {
        if !self.pick.keys.is_empty() && self.host.side_open(cx) {
            Some(self.rail_focus.clone())
        } else {
            Some(self.term_focus.clone())
        }
    }
}

impl Render for Terminals {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.know_nodes(cx);
        self.see_in_front(window, cx);
        // An empty window's keys are its launcher's: the terminal would drop
        // them, having no session to type into.
        let w = self.settings.workspace.focus;
        let launcher = self
            .launchers
            .get(w)
            .filter(|_| self.settings.workspace.shown(w).is_none())
            // One that sent its launch has given them to the session.
            .filter(|_| !self.holds_typing(cx))
            .cloned();
        // A launcher not on screen (its window closed, or no longer empty)
        // holding the keyboard would swallow every key: it counts as none.
        let stray =
            self.launchers.iter().enumerate().any(|(j, l)| {
                !(j == w && launcher.is_some()) && l.read(cx).holds_keyboard(window, cx)
            });
        let nowhere = stray || window.focused(cx).is_none();
        if self.shown && !self.host.has_open(cx) {
            match launcher {
                Some(l) if nowhere || self.term_focus.is_focused(window) => {
                    l.update(cx, |l, cx| l.focus_first(window, cx));
                }
                None if nowhere => window.focus(&self.term_focus, cx),
                _ => {}
            }
        }
        self.render_terminals(cx)
    }
}

/// What Restart asks the node for, retaining a witnessed launch recipe or
/// falling back to a shell in the last observed folder.
fn restart_launch(k: &Key, saved: Option<&crate::store::settings::Restart>) -> Launch {
    Launch {
        harness: saved
            .and_then(|s| s.harness.clone())
            .unwrap_or_else(|| "shell".into()),
        folder: saved.map(|s| s.folder.clone()).unwrap_or_default(),
        name: k.name.clone(),
        flags: saved
            .filter(|s| s.harness.is_some())
            .map(|s| s.flags.clone())
            .unwrap_or_default(),
        user: k.user.clone(),
        install_completion_hooks: saved
            .is_some_and(|s| s.harness.is_some() && s.install_completion_hooks),
        size: None,
        issue: None,
    }
}

/// Marks a history line as selected, so a search result is found at once.
fn select_line(s: &mut Screen, line: usize, query: &str) {
    use alacritty_terminal::grid::Dimensions;
    use alacritty_terminal::grid::Scroll;
    use alacritty_terminal::index::{Column, Line, Point as GP, Side};
    use alacritty_terminal::selection::{Selection, SelectionType};
    let Some((start, end)) = s.history_rows(line) else {
        return;
    };
    let history = s.above();
    let cols = s.term.grid().columns();
    // A joined tmux line can span several rows. Bring the row containing the
    // query into view while selecting the whole logical line.
    let needle = query.to_lowercase();
    let target = (start..=end)
        .find(|&row| {
            let text: String = (0..cols)
                .map(|col| s.term.grid()[GP::new(Line(row as i32 - history as i32), Column(col))].c)
                .collect();
            !needle.is_empty() && text.to_lowercase().contains(&needle)
        })
        .unwrap_or(start);
    let total = history + s.rows;
    let desired = total.saturating_sub(target + 1).saturating_sub(s.rows / 2);
    let current = s.term.grid().display_offset();
    s.term
        .scroll_display(Scroll::Delta(desired as i32 - current as i32));
    let start = start as i32 - history as i32;
    let end = end as i32 - history as i32;
    let mut sel = Selection::new(
        SelectionType::Lines,
        GP::new(Line(start), Column(0)),
        Side::Left,
    );
    sel.update(
        GP::new(Line(end), Column(cols.saturating_sub(1))),
        Side::Right,
    );
    s.term.selection = Some(sel);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_starts_the_same_name_and_user_again_as_a_shell_at_home() {
        let k = Key {
            node: "n".into(),
            user: "alice".into(),
            name: "build".into(),
        };
        let l = restart_launch(&k, None);
        assert_eq!((l.name.as_str(), l.user.as_str()), ("build", "alice"));
        assert_eq!(
            (l.harness.as_str(), l.folder.as_str(), l.flags.as_str()),
            ("shell", "", "")
        );
        assert!(!l.install_completion_hooks);
        let saved = crate::store::settings::Restart {
            id: "$1".into(),
            folder: "/tmp/work".into(),
            harness: Some("fake".into()),
            flags: "--chosen".into(),
            install_completion_hooks: true,
        };
        let l = restart_launch(&k, Some(&saved));
        assert_eq!(
            (
                l.harness.as_str(),
                l.folder.as_str(),
                l.flags.as_str(),
                l.install_completion_hooks
            ),
            ("fake", "/tmp/work", "--chosen", true)
        );
        let fallback = crate::store::settings::Restart {
            harness: None,
            ..saved
        };
        let l = restart_launch(&k, Some(&fallback));
        assert_eq!(
            (
                l.harness.as_str(),
                l.folder.as_str(),
                l.flags.as_str(),
                l.install_completion_hooks
            ),
            ("shell", "/tmp/work", "", false)
        );
    }
}
