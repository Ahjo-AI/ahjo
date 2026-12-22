//! The machine's load, one section of its own: the last day as two
//! stacked graphs on fixed scales (the processor of all its threads, the
//! Linux memory it has), who used them by group with
//! each group's split when pointed at, and eight days of hours as squares for the processor,
//! Linux and Windows memory, the graphics card and waiting for memory or
//! disk, after the machine now (`now`), their key behind an (i). Pointing
//! at an hour, on a graph or a square, shows it; pressing it opens the
//! hour minute by minute.
//!
//! It reads `load_show`: as the page comes forward and then at most every
//! few minutes while it shows, never the meter's series. Opening an hour
//! is the one ask that reads them, on the node.

use crate::load_store::{
    self as store, DAY, DAYS, HOUR, LastDay, Measure, NodeLoad, Opened, group_name,
};
use crate::page::HostPage;
use ahjo_app_kit::{
    clock::hhmm,
    hub::now_ms,
    popup::{self, Popup, Spot},
    theme::{Theme, size, theme},
    widgets::{
        chart::{self, Entry, Hour},
        kit, pane,
    },
};
use ahjo_core::NodeId;
use ahjo_host_contract::commands::{LoadShow, LoadShown};
use ahjo_host_contract::record::{HourLoad, LoadGroup, MinuteLoad};
use gpui::{AnyElement, App, Context, Div, IntoElement, SharedString, div, prelude::*, px};

/// The two graphs side by side down to this width each.
const GRAPH_MIN: f32 = 360.;
/// The dials and the grids: as many to a row as this fits, so five dials
/// stand side by side, and never more than three.
const CARD_MIN: f32 = 384.;
const ACROSS: usize = 3;
/// The top users an hour's popup names, and its width.
const TOP: usize = 5;
const HOUR_W: f32 = 340.;
/// The hour minute by minute: its width.
const MINUTES_W: f32 = 640.;

/// The zone the page runs in, which days and hours are told in.
fn zone() -> jiff::tz::TimeZone {
    jiff::tz::TimeZone::system()
}

pub(crate) fn card(t: &Theme, title: impl Into<SharedString>) -> Div {
    pane::tile(t, false)
        .p(px(size::PAD / 2.))
        .gap(px(size::POPUP_GAP * 2.))
        .child(kit::label(t, title))
}

fn pct(v: f32) -> String {
    if v > 0. && v < 1. {
        "<1%".into()
    } else {
        format!("{v:.0}%")
    }
}

