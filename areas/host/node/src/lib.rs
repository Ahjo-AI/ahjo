//! Host readings, the machine's processes, the host's timers and the
//! meter.
//!
//! Its `config.toml` section, `[host]`:
//!
//! - `setup`: the folder of the host's setup, whose `boot.toml` says
//!   which units start at boot, where each comes from and which other
//!   users' units to show, and whose `windows/` holds the Windows Task
//!   Scheduler jobs it records. Not named, or `""`, there is none, and
//!   the processes are then systemd's word alone.
//! - `records`: the folder the meter writes its records to. Without it
//!   there is no
//!   meter. Linux only: the meter reads cgroups. What it writes is
//!   `ahjo_host_contract::record`. The machine's load hour by hour
//!   (`load_show`) is read from there. Host's own admission keeps its
//!   ledger in the same folder, from which the meter tells what a job of
//!   Host's reserved.
//! - `boot_check`: the boot check's report the software reading shows;
//!   not named, there is none.
//! - `private_workspaces`: the shared list of private workspaces, whose
//!   units' logs are never read and whose heavy jobs the load never names
//!   by folder (as the terminals area's key of the same name). Not named,
//!   no workspace is private; named but missing or unreadable, every unit
//!   and job is treated as private.
//! - `heavy_state`: heavy's `state` folder, from which the meter tells a
//!   job heavy admitted and what it reserved; not named, it tells none.
//! - `gpu_claims`: gpu-lock's claims file, from which the meter tells a
//!   group's GPU claim; not named, it tells none.
#[cfg(target_os = "linux")]
pub mod admission;
mod commands;
#[cfg(target_os = "linux")]
mod events;
#[cfg(target_os = "linux")]
pub mod heavy;
#[cfg(target_os = "linux")]
pub mod history;
pub mod host;
#[cfg(target_os = "linux")]
pub mod load;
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
        ahjo_host_contract::software::NAMES,
        ahjo_host_contract::events::NAMES,
        ahjo_host_contract::heavy::NAMES,
        ahjo_host_contract::history::NAMES
    ),
    build: &build,
};
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Section {
    setup: Option<PathBuf>,
    records: Option<PathBuf>,
    #[cfg_attr(not(unix), allow(dead_code))]
    boot_check: Option<PathBuf>,
    private_workspaces: Option<PathBuf>,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    heavy_state: Option<PathBuf>,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    gpu_claims: Option<PathBuf>,
}
struct HostArea {
    host: Arc<host::Host>,
    #[cfg(target_os = "linux")]
    _meter: Option<meter::Meter>,
    processes: Arc<host::processes::Processes>,
    #[cfg(unix)]
    software: Arc<software::Software>,
    node: String,
    events: Arc<ahjo_node_kit::events::Log>,
    #[cfg(target_os = "linux")]
    load: Arc<load::Load>,
    #[cfg(target_os = "linux")]
    machine_events: Arc<events::Events>,
    #[cfg(target_os = "linux")]
    heavy: Arc<heavy::Heavy>,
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
    let processes_setup = section
        .setup
        .as_ref()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| setup.config.path(p));
    let private_list = section
        .private_workspaces
        .as_ref()
        .map(|p| setup.config.path(p));
    #[cfg(target_os = "linux")]
    let private = meter::hours::PrivateList {
        list: private_list.clone(),
        home: setup.home.clone(),
    };
    #[cfg(target_os = "linux")]
    let meter = section.records.as_ref().map(|records| {
        let mut settings =
            meter::Settings::of_this_machine(setup.config.path(records), setup.node.id.to_string());
        settings.private = private.clone();
        settings.sources.heavy_state = section.heavy_state.as_ref().map(|p| setup.config.path(p));
        settings.sources.gpu_claims = section.gpu_claims.as_ref().map(|p| setup.config.path(p));
        meter::Meter::start(settings, setup.events.clone())
    });
    #[cfg(not(target_os = "linux"))]
    if section.records.is_some() {
        anyhow::bail!(
            "[host] records: the meter reads Linux cgroups, and this node is not on Linux"
        );
    }
    #[cfg(target_os = "linux")]
    let readings = meter.as_ref().map(meter::Meter::readings);
    #[cfg(target_os = "linux")]
    let windows = meter
        .as_ref()
        .map(meter::Meter::windows)
        .unwrap_or_default();
    #[cfg(target_os = "linux")]
    let load = Arc::new(load::Load {
        records: section.records.as_ref().map(|r| setup.config.path(r)),
        journalctl: meter::journalctl(),
        hour: meter.as_ref().map(meter::Meter::hour),
        held: meter.as_ref().map(meter::Meter::held),
        private,
    });
    #[cfg(not(target_os = "linux"))]
    let (readings, windows) = (None, host::WindowsNow::default());
    let processes = Arc::new(
        host::processes::Processes::new(processes_setup, setup.events.clone())
            .with_private(private_list.clone(), setup.home.clone())
            .with_provided(setup.provided.clone())
            // Tests give a cgroup tree of their own, as they give
            // systemctl on the PATH.
            .with_cgroups(
                std::env::var_os("AHJO_HOST_CGROUPS")
                    .map_or_else(|| PathBuf::from(host::processes::CGROUPS), PathBuf::from),
            ),
    );
    #[cfg(unix)]
    let software = Arc::new(software::Software::new(
        section.boot_check.as_ref().map(|p| setup.config.path(p)),
        setup.node.id.to_string(),
        private_list.clone(),
        setup.home.clone(),
    ));
    #[cfg(target_os = "linux")]
    let machine_events = Arc::new(events::Events {
        processes: processes.clone(),
        records: section.records.as_ref().map(|r| setup.config.path(r)),
        private: load.private.clone(),
        software: software.clone(),
    });
    #[cfg(target_os = "linux")]
    let heavy = Arc::new(heavy::Heavy::new(
        section.records.as_ref().map(|r| setup.config.path(r)),
        PathBuf::from("/proc"),
    ));
    Built::now(HostArea {
        host: Arc::new(host::Host::feeding(
            timings.every,
            timings.idle,
            setup.events.clone(),
            readings,
            windows,
            processes.private_list(),
        )),
        #[cfg(target_os = "linux")]
        _meter: meter,
        processes,
        #[cfg(unix)]
        software,
        node: setup.node.id.to_string(),
        events: setup.events.clone(),
        #[cfg(target_os = "linux")]
        load,
        #[cfg(target_os = "linux")]
        machine_events,
        #[cfg(target_os = "linux")]
        heavy,
    })
}
impl Area for HostArea {
    #[cfg(target_os = "linux")]
    fn unset(&self) -> Vec<ahjo_core::commands::Unset> {
        let records = ahjo_core::commands::Unset::new(
            "[host] records",
            "the machine's load by the hour, heavy's jobs and the events kept from them; \
             a folder for the meter to write in",
        );
        self.load
            .records
            .is_none()
            .then_some(records)
            .into_iter()
            .collect()
    }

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
            self.processes.clone(),
            self.events.clone(),
            self.node.clone(),
            #[cfg(target_os = "linux")]
            self.load.clone(),
        );
        #[cfg(unix)]
        commands.extend(software::commands(self.software.clone()));
        #[cfg(target_os = "linux")]
        commands.push(events::command(
            self.machine_events.clone(),
            self.node.clone(),
        ));
        #[cfg(target_os = "linux")]
        commands.push({
            let (heavy, node) = (self.heavy.clone(), self.node.clone());
            Command::for_request(
                ahjo_node_kit::Effect::Reads,
                move |_: ahjo_host_contract::heavy::HeavyShow| {
                    let (heavy, node) = (heavy.clone(), node.clone());
                    async move {
                        let now = host::units::now_ms();
                        tokio::task::spawn_blocking(move || heavy.show(node, now))
                            .await
                            .map_err(|e| {
                                ahjo_core::Error::new(
                                    ahjo_host_contract::UNAVAILABLE,
                                    e.to_string(),
                                )
                            })?
                    }
                },
            )
        });
        #[cfg(target_os = "linux")]
        commands.push({
            let (load, node) = (self.load.clone(), self.node.clone());
            Command::for_request(
                ahjo_node_kit::Effect::Reads,
                move |args: ahjo_host_contract::history::HeavyList| {
                    let (load, node) = (load.clone(), node.clone());
                    async move {
                        let now = host::units::now_ms();
                        tokio::task::spawn_blocking(move || {
                            history::show(load.records.as_deref(), &load.private, args, node, now)
                        })
                        .await
                        .map_err(|e| {
                            ahjo_core::Error::new(ahjo_host_contract::UNAVAILABLE, e.to_string())
                        })?
                    }
                },
            )
        });
        #[cfg(not(target_os = "linux"))]
        commands.push(Command::for_request(
            ahjo_node_kit::Effect::Reads,
            |_: ahjo_host_contract::history::HeavyList| async {
                Err::<ahjo_host_contract::history::HeavyListed, _>(ahjo_core::Error::new(
                    ahjo_host_contract::UNAVAILABLE,
                    "past jobs are read from the meter's records, on Linux only",
                ))
            },
        ));
        #[cfg(not(target_os = "linux"))]
        commands.push(Command::for_request(
            ahjo_node_kit::Effect::Reads,
            |_: ahjo_host_contract::heavy::HeavyShow| async {
                Err::<ahjo_host_contract::heavy::HeavyShown, _>(ahjo_core::Error::new(
                    ahjo_host_contract::UNAVAILABLE,
                    "heavy's jobs are read from the meter's records, on Linux only",
                ))
            },
        ));
        #[cfg(not(target_os = "linux"))]
        commands.push(Command::for_request(
            ahjo_node_kit::Effect::Reads,
            |_: ahjo_host_contract::events::EventList| async {
                Err::<ahjo_host_contract::events::EventsListed, _>(ahjo_core::Error::new(
                    ahjo_host_contract::UNAVAILABLE,
                    "The machine's events are read from systemd's journal, on Linux only",
                ))
            },
        ));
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
