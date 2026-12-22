//! What to reserve for a job of a kind that ran before, from what its kind
//! held. The numbers are lower bounds where the meter's are: it samples a
//! job every two seconds, so it misses the height between two samples.

/// A job shorter than this is judged by the peak the kernel kept, which
/// counts file cache too: a few samples miss too much of it.
const SHORT_MS: u64 = 10_000;
/// A kind has an estimate from this many ended jobs on.
const FEWEST: usize = 3;
/// The estimate looks back over this many.
const LATEST: usize = 10;
const LEAST: u64 = 256 << 20;

/// One ended job, as its samples told it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ended {
    pub lasted_ms: u64,
    /// The largest sample of what could not be dropped and the files
    /// mapped into its processes together.
    pub most_held: u64,
    /// `memory.peak`: file cache included.
    pub memory_peak: u64,
    pub ceiling: u64,
    /// It reached its ceiling, or was killed for memory: what it would
    /// have held with more room is not known.
    pub was_held_down: bool,
}

impl Ended {
    fn held(&self) -> u64 {
        if self.was_held_down {
            self.ceiling
        } else if self.lasted_ms < SHORT_MS {
            self.memory_peak
        } else {
            self.most_held
        }
    }
}

/// What to reserve for a job that declared `declared`, from its kind's
/// ended jobs, oldest first. `None` while there are too few: then what it
/// declared is reserved.
pub fn hold(ended: &[Ended], declared: u64) -> Option<u64> {
    if ended.len() < FEWEST {
        return None;
    }
    let latest = &ended[ended.len().saturating_sub(LATEST)..];
    let most = latest.iter().map(Ended::held).max()?;
    Some((most + most / 4).max(LEAST).min(declared))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    fn held(most_held: u64) -> Ended {
        Ended {
            lasted_ms: 60_000,
            most_held,
            memory_peak: 8 * GIB,
            ceiling: 8 * GIB,
            was_held_down: false,
        }
    }

    #[test]
    fn a_kind_reserves_its_largest_with_a_quarter_more() {
        let ended = [held(GIB), held(2 * GIB), held(GIB)];
        assert_eq!(hold(&ended, 8 * GIB), Some(2 * GIB + GIB / 2));
        assert_eq!(
            hold(&ended, 2 * GIB),
            Some(2 * GIB),
            "never over what it asked"
        );
        assert_eq!(hold(&ended[..2], 8 * GIB), None, "two are too few");
        assert_eq!(hold(&[held(0); 3], 8 * GIB), Some(LEAST));
    }

    #[test]
    fn only_the_latest_count() {
        let mut ended = vec![held(4 * GIB)];
        ended.extend([held(GIB); LATEST]);
        assert_eq!(hold(&ended, 8 * GIB), Some(GIB + GIB / 4));
    }

    #[test]
    fn one_held_down_or_too_short_counts_at_more_than_its_samples() {
        let killed = Ended {
            was_held_down: true,
            ceiling: 6 * GIB,
            ..held(GIB)
        };
        let ended = [held(GIB), held(GIB), killed];
        assert_eq!(hold(&ended, 16 * GIB), Some(7 * GIB + GIB / 2));
        let short = Ended {
            lasted_ms: 3_000,
            memory_peak: 2 * GIB,
            ..held(GIB / 8)
        };
        assert_eq!(hold(&[short; 3], 8 * GIB), Some(2 * GIB + GIB / 2));
    }
}
