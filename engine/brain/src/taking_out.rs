//! Taking an original out of the brain for good, which only the user's own
//! command does (AH257). It runs beside the server: the server deletes the
//! page, and this takes the files it named out of the folder of sources and
//! sees that the search index lets go of them.
//!
//! A file goes only when no page names it, archived ones included. That is
//! looked at again once the file is moved aside, and it is put back when a
//! page came meanwhile. Every part may be done again after it was cut off.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::{Arc, LazyLock};
use std::{fs, io};

use ahjo_core::Error;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::folder::Moment;
use crate::front::{Fields, Value, split};
use crate::pages::{self, Files, Pages};
use crate::policy::{self, Policy};
use crate::sources::Unread;
use crate::{Places, index, sources, writes};

/// The fields in which a page names files that the brain keeps.
const NAMING: [&str; 3] = ["blob", "text", "manifest"];

/// How many words in a row, the same on a page and in the original, are
/// words of it.
const RUN: usize = 8;
/// An original with fewer words in all is not looked for.
const FEWEST: usize = 4;

/// What is to be taken out.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Original {
    /// What the user calls it: its page's slug, or how its hash begins.
    pub name: String,
    /// None for a file that no page names.
    pub page: Option<Named>,
    /// The hashes of its files: the original, the text made from it, a list.
    pub hashes: Vec<String>,
    /// The other pages with words of it, or with its hash.
    pub quoted: Vec<String>,
    /// The files whose words could not be looked for on other pages.
    pub uncompared: Uncompared,
    /// Where it was before it was put in, as its page says.
    pub origin: String,
}

/// Files, by their hashes, with why their words could not be looked for.
pub type Uncompared = Vec<(String, Why)>;

/// Why the words of a file could not be looked for on other pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    Missing,
    /// It is of a kind that is not read as text.
    NoText,
    Short,
    Large,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Named {
    pub path: String,
    pub version: String,
}

/// An original with what the user is to know before it goes.
#[derive(Debug)]
pub struct Found {
    pub original: Original,
    /// The pages that link to its page or have a relationship with it.
    pub linked_from: Vec<String>,
    /// The files that are there, by their names in the store, with their
    /// sizes.
    pub files: Vec<(String, u64)>,
    /// The hashes that other pages name, with those pages: they stay.
    pub stay: BTreeMap<String, Vec<String>>,
}

/// The original that `name` means: a page, by any of its names, or the hash
/// of a file. Nothing is changed.
pub fn find(places: &Places, name: &str) -> Result<Found, Error> {
    index::is_letting_go(&places.index)?;
    let now = moment(places)?;
    let naming = naming(&places.pages)?;
    let hash = name.trim().to_lowercase();
    let path = match is_hash(&hash) {
        false => Some(writes::one(&now, name)?),
        true => match naming.get(&hash).map(Vec::as_slice) {
            None => None,
            Some([path]) => Some(path.clone()),
            Some(paths) => {
                return Err(refused(format!(
                    "several pages name this file; take out one of them by its own name:\n{}",
                    paths.join("\n")
                )));
            }
        },
    };
    let Some(path) = path else {
        let hashes = vec![hash];
        let files = present(places, &hashes, &naming)?;
        let (quoted, uncompared) = quoting(places, &hashes, None)?;
        return Ok(Found {
            files,
            original: Original {
                name: hashes[0][..SHORT].to_owned(),
                page: None,
                hashes,
                quoted,
                uncompared,
                origin: String::new(),
            },
            linked_from: Vec::new(),
            stay: BTreeMap::new(),
        });
    };
    let page = now.pages.at(&path).ok_or_else(|| {
        refused(format!(
            "{path} names this file and is no page of the brain; delete it by hand first"
        ))
    })?;
    let (_, bytes) =
        pages::read(&places.pages.join(&path)).map_err(|error| unread(&path, error))?;
    let text = String::from_utf8_lossy(&bytes);
    let hashes = named_by(&path, &text)?;
    let mut stay = BTreeMap::new();
    for hash in &hashes {
        let mut others = naming.get(hash).cloned().unwrap_or_default();
        others.retain(|other| *other != path);
        if !others.is_empty() {
            stay.insert(hash.clone(), others);
        }
    }
    let mut linked: BTreeSet<String> = (now.pages.linking_to(&page.slug).into_iter())
        .map(|other| other.path.clone())
        .chain((now.pages.edges_to(&page.slug).into_iter()).map(|edge| edge.from.path.clone()))
        .collect();
    linked.remove(&path);
    let files = present(places, &hashes, &naming)?;
    let (quoted, uncompared) = quoting(places, &hashes, Some(&path))?;
    Ok(Found {
        files,
        original: Original {
            name: page.slug.clone(),
            page: Some(Named {
                version: writes::version(&bytes),
                path,
            }),
            hashes,
            quoted,
            uncompared,
            origin: Fields::read(&split(&text)).one("origin_path"),
        },
        linked_from: linked.into_iter().collect(),
        stay,
    })
}

