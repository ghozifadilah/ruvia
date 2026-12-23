pub mod engine;
pub mod import_export;
pub mod package;
pub mod schema;
pub mod validation;

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::core::request::{ApiRequest, AuthConfig, HttpMethod, KeyValuePair, RequestBody};
use crate::core::response::ApiResponse;
use crate::security::{is_sensitive_header, mask_secret, redact_diagnostics};

pub use engine::{
    execute_flow, execute_flow_batch, preview_teardown_actions, requires_run_confirmation,
    DebugPausePhase, DebugPauseSnapshot, DebugVarRow, FlowDebugCommand, FlowExecutionEvent,
    FlowExecutionInput, FlowRuntimeContext,
};
pub use import_export::{export_flow_json, import_flow_json, FlowExportBundle, FlowImportReport};
pub use package::{
    collect_referenced_requests, export_ruviaflow_package, inspect_ruviaflow_package,
    materialize_ruviaflow_import, preview_flow_export, write_ruviaflow_atomic, FlowExportOptions,
    FlowExportPreview, FlowImportConflictPolicy, FlowImportOptions, FlowPackageInspection,
    MaterializedFlowImport, RequestDependencyAction, RuviaFlowPackage, RUVIA_FLOW_PACKAGE_FORMAT,
    RUVIA_FLOW_PACKAGE_VERSION, UNSUPPORTED_FLOW_PACKAGE_MSG,
};
pub use schema::{
    parse_and_validate_schema, validate_json_against_schema, SchemaValidationError,
    SchemaValidationOutcome, SUPPORTED_SCHEMA_DRAFT,
};
pub use validation::{
    auto_layout_flow, can_connect, flow_path_summary, validate_flow, FlowValidationReport,
    ValidationIssue, ValidationSeverity,
};

fn default_true() -> bool {
    true
}

fn default_retry_delay_ms() -> u64 {
    500
}

// -----------------------------------------------------------------------------
// Flow Definition (Persisted Configuration)
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Flow {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub nodes: Vec<FlowNode>,
    #[serde(default)]
    pub edges: Vec<FlowEdge>,
    #[serde(default)]
    pub variables: Vec<FlowVariable>,
    #[serde(default)]
    pub assertions: Vec<FlowAssertionRule>,
    #[serde(default)]
    pub settings: FlowExecutionSettings,
    /// Saved reusable JSON Schemas scoped to this flow.
    #[serde(default)]
    pub schemas: Vec<FlowSchemaDefinition>,
    /// Optional setup steps run before the main flow.
    #[serde(default)]
    pub setup_steps: Vec<FlowLifecycleStep>,
    /// Optional teardown steps run after the main flow (even on main failure).
    #[serde(default)]
    pub teardown_steps: Vec<FlowLifecycleStep>,
    /// Optional data-driven test dataset (rows & column mappings).
    #[serde(default)]
    pub dataset: FlowDataset,
    /// Iteration & repeat runner configuration.
    #[serde(default)]
    pub iteration_settings: FlowIterationSettings,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Flow {
    /// Create a new flow pre-populated with connected Start and End nodes.
    pub fn new(workspace_id: impl Into<String>, name: impl Into<String>) -> Self {
        let now = Utc::now();
        let start = FlowNode::start([60.0, 140.0]);
        let end = FlowNode::end("Completed", EndOutcome::Success, [420.0, 140.0]);
        let edge = FlowEdge::new(&start.id, EdgePort::Out, &end.id);
        Self {
            id: Uuid::new_v4().to_string(),
            workspace_id: workspace_id.into(),
            name: name.into(),
            description: String::new(),
            tags: Vec::new(),
            nodes: vec![start, end],
            edges: vec![edge],
            variables: Vec::new(),
            assertions: Vec::new(),
            settings: FlowExecutionSettings::default(),
            schemas: Vec::new(),
            setup_steps: Vec::new(),
            teardown_steps: Vec::new(),
            dataset: FlowDataset::default(),
            iteration_settings: FlowIterationSettings::default(),
            created_at: now,
            updated_at: now,
        }
    }

    /// Create an empty flow with only a Start node (useful for programmatic MCP builds).
    pub fn empty(workspace_id: impl Into<String>, name: impl Into<String>) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4().to_string(),
            workspace_id: workspace_id.into(),
            name: name.into(),
            description: String::new(),
            tags: Vec::new(),
            nodes: Vec::new(),
            edges: Vec::new(),
            variables: Vec::new(),
            assertions: Vec::new(),
            settings: FlowExecutionSettings::default(),
            schemas: Vec::new(),
            setup_steps: Vec::new(),
            teardown_steps: Vec::new(),
            dataset: FlowDataset::default(),
            iteration_settings: FlowIterationSettings::default(),
            created_at: now,
            updated_at: now,
        }
    }

    pub fn node(&self, node_id: &str) -> Option<&FlowNode> {
        self.nodes.iter().find(|n| n.id == node_id)
    }

    pub fn node_mut(&mut self, node_id: &str) -> Option<&mut FlowNode> {
        self.nodes.iter_mut().find(|n| n.id == node_id)
    }

    pub fn start_node(&self) -> Option<&FlowNode> {
        self.nodes
            .iter()
            .find(|n| matches!(n.kind, FlowNodeKind::Start))
    }

    /// Collect all non-empty secret default values defined on the flow for redaction.
    pub fn secret_values(&self) -> Vec<String> {
        self.variables
            .iter()
            .filter(|v| v.is_secret && !v.default_value.is_empty())
            .map(|v| v.default_value.clone())
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NodeBreakpoint {
    pub before: bool,
    pub after: bool,
    pub on_failure: bool,
    pub on_assertion_failure: bool,
}

impl NodeBreakpoint {
    pub fn any_enabled(&self) -> bool {
        self.before || self.after || self.on_failure || self.on_assertion_failure
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlowNode {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub position: [f32; 2],
    #[serde(default)]
    pub breakpoint: NodeBreakpoint,
    pub kind: FlowNodeKind,
}

impl FlowNode {
    pub fn start(position: [f32; 2]) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            name: "Start".to_string(),
            description: "Flow entry point".to_string(),
            enabled: true,
            position,
            breakpoint: NodeBreakpoint::default(),
            kind: FlowNodeKind::Start,
        }
    }

    pub fn request(
        name: impl Into<String>,
        request_id: Option<String>,
        cached_request_name: impl Into<String>,
        position: [f32; 2],
    ) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            name: name.into(),
            description: String::new(),
            enabled: true,
            position,
            breakpoint: NodeBreakpoint::default(),
            kind: FlowNodeKind::Request(RequestNodeConfig {
                request_id,
                cached_request_name: cached_request_name.into(),
                ..Default::default()
            }),
        }
    }

    pub fn condition(
        name: impl Into<String>,
        config: ConditionNodeConfig,
        position: [f32; 2],
    ) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            name: name.into(),
            description: String::new(),
            enabled: true,
            position,
            breakpoint: NodeBreakpoint::default(),
            kind: FlowNodeKind::Condition(config),
        }
    }

    pub fn end(name: impl Into<String>, outcome: EndOutcome, position: [f32; 2]) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            name: name.into(),
            description: String::new(),
            enabled: true,
            position,
            breakpoint: NodeBreakpoint::default(),
            kind: FlowNodeKind::End(EndNodeConfig {
                outcome,
                message: String::new(),
            }),
        }
    }

    pub fn kind_label(&self) -> &'static str {
        match self.kind {
            FlowNodeKind::Start => "Start",
            FlowNodeKind::Request(_) => "Request",
            FlowNodeKind::Condition(_) => "Condition",
            FlowNodeKind::End(_) => "End",
        }
    }

    pub fn has_input_port(&self) -> bool {
        !matches!(self.kind, FlowNodeKind::Start)
    }

    pub fn output_ports(&self) -> &'static [EdgePort] {
        match self.kind {
            FlowNodeKind::Start | FlowNodeKind::Request(_) => &[EdgePort::Out],
            FlowNodeKind::Condition(_) => &[EdgePort::True, EdgePort::False],
            FlowNodeKind::End(_) => &[],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum FlowNodeKind {
    Start,
    Request(RequestNodeConfig),
    Condition(ConditionNodeConfig),
    End(EndNodeConfig),
}

/// Flow-local request/header/params/body/auth overrides applied strictly inside this Flow
/// without ever mutating the saved request in Collections.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FlowRequestOverrides {
    pub method: Option<HttpMethod>,
    pub url: Option<String>,
    pub headers: Vec<KeyValuePair>,
    pub replace_headers: bool,
    pub params: Vec<KeyValuePair>,
    pub replace_params: bool,
    pub body: Option<RequestBody>,
    pub auth: Option<AuthConfig>,
}

