use chrono::{DateTime, Utc};
use percent_encoding::{utf8_percent_encode, AsciiSet, CONTROLS};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::core::testing::AssertionRule;

/// Characters percent-encoded in URL query keys/values (RFC 3986 component set).
const QUERY_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'$')
    .add(b'%')
    .add(b'&')
    .add(b'+')
    .add(b',')
    .add(b'/')
    .add(b':')
    .add(b';')
    .add(b'<')
    .add(b'=')
    .add(b'>')
    .add(b'?')
    .add(b'@')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum HttpMethod {
    #[default]
    Get,
    Post,
    Put,
    Patch,
    Delete,
    Head,
    Options,
    Custom(String),
}

impl HttpMethod {
    pub const STANDARD: [Self; 7] = [
        Self::Get,
        Self::Post,
        Self::Put,
        Self::Patch,
        Self::Delete,
        Self::Head,
        Self::Options,
    ];

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_uppercase().as_str() {
            "GET" => Self::Get,
            "POST" => Self::Post,
            "PUT" => Self::Put,
            "PATCH" => Self::Patch,
            "DELETE" => Self::Delete,
            "HEAD" => Self::Head,
            "OPTIONS" => Self::Options,
            other if !other.is_empty() => Self::Custom(other.to_string()),
            _ => Self::Get,
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
            Self::Head => "HEAD",
            Self::Options => "OPTIONS",
            Self::Custom(s) => s.as_str(),
        }
    }

    pub fn short_label(&self) -> &str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PTCH",
            Self::Delete => "DEL",
            Self::Head => "HEAD",
            Self::Options => "OPT",
            Self::Custom(s) => {
                if s.len() > 4 {
                    &s[..4]
                } else {
                    s.as_str()
                }
            }
        }
    }
}

impl std::fmt::Display for HttpMethod {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyValuePair {
    pub id: String,
    pub key: String,
    pub value: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

impl KeyValuePair {
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            key: key.into(),
            value: value.into(),
            description: String::new(),
            enabled: true,
        }
    }

