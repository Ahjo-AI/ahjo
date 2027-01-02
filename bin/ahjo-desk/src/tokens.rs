//! The Desk's own measures. Colours come only from the kit's theme
//! (`ahjo_app_kit::theme`), with the meanings it fixes: `accent` for what
//! acts and has focus, `needs` for what waits on the user, `done`,
//! `error`. The one colour that is not the theme's is a mark's ink, which is
//! data: the store keeps it with the mark, and the web desk draws it too.
//! Sizes the kit has are used from it; those only this app needs are named
//! here, once.

use ahjo_app_kit::theme::{size, ty};

pub use ahjo_app_kit::theme::size::{DOT, PAD, RADIUS, TEXT};

/// The words around the ask (meta lines, the tools, hints, chips and
/// buttons). The Desk is used full screen from a sitting distance, so they
/// stand a step above the chrome's [`TEXT`], which is for a dense workspace:
/// at the theme's title size.
pub const META: f32 = ty::TITLE;
/// The least the Desk writes: a key on its cap, a mark's number, an
/// item's letter. The chrome's text size, never under it.
pub const CAP_TEXT: f32 = size::TEXT;

/// Type: the ask's title. Words to read are the theme's reading size
/// (`Theme::ty.read`).
pub const TITLE: f32 = 18.;
pub const BODY: f32 = 14.;

/// The row atop each column: the list's tabs, the ask's name, the
/// surface's tools. One height, so the three read as one line.
pub const TOOLS: f32 = 44.;
pub const GAP: f32 = 12.;
pub const GAP_SMALL: f32 = 6.;
/// An icon, and the square button around it.
pub const ICON: f32 = 18.;
pub const ICON_BUTTON: f32 = 32.;

