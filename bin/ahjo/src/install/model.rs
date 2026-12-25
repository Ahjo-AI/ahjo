//! What Ahjo Brain searches by meaning with: the folder `brain-model` that
//! a release carries beside its `brain` (`scripts/brain-model` fills it).
//! It goes to `<data home>/ahjo/brain-model`, one for every brain of the
//! machine, where Brain's server looks for it.
//!
//! Each file has a record of its own ([`Record`]), so an upgrade swaps it
//! as it does a program, and what the user put there stays. A machine that
//! only uses a brain served elsewhere gets none.

use std::path::{Path, PathBuf};

use ahjo_core::Error;
use ahjo_node_kit::product::BRAIN;

use super::io;
use super::placed::{Offered, Record, Removed};
use super::product::{data_home, folder};

/// The folder's name, in a release and in the data folder.
pub(super) const FOLDER: &str = "brain-model";

/// The files in it: the model, its words, the library that runs it, and
/// their licences.
pub(super) const FILES: &[&str] = &[
    "model.onnx",
    "tokenizer.json",
    "libonnxruntime.so",
    "model-LICENSE",
    "onnxruntime-LICENSE",
    "onnxruntime-ThirdPartyNotices.txt",
];

/// One file of it to put in place.
pub(super) struct File {
    pub from: PathBuf,
    pub to: PathBuf,
    pub record: Record,
}

/// Where install puts it: where it already did, whatever `XDG_DATA_HOME`
/// says by now, or the data folder.
fn installed() -> Result<PathBuf, Error> {
    let there = (records()?.iter())
        .filter_map(Record::file)
        .find_map(|file| Some(file.parent()?.to_owned()));
    match there {
        Some(folder) => Ok(folder),
        None => Ok(data_home()?.join("ahjo").join(FOLDER)),
    }
}

/// The `XDG_DATA_HOME` with which a server finds it there.
pub(super) fn found_from() -> Result<PathBuf, Error> {
    let folder = installed()?;
    let home = folder.parent().and_then(Path::parent);
    Ok(home.unwrap_or(&folder).to_owned())
}

/// The records of its files, whether or not they are there.
fn records() -> Result<Vec<Record>, Error> {
    let dir = folder(BRAIN)?.join("installed-model");
    Ok((FILES
        .iter()
        .map(|name| Record(dir.join(format!("{name}.json")))))
    .collect())
}

/// The files beside the `program` of a build, and where each goes. None
/// for a build that carries no model, such as one from a checkout; a model
/// that lacks a file is refused.
pub(super) fn beside(program: &Path) -> Result<Vec<File>, Error> {
    let from = program.with_file_name(FOLDER);
    if !from.is_dir() {
        return Ok(Vec::new());
    }
    let to = installed()?;
    let mut files = Vec::new();
    for (name, record) in FILES.iter().zip(records()?) {
        let from = from.join(name);
        if !from.is_file() {
            return Err(Error::new(
                "no_model",
                format!(
                    "{} is missing, which Ahjo Brain searches by meaning with; nothing was changed",
                    from.display()
                ),
            ));
        }
        let to = to.join(name);
        files.push(File { from, to, record });
    }
    Ok(files)
}

/// The files in place, by name, for the machines that follow this one: all
/// of them, or none when one is missing or the user's own.
pub(super) fn in_place() -> Vec<(String, PathBuf)> {
    let whole = |records: Vec<Record>| {
        (FILES.iter().zip(records))
            .map(|(name, record)| {
                let file = record.file().filter(|file| record.is_ours(file))?;
                Some(((*name).to_owned(), file))
            })
            .collect::<Option<Vec<_>>>()
    };
    records().ok().and_then(whole).unwrap_or_default()
}

/// Where the model goes, for a build of the node this machine follows.
#[derive(Default)]
pub(super) struct Wanted {
    /// Each file by name; none where no brain is served.
    pub files: Vec<(&'static str, PathBuf)>,
    /// One there that is not install's to replace, and why: since a model
    /// is replaced whole, all of it stays.
    pub own: Option<(PathBuf, &'static str)>,
}

pub(super) fn wanted() -> Result<Wanted, Error> {
    let to = installed()?;
    let files: Vec<_> = (FILES.iter().map(|name| (*name, to.join(name)))).collect();
    let own = (files.iter().zip(records()?))
        .find(|((_, to), record)| !record.may_replace(to))
        .map(|((_, to), record)| (to.clone(), record.why_left(to)));
    Ok(Wanted { files, own })
}

/// Puts `files` in place, and says so. Whether any changed.
pub(super) fn put(
    files: &[File],
    did: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Result<bool, Error> {
    let mut changed = false;
    for file in files {
        match file.record.offer(&file.from, &file.to)? {
            Offered::Same => {}
            Offered::Put(_) => changed = true,
            Offered::Left(why) => notes.push(why),
        }
    }
    let to = installed()?;
    if changed {
        did.push(format!(
            "put what it searches by meaning with in {}",
            to.display()
        ));
    } else if files.is_empty() && !to.is_dir() {
        notes.push(format!(
            "This build carries no {FOLDER} folder, so the brain is searched by its words alone. \
             install.sh brain of a release brings it; in a checkout, scripts/brain-model {} \
             fetches it.",
            to.display()
        ));
    }
    Ok(changed)
}

/// Removes what install put there, and the folders that leaves empty.
/// Answers what to say.
pub(super) fn remove() -> Result<Vec<String>, Error> {
    // Before the records go, which say where it is.
    let to = installed()?;
    let mut said = Vec::new();
    let mut gone = false;
    for record in records()? {
        match record.remove()? {
            Some(Removed::Gone(_)) => gone = true,
            Some(changed) => said.push(changed.said()),
            None => {}
        }
    }
    for dir in [&to, &folder(BRAIN)?.join("installed-model")] {
        // Not empty, or a link: something of the user's is there.
        match std::fs::remove_dir(dir) {
            Err(e)
                if !matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound
                        | std::io::ErrorKind::DirectoryNotEmpty
                        | std::io::ErrorKind::NotADirectory
                ) =>
            {
                return Err(io("removing", dir, e));
            }
            _ => {}
        }
    }
    if gone {
        said.insert(
            0,
            format!("removed what it searched with in {}", to.display()),
        );
    }
    Ok(said)
}
