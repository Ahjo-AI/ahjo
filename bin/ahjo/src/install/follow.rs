//! A machine that follows a node: it installs the node's own Linux build
//! and keeps to it (`ahjo install --follow`), with no checkout and no
//! release (ARCHITECTURE.md, Install and upgrade).
//!
//! Enrolling records the node and the name its tailnet gives it in
//! `follow.json` in the config folder. From then on every contact first
//! asks Tailscale (`tailscale whois`) which peer holds the address the
//! node's name leads to, refuses one that is not the recorded peer, and
//! then talks to that address alone. Every file is checked against the
//! node's manifest, size and SHA-256, before anything runs or moves. So the
//! trust is the tailnet's, as for the Windows apps (SECURITY.md, Apps come
//! from the user's own node).
//!
//! The update is `ahjo upgrade`'s one transaction with the node's build as
//! its source ([`fetch`]). A unit of its own runs `ahjo upgrade --watch`
//! ([`watch`]): it updates at once when it starts, so a machine that was
//! off catches up, then waits on the node for a new build, which the node
//! answers as soon as it has one, or when its restart ends the wait.
//! `ahjo upgrade --automatic off` stops that on this machine.
//!
//! Each attempt's outcome is kept in the record (`last`), which `ahjo
//! installed` shows. The machine reports it to its node with what is
//! installed here ([`report`]) after each update, and while the watch
//! runs at least every [`REPORT_EVERY`], so the node's `ahjo installed`
//! lists it, and as offline once it has not heard from it for a day.

use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime};

use ahjo_core::Error;
use ahjo_core::apps::{Report, ReportedProduct};
use ahjo_node_kit::NodeClient;
use ahjo_node_kit::NodeError;
use ahjo_node_kit::serve::apps::{Manifest, WAIT_LONGEST};
use axum::http::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::release::{self, Fetched, Origin, Release};
use super::upgrade::{self, Hears, Scope};
use super::{Flags, Identity, Unit, halfway, io, model, systemctl, unit_dir, write_text};

/// The record's name in the config folder.
pub const RECORD: &str = "follow.json";

/// The programs a follower takes from its node: a product's and its app's
/// only where that product is installed.
const TAKEN: &[&str] = &[
    "ahjo",
    "ahjo-swarm",
    "desk",
    "ahjo-desk",
    "brain",
    "ahjo-brain",
];

/// What the folder a node's build is fetched into is called first.
pub(super) const FETCHED: &str = ".ahjo-follow-";

/// How long a build that failed here waits before the watch tries it again,
/// unless the node offers another first.
const RETRY_FAILED: Duration = Duration::from_secs(6 * 60 * 60);

/// The first wait before the node is asked again after it did not answer.
const FIRST_PAUSE: Duration = Duration::from_secs(1);

/// How often the watch reports to the node when nothing changed: twice
/// within the day after which the node counts the machine as offline.
const REPORT_EVERY: Duration = Duration::from_secs(12 * 60 * 60);

/// How long a report may take, from asking this machine's servers how
/// they are to the node taking it.
const REPORT_LONGEST: Duration = Duration::from_secs(15);

/// How long one file of the node's build may take to arrive.
const DOWNLOAD_LONGEST: Duration = Duration::from_secs(300);

/// Failures that say nothing of the build: the watch asks for it again
/// after a pause, not after [`RETRY_FAILED`].
const PASSING: &[&str] = &[
    "node_unreachable",
    "upgrade_busy",
    "upgrade_halfway",
    "no_apps",
    "no_file",
    "io",
];

/// What this machine follows.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Record {
    /// The node as enrolled: `http://landmass.tail1.ts.net:7300`.
    pub node: String,
    /// The node's name on the tailnet, as Tailscale gave it at enrollment:
    /// only the peer of that name is taken for the node.
    pub peer: String,
    /// Whether this machine updates by itself.
    pub automatic: bool,
    /// The last update from the node, by hand or by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<Attempt>,
}

/// One update from the node and how it ended, as the node is told it
/// too.
pub use ahjo_core::apps::Attempt;

fn path() -> Result<PathBuf, Error> {
    Ok(Identity::config_dir()
        .map_err(|e| Error::new("no_home", format!("{e:#}")))?
        .join(RECORD))
}

