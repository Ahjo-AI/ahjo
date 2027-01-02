//! What the shell draws around and over the page: the tab bar, the status
//! line with its toast, the layers and popups on the stack, and the keys a
//! chord was typed with.

use crate::shell::Shell;
use ahjo_app_kit::frame;
use ahjo_app_kit::hub::{Edge, SideOn};
use ahjo_app_kit::keys_file;
use ahjo_app_kit::link::client::{Client, LinkState};
use ahjo_app_kit::menu::MenuRow;
use ahjo_app_kit::offers;
use ahjo_app_kit::panel::{self, Act, EdgeColumn, Panel, PartId, Section};
use ahjo_app_kit::popup::OpensPopup;
use ahjo_app_kit::theme::{self, Theme, size, theme};
use ahjo_app_kit::widgets::kit::{GripEdge, Phase};
use ahjo_app_kit::widgets::{boundary, kit, marks};
use ahjo_app_kit::zoom::Zoom;
use gpui::{AnyElement, Context, KeyDownEvent, MouseButton, Window, deferred, div, prelude::*, px};
use std::rc::Rc;

/// The padding of what stands at the bar's right end (Keys, a link that is
/// not open).
const END_PAD: f32 = 12.;
/// What Keys says beside its keyboard while the shortcuts are off.
const KEYS_OFF: &str = "Keys off";
/// Room kept on the bar for each page that draws its own tabs (the
/// terminals' workspace tabs and their `+`): they shrink and scroll to it.
const OWN_TABS_LEAST: f32 = 130.;
/// The tab that holds the pages the bar has no room for.
const MORE: &str = "More";
/// What follows the shown page's name when More's place carries it.
const MORE_MARK: &str = " …";
/// The keys a chord was typed with draw over everything, the frame's
/// notices and stack ([`frame::NOTICES`], [`frame::STACK`]) too.
const ECHO: usize = 1000;

/// Where a part of the panel is drawn.
struct PartPlace<'a> {
    id: PartId,
    width: f32,
    /// Its place among the parts drawn, from the top, with their heights.
    at: usize,
    drawn: &'a [(PartId, f32)],
}

/// Which pages' tabs stand on the bar and which wait under More.
struct Fit {
    compact: bool,
    more: Vec<usize>,
    /// The panels' names fold into one.
    fold: bool,
}

/// How many tabs of these widths stand on a bar with this much room, in
/// order, when not all fit. The last place is More's; it carries the shown
/// page's name and More's mark while that page waits under it, so it is
/// kept as wide as the widest tab left out and the mark.
fn standing(widths: &[f32], more_w: f32, mark_w: f32, room: f32) -> usize {
    let mut used = 0.;
    for (n, w) in widths.iter().enumerate() {
        let last = widths[n..]
            .iter()
            .map(|w| w + mark_w)
            .fold(more_w, f32::max);
        if used + last > room {
            // This many no longer leave room for that place: one fewer.
            return n.saturating_sub(1);
        }
        used += w;
    }
    widths.len().saturating_sub(1)
}

impl Shell {
    /// The width of words on the bar, at the bar's text size.
    pub(crate) fn words_w(window: &mut Window, words: &str) -> f32 {
        let text = window.text_system();
        let font = text.resolve_font(&gpui::font(theme::FAMILY));
        let cell = text
            .advance(font, px(size::TEXT), 'M')
            .map_or(size::TEXT * 0.6, |s| f32::from(s.width));
        cell * words.chars().count() as f32
    }

