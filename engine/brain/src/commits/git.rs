//! Running Git on the repository a brain is in.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsStr;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;

use ahjo_core::Error;
use serde::{Deserialize, Serialize};

/// With more paths than this, Git is asked for all and the rest left out: a
/// command line holds only so many.
const MANY: usize = 500;

/// What else in the environment would send Git to another repository.
const ELSEWHERE: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_PREFIX",
    "GIT_NAMESPACE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];

/// A `git` command in `folder`, whatever repository this process was started
/// in. Paths are never patterns, and reading takes no lock.
pub fn git(folder: &Path) -> Command {
    let mut git = Command::new("git");
    git.arg("-C").arg(folder).stdin(Stdio::null());
    for name in ELSEWHERE {
        git.env_remove(name);
    }
    git.env("GIT_LITERAL_PATHSPECS", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0");
    git
}

/// Makes `folder`, which is not there yet, as a Git repository of its own.
pub fn make(folder: &Path) -> Result<(), Error> {
    let above = folder.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(above)
        .map_err(|error| failed(format!("{}: {error}", above.display())))?;
    let name = folder.file_name().unwrap_or(folder.as_os_str());
    out(git(above).args(["init", "-q", "-b", "main"]).arg(name)).map(drop)
}

/// `settings` as Git takes them for one command.
pub fn as_settings(settings: &[String]) -> impl Iterator<Item = &str> {
    settings.iter().flat_map(|setting| ["-c", setting.as_str()])
}

pub fn failed(message: impl Into<String>) -> Error {
    Error::new("git_failed", message)
}

/// What `command` printed.
pub fn out(command: &mut Command) -> Result<Vec<u8>, Error> {
    let done = (command.output()).map_err(|error| failed(format!("git did not run: {error}")))?;
    if done.status.success() {
        return Ok(done.stdout);
    }
    let what = (command.get_args())
        .filter_map(OsStr::to_str)
        .find(|word| WORDS.contains(word))
        .unwrap_or("command");
    let said = String::from_utf8_lossy(&done.stderr);
    Err(failed(format!("git {what} failed: {}", said.trim())))
}

/// The commands used here, to name one that failed.
const WORDS: &[&str] = &[
    "blame",
    "cat-file",
    "commit-tree",
    "diff-tree",
    "init",
    "log",
    "ls-files",
    "ls-tree",
    "read-tree",
    "rev-list",
    "rev-parse",
    "status",
    "update-index",
    "update-ref",
    "write-tree",
];

/// What `command` printed when given `input`.
pub fn fed(command: &mut Command, input: Vec<u8>) -> Result<Vec<u8>, Error> {
    let error = |error: std::io::Error| failed(format!("git did not run: {error}"));
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(error)?;
    let mut stdin = child.stdin.take().expect("it was piped");
    // Beside reading, so neither waits for the other. One that ends without
    // reading it all says why itself.
    let writing = thread::spawn(move || drop(stdin.write_all(&input)));
    let done = child.wait_with_output().map_err(error)?;
    let _ = writing.join();
    match done.status.success() {
        true => Ok(done.stdout),
        false => Err(failed(String::from_utf8_lossy(&done.stderr).trim())),
    }
}

/// The one line `command` printed.
pub fn line(command: &mut Command) -> Result<String, Error> {
    let said = String::from_utf8(out(command)?).map_err(|_| failed("git's answer is not UTF-8"))?;
    Ok(said.trim_end_matches(['\n', '\r']).to_owned())
}

/// The parts of an answer that ends each with a zero byte.
pub fn parts(said: &[u8]) -> Result<Vec<&str>, Error> {
    (said.split(|byte| *byte == 0))
        .filter(|part| !part.is_empty())
        .map(|part| {
            std::str::from_utf8(part).map_err(|_| {
                let name = String::from_utf8_lossy(part);
                failed(format!("the name of {name} is not UTF-8"))
            })
        })
        .collect()
}

/// A file as a tree or an index holds it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Blob {
    pub mode: String,
    pub hash: String,
}

/// Where a brain is in its repository.
pub struct Repo {
    /// The top of the work tree.
    pub top: PathBuf,
    pub git_dir: PathBuf,
    pub index: PathBuf,
    /// The brain's folder from `top`: empty, or ending in a slash.
    pub prefix: String,
    /// The hash of nothing, as long as this repository's are.
    pub zero: String,
}