/// Whether the page is there as it was when it was found; none when no file
/// is at its path.
pub fn is_unchanged(places: &Places, page: &Named) -> Result<Option<bool>, Error> {
    match pages::read(&places.pages.join(&page.path)) {
        Ok((_, bytes)) => Ok(Some(writes::version(&bytes) == page.version)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(unread(&page.path, error)),
    }
}

/// Where the page of `original` is now that nothing is at its path: a page of
/// the same name, or one that names all its files. `known` are the pages that
/// named some of them before. With it, whether pages name them all, so that
/// nothing of it could be deleted as it stands.
pub fn moved(
    places: &Places,
    original: &Original,
    known: &[String],
) -> Result<Option<(String, bool)>, Error> {
    let naming = naming(&places.pages)?;
    let of = |hash: &String| naming.get(hash).map_or(&[][..], Vec::as_slice);
    let is_all = original.hashes.iter().all(|hash| !of(hash).is_empty());
    let is_named_so = |path: &String| {
        let name = path.rsplit('/').next().unwrap_or(path);
        name.strip_suffix(".md") == Some(&original.name)
    };
    let mut now: Vec<(bool, &String)> = (original.hashes.iter().flat_map(of))
        .filter(|path| !known.contains(path))
        .filter(|path| {
            is_named_so(path) || (original.hashes.iter()).all(|hash| of(hash).contains(path))
        })
        .map(|path| (!is_named_so(path), path))
        .collect();
    now.sort();
    Ok(now.first().map(|(_, path)| ((*path).clone(), is_all)))
}

/// The pages that name one of its files and are not among `known`, those that
/// did before.
pub fn named_since(
    places: &Places,
    original: &Original,
    known: &[String],
) -> Result<Vec<String>, Error> {
    let naming = naming(&places.pages)?;
    let now: BTreeSet<&String> = (original.hashes.iter())
        .filter_map(|hash| naming.get(hash))
        .flatten()
        .filter(|path| !known.contains(path))
        .collect();
    Ok(now.into_iter().cloned().collect())
}

/// Where else the older versions of the pages are, as a person says it.
pub fn elsewhere(places: &Places) -> &'static str {
    let listed = std::process::Command::new("git")
        .arg("-C")
        .arg(&places.pages)
        .args(["config", "--get-regexp", r"^remote\..*\.url$"])
        .stdin(std::process::Stdio::null())
        .output();
    match listed.map(|listed| String::from_utf8_lossy(&listed.stdout).to_lowercase()) {
        Ok(remotes) if remotes.is_empty() => "here",
        Ok(remotes) if remotes.contains("github.com") => "here and on GitHub",
        _ => "here and wherever the pages are sent",
    }
}

/// What still holds the original, apart from the files that `stay` with the
/// pages that name them. Empty when it is taken out.
pub fn remains(
    places: &Places,
    original: &Original,
    stay: &BTreeMap<String, Vec<String>>,
) -> Result<Vec<String>, Error> {
    let naming = naming(&places.pages)?;
    let mut found = BTreeSet::new();
    for hash in &original.hashes {
        let told = stay.get(hash).map_or(&[][..], Vec::as_slice);
        let now = naming.get(hash).map_or(&[][..], Vec::as_slice);
        let new = now.iter().filter(|page| !told.contains(page));
        found.extend(new.map(|page| format!("the page {page}")));
        if now.is_empty() {
            let files = sources::left(&places.sources, hash)
                .map_err(|error| Error::new("source_failed", error.to_string()))?;
            found.extend((files.iter()).map(|file| format!("the file {}", file.display())));
        }
    }
    let staying = pages_of(stay);
    if index::holds(&places.index, &gone(places, original, &staying))? {
        found.insert("the search index".to_owned());
    }
    Ok(found.into_iter().collect())
}