    /// Spaced tabs where every page's fits; else close together; else with
    /// the panels' names, `names` wide each and folded, in one; else as many
    /// as fit in order, and the rest under More. Which stand depends
    /// on the width alone, never on the page shown, so no tab moves when
    /// the page changes.
    fn fit_tabs(
        &self,
        visible: &[(usize, bool)],
        end_w: f32,
        names: [f32; 2],
        window: &mut Window,
    ) -> Fit {
        let room = f32::from(window.viewport_size().width) - end_w;
        let own = visible.iter().filter(|(_, own)| *own).count() as f32 * OWN_TABS_LEAST;
        let pages: Vec<usize> = visible
            .iter()
            .filter(|(_, own)| !own)
            .map(|(i, _)| *i)
            .collect();
        let widths = |pad: f32, window: &mut Window| -> Vec<f32> {
            pages
                .iter()
                .map(|&i| Self::words_w(window, self.pages[i].meta.title) + pad * 2.)
                .collect()
        };
        let [each, folded] = names;
        let steps = [
            (kit::TAB_PAD, false, false),
            (kit::TAB_PAD_COMPACT, true, false),
            (kit::TAB_PAD_COMPACT, true, true),
        ];
        for (pad, compact, fold) in steps {
            let names = if fold { folded } else { each };
            if own + widths(pad, window).iter().sum::<f32>() + names <= room {
                return Fit {
                    compact,
                    more: vec![],
                    fold,
                };
            }
        }
        let pad = kit::TAB_PAD_COMPACT;
        let more_w = Self::words_w(window, MORE) + pad * 2.;
        let mark_w = Self::words_w(window, MORE_MARK);
        let stand = standing(&widths(pad, window), more_w, mark_w, room - own - folded);
        Fit {
            compact: true,
            more: pages[stand..].to_vec(),
            fold: true,
        }
    }

