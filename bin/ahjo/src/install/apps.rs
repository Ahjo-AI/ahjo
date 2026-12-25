//! The builds the node hands to other machines
//! (`ahjo_node_kit::serve::apps`), in its apps folder ([`dir`]): the Windows
//! apps of the node's own commit in `<apps>/windows/<version>/`, which an
//! upgrade puts there, and the Linux programs that install or an upgrade put
//! in, in `<apps>/linux/<version>/` ([`stage`]), each with its manifest, and
//! no other version's. The Linux programs handed out are hard links to the
//! installed ones where the folders share a filesystem, so the build is on
//! disk once; install and upgrade replace an installed program by renaming
//! a new file over it, never by writing into it, so a link keeps the bytes
//! of the build it was made for.

use std::path::{Path, PathBuf};

use ahjo_core::Error;
use ahjo_node_kit::identity::Identity;
use ahjo_node_kit::product::BRAIN;
use ahjo_node_kit::serve::apps::{File, MANIFEST, Manifest, folder, in_data_home};
use ahjo_node_kit::{Config, config};
use sha2::{Digest, Sha256};

use super::{Unit, io, model};

/// The folder Swarm's node run by `unit` keeps the apps it hands out in, as
/// the node finds it: `[node] apps` in its config, else [`in_data`].
pub fn dir(unit: &Unit) -> Result<PathBuf, Error> {
    let file = match &unit.config {
        Some(file) => file.clone(),
        None => Identity::config_dir()
            .map_err(|e| Error::new("no_home", format!("{e:#}")))?
            .join(config::FILE),
    };
    let config = Config::load(&file)?;
    match config.node()?.apps {
        Some(dir) => Ok(config.path(&dir)),
        None => in_data(unit),
    }
}

/// `ahjo/apps` in the data folder of the node `unit` runs, `$XDG_DATA_HOME`
/// as the unit gives it to the node, else `~/.local/share`.
pub fn in_data(unit: &Unit) -> Result<PathBuf, Error> {
    let data = (unit.environment.iter())
        .find(|(name, _)| name == "XDG_DATA_HOME")
        .map(|(_, value)| std::ffi::OsStr::new(value));
    in_data_home(data, Some(&super::home()?))
        .ok_or_else(|| Error::new("no_home", "no folder for the apps the node hands out"))
}

/// Removes the builds in a platform's folder `dir`, all but `keep`'s: the
/// folders with a manifest, and what a publish that was cut short left. What
/// else is there is not Ahjo's, as `[node] apps` may name any folder.
fn clear(dir: &Path, keep: Option<&str>) -> Result<(), Error> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        let (path, name) = (entry.path(), entry.file_name());
        let name = name.to_string_lossy();
        let cut_short =
            name.starts_with('.') && (name.ends_with(".new") || name.ends_with(".previous"));
        if Some(&*name) != keep && (cut_short || path.join(MANIFEST).is_file()) {
            std::fs::remove_dir_all(&path).map_err(|e| io("removing", &path, e))?;
        }
    }
    Ok(())
}

/// Removes what the node handed out from `apps` ([`clear`]), and each folder
/// that leaves empty: `[node] apps` may name a folder that holds more.
pub fn remove_all(apps: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut removed = Vec::new();
    for name in [PLATFORM, LINUX] {
        let path = apps.join(name);
        clear(&path, None)?;
        if std::fs::remove_dir(&path).is_ok() {
            removed.push(path);
        }
    }
    let _ = std::fs::remove_file(apps.join(LOCK));
    if std::fs::remove_dir(apps).is_ok() {
        removed = vec![apps.to_owned()];
    }
    Ok(removed)
}

/// What a Windows install holds: the three apps and `ahjo` itself, the
/// command line over the node.
pub use ahjo_core::apps::WINDOWS;

const PLATFORM: &str = "windows";

/// Puts the apps in `from` in place as `version`'s under `apps`, after
/// checking each was built from that version's commit. The folder appears
/// whole: it is filled beside and renamed into place.
pub fn put(from: &Path, apps: &Path, version: &str) -> Result<PathBuf, Error> {
    let mut files = Vec::new();
    let mut bytes = Vec::new();
    for name in WINDOWS {
        let path = from.join(name);
        let read = std::fs::read(&path).map_err(|e| {
            Error::new(
                "apps_missing",
                format!(
                    "{}: {e}; --windows-apps names the folder cargo built the Windows apps and ahjo.exe in",
                    path.display()
                ),
            )
        })?;
        // Each app carries its build's version (its `AHJO_VERSION`).
        if memchr::memmem::find(&read, version.as_bytes()).is_none() {
            return Err(Error::new(
                "apps_mismatch",
                format!(
                    "{} was not built from Ahjo {version}: build the Windows apps from the same \
                     commit as the node",
                    path.display()
                ),
            ));
        }
        files.push(File {
            name: (*name).to_owned(),
            size: read.len() as u64,
            sha256: hex(&Sha256::digest(&read)),
        });
        bytes.push(read);
    }
    let to = folder(apps, PLATFORM, version);
    let parent = to.parent().unwrap_or(apps);
    std::fs::create_dir_all(parent).map_err(|e| io("creating", parent, e))?;
    let next = parent.join(format!(".{version}.{}.new", std::process::id()));
    let _ = std::fs::remove_dir_all(&next);
    std::fs::create_dir(&next).map_err(|e| io("creating", &next, e))?;
    for (file, read) in files.iter().zip(&bytes) {
        let path = next.join(&file.name);
        std::fs::write(&path, read).map_err(|e| io("writing", &path, e))?;
    }
    // The apps are this build (apps_mismatch above), so its versions say
    // which one they are.
    let number = ahjo_core::versions::of(&ahjo_node_kit::versions(), version).map(|v| v.number);
    let manifest = Manifest {
        version: version.to_owned(),
        number,
        files,
        model: Vec::new(),
    };
    let path = next.join(MANIFEST);
    std::fs::write(&path, serde_json::to_vec_pretty(&manifest).unwrap())
        .map_err(|e| io("writing", &path, e))?;
    if to.exists() {
        std::fs::remove_dir_all(&to).map_err(|e| io("replacing", &to, e))?;
    }
    std::fs::rename(&next, &to).map_err(|e| io("putting in place", &to, e))?;
    Ok(to)
}

