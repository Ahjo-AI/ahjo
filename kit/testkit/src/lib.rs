//! What tests start: a node holding only the areas a test names
//! ([`node`]), a tmux server of the test's own ([`tmux`]), a whole
//! `ahjo serve` process ([`process`]), the folder of a node connected to a
//! brain ([`brain`]), a stand-in for the sessions
//! ([`sessions`]) and, with the `app` feature, what app tests share
//! ([`app`]).

#[cfg(feature = "app")]
pub mod app;
#[cfg(unix)]
pub mod beads;
pub mod brain;
pub mod node;
pub mod process;
pub mod sessions;
#[cfg(unix)]
pub mod tmux;
#[cfg(unix)]
pub mod warden;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// How long a test waits for something that takes up to `base` on an
/// ordinary machine: `base` times `AHJO_TEST_TIMEOUT_SCALE` (default 1), so
/// a slow machine waits longer without any test changing. A scale that is
/// not a positive number fails the test.
pub fn timeout(base: Duration) -> Duration {
    match std::env::var("AHJO_TEST_TIMEOUT_SCALE") {
        Err(_) => base,
        Ok(scale) => match scale.parse::<f64>() {
            Ok(scale) if scale > 0. && scale.is_finite() => base.mul_f64(scale),
            _ => panic!("AHJO_TEST_TIMEOUT_SCALE={scale:?} is not a positive number"),
        },
    }
}

/// A directory only this test uses: freshly created, so nothing else was
/// there before, and private to the user running the tests.
pub fn fresh_dir(label: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    loop {
        let dir = std::env::temp_dir().join(format!(
            "{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        match builder.create(&dir) {
            Ok(()) => return dir,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => panic!("creating {}: {error}", dir.display()),
        }
    }
}

/// Removes `dir`, in which a program that was just killed may still finish its
/// last write: a node that stops kills the programs it runs and does not wait
/// until they are gone. A folder something keeps writing in fails the test.
pub fn remove_dir(dir: impl AsRef<Path>) {
    let dir = dir.as_ref();
    let until = Instant::now() + timeout(Duration::from_secs(10));
    while let Err(error) = std::fs::remove_dir_all(dir) {
        let written_in = error.kind() == std::io::ErrorKind::DirectoryNotEmpty;
        if !written_in || Instant::now() > until {
            panic!("removing {}: {error}", dir.display());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The XDG folders a test gives a home of its own, each under it.
pub(crate) const XDG: [(&str, &str); 4] = [
    ("XDG_CONFIG_HOME", ".config"),
    ("XDG_DATA_HOME", ".local/share"),
    ("XDG_STATE_HOME", ".local/state"),
    ("XDG_CACHE_HOME", ".cache"),
];

/// `git` as a test runs it: reading no config of the user's or the
/// machine's, and committing as a test author.
pub fn git() -> std::process::Command {
    let mut git = std::process::Command::new("git");
    git.env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
        ]);
    git
}

/// Makes `home` the process's home: `HOME` (and `USERPROFILE`) and the XDG
/// folders under it, made if missing, so whatever the test runs, in this
/// process or a child, reads and writes there and never in the user's
/// home. The toolchain's own folders stay where they were found, so a test
/// may still compile. Each node a test starts calls it with its own home;
/// the latest one started is the process's. The process is in no tmux
/// pane either, so a command line it runs names no agent session as its
/// sender (`ahjo_node_kit::from`), even when the tests run in one.
pub fn home(home: &Path) {
    let xdg = XDG;
    for (_, dir) in xdg {
        std::fs::create_dir_all(home.join(dir))
            .unwrap_or_else(|error| panic!("making {}: {error}", home.join(dir).display()));
    }
    let toolchain = |name: &str, under: &str| {
        let own = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
        std::env::var_os(name).or_else(|| Some(PathBuf::from(own?).join(under).into_os_string()))
    };
    let toolchains = [
        ("CARGO_HOME", toolchain("CARGO_HOME", ".cargo")),
        ("RUSTUP_HOME", toolchain("RUSTUP_HOME", ".rustup")),
    ];
    // SAFETY: tests change the environment only here, before the node they
    // start reads it; Rust's own reads of it take the same lock.
    unsafe {
        for (name, value) in toolchains {
            if let Some(value) = value {
                std::env::set_var(name, value);
            }
        }
        std::env::remove_var("TMUX");
        std::env::remove_var("TMUX_PANE");
        std::env::set_var("HOME", home);
        std::env::set_var("USERPROFILE", home);
        // Git reads its global config from the home; not the machine's.
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        for (name, dir) in xdg {
            std::env::set_var(name, home.join(dir));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_still_written_in_for_a_moment_is_removed() {
        let dir = fresh_dir("still-written-in");
        let (into, last) = (dir.clone(), Instant::now() + Duration::from_millis(100));
        let (began, begun) = std::sync::mpsc::channel();
        let writer = std::thread::spawn(move || {
            for n in 0.. {
                let wrote = std::fs::write(into.join(n.to_string()), "late");
                let _ = began.send(());
                if wrote.is_err() || Instant::now() > last {
                    break;
                }
            }
        });
        begun.recv().unwrap();
        remove_dir(&dir);
        writer.join().unwrap();
        assert!(!dir.exists());
    }
}