/// The three columns: the list of asks, the answer, and the surface,
/// in that order. The list and the answer stand at these until he drags
/// their edges; then at what he dragged them to. At its narrowest the
/// list's head still reads whole: Waiting, Answered, the menu and Close.
pub const LIST: f32 = 340.;
pub const LIST_SHARE: f32 = 0.18;
pub const LIST_MIN: f32 = 296.;
pub const LIST_MAX: f32 = 560.;
pub const TALK: f32 = 680.;
pub const TALK_SHARE: f32 = 0.34;
pub const TALK_MIN: f32 = 400.;
pub const TALK_MAX: f32 = 1100.;
/// The least the surface keeps: the answer gives way first, then the list.
pub const STAGE_MIN: f32 = 360.;
/// A column's edge is caught this wide, either side of its line.
pub const GRIP_HIT: f32 = 10.;
pub const WINDOW_MIN: (f32, f32) = (880., 560.);
/// Under this width a list row drops its picture: its words need the room.
pub const LIST_THUMBS: f32 = 280.;
/// The room around the list's rows, which stand as cards (half of it
/// between them).
pub const LIST_PAD: f32 = 6.;
/// The most of the list's height the stored answers take before they scroll,
/// unless he dragged their top edge.
pub const STORED_SHARE: f32 = 0.45;
/// The least they are dragged to: their head, a row and their buttons.
pub const STORED_MIN: f32 = 200.;
/// What the asks over them keep, however they were dragged: a row.
pub const WAITING_MIN: f32 = 120.;
/// The room of a stored answer's tick, before its row.
pub const TICK_ROOM: f32 = 26.;
/// How a row shows while its answer is on its way.
pub const GOING: f32 = 0.6;
/// The popup that picks who hears the stored answers.
pub const DISCUSS_W: f32 = 380.;
/// The settings menu.
pub const MENU_W: f32 = 300.;
/// A mark's words, written in a card beside the mark.
pub const NOTE_CARD: f32 = 380.;
/// About how tall it stands with a line or two written: enough to tell
/// whether it fits under the mark.
pub const NOTE_CARD_H: f32 = 120.;
/// A press this near a mark (in pixels) is on it.
pub const MARK_REACH: f32 = 10.;
/// How wide words to read stand on the stage: a word about a page that
/// opens elsewhere stands at a share of it.
pub const READING: f32 = 820.;
/// His turn in the conversation stands in from the left by this much.
pub const REPLY_INDENT: f32 = 40.;
/// The most lines his words grow to before they scroll inside their box,
/// the caret always in sight.
pub const WORDS_LINES: usize = 12;
/// A pasted picture beside his words.
pub const PASTED_H: f32 = 56.;
/// Settings: the page's width, the space between its sections, the node
/// field, and a theme's card.
pub const SETTINGS_W: f32 = 860.;
pub const SECTION_GAP: f32 = 28.;
pub const SETTINGS_FIELD: f32 = 320.;
pub const THEME_CARD: f32 = 160.;
/// On a notice, the words before what Close work ends and what stays.
pub const ENDS_LABEL: f32 = 144.;
/// The list of his marks before it scrolls.
pub const MARKS_MAX_H: f32 = 220.;
/// A list row's picture.
pub const ROW_THUMB_W: f32 = 64.;
pub const ROW_THUMB_H: f32 = 42.;
/// The film strip's pictures under the surface.
pub const STRIP_H: f32 = 64.;
pub const STRIP_THUMB_W: f32 = 96.;
/// The video transport under the surface, and its track; a mark's tick
/// on the track.
pub const TRANSPORT: f32 = 40.;
pub const TRACK_H: f32 = 6.;
pub const TICK_W: f32 = 3.;
pub const TICK_RADIUS: f32 = 1.;
/// A key cap's height; a chip stands a little taller, so a pointer finds it.
pub const CAP: f32 = 22.;
/// The rail of desks beside the list (when there are several): a tile for
/// every desk and one for them all.
pub const RAIL: f32 = 56.;
/// How much darker the rail stands than the window's ground.
pub const RAIL_SHADE: f32 = 0.3;
pub const TILE: f32 = 40.;
/// How much of a desk's tile shows while the desk is not answering.
pub const AWAY: f32 = 0.45;
/// How much of a world's painting shows behind its asks' rows, and behind
/// the ask in front (art-spec); the world's ground over the words at the
/// row's near side: this much of it at the edge, falling to the second
/// share at the first point, and gone at the second.
pub const ROW_PAINTING: f32 = 0.6;
pub const ROW_PAINTING_ON: f32 = 0.85;
pub const ROW_VEIL: (f32, f32) = (0.92, 0.6);
pub const ROW_VEIL_AT: (f32, f32) = (0.42, 0.72);
/// A row stands at least this tall, its painting's slice reading as a
/// place; its title is the list's one face at this size.
pub const ROW_MIN: f32 = 74.;
pub const ROW_TITLE: f32 = 14.;
/// The band's veils: from its foot up, the world's ground over this much
/// of it (gone above the point), and from its left over the calm third
/// where the name stands.
pub const BAND_FOOT: (f32, f32) = (0.92, 0.3);
pub const BAND_LEFT: (f32, f32) = (0.55, 0.45);
/// The stage at rest: its painting under the answer's shadow at the left,
/// this much of the ground at the edge, the second share at the first
/// point, gone at the second.
pub const REST_VEIL: (f32, f32) = (1., 0.4);
pub const REST_VEIL_AT: (f32, f32) = (0.14, 0.4);
/// Under this width the stage at rest drops its painting first: a sliver
/// of a painting is not a place.
pub const REST_MIN: f32 = 480.;
/// Narrower than this share of its height, the stage at rest moves by the
/// clip made for a narrow room: midway between the two shapes they are made
/// at (`worlds/README.md`).
pub const REST_NARROW: f32 = 0.68;
/// How long the moving stage takes to come up over the still.
pub const REST_RISE_S: f64 = 2.;
/// How long the moving stage goes on unseen before it stops.
pub const REST_UNSEEN_S: f64 = 0.5;
/// How long after it stopped its frames are let go, all but the one shown.
pub const REST_KEPT_S: u64 = 60;
/// How long until a clip that did not come is asked for again.
pub const REST_AGAIN_S: u64 = 300;
/// Frames of it kept: those decoded ahead, the one shown and a few to spare.
pub const REST_FRAMES: usize = VIDEO_AHEAD + 4;
/// The head over each desk's asks when the list is by project, and the
/// world's painting at the head of the answer, with its name.
pub const GROUP_HEAD: f32 = 52.;
pub const BAND: f32 = 92.;
pub const WORLD_NAME: f32 = 26.;

