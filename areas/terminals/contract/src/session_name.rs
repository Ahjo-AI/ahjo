//! A new session's name when none is given, the one rule the launcher, the
//! `ahjo session launch` command and the app's other pages share: two
//! letters for its harness, then what it is for (`cc-scrollbar-fix`), the
//! first words of its issue's title or else its folder (`cc-ahjo`),
//! numbered when taken. The letters say the harness where only a name is
//! shown: tmux, the Desk, an issue's assignee (AH161). What runs in a
//! session is read from it, never from its name, which goes stale when
//! another agent is started there.

/// Room for a number within the 50 that Ahjo allows.
const LONGEST: usize = 40;

/// Each harness's two letters, by its program and by what `session list`
/// and the launcher call it.
const CODES: &[(&str, &[&str])] = &[
    ("cc", &["claude", "claude-code"]),
    ("cx", &["codex", "openai-codex"]),
    ("gk", &["grok", "grok-build"]),
    ("ag", &["agy", "antigravity"]),
    ("pi", &["pi"]),
    ("fh", &["freehand"]),
];

/// The two letters for a program's path or a harness's name.
fn code(harness: &str) -> Option<&'static str> {
    let name = harness.trim().rsplit(['/', '\\']).next()?;
    let name = name.to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    let (code, _) = CODES.iter().find(|(_, names)| names.contains(&name))?;
    Some(code)
}

/// A launcher's harness, whose two letters a name starts with. One Ahjo
/// does not know, and a shell, have none.
#[derive(Clone, Copy)]
pub struct Harness<'a> {
    /// What the launcher calls it.
    pub id: &'a str,
    /// The program it starts, which may be another that runs the harness;
    /// its id then still says which.
    pub command: &'a str,
}

impl Harness<'_> {
    fn code(&self) -> Option<&'static str> {
        code(self.command).or_else(|| code(self.id))
    }

    /// `words` as a name of this harness's session, free among `taken`.
    fn named(&self, words: &str, taken: &[&str]) -> String {
        let base = match self.code() {
            Some(code) => format!("{code}-{words}"),
            None => words.to_owned(),
        };
        let base: String = base.chars().take(LONGEST).collect();
        let base = base.trim_end_matches('-');
        let numbered = (2u64..).map(|n| format!("{base}-{n}"));
        std::iter::once(base.to_owned())
            .chain(numbered)
            .find(|name| !taken.contains(&name.as_str()))
            .expect("some number is free")
    }
}

/// The name for a session of `harness` started for what `title` says: as
/// many of its first words as fit, in lower case. `None` when it has no
/// letter or digit tmux can show.
pub fn from_title(harness: Harness, title: &str, taken: &[&str]) -> Option<String> {
    let title = title.replace(['\'', '’'], "").to_ascii_lowercase();
    let mut words = title
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty());
    let mut base = words.next()?.to_owned();
    // The letters and their hyphen come out of the same room.
    let room = LONGEST - harness.code().map_or(0, |code| code.len() + 1);
    for word in words {
        if base.len() + 1 + word.len() > room {
            break;
        }
        base = format!("{base}-{word}");
    }
    Some(harness.named(&base, taken))
}

/// `name` without its harness's two letters, for where the harness is
/// shown beside it and there is room for little.
pub fn without_code(name: &str) -> &str {
    match name.split_once('-') {
        Some((first, rest)) if !rest.is_empty() && CODES.iter().any(|(code, _)| *code == first) => {
            rest
        }
        _ => name,
    }
}

/// Why `name` can't be a session's; none if it can. What tmux targets
/// unambiguously, and short enough to show.
pub fn refused(name: &str) -> Option<&'static str> {
    if name.is_empty() || name.len() > 50 {
        return Some("a session name is 1 to 50 characters");
    }
    let fits = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
    (!name.bytes().all(fits)).then_some("a session name is letters, digits, _ and -")
}

