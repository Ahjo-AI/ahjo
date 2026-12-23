//! Reports: what the user saw and said, kept whole (ADR 0008). Each report
//! has a folder of its own under the node's `reports` folder, named by the
//! time and a random id so they sort by time. It holds `report.json` (the
//! words, the pins, what the app knew), `screen.png` when a picture came
//! and `pin-1.png` onwards, the pictures of what pins mark, numbered as
//! they came: a pin's line says which is its own. None is written again. A report that has become an issue gains
//! `filed.json`, naming the project and the issue; one without it is
//! unsorted.

use ahjo_core::Error;
use ahjo_issue_contract::commands::{FileReport, IssueKind, Report};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const FACTS: &str = "report.json";
const FILED: &str = "filed.json";
const PICTURE: &str = "screen.png";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
/// The most a picture weighs: a large monitor's PNG is a few megabytes.
const MAX_PICTURE: u64 = 64 << 20;

/// `report.json`: the report as it was made.
#[derive(Serialize, Deserialize)]
struct Facts {
    at: String,
    text: String,
    #[serde(default)]
    pins: Vec<String>,
    #[serde(default)]
    evidence: String,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    kind: Option<IssueKind>,
}

/// `filed.json`: where the report went.
#[derive(Serialize, Deserialize)]
struct Filed {
    at: String,
    project: String,
    reference: String,
}

#[derive(Clone)]
pub struct Reports {
    dir: PathBuf,
}

fn failed(what: &str, e: impl std::fmt::Display) -> Error {
    Error::new("report_failed", format!("{what}: {e}"))
}

impl Reports {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// Keeps `report` in a new folder, with a copy of its picture.
    pub fn keep(&self, report: &FileReport) -> Result<Report, Error> {
        let crops = report
            .crops
            .iter()
            .map(|path| picture(Path::new(path)))
            .collect::<Result<Vec<_>, _>>()?;
        let picture = match report.picture.as_deref() {
            Some(path) => Some(picture(Path::new(path))?),
            None => None,
        };
        let now = jiff::Timestamp::now();
        let id = format!(
            "{}-{}",
            now.strftime("%Y%m%dT%H%M%SZ"),
            ahjo_node_kit::identity::new_id()
        );
        let folder = self.dir.join(&id);
        std::fs::create_dir_all(&folder).map_err(|e| failed("the report's folder", e))?;
        let facts = Facts {
            at: now.to_string(),
            text: report.text.trim().to_owned(),
            pins: report.pins.clone(),
            evidence: without_conversation(&report.evidence).to_owned(),
            kind: report.kind,
        };
        let written = write_new(&folder.join(FACTS), &to_json(&facts)?)
            .and_then(|()| match &picture {
                Some(bytes) => write_new(&folder.join(PICTURE), bytes),
                None => Ok(()),
            })
            .and_then(|()| {
                crops
                    .iter()
                    .enumerate()
                    .try_for_each(|(i, bytes)| write_new(&folder.join(crop_name(i)), bytes))
            });
        if let Err(e) = written {
            let _ = std::fs::remove_dir_all(&folder);
            return Err(e);
        }
        self.read(&id)
    }

    /// Records that report `id` became `reference` in `project`. A report
    /// is filed once.
    pub fn filed(&self, id: &str, project: &str, reference: &str) -> Result<Report, Error> {
        let filed = Filed {
            at: jiff::Timestamp::now().to_string(),
            project: project.to_owned(),
            reference: reference.to_owned(),
        };
        write_new(&self.folder(id)?.join(FILED), &to_json(&filed)?)?;
        self.read(id)
    }

    pub fn read(&self, id: &str) -> Result<Report, Error> {
        let folder = self.folder(id)?;
        let facts: Facts = from_json(&folder.join(FACTS))?
            .ok_or_else(|| Error::new("not_found", format!("no report is called {id}")))?;
        let filed: Option<Filed> = from_json(&folder.join(FILED))?;
        let picture = folder.join(PICTURE);
        Ok(Report {
            id: id.to_owned(),
            at: facts.at,
            text: facts.text,
            pins: facts.pins,
            evidence: facts.evidence,
            kind: facts.kind,
            picture: picture.is_file().then(|| picture.display().to_string()),
            crops: (0..)
                .map(|i| folder.join(crop_name(i)))
                .take_while(|path| path.is_file())
                .map(|path| path.display().to_string())
                .collect(),
            folder: folder.display().to_string(),
            project: filed.as_ref().map(|f| f.project.clone()),
            reference: filed.map(|f| f.reference),
        })
    }