/// Changes the record as it is now, one change at a time: `--automatic` and
/// an update's outcome each keep the other's.
fn change(edit: impl FnOnce(&mut Record)) -> Result<Record, Error> {
    let path = path()?.with_extension("record.lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| io("opening", &path, e))?;
    file.lock().map_err(|e| io("locking", &path, e))?;
    let mut record = load()?.ok_or_else(not_following)?;
    edit(&mut record);
    save(&record)?;
    Ok(record)
}

/// The record, when this machine follows a node.
pub fn load() -> Result<Option<Record>, Error> {
    let path = path()?;
    let text = match std::fs::read(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io("reading", &path, e)),
    };
    serde_json::from_slice(&text).map(Some).map_err(|e| {
        Error::new(
            "follow_unreadable",
            format!(
                "{} does not read ({e}); ahjo install --follow <node> writes it again",
                path.display()
            ),
        )
    })
}

fn save(record: &Record) -> Result<(), Error> {
    write_text(
        &path()?,
        &serde_json::to_string_pretty(record).expect("a record is JSON"),
    )
}

/// Takes the record away, as uninstall does. Answers whether there was one.
pub fn forget() -> Result<bool, Error> {
    let path = path()?;
    let _ = std::fs::remove_file(path.with_extension("record.lock"));
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(io("removing", &path, e)),
    }
}

/// The node as `http://host:port`, from what the user gave: a URL, or
/// `host:port`, or a host (port 7300).
fn normal(node: &str) -> Result<(String, String, u16), Error> {
    let bad = || {
        Error::new(
            "bad_arguments",
            format!("--follow {node}: the node as http://<name>:<port>, such as http://rig:7300"),
        )
    };
    let url = match node.contains("://") {
        true => node.to_owned(),
        false => format!("http://{node}"),
    };
    let uri: axum::http::Uri = url.parse().map_err(|_| bad())?;
    if uri.scheme_str() != Some("http") || !matches!(uri.path(), "" | "/") || uri.query().is_some()
    {
        return Err(bad());
    }
    let host = uri.host().ok_or_else(bad)?.to_owned();
    let port = uri.port_u16().unwrap_or(7300);
    Ok((format!("http://{host}:{port}"), host, port))
}

