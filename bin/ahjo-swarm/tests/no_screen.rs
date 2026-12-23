//! Started where there is no screen, the app says so and ends.
#![cfg(target_os = "linux")]

use std::process::Command;

#[test]
fn without_a_screen_the_app_says_so_and_ends() {
    let home = std::env::temp_dir().join(format!("ahjo-no-screen-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    for display in [None, Some("")] {
        let mut app = Command::new(env!("CARGO_BIN_EXE_ahjo-swarm"));
        app.args(["--node", "http://127.0.0.1:9"])
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", &home)
            .env_remove("DISPLAY");
        app.envs(display.map(|d| ("DISPLAY", d)));
        let out = app.output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{said}");
        assert!(said.contains("ahjo-swarm: there is no screen"), "{said}");
    }
    std::fs::remove_dir_all(&home).unwrap();
}
