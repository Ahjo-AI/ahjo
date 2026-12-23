//! The one way a reader takes what is in a file. A repository can hold a
//! link to a device or a named pipe where a settings file is looked for, and
//! reading one would never end; opening its folder on the page is enough to
//! get there. So only a regular file is opened, links followed, and no more
//! than [`MOST`] is taken from it.

use std::io::{Error, ErrorKind, Read, Result};
use std::path::Path;

/// The most a reader takes from one file, far above any that shapes an
/// agent: the largest in use, Claude's `~/.claude.json`, is about 1 MB.
pub const MOST: u64 = 16 * 1024 * 1024;

/// The bytes of the file `path` leads to. One that is refused says why.
pub fn bytes(path: &Path) -> Result<Vec<u8>> {
    let refused = |why: &str| Error::new(ErrorKind::InvalidInput, why);
    if !std::fs::metadata(path)?.is_file() {
        return Err(refused("it is no regular file"));
    }
    let mut out = vec![];
    let file = std::fs::File::open(path)?;
    // Counted while it is read: a file can grow, and one under /proc says
    // that it is empty.
    file.take(MOST + 1).read_to_end(&mut out)?;
    if out.len() as u64 > MOST {
        return Err(refused("it is larger than 16 MB"));
    }
    Ok(out)
}

/// The same as text, which has to be UTF-8.
pub fn text(path: &Path) -> Result<String> {
    String::from_utf8(bytes(path)?).map_err(|e| Error::new(ErrorKind::InvalidData, e.utf8_error()))
}
