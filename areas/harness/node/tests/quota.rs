//! `harness_show_quota` on an isolated node whose home holds a Claude sign-in,
//! a Codex session and fake `curl`, `agy-account` and `grok`.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use ahjo_testkit::{fresh_dir, node::Node, sessions};
use serde_json::json;

fn program(dir: &Path, name: &str, body: &str) {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn each_harness_says_what_is_left_and_one_that_cannot_says_why() {
    let home = fresh_dir("ahjo-harness-quota-home");
    let bin = home.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    std::fs::write(
        home.join(".claude/.credentials.json"),
        r#"{"claudeAiOauth":{"accessToken":"secret-token"}}"#,
    )
    .unwrap();
    // curl gets the token on stdin, never in its arguments. Only shell
    // builtins: the node's path holds nothing but these fakes.
    program(
        &bin,
        "curl",
        &format!(
            "case \"$*\" in *secret-token*) echo token in args >&2; exit 2;; esac\n\
             while IFS= read -r l; do case $l in *'Bearer secret-token'*) ok=1;; esac; done\n\
             [ \"$ok\" = 1 ] || exit 3\n\
             printf '%s\\n200' '{}'",
            r#"{"five_hour":{"utilization":100.0,"resets_at":"2099-01-01T05:00:00+00:00"},"seven_day":{"utilization":92.0,"resets_at":"2099-01-03T17:00:00+00:00"}}"#
        ),
    );
    program(
        &bin,
        "agy-account",
        &format!(
            "[ \"$*\" = 'list --json' ] || exit 4\necho '{}'",
            r#"{"accounts":[{"name":"main","left":60,"reset":"2099-01-08T11:00:00Z","at":100},{"name":"kept","left":0,"reset":"2099-01-08T11:00:00Z","at":100,"for":"tavern"},{"name":"two","left":20,"reset":"2099-01-07T11:00:00Z","at":90}]}"#
        ),
    );
    program(
        &bin,
        "grok",
        &format!(
            "[ \"$*\" = 'usage --json' ] || exit 4\n[ ! -e out ] || {{ echo 'not signed in' >&2; exit 1; }}\necho '{}'",
            r#"{"status":"ok","period":"weekly","usedPercent":25,"resetsAt":"2099-01-08T11:00:00Z","partialFailure":null}"#
        ),
    );
    let day = home.join(".codex/sessions/2099/01/01");
    std::fs::create_dir_all(&day).unwrap();
    let reading = |used: f64| {
        json!({"timestamp":"2099-01-01T10:00:00Z","type":"event_msg","payload":{"type":"token_count",
            "rate_limits":{"primary":{"used_percent":10.0,"window_minutes":300,"resets_at":1},
                           "secondary":{"used_percent":used,"window_minutes":10080,"resets_at":4_100_000_000_i64}}}})
        .to_string()
    };
    std::fs::write(
        day.join("rollout-a.jsonl"),
        format!(
            "{}\n{{\"type\":\"other\"}}\n{}\n",
            reading(30.0),
            reading(44.0)
        ),
    )
    .unwrap();

    let config = format!(
        "[harness]\nhome = {home:?}\npath = [{bin:?}]\nquota = [\"claude\", \"codex\", \"agy\", \"grok\"]\n"
    );
    let node = Node::start(&[sessions::LISTING, ahjo_harness::LISTING], &config)
        .await
        .unwrap();
    let quotas = node.call("harness_show_quota", json!({})).await.unwrap();
    let h = &quotas["harnesses"];
    assert_eq!(h[0]["harness"], "claude", "{quotas}");
    assert_eq!(h[0]["week"]["left"], 8.0, "{quotas}");
    assert_eq!(h[0]["five_hours"]["left"], 0.0);
    // Codex's last reading counts; a window reset since is full again.
    assert_eq!(h[1]["harness"], "codex");
    assert_eq!(h[1]["week"]["left"], 56.0);
    assert_eq!(h[1]["five_hours"], json!({"left": 100.0}));
    // agy: the accounts it counts, not the one kept for another use.
    assert_eq!(h[2]["week"]["left"], 40.0, "{quotas}");
    assert_eq!(h[2]["accounts"][1]["kept_for"], "tavern");
    assert_eq!(h[2]["read_at"], 90);
    assert_eq!(h[3]["harness"], "grok");
    assert_eq!(h[3]["week"]["left"], 75.0, "{quotas}");

    std::fs::remove_file(home.join(".claude/.credentials.json")).unwrap();
    std::fs::write(home.join("out"), "").unwrap();
    let quotas = node.call("harness_show_quota", json!({})).await.unwrap();
    let error = quotas["harnesses"][0]["error"].as_str().unwrap();
    assert!(error.contains("no Claude sign-in"), "{error}");
    assert!(error.contains("start claude"), "{error}");
    assert_eq!(quotas["harnesses"][3]["error"], "grok: not signed in");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_node_reads_only_the_harnesses_its_config_names() {
    let home = fresh_dir("ahjo-harness-quota-named");
    let config = format!("[harness]\nhome = {home:?}\npath = []\nquota = []\n");
    let node = Node::start(&[sessions::LISTING, ahjo_harness::LISTING], &config)
        .await
        .unwrap();
    let quotas = node.call("harness_show_quota", json!({})).await.unwrap();
    assert_eq!(quotas, json!({"harnesses": []}));

    let config = format!("[harness]\nhome = {home:?}\nquota = [\"pi\"]\n");
    let refused = Node::start(&[sessions::LISTING, ahjo_harness::LISTING], &config).await;
    let error = format!(
        "{:#}",
        refused.err().expect("an unknown harness is refused")
    );
    assert!(error.contains("quota names pi"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn refresh_reads_only_the_requested_configured_plan_and_bypasses_cache() {
    let home = fresh_dir("ahjo-quota-refresh");
    let bin = home.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(home.join(".codex")).unwrap();
    std::fs::write(
        home.join(".codex/auth.json"),
        r#"{"tokens":{"access_token":"test-secret","account_id":"plan"}}"#,
    )
    .unwrap();
    program(
        &bin,
        "curl",
        r#"
case "$*" in *test-secret*) exit 2;; esac
while IFS= read -r line; do
    case $line in
        *chatgpt.com/backend-api/wham/usage*) usage=yes;;
        *'Bearer test-secret'*) token=yes;;
        *'ChatGPT-Account-Id: plan'*) account=yes;;
    esac
done
[ "$usage$token$account" = yesyesyes ] || exit 3
printf '%s\n200' '{"rate_limit":{"secondary_window":{"limit_window_seconds":18000,"used_percent":18,"reset_at":123},"primary_window":{"limit_window_seconds":604800,"used_percent":52,"reset_at":456}}}'"#,
    );
    program(
        &bin,
        "agy-account",
        r#"
[ "$*" = 'list --json --fresh' ] || exit 4
echo '{"accounts":[{"name":"main","left":71,"at":123}]}'"#,
    );
    let config =
        format!("[harness]\nhome = {home:?}\npath = [{bin:?}]\nquota = [\"openai\", \"agy\"]\n");
    let node = Node::start(&[sessions::LISTING, ahjo_harness::LISTING], &config)
        .await
        .unwrap();
    let read = node
        .call("harness_show_quota", json!({"refresh":"openai"}))
        .await
        .unwrap();
    let rows = read["harnesses"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0]["week"],
        json!({"left":48.0,"resets_at":456}),
        "{read}"
    );
    assert_eq!(rows[0]["five_hours"]["left"], 82.0);
    let read = node
        .call("harness_show_quota", json!({"refresh":"agy"}))
        .await
        .unwrap();
    assert_eq!(read["harnesses"][0]["week"]["left"], 71.0, "{read}");
    assert!(
        node.call("harness_show_quota", json!({"refresh":"claude"}))
            .await
            .is_err()
    );
}

