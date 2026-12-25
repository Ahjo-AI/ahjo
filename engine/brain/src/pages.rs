//! Every page of a brain as its files stand, and what names what.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{self, File, Metadata};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, ErrorKind, Read as _};
use std::panic::resume_unwind;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ahjo_core::Error;
use imbl::ordmap::DiffItem;
use imbl::ordset::DiffItem as SetItem;
use imbl::{OrdMap, OrdSet};

use crate::links::slug_of_name;
use crate::page::Page;
use crate::policy::{Collection, Policy, is_inside};
use crate::relation::Relation;
use crate::watch::Watch;

/// A file as it was when it was read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stamp {
    size: u64,
    modified: Option<SystemTime>,
    /// The file itself and the last change of anything about it, which a
    /// program that sets the time back does not set.
    identity: (u64, i64, i64),
}

impl Stamp {
    /// As the index keeps it.
    pub fn to_text(self) -> String {
        let nanos = |at: SystemTime| match at.duration_since(UNIX_EPOCH) {
            Ok(after) => after.as_nanos().cast_signed(),
            Err(before) => -before.duration().as_nanos().cast_signed(),
        };
        let modified = self.modified.map_or("-".into(), |at| nanos(at).to_string());
        let (a, b, c) = self.identity;
        format!("{} {modified} {a} {b} {c}", self.size)
    }

    pub fn of_text(text: &str) -> Option<Stamp> {
        let mut parts = text.split(' ');
        let size = parts.next()?.parse().ok()?;
        let modified = match parts.next()? {
            "-" => None,
            nanos => {
                let nanos: i128 = nanos.parse().ok()?;
                let far = |nanos: u128| {
                    let seconds = u64::try_from(nanos / 1_000_000_000).ok()?;
                    let rest = u32::try_from(nanos % 1_000_000_000).ok()?;
                    Some(Duration::new(seconds, rest))
                };
                let far = far(nanos.unsigned_abs())?;
                Some(match nanos < 0 {
                    true => UNIX_EPOCH.checked_sub(far)?,
                    false => UNIX_EPOCH.checked_add(far)?,
                })
            }
        };
        let mut next = || parts.next();
        let identity = (
            next()?.parse().ok()?,
            next()?.parse().ok()?,
            next()?.parse().ok()?,
        );
        Some(Stamp {
            size,
            modified,
            identity,
        })
    }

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
    /// tick of the file system's clock does not. A file dated in the future
    /// has a time no write gives it now.
    fn is_settled(&self, now: SystemTime) -> bool {
        self.modified.is_some_and(|modified| {
            let apart = now.duration_since(modified);
            apart.unwrap_or_else(|ahead| ahead.duration()) > Duration::from_secs(2)
        })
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

/// What the file at `path` is, in a folder that may hold pages.
fn role(path: &str, policy: &Policy) -> Role {
    let collection = collection(path, policy);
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

/// What the policy says of the folder at the top that `path` is in.
fn collection<'a>(path: &str, policy: &'a Policy) -> Option<&'a Collection> {
    let (top, _) = path.split_once('/')?;
    policy.collection(top).filter(|_| top != policy.archive)
}

/// Whether the folder at `path`, in one that may hold pages, may too.
fn is_entered(path: &str, policy: &Policy) -> bool {
    let depth = path.matches('/').count();
    is_shown(path, policy)
        && (depth > 0 || policy.holds(path))
        && (depth < 2 || collection(path, policy).is_none_or(|known| known.only.is_none()))
}

/// A dot hides a name, and the policy ignores some. What tells the gardener
/// what to do is no page, so nothing that writes pages can change it.
fn is_shown(path: &str, policy: &Policy) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let mut hidden = policy.ignore.iter().chain(&policy.tending.instructions);
    !name.starts_with('.') && !hidden.any(|known| known == path)
}

/// Whether all the folders that `path` is in may hold pages.
fn is_within(path: &str, policy: &Policy) -> bool {
    (path.match_indices('/')).all(|(at, _)| is_entered(&path[..at], policy))
}

