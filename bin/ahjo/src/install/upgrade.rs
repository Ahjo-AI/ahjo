//! `ahjo upgrade`: the one local upgrade transaction. It puts new builds in
//! place for what `ahjo install` set up on this machine, Swarm's node and
//! each product with every instance of it (or one of them alone), restarts
//! what runs, and waits until each answers as its new build. When any step
//! fails, every part goes back to the build it ran before. Whatever chooses
//! the source or the moment of an upgrade runs this; there is no other.
//!
//! The order: every file to be replaced is first kept beside itself as
//! `<file>.previous`; then each new file goes in; then the product servers
//! restart, one at a time, and Swarm's node last. A failure at any of these
//! steps rolls back all of them: the servers restarted so far stop, every
//! file goes back (a file the upgrade added goes), Swarm's stored relay
//! files go back as the build before wrote them, and what was running
//! starts again and must answer as its old build. Only once all of it
//! serves again are the kept copies removed; what did not come back keeps
//! its copy, and the error says what state each part is in.
//!
//! A stop is a failure like another: SIGTERM, SIGHUP or SIGINT until every
//! server has answered puts everything back, and after that the upgrade
//! finishes. One killed outright leaves a journal, and the next `ahjo
//! install`, `upgrade` or `uninstall` puts it right first ([`halfway`]).
//!
//! Stored data is the stores' own: each carries its format number and its
//! owner refuses a higher one (Ahjo Desk answers `newer_data`). A release
//! raises a store's format only when the release before it reads that
//! format, so going back one release finds data it opens, and no copy of the
//! data is taken. An old server that refuses its data after all is not
//! counted as back: its data is left as it is, and the error names the
//! build that reads it.
//!
//! A server is restarted with `KillMode=process`, so only its own process
//! stops: tmux, and every session in it, lives on.
//!
//! An upgrade that replaces Swarm's node hands out the programs it put in
//! as the node's Linux build, for the machines that follow it, once
//! everything it restarted is healthy (`apps::hand_out`); a failed upgrade
//! hands out nothing new. `ahjo install` hands out the build it put in the
//! same way once that serves ([`hand_out_installed`]), so a node installed
//! from a release can be followed at once, and running it again hands the
//! build out when an upgrade could not. A machine that follows a node
//! publishes nothing.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use ahjo_core::{ClosedArea, Error};
use ahjo_node_kit::product::{Instance, PRODUCTS, Place, Product};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::halfway::{self, Journal, Phase, Stops, step};
use super::placed::{Record, ahjo_beside_a_node, ahjo_for, app_beside, has_node};
use super::product::{files, folder, service};
use super::{
    Answered, Flags, Identity, Unit, WAIT, answers, app_path, apps, follow, io, linux_only, model,
    place, previous, release, served, source, state, systemctl, unit_dir, version_of,
    version_of_program,
};

/// Whose stop an upgrade answers.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Hears {
    /// Its own: the process ends with it.
    Stops,
    /// None: the watch hears them, and waits for the upgrade to end.
    Nothing,
}

/// What one `ahjo upgrade` covers.
#[derive(Clone, Copy)]
pub(super) enum Scope {
    /// Everything installed here.
    All,
    /// Swarm's node alone.
    Swarm,
    /// One product alone, with every instance of it.
    Product(Product),
}

impl Scope {
    /// What `ahjo upgrade <word>` names.
    pub(super) fn named(word: &str) -> Option<Scope> {
        match word {
            "swarm" => Some(Scope::Swarm),
            _ => (PRODUCTS.iter())
                .find(|product| product.name == word)
                .map(|product| Scope::Product(*product)),
        }
    }
}

/// One file the upgrade replaces, and how far it got. The journal keeps it
/// too ([`Journal`]).
#[derive(Serialize, Deserialize)]
pub(super) struct Swap {
    /// What the machines that follow this one ask for it by; empty for one
    /// they are not handed. Always a string, as an `ahjo` from before there
    /// were such files reads the journal too.
    name: String,
    /// Where it is recorded as install's own, once the upgrade held.
    pub record: Option<Record>,
    /// That record as it was before the upgrade.
    record_before: Option<String>,
    pub from: PathBuf,
    pub to: PathBuf,
    /// The SHA-256 of what was there before, if anything was, and of the
    /// new file: what is in place is told by them after a stop.
    pub old: Option<String>,
    pub new: String,
    /// Its old bytes are kept at `previous(to)`.
    pub kept: bool,
    /// The new bytes are in place.
    pub placed: bool,
    /// Whether it went back on a rollback, and why not.
    pub back: Result<(), String>,
}

impl Swap {
    fn new(name: Option<&str>, from: PathBuf, to: PathBuf, record: Option<Record>) -> Swap {
        Swap {
            name: name.unwrap_or_default().to_owned(),
            record_before: record.as_ref().and_then(Record::text),
            record,
            from,
            to,
            old: None,
            new: String::new(),
            kept: false,
            placed: false,
            back: Ok(()),
        }
    }

    /// Takes the new file out again: the kept bytes go back, or a file the
    /// upgrade added goes.
    fn put_back(&mut self) {
        if !self.placed {
            return;
        }
        self.back = match self.kept {
            true => place(&previous(&self.to), &self.to).map_err(|e| e.message),
            false => match std::fs::remove_file(&self.to) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    Err(io("removing", &self.to, e).message)
                }
                _ => Ok(()),
            },
        };
        if self.back.is_ok() {
            self.placed = false;
            // The record made before it was placed names both builds, so
            // the old one is known as install's own even if this fails.
            if let Some(record) = &self.record {
                let _ = record.restore(self.record_before.as_deref());
            }
        }
    }

    /// Removes the kept copy, once nothing can need it.
    fn forget(&mut self) -> Result<(), Error> {
        if self.kept {
            let kept = previous(&self.to);
            std::fs::remove_file(&kept).map_err(|e| io("removing", &kept, e))?;
            self.kept = false;
        }
        Ok(())
    }
}

/// How a server stood after a rollback.
#[derive(Default)]
enum Back {
    /// It was not restarted, so it runs on as it was.
    #[default]
    Untouched,
    Serving(Answered),
    /// Its old build refuses the data the new one left (`newer_data`).
    NewerData,
    /// It serves as the new build again: its program stays that build.
    StillNew,
    Failed(String),
    /// It crashed before the upgrade and still does.
    Crashing(String),
}