impl HostPage {
    /// Asks a node for its load when it has none or it has stood too long.
    pub(crate) fn read_load(&mut self, node: &str, cx: &mut Context<Self>) {
        let now = now_ms();
        let state = self.load.nodes.entry(node.to_owned()).or_default();
        if !state.stale(now) {
            return;
        }
        state.reading = true;
        state.asked_at = now;
        let at = node.to_owned();
        let asked = self.host.call::<LoadShow>(
            NodeId(at.clone()),
            LoadShow {
                days: Some(DAYS + 1),
                hour: None,
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let answer = asked.await;
            let _ = this.update(cx, |s, cx| {
                let state = s.load.nodes.entry(at).or_default();
                state.reading = false;
                match answer {
                    Ok(shown) => {
                        state.shown = Some(shown);
                        state.error = None;
                    }
                    Err(e) => state.error = Some((e.code, e.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Asks for an hour minute by minute and opens it.
    fn open_hour(&mut self, node: &str, hour: u64, spot: Spot, cx: &mut Context<Self>) {
        let state = self.load.nodes.entry(node.to_owned()).or_default();
        state.opened = Some(Opened {
            hour,
            minutes: None,
        });
        let at = node.to_owned();
        let asked = self.host.call::<LoadShow>(
            NodeId(at.clone()),
            LoadShow {
                days: Some(1),
                hour: Some(hour),
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let answer = asked.await;
            let _ = this.update(cx, |s, cx| {
                if let Some(opened) = s
                    .load
                    .nodes
                    .get_mut(&at)
                    .and_then(|n| n.opened.as_mut())
                    .filter(|o| o.hour == hour)
                {
                    opened.minutes = Some(
                        answer
                            .map(|a| a.minutes.unwrap_or_default())
                            .map_err(|e| e.message),
                    );
                }
                cx.notify();
            });
        })
        .detach();
        let node = node.to_owned();
        let view = popup::drawn(
            &cx.entity(),
            move |page, _, cx| Some(page.minutes(&node, cx).into_any_element()),
            cx,
        );
        self.host.popup(Popup::beside(spot, view), cx);
    }

    /// The load section of a node's machine, `room` wide.
    pub(crate) fn load_section(
        &self,
        t: &Theme,
        node: &str,
        room: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let section = pane::section(t, "Load").debug_selector(|| "load".into());
        let state = self.load.nodes.get(node);
        let shown = state.and_then(|s| s.shown.as_ref());
        let beside = shown.is_some_and(|s| store::totals(s).1.is_some());
        // What the machine does now is told with or without its records.
        let now_card = self
            .now_card(t, node, beside, cx)
            .map(|c| c.size_full().into_any_element());
        let cards = |cards| pane::grid(room, CARD_MIN, ACROSS, cards);
        let Some(shown) = shown else {
            let words = match state.and_then(|s| s.error.as_ref()) {
                // A node that keeps no records has no load to show.
                Some((code, e)) if code == ahjo_host_contract::UNAVAILABLE => {
                    pane::meta(t, format!("No load recorded: {e}"), None)
                }
                Some((_, e)) => {
                    pane::meta(t, format!("The load could not be read: {e}"), Some(t.error))
                }
                None => pane::meta(t, "Reading the load…", None),
            };
            return section
                .gap(px(size::SECTION_GAP))
                .child(words)
                .child(cards(now_card.into_iter().collect()));
        };
        let notes: Vec<Div> = state
            .map(NodeLoad::notes)
            .unwrap_or_default()
            .into_iter()
            .map(|n| pane::meta(t, n.words, n.failure.then_some(t.error)))
            .collect();
        if state.is_some_and(NodeLoad::counting) {
            // Nothing summed yet: no day drawn as the machine off.
            return section
                .gap(px(size::SECTION_GAP))
                .children(notes)
                .child(cards(now_card.into_iter().collect()));
        }
        let now = now_ms();
        let zone = zone();
        let day = store::last_day(shown, now);
        let (linux, windows) = store::totals(shown);
        let threads = shown.threads;
        let page = cx.entity().downgrade();
        let ink = t.series;
        let graphs = div()
            .flex()
            .flex_wrap()
            .gap(px(size::SECTION_GAP))
            .child(
                card(
                    t,
                    format!("Last 24 hours · processor, of {threads} threads"),
                )
                .flex_1()
                .min_w(px(GRAPH_MIN))
                .child(self.pointed(
                    graph(t, "load-processor", &day, true, 100., |v| pct(*v)),
                    node,
                    day.start,
                    cx,
                )),
            )
            .child(
                card(
                    t,
                    match linux {
                        Some(total) => {
                            format!("Last 24 hours · Linux memory, of {}", store::gb(total))
                        }
                        None => "Last 24 hours · Linux memory".into(),
                    },
                )
                .flex_1()
                .min_w(px(GRAPH_MIN))
                .child(self.pointed(
                    graph(
                        t,
                        "load-memory",
                        &day,
                        false,
                        linux.unwrap_or(1) as f32,
                        |v| store::gb_fine(*v as u64),
                    ),
                    node,
                    day.start,
                    cx,
                )),
            );
        let entries: Vec<Entry> = LoadGroup::ALL
            .iter()
            .enumerate()
            .map(|(k, g)| Entry {
                name: group_name(*g).into(),
                ink: ink[k],
                split: true,
            })
            .collect();
        let at = node.to_owned();
        let legend = chart::legend("load-legend", entries, move |k, spot, _, cx| {
            let Some(group) = LoadGroup::ALL.get(k).copied() else {
                return;
            };
            let (page, at) = (page.clone(), at.clone());
            let _ = page.update(cx, |p, cx| {
                let view = popup::drawn(
                    &cx.entity(),
                    move |page, _, cx| page.group_split(&at, group, cx),
                    cx,
                );
                p.host.popup(Popup::beside(spot, view).until_leave(), cx);
            });
        });
        let labels: Vec<SharedString> = store::days(now, &zone)
            .into_iter()
            .map(|d| store::day_label(d, &zone).into())
            .collect();
        let mut grids: Vec<AnyElement> = now_card.into_iter().collect();
        for m in Measure::ALL {
            let squares = store::squares(shown, m, now, &zone);
            let rows: Vec<(SharedString, [Hour; 24])> =
                labels.iter().cloned().zip(squares).collect();
            let title = match (m, windows) {
                (Measure::Windows, Some(total)) => {
                    format!("Windows memory, of {} · hour's peak", store::gb(total))
                }
                _ => m.title().to_string(),
            };
            let (point_page, press_page) = (cx.entity().downgrade(), cx.entity().downgrade());
            let (point_node, press_node) = (node.to_owned(), node.to_owned());
            let (point_zone, press_zone) = (zone.clone(), zone.clone());
            let grid = chart::hour_grid(format!("load-grid-{}", m.key()), rows)
                .on_point(move |row, col, spot, _, cx| {
                    let told = store::square_hours(now, &point_zone, row, col);
                    let _ =
                        point_page.update(cx, |p, cx| p.point_hour(&point_node, told, spot, cx));
                })
                .on_press(move |row, col, window, cx| {
                    let Some(hour) = store::square_hour(now, &press_zone, row, col) else {
                        return;
                    };
                    let node = press_node.clone();
                    let spot = Spot::point(window.mouse_position());
                    let _ = press_page.update(cx, |p, cx| p.open_hour(&node, hour, spot, cx));
                });
            grids.push(
                card(t, title)
                    .debug_selector(move || format!("load-{}", m.key()))
                    .size_full()
                    .child(grid)
                    .into_any_element(),
            );
        }
        let page = cx.entity().downgrade();
        let key = chart::info("load-key", move |spot, _, cx| {
            let _ = page.update(cx, |p, cx| {
                let view = popup::drawn(
                    &cx.entity(),
                    |_, _, cx| {
                        let key = chart::key(theme(cx)).p(px(size::PAD / 2.));
                        Some(key.debug_selector(|| "load-key".into()).into_any_element())
                    },
                    cx,
                );
                p.host.popup(Popup::beside(spot, view).until_leave(), cx);
            });
        });
        let legend = div()
            .flex()
            .items_center()
            .gap(px(size::HEAD_GAP))
            .child(div().flex_1().min_w_0().child(legend))
            .child(key);
        section
            .gap(px(size::SECTION_GAP))
            .children(notes)
            .child(graphs)
            .child(legend)
            .child(cards(grids))
    }

    /// A graph of the last day's hours from `start`, each opening as its
    /// square does: its card when pointed at, minute by minute when
    /// pressed.
    fn pointed(
        &self,
        graph: chart::TimeStack,
        node: &str,
        start: u64,
        cx: &mut Context<Self>,
    ) -> chart::TimeStack {
        let (point_page, press_page) = (cx.entity().downgrade(), cx.entity().downgrade());
        let (point_node, press_node) = (node.to_owned(), node.to_owned());
        graph
            .on_point(move |i, spot, _, cx| {
                let told = vec![start + i as u64 * HOUR];
                let _ = point_page.update(cx, |p, cx| p.point_hour(&point_node, told, spot, cx));
            })
            .on_press(move |i, window, cx| {
                let hour = start + i as u64 * HOUR;
                let spot = Spot::point(window.mouse_position());
                let _ = press_page.update(cx, |p, cx| p.open_hour(&press_node, hour, spot, cx));
            })
    }

    /// Opens the card of an hour pointed at (`told`: both of an hour the
    /// clocks tell twice); a press on it then opens the hour.
    fn point_hour(&mut self, node: &str, told: Vec<u64>, spot: Spot, cx: &mut Context<Self>) {
        let Some(&hour) = told.first() else {
            return;
        };
        let at = node.to_owned();
        let view = popup::drawn(
            &cx.entity(),
            move |page, _, cx| page.hour_card(&at, &told, cx),
            cx,
        );
        let (page, node) = (cx.entity().downgrade(), node.to_owned());
        let card = Popup::beside(spot, view)
            .until_leave()
            .on_origin_click(move |window, cx| {
                let spot = Spot::point(window.mouse_position());
                let _ = page.update(cx, |p, cx| p.open_hour(&node, hour, spot, cx));
            });
        self.host.popup(card, cx);
    }

    /// A group's split over the last day, as its legend entry opens it.
    fn group_split(
        &mut self,
        node: &str,
        g: LoadGroup,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = theme(cx).clone();
        let shown = self.load.nodes.get(node)?.shown.as_ref()?;
        let parts = store::split(shown, g, now_ms());
        let total: f32 = parts.iter().map(|p| p.thread_hours).sum();
        let k = LoadGroup::ALL.iter().position(|x| *x == g).unwrap_or(0);
        let rows = parts
            .iter()
            .map(|p| {
                (
                    SharedString::from(p.name.clone()),
                    p.thread_hours,
                    SharedString::from(format!(
                        "{:.1} · {}",
                        p.thread_hours,
                        store::gb_fine(p.memory)
                    )),
                )
            })
            .collect();
        Some(
            chart::split(
                &t,
                format!("{} · last 24 hours", group_name(g)),
                format!("{total:.1} thread-hours of processor; memory on average"),
                t.series[k],
                rows,
            )
            .debug_selector(|| "load-split".into())
            .into_any_element(),
        )
    }

    /// An hour's card: its peaks, its problems and restarts, and who used
    /// the most. The hour the clocks tell twice has both, one after the
    /// other.
    fn hour_card(
        &mut self,
        node: &str,
        told: &[u64],
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = theme(cx).clone();
        let shown = self.load.nodes.get(node)?.shown.as_ref()?;
        let first = *told.first()?;
        let mut label = format!(
            "{} · {}–{}",
            store::day_label(first, &zone()),
            hhmm(first),
            hhmm(first + HOUR)
        );
        if told.len() > 1 {
            label.push_str(" · told twice, as the clocks went back");
        }
        let mut card = div()
            .w(px(HOUR_W))
            .p(px(size::PAD / 2.))
            .flex()
            .flex_col()
            .gap(px(size::POPUP_GAP))
            .debug_selector(|| "load-hour".into())
            .child(
                div()
                    .text_size(px(size::TEXT))
                    .text_color(t.text)
                    .child(label),
            );
        for (i, hour) in told.iter().enumerate() {
            if told.len() > 1 {
                let which = if i == 0 { "The first" } else { "The second" };
                card = card.child(kit::label(&t, which));
            }
            card = card.children(hour_figures(&t, shown, *hour));
        }
        let press = if told.len() > 1 {
            "Press for the first of the two minute by minute"
        } else {
            "Press for the hour minute by minute"
        };
        Some(
            card.child(kit::note(&t, press, Some(t.dim)))
                .into_any_element(),
        )
    }

    /// The hour opened minute by minute.
    fn minutes(&self, node: &str, cx: &App) -> Div {
        let t = theme(cx).clone();
        let shell = div()
            .w(px(MINUTES_W))
            .p(px(size::PAD / 2.))
            .flex()
            .flex_col()
            .gap(px(size::SECTION_GAP))
            .debug_selector(|| "load-minutes".into());
        let state: Option<&NodeLoad> = self.load.nodes.get(node);
        let Some(opened) = state.and_then(|s| s.opened.as_ref()) else {
            return shell;
        };
        let title = format!(
            "{} · {}–{}, minute by minute",
            store::day_label(opened.hour, &zone()),
            hhmm(opened.hour),
            hhmm(opened.hour + HOUR)
        );
        let shell = shell.child(
            div()
                .text_size(px(size::TEXT))
                .text_color(t.text)
                .child(title),
        );
        let minutes = match &opened.minutes {
            None => return shell.child(pane::meta(&t, "Reading the hour…", None)),
            Some(Err(e)) => return shell.child(pane::meta(&t, e.clone(), Some(t.error))),
            Some(Ok(m)) => m,
        };
        let shown = state.and_then(|s| s.shown.as_ref());
        let threads = shown.map_or(0, |s| s.threads);
        let linux = shown.and_then(|s| store::totals(s).0);
        let by_minute = |m: &[MinuteLoad], f: &dyn Fn(&MinuteLoad, usize) -> f32| {
            let mut layers: [Vec<Option<f32>>; 5] = Default::default();
            for i in 0..60u64 {
                let at = opened.hour + i * 60_000;
                let found = m.iter().find(|x| x.t / 60_000 * 60_000 == at);
                for (k, layer) in layers.iter_mut().enumerate() {
                    layer.push(found.map(|x| f(x, k)));
                }
            }
            layers
        };
        let processor = by_minute(minutes, &|m, k| m.processor_by[k]);
        let memory = by_minute(minutes, &|m, k| m.memory_by[k] as f32);
        shell
            .child(
                card(&t, format!("Processor, of {threads} threads")).child(minute_graph(
                    &t,
                    "load-minutes-processor",
                    opened.hour,
                    processor,
                    100.,
                    |v| pct(*v),
                )),
            )
            .child(
                card(
                    &t,
                    linux.map_or("Linux memory".into(), |l| {
                        format!("Linux memory, of {}", store::gb(l))
                    }),
                )
                .child(minute_graph(
                    &t,
                    "load-minutes-memory",
                    opened.hour,
                    memory,
                    linux.unwrap_or(1) as f32,
                    |v| store::gb_fine(*v as u64),
                )),
            )
    }
}

/// One hour's figures for its card: its peaks, its problems and
/// restarts, and who used the most; or that nothing was recorded.
fn hour_figures(t: &Theme, shown: &LoadShown, hour: u64) -> Vec<Div> {
    let restarts: Vec<Div> = shown
        .restarts
        .iter()
        .filter(|r| store::hour_of(**r) == hour)
        .map(|r| kit::note(t, format!("The machine started at {}", hhmm(*r)), None))
        .collect();
    let Some(h) = shown.hours.iter().find(|h| h.hour == hour && h.minutes > 0) else {
        let words = if hour > now_ms() {
            "Still to come"
        } else if store::off(shown, &[hour]) {
            "The machine was off"
        } else {
            "Nothing was recorded"
        };
        let mut out = vec![kit::note(t, words, None)];
        out.extend(restarts);
        return out;
    };
    let line = |name: &str, value: String| {
        div()
            .flex()
            .text_size(px(size::NOTE))
            .child(div().flex_1().text_color(t.text2).child(name.to_string()))
            .child(div().text_color(t.text).child(value))
    };
    let of = |used: Option<u64>, total: Option<u64>| match (used, total) {
        (Some(u), Some(t)) => format!("{} of {}", store::gb_fine(u), store::gb(t)),
        (Some(u), None) => store::gb_fine(u),
        _ => "not measured".into(),
    };
    let p = |v: Option<f32>| v.map_or("not measured".into(), pct);
    let mut out = vec![
        line("Processor peak", p(h.processor_peak)),
        line("Linux memory peak", of(h.linux_peak, h.linux_total)),
    ];
    out.extend([
        line("Windows memory peak", of(h.windows_peak, h.windows_total)),
        line("Graphics card busy", p(h.graphics_peak)),
        line("Waiting for memory or disk", p(h.waiting_peak)),
    ]);
    if h.oom_kills > 0 {
        let words = match h.oom_kills {
            1 => "1 process killed for want of memory".to_string(),
            n => format!("{n} processes killed for want of memory"),
        };
        out.push(kit::note(t, words, Some(t.error)));
    }
    out.extend(restarts);
    out.push(top_users(t, h));
    out
}

/// The hour's top users of the processor, with their memory.
fn top_users(t: &Theme, h: &HourLoad) -> Div {
    let mut uses: Vec<_> = h
        .uses
        .iter()
        .filter(|u| u.group != LoadGroup::System)
        .collect();
    uses.sort_by(|a, b| {
        b.processor
            .total_cmp(&a.processor)
            .then(b.memory.cmp(&a.memory))
    });
    let mut list = div()
        .flex()
        .flex_col()
        .gap(px(size::POPUP_GAP / 2.))
        .mt(px(size::POPUP_GAP))
        .child(kit::label(t, "Top users"));
    for u in uses.into_iter().take(TOP) {
        let k = LoadGroup::ALL
            .iter()
            .position(|g| *g == u.group)
            .unwrap_or(0);
        list = list.child(
            div()
                .flex()
                .items_center()
                .gap(px(size::POPUP_GAP * 1.5))
                .text_size(px(size::NOTE))
                .child(chart::swatch(t.series[k]))
                .child(div().flex_1().text_color(t.text2).child(u.name.clone()))
                .child(div().text_color(t.text).child(format!(
                    "{} · {}",
                    pct(u.processor),
                    store::gb_fine(u.memory)
                ))),
        );
    }
    list
}

/// A stack over the last day's hours, its scale fixed at `top`, read under
/// the pointer as the hour's total and each group's part.
fn graph(
    t: &Theme,
    id: &'static str,
    day: &LastDay,
    processor: bool,
    top: f32,
    say: impl Fn(&f32) -> String + Clone + 'static,
) -> chart::TimeStack {
    let layers = if processor {
        day.processor.clone()
    } else {
        day.memory.clone()
    };
    stack(t, id, day.start, HOUR, 24, layers, top, say, hhmm)
}

fn minute_graph(
    t: &Theme,
    id: &'static str,
    start: u64,
    layers: [Vec<Option<f32>>; 5],
    top: f32,
    say: impl Fn(&f32) -> String + Clone + 'static,
) -> chart::TimeStack {
    stack(t, id, start, 60_000, 60, layers, top, say, hhmm)
}

#[allow(clippy::too_many_arguments)]
fn stack(
    t: &Theme,
    id: &'static str,
    start: u64,
    step: u64,
    count: usize,
    layers: [Vec<Option<f32>>; 5],
    top: f32,
    say: impl Fn(&f32) -> String + Clone + 'static,
    when: fn(u64) -> String,
) -> chart::TimeStack {
    let mut s = chart::time_stack(id, start, step, count, top).ground(t.surface);
    for (k, values) in layers.iter().enumerate() {
        s = s.layer(t.series[k], values.clone());
    }
    for share in [0., 0.5, 1.] {
        s = s.scale(top * share, say(&(top * share)));
    }
    let span = step * count as u64;
    let every = if span >= DAY { 6 * HOUR } else { 15 * 60_000 };
    for at in store::ticks(start, start + span, every, &zone()) {
        s = s.tick(at, when(at));
    }
    let read = layers.clone();
    s.readout(move |pointed, _| {
        let Some(i) = pointed else {
            return div().into_any_element();
        };
        let when = when(start + i as u64 * step);
        let parts: Vec<(usize, f32)> = read
            .iter()
            .enumerate()
            .filter_map(|(k, l)| l.get(i).copied().flatten().map(|v| (k, v)))
            .collect();
        if parts.is_empty() {
            return div()
                .child(format!("{when} · nothing recorded"))
                .into_any_element();
        }
        let total: f32 = parts.iter().map(|(_, v)| v).sum();
        let named: Vec<String> = parts
            .iter()
            .rev()
            .filter(|(_, v)| *v > 0.)
            .map(|(k, v)| format!("{} {}", group_name(LoadGroup::ALL[*k]), say(v)))
            .collect();
        div()
            .debug_selector(|| "load-readout".into())
            .child(format!("{when} · {} · {}", say(&total), named.join(", ")))
            .into_any_element()
    })
}
