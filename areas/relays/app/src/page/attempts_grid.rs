//! A step's attempts side by side (desk AH60, the mock in `ahjo-k8fg`):
//! one column per attempt, the things of one name in a row across them,
//! each attempt headed by why its gate failed or passed it. Ctrl+wheel sets
//! how many sit side by side, from every attempt at once to one large; past
//! the number of attempts each attempt lays its things out as a sheet. A
//! picture opens large beside what the gate said, and the arrows move to
//! the same picture in another attempt or to another picture.

use super::*;
use crate::store::attempts::{self as words, Outcome};
use crate::store::attempts_grid::{self as grid, Item, Kind as ItemKind, Looked, Row, Shape};
use crate::store::evidence::Image;
use ahjo_app_kit::ask::Ask;
use ahjo_app_kit::frame::Layer;
use ahjo_app_kit::host::Request;
use ahjo_app_kit::theme::Theme;
use ahjo_app_kit::zoom::{self, Zoom};
use ahjo_files_contract::commands::{FileList, FileRead, ListContent, ReadContent};
use ahjo_relays_contract::StepAttempt;
use gpui::{
    AnyElement, Bounds, Hsla, ObjectFit, Pixels, ScrollHandle, SharedString, Subscription,
    WeakEntity, img,
};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

/// The layers this view opens over the page.
const VIEW: &str = "attempts";
const LARGE: &str = "attempt-picture";
const READER: &str = "attempt-reader";

/// The column of row names at the left of the attempts.
const GUTTER: f32 = 150.;
/// Between two attempts, and between things in a sheet.
const GAP: f32 = 12.;
const SHEET_GAP: f32 = 6.;
/// A picture's shape until its own is read.
const ASPECT: f32 = 16. / 9.;
/// A text thing's height, as a share of its width, and at most.
const TEXT_SHARE: f32 = 0.42;
const TEXT_MOST: f32 = 170.;
/// The lines of a reason a head shows, wide and narrow.
const REASON_LINES: usize = 3;
const REASON_LINES_NARROW: usize = 6;
/// Narrower than this a head says less.
const HEAD_NARROW: f32 = 140.;
const HEAD_WIDE: f32 = 300.;
/// The longest side a thing's picture is kept at in the columns.
pub(super) const THUMB_MOST: u32 = 960;
/// The lines of a text file read for its excerpt.
const EXCERPT_LINES: usize = 40;
/// The large picture's magnification: a gesture's step, and the most.
const MAGNIFY_STEP: f32 = 1.25;
const MAGNIFY_MOST: f32 = 8.;
/// The film strip under the large picture.
const STRIP_H: f32 = 64.;
/// From this many rows the view offers to narrow them by name.
const FILTER_FROM: usize = 12;
/// The narrowing field's width.
const FILTER_W: f32 = 180.;
/// The glyph of a gate's verdict.
const GLYPH: f32 = 16.;

/// What the view keeps: what reading the outputs' paths found, the
/// pictures and texts read, the number across and the open large picture.
#[derive(Default)]
pub(super) struct Grid {
    looked: HashMap<String, Looked>,
    listing: HashSet<String>,
    thumbs: HashMap<String, Image>,
    full: HashMap<String, Image>,
    texts: HashMap<String, Option<String>>,
    /// The size each picture or text was read at: one that grew or shrank
    /// since, in an attempt still at work, is read again.
    read_bytes: HashMap<String, u64>,
    /// The run's event each folder was listed at, and the folders listed
    /// while their attempt was at work, which are listed again as the run
    /// moves on.
    listed_at: HashMap<String, usize>,
    live: HashSet<String>,
    /// Narrows the rows to the names holding its words, once there are
    /// many.
    filter: Option<Entity<TextField>>,
    /// Chosen with the zoom; `None` fits every attempt in view.
    across: Option<usize>,
    wheel: Rc<Cell<zoom::Wheel>>,
    large_wheel: Rc<Cell<zoom::Wheel>>,
    /// The body's room as last laid out.
    room: Rc<Cell<Option<Bounds<Pixels>>>>,
    lanes: ScrollHandle,
    /// The picture open large: its attempt's place and its name.
    large: Option<(usize, String)>,
    magnify: f32,
    /// What the reader shows: its title, its words and the file it is.
    reader: Option<(String, String, String)>,
    pub(super) open: bool,
}

impl Grid {
    /// What reading an output's path found, once read.
    pub(super) fn looked(&self, path: &str) -> Option<&Looked> {
        self.looked.get(path)
    }

    /// A picture's small copy, once asked for.
    pub(super) fn thumb(&self, path: &str) -> Option<&Image> {
        self.thumbs.get(path)
    }
}

/// A view drawing one of the page's layers.
pub(super) struct Drawn {
    page: WeakEntity<RelaysPage>,
    draw: fn(&mut RelaysPage, &mut Window, &mut Context<RelaysPage>) -> AnyElement,
    _page: Subscription,
}

impl Render for Drawn {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let draw = self.draw;
        self.page
            .update(cx, |page, cx| draw(page, window, cx))
            .unwrap_or_else(|_| div().into_any_element())
    }
}

fn drawn(
    page: &Entity<RelaysPage>,
    draw: fn(&mut RelaysPage, &mut Window, &mut Context<RelaysPage>) -> AnyElement,
    cx: &mut App,
) -> Entity<Drawn> {
    cx.new(|cx| Drawn {
        page: page.downgrade(),
        draw,
        _page: cx.observe(page, |_, _, cx| cx.notify()),
    })
}

/// The colour an outcome is marked in.
pub(super) fn tone(o: Outcome, t: &Theme) -> Hsla {
    match o {
        Outcome::Running | Outcome::Judging => t.running,
        Outcome::Waiting => t.needs,
        Outcome::Fail => t.fail,
        Outcome::Pass | Outcome::Picked => t.pass,
        Outcome::Done => t.done,
        Outcome::Stopped => t.text2,
    }
}

fn word(o: Outcome) -> &'static str {
    match o {
        Outcome::Picked => "picked",
        Outcome::Pass => "pass",
        Outcome::Fail => "fail",
        Outcome::Waiting => "waiting for you",
        Outcome::Judging => "judging",
        Outcome::Running => "running",
        Outcome::Stopped => "stopped",
        Outcome::Done => "done",
    }
}

fn hex(c: Hsla) -> String {
    let c = gpui::Rgba::from(c);
    let b = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    format!("#{:02x}{:02x}{:02x}", b(c.r), b(c.g), b(c.b))
}

thread_local! {
    static GLYPHS: std::cell::RefCell<HashMap<String, Arc<gpui::Image>>> = Default::default();
}

/// A gate's verdict as its gate: a small portcullis, down on a fail, up on
/// a pass, half way while it is decided; a ring while the attempt works.
fn glyph(o: Outcome, t: &Theme) -> AnyElement {
    glyph_in(o, tone(o, t), GLYPH)
}

