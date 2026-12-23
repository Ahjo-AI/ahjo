//! Evidence paths and problems for a run, fetched independently of its live projection.
use ahjo_relays_contract::{RunEvidence, RunOutput, RunTimeline, WrittenFile};

use std::sync::Arc;

/// Files the run wrote which are not already among its outputs, each with
/// what the node said of it: a folder of dependencies or build output it
/// folded into one entry carries how many files changed under it.
pub fn written_outputs(
    evidence: &RunEvidence,
    cwd: &str,
    outputs: &[RunOutput],
) -> Vec<(RunOutput, WrittenFile)> {
    let base = format!("{}/", cwd.trim_end_matches('/'));
    evidence
        .written
        .iter()
        // An output already names the file, even when the run copied it
        // into its own store under the same name.
        .filter(|w| {
            !outputs.iter().any(|o| {
                o.value == w.path
                    || (matches!(o.kind.as_str(), "file" | "folder")
                        && file_name(&o.value) == file_name(&w.path))
            })
        })
        .map(|w| {
            let output = RunOutput {
                name: w.path.strip_prefix(&base).unwrap_or(&w.path).to_owned(),
                kind: if w.files > 0 { "folder" } else { "file" }.into(),
                value: if w.copy.is_empty() {
                    w.path.clone()
                } else {
                    w.copy.clone()
                },
                card_id: String::new(),
                port_id: String::new(),
                attempt: 0,
                picks: Vec::new(),
            };
            (output, w.clone())
        })
        .collect()
}

#[derive(Default)]
pub struct Store {
    pub evidence: Option<RunEvidence>,
    /// The run in time, read with its evidence, and laid across its track
    /// once as it is read.
    pub timeline: Option<(RunTimeline, Option<super::timeline::Scale>)>,
    /// Why the node could not tell the run in time.
    pub timeline_error: Option<String>,
    pub read_at: Option<usize>,
    pub error: Option<String>,
}

pub enum Image {
    Loading,
    Ready(Arc<gpui::RenderImage>),
    Failed(String),
}

pub fn image_format(path: &str) -> Option<gpui::ImageFormat> {
    let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => gpui::ImageFormat::Png,
        "jpg" | "jpeg" => gpui::ImageFormat::Jpeg,
        "webp" => gpui::ImageFormat::Webp,
        "gif" => gpui::ImageFormat::Gif,
        "svg" => gpui::ImageFormat::Svg,
        "bmp" => gpui::ImageFormat::Bmp,
        "tif" | "tiff" => gpui::ImageFormat::Tiff,
        "ico" => gpui::ImageFormat::Ico,
        _ => return None,
    })
}

fn file_name(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path)
}
