//! The machine: is it all right now. The verdict and what is wrong; then
//! its load filling the page (`load`), what is heavy while something is
//! and what happened today, beside a narrow column of the other parts
//! (the software, heavy's jobs, the disks), each a few lines that open it
//! in full.

use crate::host_store::{self as store, DAY, Figure, State, Trouble, percent};
use crate::page::HostPage;
use crate::software_store::{self, Mark, NodeSoftware};
use crate::tokens;
use crate::view::title;
use ahjo_app_kit::{
    clock::hhmm,
    host::Node,
    hub::now_ms,
    popup::{self, OpensPopupOnClick, Popup, Spot},
    theme::{Theme, size, theme},
    widgets::{
        kit,
        pane::{self, Col},
    },
};
use gpui::{Context, Div, Hsla, div, prelude::*, px, relative};

/// What is heavy: the program, where it runs, its CPU and memory.
const HEAVY: [Col; 4] = [
    Col::fill("Program"),
    Col::fill("Where"),
    Col::fixed("CPU", tokens::FIGURE_COL),
    Col::fixed("Memory", tokens::FIGURE_COL),
];
const EVENTS: [Col; 2] = [Col::fixed("At", tokens::TIME_COL), Col::fill("What")];
/// Events the machine shows: today's, newest first.
const EVENTS_SHOWN: usize = 5;
/// The disks' card: wide enough for two disks side by side.
const DISKS_CARD_W: f32 = 560.;

impl HostPage {
    /// How many things on a node's machine need looking at. Its processes
    /// are the Processes page's.
    pub(crate) fn trouble_count(&self, s: &State) -> usize {
        store::troubles(s, now_ms()).len()
    }

