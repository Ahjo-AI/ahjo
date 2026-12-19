//! What the machines that install from this node last told it of
//! themselves (`ahjo_core::apps::Report`): a Linux machine following it,
//! after each update and at least twice a day, and an install of the apps
//! when an app checks for an update. `ahjo installed` on this machine
//! lists them.
//!
//! - `POST /apps/report`: one machine's report, kept as
//!   `<config>/followers/<machine>.json` with `seen_at` set by this node's
//!   clock. A report is the machine's whole state, so it replaces the one
//!   before; what each update did stays in that machine's own record.
//!
//! Who reaches the node may report as any machine, as it may do anything
//! else here (SECURITY.md): a report is only shown, never acted on.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ahjo_core::Error;
use ahjo_core::apps::Report;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;

use super::Failure;

/// The folder in the config folder that holds the reports.
pub const FOLDER: &str = "followers";

/// The largest report taken.
const LARGEST: usize = 64 * 1024;

/// The most machines kept: a report from another is refused.
const MOST: usize = 64;

/// Where the node with config folder `config` keeps the reports.
pub fn folder(config: &Path) -> PathBuf {
    config.join(FOLDER)
}

/// Every report kept in `folder`, by file, or why one does not read; none
/// when there is no folder.
pub fn kept(folder: &Path) -> Vec<(PathBuf, Result<Report, String>)> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "json"))
        .collect();
    files.sort();
    files
        .into_iter()
        .map(|path| {
            let read = std::fs::read(&path)
                .map_err(|e| e.to_string())
                .and_then(|bytes| serde_json::from_slice(&bytes).map_err(|e| e.to_string()));
            (path, read)
        })
        .collect()
}

pub(super) fn routes(config: PathBuf) -> Router {
    Router::new()
        .route("/apps/report", post(report))
        .layer(DefaultBodyLimit::max(LARGEST))
        .with_state(Arc::new(folder(&config)))
}

fn refused(why: String) -> Response {
    Failure(StatusCode::BAD_REQUEST, Error::new("bad_report", why)).into_response()
}

async fn report(State(folder): State<Arc<PathBuf>>, body: Bytes) -> Response {
    let mut report: Report = match serde_json::from_slice(&body) {
        Ok(report) => report,
        Err(e) => return refused(format!("the report does not read: {e}")),
    };
    let Some(machine) = report.machine() else {
        return refused(
            "a report names its device, user and environment, each of 1 to 100 characters, \
             in at most 200 once written as a file name"
                .into(),
        );
    };
    let folder = folder.as_ref().clone();
    let kept = tokio::task::spawn_blocking(move || keep(&folder, &machine, &mut report)).await;
    match kept {
        Ok(Ok(machine)) => axum::Json(serde_json::json!({ "machine": machine })).into_response(),
        Ok(Err(failure)) => failure.into_response(),
        Err(e) => Failure(
            StatusCode::INTERNAL_SERVER_ERROR,
            Error::new("io", format!("keeping the report: {e}")),
        )
        .into_response(),
    }
}

/// Held while a report is counted, stamped and written: of two at once
/// from one machine, the one written last is the one seen last, and two
/// new machines cannot both take the last place.
static KEEPING: Mutex<()> = Mutex::new(());

/// Writes `report` whole as `machine`'s, beside and then renamed over the
/// one before, so a reader never sees half of one.
fn keep(folder: &Path, machine: &str, report: &mut Report) -> Result<String, Failure> {
    let _one = KEEPING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    report.seen_at = Some(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs()),
    );
    let io = |what: &str, path: &Path, e: std::io::Error| {
        Failure(
            StatusCode::INTERNAL_SERVER_ERROR,
            Error::new("io", format!("{what} {}: {e}", path.display())),
        )
    };
    std::fs::create_dir_all(folder).map_err(|e| io("creating", folder, e))?;
    let path = folder.join(format!("{machine}.json"));
    if !path.exists() && kept(folder).len() >= MOST {
        return Err(Failure(
            StatusCode::INSUFFICIENT_STORAGE,
            Error::new(
                "too_many_machines",
                format!(
                    "this node keeps reports from {MOST} machines at most; remove one from {}",
                    folder.display()
                ),
            ),
        ));
    }
    let next = folder.join(format!(".{machine}.{}.new", std::process::id()));
    let text = serde_json::to_vec_pretty(report).expect("a report is JSON");
    std::fs::write(&next, text).map_err(|e| io("writing", &next, e))?;
    std::fs::rename(&next, &path).map_err(|e| {
        let _ = std::fs::remove_file(&next);
        io("writing", &path, e)
    })?;
    Ok(machine.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_core::apps::ReportedProduct;

    fn report(user: &str) -> Report {
        Report {
            device: "laptop".into(),
            user: user.into(),
            environment: "windows".into(),
            products: vec![ReportedProduct {
                product: "ahjo-swarm.exe".into(),
                instance: None,
                version: Some("0.0.1+abc".into()),
                health: None,
            }],
            automatic: None,
            last: None,
            seen_at: Some(1),
        }
    }

    #[test]
    fn a_report_replaces_the_one_before_from_the_same_machine() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join(FOLDER);
        let mut first = report("perttu");
        keep(&folder, &first.machine().unwrap(), &mut first).unwrap();
        let mut second = report("perttu");
        second.products[0].version = Some("0.0.1+def".into());
        keep(&folder, &second.machine().unwrap(), &mut second).unwrap();
        let mut other = report("guest");
        keep(&folder, &other.machine().unwrap(), &mut other).unwrap();
        let kept: Vec<Report> = kept(&folder).into_iter().map(|(_, r)| r.unwrap()).collect();
        assert_eq!(kept, vec![other, second]);
        // Nothing is left beside them.
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2);
    }

    #[test]
    fn a_machine_past_the_most_kept_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..MOST {
            let mut one = report(&format!("u{n}"));
            keep(dir.path(), &one.machine().unwrap(), &mut one).unwrap();
        }
        let mut more = report("one-more");
        let refused = keep(dir.path(), &more.machine().unwrap(), &mut more).unwrap_err();
        assert_eq!(refused.1.code, "too_many_machines");
        // One already kept still reports.
        let mut again = report("u0");
        keep(dir.path(), &again.machine().unwrap(), &mut again).unwrap();
    }

    /// Reports that arrive together, from one machine and from new ones
    /// past the last place, leave whole reports and no more than the most.
    #[test]
    fn reports_at_once_leave_each_whole_and_no_more_than_the_most() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..MOST - 1 {
            let mut one = report(&format!("u{n}"));
            keep(dir.path(), &one.machine().unwrap(), &mut one).unwrap();
        }
        let together = Arc::new(std::sync::Barrier::new(16));
        let threads: Vec<_> = (0..16)
            .map(|n| {
                let folder = dir.path().to_owned();
                let together = together.clone();
                std::thread::spawn(move || {
                    let user = if n % 2 == 0 {
                        "u0".to_owned()
                    } else {
                        format!("new{n}")
                    };
                    let mut one = report(&user);
                    one.products[0].version = Some(format!("0.0.{n}"));
                    together.wait();
                    let _ = keep(&folder, &one.machine().unwrap(), &mut one);
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        let kept = kept(dir.path());
        assert_eq!(kept.len(), MOST);
        assert!(kept.iter().all(|(_, read)| read.is_ok()), "{kept:?}");
        let files = std::fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(files, MOST, "a file was left beside them");
    }
}
