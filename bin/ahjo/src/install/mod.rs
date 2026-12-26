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

mod app_address;
mod apps;
mod connect;
mod follow;
mod halfway;
mod installed;
mod model;
mod placed;
mod product;
mod release;
mod unit;
mod upgrade;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use ahjo_core::{ClosedArea, Error};
use ahjo_node_kit::identity::{Environment, Identity};
use ahjo_node_kit::{Config, NodeClient, config};
use axum::http::Method;
use serde_json::{Value, json};

/// How long install and upgrade wait for a server to answer when
/// `--timeout` does not say, and the least an upgrade waits for a server it
/// puts back: that build ran here before, so only a slow machine keeps it
/// from answering, and giving up on it leaves the machine without a server.
const WAIT: Duration = Duration::from_secs(30);

pub use connect::HELP as CONNECT_HELP;
pub use installed::HELP as INSTALLED_HELP;
pub use product::{
    INSTALL_HELP as PRODUCT_INSTALL_HELP, INSTALL_USAGE as PRODUCT_INSTALL_USAGE,
    UNINSTALL_HELP as PRODUCT_UNINSTALL_HELP, UNINSTALL_USAGE as PRODUCT_UNINSTALL_USAGE,
};
pub use unit::Unit;

pub const INSTALL_USAGE: &str = "usage: ahjo install [--from file] [--app file] [--follow node] \
[--root dir] [--unit name] [--unit-dir dir] [--listen addr:port] [--config file] [--timeout seconds] [--json]";
pub const UPGRADE_USAGE: &str = "usage: ahjo upgrade [swarm|desk|brain] [--from file] [--app file] \
[--release latest|version] [--windows-apps dir] [--automatic on|off] [--watch] [--unit name] \
[--unit-dir dir] [--timeout seconds] [--json]";

pub const UNINSTALL_USAGE: &str = "usage: ahjo uninstall [--unit name] [--unit-dir dir] [--json]";

pub const INSTALL_HELP: &str = "usage: ahjo install [--from file] [--app file] [--follow node] \
[--root dir] [--unit name] [--unit-dir dir] [--listen addr:port] [--config file] [--timeout seconds] [--json]
Put this build in place as a systemd user unit, enable it and start it, then
wait until the node answers as this build. Linux and WSL. Run again it changes
only what differs. A unit already running another build is refused: ahjo
upgrade replaces a running node. The unit starts with this command's PATH
(and AHJO_TMUX), which is where the node finds tmux and the agent programs,
and with its XDG_DATA_HOME (else ~/.local/share), in which it keeps the
builds it hands out (ahjo/apps there, unless [node] apps names another
folder).
With Ahjo Brain \"main\" installed here, the node uses it, connected once
(ahjo connect swarm off undoes it).

