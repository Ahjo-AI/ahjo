//! Every `/ws` frame kind, encoded from a fixed sample by its real encoder,
//! against `tests/frames.txt`, whose first line is the protocol it was
//! taken at. A frame that changes while `ahjo_core::PROTOCOL` stays fails
//! here: an older node or app would read the new bytes as the old ones
//! (10d5f6bc's send threshold was pasted before every send). The kinds come
//! from `ahjo::AREAS` and `ahjo_core::frame::RESERVED`, as `ahjo kinds`
//! lists them, so a kind with no sample fails too.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;

use ahjo_core::commands::View;
use ahjo_core::fleet::{self, Peer};
use ahjo_core::frame::{RESERVED, channel};
use ahjo_core::{ClosedArea, Hello, PROTOCOL, view};
use serde_json::json;

/// Set to rewrite `tests/frames.txt` at today's protocol.
const BLESS: &str = "AHJO_BLESS_FRAMES";
/// With [`BLESS`], blesses samples added or changed at today's protocol.
const SAMPLES: &str = "AHJO_BLESS_SAMPLES";
const REGENERATE: &str = "AHJO_BLESS_FRAMES=1 cargo nextest run -p ahjo --test frames";

/// Kinds an area or the node holds but nothing sends: retired frames and
/// room in a range.
const UNUSED: &[u8] = &[
    // terminals: a session's launch, kill, seen and rename, their answer
    // and the mouse, which are commands now.
    0x17, 0x18, 0x1e, 0x1f, 0x25, 0x2b, //
    // harness: its range beyond watch and report.
    0x81, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87, 0x89, 0x8a, 0x8b, 0x8c, 0x8d, 0x8e, 0x8f,
    // relays: a run's change and its watch, for Operations, which no
    // longer shows runs.
    0xa2, 0xaa, //
    // view control: its range beyond shown, done and do.
    0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb9, 0xba, 0xbb, 0xbc, 0xbd, 0xbe, 0xbf,
];

