//! What a chat is shown of a value that may be a secret; every other caller has
//! it as the file does. Everything a harness answers a chat with passes
//! through [`hide`], whatever its reader put there; the
//! file itself, which the result names, is where the user reads the rest. A
//! secret is told by the names on the way to it, by where it stands and by
//! its look. One case cannot be told: a short word under a key that says
//! nothing. A reader leaves out a setting it knows to hold a secret under
//! such a key. Its own words pass here too, so it writes `the key x` and not
//! `key: x`.
//!
//! Of a harness that is only shown, what is in doubt is hidden. Of one Ahjo
//! edits, the user needs the text: its settings, hooks and servers are given
//! as the file has them but for what does tell a secret ([`super::kept`]).
//! There a secret that is a bare word of a command (`login wren`) is shown.

use super::kept;
use ahjo_harness_contract::shape::Shape;
use serde_json::Value;
use std::path::Path;

/// What stands for a value that is not shown.
pub const HIDDEN: &str = "(set, not shown)";

/// What stands for a command whose program cannot be told from the rest.
pub const COMMAND: &str = "a command, not shown";

/// Takes what may be a secret out of `shape`, whose hooks and settings Ahjo
/// `edits` or only shows.
pub fn hide(shape: &mut Shape, edits: bool) {
    let said = |text: &mut Option<String>| {
        if let Some(text) = text {
            *text = prose(text);
        }
    };
    for i in &mut shape.instructions {
        said(&mut i.why);
    }
    for s in &mut shape.skills {
        said(&mut s.why);
    }
    for h in &mut shape.hooks {
        if edits {
            h.run = kept::command(&h.file, &h.at.event, &h.run);
            let matcher = h.matcher.take();
            h.matcher = matcher.map(|m| kept::matcher(&h.file, &h.at.event, &m));
        } else {
            h.run = run(&h.run);
            said(&mut h.matcher);
        }
        said(&mut h.status);
        said(&mut h.note);
        said(&mut h.at.name);
    }
    for s in &mut shape.settings {
        if edits {
            s.value = kept::setting(&s.file, &s.key, &s.value);
            s.key = kept::name(&s.key);
        } else {
            s.value = setting(&s.key, &s.value);
            s.key = prose(&s.key);
        }
        said(&mut s.why);
    }
    for s in &mut shape.servers {
        s.name = prose(&s.name);
        if !edits || tells_secret(&s.run) {
            s.run = run(&s.run);
        }
        said(&mut s.why);
    }
    for f in &mut shape.facts {
        if let Some(value) = &mut f.value {
            *value = match setting(&f.about, &Value::String(std::mem::take(value))) {
                Value::String(shown) => shown,
                _ => HIDDEN.into(),
            };
        }
        // A file's path stays whole: what a chat may see goes by it.
        if !Path::new(&f.from).is_absolute() {
            f.from = prose(&f.from);
        }
        said(&mut f.why);
    }
    for note in &mut shape.notes {
        *note = prose(note);
    }
}

/// The value of the setting `key` (dotted), its secrets hidden at any depth.
fn setting(key: &str, value: &Value) -> Value {
    inside(value, Under::at(key))
}

/// What the keys on the way to a value say about it.
#[derive(Clone, Copy, Default)]
pub struct Under {
    /// Every value here may be a secret, whatever its own key is
    /// (`env`, `headers`).
    whole: bool,
    /// A key names a secret.
    named: bool,
    /// The last one tells about a secret and is none: `auth_type`.
    plain: bool,
    /// A key speaks of tokens.
    tokens: bool,
    /// A number here counts or measures: `max_tokens`, `timeout_ms`.
    counted: bool,
    /// It asks for the name of a variable: `env_key`.
    variable: bool,
    /// The value is a command line.
    pub command: bool,
    /// The keys here are a keyboard's.
    keyboard: bool,
    /// The keys right here are names someone gave to skills.
    skills: bool,
    /// The setting holds none, whatever its key and look say.
    known: bool,
}

impl Under {
    /// Where the setting `key` (dotted) stands.
    pub fn at(key: &str) -> Under {
        let within = |known: &&str| {
            let rest = key.strip_prefix(*known);
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
        };
        if NAMED_ALIKE.iter().any(within) {
            return Under {
                known: key == "forceLoginOrgUUID",
                ..Under::default()
            };
        }
        // A project's path says nothing of the trust in it.
        if key.starts_with("projects.") && key.ends_with(".trust_level") {
            return Under::default();
        }
        key.split('.').fold(Under::default(), Under::key)
    }

