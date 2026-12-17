//! What the host's setup records (`[host] setup`, landmass-host on the
//! user's machine): its boot record (`boot.toml`), which names every unit
//! each manager starts at boot with the file it comes from, and the
//! Windows tasks it keeps a copy of (`windows/*.xml`). Read on each list,
//! so an edit counts at once.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// One unit the boot record names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    /// The unit file it comes from: relative to the setup folder, or a
    /// path of its own.
    pub source: Option<String>,
    /// Started at boot.
    pub boot: bool,
    /// Linked to nothing on purpose.
    pub masked: bool,
}

/// The boot record: each manager's units, by name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Boot {
    pub system: BTreeMap<String, Entry>,
    /// By user name.
    pub users: BTreeMap<String, BTreeMap<String, Entry>>,
}

/// `boot.toml` in `setup`. Its `[system]` is the system's units; every
/// other section named after a user on this machine is that user's
/// (`is_user`); the rest (`[files]`, `[probe]`) are not units.
pub fn boot(setup: &Path, is_user: impl Fn(&str) -> bool) -> Result<Boot, String> {
    let path = setup.join("boot.toml");
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("{} does not read: {e}", path.display()))?;
    parse(&text, is_user).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn parse(text: &str, is_user: impl Fn(&str) -> bool) -> Result<Boot, String> {
    let table: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
    let mut boot = Boot::default();
    for (section, units) in table {
        let Some(units) = units.as_table() else {
            continue;
        };
        let entries = units
            .iter()
            .filter_map(|(unit, entry)| {
                let entry = entry.as_table()?;
                Some((
                    unit.clone(),
                    Entry {
                        source: entry
                            .get("source")
                            .and_then(|s| s.as_str())
                            .map(str::to_owned),
                        boot: entry.get("boot").and_then(|b| b.as_bool()) == Some(true),
                        masked: entry.get("masked").and_then(|b| b.as_bool()) == Some(true),
                    },
                ))
            })
            .collect();
        if section == "system" {
            boot.system = entries;
        } else if is_user(&section) {
            boot.users.insert(section, entries);
        }
    }
    Ok(boot)
}

/// Where an entry's source is: under `setup` when relative.
pub fn source_path(setup: &Path, source: &str) -> PathBuf {
    let path = Path::new(source);
    if path.is_absolute() {
        path.to_owned()
    } else {
        setup.join(path)
    }
}

/// The project whose folder holds `path`: the nearest folder above it
/// that is a repository (holds `.git`), by its name.
pub fn project_of(path: &Path) -> Option<String> {
    path.ancestors()
        .skip(1)
        .find(|dir| dir.join(".git").exists())
        .and_then(|dir| dir.file_name())
        .map(|name| name.to_string_lossy().into_owned())
}

/// A unit file's `Description=`, read from the file.
pub fn description_in(file: &Path) -> Option<String> {
    let text = std::fs::read_to_string(file).ok()?;
    text.lines()
        .find_map(|l| l.trim().strip_prefix("Description="))
        .map(|d| d.trim().to_owned())
}

/// A Windows task as its exported definition records it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Task {
    /// Its name in Task Scheduler.
    pub name: String,
    /// Its description, or else what it runs.
    pub description: String,
    /// When it runs: `at boot`, `at logon`, `on a schedule`.
    pub when: Vec<String>,
}

/// Every task exported to `setup/windows/*.xml`, by name.
pub fn tasks(setup: &Path) -> Result<Vec<Task>, String> {
    let dir = setup.join("windows");
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("{} does not read: {e}", dir.display())),
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "xml"))
        .collect();
    files.sort();
    let mut out: Vec<Task> = files
        .iter()
        .filter_map(|file| task(&text_of(&std::fs::read(file).ok()?)))
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// A file's text, whether Windows wrote it as UTF-16 or as UTF-8.
fn text_of(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

/// The first `<tag>…</tag>`'s text.
fn element<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&format!("</{tag}>"))? + start;
    Some(xml[start..end].trim())
}