impl FlowRequestOverrides {
    pub fn has_any(&self) -> bool {
        self.method.is_some()
            || self.url.as_deref().is_some_and(|s| !s.trim().is_empty())
            || !self.headers.is_empty()
            || self.replace_headers
            || !self.params.is_empty()
            || self.replace_params
            || self.body.is_some()
            || self.auth.is_some()
    }

    pub fn has_standalone_url(&self) -> bool {
        self.url.as_deref().is_some_and(|s| !s.trim().is_empty())
    }

    /// Apply flow-local overrides onto a cloned `ApiRequest` (leaving the Collection copy intact).
    pub fn apply_to(&self, base: &ApiRequest) -> ApiRequest {
        let mut req = base.clone();
        if let Some(ref m) = self.method {
            req.method = m.clone();
        }
        if let Some(ref u) = self.url {
            if !u.trim().is_empty() {
                req.url = u.clone();
            }
        }
        if self.replace_headers {
            req.headers = self.headers.clone();
        } else if !self.headers.is_empty() {
            for ov in &self.headers {
                if !ov.enabled || ov.key.trim().is_empty() {
                    continue;
                }
                if let Some(existing) = req
                    .headers
                    .iter_mut()
                    .find(|h| h.key.eq_ignore_ascii_case(ov.key.trim()))
                {
                    existing.value = ov.value.clone();
                    existing.enabled = true;
                } else {
                    req.headers.push(ov.clone());
                }
            }
        }
        if self.replace_params {
            req.params = self.params.clone();
        } else if !self.params.is_empty() {
            for ov in &self.params {
                if !ov.enabled || ov.key.trim().is_empty() {
                    continue;
                }
                if let Some(existing) = req.params.iter_mut().find(|p| p.key == ov.key.trim()) {
                    existing.value = ov.value.clone();
                    existing.enabled = true;
                } else {
                    req.params.push(ov.clone());
                }
            }
        }
        if let Some(ref body) = self.body {
            req.body = body.clone();
        }
        if let Some(ref auth) = self.auth {
            req.auth = auth.clone();
        }
        req
    }

