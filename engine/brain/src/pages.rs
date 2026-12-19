//! Every page of a brain as its files stand, and what names what.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File, Metadata};
use std::io::{self, ErrorKind, Read};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use ahjo_core::Error;

use crate::links::slug_of_name;
use crate::page::Page;
use crate::policy::{Collection, Policy};
use crate::relation::Relation;

/// A file as it was when it was read.
#[derive(Clone, Debug, PartialEq)]
struct Stamp {
    size: u64,
    modified: Option<SystemTime>,
    /// The file itself and the last change of anything about it, which a
    /// program that sets the time back does not set.
    identity: (u64, i64, i64),
}

impl Stamp {
    fn of(file: &Metadata) -> Stamp {
        #[cfg(unix)]
        let identity = {
            use std::os::unix::fs::MetadataExt;
            (file.ino(), file.ctime(), file.ctime_nsec())
        };
        #[cfg(not(unix))]
        let identity = (0, 0, 0);
        Stamp {
            size: file.len(),
            modified: file.modified().ok(),
            identity,
        }
    }

    /// Whether a later write must show in the stamp: one within the same
    /// tick of the file system's clock does not.
    fn is_settled(&self, now: SystemTime) -> bool {
        (self.modified)
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > Duration::from_secs(2))
    }
}

/// The bytes of a page's file, with what it was just before.
pub fn read(file: &Path) -> io::Result<(Metadata, Vec<u8>)> {
    let (mut opened, found) = open(file)?;
    let mut bytes = Vec::new();
    opened.read_to_end(&mut bytes)?;
    Ok((found, bytes))
}

/// A file of the brain, open, with what it is. A link put in its place is
/// not followed: it may lead out of the brain.
pub fn open(file: &Path) -> io::Result<(File, Metadata)> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NOFOLLOW);
    #[cfg(windows)]
    {
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        std::os::windows::fs::OpenOptionsExt::custom_flags(
            &mut options,
            FILE_FLAG_OPEN_REPARSE_POINT,
        );
    }
    let opened = options.open(file)?;
    let found = opened.metadata()?;
    if !found.is_file() {
        return Err(ErrorKind::NotFound.into());
    }
    Ok((opened, found))
}

/// The page that a file's bytes are.
fn parsed(path: &str, bytes: &[u8], policy: &Policy) -> Page {
    match std::str::from_utf8(bytes) {
        Ok(text) => Page::read(path, text, policy),
        Err(error) => {
            let line = bytes[..error.valid_up_to()]
                .iter()
                .filter(|byte| **byte == b'\n')
                .count()
                + 1;
            Page::unread(path, format!("is not UTF-8 text (line {line})"), policy)
        }
    }
}

/// What a Markdown file is by its place.
enum Role {
    Page,
    /// Beside a collection's one page, where no reader finds it.
    Stray,
    Other,
}

/// What the file at `path` is, in a folder that holds pages: one at the top
/// in `collection`, if the policy says anything of it.
fn role(path: &str, collection: Option<&Collection>, policy: &Policy) -> Role {
    let parts: Vec<&str> = path.split('/').collect();
    let name = parts[parts.len() - 1];
    if let Some(only) = collection.and_then(|known| known.only.as_deref()) {
        return match parts.as_slice() {
            [_, folder, name] if only.replace("{folder}", folder) == *name => Role::Page,
            [_, _, name] if *name != "README.md" => Role::Stray,
            _ => Role::Other,
        };
    }
    let is_loose_file = match parts.len() {
        1 => policy.collections.is_some(),
        2 => collection.is_some_and(|known| known.entry.is_some()),
        _ => false,
    };
    match name.ends_with(".md") && !is_loose_file {
        true => Role::Page,
        false => Role::Other,
    }
}

/// Whether a file at `path` is a page.
fn is_page(path: &str, policy: &Policy) -> bool {
    let top = path.split_once('/').map(|(top, _)| top);
    let is_hidden = path.split('/').any(|name| name.starts_with('.'));
    let is_ignored = (path.match_indices('/').map(|(at, _)| &path[..at]))
        .chain([path])
        .any(|part| policy.ignore.iter().any(|known| known == part));
    let collection = top.and_then(|top| policy.collection(top).filter(|_| top != policy.archive));
    path.ends_with(".md")
        && !is_hidden
        && !is_ignored
        && top.is_none_or(|top| policy.holds(top))
        && matches!(role(path, collection, policy), Role::Page)
}

