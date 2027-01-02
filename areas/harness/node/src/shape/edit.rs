//! Changes the page makes to what shapes an agent, each saved to the file
//! it came from: a file's text, a hook, a setting. A write replaces the
//! file whole (a new file beside it, renamed over it), keeps its
//! permissions from its first byte, and goes through a link to the file it leads to. One that is
//! there and cannot be read is left alone ([`bytes_in`]). A text write names
//! the version it replaces; a hook names what it ran when it was read, so
//! nothing changed meanwhile is overwritten. What a chat read may
//! be a stand-in for a value that is not shown to it: it is taken for that
//! value where it was read, and refused anywhere else ([`kept`]).

use super::{Roots, claude, codex, kept, shown};
use ahjo_core::Error;
use ahjo_harness_contract::commands::{HookEdited, SettingEdited};
use ahjo_harness_contract::shape::Hook;
use ahjo_harness_contract::shape::{
    Harness, HookAt, HookChange, HookEdit, HookSpec, HookWas, INVALID, NOT_FOUND, Origin, STALE,
    SettingEdit, Text, Write,
};
use ahjo_node_kit::whole_file;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// One change at a time on this node.
static WRITING: Mutex<()> = Mutex::new(());

fn lock() -> std::sync::MutexGuard<'static, ()> {
    WRITING.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn etag(bytes: &[u8]) -> String {
    let d = Sha256::digest(bytes);
    d[..12].iter().map(|b| format!("{b:02x}")).collect()
}

fn invalid(m: impl Into<String>) -> Error {
    Error::new(INVALID, m.into())
}

/// The path as given, `~/` meaning the home folder; it must be full.
pub fn path(roots: &Roots, written: &str) -> Result<PathBuf, Error> {
    let p = match written.strip_prefix("~/") {
        Some(rest) => roots.home.dir.join(rest),
        None => PathBuf::from(written),
    };
    if !p.is_absolute() {
        return Err(invalid(format!("{written:?} is not a full path")));
    }
    Ok(p)
}

/// Where the bytes of `p` are, or go for a file that is not there yet:
/// through every link, also one that leads to nothing so far.
fn real(p: &Path) -> PathBuf {
    /// As many as Linux follows.
    const LINKS: usize = 40;
    if let Ok(real) = p.canonicalize() {
        return real;
    }
    let mut at = p.to_owned();
    for _ in 0..LINKS {
        let Ok(to) = std::fs::read_link(&at) else {
            return at;
        };
        at = at.parent().unwrap_or(Path::new("")).join(to);
    }
    p.to_owned()
}

