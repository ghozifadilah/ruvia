//! Bounded JSON Schema validator for Ruvia Flow response assertions.
//!
//! Supported subset: JSON Schema Draft 2020-12 / Draft-07 core validation keywords:
//! - `type` (`object`, `array`, `string`, `number`, `integer`, `boolean`, `null`, or union array)
//! - `required`, `properties`, `additionalProperties`
//! - `items`, `minItems`, `maxItems`, `uniqueItems`
//! - `enum`, `const`
//! - `minimum`, `maximum`, `exclusiveMinimum`, `exclusiveMaximum`, `multipleOf`
//! - `minLength`, `maxLength`, `pattern`
//! - `allOf`, `anyOf`, `oneOf`
//!
//! Strict typing: never silently coerces types (e.g. `"1"` is not integer, `1.5` is not integer).

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const SUPPORTED_SCHEMA_DRAFT: &str = "JSON Schema Draft 2020-12 / Draft-07 core subset";
pub const MAX_SCHEMA_BYTES: usize = 256 * 1024;
const MAX_DEPTH: usize = 32;
const MAX_ERRORS: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaValidationError {
    pub path: String,
    pub expected: String,
    pub actual: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchemaValidationOutcome {
    Valid,
    Mismatch(Vec<SchemaValidationError>),
    InvalidSchema(String),
}

/// Validate a JSON Schema document itself (size, syntax, and structural sanity).
pub fn parse_and_validate_schema(schema_json: &str) -> Result<Value, String> {
    if schema_json.trim().is_empty() {
        return Err("JSON Schema cannot be empty.".to_string());
    }
    if schema_json.len() > MAX_SCHEMA_BYTES {
        return Err(format!(
            "JSON Schema exceeds maximum allowed size ({MAX_SCHEMA_BYTES} bytes)."
        ));
    }
    let schema: Value =
        serde_json::from_str(schema_json).map_err(|e| format!("Invalid JSON in schema: {e}"))?;
    validate_schema_node(&schema, "$", 0)?;
    Ok(schema)
}

fn validate_schema_node(node: &Value, path: &str, depth: usize) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err(format!(
            "Schema nesting exceeds maximum depth ({MAX_DEPTH}) at {path}."
        ));
    }
    match node {
        Value::Bool(_) => Ok(()),
        Value::Object(map) => {
            if let Some(t) = map.get("type") {
                match t {
                    Value::String(s) => check_type_keyword(s, path)?,
                    Value::Array(arr) if !arr.is_empty() => {
                        for item in arr {
                            let s = item.as_str().ok_or_else(|| {
                                format!("Schema 'type' array must contain strings at {path}.")
                            })?;
                            check_type_keyword(s, path)?;
                        }
                    }
                    _ => {
                        return Err(format!(
                            "Schema 'type' must be a type string or non-empty array at {path}."
                        ));
                    }
                }
            }
            if let Some(req) = map.get("required") {
                let arr = req
                    .as_array()
                    .ok_or_else(|| format!("Schema 'required' must be an array at {path}."))?;
                if !arr.iter().all(Value::is_string) {
                    return Err(format!(
                        "Schema 'required' items must all be strings at {path}."
                    ));
                }
            }
            if let Some(pat) = map.get("pattern") {
                let s = pat
                    .as_str()
                    .ok_or_else(|| format!("Schema 'pattern' must be a string at {path}."))?;
                Regex::new(s)
                    .map_err(|e| format!("Invalid regex in schema 'pattern' at {path}: {e}"))?;
            }
            if let Some(props) = map.get("properties") {
                let obj = props
                    .as_object()
                    .ok_or_else(|| format!("Schema 'properties' must be an object at {path}."))?;
                for (k, sub) in obj {
                    validate_schema_node(sub, &format!("{path}.properties.{k}"), depth + 1)?;
                }
            }
            if let Some(add_props) = map.get("additionalProperties") {
                validate_schema_node(
                    add_props,
                    &format!("{path}.additionalProperties"),
                    depth + 1,
                )?;
            }
            if let Some(items) = map.get("items") {
                validate_schema_node(items, &format!("{path}.items"), depth + 1)?;
            }
            for comb in ["allOf", "anyOf", "oneOf"] {
                if let Some(v) = map.get(comb) {
                    let arr = v
                        .as_array()
                        .ok_or_else(|| format!("Schema '{comb}' must be an array at {path}."))?;
                    for (idx, sub) in arr.iter().enumerate() {
                        validate_schema_node(sub, &format!("{path}.{comb}[{idx}]"), depth + 1)?;
                    }
                }
            }
            Ok(())
        }
        _ => Err(format!(
            "Schema node must be a JSON object or boolean at {path}."
        )),
    }
}

