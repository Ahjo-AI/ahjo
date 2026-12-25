use super::{
    adapter::{Pointer, TokenUsage},
    transcript::{
        antigravity_said, freehand_pointer, grok_store, grok_store_tokens, pointer_matches,
        records, s, text,
    },
};
use ahjo_term::waiting::harness::Harness;
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    fs, io,
    path::Path,
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
type ByModel = BTreeMap<String, TokenUsage>;
fn num(v: &Value, key: &str) -> i64 {
    v[key].as_i64().unwrap_or_default()
}
fn usage(v: &Value, pi: bool) -> TokenUsage {
    if pi {
        TokenUsage {
            input: num(v, "input"),
            cache_write: num(v, "cacheWrite"),
            cache_read: num(v, "cacheRead"),
            output: num(v, "output"),
        }
    } else {
        TokenUsage {
            input: num(v, "input_tokens"),
            cache_write: num(v, "cache_creation_input_tokens"),
            cache_read: num(v, "cache_read_input_tokens"),
            output: num(v, "output_tokens"),
        }
    }
}
fn claude_file(
    path: &Path,
    pointer: Option<&str>,
    since: Option<OffsetDateTime>,
) -> io::Result<(ByModel, Option<OffsetDateTime>)> {
    let mut messages = HashMap::new();
    let mut counting = pointer.is_none();
    let mut started = None;
    for r in records(path)? {
        let at = OffsetDateTime::parse(s(&r, "timestamp"), &Rfc3339).ok();
        let msg = &r["message"];
        if pointer.is_some_and(|p| {
            s(&r, "type") == "user"
                && r["isMeta"] != true
                && pointer_matches(&text(&msg["content"]), p)
        }) {
            messages.clear();
            counting = true;
            started = at;
            continue;
        }
        if !counting
            || s(&r, "type") != "assistant"
            || msg["usage"].is_null()
            || s(msg, "id").is_empty()
        {
            continue;
        }
        if let Some(since) = since
            && at.is_none_or(|at| at < since)
        {
            continue;
        }
        messages.insert(
            s(msg, "id").to_owned(),
            (s(msg, "model").to_owned(), usage(&msg["usage"], false)),
        );
    }
    let mut total = ByModel::new();
    for (model, value) in messages.into_values() {
        total.entry(model).or_default().add(value);
    }
    Ok((total, started))
}
/// What each model spent since `pointer`: a Claude agent's subagents may
/// run on another model than its own.
fn claude(path: &Path, pointer: &str) -> io::Result<ByModel> {
    let (mut total, since) = claude_file(path, Some(pointer), None)?;
    if let Some(since) = since {
        let dir = path.with_extension("").join("subagents");
        match fs::read_dir(dir) {
            Ok(entries) => {
                for entry in entries {
                    let path = entry?.path();
                    if path.extension().is_some_and(|s| s == "jsonl") {
                        for (model, spent) in claude_file(&path, None, Some(since))?.0 {
                            total.entry(model).or_default().add(spent);
                        }
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
    }
    Ok(total)
}
fn codex(path: &Path, pointer: &str) -> io::Result<TokenUsage> {
    let mut before = TokenUsage::default();
    let mut latest = TokenUsage::default();
    let mut consumed = false;
    for r in records(path)? {
        let p = &r["payload"];
        if s(&r, "type") == "response_item"
            && s(p, "type") == "message"
            && s(p, "role") == "user"
            && text(&p["content"]) == pointer
        {
            consumed = true;
            before = latest;
        }
        if s(&r, "type") == "event_msg" && s(p, "type") == "token_count" && !p["info"].is_null() {
            let t = &p["info"]["total_token_usage"];
            let cache_read = num(t, "cached_input_tokens");
            let cache_write = num(t, "cache_write_input_tokens");
            latest = TokenUsage {
                input: num(t, "input_tokens") - cache_read - cache_write,
                cache_write,
                cache_read,
                output: num(t, "output_tokens"),
            };
        }
    }
    if !consumed {
        return Ok(TokenUsage::default());
    }
    Ok(TokenUsage {
        input: latest.input - before.input,
        cache_write: latest.cache_write - before.cache_write,
        cache_read: latest.cache_read - before.cache_read,
        output: latest.output - before.output,
    })
}
fn pi(path: &Path, pointer: &str) -> io::Result<TokenUsage> {
    let mut total = TokenUsage::default();
    let mut counting = false;
    for r in records(path)? {
        let msg = &r["message"];
        if s(&r, "type") == "message"
            && s(msg, "role") == "user"
            && text(&msg["content"]) == pointer
        {
            counting = true;
            total = TokenUsage::default();
            continue;
        }
        let u = if s(&r, "type") == "message" && s(msg, "role") == "assistant" {
            &msg["usage"]
        } else {
            &r["usage"]
        };
        if counting && !u.is_null() {
            total.add(usage(u, true));
        }
    }
    Ok(total)
}
fn grok(path: &Path, pointer: &str) -> io::Result<TokenUsage> {
    let mut total = TokenUsage::default();
    let mut counting = false;
    for record in records(path)? {
        let update = &record["params"]["update"];
        let kind = s(update, "sessionUpdate");
        if kind == "user_message_chunk" && pointer_matches(s(&update["content"], "text"), pointer) {
            counting = true;
            total = TokenUsage::default();
            continue;
        }
        if !counting || kind != "turn_completed" {
            continue;
        }
        // `inputTokens` already includes the cache. The uncached input is
        // what remains after the cached read and the cache write.
        let usage = &update["usage"];
        let cache_read = num(usage, "cachedReadTokens");
        let cache_write = num(usage, "cacheCreationTokens");
        total.add(TokenUsage {
            input: num(usage, "inputTokens") - cache_read - cache_write,
            cache_write,
            cache_read,
            output: num(usage, "outputTokens"),
        });
    }
    Ok(total)
}
/// Each model response carries its own usage; `input_tokens` is what the
/// cache did not hold.
fn antigravity(path: &Path, pointer: &str) -> io::Result<TokenUsage> {
    let mut total = TokenUsage::default();
    let mut counting = false;
    for row in records(path)? {
        match s(&row, "type") {
            "USER_INPUT" if pointer_matches(antigravity_said(s(&row, "content")), pointer) => {
                counting = true;
                total = TokenUsage::default();
            }
            "PLANNER_RESPONSE" if counting => total.add(TokenUsage {
                input: num(&row, "input_tokens"),
                cache_write: 0,
                cache_read: num(&row, "cache_read_tokens"),
                output: num(&row, "output_tokens"),
            }),
            _ => {}
        }
    }
    Ok(total)
}
/// Each model response's usage; `input_tokens` holds the cached read and
/// the cache write too.
fn freehand(path: &Path, pointer: &str) -> io::Result<TokenUsage> {
    let mut total = TokenUsage::default();
    let mut counting = false;
    for row in records(path)? {
        if freehand_pointer(&row, pointer) {
            counting = true;
            total = TokenUsage::default();
        } else if counting && s(&row, "kind") == "model_call" {
            let cache_read = num(&row, "cached_tokens");
            let cache_write = num(&row, "cache_write_tokens");
            total.add(TokenUsage {
                input: (num(&row, "input_tokens") - cache_read - cache_write).max(0),
                cache_write,
                cache_read,
                output: num(&row, "output_tokens"),
            });
        }
    }
    Ok(total)
}
fn transcript(pointer: &Pointer) -> io::Result<&Path> {
    pointer.transcript.as_deref().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "transcript path has not been discovered",
        )
    })
}
/// What each model spent, where more than one did; else empty. Only
/// Claude's transcripts name a model per message.
pub(super) fn read_by_model(h: Harness, pointer: &Pointer) -> io::Result<ByModel> {
    if h != Harness::Claude {
        return Ok(ByModel::new());
    }
    let mut spent = claude(transcript(pointer)?, &pointer.text)?;
    // A message the harness wrote itself names a model but spent nothing.
    spent.retain(|_, usage| *usage != TokenUsage::default());
    if spent.len() < 2 {
        spent.clear();
    }
    Ok(spent)
}
pub(super) fn read(h: Harness, pointer: &Pointer) -> io::Result<TokenUsage> {
    let path = transcript(pointer)?;
    match h {
        Harness::Claude => {
            let mut total = TokenUsage::default();
            for spent in claude(path, &pointer.text)?.into_values() {
                total.add(spent);
            }
            Ok(total)
        }
        Harness::Codex => codex(path, &pointer.text),
        Harness::Pi => pi(path, &pointer.text),
        Harness::Grok if grok_store(path) => grok_store_tokens(path, &pointer.text),
        Harness::Grok => grok(path, &pointer.text),
        Harness::Antigravity => antigravity(path, &pointer.text),
        Harness::Freehand => freehand(path, &pointer.text),
    }
}
