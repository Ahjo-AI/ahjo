//! What Git remembers of the brain as a whole: which pages were worked on,
//! day by day, and what became of the pages that were in the inbox.
//!
//! A page that was moved is told under the name it has now, so what was done
//! to it before the move is its own.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use ahjo_core::Error;
use jiff::Timestamp;

use crate::Brain;
use crate::commits::git::{Repo, failed, fed, out};
use crate::page::Page;
use crate::pages::is_page;
use crate::policy::Policy;

/// A commit of more pages than this put the brain in another order: it says
/// nothing about any one of them.
const REORDERED: usize = 300;
/// How many commits that took pages out of the inbox are looked through.
const LOOKED_BACK: usize = 200;

/// What was worked on, by day.
#[derive(Debug, Default, PartialEq)]
pub struct Worked {
    /// The oldest first, and only the days with something.
    pub days: Vec<Day>,
    /// How many commits put the brain in another order, and are left out.
    pub reordered: usize,
}

#[derive(Debug, PartialEq)]
pub struct Day {
    /// Such as 2031-02-03, in UTC.
    pub day: String,
    /// The pages, by the paths they have now, each once.
    pub pages: Vec<String>,
}

/// A page that was in the inbox and was given its place.
#[derive(Debug, PartialEq)]
pub struct Filed {
    /// Where it was.
    pub path: String,
    pub title: String,
    pub origin: String,
    /// When, such as 2031-02-03T04:05:06Z.
    pub time: String,
    /// Where it went: the page it became, or the pages that changed as it
    /// was taken out. None when it was only taken out.
    pub to: Vec<String>,
    /// Whether it became the one page in `to`.
    pub is_moved: bool,
}

/// A commit, and the pages it made or changed that are there now.
pub struct Recent {
    pub commit: String,
    /// When, such as 2031-02-03T04:05:06Z.
    pub time: String,
    pub author: String,
    pub message: String,
    /// By path.
    pub pages: Vec<Arc<Page>>,
}

/// A file that a commit touched.
enum Touched {
    Moved { from: String, to: String },
    Written(String),
    Gone(String),
}

/// A commit, and the files in the brain that it touched.
struct Change {
    commit: String,
    seconds: i64,
    author: String,
    message: String,
    touched: Vec<Touched>,
}

impl Brain {
    /// The pages that were worked on, day by day. Reads all that Git holds.
    pub fn worked(&self) -> Result<Worked, Error> {
        let Some(repo) = history_of(self)? else {
            return Ok(Worked::default());
        };
        // Every file, so that a page is found where it was before.
        Ok(by_day(&log(&repo, &["HEAD"])?))
    }

    /// The last `most` commits that touched the brain, the newest first.
    pub fn recent(&self, most: usize) -> Result<Vec<Recent>, Error> {
        let now = self.folder.now()?;
        let Some(repo) = history_of(self)? else {
            return Ok(Vec::new());
        };
        let changes = log(&repo, &[&format!("-n{most}")])?;
        Ok((changes.into_iter())
            .map(|change| {
                let pages: BTreeMap<&str, &Arc<Page>> = (change.touched.iter())
                    .filter_map(|touched| match touched {
                        Touched::Moved { to, .. } | Touched::Written(to) => {
                            Some((to.as_str(), now.pages.at(to)?))
                        }
                        Touched::Gone(_) => None,
                    })
                    .collect();
                Recent {
                    pages: pages.into_values().cloned().collect(),
                    time: time(change.seconds),
                    commit: change.commit,
                    author: change.author,
                    message: change.message,
                }
            })
            .collect())
    }

    /// The pages that were given their place, the last one first.
    pub fn filed(&self) -> Result<Vec<Filed>, Error> {
        let now = self.folder.now()?;
        let (Some(inbox), Some(repo)) = (&now.policy.inbox, history_of(self)?) else {
            return Ok(Vec::new());
        };
        let said = out(repo
            .git()
            .args(["log", "--no-renames", "--diff-filter=D", "--format=%H"])
            .arg(format!("-n{LOOKED_BACK}"))
            .arg("--")
            .arg(format!("{}{inbox}", repo.prefix)))?;
        let commits = String::from_utf8_lossy(&said).into_owned();
        let commits: Vec<&str> = commits.lines().filter(|line| !line.is_empty()).collect();
        if commits.is_empty() {
            return Ok(Vec::new());
        }
        let asked = [&["--no-walk=unsorted"], commits.as_slice()].concat();
        let changes = log(&repo, &asked)?;
        let left: Vec<(&Change, &str)> = (changes.iter())
            .flat_map(|change| {
                (change.touched.iter()).filter_map(move |touched| match touched {
                    Touched::Moved { from, .. } | Touched::Gone(from) => Some((change, &**from)),
                    Touched::Written(_) => None,
                })
            })
            .filter(|(_, path)| now.policy.is_inbox(path) && is_page(path, &now.policy))
            // Git is asked for each on a line of its own.
            .filter(|(_, path)| !path.contains('\n'))
            .collect();
        let texts = before(&repo, &left)?;
        Ok((left.iter().zip(texts))
            .filter_map(|((change, path), text)| {
                let (to, is_moved) = went(change, path, &now.policy);
                // Moved within the inbox, it waits there still.
                if is_moved && to.iter().all(|to| now.policy.is_inbox(to)) {
                    return None;
                }
                let page = Page::read(path, &text, &now.policy);
                Some(Filed {
                    path: (*path).to_owned(),
                    title: page.title,
                    origin: page.origin,
                    time: time(change.seconds),
                    to,
                    is_moved,
                })
            })
            .collect())
    }
}

