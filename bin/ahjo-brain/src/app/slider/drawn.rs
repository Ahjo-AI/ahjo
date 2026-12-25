//! What the timeline draws: the strip along the sky's foot, and the sheet
//! beside the sky with the pages changed, or one of them.

use super::*;
use crate::app::views::{back_arrow, side_sheet};
use ahjo_app_kit::widgets::{boundary, select};
use gpui::{Div, ElementId, Hitbox, TextAlign, fill};

impl Slider {
    /// The child of the list's scroll that a row is: under the title, the
    /// heading and what the brain says of its answer; the desk's records
    /// under the line that shows more and a heading of their own.
    pub(super) fn child_of(&self, at: usize) -> usize {
        let pages = self.list.pages.len().min(self.most);
        d::OVER_ROWS + at + if at >= pages { 2 } else { 0 }
    }
}

/// What one frame of the strip shows.
struct Strip {
    counts: Rc<Vec<usize>>,
    strip: day_range::Strip,
    range: Range,
    playing: Option<Day>,
    /// Under the strip: its first day, the days chosen, and its last.
    labels: [String; 3],
}

/// Where the bars go: the bounds less the room for the edges and the words.
fn plot_of(b: Bounds<Pixels>) -> Bounds<Pixels> {
    Bounds::new(
        point(b.origin.x, b.origin.y + px(d::RISE)),
        gpui::size(
            b.size.width.max(px(1.)),
            (b.size.height - px(d::RISE + d::LABELS)).max(px(1.)),
        ),
    )
}

impl Strip {
    fn paint(&self, t: &Theme, b: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let plot = plot_of(b);
        let rise = px(d::RISE);
        day_range::paint_wash(t, self.strip, plot, rise, self.range, window);
        let most = self.counts.iter().copied().max().unwrap_or(1).max(1) as f32;
        let wide = self.strip.day_width(plot);
        let bar = (wide - px(d::GAP).min(wide * 0.3)).min(px(d::BAR_MOST));
        let floor = plot.bottom();
        for (i, &n) in self.counts.iter().enumerate() {
            let day = self.strip.first + i as Day;
            let high = match n {
                0 => d::EMPTY,
                n => (d::BARS * n as f32 / most).max(d::LEAST),
            };
            let ink = if self.playing == Some(day) {
                t.text
            } else if self.range.holds(day) {
                alpha(t.accent, if self.playing.is_some() { 0.5 } else { 1. })
            } else {
                alpha(t.dim, d::OUTSIDE)
            };
            let x = self.strip.x_of(plot, day) + (wide - bar) / 2.;
            let bar = Bounds::new(point(x, floor - px(high)), gpui::size(bar, px(high)));
            window.paint_quad(fill(bar, ink));
        }
        day_range::paint_edges(t, self.strip, plot, rise, self.range, window);
        self.label(t, plot, window, cx);
    }