    pub fn key(self, key: &str) -> Under {
        // `~/.aws/credentials`, `**/*.env`: a path a rule is about.
        let path = key.starts_with(['/', '~', '*', '.']) && key.contains(['/', '.']);
        if path && !key.contains(':') {
            return self;
        }
        let parts = parts(key);
        let is = |words: &[&str]| parts.iter().any(|p| words.contains(&p.as_str()));
        let last = parts.last().map(String::as_str).unwrap_or_default();
        let runs = COMMANDS.contains(&last) || COMMANDS_BY_NAME.contains(&key);
        let keyboard = self.keyboard || is(KEYBOARD);
        let tokens = self.tokens || is(&["token", "tokens"]);
        Under {
            // `shell_environment_policy` holds rules, and what it sets.
            whole: self.whole
                || !self.skills
                    && is(&["env", "envs", "environment"])
                    && !is(&["policy", "instructions"])
                || is(&["header", "headers", "args", "argv", "arguments"]) && !runs
                || key == "set",
            named: self.named || !self.skills && (names_secret(key) || !keyboard && names_key(key)),
            plain: runs || PLAIN.contains(&last) || KNOWN.contains(&key),
            tokens,
            counted: MEASURES.contains(&last) || tokens && is(AMOUNTS),
            variable: self.variable || !self.whole && parts.len() > 1 && is(&["env"]),
            command: self.command || runs || is(COMMANDS),
            keyboard,
            skills: key == "skillOverrides",
            known: self.known,
        }
    }

    /// As for the items of a list here: what the key says of one value it
    /// does not say of many.
    pub fn in_list(self) -> Under {
        Under {
            plain: false,
            ..self
        }
    }

    /// Whether a text or number here is a secret by where it stands.
    pub fn hides(self) -> bool {
        self.whole || self.named && !self.plain
    }

    /// Whether `value` is shown, by where it stands; none when that is told
    /// by its look, or by what is in it.
    pub fn shows(self, value: &Value) -> Option<bool> {
        match value {
            Value::Null | Value::Bool(_) => Some(true),
            Value::String(_) if self.known => Some(true),
            Value::String(text) if !self.whole && VERDICTS.contains(&text.as_str()) => Some(true),
            Value::Number(_) => Some(!self.hides() || self.counted && !self.whole),
            Value::String(text) if self.variable && is_variable(text) => Some(true),
            Value::String(_) if self.hides() => Some(false),
            _ => None,
        }
    }
}

const KEYBOARD: &[&str] = &[
    "keybinding",
    "keybindings",
    "keymap",
    "shortcuts",
    "hotkeys",
];

/// What the key of a number that counts tokens speaks of beside them.
const AMOUNTS: &[&str] = &[
    "max", "min", "limit", "budget", "count", "thinking", "output", "input", "context",
];

/// What the key of a number that measures ends with.
const MEASURES: &[&str] = &["ms", "seconds", "secs", "timeout", "interval", "port"];

/// Settings of Claude Code and Codex, dotted, whose keys read as a secret's
/// and are none. What is in them still goes by its look, but for the
/// organisation's id.
const NAMED_ALIKE: &[&str] = &[
    "autoMode.environment",
    "otel.environment",
    "remote.defaultEnvironmentId",
    "sandbox.credentials",
    "forceLoginOrgUUID",
];

/// What a rule says of the thing its key names: `"auth.x.example" = "allow"`.
const VERDICTS: &[&str] = &[
    "allow",
    "deny",
    "ask",
    "none",
    "read",
    "write",
    "on",
    "off",
    "trusted",
    "untrusted",
];

/// Keys of theirs that name a secret and hold none.
const KNOWN: &[&str] = &[
    "awsAuthRefresh",
    "awsCredentialExport",
    "gcpAuthRefresh",
    "cli_auth_credentials_store",
    "mcp_oauth_credentials_store",
    "client-private-key",
];

/// Those of them whose value is a command line.
const COMMANDS_BY_NAME: &[&str] = &["awsAuthRefresh", "awsCredentialExport", "gcpAuthRefresh"];

/// What a key ends with that tells about a secret and is none: `auth_type`,
/// `token_file`.
const PLAIN: &[&str] = &[
    "type", "method", "mode", "provider", "kind", "path", "file", "dir", "cwd", "url", "endpoint",
];

/// Keys whose value is a command line.
const COMMANDS: &[&str] = &[
    "command", "commands", "cmd", "exec", "script", "scripts", "helper", "notify", "run",
];

fn inside(value: &Value, under: Under) -> Value {
    if let Some(shown) = under.shows(value) {
        return if shown { value.clone() } else { HIDDEN.into() };
    }
    match value {
        Value::String(text) if under.command => run(text).into(),
        Value::String(text) => words(text).into(),
        Value::Array(list) => {
            let under = under.in_list();
            let option = |x: &Value| x.as_str().is_some_and(is_option);
            let arguments = under.command || list.iter().any(option);
            match list.first() {
                Some(program) if arguments && !under.hides() && !program.is_object() => {
                    let program = program.as_str().map_or_else(|| COMMAND.into(), run);
                    let mut shown = vec![Value::from(program)];
                    if list.len() > 1 {
                        shown.push(format!("and {} more, not shown", list.len() - 1).into());
                    }
                    shown.into()
                }
                _ => list.iter().map(|x| inside(x, under)).collect(),
            }
        }
        Value::Object(map) => map
            .iter()
            .map(|(k, x)| (prose(k), inside(x, under.key(k))))
            .collect::<serde_json::Map<_, _>>()
            .into(),
        _ => value.clone(),
    }
}

