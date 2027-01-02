//! The page's tokens: the app's own, and the measures, materials and fades
//! only the terminal workspace draws with. Views read these and never write
//! a colour or size of their own.

pub use ahjo_app_kit::theme::*;

/// Measures in pixels, from CHROTE's layout (DESIGN-SYSTEM.md and the
/// dashboard as it renders), and the app's own.
pub mod size {
    pub use ahjo_app_kit::theme::size::*;

    pub const STRIP: f32 = 44.;
    /// A node's line in the sessions list, which folds its sessions.
    pub const NODE_ROW: f32 = 32.;
    /// The most a node's name takes beside a session's.
    pub const NODE_NAME_MAX: f32 = 140.;
    /// The least of its own line a node's name keeps beside other words.
    pub const NODE_NAME_MIN: f32 = 72.;
    /// A node's or group's fold mark (▶ ▼) before the name.
    pub const FOLD_GLYPH: f32 = 8.;
    /// A tab's name field while it is renamed in place.
    /// The least the Sessions tabs shrink to on a narrow bar: one tab and
    /// the `+` beside it.
    pub const TAB_STRIP_LEAST: f32 = 130.;
    pub const TAB_FIELD: f32 = 180.;
    /// A shell's `>_` mark, as a share of the mark's size.
    pub const SHELL_MARK: f32 = 0.8;
    /// A rail row's room before its news dot, from the list's side, so
    /// the names stand under their group's name.
    pub const RAIL_ROW_LEAD: f32 = 10.;
    /// The room a rail row keeps for its news dot.
    pub const DOT_SLOT: f32 = 12.;
    /// One quota reading, its dial and the refresh target.
    pub const QUOTA_ROW: f32 = 28.;
    pub const QUOTA_DIAL: f32 = 20.;
    pub const QUOTA_REFRESH: f32 = 26.;
    /// The room a row keeps for its harness's mark before the name.
    pub const HARNESS_SLOT: f32 = 16.;
    /// A session that waits for an answer: its mark, filling the dot slot.
    pub const ASK_MARK: f32 = 12.;
    /// A rail row's menu button, at the row's end.
    pub const ROW_MENU: f32 = 20.;
    /// A session's square in the side column put away.
    pub const NARROW_ROW: f32 = 26.;
    pub const TILE_HEAD: f32 = 34.;
    /// A window narrower than this says Send in its head, Send to session
    /// in its tooltip, so its session names keep their room.
    pub const SEND_WORDS: f32 = 400.;
    /// A window narrower than this leaves Send to its menu: beside it a
    /// session's name would be cut to a few letters, or to none.
    pub const SEND_SHOWN: f32 = 240.;
    pub const TILE_GAP: f32 = 6.;
    /// How far either side of the gap between two windows still counts as
    /// the seam a drag can make a window in (CHROTE's GAP_HIT_PAD).
    pub const SEAM_PAD: f32 = 12.;
    /// The widest a session's tag grows in a window's head.
    pub const TAG_MAX: f32 = 320.;
    pub const LAUNCHER: f32 = 420.;
    /// The share of an empty window above its launcher.
    pub const LAUNCHER_TOP: f32 = 0.12;
    /// Peek, a terminal on a session without a window, covers this share
    /// of the page; its header is this tall.
    pub const PEEK_SHARE: f32 = 0.9;
    pub const PEEK_HEAD: f32 = 30.;
    /// An Overview card and the screen text inside it.
    pub const THUMB_W: f32 = 300.;
    pub const THUMB_H: f32 = 220.;
    pub const THUMB_LINES: usize = 14;
    pub const THUMB_TEXT: f32 = 9.;
    pub const THUMB_LINE: f32 = 12.;
    /// Space between a window's edge and its terminal grid.
    pub const TERM_PAD: f32 = 4.;
    /// The way back to the live end, on the rule between a history and
    /// the live input docked below it.
    pub const LIVE_PILL_H: f32 = 20.;
    /// Between a history and the live input docked below it: room for the
    /// way back to live, so it covers neither; the rule runs through the
    /// middle.
    pub const DOCK_GAP: f32 = LIVE_PILL_H + 4.;
    /// A picture a session names: a chip after its row's text saying what
    /// it is (a thumbnail and "image", or "diagram"), inset from the row's
    /// edges, its word a share of the row's height; the picture bigger while
    /// pointed at, with a margin round it.
    pub const PICTURE_CHIP_INSET: f32 = 1.;
    pub const PICTURE_CHIP_PAD: f32 = 6.;
    pub const PICTURE_CHIP_GAP: f32 = 4.;
    pub const PICTURE_CHIP_TEXT: f32 = 0.7;
    pub const PICTURE_CHIP_RADIUS: f32 = 3.;
    pub const PICTURE_PREVIEW_W: f32 = 320.;
    pub const PICTURE_PREVIEW_H: f32 = 240.;
    pub const PICTURE_PAD: f32 = 4.;
    /// Round a diagram drawn whole beside the terminals.
    pub const DIAGRAM_PAD: f32 = 16.;
    /// The zoom's percent between − and +, wide enough not to jump.
    pub const ZOOM_LABEL: f32 = 44.;
    /// The fewest and most pixels a diagram is painted with per pixel at
    /// 1:1, however far it is zoomed.
    pub const DIAGRAM_DENSITY: (f32, f32) = (0.5, 6.);
    /// What a diagram is first painted with, before its zoom is known.
    pub const DIAGRAM_START: f32 = 2.;
    /// Send's To line: a chip on it, the room between chips (and between
    /// Send's buttons), the least the field after them takes, one row of it
    /// and the most it grows to before it scrolls (three rows).
    pub const SEND_CHIP: f32 = 24.;
    pub const SEND_CHIP_GAP: f32 = 6.;
    pub const SEND_ADD: f32 = 110.;
    pub const SEND_TO_ROW: f32 = SEND_CHIP + 10.;
    /// Two rows of it, its least while it is in use.
    pub const SEND_TO_ROWS: f32 = SEND_TO_ROW + SEND_CHIP_GAP + SEND_CHIP;
    pub const SEND_TO_MOST: f32 = 3. * SEND_CHIP + 2. * SEND_CHIP_GAP + 8.;
    /// The least that words left on it, adding nobody, take with their mark.
    pub const SEND_STRAY: f32 = 148.;
    /// What is left for Send's message, and for the sessions to add over it,
    /// before the To line gives way; and the least it keeps after that, in a
    /// panel both narrow and short: two lines.
    pub const SEND_MESSAGE_FIRST: f32 = 92.;
    pub const SEND_MESSAGE_LEAST: f32 = 54.;
    /// The least of what stands over the message, and of why the last one
    /// did not arrive.
    pub const SEND_ABOVE_LEAST: f32 = 26.;
    pub const SEND_SAID_LEAST: f32 = 18.;
    /// The most of Send that says why the last one did not arrive.
    pub const SEND_SAID_SHARE: f32 = 0.35;
    /// Send's target list shows at most this many whole rows, then scrolls.
    pub const SEND_TARGET_ROWS: f32 = 9.;
    /// Terminal font: Settings and a zoom pick within 10..=32; the fit
    /// never goes below the floor, and clips instead.
    pub const TERM_DEFAULT: f32 = 14.;
    pub const TERM_MIN: f32 = 10.;
    pub const TERM_MAX: f32 = 32.;
    pub const TERM_FLOOR: f32 = 11.;
}

/// How much of a thing shows when it steps back.
pub mod fade {
    /// The last screen of what does not answer, and a mark beside its name.
    pub const DIMMED: f32 = 0.5;
}

/// `t` for the rows of what does not answer: every word in the theme's
/// quietest ink, which is still read easily where faded words are not
/// (ahjo-cany), and no colour that says a thing is alive.
pub fn away(t: &Theme) -> Theme {
    Theme {
        text: t.dim,
        text2: t.dim,
        running: t.dim,
        done: t.dim,
        ..t.clone()
    }
}

/// The colours of the harness marks that keep their own.
pub mod mark {
    /// Claude Code's critter, in Anthropic's clay.
    pub const CLAUDE: &str = "#D97757";
}