/// The name for a session of `harness` in `folder`, free among `taken`, made
/// safe for tmux (letters, digits, `_`, `-`): the folder's own name, after
/// its project's when it is inside one (`cc-ahjo-engine`). `projects` are the
/// node's project folders as far as the caller knows them, and `home` the
/// folder `~` stands for in them; a folder in none of them, or with none
/// known, is named after itself alone. Windows paths split at either slash,
/// a drive root is its letter and the home folder is `home`.
pub fn from_folder(
    harness: Harness,
    folder: &str,
    projects: &[&str],
    home: Option<&str>,
    taken: &[&str],
) -> String {
    let at = whole(folder, home);
    let roots: Vec<String> = projects.iter().map(|p| whole(p, home)).collect();
    // A project's own folder is named after itself, even inside another.
    let project = match roots.contains(&at) {
        true => None,
        false => roots
            .into_iter()
            .filter(|p| {
                at.strip_prefix(p.as_str())
                    .is_some_and(|r| r.starts_with('/'))
            })
            .max_by_key(String::len),
    };
    let own = last(folder);
    let mut base = String::new();
    let name = match project {
        Some(p) => format!("{}-{own}", last(&p)),
        None => own.to_string(),
    };
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            base.push(c);
        } else if !base.ends_with('-') {
            base.push('-');
        }
    }
    let base = base.trim_matches('-');
    harness.named(if base.is_empty() { "session" } else { base }, taken)
}

/// `folder` written out from the root with `/` between its names and none
/// at its end, `~` read as `home`, so two writings of one folder compare.
fn whole(folder: &str, home: Option<&str>) -> String {
    let folder = folder.trim();
    let folder = match (folder.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            format!("{}{rest}", home.trim_end_matches(['/', '\\']))
        }
        _ => folder.to_owned(),
    };
    folder.replace('\\', "/").trim_end_matches('/').to_owned()
}

