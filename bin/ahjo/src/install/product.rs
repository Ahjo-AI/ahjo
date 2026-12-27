//! `ahjo install <product> [NAME]` and `ahjo uninstall <product> [NAME]`:
//! one instance of Ahjo Desk or Ahjo Brain on this machine
//! (`ahjo_node_kit::product::PRODUCTS`).
//!
//! An instance is its file, `<config dir>/<product>/<NAME>.toml`, which
//! this is the only writer of: it writes the `[server]` section and keeps
//! every other one. One served here gets a data folder, an address and a
//! systemd user unit, `ahjo-<product>-<NAME>.service`, that runs
//! `<program> serve <file>`. One served by another machine, its home, gets
//! only `[server] home`: no unit, no data, no server here. The product's
//! program, shared by its instances, goes in `<root>/bin/<product>`, and
//! what is there and not install's own is never replaced ([`placed`]). Its
//! app goes beside it, and `ahjo` itself where Swarm's node is not here. A
//! brain served here also gets what it searches by meaning with ([`model`]).

use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::time::Duration;

use ahjo_core::Error;
use ahjo_node_kit::identity::Identity;
use ahjo_node_kit::product::{Instance, PRODUCTS, Product, SECTION};
use ahjo_node_kit::{NodeClient, VERSION};
use axum::http::Method;
use serde_json::{Value, json};

use super::app_address::{self, Said};
use super::connect::{self, App};
use super::model;
use super::placed::{self, Offered, Record, app_beside};
use super::unit::ServerUnit;
use super::{
    answers, home, io, linux_only, same_bytes, state, systemctl, unit_dir, version_of_program,
    write_text,
};

pub const INSTALL_USAGE: &str = "usage: ahjo install desk|brain [NAME] [--data dir] \
[--listen addr:port] [--host name] [--home host[:port]] [--backup folder] [--from file] [--app file] \
[--root dir] [--unit-dir dir] \
[--timeout seconds] [--json]";

pub const UNINSTALL_USAGE: &str =
    "usage: ahjo uninstall desk|brain [NAME] [--unit-dir dir] [--json]";

pub const INSTALL_HELP: &str = "Set up one instance of Ahjo Desk or Ahjo Brain
here as a systemd user unit, and wait until it answers. NAME is the
workspace's, such as grove (default main). Run again it changes only what
differs; a running instance's program is not replaced (ahjo upgrade does
that). Its file is <config dir>/<product>/NAME.toml, and only [server] in it
is written: what else it says stays. With an app of the same NAME here
that it uses or that uses it (Swarm counts as main), it connects them
once, and says so with how to undo it (ahjo connect).

Its app goes beside the program, and a Desk app that names no desk yet is
given this one's address. Without Swarm's node here, ahjo itself goes there
too, for ahjo upgrade and ahjo uninstall. A file there that ahjo install did
not put is left as it is.

  --data      dir: where it keeps everything (default
              ~/.local/share/ahjo/<product>/NAME)
  --listen    addr:port: where it listens (default the product's port on
              127.0.0.1, or the next one nothing here uses)
  --host      name: what other machines call this one, which it then answers
              to; forward its port to them with tailscale serve. Without it
              only this machine reaches it
  --home      host[:port]: the machine that serves this instance. Nothing is
              served here: the command reaches it there, and NAME defaults to
              the instance it serves
  --backup    folder: a desk backup's. A new desk is made from it, with its
              name (unless NAME is given), asks and settings, but not its
              [server], and then started
  --from      file: the program to put in place (default: the one beside
              this ahjo). What a brain searches by meaning with comes from
              the folder brain-model beside it
  --app       file: the app to put beside it (default: ahjo-desk or
              ahjo-brain beside that program, when there)
  --root      dir: the program goes in <root>/bin (default ~/.local)
  --unit-dir  dir: where units live (default ~/.config/systemd/user)
  --timeout   seconds to wait for it to answer (default 30)";

pub const UNINSTALL_HELP: &str = "Stop and remove one instance's unit.
Its data folder stays, and its file moves aside to NAME.toml.removed, which
ahjo install of the same NAME takes back. The program and the app, and what
a brain searches by meaning with, go with the product's last instance, and ahjo itself with the last of all where
Swarm's node is not installed. Other instances are not touched.

  --unit-dir  dir: where units live (default ~/.config/systemd/user)";

/// The instance a command names, and how.
#[derive(Clone)]
struct Flags {
    product: Product,
    name: Option<String>,
    data: Option<PathBuf>,
    listen: Option<SocketAddr>,
    host: Option<String>,
    home: Option<String>,
    backup: Option<PathBuf>,
    from: Option<PathBuf>,
    app: Option<PathBuf>,
    root: Option<PathBuf>,
    unit_dir: Option<PathBuf>,
    timeout: Duration,
}

/// Runs `ahjo install|uninstall <product> ...`.
pub async fn run(verb: &str, args: &[String]) -> Result<Value, Error> {
    let flags = parse(verb, args)?;
    linux_only()?;
    // A product's instances share a program, which an upgrade changes too.
    let _held = super::follow::lock()?;
    match verb {
        "install" => match &flags.backup {
            Some(folder) => from_backup(&flags, folder).await,
            None => install(&flags).await,
        },
        _ => uninstall(&flags),
    }
}

