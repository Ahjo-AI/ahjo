//! The machine right now, on a card of dials: the processor, the load,
//! the graphics card, and Linux and Windows memory, each lit by how much
//! of it is used and in the failed colour while it is in trouble. Pointing
//! at one opens what is behind the figure. At the card's foot the uptime
//! counts, and what cannot be read is said, in a line that is always
//! there, so nothing on the page moves when something goes wrong.

use crate::host_store::{self as store, Figure, NodeHost, State, Trouble, percent};
use crate::load_store::{GB, gb, gb_fine};
use crate::page::HostPage;
use ahjo_app_kit::{
    clock::hhmm,
    hub::now_ms,
    popup::{self, Opener, OpensPopupOnClick, Popup, Spot},
    theme::{Theme, size, theme},
    widgets::{dial, kit},
};
use ahjo_host_contract::{Reading, Usage};
use gpui::{AnyElement, App, Context, Div, Task, div, prelude::*, px};
use std::time::Duration;

/// The programs a dial's card names, and its width.
const TOP: usize = 5;
const CARD_W: f32 = 320.;
/// A reading older than this is not now: the node reads at least once a
/// minute, and one may be missed.
const STANDS: u64 = 3 * 60_000;
/// The words under a dial take two lines whether they need them or not, so
/// a figure that grows a digit moves nothing.
const LINE: f32 = 1.35;
const TWO_LINES: f32 = 2. * LINE;

/// What a dial measures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dial {
    Processor,
    Load,
    Graphics,
    Memory,
    Windows,
}

/// A dial as it reads now.
#[derive(Clone, Debug, PartialEq)]
struct Read {
    share: Option<f32>,
    figure: String,
    under: String,
    /// What is used, in two parts of the whole with the words for each,
    /// where the node tells them apart.
    parts: Option<([f32; 2], [String; 2])>,
}

/// Windows' memory in use as its two parts, Windows itself and what it holds
/// for Linux. None when the node does not tell them apart.
fn windows_parts(r: &Reading) -> Option<([f32; 2], [String; 2])> {
    let Usage { used, total } = r.windows_memory?;
    let held = r.windows_held_for_linux?;
    let itself = used.checked_sub(held).filter(|_| total > 0)?;
    let share = |bytes: u64| bytes as f32 / total as f32;
    // In whole gigabytes the two shown make the sum shown.
    let whole = |bytes: u64| (bytes as f64 / GB).round() as u64;
    let [first, second] = if itself.min(held) as f64 >= 10. * GB {
        let of_linux = whole(held);
        [whole(used) - of_linux, of_linux].map(|n| format!("{n} GB"))
    } else {
        [itself, held].map(gb_fine)
    };
    Some((
        [share(itself), share(held)],
        [
            format!("Windows itself {first}"),
            format!("held for Linux {second}"),
        ],
    ))
}

