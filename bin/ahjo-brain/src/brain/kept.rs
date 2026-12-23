//! What this machine keeps of a brain: what its pages are called and how they
//! link, where the sky had them, and the text of each page that was shown.
//! All of it is read again from the brain's home, so a file that does not
//! read is only left out.

use std::path::{Path, PathBuf};

use ahjo_app_kit::Error;
use ahjo_brain_contract::pages::{PageMark, SyncedPage};
use serde::{Deserialize, Serialize};

use super::{Home, Pages, Shown};
use crate::sky::Placement;

const PAGES: &str = "read.json";
const SHOWN: &str = "shown";
/// Bumped when [`Kept`] changes shape, so an old file is read as none.
const VERSION: u32 = 1;

#[derive(Deserialize)]
pub struct Kept {
    version: u32,
    pub home: Home,
    pub inbox: Option<String>,
    pub mark: PageMark,
    pub placement: Placement,
    pub pages: Vec<SyncedPage>,
}

/// [`Kept`], as it is written.
#[derive(Serialize)]
struct Keeping<'a> {
    version: u32,
    home: &'a Home,
    inbox: &'a Option<String>,
    mark: &'a PageMark,
    placement: &'a Placement,
    pages: &'a [SyncedPage],
}

/// The folder in the app's `cache` for the brain this machine uses, or for
/// the one served at `url`.
pub fn folder(cache: &Path, url: Option<&str>) -> PathBuf {
    match url {
        Some(url) => {
            let place = url.split_once("://").map_or(url, |(_, place)| place);
            cache.join("from").join(plain(place))
        }
        None => cache.to_owned(),
    }
}

/// `name` as a file's name: what a path has and a file name may not is
/// written as its code, so that no two names are one.
fn plain(name: &str) -> String {
    let mut plain = String::with_capacity(name.len());
    for c in name.chars() {
        match c {
            '%' | '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => {
                plain.push_str(&format!("%{:02X}", u32::from(c)));
            }
            c => plain.push(c),
        }
    }
    plain
}

pub fn read(folder: &Path) -> Option<Kept> {
    let file = folder.join(PAGES);
    let text = match std::fs::read(&file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            log::warn!("{} does not read: {e}", file.display());
            return None;
        }
    };
    (serde_json::from_slice::<Kept>(&text))
        .map_err(|e| log::warn!("{} does not read: {e}", file.display()))
        .ok()
        .filter(|kept| kept.version == VERSION)
}

pub fn write(
    folder: &Path,
    home: &Home,
    pages: &Pages,
    placement: &Placement,
) -> Result<(), Error> {
    let kept = Keeping {
        version: VERSION,
        home,
        inbox: &pages.inbox,
        mark: &pages.mark,
        placement,
        pages: &pages.all,
    };
    whole(&folder.join(PAGES), &kept)?;
    clear_before(folder);
    Ok(())
}

/// Removes what the app kept when it read the brain's files itself: its scan,
/// and its copy of another machine's pages.
fn clear_before(folder: &Path) {
    for file in ["brain.json", "manifest.json"] {
        let _ = std::fs::remove_file(folder.join(file));
    }
    let _ = std::fs::remove_dir_all(folder.join("pages"));
}

fn page_file(folder: &Path, path: &str) -> PathBuf {
    folder.join(SHOWN).join(format!("{}.json", plain(path)))
}

pub fn page(folder: &Path, path: &str) -> Option<Shown> {
    let text = std::fs::read(page_file(folder, path)).ok()?;
    serde_json::from_slice(&text).ok()
}

pub fn keep_page(folder: &Path, page: &Shown) -> Result<(), Error> {
    whole(&page_file(folder, &page.path), page)
}

/// Removes the pages at `gone`, which the brain no longer has.
pub fn forget(folder: &Path, gone: &[String]) {
    for path in gone {
        let _ = std::fs::remove_file(page_file(folder, path));
    }
}

/// Removes every page's text.
pub fn forget_all(folder: &Path) {
    let _ = std::fs::remove_dir_all(folder.join(SHOWN));
}

/// Writes beside and renames, so a crash never leaves half a file, and two
/// writers never share one.
fn whole(file: &Path, value: &impl Serialize) -> Result<(), Error> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);

    let fail = |e: std::io::Error| Error::new("not_kept", format!("{}: {e}", file.display()));
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder).map_err(fail)?;
    }
    let one = NEXT.fetch_add(1, Ordering::Relaxed);
    let part = file.with_extension(format!("{}-{one}.part", std::process::id()));
    let text = serde_json::to_vec(value).map_err(|e| fail(e.into()))?;
    std::fs::write(&part, text).map_err(fail)?;
    std::fs::rename(&part, file).map_err(fail)
}