/// The answer panel's measures. Its column stands in by `COLUMN_PAD`;
/// the question breathes before its options (`BEFORE_OPTIONS`) and his
/// answer after them (`BEFORE_ANSWER`).
pub const COLUMN_PAD: f32 = 24.;
pub const COLUMN_TOP: f32 = 20.;
pub const BETWEEN_TURNS: f32 = 28.;
pub const META_TO_TITLE: f32 = 6.;
pub const TITLE_LEADING: f32 = 1.3;
pub const TITLE_TO_QUESTION: f32 = 6.;
pub const BEFORE_OPTIONS: f32 = 20.;
pub const BETWEEN_QUESTIONS: f32 = 36.;
pub const BEFORE_ANSWER: f32 = 20.;
/// An option's card: its corner, its padding, the space between cards
/// and between its lines, and the gutter its letter hangs in.
pub const CARD_RADIUS: f32 = 8.;
pub const CARD_PAD_X: f32 = 16.;
pub const CARD_PAD_Y: f32 = 12.;
pub const CARD_GAP: f32 = 8.;
pub const CARD_LINES: f32 = 2.;
pub const HANG: f32 = 24.;
/// The agent's reason stands a little apart from the option's own why.
pub const BEFORE_REASON: f32 = 6.;
/// His answer's card: the room around his words, its foot, and Send.
pub const FIELD_PAD_Y: f32 = 8.;
pub const FOOT_PAD: f32 = 8.;
pub const SEND_H: f32 = 34.;
/// How far a scrolled column fades at an edge with more beyond it.
pub const FADE: f32 = 40.;
/// A mark's row at the head of his answer.
pub const MARK_GAP: f32 = 10.;
pub const MARK_PAD_Y: f32 = 4.;
/// How far a picture fits up: never past twice its size, so a small one
/// is big enough to judge and still reads as itself.
pub const FIT_MAX: f32 = 2.;
/// Zoom limits and a wheel notch's step.
pub const ZOOM_MIN: f32 = 0.05;
pub const ZOOM_MAX: f32 = 32.;
pub const ZOOM_STEP: f32 = 1.25;
/// How much of a picture stays in sight however far it is moved.
pub const KEEP_SEEN: f32 = 96.;

/// A picture `size` long, moved `pan` from the middle of a room `room`
/// long, kept so at least [`KEEP_SEEN`] of it (or all of it, when it is
/// smaller) stays in the room.
pub fn kept(pan: f32, size: f32, room: f32) -> f32 {
    let most = ((size + room) / 2. - KEEP_SEEN.min(size)).max(0.);
    pan.clamp(-most, most)
}

/// Room around the surface's pictures.
pub const STAGE_PAD: f32 = 16.;
/// How long until a desk or node that did not answer is asked again, to tell
/// the sessions of answers given elsewhere.
pub const TELL_AGAIN_MS: u64 = 60_000;
/// How many times a node that does not answer, or cannot list all its
/// sessions, is asked before he hears of it.
pub const TELL_TRIES: usize = 5;
/// How long pasted words settle before the Enter that sends them.
pub const PASTE_SETTLES_MS: u64 = 1200;
/// How long a node's list of sessions may still show an agent that has quit.
pub const LIST_LAG_MS: u64 = 2000;
/// How long a notice stays.
pub const TOAST_MS: u64 = 3200;
/// How long an answer that says nothing of its own (answered elsewhere)
/// waits for an undo before it is posted.
pub const UNDO_MS: u64 = 6000;
/// The longest a key held down is silent between two of its repeats: the wait
/// before the first is the longest, up to 660 ms on X11.
pub const KEY_REPEATS_MS: u64 = 1000;
/// How often the ring round Undo's time is drawn again as it runs out.
pub const UNDO_STEP_MS: u64 = 100;

