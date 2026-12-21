//! Commands for making and showing local still images.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Start a clean local still image. Use media_show with the returned job id.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MediaMake {
    /// What to draw, described as a visible scene.
    pub prompt: String,
    /// Things to avoid in the image.
    #[serde(default)]
    pub negative: Option<String>,
    /// quick or quality. Default: quick.
    #[serde(default)]
    pub preset: Option<String>,
    /// A short name for the output files, using letters, numbers, - or _.
    #[serde(default)]
    pub name: Option<String>,
    /// square, portrait, or landscape. Default: square.
    #[serde(default)]
    pub size: Option<String>,
    /// Reproduce a result with its seed. A seed is chosen if omitted.
    #[serde(default)]
    pub seed: Option<u32>,
    /// Number of variants, 1 to 4. Default: 1.
    #[serde(default)]
    pub variants: Option<u8>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct MediaMade {
    pub job_id: String,
}

/// Wait up to 30 seconds for an image job. If it is still running, call again.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MediaShow {
    /// Job id returned by media_make.
    pub job_id: String,
    /// Which variant to show, starting at 1. Defaults to 1.
    #[serde(default)]
    pub variant: Option<u8>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct MediaShown {
    pub job_id: String,
    /// running, done, or failed.
    pub status: String,
    /// What to do if the job failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The finished images; variants are listed in seed order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<MediaImage>,
    /// The selected variant as base64. Use variant to show another.
    #[schemars(extend("x-ahjo-image" = true))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<ImageData>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MediaImage {
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    pub seed: u32,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ImageData {
    pub mime_type: String,
    pub data: String,
}

ahjo_core::typed_commands! {
    names NAMES;
    MediaMake => "media_make", MediaMade;
    MediaShow => "media_show", MediaShown, timeout std::time::Duration::from_secs(35);
}