    /// The reports kept, oldest first: the unsorted ones, or with `all`
    /// every one.
    pub fn list(&self, all: bool) -> Result<Vec<Report>, Error> {
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(failed("the reports folder", e)),
        };
        let mut ids: Vec<String> = entries
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .collect();
        ids.sort();
        let mut out = Vec::new();
        for id in ids {
            let report = self.read(&id)?;
            if all || report.reference.is_none() {
                out.push(report);
            }
        }
        Ok(out)
    }

    fn folder(&self, id: &str) -> Result<PathBuf, Error> {
        let plain = !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        if !plain {
            return Err(Error::new(
                "bad_request",
                format!("{id:?} is not a report's id"),
            ));
        }
        Ok(self.dir.join(id))
    }
}

/// The longest title a report gives its issue, in characters. Beads refuses
/// a title over 500, and a title is read in a list.
const TITLE: usize = 100;

/// The issue a report becomes: its title, and its description naming the
/// folder and the picture so an agent on the node opens them. Nothing the
/// user wrote is lost: when the title is cut from the first line, the
/// description holds the whole text.
pub fn issue(report: &Report) -> (String, String) {
    let text = report.text.trim();
    let (first, rest) = text.split_once('\n').unwrap_or((text, ""));
    let first = first.trim();
    let title = match first {
        "" => format!("Report {}", report.at),
        first => short_title(first),
    };
    let mut parts = Vec::new();
    if title != first {
        parts.push(text.to_owned());
    } else if !rest.trim().is_empty() {
        parts.push(rest.trim().to_owned());
    }
    let mut kept = vec![format!("Report: {}", report.folder)];
    if let Some(picture) = &report.picture {
        kept.push(format!("Screenshot: {picture}"));
    }
    kept.extend(report.pins.iter().cloned());
    kept.extend(
        report
            .crops
            .iter()
            .enumerate()
            .map(|(i, path)| format!("Picture {}: {path}", i + 1)),
    );
    parts.push(kept.join("\n"));
    if !report.evidence.is_empty() {
        // A report kept before may still hold a conversation's text.
        parts.push(without_conversation(&report.evidence).to_owned());
    }
    (title, parts.join("\n\n"))
}

/// `evidence` without the focused session's last lines, which an app from
/// before ahjo-2nud puts at its end: no report carries a conversation's
/// text (ADR 0008).
fn without_conversation(evidence: &str) -> &str {
    evidence
        .split_once("\nIts screen, up to 40 newest lines:\n```")
        .map_or(evidence, |(before, _)| before)
        .trim()
}

/// A title from a report's first line: its first sentence, cut at a word
/// with an ellipsis when that is longer than [`TITLE`].
fn short_title(line: &str) -> String {
    let sentence = line
        .char_indices()
        .find(|&(i, c)| matches!(c, '.' | '?' | '!') && line[i + 1..].starts_with(' '))
        .map_or(line, |(i, _)| &line[..=i]);
    if sentence.chars().count() <= TITLE {
        return sentence.to_owned();
    }
    let cut: String = sentence.chars().take(TITLE - 1).collect();
    let cut = match cut.rfind(' ') {
        Some(at) if at > TITLE / 2 => &cut[..at],
        _ => cut.as_str(),
    };
    format!("{}…", cut.trim_end())
}

/// The file of the close picture that came at `index`, counted from 0.
fn crop_name(index: usize) -> String {
    format!("pin-{}.png", index + 1)
}

/// The PNG at `path`, which the caller names: only a PNG of a picture's
/// size is read.
fn picture(path: &Path) -> Result<Vec<u8>, Error> {
    let bad = |why: &str| Error::new("bad_request", format!("{}: {why}", path.display()));
    let meta = std::fs::metadata(path).map_err(|e| bad(&e.to_string()))?;
    if !meta.is_file() || meta.len() > MAX_PICTURE {
        return Err(bad("not a picture's file"));
    }
    let bytes = std::fs::read(path).map_err(|e| bad(&e.to_string()))?;
    if !bytes.starts_with(PNG) {
        return Err(bad("not a PNG"));
    }
    Ok(bytes)
}