/// Whether a file at `path` is a page.
pub fn is_page(path: &str, policy: &Policy) -> bool {
    path.ends_with(".md")
        && is_within(path, policy)
        && is_shown(path, policy)
        && matches!(role(path, policy), Role::Page)
}

/// A page as it was read: its file's stamp, when a later write must show in
/// it.
#[derive(Clone, Debug)]
pub struct Read {
    stamp: Option<Stamp>,
    /// When its file was last written.
    modified: Option<SystemTime>,
    pub page: Arc<Page>,
}

/// Each reading is another: what is not in [`Page`] may have changed.
impl PartialEq for Read {
    fn eq(&self, other: &Read) -> bool {
        self.stamp == other.stamp && Arc::ptr_eq(&self.page, &other.page)
    }
}

impl Read {
    pub fn stamp(&self) -> Option<Stamp> {
        self.stamp
    }

    /// When its file was last written; the latest of all where that may be
    /// now.
    pub fn modified(&self) -> (bool, Option<SystemTime>) {
        (self.stamp.is_none(), self.modified)
    }
}

/// The files as last read. A copy costs next to nothing, as does finding
/// where it differs from what it was made of.
#[derive(Clone, Default)]
pub struct Files {
    /// By path.
    read: OrdMap<String, Read>,
    /// Files that are beside a collection's one page, which no reader finds.
    strays: OrdSet<String>,
    /// Folders that could not be listed, and why.
    faults: OrdMap<String, String>,
}

/// What is in some folders.
#[derive(Default)]
struct Listed {
    read: Vec<(String, Read)>,
    strays: Vec<String>,
    faults: Vec<(String, String)>,
}

/// A look at files of the brain at `root`, where `before` is what is known.
struct Look<'a> {
    root: &'a Path,
    policy: &'a Policy,
    before: &'a Files,
    /// Told of each folder before it is listed.
    watch: Option<&'a Mutex<&'a mut Watch>>,
}

/// With more folders than this to list, several threads do.
const FEW_FOLDERS: usize = 64;