    /// Remove sensitive credential literals before exporting a `.ruviaflow` package.
    pub fn strip_secrets(&mut self) {
        for h in &mut self.headers {
            if is_sensitive_header(&h.key) && !h.value.contains("{{") {
                h.value.clear();
            }
        }
        if let Some(ref mut auth) = self.auth {
            match auth {
                AuthConfig::Bearer { token } if !token.contains("{{") => token.clear(),
                AuthConfig::Basic { password, .. } if !password.contains("{{") => password.clear(),
                AuthConfig::ApiKey { value, .. } if !value.contains("{{") => value.clear(),
                AuthConfig::OAuth2 { access_token, .. } if !access_token.contains("{{") => {
                    access_token.clear()
                }
                AuthConfig::CustomHeader { value, .. } if !value.contains("{{") => value.clear(),
                _ => {}
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RequestNodeConfig {
    pub request_id: Option<String>,
    pub cached_request_name: String,
    pub inherit_environment: bool,
    pub inherit_auth: bool,
    pub timeout_override_ms: Option<u64>,
    pub failure_override: Option<FlowFailurePolicy>,
    /// Flow-local request/header/params/body/auth customizations (never modifies Collection).
    pub overrides: FlowRequestOverrides,
    pub assertions: Vec<NodeAssertionRule>,
    pub extractions: Vec<OutputExtraction>,
}

impl Default for RequestNodeConfig {
    fn default() -> Self {
        Self {
            request_id: None,
            cached_request_name: String::new(),
            inherit_environment: true,
            inherit_auth: true,
            timeout_override_ms: None,
            failure_override: None,
            overrides: FlowRequestOverrides::default(),
            assertions: Vec::new(),
            extractions: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ConditionOperand {
    #[default]
    LastStatus,
    LastResponseTimeMs,
    LastNodePassed,
    LastJsonPath {
        path: String,
    },
    Variable {
        name: String,
    },
}

impl ConditionOperand {
    pub fn label(&self) -> String {
        match self {
            Self::LastStatus => "Last Status".to_string(),
            Self::LastResponseTimeMs => "Last Response Time (ms)".to_string(),
            Self::LastNodePassed => "Last Node Passed".to_string(),
            Self::LastJsonPath { path } => format!("JSON {path}"),
            Self::Variable { name } => format!("${{{name}}}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ComparisonOp {
    #[default]
    Equals,
    NotEquals,
    Contains,
    Exists,
    Gt,
    Gte,
    Lt,
    Lte,
}

impl ComparisonOp {
    pub const ALL: [Self; 8] = [
        Self::Equals,
        Self::NotEquals,
        Self::Contains,
        Self::Exists,
        Self::Gt,
        Self::Gte,
        Self::Lt,
        Self::Lte,
    ];

    pub fn symbol(self) -> &'static str {
        match self {
            Self::Equals => "==",
            Self::NotEquals => "!=",
            Self::Contains => "contains",
            Self::Exists => "exists",
            Self::Gt => ">",
            Self::Gte => ">=",
            Self::Lt => "<",
            Self::Lte => "<=",
        }
    }

    pub fn needs_rhs(self) -> bool {
        !matches!(self, Self::Exists)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ConditionNodeConfig {
    pub left: ConditionOperand,
    pub op: ComparisonOp,
    pub right: String,
}

impl Default for ConditionNodeConfig {
    fn default() -> Self {
        Self {
            left: ConditionOperand::LastStatus,
            op: ComparisonOp::Equals,
            right: "200".to_string(),
        }
    }
}

impl ConditionNodeConfig {
    pub fn summary(&self) -> String {
        if self.op.needs_rhs() {
            format!("{} {} {}", self.left.label(), self.op.symbol(), self.right)
        } else {
            format!("{} {}", self.left.label(), self.op.symbol())
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EndOutcome {
    #[default]
    Success,
    Failure,
}

impl EndOutcome {
    pub fn label(self) -> &'static str {
        match self {
            Self::Success => "Success",
            Self::Failure => "Failure",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct EndNodeConfig {
    pub outcome: EndOutcome,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EdgePort {
    #[default]
    Out,
    True,
    False,
}

impl EdgePort {
    pub fn label(self) -> &'static str {
        match self {
            Self::Out => "Out",
            Self::True => "True",
            Self::False => "False",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowEdge {
    pub id: String,
    pub source_node_id: String,
    #[serde(default)]
    pub source_port: EdgePort,
    pub target_node_id: String,
}

impl FlowEdge {
    pub fn new(
        source_node_id: impl Into<String>,
        source_port: EdgePort,
        target_node_id: impl Into<String>,
    ) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            source_node_id: source_node_id.into(),
            source_port,
            target_node_id: target_node_id.into(),
        }
    }
}

// -----------------------------------------------------------------------------
// Flow Variables & Output Extractions
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowVariable {
    pub id: String,
    pub key: String,
    #[serde(default)]
    pub default_value: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub is_secret: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl FlowVariable {
    pub fn new(key: impl Into<String>, default_value: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            key: key.into(),
            default_value: default_value.into(),
            description: String::new(),
            is_secret: false,
            enabled: true,
        }
    }

    pub fn secret(key: impl Into<String>, default_value: impl Into<String>) -> Self {
        let mut var = Self::new(key, default_value);
        var.is_secret = true;
        var
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ExtractionSource {
    #[default]
    JsonBody,
    Header,
    StatusCode,
    ResponseTimeMs,
    RawBody,
}

impl ExtractionSource {
    pub const ALL: [Self; 5] = [
        Self::JsonBody,
        Self::Header,
        Self::StatusCode,
        Self::ResponseTimeMs,
        Self::RawBody,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::JsonBody => "JSON Body",
            Self::Header => "Header",
            Self::StatusCode => "Status Code",
            Self::ResponseTimeMs => "Response Time (ms)",
            Self::RawBody => "Raw Body",
        }
    }

    pub fn needs_selector(self) -> bool {
        matches!(self, Self::JsonBody | Self::Header)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputExtraction {
    pub id: String,
    #[serde(default)]
    pub source: ExtractionSource,
    #[serde(default)]
    pub selector: String,
    pub variable_name: String,
    #[serde(default)]
    pub is_secret: bool,
    #[serde(default = "default_true")]
    pub required: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl OutputExtraction {
    pub fn json_path(
        selector: impl Into<String>,
        variable_name: impl Into<String>,
        is_secret: bool,
    ) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            source: ExtractionSource::JsonBody,
            selector: selector.into(),
            variable_name: variable_name.into(),
            is_secret,
            required: true,
            enabled: true,
        }
    }
}

/// Heuristic for flagging sensitive variable names even if the user forgot to check `is_secret`.
pub fn is_likely_secret_key(key: &str) -> bool {
    let lower = key.trim().to_ascii_lowercase();
    lower.contains("token")
        || lower.contains("secret")
        || lower.contains("password")
        || lower.contains("passwd")
        || lower.contains("api_key")
        || lower.contains("apikey")
        || lower.contains("authorization")
        || lower.contains("cookie")
        || lower.contains("private_key")
}

// -----------------------------------------------------------------------------
// Declarative Assertions (Node-Level & Flow-Level)
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NodeAssertion {
    StatusEquals {
        expected: u16,
    },
    StatusInRange {
        min: u16,
        max: u16,
    },
    ResponseTimeLessThan {
        max_ms: u64,
    },
    HeaderExists {
        name: String,
    },
    HeaderEquals {
        name: String,
        expected: String,
    },
    BodyContains {
        needle: String,
    },
    BodyNotContains {
        needle: String,
    },
    BodyMatchesRegex {
        pattern: String,
    },
    JsonPathExists {
        path: String,
    },
    JsonPathEquals {
        path: String,
        expected: String,
    },
    JsonPathNumericCompare {
        path: String,
        op: ComparisonOp,
        expected: f64,
    },
    VariableExists {
        name: String,
    },
    VariableEquals {
        name: String,
        expected: String,
    },
    /// Validate JSON response body against a saved or inline JSON Schema.
    JsonSchemaValid {
        schema_id: Option<String>,
        inline_schema: Option<String>,
    },
    /// Performance assertion: response payload size < threshold in bytes.
    ResponseSizeLessThan {
        max_bytes: usize,
    },
}

impl NodeAssertion {
    pub fn label(&self) -> String {
        match self {
            Self::StatusEquals { expected } => format!("Status == {expected}"),
            Self::StatusInRange { min, max } => format!("Status in {min}..={max}"),
            Self::ResponseTimeLessThan { max_ms } => format!("Perf: Time < {max_ms} ms"),
            Self::HeaderExists { name } => format!("Header '{name}' exists"),
            Self::HeaderEquals { name, expected } => format!("Header '{name}' == '{expected}'"),
            Self::BodyContains { needle } => format!("Body contains '{needle}'"),
            Self::BodyNotContains { needle } => format!("Body omits '{needle}'"),
            Self::BodyMatchesRegex { pattern } => format!("Body matches /{pattern}/"),
            Self::JsonPathExists { path } => format!("JSON {path} exists"),
            Self::JsonPathEquals { path, expected } => format!("JSON {path} == {expected}"),
            Self::JsonPathNumericCompare { path, op, expected } => {
                format!("JSON {path} {} {expected}", op.symbol())
            }
            Self::VariableExists { name } => format!("Var '{name}' exists"),
            Self::VariableEquals { name, expected } => format!("Var '{name}' == '{expected}'"),
            Self::JsonSchemaValid { schema_id, .. } => match schema_id {
                Some(id) if !id.is_empty() => format!("Schema valid ({id})"),
                _ => "JSON Schema valid (inline)".to_string(),
            },
            Self::ResponseSizeLessThan { max_bytes } => {
                format!("Perf: Response size < {max_bytes} B")
            }
        }
    }

    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::StatusEquals { .. } => "Status Equals",
            Self::StatusInRange { .. } => "Status Range",
            Self::ResponseTimeLessThan { .. } => "Perf: Response Time <",
            Self::HeaderExists { .. } => "Header Exists",
            Self::HeaderEquals { .. } => "Header Equals",
            Self::BodyContains { .. } => "Body Contains",
            Self::BodyNotContains { .. } => "Body Not Contains",
            Self::BodyMatchesRegex { .. } => "Body Regex",
            Self::JsonPathExists { .. } => "JSON Path Exists",
            Self::JsonPathEquals { .. } => "JSON Path Equals",
            Self::JsonPathNumericCompare { .. } => "JSON Numeric Compare",
            Self::VariableExists { .. } => "Variable Exists",
            Self::VariableEquals { .. } => "Variable Equals",
            Self::JsonSchemaValid { .. } => "JSON Schema Valid",
            Self::ResponseSizeLessThan { .. } => "Perf: Response Size <",
        }
    }

    pub fn category(&self) -> AssertionCategory {
        match self {
            Self::StatusEquals { .. }
            | Self::StatusInRange { .. }
            | Self::HeaderExists { .. }
            | Self::HeaderEquals { .. } => AssertionCategory::Http,
            Self::ResponseTimeLessThan { .. } | Self::ResponseSizeLessThan { .. } => {
                AssertionCategory::Performance
            }
            Self::JsonSchemaValid { .. } => AssertionCategory::Schema,
            _ => AssertionCategory::Business,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeAssertionRule {
    pub id: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub assertion: NodeAssertion,
}

impl NodeAssertionRule {
    pub fn new(assertion: NodeAssertion) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            enabled: true,
            assertion,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FlowAssertion {
    VariableExists {
        name: String,
    },
    VariableEquals {
        name: String,
        expected: String,
    },
    VariableNumericCompare {
        name: String,
        op: ComparisonOp,
        expected: f64,
    },
    NodeSucceeded {
        node_id: String,
    },
    NodeStatusEquals {
        node_id: String,
        expected: u16,
    },
    NodeOutputEquals {
        node_id: String,
        path: String,
        expected: String,
    },
    AllExecutedNodesPassed,
    /// Performance assertion: total flow duration < threshold (ms).
    TotalFlowDurationLessThan {
        max_ms: u64,
    },
}

impl FlowAssertion {
    pub fn label(&self) -> String {
        match self {
            Self::VariableExists { name } => format!("Variable '{name}' exists"),
            Self::VariableEquals { name, expected } => {
                format!("Variable '{name}' == '{expected}'")
            }
            Self::VariableNumericCompare { name, op, expected } => {
                format!("Variable '{name}' {} {expected}", op.symbol())
            }
            Self::NodeSucceeded { node_id } => format!("Node '{node_id}' succeeded"),
            Self::NodeStatusEquals { node_id, expected } => {
                format!("Node '{node_id}' status == {expected}")
            }
            Self::NodeOutputEquals {
                node_id,
                path,
                expected,
            } => format!("Node '{node_id}' {path} == '{expected}'"),
            Self::AllExecutedNodesPassed => "All executed nodes passed".to_string(),
            Self::TotalFlowDurationLessThan { max_ms } => {
                format!("Perf: Total flow duration < {max_ms} ms")
            }
        }
    }

    pub fn category(&self) -> AssertionCategory {
        match self {
            Self::TotalFlowDurationLessThan { .. } => AssertionCategory::Performance,
            Self::NodeStatusEquals { .. } => AssertionCategory::Http,
            _ => AssertionCategory::Business,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FlowAssertionRule {
    pub id: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub assertion: FlowAssertion,
}

impl FlowAssertionRule {
    pub fn new(assertion: FlowAssertion) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            enabled: true,
            assertion,
        }
    }
}

// -----------------------------------------------------------------------------
// Flow Execution Settings
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FlowFailurePolicy {
    #[default]
    StopFlow,
    ContinueIfPossible,
}

impl FlowFailurePolicy {
    pub fn label(self) -> &'static str {
        match self {
            Self::StopFlow => "Stop Flow",
            Self::ContinueIfPossible => "Continue Where Safe",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FlowFinalResultPolicy {
    #[default]
    AllNodesAndAssertionsPass,
    EndNodeReachedAndAssertionsPass,
}

impl FlowFinalResultPolicy {
    pub fn label(self) -> &'static str {
        match self {
            Self::AllNodesAndAssertionsPass => "All executed nodes & flow assertions pass",
            Self::EndNodeReachedAndAssertionsPass => "Success End reached & flow assertions pass",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FlowExecutionSettings {
    pub on_failure: FlowFailurePolicy,
    pub retry_enabled: bool,
    pub retry_count: u32,
    #[serde(default = "default_retry_delay_ms")]
    pub retry_delay_ms: u64,
    pub allow_retry_non_idempotent: bool,
    pub timeout_ms: Option<u64>,
    pub step_delay_ms: u64,
    #[serde(default = "default_true")]
    pub require_prod_confirmation: bool,
    pub final_result_policy: FlowFinalResultPolicy,
    /// When false (default), persisted test reports omit full response bodies for privacy/size.
    pub store_response_bodies: bool,
    /// Max debugger pause duration in seconds before auto-cancelling to release resources.
    pub debug_max_pause_secs: u64,
}

impl Default for FlowExecutionSettings {
    fn default() -> Self {
        Self {
            on_failure: FlowFailurePolicy::StopFlow,
            retry_enabled: false,
            retry_count: 1,
            retry_delay_ms: 500,
            allow_retry_non_idempotent: false,
            timeout_ms: None,
            step_delay_ms: 0,
            require_prod_confirmation: true,
            final_result_policy: FlowFinalResultPolicy::AllNodesAndAssertionsPass,
            store_response_bodies: false,
            debug_max_pause_secs: 600,
        }
    }
}

// -----------------------------------------------------------------------------
// Part 2: Schemas, Setup/Teardown, Datasets, Iterations, Trigger & Reports
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowSchemaDefinition {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub schema_json: String,
}

impl FlowSchemaDefinition {
    pub fn new(name: impl Into<String>, schema_json: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            name: name.into(),
            description: String::new(),
            schema_json: schema_json.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleScope {
    #[default]
    PerIteration,
    PerBatch,
}

impl LifecycleScope {
    pub fn label(self) -> &'static str {
        match self {
            Self::PerIteration => "Per iteration",
            Self::PerBatch => "Once per batch (before first / after last)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FlowLifecycleStep {
    pub id: String,
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub request_id: Option<String>,
    pub cached_request_name: String,
    pub overrides: FlowRequestOverrides,
    pub extractions: Vec<OutputExtraction>,
    pub assertions: Vec<NodeAssertionRule>,
    /// Mark destructive cleanup clearly (e.g. DELETE test user).
    pub is_destructive: bool,
    /// Safety guard for teardown: if set, this step ONLY executes when this runtime variable
    /// was created/populated during the current test run (never deletes unrelated records!).
    pub require_created_var: Option<String>,
}

impl Default for FlowLifecycleStep {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            name: "Step".to_string(),
            enabled: true,
            request_id: None,
            cached_request_name: String::new(),
            overrides: FlowRequestOverrides::default(),
            extractions: Vec::new(),
            assertions: Vec::new(),
            is_destructive: false,
            require_created_var: None,
        }
    }
}

impl FlowLifecycleStep {
    pub fn new(name: impl Into<String>, request_id: Option<String>, is_destructive: bool) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            name: name.into(),
            request_id,
            is_destructive,
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DatasetColumnType {
    #[default]
    String,
    Number,
    Boolean,
}

impl DatasetColumnType {
    pub const ALL: [Self; 3] = [Self::String, Self::Number, Self::Boolean];

    pub fn label(self) -> &'static str {
        match self {
            Self::String => "String",
            Self::Number => "Number",
            Self::Boolean => "Boolean",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DatasetColumn {
    pub name: String,
    pub mapped_variable: String,
    pub col_type: DatasetColumnType,
    pub required: bool,
    pub is_secret: bool,
}

impl Default for DatasetColumn {
    fn default() -> Self {
        Self {
            name: String::new(),
            mapped_variable: String::new(),
            col_type: DatasetColumnType::String,
            required: false,
            is_secret: false,
        }
    }
}

impl DatasetColumn {
    pub fn new(name: impl Into<String>) -> Self {
        let n = name.into();
        let is_secret = is_likely_secret_key(&n);
        Self {
            mapped_variable: n.clone(),
            name: n,
            col_type: DatasetColumnType::String,
            required: false,
            is_secret,
        }
    }

    pub fn effective_variable_name(&self) -> &str {
        if self.mapped_variable.trim().is_empty() {
            self.name.trim()
        } else {
            self.mapped_variable.trim()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatasetRow {
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub values: HashMap<String, String>,
}

impl DatasetRow {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            label: label.into(),
            enabled: true,
            values: HashMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FlowDataset {
    pub columns: Vec<DatasetColumn>,
    pub rows: Vec<DatasetRow>,
}

impl FlowDataset {
    /// Validate required columns and column types across all enabled rows.
    pub fn validate(&self) -> Vec<String> {
        let mut errors = Vec::new();
        for (idx, row) in self.rows.iter().enumerate() {
            if !row.enabled {
                continue;
            }
            let row_label = if row.label.trim().is_empty() {
                format!("Row #{}", idx + 1)
            } else {
                row.label.clone()
            };
            for col in &self.columns {
                let raw = row.values.get(&col.name).map(String::as_str).unwrap_or("");
                if col.required && raw.trim().is_empty() {
                    errors.push(format!(
                        "{row_label}: missing required column '{}'",
                        col.name
                    ));
                    continue;
                }
                if !raw.trim().is_empty() {
                    match col.col_type {
                        DatasetColumnType::String => {}
                        DatasetColumnType::Number => {
                            if raw.trim().parse::<f64>().is_err() {
                                errors.push(format!(
                                    "{row_label}: column '{}' expects Number, got '{}'",
                                    col.name, raw
                                ));
                            }
                        }
                        DatasetColumnType::Boolean => {
                            if !matches!(raw.trim().to_ascii_lowercase().as_str(), "true" | "false")
                            {
                                errors.push(format!(
                                    "{row_label}: column '{}' expects Boolean (true/false), got '{}'",
                                    col.name, raw
                                ));
                            }
                        }
                    }
                }
            }
        }
        errors
    }

    /// Build runtime inputs map for a single row using column-to-variable mappings.
    pub fn row_to_inputs(&self, row: &DatasetRow) -> HashMap<String, String> {
        let mut out = HashMap::new();
        for col in &self.columns {
            let var_name = col.effective_variable_name();
            if var_name.is_empty() {
                continue;
            }
            if let Some(val) = row.values.get(&col.name) {
                out.insert(var_name.to_string(), val.clone());
            }
        }
        out
    }

    /// Import a JSON array of objects (`[{ "col": "val", ... }]`) into a `FlowDataset`.
    pub fn from_json_array(raw: &str) -> Result<Self, String> {
        let val: serde_json::Value =
            serde_json::from_str(raw).map_err(|e| format!("Invalid JSON dataset: {e}"))?;
        let arr = val
            .as_array()
            .ok_or_else(|| "JSON dataset must be an array of objects.".to_string())?;
        if arr.is_empty() {
            return Err("JSON dataset array cannot be empty.".to_string());
        }
        let mut col_order: Vec<String> = Vec::new();
        let mut col_types: HashMap<String, DatasetColumnType> = HashMap::new();
        let mut rows = Vec::with_capacity(arr.len());

        for (idx, item) in arr.iter().enumerate() {
            let obj = item
                .as_object()
                .ok_or_else(|| format!("Dataset item[{idx}] must be a JSON object."))?;
            let mut row = DatasetRow::new(format!("Row {}", idx + 1));
            for (k, v) in obj {
                if !col_order.contains(k) {
                    col_order.push(k.clone());
                }
                let (s, inferred) = match v {
                    serde_json::Value::String(s) => (s.clone(), DatasetColumnType::String),
                    serde_json::Value::Number(n) => (n.to_string(), DatasetColumnType::Number),
                    serde_json::Value::Bool(b) => (b.to_string(), DatasetColumnType::Boolean),
                    serde_json::Value::Null => (String::new(), DatasetColumnType::String),
                    other => (other.to_string(), DatasetColumnType::String),
                };
                col_types
                    .entry(k.clone())
                    .and_modify(|cur| {
                        if *cur != inferred {
                            *cur = DatasetColumnType::String;
                        }
                    })
                    .or_insert(inferred);
                row.values.insert(k.clone(), s);
            }
            rows.push(row);
        }

        let columns = col_order
            .into_iter()
            .map(|name| {
                let mut col = DatasetColumn::new(&name);
                if let Some(t) = col_types.get(&name) {
                    col.col_type = *t;
                }
                col
            })
            .collect();
        Ok(Self { columns, rows })
    }

    /// Import RFC-4180 CSV text (first row = headers) into a `FlowDataset`.
    pub fn from_csv(raw: &str) -> Result<Self, String> {
        let mut records = parse_csv_records(raw);
        if records.len() < 2 {
            return Err("CSV must include a header row and at least one data row.".to_string());
        }
        let header = records.remove(0);
        let columns: Vec<DatasetColumn> = header
            .iter()
            .map(|h| DatasetColumn::new(h.trim()))
            .filter(|c| !c.name.is_empty())
            .collect();
        if columns.is_empty() {
            return Err("CSV header row contains no valid column names.".to_string());
        }
        let mut rows = Vec::with_capacity(records.len());
        for (idx, rec) in records.into_iter().enumerate() {
            if rec.iter().all(|c| c.trim().is_empty()) {
                continue;
            }
            let mut row = DatasetRow::new(format!("Row {}", idx + 1));
            for (ci, col) in columns.iter().enumerate() {
                let val = rec.get(ci).cloned().unwrap_or_default();
                row.values.insert(col.name.clone(), val);
            }
            rows.push(row);
        }
        Ok(Self { columns, rows })
    }
}

fn parse_csv_records(input: &str) -> Vec<Vec<String>> {
    let mut records = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = input.chars().peekable();

    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(c);
            }
        } else {
            match c {
                '"' => in_quotes = true,
                ',' => {
                    row.push(std::mem::take(&mut field));
                }
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    row.push(std::mem::take(&mut field));
                    records.push(std::mem::take(&mut row));
                }
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    records.push(std::mem::take(&mut row));
                }
                other => field.push(other),
            }
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        records.push(row);
    }
    records
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FlowRunMode {
    #[default]
    Single,
    Iterations,
    DatasetAll,
    DatasetRow,
    RepeatUntilStopped,
}

impl FlowRunMode {
    pub const ALL: [Self; 5] = [
        Self::Single,
        Self::Iterations,
        Self::DatasetAll,
        Self::DatasetRow,
        Self::RepeatUntilStopped,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Single => "Run Once",
            Self::Iterations => "Run N Iterations",
            Self::DatasetAll => "Run Dataset (All Rows)",
            Self::DatasetRow => "Run Selected Dataset Row",
            Self::RepeatUntilStopped => "Repeat Until Stopped (Bounded)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FlowIterationSettings {
    pub mode: FlowRunMode,
    pub iteration_count: u32,
    pub max_repeat_limit: u32,
    pub stop_on_iteration_failure: bool,
    pub iteration_delay_ms: u64,
    pub lifecycle_scope: LifecycleScope,
}

impl Default for FlowIterationSettings {
    fn default() -> Self {
        Self {
            mode: FlowRunMode::Single,
            iteration_count: 3,
            max_repeat_limit: 20,
            stop_on_iteration_failure: false,
            iteration_delay_ms: 0,
            lifecycle_scope: LifecycleScope::PerIteration,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FlowTriggerType {
    #[default]
    Manual,
    Dataset,
    Iteration,
    Debugger,
    Mcp,
}

impl FlowTriggerType {
    pub fn label(self) -> &'static str {
        match self {
            Self::Manual => "Manual",
            Self::Dataset => "Dataset",
            Self::Iteration => "Iteration",
            Self::Debugger => "Debugger",
            Self::Mcp => "MCP",
        }
    }

    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Dataset => "dataset",
            Self::Iteration => "iteration",
            Self::Debugger => "debugger",
            Self::Mcp => "mcp",
        }
    }

    pub fn from_db_str(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "dataset" => Self::Dataset,
            "iteration" => Self::Iteration,
            "debugger" => Self::Debugger,
            "mcp" => Self::Mcp,
            _ => Self::Manual,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AssertionCategory {
    #[default]
    Business,
    Http,
    Schema,
    Performance,
}

impl AssertionCategory {
    pub fn label(self) -> &'static str {
        match self {
            Self::Business => "Business",
            Self::Http => "HTTP",
            Self::Schema => "Schema",
            Self::Performance => "Perf",
        }
    }
}

// -----------------------------------------------------------------------------
// Runtime Execution Results (Kept Strictly Separate From Saved Flow Config)
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowRunStatus {
    Running,
    Passed,
    Failed,
    Cancelled,
    Interrupted,
}

impl FlowRunStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Passed => "Passed",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
            Self::Interrupted => "Interrupted",
        }
    }

    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        }
    }

    pub fn from_db_str(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "running" => Self::Running,
            "passed" => Self::Passed,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            "interrupted" => Self::Interrupted,
            _ => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeExecutionStatus {
    Pending,
    Running,
    Passed,
    Failed,
    Skipped,
    Cancelled,
}

impl NodeExecutionStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "Pending",
            Self::Running => "Running",
            Self::Passed => "Passed",
            Self::Failed => "Failed",
            Self::Skipped => "Skipped",
            Self::Cancelled => "Cancelled",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssertionState {
    Passed,
    Failed,
    Skipped,
}

impl AssertionState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Passed => "PASS",
            Self::Failed => "FAIL",
            Self::Skipped => "SKIP",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvaluatedAssertion {
    pub rule_id: String,
    pub target: String,
    pub label: String,
    pub expected: String,
    pub actual: String,
    pub state: AssertionState,
    #[serde(default)]
    pub category: AssertionCategory,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowLogLevel {
    Info,
    Success,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowLogEntry {
    pub timestamp: DateTime<Utc>,
    pub node_id: Option<String>,
    pub node_name: Option<String>,
    pub event: String,
    pub message: String,
    pub level: FlowLogLevel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowConsoleEntry {
    pub timestamp: DateTime<Utc>,
    pub node_name: String,
    pub message: String,
    pub level: FlowLogLevel,
}

/// Bounded, secret-redacted response snapshot safe for SQLite persistence and MCP output.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResponseSnapshot {
    pub status_code: u16,
    pub status_text: String,
    pub duration_ms: u64,
    pub size_bytes: usize,
    pub content_type: String,
    pub headers: Vec<(String, String)>,
    pub body_preview: String,
    pub truncated: bool,
}

impl ResponseSnapshot {
    pub fn from_response(resp: &ApiResponse, secrets: &[String], max_body_bytes: usize) -> Self {
        let headers = resp
            .headers
            .iter()
            .map(|(k, v)| {
                if is_sensitive_header(k) {
                    (k.clone(), "[REDACTED]".to_string())
                } else {
                    (k.clone(), redact_diagnostics(v, secrets))
                }
            })
            .collect();

        let limit = max_body_bytes.max(512);
        let raw_len = resp.body_bytes.len();
        let slice = if raw_len > limit {
            &resp.body_bytes[..limit]
        } else {
            &resp.body_bytes
        };
        let preview = redact_diagnostics(&String::from_utf8_lossy(slice), secrets);
        Self {
            status_code: resp.status_code,
            status_text: resp.status_text.clone(),
            duration_ms: resp.duration_ms,
            size_bytes: resp.size_bytes,
            content_type: resp.content_type.clone(),
            headers,
            body_preview: preview,
            truncated: resp.truncated || raw_len > limit,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeExecutionResult {
    pub node_id: String,
    pub node_name: String,
    pub node_kind: String,
    pub status: NodeExecutionStatus,
    pub attempts: u32,
    pub method: Option<String>,
    pub resolved_url_redacted: Option<String>,
    pub status_code: Option<u16>,
    pub duration_ms: u64,
    /// Distinct transport/network success flag.
    pub transport_ok: bool,
    /// Distinct HTTP 2xx status flag (NOT equivalent to business pass!).
    pub http_ok: bool,
    /// Distinct declarative assertion & required extraction pass flag.
    pub assertions_ok: bool,
    pub error: Option<String>,
    #[serde(skip)]
    pub response: Option<ApiResponse>,
    pub response_snapshot: Option<ResponseSnapshot>,
    #[serde(default)]
    pub assertions: Vec<EvaluatedAssertion>,
    /// Extracted variables stored safely as `(key, preview_or_masked, is_secret)`.
    #[serde(default)]
    pub extracted_variables: Vec<(String, String, bool)>,
    pub branch_taken: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IterationRunSummary {
    pub iteration_index: usize,
    pub label: String,
    pub status: FlowRunStatus,
    pub total_duration_ms: u64,
    pub passed_nodes: usize,
    pub failed_nodes: usize,
    pub skipped_nodes: usize,
    pub passed_assertions: usize,
    pub failed_assertions: usize,
    pub business_success: bool,
    pub error_summary: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlowRunResult {
    pub run_id: String,
    pub flow_id: String,
    pub flow_name: String,
    pub workspace_id: String,
    pub environment_name: Option<String>,
    #[serde(default)]
    pub trigger_type: FlowTriggerType,
    #[serde(default)]
    pub iteration_label: Option<String>,
    pub status: FlowRunStatus,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub total_duration_ms: u64,
    pub passed_nodes: usize,
    pub failed_nodes: usize,
    pub skipped_nodes: usize,
    pub total_nodes: usize,
    pub passed_assertions: usize,
    pub failed_assertions: usize,
    pub skipped_assertions: usize,
    #[serde(default)]
    pub performance_failures: usize,
    #[serde(default)]
    pub schema_failures: usize,
    pub http_success_count: usize,
    pub business_success: bool,
    #[serde(default)]
    pub setup_results: Vec<NodeExecutionResult>,
    #[serde(default)]
    pub node_results: Vec<NodeExecutionResult>,
    #[serde(default)]
    pub teardown_results: Vec<NodeExecutionResult>,
    #[serde(default)]
    pub teardown_failed_count: usize,
    #[serde(default)]
    pub flow_assertions: Vec<EvaluatedAssertion>,
    #[serde(default)]
    pub iterations: Vec<IterationRunSummary>,
    #[serde(default)]
    pub console: Vec<FlowConsoleEntry>,
    #[serde(default)]
    pub logs: Vec<FlowLogEntry>,
    /// `(key, masked_or_plain_value, origin, is_secret)`
    #[serde(default)]
    pub runtime_variables_preview: Vec<(String, String, String, bool)>,
    pub error_summary: Option<String>,
}

impl FlowRunResult {
    pub fn new_running(flow: &Flow, environment_name: Option<String>) -> Self {
        Self {
            run_id: Uuid::new_v4().to_string(),
            flow_id: flow.id.clone(),
            flow_name: flow.name.clone(),
            workspace_id: flow.workspace_id.clone(),
            environment_name,
            trigger_type: FlowTriggerType::Manual,
            iteration_label: None,
            status: FlowRunStatus::Running,
            started_at: Utc::now(),
            finished_at: None,
            total_duration_ms: 0,
            passed_nodes: 0,
            failed_nodes: 0,
            skipped_nodes: 0,
            total_nodes: flow.nodes.len(),
            passed_assertions: 0,
            failed_assertions: 0,
            skipped_assertions: 0,
            performance_failures: 0,
            schema_failures: 0,
            http_success_count: 0,
            business_success: false,
            setup_results: Vec::new(),
            node_results: Vec::new(),
            teardown_results: Vec::new(),
            teardown_failed_count: 0,
            flow_assertions: Vec::new(),
            iterations: Vec::new(),
            console: Vec::new(),
            logs: Vec::new(),
            runtime_variables_preview: Vec::new(),
            error_summary: None,
        }
    }

    pub fn format_secret_preview(value: &str, is_secret: bool) -> String {
        if is_secret {
            mask_secret(value)
        } else {
            value.to_string()
        }
    }
}

/// Lightweight summary row for sidebar badges and execution history lists.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlowRunSummaryRow {
    pub run_id: String,
    pub flow_id: String,
    pub flow_name: String,
    pub environment_name: Option<String>,
    #[serde(default)]
    pub trigger_type: FlowTriggerType,
    #[serde(default)]
    pub iteration_label: Option<String>,
    pub status: FlowRunStatus,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub total_duration_ms: u64,
    pub passed_nodes: usize,
    pub failed_nodes: usize,
    pub skipped_nodes: usize,
    pub total_nodes: usize,
    #[serde(default)]
    pub performance_failures: usize,
    #[serde(default)]
    pub schema_failures: usize,
    pub business_success: bool,
}
