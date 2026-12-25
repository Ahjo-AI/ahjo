//! Which project a session belongs to: the one holding the folder it was
//! started in (`#{session_path}`), wherever its panes have gone since. The
//! deepest project holding the folder has it, and a Git worktree's folder
//! counts as the same folder in its main checkout, so work beside a project
//! (`/srv/ahjo-worktrees/x`) is the project's. So does the copy of a folder
//! that a relay run's step works in ([`ahjo_node_kit::copied`]). A folder that is
//! gone is in no project.

use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ahjo_node_kit::{checkout, copied};
use ahjo_terminals_contract::SessionProject;
use ahjo_terminals_contract::commands::ProjectSummary;
use tokio::sync::watch;

use crate::projects::Projects;

/// How long what a folder is on disk is remembered: the list is written
/// each time any session changes.
const FRESH: Duration = Duration::from_secs(10);

/// How long a read waits for one of the same folder that began before it. A
/// disk that does not answer holds up each such caller this long, and its
/// sessions stay private.
const ANOTHERS: Duration = Duration::from_secs(5);

/// Where a session stands, as the sessions list says it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    pub private: bool,
    /// The folder it was started in, while known.
    pub launch_folder: Option<String>,
    pub project: Option<SessionProject>,
}

/// What a folder is on disk, as last read.
#[derive(Clone, PartialEq)]
struct Read {
    /// The paths it goes by ([`ways`]). A folder that has gone keeps those
    /// it had, so it stays private if it was; for one gone before it was
    /// ever read they are not known.
    ways: Vec<PathBuf>,
    gone: bool,
    /// Why it is not known what the folder stands for: it may be a private
    /// one.
    unknown: Option<String>,
}

/// What [`Places::of`] tells of a folder.
pub struct Found {
    /// The paths it goes by; `None` when it may go by others not known.
    pub ways: Option<Vec<PathBuf>>,
    pub project: Option<SessionProject>,
}

#[derive(Default)]
struct Folders {
    read: HashMap<String, (Instant, Read)>,
    /// Folders being read now.
    reading: HashSet<String>,
    /// When each session was first asked about, by its id: a walk begun
    /// since has seen its folder.
    asked: HashMap<String, Instant>,
}

/// Finds folders' projects among the node's. The disk is read behind the
/// caller, who is told by the projects' watch when an answer changed.
pub struct Places {
    projects: Arc<Projects>,
    folders: Mutex<Folders>,
    /// Told when a folder has been read.
    landed: watch::Sender<()>,
}

impl Places {
    pub fn new(projects: Arc<Projects>) -> Places {
        Places {
            projects,
            folders: Mutex::default(),
            landed: watch::channel(()).0,
        }
    }

    /// The paths the `folder` of `session` goes by, and the project holding
    /// it among those the last walk found; `None` until it has been read. A
    /// session asked about for the first time has the projects walked
    /// behind the answer: its project may be new. One made around a running
    /// session shows after the next walk anyone asks for.
    pub fn of(self: &Arc<Self>, session: &str, folder: &str) -> Option<Found> {
        let (read, fresh, asked) = {
            let mut folders = self.folders.lock().unwrap();
            let asked = *(folders.asked.entry(session.to_owned())).or_insert_with(Instant::now);
            let read = folders.read.get(folder);
            let fresh = read.is_some_and(|(at, _)| at.elapsed() < FRESH);
            (read.map(|(_, read)| read.clone()), fresh, asked)
        };
        if !fresh {
            let (places, folder) = (self.clone(), folder.to_owned());
            tokio::spawn(async move { places.read(vec![folder]).await });
        }
        self.projects.walked_since(asked);
        let read = read?;
        let project = match read.gone {
            true => None,
            false => holding(&read.ways, &self.projects.known()),
        };
        let ways = read.unknown.is_none().then_some(read.ways);
        Some(Found { ways, project })
    }

    /// Reads those of `folders` not read lately, so [`Self::of`] can answer.
    /// One never read that another caller is reading now is waited for:
    /// until then its session would count as private.
    pub async fn read(self: &Arc<Self>, mut folders: Vec<String>) {
        let mut landed = self.landed.subscribe();
        let mut anothers = Vec::new();
        {
            let mut known = self.folders.lock().unwrap();
            folders.retain(|folder| {
                if (known.read.get(folder)).is_some_and(|(at, _)| at.elapsed() < FRESH) {
                    return false;
                }
                let mine = known.reading.insert(folder.clone());
                if !mine {
                    anothers.push(folder.clone());
                }
                mine
            });
        }
        if !folders.is_empty() {
            self.read_now(folders).await;
        }
        let read = landed.wait_for(|()| {
            let known = self.folders.lock().unwrap();
            anothers
                .iter()
                .all(|folder| known.read.contains_key(folder))
        });
        let _ = tokio::time::timeout(ANOTHERS, read).await;
    }