    /// The machine across the page, its node named in the head's title;
    /// `switcher`, beside the title, chooses another of several nodes.
    pub(crate) fn machine(
        &self,
        t: &Theme,
        node: &Node,
        switcher: Option<Div>,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = node.id.as_str();
        let state = self.hosts.nodes.get(id).map(|n| &n.state);
        let head = pane::head(t).px(px(size::PAD));
        // The title fills the head, unless other nodes' options stand
        // beside it and take the room.
        let name = pane::title(t, title(node));
        let head = match switcher {
            Some(others) => head.child(name.flex_none()).child(others),
            None => head.child(name),
        };
        let Some(s) = state.filter(|s| s.latest.is_some()) else {
            let mut errors = self.hosts.frame_errors(id).peekable();
            let body = if errors.peek().is_some() {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(size::LABEL_BOTTOM))
                    .children(
                        errors
                            .cloned()
                            .map(|error| pane::meta(t, error, Some(t.error))),
                    )
            } else {
                pane::empty(t, "Waiting for the first reading…", None).p_0()
            };
            return frame(head, body);
        };
        let now = now_ms();
        let reference = store::reference(&node.device, &node.environment, s, now);
        let head = head.child(pane::send(t, "host-send", &self.host, reference));
        let troubles = store::troubles(s, now);
        let mut main = div()
            .flex_grow(1.)
            .flex_shrink(1.)
            .flex_basis(px(size::MEASURE_MIN))
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(size::SECTION_GAP))
            .child(self.load_section(t, id, cx));
        // Named only while something weighs on the machine.
        let weighing = store::weighing(s.latest.as_ref().expect("a reading"));
        if !weighing.is_empty() {
            main = main.child(self.heavy(t, id, s, &weighing, cx));
        }
        if let Some(today) = today(t, s, now) {
            main = main.child(today);
        }
        let column = div()
            .debug_selector(|| "machine-column".into())
            .flex_none()
            .w(px(size::ASIDE))
            .flex()
            .flex_col()
            .gap(px(size::HEAD_PAD))
            .child(self.software_entry(t, id, cx))
            .children(self.heavy_entry(t, id, cx))
            .children(self.disks_entry(t, id, s, &troubles, cx));
        // The load fills the page; the column of the other parts stands
        // beside it, and above it where the two do not fit side by side.
        let parts = div()
            .w_full()
            .flex()
            .flex_wrap_reverse()
            // Wrapped in reverse, the cross axis runs up: its end is the
            // top, where both columns start.
            .items_end()
            .gap(px(size::SECTION_GAP))
            .child(main)
            .child(column);
        let body = div()
            .flex()
            .flex_col()
            .gap(px(size::SECTION_GAP))
            .child(self.verdict(t, id, s, &troubles))
            .child(parts);
        frame(head, body)
    }

    /// The software's entry in the column: a few lines, the whole reading
    /// in a card beside it when pressed.
    fn software_entry(&self, t: &Theme, node: &str, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let state = self.software.get(node);
        let lines: Vec<(Hsla, String)> = match state {
            Some(NodeSoftware { shown: Some(s), .. }) => {
                let mut lines: Vec<(Hsla, String)> = software_store::lines(s)
                    .into_iter()
                    .map(|l| {
                        let dot = match l.mark {
                            Mark::Look => t.needs,
                            Mark::Fine => t.done,
                            Mark::Unread => t.dim,
                        };
                        (dot, l.words)
                    })
                    .collect();
                if state.is_some_and(|s| s.error.is_some()) {
                    lines.truncate(software_store::LINES - 1);
                    lines.push((t.error, "Not read again".into()));
                }
                lines
            }
            Some(NodeSoftware { error: Some(e), .. }) => {
                vec![(t.error, format!("Not read: {e}"))]
            }
            _ => vec![(t.dim, "Reading…".into())],
        };
        let node = node.to_owned();
        let page = cx.entity();
        entry(t, "Software", lines).on_popup_click(move |spot, _, cx| {
            let node = node.clone();
            page.update(cx, |page, cx| {
                let view = popup::drawn(
                    &cx.entity(),
                    move |page, _, cx| page.software_card(&node, cx),
                    cx,
                );
                page.open_card(spot, crate::software::CARD_W, view.into(), cx);
            });
        })
    }

    /// Opens an entry's card beside the column, on its left, the entry
    /// outlined while it is open.
    pub(crate) fn open_card(
        &mut self,
        spot: Spot,
        width: f32,
        view: gpui::AnyView,
        cx: &mut Context<Self>,
    ) {
        let card = Popup::beside(spot.to_left(px(width)), view).focus(self.card_focus.clone());
        self.host.popup(card, cx);
    }

    /// The disks' entry in the column: each disk's fullness and what is
    /// free, their bars and how they moved in a card beside it when
    /// pressed.
    fn disks_entry(
        &self,
        t: &Theme,
        node: &str,
        s: &State,
        troubles: &[Trouble],
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        let r = s.latest.as_ref()?;
        if r.disks.is_empty() {
            return None;
        }
        let lines = r
            .disks
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let Some(share) = d.usage().percent() else {
                    return (t.dim, format!("{} not read", d.name));
                };
                let free = d.total.saturating_sub(d.used);
                let dot = if store::warns(troubles, Figure::Disk(i)) {
                    t.error
                } else {
                    t.done
                };
                let words = format!(
                    "{} {} full, {} free",
                    d.name,
                    percent(Some(share)),
                    store::bytes(free)
                );
                (dot, words)
            })
            .collect();
        let node = node.to_owned();
        let page = cx.entity();
        Some(entry(t, "Disks", lines).on_popup_click(move |spot, _, cx| {
            let node = node.clone();
            page.update(cx, |page, cx| {
                let view = popup::drawn(
                    &cx.entity(),
                    move |page, _, cx| page.disks_card(&node, cx),
                    cx,
                );
                page.open_card(spot, DISKS_CARD_W, view.into(), cx);
            });
        }))
    }

    /// The disks in full, for the card their entry opens.
    fn disks_card(&self, node: &str, cx: &gpui::App) -> Option<gpui::AnyElement> {
        let t = theme(cx).clone();
        let s = &self.hosts.nodes.get(node)?.state;
        let troubles = store::troubles(s, now_ms());
        let disks = disks(&t, s, &troubles)?;
        let head = div().text_size(px(size::TEXT)).child("Disks");
        Some(
            popup::card(
                &t,
                "machine-disks-card",
                &self.card_focus,
                head,
                disks,
                None,
                vec![],
            )
            .debug_selector(|| "machine-disks-card".into())
            .w(px(DISKS_CARD_W))
            .text_color(t.text)
            .into_any_element(),
        )
    }

    /// All right, or what is wrong: each trouble in the failed colour.
    fn verdict(&self, t: &Theme, id: &str, s: &State, troubles: &[Trouble]) -> Div {
        let r = s.latest.as_ref().expect("a reading");
        let unread_host = self.hosts.frame_errors(id).count();
        let n = troubles.len() + unread_host;
        let mut facts = vec![];
        if let Some(up) = r.uptime {
            facts.push(format!("Up {}", store::uptime(up)));
        }
        // The headline names what to look at; the lines under it say why.
        let mut names: Vec<String> = troubles
            .iter()
            .map(|x| match x.figure {
                Some(f) => f.name(Some(r)),
                None => x.text.clone(),
            })
            .collect();
        if unread_host > 0 {
            names.push("the host readings".into());
        }
        names.dedup();
        let (words, colour) = match n {
            0 => ("All right".to_string(), t.text),
            _ => (format!("Look at {}", store::listed(&names, 3)), t.error),
        };
        let mut out = div().flex().flex_col().gap(px(size::LABEL_BOTTOM)).child(
            div()
                .debug_selector(move || format!("host-verdict-{n}"))
                .flex()
                .flex_wrap()
                .items_baseline()
                .gap_x(px(size::HEAD_GAP * 2.))
                .child(kit::page_title(t, words).text_color(colour))
                .child(div().text_color(t.text2).child(facts.join(" · "))),
        );
        for trouble in troubles {
            let selector = format!("host-trouble-{}", trouble.text);
            out = out.child(
                div()
                    .debug_selector(move || selector)
                    .min_h(px(size::ROW))
                    .flex()
                    .items_center()
                    .text_color(t.error)
                    .child(ahjo_app_kit::widgets::select::label(
                        format!("trouble-{}", trouble.text),
                        trouble.text.clone(),
                    )),
            );
        }
        for text in self.hosts.frame_errors(id) {
            let selector = format!("host-trouble-{text}");
            out = out.child(
                // The reason names a path and a parse error: it wraps.
                div()
                    .debug_selector(move || selector)
                    .min_h(px(size::ROW))
                    .min_w_0()
                    .whitespace_normal()
                    .text_color(t.error)
                    .child(ahjo_app_kit::widgets::select::label(
                        format!("unread-{text}"),
                        text.clone(),
                    )),
            );
        }
        out
    }

    /// The programs that weigh on the machine, heaviest first.
    fn heavy(
        &self,
        t: &Theme,
        node: &str,
        s: &State,
        heavy: &[store::Heavy],
        cx: &mut Context<Self>,
    ) -> Div {
        let home = s.facts.user.as_deref().map(|u| match u {
            "root" => "/root".to_string(),
            u => format!("/home/{u}"),
        });
        let sessions: Vec<(String, String)> = self
            .sessions
            .as_ref()
            .map(|m| {
                m.read(cx)
                    .sessions
                    .iter()
                    .filter(|x| x.node == node)
                    .filter_map(|x| Some((x.name.clone(), x.cwd.clone()?)))
                    .collect()
            })
            .unwrap_or_default();
        let sessions: Vec<(&str, &str)> = sessions
            .iter()
            .map(|(n, c)| (n.as_str(), c.as_str()))
            .collect();
        let rows = store::sorted(heavy, Figure::Memory)
            .into_iter()
            .map(|h| {
                let selector = format!("host-heavy-{}", store::program(h));
                let place = store::place(h.cwd.as_deref(), &sessions, home.as_deref());
                pane::table_row(
                    t,
                    &HEAVY,
                    vec![
                        pane::cell(store::program(h))
                            .debug_selector(move || selector)
                            .into_any_element(),
                        pane::cell(place).text_color(t.text2).into_any_element(),
                        div()
                            .child(h.cpu.map_or_else(String::new, |c| percent(Some(c))))
                            .into_any_element(),
                        div().child(store::bytes(h.memory)).into_any_element(),
                    ],
                )
                .into_any_element()
            })
            .collect();
        pane::section(t, "Heavy now").child(pane::table(t, &HEAVY, rows))
    }
}

