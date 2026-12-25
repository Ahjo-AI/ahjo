//! The apps this node hands out, so another machine on the tailnet installs
//! and updates them from here (ARCHITECTURE.md, Install and upgrade): the
//! builds of Ahjo Swarm, Ahjo Brain, Ahjo Desk and `ahjo` made from this node's own
//! commit, kept in `<apps>/<platform>/<version>/` beside the manifest
//! `ahjo upgrade` wrote, and the install script.
//!
//! - `GET /apps/<platform>`: the manifest, `{version, files: [{name, size,
//!   sha256}]}`, with Brain's search model as `model` beside `files`, or `no_apps` (404) when no build for this version is kept.
//!   Its `ETag` is the manifest's SHA-256. With `?unless=<etag>&wait=<s>`
//!   the answer waits, up to `wait` seconds (at most [`WAIT_LONGEST`]),
//!   until the manifest is another: a machine following this node hears of
//!   a new build as soon as there is one, and a deploy, which restarts the
//!   node, ends the wait at once.
//! - `GET /apps/<platform>/<file>`: a file the manifest names.
//! - `GET /install.ps1`: the Windows install script, pointed at this node
//!   as the request reached it, and at `[node] desk`, or on this same
//!   machine at the desk installed here ([`desk_for`]).
//! - `GET /install.sh`: the Linux one, pointed at this node the same way and
//!   carrying `ahjo`'s SHA-256 from the Linux manifest. When the node hands
//!   out no Linux build it answers a script that says why and exits 6, so
//!   `curl -fsS <node>/install.sh | sh` fails with the node's words, not
//!   only curl's 404 and an exit of 0 ([`linux_refusal_script`]).
//!
//! `<apps>` is `[node] apps`, or `ahjo/apps` in the user's data folder
//! (`$XDG_DATA_HOME`, else `~/.local/share`) wherever the binary is
//! ([`in_data_home`]). `ahjo install` and `ahjo upgrade` put the builds in
//! the same folder.

use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ahjo_core::Error;
use axum::Router;
use axum::extract::{Path as Route, Query, State};
use axum::http::uri::Authority;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::Failure;
use crate::product::{DESK, Instance};

/// What `<apps>/<platform>/<version>/manifest.json` holds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub version: String,
    /// The version it is (`ahjo_core::versions`), when it is one; a
    /// manifest written before versions has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u32>,
    pub files: Vec<File>,
    /// What the `brain` among `files` searches by meaning with, where this
    /// node has it. Apart from them, since a machine that follows this node
    /// refuses a manifest whose `files` name one it does not know, and one
    /// from before there was a model reads past this.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub model: Vec<File>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct File {
    pub name: String,
    pub size: u64,
    /// Lower-case hex.
    pub sha256: String,
}

/// The manifest's name in a build's folder.
pub const MANIFEST: &str = "manifest.json";

/// The platforms a node keeps apps for.
pub const PLATFORMS: &[&str] = &["windows", "linux"];

/// Where `version`'s apps for `platform` are kept under `apps`.
pub fn folder(apps: &Path, platform: &str, version: &str) -> PathBuf {
    apps.join(platform).join(version)
}

/// Where a node keeps its apps when `[node] apps` does not say: `ahjo/apps`
/// in the user's data folder, `data` (`$XDG_DATA_HOME`) when it is given
/// and not empty, else `.local/share` in `home`.
pub fn in_data_home(data: Option<&std::ffi::OsStr>, home: Option<&Path>) -> Option<PathBuf> {
    let data = match data.filter(|d| !d.is_empty()) {
        Some(data) => PathBuf::from(data),
        None => home?.join(".local/share"),
    };
    Some(data.join("ahjo").join("apps"))
}

struct Apps {
    dir: Option<PathBuf>,
    desk: Option<String>,
}

