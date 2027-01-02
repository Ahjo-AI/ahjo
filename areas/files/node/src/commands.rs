//! File commands, used by both the CLI and MCP.

use crate::{Files, FilesError};
use ahjo_core::{Error, TypedCommand};
use ahjo_files_contract::{
    BASE_REQUIRED, Diff, FILE_CHANGED, IO_ERROR, Matches, NOT_FOUND, OUTSIDE_ROOTS, RepoStatus,
    commands::{
        FileCopy, FileCreateFolder, FileDelete, FileDeleted, FileDiff, FileList, FileListChanges,
        FileListImages, FileListRecent, FileListed, FileMove, FilePath, FileRead, FileReadImage,
        FileReadResult, FileResume, FileSearch, FileSearchPaths, FileSearched, FileShowTransfer,
        FileStat, FileStated, FileTransferResult, FileWrite, FileWritten, LIST_LIMIT, ListContent,
        ReadContent,
    },
};
use ahjo_node_kit::{Command, Effect, mcp::Transport};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use schemars::JsonSchema;
use std::{path::Path, sync::Arc, time::Duration};

fn bad(message: impl Into<String>) -> Error {
    Error::new("bad_request", message)
}

fn path(files: &Files, raw: &str) -> Result<String, Error> {
    let path = Path::new(raw);
    match path.strip_prefix("~") {
        Ok(rest) => files
            .home
            .as_ref()
            .ok_or_else(|| bad("home is unavailable"))?
            .join(rest)
            .into_os_string()
            .into_string()
            .map_err(|_| bad("path is not UTF-8")),
        Err(_) => Ok(raw.to_owned()),
    }
}

fn blocking<Input, F>(files: &Arc<Files>, effect: Effect, work: F) -> Command
where
    Input: TypedCommand + JsonSchema + Send,
    Input::Output: JsonSchema,
    F: Fn(&Files, Input) -> Result<Input::Output, Error> + Copy + Send + Sync + 'static,
{
    let files = files.clone();
    Command::for_request(effect, move |args| {
        let files = files.clone();
        async move {
            ahjo_node_kit::mcp::blocking(move || work(&files, args))
                .await
                .map_err(|error| Error::new(IO_ERROR, error.to_string()))?
        }
    })
}

pub fn commands(files: Arc<Files>) -> Vec<Command> {
    let copying = files.clone();
    let resuming = files.clone();
    let tracking = files.clone();
    vec![
        blocking(&files, Effect::Reads, list),
        blocking(&files, Effect::Reads, read),
        blocking(&files, Effect::Reads, |files, args: FileDiff| {
            on_path(files, &args.path, |at| {
                Ok::<Diff, Error>(files.diff(at, args.whole.unwrap_or_default())?)
            })
        }),
        blocking(&files, Effect::Reads, |files, args: FileListChanges| {
            on_path(files, &args.path, |at| {
                Ok::<RepoStatus, Error>(files.status(at)?)
            })
        }),
        blocking(&files, Effect::Reads, |files, args: FileListRecent| {
            let under = args
                .path
                .as_deref()
                .map(|raw| path(files, raw))
                .transpose()?;
            Ok(files.recent(under.as_deref())?)
        }),
        blocking(&files, Effect::Destroys, write),
        blocking(&files, Effect::Sets, |files, args: FileCreateFolder| {
            on_path(files, &args.path, |at| {
                guard(files, at)?;
                files.create_folder(at)?;
                Ok(FilePath {
                    node: files.node.clone(),
                    path: at.into(),
                    version: None,
                })
            })
        }),
        blocking(&files, Effect::Writes, |files, args: FileMove| {
            on_path(files, &args.path, |at| {
                let to = path(files, &args.to)?;
                let version = match &args.base {
                    Some(base) => Some(unchanged_since(files, at, base)?),
                    None => None,
                };
                guard(files, &to)?;
                files.rename(at, &to)?;
                let version =
                    version.or_else(|| files.read(&to, crate::MAX_BYTES).ok().map(|r| r.1));
                Ok(FilePath {
                    node: files.node.clone(),
                    path: to,
                    version,
                })
            })
        }),
        blocking(&files, Effect::Destroys, |files, args: FileDelete| {
            on_path(files, &args.path, |at| {
                if let Some(base) = &args.base {
                    unchanged_since(files, at, base)?;
                }
                files.delete(at)?;
                Ok(FileDeleted {
                    node: files.node.clone(),
                    path: at.into(),
                    deleted: true,
                })
            })
        }),
        blocking(&files, Effect::Reads, locate),
        blocking(&files, Effect::Reads, |files, args: FileSearch| {
            on_path(files, &args.path, |at| {
                let (results, next_cursor) =
                    files.find_text(at, &args.query, args.cursor.as_deref())?;
                Ok(FileSearched {
                    node: files.node.clone(),
                    results,
                    next_cursor,
                })
            })
        }),
        blocking(&files, Effect::Reads, |files, args: FileStat| {
            Ok(FileStated {
                times: files.stat(&args.paths),
            })
        }),
        blocking(&files, Effect::Reads, |files, args: FileListImages| {
            let folder = path(files, &args.folder)?;
            files.images(&folder, args.limit)
        }),
        blocking(&files, Effect::Reads, |files, args: FileReadImage| {
            let folder = path(files, &args.folder)?;
            files.image(&folder, &args.path)
        }),
        Command::for_request(Effect::Writes, move |args: FileCopy| {
            let files = copying.clone();
            async move {
                let from = path(&files, &args.path)?;
                let to = path(&files, &args.to)?;
                let target = args.to_node.as_deref().unwrap_or(&files.node);
                if target == files.node
                    && let Some(name) = Path::new(&from).file_name()
                {
                    let into = Path::new(&to).join(name);
                    guard(&files, &into.to_string_lossy())?;
                }
                let id = files.copy(&from, target, &to)?;
                wait(&files, id).await
            }
        }),
        Command::for_request(Effect::Writes, move |args: FileResume| {
            let files = resuming.clone();
            async move {
                files.resume(&args.id).map_err(|error| match error {
                    FilesError::NotFound => {
                        Error::new(NOT_FOUND, format!("no transfer {} on this node", args.id))
                    }
                    other => Error::from(other),
                })?;
                wait(&files, args.id).await
            }
        }),
        Command::for_request(Effect::Reads, move |args: FileShowTransfer| {
            let files = tracking.clone();
            async move { transfer(&files, args.id) }
        }),
    ]
    .into_iter()
    .map(|command| command.with_error_status(crate::error::failure_status))
    .collect()
}

