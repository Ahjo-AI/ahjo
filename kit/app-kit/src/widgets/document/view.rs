//! The document on the page: its blocks laid out as they come into view,
//! what is chosen in it, and what the pointer does.
//!
//! A long page costs what shows of it. Only the blocks in view are built;
//! the others keep the height they had, or a guess until they are measured
//! a few each frame, and the words in view stay where they are as the ones
//! above them turn out higher or lower. Every place is a byte of the text,
//! never a place in what was drawn; and what was drawn is asked only while
//! it shows the text as it is.

use super::copy::copied;
use super::draw::{Set, Stand, guess, stand};
use super::look::Look;
use super::map::{self, Block, Kind, Piece, Reading, Style};
use super::type_in::Turn;
use crate::menu::MenuRow;
use crate::popup;
use crate::text::find_all;
use crate::text::text_select::word_at;
use crate::widgets::select;
use crate::widgets::typing::Typing;
use crate::widgets::undo::same_ends;
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Context, Element, ElementId, Entity, EventEmitter,
    FocusHandle, Focusable, GlobalElementId, Hsla, InspectorElementId, IntoElement, KeyDownEvent,
    LayoutId, MouseButton, MouseDownEvent, Pixels, Point, Render, ScrollHandle,
    Style as LayoutStyle, TextLayout, Window, div, point, prelude::*, px, relative, size,
};
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How long a frame spends on measuring blocks out of view.
const MEASURING: Duration = Duration::from_millis(3);

type Hides = dyn Fn(&str) -> Vec<Range<usize>>;
type Named = dyn Fn(&str) -> Option<String>;
type LaidLinks = dyn Fn(&str) -> Vec<(Range<usize>, String)>;
type Ink = dyn Fn(&str, &App) -> Hsla;
type Under = dyn Fn(&mut Window, &mut App) -> AnyElement;

/// What a page gives its document: how the text is read, where its links
/// lead, and what stands between its blocks.
#[derive(Clone, Default)]
pub struct Page {
    /// The bytes of a text that are not shown, such as its front matter.
    pub hides: Option<Rc<Hides>>,
    /// Lines broken in the text stay broken.
    pub keeps_breaks: bool,
    /// `#123` is a link.
    pub refs: bool,
    /// The name of the page `[[target]]` leads to, if it has one. Without
    /// this the brackets are words.
    pub names: Option<Rc<Named>>,
    /// The links the page lays over a piece's words.
    pub lays: Option<Rc<LaidLinks>>,
    /// A link's colour, by what it leads to.
    pub link: Option<Rc<Ink>>,
    /// What the page sets under the title a text begins with. It brings its
    /// own space above and below.
    pub under_title: Option<Rc<Under>>,
    /// The text is typed in, and not only read.
    pub may_type: bool,
}

impl Page {
    /// The text's blocks, with the caret at a byte of it where it is typed
    /// in.
    pub(super) fn read(&self, text: &str, caret: usize) -> Vec<Block> {
        let how = Reading {
            hidden: (self.hides.as_ref()).map_or(vec![], |hides| hides(text)),
            keeps_breaks: self.keeps_breaks,
            refs: self.refs,
            names: self.names.as_deref(),
            lays: self.lays.as_deref(),
            caret: self.may_type.then_some(caret),
        };
        map::read(text, &how)
    }
}

/// What a document tells its page.
#[derive(Clone, Debug, PartialEq)]
pub enum DocumentEvent {
    /// Words were chosen, and the button let go.
    Chosen,
    /// The pointer came onto a link, by what it leads to, or left it.
    PointsAt(Option<String>),
    OpenLink(String),
    /// The text was typed in. What an input method still composes is told
    /// of once it is done.
    Changed,
    /// Tab outside lists, code and tables, or Shift+Tab, `back`: the page
    /// moves the focus on.
    Leaves {
        back: bool,
    },
}

/// A block's height, and whether it was laid out or guessed.
#[derive(Clone, Copy)]
struct Height {
    px: f32,
    known: bool,
}

/// A piece in view: which it is, and its text as laid out.
pub(super) struct Laid {
    pub block: usize,
    pub piece: usize,
    pub layout: TextLayout,
}

/// Where a place of the text `was` is in the text it became.
pub(super) fn moved(was: &str, now: &str) -> impl Fn(usize) -> usize + use<> {
    let (head, tail) = same_ends(was, now);
    let (was, now) = (was.len(), now.len());
    move |at| match at {
        at if at <= head => at,
        at if at + tail >= was => at + now - was,
        _ => head,
    }
}

/// A press whose button is still down.
pub(super) struct Press {
    at: Point<Pixels>,
    /// The pointer left the press, so its release follows no link.
    moved: bool,
    link: Option<(usize, usize, usize)>,
}

pub struct Document {
    /// The text, and what is chosen in it.
    pub(super) typing: Typing,
    /// The styles of what is typed next, where the letter before the caret
    /// does not say.
    pub(super) next: Option<Vec<Style>>,
    /// The caret's place as the blocks were read.
    pub(super) read_at: usize,
    /// How many frames may still move the page to show the caret.
    pub(super) reveal: u8,
    /// A move of the caret by lines, made once the next frame lays them
    /// out, and where across the page the last ones aim.
    pub(super) turn: Option<Turn>,
    pub(super) goal: Option<Pixels>,
    pub(super) page: Page,
    pub(super) look: Look,
    pub(super) blocks: Vec<Block>,
    /// How each block stands to the one before, and its height.
    stands: Vec<Stand>,
    heights: Vec<Height>,
    width: f32,
    /// What the last frame drew.
    pub(super) laid: Vec<Laid>,
    seen: Range<usize>,
    /// The block at the top of the view and how far down it the view
    /// began, while the page is scrolled into the document.
    top: Option<(usize, f32)>,
    /// The block to put back there.
    hold: Option<(usize, f32)>,
    scroll: Option<ScrollHandle>,
    pub(super) press: Option<Press>,
    /// The places a find found, washed.
    found: Vec<Range<usize>>,
    /// The link under the pointer: block, piece and span.
    over: Option<(usize, usize, usize)>,
    pub(super) focus: FocusHandle,
}

