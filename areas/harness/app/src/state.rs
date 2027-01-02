use ahjo_core::unanswered::NotConfirmed;
pub use ahjo_harness_contract::*;
use std::collections::{BTreeMap, HashSet};

/// Gold needs the user, error is broken, plain is worth knowing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Behind,
    Unlinked,
    Error,
    Plain,
    Ok,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Drift {
    /// Where, after the place: `["skills", "ship-issue"]`.
    pub path: Vec<String>,
    pub what: String,
    pub tone: Tone,
}

fn commits(n: u32) -> String {
    format!("{n} commit{}", if n == 1 { "" } else { "s" })
}

/// How many skills, in words.
pub fn skills(n: usize) -> String {
    format!("{n} skill{}", if n == 1 { "" } else { "s" })
}

fn link<'a>(s: &'a Skill, folder: &str) -> Option<&'a str> {
    s.links.get(folder).map(String::as_str)
}

fn location_behind(s: &Skill, folder: &str) -> u32 {
    s.locations.get(folder).map_or(0, |l| l.behind)
}

/// The skills a folder has, and those it lacks from the checkouts it links
/// into.
pub fn folder_skills<'a>(r: &'a Report, folder: &str) -> Vec<&'a Skill> {
    let present: Vec<&Skill> = r
        .skills
        .iter()
        .filter(|s| link(s, folder).is_some_and(|l| l != "missing"))
        .collect();
    let from: Vec<Option<&str>> = present
        .iter()
        .filter(|s| link(s, folder) == Some("linked"))
        .map(|s| s.locations.get(folder).and_then(|l| l.checkout.as_deref()))
        .collect();
    r.skills
        .iter()
        .filter(|s| {
            present.iter().any(|p| std::ptr::eq(*p, *s))
                || (s.checkout.is_some() && from.contains(&s.checkout.as_deref()))
        })
        .collect()
}

pub fn tool_skills<'a>(r: &'a Report, t: &Tool) -> Vec<&'a Skill> {
    t.skills.as_deref().map_or(vec![], |f| folder_skills(r, f))
}

/// The checkouts a tool's skills come from.
pub fn tool_checkouts<'a>(r: &'a Report, t: &Tool) -> Vec<&'a Checkout> {
    let Some(folder) = t.skills.as_deref() else {
        return vec![];
    };
    let paths: Vec<&str> = tool_skills(r, t)
        .iter()
        .filter_map(|s| s.locations.get(folder).and_then(|l| l.checkout.as_deref()))
        .collect();
    r.checkouts
        .iter()
        .filter(|c| paths.contains(&c.path.as_str()))
        .collect()
}

fn upstream_drift(c: &Checkout) -> Vec<Drift> {
    let mut out = vec![];
    let at = vec![c.name.clone()];
    if c.behind > 0 {
        out.push(Drift {
            path: at.clone(),
            what: format!(
                "{} behind {}",
                commits(c.behind),
                c.upstream.as_deref().unwrap_or("upstream")
            ),
            tone: Tone::Behind,
        });
    }
    if c.upstream.is_none() {
        out.push(Drift {
            path: at,
            what: "tracks no upstream".into(),
            tone: Tone::Plain,
        });
    }
    out
}

/// Whether `s` is selected in `~/.agents/skills` (the authoritative selection
/// folder when present) so other folders missing it are drift.
fn is_selected_in_authority(r: &Report, s: &Skill) -> bool {
    if r.folders.iter().any(|f| f.id == "agents") {
        link(s, "agents") == Some("linked")
    } else {
        s.links.values().any(|l| l == "linked")
    }
}