/// agy answers only once Claude has been asked, which it never is while the
/// node waits for agy first.
#[tokio::test(flavor = "multi_thread")]
async fn plans_are_read_at_the_same_time_and_keep_their_order() {
    let home = fresh_dir("ahjo-quota-together");
    let bin = home.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    std::fs::write(
        home.join(".claude/.credentials.json"),
        r#"{"claudeAiOauth":{"accessToken":"secret-token"}}"#,
    )
    .unwrap();
    let asked = home.join("asked");
    program(
        &bin,
        "curl",
        &format!(
            "while IFS= read -r l; do :; done\n: > '{}'\nprintf '<html>secret-token\\n401'",
            asked.display()
        ),
    );
    program(
        &bin,
        "agy-account",
        &format!(
            "n=0\nwhile [ ! -e '{}' ]; do n=$((n+1)); [ $n -lt 200 ] || exit 5; /bin/sleep 0.05; done\n\
             echo '{{\"accounts\":[{{\"name\":\"main\",\"left\":71,\"at\":123}}]}}'",
            asked.display()
        ),
    );
    let config = format!(
        "[harness]\nhome = {home:?}\npath = [{bin:?}]\nquota = [\"agy\", \"claude\", \"openai\"]\n"
    );
    let node = Node::start(&[sessions::LISTING, ahjo_harness::LISTING], &config)
        .await
        .unwrap();
    let read = node.call("harness_show_quota", json!({})).await.unwrap();
    let h = &read["harnesses"];
    assert_eq!(h[0]["harness"], "agy", "{read}");
    assert_eq!(h[0]["week"]["left"], 71.0, "{read}");
    // One that fails says why, without the page or the token, and touches
    // no other.
    let error = h[1]["error"].as_str().unwrap();
    assert!(error.contains("sign-in has expired"), "{error}");
    assert!(!read.to_string().contains("secret-token"), "{read}");
    let error = h[2]["error"].as_str().unwrap();
    assert!(
        error.contains("no OpenAI sign-in at ~/.codex/auth.json"),
        "{error}"
    );
    assert!(error.contains("run codex login"), "{error}");
    for garbled in ["{", r#"{"tokens":{}}"#] {
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::write(home.join(".codex/auth.json"), garbled).unwrap();
        let read = node
            .call("harness_show_quota", json!({"refresh":"openai"}))
            .await
            .unwrap();
        let error = read["harnesses"][0]["error"].as_str().unwrap();
        assert!(error.contains("holds no OpenAI plan sign-in"), "{error}");
        assert!(error.contains("run codex login"), "{error}");
    }
    // A character that would end curl's config line, or start another.
    std::fs::remove_file(&asked).unwrap();
    for token in ["a\"b", "a\\b", "a\nb", "a\rb", ""] {
        let sign_in = json!({"tokens": {"access_token": token, "account_id": "plan"}});
        std::fs::write(home.join(".codex/auth.json"), sign_in.to_string()).unwrap();
        let read = node
            .call("harness_show_quota", json!({"refresh":"openai"}))
            .await
            .unwrap();
        let error = read["harnesses"][0]["error"].as_str().unwrap();
        assert!(error.contains("cannot be used"), "{token:?}: {error}");
        assert!(error.contains("run codex login"), "{token:?}: {error}");
        assert!(!asked.exists(), "{token:?} reached curl");
    }
}