/// A part's entry in the column: its name, a few lines each with its
/// dot, pressed to open the part in full beside it.
pub(crate) fn entry(
    t: &Theme,
    title: &'static str,
    lines: Vec<(Hsla, String)>,
) -> gpui::Stateful<Div> {
    let named = format!("machine-entry-{title}");
    pane::tile(t, false)
        .id(title)
        .debug_selector(move || named)
        .cursor_pointer()
        .hover(|d| d.border_color(t.accent))
        .p(px(size::HEAD_PAD))
        .gap(px(size::POPUP_GAP * 1.5))
        .child(
            div()
                .flex()
                .items_center()
                .child(div().flex_1().child(kit::label(t, title)))
                .child(
                    div()
                        .text_size(px(size::SMALL))
                        .text_color(t.dim)
                        .child("more ›"),
                ),
        )
        .children(lines.into_iter().map(|(dot, words)| {
            let selector = format!("machine-line-{title}-{words}");
            div()
                .debug_selector(move || selector)
                .flex()
                .items_center()
                .gap(px(size::HEAD_GAP))
                .text_size(px(size::NOTE))
                .child(kit::state_dot(dot))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(t.text)
                        .child(words),
                )
        }))
}

/// The machine's detail: its head, and its body scrolling under it, as
/// wide as the page (the figures want the room a reading column would cut).
fn frame(head: Div, body: impl IntoElement) -> Div {
    pane::detail_frame(
        head,
        pane::scroll("host-detail")
            .absolute()
            .inset_0()
            .child(div().w_full().p(px(size::PAD)).child(body)),
    )
}