impl EventEmitter<DocumentEvent> for Document {}

impl Focusable for Document {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Document {
    pub fn new(cx: &mut Context<Self>) -> Document {
        Document {
            typing: Typing::default(),
            next: None,
            read_at: 0,
            reveal: 0,
            turn: None,
            goal: None,
            page: Page::default(),
            look: Look::default(),
            blocks: vec![],
            stands: vec![],
            heights: vec![],
            width: 0.,
            laid: vec![],
            seen: 0..0,
            top: None,
            hold: None,
            scroll: None,
            press: None,
            found: vec![],
            over: None,
            focus: cx.focus_handle(),
        }
    }

    /// The scroll area the document stands in: words in view keep their
    /// place in it.
    pub fn in_scroll(mut self, scroll: &ScrollHandle) -> Self {
        self.scroll = Some(scroll.clone());
        self
    }

    pub fn text(&self) -> &str {
        &self.typing.text
    }

    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    /// Whether the text begins with its title: a first-level heading, set
    /// as the page's.
    pub fn has_title(&self) -> bool {
        self.stands.first().is_some_and(|s| s.title)
    }

    /// Shows another text, from its top.
    pub fn open(&mut self, text: String, page: Page, cx: &mut Context<Self>) {
        self.turn_to(page);
        self.typing.set(&text, false);
        self.next = None;
        let blocks = self.page.read(&text, text.len());
        self.blocks = blocks;
        self.typing.move_to(self.edge(true, true).unwrap_or(0));
        self.heights.clear();
        self.top = None;
        self.hold = None;
        self.seen = 0..0;
        self.read(cx);
        self.guess(0..self.blocks.len());
        cx.notify();
    }

    fn turn_to(&mut self, page: Page) {
        self.focus = self.focus.clone().tab_stop(page.may_type);
        self.page = page;
    }

    /// Shows the same text as it is now: what is chosen, and the words in
    /// view, stay. The steps to undo are of the text before it, and go.
    pub fn set(&mut self, text: String, cx: &mut Context<Self>) {
        let was = std::mem::take(&mut self.typing.text);
        // What was chosen goes on being chosen while its words stay.
        let moved = moved(&was, &text);
        let (chosen, caret) = (self.typing.selected.clone(), self.typing.cursor());
        let to = moved(chosen.start)..moved(chosen.end);
        let stays = was.as_bytes()[chosen.clone()] == text.as_bytes()[to.clone()];
        let reversed = self.typing.reversed && stays;
        self.typing.set(&text, false);
        self.typing.selected = match stays {
            true => to,
            false => moved(caret)..moved(caret),
        };
        self.typing.reversed = reversed;
        self.next = None;
        let blocks = self.page.read(&text, self.typing.cursor());
        self.show(&was, blocks, cx);
    }

    /// Shows the blocks of the text as it now is, which was `was`: those
    /// the change did not touch keep their heights, and the view its place.
    pub(super) fn show(&mut self, was: &str, new: Vec<Block>, cx: &mut Context<Self>) {
        let (head, tail) = match was == self.typing.text {
            // Every block, the last too, is before the change and after it.
            true => (was.len() + 1, was.len() + 1),
            false => same_ends(was, &self.typing.text),
        };
        let (was, now) = (was.len(), self.typing.text.len());
        let blocks = std::mem::take(&mut self.blocks);
        let heights = std::mem::take(&mut self.heights);
        let stands = self.stands.clone();
        self.take(new, cx);
        // Whether an old block is drawn as a new one, wherever they stand.
        let same = |a: usize, b: usize| {
            let (x, y) = (&blocks[a], &self.blocks[b]);
            // An item knows where its marker is, which moves with it.
            let kind = match (&x.kind, &y.kind) {
                (Kind::Item(x), Kind::Item(y)) => (&x.number, x.checked) == (&y.number, y.checked),
                (x, y) => x == y,
            };
            kind && (x.quotes, x.depth) == (y.quotes, y.depth)
                && x.bytes.len() == y.bytes.len()
                && (x.pieces.iter().map(|p| &p.text)).eq(y.pieces.iter().map(|p| &p.text))
                && stands[a] == self.stands[b]
        };
        let (had, count) = (blocks.len(), self.blocks.len());
        let least = had.min(count);
        let first = (0..least)
            .take_while(|n| {
                same(*n, *n)
                    && blocks[*n].bytes.start == self.blocks[*n].bytes.start
                    && blocks[*n].bytes.end < head
            })
            .count();
        let last = (1..=least - first)
            .take_while(|n| {
                let (a, b) = (had - n, count - n);
                let (from, to) = (blocks[a].bytes.start, self.blocks[b].bytes.start);
                same(a, b) && from + tail > was && was - from == now - to
            })
            .count();
        self.guess(0..self.blocks.len());
        self.heights[..first].copy_from_slice(&heights[..first]);
        self.heights[count - last..].copy_from_slice(&heights[had - last..]);
        // A block is now where it was, as far on as those before it, or
        // among the changed ones; past those, if none came of the change.
        let now = |n: usize| match n {
            n if n < first => n,
            n if n + last >= had => n + count - had,
            n => n.min((count - last).max(first + 1) - 1),
        };
        let there = |at: Option<(usize, f32)>| {
            at.map(|(n, share)| (now(n), share))
                .filter(|(n, _)| *n < count)
        };
        // The view stays with the block at its top, if what is above it
        // changed; and with the one a change before this frame held.
        let pushed = (self.top).is_some_and(|(n, _)| n >= first && n + last >= had);
        self.top = there(self.top);
        self.hold = if pushed { self.top } else { there(self.hold) };
        // What was in view is still, with all that came of the change.
        let changed = |n: usize| n >= first && n + last < had;
        let from = match self.seen.start {
            n if changed(n) => first,
            n => now(n),
        };
        let to = match self.seen.end {
            0 => 0,
            n if changed(n - 1) => count - last,
            n => now(n - 1) + 1,
        };
        self.seen = from.min(to)..to;
        cx.notify();
    }

