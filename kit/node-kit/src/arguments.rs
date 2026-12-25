//! A command's arguments, read as its type. A field that nothing takes is
//! refused at any depth, told by its whole path and with the fields accepted
//! there.

use ahjo_core::Error;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// Why arguments were not read.
enum Unread {
    /// Fields that nothing takes, each by its path.
    Unknown(Vec<Stray>),
    Other(String),
}

struct Stray {
    path: Vec<String>,
    /// The fields taken beside it, where its type said them.
    accepted: Option<Vec<String>>,
}

/// `args` as an `Input` with no field left over, at any depth. (serde
/// buffers a flattened or untagged type, and hides what is left over inside
/// one.) `schema` says what an `Input` takes.
fn read_whole<Input: DeserializeOwned>(args: &Value, schema: &Value) -> Result<Input, Unread> {
    let mut unknown = Vec::new();
    let mut track = serde_path_to_error::Track::new();
    let tracked = serde_path_to_error::Deserializer::new(args, &mut track);
    let read = serde_ignored::deserialize(tracked, |path| {
        let mut steps = Vec::new();
        told(&path, &mut steps);
        unknown.push(Stray {
            path: reach(args, &steps).0,
            accepted: None,
        });
    });
    match read {
        Err(error) => {
            let error = error.to_string();
            let reached: Vec<String> = (track.path().iter())
                .filter_map(|step| match step {
                    serde_path_to_error::Segment::Seq { index } => Some(index.to_string()),
                    serde_path_to_error::Segment::Map { key } => Some(key.clone()),
                    serde_path_to_error::Segment::Enum { variant } => Some(variant.clone()),
                    serde_path_to_error::Segment::Unknown => None,
                })
                .collect();
            Err(match refused_field(&error, args, &reached, schema) {
                Some(stray) => Unread::Unknown(vec![stray]),
                None => Unread::Other(error),
            })
        }
        Ok(_) if !unknown.is_empty() => Err(Unread::Unknown(unknown)),
        Ok(input) => Ok(input),
    }
}

/// The field a type that takes no other refused with `error`, which names it
/// and those it takes but not where it is: as far as it was read, `reached`
/// says that. None where more than one place could be it.
fn refused_field(error: &str, args: &Value, reached: &[String], schema: &Value) -> Option<Stray> {
    let (_, told) = error.split_once("unknown field `")?;
    let (name, rest) = told.split_once('`')?;
    let accepted = match rest.strip_prefix(", expected ") {
        // Every other one is between two backticks.
        Some(names) => names.split('`').skip(1).step_by(2).collect(),
        None if rest.contains("there are no fields") => Vec::new(),
        None => return None,
    };
    let mut reached = reached.to_vec();
    // The path may end with the field itself.
    if reached.last().is_some_and(|last| last == name) {
        reached.pop();
    }
    let (mut path, at) = reach(args, &reached);
    // What was buffered is told as one place: the field is further in, and
    // others may have one of that name that they take.
    let mut places = Vec::new();
    holders(at, name, &mut path, &mut places);
    places.retain(|place| !takes(schema, place, name));
    let mut path = match <[_; 1]>::try_from(places) {
        Ok([only]) => only,
        Err(_) => return None,
    };
    path.push(name.to_owned());
    Some(Stray {
        path,
        accepted: Some(accepted.into_iter().map(str::to_owned).collect()),
    })
}

/// The steps of what serde_ignored tells as a path.
fn told(path: &serde_ignored::Path<'_>, steps: &mut Vec<String>) {
    use serde_ignored::Path;
    match path {
        Path::Root => {}
        Path::Seq { parent, index } => {
            told(parent, steps);
            steps.push(index.to_string());
        }
        Path::Map { parent, key } => {
            told(parent, steps);
            steps.push(key.clone());
        }
        Path::Some { parent }
        | Path::NewtypeStruct { parent }
        | Path::NewtypeVariant { parent } => told(parent, steps),
    }
}

