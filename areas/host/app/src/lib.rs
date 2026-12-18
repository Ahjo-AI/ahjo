//! The host's pages: Machine, is this machine all right now; and
//! Processes, everything set up to run on it, by the project that owns it.
mod heavy_jobs;
mod heavy_store;
mod host_store;
mod load;
mod load_store;
mod machine;
mod page;
mod processes;
mod software;
mod software_store;
mod tokens;
mod view;

use ahjo_app_kit::{Host, Mounted, mount};
use gpui::{App, Window};

pub use page::HostPage;
pub use processes::ProcessesPage;

/// Makes the Machine page; the app lists this in its `PAGES`.
pub fn build(host: Host, window: &mut Window, cx: &mut App) -> Mounted {
    mount(host, window, cx, page::HostPage::new)
}

/// Makes the Processes page; the app lists this in its `PAGES`.
pub fn build_processes(host: Host, window: &mut Window, cx: &mut App) -> Mounted {
    mount(host, window, cx, processes::ProcessesPage::new)
}
