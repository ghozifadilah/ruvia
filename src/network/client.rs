use std::path::Path;
use std::time::{Duration, Instant};

use chrono::Utc;
use futures_util::StreamExt;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, CONTENT_TYPE};
use reqwest::redirect::Policy;
use reqwest::{multipart, Client, Method};
use tokio::sync::oneshot;
use tracing::{debug, warn};

use crate::core::environment::ResolvedRequest;
use crate::core::request::{encode_query_component, RequestBody};
use crate::core::response::{parse_set_cookie, ApiResponse};
use crate::core::testing::evaluate_assertions;
use crate::errors::AppError;
use crate::network::auth::build_auth_artifacts;
use crate::network::proxy::build_proxy;
use crate::security::redact_diagnostics;
use crate::settings::AppSettings;

/// Asynchronous HTTP executor built on `reqwest` with Rustls TLS.
#[derive(Debug, Clone, Default)]
pub struct HttpExecutor;

impl HttpExecutor {
    pub fn new() -> Self {
        Self
    }

    /// Execute a resolved HTTP request with cancellation and timeout support.
    pub async fn execute(
        &self,
        resolved: ResolvedRequest,
        app_settings: AppSettings,
        cancel_rx: oneshot::Receiver<()>,
    ) -> Result<ApiResponse, AppError> {
        let req_settings = &resolved.original.settings;
        let timeout_ms = req_settings
            .timeout_ms
            .unwrap_or(app_settings.default_timeout_ms)
            .max(100);
        let follow_redirects = req_settings
            .follow_redirects
            .unwrap_or(app_settings.follow_redirects);
        let max_redirects = req_settings
            .max_redirects
            .unwrap_or(app_settings.max_redirects);
        let verify_tls = req_settings.verify_tls.unwrap_or(app_settings.verify_tls);
        let max_response_bytes = app_settings.max_response_bytes.max(1024);

        let raw_url = resolved.effective_url.trim().to_string();
        if raw_url.is_empty() {
            return Err(AppError::InvalidUrl("URL cannot be empty".to_string()));
        }

        // Apply API Key query auth before parsing URL so it gets properly encoded.
        let (auth_header, auth_query) = build_auth_artifacts(&resolved.auth);
        let final_url_str = if let Some((qk, qv)) = auth_query {
            let sep = if raw_url.contains('?') { '&' } else { '?' };
            format!(
                "{raw_url}{sep}{}={}",
                encode_query_component(&qk, false),
                encode_query_component(&qv, false)
            )
        } else {
            raw_url
        };

        let parsed_url = url::Url::parse(&final_url_str).map_err(|e| {
            AppError::InvalidUrl(redact_diagnostics(&e.to_string(), &resolved.secret_values))
        })?;

        if !matches!(parsed_url.scheme(), "http" | "https") {
            return Err(AppError::InvalidUrl(format!(
                "unsupported URL scheme '{}' (expected http or https)",
                parsed_url.scheme()
            )));
        }

        let method = Method::from_bytes(resolved.original.method.as_str().as_bytes())
            .map_err(|e| AppError::Validation(format!("invalid HTTP method: {e}")))?;

        let mut builder = Client::builder()
            .timeout(Duration::from_millis(timeout_ms))
            .danger_accept_invalid_certs(!verify_tls)
            .cookie_store(req_settings.send_cookies);

        let redirect_policy = if follow_redirects {
            Policy::limited(max_redirects)
        } else {
            Policy::none()
        };
        builder = builder.redirect(redirect_policy);

        if let Some(proxy) = build_proxy(&app_settings.proxy)? {
            builder = builder.proxy(proxy);
        }

        let client = builder
            .build()
            .map_err(|e| AppError::HttpError(format!("failed to build HTTP client: {e}")))?;

        // Construct request headers (preserving multiple header values).
        let mut header_map = HeaderMap::new();
        let mut explicit_content_type = false;
        let mut explicit_auth_key = false;

        for h in &resolved.headers {
            if !h.enabled || h.key.trim().is_empty() {
                continue;
            }
            let name = HeaderName::from_bytes(h.key.trim().as_bytes()).map_err(|e| {
                AppError::Validation(format!("invalid header name '{}': {e}", h.key.trim()))
            })?;
            let value = HeaderValue::from_str(&h.value).map_err(|e| {
                AppError::Validation(format!(
                    "invalid value for header '{}': {}",
                    h.key.trim(),
                    redact_diagnostics(&e.to_string(), &resolved.secret_values)
                ))
            })?;
            if name == CONTENT_TYPE {
                explicit_content_type = true;
            }
            if let Some((ref ak, _)) = auth_header {
                if name.as_str().eq_ignore_ascii_case(ak) {
                    explicit_auth_key = true;
                }
            }
            header_map.append(name, value);
        }

        if let Some((ak, av)) = auth_header {
            if !explicit_auth_key {
                let name = HeaderName::from_bytes(ak.as_bytes()).map_err(|e| {
                    AppError::Validation(format!("invalid auth header name '{ak}': {e}"))
                })?;
                let value = HeaderValue::from_str(&av).map_err(|_| {
                    AppError::Validation(format!("invalid characters in auth header '{ak}'"))
                })?;
                header_map.append(name, value);
            }
        }

        let mut req_builder = client
            .request(method, parsed_url.clone())
            .headers(header_map);

        match &resolved.body {
            RequestBody::None => {}
            RequestBody::Json(text) => {
                if !explicit_content_type {
                    req_builder = req_builder.header(CONTENT_TYPE, "application/json");
                }
                req_builder = req_builder.body(text.clone());
            }
            RequestBody::Text(text) => {
                if !explicit_content_type {
                    req_builder = req_builder.header(CONTENT_TYPE, "text/plain");
                }
                req_builder = req_builder.body(text.clone());
            }
            RequestBody::Xml(text) => {
                if !explicit_content_type {
                    req_builder = req_builder.header(CONTENT_TYPE, "application/xml");
                }
                req_builder = req_builder.body(text.clone());
            }
            RequestBody::Html(text) => {
                if !explicit_content_type {
                    req_builder = req_builder.header(CONTENT_TYPE, "text/html");
                }
                req_builder = req_builder.body(text.clone());
            }
            RequestBody::FormUrlEncoded(items) => {
                let encoded = items
                    .iter()
                    .filter(|i| i.enabled && !i.key.is_empty())
                    .map(|i| {
                        format!(
                            "{}={}",
                            encode_query_component(&i.key, false),
                            encode_query_component(&i.value, false)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("&");
                if !explicit_content_type {
                    req_builder =
                        req_builder.header(CONTENT_TYPE, "application/x-www-form-urlencoded");
                }
                req_builder = req_builder.body(encoded);
            }
            RequestBody::Multipart(fields) => {
                let mut form = multipart::Form::new();
                for f in fields {
                    if !f.enabled || f.key.is_empty() {
                        continue;
                    }
                    if f.is_file {
                        let path_str = f.file_path.as_deref().unwrap_or("").trim();
                        if path_str.is_empty() {
                            return Err(AppError::Validation(format!(
                                "multipart file field '{}' has no file selected",
                                f.key
                            )));
                        }
                        let path = Path::new(path_str);
                        let bytes = tokio::fs::read(path).await.map_err(|e| {
                            AppError::Io(format!("failed to read multipart file '{path_str}': {e}"))
                        })?;
                        let file_name = path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("file")
                            .to_string();
                        let mut part = multipart::Part::bytes(bytes).file_name(file_name);
                        if let Some(ct) = f.content_type.as_deref() {
                            if !ct.trim().is_empty() {
                                part = part.mime_str(ct.trim()).map_err(|e| {
                                    AppError::Validation(format!(
                                        "invalid MIME type '{ct}' for field '{}': {e}",
                                        f.key
                                    ))
                                })?;
                            }
                        }
                        form = form.part(f.key.clone(), part);
                    } else {
                        form = form.text(f.key.clone(), f.value.clone());
                    }
                }
                req_builder = req_builder.multipart(form);
            }
            RequestBody::BinaryFile { path, content_type } => {
                let trimmed = path.trim();
                if trimmed.is_empty() {
                    return Err(AppError::Validation(
                        "no file selected for binary request body".to_string(),
                    ));
                }
                let bytes = tokio::fs::read(trimmed).await.map_err(|e| {
                    AppError::Io(format!("failed to read binary body file '{trimmed}': {e}"))
                })?;
                if !explicit_content_type {
                    let ct = content_type
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("application/octet-stream");
                    req_builder = req_builder.header(CONTENT_TYPE, ct);
                }
                req_builder = req_builder.body(bytes);
            }
        }

        debug!(
            method = %resolved.original.method,
            host = %parsed_url.host_str().unwrap_or(""),
            verify_tls,
            "Sending HTTP request"
        );

        let started = Instant::now();
        let initial_url_str = parsed_url.to_string();

        let send_future = async move {
            let response = req_builder.send().await.map_err(|e| {
                map_reqwest_error(e, timeout_ms, max_redirects, &resolved.secret_values)
            })?;
            let status = response.status();
            let status_code = status.as_u16();
            let status_text = status.canonical_reason().unwrap_or("").to_string();
            let effective_url = response.url().to_string();
            let mut redirect_chain = Vec::new();
            if effective_url != initial_url_str {
                redirect_chain.push(initial_url_str);
                redirect_chain.push(effective_url.clone());
            }

            let mut headers = Vec::new();
            let mut cookies = Vec::new();
            let mut content_type = String::new();
            for (name, value) in response.headers() {
                let val_str = value.to_str().unwrap_or("<binary>").to_string();
                if name == CONTENT_TYPE && content_type.is_empty() {
                    content_type = val_str.clone();
                }
                if name.as_str().eq_ignore_ascii_case("set-cookie") {
                    if let Some(c) = parse_set_cookie(&val_str) {
                        cookies.push(c);
                    }
                }
                headers.push((name.to_string(), val_str));
            }

            // Stream body with safety cap so huge responses never crash or freeze the app.
            let mut stream = response.bytes_stream();
            let mut body_bytes = Vec::new();
            let mut truncated = false;
            while let Some(chunk_res) = stream.next().await {
                let chunk = chunk_res.map_err(|e| {
                    map_reqwest_error(e, timeout_ms, max_redirects, &resolved.secret_values)
                })?;
                let remaining = max_response_bytes.saturating_sub(body_bytes.len());
                if chunk.len() > remaining {
                    body_bytes.extend_from_slice(&chunk[..remaining]);
                    truncated = true;
                    break;
                }
                body_bytes.extend_from_slice(&chunk);
            }

            let duration_ms = started.elapsed().as_millis() as u64;
            let size_bytes = body_bytes.len();
            let mut api_response = ApiResponse {
                status_code,
                status_text,
                duration_ms,
                size_bytes,
                timestamp: Utc::now(),
                effective_url,
                redirect_chain,
                headers,
                cookies,
                body_bytes,
                content_type,
                truncated,
                assertion_results: Vec::new(),
            };
            api_response.assertion_results =
                evaluate_assertions(&resolved.original.assertions, &api_response);
            Ok(api_response)
        };

        tokio::select! {
            res = send_future => res,
            _ = cancel_rx => {
                warn!("HTTP request cancelled by user");
                Err(AppError::Cancelled)
            }
        }
    }
}

fn map_reqwest_error(
    err: reqwest::Error,
    timeout_ms: u64,
    max_redirects: usize,
    secrets: &[String],
) -> AppError {
    let raw = redact_diagnostics(&err.to_string(), secrets);
    let lower = raw.to_ascii_lowercase();
    if err.is_timeout() {
        AppError::Timeout(timeout_ms)
    } else if err.is_redirect() {
        AppError::RedirectLimit(max_redirects)
    } else if lower.contains("dns")
        || lower.contains("failed to lookup address")
        || lower.contains("no such host")
    {
        AppError::DnsFailure(raw)
    } else if lower.contains("connection refused") || lower.contains("os error 10061") {
        AppError::ConnectionRefused(raw)
    } else if lower.contains("certificate")
        || lower.contains("tls")
        || lower.contains("ssl")
        || lower.contains("invalid peer")
    {
        AppError::TlsError(raw)
    } else if lower.contains("proxy") {
        AppError::ProxyError(raw)
    } else {
        AppError::HttpError(raw)
    }
}