    fn render_tab_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let off = self.hub.read(cx).areas_off();
        let hub = self.hub.read(cx);
        let keys_on = hub.settings.keys;
        let trouble = |c: &&Client| match c.state {
            LinkState::Refused => 0,
            LinkState::Lost => 1,
            LinkState::Connecting => 2,
            LinkState::Open => 3,
        };
        let here = (hub.fleet.clients().iter())
            .min_by_key(trouble)
            .unwrap_or_else(|| hub.fleet.here());
        let link = match here.state {
            LinkState::Open => None,
            LinkState::Connecting => Some(("Connecting…", t.dim)),
            LinkState::Lost => Some(("Offline, retrying", t.error)),
            LinkState::Refused => Some(("Refused by the node", t.error)),
        };
        // With several nodes, the one that does not answer is named, and the
        // others work on.
        let several = hub.fleet.clients().len() > 1;
        let words = link.map(|(words, _)| match several {
            true => format!("{}: {words}", hub.node_called(here)),
            false => words.to_string(),
        });
        let link = link.map(|(_, colour)| colour);
        let address = here.base.clone();
        let keys_words = (!keys_on).then_some(KEYS_OFF);
        let update = self.update_badge(cx);
        let end_w = marks::KEYBOARD_W
            + keys_words.map_or(0., |w| Self::words_w(window, w) + kit::TAB_GAP)
            + END_PAD * 2.
            + theme::art::MARK
            + theme::art::MARK_PAD * 2.
            + words
                .as_ref()
                .map_or(0., |w| Self::words_w(window, w) + END_PAD * 2.)
            + update
                .as_ref()
                .map_or(0., |b| Self::words_w(window, b.words) + END_PAD * 2.);
        // The pages with a tab, and whether each draws its own.
        let mut drawn: Vec<(usize, Option<gpui::AnyElement>)> = vec![];
        for (i, page) in self.pages.iter().enumerate() {
            if !page.meta.tab || page.meta.area.is_some_and(|a| off.iter().any(|o| o == a)) {
                continue;
            }
            drawn.push((i, page.tabs(self.shown == Some(i), window, cx)));
        }
        let visible: Vec<(usize, bool)> = drawn.iter().map(|(i, e)| (*i, e.is_some())).collect();
        let names = self.names_widths(window, cx);
        let fit = self.fit_tabs(&visible, end_w, names, window);
        // One name is itself, folded or not.
        let fold = fit.fold && self.hub.read(cx).panels.all().len() > 1;
        let style = kit::TabStyle {
            compact: fit.compact,
        };
        if cx.try_global::<kit::TabStyle>() != Some(&style) {
            cx.set_global(style);
        }
        let mut bar = div()
            .id("page-tabs")
            .flex_1()
            .min_w_0()
            .flex()
            .items_stretch()
            .child(
                div()
                    .flex_none()
                    .px(px(theme::art::MARK_PAD))
                    .flex()
                    .items_center()
                    .debug_selector(|| "app-mark".into())
                    .child(marks::raven(&t, theme::art::MARK)),
            );
        for (i, own) in drawn {
            if let Some(tabs) = own {
                bar = bar.child(tabs);
                continue;
            }
            if fit.more.contains(&i) {
                continue;
            }
            let page = &self.pages[i];
            let offered = self.offered(i, cx);
            bar = bar.child(
                kit::tab(&t, ("tab", i), self.shown == Some(i), cx)
                    .debug_selector(|| format!("tab-{}", page.meta.id))
                    .child(kit::tab_label(page.meta.title))
                    .when_some(offered, |d, words| {
                        let name = format!("offered-{}", page.meta.id);
                        d.child(kit::waiting_dot(&t).debug_selector(move || name))
                            .tooltip(kit::tip(words))
                    })
                    .on_click(cx.listener(move |s, _, window, cx| s.go_to(i, window, cx))),
            );
        }
        if !fit.more.is_empty() {
            let more = fit.more.clone();
            // The shown page, when it waits here: More's place carries its
            // name, and the tabs before it stay where they were.
            let shown = self.shown.filter(|s| more.contains(s));
            let waits = more.iter().any(|i| self.offered(*i, cx).is_some());
            bar = bar.child(
                kit::tab(&t, "more-pages", shown.is_some(), cx)
                    .debug_selector(|| "tab-more".into())
                    .child(kit::tab_label(&shown.map_or(MORE.to_string(), |i| {
                        format!("{}{MORE_MARK}", self.pages[i].meta.title)
                    })))
                    .when(waits, |d| {
                        d.child(kit::waiting_dot(&t).debug_selector(|| "offered-more".into()))
                    })
                    .on_popup(
                        MouseButton::Left,
                        // Under the tab, so the tabs stay in sight.
                        self.host
                            .menu_from(cx.entity().downgrade(), move |s, _, cx| {
                                more.iter()
                                    .map(|&i| {
                                        let shell = cx.entity().downgrade();
                                        MenuRow::new(s.pages[i].meta.title, move |window, cx| {
                                            let _ =
                                                shell.update(cx, |s, cx| s.go_to(i, window, cx));
                                        })
                                        .checked(s.shown == Some(i))
                                        .waits(s.offered(i, cx).is_some())
                                    })
                                    .collect()
                            }),
                    ),
            );
        }
        let bar = bar
            .child(div().flex_1())
            .children(words.zip(link).map(|(words, colour)| {
                // Said only while the link is not open: what the app shows
                // is then old.
                kit::tab(&t, "connection", false, cx)
                    .debug_selector(|| "connection".into())
                    .flex_none()
                    .px(px(END_PAD))
                    .text_color(colour)
                    .tooltip(kit::tip(format!(
                        "{address} does not answer: what this window shows may be out of date"
                    )))
                    .child(words)
            }))
            .children(update.map(|b| self.render_update(&t, b, END_PAD, cx)))
            .child(self.render_names(fold, &t, cx))
            .child(
                kit::tab(&t, "keys-toggle", false, cx)
                    .debug_selector(|| "keys-toggle".into())
                    .group("keys-toggle")
                    .flex_none()
                    .px(px(END_PAD))
                    .text_color(if keys_on { t.text2 } else { t.accent })
                    .tooltip(kit::tip(if keys_on {
                        keys_file::with_hint("Every shortcut", "app.keys", cx)
                    } else {
                        format!(
                            "Ahjo Swarm's shortcuts are off: every key goes to the terminal but {}. Click to turn them on.",
                            keys_file::hint("app.keys", cx).unwrap_or_default()
                        )
                    }))
                    // The keyboard stands at the end, so it keeps its place
                    // when the words come and go.
                    .children(keys_words)
                    .child(marks::keyboard(&t, keys_on, "keys-toggle"))
                    .on_click(cx.listener(move |s, _, window, cx| {
                        if keys_on {
                            s.toggle_keys(window, cx);
                        } else {
                            s.set_keys(Some(true), cx);
                        }
                    }))
                    .on_popup(
                        MouseButton::Right,
                        self.host.menu_from(cx.entity().downgrade(), |s, _, cx| {
                            let shell = cx.entity().downgrade();
                            let shell2 = shell.clone();
                            let on = s.hub.read(cx).settings.keys;
                            vec![
                                MenuRow::new("Every shortcut", move |window, cx| {
                                    let _ = shell.update(cx, |s, cx| s.toggle_keys(window, cx));
                                })
                                .key("e")
                                .runs_on("app.keys"),
                                MenuRow::rule(),
                                MenuRow::new("Shortcuts on", move |_, cx| {
                                    let _ = shell2.update(cx, |s, cx| s.set_keys(Some(!on), cx));
                                })
                                .key("o")
                                .checked(on),
                            ]
                        }),
                    ),
            );
        kit::tab_bar(&t).flex_none().h(px(size::TAB_BAR)).child(bar)
    }

    /// What a press on the name of page `i` goes to, in words, while
    /// something a command asked to show waits there.
    fn offered(&self, i: usize, cx: &gpui::App) -> Option<String> {
        let meta = self.pages[i].meta;
        let first = self.hub.read(cx).offers().of(meta.id).next()?;
        Some(offers::words(meta.title, first.reveal.as_ref()))
    }

    /// Turns the keys on or off; `None` flips them.
    pub(crate) fn set_keys(&mut self, on: Option<bool>, cx: &mut Context<Self>) {
        self.hub.update(cx, |h, cx| {
            let on = on.unwrap_or(!h.settings.keys);
            h.settings.keys = on;
            h.save(cx);
            h.toast(if on { "Shortcuts on" } else { "Shortcuts off" }, cx);
        });
    }

    /// The page shown, inside its error boundary: a page that fails to
    /// draw shows why, with Try again, and nothing else stops.
    fn render_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx).clone();
        let Some(i) = self.shown else {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(kit::note(&t, "No pages are registered.", Some(t.dim)))
                .into_any_element();
        };
        let meta = self.pages[i].meta;
        if let Some(why) = boundary::take_late() {
            self.failed.insert(meta.id, why);
        }
        if !self.failed.contains_key(meta.id) {
            let page = &self.pages[i];
            match boundary::guard(|| page.draw(window, cx)) {
                Ok(el) => return el,
                Err(why) => {
                    self.failed.insert(meta.id, why);
                }
            }
        }
        let why = self.failed.get(meta.id).cloned().unwrap_or_default();
        let retry = kit::button(&t, "retry", "Try again", kit::Kind::Primary).on_click(
            cx.listener(move |s, _, _, cx| {
                s.failed.remove(meta.id);
                cx.notify();
            }),
        );
        boundary::failed(&t, meta.title, &why, retry)
    }

    fn render_echo(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = theme(cx);
        let caps = self.echo.as_ref()?;
        Some(
            deferred(
                div()
                    .absolute()
                    .bottom(px(size::PAD))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        kit::panel(t)
                            .debug_selector(|| "key-echo".into())
                            .px(px(10.))
                            .py(px(6.))
                            .child(kit::caps(t, caps)),
                    ),
            )
            .with_priority(ECHO)
            .into_any_element(),
        )
    }
}