impl Repo {
    /// None for a folder in no repository.
    pub fn of(root: &Path) -> Result<Option<Repo>, Error> {
        let asked = git(root)
            .args(["rev-parse", "--path-format=absolute", "--show-toplevel"])
            .args(["--git-dir", "--git-path", "index"])
            .args(["--show-object-format", "--show-prefix"])
            .output()
            .map_err(|error| failed(format!("git did not run: {error}")))?;
        if !asked.status.success() {
            let said = String::from_utf8_lossy(&asked.stderr);
            return match said.contains("not a git repository") {
                true => Ok(None),
                false => Err(failed(said.trim())),
            };
        }
        let said = String::from_utf8(asked.stdout)
            .map_err(|_| failed("the repository's folder has a name that is not UTF-8"))?;
        let mut lines = said.lines();
        let mut next = || lines.next().unwrap_or_default().to_owned();
        Ok(Some(Repo {
            top: next().into(),
            git_dir: next().into(),
            index: next().into(),
            zero: "0".repeat(if next() == "sha256" { 64 } else { 40 }),
            prefix: next(),
        }))
    }

    pub fn git(&self) -> Command {
        let mut git = git(&self.top);
        // What is written is on the disk before the next step begins.
        git.args(["-c", "core.fsync=all", "-c", "core.fsyncMethod=fsync"]);
        git
    }

    /// Where Git puts its lock on the branch that HEAD's own follows, as a
    /// fetch does; none when it follows none.
    pub fn lock_on_upstream(&self) -> Result<Option<PathBuf>, Error> {
        let Ok(own) = line(self.git().args(["symbolic-ref", "--quiet", "HEAD"])) else {
            return Ok(None);
        };
        let upstream = line((self.git()).args(["for-each-ref", "--format=%(upstream)", &own]))?;
        if upstream.is_empty() {
            return Ok(None);
        }
        self.lock_on(&upstream).map(Some)
    }

    /// Where Git puts its locks to move HEAD: HEAD's own, and its branch's.
    pub fn locks_on_head(&self) -> Result<Vec<PathBuf>, Error> {
        let mut locks = vec![self.lock_on("HEAD")?];
        if let Ok(own) = line(self.git().args(["symbolic-ref", "--quiet", "HEAD"])) {
            locks.push(self.lock_on(&own)?);
        }
        Ok(locks)
    }

    fn lock_on(&self, name: &str) -> Result<PathBuf, Error> {
        let mut git = self.git();
        git.args(["rev-parse", "--path-format=absolute", "--git-path"]);
        line(git.arg(format!("{name}.lock"))).map(PathBuf::from)
    }

    /// The same with another index.
    pub fn with_index(&self, index: &Path) -> Command {
        let mut git = self.git();
        git.env("GIT_INDEX_FILE", index);
        git
    }

    /// What Git lacks to say whom a commit is by, as settings for one
    /// command: none where it knows, as by the user's own settings. Someone
    /// who never set Git up is named by their account on this machine, and
    /// has an address nobody else can have, unless `EMAIL` says theirs.
    pub fn unnamed(&self) -> Vec<String> {
        let account = (["USER", "LOGNAME", "USERNAME"].iter())
            .filter_map(|name| std::env::var(name).ok())
            .map(|name| name.trim().to_owned())
            .find(|name| !name.is_empty())
            .unwrap_or_else(|| "brain".into());
        let plain = |letter: char| match letter.is_ascii_alphanumeric() || "._-".contains(letter) {
            true => letter,
            false => '-',
        };
        let address = (std::env::var("EMAIL").ok())
            .filter(|address| !address.trim().is_empty())
            .unwrap_or_else(|| account.chars().map(plain).collect::<String>() + "@localhost");
        let mut lacks: Vec<String> = Vec::new();
        // The address first: Git may know the name from the machine.
        for (setting, value) in [("user.email", address), ("user.name", account)] {
            let is_known = ["GIT_AUTHOR_IDENT", "GIT_COMMITTER_IDENT"]
                .iter()
                .all(|who| {
                    let mut git = self.git();
                    git.args(as_settings(&lacks)).args(["var", who]);
                    out(&mut git).is_ok()
                });
            if is_known {
                break;
            }
            let said = line(self.git().args(["config", "--get", setting]));
            if said.is_ok_and(|said| !said.trim().is_empty()) {
                continue;
            }
            lacks.push(format!("{setting}={value}"));
        }
        lacks
    }

    /// The commit a name means, if it means one.
    pub fn commit(&self, name: &str) -> Result<Option<String>, Error> {
        let name = format!("{name}^{{commit}}");
        let asked = (self.git())
            .args(["rev-parse", "--verify", "--quiet", &name])
            .output()
            .map_err(|error| failed(format!("git did not run: {error}")))?;
        let said = String::from_utf8_lossy(&asked.stdout).trim().to_owned();
        match asked.status.code() {
            Some(0) => Ok(Some(said)),
            Some(1) => Ok(None),
            _ => Err(failed(String::from_utf8_lossy(&asked.stderr).trim())),
        }
    }

