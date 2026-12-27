//! The plugins area's part in Swarm (ADR 0007): a page without a tab that
//! owns Ctrl+Shift+U and shows a plugin's page in the window's panel, told the
//! session in focus and the theme.

mod fact;
mod icon;
mod look;
mod panel;

pub use fact::{Fact, fact, told};

use ahjo_app_kit::link::client::LinkState;
use ahjo_app_kit::{Answers, Ask, Host, Mounted, Page, chords::Chord, mount};
use ahjo_core::NodeId;
use ahjo_plugins_contract::{AREA, REVEAL};
use gpui::{App, AppContext, Context, Entity, IntoElement, Render, Window, div};
use panel::{By, Panel};

/// The page in `bin/ahjo-swarm`'s list.
pub fn build(host: Host, window: &mut Window, cx: &mut App) -> Mounted {
    mount(host, window, cx, PluginsPage::new)
}

/// Never shown: it shows a plugin's page in the window's panel.
pub struct PluginsPage {
    panel: Entity<Panel>,
}

impl PluginsPage {
    fn new(host: Host, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let panel = cx.new(|cx| Panel::new(host, window, cx));
        Self { panel }
    }
}

impl Page for PluginsPage {
    const ID: &'static str = AREA;
    const TITLE: &'static str = "Plugins";
    const TAB: bool = false;
    const AREA: Option<&'static str> = Some(AREA);
    const ANSWERS: &'static [Answers] = &[Answers::Reveal(REVEAL)];

    fn chords(&self, cx: &App) -> Vec<Chord> {
        let panel = self.panel.downgrade();
        let mut chords = vec![
            Chord::new("Plugin panel", move |window, cx| {
                let _ = panel.update(cx, |panel, cx| panel.toggle(window, cx));
            })
            .ctrl_shift("u")
            .id("plugins.panel")
            .group(ahjo_app_kit::keymap::group::PANELS)
            .everywhere(),
        ];
        // Each plugin by its name, for the panel's plus.
        chords.extend(self.panel.read(cx).names().map(|name| {
            let (panel, open) = (self.panel.downgrade(), name.to_owned());
            Chord::new(format!("Open {}", panel::heading(name)), move |_, cx| {
                let _ = panel.update(cx, |panel, cx| panel.open(Some(open.clone()), By::User, cx));
            })
            .opens(
                format!("{}/{}", Self::ID, panel::content(name)),
                panel::heading(name),
            )
            .everywhere()
        }));
        chords
    }

    fn reopen(
        &mut self,
        content: &ahjo_app_kit::panel::Kept,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(name) = content.name.strip_prefix(panel::CONTENT) {
            self.panel.update(cx, |panel, cx| panel.reopen(name, cx));
        }
    }

    /// A command's plugin waits in a hidden panel: only the user opens it.
    fn answer(&mut self, ask: Ask, _: &'static str, _: &mut Window, cx: &mut Context<Self>) {
        if let Ask::Reveal { what, id, .. } = ask
            && what == REVEAL
        {
            self.panel
                .update(cx, |panel, cx| panel.open(Some(id), By::Command, cx));
        }
    }

    fn link(
        &mut self,
        _: &NodeId,
        state: Option<LinkState>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The first node came back, perhaps with another config, or another
        // is the first now.
        if matches!(state, Some(LinkState::Open) | None) {
            self.panel.update(cx, |panel, cx| panel.read_plugins(cx));
        }
    }
}

impl Render for PluginsPage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