impl Look<'_> {
    /// Lists `folders` and all that is in them.
    fn folders(&self, folders: Vec<String>, listed: &mut Listed) {
        let mut waiting = folders;
        while let Some(folder) = waiting.pop() {
            self.folder(&folder, listed, &mut waiting);
            if waiting.len() > FEW_FOLDERS {
                break;
            }
        }
        if waiting.is_empty() {
            return;
        }
        let threads = thread::available_parallelism().map_or(1, |many| many.get().min(8));
        let mut parts = vec![Vec::new(); threads];
        for (at, folder) in waiting.into_iter().enumerate() {
            parts[at % threads].push(folder);
        }
        let found: Vec<Listed> = thread::scope(|scope| {
            let each = |mut waiting: Vec<String>| {
                move || {
                    let mut listed = Listed::default();
                    while let Some(folder) = waiting.pop() {
                        self.folder(&folder, &mut listed, &mut waiting);
                    }
                    listed
                }
            };
            let running: Vec<_> = (parts.into_iter())
                .map(|part| scope.spawn(each(part)))
                .collect();
            (running.into_iter())
                .map(|one| one.join().unwrap_or_else(|panic| resume_unwind(panic)))
                .collect()
        });
        for found in found {
            listed.read.extend(found.read);
            listed.strays.extend(found.strays);
            listed.faults.extend(found.faults);
        }
    }

    /// Lists one folder; those in it are added to `within`.
    fn folder(&self, folder: &str, listed: &mut Listed, within: &mut Vec<String>) {
        if let Some(watch) = self.watch {
            let mut watch = watch.lock().unwrap_or_else(PoisonError::into_inner);
            watch.folder(self.root, folder);
        }
        let mut fault = |path: &str, why: String| listed.faults.push((path.to_owned(), why));
        let entries = match fs::read_dir(self.root.join(folder)) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return,
            Err(error) => return fault(folder, error.to_string()),
        };
        let mut files = Vec::new();
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    fault(folder, error.to_string());
                    continue;
                }
            };
            // Links into other folders are for people.
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                if kind.is_dir() || kind.is_file() {
                    fault(
                        &inside(folder, &name.to_string_lossy()),
                        "its name is not UTF-8".into(),
                    );
                }
                continue;
            };
            let path = inside(folder, name);
            match kind.is_dir() {
                true if is_entered(&path, self.policy) => within.push(path),
                true => {}
                false => files.push((path, kind.is_file())),
            }
        }
        for (path, is_file) in files {
            self.file(path, is_file, listed);
        }
    }

    /// What is at `path`, in a folder that may hold pages, and no folder.
    fn file(&self, path: String, is_file: bool, listed: &mut Listed) {
        if !path.ends_with(".md") || !is_shown(&path, self.policy) {
            return;
        }
        match role(&path, self.policy) {
            Role::Page if is_file => {}
            // A link in the place of the one page is no page either.
            Role::Page
                if collection(&path, self.policy).is_none_or(|known| known.only.is_none()) => {}
            Role::Page | Role::Stray => return listed.strays.push(path),
            Role::Other => return,
        }
        if is_file && let Some(read) = self.page(&path) {
            listed.read.push((path, read));
        }
    }

    fn page(&self, path: &str) -> Option<Read> {
        let file = self.root.join(path);
        let now = SystemTime::now();
        let is_there = || fs::symlink_metadata(&file).ok().filter(Metadata::is_file);
        let mut stamp = Stamp::of(&is_there()?);
        if let Some(known) = self.before.read.get(path)
            && known.stamp == Some(stamp)
        {
            return Some(known.clone());
        }
        let page = match read(&file) {
            Ok((found, bytes)) => {
                // As it was before it was read: a later write is read again.
                stamp = Stamp::of(&found);
                parsed(path, &bytes, self.policy)
            }
            Err(_) if is_there().is_none() => return None,
            Err(error) => Page::unread(path, format!("cannot be read: {error}"), self.policy),
        };
        // One that still does not read is no other reading: it has no text
        // that may have changed.
        if let Some(known) = self.before.read.get(path)
            && page.fault.is_some()
            && known.modified == stamp.modified
            && *known.page == page
        {
            return Some(known.clone());
        }
        Some(Read {
            stamp: (page.fault.is_none() && stamp.is_settled(now)).then_some(stamp),
            modified: stamp.modified,
            page: Arc::new(page),
        })
    }
}

/// `name` in `folder`, as a path from the top.
pub fn inside(folder: &str, name: &str) -> String {
    match folder {
        "" => name.to_owned(),
        folder => format!("{folder}/{name}"),
    }
}

/// Those of `names` at `path` or in the folder there.
fn at_or_in<'a, V: Clone>(
    names: &'a OrdMap<String, V>,
    path: &'a str,
) -> impl Iterator<Item = String> + 'a {
    let within = format!("{path}/");
    let inside = (names.range(within.clone()..))
        .map(|(name, _)| name.clone())
        .take_while(move |name| name.starts_with(&within));
    (names
        .contains_key(path)
        .then(|| path.to_owned())
        .into_iter())
    .chain(inside)
}

impl Files {
    /// What an index kept: each page with the stamp it was read at.
    pub fn kept(mut pages: Vec<(Stamp, Arc<Page>)>) -> Files {
        pages.sort_unstable_by(|(_, a), (_, b)| a.path.cmp(&b.path));
        let read = (pages.into_iter()).map(|(stamp, page)| {
            let path = page.path.clone();
            let (stamp, modified) = (Some(stamp), stamp.modified);
            (
                path,
                Read {
                    stamp,
                    modified,
                    page,
                },
            )
        });
        Files {
            read: read.collect(),
            ..Files::default()
        }
    }

    /// Looks through the whole folder, reading what changed since `self`.
    /// `self` was read with the same policy.
    pub fn look(
        &self,
        root: &Path,
        policy: &Policy,
        watch: Option<&mut Watch>,
    ) -> Result<Files, Error> {
        fs::read_dir(root).map_err(|error| {
            let root = root.display();
            let message = format!("the brain's folder {root} cannot be read: {error}");
            Error::new("no_pages_folder", message)
        })?;
        let watch = watch.map(Mutex::new);
        let mut listed = Listed::default();
        let look = Look {
            root,
            policy,
            before: self,
            watch: watch.as_ref(),
        };
        look.folders(vec![String::new()], &mut listed);
        listed.read.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(Files {
            read: listed.read.into_iter().collect(),
            strays: listed.strays.into_iter().collect(),
            faults: listed.faults.into_iter().collect(),
        })
    }

