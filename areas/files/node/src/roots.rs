//! The folders a node shows, and the one rule every path obeys: it resolves
//! to somewhere under one of them, or under a scratch folder.
//!
//! A scratch folder (`[files] scratch`) is where agents keep their working
//! files, such as Claude Code's `/tmp/claude-<uid>`, whose paths they print
//! in a session. A path under one is read and written as under a root, but
//! the folder is no root: it is not listed, so no tree shows it and no
//! find or list of what changed walks it, and it need not be there when
//! the node starts, as a temporary folder is not after a boot. It is
//! looked for at each use, and counts only while it is a folder of this
//! user's own and no link: where it lies, anyone may make the name first.
//!
//! Reading follows symbolic links, so a link inside a root that points out of
//! every root reads as outside. Changing a path resolves only its parent: a
//! rename or delete of a link acts on the link, never on what it points to,
//! and a parent that is a link out of the roots is caught.
//!
//! A path checked by name can change before it is opened: a link swapped in
//! between leads anywhere. What Files reads it opens first and then checks
//! the handle it got (`open`, `open_in_folder`, `open_file`,
//! `open_folder`): where the system says the handle really is, and that it
//! is a plain file. A file is opened without waiting, so a named pipe
//! under a root is refused rather than holding a worker. Where the system
//! cannot say where a handle is, nothing is read. On Windows a folder is
//! still listed by its resolved name: std's `read_dir` has no handle form.
//!
//! What Files writes (a save, an upload, a new folder, a rename or a
//! delete) it writes into the folder the entry goes in, opened first and
//! checked the same way (`place`): on Linux the entry is then named through
//! that handle, so a folder on the way swapped for a link after the check
//! is not followed. Elsewhere it is written by its resolved name. A transfer
//! holds its destination folder so (`hold`) through each step it takes there.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use super::error::FilesError;
use super::place::Place as Stands;

/// One configured root: its canonical path and the word it shows as.
pub use ahjo_files_contract::Root;

#[derive(Debug, Clone)]
pub struct Roots {
    roots: Vec<(Root, PathBuf)>,
    /// The scratch folders, as the config names them.
    scratch: Vec<PathBuf>,
    /// Folders under a root that are never served.
    withheld: Vec<PathBuf>,
    /// Paths a call through the connectors' door never reaches, and those
    /// inside them it reaches all the same
    /// ([`Roots::withholding_from_connectors`]).
    withheld_from_connectors: Vec<PathBuf>,
    served_to_connectors: Vec<PathBuf>,
    /// Paths withheld from them whatever the config serves, such as the
    /// record of the chats' calls ([`Roots::keeping_from_connectors`]).
    kept: Arc<RwLock<Vec<PathBuf>>>,
    /// Those of both that could not be looked at when last asked of, each
    /// named in the node's log once ([`Roots::unlooked`]).
    unlooked: Arc<Mutex<HashSet<PathBuf>>>,
    /// The home folder, which a path written from `~` starts at.
    home: Option<PathBuf>,
    /// Where WSL mounts the Windows drives, which a drive path (`E:\\x`)
    /// names on Linux ([`Roots::local`]).
    drives: String,
}

/// Where WSL mounts the Windows drives by default.
const DRIVES: &str = "/mnt";

/// Opens `path` with `options` without waiting for a pipe's other end (a
/// plain file opens the same), and refuses as outside a link in its last
/// part: the path was resolved, so a link there was swapped in since.
pub fn open_unwaiting(options: &mut fs::OpenOptions, path: &Path) -> Result<fs::File, FilesError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    options.open(path).map_err(|error| {
        #[cfg(unix)]
        if error.raw_os_error() == Some(libc::ELOOP) {
            return FilesError::Outside;
        }
        FilesError::from(error)
    })
}

/// An opened file's bytes, refused above `limit` whatever it grew to
/// since it was opened.
pub fn read_up_to(file: fs::File, limit: u64) -> Result<Vec<u8>, FilesError> {
    use std::io::Read;
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(FilesError::TooLarge);
    }
    Ok(bytes)
}