/// A server the upgrade restarts and waits for.
#[derive(Serialize, Deserialize)]
pub(super) struct Server {
    /// `Swarm's node`, or `Ahjo Desk "main"`.
    label: String,
    pub service: String,
    listen: String,
    /// The product and instance it answers as; none for Swarm's node.
    named: Option<(String, String)>,
    /// Its main process when the upgrade began, where systemd said.
    pub pid: Option<u64>,
    /// The upgrade restarted it, or was about to.
    pub restarted: bool,
    /// It had crashed when the upgrade came, and systemd was about to start
    /// it again. It gets the new build with the others, which may mend it,
    /// but one that goes on crashing holds no upgrade up.
    crashed: bool,
    /// Why such a one does not serve as the new build either.
    still_down: Option<String>,
    /// What to say of the areas it closed as the new build.
    #[serde(default)]
    closed: Vec<String>,
    #[serde(skip)]
    back: Back,
}

impl Server {
    fn named(&self) -> Option<(&str, &str)> {
        self.named.as_ref().map(|(p, i)| (p.as_str(), i.as_str()))
    }
}

/// One product's part, or Swarm's: its files and the servers of it that
/// run here.
#[derive(Serialize, Deserialize)]
pub(super) struct Part {
    /// `Swarm`, or the product's title.
    title: String,
    /// `ahjo upgrade <name>` upgrades it alone.
    name: String,
    /// The program, `ahjo` for Swarm.
    pub program: PathBuf,
    pub version: String,
    old: Option<String>,
    pub swaps: Vec<Swap>,
    pub servers: Vec<Server>,
    /// Files of the user's own that were left as they are.
    left: Vec<String>,
    /// The stored relay files Swarm's node had upgraded, put back with it.
    relays: Result<usize, String>,
    /// Any of its files was replaced before the upgrade failed.
    pub touched: bool,
}

impl Part {
    fn is_back(&self) -> bool {
        self.swaps.iter().all(|swap| swap.back.is_ok())
            && (self.servers.iter()).all(|server| {
                matches!(
                    server.back,
                    Back::Untouched | Back::Serving(_) | Back::Crashing(_)
                )
            })
    }

    /// Its program is the build before again.
    fn program_back(&self) -> bool {
        (self.swaps.iter()).any(|swap| swap.to == self.program && swap.back.is_ok())
    }

    pub fn is_swarm(&self) -> bool {
        self.name == "swarm"
    }
}

/// A product installed here: its program and instances.
struct Installed {
    product: Product,
    program: PathBuf,
    instances: Vec<Instance>,
}

