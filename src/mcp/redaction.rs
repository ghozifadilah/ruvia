use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use serde_json::{json, Value};

use crate::core::environment::Environment;
use crate::core::flow::{Flow, FlowRunResult, FlowValidationReport};
use crate::core::request::{ApiRequest, AuthConfig, KeyValuePair, RequestBody};
use crate::core::response::ApiResponse;
use crate::history::HistoryEntry;
use crate::security::{is_sensitive_header, redact_diagnostics};

const MAX_ACTIVITY_SUMMARY_CHARS: usize = 240;

pub fn is_sensitive_query_param(key: &str) -> bool {
    let lower = key.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "api_key"
            | "apikey"
            | "token"
            | "access_token"
            | "refresh_token"
            | "id_token"
            | "secret"
            | "client_secret"
            | "password"
            | "passwd"
            | "auth"
            | "key"
            | "signature"
            | "sig"
            | "session"
            | "sessionid"
            | "session_id"
    )
}

/// Redact sensitive query parameter values and known secret strings from a URL.
pub fn redact_url_query(raw_url: &str, extra_secrets: &[String]) -> String {
    let mut sanitized = if let Ok(mut parsed) = url::Url::parse(raw_url) {
        let pairs: Vec<(String, String)> = parsed
            .query_pairs()
            .map(|(k, v)| {
                if is_sensitive_query_param(&k) && !v.is_empty() {
                    (k.into_owned(), "[REDACTED]".to_string())
                } else {
                    (k.into_owned(), v.into_owned())
                }
            })
            .collect();
        if !pairs.is_empty() {
            parsed.set_query(None);
            {
                let mut q = parsed.query_pairs_mut();
                for (k, v) in pairs {
                    q.append_pair(&k, &v);
                }
            }
            parsed.to_string()
        } else {
            raw_url.to_string()
        }
    } else {
        redact_query_fallback(raw_url)
    };
    sanitized = redact_diagnostics(&sanitized, extra_secrets);
    sanitized
}

fn redact_query_fallback(raw_url: &str) -> String {
    let Some((base, query_and_frag)) = raw_url.split_once('?') else {
        return raw_url.to_string();
    };
    let (query, frag) = match query_and_frag.split_once('#') {
        Some((q, f)) => (q, Some(f)),
        None => (query_and_frag, None),
    };
    let redacted_parts: Vec<String> = query
        .split('&')
        .map(|part| {
            if let Some((k, v)) = part.split_once('=') {
                if is_sensitive_query_param(k) && !v.is_empty() {
                    format!("{k}=[REDACTED]")
                } else {
                    part.to_string()
                }
            } else {
                part.to_string()
            }
        })
        .collect();
    match frag {
        Some(f) => format!("{base}?{}#{f}", redacted_parts.join("&")),
        None => format!("{base}?{}", redacted_parts.join("&")),
    }
}

fn redact_kv_list(
    items: &[KeyValuePair],
    sensitive: impl Fn(&str) -> bool,
    secrets: &[String],
) -> Vec<Value> {
    items
        .iter()
        .map(|item| {
            let value = if sensitive(&item.key) && !item.value.is_empty() {
                "[REDACTED]".to_string()
            } else {
                redact_diagnostics(&item.value, secrets)
            };
            json!({
                "id": item.id,
                "key": item.key,
                "value": value,
                "description": item.description,
                "enabled": item.enabled,
            })
        })
        .collect()
}

fn redact_body(body: &RequestBody, secrets: &[String]) -> Value {
    match body {
        RequestBody::None => json!({ "kind": "none" }),
        RequestBody::Json(s) => {
            json!({ "kind": "json", "content": redact_diagnostics(s, secrets) })
        }
        RequestBody::Text(s) => {
            json!({ "kind": "text", "content": redact_diagnostics(s, secrets) })
        }
        RequestBody::Xml(s) => json!({ "kind": "xml", "content": redact_diagnostics(s, secrets) }),
        RequestBody::Html(s) => {
            json!({ "kind": "html", "content": redact_diagnostics(s, secrets) })
        }
        RequestBody::FormUrlEncoded(items) => json!({
            "kind": "form_urlencoded",
            "fields": redact_kv_list(items, is_sensitive_query_param, secrets),
        }),
        RequestBody::Multipart(fields) => json!({
            "kind": "multipart",
            "fields": fields.iter().map(|f| {
                json!({
                    "id": f.id,
                    "key": f.key,
                    "value": if is_sensitive_query_param(&f.key) && !f.value.is_empty() {
                        "[REDACTED]".to_string()
                    } else {
                        redact_diagnostics(&f.value, secrets)
                    },
                    "is_file": f.is_file,
                    "file_path": f.file_path,
                    "content_type": f.content_type,
                    "enabled": f.enabled,
                })
            }).collect::<Vec<_>>(),
        }),
        RequestBody::BinaryFile { path, content_type } => json!({
            "kind": "binary_file",
            "path": path,
            "content_type": content_type,
        }),
    }
}

