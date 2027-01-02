//! Files in the window's panel: the list in a tab of its own, and every
//! file opened from it, or from another page, in one of its own. A file's
//! tab is a Files of one file, as the second group of tabs is; the page
//! that lends the list makes these and finds the one a file has.
use super::{FilesPage, Pick, paths};
use crate::open::{Question, Show};
use crate::store::{drafts, tabs::Key};
use ahjo_app_kit::Host;
use ahjo_app_kit::panel::Kept;
use ahjo_core::NodeId;
use ahjo_files_contract::commands::{FileList, ListContent};
use gpui::{App, AppContext, Context, Entity, Focusable, SharedString, WeakEntity, Window};

/// A file to open in the panel; merely clicked, unless said otherwise.
#[derive(Clone, Default)]
pub(crate) struct ToOpen {
    pub node: String,
    pub path: String,
    /// Its tab is kept: the next one clicked does not take it.
    pub keep: bool,
    /// A line, and a column on it, from 1.
    pub line: Option<usize>,
    pub column: Option<usize>,
    /// The keyboard goes to it.
    pub focus: bool,
    /// It comes back after a restart: a picture does not take the keyboard,
    /// nor a web page the browser.
    pub unasked: bool,
    /// A new file, to be written.
    pub edit: bool,
}

/// The name in the panel of the file at `path` on `node`.
fn content(node: &str, path: &str) -> String {
    format!("file/{node}/{path}")
}

/// The file whose [`content`] is called `name`.
fn file_of(name: &str) -> Option<Key> {
    let (node, path) = name.strip_prefix("file/")?.split_once('/')?;
    Some((node.to_owned(), path.to_owned()))
}

/// What a file's tab asks of the list it goes with.
pub(crate) type InList = Box<dyn FnOnce(&mut FilesPage, &mut Window, &mut Context<FilesPage>)>;

/// A file's tab in the panel.
pub(crate) struct PanelTab {
    /// Its content's name in the panel.
    name: String,
    /// What tells it from another open file of its name: the folders before
    /// it, or its device after it.
    beside: Option<SharedString>,
}

impl FilesPage {
    /// This is the panel's list, or a tab of another file than `key`: what
    /// it opens goes to a tab of its own.
    pub(super) fn opens_apart(&self, key: &Key) -> bool {
        let is_shown = |o: &super::Opened| o.key() == *key;
        match &self.panel_tab {
            Some(_) => self.opened.as_ref().is_some_and(|o| !is_shown(o)),
            None => self.is_panel,
        }
    }

    /// Opens a file from the panel's list or a file's tab: the page finds
    /// or makes its tab, once this view is done.
    pub(super) fn open_apart(&mut self, to: ToOpen, window: &mut Window, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.clone() else {
            return;
        };
        // The find it was picked in is done with.
        if std::mem::take(&mut self.palette) {
            self.clear_find(cx);
        }
        let to = ToOpen { focus: true, ..to };
        window.defer(cx, move |window, cx| {
            let _ = owner.update(cx, |page, cx| page.open_panel_tab(to, window, cx));
        });
    }

    /// The page's: the files open in the panel.
    pub fn panel_tabs(&self) -> Vec<Entity<FilesPage>> {
        self.file_tabs.iter().filter_map(|t| t.upgrade()).collect()
    }

    /// The page's: shows a file in the tab it has in the panel, or in one
    /// of its own.
    pub(super) fn open_panel_tab(
        &mut self,
        mut to: ToOpen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        to.path = self.written_whole(&to.node, to.path, cx);
        // What a restart brings back has to stand in its tab at once.
        if to.path.starts_with("~/") && !to.unasked {
            return self.open_once_placed(to, window, cx);
        }
        self.show_panel_tab(to, window, cx);
    }