/// Upgrades what `scope` covers from the build `flags` name, or, with
/// `follows`, from the build of the node this machine follows. A stop it
/// `hears` once files are being replaced puts everything back.
pub(super) async fn upgrade(
    flags: &Flags,
    scope: Scope,
    follows: Option<&follow::Record>,
    hears: Hears,
) -> Result<Value, Error> {
    linux_only()?;
    let units = unit_dir(flags.unit_dir.as_deref())?;
    let unit_file = units.join(format!("{}.service", flags.unit));
    let service = format!("{}.service", flags.unit);
    let not_installed = |e: std::io::Error| {
        Error::new(
            "not_installed",
            format!(
                "reading {}: {e}; ahjo install puts the node in place first",
                unit_file.display()
            ),
        )
    };
    let node = match (scope, std::fs::read_to_string(&unit_file)) {
        (Scope::Product(_), _) => None,
        (_, Ok(text)) => Some(Unit::parse(&text, &unit_file)?),
        (Scope::Swarm, Err(e)) => return Err(not_installed(e)),
        (Scope::All, Err(e)) => {
            if !(PRODUCTS.iter()).any(|product| installed(*product).is_ok_and(|i| i.is_some())) {
                return Err(not_installed(e));
            }
            if flags.app.is_some() || flags.windows_apps.is_some() {
                return Err(Error::new(
                    "not_installed",
                    format!(
                        "--app and --windows-apps go beside Swarm's node, and {} is not there",
                        unit_file.display()
                    ),
                ));
            }
            None
        }
    };
    let mut products = Vec::new();
    for product in PRODUCTS {
        let wanted = match scope {
            Scope::All => true,
            Scope::Swarm => false,
            Scope::Product(only) => only.name == product.name,
        };
        if !wanted {
            continue;
        }
        match installed(*product)? {
            Some(found) => products.push(found),
            None if matches!(scope, Scope::Product(_)) => {
                return Err(Error::new(
                    "not_installed",
                    format!(
                        "no {} is installed here; ahjo install {} puts one in place",
                        product.title, product.name
                    ),
                ));
            }
            None => {}
        }
    }

    // A release, or the followed node's build, is fetched and checked
    // whole before anything is touched, and its files stay until the
    // upgrade is over.
    let release = match (&flags.release, follows) {
        (None, None) => None,
        (wanted, follows) => {
            let beside = match (&node, products.first()) {
                (Some(node), _) => node.binary.clone(),
                (None, Some(first)) => first.program.clone(),
                (None, None) => unreachable!("an upgrade has something installed"),
            };
            let beside = beside.parent().unwrap_or(Path::new(".")).to_owned();
            let fetched = match (wanted, follows) {
                (Some(wanted), _) => {
                    let mut installed = Vec::new();
                    if let Some(node) = &node {
                        installed.push(version_of(&node.binary).ok());
                    }
                    for found in &products {
                        installed.push(version_of_program(&found.program, found.product.name).ok());
                    }
                    release::fetch(wanted, &installed, &beside)?
                }
                (None, Some(follows)) => {
                    let mut installed = Vec::new();
                    if let Some(node) = &node {
                        installed.push(("ahjo", node.binary.clone()));
                        installed.push(("ahjo-swarm", app_path(&node.binary)));
                    }
                    for found in &products {
                        installed.push((found.product.name, found.program.clone()));
                        let app = app_beside(found.product, &found.program);
                        if Record::app(found.product)?.may_replace(&app) {
                            installed.push((found.product.app, app));
                        }
                    }
                    let searches =
                        (products.iter()).any(|it| searches_here(it.product, &it.instances));
                    let model = match searches {
                        true => model::wanted()?,
                        false => model::Wanted::default(),
                    };
                    follow::fetch(follows, &installed, &model, &beside, false).await?
                }
                (None, None) => unreachable!("matched above"),
            };
            match fetched {
                release::Fetched::Ready(release) => Some(release),
                release::Fetched::Current { release, left } => {
                    let what = match &node {
                        Some(_) => service.clone(),
                        None => "this machine".into(),
                    };
                    let summary = match follows {
                        Some(follows) => format!(
                            "{what} runs the build of {} ({release}); nothing changed.",
                            follows.node
                        ),
                        None => format!(
                            "{what} runs {release}, the latest release; nothing changed. \
                             Name the version to put it in again."
                        ),
                    };
                    let mut lines = vec![summary];
                    lines.extend(left);
                    return Ok(json!({
                        "summary": lines.join("\n"),
                        "changed": false,
                        "version": release,
                        "release": follows.is_none().then_some(&release),
                        "node": follows.map(|follows| &follows.node),
                        "unit": node.as_ref().map(|_| &service),
                        "listen": node.as_ref().map(|node| &node.listen),
                    }));
                }
            }
        }
    };

    // Swarm's source. Run from the installed build, the upgrade only puts
    // the Windows apps in the node's apps folder, and nothing else changes.
    let mut swarm_source = None;
    if let Some(node) = &node {
        let (from, app) = match &release {
            Some(release) => (release.ahjo.clone(), release.app.clone()),
            None => (source(flags)?, flags.app.clone()),
        };
        let binary = node.binary.clone();
        let dir = apps::dir(node)?;
        if std::fs::canonicalize(&binary).is_ok_and(|installed| installed == from) {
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
            let put = apps::put(windows, &dir, &version)?;
            apps::prune(&dir, &version)?;
            served(&node.listen, &version).await?;
            return Ok(json!({
                "summary": format!(
                    "Put the Windows apps of {version} in {}; the node hands them out.",
                    put.display()
                ),
                "version": version,
                "unit": service,
                "listen": node.listen,
                "windows_apps": put,
            }));
        }
        swarm_source = Some((node, from, app, binary, dir));
    }
    // Each product's new program is found and checked before Swarm's build
    // runs: one that is missing refuses the upgrade with nothing changed.
    let mut parts = Vec::new();
    for installed in products {
        parts.push(product_part(
            flags,
            scope,
            release.as_ref(),
            &units,
            installed,
        )?);
    }
    // `ahjo` goes with the first of them where no node has it: once, for
    // however many products are here. So does the one install put there
    // before a node came in another folder; the machines that follow this
    // one are handed the node's.
    let node_here = has_node(&units);
    let is_products = match node_here {
        true => ahjo_beside_a_node(&units)?,
        false => true,
    };
    if is_products && let Some(part) = parts.first_mut() {
        let running = || {
            std::env::current_exe()
                .map_err(|e| Error::new("io", format!("finding the running ahjo: {e}")))
        };
        let (record, to) = ahjo_for(&part.program)?;
        let new = match (&release, scope, &flags.from) {
            (Some(release), ..) => Some(release.ahjo.clone()),
            // Beside the program `--from` names, or the one running, when it
            // is of its build: any other may be older than the one there.
            (None, Scope::Product(_), Some(program)) => {
                let is_its =
                    |ahjo: &PathBuf| version_of(ahjo).is_ok_and(|version| version == part.version);
                [program.with_file_name("ahjo"), running()?]
                    .into_iter()
                    .find(is_its)
            }
            (None, _, Some(ahjo)) => Some(ahjo.clone()),
            (None, _, None) => Some(running()?),
        };
        match new {
            Some(new) => {
                // `--from` may name another program: nothing else is `ahjo`.
                version_of(&new)?;
                go_along(
                    (!node_here).then_some("ahjo"),
                    new,
                    to,
                    record,
                    &mut part.swaps,
                    &mut part.left,
                );
            }
            None => {
                let why = format!(
                    "no ahjo of {} is beside the program --from names",
                    part.version
                );
                part.left.push(match to.exists() {
                    true => format!("Left {} as it was: {why}.", to.display()),
                    false => format!("No ahjo was installed: {why}."),
                });
            }
        }
    }
    let mut swarm = None;
    let mut windows_apps = None;
    let mut apps_dir = None;
    let mut swarm_apps = None;
    if let Some((node, from, app, binary, dir)) = swarm_source {
        let version = version_of(&from)?;
        // The build it replaces, which a failed upgrade puts back. It need
        // not run: then a put-back node is healthy at any version.
        let old = version_of(&binary).ok();
        let mut swaps = vec![Swap::new(Some("ahjo"), from, binary.clone(), None)];
        if let Some(app) = app {
            swaps.push(Swap::new(Some("ahjo-swarm"), app, app_path(&binary), None));
        }
        swarm = Some(Part {
            title: "Swarm".into(),
            name: "swarm".into(),
            program: binary,
            version,
            old,
            swaps,
            servers: vec![Server {
                label: "Swarm's node".into(),
                service: service.clone(),
                listen: node.listen.clone(),
                named: None,
                pid: None,
                restarted: false,
                crashed: false,
                still_down: None,
                closed: Vec::new(),
                back: Back::Untouched,
            }],
            left: Vec::new(),
            relays: Ok(0),
            touched: false,
        });
        if flags.windows_apps.is_some() {
            apps_dir = Some(dir.clone());
        }
        swarm_apps = Some(dir);
    }
    // Swarm's node restarts last: the servers before it are what can fail
    // most cheaply.
    parts.extend(swarm);

    if let (Some(windows), Some(dir)) = (&flags.windows_apps, &apps_dir) {
        let version = &parts.last().expect("Swarm's part").version;
        windows_apps = Some(apps::put(windows, dir, version)?);
    }

    // The node's Linux build, for the machines that follow it: the programs
    // as they will be in place, handed out once the upgrade holds.
    let handout = match &swarm_apps {
        Some(dir) if follow::load().is_ok_and(|follows| follows.is_none()) => {
            let mut programs = Vec::new();
            for part in &parts {
                for swap in part.swaps.iter().filter(|swap| !swap.name.is_empty()) {
                    programs.push((swap.name.clone(), swap.to.clone()));
                }
                // An app the upgrade leaves as it is, too.
                if let Some(product) = PRODUCTS.iter().find(|product| product.name == part.name)
                    && !part.swaps.iter().any(|swap| swap.name == product.app)
                {
                    let app = in_place(*product);
                    programs.extend(app.into_iter().filter(|(name, _)| name == product.app));
                }
            }
            // Swarm alone: the products here stay as they are, and are
            // handed out as they are.
            if matches!(scope, Scope::Swarm) {
                for product in PRODUCTS {
                    programs.extend(in_place(*product));
                }
            }
            let version = parts.last().expect("Swarm's part").version.clone();
            Some((dir.clone(), programs, version))
        }
        _ => None,
    };

    let windows = match (&apps_dir, &windows_apps) {
        (Some(dir), Some(_)) => {
            let version = parts.last().expect("Swarm's part").version.clone();
            Some((dir.clone(), version))
        }
        _ => None,
    };
    let undone = |error: Error| {
        if let Some((dir, version)) = &windows {
            apps::remove(dir, version);
        }
        Error::new(
            error.code,
            format!("{}; nothing was changed", error.message),
        )
    };

    // From here a stop is heard, and the journal says how far this is for
    // one that cannot be. Until now one ends the process as it does any
    // command: nothing in place has changed.
    PLACING.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut stops = match hears {
        Hears::Stops => Stops::new().map_err(undone)?,
        Hears::Nothing => Stops::waiting().map_err(undone)?,
    };
    let mut journal =
        Journal::new(parts, windows.clone(), handout, flags.timeout).map_err(undone)?;
    // Keep: each file to be replaced, beside itself. A failure here has
    // changed nothing yet.
    let kept = (journal.at(Phase::Keeping))
        .and_then(|()| {
            step("noted");
            keep(&mut journal.parts)
        })
        .and_then(|()| {
            step("kept");
            match stops.heard() {
                Some(signal) => Err(stopped(signal)),
                None => journal.at(Phase::Placing),
            }
        });
    if let Err(error) = kept {
        for swap in journal.parts.iter_mut().flat_map(|part| &mut part.swaps) {
            let _ = swap.forget();
        }
        let _ = halfway::over();
        return Err(undone(error));
    }
    step("placing");

    let failed = match run(&mut journal, flags, &mut stops).await {
        None => (journal.at(Phase::Held).err()).map(|error| error.message),
        failed => failed,
    };
    let Some(failure) = failed else {
        step("held");
        let (parts, handout) = (journal.parts, journal.handout);
        let done = finish(parts, release.as_ref(), windows_apps, apps_dir, handout).await;
        return match (done, halfway::over()) {
            (Ok(mut said), Err(error)) => {
                let summary = said["summary"].as_str().unwrap_or_default();
                said["summary"] = json!(format!("{summary}\n{}", error.message));
                Ok(said)
            }
            (done, _) => done,
        };
    };
    if let Some((dir, version)) = &windows {
        apps::remove(dir, version);
    }
    let error = roll_back(journal.parts, failure, flags.timeout).await;
    // Whoever stopped it may read no answer: what did not go back then is
    // left to the next command, which finds the journal.
    if error.code == "upgrade_rollback_failed" && stops.asked().is_some() {
        return Err(Error::new(
            error.code,
            format!("{}\nThe next ahjo upgrade tries again", error.message),
        ));
    }
    match halfway::over() {
        Ok(()) => Err(error),
        Err(left) => Err(Error::new(
            error.code,
            format!("{} {}", error.message, left.message),
        )),
    }
}

