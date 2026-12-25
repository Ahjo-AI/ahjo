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

/// Shells, whose script or `-c` is not read, and launchers that are not read
/// through.
const NOT_READ: [&str; 26] = [
    "ash",
    "bash",
    "bash.exe",
    "busybox",
    "chrt",
    "cmd.exe",
    "csh",
    "dash",
    "fish",
    "flock",
    "ionice",
    "ksh",
    "nu",
    "powershell.exe",
    "pwsh.exe",
    "sh",
    "stdbuf",
    "sudo",
    "systemd-run",
    "taskset",
    "tcsh",
    "time",
    "wsl.exe",
    "xargs",
    "xvfb-run",
    "zsh",
];

/// The name of a job whose command begins with what is no program: it could
/// be a variable with its value, which is told to nobody.
const NO_NAME: &str = "unnamed";

/// Whether `program` says nothing of what a job holds: what one such job held
/// is no measure for the next.
pub(super) fn runs_anything(program: &str) -> bool {
    let is_read = program != NO_NAME && !NOT_READ.contains(&program);
    !is_read || LAUNCHERS.iter().any(|launcher| launcher.name == program)
}

/// The name of the program that `command` runs, never its arguments or a
/// variable: of the last launcher where what follows it cannot be read.
pub(super) fn name(command: &[OsString]) -> String {
    if is_variable(&command[0]) {
        return NO_NAME.into();
    }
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

fn is_variable(word: &OsString) -> bool {
    word.to_string_lossy().contains('=')
}

fn file_name(program: &OsString) -> String {
    let name = Path::new(program).file_name().unwrap_or(program);
    name.to_string_lossy().chars().take(128).collect()
}

impl Launcher {
    /// The command it starts, none where there is none or an option is not
    /// known.
    fn starts<'a>(&self, mut args: &'a [OsString]) -> Option<&'a [OsString]> {
        while args.first()?.to_string_lossy().starts_with('-') {
            let arg = args[0].to_str()?;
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
        // `timeout`'s is how long, without which its program is not where it
        // seems to be.
        let is_number = |own: &OsString| {
            own.to_string_lossy()
                .starts_with(|c: char| c.is_ascii_digit() || c == '.')
        };
        if !args.get(..self.own)?.iter().all(is_number) {
            return None;
        }
        args = &args[self.own..];
        if self.name == "env" {
            let variables = args.iter().take_while(|arg| is_variable(arg)).count();
            args = &args[variables..];
        }
        (!is_variable(args.first()?)).then_some(args)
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
            ("timeout -k 5 cargo build", "timeout"),
            // A value in the wrong place is not told.
            ("TOKEN=secret cargo", "unnamed"),
            ("nice TOKEN=secret cargo", "nice"),
            ("timeout 60 TOKEN=secret cargo", "timeout"),
        ] {
            let words: Vec<OsString> = command.split(' ').map(Into::into).collect();
            assert_eq!(name(&words), program, "{command}");
        }
        let not_text = std::os::unix::ffi::OsStringExt::from_vec(b"-C/w/secret\xff".to_vec());
        assert_eq!(name(&["env".into(), not_text, "cargo".into()]), "env");
    }

    #[test]
    fn what_runs_anything_is_no_measure() {
        for program in ["env", "timeout", "sh", "taskset", "cmd.exe", "unnamed"] {
            assert!(runs_anything(program), "{program}");
        }
        assert!(!runs_anything("cargo"));
    }
}
