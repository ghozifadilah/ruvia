use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::core::request::{
    build_effective_url, ApiRequest, AuthConfig, KeyValuePair, MultipartField, RequestBody,
};
use crate::security::mask_secret;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VariableScope {
    Request,
    Collection,
    Environment,
    Global,
}

impl VariableScope {
    pub fn label(self) -> &'static str {
        match self {
            Self::Request => "Request",
            Self::Collection => "Collection",
            Self::Environment => "Environment",
            Self::Global => "Global",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Variable {
    pub id: String,
    pub key: String,
    #[serde(default)]
    pub initial_value: String,
    #[serde(default)]
    pub current_value: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub is_secret: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

impl Variable {
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        let v = value.into();
        Self {
            id: Uuid::new_v4().to_string(),
            key: key.into(),
            initial_value: v.clone(),
            current_value: v,
            description: String::new(),
            is_secret: false,
            enabled: true,
        }
    }

    pub fn secret(key: impl Into<String>, value: impl Into<String>) -> Self {
        let mut var = Self::new(key, value);
        var.is_secret = true;
        var
    }

    /// Effective value prefers non-empty `current_value`, falling back to `initial_value`.
    pub fn effective_value(&self) -> &str {
        if !self.current_value.is_empty() {
            &self.current_value
        } else {
            &self.initial_value
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Environment {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    #[serde(default)]
    pub variables: Vec<Variable>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Environment {
    pub fn new(workspace_id: impl Into<String>, name: impl Into<String>) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4().to_string(),
            workspace_id: workspace_id.into(),
            name: name.into(),
            variables: Vec::new(),
            created_at: now,
            updated_at: now,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolveResult {
    pub resolved: String,
    pub redacted_preview: String,
    pub unresolved: Vec<String>,
}

/// Request ready for execution after variable interpolation and URL assembly.
#[derive(Debug, Clone)]
pub struct ResolvedRequest {
    pub original: ApiRequest,
    pub effective_url: String,
    pub headers: Vec<KeyValuePair>,
    pub query_params: Vec<KeyValuePair>,
    pub body: RequestBody,
    pub auth: AuthConfig,
    pub unresolved_variables: Vec<String>,
    pub secret_values: Vec<String>,
}

/// 4-tier variable resolver enforcing documented precedence:
/// 1. Request-level variables
/// 2. Collection-level variables
/// 3. Active Environment variables
/// 4. Global variables
#[derive(Debug, Clone, Default)]
pub struct VariableResolver {
    resolved: HashMap<String, (String, bool, VariableScope)>,
}

impl VariableResolver {
    pub fn new(
        request_vars: &[Variable],
        collection_vars: &[Variable],
        env_vars: &[Variable],
        global_vars: &[Variable],
    ) -> Self {
        let mut map = HashMap::new();
        // Insert lowest precedence first so higher precedence overwrites cleanly.
        Self::insert_layer(&mut map, global_vars, VariableScope::Global);
        Self::insert_layer(&mut map, env_vars, VariableScope::Environment);
        Self::insert_layer(&mut map, collection_vars, VariableScope::Collection);
        Self::insert_layer(&mut map, request_vars, VariableScope::Request);
        Self { resolved: map }
    }

    fn insert_layer(
        map: &mut HashMap<String, (String, bool, VariableScope)>,
        vars: &[Variable],
        scope: VariableScope,
    ) {
        for v in vars {
            if v.enabled && !v.key.trim().is_empty() {
                map.insert(
                    v.key.trim().to_string(),
                    (v.effective_value().to_string(), v.is_secret, scope),
                );
            }
        }
    }

    /// Resolve `{{var}}` placeholders up to 5 passes for nested references.
    pub fn resolve_str(&self, input: &str) -> ResolveResult {
        let mut current = input.to_string();
        let mut redacted = input.to_string();
        let mut unresolved = Vec::new();

        for _ in 0..5 {
            let (next_val, next_redacted, pass_unresolved, replaced) =
                self.resolve_once(&current, &redacted);
            current = next_val;
            redacted = next_redacted;
            if !replaced {
                unresolved = pass_unresolved;
                break;
            }
            unresolved = pass_unresolved;
        }

        ResolveResult {
            resolved: current,
            redacted_preview: redacted,
            unresolved,
        }
    }

    fn resolve_once(&self, raw: &str, redacted_in: &str) -> (String, String, Vec<String>, bool) {
        let (out, unresolved, replaced) = self.substitute(raw, false);
        let (red_out, _, _) = self.substitute(redacted_in, true);
        (out, red_out, unresolved, replaced)
    }

    fn substitute(&self, input: &str, redact_secrets: bool) -> (String, Vec<String>, bool) {
        let mut out = String::with_capacity(input.len());
        let mut unresolved = Vec::new();
        let mut replaced_any = false;
        let mut rest = input;

        while let Some(start) = rest.find("{{") {
            out.push_str(&rest[..start]);
            let after_open = &rest[start + 2..];
            if let Some(end_rel) = after_open.find("}}") {
                let key = after_open[..end_rel].trim();
                if let Some((val, is_secret, _scope)) = self.resolved.get(key) {
                    if redact_secrets && *is_secret {
                        out.push_str(&mask_secret(val));
                    } else {
                        out.push_str(val);
                    }
                    replaced_any = true;
                } else {
                    if !key.is_empty() && !unresolved.iter().any(|u: &String| u == key) {
                        unresolved.push(key.to_string());
                    }
                    out.push_str("{{");
                    out.push_str(&after_open[..end_rel]);
                    out.push_str("}}");
                }
                rest = &after_open[end_rel + 2..];
            } else {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
        out.push_str(rest);
        (out, unresolved, replaced_any)
    }

    /// Return all known variable names with their winning scope for autocomplete.
    pub fn known_variables(&self) -> Vec<(String, VariableScope, bool)> {
        let mut sorted: BTreeMap<String, (VariableScope, bool)> = BTreeMap::new();
        for (k, (_, is_secret, scope)) in &self.resolved {
            sorted.insert(k.clone(), (*scope, *is_secret));
        }
        sorted
            .into_iter()
            .map(|(k, (scope, is_secret))| (k, scope, is_secret))
            .collect()
    }

    /// Return all secret values (used strictly for diagnostic/log redaction).
    pub fn secret_values(&self) -> Vec<String> {
        self.resolved
            .values()
            .filter(|(val, is_secret, _)| *is_secret && !val.is_empty())
            .map(|(val, _, _)| val.clone())
            .collect()
    }

    /// Resolve an entire `ApiRequest`, merging collection default headers/auth if applicable.
    pub fn resolve_request(
        &self,
        req: &ApiRequest,
        collection_default_headers: &[KeyValuePair],
        collection_default_auth: Option<&AuthConfig>,
    ) -> ResolvedRequest {
        let mut unresolved = Vec::new();
        let collect = |r: ResolveResult, acc: &mut Vec<String>| -> String {
            for u in r.unresolved {
                if !acc.contains(&u) {
                    acc.push(u);
                }
            }
            r.resolved
        };

        let resolved_base_url = collect(self.resolve_str(&req.url), &mut unresolved);

        let query_params: Vec<KeyValuePair> = req
            .params
            .iter()
            .filter(|p| p.enabled && !p.key.is_empty())
            .map(|p| KeyValuePair {
                id: p.id.clone(),
                key: collect(self.resolve_str(&p.key), &mut unresolved),
                value: collect(self.resolve_str(&p.value), &mut unresolved),
                description: p.description.clone(),
                enabled: true,
            })
            .collect();

        // Merge collection default headers where not explicitly set by the request
        let mut headers = Vec::new();
        for h in collection_default_headers {
            if h.enabled
                && !h.key.is_empty()
                && !req
                    .headers
                    .iter()
                    .any(|rh| rh.enabled && rh.key.eq_ignore_ascii_case(&h.key))
            {
                headers.push(KeyValuePair {
                    id: h.id.clone(),
                    key: collect(self.resolve_str(&h.key), &mut unresolved),
                    value: collect(self.resolve_str(&h.value), &mut unresolved),
                    description: h.description.clone(),
                    enabled: true,
                });
            }
        }
        for h in &req.headers {
            if h.enabled && !h.key.is_empty() {
                headers.push(KeyValuePair {
                    id: h.id.clone(),
                    key: collect(self.resolve_str(&h.key), &mut unresolved),
                    value: collect(self.resolve_str(&h.value), &mut unresolved),
                    description: h.description.clone(),
                    enabled: true,
                });
            }
        }

        let effective_auth_src = match &req.auth {
            AuthConfig::None => collection_default_auth.unwrap_or(&req.auth),
            other => other,
        };
        let auth = match effective_auth_src {
            AuthConfig::None => AuthConfig::None,
            AuthConfig::Basic { username, password } => AuthConfig::Basic {
                username: collect(self.resolve_str(username), &mut unresolved),
                password: collect(self.resolve_str(password), &mut unresolved),
            },
            AuthConfig::Bearer { token } => AuthConfig::Bearer {
                token: collect(self.resolve_str(token), &mut unresolved),
            },
            AuthConfig::ApiKey {
                key,
                value,
                location,
            } => AuthConfig::ApiKey {
                key: collect(self.resolve_str(key), &mut unresolved),
                value: collect(self.resolve_str(value), &mut unresolved),
                location: *location,
            },
            AuthConfig::OAuth2 {
                access_token,
                header_prefix,
            } => AuthConfig::OAuth2 {
                access_token: collect(self.resolve_str(access_token), &mut unresolved),
                header_prefix: collect(self.resolve_str(header_prefix), &mut unresolved),
            },
            AuthConfig::CustomHeader { name, value } => AuthConfig::CustomHeader {
                name: collect(self.resolve_str(name), &mut unresolved),
                value: collect(self.resolve_str(value), &mut unresolved),
            },
        };

        let body = match &req.body {
            RequestBody::None => RequestBody::None,
            RequestBody::Json(s) => {
                RequestBody::Json(collect(self.resolve_str(s), &mut unresolved))
            }
            RequestBody::Text(s) => {
                RequestBody::Text(collect(self.resolve_str(s), &mut unresolved))
            }
            RequestBody::Xml(s) => RequestBody::Xml(collect(self.resolve_str(s), &mut unresolved)),
            RequestBody::Html(s) => {
                RequestBody::Html(collect(self.resolve_str(s), &mut unresolved))
            }
            RequestBody::FormUrlEncoded(items) => RequestBody::FormUrlEncoded(
                items
                    .iter()
                    .filter(|p| p.enabled && !p.key.is_empty())
                    .map(|p| KeyValuePair {
                        id: p.id.clone(),
                        key: collect(self.resolve_str(&p.key), &mut unresolved),
                        value: collect(self.resolve_str(&p.value), &mut unresolved),
                        description: p.description.clone(),
                        enabled: true,
                    })
                    .collect(),
            ),
            RequestBody::Multipart(items) => RequestBody::Multipart(
                items
                    .iter()
                    .filter(|p| p.enabled && !p.key.is_empty())
                    .map(|p| MultipartField {
                        id: p.id.clone(),
                        key: collect(self.resolve_str(&p.key), &mut unresolved),
                        value: collect(self.resolve_str(&p.value), &mut unresolved),
                        file_path: p
                            .file_path
                            .as_deref()
                            .map(|fp| collect(self.resolve_str(fp), &mut unresolved)),
                        content_type: p.content_type.clone(),
                        is_file: p.is_file,
                        enabled: true,
                    })
                    .collect(),
            ),
            RequestBody::BinaryFile { path, content_type } => RequestBody::BinaryFile {
                path: collect(self.resolve_str(path), &mut unresolved),
                content_type: content_type.clone(),
            },
        };

        let effective_url = build_effective_url(&resolved_base_url, &query_params, false);
        let mut secrets = self.secret_values();
        match &auth {
            AuthConfig::Bearer { token } if !token.is_empty() => secrets.push(token.clone()),
            AuthConfig::Basic { password, .. } if !password.is_empty() => {
                secrets.push(password.clone())
            }
            AuthConfig::ApiKey { value, .. } if !value.is_empty() => secrets.push(value.clone()),
            AuthConfig::OAuth2 { access_token, .. } if !access_token.is_empty() => {
                secrets.push(access_token.clone())
            }
            _ => {}
        }

        ResolvedRequest {
            original: req.clone(),
            effective_url,
            headers,
            query_params,
            body,
            auth,
            unresolved_variables: unresolved,
            secret_values: secrets,
        }
    }
}
