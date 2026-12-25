//! What the command tells the program beside the brain's own file.

use std::path::PathBuf;
use std::time::Instant;

use ahjo_testkit::tmux::write_script;
use serde_json::{Value, json};

use crate::{Home, NOTE, PATIENCE, in_git};

/// Keeps each line it is given in a file of its own, put there whole, so that
/// two that run at once do not mix, with the folder it ran in.
const KEEPS: &str = r#"#!/bin/sh
read -r line
printf '{"cwd":"%s","told":%s}' "$PWD" "$line" > "$HOME/told/$$.part"
mv "$HOME/told/$$.part" "$HOME/told/$$.json"
"#;

impl Home {
    fn program(&self) -> PathBuf {
        self.file().with_extension("used")
    }

    /// What it was told since the last time: the one line that `args` make.
    #[track_caller]
    fn told(&self, args: &[&str]) -> Value {
        self.run(args);
        let since = Instant::now();
        loop {
            let kept = (std::fs::read_dir(self.dir.path().join("told")).unwrap())
                .map(|entry| entry.unwrap().path())
                .find(|path| path.extension().is_some_and(|end| end == "json"));
            if let Some(kept) = kept {
                let text = std::fs::read_to_string(&kept).unwrap();
                std::fs::remove_file(kept).unwrap();
                return serde_json::from_str(&text).unwrap();
            }
            assert!(since.elapsed() < PATIENCE, "{args:?} told nothing");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}

#[test]
fn a_program_beside_the_brains_file_is_told_what_the_command_was_used_for() {
    let home = in_git(&[("knowledge/boats/oars.md", NOTE)]);
    let _serving = home.serve();
    std::fs::create_dir(home.dir.path().join("told")).unwrap();
    // Without the program, a search is a search.
    home.brain(&["search", "note"]);
    write_script(&home.program(), KEEPS);

    let told = home.told(&["search", "note", "--limit", "5"]);
    let here = home.dir.path().canonicalize().unwrap();
    assert_eq!(told["cwd"], here.to_str().unwrap());
    let found = json!({
        "cmd": "search", "query": "note", "collection": null,
        "results": 1, "has_match": true, "top": ["oars"],
    });
    assert_eq!(told["told"], found);
    let told = home.told(&["search", "zeppelin"]);
    assert_eq!(told["told"]["has_match"], false);
    let shown = |slug, found| json!({"cmd": "show", "slug": slug, "found": found});
    assert_eq!(home.told(&["show", "oars"])["told"], shown("oars", 1));
    assert_eq!(home.told(&["show", "tea"])["told"], shown("tea", 0));
    let edit = [
        "edit", "oars", "-m", "Say more", "--old", "A note\n", "--new", "Oars\n",
    ];
    let committed = json!({"cmd": "commit", "files": 1});
    assert_eq!(home.told(&edit)["told"], committed);

    // Who reads only is not told of; the next line is the next command's.
    let mut reads = home.command(&["search", "note"]);
    reads.env("BRAIN_READ_ONLY", "1");
    assert_eq!(crate::ran(reads).2, 0);
    assert_eq!(home.told(&["show", "oars"])["told"], shown("oars", 1));

    // One that cannot run holds nothing up, and is said.
    std::fs::write(home.program(), "no program\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(home.program(), std::fs::Permissions::from_mode(0o644)).unwrap();
    let (out, err, code) = home.run(&["search", "note"]);
    assert!(
        out.contains("oars") && err.contains("did not run"),
        "{out}{err}"
    );
    assert_eq!(code, 0);
}
