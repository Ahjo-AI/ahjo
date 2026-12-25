//! Which program a job's command runs, behind those that only start another.

use std::ffi::OsString;
use std::path::Path;

/// A program that starts the one named after its own arguments, and what of
/// those is known. With any other the command is not read through.
struct Launcher {
    name: &'static str,
    flags: &'static [&'static str],
    /// Options with a value: the next argument, or in the same one.
    valued: &'static [&'static str],
    /// How many arguments of its own come before the program.
    own: usize,
}

const LAUNCHERS: [Launcher; 5] = [
    Launcher {
        name: "env",
        flags: &["-", "-i", "--ignore-environment"],
        valued: &["-u", "--unset", "-C", "--chdir"],
        own: 0,
    },
    Launcher {
        name: "nice",
        flags: &[],
        valued: &["-n", "--adjustment"],
        own: 0,
    },
    Launcher {
        name: "nohup",
        flags: &[],
        valued: &[],
        own: 0,
    },
    Launcher {
        name: "setsid",
        flags: &["-c", "--ctty", "-w", "--wait"],
        valued: &[],
        own: 0,
    },
    Launcher {
        name: "timeout",
        flags: &["--foreground", "--preserve-status", "-v", "--verbose"],
        valued: &["-k", "--kill-after", "-s", "--signal"],
        own: 1,
    },
];

/// What a shell runs is in its script or behind `-c`, where it is not read.
const SHELLS: [&str; 5] = ["bash", "dash", "fish", "sh", "zsh"];

/// Whether `program` says nothing of what a job holds: what one such job held
/// is no measure for the next.
pub(super) fn runs_anything(program: &str) -> bool {
    SHELLS.contains(&program) || LAUNCHERS.iter().any(|launcher| launcher.name == program)
}

/// The name of the program that `command` runs, never its arguments: of the
/// last launcher where what follows it cannot be read.
pub(super) fn name(command: &[OsString]) -> String {
    let mut command = command;
    loop {
        let name = file_name(&command[0]);
        let launcher = LAUNCHERS.iter().find(|launcher| launcher.name == name);
        match launcher.and_then(|launcher| launcher.starts(&command[1..])) {
            Some(started) => command = started,
            None => return name,
        }
    }
}

fn file_name(program: &OsString) -> String {
    let name = Path::new(program).file_name().unwrap_or(program);
    name.to_string_lossy().chars().take(128).collect()
}

impl Launcher {
    /// The command it starts, none where there is none or an option is not
    /// known.
    fn starts<'a>(&self, mut args: &'a [OsString]) -> Option<&'a [OsString]> {
        while let Some(arg) = args.first()?.to_str().filter(|arg| arg.starts_with('-')) {
            if arg == "--" {
                args = &args[1..];
                break;
            }
            let has_its_value = |option: &&str| match option.starts_with("--") {
                true => arg
                    .strip_prefix(*option)
                    .is_some_and(|left| left.starts_with('=')),
                false => arg.len() > option.len() && arg.starts_with(*option),
            };
            let taken = if self.valued.contains(&arg) {
                2
            } else if self.flags.contains(&arg) || self.valued.iter().any(has_its_value) {
                1
            } else {
                return None;
            };
            args = args.get(taken..)?;
        }
        args = args.get(self.own..)?;
        if self.name == "env" {
            let is_variable = |arg: &OsString| arg.to_string_lossy().contains('=');
            let variables = args.iter().take_while(|arg| is_variable(arg)).count();
            args = &args[variables..];
        }
        (!args.is_empty()).then_some(args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_is_named_by_what_its_launchers_start() {
        for (command, program) in [
            ("/usr/bin/cargo build", "cargo"),
            ("env PKG_CONFIG=/usr/bin/pkg-config A= cargo build", "cargo"),
            (
                "/usr/bin/env -i -u HOME --unset=A -C /w -- A=1 cargo",
                "cargo",
            ),
            ("nice -n 19 cargo", "cargo"),
            (
                "nice -n19 env A=1 timeout -k 5 --signal=INT 60 /w/build.sh x",
                "build.sh",
            ),
            ("setsid -w nohup cargo.exe build", "cargo.exe"),
            ("env A=1 sh -c cargo", "sh"),
            // Not read through.
            ("env", "env"),
            ("env A=1", "env"),
            ("env -S cargo build", "env"),
            ("env -u", "env"),
            ("nice -19 cargo", "nice"),
            ("timeout 60", "timeout"),
            ("taskset 1 cargo", "taskset"),
        ] {
            let words: Vec<OsString> = command.split(' ').map(Into::into).collect();
            assert_eq!(name(&words), program, "{command}");
        }
    }
}