    /// How far under the top of the view the caret's block begins, while the
    /// caret is on show. None inside: the view begins above the document.
    pub(super) fn caret_stands(&self) -> Option<Option<f32>> {
        let n = self.caret().and(self.caret_block())?;
        Some(self.top.filter(|(top, _)| *top <= n).map(|(top, share)| {
            let between: f32 = self.heights[top..n].iter().map(|h| h.px).sum();
            between - self.heights[top].px * share
        }))
    }

    /// Puts the caret's block back where it stood in the view.
    pub(super) fn hold_caret(&mut self, stood: Option<f32>) {
        match (stood, self.caret_block()) {
            (Some(under), Some(n)) if self.heights[n].px > 0. => {
                self.hold = Some((n, -under / self.heights[n].px));
            }
            _ => self.reveal = 3,
        }
    }

    /// Reads the text again by what the page now gives.
    pub fn set_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.turn_to(page);
        // The text is the same, so its blocks are where they were in it.
        let was: Vec<usize> = self.blocks.iter().map(|b| b.bytes.start).collect();
        self.read(cx);
        let blocks = &self.blocks;
        let now = |n: usize| {
            let byte = was.get(n)?;
            let n = blocks.partition_point(|b| b.bytes.end <= *byte);
            (n < blocks.len()).then_some(n)
        };
        let there = |at: Option<(usize, f32)>| at.and_then(|(n, share)| Some((now(n)?, share)));
        (self.top, self.hold) = (there(self.top), there(self.hold));
        let last = self.seen.end.checked_sub(1).and_then(now);
        self.seen = match (now(self.seen.start), last) {
            (Some(first), Some(last)) => first..last + 1,
            _ => 0..0,
        };
        self.look_again(cx);
    }

    pub fn set_look(&mut self, look: Look, cx: &mut Context<Self>) {
        if self.look != look {
            self.look = look;
            self.stand();
            self.look_again(cx);
        }
    }

    /// Every height is a guess again; the words in view stay.
    fn look_again(&mut self, cx: &mut Context<Self>) {
        self.hold = self.hold.or(self.top);
        self.guess(0..self.blocks.len());
        cx.notify();
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let blocks = self.page.read(&self.typing.text, self.typing.cursor());
        self.take(blocks, cx);
    }

    fn take(&mut self, blocks: Vec<Block>, cx: &mut Context<Self>) {
        self.blocks = blocks;
        // With nothing else shown, the caret is on the line there is to
        // type on.
        if self.page.may_type
            && let [only] = &self.blocks[..]
            && only.bytes.is_empty()
        {
            self.typing.move_to(only.bytes.start);
        }
        self.read_at = self.typing.cursor();
        self.laid.clear();
        // A link pointed at is another now, or none.
        self.points_at(None, cx);
        self.stand();
    }

    fn stand(&mut self) {
        self.stands.clear();
        for (n, b) in self.blocks.iter().enumerate() {
            let above = &self.blocks[..n];
            let parted = above.last().is_some_and(|before| {
                // The whole lines between the two.
                let between = &self.typing.text[before.bytes.end..b.bytes.start];
                let lines = between.rsplit_once('\n').map_or("", |(lines, _)| lines);
                lines.split('\n').skip(1).any(|l| l.trim().is_empty())
            });
            let mut stand = stand(above, b, parted, &self.look);
            let titled = self.stands.last().is_some_and(|s| s.title);
            if titled && self.page.under_title.is_some() {
                stand.gap = 0.;
            }
            self.stands.push(stand);
        }
    }

    // ---- Heights ----

    fn guess(&mut self, blocks: Range<usize>) {
        self.heights.resize(
            self.blocks.len(),
            Height {
                px: 0.,
                known: false,
            },
        );
        for n in blocks {
            self.heights[n] = Height {
                px: guess(&self.blocks[n], self.stands[n], &self.look, self.width),
                known: false,
            };
        }
    }

    /// How high the document is at `width`.
    fn high(&self, width: f32) -> f32 {
        if width == self.width {
            return self.heights.iter().map(|h| h.px).sum();
        }
        (self.blocks.iter().zip(&self.stands))
            .map(|(b, s)| guess(b, *s, &self.look, width))
            .sum()
    }

