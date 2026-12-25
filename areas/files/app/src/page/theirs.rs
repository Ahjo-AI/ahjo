//! A file changed on disk under an unsaved edit: what changed is shown in
//! the file, places both changed are picked, and both are saved together.
use super::*;
use crate::open::{Question, Seeing, Theirs};
use ahjo_app_kit::widgets::merge::{Kind, Merge, Side};
use std::rc::Rc;

impl FilesPage {
    /// Whether what changed on disk shows in place of the editor.
    pub fn sees_theirs(&self) -> bool {
        self.opened.as_ref().is_some_and(|o| o.sees().is_some())
    }

    /// Asks how to save over a file that changed or went, and reads it to
    /// say which. `mine` is the text the user would save.
    pub(super) fn ask_conflict(&mut self, mine: String, cx: &mut Context<Self>) {
        let Some(o) = self.opened.as_mut() else {
            return;
        };
        o.asks = Some(Question::Conflict);
        o.seeing = None;
        // What was read before may be older than what refused the save.
        o.theirs = None;
        o.see_due = Some(mine);
        // Nor may a read asked for before now answer this question.
        self.asked += 1;
        o.heard = self.asked;
        let (node, path) = o.key();
        self.copy_ordinal = 1;
        self.read(node, path, true, cx);
        cx.notify();
    }

