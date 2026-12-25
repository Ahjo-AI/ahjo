//! One server of a product, as its config file says. The file is
//! `<config dir>/<product>/<instance>.toml`, and its name is the instance's:
//!
//! ```toml
//! [server]
//! data = "~/desk"                    # required
//! listen = "127.0.0.1:7320"          # else the product's port on loopback
//! hosts = ["rig.tail1.ts.net"]     # else only this machine reaches it
//! connectors = "127.0.0.1:7331"      # else no chat outside has a way in
//! ```
//!
//! On another machine of the user's, the file of the same name says only
//! where that server is, and nothing of it runs or is kept here:
//!
//! ```toml
//! [server]
//! home = "rig.tail1.ts.net"          # with :port, else the product's
//! ```
//!
//! The other sections are the product's areas'. A development instance
//! ([`Instance::dev`]) is the same file in a folder of its own.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};

use ahjo_core::Error;
use axum::http::uri::Authority;
use serde::Deserialize;

use super::Product;
use crate::address;
use crate::config::Config;
use crate::identity::Identity;
use crate::serve::Trust;

/// The section of an instance's file that is the server's own.
pub const SECTION: &str = "server";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Section {
    home: Option<String>,
    data: Option<PathBuf>,
    listen: Option<SocketAddr>,
    hosts: Option<Vec<String>>,
    connectors: Option<SocketAddr>,
}

#[derive(Clone, Debug)]
pub struct Instance {
    pub product: Product,
    /// Its file's name: lowercase letters, digits and hyphens.
    pub name: String,
    pub place: Place,
    pub config: Config,
}

/// Where an instance's server runs.
#[derive(Clone, Debug)]
pub enum Place {
    /// On this machine.
    Here(Here),
    /// On another, its home, at this host and port.
    Home(Authority),
}

#[derive(Clone, Debug)]
pub struct Here {
    /// The folder its server keeps everything in, held by one server at a
    /// time.
    pub data: PathBuf,
    /// Port 0 takes a free one, which the data folder records.
    pub listen: SocketAddr,
    /// What other machines call this one. Empty keeps the server to this
    /// machine.
    pub hosts: Vec<String>,
    /// Where chats that have a token are answered ([`super::chats`]), and
    /// nothing else is. None keeps that door closed.
    pub connectors: Option<SocketAddr>,
}

