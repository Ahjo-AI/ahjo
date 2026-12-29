//! What a node's folder holds when the node is connected to an Ahjo Brain. The
//! brain's own server is the test's to serve, as the instance `main`.

use std::fs;
use std::path::{Path, PathBuf};

use crate::fresh_dir;

/// A fresh folder for [`crate::node::Node::start_in`], its home the process's,
/// with a connection to the Ahjo Brain `main`, whose pages are in `pages`.
pub fn connected(label: &str, pages: &Path) -> PathBuf {
    let dir = fresh_dir(label);
    let home = dir.join("home");
    crate::home(&home);
    let config = home.join(".config/ahjo/brain");
    fs::create_dir_all(&config).unwrap();
    let data = home.join("brain");
    let text = format!(
        "[server]\ndata = {data:?}\nlisten = \"127.0.0.1:0\"\n[brain]\npages = {pages:?}\n"
    );
    fs::write(config.join("main.toml"), text).unwrap();
    let on = r#"{"schema": 1, "connections": {"brain": {"instance": "main", "on": true}}}"#;
    fs::write(dir.join("connections.json"), on).unwrap();
    dir
}

/// Pages of a brain in Git, in a fresh folder: each path with its text, all in
/// one commit.
pub fn pages(label: &str, pages: &[(&str, &str)]) -> PathBuf {
    let root = fresh_dir(label);
    for (path, text) in pages {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    git(&root, &["init", "-q"]);
    git(&root, &["config", "user.name", "Robin"]);
    git(&root, &["config", "user.email", "robin@example.org"]);
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "First pages"]);
    root
}

/// What Git says to `args` in `pages`.
pub fn git(pages: &Path, args: &[&str]) -> String {
    let ran = crate::git().arg("-C").arg(pages).args(args).output();
    let ran = ran.unwrap();
    assert!(ran.status.success(), "{ran:?}");
    String::from_utf8(ran.stdout).unwrap().trim().to_owned()
}
