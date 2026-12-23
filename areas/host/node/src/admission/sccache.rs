//! sccache's server. The first build that finds none starts it, and then it
//! is part of that job: it holds the job's room until it has been idle for
//! long, and dies with the job's scope. So it is started before the job, in a
//! scope of its own.

use std::ffi::OsString;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sccache {
    pub program: OsString,
    pub port: u16,
}

impl Sccache {
    /// The sccache that cargo will start by this environment, or by the
    /// user's own configuration of cargo; none when it starts none.
    pub fn of(variable: impl Fn(&str) -> Option<OsString>) -> Option<Sccache> {
        let program = variable("RUSTC_WRAPPER")
            .or_else(|| variable("CARGO_BUILD_RUSTC_WRAPPER"))
            .or_else(|| {
                let home = variable("CARGO_HOME").map(PathBuf::from);
                let home = home.or_else(|| Some(Path::new(&variable("HOME")?).join(".cargo")))?;
                let text = std::fs::read_to_string(home.join("config.toml")).ok()?;
                let config: toml::Table = toml::from_str(&text).ok()?;
                let wrapper = config.get("build")?.get("rustc-wrapper")?;
                Some(wrapper.as_str()?.into())
            })?;
        let port = variable("SCCACHE_SERVER_PORT").and_then(|port| port.to_str()?.parse().ok());
        (Path::new(&program).file_name()? == "sccache").then(|| Sccache {
            port: port.unwrap_or(4226),
            program,
        })
    }

    pub(super) fn is_serving(&self) -> bool {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, self.port));
        TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_ok()
    }

    pub(super) fn unit(&self) -> String {
        format!("sccache-{}.scope", self.port)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_the_wrapper_cargo_would_start() {
        let home = ahjo_testkit::fresh_dir("sccache-home");
        let of = |variables: &[(&str, &str)]| {
            Sccache::of(|name| {
                let found = variables.iter().find(|(known, _)| *known == name);
                found.map(|(_, value)| value.into())
            })
        };
        let is = |program: &str, port| {
            Some(Sccache {
                program: program.into(),
                port,
            })
        };
        let cargo_home = ("CARGO_HOME", home.to_str().unwrap());
        assert_eq!(of(&[cargo_home]), None);
        let config = "[build]\nrustc-wrapper = \"/bin/sccache\"\n";
        std::fs::write(home.join("config.toml"), config).unwrap();
        assert_eq!(of(&[cargo_home]), is("/bin/sccache", 4226));
        assert_eq!(of(&[cargo_home, ("RUSTC_WRAPPER", "")]), None);
        assert_eq!(of(&[cargo_home, ("RUSTC_WRAPPER", "other")]), None);
        let port = ("SCCACHE_SERVER_PORT", "5000");
        assert_eq!(
            of(&[("CARGO_BUILD_RUSTC_WRAPPER", "sccache"), port]),
            is("sccache", 5000)
        );
        std::fs::remove_dir_all(home).unwrap();
    }
}
