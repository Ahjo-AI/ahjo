//! The node's projects: every folder holding a Beads store under the
//! launcher's search roots, found three levels deep, as CHROTE's workspace
//! walk finds them, so a fragment of a name finds it (`kor` is
//! `/srv/games/korpi`). The stores are the register: each may give its
//! project a name, a one-line about and a status (`custom.project.name`,
//! `custom.project.about`, and `custom.project.status` paused or retired),
//! which `bd` reads from it, with the prefix of its issues' ids
//! (`issue_prefix`), by which an issue finds its project.
//!
//! Walked when asked, never on a timer: the first ask walks, and who asks
//! meanwhile shares that walk; a later one
//! answers the last walk at once and, if it is older than [`FRESH`], walks
//! again behind it, so a project made since shows on the next ask. A
//! store's name and status are read again only once it changed (its Dolt
//! manifests' bytes, [`ahjo_issue_contract::issue_ref::store::marker`]).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ahjo_node_kit::checkout;
use ahjo_terminals_contract::commands::{ProjectStatus, ProjectSummary};
use futures_util::StreamExt;
use tokio::process::Command;
use tokio::sync::watch;

use crate::launcher::Launcher;

/// How far under a root the walk looks: where a project's own folder sits
/// under a root such as /srv or a home. Deeper is the project's business.
const DEPTH: usize = 3;

/// How long a walk answers without another behind it.
const FRESH: Duration = Duration::from_secs(10);

/// How long one store's `bd` may take.
const BD_TIMEOUT: Duration = Duration::from_secs(20);

/// How many stores' `bd` run at once.
const BD_AT_ONCE: usize = 6;

/// Words that, anywhere in a folder's name, say it was set aside: a copy
/// kept for safety, retired work, a throwaway, another project's code, or
/// worktrees (checkouts of a project already listed).
const SET_ASIDE: &[&str] = &[
    "backup",
    "backups",
    "archive",
    "archived",
    "archives",
    "attic",
    "retired",
    "scratch",
    "tmp",
    "upstream",
    "upstreams",
    "vendor",
    "worktree",
    "worktrees",
];

/// Whether the walk neither lists nor enters a folder by this name:
/// dot-folders (a tool's state or a hidden copy, never where a project
/// lives: one that should be listed moves out of its dot-folder), dependencies, Windows' AppData and set-aside folders,
/// worktrees among them (checkouts of a project already listed).
fn skipped(name: &str) -> bool {
    if name.starts_with('.') || name == "node_modules" || name.eq_ignore_ascii_case("appdata") {
        return true;
    }
    name.to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| SET_ASIDE.contains(&word))
}

/// A project is a folder holding a Beads store; a Git repository alone is
/// not one, and neither is a `.beads` folder without a store in it, such as
/// the one `bd` keeps in a home for its own events.
fn holds_project(dir: &Path) -> bool {
    let beads = dir.join(".beads");
    ["metadata.json", "embeddeddolt", "dolt"]
        .iter()
        .any(|part| beads.join(part).exists())
}

/// Every project from `dir` down to the depth limit. A symlinked folder is
/// not entered: it is walked where it really is, or is outside the roots.
fn walk(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    if holds_project(dir) {
        found.push(dir.to_path_buf());
    }
    if depth == DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        if is_dir && !skipped(&entry.file_name().to_string_lossy()) {
            walk(&entry.path(), depth + 1, found);
        }
    }
}

/// The projects' folders under `roots`, each once, by path.
pub fn find(roots: &[PathBuf]) -> Vec<String> {
    let mut found = Vec::new();
    for root in roots {
        walk(root, 0, &mut found);
    }
    let mut paths: Vec<String> = found
        .into_iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    paths.sort();
    paths.dedup();
    without_worktrees(paths)
}