/// The files as last read.
#[derive(Default)]
pub struct Files {
    /// By path: the stamp to trust, if any, and the page.
    read: BTreeMap<String, (Option<Stamp>, Arc<Page>)>,
    /// Files that are beside a collection's one page, which no reader finds.
    strays: BTreeSet<String>,
    /// Folders that could not be listed, and why.
    faults: BTreeMap<String, String>,
}

impl Files {
    /// Reads what changed since `self`, and whether anything did. Nothing of
    /// `self` is taken when `policy` is another than it was read with.
    pub fn follow(&self, root: &Path, policy: &Policy) -> Result<(Files, bool), Error> {
        let mut files = Files::default();
        let top = fs::read_dir(root).map_err(|error| {
            Error::new(
                "no_pages_folder",
                format!(
                    "the brain's folder {} cannot be read: {error}",
                    root.display()
                ),
            )
        })?;
        files.list(root, "", top, policy, None, self);
        let is_same = files.strays == self.strays
            && files.faults == self.faults
            && files.read.len() == self.read.len()
            && files.read.iter().all(|(path, (_, page))| {
                (self.read.get(path)).is_some_and(|(_, known)| Arc::ptr_eq(page, known))
            });
        Ok((files, !is_same))
    }

    fn list(
        &mut self,
        root: &Path,
        folder: &str,
        entries: fs::ReadDir,
        policy: &Policy,
        collection: Option<&Collection>,
        before: &Files,
    ) {
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    self.faults.insert(folder.to_owned(), error.to_string());
                    continue;
                }
            };
            // Links into other folders are for people; a dot hides a name.
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                if kind.is_dir() || kind.is_file() {
                    let shown = format!("{folder}/{}", name.to_string_lossy());
                    let shown = shown.trim_start_matches('/').to_owned();
                    self.faults.insert(shown, "its name is not UTF-8".into());
                }
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let path = match folder {
                "" => name.to_owned(),
                folder => format!("{folder}/{name}"),
            };
            let depth = path.matches('/').count();
            if policy.ignore.contains(&path) {
                continue;
            }
            if kind.is_dir() {
                if depth == 0 && !policy.holds(name) {
                    continue;
                }
                let known = match depth {
                    0 => policy.collection(name).filter(|_| name != policy.archive),
                    _ => collection,
                };
                if depth > 1 && known.is_some_and(|known| known.only.is_some()) {
                    continue;
                }
                match fs::read_dir(entry.path()) {
                    Ok(entries) => self.list(root, &path, entries, policy, known, before),
                    Err(error) if error.kind() == ErrorKind::NotFound => {}
                    Err(error) => {
                        self.faults.insert(path, error.to_string());
                    }
                }
                continue;
            }
            if !name.ends_with(".md") {
                continue;
            }
            match role(&path, collection, policy) {
                Role::Page if kind.is_file() => {}
                // A link in the place of the one page is no page either.
                Role::Page if collection.is_none_or(|known| known.only.is_none()) => continue,
                Role::Page | Role::Stray => {
                    self.strays.insert(path);
                    continue;
                }
                Role::Other => continue,
            }
            self.page(root, path, policy, before);
        }
    }

    fn page(&mut self, root: &Path, path: String, policy: &Policy, before: &Files) {
        let file = root.join(&path);
        let now = SystemTime::now();
        let is_there = || fs::symlink_metadata(&file).ok().filter(Metadata::is_file);
        let Some(mut stamp) = is_there().map(|found| Stamp::of(&found)) else {
            return;
        };
        let known = before.read.get(&path);
        if let Some((Some(then), page)) = known
            && *then == stamp
        {
            self.read.insert(path, (Some(stamp), page.clone()));
            return;
        }
        let page = match read(&file) {
            Ok((found, bytes)) => {
                // As it was before it was read: a later write is read again.
                stamp = Stamp::of(&found);
                parsed(&path, &bytes, policy)
            }
            Err(_) if is_there().is_none() => return,
            Err(error) => Page::unread(&path, format!("cannot be read: {error}"), policy),
        };
        let stamp = (page.fault.is_none() && stamp.is_settled(now)).then_some(stamp);
        self.read.insert(path, (stamp, Arc::new(page)));
    }

    /// These, with each file of `paths` as its copy in `copies` is; none when
    /// one has come or gone between the copying and this.
    pub fn copied(&self, copies: &Path, paths: &[String], policy: &Policy) -> Option<Files> {
        let mut files = Files {
            read: self.read.clone(),
            strays: self.strays.clone(),
            faults: self.faults.clone(),
        };
        for path in paths {
            let Some((_, page)) = files.read.get(path) else {
                let copy = fs::symlink_metadata(copies.join(path));
                match copy.is_ok_and(|copy| copy.is_file()) && is_page(path, policy) {
                    true => return None,
                    false => continue,
                }
            };
            let (_, bytes) = read(&copies.join(path)).ok()?;
            let copied = parsed(path, &bytes, policy);
            if copied != **page {
                files.read.insert(path.clone(), (None, Arc::new(copied)));
            }
        }
        Some(files)
    }

    /// Every page that was read, with what tells its file from a later one:
    /// nothing, when a later write might not show.
    pub fn read(&self) -> impl Iterator<Item = (&str, Option<String>, &Arc<Page>)> {
        (self.read.iter()).map(|(path, (stamp, page))| {
            let stamp = stamp.as_ref().map(|stamp| format!("{stamp:?}"));
            (path.as_str(), stamp, page)
        })
    }

    pub fn strays(&self) -> &BTreeSet<String> {
        &self.strays
    }

    pub fn faults(&self) -> &BTreeMap<String, String> {
        &self.faults
    }
}

