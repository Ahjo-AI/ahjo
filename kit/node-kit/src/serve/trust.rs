//! The trust check every node makes on every HTTP request and socket
//! upgrade (SECURITY.md, Who can reach a node). `Host` must name this node: an IP
//! literal, `localhost`, or one of its own names, which defeats DNS
//! rebinding. A present `Origin` must name the same host and port as `Host`,
//! so a page from another site cannot drive the node. Clients that send no
//! `Origin` are not browsers and pass.
//!
//! Tailscale serves learned MagicDNS names over HTTPS on port 443; direct
//! connections to the node use HTTP.
//!
//! A request Tailscale Funnel brought from the public internet is refused
//! on every route, whatever the node's serve settings (SECURITY.md, the
//! Funnel rule).

use std::net::IpAddr;
use std::sync::{Arc, RwLock};

use ahjo_core::Error;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use super::authority::{Authority, Host};
use crate::Failure;
use crate::identity::hostname;

/// Set by Tailscale Funnel on requests from the public internet.
const FUNNEL: &str = "tailscale-funnel-request";

/// The names this node answers to, besides IP literals and `localhost`:
/// those it was given, and the MagicDNS names discovery learns.
#[derive(Debug, Default)]
pub struct Trust {
    names: Vec<String>,
    tailnet: RwLock<Vec<String>>,
    /// The addresses it answers to besides loopback; any when `None`.
    addresses: Option<Vec<IpAddr>>,
    /// Refuses what a proxy passed on ([`FORWARDED`]).
    closed: bool,
}

/// What proxies, Tailscale's among them, add to a request they pass on.
const FORWARDED: &[&str] = &[
    "forwarded",
    "via",
    "x-forwarded-for",
    "x-forwarded-host",
    "x-forwarded-proto",
    "x-real-ip",
    "tailscale-user-login",
];

impl Trust {
    /// Trusts this machine's hostname and each of `names`.
    pub fn local(names: impl IntoIterator<Item = String>) -> Trust {
        Trust::new(hostname().into_iter().chain(names))
    }

    pub fn new(names: impl IntoIterator<Item = String>) -> Trust {
        Trust {
            names: host_names(names),
            ..Trust::default()
        }
    }

    /// Trusts this machine's loopback and nothing else that `hosts` does not
    /// name: the names and addresses a product's server is reached by over
    /// the tailnet. With none it is closed, and also refuses what a proxy
    /// passed on. A forward that hides itself still looks like a program on
    /// this machine.
    pub fn only(hosts: &[String]) -> Result<Trust, Error> {
        let mut names = Vec::new();
        let mut addresses = Vec::new();
        for host in hosts {
            let parsed = match host.parse::<IpAddr>() {
                Ok(address) => Some(Host::Ip(address)),
                Err(_) => Authority::parse(host)
                    .filter(|authority| authority.port.is_none())
                    .map(|authority| authority.host),
            };
            match parsed {
                Some(Host::Name(name)) if name != "localhost" => names.push(name),
                Some(Host::Ip(address))
                    if !address.to_canonical().is_loopback() && !address.is_unspecified() =>
                {
                    addresses.push(address.to_canonical());
                }
                _ => {
                    return Err(Error::new(
                        "bad_config",
                        format!(
                            "{host:?} is not a name or address other machines reach this one by"
                        ),
                    ));
                }
            }
        }
        Ok(Trust {
            names: Vec::new(),
            tailnet: RwLock::new(names),
            addresses: Some(addresses),
            closed: hosts.is_empty(),
        })
    }

    /// Trusts these tailnet names from now on, instead of those learnt before.
    pub fn learn(&self, names: impl IntoIterator<Item = String>) {
        *self.tailnet.write().unwrap() = host_names(names);
    }

