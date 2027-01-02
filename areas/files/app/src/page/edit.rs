//! An unsaved edit from its first letter to its end: what is asked about it,
//! its save and what the answer does, discarding it, and closing the panel
//! over it.
use super::*;
use crate::open::{After, Question};

impl FilesPage {
    /// Esc and Ctrl+Shift+I in the panel: it hides, with unsaved edits kept
    /// in its tab.
    pub fn hide_panel(&mut self, cx: &mut Context<Self>) {
        self.host.put_panel_away(cx);
    }

    pub(super) fn changed(&mut self, cx: &mut Context<Self>) {
        let Some(o) = self.opened.as_ref() else {
            return;
        };
        let text = self.code.read(cx).text().to_owned();
        let key = o.key();
        self.tabs.keep(&key);
        if self.panel_tab.is_some() {
            self.host.keep_panel(&self.panel_name(), cx);
        }
        self.symbols = store::symbols::of(&o.name, &text);
        if self.infile.is_some() {
            self.refind(false, cx);
        }
        let rebased = self.opened.as_mut().is_some_and(|o| o.follow(&text));
        let Some(o) = self.opened.as_ref() else {
            return;
        };
        // While a save is on its way the text it began from is not what the
        // file will hold, so going back to it is an edit too.
        if text != o.saved || o.saving.is_some() {
            match self.drafts.get_mut(&key) {
                Some(d) if d.base == o.base && !rebased => d.text = text,
                _ => {
                    let (base, from) = (o.base.clone(), o.saved.clone());
                    self.drafts.insert(key, Draft { text, base, from });
                }
            }
            self.rework(cx);
        } else {
            self.drafts.remove(&o.key());
            self.drop_answered();
        }
        cx.notify()
    }

    /// A question about unsaved edits goes once there are none.
    pub(super) fn drop_answered(&mut self) {
        let drafts = &self.drafts;
        let kept = self.tab_kept.values_mut().map(|k| k.opened_mut());
        for o in self.opened.iter_mut().chain(kept) {
            if !drafts.contains_key(&o.key()) {
                o.asks = None;
            }
        }
    }
    /// Puts `question` away if the file shown is asked it; whether it was.
    pub(super) fn take_question(&mut self, question: Question) -> bool {
        let asks = self.opened.as_mut().map(|o| &mut o.asks);
        asks.is_some_and(|q| q.take_if(|q| *q == question).is_some())
    }

