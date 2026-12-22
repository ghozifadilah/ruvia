use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::core::request::{ApiRequest, AuthConfig, HttpMethod, KeyValuePair};
use crate::core::response::ApiResponse;
use crate::security::is_sensitive_header;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: String,
    pub workspace_id: String,
    #[serde(default)]
    pub request_id: Option<String>,
    pub name: String,
    pub method: HttpMethod,
    pub url: String,
    pub status_code: Option<u16>,
    pub duration_ms: u64,
    pub size_bytes: usize,
    pub timestamp: DateTime<Utc>,
    pub request_snapshot_json: String,
    pub response_summary_json: String,
}

impl HistoryEntry {
    pub fn from_execution(
        workspace_id: &str,
        request: &ApiRequest,
        response: &ApiResponse,
        persist_sensitive: bool,
    ) -> Self {
        let sanitized_req = if persist_sensitive {
            request.clone()
        } else {
            redact_request_for_history(request)
        };
        let req_json = serde_json::to_string(&sanitized_req).unwrap_or_default();
        let summary = serde_json::json!({
            "status_code": response.status_code,
            "status_text": response.status_text,
            "duration_ms": response.duration_ms,
            "size_bytes": response.size_bytes,
            "content_type": response.content_type,
        });
        Self {
            id: Uuid::new_v4().to_string(),
            workspace_id: workspace_id.to_string(),
            request_id: if request.collection_id.is_some() {
                Some(request.id.clone())
            } else {
                None
            },
            name: request.name.clone(),
            method: request.method.clone(),
            url: request.url.clone(),
            status_code: Some(response.status_code),
            duration_ms: response.duration_ms,
            size_bytes: response.size_bytes,
            timestamp: Utc::now(),
            request_snapshot_json: req_json,
            response_summary_json: summary.to_string(),
        }
    }

    pub fn restore_request(&self) -> Option<ApiRequest> {
        serde_json::from_str(&self.request_snapshot_json).ok()
    }
}

/// Remove sensitive headers and auth secrets before persisting request snapshots to history.
pub fn redact_request_for_history(req: &ApiRequest) -> ApiRequest {
    let mut copy = req.clone();
    copy.auth = match &req.auth {
        AuthConfig::None => AuthConfig::None,
        other => other.redacted(),
    };
    copy.headers = req
        .headers
        .iter()
        .map(|h| {
            if is_sensitive_header(&h.key) {
                KeyValuePair {
                    id: h.id.clone(),
                    key: h.key.clone(),
                    value: "[REDACTED]".to_string(),
                    description: h.description.clone(),
                    enabled: h.enabled,
                }
            } else {
                h.clone()
            }
        })
        .collect();
    copy
}
