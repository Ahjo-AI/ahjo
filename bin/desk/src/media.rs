//! The files of what an ask shows, as they are on this machine: read before
//! the ask is posted and sent to the desk, which keeps its own copies.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::io::sink;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ahjo_desk_contract::{CLIPS, Copied, Draft, DraftMedia, MEDIA_PATH, MediaCheck};
use ahjo_desk_server::Copies;
use ahjo_node_kit::program;
use tokio::process::Command;

use crate::{Failed, Server};

/// The most a page may bring with it.
const FILES: usize = 2_000;
const SIZE: u64 = 1 << 30;

/// What every browser and the app play.
const PLAYS: [&str; 2] = ["h264,yuv420p", "h264,yuvj420p"];

/// Files to send, by what is in them.
#[derive(Default)]
pub struct Files {
    by_hash: BTreeMap<String, PathBuf>,
    /// Where clips made to play are, until they are sent.
    made: Option<tempfile::TempDir>,
}

fn is_page(path: &Path) -> bool {
    let end = path.extension().unwrap_or_default().to_ascii_lowercase();
    end == "html" || end == "htm"
}

impl Files {
    /// Reads every file `ask` shows and says in it what they are.
    pub async fn of(ask: &mut Draft) -> Result<Files, Failed> {
        let mut files = Files::default();
        for media in ask.all_media_mut() {
            files.add(media).await?;
        }
        Ok(files)
    }

    /// Reads the files of one picture, clip or page and says in it what they
    /// are.
    pub async fn add(&mut self, media: &mut DraftMedia) -> Result<(), Failed> {
        // Refused by the server, in its words.
        let is_path = |path: &String| !path.is_empty() && !path.contains(char::is_control);
        let Some(path) = media.path.clone().filter(is_path) else {
            return Ok(());
        };
        let path = Path::new(&path);
        let end = path.extension().unwrap_or_default().to_ascii_lowercase();
        if is_page(path) {
            self.page(path, media)
        } else if CLIPS.iter().any(|clip| end == *clip) {
            self.clip(path, media).await
        } else {
            media.files = vec![self.read(path, &name(path)?)?];
            Ok(())
        }
    }

    /// Reads a page without its folder, which could not be brought: for one
    /// posted long ago, that nobody can post again. False when it is no page.
    pub fn add_alone(&mut self, media: &mut DraftMedia) -> Result<bool, Failed> {
        let Some(path) = media.path.clone() else {
            return Ok(false);
        };
        let path = Path::new(&path);
        if !is_page(path) {
            return Ok(false);
        }
        media.files = vec![self.read(path, &name(path)?)?];
        Ok(true)
    }

    /// Keeps what `copies` does not have, on the desk's own machine.
    pub fn keep(&self, copies: &Copies) -> Result<(), Failed> {
        let hashes: Vec<String> = self.by_hash.keys().cloned().collect();
        for hash in copies.missing(&hashes) {
            let path = &self.by_hash[&hash];
            let mut from = std::fs::File::open(path).map_err(|error| unread(path, &error))?;
            let mut coming = copies.receive(Some(&hash))?;
            std::io::copy(&mut from, &mut coming).map_err(|error| unread(path, &error))?;
            coming.finish()?;
        }
        Ok(())
    }

    /// Sends what the desk does not have.
    pub async fn send(&self, server: &Server) -> Result<(), Failed> {
        if self.by_hash.is_empty() {
            return Ok(());
        }
        let hashes = self.by_hash.keys().cloned().collect();
        let lacks = server.call(&MediaCheck { hashes }).await?;
        for hash in lacks.missing {
            let Some(path) = self.by_hash.get(&hash) else {
                continue;
            };
            let file = std::fs::File::open(path).map_err(|error| unread(path, &error))?;
            let route = format!("{MEDIA_PATH}/{hash}");
            let sent = server.instance.send(&route, file);
            sent.await.map_err(|error| {
                Failed::said(format!(
                    "{} did not reach the desk, so nothing was posted: {}",
                    path.display(),
                    error.message
                ))
            })?;
        }
        Ok(())
    }

    fn read(&mut self, path: &Path, name: &str) -> Result<Copied, Failed> {
        let about = std::fs::metadata(path).map_err(|error| unread(path, &error))?;
        if !about.is_file() {
            return Err(unread(path, &"it is no file"));
        }
        let mut file = std::fs::File::open(path).map_err(|error| unread(path, &error))?;
        let hash = ahjo_desk_server::hash(&mut file, &mut sink());
        let hash = hash.map_err(|error| unread(path, &error))?;
        self.by_hash.insert(hash.clone(), path.to_owned());
        Ok(Copied {
            name: name.to_owned(),
            hash,
            size: about.len(),
        })
    }