fn stopped(signal: &str) -> Error {
    Error::new(
        "upgrade_failed",
        format!("the upgrade was stopped ({signal})"),
    )
}

/// The Linux build an upgrade hands out when it holds: the apps folder,
/// each program's name and installed path, and the version.
pub(super) type Handout = (PathBuf, Vec<(String, PathBuf)>, String);

/// After `ahjo install` put Swarm's node at `binary` and it serves as
/// `version`: hands out what is in place as the node's Linux build in its
/// apps folder `dir` ([`apps::dir`]), as an
/// upgrade that held does, unless it hands out this `ahjo` already. That
/// is `ahjo` itself, `ahjo-swarm` beside it when there, and each product
/// `ahjo install` put here. Answers what it did, for the summary, when it
/// handed it out now.
pub(super) fn hand_out_installed(
    binary: &Path,
    dir: &Path,
    version: &str,
) -> Result<Option<String>, Error> {
    let mut programs = vec![("ahjo".to_owned(), binary.to_owned())];
    let app = app_path(binary);
    if app.is_file() {
        programs.push(("ahjo-swarm".to_owned(), app));
    }
    for product in PRODUCTS {
        programs.extend(in_place(*product));
    }
    let left = match apps::hand_out(&programs, dir, version, true)? {
        apps::Handed::Already => return Ok(None),
        apps::Handed::Now(left) => left,
    };
    let mut did = format!(
        "hands out this build to the machines that follow it, from {}",
        ahjo_node_kit::serve::apps::folder(dir, "linux", version).display()
    );
    if let Some(error) = left {
        did.push_str(&format!(
            " (an older build it handed out was not removed: {})",
            error.message
        ));
    }
    Ok(Some(did))
}

/// Set once an upgrade in this process starts putting files in place: from
/// then on it must run to its end or roll back, not be dropped.
static PLACING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether an upgrade in this process has started putting files in place.
pub fn placing() -> bool {
    PLACING.load(std::sync::atomic::Ordering::SeqCst)
}

/// Says the upgrade in this process has ended, held or rolled back.
pub fn settled() {
    PLACING.store(false, std::sync::atomic::Ordering::SeqCst);
}

/// The product's program and app as they are in place, for the machines
/// that follow this one; none when it is not installed here.
fn in_place(product: Product) -> Vec<(String, PathBuf)> {
    let Ok(Some(found)) = installed(product) else {
        return Vec::new();
    };
    let app = app_beside(product, &found.program);
    let ours = Record::app(product).is_ok_and(|record| record.is_ours(&app));
    let mut programs = vec![(product.name.to_owned(), found.program)];
    programs.extend(ours.then(|| (product.app.to_owned(), app)));
    programs
}

