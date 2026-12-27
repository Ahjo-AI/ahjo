//! The terminals frames whose contents come from the engine and the
//! launcher, as the contract's types: the sessions list and the launcher;
//! and what became of a send. The contract writes every frame.

use std::collections::HashMap;
use std::time::{Instant, UNIX_EPOCH};

use ahjo_term::engine::SessionInfo;
use ahjo_terminals_contract::{
    AgentEvent, EventKind, Harness, Launcher, Outcome, Pane, Session, SizingPane,
};

use crate::agent_events::{Event, Kind};
use crate::launch::Config;
use crate::place::Place;

/// The sessions frame for client `me`: a session whose sizing seat a client
/// holds says whether `me` holds it. A pane whose screen asks the user
/// something has the question. A session on another Unix user's tmux
/// server names the user. A session whose agent reported has its last
/// report (`crate::agent_events`). `place` tells its project and whether it
/// is in a private workspace ([`crate::hub::Hub::place`]).
///
/// The number of other clients is left out until it was counted after
/// `since`, when `me` connected. Its app sizes a session that nobody else is
/// attached to without an act of the user, and someone may have attached
/// after an older count.
pub fn sessions(
    sessions: &[SessionInfo],
    events: &HashMap<String, Event>,
    me: u64,
    since: Instant,
    place: impl Fn(&SessionInfo) -> Place,
) -> Vec<u8> {
    let listed: Vec<Session> = sessions
        .iter()
        .map(|session| {
            let facts = session.facts.as_ref();
            let cwd = facts.filter(|f| !f.path.is_empty()).map(|f| f.path.clone());
            let place = place(session);
            Session {
                private: Some(place.private),
                launch_folder: place.launch_folder,
                project: place.project,
                issue: facts.and_then(|f| f.issue.clone()),
                dedicated: facts.is_some_and(|f| f.dedicated),
                node: String::new(),
                id: session.id.clone(),
                name: session.name.clone(),
                created: facts.and_then(|f| f.created),
                user: session.user.clone(),
                panes: session
                    .panes
                    .iter()
                    .map(|pane| Pane {
                        id: pane.id,
                        cols: pane.cols,
                        rows: pane.rows,
                        command: (!pane.command.is_empty()).then(|| pane.command.clone()),
                        waiting: session
                            .waiting
                            .iter()
                            .find(|(waiting, _)| *waiting == pane.id)
                            .map(|(_, question)| question.clone()),
                    })
                    .collect(),
                seat: session.seat.map(|holder| match holder == me {
                    true => SizingPane::Mine,
                    false => SizingPane::Other,
                }),
                windows: facts.map(|f| f.windows),
                foreign: facts
                    .filter(|_| session.counted.is_some_and(|at| at >= since))
                    .map(|f| f.foreign_clients),
                pinned: facts.map(|f| f.pinned),
                mouse: facts.map(|f| f.mouse),
                command: facts
                    .filter(|f| !f.command.is_empty())
                    .map(|f| f.command.clone()),
                cwd,
                silent: session.is_silent,
                active: Some(session.activity.active && !session.is_silent),
                last: session
                    .activity
                    .last_output
                    .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
                    .map(|ms| ms.as_millis() as u64),
                event: events.get(&session.id).map(|event| AgentEvent {
                    kind: match event.kind {
                        Kind::Finished => EventKind::Finished,
                        Kind::NeedsInput => EventKind::NeedsInput,
                    },
                    at: event.at,
                    seen: event.seen,
                    summary: event.summary.clone(),
                }),
            }
        })
        .collect();
    ahjo_terminals_contract::sessions(&listed)
}

/// The launcher frame: its configuration, with the other Unix users a
/// session can start for, if any; why a launch asked to notify gets no
/// completion hooks here, if it doesn't; and the folder `~` names for the
/// node's own user, so a launcher can tell `~/work` and its full path are
/// one folder.
pub fn launcher(
    config: &Config,
    users: &[String],
    notify_off: Option<&str>,
    home: Option<&std::path::Path>,
) -> Vec<u8> {
    ahjo_terminals_contract::launcher(&Launcher {
        harnesses: config
            .harnesses
            .iter()
            .map(|harness| Harness {
                id: harness.id.clone(),
                command: harness.command.clone(),
                flags: harness.flags.clone(),
            })
            .collect(),
        folders: config.folders.clone(),
        cols: config.cols,
        rows: config.rows,
        users: users.to_vec(),
        notify_off: notify_off.map(str::to_string),
        home: home.map(|home| home.to_string_lossy().into_owned()),
    })
}