impl Instance {
    /// The instance whose file is at `path`.
    pub fn load(product: Product, path: &Path) -> Result<Instance, Error> {
        let path = &std::path::absolute(path)
            .map_err(|error| bad(format!("{}: {error}", path.display())))?;
        let name = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|stem| well_named(stem))
            .ok_or_else(|| {
                bad(format!(
                    "{} does not name an instance: lowercase letters, digits and hyphens",
                    path.display()
                ))
            })?
            .to_owned();
        let said = |error: Error| bad(format!("in {}: {}", path.display(), error.message));
        let config = Config::of_product(SECTION, path)?;
        let section: Section = config.section(SECTION).map_err(said)?;
        let place = match (section.home, section.data) {
            (Some(home), None)
                if section.listen.is_none()
                    && section.hosts.is_none()
                    && section.connectors.is_none() =>
            {
                Place::Home(home_at(&home, product.port).map_err(said)?)
            }
            (Some(_), _) => {
                return Err(said(bad(
                    "home says the server is on another machine, so data, listen, hosts \
                     and connectors are in the file there"
                        .into(),
                )));
            }
            (None, None) => {
                return Err(said(bad(
                    "[server] needs data, the server's folder, or home, the machine it is on"
                        .into(),
                )));
            }
            (None, Some(data)) => Place::Here(
                Here::read(
                    config.path(&data),
                    section.listen,
                    section.hosts.unwrap_or_default(),
                    section.connectors,
                    product,
                )
                .map_err(said)?,
            ),
        };
        Ok(Instance {
            product,
            name,
            place,
            config,
        })
    }

    /// The instance a command means: the one `named`, by name or by its
    /// file's path; else the one `AHJO_<PRODUCT>` names the same way; else
    /// the only one on this machine.
    pub fn find(product: Product, named: Option<&str>) -> Result<Instance, Error> {
        let folder = Identity::config_dir()
            .map_err(|error| bad(format!("{error:#}")))?
            .join(product.name);
        let set = std::env::var(variable(product)).ok();
        let named = named.or(set.as_deref()).filter(|named| !named.is_empty());
        find_in(product, &folder, named)
    }

    /// The folder of `product`'s instances on this machine, and each whose
    /// file is there.
    pub fn every(product: Product) -> Result<(PathBuf, Vec<Instance>), Error> {
        let folder = Identity::config_dir()
            .map_err(|error| bad(format!("{error:#}")))?
            .join(product.name);
        let files = installed(&folder)?;
        let load = |file: &PathBuf| Instance::load(product, file);
        let instances = files.iter().map(load).collect::<Result<_, _>>()?;
        Ok((folder, instances))
    }

    /// A development instance in `folder`, made there on first use: a data
    /// folder and a free port of its own. Refused when its data is an
    /// installed instance's.
    pub fn dev(product: Product, folder: &Path) -> Result<Instance, Error> {
        let installed = Identity::config_dir()
            .map_err(|error| bad(format!("{error:#}")))?
            .join(product.name);
        dev_beside(product, folder, &installed)
    }

    /// `<product>/<instance>`, as its requests and log name it.
    pub fn label(&self) -> String {
        format!("{}/{}", self.product.name, self.name)
    }

    /// The shell line after which the product's command means this instance.
    pub fn pointer(&self) -> String {
        let path = self.config.file().display().to_string();
        match cfg!(windows) {
            true => format!(
                "$env:{} = '{}'",
                variable(self.product),
                path.replace('\'', "''")
            ),
            false => format!(
                "export {}='{}'",
                variable(self.product),
                path.replace('\'', "'\\''")
            ),
        }
    }

    /// Its name as an error says it.
    pub(super) fn who(&self) -> String {
        format!("{} \"{}\"", self.product.title, self.name)
    }

    /// What its server here goes by. Refused as `not_here` for one whose
    /// home is another machine.
    pub fn here(&self) -> Result<&Here, Error> {
        match &self.place {
            Place::Here(here) => Ok(here),
            Place::Home(home) => Err(Error::new(
                "not_here",
                format!(
                    "{} runs on {}; this machine only connects to it",
                    self.who(),
                    home.host()
                ),
            )),
        }
    }

    /// `host:port` this machine reaches its server at: none for a free port
    /// no running server has recorded.
    pub(super) fn reached_at(&self) -> Option<String> {
        let here = match &self.place {
            Place::Home(home) => return Some(home.to_string()),
            Place::Here(here) => here,
        };
        let mut at = match here.listen.port() {
            0 => address::recorded(&here.data)?.parse().ok()?,
            _ => here.listen,
        };
        if at.ip().is_unspecified() {
            at.set_ip(match at.ip() {
                IpAddr::V4(_) => Ipv4Addr::LOCALHOST.into(),
                IpAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
            });
        }
        Some(at.to_string())
    }
}

impl Here {
    fn read(
        data: PathBuf,
        listen: Option<SocketAddr>,
        hosts: Vec<String>,
        connectors: Option<SocketAddr>,
        product: Product,
    ) -> Result<Here, Error> {
        let listen =
            listen.unwrap_or_else(|| SocketAddr::from((Ipv4Addr::LOCALHOST, product.port)));
        Trust::only(&hosts)?;
        // It answers only to what `hosts` names, its own address included.
        let is_named = |at: SocketAddr| match at.ip() {
            ip if ip.is_loopback() => true,
            ip if ip.is_unspecified() => !hosts.is_empty(),
            ip => hosts.iter().any(|host| host.parse() == Ok(ip)),
        };
        for (name, at) in [("listen", Some(listen)), ("connectors", connectors)] {
            if let Some(at) = at.filter(|at| !is_named(*at)) {
                return Err(bad(format!(
                    "{name} is {at}, which other machines reach, and hosts does not name it"
                )));
            }
        }
        if let Some(at) = connectors {
            if !product.door {
                return Err(bad(format!(
                    "{} has no door for chats, so it takes no connectors",
                    product.title
                )));
            }
            if at.port() != 0 && at.port() == listen.port() {
                return Err(bad(format!(
                    "connectors is {at}, whose port is the server's own; chats need another"
                )));
            }
        }
        Ok(Here {
            data,
            listen,
            hosts,
            connectors,
        })
    }
}

/// `host` or `host:port`, as the file gives it.
fn home_at(home: &str, port: u16) -> Result<Authority, Error> {
    let wrong = || {
        bad(format!(
            "home is a machine's name or address, as rig or rig:{port}, not {home:?}"
        ))
    };
    let at: Authority = home.parse().map_err(|_| wrong())?;
    if at.host().is_empty() || home.contains('@') {
        return Err(wrong());
    }
    match (at.port_u16(), home.strip_prefix(at.host())) {
        (Some(1..), _) => Ok(at),
        (None, Some("")) => format!("{home}:{port}").parse().map_err(|_| wrong()),
        _ => Err(wrong()),
    }
}