impl Roots {
    /// Canonicalises each root, keeping the first of any repeated. A root that
    /// is the home folder shows as `~`. A missing root is an error: it was
    /// named on purpose.
    pub fn new(paths: &[PathBuf], home: Option<&Path>) -> io::Result<Roots> {
        let home = home.and_then(|home| home.canonicalize().ok());
        let mut roots: Vec<(Root, PathBuf)> = Vec::new();
        for path in paths {
            let canonical = path.canonicalize().map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("files root {}: {error}", path.display()),
                )
            })?;
            if roots.iter().any(|(_, p)| *p == canonical) {
                continue;
            }
            let Some(text) = canonical.to_str() else {
                return Err(io::Error::other(format!(
                    "files root {} is not UTF-8",
                    canonical.display()
                )));
            };
            let name = if home.as_deref() == Some(canonical.as_path()) {
                "~".to_owned()
            } else {
                label(text)
            };
            let root = Root {
                name,
                path: text.to_owned(),
            };
            roots.push((root, canonical));
        }
        Ok(Roots {
            roots,
            scratch: Vec::new(),
            withheld: Vec::new(),
            withheld_from_connectors: Vec::new(),
            served_to_connectors: Vec::new(),
            kept: Arc::default(),
            unlooked: Arc::default(),
            home,
            drives: DRIVES.into(),
        })
    }

    /// `path` as this machine names it. On Linux, a Windows drive path
    /// (`E:\\x` or `E:/x`, as Windows and a chat write it) is the drive as
    /// WSL mounts it, `/mnt/e/x`; any other path, and every path on Windows,
    /// is as given. What it names is checked after, as any path's is.
    pub(crate) fn local<'a>(&self, path: &'a str) -> std::borrow::Cow<'a, str> {
        let bytes = path.as_bytes();
        let drive = cfg!(unix)
            && bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/');
        if !drive {
            return path.into();
        }
        let rest = path[3..].replace('\\', "/");
        let letter = (bytes[0] as char).to_ascii_lowercase();
        format!("{}/{letter}/{}", self.drives, rest.trim_start_matches('/')).into()
    }

    /// Serves `folders` too, as scratch folders: by path, never listed.
    pub fn with_scratch(mut self, folders: Vec<PathBuf>) -> Roots {
        self.scratch = folders;
        self
    }

    /// Never serves anything under `folders`, though a root holds them.
    pub fn withholding(mut self, folders: Vec<PathBuf>) -> Roots {
        self.withheld = folders;
        self
    }

    /// Withholds `withheld` (files or folders) from calls through the
    /// connectors' door, a chat's, except each path in `served`: that one
    /// is served to them all the same, by its own path. This machine's own
    /// callers (the app, the command line, its agents) reach both as ever.
    /// A served path must lie inside a withheld one; one at or above it, or
    /// outside every one, is a mistake in the config.
    pub fn withholding_from_connectors(
        mut self,
        withheld: Vec<PathBuf>,
        served: Vec<PathBuf>,
    ) -> Result<Roots, String> {
        if let Some(stray) = served.iter().find(|s| {
            !withheld
                .iter()
                .any(|w| s.starts_with(w) && s.as_path() != w.as_path())
        }) {
            return Err(format!(
                "served_to_connectors {} is not inside a path withheld_from_connectors",
                stray.display()
            ));
        }
        self.withheld_from_connectors = withheld;
        self.served_to_connectors = served;
        Ok(self)
    }

    /// Withholds `path` too from the same calls whatever the config says: a
    /// chat may write the config, so no path served there opens it.
    pub fn keeping_from_connectors(self, path: PathBuf) -> Roots {
        self.keep_from_connectors(vec![path]);
        self
    }

    /// The same for `paths` that become known while the node runs.
    pub fn keep_from_connectors(&self, paths: Vec<PathBuf>) {
        self.kept.write().unwrap().extend(paths);
    }

    /// Whether `path` is withheld from the current call: one through the
    /// connectors' door, at or under a path withheld from connectors and
    /// not served to them. A withheld path is matched by what it is, not by
    /// how it is written ([`super::place`]), so a link into it, one made
    /// later, or another letter case on a Windows drive is held the same; a
    /// served one only by its own path (the folders above it
    /// resolved), so what it links to is judged by where it leads.
    pub fn withheld_from_connectors(&self, path: &Path) -> bool {
        if !ahjo_node_kit::mcp::through_connectors() {
            return false;
        }
        self.withholds(path) || path.canonicalize().is_ok_and(|real| self.withholds(&real))
    }

    fn withholds(&self, path: &Path) -> bool {
        let stands = Stands::new(path);
        let is_in = |listed: &PathBuf| {
            let looked = stands.looks_in(listed);
            // A match by name alone does not say that it can be looked at.
            if !path.starts_with(listed) {
                self.unlooked(listed, looked.as_ref().err());
            }
            looked.unwrap_or(true)
        };
        if self.kept.read().unwrap().iter().any(is_in) {
            return true;
        }
        self.withheld_from_connectors.iter().any(is_in)
            && !self.served_to_connectors.iter().any(|listed| {
                path.starts_with(listed)
                    || own_path(listed).is_some_and(|own| path.starts_with(own))
            })
    }

    /// Names in the node's log a withheld path that cannot be looked at,
    /// since it closes every file to chats: once, and again when it could be
    /// looked at in between. A chat is not told, as that would name the path.
    /// Answers whether it was named now.
    fn unlooked(&self, listed: &Path, error: Option<&io::Error>) -> bool {
        let mut unlooked = self.unlooked.lock().unwrap();
        let Some(error) = error else {
            unlooked.remove(listed);
            return false;
        };
        let new = unlooked.insert(listed.to_owned());
        if new {
            eprintln!(
                "ahjo: [files] {}, withheld from chats, cannot be looked at ({error}); chats get no file until it can",
                listed.display()
            );
        }
        new
    }

    /// Whether moving or deleting `path` would move or delete something
    /// withheld from the current call along with it: true for a chat's
    /// call on a folder at or above a withheld path.
    pub fn holds_withheld_from_connectors(&self, path: &Path) -> bool {
        ahjo_node_kit::mcp::through_connectors() && self.holds(path)
    }

    fn holds(&self, path: &Path) -> bool {
        let kept = self.kept.read().unwrap();
        (self.withheld_from_connectors.iter().chain(&*kept)).any(|listed| {
            // Where it is written, stands and leads: the folders above each.
            [Some(listed.clone()), own_path(listed), leads_to(listed)]
                .iter()
                .flatten()
                .any(|listed| Stands::new(listed).is_in(path))
        })
    }

    /// Names those withheld paths that cannot be looked at now
    /// ([`Roots::unlooked`]), before a chat meets them.
    pub fn name_unlooked(&self) {
        let any = Stands::new(Path::new("/"));
        let kept = self.kept.read().unwrap();
        for listed in self.withheld_from_connectors.iter().chain(&*kept) {
            self.unlooked(listed, any.looks_in(listed).err().as_ref());
        }
    }

    /// The paths withheld from connectors that are not there now. One that
    /// cannot be looked at is not among them ([`Roots::unlooked`]).
    pub fn withheld_from_connectors_missing(&self) -> impl Iterator<Item = &Path> {
        (self.withheld_from_connectors.iter())
            .filter(|p| {
                let looked = fs::symlink_metadata(p);
                looked.is_err_and(|error| {
                    matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                    )
                })
            })
            .map(PathBuf::as_path)
    }

    /// The scratch folders standing now, with every link above them
    /// resolved: each a folder itself, no link, and this user's own.
    fn scratch(&self) -> impl Iterator<Item = PathBuf> + '_ {
        self.scratch.iter().filter_map(|folder| {
            let meta = fs::symlink_metadata(folder).ok()?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                // SAFETY: geteuid reads this process's user and cannot fail.
                if meta.uid() != unsafe { libc::geteuid() } {
                    return None;
                }
            }
            meta.is_dir().then(|| folder.canonicalize().ok())?
        })
    }

    pub fn list(&self) -> Vec<Root> {
        if let Some(scope) = ahjo_node_kit::mcp::connector_files() {
            return scope
                .roots
                .iter()
                .filter(|path| self.contains(path))
                .filter_map(|path| {
                    let path = path.to_str()?.to_owned();
                    Some(Root {
                        name: label(&path),
                        path,
                    })
                })
                .collect();
        }
        self.roots.iter().map(|(root, _)| root.clone()).collect()
    }

    /// An existing path under a root, with every link resolved. A root itself
    /// is one.
    pub fn existing(&self, path: &str) -> Result<PathBuf, FilesError> {
        let path = absolute(&self.local(path), self.home.as_deref())?;
        let canonical = path.canonicalize()?;
        if self.contains(&canonical) {
            Ok(canonical)
        } else {
            Err(FilesError::Outside)
        }
    }

    /// The entry a path names, existing or not: its parent resolved, its last
    /// component as given. Never a root itself.
    pub fn entry(&self, path: &str) -> Result<PathBuf, FilesError> {
        let path = absolute(&self.local(path), self.home.as_deref())?;
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(FilesError::Root);
        };
        let entry = parent.canonicalize()?.join(name);
        if self.roots.iter().any(|(_, root)| *root == entry) || self.scratch().any(|f| f == entry) {
            return Err(FilesError::Root);
        }
        if self.contains(&entry) {
            Ok(entry)
        } else {
            Err(FilesError::Outside)
        }
    }

    /// A path that is no longer there, as it would resolve: its nearest
    /// folder still standing with every link resolved, the rest as given.
    /// What a deleted file's repository is asked about.
    pub fn gone(&self, path: &str) -> Result<PathBuf, FilesError> {
        let path = absolute(&self.local(path), self.home.as_deref())?;
        if path
            .components()
            .any(|c| matches!(c, Component::CurDir | Component::ParentDir))
        {
            return Err(FilesError::Outside);
        }
        let standing = path
            .ancestors()
            .find(|a| a.exists())
            .ok_or(FilesError::NotFound)?;
        let rest = path.strip_prefix(standing).expect("an ancestor");
        let resolved = standing.canonicalize()?.join(rest);
        if self.contains(&resolved) {
            Ok(resolved)
        } else {
            Err(FilesError::Outside)
        }
    }

    /// An existing plain file under a root, opened, as `existing` resolves
    /// it: the handle is checked, not the name, so a link swapped in after
    /// the look is refused as outside.
    pub fn open(&self, path: &str) -> Result<(fs::File, PathBuf), FilesError> {
        let path = self.existing(path)?;
        let file = self.open_file(&path, None)?;
        Ok((file, path))
    }

    /// An existing plain file named from the folder it was opened in, with
    /// every link resolved, that stays inside that folder, opened and its
    /// handle checked. `relative` is the file's path from the folder, its
    /// parts split by `/`; a part that climbs (`..`), an absolute path, or
    /// a link whose target lies outside the folder is refused as outside,
    /// even when the target is elsewhere under a root.
    pub fn open_in_folder(
        &self,
        folder: &str,
        relative: &str,
    ) -> Result<(fs::File, PathBuf), FilesError> {
        let (folder, path) = self.resolved_in_folder(folder, relative)?;
        let file = self.open_file(&path, Some(&folder))?;
        Ok((file, path))
    }

    /// The plain file at `resolved`, a path with every link resolved under
    /// the roots (and `folder`, when given), opened for reading and checked
    /// to be just that.
    pub fn open_file(
        &self,
        resolved: &Path,
        folder: Option<&Path>,
    ) -> Result<fs::File, FilesError> {
        self.open_file_by(resolved, resolved, folder)
    }

    /// [`open_file`] for a file under a held folder: opened through the
    /// folder's handle, checked against the resolved path it must be at.
    ///
    /// [`open_file`]: Roots::open_file
    pub fn open_file_held(
        &self,
        held: &Held,
        resolved: &Path,
        folder: Option<&Path>,
    ) -> Result<fs::File, FilesError> {
        self.open_file_by(&held.path(resolved), resolved, folder)
    }

    fn open_file_by(
        &self,
        by: &Path,
        resolved: &Path,
        folder: Option<&Path>,
    ) -> Result<fs::File, FilesError> {
        let file = open_unwaiting(fs::OpenOptions::new().read(true), by)?;
        if !file.metadata()?.is_file() {
            return Err(FilesError::NotFile);
        }
        self.opened_within(&file, resolved, folder)?;
        Ok(file)
    }

    /// The bytes of a plain file under a held folder, as [`open_file_held`]
    /// opens it, refused above `limit`.
    ///
    /// [`open_file_held`]: Roots::open_file_held
    pub fn read_file_held(
        &self,
        held: &Held,
        resolved: &Path,
        folder: Option<&Path>,
        limit: u64,
    ) -> Result<Vec<u8>, FilesError> {
        read_up_to(self.open_file_held(held, resolved, folder)?, limit)
    }

    /// Opens `folder`, a folder with every link resolved under the roots,
    /// and checks the handle is just that. Paths under it are then used
    /// through [`Held::path`].
    pub fn hold(&self, folder: &Path) -> Result<Held, FilesError> {
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;
            use std::os::unix::fs::OpenOptionsExt;
            let opened = fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_PATH | libc::O_DIRECTORY)
                .open(folder)?;
            self.opened_within(&opened, folder, None)?;
            let via = PathBuf::from(format!("/proc/self/fd/{}", opened.as_raw_fd()));
            Ok(Held {
                _folder: opened,
                canonical: folder.to_owned(),
                via,
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            if !folder.is_dir() {
                return Err(FilesError::NotFolder);
            }
            Ok(Held {
                canonical: folder.to_owned(),
                via: folder.to_owned(),
            })
        }
    }

    /// The bytes of the plain file at `resolved`, opened as [`open_file`]
    /// opens it, refused above `limit`.
    ///
    /// [`open_file`]: Roots::open_file
    pub fn read_file(
        &self,
        resolved: &Path,
        folder: Option<&Path>,
        limit: u64,
    ) -> Result<Vec<u8>, FilesError> {
        read_up_to(self.open_file(resolved, folder)?, limit)
    }

    /// A folder under a root, as `existing` resolves it, and where its
    /// entries are read from: the folder this process opened, so a link
    /// swapped in after the look is refused as outside.
    pub fn open_folder(&self, path: &str) -> Result<(PathBuf, OpenFolder), FilesError> {
        let path = self.existing(path)?;
        let folder = OpenFolder::open(&path)?;
        if let Some(file) = &folder.file {
            self.opened_within(file, &path, None)?;
        }
        Ok((path, folder))
    }

    /// Where a write to `path` lands, as `entry` resolves it: its folder
    /// opened and checked.
    pub fn place(&self, path: &str) -> Result<Place, FilesError> {
        self.place_of(&self.entry(path)?)
    }

    /// Where a write to `resolved` lands: a path whose folder has every link
    /// resolved under the roots, its folder opened and checked to be just
    /// that.
    pub fn place_of(&self, resolved: &Path) -> Result<Place, FilesError> {
        let (Some(folder), Some(_)) = (resolved.parent(), resolved.file_name()) else {
            return Err(FilesError::Root);
        };
        let folder = self.hold(folder)?;
        let path = folder.path(resolved);
        Ok(Place {
            _folder: folder,
            path,
        })
    }

    /// Refuses as outside an opened file whose real path is not under the
    /// roots (and `folder`, when given) or not the one that was resolved.
    fn opened_within(
        &self,
        file: &fs::File,
        resolved: &Path,
        folder: Option<&Path>,
    ) -> Result<(), FilesError> {
        let real = real_path(file)?;
        let inside = self.contains(&real) && folder.is_none_or(|folder| real.starts_with(folder));
        if inside && real == resolved {
            Ok(())
        } else {
            Err(FilesError::Outside)
        }
    }

    fn resolved_in_folder(
        &self,
        folder: &str,
        relative: &str,
    ) -> Result<(PathBuf, PathBuf), FilesError> {
        let folder = self.existing(folder)?;
        if !folder.is_dir() {
            return Err(FilesError::NotFolder);
        }
        let mut path = folder.clone();
        for part in relative.split('/') {
            let part = Path::new(part);
            match part.components().collect::<Vec<_>>().as_slice() {
                [] => {}
                [Component::Normal(name)] => path.push(name),
                _ => return Err(FilesError::Outside),
            }
        }
        if path == folder || relative.as_bytes().contains(&0) {
            return Err(FilesError::NotFile);
        }
        let canonical = path.canonicalize()?;
        if canonical.starts_with(&folder) && self.contains(&canonical) {
            Ok((folder, canonical))
        } else {
            Err(FilesError::Outside)
        }
    }

    pub fn contains(&self, canonical: &Path) -> bool {
        let scope = ahjo_node_kit::mcp::connector_files();
        let served = if let Some(scope) = &scope {
            in_connector_scope(canonical, &scope.roots, &scope.withheld)
        } else {
            self.roots
                .iter()
                .any(|(_, root)| canonical.starts_with(root))
                || self.scratch().any(|folder| canonical.starts_with(folder))
        };
        // A withheld folder made later, or through a link, is withheld too.
        let stands = Stands::new(canonical);
        served
            && !self.withheld_from_connectors(canonical)
            && !self.withheld.iter().any(|folder| stands.is_in(folder))
    }
}