    pub fn empty() -> Self {
        Self::new("", "")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MultipartField {
    pub id: String,
    pub key: String,
    pub value: String,
    #[serde(default)]
    pub file_path: Option<String>,
    #[serde(default)]
    pub content_type: Option<String>,
    #[serde(default)]
    pub is_file: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl MultipartField {
    pub fn text(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            key: key.into(),
            value: value.into(),
            file_path: None,
            content_type: None,
            is_file: false,
            enabled: true,
        }
    }

    pub fn file(key: impl Into<String>, file_path: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            key: key.into(),
            value: String::new(),
            file_path: Some(file_path.into()),
            content_type: None,
            is_file: true,
            enabled: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum RequestBody {
    #[default]
    None,
    Json(String),
    Text(String),
    Xml(String),
    Html(String),
    FormUrlEncoded(Vec<KeyValuePair>),
    Multipart(Vec<MultipartField>),
    BinaryFile {
        path: String,
        content_type: Option<String>,
    },
}

impl RequestBody {
    pub fn kind_label(&self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Json(_) => "JSON",
            Self::Text(_) => "Text",
            Self::Xml(_) => "XML",
            Self::Html(_) => "HTML",
            Self::FormUrlEncoded(_) => "Form URL-Encoded",
            Self::Multipart(_) => "Multipart Form",
            Self::BinaryFile { .. } => "Binary File",
        }
    }

    pub fn default_content_type(&self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Json(_) => Some("application/json"),
            Self::Text(_) => Some("text/plain"),
            Self::Xml(_) => Some("application/xml"),
            Self::Html(_) => Some("text/html"),
            Self::FormUrlEncoded(_) => Some("application/x-www-form-urlencoded"),
            // reqwest sets multipart boundary header automatically
            Self::Multipart(_) => None,
            Self::BinaryFile { .. } => Some("application/octet-stream"),
        }
    }

    pub fn is_empty(&self) -> bool {
        match self {
            Self::None => true,
            Self::Json(s) | Self::Text(s) | Self::Xml(s) | Self::Html(s) => s.is_empty(),
            Self::FormUrlEncoded(items) => items.is_empty(),
            Self::Multipart(items) => items.is_empty(),
            Self::BinaryFile { path, .. } => path.is_empty(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ApiKeyLocation {
    #[default]
    Header,
    Query,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AuthConfig {
    #[default]
    None,
    Basic {
        username: String,
        password: String,
    },
    Bearer {
        token: String,
    },
    ApiKey {
        key: String,
        value: String,
        location: ApiKeyLocation,
    },
    OAuth2 {
        access_token: String,
        #[serde(default = "default_bearer_prefix")]
        header_prefix: String,
    },
    CustomHeader {
        name: String,
        value: String,
    },
}

fn default_bearer_prefix() -> String {
    "Bearer".to_string()
}

impl AuthConfig {
    pub fn kind_label(&self) -> &'static str {
        match self {
            Self::None => "No Auth",
            Self::Basic { .. } => "Basic Auth",
            Self::Bearer { .. } => "Bearer Token",
            Self::ApiKey { .. } => "API Key",
            Self::OAuth2 { .. } => "OAuth 2.0",
            Self::CustomHeader { .. } => "Custom Header",
        }
    }

    pub fn has_secret(&self) -> bool {
        let non_empty_unredacted = |s: &str| !s.is_empty() && s != "[REDACTED]";
        match self {
            Self::None => false,
            Self::Basic { password, .. } => non_empty_unredacted(password),
            Self::Bearer { token } => non_empty_unredacted(token),
            Self::ApiKey { value, .. } => non_empty_unredacted(value),
            Self::OAuth2 { access_token, .. } => non_empty_unredacted(access_token),
            Self::CustomHeader { value, .. } => non_empty_unredacted(value),
        }
    }

    pub fn redacted(&self) -> Self {
        match self {
            Self::None => Self::None,
            Self::Basic { username, password } => Self::Basic {
                username: username.clone(),
                password: if password.is_empty() {
                    String::new()
                } else {
                    "[REDACTED]".to_string()
                },
            },
            Self::Bearer { token } => Self::Bearer {
                token: if token.is_empty() {
                    String::new()
                } else {
                    "[REDACTED]".to_string()
                },
            },
            Self::ApiKey {
                key,
                value,
                location,
            } => Self::ApiKey {
                key: key.clone(),
                value: if value.is_empty() {
                    String::new()
                } else {
                    "[REDACTED]".to_string()
                },
                location: *location,
            },
            Self::OAuth2 {
                access_token,
                header_prefix,
            } => Self::OAuth2 {
                access_token: if access_token.is_empty() {
                    String::new()
                } else {
                    "[REDACTED]".to_string()
                },
                header_prefix: header_prefix.clone(),
            },
            Self::CustomHeader { name, value } => Self::CustomHeader {
                name: name.clone(),
                value: if value.is_empty() {
                    String::new()
                } else {
                    "[REDACTED]".to_string()
                },
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RequestSettings {
    pub timeout_ms: Option<u64>,
    pub follow_redirects: Option<bool>,
    pub max_redirects: Option<usize>,
    pub verify_tls: Option<bool>,
    pub send_cookies: bool,
}

impl Default for RequestSettings {
    fn default() -> Self {
        Self {
            timeout_ms: None,
            follow_redirects: None,
            max_redirects: None,
            verify_tls: None,
            send_cookies: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiRequest {
    pub id: String,
    #[serde(default)]
    pub collection_id: Option<String>,
    #[serde(default)]
    pub folder_id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub method: HttpMethod,
    pub url: String,
    #[serde(default)]
    pub params: Vec<KeyValuePair>,
    #[serde(default)]
    pub headers: Vec<KeyValuePair>,
    #[serde(default)]
    pub body: RequestBody,
    #[serde(default)]
    pub auth: AuthConfig,
    #[serde(default)]
    pub settings: RequestSettings,
    #[serde(default)]
    pub assertions: Vec<AssertionRule>,
    #[serde(default)]
    pub is_favorite: bool,
    #[serde(default)]
    pub is_pinned: bool,
    #[serde(default)]
    pub sort_order: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl ApiRequest {
    pub fn new(name: impl Into<String>, method: HttpMethod, url: impl Into<String>) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4().to_string(),
            collection_id: None,
            folder_id: None,
            name: name.into(),
            description: String::new(),
            method,
            url: url.into(),
            params: Vec::new(),
            headers: Vec::new(),
            body: RequestBody::None,
            auth: AuthConfig::None,
            settings: RequestSettings::default(),
            assertions: Vec::new(),
            is_favorite: false,
            is_pinned: false,
            sort_order: 0,
            created_at: now,
            updated_at: now,
        }
    }

    pub fn new_blank() -> Self {
        Self::new("New Request", HttpMethod::Get, "")
    }
}

/// Extract base URL (without query/fragment) and query parameters from a URL string.
/// Preserves repeated keys and handles `{{variable}}` placeholders safely without breaking them.
pub fn parse_query_params_from_url(raw_url: &str) -> (String, Vec<KeyValuePair>) {
    let trimmed = raw_url.trim();
    let (without_fragment, _frag) = match trimmed.split_once('#') {
        Some((before, frag)) => (before, Some(frag)),
        None => (trimmed, None),
    };
    let Some((base, query)) = without_fragment.split_once('?') else {
        return (trimmed.to_string(), Vec::new());
    };
    if query.is_empty() {
        return (base.to_string(), Vec::new());
    }
    let params = parse_query_string(query);
    (base.to_string(), params)
}

/// Parse an `a=1&b=2&a=3` query string into `KeyValuePair` entries, preserving repeated keys.
pub fn parse_query_string(query: &str) -> Vec<KeyValuePair> {
    query
        .split('&')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let (k, v) = match part.split_once('=') {
                Some((k, v)) => (k, v),
                None => (part, ""),
            };
            let decoded_key = decode_query_component(k);
            let decoded_val = decode_query_component(v);
            KeyValuePair::new(decoded_key, decoded_val)
        })
        .collect()
}

fn decode_query_component(raw: &str) -> String {
    let plus_as_space = raw.replace('+', " ");
    percent_encoding::percent_decode_str(&plus_as_space)
        .decode_utf8()
        .map(|c| c.into_owned())
        .unwrap_or(plus_as_space)
}

/// Percent-encode a query key or value while keeping `{{var}}` intact when not yet resolved.
pub fn encode_query_component(raw: &str, preserve_template: bool) -> String {
    if !preserve_template {
        return utf8_percent_encode(raw, QUERY_ENCODE_SET).to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find("{{") {
        let before = &rest[..start];
        out.push_str(&utf8_percent_encode(before, QUERY_ENCODE_SET).to_string());
        if let Some(end_rel) = rest[start..].find("}}") {
            let end = start + end_rel + 2;
            out.push_str(&rest[start..end]);
            rest = &rest[end..];
        } else {
            out.push_str(&utf8_percent_encode(&rest[start..], QUERY_ENCODE_SET).to_string());
            rest = "";
        }
    }
    out.push_str(&utf8_percent_encode(rest, QUERY_ENCODE_SET).to_string());
    out
}

/// Build an effective URL from a base URL and enabled query parameters, preserving repeated keys.
pub fn build_effective_url(
    base_url: &str,
    params: &[KeyValuePair],
    preserve_template: bool,
) -> String {
    let (clean_base, inline_params) = parse_query_params_from_url(base_url);
    let enabled_params: Vec<&KeyValuePair> = params
        .iter()
        .filter(|p| p.enabled && !p.key.is_empty())
        .collect();

    if enabled_params.is_empty() {
        if inline_params.is_empty() {
            return clean_base;
        }
        return base_url.trim().to_string();
    }

    let mut query_parts = Vec::with_capacity(enabled_params.len());
    for p in enabled_params {
        let k = encode_query_component(&p.key, preserve_template);
        let v = encode_query_component(&p.value, preserve_template);
        query_parts.push(format!("{k}={v}"));
    }
    format!("{clean_base}?{}", query_parts.join("&"))
}

/// Extract host (including non-default port) from a URL for grouping or display.
pub fn extract_host(raw_url: &str) -> Option<String> {
    if let Ok(parsed) = url::Url::parse(raw_url.trim()) {
        if let Some(host) = parsed.host_str() {
            return match parsed.port() {
                Some(port) => Some(format!("{host}:{port}")),
                None => Some(host.to_string()),
            };
        }
    }
    // Fallback for templated or scheme-less URLs like `{{base_url}}/path`
    let stripped = raw_url
        .trim()
        .strip_prefix("https://")
        .or_else(|| raw_url.trim().strip_prefix("http://"))?;
    let host_part = stripped.split('/').next()?.split('?').next()?.trim();
    if host_part.is_empty() {
        None
    } else {
        Some(host_part.to_string())
    }
}