pub(super) fn routes(dir: Option<PathBuf>, desk: Option<String>) -> Router {
    let apps = Arc::new(Apps { dir, desk });
    Router::new()
        .route("/apps/{platform}", get(manifest))
        .route("/apps/{platform}/{file}", get(file))
        .route("/install.ps1", get(script))
        .route("/install.sh", get(linux_script))
        .with_state(apps)
}

/// Why no apps are handed out: `why`, else that none were put in place;
/// and what puts them in place for `platform`.
fn missing(platform: &str, why: Option<String>) -> Failure {
    let why = why.map(|w| format!(" ({w})")).unwrap_or_default();
    let fix = match platform {
        "linux" => {
            "on it, ahjo install puts the build it runs in place (a node that follows \
             another node hands out none)"
        }
        _ => "on it, ahjo upgrade --windows-apps DIR puts them in place",
    };
    Failure(
        StatusCode::NOT_FOUND,
        Error::new(
            "no_apps",
            format!(
                "the Ahjo node here (build {}) keeps no {platform} apps of its build{why}; {fix}",
                crate::VERSION
            ),
        ),
    )
}

/// The manifest of this version's apps for `platform`, and their folder.
fn read(apps: &Apps, platform: &str) -> Result<(Manifest, PathBuf), Failure> {
    if !PLATFORMS.contains(&platform) {
        return Err(missing(
            platform,
            Some(format!("the platforms are {}", PLATFORMS.join(", "))),
        ));
    }
    let Some(dir) = &apps.dir else {
        return Err(missing(platform, Some("it has no apps folder".into())));
    };
    let here = folder(dir, platform, crate::VERSION);
    let path = here.join(MANIFEST);
    let text = std::fs::read(&path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => missing(platform, None),
        _ => missing(platform, Some(format!("{}: {e}", path.display()))),
    })?;
    let manifest: Manifest = serde_json::from_slice(&text).map_err(|e| {
        missing(
            platform,
            Some(format!("{} does not read: {e}", path.display())),
        )
    })?;
    if manifest.version != crate::VERSION {
        return Err(missing(
            platform,
            Some(format!("{} is for {}", path.display(), manifest.version)),
        ));
    }
    Ok((manifest, here))
}

/// The longest a request for the manifest waits for another one.
pub const WAIT_LONGEST: u64 = 600;

/// How often a waiting request reads the manifest again.
const REREAD: std::time::Duration = std::time::Duration::from_secs(2);