/// The name of an environment variable, `XAI_API_KEY`; not what it holds.
fn is_variable(text: &str) -> bool {
    text.contains('_')
        && text.starts_with(|c: char| c.is_ascii_uppercase())
        && text
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && !looks_secret(text)
}

/// A command line or URL: the program and how much follows it, or the
/// address without its path. An argument can hold a secret in any form.
pub fn run(text: &str) -> String {
    let mut parts = text.split_whitespace();
    let Some(first) = parts.next() else {
        return String::new();
    };
    // `TOKEN=x cmd`, a quoted path or a substitution: where the program
    // starts cannot be told without reading it as a shell does.
    let unclear = first.contains(['=', '"', '\'', '`', '$', '(', ';', '|', '&']);
    if first.starts_with('-') || !first.contains("://") && unclear {
        return COMMAND.into();
    }
    let first = tidy(first, true);
    match parts.count() {
        0 => first,
        1 => format!("{first}, and 1 more word"),
        n => format!("{first}, and {n} more words"),
    }
}

/// A value's text: a command line by its options, or free text.
fn words(text: &str) -> String {
    if let Some(rule) = rule(text) {
        rule
    } else if text.split_whitespace().any(is_option) {
        run(text)
    } else {
        tidy(text, true)
    }
}

/// A permission rule, `Bash(rm -rf:*)`: as it is written, since the user must
/// see what is allowed, unless an option in it can sign in. None for any
/// other text.
fn rule(text: &str) -> Option<String> {
    let (tool, asked) = asked(text)?;
    // `-u me:x`, `-px`, `-H "Name: x"`.
    let signs_in =
        |word: &str| word.starts_with("-u") || word.starts_with("-p") || word.starts_with("-H");
    if asked.split_whitespace().any(signs_in) || looks_secret(asked) {
        return Some(format!("{tool}({COMMAND})"));
    }
    let shown: Vec<String> = text.split_whitespace().map(|w| address(w, true)).collect();
    Some(shown.join(" "))
}

/// A permission rule's tool and what it is asked: `Bash` and `rm -rf`.
fn asked(rule: &str) -> Option<(&str, &str)> {
    let (tool, asked) = rule.strip_suffix(')')?.split_once('(')?;
    let named = !tool.is_empty() && tool.chars().all(|c| c.is_alphanumeric() || c == '_');
    named.then(|| (tool, asked.strip_suffix(":*").unwrap_or(asked)))
}

/// Whether a text the user edits tells a secret: a value set to a name that
/// says so, what signs in, an address only its holder knows, or a key by its
/// look. What is merely in doubt does not count, as in [`words`].
pub fn tells_secret(text: &str) -> bool {
    let text = asked(text).map_or(text, |(_, asked)| asked);
    let words: Vec<&str> = text
        .split_whitespace()
        .map(|w| w.trim_matches(['"', '\'']))
        .collect();
    let program = |named: &str| words.iter().any(|w| w.rsplit('/').next() == Some(named));
    let passwords: Vec<&Password> = PASSWORDS.iter().filter(|p| program(p.0)).collect();
    // `Basic $(echo -n me:x | base64)` has the login in the open.
    let encodes = text.contains("base64");
    looks_secret(text)
        || words.iter().enumerate().any(|(at, word)| {
            let next = words.get(at + 1).copied().unwrap_or_default();
            let rest = words.get(at + 1..).unwrap_or_default();
            // `-u me:x`, `-ume:x`, `-su me:x`, `--user=me:x`; a key goes
            // alone, `-u x:`.
            let signs_in = |given: &str| {
                let alone = given.strip_suffix(':');
                is_login(given) || alone.is_some_and(|key| !key.is_empty() && !is_reference(key))
            };
            let login = match word.split_once('=') {
                Some(("--user" | "--proxy-user", login)) => signs_in(login),
                _ if ["--user", "--proxy-user"].contains(word) || ends_cluster(word, "uU") => {
                    signs_in(next)
                }
                _ => ["-u", "-U"]
                    .iter()
                    .any(|option| word.strip_prefix(option).is_some_and(signs_in)),
            };
            let encoded = encodes && !word.contains("://") && is_login(word);
            // `-H "X-Team: x"` and as above.
            let header = match word.split_once('=') {
                Some(("--header", header)) => is_own_header(header, rest),
                _ if *word == "--header" || ends_cluster(word, "H") => {
                    is_own_header(next, rest.get(1..).unwrap_or_default())
                }
                _ => word
                    .strip_prefix("-H")
                    .is_some_and(|h| is_own_header(h, rest)),
            };
            let password = passwords.iter().any(|Password(name, option, apart)| {
                let given = match word.strip_prefix(option) {
                    Some("") if *apart => next,
                    Some(attached) => attached,
                    None => "",
                };
                // `gh auth login -p https`, `docker run -p 80:80 mongo`,
                // `curl -b cookies.txt`.
                let port = |c: char| c.is_ascii_digit() || c == '.' || c == ':';
                let other = matches!(given, "" | "https" | "ssh")
                    || name.starts_with("mongo") && given.contains(':') && given.chars().all(port)
                    || option.ends_with(['b', 'e']) && !given.contains('=');
                !other && !given.starts_with('-') && !is_reference(given)
            });
            // `aws configure set aws_secret_access_key x`, `git config
            // --global x.token y`.
            let before = words[..at].iter().rfind(|w| !w.starts_with('-'));
            let set = matches!(before, Some(&"set" | &"config"))
                && names_secret(word)
                && *word != "credential.helper"
                && !matches!(next, "" | "&&" | "||" | ";" | "|");
            login
                || encoded
                || header
                || password
                || set && !is_reference(next)
                || is_private_address(word)
        })
}

