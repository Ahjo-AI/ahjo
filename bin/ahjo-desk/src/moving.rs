//! What moves when the Desk, not the user, puts another ask in front: after
//! Send, Drop, Answered elsewhere and Undo (`DESIGN.md`; AH144). His answer
//! is thrown to the foot of the list, the next ask's card opens out of its
//! row into the column, and the list closes up behind the answered one.
//!
//! Only what is painted moves. Every part is laid out, and takes the pointer
//! and the keyboard, where it comes to rest, from the first frame; so what
//! the gesture ends at is what a snap draws. Where things stood before is
//! what the last frame drawn wrote down ([`Places`]).

use crate::app::{DeskApp, Key, List};
use crate::tokens;
use ahjo_app_kit::theme::{Theme, alpha};
use gpui::{
    AnyElement, App, BorderStyle, Bounds, BoxShadow, Context, Div, Element, ElementId,
    GlobalElementId, Hsla, InspectorElementId, IntoElement, LayoutId, ParentElement, Pixels, Point,
    RenderImage, Still, Styled, Window, canvas, point, px, quad, size,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub type Place = Bounds<Pixels>;

/// Where the parts a gesture moves between were laid out last.
#[derive(Clone, Default)]
pub struct Places {
    pub rows: HashMap<Key, Place>,
    /// The list's rows show within this.
    pub list: Option<Place>,
    /// Where he writes.
    pub words: Option<Place>,
    /// The ask's words, above his answer.
    pub read: Option<Place>,
    /// Where his last answer's card rests at the foot of the list.
    pub rest: Option<Place>,
    /// That card on its way, and its line that he typed or chose.
    pub card: Option<Place>,
    pub line: Option<Place>,
    /// The pictures.
    pub stage: Option<Place>,
    /// The ask in front, and the desk whose painting stood where the
    /// pictures go when it had none.
    pub front: Option<Key>,
    pub painted: Option<usize>,
}

pub type Seen = Rc<RefCell<Places>>;

/// How his last answer's card comes to the foot of the list.
#[derive(Clone, Copy, PartialEq)]
pub enum Card {
    Stays,
    /// From where he wrote it.
    Thrown,
    /// Down into its place.
    Down,
}

pub struct Gesture {
    started: Instant,
    before: Rc<Places>,
    /// Another ask opens; else only the list moves.
    opens: bool,
    card: Card,
    old_pictures: Option<Rc<Still>>,
    /// Its first frame is made: the window shows them no more.
    begun: bool,
}

/// How far a gesture is as a frame is drawn.
#[derive(Clone)]
pub struct Moment {
    pub before: Rc<Places>,
    pub opens: bool,
    pub card: Card,
    /// Of [`tokens::OPEN_MS`], and where the throw is then.
    pub open: f32,
    pub thrown: f32,
    /// Where the list's spring is.
    pub list: f32,
    /// Where a card coming down is.
    pub down: f32,
}

fn share(since: Duration, after: u64, of: u64) -> f32 {
    let since = since.saturating_sub(Duration::from_millis(after));
    (since.as_secs_f32() / Duration::from_millis(of).as_secs_f32()).min(1.)
}

/// A critically damped spring thrown at its goal.
fn throw(at: f32) -> f32 {
    let (k, a) = tokens::OPEN_THROW;
    let f = |u: f32| 1. - (1. + a * k * u) * (-k * u).exp();
    f(at) / f(1.)
}

/// A spring at rest let go.
pub fn settle(k: f32, at: f32) -> f32 {
    let f = |u: f32| 1. - (1. + k * u) * (-k * u).exp();
    f(at) / f(1.)
}

/// A spring that passes its goal a little.
fn spring(damping: f32, at: f32) -> f32 {
    if at >= 1. {
        return 1.;
    }
    let w = 500f32.ln() / damping;
    let wd = w * (1. - damping * damping).sqrt();
    let turn = (wd * at).cos() + damping * w / wd * (wd * at).sin();
    1. - (-damping * w * at).exp() * turn
}

/// How far `at` is from `from` to `to`.
pub fn fade(at: f32, from: f32, to: f32) -> f32 {
    ((at - from) / (to - from)).clamp(0., 1.)
}

fn between(a: Pixels, b: Pixels, p: f32) -> Pixels {
    a + (b - a) * p
}

fn on_the_way(a: Place, b: Place, p: f32) -> Place {
    Bounds {
        origin: point(
            between(a.origin.x, b.origin.x, p),
            between(a.origin.y, b.origin.y, p),
        ),
        size: size(
            between(a.size.width, b.size.width, p),
            between(a.size.height, b.size.height, p),
        ),
    }
}

impl Gesture {
    const LONGEST: u64 = tokens::CARD_DOWN_AFTER_MS + tokens::CARD_DOWN_MS;

    fn left(&self, now: Instant) -> Duration {
        let long = match self.card {
            Card::Down => Self::LONGEST,
            _ if self.opens => tokens::OPEN_MS,
            _ => tokens::LIST_MS,
        };
        Duration::from_millis(long).saturating_sub(now - self.started)
    }

    fn moment(&self, now: Instant) -> Option<Moment> {
        if self.left(now).is_zero() {
            return None;
        }
        let since = now - self.started;
        let open = share(since, 0, tokens::OPEN_MS);
        let down = share(since, tokens::CARD_DOWN_AFTER_MS, tokens::CARD_DOWN_MS);
        Some(Moment {
            before: self.before.clone(),
            opens: self.opens,
            card: self.card,
            open,
            thrown: throw(open),
            list: spring(tokens::LIST_DAMPING, share(since, 0, tokens::LIST_MS)),
            down: settle(tokens::COOL_SPRING, down),
        })
    }
}

impl DeskApp {
    /// What is in front now, for a gesture that starts there; none when
    /// nothing is to move: he asked his system for less motion, or the list
    /// and the column are not what the window shows.
    pub(crate) fn gesture_from_here(&mut self, cx: &mut Context<Self>) -> Option<Gesture> {
        ahjo_app_kit::motion::follow_system(cx);
        let shown = self.places.borrow().read.is_some();
        if cx.reduce_motion() || !shown || self.full || self.list != List::Waiting {
            return None;
        }
        Some(Gesture {
            started: cx.background_executor().now(),
            before: Rc::new(self.places.borrow().clone()),
            opens: false,
            card: Card::Stays,
            old_pictures: None,
            begun: false,
        })
    }

    /// Something moves now.
    pub fn is_moving(&self) -> bool {
        self.gesture.is_some()
    }

    /// Lets `gesture` run from the frame drawn next.
    pub(crate) fn begin(&mut self, gesture: Option<Gesture>, opens: bool, card: Card) {
        self.gesture = gesture.map(|gesture| Gesture {
            opens,
            card,
            ..gesture
        });
    }

    /// How long the gesture under way still runs.
    pub(crate) fn gesture_left(&self, cx: &App) -> Duration {
        let now = cx.background_executor().now();
        (self.gesture.as_ref()).map_or(Duration::ZERO, |gesture| gesture.left(now))
    }

    /// The gesture under way as this frame shows it, and another frame asked
    /// for while it lasts. The places are written down anew as it is drawn.
    pub(crate) fn moment(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Moment> {
        let last = self.places.replace(Places::default());
        let now = cx.background_executor().now();
        let moment = self.gesture.as_ref().and_then(|g| g.moment(now));
        match (&moment, &mut self.gesture) {
            (Some(_), Some(gesture)) => {
                window.request_animation_frame();
                // The window still shows what was in front as the first
                // frame is made.
                if gesture.opens
                    && !std::mem::replace(&mut gesture.begun, true)
                    && !self.pictures_dropped
                    && let Some(place) = gesture.before.stage
                {
                    gesture.old_pictures = Some(Rc::new(window.still(place)));
                }
            }
            _ => self.gesture = None,
        }
        // What this frame shows is there.
        self.pictures_dropped = false;
        // His card is thrown from over the empty field: what the field
        // asks for shows once the card is clear of it.
        let over = moment.as_ref().is_some_and(|m| {
            m.card == Card::Thrown
                && match (last.card, last.line, last.words.or(m.before.words)) {
                    (Some(card), Some(line), Some(words)) => {
                        let x = thrown_from(card, line, words).x;
                        let to = if self.config.fold_list {
                            folded_to(card, last.read.map_or(px(0.), |read| read.left()))
                        } else {
                            last.rest.map_or(card.left(), |rest| rest.left())
                        };
                        between(x, to, m.thrown) + card.size.width > words.left()
                    }
                    _ => true,
                }
        });
        let hint = if over { "" } else { &self.words_hint };
        self.words
            .update(cx, |words, _| words.set_placeholder(hint));
        moment
    }

    /// Lets go of `image`, which nothing paints again: the old pictures
    /// going out of sight may hold it.
    pub(crate) fn drop_picture(&mut self, image: Arc<RenderImage>, cx: &mut Context<Self>) {
        self.pictures_dropped = true;
        if let Some(gesture) = &mut self.gesture {
            gesture.old_pictures = None;
        }
        cx.drop_image(image, None);
    }

    /// The pictures of the ask before, going out of sight over the new ones.
    pub(crate) fn old_pictures(&self, moment: Option<&Moment>) -> Option<impl IntoElement + use<>> {
        let (gesture, moment) = (self.gesture.as_ref()?, moment?);
        let still = gesture.old_pictures.clone()?;
        let left = (1. - fade(moment.open, 0., 0.3)).powi(2);
        (left > 0. && !self.same_painting(moment)).then(|| {
            canvas(
                |_, _, _| {},
                move |_, _, window, _| window.paint_still(&still, left),
            )
            .absolute()
            .size_full()
        })
    }

    /// Both asks show the same painting for want of pictures.
    fn same_painting(&self, moment: &Moment) -> bool {
        let now = (self.items().is_empty())
            .then(|| self.current.as_ref().map(|key| key.0))
            .flatten();
        now.is_some() && now == moment.before.painted
    }

    /// `pictures`, coming up as the ask lands.
    pub(crate) fn arriving(&self, moment: Option<&Moment>, pictures: AnyElement) -> Carried {
        let shown = match moment {
            Some(m) if m.opens && !self.same_painting(m) => Some(fade(m.open, 0.5, 1.)),
            _ => None,
        };
        let places = self.places.clone();
        carried(pictures, move |at, window| {
            Some(Carry {
                opacity: shown?,
                ..Carry::still(at, window)
            })
        })
        .seen(move |at| {
            let mut places = places.borrow_mut();
            places.stage = Some(places.stage.map_or(at, |stage| stage.union(&at)));
        })
    }

    /// `row`, that of `key`, on its way to where it rests.
    pub(crate) fn carried_row(&self, moment: Option<&Moment>, key: &Key, row: Div) -> Carried {
        let moment = moment.cloned();
        let (places, at_key) = (self.places.clone(), key.clone());
        let (seen, seen_key) = (self.places.clone(), key.clone());
        carried(row.into_any_element(), move |at, window| {
            let moment = moment.as_ref()?;
            let list = places.borrow().list?;
            let carry = Carry::still(at, window);
            match moment.before.rows.get(&at_key) {
                Some(was) => {
                    let off = (was.top() - at.top()) * (1. - moment.list);
                    (off != px(0.)).then(|| Carry {
                        to: at.origin + point(px(0.), off),
                        within: list,
                        ..carry
                    })
                }
                // Back in the list: it unfolds where the rows part for it.
                None => {
                    let open = moment.list.clamp(0., 1.);
                    let shown = size(at.size.width, at.size.height * open);
                    Some(Carry {
                        within: Bounds::new(at.origin, shown).intersect(&list),
                        opacity: (open * 1.6).min(1.),
                        ..carry
                    })
                }
            }
        })
        .seen(move |at| {
            seen.borrow_mut().rows.insert(seen_key.clone(), at);
        })
    }

    /// How much of a row's words shows: one coming back shows them once the
    /// row in its place has carried its own away.
    pub(crate) fn row_words(moment: Option<&Moment>, key: &Key) -> f32 {
        match moment {
            Some(m) if !m.before.rows.contains_key(key) => fade(m.list, 0.55, 1.),
            _ => 1.,
        }
    }

    /// The grounds of the rows that left the list, folding away under those
    /// that rise into their places: `ground` is a desk's.
    pub(crate) fn rows_gone(
        &self,
        moment: Option<&Moment>,
        listed: &[Key],
        ground: &dyn Fn(usize) -> Option<Hsla>,
    ) -> impl IntoElement + use<> {
        let left: Vec<(Place, Hsla)> = moment
            .iter()
            .flat_map(|m| m.before.rows.iter())
            .filter(|(key, _)| !listed.contains(key))
            .filter_map(|(key, at)| Some((*at, ground(key.0)?)))
            .collect();
        let folded = moment.map_or(1., |m| m.list.clamp(0., 1.));
        let places = self.places.clone();
        canvas(
            move |at, _, _| places.borrow_mut().list = Some(at),
            move |list, _, window, _| {
                for (at, ground) in left {
                    let still = size(at.size.width, at.size.height * (1. - folded));
                    let within = Bounds::new(at.origin, still).intersect(&list);
                    let opacity = 1. - folded * folded;
                    window.paint_moved(at.origin, at.origin, 1., within, opacity, |window| {
                        let radius = px(tokens::CARD_RADIUS);
                        window.paint_quad(gpui::fill(at, ground).corner_radii(radius));
                    });
                }
            },
        )
        .absolute()
        .size_full()
    }

    /// Whether the mark of the ask in front travels between two rows now:
    /// it is drawn over them, and no row wears it.
    pub(crate) fn mark_travels(&self, moment: Option<&Moment>) -> bool {
        moment.is_some_and(|m| {
            let from = (m.before.front.as_ref()).filter(|key| m.before.rows.contains_key(key));
            self.current.is_some() && from.is_some() && from != self.current.as_ref()
        })
    }

    /// The mark of the ask in front, going from the row it was on to the
    /// one it is on, over them.
    pub(crate) fn mark_travelling(
        &self,
        moment: Option<&Moment>,
        ink: Hsla,
    ) -> Option<impl IntoElement + use<>> {
        let moment = moment.filter(|_| self.mark_travels(moment))?;
        let from = *(moment.before.rows).get(moment.before.front.as_ref()?)?;
        let (to, list) = (self.current.clone()?, moment.list);
        let places = self.places.clone();
        Some(
            canvas(
                |_, _, _| {},
                move |within, _, window, _| {
                    let Some(to) = places.borrow().rows.get(&to).copied() else {
                        return;
                    };
                    let at = on_the_way(from, to, list);
                    window.paint_moved(at.origin, at.origin, 1., within, 1., |window| {
                        window.paint_quad(bordered(at, tokens::CARD_RADIUS, None, ink));
                    });
                },
            )
            .absolute()
            .size_full(),
        )
    }

    /// The ask's words as the column shows them, `read`, opening out of the
    /// row of the ask now in front: `face` draws that row, as wide as it
    /// gets.
    pub(crate) fn opening(
        &self,
        t: &Theme,
        moment: Option<&Moment>,
        read: AnyElement,
        face: Option<Div>,
    ) -> Vec<AnyElement> {
        let moment = moment.filter(|m| m.opens);
        let places = self.places.clone();
        let from: Rc<dyn Fn(Place) -> Place> = {
            let (before, front) = (moment.map(|m| m.before.clone()), self.current.clone());
            let (places, folded) = (self.places.clone(), self.config.fold_list);
            Rc::new(move |read| {
                let row = front.as_ref().filter(|_| !folded).and_then(|key| {
                    let was = before.as_ref().and_then(|b| b.rows.get(key).copied());
                    was.or_else(|| places.borrow().rows.get(key).copied())
                });
                row.unwrap_or_else(|| {
                    let (w, h) = tokens::FOLDED_ROW;
                    let top = read.top() + px(tokens::FOLDED_TOP);
                    Bounds::new(point(read.left() - px(w), top), size(px(w), px(h)))
                })
            })
        };
        let folded = self.config.fold_list;
        // With the list away it lives behind the rail's edge: nothing is
        // drawn over the rail.
        let behind = move |card: Place, read: Place| {
            if folded {
                let left = card.left().max(read.left());
                Bounds::from_corners(point(left, card.top()), card.bottom_right())
            } else {
                card
            }
        };
        let Some(Moment { open, thrown, .. }) = moment.cloned() else {
            return vec![
                carried(read, |_, _| None)
                    .seen(move |at| places.borrow_mut().read = Some(at))
                    .into_any_element(),
            ];
        };
        let (ground, edge) = (t.surface, t.accent);
        let card = {
            let (from, places) = (from.clone(), places.clone());
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let Some(read) = places.borrow().read else {
                        return;
                    };
                    let card = on_the_way(from(read), read, thrown);
                    let whole = Bounds::new(Point::default(), window.viewport_size());
                    let within = if folded { behind(whole, read) } else { whole };
                    let (fall, blur, dark) = tokens::OPEN_SHADOW;
                    let radius = tokens::RADIUS * (1. - thrown);
                    window.paint_moved(card.origin, card.origin, 1., within, 1., |window| {
                        let shadow = BoxShadow {
                            color: alpha(gpui::black(), dark * (1. - fade(open, 0.3, 1.))),
                            offset: point(px(0.), px(fall)),
                            blur_radius: px(blur),
                            spread_radius: px(0.),
                            inset: false,
                        };
                        window.paint_drop_shadows(card, px(radius).into(), &[shadow]);
                        let edge = alpha(edge, 1. - fade(open, 0., 0.7));
                        window.paint_quad(bordered(card, radius, Some(ground), edge));
                    });
                },
            )
            .absolute()
            .size_full()
        };
        let words = {
            let from = from.clone();
            carried(read, move |read, _| {
                let card = on_the_way(from(read), read, thrown);
                Some(Carry {
                    from: read.origin,
                    to: card.origin,
                    scale: card.size.width / read.size.width,
                    within: behind(card, read),
                    opacity: fade(open, 0.2, 0.55),
                })
            })
            .seen({
                let places = places.clone();
                move |at| places.borrow_mut().read = Some(at)
            })
        };
        let left = (1. - fade(open, 0., 0.2)).powi(2);
        let face = face.filter(|_| left > 0.).map(|face| {
            let row = (moment.zip(self.current.as_ref()))
                .and_then(|(m, key)| m.before.rows.get(key))
                .map_or(px(tokens::FOLDED_ROW.0), |row| row.size.width);
            let face = carried(face.w(row).into_any_element(), move |at, _| {
                let read = places.borrow().read?;
                let card = on_the_way(from(read), read, thrown);
                Some(Carry {
                    from: at.origin,
                    to: card.origin,
                    scale: card.size.width / at.size.width,
                    within: behind(card, read),
                    opacity: left,
                })
            });
            gpui::div()
                .absolute()
                .top_0()
                .left_0()
                .child(face)
                .into_any_element()
        });
        [card.into_any_element(), words.into_any_element()]
            .into_iter()
            .chain(face)
            .collect()
    }

    /// His last answer's card at the foot of the list, coming down into its
    /// place; one thrown there is out of sight until it lands.
    pub(crate) fn resting_card(&self, moment: Option<&Moment>, card: AnyElement) -> Carried {
        let (kind, down) = moment.map_or((Card::Stays, 1.), |m| (m.card, m.down));
        let places = self.places.clone();
        carried(card, move |at, window| {
            let still = Carry::still(at, window);
            match kind {
                Card::Stays => None,
                Card::Thrown => Some(Carry {
                    opacity: 0.,
                    ..still
                }),
                Card::Down => Some(Carry {
                    to: at.origin - point(px(0.), px(tokens::CARD_DOWN * (1. - down))),
                    opacity: down,
                    ..still
                }),
            }
        })
        .seen(move |at| places.borrow_mut().rest = Some(at))
    }

    /// His answer's card on its way, over everything it passes: to its place
    /// at the foot of the list, or, with the list away, level under the
    /// rail's edge. Drawn after the list, whose place for it it reads.
    pub(crate) fn thrown_card(
        &self,
        t: &Theme,
        moment: Option<&Moment>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let moment = moment.filter(|m| m.card == Card::Thrown)?.clone();
        let card = self.latest_card(t, false, window, cx)?;
        let folded = self.config.fold_list;
        let width = match moment.before.list {
            Some(list) if !folded => list.size.width - px(2. * tokens::LIST_PAD),
            _ => px(tokens::FOLDED_CARD_W),
        };
        let (places, seen) = (self.places.clone(), self.places.clone());
        let card = carried(card, move |at, window| {
            let places = places.borrow();
            let edge = places.read.or(moment.before.read)?.left();
            let from = thrown_from(at, places.line?, moment.before.words?);
            let whole = Carry::still(at, window);
            let (to, within) = if folded {
                let seen = Bounds::from_corners(point(edge, px(0.)), whole.within.bottom_right());
                (point(folded_to(at, edge), from.y), seen)
            } else {
                (places.rest?.origin, whole.within)
            };
            Some(Carry {
                to: point(
                    between(from.x, to.x, moment.thrown),
                    between(from.y, to.y, moment.thrown),
                ),
                within,
                ..whole
            })
        })
        .seen(move |at| seen.borrow_mut().card = Some(at));
        let part = gpui::div().absolute().top_0().left_0().w(width).child(card);
        Some(part.into_any_element())
    }
}