    /// Why the request is refused, or `None` when it may proceed.
    pub fn refusal(&self, headers: &HeaderMap) -> Option<&'static str> {
        if headers.contains_key(FUNNEL) {
            return Some("the node does not answer requests from the public internet");
        }
        if self.closed && FORWARDED.iter().any(|name| headers.contains_key(*name)) {
            return Some("this server answers only programs on its own machine");
        }
        let Some(host) = text(headers, header::HOST).and_then(Authority::parse) else {
            return Some("a Host header naming this node is required");
        };
        if !self.names_this_node(&host.host) {
            return Some("the Host header does not name this node");
        }
        match headers.get(header::ORIGIN) {
            None => None,
            Some(origin) => {
                let same = origin
                    .to_str()
                    .ok()
                    .and_then(Authority::parse_origin)
                    .is_some_and(|origin| {
                        let https = matches!(&host.host, Host::Name(name) if self.tailnet.read().unwrap().contains(name))
                            && matches!(host.port, None | Some(443));
                        let scheme = if https { "https://" } else { "http://" };
                        text(headers, header::ORIGIN).is_some_and(|value| value.starts_with(scheme))
                            && same_origin(&origin, &host, if https { 443 } else { 80 })
                    });
                (!same).then_some("the Origin header is not this node's own")
            }
        }
    }

    fn names_this_node(&self, host: &Host) -> bool {
        match host {
            Host::Ip(address) => self.addresses.as_ref().is_none_or(|addresses| {
                let address = address.to_canonical();
                address.is_loopback() || addresses.contains(&address)
            }),
            Host::Name(name) => {
                name == "localhost"
                    || self.names.contains(name)
                    || self.tailnet.read().unwrap().contains(name)
            }
        }
    }
}

/// The names among `names`, normalised as a `Host` header's are.
fn host_names(names: impl IntoIterator<Item = String>) -> Vec<String> {
    names
        .into_iter()
        .filter_map(|name| match Authority::parse(&name)?.host {
            Host::Name(name) => Some(name),
            Host::Ip(_) => None,
        })
        .collect()
}

/// Middleware refusing every request [`Trust`] does not admit with 403.
pub async fn guard(State(trust): State<Arc<Trust>>, request: Request, next: Next) -> Response {
    match trust.refusal(request.headers()) {
        Some(reason) => {
            Failure(StatusCode::FORBIDDEN, Error::new("forbidden", reason)).into_response()
        }
        None => next.run(request).await,
    }
}

/// An origin carries its port; a `Host` without one means the scheme's
/// default.
fn same_origin(origin: &Authority, host: &Authority, default_port: u16) -> bool {
    origin.host == host.host && origin.port == Some(host.port.unwrap_or(default_port))
}