fn in_connector_scope(path: &Path, roots: &[PathBuf], withheld: &[PathBuf]) -> bool {
    let stands = Stands::new(path);
    roots.iter().any(|root| path.starts_with(root))
        && !withheld.iter().any(|denied| stands.is_in(denied))
}

/// Where a write lands: the entry's folder, opened while this lives, and
/// the path to write by. On Linux that path goes through the folder's
/// handle (`/proc/self/fd`), never through the folder's name again.
pub struct Place {
    _folder: Held,
    path: PathBuf,
}

impl Place {
    /// The entry, named through its opened folder.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// A folder opened and kept open while a piece of work goes on in it. The
/// work names its paths as resolved, and each is turned by [`Held::path`]
/// into the path used at the system call: on Linux through the folder's
/// handle (`/proc/self/fd`), so the folder swapped for a link after the
/// check is not followed; elsewhere the resolved name itself.
pub struct Held {
    #[cfg(target_os = "linux")]
    _folder: fs::File,
    canonical: PathBuf,
    via: PathBuf,
}

impl Held {
    /// `resolved`, a path at or under the held folder, named through its
    /// handle. A path elsewhere is returned as it is.
    pub fn path(&self, resolved: &Path) -> PathBuf {
        match resolved.strip_prefix(&self.canonical) {
            Ok(rest) => self.via.join(rest),
            Err(_) => resolved.to_owned(),
        }
    }
}

/// A folder opened for listing. On Linux its entries are read through the
/// handle (`/proc/self/fd`), never by name again.
pub struct OpenFolder {
    file: Option<fs::File>,
    path: PathBuf,
}

impl OpenFolder {
    #[cfg(target_os = "linux")]
    fn open(path: &Path) -> Result<OpenFolder, FilesError> {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::OpenOptionsExt;
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY)
            .open(path)?;
        let path = PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()));
        Ok(OpenFolder {
            file: Some(file),
            path,
        })
    }

    /// Elsewhere a folder is listed by its resolved name: Windows opens a
    /// folder only with flags std's `read_dir` has no handle form for.
    #[cfg(not(target_os = "linux"))]
    fn open(path: &Path) -> Result<OpenFolder, FilesError> {
        if !path.is_dir() {
            return Err(FilesError::NotFolder);
        }
        Ok(OpenFolder {
            file: None,
            path: path.to_owned(),
        })
    }

    /// Its entries; each entry's path goes through the handle too.
    pub fn read_dir(&self) -> io::Result<fs::ReadDir> {
        fs::read_dir(&self.path)
    }
}