    /// The words under the bars: the chosen days under themselves, and the
    /// strip's two ends where those leave them room.
    fn label(&self, t: &Theme, plot: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let shaped = |words: &str, is_chosen: bool, window: &mut Window| {
            let mut font = gpui::font(FAMILY);
            if is_chosen {
                font.weight = FontWeight::BOLD;
            }
            let run = gpui::TextRun {
                len: words.len(),
                font,
                color: if is_chosen { t.text } else { t.dim },
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let size = if is_chosen { d::CHOSEN } else { d::LABEL };
            (window.text_system()).shape_line(words.to_owned().into(), px(size), &[run], None)
        };
        let [first, chosen, last] = &self.labels;
        let chosen = shaped(chosen, true, window);
        let shown = self
            .playing
            .map_or(self.range, |day| Range::between(day, day));
        let from = self.strip.x_of(plot, shown.from);
        let to = self.strip.x_of(plot, shown.to + 1);
        let most = (plot.right() - chosen.width).max(plot.left());
        let x = ((from + to - chosen.width) / 2.).clamp(plot.left(), most);
        let y = plot.bottom() + px(d::LABELS - d::LINE);
        let (left, right) = (x - px(d::APART), x + chosen.width + px(d::APART));
        let mut put = |line: gpui::ShapedLine, x: Pixels| {
            let _ = line.paint(point(x, y), px(d::LINE), TextAlign::Left, None, window, cx);
        };
        put(chosen, x);
        // The one day there is stands there already.
        if self.strip.count == 1 {
            return;
        }
        let (first, last) = (shaped(first, false, window), shaped(last, false, window));
        let mut put = |line: gpui::ShapedLine, x: Pixels| {
            let _ = line.paint(point(x, y), px(d::LINE), TextAlign::Left, None, window, cx);
        };
        if plot.left() + first.width <= left {
            put(first, plot.left());
        }
        if plot.right() - last.width >= right {
            let x = plot.right() - last.width;
            put(last, x);
        }
    }
}

impl BrainApp {
    /// The strip along the sky's foot, or what is said while there is none;
    /// `over` is the room the foot's own words take under it.
    pub(in crate::app) fn timeline_bar(
        &self,
        t: &Theme,
        over: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let bar = div()
            .debug_selector(|| "timeline".into())
            .absolute()
            .left(px(chrome::INSET))
            .right(px(self.timeline_right()))
            .bottom(px(chrome::INSET + over))
            .px(px(chrome::INSET))
            .py(px(d::PAD))
            .flex()
            .items_center()
            .gap(px(chrome::INSET))
            .rounded(px(chrome::RADIUS))
            .bg(veil(t, chrome::PANEL_ALPHA))
            .text_size(px(chrome::TEXT))
            .occlude();
        // Without a sheet beside it, the bar closes itself.
        let close = || {
            kit::close(t, "close-timeline", Some("Esc"))
                .on_click(cx.listener(|me, _, _, cx| me.close_timeline(cx)))
        };
        let slider = match &self.timeline {
            Some(Timeline::Ready(slider)) => slider,
            Some(Timeline::Failed(error)) => {
                let why = format!("The brain's days were not read: {}", error.message);
                let words = div().flex_1().min_w_0().text_color(t.error);
                return bar
                    .child(words.child(select::label("bar-error", why)))
                    .child(
                        pane::act(t, "days-again", "Try again")
                            .debug_selector(|| "days-again".into())
                            .on_click(cx.listener(|me, _, _, cx| {
                                me.timeline = Some(Timeline::Reading);
                                me.read_days(cx);
                                cx.notify();
                            })),
                    )
                    .child(close())
                    .into_any_element();
            }
            other => {
                let words = match other {
                    Some(Timeline::Empty) => "No page of this brain has a change in its history.",
                    _ => "Reading the brain's days…",
                };
                return bar
                    .child(div().flex_1().text_color(t.text2).child(words))
                    .child(close())
                    .into_any_element();
            }
        };
        let strip = slider.history.strip();
        let playing = slider.playing.as_ref();
        let day = playing
            .and_then(Playing::day)
            .map(|i| strip.first + i as Day);
        let last = match strip.last() {
            day if day == slider.today => "Today".to_owned(),
            day => history::day_words(day, slider.today),
        };
        let shown = Strip {
            counts: Rc::new(slider.history.days.iter().map(|it| it.count()).collect()),
            strip,
            range: slider.range,
            playing: day,
            labels: [
                history::day_words(strip.first, slider.today),
                day.map_or_else(
                    || slider.title(),
                    |day| history::day_words(day, slider.today),
                ),
                last,
            ],
        };
        let (held, me, look) = (slider.held.clone(), cx.entity().downgrade(), t.clone());
        let drawn = canvas(
            |b, window, _| {
                // The words under the bars take a press too.
                day_range::hitbox(b, window)
            },
            boundary::paint(move |b: Bounds<Pixels>, hit: Hitbox, window, cx| {
                shown.paint(&look, b, window, cx);
                let (chosen, me) = (me.clone(), me.clone());
                let range = move |cx: &App| {
                    let range = |me: &Self, _: &App| me.slider().map(|it| it.range);
                    chosen.read_with(cx, range).ok().flatten()
                };
                day_range::follow(
                    &held,
                    strip,
                    plot_of(b),
                    &hit,
                    range,
                    window,
                    move |range, _, cx| {
                        let _ = me.update(cx, |me, cx| me.choose_days(range, cx));
                    },
                );
            }),
        )
        .size_full();
        // One day has nothing to play from one to the next.
        let can_play = playing.is_some() || slider.worked().len() > 1;
        let is_running = playing.is_some_and(|it| it.since.is_some());
        let play = div()
            .id("play")
            .debug_selector(|| "play".into())
            .flex_none()
            .w(px(d::PLAY))
            .h(px(chrome::SWITCH_HEIGHT))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(chrome::RADIUS))
            .child(if is_running { "Pause" } else { "Play" });
        let play = match can_play {
            true => play
                .cursor_pointer()
                .text_color(t.text2)
                .hover(|s| s.text_color(t.text).bg(t.raised))
                .tooltip(kit::tip(match is_running {
                    true => "Stop on this day (Space)",
                    false => "Light the chosen days one by one (Space)",
                }))
                .on_click(cx.listener(|me, _, _, cx| me.play_pause(cx))),
            false => play
                .text_color(alpha(t.dim, 0.6))
                .tooltip(kit::tip("Choose days with more than one day of changes")),
        };
        bar.child(
            div()
                .debug_selector(|| "timeline-strip".into())
                .flex_1()
                .min_w_0()
                .h(px(d::RISE + d::BARS + d::LABELS))
                .child(drawn),
        )
        .when(strip.count > 1, |bar| bar.child(play))
        .into_any_element()
    }