fn skill_drift(r: &Report, skills: &[&Skill], folder: &str) -> Vec<Drift> {
    let name_of = |path: Option<&str>| {
        r.checkouts
            .iter()
            .find(|c| Some(c.path.as_str()) == path)
            .map_or("upstream".to_string(), |c| c.name.clone())
    };
    skills
        .iter()
        .filter_map(|s| {
            let path = vec!["skills".to_string(), s.name.clone()];
            match link(s, folder) {
                Some("linked") => {
                    let behind = location_behind(s, folder);
                    (behind > 0).then(|| Drift {
                        path,
                        what: format!(
                            "{} behind {}",
                            commits(behind),
                            name_of(s.locations.get(folder).and_then(|l| l.checkout.as_deref()))
                        ),
                        tone: Tone::Behind,
                    })
                }
                Some("broken") => Some(Drift {
                    path,
                    what: "link leads nowhere".into(),
                    tone: Tone::Error,
                }),
                Some("copy") => None,
                _ => (folder != "agents" && is_selected_in_authority(r, s)).then(|| Drift {
                    path,
                    what: "not linked".into(),
                    tone: Tone::Unlinked,
                }),
            }
        })
        .collect()
}

/// Everything about a tool that needs the user.
pub fn tool_drift(r: &Report, t: &Tool) -> Vec<Drift> {
    if t.path.is_none() {
        return vec![Drift {
            path: vec!["cli".into()],
            what: "not installed".into(),
            tone: Tone::Plain,
        }];
    }
    let mut out = vec![];
    if t.signed_in == Some(false) {
        out.push(Drift {
            path: vec![t.command.clone()],
            what: "not signed in".into(),
            tone: Tone::Behind,
        });
    }
    for c in tool_checkouts(r, t) {
        out.extend(upstream_drift(c));
    }
    if let Some(folder) = &t.skills {
        out.extend(skill_drift(r, &tool_skills(r, t), folder));
    }
    for s in t.settings.iter().filter(|s| !s.present) {
        out.push(Drift {
            path: vec![s.path.clone()],
            what: "missing".into(),
            tone: Tone::Plain,
        });
    }
    out
}

/// The skills a checkout gives, in any folder.
pub fn checkout_skills<'a>(r: &'a Report, c: &Checkout) -> Vec<&'a Skill> {
    r.skills
        .iter()
        .filter(|s| {
            s.checkout.as_deref() == Some(c.path.as_str())
                || s.locations
                    .values()
                    .any(|l| l.checkout.as_deref() == Some(c.path.as_str()))
        })
        .collect()
}

/// Everything about a checkout that needs the user, in every folder.
pub fn checkout_drift(r: &Report, c: &Checkout) -> Vec<Drift> {
    let skills = checkout_skills(r, c);
    let mut out = upstream_drift(c);
    for f in &r.folders {
        for mut d in skill_drift(r, &skills, &f.id) {
            d.path[0] = f.path.clone();
            out.push(d);
        }
    }
    out
}

/// A tool's one-word state, as the rail and the versions table say it.
pub fn tool_state(_report: &Report, tool: &Tool) -> (String, Tone) {
    if tool.path.is_some() {
        ("available".into(), Tone::Ok)
    } else {
        ("not installed".into(), Tone::Plain)
    }
}

/// A checkout fetch failure is a sync problem, not a harness problem.
pub fn sync_failure(checkout: &Checkout) -> Option<String> {
    if checkout.fetch != "failed" {
        return None;
    }
    let message = checkout
        .fetch_error
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("git did not report a reason");
    Some(format!("Sync failed: {message}"))
}

/// The checkout's distance from upstream, in words.
pub fn upstream_words(c: &Checkout) -> String {
    let Some(up) = &c.upstream else {
        return "no upstream".into();
    };
    let mut counts = vec![];
    if c.behind > 0 {
        counts.push(format!("{} behind", c.behind));
    }
    if c.ahead > 0 {
        counts.push(format!("{} ahead", c.ahead));
    }
    let at = if counts.is_empty() {
        "level with".to_string()
    } else {
        counts.join(", ")
    };
    let when = match c.fetch.as_str() {
        "fetching" => "fetching…",
        "failed" => "last known",
        "fetched" => "just fetched",
        _ => "local refs",
    };
    format!("{at} {up} · {when}")
}

