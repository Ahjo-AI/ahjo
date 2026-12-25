//! Local still images for connector clients. `[media] enabled = false` disables it.
//! Set `[media.output_roots]` to place a connector's job folders under an
//! existing directory, keyed by connector name. Other connectors keep the
//! default directory under the node's config folder. A tracked config can
//! keep the map in a private file named by `[media] output_roots_file`.
//! `[media] program` names media-gen's command line and `[media] lint` the
//! prompt lint run before each job; without a program media_make answers
//! `media_unavailable`. media-gen owns GPU admission and the lifetime of its
//! ComfyUI process.
//!
//! A job's folder is named by when it was asked for, its name and the start of
//! its id (`2026-12-25-2218-island-1f0c2a9b`), so a person finds a picture in
//! the connector's folder; `media_show` names each file's path.
//!
//! What lasts: images stay in their job folder for good; a failed job keeps
//! its `media-gen.log` there, a finished one does not. Job status, and the
//! idempotency keys of `media_make`, are kept in memory, per connector set,
//! for a day (at most 4096 jobs, four running): a node restart stops the
//! running jobs and forgets them all, so `media_show` then answers
//! `job_not_found` and the client makes the image again.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ahjo_core::Error;
use ahjo_media_contract::{ImageData, MediaImage, MediaMade, MediaMake, MediaShow, MediaShown};
use ahjo_node_kit::{Area, Built, Command, Effect, Listing, Setup};
use base64::Engine;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::sync::{Semaphore, watch};
use uuid::Uuid;

pub const LISTING: Listing = Listing {
    name: "media",
    kinds: &[],
    commands: ahjo_media_contract::NAMES,
    build: &build,
};

const MAX_BYTES: usize = 5 * 1024 * 1024;
const MAX_JOBS: usize = 4096;
const KEEP: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Section {
    output_roots: BTreeMap<String, PathBuf>,
    output_roots_file: Option<PathBuf>,
    /// media-gen's command line, which makes the images. None, media_make
    /// says the node has none.
    program: Option<PathBuf>,
    /// The prompt lint run before a job (`prompt_lint.py`). None, none is.
    lint: Option<PathBuf>,
}

fn output_roots(setup: &Setup) -> anyhow::Result<BTreeMap<String, PathBuf>> {
    let mut section: Section = setup.config.section("media")?;
    if let Some(path) = &section.output_roots_file {
        let config = ahjo_node_kit::Config::load_private(&setup.config.path(path))?;
        config.known(&["media"])?;
        let extra: Section = config.section("media")?;
        anyhow::ensure!(
            extra.output_roots_file.is_none() && extra.program.is_none() && extra.lint.is_none(),
            "media output roots file holds output_roots alone"
        );
        for (name, path) in extra.output_roots {
            anyhow::ensure!(
                section
                    .output_roots
                    .insert(name.clone(), config.path(&path))
                    .is_none(),
                "duplicate media output root for {name}"
            );
        }
    }
    section
        .output_roots
        .into_iter()
        .map(|(name, path)| {
            let path = setup.config.path(&path).canonicalize()?;
            anyhow::ensure!(
                path.is_dir(),
                "media output root for {name} must be a directory"
            );
            Ok((name, path))
        })
        .collect()
}

pub fn build(setup: &Setup) -> anyhow::Result<Built> {
    let section: Section = setup.config.section("media")?;
    let at = |path: Option<PathBuf>| path.map(|p| setup.config.path(&p));
    Built::now(Media {
        state: Arc::new(State {
            dir: setup.dir.join("media"),
            output_roots: output_roots(setup)?,
            program: at(section.program),
            linter: at(section.lint),
            jobs: Mutex::new(HashMap::new()),
            admission: Arc::new(Semaphore::new(4)),
            shutdown: watch::channel(false).0,
        }),
    })
}

