//! Which window of an app this is, for an app that opens more than once on
//! one computer, each window kept apart from the others.

use crate::Error;
use std::path::{Path, PathBuf};

/// An app that takes `--profile`.
pub struct App {
    /// Its short name, in its files, folders and ids: `desk`.
    pub id: &'static str,
    /// Its window's title.
    pub title: &'static str,
}

/// The main window keeps the app's own settings file; a profile, named at
/// the start by `--profile <name>`, is a second window for work kept to the
/// side: its own folder `<app>-profiles/<name>/` beside that file, its own
/// title, and its own app id, so the taskbar shows it apart from the main
/// one. A Windows shortcut names it on its command line, where it cannot
/// set a variable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Profile {
    Main,
    Named(String),
}

impl Profile {
    /// The profile `name` names: lowercase letters, digits and `-`, so it
    /// is the same folder and app id on every system, and no name Windows
    /// keeps for a device (`con`, `nul`, `com1`), which is no folder there.
    pub fn named(name: &str) -> Result<Self, Error> {
        let device = ["con", "prn", "aux", "nul"].contains(&name)
            || (name.len() == 4
                && (name.starts_with("com") || name.starts_with("lpt"))
                && name.ends_with(|c: char| ('1'..='9').contains(&c)));
        let fits = !name.is_empty()
            && name.len() <= 40
            && !device
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if fits {
            Ok(Self::Named(name.to_string()))
        } else {
            Err(Error::new(
                "profile_unnamed",
                format!(
                    "--profile {name:?} names no profile: up to 40 lowercase letters, \
                     digits and -, not a device name such as con or nul. Nothing is \
                     kept until it is started with one"
                ),
            ))
        }
    }

    /// Its settings file, given the main window's at `main`.
    pub fn settings(&self, app: &App, main: &Path) -> PathBuf {
        match self {
            Self::Main => main.to_path_buf(),
            Self::Named(name) => main
                .with_file_name(format!("{}-profiles", app.id))
                .join(name)
                .join(format!("{}.json", app.id)),
        }
    }

    /// The id the system groups its windows by (X11 and Wayland).
    pub fn app_id(&self, app: &App) -> String {
        match self {
            Self::Main => format!("ahjo-{}", app.id),
            Self::Named(name) => format!("ahjo-{}-{name}", app.id),
        }
    }

    /// The id Windows groups its windows by in the taskbar (AppUserModelID).
    pub fn app_identity(&self, app: &App) -> String {
        match self {
            Self::Main => format!("io.ahjo.{}", app.id),
            Self::Named(name) => format!("io.ahjo.{}.{name}", app.id),
        }
    }

    /// What a pin of a profile's window on the Windows taskbar runs: this
    /// program with `--profile <name>`, so the pin is the profile, not the
    /// main window. None for the main one, whose pin is the program bare.
    pub fn relaunch(&self) -> Option<String> {
        let Self::Named(name) = self else {
            return None;
        };
        let exe = std::env::current_exe().ok()?;
        Some(format!("\"{}\" --profile {name}", exe.display()))
    }

    /// The window's title where its settings name none.
    pub fn title(&self, app: &App) -> String {
        match self {
            Self::Main => app.title.into(),
            Self::Named(name) => format!("{} · {name}", app.title),
        }
    }
}
