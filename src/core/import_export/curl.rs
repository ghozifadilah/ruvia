use crate::core::collection::{Collection, CollectionTree};
use crate::core::import_export::{ImportBundle, ImportFormat, ImportOptions};
use crate::core::request::{
    build_effective_url, parse_query_params_from_url, parse_query_string, ApiRequest, AuthConfig,
    HttpMethod, KeyValuePair, MultipartField, RequestBody,
};
use crate::errors::AppError;
use crate::network::auth::build_auth_artifacts;

/// Parse a cURL command into an `ApiRequest` plus warnings for unsupported flags.
pub fn parse_curl(input: &str) -> Result<(ApiRequest, Vec<String>), AppError> {
    let cleaned = input.replace("\\\r\n", " ").replace("\\\n", " ");
    let tokens = tokenize_shell(&cleaned)?;
    if tokens.is_empty() {
        return Err(AppError::CorruptImport("cURL command is empty".to_string()));
    }

    let start_idx = if tokens[0].eq_ignore_ascii_case("curl") {
        1
    } else {
        0
    };

    let mut method: Option<HttpMethod> = None;
    let mut url = String::new();
    let mut headers = Vec::new();
    let mut auth = AuthConfig::None;
    let mut form_fields = Vec::new();
    let mut raw_data: Vec<String> = Vec::new();
    let mut verify_tls: Option<bool> = None;
    let mut follow_redirects: Option<bool> = None;
    let mut warnings = Vec::new();

    let mut i = start_idx;
    while i < tokens.len() {
        let tok = tokens[i].as_str();
        match tok {
            "-X" | "--request" => {
                if let Some(m) = tokens.get(i + 1) {
                    method = Some(HttpMethod::parse(m));
                    i += 2;
                } else {
                    warnings.push("Missing value after -X/--request".to_string());
                    i += 1;
                }
            }
            "-H" | "--header" => {
                if let Some(h) = tokens.get(i + 1) {
                    if let Some((k, v)) = h.split_once(':') {
                        headers.push(KeyValuePair::new(k.trim(), v.trim()));
                    } else {
                        warnings.push(format!("Ignored malformed header '{h}'"));
                    }
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "-d" | "--data" | "--data-raw" | "--data-binary" | "--data-urlencode" => {
                if let Some(d) = tokens.get(i + 1) {
                    raw_data.push(d.clone());
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "-F" | "--form" => {
                if let Some(f) = tokens.get(i + 1) {
                    if let Some((k, v)) = f.split_once('=') {
                        if let Some(path) = v.strip_prefix('@') {
                            form_fields.push(MultipartField::file(k.trim(), path.trim()));
                        } else {
                            form_fields.push(MultipartField::text(k.trim(), v));
                        }
                    } else {
                        warnings.push(format!("Ignored malformed form field '{f}'"));
                    }
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "-u" | "--user" => {
                if let Some(creds) = tokens.get(i + 1) {
                    let (u, p) = creds.split_once(':').unwrap_or((creds.as_str(), ""));
                    auth = AuthConfig::Basic {
                        username: u.to_string(),
                        password: p.to_string(),
                    };
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "-b" | "--cookie" => {
                if let Some(c) = tokens.get(i + 1) {
                    headers.push(KeyValuePair::new("Cookie", c));
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "-A" | "--user-agent" => {
                if let Some(ua) = tokens.get(i + 1) {
                    headers.push(KeyValuePair::new("User-Agent", ua));
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "-k" | "--insecure" => {
                verify_tls = Some(false);
                i += 1;
            }
            "-L" | "--location" => {
                follow_redirects = Some(true);
                i += 1;
            }
            "--url" => {
                if let Some(u) = tokens.get(i + 1) {
                    url = u.clone();
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "-s" | "--silent" | "-S" | "--show-error" | "-i" | "--include" | "-v" | "--verbose"
            | "--compressed" => {
                i += 1;
            }
            other if other.starts_with('-') => {
                warnings.push(format!("Unsupported cURL flag skipped: {other}"));
                i += 1;
            }
            positional => {
                if url.is_empty() {
                    url = positional.to_string();
                } else {
                    warnings.push(format!("Extra positional argument ignored: {positional}"));
                }
                i += 1;
            }
        }
    }

    if url.is_empty() {
        return Err(AppError::CorruptImport(
            "No URL found in cURL command".to_string(),
        ));
    }

    let (base_url, params) = parse_query_params_from_url(&url);
    let body = if !form_fields.is_empty() {
        RequestBody::Multipart(form_fields)
    } else if !raw_data.is_empty() {
        let combined = raw_data.join("&");
        let ct = headers
            .iter()
            .find(|h| h.key.eq_ignore_ascii_case("content-type"))
            .map(|h| h.value.to_ascii_lowercase())
            .unwrap_or_default();
        if ct.contains("application/json")
            || (combined.trim_start().starts_with('{') || combined.trim_start().starts_with('['))
        {
            RequestBody::Json(combined)
        } else if ct.contains("application/x-www-form-urlencoded") {
            RequestBody::FormUrlEncoded(parse_query_string(&combined))
        } else if ct.contains("xml") {
            RequestBody::Xml(combined)
        } else if ct.contains("html") {
            RequestBody::Html(combined)
        } else {
            RequestBody::Text(combined)
        }
    } else {
        RequestBody::None
    };

    let final_method = method.unwrap_or(if !matches!(body, RequestBody::None) {
        HttpMethod::Post
    } else {
        HttpMethod::Get
    });

    let name = format!("{} {}", final_method.as_str(), base_url);
    let mut req = ApiRequest::new(name, final_method, base_url);
    req.params = params;
    req.headers = headers;
    req.body = body;
    req.auth = auth;
    req.settings.verify_tls = verify_tls;
    req.settings.follow_redirects = follow_redirects;

    Ok((req, warnings))
}

pub fn import_curl_bundle(
    content: &str,
    options: &ImportOptions,
) -> Result<ImportBundle, AppError> {
    let (mut req, warnings) = parse_curl(content)?;
    let col_name = options
        .collection_name_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Imported cURL");
    let collection = Collection::new(&options.target_workspace_id, col_name);
    req.collection_id = Some(collection.id.clone());
    let summary = format!("{} {}", req.method, req.url);

    Ok(ImportBundle {
        collections: vec![CollectionTree {
            collection,
            folders: Vec::new(),
            requests: vec![req],
        }],
        environments: Vec::new(),
        warnings,
        detected_format: ImportFormat::Curl,
        source_summary: summary,
    })
}

fn tokenize_shell(input: &str) -> Result<Vec<String>, AppError> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut chars = input.chars().peekable();
    let mut in_single = false;
    let mut in_double = false;
    let mut started = false;

    while let Some(c) = chars.next() {
        if in_single {
            if c == '\'' {
                in_single = false;
            } else {
                current.push(c);
            }
        } else if in_double {
            match c {
                '"' => in_double = false,
                '\\' => {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                }
                _ => current.push(c),
            }
        } else {
            match c {
                '\'' => {
                    in_single = true;
                    started = true;
                }
                '"' => {
                    in_double = true;
                    started = true;
                }
                '\\' => {
                    if let Some(next) = chars.next() {
                        current.push(next);
                        started = true;
                    }
                }
                c if c.is_whitespace() => {
                    if started || !current.is_empty() {
                        tokens.push(std::mem::take(&mut current));
                        started = false;
                    }
                }
                _ => {
                    current.push(c);
                    started = true;
                }
            }
        }
    }

    if in_single || in_double {
        return Err(AppError::CorruptImport(
            "Unterminated quote in cURL command".to_string(),
        ));
    }
    if started || !current.is_empty() {
        tokens.push(current);
    }
    Ok(tokens)
}

// -----------------------------------------------------------------------------
// Code Snippet Generators
// -----------------------------------------------------------------------------

fn escape_single_quote(s: &str) -> String {
    s.replace('\'', "'\\''")
}

/// Generate a POSIX shell cURL command for an `ApiRequest`.
pub fn generate_curl(req: &ApiRequest) -> String {
    let url = build_effective_url(&req.url, &req.params, true);
    let mut lines = vec![format!(
        "curl -X {} '{}'",
        req.method.as_str(),
        escape_single_quote(&url)
    )];

    let (auth_header, _auth_query) = build_auth_artifacts(&req.auth);
    let mut has_auth = false;
    for h in &req.headers {
        if h.enabled && !h.key.trim().is_empty() {
            if let Some((ref ak, _)) = auth_header {
                if h.key.eq_ignore_ascii_case(ak) {
                    has_auth = true;
                }
            }
            lines.push(format!(
                "  -H '{}: {}'",
                escape_single_quote(&h.key),
                escape_single_quote(&h.value)
            ));
        }
    }
    if let Some((ak, av)) = auth_header {
        if !has_auth {
            lines.push(format!(
                "  -H '{}: {}'",
                escape_single_quote(&ak),
                escape_single_quote(&av)
            ));
        }
    }

    match &req.body {
        RequestBody::None => {}
        RequestBody::Json(s)
        | RequestBody::Text(s)
        | RequestBody::Xml(s)
        | RequestBody::Html(s) => {
            if !s.is_empty() {
                lines.push(format!("  --data-raw '{}'", escape_single_quote(s)));
            }
        }
        RequestBody::FormUrlEncoded(items) => {
            for p in items.iter().filter(|i| i.enabled && !i.key.is_empty()) {
                lines.push(format!(
                    "  --data-urlencode '{}={}'",
                    escape_single_quote(&p.key),
                    escape_single_quote(&p.value)
                ));
            }
        }
        RequestBody::Multipart(items) => {
            for f in items.iter().filter(|i| i.enabled && !i.key.is_empty()) {
                if f.is_file {
                    let p = f.file_path.as_deref().unwrap_or("");
                    lines.push(format!(
                        "  -F '{}=@{}'",
                        escape_single_quote(&f.key),
                        escape_single_quote(p)
                    ));
                } else {
                    lines.push(format!(
                        "  -F '{}={}'",
                        escape_single_quote(&f.key),
                        escape_single_quote(&f.value)
                    ));
                }
            }
        }
        RequestBody::BinaryFile { path, .. } => {
            lines.push(format!("  --data-binary '@{}'", escape_single_quote(path)));
        }
    }

    if req.settings.verify_tls == Some(false) {
        lines.push("  -k".to_string());
    }

    lines.join(" \\\n")
}

/// Generate a Rust `reqwest` snippet for an `ApiRequest`.
pub fn generate_rust_reqwest(req: &ApiRequest) -> String {
    let url = build_effective_url(&req.url, &req.params, true);
    let mut out = String::new();
    out.push_str("use reqwest::Client;\n\n");
    out.push_str("#[tokio::main]\nasync fn main() -> Result<(), Box<dyn std::error::Error>> {\n");
    out.push_str("    let client = Client::new();\n");
    out.push_str(&format!(
        "    let res = client\n        .request(reqwest::Method::from_bytes(b\"{}\")?, {url:?})\n",
        req.method.as_str()
    ));
    for h in req
        .headers
        .iter()
        .filter(|h| h.enabled && !h.key.is_empty())
    {
        out.push_str(&format!("        .header({:?}, {:?})\n", h.key, h.value));
    }
    if let (Some((ak, av)), _) = build_auth_artifacts(&req.auth) {
        out.push_str(&format!("        .header({ak:?}, {av:?})\n"));
    }
    match &req.body {
        RequestBody::Json(s) => out.push_str(&format!(
            "        .header(\"Content-Type\", \"application/json\")\n        .body({s:?})\n"
        )),
        RequestBody::Text(s) | RequestBody::Xml(s) | RequestBody::Html(s) => {
            out.push_str(&format!("        .body({s:?})\n"));
        }
        RequestBody::FormUrlEncoded(items) => {
            out.push_str("        .form(&[\n");
            for i in items.iter().filter(|i| i.enabled && !i.key.is_empty()) {
                out.push_str(&format!("            ({:?}, {:?}),\n", i.key, i.value));
            }
            out.push_str("        ])\n");
        }
        _ => {}
    }
    out.push_str("        .send()\n        .await?;\n\n");
    out.push_str("    println!(\"Status: {}\", res.status());\n");
    out.push_str("    println!(\"{}\", res.text().await?);\n");
    out.push_str("    Ok(())\n}\n");
    out
}

/// Generate a JavaScript `fetch` snippet for an `ApiRequest`.
pub fn generate_js_fetch(req: &ApiRequest) -> String {
    let url = build_effective_url(&req.url, &req.params, true);
    let mut headers = serde_json::Map::new();
    for h in req
        .headers
        .iter()
        .filter(|h| h.enabled && !h.key.is_empty())
    {
        headers.insert(h.key.clone(), serde_json::Value::String(h.value.clone()));
    }
    if let (Some((ak, av)), _) = build_auth_artifacts(&req.auth) {
        headers.insert(ak, serde_json::Value::String(av));
    }
    let body_line = match &req.body {
        RequestBody::Json(s)
        | RequestBody::Text(s)
        | RequestBody::Xml(s)
        | RequestBody::Html(s) => {
            format!("  body: {s:?},\n")
        }
        _ => String::new(),
    };
    let headers_pretty = serde_json::to_string_pretty(&serde_json::Value::Object(headers))
        .unwrap_or_else(|_| "{}".to_string());
    format!(
        "const response = await fetch({url:?}, {{\n  method: {:?},\n  headers: {headers_pretty},\n{body_line}}});\nconsole.log(response.status, await response.text());\n",
        req.method.as_str()
    )
}

/// Generate a Python `requests` snippet for an `ApiRequest`.
pub fn generate_python_requests(req: &ApiRequest) -> String {
    let url = build_effective_url(&req.url, &req.params, true);
    let mut headers = serde_json::Map::new();
    for h in req
        .headers
        .iter()
        .filter(|h| h.enabled && !h.key.is_empty())
    {
        headers.insert(h.key.clone(), serde_json::Value::String(h.value.clone()));
    }
    if let (Some((ak, av)), _) = build_auth_artifacts(&req.auth) {
        headers.insert(ak, serde_json::Value::String(av));
    }
    let headers_json = serde_json::to_string_pretty(&serde_json::Value::Object(headers))
        .unwrap_or_else(|_| "{}".to_string());
    let data_line = match &req.body {
        RequestBody::Json(s)
        | RequestBody::Text(s)
        | RequestBody::Xml(s)
        | RequestBody::Html(s) => {
            format!("data = {s:?}\n")
        }
        _ => "data = None\n".to_string(),
    };
    format!(
        "import requests\n\nheaders = {headers_json}\n{data_line}response = requests.request({:?}, {url:?}, headers=headers, data=data)\nprint(response.status_code, response.text)\n",
        req.method.as_str()
    )
}
