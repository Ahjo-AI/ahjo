//! `ahjo install`, `ahjo upgrade` and `ahjo uninstall`: this machine's node
//! as a systemd user unit (Linux and WSL). With a product's name, install
//! and uninstall set up one instance of Ahjo Desk or Ahjo Brain instead
//! ([`product`]), and `ahjo installed` lists all of them ([`installed`]).
//!
//! They live in the binary, not in an area: they put the binary itself in
//! place and run it, before any node exists or while the node they replace
//! stops, so no node area can own them. For the same reason they are CLI
//! verbs and no MCP tool: an upgrade run by the node being upgraded would
//! be stopped by its own restart, and its caller would lose the answer.
//!
//! Sessions survive both: tmux holds them, and the unit's
//! `KillMode=process` lets a restart signal only the node.

mod apps;
mod installed;
mod product;
mod release;
mod unit;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use ahjo_core::Error;
use ahjo_node_kit::identity::{Environment, Identity};
use ahjo_node_kit::{Config, NodeClient, config};
use axum::http::Method;
use serde_json::{Value, json};

pub use installed::HELP as INSTALLED_HELP;
pub use product::{
    INSTALL_HELP as PRODUCT_INSTALL_HELP, INSTALL_USAGE as PRODUCT_INSTALL_USAGE,
    UNINSTALL_HELP as PRODUCT_UNINSTALL_HELP, UNINSTALL_USAGE as PRODUCT_UNINSTALL_USAGE,
};
pub use unit::Unit;

pub const INSTALL_USAGE: &str = "usage: ahjo install [--from file] [--app file] [--root dir] \
[--unit name] [--unit-dir dir] [--listen addr:port] [--config file] [--timeout seconds] [--json]";
pub const UPGRADE_USAGE: &str = "usage: ahjo upgrade [--from file] [--app file] \
[--release latest|version] [--windows-apps dir] [--unit name] [--unit-dir dir] [--timeout seconds] [--json]";

pub const UNINSTALL_USAGE: &str = "usage: ahjo uninstall [--unit name] [--unit-dir dir] [--json]";