fn on_path<T>(
    files: &Files,
    raw: &str,
    operation: impl FnOnce(&str) -> Result<T, Error>,
) -> Result<T, Error> {
    // A chat runs the command as a tool, anyone else at a command line.
    let list = match ahjo_node_kit::mcp::through_connectors() {
        true => "file_list",
        false => "ahjo file list",
    };
    let given = path(files, raw)?;
    operation(&given).map_err(|error| {
        let roots = format!("{list} without a path names the roots");
        if error.code == OUTSIDE_ROOTS {
            return Error::new(error.code, format!("{}; {roots}", error.message));
        }
        let at = files.roots.local(&given);
        let at = Path::new(at.as_ref());
        if error.code != NOT_FOUND || at.exists() {
            return error;
        }
        // The nearest folder that is there: the parent may be gone too.
        let near = at.ancestors().find(|f| f.is_dir()).unwrap_or(at);
        let next = match files.roots.existing(&near.to_string_lossy()) {
            Ok(_) => format!("{list} {} lists what is there", near.display()),
            Err(error @ FilesError::Withheld) => return error.into(),
            Err(_) => roots,
        };
        Error::new(
            error.code,
            format!("{} ({}); {next}", error.message, at.display()),
        )
    })
}

fn list(files: &Files, args: FileList) -> Result<FileListed, Error> {
    let Some(raw) = args.path else {
        return Ok(FileListed {
            node: files.node.clone(),
            content: ListContent::Roots {
                roots: files.roots(),
            },
            next_cursor: None,
        });
    };
    if let Some(cursor) = &args.cursor
        && (cursor.is_empty() || cursor.contains(['/', '\\']))
    {
        return Err(bad(
            "cursor is the next_cursor of a page before: one entry's name",
        ));
    }
    let limit = args.limit.unwrap_or(LIST_LIMIT);
    if limit == 0 {
        return Err(bad("limit is at least 1"));
    }
    let mut listing = on_path(files, &raw, |at| Ok(files.list(at)?))?;
    if let Some(cursor) = &args.cursor {
        listing
            .entries
            .retain(|e| e.name.as_str() > cursor.as_str());
    }
    let next_cursor = (listing.entries.len() > limit).then(|| {
        listing.entries.truncate(limit);
        listing.entries[limit - 1].name.clone()
    });
    Ok(FileListed {
        node: files.node.clone(),
        content: ListContent::Folder(listing),
        next_cursor,
    })
}

/// The most text `file_read` gives at once.
const TEXT_LIMIT: usize = 256 * 1024;

