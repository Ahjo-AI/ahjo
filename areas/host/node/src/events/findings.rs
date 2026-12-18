//! Software findings: the boot check's last report, one event a finding
//! at the time it was written, and the software reading kept on the node
//! (Ubuntu asking for a restart, security updates waiting, commands whose
//! first copy is older than a later one) at the time it was taken. No
//! reading is taken for them: without a kept one, `software show` takes
//! one. Each finding's id is made from what it says, so the same finding
//! read again keeps its id.

use ahjo_host_contract::{
    events::{EventSourceRead, MachineEvent, MachineEventKind, MachineEventSource},
    software::Probed,
};

use super::{Read, Window, one_line};
use crate::software::Software;

/// The two sources' events.
pub(super) async fn read(software: &Software, window: Window) -> [Read; 2] {
    [
        boot_check(software, window).await,
        reading(software, window),
    ]
}

fn finding(
    source: MachineEventSource,
    id: String,
    at: u64,
    text: &str,
    detail: String,
) -> MachineEvent {
    MachineEvent {
        id,
        source,
        at,
        kind: MachineEventKind::Software,
        unit: None,
        manager: None,
        process: None,
        owner: None,
        text: one_line(text, 80),
        detail,
        is_private: false,
    }
}

async fn boot_check(software: &Software, window: Window) -> Read {
    let source = MachineEventSource::BootCheck;
    let (report, keys) = software.boot_check().await;
    let report = match report {
        Probed::Read(report) => report,
        Probed::NotRead(why) => return Read::not_read(source, why),
    };
    let at = report.checked_at;
    let events = report
        .said()
        .zip(keys)
        .map(|((says, line), key)| {
            finding(
                source,
                format!("boot-check:{at}:{key:016x}"),
                at,
                says,
                format!("The boot check found: {line}"),
            )
        })
        .collect();
    Read {
        events,
        // It keeps its last report alone.
        source: EventSourceRead {
            source,
            holds_from: window.short(Some(at)),
            not_read: None,
        },
    }
}

fn reading(software: &Software, window: Window) -> Read {
    let source = MachineEventSource::SoftwareReading;
    let Some(reading) = software.kept() else {
        return Read::not_read(
            source,
            "no software reading has been taken since the node started; `software show` takes one",
        );
    };
    let at = reading.read_at;
    let mut events = Vec::new();
    if reading.ubuntu.is_restart_needed {
        let named = match reading.ubuntu.restart_for.is_empty() {
            true => String::new(),
            false => format!(" for {}", reading.ubuntu.restart_for.join(", ")),
        };
        events.push(finding(
            source,
            "software:restart-needed".into(),
            at,
            "Ubuntu asks for a restart of the machine",
            format!("Ubuntu asks for the machine to be restarted{named}."),
        ));
    }
    if let Some(updates) = reading.ubuntu.updates.read()
        && updates.security > 0
    {
        let names: Vec<&str> = updates
            .packages
            .iter()
            .filter(|p| p.is_security)
            .map(|p| p.package.as_str())
            .collect();
        events.push(finding(
            source,
            "software:security-updates".into(),
            at,
            &format!("{} security updates wait to be installed", updates.security),
            format!(
                "{} updates from a security origin wait: {}.",
                updates.security,
                names.join(", ")
            ),
        ));
    }
    for shadowed in &reading.shadowed {
        events.push(finding(
            source,
            format!("software:shadowed:{}", shadowed.name),
            at,
            &format!("{}: an older copy runs first on PATH", shadowed.name),
            format!(
                "{} {} at {} runs before the newer {} at {}.",
                shadowed.name,
                shadowed.first.version,
                shadowed.first.path,
                shadowed.newer.version,
                shadowed.newer.path
            ),
        ));
    }
    Read {
        events,
        // It says how things are when it was taken, nothing before.
        source: EventSourceRead {
            source,
            holds_from: window.short(Some(at)),
            not_read: None,
        },
    }
}