/// `paths` without those in a Git worktree of another of them: a checkout
/// of a project already listed, whose store came with it (ahjo-5mjk).
fn without_worktrees(paths: Vec<String>) -> Vec<String> {
    let real = |path: &str| {
        let path = Path::new(path);
        // Windows resolves to a `\\?\` path, which `in_main` answers none as.
        let real = path.canonicalize().ok().filter(|_| cfg!(unix));
        real.unwrap_or_else(|| path.to_path_buf())
    };
    let listed: HashSet<PathBuf> = paths.iter().map(|path| real(path)).collect();
    let copy =
        |path: &String| checkout::in_main(&real(path)).is_some_and(|main| listed.contains(&main));
    paths.into_iter().filter(|path| !copy(path)).collect()
}

/// What a store says of its project.
#[derive(Clone, Debug, Default, PartialEq)]
struct Register {
    name: Option<String>,
    about: Option<String>,
    prefix: Option<String>,
    status: Option<ProjectStatus>,
}

/// Reads `folder`'s store's name and status with `bd`, run in the folder
/// with the environment's store overrides dropped, so it reads that store
/// and no other. A status other than paused or retired is refused, as a
/// store that could not be read.
async fn register(bd: &str, folder: &str) -> Result<Register, String> {
    let mut command = Command::new(bd);
    command
        .args(["--json", "--readonly", "config", "list"])
        .current_dir(folder)
        .env_remove("BEADS_DIR")
        .env_remove("BEADS_DB")
        .env_remove("BD_DB")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    // `bd` may be a wrapper whose children outlive it: in a group of its
    // own, a read that takes too long ends with all it started.
    #[cfg(unix)]
    command.process_group(0);
    let child = command
        .spawn()
        .map_err(|error| format!("running {bd}: {error}"))?;
    #[cfg(unix)]
    let group = child.id();
    let output = match tokio::time::timeout(BD_TIMEOUT, child.wait_with_output()).await {
        Ok(output) => output.map_err(|error| format!("running {bd}: {error}"))?,
        Err(_) => {
            #[cfg(unix)]
            if let Some(group) = group.and_then(|g| i32::try_from(g).ok()) {
                // SAFETY: signals only the group this read started.
                unsafe { libc::kill(-group, libc::SIGKILL) };
            }
            return Err(format!("{bd} took longer than {}s", BD_TIMEOUT.as_secs()));
        }
    };
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        let said = said.lines().map(str::trim).find(|l| !l.is_empty());
        return Err(match said {
            Some(line) => line.strip_prefix("Error: ").unwrap_or(line).to_owned(),
            None => format!("{bd} failed without saying why ({})", output.status),
        });
    }
    let config: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("{bd} config list is not JSON: {error}"))?;
    let value = |key: &str| {
        config[key]
            .as_str()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
    };
    Ok(Register {
        name: value("custom.project.name"),
        about: value("custom.project.about"),
        prefix: value("issue_prefix"),
        status: value("custom.project.status")
            .map(|word| word.parse())
            .transpose()?,
    })
}

/// A folder's own name, the last part of its path.
fn folder_name(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
}

struct Walked {
    roots: Vec<PathBuf>,
    began: Instant,
    at: Instant,
    projects: Arc<Vec<ProjectSummary>>,
}

/// The projects under the launcher's search roots, as last walked.
pub struct Projects {
    launcher: Arc<Launcher>,
    /// The `bd` program.
    bd: String,
    /// The folder `~` names, where the walk looks unless the launcher says.
    home: Option<PathBuf>,
    last: Mutex<Option<Walked>>,
    /// A walk behind an answer is running, or waits for its turn.
    walking: Mutex<bool>,
    /// Held by the one walk that runs. Let go however it ends, so that who
    /// waits for it walks in its place if it found nothing.
    turn: tokio::sync::Mutex<()>,
    /// Each store's register as last read, with its marker then.
    registers: Mutex<HashMap<String, (Vec<u8>, Register)>>,
    /// Told when a walk ends, and when what a session's folder is changes.
    found: watch::Sender<()>,
}

impl Projects {
    pub fn new(launcher: Arc<Launcher>, bd: String, home: Option<PathBuf>) -> Projects {
        Projects {
            launcher,
            bd,
            home,
            last: Mutex::new(None),
            walking: Mutex::new(false),
            turn: tokio::sync::Mutex::new(()),
            registers: Mutex::new(HashMap::new()),
            found: watch::channel(()).0,
        }
    }

