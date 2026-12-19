//! What the tests of Ahjo Lamps share.

use std::path::Path;
use std::process::Command;

use ahjo_node_kit::product::Instance;

use crate::product::LAMPS;

/// The instance `name` in `dir`, on a free port of this machine.
pub fn instance(dir: &Path, name: &str, server: &str) -> Instance {
    let path = dir.join(format!("{name}.toml"));
    let text = format!(
        "[server]\ndata = \"{name}\"\nlisten = \"127.0.0.1:0\"\n{server}\n[lamps]\nroom = \"{name}\"\n"
    );
    std::fs::write(&path, text).unwrap();
    Instance::load(LAMPS, &path).unwrap()
}

/// The product's program, in a home of the test's own.
pub fn lamps(home: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lamps"));
    command
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("APPDATA", home.join(".config"));
    // Windows opens no socket without it.
    if let Some(root) = std::env::var_os("SystemRoot") {
        command.env("SystemRoot", root);
    }
    command
}

/// What a command prints, its error output and its exit code.
pub fn ran(mut command: Command) -> (String, String, i32) {
    let done = command.output().unwrap();
    (
        String::from_utf8(done.stdout).unwrap(),
        String::from_utf8(done.stderr).unwrap(),
        done.status.code().unwrap(),
    )
}