    /// Block `n` built and measured, with its texts.
    pub(super) fn build(
        &mut self,
        n: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> (AnyElement, Vec<TextLayout>) {
        let title = self.stands[n].title;
        let under = (self.page.under_title.clone())
            .filter(|_| title)
            .map(|under| under(window, cx));
        let link = |to: &str| match &self.page.link {
            Some(link) => link(to, cx),
            None => self.look.soft,
        };
        let set = Set {
            look: &self.look,
            link: &link,
            chosen: self.selection(),
            found: &self.found,
            composed: self.typing.marked.clone(),
            width: px(self.width),
        };
        let (block, layouts) = set.block(&self.blocks[n], self.stands[n]);
        let mut el = div().child(block).children(under).into_any_element();
        let room = size(
            AvailableSpace::Definite(px(self.width)),
            AvailableSpace::MinContent,
        );
        let high = el.layout_as_root(room, window, cx).height;
        self.heights[n] = Height {
            px: high.into(),
            known: true,
        };
        (el, layouts)
    }

    /// Moves the page under the view by `by`, from the next frame on;
    /// whether there is a scroll area to move it in.
    fn shift(&self, by: f32, window: &Window) -> bool {
        let Some(scroll) = &self.scroll else {
            return false;
        };
        let at = scroll.offset();
        scroll.set_offset(point(at.x, at.y + px(by)));
        window.request_animation_frame();
        true
    }

    /// Moves the page as little as shows the caret, when it was moved or
    /// typed at, in the document drawn from `at`; by how much.
    fn show_caret(
        &mut self,
        at: Point<Pixels>,
        view: Range<f32>,
        window: &mut Window,
        cx: &mut App,
    ) -> f32 {
        if self.reveal == 0 {
            return 0.;
        }
        self.reveal -= 1;
        let Some((n, caret)) = self.caret_built(window, cx) else {
            return 0.;
        };
        let above: f32 = self.heights[..n].iter().map(|h| h.px).sum();
        let top = f32::from(at.y + caret.top()) + above;
        let foot = top + f32::from(caret.size.height);
        // Half a line more, so what is next to it shows too.
        let room = self.look.line / 2.;
        let by = if top - room < view.start {
            view.start - top + room
        } else if foot + room > view.end {
            view.end - foot - room
        } else {
            0.
        };
        if by == 0. {
            self.reveal = 0;
            return 0.;
        }
        // The page may not be as high yet as it is to be.
        match self.shift(by, window) {
            true => by,
            false => 0.,
        }
    }

    /// Lays out what is in view of the document drawn at `bounds`.
    fn place(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        let width = f32::from(bounds.size.width);
        if width != self.width {
            let at_end = self.scroll.as_ref().is_some_and(|s| {
                s.max_offset().y > px(0.) && s.offset().y <= px(0.5) - s.max_offset().y
            });
            self.hold = self.hold.or(self.top.filter(|_| !at_end));
            self.width = width;
            self.guess(0..self.blocks.len());
        }
        let clip = window.content_mask().bounds;
        let (view, foot) = (f32::from(clip.top()), f32::from(clip.bottom()));
        let mut y = f32::from(bounds.top());
        let hold = self.hold.take();
        if let Some((n, share)) = hold.filter(|(n, _)| *n < self.blocks.len()) {
            self.build(n, window, cx);
            let above: f32 = self.heights[..n].iter().map(|h| h.px).sum();
            let by = view - self.heights[n].px * share - above - y;
            if by.abs() > 0.5 && self.shift(by, window) {
                y += by;
            }
        }
        y += self.show_caret(point(bounds.left(), px(y)), view..foot, window, cx);
        let mut built = vec![];
        self.laid.clear();
        self.top = None;
        let mut first = None;
        let mut end = 0;
        for n in 0..self.blocks.len() {
            let was = self.heights[n];
            if y >= foot {
                break;
            }
            if y + was.px <= view {
                y += was.px;
                continue;
            }
            let (mut el, layouts) = self.build(n, window, cx);
            let high = self.heights[n].px;
            // A block first met from below keeps its foot where it was.
            if !was.known && y < view && first.is_none() && self.shift(was.px - high, window) {
                y += was.px - high;
            }
            if y <= view && y + high > view {
                self.top = Some((n, (view - y) / high));
            }
            el.prepaint_at(point(bounds.left(), px(y)), window, cx);
            built.push(el);
            let pieces = layouts.into_iter().enumerate();
            self.laid.extend(pieces.map(|(piece, layout)| Laid {
                block: n,
                piece,
                layout,
            }));
            first.get_or_insert(n);
            end = n + 1;
            y += high;
        }
        self.seen = first.unwrap_or(0)..end;
        self.measure_some(window, cx);
        // A height that came out otherwise is the page's from the next
        // frame.
        if (self.high(width) - f32::from(bounds.size.height)).abs() > 0.5 {
            window.request_animation_frame();
        }
        built
    }

    /// Measures blocks out of view for a little while, and goes on in the
    /// next frame.
    fn measure_some(&mut self, window: &mut Window, cx: &mut App) {
        let from = Instant::now();
        let mut above = 0.;
        for n in 0..self.blocks.len() {
            let was = self.heights[n];
            if was.known {
                continue;
            }
            if from.elapsed() > MEASURING {
                window.request_animation_frame();
                break;
            }
            self.build(n, window, cx);
            if n < self.seen.start {
                above += self.heights[n].px - was.px;
            }
        }
        if above != 0. {
            self.shift(-above, window);
        }
    }

    // ---- Choosing ----

    /// The bytes chosen, if any.
    pub fn selection(&self) -> Option<Range<usize>> {
        Some(self.typing.selected.clone()).filter(|r| !r.is_empty())
    }

    /// The bytes chosen, or the caret's place.
    pub fn chosen(&self) -> Range<usize> {
        self.typing.selected.clone()
    }

    /// Chooses the text's `bytes`.
    pub fn select(&mut self, bytes: Range<usize>, cx: &mut Context<Self>) {
        select::take(select::Holder::Document(cx.weak_entity()), cx);
        self.choose(bytes.start, bytes.end);
        self.caret_moved(cx);
    }

    /// Chooses from where a press was to where the pointer went.
    fn choose(&mut self, from: usize, to: usize) {
        self.typing.move_to(from);
        self.typing.select_to(to);
        self.next = None;
    }

    /// Chooses the text's `bytes` and brings them into view.
    pub fn go_to(&mut self, bytes: Range<usize>, cx: &mut Context<Self>) {
        self.select(bytes, cx);
        self.reveal = 3;
    }

    /// Washes the places where the drawn words hold `words`, the case of
    /// Latin letters aside, and answers them; none for no words.
    pub fn find(&mut self, words: &str, cx: &mut Context<Self>) -> &[Range<usize>] {
        let pieces = self.blocks.iter().flat_map(|b| &b.pieces);
        let found = pieces.flat_map(|p| {
            find_all(&p.text, words).into_iter().filter_map(|r| {
                let last = p.text.floor_char_boundary(r.end - 1);
                Some(p.own(r.start)?.start..p.own(last)?.end)
            })
        });
        let mut found: Vec<Range<usize>> = found.collect();
        // A link's name that holds them twice is one place.
        found.dedup();
        if self.found != found {
            self.found = found;
            cx.notify();
        }
        &self.found
    }

    /// Nothing is chosen any more.
    pub fn let_go(&mut self, cx: &mut Context<Self>) {
        if self.selection().is_some() {
            self.typing.move_to(self.typing.cursor());
            cx.notify();
        }
    }

    /// The Markdown of what is chosen.
    pub fn copied(&self) -> Option<String> {
        copied(&self.typing.text, &self.blocks, &self.selection()?)
    }

    /// Where `words` stand in the first text in view that holds them: the
    /// middle of their line at their start and at their end, for a test to
    /// point at them.
    pub fn where_is(&self, words: &str) -> Option<(Point<Pixels>, Point<Pixels>)> {
        let laid = (self.laid.iter())
            .filter(|l| l.layout.placed_bounds().is_some())
            .find(|l| self.piece(l).text.contains(words))?;
        let start = self.piece(laid).text.find(words)?;
        let half = point(px(0.), laid.layout.line_height() / 2.);
        let at = |i: usize| laid.layout.position_for_index(i).map(|p| p + half);
        Some((at(start)?, at(start + words.len())?))
    }

    fn piece(&self, laid: &Laid) -> &Piece {
        &self.blocks[laid.block].pieces[laid.piece]
    }

    /// The piece under `p`, or the nearest to it, and the place in its
    /// words there.
    fn hit(&self, p: Point<Pixels>) -> Option<(&Piece, usize)> {
        let off = |from: Pixels, to: Pixels, at: Pixels| {
            f32::from(from - at).max(f32::from(at - to)).max(0.)
        };
        let far =
            |b: &Bounds<Pixels>| (off(b.top(), b.bottom(), p.y), off(b.left(), b.right(), p.x));
        let (laid, b) = (self.laid.iter())
            .filter_map(|l| Some((l, l.layout.placed_bounds()?)))
            .min_by(|(_, a), (_, b)| {
                let (a, b) = (far(a), far(b));
                a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
            })?;
        let piece = self.piece(laid);
        let at = if p.y >= b.bottom() {
            piece.text.len()
        } else if p.y < b.top() {
            0
        } else {
            let x = p.x.max(b.left()).min(b.right() - px(1.));
            select::index(&laid.layout, &piece.text, point(x, p.y))
        };
        Some((piece, at.min(piece.text.len())))
    }

    /// The text's byte for a caret put at `p`.
    pub(super) fn place_at(&self, p: Point<Pixels>) -> Option<usize> {
        let (piece, at) = self.hit(p)?;
        Some(piece.place(at))
    }

    /// The link under `p`: its block, its piece and its span.
    fn link_at(&self, p: Point<Pixels>) -> Option<(usize, usize, usize)> {
        let on = |l: &&Laid| (l.layout.placed_bounds()).is_some_and(|b| b.contains(&p));
        let laid = self.laid.iter().find(on)?;
        let at = laid.layout.index_for_position(p).ok()?;
        let span = self.piece(laid).spans.iter().position(|s| {
            matches!(s.style, Style::Link(_) | Style::Picture(_)) && s.drawn.contains(&at)
        })?;
        Some((laid.block, laid.piece, span))
    }

    /// What a link leads to.
    fn leads(&self, (block, piece, span): (usize, usize, usize)) -> Option<String> {
        match &self.blocks[block].pieces[piece].spans[span].style {
            Style::Link(to) | Style::Picture(to) => Some(to.clone()),
            _ => None,
        }
    }

    fn down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(n) = self.box_at(e.position) {
            self.tick(n, cx);
            window.focus(&self.focus, cx);
            return;
        }
        let link = self.link_at(e.position);
        let Some((piece, at)) = self.hit(e.position) else {
            return;
        };
        let place = piece.place(at);
        let drawn = match e.click_count {
            0 | 1 => at..at,
            2 => word_at(&piece.text, at),
            _ => 0..piece.text.len(),
        };
        let taken = (!drawn.is_empty()).then(|| {
            let last = piece.text.floor_char_boundary(drawn.end - 1);
            Some((piece.own(drawn.start)?.start, piece.own(last)?.end))
        });
        let from = match self.typing.reversed {
            true => self.typing.selected.end,
            false => self.typing.selected.start,
        };
        match taken.flatten() {
            Some((from, to)) => self.choose(from, to),
            None if e.modifiers.shift => self.choose(from, place),
            None => self.choose(place, place),
        }
        self.goal = None;
        self.press = Some(Press {
            at: e.position,
            moved: e.click_count > 1 || e.modifiers.shift,
            link,
        });
        select::take(select::Holder::Document(cx.weak_entity()), cx);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn moved(&mut self, p: Point<Pixels>, held: bool, cx: &mut Context<Self>) {
        if !held {
            self.press = None;
            return self.points_at(self.link_at(p), cx);
        }
        let Some(press) = &mut self.press else {
            return;
        };
        let slop = px(select::SLOP);
        let (dx, dy) = (p.x - press.at.x, p.y - press.at.y);
        if !press.moved && dx.abs() < slop && dy.abs() < slop {
            return;
        }
        press.moved = true;
        let to = self.hit(p).map(|(piece, at)| piece.place(at));
        if let Some(to) = to.filter(|to| *to != self.typing.cursor()) {
            self.typing.select_to(to);
            cx.notify();
        }
    }

    fn up(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(press) = self.press.take() else {
            return;
        };
        self.caret_moved(cx);
        if self.selection().is_some() {
            cx.emit(DocumentEvent::Chosen);
        } else if !press.moved
            && press.link.is_some()
            && press.link == self.link_at(p)
            && let Some(to) = press.link.and_then(|link| self.leads(link))
        {
            cx.emit(DocumentEvent::OpenLink(to));
        }
    }

    fn points_at(&mut self, link: Option<(usize, usize, usize)>, cx: &mut Context<Self>) {
        if self.over != link {
            self.over = link;
            let to = link.and_then(|link| self.leads(link));
            cx.emit(DocumentEvent::PointsAt(to));
            cx.notify();
        }
    }

    fn key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        let (k, m) = (&e.keystroke, e.keystroke.modifiers);
        if k.key == "c"
            && m.secondary(cx)
            && !m.shift
            && !m.alt
            && let Some(words) = self.copied()
        {
            select::copy(words, cx);
            cx.stop_propagation();
        }
    }

