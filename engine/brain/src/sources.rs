//! The files that source pages were made from, kept in the brain's folder of
//! sources as `sha256/ab/<hash>.<kind>`: each is named by the hash of its
//! bytes, in a folder named by the hash's first two letters.
//!
//! A page names its file, and anybody may write a page. So only a file in
//! that folder whose bytes have the hash in its name is read, no link is
//! followed, and one that seems to hold a password or a key is left out.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use ahjo_core::Error;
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

/// A larger file is named where it is, not copied.
const MOST_COPIED: u64 = 200 * 1024 * 1024;

/// How the stored list of a folder's files ends.
const LIST: &str = ".manifest.tsv";

/// What the page of a source says of it.
pub struct Added {
    /// The hash of a file's bytes; none for what is no file.
    pub hash: Option<String>,
    pub name: String,
    /// How it is kept: blob, external or url.
    pub stored: &'static str,
    pub origin: String,
    pub fields: Vec<(&'static str, String)>,
}

/// Stores what is at `target`, a whole path on this machine or a web address,
/// once by its hash, or says where it is.
pub fn add(sources: &Path, target: &str, is_external: bool) -> Result<Added, Error> {
    static URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^[a-z]+://").unwrap());
    if URL.is_match(target) {
        return Ok(Added {
            hash: None,
            name: (target.trim_end_matches('/').rsplit('/').next())
                .unwrap_or(target)
                .to_owned(),
            stored: "url",
            origin: target.to_owned(),
            fields: Vec::new(),
        });
    }
    let from = Path::new(target);
    let bad = |why: String| Error::new("bad_request", format!("{target}: {why}"));
    if !from.is_absolute() {
        return Err(bad("name the file by its whole path".into()));
    }
    let found = fs::metadata(from).map_err(|error| bad(error.to_string()))?;
    let name = (from.file_name()).map_or_else(String::new, |name| name.to_string_lossy().into());
    let failed = |error: io::Error| Error::new("source_failed", format!("{target}: {error}"));
    let origin = target.to_owned();
    if found.is_dir() {
        let files = listed(from).map_err(failed)?;
        let text: String = (files.iter())
            .map(|(name, bytes)| format!("{bytes}\t{name}\n"))
            .collect();
        let (hash, stored) = store(sources, &mut text.as_bytes(), LIST).map_err(failed)?;
        let bytes: u64 = files.iter().map(|(_, bytes)| bytes).sum();
        return Ok(Added {
            hash: None,
            name,
            stored: "external",
            origin,
            fields: vec![
                ("files", files.len().to_string()),
                ("bytes", bytes.to_string()),
                ("manifest", stored),
                ("manifest_sha256", hash),
            ],
        });
    }
    let mut file = File::open(from).map_err(failed)?;
    let is_external = is_external || found.len() > MOST_COPIED;
    let (hash, stored) = match is_external {
        true => (copied(&mut file, &mut io::sink()).map_err(failed)?, None),
        false => {
            let kind = (from.extension()).map_or_else(String::new, |kind| {
                format!(".{}", kind.to_string_lossy().to_lowercase())
            });
            let (hash, stored) = store(sources, &mut file, &kind).map_err(failed)?;
            (hash, Some(stored))
        }
    };
    let mut fields = vec![("sha256", hash.clone()), ("bytes", found.len().to_string())];
    fields.extend(stored.map(|stored| ("blob", stored)));
    Ok(Added {
        hash: Some(hash),
        name,
        stored: if is_external { "external" } else { "blob" },
        origin,
        fields,
    })
}

/// How the name of a file begins that is on its way into the store.
const ADDING: &str = ".adding-";

/// Puts what `from` gives among the sources, unless it is there, and says its
/// hash and its name there. The hash is of what was stored.
fn store(sources: &Path, from: &mut impl Read, kind: &str) -> io::Result<(String, String)> {
    let store = sources.join("sha256");
    fs::create_dir_all(&store)?;
    let next = Unfinished(store.join(format!("{ADDING}{}", crate::commits::token())));
    let mut file = File::create_new(&next.0)?;
    let hash = copied(from, &mut file)?;
    file.sync_all()?;
    let mut rights = file.metadata()?.permissions();
    rights.set_readonly(true);
    file.set_permissions(rights)?;
    drop(file);
    let name = format!("{hash}{kind}");
    let shelf = store.join(&hash[..2]);
    fs::create_dir_all(&shelf)?;
    // The same bytes are one source whatever their file was called, but the
    // list of a folder is no source by itself.
    let is_list = |name: &str| name.ends_with(LIST);
    for entry in fs::read_dir(&shelf)?.flatten() {
        let known = entry.file_name().to_string_lossy().into_owned();
        if known.split('.').next() == Some(&hash) && is_list(&known) == is_list(&name) {
            return Ok((hash, known));
        }
    }
    match fs::hard_link(&next.0, shelf.join(&name)) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => Err(error),
        _ => Ok((hash, name)),
    }
}