/// The product's program and instances, when `ahjo install` put it here.
fn installed(product: Product) -> Result<Option<Installed>, Error> {
    let folder = folder(product)?;
    let instances = files(&folder)?;
    let Some(program) = Record::program(product)?.file() else {
        return Ok(None);
    };
    if instances.is_empty() {
        return Ok(None);
    }
    let mut loaded = Vec::new();
    for file in instances {
        loaded.push(Instance::load(product, &file).map_err(|e| {
            Error::new(
                e.code,
                format!(
                    "{}; nothing was changed. Mend that file, or ahjo uninstall {} {}",
                    e.message,
                    product.name,
                    file.file_stem().unwrap_or_default().to_string_lossy()
                ),
            )
        })?);
    }
    Ok(Some(Installed {
        product,
        program,
        instances: loaded,
    }))
}

/// Whether a brain is served, and so searched, on this machine.
fn searches_here(product: Product, instances: &[Instance]) -> bool {
    product.name == "brain" && instances.iter().any(|it| it.here().is_ok())
}

/// A product's part: its new program from the release, from `--from`, or
/// beside the new `ahjo`, and its instances that run here.
fn product_part(
    flags: &Flags,
    scope: Scope,
    release: Option<&release::Release>,
    units: &Path,
    installed: Installed,
) -> Result<Part, Error> {
    let Installed {
        product,
        program,
        instances,
    } = installed;
    let record = Record::program(product)?;
    let lacking = |where_: String| {
        Error::new(
            "no_binary",
            format!(
                "{where_} has no {} program, and {} is installed here; nothing was changed. \
                 Upgrade the others alone: ahjo upgrade swarm, or ahjo upgrade {}",
                product.name,
                product.title,
                PRODUCTS
                    .iter()
                    .filter(|other| other.name != product.name)
                    .map(|other| other.name)
                    .collect::<Vec<_>>()
                    .join(" or ")
            ),
        )
    };
    let from = match release {
        Some(release) => (release.programs.iter())
            .find(|(name, _)| name == product.name)
            .map(|(_, path)| path.clone())
            .ok_or_else(|| lacking(release.label()))?,
        None => {
            let given = match (scope, &flags.from) {
                (Scope::Product(_), Some(from)) => from.clone(),
                (_, from) => from
                    .clone()
                    .map_or_else(
                        || {
                            std::env::current_exe().map_err(|e| {
                                Error::new("io", format!("finding the running ahjo: {e}"))
                            })
                        },
                        Ok,
                    )?
                    .with_file_name(product.name),
            };
            std::fs::canonicalize(&given).map_err(|e| match scope {
                Scope::Product(_) => Error::new(
                    "no_binary",
                    format!(
                        "{}: {e}; give the {} program with --from",
                        given.display(),
                        product.name
                    ),
                ),
                _ => lacking(format!(
                    "{}",
                    given.parent().unwrap_or(Path::new(".")).display()
                )),
            })?
        }
    };
    if std::fs::canonicalize(&program).is_ok_and(|installed| installed == from) {
        return Err(Error::new(
            "upgrade_same_binary",
            format!(
                "{} is the installed {}; give the new build with --from",
                from.display(),
                product.name
            ),
        ));
    }
    if !record.may_replace(&program) {
        return Err(Error::new(
            "not_ours",
            format!(
                "{} changed since ahjo install put it there, so it is not replaced; nothing was \
                 changed. Move it away and ahjo install {} again",
                program.display(),
                product.name
            ),
        ));
    }
    // Its app goes along; one of the user's own stays.
    let mut left = Vec::new();
    let mut swaps = vec![Swap::new(
        Some(product.name),
        from.clone(),
        program.clone(),
        Some(record),
    )];
    let app = match release {
        Some(release) => (release.programs.iter())
            .find(|(name, _)| name == product.app)
            .map(|(_, path)| path.clone()),
        None => std::fs::canonicalize(app_beside(product, &from)).ok(),
    };
    if let Some(app) = app {
        let to = app_beside(product, &program);
        go_along(
            Some(product.app),
            app,
            to,
            Record::app(product)?,
            &mut swaps,
            &mut left,
        );
    }
    // What a brain served here searches with goes along too. It is no
    // program: the machines that follow this one are handed it apart
    // (`apps::hand_out`).
    if searches_here(product, &instances) {
        for file in model::beside(&from)? {
            let model::File { from, to, record } = file;
            go_along(None, from, to, record, &mut swaps, &mut left);
        }
    }
    let version = version_of_program(&from, product.name)?;
    let old = version_of_program(&program, product.name).ok();
    let mut servers = Vec::new();
    for instance in instances {
        let Place::Here(here) = &instance.place else {
            continue;
        };
        let unit = service(product, &instance.name);
        // One that does not run is replaced, and starts as the new build
        // when it is started.
        let now = match units.join(&unit).exists() {
            true => state(&unit),
            false => continue,
        };
        if !matches!(&*now, "active" | "activating") {
            continue;
        }
        servers.push(Server {
            label: format!("{} \"{}\"", product.title, instance.name),
            service: unit,
            listen: here.listen.to_string(),
            named: Some((product.name.into(), instance.name.clone())),
            pid: None,
            restarted: false,
            crashed: now == "activating",
            still_down: None,
            closed: Vec::new(),
            back: Back::Untouched,
        });
    }
    Ok(Part {
        title: product.title.into(),
        name: product.name.into(),
        program: program.clone(),
        version,
        old,
        swaps,
        servers,
        left,
        relays: Ok(0),
        touched: false,
    })
}

/// Has the upgrade put `new` at `to` along with a product's program, unless
/// it is there already, or what is there is the user's own: that is left,
/// and said.
fn go_along(
    name: Option<&str>,
    new: PathBuf,
    to: PathBuf,
    record: Record,
    swaps: &mut Vec<Swap>,
    left: &mut Vec<String>,
) {
    if super::same_bytes(&new, &to) {
        return;
    }
    match record.may_replace(&to) {
        true => swaps.push(Swap::new(name, new, to, Some(record))),
        false => left.push(format!("Left {}: {}.", to.display(), record.why_left(&to))),
    }
}

