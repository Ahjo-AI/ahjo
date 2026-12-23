//! What to reserve for a job of a kind that ran before, from what its kind
//! held. The numbers are lower bounds where the meter's are: it samples a
//! job every two seconds, so it misses the height between two samples.

use serde::{Deserialize, Serialize};

/// A job shorter than this is judged by the peak the kernel kept, which
/// counts file cache too: a few samples miss too much of it.
const SHORT_MS: u64 = 10_000;
/// A kind has an estimate from this many ended jobs on.
const FEWEST: u32 = 3;
const LEAST: u64 = 256 << 20;

/// One ended job, as its samples told it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ended {
    pub lasted_ms: u64,
    /// The most it held that could not be dropped, swap and the files mapped
    /// into its processes with it. Where these were not read at one moment,
    /// the sum of the most of each.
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

/// What is known of a kind: all that an estimate needs of its ended jobs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Kind {
    pub jobs: u32,
    /// The most any of them held.
    pub most: u64,
}

impl Kind {
    pub fn add(&mut self, ended: &Ended) {
        self.jobs = self.jobs.saturating_add(1);
        self.most = self.most.max(ended.held());
    }

    /// Two accounts of the same jobs, each of which may lack some.
    pub fn merge(&mut self, other: Kind) {
        self.jobs = self.jobs.max(other.jobs);
        self.most = self.most.max(other.most);
    }

    /// What to reserve for a job of this kind that may touch `ceiling`: the
    /// largest and a quarter more. `None` while too few have ended.
    pub fn hold(&self, ceiling: u64) -> Option<u64> {
        let with_more = self.most.saturating_add(self.most / 4);
        (self.jobs >= FEWEST).then(|| with_more.max(LEAST).min(ceiling))
    }
}

/// [`Kind::hold`] for a job whose kind's ended jobs are these.
pub fn hold(ended: &[Ended], ceiling: u64) -> Option<u64> {
    let mut kind = Kind::default();
    ended.iter().for_each(|ended| kind.add(ended));
    kind.hold(ceiling)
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
    fn every_earlier_job_counts_however_long_ago() {
        let mut ended = vec![held(4 * GIB)];
        ended.extend([held(GIB); 100]);
        assert_eq!(hold(&ended, 8 * GIB), Some(5 * GIB));
    }

    #[test]
    fn two_accounts_of_the_same_jobs_count_none_twice() {
        let mut kind = Kind { jobs: 2, most: GIB };
        kind.merge(Kind {
            jobs: 1,
            most: 2 * GIB,
        });
        assert_eq!((kind.jobs, kind.most), (2, 2 * GIB));
        kind.merge(kind);
        assert_eq!(kind.hold(8 * GIB), None);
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
