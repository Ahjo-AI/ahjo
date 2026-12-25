//! The user's panels, each under a name of its own: one shows at a time in
//! the window's one column, and each keeps its tabs, its parts and their
//! heights as they were left. What is opened goes into the one shown, or
//! the one last shown while none is. The same thing may have a tab in two
//! of them: they share its view, so it is asked before it closes only as
//! the last of those tabs does ([`Panels::is_beside`]).

use crate::panel::{Named, Panel, PartId, Parts};

/// Names a panel for as long as it stands: two may have one name.
pub type PanelId = usize;

/// The first panel's name, until the user gives it another.
const FIRST: &str = "Panel";

/// A panel to put back: its name, the place of the part last used, and each
/// part's share, the place of the
/// tab it shows, and its tabs with whether each is kept.
pub(crate) type KeptAs<T> = (String, usize, Vec<(f32, usize, Vec<(T, bool)>)>);

pub struct NamedPanel<T = Panel> {
    id: PanelId,
    name: String,
    parts: Parts<T>,
}

impl<T> NamedPanel<T> {
    pub fn id(&self) -> PanelId {
        self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn parts(&self) -> &Parts<T> {
        &self.parts
    }
}

/// There is always one, so what is opened has a place.
pub struct Panels<T = Panel> {
    all: Vec<NamedPanel<T>>,
    /// The one shown, or last shown.
    at: usize,
    next: PanelId,
}

impl<T> Default for Panels<T> {
    fn default() -> Self {
        Self {
            all: vec![NamedPanel {
                id: 0,
                name: FIRST.into(),
                parts: Parts::default(),
            }],
            at: 0,
            next: 1,
        }
    }
}

impl<T: Named + Clone> Panels<T> {
    /// In the order of their names on the bar.
    pub fn all(&self) -> &[NamedPanel<T>] {
        &self.all
    }

    pub fn get(&self, id: PanelId) -> Option<&NamedPanel<T>> {
        self.all.iter().find(|p| p.id == id)
    }

    /// The panel shown, or last shown.
    pub fn current(&self) -> &NamedPanel<T> {
        &self.all[self.at]
    }

    pub fn parts(&self) -> &Parts<T> {
        &self.current().parts
    }

    pub fn parts_mut(&mut self) -> &mut Parts<T> {
        &mut self.all[self.at].parts
    }

    /// The panels as they were kept, `last` of them shown last: each its
    /// name and its parts (share, the place of the tab shown, the tabs with
    /// whether each is kept). None at all is the first one, empty.
    pub(crate) fn put_back(&mut self, all: Vec<KeptAs<T>>, last: usize, is_open: bool) {
        for (at, (name, last, parts)) in all.into_iter().enumerate() {
            if at > 0 {
                self.add();
            }
            let id = self.current().id;
            self.rename(id, &name);
            for (share, shown, tabs) in parts {
                self.parts_mut().put_back(share, shown, tabs);
            }
            self.parts_mut().use_at(last);
            self.parts_mut().even_out();
        }
        let last = self.all.get(last).or(self.all.first()).map(|p| p.id);
        if let Some(last) = last {
            self.go_to(last);
        }
        self.parts_mut().set_open(is_open);
    }

    /// Content `name` waited in the hidden panel at `at` when it was kept.
    pub(crate) fn put_back_news(&mut self, at: usize, name: &str) {
        if let Some(panel) = self.all.get_mut(at) {
            panel.parts.put_back_news(name);
        }
    }

    /// Whether one of them has part `part`.
    pub fn has_part(&self, part: PartId) -> bool {
        self.all.iter().any(|p| p.parts.part(part).is_some())
    }

    /// Whether another panel than `id` has a tab of content `name`.
    pub fn is_beside(&self, id: PanelId, name: &str) -> bool {
        let mut others = self.all.iter().filter(|p| p.id != id);
        others.any(|p| p.parts.holding(name).is_some())
    }

    /// Shows panel `id` in the place of the one shown. What is there for one
    /// act on another page is the window's, and stays.
    pub fn go_to(&mut self, id: PanelId) {
        let Some(to) = self.all.iter().position(|p| p.id == id) else {
            return;
        };
        if to != self.at {
            let passing = self.parts_mut().take_passing();
            self.parts_mut().set_open(false);
            self.at = to;
            self.parts_mut().put_passing(passing);
        }
        self.parts_mut().set_open(true);
    }

    /// Makes an empty panel after the others, under a name none has, and
    /// shows it.
    pub fn add(&mut self) -> PanelId {
        let id = self.next;
        self.next += 1;
        let is_free = |name: &String| self.all.iter().all(|p| p.name != *name);
        let name = (self.all.len() + 1..)
            .map(|n| format!("{FIRST} {n}"))
            .find(is_free)
            .unwrap_or_default();
        self.all.push(NamedPanel {
            id,
            name,
            parts: self.parts().beside(),
        });
        self.go_to(id);
        id
    }