struct Media {
    state: Arc<State>,
}
struct State {
    dir: PathBuf,
    output_roots: BTreeMap<String, PathBuf>,
    program: Option<PathBuf>,
    linter: Option<PathBuf>,
    jobs: Mutex<HashMap<String, Job>>,
    admission: Arc<Semaphore>,
    shutdown: watch::Sender<bool>,
}
struct Job {
    owner: String,
    started: Instant,
    status: watch::Receiver<Status>,
}
#[derive(Clone)]
enum Status {
    Running,
    Done(Vec<MediaImage>),
    Failed(String),
}

impl Area for Media {
    fn hint(&self) -> Option<&'static str> {
        (self.state.program.is_some()).then_some(
            "You can make pictures: media_make, then media_show; video is an agent's job.",
        )
    }

    fn unset(&self) -> Vec<ahjo_core::commands::Unset> {
        let program = ahjo_core::commands::Unset::new(
            "[media] program",
            "making images; media-gen's command line",
        );
        self.state
            .program
            .is_none()
            .then_some(program)
            .into_iter()
            .collect()
    }

    fn stop(&self) -> ahjo_node_kit::BoxFuture<'_, ()> {
        Box::pin(async move {
            let statuses: Vec<_> = {
                let jobs = self.state.jobs.lock().unwrap();
                self.state.shutdown.send_replace(true);
                jobs.values().map(|j| j.status.clone()).collect()
            };
            for mut status in statuses {
                while matches!(*status.borrow(), Status::Running) {
                    if status.changed().await.is_err() {
                        break;
                    }
                }
            }
        })
    }
    fn commands(&self) -> Vec<Command> {
        let make = self.state.clone();
        let show = self.state.clone();
        vec![
            Command::for_request::<MediaMake, _, _>(Effect::Writes, move |r| {
                start(make.clone(), r)
            }),
            Command::for_request::<MediaShow, _, _>(Effect::Reads, move |r| {
                show_job(show.clone(), r)
            }),
        ]
    }
}

fn owner() -> Result<String, Error> {
    ahjo_node_kit::mcp::connector_set().ok_or_else(|| {
        Error::new(
            "connector_required",
            "Use media_make and media_show through a connector's door.",
        )
    })
}

fn validate(r: &MediaMake) -> Result<(u32, u32, u8), Error> {
    if r.prompt.trim().is_empty() || r.prompt.len() > 4000 {
        return Err(Error::new(
            "invalid_argument",
            "Give a prompt of 1 to 4000 bytes.",
        ));
    }
    if r.negative.as_ref().is_some_and(|s| s.len() > 2000) {
        return Err(Error::new(
            "invalid_argument",
            "Keep negative under 2000 bytes.",
        ));
    }
    if !matches!(r.preset.as_deref().unwrap_or("quick"), "quick" | "quality") {
        return Err(Error::new(
            "invalid_argument",
            "Choose preset quick or quality.",
        ));
    }
    if r.name.as_ref().is_some_and(|name| {
        name.is_empty()
            || name.len() > 40
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    }) {
        return Err(Error::new(
            "invalid_argument",
            "Use 1 to 40 letters, numbers, - or _ for the name.",
        ));
    }
    let (w, h) = match r.size.as_deref().unwrap_or("square") {
        "square" => (1024, 1024),
        "portrait" => (832, 1216),
        "landscape" => (1216, 832),
        _ => {
            return Err(Error::new(
                "invalid_argument",
                "Choose size square, portrait, or landscape.",
            ));
        }
    };
    let variants = r.variants.unwrap_or(1);
    if !(1..=4).contains(&variants) {
        return Err(Error::new("invalid_argument", "Choose 1 to 4 variants."));
    }
    if r.seed
        .is_some_and(|s| s > u32::MAX - u32::from(variants - 1))
    {
        return Err(Error::new(
            "invalid_argument",
            "Choose a smaller seed for these variants.",
        ));
    }
    Ok((w, h, variants))
}

