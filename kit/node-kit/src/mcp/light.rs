//! A tool's input schema as a chat is given it. A model reads every schema
//! of its tool list, so what a derived schema repeats or says for the
//! command line's sake is left out. The tool goes on taking all it took: a
//! null for a field that may be left out too, which the schema no longer
//! offers.

use serde_json::Value;

/// Takes out of `schema`, a tool's: its own title and description, which
/// the tool has beside it; and everywhere in it the titles, the marks for
/// the command line, a null where a field may be left out, a default of
/// null or false, and the bounds that only say how a number is stored. A bound
/// of the tool's own stays, and so does a least of 0, which a model could
/// otherwise go below.
pub(super) fn lighten(schema: &mut Value) {
    if let Some(fields) = schema.as_object_mut() {
        fields.shift_remove("$schema");
        fields.shift_remove("description");
    }
    part(schema, true);
}

/// `schema` is a part of one: a field's, which may be left out unless it is
/// `required`.
fn part(schema: &mut Value, required: bool) {
    let Some(fields) = schema.as_object_mut() else {
        return;
    };
    fields.retain(|key, value| {
        !(key.starts_with("x-ahjo-cli")
            || key == "title" && value.is_string()
            || key == "default" && (value.is_null() || *value == false))
    });
    if let Some(Value::String(said)) = fields.get_mut("description") {
        *said = said.replace('\n', " ");
    }
    let format = fields.get("format").and_then(Value::as_str);
    if let Some((least, most)) = format.and_then(stored) {
        fields.shift_remove("format");
        for (key, bound) in [("minimum", least), ("maximum", most)] {
            if bound.is_some() && fields.get(key).and_then(Value::as_f64) == bound {
                fields.shift_remove(key);
            }
        }
    }
    if !required {
        without_null(fields);
    }
    let needed: Vec<String> = (fields.get("required").and_then(Value::as_array))
        .map(|names| names.iter().filter_map(Value::as_str))
        .map(|names| names.map(str::to_owned).collect())
        .unwrap_or_default();
    if needed.is_empty() {
        fields.shift_remove("required");
    }
    if let Some(Value::Object(properties)) = fields.get_mut("properties") {
        for (name, field) in properties {
            part(field, needed.contains(name));
        }
    }
    for key in ["$defs", "definitions"] {
        if let Some(Value::Object(defined)) = fields.get_mut(key) {
            defined.values_mut().for_each(|one| part(one, true));
        }
    }
    for key in ["items", "additionalProperties"] {
        if let Some(inner) = fields.get_mut(key) {
            part(inner, true);
        }
    }
    for key in ["anyOf", "oneOf", "allOf"] {
        if let Some(Value::Array(some)) = fields.get_mut(key) {
            some.iter_mut().for_each(|one| part(one, true));
        }
    }
}

/// The least and the most a whole number stored as `format` can be, as a
/// derived schema says them: only for the small ones, and not the 0 of one
/// without a sign. None for any other format.
fn stored(format: &str) -> Option<(Option<f64>, Option<f64>)> {
    let (signed, bits) = match format.strip_prefix("uint") {
        Some(bits) => (false, bits),
        None => (true, format.strip_prefix("int")?),
    };
    let bits = match bits {
        "" => None,
        bits => Some(bits.parse::<i32>().ok()?),
    };
    let small = bits.filter(|bits| *bits <= 32);
    Some(match signed {
        false => (None, small.map(|bits| 2f64.powi(bits) - 1.0)),
        true => (
            small.map(|bits| -(2f64.powi(bits - 1))),
            small.map(|bits| 2f64.powi(bits - 1) - 1.0),
        ),
    })
}

/// Takes the null out of what a field that may be left out can be.
fn without_null(fields: &mut serde_json::Map<String, Value>) {
    if let Some(Value::Array(types)) = fields.get_mut("type") {
        types.retain(|one| one != "null");
        if let [only] = types.as_slice() {
            let only = only.clone();
            fields.insert("type".into(), only);
        }
    }
    if let Some(Value::Array(choices)) = fields.get_mut("enum") {
        choices.retain(|one| !one.is_null());
    }
    if let Some(Value::Array(some)) = fields.get_mut("anyOf") {
        some.retain(|one| one["type"] != "null");
        if let [Value::Object(only)] = some.as_slice() {
            let only = only.clone();
            fields.shift_remove("anyOf");
            for (key, value) in only {
                fields.entry(key).or_insert(value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_schema_loses_what_says_nothing_and_keeps_what_it_takes() {
        let mut schema = json!({
            "$schema": "x", "title": "Lamp", "description": "Light a lamp.",
            "type": "object", "additionalProperties": false,
            "properties": {
                // A field may be called title, or description.
                "title": { "type": "string", "description": "Its\nname.",
                           "x-ahjo-cli-positional": true },
                "description": { "type": ["string", "null"], "default": null },
                "bright": { "type": "boolean", "default": false },
                "warm": { "type": "boolean", "default": true },
                "watts": { "type": ["integer", "null"], "format": "uint16",
                           "minimum": 1, "maximum": 65535 },
                "hours": { "type": "integer", "format": "uint", "minimum": 0 },
                "lamps": { "type": "integer", "format": "uint32", "minimum": 0, "maximum": 200 },
                "step": { "type": "integer", "format": "int32", "minimum": 0 },
                "share": { "type": "number", "format": "double", "minimum": 0, "maximum": 1 },
                "kind": { "anyOf": [{ "$ref": "#/$defs/Kind" }, { "type": "null" }],
                          "description": "Which." },
                "until": { "type": ["string", "null"] },
            },
            "required": ["title", "until"],
            "$defs": { "Kind": { "title": "Kind", "type": "string", "enum": ["oil", "led"] } },
        });
        lighten(&mut schema);
        assert_eq!(
            schema,
            json!({
                "type": "object", "additionalProperties": false,
                "properties": {
                    "title": { "type": "string", "description": "Its name." },
                    "description": { "type": "string" },
                    "bright": { "type": "boolean" },
                    "warm": { "type": "boolean", "default": true },
                    "watts": { "type": "integer", "minimum": 1 },
                    "hours": { "type": "integer", "minimum": 0 },
                    // Its own bounds, not its storage's.
                    "lamps": { "type": "integer", "minimum": 0, "maximum": 200 },
                    "step": { "type": "integer", "minimum": 0 },
                    "share": { "type": "number", "format": "double", "minimum": 0, "maximum": 1 },
                    "kind": { "$ref": "#/$defs/Kind", "description": "Which." },
                    // It must be given, and may be null.
                    "until": { "type": ["string", "null"] },
                },
                "required": ["title", "until"],
                "$defs": { "Kind": { "type": "string", "enum": ["oil", "led"] } },
            })
        );
        let mut odd = json!("x");
        lighten(&mut odd);
        assert_eq!(odd, "x");
    }
}
