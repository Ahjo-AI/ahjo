//! Relay canvas interaction, adapted from the original Relays page.
use super::*;
use crate::store::attempts::Outcome;
use crate::store::gate_art;
use crate::store::run_state::CardState;
use ahjo_app_kit::menu::MenuRow;
use ahjo_app_kit::popup::{self, OpensPopupOnClick};
use ahjo_app_kit::widgets::boundary;
use ahjo_relays_contract::{
    Effort, EndOutcome, Formation, GateKind, LayoutCard, Relay, SeatSettings, UserChannel,
    WhenSpent,
};
use gpui::{
    AnyElement, App, Bounds, Hsla, MouseButton, MouseDownEvent, PathBuilder, Pixels, Point,
    ScrollEvent, SharedString, Stateful, canvas, point,
};
use std::{cell::Cell, rc::Rc};

/// Far enough out to see a long relay whole.
const ZOOM_MIN: f32 = 0.15;
const ZOOM_MAX: f32 = 1.6;
const ZOOM_STEP: f32 = 1.2;
const FIT_MARGIN: f32 = 80.;
const CURVE_REACH: f32 = 40.;
const CURVE_DOWN: f32 = 60.;
const DASH_LONG: f32 = 5.;
const TITLE_SIZE: f32 = 14.;
/// A card's words at world size: at the zoom a board opens at, never below
/// 0.8, its small words still read and its text reads at the page's size.
pub(super) const CARD_SMALL: f32 = 11.5;
pub(super) const CARD_TEXT: f32 = 13.;
/// Archon's dot grid, in the board's space: a dot every `DOT`, a faint line
/// every `GRID`, drawn in the text colour at these strengths.
const DOT: f32 = 28.;
const GRID: f32 = 112.;
const DOT_ALPHA: f32 = 0.09;
const GRID_ALPHA: f32 = 0.025;
const DOT_SIZE: f32 = 1.5;
/// The zoom controls' stack in the board's corner, and what Fit keeps clear.
const ZOOM_BUTTON: (f32, f32) = (76., 32.);
const WIRE: f32 = 1.5;
/// How near a wire, on screen, a click picks it.
const WIRE_REACH: f32 = 6.;
/// A card's inner padding across and down, at Archon's density.
const CARD_PAD: f32 = board::CARD_PAD;
const HEAD_PAD: f32 = 8.;
/// A step's number in its ring.
const GAP: f32 = 8.;
/// A finding's mark beside a control's size.
const BADGE_SCALE: f32 = 0.75;
const SEAT_PAD: f32 = 10.;
const END_MARK: f32 = 14.;
/// A gate's picture is made this many times its size, sharp when the
/// board is zoomed in.
const GATE_ART_SCALE: f32 = 3.;
/// How far a gate's outline stands off it.
const OUTLINE: f32 = 6.;
/// A seat's mark: a harness's, or an empty seat's ring.
const SEAT: f32 = 16.;
/// What the pointer holds on the board, from its press until it is let go
/// ([`ahjo_app_kit::widgets::drag::Held`]).
#[derive(Clone, Debug)]
pub(super) enum Drag {
    Pan(Point<Pixels>, (f32, f32)),
    Card {
        id: String,
        at: Point<Pixels>,
        from: (f32, f32),
        now: (f32, f32),
        moved: bool,
    },
    Wire {
        from: String,
        start: (f32, f32),
        lifted: Option<String>,
        now: (f32, f32),
    },
}
#[derive(Clone, Debug)]
pub(super) struct View {
    zoom: f32,
    pan: (f32, f32),
    bounds: Rc<Cell<(f32, f32, f32, f32)>>,
    /// The window's size when the board was last drawn.
    window: Rc<Cell<(f32, f32)>>,
    fitted: bool,
    /// Framed for this board at least once: until then nothing of it is
    /// drawn, since its cards would show at another size and place first.
    framed: bool,
    /// The room it was laid out for when it was last framed, so a panel
    /// coming beside it moves no card.
    laid: Option<(f32, f32)>,
    /// Panned or zoomed by hand: the board is framed again only by Fit.
    touched: bool,
    /// The card being edited, kept in view until the view is moved by hand.
    follow: Option<String>,
    /// Ctrl+wheel as zoom steps, a touchpad's pixels adding up to one.
    wheel: ahjo_app_kit::zoom::Wheel,
    /// The wire whose panel is open, drawn picked out.
    pub(super) wire: Option<String>,
}
impl Default for View {
    fn default() -> Self {
        Self {
            zoom: 1.,
            pan: (PAD, PAD),
            bounds: Rc::new(Cell::new((0., 0., 0., 0.))),
            window: Rc::new(Cell::new((0., 0.))),
            fitted: false,
            framed: false,
            laid: None,
            touched: false,
            follow: None,
            wheel: Default::default(),
            wire: None,
        }
    }
}
impl View {
    /// The pointer held at `at`: the board pans, the card goes along, or
    /// the loose wire's end follows.
    fn drag_to(&mut self, drag: &mut Drag, at: Point<Pixels>) {
        match drag {
            Drag::Pan(from, pan) => {
                let d = at - *from;
                self.pan = (pan.0 + f32::from(d.x), pan.1 + f32::from(d.y));
                self.fitted = true;
                self.touched |= f32::from(d.x).hypot(f32::from(d.y)) > size::DRAG_SLOP;
            }
            Drag::Card {
                at: down,
                from,
                now,
                moved,
                ..
            } => {
                let d = at - *down;
                let (dx, dy) = (f32::from(d.x), f32::from(d.y));
                *moved |= dx.hypot(dy) > size::DRAG_SLOP;
                *now = (from.0 + dx / self.zoom, from.1 + dy / self.zoom);
            }
            Drag::Wire { now, .. } => *now = self.world(at),
        }
    }
    pub(super) fn position(&self, x: f32, y: f32) -> (f32, f32) {
        (x * self.zoom + self.pan.0, y * self.zoom + self.pan.1)
    }
    /// How wide the board is on screen; None before it is first laid out.
    pub(super) fn width(&self) -> Option<f32> {
        let (_, _, w, _) = self.bounds.get();
        (w > 0.).then_some(w)
    }
    pub(super) fn zoom(&self) -> f32 {
        self.zoom
    }
    pub(super) fn follow(&mut self, id: Option<String>) {
        self.follow = id;
    }
    /// Another board comes in this one's place (a run's, or the relay's
    /// again): it is drawn once framed.
    pub(super) fn invalidate_fit(&mut self) {
        self.fitted = false;
        self.framed = false;
    }
    /// The board's room changed by the user's own choice (Flow shown or
    /// hidden): framed again for it, unless the view was moved by hand.
    pub(super) fn room_changed(&mut self) {
        if !self.touched {
            self.reopen();
        }
    }
    /// Back to the view the board opened at (Ctrl+0): framed again on the
    /// next draw, as a board just opened is.
    pub(super) fn reopen(&mut self) {
        self.follow = None;
        self.touched = false;
        self.fitted = false;
    }
    /// Zoom a step in or out about the middle of the view (Ctrl+= and
    /// Ctrl+-, and the + and − buttons).
    pub(super) fn step(&mut self, inward: bool) {
        let center = self.center();
        self.zoom_at(if inward { ZOOM_STEP } else { 1. / ZOOM_STEP }, center);
    }
    fn zoom_at(&mut self, factor: f32, at: (f32, f32)) {
        self.follow = None;
        let z = (self.zoom * factor).clamp(ZOOM_MIN, ZOOM_MAX);
        let k = z / self.zoom;
        self.pan = (
            at.0 - (at.0 - self.pan.0) * k,
            at.1 - (at.1 - self.pan.1) * k,
        );
        self.zoom = z;
        self.fitted = true;
        self.touched = true;
    }
    fn world(&self, p: Point<Pixels>) -> (f32, f32) {
        let (x, y, _, _) = self.bounds.get();
        (
            (f32::from(p.x) - x - self.pan.0) / self.zoom,
            (f32::from(p.y) - y - self.pan.1) / self.zoom,
        )
    }
    /// The part of the board in view as x, y, width, height on the board;
    /// None before the canvas is first laid out. The zoom controls float
    /// over its corner and take no width from it.
    pub(super) fn visible(&self) -> Option<(f32, f32, f32, f32)> {
        let (_, _, w, h) = self.bounds.get();
        (w > 0. && h > 0.).then(|| {
            (
                -self.pan.0 / self.zoom,
                -self.pan.1 / self.zoom,
                w / self.zoom,
                h / self.zoom,
            )
        })
    }
    /// Bring a place on the board (x, y, width, height) into view, moving
    /// the board no further than needed so the rest stays where it was.
    pub(super) fn show(&mut self, (x, y, w, h): (f32, f32, f32, f32)) {
        let Some((vx, vy, vw, vh)) = self.visible() else {
            return;
        };
        if x >= vx && y >= vy && x + w <= vx + vw && y + h <= vy + vh {
            return;
        }
        let margin = FIT_MARGIN / 2. / self.zoom;
        let shift = |at: f32, len: f32, view: f32, span: f32| {
            if at < view || len + 2. * margin > span {
                view + margin - at
            } else if at + len > view + span {
                view + span - margin - (at + len)
            } else {
                0.
            }
        };
        self.pan.0 += shift(x, w, vx, vw) * self.zoom;
        self.pan.1 += shift(y, h, vy, vh) * self.zoom;
        // A framed board is framed again; this only keeps the card in view
        // meanwhile.
        if self.touched {
            self.fitted = true;
        }
    }
    fn center(&self) -> (f32, f32) {
        let (_, _, w, h) = self.bounds.get();
        (w / 2., h / 2.)
    }
    /// Fit the whole board in view. The view is the user's again, so it
    /// stops following an edited card.
    fn fit(&mut self, board: &board::Board) {
        let (_, _, w, h) = self.bounds.get();
        if w <= 0. || h <= 0. {
            return;
        }
        let (x, y, bw, bh) = shown_extent(board);
        let z = ((w - FIT_MARGIN) / bw)
            .min((h - FIT_MARGIN) / bh)
            .clamp(ZOOM_MIN, 1.);
        self.zoom = z;
        // Centred when it fits; a board too big even at the least zoom shows
        // its start, where the Input is, rather than cutting it off.
        let place = |room: f32, size: f32, at: f32| {
            if size * z <= room {
                (room - size * z) / 2. - at * z
            } else {
                FIT_MARGIN / 2. - at * z
            }
        };
        self.pan = (place(w, bw, x), place(h, bh, y));
        // An empty board fits again once its first card lands.
        self.fitted = !board.cards.is_empty();
    }
    /// The view a board opens at: whole when its words read at that size,
    /// otherwise at `floor` on its start, where the Input is, so a long
    /// relay or a narrow window opens readable rather than tiny. With
    /// `across`, a board too long to show whole is drawn as large as its
    /// width allows, at `floor` or more, and runs down past the view.
    fn open(&mut self, board: &board::Board, floor: f32, across: bool) {
        self.fit(board);
        if self.zoom >= floor || board.cards.is_empty() {
            return;
        }
        let (_, _, w, h) = self.bounds.get();
        let (x, y, bw, bh) = shown_extent(board);
        let floor = if across {
            ((w - FIT_MARGIN) / bw).clamp(floor, 1.)
        } else {
            floor
        };
        self.zoom = floor;
        // Centred each way it fits.
        let place = |room: f32, size: f32, at: f32| {
            if size * floor <= room - FIT_MARGIN {
                (room - size * floor) / 2. - at * floor
            } else {
                FIT_MARGIN / 2. - at * floor
            }
        };
        self.pan = (place(w, bw, x), place(h, bh, y));
    }
    /// The room the board has in view, less the margin a fit keeps.
    pub(super) fn room(&self) -> (f32, f32) {
        let (_, _, w, h) = self.bounds.get();
        less_margin(w, h)
    }
}

/// The room a board of this size has for its cards.
pub(super) fn less_margin(width: f32, height: f32) -> (f32, f32) {
    (width - FIT_MARGIN, height - FIT_MARGIN)
}

/// What a fit frames: the board, and under its lowest cards the room a
/// loop's words or the start's take.
fn shown_extent(board: &board::Board) -> (f32, f32, f32, f32) {
    let (x, y, w, h) = board::extent(board);
    (x, y, w, h + board::START_WORDS)
}