/// The tailnet name of the peer holding `ip`, lower case and without the
/// final dot, as `tailscale whois` says.
fn whois(ip: IpAddr) -> Result<String, String> {
    let output = Command::new("tailscale")
        .args(["whois", "--json", &ip.to_string()])
        .output()
        .map_err(|e| {
            format!(
                "running tailscale whois: {e}; following a node needs Tailscale, which says who \
                 holds the node's address"
            )
        })?;
    if !output.status.success() {
        return Err(format!(
            "{ip} is no peer on the tailnet ({})",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let said: Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("tailscale whois {ip} did not answer JSON: {e}"))?;
    match said["Node"]["Name"].as_str() {
        Some(name) if !name.is_empty() => Ok(name.trim_end_matches('.').to_ascii_lowercase()),
        _ => Err(format!("tailscale whois {ip} names no peer")),
    }
}

/// The address `node` leads to whose peer is `peer`, or with none, the
/// first that is a peer at all; and that peer's name. Nothing else is
/// reached.
fn reach(node: &str, peer: Option<&str>) -> Result<(SocketAddr, String), Error> {
    let (url, host, port) = normal(node)?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let addresses: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|e| Error::new("node_unreachable", format!("{url}: {e}")))?
        .collect();
    let mut said = Vec::new();
    for address in addresses {
        match whois(address.ip()) {
            Ok(name) if peer.is_none_or(|peer| peer.eq_ignore_ascii_case(&name)) => {
                return Ok((address, name));
            }
            Ok(name) => said.push(format!("{} is {name}", address.ip())),
            Err(why) => said.push(why),
        }
    }
    let said = match said.is_empty() {
        true => "it has no address".to_owned(),
        false => said.join("; "),
    };
    Err(match peer {
        Some(peer) => Error::new(
            "not_the_node",
            format!(
                "{url} is not {peer}, the node this machine follows: {said}. Nothing was \
                 fetched or changed. If the node really moved, ahjo install --follow <node> \
                 enrolls this machine again"
            ),
        ),
        None => Error::new(
            "not_a_peer",
            format!(
                "{url} is not a node on the tailnet: {said}. A machine follows a node it \
                 reaches over Tailscale; nothing was changed"
            ),
        ),
    })
}

/// What the node offers: its manifest, the manifest's tag, and the address
/// it was taken from.
struct Offered {
    manifest: Manifest,
    tag: String,
    at: SocketAddr,
}

/// A node's refusal or silence as an error of this command.
fn from_node(node: &str, error: anyhow::Error) -> Error {
    match error.downcast_ref::<NodeError>() {
        Some(refused) => Error::new(
            refused.code.clone(),
            format!("{node} answers: {}", refused.message),
        ),
        None => Error::new("node_unreachable", format!("{node}: {error:#}")),
    }
}

/// The node's Linux manifest, from the peer `record` names, checked. With
/// `unless`, the node holds the answer up to `wait` seconds while its
/// manifest is still that one.
async fn offered(record: &Record, unless: Option<&str>, wait: u64) -> Result<Offered, Error> {
    let (at, _) = reach(&record.node, Some(&record.peer))?;
    let client = NodeClient::new(Some(&format!("http://{at}")))
        .map_err(|e| Error::new("node_unreachable", format!("{e:#}")))?;
    let path = match unless {
        Some(tag) => format!("/apps/linux?unless={tag}&wait={wait}"),
        None => "/apps/linux".to_owned(),
    };
    let (said, tag) = client
        .request(Method::GET, &path, None, None)
        .await
        .map_err(|e| from_node(&record.node, e))?;
    let manifest: Manifest = serde_json::from_value(said)
        .map_err(|e| bad_manifest(&record.node, format!("its manifest does not read ({e})")))?;
    checked(&record.node, &manifest)?;
    let tag = match tag.trim_matches('"') {
        "" => ahjo_node_kit::serve::apps::tag(&manifest),
        tag => tag.to_owned(),
    };
    Ok(Offered { manifest, tag, at })
}

fn bad_manifest(node: &str, why: String) -> Error {
    Error::new(
        "follow_manifest_bad",
        format!("{node} cannot be followed: {why}; nothing was changed"),
    )
}

/// Refuses a manifest naming a file no install holds, one twice, or a sum
/// that is not one; a manifest without `ahjo` offers nothing to follow.
fn checked(node: &str, manifest: &Manifest) -> Result<(), Error> {
    let mut seen = Vec::new();
    for file in &manifest.files {
        if !ahjo_core::apps::LINUX.contains(&file.name.as_str()) {
            return Err(bad_manifest(
                node,
                format!("its manifest names {:?}, which no install holds", file.name),
            ));
        }
        if seen.contains(&file.name.as_str()) {
            return Err(bad_manifest(
                node,
                format!("its manifest names {} twice", file.name),
            ));
        }
        seen.push(file.name.as_str());
        let hex = |c: char| c.is_ascii_digit() || ('a'..='f').contains(&c);
        if file.sha256.len() != 64 || !file.sha256.chars().all(hex) {
            return Err(bad_manifest(
                node,
                format!("its manifest gives {} no SHA-256", file.name),
            ));
        }
    }
    if !seen.contains(&"ahjo") {
        return Err(bad_manifest(node, "its manifest has no ahjo".into()));
    }
    Ok(())
}

/// The node's build for what is `installed` here (program name, the path it
/// is at), fetched into a folder in `beside` and checked file by file, or
/// `Current` when every one of them is the node's already. With `always`,
/// it is fetched whatever is installed (ahjo install). `model` is what a
/// brain served here searches with; one the node offers and this machine
/// does not take is said (`left`).
pub async fn fetch(
    record: &Record,
    installed: &[(&str, PathBuf)],
    model: &model::Wanted,
    beside: &Path,
    always: bool,
) -> Result<Fetched, Error> {
    let offered = offered(record, None, 0).await?;
    let Offered { manifest, at, .. } = offered;
    let wanted: Vec<(&str, &ahjo_node_kit::serve::apps::File)> = (installed.iter())
        .filter(|(name, _)| TAKEN.contains(name))
        .filter_map(|(name, _)| {
            (manifest.files.iter())
                .find(|file| file.name == *name)
                .map(|file| (*name, file))
        })
        .collect();
    let has = |path: &Path, file: &ahjo_node_kit::serve::apps::File| {
        Ok::<_, Error>(path.exists() && release::sha256(path)? == file.sha256)
    };
    let (model, left) = match not_taken(&record.node, model, &manifest, has)? {
        Some(why) => (Vec::new(), vec![why]),
        None => (offered_model(model, &manifest).unwrap_or_default(), vec![]),
    };
    if !always {
        let mut current = true;
        for (name, path) in installed {
            let Some((_, file)) = wanted.iter().find(|(wanted, _)| wanted == name) else {
                // A product here the node does not hand out: the upgrade
                // refuses it whole and says so. An app may be lacking.
                if path.exists() && !name.starts_with("ahjo-") {
                    current = false;
                }
                continue;
            };
            if !has(path, file)? {
                current = false;
            }
        }
        for (_, path, file) in &model {
            current &= has(path, file)?;
        }
        if current {
            return Ok(Fetched::Current {
                release: manifest.version,
                left,
            });
        }
    }
    let dir = tempfile::Builder::new()
        .prefix(FETCHED)
        .tempdir_in(beside)
        .map_err(|e| io("making a folder in", beside, e))?;
    let client = NodeClient::new(Some(&format!("http://{at}")))
        .map_err(|e| Error::new("node_unreachable", format!("{e:#}")))?;
    let download = async |name: &str, file: &ahjo_node_kit::serve::apps::File, to: &Path| {
        let bytes = tokio::time::timeout(
            DOWNLOAD_LONGEST,
            client.download(&format!("/apps/linux/{name}")),
        )
        .await
        .map_err(|_| {
            Error::new(
                "node_unreachable",
                format!(
                    "{} did not send {name} within {DOWNLOAD_LONGEST:?}",
                    record.node
                ),
            )
        })?
        .map_err(|e| from_node(&record.node, e))?;
        std::fs::write(to, &bytes).map_err(|e| io("writing", to, e))?;
        let sum = release::sha256(to)?;
        if bytes.len() as u64 != file.size || sum != file.sha256 {
            return Err(Error::new(
                "follow_file_bad",
                format!(
                    "{name} from {} does not match the node's manifest ({} bytes, SHA-256 {sum}; \
                     the manifest says {} bytes, {}); nothing was changed",
                    record.node,
                    bytes.len(),
                    file.size,
                    file.sha256
                ),
            ));
        }
        Ok(())
    };
    let mut programs = Vec::new();
    for (name, file) in &wanted {
        let to = dir.path().join(name);
        download(name, file, &to).await?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| io("making executable", &to, e))?;
        }
        programs.push((name.to_string(), to));
    }
    if !model.is_empty() {
        let folder = dir.path().join(model::FOLDER);
        std::fs::create_dir(&folder).map_err(|e| io("creating", &folder, e))?;
        for (name, path, file) in &model {
            let to = folder.join(name);
            // A model is large and seldom changes: what is here is not sent.
            match has(path, file)? {
                true => super::apps::copy(path, &to)?,
                false => download(name, file, &to).await?,
            }
        }
    }
    let mut take = |name: &str| {
        let at = programs.iter().position(|(named, _)| named == name)?;
        Some(programs.remove(at).1)
    };
    let ahjo = take("ahjo").ok_or_else(|| bad_manifest(&record.node, "it has no ahjo".into()))?;
    let app = take("ahjo-swarm");
    Ok(Fetched::Ready(Release {
        _dir: dir,
        version: manifest.version,
        ahjo,
        app,
        programs,
        origin: Origin::Node(record.node.clone()),
        left,
    }))
}

