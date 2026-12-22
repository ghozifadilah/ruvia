use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;

use crate::core::request::{ApiKeyLocation, AuthConfig};

/// Representation of a header tagged with whether it was user-defined or auto-generated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveHeader {
    pub name: String,
    pub value: String,
    pub source: HeaderSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderSource {
    User,
    Auth,
    Auto,
}

impl HeaderSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::User => "User",
            Self::Auth => "Auth",
            Self::Auto => "Auto",
        }
    }
}

/// Pair of optional header and query key/value artifacts produced from auth config.
pub type AuthArtifacts = (Option<(String, String)>, Option<(String, String)>);

/// Produce an authorization header or query parameter pair from `AuthConfig`.
/// Returns `(Option<(header_name, header_value)>, Option<(query_key, query_value)>)`.
pub fn build_auth_artifacts(auth: &AuthConfig) -> AuthArtifacts {
    match auth {
        AuthConfig::None => (None, None),
        AuthConfig::Basic { username, password } => {
            let encoded = BASE64.encode(format!("{username}:{password}"));
            (
                Some(("Authorization".to_string(), format!("Basic {encoded}"))),
                None,
            )
        }
        AuthConfig::Bearer { token } => {
            if token.trim().is_empty() {
                (None, None)
            } else {
                (
                    Some((
                        "Authorization".to_string(),
                        format!("Bearer {}", token.trim()),
                    )),
                    None,
                )
            }
        }
        AuthConfig::ApiKey {
            key,
            value,
            location,
        } => {
            if key.trim().is_empty() {
                return (None, None);
            }
            match location {
                ApiKeyLocation::Header => (Some((key.trim().to_string(), value.clone())), None),
                ApiKeyLocation::Query => (None, Some((key.trim().to_string(), value.clone()))),
            }
        }
        AuthConfig::OAuth2 {
            access_token,
            header_prefix,
        } => {
            if access_token.trim().is_empty() {
                (None, None)
            } else {
                let prefix = if header_prefix.trim().is_empty() {
                    "Bearer"
                } else {
                    header_prefix.trim()
                };
                (
                    Some((
                        "Authorization".to_string(),
                        format!("{prefix} {}", access_token.trim()),
                    )),
                    None,
                )
            }
        }
        AuthConfig::CustomHeader { name, value } => {
            if name.trim().is_empty() {
                (None, None)
            } else {
                (Some((name.trim().to_string(), value.clone())), None)
            }
        }
    }
}

/// Compute effective headers preview (user headers + auth header + inferred Content-Type).
pub fn preview_effective_headers(
    user_headers: &[(String, String)],
    auth: &AuthConfig,
    default_content_type: Option<&str>,
) -> Vec<EffectiveHeader> {
    let mut out = Vec::new();
    let mut has_header = |target: &str| {
        user_headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case(target))
    };

    for (k, v) in user_headers {
        out.push(EffectiveHeader {
            name: k.clone(),
            value: v.clone(),
            source: HeaderSource::User,
        });
    }

    if let (Some((ak, av)), _) = build_auth_artifacts(auth) {
        if !has_header(&ak) {
            out.push(EffectiveHeader {
                name: ak,
                value: av,
                source: HeaderSource::Auth,
            });
        }
    }

    if let Some(ct) = default_content_type {
        if !has_header("content-type") {
            out.push(EffectiveHeader {
                name: "Content-Type".to_string(),
                value: ct.to_string(),
                source: HeaderSource::Auto,
            });
        }
    }

    // Re-check for completeness (satisfies borrow checker cleanly)
    let _ = &mut has_header;
    out
}