    /// A page with every file in its folder, or in the one named `root`.
    fn page(&mut self, path: &Path, media: &mut DraftMedia) -> Result<(), Failed> {
        let root = match &media.root {
            Some(root) => PathBuf::from(root),
            None => path.parent().unwrap_or(Path::new("/")).to_owned(),
        };
        let root = root.canonicalize().map_err(|error| unread(&root, &error))?;
        let page = path.canonicalize().map_err(|error| unread(path, &error))?;
        if !page.starts_with(&root) {
            return Err(Failed::said(format!(
                "{} is not in its root {}",
                path.display(),
                root.display()
            )));
        }
        let mut found = BTreeSet::new();
        let (mut size, mut folders) = (0, vec![root.clone()]);
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).map_err(|error| unread(&folder, &error))? {
                let path = entry.map_err(|error| unread(&folder, &error))?.path();
                // What a tool keeps beside a page is no part of it.
                if path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with('.'))
                {
                    continue;
                }
                let real = path.canonicalize().map_err(|error| unread(&path, &error))?;
                if !real.starts_with(&root) {
                    return Err(Failed::said(format!(
                        "{} leads out of the page's folder {}: copy it there",
                        path.display(),
                        root.display()
                    )));
                }
                if real.is_dir() {
                    if real != path {
                        return Err(Failed::said(format!(
                            "{} is a link to a folder: copy the folder there",
                            path.display()
                        )));
                    }
                    folders.push(path);
                    continue;
                }
                size += std::fs::metadata(&path)
                    .map_err(|error| unread(&path, &error))?
                    .len();
                found.insert(path);
                if found.len() > FILES || size > SIZE {
                    return Err(Failed::said(format!(
                        "{} holds more than a page may bring ({FILES} files, 1 GB): put the page \
                         and what it uses in a folder of their own, or name one as \"root\"",
                        root.display()
                    )));
                }
            }
        }
        found.remove(&page);
        for path in [page].into_iter().chain(found) {
            let within = path.strip_prefix(&root).unwrap_or(&path);
            let parts = within
                .iter()
                .map(|part| text(part, &path))
                .collect::<Result<Vec<_>, _>>()?;
            let file = self.read(&path, &parts.join("/"))?;
            media.files.push(file);
        }
        Ok(())
    }

    /// A clip, and one that plays everywhere made from it where it does not.
    async fn clip(&mut self, path: &Path, media: &mut DraftMedia) -> Result<(), Failed> {
        let posted = self.read(path, &name(path)?)?;
        let mut probe = Command::new("ffprobe");
        probe.args(["-v", "error", "-select_streams", "v:0", "-of", "csv=p=0"]);
        probe
            .args(["-show_entries", "stream=codec_name,pix_fmt"])
            .arg(path);
        let probed = match run(probe, "ffprobe", Duration::from_secs(60)).await {
            Ok(said) => said.map_err(|why| unread(path, &why))?,
            Err(why) => {
                media.unconverted = Some(why);
                media.files = vec![posted];
                return Ok(());
            }
        };
        let end = path.extension().unwrap_or_default().to_ascii_lowercase();
        if (end == "mp4" || end == "m4v") && PLAYS.contains(&probed.trim().trim_end_matches(',')) {
            media.files = vec![posted];
            return Ok(());
        }
        let folder = match &self.made {
            Some(folder) => folder,
            None => self.made.insert(tempfile::tempdir().map_err(Failed::said)?),
        };
        let name = format!(
            "{}.h264.mp4",
            path.file_stem().unwrap_or_default().to_string_lossy()
        );
        let made = folder.path().join(format!("{}.mp4", posted.hash));
        let mut convert = Command::new("ffmpeg");
        convert.args(["-y", "-v", "error", "-i"]).arg(path);
        convert.args([
            "-map", "0:v:0", "-map", "0:a:0?", "-c:v", "libx264", "-preset", "veryfast",
        ]);
        convert.args(["-vf", "scale=trunc(iw/2)*2:trunc(ih/2)*2", "-crf", "20"]);
        convert
            .args([
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-movflags",
                "+faststart",
            ])
            .arg(&made);
        match run(convert, "ffmpeg", Duration::from_secs(600)).await {
            Ok(said) => {
                said.map_err(|why| {
                    let why = format!("{} could not be made to play: {why}", path.display());
                    Failed::said(why)
                })?;
                media.files = vec![self.read(&made, &name)?, posted];
            }
            Err(why) => {
                media.unconverted = Some(why);
                media.files = vec![posted];
            }
        }
        Ok(())
    }
}

/// What a program said, or why it failed; `Err` when it could not be run.
async fn run(
    command: Command,
    name: &str,
    within: Duration,
) -> Result<Result<String, String>, String> {
    let ran = program::run(command, name, b"", within).await?;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
    Ok(match ran.status.success() {
        true => Ok(text(&ran.said)),
        false => Err(text(&ran.complained)
            .lines()
            .last()
            .unwrap_or("it failed")
            .to_owned()),
    })
}

fn name(path: &Path) -> Result<String, Failed> {
    text(path.file_name().unwrap_or_default(), path)
}

fn text(name: &OsStr, path: &Path) -> Result<String, Failed> {
    let name = name
        .to_str()
        .ok_or_else(|| unread(path, &"its name is not text"))?;
    Ok(name.to_owned())
}

fn unread(path: &Path, why: &dyn std::fmt::Display) -> Failed {
    Failed::said(format!("cannot read {}: {why}", path.display()))
}
