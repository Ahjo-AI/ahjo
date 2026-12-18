//! Which project a session belongs to: the one holding the folder it was
//! started in (`#{session_path}`), wherever its panes have gone since. The
//! deepest project holding the folder has it, and a Git worktree's folder
//! counts as the same folder in its main checkout, so work beside a project
//! (`/srv/ahjo-worktrees/x`) is the project's. A folder that is gone is in
//! no project.

use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ahjo_terminals_contract::SessionProject;
use ahjo_terminals_contract::commands::ProjectSummary;

use crate::projects::Projects;

/// How long what a folder is on disk is remembered: the list is written
/// each time any session changes.
const FRESH: Duration = Duration::from_secs(10);

/// Where a session stands, as the sessions list says it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    pub private: bool,
    /// The folder it was started in, while known.
    pub launch_folder: Option<String>,
    pub project: Option<SessionProject>,
}

/// What a folder is on disk, as last read.
#[derive(Clone, Default, PartialEq)]
struct Read {
    /// The paths it goes by ([`ways`]). A folder that has gone keeps those
    /// it had, so it stays private if it was.
    ways: Vec<PathBuf>,
    gone: bool,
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
}

impl Places {
    pub fn new(projects: Arc<Projects>) -> Places {
        Places {
            projects,
            folders: Mutex::default(),
        }
    }

    /// The paths the `folder` of `session` goes by, and the project holding
    /// it among those the last walk found; `None` until it has been read. A
    /// session asked about for the first time has the projects walked
    /// behind the answer: its project may be new. One made around a running
    /// session shows after the next walk anyone asks for.
    pub fn of(
        self: &Arc<Self>,
        session: &str,
        folder: &str,
    ) -> Option<(Vec<PathBuf>, Option<SessionProject>)> {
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
        Some((read.ways, project))
    }

    /// Reads those of `folders` not read lately, so [`Self::of`] can answer.
    pub async fn read(self: &Arc<Self>, mut folders: Vec<String>) {
        {
            let mut known = self.folders.lock().unwrap();
            folders.retain(|folder| {
                let fresh = known.read.get(folder);
                fresh.is_none_or(|(at, _)| at.elapsed() >= FRESH)
                    && known.reading.insert(folder.clone())
            });
        }
        if folders.is_empty() {
            return;
        }
        let places = self.clone();
        let reading = tokio::task::spawn_blocking(move || {
            let mut changed = false;
            for folder in folders {
                let ways = ways(Path::new(&folder));
                let mut known = places.folders.lock().unwrap();
                known.reading.remove(&folder);
                let before = known.read.get(&folder).map(|(_, read)| read.clone());
                let now = match ways.is_empty() {
                    true => Read {
                        ways: before.clone().unwrap_or_default().ways,
                        gone: true,
                    },
                    false => Read { ways, gone: false },
                };
                changed |= before.as_ref() != Some(&now);
                known.read.insert(folder, (Instant::now(), now));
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

/// The paths `folder` goes by, the one that decides first: in its
/// worktree's main checkout, with links resolved, and as given. None when
/// the folder is gone.
fn ways(folder: &Path) -> Vec<PathBuf> {
    let real = match folder.canonicalize() {
        Err(error) if error.kind() == ErrorKind::NotFound => return Vec::new(),
        // Windows resolves to a `\\?\` path, which no project is written as.
        Ok(real) if cfg!(unix) => real,
        // Another user's folder may not be readable; its path still says
        // where it is.
        _ => folder.to_path_buf(),
    };
    let mut ways: Vec<PathBuf> = in_main_checkout(&real).into_iter().collect();
    ways.push(real);
    ways.push(folder.to_path_buf());
    ways.dedup();
    ways
}

/// Where `folder` would be in the main checkout of the Git worktree it is
/// in; `None` outside a worktree. A worktree's `.git` is a file naming its
/// folder in the main checkout's (`gitdir: /srv/ahjo/.git/worktrees/x`).
fn in_main_checkout(folder: &Path) -> Option<PathBuf> {
    let (top, git) = folder.ancestors().find_map(|dir| {
        let git = dir.join(".git");
        git.exists().then_some((dir, git))
    })?;
    if !git.is_file() {
        return None;
    }
    let said = std::fs::read_to_string(&git).ok()?;
    let own = top.join(said.strip_prefix("gitdir:")?.trim());
    let worktrees = own.parent()?;
    let shared = worktrees.parent()?;
    if worktrees.file_name()? != "worktrees" || shared.file_name()? != ".git" {
        return None;
    }
    let main = shared.parent()?;
    let main = match main.canonicalize() {
        Ok(real) if cfg!(unix) => real,
        Ok(_) => main.to_path_buf(),
        Err(_) => return None,
    };
    Some(main.join(folder.strip_prefix(top).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let of = |folder: &Path| holding(&ways(folder), &projects).map(|p| p.name);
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

        assert_eq!(
            of(&root.join("app/gone")),
            None,
            "a folder that is gone is in none"
        );
        assert_eq!(of(Path::new("/")), None);
    }
}