/// Where a card at `card` is thrown from: its `line` lies on `words`.
fn thrown_from(card: Place, line: Place, words: Place) -> Point<Pixels> {
    point(
        words.left() - (line.left() - card.left()),
        words.top() - (line.top() - card.top()),
    )
}

/// How far left a card is thrown with the list away.
fn folded_to(card: Place, edge: Pixels) -> Pixels {
    edge - card.size.width - px(tokens::FOLDED_PAST)
}

fn bordered(at: Place, radius: f32, ground: Option<Hsla>, edge: Hsla) -> gpui::PaintQuad {
    let ground = ground.unwrap_or(gpui::transparent_black());
    quad(at, px(radius), ground, px(1.), edge, BorderStyle::Solid)
}

/// Writes down where what it is put in was laid out.
pub fn measured(write: impl FnOnce(Place) + 'static) -> impl IntoElement {
    canvas(move |at, _, _| write(at), |_, _, _, _| {})
        .absolute()
        .size_full()
}

/// How a part is painted: its point `from` at `to`, this much larger, this
/// much of it showing and none of it outside `within`.
pub struct Carry {
    from: Point<Pixels>,
    to: Point<Pixels>,
    scale: f32,
    within: Place,
    opacity: f32,
}

impl Carry {
    fn still(at: Place, window: &Window) -> Self {
        Self {
            from: at.origin,
            to: at.origin,
            scale: 1.,
            within: Bounds::new(Point::default(), window.viewport_size()),
            opacity: 1.,
        }
    }
}