async fn lint(program: &Path, prompt: &str) -> Result<(), Error> {
    let mut child = tokio::process::Command::new(program)
        .args(["--json", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| {
            Error::new(
                "media_unavailable",
                format!("Cannot start prompt lint ({e}); check media-gen is installed."),
            )
        })?;
    // A lint that exits before reading it all has decided; its status says how.
    match child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(prompt.as_bytes())
        .await
    {
        Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => {
            return Err(Error::new(
                "media_unavailable",
                format!("Cannot send prompt to lint ({e}); try again."),
            ));
        }
        _ => {}
    }
    let output = child.wait_with_output().await.map_err(|e| {
        Error::new(
            "media_unavailable",
            format!("Prompt lint failed ({e}); try again."),
        )
    })?;
    if !output.status.success() {
        let details: String = String::from_utf8_lossy(&output.stdout)
            .chars()
            .take(2000)
            .collect();
        return Err(Error::new(
            "prompt_lint",
            format!("Describe only what is visible in one frame, then retry: {details}"),
        ));
    }
    Ok(())
}

async fn start(state: Arc<State>, r: MediaMake) -> Result<MediaMade, Error> {
    let owner = owner()?;
    if *state.shutdown.borrow() {
        return Err(Error::new(
            "media_stopping",
            "The node is stopping; retry after it starts.",
        ));
    }
    let (width, height, variants) = validate(&r)?;
    let program = state.program.clone().ok_or_else(|| {
        Error::new(
            "media_unavailable",
            "This node names no media-gen; set [media] program in its config.",
        )
    })?;
    let permit = state.admission.clone().try_acquire_owned().map_err(|_| {
        Error::new(
            "media_busy",
            "Four image jobs are already active; wait for one to finish, then retry.",
        )
    })?;
    let mut shutdown = state.shutdown.subscribe();
    if let Some(linter) = &state.linter {
        tokio::select! {
            result = tokio::time::timeout(Duration::from_secs(5), lint(linter, &r.prompt)) => {
                result.map_err(|_| Error::new("media_unavailable", "Prompt lint timed out; retry or check media-gen."))??;
            }
            _ = shutdown.changed() => return Err(Error::new("media_stopping", "The node is stopping; retry after it starts.")),
        }
    }
    let id = Uuid::new_v4().to_string();
    let seed = r.seed.unwrap_or_else(|| {
        u32::from_le_bytes(
            Uuid::new_v4().as_bytes()[..4]
                .try_into()
                .expect("four bytes"),
        ) % (u32::MAX - 4)
    });
    let (tell, status) = watch::channel(Status::Running);
    {
        let mut jobs = state.jobs.lock().unwrap();
        if *state.shutdown.borrow() {
            return Err(Error::new(
                "media_stopping",
                "The node is stopping; retry after it starts.",
            ));
        }
        jobs.retain(|_, job| {
            job.started.elapsed() < KEEP || matches!(*job.status.borrow(), Status::Running)
        });
        if jobs.len() >= MAX_JOBS {
            return Err(Error::new(
                "media_busy",
                "The image job history is full; try again later.",
            ));
        }
        jobs.insert(
            id.clone(),
            Job {
                owner: owner.clone(),
                started: Instant::now(),
                status,
            },
        );
    }
    let name = r.name.as_deref().unwrap_or("image");
    let folder = job_folder(&jiff::Zoned::now(), name, &id);
    tokio::spawn(async move {
        let plan = ImagePlan {
            width,
            height,
            variants,
            seed,
            program,
        };
        let outcome = generate(
            state.output_roots.get(&owner).unwrap_or(&state.dir),
            &owner,
            &folder,
            &r,
            plan,
            state.shutdown.subscribe(),
        )
        .await;
        let _permit = permit;
        tell.send_replace(match outcome {
            Ok(images) => Status::Done(images),
            Err(e) => Status::Failed(e),
        });
    });
    Ok(MediaMade { job_id: id })
}

/// The folder of a job asked for `at` that time, in the user's own zone.
fn job_folder(at: &jiff::Zoned, name: &str, id: &str) -> String {
    let short: String = id.chars().take(8).collect();
    format!("{}-{name}-{short}", at.strftime("%Y-%m-%d-%H%M"))
}

struct ImagePlan {
    width: u32,
    height: u32,
    variants: u8,
    seed: u32,
    program: PathBuf,
}

async fn generate(
    root: &Path,
    owner: &str,
    folder: &str,
    r: &MediaMake,
    plan: ImagePlan,
    mut shutdown: watch::Receiver<bool>,
) -> Result<Vec<MediaImage>, String> {
    let ImagePlan {
        width,
        height,
        variants,
        seed,
        program,
    } = plan;
    // Connector names are set by the node, but still must be one path component.
    if owner.is_empty()
        || !owner
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    {
        return Err(
            "The connector name cannot be used for image storage; contact the node owner.".into(),
        );
    }
    let dir = root.join(owner).join(folder);
    private_dir(&dir)
        .map_err(|e| format!("Cannot create private image folder ({e}); check its permissions."))?;
    let negative = format!(
        // Anima's recipe negative (media-gen's anima-prompting skill); no content filter.
        "loli, chibi, letterboxing, pillarboxing, black border, white border, {}",
        r.negative.as_deref().unwrap_or("")
    );
    let mut lines = String::new();
    let name = r.name.as_deref().unwrap_or("image");
    let (steps, scheduler) = if r.preset.as_deref() == Some("quality") {
        ("30", "simple")
    } else {
        ("12", "beta")
    };
    for i in 0..variants {
        let out = dir.join(format!("{}-{}.png", name, i + 1));
        let args = vec![
            r.prompt.clone(),
            "--size".into(),
            format!("{width}x{height}"),
            "--steps".into(),
            steps.into(),
            "--guidance".into(),
            "3".into(),
            "--sampler".into(),
            "er_sde".into(),
            "--scheduler".into(),
            scheduler.into(),
            "--model".into(),
            "anima_baseV10.safetensors".into(),
            "--lora".into(),
            "rimixao5050.safetensors".into(),
            "--lora-weight".into(),
            "0.9".into(),
            "--negative".into(),
            negative.clone(),
            "--seed".into(),
            (seed + u32::from(i)).to_string(),
            "--out".into(),
            out.to_string_lossy().into_owned(),
        ];
        lines.push_str(&serde_json::to_string(&args).map_err(|e| e.to_string())?);
        lines.push('\n');
    }
    let jobs = dir.join("requests.jsonl");
    private_file(&jobs, lines.as_bytes())
        .map_err(|e| format!("Cannot write image request ({e}); check folder permissions."))?;
    let _request_file = TemporaryRequest(jobs.clone());
    if *shutdown.borrow() {
        return Err("The node stopped this job; make the image again.".into());
    }
    let log = dir.join("media-gen.log");
    private_file(&log, b"")
        .map_err(|e| format!("Cannot create the media log ({e}); check folder permissions."))?;
    let stderr = std::fs::OpenOptions::new()
        .append(true)
        .open(&log)
        .map_err(|e| format!("Cannot open the media log ({e}); check folder permissions."))?;
    let mut child = tokio::process::Command::new(program)
        .arg("anima")
        .arg("--jobs")
        .arg(&jobs)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr))
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("Cannot start media-gen ({e}); check it is installed."))?;
    let result = tokio::select! {
        status = child.wait() => status.map_err(|e| format!("Cannot wait for media-gen ({e}); retry."))?,
        _ = shutdown.changed() => {
            #[cfg(unix)]
            if let Some(pid) = child.id() {
                // media-gen forwards SIGTERM to its owned GPU job and waits for cleanup.
                unsafe { libc::kill(pid as i32, libc::SIGTERM); }
            }
            #[cfg(not(unix))]
            let _ = child.start_kill();
            // A producer that ignores SIGTERM must not hold the node's stop.
            if tokio::time::timeout(Duration::from_secs(30), child.wait()).await.is_err() {
                let _ = child.start_kill();
                let _ = child.wait().await;
            }
            return Err("The node stopped this job; make the image again.".into());
        }
    };
    tokio::fs::remove_file(&jobs).await.map_err(|e| {
        format!("Cannot remove temporary image request ({e}); check folder permissions.")
    })?;
    if !result.success() {
        return Err(format!(
            "media-gen failed ({result}); check {} for the cause, then retry.",
            log.display()
        ));
    }
    let mut images = Vec::new();
    for i in 0..variants {
        let path = dir.join(format!("{}-{}.png", name, i + 1));
        let length = tokio::fs::metadata(&path)
            .await
            .map_err(|e| format!("Cannot inspect generated image ({e}); retry the job."))?
            .len();
        if length > MAX_BYTES as u64 {
            return Err("The generated image exceeds 5 MiB; retry with a simpler prompt.".into());
        }
        let bytes = tokio::fs::read(&path)
            .await
            .map_err(|e| format!("Cannot read generated image ({e}); retry the job."))?;
        let dimensions = bytes.get(16..24).map(|p| {
            (
                u32::from_be_bytes(p[..4].try_into().expect("four bytes")),
                u32::from_be_bytes(p[4..].try_into().expect("four bytes")),
            )
        });
        if bytes.len() > MAX_BYTES
            || !bytes.starts_with(b"\x89PNG\r\n\x1a\n")
            || bytes.get(12..16) != Some(b"IHDR")
            || dimensions != Some((width, height))
        {
            return Err("Generated image is missing, invalid, or larger than 5 MiB; retry with a simpler prompt.".into());
        }
        images.push(MediaImage {
            path: path.to_string_lossy().into_owned(),
            width,
            height,
            bytes: bytes.len() as u64,
            seed: seed + u32::from(i),
            sha256: hex::encode(Sha256::digest(&bytes)),
        });
    }
    // The log only explains a failure; a finished job keeps its images alone.
    let _ = tokio::fs::remove_file(&log).await;
    Ok(images)
}

