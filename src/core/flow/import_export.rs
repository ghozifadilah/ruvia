use std::collections::HashSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::core::flow::{validate_flow, Flow, FlowValidationReport};
use crate::errors::AppError;

pub const RUVIA_FLOW_FORMAT: &str = "ruvia_flow_v1";
pub const RUVIA_FLOW_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlowExportBundle {
    pub format: String,
    pub schema_version: u32,
    pub exported_at: DateTime<Utc>,
    pub secrets_redacted: bool,
    pub flow: Flow,
}

#[derive(Debug, Clone)]
pub struct FlowImportReport {
    pub flow: Flow,
    pub validation: FlowValidationReport,
    pub warnings: Vec<String>,
}

/// Export a flow to documented Ruvia Flow JSON format.
/// Never exports secret default values unless `include_secrets` is explicitly `true`.
pub fn export_flow_json(flow: &Flow, include_secrets: bool) -> Result<String, AppError> {
    let mut cloned = flow.clone();
    if !include_secrets {
        for var in &mut cloned.variables {
            if var.is_secret {
                var.default_value.clear();
            }
        }
    }
    let bundle = FlowExportBundle {
        format: RUVIA_FLOW_FORMAT.to_string(),
        schema_version: RUVIA_FLOW_SCHEMA_VERSION,
        exported_at: Utc::now(),
        secrets_redacted: !include_secrets,
        flow: cloned,
    };
    serde_json::to_string_pretty(&bundle).map_err(Into::into)
}

/// Import a documented Ruvia Flow JSON bundle into `workspace_id`, validating graph & request references.
pub fn import_flow_json(
    raw: &str,
    workspace_id: &str,
    known_request_ids: &HashSet<String>,
) -> Result<FlowImportReport, AppError> {
    let bundle: FlowExportBundle = serde_json::from_str(raw)
        .map_err(|e| AppError::CorruptImport(format!("Invalid Ruvia Flow JSON: {e}")))?;
    if bundle.format != RUVIA_FLOW_FORMAT {
        return Err(AppError::UnsupportedFormat(format!(
            "Unsupported flow format '{}' (expected '{RUVIA_FLOW_FORMAT}').",
            bundle.format
        )));
    }
    if bundle.schema_version > RUVIA_FLOW_SCHEMA_VERSION {
        return Err(AppError::UnsupportedFormat(format!(
            "Unsupported flow schema version {} (max supported: {RUVIA_FLOW_SCHEMA_VERSION}).",
            bundle.schema_version
        )));
    }

    let now = Utc::now();
    let mut flow = bundle.flow;
    flow.id = Uuid::new_v4().to_string();
    flow.workspace_id = workspace_id.to_string();
    flow.created_at = now;
    flow.updated_at = now;

    let validation = validate_flow(&flow, known_request_ids);
    let mut warnings = Vec::new();
    if bundle.secrets_redacted
        && flow
            .variables
            .iter()
            .any(|v| v.is_secret && v.default_value.is_empty())
    {
        warnings.push(
            "Secret flow variable values were redacted on export; supply them before running."
                .to_string(),
        );
    }
    for issue in &validation.issues {
        warnings.push(issue.message.clone());
    }

    Ok(FlowImportReport {
        flow,
        validation,
        warnings,
    })
}