type How = Box<dyn FnOnce(Place, &mut Window) -> Option<Carry>>;

/// A part laid out where it rests and painted where it is carried.
pub struct Carried {
    part: AnyElement,
    how: Option<How>,
    seen: Option<Box<dyn FnOnce(Place)>>,
}

fn carried(
    part: AnyElement,
    how: impl FnOnce(Place, &mut Window) -> Option<Carry> + 'static,
) -> Carried {
    Carried {
        part,
        how: Some(Box::new(how)),
        seen: None,
    }
}

impl Carried {
    fn seen(mut self, seen: impl FnOnce(Place) + 'static) -> Self {
        self.seen = Some(Box::new(seen));
        self
    }
}

impl IntoElement for Carried {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Carried {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.part.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        at: Place,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(seen) = self.seen.take() {
            seen(at);
        }
        self.part.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        at: Place,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        match self.how.take().and_then(|how| how(at, window)) {
            Some(c) => window.paint_moved(c.from, c.to, c.scale, c.within, c.opacity, |window| {
                self.part.paint(window, cx)
            }),
            None => self.part.paint(window, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_curve_starts_and_ends_at_rest() {
        let curves: [fn(f32) -> f32; 3] = [
            throw,
            |at| settle(tokens::COOL_SPRING, at),
            |at| spring(tokens::LIST_DAMPING, at),
        ];
        for curve in curves {
            assert!(curve(0.).abs() < 1e-4);
            assert!((curve(1.) - 1.).abs() < 1e-4);
        }
    }

    #[test]
    fn a_rows_words_are_gone_before_the_asks_come_up() {
        for step in 0..=300 {
            let at = step as f32 / 300.;
            let (row, ask) = (1. - fade(at, 0., 0.2), fade(at, 0.2, 0.55));
            assert!(row == 0. || ask == 0., "both show at {at}");
        }
    }
}