/// Whether the command line reads.
pub fn reads(verb: &str, args: &[String]) -> bool {
    parse(verb, args).is_ok()
}

fn parse(verb: &str, args: &[String]) -> Result<Flags, Error> {
    let usage = match verb {
        "install" => INSTALL_USAGE,
        _ => UNINSTALL_USAGE,
    };
    let bad = |why: String| Error::new("bad_arguments", format!("{why}\n{usage}"));
    let (named, args) = args
        .split_first()
        .ok_or_else(|| bad("name a product".into()))?;
    let product = (PRODUCTS.iter())
        .find(|product| product.name == named)
        .copied()
        .ok_or_else(|| bad(format!("{named} is not a product: desk or brain")))?;
    let mut flags = Flags {
        product,
        name: None,
        data: None,
        listen: None,
        host: None,
        home: None,
        backup: None,
        from: None,
        app: None,
        root: None,
        unit_dir: None,
        timeout: Duration::from_secs(30),
    };
    let mut args = args.iter();
    while let Some(word) = args.next() {
        if word == "--json" {
            continue;
        }
        if !word.starts_with("--") {
            match flags.name {
                None if well_named(word) => flags.name = Some(word.clone()),
                None => {
                    return Err(bad(format!(
                        "{word}: an instance's name is lowercase letters, digits and hyphens"
                    )));
                }
                Some(_) => return Err(bad(format!("unexpected {word}"))),
            }
            continue;
        }
        let only_install = word != "--unit-dir";
        if only_install && verb != "install" {
            return Err(bad(format!("unknown flag {word}")));
        }
        let value = (args.next()).ok_or_else(|| bad(format!("{word} needs a value")))?;
        match word.as_str() {
            "--data" => flags.data = Some(value.into()),
            "--listen" => {
                let listen: SocketAddr = (value.parse()).map_err(|_| {
                    bad(format!(
                        "--listen {value}: an address such as 127.0.0.1:7320"
                    ))
                })?;
                if listen.ip().is_unspecified() {
                    return Err(bad(format!(
                        "--listen {value} opens it to every network this machine is on; \
                         give its tailnet address, or --host with tailscale serve"
                    )));
                }
                flags.listen = Some(listen);
            }
            "--host" => flags.host = Some(value.clone()),
            "--home" => flags.home = Some(value.clone()),
            "--backup" => flags.backup = Some(value.into()),
            "--from" => flags.from = Some(value.into()),
            "--app" => flags.app = Some(value.into()),
            "--root" => flags.root = Some(value.into()),
            "--unit-dir" => flags.unit_dir = Some(value.into()),
            "--timeout" => {
                let seconds: f64 = (value.parse())
                    .map_err(|_| bad(format!("--timeout {value}: not a number of seconds")))?;
                flags.timeout = Duration::from_secs_f64(seconds);
            }
            _ => return Err(bad(format!("unknown flag {word}"))),
        }
    }
    let serves_here = flags.data.is_some() || flags.listen.is_some() || flags.host.is_some();
    if flags.home.is_some() && serves_here {
        return Err(bad(
            "--home: that machine serves it, so this one takes no --data, --listen or --host"
                .into(),
        ));
    }
    if flags.backup.is_some() && (flags.home.is_some() || product.name != "desk") {
        return Err(bad(
            "--backup makes a desk served here; it goes with neither --home nor a brain".into(),
        ));
    }
    Ok(flags)
}

/// What an instance's name may be: its file's name (as the node kit reads
/// it).
pub(super) fn well_named(name: &str) -> bool {
    !name.is_empty()
        && (name.bytes()).all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// `<config dir>/<product>`, where its instances' files are.
pub fn folder(product: Product) -> Result<PathBuf, Error> {
    Ok(Identity::config_dir()
        .map_err(|e| Error::new("no_home", format!("{e:#}")))?
        .join(product.name))
}

/// The unit of an instance: `ahjo-<product>-<name>.service`.
pub fn service(product: Product, name: &str) -> String {
    format!("ahjo-{}-{name}.service", product.name)
}

/// The instance files in `folder`, by name.
pub fn files(folder: &Path) -> Result<Vec<PathBuf>, Error> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io("reading", folder, e)),
    };
    let mut files: Vec<PathBuf> = (entries.filter_map(|entry| entry.ok()))
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "toml")
        })
        .collect();
    files.sort();
    Ok(files)
}

/// The `[server]` table of an instance file's text, as written.
fn server_of(text: &str) -> toml_edit::Table {
    let document: toml_edit::DocumentMut = text.parse().unwrap_or_default();
    (document.get(SECTION).and_then(|item| item.as_table()))
        .cloned()
        .unwrap_or_default()
}