/// A manifest's tag: the SHA-256 of what it says, in hex.
pub fn tag(manifest: &Manifest) -> String {
    hex(&Sha256::digest(serde_json::to_vec(manifest).unwrap()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `?unless=<tag>&wait=<seconds>`.
#[derive(Deserialize)]
struct Unless {
    unless: Option<String>,
    #[serde(default)]
    wait: u64,
}

async fn manifest(
    State(apps): State<Arc<Apps>>,
    Route(platform): Route<String>,
    Query(asked): Query<Unless>,
) -> Response {
    let until =
        std::time::Instant::now() + std::time::Duration::from_secs(asked.wait.min(WAIT_LONGEST));
    loop {
        let read = read(&apps, &platform);
        let same = match (&read, &asked.unless) {
            (Ok((manifest, _)), Some(unless)) => tag(manifest) == unless.trim_matches('"'),
            _ => false,
        };
        if !same || std::time::Instant::now() >= until {
            return match read {
                Ok((manifest, _)) => (
                    [(header::ETAG, format!("\"{}\"", tag(&manifest)))],
                    axum::Json(manifest),
                )
                    .into_response(),
                Err(failure) => failure.into_response(),
            };
        }
        tokio::time::sleep(REREAD).await;
    }
}

async fn file(
    State(apps): State<Arc<Apps>>,
    Route((platform, name)): Route<(String, String)>,
) -> Response {
    let (manifest, dir) = match read(&apps, &platform) {
        Ok(found) => found,
        Err(failure) => return failure.into_response(),
    };
    // Only what the manifest names: no other path is reachable.
    let mut named = manifest.files.iter().chain(&manifest.model);
    if !named.any(|f| f.name == name) {
        return Failure(
            StatusCode::NOT_FOUND,
            Error::new(
                "no_file",
                format!("{name} is not among this node's {platform} apps"),
            ),
        )
        .into_response();
    }
    let path = dir.join(&name);
    match tokio::fs::read(&path).await {
        Ok(bytes) => (
            [
                (header::CONTENT_TYPE, "application/octet-stream".to_string()),
                (
                    header::CONTENT_DISPOSITION,
                    format!("attachment; filename=\"{name}\""),
                ),
            ],
            bytes,
        )
            .into_response(),
        Err(e) => Failure(
            StatusCode::INTERNAL_SERVER_ERROR,
            Error::new("io", format!("reading {}: {e}", path.display())),
        )
        .into_response(),
    }
}

/// The script, for whoever asked: the node as the request named it (its
/// `Host`, which the trust check has admitted), so a laptop gets the
/// tailnet name it used.
async fn script(State(apps): State<Arc<Apps>>, headers: HeaderMap) -> Response {
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("127.0.0.1");
    let desk = desk_for(host, apps.desk.as_deref(), || {
        (Instance::find(DESK, None).or_else(|_| Instance::find(DESK, Some("main"))))
            .ok()?
            .reached_at()
    });
    let text = install_script(&format!("http://{host}"), desk.as_deref());
    ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], text).into_response()
}

/// The desk the apps open on: the one `set` in the node's config, else the
/// one installed here, when whoever asked reached the node as `host` on this
/// very machine, as Windows does with a node in WSL. Another
/// machine cannot use that address, so one that asks by the node's own name
/// is told none.
fn desk_for(
    host: &str,
    set: Option<&str>,
    here: impl FnOnce() -> Option<String>,
) -> Option<String> {
    if let Some(set) = set {
        return Some(set.to_owned());
    }
    let name = host.parse::<Authority>().ok()?;
    let name = name.host().trim_matches(['[', ']']);
    let same = name.eq_ignore_ascii_case("localhost")
        || name.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback());
    same.then(here)?.map(|at| format!("http://{at}"))
}

const SCRIPT: &str = include_str!("install.ps1");

/// The Linux script for whoever asked, as [`script`]; when this node keeps
/// no Linux build of its own, one that says so and fails.
async fn linux_script(State(apps): State<Arc<Apps>>, headers: HeaderMap) -> Response {
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("127.0.0.1");
    let node = format!("http://{host}");
    let ahjo = read(&apps, "linux").and_then(|(manifest, _)| {
        (manifest.files.into_iter())
            .find(|f| f.name == "ahjo")
            .ok_or_else(|| missing("linux", Some("its manifest names no ahjo".into())))
    });
    let text = match ahjo {
        Ok(ahjo) => linux_install_script(&node, &ahjo.sha256),
        Err(Failure(_, error)) => linux_refusal_script(&node, &error.message),
    };
    ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], text).into_response()
}

const LINUX_SCRIPT: &str = include_str!("install.sh");

/// The Linux install script pointed at `node`, for the `ahjo` whose
/// SHA-256 is `sha256`. Each is written into a single-quoted `sh` string.
pub fn linux_install_script(node: &str, sha256: &str) -> String {
    let quoted = |s: &str| s.replace('\'', "'\\''");
    LINUX_SCRIPT
        .replace("{{NODE}}", &quoted(node.trim_end_matches('/')))
        .replace("{{SHA256}}", &quoted(sha256))
        .replace("{{VERSION}}", crate::VERSION)
}

