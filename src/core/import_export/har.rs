use std::collections::BTreeMap;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::core::collection::{Collection, CollectionTree, Folder};
use crate::core::import_export::{ImportBundle, ImportFormat, ImportOptions};
use crate::core::request::{
    extract_host, parse_query_params_from_url, parse_query_string, ApiRequest, HttpMethod,
    KeyValuePair, MultipartField, RequestBody,
};
use crate::errors::AppError;

// Typed serde structures intentionally OMIT `entry.response`, `cache`, and `timings`
// so serde skips 20+ MB of response payload during streaming BufReader parsing.

#[derive(Debug, Deserialize)]
struct HarImportFile {
    log: HarImportLog,
}

#[derive(Debug, Deserialize)]
struct HarImportLog {
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    creator: Option<HarCreator>,
    #[serde(default)]
    entries: Vec<HarImportEntry>,
}

#[derive(Debug, Deserialize, Serialize)]
struct HarCreator {
    #[serde(default)]
    name: String,
    #[serde(default)]
    version: String,
}

#[derive(Debug, Deserialize)]
struct HarImportEntry {
    #[serde(default)]
    comment: Option<String>,
    request: HarImportRequest,
}

#[derive(Debug, Deserialize)]
struct HarImportRequest {
    #[serde(default)]
    method: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    cookies: Vec<HarNameValue>,
    #[serde(default)]
    headers: Vec<HarNameValue>,
    #[serde(rename = "queryString", default)]
    query_string: Vec<HarNameValue>,
    #[serde(rename = "postData", default)]
    post_data: Option<HarPostData>,
}

#[derive(Debug, Deserialize, Serialize)]
struct HarNameValue {
    #[serde(default)]
    name: String,
    #[serde(default)]
    value: String,
}

#[derive(Debug, Deserialize, Serialize)]
struct HarPostData {
    #[serde(rename = "mimeType", default)]
    mime_type: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    params: Option<Vec<HarPostParam>>,
}

#[derive(Debug, Deserialize, Serialize)]
struct HarPostParam {
    #[serde(default)]
    name: String,
    #[serde(default)]
    value: Option<String>,
    #[serde(rename = "fileName", default)]
    file_name: Option<String>,
    #[serde(rename = "contentType", default)]
    content_type: Option<String>,
}

/// Stream-parse a `.har` file from disk without loading huge response payloads into memory.
pub fn import_har_file(
    path: &Path,
    collection_name_hint: Option<&str>,
    options: &ImportOptions,
) -> Result<ImportBundle, AppError> {
    let file = File::open(path)?;
    let reader = BufReader::with_capacity(64 * 1024, file);
    let har: HarImportFile = serde_json::from_reader(reader)
        .map_err(|e| AppError::CorruptImport(format!("invalid HAR JSON: {e}")))?;
    build_har_bundle(har, collection_name_hint, options)
}

/// Parse HAR content from an in-memory string (used for Paste workflow and round-trip tests).
pub fn import_har_str(
    content: &str,
    collection_name_hint: Option<&str>,
    options: &ImportOptions,
) -> Result<ImportBundle, AppError> {
    let har: HarImportFile = serde_json::from_str(content.trim_start_matches('\u{feff}'))
        .map_err(|e| AppError::CorruptImport(format!("invalid HAR JSON: {e}")))?;
    build_har_bundle(har, collection_name_hint, options)
}