impl Shell {
    /// The side panel at the window's left, on every page: the sections
    /// pages lent it, in the pages' order, each with an even share of its
    /// height; put away, a narrow edge that brings it back. A page whose
    /// area is off lends nothing here, and a section lent for the other
    /// pages gives way on its own.
    fn render_side(
        &self,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let hub = self.hub.read(cx);
        let off = hub.areas_off();
        let sections: Vec<gpui::AnyView> = self
            .pages
            .iter()
            .filter(|p| !p.meta.area.is_some_and(|a| off.iter().any(|o| o == a)))
            .filter_map(|p| {
                let (view, on) = hub.side(p.meta.id)?;
                let stands = match self.shown {
                    Some(shown) => on.stands(p.meta.id, self.pages[shown].meta.id),
                    None => on != SideOn::OwnPage,
                };
                stands.then_some(view)
            })
            .collect();
        if sections.is_empty() {
            return None;
        }
        let column = div()
            .id("side")
            .debug_selector(|| "side".into())
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(t.surface)
            .border_r_1()
            .border_color(t.divider);
        if !hub.settings.side_open {
            // Put away, the column is a narrow edge: a press anywhere on it
            // opens it, and each section draws its narrow form in it
            // (`Host::side_open` says which to draw).
            return Some(
                column
                    .id("side-shut")
                    .w(px(size::SIDE_SHUT))
                    .items_center()
                    .pt(px(8.))
                    .cursor_pointer()
                    .on_click(cx.listener(|shell, _, _, cx| {
                        cx.stop_propagation();
                        shell.hub.update(cx, |h, cx| h.set_side_open(true, cx));
                    }))
                    .child(
                        // It says that the edge opens, and opens it from
                        // the keyboard; a click on it goes no further. It
                        // had the keyboard and is gone once the column is
                        // open: the page shown takes it.
                        kit::button(t, "side-open", "›", kit::Kind::Quiet)
                            .debug_selector(|| "side-open".into())
                            .on_click(cx.listener(|shell, _, window, cx| {
                                cx.stop_propagation();
                                shell.hub.update(cx, |h, cx| h.set_side_open(true, cx));
                                window.focus(&shell.page_focus(cx), cx);
                            }))
                            .tooltip(kit::tip(keys_file::with_hint(
                                "Show sessions",
                                "sessions.panel",
                                cx,
                            ))),
                    )
                    .children(sections.into_iter().map(|view| {
                        div()
                            .w_full()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .child(view)
                    }))
                    .into_any_element(),
            );
        }
        let width = hub.settings.side_width;
        // A window too narrow for the width kept still leaves the page its
        // least; the kept width stays for a wider window.
        let room = window.viewport_size().width / px(1.);
        let most = size::SIDE_MAX
            .min(room - size::PANEL_PAGE_MIN)
            .max(size::SIDE_MIN);
        let width = width.min(most);
        let hub = self.hub.clone();
        let grip = kit::grip(
            t,
            "side-grip",
            kit::GripEdge::Right,
            width,
            (size::SIDE_MIN, most),
            window,
            cx,
            move |width, phase, _, cx| {
                let (width, keep) = match phase {
                    kit::Phase::Moving => (width, false),
                    kit::Phase::Kept => (width, true),
                    kit::Phase::Reset => (size::SIDE, true),
                };
                hub.update(cx, |h, cx| h.set_side_width(width, keep, cx));
            },
        );
        let mut column = column.w(px(width)).relative().child(grip);
        // Each section starts from what it holds: room left over is shared,
        // and when both overflow the longer keeps the larger share, never
        // less than a few rows.
        for (n, view) in sections.into_iter().enumerate() {
            column = column.child(
                div()
                    .flex_auto()
                    .min_h(px(size::ROW * 4.))
                    .flex()
                    .flex_col()
                    .when(n > 0, |d| d.border_t_1().border_color(t.divider))
                    .child(view),
            );
        }
        Some(column.into_any_element())
    }
}

