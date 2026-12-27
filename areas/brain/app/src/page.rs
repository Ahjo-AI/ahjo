//! The brain area's part in Swarm: a page without a tab that owns the
//! Ctrl+Shift+B chord, and the Brain it shows in the window's panel. The
//! panel's requests live here; its state and drawing stay apart.
use crate::state::{self, AGAIN_MS, Brain, SETTLE_MS};
use ahjo_app_kit::widgets::select::Selectable;
use ahjo_app_kit::{
    Host, Page,
    chords::Chord,
    link::client::LinkState,
    widgets::field::{self, FieldEvent, TextField},
};
use ahjo_brain_contract::commands::{BrainListChanges, BrainRead, BrainSearch};
use ahjo_core::{Error, NodeId, TypedCommand};
use gpui::{
    App, AppContext, Context, Entity, FocusHandle, IntoElement, Render, ScrollHandle, WeakEntity,
    Window, div,
};
use std::{cell::RefCell, rc::Rc, time::Duration};

/// The Brain in the window's panel.
pub(crate) const PANEL: &str = "brain";

/// Never shown: it shows the Brain in the window's panel.
pub struct BrainPage {
    panel: Entity<Panel>,
}

impl Page for BrainPage {
    const ID: &'static str = "brain";
    const FIXED_KEYS: &'static [(&'static str, &'static str)] = &[("alt+left", "Back")];
    const TITLE: &'static str = "Brain";
    const TAB: bool = false;
    const AREA: Option<&'static str> = Some("brain");

    fn chords(&self, _: &App) -> Vec<Chord> {
        let panel = self.panel.downgrade();
        vec![
            Chord::new("Brain panel", move |window, cx| {
                let _ = panel.update(cx, |panel, cx| panel.toggle(window, cx));
            })
            .ctrl_shift("b")
            .id("brain.panel")
            .opens(format!("{}/{PANEL}", Self::ID), "Brain")
            .group(ahjo_app_kit::keymap::group::PANELS)
            .everywhere(),
        ]
    }

    fn reopen(
        &mut self,
        content: &ahjo_app_kit::panel::Kept,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.panel.update(cx, |panel, cx| {
            panel.show(cx);
            // What was asked for since has it at another page already.
            if let Some(page) = content
                .place
                .as_ref()
                .filter(|_| panel.state.at().is_none())
            {
                panel.read_page(page, true, None, cx);
                if gpui::Focusable::focus_handle(&panel.field, cx).is_focused(window) {
                    window.focus(&panel.reader_focus, cx);
                }
            }
        });
    }

    fn link(
        &mut self,
        _: &NodeId,
        state: Option<LinkState>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The first node came back, or another is the first now: what the
        // open panel lists is read again from it.
        if matches!(state, Some(LinkState::Open) | None) && self.panel.read(cx).is_open(cx) {
            self.panel.update(cx, |panel, cx| {
                panel.read_arrivals(cx);
                panel.search_again(cx);
            });
        }
    }
}

impl Render for BrainPage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl BrainPage {
    pub fn new(host: Host, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let panel = cx.new(|cx| Panel::new(host, window, cx));
        Self { panel }
    }
}

/// The Brain panel: the search over what arrived lately or what it found,
/// and a page read in place, with its links followed and Send.
pub struct Panel {
    pub(crate) host: Host,
    pub(crate) state: Brain,
    pub(crate) field: Entity<TextField>,
    pub(crate) select: Rc<RefCell<Selectable>>,
    pub(crate) anchor: Rc<RefCell<Option<String>>>,
    pub(crate) scroll: ScrollHandle,
    /// The list's scroll, and that the keys moved its mark out of sight.
    pub(crate) list_scroll: ScrollHandle,
    pub(crate) reveal: bool,
    pub(crate) reader_focus: FocusHandle,
    /// Ctrl+wheel over the page read, a step not yet taken.
    pub(crate) zoom_wheel: Rc<std::cell::Cell<ahjo_app_kit::zoom::Wheel>>,
    me: WeakEntity<Panel>,
}