fn build_har_bundle(
    har: HarImportFile,
    collection_name_hint: Option<&str>,
    options: &ImportOptions,
) -> Result<ImportBundle, AppError> {
    let creator_name = har
        .log
        .creator
        .as_ref()
        .map(|c| c.name.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("HAR Import");

    let default_name = collection_name_hint
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(creator_name);

    let collection_name = options
        .collection_name_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default_name);

    let mut collection = Collection::new(&options.target_workspace_id, collection_name);
    let har_version = har.log.version.as_deref().unwrap_or("1.2");
    collection.description = format!("Imported from HAR {har_version} ({creator_name})");

    let mut warnings = Vec::new();
    let mut requests = Vec::with_capacity(har.log.entries.len());
    let mut request_hosts: Vec<String> = Vec::with_capacity(har.log.entries.len());
    let mut file_upload_placeholders = 0usize;
    let mut cookie_headers_added = 0usize;
    let mut missing_host_count = 0usize;

    for (idx, entry) in har.log.entries.into_iter().enumerate() {
        let req_raw = entry.request;
        let method = HttpMethod::parse(&req_raw.method);

        // Reconcile URL and queryString without duplicating parameters.
        let (base_url, inline_params) = parse_query_params_from_url(&req_raw.url);
        let params: Vec<KeyValuePair> = if !req_raw.query_string.is_empty() {
            req_raw
                .query_string
                .into_iter()
                .filter(|q| !q.name.is_empty())
                .map(|q| KeyValuePair::new(q.name, q.value))
                .collect()
        } else {
            inline_params
        };

        let mut headers: Vec<KeyValuePair> = req_raw
            .headers
            .into_iter()
            .filter(|h| !h.name.trim().is_empty())
            .map(|h| KeyValuePair::new(h.name, h.value))
            .collect();

        // Fold request.cookies into a Cookie header when no explicit Cookie header is present.
        if !req_raw.cookies.is_empty()
            && !headers.iter().any(|h| h.key.eq_ignore_ascii_case("cookie"))
        {
            let cookie_val = req_raw
                .cookies
                .into_iter()
                .filter(|c| !c.name.is_empty())
                .map(|c| format!("{}={}", c.name, c.value))
                .collect::<Vec<_>>()
                .join("; ");
            if !cookie_val.is_empty() {
                headers.push(KeyValuePair::new("Cookie", cookie_val));
                cookie_headers_added += 1;
            }
        }

        let (body, files_in_entry) = convert_post_data(req_raw.post_data);
        file_upload_placeholders += files_in_entry;

        // Derive readable request name from HAR comment, falling back to METHOD + path.
        let name = entry
            .comment
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| derive_request_name(&method, &base_url));

        let host = extract_host(&base_url).unwrap_or_else(|| {
            missing_host_count += 1;
            "Other".to_string()
        });
        request_hosts.push(host);

        let mut req = ApiRequest::new(name, method, base_url);
        req.collection_id = Some(collection.id.clone());
        req.params = params;
        req.headers = headers;
        req.body = body;
        req.sort_order = idx as i32;
        requests.push(req);
    }

    let mut folders = Vec::new();
    let unique_hosts: BTreeMap<String, usize> =
        request_hosts.iter().fold(BTreeMap::new(), |mut acc, h| {
            *acc.entry(h.clone()).or_insert(0) += 1;
            acc
        });

    if options.group_har_by_host && unique_hosts.len() > 1 {
        let mut host_to_folder = BTreeMap::new();
        for (idx, host) in unique_hosts.keys().enumerate() {
            let mut folder = Folder::new(&collection.id, None, host);
            folder.sort_order = idx as i32;
            host_to_folder.insert(host.clone(), folder.id.clone());
            folders.push(folder);
        }
        for (req, host) in requests.iter_mut().zip(request_hosts.iter()) {
            if let Some(fid) = host_to_folder.get(host) {
                req.folder_id = Some(fid.clone());
            }
        }
    }

    if file_upload_placeholders > 0 {
        warnings.push(format!(
            "{file_upload_placeholders} multipart file field(s) contain filename references only; re-select local files before sending."
        ));
    }
    if cookie_headers_added > 0 {
        warnings.push(format!(
            "Converted HAR cookie objects into Cookie headers on {cookie_headers_added} request(s)."
        ));
    }
    if missing_host_count > 0 {
        warnings.push(format!(
            "{missing_host_count} request(s) had missing or templated hosts (grouped under 'Other')."
        ));
    }
    warnings.push("HAR response payloads were skipped to keep memory usage low.".to_string());

    let summary = format!(
        "{} request(s) across {} host(s) from {}",
        requests.len(),
        unique_hosts.len(),
        creator_name
    );

    Ok(ImportBundle {
        collections: vec![CollectionTree {
            collection,
            folders,
            requests,
        }],
        environments: Vec::new(),
        warnings,
        detected_format: ImportFormat::Har,
        source_summary: summary,
    })
}