/// The most it gives a chat that did not say how many lines it wants: nearly
/// every file a chat reads is shorter (ahjo-38ri0).
const CHAT_TEXT_LIMIT: usize = 32 * 1024;

fn read(files: &Files, args: FileRead) -> Result<FileReadResult, Error> {
    if args.base64 && (args.line.is_some() || args.lines.is_some()) {
        return Err(bad("--line and --lines are for text reads"));
    }
    if args.line == Some(0) || args.lines == Some(0) {
        return Err(bad("--line counts from 1, and --lines is at least 1"));
    }
    on_path(files, &args.path, |at| {
        let (bytes, version) = files.read(at, crate::MAX_BYTES)?;
        let content = if args.base64 {
            ReadContent::Base64 {
                data: STANDARD.encode(&bytes),
            }
        } else {
            let is_short = args.lines.is_none() && ahjo_node_kit::mcp::summary(None);
            text_lines(&bytes, args.line.unwrap_or(1), args.lines, is_short)?
        };
        Ok(FileReadResult {
            node: files.node.clone(),
            path: at.into(),
            size: bytes.len(),
            version,
            content,
        })
    })
}

/// `count` lines of `bytes` from `first` (or the rest), cut at
/// [`TEXT_LIMIT`]; if `is_short`, after the last whole line within
/// [`CHAT_TEXT_LIMIT`], so that the next read goes on where this one stopped.
fn text_lines(
    bytes: &[u8],
    first: usize,
    count: Option<usize>,
    is_short: bool,
) -> Result<ReadContent, Error> {
    let starts: Vec<usize> = std::iter::once(0)
        .chain(
            bytes
                .iter()
                .enumerate()
                .filter(|(_, b)| **b == b'\n')
                .map(|(at, _)| at + 1),
        )
        .filter(|&at| at < bytes.len())
        .collect();
    let total_lines = starts.len();
    if first > total_lines.max(1) {
        return Err(bad(format!(
            "line {first} is past the end: the file has {total_lines} lines"
        )));
    }
    let from = starts.get(first - 1).copied().unwrap_or(bytes.len());
    let last = count.map_or(total_lines, |count| (first - 1 + count).min(total_lines));
    let to = starts.get(last).copied().unwrap_or(bytes.len());
    // For a chat, the last start of a line within its share; where the first
    // line alone is longer, that line and no more.
    let end = if is_short && to > from + CHAT_TEXT_LIMIT {
        let mut later = starts[first..last].iter().copied();
        let fits = later
            .clone()
            .rfind(|&start| start <= from + CHAT_TEXT_LIMIT);
        fits.or_else(|| later.next()).unwrap_or(to)
    } else {
        to
    };
    let end = end.min(from + TEXT_LIMIT);
    let shown = &bytes[from..end];
    let text = match std::str::from_utf8(shown) {
        Ok(text) => text,
        // Cut inside a character at the limit.
        Err(error) if error.error_len().is_none() && shown.len() < to - from => {
            std::str::from_utf8(&shown[..error.valid_up_to()]).unwrap()
        }
        Err(_) => return Err(bad("file is not text; add --base64 to read its bytes")),
    };
    let truncated = text.len() < to - from;
    let lines = if truncated {
        // Whole lines given, and the one cut short.
        starts[first - 1..last]
            .iter()
            .take_while(|&&start| start < from + text.len())
            .count()
    } else {
        // An empty file has no first line.
        (last + 1).saturating_sub(first)
    };
    let shortened = (is_short && truncated).then(|| {
        let next = first + lines;
        let cut = match text.ends_with('\n') {
            true => String::new(),
            false => format!("line {} is cut, and base64 gives it whole; ", next - 1),
        };
        let rest = match next <= total_lines {
            true => format!("go on with line {next} of {total_lines}; "),
            false => String::new(),
        };
        format!(
            "this is not the whole file: {cut}{rest}file_write replaces all of it, so read the \
             rest before you write"
        )
    });
    Ok(ReadContent::Text {
        text: text.into(),
        truncated,
        line: first,
        lines,
        total_lines,
        shortened,
    })
}