/// How one thing that needs the user is put right.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fix {
    /// Sync the checkout (fetch, fast-forward, run its setup if it has
    /// one) in a new session.
    Sync { path: String, setup: bool },
    /// Mirror the checkout's skills selected in ~/.agents/skills into other folders missing them.
    Link { path: String },
    /// Done by hand, as these words say.
    Words(String),
}

/// One thing that needs the user: a harness, or a checkout and the
/// skills it gives, with what is wrong and its fix.
#[derive(Clone, Debug, PartialEq)]
pub struct Off {
    /// What the harness or the checkout is called.
    pub subject: String,
    /// The checkout's path, for a checkout.
    pub checkout: Option<String>,
    pub what: String,
    /// The sync failure's words, when a sync failed.
    pub failure: Option<String>,
    pub tone: Tone,
    pub fix: Fix,
}

/// What `c` is called: its name, or its path where another in `all` has
/// that name too.
pub fn called<'a>(c: &'a Checkout, all: impl IntoIterator<Item = &'a Checkout>) -> &'a str {
    let is_twin = |x: &Checkout| x.name == c.name && x.path != c.path;
    match all.into_iter().any(is_twin) {
        true => &c.path,
        false => &c.name,
    }
}

fn names(list: &std::collections::BTreeSet<String>) -> String {
    list.iter().cloned().collect::<Vec<_>>().join(", ")
}

/// Everything in a report that needs the user, one line per harness
/// or checkout, worst first. Nothing when all is in order.
pub fn off(r: &Report) -> Vec<Off> {
    let mut out = vec![];
    for t in &r.tools {
        if t.path.is_some() && t.signed_in == Some(false) {
            out.push(Off {
                subject: t.name.clone(),
                checkout: None,
                what: "not signed in".into(),
                failure: None,
                tone: Tone::Behind,
                fix: Fix::Words(format!("Run {} and sign in", t.command)),
            });
        }
    }
    for c in &r.checkouts {
        let mut parts = vec![];
        let mut tone = Tone::Plain;
        let mut sync = false;
        let failure = sync_failure(c);
        if let Some(f) = &failure {
            parts.push(f.clone());
            tone = Tone::Error;
            sync = true;
        } else if c.behind > 0 {
            parts.push(format!(
                "{} behind {}",
                commits(c.behind),
                c.upstream.as_deref().unwrap_or("upstream")
            ));
            tone = Tone::Behind;
            sync = true;
        }
        let mut unlinked = std::collections::BTreeSet::new();
        let mut broken = std::collections::BTreeSet::new();
        for d in checkout_drift(r, c) {
            let Some(skill) = d.path.get(1).cloned() else {
                continue;
            };
            match d.tone {
                Tone::Unlinked => {
                    unlinked.insert(skill);
                }
                Tone::Error => {
                    broken.insert(skill);
                }
                _ => {}
            }
        }
        let mut by_hand: Vec<String> = vec![];
        if !unlinked.is_empty() {
            parts.push(format!(
                "{} not linked: {}",
                skills(unlinked.len()),
                names(&unlinked)
            ));
            if tone == Tone::Plain {
                tone = Tone::Unlinked;
            }
        }
        if !broken.is_empty() {
            parts.push(format!(
                "{} link{} nowhere: {}",
                broken.len(),
                if broken.len() == 1 {
                    " leads"
                } else {
                    "s lead"
                },
                names(&broken)
            ));
            tone = Tone::Error;
            by_hand.push("remove or relink the broken links".into());
        }
        if parts.is_empty() {
            continue;
        }
        let fix = if sync {
            Fix::Sync {
                path: c.path.clone(),
                setup: c.setup.is_some(),
            }
        } else if !unlinked.is_empty() {
            Fix::Link {
                path: c.path.clone(),
            }
        } else {
            let words = by_hand.join(", then ");
            let mut first = words.chars();
            Fix::Words(match first.next() {
                Some(c) => c.to_uppercase().chain(first).collect(),
                None => words,
            })
        };
        out.push(Off {
            subject: called(c, &r.checkouts).to_owned(),
            checkout: Some(c.path.clone()),
            what: parts.join("; "),
            failure,
            tone,
            fix,
        });
    }
    let rank = |t: Tone| match t {
        Tone::Error => 0,
        Tone::Behind | Tone::Unlinked => 1,
        Tone::Plain => 2,
        Tone::Ok => 3,
    };
    out.sort_by_key(|o| rank(o.tone));
    out
}