    /// Looks again at `paths` alone: files, or folders with all in them.
    pub fn look_at(
        &self,
        root: &Path,
        paths: &BTreeSet<String>,
        policy: &Policy,
        watch: &mut Watch,
    ) -> Files {
        let mut files = self.clone();
        let (mut listed, mut folders) = (Listed::default(), Vec::<String>::new());
        let watch = Mutex::new(watch);
        let look = Look {
            root,
            policy,
            before: self,
            watch: Some(&watch),
        };
        for path in paths {
            // In order, so a folder comes before what is in it.
            let is_listed = |folder: &String| is_inside(path, folder);
            if folders.last().is_some_and(is_listed) {
                continue;
            }
            for known in at_or_in(&self.read, path) {
                files.read.remove(&known);
            }
            for known in at_or_in(&self.faults, path) {
                files.faults.remove(&known);
            }
            let within = format!("{path}/");
            let strays = self.strays.range(path.clone()..);
            for known in strays.take_while(|name| name.starts_with(path.as_str())) {
                if known == path || known.starts_with(&within) {
                    files.strays.remove(known);
                }
            }
            let Ok(found) = fs::symlink_metadata(root.join(path)) else {
                continue;
            };
            if !is_within(path, policy) {
                continue;
            }
            match found.is_dir() {
                true if is_entered(path, policy) => folders.push(path.clone()),
                true => {}
                false => look.file(path.clone(), found.is_file(), &mut listed),
            }
        }
        look.folders(folders, &mut listed);
        files.read.extend(listed.read);
        files.strays.extend(listed.strays);
        files.faults.extend(listed.faults);
        files
    }

    /// Where `other` is not as these.
    pub fn differing(&self, other: &Files) -> BTreeSet<String> {
        let mut paths: BTreeSet<String> = (self.changes(other))
            .map(|change| change.path().to_owned())
            .collect();
        for item in self.faults.diff(&other.faults) {
            let (DiffItem::Add(path, _)
            | DiffItem::Remove(path, _)
            | DiffItem::Update { new: (path, _), .. }) = item;
            paths.insert(path.clone());
        }
        for item in self.strays.diff(&other.strays) {
            let (SetItem::Add(path) | SetItem::Remove(path)) = item;
            paths.insert(path.clone());
        }
        paths
    }

    pub fn is_same(&self, other: &Files) -> bool {
        self.changes(other).next().is_none()
            && self.strays.diff(&other.strays).next().is_none()
            && self.faults.diff(&other.faults).next().is_none()
    }

    /// The pages that are other in `later`, by path.
    pub fn changes<'a>(&'a self, later: &'a Files) -> impl Iterator<Item = Change<'a>> {
        (self.read.diff(&later.read)).map(|item| match item {
            DiffItem::Add(_, new) => Change {
                old: None,
                new: Some(new),
            },
            DiffItem::Update { old, new } => Change {
                old: Some(old.1),
                new: Some(new.1),
            },
            DiffItem::Remove(_, old) => Change {
                old: Some(old),
                new: None,
            },
        })
    }

    /// These, with each file of `paths` as its copy in `copies` is; none when
    /// one has come or gone between the copying and this, unless that is what
    /// the copies `are_to_be`.
    pub fn copied(
        &self,
        copies: &Path,
        paths: &[String],
        policy: &Policy,
        are_to_be: bool,
    ) -> Option<Files> {
        let mut files = self.clone();
        for path in paths {
            let copy = copies.join(path);
            let is_there = fs::symlink_metadata(&copy).is_ok_and(|copy| copy.is_file());
            let known = files.read.get(path).map(|known| known.page.clone());
            if known.is_none() && !(is_there && is_page(path, policy)) {
                continue;
            }
            if !are_to_be && is_there != known.is_some() {
                return None;
            }
            if !is_there {
                files.read.remove(path);
                continue;
            }
            let (_, bytes) = read(&copy).ok()?;
            let copied = parsed(path, &bytes, policy);
            if known.is_none_or(|known| copied != *known) {
                let page = Arc::new(copied);
                files.read.insert(
                    path.clone(),
                    Read {
                        stamp: None,
                        modified: None,
                        page,
                    },
                );
            }
        }
        Some(files)
    }