/// Keeps every file the upgrade replaces beside it: a hard link where it can
/// be, since [`place`] renames a new file over the old and never writes into
/// it, so the kept one stays the old build's bytes.
fn keep(parts: &mut [Part]) -> Result<(), Error> {
    for part in parts {
        for swap in &mut part.swaps {
            if swap.to.exists() {
                let kept = previous(&swap.to);
                match std::fs::remove_file(&kept) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                        return Err(io("removing", &kept, e));
                    }
                    _ => apps::link_or_copy(&swap.to, &kept)?,
                }
                swap.kept = true;
                // A copy is on the disk before what it copies is replaced.
                std::fs::File::open(&kept)
                    .and_then(|file| file.sync_all())
                    .map_err(|e| io("writing", &kept, e))?;
                super::settle_folder(&kept);
            }
        }
    }
    Ok(())
}

/// Puts every new file in, then restarts each server and waits for it to
/// answer as its new build. Answers what failed first, if anything did: a
/// stop is a failure like another.
async fn run(journal: &mut Journal, flags: &Flags, stops: &mut Stops) -> Option<String> {
    for part in &mut journal.parts {
        for swap in &mut part.swaps {
            // Recorded first, so files an upgrade cut off here put in place
            // are still known as install's own.
            let recorded = match &swap.record {
                Some(record) => record.expect(&swap.to, &swap.from),
                None => Ok(()),
            };
            if let Err(error) = recorded.and_then(|()| place(&swap.from, &swap.to)) {
                return Some(format!(
                    "putting {} in place failed: {}",
                    swap.to.display(),
                    error.message
                ));
            }
            swap.placed = true;
            part.touched = true;
            let file = swap.to.file_name().unwrap_or_default().to_string_lossy();
            match swap.name.as_str() {
                "" => step(&format!("placed {file}")),
                name => step(&format!("placed {name}")),
            }
            if let Some(signal) = stops.heard() {
                return Some(stopped(signal).message);
            }
        }
    }
    for at in 0..journal.parts.len() {
        for of in 0..journal.parts[at].servers.len() {
            // Noted first: a new server may change what is stored, which
            // the rollback puts back only for one that ran.
            journal.parts[at].servers[of].restarted = true;
            if let Err(error) = journal.save() {
                journal.parts[at].servers[of].restarted = false;
                return Some(error.message);
            }
            let part = &mut journal.parts[at];
            let is_swarm = part.is_swarm();
            let server = &mut part.servers[of];
            let before = super::closed_areas(&server.listen).await;
            let restarted = systemctl(&["restart", &server.service]);
            // One not restarted may run on as the old build: never let by.
            let let_by = server.crashed && restarted.is_ok();
            step(&format!("restarted {}", server.service));
            let failed = match restarted {
                Ok(_) => tokio::select! {
                    biased;
                    signal = stops.recv() => return Some(stopped(signal).message),
                    answered = answers(
                        &server.listen,
                        server.named(),
                        Some(&part.version),
                        false,
                        &server.service,
                        flags.timeout,
                    ) => match answered {
                        Ok(served) => {
                            let before = before.as_deref();
                            server.closed = closed_lines(&server.label, before, &served.closed);
                            // One that had crashed is no worse for it.
                            (!server.crashed)
                                .then(|| newly_closed(before, &served.closed))
                                .flatten()
                        }
                        Err(why) => Some(why),
                    },
                },
                Err(error) => Some(error.message),
            };
            step(&format!("answered {}", server.service));
            // What stopped this may have ended systemctl first.
            if let Some(signal) = stops.heard() {
                return Some(stopped(signal).message);
            }
            if let Some(why) = failed {
                if let_by {
                    server.still_down = Some(why);
                    continue;
                }
                let who = match is_swarm {
                    true => "the new build".to_owned(),
                    false => server.label.clone(),
                };
                return Some(format!(
                    "{who} {} failed: {why}. See journalctl --user -u {}",
                    part.version, server.service
                ));
            }
        }
    }
    None
}

/// The area a server closed as its new build that the build before it had
/// open: that build is put back, with its data, as for one that does not
/// start. None when the build before did not answer: `finish` says so.
fn newly_closed(before: Option<&[ClosedArea]>, now: &[ClosedArea]) -> Option<String> {
    let before = before?;
    let new = (now.iter()).find(|now| before.iter().all(|was| was.area != now.area))?;
    Some(format!("it closed the area {}: {}", new.area, new.why))
}

/// What to say of the areas `who`, a server that stays upgraded, has closed.
fn closed_lines(who: &str, before: Option<&[ClosedArea]>, now: &[ClosedArea]) -> Vec<String> {
    let was = |area: &str| match before {
        None => "Whether the build before had it open could not be asked: it did not answer",
        Some(before) if before.iter().any(|was| was.area == area) => {
            "It was closed before the upgrade too"
        }
        Some(_) => "It was open before the upgrade",
    };
    (now.iter())
        .map(|closed| {
            format!(
                "{who} serves without the area {}. {closed} {}.",
                closed.area,
                was(&closed.area)
            )
        })
        .collect()
}