/// Where an opened file really is, as the system says of its handle. Where
/// it cannot say, an error: nothing is read on the name's word alone.
#[cfg(target_os = "linux")]
fn real_path(file: &fs::File) -> io::Result<PathBuf> {
    use std::os::fd::AsRawFd;
    fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

#[cfg(target_vendor = "apple")]
fn real_path(file: &fs::File) -> io::Result<PathBuf> {
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    let mut buffer = vec![0u8; libc::PATH_MAX as usize];
    // SAFETY: the descriptor is open and F_GETPATH writes at most PATH_MAX
    // bytes, NUL included, into the buffer.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, buffer.as_mut_ptr()) } == -1 {
        return Err(io::Error::last_os_error());
    }
    let end = buffer.iter().position(|b| *b == 0).unwrap_or(buffer.len());
    Ok(PathBuf::from(std::ffi::OsStr::from_bytes(&buffer[..end])))
}

#[cfg(windows)]
fn real_path(file: &fs::File) -> io::Result<PathBuf> {
    use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;
    let mut buffer = vec![0u16; 1024];
    loop {
        // SAFETY: the handle is open and the buffer is writable for its length.
        let length = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle().cast(),
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                0,
            )
        } as usize;
        if length == 0 {
            return Err(io::Error::last_os_error());
        }
        if length < buffer.len() {
            buffer.truncate(length);
            return Ok(std::ffi::OsString::from_wide(&buffer).into());
        }
        buffer.resize(length, 0);
    }
}

