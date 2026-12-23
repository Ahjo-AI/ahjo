//! What tells which files of the brain changed. On Linux the kernel queues a
//! change before the program that made it goes on, so whoever asks here
//! after a change hears of it, and only what it names is read again. Other
//! systems tell of a change some time later: there the whole folder is
//! looked through for each answer, and their events only wake the index.

use std::collections::BTreeSet;

/// What may be other than when it was last asked.
#[derive(Debug, PartialEq)]
pub enum Changed {
    /// The files and folders at these paths.
    #[cfg_attr(
        not(target_os = "linux"),
        expect(dead_code, reason = "only Linux tells which ones in time")
    )]
    Only(BTreeSet<String>),
    /// Anything.
    All,
}

pub use system::{Listener, Watch};

#[cfg(target_os = "linux")]
mod system {
    use std::collections::{BTreeMap, BTreeSet, HashMap};
    use std::fs;
    use std::mem::MaybeUninit;
    use std::os::fd::OwnedFd;
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::net::UnixStream;
    use std::path::Path;
    use std::sync::Arc;
    use std::thread;

    use rustix::event::epoll;
    use rustix::fs::inotify::{self, ReadFlags, WatchFlags};
    use rustix::io::Errno;

    use super::Changed;
    use crate::pages::inside;

    /// Folders of these are changed by other machines, or by Windows, which
    /// the kernel here does not hear: NFS, SMB, CIFS, 9P and FUSE.
    const UNHEARD: [u32; 6] = [
        0x6969,
        0x517b,
        0xff53_4d42,
        0xfe53_4d42,
        0x0102_1997,
        0x6573_5546,
    ];

    /// Hears what changes in the folders it is told of.
    #[derive(Default)]
    pub struct Watch {
        events: Option<Arc<OwnedFd>>,
        /// By the number the kernel gives a folder, and the other way round.
        folders: HashMap<i32, String>,
        numbers: BTreeMap<String, i32>,
        /// The brain's folder itself, which may be put in another's place.
        root: Option<(u64, u64)>,
    }

    fn is_unheard(folder: &Path) -> bool {
        rustix::fs::statfs(folder).is_ok_and(|system| {
            // Its type is a number of 32 bits, held in wider ones.
            let kind = u32::try_from(system.f_type & 0xffff_ffff).unwrap_or_default();
            UNHEARD.contains(&kind)
        })
    }

    impl Watch {
        pub fn new(root: &Path) -> Watch {
            let mut watch = Watch::default();
            if !is_unheard(root) {
                let flags = inotify::CreateFlags::CLOEXEC | inotify::CreateFlags::NONBLOCK;
                match inotify::init(flags) {
                    Ok(events) => watch.events = Some(Arc::new(events)),
                    Err(error) => watch.deafen(error),
                }
            }
            watch
        }

        /// Whether it hears of changes at all.
        pub fn is_heard(&self) -> bool {
            self.events.is_some()
        }

        fn deafen(&mut self, why: Errno) {
            eprintln!(
                "ahjo: changes to the pages are not heard ({why}), so each answer looks through \
                 the whole folder; a higher fs.inotify.max_user_watches mends that"
            );
            *self = Watch::default();
        }

        /// Hears what changes in the folder at `path` from now on. Whoever
        /// lists it does so after this, so nothing falls between.
        pub fn folder(&mut self, root: &Path, path: &str) {
            let Some(events) = self.events.clone() else {
                return;
            };
            let place = root.join(path);
            // Another file system may be mounted on any folder.
            if is_unheard(&place) {
                *self = Watch::default();
                return;
            }
            let mut flags = WatchFlags::MODIFY
                | WatchFlags::CLOSE_WRITE
                | WatchFlags::ATTRIB
                | WatchFlags::CREATE
                | WatchFlags::DELETE
                | WatchFlags::MOVED_FROM
                | WatchFlags::MOVED_TO
                | WatchFlags::ONLYDIR;
            if path.is_empty() {
                self.root = fs::metadata(root).ok().map(|at| (at.dev(), at.ino()));
            } else {
                flags |= WatchFlags::DONT_FOLLOW;
            }
            match inotify::add_watch(&events, &place, flags) {
                Ok(number) => {
                    // A folder that moved keeps its number.
                    if let Some(was) = self.folders.insert(number, path.to_owned())
                        && was != path
                        && self.numbers.get(&was) == Some(&number)
                    {
                        self.numbers.remove(&was);
                    }
                    self.numbers.insert(path.to_owned(), number);
                }
                Err(error @ (Errno::NOSPC | Errno::NOMEM)) => self.deafen(error),
                // It went, or may not be read, which listing it tells.
                Err(_) => {}
            }
        }

