//! What the machine's software reading comes to, as the Machine page's
//! column tells it: from `software_show`'s answer, a few lines, what needs
//! a look first. The whole reading is the card the entry opens.

use ahjo_host_contract::software::{Probed, SoftwareShown, SoftwareToolKind};

/// The lines the column's entry holds at most.
pub const LINES: usize = 4;
/// How long a reading stands before the page asks again.
pub const FRESH: u64 = 10 * 60 * 1000;

/// A node's software reading, as `software_show` last answered.
#[derive(Default)]
pub struct NodeSoftware {
    pub shown: Option<SoftwareShown>,
    pub error: Option<String>,
    pub reading: bool,
    /// When it was last asked for, page time.
    pub asked_at: u64,
}

impl NodeSoftware {
    /// Whether to ask again at `now`: never asked, or the answer has stood
    /// [`FRESH`].
    pub fn stale(&self, now: u64) -> bool {
        !self.reading && (self.asked_at == 0 || now.saturating_sub(self.asked_at) >= FRESH)
    }
}

/// How a line stands: it wants a look, it is fine, or it could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Look,
    Fine,
    Unread,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub mark: Mark,
    pub words: String,
}

fn line(mark: Mark, words: impl Into<String>) -> Line {
    Line {
        mark,
        words: words.into(),
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    match n {
        1 => format!("1 {one}"),
        n => format!("{n} {many}"),
    }
}

/// The reading in at most [`LINES`] lines, what wants a look first: the
/// boot check's findings, a restart the system asks for, commands that
/// run an older copy, then what is behind, the agent harnesses and what
/// could not be read.
pub fn lines(s: &SoftwareShown) -> Vec<Line> {
    let mut out = vec![];
    match &s.boot_check {
        Probed::Read(check) => match check.findings.as_slice() {
            [] => {}
            [_] => {
                if let Some((says, _)) = check.said().next() {
                    out.push(line(Mark::Look, says));
                }
            }
            many => out.push(line(
                Mark::Look,
                format!("{} boot check findings", many.len()),
            )),
        },
        Probed::NotRead(_) => {}
    }
    if s.ubuntu.is_restart_needed {
        out.push(line(Mark::Look, "Ubuntu asks for a restart"));
    }
    if !s.shadowed.is_empty() {
        out.push(line(
            Mark::Look,
            format!(
                "{} an older copy first on PATH",
                plural(s.shadowed.len(), "command runs", "commands run")
            ),
        ));
    }
    let mut behind = vec![];
    let mut security = 0;
    if let Probed::Read(apt) = &s.ubuntu.updates
        && !apt.packages.is_empty()
    {
        behind.push(format!("{} Ubuntu", apt.packages.len()));
        security = apt.security;
    }
    if let Probed::Read(brew) = &s.homebrew
        && !brew.formulae.is_empty()
    {
        behind.push(format!("{} Homebrew", brew.formulae.len()));
    }
    if let Probed::Read(npm) = &s.npm
        && !npm.packages.is_empty()
    {
        behind.push(format!("{} npm", npm.packages.len()));
    }
    if !behind.is_empty() {
        let mut words = format!("{} behind", behind.join(", "));
        if security > 0 {
            words.push_str(&format!(", {security} for security"));
        }
        let mark = if security > 0 { Mark::Look } else { Mark::Fine };
        out.push(line(mark, words));
    }
    let harnesses: Vec<String> = s
        .tools
        .iter()
        .filter(|t| t.kind == SoftwareToolKind::Harness && t.path.is_some())
        .map(|t| match &t.version {
            Some(v) => format!("{} {v}", t.name),
            None => t.name.clone(),
        })
        .collect();
    if !harnesses.is_empty() {
        out.push(line(Mark::Fine, harnesses.join(", ")));
    }
    let mut unread = vec![];
    if matches!(s.ubuntu.updates, Probed::NotRead(_)) {
        unread.push("Ubuntu's updates");
    }
    if matches!(s.homebrew, Probed::NotRead(_)) {
        unread.push("Homebrew");
    }
    if matches!(s.npm, Probed::NotRead(_)) {
        unread.push("npm");
    }
    if matches!(s.boot_check, Probed::NotRead(_)) {
        unread.push("the boot check");
    }
    if !unread.is_empty() {
        out.push(line(
            Mark::Unread,
            format!("{} not read", unread.join(", ")),
        ));
    }
    // Nothing behind only where all three were read: one not read may be.
    let all_read = matches!(s.ubuntu.updates, Probed::Read(_))
        && matches!(s.homebrew, Probed::Read(_))
        && matches!(s.npm, Probed::Read(_));
    if all_read && behind.is_empty() && out.iter().all(|l| l.mark != Mark::Look) {
        out.insert(0, line(Mark::Fine, "Nothing behind"));
    }
    out.truncate(LINES);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_host_contract::software::{
        AptUpdate, AptUpdates, BootCheck, BrewFormula, BrewOutdated, CommandCopy, NpmBehind,
        ShadowedCommand, SoftwarePath, SoftwareTool, Ubuntu, VersionSource,
    };

    fn reading() -> SoftwareShown {
        SoftwareShown {
            node: "n".into(),
            read_at: 0,
            age_seconds: 0,
            fresh_refused: None,
            is_reading_again: false,
            path: SoftwarePath::default(),
            ubuntu: Ubuntu {
                kernel: Some("6.18".into()),
                is_restart_needed: false,
                restart_for: vec![],
                updates: Probed::Read(AptUpdates::default()),
            },
            homebrew: Probed::Read(BrewOutdated::default()),
            npm: Probed::Read(NpmBehind::default()),
            tools: vec![SoftwareTool {
                name: "claude".into(),
                kind: SoftwareToolKind::Harness,
                path: Some("/usr/bin/claude".into()),
                version: Some("2.1.352".into()),
                not_read: None,
            }],
            shadowed: vec![],
            not_compared: vec![],
            boot_check: Probed::Read(BootCheck::default()),
        }
    }

    fn apt(n: usize, security: usize) -> AptUpdates {
        AptUpdates {
            security,
            packages: (0..n)
                .map(|i| AptUpdate {
                    package: format!("p{i}"),
                    installed: "1".into(),
                    available: "2".into(),
                    is_security: i < security,
                })
                .collect(),
        }
    }

    #[test]
    fn a_machine_with_nothing_behind_says_so() {
        assert_eq!(
            lines(&reading()),
            [
                line(Mark::Fine, "Nothing behind"),
                line(Mark::Fine, "claude 2.1.352"),
            ]
        );
    }

    /// What wants a look comes first, and the entry stays four lines
    /// however much there is.
    #[test]
    fn what_wants_a_look_comes_first() {
        let mut s = reading();
        s.boot_check = Probed::Read(BootCheck {
            checked_at: 0,
            findings: vec!["file skills (link): /home/u/.skills differs from /srv/skills".into()],
            says: vec!["Skills link differs".into()],
        });
        s.ubuntu.is_restart_needed = true;
        s.ubuntu.updates = Probed::Read(apt(67, 2));
        s.homebrew = Probed::Read(BrewOutdated {
            formulae: vec![BrewFormula {
                name: "gh".into(),
                installed: "1".into(),
                available: "2".into(),
                is_pinned: false,
            }],
        });
        s.npm = Probed::NotRead("no registry".into());
        s.shadowed = vec![ShadowedCommand {
            name: "git".into(),
            first: CommandCopy {
                path: "/usr/bin/git".into(),
                version: "2.4".into(),
                version_from: VersionSource::Package,
            },
            newer: CommandCopy {
                path: "/brew/bin/git".into(),
                version: "2.5".into(),
                version_from: VersionSource::Path,
            },
        }];
        assert_eq!(
            lines(&s),
            [
                line(Mark::Look, "Skills link differs"),
                line(Mark::Look, "Ubuntu asks for a restart"),
                line(Mark::Look, "1 command runs an older copy first on PATH"),
                line(Mark::Look, "67 Ubuntu, 1 Homebrew behind, 2 for security"),
            ]
        );
    }

    /// A node that gives no few words, and an app that reads none, still
    /// meet: the finding's line stands, and `says` is left out of the
    /// wire when empty.
    #[test]
    fn a_finding_without_few_words_shows_its_line() {
        let old: BootCheck = serde_json::from_value(
            serde_json::json!({"checked_at": 1, "findings": ["unit x: failed"]}),
        )
        .unwrap();
        let mut s = reading();
        s.boot_check = Probed::Read(old.clone());
        assert_eq!(lines(&s)[0], line(Mark::Look, "unit x: failed"));
        assert_eq!(
            serde_json::to_value(&old).unwrap(),
            serde_json::json!({"checked_at": 1, "findings": ["unit x: failed"]})
        );
    }

    /// With a part not read, nothing is said to be behind or not.
    #[test]
    fn nothing_behind_needs_every_part_read() {
        let mut s = reading();
        s.npm = Probed::NotRead("no registry".into());
        assert_eq!(
            lines(&s),
            [
                line(Mark::Fine, "claude 2.1.352"),
                line(Mark::Unread, "npm not read"),
            ]
        );
    }

    #[test]
    fn behind_without_security_is_fine_and_unread_parts_are_said() {
        let mut s = reading();
        s.ubuntu.updates = Probed::Read(apt(3, 0));
        s.homebrew = Probed::NotRead("not installed".into());
        assert_eq!(
            lines(&s),
            [
                line(Mark::Fine, "3 Ubuntu behind"),
                line(Mark::Fine, "claude 2.1.352"),
                line(Mark::Unread, "Homebrew not read"),
            ]
        );
    }
}