/// [`glyph`] in this colour, at this size.
pub(super) fn glyph_in(o: Outcome, colour: Hsla, size: f32) -> AnyElement {
    let c = hex(colour);
    let key = format!("{o:?}{c}");
    let image = GLYPHS.with(|g| {
        g.borrow_mut()
            .entry(key)
            .or_insert_with(|| {
                // A gatehouse with crenels, its arch open below.
                let frame = format!(
                    r#"<path d="M2 23 V3 h4 v3 h3 V3 h6 v3 h3 V3 h4 v20 H17 V14 a5 5 0 0 0 -10 0 V23 Z" fill="{c}"/>"#
                );
                // The portcullis in the arch, lowered `down` of its way.
                let grate = |down: f32| {
                    let y = 9. + 14. * down;
                    let mut s = String::new();
                    for x in [9., 12., 15.] {
                        s += &format!(
                            r#"<line x1="{x}" y1="9" x2="{x}" y2="{y}" stroke="{c}" stroke-width="1.5"/>"#
                        );
                    }
                    s += &format!(
                        r#"<line x1="7" y1="{h}" x2="17" y2="{h}" stroke="{c}" stroke-width="1.5"/>"#,
                        h = y - 1.
                    );
                    s
                };
                let body = match o {
                    Outcome::Fail => frame + &grate(1.),
                    Outcome::Pass | Outcome::Picked => frame + &grate(0.2),
                    Outcome::Judging | Outcome::Waiting => frame + &grate(0.55),
                    Outcome::Running => format!(
                        r#"<circle cx="12" cy="13" r="8" fill="none" stroke="{c}" stroke-width="1.6" stroke-dasharray="3 3"/>"#
                    ),
                    Outcome::Stopped => {
                        format!(r#"<rect x="6" y="7" width="12" height="12" fill="{c}"/>"#)
                    }
                    Outcome::Done => format!(
                        r#"<circle cx="12" cy="13" r="8" fill="none" stroke="{c}" stroke-width="1.6"/><path d="M8 13 l3 3 l5 -6" fill="none" stroke="{c}" stroke-width="1.6"/>"#
                    ),
                };
                let svg = format!(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" width="48" height="48" viewBox="0 0 24 24">{body}</svg>"#
                );
                Arc::new(gpui::Image::from_bytes(
                    gpui::ImageFormat::Svg,
                    svg.into_bytes(),
                ))
            })
            .clone()
    });
    img(image).size(px(size)).flex_none().into_any_element()
}

/// Where a picture read is kept: made small for the columns, or whole.
fn store(g: &mut Grid, small: bool) -> &mut HashMap<String, Image> {
    if small { &mut g.thumbs } else { &mut g.full }
}

/// A picture made no bigger than `most` on its longest side.
fn decoded(
    format: gpui::ImageFormat,
    bytes: Vec<u8>,
    most: Option<u32>,
    svg: gpui::SvgRenderer,
) -> Result<Arc<gpui::RenderImage>, String> {
    let full = gpui::Image::from_bytes(format, bytes)
        .to_image_data(svg)
        .map_err(|e| e.to_string())?;
    let Some(most) = most else {
        return Ok(full);
    };
    let n = full.size(0);
    let (w, h) = (n.width.0 as u32, n.height.0 as u32);
    let scale = (most as f32 / w.max(h).max(1) as f32).min(1.);
    if scale >= 1. {
        return Ok(full);
    }
    let pixels = full.as_bytes(0).ok_or("no frame")?.to_vec();
    let buffer = image::RgbaImage::from_raw(w, h, pixels).ok_or("bad frame")?;
    let (sw, sh) = (
        ((w as f32 * scale).round() as u32).max(1),
        ((h as f32 * scale).round() as u32).max(1),
    );
    let small = image::imageops::thumbnail(&buffer, sw, sh);
    Ok(Arc::new(gpui::RenderImage::new(vec![image::Frame::new(
        small,
    )])))
}

/// One attempt as the view draws it.
struct Lane {
    attempt: StepAttempt,
    outcome: Outcome,
    items: Vec<Item>,
    reading: bool,
}

impl RelaysPage {
    /// Opens the view over the page, on the attempts read.
    pub(super) fn open_attempts(&mut self, cx: &mut Context<Self>) {
        if self.run.grid.open {
            return;
        }
        self.run.grid.open = true;
        let view = drawn(&cx.entity(), Self::attempts_view, cx);
        let page = cx.entity().downgrade();
        self.host.layer(
            Layer::new(VIEW, view)
                .focus(self.run.attempts_focus.clone())
                .on_dismiss(move |_, cx| {
                    let _ = page.update(cx, |p, cx| {
                        p.run.grid.open = false;
                        p.run.grid.large = None;
                        p.run.attempt_window = None;
                        cx.notify();
                    });
                }),
            cx,
        );
        self.grid_read(cx);
    }

    pub(super) fn end_attempts(&mut self, cx: &mut Context<Self>) {
        self.run.attempt_window = None;
        if self.run.grid.open {
            self.run.grid.open = false;
            self.host.close_layer(VIEW, cx);
        }
    }

    pub(super) fn waiting(&self) -> HashSet<String> {
        self.selected_run()
            .map(|r| r.waiting_gates.iter().map(|g| g.gate_id.clone()).collect())
            .unwrap_or_default()
    }

    fn lanes(&self) -> Vec<Lane> {
        let Some(window) = &self.run.attempt_window else {
            return vec![];
        };
        let waiting = self.waiting();
        let looked = &self.run.grid.looked;
        window
            .attempts()
            .iter()
            .map(|a| {
                let (items, reading) = grid::items(a, |p| looked.get(p));
                Lane {
                    attempt: a.clone(),
                    outcome: words::outcome(a, &waiting),
                    items,
                    reading,
                }
            })
            .collect()
    }

    /// Reads what the attempts' outputs name: each path's folder or file,
    /// then each picture made small and each text file's start.
    pub(super) fn grid_read(&mut self, cx: &mut Context<Self>) {
        let Some(window) = &self.run.attempt_window else {
            return;
        };
        let (node, run, at) = (window.node.clone(), window.run.clone(), window.read_at);
        // A path, and whether its attempt is still at work.
        let paths: Vec<(String, bool)> = window
            .attempts()
            .iter()
            .flat_map(|a| {
                let working = a.status == "running";
                a.outputs
                    .iter()
                    .filter_map(move |o| grid::path_of(o).map(|p| (p, working)))
            })
            .collect();
        self.look_at(&node, &run, paths, at, cx);
        let items: Vec<Item> = self.lanes().into_iter().flat_map(|l| l.items).collect();
        for item in items {
            let grid = &self.run.grid;
            let changed = grid
                .read_bytes
                .get(&item.path)
                .is_some_and(|b| *b != item.bytes);
            match item.kind {
                ItemKind::Picture if !grid.thumbs.contains_key(&item.path) || changed => {
                    self.run
                        .grid
                        .read_bytes
                        .insert(item.path.clone(), item.bytes);
                    self.read_picture(&node, &run, &item.path, Some(THUMB_MOST), cx);
                }
                ItemKind::Text
                    if !item.path.is_empty()
                        && (!grid.texts.contains_key(&item.path) || changed) =>
                {
                    self.run
                        .grid
                        .read_bytes
                        .insert(item.path.clone(), item.bytes);
                    self.read_excerpt(&node, &run, &item.path, cx);
                }
                _ => {}
            }
        }
    }

    /// Reads what each path an output names is: a folder's files, or a
    /// file. The attempts view and the board both show what it found. A
    /// path comes with whether its attempt is still at work; `at` is the
    /// run's event count the attempts were read at.
    pub(super) fn look_at(
        &mut self,
        node: &str,
        run: &str,
        paths: Vec<(String, bool)>,
        at: usize,
        cx: &mut Context<Self>,
    ) {
        for (path, working) in paths {
            if self.run.grid.listing.contains(&path) {
                continue;
            }
            // A folder listed while its attempt worked is listed again once
            // the run has moved on: what it shows grows as the work does.
            let grid = &self.run.grid;
            let again = grid.live.contains(&path)
                && grid.listed_at.get(&path).is_some_and(|seen| *seen < at);
            if grid.looked.contains_key(&path) && !again {
                continue;
            }
            if working {
                self.run.grid.live.insert(path.clone());
            } else {
                self.run.grid.live.remove(&path);
            }
            self.run.grid.listed_at.insert(path.clone(), at);
            // A name with a known kind is a file; only a folder is listed.
            if grid::kind_of(&path) != ItemKind::Other || has_extension(&path) {
                self.run.grid.looked.insert(path, Looked::File);
                continue;
            }
            self.run.grid.listing.insert(path.clone());
            let asked = self.host.call(
                NodeId(node.to_owned()),
                FileList {
                    path: Some(path.clone()),
                    limit: None,
                    cursor: None,
                },
                cx,
            );
            let (node, run) = (node.to_owned(), run.to_owned());
            cx.spawn(async move |this, cx| {
                let looked = match asked.await {
                    Ok(listed) => match listed.content {
                        ListContent::Folder(listing) => {
                            let mut files: Vec<(String, u64)> = listing
                                .entries
                                .into_iter()
                                .filter(|e| !e.folder)
                                .map(|e| (e.name, e.size))
                                .collect();
                            files.sort_by(|a, b| grid::natural(&a.0, &b.0));
                            Looked::Folder(files)
                        }
                        ListContent::Roots { .. } => Looked::File,
                    },
                    Err(_) => Looked::File,
                };
                let _ = this.update(cx, |page, cx| {
                    page.run.grid.listing.remove(&path);
                    if !page.grid_is_for(&node, &run) {
                        return;
                    }
                    page.run.grid.looked.insert(path, looked);
                    page.grid_read(cx);
                    page.board_read(cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// What is read for the attempts view or the board belongs to the run
    /// shown, on its node.
    fn grid_is_for(&self, node: &str, run: &str) -> bool {
        self.run.selected.as_deref() == Some(run)
            && self.state.selected.as_ref().is_some_and(|(n, _)| n == node)
    }

    pub(super) fn read_picture(
        &mut self,
        node: &str,
        run: &str,
        path: &str,
        most: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        let Some(format) = crate::store::evidence::image_format(path) else {
            return;
        };
        // What was read stays shown while it is read again.
        store(&mut self.run.grid, most.is_some())
            .entry(path.to_owned())
            .or_insert(Image::Loading);
        let asked = self.host.request(
            Request::get(
                NodeId(node.to_owned()),
                format!(
                    "{}?path={}",
                    ahjo_files_contract::FILE_BYTES_PATH,
                    super::run::segment(path)
                ),
            ),
            cx,
        );
        let svg = cx.svg_renderer();
        let (node, run, path) = (node.to_owned(), run.to_owned(), path.to_owned());
        cx.spawn(async move |this, cx| {
            let image = match asked.await {
                Ok(answer) if answer.ok() => {
                    let body = answer.body;
                    match cx
                        .background_executor()
                        .spawn(async move { decoded(format, body, most, svg) })
                        .await
                    {
                        Ok(image) => Image::Ready(image),
                        Err(error) => Image::Failed(error),
                    }
                }
                Ok(answer) => Image::Failed(answer.error_text()),
                Err(error) => Image::Failed(error.message),
            };
            let _ = this.update(cx, |page, cx| {
                if page.grid_is_for(&node, &run) {
                    store(&mut page.run.grid, most.is_some()).insert(path, image);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn read_excerpt(&mut self, node: &str, run: &str, path: &str, cx: &mut Context<Self>) {
        self.run.grid.texts.entry(path.to_owned()).or_insert(None);
        let asked = self.host.call(
            NodeId(node.to_owned()),
            FileRead {
                path: path.to_owned(),
                base64: false,
                line: None,
                lines: Some(EXCERPT_LINES),
            },
            cx,
        );
        let (node, run, path) = (node.to_owned(), run.to_owned(), path.to_owned());
        cx.spawn(async move |this, cx| {
            let text = match asked.await {
                Ok(read) => match read.content {
                    ReadContent::Text { text, .. } => Some(text),
                    ReadContent::Base64 { .. } => None,
                },
                Err(_) => None,
            };
            let _ = this.update(cx, |page, cx| {
                if page.grid_is_for(&node, &run) {
                    page.run.grid.texts.insert(path, text);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The number across now: the one chosen, held to the room, or the
    /// one that fits every attempt.
    fn across(&self, lanes: &[Lane], room: Bounds<Pixels>) -> usize {
        let (w, h) = (f32::from(room.size.width), f32::from(room.size.height));
        let width = (w - GUTTER).max(grid::NARROWEST);
        match self.run.grid.across {
            Some(n) => grid::zoomed(n, lanes.len(), width, 0),
            None => grid::fit(
                lanes.len(),
                lanes.iter().map(|l| l.items.len()).max().unwrap_or(1),
                width,
                h,
                ASPECT,
            ),
        }
    }

    fn grid_zoom(&mut self, z: Zoom, steps: i32, cx: &mut Context<Self>) {
        let lanes = self.lanes();
        let room = self.grid_room();
        match z {
            Zoom::Reset => self.run.grid.across = None,
            Zoom::In | Zoom::Out => {
                let now = self.across(&lanes, room);
                let width = (f32::from(room.size.width) - GUTTER).max(grid::NARROWEST);
                let n = if z == Zoom::In { steps } else { -steps };
                self.run.grid.across = Some(grid::zoomed(now, lanes.len(), width, n));
            }
        }
        cx.notify();
    }

    fn grid_room(&self) -> Bounds<Pixels> {
        self.run.grid.room.get().unwrap_or(Bounds {
            origin: gpui::point(px(0.), px(0.)),
            size: gpui::size(px(1400.), px(800.)),
        })
    }

    fn grid_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        // The filter's own keys stay the filter's.
        if self
            .run
            .grid
            .filter
            .as_ref()
            .is_some_and(|f| f.read(cx).is_focused(window))
        {
            return;
        }
        if let Some(z) = zoom::from_key(key, window, cx) {
            self.grid_zoom(z, 1, cx);
            cx.stop_propagation();
            return;
        }
        let Some(open) = self.run.attempt_window.as_mut() else {
            return;
        };
        if key.modifiers.control || key.modifiers.alt || key.modifiers.platform {
            return;
        }
        let numbers = open.numbers();
        match key.key.as_str() {
            "left" => open.step(-1),
            "right" => open.step(1),
            "home" => {
                if let Some(n) = numbers.first() {
                    open.choose(*n);
                }
            }
            "end" => {
                if let Some(n) = numbers.last() {
                    open.choose(*n);
                }
            }
            "enter" => {
                let chosen = open.chosen();
                let lanes = self.lanes();
                if let Some((at, lane)) = lanes
                    .iter()
                    .enumerate()
                    .find(|(_, l)| Some(l.attempt.attempt) == chosen)
                    && let Some(first) = lane.items.iter().find(|i| i.kind == ItemKind::Picture)
                {
                    let name = first.name.clone();
                    self.open_large(at, name, cx);
                }
                cx.stop_propagation();
                return;
            }
            digit if digit.len() == 1 && digit.bytes().all(|c| c.is_ascii_digit()) => {
                let n = digit.parse::<i64>().unwrap_or(0);
                if !numbers.contains(&n) {
                    return;
                }
                open.choose(n);
            }
            _ => return,
        }
        self.reveal_chosen();
        cx.stop_propagation();
        cx.notify();
    }

    /// Scrolls the chosen attempt's column into view.
    fn reveal_chosen(&self) {
        let Some(window) = &self.run.attempt_window else {
            return;
        };
        if let Some(at) = window
            .numbers()
            .iter()
            .position(|n| Some(*n) == window.chosen())
        {
            self.run.grid.lanes.scroll_to_item(at);
        }
    }

    fn open_large(&mut self, at: usize, name: String, cx: &mut Context<Self>) {
        self.run.grid.large = Some((at, name));
        self.run.grid.magnify = 1.;
        self.read_large(cx);
        if !self.host.is_open(LARGE, cx) {
            let view = drawn(&cx.entity(), Self::large_view, cx);
            let page = cx.entity().downgrade();
            self.host.layer(
                Layer::new(LARGE, view)
                    .focus(self.run.large_focus.clone())
                    .on_dismiss(move |_, cx| {
                        let _ = page.update(cx, |p, cx| {
                            p.run.grid.large = None;
                            p.run.grid.full.clear();
                            cx.notify();
                        });
                    }),
                cx,
            );
        }
        cx.notify();
    }

    fn large_item(&self, lanes: &[Lane]) -> Option<(usize, Item)> {
        let (at, name) = self.run.grid.large.as_ref()?;
        let lane = lanes.get(*at)?;
        let item = lane.items.iter().find(|i| &i.name == name)?.clone();
        Some((*at, item))
    }

    /// Reads the open picture whole, and lets go of the others.
    fn read_large(&mut self, cx: &mut Context<Self>) {
        let lanes = self.lanes();
        let Some((_, item)) = self.large_item(&lanes) else {
            return;
        };
        self.run.grid.full.retain(|p, _| *p == item.path);
        if self.run.grid.full.contains_key(&item.path) {
            return;
        }
        if let Some(window) = &self.run.attempt_window {
            let (node, run) = (window.node.clone(), window.run.clone());
            self.read_picture(&node, &run, &item.path, None, cx);
        }
    }

    fn large_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if let Some(z) = zoom::from_key(key, window, cx) {
            self.magnify(z, 1, cx);
            cx.stop_propagation();
            return;
        }
        if key.modifiers.control || key.modifiers.alt || key.modifiers.platform {
            return;
        }
        let lanes = self.lanes();
        let Some((at, name)) = self.run.grid.large.clone() else {
            return;
        };
        let items: Vec<Vec<Item>> = lanes.iter().map(|l| l.items.clone()).collect();
        let next = match key.key.as_str() {
            "left" | "right" => {
                let d = if key.key == "left" { -1 } else { 1 };
                (grid::along(&items, at, &name, d), name)
            }
            "up" | "down" => {
                let d = if key.key == "up" { -1 } else { 1 };
                let rows = grid::rows(&items);
                let to = grid::picture_along(&rows, &name, d).unwrap_or(name);
                // The same attempt, or the nearest that made it.
                let at = if items[at].iter().any(|i| i.name == to) {
                    at
                } else {
                    let back = grid::along(&items, at, &to, -1);
                    if back != at {
                        back
                    } else {
                        grid::along(&items, at, &to, 1)
                    }
                };
                (at, to)
            }
            _ => return,
        };
        if let Some(open) = self.run.attempt_window.as_mut()
            && let Some(lane) = lanes.get(next.0)
        {
            open.choose(lane.attempt.attempt);
        }
        self.run.grid.large = Some(next);
        self.run.grid.magnify = 1.;
        self.read_large(cx);
        cx.stop_propagation();
        cx.notify();
    }

    fn magnify(&mut self, z: Zoom, steps: i32, cx: &mut Context<Self>) {
        let m = &mut self.run.grid.magnify;
        *m = match z {
            Zoom::Reset => 1.,
            Zoom::In => (*m * MAGNIFY_STEP.powi(steps)).min(MAGNIFY_MOST),
            Zoom::Out => (*m / MAGNIFY_STEP.powi(steps)).max(1.),
        };
        cx.notify();
    }

    pub(super) fn open_reader(
        &mut self,
        title: String,
        text: String,
        path: String,
        cx: &mut Context<Self>,
    ) {
        self.run.grid.reader = Some((title, text, path));
        let view = drawn(&cx.entity(), Self::reader_view, cx);
        let page = cx.entity().downgrade();
        self.host.layer(
            Layer::new(READER, view)
                .card()
                .middle()
                .closes_outside()
                .on_dismiss(move |_, cx| {
                    let _ = page.update(cx, |p, cx| {
                        p.run.grid.reader = None;
                        cx.notify();
                    });
                }),
            cx,
        );
        cx.notify();
    }

    /// A verdict in full: the gate's reason and each line of its evidence.
    fn open_verdict(&mut self, attempt: &StepAttempt, cx: &mut Context<Self>) {
        let waiting = self.waiting();
        let mut text = String::new();
        for v in &attempt.verdicts {
            text += &format!(
                "{}\n\n{}\n",
                words::verdict_headline(v, &waiting),
                v.reason.text
            );
            for e in &v.evidence {
                text += &format!("\n• {}", e.text.text);
            }
            text += "\n\n";
        }
        if let Some(stop) = &attempt.stop_reason {
            text += &stop.text;
        }
        self.open_reader(
            format!("Attempt {}", attempt.attempt),
            text.trim().to_owned(),
            String::new(),
            cx,
        );
    }

    fn open_item(&mut self, at: usize, item: &Item, cx: &mut Context<Self>) {
        match item.kind {
            ItemKind::Picture => self.open_large(at, item.name.clone(), cx),
            _ if item.path.is_empty() => {
                self.open_reader(item.name.clone(), item.text.clone(), String::new(), cx)
            }
            _ => {
                if let Some(window) = &self.run.attempt_window {
                    let node = window.node.clone();
                    self.open_beside(&node, &item.path, cx);
                }
            }
        }
    }

    /// Picks the chosen attempt at the gate that waits for a pick on this
    /// step: the gate, its request and the attempts it picks from.
    fn pick_waiting(&self) -> Option<(String, u64, Vec<i64>)> {
        let window = self.run.attempt_window.as_ref()?;
        let run = self.selected_run()?;
        run.waiting_gates.iter().find_map(|gate| {
            let pick = gate.pick.as_ref()?;
            (pick.get("step_id")?.as_str()? == window.step).then(|| {
                (
                    gate.gate_id.clone(),
                    gate.requested_seq,
                    pick.get("candidates")
                        .and_then(|v| v.as_array())
                        .map(|c| c.iter().filter_map(|n| n.as_i64()).collect())
                        .unwrap_or_default(),
                )
            })
        })
    }

    fn attempts_view(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = &theme(cx).clone();
        // Many rows can be narrowed to the names holding some words.
        let mut lanes = self.lanes();
        let all: Vec<Vec<Item>> = lanes.iter().map(|l| l.items.clone()).collect();
        let many = grid::rows(&all).len() >= FILTER_FROM;
        if many && self.run.grid.filter.is_none() {
            let field = cx.new(|cx| TextField::new(cx, "Filter outputs"));
            cx.observe(&field, |_, _, cx| cx.notify()).detach();
            self.run.grid.filter = Some(field);
        }
        let narrow = match (&self.run.grid.filter, many) {
            (Some(field), true) => field.read(cx).text.trim().to_lowercase(),
            _ => String::new(),
        };
        if !narrow.is_empty() {
            for lane in &mut lanes {
                lane.items
                    .retain(|i| i.name.to_lowercase().contains(&narrow));
            }
        }
        let Some(window) = &self.run.attempt_window else {
            return div().into_any_element();
        };
        let title = window.title.clone();
        let chosen = window.chosen();
        let run_name = self
            .selected_run()
            .map(|r| {
                let relay = self
                    .run
                    .frozen
                    .as_ref()
                    .map(|f| f.title.clone())
                    .unwrap_or_default();
                if relay.is_empty() {
                    r.run_id.clone()
                } else {
                    relay
                }
            })
            .unwrap_or_default();
        let room = self.grid_room();
        let across = self.across(&lanes, room);
        let shape = grid::shape(across, lanes.len());
        let reasons: Vec<String> = lanes
            .iter()
            .map(|l| {
                l.attempt
                    .verdicts
                    .iter()
                    .map(|v| v.reason.text.clone())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect();
        let heads = grid::heads(&reasons);
        let items: Vec<Vec<Item>> = lanes.iter().map(|l| l.items.clone()).collect();
        let rows = grid::rows(&items);
        let pick = self.pick_waiting();
        let settled = window
            .attempts()
            .iter()
            .rev()
            .find(|a| {
                matches!(
                    words::outcome(a, &self.waiting()),
                    Outcome::Pass | Outcome::Picked
                )
            })
            .map(|a| a.attempt);

        // The head: where this is, the attempts in one line, the zoom.
        let mut strip = div().flex().items_center().gap(px(size::POPUP_GAP));
        for lane in &lanes {
            let n = lane.attempt.attempt;
            let selector = format!("attempt-pip-{n}");
            let on = Some(n) == chosen;
            strip = strip.child(
                div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .flex()
                    .items_center()
                    .gap(px(size::POPUP_GAP))
                    .px(px(size::POPUP_GAP))
                    .h(px(size::CONTROL - size::POPUP_GAP))
                    .rounded(px(size::RADIUS_SMALL))
                    .border_1()
                    .border_color(if on { t.accent } else { t.divider })
                    .when(on, |d| d.bg(t.raised))
                    .cursor_pointer()
                    .text_size(px(size::SMALL))
                    .text_color(t.text2)
                    .tooltip(kit::tip(format!("Attempt {n}: {}", word(lane.outcome))))
                    .child(n.to_string())
                    .child(glyph(lane.outcome, t))
                    .on_click(cx.listener(move |p, _, _, cx| {
                        if let Some(w) = &mut p.run.attempt_window {
                            w.choose(n);
                        }
                        p.reveal_chosen();
                        cx.notify();
                    })),
            );
        }
        let narrow_by = self.run.grid.filter.clone().filter(|_| many).map(|field| {
            div()
                .debug_selector(|| "attempts-filter".into())
                .w(px(FILTER_W))
                .child(field)
        });
        let zoom_bar = div()
            .flex()
            .items_center()
            .gap(px(size::POPUP_GAP))
            .children(narrow_by)
            .child(
                kit::button(t, "attempts-zoom-out", "−", Kind::Quiet)
                    .tooltip(kit::tip("More side by side (Ctrl+wheel)"))
                    .on_click(cx.listener(|p, _, _, cx| p.grid_zoom(Zoom::Out, 1, cx))),
            )
            .child(
                div()
                    .debug_selector(|| "attempts-across".into())
                    .text_size(px(size::NOTE))
                    .text_color(t.text2)
                    .child(format!("{across} across")),
            )
            .child(
                kit::button(t, "attempts-zoom-in", "+", Kind::Quiet)
                    .tooltip(kit::tip("Fewer, larger (Ctrl+wheel)"))
                    .on_click(cx.listener(|p, _, _, cx| p.grid_zoom(Zoom::In, 1, cx))),
            )
            .child(
                kit::option(t, "attempts-fit", "Fit", self.run.grid.across.is_none())
                    .tooltip(kit::tip("Every attempt in view"))
                    .on_click(cx.listener(|p, _, _, cx| p.grid_zoom(Zoom::Reset, 1, cx))),
            );
        let head = div()
            .flex()
            .items_center()
            .gap(px(size::HEAD_GAP))
            .h(px(size::TAB_BAR))
            .pl(px(size::PAD))
            // Room for the close control the shell draws at the top right.
            .pr(px(size::PAD + size::CLOSE + size::HEAD_GAP))
            .border_b_1()
            .border_color(t.divider)
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(size::HEAD_GAP))
                    .min_w_0()
                    .child(
                        div()
                            .text_color(t.text2)
                            .text_ellipsis()
                            .child(format!("{run_name} /")),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(theme_ty::TITLE))
                            .child(title),
                    ),
            )
            .child(strip)
            .child(div().flex_1())
            // Nothing to lay out leaves nothing for the zoom to set.
            .when(!rows.is_empty() || !narrow.is_empty(), |d| {
                d.child(zoom_bar)
            });

        // The body: heads, then the rows or each attempt's sheet.
        let w = f32::from(room.size.width);
        let (lane_w, gutter) = match shape {
            Shape::Lanes { shown } => (
                ((w - GUTTER - GAP * (shown as f32 + 1.)) / shown as f32).max(grid::NARROWEST),
                true,
            ),
            Shape::Sheets { .. } => (
                ((w - GAP * (lanes.len() as f32 + 1.)) / lanes.len().max(1) as f32)
                    .max(grid::NARROWEST),
                false,
            ),
        };
        let mut heads_row = div().flex().items_stretch().gap(px(GAP)).px(px(GAP));
        // Sheets have no gutter: the sentence every verdict shares goes
        // above the heads, once, as the heads leave it out.
        let shared_line = (!gutter)
            .then(|| heads.shared.clone())
            .flatten()
            .map(|(n, of, said)| {
                div()
                    .px(px(GAP))
                    .pt(px(size::HEAD_PAD))
                    .text_size(px(size::SMALL))
                    .text_color(t.dim)
                    .child(format!("{n} of {of} verdicts also say"))
                    .child(
                        div()
                            .text_color(t.text2)
                            .font_family(t.ty.reading)
                            .line_clamp(REASON_LINES_NARROW)
                            .child(said),
                    )
            });
        if gutter {
            heads_row = heads_row.child(
                div()
                    .w(px(GUTTER - GAP))
                    .flex_none()
                    .pt(px(size::HEAD_PAD))
                    .text_size(px(size::SMALL))
                    .text_color(t.dim)
                    .when_some(heads.shared.clone(), |d, (n, of, said)| {
                        d.child(format!("{n} of {of} verdicts also say")).child(
                            div()
                                .mt(px(size::POPUP_GAP))
                                .text_color(t.text2)
                                .font_family(t.ty.reading)
                                .line_clamp(REASON_LINES_NARROW)
                                .child(said),
                        )
                    }),
            );
        }
        for (i, lane) in lanes.iter().enumerate() {
            heads_row = heads_row.child(self.lane_head(
                lane,
                &heads.own[i],
                lane_w,
                Some(lane.attempt.attempt) == settled,
                Some(lane.attempt.attempt) == chosen,
                i > 0 && lanes[i - 1].outcome == Outcome::Fail,
                pick.as_ref(),
                t,
                cx,
            ));
        }
        let mut content = div()
            .flex()
            .flex_col()
            .gap(px(GAP))
            .px(px(GAP))
            .pb(px(size::PAD));
        match shape {
            _ if rows.is_empty() && !narrow.is_empty() => {
                content = content.child(
                    pane::empty(t, "No output has a name like that.", None).into_any_element(),
                )
            }
            _ if rows.is_empty() => content = content.child(self.nothing(&lanes, t)),
            Shape::Lanes { .. } => {
                for row in &rows {
                    content = content.child(self.grid_row(row, &lanes, lane_w, t, cx));
                }
            }
            Shape::Sheets { per_lane } => {
                let mut sheets = div().flex().items_start().gap(px(GAP));
                for (i, lane) in lanes.iter().enumerate() {
                    sheets = sheets.child(self.sheet(i, lane, lane_w, per_lane, t, cx));
                }
                content = content.child(sheets);
            }
        }
        let page = cx.entity().downgrade();
        let room_cell = self.run.grid.room.clone();
        let measured = gpui::canvas(
            move |bounds, window, cx| {
                if room_cell.get() != Some(bounds) {
                    room_cell.set(Some(bounds));
                    // A refresh while the frame is drawn does nothing.
                    window.defer(cx, |window, _| window.refresh());
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let body = div()
            .flex_1()
            .min_h_0()
            .relative()
            .child(measured)
            .child(
                pane::scroll_x("attempts-lanes")
                    .track_scroll(&self.run.grid.lanes)
                    .size_full()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .h_full()
                            .min_w_full()
                            .children(shared_line)
                            .child(heads_row)
                            .child(
                                pane::scroll("attempts-rows")
                                    .flex_1()
                                    .pt(px(GAP))
                                    .child(content),
                            ),
                    ),
            )
            .child(zoom::catch(self.run.grid.wheel.clone(), move |n, _, cx| {
                let _ = page.update(cx, |p, cx| {
                    let z = if n > 0 { Zoom::In } else { Zoom::Out };
                    p.grid_zoom(z, n.abs(), cx);
                });
            }));
        let mut root = div()
            .id("attempts-window")
            .debug_selector(|| "attempts-window".into())
            .track_focus(&self.run.attempts_focus)
            .on_key_down(cx.listener(Self::grid_key))
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .text_color(t.text)
            .child(head)
            .child(body);
        if let Some((gate, seq, candidates)) = pick
            && let Some(n) = chosen.filter(|n| candidates.contains(n))
        {
            root = root.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(size::HEAD_GAP))
                    .p(px(size::HEAD_PAD))
                    .border_t_1()
                    .border_color(t.divider)
                    .child(
                        div()
                            .flex_1()
                            .debug_selector(|| "attempt-pick-reason".into())
                            .child(self.run.attempt_reason.clone()),
                    )
                    .child(
                        kit::button(
                            t,
                            "attempts-pick-go",
                            format!("Pick attempt {n}"),
                            Kind::Primary,
                        )
                        .debug_selector(|| "attempts-pick-go".into())
                        .on_click(cx.listener(move |page, _, _, cx| {
                            let reason = page.run.attempt_reason.read(cx).text.trim().to_owned();
                            page.pick_with_reason(&gate, seq, (None, n), Some(reason), cx);
                        })),
                    ),
            );
        }
        root.into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn lane_head(
        &self,
        lane: &Lane,
        own: &str,
        width: f32,
        settled: bool,
        chosen: bool,
        sent_back: bool,
        pick: Option<&(String, u64, Vec<i64>)>,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let a = &lane.attempt;
        let n = a.attempt;
        let narrow = width < HEAD_NARROW;
        let wide = width >= HEAD_WIDE;
        let timing = words::timing(a, time::OffsetDateTime::now_utc());
        // Narrower, how long it took says more than when it started.
        let timing = match timing.split_once(" · ") {
            Some((_, took)) if !wide => took.to_owned(),
            _ => timing,
        };
        let evidence: usize = a.verdicts.iter().map(|v| v.evidence.len()).sum();
        let reason = if own.trim().is_empty() {
            match (lane.outcome, a.stop_reason.as_ref()) {
                (_, Some(stop)) => stop.text.clone(),
                (Outcome::Running, _) => "Working.".into(),
                (Outcome::Judging, _) => "Being judged.".into(),
                (Outcome::Waiting, _) => "Waits for you on the board.".into(),
                _ => String::new(),
            }
        } else {
            own.to_owned()
        };
        let selector = format!("attempt-card-{n}");
        let attempt = a.clone();
        let mut title = div()
            .flex()
            .items_center()
            .gap(px(size::POPUP_GAP))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(chosen, |d| {
                        d.underline()
                            .debug_selector(move || format!("attempt-chosen-{n}"))
                    })
                    .child(if narrow {
                        n.to_string()
                    } else {
                        format!("Attempt {n}")
                    }),
            )
            .child(div().flex_1())
            .child(glyph(lane.outcome, t));
        if !narrow {
            title = title.child(
                div()
                    .text_size(px(size::SMALL))
                    .text_color(tone(lane.outcome, t))
                    .child(word(lane.outcome)),
            );
        }
        let mut head = div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .w(px(width))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(size::POPUP_GAP))
            .p(px(size::HEAD_PAD))
            .rounded(px(size::RADIUS_PANEL))
            .border_1()
            .border_color(if settled { t.accent } else { t.divider })
            .bg(if settled { t.raised } else { t.surface })
            .cursor_pointer()
            .on_click(cx.listener(move |p, _, _, cx| {
                if let Some(w) = &mut p.run.attempt_window {
                    w.choose(n);
                }
                cx.notify();
            }));
        if sent_back {
            head = head.child(
                div()
                    .id("attempt-sent-back")
                    .text_size(px(size::SMALL))
                    .text_color(t.fail)
                    .tooltip(kit::tip("The gate sent the attempt before back"))
                    .child("↷ sent back"),
            );
        }
        head = head.child(title);
        if !timing.is_empty() {
            head = head.child(
                div()
                    .text_size(px(size::SMALL))
                    .text_color(t.dim)
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(timing),
            );
        }
        if !reason.is_empty() {
            head = head.child(
                div()
                    .id(SharedString::from(format!("attempt-reason-{n}")))
                    .font_family(t.ty.reading)
                    .text_size(px(if narrow { size::SMALL } else { size::NOTE }))
                    .line_clamp(if narrow {
                        REASON_LINES_NARROW
                    } else {
                        REASON_LINES
                    })
                    .text_color(t.text)
                    .tooltip(kit::tip(reason.clone()))
                    .child(reason),
            );
        }
        let mut links = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(size::HEAD_GAP));
        if !a.verdicts.is_empty() || a.stop_reason.is_some() {
            let label = match (wide, evidence) {
                (true, 0) => "Full verdict".to_string(),
                (true, 1) => "Full verdict · 1 line of evidence".to_string(),
                (true, e) => format!("Full verdict · {e} lines of evidence"),
                (false, _) => "Verdict".to_string(),
            };
            links = links.child(
                div()
                    .id(SharedString::from(format!("attempt-verdict-{n}")))
                    .debug_selector(move || format!("attempt-verdict-{n}"))
                    .text_size(px(size::SMALL))
                    .text_color(t.accent)
                    .cursor_pointer()
                    .child(label)
                    .on_click(cx.listener(move |p, _, _, cx| {
                        cx.stop_propagation();
                        p.open_verdict(&attempt, cx);
                    })),
            );
        }
        if lane.outcome == Outcome::Running
            && let Some(session) = a
                .seats
                .iter()
                .map(|s| s.session.clone())
                .find(|s| !s.is_empty())
        {
            let node = self
                .run
                .attempt_window
                .as_ref()
                .map(|w| w.node.clone())
                .unwrap_or_default();
            links = links.child(
                div()
                    .id(SharedString::from(format!("attempt-session-{n}")))
                    .text_size(px(size::SMALL))
                    .text_color(t.accent)
                    .cursor_pointer()
                    .child(if wide { "Open its session" } else { "Session" })
                    .on_click(cx.listener(move |p, _, _, cx| {
                        cx.stop_propagation();
                        if let Err(e) = p.host.ask(
                            Ask::Reveal {
                                what: "session".into(),
                                id: session.clone(),
                                node: Some(NodeId(node.clone())),
                                part: None,
                                // In Peek over this page (desk AH138).
                                beside: true,
                            },
                            cx,
                        ) {
                            p.run.error = Some(e.message);
                            cx.notify();
                        }
                    })),
            );
        }
        if let Some((_, _, candidates)) = pick
            && candidates.contains(&n)
        {
            links = links.child(
                div()
                    .text_size(px(size::SMALL))
                    .text_color(t.needs)
                    .child("can be picked"),
            );
        }
        head.child(links).into_any_element()
    }

    fn grid_row(
        &self,
        row: &Row,
        lanes: &[Lane],
        lane_w: f32,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tall = self.row_height(row, lanes, lane_w);
        let mut line = div().flex().items_start().gap(px(GAP)).child(
            div()
                .w(px(GUTTER - GAP))
                .flex_none()
                .flex()
                .flex_col()
                .text_size(px(size::SMALL))
                .child(
                    div()
                        .text_color(t.text2)
                        .text_ellipsis()
                        .child(row.name.clone()),
                )
                .when(row.made < lanes.len(), |d| {
                    d.child(div().text_color(t.dim).child(format!(
                        "in {} of {}",
                        row.made,
                        lanes.len()
                    )))
                }),
        );
        for (at, lane) in lanes.iter().enumerate() {
            let cell = match lane.items.iter().find(|i| i.name == row.name) {
                Some(item) => {
                    let first_picture = item.kind == ItemKind::Picture
                        && lane
                            .items
                            .iter()
                            .find(|i| i.kind == ItemKind::Picture)
                            .map(|i| &i.name)
                            == Some(&item.name);
                    self.cell(at, lane, item, lane_w, tall, first_picture, false, t, cx)
                }
                None => self.absent(lane, lane_w, tall, t),
            };
            line = line.child(cell);
        }
        line.into_any_element()
    }

    /// A row's height: its pictures' shape, text at a share of the width,
    /// a file's name and size on one line.
    fn row_height(&self, row: &Row, lanes: &[Lane], lane_w: f32) -> f32 {
        match row.kind {
            ItemKind::Picture => {
                let aspect = lanes
                    .iter()
                    .filter_map(|l| l.items.iter().find(|i| i.name == row.name))
                    .find_map(|i| match self.run.grid.thumbs.get(&i.path) {
                        Some(Image::Ready(img)) => {
                            let s = img.size(0);
                            (s.height.0 > 0).then(|| s.width.0 as f32 / s.height.0 as f32)
                        }
                        _ => None,
                    })
                    .unwrap_or(ASPECT);
                lane_w / aspect
            }
            ItemKind::Text => (lane_w * TEXT_SHARE).min(TEXT_MOST),
            ItemKind::Clip => (lane_w / ASPECT).min(TEXT_MOST),
            ItemKind::Other => size::ROW * 1.5,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn cell(
        &self,
        at: usize,
        lane: &Lane,
        item: &Item,
        width: f32,
        tall: f32,
        first_picture: bool,
        caption: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let n = lane.attempt.attempt;
        let id = SharedString::from(format!("attempt-{n}-{}", item.name));
        let open = item.clone();
        let tip = match item.kind {
            ItemKind::Picture => format!("{} · open large", item.name),
            ItemKind::Clip => format!("{} · play in Files", item.name),
            _ if item.path.is_empty() => format!("{} · read it", item.name),
            _ => format!("{} · open in Files", item.name),
        };
        let mut cell = div()
            .id(id)
            .w(px(width))
            .h(px(tall))
            .flex_none()
            .rounded(px(size::RADIUS))
            .overflow_hidden()
            .cursor_pointer()
            .tooltip(kit::tip(tip))
            .on_click(cx.listener(move |p, _, _, cx| {
                if let Some(w) = &mut p.run.attempt_window {
                    w.choose(n);
                }
                p.open_item(at, &open, cx);
            }));
        cell = match item.kind {
            ItemKind::Picture => match self.run.grid.thumbs.get(&item.path) {
                Some(Image::Ready(image)) => {
                    let selector = format!("attempt-image-{n}");
                    cell.bg(t.surface).child(
                        img(image.clone())
                            .size_full()
                            .object_fit(ObjectFit::Cover)
                            .when(first_picture, |i| {
                                i.debug_selector(move || selector.clone())
                            }),
                    )
                }
                Some(Image::Failed(e)) => cell
                    .border_1()
                    .border_color(t.divider)
                    .p(px(size::POPUP_GAP))
                    .text_size(px(size::SMALL))
                    .text_color(t.dim)
                    .child(format!("{}: {e}", item.name)),
                _ => cell.bg(t.surface),
            },
            ItemKind::Text => {
                let text = if item.path.is_empty() {
                    item.text.clone()
                } else {
                    self.run
                        .grid
                        .texts
                        .get(&item.path)
                        .cloned()
                        .flatten()
                        .unwrap_or_default()
                };
                cell.bg(t.surface)
                    .border_1()
                    .border_color(t.divider)
                    .p(px(size::POPUP_GAP * 2.))
                    .font_family(t.ty.reading)
                    .text_size(px(size::SMALL))
                    .text_color(t.text2)
                    .child(text)
            }
            // A clip as a clip: a screen with its play mark, its name and
            // size under it; it plays in Files beside.
            ItemKind::Clip => cell
                .bg(t.raised)
                .border_1()
                .border_color(t.divider)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(size::POPUP_GAP))
                .text_color(t.text2)
                .child(div().text_size(px(theme_ty::GLANCE)).child("▶"))
                .when(width > HEAD_NARROW, |d| {
                    d.child(div().text_size(px(size::SMALL)).child(item.name.clone()))
                })
                .when(item.bytes > 0, |d| {
                    d.child(
                        div()
                            .text_size(px(size::SMALL))
                            .text_color(t.dim)
                            .child(grid::bytes_words(item.bytes)),
                    )
                }),
            ItemKind::Other => cell
                .bg(t.surface)
                .border_1()
                .border_color(t.divider)
                .flex()
                .items_center()
                .justify_center()
                .gap(px(size::POPUP_GAP))
                .text_size(px(size::SMALL))
                .text_color(t.text2)
                .when(width > HEAD_NARROW, |d| d.child(item.name.clone()))
                .when(item.bytes > 0, |d| {
                    d.child(div().text_color(t.dim).child(grid::bytes_words(item.bytes)))
                }),
        };
        if !caption {
            return cell.into_any_element();
        }
        div()
            .flex()
            .flex_col()
            .gap(px(size::POPUP_GAP / 2.))
            .w(px(width))
            .child(cell)
            .child(
                div()
                    .text_size(px(size::TINY))
                    .text_color(t.dim)
                    .text_ellipsis()
                    .child(item.name.clone()),
            )
            .into_any_element()
    }

    /// Where an attempt made nothing of a row's name.
    fn absent(&self, lane: &Lane, width: f32, tall: f32, t: &Theme) -> AnyElement {
        let words = if lane.reading {
            "reading…"
        } else if lane.outcome == Outcome::Running {
            "not yet"
        } else {
            "not made"
        };
        div()
            .w(px(width))
            .h(px(tall))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(size::RADIUS))
            .border_1()
            .border_dashed()
            .border_color(t.divider)
            .text_size(px(size::SMALL))
            .text_color(t.dim)
            .child(words)
            .into_any_element()
    }

    /// An attempt's things laid out `per` across, each named under it.
    fn sheet(
        &self,
        at: usize,
        lane: &Lane,
        width: f32,
        per: usize,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut items = lane.items.clone();
        items.sort_by(|a, b| {
            a.kind
                .cmp(&b.kind)
                .then_with(|| grid::natural(&a.name, &b.name))
        });
        let tile = ((width - SHEET_GAP * (per as f32 - 1.)) / per as f32).max(grid::NARROWEST);
        let mut sheet = div()
            .w(px(width))
            .flex_none()
            .flex()
            .flex_wrap()
            .gap(px(SHEET_GAP));
        let first = items
            .iter()
            .find(|i| i.kind == ItemKind::Picture)
            .map(|i| i.name.clone());
        for item in &items {
            let tall = match item.kind {
                ItemKind::Picture | ItemKind::Text | ItemKind::Clip | ItemKind::Other => {
                    tile / ASPECT
                }
            };
            let is_first = first.as_ref() == Some(&item.name);
            sheet = sheet.child(self.cell(at, lane, item, tile, tall, is_first, true, t, cx));
        }
        if items.is_empty() {
            sheet = sheet.child(self.nothing(std::slice::from_ref(lane), t));
        }
        sheet.into_any_element()
    }

    fn nothing(&self, lanes: &[Lane], t: &Theme) -> AnyElement {
        let words = if lanes.iter().any(|l| l.reading) {
            "Reading what the attempts made…"
        } else if lanes.iter().any(|l| l.attempt.status == "running") {
            "No output yet."
        } else if lanes.iter().all(|l| l.attempt.status == "stopped") {
            "Stopped before its output."
        } else {
            "No output recorded."
        };
        pane::empty(t, words, None).into_any_element()
    }

    fn large_view(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = &theme(cx).clone();
        let lanes = self.lanes();
        let Some((at, item)) = self.large_item(&lanes) else {
            return div().into_any_element();
        };
        let lane = &lanes[at];
        let n = lane.attempt.attempt;
        let waiting = self.waiting();
        let image = match self.run.grid.full.get(&item.path) {
            Some(Image::Ready(i)) => Some(i.clone()),
            _ => match self.run.grid.thumbs.get(&item.path) {
                Some(Image::Ready(i)) => Some(i.clone()),
                _ => None,
            },
        };
        let (pw, ph) = image
            .as_ref()
            .map(|i| {
                let s = i.size(0);
                (s.width.0, s.height.0)
            })
            .unwrap_or_default();
        let magnify = self.run.grid.magnify.max(1.);
        let node = self
            .run
            .attempt_window
            .as_ref()
            .map(|w| w.node.clone())
            .unwrap_or_default();
        let path = item.path.clone();
        let head = div()
            .flex()
            .items_center()
            .gap(px(size::HEAD_GAP))
            .h(px(size::TAB_BAR))
            .pl(px(size::PAD))
            .pr(px(size::PAD + size::CLOSE + size::HEAD_GAP))
            .border_b_1()
            .border_color(t.divider)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(theme_ty::TITLE))
                    .child(item.name.clone()),
            )
            .child(div().text_color(t.dim).child("in"))
            .child(
                div()
                    .debug_selector(move || format!("attempt-picture-of-{n}"))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("Attempt {n}")),
            )
            .child(glyph(lane.outcome, t))
            .child(
                div()
                    .text_size(px(size::SMALL))
                    .text_color(tone(lane.outcome, t))
                    .child(word(lane.outcome)),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id("attempt-picture-size")
                    .text_size(px(size::SMALL))
                    .text_color(t.dim)
                    .tooltip(kit::tip(
                        "Ctrl+wheel magnifies; ← → another attempt, ↑ ↓ another picture",
                    ))
                    .child(if pw > 0 {
                        format!("{}% · {pw}×{ph}", (magnify * 100.).round())
                    } else {
                        String::new()
                    }),
            )
            .child(
                div()
                    .id("attempt-picture-files")
                    .text_size(px(size::SMALL))
                    .text_color(t.accent)
                    .cursor_pointer()
                    .child("Open in Files")
                    .on_click(cx.listener(move |p, _, _, cx| p.open_beside(&node, &path, cx))),
            );
        let picture: AnyElement = match image {
            Some(image) if magnify > 1. => {
                let room = self
                    .run
                    .grid
                    .room
                    .get()
                    .map(|b| b.size.width)
                    .unwrap_or(px(1200.));
                pane::scroll_both("attempt-picture-scroll")
                    .size_full()
                    .child(
                        img(image)
                            .w(room * magnify)
                            .h(room * magnify * (ph as f32 / pw.max(1) as f32))
                            .object_fit(ObjectFit::Contain),
                    )
                    .into_any_element()
            }
            Some(image) => img(image)
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => pane::empty(t, "Reading the picture…", None).into_any_element(),
        };
        let page = cx.entity().downgrade();
        let stage = div()
            .flex_1()
            .min_w_0()
            .relative()
            .bg(t.bg)
            .child(picture)
            .child(zoom::catch(
                self.run.grid.large_wheel.clone(),
                move |s, _, cx| {
                    let _ = page.update(cx, |p, cx| {
                        let z = if s > 0 { Zoom::In } else { Zoom::Out };
                        p.magnify(z, s.abs(), cx);
                    });
                },
            ));
        // What the gate said of this attempt, and of this picture.
        let mut said = div()
            .w(px(size::SIDE))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(size::HEAD_GAP))
            .p(px(size::PAD))
            .border_l_1()
            .border_color(t.divider)
            .bg(t.surface);
        let stem = item
            .name
            .rsplit_once('.')
            .map(|(s, _)| s)
            .unwrap_or(&item.name);
        let number = stem.rsplit(['-', '_', ' ']).next().unwrap_or("");
        for v in &lane.attempt.verdicts {
            said = said
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(size::POPUP_GAP))
                        .child(glyph(lane.outcome, t))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(words::verdict_headline(v, &waiting)),
                        ),
                )
                .child(
                    div()
                        .font_family(t.ty.reading)
                        .text_size(px(size::NOTE))
                        .child(v.reason.text.clone()),
                );
            let about: Vec<&str> = v
                .evidence
                .iter()
                .map(|e| e.text.text.as_str())
                .filter(|e| {
                    e.contains(&item.name)
                        || !number.is_empty()
                            && number.chars().all(|c| c.is_ascii_digit())
                            && mentions_number(e, number)
                })
                .collect();
            if !about.is_empty() {
                said = said.child(
                    div()
                        .mt(px(size::HEAD_GAP))
                        .text_size(px(size::SMALL))
                        .text_color(t.dim)
                        .child(format!("On {}", item.name)),
                );
                for e in about {
                    said = said.child(
                        div()
                            .font_family(t.ty.reading)
                            .text_size(px(size::NOTE))
                            .text_color(t.text2)
                            .child(e.to_owned()),
                    );
                }
            }
        }
        let attempt = lane.attempt.clone();
        said = said.child(
            div()
                .id("attempt-picture-verdict")
                .text_size(px(size::SMALL))
                .text_color(t.accent)
                .cursor_pointer()
                .child("Full verdict")
                .on_click(cx.listener(move |p, _, _, cx| p.open_verdict(&attempt, cx))),
        );
        // The same picture in every attempt that made it.
        let mut film = div()
            .h(px(STRIP_H + size::ROW))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(size::HEAD_GAP))
            .px(px(size::PAD))
            .border_t_1()
            .border_color(t.divider);
        for (i, l) in lanes.iter().enumerate() {
            let Some(same) = l.items.iter().find(|x| x.name == item.name) else {
                continue;
            };
            let on = i == at;
            let name = item.name.clone();
            let mut frame = div()
                .id(SharedString::from(format!(
                    "attempt-film-{}",
                    l.attempt.attempt
                )))
                .h(px(STRIP_H))
                .w(px(STRIP_H * ASPECT))
                .rounded(px(size::RADIUS_SMALL))
                .overflow_hidden()
                .border_2()
                .border_color(if on {
                    t.accent
                } else {
                    gpui::transparent_black()
                })
                .cursor_pointer()
                .on_click(cx.listener(move |p, _, _, cx| {
                    p.run.grid.large = Some((i, name.clone()));
                    p.run.grid.magnify = 1.;
                    p.read_large(cx);
                    cx.notify();
                }));
            if let Some(Image::Ready(img_)) = self.run.grid.thumbs.get(&same.path) {
                frame = frame.child(img(img_.clone()).size_full().object_fit(ObjectFit::Cover));
            }
            film = film.child(
                div().flex().flex_col().items_center().child(frame).child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(size::POPUP_GAP))
                        .text_size(px(size::SMALL))
                        .text_color(if on { t.text } else { t.dim })
                        .child(l.attempt.attempt.to_string())
                        .child(glyph(l.outcome, t)),
                ),
            );
        }
        div()
            .id("attempt-picture")
            .debug_selector(|| "attempt-picture".into())
            .track_focus(&self.run.large_focus)
            .on_key_down(cx.listener(Self::large_key))
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .text_color(t.text)
            .child(head)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(stage)
                    .child(pane::scroll("attempt-picture-said").child(said)),
            )
            .child(film)
            .into_any_element()
    }

    fn reader_view(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = &theme(cx).clone();
        let Some((title, text, _)) = self.run.grid.reader.clone() else {
            return div().into_any_element();
        };
        div()
            .debug_selector(|| "attempt-reader".into())
            .w(px(size::READING))
            .max_w_full()
            .flex()
            .flex_col()
            .gap(px(size::HEAD_GAP))
            .p(px(size::PAD))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(theme_ty::TITLE))
                    .child(title),
            )
            .child(
                pane::scroll("attempt-reader-text")
                    .max_h(px(size::NOTICE * 1.5))
                    .child(
                        div()
                            .font_family(t.ty.reading)
                            .text_size(px(size::NOTE))
                            .line_height(gpui::relative(theme_ty::READ_LEADING))
                            .child(text),
                    ),
            )
            .into_any_element()
    }
}

use ahjo_app_kit::theme::ty as theme_ty;
use gpui::App;

/// A file name's last part has an extension of letters and digits.
fn has_extension(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.rsplit_once('.')
        .is_some_and(|(stem, ext)| !stem.is_empty() && (1..=5).contains(&ext.len()))
}

/// The words name the number as a picture's: "pose 3", "poses 3 and 5",
/// "3-4" (a range).
fn mentions_number(text: &str, number: &str) -> bool {
    let n: u32 = match number.parse() {
        Ok(n) => n,
        Err(_) => return false,
    };
    let lower = text.to_lowercase();
    let Some(from) = lower.find("pose") else {
        return false;
    };
    let tail = &lower[from..];
    let tail = tail.split(')').next().unwrap_or(tail);
    let mut nums = Vec::new();
    let mut cur = String::new();
    let mut range = false;
    for c in tail.chars().chain(std::iter::once(' ')) {
        if c.is_ascii_digit() {
            cur.push(c);
            continue;
        }
        if !cur.is_empty() {
            let v: u32 = cur.parse().unwrap_or(0);
            if range && let Some(&last) = nums.last() {
                nums.extend(last + 1..=v);
            } else {
                nums.push(v);
            }
            cur.clear();
        }
        range = matches!(c, '-' | '–');
        if c == ',' && nums.len() > 6 {
            break;
        }
    }
    nums.contains(&n)
}

#[cfg(test)]
mod tests {
    #[test]
    fn evidence_names_a_picture_by_its_pose_number() {
        assert!(super::mentions_number("canopy (poses 3–4, 40–46 s)", "4"));
        assert!(super::mentions_number("Poses 3 and 5 show prongs", "5"));
        assert!(!super::mentions_number("Poses 3 and 5 show prongs", "4"));
        assert!(!super::mentions_number("No picture named here", "3"));
        assert!(super::has_extension("/w/pose-1.png"));
        assert!(!super::has_extension("/w/media/round-4"));
    }
}
