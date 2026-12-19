//! The builds an upgrade puts beside the node, which it hands to other
//! machines (`ahjo_node_kit::serve::apps`): the Windows apps of the node's
//! own commit in `<root>/apps/windows/<version>/`, and the Linux programs it
//! puts in itself in `<root>/apps/linux/<version>/` ([`publish`]), each with
//! its manifest, and no other version's.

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

/// The Linux build an upgrade publishes beside the node, for machines that
/// follow it (`ahjo install --follow`): copies of the programs it puts in,
/// in `<root>/apps/linux/<version>/` with their manifest. Copied beside the
/// folder ([`stage`]) and then put in its place whole ([`Staged::publish`]),
/// once the upgrade has held, so no follower takes a build its node put back
/// or half a folder.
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
