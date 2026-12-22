use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::core::testing::AssertionResult;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponseContentKind {
    Json,
    Xml,
    Html,
    Image,
    Text,
    Binary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResponseCookie {
    pub name: String,
    pub value: String,
    #[serde(default)]
    pub domain: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub expires: Option<String>,
    #[serde(default)]
    pub http_only: bool,
    #[serde(default)]
    pub secure: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiResponse {
    pub status_code: u16,
    pub status_text: String,
    pub duration_ms: u64,
    pub size_bytes: usize,
    pub timestamp: DateTime<Utc>,
    pub effective_url: String,
    #[serde(default)]
    pub redirect_chain: Vec<String>,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub cookies: Vec<ResponseCookie>,
    #[serde(skip)]
    pub body_bytes: Vec<u8>,
    #[serde(default)]
    pub content_type: String,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub assertion_results: Vec<AssertionResult>,
}

impl ApiResponse {
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status_code)
    }

    pub fn is_redirect(&self) -> bool {
        (300..400).contains(&self.status_code)
    }

    pub fn is_client_error(&self) -> bool {
        (400..500).contains(&self.status_code)
    }

    pub fn is_server_error(&self) -> bool {
        self.status_code >= 500
    }

    pub fn header_value(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body_bytes).into_owned()
    }

    pub fn detect_content_kind(&self) -> ResponseContentKind {
        let ct = self.content_type.to_ascii_lowercase();
        if ct.contains("application/json") || ct.contains("+json") {
            return ResponseContentKind::Json;
        }
        if ct.contains("image/") {
            return ResponseContentKind::Image;
        }
        if ct.contains("text/html") || ct.contains("application/xhtml") {
            return ResponseContentKind::Html;
        }
        if ct.contains("xml") {
            return ResponseContentKind::Xml;
        }
        if ct.starts_with("text/")
            || ct.contains("javascript")
            || ct.contains("x-www-form-urlencoded")
        {
            return ResponseContentKind::Text;
        }
        // Heuristic check when Content-Type header is absent or generic
        let trimmed = self
            .body_bytes
            .iter()
            .copied()
            .find(|b| !b.is_ascii_whitespace());
        if matches!(trimmed, Some(b'{') | Some(b'['))
            && serde_json::from_slice::<serde_json::Value>(&self.body_bytes).is_ok()
        {
            return ResponseContentKind::Json;
        }
        if std::str::from_utf8(&self.body_bytes).is_ok() {
            ResponseContentKind::Text
        } else {
            ResponseContentKind::Binary
        }
    }

    /// Return pretty-printed JSON if the body parses as JSON.
    pub fn pretty_json(&self) -> Option<String> {
        let value: serde_json::Value = serde_json::from_slice(&self.body_bytes).ok()?;
        serde_json::to_string_pretty(&value).ok()
    }

    /// Return 0-indexed matching line numbers and matched count for case-insensitive search.
    pub fn search_lines(text: &str, query: &str) -> (Vec<usize>, usize) {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return (Vec::new(), 0);
        }
        let mut lines = Vec::new();
        let mut total_hits = 0;
        for (idx, line) in text.lines().enumerate() {
            let lower = line.to_ascii_lowercase();
            let count = lower.matches(&q).count();
            if count > 0 {
                lines.push(idx);
                total_hits += count;
            }
        }
        (lines, total_hits)
    }
}

/// Format byte sizes in human-readable units (B, KB, MB).
pub fn format_size(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// Parse a `Set-Cookie` header value into a structured `ResponseCookie`.
pub fn parse_set_cookie(raw: &str) -> Option<ResponseCookie> {
    let mut parts = raw.split(';');
    let first = parts.next()?.trim();
    let (name, value) = first.split_once('=')?;
    let mut cookie = ResponseCookie {
        name: name.trim().to_string(),
        value: value.trim().to_string(),
        domain: None,
        path: None,
        expires: None,
        http_only: false,
        secure: false,
    };
    for attr in parts {
        let trimmed = attr.trim();
        if trimmed.eq_ignore_ascii_case("httponly") {
            cookie.http_only = true;
        } else if trimmed.eq_ignore_ascii_case("secure") {
            cookie.secure = true;
        } else if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            match key.as_str() {
                "domain" => cookie.domain = Some(val),
                "path" => cookie.path = Some(val),
                "expires" => cookie.expires = Some(val),
                _ => {}
            }
        }
    }
    Some(cookie)
}