/// One sample per frame shape, each through the encoder its sender calls.
fn samples() -> Vec<(&'static str, Vec<u8>)> {
    use ahjo_terminals_contract as terminals;
    let sessions = vec![terminals::Session {
        node: String::new(),
        id: "$3".into(),
        name: "work \"a\"".into(),
        created: Some(1_755_600_000),
        user: Some("alice".into()),
        panes: vec![terminals::Pane {
            id: 7,
            cols: 80,
            rows: 24,
            command: Some("claude".into()),
            waiting: Some("Proceed?".into()),
        }],
        seat: Some(terminals::SizingPane::Mine),
        windows: Some(2),
        foreign: Some(1),
        pinned: Some(false),
        mouse: Some(true),
        command: Some("claude".into()),
        cwd: Some("/srv/a".into()),
        launch_folder: Some("/srv/a".into()),
        project: Some(terminals::SessionProject {
            folder: "/srv/a".into(),
            name: "A".into(),
        }),
        issue: Some("bead:n:/srv/a#a-1".into()),
        dedicated: true,
        private: Some(false),
        silent: true,
        active: Some(true),
        last: Some(1500),
        event: Some(terminals::AgentEvent {
            kind: terminals::EventKind::NeedsInput,
            at: 9,
            seen: false,
            summary: "May I?".into(),
        }),
    }];
    let launcher = terminals::Launcher {
        harnesses: vec![terminals::Harness {
            id: "claude".into(),
            command: "claude".into(),
            flags: "--model x".into(),
        }],
        folders: vec!["~".into()],
        cols: 200,
        rows: 50,
        users: vec!["alice".into()],
        notify_off: Some("no hooks".into()),
        home: Some("/home/u".into()),
    };
    let send = |above| terminals::Up::Send {
        pane: 7,
        id: 11,
        enter: true,
        ready: false,
        above,
        text: "go".into(),
    };
    let usage = |used| Some(ahjo_host_contract::Usage { used, total: 8 });
    let reading = ahjo_host_contract::Reading {
        at: 1000,
        cpu: Some(12.5),
        memory: usage(4),
        swap: usage(1),
        swap_activity_bps: Some(2.5),
        gpu_reason: Some("no nvidia-smi".into()),
        disks: vec![ahjo_host_contract::Disk {
            name: "/".into(),
            mount: "/".into(),
            used: 3,
            total: 8,
        }],
        gpus: vec![ahjo_host_contract::Gpu {
            name: "RTX".into(),
            util: Some(50.0),
            memory: usage(2),
            temp: Some(60.0),
        }],
        uptime: Some(60),
        load: Some(1.5),
        windows_memory: usage(6),
        windows_held_for_linux: Some(5),
        heavy: Some(vec![ahjo_host_contract::Heavy {
            name: "rustc".into(),
            cwd: Some("/srv/a".into()),
            pids: vec![42],
            cpu: Some(90.0),
            memory: 1024,
        }]),
    };
    let host_event = ahjo_host_contract::Event {
        at: 7,
        kind: "peer".into(),
        failure: true,
        text: "rig went away".into(),
    };
    use ahjo_relays_contract as relays;
    let run = relays::RunProjection {
        run_id: "r1".into(),
        status: "running".into(),
        r#final: false,
        resume_allowed: true,
        epoch: 1,
        resume_policy: "ask".into(),
        block_code: "blocked".into(),
        relay_slug: "hello".into(),
        relay_id: "relay_1".into(),
        relay_rev: 2,
        input_card_id: "card_in".into(),
        issue: "ahjo-1".into(),
        cwd: "/srv/a".into(),
        repository: "/srv/a".into(),
        base: "main".into(),
        request_id: "req-1".into(),
        context_paths: vec!["docs/a.md".into()],
        rerun_of: "r0".into(),
        inputs: vec![relays::RunInput {
            name: "brief".into(),
            kind: "text".into(),
            value: "do it".into(),
        }],
        outputs: vec![relays::RunOutput {
            name: "result".into(),
            kind: "text".into(),
            value: "done".into(),
            card_id: "card_out".into(),
            port_id: "port_1".into(),
            attempt: 1,
            picks: vec![json!({ "pick": 1 })],
        }],
        desk_asks: vec![relays::DeskAsk {
            id: "AH7".into(),
            url: "http://rig.example:18782/#AH7".into(),
            card_id: "end_desk".into(),
        }],
        event_count: 3,
        started_by: "u".into(),
        started_at: "2026-12-03T10:00:00Z".into(),
        updated_at: "2026-12-03T10:01:00Z".into(),
        ended_by: "u".into(),
        events: vec![relays::PublicEvent {
            seq: 1,
            kind: "seat_created".into(),
            card_id: "card_in".into(),
            seat_id: "seat_1".into(),
            gate_id: "gate_1".into(),
            attempt: 1,
            requested_seq: 2,
            status: "running".into(),
            commit: "abc123".into(),
            verdict: "pass".into(),
            outcome: "ok".into(),
            code: "c".into(),
            session_name: "s".into(),
            seat_node: "0123abcd".into(),
            session_id: "$3".into(),
            state: "ready".into(),
            // Added at protocol 20 and left out when empty, so a frame
            // without it reads as before (ahjo-bch6).
            phase: String::new(),
            detail: "d".into(),
            since: "2026-12-03T10:00:00Z".into(),
            end_ids: vec!["end_1".into()],
            input_refs: vec![relays::PublicInputRef {
                wire_id: "wire_1".into(),
                from_card_id: "card_in".into(),
                from_port_id: "port_1".into(),
                to_port_id: "port_2".into(),
                origin: Some(relays::PublicOrigin {
                    card_id: "card_in".into(),
                    port_id: "port_1".into(),
                    attempt: 1,
                }),
            }],
        }],
    };
    vec![
        // The node's own.
        (
            "hello",
            Hello {
                node: "0123abcd".into(),
                device: "rig".into(),
                environment: "wsl".into(),
                version: "1.2.3".into(),
                protocol: PROTOCOL,
                off: vec!["relays".into()],
                closed: vec![],
            }
            .encode(),
        ),
        (
            "hello with a closed area",
            Hello {
                node: "0123abcd".into(),
                device: "rig".into(),
                environment: "wsl".into(),
                version: "1.2.3".into(),
                protocol: PROTOCOL,
                off: vec![],
                closed: vec![
                    ClosedArea {
                        area: "relays".into(),
                        passes: false,
                        why: "w".into(),
                    },
                    ClosedArea {
                        area: "harness".into(),
                        passes: true,
                        why: "w".into(),
                    },
                ],
            }
            .encode(),
        ),
        (
            "nodes",
            fleet::nodes(&[Peer {
                node: "0123abcd".into(),
                device: "rig".into(),
                environment: "wsl".into(),
                version: "1.2.3".into(),
                protocol: PROTOCOL,
                state: "online".into(),
                address: "100.64.0.1:7777".into(),
            }]),
        ),
        ("nodes on", fleet::nodes_on()),
        (
            "view shown",
            view::shown(&View {
                page: Some("sessions".into()),
            }),
        ),
        (
            "view done",
            view::done(4, &json!({ "ok": true, "view": { "page": "sessions" } })),
        ),
        (
            "view do",
            view::command(4, &json!({ "do": "open", "page": "sessions" })),
        ),
        // terminals, up.
        (
            "subscribe",
            terminals::encode_up(&terminals::Up::Subscribe(7)),
        ),
        (
            "unsubscribe",
            terminals::encode_up(&terminals::Up::Unsubscribe(7)),
        ),
        (
            "input",
            terminals::encode_up(&terminals::Up::Input(7, b"ls\r".to_vec())),
        ),
        (
            "claim",
            terminals::encode_up(&terminals::Up::Claim(7, 200, 50)),
        ),
        ("release", terminals::encode_up(&terminals::Up::Release(7))),
        ("send", terminals::encode_up(&send(None))),
        ("send above", terminals::encode_up(&send(Some(16384)))),
        (
            "overview",
            terminals::encode_up(&terminals::Up::Overview(true)),
        ),
        (
            "search",
            terminals::encode_up(&terminals::Up::Search {
                id: 5,
                query: "error".into(),
            }),
        ),
        (
            "history of",
            terminals::encode_up(&terminals::Up::History { pane: 7, id: 6 }),
        ),
        // terminals, down.
        ("sessions", terminals::sessions(&sessions)),
        ("launcher", terminals::launcher(&launcher)),
        ("screen", terminals::screen(7, 80, 24, b"\x1b[Hhi")),
        ("output", terminals::output(7, b"hi")),
        ("pane gone", terminals::pane_gone(7)),
        (
            "delivered",
            terminals::delivered(7, 11, terminals::Outcome::Unknown),
        ),
        ("thumbnail", terminals::thumbnail(7, 80, 2, "a\nb")),
        (
            "match",
            terminals::found(5, 7, 120, &["a".into(), "error".into(), "b".into()]),
        ),
        ("searched", terminals::searched(5, 1, 3, true)),
        ("history", terminals::history(6, 7, Some("a\nb"))),
        (
            "claim refused",
            terminals::claim_refused(7, "held by another client"),
        ),
        (
            "input untaken",
            terminals::input_untaken(7, terminals::Untaken::GivenUp),
        ),
        // host.
        ("host on", ahjo_host_contract::encode_on(true)),
        (
            "host state",
            ahjo_host_contract::state(&ahjo_host_contract::State {
                facts: ahjo_host_contract::Facts {
                    os: Some("Linux".into()),
                    kernel: Some("6.18".into()),
                    cpu: Some("Ryzen".into()),
                    user: Some("u".into()),
                    threads: 16,
                },
                minutes: vec![ahjo_host_contract::Point::of(&reading)],
                latest: Some(reading.clone()),
                events: vec![host_event.clone()],
            }),
        ),
        ("host reading", ahjo_host_contract::reading(&reading)),
        ("host event", ahjo_host_contract::event(&host_event)),
        // harness.
        ("harness watch", channel(ahjo_harness_contract::WATCH, true)),
        ("harness report", {
            use ahjo_harness_contract as harness;
            harness::report(&harness::Report {
                home_dir: "/home/u".into(),
                folders: vec![harness::Folder {
                    id: "skills".into(),
                    path: "~/skills".into(),
                }],
                tools: vec![harness::Tool {
                    id: "claude".into(),
                    name: "Claude Code".into(),
                    command: "claude".into(),
                    path: Some("/usr/bin/claude".into()),
                    version: Some("2.1.0".into()),
                    skills: Some("~/.claude/skills".into()),
                    signed_in: Some(true),
                    credentials_present: true,
                    settings: vec![harness::Setting {
                        path: "~/.claude/settings.json".into(),
                        present: true,
                    }],
                }],
                checkouts: vec![harness::Checkout {
                    name: "kit".into(),
                    path: "~/kit".into(),
                    branch: Some("main".into()),
                    commit: Some("abc123".into()),
                    subject: Some("a change".into()),
                    upstream: Some("origin/main".into()),
                    setup: Some("ok".into()),
                    fetch: "failed".into(),
                    fetch_error: Some("offline".into()),
                    ahead: 1,
                    behind: 2,
                    dirty: true,
                }],
                skills: vec![harness::Skill {
                    name: "beads".into(),
                    description: Some("Beads".into()),
                    source: Some("kit".into()),
                    checkout: Some("kit".into()),
                    behind: 1,
                    links: [("skills".to_string(), "linked".to_string())].into(),
                    locations: [(
                        "skills".to_string(),
                        harness::Location {
                            state: "linked".into(),
                            source: Some("kit".into()),
                            checkout: Some("kit".into()),
                            behind: 1,
                        },
                    )]
                    .into(),
                }],
            })
        }),
        // issue.
        ("issue snapshot", {
            use ahjo_issue_contract::*;
            let strings = |s: &str| vec![s.to_string()];
            snapshot(&Snapshot {
                projects: vec![
                    ProjectView::Github(RepoView {
                        name: "owner/repo".into(),
                        checkout: Some("/srv/repo".into()),
                        synced: Some(1),
                        error: Some("rate limited".into()),
                        issues: Some(GitHubIssues {
                            url: "https://github.com/owner/repo".into(),
                            open_issues: 1,
                            closed_issues: 2,
                            open_pulls: 1,
                            closed_pulls: 3,
                            issues: vec![Issue {
                                number: 7,
                                title: "A bug".into(),
                                url: "https://github.com/owner/repo/issues/7".into(),
                                state: IssueState::Open,
                                author: Some("u".into()),
                                created: "2026-12-01".into(),
                                updated: "2026-12-02".into(),
                                body: "left out".into(),
                                labels: strings("bug"),
                                assignees: strings("u"),
                                branches: strings("fix-7"),
                                pulls: vec![8],
                            }],
                            pulls: vec![Pull {
                                number: 8,
                                title: "Fix".into(),
                                url: "https://github.com/owner/repo/pull/8".into(),
                                state: PullState::Draft,
                                author: Some("u".into()),
                                created: "2026-12-01".into(),
                                updated: "2026-12-02".into(),
                                body: "left out".into(),
                                head: "fix-7".into(),
                                base: "main".into(),
                                additions: 3,
                                deletions: 1,
                                labels: strings("bug"),
                                assignees: strings("u"),
                                closes: vec![7],
                                checks: Some(Checks {
                                    passed: 2,
                                    failed: 1,
                                    pending: 0,
                                }),
                            }],
                        }),
                    }),
                    ProjectView::Beads(StoreView {
                        folder: "/srv/a".into(),
                        synced: Some(1),
                        error: Some("bd failed".into()),
                        unwatched: Some("no inotify".into()),
                        items: Some(vec![Item {
                            reference: "a-1".into(),
                            id: "a-1".into(),
                            title: "A task".into(),
                            status: "open".into(),
                            kind: Some("task".into()),
                            priority: Some(1),
                            url: Some("https://example.com/a-1".into()),
                            author: Some("u".into()),
                            assignees: strings("u"),
                            labels: strings("ux"),
                            created: "2026-12-01".into(),
                            updated: "2026-12-02".into(),
                            closed: Some("2026-12-03".into()),
                            started: Some("2026-01-01T00:00:00Z".into()),
                            until: Some("2026-02-01T00:00:00Z".into()),
                            body: "left out".into(),
                            parts: vec![(TextPart::Description, 0..8)],
                            comment_count: 2,
                            is_uncounted: false,
                            family: Family {
                                parent: Some("a-0".into()),
                                children: strings("a-2"),
                                blockers: strings("a-3"),
                                blocking: strings("a-4"),
                                pulls: strings("owner/repo#8"),
                                related: strings("a-5"),
                                supersedes: strings("a-6"),
                                superseded_by: strings("a-7"),
                                duplicates: strings("a-8"),
                                duplicated_by: strings("a-9"),
                                discovered: strings("a-10"),
                                discovered_from: strings("a-11"),
                            },
                        }]),
                    }),
                ],
                refreshed: 2,
                waits_on_user: Some("needs-anna".into()),
            })
        }),
        ("issue watch", channel(ahjo_issue_contract::WATCH, true)),
        ("issue refresh", ahjo_issue_contract::refresh()),
        // relays.
        (
            "relays snapshot",
            relays::snapshot(&relays::RelaysRead::All(relays::RelaySnapshot {
                relays: vec![relays::RelayListing {
                    slug: "hello".into(),
                    id: "relay_1".into(),
                    title: "Hello".into(),
                    rev: Some(2),
                    shape: None,
                    steps: 3,
                    broken: Some("its file moved".into()),
                }],
            })),
        ),
        (
            "relays snapshot, not listed",
            relays::snapshot(&relays::RelaysRead::Failed {
                error: "relays: permission denied".into(),
            }),
        ),
        (
            "runs snapshot",
            relays::runs_snapshot(&relays::RunsRead::All(vec![run])),
        ),
        (
            "runs snapshot, one unread",
            relays::runs_snapshot(&relays::RunsRead::Part {
                runs: vec![],
                unread: vec![relays::UnreadRun {
                    run_id: "run_2".into(),
                    why: "its last line is cut off".into(),
                }],
            }),
        ),
        (
            "runs snapshot, not listed",
            relays::runs_snapshot(&relays::RunsRead::Failed {
                error: "runs: permission denied".into(),
            }),
        ),
        ("relays watch", channel(ahjo_relays_contract::WATCH, true)),
        (
            "runs watch",
            channel(ahjo_relays_contract::WATCH_RUNS, true),
        ),
        // scheduled.
        ("scheduled changed", ahjo_scheduled_contract::changed()),
        (
            "scheduled watch",
            channel(ahjo_scheduled_contract::WATCH, true),
        ),
    ]
}

