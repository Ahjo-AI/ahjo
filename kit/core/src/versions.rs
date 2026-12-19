//! Ahjo's versions: each deploy to the user's machine is one, an annotated
//! Git tag `v<N>` on the deployed commit whose message is its notes, written
//! for the user (`skills/change-ahjo/deploy`). A build carries the versions
//! its commit reaches; its own number is the one on its commit, if any. The
//! build itself (`0.0.1+<commit>`) stays what Update compares.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// One deploy.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
pub struct Version {
    /// Counts the deploys: version 13 is `Ahjo 13`.
    pub number: u32,
    /// The deployed commit's first seven characters.
    pub commit: String,
    /// When it was deployed, `2026-12-14`.
    pub date: String,
    /// What moved, one change a line.
    pub notes: String,
}

impl Version {
    /// How the user is shown it: `Ahjo 13`.
    pub fn name(&self) -> String {
        name_of(self.number)
    }
}

/// A build as the chrome names it: `Ahjo 13 (0.0.1+8cdb58b)`, or
/// `Ahjo 0.0.1+8cdb58b` for a build that is no version.
pub fn build_name(number: Option<u32>, build: &str) -> String {
    match number {
        Some(n) => format!("{} ({build})", name_of(n)),
        None => format!("Ahjo {build}"),
    }
}

/// How the user is shown version `number`: `Ahjo 13`.
pub fn name_of(number: u32) -> String {
    format!("Ahjo {number}")
}

/// The commit a build names (`0.0.1+8cdb58b`), if it names one.
pub fn commit_of(build: &str) -> Option<&str> {
    build
        .split_once('+')
        .map(|(_, c)| c)
        .filter(|c| !c.is_empty())
}

/// The version `build` is, among `versions`.
pub fn of<'a>(versions: &'a [Version], build: &str) -> Option<&'a Version> {
    let commit = commit_of(build)?;
    versions.iter().find(|v| v.commit == commit)
}

/// How `release` stands to `installed` (`0.2.0+abc1234`, a build of a
/// commit), by their dotted numbers, a missing one being 0 (`1.2` is
/// `1.2.0`); `None` when either is not dotted numbers.
pub fn compare(release: &str, installed: &str) -> Option<std::cmp::Ordering> {
    let numbers = |version: &str| -> Option<Vec<u64>> {
        let base = version.split('+').next()?;
        let mut numbers: Vec<u64> = base
            .split('.')
            .map(|part| part.parse().ok())
            .collect::<Option<_>>()?;
        while numbers.last() == Some(&0) {
            numbers.pop();
        }
        Some(numbers)
    };
    Some(numbers(release)?.cmp(&numbers(installed)?))
}

/// The versions after `before` up to and including `now`, newest first:
/// what moved between two builds that are both versions. None when either
/// is not one, so a first start or an untagged build says nothing.
pub fn since<'a>(versions: &'a [Version], before: &str, now: &str) -> Option<Vec<&'a Version>> {
    let (from, to) = (of(versions, before)?.number, of(versions, now)?.number);
    if from >= to {
        return None;
    }
    let mut moved: Vec<_> = versions
        .iter()
        .filter(|v| v.number > from && v.number <= to)
        .collect();
    moved.sort_by_key(|v| std::cmp::Reverse(v.number));
    Some(moved)
}

include!("versions_listing.rs");

/// The versions in a [`LISTING`], newest first: annotated tags `v<N>`
/// only, so no other tag is taken for one.
pub fn parse(listing: &str) -> Vec<Version> {
    let mut all: Vec<Version> = listing
        .split('\x1e')
        .filter_map(|record| {
            let mut field = record.trim_start_matches('\n').split('\x1f');
            let number = field.next()?.strip_prefix('v')?.parse().ok()?;
            let commit = field.next()?;
            let date = field.next()?;
            let notes = field.next()?.trim();
            (commit.len() >= 7).then(|| Version {
                number,
                commit: commit[..7].to_owned(),
                date: date.to_owned(),
                notes: notes.to_owned(),
            })
        })
        .collect();
    all.sort_by_key(|v| std::cmp::Reverse(v.number));
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_is_compared_by_its_numbers_and_a_commit_is_not_one() {
        use std::cmp::Ordering::*;
        assert_eq!(compare("0.2.0", "0.1.9+abc1234"), Some(Greater));
        assert_eq!(compare("0.10.0", "0.9.0"), Some(Greater));
        assert_eq!(compare("0.1.0", "0.1.0+abc1234"), Some(Equal));
        assert_eq!(compare("0.0.9", "0.1.0"), Some(Less));
        assert_eq!(compare("1.2", "1.2.0+abc1234"), Some(Equal));
        assert_eq!(compare("1.2.0.1", "1.2"), Some(Greater));
        assert_eq!(compare("0.2.0-rc1", "0.1.0"), None);
        assert_eq!(
            compare("0.2.0", "build, whose version cannot be read,"),
            None
        );
    }

    fn v(number: u32, commit: &str) -> Version {
        Version {
            number,
            commit: commit.into(),
            date: "2026-12-14".into(),
            notes: format!("note {number}"),
        }
    }

    #[test]
    fn what_moved_is_between_two_versions_and_nothing_else() {
        let all = [v(1, "aaaaaaa"), v(2, "bbbbbbb"), v(3, "ccccccc")];
        let numbers =
            |m: Option<Vec<&Version>>| m.map(|m| m.iter().map(|v| v.number).collect::<Vec<_>>());
        assert_eq!(
            numbers(since(&all, "0.0.1+aaaaaaa", "0.0.1+ccccccc")),
            Some(vec![3, 2])
        );
        assert_eq!(
            of(&all, "0.0.1+bbbbbbb").map(Version::name).as_deref(),
            Some("Ahjo 2")
        );
        // A build that is no version, before or now, says nothing.
        assert_eq!(numbers(since(&all, "0.0.1+fffffff", "0.0.1+ccccccc")), None);
        assert_eq!(numbers(since(&all, "0.0.1+aaaaaaa", "0.0.1+fffffff")), None);
        assert_eq!(numbers(since(&all, "0.0.1", "0.0.1+ccccccc")), None);
        // Nor does one that went back.
        assert_eq!(numbers(since(&all, "0.0.1+ccccccc", "0.0.1+aaaaaaa")), None);
    }

    #[test]
    fn a_listing_reads_as_annotated_v_tags_newest_first() {
        let listing = "v1\x1faaaaaaa1111\x1f2026-12-14\x1fDesk: one\nSwarm: two\n\x1e\n\
                       v2\x1fbbbbbbb2222\x1f2026-12-15\x1fHost: three\n\x1e\n\
                       light\x1f\x1f2026-12-15\x1fnot a version\x1e\n\
                       v3\x1f\x1f2026-12-16\x1fa lightweight tag\x1e\n";
        let all = parse(listing);
        assert_eq!(all.iter().map(|v| v.number).collect::<Vec<_>>(), [2, 1]);
        assert_eq!(all[1].commit, "aaaaaaa");
        assert_eq!(all[1].notes, "Desk: one\nSwarm: two");
        assert!(parse("").is_empty());
    }
}