    /// Gives panel `id` the name typed; nothing typed leaves the one it has.
    pub fn rename(&mut self, id: PanelId, name: &str) {
        let name = name.trim();
        if let Some(panel) = self.all.iter_mut().find(|p| p.id == id)
            && !name.is_empty()
        {
            panel.name = name.to_owned();
        }
    }

    /// Takes panel `id` away with its tabs. Of the one shown, the one before
    /// it is then the one last shown. The only one stays.
    pub fn remove(&mut self, id: PanelId) {
        let Some(at) = self.all.iter().position(|p| p.id == id) else {
            return;
        };
        if self.all.len() == 1 {
            return;
        }
        if at == self.at {
            let next = if at == 0 { 1 } else { at - 1 };
            self.go_to(self.all[next].id);
            self.parts_mut().set_open(false);
        }
        self.all.remove(at);
        if at < self.at {
            self.at -= 1;
        }
    }

    /// Gives the panel shown a tab of content `name` where only another has
    /// one: kept where one of them keeps it, as what was written on is.
    fn fetch(&mut self, name: &str, page: &str) {
        if self.parts().get(name).is_some() {
            return;
        }
        let found = self.all.iter().find_map(|p| p.parts.get(name)).cloned();
        if let Some(content) = found {
            let mut all = self.all.iter().map(|p| &p.parts);
            let is_kept = all.any(|p| p.get(name).is_some() && !p.is_preview(name));
            self.parts_mut().show_tab(content, is_kept, false, page);
        }
    }

    /// Brings content `name` forward in the panel shown.
    pub fn select(&mut self, name: &str, page: &str) {
        self.fetch(name, page);
        self.parts_mut().select(name);
    }

    /// [`Self::select`] for what is opened anew: in another part than the
    /// one it is opened from.
    pub fn bring(&mut self, name: &str, page: &str) {
        self.fetch(name, page);
        self.parts_mut().bring(name, page);
    }

    /// Moves the tab of `name` from the panel shown to panel `id`, where it
    /// is kept and in front.
    pub fn move_to(&mut self, name: &str, id: PanelId, page: &str) {
        let content = self.parts().get(name).cloned();
        let to = self.all.iter().position(|p| p.id == id);
        if let (Some(content), Some(to)) = (content, to.filter(|to| *to != self.at)) {
            let parts = &mut self.all[to].parts;
            parts.show_tab(content, true, false, page);
            parts.set_open(false);
            self.parts_mut().remove(name);
        }
    }

    /// Closes content `name` in every panel: its page has nothing to show.
    pub fn remove_content(&mut self, name: &str) {
        for panel in &mut self.all {
            panel.parts.remove(name);
        }
    }

    /// Keeps the tab of content `name`, wherever it has one: it was written
    /// on. Whether that changed any.
    pub fn keep(&mut self, name: &str) -> bool {
        let mut did = false;
        for panel in &mut self.all {
            did |= panel.parts.keep(name);
        }
        did
    }

    /// What is there for one act has one place: `name` comes into the panel
    /// shown, and waits in no other.
    pub(crate) fn has_one_place(&mut self, name: &str) {
        let at = self.at;
        let others = self.all.iter_mut().enumerate().filter(|(i, _)| *i != at);
        for (_, panel) in others {
            panel.parts.forget_held(name);
        }
    }

    /// Changes content `name` wherever it stands.
    pub fn change(&mut self, name: &str, mut change: impl FnMut(&mut T)) {
        for panel in &mut self.all {
            if let Some(content) = panel.parts.get_mut(name) {
                change(content);
            }
        }
    }

    /// Content `name` turned out to be the same thing as `to`: each tab of
    /// it gives way to one of `to`.
    pub fn give_way(&mut self, name: &str, to: &str) {
        let to = self.all.iter().find_map(|p| p.parts.get(to)).cloned();
        if let Some(to) = to {
            self.become_of(name, to);
        }
    }