impl RelaysPage {
    /// The board as drawn: at its saved places, or until it has any, in
    /// reading rows shaped for the room it has, each card keeping room
    /// under it for its comments.
    pub(super) fn shown_board(&self, relay: &Relay, running: bool, cx: &gpui::App) -> board::Board {
        let drag = self.board_drag.state(cx);
        // A card let go stays there while its place is still being saved.
        let mut held: Vec<_> = self.places_unsaved().collect();
        if let Some(Drag::Card { id, now, .. }) = &drag {
            held.push((id, *now));
        }
        self.board_held(relay, running, &held)
    }
    /// The board as saved, without the places cards are only passing or
    /// waiting to be saved in.
    pub(super) fn still_board(&self, relay: &Relay) -> board::Board {
        self.board_held(relay, false, &[])
    }
    fn board_held(
        &self,
        relay: &Relay,
        running: bool,
        held: &[(&str, (f32, f32))],
    ) -> board::Board {
        let flow = flow::build(relay);
        // Places nobody chose by hand (Arrange's own, or none) give way to
        // the reading rows for this room.
        let mut layout = match &self.state.layout {
            Some(l) if !self.state.layout_arranged => l.cards.clone(),
            _ => vec![],
        };
        // Cards the saved places miss stand where the reading rows put
        // them.
        let missing = |id: &str| !layout.iter().any(|p| p.id == id);
        let ids = relay
            .input_cards
            .iter()
            .map(|c| &c.id)
            .chain(relay.steps.iter().map(|f| &f.id))
            .chain(relay.gates.iter().map(|g| &g.id))
            .chain(relay.ends.iter().map(|e| &e.id));
        if ids.into_iter().any(|id| missing(id)) {
            // A Limit card stands under what it caps; on a board laid out
            // whole, where the rows leave it room.
            let whole = layout.is_empty();
            let shaped: Vec<LayoutCard> = self
                .shaped_layout(relay)
                .into_iter()
                .filter(|p| missing(&p.id) && (whole || !relay.limits.iter().any(|l| l.id == p.id)))
                .collect();
            layout.extend(shaped);
        }
        for (id, now) in held {
            layout.retain(|p| p.id != *id);
            layout.push(LayoutCard {
                id: (*id).to_owned(),
                x: now.0.round() as i64,
                y: now.1.round() as i64,
            });
        }
        // A run's step keeps room under it for its links, which the
        // wires pass under.
        let under = |id: &str| {
            if running {
                self.board_room(relay, id)
            } else {
                0.
            }
        };
        board::board_under(relay, &flow, &layout, running, &under)
    }
    /// The relay in reading rows for the board's room: how it opens
    /// until arranged, and Arrange.
    pub(super) fn shaped_layout(&self, relay: &Relay) -> Vec<LayoutCard> {
        // The start keeps room under it for what a run takes.
        board::shaped(
            relay,
            &flow::build(relay),
            self.canvas.laid.unwrap_or_else(|| self.canvas.room()),
            board::READABLE,
            &|id| {
                if relay.input_cards.iter().any(|c| c.id == id) {
                    board::START_WORDS
                } else if self.is_showing_run() {
                    self.board_room(relay, id)
                } else {
                    0.
                }
            },
        )
    }
    pub(super) fn render_canvas(
        &mut self,
        t: &ahjo_app_kit::theme::Theme,
        relay: &Relay,
        running: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        self.board_shown = Some(running);
        let board = self.shown_board(relay, running, cx);
        let fitting = Fitting {
            ready: running || !self.layout_reading,
            drawn: board.cards.is_empty()
                || (self.canvas.framed && (running || !self.layout_reading)),
            placed: running
                || (!self.state.layout_arranged
                    && self
                        .state
                        .layout
                        .as_ref()
                        .is_some_and(|l| !l.cards.is_empty())),
            running,
        };
        if !fitting.drawn {
            // Measures the room, which frames the board for the next draw.
            return div().size_full().relative().bg(t.bg).child(wires(
                t,
                &board::Board::default(),
                self.canvas.clone(),
                None,
                cx.weak_entity(),
                self.generation,
                &[],
                fitting,
            ));
        }
        if let Some(id) = self.canvas.follow.clone() {
            match board.cards.iter().find(|c| c.id == id) {
                Some(c) if self.editor.as_ref().is_some_and(|e| e.id == id) => {
                    self.canvas.show((c.x, c.y, c.w, c.h))
                }
                _ => self.canvas.follow = None,
            }
        }
        let states = self
            .selected_run()
            .map(|run| crate::store::run_state::project(&run.events));
        let ports = board::ports(relay, &board);
        let findings = if running {
            Vec::new()
        } else {
            self.canvas_findings()
        };
        let view = self.canvas.clone();
        let held = self.board_drag.clone();
        let loose = match held.state(cx) {
            Some(Drag::Wire { start, now, .. }) => Some((start, now)),
            _ => None,
        };
        // The drag goes on wherever the pointer goes, off the board too,
        // and ends where it is let go.
        let follow = {
            let (page, ports, wires_here) = (cx.weak_entity(), ports.clone(), board.wires.clone());
            let moving = page.clone();
            canvas(
                |_, _, _| (),
                move |_, _, window, _| {
                    let (moving, page) = (moving.clone(), page.clone());
                    let (ports, wires_here) = (ports.clone(), wires_here.clone());
                    held.follow(
                        window,
                        move |drag, at, _, cx| {
                            let _ = moving.update(cx, |p, cx| {
                                p.canvas.drag_to(drag, at);
                                cx.notify();
                            });
                        },
                        move |drag, at, _, cx| {
                            let _ = page.update(cx, |p, cx| {
                                p.drag_ended(drag, at, &ports, &wires_here, cx);
                                cx.notify();
                            });
                        },
                    )
                },
            )
            .absolute()
            .size_0()
        };
        let mut layer = div()
            .id("relay-canvas")
            .debug_selector(|| "relay-canvas".into())
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(t.bg)
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|p, e: &MouseDownEvent, window, cx| {
                    p.canvas.follow = None;
                    let pan = Drag::Pan(e.position, p.canvas.pan);
                    p.board_drag.start(pan, e.position, window, cx);
                }),
            )
            .when(!running, |d| {
                d.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|p, e: &MouseDownEvent, _, cx| {
                        p.open_canvas_menu(e.position, cx);
                    }),
                )
            })
            .on_scroll(cx.listener(|p, e: &ScrollEvent, _, cx| {
                let delta = e.delta.pixel_delta(px(size::ROW));
                // Ctrl+wheel zooms, as on every surface (app-kit's zoom).
                if let Some(steps) = p.canvas.wheel.steps(e) {
                    if steps != 0 {
                        // The point under the pointer stays under it.
                        let (x, y, _, _) = p.canvas.bounds.get();
                        let at = (f32::from(e.position.x) - x, f32::from(e.position.y) - y);
                        p.canvas.zoom_at(ZOOM_STEP.powi(steps), at);
                    }
                } else {
                    p.canvas.follow = None;
                    p.canvas.pan.0 += f32::from(delta.x);
                    p.canvas.pan.1 += f32::from(delta.y);
                    p.canvas.fitted = true;
                    p.canvas.touched = true;
                }
                cx.notify();
            }))
            // Its Ctrl+wheel is the board's zoom, not the whole app's.
            .child(ahjo_app_kit::zoom::claim(|_, _| true))
            .child(follow);
        layer = layer.child(wires(
            t,
            &board,
            view.clone(),
            loose,
            cx.weak_entity(),
            self.generation,
            &findings,
            fitting,
        ));
        // Under the start: what a run takes, and the relay's cap.
        for card in board.cards.iter().filter(|c| c.kind == board::Kind::Input) {
            let Some(c) = relay.input_cards.iter().find(|c| c.id == card.id) else {
                continue;
            };
            let z = view.zoom;
            let (x, y) = view.position(card.x, card.y + card.h);
            let names: Vec<_> = c.inputs.iter().map(|i| i.name.clone()).collect();
            let id = card.id.clone();
            layer = layer.child(
                div()
                    .id(SharedString::from(format!("canvas-start-{id}")))
                    .debug_selector({
                        let selector = format!("canvas-start-{id}");
                        move || selector
                    })
                    .absolute()
                    .left(px(x))
                    .top(px(y + TAB_GAP * z))
                    .flex()
                    .flex_col()
                    .text_size(px(CARD_SMALL * z))
                    .text_color(t.text2)
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .children(names)
                    .children(cap_of(relay, &card.id))
                    .when(!running, |d| {
                        d.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |p, _, _, cx| p.edit_step(&id, cx)))
                    }),
            );
        }
        for card in &board.cards {
            let state = states
                .as_ref()
                .and_then(|s| s.states.get(&card.id))
                .copied();
            let attempts = states
                .as_ref()
                .and_then(|s| s.attempts.get(&card.id))
                .copied();
            // A gate's loop counts the tries of the step it sends back to.
            let loop_try = back_loop(relay, &card.id).and_then(|(target, _)| {
                states
                    .as_ref()
                    .and_then(|s| s.attempts.get(&target))
                    .copied()
            });
            layer = layer.child(self.canvas_card(
                t,
                relay,
                card,
                &view,
                running,
                (state, attempts, loop_try),
                &findings,
                cx,
            ));
            if self.todo_open {
                layer = layer.children(self.card_badge(t, relay, card, &view, &findings));
            }
        }
        if running {
            layer = layer.children(self.board_links(t, relay, &board, &view, cx));
        }
        if !running {
            // "+" offers what comes next, so only where nothing does yet; a
            // wire never runs through it.
            let open = |card: &board::Card| {
                leaving_port(relay, &card.id)
                    .is_some_and(|port| !relay.wires.iter().any(|c| c.from == port))
            };
            for card in board
                .cards
                .iter()
                .filter(|c| c.kind != board::Kind::End && open(c))
            {
                layer = layer.child(self.canvas_next(t, card, &view, cx));
            }
        }
        if !running && relay.input_cards.is_empty() && relay.steps.is_empty() {
            // Top left, clear of the comments that fitting centres.
            layer = layer.child(
                div()
                    .absolute()
                    .top(px(PAD))
                    .left(px(PAD))
                    .w(px(size::NOTICE))
                    .child(self.empty_relay(t, "canvas-empty", cx)),
            );
        }
        let (marks, opened_comments) = self.canvas_comments(t, relay, &board, &view, cx);
        layer = layer.children(marks);
        if !running {
            for port in &ports {
                layer = layer.child(self.canvas_port(t, relay, port, &view, cx));
            }
        }
        for stored in relay.wires.iter().filter(|_| self.todo_open) {
            let matching: Vec<_> = findings
                .iter()
                .filter(|(finding, _)| finding.card_id == stored.id)
                .collect();
            if matching.is_empty() {
                continue;
            }
            // A dangling wire can have no drawn wire. Anchor its mark
            // by the surviving port, or by a surviving endpoint's card.
            let location = board
                .wires
                .iter()
                .find(|drawn| drawn.id == stored.id)
                .map(board::Wire::middle)
                .or_else(|| {
                    ports
                        .iter()
                        .find(|port| port.endpoint == stored.from || port.endpoint == stored.to)
                        .map(|port| (port.at.0 + board::PORT, port.at.1 + board::PORT))
                })
                .or_else(|| {
                    board
                        .cards
                        .iter()
                        .find(|card| {
                            stored.from.split(':').next() == Some(card.id.as_str())
                                || stored.to.split(':').next() == Some(card.id.as_str())
                        })
                        .map(|card| (card.x + card.w / 2., card.y + card.h / 2.))
                });
            let Some((x, y)) = location else {
                continue;
            };
            let (x, y) = view.position(x, y);
            let selector = format!("validation-wire-{}", stored.id);
            let message = matching
                .iter()
                .map(|(finding, _)| {
                    crate::store::validation::readable_message(relay, &finding.message)
                })
                .collect::<Vec<_>>()
                .join("\n");
            let color = self.finding_color(t, matching.iter().any(|(_, error)| *error));
            layer = layer.child(
                div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .size(px(size::CONTROL * view.zoom))
                    .rounded_full()
                    .bg(color)
                    .text_color(t.bg)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child("!")
                    .tooltip(kit::tip(message)),
            );
        }
        layer = layer.children(opened_comments);
        let fit = board.clone();
        // The board's own controls, in one quiet row in its corner: out,
        // the zoom, in, and Fit.
        let (_, bh) = ZOOM_BUTTON;
        let button =
            |id: &'static str, selector: &'static str, text: &'static str, tip: &'static str| {
                div()
                    .id(id)
                    .debug_selector(move || selector.into())
                    .h(px(bh))
                    .px(px(GAP + EDGE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(size::SMALL))
                    .text_color(t.text2)
                    .cursor_pointer()
                    .hover(|d| d.bg(t.raised).text_color(t.text))
                    .tooltip(kit::tip(tip))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(text)
            };
        let controls = div()
            .absolute()
            .right(px(PAD))
            .bottom(px(PAD))
            .flex()
            .items_center()
            .border_1()
            .border_color(t.divider)
            .rounded(px(size::RADIUS))
            .overflow_hidden()
            .bg(t.surface)
            .child(
                button("canvas-out", "canvas-out", "−", "Zoom out").on_click(cx.listener(
                    |p, _, _, cx| {
                        p.canvas.step(false);
                        cx.notify();
                    },
                )),
            )
            .child(
                div()
                    .debug_selector(|| "canvas-zoom".into())
                    .w(px(ZOOM_BUTTON.0 / 1.5))
                    .flex()
                    .justify_center()
                    .text_size(px(size::SMALL))
                    .text_color(t.dim)
                    .child(format!("{:.0}%", view.zoom * 100.)),
            )
            .child(
                button("canvas-in", "canvas-in", "+", "Zoom in").on_click(cx.listener(
                    |p, _, _, cx| {
                        p.canvas.step(true);
                        cx.notify();
                    },
                )),
            )
            .child(
                button("canvas-fit", "canvas-fit", "Fit", "Show the whole relay")
                    .border_l_1()
                    .border_color(t.divider)
                    .on_click(cx.listener(move |p, _, _, cx| {
                        // The view is the user's again: it stops following an
                        // edited card and frames each change.
                        p.canvas.follow = None;
                        p.canvas.touched = false;
                        p.canvas.fit(&fit);
                        cx.notify();
                    })),
            );
        if let Some(id) = &self.reveal_card {
            let selector = format!("relay-reveal-{id}");
            layer = layer.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .debug_selector(move || selector.clone())
                    .child(format!("Card: {}", relay.card_name(id))),
            );
        }
        div().size_full().relative().child(layer).child(controls)
    }

    /// The mark of a card that has findings: astride its top-left corner,
    /// outside the card, so it covers none of the card's words.
    fn card_badge(
        &self,
        t: &ahjo_app_kit::theme::Theme,
        relay: &Relay,
        card: &board::Card,
        view: &View,
        findings: &[(ahjo_relays_contract::Finding, bool)],
    ) -> Option<AnyElement> {
        let issues: Vec<_> = findings
            .iter()
            .filter(|(finding, _)| finding.card_id == card.id)
            .collect();
        if issues.is_empty() {
            return None;
        }
        let z = view.zoom;
        let side = size::CONTROL * z * BADGE_SCALE;
        let (x, y) = view.position(card.x, card.y);
        let selector = format!("validation-card-{}", card.id);
        let message = issues
            .iter()
            .map(|(finding, _)| crate::store::validation::readable_message(relay, &finding.message))
            .collect::<Vec<_>>()
            .join("\n");
        Some(
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .absolute()
                // Above the card's near corner: clear of its ports, its
                // header and the comment mark on its far corner.
                .left(px(x))
                .top(px(y - side - EDGE * z))
                .size(px(side))
                .rounded_full()
                .bg(self.finding_color(t, issues.iter().any(|(_, error)| *error)))
                .text_color(t.bg)
                .text_size(px(CARD_SMALL * z))
                .flex()
                .items_center()
                .justify_center()
                .child("!")
                .tooltip(kit::tip(message))
                .into_any_element(),
        )
    }

    /// A finding's colour: red or amber once a run was asked for, a quiet
    /// to-do while the relay is being built.
    fn finding_color(&self, t: &ahjo_app_kit::theme::Theme, error: bool) -> gpui::Hsla {
        match (self.run_tried, error) {
            (false, _) => t.text2,
            (true, true) => t.error,
            (true, false) => t.needs,
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn canvas_card(
        &self,
        t: &ahjo_app_kit::theme::Theme,
        relay: &Relay,
        card: &board::Card,
        view: &View,
        running: bool,
        (state, attempts, loop_try): (
            Option<crate::store::run_state::CardState>,
            Option<i64>,
            Option<i64>,
        ),
        findings: &[(ahjo_relays_contract::Finding, bool)],
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let z = view.zoom;
        let id = card.id.clone();
        let from = (card.x, card.y);
        let selector = format!("relay-card-{id}");
        // A gate's judge has no card of its own: its seat on the gate opens
        // it.
        let judge = (!running && card.kind == board::Kind::Gate)
            .then(|| {
                flow::build(relay)
                    .judge_of
                    .into_iter()
                    .find(|(_, of)| *of == id)
                    .map(|(judge, _)| judge)
            })
            .flatten()
            .map(|judge| -> OnJudge {
                Rc::new(cx.listener(move |p, _: &gpui::ClickEvent, _, cx| {
                    cx.stop_propagation();
                    p.edit_step(&judge, cx);
                }))
            });
        let tries = tries_words(relay, &card.id, running.then_some(loop_try).flatten()).map(
            |(words, spent)| {
                let spent = spent && state == Some(crate::store::run_state::CardState::Failed);
                (words, if spent { t.fail } else { t.text2 })
            },
        );
        let face = card_face(
            t,
            relay,
            card,
            z,
            running.then_some(state),
            (judge, tries),
            self.agents.as_ref(),
        );
        let issues: Vec<_> = findings
            .iter()
            .filter(|(finding, _)| finding.card_id == id)
            .collect();
        let issue_color = self.finding_color(t, issues.iter().any(|(_, error)| *error));
        let color = match state {
            Some(crate::store::run_state::CardState::Done) => t.done,
            Some(
                crate::store::run_state::CardState::Failed
                | crate::store::run_state::CardState::Blocked,
            ) => t.error,
            Some(crate::store::run_state::CardState::Running) => t.running,
            Some(crate::store::run_state::CardState::Waiting) => t.needs,
            _ if card.kind == board::Kind::End => {
                if relay
                    .ends
                    .iter()
                    .any(|e| e.id == card.id && e.outcome == EndOutcome::Rejected)
                {
                    t.error
                } else {
                    t.done
                }
            }
            _ => t.divider,
        };
        // A step is drawn as a card whole; a gate is its gatehouse and the
        // card of its words, the start is its play control and an end is its mark.
        let boxed = card.kind == board::Kind::Step;
        let marked = self.reveal_card.as_deref() == Some(&id)
            || self.flow_focus.as_deref() == Some(&id)
            || self.activity_marks.contains(&id);
        let is_open = self.editor.as_ref().is_some_and(|e| e.id == id)
            || (running && self.run.inspect.as_deref() == Some(&id));
        let is_selected = marked || is_open;
        let edge = if !issues.is_empty() && self.todo_open {
            issue_color
        } else if is_selected {
            t.accent
        } else {
            color
        };
        let r = px(size::RADIUS * z);
        // A gate, an end and an input are drawn without a box: an outline
        // round all of it says it is pointed at or open.
        let is_outlined = matches!(
            card.kind,
            board::Kind::Gate | board::Kind::End | board::Kind::Input
        );
        let group = SharedString::from(format!("gate-{id}"));
        let rendered = div()
            .id(SharedString::from(format!("card-{id}")))
            .absolute()
            .left(px(card.x * z + view.pan.0))
            .top(px(card.y * z + view.pan.1))
            .w(px(card.w * z))
            .h(px(card.h * z))
            .when(boxed, |d| d.overflow_hidden())
            // Each is one thing: a quiet outline round all of it under the
            // pointer, the accent's while it is open or pointed out.
            .when(is_outlined, |d| {
                let hovered = t.divider;
                d.group(group.clone()).child(
                    div()
                        .absolute()
                        .left(px(-OUTLINE * z))
                        .top(px(-OUTLINE * z))
                        .w(px((card.w + 2. * OUTLINE) * z))
                        .h(px((card.h + 2. * OUTLINE) * z))
                        .when(card.kind == board::Kind::Input, |d| d.rounded_full())
                        .when(card.kind != board::Kind::Input, |d| {
                            d.rounded(px(size::RADIUS * 2. * z))
                        })
                        .border_1()
                        .border_color(if is_selected {
                            t.accent
                        } else {
                            gpui::transparent_black()
                        })
                        .when(!is_selected, |d| {
                            d.group_hover(group.clone(), move |s| s.border_color(hovered))
                        }),
                )
            })
            .when(boxed, |d| {
                d.border_1()
                    .border_color(edge)
                    .bg(t.surface)
                    .shadow_sm()
                    .rounded(r)
            })
            .when(is_selected && boxed, |d| d.border_2())
            .when(card.kind == board::Kind::Input, |d| d.rounded_full())
            .cursor_pointer()
            .debug_selector(move || selector.clone())
            .child(face);
        let rendered = if card.kind == board::Kind::Input && !running {
            let card_id = card.id.clone();
            let runnable = self.relay_input_runnable(&card_id);
            rendered.child(
                div()
                    .id(SharedString::from(format!("canvas-play-{card_id}")))
                    .debug_selector({
                        let card_id = card_id.clone();
                        move || format!("canvas-play-{card_id}")
                    })
                    .size_full()
                    .rounded_full()
                    .border_1()
                    .border_color(if runnable { t.accent } else { t.divider })
                    .bg(if runnable { t.accent } else { t.surface })
                    .text_color(if runnable { t.on_accent() } else { t.text2 })
                    .text_size(px(CARD_TEXT * z))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .tooltip(kit::tip(if runnable {
                        "Start a run"
                    } else {
                        "Start a run (it needs work first)"
                    }))
                    .relative()
                    .child("▶")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    // The start form stands beside it.
                    .on_popup_click(popup::to_page(
                        cx.entity().downgrade(),
                        move |page, spot, _, cx| {
                            cx.stop_propagation();
                            page.run.start_at = Some(spot);
                            page.prepare_card_run(&card_id, cx);
                        },
                    )),
            )
        } else if card.kind == board::Kind::Input {
            // In a run the ▶ is where the run came in; the card's click
            // opens what it was given.
            let card_id = card.id.clone();
            let given = self
                .selected_run()
                .is_some_and(|run| run.input_card_id == card_id);
            rendered.child(
                div()
                    .debug_selector(move || format!("canvas-play-{card_id}"))
                    .size_full()
                    .rounded_full()
                    .border_1()
                    .border_color(if given { t.done } else { t.divider })
                    .bg(t.surface)
                    .text_color(if given { t.text } else { t.dim })
                    .text_size(px(CARD_TEXT * z))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child("▶"),
            )
        } else {
            rendered
        };
        // A step tried more than once shows its attempts' numbers, which
        // switch its links under it.
        let numbers = (running && card.kind == board::Kind::Step)
            .then(|| self.attempt_numbers(t, &card.id, z, cx))
            .flatten();
        let rendered = if let Some(numbers) = numbers {
            rendered.child(
                // On the run's row, across from the step's state.
                numbers
                    .absolute()
                    .right(px(CARD_PAD * z))
                    .bottom(px(HEAD_PAD * z / 2.)),
            )
        } else if running && let Some(count) = attempts.filter(|n| *n > 1) {
            // Its attempts are not read yet: how many, where their numbers
            // will stand. An only attempt goes without saying.
            let step = card.id.clone();
            rendered.child(
                div()
                    .id(SharedString::from(format!("card-attempts-{step}")))
                    .debug_selector({
                        let step = step.clone();
                        move || format!("card-attempts-{step}")
                    })
                    .absolute()
                    .right(px(CARD_PAD * z))
                    .bottom(px(HEAD_PAD * z / 2.))
                    .px(px(GAP * z))
                    .rounded(px(size::RADIUS * z))
                    .bg(t.raised)
                    .text_color(t.text2)
                    .text_size(px(CARD_SMALL * z))
                    .cursor_pointer()
                    .child(format!("{count} attempts"))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |page, _, _, cx| {
                        cx.stop_propagation();
                        page.open_run_card(&step, cx);
                    })),
            )
        } else {
            rendered
        };
        if running {
            let open = card.id.clone();
            return match card.kind {
                board::Kind::Gate | board::Kind::End | board::Kind::Input | board::Kind::Step => {
                    rendered
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_popup_click(popup::to_page(
                            cx.entity().downgrade(),
                            move |p, spot, window, cx| p.open_run_details(&open, spot, window, cx),
                        ))
                }
                _ => rendered.cursor_default(),
            };
        }
        rendered.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |p, e: &MouseDownEvent, window, cx| {
                let card = Drag::Card {
                    id: id.clone(),
                    at: e.position,
                    from,
                    now: from,
                    moved: false,
                };
                p.board_drag.start(card, e.position, window, cx);
                // The press stops here, so the board does not take the
                // keyboard from a field by itself.
                window.focus(&p.focus, cx);
                cx.stop_propagation();
            }),
        )
    }
    fn canvas_port(
        &self,
        t: &ahjo_app_kit::theme::Theme,
        relay: &Relay,
        port: &board::Port,
        view: &View,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let z = view.zoom;
        let diameter = board::PORT * z;
        let colour = if port.endpoint.ends_with(":pass") {
            t.pass
        } else if port.endpoint.ends_with(":fail") {
            t.fail
        } else if port.endpoint.ends_with(":judge") {
            t.dim
        } else {
            t.wire
        };
        let endpoint = port.endpoint.clone();
        let out = port.out;
        let at = port.at;
        let wired = port.wired;
        let existing = relay
            .wires
            .iter()
            .rev()
            .find(|c| c.to == endpoint)
            .map(|c| c.from.clone());
        let selector = format!("relay-port-{endpoint}");
        let accent = t.accent;
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .absolute()
            .left(px(at.0 * z + view.pan.0 - diameter / 2.))
            .top(px(at.1 * z + view.pan.1 - diameter / 2.))
            .size(px(diameter))
            .rounded_full()
            .border_2()
            .border_color(colour)
            .bg(if wired { colour } else { t.surface })
            .cursor_crosshair()
            .hover(move |d| d.border_color(accent))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |p, e: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let wire = if out {
                        Some(Drag::Wire {
                            from: endpoint.clone(),
                            start: at,
                            lifted: None,
                            now: at,
                        })
                    } else {
                        existing.clone().map(|from| Drag::Wire {
                            from,
                            start: (at.0 - CURVE_DOWN, at.1),
                            lifted: Some(endpoint.clone()),
                            now: at,
                        })
                    };
                    if let Some(wire) = wire {
                        p.board_drag.start(wire, e.position, window, cx);
                    }
                }),
            )
    }
    fn canvas_wire(
        &mut self,
        from: String,
        lifted: Option<String>,
        to: Option<String>,
        mode: WriteMode,
        cx: &mut Context<Self>,
    ) {
        if let Some(patch) = wire_patch(&from, lifted.as_deref(), to.as_deref()) {
            self.write_board(patch, mode, cx);
        }
    }
    /// The pointer let go at `at`, on the board or anywhere else: a moved
    /// card stays where it was let go, a still one opens, a wire lands on
    /// the port under it or comes off, and a click on the board, not a
    /// pan, opens the wire under it.
    fn drag_ended(
        &mut self,
        drag: Drag,
        at: Point<Pixels>,
        ports: &[board::Port],
        wires: &[board::Wire],
        cx: &mut Context<Self>,
    ) {
        let world = self.canvas.world(at);
        match drag {
            Drag::Card {
                id,
                from,
                now,
                moved,
                ..
            } => {
                if moved {
                    self.flow_focus = Some(id.clone());
                    self.new_change();
                    self.canvas_move(&id, from, now, cx);
                } else {
                    self.edit_step(&id, cx);
                }
            }
            Drag::Wire { from, lifted, .. } => {
                let target =
                    board::drop_target(ports, &from, world).map(|port| port.endpoint.clone());
                self.canvas_wire(from, lifted, target, WriteMode::Edit, cx);
            }
            Drag::Pan(down, _) => {
                let d = at - down;
                let reach = WIRE_REACH / self.canvas.zoom;
                if f32::from(d.x).hypot(f32::from(d.y)) <= size::DRAG_SLOP {
                    // Not a pan: the board or a wire is pressed, no card.
                    self.flow_focus = None;
                    if let Some(wire) = board::wire_at(wires, world, reach) {
                        self.open_wire(wire.id.clone(), cx);
                    }
                    cx.notify();
                }
            }
        }
    }
    /// The Delete key on the card drawn as chosen: asks at that card, as the
    /// relay's own Delete asks at its "…" button. Whether there is such a
    /// card.
    pub(super) fn delete_chosen(&mut self, cx: &mut Context<Self>) -> bool {
        let (Some(id), Some(relay)) = (self.flow_focus.clone(), self.state.relay.as_ref()) else {
            return false;
        };
        let Some(kind) = EditKind::of(relay, &id) else {
            return false;
        };
        let board = self.shown_board(relay, false, cx);
        let Some(card) = board.cards.iter().find(|c| c.id == id) else {
            return false;
        };
        let title = relay.card_name(&id).to_owned();
        let (left, top, _, _) = self.canvas.bounds.get();
        let (x, y) = self.canvas.position(card.x + card.w, card.y + card.h);
        let page = cx.entity().downgrade();
        let row = MenuRow::new(
            format!("Delete {}", kind.word().to_lowercase()),
            move |_, cx| {
                let _ = page.update(cx, |p, cx| p.delete_confirmed(kind, &id, cx));
            },
        )
        .hint(format!(
            "“{title}”: its wires go with it; Undo brings both back."
        ));
        let spot = Spot::point(point(px(left + x), px(top + y)));
        self.host.confirm(spot, row, cx);
        true
    }
    /// Deletes a card the user said yes to deleting: at once, or once the
    /// write under way is over.
    fn delete_confirmed(&mut self, kind: EditKind, id: &str, cx: &mut Context<Self>) {
        if self.is_saving() || self.state.relay.is_some() {
            self.write_board(edits::delete_card_patch(kind, id), WriteMode::Edit, cx);
        } else {
            self.say_not_deleted(cx);
        }
    }
    fn say_not_deleted(&mut self, cx: &mut Context<Self>) {
        let lost = "The card was not deleted: the relay was not loaded. Delete it again.";
        self.say_refused(lost, None);
        cx.notify();
    }
    /// A move that waited, from where the card stands now. One taken off
    /// the board meanwhile has no place to keep.
    pub(super) fn move_waited(&mut self, id: &str, to: (f32, f32), cx: &mut Context<Self>) {
        let from = self.state.relay.as_ref().and_then(|relay| {
            let board = self.still_board(relay);
            let card = board.cards.iter().find(|c| c.id == id)?;
            Some((card.x, card.y))
        });
        if let Some(from) = from {
            self.canvas_move(id, from, to, cx);
        }
    }
    fn canvas_move(&mut self, id: &str, from: (f32, f32), to: (f32, f32), cx: &mut Context<Self>) {
        if self.is_saving() {
            let id = id.to_owned();
            self.wait(waiting::Waiting::Move { id, to });
            return;
        }
        let before = LayoutCard {
            id: id.into(),
            x: from.0.round() as i64,
            y: from.1.round() as i64,
        };
        let after = LayoutCard {
            id: id.into(),
            x: to.0.round() as i64,
            y: to.1.round() as i64,
        };
        // A board laid out for the room it is shown in (never placed by
        // hand, or not saved in full): the first move keeps every card
        // where it now stands.
        let saved = self.state.layout.as_ref().map(|l| &l.cards);
        let unsaved = |c: &board::Card| !saved.is_some_and(|n| n.iter().any(|p| p.id == c.id));
        let rest: Vec<LayoutCard> = match self.state.relay.as_ref() {
            Some(m) => {
                let board = self.still_board(m);
                if self.state.layout_arranged || board.cards.iter().any(unsaved) {
                    board
                        .cards
                        .iter()
                        .filter(|c| c.id != id)
                        .map(|c| LayoutCard {
                            id: c.id.clone(),
                            x: c.x.round() as i64,
                            y: c.y.round() as i64,
                        })
                        .collect()
                } else {
                    vec![]
                }
            }
            None => vec![],
        };
        let mut nodes = rest.clone();
        nodes.push(after);
        let mut reverse = rest;
        reverse.push(before);
        self.canvas_layout(
            EditLayout {
                cards: Some(nodes),
                ..Default::default()
            },
            reverse,
            self.move_words(id),
            false,
            cx,
        );
        if self.writing {
            let id = id.to_owned();
            self.in_flight = Some(waiting::Waiting::Move { id, to });
        }
    }
    /// Save a change to the board's places (`{"nodes":…}`, or
    /// `{"arrange":true}` for Arrange's own), undone by `reverse`; `what` is
    /// what to call it when it cannot be saved.
    pub(super) fn canvas_layout(
        &mut self,
        change: EditLayout,
        reverse: Vec<LayoutCard>,
        what: String,
        reframe: bool,
        cx: &mut Context<Self>,
    ) {
        if self.is_saving() {
            return;
        }
        let (Some((node, slug)), Some(etag), Some(relay)) = (
            self.state.selected.clone(),
            self.state.layout_etag.clone(),
            self.state.relay.as_ref(),
        ) else {
            return;
        };
        let rev = relay.rev;
        let generation = self.generation;
        // An undo puts back whose the places were, as well as the places.
        let placed_by = undo::PlacedBy::of(self.state.layout.as_ref().is_some_and(|l| l.by_hand));
        self.writing = true;
        let asked = self.host.call(
            NodeId(node),
            LayoutEdit {
                relay: slug,
                etag: Some(etag),
                change,
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let result = asked.await;
            let _ = this.update(cx, |p, cx| {
                if p.generation != generation {
                    return;
                }
                p.writing = false;
                let saved = p.in_flight.take();
                match result {
                    Ok(v) => {
                        p.forget_refused(saved.as_ref());
                        let etag = v.etag.clone();
                        // The saved layout says whose places these are.
                        p.state.set_layout(v.layout, v.etag);
                        if reframe {
                            p.canvas.reopen();
                        }
                        let entry = undo::Entry {
                            label: "move".into(),
                            steps: vec![undo::Step::Layout(reverse, placed_by)],
                        };
                        p.history.wrote(undo::Version {
                            rev,
                            layout: Some(etag),
                        });
                        p.history.record(entry);
                    }
                    Err(error) => p.say_not_saved(&what, &error.message, saved),
                }
                // A staffing pick made while the places were writing goes
                // on its seat now, whichever way the write went.
                p.staff_picked_meanwhile(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    /// The board's New menu, beside where it was right-clicked: a card
    /// of each kind, placed there.
    fn open_canvas_menu(&mut self, at: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let Some(relay) = self.state.relay.as_ref() else {
            return;
        };
        let (x, y) = self.canvas.world(at);
        let page = cx.entity().downgrade();
        let rows = new_card_items(
            x.round() as i64,
            y.round() as i64,
            relay.input_cards.is_empty(),
        )
        .map(|(label, patch)| {
            let page = page.clone();
            MenuRow::new(label, move |_, cx| {
                let _ = page.update(cx, |p, cx| {
                    p.write_board(patch.clone(), WriteMode::Edit, cx)
                });
            })
        })
        .collect();
        // Where it was pressed: on the board, that is where the card goes.
        self.host.menu_on(rows, Spot::point(at), cx);
    }
}

/// When the board is fitted to its room: once its layout is in (`ready`),
/// reshaped on a resize unless someone `placed` its cards, and shown as a
/// run shows it while `running`.
#[derive(Clone, Copy)]
struct Fitting {
    /// Its layout is read, so it can be framed.
    ready: bool,
    /// Framed, so it can be drawn.
    drawn: bool,
    placed: bool,
    running: bool,
}

#[allow(clippy::too_many_arguments)]
fn wires(
    t: &ahjo_app_kit::theme::Theme,
    board: &board::Board,
    view: View,
    loose: Option<((f32, f32), (f32, f32))>,
    entity: gpui::WeakEntity<RelaysPage>,
    generation: u64,
    findings: &[(ahjo_relays_contract::Finding, bool)],
    fitting: Fitting,
) -> impl IntoElement {
    let Fitting {
        ready: ready_to_fit,
        drawn,
        placed,
        running,
    } = fitting;
    let list = board.wires.clone();
    let errors: std::collections::HashSet<_> = findings
        .iter()
        .filter(|(_, error)| *error)
        .map(|(finding, _)| finding.card_id.clone())
        .collect();
    let accent = t.accent;
    let (work, fail, error) = (t.wire, t.fail, t.error);
    let grid = (
        ahjo_app_kit::theme::alpha(t.text, DOT_ALPHA),
        ahjo_app_kit::theme::alpha(t.text, GRID_ALPHA),
    );
    let bounds = view.bounds.clone();
    canvas(
        |_, _, _| (),
        boundary::paint(move |b: Bounds<Pixels>, _, window, cx| {
            let before = bounds.get();
            bounds.set((
                f32::from(b.origin.x),
                f32::from(b.origin.y),
                f32::from(b.size.width),
                f32::from(b.size.height),
            ));
            // A panel opening beside the canvas narrows it: draw again so
            // the card being edited is brought back into view. The board
            // itself stays where it is, so nothing moves under the pointer
            // when the panel closes.
            let resized = (before.2, before.3) != (bounds.get().2, bounds.get().3);
            // A board nobody placed is laid out for the room it has, so a
            // new window size lays it out and frames it again. Placed, it
            // stays put; and what comes and goes around the board in the
            // same window (a panel, the to-do under it) moves no card.
            let size = window.viewport_size();
            let now = (f32::from(size.width), f32::from(size.height));
            let was = view.window.replace(now);
            if was != now && was.0 > 0. && !placed {
                let entity = entity.clone();
                cx.defer(move |cx| {
                    let _ = entity.update(cx, |page, cx| {
                        page.canvas.reopen();
                        cx.notify();
                    });
                });
            }
            if resized && view.follow.is_some() {
                let entity = entity.clone();
                cx.defer(move |cx| {
                    let _ = entity.update(cx, |_, cx| cx.notify());
                });
            }
            // A zoom while the board was read counts as fitted, and it is
            // still to be framed.
            if ready_to_fit && !(view.fitted && view.framed) {
                let entity = entity.clone();
                cx.defer(move |cx| {
                    let _ = entity.update(cx, |page, cx| {
                        if page.generation == generation
                            && !(page.canvas.fitted && page.canvas.framed)
                        {
                            // Laid out for the board as it now is, and
                            // framed so.
                            let frozen = page.run.frozen.clone().filter(|_| running);
                            if let Some(m) = frozen.or_else(|| page.state.relay.clone()) {
                                page.canvas.laid = Some(page.canvas.room());
                                let board = page.shown_board(&m, running, cx);
                                page.canvas.open(&board, board::READABLE, false);
                                page.canvas.framed |= page.canvas.fitted;
                                // An empty board has no Flow beside it, so
                                // its room is no other board's.
                                let has_cards = !board.cards.is_empty();
                                if !running && has_cards && !page.is_card_panel_open() {
                                    page.state.set_room(page.canvas.room());
                                }
                            }
                            if page.canvas.fitted {
                                cx.notify();
                            }
                        }
                    });
                });
            }
            if !drawn {
                return;
            }
            let z = view.zoom;
            let at = |p: (f32, f32)| {
                point(
                    b.origin.x + px(p.0 * z + view.pan.0),
                    b.origin.y + px(p.1 * z + view.pan.1),
                )
            };
            paint_grid(window, b, &view, grid);
            for w in &list {
                let picked = view.wire.as_ref() == Some(&w.id);
                let colour = if picked {
                    accent
                } else if errors.contains(&w.id) {
                    error
                } else {
                    // A fail is red all the way, back or out; a pass is
                    // green where the gate splits, and the way on after.
                    match w.route.as_str() {
                        "fail" => fail,
                        _ => work,
                    }
                };
                paint_wire(
                    window,
                    w,
                    &at,
                    z,
                    colour,
                    if picked { WIRE * 2. } else { WIRE },
                );
            }
            if let Some((from, to)) = loose {
                let (a, end) = (at(from), at(to));
                let reach = px(((to.0 - from.0).abs() / 2.).max(CURVE_REACH) * z);
                let mut path =
                    PathBuilder::stroke(px(EDGE)).dash_array(&[px(DASH_LONG), px(DASH_LONG)]);
                path.move_to(a);
                path.cubic_bezier_to(end, point(a.x + reach, a.y), point(end.x - reach, end.y));
                if let Ok(path) = path.build() {
                    window.paint_path(path, accent);
                }
            }
        }),
    )
    .absolute()
    .inset_0()
    .size_full()
}

fn paint_wire(
    window: &mut Window,
    w: &board::Wire,
    at: &impl Fn((f32, f32)) -> Point<Pixels>,
    z: f32,
    colour: Hsla,
    width: f32,
) {
    let dash = DASH_LONG * z.clamp(0.35, 1.);
    let mut path = PathBuilder::stroke(px(width));
    // A loop back is dashed.
    if w.back {
        path = path.dash_array(&[px(dash * 1.2), px(dash)]);
    }
    let points: Vec<_> = w.points.iter().map(|p| at(*p)).collect();
    rounded(&mut path, &points, px(board::CORNER * z));
    if let Ok(path) = path.build() {
        window.paint_path(path, colour);
    }
}

const MINI_WIDTH: f32 = 72.;
/// Both lines of its row.
const MINI_HEIGHT: f32 = 40.;
/// The least a card is drawn, however long its board.
const MINI_MARK: f32 = 2.5;
/// The small graph never draws larger than a tenth of the board.
const MINI_ZOOM_MAX: f32 = 0.1;
/// At list size, only the card silhouettes and wires survive.
pub(super) fn miniature(
    t: &ahjo_app_kit::theme::Theme,
    board: std::rc::Rc<board::Board>,
) -> impl IntoElement {
    // Kinds differ by shape, not colour: the colours that mean something
    // (DESIGN.md) would say a board needs the user or runs when it does not.
    // A fail wire keeps the failed colour, as on the full board.
    let (work, fail, step, gate, end) = (t.dim, t.fail, t.text2, t.text, t.text2);
    canvas(
        |_, _, _| (),
        boundary::paint(move |b: Bounds<Pixels>, _, window, _| {
            let (x, y, w, h) = board::extent(&board);
            let (width, height) = (f32::from(b.size.width), f32::from(b.size.height));
            let z = ((width - MINI_MARK) / w)
                .min((height - MINI_MARK) / h)
                .min(MINI_ZOOM_MAX);
            let at = |(a, d): (f32, f32)| {
                point(
                    b.origin.x + px(width / 2. + (a - x - w / 2.) * z),
                    b.origin.y + px(height / 2. + (d - y - h / 2.) * z),
                )
            };
            for wire in &board.wires {
                paint_wire(
                    window,
                    wire,
                    &at,
                    z,
                    if wire.route == "fail" { fail } else { work },
                    WIRE,
                );
            }
            for c in &board.cards {
                // As on the board: a gate is its gatehouse on the way
                // through, and an end the mark its name stands beside.
                let (x, y, w, h) = match c.kind {
                    board::Kind::Gate => {
                        let f = board::gate_frame("");
                        let line = c.y + f.line_y;
                        let (from, to) = (at((c.x, line)), at((c.x + c.w, line)));
                        let way = Bounds::new(from, gpui::size(to.x - from.x, px(WIRE)));
                        window.paint_quad(gpui::fill(way, work));
                        (c.x + f.house.x, c.y + f.house.y, f.house.w, f.house.h)
                    }
                    board::Kind::End => (c.x, c.y, c.h, c.h),
                    _ => (c.x, c.y, c.w, c.h),
                };
                let centre = at((x + w / 2., y + h / 2.));
                let w = (w * z).max(MINI_MARK);
                let h = (h * z).max(MINI_MARK);
                let (colour, radius) = match c.kind {
                    board::Kind::Gate => (gate, 0.),
                    board::Kind::Step => (step, size::RADIUS_TAG / 2.),
                    board::Kind::End => (end, h / 2.),
                    _ => (work, h / 2.),
                };
                let bounds = Bounds::new(
                    point(centre.x - px(w / 2.), centre.y - px(h / 2.)),
                    gpui::size(px(w), px(h)),
                );
                window.paint_quad(gpui::fill(bounds, colour).corner_radii(px(radius)));
            }
        }),
    )
    .flex_none()
    .w(px(MINI_WIDTH))
    .h(px(MINI_HEIGHT))
}

/// A course of straight runs, its corners rounded to `radius` (less where a
/// run is too short for it).
fn rounded(path: &mut PathBuilder, points: &[Point<Pixels>], radius: Pixels) {
    let Some(first) = points.first() else { return };
    path.move_to(*first);
    for i in 1..points.len().saturating_sub(1) {
        let (a, p, b) = (points[i - 1], points[i], points[i + 1]);
        let len =
            |u: Point<Pixels>, v: Point<Pixels>| f32::from(u.x - v.x).hypot(f32::from(u.y - v.y));
        let (into, out) = (len(a, p), len(p, b));
        if into < 0.5 || out < 0.5 {
            continue;
        }
        let r = f32::from(radius).min(into / 2.).min(out / 2.);
        let toward = |from: Point<Pixels>, to: Point<Pixels>, d: f32, len: f32| {
            point(
                from.x + (to.x - from.x) * (d / len),
                from.y + (to.y - from.y) * (d / len),
            )
        };
        path.line_to(toward(p, a, r, into));
        path.curve_to(toward(p, b, r, out), p);
    }
    if let Some(last) = points.last().filter(|_| points.len() > 1) {
        path.line_to(*last);
    }
}

/// Archon's grid under the board: faint lines every `GRID` and a dot every
/// `DOT`, in the board's space so they pan and zoom with it.
fn paint_grid(window: &mut Window, b: Bounds<Pixels>, view: &View, (dot, line): (Hsla, Hsla)) {
    let z = view.zoom;
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    let first = |pan: f32, step: f32| (pan.rem_euclid(step * z)) - step * z;
    let mut x = first(view.pan.0, GRID);
    while x < w {
        window.paint_quad(gpui::fill(
            Bounds::new(
                point(b.origin.x + px(x), b.origin.y),
                gpui::size(px(1.), b.size.height),
            ),
            line,
        ));
        x += GRID * z;
    }
    let mut y = first(view.pan.1, GRID);
    while y < h {
        window.paint_quad(gpui::fill(
            Bounds::new(
                point(b.origin.x, b.origin.y + px(y)),
                gpui::size(b.size.width, px(1.)),
            ),
            line,
        ));
        y += GRID * z;
    }
    // Too far out, the dots would be a haze: the lines alone then.
    if DOT * z < 10. {
        return;
    }
    let d = DOT_SIZE.max(1.);
    let mut y = first(view.pan.1, DOT);
    while y < h {
        let mut x = first(view.pan.0, DOT);
        while x < w {
            window.paint_quad(
                gpui::fill(
                    Bounds::new(
                        point(b.origin.x + px(x - d / 2.), b.origin.y + px(y - d / 2.)),
                        gpui::size(px(d), px(d)),
                    ),
                    dot,
                )
                .corner_radii(px(d / 2.)),
            );
            x += DOT * z;
        }
        y += DOT * z;
    }
}

/// What choosing a gate's judge does.
type OnJudge = Rc<dyn Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App)>;
/// The node's agents, which give a seat the settings it leaves to them.
type Catalog<'a> = Option<&'a ahjo_harness_contract::agents::ListedSavedAgents>;

/// What a seat runs on once its agent's settings fill what it leaves out.
fn settings(seat: &ahjo_relays_contract::Seat, catalog: Catalog) -> SeatSettings {
    seat.settings(catalog.and_then(|c| c.agents.iter().find(|a| a.id == seat.agent)))
}

/// What a card says. A step: its number, its name, and who works it. The
/// start: a play control. A gate: its question, what it asks, and who
/// answers. An end: its name.
fn card_face(
    t: &ahjo_app_kit::theme::Theme,
    relay: &Relay,
    card: &board::Card,
    z: f32,
    run: Option<Option<crate::store::run_state::CardState>>,
    (on_judge, tries): (Option<OnJudge>, Option<(String, Hsla)>),
    catalog: Catalog,
) -> Div {
    match card.kind {
        board::Kind::Step => {
            let Some(f) = relay.steps.iter().find(|f| f.id == card.id) else {
                return div();
            };
            step_face(t, relay, f, z, run, catalog)
        }
        // The start is its play control, drawn by the card itself.
        board::Kind::Input | board::Kind::Limit => div(),
        board::Kind::Gate => {
            let Some(g) = relay.gates.iter().find(|g| g.id == card.id) else {
                return div();
            };
            gate_face(
                t,
                relay,
                g,
                run,
                z,
                (answerer(t, relay, &g.id, z, on_judge, catalog), tries),
            )
        }
        board::Kind::End => {
            let Some(e) = relay.ends.iter().find(|e| e.id == card.id) else {
                return div();
            };
            let colour = if e.outcome == EndOutcome::Rejected {
                t.fail
            } else {
                t.pass
            };
            div()
                .size_full()
                .flex()
                .items_center()
                .gap(px(GAP * z))
                .pl(px(board::PORT * z))
                .child(
                    div()
                        .size(px(END_MARK * z))
                        .flex_none()
                        .rounded_full()
                        .border_2()
                        .border_color(colour)
                        // The one end that leads somewhere: out to Desk.
                        .when(e.outcome == EndOutcome::Desk, |d| {
                            d.flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(size::TINY * z))
                                .text_color(colour)
                                .child("↗")
                        }),
                )
                .child(
                    div()
                        .text_size(px(CARD_TEXT * z))
                        .text_color(t.text)
                        .truncate()
                        .child(e.title.clone()),
                )
                .when(
                    e.outcome == EndOutcome::Desk && !e.title.to_lowercase().contains("desk"),
                    |d| {
                        d.child(
                            div()
                                .flex_none()
                                .text_size(px(size::SMALL * z))
                                .text_color(t.text2)
                                .child("Desk"),
                        )
                    },
                )
        }
    }
}

fn step_face(
    t: &ahjo_app_kit::theme::Theme,
    relay: &Relay,
    f: &ahjo_relays_contract::Step,
    z: f32,
    run: Option<Option<crate::store::run_state::CardState>>,
    catalog: Catalog,
) -> Div {
    let number = flow::build(relay).numbers.get(&f.id).copied();
    let top = div()
        .flex()
        .items_baseline()
        .gap(px(GAP * z))
        .when_some(number, |d, n| {
            d.child(
                div()
                    .flex_none()
                    .text_size(px(CARD_SMALL * z))
                    .text_color(t.dim)
                    .child(n.to_string()),
            )
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(TITLE_SIZE * z))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.text)
                .child(f.title.clone()),
        )
        .children(cap_of(relay, &f.id).map(|cap| {
            div()
                .flex_none()
                .text_size(px(CARD_SMALL * z))
                .text_color(t.text2)
                .child(cap)
        }));
    // An orchestrated step's lead over its workers; peers all on one row.
    let lead: Vec<_> = match f.formation {
        Formation::Orchestrated => f.seats.iter().filter(|s| s.lead).collect(),
        Formation::Peer => vec![],
        _ => f.seats.iter().collect(),
    };
    let mut who = div().flex().items_center().gap(px(SEAT_PAD * z)).min_w_0();
    if f.is_command() {
        // No seat: the command it runs, in the terminal's face, cut to one
        // line.
        let selector = format!("canvas-command-{}", f.id);
        who = who.child(
            div()
                .debug_selector(move || selector.clone())
                .min_w_0()
                .truncate()
                .font_family(ahjo_app_kit::theme::FAMILY)
                .text_size(px(CARD_SMALL * z))
                .text_color(t.text2)
                .child(format!("$ {}", f.command.trim())),
        );
    }
    for s in &lead {
        who = who.child(seat(t, s, z, catalog));
    }
    if lead.is_empty() && f.formation != Formation::Peer && !f.is_command() {
        who = who.child(empty_seat(t, z));
    }
    let mut face = div()
        .size_full()
        .flex()
        .flex_col()
        .justify_center()
        .gap(px(HEAD_PAD * z))
        .px(px(CARD_PAD * z))
        .child(top)
        .child(who);
    if board::pooled(f.formation) {
        let crew: Vec<_> = f.seats.iter().filter(|s| !s.lead).collect();
        face = face.child(crew_row(t, &crew, f.formation, z, catalog));
    }
    if let Some(state) = run {
        let (word, colour) = state_words(t, state);
        face = face.child(
            div()
                .flex()
                .items_center()
                .gap(px(TAB_GAP * z))
                .text_size(px(CARD_SMALL * z))
                .text_color(colour)
                .child(div().size(px(TAB_GAP * z)).rounded_full().bg(colour))
                .child(word),
        );
    }
    face
}

/// One seat: its harness's mark, the agent's name, and its effort where it
/// is not the usual.
fn seat(
    t: &ahjo_app_kit::theme::Theme,
    s: &ahjo_relays_contract::Seat,
    z: f32,
    catalog: Catalog,
) -> Div {
    let settings = settings(s, catalog);
    if settings.harness.is_unset() && s.agent.is_empty() {
        return empty_seat(t, z);
    }
    let selector = format!(
        "canvas-seat-{}-{}-{}",
        crate::store::words::seat_label(s),
        crate::store::words::agent_name(&s.agent),
        crate::store::words::harness_name(settings.harness.as_str())
    );
    div()
        .debug_selector(move || selector.clone())
        .flex()
        .items_center()
        .gap(px(TAB_GAP * z))
        .min_w_0()
        .text_size(px(CARD_SMALL * z))
        .text_color(t.text2)
        .children(harness_mark(settings.harness.as_str(), t.text, t.text2, z))
        .child(div().truncate().child(seat_name(s)))
        .when(
            !matches!(settings.effort, Effort::Unset | Effort::Medium),
            |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_color(t.dim)
                        .child(settings.effort.as_str()),
                )
            },
        )
}