    /// The right-click menu of what is chosen.
    fn menu(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(frame) = crate::frame::of(window, cx) else {
            return;
        };
        let mut rows = vec![];
        if let Some(words) = self.copied() {
            let copy = move |_: &mut Window, cx: &mut App| select::copy(words.clone(), cx);
            rows.push(MenuRow::new("Copy", copy).chord("Ctrl C"));
        }
        if self.page.may_type {
            window.focus(&self.focus, cx);
            self.type_rows(&mut rows, cx);
        }
        if rows.is_empty() {
            return;
        }
        cx.stop_propagation();
        frame.update(cx, |f, cx| {
            f.menu_on("words", rows, popup::Spot::point(at), false, cx)
        });
    }
}

impl Render for Document {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("document")
            .debug_selector(|| "document".into())
            .w_full()
            .track_focus(&self.focus)
            .map(|d| match self.over {
                Some(_) => d.cursor_pointer(),
                None => d.cursor_text(),
            })
            .when(self.page.may_type, |d| Self::keys(d, cx))
            .on_key_down(cx.listener(|d, e, _, cx| d.key(e, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::down))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|d, e: &MouseDownEvent, window, cx| d.menu(e.position, window, cx)),
            )
            .on_mouse_move(cx.listener(|d, e: &gpui::MouseMoveEvent, _, cx| {
                d.moved(e.position, e.pressed_button == Some(MouseButton::Left), cx)
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|d, e: &gpui::MouseUpEvent, _, cx| d.up(e.position, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|d, e: &gpui::MouseUpEvent, _, cx| d.up(e.position, cx)),
            )
            .on_hover(cx.listener(|d, on: &bool, _, cx| {
                if !on {
                    d.points_at(None, cx)
                }
            }))
            .child(Column(cx.entity()))
    }
}