// What moves after Send, Drop and Undo (AH144): the answer is thrown to the
// foot of the list and the next ask opens out of its row, one gesture.

/// The gesture, and how hard its spring is thrown.
pub const OPEN_MS: u64 = 300;
pub const OPEN_THROW: (f32, f32) = (6., 0.35);
/// The list closing up or parting, and its spring's damping.
pub const LIST_MS: u64 = 200;
pub const LIST_DAMPING: f32 = 0.8;
/// A card no throw brings comes down into the foot of the list: after the
/// one before is gone, for how long, and from how far above.
pub const CARD_DOWN_AFTER_MS: u64 = 90;
pub const CARD_DOWN_MS: u64 = 260;
pub const CARD_DOWN: f32 = 14.;
/// The card of an answer on its way is lit; it cools this long after it
/// landed and the desk has it, for this long.
pub const COOL_AFTER_MS: u64 = 160;
pub const COOL_MS: u64 = 340;
pub const COOL_SPRING: f32 = 4.;
/// With the list away the next ask comes out from the rail's edge as wide
/// and tall as a row, this far under the column's top.
pub const FOLDED_ROW: (f32, f32) = (282., 74.);
pub const FOLDED_TOP: f32 = 12.;
/// His card's width then, and how far past the edge it is thrown.
pub const FOLDED_CARD_W: f32 = 284.;
pub const FOLDED_PAST: f32 = 24.;
/// The opening card's shadow: its fall, its blur and how dark.
pub const OPEN_SHADOW: (f32, f32, f32) = (12., 32., 0.5);
/// The ring round Undo's time: its size and its line.
pub const RING: (f32, f32) = (14., 2.);
/// How soon after a change his unsent answers are written to disk.
pub const KEEP_DRAFTS_MS: u64 = 400;

/// The ground a picture is judged on in a world: a grey with no hue, so
/// no world's colour tints what is judged (`DESIGN.md`, Each project is a
/// world).
pub const JUDGED_ON: u32 = 0x18191b;

/// A mark's ink when it names none: the store's and the web desk's.
pub const MARK_INK: u32 = 0xd7b879;
/// A mark's stroke, and the selected one's; the dark edge under each that
/// keeps it legible on any picture.
pub const MARK_LINE: f32 = 2.5;
pub const MARK_LINE_ON: f32 = 4.;
pub const MARK_EDGE: f32 = 2.;
/// A pin's radius, and a mark's number badge.
pub const PIN: f32 = 7.;
pub const BADGE: f32 = 22.;
pub const BADGE_TEXT: f32 = CAP_TEXT;
/// A stamp's half size: its heart, cross or question mark stands this far
/// from its spot each way.
pub const STAMP: f32 = 18.;
/// The round before, seen through the held reply pin: the circle's radius.
pub const LENS: f32 = 95.;
/// An agent's reply at his pin: the card's width.
pub const REPLY_CARD: f32 = 340.;
/// A reply card's words, estimated before layout to keep cards apart:
/// the width of a letter, the height of a line, and the rest of the card
/// (its two names, the rule and the gaps).
pub const REPLY_CHAR: f32 = 9.;
pub const REPLY_LINE: f32 = 24.;
pub const REPLY_CARD_FRAME: f32 = 72.;
/// How much of the accent lies over the place a dragged file would take.
pub const DROP_LIT: f32 = 0.16;
/// Fading, the bar that says how far the other picture shows.
pub const FADE_BAR: f32 = 240.;
/// How far past a mark the line between two swiped pictures goes to bring
/// it in sight, as a share of the panel's width.
pub const UNCOVER: f32 = 0.1;
/// The count of asks waiting on a rail tile's corner, ring included.
pub const COUNT: f32 = 20.;
pub const COUNT_TEXT: f32 = 11.;

