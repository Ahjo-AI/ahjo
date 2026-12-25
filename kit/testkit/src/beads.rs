//! A stand-in `bd`, the Beads command line, for a test whose projects hold
//! stores: it reads nothing but the files the test writes. And the store
//! itself ([`store`], [`write`]), for the fake bd of `areas/issue`.

use std::path::{Path, PathBuf};

/// Answers `bd ... config list` in a folder holding `.beads` with that
/// store's `.beads/config.json` (`{}` without one), and counts each read in
/// `.beads/reads`; with `.beads/broken` it fails as a locked store does.
/// Anything else it was asked fails.
const FAKE_BD: &str = r#"#!/bin/sh
case "$*" in
  *"config list"*) ;;
  *) echo "Error: unexpected bd $*" >&2; exit 2 ;;
esac
[ -d .beads ] || { echo "Error: no beads database found" >&2; exit 1; }
echo read >> .beads/reads
[ -f .beads/broken ] && { echo "Error: database is locked" >&2; exit 1; }
if [ -f .beads/config.json ]; then cat .beads/config.json; else echo '{}'; fi
"#;

/// Writes the stand-in into `dir` and answers its path.
pub fn fake_bd(dir: &Path) -> PathBuf {
    let path = dir.join("bd");
    crate::tmux::write_script(&path, FAKE_BD);
    path
}

/// Makes `folder` hold a store of Beads named `<prefix>-<n>`, for the fake bd
/// of `areas/issue` (`node/tests/fixtures/work/fake-bd.sh`). It has the Dolt
/// manifest every real store has, by which a node sees that it changed.
pub fn store(folder: &Path, prefix: &str) {
    let manifest = manifest(folder, prefix);
    std::fs::create_dir_all(manifest.parent().unwrap()).unwrap();
    std::fs::write(folder.join(".beads/prefix"), prefix).unwrap();
    std::fs::write(manifest, "made\n").unwrap();
}

/// Writes `text` in `file` of the store in `folder` (`demo-1/title`), as an
/// agent's own write there, which changes the manifest too.
pub fn write(folder: &Path, file: &str, text: &str) {
    let path = folder.join(".beads").join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    changed(folder);
}

/// Changes the manifest of the store in `folder`, as any write does.
pub fn changed(folder: &Path) {
    use std::io::Write as _;
    let prefix = std::fs::read_to_string(folder.join(".beads/prefix")).unwrap();
    let mut manifest = std::fs::OpenOptions::new()
        .append(true)
        .open(manifest(folder, &prefix))
        .unwrap();
    manifest.write_all(b"by a test\n").unwrap();
}

fn manifest(folder: &Path, prefix: &str) -> PathBuf {
    let database = folder.join(".beads/embeddeddolt").join(prefix);
    database.join(".dolt/noms/manifest")
}
