//! A project's world: what the Desk wears around that project's asks, so
//! the user knows whose an ask is without reading a tag (`DESIGN.md`, Each
//! project is a world). Each desk declares its own at `/api/world`: a whole
//! theme (its grounds, line, inks, selection and its own light, which takes
//! action and focus), its faces, and a painting made for each place it is
//! shown. The four colours that mean a state (what waits, done, failed,
//! running) stay the theme's in every world, and the ground a picture is
//! judged on is a plain grey in every world.

use crate::desk::WorldGiven;
use ahjo_app_kit::theme::{Theme, contrast, luminance, mix, rgb, rgba};
use gpui::{FontWeight, Hsla, RenderImage, SharedString};
use std::sync::{Arc, Mutex};

/// How far a world's second ink stands from its first towards its dim,
/// when it gives none.
const TEXT2: f32 = 0.35;
/// What words want against what they stand on (WCAG AA, as the kit's
/// themes are held to).
const READS: f32 = 4.5;
/// A world's selection when it gives none: its ink, faint.
const SELECTION: f32 = 0.22;

/// Where a world's painting is shown, each made for its place (art-spec:
/// a tile on the rail, the band at the answer's head, three slices behind
/// the list's rows, and the stage when there is nothing to look at).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Tile,
    Band,
    Row(usize),
    Stage,
}

impl Place {
    pub const ROWS: usize = 3;

    /// The place as the desk names it.
    pub fn from_key(key: &str) -> Option<Place> {
        Some(match key {
            "tile" => Place::Tile,
            "band" => Place::Band,
            "row1" => Place::Row(0),
            "row2" => Place::Row(1),
            "row3" => Place::Row(2),
            "stage" => Place::Stage,
            _ => return None,
        })
    }

    pub fn key(self) -> String {
        match self {
            Place::Tile => "tile".into(),
            Place::Band => "band".into(),
            Place::Row(n) => format!("row{}", n + 1),
            Place::Stage => "stage".into(),
        }
    }
}

/// The stage as a clip that moves, made for the shape of its room: a scene
/// is composed anew for a narrow one, which a clip cannot do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loop {
    Wide,
    Narrow,
}

impl Loop {
    /// The clip as the desk names it.
    pub fn from_key(key: &str) -> Option<Loop> {
        [Loop::Wide, Loop::Narrow]
            .into_iter()
            .find(|it| it.key() == key)
    }

    pub fn key(self) -> &'static str {
        match self {
            Loop::Wide => "loop",
            Loop::Narrow => "loop-narrow",
        }
    }
}

/// A world's paintings, each once it has come.
#[derive(Clone, Default)]
pub struct Paintings {
    pub tile: Option<Arc<RenderImage>>,
    pub band: Option<Arc<RenderImage>>,
    pub rows: [Option<Arc<RenderImage>>; Place::ROWS],
    pub stage: Option<Arc<RenderImage>>,
}

impl Paintings {
    pub fn set(&mut self, place: Place, image: Arc<RenderImage>) {
        match place {
            Place::Tile => self.tile = Some(image),
            Place::Band => self.band = Some(image),
            Place::Row(n) => {
                if let Some(slot) = self.rows.get_mut(n) {
                    *slot = Some(image)
                }
            }
            Place::Stage => self.stage = Some(image),
        }
    }
}

/// The world's name at the head of the answer: its size, the room between
/// its letters (in ems) and whether it stands in capitals.
#[derive(Clone, Debug, PartialEq)]
pub struct NameStyle {
    pub size: Option<f32>,
    pub track: f32,
    pub upper: bool,
}

