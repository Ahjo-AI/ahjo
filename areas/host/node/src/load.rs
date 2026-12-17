//! `load_show`: the machine's load hour by hour, from `hours.jsonl` and
//! the meter's hour so far, never from the series; and one hour minute by
//! minute, from that hour's day files, when it is asked for. Restarts come
//! from the journal's list of boots.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ahjo_core::Error;
use ahjo_host_contract::commands::{LoadShow, LoadShown};
use ahjo_host_contract::record::{HOURS_VERSION, HourLoad};
use ahjo_host_contract::{BAD_REQUEST, UNAVAILABLE};

use crate::meter::{Hour, hours};

const DAY_MS: u64 = 24 * hours::HOUR_MS;
const DAYS: u32 = 8;
const MOST_DAYS: u32 = 31;

/// Where the load is read from.
pub struct Load {
    /// The records folder; `None` where `[host] records` is not set.
    pub records: Option<PathBuf>,
    pub journalctl: Option<PathBuf>,
    /// The meter's hour so far.
    pub hour: Option<Hour>,
    /// Why the meter holds ended hours back, while it does.
    pub held: Option<crate::meter::Held>,
    /// The list of private workspaces, as the meter has it.
    pub private: hours::PrivateList,
}

impl Load {
    pub async fn show(
        self: Arc<Self>,
        args: LoadShow,
        node: String,
        now: u64,
    ) -> Result<LoadShown, Error> {
        let Some(records) = self.records.clone() else {
            return Err(Error::new(
                UNAVAILABLE,
                "This node keeps no records: set [host] records to a folder for its meter",
            ));
        };
        let days = args.days.unwrap_or(DAYS);
        if !(1..=MOST_DAYS).contains(&days) {
            return Err(Error::new(
                BAD_REQUEST,
                format!("--days {days} is not from 1 to {MOST_DAYS}"),
            ));
        }
        let current = hours::hour_of(now);
        let (from, until) = match args.hour {
            Some(hour) if hour % hours::HOUR_MS != 0 => {
                return Err(Error::new(
                    BAD_REQUEST,
                    format!("--hour {hour} is not on the hour"),
                ));
            }
            Some(hour) => (hour, hour + hours::HOUR_MS),
            None => (
                current + hours::HOUR_MS - u64::from(days) * DAY_MS,
                current + hours::HOUR_MS,
            ),
        };
        let so_far = self
            .hour
            .as_ref()
            .and_then(|h| h.lock().ok().and_then(|h| h.clone()));
        let hours_held = self
            .held
            .as_ref()
            .and_then(|h| h.lock().ok().and_then(|h| h.why.clone()));
        let by_minute = args.hour;
        let private = self.private.clone();
        let heavy_unnamed = hours::Privacy::read(&private).unread().map(|why| {
            format!(
                "No heavy job is named by its project: the private list could not be read ({why})"
            )
        });
        let read = tokio::task::spawn_blocking(move || -> io::Result<_> {
            let (mut hours, recorded_from) = read_hours(&records, from)?;
            hours.retain(|h| h.hour < until);
            let minutes = match by_minute {
                Some(hour) => {
                    let (worked, minutes) =
                        hours::work_out(&records, &private, hour, hour + hours::HOUR_MS, true)?;
                    if !hours.iter().any(|h| h.hour == hour) {
                        hours.extend(worked.into_iter().filter(|h| h.minutes > 0));
                    }
                    Some(minutes)
                }
                None => None,
            };
            Ok((hours, recorded_from, minutes))
        })
        .await
        .map_err(|error| Error::new(UNAVAILABLE, error.to_string()))?
        .map_err(|error| Error::new(UNAVAILABLE, format!("Could not read the records: {error}")))?;
        let (mut hours, recorded_from, minutes) = read;
        if let Some(so_far) = so_far.filter(|h| h.hour >= from && h.hour < until) {
            hours.retain(|h| h.hour != so_far.hour);
            hours.push(so_far);
        }
        hours.retain(|h| h.minutes > 0);
        hours.sort_by_key(|h| h.hour);
        let (restarts, up, restarts_unread) = match boots(self.journalctl.as_deref()).await {
            Ok(boots) => (
                boots
                    .iter()
                    .map(|[first, _]| *first)
                    .filter(|t| *t >= from && *t < until)
                    .collect(),
                up_spans(running_now(boots, now), from, until),
                None,
            ),
            Err(why) => (vec![], vec![], Some(why)),
        };
        Ok(LoadShown {
            node,
            from,
            until,
            threads: crate::host::threads(),
            hours,
            recorded_from,
            restarts,
            restarts_unread,
            up,
            heavy_unnamed,
            hours_held,
            minutes,
        })
    }
}