pub fn read_text(roots: &Roots, written: &str) -> Result<Text, Error> {
    let p = path(roots, written)?;
    let target = super::target(&p).map(|t| shown(&t));
    match super::reading::bytes(&p) {
        Ok(bytes) => Ok(Text {
            path: shown(&p),
            target,
            etag: etag(&bytes),
            text: String::from_utf8(bytes)
                .map_err(|_| invalid(format!("{} is not text", p.display())))?,
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Text {
            path: shown(&p),
            target,
            ..Text::default()
        }),
        Err(e) => Err(Error::new(NOT_FOUND, format!("{}: {e}", p.display()))),
    }
}

pub fn write_text(roots: &Roots, w: &Write) -> Result<Text, Error> {
    let p = path(roots, &w.path)?;
    let _guard = lock();
    let now = bytes_in(&p)?.map_or_else(String::new, |bytes| etag(&bytes));
    if now != w.etag {
        return Err(Error::new(
            STALE,
            format!("{} changed since it was read; read it again", p.display()),
        ));
    }
    replace(&p, w.text.as_bytes())?;
    read_text(roots, &w.path)
}

/// Writes `bytes` as the whole of the file `p` leads to.
fn replace(p: &Path, bytes: &[u8]) -> Result<(), Error> {
    let to = real(p);
    let failed = |e: std::io::Error| Error::new(INVALID, format!("{}: {e}", to.display()));
    let dir = to
        .parent()
        .ok_or_else(|| invalid("no folder to write in"))?;
    std::fs::create_dir_all(dir).map_err(failed)?;
    let permissions = match std::fs::metadata(&to) {
        Ok(meta) => Some(meta.permissions()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(failed(e)),
    };
    whole_file::replace(&to, permissions, |out| out.write_all(bytes)).map_err(failed)
}

/// What is in a file that is about to be changed: none when it is not there,
/// and only then. Any other failure refuses the change, which would replace
/// what could not be read.
fn bytes_in(p: &Path) -> Result<Option<Vec<u8>>, Error> {
    match super::reading::bytes(p) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(unreadable(p, e)),
    }
}

/// The text of a file that is about to be changed, as [`bytes_in`] has it.
pub(super) fn text_in(p: &Path) -> Result<Option<String>, Error> {
    let text = bytes_in(p)?.map(String::from_utf8).transpose();
    text.map_err(|e| unreadable(p, e.utf8_error()))
}

fn unreadable(p: &Path, why: impl std::fmt::Display) -> Error {
    invalid(format!(
        "{} cannot be read, so it is left as it is: {why}",
        p.display()
    ))
}

/// The value of a JSON settings file that is about to be changed, `{}` when
/// it is not there or empty.
pub(super) fn json_value(p: &Path) -> Result<Value, Error> {
    let text = text_in(p)?.unwrap_or_default();
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    let value: Value = serde_json::from_str(&text)
        .map_err(|e| invalid(super::unread(p, &format!("JSON: {e}"))))?;
    if !value.is_object() {
        return Err(invalid(super::unread(p, "a JSON object")));
    }
    Ok(value)
}

fn save_json(p: &Path, v: &Value) -> Result<(), Error> {
    let mut text = serde_json::to_string_pretty(v).map_err(|e| invalid(e.to_string()))?;
    text.push('\n');
    save_text(p, &text)
}

/// Writes `text` as the whole of the settings file `p`, its lines ended as
/// the file's first one is.
pub(super) fn save_text(p: &Path, text: &str) -> Result<(), Error> {
    if ends_with_cr(&text_in(p)?.unwrap_or_default()) {
        let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
        return replace(p, text.as_bytes());
    }
    replace(p, text.as_bytes())
}

/// Whether the lines of `text` end as Windows ends them, as its first does.
pub(super) fn ends_with_cr(text: &str) -> bool {
    let first = text.split_inclusive('\n').next().unwrap_or_default();
    first.ends_with("\r\n")
}

/// Hooks switched off where the harness has no switch: kept aside in the
/// node's folder with the file they came from, to be put back.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq)]
struct Parked {
    harness: String,
    file: String,
    event: String,
    matcher: Option<String>,
    hook: Value,
}

fn parked_list(roots: &Roots) -> Result<Vec<Parked>, Error> {
    parked_in(roots, &text_in(&roots.parked)?.unwrap_or_default())
}

/// The list in `text`. Each names its file in full, as what a chat may see
/// goes by it; one kept under `~/` is expanded.
fn parked_in(roots: &Roots, text: &str) -> Result<Vec<Parked>, Error> {
    if text.trim().is_empty() {
        return Ok(vec![]);
    }
    let mut list: Vec<Parked> = serde_json::from_str(text).map_err(|e| {
        // Its own words can quote a hook, which may hold a secret.
        let what = format!("the list of switched-off hooks: line {}", e.line());
        invalid(super::unread(&roots.parked, &what))
    })?;
    for p in &mut list {
        if let Ok(full) = path(roots, &p.file) {
            p.file = shown(&full);
        }
    }
    Ok(list)
}

fn save_parked(roots: &Roots, list: &[Parked]) -> Result<(), Error> {
    save_json(&roots.parked, &json!(list))
}

/// The hooks of `harness` kept aside, as hooks that are off; a note when
/// their list cannot be read.
pub fn parked(roots: &Roots, harness: &str, notes: &mut Vec<String>) -> Vec<Hook> {
    let text = super::read_text(&roots.parked, notes).unwrap_or_default();
    let list = parked_in(roots, &text).unwrap_or_else(|e| {
        notes.push(e.message);
        vec![]
    });
    list.iter()
        .enumerate()
        .filter(|(_, p)| p.harness == harness)
        .map(|(i, p)| {
            let mut h = claude::hook(
                &p.file,
                origin_of(roots, &p.file),
                &p.event,
                p.matcher.clone(),
                &p.hook,
                false,
                0,
                i,
            );
            h.at.parked = true;
            h
        })
        .collect()
}

fn origin_of(roots: &Roots, file: &str) -> Origin {
    if Path::new(file).starts_with(&roots.home.dir)
        && file.contains("/.claude/settings.json")
        && Path::new(file).parent() == Some(&roots.home.dir.join(".claude"))
    {
        Origin::User
    } else if file.ends_with("settings.local.json") {
        Origin::Local
    } else {
        Origin::Project
    }
}

/// Whether `h`, a hook of `event` in `file`, runs `was`: what it was
/// answered to run, or what the file has.
pub fn runs(file: &str, event: &str, h: &Value, was: &str) -> bool {
    let run = claude::hook("", Origin::User, event, None, h, true, 0, 0).run;
    let same = |shown: &str| shown.trim() == was.trim();
    same(&run) || same(&kept::command(file, event, &run))
}

/// Whether `h`, a hook of `event` in `file` with its matcher, is the one that
/// was read as `was`.
pub fn is_it(file: &str, event: &str, (matcher, h): (Option<&str>, &Value), was: &HookWas) -> bool {
    let has = matcher.unwrap_or_default();
    let same_matcher = was.matcher.as_deref().is_none_or(|was| {
        let was = some_matcher(was.trim()).unwrap_or_default();
        was == has.trim() || was == kept::matcher(file, event, has).trim()
    });
    same_matcher && runs(file, event, h, &was.run)
}

/// What the hooks of `group`, a group in a settings file, match; none when
/// that is everything.
pub fn group_matcher(group: &Value) -> Option<&str> {
    some_matcher(group["matcher"].as_str()?)
}

fn some_matcher(matcher: &str) -> Option<&str> {
    Some(matcher).filter(|m| !m.is_empty() && *m != "*")
}

/// A new hook with its matcher.
pub fn new_hook(spec: &HookSpec) -> Result<(Option<String>, Value), Error> {
    let mut h = json!({});
    set_command(&mut h, spec.command.as_deref().unwrap_or_default())?;
    set_timeout(&mut h, spec.timeout);
    Ok((matcher_of(spec, None)?, h))
}

/// The hook `h` of `event` in `file`, with its matcher, changed to what
/// `spec` asks. What `spec` leaves out or gives back as it was answered
/// stays, a hook that is no command too.
fn changed(
    spec: &HookSpec,
    file: &str,
    event: &str,
    (matcher, mut h): (Option<String>, Value),
) -> Result<(Option<String>, Value), Error> {
    if let Some(command) = spec.command.as_deref().map(str::trim)
        && !runs(file, event, &h, command)
    {
        let kind = h["type"].as_str().unwrap_or("command");
        if kind != "command" {
            return Err(invalid(format!(
                "this hook is of the kind {kind} and runs no command: change it in {file}, where it is while it is switched on"
            )));
        }
        set_command(&mut h, command)?;
    }
    set_timeout(&mut h, spec.timeout);
    let now = matcher.map(|m| (kept::matcher(file, event, &m), m));
    Ok((matcher_of(spec, now)?, h))
}

fn set_command(h: &mut Value, command: &str) -> Result<(), Error> {
    let command = command.trim();
    if command.is_empty() {
        return Err(invalid("a hook needs a command"));
    }
    if kept::is_stand_in(command) {
        return Err(kept::unknown());
    }
    h["type"] = json!("command");
    h["command"] = json!(command);
    Ok(())
}

fn set_timeout(h: &mut Value, timeout: Option<u64>) {
    let (Some(timeout), Some(h)) = (timeout, h.as_object_mut()) else {
        return;
    };
    // Codex takes either name, and not both.
    h.shift_remove("timeoutSec");
    match timeout {
        0 => drop(h.shift_remove("timeout")),
        t => drop(h.insert("timeout".into(), json!(t))),
    }
}

/// The matcher `spec` asks for. `now` is the present one, as it is answered
/// and as the file has it.
fn matcher_of(spec: &HookSpec, now: Option<(String, String)>) -> Result<Option<String>, Error> {
    let Some(asked) = spec.matcher.as_deref().map(str::trim) else {
        return Ok(now.map(|(_, has)| has));
    };
    match now {
        _ if asked.is_empty() || asked == "*" => Ok(None),
        Some((shown, has)) if asked == shown => Ok(Some(has)),
        _ if kept::is_stand_in(asked) => Err(kept::unknown()),
        _ => Ok(Some(asked.to_owned())),
    }
}

/// The settings value `v` of the file `p`, if its hooks on `events` are in
/// the form an edit goes by.
pub fn formed(p: &Path, v: Value, events: &[&str]) -> Result<Value, Error> {
    let none_or = |v: &Value, each: fn(&Value) -> bool| {
        v.is_null() || v.as_array().is_some_and(|list| list.iter().all(each))
    };
    let hooks = &v["hooks"];
    let good = v.is_object()
        && (hooks.is_null() || hooks.is_object())
        && events.iter().all(|event| {
            let groups = &hooks[*event];
            none_or(groups, Value::is_object)
                && groups
                    .as_array()
                    .into_iter()
                    .flatten()
                    .all(|group| none_or(&group["hooks"], Value::is_object))
        });
    if good {
        return Ok(v);
    }
    Err(invalid(format!(
        "{} has hooks in a form Ahjo does not know: change the file itself",
        p.display()
    )))
}

/// Puts `h` under `event` in a settings value: in the group with the same
/// matcher, or a new group at the end.
pub fn insert(v: &mut Value, event: &str, matcher: Option<&str>, h: Value) {
    if !v.is_object() {
        *v = json!({});
    }
    if !v["hooks"].is_object() {
        v["hooks"] = json!({});
    }
    if !v["hooks"][event].is_array() {
        v["hooks"][event] = json!([]);
    }
    let groups = v["hooks"][event].as_array_mut().expect("an array");
    let same = |g: &Value| group_matcher(g) == matcher;
    if let Some(g) = groups.iter_mut().find(|g| same(g)) {
        if !g["hooks"].is_array() {
            g["hooks"] = json!([]);
        }
        g["hooks"].as_array_mut().expect("an array").push(h);
    } else {
        let mut g = json!({"hooks": [h]});
        if let Some(m) = matcher {
            g = json!({"matcher": m, "hooks": g["hooks"].take()});
        }
        groups.push(g);
    }
}

/// Changes the hook at `at` in the settings value `v` of `file` to what
/// `spec` asks, if it is still `was`. It stays at its place, which others
/// know it by, unless its event or matcher changes; then it goes where a new
/// one would.
pub fn set(
    v: &mut Value,
    file: &str,
    at: &HookAt,
    was: &HookWas,
    spec: &HookSpec,
) -> Result<(), Error> {
    let mut without = v.clone();
    let old = take(&mut without, file, at, was)?;
    let had = old.0.clone();
    let (matcher, h) = changed(spec, file, &at.event, old)?;
    if spec.event == at.event && matcher == had {
        v["hooks"][&at.event][at.group]["hooks"][at.index] = h;
    } else {
        insert(&mut without, &spec.event, matcher.as_deref(), h);
        *v = without;
    }
    Ok(())
}

/// Takes the hook at `at` out of the settings value `v` of `file`, if it
/// is still `was`, with its matcher. Empty groups and events go with it.
pub fn take(
    v: &mut Value,
    file: &str,
    at: &HookAt,
    was: &HookWas,
) -> Result<(Option<String>, Value), Error> {
    let gone = || {
        Error::new(
            STALE,
            format!(
                "the {} hook changed since it was read; read it again",
                at.event
            ),
        )
    };
    let groups = v["hooks"][&at.event].as_array_mut().ok_or_else(gone)?;
    let group = groups.get_mut(at.group).ok_or_else(gone)?;
    let matcher = group_matcher(group).map(str::to_owned);
    let list = group["hooks"].as_array_mut().ok_or_else(gone)?;
    let h = list.get(at.index).ok_or_else(gone)?;
    if !is_it(file, &at.event, (matcher.as_deref(), h), was) {
        return Err(gone());
    }
    let h = list.remove(at.index);
    if list.is_empty() {
        groups.remove(at.group);
    }
    if groups.is_empty()
        && let Some(o) = v["hooks"].as_object_mut()
    {
        o.shift_remove(&at.event);
    }
    if v["hooks"].as_object().is_some_and(|o| o.is_empty())
        && let Some(o) = v.as_object_mut()
    {
        o.shift_remove("hooks");
    }
    Ok((matcher, h))
}

pub fn hook_edit(roots: &Roots, edit: &HookEdit) -> Result<HookEdited, Error> {
    let harness = edited(&edit.harness, &edit.file)?;
    let _guard = lock();
    match harness.id {
        "codex" => codex::hook_edit(roots, edit),
        _ => claude_hook(roots, edit),
    }
}

/// The harness `named`, if Ahjo changes its hooks and settings.
fn edited(named: &str, file: &str) -> Result<&'static Harness, Error> {
    let harness = super::known(named)?;
    if harness.edits {
        return Ok(harness);
    }
    Err(invalid(format!(
        "Ahjo shows {}'s hooks and settings and does not change them: change {file} itself",
        harness.name
    )))
}

