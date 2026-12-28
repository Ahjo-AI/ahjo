//! The times the panel offers in a word, for a prompt sent once: in an
//! hour, tonight, tomorrow morning, and when the session's harness has its
//! limit back.

use ahjo_harness_contract::quota::Quota;
use jiff::civil::{Time, time};
use jiff::{SignedDuration, Timestamp, Unit, Zoned, ZonedRound};

/// When tonight and tomorrow morning are.
pub const TONIGHT: Time = time(20, 0, 0, 0);
pub const MORNING: Time = time(9, 0, 0, 0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quick {
    InHour,
    Tonight,
    Tomorrow,
    /// When the limit resets.
    Reset,
}

impl Quick {
    pub const ALL: [Quick; 4] = [Quick::InHour, Quick::Tonight, Quick::Tomorrow, Quick::Reset];

    pub fn id(self) -> &'static str {
        match self {
            Quick::InHour => "quick-hour",
            Quick::Tonight => "quick-tonight",
            Quick::Tomorrow => "quick-tomorrow",
            Quick::Reset => "quick-reset",
        }
    }

    /// The time it means at `now`, in `now`'s zone; none while it is not to
    /// be offered: tonight once it has come, the reset while none is known.
    pub fn at(self, now: &Zoned, reset: Option<Timestamp>) -> Option<Zoned> {
        let on = |day: jiff::civil::Date, at: Time| {
            day.to_datetime(at).to_zoned(now.time_zone().clone()).ok()
        };
        match self {
            Quick::InHour => now.checked_add(SignedDuration::from_hours(1)).ok(),
            Quick::Tonight => on(now.date(), TONIGHT).filter(|at| at > now),
            Quick::Tomorrow => on(now.date().tomorrow().ok()?, MORNING),
            // A schedule is said in whole minutes: the first that begins
            // after the reset, so the limit is back when it sends.
            Quick::Reset => reset
                .map(|at| at.to_zoned(now.time_zone().clone()))
                .filter(|at| at > now)?
                .round(
                    ZonedRound::new()
                        .smallest(Unit::Minute)
                        .mode(jiff::RoundMode::Floor),
                )
                .ok()?
                .checked_add(SignedDuration::from_mins(1))
                .ok(),
        }
    }
}

/// When a harness can work again as its quota was read: a spent week holds
/// it back longest; else its five hours; its week only where it has no
/// shorter window. None where that window names no coming reset.
pub fn reset_of(quota: &Quota, now: Timestamp) -> Option<Timestamp> {
    let spent_week = quota.week.filter(|w| w.left <= 0.);
    let window = spent_week.or(quota.five_hours).or(quota.week)?;
    let at = Timestamp::from_second(window.resets_at?).ok()?;
    (at > now).then_some(at)
}

/// The harness whose limit a session running `command` spends, by its
/// quota's id, which is also the program's name. agy is not one: it has
/// several accounts and no one reset.
pub fn metered(command: &str) -> Option<&'static str> {
    ["claude", "codex", "grok"]
        .into_iter()
        .find(|harness| *harness == command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_harness_contract::quota::Window;

    fn at(text: &str) -> Zoned {
        text.parse().unwrap()
    }

    #[test]
    fn tonight_is_offered_until_it_has_come() {
        let tonight = Some(at("2026-12-28T20:00[Europe/Helsinki]"));
        let before = at("2026-12-28T19:59:30[Europe/Helsinki]");
        assert_eq!(Quick::Tonight.at(&before, None), tonight);
        let after = at("2026-12-28T20:00[Europe/Helsinki]");
        assert_eq!(Quick::Tonight.at(&after, None), None);
        assert_eq!(
            Quick::Tomorrow.at(&after, None),
            Some(at("2026-12-29T09:00[Europe/Helsinki]"))
        );
        assert_eq!(
            Quick::InHour.at(&after, None),
            Some(at("2026-12-28T21:00[Europe/Helsinki]"))
        );
    }

    #[test]
    fn the_reset_is_sent_at_in_the_minute_after_it() {
        let now = at("2026-12-28T12:00[UTC]");
        let reset = |text: &str| Some(at(text).timestamp());
        assert_eq!(Quick::Reset.at(&now, None), None);
        assert_eq!(Quick::Reset.at(&now, reset("2026-12-28T11:00[UTC]")), None);
        for within in ["2026-12-28T14:20[UTC]", "2026-12-28T14:20:40[UTC]"] {
            assert_eq!(
                Quick::Reset.at(&now, reset(within)),
                Some(at("2026-12-28T14:21[UTC]"))
            );
        }
    }

    #[test]
    fn a_spent_week_is_waited_for_over_the_five_hours() {
        let now = Timestamp::from_second(1_000).unwrap();
        let window = |left: f64, resets_at: i64| {
            Some(Window {
                left,
                resets_at: Some(resets_at),
            })
        };
        let quota = |week, five_hours| Quota {
            week,
            five_hours,
            ..Quota::default()
        };
        let second = |quota: &Quota| reset_of(quota, now).map(Timestamp::as_second);
        assert_eq!(
            second(&quota(window(0., 9_000), window(0., 2_000))),
            Some(9_000)
        );
        assert_eq!(
            second(&quota(window(5., 9_000), window(40., 2_000))),
            Some(2_000)
        );
        assert_eq!(second(&quota(window(5., 9_000), None)), Some(9_000));
        // A window that has not begun, or was read long ago, names none.
        let unbegun = Some(Window {
            left: 100.,
            resets_at: None,
        });
        assert_eq!(second(&quota(window(5., 9_000), unbegun)), None);
        assert_eq!(second(&quota(window(5., 500), None)), None);
    }
}
