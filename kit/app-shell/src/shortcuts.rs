//! Settings → Shortcuts: every action whose keys the user may change
//! ([`ahjo_app_kit::keys_file`]), by its group. A group's modifiers change
//! together, after a preview of what each key becomes; one action's key is
//! recorded by pressing it. What cannot be is refused with its reason
//! before anything is written.

use ahjo_app_kit::Host;
use ahjo_app_kit::chords::KeyLike;
use ahjo_app_kit::global_key::{self, State};
use ahjo_app_kit::keymap::{Action, Combo, From, KeysFile, Mods, Scope, group};
use ahjo_app_kit::keys_file::{self, Keys};
use ahjo_app_kit::popup::{OpensPopup, Popup, PopupId, Spot};
use ahjo_app_kit::theme::{Theme, size, theme};
use ahjo_app_kit::widgets::kit::{self, Kind};
use ahjo_app_kit::widgets::pane;
use gpui::{
    AnyElement, App, AppContext, Context, Div, MouseButton, SharedString, Window, div, prelude::*,
    px, relative,
};

const POPUP_W: f32 = 360.;
const KEYS_W: f32 = 230.;

/// The groups in the page's order, by their names in the file.
const GROUPS: [(&str, &str); 6] = [
    (group::PANELS, "Panels"),
    (group::SESSIONS, "Sessions"),
    (group::TABS, "Tabs"),
    (group::VIEWS, "Views"),
    (group::PAGES, "Pages"),
    (group::FILES, "Files"),
];

/// The modifiers a group may have.
const CHOICES: [(Mods, &str, &str); 3] = [
    (Mods::CTRL_SHIFT, "ctrl-shift", "Ctrl+Shift"),
    (Mods::ALT, "alt", "Alt"),
    (Mods::CTRL, "ctrl", "Ctrl"),
];

/// The page's sections, those a search matches. `titles` name the pages.
pub fn parts(
    host: &Host,
    titles: &[(&'static str, &'static str)],
    matches: &dyn Fn(&str) -> bool,
    t: &Theme,
    cx: &App,
) -> Vec<AnyElement> {
    let Some(keys) = keys_file::keys(cx) else {
        return vec![];
    };
    let held = keys.read(cx);
    let mut out = vec![];
    let sections = GROUPS.iter().map(|&(id, name)| (Some(id), name)).chain([
        (None, "Report"),
        (None, "Zoom"),
        (None, "Other"),
    ]);
    for (group, name) in sections {
        let rows: Vec<AnyElement> = held
            .actions()
            .iter()
            .filter(|a| a.group == group)
            .filter_map(|a| Some((a.id.as_deref()?, a)))
            .filter(|(id, a)| {
                let own = match a.global {
                    true => "Report",
                    false if id.starts_with("zoom.") => "Zoom",
                    false => "Other",
                };
                group.is_some() || own == name
            })
            .filter(|(_, a)| matches(&a.label) || matches(name))
            .map(|(id, a)| {
                let said = (a.global).then(|| global_key::state(cx).words()).flatten();
                row(host, held, id, a, said, titles, t)
            })
            .collect();
        if rows.is_empty() {
            continue;
        }
        let head = div()
            .flex()
            .items_center()
            .gap(px(size::HEAD_GAP))
            .pt(px(size::HEAD_GAP))
            .child(
                div()
                    .w(relative(pane::NAME_SHARE))
                    .max_w(px(size::NAME_COL))
                    .flex_none()
                    .child(kit::group_label(t, name)),
            )
            .children(group.map(|group| choices(host, held, group, name, t)));
        out.push(
            div()
                .flex()
                .flex_col()
                .gap(px(size::RADIUS))
                .child(head)
                .children(rows)
                .into_any_element(),
        );
    }
    out
}

/// What is wrong in the file, and the way back to the defaults: the
/// page's head.
pub fn head(t: &Theme, cx: &App) -> Vec<AnyElement> {
    let Some(keys) = keys_file::keys(cx) else {
        return vec![];
    };
    let held = keys.read(cx);
    let mut out = vec![];
    if let Some(trouble) = held.trouble() {
        out.push(
            kit::note(t, trouble.message, Some(t.error))
                .debug_selector(|| "shortcuts-trouble".into())
                .into_any_element(),
        );
    }
    // There is a file once something is changed.
    if let Some(path) = held
        .path()
        .filter(|_| held.changed() || held.trouble().is_some())
    {
        let path = path.to_path_buf();
        out.push(
            kit::button(t, "shortcuts-file", "Show keys.toml", Kind::Quiet)
                .debug_selector(|| "shortcuts-file".into())
                .on_click(move |_, _, cx| cx.reveal_path(&path))
                .into_any_element(),
        );
    }
    if held.changed() && held.unread().is_none() {
        out.push(
            kit::button(t, "shortcuts-restore", "Restore all", Kind::Quiet)
                .debug_selector(|| "shortcuts-restore".into())
                .on_click(move |_, _, cx| keys.update(cx, |k, cx| k.restore_all(cx)))
                .into_any_element(),
        );
    }
    out
}