/// The document's blocks, one under another, as wide as its page lets
/// them be.
struct Column(Entity<Document>);

impl IntoElement for Column {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Column {
    type RequestLayoutState = ();
    type PrepaintState = Vec<AnyElement>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        // What changed in view is measured before the page is laid out, so
        // a new line moves what follows in the same frame.
        self.0.update(cx, |d, cx| {
            if d.width > 0. {
                d.make_turn(window, cx);
                // As much as the window can show, past the first, which may
                // begin far above it.
                let mut room = f32::from(window.viewport_size().height);
                for n in d.seen.clone() {
                    if room < 0. {
                        break;
                    }
                    if !d.heights[n].known {
                        d.build(n, window, cx);
                    }
                    if n > d.seen.start {
                        room -= d.heights[n].px;
                    }
                }
            }
        });
        let style = LayoutStyle {
            size: size(relative(1.).into(), gpui::Length::Auto),
            ..LayoutStyle::default()
        };
        let document = self.0.clone();
        let id = window.request_measured_layout(style, move |known, room, _, cx| {
            let d = document.read(cx);
            let width = known.width.unwrap_or(match room.width {
                AvailableSpace::Definite(width) => width,
                _ => px(d.width),
            });
            size(width, px(d.high(width.into())))
        });
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        self.0.update(cx, |d, cx| d.place(bounds, window, cx))
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        blocks: &mut Vec<AnyElement>,
        window: &mut Window,
        cx: &mut App,
    ) {
        for block in blocks {
            block.paint(window, cx);
        }
        Document::paint_caret(&self.0, bounds, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    /// A page that scrolls, with a document in it under a head of its own.
    struct Sheet {
        document: Entity<Document>,
        scroll: ScrollHandle,
        width: f32,
        told: Vec<DocumentEvent>,
    }

    impl Render for Sheet {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            crate::widgets::pane::scroll("sheet")
                .size_full()
                .track_scroll(&self.scroll)
                .child(div().flex_none().h(px(50.)))
                .child(
                    div()
                        .flex_none()
                        .w(px(self.width))
                        .child(self.document.clone()),
                )
        }
    }

    fn sheet<'a>(
        text: &str,
        cx: &'a mut TestAppContext,
    ) -> (Entity<Sheet>, Entity<Document>, &'a mut VisualTestContext) {
        cx.update(|cx| cx.set_global(crate::theme::Theme::default()));
        let (sheet, cx) = cx.add_window_view(|_, cx| {
            let scroll = ScrollHandle::new();
            let document = cx.new(|cx| Document::new(cx).in_scroll(&scroll));
            cx.subscribe(&document, |me: &mut Sheet, _, e: &DocumentEvent, _| {
                me.told.push(e.clone())
            })
            .detach();
            document.update(cx, |d, cx| d.open(text.into(), Page::default(), cx));
            Sheet {
                document,
                scroll,
                width: 500.,
                told: vec![],
            }
        });
        cx.simulate_resize(size(px(600.), px(400.)));
        cx.run_until_parked();
        let document = sheet.read_with(cx, |s, _| s.document.clone());
        (sheet, document, cx)
    }