#[derive(Clone)]
pub struct World {
    pub name: String,
    bg: Hsla,
    surface: Hsla,
    raised: Hsla,
    divider: Hsla,
    text: Hsla,
    text2: Hsla,
    dim: Hsla,
    selection: Hsla,
    /// Its own light, which takes action and focus; none keeps the theme's.
    light: Option<Hsla>,
    /// The first of its faces installed here; none installed leaves the
    /// theme's.
    display: Option<&'static str>,
    display_weight: Option<FontWeight>,
    reading: Option<&'static str>,
    read: Option<f32>,
    /// The size of an ask's title in the answer.
    pub title: Option<f32>,
    pub name_style: NameStyle,
    /// The places the desk has a painting for, to be fetched.
    pub places: Vec<Place>,
    /// The clips the desk has of its stage, fetched once one is to move.
    pub loops: Vec<Loop>,
    pub paintings: Paintings,
    /// What moves over its painting, if anything.
    pub air: Option<crate::air::Air>,
}

impl World {
    /// The world a desk gave, its faces found among `installed`. A desk
    /// that gives no colours, or one that does not read, has no world: its
    /// asks wear the theme.
    pub fn of(given: &WorldGiven, installed: &[String]) -> Option<World> {
        let [surface, raised, divider, text, dim] = [
            &given.ground,
            &given.raised,
            &given.line,
            &given.ink,
            &given.dim,
        ]
        .map(|c| hex(c));
        let (surface, raised, divider, text, dim) = (surface?, raised?, divider?, text?, dim?);
        // A colour it gives must read; one it leaves out is made from the rest.
        let more = |c: &str| (!c.is_empty()).then(|| hex(c)).map(|c| c.ok_or(()));
        let bg = more(&given.bg).transpose().ok()?.unwrap_or(surface);
        let text2 = more(&given.text2)
            .transpose()
            .ok()?
            .unwrap_or(mix(text, dim, TEXT2));
        let light = more(&given.light).transpose().ok()?;
        let selection = match given.selection.as_str() {
            "" => rgba(text, SELECTION),
            s => hex_alpha(s)?,
        };
        let face = |faces: &[String]| {
            faces
                .iter()
                .find(|f| installed.iter().any(|i| i == *f))
                .map(|f| interned(f))
        };
        let (bg, surface, raised) = (rgb(bg), rgb(surface), rgb(raised));
        let grounds = [bg, surface, raised];
        let text = rgb(text);
        Some(World {
            name: given.name.clone(),
            bg,
            surface,
            raised,
            divider: rgb(divider),
            text: readable(text, text, &grounds),
            text2: readable(rgb(text2), text, &grounds),
            dim: readable(rgb(dim), text, &grounds),
            selection,
            light: light.map(|l| readable(rgb(l), text, &grounds)),
            display: face(&given.display),
            display_weight: given.display_weight.map(|w| FontWeight(w as f32)),
            reading: face(&given.reading),
            read: given.read,
            title: given.title,
            name_style: NameStyle {
                size: given.name_size,
                track: given.name_track.unwrap_or(0.),
                upper: given.name_upper,
            },
            places: given
                .paintings
                .iter()
                .filter_map(|p| Place::from_key(p))
                .collect(),
            loops: (given.paintings.iter())
                .filter_map(|p| Loop::from_key(p))
                .collect(),
            paintings: Paintings::default(),
            air: crate::air::Air::from_key(&given.air),
        })
    }

    /// `t` in this world: its grounds, line, inks, selection, light and
    /// faces, and `t`'s four state colours.
    pub fn theme(&self, t: &Theme) -> Theme {
        let mut w = t.clone();
        w.light = luminance(self.surface) > 0.5;
        w.bg = self.bg;
        w.surface = self.surface;
        w.raised = self.raised;
        w.divider = self.divider;
        w.text = self.text;
        w.text2 = self.text2;
        w.dim = self.dim;
        w.selection = self.selection;
        if let Some(l) = self.light {
            w.accent = l;
        }
        // A picture is judged on grey, never on a world's colour.
        w.term_bg = rgb(crate::tokens::JUDGED_ON);
        if let Some(f) = self.display {
            w.ty.display = f;
        }
        if let Some(weight) = self.display_weight {
            w.ty.display_weight = weight;
        }
        if let Some(f) = self.reading {
            w.ty.reading = f;
        }
        if let Some(r) = self.read {
            w.ty.read = r;
        }
        w
    }

