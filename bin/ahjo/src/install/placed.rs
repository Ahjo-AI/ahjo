//! What `ahjo install` put in place, told from what the user has there: a
//! record beside the settings names each file and the SHA-256 of its bytes,
//! so one the user put there, or changed since, is never replaced or
//! removed.
//!
//! Each product has a record for its program and one for its app, in its
//! folder. `ahjo` itself has one for the whole machine, and only where no
//! node runs: a node's unit names the `ahjo` it runs, and `ahjo install`
//! owns that one.

use std::path::{Path, PathBuf};

use ahjo_core::Error;
use ahjo_node_kit::product::{PRODUCTS, Product};
use serde_json::{Value, json};

use super::product::folder;
use super::{Identity, Unit, io, place, same_bytes, write_text};

/// The record of one file install put in place.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Record(pub PathBuf);

impl Record {
    /// Of the product's program.
    pub fn program(product: Product) -> Result<Record, Error> {
        Ok(Record(folder(product)?.join("installed.json")))
    }

    /// Of the product's app.
    pub fn app(product: Product) -> Result<Record, Error> {
        Ok(Record(folder(product)?.join("installed-app.json")))
    }

    /// Of `ahjo` itself, on a machine without a node.
    pub fn ahjo() -> Result<Record, Error> {
        let dir = Identity::config_dir().map_err(|e| Error::new("no_home", format!("{e:#}")))?;
        Ok(Record(dir.join("installed-ahjo.json")))
    }

    fn read(&self) -> Option<Value> {
        serde_json::from_str(&std::fs::read_to_string(&self.0).ok()?).ok()
    }

    /// The file install put in place, whatever is there now.
    pub fn file(&self) -> Option<PathBuf> {
        Some(self.read()?["program"].as_str()?.into())
    }

    /// Whether `file` is still what install put there: the record names it
    /// and its bytes are the ones recorded, or the ones about to be put
    /// there when that was cut short.
    pub fn is_ours(&self, file: &Path) -> bool {
        let Some(record) = self.read() else {
            return false;
        };
        let now = sha256(file);
        let is = |key: &str| now.is_some() && record[key].as_str() == now.as_deref();
        record["program"].as_str().map(Path::new) == Some(file) && (is("sha256") || is("next"))
    }

    /// Whether install may put a file at `file`: nothing is there, or its
    /// own.
    pub fn may_replace(&self, file: &Path) -> bool {
        std::fs::symlink_metadata(file).is_err() || self.is_ours(file)
    }

    /// Why install may not replace `file`.
    pub fn why_left(&self, file: &Path) -> &'static str {
        match self.file().as_deref() == Some(file) {
            true => "it changed since ahjo install put it there",
            false => "ahjo install did not put it there",
        }
    }

    /// Records that `from` is about to be put in `file`'s place, so that one
    /// cut off before [`Record::keep`] is known as install's own, whichever
    /// is there.
    pub fn expect(&self, file: &Path, from: &Path) -> Result<(), Error> {
        let next = sha256(from);
        let now = sha256(file).or_else(|| next.clone());
        self.write(json!({ "program": file, "sha256": now, "next": next }))
    }

    /// Records that install, or an upgrade, put `file` in place with the
    /// bytes it has now.
    pub fn keep(&self, file: &Path) -> Result<(), Error> {
        self.write(json!({ "program": file, "sha256": sha256(file) }))
    }

    fn write(&self, record: Value) -> Result<(), Error> {
        write_text(&self.0, &format!("{record:#}\n"))
    }

    /// Puts `from` at `to` and records it.
    pub fn put(&self, from: &Path, to: &Path) -> Result<(), Error> {
        self.expect(to, from)?;
        place(from, to)?;
        self.keep(to)
    }

    /// As [`Record::put`], where `to` differs and is install's to replace,
    /// and says so; one of the user's own is left, and that is said. One
    /// with the same bytes that install did not put there is the user's
    /// too: it gets no record, so no upgrade or uninstall touches it.
    pub fn offer(&self, from: &Path, to: &Path) -> Result<Offered, Error> {
        if same_bytes(from, to) {
            return Ok(Offered::Same);
        }
        if !self.may_replace(to) {
            return Ok(Offered::Left(format!(
                "Left {}: {}. The new one is {}.",
                to.display(),
                self.why_left(to),
                from.display()
            )));
        }
        self.put(from, to)?;
        Ok(Offered::Put(format!(
            "put {} at {}",
            from.display(),
            to.display()
        )))
    }

    /// Removes the file and its record, unless it changed since it was put
    /// there: then only the record goes. Says which; none when there was
    /// no record, or no file.
    pub fn remove(&self) -> Result<Option<Removed>, Error> {
        let Some(file) = self.file() else {
            return Ok(None);
        };
        let removed = if self.is_ours(&file) {
            std::fs::remove_file(&file).map_err(|e| io("removing", &file, e))?;
            Some(Removed::Gone(file))
        } else {
            file.exists().then_some(Removed::Changed(file))
        };
        self.forget()?;
        Ok(removed)
    }

    /// The record as it stands, for [`Record::restore`].
    pub fn text(&self) -> Option<String> {
        std::fs::read_to_string(&self.0).ok()
    }

    /// Puts back the record [`Record::text`] answered, or that there was
    /// none.
    pub fn restore(&self, before: Option<&str>) -> Result<(), Error> {
        match before {
            Some(text) => write_text(&self.0, text),
            None => self.forget(),
        }
    }

    /// Takes the record away; the file stays.
    pub fn forget(&self) -> Result<(), Error> {
        match std::fs::remove_file(&self.0) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(io("removing", &self.0, e)),
            _ => Ok(()),
        }
    }
}