impl Dial {
    fn key(self) -> &'static str {
        match self {
            Dial::Processor => "processor",
            Dial::Load => "load",
            Dial::Graphics => "graphics",
            Dial::Memory => "memory",
            Dial::Windows => "windows",
        }
    }

    fn name(self, s: &State) -> &'static str {
        match self {
            Dial::Processor => "Processor",
            Dial::Load => "Load",
            Dial::Graphics => "Graphics card",
            // A node on Windows itself reads Windows' memory as its own.
            Dial::Memory if on_windows(s) => "Memory",
            Dial::Memory => "Linux memory",
            Dial::Windows => "Windows memory",
        }
    }

    fn read(self, s: &State, r: &Reading) -> Read {
        let threads = s.facts.threads;
        let of_threads = if threads > 0 {
            format!("{threads} threads")
        } else {
            String::new()
        };
        let share = |p: Option<f32>, under: String| Read {
            share: p.map(|p| p / 100.),
            figure: percent(p),
            under: if p.is_some() {
                under
            } else {
                "not read".into()
            },
            parts: None,
        };
        let memory = |u: Option<Usage>| {
            share(
                u.and_then(Usage::percent),
                u.map(|u| format!("{} of {}", gb_fine(u.used), gb(u.total)))
                    .unwrap_or_default(),
            )
        };
        match self {
            Dial::Processor => share(r.cpu, of_threads),
            Dial::Load => Read {
                share: r.load.filter(|_| threads > 0).map(|l| l / threads as f32),
                figure: r.load.map_or("--".into(), |l| format!("{l:.1}")),
                under: match r.load {
                    Some(_) => of_threads,
                    None => "not read".into(),
                },
                parts: None,
            },
            Dial::Graphics => {
                let card = r.gpus.first();
                share(
                    card.and_then(|g| g.util),
                    card.and_then(|g| g.temp)
                        .map_or(String::new(), |c| format!("{c:.0} °C")),
                )
            }
            Dial::Memory => memory(r.memory),
            Dial::Windows => Read {
                parts: windows_parts(r),
                ..memory(r.windows_memory)
            },
        }
    }

    fn figures(self) -> &'static [Figure] {
        match self {
            Dial::Processor => &[Figure::Cpu],
            Dial::Graphics => &[Figure::Gpu, Figure::Vram],
            Dial::Memory => &[Figure::Memory, Figure::Swap],
            Dial::Load | Dial::Windows => &[],
        }
    }

    fn failing(self, troubles: &[Trouble]) -> bool {
        self.figures().iter().any(|f| store::warns(troubles, *f))
    }
}

fn on_windows(s: &State) -> bool {
    s.facts
        .os
        .as_deref()
        .is_some_and(|os| os.starts_with("Windows"))
}

/// The dials a machine has: a graphics card's where one is or was read,
/// Windows' memory where there is a Windows beside Linux (`windows`: its
/// records tell of one).
fn dials(s: &State, r: &Reading, windows: bool) -> Vec<Dial> {
    let mut out = vec![Dial::Processor];
    if !on_windows(s) {
        out.push(Dial::Load);
    }
    if store::bands(Some(r)).contains(&Figure::Gpu) {
        out.push(Dial::Graphics);
    }
    out.push(Dial::Memory);
    if windows || r.windows_memory.is_some() {
        out.push(Dial::Windows);
    }
    out
}

/// Seconds since the machine started, at `now`.
fn up(host: &NodeHost, now: u64) -> Option<u64> {
    Some(now.saturating_sub(host.started?) / 1000)
}