/// The repository the brain is in, when it holds a commit.
fn history_of(brain: &Brain) -> Result<Option<Repo>, Error> {
    let Some(repo) = Repo::of(&brain.folder.root)? else {
        return Ok(None);
    };
    Ok(repo.commit("HEAD")?.map(|_| repo))
}

/// The commits that `asked` names, the newest first, with what each touched
/// in the brain. A merge names no file of its own.
fn log(repo: &Repo, asked: &[&str]) -> Result<Vec<Change>, Error> {
    let said = out(repo
        .git()
        .args(["-c", "diff.renameLimit=20000", "log", "-z", "-M"])
        .args(["--name-status", "--format=%x01%H%x00%ct%x00%an%x00%s%x00"])
        .args(asked)
        .arg("--")
        .arg(match repo.prefix.is_empty() {
            true => ".",
            false => &repo.prefix,
        }))?;
    let mut changes = Vec::new();
    for change in said.split(|byte| *byte == 1).skip(1) {
        let mut parts = (change.split(|byte| *byte == 0)).map(|part| {
            String::from_utf8_lossy(part)
                .trim_start_matches('\n')
                .to_owned()
        });
        let mut next = || parts.next().unwrap_or_default();
        let commit = next();
        let seconds = next()
            .parse()
            .map_err(|_| failed(format!("git gave no time for the commit {commit}")))?;
        let (author, message) = (next(), next());
        let mut parts = parts.filter(|part| !part.is_empty());
        let mut next = || parts.next().unwrap_or_default();
        let mut touched = Vec::new();
        while let Some(how) = Some(next()).filter(|how| !how.is_empty()) {
            let inside = |path: String| path.strip_prefix(&repo.prefix).map(str::to_owned);
            let first = inside(next());
            touched.extend(match how.as_bytes()[0] {
                b'R' => match (first, inside(next())) {
                    (Some(from), Some(to)) => Some(Touched::Moved { from, to }),
                    (from, to) => from.map(Touched::Gone).or(to.map(Touched::Written)),
                },
                b'C' => inside(next()).map(Touched::Written),
                b'D' => first.map(Touched::Gone),
                _ => first.map(Touched::Written),
            });
        }
        changes.push(Change {
            commit,
            seconds,
            author,
            message,
            touched,
        });
    }
    Ok(changes)
}

/// `changes`, the newest first, as days.
fn by_day(changes: &[Change]) -> Worked {
    // What an older name became, as the moves after it say.
    let mut became: HashMap<&str, &str> = HashMap::new();
    let mut days: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut reordered = 0;
    for change in changes {
        let mut pages: Vec<&str> = Vec::new();
        for touched in &change.touched {
            let path = match touched {
                Touched::Moved { to, .. } | Touched::Written(to) => to.as_str(),
                Touched::Gone(_) => continue,
            };
            let now = became.get(path).copied().unwrap_or(path);
            if let Touched::Moved { from, .. } = touched {
                became.insert(from, now);
            }
            if now.ends_with(".md") {
                pages.push(now);
            }
        }
        if pages.len() > REORDERED {
            reordered += 1;
        } else if !pages.is_empty() {
            let day = days.entry(time(change.seconds)[..10].to_owned());
            day.or_default()
                .extend(pages.into_iter().map(str::to_owned));
        }
    }
    let days = (days.into_iter()).map(|(day, mut pages)| {
        pages.sort();
        pages.dedup();
        Day { day, pages }
    });
    Worked {
        days: days.collect(),
        reordered,
    }
}

/// Where the page at `path` went in `change`, and whether it was moved there.
fn went(change: &Change, path: &str, policy: &Policy) -> (Vec<String>, bool) {
    let moved = (change.touched.iter()).find_map(|touched| match touched {
        Touched::Moved { from, to } if from == path => Some(to.clone()),
        _ => None,
    });
    if let Some(to) = moved {
        return (vec![to], true);
    }
    let pages = (change.touched.iter()).filter_map(|touched| match touched {
        Touched::Moved { to, .. } | Touched::Written(to) => Some(to),
        Touched::Gone(_) => None,
    });
    let pages = pages.filter(|to| is_page(to, policy) && !policy.is_inbox(to));
    (pages.cloned().collect(), false)
}

/// The texts of files as they were before the commits that took them away;
/// empty for one that Git does not hold.
fn before(repo: &Repo, files: &[(&Change, &str)]) -> Result<Vec<String>, Error> {
    let mut asked = String::new();
    for (change, path) in files {
        asked.push_str(&format!("{}^:{}{path}\n", change.commit, repo.prefix));
    }
    let mut git = repo.git();
    let said = fed(git.args(["cat-file", "--batch"]), asked.into_bytes())?;
    let mut rest = said.as_slice();
    let mut texts = Vec::new();
    for _ in files {
        let Some(end) = rest.iter().position(|byte| *byte == b'\n') else {
            return Err(failed("git cat-file ended before its last answer"));
        };
        let about = String::from_utf8_lossy(&rest[..end]).into_owned();
        rest = &rest[end + 1..];
        // `<hash> blob <bytes>`, else why there is none.
        let words: Vec<&str> = about.rsplitn(3, ' ').collect();
        let size = match words.as_slice() {
            [size, "blob", _] => size.parse::<usize>().ok(),
            _ => None,
        };
        texts.push(match size.and_then(|size| rest.split_at_checked(size)) {
            Some((text, after)) => {
                rest = after.get(1..).unwrap_or_default();
                String::from_utf8_lossy(text).into_owned()
            }
            None => String::new(),
        });
    }
    Ok(texts)
}

fn time(seconds: i64) -> String {
    Timestamp::from_second(seconds)
        .unwrap_or_default()
        .to_string()
}