/// A program, its option for a password, and whether that may stand apart
/// from it.
struct Password(&'static str, &'static str, bool);

const PASSWORDS: &[Password] = &[
    Password("mysql", "-p", false),
    Password("mysqladmin", "-p", false),
    Password("mysqldump", "-p", false),
    Password("mariadb", "-p", false),
    Password("sshpass", "-p", true),
    // A cookie signs in as a password does.
    Password("curl", "-b", true),
    Password("curl", "--cookie", true),
    // `docker login`.
    Password("login", "-p", true),
    Password("twine", "-p", true),
    Password("mongo", "-p", true),
    Password("mongosh", "-p", true),
    Password("mongodump", "-p", true),
    Password("mongorestore", "-p", true),
    Password("sqlcmd", "-P", true),
    Password("redis-cli", "-a", true),
    Password("mosquitto_pub", "-P", true),
    Password("mosquitto_sub", "-P", true),
    Password("http", "-a", true),
    Password("https", "-a", true),
    Password("xh", "-a", true),
];

/// `-u` and `-su`: short options in one word, the last of them of `letters`.
fn ends_cluster(word: &str, letters: &str) -> bool {
    word.strip_prefix('-').is_some_and(|options| {
        options.chars().all(|c| c.is_ascii_alphabetic())
            && options.ends_with(|c| letters.contains(c))
    })
}

/// `me:password`; not the numbers of a user and a group, `1000:1000`, which
/// are small.
fn is_login(word: &str) -> bool {
    let number = |word: &str| word.parse::<u16>().is_ok();
    word.split_once(':').is_some_and(|(user, password)| {
        !password.is_empty() && !is_reference(password) && !(number(user) && number(password))
    })
}

/// A header whose value may sign in, by its name: `X-Team: x`, the value in
/// the same word or in the `next` ones, after its scheme.
fn is_own_header(header: &str, next: &[&str]) -> bool {
    const PLAIN: &[&str] = &["accept", "content-type", "user-agent"];
    let header = header.trim_start_matches(['"', '\'']);
    header.split_once(':').is_some_and(|(name, value)| {
        let scheme = |w: &&&str| {
            w.is_empty() || w.eq_ignore_ascii_case("bearer") || w.eq_ignore_ascii_case("basic")
        };
        let value = [value];
        let value = value.iter().chain(next).find(|w| !scheme(w));
        !PLAIN.contains(&name.to_lowercase().as_str()) && !value.is_some_and(|v| is_reference(v))
    })
}