/// A group's modifiers now: those of its first action that follows it.
fn mods_of(keys: &Keys, group: &str) -> Option<Mods> {
    let own = (keys.actions().iter())
        .filter(|a| a.group == Some(group))
        .filter_map(|a| a.id.as_deref())
        .find(|id| {
            keys.from(id) != From::Own && keys.stays(id).is_none() && !keys.of(id).is_empty()
        })?;
    keys.of(own).first().map(|k| k.mods)
}

fn choices(host: &Host, keys: &Keys, group: &'static str, name: &'static str, t: &Theme) -> Div {
    let now = mods_of(keys, group);
    let mut row = div().flex().items_center().gap(px(size::HEAD_GAP));
    for (mods, id, words) in CHOICES {
        let selector = format!("shortcuts-{group}-{id}");
        let host = host.clone();
        row = row.child(
            kit::option(
                t,
                SharedString::from(selector.clone()),
                words,
                now == Some(mods),
            )
            .debug_selector(move || selector)
            .when(now != Some(mods), |b| {
                b.on_popup(MouseButton::Left, move |spot, window, cx| {
                    Change::open(&host, spot, What::Group { group, name, mods }, window, cx);
                })
            }),
        );
    }
    row
}

/// A key's caps, the modifiers quieter than the key: a page of them is
/// read by the last.
fn caps(t: &Theme, key: &Combo) -> Div {
    let list = key.caps();
    let last = list.len().saturating_sub(1);
    let mut row = div().flex().items_center().gap(px(size::RADIUS));
    for (i, name) in list.iter().enumerate() {
        let cap = kit::cap(t, name, false);
        row = row.child(match i == last {
            true => cap,
            false => cap.border_color(t.divider).text_color(t.text2),
        });
    }
    row
}

/// Where a key works, when that is not everywhere.
fn place(
    keys: &Keys,
    id: &str,
    scope: Scope,
    titles: &[(&'static str, &'static str)],
) -> Option<String> {
    let title = |page: &'static str| {
        let found = titles.iter().find(|(id, _)| *id == page);
        found.map_or(page, |(_, title)| *title)
    };
    if let Scope::Page(page) = scope {
        return Some(format!("Only in {}", title(page)));
    }
    let mine = keys.of(id);
    let mut hidden: Vec<&str> = vec![];
    for a in keys.actions() {
        let Scope::Page(page) = a.scope else { continue };
        let theirs = match a.id.as_deref() {
            Some(id) => keys.of(id),
            None => &a.default,
        };
        let over = theirs.iter().any(|k| mine.iter().any(|m| m.overlaps(k)));
        if over && !hidden.contains(&title(page)) {
            hidden.push(title(page));
        }
    }
    (!hidden.is_empty()).then(|| format!("Not in {}", hidden.join(", ")))
}

fn row(
    host: &Host,
    keys: &Keys,
    id: &str,
    action: &Action,
    said: Option<String>,
    titles: &[(&'static str, &'static str)],
    t: &Theme,
) -> AnyElement {
    let (label, scope) = (&action.label, action.scope);
    let now = keys.of(id);
    let shown = match now.first() {
        Some(key) => caps(t, key),
        None => div().text_color(t.dim).child("No key"),
    };
    let selector = format!("shortcut-{id}");
    let raised = t.raised;
    let (open, action) = (host.clone(), id.to_string());
    let problem = keys.problems().iter().find(|p| p.name == id);
    let mut value = div().flex().items_center().gap(px(size::HEAD_GAP)).child(
        div().w(px(KEYS_W)).flex_none().flex().child(
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .px(px(size::RADIUS))
                .py(px(3.))
                .rounded(px(size::RADIUS))
                .cursor_pointer()
                .hover(move |d| d.bg(raised))
                .child(shown)
                .on_popup(MouseButton::Left, move |spot, window, cx| {
                    Change::open(&open, spot, What::Action(action.clone()), window, cx);
                }),
        ),
    );
    if let Some(problem) = problem {
        value = value.child(kit::note(t, problem.text.clone(), Some(t.error)));
    } else if let Some(said) = said.filter(|_| !now.is_empty()) {
        value = value.child(
            div()
                .debug_selector(|| "global-key-stands".into())
                .child(kit::note(t, said, Some(t.dim))),
        );
    } else if let Some(why) = keys.stays(id) {
        value = value.child(kit::note(t, why.to_string(), Some(t.dim)));
    } else if let Some(place) = place(keys, id, scope, titles) {
        value = value.child(kit::note(t, place, Some(t.dim)));
    }
    if keys.from(id) == From::Own {
        let selector = format!("shortcut-{id}-restore");
        let id = id.to_string();
        value = value.child(
            kit::button(
                t,
                SharedString::from(selector.clone()),
                "Restore",
                Kind::Quiet,
            )
            .debug_selector(move || selector)
            .on_click(move |_, _, cx| {
                if let Some(keys) = keys_file::keys(cx) {
                    keys.update(cx, |k, cx| k.set_action(&id, None, cx));
                }
            }),
        );
    }
    pane::line(t, label.to_string(), value)
        .items_center()
        .into_any_element()
}