/// After every part serves as its new build: records what is in place and
/// drops the kept copies.
async fn finish(
    mut parts: Vec<Part>,
    release: Option<&release::Release>,
    windows_apps: Option<PathBuf>,
    apps_dir: Option<PathBuf>,
    handout: Option<Handout>,
) -> Result<Value, Error> {
    let mut lines = Vec::new();
    match release.map(|release| &release.origin) {
        Some(release::Origin::Published) => lines.push(format!(
            "Release {} matched its signature and checksums.",
            release.expect("a release").version
        )),
        Some(release::Origin::Node(node)) => lines.push(format!(
            "The build of {node} matched its manifest, file by file."
        )),
        None => {}
    }
    lines.extend(release.into_iter().flat_map(|release| release.left.clone()));
    let mut products = Vec::new();
    // The new builds are healthy, so nothing can need the old ones again.
    // What is in place is recorded as install's own first: a record left
    // behind would have the next install refuse the program as not its own.
    let mut unrecorded = Vec::new();
    for part in &parts {
        for swap in &part.swaps {
            if let Some(record) = &swap.record
                && let Err(error) = record.keep(&swap.to)
            {
                unrecorded.push(format!("{}: {}", part.title, error.message));
            }
        }
    }
    let mut left = Vec::new();
    for part in &mut parts {
        for swap in &mut part.swaps {
            if let Err(error) = swap.forget() {
                left.push(error.message);
            }
        }
        let from = part.old.as_deref().unwrap_or("an unknown build");
        let serving: Vec<String> = (part.servers.iter())
            .filter(|server| server.still_down.is_none())
            .map(|server| match &server.named {
                Some((_, instance)) => format!("\"{instance}\" serves on {}", server.listen),
                None => format!("it serves on {}", server.listen),
            })
            .collect();
        lines.push(match (part.is_swarm(), serving.is_empty()) {
            (true, _) => format!(
                "Upgraded {} from {from} to {}; {}.",
                part.servers[0].service,
                part.version,
                serving.join("; ")
            ),
            (false, true) => format!(
                "Upgraded {} from {from} to {} at {}; none of it serves here.",
                part.title,
                part.version,
                part.program.display()
            ),
            (false, false) => format!(
                "Upgraded {} from {from} to {}: {}.",
                part.title,
                part.version,
                serving.join("; ")
            ),
        });
        lines.extend(part.left.iter().cloned());
        for server in &part.servers {
            if let Some(why) = &server.still_down {
                lines.push(format!(
                    "{} had crashed before the upgrade and does not serve as the new build \
                     either: {why}. See journalctl --user -u {}.",
                    server.label, server.service
                ));
            }
            lines.extend(server.closed.iter().cloned());
        }
        if !part.is_swarm() {
            products.push(json!({
                "product": part.name,
                "version": part.version,
                "previous": part.old,
                "binary": part.program,
                "units": part.servers.iter().map(|s| &s.service).collect::<Vec<_>>(),
                "not_serving": (part.servers.iter())
                    .filter(|s| s.still_down.is_some())
                    .map(|s| &s.service)
                    .collect::<Vec<_>>(),
            }));
        }
    }
    let swarm = parts.iter().find(|part| part.is_swarm());
    let mut summary = lines.join("\n");
    if !left.is_empty() {
        summary.push_str(&format!(
            "\nThe replaced builds' copies were not all removed: {}",
            left.join("; ")
        ));
    }
    if !unrecorded.is_empty() {
        return Err(Error::new(
            "upgrade_unrecorded",
            format!(
                "{summary}\nThe new build stays, but what was put in place was \
                 not recorded as ahjo install's ({}), so ahjo install and uninstall will take \
                 those programs for the user's own until it is.",
                unrecorded.join("; ")
            ),
        ));
    }
    if let (Some(put), Some(dir), Some(swarm)) = (&windows_apps, &apps_dir, swarm) {
        apps::prune(dir, &swarm.version)?;
        served(&swarm.servers[0].listen, &swarm.version)
            .await
            .map_err(|e| Error::new(e.code, format!("{summary} But {}", e.message)))?;
        summary.push_str(&format!(
            "\nIt hands out the Windows apps of {} from {}.",
            swarm.version,
            put.display()
        ));
    }
    // Handed out only now that the upgrade has held: a follower that sees
    // it takes a build its node keeps.
    let handed =
        handout.map(|(dir, programs, version)| apps::hand_out(&programs, &dir, &version, false));
    match handed {
        Some(Ok(apps::Handed::Now(Some(error)))) => summary.push_str(&format!(
            "\nAn older Linux build it handed out was not removed: {}",
            error.message
        )),
        Some(Ok(_)) => {}
        Some(Err(error)) => summary.push_str(&format!(
            "\nIt does not hand out this build to the machines that follow it: {}. They stay on \
             the build it handed out before until it does: once that is mended, ahjo install \
             hands this one out.",
            error.message
        )),
        None => {}
    }
    // What was not connected before, as when a server did not answer
    // install, or an older build had no connections: offered once more,
    // and never changed where there is one.
    let offered = super::connect::offer_every().await;
    for line in &offered.lines {
        summary.push_str(&format!("\n{line}"));
    }
    let main = swarm.or(parts.first()).expect("an upgrade has a part");
    let (released, node) = match release.map(|release| (&release.origin, &release.version)) {
        Some((release::Origin::Published, version)) => (Some(version), None),
        Some((release::Origin::Node(node), _)) => (None, Some(node)),
        None => (None, None),
    };
    Ok(json!({
        "summary": summary,
        "changed": true,
        "version": main.version,
        "previous": main.old,
        "release": released,
        "node": node,
        "unit": swarm.map(|swarm| &swarm.servers[0].service),
        "listen": swarm.map(|swarm| &swarm.servers[0].listen),
        "binary": swarm.map(|swarm| &swarm.program),
        "windows_apps": windows_apps,
        "products": products,
        "connected": offered.connected,
        "not_connected": offered.not_connected,
    }))
}