async fn show_job(state: Arc<State>, r: MediaShow) -> Result<MediaShown, Error> {
    let owner = owner()?;
    let mut status = {
        let jobs = state.jobs.lock().unwrap();
        let job = jobs
            .get(&r.job_id)
            .filter(|j| j.owner == owner)
            .ok_or_else(|| {
                Error::new(
                    "job_not_found",
                    "No such image job for this connector; check the job id or make a new image.",
                )
            })?;
        job.status.clone()
    };
    if matches!(*status.borrow(), Status::Running) {
        let _ = tokio::time::timeout(Duration::from_secs(30), status.changed()).await;
    }
    let current = status.borrow().clone();
    let (status, error, images, image) = match current {
        Status::Running => ("running", None, Vec::new(), None),
        Status::Failed(e) => ("failed", Some(e), Vec::new(), None),
        Status::Done(images) => {
            let index = usize::from(r.variant.unwrap_or(1));
            let item = index
                .checked_sub(1)
                .and_then(|i| images.get(i))
                .ok_or_else(|| {
                    Error::new(
                        "invalid_argument",
                        format!("Choose a variant from 1 to {}.", images.len()),
                    )
                })?;
            let length = tokio::fs::metadata(&item.path)
                .await
                .map_err(|e| {
                    Error::new(
                        "image_unavailable",
                        format!("Cannot inspect the image ({e}); make it again."),
                    )
                })?
                .len();
            if length > MAX_BYTES as u64 {
                return Err(Error::new(
                    "image_unavailable",
                    "Image grew beyond 5 MiB; make it again.",
                ));
            }
            let bytes = tokio::fs::read(&item.path).await.map_err(|e| {
                Error::new(
                    "image_unavailable",
                    format!("Cannot read the image ({e}); make it again."),
                )
            })?;
            if bytes.len() > MAX_BYTES || hex::encode(Sha256::digest(&bytes)) != item.sha256 {
                return Err(Error::new(
                    "image_unavailable",
                    "The image changed after generation; make it again.",
                ));
            }
            let image = ImageData {
                mime_type: "image/png".into(),
                data: base64::engine::general_purpose::STANDARD.encode(bytes),
            };
            ("done", None, images, Some(image))
        }
    };
    Ok(MediaShown {
        job_id: r.job_id,
        status: status.into(),
        error,
        images,
        image,
    })
}