    /// The projects the last walk found, without waiting: for what must
    /// not wait on a walk, such as naming a session. Before the first walk
    /// none, and one starts behind the answer, for the next ask.
    pub fn known(self: &Arc<Self>) -> Arc<Vec<ProjectSummary>> {
        if let Some(w) = self.last.lock().unwrap().as_ref() {
            return w.projects.clone();
        }
        self.walk_behind();
        Arc::default()
    }

    /// Changes when a walk ends and on [`Self::tell`].
    pub fn watch(&self) -> watch::Receiver<()> {
        self.found.subscribe()
    }

    /// Tells who watches that sessions may belong elsewhere now.
    pub fn tell(&self) {
        self.found.send_replace(());
    }

    /// Walks behind the caller unless a walk has begun since `then`. Asked
    /// again when the running walk ends, as that tells who watches.
    pub fn walked_since(self: &Arc<Self>, then: Instant) {
        if (self.last.lock().unwrap().as_ref()).is_none_or(|w| w.began < then) {
            self.walk_behind();
        }
    }

    /// Walks behind the caller, unless such a walk is running.
    fn walk_behind(self: &Arc<Self>) {
        if std::mem::replace(&mut *self.walking.lock().unwrap(), true) {
            return;
        }
        let search = self.clone();
        tokio::spawn(async move {
            let roots = search.roots();
            search.walk(roots, Instant::now()).await;
            *search.walking.lock().unwrap() = false;
            search.tell();
        });
    }

    /// The folder `~` names for the node's own user.
    pub fn home(&self) -> Option<&std::path::Path> {
        self.home.as_deref()
    }

    /// The roots the walk looks under now.
    pub fn roots(&self) -> Vec<PathBuf> {
        self.launcher.look();
        self.launcher.get().search_roots(self.home.as_deref())
    }

    /// Every project under the search roots, retired ones too: the last
    /// walk if there was one of these roots, walking again behind it once
    /// it is older than [`FRESH`]; else a walk now.
    pub async fn list(self: &Arc<Self>) -> Arc<Vec<ProjectSummary>> {
        let asked = Instant::now();
        let roots = self.roots();
        let (known, stale) = {
            let last = self.last.lock().unwrap();
            match last.as_ref().filter(|w| w.roots == roots) {
                Some(w) => (Some(w.projects.clone()), w.at.elapsed() >= FRESH),
                None => (None, true),
            }
        };
        if let Some(projects) = known {
            if stale {
                self.walk_behind();
            }
            return projects;
        }
        self.walk(roots, asked).await
    }

    /// Walks `roots` and reads each store found, keeping the answer. One walk
    /// runs at a time, and answers all who `asked` before it ended.
    async fn walk(&self, roots: Vec<PathBuf>, asked: Instant) -> Arc<Vec<ProjectSummary>> {
        let _turn = self.turn.lock().await;
        if let Some(w) = self.last.lock().unwrap().as_ref()
            && w.roots == roots
            && w.at >= asked
        {
            return w.projects.clone();
        }
        let began = Instant::now();
        let found = {
            let roots = roots.clone();
            tokio::task::spawn_blocking(move || find(&roots)).await
        };
        let Ok(paths) = found else {
            return Arc::default();
        };
        let projects: Vec<ProjectSummary> = futures_util::stream::iter(paths)
            .map(|path| self.project(path))
            .buffered(BD_AT_ONCE)
            .collect()
            .await;
        let projects = Arc::new(projects);
        *self.last.lock().unwrap() = Some(Walked {
            roots,
            began,
            at: Instant::now(),
            projects: projects.clone(),
        });
        self.tell();
        projects
    }