/// Copies all of `from`, and says the hash of it.
fn copied(from: &mut impl Read, to: &mut impl Write) -> io::Result<String> {
    let (mut hash, mut part) = (Sha256::new(), vec![0; 1 << 20]);
    loop {
        match from.read(&mut part)? {
            0 => break,
            count => {
                hash.update(&part[..count]);
                to.write_all(&part[..count])?;
            }
        }
    }
    Ok(hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// A file on its way into the store, removed whatever became of it.
struct Unfinished(PathBuf);

impl Drop for Unfinished {
    fn drop(&mut self) {
        let _ = remove(&self.0);
    }
}

/// Removes a file of the store, which nobody may write.
fn remove(file: &Path) -> io::Result<()> {
    #[cfg(windows)]
    if let Ok(found) = fs::metadata(file) {
        let mut rights = found.permissions();
        #[expect(
            clippy::permissions_set_readonly_false,
            reason = "it opens a file to everyone on Unix, and this is Windows"
        )]
        rights.set_readonly(false);
        let _ = fs::set_permissions(file, rights);
    }
    fs::remove_file(file)
}

/// How the name of a file begins that is on its way out of the store.
const ASIDE: &str = ".taking-out-";
/// After how long a file that was never stored whole is nobody's any more.
const LEFT_BEHIND: Duration = Duration::from_secs(60 * 60);

/// The folder of the files with this hash; none when it is not there.
fn shelf(sources: &Path, hash: &str) -> io::Result<Option<PathBuf>> {
    let store = sources.join("sha256");
    let shelf = store.join(&hash[..2]);
    for folder in [&store, &shelf] {
        match folder.symlink_metadata() {
            Ok(found) if found.is_dir() => {}
            Ok(_) => {
                let what = format!("{} is no folder of the store", folder.display());
                return Err(io::Error::other(what));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        }
    }
    Ok(Some(shelf))
}

/// The files with this hash whose names begin with `before`.
fn on_shelf(sources: &Path, hash: &str, before: &str) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    if let Some(shelf) = shelf(sources, hash)? {
        for entry in fs::read_dir(shelf)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let of = (name.strip_prefix(before)).and_then(|name| name.split('.').next());
            if of == Some(hash) {
                found.push(entry.path());
            }
        }
    }
    found.sort();
    Ok(found)
}

/// The stored files with this hash.
pub fn of_hash(sources: &Path, hash: &str) -> io::Result<Vec<PathBuf>> {
    on_shelf(sources, hash, "")
}

/// Moves the files with this hash aside, where no page finds them.
pub fn set_aside(sources: &Path, hash: &str) -> io::Result<()> {
    for file in of_hash(sources, hash)? {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        fs::rename(&file, file.with_file_name(format!("{ASIDE}{name}")))?;
    }
    synced(sources, hash)
}

/// Puts the files that were moved aside back where they were. Whether there
/// were any.
pub fn put_back(sources: &Path, hash: &str) -> io::Result<bool> {
    let aside = on_shelf(sources, hash, ASIDE)?;
    for file in &aside {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        // One that was stored again meanwhile has the same bytes.
        fs::rename(file, file.with_file_name(&name[ASIDE.len()..]))?;
    }
    synced(sources, hash)?;
    Ok(!aside.is_empty())
}

