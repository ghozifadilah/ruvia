use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::core::response::ApiResponse;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Assertion {
    StatusEquals(u16),
    StatusInRange(u16, u16),
    ResponseTimeLessThan(u64),
    HeaderExists(String),
    HeaderEquals { name: String, expected: String },
    BodyContains(String),
    BodyNotContains(String),
    BodyMatchesRegex(String),
    JsonPathEquals { path: String, expected: String },
}

impl Assertion {
    pub fn label(&self) -> String {
        match self {
            Self::StatusEquals(code) => format!("Status == {code}"),
            Self::StatusInRange(lo, hi) => format!("Status in {lo}..={hi}"),
            Self::ResponseTimeLessThan(ms) => format!("Time < {ms} ms"),
            Self::HeaderExists(name) => format!("Header '{name}' exists"),
            Self::HeaderEquals { name, expected } => format!("Header '{name}' == '{expected}'"),
            Self::BodyContains(s) => format!("Body contains '{s}'"),
            Self::BodyNotContains(s) => format!("Body omits '{s}'"),
            Self::BodyMatchesRegex(pat) => format!("Body matches /{pat}/"),
            Self::JsonPathEquals { path, expected } => format!("JSON {path} == {expected}"),
        }
    }

    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::StatusEquals(_) => "Status Equals",
            Self::StatusInRange(_, _) => "Status Range",
            Self::ResponseTimeLessThan(_) => "Response Time",
            Self::HeaderExists(_) => "Header Exists",
            Self::HeaderEquals { .. } => "Header Equals",
            Self::BodyContains(_) => "Body Contains",
            Self::BodyNotContains(_) => "Body Not Contains",
            Self::BodyMatchesRegex(_) => "Body Regex",
            Self::JsonPathEquals { .. } => "JSON Path Equals",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssertionRule {
    pub id: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub assertion: Assertion,
}

fn default_true() -> bool {
    true
}

impl AssertionRule {
    pub fn new(assertion: Assertion) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            enabled: true,
            assertion,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssertionResult {
    pub rule_id: String,
    pub label: String,
    pub passed: bool,
    pub message: String,
}

/// Evaluate all enabled declarative assertions against an `ApiResponse`.
pub fn evaluate_assertions(
    rules: &[AssertionRule],
    response: &ApiResponse,
) -> Vec<AssertionResult> {
    let body_text = response.body_text();
    let parsed_json: Option<Value> = serde_json::from_slice(&response.body_bytes).ok();

    rules
        .iter()
        .filter(|r| r.enabled)
        .map(|rule| {
            let label = rule.assertion.label();
            let (passed, message) = match &rule.assertion {
                Assertion::StatusEquals(expected) => {
                    let ok = response.status_code == *expected;
                    (
                        ok,
                        if ok {
                            format!("Got {expected}")
                        } else {
                            format!("Expected {expected}, got {}", response.status_code)
                        },
                    )
                }
                Assertion::StatusInRange(lo, hi) => {
                    let ok = response.status_code >= *lo && response.status_code <= *hi;
                    (
                        ok,
                        if ok {
                            format!("Got {}", response.status_code)
                        } else {
                            format!("Expected {lo}..={hi}, got {}", response.status_code)
                        },
                    )
                }
                Assertion::ResponseTimeLessThan(limit) => {
                    let ok = response.duration_ms < *limit;
                    (
                        ok,
                        format!("{} ms (limit < {limit} ms)", response.duration_ms),
                    )
                }
                Assertion::HeaderExists(name) => {
                    let val = response.header_value(name);
                    match val {
                        Some(v) => (true, format!("Present: {v}")),
                        None => (false, format!("Header '{name}' missing")),
                    }
                }
                Assertion::HeaderEquals { name, expected } => match response.header_value(name) {
                    Some(v) if v.eq_ignore_ascii_case(expected) || v == expected => {
                        (true, format!("Matched '{v}'"))
                    }
                    Some(v) => (false, format!("Expected '{expected}', got '{v}'")),
                    None => (false, format!("Header '{name}' missing")),
                },
                Assertion::BodyContains(needle) => {
                    let ok = body_text.contains(needle.as_str());
                    (
                        ok,
                        if ok {
                            "Found substring".to_string()
                        } else {
                            format!("Substring '{needle}' not found")
                        },
                    )
                }
                Assertion::BodyNotContains(needle) => {
                    let ok = !body_text.contains(needle.as_str());
                    (
                        ok,
                        if ok {
                            "Substring absent".to_string()
                        } else {
                            format!("Unexpectedly found '{needle}'")
                        },
                    )
                }
                Assertion::BodyMatchesRegex(pattern) => match Regex::new(pattern) {
                    Ok(re) => {
                        let ok = re.is_match(&body_text);
                        (
                            ok,
                            if ok {
                                "Regex matched".to_string()
                            } else {
                                "Regex did not match".to_string()
                            },
                        )
                    }
                    Err(e) => (false, format!("Invalid regex: {e}")),
                },
                Assertion::JsonPathEquals { path, expected } => match &parsed_json {
                    None => (false, "Response body is not valid JSON".to_string()),
                    Some(root) => match resolve_json_path(root, path) {
                        None => (false, format!("JSON path '{path}' not found")),
                        Some(actual) => {
                            let actual_str = value_to_comparable_string(actual);
                            let ok = actual_str == *expected;
                            (
                                ok,
                                if ok {
                                    format!("Matched {actual_str}")
                                } else {
                                    format!("Expected '{expected}', got '{actual_str}'")
                                },
                            )
                        }
                    },
                },
            };
            AssertionResult {
                rule_id: rule.id.clone(),
                label,
                passed,
                message,
            }
        })
        .collect()
}

/// Resolve a dot/bracket JSON path such as `data.user.name` or `items[0].id` (optional leading `$.`).
pub fn resolve_json_path<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    let trimmed = path
        .trim()
        .strip_prefix("$.")
        .or_else(|| path.trim().strip_prefix('$'))
        .unwrap_or(path.trim());
    if trimmed.is_empty() {
        return Some(root);
    }

    let mut current = root;
    for segment in trimmed.split('.') {
        if segment.is_empty() {
            continue;
        }
        let mut rest = segment;
        // Handle leading key before `[index]`
        if let Some(bracket) = rest.find('[') {
            let key = &rest[..bracket];
            if !key.is_empty() {
                current = current.get(key)?;
            }
            rest = &rest[bracket..];
        } else {
            current = current.get(rest)?;
            continue;
        }
        while let Some(after_open) = rest.strip_prefix('[') {
            let close = after_open.find(']')?;
            let idx_str = &after_open[..close];
            let idx: usize = idx_str.parse().ok()?;
            current = current.get(idx)?;
            rest = &after_open[close + 1..];
        }
    }
    Some(current)
}

fn value_to_comparable_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectionRunItemResult {
    pub request_id: String,
    pub request_name: String,
    pub method: String,
    pub url: String,
    pub status_code: Option<u16>,
    pub duration_ms: u64,
    pub error: Option<String>,
    pub assertions: Vec<AssertionResult>,
}

impl CollectionRunItemResult {
    pub fn passed(&self) -> bool {
        self.error.is_none() && self.assertions.iter().all(|a| a.passed)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CollectionRunSummary {
    pub target_name: String,
    pub total: usize,
    pub completed: usize,
    pub passed_requests: usize,
    pub failed_requests: usize,
    pub passed_assertions: usize,
    pub failed_assertions: usize,
    pub skipped: usize,
    pub total_duration_ms: u64,
    pub cancelled: bool,
    pub items: Vec<CollectionRunItemResult>,
}