fn collect_auth_secrets(auth: &AuthConfig, out: &mut Vec<String>) {
    match auth {
        AuthConfig::None => {}
        AuthConfig::Basic { password, .. } if !password.is_empty() => out.push(password.clone()),
        AuthConfig::Bearer { token } if !token.is_empty() => out.push(token.clone()),
        AuthConfig::ApiKey { value, .. } if !value.is_empty() => out.push(value.clone()),
        AuthConfig::OAuth2 { access_token, .. } if !access_token.is_empty() => {
            out.push(access_token.clone())
        }
        AuthConfig::CustomHeader { value, .. } if !value.is_empty() => out.push(value.clone()),
        _ => {}
    }
}

/// Produce a redacted JSON representation of an `ApiRequest` safe to return over MCP.
pub fn redact_request_for_mcp(req: &ApiRequest, extra_secrets: &[String]) -> Value {
    let mut secrets = extra_secrets.to_vec();
    collect_auth_secrets(&req.auth, &mut secrets);
    for h in &req.headers {
        if is_sensitive_header(&h.key) && !h.value.is_empty() {
            secrets.push(h.value.clone());
        }
    }

    let redacted_auth = req.auth.redacted();
    let redacted_auth_json = serde_json::to_value(redacted_auth).unwrap_or_else(|_| json!("None"));

    json!({
        "id": req.id,
        "collection_id": req.collection_id,
        "folder_id": req.folder_id,
        "name": req.name,
        "description": redact_diagnostics(&req.description, &secrets),
        "method": req.method.as_str(),
        "url": redact_url_query(&req.url, &secrets),
        "params": redact_kv_list(&req.params, is_sensitive_query_param, &secrets),
        "headers": redact_kv_list(&req.headers, is_sensitive_header, &secrets),
        "body": redact_body(&req.body, &secrets),
        "auth": redacted_auth_json,
        "settings": {
            "timeout_ms": req.settings.timeout_ms,
            "follow_redirects": req.settings.follow_redirects,
            "max_redirects": req.settings.max_redirects,
            "verify_tls": req.settings.verify_tls,
            "send_cookies": req.settings.send_cookies,
        },
        "assertions": req.assertions,
        "is_favorite": req.is_favorite,
        "is_pinned": req.is_pinned,
        "sort_order": req.sort_order,
        "created_at": req.created_at.to_rfc3339(),
        "updated_at": req.updated_at.to_rfc3339(),
    })
}

/// Produce a redacted JSON representation of an `Environment` — secret values are never exposed.
pub fn redact_environment_for_mcp(env: &Environment) -> Value {
    let vars: Vec<Value> = env
        .variables
        .iter()
        .map(|v| {
            let eff = v.effective_value();
            let has_value = !eff.is_empty();
            let value = if v.is_secret {
                if has_value {
                    "[REDACTED]".to_string()
                } else {
                    String::new()
                }
            } else {
                eff.to_string()
            };
            json!({
                "id": v.id,
                "key": v.key,
                "value": value,
                "description": v.description,
                "is_secret": v.is_secret,
                "enabled": v.enabled,
                "has_value": has_value,
            })
        })
        .collect();

    json!({
        "id": env.id,
        "workspace_id": env.workspace_id,
        "name": env.name,
        "variables": vars,
        "created_at": env.created_at.to_rfc3339(),
        "updated_at": env.updated_at.to_rfc3339(),
    })
}

/// Produce a redacted JSON representation of a `HistoryEntry`.
pub fn redact_history_entry_for_mcp(entry: &HistoryEntry, extra_secrets: &[String]) -> Value {
    let request_snapshot = entry
        .restore_request()
        .map(|r| redact_request_for_mcp(&r, extra_secrets));
    let response_summary: Value =
        serde_json::from_str(&entry.response_summary_json).unwrap_or_else(|_| json!({}));

    json!({
        "id": entry.id,
        "workspace_id": entry.workspace_id,
        "request_id": entry.request_id,
        "name": entry.name,
        "method": entry.method.as_str(),
        "url": redact_url_query(&entry.url, extra_secrets),
        "status_code": entry.status_code,
        "duration_ms": entry.duration_ms,
        "size_bytes": entry.size_bytes,
        "timestamp": entry.timestamp.to_rfc3339(),
        "request": request_snapshot,
        "response_summary": response_summary,
    })
}