    /// Whether `old` is `new` or comes before it.
    pub fn is_in(&self, old: &str, new: &str) -> Result<bool, Error> {
        let asked = (self.git())
            .args(["merge-base", "--is-ancestor", old, new])
            .output()
            .map_err(|error| failed(format!("git did not run: {error}")))?;
        match asked.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(failed(String::from_utf8_lossy(&asked.stderr).trim())),
        }
    }

    /// What HEAD has of `paths`.
    pub fn of_head(&self, paths: &[String]) -> Result<BTreeMap<String, Blob>, Error> {
        match self.commit("HEAD")? {
            Some(head) => self.of_commit(&head, paths),
            None => Ok(BTreeMap::new()),
        }
    }

    fn of_commit(&self, commit: &str, paths: &[String]) -> Result<BTreeMap<String, Blob>, Error> {
        let mut held = BTreeMap::new();
        for paths in paths.chunks(MANY) {
            let mut git = self.git();
            git.args(["ls-tree", "-z", "--full-tree", commit, "--"])
                .args(paths);
            for part in parts(&out(&mut git)?)? {
                let Some((about, path)) = part.split_once('\t') else {
                    continue;
                };
                let mut words = about.split(' ').map(str::to_owned);
                if let (Some(mode), Some(_), Some(hash)) =
                    (words.next(), words.next(), words.next())
                {
                    held.insert(path.to_owned(), Blob { mode, hash });
                }
            }
        }
        Ok(held)
    }

    /// The file `path` as HEAD has it, as Git would write it.
    pub fn file_of_head(&self, path: &str) -> Result<Option<Vec<u8>>, Error> {
        match self.commit("HEAD")? {
            Some(head) => self.file_at(&head, path),
            None => Ok(None),
        }
    }

    /// The same of another commit.
    pub fn file_at(&self, commit: &str, path: &str) -> Result<Option<Vec<u8>>, Error> {
        if self.of_commit(commit, &[path.to_owned()])?.is_empty() {
            return Ok(None);
        }
        let mut git = self.git();
        git.args(["cat-file", "--filters", &format!("{commit}:{path}")]);
        out(&mut git).map(Some)
    }

    /// What `index` holds of `paths`, and those it holds unmerged.
    pub fn entries(&self, index: &Path, paths: &[String]) -> Result<Entries, Error> {
        let mut git = self.with_index(index);
        git.args(["ls-files", "--stage", "-z", "--"]);
        if paths.len() <= MANY {
            git.args(paths);
        }
        self.read(&out(&mut git)?, paths)
    }

    fn read(&self, said: &[u8], paths: &[String]) -> Result<Entries, Error> {
        let asked: HashSet<&str> = paths.iter().map(String::as_str).collect();
        let mut entries = Entries::default();
        for part in said.split(|byte| *byte == 0) {
            // Another's file may have any name.
            let Ok(part) = std::str::from_utf8(part) else {
                continue;
            };
            let Some((about, path)) = part
                .split_once('\t')
                .filter(|(_, path)| asked.contains(path))
            else {
                continue;
            };
            let mut words = about.split(' ').map(str::to_owned);
            let mut next = || words.next().unwrap_or_default();
            let blob = Blob {
                mode: next(),
                hash: next(),
            };
            match next().as_str() {
                "0" => {
                    entries.held.insert(path.to_owned(), blob);
                }
                _ => entries.unmerged.push(path.to_owned()),
            }
        }
        entries.unmerged.dedup();
        Ok(entries)
    }

    /// Makes `index` hold `entries`, and what else it held as it was.
    pub fn set(&self, index: &Path, entries: &[(&str, Option<&Blob>)]) -> Result<(), Error> {
        let none = Blob {
            mode: "0".into(),
            hash: self.zero.clone(),
        };
        let lines: String = (entries.iter())
            .map(|(path, blob)| {
                let Blob { mode, hash } = blob.unwrap_or(&none);
                format!("{mode} {hash}\t{path}\0")
            })
            .collect();
        let mut git = self.with_index(index);
        git.args(["update-index", "-z", "--index-info"]);
        fed(&mut git, lines.into_bytes()).map(drop)
    }
}

#[derive(Default)]
pub struct Entries {
    pub held: BTreeMap<String, Blob>,
    pub unmerged: Vec<String>,
}

/// Puts what was done to the names in `folder` on the disk.
pub fn sync_folder(folder: &Path) -> std::io::Result<()> {
    // Windows opens no folder, and keeps names with the files.
    match cfg!(unix) {
        true => File::open(folder)?.sync_all(),
        false => Ok(()),
    }
}
