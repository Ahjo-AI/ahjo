//! The keys panel: every chord live now, searchable, each one a click
//! away. It opens with its own chord, Ctrl+Shift+K, which also answers
//! with shortcuts off, as a layer over the window.

use ahjo_app_kit::Host;
use ahjo_app_kit::capture;
use ahjo_app_kit::chords::{self, Chord, Row};
use ahjo_app_kit::frame::{self, Cover};
use ahjo_app_kit::theme::{size, theme};
use ahjo_app_kit::widgets::cursor::Step;
use ahjo_app_kit::widgets::field::{FieldEvent, TextField};
use ahjo_app_kit::widgets::pick::{Highlight, Pick, Rows};
use ahjo_app_kit::widgets::{kit, pane};
use gpui::{
    AnyElement, Context, Entity, FocusHandle, Focusable, Subscription, Window, div, prelude::*, px,
};

/// The panel's layer on the stack.
pub const LAYER: &str = "keys";
/// The panel, and its column of keys.
const PANEL_W: f32 = 680.;
const KEYS_W: f32 = 270.;

pub struct KeysPanel {
    host: Host,
    search: Entity<TextField>,
    chords: Vec<Chord>,
    /// Each chord's group, by its place in `names`.
    group: Vec<usize>,
    /// The groups' names, in the order the panel lists them.
    names: Vec<&'static str>,
    /// The lit row, by its chord: the first row shown until one is moved to.
    lit: Highlight<usize>,
    _search: Subscription,
}

impl KeysPanel {
    pub fn new(host: Host, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextField::new(cx, "Search shortcuts"));
        let sub = cx.subscribe_in(
            &search,
            window,
            |k: &mut Self, _, ev: &FieldEvent, window, cx| {
                let order: Vec<usize> = k.rows(cx).iter().map(|r| r.chord).collect();
                match ev {
                    FieldEvent::Changed => k.lit.set(None),
                    FieldEvent::Down | FieldEvent::Up => {
                        let at = k.lit_row(&order);
                        k.lit.set(at);
                        let by = if *ev == FieldEvent::Down { 1 } else { -1 };
                        k.lit.step(&order, Step::By(by));
                    }
                    FieldEvent::Submit => {
                        let at = k.lit_row(&order);
                        if let Some(row) = k.rows(cx).into_iter().find(|r| Some(r.chord) == at) {
                            k.pick(&row, window, cx);
                        }
                    }
                    _ => {}
                }
                cx.notify();
            },
        );
        Self {
            host,
            search,
            chords: vec![],
            group: vec![],
            names: vec![],
            lit: Highlight::new(),
            _search: sub,
        }
    }

    /// The chords it lists, under their groups' names in the order given;
    /// `fresh` clears the search.
    pub fn set_chords(
        &mut self,
        groups: Vec<(&'static str, Vec<Chord>)>,
        fresh: bool,
        cx: &mut Context<Self>,
    ) {
        self.chords.clear();
        self.group.clear();
        self.names.clear();
        for (g, (name, chords)) in groups.into_iter().enumerate() {
            self.names.push(name);
            self.group.extend(chords.iter().map(|_| g));
            self.chords.extend(chords);
        }
        if fresh {
            self.lit.set(None);
            self.search.update(cx, |f, cx| f.set("", false, cx));
        }
        cx.notify();
    }

    pub fn focus(&self, cx: &gpui::App) -> FocusHandle {
        self.search.read(cx).focus_handle(cx)
    }

    /// The rows that match the search, group by group: in the panel's
    /// order with nothing typed, else the group of the best match first,
    /// and best first within a group, so the first row is the best.
    fn rows(&self, cx: &gpui::App) -> Vec<Row> {
        let mut rows = chords::filter(&chords::rows(&self.chords), &self.search.read(cx).text);
        let mut rank = vec![usize::MAX; self.names.len()];
        for (at, r) in rows.iter().enumerate() {
            let g = self.group[r.chord];
            rank[g] = rank[g].min(at);
        }
        rows.sort_by_key(|r| rank[self.group[r.chord]]);
        rows
    }

    /// The lit row among `order`: the one moved to while it is shown, else
    /// the first.
    fn lit_row(&self, order: &[usize]) -> Option<usize> {
        self.lit.lit_in(order).or(order.first()).copied()
    }

    /// The panel closes and the chord runs, once this update is over, or once
    /// the window shows without the panel for one that takes its picture.
    fn pick(&mut self, row: &Row, window: &mut Window, cx: &mut Context<Self>) {
        let chord = &self.chords[row.chord];
        let (run, pictures) = (chord.run.clone(), chord.pictures);
        self.host.close_layer(LAYER, cx);
        if pictures {
            capture::once_shown(window, move |window, cx| run(window, cx));
        } else {
            window.defer(cx, move |window, cx| run(window, cx));
        }
    }

    fn row(&self, rows: &Rows<usize>, r: &Row, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx).clone();
        let keys = r.keys.clone();
        let lit = rows.is_lit(&r.chord);
        let label = r.label.clone();
        rows.row(r.chord)
            .debug_selector(move || format!("keys-row-{label}"))
            .h(px(size::ROW))
            .mx(px(size::ROW_INSET))
            .px(px(size::ROW_PAD - size::ROW_INSET))
            .flex()
            .items_center()
            .gap(px(size::HEAD_GAP))
            .rounded(px(size::RADIUS))
            .text_color(if lit { t.text } else { t.text2 })
            .child(pane::cell(r.label.clone()))
            .child({
                let of = format!("keys-of-{}-{keys}", r.label);
                div()
                    .debug_selector(move || of)
                    .w(px(KEYS_W))
                    .flex_none()
                    .child(keys)
            })
            .into_any_element()
    }
}