fn pages_of(stay: &BTreeMap<String, Vec<String>>) -> BTreeSet<String> {
    stay.values().flatten().cloned().collect()
}

fn gone<'a>(
    places: &Places,
    original: &'a Original,
    stay: &'a BTreeSet<String>,
) -> index::Gone<'a> {
    let page = original.page.as_ref();
    index::Gone {
        // Another page may have come to be at its path.
        place: page
            .filter(|page| !places.pages.join(&page.path).exists())
            .map(|page| page.path.as_str()),
        hashes: &original.hashes,
        stay,
    }
}

/// Deletes the files with these hashes, but for those that a page names. Says
/// which stay, each with the pages that name it.
pub fn delete_files(
    places: &Places,
    hashes: &[String],
) -> Result<BTreeMap<String, Vec<String>>, Error> {
    let failed = |error: io::Error| {
        let message = format!("{}: {error}", places.sources.display());
        Error::new("source_failed", message)
    };
    // Its disk may be away: then nothing there is no sign that it is deleted.
    if !places.sources.join("sha256").is_dir() {
        return Err(failed(io::Error::other("no originals are kept here")));
    }
    let staying = || -> Result<BTreeMap<String, Vec<String>>, Error> {
        let mut naming = naming(&places.pages)?;
        naming.retain(|hash, _| hashes.contains(hash));
        Ok(naming)
    };
    let before = staying()?;
    for hash in hashes.iter().filter(|hash| !before.contains_key(*hash)) {
        sources::set_aside(&places.sources, hash).map_err(failed)?;
        at("aside");
    }
    let stay = match staying() {
        Ok(stay) => stay,
        Err(error) => {
            // Nobody can tell whether a page names them.
            for hash in hashes {
                sources::put_back(&places.sources, hash).map_err(failed)?;
            }
            return Err(error);
        }
    };
    for hash in hashes {
        match stay.get(hash) {
            Some(pages) => {
                if sources::put_back(&places.sources, hash).map_err(failed)? {
                    for page in pages {
                        sources::read_again(&places.pages.join(page))
                            .map_err(|error| unread(page, error))?;
                    }
                }
            }
            None => sources::remove_aside(&places.sources, hash).map_err(failed)?,
        }
        at("removed");
    }
    Ok(stay)
}

/// Which file the search index is.
pub fn index(places: &Places) -> Result<String, Error> {
    index::which(&places.index)
}

/// Returns once the search index holds nothing of the page that is gone, nor
/// of its files, and what it held is written over on the disk.
pub fn empty_index(
    places: &Places,
    original: &Original,
    stay: &BTreeMap<String, Vec<String>>,
) -> Result<(), Error> {
    let staying = pages_of(stay);
    index::let_go(&places.index, &gone(places, original, &staying))
}

/// In a debug build a test ends the process at this point, as a kill does.
#[cfg(debug_assertions)]
pub fn at(point: &str) {
    if std::env::var("BRAIN_TAKING_OUT_ENDS_AT").is_ok_and(|end| end == point) {
        #[cfg(unix)]
        // SAFETY: a signal to this very process, which nothing here outlives.
        unsafe {
            libc::kill(libc::getpid(), libc::SIGKILL);
        }
        std::process::abort();
    }
}

#[cfg(not(debug_assertions))]
pub fn at(_point: &str) {}

/// How much of a hash the user types for a file that no page names.
const SHORT: usize = 12;

fn refused(message: String) -> Error {
    Error::new("refused", message)
}

fn unread(path: &str, why: impl std::fmt::Display) -> Error {
    let message =
        format!("{path} cannot be read ({why}), so nobody can tell which files and pages it names");
    Error::new("unreadable_page", message)
}