fn claude_hook(roots: &Roots, edit: &HookEdit) -> Result<HookEdited, Error> {
    let file = path(roots, &edit.file)?;
    let named = shown(&file);
    let parked_at = |at: &HookAt, was: &HookWas, list: &[Parked]| -> Result<usize, Error> {
        let p = list.get(at.index).filter(|p| {
            let hook = (p.matcher.as_deref(), &p.hook);
            (p.harness == "claude" && p.file == named && p.event == at.event)
                && is_it(&p.file, &p.event, hook, was)
        });
        p.map(|_| at.index).ok_or_else(|| {
            Error::new(
                STALE,
                "the switched-off hook changed since it was read; read it again",
            )
        })
    };
    match &edit.change {
        HookChange::Add { hook } => {
            known_event("claude", &hook.event)?;
            let mut v = formed(&file, json_value(&file)?, &[&hook.event])?;
            let (matcher, h) = new_hook(hook)?;
            insert(&mut v, &hook.event, matcher.as_deref(), h);
            save_json(&file, &v)?;
        }
        HookChange::Set { at, was, hook } if at.parked => {
            let mut list = parked_list(roots)?;
            let i = parked_at(at, was, &list)?;
            let p = &mut list[i];
            let old = (p.matcher.take(), p.hook.take());
            (p.matcher, p.hook) = changed(hook, &p.file, &p.event, old)?;
            p.event = hook.event.clone();
            save_parked(roots, &list)?;
        }
        HookChange::Set { at, was, hook } => {
            known_event("claude", &hook.event)?;
            let mut v = formed(&file, json_value(&file)?, &[&at.event, &hook.event])?;
            set(&mut v, &named, at, was, hook)?;
            save_json(&file, &v)?;
        }
        HookChange::Remove { at, was } if at.parked => {
            let mut list = parked_list(roots)?;
            let i = parked_at(at, was, &list)?;
            list.remove(i);
            save_parked(roots, &list)?;
        }
        HookChange::Remove { at, was } => {
            let mut v = formed(&file, json_value(&file)?, &[&at.event])?;
            take(&mut v, &named, at, was)?;
            save_json(&file, &v)?;
        }
        HookChange::Switch { at, was, on: true } if at.parked => {
            let mut list = parked_list(roots)?;
            let i = parked_at(at, was, &list)?;
            let p = list.remove(i);
            let mut v = formed(&file, json_value(&file)?, &[&p.event])?;
            insert(&mut v, &p.event, p.matcher.as_deref(), p.hook);
            save_json(&file, &v)?;
            save_parked(roots, &list)?;
        }
        HookChange::Switch { at, was, on: false } if !at.parked => {
            let mut v = formed(&file, json_value(&file)?, &[&at.event])?;
            let (matcher, h) = take(&mut v, &named, at, was)?;
            let mut list = parked_list(roots)?;
            list.push(Parked {
                harness: "claude".into(),
                file: named.clone(),
                event: at.event.clone(),
                matcher,
                hook: h,
            });
            save_parked(roots, &list)?;
            save_json(&file, &v)?;
        }
        HookChange::Switch { .. } => {}
    }
    Ok(HookEdited {
        file: edit.file.clone(),
    })
}