    /// The project in `path`, its store read again only if it changed
    /// since it was last read. A store whose change Ahjo cannot see is read
    /// each time; one `bd` could not read is tried again next time.
    async fn project(&self, path: String) -> ProjectSummary {
        let marker = ahjo_issue_contract::issue_ref::store::marker(&path).ok();
        let kept = marker.as_ref().and_then(|m| {
            let registers = self.registers.lock().unwrap();
            registers
                .get(&path)
                .filter(|(at, _)| at == m)
                .map(|(_, r)| r.clone())
        });
        let read = match kept {
            Some(register) => Ok(register),
            None => {
                let read = register(&self.bd, &path).await;
                if let (Some(marker), Ok(register)) = (marker, &read) {
                    self.registers
                        .lock()
                        .unwrap()
                        .insert(path.clone(), (marker, register.clone()));
                }
                read
            }
        };
        let (register, unreadable) = match read {
            Ok(register) => (register, None),
            Err(why) => (Register::default(), Some(why)),
        };
        ProjectSummary {
            name: register
                .name
                .unwrap_or_else(|| folder_name(&path).to_owned()),
            status: register.status,
            about: register.about,
            prefix: register.prefix,
            git: Path::new(&path).join(".git").symlink_metadata().is_ok(),
            unreadable,
            path,
        }
    }
}

/// How well a project answers a query, best first; `None` if not at
/// all. Its folder's name, or the name its store gives, equal to the
/// query, then starting with it, then holding it, then its whole path
/// holding every word.
pub fn rank(path: &str, name: &str, query: &str) -> Option<u8> {
    let query = query.trim().to_lowercase();
    let lower = path.to_lowercase();
    if query.is_empty() {
        return Some(4);
    }
    let names = [folder_name(&lower).to_owned(), name.to_lowercase()];
    if names.contains(&query) {
        Some(0)
    } else if names.iter().any(|n| n.starts_with(&query)) {
        Some(1)
    } else if names.iter().any(|n| n.contains(&query)) {
        Some(2)
    } else if query.split_whitespace().all(|word| lower.contains(word)) {
        Some(3)
    } else {
        None
    }
}

