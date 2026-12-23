//! The second fact a plugin's page is told (ADR 0007): the theme Swarm is
//! drawn in, so the page can stand on Swarm's ground. Its surfaces, text
//! colours, the five meaning colours (`DESIGN.md`, Look and feel), type
//! faces and type sizes, under the theme's own token names ([`values`]).
//!
//! This is a contract outside programs lean on. The page is told the theme
//! before the session, once after every load and whenever the user chooses
//! another; `window.ahjo.theme` is unset until then. Every value but `name`
//! and `light` is also a `--ahjo-<key>` variable on the document's root, so
//! a style sheet uses them with no script and a fallback of its own for a
//! plain browser. Faces are named, not carried: a page that wants a face
//! the system may lack brings the file itself or names a fallback. A
//! meaning colour means in the page what it means in Swarm, and nothing
//! else there takes one.

use ahjo_app_kit::theme::{FAMILY, Theme, size, ty};
use gpui::{Hsla, Rgba};

/// One value of the theme, as the page's script and its style sheet take it.
#[derive(Clone, Debug, PartialEq)]
enum Value {
    /// A word of the theme's: its name.
    Word(&'static str),
    /// A word a style sheet takes as it stands: a property's value.
    Keyword(&'static str),
    Flag(bool),
    Colour(Hsla),
    /// A type face, by its family's name.
    Face(&'static str),
    /// A size in CSS pixels, before the app's zoom (the web view is zoomed
    /// with the window).
    Px(f32),
    Number(f32),
}

impl Value {
    /// In `window.ahjo.theme`: a colour is `"#rrggbb"`, a size its number.
    fn script(&self) -> String {
        match self {
            Value::Word(word) | Value::Keyword(word) | Value::Face(word) => quoted(word),
            Value::Flag(flag) => flag.to_string(),
            Value::Colour(colour) => quoted(&hex(*colour)),
            Value::Px(n) | Value::Number(n) => n.to_string(),
        }
    }

    /// As a `--ahjo-…` variable's value; what a style sheet has no use
    /// for (the name, a flag) has none.
    fn style(&self) -> Option<String> {
        match self {
            Value::Word(_) | Value::Flag(_) => None,
            Value::Keyword(word) => Some((*word).into()),
            Value::Colour(colour) => Some(hex(*colour)),
            Value::Face(face) => Some(quoted(face)),
            Value::Px(n) => Some(format!("{n}px")),
            Value::Number(n) => Some(n.to_string()),
        }
    }
}

fn quoted(word: &str) -> String {
    serde_json::to_string(word).expect("a word is JSON")
}

/// A theme's colour as `#rrggbb`; every one handed over is opaque.
fn hex(colour: Hsla) -> String {
    let c = Rgba::from(colour);
    let byte = |share: f32| (share * 255.).round().clamp(0., 255.) as u8;
    format!("#{:02x}{:02x}{:02x}", byte(c.r), byte(c.g), byte(c.b))
}

/// What a page is handed of `t`, each under its key in `window.ahjo.theme`.
/// The same key with `-` for `_` after `--ahjo-` is its variable.
fn values(t: &Theme) -> Vec<(&'static str, Value)> {
    use Value::{Colour, Face, Flag, Keyword, Number, Px, Word};
    vec![
        // Which theme, as the `theme` setting names it, and whether it is
        // dark ink on a light ground.
        ("name", Word(t.direction.key())),
        ("light", Flag(t.light)),
        // Surfaces, from the ground up, and the line between them.
        ("bg", Colour(t.bg)),
        ("surface", Colour(t.surface)),
        ("raised", Colour(t.raised)),
        ("divider", Colour(t.divider)),
        // Text: what is read, what stands beside it, what steps back.
        ("text", Colour(t.text)),
        ("text2", Colour(t.text2)),
        ("dim", Colour(t.dim)),
        // The five meanings: action and focus, done, failed, needs the
        // user, running.
        ("accent", Colour(t.accent)),
        // Text on a fill of the accent.
        ("on_accent", Colour(t.on_accent())),
        ("done", Colour(t.done)),
        ("error", Colour(t.error)),
        ("needs", Colour(t.needs)),
        ("running", Colour(t.running)),
        // Faces: rows and fields, names and labels, prose.
        ("family", Face(FAMILY)),
        ("display", Face(t.ty.display)),
        ("display_weight", Number(t.ty.display_weight.0)),
        ("reading", Face(t.ty.reading)),
        // A group's or a section's label: its case, as `text-transform`
        // takes it, and the room between its letters.
        (
            "label_case",
            Keyword(if t.ty.labels_upper {
                "uppercase"
            } else {
                "none"
            }),
        ),
        ("tracking", Px(t.ty.tracking)),
        // The type scale.
        ("size_text", Px(size::TEXT)),
        ("size_note", Px(size::NOTE)),
        ("size_small", Px(size::SMALL)),
        ("size_tiny", Px(size::TINY)),
        ("size_page", Px(ty::PAGE)),
        ("size_title", Px(ty::TITLE)),
        ("size_glance", Px(ty::GLANCE)),
        ("size_empty", Px(ty::EMPTY)),
        ("size_group", Px(t.ty.group)),
        ("size_read", Px(t.ty.read)),
        ("read_leading", Number(ty::READ_LEADING)),
    ]
}

/// The script that tells a page the theme `t`: it sets `window.ahjo.theme`,
/// sets each `--ahjo-…` variable on the document's root, and raises an
/// `ahjo-theme` event on `window` with the theme as its detail.
pub fn told(t: &Theme) -> String {
    let values = values(t);
    let theme = values
        .iter()
        .map(|(key, value)| format!("{}: {}", quoted(key), value.script()))
        .collect::<Vec<_>>()
        .join(", ");
    let style = values
        .iter()
        .filter_map(|(key, value)| {
            let name = format!("--ahjo-{}", key.replace('_', "-"));
            Some(format!("[{}, {}]", quoted(&name), quoted(&value.style()?)))
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "(() => {{ const theme = {{ {theme} }}; window.ahjo = window.ahjo || {{}}; \
         window.ahjo.theme = theme; \
         for (const [name, value] of [{style}]) \
         document.documentElement.style.setProperty(name, value); \
         window.dispatchEvent(new CustomEvent(\"ahjo-theme\", {{ detail: theme }})); }})();"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_app_kit::theme::Direction;

    #[test]
    fn the_script_hands_over_the_theme_as_an_object_variables_and_an_event() {
        let script = told(&Theme::new(Direction::Night));
        // Night's own values, as its palette writes them.
        for said in [
            r##""name": "night", "light": false, "bg": "#0a0f18", "surface": "#0f1622""##,
            r##""raised": "#172133", "divider": "#243149""##,
            r##""text": "#e4ebf5", "text2": "#a3b1c6", "dim": "#7b889f""##,
            r##""accent": "#6cb6ff", "on_accent": "#0a0f18", "done": "#5fd3a0", "error": "#ff6b7a", "needs": "#ffbf5a", "running": "#a98bff""##,
            r##""family": "JetBrains Mono", "display": "JetBrains Mono", "display_weight": 700, "reading": "JetBrains Mono", "label_case": "uppercase", "tracking": 0"##,
            r##""size_text": 13, "size_note": 12, "size_small": 11, "size_tiny": 10"##,
            r##""size_page": 22, "size_title": 15, "size_glance": 30, "size_empty": 16, "size_group": 11, "size_read": 14, "read_leading": 1.55"##,
            r##"["--ahjo-bg", "#0a0f18"]"##,
            r##"["--ahjo-running", "#a98bff"]"##,
            r##"["--ahjo-display", "\"JetBrains Mono\""], ["--ahjo-display-weight", "700"]"##,
            r##"["--ahjo-size-text", "13px"]"##,
            r##"["--ahjo-on-accent", "#0a0f18"]"##,
            r##"["--ahjo-label-case", "uppercase"], ["--ahjo-tracking", "0px"]"##,
            r##"["--ahjo-read-leading", "1.55"]"##,
            "window.ahjo.theme = theme",
            "document.documentElement.style.setProperty(name, value)",
            r#"new CustomEvent("ahjo-theme", { detail: theme })"#,
        ] {
            assert!(script.contains(said), "{said} is not in {script}");
        }
        // The name and the flag are for scripts, not for a style sheet.
        assert!(!script.contains("--ahjo-name") && !script.contains("--ahjo-light"));
    }

    #[test]
    fn every_theme_hands_over_its_own_ground_and_faces() {
        let saga = told(&Theme::new(Direction::Saga));
        assert!(saga.contains(r#""name": "saga""#), "{saga}");
        assert!(saga.contains(r#""display": "Cinzel""#), "{saga}");
        assert!(saga.contains(r#"["--ahjo-reading", "\"EB Garamond\""]"#));
        assert!(saga.contains(r#"["--ahjo-size-read", "17px"]"#), "{saga}");
        assert!(
            saga.contains(r#"["--ahjo-label-case", "none"], ["--ahjo-tracking", "0.6px"]"#),
            "{saga}"
        );
        let light = told(&Theme::new(Direction::GithubLight));
        assert!(light.contains(r#""light": true"#), "{light}");
        // No two themes say the same, and each says every value.
        let mut said = std::collections::HashSet::new();
        for direction in Direction::ALL {
            let theme = Theme::new(direction);
            assert_eq!(values(&theme).len(), values(&Theme::default()).len());
            assert!(said.insert(told(&theme)), "{direction:?} says another's");
        }
    }
}