pub(super) fn seat_name(s: &ahjo_relays_contract::Seat) -> String {
    if s.agent.trim().is_empty() {
        crate::store::words::seat_label(s).to_owned()
    } else {
        crate::store::words::agent_name(&s.agent)
    }
}

/// A seat nobody works yet: Archon's dashed ring with a plus.
fn empty_seat(t: &ahjo_app_kit::theme::Theme, z: f32) -> Div {
    div()
        .size(px(SEAT * z))
        .flex_none()
        .rounded_full()
        .border_1()
        .border_dashed()
        .border_color(t.dim)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(CARD_SMALL * z))
        .text_color(t.dim)
        .child("+")
}

/// An orchestrated step's workers, under its lead: their marks stacked, and
/// who they are.
fn crew_row(
    t: &ahjo_app_kit::theme::Theme,
    crew: &[&ahjo_relays_contract::Seat],
    kind: Formation,
    z: f32,
    catalog: Catalog,
) -> Div {
    let mut marks = div().flex().items_center();
    for (i, s) in crew.iter().enumerate() {
        let harness = settings(s, catalog).harness;
        let mark = if harness.is_unset() {
            empty_seat(t, z)
        } else {
            div()
                .size(px(SEAT * z))
                .flex_none()
                .rounded_full()
                .bg(t.raised)
                .border_1()
                .border_color(t.surface)
                .flex()
                .items_center()
                .justify_center()
                .children(harness_mark(
                    harness.as_str(),
                    t.text,
                    t.text2,
                    z * BADGE_SCALE,
                ))
        };
        marks = marks.child(mark.when(i > 0, |d| d.ml(px(-SEAT / 3. * z))));
    }
    let names: Vec<String> = crew.iter().map(|s| seat_name(s)).collect();
    let same = names.windows(2).all(|w| w[0] == w[1]);
    let words = match (names.first(), same) {
        (Some(name), true) if names.len() > 1 => format!("{} × {name}", names.len()),
        _ => names.join(", "),
    };
    div()
        .flex()
        .items_center()
        .gap(px(TAB_GAP * z))
        .pl(px(if kind == Formation::Peer {
            0.
        } else {
            CARD_PAD * z
        }))
        .text_size(px(CARD_SMALL * z))
        .text_color(t.text2)
        .child(marks)
        .child(div().truncate().child(words))
}