/// The hours `hours.jsonl` holds from `from` on, the newest line for each,
/// and the first hour it holds with anything measured. It is read back from
/// its end only as far as `from`: it is kept in time order.
fn read_hours(dir: &Path, from: u64) -> io::Result<(Vec<HourLoad>, Option<u64>)> {
    let path = dir.join(hours::HOURS);
    let mut file = match std::fs::File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((vec![], None)),
        Err(error) => return Err(error),
    };
    let length = file.metadata()?.len();
    let mut piece = 256 * 1024u64;
    let lines = loop {
        let start = length.saturating_sub(piece);
        let text = crate::meter::store::tail_text(&mut file, start)?;
        let parsed: Vec<HourLoad> = text
            .lines()
            .filter_map(|line| serde_json::from_str::<HourLoad>(line).ok())
            .filter(|h| h.v == HOURS_VERSION)
            .collect();
        if start == 0 || parsed.first().is_some_and(|h| h.hour < from) {
            break parsed;
        }
        piece *= 4;
    };
    let mut by_hour = std::collections::BTreeMap::new();
    for hour in lines.into_iter().filter(|h| h.hour >= from) {
        by_hour.insert(hour.hour, hour);
    }
    // The records' first hour: the file's first line with a minute in it.
    let recorded_from = first_measured(&path)?;
    Ok((by_hour.into_values().collect(), recorded_from))
}

/// The first hour in `hours.jsonl` at this version with anything
/// measured, read from the file's start until it is found: none while a
/// start after the version changed is still working the hours out.
fn first_measured(path: &Path) -> io::Result<Option<u64>> {
    use std::io::BufRead;
    let file = std::fs::File::open(path)?;
    for line in io::BufReader::new(file).split(b'\n') {
        let line = line?;
        if let Ok(hour) = serde_json::from_slice::<HourLoad>(&line)
            && hour.v == HOURS_VERSION
            && hour.minutes > 0
        {
            return Ok(Some(hour.hour));
        }
    }
    Ok(None)
}

/// The boots that reach into `from..until`, and the last before it, so
/// that the journal is seen to reach back past the span's start.
fn up_spans(mut boots: Vec<[u64; 2]>, from: u64, until: u64) -> Vec<[u64; 2]> {
    boots.sort_unstable();
    let before = boots.iter().rposition(|[_, last]| *last < from);
    boots
        .into_iter()
        .enumerate()
        .filter(|(i, [first, last])| Some(*i) == before || (*last >= from && *first < until))
        .map(|(_, boot)| boot)
        .collect()
}

/// The boots with the latest, the one the node runs in, up until `now`
/// rather than until the journal's last line, which may be hours old on a
/// quiet machine.
fn running_now(mut boots: Vec<[u64; 2]>, now: u64) -> Vec<[u64; 2]> {
    if let Some(current) = boots.iter_mut().max_by_key(|[first, _]| *first) {
        current[1] = current[1].max(now);
    }
    boots
}

/// Each boot the journal lists, as its first and last line's time in ms.
async fn boots(journalctl: Option<&Path>) -> Result<Vec<[u64; 2]>, String> {
    let Some(journalctl) = journalctl else {
        return Err("no journal on this node".into());
    };
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        tokio::process::Command::new(journalctl)
            .args(["--list-boots", "--output=json", "--no-pager"])
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| "the journal did not answer in 10 s".to_string())?
    .map_err(|error| format!("the journal: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "the journal: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    #[derive(serde::Deserialize)]
    struct Boot {
        first_entry: u64,
        last_entry: u64,
    }
    let list: Vec<Boot> = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("the journal's list of boots: {error}"))?;
    Ok(list
        .into_iter()
        .map(|b| [b.first_entry / 1000, b.last_entry / 1000])
        .collect())
}