    /// Opens a file written `~/…` whose node has not said where its home is:
    /// by the path the node gives its folder, so it has one tab however it
    /// was named; as written when the node does not list that folder.
    fn open_once_placed(&mut self, mut to: ToOpen, window: &mut Window, cx: &mut Context<Self>) {
        let folder = FileList {
            path: Some(paths::parent(&to.path)),
            limit: Some(1),
            ..FileList::default()
        };
        let answer = self.host.call(NodeId(to.node.clone()), folder, cx);
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await.map(|a| a.content);
            let _ = this.update_in(cx, |p, window, cx| {
                if let Ok(ListContent::Folder(folder)) = answer {
                    to.path = paths::join(&folder.path, paths::base_name(&to.path));
                }
                p.show_panel_tab(to, window, cx);
            });
        })
        .detach();
    }

    /// Shows a file, its path written whole, in the tab it has or a new one.
    fn show_panel_tab(&mut self, to: ToOpen, window: &mut Window, cx: &mut Context<Self>) {
        self.file_tabs.retain(|t| t.upgrade().is_some());
        let key: Key = (to.node.clone(), to.path.clone());
        let mut open = self.panel_tabs().into_iter();
        let host = self.host.clone();
        let has_it = |t: &Entity<FilesPage>| {
            let shown = t.read(cx).opened.as_ref();
            shown.is_some_and(|o| o.key() == key)
        };
        let view = match open.find(has_it) {
            Some(view) => {
                let name = view.read(cx).panel_name();
                host.bring_panel(&name, cx);
                if to.keep {
                    host.keep_panel(&name, cx);
                }
                view
            }
            None => self.make_panel_tab(&to, window, cx),
        };
        view.update(cx, |p, cx| {
            p.unasked = to.unasked;
            p.open_at((to.node, to.path), to.line, to.column, window, cx);
            p.unasked = false;
            p.edit_due = to.edit;
            p.watch(window, cx);
        });
        if to.focus {
            // A picture's arrows go to the next one; a file opened to stay
            // has the keyboard in its text.
            let is_picture = crate::store::kinds::browsable(&key.1);
            view.update(cx, |p, cx| match (is_picture, to.keep && !to.edit) {
                (true, _) => window.focus(&p.media_focus, cx),
                (false, true) => p.focus_file(window, cx),
                (false, false) => window.focus(&p.keyboard(cx), cx),
            });
        }
        self.tell_panel_tabs_apart(cx);
    }

    /// A path written `~/…` as the list has it; as it is while home is no
    /// root known here.
    fn written_whole(&self, node: &str, path: String, cx: &App) -> String {
        let Some(rest) = path.strip_prefix("~/") else {
            return path;
        };
        let list = self.panel.as_ref().map(|p| &p.read(cx).tree);
        let mut trees = list.into_iter().chain([&self.tree]);
        let home = trees
            .by_ref()
            .filter(|t| t.node == node)
            .find_map(|t| t.roots.iter().find(|r| r.name == "~"));
        home.map_or_else(|| path.clone(), |home| paths::join(&home.path, rest))
    }

    fn make_panel_tab(
        &mut self,
        to: &ToOpen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<FilesPage> {
        // A tab whose file was renamed keeps the name it was opened by.
        let mut name = content(&to.node, &to.path);
        while self
            .panel_tabs()
            .iter()
            .any(|t| t.read(cx).panel_name() == name)
        {
            name.push('+');
        }
        let host = self.host.clone();
        let owner = self.me.clone();
        // The folders read already: a picture's neighbours are at hand.
        let tree = self.panel.as_ref().map(|p| p.read(cx).tree.clone());
        let tab = PanelTab {
            name: name.clone(),
            beside: None,
        };
        let view = cx.new(|cx| {
            let mut p = FilesPage::new(host, window, cx);
            p.is_panel = true;
            p.panel_tab = Some(tab);
            p.owner = Some(owner);
            p.restored = true;
            p.tree = tree.unwrap_or_default();
            p.tree.choose_node(&to.node);
            p.start(cx);
            p
        });
        self.file_tabs.push(view.downgrade());
        cx.observe_release_in(&view, window, |page, view, window, cx| {
            // The window keeps a decoded picture until told.
            for picture in view.drawn.drain(..) {
                let _ = window.drop_image(picture);
            }
            page.tell_panel_tabs_apart(cx);
        })
        .detach();
        let content = ahjo_app_kit::panel::Panel::new(&name, view.clone()).preview(!to.keep);
        self.host.show_panel(content, cx);
        view
    }

    /// By what it opens again after a restart: its file where that is now.
    pub(crate) fn panel_kept(&self) -> Option<Kept> {
        if self.panel_tab.is_none() {
            let picked = match &self.pick {
                Some(Pick::Node(path)) if self.tree.open.contains(path) => path,
                _ => "",
            };
            let node = self.tree.node.clone();
            let list = Kept::new(super::PANEL).at(Some(picked.to_owned()));
            return Some(list.on(ahjo_core::NodeId(node)));
        }
        let file = self.opened.as_ref()?;
        let node = ahjo_core::NodeId(file.node.clone());
        Some(Kept::new(content(&file.node, &file.path)).on(node))
    }

    /// The page's: opens the list, or the file, that was `content`.
    pub(super) fn reopen_panel(
        &mut self,
        content: &Kept,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((node, path)) = file_of(&content.name) {
            let to = ToOpen {
                node,
                path,
                unasked: true,
                ..Default::default()
            };
            return self.open_panel_tab(to, window, cx);
        }
        if let Some(panel) = self.panel.clone() {
            panel.update(cx, |p, cx| {
                // Its key may have shown it at the session's folder already.
                if let Some(node) = content.node.as_ref().filter(|_| p.pick.is_none()) {
                    p.on_node(node.as_str(), cx);
                    let folder = content.place.clone().filter(|f| !f.is_empty());
                    if let Some(folder) = folder {
                        p.show_folder((node.0.clone(), folder), cx);
                    }
                }
                p.refresh_recent(cx);
                p.watch(window, cx);
            });
            self.show_panel(cx);
        }
    }

    /// Its name in the panel: the list's, or its file's tab's.
    pub(super) fn panel_name(&self) -> String {
        let tab = self.panel_tab.as_ref().map(|t| t.name.clone());
        tab.unwrap_or_else(|| super::PANEL.to_owned())
    }

    /// Open files of one name say what tells them apart, also from those
    /// that wait to be shown since a restart.
    pub(super) fn tell_panel_tabs_apart(&self, cx: &mut Context<Self>) {
        let open = self.panel_tabs();
        let keys: Vec<Option<Key>> = open
            .iter()
            .map(|t| t.read(cx).opened.as_ref().map(|o| o.key()))
            .collect();
        let waiting = self.host.waiting_panels(cx);
        let waiting: Vec<Key> = waiting.iter().filter_map(|name| file_of(name)).collect();
        for (at, view) in open.iter().enumerate() {
            let Some(key) = &keys[at] else {
                continue;
            };
            let others = keys.iter().enumerate().filter(|(n, _)| *n != at);
            let others = others.filter_map(|(_, k)| k.as_ref());
            let others: Vec<&Key> = others.chain(waiting.iter().filter(|k| *k != key)).collect();
            let beside = told_apart(key, &others, |node| device(&self.host, node, cx));
            view.update(cx, |p, cx| {
                if let Some(tab) = &mut p.panel_tab
                    && tab.beside != beside
                {
                    tab.beside = beside;
                    cx.notify();
                }
            });
        }
    }

    /// What its tab is called.
    pub(crate) fn panel_label(&self) -> SharedString {
        let Some(tab) = &self.panel_tab else {
            return "Files".into();
        };
        match (&tab.beside, &self.opened) {
            (Some(beside), _) => beside.clone(),
            (None, Some(file)) => file.name.clone().into(),
            (None, None) => "File".into(),
        }
    }

    /// What was at or under `from` on `node` is at `to` now: the file shown,
    /// the tabs and the edits follow it.
    pub(super) fn moved(&mut self, node: &str, from: &str, to: &str, cx: &mut Context<Self>) {
        drafts::move_drafts(&mut self.drafts, node, from, to);
        self.spots_moved(node, from, to);
        for k in self.tabs_under(node, from) {
            let now: Key = (node.to_owned(), drafts::moved(&k.1, from, to));
            // One not shown is read again by its new name, unless a save on
            // its way has yet to tell it the version it has.
            let kept = self.tab_kept.remove(&k);
            if let Some(mut kept) = kept.filter(|k| k.opened().saving.is_some()) {
                kept.opened_mut().go_to(now.1.clone());
                self.tab_kept.insert(now.clone(), kept);
            }
            self.tabs.moved(&k, now);
        }
        if let Some(opened) = self
            .opened
            .as_mut()
            .filter(|o| o.node == node && paths::inside(from, &o.path))
        {
            opened.go_to(drafts::moved(&opened.path, from, to));
            // A read on its way answers for the old name.
            if matches!(opened.show, Show::Reading) || opened.see_due.is_some() {
                let path = opened.path.clone();
                self.read(node.to_owned(), path, true, cx);
            }
        }
        if self.tree.node == node && self.tree.open.remove(from) {
            self.tree.open.insert(to.to_owned());
        }
        cx.notify();
    }

    /// What was at or under `path` on `node` is deleted, its edits with it.
    pub(super) fn gone(&mut self, node: &str, path: &str, cx: &mut Context<Self>) {
        for k in self.tabs_under(node, path) {
            self.drafts.remove(&k);
            self.close_now(k, cx);
        }
        let is_gone = |o: &super::Opened| o.node == node && paths::inside(path, &o.path);
        if self.opened.as_ref().is_some_and(is_gone) {
            self.opened = None;
        }
        if self.tree.node == node {
            self.tree.open.remove(path);
        }
        cx.notify();
    }

    /// [`Self::gone`], as another view did it: one with unsaved edits there
    /// keeps them, and says the file is gone from disk.
    pub(super) fn gone_elsewhere(&mut self, node: &str, path: &str, cx: &mut Context<Self>) {
        let is_under = |k: &Key| k.0 == node && paths::inside(path, &k.1);
        if !self.drafts.keys().any(is_under) {
            self.gone(node, path, cx);
        }
    }

    fn tabs_under(&self, node: &str, path: &str) -> Vec<Key> {
        let open = self.tabs.open.iter().map(|t| t.key.clone());
        open.filter(|k| k.0 == node && paths::inside(path, &k.1))
            .collect()
    }

    /// Tells the other views of what this one did to a file on disk: the
    /// panel's files and, from the panel, the page.
    pub(super) fn tell_others(
        &self,
        tell: impl Fn(&mut FilesPage, &mut Context<FilesPage>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let me = self.me.clone();
        let owner = self.owner.clone().or_else(|| self.split_of.clone());
        let page = owner.unwrap_or_else(|| me.clone());
        cx.defer(move |cx: &mut App| {
            let Some(page) = page.upgrade() else {
                return;
            };
            let (split, panel, tabs) = {
                let p = page.read(cx);
                (p.split.clone(), p.panel.clone(), p.panel_tabs())
            };
            let views = [Some(page.clone()), split, panel].into_iter().flatten();
            for view in views.chain(tabs) {
                if view.downgrade() != me {
                    view.update(cx, |p, cx| {
                        tell(p, cx);
                        p.keep(cx);
                    });
                }
            }
            page.update(cx, |p, cx| p.tell_panel_tabs_apart(cx));
        });
    }

    /// A file's tab with unsaved changes asks before it closes.
    pub(crate) fn may_close_panel_tab(&mut self, cx: &mut Context<Self>) -> bool {
        let drafts = &self.drafts;
        let unsaved = self.opened.as_mut();
        let Some(o) = unsaved.filter(|o| drafts.contains_key(&o.key())) else {
            return true;
        };
        o.asks = Some(Question::Close);
        cx.notify();
        false
    }

    /// What waited until this was drawn.
    pub(crate) fn do_what_waited(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The list went to another node under a name being given: its field
        // is gone, and the keyboard goes on in the list.
        if self.naming.is_none()
            && (self.name_field.read(cx).is_focused(window)
                || self.name_edit.focus_handle(cx).is_focused(window))
        {
            window.focus(&self.focus, cx);
        }
        // A file's tab was given a folder: the list shows it, and the tab,
        // which has no file, closes.
        if let Some(folder) = self.folder_due.take() {
            let (host, name) = (self.host.clone(), self.panel_name());
            let has_keys = host.panel_has_keys(&name, window, cx);
            let node = folder.0.clone();
            let show: InList = Box::new(move |p, _, cx| p.show_folder(folder, cx));
            self.list_does(node, show, has_keys, window, cx);
            window.defer(cx, move |_, cx| host.close_panel(&name, cx));
        }
        if !self.tree.roots.is_empty()
            && let Some((node, act)) = self.list_due.take()
            && node == self.tree.node
        {
            cx.defer_in(window, |p, window, cx| act(p, window, cx));
        }
        if std::mem::take(&mut self.link_due) {
            cx.defer_in(window, |p, _, cx| {
                p.start(cx);
                let failed = p.opened.as_ref();
                if let Some(o) = failed.filter(|o| matches!(o.show, Show::Failed(_))) {
                    let (node, path) = o.key();
                    p.read(node, path, false, cx);
                }
            });
        }
    }

    /// Shows a folder in the list a file's tab goes with.
    pub(super) fn show_in_list(&self, folder: Key, window: &mut Window, cx: &mut Context<Self>) {
        let node = folder.0.clone();
        self.in_list(node, move |p, _, cx| p.show_folder(folder, cx), window, cx);
    }

    /// Does `act` on `node` in the list a file's tab goes with, shown and with the
    /// keyboard: the panel's, or the page's while that is what shows.
    pub(super) fn in_list(
        &self,
        node: String,
        act: impl FnOnce(&mut FilesPage, &mut Window, &mut Context<FilesPage>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.list_does(node, Box::new(act), true, window, cx);
    }

    fn list_does(
        &self,
        node: String,
        act: InList,
        takes_keys: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let owner = self.owner.clone();
        window.defer(cx, move |window, cx| {
            let Some(owner) = owner.as_ref().and_then(WeakEntity::upgrade) else {
                return;
            };
            owner.update(cx, |page, cx| {
                let is_page = page.host.shown_page(cx) == Some(<Self as ahjo_app_kit::Page>::ID);
                if is_page {
                    page.list_act(&node, act, takes_keys, window, cx);
                } else if let Some(list) = page.panel.clone() {
                    page.show_panel(cx);
                    list.update(cx, |p, cx| {
                        p.list_act(&node, act, takes_keys, window, cx);
                        p.watch(window, cx);
                    });
                }
            });
        });
    }

    /// The list's: does `act` on `node`, once its roots are known.
    pub(super) fn list_act(
        &mut self,
        node: &str,
        act: InList,
        takes_keys: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.on_node(node, cx);
        if takes_keys {
            window.focus(&self.focus, cx);
        }
        if self.tree.roots.is_empty() {
            self.list_due = Some((node.to_owned(), act));
        } else {
            act(self, window, cx);
        }
    }
}

fn device(host: &Host, node: &str, cx: &App) -> String {
    host.node_name(node, cx)
}

/// What tells the file `key` from those of its name in `others`: as many of
/// its folders as that takes, or its device when another has its very path.
fn told_apart(key: &Key, others: &[&Key], device: impl Fn(&str) -> String) -> Option<SharedString> {
    let name = paths::base_name(&key.1);
    let twins: Vec<&&Key> = others
        .iter()
        .filter(|k| paths::base_name(&k.1) == name)
        .collect();
    if twins.is_empty() {
        return None;
    }
    if twins.iter().any(|k| k.1 == key.1) {
        return Some(format!("{name} on {}", device(&key.0)).into());
    }
    let is_shared = |end: &str| twins.iter().any(|k| k.1.ends_with(&format!("/{end}")));
    let mut end = name.to_owned();
    let mut folder = paths::parent(&key.1);
    while is_shared(&end) && folder != "/" {
        let part = paths::base_name(&folder);
        end = format!("{part}/{end}");
        folder = paths::parent(&folder);
    }
    Some(end.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_of_one_name_say_the_folders_or_the_device_that_differ() {
        let at = |node: &str, path: &str| -> Key { (node.into(), path.into()) };
        let say = |key: &Key, others: &[&Key]| {
            told_apart(key, others, |n| format!("the {n}")).map(|s| s.to_string())
        };
        let a = at("desk", "/srv/a/src/main.rs");
        let b = at("desk", "/srv/b/src/main.rs");
        let c = at("laptop", "/srv/a/src/main.rs");
        assert_eq!(say(&a, &[&at("desk", "/srv/a/lib.rs")]), None);
        assert_eq!(say(&a, &[&b]).as_deref(), Some("a/src/main.rs"));
        assert_eq!(say(&b, &[&a]).as_deref(), Some("b/src/main.rs"));
        assert_eq!(say(&a, &[&c]).as_deref(), Some("main.rs on the desk"));
        let top = at("desk", "/main.rs");
        assert_eq!(say(&top, &[&a]).as_deref(), Some("main.rs"));
        assert_eq!(say(&a, &[&top]).as_deref(), Some("src/main.rs"));
    }
}