/// What the popup changes.
#[derive(Clone)]
enum What {
    Action(String),
    Group {
        group: &'static str,
        name: &'static str,
        mods: Mods,
    },
}

/// A change to the file.
type Edit = Box<dyn Fn(&mut KeysFile)>;

/// The popup of one change: an action's new key as it is pressed, or what
/// a group's keys become.
struct Change {
    host: Host,
    what: What,
    popup: Option<PopupId>,
    pressed: Option<Result<Combo, String>>,
}

impl Change {
    fn open(host: &Host, spot: Spot, what: What, window: &mut Window, cx: &mut App) {
        let view = cx.new(|_| Change {
            host: host.clone(),
            what,
            popup: None,
            pressed: None,
        });
        let focus = cx.focus_handle();
        let heard = view.downgrade();
        let spot = spot.outlined().map_or(spot, Spot::thing);
        let popup = Popup::beside(spot, view.clone())
            .focus(focus.clone())
            .takes_keys(move |key, _, cx| {
                let _ = heard.update(cx, |c, cx| c.key(key, cx));
            });
        let id = host.popup(popup, cx);
        view.update(cx, |c, _| c.popup = id);
        window.focus(&focus, cx);
    }

    /// Enter alone does what the button does; anything else pressed is the
    /// action's new key.
    fn key(&mut self, key: &KeyLike, cx: &mut Context<Self>) {
        if key.repeat {
            return;
        }
        if key.key == "enter" && !(key.ctrl || key.alt || key.shift || key.platform) {
            return self.save(cx);
        }
        if matches!(self.what, What::Action(_)) {
            self.pressed = Some(Combo::pressed(key));
            cx.notify();
        }
    }

    /// The change as it stands; None before a key is pressed.
    fn change(&self, keys: &Keys) -> Option<Edit> {
        match &self.what {
            What::Action(id) => {
                let key = self.pressed.clone()?.ok()?;
                let id = id.clone();
                Some(Box::new(move |f| f.set_action(&id, Some(Some(&key)))))
            }
            &What::Group { group, mods, .. } => {
                let entry = keys.group_entry(group, mods);
                Some(Box::new(move |f| f.set_group(group, entry)))
            }
        }
    }

    /// Why it cannot be.
    fn refused(&self, keys: &Keys) -> Vec<String> {
        if let Some(why) = keys.unread() {
            return vec![format!("keys.toml does not read: {why}")];
        }
        if let Some(Err(why)) = &self.pressed {
            return vec![why.clone()];
        }
        if let (What::Action(id), Some(Ok(key))) = (&self.what, &self.pressed) {
            return keys.refuses(id, key);
        }
        let (What::Group { group, .. }, Some(change)) = (&self.what, self.change(keys)) else {
            return vec![];
        };
        let new = keys.under(&change);
        let mut members = (keys.actions().iter().zip(new.keys).zip(new.stays))
            .filter(|((a, (from, _)), _)| a.group == Some(*group) && *from != From::Own)
            .filter_map(|((a, (_, new)), stays)| Some((a.id.as_deref()?, new, stays)));
        // Back from modifiers nobody could follow is a change too.
        if members.all(|(id, new, stays)| stays.is_some() && keys.of(id) == new) {
            return vec!["This would change no key.".into()];
        }
        keys.preview(change).into_iter().map(|p| p.text).collect()
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(keys) = keys_file::keys(cx) else {
            return;
        };
        let held = keys.read(cx);
        let Some(change) = self.change(held).filter(|_| self.refused(held).is_empty()) else {
            return;
        };
        keys.update(cx, |k, cx| k.change(change, cx));
        self.close(cx);
    }

    fn clear(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(keys) = keys_file::keys(cx) {
            keys.update(cx, |k, cx| k.set_action(id, Some(None), cx));
        }
        self.close(cx);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.popup.take() {
            let host = self.host.clone();
            cx.defer(move |cx| host.close_popup(id, cx));
        }
    }