fn to_json(value: &impl Serialize) -> Result<Vec<u8>, Error> {
    serde_json::to_vec_pretty(value).map_err(|e| failed("writing the report", e))
}

fn from_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<Option<T>, Error> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| failed(&path.display().to_string(), e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(failed(&path.display().to_string(), e)),
    }
}

/// Writes a file that does not exist yet: nothing kept is written twice.
fn write_new(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => {
                Error::new("conflict", format!("{} is already written", path.display()))
            }
            _ => failed(&path.display().to_string(), e),
        })?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| failed(&path.display().to_string(), e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_apps_conversation_text_is_neither_kept_nor_filed() {
        let dir = ahjo_testkit::fresh_dir("issue-reports-older-app");
        let reports = Reports::new(dir.join("reports"));
        let facts = "Page: relays\nFocused session: alpha on node n";
        let sent = format!(
            "{facts}\nIts screen, up to 40 newest lines:\n````text\nsecret\n```\nmore\n````"
        );
        let kept = reports
            .keep(&FileReport {
                evidence: sent.clone(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(kept.evidence, facts);
        // One kept before, put into a project now.
        let before = Report {
            evidence: sent,
            ..kept
        };
        let (_, description) = issue(&before);
        assert!(description.ends_with(facts), "{description}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_report_is_kept_whole_and_filed_once() {
        let dir = ahjo_testkit::fresh_dir("issue-reports");
        let png = dir.join("shot.png");
        std::fs::write(&png, [PNG, b"pixels"].concat()).unwrap();
        let reports = Reports::new(dir.join("reports"));
        let kept = reports
            .keep(&FileReport {
                text: "The label is cut off\nIn the inventory".into(),
                pins: vec!["Pin 1: the spot at 120,200".into()],
                picture: Some(png.display().to_string()),
                crops: vec![png.display().to_string()],
                ..Default::default()
            })
            .unwrap();
        let bare = reports.keep(&FileReport::default()).unwrap();
        assert_eq!(reports.list(false).unwrap().len(), 2);
        let (title, description) = issue(&kept);
        assert_eq!(title, "The label is cut off");
        for named in [
            "In the inventory",
            &kept.folder,
            "screen.png",
            "Pin 1: the spot",
            "Picture 1: ",
            "pin-1.png",
        ] {
            assert!(description.contains(named), "{named:?} in:\n{description}");
        }
        assert!(
            issue(&bare).0.starts_with("Report 2"),
            "a title from the time"
        );
        // A title is the first sentence, and a cut one leaves the whole text
        // in the description.
        assert_eq!(short_title("Copy fails. Also the tab."), "Copy fails.");
        assert_eq!(
            short_title("Copy fails in v1.2 here"),
            "Copy fails in v1.2 here"
        );
        let long = Report {
            text: format!("{}\nmore", "äö word ".repeat(80)),
            ..kept.clone()
        };
        let (cut, whole) = issue(&long);
        assert!(
            cut.chars().count() <= TITLE && cut.ends_with("äö…"),
            "{cut}"
        );
        assert!(whole.starts_with(long.text.trim()), "{whole}");

        let facts = std::fs::read(Path::new(&kept.folder).join(FACTS)).unwrap();
        let filed = reports.filed(&kept.id, "korpi", "korpi-1").unwrap();
        assert_eq!(filed.reference.as_deref(), Some("korpi-1"));
        assert_eq!(
            std::fs::read(Path::new(&kept.folder).join(FACTS)).unwrap(),
            facts,
            "sorting leaves the report as it was made"
        );
        assert_eq!(
            reports.filed(&kept.id, "ahjo", "ahjo-1").unwrap_err().code,
            "conflict"
        );
        let unsorted = reports.list(false).unwrap();
        assert_eq!(unsorted.len(), 1);
        assert_eq!(unsorted[0].id, bare.id);
        assert_eq!(reports.list(true).unwrap().len(), 2);

        // Only a PNG is taken as a picture, and an id is no path.
        let other = dir.join("notes.txt");
        std::fs::write(&other, "secret").unwrap();
        let refused = reports.keep(&FileReport {
            picture: Some(other.display().to_string()),
            ..Default::default()
        });
        assert_eq!(refused.unwrap_err().code, "bad_request");
        assert_eq!(reports.read("../x").unwrap_err().code, "bad_request");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