fn check_type_keyword(t: &str, path: &str) -> Result<(), String> {
    match t {
        "object" | "array" | "string" | "number" | "integer" | "boolean" | "null" => Ok(()),
        other => Err(format!("Unsupported schema type '{other}' at {path}.")),
    }
}

/// Validate a JSON instance against a JSON Schema string.
pub fn validate_json_against_schema(
    schema_json: &str,
    instance: &Value,
) -> SchemaValidationOutcome {
    let schema = match parse_and_validate_schema(schema_json) {
        Ok(s) => s,
        Err(msg) => return SchemaValidationOutcome::InvalidSchema(msg),
    };
    let mut errors = Vec::new();
    validate_value(&schema, instance, "$", 0, &mut errors);
    if errors.is_empty() {
        SchemaValidationOutcome::Valid
    } else {
        SchemaValidationOutcome::Mismatch(errors)
    }
}

fn validate_value(
    schema: &Value,
    instance: &Value,
    path: &str,
    depth: usize,
    errors: &mut Vec<SchemaValidationError>,
) {
    if errors.len() >= MAX_ERRORS || depth > MAX_DEPTH {
        return;
    }
    match schema {
        Value::Bool(true) => (),
        Value::Bool(false) => {
            push_err(
                errors,
                path,
                "false schema (disallowed)",
                json_type_name(instance),
                format!("Value at '{path}' is not allowed by schema."),
            );
        }
        Value::Object(map) => {
            // 1. type check (strict, zero coercion)
            if let Some(type_val) = map.get("type") {
                let allowed: Vec<&str> = match type_val {
                    Value::String(s) => vec![s.as_str()],
                    Value::Array(arr) => arr.iter().filter_map(Value::as_str).collect(),
                    _ => Vec::new(),
                };
                if !allowed.is_empty() && !allowed.iter().any(|t| matches_json_type(instance, t)) {
                    let expected = allowed.join(" | ");
                    let actual = json_type_name(instance).to_string();
                    push_err(
                        errors,
                        path,
                        &expected,
                        &actual,
                        format!("At '{path}': expected type {expected}, got {actual}"),
                    );
                    return;
                }
            }

            // 2. const
            if let Some(expected_const) = map.get("const") {
                if instance != expected_const {
                    push_err(
                        errors,
                        path,
                        &expected_const.to_string(),
                        &instance.to_string(),
                        format!("At '{path}': expected const {expected_const}, got {instance}"),
                    );
                }
            }

            // 3. enum
            if let Some(Value::Array(variants)) = map.get("enum") {
                if !variants.iter().any(|v| v == instance) {
                    let exp = variants
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(", ");
                    push_err(
                        errors,
                        path,
                        &format!("one of [{exp}]"),
                        &instance.to_string(),
                        format!("At '{path}': value {instance} is not in enum [{exp}]"),
                    );
                }
            }

            // 4. Object constraints
            if let Value::Object(obj) = instance {
                if let Some(Value::Array(req_keys)) = map.get("required") {
                    for key_val in req_keys {
                        if let Some(key) = key_val.as_str() {
                            if !obj.contains_key(key) {
                                push_err(
                                    errors,
                                    &format!("{path}.{key}"),
                                    "required property",
                                    "<missing>",
                                    format!("Missing required property '{key}' at '{path}'"),
                                );
                            }
                        }
                    }
                }
                let props = map.get("properties").and_then(Value::as_object);
                if let Some(props_map) = props {
                    for (k, prop_schema) in props_map {
                        if let Some(val) = obj.get(k) {
                            validate_value(
                                prop_schema,
                                val,
                                &format!("{path}.{k}"),
                                depth + 1,
                                errors,
                            );
                        }
                    }
                }
                if let Some(add_props) = map.get("additionalProperties") {
                    for (k, val) in obj {
                        let declared = props.is_some_and(|pm| pm.contains_key(k));
                        if !declared {
                            validate_value(
                                add_props,
                                val,
                                &format!("{path}.{k}"),
                                depth + 1,
                                errors,
                            );
                        }
                    }
                }
            }

            // 5. Array constraints
            if let Value::Array(arr) = instance {
                if let Some(min_i) = map.get("minItems").and_then(Value::as_u64) {
                    if (arr.len() as u64) < min_i {
                        push_err(
                            errors,
                            path,
                            &format!("minItems >= {min_i}"),
                            &arr.len().to_string(),
                            format!(
                                "At '{path}': expected at least {min_i} item(s), got {}",
                                arr.len()
                            ),
                        );
                    }
                }
                if let Some(max_i) = map.get("maxItems").and_then(Value::as_u64) {
                    if (arr.len() as u64) > max_i {
                        push_err(
                            errors,
                            path,
                            &format!("maxItems <= {max_i}"),
                            &arr.len().to_string(),
                            format!(
                                "At '{path}': expected at most {max_i} item(s), got {}",
                                arr.len()
                            ),
                        );
                    }
                }
                if map.get("uniqueItems").and_then(Value::as_bool) == Some(true) {
                    for i in 0..arr.len() {
                        for j in (i + 1)..arr.len() {
                            if arr[i] == arr[j] {
                                push_err(
                                    errors,
                                    &format!("{path}[{j}]"),
                                    "unique items",
                                    &arr[j].to_string(),
                                    format!("At '{path}': duplicate array item at index {j}"),
                                );
                                break;
                            }
                        }
                    }
                }
                if let Some(item_schema) = map.get("items") {
                    for (idx, item) in arr.iter().enumerate() {
                        validate_value(
                            item_schema,
                            item,
                            &format!("{path}[{idx}]"),
                            depth + 1,
                            errors,
                        );
                    }
                }
            }

            // 6. String constraints
            if let Value::String(s) = instance {
                let char_len = s.chars().count() as u64;
                if let Some(min_l) = map.get("minLength").and_then(Value::as_u64) {
                    if char_len < min_l {
                        push_err(
                            errors,
                            path,
                            &format!("minLength >= {min_l}"),
                            &char_len.to_string(),
                            format!("At '{path}': string length {char_len} < minLength {min_l}"),
                        );
                    }
                }
                if let Some(max_l) = map.get("maxLength").and_then(Value::as_u64) {
                    if char_len > max_l {
                        push_err(
                            errors,
                            path,
                            &format!("maxLength <= {max_l}"),
                            &char_len.to_string(),
                            format!("At '{path}': string length {char_len} > maxLength {max_l}"),
                        );
                    }
                }
                if let Some(pat) = map.get("pattern").and_then(Value::as_str) {
                    if let Ok(re) = Regex::new(pat) {
                        if !re.is_match(s) {
                            push_err(
                                errors,
                                path,
                                &format!("pattern /{pat}/"),
                                s,
                                format!("At '{path}': string did not match /{pat}/"),
                            );
                        }
                    }
                }
            }

            // 7. Numeric constraints
            if let Value::Number(num) = instance {
                if let Some(val) = num.as_f64() {
                    if let Some(min) = map.get("minimum").and_then(Value::as_f64) {
                        if val < min {
                            push_err(
                                errors,
                                path,
                                &format!(">= {min}"),
                                &val.to_string(),
                                format!("At '{path}': {val} < minimum {min}"),
                            );
                        }
                    }
                    if let Some(max) = map.get("maximum").and_then(Value::as_f64) {
                        if val > max {
                            push_err(
                                errors,
                                path,
                                &format!("<= {max}"),
                                &val.to_string(),
                                format!("At '{path}': {val} > maximum {max}"),
                            );
                        }
                    }
                    if let Some(emin) = map.get("exclusiveMinimum").and_then(Value::as_f64) {
                        if val <= emin {
                            push_err(
                                errors,
                                path,
                                &format!("> {emin}"),
                                &val.to_string(),
                                format!("At '{path}': {val} <= exclusiveMinimum {emin}"),
                            );
                        }
                    }
                    if let Some(emax) = map.get("exclusiveMaximum").and_then(Value::as_f64) {
                        if val >= emax {
                            push_err(
                                errors,
                                path,
                                &format!("< {emax}"),
                                &val.to_string(),
                                format!("At '{path}': {val} >= exclusiveMaximum {emax}"),
                            );
                        }
                    }
                    if let Some(mult) = map.get("multipleOf").and_then(Value::as_f64) {
                        if mult > 0.0 {
                            let rem = (val / mult).fract().abs();
                            if rem > 1e-9 && (1.0 - rem) > 1e-9 {
                                push_err(
                                    errors,
                                    path,
                                    &format!("multipleOf {mult}"),
                                    &val.to_string(),
                                    format!("At '{path}': {val} is not a multiple of {mult}"),
                                );
                            }
                        }
                    }
                }
            }

            // 8. Combinators: allOf, anyOf, oneOf
            if let Some(Value::Array(all)) = map.get("allOf") {
                for sub in all {
                    validate_value(sub, instance, path, depth + 1, errors);
                }
            }
            if let Some(Value::Array(any)) = map.get("anyOf") {
                let matched = any.iter().any(|sub| {
                    let mut tmp = Vec::new();
                    validate_value(sub, instance, path, depth + 1, &mut tmp);
                    tmp.is_empty()
                });
                if !matched {
                    push_err(
                        errors,
                        path,
                        "matches at least one anyOf branch",
                        json_type_name(instance),
                        format!("At '{path}': value did not satisfy any 'anyOf' schema."),
                    );
                }
            }
            if let Some(Value::Array(one)) = map.get("oneOf") {
                let count = one
                    .iter()
                    .filter(|sub| {
                        let mut tmp = Vec::new();
                        validate_value(sub, instance, path, depth + 1, &mut tmp);
                        tmp.is_empty()
                    })
                    .count();
                if count != 1 {
                    push_err(
                        errors,
                        path,
                        "matches exactly one oneOf branch",
                        &format!("matched {count}"),
                        format!("At '{path}': expected exactly 1 'oneOf' match, got {count}."),
                    );
                }
            }
        }
        _ => {}
    }
}

fn matches_json_type(v: &Value, expected: &str) -> bool {
    match expected {
        "null" => v.is_null(),
        "boolean" => v.is_boolean(),
        "string" => v.is_string(),
        "array" => v.is_array(),
        "object" => v.is_object(),
        "number" => v.is_number(),
        "integer" => match v {
            Value::Number(n) => {
                n.is_i64()
                    || n.is_u64()
                    || n.as_f64()
                        .is_some_and(|f| f.is_finite() && f.fract().abs() == 0.0)
            }
            _ => false,
        },
        _ => false,
    }
}

fn json_type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn push_err(
    errors: &mut Vec<SchemaValidationError>,
    path: &str,
    expected: &str,
    actual: &str,
    message: String,
) {
    if errors.len() < MAX_ERRORS {
        errors.push(SchemaValidationError {
            path: path.to_string(),
            expected: expected.to_string(),
            actual: actual.to_string(),
            message,
        });
    }
}