/// Follows `steps` into `args` as far as they lead: the path to there, and
/// what is there. An enum's variant, which serde_ignored leaves out, is the
/// one field of its object.
fn reach<'a>(args: &'a Value, steps: &[String]) -> (Vec<String>, &'a Value) {
    let (mut path, mut at) = (Vec::new(), args);
    for step in steps {
        let mut variants = Vec::new();
        let mut from = at;
        let inner = loop {
            if let Some(inner) = step_into(from, step) {
                break inner;
            }
            match from
                .as_object()
                .map(|fields| (fields.len(), fields.iter().next()))
            {
                Some((1, Some((variant, inner)))) => {
                    variants.push(variant.clone());
                    from = inner;
                }
                _ => return (path, at),
            }
        };
        path.append(&mut variants);
        path.push(step.clone());
        at = inner;
    }
    (path, at)
}

fn step_into<'a>(value: &'a Value, step: &str) -> Option<&'a Value> {
    match value {
        Value::Object(fields) => fields.get(step),
        Value::Array(items) => items.get(step.parse::<usize>().ok()?),
        _ => None,
    }
}

/// Adds to `places` every object with a field `name`: `value`, which is at
/// `at`, and those in it, at any depth.
fn holders(value: &Value, name: &str, at: &mut Vec<String>, places: &mut Vec<Vec<String>>) {
    let inner: Vec<(String, &Value)> = match value {
        Value::Object(fields) => {
            if fields.contains_key(name) {
                places.push(at.clone());
            }
            fields.iter().map(|(key, of)| (key.clone(), of)).collect()
        }
        Value::Array(items) => (items.iter().enumerate())
            .map(|(index, of)| (index.to_string(), of))
            .collect(),
        _ => return,
    };
    for (key, of) in inner {
        at.push(key);
        holders(of, name, at, places);
        at.pop();
    }
}

/// What `schema` says of the value at `path`: each of its forms where it has
/// several, and none where it says nothing.
fn parts_at<'a>(schema: &'a Value, path: &[String]) -> Vec<&'a Value> {
    let mut parts = forms(schema, schema);
    for step in path {
        let inner = parts.iter().filter_map(|part| {
            (part["properties"].get(step))
                .or_else(|| part.get("additionalProperties").filter(|of| of.is_object()))
                .or_else(|| part.get("items"))
        });
        parts = inner.flat_map(|part| forms(schema, part)).collect();
    }
    parts
}

/// Whether an object at `path` may have a field `name`, as `schema` says; it
/// may where the schema says nothing of its fields.
fn takes(schema: &Value, path: &[String], name: &str) -> bool {
    let parts = parts_at(schema, path);
    let is_free = |part: &&Value| match part.get("additionalProperties") {
        Some(more) => *more != Value::Bool(false),
        None => false,
    };
    let says_fields = |part: &&Value| {
        part.get("properties")
            .or(part.get("additionalProperties"))
            .is_some()
    };
    !parts.iter().any(says_fields)
        || parts.iter().any(is_free)
        || parts
            .iter()
            .any(|part| part["properties"].get(name).is_some())
}

/// The fields an object at `path` takes, as `schema` says: of each of its
/// forms where it has several.
fn fields_at(schema: &Value, path: &[String]) -> Vec<String> {
    let mut fields = Vec::new();
    for part in parts_at(schema, path) {
        for name in part["properties"].as_object().into_iter().flatten() {
            if !fields.contains(name.0) {
                fields.push(name.0.clone());
            }
        }
    }
    fields
}

/// `part` of `whole`, and all it may be instead or is too.
fn forms<'a>(whole: &'a Value, part: &'a Value) -> Vec<&'a Value> {
    let mut all = vec![part];
    let named = part["$ref"].as_str().and_then(|at| at.strip_prefix('#'));
    if let Some(named) = named.and_then(|at| whole.pointer(at)) {
        all.extend(forms(whole, named));
    }
    for key in ["anyOf", "oneOf", "allOf"] {
        for form in part[key].as_array().into_iter().flatten() {
            all.extend(forms(whole, form));
        }
    }
    all
}

fn invalid(why: String) -> Error {
    Error::new("invalid_argument", why)
}

