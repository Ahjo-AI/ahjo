//! Bounded searches under one folder. Links to folders are never
//! traversed; a link to a file under the roots is found as the file is.
use super::{error::FilesError, roots::Roots};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

const CANDIDATES: usize = 500;
const RESULTS: usize = 50;
/// Lines found inside files answered at most: a search across a
/// repository is read through, not picked from.
const LINES: usize = 200;
const FILE_LIMIT: u64 = 1024 * 1024;
const VISIT_LIMIT: usize = 100_000;

pub use ahjo_files_contract::Match;
pub use ahjo_files_contract::Matches;

/// Files and folders under `path` whose path from it holds `query`, those
/// whose name holds it first.
pub fn search(roots: &Roots, path: &str, query: &str) -> Result<Matches, FilesError> {
    let root = roots.existing(path)?;
    if !root.is_dir() {
        return Err(FilesError::NotFolder);
    }
    let needle = query.trim().to_lowercase();
    let (mut found, mut truncated) = if needle.is_empty() {
        (Vec::new(), false)
    } else {
        walk(roots, &root, &needle)?
    };
    found.sort_by(|a, b| {
        let a_name = a.name.to_lowercase().contains(&needle);
        let b_name = b.name.to_lowercase().contains(&needle);
        b_name
            .cmp(&a_name)
            .then(a.path.len().cmp(&b.path.len()))
            .then(a.path.cmp(&b.path))
    });
    if found.len() > RESULTS {
        found.truncate(RESULTS);
        truncated = true;
    }
    Ok(Matches {
        matches: found,
        truncated,
    })
}

/// Where a text search stopped: after this line of the file at this path
/// from the searched folder, or after the whole file. As a cursor it reads
/// `<line>:<path>`, `*` for the whole file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct After {
    pub path: PathBuf,
    pub line: Option<usize>,
}

impl After {
    /// The cursor a search gave, or none when `cursor` is not one.
    pub fn parse(cursor: &str) -> Option<After> {
        let (line, path) = cursor.split_once(':')?;
        let line = match line {
            "*" => None,
            digits => Some(digits.parse().ok()?),
        };
        let path = PathBuf::from(path);
        (path.is_relative() && !path.as_os_str().is_empty()).then_some(After { path, line })
    }

    pub fn cursor(&self) -> String {
        let line = self.line.map_or("*".to_owned(), |line| line.to_string());
        format!("{line}:{}", self.path.to_string_lossy())
    }
}

/// The lines under `path` holding `query`, in path order: a folder's
/// entries by name, each folder's files where its name falls. At most
/// [`LINES`]; when more may follow, where to go on from. With `after`, only
/// what follows it.
pub fn search_text(
    roots: &Roots,
    path: &str,
    query: &str,
    after: Option<&After>,
) -> Result<(Matches, Option<After>), FilesError> {
    let root = roots.existing(path)?;
    if !root.is_dir() {
        return Err(FilesError::NotFolder);
    }
    let needle = query.trim().to_lowercase();
    let mut found: Vec<Match> = Vec::new();
    if needle.is_empty() {
        return Ok((
            Matches {
                matches: found,
                truncated: false,
            },
            None,
        ));
    }
    let mounts = mount_points();
    let mut visited = 0;
    let mut done: Option<PathBuf> = None;
    // Popped smallest first: a folder's entries go on in name order, and a
    // folder's own come before the next entry's.
    // A failure to read the chosen folder is an error, not an empty result.
    let mut pending = sorted(fs::read_dir(&root)?);
    while let Some(entry) = pending.pop() {
        let path = entry.path();
        let relative = path.strip_prefix(&root).unwrap_or(&path).to_path_buf();
        // Whatever lies wholly before the cursor was given already.
        if let Some(after) = after
            && relative < after.path
            && !after.path.starts_with(&relative)
        {
            continue;
        }
        visited += 1;
        if visited > VISIT_LIMIT {
            let next = done.map(|path| After { path, line: None });
            return Ok((
                Matches {
                    matches: found,
                    truncated: true,
                },
                next,
            ));
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            let name = entry.file_name();
            if !skipped(&name.to_string_lossy())
                && !mounts.contains(&path)
                && let Ok(inside) = fs::read_dir(&path)
            {
                pending.extend(sorted(inside));
            }
            continue;
        }
        let from = match after {
            Some(after) if after.path == relative => match after.line {
                Some(line) => line,
                None => continue,
            },
            _ => 0,
        };
        let file = if kind.is_symlink() {
            linked_file(roots, &path)
        } else {
            kind.is_file().then(|| path.clone())
        };
        for (line, text) in file
            .and_then(|file| text_of(roots, &file))
            .iter()
            .flat_map(|text| text.lines().enumerate())
            .map(|(index, text)| (index + 1, text))
            .filter(|(line, text)| *line > from && text.to_lowercase().contains(&needle))
        {
            if found.len() == LINES {
                let last = found.last().expect("LINES matches");
                let next = After {
                    path: Path::new(&last.path)
                        .strip_prefix(&root)
                        .unwrap_or(Path::new(&last.path))
                        .to_path_buf(),
                    line: last.line,
                };
                return Ok((
                    Matches {
                        matches: found,
                        truncated: true,
                    },
                    Some(next),
                ));
            }
            let (Some(path_text), Some(name)) =
                (path.to_str(), path.file_name().and_then(|n| n.to_str()))
            else {
                break;
            };
            found.push(Match {
                path: path_text.into(),
                name: name.into(),
                line: Some(line),
                text: Some(text.chars().take(500).collect()),
            });
        }
        done = Some(relative);
    }
    Ok((
        Matches {
            matches: found,
            truncated: false,
        },
        None,
    ))
}

