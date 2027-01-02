//! The shell: the window around the pages. It holds the pages the app
//! registers, shows one at a time, and carries out what the hub tells it:
//! a frame to the page whose kinds hold it, an ask to the page that
//! answers it, the keyboard to the top layer. It knows no page by name.

use crate::close::{self, CloseGuard};
use crate::keys::KeysPanel;
use crate::panel_tabs::PartDrawn;
use crate::settings_page::SettingsPage;
use crate::view_control::ViewControl;
use ahjo_app_kit::chords::{self, Chord, KeyLike, Keyboard, Run, Verdict};
use ahjo_app_kit::frame::{self, Cover, FrameEvent, Layer, Status};
use ahjo_app_kit::hub::HubEvent;
use ahjo_app_kit::keymap;
use ahjo_app_kit::keys_file::{self, Trouble};
use ahjo_app_kit::page::Meta;
use ahjo_app_kit::panel::{Panel, PartId};
use ahjo_app_kit::panels::PanelId;
use ahjo_app_kit::theme::size;
use ahjo_app_kit::widgets::inline_edit::InlineEdit;
use ahjo_app_kit::zoom;
use ahjo_app_kit::{Build, Error, Host, Hub, Mounted, declared, mount as mount_page};
use ahjo_core::frame::{overlap, reserved};
use gpui::{
    App, AppContext, Context, DispatchPhase, Entity, FocusHandle, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, Styled, Subscription, Task, Window,
    canvas,
};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// How long the keys a chord was typed with stay on screen.
const ECHO: Duration = Duration::from_millis(900);

