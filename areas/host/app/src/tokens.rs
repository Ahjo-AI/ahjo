//! The Machine and Processes pages' own measures.

/// A disk's bar.
pub const DISK_BAR_H: f32 = 6.;
pub const DISK_W: f32 = 240.;
/// Table columns: a figure, a time.
pub const FIGURE_COL: f32 = 72.;
pub const TIME_COL: f32 = 64.;
/// A process's state mark.
pub const GLYPH: f32 = 8.;
/// The machine row's two lines.
pub const MACHINE_ROW: f32 = 44.;
/// The machine row's line of figures, one line high.
pub const FIGURES_H: f32 = 16.;
/// Where a row's second line starts: under the name, past the state mark.
pub const SECOND_LINE_INDENT: f32 = GLYPH + 8.;
/// An owner's card of processes is this wide at least, and the page holds
/// this many side by side at most.
pub const CARD_MIN: f32 = 320.;
pub const CARDS_MOST: usize = 4;
/// A process that is starting: its mark half there.
pub const FADED: f32 = 0.5;