fn write(files: &Files, args: FileWrite) -> Result<FileWritten, Error> {
    let new = args.new.unwrap_or_default();
    if [new, args.base.is_some(), args.replace]
        .iter()
        .filter(|given| **given)
        .count()
        > 1
    {
        return Err(bad("give one of --new, --base and --replace"));
    }
    on_path(files, &args.path, |at| {
        let bytes = if args.base64 {
            let bytes = STANDARD
                .decode(&args.text)
                .map_err(|error| bad(error.to_string()))?;
            if bytes.len() > crate::MAX_BYTES as usize {
                return Err(FilesError::TooLarge.into());
            }
            bytes
        } else {
            args.text.into_bytes()
        };
        let version = crate::version(&bytes);
        let written = |unchanged| FileWritten {
            node: files.node.clone(),
            path: at.into(),
            version: version.clone(),
            unchanged,
            size: args.base64.then_some(bytes.len()),
        };
        if !new {
            // What is there now: the same bytes are already written, so a
            // retry of a write whose answer was lost succeeds; other bytes
            // are replaced only from the version read, or on purpose.
            match files.read(at, crate::MAX_BYTES) {
                Ok((now, _)) if now == bytes => return Ok(written(true)),
                Ok((_, now)) if args.base.is_none() && !args.replace => {
                    return Err(base_required(at, &format!("its version is {now}")));
                }
                Err(FilesError::TooLarge) if args.base.is_none() && !args.replace => {
                    return Err(base_required(at, "it is too large to read here"));
                }
                Ok(_) | Err(FilesError::NotFound | FilesError::TooLarge) => {}
                Err(other) => return Err(other.into()),
            }
        }
        guard(files, at)?;
        match (&args.base, args.replace) {
            (Some(base), _) => files
                .save(at, &bytes, Some(base))
                .map_err(|error| changed(files, at, error.into()))?,
            (None, true) => files.save(at, &bytes, None)?,
            // Created, never over a file made since the look above.
            (None, false) => files.create(at, &bytes)?,
        }
        Ok(written(false))
    })
}

fn base_required(at: &str, now: &str) -> Error {
    Error::new(
        BASE_REQUIRED,
        format!(
            "{at} already exists and {now}; to change it, file_read it and pass its version \
             as base (--base), so a change made since is not lost, or pass replace (--replace) \
             to overwrite it whatever it holds"
        ),
    )
}

/// A file changed since the version an agent read, said with what it is
/// now, so the agent knows to read it again.
fn changed(files: &Files, at: &str, error: Error) -> Error {
    if error.code != FILE_CHANGED {
        return error;
    }
    let now = match files.read(at, crate::MAX_BYTES) {
        Ok((_, version)) => format!("it is now version {version}"),
        Err(FilesError::NotFound) => "it is gone now".to_owned(),
        Err(other) => format!("it cannot be read now: {other}"),
    };
    Error::new(
        FILE_CHANGED,
        format!(
            "{at} changed since that version was read, so nothing was done; {now}. Read it \
             again with file_read and decide from what it holds"
        ),
    )
}

/// The current version of the file at `at`, refused as changed unless it is
/// `base`.
fn unchanged_since(files: &Files, at: &str, base: &str) -> Result<String, Error> {
    match files.read(at, crate::MAX_BYTES) {
        Ok((_, version)) if version == base => Ok(version),
        Ok(_) | Err(FilesError::NotFound | FilesError::TooLarge) => {
            Err(changed(files, at, FilesError::Changed.into()))
        }
        Err(FilesError::NotFile) => Err(bad("--base is for a file, not a folder")),
        Err(other) => Err(other.into()),
    }
}

/// Asks the guards ([`crate::guard`]) about a write to `at`, when an
/// agent's call asked for it: the app's own are the user's.
fn guard(files: &Files, at: &str) -> Result<(), Error> {
    if ahjo_node_kit::mcp::transport() == Some(Transport::Mcp) {
        // The guard runs in the destination folder. If it is missing,
        // starting even a working guard would fail with ENOENT.
        match files.roots.place(at) {
            Ok(_) => {}
            Err(FilesError::NotFound) => {
                // Check the intended destination even when only an ancestor exists.
                files.roots.gone(at)?;
                let local = files.roots.local(at);
                let parent = Path::new(local.as_ref()).parent().ok_or(FilesError::Root)?;
                let create = if ahjo_node_kit::mcp::through_connectors() {
                    "file_create_folder"
                } else {
                    "ahjo file create-folder"
                };
                return Err(Error::new(
                    NOT_FOUND,
                    format!(
                        "Missing parent folder {}; use {create} for each missing folder, starting at the top",
                        parent.display()
                    ),
                ));
            }
            Err(error) => return Err(error.into()),
        }
        files.guards.check(Path::new(at))
    } else {
        Ok(())
    }
}

fn locate(files: &Files, args: FileSearchPaths) -> Result<Matches, Error> {
    let beside = args.beside.unwrap_or_default();
    if let Some(under) = args.under {
        if args.near.is_some() || beside {
            return Err(bad("--under cannot be combined with --near or --beside"));
        }
        return on_path(files, &under, |at| Ok(files.find(at, &args.query)?));
    }
    let near = args
        .near
        .as_deref()
        .map(|raw| path(files, raw))
        .transpose()?;
    Ok(files.locate(&args.query, near.as_deref(), beside))
}