fn bad(message: String) -> Error {
    Error::new("bad_config", message)
}

/// The variable that says which instance a product's command means.
fn variable(product: Product) -> String {
    format!("AHJO_{}", product.name.to_ascii_uppercase())
}

pub(crate) fn well_named(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub(crate) fn find_in(
    product: Product,
    folder: &Path,
    named: Option<&str>,
) -> Result<Instance, Error> {
    match named {
        Some(name) if well_named(name) => {
            let path = folder.join(format!("{name}.toml"));
            if !path.exists() {
                let have = names(&installed(folder)?);
                return Err(Error::new(
                    "no_instance",
                    format!("no {} is called {name} here{have}", product.title),
                ));
            }
            Instance::load(product, &path)
        }
        Some(path) => Instance::load(product, Path::new(path)),
        None => {
            let files = installed(folder)?;
            match &files[..] {
                [] => Err(Error::new(
                    "no_instance",
                    format!("no {} is set up in {}", product.title, folder.display()),
                )),
                [only] => Instance::load(product, only),
                _ => Err(Error::new(
                    "which_instance",
                    format!(
                        "several of {} are set up here; name one{}",
                        product.title,
                        names(&files)
                    ),
                )),
            }
        }
    }
}

/// The instance files in `folder`, by name.
fn installed(folder: &Path) -> Result<Vec<PathBuf>, Error> {
    let unread = |error: std::io::Error| bad(format!("reading {}: {error}", folder.display()));
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(unread(error)),
    };
    let mut files = Vec::new();
    for entry in entries {
        let path = entry.map_err(unread)?.path();
        if path
            .extension()
            .is_some_and(|extension| extension == "toml")
        {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

/// `: a, b`, or nothing for no files.
fn names(files: &[PathBuf]) -> String {
    let names: Vec<_> = files
        .iter()
        .filter_map(|file| Some(file.file_stem()?.to_string_lossy()))
        .collect();
    match names.is_empty() {
        true => String::new(),
        false => format!(": {}", names.join(", ")),
    }
}

fn dev_beside(product: Product, folder: &Path, config: &Path) -> Result<Instance, Error> {
    let made = |path: &Path, done: std::io::Result<()>| {
        done.map_err(|error| bad(format!("making {}: {error}", path.display())))
    };
    let file = folder.join("dev.toml");
    if !file.exists() {
        made(folder, std::fs::create_dir_all(folder))?;
        let text = format!("[{SECTION}]\ndata = \"data\"\nlisten = \"127.0.0.1:0\"\n");
        made(&file, std::fs::write(&file, text))?;
    }
    let dev = Instance::load(product, &file)?;
    // An installed file that does not read stops this: its data folder is
    // not known to be another.
    for path in installed(config)? {
        let other = Instance::load(product, &path)?;
        let Place::Here(there) = &other.place else {
            continue;
        };
        let (ours, theirs) = (real(&dev.here()?.data), real(&there.data));
        if ours.starts_with(&theirs) || theirs.starts_with(&ours) {
            return Err(Error::new(
                "live_data",
                format!(
                    "{} is the data of {} \"{}\", which is installed here; \
                     a development server needs its own",
                    dev.here()?.data.display(),
                    product.title,
                    other.name
                ),
            ));
        }
    }
    Ok(dev)
}

/// `path` with the links of the part of it that exists followed.
fn real(path: &Path) -> PathBuf {
    for above in path.ancestors() {
        if let Ok(found) = above.canonicalize() {
            return found.join(path.strip_prefix(above).unwrap_or(Path::new("")));
        }
    }
    path.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAMPS: Product = Product {
        name: "lamps",
        title: "Ahjo Lamps",
        app: "ahjo-lamps",
        port: 7399,
        release: crate::product::Release::THIS,
        uses: &[],
        door: false,
    };

    fn written(folder: &Path, name: &str, text: &str) -> PathBuf {
        std::fs::create_dir_all(folder).unwrap();
        let path = folder.join(format!("{name}.toml"));
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn its_file_says_everything_and_a_mistake_in_it_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let load = |name: &str, text: &str| Instance::load(LAMPS, &written(dir.path(), name, text));
        let plain = load("hall", "[server]\ndata = \"hall\"\n").unwrap();
        assert_eq!(plain.label(), "lamps/hall");
        let here = plain.here().unwrap();
        assert_eq!(here.data, dir.path().join("hall"));
        assert_eq!(here.listen.to_string(), "127.0.0.1:7399");
        assert!(here.hosts.is_empty());
        for (home, at) in [
            ("rig", "rig:7399"),
            ("rig.tail1.ts.net:80", "rig.tail1.ts.net:80"),
            ("100.64.0.1", "100.64.0.1:7399"),
            ("[fd7a::1]", "[fd7a::1]:7399"),
            ("[fd7a::1]:80", "[fd7a::1]:80"),
        ] {
            let away = load("hall", &format!("[server]\nhome = \"{home}\"\n")).unwrap();
            assert_eq!(away.reached_at().unwrap(), at);
            assert_eq!(away.here().unwrap_err().code, "not_here");
        }

        for (text, said) in [
            ("", "data"),
            ("[server]\ndata = \"x\"\nhost = [\"rig\"]\n", "host"),
            (
                "[server]\ndata = \"x\"\nlisten = \"0.0.0.0:7399\"\n",
                "hosts",
            ),
            (
                "[server]\ndata = \"x\"\nlisten = \"100.64.0.1:7399\"\nhosts = [\"rig\"]\n",
                "100.64.0.1",
            ),
            (
                "[server]\ndata = \"x\"\nhosts = [\"localhost\"]\n",
                "localhost",
            ),
            ("[server]\ndata = \"x\"\nhosts = [\"rig:80\"]\n", "rig:80"),
            (
                "[server]\nhome = \"rig\"\ndata = \"x\"\n",
                "another machine",
            ),
            ("[server]\nhome = \"rig\"\nhosts = []\n", "another machine"),
            ("[server]\nhome = \"http://rig\"\n", "http://rig"),
            ("[server]\nhome = \"rig:\"\n", "rig:"),
            ("[server]\nhome = \"rig:0\"\n", "rig:0"),
            ("[server]\nhome = \"me@rig\"\n", "me@rig"),
            ("[server]\nhome = \"\"\n", "home is"),
        ] {
            let error = load("hall", text).unwrap_err();
            assert_eq!(error.code, "bad_config", "{text}");
            assert!(error.message.contains("hall.toml"), "{}", error.message);
            assert!(error.message.contains(said), "{}", error.message);
        }
        assert!(load("Big Hall", "[server]\ndata = \"x\"\n").is_err());
        assert!(Instance::load(LAMPS, &dir.path().join("absent.toml")).is_err());
    }

    #[test]
    fn a_command_means_the_one_named_else_the_only_one() {
        let dir = tempfile::tempdir().unwrap();
        let find = |named| find_in(LAMPS, dir.path(), named);
        assert_eq!(find(None).unwrap_err().code, "no_instance");
        let hall = written(dir.path(), "hall", "[server]\ndata = \"hall\"\n");
        assert_eq!(find(None).unwrap().name, "hall");
        written(dir.path(), "attic", "[server]\ndata = \"attic\"\n");
        let several = find(None).unwrap_err();
        assert_eq!(several.code, "which_instance");
        assert!(several.message.contains("attic, hall"), "{several}");
        assert_eq!(find(Some("attic")).unwrap().name, "attic");
        assert_eq!(find(Some(hall.to_str().unwrap())).unwrap().name, "hall");
        assert_eq!(find(Some("cellar")).unwrap_err().code, "no_instance");
    }

    #[test]
    fn a_development_instance_never_takes_installed_data() {
        let dir = tempfile::tempdir().unwrap();
        let (config, build) = (dir.path().join("config"), dir.path().join("build"));
        let live = dir.path().join("live");
        std::fs::create_dir_all(&live).unwrap();
        written(&config, "hall", "[server]\ndata = \"../live\"\n");
        written(&config, "attic", "[server]\nhome = \"rig\"\n");
        let dev = dev_beside(LAMPS, &build, &config).unwrap();
        assert_eq!(dev.here().unwrap().data, build.join("data"));
        assert_eq!(dev.here().unwrap().listen.port(), 0);
        // Kept on the next start, with what was changed in it.
        for data in [live.clone(), live.join("inside"), dir.path().to_owned()] {
            written(
                &build,
                "dev",
                &format!("[server]\ndata = '{}'\n", data.display()),
            );
            let error = dev_beside(LAMPS, &build, &config).unwrap_err();
            assert_eq!(error.code, "live_data", "{}", data.display());
            assert!(error.message.contains("hall"), "{error}");
        }
        // An installed file that does not read is no proof the data is free.
        std::fs::remove_file(build.join("dev.toml")).unwrap();
        written(&config, "attic", "[server]\n");
        assert_eq!(
            dev_beside(LAMPS, &build, &config).unwrap_err().code,
            "bad_config"
        );
    }
}