/// Makes a new desk from the backup in `folder`. One that fails leaves
/// neither its file, its unit nor its data, and the desks that were here
/// keep the program they had: the backup still has it all.
async fn from_backup(flags: &Flags, folder: &Path) -> Result<Value, Error> {
    let product = flags.product;
    let name = match &flags.name {
        Some(name) => name.clone(),
        None => backed_name(folder)?,
    };
    let file = self::folder(product)?.join(format!("{name}.toml"));
    let removed = file.with_extension("toml.removed");
    let unit = unit_dir(flags.unit_dir.as_deref())?.join(service(product, &name));
    let data = match &flags.data {
        Some(data) => std::path::absolute(data).map_err(|e| io("finding", data, e))?,
        None => data_home()?.join("ahjo").join(product.name).join(&name),
    };
    // Whatever is there is somebody's: only what this makes is ever removed.
    let is_empty = |dir: &Path| std::fs::read_dir(dir).is_ok_and(|mut all| all.next().is_none());
    let there = [&file, &removed, &unit]
        .into_iter()
        .find(|path| std::fs::symlink_metadata(path).is_ok())
        .or(Some(&data).filter(|data| std::fs::symlink_metadata(data).is_ok() && !is_empty(data)));
    if let Some(there) = there {
        return Err(Error::new(
            "desk_exists",
            format!(
                "{} is there, of a desk called {name}, and nothing is written over it: \
                 give another NAME, or move it away first",
                there.display()
            ),
        ));
    }
    let had_data = data.exists();
    let record = Record::program(product)?;
    let record_file = record.0.clone();
    let record_before = std::fs::read_to_string(&record_file).ok();
    let shared = record.file();
    // The program the desks here share, by a second name until this is done:
    // install puts another in its place with a rename.
    let kept = match &shared {
        Some(program) if program.exists() => {
            let kept = program.with_file_name(format!(".{}.before", product.name));
            if kept.exists() {
                // Left by one that was cut short: the only copy of what the
                // desks here ran, unless nothing was put in its place.
                if !same_bytes(&kept, program) {
                    return Err(Error::new(
                        "restore_unfinished",
                        format!(
                            "{kept} is there: the program {} was before an install from a \
                             backup that did not finish. To go back to it, run ahjo install {} \
                             NAME --from {kept} for a desk served here; then remove it and run \
                             this again",
                            program.display(),
                            product.name,
                            kept = kept.display(),
                        ),
                    ));
                }
                std::fs::remove_file(&kept).map_err(|e| io("removing", &kept, e))?;
            }
            // Whole or not at all: a copy cut short is not what ran here.
            let next = program.with_file_name(format!(".{}.before.new", product.name));
            match std::fs::remove_file(&next) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(io("removing", &next, e));
                }
                _ => {}
            }
            let copied = super::apps::link_or_copy(program, &next).and_then(|()| {
                std::fs::rename(&next, &kept).map_err(|e| io("keeping", program, e))
            });
            if let Err(error) = copied {
                // It may not be there; the next install removes what is.
                let _ = std::fs::remove_file(&next);
                return Err(error);
            }
            Some((program.clone(), kept))
        }
        _ => None,
    };
    let flags = Flags {
        name: Some(name.clone()),
        data: Some(data.clone()),
        ..flags.clone()
    };
    let beside_before =
        [Record::app(product)?, Record::ahjo()?].map(|record| (record.clone(), record.0.exists()));
    let error = match install(&flags).await {
        Ok(mut done) => {
            // The desk is made, whatever becomes of the copy.
            if let Some((_, kept)) = &kept
                && let Err(e) = std::fs::remove_file(kept)
            {
                let said = done["summary"].as_str().unwrap_or_default();
                done["summary"] = json!(format!("{said}\nRemove {}: {e}", kept.display()));
            }
            return Ok(done);
        }
        Err(error) => error,
    };
    let mut left = Vec::new();
    if unit.exists() {
        let unit_name = service(product, &name);
        // Nothing is taken from under a server that still runs.
        if let Err(stopping) = systemctl(&["stop", &unit_name]) {
            let mut why = format!(
                "{}; {unit_name} could not be stopped ({}) and is left as it is",
                error.message, stopping.message
            );
            if let Some((program, kept)) = &kept {
                why += &format!("; {} as it was is {}", program.display(), kept.display());
            }
            return Err(Error::new(error.code, why));
        }
        left.extend(
            systemctl(&["disable", "--quiet", &unit_name])
                .err()
                .map(|e| e.message),
        );
    }
    let mut gone = |what: std::io::Result<()>, path: &Path| match what {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            left.push(format!("{}: {e}", path.display()));
        }
        _ => {}
    };
    gone(std::fs::remove_file(&unit), &unit);
    gone(std::fs::remove_file(&file), &file);
    // The folder that was there may be a mount or a link, with its own
    // owner and rights: it stays, and is emptied.
    let made = match had_data {
        true => std::fs::read_dir(&data)
            .and_then(Iterator::collect::<std::io::Result<Vec<_>>>)
            .map(|all| all.into_iter().map(|entry| entry.path()).collect()),
        false => Ok(vec![data.clone()]),
    };
    match made {
        Ok(made) => {
            for path in made {
                let is_dir = std::fs::symlink_metadata(&path).is_ok_and(|it| it.is_dir());
                let removed = match is_dir {
                    true => std::fs::remove_dir_all(&path),
                    false => std::fs::remove_file(&path),
                };
                gone(removed, &path);
            }
        }
        Err(e) => gone(Err(e), &data),
    }
    // So do an app and an `ahjo` it was the first to put here.
    for (record, was_there) in &beside_before {
        if !was_there && let Err(e) = record.remove() {
            gone(Err(std::io::Error::other(e.message)), &record.0);
        }
    }
    // A program put where there was none, or in another --root, goes.
    // One the user has put there since, such as a link, is theirs.
    let put = record.file();
    let put = put.filter(|put| kept.as_ref().is_none_or(|(program, _)| program != put));
    if let Some(put) = put.filter(|put| record.is_ours(put)) {
        gone(std::fs::remove_file(&put), &put);
    }
    let mut is_back = true;
    if let Some((program, kept)) = &kept {
        if same_bytes(kept, program) {
            gone(std::fs::remove_file(kept), kept);
        } else {
            // The record knows both programs until this is done.
            if let Err(e) = record.expect(program, kept) {
                gone(Err(std::io::Error::other(e.message)), &record_file);
            }
            let back = std::fs::rename(kept, program).map_err(|e| {
                let why = format!("{} as it was, not put back: {e}", program.display());
                std::io::Error::other(why)
            });
            is_back = back.is_ok();
            gone(back, kept);
        }
    }
    if is_back {
        match &record_before {
            Some(text) => {
                if let Err(e) = write_text(&record_file, text) {
                    gone(Err(std::io::Error::other(e.message)), &record_file);
                }
            }
            None => gone(std::fs::remove_file(&record_file), &record_file),
        }
    }
    left.extend(systemctl(&["daemon-reload"]).err().map(|e| e.message));
    let after = match left.is_empty() {
        true => "nothing of it was left here".to_owned(),
        false => format!("left here: {}", left.join("; ")),
    };
    Err(Error::new(
        error.code,
        format!("{}; {after}", error.message),
    ))
}