/// What became of a send: its error says whether the text went in.
pub fn outcome(result: &anyhow::Result<()>) -> Outcome {
    match result {
        Ok(()) => Outcome::Delivered,
        Err(e) if e.is::<ahjo_term::engine::NotSubmitted>() => Outcome::Unknown,
        Err(e) if e.is::<ahjo_term::engine::NotReady>() => Outcome::Unknown,
        Err(_) => Outcome::Failed,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use ahjo_term::engine::{Activity, Facts};
    use ahjo_terminals_contract::SESSIONS;

    #[test]
    fn the_launcher_names_other_users_only_if_there_are_any() {
        let config = Config::default();
        assert_eq!(
            launcher(&config, &[], None, None)[1..],
            *br#"{"harnesses":[{"id":"shell","command":"","flags":""}],"folders":["~"],"cols":200,"rows":50}"#
        );
        let users = ["alice".into(), "bob".into()];
        let json = String::from_utf8(
            launcher(
                &config,
                &users,
                Some("no \"hooks\""),
                Some(std::path::Path::new("/home/me")),
            )[1..]
                .to_vec(),
        )
        .unwrap();
        assert!(
            json.ends_with(
                r#""rows":50,"home":"/home/me","users":["alice","bob"],"notify_off":"no \"hooks\""}"#
            ),
            "{json}"
        );
        serde_json::from_str::<serde_json::Value>(&json).unwrap();
    }

    #[test]
    fn encodes_sessions_as_json() {
        let since = Instant::now();
        let frame = sessions(
            &[
                SessionInfo {
                    id: "$0".into(),
                    name: "say \"hi\"\\\n".into(),
                    panes: vec![
                        ahjo_term::engine::PaneInfo {
                            id: 1,
                            cols: 80,
                            rows: 24,
                            command: String::new(),
                        },
                        ahjo_term::engine::PaneInfo {
                            id: 2,
                            cols: 40,
                            rows: 24,
                            command: String::new(),
                        },
                    ],
                    seat: None,
                    facts: Some(Facts {
                        created: Some(1_755_600_000),
                        windows: 2,
                        foreign_clients: 1,
                        pinned: true,
                        mouse: false,
                        command: "claude".into(),
                        launch_folder: "/srv/app".into(),
                        path: "/srv/my app".into(),
                        issue: Some("bead:n:/srv/app#app-1".into()),
                        dedicated: true,
                    }),
                    counted: Some(since),
                    activity: Activity {
                        active: false,
                        last_output: Some(UNIX_EPOCH + Duration::from_millis(1500)),
                    },
                    waiting: vec![(2, "Do you want to proceed?".into())],
                    user: Some("alice".into()),
                    is_silent: false,
                },
                SessionInfo {
                    id: "$1".into(),
                    name: "empty".into(),
                    panes: vec![],
                    seat: None,
                    facts: None,
                    counted: None,
                    activity: Activity::default(),
                    waiting: vec![],
                    user: None,
                    is_silent: false,
                },
            ],
            &HashMap::from([(
                "$0".to_owned(),
                Event {
                    kind: Kind::NeedsInput,
                    at: 9,
                    summary: "May I?".into(),
                    seen: false,
                },
            )]),
            1,
            since,
            |session| match &session.facts {
                Some(facts) => Place {
                    private: false,
                    launch_folder: Some(facts.launch_folder.clone()),
                    project: Some(ahjo_terminals_contract::SessionProject {
                        folder: "/srv/app".into(),
                        name: "App".into(),
                    }),
                },
                None => Place {
                    private: true,
                    ..Place::default()
                },
            },
        );
        assert_eq!(frame[0], SESSIONS);
        assert_eq!(
            std::str::from_utf8(&frame[1..]).unwrap(),
            r#"[{"id":"$0","name":"say \"hi\"\\\u000a","user":"alice","panes":[{"id":1,"cols":80,"rows":24},{"id":2,"cols":40,"rows":24,"waiting":"Do you want to proceed?"}],"windows":2,"foreign":1,"pinned":true,"mouse":false,"command":"claude","cwd":"/srv/my app","launch_folder":"/srv/app","project":{"folder":"/srv/app","name":"App"},"issue":"bead:n:/srv/app#app-1","dedicated":true,"created":1755600000,"private":false,"active":false,"last":1500,"event":{"kind":"needs-input","at":9,"seen":false,"summary":"May I?"}},{"id":"$1","name":"empty","panes":[],"private":true,"active":false}]"#
        );
    }

    /// What a server that does not answer last said is not told as current.
    #[test]
    fn a_session_of_a_silent_server_is_not_active() {
        let session = SessionInfo {
            id: "$0".into(),
            name: "a".into(),
            panes: vec![],
            seat: None,
            facts: None,
            counted: None,
            activity: Activity {
                active: true,
                last_output: None,
            },
            waiting: vec![],
            user: None,
            is_silent: true,
        };
        let frame = sessions(&[session], &HashMap::new(), 1, Instant::now(), |_| {
            Place::default()
        });
        assert_eq!(
            std::str::from_utf8(&frame[1..]).unwrap(),
            r#"[{"id":"$0","name":"a","panes":[],"private":false,"silent":true,"active":false}]"#
        );
    }

    #[test]
    fn marks_the_sizing_seat_for_its_holder_and_everyone_else() {
        let held = [SessionInfo {
            id: "$0".into(),
            name: "a".into(),
            panes: vec![],
            seat: Some(7),
            facts: None,
            counted: None,
            activity: Activity::default(),
            waiting: vec![],
            user: None,
            is_silent: false,
        }];
        let json = |me| {
            String::from_utf8(
                sessions(&held, &HashMap::new(), me, Instant::now(), |_| {
                    Place::default()
                })[1..]
                    .to_vec(),
            )
            .unwrap()
        };
        assert_eq!(
            json(7),
            r#"[{"id":"$0","name":"a","panes":[],"seat":"mine","private":false,"active":false}]"#
        );
        assert_eq!(
            json(8),
            r#"[{"id":"$0","name":"a","panes":[],"seat":"other","private":false,"active":false}]"#
        );
    }
}