    pub fn read(&self, path: &str) -> Option<&Read> {
        self.read.get(path)
    }

    pub fn count(&self) -> usize {
        self.read.len()
    }

    pub fn strays(&self) -> impl Iterator<Item = &String> {
        self.strays.iter()
    }

    pub fn faults(&self) -> impl Iterator<Item = (&String, &String)> {
        self.faults.iter()
    }
}

/// A page that came, went or was read again.
pub struct Change<'a> {
    pub old: Option<&'a Read>,
    pub new: Option<&'a Read>,
}

impl Change<'_> {
    pub fn path(&self) -> &str {
        (self.new.or(self.old)).map_or("", |read| read.page.path.as_str())
    }
}

/// A typed relationship as a page that holds it says.
#[derive(Clone, Debug)]
pub struct Edge {
    pub from: Arc<Page>,
    /// Its place among those the page holds.
    pub at: usize,
    pub relation: Relation,
    /// Its target as written.
    pub target: String,
    /// The slug of the one page it names.
    pub to: Option<String>,
    /// The slugs it may mean, when it names no one page.
    pub candidates: Vec<String>,
}

/// A page under the hash of a name that leads to it, as millions of names
/// take much room. Whoever finds a page here asks it for the name. One
/// without a page comes before all of its name.
#[derive(Clone)]
struct Named {
    name: u64,
    page: Option<Arc<Page>>,
}

fn hash(name: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    name.hash(&mut hasher);
    hasher.finish()
}

impl Named {
    /// The pages of one name in their order: an archived one comes last.
    fn key(&self) -> (u64, Option<(bool, &str)>) {
        let page = self.page.as_ref();
        let page = page.map(|page| (page.is_archived, page.path.as_str()));
        (self.name, page)
    }
}

impl Ord for Named {
    fn cmp(&self, other: &Named) -> std::cmp::Ordering {
        self.key().cmp(&other.key())
    }
}

impl PartialOrd for Named {
    fn partial_cmp(&self, other: &Named) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Named {
    fn eq(&self, other: &Named) -> bool {
        self.key() == other.key()
    }
}

impl Eq for Named {}

/// What a name of [`Named`] is to its page.
#[derive(Clone, Copy)]
enum By {
    Slug,
    /// Of a current page.
    Alias,
    /// A link in its text, as written.
    Link,
    /// The target of a relationship it holds, as written.
    Target,
    /// A name it has as an Entity, after its type.
    Entity,
}

const BYS: [By; 5] = [By::Slug, By::Alias, By::Link, By::Target, By::Entity];

/// The pages of one moment, by each name they go by. What a link means is
/// worked out when it is asked, so a page that changes changes nothing of
/// the others here.
#[derive(Clone, Default)]
pub struct Pages {
    files: Files,
    policy: Arc<Policy>,
    /// For each of [`By`].
    names: [OrdSet<Named>; 5],
}

fn aliases_of(page: &Page) -> impl Iterator<Item = String> {
    (page.aliases.iter())
        .map(|alias| alias.trim().to_lowercase())
        .filter(|alias| !alias.is_empty())
}

impl Pages {
    pub fn of(files: &Files, policy: &Arc<Policy>) -> Pages {
        let mut pages = Pages {
            files: files.clone(),
            policy: policy.clone(),
            names: Default::default(),
        };
        // In the order of [`Named`], so that a page's place in it stands for
        // the page: paths take long to compare where many pages have one name.
        let mut order: Vec<&Arc<Page>> = pages.iter().collect();
        order.sort_by_key(|page| page.is_archived);
        let threads = thread::available_parallelism().map_or(1, |many| many.get().min(8));
        let part = order.len().div_ceil(threads).max(1);
        let names = thread::scope(|scope| {
            let (all, order) = (&pages, &order);
            let running: Vec<_> = (order.chunks(part).enumerate())
                .map(|(at, some)| {
                    scope.spawn(move || {
                        BYS.map(|by| {
                            let mut named: Vec<(u64, u32)> = Vec::new();
                            for (page, at) in some.iter().zip(at * part..) {
                                let names = all.names_of(page, by);
                                named.extend(names.iter().map(|name| (hash(name), at as u32)));
                            }
                            named.sort_unstable();
                            named.dedup();
                            named
                        })
                    })
                })
                .collect();
            let mut found: [Vec<(u64, u32)>; 5] = Default::default();
            for one in running {
                let one = one.join().unwrap_or_else(|panic| resume_unwind(panic));
                for (all, some) in found.iter_mut().zip(one) {
                    all.extend(some);
                }
            }
            let running = found.map(|mut named| {
                scope.spawn(move || {
                    // Each part is in order, which this sort makes use of.
                    named.sort();
                    let named = named.into_iter().map(|(name, at)| Named {
                        name,
                        page: Some(order[at as usize].clone()),
                    });
                    named.collect::<OrdSet<Named>>()
                })
            });
            running.map(|one| one.join().unwrap_or_else(|panic| resume_unwind(panic)))
        });
        pages.names = names;
        pages
    }