    /// The clip for a stage at rest of this size: the narrow one where there
    /// is one and the room is narrow, else the wide one, cut like the still.
    pub fn loop_for(&self, (w, h): (f32, f32)) -> Option<Loop> {
        let has = |it: Loop| self.loops.contains(&it).then_some(it);
        let is_narrow = w < h * crate::tokens::REST_NARROW;
        has(Loop::Narrow).filter(|_| is_narrow).or(has(Loop::Wide))
    }

    /// Its display face, for its name and an ask's title; none installed
    /// leaves the theme's.
    pub fn display(&self) -> Option<SharedString> {
        self.display.map(SharedString::from)
    }

    /// The slice of its row painting the row of ask `id` shows: always the
    /// same for one ask, so a run of one world's asks does not repeat.
    pub fn row_painting(&self, id: &str) -> Option<&Arc<RenderImage>> {
        let rows: Vec<_> = self.paintings.rows.iter().flatten().collect();
        if rows.is_empty() {
            return None;
        }
        Some(rows[row_slice(id, rows.len())])
    }
}

/// Which of `n` slices ask `id` takes, the same on every run.
pub fn row_slice(id: &str, n: usize) -> usize {
    let h = id
        .bytes()
        .fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    h as usize % n.max(1)
}

/// `ink`, lifted towards `text` until it reads on each of `grounds`.
fn readable(ink: Hsla, text: Hsla, grounds: &[Hsla]) -> Hsla {
    let reads = |c: Hsla| grounds.iter().all(|g| contrast(c, *g) >= READS);
    let mut c = ink;
    for step in 1..=10 {
        if reads(c) {
            break;
        }
        c = blend(ink, text, step as f32 / 10.);
    }
    c
}

fn blend(a: Hsla, b: Hsla, share: f32) -> Hsla {
    let (a, b) = (gpui::Rgba::from(a), gpui::Rgba::from(b));
    let m = |x: f32, y: f32| x + (y - x) * share;
    gpui::Rgba {
        r: m(a.r, b.r),
        g: m(a.g, b.g),
        b: m(a.b, b.b),
        a: 1.,
    }
    .into()
}

/// A face's name as the theme holds it, kept once for the app's life:
/// a handful of names, one per world.
fn interned(name: &str) -> &'static str {
    static FACES: Mutex<Vec<&'static str>> = Mutex::new(vec![]);
    let mut faces = FACES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(f) = faces.iter().find(|f| **f == name) {
        return f;
    }
    let f: &'static str = Box::leak(name.to_string().into_boxed_str());
    faces.push(f);
    f
}

/// `#rrggbb` as a colour.
fn hex(c: &str) -> Option<u32> {
    let digits = c.strip_prefix('#').filter(|d| d.len() == 6)?;
    u32::from_str_radix(digits, 16).ok()
}

