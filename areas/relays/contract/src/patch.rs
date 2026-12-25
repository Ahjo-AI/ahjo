//! The operations of one relay edit, read with each one's place in the list.
use crate::RelayChange;
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::sync::OnceLock;

/// The operations of one edit, applied in order and saved as one revision.
/// An operation that does not read is refused with its index.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Changes(pub Vec<RelayChange>);

impl<'de> Deserialize<'de> for Changes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::{DeserializeSeed, Error, SeqAccess, Visitor};
        struct At(usize);
        impl<'de> DeserializeSeed<'de> for At {
            type Value = RelayChange;
            fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<RelayChange, D::Error> {
                RelayChange::deserialize(d).map_err(|error| {
                    D::Error::custom(format!("change at index {}: {error}", self.0))
                })
            }
        }
        struct List;
        impl<'de> Visitor<'de> for List {
            type Value = Changes;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a list of relay operations")
            }
            fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Changes, S::Error> {
                let mut changes = Vec::new();
                while let Some(change) = seq.next_element_seed(At(changes.len()))? {
                    changes.push(change);
                }
                if changes.is_empty() {
                    return Err(S::Error::custom(
                        "changes must contain at least one operation",
                    ));
                }
                Ok(Changes(changes))
            }
        }
        deserializer.deserialize_seq(List)
    }
}

impl JsonSchema for Changes {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "RelayChanges".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let mut operation = generator.subschema_for::<RelayChange>();
        // Every operation is an object naming itself, `{"title":"New"}`
        // as much as `{"create_step":{...}}`: the command line reads each
        // --changes as JSON by this.
        operation.insert("type".into(), "object".into());
        schemars::json_schema!({
            "type": "array",
            "minItems": 1,
            "description": "The operations, in order, each an object naming one, such as {\"title\":\"New\"}.",
            // The items say all this to whoever reads the schema.
            "x-ahjo-cli-help": format!(
                "Give --changes once for each, or once with a JSON list. Operations and fields: {}.",
                operation_help()
            ),
            "items": operation,
        })
    }
}