/// A folder's entries, largest name first, to be popped smallest first.
fn sorted(entries: fs::ReadDir) -> Vec<fs::DirEntry> {
    let mut entries: Vec<_> = entries.flatten().take(VISIT_LIMIT + 1).collect();
    entries.sort_by_key(|e| std::cmp::Reverse(e.file_name()));
    entries
}

/// A file's text, when it is text and small enough to search.
fn text_of(roots: &Roots, file: &Path) -> Option<String> {
    let opened = roots.open_file(file, None).ok()?;
    if opened.metadata().ok()?.len() > FILE_LIMIT {
        return None;
    }
    read_text(opened).filter(|text| !text.contains('\0'))
}

/// What a query that is a path names: the file itself; or, for a folder or
/// a path still being typed, the files there whose names go on from it.
/// None when the query is not a path, or names nothing under the roots.
pub fn named(roots: &Roots, home: Option<&Path>, query: &str) -> Option<Matches> {
    let query = roots.local(query.trim());
    let typed = Path::new(&*query);
    let path = match (typed.strip_prefix("~"), home) {
        (Ok(rest), Some(home)) => home.join(rest),
        _ if typed.is_absolute() => typed.to_path_buf(),
        _ => return None,
    };
    let hit = |path: &Path| {
        Some(Match {
            path: path.to_str()?.to_owned(),
            name: path.file_name()?.to_str()?.to_owned(),
            line: None,
            text: None,
        })
    };
    let whole = path.to_str().and_then(|p| roots.existing(p).ok());
    if let Some(file) = whole.as_ref().filter(|p| p.is_file()) {
        return Some(Matches {
            matches: vec![hit(file)?],
            truncated: false,
        });
    }
    // A folder offers its files; a path that stops mid-name offers the
    // files of its folder that the name so far is part of.
    let (folder, start) = match whole {
        Some(folder) => (folder, String::new()),
        None => (
            roots.existing(path.parent()?.to_str()?).ok()?,
            path.file_name()?.to_str()?.to_lowercase(),
        ),
    };
    // A link is followed only once its name is wanted.
    let mut names: Vec<String> = fs::read_dir(&folder)
        .ok()?
        .flatten()
        .filter_map(|e| Some((e.file_name().to_str()?.to_owned(), e)))
        .filter(|(name, _)| name.to_lowercase().contains(&start))
        .filter(|(_, e)| {
            e.file_type().is_ok_and(|kind| {
                kind.is_file() || kind.is_symlink() && linked_file(roots, &e.path()).is_some()
            })
        })
        .map(|(name, _)| name)
        .collect();
    if names.is_empty() {
        return None;
    }
    names.sort_by_key(|name| {
        (
            !name.to_lowercase().starts_with(&start),
            name.to_lowercase(),
        )
    });
    let truncated = names.len() > RESULTS;
    names.truncate(RESULTS);
    Some(Matches {
        matches: names
            .iter()
            .filter_map(|name| hit(&folder.join(name)))
            .collect(),
        truncated,
    })
}

fn walk(roots: &Roots, root: &Path, needle: &str) -> Result<(Vec<Match>, bool), FilesError> {
    let mounts = mount_points();
    let mut found = Vec::new();
    let mut visited = 0;
    // A failure to read the chosen folder is an error, not an empty result.
    // Inaccessible descendants are still skipped so other matches survive.
    let mut pending = vec![(root.to_path_buf(), Some(fs::read_dir(root)?))];
    while let Some((dir, opened)) = pending.pop() {
        let entries = match opened {
            Some(entries) => entries,
            None => match fs::read_dir(dir) {
                Ok(entries) => entries,
                Err(_) => continue,
            },
        };
        let mut entries: Vec<_> = entries.flatten().take(VISIT_LIMIT + 1).collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries.into_iter().rev() {
            visited += 1;
            if found.len() >= CANDIDATES || visited > VISIT_LIMIT {
                return Ok((found, true));
            }
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if kind.is_dir() {
                if !skipped(&name) && !mounts.contains(&path) {
                    pending.push((path, None));
                }
            } else if kind.is_file() {
                collect(root, path, needle, roots, false, &mut found);
            } else if kind.is_symlink() {
                collect(root, path, needle, roots, true, &mut found);
            }
        }
    }
    Ok((found, false))
}

