//! The user's login `PATH`, the programs on it, and which first copies
//! are older than a copy later on it.
//!
//! A copy's version is read from the program itself only for the
//! harnesses and tools in [`super::TOOLS`]: running any other program on
//! `PATH` could do anything. Any other command's copies are dated by the
//! version their path carries (Homebrew's `Cellar/<formula>/<version>`), or
//! by the Debian package that installed them, and two such copies are
//! compared only when they are of the same software (Homebrew's `python`
//! formula's `pip3` is not Debian's `python3-pip`). Modification times are
//! not used: Ubuntu rebuilds an old version for a security fix, so its file
//! is often younger than Homebrew's newer one.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    time::Duration,
};

use ahjo_host_contract::software::{
    CommandCopy, NotCompared, ShadowedCommand, SoftwarePath, SoftwareTool, VersionSource,
};
use futures_util::future::join_all;

use super::{
    TOOLS,
    run::{Env, output},
    version,
};
use crate::host::processes::private::{Private, Unreal};

/// How long the login shell has to say its `PATH`.
const LOGIN: Duration = Duration::from_secs(10);
/// How long a program has to say its version, and dpkg its packages.
const VERSION: Duration = Duration::from_secs(10);
/// What the login shell prints around its `PATH`, so a profile's own
/// greeting is not read as part of it.
const MARK: &str = "<<ahjo-path>>";

/// The `PATH` the user's login shell sets: their shell (`SHELL`, else
/// their account's, else `/bin/sh`) run as a login, interactive shell, as
/// a terminal starts it, in an environment holding only their home and
/// name. When that fails the node's own `PATH` is used, and said. A
/// folder in a private one, or a link into one, is left out of either.
pub(crate) async fn login(private: &Private) -> SoftwarePath {
    if let Some(why) = private.unread() {
        return SoftwarePath {
            dirs: vec![],
            is_login: false,
            not_read: Some(format!(
                "the list of private workspaces did not read ({why}), so no folder is searched"
            )),
        };
    }
    let shell = login_shell(private);
    let mut c = tokio::process::Command::new(&shell);
    c.args([
        "-l",
        "-i",
        "-c",
        &format!("printf '\\n{MARK}%s{MARK}\\n' \"$PATH\""),
    ])
    .env_clear()
    .env("TERM", "dumb")
    .env("SHELL", &shell)
    .stdin(std::process::Stdio::null());
    for name in ["HOME", "USER", "LOGNAME"] {
        if let Ok(value) = std::env::var(name) {
            c.env(name, value);
        }
    }
    let what = format!("the login shell {}", shell.display());
    // The PATH is read whole, as a private folder in it would hide the
    // rest of its line; its private folders are left out below, and a
    // failure's words are hidden here.
    let said = match output(c, &what, LOGIN, &Private::none()).await {
        Ok(mut ran) => {
            // Hidden before a failure is cut short, so no root shows cut.
            ran.stderr = private.scrub(&ran.stderr);
            ran.stdout
                .split(MARK)
                .nth(1)
                .map(str::to_owned)
                .ok_or_else(|| ran.failure(&format!("{what} did not say its PATH")))
        }
        Err(e) => Err(e),
    };
    match said {
        Ok(path) => SoftwarePath {
            dirs: dirs(&path, private),
            is_login: true,
            not_read: None,
        },
        Err(reason) => SoftwarePath {
            dirs: dirs(&std::env::var("PATH").unwrap_or_default(), private),
            is_login: false,
            not_read: Some(format!(
                "{}; the node's own PATH is used",
                private.scrub(&reason)
            )),
        },
    }
}

fn login_shell(private: &Private) -> PathBuf {
    let usable = |shell: &PathBuf| shell.is_absolute() && private.real(shell).is_ok();
    std::env::var_os("SHELL")
        .map(PathBuf::from)
        .filter(usable)
        .or_else(|| account_shell().filter(usable))
        .unwrap_or_else(|| PathBuf::from("/bin/sh"))
}

