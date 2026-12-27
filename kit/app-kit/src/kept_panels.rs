//! The user's panels as `app.json` keeps them, and a tab brought back from
//! there: it says its name and reads nothing until it is first shown, when
//! its page opens the content again ([`crate::Page::reopen`]) in its place.

use crate::hub::SideOn;
use crate::panel::{Kept, Named, Panel, PanelView, PartId};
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
    /// The part last used, by its place: a window too low for all shows it.
    #[serde(skip_serializing_if = "is_first")]
    pub last: usize,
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
    /// Where in it the user was, as its page says it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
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
    /// A command opened it in the hidden panel, and the user has not seen it.
    #[serde(skip_serializing_if = "is_false")]
    pub waits: bool,
}

fn is_first(at: &usize) -> bool {
    *at == 0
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
            .map(|panel| {
                let (ids, parts): (Vec<PartId>, Vec<KeptPart>) = (panel.parts().parts().iter())
                    .filter_map(|part| {
                        let (names, tabs): (Vec<&str>, Vec<KeptTab>) = (part.tabs())
                            .filter_map(|(content, preview)| {
                                let mut tab = KeptTab::of(content, preview, cx)?;
                                tab.waits = panel.parts().waits(content.name());
                                Some((content.name(), tab))
                            })
                            .unzip();
                        // The one shown may not come back: the last of the
                        // others is.
                        let mut recent = part.recent().iter();
                        let shown = recent.find_map(|n| names.iter().position(|name| name == n));
                        let shown = shown.unwrap_or_default();
                        let share = part.share();
                        (!tabs.is_empty()).then_some((part.id(), KeptPart { share, shown, tabs }))
                    })
                    .unzip();
                let mut used = panel.parts().used().iter();
                KeptPanel {
                    name: panel.name().to_owned(),
                    last: (used.find_map(|u| ids.iter().position(|id| id == u)))
                        .unwrap_or_default(),
                    parts,
                }
            })
            .collect();
        let current = panels.current().id();
        let kept = Self {
            last: (panels.all().iter().position(|p| p.id() == current)).unwrap_or_default(),
            is_open: panels.parts().is_open(),
            all,
        };
        let is_untouched = |panel: &KeptPanel| {
            panel.parts.is_empty() && panel.name == Panels::<Panel>::default().current().name()
        };
        let is_bare = kept.all.len() == 1 && kept.all.iter().all(is_untouched) && !kept.is_open;
        (!is_bare).then_some(kept)
    }

    /// The panels again, each tab waiting to be shown. `pages` are the
    /// app's: the content of a page it does not have says so.
    pub fn put_back(&self, pages: &[&'static str], cx: &mut App) -> Panels {
        let mut panels = Panels::default();
        // One content with a tab in two panels is one there too.
        let mut made: Vec<Panel> = Vec::new();
        let all = self.all.iter().map(|panel| {
            // A panel has a content once.
            let mut has: Vec<(&str, &str)> = Vec::new();
            let parts = panel.parts.iter().map(|part| {
                let mut shown = part.shown;
                let tabs = part.tabs.iter().enumerate().filter(|(at, tab)| {
                    let is_new = !has.contains(&(&tab.page, &tab.name));
                    has.push((&tab.page, &tab.name));
                    // Those after one left out each move a place forward.
                    if !is_new && *at < part.shown {
                        shown -= 1;
                    }
                    is_new
                });
                let tabs = tabs.map(|(_, tab)| {
                    let content = tab.waiting(pages, cx);
                    let same = made.iter().find(|c| c.name == content.name).cloned();
                    let content = same.unwrap_or_else(|| {
                        made.push(content.clone());
                        content
                    });
                    (content, !tab.preview)
                });
                let tabs = tabs.collect::<Vec<_>>();
                (part.share, shown, tabs)
            });
            let parts = parts.collect::<Vec<_>>();
            // A part left with no tab does not come back either.
            let before = parts.iter().take(panel.last);
            let last = before.filter(|(_, _, tabs)| !tabs.is_empty()).count();
            (panel.name.clone(), last, parts)
        });
        panels.put_back(all.collect(), self.last, self.is_open);
        for (at, panel) in self.all.iter().enumerate() {
            let tabs = panel.parts.iter().flat_map(|part| &part.tabs);
            for tab in tabs.filter(|tab| tab.waits) {
                panels.put_back_news(at, &format!("{}/{}", tab.page, tab.name));
            }
        }
        panels
    }
}

impl KeptTab {
    fn of(content: &Panel, preview: bool, cx: &App) -> Option<Self> {
        let Kept {
            page,
            name,
            place,
            node,
        } = content.kept(cx)?;
        (!content.passing && content.on != SideOn::OwnPage).then(|| Self {
            page: page.unwrap_or_else(|| content.page.to_owned()),
            name,
            place,
            node: node.map(|node| node.0),
            label: content.label(cx).to_string(),
            preview,
            off_its_page: content.on == SideOn::OtherPages,
            waits: false,
        })
    }

    /// What its page opens it again by.
    pub fn kept(&self) -> Kept {
        Kept {
            page: Some(self.page.clone()),
            name: self.name.clone(),
            place: self.place.clone(),
            node: self.node.clone().map(NodeId),
        }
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
    /// Its node, on this device, has not answered; unnamed, the one the app
    /// is served by.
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

impl Waiting {
    /// It has not been shown yet, and its page left it at a place.
    pub(crate) fn has_a_place(&self) -> bool {
        self.state == Waits::Unseen && self.tab.place.is_some()
    }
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
        Some(self.tab.kept())
    }
}

impl Render for Waiting {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let words = match &self.state {
            Waits::Node(device) if device.is_empty() => "It opens when the node answers.".into(),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A file edited by hand can hold a content twice in a panel. It comes
    /// back once, and the tab and the part in front stay the ones they were.
    #[gpui::test]
    fn a_tab_left_out_moves_no_other_to_the_front(cx: &mut gpui::TestAppContext) {
        let tab = |name: &str| KeptTab {
            page: "files".into(),
            name: name.into(),
            ..KeptTab::default()
        };
        let part = |shown, names: &[&str]| KeptPart {
            share: 0.25,
            shown,
            tabs: names.iter().map(|name| tab(name)).collect(),
        };
        let panels = |last, parts| KeptPanels {
            is_open: true,
            all: vec![KeptPanel {
                name: "Panel".into(),
                last,
                parts,
            }],
            ..KeptPanels::default()
        };
        let twice = vec![
            part(0, &["a"]),
            part(0, &["a"]),
            part(1, &["a", "b", "c"]),
            part(0, &["d"]),
        ];
        let back = cx.update(|cx| {
            let back = panels(2, twice).put_back(&["files"], cx);
            KeptPanels::of(&back, cx).unwrap()
        });
        let panel = &back.all[0];
        let shown: Vec<(usize, usize)> =
            (panel.parts.iter().map(|p| (p.shown, p.tabs.len()))).collect();
        assert_eq!(shown, [(0, 1), (0, 2), (0, 1)]);
        assert_eq!(panel.last, 1);
    }
}
