//! The page's tokens: the app's own, and the measures, materials and fades
//! only the terminal workspace draws with. Views read these and never write
//! a colour or size of their own.

pub use ahjo_app_kit::theme::*;

/// Measures in pixels, from CHROTE's layout (DESIGN-SYSTEM.md and the
/// dashboard as it renders), and the app's own.
pub mod size {
    pub use ahjo_app_kit::theme::size::*;

    pub const STRIP: f32 = 44.;
    /// A group's fold mark (▶ ▼) before its name.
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
    /// A device that went away: its windows and rows.
    pub const DIMMED: f32 = 0.5;
}

/// Devices and environments (the user's direction, 2026-11-08): a
/// device is the frame, a solid plate in its own colour; an environment is
/// the material inside, a named strip with its own texture. Change the
/// treatment here and in `ui/node_mark.rs`, nowhere else.
pub mod node_mark {
    /// Plate colours, picked per device name.
    pub const DEVICES: [u32; 6] = [0x3d5a80, 0x7a4f2e, 0x3f6b4a, 0x6a4a7d, 0x7d4a55, 0x2f6b6b];
    /// How light a plate is on a dark ground, where its ink is the ground.
    pub const PLATE_BRIGHT: f32 = 0.74;
    /// The ink on a plate on a light ground.
    pub const PLATE_INK_LIGHT: u32 = 0xffffff;
    /// How much of the secondary text colour the strip's edge and its
    /// texture take.
    pub const STRIP_EDGE: f32 = 0.6;
    pub const TEXTURE_INK: f32 = 0.8;
    pub const PLATE_H: f32 = 18.;
    pub const STRIP_H: f32 = 18.;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Texture {
        /// WSL: diagonal hatching.
        Hatch,
        /// Windows: two horizontal rules.
        Rules,
        /// Linux and anything else: a dot grid.
        Dots,
    }

    /// The environment's word and texture. `environment` is the hello's.
    pub fn environment(environment: &str) -> (String, Texture) {
        let e = environment.to_lowercase();
        if e.contains("wsl") {
            ("WSL".into(), Texture::Hatch)
        } else if e.contains("windows") {
            ("WINDOWS".into(), Texture::Rules)
        } else if e.is_empty() {
            ("HOST".into(), Texture::Dots)
        } else {
            (environment.to_uppercase(), Texture::Dots)
        }
    }

    pub fn device_colour(device: &str) -> u32 {
        let h = device
            .to_lowercase()
            .bytes()
            .fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
        DEVICES[h as usize % DEVICES.len()]
    }
}

/// The colours of the harness marks that keep their own.
pub mod mark {
    /// Claude Code's critter, in Anthropic's clay.
    pub const CLAUDE: &str = "#D97757";
}