    /// Reads `folders`, each marked as being read.
    async fn read_now(self: &Arc<Self>, folders: Vec<String>) {
        let places = self.clone();
        let reading = tokio::task::spawn_blocking(move || {
            let mut changed = false;
            for folder in folders {
                let mut now = ways(Path::new(&folder));
                let mut known = places.folders.lock().unwrap();
                known.reading.remove(&folder);
                let before = known.read.get(&folder).map(|(_, read)| read.clone());
                if now.gone {
                    now = Read {
                        gone: true,
                        ..before.clone().unwrap_or(now)
                    };
                }
                if before.as_ref() != Some(&now) {
                    changed = true;
                    // Not which folder: it may be a private one.
                    if let Some(why) = &now.unknown {
                        eprintln!(
                            "ahjo: a session counts as private: which folder its own stands for is not known: {why}"
                        );
                    }
                }
                known.read.insert(folder, (Instant::now(), now));
                drop(known);
                places.landed.send_replace(());
            }
            if changed {
                places.projects.tell();
            }
        });
        if let Err(error) = reading.await {
            eprintln!("ahjo: reading sessions' folders: {error}");
        }
    }
}

/// The deepest project holding the first of `ways` that any project holds.
fn holding(ways: &[PathBuf], projects: &[ProjectSummary]) -> Option<SessionProject> {
    ways.iter().find_map(|way| {
        projects
            .iter()
            .filter(|p| way.starts_with(&p.path))
            .max_by_key(|p| Path::new(&p.path).components().count())
            .map(|p| SessionProject {
                folder: p.path.clone(),
                name: p.name.clone(),
            })
    })
}