/// The samples as the snapshot writes them, one per line: name, tab, then
/// the bytes, printable ASCII as it is, a backslash doubled and any other
/// byte as `\xNN`.
fn written(samples: &[(&str, Vec<u8>)]) -> String {
    let mut out = String::new();
    for (name, bytes) in samples {
        out.push_str(name);
        out.push('\t');
        for &byte in bytes {
            match byte {
                b'\\' => out.push_str("\\\\"),
                0x20..=0x7e => out.push(char::from(byte)),
                _ => write!(out, "\\x{byte:02x}").unwrap(),
            }
        }
        out.push('\n');
    }
    out
}

#[test]
fn every_declared_kind_has_a_sample() {
    let samples = samples();
    let names: BTreeSet<&str> = samples.iter().map(|(name, _)| *name).collect();
    assert_eq!(names.len(), samples.len(), "two samples share a name");
    let sampled: BTreeSet<u8> = samples.iter().map(|(_, bytes)| bytes[0]).collect();
    for kind in UNUSED {
        assert!(
            !sampled.contains(kind),
            "kind {kind:#04x} has a sample and is listed as unused in tests/frames.rs"
        );
    }
    let declared = RESERVED
        .iter()
        .map(|(owner, kinds)| (*owner, *kinds))
        .chain(ahjo::AREAS.iter().map(|area| (area.name, area.kinds)));
    for (owner, kinds) in declared {
        for kind in kinds.iter().flat_map(|range| range.clone()) {
            assert!(
                sampled.contains(&kind) || UNUSED.contains(&kind),
                "frame kind {kind:#04x} of {owner} has no sample: add one to samples() in \
                 bin/ahjo/tests/frames.rs, through the encoder its sender calls, or list it \
                 in UNUSED there if nothing sends it"
            );
        }
    }
}

