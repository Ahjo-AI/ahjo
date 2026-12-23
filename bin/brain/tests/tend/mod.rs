//! `brain tend`: what the gardener does by itself, and on request.

use super::{Home, Instant, NOTE, PATIENCE, holds, in_git};

const OVER: &str = "---\nkind: note\nsummary: \"Held once\"\nexpires: 2020-01-01\n---\n# Over\n";

fn turned_on(home: &Home, at: &str) {
    let file = home.config().join("main.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{text}[brain.gardener]\nat = \"{at}\"\n")).unwrap();
}

#[test]
fn the_gardener_works_when_told_and_says_first_what_it_would_do() {
    let home = in_git(&[
        ("knowledge/boats/over.md", OVER),
        ("knowledge/boats/kept.md", NOTE),
    ]);
    let _serving = home.serve();
    let before = home.git(&["rev-parse", "HEAD"]);
    holds(
        &home.brain(&["tend"]),
        &["the gardener is off", "has not run"],
    );

    let trial = home.brain(&["tend", "now", "--dry-run"]);
    holds(&trial, &["it would do this", "knowledge/boats/over.md -> "]);
    assert_eq!(home.git(&["rev-parse", "HEAD"]), before);
    holds(&home.brain(&["tend"]), &["has not run"]);

    let done = home.json(&["tend", "now", "expiry"]);
    let moved = &done["jobs"][0]["last"]["done"][0];
    assert_eq!(moved["path"], "knowledge/boats/over.md");
    assert!(home.pages().join(moved["to"].as_str().unwrap()).exists());
    assert!(!home.pages().join("knowledge/boats/over.md").exists());
    assert_eq!(home.git(&["status", "--porcelain"]), "");
    holds(
        &home.brain(&["tend"]),
        &["ended well", "knowledge/boats/over.md -> "],
    );

    let (_, err, code) = home.run(&["tend", "now", "weeding"]);
    assert_eq!(code, 2);
    holds(&err, &["there is no job weeding", "expiry, sources"]);
}

/// One cut off by a stop is said by `brain status` until one ends well.
#[test]
fn the_gardener_makes_up_for_a_day_and_says_what_was_cut_off() {
    let home = in_git(&[("knowledge/boats/over.md", OVER)]);
    std::fs::create_dir_all(home.config().join("data")).unwrap();
    let began = r#"{"began":"2021-01-01T03:30:00Z","done":[],"left":[]}"#;
    // It worked once while the clock was ahead.
    let known = format!(
        r#"{{"worked":"2999-01-01T00:00:00Z","since":"2021-01-01T00:00:00Z","last":{{"expiry":{began}}}}}"#
    );
    let file = home.config().join("data/tending.json");
    std::fs::write(&file, &known).unwrap();
    {
        let _serving = home.serve();
        holds(
            &home.brain(&["status"]),
            &["The gardener failed: expiry", "stopped before it ended"],
        );
        assert!(home.pages().join("knowledge/boats/over.md").exists());
    }
    // It was off, and turned on again it makes up for no day before that.
    assert!(
        !std::fs::read_to_string(&file)
            .unwrap()
            .contains("\"since\":\"2021")
    );

    std::fs::write(&file, known).unwrap();
    turned_on(&home, "03:30");
    let _serving = home.serve();
    let started = Instant::now();
    while home.pages().join("knowledge/boats/over.md").exists() {
        assert!(started.elapsed() < PATIENCE, "it never worked");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    while home.brain(&["status"]).contains("The gardener") {
        assert!(started.elapsed() < PATIENCE, "it still says it failed");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}