/// The model's files as `manifest` lists them, each with where it goes here:
/// whole, or none when the node's has other files.
fn offered_model<'a>(
    model: &'a model::Wanted,
    manifest: &'a Manifest,
) -> Option<
    Vec<(
        &'static str,
        &'a PathBuf,
        &'a ahjo_node_kit::serve::apps::File,
    )>,
> {
    if manifest.model.len() != model.files.len() {
        return None;
    }
    (model.files.iter())
        .map(|(name, path)| {
            let file = manifest.model.iter().find(|file| file.name == *name)?;
            Some((*name, path, file))
        })
        .collect()
}

/// Why the model `node` offers is not taken, when a brain is served here and
/// another one stays: the programs are taken all the same.
fn not_taken(
    node: &str,
    model: &model::Wanted,
    manifest: &Manifest,
    has: impl Fn(&Path, &ahjo_node_kit::serve::apps::File) -> Result<bool, Error>,
) -> Result<Option<String>, Error> {
    let Some((_, first)) = model.files.first() else {
        return Ok(None);
    };
    if manifest.model.is_empty() {
        return Ok(None);
    }
    let why = match (offered_model(model, manifest), &model.own) {
        (None, _) => format!("the one {node} has is of other files than this ahjo knows"),
        (Some(_), None) => return Ok(None),
        (Some(files), Some((own, why))) => {
            let mut same = true;
            for (_, path, file) in files {
                same &= has(path, file)?;
            }
            if same {
                return Ok(None);
            }
            format!("{} is not replaced, as {why}", own.display())
        }
    };
    let folder = first.parent().unwrap_or(first).display();
    Ok(Some(format!(
        "Left what Ahjo Brain searches by meaning with in {folder}: {why}."
    )))
}