/// What came of [`Record::offer`].
pub(super) enum Offered {
    Same,
    /// What was done.
    Put(String),
    /// Why it was not.
    Left(String),
}

/// What came of [`Record::remove`].
pub(super) enum Removed {
    Gone(PathBuf),
    /// It changed since install put it there, and stays.
    Changed(PathBuf),
}

impl Removed {
    pub fn said(&self) -> String {
        match self {
            Removed::Gone(file) => format!("removed {}", file.display()),
            Removed::Changed(file) => format!(
                "left {}: it changed since ahjo install put it there",
                file.display()
            ),
        }
    }
}

/// Where a product's install or upgrade puts `ahjo`: where install already
/// put one that is still there, or beside `program`. There is one for the
/// machine, whatever folders the products are in; one that changed since
/// is named, and left, rather than another put elsewhere.
pub(super) fn ahjo_for(program: &Path) -> Result<(Record, PathBuf), Error> {
    let record = Record::ahjo()?;
    let to = (record.file())
        .filter(|file| file.exists())
        .unwrap_or_else(|| program.with_file_name("ahjo"));
    Ok((record, to))
}

/// The product's app, beside its program.
pub(super) fn app_beside(product: Product, program: &Path) -> PathBuf {
    program.with_file_name(product.app)
}

/// Whether a node is installed here: some unit in `units` runs
/// `ahjo serve`.
pub(super) fn has_node(units: &Path) -> bool {
    !nodes(units).is_empty()
}

/// Whether `a` and `b` are one file, also through a linked folder.
pub(super) fn same_file(a: &Path, b: &Path) -> bool {
    let real = |path: &Path| std::fs::canonicalize(path).ok();
    a == b || real(a).is_some_and(|a| real(b) == Some(a))
}

/// Whether a node here may run `file`.
pub(super) fn a_node_runs(units: &Path, file: &Path) -> bool {
    (nodes(units).iter()).any(|binary| (binary.as_deref()).is_none_or(|it| same_file(it, file)))
}

/// Whether an `ahjo` install put in place for the products is there beside
/// the one a node here runs, as when the node came later in another folder.
pub(super) fn ahjo_beside_a_node(units: &Path) -> Result<bool, Error> {
    let there = Record::ahjo()?.file().filter(|file| file.exists());
    Ok(there.is_some_and(|file| !a_node_runs(units, &file)))
}

/// The version of the `ahjo` a node here runs, when it is older than this
/// build's.
pub(super) fn older_ahjo(units: &Path) -> Option<String> {
    (nodes(units).into_iter().flatten())
        .filter_map(|binary| super::version_of(&binary).ok())
        .find(|version| {
            let order = ahjo_core::versions::compare(version, ahjo_node_kit::VERSION);
            order == Some(std::cmp::Ordering::Less)
        })
}

/// The `ahjo` each node's unit in `units` runs; none for a unit too old to
/// say.
fn nodes(units: &Path) -> Vec<Option<PathBuf>> {
    let Ok(entries) = std::fs::read_dir(units) else {
        return Vec::new();
    };
    (entries.flatten().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|end| end == "service"))
        .filter_map(|path| {
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            match Unit::parse(&text, &path) {
                Ok(unit) => (unit.binary.file_name()? == "ahjo").then_some(Some(unit.binary)),
                Err(error) => {
                    (error.code == "unit_kills_sessions" && text.contains("/ahjo")).then_some(None)
                }
            }
        })
        .collect()
}

/// Whether an instance of any product is set up here.
pub(super) fn has_product() -> bool {
    (PRODUCTS.iter()).any(|product| folder(*product).is_ok_and(|dir| has_instance(&dir)))
}

fn has_instance(folder: &Path) -> bool {
    super::product::files(folder).is_ok_and(|files| !files.is_empty())
}

fn sha256(path: &Path) -> Option<String> {
    super::release::sha256(path).ok()
}
