//! The Files page's state.
pub mod live;
pub mod open;
pub mod outside;
pub mod store;

mod media;
mod page;
mod picture;
mod view;
pub use page::FilesPage;

pub fn build(
    host: ahjo_app_kit::Host,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> ahjo_app_kit::Mounted {
    ahjo_app_kit::mount(host, window, cx, |host, window, cx| {
        let mut page = FilesPage::new(host.clone(), window, cx);
        // The list in the window's panel, on the other pages, is a Files of
        // its own; the files opened from it have tabs of their own there.
        let owner = cx.weak_entity();
        let panel = gpui::AppContext::new(cx, |cx| FilesPage::panel(owner, host, window, cx));
        page.panel = Some(panel);
        page
    })
}
