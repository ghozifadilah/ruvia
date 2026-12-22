use std::path::Path;
use std::time::{Duration, Instant};

use chrono::Utc;
use futures_util::StreamExt;
use reqwest::header::{
    HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, COOKIE,
    LOCATION, PROXY_AUTHORIZATION,
};
use reqwest::redirect::Policy;
use reqwest::{multipart, Client, Method};
use tokio::sync::oneshot;
use tracing::{debug, warn};

use crate::core::environment::ResolvedRequest;
use crate::core::request::{encode_query_component, RequestBody};
use crate::core::response::{parse_set_cookie, ApiResponse};
use crate::core::testing::evaluate_assertions;
use crate::errors::AppError;
use crate::mcp::network_guard::{validate_url_target, NetworkGuardPolicy};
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
        self.execute_with_network_policy(resolved, app_settings, cancel_rx, None)
            .await
    }

    /// Execute a resolved HTTP request, optionally enforcing `NetworkGuardPolicy` on the initial
    /// target URL and on every redirect hop.
    pub async fn execute_with_network_policy(
        &self,
        resolved: ResolvedRequest,
        app_settings: AppSettings,
        cancel_rx: oneshot::Receiver<()>,
        network_policy: Option<NetworkGuardPolicy>,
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

        let manual_redirects = network_policy.is_some();
        let redirect_policy = if manual_redirects || !follow_redirects {
            Policy::none()
        } else {
            Policy::limited(max_redirects)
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

        let prepared_body =
            prepare_body(&resolved.body, explicit_content_type, &mut header_map).await?;

        debug!(
            method = %resolved.original.method,
            host = %parsed_url.host_str().unwrap_or(""),
            verify_tls,
            manual_redirects,
            "Sending HTTP request"
        );

        let started = Instant::now();
        let initial_url_str = parsed_url.to_string();

        let send_future = async move {
            let (response, redirect_chain) = if let Some(policy) = network_policy {
                let mut current_url = parsed_url;
                let mut current_method = method;
                let mut current_headers = header_map;
                let mut current_body = prepared_body;
                let mut chain = vec![current_url.to_string()];
                let mut followed = 0usize;

                let final_resp = loop {
                    validate_url_target(&current_url, &policy).await?;
                    let mut req_builder = client
                        .request(current_method.clone(), current_url.clone())
                        .headers(current_headers.clone());
                    req_builder = attach_body(req_builder, &current_body)?;
                    let resp = req_builder.send().await.map_err(|e| {
                        map_reqwest_error(e, timeout_ms, max_redirects, &resolved.secret_values)
                    })?;

                    let status_code = resp.status().as_u16();
                    let is_redirect = matches!(status_code, 301 | 302 | 303 | 307 | 308);
                    let location_header = resp
                        .headers()
                        .get(LOCATION)
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_string);

                    if follow_redirects && is_redirect {
                        if let Some(loc) = location_header {
                            if followed >= max_redirects {
                                return Err(AppError::RedirectLimit(max_redirects));
                            }
                            let next_url = current_url.join(&loc).map_err(|e| {
                                AppError::InvalidUrl(redact_diagnostics(
                                    &format!("invalid redirect location '{loc}': {e}"),
                                    &resolved.secret_values,
                                ))
                            })?;
                            if !matches!(next_url.scheme(), "http" | "https") {
                                return Err(AppError::InvalidUrl(format!(
                                    "unsupported redirect URL scheme '{}'",
                                    next_url.scheme()
                                )));
                            }
                            // Validate destination before following redirect.
                            validate_url_target(&next_url, &policy).await?;

                            let same_origin = (
                                current_url.scheme(),
                                current_url.host_str(),
                                current_url.port_or_known_default(),
                            ) == (
                                next_url.scheme(),
                                next_url.host_str(),
                                next_url.port_or_known_default(),
                            );
                            if !same_origin {
                                current_headers.remove(AUTHORIZATION);
                                current_headers.remove(PROXY_AUTHORIZATION);
                                current_headers.remove(COOKIE);
                            }

                            if status_code == 303
                                || (matches!(status_code, 301 | 302)
                                    && current_method == Method::POST)
                            {
                                current_method = Method::GET;
                                current_body = PreparedBody::None;
                                current_headers.remove(CONTENT_TYPE);
                                current_headers.remove(CONTENT_LENGTH);
                            }

                            chain.push(next_url.to_string());
                            current_url = next_url;
                            followed += 1;
                            continue;
                        }
                    }

                    break resp;
                };

                if chain.len() == 1 {
                    chain.clear();
                }
                (final_resp, chain)
            } else {
                let mut req_builder = client
                    .request(method, parsed_url.clone())
                    .headers(header_map);
                req_builder = attach_body(req_builder, &prepared_body)?;
                let resp = req_builder.send().await.map_err(|e| {
                    map_reqwest_error(e, timeout_ms, max_redirects, &resolved.secret_values)
                })?;
                let effective = resp.url().to_string();
                let mut chain = Vec::new();
                if effective != initial_url_str {
                    chain.push(initial_url_str);
                    chain.push(effective);
                }
                (resp, chain)
            };

            let status = response.status();
            let status_code = status.as_u16();
            let status_text = status.canonical_reason().unwrap_or("").to_string();
            let effective_url = response.url().to_string();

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

enum PreparedBody {
    None,
    Bytes(Vec<u8>),
    Multipart(Vec<PreparedMultipartField>),
}

struct PreparedMultipartField {
    key: String,
    value: String,
    file_data: Option<(Vec<u8>, String)>,
    content_type: Option<String>,
}

async fn prepare_body(
    body: &RequestBody,
    explicit_content_type: bool,
    headers: &mut HeaderMap,
) -> Result<PreparedBody, AppError> {
    match body {
        RequestBody::None => Ok(PreparedBody::None),
        RequestBody::Json(text) => {
            if !explicit_content_type {
                headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            }
            Ok(PreparedBody::Bytes(text.as_bytes().to_vec()))
        }
        RequestBody::Text(text) => {
            if !explicit_content_type {
                headers.insert(CONTENT_TYPE, HeaderValue::from_static("text/plain"));
            }
            Ok(PreparedBody::Bytes(text.as_bytes().to_vec()))
        }
        RequestBody::Xml(text) => {
            if !explicit_content_type {
                headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/xml"));
            }
            Ok(PreparedBody::Bytes(text.as_bytes().to_vec()))
        }
        RequestBody::Html(text) => {
            if !explicit_content_type {
                headers.insert(CONTENT_TYPE, HeaderValue::from_static("text/html"));
            }
            Ok(PreparedBody::Bytes(text.as_bytes().to_vec()))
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
                headers.insert(
                    CONTENT_TYPE,
                    HeaderValue::from_static("application/x-www-form-urlencoded"),
                );
            }
            Ok(PreparedBody::Bytes(encoded.into_bytes()))
        }
        RequestBody::Multipart(fields) => {
            let mut prepared = Vec::new();
            for f in fields {
                if !f.enabled || f.key.is_empty() {
                    continue;
                }
                let file_data = if f.is_file {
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
                    Some((bytes, file_name))
                } else {
                    None
                };
                prepared.push(PreparedMultipartField {
                    key: f.key.clone(),
                    value: f.value.clone(),
                    file_data,
                    content_type: f.content_type.clone(),
                });
            }
            Ok(PreparedBody::Multipart(prepared))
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
                if let Ok(hv) = HeaderValue::from_str(ct) {
                    headers.insert(CONTENT_TYPE, hv);
                }
            }
            Ok(PreparedBody::Bytes(bytes))
        }
    }
}

fn attach_body(
    req_builder: reqwest::RequestBuilder,
    body: &PreparedBody,
) -> Result<reqwest::RequestBuilder, AppError> {
    match body {
        PreparedBody::None => Ok(req_builder),
        PreparedBody::Bytes(bytes) => Ok(req_builder.body(bytes.clone())),
        PreparedBody::Multipart(fields) => {
            let mut form = multipart::Form::new();
            for f in fields {
                if let Some((ref bytes, ref file_name)) = f.file_data {
                    let mut part =
                        multipart::Part::bytes(bytes.clone()).file_name(file_name.clone());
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
            Ok(req_builder.multipart(form))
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