/// Decoded video frames kept for stepping back and scrubbing, in bytes.
pub const VIDEO_CACHE: usize = 640 << 20;
/// Frames decoded ahead of the one shown while playing, and kept behind a
/// wanted one while seeking.
pub const VIDEO_AHEAD: usize = 8;
pub const VIDEO_BEHIND: usize = 90;
/// Pictures kept decoded, in bytes.
pub const PICTURE_CACHE: usize = 900 << 20;

/// The least a clip's track narrows to, so it can still be sought.
pub const TRACK_MIN: f32 = 96.;

/// The share of the window's height his marks and words in the answer
/// take together before they scroll, unless he dragged the answer's top
/// edge: a short window keeps the question in sight above them
/// (ahjo-vqv7: on a laptop at 150% they had half the window).
pub const ANSWER_SHARE: f32 = 0.35;
/// The most of the window he may drag them to.
pub const ANSWER_MOST: f32 = 0.7;
/// The share of that room his marks take, when there are any (ahjo-ised:
/// 39 pins pushed Send off the window).
pub const MARKS_SHARE: f32 = 0.4;
/// The least the marks in the answer show: two rows.
pub const MARKS_MIN_H: f32 = 72.;

/// The room his marks and words in the answer may take, in a window
/// `tall` high with reading text of `read`: as he dragged it, else a
/// share of the window; never under three lines of words.
pub fn answer_room(tall: f32, dragged: Option<f32>, read: f32) -> f32 {
    let (least, most) = answer_range(tall, read);
    dragged.unwrap_or(tall * ANSWER_SHARE).clamp(least, most)
}

/// How far his marks and words may be dragged: from three lines of words
/// to the most of the window, or all they can show.
pub fn answer_range(tall: f32, read: f32) -> (f32, f32) {
    let line = read * 1.5;
    let least = 3. * line;
    let all = MARKS_MAX_H + WORDS_LINES as f32 * line;
    (least, (tall * ANSWER_MOST).min(all).max(least))
}

/// How `room` is shared: how tall his marks stand before they scroll
/// (none without marks) and how many lines his words show.
pub fn answer_split(room: f32, marks: bool, read: f32) -> (f32, usize) {
    let marks_h = if marks {
        (room * MARKS_SHARE).clamp(MARKS_MIN_H, MARKS_MAX_H)
    } else {
        0.
    };
    let lines = ((room - marks_h) / (read * 1.5)).floor().max(0.) as usize;
    (marks_h, lines.clamp(3, WORDS_LINES))
}

/// The list's and the answer's widths in a window `wide`: as he dragged
/// them (`list`, `talk`), else a share of the window; the list none when
/// it is put away. However they were dragged, the surface keeps
/// [`STAGE_MIN`]: the answer gives way first, then the list.
pub fn columns(wide: f32, open: bool, list: Option<f32>, talk: Option<f32>) -> (f32, f32) {
    let list = if open {
        list.unwrap_or((wide * LIST_SHARE).clamp(LIST_MIN, LIST))
            .clamp(LIST_MIN, LIST_MAX)
    } else {
        0.
    };
    let talk = talk
        .unwrap_or((wide * TALK_SHARE).clamp(TALK_MIN, TALK))
        .clamp(TALK_MIN, TALK_MAX);
    let over = (list + talk + STAGE_MIN - wide).max(0.);
    let talk = (talk - over).max(TALK_MIN);
    let over = (list + talk + STAGE_MIN - wide).max(0.);
    let list = if open {
        (list - over).max(LIST_MIN)
    } else {
        0.
    };
    (list, talk)
}

/// A column's width as its edge is dragged to `want`: within its own
/// bounds, and leaving the surface [`STAGE_MIN`] beside `others`.
pub fn dragged(want: f32, least: f32, most: f32, wide: f32, others: f32) -> f32 {
    want.min(most).min(wide - others - STAGE_MIN).max(least)
}