fn convert_post_data(post_data: Option<HarPostData>) -> (RequestBody, usize) {
    let Some(pd) = post_data else {
        return (RequestBody::None, 0);
    };
    let mime = pd.mime_type.trim().to_ascii_lowercase();
    let text = pd.text.unwrap_or_default();
    let params = pd.params.unwrap_or_default();

    if mime.starts_with("application/json") || mime.contains("+json") {
        if text.is_empty() {
            return (RequestBody::None, 0);
        }
        return (RequestBody::Json(text), 0);
    }

    if mime.starts_with("multipart/form-data") {
        let mut files = 0usize;
        let fields = params
            .into_iter()
            .filter(|p| !p.name.is_empty())
            .map(|p| {
                if let Some(fname) = p.file_name.filter(|s| !s.is_empty()) {
                    files += 1;
                    let mut field = MultipartField::file(p.name, fname);
                    field.content_type = p.content_type;
                    field
                } else {
                    let mut field = MultipartField::text(p.name, p.value.unwrap_or_default());
                    field.content_type = p.content_type;
                    field
                }
            })
            .collect();
        return (RequestBody::Multipart(fields), files);
    }

    if mime.starts_with("application/x-www-form-urlencoded") {
        let pairs = if !params.is_empty() {
            params
                .into_iter()
                .filter(|p| !p.name.is_empty())
                .map(|p| KeyValuePair::new(p.name, p.value.unwrap_or_default()))
                .collect()
        } else {
            parse_query_string(&text)
        };
        return (RequestBody::FormUrlEncoded(pairs), 0);
    }

    if mime.starts_with("text/xml") || mime.starts_with("application/xml") || mime.contains("+xml")
    {
        return if text.is_empty() {
            (RequestBody::None, 0)
        } else {
            (RequestBody::Xml(text), 0)
        };
    }

    if mime.starts_with("text/html") {
        return if text.is_empty() {
            (RequestBody::None, 0)
        } else {
            (RequestBody::Html(text), 0)
        };
    }

    if !text.is_empty() {
        return (RequestBody::Text(text), 0);
    }

    if !params.is_empty() {
        let pairs = params
            .into_iter()
            .filter(|p| !p.name.is_empty())
            .map(|p| KeyValuePair::new(p.name, p.value.unwrap_or_default()))
            .collect();
        return (RequestBody::FormUrlEncoded(pairs), 0);
    }

    (RequestBody::None, 0)
}

fn derive_request_name(method: &HttpMethod, url: &str) -> String {
    if let Ok(parsed) = url::Url::parse(url) {
        let path = parsed.path();
        if !path.is_empty() && path != "/" {
            return format!("{method} {path}");
        }
    }
    if url.is_empty() {
        format!("{method} Request")
    } else {
        format!("{method} {url}")
    }
}

// -----------------------------------------------------------------------------
// HAR 1.2 Export
// -----------------------------------------------------------------------------

#[derive(Serialize)]
struct HarExportFile {
    log: HarExportLog,
}

#[derive(Serialize)]
struct HarExportLog {
    version: &'static str,
    creator: HarCreator,
    entries: Vec<HarExportEntry>,
}

#[derive(Serialize)]
struct HarExportEntry {
    #[serde(rename = "startedDateTime")]
    started_date_time: String,
    time: u64,
    request: HarExportRequest,
    response: HarExportResponse,
    cache: serde_json::Value,
    timings: serde_json::Value,
    comment: String,
}

#[derive(Serialize)]
struct HarExportRequest {
    method: String,
    url: String,
    #[serde(rename = "httpVersion")]
    http_version: &'static str,
    cookies: Vec<HarNameValue>,
    headers: Vec<HarNameValue>,
    #[serde(rename = "queryString")]
    query_string: Vec<HarNameValue>,
    #[serde(rename = "postData", skip_serializing_if = "Option::is_none")]
    post_data: Option<HarPostData>,
    #[serde(rename = "headersSize")]
    headers_size: i32,
    #[serde(rename = "bodySize")]
    body_size: i32,
}

#[derive(Serialize)]
struct HarExportResponse {
    status: u16,
    #[serde(rename = "statusText")]
    status_text: &'static str,
    #[serde(rename = "httpVersion")]
    http_version: &'static str,
    cookies: Vec<HarNameValue>,
    headers: Vec<HarNameValue>,
    content: serde_json::Value,
    #[serde(rename = "redirectURL")]
    redirect_url: &'static str,
    #[serde(rename = "headersSize")]
    headers_size: i32,
    #[serde(rename = "bodySize")]
    body_size: i32,
}