/// An address with a password in it, or one that whoever has it may use.
fn is_private_address(word: &str) -> bool {
    let Some((scheme, rest)) = word.split_once("://") else {
        return false;
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (place, after) = rest.split_at(end);
    // A password holding a `/` leaves its first half where the port stands.
    let port = place.rsplit_once(':').map_or("", |(_, port)| port);
    let broken = after.contains('@') && !port.chars().all(|c| c.is_ascii_digit());
    // `ssh://git@host` names a user; a web address with one signs in.
    let signs_in = place.rsplit_once('@').is_some_and(|(user, _)| {
        let password = user.split_once(':').map(|(_, password)| password);
        let web = ["http", "https", "ws", "wss"]
            .iter()
            .any(|s| scheme.ends_with(s));
        !is_reference(password.unwrap_or(user)) && (password.is_some() || web)
    });
    let (path, query) = after.split_once('?').unwrap_or((after, ""));
    let steps: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let some = steps.iter().any(|s| !s.contains('*'));
    let posts = some && (place.starts_with("hooks.") || path.contains("webhook"));
    // `/bot123:x/send`, `/with/key/x`, `?code=x`.
    let bot = |s: &&str| {
        let id = s.strip_prefix("bot").and_then(|s| s.split_once(':'));
        id.is_some_and(|(id, _)| !id.is_empty() && id.chars().all(|c| c.is_ascii_digit()))
    };
    let after_key =
        |pair: &[&str]| ["key", "token", "apikey"].contains(&pair[0]) && !is_reference(pair[1]);
    signs_in
        || broken
        || posts
        || steps.iter().any(bot)
        || steps.windows(2).any(after_key)
        || query
            .split('&')
            .any(|q| q.strip_prefix("code=").is_some_and(|v| !v.is_empty()))
}

/// What a reader says in its own words, and names from a file. A page it
/// rests on keeps its path.
fn prose(text: &str) -> String {
    tidy(text, false)
}

/// `text`, hidden when something in it looks like a secret; an address in
/// it without what may sign in, and with `cut` without its path.
fn tidy(text: &str, cut: bool) -> String {
    let shown = if text.contains("://") {
        let parts: Vec<String> = text.split_whitespace().map(|w| address(w, cut)).collect();
        parts.join(" ")
    } else {
        text.to_owned()
    };
    if looks_secret(&shown) {
        HIDDEN.into()
    } else {
        shown
    }
}

/// Where an address's path names a package or a repository: it is shown.
const NAMES_IN_PATHS: &[&str] = &[
    "github.com",
    "gitlab.com",
    "codeberg.org",
    "bitbucket.org",
    "www.npmjs.com",
    "registry.npmjs.org",
];

/// A URL without its user, its query and, with `cut`, its path; any other
/// word as it is.
fn address(word: &str, cut: bool) -> String {
    let Some((scheme, rest)) = word.split_once("://") else {
        return word.to_owned();
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (place, after) = rest.split_at(end);
    // A password holding a `/` leaves its first half where the host stands.
    let broken = place.contains(':') && after.contains('@');
    let host = match place.rsplit_once('@') {
        _ if broken => "…",
        Some((_, host)) => host,
        None => place,
    };
    let signs_in = broken || place.contains('@') || after.contains('?');
    let more = if !signs_in && (!cut || NAMES_IN_PATHS.contains(&host)) {
        after
    } else if after.trim_matches('/').is_empty() {
        ""
    } else {
        "/…"
    };
    format!("{scheme}://{host}{more}")
}

/// `--token`, `-u`; not a dash in a sentence or a number below zero.
pub fn is_option(word: &str) -> bool {
    word.len() > 1 && word.starts_with('-') && word.parse::<f64>().is_err()
}

/// A key, an option or a variable whose name says it holds a secret.
fn names_secret(name: &str) -> bool {
    const WORDS: &[&str] = &[
        "auth",
        "authorization",
        "bearer",
        "cookie",
        "cookies",
        "jwt",
        "otp",
        "pass",
        "pat",
        "pin",
        "pwd",
        "sig",
    ];
    /// Also as the end of one word: `authtoken`, `dbpassword`.
    const ENDS: &[&str] = &[
        "apikey",
        "apikeys",
        "token",
        "tokens",
        "secret",
        "secrets",
        "password",
        "passwd",
        "passphrase",
        "passcode",
        "pass",
        "auth",
        "creds",
        "credential",
        "credentials",
    ];
    /// Words with such an end that are none.
    const OTHERS: &[&str] = &["oauth", "bypass", "compass"];
    /// Before `key` or `keys`, wherever in the name they are.
    const KEYS_TO: &[&str] = &[
        "access", "api", "app", "client", "master", "private", "secret", "service", "signing",
    ];
    let parts = unnumbered(name);
    let tells = |p: &str| {
        WORDS.contains(&p) || ENDS.iter().any(|end| p.ends_with(end)) && !OTHERS.contains(&p)
    };
    parts.iter().any(|p| tells(p))
        || parts.windows(2).any(|pair| {
            KEYS_TO.contains(&pair[0].as_str()) && matches!(pair[1].as_str(), "key" | "keys")
        })
}

/// A name that ends in a key: `exa_key`, `keys`. Of a keyboard it is none.
fn names_key(name: &str) -> bool {
    let parts = unnumbered(name);
    let last = parts.last().map(String::as_str).unwrap_or_default();
    last.ends_with("key") || last.ends_with("keys")
}

/// [`parts`], each without a number at its end: `apiKey2` as `api`, `key`.
fn unnumbered(name: &str) -> Vec<String> {
    let mut parts = parts(name);
    for part in &mut parts {
        part.truncate(part.trim_end_matches(|c: char| c.is_numeric()).len());
    }
    parts.retain(|p| !p.is_empty());
    parts
}

/// `maxTokens`, `max_tokens` and `--max-tokens` as `max`, `tokens`.
fn parts(name: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut lower = false;
    for c in name.chars() {
        if !c.is_alphanumeric() || (lower && c.is_uppercase()) {
            out.push(String::new());
        }
        if c.is_alphanumeric()
            && let Some(word) = out.last_mut()
        {
            word.extend(c.to_lowercase());
        }
        lower = c.is_lowercase() || c.is_numeric();
    }
    out.retain(|w| !w.is_empty());
    out
}

fn looks_secret(text: &str) -> bool {
    let words: Vec<&str> = text.split_whitespace().collect();
    // What a name before word `at` sets: `password: x`, `password = Bearer x`.
    let given = |at: usize| {
        let scheme = |w: &&&str| {
            ["bearer", "basic", "="]
                .iter()
                .any(|s| w.eq_ignore_ascii_case(s))
        };
        let rest = words.get(at..).unwrap_or_default();
        rest.iter()
            .find(|w| !scheme(w))
            .copied()
            .unwrap_or_default()
    };
    // `--max-tokens 4000`.
    let counts = |word: &str| {
        let parts = parts(word);
        let is = |words: &[&str]| parts.iter().any(|p| words.contains(&p.as_str()));
        is(AMOUNTS) && is(&["token", "tokens"])
    };
    let says = |name: &str| names_secret(name) || names_key(name);
    text.contains("-----BEGIN")
        || words.iter().enumerate().any(|(at, word)| {
            let name = word.trim_end_matches([':', '=']);
            let next = words.get(at + 1).copied().unwrap_or_default();
            let sets = name.len() < word.len() || matches!(next, ":" | "=");
            let option = is_option(word) && !word.contains('=') && !counts(word) && says(word);
            let named = sets && !next.is_empty() && says(name)
                || option
                || word.eq_ignore_ascii_case("bearer");
            named && !is_reference(given(at + 1))
                || assigns_secret(word)
                || signs_in(word)
                || is_key(word)
        })
}

/// `$TOKEN`, `${token}` or `$(pass x)`: where a secret is, and not the secret.
/// Small letters after the `$` may as well be a password, and `${TOKEN:-x}`
/// or `$TOKEN-x` has text of its own.
fn is_reference(word: &str) -> bool {
    let around = |c: char| "\"',;)".contains(c);
    let Some(rest) = word.trim_matches(around).strip_prefix('$') else {
        return false;
    };
    let is_name = |name: &str| {
        !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    let is_loud = |c: char| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_';
    rest.starts_with('(')
        || rest
            .strip_prefix('{')
            .and_then(|r| r.strip_suffix('}'))
            .is_some_and(is_name)
        || is_name(rest) && rest.chars().all(is_loud)
}

/// What parts a word that sets something: `a=b`, `Server=x;Password=y`,
/// `--header=X-Api-Key:z`.
const SETS: &[char] = &['=', ':', ';', '&', ',', '?', '"', '\''];

/// A secret's name with something set to it, anywhere in `word`.
fn assigns_secret(word: &str) -> bool {
    let mut rest = word;
    while let Some(at) = rest.find(SETS) {
        let (name, after) = rest.split_at(at);
        // `src/auth.rs:20` and `https://…` set nothing.
        // Nor does what a variable holds: `-v $PWD:/w`.
        let path = after.starts_with(':') && (name.contains('/') || name.starts_with('$'));
        let name = name.rsplit('/').next().unwrap_or(name);
        rest = &after[1..];
        if !rest.is_empty()
            && !path
            && !is_reference(rest)
            && (names_secret(name) || names_key(name))
        {
            return true;
        }
    }
    false
}

/// `user:password@host` without a scheme. A package's source is none, nor is
/// a model's version: `npm:name@1.0`, `git:host/a/b@v1`, `vertex:name@2025`.
fn signs_in(word: &str) -> bool {
    if word.contains("://") {
        return false;
    }
    let word = match word.split_once(':') {
        Some(("npm" | "jsr", rest)) => rest,
        Some(("git" | "github" | "file" | "workspace", rest))
            if rest
                .rsplit_once('@')
                .is_none_or(|(user, _)| user == "git" || user.contains('/')) =>
        {
            rest
        }
        _ => word,
    };
    word.rsplit_once('@')
        .is_some_and(|(user, at)| user.contains(':') && !at.chars().all(|c| c.is_ascii_digit()))
}

/// A key by its own look: what those of well-known services start with, or
/// letters and digits longer than a name.
fn is_key(word: &str) -> bool {
    const STARTS: &[&str] = &[
        "sk-",
        "ghp_",
        "gho_",
        "ghs_",
        "ghu_",
        "ghr_",
        "github_pat_",
        "glpat-",
        "xai-",
        "xoxb-",
        "xoxp-",
        "xoxa-",
        "xapp-",
        "AIza",
        "eyJ",
        "hvs.",
        "whsec_",
        "SG.",
    ];
    /// Of these, what follows must be long: `hf_hub_download` is a name.
    const LONG_STARTS: &[(&str, usize)] = &[("AKIA", 16), ("ASIA", 16), ("hf_", 20)];
    let long = |part: &str| {
        LONG_STARTS.iter().any(|(start, least)| {
            let rest = part.strip_prefix(start).unwrap_or_default();
            rest.len() >= *least && rest.chars().all(|c| c.is_ascii_alphanumeric())
        })
    };
    const LONGEST_NAME: usize = 23;
    let mixed = |run: &str| {
        run.contains(|c: char| c.is_ascii_digit())
            && run.contains(|c: char| c.is_ascii_alphabetic())
    };
    let uuid = |part: &str| {
        // Its own five groups, whatever stands before them.
        let mut groups = part.rsplit('-');
        [12, 4, 4, 4, 8].iter().all(|length| {
            groups.next().is_some_and(|group| {
                group.len() == *length && group.chars().all(|c| c.is_ascii_hexdigit())
            })
        })
    };
    word.split(SETS).any(|part| {
        STARTS.iter().any(|s| part.starts_with(s))
            || long(part)
            || uuid(part)
            || part
                .split(|c: char| !c.is_ascii_alphanumeric())
                .any(|run| run.len() > LONGEST_NAME && mixed(run))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_harness_contract::shape::{Basis, Fact, Hook, HookAt, Server, Setting};
    use serde_json::json;

    /// A secret whose own look says nothing: only where it stands tells.
    const PLANTED: &str = "wren";

    #[test]
    fn a_planted_secret_is_in_no_setting() {
        for (key, value) in [
            ("env.ANYTHING", json!(PLANTED)),
            ("env", json!({"A": PLANTED, "B": [PLANTED]})),
            ("shell_environment_policy", json!({"set": {"A": PLANTED}})),
            ("api_key", json!(PLANTED)),
            ("provider.apiKey", json!(PLANTED)),
            ("tools.exa_key", json!(PLANTED)),
            ("apiKeys", json!({"context7": PLANTED})),
            ("api_keys", json!([PLANTED])),
            ("keys", json!({"exa": PLANTED})),
            ("api_key_prod", json!(PLANTED)),
            ("apiKey2", json!(PLANTED)),
            ("token1", json!(PLANTED)),
            ("creds", json!(PLANTED)),
            ("dbpass", json!(PLANTED)),
            ("passcode", json!(PLANTED)),
            ("basicauth", json!(PLANTED)),
            ("overrides", json!({"password": PLANTED})),
            ("after", json!("OPENAI_API_KEY2=wren notify")),
            ("extra_header", json!("X-Team: wren")),
            ("auth", json!({"provider": {"value": PLANTED}})),
            ("auth", json!({"path": [PLANTED]})),
            ("env_key", json!(PLANTED)),
            ("after", json!({"run": "fetch wren"})),
            ("commands", json!({"x": "fetch wren"})),
            ("command", json!({"linux": "fetch wren"})),
            ("servers.x.arguments", json!([PLANTED])),
            ("authtoken", json!(PLANTED)),
            ("dbPassword", json!(PLANTED)),
            (
                "providers",
                json!([{"name": "x", "auth": {"value": PLANTED}}]),
            ),
            ("http", json!({"headers": {"X-Team": PLANTED}})),
            ("notify", json!(["curl", PLANTED])),
            ("after", json!(["curl", "--token", PLANTED])),
            ("after", json!(["curl", "-u", "me:wren"])),
            ("after", json!(["--password=wren"])),
            ("after", json!(["--header=X-Api-Key:wren"])),
            ("after", json!("curl -u me:wren")),
            ("after", json!("curl -H \"X-Api-Key: wren\"")),
            ("after", json!("TOKEN=wren fetch")),
            ("after", json!("Authorization: Bearer wren")),
            ("fetch_command", json!("fetch wren")),
            ("db", json!("Server=x;Password=wren")),
            ("proxy", json!("me:wren@proxy.example:8080")),
            ("proxy", json!("git:wren@git.example")),
            ("proxy", json!("git:wren@git.example/team")),
            ("login", json!("password = wren")),
            ("proxy", json!("https://user:wren@proxy.example:8080")),
            ("proxy", json!("https://user:a/wren@proxy.example")),
            ("proxy", json!("https://wren@github.com/a/b")),
            ("proxy", json!("https://hooks.example/services/wren")),
            ("proxy", json!("https://api.example?k=wren")),
            ("servers.x.args", json!([PLANTED])),
            ("git", json!({"https://me:wren@git.example": true})),
            ("permissions.allow", json!(["Bash(curl -u me:wren x)"])),
            ("permissions.allow", json!(["Bash(mysql -pwren:*)"])),
            ("permissions.allow", json!(["Bash(TOKEN=wren fetch:*)"])),
            (
                "permissions.allow",
                json!(["WebFetch(https://x.example/wren)"]),
            ),
        ] {
            let shown = setting(key, &value).to_string();
            assert!(value.to_string().contains(PLANTED), "{key}: {value}");
            assert!(!shown.contains(PLANTED), "{key}: {value} gives {shown}");
        }
        for key in ["password", "tokens.pin", "auth_token_pin"] {
            assert_eq!(setting(key, &json!(482_913)), json!(HIDDEN), "{key}");
        }
    }

    #[test]
    fn a_planted_secret_is_in_no_other_part_of_the_result() {
        let some = |text: &str| Some(text.to_owned());
        let hooks = [
            "notify wren",
            "-wren",
            "TOKEN=wren notify",
            "TOKEN=\"a wren\" notify",
            "https://hooks.example/wren",
        ];
        let servers = ["npx server wren", "https://u:wren@mcp.example/wren"];
        let mut shape = Shape {
            hooks: hooks
                .iter()
                .map(|text| Hook {
                    run: (*text).into(),
                    matcher: some("Bash(TOKEN=wren)"),
                    status: some("password: wren"),
                    note: some("sent to https://me:wren@hooks.example"),
                    at: HookAt {
                        name: some("token=wren"),
                        ..HookAt::default()
                    },
                    ..Hook::default()
                })
                .collect(),
            servers: servers
                .iter()
                .map(|text| Server {
                    name: "https://me:wren@mcp.example".into(),
                    run: (*text).into(),
                    why: some("--token wren"),
                    ..Server::default()
                })
                .collect(),
            settings: vec![Setting {
                key: "url.https://me:wren@git.example".into(),
                why: some("api_key=wren"),
                ..Setting::default()
            }],
            facts: vec![Fact {
                about: "password".into(),
                value: some(PLANTED),
                basis: Basis::Inferred,
                from: "https://me:wren@docs.example".into(),
                why: some("secret=wren"),
                modes: vec![],
            }],
            notes: vec!["auth_token=wren is not read".into()],
            ..Shape::default()
        };
        hide(&mut shape, false);
        let text = serde_json::to_string_pretty(&shape).unwrap();
        assert!(!text.contains(PLANTED), "{text}");
    }

    #[test]
    fn a_key_is_known_by_its_look_where_nothing_names_it() {
        for text in [
            "sk-abc",
            "use ghp_abc now",
            "x:eyJhbGciOi",
            "a1b2c3d4e5f6a7b8c9d0e1f2",
            "8f14e45f-ceea-467f-9c2c-0123456789ab",
            "ctx7sk-8f14e45f-ceea-467f-9c2c-0123456789ab",
            "AKIAABCDEFGHIJKLMNOP",
            "hf_abcdefghijklmnopqrstuv",
            "-----BEGIN PRIVATE KEY-----",
        ] {
            assert_eq!(tidy(text, true), HIDDEN, "{text}");
        }
    }

    #[test]
    fn an_ordinary_value_is_shown_as_it_is() {
        for (key, value) in [
            ("model", json!("claude-haiku-4-5-20251001")),
            ("max_output_tokens", json!(4096)),
            ("tokens", json!({"budget": 32000})),
            ("tool_output_token_limit", json!(10000)),
            ("tokenBudget", json!(2000)),
            ("auth.timeout_ms", json!(5000)),
            ("mcp_oauth_callback_port", json!(4000)),
            ("bypass", json!("no")),
            ("hub", json!("hf_hub_download")),
            ("env_key", json!("XAI_API_KEY")),
            ("bearer_token_env_var", json!("X_TOKEN")),
            ("model", json!("vertex:claude-sonnet-4-5@20250929")),
            ("keybindings", json!({"keys": ["ctrl+k"], "hotkey": "f1"})),
            ("keybindings.submit", json!("ctrl+enter")),
            ("keybindings", json!([{"key": "ctrl+k", "does": "clear"}])),
            ("security.auth.selectedType", json!("oauth-personal")),
            ("ui.show_header", json!(true)),
            (
                "permissions.deny",
                json!([
                    "WebFetch",
                    "Bash(rm -rf:*)",
                    "Bash(git push --force:*)",
                    "Bash(gh auth:*)",
                    "WebFetch(domain:docs.example)",
                    "Read(./.env)"
                ]),
            ),
            ("skills.paths", json!(["~/skills", "/srv/skills"])),
            (
                "packages",
                json!([
                    "npm:@scope/ext@1.0",
                    "git:github.com/a/b@v1",
                    "https://github.com/a/b",
                    "git@github.com:a/b"
                ]),
            ),
            ("editor", json!("vim - the small one")),
            ("temperature", json!("-1")),
            ("theme", json!("dark")),
            ("telemetry", json!(false)),
        ] {
            assert_eq!(setting(key, &value), value, "{key}");
        }
        for text in [
            "https://docs.example/en/auth#trust",
            "/home/u/.grok/config.toml",
            "codex-rs/core/src/auth.rs:20",
            "the project is not trusted",
            "/home/u/.grok/config.toml does not read as TOML: line 3",
        ] {
            assert_eq!(prose(text), text);
        }
    }

    #[test]
    fn a_command_says_its_program_and_an_address_its_host() {
        for (text, shown) in [
            ("", ""),
            ("guard", "guard"),
            ("guard --check", "guard, and 1 more word"),
            ("/usr/bin/env bash -c x", "/usr/bin/env, and 3 more words"),
            ("https://mcp.example", "https://mcp.example"),
            ("https://mcp.example/v1/sse", "https://mcp.example/…"),
            ("A=1 guard", COMMAND),
        ] {
            assert_eq!(run(text), shown, "{text}");
        }
        assert_eq!(
            setting("notify", &json!(["say", "done", "now"])),
            json!(["say", "and 2 more, not shown"])
        );
    }
}
