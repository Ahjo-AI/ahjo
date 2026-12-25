//! A signed release as `ahjo upgrade`'s source (`--release`).
//!
//! A release carries `ahjo-<version>-<arch>-linux.tar.gz` (holding `ahjo`,
//! `ahjo-swarm`, `desk`, `brain`, their apps and the folder `brain-model`),
//! `SHA256SUMS` over its assets and `SHA256SUMS.minisig`, Minisign's signature over the sums (ahjo-ssz1.2.1).
//! The sums are checked against the key this build carries, the archive
//! against the sums, and only then is anything in it run or put in place.
//! Every refusal happens before the installed build is touched.
//!
//! The key is compiled in from `release-key.pub`, a `minisign.pub` file as
//! is. A key is rotated by a release signed with the old key whose build
//! carries the new one; there is no other way to hand trust on, so a leaked
//! key cannot sign a successor (SECURITY.md, A leaked release key).

use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use ahjo_core::Error;
use ahjo_core::versions::compare;
use ahjo_node_kit::product::PRODUCTS;
use minisign_verify::{PublicKey, Signature};
use sha2::{Digest, Sha256};

use super::model;

/// Where Ahjo's releases are published: the one place an upgrade names the
/// repository's home.
pub const RELEASES: &str = "https://github.com/Ahjo-AI/ahjo/releases";

/// The Minisign public key every release is signed with, as `minisign.pub`
/// holds it. Until the release key exists the file holds a line that is no
/// key, and `--release` refuses.
const RELEASE_KEY: &str = include_str!("release-key.pub");

/// What the folder a release is unpacked into is called first.
pub(super) const FETCHED: &str = ".ahjo-release-";

/// Which release `--release` names.
#[derive(Debug, Clone, PartialEq)]
pub enum Wanted {
    /// The newest published; never one older than, or the same as, the
    /// installed build.
    Latest,
    /// This version (`0.2.0` or `v0.2.0`), even if it is older.
    Named(String),
}

impl Wanted {
    pub fn parse(said: &str) -> Result<Wanted, String> {
        if said == "latest" {
            return Ok(Wanted::Latest);
        }
        let version = said.strip_prefix('v').unwrap_or(said);
        if plain_version(version) {
            Ok(Wanted::Named(version.to_owned()))
        } else {
            Err(format!(
                "--release {said}: latest, or a version such as 0.2.0"
            ))
        }
    }
}

/// A build to put in, checked and unpacked beside the installed one: a
/// release, or the build of the node this machine follows (`follow`). Its
/// files go when it drops.
pub struct Release {
    pub(super) _dir: tempfile::TempDir,
    pub version: String,
    pub ahjo: PathBuf,
    pub app: Option<PathBuf>,
    /// Each product's program and app it carries, by name.
    pub programs: Vec<(String, PathBuf)>,
    pub origin: Origin,
    /// What it carries that stays as it is here, and why.
    pub left: Vec<String>,
}

/// Where a [`Release`] came from.
#[derive(Clone, Debug, PartialEq)]
pub enum Origin {
    /// Ahjo's releases, checked against the compiled-in key.
    Published,
    /// The node this machine follows, checked against its manifest.
    Node(String),
}

impl Release {
    /// What the user calls it: `release 0.2.0`, or `the build of <node>`.
    pub fn label(&self) -> String {
        match &self.origin {
            Origin::Published => format!("release {}", self.version),
            Origin::Node(node) => format!("the build of {node}"),
        }
    }
}

/// What asking for a release found.
pub enum Fetched {
    /// Checked and ready to put in place.
    Ready(Release),
    /// The latest release is the installed build's own version; `left` is as
    /// a [`Release`]'s.
    Current { release: String, left: Vec<String> },
}