/// Export a `CollectionTree` as a valid HAR 1.2 JSON string.
pub fn export_collection_to_har(tree: &CollectionTree) -> Result<String, AppError> {
    let mut entries = Vec::with_capacity(tree.requests.len());
    for req in &tree.requests {
        let query_string: Vec<HarNameValue> = req
            .params
            .iter()
            .filter(|p| p.enabled && !p.key.is_empty())
            .map(|p| HarNameValue {
                name: p.key.clone(),
                value: p.value.clone(),
            })
            .collect();

        let headers: Vec<HarNameValue> = req
            .headers
            .iter()
            .filter(|h| h.enabled && !h.key.is_empty())
            .map(|h| HarNameValue {
                name: h.key.clone(),
                value: h.value.clone(),
            })
            .collect();

        let post_data = match &req.body {
            RequestBody::None => None,
            RequestBody::Json(text) => Some(HarPostData {
                mime_type: "application/json".to_string(),
                text: Some(text.clone()),
                params: None,
            }),
            RequestBody::Text(text) => Some(HarPostData {
                mime_type: "text/plain".to_string(),
                text: Some(text.clone()),
                params: None,
            }),
            RequestBody::Xml(text) => Some(HarPostData {
                mime_type: "application/xml".to_string(),
                text: Some(text.clone()),
                params: None,
            }),
            RequestBody::Html(text) => Some(HarPostData {
                mime_type: "text/html".to_string(),
                text: Some(text.clone()),
                params: None,
            }),
            RequestBody::FormUrlEncoded(items) => Some(HarPostData {
                mime_type: "application/x-www-form-urlencoded".to_string(),
                text: None,
                params: Some(
                    items
                        .iter()
                        .filter(|p| p.enabled && !p.key.is_empty())
                        .map(|p| HarPostParam {
                            name: p.key.clone(),
                            value: Some(p.value.clone()),
                            file_name: None,
                            content_type: None,
                        })
                        .collect(),
                ),
            }),
            RequestBody::Multipart(items) => Some(HarPostData {
                mime_type: "multipart/form-data".to_string(),
                text: None,
                params: Some(
                    items
                        .iter()
                        .filter(|p| p.enabled && !p.key.is_empty())
                        .map(|p| HarPostParam {
                            name: p.key.clone(),
                            value: if p.is_file {
                                None
                            } else {
                                Some(p.value.clone())
                            },
                            file_name: if p.is_file { p.file_path.clone() } else { None },
                            content_type: p.content_type.clone(),
                        })
                        .collect(),
                ),
            }),
            RequestBody::BinaryFile { path, content_type } => Some(HarPostData {
                mime_type: content_type
                    .clone()
                    .unwrap_or_else(|| "application/octet-stream".to_string()),
                text: Some(path.clone()),
                params: None,
            }),
        };

        entries.push(HarExportEntry {
            started_date_time: Utc::now().to_rfc3339(),
            time: 0,
            request: HarExportRequest {
                method: req.method.as_str().to_string(),
                url: req.url.clone(),
                http_version: "HTTP/1.1",
                cookies: Vec::new(),
                headers,
                query_string,
                post_data,
                headers_size: -1,
                body_size: -1,
            },
            response: HarExportResponse {
                status: 0,
                status_text: "",
                http_version: "HTTP/1.1",
                cookies: Vec::new(),
                headers: Vec::new(),
                content: serde_json::json!({"size": 0, "mimeType": "text/plain", "text": ""}),
                redirect_url: "",
                headers_size: -1,
                body_size: -1,
            },
            cache: serde_json::json!({}),
            timings: serde_json::json!({"send": 0, "wait": 0, "receive": 0}),
            comment: req.name.clone(),
        });
    }

    let har = HarExportFile {
        log: HarExportLog {
            version: "1.2",
            creator: HarCreator {
                name: crate::config::APP_NAME.to_string(),
                version: crate::config::APP_VERSION.to_string(),
            },
            entries,
        },
    };
    Ok(serde_json::to_string_pretty(&har)?)
}
