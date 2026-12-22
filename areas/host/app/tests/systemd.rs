//! A user's service exercised through the Processes page and the CLI on a
//! testkit node, against a systemctl the test writes, which keeps the
//! service's state in the test's folder: the user's own systemd is neither
//! read nor changed. The page's events come from a journalctl the test
//! writes too, which can read nothing.
#![cfg(target_os = "linux")]
use ahjo_app_kit::link::client::LinkState;
use ahjo_node_kit::{NodeClient, cli};
use ahjo_testkit::app::{Served, Started, click, serve, until};
use ahjo_testkit::node::Node;
use ahjo_testkit::tmux::{stubbed_path, write_script};
use gpui::TestAppContext;
use serde_json::{Value, json};
use std::path::PathBuf;

/// The one service there is.
const UNIT: &str = "ahjo-test-fixture.service";

/// A systemctl whose user manager holds [`UNIT`], linked and not enabled,
/// and whose system manager holds nothing. The unit's file is said to be in
/// a runtime folder, where a linked one is, and is not there. Beside it,
/// `state` says whether the service runs, and `actions` lists what it was
/// told to do.
const SYSTEMCTL: &str = r#"#!/bin/sh
here=$(dirname "$0")
if [ "$1" != --user ]; then echo '[]'; exit 0; fi
shift
unit=ahjo-test-fixture.service
case "$1" in
list-unit-files) echo "[{\"unit_file\":\"$unit\",\"state\":\"linked-runtime\",\"preset\":null}]" ;;
list-units) echo '[]' ;;
show)
  shift
  for a; do
    case "$a" in
    -*) ;;
    "$unit")
      if [ "$(cat "$here/state")" = running ]; then active=active sub=running; else active=inactive sub=dead; fi
      printf 'Id=%s\nDescription=Fixture\nLoadState=loaded\nActiveState=%s\nSubState=%s\nResult=success\nFragmentPath=%s\nUnitFileState=linked-runtime\nTransient=no\n\n' "$unit" "$active" "$sub" "/run/ahjo-test/systemd/user/$unit" ;;
    *) printf 'Id=%s\nLoadState=not-found\nActiveState=inactive\n\n' "$a" ;;
    esac
  done ;;
start | restart | stop)
  if [ "$2" != "$unit" ]; then echo "Unit $2 not found." >&2; exit 5; fi
  echo "$1" >>"$here/actions"
  if [ "$1" = stop ]; then echo stopped >"$here/state"; else echo running >"$here/state"; fi ;;
*) echo "refused" >&2; exit 1 ;;
esac
"#;