/// A step's or a gate's cap in time or tokens, said where it applies.
fn cap_of(relay: &Relay, id: &str) -> Option<String> {
    let caps: Vec<String> = relay
        .limits
        .iter()
        .filter(|l| l.scope == id)
        .flat_map(|l| {
            l.seconds
                .map(|s| format!("⏱ {}", crate::store::words::span(s)))
                .into_iter()
                .chain(l.tokens.map(|n| format!("{}k tokens", n / 1000)))
        })
        .collect();
    (!caps.is_empty()).then(|| caps.join(" · "))
}

/// Who answers a gate: its judge's seat, or You.
fn answerer(
    t: &ahjo_app_kit::theme::Theme,
    relay: &Relay,
    gate: &str,
    z: f32,
    on_judge: Option<OnJudge>,
    catalog: Catalog,
) -> Div {
    let flow = flow::build(relay);
    let g = relay.gates.iter().find(|g| g.id == gate);
    let judge = flow
        .judge_of
        .iter()
        .find(|(_, of)| of.as_str() == gate)
        .and_then(|(judge, _)| relay.steps.iter().find(|f| f.id == *judge));
    let mut who = div().flex().items_center().gap(px(SEAT_PAD * z)).min_w_0();
    let judged = match judge.and_then(|f| f.seats.first()) {
        Some(s) => Some(seat(t, s, z, catalog)),
        None if g.is_some_and(|g| g.kinds.contains(&GateKind::Judge)) => Some(empty_seat(t, z)),
        None => None,
    };
    if let Some(judged) = judged {
        who = match on_judge {
            Some(open) => {
                let selector = format!("canvas-judge-{gate}");
                who.child(
                    div()
                        .id(SharedString::from(selector.clone()))
                        .debug_selector(move || selector.clone())
                        .min_w_0()
                        .cursor_pointer()
                        .rounded(px(size::RADIUS * z))
                        .hover(|d| d.bg(t.raised))
                        .tooltip(kit::tip("Edit the judge"))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |e, window, cx| open(e, window, cx))
                        .child(judged),
                )
            }
            None => who.child(judged),
        };
    }
    if g.is_some_and(|g| g.kinds.contains(&GateKind::Code)) {
        who = who.child(
            div()
                .text_size(px(CARD_SMALL * z))
                .text_color(t.text2)
                .child(">_ check"),
        );
    }
    if g.is_some_and(|g| g.kinds.contains(&GateKind::User)) {
        who = who.child(
            div()
                .flex()
                .items_center()
                .gap(px(TAB_GAP * z))
                .text_size(px(CARD_SMALL * z))
                .text_color(t.needs)
                .child(
                    div()
                        .size(px(SEAT * z * BADGE_SCALE))
                        .rounded_full()
                        .border_2()
                        .border_color(t.needs),
                )
                .child("You"),
        );
    }
    if let Some(cap) = cap_of(relay, gate) {
        who = who.child(
            div()
                .text_size(px(CARD_SMALL * z))
                .text_color(t.text2)
                .child(cap),
        );
    }
    who
}