/// Enrolls this machine with `node`: checks it is a peer on the tailnet,
/// and fetches its build to install as `binary` (and `ahjo-swarm` beside
/// it). The record is written by the install once that build serves.
pub async fn enroll(node: &str, binary: &Path) -> Result<(Record, Release), Error> {
    let (url, ..) = normal(node)?;
    let (_, peer) = reach(&url, None)?;
    let record = Record {
        node: url,
        peer,
        automatic: true,
        last: None,
    };
    let beside = binary.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(beside).map_err(|e| io("creating", beside, e))?;
    let installed = [
        ("ahjo", binary.to_owned()),
        ("ahjo-swarm", super::app_path(binary)),
    ];
    match fetch(&record, &installed, &model::Wanted::default(), beside, true).await? {
        Fetched::Ready(build) => Ok((record, build)),
        Fetched::Current { .. } => unreachable!("fetched always"),
    }
}

/// Keeps this record as what the machine follows, after its install serves.
pub fn enrolled(record: &Record) -> Result<(), Error> {
    save(record)
}

/// The watch unit's name for Swarm's unit `unit`: `ahjo-follow.service`.
pub fn service(unit: &str) -> String {
    format!("{unit}-follow.service")
}

/// Writes the watch unit for Swarm's `node` unit, enables it and starts it.
pub fn start_watch(flags: &Flags, record: &Record, node: &Unit) -> Result<(), Error> {
    let units = unit_dir(flags.unit_dir.as_deref())?;
    let mut args = vec!["--unit".to_owned(), flags.unit.clone()];
    if let Some(dir) = &flags.unit_dir {
        let dir = std::path::absolute(dir).map_err(|e| io("finding", dir, e))?;
        args.extend(["--unit-dir".to_owned(), dir.to_string_lossy().into_owned()]);
    }
    args.extend([
        "--timeout".to_owned(),
        flags.timeout.as_secs_f64().to_string(),
    ]);
    let text = super::unit::FollowUnit {
        node: record.node.clone(),
        binary: node.binary.clone(),
        args,
        environment: node.environment.clone(),
    }
    .render();
    let service = service(&flags.unit);
    let file = units.join(&service);
    if std::fs::read_to_string(&file).ok().as_deref() != Some(&text) {
        write_text(&file, &text)?;
        systemctl(&["daemon-reload"])?;
    }
    systemctl(&["enable", "--quiet", &service])?;
    systemctl(&["start", &service])?;
    Ok(())
}

/// Stops and disables the watch unit, and with `remove` takes its file away.
/// Answers what it did.
pub fn stop_watch(flags: &Flags, remove: bool) -> Result<Vec<String>, Error> {
    let service = service(&flags.unit);
    let file = unit_dir(flags.unit_dir.as_deref())?.join(&service);
    let mut did = Vec::new();
    if !file.exists() {
        return Ok(did);
    }
    // The watch may have read that updates are off, and ended, already.
    if super::stop(&service)? {
        did.push(format!("stopped {service}"));
    }
    systemctl(&["disable", "--quiet", &service])?;
    if remove {
        std::fs::remove_file(&file).map_err(|e| io("removing", &file, e))?;
        systemctl(&["daemon-reload"])?;
        did.push(format!("removed {}", file.display()));
    }
    Ok(did)
}

fn not_following() -> Error {
    Error::new(
        "not_following",
        "this machine follows no node; ahjo install --follow <node> makes it follow one",
    )
}

/// Swarm's unit as `ahjo install` wrote it.
fn node_unit(flags: &Flags) -> Result<Unit, Error> {
    let file = unit_dir(flags.unit_dir.as_deref())?.join(format!("{}.service", flags.unit));
    let text = std::fs::read_to_string(&file).map_err(|e| {
        Error::new(
            "not_installed",
            format!(
                "reading {}: {e}; ahjo install --follow <node> puts it in place",
                file.display()
            ),
        )
    })?;
    Unit::parse(&text, &file)
}

/// `ahjo upgrade --automatic on|off`.
pub fn automatic(flags: &Flags, on: bool) -> Result<Value, Error> {
    let record = change(|record| record.automatic = on)?;
    let summary = match on {
        true => {
            start_watch(flags, &record, &node_unit(flags)?)?;
            format!(
                "This machine updates by itself from {} again, starting now.",
                record.node
            )
        }
        false => {
            stop_watch(flags, false)?;
            format!(
                "This machine no longer updates by itself from {}; ahjo upgrade still brings it \
                 to the node's build, and ahjo upgrade --automatic on turns it back on.",
                record.node
            )
        }
    };
    Ok(json!({
        "summary": summary,
        "node": record.node,
        "automatic": on,
        "unit": service(&flags.unit),
    }))
}

