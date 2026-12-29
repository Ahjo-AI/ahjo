//! What every Ahjo page is made of: the theme and widgets, the link to
//! the nodes, and the [`Host`] and [`Page`] that join a page to the app.

pub mod app_log;
pub mod ask;
pub mod capture;
pub mod chords;
pub mod clock;
pub mod column;
pub mod connections;
pub mod declared;
pub mod drag;
pub mod frame;
pub mod global_key;
pub mod host;
pub mod hub;
pub mod kept_panels;
pub mod keymap;
pub mod keys_file;
pub mod layers;
pub mod link;
pub mod menu;
pub mod motion;
pub mod offers;
pub mod own_window;
pub mod page;
pub mod panel;
pub mod panels;
pub mod pin_layer;
pub mod pointer;
pub mod popup;
pub mod profile;
pub mod screen;
pub mod settings;
pub mod settings_file;
pub mod tabs;
pub mod text;
pub mod theme;
pub mod update;
pub mod web_view;
pub mod widgets;
pub mod window_identity;
pub mod zoom;

pub use ahjo_core::Error;
/// Ahjo's versions and which of them work together, for the standalone
/// apps, which use the kit alone.
pub use ahjo_core::{connection, release, versions, view};
pub use ask::{Answers, Ask};
pub use declared::{Control, Setting};
pub use frame::AppFrame;
pub use host::Host;
pub use hub::Hub;
pub use page::{Build, Mounted, Page, mount};
