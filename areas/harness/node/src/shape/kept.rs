//! Values hidden from chats, of a harness Ahjo edits. What may be a secret is
//! answered to a chat as a stand-in with a tag, `(set, not shown 3f9a2c1b)`; the rest is answered
//! as the file has it, since the user edits that text. An edit that gives a
//! stand-in back, in the file and at the key it was read from, keeps the
//! value; anywhere else it is refused, so a value can neither be moved to
//! where it is shown nor be overwritten by its own stand-in.
//!
//! A place is the way of keys and lists to it, never the dotted text: a key
//! may hold a dot, and `a.b` can then be two places.
//!
//! The tag tells one hidden value from another. It is keyed for this run of
//! the node, since a short secret could be guessed from a plain hash. It goes
//! by the dotted text, which is all a setting is shown with; two places with
//! one text have the same tag only while they hold the same value.

use super::secret::{self, HIDDEN, Under, is_option, tells_secret};
use ahjo_core::Error;
use ahjo_harness_contract::shape::{STALE, not_shown};
use ahjo_node_kit::mcp::through_connectors;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::LazyLock;

static KEY: LazyLock<String> = LazyLock::new(ahjo_node_kit::identity::new_id);

/// One step on the way to a value. Which item of a list it was does not
/// matter, but an item is not put back as the list, nor the list as an item.
#[derive(Clone, Debug, PartialEq)]
enum Step {
    Key(String),
    Item,
}

fn way(names: &[&str]) -> Vec<Step> {
    names.iter().map(|k| Step::Key((*k).to_owned())).collect()
}

fn dotted(way: &[Step]) -> String {
    let steps = way.iter().map(|step| match step {
        Step::Key(name) => name,
        Step::Item => "[]",
    });
    steps.collect::<Vec<_>>().join(".")
}

fn on(way: &[Step], step: Step) -> Vec<Step> {
    [way, &[step]].concat()
}

fn stand_in(file: &str, way: &[Step], value: &Value) -> String {
    let tag = tag(&KEY, file, way, value);
    format!("{} {tag})", HIDDEN.trim_end_matches(')'))
}

fn tag(run: &str, file: &str, way: &[Step], value: &Value) -> String {
    let mut hash = Sha256::new();
    for part in [run, file, &dotted(way), &value.to_string()] {
        hash.update(part.len().to_le_bytes());
        hash.update(part);
    }
    let hash = hash.finalize();
    hash[..4].iter().map(|b| format!("{b:02x}")).collect()
}

/// The value of the setting `key` (dotted) in `file`, as it is answered.
pub fn setting(file: &str, key: &str, value: &Value) -> Value {
    Kept::new(file).show(&way(&[key]), value, Under::at(key))
}

/// What a hook of `event` in `file` runs, as it is answered.
pub fn command(file: &str, event: &str, run: &str) -> String {
    if !tells_secret(run) {
        return run.to_owned();
    }
    let stand_in = stand_in(file, &way(&["hooks", event, "run"]), &run.into());
    match secret::run(run) {
        told if told == secret::COMMAND => stand_in,
        told => format!("{told} {stand_in}"),
    }
}

/// What a hook of `event` in `file` matches, as it is answered.
pub fn matcher(file: &str, event: &str, matcher: &str) -> String {
    if !tells_secret(matcher) {
        return matcher.to_owned();
    }
    stand_in(file, &way(&["hooks", event, "matcher"]), &matcher.into())
}

/// A name in a file. An edit cannot give a hidden one back.
pub fn name(text: &str) -> String {
    if tells_secret(text) { HIDDEN } else { text }.to_owned()
}

/// Whether `text` stands for a value that is not shown: only a chat, the one
/// caller that is given such a text, can give one back.
pub fn is_stand_in(text: &str) -> bool {
    through_connectors() && not_shown(text)
}