pub const INSTALL_HELP: &str = "usage: ahjo install [--from file] [--app file] [--root dir] \
[--unit name] [--unit-dir dir] [--listen addr:port] [--config file] [--timeout seconds] [--json]
Put this build in place as a systemd user unit, enable it and start it, then
wait until the node answers as this build. Linux and WSL. Run again it changes
only what differs. A unit already running another build is refused: ahjo
upgrade replaces a running node. The unit starts with this command's PATH
(and AHJO_TMUX), which is where the node finds tmux and the agent programs.

  --from      file: the ahjo to install (default: the one running this)
  --app       file: an ahjo-swarm to put beside it
  --root      dir: binaries go in <root>/bin (default ~/.local)
  --unit      name: the unit is <name>.service (default ahjo)
  --unit-dir  dir: where units live (default ~/.config/systemd/user)
  --listen    addr:port: where the node listens (default [node] listen in
              the config, or else this environment's port on 127.0.0.1)
  --config    file: a config other than ~/.config/ahjo/config.toml
  --timeout   seconds to wait for the node to answer (default 30)
  --json      the answer as JSON";

pub const UPGRADE_HELP: &str = "usage: ahjo upgrade [--from file] [--app file] \
[--release latest|version] [--windows-apps dir] [--unit name] [--unit-dir dir] [--timeout seconds] [--json]
Replace the installed build with this one and restart the node; run it from
the new build. Terminal sessions live on. A new build that does not answer in
time is taken out again and the previous one started, and the upgrade fails
with upgrade_failed. Where the node listens and what it reads stay as the
unit says: ahjo install changes those.

With --release the new build is a published release instead, ahjo and
ahjo-swarm both. Upgrading refuses a file whose signature does not match the
key this build carries, and changes nothing then. latest never goes back to
the installed version or an older one; name a version to do that.

The node hands its Windows apps to other machines (irm <node>/install.ps1 |
iex), and they update from it: --windows-apps gives the builds of the same
commit, which go in <root>/apps/windows/<version>. Run from the installed
build, it puts them beside that build and restarts nothing.

  --from      file: the ahjo to put in (default: the one running this)
  --app       file: an ahjo-swarm to put beside it
  --release   latest, or a version such as 0.2.0: the release to put in
              (downloaded with curl from Ahjo's GitHub releases)
  --windows-apps
              dir: holding ahjo-swarm.exe, ahjo-brain.exe, ahjo-desk.exe and
              ahjo.exe built from this build's commit
  --unit      name: the unit is <name>.service (default ahjo)
  --unit-dir  dir: where units live (default ~/.config/systemd/user)
  --timeout   seconds to wait for the node to answer (default 30)
  --json      the answer as JSON";

pub const UNINSTALL_HELP: &str = "usage: ahjo uninstall [--unit name] [--unit-dir dir] [--json]
Stop and disable the unit, and remove it and the binaries ahjo install put
in place. Terminal sessions live on in tmux, and the node's config and state
(~/.config/ahjo) stay: remove that folder yourself for a clean slate.

  --unit      name: the unit is <name>.service (default ahjo)
  --unit-dir  dir: where units live (default ~/.config/systemd/user)
  --json      the answer as JSON";

/// Where an install lives and how it is reached.
struct Flags {
    from: Option<PathBuf>,
    app: Option<PathBuf>,
    release: Option<release::Wanted>,
    windows_apps: Option<PathBuf>,
    root: Option<PathBuf>,
    unit: String,
    unit_dir: Option<PathBuf>,
    listen: Option<String>,
    config: Option<PathBuf>,
    timeout: Duration,
    json: bool,
}

/// Runs `ahjo install`, `upgrade` or `uninstall` (`verb`) with `args`, printing
/// what it did, or its error as `{code, message}`. Answers the exit code.
pub async fn run(verb: &str, args: &[String]) -> i32 {
    let json = args.iter().any(|a| a == "--json");
    let names_product = args.first().is_some_and(|word| !word.starts_with("--"));
    let done = match parse(verb, args) {
        _ if verb == "installed" => installed::list(args).await,
        _ if names_product && verb != "upgrade" => product::run(verb, args).await,
        Ok(flags) if verb == "install" => install(&flags).await,
        Ok(flags) if verb == "uninstall" => uninstall(&flags),
        Ok(flags) => upgrade(&flags).await,
        Err(error) => Err(error),
    };
    match done {
        Ok(report) if json => {
            println!("{}", serde_json::to_string_pretty(&report).unwrap());
            0
        }
        Ok(report) => {
            println!("{}", report["summary"].as_str().unwrap_or_default());
            0
        }
        Err(error) => {
            match json {
                true => eprintln!("{}", json!({ "error": error })),
                false => eprintln!("ahjo {verb}: {error}"),
            }
            // As every ahjo command: 2 when the command line was wrong.
            if error.code == "bad_arguments" { 2 } else { 1 }
        }
    }
}

fn parse(verb: &str, args: &[String]) -> Result<Flags, Error> {
    let usage = match verb {
        "install" => INSTALL_USAGE,
        "uninstall" => UNINSTALL_USAGE,
        _ => UPGRADE_USAGE,
    };
    let bad = |why: String| Error::new("bad_arguments", format!("{why}\n{usage}"));
    let mut flags = Flags {
        from: None,
        app: None,
        release: None,
        windows_apps: None,
        root: None,
        unit: "ahjo".into(),
        unit_dir: None,
        listen: None,
        config: None,
        timeout: Duration::from_secs(30),
        json: false,
    };
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        if flag == "--json" {
            flags.json = true;
            continue;
        }
        if flag == "--windows-apps" && verb != "upgrade" {
            return Err(bad(format!("{flag}: ahjo upgrade puts the apps in place")));
        }
        if flag == "--release" && verb != "upgrade" {
            return Err(bad(format!("{flag}: ahjo upgrade puts a release in")));
        }
        let only_install = matches!(flag.as_str(), "--root" | "--listen" | "--config");
        if only_install && verb != "install" {
            return Err(bad(format!(
                "{flag}: ahjo upgrade keeps what the unit says; ahjo install changes it"
            )));
        }
        if verb == "uninstall" && !matches!(flag.as_str(), "--unit" | "--unit-dir") {
            return Err(bad(format!("unknown flag {flag}")));
        }
        if !flag.starts_with("--") {
            return Err(bad(format!("unexpected {flag}")));
        }
        let value = args
            .next()
            .ok_or_else(|| bad(format!("{flag} needs a value")))?;
        match flag.as_str() {
            "--from" => flags.from = Some(value.into()),
            "--app" => flags.app = Some(value.into()),
            "--windows-apps" => flags.windows_apps = Some(value.into()),
            "--release" => flags.release = Some(release::Wanted::parse(value).map_err(bad)?),
            "--root" => flags.root = Some(value.into()),
            "--unit" => flags.unit = value.clone(),
            "--unit-dir" => flags.unit_dir = Some(value.into()),
            "--listen" => flags.listen = Some(value.clone()),
            "--config" => flags.config = Some(value.into()),
            "--timeout" => {
                let seconds: f64 = value
                    .parse()
                    .map_err(|_| bad(format!("--timeout {value}: not a number of seconds")))?;
                flags.timeout = Duration::from_secs_f64(seconds);
            }
            _ => return Err(bad(format!("unknown flag {flag}"))),
        }
    }
    if flags.release.is_some() && (flags.from.is_some() || flags.app.is_some()) {
        return Err(bad(
            "--release brings its own ahjo and ahjo-swarm: give it without --from and --app".into(),
        ));
    }
    if flags.release.is_some() && flags.windows_apps.is_some() {
        return Err(bad(
            "--release and --windows-apps go one at a time: upgrade to the release, then run \
             its ahjo upgrade --windows-apps"
                .into(),
        ));
    }
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@');
    if flags.unit.is_empty() || !flags.unit.chars().all(plain) {
        return Err(bad(format!(
            "--unit {}: a unit name is letters, digits and -_.@",
            flags.unit
        )));
    }
    Ok(flags)
}

fn linux_only() -> Result<(), Error> {
    if cfg!(target_os = "linux") {
        Ok(())
    } else {
        Err(Error::new(
            "unsupported",
            "ahjo install and upgrade run the node as a systemd user unit, on Linux and WSL",
        ))
    }
}

fn home() -> Result<PathBuf, Error> {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| Error::new("no_home", "HOME is not set"))
}

