pub mod curl;
pub mod har;
pub mod native;
pub mod openapi;
pub mod postman;

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::config::MAX_IMPORT_BYTES;
use crate::core::collection::CollectionTree;
use crate::core::environment::Environment;
use crate::errors::AppError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImportFormat {
    Har,
    PostmanCollectionV21,
    PostmanEnvironment,
    OpenApi,
    Curl,
    NativeBackup,
}

impl ImportFormat {
    pub fn label(self) -> &'static str {
        match self {
            Self::Har => "HAR Archive (.har)",
            Self::PostmanCollectionV21 => "Postman Collection v2.1",
            Self::PostmanEnvironment => "Postman Environment",
            Self::OpenApi => "OpenAPI 3.0 / 3.1",
            Self::Curl => "cURL Command",
            Self::NativeBackup => "Ruvia Backup",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    PostmanCollectionV21,
    PostmanEnvironment,
    OpenApiJson,
    OpenApiYaml,
    Har,
    NativeBackup,
    Curl,
}

impl ExportFormat {
    pub fn label(self) -> &'static str {
        match self {
            Self::PostmanCollectionV21 => "Postman Collection v2.1 (.json)",
            Self::PostmanEnvironment => "Postman Environment (.json)",
            Self::OpenApiJson => "OpenAPI 3.0 JSON (.json)",
            Self::OpenApiYaml => "OpenAPI 3.0 YAML (.yaml)",
            Self::Har => "HAR 1.2 Archive (.har)",
            Self::NativeBackup => "Ruvia Backup (.json)",
            Self::Curl => "cURL Command (.sh)",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Har => "har",
            Self::OpenApiYaml => "yaml",
            Self::Curl => "sh",
            _ => "json",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ImportOptions {
    pub group_har_by_host: bool,
    pub target_workspace_id: String,
    pub collection_name_override: Option<String>,
}

impl ImportOptions {
    pub fn new(workspace_id: impl Into<String>) -> Self {
        Self {
            group_har_by_host: true,
            target_workspace_id: workspace_id.into(),
            collection_name_override: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ImportBundle {
    pub collections: Vec<CollectionTree>,
    pub environments: Vec<Environment>,
    pub warnings: Vec<String>,
    pub detected_format: ImportFormat,
    pub source_summary: String,
}

impl ImportBundle {
    pub fn total_folders(&self) -> usize {
        self.collections.iter().map(|c| c.folders.len()).sum()
    }

    pub fn total_requests(&self) -> usize {
        self.collections.iter().map(|c| c.requests.len()).sum()
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ExportOptions {
    pub redact_secrets: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            redact_secrets: true,
        }
    }
}

/// Detect the import format from an optional filename and leading sample bytes.
pub fn detect_format(
    filename: Option<&str>,
    content_preview: &str,
) -> Result<ImportFormat, AppError> {
    let ext = filename
        .and_then(|n| Path::new(n).extension())
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());

    let trimmed = content_preview.trim_start_matches('\u{feff}').trim_start();

    if ext.as_deref() == Some("har") {
        return Ok(ImportFormat::Har);
    }

    if trimmed.to_ascii_lowercase().starts_with("curl ") || trimmed.eq_ignore_ascii_case("curl") {
        return Ok(ImportFormat::Curl);
    }

    if trimmed.starts_with('{') {
        let head = &trimmed[..trimmed.len().min(4096)];
        if head.contains("\"ruvia_backup\"") || head.contains("\"rustapi_studio_backup\"") {
            return Ok(ImportFormat::NativeBackup);
        }
        if head.contains("\"_postman_variable_scope\"") {
            return Ok(ImportFormat::PostmanEnvironment);
        }
        if head.contains("getpostman.com/json/collection")
            || head.contains("schema.postman.com/json/collection")
        {
            return Ok(ImportFormat::PostmanCollectionV21);
        }
        if head.contains("\"log\"") && head.contains("\"entries\"") {
            return Ok(ImportFormat::Har);
        }
        if head.contains("\"openapi\"") || head.contains("\"swagger\"") {
            return Ok(ImportFormat::OpenApi);
        }
        if head.contains("\"info\"") && head.contains("\"item\"") {
            return Ok(ImportFormat::PostmanCollectionV21);
        }
    }

    if matches!(ext.as_deref(), Some("yaml") | Some("yml"))
        || trimmed.starts_with("openapi:")
        || trimmed.starts_with("swagger:")
    {
        return Ok(ImportFormat::OpenApi);
    }

    Err(AppError::UnsupportedFormat(
        "Could not recognize input format automatically".to_string(),
    ))
}

/// Import directly from a file path using streaming read for large HAR archives.
pub fn import_from_file(path: &Path, options: &ImportOptions) -> Result<ImportBundle, AppError> {
    let meta = fs::metadata(path)?;
    if meta.len() > MAX_IMPORT_BYTES {
        return Err(AppError::ImportTooLarge {
            max_bytes: MAX_IMPORT_BYTES,
            actual_bytes: meta.len(),
        });
    }

    let filename = path.file_name().and_then(|n| n.to_str());
    let file_stem = path.file_stem().and_then(|n| n.to_str());

    // Read a small prefix to detect format without loading a 24 MB HAR into a String unnecessarily.
    let mut prefix_buf = vec![0u8; 4096];
    let n = {
        use std::io::Read;
        let mut f = fs::File::open(path)?;
        f.read(&mut prefix_buf)?
    };
    let preview = String::from_utf8_lossy(&prefix_buf[..n]);
    let format = detect_format(filename, &preview)?;

    match format {
        ImportFormat::Har => har::import_har_file(path, file_stem, options),
        _ => {
            let text = fs::read_to_string(path)?;
            import_from_str(Some(format), filename, &text, options)
        }
    }
}

/// Import from an in-memory string (used for Paste workflow and tests).
pub fn import_from_str(
    explicit_format: Option<ImportFormat>,
    filename: Option<&str>,
    content: &str,
    options: &ImportOptions,
) -> Result<ImportBundle, AppError> {
    if content.len() as u64 > MAX_IMPORT_BYTES {
        return Err(AppError::ImportTooLarge {
            max_bytes: MAX_IMPORT_BYTES,
            actual_bytes: content.len() as u64,
        });
    }
    let format = match explicit_format {
        Some(f) => f,
        None => detect_format(filename, content)?,
    };
    let stem = filename
        .and_then(|n| Path::new(n).file_stem())
        .and_then(|s| s.to_str());

    match format {
        ImportFormat::Har => har::import_har_str(content, stem, options),
        ImportFormat::PostmanCollectionV21 => postman::import_postman_collection(content, options),
        ImportFormat::PostmanEnvironment => postman::import_postman_environment(content, options),
        ImportFormat::OpenApi => openapi::import_openapi(content, options),
        ImportFormat::Curl => curl::import_curl_bundle(content, options),
        ImportFormat::NativeBackup => native::import_native_backup(content, options),
    }
}

/// Count secrets present across collections and environments so the UI can warn before export.
pub fn count_secrets(trees: &[CollectionTree], envs: &[Environment]) -> usize {
    let mut count = 0usize;
    for t in trees {
        count += t
            .collection
            .variables
            .iter()
            .filter(|v| v.is_secret && !v.effective_value().is_empty())
            .count();
        if t.collection
            .default_auth
            .as_ref()
            .is_some_and(|a| a.has_secret())
        {
            count += 1;
        }
        for req in &t.requests {
            if req.auth.has_secret() {
                count += 1;
            }
            count += req
                .headers
                .iter()
                .filter(|h| {
                    crate::security::is_sensitive_header(&h.key)
                        && !h.value.is_empty()
                        && h.value != "[REDACTED]"
                })
                .count();
        }
    }
    for env in envs {
        count += env
            .variables
            .iter()
            .filter(|v| v.is_secret && !v.effective_value().is_empty())
            .count();
    }
    count
}

/// Apply secret redaction to a cloned `CollectionTree` before export.
pub fn redact_collection_tree(tree: &CollectionTree) -> CollectionTree {
    let mut copy = tree.clone();
    for v in &mut copy.collection.variables {
        if v.is_secret {
            v.initial_value.clear();
            v.current_value.clear();
        }
    }
    if let Some(auth) = &copy.collection.default_auth {
        copy.collection.default_auth = Some(auth.redacted());
    }
    for h in &mut copy.collection.default_headers {
        if crate::security::is_sensitive_header(&h.key) {
            h.value = "[REDACTED]".to_string();
        }
    }
    for req in &mut copy.requests {
        req.auth = req.auth.redacted();
        for h in &mut req.headers {
            if crate::security::is_sensitive_header(&h.key) {
                h.value = "[REDACTED]".to_string();
            }
        }
    }
    copy
}

/// Apply secret redaction to a cloned `Environment` before export.
pub fn redact_environment(env: &Environment) -> Environment {
    let mut copy = env.clone();
    for v in &mut copy.variables {
        if v.is_secret {
            v.initial_value.clear();
            v.current_value.clear();
        }
    }
    copy
}