fn is_hash(word: &str) -> bool {
    word.len() == 64 && word.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The brain as its files stand. One that does not read stops all of this:
/// it may link to the page.
fn moment(places: &Places) -> Result<Moment, Error> {
    let file = places.pages.join(policy::FILE);
    let policy_text = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => places.policy.clone(),
        Err(error) => return Err(unread(policy::FILE, error)),
    };
    let policy = Policy::read(&policy_text).map_err(|error| unread(policy::FILE, error))?;
    let policy = Arc::new(policy);
    let files = Files::default().look(&places.pages, &policy, None)?;
    if let Some((path, why)) = files.faults().next() {
        return Err(unread(path, why));
    }
    let pages = Pages::of(&files, &policy);
    if let Some((page, why)) = (pages.iter()).find_map(|page| Some((page, page.fault.as_ref()?))) {
        return Err(unread(&page.path, why));
    }
    Ok(Moment {
        policy_text,
        policy,
        policy_fault: None,
        files,
        pages,
    })
}

/// The hashes of the files that the page at `path` names, the original's
/// first.
fn named_by(path: &str, text: &str) -> Result<Vec<String>, Error> {
    let fields = Fields::read(&split(text));
    let mut hashes: Vec<String> = Vec::new();
    for field in NAMING {
        for named in fields.many(field) {
            let file = named.rsplit(['/', '\\']).next().unwrap_or_default();
            let hash = file.split('.').next().unwrap_or_default().to_lowercase();
            if !is_hash(&hash) {
                return Err(refused(format!(
                    "the {field} of {path} names no file that the brain keeps: {named}"
                )));
            }
            let said = fields.many("sha256");
            if field == "blob" && said.iter().any(|said| said.to_lowercase() != hash) {
                return Err(refused(format!(
                    "{path} names one file and gives the fingerprint of another; mend the page first"
                )));
            }
            if !hashes.contains(&hash) {
                hashes.push(hash);
            }
        }
    }
    match hashes.is_empty() {
        true => Err(refused(format!(
            "{path} names no original that the brain keeps; brain delete deletes a page"
        ))),
        false => Ok(hashes),
    }
}