    /// The pages of `files`, which were read with the same policy.
    pub fn follow(&self, files: &Files, policy: &Arc<Policy>) -> Pages {
        let changes: Vec<Change> = self.files.changes(files).collect();
        if changes.len() > files.read.len() / 8 {
            return Pages::of(files, policy);
        }
        let mut pages = self.clone();
        pages.files = files.clone();
        for Change { old, new } in changes {
            for by in BYS {
                for named in old.iter().flat_map(|old| self.named_by(&old.page, by)) {
                    pages.names[by as usize].remove(&named);
                }
                for named in new.iter().flat_map(|new| self.named_by(&new.page, by)) {
                    pages.names[by as usize].insert(named);
                }
            }
        }
        pages
    }

    fn named_by(&self, page: &Arc<Page>, by: By) -> impl Iterator<Item = Named> {
        (self.names_of(page, by).into_iter()).map(|name| Named {
            name: hash(&name),
            page: Some(page.clone()),
        })
    }

    /// The names of `page`, in lowercase.
    fn names_of(&self, page: &Page, by: By) -> Vec<String> {
        let is_placed = !page.is_archived && !self.policy.is_inbox(&page.path);
        match by {
            By::Slug => vec![page.slug.to_lowercase()],
            By::Alias if page.is_archived => Vec::new(),
            By::Alias => aliases_of(page).collect(),
            By::Link => page.links.iter().map(|link| link.to_lowercase()).collect(),
            By::Target if is_placed => (page.relations.iter())
                .map(|(_, target)| target.to_lowercase())
                .collect(),
            By::Entity if is_placed && !page.entity.is_empty() => (page.names().iter())
                .map(|name| entity_name(&page.entity, name))
                .collect(),
            By::Target | By::Entity => Vec::new(),
        }
    }

    /// The names a link may call `page` by, in lowercase: they decide which
    /// page a link means.
    pub fn link_names(page: &Page) -> Vec<String> {
        let mut names = vec![page.slug.to_lowercase()];
        if !page.is_archived {
            names.extend(aliases_of(page));
        }
        names
    }

    /// The pages under `name`, which is in lowercase.
    fn under(&self, by: By, name: String) -> impl Iterator<Item = &Arc<Page>> {
        let first = Named {
            name: hash(&name),
            page: None,
        };
        let same = first.name;
        (self.names[by as usize].range(first..))
            .take_while(move |named| named.name == same)
            .filter_map(|named| named.page.as_ref())
            .filter(move |page| self.names_of(page, by).contains(&name))
    }

    /// Every page, by path.
    pub fn iter(&self) -> impl Iterator<Item = &Arc<Page>> {
        self.files.read.values().map(|read| &read.page)
    }