/// A typed relationship as a page that holds it says.
#[derive(Clone, Debug)]
pub struct Edge {
    pub from: Arc<Page>,
    pub relation: Relation,
    /// Its target as written.
    pub target: String,
    /// The slug of the one page it names.
    pub to: Option<String>,
    /// The slugs it may mean, when it names no one page.
    pub candidates: Vec<String>,
}

/// The pages of one moment, by each name they go by.
#[derive(Default)]
pub struct Pages {
    pages: Vec<Arc<Page>>,
    /// The places in `pages` of each slug. An archived page comes last.
    by_slug: HashMap<String, Vec<usize>>,
    /// The slugs of the current pages each alias is one of, in lowercase.
    by_alias: HashMap<String, BTreeSet<String>>,
    edges: Vec<Edge>,
    /// Per slug, the places of the pages whose text links to it.
    linked_from: HashMap<String, BTreeSet<usize>>,
}

impl Pages {
    pub fn of(files: &Files, policy: &Policy) -> Pages {
        let mut all = Pages {
            pages: files.read.values().map(|(_, page)| page.clone()).collect(),
            ..Pages::default()
        };
        let current_first = (all.pages.iter().enumerate())
            .filter(|(_, page)| !page.is_archived)
            .chain((all.pages.iter().enumerate()).filter(|(_, page)| page.is_archived));
        for (at, page) in current_first {
            all.by_slug.entry(page.slug.clone()).or_default().push(at);
            if page.is_archived {
                continue;
            }
            for alias in &page.aliases {
                let alias = alias.trim().to_lowercase();
                if !alias.is_empty() {
                    let slugs = all.by_alias.entry(alias).or_default();
                    slugs.insert(page.slug.clone());
                }
            }
        }
        for (at, page) in all.pages.iter().enumerate() {
            for link in &page.links {
                if let Ok(slug) = all.named(link) {
                    all.linked_from.entry(slug).or_default().insert(at);
                }
            }
        }
        all.edges = (all.pages.iter())
            .filter(|page| !page.is_archived && !policy.is_inbox(&page.path))
            .flat_map(|page| {
                page.relations.iter().map(|(relation, target)| {
                    let named = all.named(target);
                    Edge {
                        from: page.clone(),
                        relation: *relation,
                        target: target.clone(),
                        to: named.as_ref().ok().cloned(),
                        candidates: named.err().unwrap_or_default(),
                    }
                })
            })
            .collect();
        all
    }

    /// Every page, by path.
    pub fn iter(&self) -> impl Iterator<Item = &Arc<Page>> {
        self.pages.iter()
    }

    pub fn at(&self, path: &str) -> Option<&Arc<Page>> {
        (self.pages)
            .binary_search_by(|page| page.path.as_str().cmp(path))
            .ok()
            .map(|at| &self.pages[at])
    }

    /// The slug a link means: a page's, else that of the one current page it
    /// is an alias of. Else the slugs it may mean.
    pub fn named(&self, target: &str) -> Result<String, Vec<String>> {
        if self.by_slug.contains_key(target) {
            return Ok(target.to_owned());
        }
        let slugs = self.by_alias.get(&target.to_lowercase());
        let mut slugs: Vec<String> = slugs.into_iter().flatten().cloned().collect();
        match slugs.len() {
            1 => Ok(slugs.remove(0)),
            _ => Err(slugs),
        }
    }

