pub mod fuzzy;
pub mod paths;
pub mod text_select;

use std::ops::Range;

/// Where `needle` is in `text`, ignoring the case of Latin letters.
pub fn find_all(text: &str, needle: &str) -> Vec<Range<usize>> {
    let n = needle.len();
    if n == 0 {
        return vec![];
    }
    let (hay, pin) = (text.as_bytes(), needle.as_bytes());
    let mut out = vec![];
    let mut at = 0;
    while at + n <= hay.len() {
        if text.is_char_boundary(at)
            && text.is_char_boundary(at + n)
            && hay[at..at + n].eq_ignore_ascii_case(pin)
        {
            out.push(at..at + n);
            at += n;
        } else {
            at += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_ignores_case_and_keeps_to_letters() {
        assert_eq!(find_all("Sky and sky", "sky"), [0..3, 8..11]);
        assert_eq!(find_all("äsky", "sky"), [2..5]);
        assert!(find_all("x", "").is_empty());
    }
}