/// Every operation with its fields, one line, for the command's help.
fn operation_help() -> String {
    operations()
        .iter()
        .map(|operation| {
            if operation.fields.is_empty() {
                format!("{} <string>", operation.name)
            } else {
                format!("{} {{{}}}", operation.name, operation.field_help)
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

struct Operation {
    name: &'static str,
    fields: Vec<&'static str>,
    field_help: String,
}

fn operations() -> &'static [Operation] {
    static SCHEMA: OnceLock<Value> = OnceLock::new();
    static HELP: OnceLock<Vec<Operation>> = OnceLock::new();
    HELP.get_or_init(|| {
        let root = SCHEMA.get_or_init(|| schemars::schema_for!(RelayChange).to_value());
        root["oneOf"]
            .as_array()
            .expect("externally tagged enum schema")
            .iter()
            .map(|variant| {
                let (name, schema) = variant["properties"]
                    .as_object()
                    .expect("operation tag")
                    .iter()
                    .next()
                    .expect("single operation tag");
                let mut fields = Vec::new();
                schema_fields(root, schema, &mut fields);
                let field_help = fields
                    .iter()
                    .map(|(field, schema)| field_help(root, field, schema))
                    .collect::<Vec<_>>()
                    .join(", ");
                Operation {
                    name,
                    fields: fields.into_iter().map(|(field, _)| field).collect(),
                    field_help,
                }
            })
            .collect()
    })
}

fn referenced<'a>(root: &'a Value, schema: &'a Value) -> &'a Value {
    match schema["$ref"].as_str() {
        Some(reference) => root
            .pointer(reference.strip_prefix('#').expect("local schema reference"))
            .expect("operation schema exists"),
        None => schema,
    }
}

fn schema_fields<'a>(root: &'a Value, schema: &'a Value, fields: &mut Vec<(&'a str, &'a Value)>) {
    let schema = referenced(root, schema);
    if let Some(properties) = schema["properties"].as_object() {
        for (field, schema) in properties {
            if !fields.iter().any(|(name, _)| name == field) {
                fields.push((field, schema));
            }
        }
    }
    for keyword in ["allOf", "oneOf", "anyOf"] {
        if let Some(parts) = schema[keyword].as_array() {
            for part in parts {
                schema_fields(root, part, fields);
            }
        }
    }
}

fn field_help(root: &Value, field: &str, schema: &Value) -> String {
    let schema = referenced(root, schema);
    if schema.get("items").is_some() {
        return format!("{field}[]");
    }
    let mut fields = Vec::new();
    schema_fields(root, schema, &mut fields);
    if fields.is_empty() {
        return field.to_owned();
    }
    let fields = fields
        .iter()
        .map(|(name, schema)| field_help(root, name, schema))
        .collect::<Vec<_>>()
        .join(", ");
    format!("{field}{{{fields}}}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn decode(change: serde_json::Value) -> Result<RelayChange, String> {
        serde_json::from_value::<Changes>(json!([change]))
            .map(|mut changes| changes.0.remove(0))
            .map_err(|error| error.to_string())
    }

    #[test]
    fn an_operation_that_does_not_read_is_named_by_its_index() {
        let error = serde_json::from_value::<Changes>(json!([
            {"title": "New"},
            {"create_end": {"unexpected": null}},
        ]))
        .unwrap_err()
        .to_string();
        assert!(
            error.starts_with("change at index 1: unknown field `unexpected`, expected one of"),
            "{error}"
        );
        let error = decode(json!({"add_step": {}})).unwrap_err();
        assert!(error.contains("unknown variant `add_step`"), "{error}");
        assert!(error.contains("`create_step`"), "{error}");
        assert!(serde_json::from_value::<Changes>(json!([])).is_err());
    }

    #[test]
    fn an_object_naming_two_operations_is_refused() {
        assert!(decode(json!({"title": "a", "prefix": "b"})).is_err());
        assert!(serde_json::from_str::<Changes>(r#"[{"title":"one","title":"two"}]"#).is_err());
    }

    #[test]
    fn every_operation_rejects_unknown_fields_even_if_null() {
        assert!(operations().len() > 20);
        for operation in operations() {
            let op = operation.name;
            if op == "restore_card" {
                // It wants its card before anything else: the test of
                // its stored shape gives it one and an unknown field.
                continue;
            }
            let error = decode(json!({op: {"unexpected": null}})).unwrap_err();
            // One that takes text is refused an object; the rest name
            // the field they do not take.
            let refused = if operation.fields.is_empty() {
                "invalid type: map, expected a string"
            } else {
                "unknown field `unexpected`, expected"
            };
            assert!(error.contains(refused), "{op}: {error}");
        }
    }

    #[test]
    fn fields_from_other_operations_are_rejected() {
        let error = decode(json!({"staff_seat": {"device": "local"}})).unwrap_err();
        assert!(
            error.contains("unknown field `device`, expected one of `step_id`, `seat_id`"),
            "{error}"
        );
    }

    #[test]
    fn malformed_operation_fields_are_not_silently_dropped() {
        assert!(decode(json!({"create_end":{"outcome":42}})).is_err());
        assert!(decode(json!({"create_step":{"x":"100"}})).is_err());
        assert!(decode(json!({"create_wire":{"join_if_occupied":"yes"}})).is_err());
    }
    #[test]
    /// Nobody can put the user on a gate, so a gate made without kinds is
    /// a judge, where it used to be the user's.
    fn gate_without_kinds_defaults_to_judge() {
        for body in [
            json!({"create_gate":{"title":"Signoff"}}),
            json!({"create_gate":{"kinds":null}}),
            json!({"create_gate":{"kinds":[]}}),
        ] {
            let RelayChange::CreateGate { kinds, .. } = decode(body).unwrap() else {
                panic!("expected gate")
            };
            assert_eq!(kinds, [crate::GateKind::Judge]);
        }
    }
    #[test]
    fn restore_step_reads_the_stored_shape() {
        let body = json!({"restore_card":{"gate":null,"step":{"id":"f","formation":"solo","title":"Work","input":[{"id":"in","label":"Input"}],"output":[],"seat":[{"id":"s","label":"Agent","lead":false}]}}});
        let RelayChange::RestoreCard {
            card: crate::RestoredCard::Step(step),
            ..
        } = decode(body.clone()).unwrap()
        else {
            panic!("expected a step restore")
        };
        assert_eq!(step.inputs[0].id, "in");
        assert_eq!(step.seats[0].id, "s");
        let mut unexpected = body.clone();
        unexpected["restore_card"]["unexpected"] = json!(null);
        let error = decode(unexpected).unwrap_err();
        assert!(error.contains("unknown field `unexpected`"), "{error}");
        let mut invalid = body;
        invalid["restore_card"]["gate"] = json!({"id":"g"});
        assert!(decode(invalid).is_err());
    }
}