pub fn known_event(harness: &str, event: &str) -> Result<(), Error> {
    if ahjo_harness_contract::shape::events(harness).contains(&event) {
        Ok(())
    } else {
        Err(invalid(format!("{harness} has no hook event {event:?}")))
    }
}

pub fn setting_edit(roots: &Roots, edit: &SettingEdit) -> Result<SettingEdited, Error> {
    let file = path(roots, &edit.file)?;
    if kept::is_stand_in(&edit.key) {
        return Err(invalid(
            "a key that is not shown cannot be named: change the file itself",
        ));
    }
    let harness = edited(&edit.harness, &edit.file)?;
    let _guard = lock();
    let toml = harness.id == "codex";
    let mut v = if toml {
        let text = text_in(&file)?.unwrap_or_default();
        super::toml_value(&file, &text).map_err(invalid)?
    } else {
        json_value(&file)?
    };
    let names = names(&file, &v, &edit.key)?;
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    if names[0] == "hooks" {
        return Err(invalid("hooks are changed as hooks"));
    }
    let now = names.iter().try_fold(&v, |v, name| v.get(name));
    if now.is_none() && edit.value.is_null() {
        return Err(Error::new(
            NOT_FOUND,
            format!("{} has no setting {}", file.display(), edit.key),
        ));
    }
    if toml {
        // A date is given back as it was answered, as text.
        let answered = now.map(codex::dates_as_text);
        let value = kept::put_back(&shown(&file), &names, &edit.value, answered.as_ref())?;
        codex::setting_edit(&file, &names, &codex::text_as_dates(value, now))?;
    } else {
        let value = kept::put_back(&shown(&file), &names, &edit.value, now)?;
        set_json(&mut v, &names, &value);
        save_json(&file, &v)?;
    }
    Ok(SettingEdited {
        file: edit.file.clone(),
        key: edit.key.clone(),
    })
}