pub struct Shell {
    pub(crate) hub: Entity<Hub>,
    pub(crate) host: Host,
    pub(crate) pages: Vec<Mounted>,
    pub(crate) shown: Option<usize>,
    pub(crate) focus: FocusHandle,
    pub(crate) echo: Option<Vec<String>>,
    echo_task: Option<Task<()>>,
    pub(crate) keys: Entity<KeysPanel>,
    /// Pages whose drawing failed, and why, until Try again.
    pub(crate) failed: HashMap<&'static str, String>,
    pub(crate) view: ViewControl,
    /// Pages whose channels are on: the one shown, and those whose section
    /// or content shows on it.
    channels_on: HashSet<&'static str>,
    /// The user chose to close the window over unsaved work.
    leaving: bool,
    /// The settings the user was told could not be written at closing.
    told_unsaved: Option<String>,
    /// Each page's own chord, made once from its key: the page and its
    /// function key's name.
    page_keys: Vec<(usize, &'static str)>,
    /// The fades after a page or a theme is chosen.
    pub(crate) veils: crate::veil::Veils,
    /// The wheel's part of a step toward the app's zoom.
    pub(crate) app_wheel: std::rc::Rc<std::cell::Cell<ahjo_app_kit::zoom::Wheel>>,
    /// How the panel slides as it opens and goes.
    pub(crate) panel_slide: ahjo_app_kit::panel::Slide,
    /// What the panel showed when the hub last said so, in its parts and
    /// under it: when that goes with the keyboard in it, the keyboard goes
    /// where it can be used.
    panel_was: (Vec<(PartId, String)>, Option<String>),
    /// The parts the panel drew when it last showed: they slide out with it.
    pub(crate) panel_drew: Vec<PartId>,
    /// The height its parts had to share then.
    pub(crate) panel_room: f32,
    /// The tabs cover what is there for one act, for want of room.
    pub(crate) is_passing_covered: bool,
    /// The panel as last drawn holds only what is there for one act, the
    /// tabs hidden or covered: a keyboard anywhere in it is in that.
    pub(crate) is_passing_on_top: bool,
    /// The parts of the panel as the shell draws them.
    pub(crate) panel_parts: HashMap<PartId, PartDrawn>,
    /// The panel showed the list of what can be opened, and slides out
    /// with it.
    pub(crate) panel_drew_offers: bool,
    /// Where a panel's name is typed, and the panel it is for.
    pub(crate) name_edit: Entity<InlineEdit>,
    pub(crate) naming: Option<PanelId>,
    /// The panel's area: the keyboard is in the panel while it is within.
    pub(crate) panel_focus: FocusHandle,
    /// The part of it that holds what is there for one act.
    pub(crate) passing_focus: FocusHandle,
    /// While the top edge of what is there for one act is dragged: the
    /// height kept before, and how tall it was drawn.
    pub(crate) passing_drag: Option<(Option<f32>, f32)>,
    /// Where the page beside the open panel is pressed now.
    page_press: Option<Point<Pixels>>,
    /// This app's updates, when it runs from an install (`update`).
    pub(crate) updates: Option<Entity<ahjo_app_kit::update::Updates>>,
    _subscriptions: Vec<Subscription>,
}

/// Makes every page, then the Settings page listing what they declare,
/// refusing two pages of one id or two that take the same frame kinds, any
/// that takes a reserved kind (`ahjo_core::frame::RESERVED`) or declares a
/// setting twice, and two whose chords live everywhere share a key.
pub fn mount(
    builds: &[Build],
    hub: &Entity<Hub>,
    window: &mut Window,
    cx: &mut App,
) -> Result<Vec<Mounted>, Error> {
    let mut pages: Vec<Mounted> = builds
        .iter()
        .map(|b| b(Host::new(hub), window, cx))
        .collect();
    let declaring: Vec<Meta> = pages.iter().map(|p| p.meta).collect();
    let settings_hub = hub.clone();
    pages.push(mount_page(
        Host::new(hub),
        window,
        cx,
        |host, window, cx| SettingsPage::new(settings_hub, host, declaring, window, cx),
    ));
    let metas: Vec<Meta> = pages.iter().map(|p| p.meta).collect();
    check(&metas)?;
    let chords: Vec<_> = pages.iter().map(|p| (p.meta.id, p.chords(cx))).collect();
    check_chords(&chords)?;
    Ok(pages)
}

/// The rule [`mount`] keeps.
pub fn check(pages: &[Meta]) -> Result<(), Error> {
    for (i, a) in pages.iter().enumerate() {
        if let Some(owner) = reserved(a.kinds) {
            return Err(Error::new(
                "kinds_taken",
                format!("{} takes frame kinds of {owner}", a.id),
            ));
        }
        if let Some(key) = declared::twice(a.settings) {
            return Err(Error::new(
                "setting_twice",
                format!("{} declares its setting {key} twice", a.id),
            ));
        }
        for b in &pages[i + 1..] {
            if a.id == b.id {
                return Err(Error::new(
                    "page_twice",
                    format!("two pages are both {}", a.id),
                ));
            }
            if a.f_key.is_some() && a.f_key == b.f_key {
                return Err(Error::new(
                    "key_twice",
                    format!("{} and {} take the same key", a.id, b.id),
                ));
            }
            if overlap(a.kinds, b.kinds) {
                return Err(Error::new(
                    "kinds_overlap",
                    format!("{} and {} take the same frame kinds", a.id, b.id),
                ));
            }
        }
    }
    Ok(())
}

/// Chords live everywhere are live together, so two pages' must not share
/// a key: refused, naming both pages and the chords.
pub fn check_chords(pages: &[(&'static str, Vec<Chord>)]) -> Result<(), Error> {
    let everywhere = |chords: &[Chord]| -> Vec<Chord> {
        chords.iter().filter(|c| c.everywhere).cloned().collect()
    };
    for (i, (a, mine)) in pages.iter().enumerate() {
        for (b, theirs) in &pages[i + 1..] {
            for x in everywhere(mine) {
                if let Some(y) = everywhere(theirs).iter().find(|y| x.clashes(y)) {
                    return Err(Error::new(
                        "chords_twice",
                        format!("{a}'s {} and {b}'s {} take the same key", x.label, y.label),
                    ));
                }
            }
        }
    }
    Ok(())
}

/// The group the app's own keys are listed under in the keys panel.
const APP: &str = "Ahjo Swarm";

/// The function keys a page's key names, Ctrl+F1 to Ctrl+F12.
const F_KEYS: [&str; 12] = [
    "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12",
];

/// A page's function key as its chord takes it; `None` past F12.
fn page_key(n: u8) -> Option<&'static str> {
    F_KEYS.get(usize::from(n).checked_sub(1)?).copied()
}

impl Shell {
    pub fn new(
        hub: Entity<Hub>,
        pages: Vec<Mounted>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let host = Host::new(&hub);
        let frame = hub.read(cx).frame.clone();
        let mut subscriptions = vec![
            cx.subscribe_in(&hub, window, Self::hub_event),
            cx.subscribe_in(&frame, window, Self::frame_event),
            cx.observe_in(&hub, window, |s, _, window, cx| {
                s.apply_size(window, cx);
                s.reopen_shown(window, cx);
                s.hub.update(cx, |h, cx| h.keep_panels(cx));
                cx.notify();
            }),
            cx.observe(&frame, |_, _, cx| cx.notify()),
        ];
        let focus = cx.focus_handle();
        subscriptions.push(frame::keep_keyboard(focus.clone(), window, cx));
        let me = cx.entity_id();
        subscriptions.extend(pages.iter().map(|p| p.redraws(me, cx)));
        let answers = pages.iter().map(|p| (p.meta.id, p.meta.answers)).collect();
        hub.update(cx, |h, _| h.set_answers(answers));
        let keys = cx.new(|cx| KeysPanel::new(host.clone(), window, cx));
        let page_keys = pages
            .iter()
            .enumerate()
            .filter_map(|(i, p)| Some((i, page_key(p.meta.f_key?)?)))
            .collect();
        if let Some(first) = pages.iter().position(|p| p.meta.tab) {
            cx.defer_in(window, move |s, window, cx| {
                s.show_page(first, false, window, cx)
            });
        }
        let ids: Vec<&'static str> = pages.iter().map(|p| p.meta.id).collect();
        hub.update(cx, |h, cx| {
            if let Some(kept) = h.settings.panels.clone() {
                h.panels = kept.put_back(&ids, cx);
            }
        });
        let size = hub.read(cx).settings.size;
        window.set_ui_scale(ahjo_app_kit::zoom::app::scale(size), cx);
        let name_edit = cx.new(|cx| InlineEdit::new("Name", window, cx));
        subscriptions.push(cx.subscribe_in(&name_edit, window, Self::named));
        let panel_focus = hub.read(cx).panel_focus.clone();
        let passing_focus = hub.read(cx).passing_focus.clone();
        let mut shell = Self {
            hub,
            host,
            pages,
            shown: None,
            focus,
            echo: None,
            echo_task: None,
            keys,
            failed: HashMap::new(),
            view: ViewControl::default(),
            channels_on: HashSet::new(),
            leaving: false,
            told_unsaved: None,
            page_keys,
            veils: Default::default(),
            app_wheel: Default::default(),
            panel_slide: Default::default(),
            panel_was: Default::default(),
            panel_drew: Vec::new(),
            panel_room: 0.,
            is_passing_covered: false,
            is_passing_on_top: false,
            panel_parts: HashMap::new(),
            panel_drew_offers: false,
            name_edit,
            naming: None,
            panel_focus,
            passing_focus,
            passing_drag: None,
            page_press: None,
            updates: None,
            _subscriptions: subscriptions,
        };
        shell.read_keys(cx);
        shell
    }

    /// Reads the user's `keys.toml`, beside `app.json`, for every action
    /// the app and its pages declare.
    fn read_keys(&mut self, cx: &mut Context<Self>) {
        let mut actions = keys_file::actions(None, &self.own_chords(cx));
        for page in &self.pages {
            actions.extend(keys_file::actions(Some(page.meta.id), &page.chords(cx)));
            actions.extend(keys_file::fixed(page.meta.id, page.meta.fixed_keys));
        }
        let path = (self.hub.read(cx).settings.path()).map(|p| p.with_file_name("keys.toml"));
        let keys = keys_file::install(path, actions, cx);
        if let Some(trouble) = keys.read(cx).trouble() {
            let hub = self.hub.clone();
            cx.defer(move |cx| {
                hub.update(cx, |h, cx| h.report(Status::failure(trouble.message), cx));
            });
        }
        self._subscriptions.extend([
            cx.observe(&keys, |_, _, cx| cx.refresh_windows()),
            cx.subscribe(&keys, |s, _, trouble: &Trouble, cx| {
                let status = Status::failure(trouble.0.message.clone());
                s.hub.update(cx, |h, cx| h.report(status, cx));
            }),
        ]);
    }

    /// Keeps `subscription` for the shell's life.
    pub(crate) fn keep(&mut self, subscription: Subscription) {
        self._subscriptions.push(subscription);
    }

    /// Draws the window at the app's size the settings keep.
    fn apply_size(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let size = self.hub.read(cx).settings.size;
        let scale = ahjo_app_kit::zoom::app::scale(size);
        if window.ui_scale() != scale {
            window.set_ui_scale(scale, cx);
        }
    }

    /// A zoom key no surface with a zoom of its own took sizes the app.
    pub(crate) fn zoom_key(
        &mut self,
        e: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(z) = ahjo_app_kit::zoom::from_key(&e.keystroke, window, cx) {
            cx.stop_propagation();
            self.hub.update(cx, |h, cx| h.zoom_app(z, 1, cx));
        }
    }

    /// The keyboard goes to panel content `content`: where it says, or to
    /// its part of the panel, whose keys then work over it.
    pub(crate) fn focus_panel(&self, content: &Panel, window: &mut Window, cx: &mut Context<Self>) {
        let part = self.hub.read(cx).panel().holding(&content.name);
        let area = match part.filter(|_| !content.passing) {
            Some(part) => self.hub.update(cx, |h, cx| {
                h.act_in_panel(Some(part));
                h.part_focus(part, cx)
            }),
            None => self.passing_focus.clone(),
        };
        let focus = content.focus(cx).unwrap_or(area);
        window.focus(&focus, cx);
    }

    /// Ctrl+W in the panel: closes the tab showing where the keyboard is, or
    /// what is there for one act while that is all there is to see.
    pub(crate) fn close_shown_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = self.shown_page().unwrap_or_default();
        let hub = self.hub.read(cx);
        let held = hub.focused_part(window, cx);
        let held = held.and_then(|id| hub.panel().part(id)?.shown_on(page));
        let content = match self.is_passing_on_top {
            true => hub.panel().passing_on(page),
            false => held.or(hub.panel().last_shown_on(page)),
        };
        if let Some(name) = content.map(|p| p.name.clone()) {
            self.close_panel_tab(&name, window, cx);
        }
    }

    /// Closes what is there for one act (Send, a relay's card) on the page
    /// shown. False when one refuses, which then shows.
    pub(crate) fn close_passing(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let page = self.shown_page().unwrap_or_default();
        let hub = self.hub.read(cx);
        let passing: Vec<String> = (hub.panel().all_passing_on(page))
            .map(|p| p.name.clone())
            .collect();
        passing
            .iter()
            .all(|name| self.close_panel_tab(name, window, cx))
    }

    /// The panel hides with its tabs kept, by a press on its name or a key.
    /// Content there for one act is closed first; one that refuses shows,
    /// and the panel stays.
    pub(crate) fn put_panel_away(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = self.shown_page().unwrap_or_default();
        if self.close_passing(window, cx) {
            self.hub.update(cx, |h, cx| {
                // Its tabs, where hidden here, may still show beside the
                // page they were opened on alone.
                if h.panel().tabs_stand_open(page) {
                    h.set_panel_open(false, cx);
                }
            });
        }
    }

    /// Escape in the panel: what is there for one act closes first, alone
    /// (unless the tabs cover it); without it the panel hides.
    pub(crate) fn panel_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = self.shown_page().unwrap_or_default();
        let passing = (self.hub.read(cx).panel().passing_on(page))
            .filter(|_| !self.is_passing_covered)
            .map(|p| p.name.clone());
        match passing {
            Some(name) => {
                self.close_panel_tab(&name, window, cx);
            }
            None => self.put_panel_away(window, cx),
        }
    }