impl Panel {
    fn new(host: Host, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| TextField::new(cx, "Search the brain…"));
        cx.subscribe_in(
            &field,
            window,
            |panel, field, event, window, cx| match event {
                FieldEvent::Changed => {
                    let text = field.read(cx).text.clone();
                    panel.typed(&text, cx);
                }
                FieldEvent::Up => panel.step(-1, cx),
                FieldEvent::Down => panel.step(1, cx),
                FieldEvent::Submit => {
                    if let Some(path) = panel.state.marked() {
                        panel.open(&path, window, cx);
                    }
                }
                _ => {}
            },
        )
        .detach();
        Self {
            host,
            state: Brain::default(),
            field,
            select: Rc::default(),
            anchor: Rc::default(),
            scroll: ScrollHandle::new(),
            list_scroll: ScrollHandle::new(),
            reveal: false,
            reader_focus: cx.focus_handle(),
            zoom_wheel: Default::default(),
            me: cx.weak_entity(),
        }
    }

    /// Whether the Brain shows in the window's panel.
    pub(crate) fn is_open(&self, cx: &App) -> bool {
        self.host.panel_shows(PANEL, cx)
    }

    /// Ctrl+Shift+B: the Brain shows in the window's panel as it was left, with
    /// the keyboard in it; or, already there with the keyboard, the panel hides.
    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.host.panel_has_keys(PANEL, window, cx) {
            self.host.put_panel_away(cx);
            return;
        }
        self.show(cx);
        if self.state.page.is_some() {
            window.focus(&self.reader_focus, cx);
        } else {
            field::focus(&self.field, window, cx);
        }
    }

    /// The Brain's tab shows as it was left.
    fn show(&mut self, cx: &mut Context<Self>) {
        let Some(me) = self.me.upgrade() else {
            return;
        };
        self.read_arrivals(cx);
        self.search_again(cx);
        self.host
            .show_panel(ahjo_app_kit::panel::Panel::new(PANEL, me), cx);
    }

    /// Reads what arrived lately, which the list shows before anything is
    /// typed: each time the panel opens.
    pub(crate) fn read_arrivals(&mut self, cx: &mut Context<Self>) {
        self.call(
            BrainListChanges { limit: None },
            |panel, result, _| {
                panel.state.changes_read(result);
            },
            cx,
        );
    }

    fn call<C: TypedCommand>(
        &mut self,
        input: C,
        done: impl FnOnce(&mut Self, Result<C::Output, Error>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let task = self.host.call::<C>(NodeId(String::new()), input, cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |panel, cx| {
                done(panel, result, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// What is typed searches once typing rests; the page read gives way
    /// to the results.
    pub(crate) fn typed(&mut self, query: &str, cx: &mut Context<Self>) {
        if self.state.page.is_some() || self.state.page_error.is_some() {
            self.state.close();
        }
        let Some(asked) = self.state.typed(query) else {
            cx.notify();
            return;
        };
        self.search_in(SETTLE_MS, asked, cx);
        cx.notify();
    }

    /// Searches after `ms` for what search `asked` was for, unless something
    /// else is typed by then, and again while the brain still reads its pages
    /// or, with the panel in sight, could not answer.
    fn search_in(&self, ms: u64, asked: u32, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(ms))
                .await;
            let _ = this.update(cx, |panel, cx| {
                let is_put_away = panel.state.search_error.is_some() && !panel.is_open(cx);
                if panel.state.asked != asked || is_put_away {
                    return;
                }
                panel.call(
                    BrainSearch {
                        query: panel.state.query.clone(),
                    },
                    move |panel, result, cx| {
                        let is_first = panel.state.searching;
                        if !panel.state.found(asked, result) {
                            return;
                        }
                        // Later answers leave the list where it was scrolled.
                        panel.reveal |= is_first;
                        if panel.state.is_unsettled() {
                            panel.search_in(AGAIN_MS, asked, cx);
                        }
                    },
                    cx,
                );
            });
        })
        .detach();
    }

    /// Searches at once for what the brain could not answer.
    fn search_again(&mut self, cx: &mut Context<Self>) {
        if let Some(asked) = self.state.again() {
            self.search_in(0, asked, cx);
        }
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        self.state.step(by);
        self.reveal = true;
        cx.notify();
    }

    /// Goes back one page along the trail; from its first page, back to
    /// the list, the search taking the keys again.
    pub(crate) fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let trail = &self.state.trail;
        if let Some((path, _)) = trail.len().checked_sub(2).and_then(|at| trail.get(at)) {
            let path = path.clone();
            self.follow(&path, None, cx);
        } else {
            self.state.close();
            self.reveal = true;
            field::focus(&self.field, window, cx);
            cx.notify();
        }
    }

    /// Opens a page chosen from the list: it starts a new trail, and the
    /// reader takes the keys.
    pub(crate) fn open(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(at) = self.state.listed().iter().position(|p| *p == path) {
            self.state.selected = at;
        }
        window.focus(&self.reader_focus, cx);
        self.read_page(path, true, None, cx);
    }

    /// Opens a page a link leads to, at `anchor`: it joins the trail.
    pub(crate) fn follow(&mut self, path: &str, anchor: Option<String>, cx: &mut Context<Self>) {
        self.read_page(path, false, anchor, cx);
    }

    fn read_page(
        &mut self,
        path: &str,
        fresh: bool,
        anchor: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let reading = self.state.open(path, fresh);
        self.call(
            BrainRead {
                path: path.to_owned(),
            },
            move |panel, result, _| {
                let success = result.is_ok();
                if panel.state.read(reading, result) && success {
                    panel
                        .scroll
                        .set_offset(gpui::point(gpui::px(0.), gpui::px(0.)));
                    *panel.anchor.borrow_mut() = anchor;
                    panel.select.borrow_mut().selection.clear();
                }
            },
            cx,
        );
        cx.notify();
    }
}