        /// `path`, or the outermost folder it is in that is not heard.
        pub fn unheard(&self, path: &str) -> String {
            (path.match_indices('/'))
                .map(|(at, _)| &path[..at])
                .find(|folder| !self.numbers.contains_key(*folder))
                .unwrap_or(path)
                .to_owned()
        }

        /// What changed since this was last asked, up to now.
        pub fn changed(&mut self, root: &Path) -> Changed {
            let Some(events) = self.events.clone() else {
                return Changed::All;
            };
            let now = fs::metadata(root).ok().map(|at| (at.dev(), at.ino()));
            let mut is_all = self.root.is_none() || now != self.root;
            let mut paths = BTreeSet::new();
            let mut room = [MaybeUninit::uninit(); 16 * 1024];
            let mut reader = inotify::Reader::new(&*events, &mut room);
            loop {
                let event = match reader.next() {
                    Ok(event) => event,
                    Err(Errno::INTR) => continue,
                    Err(Errno::AGAIN) => break,
                    Err(error) => {
                        self.deafen(error);
                        return Changed::All;
                    }
                };
                let (number, what) = (event.wd(), event.events());
                if what.contains(ReadFlags::QUEUE_OVERFLOW) {
                    is_all = true;
                    continue;
                }
                if what.contains(ReadFlags::IGNORED) {
                    if let Some(was) = self.folders.remove(&number)
                        && self.numbers.get(&was) == Some(&number)
                    {
                        self.numbers.remove(&was);
                    }
                    continue;
                }
                let Some(folder) = self.folders.get(&number).cloned() else {
                    continue;
                };
                let Some(name) = event.file_name() else {
                    // Its own folder is told of it too, but for the topmost.
                    is_all |= folder.is_empty();
                    continue;
                };
                let is_folder = what.contains(ReadFlags::ISDIR);
                let Ok(name) = name.to_str() else {
                    // Told as a fault of the folder it is in.
                    is_all |= folder.is_empty();
                    paths.insert(folder);
                    continue;
                };
                if name.starts_with('.') || !is_folder && !name.ends_with(".md") {
                    continue;
                }
                let path = inside(&folder, name);
                if is_folder && what.intersects(ReadFlags::MOVED_FROM | ReadFlags::DELETE) {
                    self.forget(&events, &path);
                }
                paths.insert(path);
            }
            match is_all {
                true => Changed::All,
                false => Changed::Only(paths),
            }
        }

        /// The folder at `path` is gone from there, with all in it.
        fn forget(&mut self, events: &OwnedFd, path: &str) {
            let within = format!("{path}/");
            let gone: Vec<(String, i32)> = (self.numbers.get_key_value(path).into_iter())
                .chain(
                    (self.numbers.range(within.clone()..))
                        .take_while(|(path, _)| path.starts_with(&within)),
                )
                .map(|(path, number)| (path.clone(), *number))
                .collect();
            for (path, number) in gone {
                self.numbers.remove(&path);
                self.folders.remove(&number);
                // It may be gone with its folder.
                let _ = inotify::remove_watch(events, number);
            }
        }

        /// Runs `wake` after each change, until what it gives is dropped. It
        /// takes nothing from [`changed`](Self::changed).
        pub fn listen(&self, _root: &Path, wake: impl Fn() + Send + 'static) -> Option<Listener> {
            let events = self.events.clone()?;
            match listener(events, wake) {
                Ok(listener) => Some(listener),
                Err(error) => {
                    eprintln!("ahjo: changes to the pages are not heard: {error}");
                    None
                }
            }
        }
    }