/// The names on the way to the setting `key` (dotted) in `v`, which `file`
/// has. A name in quotes is taken whole. One without them may hold a dot
/// too, so those that are there are matched first; what is left is new, and
/// split at each dot.
fn names(file: &Path, v: &Value, key: &str) -> Result<Vec<String>, Error> {
    let mut all = vec![];
    ways(v, vec![], Some(key), &mut all);
    let left = |way: &Way| way.left.map_or(0, |left| left.len() + 1);
    let least = all.iter().map(left).min();
    all.retain(|way| Some(left(way)) == least);
    let file = file.display();
    let [way] = all.as_slice() else {
        let all: Vec<String> = all.iter().map(|way| written(&way.names, true)).collect();
        return Err(invalid(format!(
            "{key:?} can mean {} in {file}: give the one that is meant, with its quotes",
            all.join(" or ")
        )));
    };
    let new = way.left.map_or(Some(vec![]), split).ok_or_else(|| {
        invalid(format!(
            "{key} has a name in quotes that does not end where the name does: in double quotes a backslash is written twice, in single quotes once"
        ))
    })?;
    if new.iter().any(String::is_empty) {
        return Err(invalid(format!(
            "a setting needs a key, and {key:?} has an empty name in it"
        )));
    }
    let holds = way.at.is_null() || way.at.is_object() && codex::date(way.at).is_none();
    if let Some((last, above)) = way.names.split_last()
        && !new.is_empty()
        && !holds
    {
        let whole = [above, &[format!("{last}.{}", new.join("."))]].concat();
        return Err(invalid(format!(
            "{} is a value in {file}, so nothing goes below it: a new name with a dot in it goes in quotes, as in {}",
            written(&way.names, false),
            written(&whole, false)
        )));
    }
    Ok([way.names.as_slice(), &new].concat())
}