/// A mark's ink as the store keeps it (`#rrggbb`), else [`MARK_INK`].
/// The paper a document is graded on: light paper on every theme, so the grader's red
/// reads as a grader's red and nothing else. These colours live only on
/// the sheet; the theme's meanings hold everywhere around it.
pub mod paper {
    /// The sheet, its words, its quieter words and its rules.
    pub const PAPER: u32 = 0xfbf7ec;
    pub const INK: u32 = 0x221d17;
    pub const SOFT: u32 = 0x5d5447;
    pub const RULE: u32 = 0xd8ccb2;
    pub const EDGE: u32 = 0xd6cbb3;
    /// A link, in blue-black ink.
    pub const LINK: u32 = 0x24507a;
    /// The grader's hand, and its wash behind a chosen passage.
    pub const GRADE: u32 = 0xc22a1d;
    pub const GRADE_WASH: f32 = 0.12;
    /// The last round's marks, fainter.
    pub const GRADE_OLD: f32 = 0.38;
    /// Words new since the round he marked, and words taken out.
    pub const NEW: u32 = 0xe8be40;
    pub const NEW_WASH: f32 = 0.34;
    pub const GONE: u32 = 0x8d8374;
    /// The grader's handwriting (Caveat, at the web desk's weight).
    pub const HAND: &str = "Caveat";
    pub const HAND_FILE: &[u8] = include_bytes!("../assets/fonts/Caveat.ttf");
    /// The sheet's words, a heading's, and the hand's (which runs small).
    pub const TEXT: f32 = 17.;
    pub const LEADING: f32 = 1.62;
    pub const H1: f32 = 28.;
    pub const H2: f32 = 22.;
    pub const H3: f32 = 19.;
    pub const HAND_TEXT: f32 = 22.;
    pub const STAMP: f32 = 40.;
    /// The sheet's head (whose it is, which round), and a mark's caption
    /// in the margin, with their line heights.
    pub const HEAD: f32 = 12.;
    pub const HEAD_LINE: f32 = 16.;
    pub const CAPTION: f32 = 10.;
    pub const CAPTION_LINE: f32 = 14.;
    /// Corners: the sheet's, a code block's and a note's; a card's and a
    /// pen's; a mark's dot.
    pub const CORNER: f32 = 2.;
    pub const CARD_CORNER: f32 = 3.;
    pub const DOT_CORNER: f32 = 1.;
    /// The page's margins, the column the notes stand in, and the room
    /// between blocks.
    pub const PAD_X: f32 = 44.;
    pub const PAD_Y: f32 = 30.;
    pub const MARGIN: f32 = 200.;
    pub const MARGIN_GAP: f32 = 26.;
    pub const BLOCK_GAP: f32 = 12.;
    /// The sheet: text and margin.
    pub const WIDTH: f32 = 960.;
    /// A sheet at least this wide writes notes in its margin.
    pub const WIDE: f32 = 820.;
    /// How thick the hand's strokes are: a line, a tick, the old round's.
    pub const STROKE: f32 = 2.1;
    pub const TICK: f32 = 2.8;
    pub const STROKE_OLD: f32 = 1.8;
}

pub fn ink(color: Option<&str>) -> u32 {
    color
        .and_then(|c| c.strip_prefix('#'))
        .filter(|c| c.len() == 6)
        .and_then(|c| u32::from_str_radix(c, 16).ok())
        .unwrap_or(MARK_INK)
}

/// A picture `w` by `h` drawn whole in a queue row's thumbnail box.
pub fn thumb_fit(w: f32, h: f32) -> (f32, f32) {
    let k = (ROW_THUMB_W / w.max(1.)).min(ROW_THUMB_H / h.max(1.));
    (w * k, h * k)
}

/// Pictures compared at once read while the shorter side of each, as
/// drawn, is at least this.
pub const SIDE_LEAST: f32 = 240.;

/// The share of its size a layout gives up for each cell it leaves empty:
/// a full grid reads as one comparison, a hole in it draws the eye.
pub const GRID_EMPTY: f32 = 0.1;