/// The folder's own name: its last part, a drive root's letter, `home`
/// for the home folder.
fn last(folder: &str) -> &str {
    let seps = ['/', '\\'];
    let last = folder
        .trim()
        .trim_end_matches(seps)
        .rsplit(seps)
        .next()
        .unwrap_or("")
        .trim_end_matches(':');
    if last == "~" { "home" } else { last }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHELL: Harness = Harness {
        id: "shell",
        command: "",
    };
    const CLAUDE: Harness = Harness {
        id: "claude-code",
        command: "claude",
    };

    fn alone(folder: &str, taken: &[&str]) -> String {
        from_folder(SHELL, folder, &[], None, taken)
    }

    #[test]
    fn a_name_starts_with_its_harness_unless_ahjo_does_not_know_it() {
        for (id, command, name) in [
            ("claude-code", "/home/me/.local/bin/claude", "cc-ahjo"),
            ("codex", "codex", "cx-ahjo"),
            ("grok-build", "grok", "gk-ahjo"),
            ("antigravity", "agy-account", "ag-ahjo"),
            ("claude-code", "wrapper", "cc-ahjo"),
            ("grok-build", "wrapper", "gk-ahjo"),
            ("mine", "/opt/bin/agy", "ag-ahjo"),
            ("pi", "pi", "pi-ahjo"),
            ("freehand", r"C:\bin\freehand.exe", "fh-ahjo"),
            ("other", "other-agent", "ahjo"),
            ("shell", "", "ahjo"),
        ] {
            let harness = Harness { id, command };
            assert_eq!(from_folder(harness, "/srv/ahjo", &[], None, &[]), name);
        }
        let inside = from_folder(CLAUDE, "/srv/ahjo/engine", &["/srv/ahjo"], None, &[]);
        assert_eq!(inside, "cc-ahjo-engine");
        let again = from_folder(CLAUDE, "/srv/ahjo", &[], None, &["ahjo", "cc-ahjo"]);
        assert_eq!(again, "cc-ahjo-2");
    }

    #[test]
    fn an_issues_title_gives_as_many_whole_words_as_fit() {
        let name = |title: &str| from_title(CLAUDE, title, &[]);
        let some = |name: &str| Some(name.to_owned());
        assert_eq!(name("Toolbar fix"), some("cc-toolbar-fix"));
        assert_eq!(
            name("Relays: a page doesn't read `x.toml`"),
            some("cc-relays-a-page-doesnt-read-x-toml")
        );
        let long = name("The Issues page shows how each piece of work stands").unwrap();
        assert_eq!(long, "cc-the-issues-page-shows-how-each-piece");
        assert!(long.len() <= LONGEST);
        assert_eq!(name(&"a".repeat(60)).unwrap().len(), LONGEST);
        assert_eq!(name("  … — !"), None);
        assert_eq!(name(""), None);
        assert_eq!(from_title(SHELL, "Fix it", &[]), some("fix-it"));
        assert_eq!(
            from_title(CLAUDE, "Fix it", &["cc-fix-it", "cc-fix-it-2"]),
            some("cc-fix-it-3")
        );
        // A number that is the title's own stays.
        assert_eq!(
            from_title(CLAUDE, "Fix 2", &["cc-fix", "cc-fix-2"]),
            some("cc-fix-2-2")
        );
    }

    #[test]
    fn a_name_is_read_without_its_harness() {
        assert_eq!(without_code("cc-toolbar-fix"), "toolbar-fix");
        for name in ["ahjo", "cc", "cc-", "ccache-fix", "CC-fix"] {
            assert_eq!(without_code(name), name);
        }
    }

    #[test]
    fn a_session_is_named_after_its_folder_and_numbered_when_taken() {
        assert_eq!(alone("/srv/chrote", &[]), "chrote");
        assert_eq!(alone("/srv/ahjo/", &["ahjo"]), "ahjo-2");
        assert_eq!(alone("/srv/ahjo", &["ahjo", "ahjo-2"]), "ahjo-3");
        assert_eq!(alone("~", &[]), "home");
        assert_eq!(alone("~\\", &[]), "home");
        assert_eq!(alone(r"C:\Users\me\api\", &[]), "api");
        assert_eq!(alone(r"D:\", &[]), "D");
        assert_eq!(alone("/srv/my app/", &["my-app"]), "my-app-2");
        assert_eq!(alone("/", &[]), "session");
        assert_eq!(alone(&format!("/x/{}", "a".repeat(60)), &[]).len(), 40);
    }

    /// The user launched in a nested folder of a project and got a session
    /// named only `engine`, grouped with nothing.
    #[test]
    fn a_folder_inside_a_project_starts_with_the_projects_folder() {
        let projects = [
            "/srv",
            "/srv/ahjo",
            "/home/me/tavern",
            "/home/me/tavern/sanctum",
            r"C:\work\api",
        ];
        let name = |folder: &str, taken: &[&str]| {
            from_folder(SHELL, folder, &projects, Some("/home/me"), taken)
        };
        assert_eq!(name("/srv/ahjo", &[]), "ahjo", "a project's own folder");
        assert_eq!(name("/srv/ahjo/", &[]), "ahjo");
        assert_eq!(name("/srv/ahjo/engine", &[]), "ahjo-engine");
        assert_eq!(name("/srv/ahjo/areas/terminals/", &[]), "ahjo-terminals");
        assert_eq!(name("/srv/ahjo/engine", &["ahjo-engine"]), "ahjo-engine-2");
        assert_eq!(name("/srv/ops", &[]), "srv-ops", "the deepest project");
        assert_eq!(name("/srv/ahjo-worktrees/x", &[]), "srv-x", "not ahjo's");
        assert_eq!(name("~/tavern/characters/iris/", &[]), "tavern-iris");
        assert_eq!(name("~/tavern/sanctum", &[]), "sanctum");
        assert_eq!(name("/home/me/tavern/sanctum/x", &[]), "sanctum-x");
        assert_eq!(name(r"C:\work\api\src", &[]), "api-src");
        assert_eq!(name("/opt/tool", &[]), "tool", "in no project");
        assert_eq!(name("~", &[]), "home");
        let long = format!("/srv/{}/x", "a".repeat(45));
        let projects = [long.trim_end_matches("/x")];
        let named = from_folder(SHELL, &long, &projects, None, &[]);
        assert_eq!(named.len(), 40, "{named}");
        assert!(!named.ends_with('-'));
    }
}