/// Every hash by which a page names a file, with the paths of those pages.
/// More than the brain's own pages are looked through, and a page whose
/// front matter does not read names whatever hash is in it: a file too many
/// stays, never one too few.
fn naming(root: &Path) -> Result<BTreeMap<String, Vec<String>>, Error> {
    static LINE: LazyLock<Regex> = LazyLock::new(|| {
        let names = NAMING.join("|");
        Regex::new(&format!(r#"(?im)^\s*["']?(?:{names})["']?\s*:.*$"#)).unwrap()
    });
    static HASH: LazyLock<Regex> = LazyLock::new(|| Regex::new("(?i)[0-9a-f]{64}").unwrap());
    let mut all: BTreeMap<String, Vec<String>> = BTreeMap::new();
    each_page(root, |path, text| {
        let split = split(text);
        let mut said: Vec<String> = Vec::new();
        match split.is_open {
            true => said.push(text.to_owned()),
            false => {
                said.extend(
                    LINE.find_iter(split.front)
                        .map(|line| line.as_str().to_owned()),
                );
                let fields = Fields::read(&split);
                let named = fields.iter().filter(|(name, _)| {
                    NAMING
                        .iter()
                        .any(|naming| name.eq_ignore_ascii_case(naming))
                });
                said.extend(named.flat_map(|(_, value)| match value {
                    Value::One(one) => vec![one.clone()],
                    Value::Many(many) => many.clone(),
                }));
            }
        }
        let hashes: BTreeSet<String> = (said.iter())
            .flat_map(|said| HASH.find_iter(said))
            .map(|hash| hash.as_str().to_lowercase())
            .collect();
        for hash in hashes {
            all.entry(hash).or_default().push(path.to_owned());
        }
    })?;
    Ok(all)
}

/// Reads every Markdown file under `root` that is in no hidden folder, in the
/// order of their paths.
fn each_page(root: &Path, mut read: impl FnMut(&str, &str)) -> Result<(), Error> {
    let mut folders = vec![String::new()];
    while let Some(folder) = folders.pop() {
        let mut files = Vec::new();
        let entries = fs::read_dir(root.join(&folder)).map_err(|error| unread(&folder, error))?;
        for entry in entries {
            let entry = entry.map_err(|error| unread(&folder, error))?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let path = match folder.is_empty() {
                true => name.to_string(),
                false => format!("{folder}/{name}"),
            };
            let kind = entry.file_type().map_err(|error| unread(&path, error))?;
            if name.starts_with('.') {
                continue;
            }
            match kind.is_dir() {
                true => folders.push(path),
                false if kind.is_file() && name.to_lowercase().ends_with(".md") => {
                    files.push((path, entry.path()));
                }
                false => {}
            }
        }
        files.sort();
        folders.sort_by(|a, b| b.cmp(a));
        for (path, file) in files {
            match pages::read(&file) {
                Ok((_, bytes)) => read(&path, &String::from_utf8_lossy(&bytes)),
                // Deleted since it was listed.
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(unread(&path, error)),
            }
        }
    }
    Ok(())
}

/// The files that are there.
///
/// With none, the backup alone may hold them, or the settings name another
/// folder than theirs: refuses when that has nothing else that pages name.
fn present(
    places: &Places,
    hashes: &[String],
    naming: &BTreeMap<String, Vec<String>>,
) -> Result<Vec<(String, u64)>, Error> {
    let sources = &places.sources;
    let mut files = Vec::new();
    for hash in hashes {
        let found = sources::of_hash(sources, hash)
            .map_err(|error| Error::new("source_failed", error.to_string()))?;
        for file in found {
            let size = file.metadata().map_or(0, |found| found.len());
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            files.push((name.into_owned(), size));
        }
    }
    if files.is_empty() {
        let mut others = (naming.keys())
            .filter(|hash| !hashes.contains(hash))
            .peekable();
        let is_theirs = sources.join("sha256").is_dir()
            && (others.peek().is_none()
                || others.any(|hash| {
                    sources::of_hash(sources, hash).is_ok_and(|found| !found.is_empty())
                }));
        if !is_theirs {
            return Err(refused(format!(
                "the original {}… is not in the folder of originals, {}, and nothing else is there \
                 that the pages name, so the settings may name the wrong folder",
                &hashes[0][..SHORT],
                sources.display()
            )));
        }
    }
    Ok(files)
}

/// The pages but for the one at `own` that have words of the files, or a hash
/// of one; and the files whose words could not be compared.
fn quoting(
    places: &Places,
    hashes: &[String],
    own: Option<&str>,
) -> Result<(Vec<String>, Uncompared), Error> {
    let mut uncompared = Vec::new();
    let mut runs: HashSet<u64> = HashSet::new();
    let mut lengths: BTreeSet<usize> = BTreeSet::new();
    for hash in hashes {
        let files = sources::of_hash(&places.sources, hash)
            .map_err(|error| Error::new("source_failed", error.to_string()))?;
        let mut why = Some(Why::Missing);
        for file in &files {
            why = match sources::text_of(file).map(|text| words(&text)) {
                Ok(words) if words.len() >= FEWEST => {
                    let length = words.len().min(RUN);
                    lengths.insert(length);
                    runs.extend(words.windows(length).map(run));
                    None
                }
                Ok(_) => Some(Why::Short),
                Err(Unread::Binary) => Some(Why::NoText),
                Err(Unread::TooLarge) => Some(Why::Large),
                Err(_) => Some(Why::Missing),
            };
        }
        uncompared.extend(why.map(|why| (hash.clone(), why)));
    }
    if !lengths.is_empty() {
        // The text made from such a file was compared in its stead.
        uncompared.retain(|(_, why)| *why != Why::NoText);
    }
    let mut quoted = Vec::new();
    each_page(&places.pages, |path, text| {
        if own == Some(path) {
            return;
        }
        let text = text.to_lowercase();
        let is_named = hashes.iter().any(|hash| text.contains(hash.as_str()));
        let has_words = || {
            let words = words(&text);
            (lengths.iter())
                .any(|length| (words.windows(*length)).any(|some| runs.contains(&run(some))))
        };
        if is_named || has_words() {
            quoted.push(path.to_owned());
        }
    })?;
    quoted.sort();
    Ok((quoted, uncompared))
}

/// The words of `text`, without case, marks and line breaks.
fn words(text: &str) -> Vec<String> {
    (text.split(|letter: char| !letter.is_alphanumeric()))
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn run(words: &[String]) -> u64 {
    let mut hasher = DefaultHasher::new();
    words.hash(&mut hasher);
    hasher.finish()
}