    pub fn count(&self) -> usize {
        self.files.read.len()
    }

    /// The page whose stored file has this `hash`.
    pub fn of_source(&self, hash: &str) -> Option<&Arc<Page>> {
        let is_of = |name: &String| name.split('.').next() == Some(hash);
        self.iter()
            .find(|page| page.stored.as_ref().is_some_and(is_of))
    }

    pub fn at(&self, path: &str) -> Option<&Arc<Page>> {
        self.files.read.get(path).map(|read| &read.page)
    }

    /// The pages in `folder`, however deep.
    pub fn inside(&self, folder: &str) -> impl Iterator<Item = &Arc<Page>> {
        let within = format!("{folder}/");
        (self.files.read.range(within.clone()..))
            .take_while(move |(path, _)| path.starts_with(&within))
            .map(|(_, read)| &read.page)
    }

    /// The slug a link means: a page's, else that of the one current page it
    /// is an alias of. Else the slugs it may mean.
    pub fn named(&self, target: &str) -> Result<String, Vec<String>> {
        if self.of_slug(target).next().is_some() {
            return Ok(target.to_owned());
        }
        let slugs: BTreeSet<&str> = (self.under(By::Alias, target.to_lowercase()))
            .map(|page| page.slug.as_str())
            .collect();
        let mut slugs: Vec<String> = slugs.into_iter().map(str::to_owned).collect();
        match slugs.len() {
            1 => Ok(slugs.remove(0)),
            _ => Err(slugs),
        }
    }

    /// The pages of one slug: more than one is a mistake. An archived page
    /// comes last.
    pub fn of_slug(&self, slug: &str) -> impl Iterator<Item = &Arc<Page>> {
        let slug = slug.to_owned();
        (self.under(By::Slug, slug.to_lowercase())).filter(move |page| page.slug == slug)
    }

    pub fn slug(&self, slug: &str) -> Option<&Arc<Page>> {
        self.of_slug(slug).next()
    }

    /// The page a link means.
    pub fn linked(&self, target: &str) -> Option<&Arc<Page>> {
        self.slug(&self.named(target).ok()?)
    }

    /// The slugs that more than one page has.
    pub fn shared_slugs(&self) -> BTreeSet<&str> {
        let mut shared = BTreeSet::new();
        // Those of one hash are beside each other.
        let mut same: (u64, HashSet<&str>) = Default::default();
        for named in &self.names[By::Slug as usize] {
            let Some(page) = &named.page else { continue };
            if same.0 != named.name {
                same = (named.name, HashSet::new());
            }
            if !same.1.insert(&page.slug) {
                shared.insert(page.slug.as_str());
            }
        }
        shared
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
        (self.iter())
            .filter(|page| {
                page.title.to_lowercase() == name
                    || (page.aliases.iter()).any(|alias| alias.trim().to_lowercase() == name)
            })
            .collect()
    }

    /// Every way to write a link to `slug`, in lowercase.
    fn ways_to(&self, slug: &str) -> BTreeSet<String> {
        let aliases = (self.of_slug(slug)).flat_map(|page| self.names_of(page, By::Alias));
        aliases.chain([slug.to_lowercase()]).collect()
    }

    /// The pages whose text links to `slug`, by path.
    pub fn linking_to(&self, slug: &str) -> Vec<&Arc<Page>> {
        let mut found = BTreeMap::new();
        for way in self.ways_to(slug) {
            for page in self.under(By::Link, way.clone()) {
                let mut links = (page.links.iter()).filter(|link| link.to_lowercase() == way);
                if links.any(|link| self.named(link).is_ok_and(|to| to == slug)) {
                    found.insert(&page.path, page);
                }
            }
        }
        found.into_values().collect()
    }

    /// The pages with a link, or the target of a relationship, that is
    /// written as `name`, which is in lowercase, or that means a page whose
    /// slug is so.
    pub fn naming(&self, name: &str) -> Vec<&Arc<Page>> {
        let slugs: BTreeSet<&str> = (self.under(By::Slug, name.to_owned()))
            .map(|page| page.slug.as_str())
            .collect();
        let ways = (slugs.into_iter().flat_map(|slug| self.ways_to(slug))).chain([name.to_owned()]);
        let mut found = Vec::new();
        for way in ways {
            found.extend(self.under(By::Link, way.clone()));
            found.extend(self.under(By::Target, way));
        }
        found
    }