/// Holds the lock that lets one install, upgrade or uninstall run here at a
/// time: the watch's, or one by hand, from the node or from a build named.
pub struct Lock(#[allow(dead_code)] std::fs::File);

///
/// Refused where an upgrade was stopped halfway, so nothing is built on
/// what it left: a command puts that right as it starts
/// (`halfway::first`), and finds here one stopped since.
pub fn lock() -> Result<Lock, Error> {
    let held = hold()?;
    match halfway::is_left() {
        true => Err(Error::new(
            "upgrade_halfway",
            "another ahjo upgrade was stopped halfway just now; nothing was changed. Run the \
             command again: it first puts that right",
        )),
        false => Ok(held),
    }
}

/// The lock alone, for what looks at an upgrade stopped halfway.
pub(super) fn hold() -> Result<Lock, Error> {
    let path = path()?.with_extension("lock");
    // Not there yet on a first install.
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| io("creating", dir, e))?;
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| io("opening", &path, e))?;
    match file.try_lock() {
        Ok(()) => Ok(Lock(file)),
        Err(std::fs::TryLockError::WouldBlock) => Err(Error::new(
            "upgrade_busy",
            "another ahjo install, upgrade or uninstall runs here now; nothing was changed",
        )),
        Err(std::fs::TryLockError::Error(e)) => Err(io("locking", &path, e)),
    }
}

/// `ahjo upgrade` on a machine that follows a node, with no build named:
/// the node's build, now. Its outcome is kept in the record.
pub async fn update(flags: &Flags, scope: Scope, record: &Record) -> Result<Value, Error> {
    update_keeping(flags, scope, record, true, Hears::Stops).await
}

/// [`update`], keeping a finding that the machine runs the node's build
/// only when `keep_current`: a watch that has just carried on as the build
/// it put in finds that, and keeps the update it made as the last one.
async fn update_keeping(
    flags: &Flags,
    scope: Scope,
    record: &Record,
    keep_current: bool,
    hears: Hears,
) -> Result<Value, Error> {
    let done = match lock() {
        Ok(_held) => {
            let done = upgrade::upgrade(flags, scope, Some(record), hears).await;
            upgrade::settled();
            done
        }
        Err(error) => return Err(error),
    };
    let at = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let attempt = match &done {
        Ok(said) => Attempt {
            at,
            outcome: match said["changed"] == json!(false) {
                true => "current".into(),
                false => "updated".into(),
            },
            version: said["version"].as_str().map(str::to_owned),
            error: None,
        },
        Err(error) => Attempt {
            at,
            outcome: "failed".into(),
            version: None,
            error: Some(error.clone()),
        },
    };
    if !keep_current && attempt.outcome == "current" {
        return done;
    }
    // The record as it is now: `--automatic` may have changed it meanwhile.
    match change(|now| now.last = Some(attempt)) {
        Ok(now) => report(flags, &now).await,
        Err(error) => eprintln!("ahjo upgrade: keeping the outcome: {}", error.message),
    }
    done
}

/// Tells the node this machine follows what is installed here, at which
/// versions, and how its last update went (`ahjo_core::apps::Report`):
/// only the peer `record` names, as every contact. A node that does not
/// hear it changes nothing here; the next report says it all again. Why
/// it did not is said on stderr unless that is for `--json`'s one error.
pub async fn report(flags: &Flags, record: &Record) {
    let sent = async {
        // Off the runtime's threads: resolving the name and asking
        // Tailscale block, and the timeout below bounds them too.
        let (node, peer) = (record.node.clone(), record.peer.clone());
        let (at, _) = tokio::task::spawn_blocking(move || reach(&node, Some(&peer)))
            .await
            .map_err(|e| Error::new("node_unreachable", e.to_string()))??;
        let report = here(flags, record).await?;
        let client = NodeClient::new(Some(&format!("http://{at}")))
            .map_err(|e| Error::new("node_unreachable", format!("{e:#}")))?;
        let body = serde_json::to_value(&report).expect("a report is JSON");
        client
            .request(Method::POST, "/apps/report", Some(body), None)
            .await
            .map_err(|e| from_node(&record.node, e))
    };
    let why = match tokio::time::timeout(REPORT_LONGEST, sent).await {
        Ok(Ok(_)) => return,
        Ok(Err(error)) => format!(
            "telling {} what is installed here: {} ({})",
            record.node, error.message, error.code
        ),
        Err(_) => format!(
            "{} did not take the report within {REPORT_LONGEST:?}",
            record.node
        ),
    };
    if !flags.json {
        eprintln!("ahjo upgrade: {why}");
    }
}