#[test]
fn no_frame_changed_without_a_protocol_bump() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/frames.txt");
    let now = written(&samples());
    let taken = std::fs::read_to_string(&path).unwrap_or_default();
    let (first, then) = taken.split_once('\n').unwrap_or(("", ""));
    let at: Option<u32> = first.strip_prefix("protocol ").and_then(|n| n.parse().ok());
    if std::env::var_os(BLESS).is_some() {
        // At the same protocol, only samples changed on purpose are blessed.
        let taken: BTreeSet<&str> = then.lines().collect();
        let differ: Vec<&str> = (now.lines())
            .filter(|line| !taken.contains(line))
            .filter_map(|line| line.split('\t').next())
            .collect();
        assert!(
            at != Some(PROTOCOL) || differ.is_empty() || std::env::var_os(SAMPLES).is_some(),
            "{} differ at protocol {PROTOCOL}: bump ahjo_core::PROTOCOL first, or, if only \
             the samples changed, add {SAMPLES}=1",
            differ.join(", ")
        );
        std::fs::write(&path, format!("protocol {PROTOCOL}\n{now}")).unwrap();
        return;
    }
    if then != now {
        let was: BTreeSet<&str> = then.lines().collect();
        let is: BTreeSet<&str> = now.lines().collect();
        let mut changed = String::new();
        for line in was.difference(&is) {
            writeln!(changed, "  was: {line}").unwrap();
        }
        for line in is.difference(&was) {
            writeln!(changed, "  now: {line}").unwrap();
        }
        match at == Some(PROTOCOL) {
            true => panic!(
                "a /ws frame changed; bump ahjo_core::PROTOCOL and regenerate with {REGENERATE}\n\
                 {changed}"
            ),
            false => panic!(
                "the frames changed since tests/frames.txt was taken at {first:?}; with \
                 ahjo_core::PROTOCOL at {PROTOCOL}, regenerate with {REGENERATE}\n{changed}"
            ),
        }
    }
    assert_eq!(
        at,
        Some(PROTOCOL),
        "tests/frames.txt was taken at {first:?} and ahjo_core::PROTOCOL is {PROTOCOL}: \
         regenerate with {REGENERATE}"
    );
}