With --follow this machine follows another node on the tailnet: it installs
that node's own build instead of this one, checked file by file against the
node's manifest, and from then on updates by itself whenever the node runs
another build (unit <unit>-follow). Only the peer Tailscale names as that
node at enrollment is taken for it. Without --follow, the node hands out the
build it runs to the machines that follow it.

  --from      file: the ahjo to install (default: the one running this)
  --app       file: an ahjo-swarm to put beside it
  --follow    node: http://<name>:<port> of the node to follow
  --root      dir: binaries go in <root>/bin (default ~/.local)
  --unit      name: the unit is <name>.service (default ahjo)
  --unit-dir  dir: where units live (default ~/.config/systemd/user)
  --listen    addr:port: where the node listens (default [node] listen in
              the config, or else this environment's port on 127.0.0.1)
  --config    file: a config other than ~/.config/ahjo/config.toml
  --timeout   seconds to wait for the node to answer (default 30)
  --json      the answer as JSON";

pub const UPGRADE_HELP: &str = "usage: ahjo upgrade [swarm|desk|brain] [--from file] [--app file] \
[--release latest|version] [--windows-apps dir] [--unit name] [--unit-dir dir] [--timeout seconds] [--json]
Replace everything ahjo install set up here with the new build, and restart
what runs: Swarm's node and each instance of Ahjo Desk and Ahjo Brain. Run
it from the new build. Name swarm, desk or brain to upgrade that one alone.
Terminal sessions live on. Each restarted server must answer as its new
build in time; if any step fails, every one is put back as it was and
started again, and the upgrade fails with upgrade_failed. If putting one
back fails too, it fails with upgrade_rollback_failed and says what state
each is in. Stopping the command (Ctrl+C, SIGTERM, SIGHUP) puts everything
back too, until every server has answered as its new build; after that it
finishes. After one that was killed outright, or a machine that went down,
the next ahjo upgrade, install or uninstall first puts the old build back,
or finishes one that had held, and says so; run from the installed ahjo with
no build named, ahjo upgrade does only that. Where each listens and what it reads stay as ahjo install wrote
them. A server with no connection yet to an app of its name here is
connected, as ahjo install does; one there is, on or off, stays.

The new desk and brain are the programs beside the new ahjo, or with desk
or brain named, --from, and their apps are ahjo-desk and ahjo-brain beside
those. Without Swarm's node here, ahjo itself is replaced with them. A product installed here whose new program is
missing is refused before anything changes. A server that cannot read the
data the new build wrote is not counted as put back: its data is left as
it is, and the error names the build that reads it.

With --release the new build is a published release instead: ahjo,
ahjo-swarm, and desk and brain with their apps where it carries them. Upgrading refuses a
file whose signature does not match the key this build carries, and changes
nothing then. latest never goes back to the installed version or an older
one; name a version to do that.

On a machine that follows a node (ahjo install --follow), the new build is
that node's, unless --from, --app or --release names another: each file is
checked against the node's manifest, and only the peer enrolled as the node
is asked. It does so by itself too; --automatic off stops that here, and on
starts it again. --watch is what does it: it updates now, then whenever the
node offers another build, until stopped.

A node that replaces its own ahjo hands the programs it put in to the
machines following it.

The node hands its Windows apps to other machines (irm <node>/install.ps1 |
iex), and they update from it: --windows-apps gives the builds of the same
commit, which go in <apps>/windows/<version>, <apps> being [node] apps or
ahjo/apps in $XDG_DATA_HOME (~/.local/share). Run from the installed
build, it puts them in place for that build and restarts nothing.

  --from      file: the ahjo to put in (default: the one running this); with
              desk or brain named, that program
  --app       file: an ahjo-swarm to put beside it
  --release   latest, or a version such as 0.2.0: the release to put in
              (downloaded with curl from Ahjo's GitHub releases)
  --automatic on|off: whether this machine updates by itself from the node
              it follows
  --watch     update from the node now and whenever it changes
  --windows-apps
              dir: holding ahjo-swarm.exe, ahjo-brain.exe, ahjo-desk.exe and
              ahjo.exe built from this build's commit
  --unit      name: Swarm's unit is <name>.service (default ahjo)
  --unit-dir  dir: where units live (default ~/.config/systemd/user)
  --timeout   seconds to wait for each server to answer (default 30); one
              put back after a failure is waited for at least 30
  --json      the answer as JSON";

pub const UNINSTALL_HELP: &str = "usage: ahjo uninstall [--unit name] [--unit-dir dir] [--json]
Stop and disable the unit, and remove it and the binaries ahjo install put
in place, and what follows another node, if this machine does. Terminal sessions live on in tmux, and the node's config and state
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
    /// `install --follow`: the node to follow.
    follow: Option<String>,
    /// `upgrade --automatic on|off`.
    automatic: Option<bool>,
    /// `upgrade --watch`.
    watch: bool,
    root: Option<PathBuf>,
    unit: String,
    unit_dir: Option<PathBuf>,
    listen: Option<String>,
    config: Option<PathBuf>,
    timeout: Duration,
    json: bool,
}

impl Flags {
    /// Whether they say which build to put in.
    fn names_build(&self) -> bool {
        self.from.is_some()
            || self.app.is_some()
            || self.release.is_some()
            || self.windows_apps.is_some()
    }
}

/// Runs `ahjo install`, `upgrade` or `uninstall` (`verb`) with `args`, printing
/// what it did, or its error as `{code, message}`. Answers the exit code.
pub async fn run(verb: &str, args: &[String]) -> i32 {
    let json = args.iter().any(|a| a == "--json");
    let done = match put_right(verb, args, json).await {
        Err(error) => Err(error),
        Ok(Some(report)) => Ok(report),
        Ok(None) => named(verb, args).await,
    };
    let mended = halfway::mended();
    let done = match (done, &mended) {
        (Ok(mut report), Some(mended)) => {
            let summary = report["summary"].as_str().unwrap_or_default();
            report["summary"] = json!(format!("{mended}\n{summary}"));
            report["mended"] = json!(mended);
            Ok(report)
        }
        (Err(error), Some(mended)) => Err(Error::new(
            error.code,
            format!("{mended}\n{}", error.message),
        )),
        (done, None) => done,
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

fn names_product(args: &[String]) -> bool {
    args.first().is_some_and(|word| !word.starts_with("--"))
}

/// Runs the verb itself.
async fn named(verb: &str, args: &[String]) -> Result<Value, Error> {
    match verb {
        "installed" => return installed::list(args).await,
        "connect" => return connect::run(args).await,
        "upgrade" if names_product(args) => return upgrade_one(args).await,
        _ if names_product(args) => return product::run(verb, args).await,
        _ => {}
    }
    let flags = parse(verb, args)?;
    match verb {
        "install" => install(&flags).await,
        "uninstall" => uninstall(&flags),
        _ => upgrade(&flags, upgrade::Scope::All).await,
    }
}

/// Before a verb that changes what is installed: puts right an upgrade that
/// was stopped halfway ([`halfway`]). A command line that does not read is
/// refused as ever, with nothing done.
async fn put_right(verb: &str, args: &[String], json: bool) -> Result<Option<Value>, Error> {
    if !matches!(verb, "install" | "upgrade" | "uninstall") || !cfg!(target_os = "linux") {
        return Ok(None);
    }
    if verb == "upgrade" {
        let flags = match names_product(args) {
            true => parse_one(args).map(|(flags, _)| flags),
            false => parse(verb, args),
        };
        let Ok(flags) = flags else {
            return Ok(None);
        };
        return halfway::first(Some(&flags), json).await;
    }
    let reads = match names_product(args) {
        true => product::reads(verb, args),
        false => parse(verb, args).is_ok(),
    };
    match reads {
        true => halfway::first(None, json).await,
        false => Ok(None),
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
        follow: None,
        automatic: None,
        watch: false,
        root: None,
        unit: "ahjo".into(),
        unit_dir: None,
        listen: None,
        config: None,
        timeout: WAIT,
        json: false,
    };
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        if flag == "--json" {
            flags.json = true;
            continue;
        }
        if flag == "--watch" && verb == "upgrade" {
            flags.watch = true;
            continue;
        }
        if flag == "--follow" && verb != "install" {
            return Err(bad(format!(
                "{flag}: ahjo install --follow <node> makes this machine follow a node"
            )));
        }
        if matches!(flag.as_str(), "--automatic" | "--watch") && verb != "upgrade" {
            return Err(bad(format!("{flag} goes with ahjo upgrade")));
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
            "--follow" => flags.follow = Some(value.clone()),
            "--automatic" => {
                flags.automatic = Some(match value.as_str() {
                    "on" => true,
                    "off" => false,
                    _ => return Err(bad(format!("--automatic {value}: on or off"))),
                })
            }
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
    if flags.follow.is_some() && (flags.from.is_some() || flags.app.is_some()) {
        return Err(bad(
            "--follow installs the node's own build: give it without --from and --app".into(),
        ));
    }
    if (flags.automatic.is_some() || flags.watch) && flags.names_build() {
        return Err(bad(
            "--automatic and --watch are about the node this machine follows: give them alone"
                .into(),
        ));
    }
    if flags.automatic.is_some() && flags.watch {
        return Err(bad("--automatic and --watch go one at a time".into()));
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

/// `ahjo upgrade swarm|desk|brain ...`: one of them alone.
async fn upgrade_one(args: &[String]) -> Result<Value, Error> {
    let (flags, scope) = parse_one(args)?;
    upgrade(&flags, scope).await
}

fn parse_one(args: &[String]) -> Result<(Flags, upgrade::Scope), Error> {
    let bad = |why: String| Error::new("bad_arguments", format!("{why}\n{UPGRADE_USAGE}"));
    let (named, rest) = args.split_first().expect("a product is named");
    let scope = upgrade::Scope::named(named).ok_or_else(|| {
        bad(format!(
            "{named} is not installed by ahjo: swarm, desk or brain"
        ))
    })?;
    let flags = parse("upgrade", rest)?;
    if let upgrade::Scope::Product(product) = scope
        && let Some(flag) = (rest.iter())
            .find(|word| matches!(word.as_str(), "--app" | "--windows-apps" | "--unit"))
    {
        return Err(bad(format!("{flag} goes with Swarm, not {}", product.name)));
    }
    if flags.automatic.is_some() || flags.watch {
        return Err(bad(
            "--automatic and --watch cover everything installed here: name no product".into(),
        ));
    }
    Ok((flags, scope))
}

/// `ahjo upgrade`: from the build the flags name; on a machine following a
/// node with none named, from that node's ([`follow`]).
async fn upgrade(flags: &Flags, scope: upgrade::Scope) -> Result<Value, Error> {
    linux_only()?;
    if let Some(on) = flags.automatic {
        return follow::automatic(flags, on);
    }
    if flags.watch {
        return follow::watch(flags).await;
    }
    match follow::load()? {
        Some(record) if !flags.names_build() => follow::update(flags, scope, &record).await,
        _ => {
            let _held = follow::lock()?;
            upgrade::upgrade(flags, scope, None, upgrade::Hears::Stops).await
        }
    }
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
///
/// It runs in a process group of its own, so what ends this command from
/// its terminal (a hangup, Ctrl+C) leaves the step under way to end.
fn systemctl(args: &[&str]) -> Result<String, Error> {
    let mut command = Command::new("systemctl");
    command.arg("--user").args(args);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let output = command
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

/// Whether a service in `state` is down and stays so. One that ended by
/// itself and waits for systemd to start it again (`activating`) is not:
/// left alone, it comes back.
fn is_down(state: &str) -> bool {
    matches!(state, "inactive" | "failed" | "unknown")
}

/// Starts `service`, which was in the state `was`. One systemd is about to
/// start may be up by now with what was there before, so it is restarted.
fn start(service: &str, was: &str) -> Result<(), Error> {
    let verb = if is_down(was) { "start" } else { "restart" };
    systemctl(&[verb, service]).map(drop)
}

/// Stops `service` unless it is down, and answers whether it did.
fn stop(service: &str) -> Result<bool, Error> {
    if is_down(&state(service)) {
        return Ok(false);
    }
    systemctl(&["stop", service])?;
    Ok(true)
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

/// Writes out the folder `file` is in, so what was just renamed or linked
/// there is there also after the machine went down. Where that fails, as on
/// a filesystem that does not sync folders, the file is in place all the
/// same: a caller told otherwise would not put it back.
fn settle_folder(file: &Path) {
    let dir = file.parent().unwrap_or(Path::new("."));
    let _ = std::fs::File::open(dir).and_then(|dir| dir.sync_all());
}

/// Where process `pid` writes the file it is about to put at `to`.
fn unplaced(to: &Path, pid: u32) -> PathBuf {
    let name = to.file_name().unwrap_or_default().to_string_lossy();
    to.with_file_name(format!(".{name}.{pid}.new"))
}

/// Puts `from`'s bytes at `to` whole: written beside it, then renamed over
/// it, so `to` is never missing or partial and a node running the old file
/// keeps running it. On a failure nothing of it is left beside `to`, or the
/// error names what is.
fn place(from: &Path, to: &Path) -> Result<(), Error> {
    let dir = to.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| io("creating", dir, e))?;
    let next = unplaced(to, std::process::id());
    let placed: Result<(), Error> = (|| {
        std::fs::copy(from, &next)
            .map_err(|e| io(&format!("copying {} to", from.display()), &next, e))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&next, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| io("making executable", &next, e))?;
        }
        // On the disk before it is in place, so the machine going down
        // leaves the old file or the whole new one.
        std::fs::File::open(&next)
            .and_then(|file| file.sync_all())
            .map_err(|e| io("writing", &next, e))?;
        std::fs::rename(&next, to).map_err(|e| io("replacing", to, e))?;
        settle_folder(to);
        Ok(())
    })();
    placed.map_err(|error| match std::fs::remove_file(&next) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Error::new(
            error.code,
            format!("{}, and {} is left: {e}", error.message, next.display()),
        ),
        _ => error,
    })
}

fn same_bytes(a: &Path, b: &Path) -> bool {
    let size = |path: &Path| std::fs::metadata(path).map(|m| m.len()).ok();
    if size(a) != size(b) {
        return false;
    }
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

/// What a health check that held heard.
struct Healthy {
    by: Answered,
    /// The areas the server closed as it started: it serves without them.
    closed: Vec<ClosedArea>,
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
/// (`version_alone`). On timeout, or once the unit has stopped for good,
/// says what it saw last and the unit's state.
async fn healthy(
    listen: &str,
    version: Option<&str>,
    version_alone: bool,
    service: &str,
    timeout: Duration,
) -> Result<Healthy, String> {
    answers(listen, None, version, version_alone, service, timeout).await
}

/// The areas the server on `listen` says it closed, or `None` when it does
/// not answer.
async fn closed_areas(listen: &str) -> Option<Vec<ClosedArea>> {
    let client = NodeClient::new(Some(&health_url(listen))).ok()?;
    let asked = client.request(Method::GET, "/api/health", None, None);
    let answer = tokio::time::timeout(Duration::from_secs(2), asked).await;
    let (health, _) = answer.ok()?.ok()?;
    Some(closed_in(&health))
}

/// The areas a server's `/api/health` says it closed; none for a build from
/// before a server could close one.
fn closed_in(health: &Value) -> Vec<ClosedArea> {
    serde_json::from_value(health["closed"].clone()).unwrap_or_default()
}

/// Whether a unit in systemd's `state` has stopped and stays stopped.
/// systemd reports a unit it will restart after a crash (`Restart=`) as
/// `activating` for the whole of `RestartSec`, never as `inactive` or
/// `failed`; `unknown` (systemd did not say) is not taken as stopped.
fn stopped_for_good(state: &str) -> bool {
    matches!(state, "inactive" | "failed")
}

/// [`healthy`] for the server of a product's instance: it answers as that
/// `(product, instance)` too. Ends early, as failed, once its unit has
/// stopped for good (`stopped_for_good`).
async fn answers(
    listen: &str,
    server: Option<(&str, &str)>,
    version: Option<&str>,
    version_alone: bool,
    service: &str,
    timeout: Duration,
) -> Result<Healthy, String> {
    let what = if server.is_some() { "server" } else { "node" };
    let client = NodeClient::new(Some(&health_url(listen))).map_err(|e| format!("{e:#}"))?;
    let deadline = Instant::now() + timeout;
    // What a node last answered. A busy machine's later silence must not
    // hide it: the answer says why the wait failed, the silence does not.
    let mut said_last: Option<String> = None;
    // Every request not answered yet: another is sent after two seconds, and
    // the late answer of an earlier one still counts, so a busy node, or
    // another one on the port, is heard however slowly it answers.
    let mut asked = tokio::task::JoinSet::new();
    loop {
        let client = client.clone();
        asked.spawn(async move {
            (client.request(Method::GET, "/api/health", None, None).await).map(|(health, _)| health)
        });
        let answer = tokio::time::timeout(Duration::from_secs(2), asked.join_next()).await;
        let heard = match answer.map(|next| next.expect("one was just asked")) {
            Ok(Ok(Ok(health))) => {
                let answered = health["version"].as_str().unwrap_or("none");
                let named = (health["product"].as_str()).zip(health["instance"].as_str());
                Ok(if server.is_some() && named != server {
                    format!(
                        "another server answers on it: {}",
                        named.map_or("not a product's".into(), |(p, i)| format!("{p}/{i}"))
                    )
                } else if health["status"] == "ok" && version.is_none_or(|v| v == answered) {
                    let held = |by| Healthy {
                        by,
                        closed: closed_in(&health),
                    };
                    match (health["pid"].as_u64(), main_pid(service)) {
                        (None, _) if version_alone => return Ok(held(Answered::VersionAlone)),
                        (None, _) => format!(
                            "a node answers as version {answered} without its process, \
                             so it cannot be told from another node"
                        ),
                        (Some(_), Err(why)) => why,
                        (Some(pid), Ok(unit)) if pid == unit => return Ok(held(Answered::Unit)),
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
            Ok(Ok(Err(error))) => Err(format!("{error:#}")),
            Ok(Err(error)) => Err(format!("asking /api/health: {error}")),
            Err(_) => Err("/api/health did not answer within 2 s".to_owned()),
        };
        let last = match heard {
            Ok(said) => said_last.insert(said).clone(),
            Err(silence) => match &said_last {
                Some(said) => format!("{said}, then {silence}"),
                None => silence,
            },
        };
        // A unit systemd has left stopped or failed will not answer: its
        // process is gone and systemd does not start it again. One it is
        // still starting, or restarting after a crash (`activating`), may.
        // What holds the port without answering yet is waited for, so the
        // error can say what it is.
        let now = state(service);
        if stopped_for_good(&now) && asked.is_empty() {
            return Err(format!(
                "no healthy {what} on {listen}: {last}; {service} is {now} and not starting again"
            ));
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "no healthy {what} on {listen} within {timeout:.0?}: {last}; {service} is {now}"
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
    let root = match &flags.root {
        Some(root) => root.clone(),
        None => home()?.join(".local"),
    };
    let binary = root.join("bin/ahjo");
    // With --follow, the node's build, fetched and checked; its files stay
    // until the install is over.
    let (from, app, follows, _build) = match &flags.follow {
        None => (source(flags)?, flags.app.clone(), None, None),
        Some(node) => {
            let (record, build) = follow::enroll(node, &binary).await?;
            (
                build.ahjo.clone(),
                build.app.clone(),
                Some(record),
                Some(build),
            )
        }
    };
    let version = version_of(&from)?;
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
    // Always, so that the node keeps its apps where install puts them
    // (apps::dir), whatever systemd's own environment says.
    environment.push((
        "XDG_DATA_HOME".to_owned(),
        product::data_home()?.to_string_lossy().into_owned(),
    ));
    let unit = Unit {
        binary: binary.clone(),
        listen: listen.clone(),
        config: flags.config.as_ref().map(|_| config_file.clone()),
        environment,
    };
    let text = unit.render();
    let unit_file = unit_file(flags)?;
    let service = format!("{}.service", flags.unit);

    // From the first look at what is in place until the build is handed out,
    // so no upgrade changes the programs in between.
    let mut held = Some(follow::lock()?);
    let mut copies = vec![(from.clone(), binary.clone())];
    if let Some(app) = &app {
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
        start(&service, &was)?;
        did.push(format!("started {service}"));
    } else if unit_changed {
        systemctl(&["restart", &service])?;
        did.push(format!("restarted {service} with the new unit"));
    }
    let served = healthy(&listen, Some(&version), false, &service, flags.timeout)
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
    // The `ahjo` a product alone had here is the node's from now on. One it
    // has in another folder stays, and goes with the last product.
    let alone = placed::Record::ahjo()?;
    if (alone.file()).is_some_and(|file| placed::same_file(&file, &binary)) {
        alone.forget()?;
    }
    // Only once its build serves does the machine follow the node.
    if let Some(record) = &follows {
        follow::enrolled(record)?;
        // A follower hands nothing out, and its watch updates at once.
        held.take();
        follow::start_watch(flags, record, &Unit::parse(&text, &unit_file)?)?;
        did.push(format!(
            "follows {} ({}): it updates by itself whenever the node runs another build \
             ({}; ahjo upgrade --automatic off stops that)",
            record.node,
            record.peer,
            follow::service(&flags.unit)
        ));
    }
    // A node of its own hands out the build it runs, for the machines that
    // follow it, now that it serves; one that follows another hands out none.
    let mut handout = None;
    if follows.is_none() && follow::load().is_ok_and(|record| record.is_none()) {
        match apps::dir(&unit).and_then(|dir| upgrade::hand_out_installed(&binary, &dir, &version))
        {
            Ok(Some(line)) => did.push(line),
            Ok(None) => {}
            Err(error) => {
                handout = Some(format!(
                    "It does not hand out its build to machines that would follow it: {}. Once \
                     that is mended, ahjo install again hands it out.",
                    error.message
                ))
            }
        }
    }
    drop(held);
    // Beside Ahjo Brain "main", the node uses it, once.
    let offered = connect::offer(connect::App::Swarm, "main").await;
    let config_note = if config_file.exists() {
        "its settings"
    } else {
        "not there yet; the node runs with defaults until it is"
    };
    let mut summary = format!(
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
    let closed: Vec<String> = (served.closed.iter())
        .map(|closed| format!("It serves without the area {}. {closed}", closed.area))
        .collect();
    for line in closed.iter().chain(&handout).chain(&offered.lines) {
        summary.push_str(&format!("\n{line}"));
    }
    Ok(json!({
        "summary": summary,
        "changed": !did.is_empty(),
        "closed": served.closed,
        "connected": offered.connected,
        "not_connected": offered.not_connected,
        "version": version,
        "unit": service,
        "unit_file": unit_file,
        "listen": listen,
        "binary": binary,
        "config": config_file,
        "follows": follows.as_ref().map(|record| &record.node),
    }))
}

/// Takes the unit and what `ahjo install` put in place away. Sessions are
/// tmux's and the config and state are the user's: both stay.
fn uninstall(flags: &Flags) -> Result<Value, Error> {
    linux_only()?;
    // Before anything stops: an upgrade under way, the watch's own too, still
    // replaces and restarts what this would take away.
    let _held = follow::lock()?;
    let unit_file = unit_file(flags)?;
    let units = unit_dir(flags.unit_dir.as_deref())?;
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
    // What follows a node goes first, so nothing updates what is taken away.
    let mut did = follow::stop_watch(flags, true)?;
    if follow::forget()? {
        did.push("this machine no longer follows a node".into());
    }
    if stop(&service)? {
        did.push(format!("stopped {service}"));
    }
    systemctl(&["disable", "--quiet", &service])?;
    std::fs::remove_file(&unit_file).map_err(|e| io("removing", &unit_file, e))?;
    systemctl(&["daemon-reload"])?;
    did.push(format!("removed {}", unit_file.display()));
    let mut removed = Vec::new();
    if let Ok(unit) = &unit {
        let app = app_path(&unit.binary);
        let mut paths = vec![previous(&unit.binary), app.clone(), previous(&app)];
        // Ahjo Desk or Ahjo Brain here still needs `ahjo`, to be upgraded
        // and removed: it goes with the last of them.
        let alone = placed::Record::ahjo()?;
        let another = (alone.file())
            .is_some_and(|file| !placed::same_file(&file, &unit.binary) && alone.is_ours(&file));
        if placed::has_product() && !placed::has_node(&units) && !another {
            alone.keep(&unit.binary)?;
            did.push(format!(
                "left {}, for what else is installed here",
                unit.binary.display()
            ));
        } else {
            paths.insert(0, unit.binary.clone());
        }
        for path in paths {
            match std::fs::remove_file(&path) {
                Ok(()) => removed.push(path),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(io("removing", &path, e)),
            }
        }
        // The apps it handed out, where install and upgrade put them. A
        // config that no longer reads does not stop the rest.
        match apps::dir(unit) {
            Ok(dir) => removed.extend(apps::remove_all(&dir)?),
            Err(error) => did.push(format!(
                "did not remove the apps it handed out: {}",
                error.message
            )),
        }
        // Ahjo's data folder too, when that was all it held.
        if let Some(ahjo) = apps::in_data(unit).ok().as_deref().and_then(Path::parent)
            && std::fs::remove_dir(ahjo).is_ok()
        {
            removed.push(ahjo.to_owned());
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
