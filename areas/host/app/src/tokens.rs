//! The Machine and Processes pages' own measures.

/// A disk's bar.
pub const DISK_BAR_H: f32 = 6.;
pub const DISK_W: f32 = 240.;
/// Table columns: a figure, a time.
pub const FIGURE_COL: f32 = 72.;
pub const TIME_COL: f32 = 64.;
/// A process's state mark.
pub const GLYPH: f32 = 8.;
/// Where a row's second line starts: under the name, past the state mark.
pub const SECOND_LINE_INDENT: f32 = GLYPH + 8.;
/// An owner's card of processes is this wide at least, and the page holds
/// this many side by side at most.
pub const CARD_MIN: f32 = 320.;
pub const CARDS_MOST: usize = 4;
/// A process that is starting: its mark half there.
pub const FADED: f32 = 0.5;
/// The events beside the processes: the panel, its time column, and an
/// event's card.
pub const EVENTS_W: f32 = 400.;
/// The events panel narrows to this, to leave a card of processes room.
pub const EVENTS_MIN: f32 = 260.;
pub const EVENT_WHEN_W: f32 = 48.;
pub const EVENT_CARD_W: f32 = 440.;