fn listed(fields: &[String]) -> String {
    match fields {
        [] => "none".to_owned(),
        fields => fields.join(", "),
    }
}

/// Whether `args` read as an `Input` with no field left over, at any depth.
pub(crate) fn understood<Input: DeserializeOwned>(
    args: &Value,
    schema: &Value,
) -> Result<(), Error> {
    read_whole::<Input>(args, schema)
        .map(drop)
        .map_err(|unread| {
            invalid(match unread {
                Unread::Other(error) => error,
                Unread::Unknown(strays) => {
                    let paths: Vec<_> = strays.iter().map(|stray| stray.path.join(".")).collect();
                    format!("unknown arguments: {}", paths.join(", "))
                }
            })
        })
}

/// Check the keys before deserializing so an unknown key is always named,
/// even when a required argument is missing too. One left over further in,
/// as in a list of edits, is refused as well.
pub(crate) fn typed_arguments<Input: DeserializeOwned>(
    args: Value,
    schema: &Value,
) -> Result<Input, Error> {
    let fields = fields_at(schema, &[]);
    let accepted = || format!("accepted fields: {}", listed(&fields));
    let object = args
        .as_object()
        .ok_or_else(|| invalid(format!("arguments must be an object; {}", accepted())))?;
    let unknown: Vec<_> = object
        .keys()
        .filter(|key| !fields.contains(key))
        .cloned()
        .collect();
    if !unknown.is_empty() {
        let unknown = unknown.join(", ");
        return Err(invalid(format!(
            "unknown arguments: {unknown}; {}",
            accepted()
        )));
    }
    read_whole(&args, schema).map_err(|unread| match unread {
        Unread::Other(error) => invalid(format!("{error}; {}", accepted())),
        Unread::Unknown(strays) => invalid(refusal(&strays, schema)),
    })
}

/// Names each of `strays`, and what is accepted at each of their places.
fn refusal(strays: &[Stray], schema: &Value) -> String {
    let paths: Vec<_> = strays.iter().map(|stray| stray.path.join(".")).collect();
    let mut said = format!("unknown arguments: {}", paths.join(", "));
    let mut places = Vec::new();
    for stray in strays {
        let place = &stray.path[..stray.path.len().saturating_sub(1)];
        if places.contains(&place) {
            continue;
        }
        places.push(place);
        let fields = (stray.accepted.clone()).unwrap_or_else(|| fields_at(schema, place));
        let within = match place {
            [] => String::new(),
            place => format!(" in {}", place.join(".")),
        };
        said.push_str(&format!("; accepted fields{within}: {}", listed(&fields)));
    }
    said
}

#[cfg(test)]
mod tests {
    use super::*;
    use schemars::{JsonSchema, generate::SchemaSettings};
    use serde::Deserialize;
    use serde_json::json;
    use std::collections::BTreeMap;

    #[derive(Debug, Deserialize, JsonSchema)]
    #[allow(dead_code)]
    struct Post {
        title: String,
        #[serde(default)]
        marks: Vec<Mark>,
        only: Option<Closed>,
        #[serde(default)]
        by_name: BTreeMap<String, Closed>,
        change: Option<Change>,
        tree: Option<Tree>,
        tagged: Option<Tagged>,
    }