/// Removes every version's apps under `apps` but `keep`'s.
pub fn prune(apps: &Path, keep: &str) -> Result<(), Error> {
    clear(&apps.join(PLATFORM), Some(keep))
}

/// Removes `version`'s apps, as a failed upgrade does.
pub fn remove(apps: &Path, version: &str) {
    let _ = std::fs::remove_dir_all(folder(apps, PLATFORM, version));
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The Linux build install or an upgrade publishes in the node's apps
/// folder, for machines that follow it (`ahjo install --follow`): the
/// programs it puts in, in `<apps>/linux/<version>/` with their manifest.
/// Linked or copied beside the folder ([`stage`]) and then put in its place whole
/// ([`Staged::publish`]), once the build serves, so no follower takes a
/// build its node put back or half a folder.
pub struct Staged {
    apps: PathBuf,
    version: String,
    next: PathBuf,
}

/// A Linux build handed out, with what it replaced not yet removed.
pub struct Published {
    apps: PathBuf,
    version: String,
}

const LINUX: &str = "linux";

/// What install and upgrade hold while they publish ([`hand_out`]).
const LOCK: &str = "linux.lock";

/// How [`hand_out`] went.
pub enum Handed {
    /// The build handed out was these files already; nothing changed.
    Already,
    /// Handed out now; with what could not be removed of what it replaced.
    Now(Option<Error>),
}

/// Hands out `files` (name, path) as `version`'s Linux build under `apps`,
/// whole, and keeps it as the only one ([`stage`], [`Staged::publish`],
/// [`Published::keep`]). With `unless_same`, nothing changes when that build
/// is these files already. One publisher at a time, install or upgrade: each
/// holds `<apps>/linux.lock` throughout, so neither removes what the other
/// is putting in place. A `brain` among them takes along the model it
/// searches with as it is in place by then ([`model::in_place`]).
pub fn hand_out(
    files: &[(String, PathBuf)],
    apps: &Path,
    version: &str,
    unless_same: bool,
) -> Result<Handed, Error> {
    std::fs::create_dir_all(apps).map_err(|e| io("creating", apps, e))?;
    let path = apps.join(LOCK);
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| io("opening", &path, e))?;
    lock.lock().map_err(|e| io("locking", &path, e))?;
    let model = match files.iter().any(|(name, _)| name == BRAIN.name) {
        true => model::in_place(),
        false => Vec::new(),
    };
    if unless_same && is_handed_out(files, &model, apps, version) {
        return Ok(Handed::Already);
    }
    let published = stage(files, &model, apps, version)?.publish()?;
    Ok(Handed::Now(published.keep().err()))
}

/// Whether `version`'s Linux build under `apps` is `files` and `model`: its
/// manifest names each of them and nothing else, each with the SHA-256 of
/// the file in place, and each copy handed out has those bytes.
fn is_handed_out(
    files: &[(String, PathBuf)],
    model: &[(String, PathBuf)],
    apps: &Path,
    version: &str,
) -> bool {
    let to = folder(apps, LINUX, version);
    let Some(manifest) = std::fs::read(to.join(MANIFEST))
        .ok()
        .and_then(|text| serde_json::from_slice::<Manifest>(&text).ok())
    else {
        return false;
    };
    let sum = |path: &Path| super::release::sha256(path).ok();
    let are = |listed: &[File], files: &[(String, PathBuf)]| {
        listed.len() == files.len()
            && files.iter().all(|(name, path)| {
                listed.iter().any(|file| {
                    file.name == *name
                        && sum(path).is_some_and(|s| s == file.sha256)
                        && sum(&to.join(name)).is_some_and(|s| s == file.sha256)
                })
            })
    };
    manifest.version == version && are(&manifest.files, files) && are(&manifest.model, model)
}