/// What the desk backed up in `folder` was called.
fn backed_name(folder: &Path) -> Result<String, Error> {
    let whole = folder.join("backup.json");
    let none = |why: String| {
        let why = format!("{}: no desk's backup ({why})", folder.display());
        Error::new("no_backup", why)
    };
    let text = std::fs::read_to_string(&whole).map_err(|e| none(e.to_string()))?;
    let backed: Value = serde_json::from_str(&text).map_err(|e| none(e.to_string()))?;
    (backed["instance"].as_str().filter(|name| well_named(name)))
        .map(str::to_owned)
        .ok_or_else(|| none("it does not say its name; give NAME".into()))
}

/// Has the desk's own `program` fill the instance `file` from the backup in
/// `folder`, and gives the instance the backup's settings, all but where it
/// is served. Says what the backup lacks.
fn restore(program: &Path, folder: &Path, file: &Path) -> Result<Vec<String>, Error> {
    let failed = |why: String| Error::new("restore_failed", why);
    let out = std::process::Command::new(program)
        .arg("restore")
        .args([folder, file])
        .arg("--json")
        .output()
        .map_err(|e| io("running", program, e))?;
    // It also fails when files are missing from the backup, with the desk
    // restored: then it has said so.
    let Ok(restored) = serde_json::from_slice::<Value>(&out.stdout) else {
        return Err(failed(
            String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        ));
    };
    let bad = |why: String| failed(format!("the settings in {}: {why}", folder.display()));
    let mut settings: toml_edit::DocumentMut = (restored["settings"].as_str())
        .ok_or_else(|| bad("there are none".into()))?
        .parse()
        .map_err(|e: toml_edit::TomlError| bad(e.to_string()))?;
    let text = std::fs::read_to_string(file).map_err(|e| io("reading", file, e))?;
    settings.insert(SECTION, toml_edit::Item::Table(server_of(&text)));
    write_text(file, &settings.to_string())?;
    let lacks = restored["lacks"].as_array().cloned().unwrap_or_default();
    let named = |lack: &Value| {
        let of = |key: &str| lack[key].as_str().unwrap_or_default().to_owned();
        format!(
            "not in the backup: {} {} ({})",
            of("ask"),
            of("name"),
            of("why")
        )
    };
    Ok(lacks.iter().map(named).collect())
}

