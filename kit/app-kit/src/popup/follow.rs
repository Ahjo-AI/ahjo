//! An open popup moves with the thing it came from (ahjo-fcwk.23): when
//! the page under it is laid out again (the panel opens and the week
//! narrows, a list above it grows), the popup and its outline stand where
//! the thing stands now, not where it stood when it was pressed.
//!
//! Each thing a popup opens from measures itself as it is drawn
//! ([`super::OpensPopup`], [`super::Opener`]) and is known by its place
//! among the elements with ids around it ([`key`]), which stays the same
//! from one frame to the next. Only the things of open popups are kept.
//! A thing moved is drawn where it went, then the popup follows it in the
//! frame after.
//!
//! Two things with one key (siblings with no id of their own, drawn in
//! one frame at two places) cannot be told apart: the popup stays where it opened, as one did before. Nor
//! does a popup move when its thing is no longer drawn.

use super::Spot;
use gpui::{App, Bounds, Pixels, Window, point};
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Default)]
struct Seen {
    /// Where the thing was last drawn, once it has been since its popup
    /// opened.
    at: Option<Bounds<Pixels>>,
    /// Drawn twice in one frame at two places: two things share the key.
    /// (One thing may be laid out twice in a frame, in the same place.)
    shared: bool,
    /// Where it was first drawn since the popup last read it.
    first: Option<Bounds<Pixels>>,
    /// Where the popup last stood it.
    shown: Option<Bounds<Pixels>>,
    /// Another frame asked for since the popup last read it.
    asked: bool,
}

thread_local! {
    /// The things of open popups, by key.
    static FOLLOWED: RefCell<HashMap<u64, Seen>> = RefCell::new(HashMap::new());
}

/// Called as a thing a popup opens from is drawn, at `bounds`: its key,
/// and, when an open popup follows it and it moved, another frame asked
/// for, for the popup to stand by it.
pub(crate) fn drawn(bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) -> u64 {
    let key = window.with_global_id("popup-thing".into(), |id, _| {
        let mut h = DefaultHasher::new();
        id.hash(&mut h);
        h.finish()
    });
    let moved = FOLLOWED.with_borrow_mut(|f| {
        let Some(seen) = f.get_mut(&key) else {
            return false;
        };
        match seen.first {
            Some(first) if first != bounds => seen.shared = true,
            Some(_) => {}
            None => seen.first = Some(bounds),
        }
        seen.at = Some(bounds);
        // Once a frame at most, and never for a key two things share, so
        // nothing asks for frames without end.
        let ask = !seen.shared && !seen.asked && seen.shown.is_some_and(|s| s != bounds);
        seen.asked |= ask;
        ask
    });
    if moved {
        window.defer(cx, |window, _| window.refresh());
    }
    key
}

/// Where `spot` stands now: moved as far as its thing has since the
/// popup opened. Called as the popups are drawn, once a frame.
pub(crate) fn now(spot: Spot) -> Spot {
    let (Some(key), Some(was)) = (spot.follows, spot.thing) else {
        return spot;
    };
    let at = FOLLOWED.with_borrow_mut(|f| {
        let seen = f.entry(key).or_default();
        seen.first = None;
        seen.asked = false;
        let at = seen.at.filter(|_| !seen.shared);
        seen.shown = Some(at.unwrap_or(was));
        at
    });
    match at {
        Some(at) => {
            let moved = at.origin - was.origin;
            Spot {
                thing: Some(at),
                at: point(spot.at.x + moved.x, spot.at.y + moved.y),
                ..spot
            }
        }
        None => spot,
    }
}

/// Keeps only the things these spots follow, the open popups'.
pub(crate) fn keep(spots: impl IntoIterator<Item = Spot>) {
    let open: Vec<u64> = spots.into_iter().filter_map(|s| s.follows).collect();
    FOLLOWED.with_borrow_mut(|f| f.retain(|k, _| open.contains(k)));
}
