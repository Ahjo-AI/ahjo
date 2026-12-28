//! What a secondary press offers where it lands: on a prompt's send, band
//! or line, what can be done to the prompt; on a timer's, only to look at
//! it, as the host owns its schedule; on an empty time, a new prompt
//! there; on a day's head, a new prompt that day. Each act is the one the
//! card or the editor runs, and each opens where the press was.

use ahjo_app_kit::frame::Status;
use ahjo_app_kit::menu::MenuRow;
use ahjo_app_kit::popup::Spot;
use ahjo_scheduled_contract::ScheduledPrompt;
use gpui::{App, Context, Window};
use jiff::Zoned;
use jiff::civil::{Time, time};

use crate::ops::{Kind, OperationKey};
use crate::page::{Act, Pressed, ScheduledPage};

/// When a day's head makes a new prompt: the morning, to change in the
/// editor.
const DAY_AT: Time = time(9, 0, 0, 0);

impl ScheduledPage {
    /// `row`, refused while the node has not answered the last act: a
    /// prompt changes one answer at a time.
    pub(crate) fn waits(&self, row: MenuRow) -> MenuRow {
        if self.state.busy {
            row.refused("Waiting for the node's answer")
        } else {
            row
        }
    }

    /// What a press on a New does: a new prompt beside it.
    pub(crate) fn opens_new(
        &self,
        cx: &mut Context<Self>,
    ) -> impl Fn(Spot, &mut Window, &mut App) + 'static {
        let page = cx.entity().downgrade();
        move |spot, window, cx| {
            let _ = page.update(cx, |p, cx| p.new_prompt_at(spot, window, cx));
        }
    }

    /// What a secondary press on one of `key`'s sends, bands or lines
    /// does: its menu.
    pub(crate) fn opens_menu(
        &self,
        key: OperationKey,
        pressed: Option<Pressed>,
        cx: &mut Context<Self>,
    ) -> impl Fn(Spot, &mut Window, &mut App) + 'static {
        self.host
            .menu_from(cx.entity().downgrade(), move |p, spot, cx| {
                p.operation_menu(&key, pressed, spot, cx)
            })
    }

    /// The rows for `key`, whose send, band or line (`pressed`) stands at
    /// `spot`.
    pub(crate) fn operation_menu(
        &self,
        key: &OperationKey,
        pressed: Option<Pressed>,
        spot: Spot,
        cx: &mut Context<Self>,
    ) -> Vec<MenuRow> {
        let page = cx.entity().downgrade();
        let open = {
            let (page, key) = (page.clone(), key.clone());
            MenuRow::new("Open", move |window, cx| {
                let _ = page.update(cx, |p, cx| {
                    p.open_card(key.clone(), pressed, spot, window, cx)
                });
            })
            .key("o")
        };
        if key.kind != Kind::Prompt {
            return vec![open];
        }
        let Some(prompt) = self.readings.prompt(&key.node, &key.id).cloned() else {
            return vec![open];
        };
        let on =
            |run: fn(&mut ScheduledPage, &str, &str, Spot, &mut Window, &mut Context<Self>)| {
                let (page, node, id) = (page.clone(), key.node.clone(), key.id.clone());
                move |window: &mut Window, cx: &mut App| {
                    let _ = page.update(cx, |p, cx| run(p, &node, &id, spot, window, cx));
                }
            };
        let edit = MenuRow::new("Edit", on(ScheduledPage::edit)).key("e");
        let duplicate = MenuRow::new("Duplicate", on(ScheduledPage::duplicate)).key("d");
        let mut rows = vec![open];
        rows.extend(self.prompt_rows(&key.node, &prompt, edit, Some(duplicate)));
        rows
    }

    /// What can be done to `prompt` where it stands: `edit`, which opens
    /// where the menu was asked for, what the node is asked to do to it,
    /// `duplicate` where it is offered, and Delete, asked twice.
    pub(crate) fn prompt_rows(
        &self,
        node: &str,
        prompt: &ScheduledPrompt,
        edit: MenuRow,
        duplicate: Option<MenuRow>,
    ) -> Vec<MenuRow> {
        let act = |act: Act| {
            let (page, node, prompt) = (self.me.clone(), node.to_string(), prompt.clone());
            move |_: &mut Window, cx: &mut App| {
                let _ = page.update(cx, |p, cx| {
                    if !p.state.busy {
                        p.act(&node, &prompt, act, cx)
                    }
                });
            }
        };
        let (pause, word) = if prompt.paused {
            (Act::Resume, "Resume")
        } else {
            (Act::Pause, "Pause")
        };
        let (page, at, id) = (self.me.clone(), node.to_string(), prompt.id.clone());
        let delete = MenuRow::new("Delete", move |_, cx| {
            let _ = page.update(cx, |p, cx| p.delete(&at, &id, cx));
        })
        .danger()
        .delete_key();
        let mut rows = vec![
            self.waits(edit),
            self.waits(MenuRow::new("Send now", act(Act::Send)).key("n")),
            self.waits(MenuRow::new(word, act(pause)).key("p")),
            MenuRow::rule(),
        ];
        rows.extend(duplicate.map(|row| self.waits(row)));
        rows.push(self.waits(delete));
        rows
    }

    /// A secondary press on an empty time: a new prompt there.
    pub(crate) fn slot_menu(&mut self, slot: Zoned, spot: Spot, cx: &mut Context<Self>) {
        let page = cx.entity().downgrade();
        let new = MenuRow::new("New prompt here", move |window, cx| {
            let slot = slot.clone();
            let _ = page.update(cx, |p, cx| p.new_at(slot, spot, window, cx));
        })
        .key("n");
        self.host.menu_on(vec![new], spot, cx);
    }

    /// A secondary press on a day's head (`day` its start, in the week's
    /// zone): a new prompt that day, in the morning.
    pub(crate) fn day_menu(&mut self, day: Zoned, spot: Spot, cx: &mut Context<Self>) {
        let at = match day.with().time(DAY_AT).build() {
            Ok(at) => at,
            Err(e) => {
                let words = format!("No {} on {}: {e}", DAY_AT.strftime("%H:%M"), day.date());
                self.host.report(Status::failure(words), cx);
                return;
            }
        };
        let page = cx.entity().downgrade();
        let label = format!("New prompt this day at {}", DAY_AT.strftime("%H:%M"));
        let new = MenuRow::new(label, move |window, cx| {
            let at = at.clone();
            let _ = page.update(cx, |p, cx| p.new_at(at, spot, window, cx));
        })
        .key("n");
        self.host.menu_on(vec![new], spot, cx);
    }
}