/// The smallest and largest text a page is read at.
const READ_MIN: f32 = 11.;
const READ_MAX: f32 = 32.;

impl Panel {
    /// The size a page is read at: the theme's unless zoomed.
    pub(crate) fn read_size(&self, cx: &App) -> f32 {
        let kept: state::Kept = self.host.setting(cx).unwrap_or_default();
        kept.read
            .map_or(ahjo_app_kit::theme::theme(cx).ty.read, f32::from)
    }

    /// The one zoom rule (`ahjo_app_kit::zoom`) on the page read.
    pub(crate) fn zoom_read(
        &mut self,
        z: ahjo_app_kit::zoom::Zoom,
        n: i32,
        cx: &mut Context<Self>,
    ) {
        use ahjo_app_kit::zoom::{Zoom, step};
        let usual = ahjo_app_kit::theme::theme(cx).ty.read;
        let at = self.read_size(cx);
        let to = match z {
            Zoom::Reset => (at != usual).then_some(usual),
            Zoom::In => step(at, n, 1., READ_MIN, READ_MAX),
            Zoom::Out => step(at, -n, 1., READ_MIN, READ_MAX),
        };
        let Some(to) = to else {
            return;
        };
        let kept = state::Kept {
            read: (to != usual).then_some(to as u8),
        };
        let _ = self.host.set_setting(&kept, cx);
        let words = match to == usual {
            true => String::new(),
            false => ahjo_app_kit::zoom::resets(cx),
        };
        let me = cx.entity().downgrade();
        let reset = (to != usual).then(|| -> ahjo_app_kit::chords::Run {
            std::rc::Rc::new(move |_, cx| {
                let _ = me.update(cx, |p, cx| p.zoom_read(Zoom::Reset, 1, cx));
            })
        });
        self.host.zoomed(&format!("Text {to} px{words}"), reset, cx);
        cx.notify();
    }
}
