//! Whose act a new grid is. A session is shared with its other clients, and
//! only the user's own act may size it (`DESIGN.md`, Never disturb the
//! work). What a window held when a node's link opened, or when a command
//! showed Sessions, is found there: it keeps the size it has until the user
//! uses it, changes its room, or shows it. What comes into a window later
//! was put there by the user.
//!
//! A found session that nobody sizes gets a size all the same: at once from
//! the app that sized it before the link went, and from another after a
//! moment, so two apps that come back together do not both size it.

use super::sessions::Key;
use ahjo_terminals_contract::{Session, SizingPane};
use std::collections::HashMap;

/// A window's grid: columns and rows.
pub type Grid = (u16, u16);

/// What a window's paint knows besides its grid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seen {
    pub grid: Grid,
    /// How often the user has acted in this app (`Host::acts`).
    pub acts: u64,
    /// The app's window, across and down.
    pub room: (f32, f32),
}

/// Whether anyone sizes a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sized {
    /// Another client does, or it is not known yet.
    ByAnother,
    /// Nobody does: `ours` was the last to, or is alone.
    ByNobody { ours: bool },
}

impl Sized {
    /// Who sizes `session`, as its node last said on this link (`known`).
    pub fn of(session: &Session, known: bool, ours: bool) -> Self {
        // The node's own client is no other; not counted yet, there may be
        // some.
        let is_alone = session.foreign == Some(0);
        match session.seat {
            None | Some(SizingPane::Mine) if known && is_alone => Self::ByNobody { ours },
            _ => Self::ByAnother,
        }
    }
}

/// What to do with a grid a window's paint holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum May {
    /// Size the session to it.
    Size,
    /// Size it once the grid has held: the user is changing it.
    Settle,
    /// It keeps the size it has.
    Keep,
    /// Ask again in a moment ([`Sizing::waited`]): nobody may size it.
    Wait,
}

#[derive(Default)]
struct Found {
    /// The user's acts when it was found.
    acts: u64,
    /// Its window was in view then: no act since brings it there.
    in_view: bool,
    seen: Option<Seen>,
    /// A moment went by, or goes by, for the app that sized it before.
    wait: Option<bool>,
}

/// The sessions found in the windows that the user has not used since.
#[derive(Default)]
pub struct Sizing(HashMap<Key, Found>);

impl Sizing {
    /// Finds `keys` in the windows, each with whether its window is in view,
    /// the user having acted `acts` times.
    pub fn found(&mut self, keys: impl IntoIterator<Item = (Key, bool)>, acts: u64) {
        let new = |(key, in_view)| {
            (
                key,
                Found {
                    acts,
                    in_view,
                    ..Found::default()
                },
            )
        };
        self.0.extend(keys.into_iter().map(new));
    }

    /// The user shows the windows: every session in them is theirs to size.
    pub fn shown_by_user(&mut self) {
        self.0.clear();
    }

    /// The user clicks or types in `key`. Whether that changes anything.
    pub fn used(&mut self, key: &Key) -> bool {
        self.0.remove(key).is_some()
    }

    /// The moment [`May::Wait`] asked for went by.
    pub fn waited(&mut self, key: &Key) {
        if let Some(found) = self.0.get_mut(key) {
            found.wait = Some(true);
        }
    }