/// The unit file: `<unit-dir>/<unit>.service`, the unit dir being
/// `$XDG_CONFIG_HOME/systemd/user` or `~/.config/systemd/user`.
fn unit_file(flags: &Flags) -> Result<PathBuf, Error> {
    Ok(unit_dir(flags.unit_dir.as_deref())?.join(format!("{}.service", flags.unit)))
}

/// Where units live: `given`, or else `$XDG_CONFIG_HOME/systemd/user` or
/// `~/.config/systemd/user`.
fn unit_dir(given: Option<&Path>) -> Result<PathBuf, Error> {
    Ok(match given {
        Some(dir) => dir.to_owned(),
        None => match std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
            Some(config) => PathBuf::from(config).join("systemd/user"),
            None => home()?.join(".config/systemd/user"),
        },
    })
}

/// The build to install: `--from`, or the `ahjo` running this command.
fn source(flags: &Flags) -> Result<PathBuf, Error> {
    let from = match &flags.from {
        Some(from) => from.clone(),
        None => std::env::current_exe()
            .map_err(|e| Error::new("io", format!("finding the running ahjo: {e}")))?,
    };
    std::fs::canonicalize(&from)
        .map_err(|e| Error::new("no_binary", format!("{}: {e}", from.display())))
}

/// What `binary --version` says it is. Also proves the file runs.
fn version_of(binary: &Path) -> Result<String, Error> {
    version_of_program(binary, "ahjo")
}

/// What `binary --version` says it is, as `<program> <version>`.
fn version_of_program(binary: &Path, program: &str) -> Result<String, Error> {
    let unrunnable = |why: String| {
        Error::new(
            "binary_unrunnable",
            format!("{} --version: {why}", binary.display()),
        )
    };
    let output = Command::new(binary)
        .arg("--version")
        .output()
        .map_err(|e| unrunnable(e.to_string()))?;
    let text = String::from_utf8_lossy(&output.stdout);
    match text
        .trim()
        .strip_prefix(program)
        .and_then(|rest| rest.strip_prefix(' '))
    {
        Some(version) if output.status.success() => Ok(version.to_owned()),
        _ => Err(unrunnable(format!(
            "answered {:?} ({})",
            text.trim(),
            output.status
        ))),
    }
}