    pub fn edit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(o) = self.opened.as_mut().filter(|o| o.editable()) {
            o.editing = true;
            o.diff_open = false;
            self.code.update(cx, |c, cx| c.edit(true, w, cx));
        }
        self.apply_marks(cx);
        cx.notify()
    }

    pub(crate) fn finish_edit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        // Esc on a question is its safe answer, also about a file opened
        // again with its edit and not being edited.
        if self
            .opened
            .as_ref()
            .is_some_and(|o| o.asks == Some(Question::Conflict))
        {
            self.cancel_conflict(w, cx);
            return;
        }
        if self.asked_to_close().is_some() {
            self.close_cancel(cx);
            return;
        }
        if self.opened.as_ref().is_some_and(|o| !o.editing) {
            if self.naming_shown() {
                self.stop_naming(w, cx);
            } else if self.is_panel {
                self.hide_panel(cx);
            } else {
                w.focus(&self.focus, cx);
            }
            cx.notify();
            return;
        }
        let dirty = self
            .opened
            .as_ref()
            .is_some_and(|o| self.drafts.contains_key(&o.key()));
        match self.opened.as_mut() {
            Some(o) if o.asks == Some(Question::Discard) => self.keep_editing(w, cx),
            Some(o) if dirty => match o.saving.as_mut() {
                // The edit is on its way to disk: nothing to ask about yet.
                Some(after) if matches!(after, After::Nothing | After::Discarded) => {
                    *after = After::StopEditing(w.window_handle())
                }
                Some(_) => {}
                None => o.asks = Some(Question::Discard),
            },
            _ => self.stop_editing(w, cx),
        }
        cx.notify()
    }
    fn stop_editing(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(o) = self.opened.as_mut() {
            o.editing = false;
            self.code.update(cx, |c, cx| c.edit(false, w, cx));
            self.apply_marks(cx);
        }
        cx.notify()
    }

    pub fn keep_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.take_question(Question::Discard) {
            Code::focus(&self.code, window, cx);
        }
        cx.notify();
    }

    pub fn save(&mut self, cx: &mut Context<Self>) {
        self.write(open::Write::Save, cx);
    }

    pub fn cancel_conflict(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.take_question(Question::Conflict) {
            if let Some(o) = self.opened.as_mut() {
                o.seeing = None;
                o.see_due = None;
            }
            Code::focus(&self.code, window, cx)
        }
        cx.notify();
    }

    /// Writes as chosen at the question; the keyboard goes back to the text
    /// the button took it from.
    pub(crate) fn settle_conflict(
        &mut self,
        mode: open::Write,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        Code::focus(&self.code, window, cx);
        self.write(mode, cx);
    }

    pub fn write(&mut self, mode: open::Write, cx: &mut Context<Self>) {
        if let Some(key) = self.opened.as_ref().map(|o| o.key()) {
            self.write_file(&key, mode, After::Nothing, cx);
        }
    }

    /// Writes the open file `key`, shown or in its tab, then does `after`.
    fn write_file(
        &mut self,
        key: &store::tabs::Key,
        mode: open::Write,
        after: After,
        cx: &mut Context<Self>,
    ) {
        // The text shown is the file's own once it is read whole; before,
        // or when it is not shown, its edit is in its draft alone.
        let shown = self.opened.as_ref().filter(|o| o.key() == *key);
        let (sent, base) = if let Some(o) = shown.filter(|o| o.whole()) {
            (self.code.read(cx).text().to_owned(), o.base.clone())
        } else if let Some(d) = self.drafts.get(key) {
            (d.text.clone(), d.base.clone())
        } else {
            return;
        };
        // What is asked about the edit stays asked: nothing was saved.
        if let Some(offline) = self.offline(&key.0, cx) {
            let name = paths::base_name(&key.1);
            self.fail(
                format!("{name} was not saved: {offline}. Your edit is kept here."),
                cx,
            );
            return;
        }
        let Some(opened) = self.file_mut(key).filter(|o| o.saving.is_none()) else {
            return;
        };
        opened.saving = Some(after);
        // A save answers what was asked about the unsaved edit.
        opened.asks = None;
        opened.seeing = None;
        opened.see_due = None;
        // Over what the user was shown, and only that.
        let seen = opened.theirs.as_ref().map(|t| t.version.clone());
        let node = opened.node.clone();
        let id = opened.open_id;
        let path = opened.path.clone();
        let name = opened.name.clone();
        let folder = paths::parent(&path);
        let taken: Vec<String> = self
            .tree
            .listings
            .get(&folder)
            .map(|l| l.iter().map(|e| e.name.clone()).collect())
            .unwrap_or_default();
        let (target, ordinal) = if mode == open::Write::Copy {
            let mut n = self.copy_ordinal;
            while taken.contains(&open::copy_name(&name, n)) {
                n += 1;
            }
            (paths::join(&folder, &open::copy_name(&name, n)), n)
        } else {
            (path.clone(), 0)
        };
        let (method, uri, success) = match mode {
            open::Write::Save => (
                "PUT",
                format!("{}&base={}", bytes_uri(&target), enc(&base)),
                204,
            ),
            open::Write::Overwrite => (
                "PUT",
                match seen {
                    Some(seen) => format!("{}&base={}", bytes_uri(&target), enc(&seen)),
                    None => bytes_uri(&target),
                },
                204,
            ),
            open::Write::Copy | open::Write::Restore => ("POST", bytes_uri(&target), 201),
        };
        let mut request = Request::new(method, NodeId(node.clone()), uri);
        request.body = Some(("application/octet-stream".into(), sent.as_bytes().to_vec()));
        self.request(
            request,
            move |p, status, body, cx| {
                // By the name it has now: it may have been renamed since.
                let (_, now) = p.key_now(id, (node.clone(), path.clone()));
                let is_renamed = now != path;
                let (path, folder) = (now.clone(), paths::parent(&now));
                let target = match mode {
                    open::Write::Copy => paths::join(&folder, paths::base_name(&target)),
                    _ => now,
                };
                let key = (node.clone(), path.clone());
                // The answer belongs to the file it was sent for, shown or not.
                let here = p.opened.as_ref().is_some_and(|o| o.key() == key);
                if status != success {
                    let mut after = After::Nothing;
                    if let Some(o) = p.file_mut(&key) {
                        after = o.saving.take().unwrap_or(after);
                        let saved = o.whole().then(|| o.saved.clone());
                        // Back at the text the file still has, unless the
                        // file is gone: then no file has it. An edit
                        // discarded is not wanted there either.
                        let is_gone = mode == open::Write::Restore
                            && status != 409
                            && after != After::Discarded;
                        if !is_gone
                            && p.drafts
                                .get(&key)
                                .is_some_and(|d| Some(&d.text) == saved.as_ref())
                        {
                            p.drafts.remove(&key);
                            p.drop_answered();
                        }
                    }
                    let conflict = status == 412 || (status == 409 && mode == open::Write::Restore);
                    let is_edited = p.drafts.contains_key(&key);
                    if is_renamed && is_edited && matches!(status, 404 | 412) {
                        // Nothing had the old name any more.
                        p.write_file(&key, mode, after, cx);
                    } else if status == 404 && mode == open::Write::Restore && is_edited {
                        // Its folder went too.
                        p.restore_with_folder(key, after, cx);
                    } else if !here {
                        p.not_saved_away(&key, status, &body, cx);
                    } else if conflict && !is_edited {
                        // No edit, or it was discarded meanwhile: theirs
                        // shows.
                        p.read(node, path, true, cx);
                    } else if conflict {
                        p.ask_conflict(sent, cx);
                    } else if after == After::Discarded && !is_edited {
                        // Nothing is left to save, or to say of it.
                    } else if status == 409 && mode == open::Write::Copy {
                        p.copy_ordinal = ordinal + 1;
                        // The same save under another name.
                        p.write_file(&key, mode, after, cx);
                    } else {
                        p.fail(message(status, &body), cx)
                    }
                    cx.notify();
                    return;
                }
                p.host
                    .toast(&format!("Saved {}", paths::base_name(&target)), cx);
                // A page from its folder shows what was saved when it next
                // shows (ADR 0006).
                if p.served.serves(&node, &target) {
                    p.web.reload();
                }
                let new_key = (node.clone(), target.clone());
                let mut after = After::Nothing;
                // What was typed since is in the draft, whatever is shown.
                let typed = p.drafts.remove(&key);
                // A Save both undone or redone since begins from something
                // else than what was saved over: it stays so, and asks. An
                // equal version is the same text, so nothing is missed.
                let undone = typed.clone().filter(|d| d.base != base);
                if let Some(d) = &undone {
                    p.drafts.insert(new_key.clone(), d.clone());
                } else if let Some(d) = typed.and_then(|d| open::acknowledged(&d.text, &sent)) {
                    p.drafts.insert(new_key.clone(), d);
                }
                // A read asked for before now may not know of this write.
                p.asked += 1;
                if here {
                    let o = p.opened.as_mut().unwrap();
                    o.heard = p.asked;
                    after = o.saving.unwrap_or(after);
                    o.wrote(&target, &sent, &base);
                    if let Some(d) = &undone {
                        o.unjoined(d);
                    }
                    let (pretty, whole, editing) = (o.pretty.clone(), o.whole(), o.editing);
                    let saved = o.saved.clone();
                    p.pretty_code.update(cx, |code, cx| {
                        code.reload(pretty.as_deref().unwrap_or(&saved), cx)
                    });
                    if !whole {
                        p.read(node.clone(), target.clone(), false, cx);
                    } else if !p.drafts.contains_key(&new_key) {
                        let shown = p.code.read(cx).text().to_owned();
                        let differs = open::acknowledged(&shown, &sent);
                        if let Some(d) = differs.filter(|_| editing) {
                            // Being typed: a letter still composed is not
                            // told of until it is whole.
                            p.drafts.insert(new_key.clone(), d);
                        } else if shown != sent {
                            // Opened again, and read, before this save landed.
                            p.symbols = store::symbols::of(paths::base_name(&target), &sent);
                            p.code.update(cx, |code, cx| code.reload(&sent, cx));
                            if p.infile.is_some() {
                                p.refind(false, cx);
                            }
                        }
                    }
                } else {
                    // Saved while another file is shown: its tab learns the
                    // new version too, so it is not in conflict with this
                    // write when it comes back.
                    if let Some(mut kept) = p.tab_kept.remove(&key) {
                        after = kept.opened_mut().saving.unwrap_or(after);
                        kept.opened_mut().heard = p.asked;
                        kept.opened_mut().wrote(&target, &sent, &base);
                        if let Some(d) = &undone {
                            kept.opened_mut().unjoined(d);
                        }
                        p.tab_kept.insert(new_key.clone(), kept);
                    }
                }
                p.tabs.moved(&key, new_key.clone());
                if target != path {
                    p.tell_others(|_, _| {}, cx);
                }
                // Asked while the save was on its way: about what was typed
                // since, if anything was.
                p.drop_answered();
                if p.drafts.contains_key(&new_key) {
                    // Saved to be closed, with more to save by now: that
                    // first.
                    if let After::CloseTab(_) = after {
                        p.write_file(&new_key, open::Write::Save, after, cx);
                    }
                    after = After::Nothing;
                }
                // Our own write is not a change to show.
                p.seen.remove(&target);
                p.seen.remove(&folder);
                p.refresh_status(cx);
                if let After::StopEditing(_) = after
                    && let Some(kept) = p.tab_kept.get_mut(&new_key)
                    && !here
                {
                    kept.opened_mut().editing = false;
                } else if let After::StopEditing(window) = after
                    && here
                {
                    let page = cx.entity();
                    cx.defer(move |cx| {
                        let _ = window.update(cx, |_, w, cx| {
                            page.update(cx, |p, cx| p.stop_editing(w, cx));
                        });
                    });
                } else if let After::CloseTab(window) = after {
                    p.close_now(new_key, cx);
                    // The next tab takes the keyboard: only from the file
                    // that closed, never from where the user went meanwhile.
                    let page = cx.entity();
                    cx.defer(move |cx| {
                        let _ = window.update(cx, |_, w, cx| {
                            page.update(cx, |p, cx| {
                                let focused = w.focused(cx);
                                let away = p.query.read(cx).is_focused(w)
                                    || focused.is_some() && !p.focus.contains_focused(w, cx);
                                let had_it = p.focus.is_focused(w)
                                    || p.media_focus.is_focused(w)
                                    || p.code.read(cx).is_focused(w)
                                    || p.pretty_code.read(cx).is_focused(w);
                                if here && p.place.is_none() && !away {
                                    p.after_close(w, cx);
                                    // The second group's text or a name being
                                    // written keeps it.
                                    if let Some(focused) = focused.filter(|_| !had_it) {
                                        w.focus(&focused, cx);
                                    }
                                }
                            });
                        });
                    });
                    cx.notify();
                    return;
                }
                if p.tree.listings.contains_key(&folder) {
                    p.list(folder.clone(), cx);
                }
                p.read_changes(cx);
                cx.notify();
            },
            cx,
        )
    }

    /// The open file `key`, shown or in its tab.
    fn file_mut(&mut self, key: &store::tabs::Key) -> Option<&mut Opened> {
        let shown = self.opened.as_mut().filter(|o| o.key() == *key);
        shown.or_else(|| self.tab_kept.get_mut(key).map(|k| k.opened_mut()))
    }

    /// Where the file of open `id` is now, which was `key`: it may have
    /// been renamed since.
    fn key_now(&self, id: u64, key: store::tabs::Key) -> store::tabs::Key {
        let kept = self.tab_kept.values().map(|k| k.opened());
        let mut open = self.opened.iter().chain(kept);
        open.find(|o| o.open_id == id).map_or(key, |o| o.key())
    }

    /// Saves the open file `key` back where it was deleted together with
    /// its folder: makes the folder again first, and those above it that
    /// went.
    fn restore_with_folder(&mut self, key: store::tabs::Key, after: After, cx: &mut Context<Self>) {
        let Some(o) = self.file_mut(&key) else {
            return;
        };
        // Still being saved, as far as anyone can tell.
        o.saving = Some(after);
        let id = o.open_id;
        cx.spawn(async move |this, cx| {
            let mut due = vec![paths::parent(&key.1)];
            let mut made = Ok(());
            while let Some(path) = due.last().cloned() {
                let is_over = this.update(cx, |p, cx| p.is_restore_over(id, &key, cx));
                if is_over.unwrap_or(true) {
                    return;
                }
                let above = paths::parent(&path);
                let (node, folder) = (NodeId(key.0.clone()), FileCreateFolder { path });
                let Ok(answer) = this.update(cx, |p, cx| p.host.call(node, folder, cx)) else {
                    return;
                };
                match answer.await {
                    Ok(_) => {
                        due.pop();
                    }
                    Err(error)
                        if error.code == ahjo_files_contract::NOT_FOUND
                            && !due.contains(&above) =>
                    {
                        due.push(above)
                    }
                    Err(error) => {
                        made = Err(error);
                        break;
                    }
                }
            }
            let _ = this.update(cx, |p, cx| {
                if p.is_restore_over(id, &key, cx) {
                    return;
                }
                let key = p.key_now(id, key);
                let after = p.file_mut(&key).and_then(|o| o.saving.take());
                match made {
                    Ok(()) => {
                        let after = after.unwrap_or(After::Nothing);
                        p.write_file(&key, open::Write::Restore, after, cx)
                    }
                    Err(error) => {
                        let name = paths::base_name(&key.1);
                        p.fail(format!("{name} was not saved: {}", error.message), cx)
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A save that failed after another file was shown: said with the
    /// file's name, its edit kept.
    fn not_saved_away(
        &mut self,
        key: &store::tabs::Key,
        status: u16,
        body: &[u8],
        cx: &mut Context<Self>,
    ) {
        if status == 412
            && let Some(kept) = self.tab_kept.get_mut(key)
            && kept.opened_mut().on_disk == OnDisk::Same
        {
            kept.opened_mut().on_disk = OnDisk::Changed;
        }
        let name = paths::base_name(&key.1);
        self.fail(
            if status == 412 {
                format!(
                    "{name} was not saved: it changed or was deleted on disk since it was opened. Open it to keep yours or theirs."
                )
            } else {
                format!("{name} was not saved: {}", message(status, body))
            },
            cx,
        );
    }

    /// Whether the edit being saved back was discarded, with nothing typed
    /// since, or its tab closed without it: the save is then given up.
    fn is_restore_over(&mut self, id: u64, key: &store::tabs::Key, cx: &mut Context<Self>) -> bool {
        let key = self.key_now(id, key.clone());
        let Some(o) = self.file_mut(&key) else {
            return !self.drafts.contains_key(&key);
        };
        let saved = o.saved.clone();
        if o.saving != Some(After::Discarded)
            || self.drafts.get(&key).is_some_and(|d| d.text != saved)
        {
            return false;
        }
        if let Some(o) = self.file_mut(&key) {
            o.saving = None;
        }
        self.drafts.remove(&key);
        self.drop_answered();
        cx.notify();
        true
    }

    pub fn discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(opened) = self.opened.as_mut() {
            let saved = opened.saved.clone();
            opened.asks = None;
            if let Some(after) = opened.saving.as_mut() {
                *after = After::Discarded;
                // The save on its way will land: the text gone back to is
                // unsaved then.
                let (text, base) = (saved.clone(), opened.base.clone());
                let from = saved.clone();
                self.drafts.insert(opened.key(), Draft { text, base, from });
            } else {
                self.drafts.remove(&opened.key());
            }
            let stale = opened.on_disk != OnDisk::Same;
            opened.same_on_disk();
            opened.editing = false;
            let (node, path) = (opened.node.clone(), opened.path.clone());
            self.symbols = store::symbols::of(&opened.name, &saved);
            self.code.update(cx, |code, cx| {
                code.reload(&saved, cx);
                code.edit(false, window, cx)
            });
            if self.infile.is_some() {
                self.refind(false, cx);
            }
            if stale {
                // What is on disk now, not what the edit began from.
                self.read(node, path, true, cx);
            }
        }
        self.drop_answered();
        self.apply_marks(cx);
        cx.notify();
    }
}