    /// Hears a press anywhere in the window, one in a layer over the page
    /// too: it is in no part of the panel, until the part it is in, if any,
    /// hears it after this. First of the window's content, so it is before.
    pub(crate) fn hears_presses(cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let me = cx.weak_entity();
        let listen = move |_, (), window: &mut Window, _: &mut App| {
            window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    let _ = me.update(cx, |s, cx| s.acts_in(None, cx));
                }
            });
        };
        canvas(|_, _, _| (), listen).absolute().size_0()
    }

    /// The user acts in part `part` of the panel, or in none. A popup acts
    /// for where it was opened: a key or a press in it changes nothing.
    fn acts_in(&self, part: Option<PartId>, cx: &mut Context<Self>) {
        self.hub.update(cx, |h, cx| {
            let stack = &h.frame.read(cx).stack;
            if !matches!(stack.top(), Some(frame::Surface::Popup(_))) {
                h.act_in_panel(part);
            }
        });
    }

    /// A press on the page beside an open panel, which its release may make
    /// a click outside the panel. One while something is open over the page
    /// is that thing's.
    pub(crate) fn page_pressed(
        &mut self,
        e: &MouseDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let hub = self.hub.read(cx);
        let is_beside = hub.panel_is_open() && hub.frame.read(cx).stack.top().is_none();
        self.page_press = (is_beside && e.button == MouseButton::Left).then_some(e.position);
    }

    /// Its release, in the capture phase: the panel's content hears of the
    /// click before the page acts on it.
    pub(crate) fn page_released(
        &mut self,
        e: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(from) = self.page_press.take() else {
            return;
        };
        let d = e.position - from;
        if e.button != MouseButton::Left || f32::from(d.x).hypot(f32::from(d.y)) > size::DRAG_SLOP {
            return;
        }
        let shown = self.shown_page().unwrap_or_default();
        let hub = self.hub.read(cx);
        let beside: Vec<_> = hub.panel_on(shown).cloned().collect();
        for content in beside {
            content.clicked_outside(window, cx);
        }
    }

    pub fn hub(&self) -> &Entity<Hub> {
        &self.hub
    }

    /// The id of the page shown, if any.
    pub fn shown_page(&self) -> Option<&'static str> {
        self.shown.map(|i| self.pages[i].meta.id)
    }

    pub(crate) fn index_of(&self, id: &str) -> Option<usize> {
        self.pages.iter().position(|p| p.meta.id == id)
    }

    /// Shows page `i` by an act of the user's.
    pub fn show(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.show_page(i, true, window, cx);
    }

    /// The user presses the name of page `i`: it shows, and with it the
    /// first thing a command offered there, if one waits.
    pub(crate) fn go_to(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.show(i, window, cx);
        let id = self.pages[i].meta.id;
        let offer = self.hub.update(cx, |h, cx| h.take_offer(id, cx));
        if let Some(ask) = offer.and_then(|o| o.reveal) {
            self.pages[i].take_offer(ask, window, cx);
        }
    }

    /// Shows page `i`, `by_user` or not: the one shown before hides and
    /// turns its channels off unless what it lent shows, this one turns its
    /// on. A page without a tab is never shown.
    pub(crate) fn show_page(
        &mut self,
        i: usize,
        by_user: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.shown == Some(i) || !self.pages[i].meta.tab {
            return;
        }
        let old = self.shown.replace(i);
        let id = self.pages[i].meta.id;
        self.hub
            .update(cx, |h, cx| h.set_shown(Some(id), by_user, cx));
        let frame = self.hub.read(cx).frame.clone();
        if let Some(old) = old {
            // A page whose content stands in the panel keeps its popups:
            // they may have opened from that content, still in view.
            let gone = self.pages[old].meta.id;
            if !self.hub.read(cx).lends(gone) {
                frame.update(cx, |f, cx| f.park(gone, cx));
            }
            self.pages[old].shown(false, window, cx);
            self.sync_channels(old, cx);
        }
        self.sync_channels(i, cx);
        self.pages[i].shown(true, window, cx);
        self.refocus(window, cx);
        frame.update(cx, |f, cx| f.unpark(id, cx));
        cx.notify();
    }

    /// Turns page `i`'s channels on while it shows or what it lent shows,
    /// and off otherwise.
    fn sync_channels(&mut self, i: usize, cx: &mut Context<Self>) {
        let meta = self.pages[i].meta;
        let wanted = self.shown == Some(i) || self.hub.read(cx).lends(meta.id);
        let on = self.channels_on.contains(meta.id);
        if wanted == on {
            return;
        }
        if wanted {
            self.channels_on.insert(meta.id);
        } else {
            self.channels_on.remove(meta.id);
        }
        for kind in meta.channels {
            self.host.channel(*kind, wanted, cx);
        }
    }

    /// Shows the page with this id. False when there is none to show.
    pub fn show_id(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match self.index_of(id) {
            Some(i) if self.pages[i].meta.tab => {
                self.show(i, window, cx);
                true
            }
            _ => false,
        }
    }

    fn hub_event(
        &mut self,
        _: &Entity<Hub>,
        ev: &HubEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            HubEvent::Frame { node, kind, body } => {
                if *kind == ahjo_core::view::COMMAND {
                    self.view_do(node.as_str(), body, window, cx);
                } else if let Some(p) = self.pages.iter().find(|p| p.meta.takes(*kind)) {
                    p.frame(node, *kind, body, window, cx);
                } else {
                    log::warn!("a frame of kind {kind:#04x} from {node} that no page takes");
                }
            }
            HubEvent::Ask { to, from, ask } => {
                if let Some(i) = self.index_of(to) {
                    if !ask.beside() {
                        self.show(i, window, cx);
                    }
                    self.pages[i].answer(ask.clone(), from, window, cx);
                }
            }
            HubEvent::Show(id) => {
                self.show_id(id, window, cx);
            }
            HubEvent::HidePanel => {
                let hub = self.hub.read(cx);
                let page = self.shown_page().unwrap_or_default();
                let covered = hub.panel().last_shown_on(page);
                // A page hides its tab, which the user does not see: they
                // asked for it.
                match covered.filter(|_| self.is_passing_on_top) {
                    Some(tab) => {
                        let name = tab.name.clone();
                        self.show_panel_tab(&name, window, cx);
                    }
                    None => self.put_panel_away(window, cx),
                }
            }
            HubEvent::Lent(id) => {
                if let Some(i) = self.index_of(id) {
                    self.sync_channels(i, cx);
                }
                // What the panel showed went with the keyboard in it (put
                // away, or closed by its page): the keyboard would go with
                // it and no key would reach a chord. It goes to what shows
                // there now, else back to the page or the layer on top.
                let hub = self.hub.read(cx);
                let page = self.shown_page().unwrap_or_default();
                let parts: Vec<(PartId, String)> = (hub.panel().tabs_shown_on(page))
                    .map(|(id, p)| (id, p.name.clone()))
                    .collect();
                let tab = hub.panel().last_shown_on(page).cloned();
                let passing = hub.panel().passing_on(page).cloned();
                let now = (parts, passing.as_ref().map(|p| p.name.clone()));
                let was = std::mem::replace(&mut self.panel_was, now.clone());
                // What the keyboard is in, and what is there now.
                let in_passing =
                    self.is_passing_on_top || self.passing_focus.contains_focused(window, cx);
                let (is_same, now) = if in_passing {
                    (was.1 == now.1, passing.or(tab))
                } else {
                    let held = hub.focused_part(window, cx);
                    let of = |parts: &[(PartId, String)]| {
                        let part = parts.iter().find(|(id, _)| Some(*id) == held);
                        part.map(|(_, name)| name.clone())
                    };
                    let after = of(&now.0);
                    let there = after.as_deref().and_then(|name| hub.panel().get(name));
                    let there = there.cloned().or(tab).or(passing);
                    // Put in another part, it still shows.
                    let is_same = match of(&was.0) {
                        Some(name) => now.0.iter().any(|(_, shown)| *shown == name),
                        // Empty and still open, it may have the keyboard.
                        None => {
                            let stands = hub.panel().tabs_stand_open(page);
                            held.is_none() && was.0 == now.0 && stands
                        }
                    };
                    (is_same, there)
                };
                if !is_same && self.panel_focus.contains_focused(window, cx) {
                    match now {
                        Some(content) => self.focus_panel(&content, window, cx),
                        None => self.refocus(window, cx),
                    }
                }
            }
            HubEvent::SettingChanged(id) => {
                if let Some(i) = self.index_of(id) {
                    self.pages[i].settings_changed(window, cx);
                }
            }
            HubEvent::SettingsReloaded(changed) => {
                // The Settings page shows what the file holds now.
                let settings = std::iter::once(&crate::settings_page::ID);
                for id in changed.iter().chain(settings) {
                    if let Some(i) = self.index_of(id) {
                        self.pages[i].settings_changed(window, cx);
                    }
                }
            }
            HubEvent::Link { node, state } => {
                for p in &self.pages {
                    p.link(node, *state, window, cx);
                }
            }
        }
        cx.notify();
    }

    /// The stack changed: the keyboard goes where [`frame::settle`] says,
    /// the shown page taking it when nothing else does.
    fn frame_event(
        &mut self,
        frame: &Entity<frame::AppFrame>,
        ev: &FrameEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let FrameEvent::Layers { closed } = ev;
        let page = self.page_focus(cx);
        frame::settle(frame, closed, &self.focus, |_| page, window, cx);
        cx.notify();
    }

    /// Where the keyboard goes on the shown page.
    pub(crate) fn page_focus(&self, cx: &App) -> FocusHandle {
        self.shown
            .and_then(|i| self.pages[i].focus(cx))
            .unwrap_or_else(|| self.focus.clone())
    }

    /// Whether the window may close: yes when no guarded view holds unsaved
    /// work, or the user chose to leave it. Otherwise the page holding
    /// the first comes forward and the close guard asks over the window.
    pub fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.leaving {
            return true;
        }
        let unsaved = self.hub.read(cx).unsaved(cx);
        let Some((page, _)) = unsaved.first() else {
            return true;
        };
        self.show_id(page, window, cx);
        let labels = unsaved.into_iter().map(|(_, label)| label).collect();
        let me = cx.weak_entity();
        let host = self.host.clone();
        let guard = cx.new(|cx| CloseGuard::new(me, host, labels, cx));
        let focus = guard.read(cx).focus();
        let layer = Layer::new(close::LAYER, guard)
            .cover(Cover::Window)
            .card()
            .middle()
            .closes_outside()
            .focus(focus);
        self.host.layer(layer, cx);
        false
    }

    /// Closes the window over the unsaved work, as the user chose.
    pub fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.saved(cx) {
            // The guard's card would cover what was said.
            self.host.close_layer(crate::close::LAYER, cx);
            return;
        }
        self.leaving = true;
        window.remove_window();
    }

    /// Whether Swarm may restart by itself as to its settings: only with
    /// them written.
    pub fn saved_for_restart(&mut self, cx: &mut Context<Self>) -> bool {
        let Err(why) = self.hub.update(cx, |h, cx| h.save_now(cx)) else {
            return true;
        };
        let said = format!("{}. Swarm did not restart.", why.message);
        self.hub
            .update(cx, |h, cx| h.report(Status::failure(said), cx));
        false
    }

    /// Whether the window may close as to its settings: written now, or not
    /// writable and the user, told so, closes it once more.
    pub fn saved(&mut self, cx: &mut Context<Self>) -> bool {
        let Err(why) = self.hub.update(cx, |h, cx| h.save_now(cx)) else {
            return true;
        };
        // What changed since is another loss, told anew.
        let text = Some(self.hub.read(cx).settings.text());
        if self.told_unsaved == text {
            log::warn!("closed all the same: {}", why.message);
            return true;
        }
        self.told_unsaved = text;
        let said = format!("{}. Close again to leave without it.", why.message);
        self.hub
            .update(cx, |h, cx| h.report(Status::failure(said), cx));
        false
    }

    /// Another page shows, or the panel went with the keyboard in it: the
    /// keyboard goes to the top surface that takes it, else to the shown
    /// page. (A change of the stack settles it itself: [`frame::settle`].)
    pub(crate) fn refocus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let top = self.hub.read(cx).frame.read(cx).top_focus();
        let to = top.unwrap_or_else(|| self.page_focus(cx));
        window.focus(&to, cx);
    }

    /// The chords live now: the shell's, those of pages not shown that are
    /// live everywhere, then the shown page's, which win a key both take.
    pub fn chords(&self, cx: &mut Context<Self>) -> Vec<Chord> {
        (self.chord_groups(cx).into_iter())
            .flat_map(|(_, chords)| chords)
            .collect()
    }

    /// [`Self::chords`] by whose they are: the app's own, each page not
    /// shown, then the shown page, each under its name, with the keys the
    /// user gave them.
    fn chord_groups(&self, cx: &mut Context<Self>) -> Vec<(&'static str, Vec<Chord>)> {
        let mut groups = vec![(APP, self.own_chords(cx))];
        for (i, page) in self.pages.iter().enumerate() {
            if self.shown != Some(i) {
                let live = page.chords(cx).into_iter().filter(|c| c.everywhere);
                groups.push((page.meta.title, live.collect()));
            }
        }
        if let Some(i) = self.shown {
            groups.push((self.pages[i].meta.title, self.pages[i].chords(cx)));
        }
        if let Some(keys) = keys_file::keys(cx) {
            let keys = keys.read(cx);
            for (_, chords) in &mut groups {
                keys.apply(chords);
            }
        }
        groups
    }

    /// The app's own chords, on their default keys.
    fn own_chords(&self, cx: &mut Context<Self>) -> Vec<Chord> {
        let shell = cx.entity().downgrade();
        let shell2 = shell.clone();
        let on = self.hub.read(cx).settings.keys;
        let panel = Chord::new("Every shortcut", move |window, cx| {
            let _ = shell.update(cx, |s, cx| s.toggle_keys(window, cx));
        })
        .ctrl_shift("k")
        .id("app.keys")
        .with_keys_off();
        let switch = Chord::new(
            if on { "Shortcuts off" } else { "Shortcuts on" },
            move |_, cx| {
                let _ = shell2.update(cx, |s, cx| s.set_keys(Some(!on), cx));
            },
        );
        // With shortcuts off the way back is the first row, Enter away.
        let mut all = if on {
            vec![panel, switch]
        } else {
            vec![switch, panel]
        };
        // Zoom is no chord but the same keys everywhere; picked here it
        // acts where the keyboard was.
        for (zoom, id, label, key) in zoom::ACTIONS {
            let ask = move |window: &mut Window, cx: &mut App| zoom::ask(zoom, window, cx);
            all.push(Chord::new(label, ask).ctrl(key).id(id).taken_by_page());
        }
        let shell = cx.entity().downgrade();
        let panel = Chord::new("Show or hide the panel", move |window, cx| {
            let _ = shell.update(cx, |s, cx| {
                let id = s.hub.read(cx).panels.current().id();
                s.press_panel(id, window, cx);
            });
        });
        all.push(
            panel
                .ctrl_shift("h")
                .id(crate::panel_names::KEY)
                .group(keymap::group::PANELS),
        );
        for &(i, f_key) in &self.page_keys {
            let shell = cx.entity().downgrade();
            let meta = self.pages[i].meta;
            let mut chord = Chord::new(format!("Show {}", meta.title), move |window, cx| {
                let _ = shell.update(cx, |s, cx| s.go_to(i, window, cx));
            })
            .ctrl(f_key)
            .id(format!("page.{}", meta.id))
            .group(keymap::group::PAGES);
            // Settings is also where other apps keep it, on Ctrl+,.
            if meta.id == crate::settings_page::ID {
                chord = chord.ctrl(",");
            }
            all.push(chord);
        }
        all
    }

    pub(crate) fn toggle_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.host.is_open(crate::keys::LAYER, cx) {
            self.host.close_layer(crate::keys::LAYER, cx);
        } else {
            self.open_keys(window, cx);
        }
    }

    fn open_keys(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        // The keys of the page in view first, then the app's own, then
        // each other page's that work everywhere. With shortcuts off the
        // app's come first: the way back is the first row, Enter away.
        let mut groups = self.chord_groups(cx);
        // One meaning per key: a key a later chord takes is not listed on
        // the one it shadows.
        let sizes: Vec<usize> = groups.iter().map(|(_, c)| c.len()).collect();
        let mut live =
            chords::as_they_work(groups.iter_mut().flat_map(|(_, c)| c.drain(..)).collect())
                .into_iter();
        for ((_, chords), n) in groups.iter_mut().zip(sizes) {
            chords.extend(live.by_ref().take(n));
        }
        if self.shown.is_some()
            && self.hub.read(cx).settings.keys
            && let Some(shown) = groups.pop()
        {
            groups.insert(0, shown);
        }
        let was_open = self.host.is_open(crate::keys::LAYER, cx);
        let focus = self.keys.update(cx, |k, cx| {
            k.set_chords(groups, !was_open, cx);
            k.focus(cx)
        });
        let layer = Layer::new(crate::keys::LAYER, self.keys.clone())
            .cover(Cover::Window)
            .card()
            .closes_outside()
            .focus(focus);
        self.host.layer(layer, cx);
    }

    /// Every key passes here first, wherever focus is; `chords::route`
    /// decides what becomes of it.
    pub fn capture_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // What a key opens is opened from where the keyboard is.
        let part = self.hub.read(cx).focused_part(window, cx);
        self.acts_in(part, cx);
        let frame = self.hub.read(cx).frame.clone();
        let key = KeyLike::of(e);
        let top = frame.read(cx).stack.top().cloned();
        if let Some(frame::Surface::Popup(open)) = top
            && let Some(take) = open.popup.keys()
            && !(e.keystroke.key == "escape" && e.keystroke.modifiers == Default::default())
        {
            cx.stop_propagation();
            take(&KeyLike::held(e, window), window, cx);
            return;
        }
        if frame::menu_key(&frame, &key, window, cx) || frame::copy_key(&frame, &key, window, cx) {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if frame::reset_key(&frame, e, window, cx) {
            cx.stop_propagation();
            return;
        }
        // Handed on by the keys panel: no chord's, whatever carries it.
        if zoom::asked() {
            return;
        }
        let k = KeyLike::held(e, window);
        let all = self.chords(cx);
        let hub = self.hub.read(cx);
        let top = hub.frame.read(cx).stack.top();
        let keyboard = Keyboard {
            on: hub.settings.keys,
            surfaces: top.is_some_and(|s| s.escape_closes()),
            kept: top.is_some_and(|s| !s.escape_closes()),
        };
        match chords::route(&k, &keyboard, &all) {
            Verdict::Pass => {}
            Verdict::Dismiss => {
                cx.stop_propagation();
                frame::dismiss_top(&frame, window, cx);
            }
            Verdict::Direct(row) => {
                if e.prefer_character_input {
                    return;
                }
                cx.stop_propagation();
                self.run(all[row.chord].run.clone(), row.caps, window, cx);
            }
        }
        cx.notify();
    }

    /// Runs the live chord called `label` as its keys would: for a key the
    /// app hears while another program has the keyboard. False when no
    /// live chord is called that.
    pub fn run_chord(&mut self, label: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(chord) = self.chords(cx).into_iter().find(|c| c.label == label) else {
            return false;
        };
        self.run(chord.run, Vec::new(), window, cx);
        true
    }

    /// Runs a chord once this update is over, so it may use anything,
    /// the shell included, and shows the keys it was typed with.
    pub(crate) fn run(
        &mut self,
        run: Run,
        caps: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_echo(caps, cx);
        window.defer(cx, move |window, cx| run(window, cx));
    }

    /// Shows a shortcut's keys for a moment, when the user asked to
    /// see them (`show_keys`).
    fn show_echo(&mut self, caps: Vec<String>, cx: &mut Context<Self>) {
        if !self.hub.read(cx).settings.show_keys {
            return;
        }
        self.echo = Some(caps);
        self.echo_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ECHO).await;
            let _ = this.update(cx, |s, cx| {
                s.echo = None;
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl gpui::Focusable for Shell {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(id: &'static str, kinds: ahjo_core::frame::Kinds) -> Meta {
        Meta {
            id,
            title: id,
            tab: true,
            f_key: None,
            area: None,
            kinds,
            channels: &[],
            answers: &[],
            settings: &[],
            fixed_keys: &[],
        }
    }

    #[test]
    fn pages_that_clash_refuse_to_start_naming_both() {
        let ok = [meta("a", &[0xc0..=0xc3]), meta("b", &[0xc4..=0xc4])];
        assert!(check(&ok).is_ok());
        let twice = check(&[meta("a", &[]), meta("a", &[])]).unwrap_err();
        assert_eq!(twice.message, "two pages are both a");
        let overlap = check(&[meta("a", &[0xc0..=0xc3]), meta("b", &[0xc3..=0xc3])]).unwrap_err();
        assert_eq!(overlap.message, "a and b take the same frame kinds");
        let link = check(&[meta("a", &[0x00..=0x01])]).unwrap_err();
        assert_eq!(link.message, "a takes frame kinds of the node's hello");
        let shell = check(&[meta("a", &[0xb3..=0xb3])]).unwrap_err();
        assert_eq!(shell.message, "a takes frame kinds of view control");
        const LOUD: ahjo_app_kit::Setting = ahjo_app_kit::Setting::toggle("loud", "Loud", false);
        let twice = Meta {
            settings: &[LOUD, LOUD],
            ..meta("a", &[])
        };
        let e = check(&[twice]).unwrap_err();
        assert_eq!(e.message, "a declares its setting loud twice");
        let keyed = |id, key| Meta {
            f_key: Some(key),
            ..meta(id, &[])
        };
        assert!(check(&[keyed("a", 1), keyed("b", 2)]).is_ok());
        let e = check(&[keyed("a", 1), keyed("b", 1)]).unwrap_err();
        assert_eq!(e.message, "a and b take the same key");
    }

    #[test]
    fn a_page_key_is_ctrl_and_its_function_key() {
        assert_eq!(page_key(1), Some("f1"));
        assert_eq!(page_key(8), Some("f8"));
        assert_eq!(page_key(0), None);
        assert_eq!(page_key(13), None);
    }

    #[test]
    fn chords_two_pages_keep_everywhere_refuse_to_share_a_key() {
        let chord = |label: &str| Chord::new(label, |_, _| {});
        let a = vec![
            chord("Tabs").everywhere().ctrl("1"),
            chord("Only here").ctrl_shift("x"),
        ];
        let fine = vec![
            chord("Up").everywhere().ctrl("2"),
            chord("Its own x, only while shown").ctrl_shift("x"),
        ];
        assert!(check_chords(&[("a", a.clone()), ("b", fine)]).is_ok());
        let same = vec![chord("Toast").everywhere().ctrl("1")];
        let e = check_chords(&[("a", a.clone()), ("b", same)]).unwrap_err();
        assert_eq!(e.code, "chords_twice");
        assert_eq!(e.message, "a's Tabs and b's Toast take the same key");
        let shifted = vec![chord("Shifted").everywhere().ctrl_shift("tab")];
        let plain = vec![chord("Plain").everywhere().ctrl("tab")];
        assert!(check_chords(&[("a", shifted), ("b", plain)]).is_ok());
        // A layout's character is the key it is typed with.
        let plus = vec![chord("Add").everywhere().ctrl_shift("+")];
        let question = vec![chord("Ask").everywhere().ctrl_shift("?")];
        assert!(check_chords(&[("a", plus), ("b", question)]).is_err());
    }
}