    #[derive(Debug, Deserialize, JsonSchema)]
    #[allow(dead_code)]
    struct Mark {
        id: String,
        within: Option<Closed>,
    }

    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct Closed {
        x: u32,
        #[serde(default)]
        y: u32,
    }

    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(rename_all = "snake_case")]
    #[allow(dead_code)]
    enum Change {
        Move(Closed),
        Name { to: String },
    }

    #[derive(Debug, Deserialize, JsonSchema)]
    #[allow(dead_code)]
    struct Tree {
        leaf: u32,
        inner: Option<Box<Tree>>,
    }

    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct Holder {
        label: String,
        spot: Closed,
    }

    /// serde reads all of it before it knows which it is.
    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    #[allow(dead_code)]
    enum Tagged {
        Spot { at: Closed },
        Pair { one: Closed, two: Closed },
        Nest { x: u32, inside: Vec<Holder> },
    }

    fn refused(args: Value) -> String {
        let settings = SchemaSettings::draft2020_12().with(|settings| {
            settings.inline_subschemas = true;
        });
        let schema = settings.into_generator().into_root_schema_for::<Post>();
        let error = typed_arguments::<Post>(args, &schema.into()).unwrap_err();
        assert_eq!(error.code, "invalid_argument");
        error.message
    }

    #[test]
    fn an_unknown_field_is_told_by_its_path_with_what_is_accepted_there() {
        let all = "title, marks, only, by_name, change, tree, tagged";
        for (args, said) in [
            (
                json!({"stray": 1}),
                format!("stray; accepted fields: {all}"),
            ),
            // Of a type that takes any field, and of one that takes no other.
            (
                json!({"title": "a", "marks": [{"id": "1"}, {"id": "2", "stray": 1}]}),
                "marks.1.stray; accepted fields in marks.1: id, within".into(),
            ),
            (
                json!({"title": "a", "only": {"x": 1, "stray": 1}}),
                "only.stray; accepted fields in only: x, y".into(),
            ),
            (
                json!({"title": "a", "marks": [{"id": "1", "within": {"stray": 1, "x": 1}}]}),
                "marks.0.within.stray; accepted fields in marks.0.within: x, y".into(),
            ),
            (
                json!({"title": "a", "by_name": {"oak": {"x": 1, "stray": 1}}}),
                "by_name.oak.stray; accepted fields in by_name.oak: x, y".into(),
            ),
            (
                json!({"title": "a", "change": {"move": {"x": 1, "stray": 1}}}),
                "change.move.stray; accepted fields in change.move: x, y".into(),
            ),
            (
                json!({"title": "a", "change": {"name": {"to": "b", "stray": 1}}}),
                "change.name.stray; accepted fields in change.name: to".into(),
            ),
            (
                json!({"title": "a", "tree": {"leaf": 1, "inner": {"leaf": 2, "inner": {"leaf": 3, "stray": 1}}}}),
                "tree.inner.inner.stray; accepted fields in tree.inner.inner: leaf, inner".into(),
            ),
            (
                json!({"title": "a", "tagged": {"kind": "spot", "at": {"x": 1, "stray": 1}}}),
                "tagged.at.stray; accepted fields in tagged.at: x, y".into(),
            ),
            // Others have a field of that name and take it: one that holds
            // the stray one, and one in what does.
            (
                json!({"title": "a", "tagged": {"kind": "nest", "x": 1, "inside": [
                    {"label": "b", "spot": {"x": 1}}, {"label": "c", "x": 1, "spot": {"x": 1}}]}}),
                "tagged.inside.1.x; accepted fields in tagged.inside.1: label, spot".into(),
            ),
            (
                json!({"title": "a", "tagged": {"kind": "nest", "x": 1, "inside": [
                    {"label": "b", "spot": {"x": 1, "label": 1}}]}}),
                "tagged.inside.0.spot.label; accepted fields in tagged.inside.0.spot: x, y".into(),
            ),
            // Two places at once.
            (
                json!({"title": "a", "marks": [{"id": "1", "stray": 1}], "tree": {"leaf": 1, "odd": 1}}),
                "marks.0.stray, tree.odd; accepted fields in marks.0: id, within; \
                 accepted fields in tree: leaf, inner"
                    .into(),
            ),
        ] {
            assert_eq!(refused(args), format!("unknown arguments: {said}"));
        }
        // Either could be the one that was refused, so no place is told.
        let either = json!({"title": "a", "tagged": {"kind": "pair",
            "one": {"x": 1, "stray": 1}, "two": {"x": 1, "stray": 1}}});
        let said = "unknown field `stray`, expected `x` or `y`";
        assert_eq!(refused(either), format!("{said}; accepted fields: {all}"));
        // Another mistake is told as serde tells it.
        let missing = refused(json!({"marks": []}));
        let said = format!("missing field `title`; accepted fields: {all}");
        assert_eq!(missing, said);
    }
}