/// The disks: how full each is, what is free and how it moved over the
/// span; one nearly full in the failed colour.
fn disks(t: &Theme, s: &State, troubles: &[Trouble]) -> Option<Div> {
    let r = s.latest.as_ref()?;
    if r.disks.is_empty() {
        return None;
    }
    let end = r.at;
    let start = s
        .minutes
        .first()
        .map_or(end, |p| p.at)
        .max(end.saturating_sub(DAY));
    let mut row = div().flex().flex_wrap().gap(px(size::SECTION_GAP));
    for (i, d) in r.disks.iter().enumerate() {
        let warn = store::warns(troubles, Figure::Disk(i));
        // A disk whose use could not be read says so, never 0%.
        let read = d.usage().percent();
        let share = read.unwrap_or(0.);
        let shown = read.map_or_else(|| "not read".to_string(), |p| percent(Some(p)));
        let free = d.total.saturating_sub(d.used);
        let mut moved = format!("{} free", store::bytes(free));
        if let Some((grew, at)) = store::grew(s, i, start) {
            moved.push_str(&format!(
                " · {} since {}",
                store::change(grew, d.total),
                hhmm(at)
            ));
        }
        let ink = if warn { t.error } else { t.chart };
        let selector = format!("host-disk-{}-{shown}", d.name);
        row = row.child(
            div()
                .debug_selector(move || selector)
                .flex_1()
                .min_w(px(tokens::DISK_W))
                .max_w(px(tokens::DISK_W * 2.))
                .flex()
                .flex_col()
                .gap(px(size::LABEL_BOTTOM))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(size::HEAD_GAP))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(d.name.clone()),
                        )
                        .child(
                            div()
                                .text_color(if warn { t.error } else { t.text })
                                .child(shown),
                        ),
                )
                .child(
                    div()
                        .h(px(tokens::DISK_BAR_H))
                        .w_full()
                        .rounded(px(size::RADIUS))
                        .bg(t.raised)
                        .child(
                            div()
                                .h_full()
                                .w(relative(share / 100.))
                                .rounded(px(size::RADIUS))
                                .bg(ink),
                        ),
                )
                .child(
                    div()
                        .text_size(px(size::SMALL))
                        .text_color(t.text2)
                        .child(store::of(d.usage())),
                )
                .child(
                    div()
                        .text_size(px(size::SMALL))
                        .text_color(if warn { t.error } else { t.dim })
                        .child(moved),
                ),
        );
    }
    Some(row)
}

/// Today's events, newest first.
fn today(t: &Theme, s: &State, now: u64) -> Option<Div> {
    let today: Vec<_> = s
        .events
        .iter()
        .rev()
        .filter(|e| e.at + DAY > now)
        .take(EVENTS_SHOWN)
        .collect();
    if today.is_empty() {
        return None;
    }
    let rows = today
        .into_iter()
        .map(|e| {
            let selector = format!("host-event-{}", e.text);
            pane::table_row(
                t,
                &EVENTS,
                vec![
                    div().text_color(t.dim).child(hhmm(e.at)).into_any_element(),
                    div()
                        .debug_selector(move || selector)
                        .when(e.failure, |d| d.text_color(t.error))
                        .child(e.text.clone())
                        .into_any_element(),
                ],
            )
            .into_any_element()
        })
        .collect();
    Some(pane::section(t, "Today").child(pane::table(t, &EVENTS, rows)))
}
