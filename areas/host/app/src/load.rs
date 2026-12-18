//! The machine's load, one section of its own: the last day as two
//! stacked graphs on fixed scales (the processor of all its threads, the
//! Linux memory it has, with the file cache the machine gives back when
//! it needs the room drawn lightest on top), who used them by group with
//! each group's split when pointed at, and eight days of hours as squares for the processor,
//! Linux and Windows memory, the graphics card and waiting for memory or
//! disk, with their key. Pointing at a square shows that hour; pressing
//! it opens the hour minute by minute.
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

/// The two graphs side by side down to this width each; the grids three
/// to a row down to theirs.
const GRAPH_MIN: f32 = 360.;
const GRID_MIN: f32 = 300.;
/// The top users an hour's popup names, and its width.
const TOP: usize = 5;
const HOUR_W: f32 = 340.;
/// The hour minute by minute: its width.
const MINUTES_W: f32 = 640.;

/// The zone the page runs in, which days and hours are told in.
fn zone() -> jiff::tz::TimeZone {
    jiff::tz::TimeZone::system()
}

fn card(t: &Theme, title: impl Into<SharedString>) -> Div {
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

    /// The load section of a node's machine.
    pub(crate) fn load_section(&self, t: &Theme, node: &str, cx: &mut Context<Self>) -> Div {
        let section = pane::section(t, "Load").debug_selector(|| "load".into());
        let state = self.load.nodes.get(node);
        let Some(shown) = state.and_then(|s| s.shown.as_ref()) else {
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
            return section.child(words);
        };
        let notes: Vec<Div> = state
            .map(NodeLoad::notes)
            .unwrap_or_default()
            .into_iter()
            .map(|n| pane::meta(t, n.words, n.failure.then_some(t.error)))
            .collect();
        if state.is_some_and(NodeLoad::counting) {
            // Nothing summed yet: no day drawn as the machine off.
            return section.gap(px(size::SECTION_GAP)).children(notes);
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
                .child(graph(t, "load-processor", &day, true, 100., |v| pct(*v))),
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
                .child(graph(
                    t,
                    "load-memory",
                    &day,
                    false,
                    linux.unwrap_or(1) as f32,
                    |v| store::gb_fine(*v as u64),
                )),
            );
        let mut entries: Vec<Entry> = LoadGroup::ALL
            .iter()
            .enumerate()
            .map(|(k, g)| Entry {
                name: group_name(*g).into(),
                ink: ink[k],
                split: true,
            })
            .collect();
        if day.file_cache.iter().any(Option::is_some) {
            entries.push(Entry {
                name: FILE_CACHE.into(),
                ink: file_cache_ink(t),
                split: false,
            });
        }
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
        let mut grids = div().flex().flex_wrap().gap(px(size::SECTION_GAP));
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
                    let Some(&hour) = told.first() else {
                        return;
                    };
                    let (node, press) = (point_node.clone(), point_page.clone());
                    let _ = point_page.update(cx, |p, cx| {
                        let view = popup::drawn(
                            &cx.entity(),
                            move |page, _, cx| page.hour_card(&node, &told, cx),
                            cx,
                        );
                        let node = point_node.clone();
                        p.host.popup(
                            Popup::beside(spot, view).until_leave().on_origin_click(
                                move |window, cx| {
                                    let node = node.clone();
                                    let spot = Spot::point(window.mouse_position());
                                    let _ = press
                                        .update(cx, |p, cx| p.open_hour(&node, hour, spot, cx));
                                },
                            ),
                            cx,
                        );
                    });
                })
                .on_press(move |row, col, window, cx| {
                    let Some(hour) = store::square_hour(now, &press_zone, row, col) else {
                        return;
                    };
                    let node = press_node.clone();
                    let spot = Spot::point(window.mouse_position());
                    let _ = press_page.update(cx, |p, cx| p.open_hour(&node, hour, spot, cx));
                });
            grids = grids.child(
                card(t, title)
                    .debug_selector(move || format!("load-{}", m.key()))
                    .flex_1()
                    .min_w(px(GRID_MIN))
                    .child(grid),
            );
        }
        grids = grids.child(
            card(t, "Key")
                .flex_1()
                .min_w(px(GRID_MIN))
                .child(chart::key(t)),
        );
        section
            .gap(px(size::SECTION_GAP))
            .children(notes)
            .child(graphs)
            .child(legend)
            .child(grids)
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
            "Press the square for the first of the two minute by minute"
        } else {
            "Press the square for the hour minute by minute"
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
        let file_cache: Vec<Option<f32>> = (0..60u64)
            .map(|i| {
                let at = opened.hour + i * 60_000;
                minutes
                    .iter()
                    .find(|x| x.t / 60_000 * 60_000 == at)
                    .and_then(|x| x.linux_file_cache)
                    .map(|c| c as f32)
            })
            .collect();
        let day = |layers: [Vec<Option<f32>>; 5], file_cache: Vec<Option<f32>>| LastDay {
            start: opened.hour,
            processor: layers.clone(),
            memory: layers,
            file_cache,
        };
        shell
            .child(
                card(&t, format!("Processor, of {threads} threads")).child(minute_graph(
                    &t,
                    "load-minutes-processor",
                    &day(processor, vec![]),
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
                    &day(memory, file_cache),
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
    // An hour summed before the cache was read says nothing of it.
    if let Some(c) = h.linux_file_cache {
        out.push(
            line(
                "File cache, given back",
                format!("{} average", store::gb_fine(c)),
            )
            .debug_selector(|| "load-hour-file-cache".into()),
        );
    }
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
) -> impl IntoElement {
    let (layers, file_cache) = if processor {
        (day.processor.clone(), vec![])
    } else {
        (day.memory.clone(), day.file_cache.clone())
    };
    stack(
        t, id, day.start, HOUR, 24, layers, file_cache, top, say, hhmm,
    )
}

fn minute_graph(
    t: &Theme,
    id: &'static str,
    day: &LastDay,
    top: f32,
    say: impl Fn(&f32) -> String + Clone + 'static,
) -> impl IntoElement {
    stack(
        t,
        id,
        day.start,
        60_000,
        60,
        day.processor.clone(),
        day.file_cache.clone(),
        top,
        say,
        hhmm,
    )
}

/// The file cache's legend entry, which says what it is.
const FILE_CACHE: &str = "File cache, given back when needed";

/// The file cache's colour: the lightest grey of the ramp, so it reads as
/// room the machine has rather than as more of what is used.
fn file_cache_ink(t: &Theme) -> gpui::Hsla {
    t.ramp[0]
}

#[allow(clippy::too_many_arguments)]
fn stack(
    t: &Theme,
    id: &'static str,
    start: u64,
    step: u64,
    count: usize,
    layers: [Vec<Option<f32>>; 5],
    file_cache: Vec<Option<f32>>,
    top: f32,
    say: impl Fn(&f32) -> String + Clone + 'static,
    when: fn(u64) -> String,
) -> impl IntoElement {
    let mut s = chart::time_stack(id, start, step, count, top).ground(t.surface);
    for (k, values) in layers.iter().enumerate() {
        s = s.layer(t.series[k], values.clone());
    }
    // On top of what is used: never more than the room left (the node
    // clamps it so), so the stack stays within the scale.
    if file_cache.iter().any(Option::is_some) {
        s = s.layer(file_cache_ink(t), file_cache.clone());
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
        // The cache beside the total, before the groups, which the line
        // may cut short.
        let cache = match file_cache.get(i).copied().flatten() {
            Some(c) if c > 0. => format!(" + {} file cache", say(&c)),
            _ => String::new(),
        };
        div()
            .debug_selector(|| "load-readout".into())
            .child(format!(
                "{when} · {}{cache} · {}",
                say(&total),
                named.join(", ")
            ))
            .into_any_element()
    })
}