/// `#rrggbb` or `#rrggbbaa` as a colour.
fn hex_alpha(c: &str) -> Option<Hsla> {
    let digits = c.strip_prefix('#')?;
    match digits.len() {
        6 => hex(c).map(rgb),
        8 => {
            let v = u32::from_str_radix(digits, 16).ok()?;
            Some(rgba(v >> 8, (v & 0xff) as f32 / 255.))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn given() -> WorldGiven {
        WorldGiven {
            name: "Korpi".into(),
            bg: "#0a110d".into(),
            ground: "#0f1913".into(),
            raised: "#16241b".into(),
            line: "#2b3d2f".into(),
            ink: "#eee7d3".into(),
            text2: "#c1bb9f".into(),
            dim: "#879279".into(),
            selection: "#eee7d338".into(),
            light: "#f2b66a".into(),
            display: vec!["Palatino Linotype".into(), "EB Garamond".into()],
            display_weight: Some(400),
            reading: vec!["EB Garamond".into()],
            read: Some(17.5),
            title: Some(30.),
            name_size: Some(34.),
            name_track: Some(0.02),
            name_upper: false,
            paintings: vec!["tile".into(), "row2".into(), "wall".into()],
            air: "mist".into(),
        }
    }

    #[test]
    fn a_world_is_a_whole_theme_and_keeps_the_states() {
        assert_eq!(
            World::of(&given(), &[]).unwrap().air,
            Some(crate::air::Air::Mist)
        );
        let w = World::of(&given(), &["Arial".into(), "EB Garamond".into()]).unwrap();
        let t = Theme::default();
        let in_world = w.theme(&t);
        let c = |h: u32| rgb(h);
        assert_eq!(
            (
                in_world.bg,
                in_world.surface,
                in_world.raised,
                in_world.divider
            ),
            (c(0x0a110d), c(0x0f1913), c(0x16241b), c(0x2b3d2f))
        );
        assert_eq!(
            (in_world.text, in_world.text2, in_world.dim),
            (c(0xeee7d3), c(0xc1bb9f), c(0x879279))
        );
        let ink = 0xeee7d3;
        assert_eq!(in_world.selection, rgba(ink, 0x38 as f32 / 255.));
        assert_eq!(in_world.accent, c(0xf2b66a), "its light takes action");
        assert_eq!(
            (in_world.ty.display, in_world.ty.reading),
            ("EB Garamond", "EB Garamond")
        );
        assert_eq!(in_world.ty.display_weight, FontWeight(400.));
        assert_eq!(in_world.ty.read, 17.5);
        assert_eq!(
            (
                in_world.needs,
                in_world.done,
                in_world.error,
                in_world.running
            ),
            (t.needs, t.done, t.error, t.running)
        );
        assert!(!in_world.light);
        assert_eq!(w.places, [Place::Tile, Place::Row(1)]);
    }

    #[test]
    fn a_world_that_gives_less_keeps_the_theme_s_faces_and_light() {
        let bare = WorldGiven {
            bg: String::new(),
            text2: String::new(),
            selection: String::new(),
            light: String::new(),
            reading: vec![],
            display_weight: None,
            read: None,
            ..given()
        };
        let w = World::of(&bare, &[]).unwrap();
        let t = Theme::default();
        let in_world = w.theme(&t);
        assert_eq!(in_world.bg, in_world.surface);
        assert_eq!(in_world.accent, t.accent);
        assert_eq!(
            (in_world.ty.display, in_world.ty.reading, in_world.ty.read),
            (t.ty.display, t.ty.reading, t.ty.read)
        );
        assert!(w.display().is_none());
    }

    #[test]
    fn a_world_s_words_always_read() {
        // A dim and a light too close to the ground are lifted until they
        // read at AA on every ground.
        let murky = WorldGiven {
            dim: "#2a3a2e".into(),
            light: "#203020".into(),
            ..given()
        };
        let t = World::of(&murky, &[]).unwrap().theme(&Theme::default());
        for g in [t.bg, t.surface, t.raised] {
            for ink in [t.text, t.text2, t.dim, t.accent] {
                assert!(contrast(ink, g) >= READS, "{ink:?} on {g:?}");
            }
        }
    }

    #[test]
    fn a_desk_without_colours_or_with_one_unread_has_no_world() {
        assert!(World::of(&WorldGiven::default(), &[]).is_none());
        for bad in [
            WorldGiven {
                ink: "white".into(),
                ..given()
            },
            WorldGiven {
                light: "gold".into(),
                ..given()
            },
            WorldGiven {
                selection: "#fff".into(),
                ..given()
            },
        ] {
            assert!(World::of(&bad, &[]).is_none());
        }
    }

    #[test]
    fn a_row_keeps_its_slice() {
        // The same ask takes the same slice on every run, whatever else
        // is listed: written down here, so a change of hash shows.
        let slices: Vec<usize> = ["AH1", "AH2", "AH3", "KQ17", "Q208", "PQ4"]
            .iter()
            .map(|id| row_slice(id, 3))
            .collect();
        assert_eq!(slices, [1, 0, 2, 1, 2, 1]);
        assert!(slices.iter().all(|s| *s < 3));
    }
}