/// The file under the roots `link` leads to, as the tree opens it: what
/// is read in its place, so a link changed after the look is not followed.
pub(super) fn linked_file(roots: &Roots, link: &Path) -> Option<PathBuf> {
    fs::canonicalize(link)
        .ok()
        .filter(|target| roots.contains(target) && target.is_file())
}

/// A folder a walk never enters: hidden, or what a build generates.
pub(super) fn skipped(name: &str) -> bool {
    name.starts_with('.')
        || matches!(
            name,
            "node_modules" | "dist" | "build" | "target" | "vendor" | "__pycache__"
        )
}

/// Linux exposes bind mounts as well as separate filesystems here. Search never
/// enters one beneath its chosen root, as CHROTE's find does.
pub(super) fn mount_points() -> Vec<PathBuf> {
    let Ok(table) = fs::read_to_string("/proc/self/mountinfo") else {
        return Vec::new();
    };
    table
        .lines()
        .filter_map(|line| line.split_whitespace().nth(4))
        .map(|path| {
            PathBuf::from(
                path.replace("\\040", " ")
                    .replace("\\011", "\t")
                    .replace("\\012", "\n")
                    .replace("\\134", "\\"),
            )
        })
        .collect()
}

fn collect(
    root: &Path,
    path: PathBuf,
    needle: &str,
    roots: &Roots,
    // Whether `path` is a link: followed only when its name matches, and
    // only to a file under the roots.
    is_link: bool,
    found: &mut Vec<Match>,
) {
    let (Some(path_text), Some(name)) = (path.to_str(), path.file_name().and_then(|n| n.to_str()))
    else {
        return;
    };
    let name = name.to_owned();
    let relative = path
        .strip_prefix(root)
        .unwrap_or(&path)
        .to_string_lossy()
        .replace('\\', "/");
    if relative.to_lowercase().contains(needle) && (!is_link || linked_file(roots, &path).is_some())
    {
        found.push(Match {
            path: path_text.into(),
            name,
            line: None,
            text: None,
        });
    }
}

