//! Which projects the Issues module reads, and with which tracker: a
//! project's Beads store in its folder (`projects`), or a GitHub repository
//! and where it is checked out on this node (`repositories`), as the
//! section's doc in this crate's `lib.rs` shows them.

use anyhow::{Context, Result, bail};

/// How a project is added, for answers that find none.
pub const ADDING: &str = "add it to the node's config file, which ahjo config show names, \
    as [issue] projects = [\"beads /abs/folder\"] (a folder holding .beads) \
    or repositories = [\"github owner/name\"], then restart the node";

/// The projects to read, in the order the tab offers them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Config {
    pub projects: Vec<Project>,
    /// The label of work that waits on the user; none, the contract's own.
    pub waits_on_user: Option<String>,
}

/// One project and its tracker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Project {
    GitHub(Repo),
    Beads(Store),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repo {
    /// `owner/name`, as GitHub spells it.
    pub name: String,
    /// The folder a session for one of its issues starts in, if this node
    /// has a checkout: absolute or starting with `~`.
    pub checkout: Option<String>,
}

/// A Beads store: the project folder whose `.beads` holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Store {
    /// Absolute, as written; references name the store by it.
    pub folder: String,
}

impl Repo {
    pub fn owner_and_name(&self) -> (&str, &str) {
        self.name.split_once('/').expect("checked when parsed")
    }
}

impl Config {
    /// Reads `[issue]`: `projects`, each `beads <folder>`, then
    /// `repositories`, each `github <owner>/<name> [checkout folder]`. A
    /// line starting with `#` is a comment.
    pub fn parse(projects: &[String], repositories: &[String]) -> Result<Config> {
        let mut read: Vec<Project> = Vec::new();
        let lines = |list: &'static str, lines: &[String]| -> Vec<(String, String)> {
            lines
                .iter()
                .enumerate()
                .map(|(i, line)| (format!("{list} line {}", i + 1), line.trim().to_owned()))
                .filter(|(_, line)| !line.is_empty() && !line.starts_with('#'))
                .collect()
        };
        for (at, line) in lines("projects", projects) {
            let (key, rest) = line
                .split_once(char::is_whitespace)
                .unwrap_or((line.as_str(), ""));
            let project = match key {
                "beads" => {
                    let folder = trim_separators(rest.trim());
                    if !ahjo_issue_contract::issue_ref::is_absolute(folder) {
                        bail!("{at}: a Beads store is named by its absolute project folder");
                    }
                    Project::Beads(Store {
                        folder: folder.to_owned(),
                    })
                }
                "github" => bail!(
                    "{at}: a GitHub repository is not a project; move the line to repositories"
                ),
                _ => bail!("{at}: unknown setting {key:?}; a project is a beads line"),
            };
            add(&mut read, project, &at)?;
        }
        for (at, line) in lines("repositories", repositories) {
            let (key, rest) = line
                .split_once(char::is_whitespace)
                .unwrap_or((line.as_str(), ""));
            if key != "github" {
                bail!("{at}: unknown setting {key:?}; a repository is a github line");
            }
            let repo = repo(rest.trim()).with_context(|| at.clone())?;
            add(&mut read, Project::GitHub(repo), &at)?;
        }
        Ok(Config {
            projects: read,
            waits_on_user: None,
        })
    }

    /// The same, with `[issue] waits_on_user` as the label of work that
    /// waits on the user.
    pub fn with_waits_on_user(mut self, label: Option<String>) -> Result<Config> {
        if let Some(label) = &label
            && (label.is_empty() || label.contains(char::is_whitespace))
        {
            bail!("waits_on_user: {label:?} is no label: name one word, such as needs-user");
        }
        self.waits_on_user = label;
        Ok(self)
    }
}

fn add(read: &mut Vec<Project>, project: Project, at: &str) -> Result<()> {
    if let Some(twice) = read.iter().find(|p| p.same(&project)) {
        bail!("{at}: {} is named twice", twice.name());
    }
    read.push(project);
    Ok(())
}

/// The folder without trailing separators, except a root's own: `/`,
/// `C:\\` and `\\\\` stay as they are.
fn trim_separators(folder: &str) -> &str {
    let b = folder.as_bytes();
    let root = if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        3
    } else if folder.starts_with("\\\\") {
        2
    } else {
        1
    };
    let mut end = folder.len();
    while end > root && matches!(b[end - 1], b'/' | b'\\') {
        end -= 1;
    }
    &folder[..end]
}

impl Project {
    /// The repository or the store's folder.
    pub fn name(&self) -> &str {
        match self {
            Project::GitHub(repo) => &repo.name,
            Project::Beads(store) => &store.folder,
        }
    }

