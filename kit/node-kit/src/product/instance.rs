//! One server of a product, as its config file says. The file is
//! `<config dir>/<product>/<instance>.toml`, and its name is the instance's:
//!
//! ```toml
//! [server]
//! data = "~/desk"                    # required
//! listen = "127.0.0.1:7320"          # else the product's port on loopback
//! hosts = ["rig.tail1.ts.net"]     # else only this machine reaches it
//! ```
//!
//! The other sections are the product's areas'. A development instance
//! ([`Instance::dev`]) is the same file in a folder of its own.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::Duration;

use ahjo_core::{Error, TypedCommand};
use axum::http::Method;
use serde::Deserialize;

use super::Product;
use crate::config::Config;
use crate::identity::Identity;
use crate::serve::Trust;
use crate::{NodeClient, NodeError, Unreachable, address};

/// The section of an instance's file that is the server's own.
pub const SECTION: &str = "server";

/// How long a command waits for its whole answer, unless its contract says
/// longer.
const WAIT: Duration = Duration::from_secs(5);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Section {
    data: PathBuf,
    listen: Option<SocketAddr>,
    #[serde(default)]
    hosts: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Instance {
    pub product: Product,
    /// Its file's name: lowercase letters, digits and hyphens.
    pub name: String,
    /// The folder its server keeps everything in, held by one server at a
    /// time.
    pub data: PathBuf,
    /// Port 0 takes a free one, which the data folder records.
    pub listen: SocketAddr,
    /// What other machines call this one. Empty keeps the server to this
    /// machine.
    pub hosts: Vec<String>,
    pub config: Config,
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
        let listen = section
            .listen
            .unwrap_or_else(|| SocketAddr::from((Ipv4Addr::LOCALHOST, product.port)));
        Trust::only(&section.hosts).map_err(said)?;
        // It answers only to what `hosts` names, its own address included.
        let is_named = match listen.ip() {
            ip if ip.is_loopback() => true,
            ip if ip.is_unspecified() => !section.hosts.is_empty(),
            ip => section.hosts.iter().any(|host| host.parse() == Ok(ip)),
        };
        if !is_named {
            return Err(said(bad(format!(
                "listen is {listen}, which other machines reach, and hosts does not name it"
            ))));
        }
        Ok(Instance {
            product,
            name,
            data: config.path(&section.data),
            listen,
            hosts: section.hosts,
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

    /// Runs the command `C` names on this instance's server. A refusal keeps
    /// the command's own code; `no_server` says none answers, and `timeout`
    /// that the answer took too long, when the command may still be done.
    pub async fn call<C: TypedCommand>(&self, request: &C) -> Result<C::Output, Error> {
        let who = format!("{} \"{}\"", self.product.title, self.name);
        let internal =
            |what: &str, error| Error::new("internal", format!("{} {what}: {error}", C::NAME));
        let Some(at) = self.reached_at() else {
            return Err(Error::new("no_server", format!("{who} is not running")));
        };
        let body = serde_json::to_value(request)
            .map_err(|error| internal("request does not encode", error))?;
        let client = NodeClient::of_server(at.clone(), self.label());
        let path = format!("/api/call/{}", C::NAME);
        let within = C::TIMEOUT.unwrap_or(WAIT);
        let asked = client.request(Method::POST, &path, Some(body), None);
        let answer = match tokio::time::timeout(within, asked).await {
            Ok(Ok((answer, _))) => answer,
            Ok(Err(error)) => {
                return Err(match error.downcast::<NodeError>() {
                    Ok(refused) => Error::new(refused.code, refused.message),
                    Err(error) => {
                        let why = match error.downcast_ref::<Unreachable>() {
                            Some(unreachable) => unreachable.why.clone(),
                            None => format!("{error:#}"),
                        };
                        Error::new("no_server", format!("{who} does not answer at {at}: {why}"))
                    }
                });
            }
            Err(_) => {
                return Err(Error::new(
                    "timeout",
                    format!(
                        "{who} did not answer {} within {} s; it may still do it",
                        C::NAME,
                        within.as_secs()
                    ),
                ));
            }
        };
        serde_json::from_value(answer).map_err(|error| internal("answer does not read", error))
    }

    /// `host:port` this machine reaches its server at: none for a free port
    /// no running server has recorded.
    fn reached_at(&self) -> Option<String> {
        let mut at = match self.listen.port() {
            0 => address::recorded(&self.data)?.parse().ok()?,
            _ => self.listen,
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

fn bad(message: String) -> Error {
    Error::new("bad_config", message)
}

/// The variable that says which instance a product's command means.
fn variable(product: Product) -> String {
    format!("AHJO_{}", product.name.to_ascii_uppercase())
}

fn well_named(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn find_in(product: Product, folder: &Path, named: Option<&str>) -> Result<Instance, Error> {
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
        let (ours, theirs) = (real(&dev.data), real(&other.data));
        if ours.starts_with(&theirs) || theirs.starts_with(&ours) {
            return Err(Error::new(
                "live_data",
                format!(
                    "{} is the data of {} \"{}\", which is installed here; \
                     a development server needs its own",
                    dev.data.display(),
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
        port: 7399,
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
        assert_eq!(plain.data, dir.path().join("hall"));
        assert_eq!(plain.listen.to_string(), "127.0.0.1:7399");
        assert!(plain.hosts.is_empty());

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
        let dev = dev_beside(LAMPS, &build, &config).unwrap();
        assert_eq!(dev.data, build.join("data"));
        assert_eq!(dev.listen.port(), 0);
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