async fn install(flags: &Flags) -> Result<Value, Error> {
    let product = flags.product;
    let folder = folder(product)?;
    // The home's instance names a client's file: its server answers only to
    // that name.
    let mut away = None;
    if let Some(given) = &flags.home {
        away = Some((
            given.clone(),
            asked(&at_home(given, product), product).await,
        ));
    }
    let name = match (&flags.name, &away) {
        (Some(name), _) => name.clone(),
        (None, Some((_, Ok(served)))) => served.clone(),
        (None, Some((given, Err(why)))) => {
            return Err(Error::new(
                "home_unreachable",
                format!(
                    "{given} does not say which instance it serves ({why}); name it: \
                     ahjo install {} NAME --home {given}",
                    product.name
                ),
            ));
        }
        (None, None) => "main".into(),
    };
    if let Some((given, Ok(served))) = &away
        && *served != name
    {
        return Err(Error::new(
            "wrong_instance",
            format!(
                "{given} serves {} \"{served}\", not \"{name}\"; this machine's file is named \
                 after the instance it uses",
                product.title
            ),
        ));
    }
    let file = folder.join(format!("{name}.toml"));
    let removed = file.with_extension("toml.removed");
    let mut did = Vec::new();
    if !file.exists() && removed.exists() {
        std::fs::rename(&removed, &file).map_err(|e| io("taking back", &removed, e))?;
        did.push(format!("took back {}", file.display()));
    }
    let before = std::fs::read_to_string(&file).unwrap_or_default();
    let units = unit_dir(flags.unit_dir.as_deref())?;
    let unit_name = service(product, &name);
    let unit_file = units.join(&unit_name);
    if away.is_some() && unit_file.exists() {
        return Err(Error::new(
            "served_here",
            format!(
                "{} \"{name}\" is served here ({unit_name}); ahjo uninstall {} {name} first",
                product.title, product.name
            ),
        ));
    }

    // The program, shared by the product's instances.
    let from = match &flags.from {
        Some(from) => from.clone(),
        None => std::env::current_exe()
            .map_err(|e| Error::new("io", format!("finding the running ahjo: {e}")))?
            .with_file_name(product.name),
    };
    let from = std::fs::canonicalize(&from).map_err(|e| {
        // A release puts in one product, so beside an ahjo that came with
        // another there is no program of this one (ahjo-ssz1.18). It would
        // serve one here, which is not what --home asks for.
        let or = match (&flags.from, &flags.home) {
            (Some(_), _) | (_, Some(_)) => String::new(),
            (None, None) => format!(
                "; {} comes with a release: curl -fsSL {}/latest/download/install.sh | sh -s -- {}; \
                 or",
                product.title,
                super::release::RELEASES,
                product.name
            ),
        };
        Error::new(
            "no_binary",
            format!(
                "{}: {e}{or}{} give the {} program with --from",
                from.display(),
                if or.is_empty() { ";" } else { "" },
                product.name
            ),
        )
    })?;
    let version = version_of_program(&from, product.name)?;
    let app = match &flags.app {
        Some(app) => {
            let wrong =
                |why: String| Error::new("no_binary", format!("--app {}: {why}", app.display()));
            let app = std::fs::canonicalize(app).map_err(|e| wrong(e.to_string()))?;
            if !app.is_file() {
                return Err(wrong("not a file".into()));
            }
            Some(app)
        }
        None => Some(app_beside(product, &from)).filter(|app| app.is_file()),
    };
    // Only a brain served here is searched here.
    let model = match product.name == "brain" && away.is_none() {
        true => {
            if let Err(e) = std::process::Command::new("git").arg("--version").output() {
                return Err(Error::new(
                    "no_git",
                    format!("Ahjo Brain keeps its pages' history in Git, and git did not run: {e}"),
                ));
            }
            Some(model::beside(&from)?)
        }
        false => None,
    };
    let root = match &flags.root {
        Some(root) => root.clone(),
        None => home()?.join(".local"),
    };
    let program = root.join("bin").join(product.name);
    // The product's instances share one program.
    let record = Record::program(product)?;
    if let Some(shared) = record.file()
        && shared != program
        && !files(&folder)?.is_empty()
    {
        return Err(Error::new(
            "other_root",
            format!(
                "{}'s instances here run {}; give the --root it is in",
                product.title,
                shared.display()
            ),
        ));
    }
    let program_changed = !same_bytes(&from, &program);
    if program_changed && std::fs::symlink_metadata(&program).is_ok() {
        if !record.is_ours(&program) {
            return Err(Error::new(
                "not_ours",
                format!(
                    "{} is there and ahjo install did not put it; give --root to put {} \
                     elsewhere, or move that file",
                    program.display(),
                    product.title
                ),
            ));
        }
        let running: Vec<String> = (files(&folder)?.iter())
            .filter_map(|path| Some(service(product, path.file_stem()?.to_str()?)))
            .filter(|unit| state(unit) == "active")
            .collect();
        if !running.is_empty() {
            return Err(Error::new(
                "install_running",
                format!(
                    "{} runs another build at {}; stop it first (systemctl --user stop {}), \
                     then run this again",
                    running.join(", "),
                    program.display(),
                    running.join(" ")
                ),
            ));
        }
    }

    // Its file's [server] section, changed in place: what else the file
    // says, and how, stays.
    let mut document: toml_edit::DocumentMut = before
        .parse()
        .map_err(|e| Error::new("bad_config", format!("{}: {e}", file.display())))?;
    let old = server_of(&before);
    let mut set: Vec<(&str, Option<toml_edit::Item>)> = Vec::new();
    let listen = match &away {
        Some((given, _)) => {
            set.push(("home", Some(toml_edit::value(given.as_str()))));
            set.extend([("data", None), ("listen", None), ("hosts", None)]);
            None
        }
        None => {
            let data = match (&flags.data, old.get("data").and_then(|item| item.as_str())) {
                (Some(data), _) => std::path::absolute(data).map_err(|e| io("finding", data, e))?,
                (None, Some(data)) => PathBuf::from(data),
                (None, None) => data_home()?.join("ahjo").join(product.name).join(&name),
            };
            let listen = match (
                flags.listen,
                old.get("listen").and_then(|item| item.as_str()),
            ) {
                (Some(listen), _) => listen,
                (None, Some(listen)) => (listen.parse()).map_err(|_| {
                    Error::new("bad_config", format!("{}: listen {listen}", file.display()))
                })?,
                (None, None) => free_port(product, &file, &units)?,
            };
            let mut hosts: Vec<String> = (old.get("hosts").and_then(|item| item.as_array()))
                .map(|hosts| {
                    hosts
                        .iter()
                        .filter_map(|h| h.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            if let Some(host) = &flags.host
                && !hosts.contains(host)
            {
                hosts.push(host.clone());
            }
            set.push(("home", None));
            set.push((
                "data",
                Some(toml_edit::value(data.to_string_lossy().as_ref())),
            ));
            set.push(("listen", Some(toml_edit::value(listen.to_string()))));
            let hosts =
                (!hosts.is_empty()).then(|| toml_edit::value(toml_edit::Array::from_iter(hosts)));
            set.push(("hosts", hosts));
            Some(listen)
        }
    };
    let server = document
        .entry(SECTION)
        .or_insert_with(toml_edit::table)
        .as_table_mut()
        .ok_or_else(|| {
            Error::new(
                "bad_config",
                format!("{}: [{SECTION}] is not a table", file.display()),
            )
        })?;
    for (key, item) in set {
        let same = |now: &toml_edit::Item, new: &toml_edit::Item| {
            now.as_value().map(|v| v.to_string().trim().to_owned())
                == new.as_value().map(|v| v.to_string().trim().to_owned())
        };
        match item {
            Some(item) if server.get(key).is_some_and(|now| same(now, &item)) => {}
            Some(item) => {
                server.insert(key, item);
            }
            None => {
                server.remove(key);
            }
        }
    }
    let text = document.to_string();
    let file_changed = text != before;
    if file_changed {
        write_text(&file, &text)?;
        // What the server will read: a mistake is refused before anything runs.
        if let Err(error) = Instance::load(product, &file) {
            match before.is_empty() {
                true => std::fs::remove_file(&file).map_err(|e| io("removing", &file, e))?,
                false => write_text(&file, &before)?,
            }
            return Err(error);
        }
        did.push(format!("wrote {}", file.display()));
    }
    if program_changed {
        record.put(&from, &program)?;
        did.push(format!("put {} at {}", from.display(), program.display()));
    }
    // Before its server starts: one that then does not answer can be
    // removed with the `ahjo` put here. One made from a backup is taken
    // away whole when it fails, so there they come last.
    let mut notes = Vec::new();
    let app = app.as_deref();
    if flags.backup.is_none() {
        beside(product, app, &program, &units, &mut did, &mut notes)?;
    }
    let model_changed = match &model {
        Some(files) => model::put(files, &mut did, &mut notes)?,
        None => false,
    };

    if let Some(folder) = &flags.backup {
        let folder = std::path::absolute(folder).map_err(|e| io("finding", folder, e))?;
        let lacks = restore(&program, &folder, &file)?;
        Instance::load(product, &file)?;
        did.push(format!(
            "filled it from {}; its connection to a brain is not in a backup",
            folder.display()
        ));
        did.extend(lacks);
    }

    let Some(listen) = listen else {
        let (given, answered) = away.expect("an instance served elsewhere has its home");
        let home_at = at_home(&given, product);
        let reach = match answered {
            Ok(_) => format!("It answers at {given}."),
            Err(why) => format!("It does not answer at {given} now: {why}."),
        };
        tell_app(product, &home_at, &mut did, &mut notes);
        let offered = connect::offer(App::Product(product), &name).await;
        let summary = format!(
            "{}\n{} \"{name}\" is served by {given}; nothing of it runs here. {reach}\n\
             Command: {}\nConfig: {}{}{}",
            said(&did),
            product.title,
            program.display(),
            file.display(),
            lines(&notes),
            lines(&offered.lines)
        );
        return Ok(json!({
            "summary": summary,
            "changed": !did.is_empty(),
            "connected": offered.connected,
            "not_connected": offered.not_connected,
            "product": product.name,
            "instance": name,
            "home": given,
            "version": version,
            "binary": program,
            "config": file,
        }));
    };

    let mut environment = Vec::new();
    for variable in ["PATH", "AHJO_TMUX"] {
        if let Some(value) = std::env::var_os(variable).filter(|v| !v.is_empty()) {
            environment.push((variable.to_owned(), value.to_string_lossy().into_owned()));
        }
    }
    // Its model is where install put it, whoever upgrades it later.
    if model.is_some() {
        let home = model::found_from()?.to_string_lossy().into_owned();
        environment.push(("XDG_DATA_HOME".into(), home));
    }
    let unit = ServerUnit {
        description: format!("{} \"{name}\"", product.title),
        binary: program.clone(),
        instance: file.clone(),
        environment,
    }
    .render();
    let unit_changed = std::fs::read_to_string(&unit_file).ok().as_deref() != Some(&unit);
    if unit_changed {
        write_text(&unit_file, &unit)?;
        systemctl(&["daemon-reload"])?;
        did.push(format!("wrote {}", unit_file.display()));
    }
    systemctl(&["enable", "--quiet", &unit_name])?;
    let was = state(&unit_name);
    if was != "active" {
        super::start(&unit_name, &was)?;
        did.push(format!("started {unit_name}"));
    } else if unit_changed || file_changed || program_changed || model_changed {
        systemctl(&["restart", &unit_name])?;
        did.push(format!("restarted {unit_name}"));
    }
    let instance = Instance::load(product, &file)?;
    let here = instance.here()?;
    let served = answers(
        &listen.to_string(),
        Some((product.name, &name)),
        Some(&version),
        false,
        &unit_name,
        flags.timeout,
    )
    .await
    .map_err(|why| {
        Error::new(
            "install_unhealthy",
            format!(
                "{unit_name} is installed and enabled, but {why}. See journalctl --user -u {unit_name}"
            ),
        )
    })?;
    let reach = match here.hosts.first() {
        None => "Only this machine reaches it.".to_owned(),
        Some(host) => format!(
            "It answers to {host}; other machines reach it once its port is forwarded: \
             tailscale serve --bg --tcp {port} tcp://127.0.0.1:{port}",
            port = listen.port()
        ),
    };
    if flags.backup.is_some() {
        beside(product, app, &program, &units, &mut did, &mut notes)?;
    }
    notes.extend(
        (served.closed.iter())
            .map(|closed| format!("It serves without the area {}. {closed}", closed.area)),
    );
    tell_app(product, &listen.to_string(), &mut did, &mut notes);
    // Beside the instances of the same name it uses or that use it, once.
    let offered = connect::offer(App::Product(product), &name).await;
    let summary = format!(
        "{}\n{} {version} \"{name}\" serves on {listen} as {unit_name}. {reach}\n\
         Program: {}\nConfig: {}\nData: {}{}{}",
        said(&did),
        product.title,
        program.display(),
        file.display(),
        here.data.display(),
        lines(&notes),
        lines(&offered.lines)
    );
    Ok(json!({
        "summary": summary,
        "changed": !did.is_empty(),
        "closed": served.closed,
        "connected": offered.connected,
        "not_connected": offered.not_connected,
        "product": product.name,
        "instance": name,
        "version": version,
        "unit": unit_name,
        "unit_file": unit_file,
        "listen": listen,
        "hosts": here.hosts,
        "binary": program,
        "config": file,
        "data": here.data,
    }))
}

/// Each line after a line break.
fn lines(said: &[String]) -> String {
    said.iter().map(|line| format!("\n{line}")).collect()
}

/// The home's address, with the product's port when it names none.
fn at_home(given: &str, product: Product) -> String {
    match given.rsplit_once(':') {
        Some((_, port)) if port.parse::<u16>().is_ok() => given.to_owned(),
        _ => format!("{given}:{}", product.port),
    }
}

/// Puts the product's app beside `program`, and `ahjo` itself where no node
/// has one. Adds what it did to `did`, and what it left to `notes`.
fn beside(
    product: Product,
    app: Option<&Path>,
    program: &Path,
    units: &Path,
    did: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Result<(), Error> {
    let mut offer = |record: Record, from: &Path, to: &Path| {
        match record.offer(from, to)? {
            Offered::Same => {}
            Offered::Put(done) => did.push(done),
            Offered::Left(why) => notes.push(why),
        }
        Ok::<(), Error>(())
    };
    if let Some(app) = app {
        offer(Record::app(product)?, app, &app_beside(product, program))?;
    }
    if !placed::has_node(units) {
        let running = std::env::current_exe()
            .map_err(|e| Error::new("io", format!("finding the running ahjo: {e}")))?;
        let (record, to) = placed::ahjo_for(program)?;
        offer(record, &running, &to)?;
    } else if let Some(old) = placed::older_ahjo(units) {
        let release = VERSION.split('+').next().unwrap_or(VERSION);
        notes.push(format!(
            "The ahjo of Ahjo Swarm here is {old}, older than this {title}, and may leave parts of \
             it behind when it upgrades or removes it. Upgrade it first: ahjo upgrade --release \
             {release}",
            title = product.title
        ));
    }
    Ok(())
}

/// Gives the product's app the server at `at`, once it is in place.
fn tell_app(product: Product, at: &str, did: &mut Vec<String>, notes: &mut Vec<String>) {
    match app_address::point_at(product, at) {
        Said::Nothing => {}
        Said::Did(done) => did.push(done),
        Said::Note(note) => notes.push(note),
    }
}

fn said(did: &[String]) -> String {
    match did.is_empty() {
        true => "Already installed; nothing changed.".into(),
        false => did.join("\n"),
    }
}

/// `$XDG_DATA_HOME`, or `~/.local/share`.
pub(super) fn data_home() -> Result<PathBuf, Error> {
    match std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        Some(dir) => Ok(PathBuf::from(dir)),
        None => Ok(home()?.join(".local/share")),
    }
}

/// Which instance the server at `at` says it is, of `product`.
async fn asked(at: &str, product: Product) -> Result<String, String> {
    let client = NodeClient::new(Some(&format!("http://{at}/"))).map_err(|e| format!("{e:#}"))?;
    let health = client.request(Method::GET, "/api/health", None, None);
    let (health, _) = match tokio::time::timeout(Duration::from_secs(5), health).await {
        Ok(answered) => answered.map_err(|e| format!("{e:#}"))?,
        Err(_) => return Err("/api/health did not answer within 5 s".into()),
    };
    match (health["product"].as_str(), health["instance"].as_str()) {
        (Some(served), Some(instance)) if served == product.name => Ok(instance.to_owned()),
        (Some(served), _) if served != product.name => {
            Err(format!("it serves {served}, not {}", product.name))
        }
        _ => Err("it does not say its instance".into()),
    }
}

/// The first port from the product's own that no other instance file here,
/// nor the node's unit, names, and that nothing listens on now.
fn free_port(product: Product, file: &Path, units: &Path) -> Result<SocketAddr, Error> {
    let mut taken = vec![7300];
    for other in PRODUCTS {
        for path in files(&folder(*other)?)? {
            if path == file {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let listen = server_of(&text)
                .get("listen")
                .and_then(|item| item.as_str().map(str::to_owned));
            let port = match listen {
                Some(listen) => listen.parse::<SocketAddr>().ok().map(|at| at.port()),
                None => Some(other.port),
            };
            taken.extend(port);
        }
    }
    let node = std::fs::read_to_string(units.join("ahjo.service")).unwrap_or_default();
    if let Ok(unit) = super::Unit::parse(&node, &units.join("ahjo.service"))
        && let Ok(at) = unit.listen.parse::<SocketAddr>()
    {
        taken.push(at.port());
    }
    (product.port..u16::MAX)
        .filter(|port| !taken.contains(port))
        .map(|port| SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
        .find(|at| TcpListener::bind(at).is_ok())
        .ok_or_else(|| Error::new("no_port", "no free port on 127.0.0.1"))
}

/// Takes one instance's unit away. Its data and its file (moved aside)
/// stay; the program goes with the product's last instance.
fn uninstall(flags: &Flags) -> Result<Value, Error> {
    let product = flags.product;
    let folder = folder(product)?;
    let name = flags.name.clone().unwrap_or_else(|| "main".into());
    let file = folder.join(format!("{name}.toml"));
    if !file.exists() {
        let have: Vec<String> = (files(&folder)?.iter())
            .filter_map(|path| Some(path.file_stem()?.to_string_lossy().into_owned()))
            .collect();
        return Err(Error::new(
            "not_installed",
            format!(
                "no {} is called {name} here{}",
                product.title,
                match have.is_empty() {
                    true => String::new(),
                    false => format!(": {}", have.join(", ")),
                }
            ),
        ));
    }
    let instance = Instance::load(product, &file).ok();
    let here = instance.as_ref().and_then(|instance| instance.here().ok());
    let data = here.map(|here| here.data.clone());
    let address = match here {
        Some(here) => Some(here.listen.to_string()),
        None => {
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            let home = server_of(&text);
            let home = home.get("home").and_then(|item| item.as_str());
            home.map(|home| at_home(home, product))
        }
    };
    let unit_name = service(product, &name);
    let units = unit_dir(flags.unit_dir.as_deref())?;
    let unit_file = units.join(&unit_name);
    let mut did = Vec::new();
    if unit_file.exists() {
        if super::stop(&unit_name)? {
            did.push(format!("stopped {unit_name}"));
        }
        systemctl(&["disable", "--quiet", &unit_name])?;
        std::fs::remove_file(&unit_file).map_err(|e| io("removing", &unit_file, e))?;
        systemctl(&["daemon-reload"])?;
        did.push(format!("removed {}", unit_file.display()));
    }
    let removed = file.with_extension("toml.removed");
    std::fs::rename(&file, &removed).map_err(|e| io("moving aside", &file, e))?;
    did.push(format!("moved {} to {}", file.display(), removed.display()));
    if let Some(address) = &address {
        match app_address::forget(product, address) {
            Said::Nothing => {}
            Said::Did(done) | Said::Note(done) => did.push(done),
        }
    }
    // The program and the app go with the last instance, and `ahjo` with
    // the last of all where no node runs it: only what install put there.
    let mut removed_program = None;
    if files(&folder)?.is_empty() {
        let mut records = vec![Record::program(product)?, Record::app(product)?];
        let ahjo = Record::ahjo()?;
        if !placed::has_product()
            && (ahjo.file()).is_some_and(|file| !placed::a_node_runs(&units, &file))
        {
            records.push(ahjo);
        }
        for (n, record) in records.iter().enumerate() {
            let Some(removed) = record.remove()? else {
                continue;
            };
            did.push(removed.said());
            if let (0, placed::Removed::Gone(program)) = (n, removed) {
                removed_program = Some(program);
            }
        }
        if product.name == "brain" {
            did.extend(model::remove()?);
        }
    }
    let kept = match &data {
        Some(data) => {
            format!(
                "its data in {} and its settings in {}",
                data.display(),
                removed.display()
            )
        }
        _ => format!("its settings in {}", removed.display()),
    };
    let summary = format!(
        "{}\nKept: {kept}. ahjo install {} {name} takes them back.",
        did.join("\n"),
        product.name
    );
    Ok(json!({
        "summary": summary,
        "product": product.name,
        "instance": name,
        "unit": unit_name,
        "removed": removed_program,
        "kept": { "data": data, "config": removed },
    }))
}
