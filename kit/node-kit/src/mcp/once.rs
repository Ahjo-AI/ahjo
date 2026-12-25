//! Idempotency keys: a change retried after its answer was lost happens
//! once. A call that names a key runs to the end even if its caller goes
//! away; a repeat with the same key and arguments gets the first call's
//! answer, waiting for it if it is still running. A refusal is not kept:
//! one that asks for a retry (a guard's pause, a stale base) must be
//! asked again, so a key whose call failed is free once it has answered.
//! The node keeps keys for a day in memory: a restart forgets them.

use std::collections::HashMap;
use std::future::Future;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use ahjo_core::Error;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use crate::Command;

/// The argument that carries a key.
pub const KEY: &str = "idempotency_key";

/// Moves a key from a relayed call's `arguments` to the relay's own, so
/// the relay's call keeps it ([`super::sets`]) on the arguments as sent.
/// The inner one is dropped, so the relayed call never keeps a key on
/// arguments a mark has changed. Two that differ are refused: the caller
/// means one of them, and only it knows which.
pub(crate) fn hoist(relay: &mut Value) -> Result<(), Error> {
    let Some(fields) = relay.as_object_mut() else {
        return Ok(());
    };
    let inner = (fields.get_mut("arguments"))
        .and_then(Value::as_object_mut)
        .and_then(|a| a.remove(KEY))
        .filter(|key| !key.is_null());
    let Some(inner) = inner else {
        return Ok(());
    };
    match fields.get(KEY).filter(|key| !key.is_null()) {
        Some(outer) if *outer != inner => Err(Error::new(
            "invalid_argument",
            format!("two different {KEY} values, beside arguments and in them; send one"),
        )),
        Some(_) => Ok(()),
        None => {
            fields.insert(KEY.into(), inner);
            Ok(())
        }
    }
}

/// How long a key is remembered.
const KEPT: Duration = Duration::from_secs(24 * 60 * 60);

/// How many keys are remembered at most; the oldest go first.
const MOST: usize = 4096;

