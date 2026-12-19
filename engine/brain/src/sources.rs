//! The files that source pages were made from, kept in the brain's folder of
//! sources as `sha256/ab/<hash>.<kind>`: each is named by the hash of its
//! bytes, in a folder named by the hash's first two letters.
//!
//! A page names its file, and anybody may write a page. So only a file in
//! that folder whose bytes have the hash in its name is read, no link is
//! followed, and one that seems to hold a password or a key is left out.

use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use sha2::{Digest, Sha256};

use crate::pages;

/// A larger file is not read.
const MOST_READ: u64 = 5 * 1024 * 1024;
/// How much of a file is searched.
const MOST_TEXT: usize = 300_000;
const TEXT: &[&str] = &[
    "md", "txt", "markdown", "rst", "csv", "tsv", "log", "json", "jsonl", "toml", "yaml", "yml",
    "html", "xml", "vtt", "srt", "py", "js", "diff", "patch",
];

/// The text to search of the stored file `name`, if it may be read.
pub fn text(sources: &Path, name: &str) -> Option<String> {
    let (hash, _) = name.split_once('.')?;
    let (_, kind) = name.rsplit_once('.')?;
    let is_hash = hash.len() == 64
        && hash
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    if !is_hash || name.contains(['/', '\\']) || !TEXT.contains(&kind.to_lowercase().as_str()) {
        return None;
    }
    let store = sources.join("sha256");
    let shelf = store.join(&hash[..2]);
    if ![&store, &shelf]
        .iter()
        .all(|folder| folder.symlink_metadata().is_ok_and(|it| it.is_dir()))
    {
        return None;
    }
    let file = shelf.join(name);
    if file.symlink_metadata().ok()?.len() > MOST_READ {
        return None;
    }
    let (_, bytes) = pages::read(&file).ok()?;
    let found: String = (Sha256::digest(&bytes).iter())
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let text = String::from_utf8_lossy(&bytes);
    if found != hash || holds_secret(&text) {
        return None;
    }
    Some(text[..text.floor_char_boundary(MOST_TEXT)].to_owned())
}

/// Whether `text` seems to hold a password, a token or a private key.
fn holds_secret(text: &str) -> bool {
    static SHAPES: LazyLock<Regex> = LazyLock::new(|| {
        let shapes = [
            r"\bgh[pousr]_[A-Za-z0-9_]{16,}",
            r"\bgithub_pat_[A-Za-z0-9_]{16,}",
            r"\bglpat-[A-Za-z0-9_-]{16,}",
            r"\bxox[abpr]-[A-Za-z0-9-]{10,}",
            r"\bAKIA[A-Z0-9]{16}\b",
            r"\bAIza[0-9A-Za-z_-]{35}\b",
            r"\beyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+",
            r"-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY-----",
            r"(?i:\b[a-z][a-z0-9+.-]*://[^\s/@:]+:[^\s/@]+@[^\s/]+)",
        ];
        Regex::new(&shapes.join("|")).unwrap()
    });
    static KEY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\bsk-((?:proj-)?[A-Za-z0-9_-]{16,})").unwrap());
    static NAMED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r#"(?im)(?:^|[^A-Za-z0-9_-])["']?(?:[A-Za-z0-9_-]+[_-])?"#,
            r"(?:password|passwd|pwd|secret|client_secret|api[_-]?key|access[_-]?key|",
            r"auth[_-]?token|access[_-]?token|refresh[_-]?token|private[_-]?key|token)",
            r#"["']?\s*[:=]\s*"#,
        ))
        .unwrap()
    });
    // SK hynix, the memory maker, is in the addresses of news.
    let is_key = |found: regex::Captures| {
        !(found[1].strip_prefix("hynix")).is_some_and(|rest| {
            !rest.starts_with(|next: char| next.is_alphanumeric() || next == '_')
        })
    };
    if SHAPES.is_match(text) || KEY.captures_iter(text).any(is_key) {
        return true;
    }
    let mut at = 0;
    while let Some(name) = NAMED.find_at(text, at) {
        let value = value(&text[name.end()..]);
        if is_secret(value) {
            return true;
        }
        at = name.end() + value.len();
    }
    false
}

/// The value at the start of `text`: what is quoted, a placeholder in
/// brackets, or all up to a space.
fn value(text: &str) -> &str {
    static VALUE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r#"^(?:("(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*')"#,
            r"|(<[^>\r\n]*>|\$\{[^}\r\n]*\}|\{\{[^\r\n]*?\}\})(?:\s|$)|(\S+))",
        ))
        .unwrap()
    });
    (VALUE.captures(text))
        .and_then(|found| found.iter().skip(1).flatten().next())
        .map_or("", |value| value.as_str())
}

/// Whether a value given to a password's name is one, and not what stands
/// for it in an example, or where it is kept.
fn is_secret(value: &str) -> bool {
    static STANDS_FOR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)^(?:<[^>]*>|\$\{[^}]*\}|\$[A-Za-z_][A-Za-z0-9_]*|\{\{.*\}\}",
            r"|redacted|example|placeholder|your[_-].*|null|true|false|none|undefined",
            r"|process\.env\.[A-Za-z0-9_]+|os\.environ\[.*\]|CONTEXT_[A-Za-z0-9_]*TOKEN",
            r"|(?:\.{0,2}/|~/|[a-z]:[\\/]|[A-Za-z0-9_.-]+/)\S*\.(?:env|pem|key)",
            r"|\.?[A-Za-z0-9_.-]*\.(?:env|pem|key)|\.env)$",
        ))
        .unwrap()
    });
    let value = value.strip_prefix(['"', '\'']).unwrap_or(value);
    let value = value.strip_suffix(['"', '\'']).unwrap_or(value);
    let is_long = (value.split_whitespace()).any(|part| part.chars().count() >= 6);
    let first = value.chars().next();
    let is_one_letter = value.chars().all(|letter| Some(letter) == first);
    is_long && !is_one_letter && !STANDS_FOR.is_match(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_looks_like_a_secret_is_told_from_what_stands_for_one() {
        let ab9 = "Ab9".repeat(10);
        for secret in [
            &format!("sk-{ab9}"),
            &format!("sk-proj-{ab9}"),
            &format!("ghp_{ab9}"),
            &format!("github_pat_{ab9}"),
            &format!("glpat-{ab9}"),
            &format!("xoxb-{ab9}"),
            &format!("AKIA{}", "A9".repeat(8)),
            &format!("AIza{}", "a".repeat(35)),
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.signature",
            "-----BEGIN RSA PRIVATE KEY-----",
            "https://alice:hunter2xyz@example.test",
            "password=abc,def",
            "password: hunter2xyz",
            "\"password\": \"hunter2xyz\"",
            "FOO_TOKEN=abc123456",
            "password=${X} auth-token: abc123456",
            "private_key=abc123456",
        ] {
            assert!(holds_secret(&format!("first\n{secret}")), "{secret}");
        }
        for plain in [
            "rotate the token monthly",
            "never share your password",
            "https://example.test/news/sk-hynix-upgrading-china-plants-make-more-advanced-chips",
            "password: \"\"",
            "password=short",
            "password=<credential>",
            "password={{credential name}}",
            "password=$API_TOKEN",
            "password=xxxxxx",
            "password=your_token",
            "password=process.env.API_TOKEN",
            "password=/tmp/secrets.env",
            "password=certs/private.key",
        ] {
            assert!(!holds_secret(plain), "{plain}");
        }
    }
}