struct Fixture {
    config: PathBuf,
    /// Where the fake systemctl keeps its files.
    fakes: PathBuf,
}
fn start() -> Served<Fixture> {
    let fakes = ahjo_testkit::fresh_dir("ahjo-host-systemd-fakes");
    write_script(&fakes.join("systemctl"), SYSTEMCTL);
    std::fs::write(fakes.join("state"), "stopped\n").unwrap();
    write_script(
        &fakes.join("journalctl"),
        "#!/bin/sh\necho 'No journal files were opened.' >&2\nexit 1\n",
    );
    // SAFETY: nextest runs each test in a process of its own.
    unsafe { std::env::set_var("PATH", stubbed_path(&fakes)) };
    let config = format!(
        "[host]\nenabled = true\nsetup = \"\"\nboot_check = {:?}\n",
        fakes.join("boot-check.txt").display().to_string(),
    );
    serve(move || async move {
        let node = Node::start(&[ahjo_host::LISTING], &config).await.unwrap();
        let config = node.dir().join("config.toml");
        Started::new(node, Fixture { config, fakes })
    })
}
fn selector(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}
fn command(url: &str, noun: &str, args: &[&str]) -> Value {
    let url = url.to_owned();
    let noun = noun.to_owned();
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(async move {
                let mut args = args;
                args.extend(["--node".into(), url, "--json".into()]);
                let mut output = Vec::new();
                assert_eq!(cli::run(&noun, &args, &mut output).await.unwrap(), 0);
                serde_json::from_slice(&output).unwrap()
            })
    })
    .join()
    .unwrap()
}
/// An action the node refuses: its error's code and words.
fn refused(url: &str, path: &str, id: &str) -> String {
    let (url, path, id) = (url.to_owned(), path.to_owned(), id.to_owned());
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(async move {
                let client = NodeClient::new(Some(&url)).unwrap();
                let answer = client
                    .request(
                        axum::http::Method::POST,
                        &path,
                        Some(json!({"id": id})),
                        None,
                    )
                    .await;
                format!("{:#}", answer.expect_err("refused"))
            })
    })
    .join()
    .unwrap()
}
#[gpui::test]
fn a_user_service_and_host_health_journey(cx: &mut TestAppContext) {
    let node = start();
    let temp = ahjo_testkit::fresh_dir("host-service-app");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = node.url.clone();
    let settings = temp.join("app.json");
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(
            &[ahjo_host_app::build_processes, ahjo_host_app::build],
            Some(url),
            Some(settings),
            w,
            cx,
        )
    });
    until(cx, "node link", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub().read(cx).fleet.here().state == LinkState::Open
        })
    });
    // Linked and not enabled: set up but off, folded under the card of the
    // processes no project owns.
    let id = format!("user/{UNIT}");
    let row = selector(format!("process-row-{}-{id}", node.id));
    let state = |s: &str| selector(format!("process-state-{}-{id}-{s}", node.id));
    let fold = selector(format!("processes-fold-{}-unknown", node.id));
    until(cx, "the card that holds it", |cx| {
        cx.debug_bounds(fold).is_some()
    });
    click(cx, fold);
    until(cx, "the stopped unit", |cx| {
        cx.debug_bounds(row).is_some() && cx.debug_bounds(state("stopped")).is_some()
    });
    let listed = command(&node.url, "process", &["list"]);
    let one = listed["processes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == id.as_str())
        .unwrap_or_else(|| panic!("{id} listed"))
        .clone();
    assert_eq!(
        (one["state"].as_str(), one["off"].as_bool()),
        (Some("stopped"), Some(true))
    );
    let menu = |cx: &mut gpui::VisualTestContext, label: &'static str| {
        click(cx, row);
        until(cx, label, |cx| cx.debug_bounds(label).is_some());
    };
    menu(cx, "menu-label-Start");
    assert!(
        cx.debug_bounds("menu-label-Restart").is_none(),
        "and only Start"
    );
    click(cx, "menu-label-Start");
    until(cx, "app start", |cx| {
        cx.debug_bounds(state("running")).is_some()
    });
    menu(cx, "menu-label-Restart");
    click(cx, "menu-label-Restart");
    // The row says it restarts until the manager has answered.
    until(cx, "app restart", |cx| {
        cx.debug_bounds(state("running")).is_some()
    });
    // Stop is asked before it runs.
    menu(cx, "menu-label-Stop");
    click(cx, "menu-label-Stop");
    click(cx, "menu-label-Stop");
    until(cx, "app stop", |cx| {
        cx.debug_bounds(state("stopped")).is_some()
    });
    for verb in ["start", "restart", "stop"] {
        let answer = command(&node.url, "process", &[verb, &id]);
        assert_eq!(answer["outcome"], "done", "{answer}");
    }
    // `ahjo service` keeps working, by the same id.
    let service = command(&node.url, "service", &["show", &id]);
    assert_eq!(service["service"]["state"], "stopped", "{service}");
    for verb in ["start", "stop"] {
        let answer = command(&node.url, "service", &[verb, &id]);
        assert_eq!(answer["outcome"], "done", "{answer}");
    }
    // Each press and each command reached systemctl, once and in order.
    let actions = std::fs::read_to_string(node.fakes.join("actions")).unwrap();
    let actions: Vec<&str> = actions.lines().collect();
    assert_eq!(
        actions,
        [
            "start", "restart", "stop", "start", "restart", "stop", "start", "stop"
        ]
    );
    // A unit with no file is no process: asked for, it is not found.
    let missing = format!("user/missing-{UNIT}");
    let answer = refused(&node.url, "/api/call/process_restart", &missing);
    assert!(answer.contains("No process"), "{answer}");
    let host = command(&node.url, "host", &["show", "--full"]);
    assert!(
        host["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "service")
    );
    let url = node.url.clone();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(async move {
                let client = NodeClient::new(Some(&url)).unwrap();
                for path in ["/api/health", "/api/version"] {
                    let (body, _) = client
                        .request(axum::http::Method::GET, path, None, None)
                        .await
                        .unwrap();
                    assert!(body.is_object(), "{path}: {body}");
                }
            })
    })
    .join()
    .unwrap();
    click(cx, "tab-host");
    let stopped = selector(format!(
        "host-event-{} stopped",
        UNIT.trim_end_matches(".service")
    ));
    until(cx, "the action in the machine's events", |cx| {
        cx.debug_bounds(stopped).is_some()
    });
    let config = command(&node.url, "config", &["show"]);
    assert_eq!(config["sections"]["host"]["enabled"], true);
    assert_eq!(config["path"], node.config.to_string_lossy().as_ref());
    click(cx, "tab-settings");
    click(cx, "settings-group-node");
    let config_row = selector("node-config:host:enabled:on".to_owned());
    until(cx, "host config on Settings", |cx| {
        cx.debug_bounds(config_row).is_some()
    });
    let settings = temp.join("app.json");
    let mut edited = shell.read_with(cx, |s, cx| (*s.hub().read(cx).settings).clone());
    edited.keys = false;
    std::fs::write(&settings, ahjo_app_kit::settings_file::text(&edited)).unwrap();
    until(cx, "external settings edit", |cx| {
        shell.read_with(cx, |s, cx| !s.hub().read(cx).settings.keys)
    });
    click(cx, "settings-group-app");
    let toggle = "setting-app-keys";
    until(cx, "settings toggle", |cx| {
        cx.debug_bounds(toggle).is_some()
    });
    click(cx, toggle);
    until(cx, "toggle reflects external edit", |cx| {
        shell.read_with(cx, |s, cx| s.hub().read(cx).settings.keys)
    });
    let _ = std::fs::remove_dir_all(temp);
    let _ = std::fs::remove_dir_all(&node.fakes);
}