fn read_text(file: fs::File) -> Option<String> {
    let mut bytes = Vec::new();
    file.take(FILE_LIMIT + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > FILE_LIMIT {
        return None;
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::Scratch;
    #[test]
    fn searches_names_and_contents_without_following_links_or_generated_folders() {
        let scratch = Scratch::new();
        let root = scratch.dir("root");
        fs::create_dir(root.join("src")).unwrap();
        fs::create_dir(root.join("target")).unwrap();
        fs::write(root.join("src/note.txt"), "hello\nWorld\n").unwrap();
        fs::write(root.join("target/note.txt"), "world").unwrap();
        let roots = Roots::new(std::slice::from_ref(&root), None).unwrap();
        let path = root.to_str().unwrap();
        let names = search(&roots, path, "SRC").unwrap();
        assert_eq!(names.matches.len(), 1);
        let contents = search_text(&roots, path, "world", None).unwrap().0;
        assert_eq!(contents.matches.len(), 1);
        assert_eq!(contents.matches[0].line, Some(2));
    }
    #[cfg(unix)]
    #[test]
    fn a_file_the_walk_found_that_became_a_link_is_not_opened() {
        let scratch = Scratch::new();
        let root = scratch.dir("root");
        let outside = scratch.dir("outside");
        fs::create_dir(root.join("dir")).unwrap();
        fs::create_dir(outside.join("dir")).unwrap();
        fs::write(outside.join("secret.txt"), "secret words\n").unwrap();
        fs::write(outside.join("dir/note.txt"), "secret words\n").unwrap();
        let roots = Roots::new(std::slice::from_ref(&root), None).unwrap();
        let found = root.join("note.txt");
        let below = root.join("dir/note.txt");
        fs::write(&found, "note words\n").unwrap();
        fs::write(&below, "note words\n").unwrap();
        assert!(roots.open_file(&found, None).is_ok());
        assert!(roots.open_file(&below, None).is_ok());
        // Between the walk's look and the open, the file is swapped for a
        // link out of the roots, and the folder above the other one too.
        fs::remove_file(&found).unwrap();
        std::os::unix::fs::symlink(outside.join("secret.txt"), &found).unwrap();
        fs::rename(root.join("dir"), root.join("was")).unwrap();
        std::os::unix::fs::symlink(outside.join("dir"), root.join("dir")).unwrap();
        assert!(matches!(
            roots.open_file(&found, None),
            Err(FilesError::Outside)
        ));
        assert!(matches!(
            roots.open_file(&below, None),
            Err(FilesError::Outside)
        ));
    }
    #[cfg(unix)]
    #[test]
    fn a_link_to_a_file_under_the_roots_is_found_and_one_leading_out_is_not() {
        let scratch = Scratch::new();
        let root = scratch.dir("root");
        fs::write(root.join("55-target.txt"), "linked words\n").unwrap();
        std::os::unix::fs::symlink("55-target.txt", root.join("55-link.txt")).unwrap();
        let outside = scratch.file("outside.txt", "outside words\n");
        std::os::unix::fs::symlink(&outside, root.join("55-away.txt")).unwrap();
        std::os::unix::fs::symlink(".", root.join("55-loop")).unwrap();
        let roots = Roots::new(std::slice::from_ref(&root), None).unwrap();
        let path = root.to_str().unwrap();
        let names: Vec<_> = search(&roots, path, "55-")
            .unwrap()
            .matches
            .into_iter()
            .map(|m| m.name)
            .collect();
        assert_eq!(names, ["55-link.txt", "55-target.txt"]);
        let words = search_text(&roots, path, "words", None).unwrap().0.matches;
        let found: Vec<_> = words.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(found, ["55-link.txt", "55-target.txt"]);
        // A folder's files, as a typed path offers them, have the link too.
        let offered: Vec<_> = named(&roots, None, path)
            .unwrap()
            .matches
            .into_iter()
            .map(|m| m.name)
            .collect();
        assert_eq!(offered, ["55-link.txt", "55-target.txt"]);
    }
    #[test]
    fn a_typed_path_names_its_file_wherever_it_is() {
        let scratch = Scratch::new();
        let home = scratch.dir("home");
        let here = home.join(".cache/work");
        fs::create_dir_all(&here).unwrap();
        fs::write(here.join("pic.png"), "p").unwrap();
        fs::write(here.join("pictures.txt"), "p").unwrap();
        fs::write(here.join("epic.md"), "p").unwrap();
        scratch.file("outside.txt", "x");
        let roots = Roots::new(std::slice::from_ref(&home), Some(&home)).unwrap();
        let names = |query: &str| -> Option<Vec<String>> {
            named(&roots, Some(&home), query)
                .map(|m| m.matches.into_iter().map(|m| m.name).collect())
        };
        let whole = here.join("pic.png");
        let found = named(&roots, Some(&home), whole.to_str().unwrap()).unwrap();
        assert_eq!(found.matches.len(), 1);
        assert_eq!(
            Path::new(&found.matches[0].path),
            whole.canonicalize().unwrap()
        );
        assert_eq!(names("~/.cache/work/pic.png").unwrap(), ["pic.png"]);
        // A folder offers its files; a name half typed, those it is part of.
        assert_eq!(
            names("~/.cache/work").unwrap(),
            ["epic.md", "pic.png", "pictures.txt"]
        );
        assert_eq!(
            names("~/.cache/work/pic").unwrap(),
            ["pic.png", "pictures.txt", "epic.md"]
        );
        // Words, a path that names nothing and one outside the roots are
        // not answered here.
        assert!(names("pic.png").is_none());
        assert!(names("~/.cache/work/none").is_none());
        let outside = scratch.path().join("outside.txt");
        assert!(names(outside.to_str().unwrap()).is_none());
    }
    #[test]
    fn limits_and_ranks_results_and_rejects_outside() {
        let scratch = Scratch::new();
        let root = scratch.dir("root");
        fs::create_dir(root.join("needle-dir")).unwrap();
        fs::write(root.join("needle-dir/long.txt"), "needle\n").unwrap();
        for n in 0..60 {
            fs::write(root.join(format!("needle-{n:02}.txt")), "needle").unwrap();
        }
        let roots = Roots::new(std::slice::from_ref(&root), None).unwrap();
        let result = search(&roots, root.to_str().unwrap(), "needle").unwrap();
        assert_eq!(result.matches.len(), 50);
        assert!(result.truncated);
        assert!(result.matches.iter().all(|m| m.name.starts_with("needle-")));
        assert!(matches!(
            search(&roots, scratch.path().to_str().unwrap(), "x"),
            Err(FilesError::Outside)
        ));
        assert!(
            search(&roots, root.to_str().unwrap(), " ")
                .unwrap()
                .matches
                .is_empty()
        );
    }
}