    fn same(&self, other: &Project) -> bool {
        match (self, other) {
            (Project::GitHub(a), Project::GitHub(b)) => a.name.eq_ignore_ascii_case(&b.name),
            (Project::Beads(a), Project::Beads(b)) => a.folder == b.folder,
            _ => false,
        }
    }
}

fn repo(rest: &str) -> Result<Repo> {
    let name = rest.split_whitespace().next().unwrap_or("");
    if !is_repo_name(name) {
        bail!("a repository is <owner>/<name>");
    }
    let checkout = rest[name.len()..].trim();
    let checkout = (!checkout.is_empty()).then(|| checkout.to_owned());
    if let Some(folder) = &checkout
        && !(folder == "~"
            || folder.starts_with("~/")
            || folder.starts_with('/')
            || is_windows_absolute(folder)
            || folder.starts_with("~\\"))
    {
        bail!("a checkout is absolute or starts with ~");
    }
    Ok(Repo {
        name: name.to_owned(),
        checkout,
    })
}

fn is_windows_absolute(path: &str) -> bool {
    let b = path.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/'))
        || path.starts_with("\\\\")
}

fn is_repo_name(name: &str) -> bool {
    matches!(name.split_once('/'), Some((owner, repo)) if ahjo_issue_contract::issue_ref::is_repo_part(owner) && ahjo_issue_contract::issue_ref::is_repo_part(repo))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn github(name: &str, checkout: Option<&str>) -> Project {
        Project::GitHub(Repo {
            name: name.into(),
            checkout: checkout.map(Into::into),
        })
    }

    fn lines(text: &str) -> Vec<String> {
        text.lines().map(str::to_owned).collect()
    }

    fn parse(projects: &str, repositories: &str) -> Result<Config> {
        Config::parse(&lines(projects), &lines(repositories))
    }

    #[test]
    fn parses_stores_then_repositories_in_order() {
        let config = parse(
            "# mine\nbeads /srv/example-project\n\nbeads /srv/my project/",
            "github example-owner/ahjo ~/ahjo\ngithub cli/cli",
        )
        .unwrap();
        assert_eq!(
            config.projects,
            vec![
                Project::Beads(Store {
                    folder: "/srv/example-project".into()
                }),
                Project::Beads(Store {
                    folder: "/srv/my project".into()
                }),
                github("example-owner/ahjo", Some("~/ahjo")),
                github("cli/cli", None),
            ]
        );
    }

    #[test]
    fn a_repository_among_the_projects_says_where_it_goes() {
        let error = parse("github a/b ~/b", "").unwrap_err().to_string();
        assert!(error.contains("move the line to repositories"), "{error}");
    }

    #[test]
    fn accepts_paths_with_spaces_and_windows_roots() {
        let c = parse(
            "beads C:\\work\\x",
            "github a/b /srv/my checkout\ngithub c/d C:\\work\\my checkout",
        )
        .unwrap();
        assert_eq!(c.projects[0].name(), "C:\\work\\x");
        assert_eq!(c.projects[1], github("a/b", Some("/srv/my checkout")));
        assert_eq!(c.projects[2], github("c/d", Some("C:\\work\\my checkout")));
        assert!(parse("", "github a/b C:relative").is_err());
    }

    #[test]
    fn keeps_a_roots_separator_and_drops_the_rest() {
        for (line, folder) in [
            ("beads /", "/"),
            ("beads //", "/"),
            ("beads C:\\", "C:\\"),
            ("beads C:/", "C:/"),
            ("beads C:\\work\\", "C:\\work"),
            ("beads /srv/x//", "/srv/x"),
            ("beads \\\\host\\share\\", "\\\\host\\share"),
        ] {
            let config = parse(line, "").unwrap();
            assert_eq!(config.projects[0].name(), folder, "{line}");
        }
    }

    #[test]
    fn rejects_what_would_reach_gh_or_bd_wrongly() {
        for bad in [
            "github ahjo",
            "github /ahjo",
            "github a/b/c",
            "github -F/x",
            "github a/b relative/path",
            "github a/b\ngithub A/B",
            "github a/$(rm)",
            "a/b",
            "beads /srv/x",
        ] {
            assert!(parse("", bad).is_err(), "{bad}");
        }
        for bad in [
            "repo a/b",
            "beads",
            "beads ~/x",
            "beads relative",
            "beads /srv/x\nbeads /srv/x/",
        ] {
            assert!(parse(bad, "").is_err(), "{bad}");
        }
    }
}
