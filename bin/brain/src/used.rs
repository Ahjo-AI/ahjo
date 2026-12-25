//! What this command was used for, told to a program of the user's: the file
//! `<instance>.used` beside the instance's own, as Git has its hooks. Ahjo
//! Brain keeps no such record itself, and without the file nothing is told.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use ahjo_node_kit::product::Instance;
use serde_json::Value;

/// Hands the program `what` as one line of JSON on its input. It runs in the
/// caller's folder and environment, and is not waited for: whatever becomes of
/// it, the command has done its work. A caller that reads only is not told of.
pub fn tell(brain: &Instance, what: Value) {
    if std::env::var("BRAIN_READ_ONLY").is_ok_and(|set| set == "1") {
        return;
    }
    let program = (brain.config).path(Path::new(&format!("{}.used", brain.name)));
    if !program.is_file() {
        return;
    }
    let started = Command::new(&program)
        // One that asks the brain something is not told of that in turn.
        .env("BRAIN_READ_ONLY", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match started {
        // One that ends without reading has its reasons.
        Ok(mut child) => {
            let input = child.stdin.take();
            let _ = input.map(|mut input| writeln!(input, "{what}"));
        }
        Err(error) => eprintln!("brain: {} did not run: {error}", program.display()),
    }
}