/// What `GET /install.sh` answers when `node` hands out no Linux build: a
/// script that says `why` as install.sh says an error and exits 6, as
/// `bin/ahjo/install.sh` does when there is nothing to download. It is
/// answered with 200, so `curl -fsS ... | sh` runs it.
pub fn linux_refusal_script(node: &str, why: &str) -> String {
    let quoted = |s: &str| s.replace('\'', "'\\''");
    let node = node.trim_end_matches('/');
    format!(
        "#!/bin/sh\n\
         # The Ahjo node at {node} hands out no Linux build, so nothing can be\n\
         # installed from it now (docs/other-machines.md).\n\
         printf '%s\\n' 'install.sh: error: nothing was installed: {} answers: {}' >&2\n\
         exit 6\n",
        quoted(node),
        quoted(why)
    )
}

/// The install script pointed at `node` and `desk`. Each is written into a
/// single-quoted PowerShell string, where only `'` needs doubling.
pub fn install_script(node: &str, desk: Option<&str>) -> String {
    let quoted = |s: &str| s.replace('\'', "''");
    SCRIPT
        .replace("{{NODE}}", &quoted(node.trim_end_matches('/')))
        .replace(
            "{{DESK}}",
            &quoted(desk.unwrap_or_default().trim_end_matches('/')),
        )
        .replace("{{VERSION}}", crate::VERSION)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_names_the_node_and_desk_it_was_asked_for() {
        let text = install_script("http://rig.tail1.ts.net:7300/", Some("http://rig:18782"));
        assert!(text.contains("$node = 'http://rig.tail1.ts.net:7300'"));
        assert!(text.contains("$desk = 'http://rig:18782'"));
        assert!(!text.contains("{{"));
        let odd = install_script("http://it's", None);
        assert!(odd.contains("$node = 'http://it''s'"));
        assert!(odd.contains("$desk = ''"));
    }

    #[test]
    fn the_desk_here_is_named_only_to_this_machine() {
        let here = || Some("127.0.0.1:7320".to_string());
        let found = Some("http://127.0.0.1:7320".to_string());
        for host in [
            "127.0.0.1:7300",
            "localhost:7300",
            "[::1]:7300",
            "localhost",
        ] {
            assert_eq!(desk_for(host, None, here), found, "{host}");
            assert_eq!(desk_for(host, None, || None), None, "{host}");
        }
        for host in ["rig:7300", "100.64.0.7:7300", "rig.tail1.ts.net"] {
            assert_eq!(desk_for(host, None, here), None, "{host}");
        }
        let set = Some("http://rig:18782");
        assert_eq!(desk_for("127.0.0.1:7300", set, here).as_deref(), set);
    }

    #[test]
    fn the_linux_script_names_the_node_and_the_sum_it_checks() {
        let text = linux_install_script("http://rig.tail1.ts.net:7300/", "ab12");
        assert!(text.contains("node='http://rig.tail1.ts.net:7300'"));
        assert!(text.contains("sum='ab12'"));
        assert!(!text.contains("{{"));
        let odd = linux_install_script("http://it's", "x");
        assert!(odd.contains("node='http://it'\\''s'"), "{odd}");
    }

    #[test]
    fn the_refusal_names_the_node_and_its_reason_and_fails() {
        let text = linux_refusal_script("http://rig:7300/", "it's off; on it, do this");
        assert!(text.starts_with("#!/bin/sh\n"), "{text}");
        assert!(
            text.contains("http://rig:7300 answers: it'\\''s off; on it, do this"),
            "{text}"
        );
        assert!(text.trim_end().ends_with("exit 6"), "{text}");
        assert!(!text.contains("{{"));
    }

    #[test]
    fn apps_live_in_the_users_data_folder() {
        let home = Path::new("/home/u");
        let default = Some(PathBuf::from("/home/u/.local/share/ahjo/apps"));
        assert_eq!(in_data_home(None, Some(home)), default);
        assert_eq!(in_data_home(Some("".as_ref()), Some(home)), default);
        assert_eq!(
            in_data_home(Some("/data".as_ref()), Some(home)),
            Some(PathBuf::from("/data/ahjo/apps"))
        );
        assert_eq!(in_data_home(None, None), None);
    }
}