/// What the store has of this hash under any name, also on its way in or out.
pub fn left(sources: &Path, hash: &str) -> io::Result<Vec<PathBuf>> {
    let mut found = of_hash(sources, hash)?;
    found.extend(on_shelf(sources, hash, ASIDE)?);
    found.extend(adding(sources, hash)?.into_iter().map(|(file, _)| file));
    Ok(found)
}

/// The files with this hash that are on their way into the store, or that a
/// program left so that was cut off, each with its age.
fn adding(sources: &Path, hash: &str) -> io::Result<Vec<(PathBuf, Duration)>> {
    let entries = match fs::read_dir(sources.join("sha256")) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry?;
        if !entry.file_name().to_string_lossy().starts_with(ADDING) {
            continue;
        }
        // One that is stored meanwhile is there under its own name.
        let look = || -> io::Result<Option<Duration>> {
            let is = entry.metadata()?;
            let is_its =
                is.is_file() && copied(&mut File::open(entry.path())?, &mut io::sink())? == hash;
            Ok(is_its.then_some(is.modified()?.elapsed().unwrap_or_default()))
        };
        match look() {
            Ok(age) => found.extend(age.map(|age| (entry.path(), age))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(found)
}

/// Removes the files that were moved aside for good, and what a program that
/// was cut off while it stored the same bytes left of them.
pub fn remove_aside(sources: &Path, hash: &str) -> io::Result<()> {
    for file in on_shelf(sources, hash, ASIDE)? {
        remove(&file)?;
    }
    synced(sources, hash)?;
    for (file, age) in adding(sources, hash)? {
        if age >= LEFT_BEHIND {
            remove(&file)?;
        }
    }
    Ok(())
}

/// What became of the names in a folder is on the disk once this returns.
fn synced(sources: &Path, hash: &str) -> io::Result<()> {
    #[cfg(unix)]
    if let Some(shelf) = shelf(sources, hash)? {
        File::open(shelf)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = (sources, hash);
    Ok(())
}

/// The text of a stored file, whatever it holds.
pub fn text_of(file: &Path) -> Result<String, Unread> {
    let kind = (file.extension()).map_or_else(String::new, |kind| kind.to_string_lossy().into());
    if !is_text(&kind) {
        return Err(Unread::Binary);
    }
    let found = file.metadata().map_err(|_| Unread::Missing)?;
    if found.len() > MOST_READ {
        return Err(Unread::TooLarge);
    }
    let (_, bytes) = pages::read(file).map_err(|_| Unread::Missing)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Has the index look again at a page whose stored file came after it: it goes
/// by when the page was last changed.
pub fn read_again(page: &Path) -> io::Result<()> {
    (File::options().write(true).open(page)?).set_modified(std::time::SystemTime::now())
}

/// Whether the file that a page names `name` is in the store.
pub fn is_stored(sources: &Path, name: &str) -> bool {
    shelved(sources, name).is_some_and(|(file, _)| file.is_file())
}

/// The files in `folder`, however deep, with their sizes, by name.
fn listed(folder: &Path) -> io::Result<Vec<(String, u64)>> {
    let mut files = Vec::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(at) = folders.pop() {
        for entry in fs::read_dir(at)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                folders.push(entry.path());
            } else if kind.is_file() {
                let path = entry.path();
                let name = path.strip_prefix(folder).unwrap_or(&path);
                let parts: Vec<_> = name.iter().map(|part| part.to_string_lossy()).collect();
                files.push((parts.join("/"), entry.metadata()?.len()));
            }
        }
    }
    files.sort();
    Ok(files)
}

/// Why the text of a stored file is not given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unread {
    /// It is not there under the name its page gives.
    Missing,
    /// It is not the file that was stored.
    Corrupt,
    /// It is of no kind that holds text.
    Binary,
    /// It seems to hold a password, a token or a key.
    Secret,
    TooLarge,
}

/// The text to search of the stored file `name`, if it may be read.
pub fn text(sources: &Path, name: &str) -> Option<String> {
    let mut text = read(sources, name).ok()?;
    text.truncate(text.floor_char_boundary(MOST_TEXT));
    Some(text)
}

/// Where the stored file `name` would be, and the hash it is named by. None
/// for what names no file of the store.
fn shelved<'a>(sources: &Path, name: &'a str) -> Option<(PathBuf, &'a str)> {
    let (hash, _) = name.split_once('.')?;
    let is_hash = hash.len() == 64
        && hash
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    if !is_hash || name.contains(['/', '\\']) {
        return None;
    }
    let store = sources.join("sha256");
    let shelf = store.join(&hash[..2]);
    let is_plain = |folder: &PathBuf| folder.symlink_metadata().is_ok_and(|it| it.is_dir());
    ([&store, &shelf].into_iter().all(is_plain)).then(|| (shelf.join(name), hash))
}

