//! `[desk.desks.<key>.world]`: a world, and its paintings' files.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use ahjo_desk_contract::{LOOPS, PLACES, World};
use serde::Deserialize;

/// What may move over a painting.
const AIRS: [&str; 5] = ["", "mist", "embers", "dust", "gold"];

/// As the file gives it.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct WorldSection {
    /// In the desk's work folder: one for every place, and those made for
    /// a place.
    painting: Option<PathBuf>,
    paintings: BTreeMap<String, PathBuf>,
    ground: String,
    raised: String,
    line: String,
    ink: String,
    dim: String,
    bg: String,
    text2: String,
    light: String,
    selection: String,
    display: Vec<String>,
    reading: Vec<String>,
    display_weight: Option<f64>,
    read: Option<f64>,
    title: Option<f64>,
    name_size: Option<f64>,
    name_track: Option<f64>,
    name_upper: bool,
    air: String,
}

impl WorldSection {
    /// The file of its painting for `place`: the one made for that, else its
    /// one for every place. A clip has only its own.
    pub fn painting(&self, place: &str) -> Option<&Path> {
        let made_for_it = self.paintings.get(place);
        let any = self.painting.as_ref().filter(|_| PLACES.contains(&place));
        made_for_it.or(any).map(PathBuf::as_path)
    }

    /// The world, or what is wrong with it.
    pub fn world(&self) -> Result<World, String> {
        for (field, colour, may_be_left_out) in [
            ("ground", &self.ground, false),
            ("raised", &self.raised, false),
            ("line", &self.line, false),
            ("ink", &self.ink, false),
            ("dim", &self.dim, false),
            ("bg", &self.bg, true),
            ("text2", &self.text2, true),
            ("light", &self.light, true),
        ] {
            if !(is_colour(colour, &[6]) || (may_be_left_out && colour.is_empty())) {
                return Err(format!("{field} is a colour, #rrggbb"));
            }
        }
        if !(self.selection.is_empty() || is_colour(&self.selection, &[6, 8])) {
            return Err("selection is a colour, #rrggbb or #rrggbbaa".into());
        }
        for (field, value, least, most) in [
            ("display_weight", self.display_weight, 100., 900.),
            ("read", self.read, 10., 30.),
            ("title", self.title, 12., 48.),
            ("name_size", self.name_size, 12., 64.),
            ("name_track", self.name_track, -0.1, 1.),
        ] {
            if value.is_some_and(|value| !(least..=most).contains(&value)) {
                return Err(format!("{field} is a number from {least} to {most}"));
            }
        }
        if !AIRS.contains(&self.air.as_str()) {
            return Err(format!("air is one of {}", AIRS[1..].join(", ")));
        }
        if (self.display.iter().chain(&self.reading)).any(String::is_empty) {
            return Err("display and reading are lists of font families".into());
        }
        let places = || PLACES.iter().chain(&LOOPS);
        if let Some(place) = (self.paintings.keys()).find(|it| !places().any(|place| place == it)) {
            let places = places().copied().collect::<Vec<_>>().join(", ");
            return Err(format!("paintings are for {places}, not {place}"));
        }
        let is_inside = |file: &Path| {
            !file.as_os_str().is_empty()
                && (file.components()).all(|part| matches!(part, Component::Normal(_)))
        };
        if !(self.painting.iter().chain(self.paintings.values())).all(|file| is_inside(file)) {
            return Err("a painting is a file in the desk's work folder".into());
        }
        Ok(World {
            ground: self.ground.clone(),
            raised: self.raised.clone(),
            line: self.line.clone(),
            ink: self.ink.clone(),
            dim: self.dim.clone(),
            bg: self.bg.clone(),
            text2: self.text2.clone(),
            light: self.light.clone(),
            selection: self.selection.clone(),
            display: self.display.clone(),
            reading: self.reading.clone(),
            display_weight: self.display_weight,
            read: self.read,
            title: self.title,
            name_size: self.name_size,
            name_track: self.name_track,
            name_upper: self.name_upper,
            air: self.air.clone(),
            paintings: (places().filter(|place| self.painting(place).is_some()))
                .map(|place| (*place).to_owned())
                .collect(),
        })
    }
}

/// Whether `text` is # and as many hex digits as one of `digits`.
fn is_colour(text: &str, digits: &[usize]) -> bool {
    text.strip_prefix('#').is_some_and(|hex| {
        digits.contains(&hex.len()) && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}