/// This machine's report: who it is as its node names it, what `ahjo
/// installed` lists here, and the record's last update.
async fn here(flags: &Flags, record: &Record) -> Result<Report, Error> {
    let config = match node_unit(flags).ok().and_then(|unit| unit.config) {
        Some(file) => file,
        None => Identity::config_dir()
            .map_err(|e| Error::new("no_home", format!("{e:#}")))?
            .join(ahjo_node_kit::config::FILE),
    };
    let device = (ahjo_node_kit::Config::load(&config).ok())
        .and_then(|config| config.node().ok())
        .and_then(|section| section.device);
    let node = Identity::config_dir()
        .and_then(|dir| Identity::load(&dir, device))
        .map_err(|e| Error::new("no_home", format!("{e:#}")))?;
    let mut args = vec!["--unit".to_owned(), flags.unit.clone()];
    if let Some(dir) = &flags.unit_dir {
        args.extend(["--unit-dir".to_owned(), dir.to_string_lossy().into_owned()]);
    }
    let listed = super::installed::list(&args).await?;
    let text = |row: &Value, key: &str| row[key].as_str().map(str::to_owned);
    let products = (listed["installed"].as_array().into_iter().flatten())
        .map(|row| ReportedProduct {
            product: text(row, "product").unwrap_or_default(),
            instance: text(row, "instance"),
            version: text(row, "version"),
            health: text(row, "health"),
        })
        .collect();
    let user = ["USER", "LOGNAME"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|user| !user.is_empty()))
        .unwrap_or_else(|| "unknown".into());
    Ok(Report {
        device: node.device,
        user,
        environment: node.environment.name().into(),
        products,
        automatic: Some(record.automatic),
        last: record.last.clone(),
        seen_at: None,
    })
}

/// `ahjo upgrade --watch`, which the watch unit runs: updates from the node
/// now and whenever it offers another build, until stopped. After an update
/// it carries on as the new build.
pub async fn watch(flags: &Flags) -> Result<Value, Error> {
    let mut stop = Stop::new()?;
    let stopped = || Ok(json!({ "summary": "Stopped." }));
    // The manifest last seen, and one that failed here and when.
    let mut seen: Option<String> = None;
    // Whether this watch carried on as the build it had just put in, until
    // it has checked once.
    let mut carried = std::env::var_os(CARRIED).is_some();
    let mut failed: Option<(String, Instant)> = None;
    // A node restarting answers again within seconds: asked again after
    // one, then after twice as long each time it does not.
    let mut pause = FIRST_PAUSE;
    // Each update reports; the first comes at once.
    let mut reported = Instant::now();
    loop {
        // One by hand may have been killed since: then this puts it right
        // and starts over in this process's place.
        halfway::first(Some(flags), flags.json).await?;
        let record = load()?.ok_or_else(not_following)?;
        if !record.automatic {
            return Ok(json!({
                "summary": "Updates from the node are off here; ahjo upgrade --automatic on turns them on."
            }));
        }
        if reported.elapsed() >= REPORT_EVERY {
            report(flags, &record).await;
            reported = Instant::now();
        }
        let wait = if seen.is_some() { WAIT_LONGEST } else { 0 };
        let asked = Instant::now();
        let answer = tokio::select! {
            answer = tokio::time::timeout(
                Duration::from_secs(wait + 60),
                offered(&record, seen.as_deref(), wait),
            ) => answer,
            _ = stop.recv() => return stopped(),
        };
        let offered = match answer {
            Ok(Ok(offered)) => offered,
            // The node restarting, away, or refusing: ask again in a while.
            Ok(Err(error)) => {
                eprintln!("ahjo upgrade --watch: {} ({})", error.message, error.code);
                seen = None;
                tokio::select! {
                    _ = tokio::time::sleep(pause) => {}
                    _ = stop.recv() => return stopped(),
                }
                pause = (pause * 2).min(Duration::from_secs(WAIT_LONGEST));
                continue;
            }
            Err(_) => {
                seen = None;
                continue;
            }
        };
        let failed_here = failed.as_ref().filter(|(tag, _)| *tag == offered.tag);
        let retry = failed_here.is_some_and(|(_, at)| at.elapsed() >= RETRY_FAILED);
        if seen.as_deref() == Some(offered.tag.as_str()) && !retry {
            // The same manifest: a node that does not wait answers at once,
            // and is not asked again at once.
            if asked.elapsed() < Duration::from_secs(5) {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(60)) => {}
                    _ = stop.recv() => return stopped(),
                }
            }
            continue;
        }
        seen = Some(offered.tag.clone());
        if failed_here.is_some() && !retry {
            continue;
        }
        // A stop while the build downloads drops it, having changed nothing;
        // once the update puts files in place, the stop waits for it to end
        // or roll back. The signal is taken here, not by the default that
        // would end the process.
        let mut asked_to_stop = false;
        let running = update_keeping(flags, Scope::All, &record, !carried, Hears::Nothing);
        carried = false;
        tokio::pin!(running);
        let done = loop {
            tokio::select! {
                done = &mut running => break done,
                _ = stop.recv() => {
                    if !upgrade::placing() {
                        return stopped();
                    }
                    asked_to_stop = true;
                }
            }
        };
        if asked_to_stop {
            return stopped();
        }
        reported = Instant::now();
        match done {
            Ok(done) if done["changed"] != json!(false) => {
                eprintln!(
                    "ahjo upgrade --watch: {}",
                    done["summary"].as_str().unwrap_or("")
                );
                return carry_on(flags);
            }
            Ok(_) => {
                failed = None;
                pause = FIRST_PAUSE;
            }
            // The node going away under the download, or another update
            // running: the same build is asked for again shortly.
            Err(error) if PASSING.contains(&error.code.as_str()) => {
                eprintln!("ahjo upgrade --watch: {} ({})", error.message, error.code);
                seen = None;
                tokio::select! {
                    _ = tokio::time::sleep(pause) => {}
                    _ = stop.recv() => return stopped(),
                }
                pause = (pause * 2).min(Duration::from_secs(WAIT_LONGEST));
            }
            Err(error) => {
                eprintln!("ahjo upgrade --watch: {} ({})", error.message, error.code);
                failed = Some((offered.tag, Instant::now()));
                pause = FIRST_PAUSE;
            }
        }
    }
}

