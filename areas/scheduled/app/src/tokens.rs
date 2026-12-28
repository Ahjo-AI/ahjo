//! The page's measures. Colours, sizes and fades come from the app kit's
//! theme; these are the few this page adds.

/// A button that waits for the node's answer.
pub const BUSY: f32 = 0.5;
/// The editor: its width beside the slot, and its fields'.
pub const EDITOR_W: f32 = 472.;
/// A details card's width: the editor's, so Edit opens where it stood.
pub const CARD_W: f32 = EDITOR_W;
/// Between a details card's parts: what it says, its lines, its sends.
pub const CARD_GAP: f32 = 16.;
/// The editor's parts stand one under another, a line between them: their
/// room at the sides in the panel, and above and below.
pub const PART_X: f32 = 16.;
pub const PART_Y: f32 = 14.;
/// A quiet button's own room at its side, taken back so that its words line
/// up with what stands over them.
pub const QUIET_X: f32 = 7.;
/// Between the lines of one part.
pub const EDITOR_GAP: f32 = 10.;
/// A chosen session's chip.
pub const CHIP_H: f32 = 24.;
/// The time, the largest thing in the editor: its text, the least letters
/// its field has room for, and what it means beside it.
pub const TIME_TEXT: f32 = 28.;
pub const TIME_LETTERS: usize = 6;
/// A letter's width in the mono face, for each unit of its size.
pub const LETTER_W: f32 = 0.6;
pub const MEANS_LEAST: f32 = 150.;
pub const TIME_GAP: f32 = 16.;
/// The line under a field in the card, which shows where the keyboard is.
pub const FIELD_LINE: f32 = 2.;
/// Cron's text stands where the time does.
pub const CRON_TEXT: f32 = 18.;
/// A day's letter and the room between letters.
pub const DAY_GAP: f32 = 3.;
pub const SHORT_FIELD: f32 = 40.;
pub const DAY_W: f32 = 26.;
/// Between the choices in a row of them: sessions, modes, days, zones.
pub const TOGGLE_GAP: f32 = 6.;
/// The head's search; the room the week's dates keep before the kinds
/// and the looks fold into the head's menu.
pub const SEARCH_W: f32 = 160.;
pub const RANGE_LEAST: f32 = 120.;
/// A time in a history: when it was.
pub const SEND_WHEN_W: f32 = 130.;
/// A kind's mark: a prompt's round, a timer's square.
pub const MARK: f32 = 8.;
/// A paused prompt's mark beside its kind's: two bars, so wide and so far
/// apart, as high as [`MARK`].
pub const PAUSE_BAR: f32 = 2.;
/// An occurrence on the week: how much of its state's colour fills one
/// that happened, and how much edges one coming.
pub const PAST_FILL: f32 = 0.2;
pub const COMING_EDGE: f32 = 0.7;
/// Something instant (a send) is drawn as long as this, in minutes.
pub const LEAST_MINUTES: i64 = 30;
/// Below this height an occurrence shows only its name, not its time.
pub const TWO_LINES: f32 = 34.;
/// The agenda: a time's column.
pub const AGENDA_TIME_W: f32 = 110.;
