//! Native Ruvia-only `.ruviaflow` Flow package import/export.
//!
//! Strictly supports Ruvia's native `ruvia-flow` package format ONLY.
//! Rejects Postman Flows, Insomnia, Bruno, YAML, and generic workflow JSON files cleanly.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::core::collection::CollectionTree;
use crate::core::environment::Environment;
use crate::core::flow::schema::parse_and_validate_schema;
use crate::core::flow::{
    is_likely_secret_key, validate_flow, Flow, FlowNodeKind, FlowSchemaDefinition,
    FlowValidationReport,
};
use crate::core::request::{ApiRequest, AuthConfig, RequestBody};
use crate::errors::AppError;
use crate::mcp::redaction::is_sensitive_query_param;
use crate::security::is_sensitive_header;

pub const RUVIA_FLOW_PACKAGE_FORMAT: &str = "ruvia-flow";
pub const RUVIA_FLOW_PACKAGE_VERSION: u32 = 1;
pub const MAX_FLOW_PACKAGE_BYTES: usize = 10 * 1024 * 1024; // 10 MiB

pub const UNSUPPORTED_FLOW_PACKAGE_MSG: &str =
    "This file is not a supported Ruvia Flow package. Ruvia imports and exports native .ruviaflow files only.";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportedByInfo {
    pub application: String,
    pub version: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ExportedEnvironmentRef {
    pub name: String,
    #[serde(default)]
    pub variable_names: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FlowPackageDependencies {
    #[serde(default)]
    pub requests: Vec<ApiRequest>,
    #[serde(default)]
    pub schemas: Vec<FlowSchemaDefinition>,
    #[serde(default)]
    pub environment: Option<ExportedEnvironmentRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuviaFlowPackage {
    pub format: String,
    pub format_version: u32,
    pub exported_by: ExportedByInfo,
    pub exported_at: DateTime<Utc>,
    #[serde(default)]
    pub secrets_excluded: bool,
    pub flow: Flow,
    #[serde(default)]
    pub dependencies: FlowPackageDependencies,
}

#[derive(Debug, Clone)]
pub struct FlowExportOptions {
    pub include_sanitized_requests: bool,
    pub include_dataset: bool,
    pub include_environment_structure: bool,
}

impl Default for FlowExportOptions {
    fn default() -> Self {
        Self {
            include_sanitized_requests: true,
            include_dataset: false,
            include_environment_structure: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct FlowExportPreview {
    pub flow_name: String,
    pub node_count: usize,
    pub setup_count: usize,
    pub teardown_count: usize,
    pub schema_count: usize,
    pub dataset_row_count: usize,
    pub referenced_request_count: usize,
    pub missing_request_refs: Vec<String>,
    pub excluded_secret_count: usize,
}

#[derive(Debug, Clone)]
pub struct FlowPackageInspection {
    pub package: RuviaFlowPackage,
    pub referenced_request_ids: Vec<(String, String)>,
    pub bundled_request_ids: HashSet<String>,
    pub unresolved_request_ids: Vec<String>,
    pub security_warnings: Vec<String>,
    pub schema_warnings: Vec<String>,
    pub has_name_conflict: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FlowImportConflictPolicy {
    #[default]
    CreateUniqueCopy,
    ReplaceExisting,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestDependencyAction {
    /// Import sanitized copy into target collection (remapping node reference to new UUID).
    ImportSanitizedCopy,
    /// Map to an existing local saved request UUID.
    MapToExisting(String),
    /// Keep unbound (user will map later in Inspector).
    LeaveUnbound,
}

#[derive(Debug, Clone)]
pub struct FlowImportOptions {
    pub conflict_policy: FlowImportConflictPolicy,
    pub override_name: Option<String>,
    pub target_collection_id: Option<String>,
    pub request_mappings: HashMap<String, RequestDependencyAction>,
}

impl Default for FlowImportOptions {
    fn default() -> Self {
        Self {
            conflict_policy: FlowImportConflictPolicy::CreateUniqueCopy,
            override_name: None,
            target_collection_id: None,
            request_mappings: HashMap::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct MaterializedFlowImport {
    pub flow: Flow,
    pub new_requests: Vec<ApiRequest>,
    pub validation: FlowValidationReport,
    pub warnings: Vec<String>,
}

/// Collect all request IDs referenced by main flow nodes + setup + teardown steps.
pub fn collect_referenced_requests(flow: &Flow) -> Vec<(String, String)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for node in &flow.nodes {
        if let FlowNodeKind::Request(cfg) = &node.kind {
            if let Some(ref rid) = cfg.request_id {
                if !rid.trim().is_empty() && seen.insert(rid.clone()) {
                    let lbl = if cfg.cached_request_name.is_empty() {
                        node.name.clone()
                    } else {
                        cfg.cached_request_name.clone()
                    };
                    out.push((rid.clone(), lbl));
                }
            }
        }
    }
    for step in flow.setup_steps.iter().chain(flow.teardown_steps.iter()) {
        if let Some(ref rid) = step.request_id {
            if !rid.trim().is_empty() && seen.insert(rid.clone()) {
                let lbl = if step.cached_request_name.is_empty() {
                    step.name.clone()
                } else {
                    step.cached_request_name.clone()
                };
                out.push((rid.clone(), lbl));
            }
        }
    }
    out
}

/// Build an export preview showing dependencies, counts, and excluded secrets.
pub fn preview_flow_export(flow: &Flow, collections: &[CollectionTree]) -> FlowExportPreview {
    let req_map: HashMap<String, &ApiRequest> = collections
        .iter()
        .flat_map(|c| c.requests.iter().map(|r| (r.id.clone(), r)))
        .collect();
    let refs = collect_referenced_requests(flow);
    let mut missing = Vec::new();
    for (rid, label) in &refs {
        if !req_map.contains_key(rid) {
            missing.push(format!("{label} ({rid})"));
        }
    }
    let excluded_secret_count = flow.variables.iter().filter(|v| v.is_secret).count()
        + flow.dataset.columns.iter().filter(|c| c.is_secret).count();

    FlowExportPreview {
        flow_name: flow.name.clone(),
        node_count: flow.nodes.len(),
        setup_count: flow.setup_steps.len(),
        teardown_count: flow.teardown_steps.len(),
        schema_count: flow.schemas.len(),
        dataset_row_count: flow.dataset.rows.len(),
        referenced_request_count: refs.len(),
        missing_request_refs: missing,
        excluded_secret_count,
    }
}

/// Serialize a Flow into a strictly sanitized native `.ruviaflow` JSON package.
/// Guarantees zero secret variable defaults, auth credentials, cookies, or secret dataset values.
pub fn export_ruviaflow_package(
    flow: &Flow,
    collections: &[CollectionTree],
    active_env: Option<&Environment>,
    options: &FlowExportOptions,
) -> Result<String, AppError> {
    let mut sanitized_flow = flow.clone();

    // Strip all secret variable defaults and clear transient breakpoint flags if desired (keep breakpoints per spec).
    for var in &mut sanitized_flow.variables {
        if var.is_secret {
            var.default_value.clear();
        }
    }

    // Sanitize flow-local request overrides on all Request nodes and setup/teardown steps.
    for node in &mut sanitized_flow.nodes {
        if let FlowNodeKind::Request(ref mut cfg) = node.kind {
            cfg.overrides.strip_secrets();
        }
    }
    for step in sanitized_flow
        .setup_steps
        .iter_mut()
        .chain(sanitized_flow.teardown_steps.iter_mut())
    {
        step.overrides.strip_secrets();
    }

    // Handle dataset exclusion or secret column stripping.
    if !options.include_dataset {
        sanitized_flow.dataset.rows.clear();
    } else {
        let secret_cols: HashSet<String> = sanitized_flow
            .dataset
            .columns
            .iter()
            .filter(|c| c.is_secret || crate::core::flow::is_likely_secret_key(&c.name))
            .map(|c| c.name.clone())
            .collect();
        for row in &mut sanitized_flow.dataset.rows {
            for col in &secret_cols {
                row.values.remove(col);
            }
        }
    }

    // Sanitized request dependencies (never includes auth tokens/passwords/sensitive headers).
    let req_map: HashMap<String, &ApiRequest> = collections
        .iter()
        .flat_map(|c| c.requests.iter().map(|r| (r.id.clone(), r)))
        .collect();
    let mut bundled_requests = Vec::new();
    if options.include_sanitized_requests {
        for (rid, _) in collect_referenced_requests(flow) {
            if let Some(req) = req_map.get(&rid) {
                bundled_requests.push(sanitize_request_for_package(req));
            }
        }
    }

    let env_ref = if options.include_environment_structure {
        active_env.map(|env| ExportedEnvironmentRef {
            name: env.name.clone(),
            variable_names: env
                .variables
                .iter()
                .filter(|v| v.enabled && !v.key.trim().is_empty())
                .map(|v| v.key.clone())
                .collect(),
        })
    } else {
        None
    };

    let package = RuviaFlowPackage {
        format: RUVIA_FLOW_PACKAGE_FORMAT.to_string(),
        format_version: RUVIA_FLOW_PACKAGE_VERSION,
        exported_by: ExportedByInfo {
            application: crate::config::APP_NAME.to_string(),
            version: crate::config::APP_VERSION.to_string(),
        },
        exported_at: Utc::now(),
        secrets_excluded: true,
        flow: sanitized_flow,
        dependencies: FlowPackageDependencies {
            requests: bundled_requests,
            schemas: flow.schemas.clone(),
            environment: env_ref,
        },
    };

    let serialized = serde_json::to_string_pretty(&package)?;

    // Post-serialization defense-in-depth check: verify no known secret value leaked.
    for secret in flow.secret_values() {
        if secret.len() >= 4 && serialized.contains(&secret) {
            return Err(AppError::Validation(
                "Export aborted: detected unredacted secret value in serialized package."
                    .to_string(),
            ));
        }
    }

    Ok(serialized)
}

/// Atomically write a `.ruviaflow` package to disk (write temp sibling -> rename).
pub fn write_ruviaflow_atomic(path: &Path, content: &str) -> Result<(), AppError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("flow.ruviaflow");
    let tmp_path = parent.join(format!(".{file_name}.{}.tmp", Uuid::new_v4()));
    std::fs::write(&tmp_path, content.as_bytes())?;
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
    if let Err(e) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e.into());
    }
    Ok(())
}

/// Parse, strictly validate, and inspect a `.ruviaflow` package without mutating any local state
/// or executing any requests/scripts.
pub fn inspect_ruviaflow_package(
    raw: &str,
    existing_flow_names: &HashSet<String>,
    known_request_ids: &HashSet<String>,
) -> Result<FlowPackageInspection, AppError> {
    if raw.len() > MAX_FLOW_PACKAGE_BYTES {
        return Err(AppError::ImportTooLarge {
            max_bytes: MAX_FLOW_PACKAGE_BYTES as u64,
            actual_bytes: raw.len() as u64,
        });
    }

    let val: serde_json::Value = serde_json::from_str(raw)
        .map_err(|_| AppError::UnsupportedFormat(UNSUPPORTED_FLOW_PACKAGE_MSG.to_string()))?;
    let Some(obj) = val.as_object() else {
        return Err(AppError::UnsupportedFormat(
            UNSUPPORTED_FLOW_PACKAGE_MSG.to_string(),
        ));
    };

    // Strict native format check (reject Postman, Insomnia, Bruno, generic JSON workflows!).
    let fmt = obj.get("format").and_then(serde_json::Value::as_str);
    if fmt != Some(RUVIA_FLOW_PACKAGE_FORMAT) {
        return Err(AppError::UnsupportedFormat(
            UNSUPPORTED_FLOW_PACKAGE_MSG.to_string(),
        ));
    }
    let Some(ver) = obj
        .get("format_version")
        .and_then(serde_json::Value::as_u64)
    else {
        return Err(AppError::CorruptImport(
            "Missing or invalid 'format_version' in .ruviaflow package.".to_string(),
        ));
    };
    if ver == 0 || ver > RUVIA_FLOW_PACKAGE_VERSION as u64 {
        return Err(AppError::UnsupportedFormat(format!(
            "Unsupported .ruviaflow format_version {ver} (this version of Ruvia supports format_version 1)."
        )));
    }

    let package: RuviaFlowPackage = serde_json::from_value(val)
        .map_err(|e| AppError::CorruptImport(format!("Malformed .ruviaflow package: {e}")))?;

    let refs = collect_referenced_requests(&package.flow);
    let bundled_ids: HashSet<String> = package
        .dependencies
        .requests
        .iter()
        .map(|r| r.id.clone())
        .collect();

    let mut unresolved = Vec::new();
    for (rid, _) in &refs {
        if !known_request_ids.contains(rid) && !bundled_ids.contains(rid) {
            unresolved.push(rid.clone());
        }
    }

    let mut security_warnings = Vec::new();
    if package
        .flow
        .variables
        .iter()
        .any(|v| v.is_secret && v.default_value.is_empty())
    {
        security_warnings.push(
            "Secret flow variable values were excluded on export; supply them before running."
                .to_string(),
        );
    }
    if !package.flow.teardown_steps.is_empty() {
        security_warnings.push(format!(
            "Flow contains {} teardown step(s); review cleanup actions before running.",
            package.flow.teardown_steps.len()
        ));
    }

    let mut schema_warnings = Vec::new();
    for s in package
        .flow
        .schemas
        .iter()
        .chain(package.dependencies.schemas.iter())
    {
        if let Err(err) = parse_and_validate_schema(&s.schema_json) {
            schema_warnings.push(format!("Schema '{}' is invalid: {err}", s.name));
        }
    }

    let has_name_conflict = existing_flow_names.contains(&package.flow.name);

    Ok(FlowPackageInspection {
        package,
        referenced_request_ids: refs,
        bundled_request_ids: bundled_ids,
        unresolved_request_ids: unresolved,
        security_warnings,
        schema_warnings,
        has_name_conflict,
    })
}

/// Materialize an inspected `.ruviaflow` package into a ready-to-save Flow + optional sanitized
/// request copies, remapping UUIDs safely so existing local data is never silently overwritten.
pub fn materialize_ruviaflow_import(
    inspection: &FlowPackageInspection,
    workspace_id: &str,
    existing_flow_names: &HashSet<String>,
    known_request_ids: &HashSet<String>,
    options: &FlowImportOptions,
) -> MaterializedFlowImport {
    let now = Utc::now();
    let mut flow = inspection.package.flow.clone();
    flow.workspace_id = workspace_id.to_string();
    flow.created_at = now;
    flow.updated_at = now;

    // Merge any schemas provided under dependencies.schemas if not already in flow.schemas.
    for dep_schema in &inspection.package.dependencies.schemas {
        if !flow.schemas.iter().any(|s| s.id == dep_schema.id) {
            flow.schemas.push(dep_schema.clone());
        }
    }

    // Conflict resolution & safe unique naming
    let desired_name = options
        .override_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&flow.name)
        .to_string();

    if options.conflict_policy == FlowImportConflictPolicy::CreateUniqueCopy {
        flow.id = Uuid::new_v4().to_string();
        flow.name = make_unique_name(&desired_name, existing_flow_names);

        // Remap internal node IDs, edge IDs, and node references inside edges & flow assertions!
        let mut node_id_map: HashMap<String, String> = HashMap::new();
        for node in &mut flow.nodes {
            let new_id = Uuid::new_v4().to_string();
            node_id_map.insert(node.id.clone(), new_id.clone());
            node.id = new_id;
        }
        for edge in &mut flow.edges {
            edge.id = Uuid::new_v4().to_string();
            if let Some(mapped) = node_id_map.get(&edge.source_node_id) {
                edge.source_node_id = mapped.clone();
            }
            if let Some(mapped) = node_id_map.get(&edge.target_node_id) {
                edge.target_node_id = mapped.clone();
            }
        }
        for rule in &mut flow.assertions {
            rule.id = Uuid::new_v4().to_string();
            match &mut rule.assertion {
                crate::core::flow::FlowAssertion::NodeSucceeded { node_id }
                | crate::core::flow::FlowAssertion::NodeStatusEquals { node_id, .. }
                | crate::core::flow::FlowAssertion::NodeOutputEquals { node_id, .. } => {
                    if let Some(mapped) = node_id_map.get(node_id) {
                        *node_id = mapped.clone();
                    }
                }
                _ => {}
            }
        }
        // Remap schema IDs inside flow.schemas and node assertions.
        let mut schema_id_map: HashMap<String, String> = HashMap::new();
        for s in &mut flow.schemas {
            let new_sid = Uuid::new_v4().to_string();
            schema_id_map.insert(s.id.clone(), new_sid.clone());
            s.id = new_sid;
        }
        for node in &mut flow.nodes {
            if let FlowNodeKind::Request(ref mut cfg) = node.kind {
                for a in &mut cfg.assertions {
                    if let crate::core::flow::NodeAssertion::JsonSchemaValid {
                        schema_id: Some(ref mut sid),
                        ..
                    } = a.assertion
                    {
                        if let Some(mapped) = schema_id_map.get(sid) {
                            *sid = mapped.clone();
                        }
                    }
                }
            }
        }
    } else {
        flow.name = desired_name;
    }

    // Resolve request dependencies (never silently overwrite an existing request!)
    let bundled_by_id: HashMap<String, &ApiRequest> = inspection
        .package
        .dependencies
        .requests
        .iter()
        .map(|r| (r.id.clone(), r))
        .collect();

    let mut req_id_remaps: HashMap<String, Option<String>> = HashMap::new();
    let mut new_requests = Vec::new();
    let mut warnings = inspection.security_warnings.clone();
    warnings.extend(inspection.schema_warnings.clone());

    for (orig_id, _lbl) in &inspection.referenced_request_ids {
        let action = options
            .request_mappings
            .get(orig_id)
            .cloned()
            .unwrap_or_else(|| {
                if known_request_ids.contains(orig_id) {
                    RequestDependencyAction::MapToExisting(orig_id.clone())
                } else if bundled_by_id.contains_key(orig_id) {
                    RequestDependencyAction::ImportSanitizedCopy
                } else {
                    RequestDependencyAction::LeaveUnbound
                }
            });

        match action {
            RequestDependencyAction::MapToExisting(target_id) => {
                req_id_remaps.insert(orig_id.clone(), Some(target_id));
            }
            RequestDependencyAction::ImportSanitizedCopy => {
                if let Some(bundled) = bundled_by_id.get(orig_id) {
                    let mut copy = sanitize_request_for_package(bundled);
                    copy.id = Uuid::new_v4().to_string();
                    copy.collection_id = options.target_collection_id.clone();
                    copy.folder_id = None;
                    copy.created_at = now;
                    copy.updated_at = now;
                    req_id_remaps.insert(orig_id.clone(), Some(copy.id.clone()));
                    new_requests.push(copy);
                } else {
                    req_id_remaps.insert(orig_id.clone(), None);
                    warnings.push(format!(
                        "Bundled request '{orig_id}' not found in package; left unbound."
                    ));
                }
            }
            RequestDependencyAction::LeaveUnbound => {
                req_id_remaps.insert(orig_id.clone(), None);
            }
        }
    }

    // Apply request ID mappings across nodes, setup, and teardown steps.
    for node in &mut flow.nodes {
        if let FlowNodeKind::Request(ref mut cfg) = node.kind {
            if let Some(orig) = cfg.request_id.clone() {
                if let Some(mapped) = req_id_remaps.get(&orig) {
                    cfg.request_id = mapped.clone();
                }
            }
        }
    }
    for step in flow
        .setup_steps
        .iter_mut()
        .chain(flow.teardown_steps.iter_mut())
    {
        if let Some(orig) = step.request_id.clone() {
            if let Some(mapped) = req_id_remaps.get(&orig) {
                step.request_id = mapped.clone();
            }
        }
    }

    let mut effective_known = known_request_ids.clone();
    for r in &new_requests {
        effective_known.insert(r.id.clone());
    }
    let validation = validate_flow(&flow, &effective_known);
    for issue in &validation.issues {
        warnings.push(issue.message.clone());
    }

    MaterializedFlowImport {
        flow,
        new_requests,
        validation,
        warnings,
    }
}

fn make_unique_name(base: &str, existing: &HashSet<String>) -> String {
    if !existing.contains(base) {
        return base.to_string();
    }
    for idx in 2..=999 {
        let candidate = format!("{base} ({idx})");
        if !existing.contains(&candidate) {
            return candidate;
        }
    }
    format!("{base} ({})", Uuid::new_v4())
}

/// Sanitize a request for safe `.ruviaflow` export/import: strip literal credentials,
/// sensitive headers, sensitive query params, and sensitive form fields while keeping
/// `{{variable}}` placeholders intact.
fn sanitize_request_for_package(req: &ApiRequest) -> ApiRequest {
    let mut clean = req.clone();
    let preserve_or_clear = |v: &str| {
        if v.trim().starts_with("{{") && v.trim().ends_with("}}") {
            v.to_string()
        } else {
            String::new()
        }
    };

    for h in &mut clean.headers {
        if is_sensitive_header(&h.key) || is_likely_secret_key(&h.key) {
            h.value = preserve_or_clear(&h.value);
        }
    }
    for p in &mut clean.params {
        if is_sensitive_query_param(&p.key) || is_likely_secret_key(&p.key) {
            p.value = preserve_or_clear(&p.value);
        }
    }
    clean.auth = match clean.auth {
        AuthConfig::None => AuthConfig::None,
        AuthConfig::Basic { username, password } => AuthConfig::Basic {
            username,
            password: preserve_or_clear(&password),
        },
        AuthConfig::Bearer { token } => AuthConfig::Bearer {
            token: preserve_or_clear(&token),
        },
        AuthConfig::ApiKey {
            key,
            value,
            location,
        } => AuthConfig::ApiKey {
            key,
            value: preserve_or_clear(&value),
            location,
        },
        AuthConfig::OAuth2 {
            access_token,
            header_prefix,
        } => AuthConfig::OAuth2 {
            access_token: preserve_or_clear(&access_token),
            header_prefix,
        },
        AuthConfig::CustomHeader { name, value } => AuthConfig::CustomHeader {
            name,
            value: preserve_or_clear(&value),
        },
    };
    match &mut clean.body {
        RequestBody::FormUrlEncoded(items) => {
            for item in items {
                if is_likely_secret_key(&item.key) {
                    item.value = preserve_or_clear(&item.value);
                }
            }
        }
        RequestBody::Multipart(fields) => {
            for field in fields {
                if !field.is_file && is_likely_secret_key(&field.key) {
                    field.value = preserve_or_clear(&field.value);
                }
            }
        }
        RequestBody::None
        | RequestBody::Json(_)
        | RequestBody::Text(_)
        | RequestBody::Xml(_)
        | RequestBody::Html(_)
        | RequestBody::BinaryFile { .. } => {}
    }
    clean
}
