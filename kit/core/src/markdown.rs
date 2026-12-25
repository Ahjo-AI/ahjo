//! Words written as Markdown, as they are read.

/// A line's words without the backslashes that say of a mark that it is a
/// letter, `\#` or `\[`. In code, and before a letter, a backslash is one.
pub fn plain(words: &str) -> String {
    let mut out = String::with_capacity(words.len());
    let (mut rest, mut is_code) = (words.chars().peekable(), false);
    while let Some(c) = rest.next() {
        let mark = rest.next_if(|next| c == '\\' && !is_code && next.is_ascii_punctuation());
        is_code ^= c == '`';
        out.push(mark.unwrap_or(c));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backslash_before_a_mark_goes() {
        assert_eq!(plain(r"\# a \[b\] \\ \n \"), r"# a [b] \ \n \");
        assert_eq!(plain(r"`\#` \` \# `a"), r"`\#` ` # `a");
    }
}
