//! Host readings, service management, the host's timers and the meter.
//!
//! Its `config.toml` section, `[host]`:
//!
//! - `catalog`: the services file, `services.json` in the node's folder
//!   if not named.
//! - `records`: the folder the meter writes its records to
//!   (`/srv/data/host` on the user's machine). Without it there is no
//!   meter. Linux only: the meter reads cgroups. What it writes is
//!   `ahjo_host_contract::record`.
//! - `boot_check`: the boot check's report the software reading shows,
//!   `/srv/data/landmass-host/boot-check.txt` if not named.
mod commands;
pub mod host;
#[cfg(target_os = "linux")]
pub mod meter;
#[cfg(unix)]
mod software;
use ahjo_node_kit::{Area, BoxFuture, Built, Channel, Client, Command, Listing, Setup};
use serde::Deserialize;
use std::{path::PathBuf, sync::Arc};
use tokio::{sync::mpsc, task::JoinHandle};

pub const LISTING: Listing = Listing {
    name: "host",
    kinds: &[ahjo_host_contract::HOST..=ahjo_host_contract::HOST_EVENT],
    commands: ahjo_core::command_names!(
        ahjo_host_contract::commands::NAMES,
        ahjo_host_contract::software::NAMES
    ),
    build: &build,
};
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Section {
    catalog: Option<PathBuf>,
    records: Option<PathBuf>,
    #[cfg_attr(not(unix), allow(dead_code))]
    boot_check: Option<PathBuf>,
}
struct HostArea {
    host: Arc<host::Host>,
    #[cfg(target_os = "linux")]
    _meter: Option<meter::Meter>,
    services: Arc<host::services::Services>,
    #[cfg(unix)]
    software: Arc<software::Software>,
    node: String,
    events: Arc<ahjo_node_kit::events::Log>,
}
/// How often the host is read, while someone looks (`every`) and while
/// nobody does (`idle`); a test may want them shorter than a node's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostTimings {
    pub every: std::time::Duration,
    pub idle: std::time::Duration,
}

impl Default for HostTimings {
    fn default() -> HostTimings {
        HostTimings {
            every: host::EVERY,
            idle: host::IDLE,
        }
    }
}

pub fn build(setup: &Setup) -> anyhow::Result<Built> {
    build_timed(setup, HostTimings::default())
}

/// [`build`] with the caller's [`HostTimings`]: a test lists the area with
/// a `build` of its own that calls this.
pub fn build_timed(setup: &Setup, timings: HostTimings) -> anyhow::Result<Built> {
    let section: Section = setup.config.section("host")?;
    let catalog = section
        .catalog
        .as_ref()
        .map(|p| setup.config.path(p))
        .unwrap_or_else(|| setup.dir.join("services.json"));
    #[cfg(target_os = "linux")]
    let meter = section.records.as_ref().map(|records| {
        meter::Meter::start(
            meter::Settings::of_this_machine(setup.config.path(records), setup.node.id.to_string()),
            setup.events.clone(),
        )
    });
    #[cfg(not(target_os = "linux"))]
    if section.records.is_some() {
        anyhow::bail!(
            "[host] records: the meter reads Linux cgroups, and this node is not on Linux"
        );
    }
    #[cfg(target_os = "linux")]
    let readings = meter.as_ref().map(meter::Meter::readings);
    #[cfg(not(target_os = "linux"))]
    let readings = None;
    Built::now(HostArea {
        host: Arc::new(host::Host::feeding(
            timings.every,
            timings.idle,
            setup.events.clone(),
            readings,
        )),
        #[cfg(target_os = "linux")]
        _meter: meter,
        services: Arc::new(
            host::services::Services::new(catalog).with_events(setup.events.clone()),
        ),
        #[cfg(unix)]
        software: Arc::new(software::Software::new(
            section.boot_check.as_ref().map_or_else(
                || PathBuf::from(software::BOOT_CHECK),
                |p| setup.config.path(p),
            ),
            setup.node.id.to_string(),
        )),
        node: setup.node.id.to_string(),
        events: setup.events.clone(),
    })
}
impl Area for HostArea {
    fn channel(&self, _: Client) -> Option<Box<dyn Channel>> {
        let (tx, rx) = mpsc::channel(32);
        Some(Box::new(Stream {
            host: self.host.clone(),
            tx,
            rx,
            task: None,
        }))
    }
    fn commands(&self) -> Vec<Command> {
        let mut commands = commands::commands(
            self.services.clone(),
            self.events.clone(),
            self.node.clone(),
        );
        #[cfg(unix)]
        commands.extend(software::commands(self.software.clone()));
        #[cfg(not(unix))]
        commands.push(Command::for_request(
            ahjo_node_kit::Effect::Reads,
            |_: ahjo_host_contract::software::SoftwareShow| async {
                Err::<ahjo_host_contract::software::SoftwareShown, _>(ahjo_core::Error::new(
                    ahjo_host_contract::UNAVAILABLE,
                    "the software reading needs a Unix host",
                ))
            },
        ));
        commands
    }
}
struct Stream {
    host: Arc<host::Host>,
    tx: mpsc::Sender<Vec<u8>>,
    rx: mpsc::Receiver<Vec<u8>>,
    task: Option<JoinHandle<()>>,
}
impl Channel for Stream {
    fn receive(&mut self, frame: Vec<u8>) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            if let Ok(on) = host::decode_on(&frame) {
                if let Some(task) = self.task.take() {
                    task.abort();
                    let _ = task.await;
                }
                while self.rx.try_recv().is_ok() {}
                if on {
                    self.task = Some(tokio::spawn(self.host.stream(self.tx.clone())));
                }
            }
        })
    }
    fn next(&mut self) -> BoxFuture<'_, Option<Vec<u8>>> {
        Box::pin(self.rx.recv())
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}