    /// The pages changed on the days chosen, or one of them, at the right.
    pub(in crate::app) fn timeline_sheet(&self, t: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let slider = self.slider()?;
        let k = self.reader_k();
        let content = match &slider.opened {
            Some(opened) => self.changed_page(t, k, opened, cx),
            None => self.changed_pages(t, k, slider, cx),
        };
        let bar = div()
            .absolute()
            .top(px(chrome::SHEET_BAR))
            .right(px(chrome::SHEET_BAR))
            .flex()
            .gap(px(4.))
            .when(slider.opened.is_some(), |bar| {
                let back = back_arrow(t, "back-to-days", "Back to the pages (Esc)");
                bar.child(back.on_click(cx.listener(|me, _, _, cx| me.close_row(cx))))
            })
            .child(
                kit::close(t, "close-timeline", None)
                    .on_click(cx.listener(|me, _, _, cx| me.close_timeline(cx))),
            );
        let sheet = side_sheet(t, reader::sheet_width(self.size.0, k));
        // Where the sheet takes the whole window, the strip stays under it.
        let sheet = match self.sheet_covers() {
            true => sheet.bottom(px(chrome::INSET * 2. + chrome::FOOT + d::ROOM)),
            false => sheet.h_full(),
        };
        Some(sheet.child(content).child(bar))
    }

    /// The sheet beside the sky leaves none of it.
    pub(in crate::app) fn sheet_covers(&self) -> bool {
        reader::sheet_width(self.size.0, self.reader_k()) >= self.size.0
    }