/// Fetches the `wanted` release into a folder in `beside` (the installed
/// build's folder, so its binaries can run there and move in place) and
/// checks it. `installed` is the installed build's version, when it runs.
pub fn fetch(
    wanted: &Wanted,
    installed: &[Option<String>],
    beside: &Path,
) -> Result<Fetched, Error> {
    let key = trusted_key()?;
    let dir = tempfile::Builder::new()
        .prefix(FETCHED)
        .tempdir_in(beside)
        .map_err(|e| super::io("making a folder in", beside, e))?;
    let sums_url = match wanted {
        Wanted::Latest => format!("{RELEASES}/latest/download"),
        Wanted::Named(version) => format!("{RELEASES}/download/v{version}"),
    };
    let sums_file = dir.path().join("SHA256SUMS");
    let signature_file = dir.path().join("SHA256SUMS.minisig");
    download(&format!("{sums_url}/SHA256SUMS"), &sums_file)?;
    download(&format!("{sums_url}/SHA256SUMS.minisig"), &signature_file)?;
    let sums = std::fs::read(&sums_file).map_err(|e| super::io("reading", &sums_file, e))?;
    let signature = std::fs::read_to_string(&signature_file)
        .map_err(|e| super::io("reading", &signature_file, e))?;
    verify(&key, &sums, &signature)?;

    // From here on what the sums say is the release's own word.
    let sums =
        String::from_utf8(sums).map_err(|_| malformed("its SHA256SUMS is not text".to_owned()))?;
    let (version, archive, digest) = archive_in(&sums, wanted)?;
    // `latest` only ever moves forward, for every build installed here, so
    // a version that cannot be compared, an installed one too, stops it. It
    // is current only when every one is that release.
    if wanted == &Wanted::Latest {
        let mut current = true;
        for installed in installed {
            let not_forward = |how: &str| {
                let installed = installed
                    .as_deref()
                    .unwrap_or("build, whose version cannot be read,");
                Error::new(
                    "release_older",
                    format!(
                        "the latest release, {version}, {how} the installed {installed}; nothing \
                         was changed. Name it to put it in anyway: ahjo upgrade --release {version}"
                    ),
                )
            };
            let Some(installed) = installed else {
                return Err(not_forward("cannot be told newer than"));
            };
            match compare(&version, installed) {
                Some(std::cmp::Ordering::Greater) => current = false,
                Some(std::cmp::Ordering::Equal) => {}
                Some(std::cmp::Ordering::Less) => return Err(not_forward("is older than")),
                None => return Err(not_forward("cannot be told newer than")),
            }
        }
        if current {
            return Ok(Fetched::Current {
                release: version,
                left: Vec::new(),
            });
        }
    }
    let archive_file = dir.path().join(&archive);
    download(
        &format!("{RELEASES}/download/v{version}/{archive}"),
        &archive_file,
    )?;
    let got = sha256(&archive_file)?;
    if got != digest {
        return Err(Error::new(
            "release_archive_bad",
            format!(
                "{archive} does not match the release's signed SHA256SUMS (it is {got}, the \
                 sums say {digest}); nothing was changed"
            ),
        ));
    }
    let mut programs = unpack(&archive_file, dir.path())?;
    let mut take = |name: &str| {
        let at = programs.iter().position(|(named, _)| named == name)?;
        Some(programs.remove(at).1)
    };
    let ahjo = take("ahjo").ok_or_else(|| malformed("its archive holds no ahjo".to_owned()))?;
    let app = take("ahjo-swarm");
    Ok(Fetched::Ready(Release {
        _dir: dir,
        version,
        ahjo,
        app,
        programs,
        origin: Origin::Published,
        left: Vec::new(),
    }))
}

fn trusted_key() -> Result<PublicKey, Error> {
    PublicKey::decode(RELEASE_KEY).map_err(|_| {
        Error::new(
            "no_release_key",
            "this build carries no release key, so it cannot check a release; \
             give the build to put in with --from",
        )
    })
}

/// Checks `sums` against `signature` with `key`. Only the current Minisign
/// form is taken: the legacy one signs the file itself, not its hash.
fn verify(key: &PublicKey, sums: &[u8], signature: &str) -> Result<(), Error> {
    let refused = |why: String| {
        Error::new(
            "release_signature_bad",
            format!(
                "the release's SHA256SUMS {why}; nothing was changed. If Ahjo's release key was \
                 replaced because it leaked, install again with the install command"
            ),
        )
    };
    let signature = Signature::decode(signature)
        .map_err(|e| refused(format!("has no signature that can be read ({e})")))?;
    key.verify(sums, &signature, false).map_err(|e| match e {
        minisign_verify::Error::UnexpectedKeyId => {
            refused("is signed with a key this build does not trust".to_owned())
        }
        e => refused(format!("does not match its signature ({e})")),
    })
}

/// The archive for this machine that `sums` lists, as (version, file
/// name, SHA-256): the one for the named version, or for `latest` the only
/// one there is.
fn archive_in(sums: &str, wanted: &Wanted) -> Result<(String, String, String), Error> {
    let suffix = format!("-{}-linux.tar.gz", std::env::consts::ARCH);
    let mut found = Vec::new();
    for line in sums.lines().filter(|line| !line.trim().is_empty()) {
        let Some((digest, name)) = line.split_once(' ') else {
            return Err(malformed(format!("its SHA256SUMS has a line {line:?}")));
        };
        // `sha256sum` writes two spaces, or a space and `*` in binary mode.
        let name = name.strip_prefix([' ', '*']).unwrap_or(name);
        let version = name
            .strip_prefix("ahjo-")
            .and_then(|rest| rest.strip_suffix(suffix.as_str()));
        if let Some(version) = version {
            found.push((
                version.to_owned(),
                name.to_owned(),
                digest.to_ascii_lowercase(),
            ));
        }
    }
    let chosen = match wanted {
        Wanted::Named(named) => found.into_iter().find(|(version, ..)| version == named),
        Wanted::Latest if found.len() == 1 => found.pop(),
        Wanted::Latest => None,
    };
    let Some((version, name, digest)) = chosen else {
        return Err(malformed(format!(
            "its SHA256SUMS names no single ahjo-{}{suffix}",
            match wanted {
                Wanted::Named(version) => version.as_str(),
                Wanted::Latest => "<version>",
            }
        )));
    };
    if !plain_version(&version) || digest.len() != 64 {
        return Err(malformed(format!("its SHA256SUMS lists {name} oddly")));
    }
    Ok((version, name, digest))
}