/// This user's shell as `/etc/passwd` names it.
fn account_shell() -> Option<PathBuf> {
    let uid = unsafe { libc::getuid() }.to_string();
    let accounts = std::fs::read_to_string("/etc/passwd").ok()?;
    accounts.lines().find_map(|line| {
        let fields: Vec<&str> = line.split(':').collect();
        (fields.get(2) == Some(&uid.as_str()))
            .then(|| fields.get(6).map(PathBuf::from))
            .flatten()
            .filter(|shell| shell.is_absolute())
    })
}

/// A `PATH`'s folders, in order, each once; a relative one is left out, as
/// it names wherever the program happens to run, and so is a private one
/// or a link into one.
fn dirs(path: &str, private: &Private) -> Vec<String> {
    let mut seen = HashSet::new();
    path.split(':')
        .filter(|dir| dir.starts_with('/'))
        .filter(|dir| private.real(Path::new(dir)) != Err(Unreal::Private))
        .filter(|dir| seen.insert(dir.to_string()))
        .map(str::to_owned)
        .collect()
}

/// Whether `file` is a program the shell would run: a file with an
/// execute bit, through its links.
pub(crate) fn runnable(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(file).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// One copy of a command on `PATH`: where `PATH` has it, and the file it
/// is through its links.
#[derive(Clone, Debug)]
pub(crate) struct Copy {
    pub on_path: PathBuf,
    pub file: PathBuf,
}

/// Every command on `dirs`, by name, with its copies in `PATH` order; a
/// copy that is the same file as an earlier one (`/bin` is `/usr/bin`) is
/// left out, and so is one that links into a private folder.
pub(crate) async fn copies(dirs: Vec<String>, private: Private) -> BTreeMap<String, Vec<Copy>> {
    tokio::task::spawn_blocking(move || {
        let mut copies: BTreeMap<String, Vec<Copy>> = BTreeMap::new();
        for dir in dirs {
            let Ok(real) = private.real(Path::new(&dir)) else {
                continue;
            };
            let Ok(entries) = std::fs::read_dir(&real) else {
                continue;
            };
            for entry in entries.flatten() {
                let on_path = Path::new(&dir).join(entry.file_name());
                let Ok(file) = private.real(&on_path) else {
                    continue;
                };
                if !runnable(&file) {
                    continue;
                }
                let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                let found = copies.entry(name).or_default();
                if !found.iter().any(|c| c.file == file) {
                    found.push(Copy { on_path, file });
                }
            }
        }
        copies
    })
    .await
    .unwrap_or_default()
}

/// The tools' rows in [`TOOLS`]' order, the commands whose first copy is
/// older than a later one, and the commands with several copies whose
/// first could not be dated, with why.
pub(crate) async fn judge(
    copies: &BTreeMap<String, Vec<Copy>>,
    env: &Env,
) -> (Vec<SoftwareTool>, Vec<ShadowedCommand>, Vec<NotCompared>) {
    // Every copy of a tool says its version, and only the first of one
    // installed once.
    let asked: Vec<(&str, usize, &Copy, &str)> = TOOLS
        .iter()
        .flat_map(|(name, _, flag)| {
            copies
                .get(*name)
                .into_iter()
                .flat_map(|found| found.iter().enumerate())
                .map(move |(i, copy)| (*name, i, copy, *flag))
        })
        .collect();
    let said = join_all(asked.iter().map(|(name, _, copy, flag)| async move {
        let what = format!("{name} {flag}");
        match output(
            env.command(&copy.on_path, &[flag]),
            &what,
            VERSION,
            env.private(),
        )
        .await
        {
            Ok(ran) if ran.code == Some(0) => {
                let answer = if ran.stdout.trim().is_empty() {
                    &ran.stderr
                } else {
                    &ran.stdout
                };
                version::in_answer(answer)
                    .ok_or_else(|| format!("{what} said no version: {}", first_line(answer)))
            }
            Ok(ran) => Err(ran.failure(&what)),
            Err(e) => Err(e),
        }
    }))
    .await;
    let mut by_program: HashMap<(&str, usize), Result<String, String>> = HashMap::new();
    for ((name, i, ..), said) in asked.iter().zip(said) {
        by_program.insert((name, *i), said);
    }

    let tools = TOOLS
        .iter()
        .map(|(name, kind, _)| {
            let first = copies.get(*name).and_then(|found| found.first());
            let said = by_program.get(&(*name, 0));
            SoftwareTool {
                name: (*name).to_owned(),
                kind: *kind,
                path: first.map(|c| c.on_path.display().to_string()),
                version: said.and_then(|s| s.as_ref().ok()).cloned(),
                not_read: said.and_then(|s| s.as_ref().err()).cloned(),
            }
        })
        .collect();

    let several: Vec<(&String, &Vec<Copy>)> =
        copies.iter().filter(|(_, found)| found.len() > 1).collect();
    let packaged = package_versions(
        several
            .iter()
            .filter(|(name, _)| !TOOLS.iter().any(|(tool, ..)| tool == name))
            .flat_map(|(_, found)| found.iter())
            .filter(|copy| version::in_path(&copy.file).is_none())
            .map(|copy| copy.file.clone())
            .collect(),
        env,
    )
    .await;

    let mut shadowed = Vec::new();
    let mut not_compared = Vec::new();
    for (name, found) in several {
        let dated: Vec<Result<Dated, String>> = found
            .iter()
            .enumerate()
            .map(|(i, copy)| {
                let (version, version_from, of) =
                    if let Some(said) = by_program.get(&(name.as_str(), i)) {
                        (said.clone()?, VersionSource::Program, None)
                    } else if let Some((of, version)) = version::in_path(&copy.file) {
                        (version, VersionSource::Path, Some(of))
                    } else {
                        let (of, version) = packaged.of(&copy.file)?;
                        (version, VersionSource::Package, Some(of))
                    };
                Ok(Dated {
                    copy: CommandCopy {
                        path: copy.on_path.display().to_string(),
                        version,
                        version_from,
                    },
                    of: of.as_deref().map(version::stem),
                })
            })
            .collect();
        // A first copy nothing dates, such as one put in ~/.local/bin by
        // hand, may be the old one: it is named, with why. A dated one is
        // only compared with copies of the same software.
        let first = match &dated[0] {
            Ok(first) => first,
            Err(reason) => {
                not_compared.push(NotCompared {
                    name: name.clone(),
                    first: found[0].on_path.display().to_string(),
                    reason: reason.clone(),
                });
                continue;
            }
        };
        let newest = dated[1..]
            .iter()
            .flatten()
            .filter(|later| later.of == first.of)
            .map(|later| &later.copy)
            .fold(None::<&CommandCopy>, |newest, copy| match newest {
                Some(n) if !version::is_newer(&copy.version, &n.version) => Some(n),
                _ => Some(copy),
            });
        if let Some(newer) = newest.filter(|n| version::is_newer(&n.version, &first.copy.version)) {
            shadowed.push(ShadowedCommand {
                name: name.clone(),
                first: first.copy.clone(),
                newer: newer.clone(),
            });
        }
    }
    (tools, shadowed, not_compared)
}

/// A copy's version, and the software it is a version of where that came
/// from its path or package rather than the program: two such copies are
/// compared only when it is the same.
struct Dated {
    copy: CommandCopy,
    of: Option<String>,
}

/// What dpkg says installed each file asked about.
struct Packages {
    /// The Debian source package and its upstream version, by file.
    known: HashMap<PathBuf, (String, String)>,
    /// Why dpkg could not be asked at all.
    failure: Option<String>,
}

impl Packages {
    /// The source package and version of `file`, or why there is none.
    fn of(&self, file: &Path) -> Result<(String, String), String> {
        if let Some(known) = self.known.get(file) {
            return Ok(known.clone());
        }
        Err(match &self.failure {
            Some(failure) => format!("no version in its path, and {failure}"),
            None => "no version in its path, and no Debian package installed it".to_owned(),
        })
    }
}

/// The Debian source package that installed each of `files`, with its
/// upstream version, for those dpkg knows.
async fn package_versions(files: Vec<PathBuf>, env: &Env) -> Packages {
    let failed = |failure: String| Packages {
        known: HashMap::new(),
        failure: Some(failure),
    };
    if files.is_empty() {
        return failed("dpkg was not asked".to_owned());
    }
    let Some(dpkg) = env.find("dpkg-query") else {
        return failed("there is no dpkg-query on PATH to ask".to_owned());
    };
    let paths: Vec<&str> = files.iter().filter_map(|f| f.to_str()).collect();
    let mut args = vec!["-S"];
    args.extend(&paths);
    // dpkg-query exits 1 when one of them is no package's, and still
    // names the packages of the rest.
    let owners = match output(
        env.command(&dpkg, &args),
        "dpkg-query -S",
        VERSION,
        env.private(),
    )
    .await
    {
        Ok(ran) if matches!(ran.code, Some(0 | 1)) => ran,
        Ok(ran) => return failed(ran.failure("dpkg-query -S")),
        Err(e) => return failed(e),
    };
    let mut owner_of: HashMap<PathBuf, String> = HashMap::new();
    for line in owners.stdout.lines() {
        let Some((packages, file)) = line.split_once(": ") else {
            continue;
        };
        if packages.starts_with("diversion by") || packages.contains(',') {
            continue;
        }
        owner_of.insert(PathBuf::from(file), packages.to_owned());
    }
    let mut packages: Vec<&str> = owner_of.values().map(String::as_str).collect();
    packages.sort_unstable();
    packages.dedup();
    if packages.is_empty() {
        return Packages {
            known: HashMap::new(),
            failure: None,
        };
    }
    let mut args = vec![
        "-W",
        "-f",
        "${binary:Package} ${source:Package} ${Version}\\n",
    ];
    args.extend(&packages);
    let listed = match output(
        env.command(&dpkg, &args),
        "dpkg-query -W",
        VERSION,
        env.private(),
    )
    .await
    {
        Ok(ran) if matches!(ran.code, Some(0 | 1)) => ran,
        Ok(ran) => return failed(ran.failure("dpkg-query -W")),
        Err(e) => return failed(e),
    };
    let version_of: HashMap<&str, (String, String)> = listed
        .stdout
        .lines()
        .filter_map(|line| {
            let mut words = line.split(' ');
            Some((words.next()?, words.next()?, words.next()?))
        })
        .flat_map(|(package, source, version)| {
            let known = (source.to_owned(), version::upstream(version));
            // dpkg -S names a package with its architecture only where
            // several are installed; -W names it as asked.
            let bare = package.split(':').next().unwrap_or(package);
            [(package, known.clone()), (bare, known)]
        })
        .collect();
    Packages {
        known: owner_of
            .into_iter()
            .filter_map(|(file, package)| Some((file, version_of.get(package.as_str())?.clone())))
            .collect(),
        failure: None,
    }
}

fn first_line(text: &str) -> String {
    text.lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .chars()
        .take(120)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_keeps_each_absolute_folder_once() {
        let dir = ahjo_testkit::fresh_dir("software-path-dirs");
        let list = dir.join("private-workspaces.json");
        std::fs::write(&list, r#"{"roots": []}"#).unwrap();
        let private = Private::read(Some(&list), None);
        assert_eq!(
            dirs("/a:.:/b::/a:bin:/c", &private),
            ["/a", "/b", "/c"].map(String::from)
        );
    }
}