/// The columns that draw `n` pictures of `shape` (width over height)
/// largest in `room` with `gap` between, every cell the same size, and the
/// shorter side each is then drawn at.
pub fn grid(n: usize, room: (f32, f32), shape: f32, gap: f32) -> (usize, f32) {
    let n = n.max(1);
    let mut best = (1, f32::MIN, f32::MIN);
    for cols in 1..=n {
        let rows = n.div_ceil(cols);
        let w = (room.0 - gap * (cols - 1) as f32) / cols as f32;
        let h = (room.1 - gap * (rows - 1) as f32) / rows as f32;
        // Drawn whole in its cell: as high as the cell, or as wide.
        let (dw, dh) = if w / h > shape {
            (h * shape, h)
        } else {
            (w, w / shape)
        };
        let side = dw.min(dh);
        let score = side * (1. - GRID_EMPTY * (rows * cols - n) as f32);
        if score > best.2 {
            best = (cols, side, score);
        }
    }
    (best.0, best.1)
}

/// All of an ask's pictures in one view (AH88): a picture is drawn at
/// least this wide, with its caption's line under it; past that the rows
/// scroll.
pub const ALL_LEAST: f32 = 220.;
pub const ALL_CAPTION: f32 = 26.;

/// The columns that draw `n` pictures of `shape` (width over height), each
/// with a caption `cap` high under it, widest in `room` with `gap` between,
/// and the width each picture then has. Narrower than [`ALL_LEAST`], as
/// many columns as keep that width, and the rows scroll.
pub fn all_in_view(n: usize, room: (f32, f32), shape: f32, gap: f32, cap: f32) -> (usize, f32) {
    let n = n.max(1);
    let shape = shape.max(0.1);
    let mut best = (1, f32::MIN, f32::MIN);
    for cols in 1..=n {
        let rows = n.div_ceil(cols);
        let w = (room.0 - gap * (cols - 1) as f32) / cols as f32;
        let h = (room.1 - gap * (rows - 1) as f32) / rows as f32 - cap;
        let width = w.min(h * shape);
        let score = width * (1. - GRID_EMPTY * (rows * cols - n) as f32);
        if score > best.2 {
            best = (cols, width, score);
        }
    }
    if best.1 >= ALL_LEAST {
        return (best.0, best.1);
    }
    let cols = (((room.0 + gap) / (ALL_LEAST + gap)).floor() as usize).clamp(1, n);
    (cols, (room.0 - gap * (cols - 1) as f32) / cols as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_in_view_fills_the_room_and_scrolls_past_the_least() {
        let room = (1100., 900.);
        // Two take the room between them, each far larger than the least.
        let (_, w) = all_in_view(2, room, 1.6, 12., ALL_CAPTION);
        assert!(w > 500., "{w}");
        // In a wide room, side by side.
        assert_eq!(all_in_view(2, (1800., 700.), 1.6, 12., ALL_CAPTION).0, 2);
        // Ten fit without scrolling.
        let (cols, w) = all_in_view(10, room, 1.6, 12., ALL_CAPTION);
        assert!((3..=4).contains(&cols), "{cols}");
        assert!(w >= ALL_LEAST, "{w}");
        // Fifty keep the least width and scroll by rows.
        let (cols, w) = all_in_view(50, room, 1.6, 12., ALL_CAPTION);
        assert_eq!(cols, 4);
        assert!(w >= ALL_LEAST, "{w}");
    }

    #[test]
    fn the_surface_keeps_room_however_the_columns_were_dragged() {
        // Full HD, never dragged: the list at its measure, the answer a
        // third, the picture the rest and the most.
        let (list, talk) = columns(1920., true, None, None);
        assert_eq!(list, LIST);
        assert!(1920. - list - talk > talk);
        // A laptop: the picture still has more than a third.
        let (list, talk) = columns(1366., true, None, None);
        assert!(1366. - list - talk > 1366. / 3.);
        // Dragged wide on a big screen, then the window made small: the
        // answer gives way first, and the picture keeps its least.
        let (list, talk) = columns(1366., true, Some(500.), Some(1000.));
        assert_eq!(list, 500.);
        assert_eq!(1366. - list - talk, STAGE_MIN);
        // The list put away gives its room to the others.
        assert_eq!(columns(1366., false, Some(500.), None).0, 0.);
        // The narrowest window still lays out, each at its least.
        let (list, talk) = columns(WINDOW_MIN.0, true, Some(LIST_MAX), Some(TALK_MAX));
        assert_eq!((list, talk), (LIST_MIN, TALK_MIN));
    }

    #[test]
    fn a_moved_picture_never_leaves_the_room() {
        // A big picture in a small room: up to all but a strip of it out.
        assert_eq!(kept(10_000., 4000., 1000.), 2500. - KEEP_SEEN);
        assert_eq!(kept(-10_000., 4000., 1000.), -(2500. - KEEP_SEEN));
        // Within that, it goes where it is put.
        assert_eq!(kept(300., 4000., 1000.), 300.);
        // A small one stays wholly seen at the room's edge.
        assert_eq!(kept(10_000., 50., 1000.), 475.);
    }

    #[test]
    fn a_dragged_edge_stays_in_bounds() {
        assert_eq!(dragged(100., LIST_MIN, LIST_MAX, 1920., 600.), LIST_MIN);
        assert_eq!(dragged(900., LIST_MIN, LIST_MAX, 1920., 600.), LIST_MAX);
        // Never over the surface's least.
        assert_eq!(dragged(1500., TALK_MIN, TALK_MAX, 1920., 340.), TALK_MAX);
        assert_eq!(
            dragged(1500., TALK_MIN, TALK_MAX, 1366., 340.),
            1366. - 340. - STAGE_MIN
        );
    }

    #[test]
    fn a_thumbnail_shows_the_whole_picture() {
        // A portrait stands whole in the box, its height the box's.
        let (w, h) = thumb_fit(1080., 1920.);
        assert_eq!(h, ROW_THUMB_H);
        assert!(w < ROW_THUMB_W);
        // A wide one spans the box.
        let (w, h) = thumb_fit(3840., 2160.);
        assert_eq!(w, ROW_THUMB_W);
        assert!(h <= ROW_THUMB_H);
    }

    #[test]
    fn compared_pictures_use_the_height() {
        // Full HD, the stage beside the list and the answer.
        let (list, talk) = columns(1920., true, None, None);
        let room = (1920. - list - talk, 1080. - TOOLS - STRIP_H);
        // Three wide pictures stack, each still readable, rather than leave
        // a hole in a square.
        let (cols, least) = grid(3, room, 16. / 9., 2.);
        assert_eq!(cols, 1);
        assert!(least >= SIDE_LEAST, "{least}");
        // Three tall ones stand in a row.
        assert_eq!(grid(3, room, 9. / 16., 2.).0, 3);
        // Twelve no longer read: the strip takes them.
        assert!(grid(12, room, 16. / 9., 2.).1 < SIDE_LEAST);
    }

    #[test]
    fn a_short_window_keeps_the_question_above_the_answer() {
        let read = 15.;
        let line = read * 1.5;
        // Full HD: the full twelve lines of words, or ten beside marks.
        let room = answer_room(1080., None, read);
        assert_eq!(answer_split(room, false, read).1, WORDS_LINES);
        // A laptop window at 150% (1440×897): marks and words together
        // take about a third, so the question keeps the rest.
        let tall = 597.;
        let room = answer_room(tall, None, read);
        let (marks_h, lines) = answer_split(room, true, read);
        assert!(marks_h + lines as f32 * line <= tall * ANSWER_SHARE + 1.);
        assert!(marks_h >= MARKS_MIN_H && lines >= 3);
        // Dragged down as far as it goes: three lines and two rows of
        // marks; dragged up, never past the most.
        let (least, most) = answer_range(tall, read);
        assert_eq!(answer_room(tall, Some(0.), read), least);
        assert_eq!(answer_split(least, false, read).1, 3);
        assert_eq!(answer_room(tall, Some(5000.), read), most);
        assert!(most <= tall * ANSWER_MOST);
    }
}