/// A gate's number and title, numbered like the steps so the count has
/// no gap where a gate is.
fn gate_title(
    t: &ahjo_app_kit::theme::Theme,
    relay: &Relay,
    g: &ahjo_relays_contract::Gate,
    z: f32,
) -> Div {
    let number = flow::build(relay).numbers.get(&g.id).copied();
    div()
        .min_w_0()
        .flex()
        .items_baseline()
        .gap(px(GAP * z))
        .when_some(number, |d, n| {
            d.child(
                div()
                    .flex_none()
                    .text_size(px(CARD_SMALL * z))
                    .text_color(t.dim)
                    .child(n.to_string()),
            )
        })
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(px(CARD_TEXT * z))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.text)
                .child(g.title.clone()),
        )
}

/// A gate's condition in its card, up to `CRITERION_MOST` lines at zoom `z`:
/// the rest on hover.
#[derive(IntoElement)]
struct Criterion {
    gate: String,
    words: String,
    colour: Hsla,
    z: f32,
}

impl RenderOnce for Criterion {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let Self {
            gate,
            words,
            colour,
            z,
        } = self;
        let line = board::criterion_line(z, window.scale_factor());
        let cut = board::wrapped_lines(&words, gate_art::MEASURE_W) > board::CRITERION_MOST;
        div()
            .id(SharedString::from(format!("canvas-criterion-{gate}")))
            .min_w_0()
            .line_clamp(board::CRITERION_MOST)
            .text_ellipsis()
            .text_size(px(board::CRITERION_SIZE * z))
            .line_height(px(line))
            .text_color(colour)
            .when(cut, |d| d.tooltip(kit::tip(words.clone())))
            .child(words)
    }
}