    /// "Changed on disk" pressed: what changed.
    pub fn see_theirs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.opened.as_ref().is_some_and(|o| o.saving.is_none()) {
            Code::focus(&self.code, window, cx);
            let mine = self.code.read(cx).text().to_owned();
            self.ask_conflict(mine, cx);
        }
    }

    /// Text is being composed: it is not told of until it is whole, but a
    /// change on disk does not replace it.
    pub(super) fn composing(&self, cx: &App) -> bool {
        self.opened
            .as_ref()
            .is_some_and(|o| o.editing && o.whole() && self.code.read(cx).text() != o.saved)
    }

    /// The file under the edit was read, and it changed.
    pub(super) fn theirs_read(&mut self, theirs: Theirs, cx: &mut Context<Self>) {
        let Some(o) = self.opened.as_mut() else {
            return;
        };
        o.on_disk = OnDisk::Changed;
        o.theirs = Some(theirs);
        let text = self.code.read(cx).text();
        let due = o.see_due.take().is_some_and(|mine| mine == text);
        if o.asks == Some(Question::Conflict) && (due || o.sees().is_some()) {
            self.put_together(cx);
        }
        cx.notify();
    }

    /// The text or the file changed while the view shows them.
    pub(super) fn rework(&mut self, cx: &mut Context<Self>) {
        if self.sees_theirs() {
            self.put_together(cx);
        }
    }

    fn put_together(&mut self, cx: &mut Context<Self>) {
        let Some(o) = self.opened.as_mut() else {
            return;
        };
        let before = o.seeing.take();
        let Some(theirs) = o.theirs.as_ref() else {
            return;
        };
        let Some(text) = theirs.text.as_deref() else {
            return;
        };
        let merge = Merge::of(&o.saved, self.code.read(cx).text(), text);
        if let Some(same) = before.as_ref().filter(|b| b.merge.same(&merge)) {
            // As it was: what was picked stays picked.
            o.seeing = Some(same.clone());
            return;
        }
        let seeing = Seeing::of(&o.name, merge, theirs.version.clone());
        o.diff_at = 0;
        let first = seeing.stops.first().map_or(0, |s| s.saturating_sub(3));
        o.seeing = Some(Rc::new(seeing));
        self.diff_left.set(0.);
        self.diff_scroll
            .scroll_to_item_strict(first, gpui::ScrollStrategy::Top);
        self.theirs_focus_due |= before.is_none();
        cx.notify();
    }

    /// Takes `side` where both changed the same lines.
    pub fn pick_side(&mut self, piece: usize, side: Side, cx: &mut Context<Self>) {
        let Some(o) = self.opened.as_mut() else {
            return;
        };
        let Some(seeing) = o.seeing.as_ref() else {
            return;
        };
        let (mut merge, version) = (seeing.merge.clone(), seeing.version.clone());
        if let Some(p) = merge.pieces.get_mut(piece).filter(|p| p.kind == Kind::Both) {
            p.pick = Some(side);
            o.seeing = Some(Rc::new(Seeing::of(&o.name, merge, version)));
        }
        cx.notify();
    }

    /// Puts their changes into the edit, as one step to undo, and saves it.
    /// With a place still to pick it looks again at what is on disk.
    pub fn save_both(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ready = self.opened.as_ref().and_then(|o| {
            let seeing = o.sees().filter(|_| o.saving.is_none())?;
            Some((seeing.merge.text()?, seeing.clone()))
        });
        let Some((both, seeing)) = ready else {
            if let Some(o) = self.opened.as_ref().filter(|o| o.saving.is_none()) {
                let (node, path) = o.key();
                self.read(node, path, true, cx);
            }
            return;
        };
        if self.opened.as_ref().is_some_and(|o| !o.editing) {
            self.edit(window, cx);
        }
        let mine = self.code.read(cx).text().to_owned();
        if mine != seeing.merge.mine() {
            // Not what was shown: show it again.
            self.put_together(cx);
            return;
        }
        if mine != both {
            self.code.update(cx, |code, cx| {
                let mut place = code.place();
                let moved = |at| seeing.merge.moved(at);
                place.selected = moved(place.selected.start)..moved(place.selected.end);
                code.replace_all(std::slice::from_ref(&(0..mine.len())), &both, cx);
                code.set_place(&place, cx);
            });
        }
        if self.code.read(cx).text() != both {
            self.fail(
                "Theirs could not be put into your edit; nothing was saved.".into(),
                cx,
            );
            return;
        }
        let Some(o) = self.opened.as_mut() else {
            return;
        };
        let (theirs, version) = (seeing.merge.theirs(), seeing.version.clone());
        if mine == both {
            o.begins_from(&theirs, version.clone());
        } else {
            o.join(mine, both.clone(), &theirs, version.clone());
        }
        o.same_on_disk();
        o.asks = None;
        let draft = Draft {
            text: both,
            base: version,
            from: theirs,
        };
        self.drafts.insert(o.key(), draft);
        Code::focus(&self.code, window, cx);
        self.save(cx);
    }

    /// The keys of the view: it is no list and no editor, so what it does
    /// not use goes nowhere, but chords stay the page's.
    pub fn theirs_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = e.keystroke.modifiers;
        let key = e.keystroke.key.as_str();
        if m.control && !m.alt && !m.shift && key == "s" {
            self.save_both(window, cx);
        } else if m.alt || m.control || m.platform || key == "tab" {
            return;
        } else if key == "escape" {
            self.cancel_conflict(window, cx);
        } else if key.eq_ignore_ascii_case("n") {
            self.step_theirs(!m.shift, cx);
        }
        cx.stop_propagation();
    }

    /// Shows line `n` of the edit (0-based), as the outline names it.
    pub(super) fn show_mine(&mut self, n: usize, cx: &mut Context<Self>) {
        let seeing = self.opened.as_ref().and_then(|o| o.sees());
        if let Some(at) = seeing.and_then(|s| s.rows.iter().position(|r| r.mine == Some(n))) {
            self.diff_scroll
                .scroll_to_item_strict(at.saturating_sub(3), gpui::ScrollStrategy::Top);
            cx.notify();
        }
    }

    /// To the next change on disk, or the one before.
    pub fn step_theirs(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(o) = self.opened.as_mut() else {
            return;
        };
        let Some(stops) = o.seeing.as_ref().map(|s| &s.stops) else {
            return;
        };
        let to = if forward {
            Some(o.diff_at + 1).filter(|&k| k < stops.len())
        } else {
            o.diff_at.checked_sub(1)
        };
        if let Some(to) = to {
            self.diff_scroll
                .scroll_to_item_strict(stops[to].saturating_sub(3), gpui::ScrollStrategy::Top);
            o.diff_at = to;
        }
        cx.notify();
    }
}
