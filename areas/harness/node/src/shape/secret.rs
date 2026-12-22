//! What a result shows of a value that may be a secret. Everything a harness
//! that is only shown answers with passes through [`hide`], whatever its
//! reader put there; the file itself, which the result names, is where the
//! user reads the rest. A secret is told by the names on the way to it, by
//! where it stands and by its look, and what is in doubt is hidden. One case
//! cannot be told: a short word under a key that says nothing. A reader
//! leaves out a setting it knows to hold a secret under such a key.
//! Its own words pass here too, so it writes `the key x` and not `key: x`.

use ahjo_harness_contract::shape::Shape;
use serde_json::Value;
use std::path::Path;

/// What stands for a value that is not shown.
pub const HIDDEN: &str = "(set, not shown)";

/// What stands for a command whose program cannot be told from the rest.
const COMMAND: &str = "a command, not shown";

/// Takes what may be a secret out of `shape`.
pub fn hide(shape: &mut Shape) {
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
        h.run = run(&h.run);
        said(&mut h.matcher);
        said(&mut h.status);
        said(&mut h.note);
        said(&mut h.at.name);
    }
    for s in &mut shape.settings {
        s.value = setting(&s.key, &s.value);
        s.key = prose(&s.key);
        said(&mut s.why);
    }
    for s in &mut shape.servers {
        s.name = prose(&s.name);
        s.run = run(&s.run);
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
    let under = key.split('.').fold(Under::default(), Under::key);
    inside(value, under)
}

/// What the keys on the way to a value say about it.
#[derive(Clone, Copy, Default)]
struct Under {
    /// Every value here may be a secret, whatever its own key is
    /// (`env`, `headers`).
    whole: bool,
    /// A key names a secret.
    named: bool,
    /// The last one tells about a secret and is none: `auth_type`.
    plain: bool,
    /// It counts tokens: `max_tokens`, `token_limit`.
    counted: bool,
    /// It asks for the name of a variable: `env_key`.
    variable: bool,
    /// The value is a command line.
    command: bool,
    /// The keys here are those of a keyboard.
    keyboard: bool,
}

impl Under {
    fn key(self, key: &str) -> Under {
        let parts = parts(key);
        let is = |words: &[&str]| parts.iter().any(|p| words.contains(&p.as_str()));
        let last = parts.last().map(String::as_str).unwrap_or_default();
        let keyboard = self.keyboard
            || is(&[
                "keybinding",
                "keybindings",
                "keymap",
                "shortcuts",
                "hotkeys",
            ]);
        Under {
            whole: self.whole
                || is(&["env", "envs", "environment"])
                || is(&["header", "headers", "args", "argv", "arguments"]),
            named: self.named || names_secret(key) || !keyboard && names_key(key),
            plain: PLAIN.contains(&last),
            counted: self.counted || is(&["tokens"]) || is(&["token"]) && last != "token",
            variable: !self.whole && parts.len() > 1 && is(&["env"]),
            command: self.command || is(COMMANDS),
            keyboard,
        }
    }

    /// Whether a text or number here is a secret by where it stands.
    fn hides(self) -> bool {
        self.whole || self.named && !self.plain
    }
}

/// What a key ends with that tells about a secret and is none: `auth_type`,
/// `token_file`.
const PLAIN: &[&str] = &[
    "type", "method", "mode", "provider", "kind", "path", "file", "dir", "url", "endpoint",
];

/// Keys whose value is a command line.
const COMMANDS: &[&str] = &[
    "command", "commands", "cmd", "exec", "script", "scripts", "helper", "notify", "run",
];

fn inside(value: &Value, under: Under) -> Value {
    match value {
        Value::Null | Value::Bool(_) => value.clone(),
        Value::Number(_) if !under.hides() || under.counted && !under.whole => value.clone(),
        Value::Number(_) => HIDDEN.into(),
        Value::String(text) if under.variable && is_variable(text) => value.clone(),
        Value::String(_) if under.hides() => HIDDEN.into(),
        Value::String(text) if under.command => run(text).into(),
        Value::String(text) => words(text).into(),
        Value::Array(list) => {
            let under = Under {
                plain: false,
                ..under
            };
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
fn run(text: &str) -> String {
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
    let (tool, asked) = text.strip_suffix(')')?.split_once('(')?;
    if tool.is_empty() || !tool.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return None;
    }
    // `-u me:x`, `-px`, `-H "Name: x"`.
    let signs_in =
        |word: &str| word.starts_with("-u") || word.starts_with("-p") || word.starts_with("-H");
    let asked = asked.strip_suffix(":*").unwrap_or(asked);
    if asked.split_whitespace().any(signs_in) || looks_secret(asked) {
        return Some(format!("{tool}({COMMAND})"));
    }
    let shown: Vec<String> = text.split_whitespace().map(|w| address(w, true)).collect();
    Some(shown.join(" "))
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
fn is_option(word: &str) -> bool {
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
        "credential",
        "credentials",
    ];
    /// Before `key` or `keys`, wherever in the name they are.
    const KEYS_TO: &[&str] = &[
        "access", "api", "app", "client", "master", "private", "secret", "service", "signing",
    ];
    let parts = parts(name);
    parts
        .iter()
        .any(|p| WORDS.contains(&p.as_str()) || ENDS.iter().any(|end| p.ends_with(end)))
        || parts.windows(2).any(|pair| {
            KEYS_TO.contains(&pair[0].as_str()) && matches!(pair[1].as_str(), "key" | "keys")
        })
}

/// A name that ends in a key: `exa_key`, `keys`. Of a keyboard it is none.
fn names_key(name: &str) -> bool {
    let parts = parts(name);
    let last = parts.last().map(String::as_str).unwrap_or_default();
    last.ends_with("key") || last.ends_with("keys")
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
    // `password: x`, `password = x`.
    let named_before = |pair: &[&str]| {
        let name = pair[0].trim_end_matches([':', '=']);
        let sets = name.len() < pair[0].len() || matches!(pair[1], ":" | "=");
        sets && (names_secret(name) || names_key(name))
    };
    text.contains("-----BEGIN")
        || words.windows(2).any(named_before)
        || words.iter().any(|word| {
            is_option(word) && (names_secret(word) || names_key(word))
                || word.eq_ignore_ascii_case("bearer")
                || assigns_secret(word)
                || signs_in(word)
                || is_key(word)
        })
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
        let path = after.starts_with(':') && name.contains('/');
        let name = name.rsplit('/').next().unwrap_or(name);
        if after.len() > 1 && !path && (names_secret(name) || names_key(name)) {
            return true;
        }
        rest = &after[1..];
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
        "github_pat_",
        "glpat-",
        "xai-",
        "xoxb-",
        "xoxp-",
        "AIza",
        "AKIA",
        "eyJ",
    ];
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
        assert_eq!(setting("password", &json!(482_913)), json!(HIDDEN));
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
        hide(&mut shape);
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