struct TemporaryRequest(PathBuf);
impl Drop for TemporaryRequest {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_file(&self.0)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!(
                "ahjo: could not remove temporary media request {}: {error}",
                self.0.display()
            );
        }
    }
}

fn private_dir(path: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

fn private_file(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)?.write_all(contents)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> MediaMake {
        MediaMake {
            prompt: "a red apple on a table".into(),
            negative: None,
            preset: None,
            name: None,
            size: None,
            seed: Some(11),
            variants: Some(2),
        }
    }

    #[test]
    fn a_jobs_folder_sorts_by_day_and_says_what_it_holds() {
        let at: jiff::Zoned = "2026-12-05T09:07[Europe/Helsinki]".parse().unwrap();
        let folder = job_folder(&at, "island", "1f0c2a9b-1111-4111-8111-111111111111");
        assert_eq!(folder, "2026-12-05-0907-island-1f0c2a9b");
    }

    #[test]
    fn bounds_requests_before_starting_a_job() {
        let mut r = request();
        assert_eq!(validate(&r).unwrap(), (1024, 1024, 2));
        r.variants = Some(5);
        assert_eq!(validate(&r).unwrap_err().code, "invalid_argument");
        r.variants = Some(2);
        r.seed = Some(u32::MAX);
        assert_eq!(validate(&r).unwrap_err().code, "invalid_argument");
        r.seed = None;
        r.size = Some("huge".into());
        assert_eq!(validate(&r).unwrap_err().code, "invalid_argument");
        r.size = None;
        r.name = Some("../escape".into());
        assert_eq!(validate(&r).unwrap_err().code, "invalid_argument");
        r.name = None;
        // The user rejected content rules on these tools (2026-12-21): a
        // prompt is bounded by size only.
        r.prompt = "a nude figure".into();
        assert!(validate(&r).is_ok());
    }

    #[tokio::test]
    async fn batch_uses_argv_and_returns_each_seed_and_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("fixture.png"),
            include_bytes!("../tests/solid.png"),
        )
        .unwrap();
        let source = dir.path().join("fake.rs");
        let program = dir.path().join("fake-media");
        std::fs::write(
            &source,
            r##"
use std::{env,fs};
fn main() {
    let args: Vec<_> = env::args().collect();
    assert_eq!(&args[1..3], &["anima", "--jobs"]);
    for line in fs::read_to_string(&args[3]).unwrap().lines() {
        let path = line.split("\"--out\",\"").nth(1).unwrap().split('\"').next().unwrap();
        fs::write(path, include_bytes!("fixture.png")).unwrap();
    }
}
"##,
        )
        .unwrap();
        let built = std::process::Command::new("rustc")
            .arg(&source)
            .arg("-o")
            .arg(&program)
            .status()
            .unwrap();
        assert!(built.success());
        let (_stop, stopped) = watch::channel(false);
        let images = generate(
            dir.path(),
            "muse",
            "job",
            &request(),
            ImagePlan {
                width: 1024,
                height: 1024,
                variants: 2,
                seed: 11,
                program,
            },
            stopped,
        )
        .await
        .unwrap();
        assert_eq!(images.len(), 2);
        assert_eq!((images[0].seed, images[1].seed), (11, 12));
        assert!(
            images
                .iter()
                .all(|i| Path::new(&i.path).exists() && i.sha256.len() == 64)
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(dir.path().join("muse/job"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
            assert!(!dir.path().join("muse/job/requests.jsonl").exists());
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn connector_calls_keep_jobs_isolated_and_recorded() {
        use ahjo_node_kit::mcp::ToolSet;
        use ahjo_node_kit::{Config, NodeClient, Options};
        use serde_json::json;
        use std::sync::OnceLock;
        static FAKE: OnceLock<PathBuf> = OnceLock::new();
        fn build_fake(setup: &Setup) -> anyhow::Result<Built> {
            Built::now(Media {
                state: Arc::new(State {
                    dir: setup.dir.join("media"),
                    output_roots: output_roots(setup)?,
                    program: Some(FAKE.get().unwrap().clone()),
                    linter: Some(FAKE.get().unwrap().clone()),
                    jobs: Mutex::new(HashMap::new()),
                    admission: Arc::new(Semaphore::new(4)),
                    shutdown: watch::channel(false).0,
                }),
            })
        }
        const LISTED: Listing = Listing {
            name: "media",
            kinds: &[],
            commands: ahjo_media_contract::NAMES,
            build: &build_fake,
        };
        fn instructions(_: &ahjo_node_kit::config::NodeSection) -> String {
            String::new()
        }
        const fn set(name: &'static str) -> ToolSet {
            ToolSet {
                name,
                tools: &["media_make", "media_show"],
                unlisted: &[],
                instructions,
                vocabulary: &[],
                forward: &[],
                changes: None,
                mark: None,
                renamed: &[],
                clients: &[],
            }
        }
        let scratch = tempfile::tempdir().unwrap();
        std::fs::write(
            scratch.path().join("fixture.png"),
            include_bytes!("../tests/solid.png"),
        )
        .unwrap();
        let source = scratch.path().join("fake.rs");
        let fake = scratch.path().join("fake");
        std::fs::write(
            &source,
            r##"
use std::{env,fs};
fn main() {
    let args: Vec<_> = env::args().collect();
    if args[1] == "--json" { println!("[]"); return; }
    for line in fs::read_to_string(&args[3]).unwrap().lines() {
        let path = line.split("\"--out\",\"").nth(1).unwrap().split('\"').next().unwrap();
        fs::write(path, include_bytes!("fixture.png")).unwrap();
    }
}
"##,
        )
        .unwrap();
        assert!(
            std::process::Command::new("rustc")
                .arg(&source)
                .arg("-o")
                .arg(&fake)
                .status()
                .unwrap()
                .success()
        );
        FAKE.set(fake).unwrap();
        let dir = scratch.path().join("node");
        std::fs::create_dir_all(&dir).unwrap();
        let output = dir.join("private-output");
        std::fs::create_dir(&output).unwrap();
        private_file(
            &dir.join("output.toml"),
            b"[media.output_roots]\nmuse = \"private-output\"\n",
        )
        .unwrap();
        let config = Config::parse(
            "[node]\nconnectors = { listen = \"127.0.0.1:0\" }\n[media]\noutput_roots_file = \"output.toml\"\n",
            dir.clone(),
        )
        .unwrap();
        let node = ahjo_node_kit::start_with(
            Options {
                home: Some(dir.clone()),
                liveness: Default::default(),
                dir: dir.clone(),
                config,
                listen: Some("127.0.0.1:0".into()),
            },
            &[LISTED],
            &[set("muse"), set("grok")],
        )
        .await
        .unwrap();
        let client =
            NodeClient::new(Some(&format!("http://{}", node.connectors.unwrap()))).unwrap();
        async fn call(
            client: &NodeClient,
            set: &str,
            name: &str,
            arguments: serde_json::Value,
        ) -> serde_json::Value {
            let (body, _) = client.request(axum::http::Method::POST, &format!("/mcp/{set}"), Some(json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":arguments}})), None).await.unwrap();
            body["result"].clone()
        }
        let args = json!({"prompt":"a red apple", "idempotency_key":"same"});
        let first = call(&client, "muse", "media_make", args.clone()).await;
        assert_eq!(first["isError"], false, "{first}");
        let job = first["structuredContent"]["job_id"].as_str().unwrap();
        let repeat = call(&client, "muse", "media_make", args.clone()).await;
        assert_eq!(repeat["structuredContent"]["job_id"], job);
        let other = call(&client, "grok", "media_make", args).await;
        assert_ne!(other["structuredContent"]["job_id"], job);
        let refused = call(&client, "grok", "media_show", json!({"job_id":job})).await;
        assert_eq!(refused["isError"], true);
        let shown = call(&client, "muse", "media_show", json!({"job_id":job})).await;
        assert_eq!(shown["structuredContent"]["status"], "done", "{shown}");
        assert!(
            shown["structuredContent"]["image"]["data"]
                .as_str()
                .is_some()
        );
        let actual = shown["structuredContent"]["images"][0]["path"]
            .as_str()
            .unwrap();
        // A folder a person finds: the day first, and the job it belongs to.
        let folder = Path::new(actual).parent().unwrap();
        assert_eq!(folder.parent().unwrap(), output.join("muse"));
        let folder = folder.file_name().unwrap().to_str().unwrap();
        assert!(folder.starts_with("20"), "{folder}");
        assert!(
            folder.ends_with(&format!("-image-{}", &job[..8])),
            "{folder}"
        );
        let other_job = other["structuredContent"]["job_id"].as_str().unwrap();
        let shown = call(&client, "grok", "media_show", json!({"job_id":other_job})).await;
        let actual = shown["structuredContent"]["images"][0]["path"]
            .as_str()
            .unwrap();
        assert!(Path::new(actual).starts_with(dir.join("media/grok")));
        let records = std::fs::read_to_string(dir.join("connector-calls.jsonl")).unwrap();
        let calls: Vec<serde_json::Value> = records
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert!(
            calls
                .iter()
                .any(|c| c["set"] == "muse" && c["tool"] == "media_make" && c["changes"] == true)
        );
        assert!(
            calls
                .iter()
                .any(|c| c["set"] == "muse" && c["tool"] == "media_show" && c["changes"] == false)
        );
        node.stop().await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn shutdown_stops_the_owned_producer_and_removes_its_request() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("wait.rs");
        let program = dir.path().join("wait");
        std::fs::write(
            &source,
            r##"
use std::{env,fs,path::Path,time::Duration};
fn main() {
    let args: Vec<_> = env::args().collect();
    fs::write(Path::new(&args[3]).parent().unwrap().join("started"), b"yes").unwrap();
    loop { std::thread::sleep(Duration::from_secs(60)); }
}
"##,
        )
        .unwrap();
        assert!(
            std::process::Command::new("rustc")
                .arg(&source)
                .arg("-o")
                .arg(&program)
                .status()
                .unwrap()
                .success()
        );
        let (stop, stopped) = watch::channel(false);
        let root = dir.path().to_owned();
        let work = tokio::spawn(async move {
            generate(
                &root,
                "muse",
                "job",
                &request(),
                ImagePlan {
                    width: 1024,
                    height: 1024,
                    variants: 1,
                    seed: 11,
                    program,
                },
                stopped,
            )
            .await
        });
        let marker = dir.path().join("muse/job/started");
        tokio::time::timeout(Duration::from_secs(5), async {
            while !marker.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        stop.send_replace(true);
        let result = tokio::time::timeout(Duration::from_secs(5), work)
            .await
            .unwrap()
            .unwrap();
        assert!(result.unwrap_err().contains("stopped"));
        assert!(!dir.path().join("muse/job/requests.jsonl").exists());
    }
}