/// Puts `files` and `model` (name, path) as `version`'s Linux build under `apps`, with
/// its manifest, not yet handed out: each a hard link to the file named
/// ([`link_or_copy`]).
pub fn stage(
    files: &[(String, PathBuf)],
    model: &[(String, PathBuf)],
    apps: &Path,
    version: &str,
) -> Result<Staged, Error> {
    let to = folder(apps, LINUX, version);
    let parent = to.parent().unwrap_or(apps);
    std::fs::create_dir_all(parent).map_err(|e| io("creating", parent, e))?;
    let next = parent.join(format!(".{version}.{}.new", std::process::id()));
    let _ = std::fs::remove_dir_all(&next);
    std::fs::create_dir(&next).map_err(|e| io("creating", &next, e))?;
    let filled = (|| {
        // An installed program is replaced, never written into, so a link to
        // it stays what the manifest says.
        type Put = fn(&Path, &Path) -> Result<(), Error>;
        let put = |files: &[(String, PathBuf)], put: Put| {
            let mut listed = Vec::new();
            for (name, from) in files {
                let path = next.join(name);
                put(from, &path)?;
                let read = std::fs::read(&path).map_err(|e| io("reading", &path, e))?;
                listed.push(File {
                    name: name.clone(),
                    size: read.len() as u64,
                    sha256: hex(&Sha256::digest(&read)),
                });
            }
            Ok::<_, Error>(listed)
        };
        let number = ahjo_core::versions::of(&ahjo_node_kit::versions(), version).map(|v| v.number);
        let manifest = Manifest {
            version: version.to_owned(),
            number,
            files: put(files, link_or_copy)?,
            model: put(model, copy)?,
        };
        let path = next.join(MANIFEST);
        std::fs::write(&path, serde_json::to_vec_pretty(&manifest).unwrap())
            .map_err(|e| io("writing", &path, e))
    })();
    if let Err(error) = filled {
        let _ = std::fs::remove_dir_all(&next);
        return Err(error);
    }
    Ok(Staged {
        apps: apps.to_owned(),
        version: version.to_owned(),
        next,
    })
}

/// Puts `from`'s file at `to`: a hard link when both are on one
/// filesystem, so its bytes are on disk once, else a copy. A symbolic link
/// is followed, so what is handed out is the file it names.
pub(super) fn link_or_copy(from: &Path, to: &Path) -> Result<(), Error> {
    let from = std::fs::canonicalize(from).map_err(|e| io("finding", from, e))?;
    if std::fs::hard_link(&from, to).is_ok() {
        return Ok(());
    }
    copy(&from, to)
}

/// Copies `from`'s file to `to`: for one the user may write into, such as
/// the model's, where a link would change with it.
pub(super) fn copy(from: &Path, to: &Path) -> Result<(), Error> {
    std::fs::copy(from, to)
        .map(|_| ())
        .map_err(|e| io(&format!("copying {} to", from.display()), to, e))
}

impl Staged {
    /// Hands it out, putting aside what this version's folder held.
    pub fn publish(self) -> Result<Published, Error> {
        let Staged {
            apps,
            version,
            next,
        } = self;
        let to = folder(&apps, LINUX, &version);
        let parent = to.parent().unwrap_or(&apps);
        let mut aside = None;
        if to.exists() {
            let kept = parent.join(format!(".{version}.{}.previous", std::process::id()));
            if let Err(e) = std::fs::rename(&to, &kept) {
                let _ = std::fs::remove_dir_all(&next);
                return Err(io("moving aside", &to, e));
            }
            aside = Some(kept);
        }
        if let Err(e) = std::fs::rename(&next, &to) {
            if let Some(kept) = &aside {
                let _ = std::fs::rename(kept, &to);
            }
            let _ = std::fs::remove_dir_all(&next);
            return Err(io("putting in place", &to, e));
        }
        Ok(Published { apps, version })
    }
}

impl Published {
    /// Keeps it as the only Linux build handed out, removing the others and
    /// what it replaced.
    pub fn keep(self) -> Result<(), Error> {
        clear(&self.apps.join(LINUX), Some(&self.version))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `[node] apps` may name a folder with the user's own files in it.
    #[test]
    fn only_builds_are_pruned_and_removed() {
        let apps = ahjo_testkit::fresh_dir("ahjo-apps-clear");
        let linux = apps.join(LINUX);
        for build in ["1.0.0", "2.0.0", ".3.0.0.7.new"] {
            std::fs::create_dir_all(linux.join(build)).unwrap();
        }
        for build in ["1.0.0", "2.0.0"] {
            std::fs::write(linux.join(build).join(MANIFEST), "{}").unwrap();
        }
        let mine = linux.join("backups/notes.txt");
        std::fs::create_dir_all(mine.parent().unwrap()).unwrap();
        std::fs::write(&mine, "mine").unwrap();

        clear(&linux, Some("2.0.0")).unwrap();
        let there = |name: &str| linux.join(name).exists();
        assert!(!there("1.0.0") && !there(".3.0.0.7.new") && there("2.0.0"));

        remove_all(&apps).unwrap();
        assert!(!there("2.0.0"));
        assert_eq!(std::fs::read_to_string(&mine).unwrap(), "mine");
        std::fs::remove_dir_all(&apps).unwrap();
    }
}