    /// The pages of one slug: more than one is a mistake.
    pub fn of_slug(&self, slug: &str) -> impl Iterator<Item = &Arc<Page>> {
        let places = self.by_slug.get(slug).map_or(&[][..], Vec::as_slice);
        places.iter().map(|at| &self.pages[*at])
    }

    pub fn slug(&self, slug: &str) -> Option<&Arc<Page>> {
        self.of_slug(slug).next()
    }

    /// The page a link means.
    pub fn linked(&self, target: &str) -> Option<&Arc<Page>> {
        self.slug(&self.named(target).ok()?)
    }

    pub fn slugs(&self) -> impl Iterator<Item = (&str, &[usize])> {
        (self.by_slug.iter()).map(|(slug, places)| (slug.as_str(), places.as_slice()))
    }

    pub fn place(&self, at: usize) -> &Arc<Page> {
        &self.pages[at]
    }

    /// The pages a person means by `name`: a path, else a slug, else a title
    /// or an alias in any case.
    pub fn meant(&self, name: &str) -> Vec<&Arc<Page>> {
        if let Some(page) = self.at(name.trim()) {
            return vec![page];
        }
        let slug = slug_of_name(name);
        let by_slug: Vec<_> = self.of_slug(slug).collect();
        if !by_slug.is_empty() {
            return by_slug;
        }
        let name = slug.to_lowercase();
        (self.pages.iter())
            .filter(|page| {
                page.title.to_lowercase() == name
                    || (page.aliases.iter()).any(|alias| alias.trim().to_lowercase() == name)
            })
            .collect()
    }

    /// The pages whose text links to `slug`.
    pub fn linking_to(&self, slug: &str) -> impl Iterator<Item = &Arc<Page>> {
        let places = self.linked_from.get(slug).into_iter().flatten();
        places.map(|at| &self.pages[*at])
    }

    /// Every relationship, by the path of the page that holds it.
    pub fn edges(&self) -> &[Edge] {
        &self.edges
    }

    /// Pages that declare an Entity, by type and title. An archived page and
    /// one nobody has placed declare none yet.
    pub fn entities(&self, policy: &Policy) -> Vec<&Arc<Page>> {
        let mut found: Vec<_> = (self.pages.iter())
            .filter(|page| {
                !page.entity.is_empty() && !page.is_archived && !policy.is_inbox(&page.path)
            })
            .collect();
        found.sort_by(|a, b| (&a.entity, &a.title).cmp(&(&b.entity, &b.title)));
        found
    }
}

#[cfg(test)]
mod tests {
    use crate::policy::Policy;

    #[test]
    fn a_path_alone_says_what_the_folder_says_of_it() {
        let dir = tempfile::tempdir().unwrap();
        let policy = "ignore = [\"notes/maps\", \"notes/LIST.md\"]\n\
                      [collections.notes]\n[collections.topics]\nentry = \"topic\"\n\
                      [collections.projects]\nonly = \"project-{folder}.md\"\n";
        let paths = [
            ("notes/a.md", true),
            ("notes/deep/er/a.md", true),
            ("notes/a.txt", false),
            ("notes/maps/a.md", false),
            ("notes/LIST.md", false),
            ("notes/.hidden/a.md", false),
            ("notes/.a.md", false),
            ("topics/a.md", false),
            ("topics/boats/a.md", true),
            ("projects/raft/project-raft.md", true),
            ("projects/raft/other.md", false),
            ("projects/raft/README.md", false),
            ("projects/raft/docs/project-docs.md", false),
            ("expired/projects/raft/other.md", true),
            ("elsewhere/a.md", false),
            ("top.md", false),
        ];
        for (policy, known) in [(policy, true), ("", false)] {
            let policy = Policy::read(policy).unwrap();
            for (path, _) in paths {
                let file = dir.path().join(path);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, "# A page\n").unwrap();
            }
            let (files, _) = super::Files::default().follow(dir.path(), &policy).unwrap();
            for (path, is_page) in paths {
                assert_eq!(
                    super::is_page(path, &policy),
                    files.read.contains_key(path),
                    "{path}"
                );
                if known {
                    assert_eq!(super::is_page(path, &policy), is_page, "{path}");
                }
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_the_place_of_a_page_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let (outside, page) = (dir.path().join("outside.md"), dir.path().join("page.md"));
        std::fs::write(&outside, "# Outside").unwrap();
        assert_eq!(super::read(&outside).unwrap().1, b"# Outside");
        std::os::unix::fs::symlink(&outside, &page).unwrap();
        assert!(super::read(&page).is_err());
    }
}