fn text(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    headers.get(name)?.to_str().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal(host: Option<&str>, origin: Option<&str>) -> Option<&'static str> {
        let mut headers = HeaderMap::new();
        if let Some(host) = host {
            headers.insert(header::HOST, host.parse().unwrap());
        }
        if let Some(origin) = origin {
            headers.insert(header::ORIGIN, origin.parse().unwrap());
        }
        let trust = Trust::new(["Laptop".to_owned()]);
        trust.learn(["laptop.tail1.ts.net".to_owned()]);
        trust.refusal(&headers)
    }

    #[test]
    fn own_hosts_pass() {
        for host in [
            "127.0.0.1:7300",
            "[::1]:7300",
            "100.64.0.1",
            "localhost:7300",
            "laptop",
            "LAPTOP.tail1.ts.net.",
        ] {
            assert_eq!(refusal(Some(host), None), None, "{host}");
        }
    }

    #[test]
    fn learnt_tailnet_names_pass_until_replaced() {
        let trust = Trust::new([]);
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, "rig.tail1.ts.net".parse().unwrap());
        assert!(trust.refusal(&headers).is_some());
        trust.learn(["rig".to_owned(), "RIG.tail1.ts.net".to_owned()]);
        assert_eq!(trust.refusal(&headers), None);
        trust.learn(["rig2.tail1.ts.net".to_owned()]);
        assert!(trust.refusal(&headers).is_some());
    }

    #[test]
    fn rebinding_hosts_are_refused() {
        for host in [
            "evil.example:7300",
            "laptop.evil.example",
            "localhost.evil.example",
            "",
            "a b",
        ] {
            assert!(refusal(Some(host), None).is_some(), "{host}");
        }
        assert!(refusal(None, None).is_some());
        assert!(refusal(Some("evil.example:7300"), Some("http://evil.example:7300")).is_some());
    }

    #[test]
    fn own_origin_passes() {
        assert_eq!(
            refusal(Some("127.0.0.1:7300"), Some("http://127.0.0.1:7300")),
            None
        );
        assert_eq!(
            refusal(Some("localhost:5173"), Some("http://localhost:5173")),
            None
        );
        assert_eq!(
            refusal(
                Some("laptop.tail1.ts.net"),
                Some("https://laptop.tail1.ts.net")
            ),
            None
        );
        assert_eq!(refusal(Some("laptop"), Some("http://laptop")), None);
    }

    #[test]
    fn scheme_must_match_the_served_endpoint() {
        assert!(
            refusal(
                Some("laptop.tail1.ts.net"),
                Some("http://laptop.tail1.ts.net")
            )
            .is_some()
        );
        assert!(refusal(Some("localhost:7300"), Some("https://localhost:7300")).is_some());
        assert_eq!(
            refusal(
                Some("laptop.tail1.ts.net:7300"),
                Some("http://laptop.tail1.ts.net:7300")
            ),
            None
        );
        assert_eq!(
            refusal(
                Some("laptop.tail1.ts.net:443"),
                Some("https://laptop.tail1.ts.net")
            ),
            None
        );
    }

    #[test]
    fn foreign_origins_are_refused() {
        for origin in [
            "http://evil.example",
            "http://127.0.0.1:7301",
            "http://localhost:7300",
            "https://laptop.tail1.ts.net:8443",
            "null",
            "file://",
        ] {
            assert!(
                refusal(Some("127.0.0.1:7300"), Some(origin)).is_some(),
                "{origin}"
            );
        }
        assert!(refusal(Some("laptop"), Some("http://laptop:7300")).is_some());
    }

    fn only(hosts: &[&str], headers: &[(&'static str, &str)]) -> Option<&'static str> {
        let hosts: Vec<String> = hosts.iter().map(|host| host.to_string()).collect();
        let mut sent = HeaderMap::new();
        for (name, value) in headers {
            sent.insert(*name, value.parse().unwrap());
        }
        Trust::only(&hosts).unwrap().refusal(&sent)
    }

    #[test]
    fn a_closed_server_answers_this_machine_alone() {
        for host in [
            "127.0.0.1:7399",
            "localhost:7399",
            "[::1]:7399",
            "127.0.0.2",
        ] {
            assert_eq!(only(&[], &[("host", host)]), None, "{host}");
        }
        for host in [
            "100.64.0.1:7399",
            "192.168.1.4",
            "laptop",
            "laptop.tail1.ts.net",
        ] {
            assert!(only(&[], &[("host", host)]).is_some(), "{host}");
        }
        if let Some(own) = hostname().filter(|own| own != "localhost") {
            assert!(only(&[], &[("host", &own)]).is_some(), "{own}");
        }
        assert_eq!(only(&[], &[("host", "[::ffff:127.0.0.1]:7399")]), None);
        assert!(only(&[], &[("host", "[::ffff:100.64.0.1]:7399")]).is_some());
        let from = |origin| only(&[], &[("host", "127.0.0.1:7399"), ("origin", origin)]);
        assert_eq!(from("http://127.0.0.1:7399"), None);
        assert!(from("http://evil.example").is_some());
        assert!(from("http://127.0.0.1:7398").is_some());
        for proxied in FORWARDED {
            let sent = [("host", "127.0.0.1:7399"), (*proxied, "x")];
            assert!(only(&[], &sent).is_some(), "{proxied}");
        }
    }

    #[test]
    fn an_open_server_answers_the_hosts_it_names_and_no_other() {
        let hosts = ["Laptop.tail1.ts.net", "100.64.0.1"];
        for host in ["laptop.tail1.ts.net", "100.64.0.1:7399", "127.0.0.1:7399"] {
            let sent = [("host", host), ("x-forwarded-for", "100.64.0.9")];
            assert_eq!(only(&hosts, &sent), None, "{host}");
        }
        for host in ["100.64.0.2:7399", "laptop", "rig.tail1.ts.net"] {
            assert!(only(&hosts, &[("host", host)]).is_some(), "{host}");
        }
        let from = |origin| only(&hosts, &[("host", hosts[0]), ("origin", origin)]);
        assert_eq!(from("https://laptop.tail1.ts.net"), None);
        assert!(from("https://evil.example").is_some());
        assert!(from("https://laptop.tail1.ts.net:8443").is_some());
        assert_eq!(only(&hosts, &[("host", "[::ffff:100.64.0.1]:7399")]), None);
        let funnel = [("host", hosts[0]), (FUNNEL, "?1")];
        assert!(only(&hosts, &funnel).is_some());
    }
}