/// A checkout's state in a word or two for the list, when it is off.
pub fn checkout_word(r: &Report, c: &Checkout) -> Option<(String, Tone)> {
    if sync_failure(c).is_some() {
        return Some(("sync failed".into(), Tone::Error));
    }
    let drift = checkout_drift(r, c);
    if drift.iter().any(|d| d.tone == Tone::Error) {
        return Some(("broken link".into(), Tone::Error));
    }
    if c.behind > 0 {
        return Some((format!("{} behind", c.behind), Tone::Behind));
    }
    let unlinked: std::collections::BTreeSet<&String> = drift
        .iter()
        .filter(|d| d.tone == Tone::Unlinked)
        .filter_map(|d| d.path.get(1))
        .collect();
    (!unlinked.is_empty()).then(|| (format!("{} not linked", unlinked.len()), Tone::Unlinked))
}

/// What the list has chosen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Chosen {
    /// What is off across the agents, with its fixes.
    Overview,
    Tool(String),
    /// A checkout by path: the same checkout on every device.
    Checkout(String),
}

/// A fix of a checkout the page asked a node for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Asked {
    Sync,
    Link,
}

/// What a sync or a link answered.
#[derive(Clone, Debug, PartialEq)]
pub enum Synced {
    Started {
        checkout: String,
        session: String,
    },
    /// The checkout's skills were linked: how many links were made.
    Linked {
        checkout: String,
        links: usize,
    },
    Refused {
        checkout: String,
        /// `None` when it may have been done all the same.
        code: Option<String>,
        why: String,
    },
}

pub struct HarnessState {
    /// Each node's last report; it stays as last known when the node goes.
    pub reports: BTreeMap<String, Report>,
    pub frame_errors: BTreeMap<(String, u8), String>,
    pub chosen: Chosen,
    /// Syncs and links on their way: node, checkout path, which.
    asked: HashSet<(String, String, Asked)>,
}

impl Default for HarnessState {
    fn default() -> Self {
        Self {
            reports: BTreeMap::new(),
            frame_errors: BTreeMap::new(),
            chosen: Chosen::Overview,
            asked: HashSet::new(),
        }
    }
}

impl HarnessState {
    /// The link to `node` is open, and its hello says why its agents are
    /// closed, or nothing when they are not: a closed one sends no report.
    pub fn set_closed(&mut self, node: &str, why: Option<String>) {
        let key = (node.to_owned(), REPORT);
        match why {
            Some(why) => self.frame_errors.insert(key, why),
            None => self.frame_errors.remove(&key),
        };
    }

    /// The app no longer follows `node`: nothing of it shows.
    pub fn forget(&mut self, node: &str) {
        self.reports.remove(node);
        self.frame_errors.retain(|(at, _), _| at != node);
    }

    /// A frame of the channel from `node`. Returns a sync's outcome to say.
    pub fn frame(&mut self, node: &str, kind: u8, body: &[u8]) -> Option<Option<Synced>> {
        let key = (node.to_owned(), kind);
        match self.read_frame(node, kind, body) {
            Ok(result) => {
                if result.is_some() {
                    self.frame_errors.remove(&key);
                }
                result
            }
            Err(error) => {
                log::warn!("Harness frame {kind:#04x} from {node} did not read: {error}");
                self.frame_errors.insert(
                    key,
                    format!(
                        "The node sent agents data this app cannot read: {error}. Update the app."
                    ),
                );
                Some(None)
            }
        }
    }