    /// Whether session `key` may have the grid its window's paint holds.
    /// `claimed`: this app sized it on this link already.
    pub fn may(&mut self, key: &Key, now: Seen, sized: Sized, claimed: bool) -> May {
        let Some(found) = self.0.get_mut(key) else {
            return May::Size;
        };
        let before = found.seen;
        match found.seen {
            // Its window came into view by an act since it was found. One in
            // view all along is only painted late, as its node lists it.
            None if !found.in_view && now.acts != found.acts => {
                self.0.remove(key);
                return May::Size;
            }
            // An app the user has not touched yet takes its own size as it
            // starts: that is no act of theirs.
            Some(seen)
                if seen.grid != now.grid
                    && (seen.acts != now.acts || (seen.room != now.room && now.acts > 0)) =>
            {
                self.0.remove(key);
                return May::Settle;
            }
            Some(seen) if seen.grid == now.grid || seen.room != now.room => {}
            _ => found.seen = Some(now),
        }
        match sized {
            // Nobody else is there to disturb: it follows the app's window.
            Sized::ByNobody { .. } if claimed => match before {
                Some(seen) if seen.grid != now.grid && seen.room != now.room => {
                    found.seen = Some(now);
                    May::Settle
                }
                _ => May::Keep,
            },
            Sized::ByNobody { ours: true } => May::Size,
            Sized::ByNobody { ours: false } => match found.wait {
                Some(true) => May::Size,
                Some(false) => May::Keep,
                None => {
                    found.wait = Some(false);
                    May::Wait
                }
            },
            Sized::ByAnother => May::Keep,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OTHER: Sized = Sized::ByAnother;
    const ROOM: (f32, f32) = (1440., 900.);

    fn key(name: &str) -> Key {
        Key {
            node: "n".into(),
            user: String::new(),
            name: name.into(),
        }
    }

    fn seen(cols: u16, acts: u64) -> Seen {
        Seen {
            grid: (cols, 40),
            acts,
            room: ROOM,
        }
    }

    /// Sessions `a` and `b`, found when the user had acted 3 times.
    fn found() -> Sizing {
        let mut sizing = Sizing::default();
        sizing.found([(key("a"), false), (key("b"), false)], 3);
        sizing
    }

    #[test]
    fn what_is_found_keeps_its_size_until_the_user_acts_on_it() {
        let mut s = found();
        let (a, b) = (key("a"), key("b"));
        assert_eq!(s.may(&a, seen(100, 3), OTHER, false), May::Keep);
        assert_eq!(s.may(&b, seen(80, 3), OTHER, false), May::Keep);
        // An act elsewhere that changes no room of theirs is not one here.
        assert_eq!(s.may(&a, seen(100, 4), OTHER, false), May::Keep);
        // A click or typing in one is that one's.
        assert!(s.used(&a) && !s.used(&a));
        assert_eq!(s.may(&a, seen(100, 5), OTHER, false), May::Size);
        assert_eq!(s.may(&b, seen(80, 5), OTHER, false), May::Keep);
        // Room changed by an act is the user's, once it has settled.
        assert_eq!(s.may(&b, seen(60, 6), OTHER, true), May::Settle);
        assert_eq!(s.may(&b, seen(50, 6), OTHER, true), May::Size);
    }

    #[test]
    fn what_the_user_brings_into_view_is_theirs_to_size() {
        let mut s = found();
        assert_eq!(s.may(&key("new"), seen(100, 3), OTHER, false), May::Size);
        assert_eq!(s.may(&key("a"), seen(100, 4), OTHER, false), May::Size);
        s.shown_by_user();
        assert_eq!(s.may(&key("b"), seen(80, 3), OTHER, false), May::Size);
    }

    #[test]
    fn an_app_taking_its_own_size_as_it_starts_is_no_act() {
        let mut s = Sizing::default();
        let a = key("a");
        s.found([(a.clone(), true)], 0);
        let at = |cols, room| Seen {
            grid: (cols, 40),
            acts: 0,
            room,
        };
        assert_eq!(s.may(&a, at(80, (800., 600.)), OTHER, false), May::Keep);
        assert_eq!(s.may(&a, at(100, ROOM), OTHER, false), May::Keep);
        assert_eq!(s.may(&a, at(90, ROOM), OTHER, false), May::Keep);
        // One it sizes, with nobody else there, follows it.
        let mut s = Sizing::default();
        s.found([(a.clone(), true)], 0);
        let free = Sized::ByNobody { ours: true };
        assert_eq!(s.may(&a, at(80, (800., 600.)), free, false), May::Size);
        assert_eq!(s.may(&a, at(100, ROOM), free, true), May::Settle);
        assert_eq!(s.may(&a, at(100, ROOM), free, true), May::Keep);
    }

    /// A node that starts again lists its sessions a moment after its link
    /// opens: an act meanwhile is no act on the ones in view.
    #[test]
    fn an_act_before_the_first_list_is_not_on_what_was_in_view() {
        let mut s = Sizing::default();
        s.found([(key("a"), true), (key("hidden"), false)], 3);
        assert_eq!(s.may(&key("a"), seen(100, 4), OTHER, false), May::Keep);
        assert_eq!(s.may(&key("a"), seen(100, 5), OTHER, false), May::Keep);
        assert_eq!(s.may(&key("hidden"), seen(100, 4), OTHER, false), May::Size);
    }

    #[test]
    fn a_session_nobody_sizes_gets_a_size_from_one_app() {
        let (mut s, a) = (found(), key("a"));
        let free = |ours| Sized::ByNobody { ours };
        let now = seen(100, 3);
        // The app that sized it before does at once, another in a moment.
        assert_eq!(s.may(&a, now, free(true), false), May::Size);
        assert_eq!(s.may(&a, now, free(false), false), May::Wait);
        assert_eq!(s.may(&a, now, free(false), false), May::Keep, "waiting");
        s.waited(&a);
        assert_eq!(s.may(&a, now, OTHER, false), May::Keep, "another was first");
        assert_eq!(s.may(&a, now, free(false), false), May::Size);
        // One this app sizes keeps that, however the windows are now.
        assert_eq!(s.may(&a, seen(60, 3), free(true), true), May::Keep);
    }

    #[test]
    fn who_sizes_a_session_is_known_once_its_node_says() {
        let mut session = Session::default();
        assert_eq!(Sized::of(&session, true, true), OTHER, "not counted yet");
        session.foreign = Some(0);
        let free = Sized::ByNobody { ours: true };
        assert_eq!(Sized::of(&session, true, true), free);
        assert_eq!(Sized::of(&session, false, true), OTHER);
        session.seat = Some(SizingPane::Other);
        assert_eq!(Sized::of(&session, true, true), OTHER);
        (session.seat, session.foreign) = (None, Some(1));
        assert_eq!(Sized::of(&session, true, true), OTHER, "a phone's tmux");
    }
}
