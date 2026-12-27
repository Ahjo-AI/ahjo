//! Where the app looks for the brain, and what it keeps between launches.
//!
//! - The brain: this machine's, which [`crate::brain`] finds; or, with
//!   `--from <url>` (`BRAIN_FROM`, `from` in the settings, which the Windows
//!   installer writes), or one of Ahjo Swarm's nodes chosen in the app,
//!   another machine's.
//! - The cache: what was last read of the brain, where the sky placed its
//!   systems, and drafts, in `%LOCALAPPDATA%\ahjo-brain` on Windows and
//!   `$XDG_CACHE_HOME/ahjo-brain` (or `~/.cache/ahjo-brain`) elsewhere;
//!   `AHJO_BRAIN_CACHE` moves it. It holds what the brain holds, so it stays
//!   on this machine.
//! - The app's own settings (its theme): `brain.json` beside Swarm's
//!   `app.json` and Desk's `desk.json`, in `%APPDATA%\Ahjo` on Windows and
//!   `$XDG_CONFIG_HOME/ahjo` (or `~/.config/ahjo`) elsewhere;
//!   `AHJO_BRAIN_CONFIG` names the file. The first start after the move
//!   carries over the old `ahjo-brain/settings.json`. Until a theme is
//!   chosen here, the one chosen in Ahjo Swarm is drawn.
//! - `--profile <name>` is a second Brain beside the main one: its settings
//!   and log are in `brain-profiles/<name>/` beside `brain.json`, its cache
//!   in `profiles/<name>/` in the main one's. A pin of it carries only its
//!   name, so another machine's brain goes in its settings, as `from`.

use crate::brain::Remote;
use ahjo_app_kit::Error;
use ahjo_app_kit::profile::{self, Profile};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

/// Brain as its profiles name it: `brain-profiles/<name>/brain.json`,
/// `ahjo-brain-<name>`.
pub const APP: profile::App = profile::App {
    id: "brain",
    title: "Ahjo Brain",
};

/// Which Brain this launch opens, and where it keeps what is its own.
pub struct Launch {
    pub profile: Profile,
    /// None when it keeps nothing.
    pub settings: Option<PathBuf>,
    /// A profile's is a folder of its own in the main one's.
    pub cache: Option<PathBuf>,
    /// The command line names no profile it can open; `notice` says why.
    pub refused: bool,
    pub notice: Option<Error>,
}

impl Launch {
    pub fn read(args: &[String]) -> Self {
        // Only the main Brain has settings from before the move.
        let settings = |profile: &Profile| match profile {
            Profile::Main => settings_path_moved(),
            Profile::Named(_) => (settings_path(), None),
        };
        Self::read_in(args, settings, cache())
    }

    /// The command line `args`, with the main Brain's settings file from
    /// `main` and its cache at `cache`. A `--profile` that names none, is
    /// mistyped or comes twice keeps nothing and says so: it would
    /// otherwise open on the main Brain's files.
    fn read_in(
        args: &[String],
        main: impl FnOnce(&Profile) -> (Option<PathBuf>, Option<Error>),
        cache: Option<PathBuf>,
    ) -> Self {
        let profile = match profile_asked(args) {
            Ok(profile) => profile,
            Err(e) => {
                return Launch {
                    profile: Profile::Main,
                    settings: None,
                    cache: None,
                    refused: true,
                    notice: Some(e),
                };
            }
        };
        let (settings, notice) = main(&profile);
        Launch {
            settings: settings.map(|main| profile.settings(&APP, &main)),
            cache: cache.map(|main| match &profile {
                Profile::Main => main,
                Profile::Named(name) => main.join("profiles").join(name),
            }),
            profile,
            refused: false,
            notice,
        }
    }
}

/// The profile `args` name. No other flag of Brain's starts with `--p`, so
/// one that does and is not `--profile` is it mistyped.
fn profile_asked(args: &[String]) -> Result<Profile, Error> {
    let asked: Vec<_> = args.iter().filter(|a| a.starts_with("--p")).collect();
    match asked[..] {
        [] => Ok(Profile::Main),
        [flag] if flag == "--profile" => {
            let name = arg(args, flag).filter(|name| !name.starts_with("--"));
            Profile::named(&name.unwrap_or_default())
        }
        _ => Err(Error::new(
            "argument_unread",
            "Brain takes --profile <name> once. Nothing is kept until it is started with that",
        )),
    }
}

/// Where what was read of a brain is kept.
pub fn cache() -> Option<PathBuf> {
    std::env::var_os("AHJO_BRAIN_CACHE")
        .map(PathBuf::from)
        .or_else(default_cache)
}

