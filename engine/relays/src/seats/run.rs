//! Drive one local dispatch and retain its native result.
use super::{local::adapter, transport::stage_guarded};
use crate::{
    DispatchResult, LocalSeats, Pointer, SeatBinding, SeatEvent, TurnState, TurnWatch,
    parse_completion_sentinel,
};
use serde_json::json;
use std::sync::atomic::AtomicBool;

impl LocalSeats {
    /// Run or reattach to a dispatch. Events are saved before the callback,
    /// which must accept replayed events idempotently.
    pub async fn run(
        &self,
        id: &str,
        canceled: &AtomicBool,
        mut report: impl FnMut(&SeatEvent) -> Result<(), String> + Send,
    ) -> Result<DispatchResult, crate::Error> {
        (async {
        let records = self.records().clone();
        let lock_id = id.to_owned();
        let _guard = tokio::task::spawn_blocking(move || records.execution_guard(&lock_id))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        let records = self.records();
        let dispatch = records.dispatch(id).map_err(|e| e.to_string())?;
        let events = records.events(id, 0).map_err(|e| e.to_string())?;
        let consumed_reported = events.iter().any(|event| event.key == "prompt-consumed");
        let result_reported = events.iter().any(|event| event.key == "seat-result");
        for event in &events {
            if public(event) {
                report(event)?;
            }
        }
        if let Some(result) = records.result(id).map_err(|e| e.to_string())? {
            return Ok(result);
        }
        let seat = records
            .seat(id)
            .map_err(|e| e.to_string())?
            .ok_or("dispatch has no seat")?;
        self.engine()
            .verify(&seat.session)
            .await
            .map_err(|e| e.to_string())?;
        let pane = seat.session.pane_id;
        let mut changes = self.engine().watch();
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                if self.engine().follow(pane).is_some() {
                    break Ok::<(), String>(());
                }
                changes.changed().await.map_err(|e| e.to_string())?;
            }
        })
        .await
        .map_err(|_| "seat did not appear in the terminal engine".to_string())??;
        let (kind, adapter) = adapter(&dispatch.harness)?;
        let path = records.brief_path(id).map_err(|e| e.to_string())?;
        let text = brief_pointer(&path);
        let pid = self.engine().pid(pane).await.ok();
        let mut pointer = Pointer {
            text: text.clone(),
            // A session that was already live records its turns where it runs.
            cwd: seat.cwd.clone().unwrap_or_else(|| dispatch.cwd.clone()),
            pid,
            not_before: std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|time| time.checked_sub(std::time::Duration::from_secs(2))),
            binding: Some(SeatBinding {
                model: dispatch.model.clone(),
                effort: dispatch.effort.clone(),
            }),
            ..Default::default()
        };
        if let Some(event) = events.iter().find(|event| event.key == "prompt-consumed") {
            pointer.transcript = event
                .data
                .get("transcript")
                .and_then(|v| v.as_str())
                .map(Into::into);
            pointer.session_id = event
                .data
                .get("native_session_id")
                .and_then(|v| v.as_str())
                .map(Into::into);
            if let Some(value) = event.data.get("known_threads") {
                pointer.known_threads =
                    serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
            }
        }
        let started = events.iter().any(|event| event.key == "stage-started");
        let already_consumed = if started {
            adapter
                .turn(self.roots(), &pointer, &dispatch.run_id)
                .map_err(|e| e.to_string())?
                .consumed
        } else {
            false
        };
        let entered = events.iter().any(|event| event.key == "enter-intent");
        let staged = events.iter().any(|event| event.key == "stage-finished");
        if !already_consumed && !staged {
            records
                .append(id, "stage-started", "stage_started", Default::default())
                .map_err(|e| e.to_string())?;
            stage_guarded(
                self.engine().as_ref(),
                pane,
                kind,
                adapter.as_ref(),
                &text,
                canceled,
                started,
                entered,
                dispatch.reuse_dispatch.is_some(),
                || {
                    records
                        .append(id, "enter-intent", "enter_intent", Default::default())
                        .map(|_| ())
                        .map_err(|e| e.to_string())
                },
                |state, detail, since| {
                    let key = format!(
                        "state-{}",
                        records.events(id, 0).map_err(|e| e.to_string())?.len() + 1
                    );
                    let data = json!({"dispatch_id":id,"state":state,"detail":detail,"since":since});
                    let event = records
                        .append(
                            id,
                            &key,
                            "seat_state",
                            data.as_object().cloned().unwrap_or_default(),
                        )
                        .map_err(|e| e.to_string())?;
                    report(&event)
                },
            )
            .await?;
            records
                .append(id, "stage-finished", "stage_finished", Default::default())
                .map_err(|e| e.to_string())?;
        }
        let adapter_sent = events.iter().any(|event| event.key == "adapter-send");
        let data = json!({"dispatch_id":id,"step_id":dispatch.step_id,"seat_id":dispatch.seat_id,"session_ref":format!("terminal:{}", seat.session_name),"adapter":"terminal","sent":true});
        let event = records
            .append(
                id,
                "adapter-send",
                "adapter_send",
                data.as_object().cloned().unwrap_or_default(),
            )
            .map_err(|e| e.to_string())?;
        if !adapter_sent {
            report(&event)?;
        }
        let watch = TurnWatch {
            engine: self.engine().as_ref(),
            pane,
            kind,
            adapter: adapter.clone(),
            roots: self.roots(),
            run_id: &dispatch.run_id,
            canceled,
            reminded: events
                .iter()
                .filter(|event| event.kind == "seat_idle_recovery")
                .count(),
            reminder_grace: self.reminder_grace,
        };
        let report = std::sync::Mutex::new(&mut report);
        let turn = watch.wait(&mut pointer, |selected, turn| {
            let data = json!({"dispatch_id":id,"session_name":seat.session_name,"native_session_id":turn.session_id,"transcript":selected.transcript,"known_threads":selected.known_threads});
            let event = records.append(id, "prompt-consumed", "seat_prompt_consumed", data.as_object().cloned().unwrap_or_default()).map_err(|e| e.to_string())?;
            if consumed_reported { Ok(()) } else { report.lock().map_err(|e| e.to_string())?(&event) }
        }, |state, detail, since| {
            let key = format!("state-{}", records.events(id, 0).map_err(|e| e.to_string())?.len() + 1);
            let data = json!({"dispatch_id":id,"state":state,"detail":detail,"since":since});
            let kind = if state == "seat_idle_recovery" { "seat_idle_recovery" } else { "seat_state" };
            let event = records.append(id, &key, kind, data.as_object().cloned().unwrap_or_default()).map_err(|e| e.to_string())?;
            report.lock().map_err(|e| e.to_string())?(&event)
        }).await.map_err(|error| error.message)?;
        let TurnState::Completed { text: answer } = turn.state.clone() else {
            return Err("the seat's turn ended without completing".into());
        };
        if answer.len() > 1024 * 1024 {
            return Err("oversized_output: native seat output exceeds 1 MiB".into());
        }
        let sentinel = parse_completion_sentinel(&answer, &dispatch.run_id)
            .ok_or("native completion lacks this run's sentinel")?;
        let result = DispatchResult {
            text: answer,
            status: sentinel.status.clone(),
        };
        let mut data = json!({"dispatch_id":id,"step_id":dispatch.step_id,"seat_id":dispatch.seat_id,"status":sentinel.status,"sentinel":{"run_id":sentinel.run_id,"status":sentinel.status,"artifact":sentinel.artifact}});
        // Who did the turn and what it spent, as its transcript says, so the
        // run's attempts record them once and never read transcripts again.
        // A harness that does not record its effort ran on the one it was
        // started with, which is medium when the seat named none.
        let effort = [&turn.effort, &dispatch.effort].into_iter().find(|e| !e.is_empty()).map_or("medium", String::as_str);
        data["model"] = json!(turn.model);
        data["effort"] = json!(effort);
        data["native_session_id"] = json!(turn.session_id);
        data["finished_at"] = json!(crate::run_storage::now());
        let parts = |usage: crate::harness::TokenUsage| json!({"input":usage.input,"cache_write":usage.cache_write,"cache_read":usage.cache_read,"output":usage.output});
        match adapter.tokens_since(&pointer).and_then(|usage| Ok((usage, adapter.tokens_by_model(&pointer)?))) {
            Ok((usage, by_model)) => {
                data["usage"] = parts(usage);
                if !by_model.is_empty() {
                    data["usage_by_model"] = by_model.into_iter().map(|(model, usage)| (model, parts(usage))).collect::<serde_json::Map<_, _>>().into();
                }
            }
            Err(error) => data["usage_error"] = json!(error.message),
        }
        let event = records
            .append(
                id,
                "seat-result",
                "seat_result",
                data.as_object().cloned().unwrap_or_default(),
            )
            .map_err(|e| e.to_string())?;
        records
            .finish(id, result.clone())
            .map_err(|e| e.to_string())?;
        if !result_reported {
            report.lock().map_err(|e| e.to_string())?(&event)?;
        }
        Ok(result)
     }).await.map_err(|message: String| crate::Error::new("seat_error", message))
    }
}
fn public(event: &SeatEvent) -> bool {
    matches!(
        event.kind.as_str(),
        "seat_created"
            | "seat_prompt_consumed"
            | "adapter_send"
            | "seat_result"
            | "seat_cleanup"
            | "seat_state"
            | "seat_idle_recovery"
    )
}

/// The line pasted into a seat that points it at its brief; token counts
/// start after it.
pub(super) fn brief_pointer(path: &std::path::Path) -> String {
    format!(
        "Read the file {} and execute it exactly; it is your whole brief.",
        path.display()
    )
}