type Outcome = Option<Result<Value, Error>>;
type Key = (Option<String>, &'static str, String);

struct Kept {
    /// The hash of its arguments, which may be a whole page.
    arguments: [u8; 32],
    at: Instant,
    outcome: watch::Receiver<Outcome>,
}

/// The refusal of a key that was used for another request.
pub(crate) const CONFLICT: &str = "idempotency_conflict";

/// The keys this node remembers, by command and key.
pub(crate) struct Once {
    kept: std::sync::Arc<Mutex<HashMap<Key, Kept>>>,
    most: usize,
}

impl Default for Once {
    fn default() -> Once {
        Once::of(MOST)
    }
}

fn hashed(arguments: &Value) -> [u8; 32] {
    let mut arguments = arguments.clone();
    arguments.sort_all_objects();
    Sha256::digest(arguments.to_string()).into()
}

impl Once {
    /// One that remembers at most `most` keys.
    pub(crate) fn of(most: usize) -> Once {
        Once {
            kept: std::sync::Arc::default(),
            most,
        }
    }

    /// Runs `command` with `arguments`, at most once per key they name.
    /// `run` is how it runs (the node's own call path), given the
    /// arguments without the key. A read takes no key: one is left in its
    /// arguments, for it to refuse as any it does not know.
    pub(crate) async fn run<F, Fut>(
        &self,
        command: &Command,
        mut arguments: Value,
        run: F,
    ) -> Result<Value, Error>
    where
        F: FnOnce(Value) -> Fut,
        Fut: Future<Output = Result<Value, Error>> + Send + 'static,
    {
        if command.effect.reads() {
            return run(arguments).await;
        }
        let key = match arguments.as_object_mut().and_then(|a| a.remove(KEY)) {
            None | Some(Value::Null) => return run(arguments).await,
            Some(Value::String(key)) if !key.is_empty() && key.len() <= 200 => key,
            Some(_) => {
                return Err(Error::new(
                    "invalid_argument",
                    format!("{KEY} is a string of 1 to 200 characters"),
                ));
            }
        };
        let namespace = super::connector_set();
        let hash = hashed(&arguments);
        let waiting = {
            let mut kept = self.kept.lock().unwrap();
            let now = Instant::now();
            kept.retain(|_, k| now.duration_since(k.at) < KEPT);
            match kept.get(&(namespace.clone(), command.name, key.clone())) {
                Some(first) if first.arguments != hash => {
                    return Err(Error::new(
                        CONFLICT,
                        format!(
                            "{KEY} {key} was used for {} with other arguments; use a new key \
                             for a different request",
                            command.name
                        ),
                    ));
                }
                Some(first) => Err(first.outcome.clone()),
                None => {
                    // Past the bound the oldest answered key goes; one still
                    // running stays, or its repeat would run it again.
                    if kept.len() >= self.most
                        && let Some(oldest) = kept
                            .iter()
                            .filter(|(_, k)| k.outcome.borrow().is_some())
                            .min_by_key(|(_, k)| k.at)
                            .map(|(at, _)| at.clone())
                    {
                        kept.remove(&oldest);
                    }
                    let (tell, outcome) = watch::channel(None);
                    kept.insert(
                        (namespace.clone(), command.name, key.clone()),
                        Kept {
                            arguments: hash,
                            at: now,
                            outcome,
                        },
                    );
                    Ok((tell, (namespace, command.name, key)))
                }
            }
        };
        match waiting {
            // The first call: it runs on its own task, so it finishes and
            // its answer is kept even if this caller goes.
            Ok((tell, key)) => {
                // The task runs under the call's transport, as the call did.
                let running = super::carry(run(arguments));
                let once = self.kept.clone();
                let outcome = tokio::spawn(async move {
                    let outcome = running.await;
                    if outcome.is_err() {
                        once.lock().unwrap().remove(&key);
                    }
                    tell.send_replace(Some(outcome.clone()));
                    outcome
                })
                .await;
                outcome.unwrap_or_else(|error| {
                    Err(Error::new("internal", format!("the call stopped: {error}")))
                })
            }
            Err(mut outcome) => {
                let answered = outcome.wait_for(Option::is_some).await;
                match answered {
                    Ok(answer) => answer.clone().expect("waited for an answer"),
                    Err(_) => Err(Error::new(
                        "internal",
                        "the first call with this key stopped without an answer",
                    )),
                }
            }
        }
    }
}

/// Whether a command's schema offers a key: every change does. One that sets
/// or deletes is safe to repeat, but without a key its repeat may answer that
/// there is nothing left to do.
pub(crate) fn takes_key(command: &Command) -> bool {
    !command.effect.reads()
}

/// Adds the key to `schema`, a command's input schema, if it takes one:
/// in tools/list and in what command_search shows.
pub(crate) fn offer(command: &Command, schema: &mut Value) {
    if takes_key(command) {
        offer_key(schema);
    }
}

/// Adds the key to `schema`.
pub(crate) fn offer_key(schema: &mut Value) {
    // A command of no arguments may have no properties yet; a forwarded
    // tool's may be no schema at all.
    let properties = &schema["properties"];
    if schema.is_object() && (properties.is_null() || properties.is_object()) {
        schema["properties"][KEY] = property();
    }
}

/// The key's place in a tool's input schema.
fn property() -> Value {
    json!({
        "type": "string",
        "description": "Any unique string. A retry with the same key and arguments within a \
            day gives the first call's answer instead of doing it again. A restart of the node \
            forgets keys.",
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::Effect;
    use schemars::JsonSchema;
    use serde::Deserialize;

    #[derive(Deserialize, JsonSchema)]
    struct Empty {}

    /// A schema of no properties or some gets the key; one whose properties
    /// are no object, as a forwarded tool's may be, stays as it is.
    #[test]
    fn a_key_is_offered_only_where_a_schema_has_room_for_it() {
        for mut schema in [json!({}), json!({ "properties": { "lamp": {} } })] {
            offer_key(&mut schema);
            assert_eq!(schema["properties"][KEY], property(), "{schema}");
        }
        for odd in [
            json!("x"),
            json!({ "properties": "x" }),
            json!({ "properties": [1] }),
        ] {
            let mut schema = odd.clone();
            offer_key(&mut schema);
            assert_eq!(schema, odd);
        }
    }

    #[test]
    fn a_key_moves_to_the_relay_and_two_that_differ_are_refused() {
        let hoisted = |outer: Value, inner: Value| {
            let mut args = json!({ "command": "lamp_light", KEY: outer,
                "arguments": { "level": 2, KEY: inner } });
            hoist(&mut args).map(|()| {
                assert_eq!(args["arguments"], json!({ "level": 2 }));
                args[KEY].clone()
            })
        };
        assert_eq!(hoisted(json!(null), json!("a")).unwrap(), "a");
        assert_eq!(hoisted(json!("a"), json!(null)).unwrap(), "a");
        assert_eq!(hoisted(json!("a"), json!("a")).unwrap(), "a");
        let refused = hoisted(json!("a"), json!("b")).unwrap_err();
        assert_eq!(refused.code, "invalid_argument");
    }

    fn command(effect: Effect) -> Command {
        Command::typed("lamp_light", effect, |_: Empty| async { Ok(json!({})) })
    }

    /// Runs `lamp_light` through `once`, counting real runs, each taking
    /// `pause`.
    async fn light(
        once: &Once,
        effect: Effect,
        arguments: Value,
        runs: &Arc<AtomicUsize>,
        pause: Duration,
    ) -> Result<Value, Error> {
        let runs = runs.clone();
        once.run(&command(effect), arguments, move |arguments| async move {
            tokio::time::sleep(pause).await;
            let n = runs.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(json!({ "run": n, "got": arguments }))
        })
        .await
    }

    #[tokio::test]
    async fn a_repeat_with_its_key_gets_the_first_answer_without_running_again() {
        let (once, runs) = (Once::default(), Arc::new(AtomicUsize::new(0)));
        let ask = json!({ "level": 2, KEY: "k1" });
        let first = light(&once, Effect::Writes, ask.clone(), &runs, Duration::ZERO).await;
        let again = light(&once, Effect::Writes, ask, &runs, Duration::ZERO).await;
        assert_eq!(first, again);
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        // The command never sees the key.
        assert_eq!(first.unwrap()["got"], json!({ "level": 2 }));
        // No key, or another key, runs again.
        light(
            &once,
            Effect::Writes,
            json!({ "level": 2 }),
            &runs,
            Duration::ZERO,
        )
        .await
        .unwrap();
        light(
            &once,
            Effect::Writes,
            json!({ "level": 2, KEY: "k2" }),
            &runs,
            Duration::ZERO,
        )
        .await
        .unwrap();
        assert_eq!(runs.load(Ordering::SeqCst), 3);
    }

    /// A guard's pause asks for the same call again: the repeat must reach
    /// the guard, not get the pause back from the key.
    #[tokio::test]
    async fn a_refused_call_leaves_its_key_free_to_retry() {
        let (once, runs) = (Once::default(), Arc::new(AtomicUsize::new(0)));
        for expected in [1, 2] {
            let counted = runs.clone();
            let refused = once
                .run(
                    &command(Effect::Writes),
                    json!({ KEY: "g" }),
                    move |_| async move {
                        counted.fetch_add(1, Ordering::SeqCst);
                        Err::<Value, _>(Error::new("guard_paused", "repeat to go on"))
                    },
                )
                .await;
            assert_eq!(refused.unwrap_err().code, "guard_paused");
            assert_eq!(runs.load(Ordering::SeqCst), expected);
        }
    }

    /// The oldest key goes, and an argument's place among the others is
    /// nothing to a repeat.
    #[tokio::test]
    async fn so_many_keys_are_kept_whatever_order_their_arguments_come_in() {
        let (once, runs) = (Once::of(2), Arc::new(AtomicUsize::new(0)));
        for (asked, expected) in [
            (json!({ "a": 1, "b": 2, KEY: "one" }), 1),
            (json!({ "b": 2, KEY: "one", "a": 1 }), 1),
            (json!({ KEY: "two" }), 2),
            (json!({ KEY: "three" }), 3),
            (json!({ KEY: "two" }), 3),
            (json!({ "a": 1, "b": 2, KEY: "one" }), 4),
        ] {
            (light(&once, Effect::Writes, asked, &runs, Duration::ZERO).await).unwrap();
            assert_eq!(runs.load(Ordering::SeqCst), expected);
        }
    }

    #[tokio::test]
    async fn the_same_key_with_other_arguments_is_refused() {
        let (once, runs) = (Once::default(), Arc::new(AtomicUsize::new(0)));
        light(
            &once,
            Effect::Writes,
            json!({ "level": 2, KEY: "k" }),
            &runs,
            Duration::ZERO,
        )
        .await
        .unwrap();
        let other = light(
            &once,
            Effect::Writes,
            json!({ "level": 3, KEY: "k" }),
            &runs,
            Duration::ZERO,
        )
        .await;
        assert_eq!(other.unwrap_err().code, "idempotency_conflict");
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        let bad = light(
            &once,
            Effect::Writes,
            json!({ KEY: 7 }),
            &runs,
            Duration::ZERO,
        )
        .await;
        assert_eq!(bad.unwrap_err().code, "invalid_argument");
    }

    #[tokio::test]
    async fn a_repeat_while_the_first_still_runs_waits_for_its_answer() {
        let once = Arc::new(Once::default());
        let runs = Arc::new(AtomicUsize::new(0));
        let ask = json!({ KEY: "slow" });
        let first = {
            let (once, runs, ask) = (once.clone(), runs.clone(), ask.clone());
            tokio::spawn(async move {
                light(
                    &once,
                    Effect::Writes,
                    ask,
                    &runs,
                    Duration::from_millis(200),
                )
                .await
            })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        let second = light(&once, Effect::Writes, ask, &runs, Duration::ZERO).await;
        assert_eq!(first.await.unwrap(), second);
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_keyed_call_finishes_after_its_caller_goes() {
        let (once, runs) = (Once::default(), Arc::new(AtomicUsize::new(0)));
        let ask = json!({ KEY: "lost" });
        // The caller gives up before the answer comes: the lost response.
        let gave_up = tokio::time::timeout(
            Duration::from_millis(20),
            light(
                &once,
                Effect::Writes,
                ask.clone(),
                &runs,
                Duration::from_millis(100),
            ),
        )
        .await;
        assert!(gave_up.is_err());
        let retried = light(&once, Effect::Writes, ask, &runs, Duration::ZERO).await;
        assert_eq!(retried.unwrap()["run"], 1);
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn connector_keys_are_isolated_and_context_survives_keyed_and_blocking_work() {
        let once = Once::default();
        let command = command(Effect::Writes);
        for name in ["muse", "grok"] {
            let files = std::sync::Arc::new(crate::config::ConnectorFiles {
                roots: vec![std::path::PathBuf::from(format!("/{name}"))],
                withheld: vec![],
            });
            let answer = super::super::CONNECTOR_FILES
                .scope(Some(files), async {
                    super::super::CONNECTOR_SET
                        .scope(Some(name.to_owned()), async {
                            once.run(&command, json!({ KEY: "same" }), |_| async {
                        let set = super::super::connector_set();
                        let files = super::super::connector_files().unwrap();
                        let blocking = super::super::blocking(|| (
                            super::super::connector_set(),
                            super::super::connector_files().unwrap().roots[0].clone(),
                        )).await.unwrap();
                        Ok(json!({"set": set, "root": files.roots[0], "blocking": blocking}))
                    }).await.unwrap()
                        })
                        .await
                })
                .await;
            assert_eq!(answer["set"], name);
            assert_eq!(answer["root"], format!("/{name}"));
            assert_eq!(answer["blocking"][0], name);
            assert_eq!(answer["blocking"][1], format!("/{name}"));
        }
        assert_eq!(super::super::connector_set(), None);
    }

    #[tokio::test]
    async fn a_read_keeps_no_key_and_is_given_it_to_refuse() {
        let (once, runs) = (Once::default(), Arc::new(AtomicUsize::new(0)));
        let asked = json!({ KEY: "r" });
        for run in 1..=2 {
            let answer = light(&once, Effect::Reads, asked.clone(), &runs, Duration::ZERO).await;
            assert_eq!(answer.unwrap(), json!({ "run": run, "got": asked }));
        }
    }

    /// A keyed call runs on a task of its own; the files area's guards
    /// still see that an agent made it.
    #[tokio::test]
    async fn a_keyed_call_keeps_its_transport() {
        use crate::mcp::{TRANSPORT, Transport, transport};
        let once = Once::default();
        let seen = TRANSPORT
            .scope(
                Transport::Mcp,
                once.run(&command(Effect::Writes), json!({ KEY: "t" }), |_| async {
                    Ok(json!(format!("{:?}", transport())))
                }),
            )
            .await;
        assert_eq!(seen.unwrap(), json!("Some(Mcp)"));
    }
}