/// Names that are in a file one below the other, and what is `left` of the
/// key they were matched with; none when they are all of it.
struct Way<'a> {
    names: Vec<String>,
    left: Option<&'a str>,
    at: &'a Value,
}

/// Adds the way that led to `at`, and every one that goes on from there.
fn ways<'a>(at: &'a Value, names: Vec<String>, left: Option<&'a str>, all: &mut Vec<Way<'a>>) {
    let in_quotes = left.and_then(quoted);
    for (name, below) in at.as_object().into_iter().flatten() {
        let as_is = left
            .and_then(|left| left.strip_prefix(name.as_str()))
            .and_then(after_name);
        let whole = in_quotes.as_ref().filter(|(quoted, _)| quoted == name);
        for rest in as_is.into_iter().chain(whole.map(|(_, rest)| *rest)) {
            let names = [names.as_slice(), std::slice::from_ref(name)].concat();
            ways(below, names, rest, all);
        }
    }
    all.push(Way { names, left, at });
}

/// What is left of a key after a name in it, if the name can end there: all
/// that follows the dot, or none at the key's end.
fn after_name(rest: &str) -> Option<Option<&str>> {
    match rest.strip_prefix('.') {
        None if !rest.is_empty() => None,
        rest => Some(rest),
    }
}

/// The name in quotes that `key` begins with, and what is left after it: in
/// double quotes written as in JSON, in single quotes, TOML's own, as it is.
fn quoted(key: &str) -> Option<(String, Option<&str>)> {
    if let Some(key) = key.strip_prefix('\'') {
        let (name, rest) = key.split_once('\'')?;
        return Some((name.to_owned(), after_name(rest)?));
    }
    if !key.starts_with('"') {
        return None;
    }
    let mut read = serde_json::Deserializer::from_str(key).into_iter::<String>();
    let name = read.next()?.ok()?;
    Some((name, after_name(&key[read.byte_offset()..])?))
}

