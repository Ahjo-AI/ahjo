//! Versions as programs, paths and Debian packages write them, and which
//! of two is newer.

use std::{cmp::Ordering, path::Path};

/// The version in a program's `--version` answer: the first word that
/// starts with a digit (after an optional `v`) and has a dot in it, as in
/// `gh version 2.45.0 (2025-07-18)` or `tmux 3.6a`.
pub(crate) fn in_answer(answer: &str) -> Option<String> {
    answer
        .lines()
        .take(3)
        .flat_map(str::split_whitespace)
        .map(|word| word.trim_end_matches([',', ';', ')', ':']))
        .find_map(version_word)
}

/// The software and version a path carries: the last folder named as a
/// version and the folder before it, as in Homebrew's
/// `Cellar/gh/2.108.0/bin/gh` or `.nvm/versions/node/v22.1.0/bin/node`.
pub(crate) fn in_path(path: &Path) -> Option<(String, String)> {
    let folders: Vec<&str> = path
        .parent()?
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect();
    folders.iter().enumerate().rev().find_map(|(i, folder)| {
        let version = version_word(folder)?;
        Some(((*folders.get(i.checked_sub(1)?)?).to_owned(), version))
    })
}

/// A software's name without its version or the words packagers add:
/// Homebrew's `python@3.15` and Debian's `python3.12` are both `python`,
/// Debian's `python-pip` is `pythonpip`.
pub(crate) fn stem(name: &str) -> String {
    let name = name.split('@').next().unwrap_or(name);
    name.chars()
        .filter(char::is_ascii_alphabetic)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// A Debian package version's upstream part: without the epoch, the
/// distribution's revision, or what `+really` says it is not.
pub(crate) fn upstream(debian: &str) -> String {
    let no_epoch = debian.split_once(':').map_or(debian, |(_, rest)| rest);
    let upstream = no_epoch.rsplit_once('-').map_or(no_epoch, |(up, _)| up);
    let upstream = upstream
        .split_once("+really")
        .map_or(upstream, |(_, really)| really);
    upstream.to_owned()
}

fn version_word(word: &str) -> Option<String> {
    let word = word.strip_prefix('v').unwrap_or(word);
    let numbers = leading_numbers(word);
    (numbers.len() >= 2).then(|| word.to_owned())
}

/// The dotted numbers a version begins with: `3.6a` is `[3, 6]`.
fn leading_numbers(version: &str) -> Vec<u64> {
    let version = version.strip_prefix('v').unwrap_or(version);
    let mut numbers = Vec::new();
    for part in version.split('.') {
        let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
        let Ok(number) = digits.parse() else { break };
        numbers.push(number);
        if digits.len() != part.len() {
            break;
        }
    }
    numbers
}

/// Whether `later` is a newer version than `first`, by their dotted
/// numbers alone: what follows them (a letter, a build) never makes one
/// newer, so a doubtful pair is not called shadowed.
pub(crate) fn is_newer(later: &str, first: &str) -> bool {
    let (later, first) = (leading_numbers(later), leading_numbers(first));
    let length = later.len().max(first.len());
    let at = |numbers: &[u64], i: usize| numbers.get(i).copied().unwrap_or(0);
    (0..length)
        .map(|i| at(&later, i).cmp(&at(&first, i)))
        .find(|order| *order != Ordering::Equal)
        == Some(Ordering::Greater)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_read_from_what_programs_say() {
        let read = |answer: &str| in_answer(answer);
        assert_eq!(
            read("gh version 2.45.0 (2025-07-18 Ubuntu 2.45.0-1ubuntu0.3)\nhttps://x/v2.45.0"),
            Some("2.45.0".into())
        );
        assert_eq!(read("tmux 3.6a"), Some("3.6a".into()));
        assert_eq!(read("v22.23.4"), Some("22.23.4".into()));
        assert_eq!(
            read("Docker version 29.8.2, build 7fc2dff"),
            Some("29.8.2".into())
        );
        assert_eq!(read("codex-cli 0.178.0"), Some("0.178.0".into()));
        assert_eq!(read("2.1.352 (Claude Code)"), Some("2.1.352".into()));
        assert_eq!(read("usage: thing [options]"), None);
    }

    #[test]
    fn versions_are_read_from_paths_and_packages() {
        let path = Path::new("/home/linuxbrew/.linuxbrew/Cellar/icu4c@78/78.3/sbin/icupkg");
        assert_eq!(in_path(path), Some(("icu4c@78".into(), "78.3".into())));
        assert_eq!(stem("python@3.15"), stem("python3.12"));
        assert_ne!(stem("python@3.15"), stem("python-pip"));
        assert_eq!(in_path(Path::new("/usr/bin/python3.12")), None);
        assert_eq!(upstream("5.6.1+really5.4.5-1ubuntu0.4"), "5.4.5");
        assert_eq!(upstream("1:2.45.0-1ubuntu0.3"), "2.45.0");
        assert_eq!(upstream("0.44.1"), "0.44.1");
    }

    #[test]
    fn only_larger_numbers_are_newer() {
        assert!(is_newer("2.108.0", "2.45.0"));
        assert!(!is_newer("2.45.0", "2.108.0"));
        assert!(!is_newer("3.6a", "3.6"));
        assert!(!is_newer("1.2.2+host.2", "1.2.2"));
        assert!(is_newer("1.10", "1.9.9"));
    }
}