/// Puts every part back as it was before `failure`, and says how that went.
pub(super) async fn roll_back(mut parts: Vec<Part>, failure: String, timeout: Duration) -> Error {
    // The new servers stop first, newest first, so none writes again after
    // its files or its data are put back.
    for part in parts.iter_mut().rev() {
        for server in part.servers.iter_mut().rev() {
            if server.restarted
                && let Err(error) = systemctl(&["stop", &server.service])
            {
                server.back = Back::Failed(error.message);
            }
        }
    }
    step("stopped");
    // A part whose new server would not stop keeps its new files: the
    // build it runs stays what is in place, and the error says so.
    for part in &mut parts {
        let running = (part.servers.iter()).any(|s| matches!(s.back, Back::Failed(_)));
        for swap in &mut part.swaps {
            match running {
                true if swap.placed => {
                    swap.back = Err("its server could not be stopped, so it was left".into())
                }
                true => {}
                false => swap.put_back(),
            }
        }
    }
    step("files back");
    // Swarm's stored relay files as the build before wrote them: it does
    // not read a newer schema. Only once its node is stopped and its program
    // is back; another file that will not go back never keeps it from
    // starting.
    for part in &mut parts {
        let node_stopped =
            (part.servers.iter()).any(|s| s.restarted && matches!(s.back, Back::Untouched));
        if part.is_swarm() && node_stopped && part.program_back() {
            part.relays = Identity::config_dir()
                .map_err(|e| format!("{e:#}"))
                .and_then(|dir| ahjo_relays::put_back_upgrades(&dir).map_err(|e| e.message));
        }
    }
    for part in &mut parts {
        let program_back = part.program_back();
        let is_swarm = part.is_swarm();
        for server in &mut part.servers {
            if !server.restarted || !matches!(server.back, Back::Untouched) {
                continue;
            }
            // Its program stays the new build when another server of it
            // would not stop, or it would not go back: it runs that.
            let expected = match program_back {
                true => part.old.as_deref(),
                false => Some(part.version.as_str()),
            };
            let since = SystemTime::now();
            let started = systemctl(&["start", &server.service]);
            step(&format!("started {}", server.service));
            server.back = match started {
                Err(error) => Back::Failed(error.message),
                Ok(_) => match answers(
                    &server.listen,
                    server.named(),
                    expected,
                    is_swarm,
                    &server.service,
                    timeout.max(WAIT),
                )
                .await
                {
                    Ok(served) if program_back => Back::Serving(served.by),
                    Ok(_) => Back::StillNew,
                    Err(_) if refused_newer_data(&server.service, since) => Back::NewerData,
                    Err(why) if server.crashed => Back::Crashing(why),
                    Err(why) => Back::Failed(why),
                },
            };
        }
        if part.is_back() {
            for swap in &mut part.swaps {
                let _ = swap.forget();
            }
        }
    }
    report(&parts, &failure)
}

/// Whether `service`'s log since `since` has its server refusing its data
/// as written in a newer format: `newer_data`, as a server prints an error
/// (`message (code)`).
fn refused_newer_data(service: &str, since: SystemTime) -> bool {
    let seconds = since
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    Command::new("journalctl")
        .args(["--user", "--unit", service, "--output", "cat", "--no-pager"])
        .arg(format!("--since=@{seconds}"))
        .output()
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains("(newer_data)"))
}

/// The error a rollback ends in: `upgrade_failed` when every part serves
/// again as before, else `upgrade_rollback_failed` with each part's state.
fn report(parts: &[Part], failure: &str) -> Error {
    let mut lines = Vec::new();
    let mut relay_note = String::new();
    for part in parts {
        let old = part.old.as_deref().unwrap_or("the previous build");
        let mut said = Vec::new();
        for swap in &part.swaps {
            if let Err(why) = &swap.back {
                said.push(match swap.kept {
                    true => format!(
                        "{} is still the new build {} ({why}); the previous one is at {}",
                        swap.to.display(),
                        part.version,
                        previous(&swap.to).display()
                    ),
                    false => format!(
                        "{}, which the upgrade added, is still there ({why})",
                        swap.to.display()
                    ),
                });
            }
        }
        if said.is_empty() && !part.touched {
            said.push(format!(
                "{old} stays at {}, untouched",
                part.program.display()
            ));
        } else if said.is_empty() {
            let mut put = format!("Put {old} back at {}", part.program.display());
            if let Ok(n @ 1..) = part.relays {
                put.push_str(&format!(
                    ", with the {n} stored relay files the new build had upgraded"
                ));
            }
            said.push(put);
        }
        if let Err(e) = &part.relays {
            relay_note = format!(
                " The stored relay files it had upgraded were not put back ({e}): the previous \
                 build may not read them."
            );
        }
        for server in &part.servers {
            let who = match &server.named {
                Some((_, instance)) => format!("\"{instance}\""),
                None => "it".into(),
            };
            said.push(match &server.back {
                Back::Untouched if server.restarted => format!("{who} is stopped"),
                Back::Untouched => continue,
                Back::Serving(answered) => format!(
                    "{who} serves again on {}{}",
                    server.listen,
                    if *answered == Answered::VersionAlone {
                        " (taken on its version alone: that build does not say its process)"
                    } else {
                        ""
                    }
                ),
                Back::StillNew => format!(
                    "{who} serves on {} as the new build {}",
                    server.listen, part.version
                ),
                Back::NewerData => format!(
                    "{} {old} refuses its data, which {} {} wrote in a newer format \
                     (newer_data); the data is left as it is, and {} {} reads it. See \
                     journalctl --user -u {}",
                    server.label,
                    part.title,
                    part.version,
                    part.title,
                    part.version,
                    server.service
                ),
                Back::Crashing(why) => format!(
                    "{} had crashed before the upgrade and still does not serve: {why}",
                    server.label
                ),
                Back::Failed(why) => format!(
                    "{} does not serve again: {why}. See journalctl --user -u {}",
                    server.label, server.service
                ),
            });
        }
        lines.push((
            part.is_back(),
            format!("{}: {}.", part.title, said.join("; ")),
        ));
    }
    if lines.iter().all(|(back, _)| *back) {
        let said: Vec<&str> = lines.iter().map(|(_, line)| line.as_str()).collect();
        return Error::new(
            "upgrade_failed",
            format!("{failure}. {}{relay_note}", said.join(" ")),
        );
    }
    let said: Vec<String> = lines.iter().map(|(_, line)| format!("- {line}")).collect();
    Error::new(
        "upgrade_rollback_failed",
        format!(
            "{failure}. Putting the previous builds back failed; what each is now:\n{}{relay_note}",
            said.join("\n")
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn closed(area: &str) -> Vec<ClosedArea> {
        vec![ClosedArea {
            area: area.into(),
            passes: false,
            why: "torn".into(),
        }]
    }

    /// Only an area known to have been open before puts the old build back;
    /// every other closed one is said (ahjo-sbb7).
    #[test]
    fn a_closed_area_is_rolled_back_or_said() {
        let relays = closed("relays");
        assert!(newly_closed(Some(&[]), &relays).is_some());
        for (before, says) in [
            (Some(relays.as_slice()), "closed before the upgrade too"),
            (None, "could not be asked"),
        ] {
            assert_eq!(newly_closed(before, &relays), None);
            let said = closed_lines("Swarm's node", before, &relays).join("\n");
            assert!(said.contains("without the area relays"), "{said}");
            assert!(said.contains("torn"), "{said}");
            assert!(said.contains(says), "{said}");
        }
    }
}