/// After a 429 only a person's press reaches the provider before the time
/// it gave (ahjo-ijqw), and the names alone ask nobody (ahjo-2ig7).
#[tokio::test(flavor = "multi_thread")]
async fn a_plan_asked_too_often_rests_for_every_caller_but_a_press() {
    let home = fresh_dir("ahjo-quota-rests");
    let bin = home.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    std::fs::write(
        home.join(".claude/.credentials.json"),
        r#"{"claudeAiOauth":{"accessToken":"secret-token"}}"#,
    )
    .unwrap();
    let (asked, well) = (home.join("asked"), home.join("well"));
    program(
        &bin,
        "curl",
        &format!(
            "while IFS= read -r l; do :; done\necho x >> '{}'\n\
             [ -e '{}' ] || {{ printf '{{}}\\n429 1800'; exit; }}\n\
             printf '%s\\n200 ' '{{\"seven_day\":{{\"utilization\":92.0}}}}'",
            asked.display(),
            well.display()
        ),
    );
    let config = format!("[harness]\nhome = {home:?}\npath = [{bin:?}]\nquota = [\"claude\"]\n");
    let node = Node::start(&[sessions::LISTING, ahjo_harness::LISTING], &config)
        .await
        .unwrap();
    let times = || std::fs::read_to_string(&asked).map_or(0, |s| s.lines().count());
    let read = async |ask: serde_json::Value| {
        let all = node.call("harness_show_quota", ask).await.unwrap();
        all["harnesses"][0].clone()
    };

    assert_eq!(
        read(json!({"names": true})).await,
        json!({"harness": "claude"})
    );
    assert_eq!(times(), 0, "the names ask nobody");
    for ask in [json!({}), json!({}), json!({"refresh": "claude"})] {
        let row = read(ask).await;
        let error = row["error"].as_str().unwrap();
        assert!(error.contains("try again in 30 min"), "{error}");
        assert_eq!(times(), 1, "it rests for every caller");
    }
    std::fs::write(&well, "").unwrap();
    let pressed = json!({"refresh": "claude", "pressed": true});
    assert_eq!(read(pressed).await["week"]["left"], 8.0);
    assert_eq!(times(), 2);
    assert_eq!(read(json!({})).await["week"]["left"], 8.0);
    assert_eq!(times(), 3, "an answer ends the rest");
}