/// A Task Scheduler export (`<Task>`), or none when the file is not one.
pub fn task(xml: &str) -> Option<Task> {
    if !xml.contains("<Task") {
        return None;
    }
    let name = element(xml, "URI")?.rsplit('\\').next()?.to_owned();
    let description = element(xml, "Description")
        .map(str::to_owned)
        .or_else(|| {
            let command = element(xml, "Command")?;
            Some(match element(xml, "Arguments") {
                Some(args) => format!("{command} {args}"),
                None => command.to_owned(),
            })
        })
        .unwrap_or_default();
    let when = [
        ("<BootTrigger", "at boot"),
        ("<LogonTrigger", "at logon"),
        ("<CalendarTrigger", "on a schedule"),
        ("<TimeTrigger", "on a schedule"),
        ("<EventTrigger", "on an event"),
        ("<IdleTrigger", "when idle"),
    ]
    .iter()
    .filter(|(tag, _)| xml.contains(tag))
    .map(|(_, word)| word.to_string())
    .fold(Vec::new(), |mut words, word| {
        if !words.contains(&word) {
            words.push(word);
        }
        words
    });
    Some(Task {
        name,
        description,
        when,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_boot_record_gives_each_managers_units_and_leaves_the_rest() {
        let text = r#"
[perttu]
"a.service" = { source = "units/perttu/a.service", boot = true }
"desk@k.service" = { source = "/srv/desk/systemd/desk@.service", boot = true }
"b.timer" = { source = "/srv/b/b.timer" }

[doubtfire]
"g.service" = { source = "units/doubtfire/g.service", boot = true }
"o.service" = { masked = true }

[ignore]
system = ["apt-daily.timer"]

[system]
"ssh.service" = { boot = true }

[files]
"wsl.conf" = { source = "wsl/wsl.conf", live = "/etc/wsl.conf" }
"#;
        let boot = parse(text, |u| u == "perttu" || u == "doubtfire").unwrap();
        assert_eq!(boot.users.len(), 2, "[ignore] and [files] are no users");
        let perttu = &boot.users["perttu"];
        assert!(perttu["a.service"].boot && !perttu["b.timer"].boot);
        assert!(boot.users["doubtfire"]["o.service"].masked);
        assert_eq!(boot.system["ssh.service"].source, None);
        assert!(boot.system["ssh.service"].boot);
        assert!(parse("[x", |_| true).is_err());
    }

    #[test]
    fn a_windows_task_says_its_name_what_it_runs_and_when() {
        let xml = r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.3" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <URI>\WSL Ubuntu-chrote Autostart</URI>
  </RegistrationInfo>
  <Triggers>
    <BootTrigger>
      <Delay>PT30S</Delay>
    </BootTrigger>
  </Triggers>
  <Actions Context="Author">
    <Exec>
      <Command>wsl.exe</Command>
      <Arguments>-d Ubuntu-chrote -- sleep infinity</Arguments>
    </Exec>
  </Actions>
</Task>"#;
        let t = task(xml).unwrap();
        assert_eq!(t.name, "WSL Ubuntu-chrote Autostart");
        assert_eq!(t.description, "wsl.exe -d Ubuntu-chrote -- sleep infinity");
        assert_eq!(t.when, ["at boot"]);
        // As Windows writes it: UTF-16 with its mark.
        let mut utf16 = vec![0xFF, 0xFE];
        utf16.extend(xml.encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(task(&text_of(&utf16)), Some(t));
        assert_eq!(task("{\"TCP\": {}}"), None, "a serve config is no task");
    }

    #[test]
    fn a_path_belongs_to_the_nearest_repository_above_it() {
        let root = std::env::temp_dir().join(format!("ahjo-setup-{}", std::process::id()));
        let unit = root.join("srv/ops/chrote-host/systemd/x.service");
        std::fs::create_dir_all(unit.parent().unwrap()).unwrap();
        std::fs::create_dir_all(root.join("srv/.git")).unwrap();
        std::fs::create_dir_all(root.join("srv/desk/.git")).unwrap();
        assert_eq!(project_of(&unit).as_deref(), Some("srv"));
        let desk = root.join("srv/desk/systemd/desk@.service");
        assert_eq!(project_of(&desk).as_deref(), Some("desk"));
        std::fs::write(&unit, "[Unit]\nDescription=X: it runs\n").unwrap();
        assert_eq!(description_in(&unit).as_deref(), Some("X: it runs"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
