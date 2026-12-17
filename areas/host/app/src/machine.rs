//! The machine: is it all right now. The verdict and what is wrong; its
//! load over the last day and eight days of hours (`load`); the disks as
//! bars; what is heavy while something is; and what happened today.

use crate::host_store::{self as store, DAY, Figure, State, Trouble, percent};
use crate::page::HostPage;
use crate::tokens;
use crate::view::title;
use ahjo_app_kit::{
    clock::hhmm,
    host::Node,
    hub::now_ms,
    theme::{Theme, size},
    widgets::{
        kit,
        pane::{self, Col},
    },
};
use gpui::{Context, Div, div, prelude::*, px, relative};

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

impl HostPage {
    /// How many things on a node's machine need looking at. Its processes
    /// are the Processes page's.
    pub(crate) fn trouble_count(&self, s: &State) -> usize {
        store::troubles(s, now_ms()).len()
    }

    pub(crate) fn machine(&self, t: &Theme, node: &Node, cx: &mut Context<Self>) -> Div {
        let id = node.id.as_str();
        let state = self.hosts.nodes.get(id).map(|n| &n.state);
        let head = pane::head(t).px(px(size::PAD));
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
            return frame(head.child(pane::title(t, title(node))), body);
        };
        let now = now_ms();
        let reference = store::reference(&node.device, &node.environment, s, now);
        let head = head.child(pane::title(t, title(node))).child(pane::send(
            t,
            "host-send",
            &self.host,
            reference,
        ));
        let troubles = store::troubles(s, now);
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(size::SECTION_GAP))
            .child(self.verdict(t, id, s, &troubles))
            .child(self.load_section(t, id, cx));
        if let Some(disks) = disks(t, s, &troubles) {
            body = body.child(disks);
        }
        // Named only while something weighs on the machine.
        let weighing = store::weighing(s.latest.as_ref().expect("a reading"));
        if !weighing.is_empty() {
            body = body.child(self.heavy(t, id, s, &weighing, cx));
        }
        if let Some(today) = today(t, s, now) {
            body = body.child(today);
        }
        frame(head, body)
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
        let share = d.usage().percent().unwrap_or(0.);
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
        let selector = format!("host-disk-{}-{}", d.name, percent(Some(share)));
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
                                .child(percent(Some(share))),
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
    Some(pane::section(t, "Disks").child(row))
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
