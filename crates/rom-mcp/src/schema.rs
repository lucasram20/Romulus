//! A bounded JSON Schema subset validator for tool arguments.
//!
//! Romulus tool schemas only use the object/array/scalar keywords below, so the server validates
//! them itself instead of pulling in a general-purpose validator. Anything outside the subset is
//! ignored rather than guessed at, which keeps an unknown keyword from silently widening a
//! schema.

use serde_json::Value;

use crate::error::{McpError, McpResult};
use crate::protocol::McpToolDefinition;

/// Validates `arguments` against a tool's `inputSchema`.
pub(crate) fn validate_arguments(
    definition: &McpToolDefinition,
    arguments: &Value,
) -> McpResult<()> {
    if !arguments.is_object() {
        return Err(McpError::invalid_params(
            &definition.name,
            "arguments must be a JSON object",
        ));
    }
    validate(&definition.input_schema, arguments, "$")
        .map_err(|message| McpError::invalid_params(&definition.name, message))
}

/// Validates one value against one schema, returning the first violation as a path-prefixed line.
pub(crate) fn validate(schema: &Value, value: &Value, path: &str) -> Result<(), String> {
    let Some(schema) = schema.as_object() else {
        return Ok(());
    };

    if let Some(expected) = schema.get("const")
        && expected != value
    {
        return Err(format!("{path} must be {expected}"));
    }

    if let Some(allowed) = schema.get("enum").and_then(Value::as_array)
        && !allowed.iter().any(|candidate| candidate == value)
    {
        let rendered: Vec<String> = allowed.iter().map(Value::to_string).collect();
        return Err(format!("{path} must be one of {}", rendered.join(", ")));
    }

    if let Some(kind) = schema.get("type")
        && !matches_type(kind, value)
    {
        return Err(format!("{path} must be of type {}", render_type(kind)));
    }

    match value {
        Value::Object(fields) => validate_object(schema, fields, path),
        Value::Array(items) => validate_array(schema, items, path),
        Value::String(text) => validate_string(schema, text, path),
        Value::Number(number) => validate_number(schema, number, path),
        _ => Ok(()),
    }
}

/// Object keywords: required members, declared members, and `additionalProperties: false`.
fn validate_object(
    schema: &serde_json::Map<String, Value>,
    fields: &serde_json::Map<String, Value>,
    path: &str,
) -> Result<(), String> {
    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        for name in required {
            let Some(name) = name.as_str() else {
                return Err(format!("{path} declares a non-string required member"));
            };
            if !fields.contains_key(name) {
                return Err(format!("{path} is missing required member `{name}`"));
            }
        }
    }

    let properties = schema.get("properties").and_then(Value::as_object);
    if let Some(properties) = properties {
        for (name, member_schema) in properties {
            if let Some(member) = fields.get(name) {
                validate(member_schema, member, &format!("{path}.{name}"))?;
            }
        }
    }

    if schema.get("additionalProperties") == Some(&Value::Bool(false)) {
        for name in fields.keys() {
            let declared = properties.is_some_and(|properties| properties.contains_key(name));
            if !declared {
                return Err(format!("{path} does not accept the member `{name}`"));
            }
        }
    }

    Ok(())
}

/// Array keywords: length bounds and per-item schemas.
fn validate_array(
    schema: &serde_json::Map<String, Value>,
    items: &[Value],
    path: &str,
) -> Result<(), String> {
    let length = items.len() as u64;
    if let Some(minimum) = schema.get("minItems").and_then(Value::as_u64)
        && length < minimum
    {
        return Err(format!("{path} must hold at least {minimum} item(s)"));
    }
    if let Some(maximum) = schema.get("maxItems").and_then(Value::as_u64)
        && length > maximum
    {
        return Err(format!("{path} must hold at most {maximum} item(s)"));
    }
    if let Some(item_schema) = schema.get("items") {
        for (index, item) in items.iter().enumerate() {
            validate(item_schema, item, &format!("{path}[{index}]"))?;
        }
    }
    Ok(())
}

/// String keywords: length bounds and the `pattern`-free rest.
fn validate_string(
    schema: &serde_json::Map<String, Value>,
    text: &str,
    path: &str,
) -> Result<(), String> {
    let length = text.chars().count() as u64;
    if let Some(minimum) = schema.get("minLength").and_then(Value::as_u64)
        && length < minimum
    {
        return Err(format!("{path} must be at least {minimum} character(s)"));
    }
    if let Some(maximum) = schema.get("maxLength").and_then(Value::as_u64)
        && length > maximum
    {
        return Err(format!("{path} must be at most {maximum} character(s)"));
    }
    Ok(())
}

/// Numeric keywords: inclusive `minimum` and `maximum`.
fn validate_number(
    schema: &serde_json::Map<String, Value>,
    number: &serde_json::Number,
    path: &str,
) -> Result<(), String> {
    let Some(value) = number.as_f64() else {
        return Ok(());
    };
    if let Some(minimum) = schema.get("minimum").and_then(Value::as_f64)
        && value < minimum
    {
        return Err(format!("{path} must be at least {minimum}"));
    }
    if let Some(maximum) = schema.get("maximum").and_then(Value::as_f64)
        && value > maximum
    {
        return Err(format!("{path} must be at most {maximum}"));
    }
    Ok(())
}

/// Whether `value` satisfies the `type` keyword, which may name one type or a list of them.
fn matches_type(kind: &Value, value: &Value) -> bool {
    match kind {
        Value::String(name) => matches_single_type(name, value),
        Value::Array(names) => names
            .iter()
            .filter_map(Value::as_str)
            .any(|name| matches_single_type(name, value)),
        _ => true,
    }
}

/// Whether `value` satisfies one JSON Schema type name.
fn matches_single_type(name: &str, value: &Value) -> bool {
    match name {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => match value {
            Value::Number(number) => {
                number.is_i64() || number.is_u64() || number.as_f64().is_some_and(is_whole)
            }
            _ => false,
        },
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        _ => true,
    }
}

/// Whether a float has no fractional part, so `3.0` counts as an integer.
fn is_whole(number: f64) -> bool {
    number.is_finite() && number.fract() == 0.0
}

/// Renders the `type` keyword for an error message.
fn render_type(kind: &Value) -> String {
    match kind {
        Value::String(name) => name.clone(),
        Value::Array(names) => names
            .iter()
            .map(|name| {
                name.as_str()
                    .map_or_else(|| name.to_string(), str::to_owned)
            })
            .collect::<Vec<String>>()
            .join(" or "),
        other => other.to_string(),
    }
}
