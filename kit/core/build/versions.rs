// The versions a build reaches (`ahjo_core::versions`), embedded as
// OUT_DIR/versions.txt by the build scripts of node-kit, Swarm, Desk and
// Brain, which `include!` this file: a build script cannot import a crate of
// the workspace without building it first.

include!("../src/versions_listing.rs");

/// Writes the `v*` tags HEAD reaches, as [`LISTING`] prints them, to
/// OUT_DIR/versions.txt. Inside a git checkout a listing that fails fails the
/// build, so a build never quietly loses its notes; outside one (a source
/// copy) there are no versions.
fn embed_versions(in_checkout: bool) {
    let listing = if in_checkout {
        let output = std::process::Command::new("git")
            .args([
                "for-each-ref",
                "--merged",
                "HEAD",
                &format!("--format={LISTING}"),
                "refs/tags/v*",
            ])
            .output()
            .expect("running git for-each-ref for the versions");
        assert!(
            output.status.success(),
            "git for-each-ref for the versions failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).expect("the versions listing is UTF-8")
    } else {
        String::new()
    };
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    std::fs::write(out.join("versions.txt"), listing).expect("writing the versions");
}