/// Copy and resume wait for progress to settle and report a failure with its id.
async fn wait(files: &Files, id: String) -> Result<FileTransferResult, Error> {
    let mut watch = crate::bridge::watch(files, &id).ok_or(FilesError::NotFound)?;
    let _ = tokio::time::timeout(Duration::from_secs(60), async {
        while watch.borrow_and_update().state == "running" {
            if watch.changed().await.is_err() {
                break;
            }
        }
    })
    .await;
    let result = transfer(files, id)?;
    if let Some(error) = &result.transfer.error {
        let id = &result.id;
        return Err(Error::new(
            "copy_failed",
            format!("{error} (transfer {id}: file resume {id} goes on from here)"),
        ));
    }
    Ok(result)
}

fn transfer(files: &Files, id: String) -> Result<FileTransferResult, Error> {
    let progress = files.transfer(&id).ok_or(FilesError::NotFound)?;
    Ok(FileTransferResult {
        node: files.node.clone(),
        id,
        to_node: files.node.clone(),
        transfer: progress,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The parts of a read: its text, whether it stops short, the lines it
    /// gives and what it says of the rest.
    fn read(
        text: &str,
        first: usize,
        count: Option<usize>,
        is_short: bool,
    ) -> (String, bool, usize, Option<String>) {
        match text_lines(text.as_bytes(), first, count, is_short).unwrap() {
            ReadContent::Text {
                text,
                truncated,
                lines,
                shortened,
                ..
            } => (text, truncated, lines, shortened),
            ReadContent::Base64 { .. } => unreachable!("text was read"),
        }
    }

    /// A chat reads a long file a part at a time, each of whole lines and each
    /// saying where the next goes on: together they are the file (ahjo-38ri0).
    #[test]
    fn a_chat_reads_a_long_file_in_parts_that_make_it_whole() {
        let file: String = (1..=5_000).map(|n| format!("line {n} – said\n")).collect();
        let (mut whole, mut next, mut parts) = (String::new(), 1, 0);
        loop {
            let (text, truncated, lines, shortened) = read(&file, next, None, true);
            assert!(text.len() <= CHAT_TEXT_LIMIT && text.ends_with('\n'));
            whole += &text;
            (next, parts) = (next + lines, parts + 1);
            if !truncated {
                assert_eq!(shortened, None);
                break;
            }
            let said = shortened.unwrap();
            assert!(said.contains(&format!("go on with line {next}")), "{said}");
        }
        assert_eq!(whole, file);
        assert_eq!(parts, file.len().div_ceil(CHAT_TEXT_LIMIT));
    }

    #[test]
    fn only_a_chat_that_named_no_lines_is_given_less() {
        let file = "a line of a file\n".repeat(5_000);
        assert_eq!(
            read(&file, 1, None, false),
            (file.clone(), false, 5_000, None)
        );
        let short = "one\ntwo\n";
        assert_eq!(read(short, 1, None, true), (short.into(), false, 2, None));
        // A share that ends where the file does leaves nothing.
        let exact = format!("{}\n", "x".repeat(CHAT_TEXT_LIMIT / 2 - 1)).repeat(2);
        assert_eq!(read(&exact, 1, None, true), (exact.clone(), false, 2, None));
        assert_eq!(read("", 1, None, true), (String::new(), false, 0, None));
    }

    /// A line longer than a chat's share is given alone, and one longer than
    /// anyone gets is said to be cut.
    #[test]
    fn a_long_line_does_not_bring_the_rest_with_it() {
        let after = "end\n".repeat(40_000);
        let long = format!("{}\n", "x".repeat(CHAT_TEXT_LIMIT + 1_000));
        let (text, truncated, lines, said) = read(&format!("{long}{after}"), 1, None, true);
        assert_eq!((text, truncated, lines), (long, true, 1));
        assert!(said.unwrap().contains("go on with line 2 of 40001"));

        let longest = "x".repeat(TEXT_LIMIT + 10);
        let (text, _, lines, said) = read(&format!("{longest}\n{after}"), 1, None, true);
        assert_eq!((text.len(), lines), (TEXT_LIMIT, 1));
        let said = said.unwrap();
        assert!(
            said.contains("line 1 is cut") && said.contains("line 2 of"),
            "{said}"
        );
        let (_, truncated, _, said) = read(&longest, 1, None, true);
        let said = said.unwrap();
        assert!(
            truncated && said.contains("line 1 is cut") && !said.contains("go on"),
            "{said}"
        );
    }
}