/// The other machine asked for: `--from <node url>`, else `BRAIN_FROM`,
/// else the settings' `from`, named by its host: `rig` for
/// `http://rig.tail1.ts.net:7300`. Kept in the settings, it holds however
/// the app is started, from a shortcut or a taskbar pin of the bare exe. A
/// profile does not take `BRAIN_FROM`, which is the same for every window.
pub fn asked_from(args: &[String], settings: &Settings, profile: &Profile) -> Option<Remote> {
    let shared = || std::env::var("BRAIN_FROM").ok();
    let url = arg(args, "--from")
        .or_else(|| (*profile == Profile::Main).then(shared).flatten())
        .or_else(|| settings.from.clone())?;
    Some(Remote {
        name: host_name(&url),
        url,
    })
}

fn host_name(url: &str) -> String {
    let host = url.trim_start_matches("http://");
    let host = host.split([':', '/']).next().unwrap_or(host);
    if host.parse::<std::net::IpAddr>().is_ok() {
        return host.to_string();
    }
    host.split('.').next().unwrap_or(host).to_string()
}

fn default_cache() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
    };
    base.map(|b| b.join("ahjo-brain"))
}

/// What the app remembers of its own choices, kept in their file as the
/// kit keeps every app's (`settings_file`); what it holds that this app
/// does not know is kept.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The theme's direction, by its key: `night`, `saga` or `signal`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub theme: String,
    /// The reader's body size as zoomed; none is its own size.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reader_text: Option<f32>,
    /// The whole app's size in percent (`zoom::app`), once zoomed here;
    /// none opens at Ahjo Swarm's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_size: Option<u16>,
    /// The other machine the brain is read from on every start, as the
    /// address of its node or its Ahjo Brain; none is this one's brain.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(flatten)]
    pub rest: serde_json::Map<String, serde_json::Value>,
}

/// `AHJO_BRAIN_CONFIG`, else `brain.json` in the folder of Ahjo Swarm's
/// `app.json` and Desk's `desk.json` (`%APPDATA%\Ahjo`, or
/// `$XDG_CONFIG_HOME/ahjo`).
pub fn settings_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("AHJO_BRAIN_CONFIG") {
        return Some(p.into());
    }
    ahjo_app_kit::settings::path().map(|p| p.with_file_name("brain.json"))
}

/// Where Brain kept its settings before they moved beside Swarm's and
/// Desk's: `settings.json` in its own `ahjo-brain` folder.
fn former_settings_path() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    };
    base.map(|b| b.join("ahjo-brain").join("settings.json"))
}

/// The settings file to use now. A file at the former place moves to the
/// new one once: read, written whole, and only then removed. Nothing is
/// moved over a file already at the new place, or when `AHJO_BRAIN_CONFIG`
/// names the file. A move that fails leaves the old file in use for this
/// launch, and the error says why; the next launch tries again.
pub fn settings_path_moved() -> (Option<PathBuf>, Option<Error>) {
    let path = settings_path();
    if std::env::var_os("AHJO_BRAIN_CONFIG").is_some() {
        return (path, None);
    }
    let (Some(new), Some(old)) = (path.clone(), former_settings_path()) else {
        return (path, None);
    };
    match move_settings(&old, &new) {
        Ok(_) => (path, None),
        Err(e) => (Some(old), Some(e)),
    }
}