/// A version as releases are tagged: letters, digits, dots and dashes, so
/// it is safe in an address and a file name.
fn plain_version(version: &str) -> bool {
    !version.is_empty()
        && !version.starts_with('.')
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
}

fn malformed(why: String) -> Error {
    Error::new(
        "release_malformed",
        format!("the release cannot be used: {why}; nothing was changed"),
    )
}

/// Downloads `url` to `to` with `curl`, over HTTPS only.
fn download(url: &str, to: &Path) -> Result<(), Error> {
    let output = Command::new("curl")
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "30",
            "--retry",
            "2",
            "--output",
        ])
        .arg(to)
        .arg(url)
        .output()
        .map_err(|e| {
            Error::new(
                "download_failed",
                format!("running curl to fetch {url}: {e}; ahjo upgrade --release needs curl"),
            )
        })?;
    if !output.status.success() {
        return Err(Error::new(
            "download_failed",
            format!(
                "fetching {url}: {}; nothing was changed",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        ));
    }
    Ok(())
}

pub(super) fn sha256(path: &Path) -> Result<String, Error> {
    let mut file = std::fs::File::open(path).map_err(|e| super::io("reading", path, e))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 16];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|e| super::io("reading", path, e))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// Takes `ahjo`, `ahjo-swarm` and each product's program and app out of `archive`
/// into `into`: regular files at its top or in one folder there, by name.
/// The files of `brain-model` there go into a folder of that name, beside
/// the `brain` they are for. Anything else in it is left.
fn unpack(archive: &Path, into: &Path) -> Result<Vec<(String, PathBuf)>, Error> {
    let bad = |e: std::io::Error| malformed(format!("unpacking {}: {e}", archive.display()));
    let file = std::fs::File::open(archive).map_err(|e| super::io("reading", archive, e))?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
    let wanted: Vec<&str> = ["ahjo", "ahjo-swarm"]
        .into_iter()
        .chain(
            PRODUCTS
                .iter()
                .flat_map(|product| [product.name, product.app]),
        )
        .collect();
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    for entry in tar.entries().map_err(bad)? {
        let mut entry = entry.map_err(bad)?;
        // A program with holes in it may be stored as a sparse file; read,
        // it is whole.
        let kind = entry.header().entry_type();
        if !kind.is_file() && !kind.is_gnu_sparse() {
            continue;
        }
        let path = entry.path().map_err(bad)?.into_owned();
        let parts: Vec<_> = path
            .components()
            .filter(|part| *part != Component::CurDir)
            .collect();
        let parts: Option<Vec<&str>> = (parts.iter())
            .map(|part| match part {
                Component::Normal(name) => name.to_str(),
                _ => None,
            })
            .collect();
        let to = match parts.as_deref() {
            Some([model::FOLDER, name] | [_, model::FOLDER, name])
                if model::FILES.contains(name) =>
            {
                let folder = into.join(model::FOLDER);
                std::fs::create_dir_all(&folder).map_err(|e| super::io("creating", &folder, e))?;
                folder.join(name)
            }
            Some([name] | [_, name]) if wanted.contains(name) => into.join(name),
            _ => continue,
        };
        if to.exists() {
            return Err(malformed(format!("it holds two of {}", path.display())));
        }
        let name = to.file_name().unwrap_or_default().to_string_lossy();
        let mut out = std::fs::File::create(&to).map_err(|e| super::io("writing", &to, e))?;
        std::io::copy(&mut entry, &mut out).map_err(bad)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| super::io("making executable", &to, e))?;
        }
        if wanted.contains(&&*name) {
            found.push((name.into_owned(), to));
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_carries_each_products_program_beside_ahjo() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.tar.gz");
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        for name in [
            "ahjo",
            "ahjo-swarm",
            "desk",
            "ahjo-desk",
            "brain",
            "brain-model/model.onnx",
            "brain-model/other.txt",
            "notes.txt",
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_size(name.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            tar.append_data(&mut header, format!("top/{name}"), name.as_bytes())
                .unwrap();
        }
        std::fs::write(&archive, tar.into_inner().unwrap().finish().unwrap()).unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir(&out).unwrap();
        let names: Vec<String> = (unpack(&archive, &out).unwrap().into_iter())
            .map(|(name, _)| name)
            .collect();
        assert_eq!(names, ["ahjo", "ahjo-swarm", "desk", "ahjo-desk", "brain"]);
        // The model is beside the `brain` it is for.
        assert!(out.join("brain-model/model.onnx").is_file());
        assert!(!out.join("brain-model/other.txt").exists());
    }

    #[test]
    fn a_named_version_is_plain_so_it_cannot_reach_another_address() {
        assert_eq!(Wanted::parse("v0.2.0"), Ok(Wanted::Named("0.2.0".into())));
        assert_eq!(Wanted::parse("latest"), Ok(Wanted::Latest));
        for said in ["../v1", "0.2.0/x", "", "v", "0.1?x", ".."] {
            assert!(Wanted::parse(said).is_err(), "{said}");
        }
    }
}