impl Render for KeysPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        // As tall as the kit lets a card over the window grow.
        let tallest = frame::card_tallest(Cover::Window, window.viewport_size().height);
        let rows = self.rows(cx);
        let order: Vec<usize> = rows.iter().map(|r| r.chord).collect();
        let picks = self
            .lit
            .rows(
                "keys-list",
                cx,
                cx.listener(|k, pick: &Pick<usize>, window, cx| match pick {
                    Pick::Point(chord) => {
                        if k.lit.point(*chord) {
                            cx.notify();
                        }
                    }
                    Pick::Take(chord) => {
                        let row = k.rows(cx).into_iter().find(|r| r.chord == *chord);
                        if let Some(row) = row {
                            k.pick(&row, window, cx);
                        }
                    }
                    Pick::Act(_) => {}
                }),
            )
            .lit(self.lit_row(&order))
            .keeps(&self.search.read(cx).focus_handle(cx));
        // The rows take what the window leaves; they scroll only when
        // they do not fit.
        let mut list = picks.scroll().flex_1().py(px(size::ROW_INSET));
        // Each group under its name; arrows and Enter move through the
        // rows alone.
        let mut group = None;
        for r in &rows {
            let g = self.group[r.chord];
            if group != Some(g) {
                let name = self.names[g];
                list = list.child(
                    pane::label(&t, name).debug_selector(move || format!("keys-group-{name}")),
                );
                group = Some(g);
            }
            list = list.child(self.row(&picks, r, cx));
        }
        if rows.is_empty() {
            list = list.child(pane::empty(&t, "No shortcut matches.", None));
        }
        // The columns' names.
        let head = div()
            .h(px(size::ROW))
            .px(px(size::ROW_PAD))
            .flex()
            .items_center()
            .gap(px(size::HEAD_GAP))
            .text_size(px(size::SMALL))
            .text_color(t.dim)
            .child(div().flex_1())
            .child(div().w(px(KEYS_W)).flex_none().child("Keys"));
        // In the shell's card, which draws its frame and close control.
        div().id("keys-panel").child(
            div()
                .w(px(PANEL_W))
                .max_h(tallest)
                .flex()
                .flex_col()
                .child(div().p(px(size::HEAD_PAD)).child(self.search.clone()))
                .child(kit::rule(&t))
                .child(head)
                .child(list)
                // Zoom is no chord but the same everywhere it applies.
                .child(kit::rule(&t))
                .child(
                    div()
                        .debug_selector(|| "keys-zoom".into())
                        .px(px(size::ROW_PAD))
                        .py(px(size::HEAD_GAP))
                        .text_size(px(size::SMALL))
                        .text_color(t.dim)
                        .child(ahjo_app_kit::zoom::HINT),
                ),
        )
    }
}