thread_local! {
    /// Each gate's picture, by what it shows.
    static GATE_ART: std::cell::RefCell<std::collections::HashMap<String, std::sync::Arc<gpui::Image>>> =
        Default::default();
}

/// A colour as 0xRRGGBB, for drawn art.
fn rgb(c: Hsla) -> u32 {
    let c = gpui::Rgba::from(c);
    let b = |v: f32| (v.clamp(0., 1.) * 255.).round() as u32;
    (b(c.r) << 16) | (b(c.g) << 8) | b(c.b)
}

/// A gate drawn as a gate: its picture and, joined to it, the card with the
/// question and who answers; its ports clear of both, and the loop's tries
/// beside the fail's drop. It is shut, deciding, open or barred as the run
/// has it.
fn gate_face(
    t: &ahjo_app_kit::theme::Theme,
    relay: &Relay,
    g: &ahjo_relays_contract::Gate,
    run: Option<Option<CardState>>,
    z: f32,
    (who, tries): (Div, Option<(String, Hsla)>),
) -> Div {
    let f = board::gate_frame(&g.criterion);
    let state = run.flatten();
    let edge = match state {
        Some(CardState::Done) => t.done,
        Some(CardState::Failed | CardState::Blocked) => t.error,
        Some(CardState::Running) => t.running,
        Some(CardState::Waiting) => t.needs,
        _ => t.divider,
    };
    // The gate's icon, as the attempts have it: shut until it has passed.
    let icon = match state {
        Some(CardState::Done) => Outcome::Pass,
        Some(CardState::Running | CardState::Waiting) => Outcome::Judging,
        _ => Outcome::Fail,
    };
    let icon_colour = if state.is_some() { edge } else { t.text2 };
    let moment = match state {
        Some(CardState::Done) => gate_art::Moment::Passed,
        Some(CardState::Failed) => gate_art::Moment::Failed,
        Some(CardState::Running | CardState::Waiting) => gate_art::Moment::Deciding,
        _ => gate_art::Moment::Plan,
    };
    let wired = |port: &str| {
        let from = format!("{}:{port}", g.id);
        relay.wires.iter().any(|c| c.from == from)
    };
    let wiring = gate_art::Wiring {
        pass: wired("pass"),
        fail: wired("fail"),
        user: g.kinds.contains(&GateKind::User),
    };
    let ink = gate_art::Ink {
        bg: rgb(t.bg),
        text: rgb(t.text),
        wire: rgb(t.wire),
        quiet: rgb(t.dim),
        pass: rgb(t.pass),
        fail: rgb(t.fail),
        needs: rgb(t.needs),
        running: rgb(t.running),
    };
    let key = format!("{moment:?} {wiring:?} {ink:?} {}", f.h);
    let image = GATE_ART.with(|art| {
        art.borrow_mut()
            .entry(key)
            .or_insert_with(|| {
                let svg = gate_art::svg(ink, &f, wiring, moment, GATE_ART_SCALE);
                std::sync::Arc::new(gpui::Image::from_bytes(
                    gpui::ImageFormat::Svg,
                    svg.into_bytes(),
                ))
            })
            .clone()
    });
    let (w, o, c) = (f.words, f.who, f.card);
    let arrives = relay.wires.iter().any(|c| c.to == format!("{}:in", g.id));
    let taken = |is_taken: bool, colour: Hsla| if is_taken { colour } else { t.dim };
    let ports = [
        ("in", (0., f.line_y), arrives, t.wire),
        (
            "pass",
            (f.w, f.line_y),
            wiring.pass,
            taken(moment != gate_art::Moment::Failed, t.pass),
        ),
        (
            "fail",
            (f.fail_x, f.h),
            wiring.fail,
            taken(moment != gate_art::Moment::Passed, t.fail),
        ),
    ]
    .map(|(port, (x, y), is_wired, colour)| {
        let selector = format!("gate-port-{}:{port}", g.id);
        div()
            .debug_selector(move || selector.clone())
            .absolute()
            .left(px((x - board::PORT / 2.) * z))
            .top(px((y - board::PORT / 2.) * z))
            .size(px(board::PORT * z))
            .rounded_full()
            .border_2()
            .border_color(colour)
            .bg(if is_wired { colour } else { t.surface })
    });
    let selector = format!("gate-content-{}", g.id);
    div()
        .size_full()
        .relative()
        .child(gpui::img(image).absolute().top_0().left_0().size_full())
        .children(ports)
        .child(
            div()
                .debug_selector(move || selector.clone())
                .absolute()
                .left(px(c.x * z))
                .top(px(c.y * z))
                .w(px(c.w * z))
                .h(px(c.h * z))
                .border_1()
                .border_color(edge)
                .bg(t.surface)
                .shadow_sm()
                .rounded(px(size::RADIUS * z)),
        )
        .child(
            div()
                .absolute()
                .left(px(w.x * z))
                .top(px(w.y * z))
                .w(px(w.w * z))
                .h(px(w.h * z))
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(gate_art::TITLE_H * z))
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(TAB_GAP * z))
                        .child(attempts_grid::glyph_in(icon, icon_colour, CARD_TEXT * z))
                        .child(gate_title(t, relay, g, z)),
                )
                .child(Criterion {
                    gate: g.id.clone(),
                    words: g.criterion.clone(),
                    colour: t.text2,
                    z,
                }),
        )
        .child(
            who.absolute()
                .left(px(o.x * z))
                .top(px(o.y * z))
                .w(px(o.w * z))
                .h(px(o.h * z)),
        )
        .when_some(tries, |d, (words, colour)| {
            let r = f.tries;
            let selector = format!("gate-tries-{}: {words}", g.id);
            d.child(
                div()
                    .debug_selector(move || selector.clone())
                    .absolute()
                    .left(px(r.x * z))
                    .top(px(r.y * z))
                    .w(px(r.w * z))
                    .h(px(r.h * z))
                    .flex()
                    .items_center()
                    .text_size(px(CARD_SMALL * z))
                    .text_color(colour)
                    .whitespace_nowrap()
                    .child(words),
            )
        })
}