    fn read_frame(
        &mut self,
        node: &str,
        kind: u8,
        body: &[u8],
    ) -> serde_json::Result<Option<Option<Synced>>> {
        match kind {
            REPORT => {
                let r = serde_json::from_slice::<Report>(body)?;
                self.reports.insert(node.to_string(), r);
                Ok(Some(None))
            }
            _ => Ok(None),
        }
    }

    /// Asks for `fix` of `checkout` on `node`: false while one is on its way.
    pub fn ask(&mut self, fix: Asked, node: &str, checkout: &str) -> bool {
        self.asked
            .insert((node.to_string(), checkout.to_string(), fix))
    }

    /// Is `fix` of this checkout on this node on its way?
    pub fn asked(&self, fix: Asked, node: &str, checkout: &str) -> bool {
        self.asked
            .contains(&(node.to_string(), checkout.to_string(), fix))
    }

    /// The node answered `fix` of `checkout`: a sync with the session it
    /// runs in, a link with how many links it made.
    pub fn answered(
        &mut self,
        fix: Asked,
        node: &str,
        checkout: &str,
        answer: Result<Synced, NotConfirmed>,
    ) -> Synced {
        self.asked
            .remove(&(node.to_string(), checkout.to_string(), fix));
        answer.unwrap_or_else(|error| Synced::Refused {
            checkout: checkout.to_string(),
            code: error.not_done().map(|e| e.code.clone()),
            why: error.said(""),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report() -> Report {
        serde_json::from_str(
            r#"{"home_dir":"~",
 "folders":[{"id":"claude","path":"~/.claude/skills"},{"id":"agents","path":"~/.agents/skills"}],
 "tools":[{"id":"claude","name":"Claude Code","command":"claude","path":"~/.local/bin/claude",
           "version":"2.1.318","skills":"claude","signed_in":true,"credentials_present":true,
           "settings":[{"path":"~/.claude/settings.json","present":true}]},
          {"id":"gh","name":"GitHub CLI","command":"gh","signed_in":null,"settings":[]}],
 "checkouts":[{"name":"agent-kit","path":"~/agent-kit","branch":"main","commit":"1a2b3c4",
               "subject":"s","upstream":"origin/main","setup":"install.sh",
               "fetch":"fetched","ahead":0,"behind":2,"dirty":false}],
 "skills":[{"name":"handoff","source":"~/agent-kit/skills/handoff","checkout":"~/agent-kit","behind":1,
            "links":{"claude":"missing","agents":"linked"},
            "locations":{"agents":{"state":"linked","checkout":"~/agent-kit","behind":1}}},
           {"name":"lost","checkout":"~/agent-kit","behind":0,
            "links":{"claude":"broken"},"locations":{"claude":{"state":"broken","behind":0}}}]}"#,
        )
        .unwrap()
    }

    #[test]
    fn reads_a_tools_drift_as_the_node_ui_does() {
        let mut r = report();
        r.skills[0].links.insert("claude".into(), "linked".into());
        r.skills[0].locations.insert(
            "claude".into(),
            Location {
                state: "linked".into(),
                source: None,
                checkout: Some("~/agent-kit".into()),
                behind: 1,
            },
        );
        let claude = &r.tools[0];
        let drift: Vec<String> = tool_drift(&r, claude)
            .iter()
            .map(|d| format!("{} {}", d.path.join(" › "), d.what))
            .collect();
        assert_eq!(
            drift,
            vec![
                "agent-kit 2 commits behind origin/main",
                "skills › handoff 1 commit behind agent-kit",
                "skills › lost link leads nowhere",
            ]
        );
        assert_eq!(tool_state(&r, claude), ("available".into(), Tone::Ok));
        assert_eq!(
            tool_state(&r, &r.tools[1]),
            ("not installed".into(), Tone::Plain)
        );
    }

    #[test]
    fn reads_a_checkouts_drift_in_every_folder() {
        let r = report();
        let words: Vec<String> = checkout_drift(&r, &r.checkouts[0])
            .iter()
            .map(|d| format!("{} {}", d.path.join(" › "), d.what))
            .collect();
        assert_eq!(
            words,
            vec![
                "agent-kit 2 commits behind origin/main",
                "~/.claude/skills › handoff not linked",
                "~/.claude/skills › lost link leads nowhere",
                "~/.agents/skills › handoff 1 commit behind agent-kit",
            ]
        );
        assert_eq!(
            upstream_words(&r.checkouts[0]),
            "2 behind origin/main · just fetched"
        );
    }

    #[test]
    fn what_is_off_is_one_line_per_checkout_with_its_fix() {
        let mut r = report();
        let off = off(&r);
        assert_eq!(off.len(), 1, "{off:?}");
        let kit = &off[0];
        assert_eq!(kit.subject, "agent-kit");
        assert_eq!(
            kit.what,
            "2 commits behind origin/main; 1 skill not linked: handoff; 1 link leads nowhere: lost"
        );
        assert_eq!(kit.tone, Tone::Error);
        assert_eq!(
            kit.fix,
            Fix::Sync {
                path: "~/agent-kit".into(),
                setup: true
            }
        );
        assert_eq!(
            checkout_word(&r, &r.checkouts[0]),
            Some(("broken link".into(), Tone::Error))
        );

        // Level, agents-selected link missing from claude: Link, with or without a setup.
        r.checkouts[0].behind = 0;
        r.skills.truncate(1);
        let link = Fix::Link {
            path: "~/agent-kit".into(),
        };
        let off = super::off(&r);
        assert_eq!(off[0].what, "1 skill not linked: handoff");
        assert_eq!(off[0].fix, link);
        r.checkouts[0].setup = None;
        assert_eq!(super::off(&r)[0].fix, link);

        // A harness that is not signed in says how to sign in.
        r.tools[0].signed_in = Some(false);
        r.skills[0].links.insert("claude".into(), "linked".into());
        let off = super::off(&r);
        assert_eq!(off.len(), 1, "{off:?}");
        assert_eq!(off[0].subject, "Claude Code");
        assert_eq!(off[0].fix, Fix::Words("Run claude and sign in".into()));
    }

    #[test]
    fn unselected_checkout_skills_are_not_reported_as_drift_or_needing_link() {
        let mut r = report();
        r.checkouts[0].behind = 0;
        r.skills.truncate(1);
        r.skills[0].links.insert("claude".into(), "linked".into());
        r.skills[0].locations.get_mut("agents").unwrap().behind = 0;
        // Unselected skill in the checkout (missing in both agents and claude).
        let unselected = Skill {
            name: "swarm-brief".into(),
            source: Some("~/agent-kit/skills/swarm-brief".into()),
            checkout: Some("~/agent-kit".into()),
            links: [
                ("claude".into(), "missing".into()),
                ("agents".into(), "missing".into()),
            ]
            .into(),
            ..Skill::default()
        };
        // Claude-only skill not selected in ~/.agents/skills.
        let claude_only = Skill {
            name: "claude-only".into(),
            source: Some("~/agent-kit/skills/claude-only".into()),
            checkout: Some("~/agent-kit".into()),
            links: [
                ("claude".into(), "linked".into()),
                ("agents".into(), "missing".into()),
            ]
            .into(),
            ..Skill::default()
        };
        r.skills.push(unselected);
        r.skills.push(claude_only);

        assert!(checkout_drift(&r, &r.checkouts[0]).is_empty());
        assert!(tool_drift(&r, &r.tools[0]).is_empty());
        assert!(off(&r).is_empty());
        assert_eq!(checkout_word(&r, &r.checkouts[0]), None);
    }

    #[test]
    fn missing_links_are_not_reported_as_behind() {
        let mut r = report();
        r.checkouts[0].behind = 0;
        r.skills.truncate(1);
        // Another linked skill establishes which checkout this folder uses.
        let mut linked = r.skills[0].clone();
        linked.name = "other".into();
        linked.links.insert("claude".into(), "linked".into());
        linked.locations.insert(
            "claude".into(),
            Location {
                state: "linked".into(),
                source: None,
                checkout: Some("~/agent-kit".into()),
                behind: 0,
            },
        );
        r.skills.push(linked);
        assert_eq!(tool_state(&r, &r.tools[0]), ("available".into(), Tone::Ok));
        assert_eq!(
            checkout_drift(&r, &r.checkouts[0])
                .iter()
                .filter(|d| d.tone == Tone::Unlinked)
                .count(),
            1
        );
        assert!(
            !tool_drift(&r, &r.tools[0])
                .iter()
                .any(|d| d.tone == Tone::Behind)
        );
    }

    #[test]
    fn a_failed_fetch_is_one_checkout_failure_not_a_harness_failure() {
        let mut r = report();
        r.checkouts[0].fetch = "failed".into();
        r.checkouts[0].fetch_error = Some("fatal: could not read Username".into());
        for tool in &r.tools {
            assert!(
                !tool_drift(&r, tool)
                    .iter()
                    .any(|drift| drift.what.contains("fetch failed"))
            );
        }
        assert_eq!(tool_state(&r, &r.tools[0]), ("available".into(), Tone::Ok));
        assert_eq!(
            sync_failure(&r.checkouts[0]).as_deref(),
            Some("Sync failed: fatal: could not read Username")
        );
        assert!(
            !checkout_drift(&r, &r.checkouts[0])
                .iter()
                .any(|drift| drift.what.contains("fetch failed"))
        );
        assert!(!upstream_words(&r.checkouts[0]).contains("failed"));
    }

    #[test]
    fn a_local_report_does_not_claim_a_fetch() {
        let mut report = report();
        report.checkouts[0].fetch = "local".into();
        assert!(upstream_words(&report.checkouts[0]).ends_with("local refs"));
    }

    #[test]
    fn a_fix_is_asked_once_until_its_answer_settles_it() {
        let mut a = HarnessState::default();
        assert!(a.ask(Asked::Sync, "n1", "~/agent-kit"));
        assert!(!a.ask(Asked::Sync, "n1", "~/agent-kit"), "on its way");
        assert!(a.asked(Asked::Sync, "n1", "~/agent-kit"));
        assert!(!a.asked(Asked::Link, "n1", "~/agent-kit"));
        let started = Synced::Started {
            checkout: "~/agent-kit".into(),
            session: "sync-agent-kit".into(),
        };
        assert_eq!(
            a.answered(Asked::Sync, "n1", "~/agent-kit", Ok(started.clone())),
            started
        );
        assert!(!a.asked(Asked::Sync, "n1", "~/agent-kit"));
        assert!(a.ask(Asked::Link, "n1", "~/agent-kit"));
        let refused = a.answered(
            Asked::Link,
            "n1",
            "~/agent-kit",
            Err(ahjo_core::Error::new(FAILED, "not a checkout").into()),
        );
        assert_eq!(
            refused,
            Synced::Refused {
                checkout: "~/agent-kit".into(),
                code: Some(FAILED.into()),
                why: "not a checkout".into()
            }
        );
        assert!(!a.asked(Asked::Link, "n1", "~/agent-kit"));
    }

    #[test]
    fn an_unreadable_report_sets_an_error_until_one_reads() {
        let mut agents = HarnessState::default();
        agents.frame("node", REPORT, b"{");
        assert_eq!(agents.frame_errors.len(), 1);
        assert!(
            agents
                .frame_errors
                .values()
                .all(|error| error.starts_with("The node sent agents data this app cannot read:"))
        );
        agents.frame("node", REPORT, &serde_json::to_vec(&report()).unwrap());
        assert!(agents.frame_errors.is_empty());
    }
}