    /// Each tab of content `name` is `to`'s, as it stands: nothing else
    /// shows or hides by it.
    pub fn become_of(&mut self, name: &str, to: T) {
        for panel in &mut self.all {
            panel.parts.give_way(name, to.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq)]
    struct Thing(&'static str, bool);

    impl Named for Thing {
        fn name(&self) -> &str {
            self.0
        }
        fn page(&self) -> &str {
            self.0
        }
        fn is_passing(&self) -> bool {
            self.1
        }
    }

    fn open(panels: &mut Panels<Thing>, name: &'static str) {
        panels.parts_mut().show(Thing(name, false), false, "");
    }

    fn tabs(panels: &Panels<Thing>) -> Vec<Vec<&'static str>> {
        let of = |p: &NamedPanel<Thing>| {
            let parts = p.parts.parts().iter();
            parts.flat_map(|p| p.tabs_on("").map(|c| c.0)).collect()
        };
        panels.all().iter().map(of).collect()
    }

    fn shown(panels: &Panels<Thing>) -> Vec<&str> {
        panels.parts().shown_on("").map(|c| c.0).collect()
    }

    #[test]
    fn what_one_panel_keeps_is_kept_in_the_next() {
        let mut panels = Panels::default();
        open(&mut panels, "written");
        panels.add();
        panels.bring("written", "");
        assert!(!panels.parts().is_preview("written"));
    }

    #[test]
    fn what_is_there_for_one_act_waits_in_one_panel() {
        let mut panels = Panels::default();
        let first = panels.current().id();
        panels.parts_mut().offer(Thing("file", false), "");
        panels.parts_mut().offer(Thing("send", true), "");
        panels.add();
        panels.has_one_place("send");
        panels.parts_mut().show(Thing("send", true), false, "");
        assert_eq!(shown(&panels), ["send"]);
        panels.parts_mut().remove("send");
        panels.go_to(first);
        assert!(!panels.parts().waits("send") && panels.parts().waits("file"));
    }

    #[test]
    fn each_panel_is_as_it_was_left() {
        let mut panels = Panels::default();
        open(&mut panels, "issue");
        open(&mut panels, "file");
        let first = panels.current().id();
        let part = panels.parts().holding("file").unwrap();
        let below = crate::panel::Beside::Below;
        panels.parts_mut().split("file", part, below, "");
        let review = panels.add();
        assert_eq!(panels.current().name(), "Panel 2");
        assert!(panels.parts().tabs_stand_open("") && shown(&panels).is_empty());
        open(&mut panels, "brain");
        let theirs = panels.parts().holding("brain").unwrap();
        assert!(theirs != part, "a part is one panel's alone");
        assert!(panels.has_part(part) && panels.has_part(theirs));
        panels.go_to(first);
        assert_eq!(shown(&panels), ["issue", "file"], "in two parts");
        // Hidden, the last shown takes what is opened.
        panels.go_to(review);
        panels.parts_mut().set_open(false);
        open(&mut panels, "plugin");
        assert_eq!(shown(&panels), ["plugin"]);
        assert_eq!(
            tabs(&panels),
            [vec!["issue", "file"], vec!["brain", "plugin"]]
        );
    }

    #[test]
    fn one_thing_in_two_panels_is_one_content_with_two_tabs() {
        let mut panels = Panels::default();
        panels
            .parts_mut()
            .show_tab(Thing("issue", false), false, false, "");
        let first = panels.current().id();
        let second = panels.add();
        panels.bring("issue", "");
        assert_eq!(tabs(&panels), [["issue"], ["issue"]]);
        assert!(panels.parts().is_preview("issue"), "merely clicked in both");
        assert!(panels.is_beside(first, "issue") && panels.is_beside(second, "issue"));
        // Closed here, the other keeps it; closed by its page, none does.
        panels.parts_mut().remove("issue");
        assert!(panels.is_beside(second, "issue"));
        assert!(!panels.is_beside(first, "issue"));
        panels.bring("issue", "");
        panels.remove_content("issue");
        assert_eq!(tabs(&panels), [[""; 0], [""; 0]]);
        // What turns out to be the same thing leaves one tab in each.
        open(&mut panels, "id");
        open(&mut panels, "issue");
        panels.go_to(first);
        open(&mut panels, "id");
        panels.give_way("id", "issue");
        assert_eq!(tabs(&panels), [["issue"], ["issue"]]);
        assert_eq!(shown(&panels), ["issue"]);
    }

    #[test]
    fn a_tab_moves_to_another_panel_and_a_panel_goes_with_its_tabs() {
        let mut panels = Panels::default();
        open(&mut panels, "issue");
        open(&mut panels, "file");
        let first = panels.current().id();
        let second = panels.add();
        panels.go_to(first);
        panels.move_to("file", second, "");
        assert_eq!(tabs(&panels), [["issue"], ["file"]]);
        assert_eq!(shown(&panels), ["issue"], "the one shown stays");
        // What is there for one act on another page stays in the window.
        panels.parts_mut().show(Thing("send", true), false, "");
        panels.go_to(second);
        assert_eq!(shown(&panels), ["file", "send"]);
        panels.rename(second, "  Review ");
        panels.rename(second, "  ");
        assert_eq!(panels.current().name(), "Review");
        // Its place is the one before it, hidden; the last one stays.
        panels.remove(second);
        assert_eq!(panels.current().id(), first);
        assert_eq!(shown(&panels), ["send"]);
        panels.remove(first);
        assert_eq!(tabs(&panels), [["issue"]]);
        // Names already there are not given again.
        panels.add();
        panels.add();
        let names: Vec<_> = panels.all().iter().map(NamedPanel::name).collect();
        assert_eq!(names, ["Panel", "Panel 2", "Panel 3"]);
    }
}
