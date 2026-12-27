//! The app's settings, whoever shows or changes them: the shell's own and
//! those each page declares ([`Page::SETTINGS`](ahjo_app_kit::Page::SETTINGS)).
//! The Settings page and the setting commands (`setting_list`,
//! `setting_edit`, over view control) read and keep them here, so both take
//! the same keys, choices and limits.

use ahjo_app_kit::page::Meta;
use ahjo_app_kit::settings::DEFAULT_NODE;
use ahjo_app_kit::theme::Direction;
use ahjo_app_kit::{Control, Hub, Setting};
use ahjo_core::commands::SettingShown;
use gpui::Context;
use serde_json::Value;

/// The shell's own settings, kept outside any page's section.
pub(crate) const APP: &[Setting] = &[
    Setting::choice("theme", "Theme", "night", Direction::CHOICES)
        .note("Odin's ravens three ways, or a colour theme from your editor."),
    Setting::number("size", "Zoom", 100., (75., 200., 5.)).note(
        "The whole app's text and spacing. Ctrl+wheel sizes it anywhere without a zoom of its own. Terminals keep their own text size.",
    ),
    Setting::text("node", "Node", DEFAULT_NODE)
        .note("The nodes this app shows, each at its address, as http://host:port. Enter connects. Switched off, a node shows nothing here and its work runs on."),
    Setting::toggle("keys", "Shortcuts", true)
        .note("Ahjo Swarm's shortcuts take their keys before the terminal does. Off, every key is the terminal's but the one that lists every shortcut."),
    Setting::toggle("show_keys", "Show shortcut keys", false)
        .note("Each shortcut's keys show at the foot of the window for a moment."),
    Setting::choice("panel_edge", "Panel", "right", &[("right", "Right"), ("left", "Left")])
        .note("The edge of the window the panel stands at: what opens beside the page (a file, an item, Send). Each content's own key shows and hides it."),
];

/// Whose a setting is: the shell's, or a page's.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Owner {
    App,
    Page(&'static str),
}

impl Owner {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Owner::App => "app",
            Owner::Page(id) => id,
        }
    }
}

/// Every setting of the app: the shell's own, then those of `pages`.
pub(crate) fn declared(pages: &[Meta]) -> impl Iterator<Item = (Owner, &'static Setting)> {
    let own = APP.iter().map(|setting| (Owner::App, setting));
    own.chain(pages.iter().flat_map(|page| {
        let owner = Owner::Page(page.id);
        page.settings.iter().map(move |setting| (owner, setting))
    }))
}

/// What is kept for `setting` now, or its default.
pub(crate) fn value(hub: &Hub, owner: Owner, setting: &Setting) -> Value {
    let kept = &hub.settings;
    match owner {
        Owner::App => match setting.key {
            "node" => Value::from(kept.node.clone()),
            "show_keys" => Value::from(kept.show_keys),
            "panel_edge" => Value::from(kept.panel_edge.clone()),
            "theme" => Value::from(kept.theme.clone()),
            "size" => Value::from(kept.size),
            _ => Value::from(kept.keys),
        },
        Owner::Page(id) => setting.read(kept.value(id, setting.key)),
    }
}

/// Keeps a new value: the shell's own take effect here, a page's go into
/// its section and the page hears it.
pub(crate) fn keep(hub: &mut Hub, owner: Owner, key: &str, value: Value, cx: &mut Context<Hub>) {
    let id = match owner {
        Owner::App => {
            let kept = &mut hub.settings;
            match key {
                "node" => {
                    let from = kept.node.clone();
                    kept.readdress(&from, value.as_str().unwrap_or_default());
                    hub.connect(cx);
                }
                "theme" => {
                    kept.theme = value.as_str().unwrap_or_default().into();
                    hub.apply_theme(cx);
                }
                "panel_edge" => kept.panel_edge = value.as_str().unwrap_or_default().into(),
                "show_keys" => kept.show_keys = value.as_bool().unwrap_or(false),
                // Declared between 75 and 200, so it fits.
                "size" => kept.size = value.as_f64().unwrap_or(100.) as u16,
                _ => kept.keys = value.as_bool().unwrap_or(true),
            }
            hub.save(cx);
            cx.notify();
            return;
        }
        Owner::Page(id) => id,
    };
    hub.set_value(id, key, value, cx);
}

/// A setting as the commands say it.
pub(crate) fn shown(hub: &Hub, owner: Owner, setting: &Setting) -> SettingShown {
    let (choices, min, max, step) = match setting.control {
        Control::Toggle { .. } => (vec!["on".to_owned(), "off".to_owned()], None, None, None),
        Control::Number { min, max, step, .. } => (vec![], Some(min), Some(max), Some(step)),
        Control::Text { .. } | Control::Table { .. } => (vec![], None, None, None),
        Control::Choice { options, .. } => (
            options
                .iter()
                .map(|(value, _)| (*value).to_owned())
                .collect(),
            None,
            None,
            None,
        ),
    };
    SettingShown {
        setting: format!("{}.{}", owner.name(), setting.key),
        label: setting.label.to_owned(),
        note: setting.note.to_owned(),
        value: value(hub, owner, setting),
        choices,
        min,
        max,
        step,
    }
}

/// The setting `named` names, as `app.theme`, or by its key or label alone
/// where one setting has it.
pub(crate) fn find(pages: &[Meta], named: &str) -> Result<(Owner, &'static Setting), String> {
    let named = named.trim();
    let full = |owner: Owner, setting: &Setting| format!("{}.{}", owner.name(), setting.key);
    if let Some(found) = declared(pages).find(|(owner, s)| full(*owner, s) == named) {
        return Ok(found);
    }
    let alike: Vec<_> = declared(pages)
        .filter(|(_, s)| s.key == named || s.label.eq_ignore_ascii_case(named))
        .collect();
    match alike.as_slice() {
        [one] => Ok(*one),
        [] => {
            let all: Vec<String> = declared(pages).map(|(o, s)| full(o, s)).collect();
            Err(format!(
                "this app has no setting {named}; its settings are {}",
                all.join(", ")
            ))
        }
        several => {
            let several: Vec<String> = several.iter().map(|(o, s)| full(*o, s)).collect();
            Err(format!("{named} may be {}", several.join(" or ")))
        }
    }
}

/// What a command may keep for the setting `named`: `text` read as the
/// setting takes it. The node's address is the user's to change on the
/// Settings page: a wrong one cuts the app off from the node that takes
/// the command, and no command could put it back.
pub(crate) fn asked(
    pages: &[Meta],
    named: &str,
    text: &str,
) -> Result<(Owner, &'static Setting, Value), String> {
    let (owner, setting) = find(pages, named)?;
    if owner == Owner::App && setting.key == "node" {
        return Err(
            "app.node is changed on the Settings page only: a wrong address would cut \
             this app off from the node that takes commands"
                .into(),
        );
    }
    let value = setting.parse(text)?;
    Ok((owner, setting, value))
}
