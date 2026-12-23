//! The user's panels as `app.json` keeps them, and a tab brought back from
//! there: it says its name and reads nothing until it is first shown, when
//! its page opens the content again ([`crate::Page::reopen`]) in its place.

use crate::hub::SideOn;
use crate::panel::{Kept, Named, Panel, PanelView};
use crate::panels::Panels;
use crate::theme::theme;
use crate::widgets::pane;
use ahjo_core::NodeId;
use gpui::{
    AnyElement, App, AppContext, Context, IntoElement, Render, SharedString, Window, div,
    prelude::*,
};
use serde::{Deserialize, Deserializer, Serialize};

/// Every panel, in the order of the names on the bar.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeptPanels {
    /// The one shown, or last shown, by its place.
    pub last: usize,
    pub is_open: bool,
    pub all: Vec<KeptPanel>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeptPanel {
    pub name: String,
    pub parts: Vec<KeptPart>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeptPart {
    /// Its share of the panel's height.
    pub share: f32,
    /// The tab shown, by its place.
    pub shown: usize,
    pub tabs: Vec<KeptTab>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeptTab {
    /// The page whose content it is.
    pub page: String,
    /// The content's name there, by which the page opens it again.
    pub name: String,
    /// The node it is read from, when it is one node's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    /// What the tab said.
    pub label: String,
    /// Merely clicked: the next one clicked takes the tab.
    #[serde(skip_serializing_if = "is_false")]
    pub preview: bool,
    /// Its own page shows the same, so it stands beside the others alone.
    #[serde(skip_serializing_if = "is_false")]
    pub off_its_page: bool,
}

fn is_false(is: &bool) -> bool {
    !is
}

/// The panels as the file has them; ones that do not read are none, so the
/// rest of the settings still stand.
pub(crate) fn read<'de, D: Deserializer<'de>>(from: D) -> Result<Option<KeptPanels>, D::Error> {
    let value = serde_json::Value::deserialize(from)?;
    Ok(serde_json::from_value(value).unwrap_or_else(|why| {
        log::warn!("the panels kept in the settings do not read: {why}");
        None
    }))
}

impl KeptPanels {
    /// `panels` as they are now, without the contents that do not come
    /// back; `None` while nothing is worth keeping.
    pub fn of(panels: &Panels, cx: &App) -> Option<Self> {
        let all: Vec<KeptPanel> = (panels.all().iter())
            .map(|panel| KeptPanel {
                name: panel.name().to_owned(),
                parts: (panel.parts().parts().iter())
                    .filter_map(|part| {
                        let (mut tabs, mut shown) = (Vec::new(), 0);
                        for (content, preview) in part.tabs() {
                            let Some(tab) = KeptTab::of(content, preview, cx) else {
                                continue;
                            };
                            if part.is_front(content.name()) {
                                shown = tabs.len();
                            }
                            tabs.push(tab);
                        }
                        let share = part.share();
                        (!tabs.is_empty()).then_some(KeptPart { share, shown, tabs })
                    })
                    .collect(),
            })
            .collect();
        let current = panels.current().id();
        let kept = Self {
            last: (panels.all().iter().position(|p| p.id() == current)).unwrap_or_default(),
            is_open: panels.parts().is_open(),
            all,
        };
        let is_first = |panel: &KeptPanel| {
            panel.parts.is_empty() && panel.name == Panels::<Panel>::default().current().name()
        };
        let is_bare = kept.all.len() == 1 && kept.all.iter().all(is_first) && !kept.is_open;
        (!is_bare).then_some(kept)
    }

    /// The panels again, each tab waiting to be shown. `pages` are the
    /// app's: the content of a page it does not have says so.
    pub fn put_back(&self, pages: &[&'static str], cx: &mut App) -> Panels {
        let mut panels = Panels::default();
        // One content with a tab in two panels is one there too.
        let mut made: Vec<Panel> = Vec::new();
        let all = self.all.iter().map(|panel| {
            let parts = panel.parts.iter().map(|part| {
                let tabs = part.tabs.iter().map(|tab| {
                    let content = tab.waiting(pages, cx);
                    let same = made.iter().find(|c| c.name == content.name).cloned();
                    let content = same.unwrap_or_else(|| {
                        made.push(content.clone());
                        content
                    });
                    (content, !tab.preview)
                });
                (part.share, part.shown, tabs.collect::<Vec<_>>())
            });
            (panel.name.clone(), parts.collect::<Vec<_>>())
        });
        panels.put_back(all.collect(), self.last, self.is_open);
        panels
    }
}

impl KeptTab {
    fn of(content: &Panel, preview: bool, cx: &App) -> Option<Self> {
        let Kept { page, name, node } = content.kept(cx)?;
        (!content.passing && content.on != SideOn::OwnPage).then(|| Self {
            page: page.unwrap_or_else(|| content.page.to_owned()),
            name,
            node: node.map(|node| node.0),
            label: content.label(cx).to_string(),
            preview,
            off_its_page: content.on == SideOn::OtherPages,
        })
    }

    fn waiting(&self, pages: &[&'static str], cx: &mut App) -> Panel {
        let page = pages.iter().find(|page| **page == self.page);
        let state = match page {
            Some(_) => Waits::Unseen,
            None => Waits::NoPage,
        };
        let view = cx.new(|_| Waiting {
            tab: self.clone(),
            state,
        });
        let mut panel = Panel::new(&format!("{}/{}", self.page, self.name), view.clone());
        panel.page = page.copied().unwrap_or_default();
        panel.waiting = Some(view);
        match self.off_its_page {
            true => panel.off_its_page(),
            false => panel,
        }
    }
}

/// Why a tab brought back has no content yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Waits {
    /// It has not been shown.
    Unseen,
    /// Its node, on this device, has not answered.
    Node(String),
    /// This app has no such page.
    NoPage,
    /// Its page did not open it.
    Refused,
}

/// The view of a tab brought back, until its page opens the content again.
pub struct Waiting {
    pub tab: KeptTab,
    pub state: Waits,
}

impl PanelView for Waiting {
    fn label(&self, _: &App) -> SharedString {
        self.tab.label.clone().into()
    }

    fn head(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        pane::title(theme(cx), self.tab.label.clone()).into_any_element()
    }

    /// Never opened, it is kept as it came.
    fn kept(&self, _: &App) -> Option<Kept> {
        Some(Kept {
            page: Some(self.tab.page.clone()),
            name: self.tab.name.clone(),
            node: self.tab.node.clone().map(NodeId),
        })
    }
}

impl Render for Waiting {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let words = match &self.state {
            Waits::Unseen => return div().into_any_element(),
            Waits::Node(device) => format!("It opens when {device} answers."),
            Waits::NoPage | Waits::Refused => "This app can no longer open it.".to_owned(),
        };
        div()
            .debug_selector(|| "panel-waits".into())
            .size_full()
            .child(pane::empty(theme(cx), words, None))
            .into_any_element()
    }
}