    pub struct Listener {
        /// Closed to end the thread.
        stop: Option<UnixStream>,
        thread: Option<thread::JoinHandle<()>>,
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            drop(self.stop.take());
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    fn listener(
        events: Arc<OwnedFd>,
        wake: impl Fn() + Send + 'static,
    ) -> std::io::Result<Listener> {
        const CHANGED: u64 = 0;
        const STOP: u64 = 1;
        let (stop, stopped) = UnixStream::pair()?;
        let both = epoll::create(epoll::CreateFlags::CLOEXEC)?;
        // Only what is new wakes it, whether or not the rest was read.
        let flags = epoll::EventFlags::IN | epoll::EventFlags::ET;
        epoll::add(&both, &*events, epoll::EventData::new_u64(CHANGED), flags)?;
        epoll::add(
            &both,
            &stopped,
            epoll::EventData::new_u64(STOP),
            epoll::EventFlags::IN,
        )?;
        let thread = thread::spawn(move || {
            let (_events, _stopped) = (events, stopped);
            let mut woken = Vec::with_capacity(2);
            loop {
                woken.clear();
                match epoll::wait(&both, rustix::buffer::spare_capacity(&mut woken), None) {
                    Ok(_) | Err(Errno::INTR) => {}
                    Err(error) => {
                        eprintln!("ahjo: changes to the pages are not heard: {error}");
                        return;
                    }
                }
                if woken.iter().any(|event| event.data.u64() == STOP) {
                    return;
                }
                if !woken.is_empty() {
                    wake();
                }
            }
        });
        Ok(Listener {
            stop: Some(stop),
            thread: Some(thread),
        })
    }
}

#[cfg(not(target_os = "linux"))]
mod system {
    use std::path::Path;

    use notify::{RecommendedWatcher, RecursiveMode, Watcher};

    use super::Changed;

    #[derive(Default)]
    pub struct Watch;

    pub struct Listener {
        _watcher: RecommendedWatcher,
    }

    impl Watch {
        pub fn new(_root: &Path) -> Watch {
            Watch
        }

        pub fn is_heard(&self) -> bool {
            false
        }

        pub fn folder(&mut self, _root: &Path, _path: &str) {}

        pub fn unheard(&self, path: &str) -> String {
            path.to_owned()
        }

        pub fn changed(&mut self, _root: &Path) -> Changed {
            Changed::All
        }

        /// Runs `wake` after each change, until what it gives is dropped.
        pub fn listen(&self, root: &Path, wake: impl Fn() + Send + 'static) -> Option<Listener> {
            match listener(root, wake) {
                Ok(listener) => Some(listener),
                Err(error) => {
                    eprintln!("ahjo: changes to the pages are not heard: {error}");
                    None
                }
            }
        }
    }

    fn listener(root: &Path, wake: impl Fn() + Send + 'static) -> notify::Result<Listener> {
        // The events name real paths.
        let root = root.canonicalize().map_err(notify::Error::io)?;
        let here = root.clone();
        let changed = move |event: notify::Result<notify::Event>| {
            let is_change = match event {
                // Reading the files is an event too.
                Ok(event) if event.kind.is_access() => false,
                Ok(event) => {
                    event.need_rescan() || event.paths.iter().any(|path| is_ours(&here, path))
                }
                // Events may have been lost.
                Err(_) => true,
            };
            if is_change {
                wake();
            }
        };
        let mut watcher = notify::recommended_watcher(changed)?;
        watcher.watch(&root, RecursiveMode::Recursive)?;
        Ok(Listener { _watcher: watcher })
    }

    /// Whether the file at `path` may be a page's or the policy's: Git's own
    /// files, and others that a dot hides, are not.
    fn is_ours(root: &Path, path: &Path) -> bool {
        path.strip_prefix(root).map_or(true, |inside| {
            !(inside.components()).any(|part| part.as_os_str().to_string_lossy().starts_with('.'))
        })
    }
}
