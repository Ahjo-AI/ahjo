//! An option's letter, and which option a recommendation names.

/// The letter of the option at a place that brings none of its own.
const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ";

/// Whether the name brings its own letter or number ("B: a place",
/// "2. Vessels"), and which.
pub(crate) fn own_label(name: &str) -> Option<(&str, &str)> {
    let mut chars = name.char_indices();
    let (_, first) = chars.next()?;
    let digits = name
        .char_indices()
        .take_while(|(_, c)| c.is_ascii_digit())
        .count();
    let end = if first.is_ascii_uppercase() {
        1
    } else if (1..=2).contains(&digits) {
        digits
    } else {
        return None;
    };
    let rest = &name[end..];
    let sep = rest.chars().next()?;
    if !matches!(sep, ':' | '.' | ')') {
        return None;
    }
    Some((&name[..end], rest[1..].trim_start()))
}

/// The option's letter as the user sees it: its own when its name brings
/// one, else A, B, C by place.
pub fn letter<'a>(names: &[&'a str], at: usize) -> Option<&'a str> {
    let by_place = || std::str::from_utf8(LETTERS.get(at..=at)?).ok();
    own_label(names[at]).map(|(own, _)| own).or_else(by_place)
}

/// The option's name without the letter it brings.
pub fn label(name: &str) -> &str {
    match own_label(name) {
        Some((_, rest)) if !rest.is_empty() => rest,
        _ => name,
    }
}

/// Which option a recommendation names: the whole name, or its start
/// ("Quiet: keeps the floor readable" names "Quiet"), or its letter
/// ("B: ..."), and only when exactly one option fits.
pub fn recommended(names: &[&str], recommend: &str) -> Option<usize> {
    let r = recommend.trim();
    if r.is_empty() || names.is_empty() {
        return None;
    }
    let fits: Vec<usize> = (0..names.len())
        .filter(|&i| {
            let label = label(names[i]);
            starts(r, names[i]) || starts(r, label)
        })
        .collect();
    if let [one] = fits.as_slice() {
        return Some(*one);
    }
    if fits.len() > 1 {
        // The longest name that fits is the one meant ("Only while
        // holding" over "Only").
        return fits.into_iter().max_by_key(|&i| names[i].len());
    }
    // "B: because" or "B." names option B.
    let (head, sep) = r.split_at(r.char_indices().nth(1).map_or(r.len(), |(i, _)| i));
    if head.len() == 1 && (sep.is_empty() || sep.starts_with([':', '.', ')', ','])) {
        return (0..names.len()).find(|&i| letter(names, i) == Some(head));
    }
    None
}

/// `r` starts with `name` and the name ends there (not "Quietly" for
/// "Quiet").
fn starts(r: &str, name: &str) -> bool {
    let name = name.trim();
    if name.is_empty() || !r.starts_with(name) {
        return false;
    }
    r[name.len()..]
        .chars()
        .next()
        .is_none_or(|c| !c.is_alphanumeric())
}