#[cfg(not(any(target_os = "linux", target_vendor = "apple", windows)))]
fn real_path(_: &fs::File) -> io::Result<PathBuf> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "this system cannot say where an opened file is, so Files reads nothing",
    ))
}

/// Where a listed path leads: every link resolved, or, while nothing is
/// there, the folders above it.
fn leads_to(listed: &Path) -> Option<PathBuf> {
    listed.canonicalize().ok().or_else(|| own_path(listed))
}

/// How a root reads: its path without Windows' verbatim prefix, which
/// canonicalising adds (`\\?\C:\work` reads `C:\work`, `\\?\UNC\host\share`
/// reads `\\host\share`). Only the name changes; the path stays verbatim.
/// `path` with the folders above it resolved but not itself: where it
/// stands, not where it leads.
fn own_path(path: &Path) -> Option<PathBuf> {
    Some(path.parent()?.canonicalize().ok()?.join(path.file_name()?))
}

fn label(path: &str) -> String {
    if let Some(share) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{share}")
    } else {
        path.strip_prefix(r"\\?\").unwrap_or(path).to_owned()
    }
}

/// An absolute path whose last component is a name, not `.` or `..`.
/// `path` as a path from the root of the file system: one written from
/// `~` (`~/notes`, as a prompt or a session names it) starts at `home`.
/// What it names is checked after, as any path's is.
fn absolute(path: &str, home: Option<&Path>) -> Result<PathBuf, FilesError> {
    let path = match (path.strip_prefix('~'), home) {
        (Some(""), Some(home)) => home.to_string_lossy().into_owned(),
        (Some(rest), Some(home)) if rest.starts_with('/') => {
            home.join(&rest[1..]).to_string_lossy().into_owned()
        }
        _ => path.to_owned(),
    };
    let path = path.as_str();
    // Windows does not normalize dot components under a verbatim prefix.
    // Check the original spelling: Path::components can discard `.` and
    // verbatim paths may contain either separator in client input.
    #[cfg(windows)]
    if path.starts_with(r"\\?\")
        && path
            .split(['\\', '/'])
            .any(|part| part == "." || part == "..")
    {
        return Err(FilesError::Outside);
    }
    let path = Path::new(path);
    if !path.is_absolute() || path.as_os_str().as_encoded_bytes().contains(&0) {
        return Err(FilesError::Outside);
    }
    match path.components().next_back() {
        Some(Component::CurDir | Component::ParentDir) => Err(FilesError::Outside),
        _ => Ok(path.to_path_buf()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::Scratch;

    /// A write's folder swapped for a link out of the roots: after the look
    /// it is refused when opened; once opened, a write goes to the folder
    /// that was checked, wherever it moved, never through the link.
    #[cfg(target_os = "linux")]
    /// A path written from `~` (a prompt's `~/notes.txt`) reads from the
    /// home folder, and is held to the roots as any other.
    #[test]
    fn a_path_from_home_starts_at_the_home_folder() {
        let scratch = Scratch::new();
        let home = scratch.dir("home");
        let other = scratch.dir("other");
        fs::write(home.join("notes.txt"), "mine").unwrap();
        let roots = Roots::new(std::slice::from_ref(&other), Some(&home)).unwrap();
        assert!(
            matches!(roots.existing("~/notes.txt"), Err(FilesError::Outside)),
            "home is no root here"
        );
        let roots = Roots::new(std::slice::from_ref(&home), Some(&home)).unwrap();
        let home = home.canonicalize().unwrap();
        assert_eq!(
            roots.existing("~/notes.txt").unwrap(),
            home.join("notes.txt")
        );
        assert_eq!(roots.existing("~").unwrap(), home);
        assert!(matches!(
            roots.existing("~/../other"),
            Err(FilesError::Outside)
        ));
        assert!(roots.existing("~user/notes.txt").is_err());
        let roots = Roots::new(std::slice::from_ref(&home), None).unwrap();
        assert!(roots.existing("~/notes.txt").is_err(), "no home, no ~");
    }

    /// A Windows drive path, as Perttu and a chat write it, names the drive
    /// where WSL mounts it, and is held to the roots as any other.
    /// A path served to connectors is one inside a withheld one; any other
    /// is a mistake in the config, refused rather than serving more.
    #[test]
    fn a_path_served_to_connectors_lies_inside_a_withheld_one() {
        let scratch = Scratch::new();
        let root = scratch.dir("root");
        let withheld = root.join("keys");
        let roots = || Roots::new(std::slice::from_ref(&root), None).unwrap();
        for served in [root.clone(), withheld.clone(), root.join("other/a.env")] {
            assert!(
                (roots())
                    .withholding_from_connectors(vec![withheld.clone()], vec![served.clone()])
                    .is_err(),
                "{}",
                served.display()
            );
        }
        let inside = vec![withheld.join("handy.env")];
        assert!(
            (roots())
                .withholding_from_connectors(vec![withheld], inside)
                .is_ok()
        );
    }

    /// The record is withheld before the first call made it, also where the
    /// node's folder is reached through a link (ahjo-sjwo).
    #[cfg(unix)]
    #[test]
    fn a_record_not_there_yet_is_withheld_through_a_linked_folder() {
        let scratch = Scratch::new();
        let root = scratch.dir("root").canonicalize().unwrap();
        let real = root.join("dotfiles/ahjo");
        fs::create_dir_all(&real).unwrap();
        std::os::unix::fs::symlink(&real, root.join("ahjo")).unwrap();
        let roots = Roots::new(std::slice::from_ref(&root), None)
            .unwrap()
            .keeping_from_connectors(root.join("ahjo/calls.jsonl"));
        for folder in [&real, &root.join("ahjo")] {
            assert!(roots.withholds(&folder.join("calls.jsonl")), "{folder:?}");
            assert!(!roots.withholds(&folder.join("config.toml")), "{folder:?}");
            assert!(roots.holds(folder), "{folder:?}");
        }
        assert!(roots.holds(&root.join("dotfiles")));
        assert!(!roots.holds(&real.join("config.toml")));
    }

    /// A withheld path that cannot be looked at closes every file to chats.
    /// It is named in the log once, not for each file asked for, and again
    /// after it could be looked at.
    #[cfg(unix)]
    #[test]
    fn a_withheld_path_that_cannot_be_looked_at_is_named_once() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = Scratch::new();
        let root = scratch.dir("root");
        let shut = scratch.dir("root/shut");
        let open = scratch.file("root/open", "x");
        let key = scratch.file("root/shut/key", "x");
        let roots = Roots::new(std::slice::from_ref(&root), None).unwrap();
        let roots = (roots.withholding_from_connectors(vec![key.clone()], vec![])).unwrap();
        let set = |mode| fs::set_permissions(&shut, fs::Permissions::from_mode(mode)).unwrap();
        let named = || roots.unlooked.lock().unwrap().contains(&key);
        assert!(!roots.withholds(&open) && !named());
        set(0o000);
        // Root looks at it all the same.
        if fs::metadata(&key).is_err() {
            assert!(roots.withholds(&open) && named());
            let error = io::Error::from(io::ErrorKind::PermissionDenied);
            assert!(!roots.unlooked(&key, Some(&error)), "named once");
            assert!(roots.withholds(&key) && named(), "known by its name");
            assert_eq!(roots.withheld_from_connectors_missing().count(), 0);
        }
        set(0o755);
        assert!(!roots.withholds(&open) && !named());
    }

    /// A withheld file or folder is withheld by every name that opens it,
    /// not only the listed one, and one not there yet in any letter case;
    /// so is a move of a folder above it (ahjo-sr6w). A hard link stands in
    /// for a drive's other spelling where the test's drive has none; with
    /// TMPDIR on a Windows drive the spellings themselves are tried.
    #[test]
    fn what_is_withheld_is_withheld_by_every_name_that_opens_it() {
        let scratch = Scratch::new();
        let root = scratch.dir("root");
        let desk = scratch.dir("root/desk");
        let media = scratch.dir("root/desk/media");
        let key = scratch.file("root/desk/key.env", "x");
        scratch.file("root/desk/media/a.png", "x");
        fs::hard_link(&key, root.join("other.env")).unwrap();
        let later = desk.join("later/calls.jsonl");
        let withheld = vec![media.clone(), key, later];
        let roots = Roots::new(std::slice::from_ref(&root), None).unwrap();
        let roots = (roots.withholding_from_connectors(withheld.clone(), vec![])).unwrap();
        let mut hidden = vec![
            "other.env",
            "desk/LATER/calls.jsonl",
            "desk/later/Calls.JSONL",
        ];
        let mut holding = vec!["desk", "desk/Later"];
        if root.join("DESK").exists() {
            hidden.extend([
                "DESK/media",
                "desk/Media/A.png",
                "Desk/MEDIA/new/b.png",
                "desk/KEY.env",
            ]);
            holding.extend(["DESK", "Desk/Media"]);
        }
        for path in hidden {
            let path = root.join(path);
            assert!(roots.withholds(&path), "{path:?}");
            assert!(
                !in_connector_scope(&path, std::slice::from_ref(&root), &withheld),
                "{path:?}"
            );
        }
        for path in holding {
            assert!(roots.holds(&root.join(path)), "{path}");
        }
        for path in [
            "desk",
            "desk/later",
            "desk/LATER/open.txt",
            "desk/media-open",
        ] {
            assert!(!roots.withholds(&root.join(path)), "{path}");
        }
        assert!(!roots.holds(&desk.join("open")));
    }

    #[cfg(unix)]
    #[test]
    fn a_windows_drive_path_reads_as_its_wsl_path() {
        let scratch = Scratch::new();
        let sandbox = scratch.dir("mnt/e/AI_sandbox");
        let other = scratch.dir("mnt/e/other");
        fs::write(sandbox.join("x.txt"), "in").unwrap();
        fs::write(other.join("y.txt"), "out").unwrap();
        let mut roots = Roots::new(std::slice::from_ref(&sandbox), None).unwrap();
        roots.drives = scratch.dir("mnt").to_str().unwrap().to_owned();
        let x = sandbox.canonicalize().unwrap().join("x.txt");
        for written in [
            r"E:\AI_sandbox\x.txt",
            "E:/AI_sandbox/x.txt",
            r"e:\AI_sandbox/x.txt",
        ] {
            assert_eq!(roots.existing(written).unwrap(), x, "{written}");
        }
        assert_eq!(roots.open(r"E:\AI_sandbox\x.txt").unwrap().1, x);
        assert!(matches!(
            roots.existing(r"E:\other\y.txt"),
            Err(FilesError::Outside)
        ));
        assert!(matches!(
            roots.existing(r"E:\AI_sandbox\..\other\y.txt"),
            Err(FilesError::Outside)
        ));
        // Only a drive letter, a colon and a slash make a drive path.
        assert_eq!(roots.local("E:x"), "E:x");
        assert_eq!(roots.local("/mnt/e/x"), "/mnt/e/x");
    }

    #[test]
    fn a_folder_swapped_for_a_link_is_not_written_through() {
        let scratch = Scratch::new();
        let root = scratch.dir("root");
        let outside = scratch.dir("outside");
        fs::create_dir(root.join("dir")).unwrap();
        fs::create_dir(outside.join("dir")).unwrap();
        let roots = Roots::new(std::slice::from_ref(&root), None).unwrap();
        let named = root.join("dir/new.txt");
        let swap = || {
            fs::rename(root.join("dir"), root.join("was")).unwrap();
            std::os::unix::fs::symlink(outside.join("dir"), root.join("dir")).unwrap();
        };
        let unswap = || {
            fs::remove_file(root.join("dir")).unwrap();
            fs::rename(root.join("was"), root.join("dir")).unwrap();
        };

        let looked = roots.entry(named.to_str().unwrap()).unwrap();
        swap();
        assert!(matches!(roots.place_of(&looked), Err(FilesError::Outside)));
        assert!(matches!(
            roots.place(named.to_str().unwrap()),
            Err(FilesError::Outside)
        ));
        unswap();

        let place = roots.place(named.to_str().unwrap()).unwrap();
        swap();
        fs::write(place.path(), "mine").unwrap();
        fs::create_dir(place.path().with_file_name("made")).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("was/new.txt")).unwrap(),
            "mine"
        );
        assert!(root.join("was/made").is_dir());
        assert_eq!(fs::read_dir(outside.join("dir")).unwrap().count(), 0);
    }

    /// What `open` and `open_folder` do, with a link swapped in between the
    /// look and the open: the folder holding the file is replaced by a link
    /// to a folder outside the roots.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_link_swapped_in_after_the_look_is_refused_when_opened() {
        let scratch = Scratch::new();
        let root = scratch.dir("root");
        let outside = scratch.dir("outside");
        fs::create_dir(root.join("dir")).unwrap();
        fs::write(root.join("dir/note.txt"), "mine").unwrap();
        fs::create_dir(outside.join("dir")).unwrap();
        fs::write(outside.join("dir/note.txt"), "secret").unwrap();
        let roots = Roots::new(std::slice::from_ref(&root), None).unwrap();
        let named = root.join("dir/note.txt");
        let looked = roots.existing(named.to_str().unwrap()).unwrap();
        let folder = roots.existing(root.join("dir").to_str().unwrap()).unwrap();
        assert!(roots.open(named.to_str().unwrap()).is_ok());

        fs::rename(root.join("dir"), root.join("was")).unwrap();
        std::os::unix::fs::symlink(outside.join("dir"), root.join("dir")).unwrap();

        let file = fs::File::open(&looked).unwrap();
        assert!(matches!(
            roots.opened_within(&file, &looked, None),
            Err(FilesError::Outside)
        ));
        let opened = OpenFolder::open(&folder).unwrap();
        assert!(matches!(
            roots.opened_within(opened.file.as_ref().unwrap(), &folder, None),
            Err(FilesError::Outside)
        ));
        // Asked again, the name is checked and refused too.
        assert!(matches!(
            roots.open(named.to_str().unwrap()),
            Err(FilesError::Outside)
        ));
    }

    /// A named pipe under a root is refused at once, never waited on for a
    /// writer that does not come.
    #[cfg(unix)]
    #[test]
    fn a_named_pipe_is_refused_without_waiting() {
        let scratch = Scratch::new();
        let root = scratch.dir("root");
        let pipe = root.join("pipe");
        let name = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
        // SAFETY: the name is a NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let roots = Roots::new(std::slice::from_ref(&root), None).unwrap();
        let (folder, file) = (root.to_str().unwrap(), "pipe");
        assert!(matches!(
            roots.open(pipe.to_str().unwrap()),
            Err(FilesError::NotFile)
        ));
        assert!(matches!(
            roots.open_in_folder(folder, file),
            Err(FilesError::NotFile)
        ));
    }

    #[test]
    fn a_root_reads_without_the_verbatim_prefix() {
        assert_eq!(label(r"\\?\C:\Users\me\work"), r"C:\Users\me\work");
        assert_eq!(label(r"\\?\UNC\host\share\x"), r"\\host\share\x");
        assert_eq!(label("/home/me/work"), "/home/me/work");
    }

    #[cfg(windows)]
    #[test]
    fn verbatim_dot_components_cannot_escape_roots() {
        let scratch = Scratch::new();
        let root = scratch.dir("root");
        scratch.file("outside.txt", "secret");
        let roots = Roots::new(std::slice::from_ref(&root), None).unwrap();
        let root = root.to_str().unwrap();
        assert!(root.starts_with(r"\\?\"));

        for suffix in [
            r"\..\outside.txt",
            r"\..\missing.txt",
            r"\..\root\inside.txt",
            r"\.\inside.txt",
            r"/../outside.txt",
            r"\../missing.txt",
            r"/./inside.txt",
            r"\..",
            r"\.",
        ] {
            let path = format!("{root}{suffix}");
            assert!(
                matches!(roots.existing(&path), Err(FilesError::Outside)),
                "existing: {path}"
            );
            assert!(
                matches!(roots.entry(&path), Err(FilesError::Outside)),
                "entry: {path}"
            );
        }
    }

    #[test]
    fn names_the_home_root_with_a_tilde() {
        let scratch = Scratch::new();
        let other = scratch.dir("other");
        let roots = Roots::new(&[scratch.path(), other.clone()], Some(&scratch.path())).unwrap();
        let names: Vec<String> = roots.list().into_iter().map(|r| r.name).collect();
        // The name drops Windows' verbatim prefix; the path keeps it.
        let other = other.to_str().unwrap();
        let shown = other.strip_prefix(r"\\?\").unwrap_or(other);
        assert_eq!(names, ["~".to_owned(), shown.to_owned()]);
    }

    #[test]
    fn a_withheld_folder_is_outside_though_a_root_holds_it() {
        let scratch = Scratch::new();
        let root = scratch.dir("root");
        let apps = root.join("apps");
        let roots = Roots::new(std::slice::from_ref(&root), None)
            .unwrap()
            .withholding(vec![apps.clone()]);
        // Withheld before it exists, so one made later is withheld too.
        std::fs::create_dir_all(apps.join("windows")).unwrap();
        std::fs::write(apps.join("windows/ahjo.exe"), "x").unwrap();
        let exe = apps.join("windows/ahjo.exe");
        assert!(matches!(
            roots.existing(exe.to_str().unwrap()),
            Err(FilesError::Outside)
        ));
        assert!(matches!(
            roots.entry(apps.join("windows/version.dll").to_str().unwrap()),
            Err(FilesError::Outside)
        ));
        assert!(matches!(
            roots.existing(apps.to_str().unwrap()),
            Err(FilesError::Outside)
        ));
        assert!(roots.existing(root.to_str().unwrap()).is_ok());
    }

    #[test]
    fn refuses_a_missing_root() {
        let scratch = Scratch::new();
        assert!(Roots::new(&[scratch.path().join("gone")], None).is_err());
    }

    #[test]
    fn refuses_relative_and_outside_paths() {
        let scratch = Scratch::new();
        let root = scratch.dir("root");
        scratch.file("outside.txt", "x");
        let roots = Roots::new(std::slice::from_ref(&root), None).unwrap();
        let outside = scratch.path().join("outside.txt");
        assert!(matches!(
            roots.existing("relative"),
            Err(FilesError::Outside)
        ));
        assert!(matches!(
            roots.existing(outside.to_str().unwrap()),
            Err(FilesError::Outside)
        ));
        // Use a native, non-verbatim path: Windows canonical paths have a
        // verbatim prefix, under which the OS does not interpret `..`.
        let native_root = std::env::temp_dir()
            .join(scratch.path().file_name().unwrap())
            .join("root");
        let climb = native_root.join("..").join("outside.txt");
        let climb = climb.to_str().unwrap();
        assert!(matches!(roots.existing(climb), Err(FilesError::Outside)));
        assert!(matches!(roots.entry(climb), Err(FilesError::Outside)));
    }

    #[test]
    fn a_root_itself_reads_but_never_changes() {
        let scratch = Scratch::new();
        let root = scratch.dir("root");
        let roots = Roots::new(std::slice::from_ref(&root), None).unwrap();
        let text = root.to_str().unwrap();
        assert_eq!(roots.existing(text).unwrap(), root.canonicalize().unwrap());
        assert!(matches!(roots.entry(text), Err(FilesError::Root)));
        let filesystem_root = root.ancestors().last().unwrap();
        assert!(matches!(
            roots.entry(filesystem_root.to_str().unwrap()),
            Err(FilesError::Root)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_cannot_escape_for_reading() {
        let scratch = Scratch::new();
        let root = scratch.dir("root");
        scratch.file("secret.txt", "x");
        std::os::unix::fs::symlink(scratch.path().join("secret.txt"), root.join("link")).unwrap();
        let roots = Roots::new(std::slice::from_ref(&root), None).unwrap();
        let link = root.join("link");
        assert!(matches!(
            roots.existing(link.to_str().unwrap()),
            Err(FilesError::Outside)
        ));
        // Changing the link itself is allowed: it lives in the root.
        assert_eq!(roots.entry(link.to_str().unwrap()).unwrap(), link);
    }

    #[cfg(unix)]
    #[test]
    fn a_parent_link_cannot_escape_for_changing() {
        let scratch = Scratch::new();
        let root = scratch.dir("root");
        let outside = scratch.dir("outside");
        std::os::unix::fs::symlink(&outside, root.join("door")).unwrap();
        let roots = Roots::new(std::slice::from_ref(&root), None).unwrap();
        let through = root.join("door").join("new.txt");
        assert!(matches!(
            roots.entry(through.to_str().unwrap()),
            Err(FilesError::Outside)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn connector_scope_refuses_outside_and_symlinked_withheld_paths() {
        let scratch = Scratch::new();
        let root = scratch.dir("root").canonicalize().unwrap();
        let private = scratch.dir("root/private").canonicalize().unwrap();
        let alias = scratch.path().join("private-alias");
        std::os::unix::fs::symlink(&private, &alias).unwrap();
        assert!(in_connector_scope(
            &root.join("open"),
            std::slice::from_ref(&root),
            std::slice::from_ref(&alias)
        ));
        assert!(!in_connector_scope(
            &private.join("secret"),
            std::slice::from_ref(&root),
            &[alias]
        ));
        assert!(!in_connector_scope(
            &scratch.path().join("outside"),
            &[root],
            &[]
        ));
    }
}