/// Where a gate's fail sends the work back to, and the limit that caps how
/// often: None when failing ends the run instead.
pub(super) fn back_loop<'a>(
    relay: &'a Relay,
    gate: &str,
) -> Option<(String, Option<&'a ahjo_relays_contract::Limit>)> {
    let from = format!("{gate}:fail");
    let to = relay.wires.iter().find(|c| c.from == from)?.to.clone();
    let target = to.split(':').next()?.to_owned();
    if !relay.steps.iter().any(|f| f.id == target) {
        return None;
    }
    let limit = relay
        .limits
        .iter()
        .find(|l| l.scope == target && l.attempts.is_some());
    Some((target, limit))
}

/// What a gate's fail exit says: how often the loop may go round, or
/// which try a run is on. The flag is true on the last try.
pub(super) fn tries_words(relay: &Relay, gate: &str, now: Option<i64>) -> Option<(String, bool)> {
    let (_, limit) = back_loop(relay, gate)?;
    let most = limit.and_then(|l| l.attempts);
    Some(match (now, most) {
        (Some(n), Some(r)) => (format!("↺ attempt {n} of {r}"), n >= r),
        (Some(n), None) => (format!("↺ attempt {n}"), false),
        (None, Some(r)) => (format!("↺ up to {r} attempts"), false),
        (None, None) => ("↺ until it passes".into(), false),
    })
}

fn state_words(
    t: &ahjo_app_kit::theme::Theme,
    state: Option<crate::store::run_state::CardState>,
) -> (&'static str, Hsla) {
    use crate::store::run_state::CardState;
    match state {
        Some(CardState::Done) => ("done", t.done),
        Some(CardState::Running) => ("running", t.running),
        // Waiting on its inputs, or on an answer at a gate an older node left
        // open: the gate's own panel says which.
        Some(CardState::Waiting) => ("waiting", t.needs),
        Some(CardState::Blocked) => ("blocked", t.error),
        Some(CardState::Failed) => ("failed", t.error),
        Some(CardState::Canceled) => ("stopped", t.dim),
        None => ("not reached", t.dim),
    }
}

const CLAUDE: &str = "M20.998 10.949H24v3.102h-3v3.028h-1.487V20H18v-2.921h-1.487V20H15v-2.921H9V20H7.488v-2.921H6V20H4.487v-2.921H3V14.05H0V10.95h3V5h17.998v5.949zM6 10.949h1.488V8.102H6v2.847zm10.51 0H18V8.102h-1.49v2.847z";
const CODEX: &str = "M8.086.457a6.105 6.105 0 013.046-.415c1.333.153 2.521.72 3.564 1.7a.117.117 0 00.107.029c1.408-.346 2.762-.224 4.061.366l.063.03.154.076c1.357.703 2.33 1.77 2.918 3.198.278.679.418 1.388.421 2.126a5.655 5.655 0 01-.18 1.631.167.167 0 00.04.155 5.982 5.982 0 011.578 2.891c.385 1.901-.01 3.615-1.183 5.14l-.182.22a6.063 6.063 0 01-2.934 1.851.162.162 0 00-.108.102c-.255.736-.511 1.364-.987 1.992-1.199 1.582-2.962 2.462-4.948 2.451-1.583-.008-2.986-.587-4.21-1.736a.145.145 0 00-.14-.032c-.518.167-1.04.191-1.604.185a5.924 5.924 0 01-2.595-.622 6.058 6.058 0 01-2.146-1.781c-.203-.269-.404-.522-.551-.821a7.74 7.74 0 01-.495-1.283 6.11 6.11 0 01-.017-3.064.166.166 0 00.008-.074.115.115 0 00-.037-.064 5.958 5.958 0 01-1.38-2.202 5.196 5.196 0 01-.333-1.589 6.915 6.915 0 01.188-2.132c.45-1.484 1.309-2.648 2.577-3.493.282-.188.55-.334.802-.438.286-.12.573-.22.861-.304a.129.129 0 00.087-.087A6.016 6.016 0 015.635 2.31C6.315 1.464 7.132.846 8.086.457zm-.804 7.85a.848.848 0 00-1.473.842l1.694 2.965-1.688 2.848a.849.849 0 001.46.864l1.94-3.272a.849.849 0 00.007-.854l-1.94-3.393zm5.446 6.24a.849.849 0 000 1.695h4.848a.849.849 0 000-1.696h-4.848z";
const GROK: &str = "M18.54 30.58L34.496 18.786C35.278 18.206 36.396 18.432 36.77 19.33C38.73 24.068 37.854 29.76 33.95 33.668C30.048 37.576 24.616 38.432 19.652 36.48L14.23 38.994C22.008 44.316 31.452 43 37.354 37.088C42.036 32.4 43.486 26.01 42.13 20.248L42.142 20.262C40.176 11.798 42.626 8.414 47.642 1.496C47.762 1.332 47.882 1.168 48 1L41.398 7.61V7.59L18.534 30.584M15.246 33.446C9.662 28.106 10.626 19.844 15.388 15.078C18.91 11.552 24.682 10.112 29.72 12.228L35.13 9.728C34.0055 8.90083 32.7752 8.22817 31.472 7.728C28.1956 6.38699 24.5958 6.04479 21.1254 6.74442C17.655 7.44405 14.4689 9.15428 11.968 11.66C6.902 16.732 5.308 24.532 8.044 31.188C10.088 36.162 6.738 39.68 3.364 43.232C2.166 44.492 0.966 45.75 0 47.082L15.24 33.452";
/// Antigravity's arch, drawn for this mark.
const ANTIGRAVITY: &str =
    "M1 21C5 21 6.5 3 12 3s7 18 11 18h-5.5c-1.9 0-2.9-10-5.5-10s-3.6 10-5.5 10z";
/// A freehand stroke, drawn for Freehand's mark.
const FREEHAND: &str = "M2 19.5C4.6 12 7.2 4 10.6 4c3.2 0 1.6 11.5 4.3 11.5C17.4 15.5 18.6 7 22 7v3c-1.6 0-2.7 8.5-7.1 8.5-4.4 0-3.4-11.5-4.3-11.5C8.9 7 6.9 13.4 4.9 20.5z";
thread_local! { static MARKS: std::cell::RefCell<std::collections::HashMap<String, std::sync::Arc<gpui::Image>>> = std::cell::RefCell::new(std::collections::HashMap::new()); }
pub(super) fn harness_mark(
    harness: &str,
    text: Hsla,
    secondary: Hsla,
    z: f32,
) -> Option<gpui::AnyElement> {
    let (path, fill, view) = match harness {
        "claude-code" | "claude" => (CLAUDE, "#D97757".to_owned(), "0 0 24 24"),
        "grok-build" | "grok" => {
            let c = gpui::Rgba::from(text);
            (
                GROK,
                format!(
                    "#{:02x}{:02x}{:02x}",
                    (c.r * 255.).round() as u8,
                    (c.g * 255.).round() as u8,
                    (c.b * 255.).round() as u8
                ),
                "0 0 48 48",
            )
        }
        "antigravity" | "agy" => {
            let c = gpui::Rgba::from(text);
            (
                ANTIGRAVITY,
                format!(
                    "#{:02x}{:02x}{:02x}",
                    (c.r * 255.).round() as u8,
                    (c.g * 255.).round() as u8,
                    (c.b * 255.).round() as u8
                ),
                "0 0 24 24",
            )
        }
        "freehand" => {
            let c = gpui::Rgba::from(text);
            (
                FREEHAND,
                format!(
                    "#{:02x}{:02x}{:02x}",
                    (c.r * 255.).round() as u8,
                    (c.g * 255.).round() as u8,
                    (c.b * 255.).round() as u8
                ),
                "0 0 24 24",
            )
        }
        "openai-codex" | "codex" => {
            let c = gpui::Rgba::from(text);
            (
                CODEX,
                format!(
                    "#{:02x}{:02x}{:02x}",
                    (c.r * 255.).round() as u8,
                    (c.g * 255.).round() as u8,
                    (c.b * 255.).round() as u8
                ),
                "0 0 24 24",
            )
        }
        "shell" => {
            return Some(
                div()
                    .text_size(px(PAD * z))
                    .text_color(secondary)
                    .child(">_")
                    .into_any_element(),
            );
        }
        _ => return None,
    };
    let key = format!("{harness}:{fill}");
    let image=MARKS.with(|marks|marks.borrow_mut().entry(key).or_insert_with(|| {
        let svg=format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="96" viewBox="{view}"><path fill="{fill}" fill-rule="evenodd" clip-rule="evenodd" d="{path}"/></svg>"#);
        std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Svg,svg.into_bytes()))
    }).clone());
    Some(
        gpui::img(image)
            .size(px(CARD_TEXT * z))
            .flex_none()
            .into_any_element(),
    )
}

/// Whether any gate in the relay waits on the user.
pub(super) fn asks_you(relay: &Relay) -> bool {
    relay
        .gates
        .iter()
        .any(|gate| gate.kinds.contains(&GateKind::User))
}

impl RelaysPage {
    /// Add a card where it can be seen: in free space in view, or beside
    /// the board and brought into view when the view is full.
    /// A step comes after the one being edited, else after the last step
    /// nothing follows yet, else after the Input: wired, so the common
    /// case needs no wiring by hand.
    pub(super) fn add_card(&mut self, kind: board::Kind, cx: &mut Context<Self>) {
        let left = self.card_left.take();
        let after = left.clone();
        if self.leaves_first(move |p, cx| {
            p.card_left = after;
            p.add_card(kind, cx);
        }) {
            return;
        }
        let editing = (self.editor.as_ref().map(|e| e.id.as_str())).or(left.as_deref());
        let after = match (kind, self.state.relay.as_ref()) {
            (board::Kind::Step, Some(m)) => step_after(m, editing),
            // A Limit caps the step being edited, else the last step.
            (board::Kind::Limit, Some(m)) => editing
                .filter(|id| m.steps.iter().any(|f| f.id == *id))
                .map(str::to_owned)
                .or_else(|| m.steps.last().map(|f| f.id.clone())),
            _ => None,
        };
        self.place_card(kind, after.as_deref(), cx);
    }

    /// Add the step that comes after `card`, to its right, wired from it.
    fn next_step(&mut self, card: &str, cx: &mut Context<Self>) {
        self.place_card(board::Kind::Step, Some(card), cx);
    }