    /// What each key of the group becomes, and what terminals lose by it.
    fn becomes(&self, keys: &Keys, group: &str, t: &Theme) -> (Div, Vec<String>) {
        let mut rows = div().flex().flex_col().gap(px(size::RADIUS));
        let mut costs = vec![];
        let Some(change) = self.change(keys) else {
            return (rows, costs);
        };
        let new = keys.under(change);
        for ((a, (from, new)), stays) in keys.actions().iter().zip(new.keys).zip(new.stays) {
            let Some(id) = a.id.as_deref() else { continue };
            // Another group's, when this change moves it too.
            if a.group != Some(group) && keys.of(id) == new {
                continue;
            }
            let words = |k: Option<&Combo>| k.map_or("No key".to_string(), Combo::words);
            let was = words(keys.of(id).first());
            let becomes = words(new.first());
            costs.extend(
                new.iter()
                    .filter(|_| from != From::Own)
                    .filter_map(Combo::costs),
            );
            rows = rows.child(
                div()
                    .flex()
                    .gap(px(size::HEAD_GAP))
                    .text_size(px(size::NOTE))
                    .child(div().flex_1().min_w_0().child(a.label.clone()))
                    .child(if was == becomes {
                        div()
                            .flex_none()
                            .text_color(t.dim)
                            .child(format!("stays {was}"))
                    } else {
                        div().flex_none().child(format!("{was} → {becomes}"))
                    }),
            );
            if let Some(why) = stays {
                rows = rows.child(kit::note(t, why, Some(t.dim)));
            }
        }
        (rows, costs)
    }
}

impl Render for Change {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let mut body = div()
            .debug_selector(|| "shortcut-change".into())
            .w(px(POPUP_W))
            .p(px(size::HEAD_PAD))
            .flex()
            .flex_col()
            .gap(px(size::HEAD_GAP));
        let Some(keys) = keys_file::keys(cx) else {
            return body;
        };
        let keys = keys.read(cx);
        let refused = self.refused(keys);
        let ready = refused.is_empty() && self.change(keys).is_some();
        let mut acts = div().flex().items_center().gap(px(size::HEAD_GAP));
        let mut warn = None;
        let verb = match &self.what {
            What::Action(id) => {
                let action = keys.actions().iter().find(|a| a.id.as_deref() == Some(id));
                let label = action.map_or(id.clone(), |a| a.label.clone());
                body = body.child(div().text_color(t.text).child(label));
                body = body.child(match &self.pressed {
                    Some(Ok(key)) => caps(&t, key),
                    _ => div().text_color(t.dim).child("Press the new keys"),
                });
                if let Some(Ok(key)) = &self.pressed {
                    warn = match action.is_some_and(|a| a.global) {
                        // Where the system hands no key over, none is lost.
                        true => (!matches!(
                            global_key::state(cx),
                            State::Unavailable(_) | State::ShortcutsOff
                        ))
                        .then(|| {
                            format!(
                                "While Swarm holds {}, no other program gets it.",
                                key.words()
                            )
                        }),
                        false => key.costs(),
                    };
                }
                if action.is_some_and(|a| !a.needed) && !keys.of(id).is_empty() {
                    let id = id.clone();
                    acts = acts.child(
                        kit::button(&t, "shortcut-clear", "No key", Kind::Plain)
                            .debug_selector(|| "shortcut-clear".into())
                            .on_click(cx.listener(move |c, _, _, cx| c.clear(&id, cx))),
                    );
                }
                "Save".to_string()
            }
            What::Group { group, name, mods } => {
                let (rows, costs) = self.becomes(keys, group, &t);
                body = body
                    .child(div().text_color(t.text).child(*name))
                    .child(rows);
                warn = (!costs.is_empty())
                    .then(|| "Programs in a terminal no longer get these keys.".to_string());
                let words = CHOICES.iter().find(|(m, ..)| m == mods);
                format!("Use {}", words.map_or("these", |(_, _, words)| *words))
            }
        };
        for why in &refused {
            body = body.child(kit::note(&t, why.clone(), Some(t.error)));
        }
        if let Some(warn) = warn.filter(|_| refused.is_empty()) {
            body = body.child(kit::note(&t, warn, Some(t.needs)));
        }
        if ready {
            acts = acts.child(
                kit::button(&t, "shortcut-save", verb, Kind::Primary)
                    .debug_selector(|| "shortcut-save".into())
                    .on_click(cx.listener(|c, _, _, cx| c.save(cx))),
            );
        }
        body.child(acts)
    }
}