/// The projects among `projects` that answer `query`, best first, then
/// shortest path, with each one's rank. Retired projects only when asked.
pub fn matching<'a>(
    projects: &'a [ProjectSummary],
    query: &str,
    retired: bool,
) -> Vec<(u8, &'a ProjectSummary)> {
    let mut found: Vec<(u8, &ProjectSummary)> = projects
        .iter()
        .filter(|p| retired || !p.retired())
        .filter_map(|p| Some((rank(&p.path, &p.name, query)?, p)))
        .collect();
    // Among equals, the shortest folder name is nearest what was typed.
    found.sort_by_key(|&(rank, p)| (rank, folder_name(&p.path).len(), p.path.len(), &p.path));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_projects_three_deep_and_skips_what_was_set_aside() {
        let root = std::env::temp_dir().join(format!("ahjo-projects-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (dir, marker) in [
            ("games/korpi", ".beads"),
            ("games/korpi", ".git"),
            ("wealth", ".beads"),
            ("a/b/c", ".beads"),
            ("a/b/c/d", ".beads"),
            ("old-backup/thing", ".beads"),
            ("web/node_modules/pkg", ".beads"),
            (".cache/thing", ".beads"),
            ("private-archives/history-restored", ".beads"),
            ("plain/folder", "readme"),
            // A Git repository with no store is no project.
            ("code/git-only", ".git"),
        ] {
            std::fs::create_dir_all(root.join(dir).join(marker)).unwrap();
            if marker == ".beads" {
                std::fs::write(root.join(dir).join(".beads/metadata.json"), "{}").unwrap();
            }
        }
        // bd's own per-user folder in a home holds events, not a store.
        std::fs::create_dir_all(root.join("home/.beads/eventsData")).unwrap();
        let found = find(std::slice::from_ref(&root));
        let names: Vec<String> = found
            .iter()
            .map(|p| {
                Path::new(p)
                    .strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        assert_eq!(names, ["a/b/c", "games/korpi", "wealth"]);
        assert_eq!(
            find(&[root.clone(), root.join("games")]),
            found,
            "a project under two roots is listed once"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_git_worktree_of_a_listed_project_is_not_another() {
        let root = ahjo_testkit::fresh_dir("ahjo-worktree-projects");
        let store = |dir: &str| {
            std::fs::create_dir_all(root.join(dir).join(".beads")).unwrap();
            std::fs::write(root.join(dir).join(".beads/metadata.json"), "{}").unwrap();
        };
        let git_file = |dir: &str, says: String| {
            store(dir);
            std::fs::write(root.join(dir).join(".git"), format!("gitdir: {says}\n")).unwrap();
        };
        let git = |of: &str| root.join(of).display().to_string();
        store("paja");
        std::fs::create_dir_all(root.join("paja/.git/worktrees/sea")).unwrap();
        git_file("paja-wt/sea", git("paja/.git/worktrees/sea"));
        git_file("paja-wt/near", "../../paja/.git/worktrees/sea".into());
        // The main checkout holds no store, so this is the project's only one.
        std::fs::create_dir_all(root.join("bare/.git/worktrees/only")).unwrap();
        git_file("only", git("bare/.git/worktrees/only"));
        // A repository whose Git folder is kept elsewhere, and a submodule.
        git_file("apart", git("gits/worktrees/apart"));
        git_file("lib", git("paja/.git/modules/lib"));
        let found = find(std::slice::from_ref(&root));
        let names: Vec<&str> = found
            .iter()
            .map(|p| p.strip_prefix(&format!("{}/", root.display())).unwrap())
            .collect();
        assert_eq!(names, ["apart", "lib", "only", "paja"]);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn project(path: &str, name: Option<&str>, status: Option<ProjectStatus>) -> ProjectSummary {
        ProjectSummary {
            path: path.into(),
            name: name.unwrap_or(folder_name(path)).into(),
            status,
            about: None,
            prefix: None,
            git: false,
            unreadable: None,
        }
    }

    #[test]
    fn a_query_finds_its_name_first_then_names_holding_it_then_paths() {
        let projects: Vec<ProjectSummary> = [
            "/srv/games/korpi-old",
            "/srv/games/korpi",
            "/srv/korpikuusi",
            "/home/me/notes",
            "/srv/games/kauri",
        ]
        .map(|p| project(p, None, None))
        .to_vec();
        let paths = |query: &str| -> Vec<String> {
            matching(&projects, query, false)
                .iter()
                .map(|f| f.1.path.clone())
                .collect()
        };
        assert_eq!(
            paths("Korpi"),
            [
                "/srv/games/korpi",
                "/srv/games/korpi-old",
                "/srv/korpikuusi"
            ],
            "its own name first, then the shortest names holding it"
        );
        assert_eq!(matching(&projects, "korpi", false)[0].0, 0);
        assert_eq!(paths("games kau"), ["/srv/games/kauri"]);
        assert!(paths("nothing").is_empty());
        assert_eq!(paths("").len(), projects.len());
    }

    #[test]
    fn the_stores_name_finds_it_and_a_retired_one_only_when_asked() {
        let projects = vec![
            project("/srv/ctx", Some("Context Citadel"), None),
            project("/srv/archon", None, Some(ProjectStatus::Retired)),
            project("/srv/games/valjas", None, Some(ProjectStatus::Paused)),
        ];
        let found = matching(&projects, "citadel", false);
        assert_eq!((found[0].0, found[0].1.path.as_str()), (2, "/srv/ctx"));
        assert!(matching(&projects, "archon", false).is_empty());
        assert_eq!(matching(&projects, "archon", true)[0].1.path, "/srv/archon");
        assert_eq!(
            matching(&projects, "valjas", false)[0].1.path,
            "/srv/games/valjas"
        );
        assert_eq!(matching(&projects, "", false).len(), 2);
    }

    /// Who asks while the first walk runs shares it (ahjo-a1koh), and is not
    /// left waiting when the one who began it goes away.
    #[cfg(unix)]
    #[tokio::test]
    async fn three_who_ask_during_the_first_walk_share_it() {
        let dir = ahjo_testkit::fresh_dir("projects-shared");
        let bd = ahjo_testkit::beads::fake_bd(&dir);
        let folder = dir.join("srv/store");
        ahjo_testkit::beads::store(&folder, "st");
        let conf = dir.join("launch.conf");
        std::fs::write(&conf, format!("root {}\n", dir.join("srv").display())).unwrap();
        let fresh = || {
            let launcher = Arc::new(Launcher::load(conf.clone()).unwrap());
            Arc::new(Projects::new(launcher, bd.display().to_string(), None))
        };
        // Each walk tells who watches once.
        let walks = |projects: &Arc<Projects>| {
            let mut told = projects.watch();
            let count = Arc::new(Mutex::new(0));
            let counted = count.clone();
            tokio::spawn(async move {
                while told.changed().await.is_ok() {
                    *counted.lock().unwrap() += 1;
                }
            });
            count
        };

        let projects = fresh();
        let count = walks(&projects);
        let (a, b, c) = tokio::join!(projects.list(), projects.list(), projects.list());
        assert_eq!(a.len(), 1);
        assert!(Arc::ptr_eq(&a, &b) && Arc::ptr_eq(&b, &c), "one answer");
        tokio::task::yield_now().await;
        assert_eq!(*count.lock().unwrap(), 1);

        let projects = fresh();
        let mut gone = Box::pin(projects.list());
        assert!(futures_util::FutureExt::now_or_never(&mut gone).is_none());
        let (b, c, ()) = tokio::join!(projects.list(), projects.list(), async { drop(gone) });
        assert_eq!(b.len(), 1);
        assert!(Arc::ptr_eq(&b, &c), "the next one's walk, shared");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_store_is_read_again_only_once_it_changed() {
        let dir = ahjo_testkit::fresh_dir("projects-register");
        let bd = ahjo_testkit::beads::fake_bd(&dir);
        let folder = dir.join("store");
        let beads = folder.join(".beads");
        let noms = beads.join("embeddeddolt/store/.dolt/noms");
        std::fs::create_dir_all(&noms).unwrap();
        // A write to the store changes its manifest; a read leaves it.
        let store = |manifest: &str, config: &str| {
            std::fs::write(noms.join("manifest"), manifest).unwrap();
            std::fs::write(beads.join("config.json"), config).unwrap();
        };
        let reads = || {
            std::fs::read_to_string(beads.join("reads"))
                .unwrap_or_default()
                .lines()
                .count()
        };
        let launcher = Arc::new(Launcher::load(dir.join("launch.conf")).unwrap());
        let projects = Projects::new(launcher, bd.display().to_string(), None);
        let path = folder.display().to_string();

        store(
            "1",
            r#"{"custom.project.name": "Store", "custom.project.about": " What it is. ", "issue_prefix": "st"}"#,
        );
        let first = projects.project(path.clone()).await;
        assert_eq!((first.name.as_str(), first.status), ("Store", None));
        assert_eq!(first.about.as_deref(), Some("What it is."));
        assert_eq!(first.prefix.as_deref(), Some("st"));
        assert_eq!(projects.project(path.clone()).await, first);
        assert_eq!(reads(), 1, "an unchanged store is not read again");

        store("2", r#"{"custom.project.status": "paused"}"#);
        let changed = projects.project(path.clone()).await;
        assert_eq!(
            (changed.name.as_str(), changed.status),
            ("store", Some(ProjectStatus::Paused))
        );
        assert_eq!(reads(), 2);

        // A status that is neither is refused with the ones there are.
        store("3", r#"{"custom.project.status": "archived"}"#);
        let unknown = projects.project(path.clone()).await;
        assert_eq!(unknown.status, None);
        let why = unknown.unreadable.unwrap();
        assert!(
            why.contains("\"archived\"") && why.contains("paused or retired"),
            "{why}"
        );
        assert_eq!(reads(), 3);

        // A store bd cannot read says why, and is tried again next time.
        std::fs::write(beads.join("broken"), "").unwrap();
        store("4", "{}");
        let broken = projects.project(path.clone()).await;
        assert_eq!(broken.unreadable.as_deref(), Some("database is locked"));
        assert_eq!(broken.name, "store");
        projects.project(path.clone()).await;
        assert_eq!(reads(), 5);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn set_aside_words_are_whole_words() {
        assert!(skipped("chrote-archive"));
        assert!(skipped("retired-2026-10-19"));
        assert!(skipped("AppData"));
        assert!(skipped("ahjo-worktrees"));
        assert!(skipped("private-archives"));
        assert!(!skipped("tmpl"));
        assert!(!skipped("korpi"));
    }
}