    fn place_card(&mut self, kind: board::Kind, after: Option<&str>, cx: &mut Context<Self>) {
        let beside = after.map(str::to_owned);
        if self.leaves_first(move |p, cx| p.place_card(kind, beside.as_deref(), cx)) {
            return;
        }
        if self.is_saving() {
            let after = after.map(str::to_owned);
            self.wait(waiting::Waiting::Place { kind, after });
            return;
        }
        self.place_now(kind, after, WriteMode::Edit, cx);
    }
    pub(super) fn place_now(
        &mut self,
        kind: board::Kind,
        after: Option<&str>,
        mode: WriteMode,
        cx: &mut Context<Self>,
    ) {
        let Some(relay) = self.state.relay.clone() else {
            return;
        };
        let layout = self
            .state
            .layout
            .as_ref()
            .map(|l| l.cards.clone())
            .unwrap_or_default();
        let b = board::board(&relay, &flow::build(&relay), &layout, false);
        let size = board::new_size(kind);
        let beside = after.and_then(|id| b.cards.iter().find(|c| c.id == id));
        let room = 0.;
        let spot = beside
            .and_then(|c| {
                let region = (c.x + c.w, c.y - size.1, size.0 * 3., size.1 * 3. + c.h);
                board::free_spot(&b, region, size, room)
            })
            .or_else(|| {
                self.canvas
                    .visible()
                    .and_then(|v| board::free_spot(&b, v, size, room))
            })
            .unwrap_or_else(|| {
                if b.cards.is_empty() {
                    (FIT_MARGIN, FIT_MARGIN)
                } else {
                    let (x, y, w, _) = board::extent(&b);
                    (x + w + FIT_MARGIN, y)
                }
            });
        self.canvas.show((spot.0, spot.1, size.0, size.1));
        let (x, y) = (spot.0 as i64, spot.1 as i64);
        let patch = place_patch(kind, after, x, y);
        if matches!(
            kind,
            board::Kind::Step | board::Kind::End | board::Kind::Limit
        ) {
            self.new_step = Some((kind, beside.and_then(|c| leaving_port(&relay, &c.id))));
        }
        self.write_board(patch, mode, cx);
        if self.writing {
            let after = after.map(str::to_owned);
            self.in_flight = Some(waiting::Waiting::Place { kind, after });
        } else {
            self.new_step = None;
        }
    }

    /// After a write: a step or End that was being added now exists, so
    /// wire it from the card it follows; a step opens for editing. A limit
    /// has no card on the board, so the step it caps opens on it.
    pub(super) fn created_step(&mut self, before: &Relay, cx: &mut Context<Self>) {
        let Some((kind, from)) = self.new_step.take() else {
            return;
        };
        if kind == board::Kind::End {
            let end = self.state.relay.as_ref().and_then(|m| {
                m.ends
                    .iter()
                    .find(|e| !before.ends.iter().any(|b| b.id == e.id))
                    .map(|e| e.id.clone())
            });
            if let (Some(from), Some(end)) = (from, end) {
                let to = Some(format!("{end}:in"));
                // Part of adding it, not a change of its own.
                self.canvas_wire(from, None, to, WriteMode::Queued, cx);
                self.wires_new = self.writing;
            }
            return;
        }
        if kind == board::Kind::Limit {
            let limit = self.state.relay.as_ref().and_then(|m| {
                m.limits
                    .iter()
                    .find(|l| !before.limits.iter().any(|b| b.id == l.id))
                    .map(|l| (l.id.clone(), l.scope.clone()))
            });
            if let Some((limit, step)) = limit {
                self.edit_step(&step, cx);
                self.editor_more = true;
                self.select_limit(&limit, cx);
            }
            return;
        }
        let Some(step) = self.state.relay.as_ref().and_then(|m| {
            m.steps
                .iter()
                .find(|f| !before.steps.iter().any(|b| b.id == f.id))
                .cloned()
        }) else {
            return;
        };
        // Open it before wiring: the editor waits for no write. Its name is
        // what the user gives it first, so the keyboard goes there.
        self.edit_step(&step.id, cx);
        if self.editor.as_ref().is_some_and(|ed| ed.id == step.id) {
            self.step_added = Some(step.id.clone());
            self.names_step = true;
        }
        if let (Some(from), Some(port)) = (from, step.inputs.first()) {
            let to = format!("{}:{}", step.id, port.id);
            self.canvas_wire(from, None, Some(to), WriteMode::Queued, cx);
            self.wires_new = self.writing;
        }
    }

    /// The "+" beside a card: add the step that comes next.
    fn canvas_next(
        &self,
        t: &ahjo_app_kit::theme::Theme,
        card: &board::Card,
        view: &View,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let z = view.zoom();
        let side = size::CONTROL * z.max(ZOOM_MIN * 2.);
        let (x, y) = view.position(card.x + card.w, card.y);
        let id = card.id.clone();
        let end_id = card.id.clone();
        let selector = format!("canvas-next-{id}");
        let end_selector = format!("canvas-end-{id}");
        let next = div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .size(px(side))
            .rounded_full()
            .border_1()
            .border_color(t.accent)
            .bg(t.raised)
            .text_color(t.accent)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|d| d.bg(t.accent).text_color(t.bg))
            .tooltip(kit::tip("Add the next step"))
            .child("+")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |page, _, _, cx| page.next_step(&id, cx)));
        // Ending the relay here is as near as adding a step.
        let end = div()
            .id(SharedString::from(end_selector.clone()))
            .debug_selector(move || end_selector.clone())
            .h(px(side))
            .px(px(TAB_GAP * z.max(ZOOM_MIN * 2.)))
            .rounded_full()
            .border_1()
            .border_color(t.divider)
            .bg(t.raised)
            .text_color(t.text2)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|d| d.border_color(t.accent).text_color(t.accent))
            .tooltip(kit::tip("End the relay here"))
            .child("End")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |page, _, _, cx| {
                page.place_card(board::Kind::End, Some(&end_id), cx)
            }));
        div()
            .absolute()
            .left(px(x + GAP * z + board::PORT * z / 2.))
            .top(px(y))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(TAB_GAP * z.max(ZOOM_MIN * 2.)))
            .child(next)
            .child(end)
            .into_any_element()
    }
}

/// The port a next step is wired from: an Input card's, a step's first
/// output, or a gate's pass.
/// The card a new step follows: the one being edited when a step can follow
/// it, else the last step nothing follows yet, else an Input nothing follows.
fn step_after(m: &Relay, editing: Option<&str>) -> Option<String> {
    let open =
        |id: &str| leaving_port(m, id).is_some_and(|port| !m.wires.iter().any(|c| c.from == port));
    editing
        .filter(|id| leaving_port(m, id).is_some())
        .map(str::to_owned)
        .or_else(|| {
            m.steps
                .iter()
                .rev()
                .find(|f| open(&f.id))
                .map(|f| f.id.clone())
        })
        .or_else(|| {
            m.input_cards
                .iter()
                .find(|c| open(&c.id))
                .map(|c| c.id.clone())
        })
}

fn leaving_port(m: &Relay, card: &str) -> Option<String> {
    if m.input_cards.iter().any(|c| c.id == card) {
        return Some(format!("{card}:out"));
    }
    if let Some(f) = m.steps.iter().find(|f| f.id == card) {
        return f.outputs.first().map(|p| format!("{card}:{}", p.id));
    }
    m.gates
        .iter()
        .any(|g| g.id == card)
        .then(|| format!("{card}:pass"))
}

fn wire_patch(from: &str, lifted: Option<&str>, to: Option<&str>) -> Option<RelayChange> {
    let from = from.to_owned();
    Some(match (lifted, to) {
        (None, None) => return None,
        (Some(old), Some(to)) if old == to => return None,
        (None, Some(to)) => RelayChange::CreateWire {
            id: String::new(),
            from,
            to: to.into(),
            join_if_occupied: true,
        },
        (Some(old), Some(to)) => RelayChange::MoveWire {
            from,
            previous_to: old.into(),
            to: to.into(),
            join_if_occupied: true,
            remove_previous_input: false,
        },
        (Some(old), None) => RelayChange::DeleteWire {
            from,
            to: old.into(),
        },
    })
}

fn new_card_items(
    x: i64,
    y: i64,
    show_input: bool,
) -> impl Iterator<Item = (&'static str, RelayChange)> {
    [
        ("Input card", new_input(x, y)),
        ("Solo step", new_step(Formation::Solo, "New step", x, y)),
        (
            "Orchestrated step",
            new_step(Formation::Orchestrated, "New step", x, y),
        ),
        ("Gate", new_gate("Review gate", x, y)),
        ("Limit", new_limit("", x, y)),
        ("End · done", new_end("Done", EndOutcome::Done, x, y)),
        (
            "End · rejected",
            new_end("Rejected", EndOutcome::Rejected, x, y),
        ),
        (
            "End · Desk ask",
            new_end("Desk ask", EndOutcome::Desk, x, y),
        ),
    ]
    .into_iter()
    .skip(usize::from(!show_input))
}

fn place_patch(kind: board::Kind, after: Option<&str>, x: i64, y: i64) -> RelayChange {
    match kind {
        board::Kind::Input => new_input(x, y),
        board::Kind::Step => new_step(Formation::Solo, "New step", x, y),
        board::Kind::Gate => new_gate("New gate", x, y),
        board::Kind::End => new_end("End", EndOutcome::Done, x, y),
        board::Kind::Limit => new_limit(after.unwrap_or_default(), x, y),
    }
}

fn new_input(x: i64, y: i64) -> RelayChange {
    RelayChange::CreateInputCard {
        title: "Input".into(),
        goal: String::new(),
        files: vec![],
        user_channel: UserChannel::Unset,
        x,
        y,
    }
}

fn new_step(kind: Formation, title: &str, x: i64, y: i64) -> RelayChange {
    RelayChange::CreateStep {
        formation: kind,
        title: title.into(),
        x,
        y,
    }
}

fn new_gate(title: &str, x: i64, y: i64) -> RelayChange {
    RelayChange::CreateGate {
        title: title.into(),
        kinds: vec![GateKind::Judge],
        criterion: String::new(),
        check: String::new(),
        check_version: String::new(),
        check_value: String::new(),
        files: vec![],
        x,
        y,
    }
}

fn new_end(title: &str, outcome: EndOutcome, x: i64, y: i64) -> RelayChange {
    RelayChange::CreateEnd {
        title: title.into(),
        outcome,
        x,
        y,
    }
}

// New limits start at three attempts and, when placed after a card, cover it.
fn new_limit(target: &str, x: i64, y: i64) -> RelayChange {
    RelayChange::CreateLimit {
        title: "Limit".into(),
        scope: target.into(),
        attempts: Some(3),
        seconds: None,
        warn_seconds: None,
        tokens: None,
        when_spent: WhenSpent::Fail,
        x,
        y,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canvas_card_and_wire_patches_decode() {
        let menu: Vec<_> = new_card_items(10, 20, true).collect();
        assert_eq!(menu.len(), 8);
        for (_, patch) in menu {
            super::super::assert_patch_decodes(&patch);
        }
        for kind in [
            board::Kind::Input,
            board::Kind::Step,
            board::Kind::Gate,
            board::Kind::End,
            board::Kind::Limit,
        ] {
            super::super::assert_patch_decodes(&place_patch(kind, Some("step"), 10, 20));
        }
        for (lifted, to) in [
            (None, Some("step:in")),
            (Some("step:in"), Some("end:in")),
            (Some("step:in"), None),
        ] {
            super::super::assert_patch_decodes(&wire_patch("input:out", lifted, to).unwrap());
        }
    }

    #[test]
    fn a_new_step_follows_the_edited_card_else_the_open_end_of_the_flow() {
        let relay: Relay = serde_json::from_value(serde_json::json!({
            "input_card": [{"id": "inp"}],
            "step": [
                {"id": "a", "input": [{"id": "in"}], "output": [{"id": "out"}]},
                {"id": "b", "input": [{"id": "in"}], "output": [{"id": "out"}]}
            ],
            "end": [{"id": "end", "outcome": "done"}],
            "wire": [
                {"id": "e1", "from": "inp:out", "to": "a:in"},
                {"id": "e2", "from": "a:out", "to": "b:in"}
            ]
        }))
        .unwrap();
        assert_eq!(step_after(&relay, Some("a")).as_deref(), Some("a"));
        assert_eq!(step_after(&relay, Some("end")).as_deref(), Some("b"));
        assert_eq!(step_after(&relay, None).as_deref(), Some("b"));
        let fresh: Relay =
            serde_json::from_value(serde_json::json!({"input_card": [{"id": "inp"}]})).unwrap();
        assert_eq!(step_after(&fresh, None).as_deref(), Some("inp"));
    }

    #[test]
    fn a_gate_counts_the_tries_of_the_step_it_sends_back_to() {
        let relay: Relay = serde_json::from_value(serde_json::json!({
            "step": [{"id": "fix", "input": [{"id": "in"}], "output": [{"id": "out"}]}],
            "gate": [{"id": "review", "kinds": ["user"]}, {"id": "ship", "kinds": ["user"]}],
            "end": [{"id": "held", "outcome": "rejected"}],
            "limit": [{"id": "three", "scope": "fix", "attempts": 3, "when_spent": "fail"}],
            "wire": [
                {"id": "e1", "from": "fix:out", "to": "review:in"},
                {"id": "e2", "from": "review:fail", "to": "fix:in"},
                {"id": "e3", "from": "ship:fail", "to": "held:in"}
            ]
        }))
        .unwrap();
        let words = |now| tries_words(&relay, "review", now);
        assert_eq!(words(None), Some(("↺ up to 3 attempts".into(), false)));
        assert_eq!(words(Some(2)), Some(("↺ attempt 2 of 3".into(), false)));
        assert_eq!(words(Some(3)), Some(("↺ attempt 3 of 3".into(), true)));
        // A fail that ends the run starts no loop.
        assert_eq!(tries_words(&relay, "ship", None), None);
    }
}