impl Shell {
    /// The panel at the window's edge (the right unless the settings say
    /// left), while it is shown: its tabs, the head of the content that
    /// shows with Back where that has a step to go back, and the content,
    /// sized by its inner edge. With none for the page shown, it lists what
    /// can be opened. What is there
    /// for one act stands under them, or alone while they are hidden; where
    /// both do not fit, the one asked for last shows. It opens and hides
    /// with a slide, and the page beside takes its room or gives it back.
    fn render_panel(
        &mut self,
        edge: Edge,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let page = self.shown_page().unwrap_or_default();
        let hub = self.hub.read(cx);
        if Edge::named(&hub.settings.panel_edge) != edge {
            return None;
        }
        let off = hub.areas_off();
        let is_on = |p: &&Panel| {
            let mut pages = self.pages.iter();
            !pages.any(|m| {
                m.meta.id == p.page && m.meta.area.is_some_and(|a| off.iter().any(|o| o == a))
            })
        };
        let model = hub.panel();
        // Each part's content, from the top: hidden ones too, as they are
        // drawn while the panel slides out.
        let kept: Vec<(PartId, Panel, f32)> = (model.standing_on(page))
            .filter_map(|p| Some((p.id(), p.shown_on(page)?.clone(), p.share())))
            .filter(|(_, content, _)| is_on(&content))
            .collect();
        let showing: Vec<PartId> = model.tabs_shown_on(page).map(|(id, _)| id).collect();
        let of = |ids: &[PartId]| {
            let parts = kept.iter().filter(|(id, ..)| ids.contains(id));
            parts.cloned().collect::<Vec<_>>()
        };
        let mut parts = of(&showing);
        let mut passing = model.all_passing_on(page).find(is_on).cloned();
        let tabs_last = hub.panel().tabs_last();
        let side = hub.side_room();
        let widths = (hub.settings.panel_width, hub.settings.wide_panel_width);
        let mut offers = model.tabs_stand_open(page) && parts.is_empty();
        let open = offers || !parts.is_empty() || passing.is_some();
        let share = self.panel_slide.share(open, window);
        if open {
            self.panel_drew_offers = offers;
            self.panel_drew = parts.iter().map(|(id, ..)| *id).collect();
        } else {
            offers = self.panel_drew_offers;
            parts = of(&self.panel_drew);
        }
        let share = share?;
        let shown = parts.iter().map(|(_, content, _)| content);
        let wide = shown.chain(&passing).any(|p| p.wide);
        let view = window.viewport_size();
        let most = size::PANEL_MAX.min(view.width / px(1.) - side - size::PANEL_PAGE_MIN);
        // A window too narrow for the width kept still leaves the page its
        // least: the panel gives way, the kept width stays for a wider window.
        let width = if wide { widths.1 } else { widths.0 }.min(most);
        let height = view.height / px(1.) - size::TAB_BAR;
        // Dragged, what is there for one act needs no more than it was given,
        // and the tabs over it keep a part's least height.
        let heights = &self.hub.read(cx).settings.passing_heights;
        let dragged = (passing.as_ref()).and_then(|p| heights.get(&p.name).copied());
        let most_low = height - size::PART_MIN;
        let (low, needs) = match dragged {
            Some(dragged) => {
                let given = dragged.max(size::PASSING_LEAST);
                (given.min(most_low), given.min(size::PASSING_MIN))
            }
            None => {
                let first = (height * size::PASSING_SHARE).max(size::PASSING_MIN);
                (first, first)
            }
        };
        self.is_passing_covered = false;
        let has_tabs = offers || !parts.is_empty();
        if has_tabs && passing.is_some() && most_low < needs {
            self.is_passing_covered = tabs_last;
            if tabs_last {
                passing = None;
            } else {
                offers = false;
                parts.clear();
            }
        }
        let room = height - passing.as_ref().map_or(0., |_| low);
        self.panel_room = room;
        let ids: Vec<PartId> = parts.iter().map(|(id, ..)| *id).collect();
        let model = self.hub.read(cx).panel();
        let fit = model.fitting(&ids, room, size::PART_MIN, passing.is_some());
        parts.retain(|(id, ..)| fit.contains(id));
        let gave_way = ids.into_iter().filter(|id| !fit.contains(id)).collect();
        self.hub
            .update(cx, |h, _| h.panels.parts_mut().set_gave_way(gave_way));
        let is_bare = !offers && parts.is_empty();
        if is_bare && passing.is_none() {
            return None;
        }
        self.is_passing_on_top = is_bare;
        let (close, escape, me) = (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
        // Alone, what is there for one act closes; what it covers or stands
        // over comes back.
        let alone = passing.as_ref().filter(|_| is_bare);
        let alone = alone.map(|p| p.name.clone());
        let close: Act = Rc::new(move |window, cx| {
            let _ = close.update(cx, |s, cx| match &alone {
                Some(name) => {
                    s.close_panel_tab(name, window, cx);
                }
                None => s.put_panel_away(window, cx),
            });
        });
        let shares: Vec<f32> = parts.iter().map(|(_, _, share)| *share).collect();
        let heights = panel::heights(&shares, room, size::PART_MIN);
        let drawn: Vec<(PartId, f32)> = (parts.iter().zip(&heights))
            .map(|((id, ..), height)| (*id, *height))
            .collect();
        let mut body = Vec::new();
        for (i, (id, content, _)) in parts.iter().enumerate() {
            // The first takes what the others leave.
            let place = PartPlace {
                id: *id,
                width,
                at: i,
                drawn: &drawn,
            };
            let part = self.render_part(content, place, t, window, cx);
            body.push((part, (i > 0).then_some(heights[i])));
        }
        if offers {
            let is_high = room > theme::art::EMPTY_ROOM * 1.5;
            body.push((self.render_offers(is_high, t, cx), None));
        }
        if let Some(p) = &passing {
            let under = self.render_under(p, is_bare, close.clone(), t, window, cx);
            let grip = (!is_bare).then(|| self.passing_grip(&p.name, low, most_low, t, window, cx));
            let under = div().relative().size_full().child(under).children(grip);
            body.push((under.into_any_element(), (!is_bare).then_some(low)));
        }
        let close_shown: Act = Rc::new(move |window, cx| {
            let _ = me.update(cx, |s, cx| s.close_shown_tab(window, cx));
        });
        let hub = self.hub.clone();
        let column = EdgeColumn {
            id: "panel",
            left: edge == Edge::Left,
            width,
            range: (size::PANEL_MIN.min(most), most),
            first_width: if wide { size::PANEL_WIDE } else { size::PANEL },
            body,
            focus: self.panel_focus.clone(),
            close,
            close_shown: Some(close_shown),
            escape: Some(Rc::new(move |window, cx| {
                let _ = escape.update(cx, |s, cx| s.panel_escape(window, cx));
            })),
            sized: Rc::new(move |width, keep, _, cx| {
                hub.update(cx, |h, cx| {
                    if wide {
                        h.set_wide_panel_width(width, keep, cx)
                    } else {
                        h.set_panel_width(width, keep, cx)
                    }
                });
            }),
        };
        Some(column.render(t, share, window, cx))
    }

    /// One part of the panel: its tabs, the head of the one showing and its
    /// content. Pressed, it is the part the user acts in.
    fn render_part(
        &mut self,
        content: &Panel,
        place: PartPlace,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = place.id;
        let tabs = self.panel_tabs(id, content, place.width, t, cx);
        let back = content.can_go_back(cx).then(|| {
            let shown = content.clone();
            let back: Act = Rc::new(move |window, cx| shown.go_back(window, cx));
            back
        });
        let section = Section {
            id: "panel",
            tabs: Some(tabs),
            head: content.head(window, cx),
            content: content.view.clone().into_any_element(),
            back,
            close: None,
        };
        // The line above it shares the height with the part there.
        let (at, height) = (place.at, place.drawn[place.at].1);
        let grip = at.checked_sub(1).map(|above| {
            let hub = self.hub.clone();
            let heights = place.drawn.to_vec();
            let both = heights[above].1 + height;
            let least = size::PART_MIN.min(both / 2.);
            kit::grip(
                t,
                format!("panel-line-{id}"),
                GripEdge::Top,
                height,
                (least, both - least),
                window,
                cx,
                move |height, phase, _, cx| {
                    let height = match phase {
                        Phase::Reset => both / 2.,
                        Phase::Moving | Phase::Kept => height,
                    };
                    let mut heights = heights.clone();
                    heights[above].1 = both - height;
                    heights[at].1 = height;
                    hub.update(cx, |h, cx| h.share_panel(&heights, cx));
                },
            )
        });
        let focus = self.hub.update(cx, |h, cx| h.part_focus(id, cx));
        div()
            .id(("panel-part", id))
            .debug_selector(move || format!("panel-part-{id}"))
            .track_focus(&focus)
            .size_full()
            .relative()
            .capture_any_mouse_down(cx.listener(move |s, _, _, cx| {
                s.hub.update(cx, |h, _| h.act_in_panel(Some(id)));
            }))
            .child(section.render(t))
            .children(self.drop_places(id, height, t, cx))
            .children(grip)
            .into_any_element()
    }

    /// What is there for one act, under the tabs or `alone`: its head with
    /// its own Close, and its content.
    fn render_under(
        &self,
        panel: &Panel,
        alone: bool,
        close: Act,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (me, name) = (cx.weak_entity(), panel.name.clone());
        let closes: Act = Rc::new(move |window, cx| {
            let _ = me.update(cx, |s, cx| s.close_panel_tab(&name, window, cx));
        });
        let shown = panel.clone();
        let section = Section {
            id: if alone { "panel" } else { "panel-under" },
            tabs: None,
            head: panel.head(window, cx),
            content: panel.view.clone().into_any_element(),
            back: (alone && panel.can_go_back(cx)).then(|| {
                let back: Act = Rc::new(move |window, cx| shown.go_back(window, cx));
                back
            }),
            close: Some((if alone { close } else { closes }, "Esc")),
        };
        self.passing_area(panel, section.render(t).into_any_element(), cx)
    }

    /// The top edge of `name`, there for one act and `height` tall, dragged
    /// to give it more or less of the panel; a double click puts back its
    /// share.
    fn passing_grip(
        &self,
        name: &str,
        height: f32,
        most: f32,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Deferred {
        let (me, name) = (cx.weak_entity(), name.to_string());
        kit::grip(
            t,
            "panel-under-line",
            GripEdge::Top,
            height,
            (size::PASSING_LEAST, most),
            window,
            cx,
            move |to, phase, _, cx| {
                let _ = me.update(cx, |s, cx| {
                    let heights = &s.hub.read(cx).settings.passing_heights;
                    let kept = heights.get(&name).copied();
                    let began = s.passing_drag.take();
                    let (to, keep) = match (phase, began) {
                        (Phase::Reset, _) => (None, true),
                        // Pressed and let go where it was.
                        (Phase::Kept, None) => return,
                        (Phase::Moving | Phase::Kept, began) => {
                            let began = began.unwrap_or((kept, height));
                            let is_back = (to - began.1).abs() < 1.;
                            let keep = phase == Phase::Kept;
                            if !keep {
                                s.passing_drag = Some(began);
                            }
                            (if is_back { began.0 } else { Some(to) }, keep)
                        }
                    };
                    s.hub
                        .update(cx, |h, cx| h.set_passing_height(&name, to, keep, cx));
                });
            },
        )
    }

    /// The part of the panel that holds what is there for one act: Escape
    /// and Ctrl+W with the keyboard in it close it alone.
    fn passing_area(
        &self,
        panel: &Panel,
        content: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = panel.name.clone();
        div()
            .id("panel-under")
            .debug_selector(|| "panel-under".into())
            .track_focus(&self.passing_focus)
            .size_full()
            .flex()
            .flex_col()
            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, window, cx| {
                let key = &e.keystroke;
                let closes = (key.key == "escape" && !key.modifiers.modified())
                    || (key.key == "w" && key.modifiers == gpui::Modifiers::control());
                if closes {
                    cx.stop_propagation();
                    s.close_panel_tab(&name, window, cx);
                }
            }))
            .child(content)
            .into_any_element()
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        self.view_changed(cx);
        self.veils.note(self.shown, &t);
        let page = self.render_page(window, cx);
        let side = self.render_side(&t, window, cx);
        let left = self.render_panel(Edge::Left, &t, window, cx);
        let right = self.render_panel(Edge::Right, &t, window, cx);
        let frame = self.hub.read(cx).frame.clone();
        div()
            .id("shell")
            .key_context("Shell")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .text_color(t.text)
            .font_family(theme::FAMILY)
            .text_size(px(size::TEXT))
            .capture_key_down(cx.listener(Self::capture_key))
            .on_key_down(cx.listener(Self::zoom_key))
            .on_key_down(cx.listener(|s, e, window, cx| {
                let frame = s.hub.read(cx).frame.clone();
                if frame::tab_key(&frame, e, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .child(Self::hears_presses(cx))
            .child(self.render_tab_bar(window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .children(side)
                    .children(left)
                    .child(
                        div()
                            .id("page")
                            .capture_any_mouse_down(cx.listener(Self::page_pressed))
                            .capture_any_mouse_up(cx.listener(Self::page_released))
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .relative()
                            .child(page)
                            .children(self.veils.page())
                            // The notices too: beside an open panel, never
                            // over its buttons ("Sent" would stand on Send).
                            .children(frame::over_page(&frame, window, cx)),
                    )
                    .children(right),
            )
            .children(frame::over_window(&frame, window, cx))
            .children(self.render_echo(cx))
            .children(self.veils.theme())
            .child(ahjo_app_kit::zoom::app_catch(self.app_wheel.clone(), {
                let hub = self.hub.downgrade();
                move |n, _, cx| {
                    let z = if n > 0 { Zoom::In } else { Zoom::Out };
                    let _ = hub.update(cx, |h, cx| h.zoom_app(z, n.abs(), cx));
                }
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::standing;

    #[test]
    fn the_tabs_that_stand_follow_from_the_width_alone() {
        // Six tabs and More; the widest left out is what More's place holds.
        let widths = [60., 80., 50., 90., 70., 60.];
        let fit = |room| standing(&widths, 40., 0., room);
        assert_eq!(fit(280.), 3, "60 + 80 + 50, and 90 at the end");
        assert_eq!(fit(279.), 2, "no room for the third and a 90");
        assert_eq!(fit(350.), 4, "the fourth, then 70 at the end");
        assert_eq!(fit(30.), 0, "More alone");
        // More's own words are the least its place takes.
        assert_eq!(standing(&[60., 20., 20.], 40., 0., 99.), 0);
        assert_eq!(standing(&[60., 20., 20.], 40., 0., 100.), 1);
        // The mark that follows a page's name there has room too.
        assert_eq!(standing(&widths, 40., 10., 289.), 2);
        assert_eq!(standing(&widths, 40., 10., 290.), 3);
    }
}