/// Produce a redacted, size-capped JSON representation of an `ApiResponse`.
pub fn redact_response_for_mcp(
    resp: &ApiResponse,
    max_bytes: usize,
    extra_secrets: &[String],
) -> Value {
    let limit = max_bytes.max(1024);
    let headers: Vec<Value> = resp
        .headers
        .iter()
        .map(|(k, v)| {
            let value = if is_sensitive_header(k) && !v.is_empty() {
                "[REDACTED]".to_string()
            } else {
                redact_diagnostics(v, extra_secrets)
            };
            json!({ "key": k, "value": value })
        })
        .collect();

    let (body_preview, body_encoding, body_truncated) = match std::str::from_utf8(&resp.body_bytes)
    {
        Ok(text) => {
            let redacted = redact_diagnostics(text, extra_secrets);
            if redacted.len() > limit {
                let mut end = limit;
                while end > 0 && !redacted.is_char_boundary(end) {
                    end -= 1;
                }
                (redacted[..end].to_string(), "utf8", true)
            } else {
                (redacted, "utf8", false)
            }
        }
        Err(_) => {
            let slice_len = resp.body_bytes.len().min(limit);
            let encoded = BASE64.encode(&resp.body_bytes[..slice_len]);
            (
                encoded,
                "binary_base64_preview",
                resp.body_bytes.len() > limit,
            )
        }
    };

    let truncated = resp.truncated || body_truncated;
    let redirect_chain: Vec<String> = resp
        .redirect_chain
        .iter()
        .map(|u| redact_url_query(u, extra_secrets))
        .collect();

    json!({
        "status_code": resp.status_code,
        "status_text": resp.status_text,
        "duration_ms": resp.duration_ms,
        "size_bytes": resp.size_bytes,
        "timestamp": resp.timestamp.to_rfc3339(),
        "effective_url": redact_url_query(&resp.effective_url, extra_secrets),
        "redirect_chain": redirect_chain,
        "content_type": resp.content_type,
        "headers": headers,
        "body_encoding": body_encoding,
        "body_preview": body_preview,
        "truncated": truncated,
        "assertion_results": resp.assertion_results,
    })
}

/// Sanitize and bound activity log summaries before saving to SQLite or rendering in UI.
pub fn sanitize_activity_summary(text: &str, extra_secrets: &[String]) -> String {
    let redacted = redact_diagnostics(text, extra_secrets).replace(['\r', '\n'], " ");
    let trimmed = redacted.trim();
    if trimmed.chars().count() <= MAX_ACTIVITY_SUMMARY_CHARS {
        trimmed.to_string()
    } else {
        let mut out: String = trimmed
            .chars()
            .take(MAX_ACTIVITY_SUMMARY_CHARS - 3)
            .collect();
        out.push_str("...");
        out
    }
}

/// Serialize a Flow for MCP responses with all secret flow variables redacted.
pub fn redact_flow_for_mcp(flow: &Flow, validation: &FlowValidationReport) -> Value {
    let vars: Vec<Value> = flow
        .variables
        .iter()
        .map(|v| {
            json!({
                "id": v.id,
                "key": v.key,
                "default_value": if v.is_secret && !v.default_value.is_empty() {
                    "[REDACTED]"
                } else {
                    v.default_value.as_str()
                },
                "has_value": !v.default_value.is_empty(),
                "description": v.description,
                "is_secret": v.is_secret,
                "enabled": v.enabled,
            })
        })
        .collect();
    let redacted_dataset = {
        let secret_cols: std::collections::HashSet<&str> = flow
            .dataset
            .columns
            .iter()
            .filter(|c| c.is_secret || crate::core::flow::is_likely_secret_key(&c.name))
            .map(|c| c.name.as_str())
            .collect();
        let rows: Vec<Value> = flow
            .dataset
            .rows
            .iter()
            .map(|r| {
                let mut vals = serde_json::Map::new();
                for (k, v) in &r.values {
                    if secret_cols.contains(k.as_str()) && !v.is_empty() {
                        vals.insert(k.clone(), json!("[REDACTED]"));
                    } else {
                        vals.insert(k.clone(), json!(v));
                    }
                }
                json!({
                    "id": r.id,
                    "label": r.label,
                    "enabled": r.enabled,
                    "values": vals,
                })
            })
            .collect();
        json!({
            "columns": flow.dataset.columns,
            "rows": rows,
        })
    };
    json!({
        "id": flow.id,
        "workspace_id": flow.workspace_id,
        "name": flow.name,
        "description": flow.description,
        "tags": flow.tags,
        "nodes": flow.nodes,
        "edges": flow.edges,
        "variables": vars,
        "assertions": flow.assertions,
        "settings": flow.settings,
        "schemas": flow.schemas,
        "setup_steps": flow.setup_steps,
        "teardown_steps": flow.teardown_steps,
        "dataset": redacted_dataset,
        "iteration_settings": flow.iteration_settings,
        "validation": {
            "is_valid": validation.is_valid(),
            "error_count": validation.error_count(),
            "warning_count": validation.warning_count(),
            "issues": validation.issues,
        },
        "created_at": flow.created_at.to_rfc3339(),
        "updated_at": flow.updated_at.to_rfc3339(),
    })
}