    /// The relationships that `page` holds. An archived page, and one nobody
    /// has placed, holds none.
    pub fn edges_of(&self, page: &Arc<Page>) -> Vec<Edge> {
        if page.is_archived || self.policy.is_inbox(&page.path) {
            return Vec::new();
        }
        (page.relations.iter().enumerate())
            .map(|(at, (relation, target))| {
                let named = self.named(target);
                Edge {
                    from: page.clone(),
                    at,
                    relation: *relation,
                    target: target.clone(),
                    to: named.as_ref().ok().cloned(),
                    candidates: named.err().unwrap_or_default(),
                }
            })
            .collect()
    }

    /// The relationships the pages of `slug` hold, by the path of the page.
    pub fn edges_from(&self, slug: &str) -> Vec<Edge> {
        let mut pages: Vec<_> = self.of_slug(slug).collect();
        pages.sort_by(|a, b| a.path.cmp(&b.path));
        (pages.into_iter())
            .flat_map(|page| self.edges_of(page))
            .collect()
    }

    /// The relationships that name the page of `slug`, by the path of the
    /// page that holds them.
    pub fn edges_to(&self, slug: &str) -> Vec<Edge> {
        let mut holders = BTreeMap::new();
        for way in self.ways_to(slug) {
            for page in self.under(By::Target, way) {
                holders.insert(&page.path, page);
            }
        }
        (holders.into_values())
            .flat_map(|page| self.edges_of(page))
            .filter(|edge| edge.to.as_deref() == Some(slug))
            .collect()
    }

    /// The Entities of one type that go by `name`, which is in lowercase, by
    /// title.
    pub fn entities_named(&self, entity: &str, name: &str) -> Vec<&Arc<Page>> {
        let mut found: Vec<_> = self.under(By::Entity, entity_name(entity, name)).collect();
        found.sort_by(|a, b| (&a.title, &a.path).cmp(&(&b.title, &b.path)));
        found
    }

    /// Pages that declare an Entity, by type and title. An archived page and
    /// one nobody has placed declare none yet.
    pub fn entities(&self) -> Vec<&Arc<Page>> {
        let mut found: Vec<_> = (self.iter())
            .filter(|page| {
                !page.entity.is_empty() && !page.is_archived && !self.policy.is_inbox(&page.path)
            })
            .collect();
        found.sort_by(|a, b| (&a.entity, &a.title).cmp(&(&b.entity, &b.title)));
        found
    }
}

fn entity_name(entity: &str, name: &str) -> String {
    format!("{entity}\n{name}")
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
            let files = super::Files::default()
                .look(dir.path(), &policy, None)
                .unwrap();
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

    /// A clock that was wrong, or a file from another machine, may date a page
    /// in the future: it is read once while it stays as it is (ahjo-olvo).
    #[test]
    fn a_page_dated_in_the_future_is_read_once_until_it_changes() {
        use std::time::{Duration, SystemTime};
        let dir = tempfile::tempdir().unwrap();
        let page = dir.path().join("page.md");
        let policy = Policy::read("").unwrap();
        let later = SystemTime::now() + Duration::from_secs(86_400);
        let dated = |text: &str, at| {
            std::fs::write(&page, text).unwrap();
            let file = std::fs::File::options().write(true).open(&page).unwrap();
            file.set_modified(at).unwrap();
        };
        dated("# Oak\n", later);
        let look = |before: &super::Files| before.look(dir.path(), &policy, None).unwrap();
        let first = look(&super::Files::default());
        let again = look(&first);
        // The same reading, not one that is alike.
        assert!(again.read["page.md"] == first.read["page.md"], "read anew");
        dated("# Elm\n", later + Duration::from_secs(1));
        assert_eq!(look(&again).read["page.md"].page.title, "Elm");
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