    fn changed_pages(
        &self,
        t: &Theme,
        k: f32,
        slider: &Slider,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let list = &slider.list;
        let quiet = |words: String| {
            div()
                .flex_none()
                .font_family(FAMILY)
                .text_size(px(d::COUNT * k))
                .text_color(t.dim)
                .child(words)
        };
        let is_nothing = list.pages.is_empty() && list.desk.is_empty();
        let heading = |words: String| {
            div()
                .flex_1()
                .min_w_0()
                .font_family(t.ty.display)
                .font_weight(t.ty.display_weight)
                .text_size(px(r::H2 * k))
                .line_height(px(r::BODY_LINE * k))
                .text_color(t.text)
                .child(words)
        };
        let headed = |words: String| {
            div()
                .flex_none()
                .pb(px(d::ROW_PAD))
                .flex()
                .items_center()
                .gap(px(chrome::INSET))
                .child(heading(words))
        };
        let head = match (is_nothing, list.pages.len()) {
            (true, _) => div()
                .flex_none()
                .text_size(px(r::BODY * k))
                .line_height(px(r::BODY_LINE * k))
                .text_color(t.text2)
                .child(match slider.range.days() {
                    1 => "No page changed on this day.",
                    _ => "No page changed on these days.",
                }),
            (_, n) => headed(format!("{} changed", pages(n))).when(slider.told.is_none(), |head| {
                head.child(quiet("Counting changes…".into()))
            }),
        };
        let mut col = pane::scroll("changed")
            .debug_selector(|| "changed".into())
            .size_full()
            .track_scroll(&slider.scroll)
            .px(px(r::PAD_X))
            .pt(px(r::PAD_TOP))
            .pb(px(r::FOOT))
            .font_family(t.ty.reading)
            .child(self.sheet_title(t, k, slider.title()).pb(px(r::HEAD_GAP)))
            .child(head)
            // The child the rows come after, there or not.
            .child(self.not_told(t, k, slider, cx));
        let shown = list.pages.len().min(slider.most);
        for (at, row) in list.pages.iter().take(shown).enumerate() {
            col = col.child(self.changed_row(t, k, at, row, cx));
        }
        let left = list.pages.len() - shown;
        col = col.child(div().flex_none().when(left > 0, |it| {
            it.pt(px(d::ROW_PAD)).flex().child(
                kit::link(t, "more-pages", format!("{left} more"), t.text2)
                    .debug_selector(|| "more-pages".into())
                    .font_family(FAMILY)
                    .text_size(px(ty::TITLE * k))
                    .on_click(cx.listener(|me, _, _, cx| {
                        if let Some(slider) = me.slider_mut() {
                            slider.most += d::MORE;
                            cx.notify();
                        }
                    })),
            )
        }));
        if !list.desk.is_empty() {
            let words = format!("{} of your desk answers", count(list.desk.len(), "record"));
            col = col.child(
                headed(words).pt(px(r::HEAD_GAP)).child(
                    kit::fold(t, "desk-records", slider.is_desk_open)
                        .debug_selector(|| "desk-records".into())
                        .flex_none()
                        .font_family(FAMILY)
                        .text_size(px(d::COUNT * k))
                        .on_click(cx.listener(|me, _, _, cx| {
                            if let Some(slider) = me.slider_mut() {
                                slider.is_desk_open = !slider.is_desk_open;
                                slider.at = None;
                                cx.notify();
                            }
                        })),
                ),
            );
            for (i, row) in list.desk.iter().enumerate() {
                if slider.is_desk_open {
                    col = col.child(self.changed_row(t, k, shown + i, row, cx));
                }
            }
        }
        if let Some(Ok(told)) = &slider.told
            && told.reordered > 0
        {
            let words = match told.reordered {
                1 => "1 reorganisation of many pages at once is not counted.".into(),
                n => format!("{n} reorganisations of many pages at once are not counted."),
            };
            col = col.child(quiet(words).pt(px(r::HEAD_GAP)));
        }
        col.into_any_element()
    }

    fn sheet_title(&self, t: &Theme, k: f32, words: String) -> Div {
        div()
            .flex_none()
            // Clear of the controls at the sheet's corner.
            .pr(px(chrome::INSET * 2.))
            .font_family(t.ty.display)
            .font_weight(t.ty.display_weight)
            .text_size(px(r::TITLE * k))
            .line_height(px(r::TITLE_LINE * k))
            .text_color(t.text)
            .child(words)
    }