/// All the text of the stored file `name`.
pub fn read(sources: &Path, name: &str) -> Result<String, Unread> {
    let (file, hash) = shelved(sources, name).ok_or(Unread::Missing)?;
    let (_, kind) = name.rsplit_once('.').ok_or(Unread::Missing)?;
    if !is_text(kind) {
        return Err(Unread::Binary);
    }
    let found = file.symlink_metadata().map_err(|_| Unread::Missing)?;
    if found.len() > MOST_READ {
        return Err(Unread::TooLarge);
    }
    let (_, bytes) = pages::read(&file).map_err(|_| Unread::Missing)?;
    let found: String = (Sha256::digest(&bytes).iter())
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let text = String::from_utf8_lossy(&bytes);
    if found != hash {
        return Err(Unread::Corrupt);
    }
    match holds_secret(&text) {
        true => Err(Unread::Secret),
        false => Ok(text.into_owned()),
    }
}

/// All the text of the stored file `name`, or none when it is of a kind that
/// holds none; an error when it is not whole.
pub fn whole(sources: &Path, name: &str) -> Result<Option<String>, Error> {
    let stays = |why: &str| Err(Error::new("stays", why));
    match read(sources, name) {
        Ok(text) => Ok(Some(text)),
        Err(Unread::Missing) => stays("its stored file is not there"),
        Err(Unread::Corrupt) => stays("its stored file is not as it was stored"),
        Err(Unread::Secret) => stays("its file seems to hold a password or a key"),
        Err(Unread::TooLarge) => stays("its stored file is too large to be looked through"),
        Err(Unread::Binary) => {
            let found = shelved(sources, name)
                .and_then(|(file, hash)| Some((pages::open(&file).ok()?.0, hash)));
            let Some((mut file, hash)) = found else {
                return stays("its stored file is not there");
            };
            match copied(&mut file, &mut io::sink()) {
                Ok(found) if found == hash => Ok(None),
                _ => stays("its stored file is not as it was stored"),
            }
        }
    }
}

/// Whether a file that ends in `kind` is read as text.
fn is_text(kind: &str) -> bool {
    TEXT.contains(&kind.to_lowercase().as_str())
}

/// Stores `text` as a file called `name` would be, and says its hash and its
/// name among the sources.
pub fn keep(sources: &Path, text: &str, name: &str) -> Result<(String, String), Error> {
    if text.len() as u64 > MOST_READ {
        let most = MOST_READ / (1024 * 1024);
        let message = format!("a source of more than {most} MiB is not read back; split it");
        return Err(Error::new("too_large", message));
    }
    let kind = match name.rsplit_once('.') {
        Some((_, kind)) if is_text(kind) => kind.to_lowercase(),
        _ => "md".into(),
    };
    store(sources, &mut text.as_bytes(), &format!(".{kind}"))
        .map_err(|error| Error::new("source_failed", error.to_string()))
}

/// Whether `text` seems to hold a password, a token or a private key.
pub fn holds_secret(text: &str) -> bool {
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
