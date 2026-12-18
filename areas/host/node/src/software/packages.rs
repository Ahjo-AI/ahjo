//! What the package managers say is behind: apt's upgradable packages,
//! Homebrew's outdated formulae and npm's globals behind their latest.

use std::time::Duration;

use ahjo_host_contract::software::{
    AptUpdate, AptUpdates, BrewFormula, BrewOutdated, NpmBehind, NpmPackage, Probed,
};
use serde::Deserialize;

use super::run::{Env, output};

/// apt only reads its lists.
const APT: Duration = Duration::from_secs(30);
/// Homebrew reads its own formulae; npm asks its registry.
const BREW: Duration = Duration::from_secs(60);
const NPM: Duration = Duration::from_secs(60);

pub(crate) async fn apt_updates(env: &Env) -> Probed<AptUpdates> {
    let Some(apt) = env.find("apt") else {
        return Probed::NotRead("no apt on PATH".into());
    };
    let ran = match output(
        env.command(apt, &["list", "--upgradable"]),
        "apt",
        APT,
        env.private(),
    )
    .await
    {
        Ok(ran) if ran.code == Some(0) => ran,
        Ok(ran) => return Probed::NotRead(ran.failure("apt")),
        Err(e) => return Probed::NotRead(e),
    };
    let packages: Vec<AptUpdate> = ran.stdout.lines().filter_map(apt_line).collect();
    Probed::Read(AptUpdates {
        security: packages.iter().filter(|p| p.is_security).count(),
        packages,
    })
}

/// One line of `apt list --upgradable`:
/// `name/noble-updates,noble-security 1.2-3 amd64 [upgradable from: 1.2-2]`.
fn apt_line(line: &str) -> Option<AptUpdate> {
    let (name, rest) = line.split_once('/')?;
    let mut words = rest.split_whitespace();
    let origins = words.next()?;
    let available = words.next()?;
    let installed = rest
        .split_once("[upgradable from: ")?
        .1
        .trim_end()
        .strip_suffix(']')?;
    Some(AptUpdate {
        package: name.to_owned(),
        installed: installed.to_owned(),
        available: available.to_owned(),
        is_security: origins.split(',').any(|o| o.ends_with("-security")),
    })
}

pub(crate) async fn brew_outdated(env: &Env) -> Probed<BrewOutdated> {
    let Some(brew) = env.find("brew") else {
        return Probed::NotRead("no brew on PATH".into());
    };
    let ran = match output(
        env.command(brew, &["outdated", "--json=v2"]),
        "brew outdated",
        BREW,
        env.private(),
    )
    .await
    {
        Ok(ran) if ran.code == Some(0) => ran,
        Ok(ran) => return Probed::NotRead(ran.failure("brew outdated")),
        Err(e) => return Probed::NotRead(e),
    };
    #[derive(Deserialize)]
    struct Outdated {
        #[serde(default)]
        formulae: Vec<Formula>,
    }
    #[derive(Deserialize)]
    struct Formula {
        name: String,
        #[serde(default)]
        installed_versions: Vec<String>,
        current_version: String,
        #[serde(default)]
        pinned: bool,
    }
    match serde_json::from_str::<Outdated>(&ran.stdout) {
        Ok(outdated) => Probed::Read(BrewOutdated {
            formulae: outdated
                .formulae
                .into_iter()
                .map(|f| BrewFormula {
                    installed: f.installed_versions.last().cloned().unwrap_or_default(),
                    name: f.name,
                    available: f.current_version,
                    is_pinned: f.pinned,
                })
                .collect(),
        }),
        Err(e) => Probed::NotRead(format!("brew outdated: unreadable answer: {e}")),
    }
}

pub(crate) async fn npm_behind(env: &Env) -> Probed<NpmBehind> {
    let Some(npm) = env.find("npm") else {
        return Probed::NotRead("no npm on PATH".into());
    };
    let ran = match output(
        env.command(npm, &["outdated", "--global", "--json"]),
        "npm outdated",
        NPM,
        env.private(),
    )
    .await
    {
        // npm exits 1 when something is behind, and says what on stdout.
        Ok(ran) if matches!(ran.code, Some(0 | 1)) && !ran.stdout.trim().is_empty() => ran,
        Ok(ran) if ran.code == Some(0) => return Probed::Read(NpmBehind::default()),
        Ok(ran) => return Probed::NotRead(ran.failure("npm outdated")),
        Err(e) => return Probed::NotRead(e),
    };
    #[derive(Deserialize)]
    struct Behind {
        current: Option<String>,
        latest: Option<String>,
    }
    let listed: std::collections::BTreeMap<String, serde_json::Value> =
        match serde_json::from_str(&ran.stdout) {
            Ok(listed) => listed,
            Err(e) => return Probed::NotRead(format!("npm outdated: unreadable answer: {e}")),
        };
    // npm's own failure, not a package called `error`, which has versions.
    if let Some(error) = listed.get("error")
        && error.get("current").is_none()
    {
        let summary = error
            .get("summary")
            .and_then(|s| s.as_str())
            .unwrap_or("an error");
        return Probed::NotRead(format!("npm outdated: {summary}"));
    }
    Probed::Read(NpmBehind {
        packages: listed
            .into_iter()
            .filter_map(|(name, behind)| {
                let behind: Behind = serde_json::from_value(behind).ok()?;
                Some(NpmPackage {
                    name,
                    installed: behind.current.unwrap_or_default(),
                    latest: behind.latest.unwrap_or_default(),
                })
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apt_lines_say_their_versions_and_security_origin() {
        let update = apt_line(
            "dirmngr/noble-updates,noble-security 2.4.4-2ubuntu17.7 amd64 [upgradable from: 2.4.4-2ubuntu17.6]",
        )
        .unwrap();
        assert_eq!(update.package, "dirmngr");
        assert_eq!(update.available, "2.4.4-2ubuntu17.7");
        assert_eq!(update.installed, "2.4.4-2ubuntu17.6");
        assert!(update.is_security);
        let docker = apt_line(
            "docker-ce/noble 5:29.10.2-1~ubuntu.24.04~noble amd64 [upgradable from: 5:29.8.2-1~ubuntu.24.04~noble]",
        )
        .unwrap();
        assert!(!docker.is_security);
        assert!(apt_line("Listing...").is_none());
    }
}
