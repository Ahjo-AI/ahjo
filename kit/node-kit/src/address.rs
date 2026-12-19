//! Where this machine's node listens, for its own command line. A node
//! records the address it bound in the config dir; `ahjo <noun> <verb>` and
//! `ahjo mcp` read it, so a node on another loopback port than its
//! environment's needs no flag on every command. WSL with mirrored networking
//! needs that: Windows Tailscale holding a tailnet port also holds that port
//! for Linux, so `tailscale serve --tcp=7300` must forward to another one.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::identity::{Environment, Identity, Ports};

const FILE: &str = "listen";

/// The node a command line without `--node` talks to: the node this copy of
/// `ahjo` was installed from, else the one this machine records, else its
/// environment's default port on loopback.
pub fn local() -> String {
    installed()
        .or_else(|| Identity::config_dir().ok().and_then(|dir| recorded(&dir)))
        .unwrap_or_else(|| format!("127.0.0.1:{}", Ports::default().of(Environment::detect())))
}

/// The node an install beside this binary names (`host:port`), as
/// `install.ps1` writes it for the apps and `ahjo.exe` on another machine
/// (`app-kit`'s `update` reads the same file). A machine that only reaches
/// a node has no node of its own to fall back on.
pub fn installed() -> Option<String> {
    from_install(std::env::current_exe().ok()?.parent()?)
}

/// The file an install keeps beside its programs.
pub const INSTALL: &str = "install.json";

fn from_install(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join(INSTALL)).ok()?;
    let written: serde_json::Value =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    authority(written["from"].as_str()?)
}

/// `host:port` of an `http://` URL; port 80 when it names none.
fn authority(url: &str) -> Option<String> {
    let uri: axum::http::Uri = url.parse().ok()?;
    if uri.scheme_str() != Some("http") {
        return None;
    }
    let host = uri.host()?;
    Some(format!("{host}:{}", uri.port_u16().unwrap_or(80)))
}

/// The address the server whose folder is `config_dir` recorded, while it runs.
pub fn recorded(config_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(config_dir.join(FILE)).ok()?;
    let addr: SocketAddr = text.trim().parse().ok()?;
    Some(addr.to_string())
}

/// Records `addr` as where this node listens until the returned guard
/// drops, which removes it again unless another node recorded since.
pub fn record(config_dir: &Path, addr: SocketAddr) -> Result<Recorded> {
    let path = config_dir.join(FILE);
    std::fs::create_dir_all(config_dir)
        .with_context(|| format!("creating {}", config_dir.display()))?;
    let next = config_dir.join(format!("{FILE}.{}", std::process::id()));
    std::fs::write(&next, format!("{addr}\n"))
        .with_context(|| format!("writing {}", next.display()))?;
    std::fs::rename(&next, &path).with_context(|| format!("writing {}", path.display()))?;
    Ok(Recorded { path, addr })
}

/// Removes the address a node that was killed left recorded.
pub(crate) fn forget(config_dir: &Path) -> Result<()> {
    let path = config_dir.join(FILE);
    match std::fs::remove_file(&path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(error).with_context(|| format!("removing {}", path.display()))
        }
        _ => Ok(()),
    }
}

pub struct Recorded {
    path: PathBuf,
    addr: SocketAddr,
}

impl Drop for Recorded {
    fn drop(&mut self) {
        let ours = std::fs::read_to_string(&self.path)
            .is_ok_and(|text| text.trim().parse() == Ok(self.addr));
        if ours {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_install_names_the_node_it_came_from() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(from_install(dir.path()), None);
        let install = |text: &str| {
            std::fs::write(dir.path().join(INSTALL), text).unwrap();
            from_install(dir.path())
        };
        assert_eq!(
            install(r#"{"from":"http://rig.tail1.ts.net:7300"}"#).as_deref(),
            Some("rig.tail1.ts.net:7300")
        );
        // As install.ps1 writes the address the request used, and with the
        // byte-order mark an editor may leave.
        assert_eq!(
            install("\u{feff}{\"from\":\"http://127.0.0.1:7310/\"}").as_deref(),
            Some("127.0.0.1:7310")
        );
        assert_eq!(
            install(r#"{"from":"http://rig"}"#).as_deref(),
            Some("rig:80")
        );
        assert_eq!(install(r#"{"from":"https://rig:7300"}"#), None);
        assert_eq!(install("not json"), None);
    }

    #[test]
    fn a_recorded_address_lasts_while_its_node_runs_and_not_over_a_later_one() {
        let dir = std::env::temp_dir().join(format!("ahjo-address-{}", std::process::id()));
        let first: SocketAddr = "127.0.0.1:7310".parse().unwrap();
        let second: SocketAddr = "127.0.0.1:7311".parse().unwrap();

        let recorded_first = record(&dir, first).unwrap();
        assert_eq!(recorded(&dir).as_deref(), Some("127.0.0.1:7310"));

        let recorded_second = record(&dir, second).unwrap();
        drop(recorded_first);
        assert_eq!(recorded(&dir).as_deref(), Some("127.0.0.1:7311"));

        drop(recorded_second);
        assert_eq!(recorded(&dir), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