    /// Why the changes are not counted, where they are not.
    fn not_told(&self, t: &Theme, k: f32, slider: &Slider, cx: &mut Context<Self>) -> Div {
        let line = div().flex_none();
        let Some(Err(error)) = &slider.told else {
            return line;
        };
        // The days alone say that nothing changed: there is none to count.
        if *slider.list == List::default() {
            return line;
        }
        let line = line
            .pb(px(d::ROW_PAD))
            .text_size(px(r::BODY * k))
            .line_height(px(r::BODY_LINE * k));
        if error.code == OLDER {
            let why = format!(
                "The changes are not counted, and a page opens as it is now: {}.",
                error.message.trim_end_matches('.')
            );
            return line
                .debug_selector(|| "changes-older".into())
                .text_color(t.text2)
                .child(select::label("changes-older", why));
        }
        let why = format!("The changes were not counted: {}", error.message);
        line.debug_selector(|| "changes-failed".into())
            .flex()
            .items_start()
            .gap(px(chrome::INSET))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(t.error)
                    .child(select::label("changes-error", why)),
            )
            .child(
                pane::act(t, "changes-again", "Try again")
                    .debug_selector(|| "changes-again".into())
                    .on_click(cx.listener(|me, _, _, cx| {
                        if let Some(slider) = me.slider_mut() {
                            slider.told = None;
                        }
                        me.ask_of_days(cx);
                        cx.notify();
                    })),
            )
    }

    fn changed_row(
        &self,
        t: &Theme,
        k: f32,
        at: usize,
        row: &Row,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let slider = self.slider();
        let is_at = slider.is_some_and(|it| it.at == Some(at));
        let ink = match (&self.data, row.page) {
            (Some(data), Some(page)) => {
                tokens::words(t, data.hues[data.corpus.pages[page].subject])
            }
            _ => t.text2,
        };
        let changes = row.changes.map(|n| match row.is_deleted {
            true => format!("deleted, {}", count(n, "change")),
            false => count(n, "change"),
        });
        let selector = format!("changed-{at}");
        div()
            .id(("changed", at))
            .debug_selector(move || selector)
            .flex_none()
            .mx(px(-d::ROW_PAD))
            .px(px(d::ROW_PAD))
            .py(px(d::ROW_PAD))
            .flex()
            .items_center()
            .gap(px(r::HEAD_GAP))
            .rounded(px(r::RADIUS))
            .cursor_pointer()
            .when(is_at, |row| row.bg(t.raised))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(d::ROW * k))
                    .line_height(px(d::ROW_LINE * k))
                    .text_color(ink)
                    .child(row.title.clone()),
            )
            .children(changes.map(|words| {
                div()
                    .flex_none()
                    .font_family(FAMILY)
                    .text_size(px(d::COUNT * k))
                    .text_color(t.dim)
                    .child(words)
            }))
            .on_hover(cx.listener(move |me, is_over: &bool, _, cx| {
                let is_at = me.slider().is_some_and(|it| it.at == Some(at));
                if *is_over || is_at {
                    me.point_at_row(is_over.then_some(at), cx);
                }
            }))
            .on_click(cx.listener(move |me, _, _, cx| me.open_row(at, cx)))
            .into_any_element()
    }

    /// One page: what came of it on the days chosen, who did it, and its
    /// words then and now.
    fn changed_page(
        &self,
        t: &Theme,
        k: f32,
        opened: &Opened,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let days = self.slider().map(Slider::title).unwrap_or_default();
        let page = (self.data.as_ref()).and_then(|data| data.corpus.by_path(&opened.path));
        let prose = || {
            div()
                .flex_none()
                .text_size(px(r::BODY * k))
                .line_height(px(r::BODY_LINE * k))
        };
        let mut col = pane::scroll("changed-page")
            .size_full()
            .track_scroll(&opened.scroll)
            .px(px(r::PAD_X))
            .pt(px(r::PAD_TOP))
            .pb(px(r::FOOT))
            .font_family(t.ty.reading)
            .child(
                div()
                    .flex_none()
                    .pb(px(r::HEAD_ROW))
                    .font_family(FAMILY)
                    .text_size(px(r::META * k))
                    .text_color(t.dim)
                    .child(days),
            )
            .child(self.sheet_title(t, k, opened.title.clone()));
        col = match &opened.change {
            None => col.child(
                prose()
                    .pt(px(r::HEAD_ROW))
                    .text_color(t.dim)
                    .child("Reading what changed…"),
            ),
            Some(Err(error)) => {
                let ink = if error.code == OLDER {
                    t.text2
                } else {
                    t.error
                };
                let why = format!("What changed was not read: {}", error.message);
                col.child(
                    prose()
                        .pt(px(r::HEAD_ROW))
                        .text_color(ink)
                        .child(select::label("page-error", why)),
                )
            }
            Some(Ok(change)) => {
                let [first, rest @ ..] = change.says.as_slice() else {
                    return col.into_any_element();
                };
                let on: merge::OnChoice = Rc::new(|_, _, _| {});
                col.child(
                    prose()
                        .debug_selector(|| "what-became".into())
                        .pt(px(r::HEAD_ROW))
                        .text_color(t.text2)
                        .child(first.clone()),
                )
                .children((rest.iter()).map(|words| prose().text_color(t.dim).child(words.clone())))
                .children(change.words.as_ref().map(|words| {
                    prose()
                        .debug_selector(|| "old-and-new".into())
                        .pt(px(r::HEAD_GAP))
                        .child(merge::prose(
                            ElementId::Name(format!("changed-{}", opened.asked).into()),
                            words,
                            "",
                            &on,
                        ))
                }))
            }
        };
        col.children(page.map(|page| {
            div().flex_none().flex().pt(px(r::HEAD_GAP)).child(
                kit::link(t, "read-page", "Read the page as it is now", t.text2)
                    .debug_selector(|| "read-page".into())
                    .font_family(FAMILY)
                    .text_size(px(r::META * k))
                    .on_click(cx.listener(move |me, _, _, cx| me.open(page, cx))),
            )
        }))
        .into_any_element()
    }
}