/// The stop systemd sends the watch: SIGTERM, taken rather than left to end
/// the process. Elsewhere, where no unit runs it, Ctrl+C.
struct Stop(#[cfg(unix)] tokio::signal::unix::Signal);

impl Stop {
    fn new() -> Result<Stop, Error> {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            signal(SignalKind::terminate())
                .map(Stop)
                .map_err(|e| Error::new("io", format!("watching for a stop: {e}")))
        }
        #[cfg(not(unix))]
        Ok(Stop())
    }

    async fn recv(&mut self) {
        #[cfg(unix)]
        self.0.recv().await;
        #[cfg(not(unix))]
        let _ = tokio::signal::ctrl_c().await;
    }
}

#[cfg(not(unix))]
fn carry_on(_flags: &Flags) -> Result<Value, Error> {
    Err(Error::new(
        "unsupported",
        "ahjo upgrade --watch runs as a systemd user unit, on Linux and WSL",
    ))
}

/// Set for the build a watch carries on as. Its first check finds the
/// build the watch has just put in; kept, that finding would take the place
/// of the update in the record and in the report to the node within a
/// moment, so the node would never list the machine as updated.
const CARRIED: &str = "AHJO_WATCH_CARRIED_ON";

/// Runs the installed `ahjo upgrade --watch` in this process's place, so the
/// watch goes on as the build it just put in.
#[cfg(unix)]
fn carry_on(flags: &Flags) -> Result<Value, Error> {
    use std::os::unix::process::CommandExt;
    let binary = node_unit(flags)?.binary;
    let error = Command::new(&binary)
        .args(std::env::args_os().skip(1))
        .env(CARRIED, "1")
        .exec();
    Err(Error::new(
        "io",
        format!("running the new {}: {error}", binary.display()),
    ))
}

/// What `ahjo installed` says of what this machine follows, if anything.
pub fn told() -> Option<(String, Value)> {
    let record = load().ok()??;
    let mut line = format!(
        "Follows {} ({}), {}.",
        record.node,
        record.peer,
        match record.automatic {
            true => "updating by itself",
            false => "updating only by hand (ahjo upgrade)",
        }
    );
    if let Some(last) = &record.last {
        let ago = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |now| now.as_secs())
            .saturating_sub(last.at);
        let when = match ago {
            0..120 => "just now".to_owned(),
            120..7200 => format!("{} minutes ago", ago / 60),
            _ => format!("{} hours ago", ago / 3600),
        };
        line.push_str(&match (&last.error, &last.version) {
            (Some(error), _) => format!(
                " The last update, {when}, failed: {} ({}).",
                error.message, error.code
            ),
            (None, Some(version)) => format!(" Last checked {when}: {} {version}.", last.outcome),
            (None, None) => format!(" Last checked {when}: {}.", last.outcome),
        });
    }
    Some((
        line,
        serde_json::to_value(&record).expect("a record is JSON"),
    ))
}