/// `systemctl --user <args>`, the `systemctl` on PATH. Answers its stdout;
/// a failure is `systemctl_failed` with what it said.
fn systemctl(args: &[&str]) -> Result<String, Error> {
    let output = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .output()
        .map_err(|e| Error::new("systemctl_failed", format!("running systemctl: {e}")))?;
    if !output.status.success() {
        return Err(Error::new(
            "systemctl_failed",
            format!(
                "systemctl --user {}: {} {}",
                args.join(" "),
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// `active`, `inactive`, `failed`, `activating`... as systemd says. Not
/// an error when it is not active.
fn state(service: &str) -> String {
    Command::new("systemctl")
        .args(["--user", "is-active", service])
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .ok()
        .filter(|state| !state.is_empty())
        .unwrap_or_else(|| "unknown".into())
}

fn io(what: &str, path: &Path, error: std::io::Error) -> Error {
    Error::new("io", format!("{what} {}: {error}", path.display()))
}

/// Puts `from`'s bytes at `to` whole: written beside it, then renamed over
/// it, so `to` is never missing or partial and a node running the old file
/// keeps running it.
fn place(from: &Path, to: &Path) -> Result<(), Error> {
    let dir = to.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| io("creating", dir, e))?;
    let name = to.file_name().unwrap_or_default().to_string_lossy();
    let next = dir.join(format!(".{name}.{}.new", std::process::id()));
    std::fs::copy(from, &next)
        .map_err(|e| io(&format!("copying {} to", from.display()), &next, e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&next, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| io("making executable", &next, e))?;
    }
    std::fs::rename(&next, to).map_err(|e| {
        let _ = std::fs::remove_file(&next);
        io("replacing", to, e)
    })
}

fn same_bytes(a: &Path, b: &Path) -> bool {
    match (std::fs::read(a), std::fs::read(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn write_text(path: &Path, text: &str) -> Result<(), Error> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| io("creating", dir, e))?;
    let next = path.with_extension(format!("{}.new", std::process::id()));
    std::fs::write(&next, text).map_err(|e| io("writing", &next, e))?;
    std::fs::rename(&next, path).map_err(|e| io("writing", path, e))
}

/// Where to reach a node listening on `listen`: loopback for a wildcard.
fn health_url(listen: &str) -> String {
    let address = match listen.rsplit_once(':') {
        Some(("0.0.0.0", port)) => format!("127.0.0.1:{port}"),
        Some(("[::]", port)) => format!("[::1]:{port}"),
        _ => listen.to_owned(),
    };
    format!("http://{address}/")
}

/// The unit's main process id as systemd says, 0 when it runs none.
fn main_pid(service: &str) -> Result<u64, String> {
    let said = systemctl(&["show", "--property=MainPID", "--value", service])
        .map_err(|e| format!("reading {service}'s main process failed: {}", e.message))?;
    said.parse()
        .map_err(|_| format!("systemctl gave {service}'s main process as {said:?}"))
}

/// Whose answer a health check took.
#[derive(Debug, PartialEq)]
enum Answered {
    /// The unit's own process.
    Unit,
    /// A build from before `/api/health` said its process: taken on its
    /// version alone.
    VersionAlone,
}

/// Waits until the node on `listen` answers `/api/health` as `version`
/// (any version when `None`) from the unit's own process, so another node
/// holding the port is not taken for it. Only a rollback to a build from
/// before `/api/health` said its process takes it on its version alone
/// (`version_alone`). On timeout, says what it saw last and the unit's
/// state.
async fn healthy(
    listen: &str,
    version: Option<&str>,
    version_alone: bool,
    service: &str,
    timeout: Duration,
) -> Result<Answered, String> {
    answers(listen, None, version, version_alone, service, timeout).await
}

/// [`healthy`] for the server of a product's instance: it answers as that
/// `(product, instance)` too.
async fn answers(
    listen: &str,
    server: Option<(&str, &str)>,
    version: Option<&str>,
    version_alone: bool,
    service: &str,
    timeout: Duration,
) -> Result<Answered, String> {
    let what = if server.is_some() { "server" } else { "node" };
    let client = NodeClient::new(Some(&health_url(listen))).map_err(|e| format!("{e:#}"))?;
    let deadline = Instant::now() + timeout;
    // What a node last answered. A busy machine's later silence must not
    // hide it: the answer says why the wait failed, the silence does not.
    let mut said_last: Option<String> = None;
    loop {
        let asked = client.request(Method::GET, "/api/health", None, None);
        let heard = match tokio::time::timeout(Duration::from_secs(2), asked).await {
            Ok(Ok((health, _))) => {
                let answered = health["version"].as_str().unwrap_or("none");
                let named = (health["product"].as_str()).zip(health["instance"].as_str());
                Ok(if server.is_some() && named != server {
                    format!(
                        "another server answers on it: {}",
                        named.map_or("not a product's".into(), |(p, i)| format!("{p}/{i}"))
                    )
                } else if health["status"] == "ok" && version.is_none_or(|v| v == answered) {
                    match (health["pid"].as_u64(), main_pid(service)) {
                        (None, _) if version_alone => return Ok(Answered::VersionAlone),
                        (None, _) => format!(
                            "a node answers as version {answered} without its process, \
                             so it cannot be told from another node"
                        ),
                        (Some(_), Err(why)) => why,
                        (Some(pid), Ok(unit)) if pid == unit => return Ok(Answered::Unit),
                        (Some(pid), Ok(unit)) => format!(
                            "another node answers on it, process {pid}, not {service}'s ({unit})"
                        ),
                    }
                } else {
                    format!(
                        "it answers as version {answered}, status {}",
                        health["status"]
                    )
                })
            }
            Ok(Err(error)) => Err(format!("{error:#}")),
            Err(_) => Err("/api/health did not answer within 2 s".to_owned()),
        };
        let last = match heard {
            Ok(said) => said_last.insert(said).clone(),
            Err(silence) => match &said_last {
                Some(said) => format!("{said}, then {silence}"),
                None => silence,
            },
        };
        if Instant::now() >= deadline {
            return Err(format!(
                "no healthy {what} on {listen} within {:.0?}: {last}; {service} is {}",
                timeout,
                state(service)
            ));
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Checks that the node on `listen` hands out `version`'s Windows apps, as
/// another machine asks for them.
async fn served(listen: &str, version: &str) -> Result<(), Error> {
    let not = |why: String| {
        Error::new(
            "apps_not_served",
            format!("the node on {listen} does not hand out the Windows apps: {why}"),
        )
    };
    let client = NodeClient::new(Some(&health_url(listen))).map_err(|e| not(format!("{e:#}")))?;
    let (manifest, _) = client
        .request(Method::GET, "/apps/windows", None, None)
        .await
        .map_err(|e| not(format!("{e:#}")))?;
    match manifest["version"].as_str() {
        Some(v) if v == version => Ok(()),
        other => Err(not(format!("it answers {}", other.unwrap_or("no version")))),
    }
}

/// The app's place beside the installed `ahjo`.
fn app_path(binary: &Path) -> PathBuf {
    binary.with_file_name("ahjo-swarm")
}

fn previous(path: &Path) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!("{name}.previous"))
}

async fn install(flags: &Flags) -> Result<Value, Error> {
    linux_only()?;
    let from = source(flags)?;
    let version = version_of(&from)?;
    let root = match &flags.root {
        Some(root) => root.clone(),
        None => home()?.join(".local"),
    };
    let binary = root.join("bin/ahjo");
    let config_file = match &flags.config {
        Some(file) => std::path::absolute(file).map_err(|e| io("finding", file, e))?,
        None => Identity::config_dir()
            .map_err(|e| Error::new("no_home", format!("{e:#}")))?
            .join(config::FILE),
    };
    let listen = match &flags.listen {
        Some(listen) => listen.clone(),
        None => Config::load(&config_file)?
            .node()?
            .address(Environment::detect())?,
    };
    let mut environment = Vec::new();
    for name in ["PATH", "AHJO_TMUX"] {
        if let Some(value) = std::env::var_os(name).filter(|v| !v.is_empty()) {
            environment.push((name.to_owned(), value.to_string_lossy().into_owned()));
        }
    }
    let text = Unit {
        binary: binary.clone(),
        listen: listen.clone(),
        config: flags.config.as_ref().map(|_| config_file.clone()),
        environment,
    }
    .render();
    let unit_file = unit_file(flags)?;
    let service = format!("{}.service", flags.unit);

    let mut copies = vec![(from.clone(), binary.clone())];
    if let Some(app) = &flags.app {
        copies.push((app.clone(), app_path(&binary)));
    }
    let binaries_changed = copies.iter().any(|(from, to)| !same_bytes(from, to));
    let unit_changed = std::fs::read_to_string(&unit_file).ok().as_deref() != Some(&text);
    let was = state(&service);
    if was == "active" && binaries_changed {
        return Err(Error::new(
            "install_running",
            format!(
                "{service} is running another build at {}; ahjo upgrade replaces a running \
                 node and puts it back if the new one fails",
                binary.display()
            ),
        ));
    }
    let mut did = Vec::new();
    if binaries_changed {
        for (from, to) in &copies {
            place(from, to)?;
            did.push(format!("put {} at {}", from.display(), to.display()));
        }
    }
    if unit_changed {
        write_text(&unit_file, &text)?;
        systemctl(&["daemon-reload"])?;
        did.push(format!("wrote {}", unit_file.display()));
    }
    systemctl(&["enable", "--quiet", &service])?;
    if was != "active" {
        systemctl(&["start", &service])?;
        did.push(format!("started {service}"));
    } else if unit_changed {
        systemctl(&["restart", &service])?;
        did.push(format!("restarted {service} with the new unit"));
    }
    healthy(&listen, Some(&version), false, &service, flags.timeout)
        .await
        .map_err(|why| {
            Error::new(
                "install_unhealthy",
                format!(
                    "{service} is installed and enabled, but {why}. \
                     See journalctl --user -u {service}"
                ),
            )
        })?;
    let config_note = if config_file.exists() {
        "its settings"
    } else {
        "not there yet; the node runs with defaults until it is"
    };
    let summary = format!(
        "{}\nAhjo {version} serves on {listen} as {service} ({}).\nBinaries: {}\nConfig: {} ({config_note})",
        if did.is_empty() {
            "Already installed; nothing changed.".to_owned()
        } else {
            did.join("\n")
        },
        unit_file.display(),
        copies
            .iter()
            .map(|(_, to)| to.display().to_string())
            .collect::<Vec<_>>()
            .join(", "),
        config_file.display(),
    );
    Ok(json!({
        "summary": summary,
        "changed": !did.is_empty(),
        "version": version,
        "unit": service,
        "unit_file": unit_file,
        "listen": listen,
        "binary": binary,
        "config": config_file,
    }))
}

async fn upgrade(flags: &Flags) -> Result<Value, Error> {
    linux_only()?;
    let unit_file = unit_file(flags)?;
    let service = format!("{}.service", flags.unit);
    let text = std::fs::read_to_string(&unit_file).map_err(|e| {
        Error::new(
            "not_installed",
            format!(
                "reading {}: {e}; ahjo install puts the node in place first",
                unit_file.display()
            ),
        )
    })?;
    let unit = Unit::parse(&text, &unit_file)?;
    let binary = unit.binary.clone();
    // A release is fetched and checked whole before anything is touched,
    // and its files stay until the upgrade is over.
    let release = match &flags.release {
        None => None,
        Some(wanted) => {
            let installed = version_of(&binary).ok();
            let beside = binary.parent().unwrap_or(Path::new("."));
            match release::fetch(wanted, installed.as_deref(), beside)? {
                release::Fetched::Ready(release) => Some(release),
                release::Fetched::Current { release } => {
                    return Ok(json!({
                        "summary": format!(
                            "{service} runs {}, of the latest release {release}; nothing changed. \
                             Name the version to put it in again.",
                            installed.as_deref().unwrap_or(&release)
                        ),
                        "changed": false,
                        "version": installed,
                        "release": release,
                        "unit": service,
                        "listen": unit.listen,
                    }));
                }
            }
        }
    };
    let (from, app) = match &release {
        Some(release) => (release.ahjo.clone(), release.app.clone()),
        None => (source(flags)?, flags.app.clone()),
    };
    let apps_dir = ahjo_node_kit::serve::apps::beside(&binary)
        .ok_or_else(|| Error::new("io", format!("{} has no root folder", binary.display())))?;
    if std::fs::canonicalize(&binary).is_ok_and(|installed| installed == from) {
        // Only the apps, beside the build the node runs.
        let Some(windows) = &flags.windows_apps else {
            return Err(Error::new(
                "upgrade_same_binary",
                format!(
                    "{} is the installed binary; run the new build's ahjo upgrade, or give --from",
                    from.display()
                ),
            ));
        };
        let version = version_of(&from)?;
        let put = apps::put(windows, &apps_dir, &version)?;
        apps::prune(&apps_dir, &version)?;
        served(&unit.listen, &version).await?;
        return Ok(json!({
            "summary": format!(
                "Put the Windows apps of {version} in {}; the node hands them out.",
                put.display()
            ),
            "version": version,
            "unit": service,
            "listen": unit.listen,
            "windows_apps": put,
        }));
    }
    let version = version_of(&from)?;
    // The build it replaces, which a failed upgrade puts back. It need not
    // run: then a put-back node is healthy at any version.
    let old_version = version_of(&binary).ok();
    let windows_apps = match &flags.windows_apps {
        Some(windows) => Some(apps::put(windows, &apps_dir, &version)?),
        None => None,
    };
    let mut copies = vec![(from.clone(), binary.clone())];
    if let Some(app) = &app {
        copies.push((app.clone(), app_path(&binary)));
    }
    let mut kept = Vec::new();
    for (_, to) in &copies {
        if to.exists() {
            place(to, &previous(to))?;
            kept.push(to.clone());
        }
    }
    for (from, to) in &copies {
        place(from, to)?;
    }
    let restarted = systemctl(&["restart", &service]).map_err(|e| e.message);
    let failed = match restarted {
        Ok(_) => healthy(&unit.listen, Some(&version), false, &service, flags.timeout)
            .await
            .err(),
        Err(why) => Some(why),
    };
    let Some(why) = failed else {
        let from_version = old_version.as_deref().unwrap_or("an unknown build");
        // The new build is healthy, so nothing can need the old one again.
        for to in &kept {
            std::fs::remove_file(previous(to)).map_err(|e| io("removing", &previous(to), e))?;
        }
        let mut summary = format!(
            "Upgraded {service} from {from_version} to {version}; it serves on {}.",
            unit.listen
        );
        if let Some(release) = &release {
            summary.insert_str(
                0,
                &format!(
                    "Release {} matched its signature and checksums.\n",
                    release.version
                ),
            );
        }
        if let Some(put) = &windows_apps {
            apps::prune(&apps_dir, &version)?;
            served(&unit.listen, &version)
                .await
                .map_err(|e| Error::new(e.code, format!("{summary} But {}", e.message)))?;
            summary.push_str(&format!(
                "\nIt hands out the Windows apps of {version} from {}.",
                put.display()
            ));
        }
        return Ok(json!({
            "summary": summary,
            "version": version,
            "previous": old_version,
            "release": release.as_ref().map(|release| &release.version),
            "unit": service,
            "listen": unit.listen,
            "binary": binary,
            "windows_apps": windows_apps,
        }));
    };
    if windows_apps.is_some() {
        apps::remove(&apps_dir, &version);
    }
    // Put the previous build back and start it again, with the stored
    // relay files the new one upgraded as that build wrote them: it does
    // not read a newer schema. The new one is stopped first, so it does
    // not upgrade them again.
    let mut put_back = systemctl(&["stop", &service]).map(drop);
    for to in &kept {
        put_back = put_back.and_then(|()| place(&previous(to), to));
    }
    // An ahjo-swarm the upgrade put where there was none goes again.
    let placed_app = app_path(&binary);
    if app.is_some() && !kept.contains(&placed_app) {
        put_back = put_back.and_then(|()| match std::fs::remove_file(&placed_app) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(io("removing", &placed_app, e))
            }
            _ => Ok(()),
        });
    }
    // The files are put back as well as they can be, but a file that will
    // not go back never keeps the previous build from starting: it is said.
    let (mut files_back, mut files_failed) = (0, None);
    if put_back.is_ok() {
        let files = Identity::config_dir()
            .map_err(|e| Error::new("no_home", format!("{e:#}")))
            .and_then(|dir| ahjo_relays::put_back_upgrades(&dir));
        match files {
            Ok(n) => files_back = n,
            Err(e) => files_failed = Some(e.message),
        }
    }
    let files_said = match &files_failed {
        None => String::new(),
        Some(e) => format!(
            " The stored relay files it had upgraded were not put back ({e}): \
             the previous build may not read them."
        ),
    };
    let back = match put_back {
        Ok(()) => match systemctl(&["start", &service]) {
            Ok(_) => {
                healthy(
                    &unit.listen,
                    old_version.as_deref(),
                    true,
                    &service,
                    flags.timeout,
                )
                .await
            }
            Err(error) => Err(error.message),
        },
        Err(error) => Err(error.message),
    };
    let old = old_version.as_deref().unwrap_or("the previous build");
    Err(match back {
        Ok(answered) => Error::new(
            "upgrade_failed",
            format!(
                "the new build {version} failed: {why}. Put {old} back at {}{}; it serves again \
                 on {}{}. See journalctl --user -u {service}",
                binary.display(),
                match files_back {
                    0 => String::new(),
                    n => format!(", with the {n} stored relay files the new build had upgraded"),
                },
                unit.listen,
                if answered == Answered::VersionAlone {
                    " (taken on its version alone: that build does not say its process)"
                } else {
                    ""
                }
            ) + &files_said,
        ),
        Err(again) => Error::new(
            "upgrade_rollback_failed",
            format!(
                "the new build {version} failed: {why}. Putting {old} back failed too: {again}. \
                 The previous binary is {}; see journalctl --user -u {service}",
                previous(&binary).display()
            ) + &files_said,
        ),
    })
}

/// Takes the unit and what `ahjo install` put in place away. Sessions are
/// tmux's and the config and state are the user's: both stay.
fn uninstall(flags: &Flags) -> Result<Value, Error> {
    linux_only()?;
    let unit_file = unit_file(flags)?;
    let service = format!("{}.service", flags.unit);
    let text = std::fs::read_to_string(&unit_file).map_err(|e| {
        Error::new(
            "not_installed",
            format!("reading {}: {e}; nothing to uninstall", unit_file.display()),
        )
    })?;
    // Only a unit that runs `ahjo serve` is ours to take away.
    let unit = Unit::parse(&text, &unit_file);
    if let Err(error) = &unit
        && error.code != "unit_kills_sessions"
    {
        return Err(Error::new(
            "unit_unreadable",
            format!("{}; remove it by hand if it is yours", error.message),
        ));
    }
    let mut did = Vec::new();
    if state(&service) == "active" {
        systemctl(&["stop", &service])?;
        did.push(format!("stopped {service}"));
    }
    systemctl(&["disable", "--quiet", &service])?;
    std::fs::remove_file(&unit_file).map_err(|e| io("removing", &unit_file, e))?;
    systemctl(&["daemon-reload"])?;
    did.push(format!("removed {}", unit_file.display()));
    let mut removed = Vec::new();
    if let Ok(unit) = &unit {
        let app = app_path(&unit.binary);
        for path in [
            unit.binary.clone(),
            previous(&unit.binary),
            app.clone(),
            previous(&app),
        ] {
            match std::fs::remove_file(&path) {
                Ok(()) => removed.push(path),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(io("removing", &path, e)),
            }
        }
        // The apps it handed out, which an upgrade put beside it.
        if let Some(apps) = ahjo_node_kit::serve::apps::beside(&unit.binary)
            && apps.is_dir()
        {
            std::fs::remove_dir_all(&apps).map_err(|e| io("removing", &apps, e))?;
            removed.push(apps);
        }
        // The folder too, when the install was all it held.
        if let Some(dir) = unit.binary.parent() {
            let _ = std::fs::remove_dir(dir);
        }
    }
    for path in &removed {
        did.push(format!("removed {}", path.display()));
    }
    let kept = Identity::config_dir()
        .map(|dir| dir.display().to_string())
        .unwrap_or_else(|_| "~/.config/ahjo".into());
    let summary = format!(
        "{}\nKept: every tmux session, and the node's config and state in {kept}.",
        did.join("\n")
    );
    Ok(json!({
        "summary": summary,
        "unit": service,
        "unit_file": unit_file,
        "removed": removed,
        "kept": kept,
    }))
}