/// What `folder` is on disk. The paths it goes by have the one that decides
/// first in front: the furthest it stands for ([`copied::origins`]), back to
/// itself with links resolved, and as given.
fn ways(folder: &Path) -> Read {
    let real = match folder.canonicalize() {
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Read {
                ways: Vec::new(),
                gone: true,
                unknown: Some("it was gone before it was read".into()),
            };
        }
        // Windows resolves to a `\\?\` path, which no project is written as.
        Ok(real) if cfg!(unix) => real,
        // Another user's folder may not be readable; its path still says
        // which project it is in.
        _ => folder.to_path_buf(),
    };
    let (mut ways, unknown) = match copied::origins(&real) {
        Ok(ways) => (ways, None),
        Err(error) => {
            let main = checkout::in_main(&real);
            let ways = std::iter::once(real).chain(main).collect();
            (ways, Some(error.to_string()))
        }
    };
    ways.reverse();
    ways.push(folder.to_path_buf());
    ways.dedup();
    Read {
        ways,
        gone: false,
        unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::Launcher;
    use futures_util::FutureExt;

    fn project(path: &Path, name: &str) -> ProjectSummary {
        ProjectSummary {
            path: path.display().to_string(),
            name: name.into(),
            status: None,
            about: None,
            prefix: None,
            git: true,
            unreadable: None,
        }
    }

    /// The app's list starts a read and does not wait for it; a command that
    /// asks meanwhile must not take the session for a private one.
    #[tokio::test]
    async fn a_folder_another_caller_is_reading_is_waited_for_only_while_it_was_never_read() {
        let dir = ahjo_testkit::fresh_dir("ahjo-place-reading");
        let launcher = Launcher::load(dir.join("launch.conf")).unwrap();
        let projects = Arc::new(Projects::new(Arc::new(launcher), "bd".into(), None));
        let places = Arc::new(Places::new(projects));
        let folder = dir.display().to_string();
        let being_read = || {
            places
                .folders
                .lock()
                .unwrap()
                .reading
                .insert(folder.clone())
        };

        assert!(being_read());
        let mut asked = std::pin::pin!(places.read(vec![folder.clone()]));
        let answered = asked.as_mut().now_or_never();
        assert!(answered.is_none(), "it waits for the other read");
        assert!(places.of("$0", &folder).is_none());
        places.read_now(vec![folder.clone()]).await;
        asked.await;
        assert!(places.of("$0", &folder).is_some());

        // Read before, it answers by that while it is read again.
        let long_ago = Instant::now().checked_sub(FRESH).unwrap();
        places
            .folders
            .lock()
            .unwrap()
            .read
            .get_mut(&folder)
            .unwrap()
            .0 = long_ago;
        assert!(being_read());
        let answered = places.read(vec![folder.clone()]).now_or_never();
        assert!(answered.is_some(), "it does not wait");
    }

    /// A folder gone before the node read it may have been a private one's
    /// copy or worktree; one read before keeps what it was (ahjo-cq1t).
    #[tokio::test]
    async fn a_folder_gone_before_it_was_read_is_not_known_and_one_gone_since_is() {
        let dir = ahjo_testkit::fresh_dir("ahjo-place-gone");
        let launcher = Launcher::load(dir.join("launch.conf")).unwrap();
        let projects = Arc::new(Projects::new(Arc::new(launcher), "bd".into(), None));
        let places = Arc::new(Places::new(projects));
        let folder = |name: &str| dir.join(name).display().to_string();
        std::fs::create_dir(dir.join("read")).unwrap();
        std::fs::write(dir.join("file"), "").unwrap();
        let (read, gone, under_a_file) = (folder("read"), folder("gone"), folder("file/gone"));

        places.read_now(vec![read.clone()]).await;
        std::fs::remove_dir(dir.join("read")).unwrap();
        // Read twice: a second look at a gone folder teaches nothing.
        for _ in 0..2 {
            let all = vec![read.clone(), gone.clone(), under_a_file.clone()];
            places.read_now(all).await;
            for unknown in [&gone, &under_a_file] {
                assert!(places.of("$0", unknown).unwrap().ways.is_none());
            }
            let ways = places.of("$1", &read).unwrap().ways.unwrap();
            assert!(ways.contains(&PathBuf::from(&read)));
        }
    }

    #[test]
    fn a_folder_is_in_the_deepest_project_holding_it_and_a_worktree_in_its_main_checkouts() {
        let root = ahjo_testkit::fresh_dir("ahjo-place")
            .canonicalize()
            .unwrap();
        let make = |path: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(&path).unwrap();
            path
        };
        let (app, deep) = (make("app"), make("app/parts/deep"));
        make("app/.git/worktrees/fix");
        make("app/.git/modules/lib");
        let projects = [
            project(&root, "Shared"),
            project(&app, "App"),
            project(&deep, "Deep"),
            project(&make("wt-listed"), "Copy"),
        ];
        let of = |folder: &Path| holding(&ways(folder).ways, &projects).map(|p| p.name);
        let named = |name: &str| Some(name.to_owned());

        assert_eq!(of(&app), named("App"));
        assert_eq!(
            of(&PathBuf::from(format!("{}/", app.display()))),
            named("App")
        );
        assert_eq!(of(&make("app/src")), named("App"));
        assert_eq!(of(&make("app/parts/deep/x")), named("Deep"));
        assert_eq!(
            of(&make("application")),
            named("Shared"),
            "a longer name is another folder"
        );

        let gitdir = format!(
            "gitdir: {}\n",
            root.join("app/.git/worktrees/fix").display()
        );
        for worktree in ["wt/fix", "wt-listed"] {
            let worktree = make(worktree);
            std::fs::write(worktree.join(".git"), &gitdir).unwrap();
            assert_eq!(of(&worktree), named("App"));
            let inside = worktree.join("parts/deep");
            std::fs::create_dir_all(&inside).unwrap();
            assert_eq!(of(&inside), named("Deep"));
        }
        let relative = make("wt/relative");
        std::fs::write(
            relative.join(".git"),
            "gitdir: ../../app/.git/worktrees/fix\n",
        )
        .unwrap();
        assert_eq!(of(&relative), named("App"));
        // A submodule's `.git` is a file too, and it is where it is.
        let lib = make("lib");
        std::fs::write(lib.join(".git"), "gitdir: ../app/.git/modules/lib\n").unwrap();
        assert_eq!(of(&lib), named("Shared"));

        // A relay run's copy of a folder, or of a worktree, is that folder's,
        // wherever in the copy.
        std::fs::create_dir_all(root.join("wt/fix/x")).unwrap();
        for (n, original) in ["app", "wt/fix"].into_iter().enumerate() {
            let holder = make(&format!("copies/{n}/step"));
            copied::mark(&holder, &root.join(original)).unwrap();
            for copy in ["work", "work/x", "work/parts/deep"] {
                let copy = make(&format!("copies/{n}/step/{copy}"));
                let deep = copy.ends_with("deep");
                let project = if deep { "Deep" } else { "App" };
                assert_eq!(of(&copy), named(project), "{}", copy.display());
            }
        }

        assert_eq!(
            of(&root.join("app/gone")),
            None,
            "a folder that is gone is in none"
        );
        assert_eq!(of(Path::new("/")), None);
    }
}