/// Serialize a FlowRunResult for MCP responses with bounded body previews and guaranteed secret redaction.
pub fn redact_flow_run_for_mcp(run: &FlowRunResult, max_body_bytes: usize) -> Value {
    let limit = max_body_bytes.max(512);
    let node_results: Vec<Value> = run
        .node_results
        .iter()
        .map(|nr| {
            let snap = nr.response_snapshot.as_ref().map(|s| {
                let mut preview = s.body_preview.clone();
                let mut truncated = s.truncated;
                if preview.len() > limit {
                    let mut end = limit;
                    while end > 0 && !preview.is_char_boundary(end) {
                        end -= 1;
                    }
                    preview.truncate(end);
                    truncated = true;
                }
                json!({
                    "status_code": s.status_code,
                    "status_text": s.status_text,
                    "duration_ms": s.duration_ms,
                    "size_bytes": s.size_bytes,
                    "content_type": s.content_type,
                    "headers": s.headers.iter().map(|(k, v)| json!({"key": k, "value": v})).collect::<Vec<_>>(),
                    "body_preview": preview,
                    "truncated": truncated,
                })
            });
            json!({
                "node_id": nr.node_id,
                "node_name": nr.node_name,
                "node_kind": nr.node_kind,
                "status": nr.status,
                "attempts": nr.attempts,
                "method": nr.method,
                "url": nr.resolved_url_redacted,
                "status_code": nr.status_code,
                "duration_ms": nr.duration_ms,
                "transport_ok": nr.transport_ok,
                "http_ok": nr.http_ok,
                "assertions_ok": nr.assertions_ok,
                "error": nr.error,
                "response_snapshot": snap,
                "assertions": nr.assertions,
                "extracted_variables": nr.extracted_variables.iter().map(|(k, p, sec)| json!({
                    "key": k,
                    "value_preview": p,
                    "is_secret": sec,
                })).collect::<Vec<_>>(),
                "branch_taken": nr.branch_taken,
            })
        })
        .collect();

    json!({
        "run_id": run.run_id,
        "flow_id": run.flow_id,
        "flow_name": run.flow_name,
        "workspace_id": run.workspace_id,
        "environment_name": run.environment_name,
        "trigger_type": run.trigger_type,
        "iteration_label": run.iteration_label,
        "status": run.status,
        "started_at": run.started_at.to_rfc3339(),
        "finished_at": run.finished_at.map(|t| t.to_rfc3339()),
        "total_duration_ms": run.total_duration_ms,
        "passed_nodes": run.passed_nodes,
        "failed_nodes": run.failed_nodes,
        "skipped_nodes": run.skipped_nodes,
        "total_nodes": run.total_nodes,
        "passed_assertions": run.passed_assertions,
        "failed_assertions": run.failed_assertions,
        "skipped_assertions": run.skipped_assertions,
        "performance_failures": run.performance_failures,
        "schema_failures": run.schema_failures,
        "teardown_failed_count": run.teardown_failed_count,
        "http_success_count": run.http_success_count,
        "business_success": run.business_success,
        "setup_results": run.setup_results,
        "node_results": node_results,
        "teardown_results": run.teardown_results,
        "iterations": run.iterations,
        "flow_assertions": run.flow_assertions,
        "runtime_variables": run.runtime_variables_preview.iter().map(|(k, v, origin, sec)| json!({
            "key": k,
            "value_preview": v,
            "origin": origin,
            "is_secret": sec,
        })).collect::<Vec<_>>(),
        "console": run.console,
        "logs": run.logs,
        "error_summary": run.error_summary,
    })
}