/// `given` for the setting of `file` that the `names` lead to; for a chat,
/// each stand-in in it replaced by the value it stands for in `now`, what the
/// file has there.
pub fn put_back(
    file: &str,
    names: &[&str],
    given: &Value,
    now: Option<&Value>,
) -> Result<Value, Error> {
    match through_connectors() {
        true => restored(file, names, given, now),
        false => Ok(given.clone()),
    }
}

fn restored(
    file: &str,
    names: &[&str],
    given: &Value,
    now: Option<&Value>,
) -> Result<Value, Error> {
    let mut kept = Kept::new(file);
    if let Some(now) = now {
        kept.show(&way(names), now, Under::at(&names.join(".")));
    }
    kept.fill(&way(names), given)
}

/// The refusal of a stand-in that stands for nothing where it is given.
pub fn unknown() -> Error {
    Error::new(
        STALE,
        "a value that is not shown can only be left as it is, where it was read; \
         read it again, or give the value itself",
    )
}

/// The hidden values met in one file, each with its place and stand-in.
struct Kept<'a> {
    file: &'a str,
    values: Vec<(Vec<Step>, String, Value)>,
}

impl Kept<'_> {
    fn new(file: &str) -> Kept<'_> {
        Kept {
            file,
            values: vec![],
        }
    }

    fn keep(&mut self, way: &[Step], value: &Value) -> Value {
        let stand_in = stand_in(self.file, way, value);
        self.values
            .push((way.to_vec(), stand_in.clone(), value.clone()));
        stand_in.into()
    }

    fn show(&mut self, way: &[Step], value: &Value, under: Under) -> Value {
        match (under.shows(value), value) {
            (Some(true), _) => value.clone(),
            (Some(false), _) => self.keep(way, value),
            (None, Value::String(text)) if tells_secret(text) => self.keep(way, value),
            (None, Value::Array(list)) => {
                let under = under.in_list();
                // A command's words tell only together: `--token`, `x`.
                let words: Option<Vec<&str>> = list.iter().map(Value::as_str).collect();
                if let Some(words) = words
                    && !under.hides()
                    && (under.command || words.iter().any(|w| is_option(w)))
                {
                    return if tells_secret(&words.join(" ")) {
                        self.keep(way, value)
                    } else {
                        value.clone()
                    };
                }
                let item = on(way, Step::Item);
                list.iter().map(|x| self.show(&item, x, under)).collect()
            }
            (None, Value::Object(map)) => map
                .iter()
                .map(|(k, x)| {
                    let shown = self.show(&on(way, Step::Key(k.clone())), x, under.key(k));
                    (name(k), shown)
                })
                .collect::<serde_json::Map<_, _>>()
                .into(),
            (None, _) => value.clone(),
        }
    }

    fn fill(&self, way: &[Step], given: &Value) -> Result<Value, Error> {
        Ok(match given {
            Value::String(text) if not_shown(text) => self
                .values
                .iter()
                .find(|(at, stand_in, _)| at == way && stand_in == text)
                .map(|(.., value)| value.clone())
                .ok_or_else(unknown)?,
            Value::Array(list) => {
                let item = on(way, Step::Item);
                list.iter()
                    .map(|x| self.fill(&item, x))
                    .collect::<Result<_, _>>()?
            }
            Value::Object(map) => map
                .iter()
                .map(|(k, x)| {
                    if not_shown(k) {
                        return Err(unknown());
                    }
                    Ok((k.clone(), self.fill(&on(way, Step::Key(k.clone())), x)?))
                })
                .collect::<Result<serde_json::Map<_, _>, _>>()?
                .into(),
            other => other.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const FILE: &str = "/home/u/.claude/settings.json";

    /// `text` without its stand-ins' tags: a tag is random hex, which can hold
    /// the digits of a secret by chance.
    fn without_tags(text: &str) -> String {
        let mut parts = text.split("(set, not shown ");
        let mut out = parts.next().unwrap_or_default().to_owned();
        for part in parts {
            let (tag, rest) = part.split_once(')').expect("a stand-in ends");
            assert!(
                tag.len() == 8 && tag.bytes().all(|b| b.is_ascii_hexdigit()),
                "{tag}"
            );
            out.push_str(rest);
        }
        out
    }

    fn put_back(file: &str, key: &str, given: &Value, now: Option<&Value>) -> Result<Value, Error> {
        let names: Vec<&str> = key.split('.').collect();
        super::restored(file, &names, given, now)
    }

    #[test]
    fn a_secret_is_shown_nowhere_and_put_back_where_it_was() {
        for (key, value) in [
            ("env.PLACE", json!("wren")),
            ("env", json!({"A": "wren", "PORT": 4000})),
            ("api_key", json!("wren")),
            ("password", json!(482_913)),
            ("shell_environment_policy.set", json!({"A": "wren"})),
            (
                "model_providers.corp",
                json!({"base_url": "https://x.example/v1", "http_headers": {"X-Team": "wren"}}),
            ),
            ("notify", json!(["ntfy-send", "--token", "wren"])),
            ("notify", json!(["curl", "-u", "me:wren", "x"])),
            ("apiKeyHelper", json!("curl -u me:wren https://x.example")),
            ("proxy", json!("https://me:wren@proxy.example:8080")),
            ("proxy", json!("https://me:a/wren@proxy.example")),
            (
                "pluginConfigs",
                json!({"x": {"options": {"apiKey2": "wren", "creds": "wren"}}}),
            ),
            (
                "model_providers.x",
                json!({"query_params": {"sig": "wren"}}),
            ),
            ("hook", json!("https://chat.example/api/webhooks/123/wren")),
            (
                "autoMode.environment",
                json!(["It is postgres://app:wren@db.example/x"]),
            ),
            (
                "autoMode.environment",
                json!(["The deploy key is sk-ant-wren"]),
            ),
            ("hook", json!("https://chat.example/bot123:wren/send")),
            ("hook", json!("https://maker.example/with/key/wren")),
            ("hook", json!("https://x.example/run?code=wren")),
            ("hook", json!("https://hooks.example/services/wren")),
            (
                "permissions.allow",
                json!([
                    "WebFetch",
                    "Bash(API_KEY=wren deploy:*)",
                    "Bash(mysql -pwren:*)"
                ]),
            ),
        ] {
            let shown = setting(FILE, key, &value);
            let text = shown.to_string();
            assert!(not_shown(&text) && !text.contains("wren"), "{key}: {text}");
            assert!(!without_tags(&text).contains("482"), "{key}: {text}");
            let back = |file, key, now| put_back(file, key, &shown, now);
            assert_eq!(back(FILE, key, Some(&value)).unwrap(), value, "{key}");
            // Not elsewhere, and not once the value is another.
            assert_eq!(back("/b", key, Some(&value)).unwrap_err().code, STALE);
            assert_eq!(back(FILE, "other", Some(&value)).unwrap_err().code, STALE);
            assert_eq!(back(FILE, key, None).unwrap_err().code, STALE);
        }
    }

    #[test]
    fn what_stands_beside_a_hidden_value_can_change() {
        let now = json!({"base_url": "https://a.example", "http_headers": {"X-Team": "wren"}});
        let mut given = setting(FILE, "model_providers.corp", &now);
        given["base_url"] = json!("https://b.example");
        let saved = put_back(FILE, "model_providers.corp", &given, Some(&now)).unwrap();
        assert_eq!(
            saved,
            json!({"base_url": "https://b.example", "http_headers": {"X-Team": "wren"}})
        );
        // A header's value does not go where it would be shown.
        given["base_url"] = given["http_headers"]["X-Team"].clone();
        assert!(put_back(FILE, "model_providers.corp", &given, Some(&now)).is_err());
        // An item does not go in its list's place, nor a list in an item's.
        let now = json!(["wren"]);
        let item = setting(FILE, "auth.path", &now)[0].clone();
        assert!(not_shown(&item.to_string()), "{item}");
        assert!(put_back(FILE, "auth.path", &item, Some(&now)).is_err());
        let now = json!(["say", "--token", "wren"]);
        let given = json!([setting(FILE, "notify", &now), "x"]);
        assert!(put_back(FILE, "notify", &given, Some(&now)).is_err());
        // Nor through a key with a dot in it, which is another place.
        let now = json!({"set": {"TEAM": "wren"}});
        let hidden = setting(FILE, "shell_environment_policy", &now)["set"]["TEAM"].clone();
        for given in [
            json!({"set.TEAM": hidden}),
            json!({"set": {"TEAM": [hidden]}}),
        ] {
            let refused = put_back(FILE, "shell_environment_policy", &given, Some(&now));
            assert!(refused.is_err(), "{given}");
        }
        // Nor is a damaged one taken for a value.
        let damaged = json!(hidden.as_str().unwrap().trim_start_matches('('));
        assert!(put_back(FILE, "env.A", &damaged, None).is_err());
        // Nor does a name that is not shown become a key.
        let now = json!({"https://me:wren@git.example": "x"});
        let given = setting(FILE, "url", &now);
        assert!(!given.to_string().contains("wren"), "{given}");
        assert!(put_back(FILE, "url", &given, Some(&now)).is_err());
        let changed = json!(format!("{} and more", setting(FILE, "env.A", &json!("x"))));
        assert!(put_back(FILE, "env.A", &changed, Some(&json!("x"))).is_err());
    }

    #[test]
    fn what_holds_no_secret_is_as_the_file_has_it() {
        for (key, value) in [
            ("model", json!("claude-opus-5-6")),
            ("apiKeyHelper", json!("/home/u/bin/key.sh --for work")),
            ("awsAuthRefresh", json!("aws sso login --profile work")),
            ("cli_auth_credentials_store", json!("keyring")),
            ("shell_environment_policy.inherit", json!("core")),
            ("shell_environment_policy.exclude", json!(["AWS_*"])),
            ("skillOverrides.auth-review", json!("off")),
            ("skillOverrides", json!({"token-tidy": "off"})),
            ("otelHeadersHelper", json!("~/bin/otel-headers.sh")),
            (
                "autoMode.environment",
                json!(["The tokens there are test ones"]),
            ),
            ("sandbox.credentials", json!({"preset": "x"})),
            ("network.domains", json!({"auth.x.example": "allow"})),
            ("skillOverrides", json!({"env-setup": "off"})),
            ("otel.environment", json!("staging")),
            (
                "forceLoginOrgUUID",
                json!("8f14e45f-ceea-467f-9c2c-0123456789ab"),
            ),
            (
                "allowedHttpHookUrls",
                json!(["https://hooks.example.com/*"]),
            ),
            (
                "permissions.dev",
                json!({"filesystem": {"**/*.env": "none", "~/.aws/credentials": "none"}}),
            ),
            (
                "model_providers.corp",
                json!({
                    "env_key": "CORP_API_KEY",
                    "env_key_instructions": "Ask the team for one.",
                    "auth": {"command": "key.sh", "timeout_ms": 5000, "cwd": "/srv"},
                    "env_http_headers": {"X-Team": "CORP_TEAM"},
                    "base_url": "https://x.example/v1/chat?api-version=2",
                }),
            ),
            (
                "notify",
                json!(["notify-send", "--urgency", "low", "Codex"]),
            ),
            (
                "statusLine",
                json!({"type": "command", "command": "~/bin/line --width 80 | head -1"}),
            ),
            (
                "permissions.allow",
                json!([
                    "Bash(gh auth:*)",
                    "Bash(mkdir -p:*)",
                    "Bash(docker run -u 1000 -p 80:80:*)",
                    "WebFetch(domain:docs.example)"
                ]),
            ),
        ] {
            assert_eq!(setting(FILE, key, &value), value, "{key}");
        }
        for run in [
            "claude -p --max-tokens 4000 review",
            "curl -H 'Content-Type: application/json' http://localhost:3000/@me",
            "npx prettier --write \"$FILE\"",
            "curl -H \"Authorization: Bearer $GITHUB_TOKEN\" -u \"$NAME:$PASS\" https://x.example",
            "call --api-key ${API_KEY} --token=$TOKEN",
            "git clone https://$USER:$TOKEN@git.example/x.git",
            "TOKEN=$(gh auth token) notify",
            "docker run -u $(id -u):$(id -g) -p 80:80 x",
            "docker run -v $PWD:/w -v $(pwd):/x x",
            "TOKEN=$1 notify",
            "curl -b cookies.txt x",
            "gh auth login -p https",
            "git config user.name x",
            "grep -H TODO notes.md",
            "git clone ssh://git@git.example/x.git",
            "set -e; echo done",
        ] {
            assert_eq!(command(FILE, "Stop", run), run);
        }
    }

    #[test]
    fn a_hidden_hook_says_its_program_and_differs_from_the_next() {
        let one = command(FILE, "Stop", "curl -u me:wren x");
        let two = command(FILE, "Stop", "curl -u me:lark x");
        assert!(one.starts_with("curl, and 3 more words (set, not shown "));
        assert_ne!(one, two);
        // The tag cannot be worked out from a guess.
        let guess = tag(
            "",
            FILE,
            &way(&["hooks", "Stop", "run"]),
            &json!("curl -u me:wren x"),
        );
        assert!(!one.contains(&guess));
        for run in [
            "curl -ume:wren x",
            "curl -H 'X-Team: wren' x",
            "curl --header=X-Team:wren x",
            "TOKEN=wren notify",
            "sshpass -pwren ssh x",
            "sshpass -p wren ssh x",
            "curl -su me:wren x",
            "curl -sH 'X-Team: wren' x",
            "curl --proxy-user=me:wren x",
            "docker login -u me -p wren",
            "redis-cli -a wren ping",
            "curl -u 'me:$Wren2024wren' x",
            "mysql -p'$Wren2024wren' x",
            "curl https://me:$Wren2024wren@x.example",
            "curl -H 'X-Team: Basic wren' x",
            "curl -Ume:wren x",
            "twine upload -u me -p wren",
            "git config --global x.token wren",
            "call wss://wren@x.example",
            "curl -b session=wren x",
            "TOKEN=${TOKEN:-wren} notify",
            "TOKEN=$HOST-wren notify",
            "curl https://$USER:wren@x.example",
            "http -a me:wren x",
            "aws configure set aws_secret_access_key wren",
            "gh secret set API_KEY --body wren",
            "npm config set //registry.example/:_authToken wren",
            "curl -H \"Authorization: Basic $(echo -n me:wren | base64)\" x",
            "curl -H \"Authorization: Basic $(printf 'me:wren'|base64)\" x",
            "AUTH=$(base64 <<<me:wren); notify",
        ] {
            let shown = command(FILE, "Stop", run);
            assert!(not_shown(&shown) && !shown.contains("wren"), "{shown}");
        }
        for run in [
            "curl -H \"Authorization: Basic $(echo -n $U:$TOKEN | base64)\" x",
            "curl https://x.example/a | base64 -d",
            "docker run -p 27017:27017 mongo",
            "git config --global credential.helper store",
        ] {
            assert_eq!(command(FILE, "Stop", run), run);
        }
        // A login or a password of digits alone, and a key with no password.
        for (run, kept) in [
            ("http -a 1001:4829 https://x.example", "4829"),
            ("redis-cli -a 12:3407 ping", "3407"),
            ("docker login -u me -p 12:3407", "3407"),
            ("curl -u 4829131:99887766 x", "99887766"),
            ("curl -u wren: x", "wren"),
            ("curl --user=wren: x", "wren"),
        ] {
            let shown = command(FILE, "Stop", run);
            assert!(not_shown(&shown), "{shown}");
            assert!(!without_tags(&shown).contains(kept), "{shown}");
        }
        let run = "docker run -u 1000:1000 -p 80:80 mongo";
        assert_eq!(command(FILE, "Stop", run), run);
    }
}