/// The names in `key`, split at each dot that is not in quotes; none when
/// quotes do not hold a whole name.
fn split(key: &str) -> Option<Vec<String>> {
    let mut names = vec![];
    let mut left = Some(key);
    while let Some(key) = left {
        let (name, rest) = if key.starts_with(['"', '\'']) {
            quoted(key)?
        } else {
            match key.split_once('.') {
                Some((name, rest)) => (name.to_owned(), Some(rest)),
                None => (key.to_owned(), None),
            }
        };
        names.push(name);
        left = rest;
    }
    Some(names)
}

/// `names` as a key: in quotes each one that needs them, or `all`.
fn written(names: &[String], all: bool) -> String {
    let name = |name: &String| match all || name.contains(['.', '"', '\'']) {
        true => json!(name).to_string(),
        false => name.clone(),
    };
    names.iter().map(name).collect::<Vec<_>>().join(".")
}

/// Sets the value at `keys`, making the objects on the way; `null` takes
/// it out, and objects it leaves empty with it.
pub fn set_json(v: &mut Value, keys: &[&str], value: &Value) {
    if !v.is_object() {
        *v = json!({});
    }
    let (last, path) = keys.split_last().expect("a key");
    if value.is_null() {
        fn remove(v: &mut Value, path: &[&str], last: &str) {
            match path.split_first() {
                None => {
                    if let Some(o) = v.as_object_mut() {
                        o.shift_remove(last);
                    }
                }
                Some((first, rest)) => {
                    if let Some(inner) = v.get_mut(*first) {
                        remove(inner, rest, last);
                        if inner.as_object().is_some_and(|o| o.is_empty())
                            && let Some(o) = v.as_object_mut()
                        {
                            o.shift_remove(*first);
                        }
                    }
                }
            }
        }
        remove(v, path, last);
        return;
    }
    let mut at = v;
    for k in path {
        if !at[*k].is_object() {
            at[*k] = json!({});
        }
        at = &mut at[*k];
    }
    at[*last] = value.clone();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hook_goes_in_and_out_leaving_nothing_empty() {
        let mut v = json!({"model": "x"});
        insert(
            &mut v,
            "PreToolUse",
            Some("Bash"),
            json!({"type":"command","command":"a"}),
        );
        insert(
            &mut v,
            "PreToolUse",
            Some("Bash"),
            json!({"type":"command","command":"b"}),
        );
        insert(
            &mut v,
            "PreToolUse",
            None,
            json!({"type":"command","command":"c"}),
        );
        assert_eq!(v["hooks"]["PreToolUse"][0]["hooks"][1]["command"], "b");
        assert_eq!(v["hooks"]["PreToolUse"][1]["hooks"][0]["command"], "c");
        let ran = |run: &str| HookWas {
            run: run.into(),
            matcher: None,
        };
        let at = |group, index| HookAt {
            event: "PreToolUse".into(),
            group,
            index,
            ..HookAt::default()
        };
        assert_eq!(
            take(&mut v, "", &at(0, 0), &ran("b")).unwrap_err().code,
            STALE
        );
        take(&mut v, "", &at(1, 0), &ran("c")).unwrap();
        take(&mut v, "", &at(0, 1), &ran("b")).unwrap();
        let (m, h) = take(&mut v, "", &at(0, 0), &ran("a")).unwrap();
        assert_eq!((m.as_deref(), &h["command"]), (Some("Bash"), &json!("a")));
        assert_eq!(v, json!({"model": "x"}));
    }

    #[test]
    fn settings_are_set_deep_and_taken_out_with_null() {
        let mut v = json!({});
        set_json(&mut v, &["permissions", "deny"], &json!(["Bash"]));
        set_json(&mut v, &["model"], &json!("opus"));
        assert_eq!(
            v,
            json!({"permissions": {"deny": ["Bash"]}, "model": "opus"})
        );
        set_json(&mut v, &["permissions", "deny"], &Value::Null);
        assert_eq!(v, json!({"model": "opus"}));
    }
}