impl HostPage {
    /// Counts the uptime while the page shows, and only then.
    pub(crate) fn tick(&mut self, cx: &mut Context<Self>) {
        self.ticking = self.shown.then(|| -> Task<()> {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    let counts = |p: &mut Self, cx: &mut Context<Self>| {
                        if p.hosts.nodes.values().any(|n| n.started.is_some()) {
                            cx.notify();
                        }
                    };
                    if this.update(cx, counts).is_err() {
                        return;
                    }
                }
            })
        });
    }

    /// The card of dials; `windows` when the machine's records tell of a
    /// Windows beside Linux. None before the first reading.
    pub(crate) fn now_card(
        &self,
        t: &Theme,
        node: &str,
        windows: bool,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let host = self.hosts.nodes.get(node)?;
        let s = &host.state;
        let r = s.latest.as_ref()?;
        let now = now_ms();
        let troubles = store::troubles(s, now);
        let unread = self.hosts.frame_errors(node).next().cloned();
        let old = now.saturating_sub(host.came) > STANDS;
        // What is not now is not drawn as if it were.
        let stands = !self.hosts.figures_unread(node) && !old;
        let mut row = div().flex().flex_1().gap(px(size::POPUP_GAP));
        let shown = dials(s, r, windows);
        let place = 1. / shown.len() as f32;
        let mut key = None;
        for d in shown {
            let read = d.read(s, r);
            let failing = stands && d.failing(&troubles);
            let (parts, words) = read.parts.unzip();
            if let Some(words) = words {
                // Under its dial, the row's last, and out to the left where
                // that place is too narrow for the words.
                key = Some(
                    div().flex().justify_end().child(
                        dial::split_key(t, words, failing)
                            .debug_selector(|| "now-windows-parts".into())
                            .min_w(gpui::relative(place))
                            .when(!stands, |x| x.opacity(crate::tokens::FADED)),
                    ),
                );
            }
            let selector = format!(
                "now-{}-{}{}",
                d.key(),
                read.figure,
                if failing { "-failing" } else { "" }
            );
            let opens = |kept: bool| {
                let (page, node) = (cx.entity().downgrade(), node.to_owned());
                move |spot: Spot, _: &mut gpui::Window, cx: &mut App| {
                    let _ = page.update(cx, |p, cx| p.open_dial(&node, d, spot, kept, cx));
                }
            };
            let opener: &Opener = &self.dial_openers[d as usize];
            row = row.child(
                div()
                    .id(d.key())
                    .debug_selector(move || selector)
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .text_center()
                    .py(px(size::POPUP_GAP))
                    .rounded(px(size::RADIUS))
                    .cursor_pointer()
                    .hover(|x| x.bg(t.raised))
                    .child(
                        match parts {
                            Some(parts) => dial::split(t, parts, read.figure, failing),
                            None => dial::dial(t, read.share, read.figure, failing),
                        }
                        .when(!stands, |x| x.opacity(crate::tokens::FADED)),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(TWO_LINES * size::NOTE))
                            .line_height(px(LINE * size::NOTE))
                            .overflow_hidden()
                            .text_size(px(size::NOTE))
                            .text_color(t.text2)
                            .child(d.name(s)),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(TWO_LINES * size::SMALL))
                            .line_height(px(LINE * size::SMALL))
                            .overflow_hidden()
                            .text_size(px(size::SMALL))
                            .text_color(if failing { t.error } else { t.dim })
                            .child(read.under),
                    )
                    .on_popup_hover_or_click(opener, opens(false), opens(true)),
            );
        }
        let said = match unread {
            Some(why) => Some(why),
            None if old => Some(format!("Last read {}", hhmm(host.came))),
            None => None,
        };
        let foot = div()
            .flex()
            .gap(px(size::HEAD_GAP))
            .h(px(size::NOTE * 1.5))
            .text_size(px(size::SMALL))
            .child(div().flex_1().min_w_0().children(said.map(|why| {
                div()
                    .id("now-unread")
                    .debug_selector(|| "now-unread".into())
                    .truncate()
                    .text_color(t.error)
                    .tooltip(kit::tip(why.clone()))
                    .child(why)
            })))
            .children(up(host, now).map(|secs| {
                div()
                    .debug_selector(|| "now-uptime".into())
                    .flex_none()
                    .text_color(t.dim)
                    .child(format!("Up {}", store::ticker(secs)))
            }));
        Some(
            crate::load::card(t, "Now")
                .debug_selector(|| "now".into())
                .child(row)
                .children(key)
                .child(foot),
        )
    }

    /// Opens a dial's card: while the pointer is on it, or, `kept`, until
    /// it is put away, as a press on the dial asks.
    fn open_dial(&mut self, node: &str, d: Dial, spot: Spot, kept: bool, cx: &mut Context<Self>) {
        let at = node.to_owned();
        let view = popup::drawn(
            &cx.entity(),
            move |page, _, cx| page.dial_card(&at, d, cx),
            cx,
        );
        let card = Popup::beside(spot, view);
        if kept {
            self.host.popup(card, cx);
            return;
        }
        let (page, node) = (cx.entity().downgrade(), node.to_owned());
        let card = card.until_leave().on_origin_click(move |_, cx| {
            let _ = page.update(cx, |p, cx| p.open_dial(&node, d, spot, true, cx));
        });
        self.host.popup(card, cx);
    }

    /// What is behind a dial's figure: its amounts, what is wrong, and for
    /// the processor and Linux memory the programs using the most.
    fn dial_card(&self, node: &str, d: Dial, cx: &App) -> Option<AnyElement> {
        let t = theme(cx).clone();
        let s = &self.hosts.nodes.get(node)?.state;
        let r = s.latest.as_ref()?;
        let read = d.read(s, r);
        let line = |name: String, value: String| {
            div()
                .flex()
                .gap(px(size::HEAD_GAP))
                .text_size(px(size::NOTE))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(t.text2)
                        .child(name),
                )
                .child(div().flex_none().text_color(t.text).child(value))
        };
        let used = |u: Usage| format!("{} of {}", gb_fine(u.used), gb(u.total));
        let mut card = div()
            .w(px(CARD_W))
            .p(px(size::PAD / 2.))
            .flex()
            .flex_col()
            .gap(px(size::POPUP_GAP))
            .debug_selector(move || format!("now-card-{}", d.key()))
            .child(
                div()
                    .text_size(px(size::TEXT))
                    .text_color(t.text)
                    .child(format!("{} · {}", d.name(s), read.figure)),
            );
        let now = now_ms();
        let wrong = store::troubles(s, now).into_iter().filter(|x| !x.past);
        let kill = (d == Dial::Memory).then(|| store::last_kill(s, now));
        for text in wrong
            .filter(|x| x.figure.is_some_and(|f| d.figures().contains(&f)))
            .map(|x| x.text)
            .chain(kill.flatten())
        {
            card = card.child(kit::note(&t, text, Some(t.error)));
        }
        match d {
            Dial::Processor => {
                card = card.children(s.facts.cpu.clone().map(|c| kit::note(&t, c, None)));
            }
            Dial::Load => {
                let words = format!(
                    "What runs or waits for the processor, on average over the last \
                     minute. The dial is full at {}, as many as run at once; above \
                     that, some wait.",
                    s.facts.threads
                );
                card = card.child(kit::note(&t, words, None));
            }
            Dial::Graphics => {
                if let Some(g) = r.gpus.first() {
                    card = card.child(kit::note(&t, g.name.clone(), None));
                    if let Some(m) = g.memory {
                        card = card.child(line("Its memory".into(), used(m)));
                    }
                    if let Some(c) = g.temp {
                        card = card.child(line("Temperature".into(), format!("{c:.0} °C")));
                    }
                } else if let Some(why) = &r.gpu_reason {
                    card = card.child(kit::note(&t, why.clone(), None));
                }
            }
            Dial::Memory => {
                if let Some(m) = r.memory {
                    card = card.child(line("Used".into(), used(m)));
                }
                if let Some(swap) = r.swap.filter(|u| u.total > 0) {
                    card = card.child(line("Swap".into(), used(swap)));
                }
            }
            Dial::Windows => {
                card = match r.windows_memory {
                    Some(m) => card.child(line("Used, with Linux's part".into(), used(m))),
                    None => card.child(kit::note(&t, "Windows has not answered lately", None)),
                };
                card = card.child(kit::note(&t, "Read once a minute", Some(t.dim)));
            }
        }
        let by = match d {
            Dial::Processor => Some(Figure::Cpu),
            Dial::Memory => Some(Figure::Memory),
            _ => None,
        };
        if let Some((by, heavy)) = by.zip(r.heavy.as_ref().filter(|h| !h.is_empty())) {
            let mut list = div()
                .flex()
                .flex_col()
                .gap(px(size::POPUP_GAP / 2.))
                .mt(px(size::POPUP_GAP))
                .child(kit::label(&t, "Using the most"));
            for h in store::sorted(heavy, by).into_iter().take(TOP) {
                let value = match by {
                    Figure::Cpu => percent(h.cpu),
                    _ => store::bytes(h.memory),
                };
                list = list.child(line(store::program(h), value));
            }
            card = card.child(list);
        }
        Some(card.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(load: Option<f32>) -> State {
        let mut s = State::default();
        s.facts.threads = 24;
        s.latest = Some(Reading {
            cpu: Some(38.),
            load,
            memory: Some(Usage {
                used: 9 << 30,
                total: 30 << 30,
            }),
            ..Reading::default()
        });
        s
    }

    #[test]
    fn a_dial_that_was_not_read_says_so_and_never_zero() {
        let s = state(None);
        let r = s.latest.as_ref().unwrap();
        for d in [Dial::Load, Dial::Windows] {
            let read = d.read(&s, r);
            assert_eq!((read.share, read.figure.as_str()), (None, "--"));
            assert_eq!(read.under, "not read");
        }
        assert_eq!(Dial::Memory.read(&s, r).figure, "30%");
    }

    #[test]
    fn load_is_told_against_the_threads() {
        let s = state(Some(12.));
        let read = Dial::Load.read(&s, s.latest.as_ref().unwrap());
        assert_eq!((read.share, read.figure.as_str()), (Some(0.5), "12.0"));
    }

    #[test]
    fn windows_memory_is_told_in_parts_that_make_its_sum() {
        let mut s = state(None);
        let gib = |g: f64| (g * GB) as u64;
        let r = s.latest.as_mut().unwrap();
        r.windows_memory = Some(Usage {
            used: gib(52.),
            total: gib(62.),
        });
        // From a node that does not tell them apart: today's dial.
        assert_eq!(
            Dial::Windows.read(&s, s.latest.as_ref().unwrap()).parts,
            None
        );
        let read = |s: &mut State, held: f64| {
            s.latest.as_mut().unwrap().windows_held_for_linux = Some(gib(held));
            Dial::Windows.read(s, s.latest.as_ref().unwrap())
        };
        // 22.5 and 29.5, which alone would read as 23 and 30.
        let told = read(&mut s, 29.5);
        let (parts, words) = told.parts.unwrap();
        assert_eq!(words, ["Windows itself 22 GB", "held for Linux 30 GB"]);
        assert!((parts[0] + parts[1] - told.share.unwrap()).abs() < 1e-5);
        assert_eq!(told.under, "52 GB of 62 GB");
        let (_, words) = read(&mut s, 46.5).parts.unwrap();
        assert_eq!(words, ["Windows itself 5.5 GB", "held for Linux 46 GB"]);
        // More than is used is no part of it.
        assert_eq!(read(&mut s, 53.).parts, None);
    }

    #[test]
    fn only_the_dials_a_machine_has_are_shown() {
        let mut s = state(Some(1.));
        let r = s.latest.clone().unwrap();
        assert!(!dials(&s, &r, false).contains(&Dial::Windows));
        assert!(dials(&s, &r, true).contains(&Dial::Windows));
        assert!(!dials(&s, &r, false).contains(&Dial::Graphics));
        s.facts.os = Some("Windows 11 Pro 24H2".into());
        assert!(!dials(&s, &r, false).contains(&Dial::Load));
        assert_eq!(Dial::Memory.name(&s), "Memory");
    }

    #[test]
    fn a_kill_earlier_today_leaves_the_dial_alone() {
        let mut s = state(None);
        s.events.push(ahjo_host_contract::Event {
            at: now_ms(),
            kind: "host".into(),
            failure: true,
            text: "Out of memory: the kernel killed a process (1 since boot)".into(),
        });
        let troubles = store::troubles(&s, now_ms());
        assert_eq!(troubles.len(), 1, "still told");
        // A newer failure of another kind does not hide it.
        s.events.push(ahjo_host_contract::Event {
            at: now_ms(),
            kind: "host".into(),
            failure: true,
            text: "Host's meter stopped".into(),
        });
        let kill = store::last_kill(&s, now_ms());
        assert!(kill.is_some_and(|k| k.starts_with("Out of memory")));
        assert!(!Dial::Memory.failing(&troubles));
        s.latest.as_mut().unwrap().swap_activity_bps = Some(2_000_000.);
        assert!(Dial::Memory.failing(&store::troubles(&s, now_ms())));
    }
}
