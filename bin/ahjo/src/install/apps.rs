//! The builds put beside the node, which it hands to other machines
//! (`ahjo_node_kit::serve::apps`): the Windows apps of the node's own commit
//! in `<root>/apps/windows/<version>/`, which an upgrade puts there, and the
//! Linux programs that install or an upgrade put in in
//! `<root>/apps/linux/<version>/` ([`stage`]), each with its manifest, and
//! no other version's.

use std::path::{Path, PathBuf};

use ahjo_core::Error;
use ahjo_node_kit::serve::apps::{File, MANIFEST, Manifest, folder};
use sha2::{Digest, Sha256};

use super::io;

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
    let dir = apps.join(PLATFORM);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        if entry.file_name() != keep {
            let path = entry.path();
            std::fs::remove_dir_all(&path).map_err(|e| io("removing", &path, e))?;
        }
    }
    Ok(())
}

/// Removes `version`'s apps, as a failed upgrade does.
pub fn remove(apps: &Path, version: &str) {
    let _ = std::fs::remove_dir_all(folder(apps, PLATFORM, version));
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The Linux build install or an upgrade publishes beside the node, for
/// machines that follow it (`ahjo install --follow`): copies of the programs
/// it puts in, in `<root>/apps/linux/<version>/` with their manifest.
/// Copied beside the folder ([`stage`]) and then put in its place whole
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
/// is putting in place.
pub fn hand_out(
    files: &[(String, PathBuf)],
    apps: &Path,
    version: &str,
    unless_same: bool,
) -> Result<Handed, Error> {
    std::fs::create_dir_all(apps).map_err(|e| io("creating", apps, e))?;
    let path = apps.join("linux.lock");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| io("opening", &path, e))?;
    lock.lock().map_err(|e| io("locking", &path, e))?;
    if unless_same && is_handed_out(files, apps, version) {
        return Ok(Handed::Already);
    }
    let published = stage(files, apps, version)?.publish()?;
    Ok(Handed::Now(published.keep().err()))
}

/// Whether `version`'s Linux build under `apps` is `files`: its manifest
/// names each of them and nothing else, each with the SHA-256 of the file
/// in place, and each copy handed out has those bytes.
fn is_handed_out(files: &[(String, PathBuf)], apps: &Path, version: &str) -> bool {
    let to = folder(apps, LINUX, version);
    let Some(manifest) = std::fs::read(to.join(MANIFEST))
        .ok()
        .and_then(|text| serde_json::from_slice::<Manifest>(&text).ok())
    else {
        return false;
    };
    let sum = |path: &Path| super::release::sha256(path).ok();
    manifest.version == version
        && manifest.files.len() == files.len()
        && files.iter().all(|(name, path)| {
            (manifest.files.iter()).any(|file| {
                file.name == *name
                    && sum(path).is_some_and(|s| s == file.sha256)
                    && sum(&to.join(name)).is_some_and(|s| s == file.sha256)
            })
        })
}

/// Copies `files` (name, path) as `version`'s Linux build under `apps`,
/// with its manifest, not yet handed out.
pub fn stage(files: &[(String, PathBuf)], apps: &Path, version: &str) -> Result<Staged, Error> {
    let to = folder(apps, LINUX, version);
    let parent = to.parent().unwrap_or(apps);
    std::fs::create_dir_all(parent).map_err(|e| io("creating", parent, e))?;
    let next = parent.join(format!(".{version}.{}.new", std::process::id()));
    let _ = std::fs::remove_dir_all(&next);
    std::fs::create_dir(&next).map_err(|e| io("creating", &next, e))?;
    let filled = (|| {
        let mut listed = Vec::new();
        for (name, from) in files {
            let path = next.join(name);
            std::fs::copy(from, &path)
                .map_err(|e| io(&format!("copying {} to", from.display()), &path, e))?;
            let read = std::fs::read(&path).map_err(|e| io("reading", &path, e))?;
            listed.push(File {
                name: name.clone(),
                size: read.len() as u64,
                sha256: hex(&Sha256::digest(&read)),
            });
        }
        let number = ahjo_core::versions::of(&ahjo_node_kit::versions(), version).map(|v| v.number);
        let manifest = Manifest {
            version: version.to_owned(),
            number,
            files: listed,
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
        let dir = self.apps.join(LINUX);
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return Ok(());
        };
        for entry in entries.flatten() {
            if entry.file_name() != self.version.as_str() {
                let path = entry.path();
                std::fs::remove_dir_all(&path).map_err(|e| io("removing", &path, e))?;
            }
        }
        Ok(())
    }
}