    /// Frames until nothing asks for another. Each measures a block at the
    /// least, however slow the machine.
    fn settle(cx: &mut VisualTestContext) {
        for _ in 0..3000 {
            cx.run_until_parked();
            if cx.update(|window, cx| window.simulate_next_frame(cx)) == 0 {
                return;
            }
        }
        panic!("the document asks for frames without end");
    }

    fn spot(
        d: &Entity<Document>,
        words: &str,
        cx: &VisualTestContext,
    ) -> (Point<Pixels>, Point<Pixels>) {
        let at = d.read_with(cx, |d, _| d.where_is(words));
        at.unwrap_or_else(|| panic!("{words:?} is not in view"))
    }

    fn drag(from: Point<Pixels>, to: Point<Pixels>, cx: &mut VisualTestContext) {
        let none = Modifiers::none();
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_drag_across_blocks_copies_their_markdown(cx: &mut TestAppContext) {
        let text = "# Tides\n\nHigh **twice** a day.\n\n- [ ] look\n- go out\n";
        let (sheet, d, cx) = sheet(text, cx);
        let ((from, _), (_, to)) = (spot(&d, "twice", cx), spot(&d, "look", cx));
        drag(from, to, cx);
        let copied = d.read_with(cx, |d, _| d.copied());
        assert_eq!(copied.as_deref(), Some("**twice** a day.\n\n- [ ] look"));
        cx.simulate_keystrokes("ctrl-c");
        let kept = cx.update(|_, cx| cx.read_from_clipboard());
        assert_eq!(kept.and_then(|c| c.text()), copied);
        sheet.read_with(cx, |s, _| assert_eq!(s.told, [DocumentEvent::Chosen]));

        // Backwards takes the same, and a press alone lets it go.
        drag(to, from, cx);
        assert_eq!(d.read_with(cx, |d, _| d.copied()), copied);
        drag(from, from, cx);
        assert_eq!(d.read_with(cx, |d, _| d.selection()), None);
    }

    #[gpui::test]
    fn a_link_is_pointed_at_and_opened_but_not_by_a_drag(cx: &mut TestAppContext) {
        let (sheet, d, cx) = sheet("See [the map](a.md) and more.", cx);
        let (start, end) = spot(&d, "the map", cx);
        let on = point(start.x + px(4.), start.y);
        cx.simulate_mouse_move(on, None, Modifiers::none());
        drag(on, on, cx);
        cx.simulate_mouse_move(point(px(4.), px(4.)), None, Modifiers::none());
        drag(on, end, cx);
        cx.run_until_parked();
        let told = sheet.read_with(cx, |s, _| s.told.clone());
        let link = |to: &str| to.to_string();
        assert_eq!(told[0], DocumentEvent::PointsAt(Some(link("a.md"))));
        assert_eq!(told[1], DocumentEvent::OpenLink(link("a.md")));
        assert!(told.contains(&DocumentEvent::PointsAt(None)));
        assert_eq!(told.last(), Some(&DocumentEvent::Chosen));
    }

    fn long() -> String {
        let part = |n| {
            format!(
                "## Part {n}\n\nWords of part {n}, enough of them to run over a line or two of the page, and then some more.\n\n- one\n- two\n"
            )
        };
        (0..300).map(part).collect::<Vec<_>>().join("\n")
    }

    #[gpui::test]
    fn a_long_page_builds_only_what_shows(cx: &mut TestAppContext) {
        let (sheet, d, cx) = sheet(&long(), cx);
        settle(cx);
        d.read_with(cx, |d, _| {
            assert_eq!(d.blocks.len(), 1200);
            assert!(d.laid.len() < 30, "{} texts drawn", d.laid.len());
            assert!(d.heights.iter().all(|h| h.known));
        });
        // Its end is reached, and is the end.
        let scroll = sheet.read_with(cx, |s, _| s.scroll.clone());
        scroll.set_offset(point(px(0.), -scroll.max_offset().y));
        d.update(cx, |_, cx| cx.notify());
        settle(cx);
        assert_eq!(d.read_with(cx, |d, _| d.seen.end), 1200);
    }

    /// The words at the top of the view stay there when the page gets
    /// narrower and when the text above them grows.
    #[gpui::test]
    fn the_words_in_view_keep_their_place(cx: &mut TestAppContext) {
        let (sheet, d, cx) = sheet(&long(), cx);
        settle(cx);
        let scroll = sheet.read_with(cx, |s, _| s.scroll.clone());
        scroll.set_offset(point(px(0.), -scroll.max_offset().y / 2.));
        d.update(cx, |_, cx| cx.notify());
        settle(cx);
        let top = |cx: &mut VisualTestContext| d.read_with(cx, |d, _| d.top.expect("scrolled"));
        let (block, share) = top(cx);

        sheet.update(cx, |s, cx| {
            s.width = 300.;
            cx.notify();
        });
        settle(cx);
        let (now, narrow) = top(cx);
        assert_eq!(now, block);
        assert!((narrow - share).abs() < 0.1, "{share} became {narrow}");

        let more = format!("A new beginning.\n\n{}", long());
        d.update(cx, |d, cx| d.set(more, cx));
        settle(cx);
        let (now, after) = top(cx);
        assert_eq!(now, block + 1);
        assert!((after - narrow).abs() < 0.1, "{narrow} became {after}");
    }

    /// A quote's blocks share its bar, another quote has its own, and a
    /// list of another kind stands off the one before it.
    #[gpui::test]
    fn blocks_stand_by_what_they_belong_to(cx: &mut TestAppContext) {
        let text = "> a\n>\n> - b\n\n> c\n\n- d\n  - e\n- f\n\n1. g\n2. h";
        let (_, d, cx) = sheet(text, cx);
        let (gap, close) = (Look::default().gap, Look::default().item_gap);
        let stands = d.read_with(cx, |d, _| d.stands.clone());
        let joined: Vec<bool> = stands.iter().map(|s| s.joined).collect();
        assert_eq!(joined[..4], [false, true, false, false]);
        let gaps: Vec<f32> = stands[3..].iter().map(|s| s.gap).collect();
        assert_eq!(gaps, [gap, close, close, gap, close]);
    }

    #[gpui::test]
    fn what_is_chosen_stays_with_its_words_as_the_text_changes(cx: &mut TestAppContext) {
        let (_, d, cx) = sheet("One two three", cx);
        d.update(cx, |d, cx| {
            d.select(4..7, cx);
            d.set("Zero. One two three".into(), cx);
            assert_eq!(d.copied().as_deref(), Some("two"));
            d.set("Zero. One two three four".into(), cx);
            assert_eq!(d.copied().as_deref(), Some("two"));
            d.set("Zero. One or three four".into(), cx);
            assert_eq!(d.copied(), None);
        });
    }

    /// Texts that come faster than frames: the place kept is of the text
    /// as it is now, and never past its end.
    #[gpui::test]
    fn a_text_set_again_before_a_frame_keeps_the_place(cx: &mut TestAppContext) {
        let (sheet, d, cx) = sheet(&long(), cx);
        settle(cx);
        let scroll = sheet.read_with(cx, |s, _| s.scroll.clone());
        let halfway = |cx: &mut VisualTestContext| {
            scroll.set_offset(point(px(0.), -scroll.max_offset().y / 2.));
            d.update(cx, |_, cx| cx.notify());
            settle(cx);
            d.read_with(cx, |d, _| d.top.expect("scrolled"))
        };
        let (block, share) = halfway(cx);
        let more = format!("Before.\n\n{}", long());
        d.update(cx, |d, cx| {
            d.set(more.clone(), cx);
            d.set(format!("Even {more}"), cx);
            d.set(format!("{more}\nAfter."), cx);
        });
        settle(cx);
        let (now, after) = d.read_with(cx, |d, _| d.top.expect("scrolled"));
        assert_eq!(now, block + 1);
        assert!((after - share).abs() < 0.1, "{share} became {after}");

        // Down to a block or none, and narrower in the same frame.
        for (first, then) in [
            ("One", "Two"),
            ("One", ""),
            ("", "One"),
            ("One", "One\n\nTwo"),
        ] {
            d.update(cx, |d, cx| d.set(long(), cx));
            settle(cx);
            halfway(cx);
            sheet.update(cx, |s, cx| {
                s.width -= 20.;
                cx.notify();
            });
            d.update(cx, |d, cx| {
                d.set(first.into(), cx);
                d.set(then.into(), cx);
            });
            settle(cx);
            d.update(cx, |d, cx| {
                d.set_page(Page::default(), cx);
                assert_eq!(d.text(), then);
            });
            settle(cx);
        }
    }

    #[gpui::test]
    fn a_link_that_is_read_again_is_no_longer_pointed_at(cx: &mut TestAppContext) {
        let (sheet, d, cx) = sheet("See [the map](a.md) now", cx);
        let (from, _) = spot(&d, "map", cx);
        let to = from + point(px(4.), px(0.));
        let left = [
            DocumentEvent::PointsAt(Some("a.md".into())),
            DocumentEvent::PointsAt(None),
        ];
        let changes: [fn(&mut Document, &mut Context<Document>); 3] = [
            |d, cx| d.set("See the map".into(), cx),
            |d, cx| d.set_page(Page::default(), cx),
            |d, cx| d.open("Another".into(), Page::default(), cx),
        ];
        for change in changes {
            d.update(cx, |d, cx| d.set("See [the map](a.md) now".into(), cx));
            cx.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::none());
            sheet.update(cx, |s, _| s.told.clear());
            cx.simulate_mouse_move(to, None, Modifiers::none());
            d.update(cx, change);
            cx.run_until_parked();
            sheet.read_with(cx, |s, _| assert_eq!(s.told, left));
        }
    }

    /// What grows in view takes its room in the frame that shows it, not
    /// in the one after.
    #[gpui::test]
    fn a_change_in_view_is_as_high_as_it_is_from_its_first_frame(cx: &mut TestAppContext) {
        let (sheet, d, cx) = sheet("# One\n\nTwo\n\nThree\n", cx);
        settle(cx);
        let scroll = sheet.read_with(cx, |s, _| s.scroll.clone());
        let words = "ill ill ill ill ".repeat(200);
        d.update(cx, |d, cx| {
            d.set(format!("# One\n\nTwo {words}\n\nThree\n"), cx)
        });
        cx.run_until_parked();
        let first = scroll.max_offset().y;
        settle(cx);
        assert!(first > px(0.));
        assert_eq!(first, scroll.max_offset().y);
    }
}