/// Moves the settings at `old` to `new` unless `new` exists or `old` does
/// not; whether it did.
fn move_settings(old: &Path, new: &Path) -> Result<bool, Error> {
    let fail = |what: &str, at: &Path, e: std::io::Error| {
        Error::new(
            "settings_not_moved",
            format!(
                "Brain's settings could not be moved to {}: {what} {}: {e}",
                new.display(),
                at.display()
            ),
        )
    };
    if new.exists() || !old.exists() {
        return Ok(false);
    }
    let text = std::fs::read(old).map_err(|e| fail("reading", old, e))?;
    if let Some(dir) = new.parent() {
        std::fs::create_dir_all(dir).map_err(|e| fail("making", dir, e))?;
    }
    let part = new.with_extension("json.part");
    std::fs::write(&part, &text).map_err(|e| fail("writing", &part, e))?;
    std::fs::rename(&part, new).map_err(|e| fail("writing", new, e))?;
    std::fs::remove_file(old).map_err(|e| fail("removing", old, e))?;
    // The old folder goes with it when nothing else is in it.
    if let Some(dir) = old.parent() {
        let _ = std::fs::remove_dir(dir);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ahjo-brain-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn settings_move_beside_swarms_once_and_the_old_file_goes_after_the_write() {
        let home = scratch("moves");
        let (old, new) = (
            home.join("ahjo-brain").join("settings.json"),
            home.join("Ahjo").join("brain.json"),
        );
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, r#"{"from":"http://rig:7300","theme":"night"}"#).unwrap();
        assert!(move_settings(&old, &new).unwrap());
        assert_eq!(
            std::fs::read_to_string(&new).unwrap(),
            r#"{"from":"http://rig:7300","theme":"night"}"#
        );
        assert!(!old.exists(), "the old file is gone");
        assert!(!old.parent().unwrap().exists(), "so is its empty folder");
        // A second start finds nothing to move, and moves nothing over a file.
        assert!(!move_settings(&old, &new).unwrap());
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, "{}").unwrap();
        assert!(!move_settings(&old, &new).unwrap());
        assert!(old.exists(), "an old file beside a new one stays untouched");
        assert!(std::fs::read_to_string(&new).unwrap().contains("rig"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_move_that_cannot_write_keeps_the_old_file_and_says_so() {
        let home = scratch("keeps");
        let old = home.join("ahjo-brain").join("settings.json");
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, "{}").unwrap();
        // The new place's folder is a file: nothing can be written there.
        let blocked = home.join("Ahjo");
        std::fs::write(&blocked, "").unwrap();
        let err = move_settings(&old, &blocked.join("brain.json")).unwrap_err();
        assert_eq!(err.code, "settings_not_moved");
        assert!(old.exists(), "the old file is removed only after the write");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_profile_keeps_its_own_settings_and_cache() {
        let read = |words: &[&str]| {
            let args: Vec<String> = words.iter().map(|w| w.to_string()).collect();
            let main = |_: &Profile| (Some(PathBuf::from("c/brain.json")), None);
            Launch::read_in(&args, main, Some("k".into()))
        };
        let main = read(&["ahjo-brain", "--search", "x"]);
        assert_eq!(main.profile, Profile::Main);
        assert_eq!(main.settings, Some("c/brain.json".into()));
        assert_eq!(main.cache, Some("k".into()));

        let side = read(&["ahjo-brain", "--profile", "side"]);
        assert_eq!(side.profile, Profile::Named("side".into()));
        assert_eq!(
            side.settings,
            Some("c/brain-profiles/side/brain.json".into())
        );
        assert_eq!(side.cache, Some("k/profiles/side".into()));
        assert_eq!(side.profile.app_identity(&APP), "io.ahjo.brain.side");
        assert_eq!(side.profile.title(&APP), "Ahjo Brain · side");

        let bad: [&[&str]; 6] = [
            &["--profile"],
            &["--profile", "../x"],
            &["--profile", "--open"],
            &["--profile=side"],
            &["--profil", "side"],
            &["--profile", "a", "--profile", "b"],
        ];
        for bad in bad {
            let args: Vec<String> = bad.iter().map(|w| w.to_string()).collect();
            let main = |_: &Profile| panic!("{bad:?} looks for the main settings");
            let launch = Launch::read_in(&args, main, Some("k".into()));
            assert_eq!((launch.settings, launch.cache), (None, None), "{bad:?}");
            assert!(launch.refused && launch.notice.is_some(), "{bad:?}");
        }
    }

    #[test]
    fn another_machine_is_named_by_its_host() {
        assert_eq!(host_name("http://rig.tail1.ts.net:7300"), "rig");
        assert_eq!(host_name("http://100.64.0.2:7300"), "100.64.0.2");
        assert_eq!(host_name("rig:7300"), "rig");
    }

    #[test]
    fn the_settings_name_the_other_machine_when_the_launch_does_not() {
        let kept = Settings {
            from: Some("http://rig.tail1.ts.net:7300".into()),
            ..Settings::default()
        };
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        if std::env::var_os("BRAIN_FROM").is_none() {
            let bare = asked_from(&args(&["ahjo-brain"]), &kept, &Profile::Main).unwrap();
            assert_eq!(
                (bare.name.as_str(), bare.url.as_str()),
                ("rig", "http://rig.tail1.ts.net:7300")
            );
            assert!(
                asked_from(&args(&["ahjo-brain"]), &Settings::default(), &Profile::Main).is_none()
            );
        }
        let asked = asked_from(
            &args(&["ahjo-brain", "--from", "http://box:7300"]),
            &kept,
            &Profile::Main,
        )
        .unwrap();
        assert_eq!(asked.url, "http://box:7300");
    }

    #[test]
    fn settings_keep_what_they_do_not_know() {
        use ahjo_app_kit::settings_file::{read, text, write};
        let dir = std::env::temp_dir().join(format!("ahjo-brain-settings-{}", std::process::id()));
        let path = dir.join("settings.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, r#"{"theme":"saga","later":1}"#).unwrap();
        let (mut s, _) = read::<Settings>(&path).unwrap().unwrap();
        assert_eq!(s.theme, "saga");
        assert_eq!(s.reader_text, None);
        s.theme = "signal".into();
        s.reader_text = Some(18.5);
        s.app_size = Some(115);
        write(&path, &text(&s)).unwrap();
        let (back, _) = read::<Settings>(&path).unwrap().unwrap();
        assert_eq!(back.theme, "signal");
        assert_eq!(back.reader_text, Some(18.5));
        assert_eq!(back.app_size, Some(115));
        assert_eq!(back.rest["later"], 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
