use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use chrono::Utc;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot, watch};

use crate::core::collection::CollectionTree;
use crate::core::environment::{Environment, Variable, VariableResolver};
use crate::core::flow::schema::{validate_json_against_schema, SchemaValidationOutcome};
use crate::core::flow::{
    is_likely_secret_key, validate_flow, AssertionCategory, AssertionState, ComparisonOp,
    ConditionNodeConfig, ConditionOperand, EdgePort, EndOutcome, EvaluatedAssertion,
    ExtractionSource, Flow, FlowAssertion, FlowConsoleEntry, FlowFailurePolicy,
    FlowFinalResultPolicy, FlowLifecycleStep, FlowLogEntry, FlowLogLevel, FlowNode, FlowNodeKind,
    FlowRunMode, FlowRunResult, FlowRunStatus, FlowTriggerType, IterationRunSummary,
    LifecycleScope, NodeAssertion, NodeExecutionResult, NodeExecutionStatus, OutputExtraction,
    RequestNodeConfig, ResponseSnapshot,
};
use crate::core::request::{ApiRequest, AuthConfig, HttpMethod, KeyValuePair, RequestBody};
use crate::core::response::ApiResponse;
use crate::core::testing::resolve_json_path;
use crate::mcp::network_guard::NetworkGuardPolicy;
use crate::mcp::redaction::redact_url_query;
use crate::network::HttpExecutor;
use crate::security::{is_sensitive_header, mask_secret, redact_diagnostics};
use crate::settings::AppSettings;

const MAX_CONSOLE_ENTRIES: usize = 500;
const MAX_LOG_ENTRIES: usize = 1000;
const MAX_SNAPSHOT_BYTES: usize = 32 * 1024;
const MAX_BATCH_ITERATIONS: u32 = 100;

type RequestLookupEntry = (
    ApiRequest,
    Vec<Variable>,
    Vec<KeyValuePair>,
    Option<AuthConfig>,
);
type RequestLookupMap = HashMap<String, RequestLookupEntry>;

// -----------------------------------------------------------------------------
// Live Debugger Types
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DebugPausePhase {
    BeforeNode,
    AfterNode,
    OnFailure,
    OnAssertionFailure,
}

impl DebugPausePhase {
    pub fn label(self) -> &'static str {
        match self {
            Self::BeforeNode => "Before Node",
            Self::AfterNode => "After Node",
            Self::OnFailure => "On Node Failure",
            Self::OnAssertionFailure => "On Assertion Failure",
        }
    }
}

#[derive(Debug, Clone)]
pub struct DebugVarRow {
    pub name: String,
    pub masked_value: String,
    /// Kept strictly in-memory for explicit UI Reveal/Copy while paused; never logged or persisted.
    pub raw_value: String,
    pub value_type: String,
    pub origin: String,
    pub creator_node: String,
    pub is_secret: bool,
    pub available_to_next: bool,
}

#[derive(Debug, Clone)]
pub struct DebugPauseSnapshot {
    pub node_id: String,
    pub node_name: String,
    pub phase: DebugPausePhase,
    pub resolved_method: Option<String>,
    pub resolved_url_redacted: Option<String>,
    pub resolved_headers_redacted: Vec<(String, String)>,
    pub resolved_body_redacted: Option<String>,
    pub last_node_result: Option<Box<NodeExecutionResult>>,
    pub variables: Vec<DebugVarRow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowDebugCommand {
    Continue,
    StepNext,
    PauseBeforeNext,
    StopSoft,
    StopHard,
}

/// Live events emitted during flow execution so the desktop UI updates smoothly.
#[derive(Debug, Clone)]
pub enum FlowExecutionEvent {
    RunStarted {
        run_id: String,
    },
    IterationProgress {
        current: usize,
        total: usize,
        label: String,
    },
    NodeStarted {
        node_id: String,
        node_name: String,
    },
    NodeFinished {
        result: Box<NodeExecutionResult>,
    },
    SetupFinished {
        result: Box<NodeExecutionResult>,
    },
    TeardownFinished {
        result: Box<NodeExecutionResult>,
    },
    Paused(Box<DebugPauseSnapshot>),
    Resumed,
    Log(FlowLogEntry),
    Console(FlowConsoleEntry),
    VariablesUpdated {
        preview: Vec<(String, String, String, bool)>,
    },
}

// -----------------------------------------------------------------------------
// Isolated Per-Run Runtime Variable Context
// -----------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct RuntimeVarEntry {
    pub value: String,
    pub is_secret: bool,
    pub origin: String,
    pub creator_node: String,
}

/// Isolated per-run runtime variable context enforcing documented precedence:
/// 1. Runtime output extracted during current execution
/// 2. Flow runtime inputs / dataset row values
/// 3. Active environment variables (+ global/collection fallback via VariableResolver)
/// 4. Flow defaults
#[derive(Debug, Clone, Default)]
pub struct FlowRuntimeContext {
    pub flow_defaults: HashMap<String, RuntimeVarEntry>,
    pub env_vars: HashMap<String, RuntimeVarEntry>,
    pub runtime_inputs: HashMap<String, RuntimeVarEntry>,
    pub runtime_outputs: HashMap<String, RuntimeVarEntry>,
}

impl FlowRuntimeContext {
    pub fn from_inputs(
        flow: &Flow,
        active_env: Option<&Environment>,
        runtime_inputs: &HashMap<String, String>,
    ) -> Self {
        Self::from_inputs_with_origin(flow, active_env, runtime_inputs, "Flow Input")
    }

    pub fn from_inputs_with_origin(
        flow: &Flow,
        active_env: Option<&Environment>,
        runtime_inputs: &HashMap<String, String>,
        input_origin: &str,
    ) -> Self {
        let mut ctx = Self::default();
        for v in &flow.variables {
            if v.enabled && !v.key.trim().is_empty() {
                let key = v.key.trim().to_string();
                let is_secret = v.is_secret || is_likely_secret_key(&key);
                ctx.flow_defaults.insert(
                    key,
                    RuntimeVarEntry {
                        value: v.default_value.clone(),
                        is_secret,
                        origin: "Flow Default".to_string(),
                        creator_node: "Flow".to_string(),
                    },
                );
            }
        }
        if let Some(env) = active_env {
            for v in &env.variables {
                if v.enabled && !v.key.trim().is_empty() {
                    let key = v.key.trim().to_string();
                    ctx.env_vars.insert(
                        key,
                        RuntimeVarEntry {
                            value: v.effective_value().to_string(),
                            is_secret: v.is_secret,
                            origin: format!("Env: {}", env.name),
                            creator_node: env.name.clone(),
                        },
                    );
                }
            }
        }
        let secret_dataset_cols: HashSet<String> = flow
            .dataset
            .columns
            .iter()
            .filter(|c| c.is_secret)
            .map(|c| c.effective_variable_name().to_string())
            .collect();

        for (k, val) in runtime_inputs {
            let key = k.trim().to_string();
            if key.is_empty() {
                continue;
            }
            let inherited_secret = secret_dataset_cols.contains(&key)
                || ctx
                    .flow_defaults
                    .get(&key)
                    .map(|e| e.is_secret)
                    .or_else(|| ctx.env_vars.get(&key).map(|e| e.is_secret))
                    .unwrap_or_else(|| is_likely_secret_key(&key));
            ctx.runtime_inputs.insert(
                key,
                RuntimeVarEntry {
                    value: val.clone(),
                    is_secret: inherited_secret,
                    origin: input_origin.to_string(),
                    creator_node: input_origin.to_string(),
                },
            );
        }
        ctx
    }

    pub fn set_output(
        &mut self,
        key: impl Into<String>,
        value: impl Into<String>,
        explicit_secret: bool,
        node_name: &str,
    ) {
        let key = key.into().trim().to_string();
        if key.is_empty() {
            return;
        }
        let is_secret = explicit_secret
            || is_likely_secret_key(&key)
            || self.flow_defaults.get(&key).is_some_and(|e| e.is_secret)
            || self.env_vars.get(&key).is_some_and(|e| e.is_secret);
        self.runtime_outputs.insert(
            key,
            RuntimeVarEntry {
                value: value.into(),
                is_secret,
                origin: format!("Output: {node_name}"),
                creator_node: node_name.to_string(),
            },
        );
    }

    pub fn get(&self, key: &str) -> Option<&RuntimeVarEntry> {
        self.runtime_outputs
            .get(key)
            .or_else(|| self.runtime_inputs.get(key))
            .or_else(|| self.env_vars.get(key))
            .or_else(|| self.flow_defaults.get(key))
    }

    pub fn has_created_output(&self, key: &str) -> bool {
        self.runtime_outputs
            .get(key)
            .is_some_and(|e| !e.value.trim().is_empty())
    }

    /// Build a `VariableResolver` honoring Flow precedence while reusing Ruvia's existing resolver.
    pub fn build_resolver(
        &self,
        request_vars: &[Variable],
        collection_vars: &[Variable],
        global_vars: &[Variable],
        inherit_environment: bool,
    ) -> VariableResolver {
        let mut combined_env = Vec::new();
        for (k, e) in &self.flow_defaults {
            combined_env.push(to_var(k, e));
        }
        if inherit_environment {
            for (k, e) in &self.env_vars {
                combined_env.push(to_var(k, e));
            }
        }
        let mut combined_req = Vec::new();
        for (k, e) in &self.runtime_inputs {
            combined_req.push(to_var(k, e));
        }
        for (k, e) in &self.runtime_outputs {
            combined_req.push(to_var(k, e));
        }
        combined_req.extend(request_vars.iter().cloned());

        VariableResolver::new(&combined_req, collection_vars, &combined_env, global_vars)
    }

    pub fn all_secret_values(&self) -> Vec<String> {
        let mut secrets = Vec::new();
        for layer in [
            &self.flow_defaults,
            &self.env_vars,
            &self.runtime_inputs,
            &self.runtime_outputs,
        ] {
            for entry in layer.values() {
                if entry.is_secret && !entry.value.is_empty() {
                    secrets.push(entry.value.clone());
                }
            }
        }
        secrets
    }

    pub fn preview_list(&self) -> Vec<(String, String, String, bool)> {
        let merged = self.merged_entries();
        let mut items: Vec<_> = merged
            .into_iter()
            .map(|(k, e)| {
                let display = if e.is_secret {
                    mask_secret(&e.value)
                } else {
                    e.value.clone()
                };
                (k, display, e.origin.clone(), e.is_secret)
            })
            .collect();
        items.sort_by(|a, b| a.0.cmp(&b.0));
        items
    }

    pub fn debug_rows(&self) -> Vec<DebugVarRow> {
        let merged = self.merged_entries();
        let mut rows: Vec<DebugVarRow> = merged
            .into_iter()
            .map(|(k, e)| DebugVarRow {
                name: k,
                masked_value: if e.is_secret {
                    mask_secret(&e.value)
                } else {
                    e.value.clone()
                },
                raw_value: e.value.clone(),
                value_type: infer_value_type(&e.value).to_string(),
                origin: e.origin.clone(),
                creator_node: e.creator_node.clone(),
                is_secret: e.is_secret,
                available_to_next: true,
            })
            .collect();
        rows.sort_by(|a, b| a.name.cmp(&b.name));
        rows
    }

    fn merged_entries(&self) -> HashMap<String, &RuntimeVarEntry> {
        let mut merged: HashMap<String, &RuntimeVarEntry> = HashMap::new();
        for (k, e) in &self.flow_defaults {
            merged.insert(k.clone(), e);
        }
        for (k, e) in &self.env_vars {
            merged.insert(k.clone(), e);
        }
        for (k, e) in &self.runtime_inputs {
            merged.insert(k.clone(), e);
        }
        for (k, e) in &self.runtime_outputs {
            merged.insert(k.clone(), e);
        }
        merged
    }
}

fn infer_value_type(raw: &str) -> &'static str {
    let t = raw.trim();
    if t.is_empty() {
        "empty"
    } else if t == "true" || t == "false" {
        "boolean"
    } else if t.parse::<i64>().is_ok() {
        "integer"
    } else if t.parse::<f64>().is_ok() {
        "number"
    } else if (t.starts_with('{') && t.ends_with('}')) || (t.starts_with('[') && t.ends_with(']')) {
        "json"
    } else {
        "string"
    }
}

fn to_var(key: &str, entry: &RuntimeVarEntry) -> Variable {
    let mut v = Variable::new(key, &entry.value);
    v.is_secret = entry.is_secret;
    v
}

// -----------------------------------------------------------------------------
// Execution Inputs & Confirmation / Dry-Run Helpers
// -----------------------------------------------------------------------------

/// All inputs required to run a flow asynchronously without borrowing UI state.
pub struct FlowExecutionInput {
    pub run_id: Option<String>,
    pub flow: Flow,
    pub collections: Vec<CollectionTree>,
    pub active_environment: Option<Environment>,
    pub global_variables: Vec<Variable>,
    pub app_settings: AppSettings,
    pub runtime_inputs: HashMap<String, String>,
    pub network_policy: Option<NetworkGuardPolicy>,
    /// Optional single-node execution target (runs only this node using optional seed context).
    pub single_node_id: Option<String>,
    /// Optional seeded runtime context when running a single node or retrying from a prior state.
    pub seed_context: Option<FlowRuntimeContext>,
}

/// Dry-run preview of configured teardown cleanup actions (redacted, zero network calls).
pub fn preview_teardown_actions(
    flow: &Flow,
    collections: &[CollectionTree],
    active_env: Option<&Environment>,
    global_variables: &[Variable],
) -> Vec<(String, String, String, bool)> {
    let req_map = build_request_lookup(collections);
    let ctx = FlowRuntimeContext::from_inputs(flow, active_env, &HashMap::new());
    let secrets = ctx.all_secret_values();
    let mut out = Vec::new();
    for step in &flow.teardown_steps {
        if !step.enabled {
            continue;
        }
        let (method, url) = match resolve_step_request(step, &req_map) {
            Some((req, col_vars, col_headers, col_auth)) => {
                let resolver = ctx.build_resolver(&[], &col_vars, global_variables, true);
                let resolved = resolver.resolve_request(&req, &col_headers, col_auth.as_ref());
                (
                    req.method.as_str().to_string(),
                    redact_url_query(&resolved.effective_url, &secrets),
                )
            }
            None => ("UNSET".to_string(), "(missing request)".to_string()),
        };
        let guard_note = match step.require_created_var.as_deref() {
            Some(v) if !v.trim().is_empty() => format!("{url} [only if '{v}' created]"),
            _ => url,
        };
        out.push((step.name.clone(), method, guard_note, step.is_destructive));
    }
    out
}

/// Detect whether running this flow requires explicit Production / destructive-action confirmation.
pub fn requires_run_confirmation(
    flow: &Flow,
    active_env_name: Option<&str>,
    requests_by_id: &HashMap<String, ApiRequest>,
) -> Option<String> {
    if !flow.settings.require_prod_confirmation {
        return None;
    }
    let env_sensitive = active_env_name.is_some_and(|name| {
        let lower = name.to_ascii_lowercase();
        lower.contains("prod")
            || lower.contains("live")
            || lower.contains("sensitive")
            || lower.contains("production")
    });
    let mut destructive_names = Vec::new();
    for node in &flow.nodes {
        if !node.enabled {
            continue;
        }
        if let FlowNodeKind::Request(cfg) = &node.kind {
            let effective_method = cfg.overrides.method.clone().or_else(|| {
                cfg.request_id
                    .as_deref()
                    .and_then(|id| requests_by_id.get(id))
                    .map(|r| r.method.clone())
            });
            if let Some(m) = effective_method {
                if matches!(
                    m,
                    HttpMethod::Delete | HttpMethod::Put | HttpMethod::Patch | HttpMethod::Post
                ) {
                    destructive_names.push(format!("{} ({})", node.name, m.as_str()));
                }
            }
        }
    }
    for step in &flow.teardown_steps {
        if step.enabled && step.is_destructive {
            destructive_names.push(format!("Teardown: {} (DESTRUCTIVE)", step.name));
        }
    }

    if env_sensitive {
        let env_label = active_env_name.unwrap_or("Production");
        return Some(format!(
            "Active environment '{env_label}' appears to be Production/sensitive. Confirm before running '{}'.",
            flow.name
        ));
    }
    if destructive_names
        .iter()
        .any(|s| s.contains("(DELETE)") || s.contains("(DESTRUCTIVE)"))
    {
        return Some(format!(
            "Flow '{}' contains destructive request(s): {}. Confirm before executing.",
            flow.name,
            destructive_names.join(", ")
        ));
    }
    None
}

// -----------------------------------------------------------------------------
// Batch / Dataset / Iteration & Debugger Runner Entry Points
// -----------------------------------------------------------------------------

/// Execute a flow in any `FlowRunMode` (`Single`, `Iterations`, `DatasetAll`, `DatasetRow`,
/// `RepeatUntilStopped`) with optional live debugger channel and lifecycle scope control.
#[allow(clippy::too_many_arguments)]
pub async fn execute_flow_batch<F>(
    executor: &HttpExecutor,
    input: FlowExecutionInput,
    mode: FlowRunMode,
    selected_dataset_row: Option<usize>,
    debug_rx: Option<mpsc::Receiver<FlowDebugCommand>>,
    start_paused: bool,
    cancel_rx: watch::Receiver<bool>,
    mut on_event: F,
) -> (FlowRunResult, FlowRuntimeContext)
where
    F: FnMut(FlowExecutionEvent) + Send,
{
    // Single mode delegates directly to execute_flow_internal with debugger support.
    if mode == FlowRunMode::Single || input.single_node_id.is_some() {
        let trigger = if debug_rx.is_some() {
            FlowTriggerType::Debugger
        } else {
            FlowTriggerType::Manual
        };
        return execute_flow_internal(
            executor,
            input,
            trigger,
            None,
            true,
            true,
            debug_rx,
            start_paused,
            cancel_rx,
            on_event,
        )
        .await;
    }

    let started = Instant::now();
    let env_name = input.active_environment.as_ref().map(|e| e.name.clone());
    let trigger_type = match mode {
        FlowRunMode::DatasetAll | FlowRunMode::DatasetRow => FlowTriggerType::Dataset,
        _ => FlowTriggerType::Iteration,
    };
    let mut batch_run = FlowRunResult::new_running(&input.flow, env_name.clone());
    if let Some(ref existing_id) = input.run_id {
        batch_run.run_id = existing_id.clone();
    }
    batch_run.trigger_type = trigger_type;

    on_event(FlowExecutionEvent::RunStarted {
        run_id: batch_run.run_id.clone(),
    });

    // Build iteration plan: Vec<(label, inputs_map, origin)>
    let mut plan: Vec<(String, HashMap<String, String>, &'static str)> = Vec::new();
    match mode {
        FlowRunMode::DatasetAll => {
            let validation_errors = input.flow.dataset.validate();
            if !validation_errors.is_empty() {
                batch_run.status = FlowRunStatus::Failed;
                batch_run.business_success = false;
                batch_run.error_summary = Some(format!(
                    "Dataset validation failed: {}",
                    validation_errors.join("; ")
                ));
                batch_run.finished_at = Some(Utc::now());
                batch_run.total_duration_ms = started.elapsed().as_millis() as u64;
                return (batch_run, FlowRuntimeContext::default());
            }
            for (idx, row) in input.flow.dataset.rows.iter().enumerate() {
                if !row.enabled {
                    continue;
                }
                let lbl = if row.label.trim().is_empty() {
                    format!("Row #{}", idx + 1)
                } else {
                    row.label.clone()
                };
                let mut merged_inputs = input.runtime_inputs.clone();
                merged_inputs.extend(input.flow.dataset.row_to_inputs(row));
                plan.push((lbl, merged_inputs, "Dataset"));
            }
            if plan.is_empty() {
                batch_run.status = FlowRunStatus::Failed;
                batch_run.business_success = false;
                batch_run.error_summary = Some("Dataset has no enabled rows to run.".to_string());
                batch_run.finished_at = Some(Utc::now());
                return (batch_run, FlowRuntimeContext::default());
            }
        }
        FlowRunMode::DatasetRow => {
            let row_idx = selected_dataset_row.unwrap_or(0);
            if let Some(row) = input.flow.dataset.rows.get(row_idx) {
                let lbl = if row.label.trim().is_empty() {
                    format!("Row #{}", row_idx + 1)
                } else {
                    row.label.clone()
                };
                let mut merged_inputs = input.runtime_inputs.clone();
                merged_inputs.extend(input.flow.dataset.row_to_inputs(row));
                plan.push((lbl, merged_inputs, "Dataset"));
            } else {
                batch_run.status = FlowRunStatus::Failed;
                batch_run.business_success = false;
                batch_run.error_summary =
                    Some(format!("Selected dataset row #{row_idx} does not exist."));
                batch_run.finished_at = Some(Utc::now());
                return (batch_run, FlowRuntimeContext::default());
            }
        }
        FlowRunMode::Iterations => {
            let count = input
                .flow
                .iteration_settings
                .iteration_count
                .clamp(1, MAX_BATCH_ITERATIONS);
            for i in 1..=count {
                plan.push((
                    format!("Iteration {i}/{count}"),
                    input.runtime_inputs.clone(),
                    "Flow Input",
                ));
            }
        }
        FlowRunMode::RepeatUntilStopped => {
            let max_rep = input
                .flow
                .iteration_settings
                .max_repeat_limit
                .clamp(1, MAX_BATCH_ITERATIONS);
            for i in 1..=max_rep {
                plan.push((
                    format!("Repeat {i}/{max_rep}"),
                    input.runtime_inputs.clone(),
                    "Flow Input",
                ));
            }
        }
        FlowRunMode::Single => {}
    }

    let total_iters = plan.len();
    let per_batch_lifecycle =
        input.flow.iteration_settings.lifecycle_scope == LifecycleScope::PerBatch;
    let requests_by_id = build_request_lookup(&input.collections);

    // Optional Per-Batch Setup once before first iteration
    let mut batch_seed_outputs: HashMap<String, RuntimeVarEntry> = HashMap::new();
    let mut setup_failed = false;
    if per_batch_lifecycle && !input.flow.setup_steps.is_empty() {
        let mut setup_ctx = FlowRuntimeContext::from_inputs(
            &input.flow,
            input.active_environment.as_ref(),
            &input.runtime_inputs,
        );
        let (s_res, s_ok, _) = run_lifecycle_steps(
            executor,
            &input.flow.setup_steps,
            true,
            &input,
            &requests_by_id,
            &mut setup_ctx,
            cancel_rx.clone(),
            &mut batch_run,
            &mut on_event,
        )
        .await;
        batch_run.setup_results = s_res;
        batch_seed_outputs = setup_ctx.runtime_outputs.clone();
        if !s_ok {
            setup_failed = true;
            batch_run.error_summary =
                Some("Batch setup failed; main iterations skipped.".to_string());
        }
    }

    let mut last_ctx = FlowRuntimeContext::default();
    let mut any_cancelled = false;
    let mut last_iter_run: Option<FlowRunResult> = None;

    if !setup_failed {
        for (idx, (label, row_inputs, origin)) in plan.into_iter().enumerate() {
            if *cancel_rx.borrow() {
                any_cancelled = true;
                break;
            }
            on_event(FlowExecutionEvent::IterationProgress {
                current: idx + 1,
                total: total_iters,
                label: label.clone(),
            });

            // Strictly isolate runtime variables per iteration!
            let mut iter_ctx = FlowRuntimeContext::from_inputs_with_origin(
                &input.flow,
                input.active_environment.as_ref(),
                &row_inputs,
                origin,
            );
            // Carry only explicit Per-Batch setup outputs if configured as PerBatch.
            if per_batch_lifecycle {
                for (k, v) in &batch_seed_outputs {
                    iter_ctx.runtime_outputs.insert(k.clone(), v.clone());
                }
            }

            let iter_input = FlowExecutionInput {
                run_id: None,
                flow: input.flow.clone(),
                collections: input.collections.clone(),
                active_environment: input.active_environment.clone(),
                global_variables: input.global_variables.clone(),
                app_settings: input.app_settings.clone(),
                runtime_inputs: row_inputs,
                network_policy: input.network_policy,
                single_node_id: None,
                seed_context: Some(iter_ctx),
            };

            let (iter_res, end_ctx) = execute_flow_internal(
                executor,
                iter_input,
                trigger_type,
                Some(label.clone()),
                !per_batch_lifecycle,
                !per_batch_lifecycle,
                None,
                false,
                cancel_rx.clone(),
                &mut on_event,
            )
            .await;

            batch_run.passed_nodes += iter_res.passed_nodes;
            batch_run.failed_nodes += iter_res.failed_nodes;
            batch_run.skipped_nodes += iter_res.skipped_nodes;
            batch_run.passed_assertions += iter_res.passed_assertions;
            batch_run.failed_assertions += iter_res.failed_assertions;
            batch_run.skipped_assertions += iter_res.skipped_assertions;
            batch_run.performance_failures += iter_res.performance_failures;
            batch_run.schema_failures += iter_res.schema_failures;
            batch_run.http_success_count += iter_res.http_success_count;
            batch_run.teardown_failed_count += iter_res.teardown_failed_count;

            for log in &iter_res.logs {
                if batch_run.logs.len() < MAX_LOG_ENTRIES {
                    batch_run.logs.push(log.clone());
                }
            }
            for c in &iter_res.console {
                if batch_run.console.len() < MAX_CONSOLE_ENTRIES {
                    batch_run.console.push(c.clone());
                }
            }

            let iter_failed = !iter_res.business_success;
            let iter_cancelled = iter_res.status == FlowRunStatus::Cancelled;
            batch_run.iterations.push(IterationRunSummary {
                iteration_index: idx + 1,
                label: label.clone(),
                status: iter_res.status,
                total_duration_ms: iter_res.total_duration_ms,
                passed_nodes: iter_res.passed_nodes,
                failed_nodes: iter_res.failed_nodes,
                skipped_nodes: iter_res.skipped_nodes,
                passed_assertions: iter_res.passed_assertions,
                failed_assertions: iter_res.failed_assertions,
                business_success: iter_res.business_success,
                error_summary: iter_res.error_summary.clone(),
            });

            last_ctx = end_ctx;
            last_iter_run = Some(iter_res);

            if iter_cancelled {
                any_cancelled = true;
                break;
            }
            if iter_failed && input.flow.iteration_settings.stop_on_iteration_failure {
                break;
            }
            if idx + 1 < total_iters
                && input.flow.iteration_settings.iteration_delay_ms > 0
                && sleep_with_cancel(
                    Duration::from_millis(input.flow.iteration_settings.iteration_delay_ms),
                    cancel_rx.clone(),
                )
                .await
            {
                any_cancelled = true;
                break;
            }
        }
    }

    // Optional Per-Batch Teardown after last iteration (even if iterations failed!)
    if per_batch_lifecycle && !input.flow.teardown_steps.is_empty() {
        let mut td_ctx = FlowRuntimeContext::from_inputs(
            &input.flow,
            input.active_environment.as_ref(),
            &input.runtime_inputs,
        );
        for (k, v) in &batch_seed_outputs {
            td_ctx.runtime_outputs.insert(k.clone(), v.clone());
        }
        let (_td_cancel_tx, td_cancel_rx) = watch::channel(false);
        let (td_res, _td_ok, td_failed) = run_lifecycle_steps(
            executor,
            &input.flow.teardown_steps,
            false,
            &input,
            &requests_by_id,
            &mut td_ctx,
            td_cancel_rx,
            &mut batch_run,
            &mut on_event,
        )
        .await;
        drop(_td_cancel_tx);
        batch_run.teardown_results = td_res;
        batch_run.teardown_failed_count += td_failed;
    }

    if let Some(last) = last_iter_run {
        batch_run.node_results = last.node_results;
        batch_run.flow_assertions = last.flow_assertions;
        if !per_batch_lifecycle {
            batch_run.setup_results = last.setup_results;
            batch_run.teardown_results = last.teardown_results;
        }
        batch_run.runtime_variables_preview = last.runtime_variables_preview;
    }

    let all_iters_passed = !setup_failed
        && !any_cancelled
        && !batch_run.iterations.is_empty()
        && batch_run.iterations.iter().all(|i| i.business_success);
    batch_run.business_success = all_iters_passed;
    batch_run.status = if any_cancelled {
        FlowRunStatus::Cancelled
    } else if all_iters_passed {
        FlowRunStatus::Passed
    } else {
        FlowRunStatus::Failed
    };
    batch_run.iteration_label = Some(format!(
        "{}/{} iterations passed",
        batch_run
            .iterations
            .iter()
            .filter(|i| i.business_success)
            .count(),
        total_iters
    ));
    batch_run.finished_at = Some(Utc::now());
    batch_run.total_duration_ms = started.elapsed().as_millis() as u64;

    (batch_run, last_ctx)
}

/// Execute a Ruvia Flow sequentially with conditional branching, assertions, output extraction,
/// setup/teardown lifecycle, request overrides, bounded retries, cancellation, and secret redaction.
pub async fn execute_flow<F>(
    executor: &HttpExecutor,
    input: FlowExecutionInput,
    cancel_rx: watch::Receiver<bool>,
    on_event: F,
) -> (FlowRunResult, FlowRuntimeContext)
where
    F: FnMut(FlowExecutionEvent) + Send,
{
    execute_flow_internal(
        executor,
        input,
        FlowTriggerType::Manual,
        None,
        true,
        true,
        None,
        false,
        cancel_rx,
        on_event,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn execute_flow_internal<F>(
    executor: &HttpExecutor,
    input: FlowExecutionInput,
    trigger_type: FlowTriggerType,
    iteration_label: Option<String>,
    run_setup: bool,
    run_teardown: bool,
    mut debug_rx: Option<mpsc::Receiver<FlowDebugCommand>>,
    mut step_mode: bool,
    cancel_rx: watch::Receiver<bool>,
    mut on_event: F,
) -> (FlowRunResult, FlowRuntimeContext)
where
    F: FnMut(FlowExecutionEvent) + Send,
{
    let started = Instant::now();
    let env_name = input.active_environment.as_ref().map(|e| e.name.clone());
    let mut run = FlowRunResult::new_running(&input.flow, env_name.clone());
    if let Some(ref existing_id) = input.run_id {
        run.run_id = existing_id.clone();
    }
    run.trigger_type = trigger_type;
    run.iteration_label = iteration_label;

    let requests_by_id = build_request_lookup(&input.collections);
    let known_ids: HashSet<String> = requests_by_id.keys().cloned().collect();

    let mut ctx = input.seed_context.clone().unwrap_or_else(|| {
        FlowRuntimeContext::from_inputs(
            &input.flow,
            input.active_environment.as_ref(),
            &input.runtime_inputs,
        )
    });

    on_event(FlowExecutionEvent::RunStarted {
        run_id: run.run_id.clone(),
    });
    push_log(
        &mut run,
        &mut on_event,
        None,
        None,
        "flow_started",
        format!(
            "Started flow '{}'{}",
            input.flow.name,
            env_name
                .as_deref()
                .map(|n| format!(" (env: {n})"))
                .unwrap_or_default()
        ),
        FlowLogLevel::Info,
        &ctx,
    );

    // 1. Validate graph before executing (unless running a single isolated node).
    if input.single_node_id.is_none() {
        let validation = validate_flow(&input.flow, &known_ids);
        if !validation.is_valid() {
            let err_msgs: Vec<String> = validation
                .issues
                .iter()
                .filter(|i| i.severity == crate::core::flow::ValidationSeverity::Error)
                .map(|i| i.message.clone())
                .collect();
            let summary = format!("Graph validation failed: {}", err_msgs.join("; "));
            push_log(
                &mut run,
                &mut on_event,
                None,
                None,
                "validation_failed",
                summary.clone(),
                FlowLogLevel::Error,
                &ctx,
            );
            run.status = FlowRunStatus::Failed;
            run.business_success = false;
            run.error_summary = Some(summary);
            run.finished_at = Some(Utc::now());
            run.total_duration_ms = started.elapsed().as_millis() as u64;
            run.runtime_variables_preview = ctx.preview_list();
            return (run, ctx);
        }
    }

    // 2. Setup Lifecycle Phase (before main flow)
    let mut setup_failed = false;
    let mut hard_stop = false;
    let mut cancelled = false;

    if run_setup && input.single_node_id.is_none() && !input.flow.setup_steps.is_empty() {
        let (setup_res, setup_ok, _) = run_lifecycle_steps(
            executor,
            &input.flow.setup_steps,
            true,
            &input,
            &requests_by_id,
            &mut ctx,
            cancel_rx.clone(),
            &mut run,
            &mut on_event,
        )
        .await;
        run.setup_results = setup_res;
        on_event(FlowExecutionEvent::VariablesUpdated {
            preview: ctx.preview_list(),
        });
        if !setup_ok {
            setup_failed = true;
            run.error_summary =
                Some("Setup step failed; main flow skipped (running safe teardown).".to_string());
        }
    }

    // 3. Main Flow Execution Phase (skipped if Setup failed!)
    let mut last_status_code: Option<u16> = None;
    let mut last_duration_ms: Option<u64> = None;
    let mut last_node_passed: Option<bool> = None;
    let mut last_json_body: Option<Value> = None;
    let mut node_results_by_id: HashMap<String, NodeExecutionResult> = HashMap::new();
    let mut node_json_by_id: HashMap<String, Value> = HashMap::new();
    let mut executed_node_ids: HashSet<String> = HashSet::new();
    let mut reached_end_outcome: Option<EndOutcome> = None;
    let mut halted_by_failure = false;

    let start_node_id = if setup_failed {
        None
    } else if let Some(ref target_id) = input.single_node_id {
        Some(target_id.clone())
    } else {
        input.flow.start_node().map(|n| n.id.clone())
    };

    let mut current_node_id = start_node_id;
    let max_steps = (input.flow.nodes.len() * 2).max(16);
    let mut step_count = 0usize;

    while let Some(node_id) = current_node_id.take() {
        step_count += 1;
        if step_count > max_steps {
            run.error_summary = Some("Execution halted: exceeded maximum step bound.".to_string());
            halted_by_failure = true;
            break;
        }

        // Non-blocking drain of pending debugger commands (e.g. PauseBeforeNext / Stop)
        if let Some(ref mut rx) = debug_rx {
            while let Ok(cmd) = rx.try_recv() {
                match cmd {
                    FlowDebugCommand::PauseBeforeNext | FlowDebugCommand::StepNext => {
                        step_mode = true;
                    }
                    FlowDebugCommand::Continue => {
                        step_mode = false;
                    }
                    FlowDebugCommand::StopSoft => {
                        cancelled = true;
                    }
                    FlowDebugCommand::StopHard => {
                        cancelled = true;
                        hard_stop = true;
                    }
                }
            }
        }

        if cancelled || *cancel_rx.borrow() {
            cancelled = true;
            push_log(
                &mut run,
                &mut on_event,
                Some(node_id.clone()),
                input.flow.node(&node_id).map(|n| n.name.clone()),
                "flow_cancelled",
                "Execution cancelled by user.",
                FlowLogLevel::Warning,
                &ctx,
            );
            break;
        }

        let Some(node) = input.flow.node(&node_id).cloned() else {
            run.error_summary = Some(format!("Missing node '{node_id}' during execution."));
            halted_by_failure = true;
            break;
        };

        // Debugger pause BEFORE node execution (for non-Start nodes when stepping or breakpoint.before)
        if debug_rx.is_some()
            && !matches!(node.kind, FlowNodeKind::Start)
            && (step_mode || node.breakpoint.before)
        {
            let snapshot = build_debug_snapshot(
                &node,
                DebugPausePhase::BeforeNode,
                &input,
                &requests_by_id,
                &ctx,
                None,
            );
            match wait_for_debug_command(
                &mut debug_rx,
                snapshot,
                input.flow.settings.debug_max_pause_secs,
                cancel_rx.clone(),
                &mut on_event,
            )
            .await
            {
                DebugResume::Continue => step_mode = false,
                DebugResume::Step => step_mode = true,
                DebugResume::StopSoft => {
                    cancelled = true;
                    break;
                }
                DebugResume::StopHard => {
                    cancelled = true;
                    hard_stop = true;
                    break;
                }
            }
        }

        executed_node_ids.insert(node.id.clone());

        if !node.enabled {
            let skipped = skipped_node_result(&node);
            push_log(
                &mut run,
                &mut on_event,
                Some(node.id.clone()),
                Some(node.name.clone()),
                "node_skipped",
                format!("Skipped disabled node '{}'.", node.name),
                FlowLogLevel::Warning,
                &ctx,
            );
            on_event(FlowExecutionEvent::NodeFinished {
                result: Box::new(skipped.clone()),
            });
            run.node_results.push(skipped.clone());
            node_results_by_id.insert(node.id.clone(), skipped);
            if input.single_node_id.is_some() {
                break;
            }
            current_node_id = next_node_for_port(&input.flow, &node.id, EdgePort::Out);
            continue;
        }

        on_event(FlowExecutionEvent::NodeStarted {
            node_id: node.id.clone(),
            node_name: node.name.clone(),
        });
        push_log(
            &mut run,
            &mut on_event,
            Some(node.id.clone()),
            Some(node.name.clone()),
            "node_started",
            format!("Started {} node '{}'.", node.kind_label(), node.name),
            FlowLogLevel::Info,
            &ctx,
        );

        match &node.kind {
            FlowNodeKind::Start => {
                let res = passed_trivial_node(&node, "Start");
                on_event(FlowExecutionEvent::NodeFinished {
                    result: Box::new(res.clone()),
                });
                run.node_results.push(res.clone());
                node_results_by_id.insert(node.id.clone(), res);
                if input.single_node_id.is_none() {
                    current_node_id = next_node_for_port(&input.flow, &node.id, EdgePort::Out);
                }
            }
            FlowNodeKind::End(end_cfg) => {
                let passed = end_cfg.outcome == EndOutcome::Success;
                reached_end_outcome = Some(end_cfg.outcome);
                let msg = if end_cfg.message.trim().is_empty() {
                    format!(
                        "Reached End node '{}' ({}).",
                        node.name,
                        end_cfg.outcome.label()
                    )
                } else {
                    end_cfg.message.clone()
                };
                push_console(
                    &mut run,
                    &mut on_event,
                    &node.name,
                    msg.clone(),
                    if passed {
                        FlowLogLevel::Success
                    } else {
                        FlowLogLevel::Error
                    },
                    &ctx,
                );
                let mut res = passed_trivial_node(&node, "End");
                if !passed {
                    res.status = NodeExecutionStatus::Failed;
                    res.assertions_ok = false;
                    res.error = Some(msg);
                }
                on_event(FlowExecutionEvent::NodeFinished {
                    result: Box::new(res.clone()),
                });
                run.node_results.push(res.clone());
                node_results_by_id.insert(node.id.clone(), res);
                break;
            }
            FlowNodeKind::Condition(cond_cfg) => {
                let (branch, detail) = evaluate_condition(
                    cond_cfg,
                    last_status_code,
                    last_duration_ms,
                    last_node_passed,
                    last_json_body.as_ref(),
                    &ctx,
                );
                let port = if branch {
                    EdgePort::True
                } else {
                    EdgePort::False
                };
                push_log(
                    &mut run,
                    &mut on_event,
                    Some(node.id.clone()),
                    Some(node.name.clone()),
                    "branch_taken",
                    format!(
                        "Condition '{}' evaluated to {} ({detail}).",
                        cond_cfg.summary(),
                        port.label()
                    ),
                    FlowLogLevel::Info,
                    &ctx,
                );
                push_console(
                    &mut run,
                    &mut on_event,
                    &node.name,
                    format!("Branch {} — {detail}", port.label()),
                    FlowLogLevel::Info,
                    &ctx,
                );
                let mut res = passed_trivial_node(&node, "Condition");
                res.branch_taken = Some(branch);
                on_event(FlowExecutionEvent::NodeFinished {
                    result: Box::new(res.clone()),
                });
                run.node_results.push(res.clone());
                node_results_by_id.insert(node.id.clone(), res);

                if input.single_node_id.is_none() {
                    current_node_id = next_node_for_port(&input.flow, &node.id, port);
                    if current_node_id.is_none() {
                        push_log(
                            &mut run,
                            &mut on_event,
                            Some(node.id.clone()),
                            Some(node.name.clone()),
                            "branch_unconnected",
                            format!(
                                "Condition '{}' took '{}' branch, which has no connected target.",
                                node.name,
                                port.label()
                            ),
                            FlowLogLevel::Warning,
                            &ctx,
                        );
                    }
                }
            }
            FlowNodeKind::Request(req_cfg) => {
                let (node_res, parsed_json, was_cancelled) = execute_request_node(
                    executor,
                    &node,
                    req_cfg,
                    &input,
                    &requests_by_id,
                    &mut ctx,
                    cancel_rx.clone(),
                    &mut run,
                    &mut on_event,
                )
                .await;

                last_status_code = node_res.status_code;
                last_duration_ms = Some(node_res.duration_ms);
                last_node_passed = Some(node_res.status == NodeExecutionStatus::Passed);
                last_json_body = parsed_json.clone();
                if let Some(json_val) = parsed_json {
                    node_json_by_id.insert(node.id.clone(), json_val);
                }

                on_event(FlowExecutionEvent::VariablesUpdated {
                    preview: ctx.preview_list(),
                });
                on_event(FlowExecutionEvent::NodeFinished {
                    result: Box::new(node_res.clone()),
                });
                run.node_results.push(node_res.clone());
                node_results_by_id.insert(node.id.clone(), node_res.clone());

                if was_cancelled {
                    cancelled = true;
                    break;
                }

                // Debugger pause AFTER node execution (on after / on_failure / on_assertion_failure breakpoint)
                if debug_rx.is_some() {
                    let pause_phase =
                        if node.breakpoint.on_assertion_failure && !node_res.assertions_ok {
                            Some(DebugPausePhase::OnAssertionFailure)
                        } else if node.breakpoint.on_failure
                            && node_res.status == NodeExecutionStatus::Failed
                        {
                            Some(DebugPausePhase::OnFailure)
                        } else if node.breakpoint.after {
                            Some(DebugPausePhase::AfterNode)
                        } else {
                            None
                        };
                    if let Some(phase) = pause_phase {
                        let snapshot = build_debug_snapshot(
                            &node,
                            phase,
                            &input,
                            &requests_by_id,
                            &ctx,
                            Some(Box::new(node_res.clone())),
                        );
                        match wait_for_debug_command(
                            &mut debug_rx,
                            snapshot,
                            input.flow.settings.debug_max_pause_secs,
                            cancel_rx.clone(),
                            &mut on_event,
                        )
                        .await
                        {
                            DebugResume::Continue => step_mode = false,
                            DebugResume::Step => step_mode = true,
                            DebugResume::StopSoft => {
                                cancelled = true;
                                break;
                            }
                            DebugResume::StopHard => {
                                cancelled = true;
                                hard_stop = true;
                                break;
                            }
                        }
                    }
                }

                if input.single_node_id.is_some() {
                    break;
                }

                let policy = req_cfg
                    .failure_override
                    .unwrap_or(input.flow.settings.on_failure);
                if node_res.status == NodeExecutionStatus::Failed
                    && policy == FlowFailurePolicy::StopFlow
                {
                    halted_by_failure = true;
                    push_log(
                        &mut run,
                        &mut on_event,
                        Some(node.id.clone()),
                        Some(node.name.clone()),
                        "flow_stopped_on_failure",
                        format!("Stopping flow because node '{}' failed.", node.name),
                        FlowLogLevel::Error,
                        &ctx,
                    );
                    break;
                }

                current_node_id = next_node_for_port(&input.flow, &node.id, EdgePort::Out);
                if current_node_id.is_some()
                    && input.flow.settings.step_delay_ms > 0
                    && sleep_with_cancel(
                        Duration::from_millis(input.flow.settings.step_delay_ms),
                        cancel_rx.clone(),
                    )
                    .await
                {
                    cancelled = true;
                    break;
                }
            }
        }
    }

    // Record unexecuted nodes as Skipped.
    if input.single_node_id.is_none() {
        for node in &input.flow.nodes {
            if !executed_node_ids.contains(&node.id) {
                run.node_results.push(skipped_node_result(node));
            }
        }
    }

    // 4. Teardown Lifecycle Phase (attempted even after Main failure or soft cancel, unless hard_stop!)
    if run_teardown
        && input.single_node_id.is_none()
        && !input.flow.teardown_steps.is_empty()
        && !hard_stop
    {
        // Use a fresh non-cancelled watch channel for safe teardown cleanup even if main flow was soft-cancelled.
        let (_td_cancel_tx, td_cancel_rx) = watch::channel(false);
        let (td_res, _td_ok, td_failed) = run_lifecycle_steps(
            executor,
            &input.flow.teardown_steps,
            false,
            &input,
            &requests_by_id,
            &mut ctx,
            td_cancel_rx,
            &mut run,
            &mut on_event,
        )
        .await;
        drop(_td_cancel_tx);
        run.teardown_results = td_res;
        run.teardown_failed_count = td_failed;
    }

    // Measure monotonic total flow duration BEFORE evaluating flow-level performance assertions!
    let elapsed_total_ms = started.elapsed().as_millis() as u64;

    // 5. Evaluate flow-level assertions (skipped if cancelled or setup failed).
    let flow_assertions = if cancelled || setup_failed {
        input
            .flow
            .assertions
            .iter()
            .filter(|r| r.enabled)
            .map(|r| EvaluatedAssertion {
                rule_id: r.id.clone(),
                target: "Flow".to_string(),
                label: r.assertion.label(),
                expected: String::new(),
                actual: if cancelled {
                    "Cancelled"
                } else {
                    "Setup failed"
                }
                .to_string(),
                state: AssertionState::Skipped,
                category: r.assertion.category(),
                message: "Skipped because main flow did not complete".to_string(),
            })
            .collect()
    } else {
        evaluate_flow_assertions(
            &input.flow,
            &node_results_by_id,
            &node_json_by_id,
            &ctx,
            elapsed_total_ms,
        )
    };
    run.flow_assertions = flow_assertions;

    // Tally summary counts cleanly, tracking performance & schema failures separately.
    let mut passed_nodes = 0usize;
    let mut failed_nodes = 0usize;
    let mut skipped_nodes = 0usize;
    let mut http_success_count = 0usize;
    let mut passed_assertions = 0usize;
    let mut failed_assertions = 0usize;
    let mut skipped_assertions = 0usize;
    let mut performance_failures = 0usize;
    let mut schema_failures = 0usize;

    for nr in &run.node_results {
        match nr.status {
            NodeExecutionStatus::Passed => passed_nodes += 1,
            NodeExecutionStatus::Failed => failed_nodes += 1,
            NodeExecutionStatus::Skipped | NodeExecutionStatus::Pending => skipped_nodes += 1,
            NodeExecutionStatus::Cancelled | NodeExecutionStatus::Running => {}
        }
        if nr.status_code.is_some() && nr.http_ok {
            http_success_count += 1;
        }
        for a in &nr.assertions {
            match a.state {
                AssertionState::Passed => passed_assertions += 1,
                AssertionState::Failed => {
                    failed_assertions += 1;
                    if a.category == AssertionCategory::Performance {
                        performance_failures += 1;
                    } else if a.category == AssertionCategory::Schema {
                        schema_failures += 1;
                    }
                }
                AssertionState::Skipped => skipped_assertions += 1,
            }
        }
    }
    for a in &run.flow_assertions {
        match a.state {
            AssertionState::Passed => passed_assertions += 1,
            AssertionState::Failed => {
                failed_assertions += 1;
                if a.category == AssertionCategory::Performance {
                    performance_failures += 1;
                } else if a.category == AssertionCategory::Schema {
                    schema_failures += 1;
                }
            }
            AssertionState::Skipped => skipped_assertions += 1,
        }
    }

    let flow_assertions_ok = run
        .flow_assertions
        .iter()
        .all(|a| a.state != AssertionState::Failed);

    // Never hide a main-flow or setup failure even if teardown succeeded!
    let business_success = if cancelled || halted_by_failure || setup_failed {
        false
    } else if input.single_node_id.is_some() {
        failed_nodes == 0
    } else {
        match input.flow.settings.final_result_policy {
            FlowFinalResultPolicy::AllNodesAndAssertionsPass => {
                failed_nodes == 0
                    && flow_assertions_ok
                    && reached_end_outcome != Some(EndOutcome::Failure)
            }
            FlowFinalResultPolicy::EndNodeReachedAndAssertionsPass => {
                reached_end_outcome == Some(EndOutcome::Success) && flow_assertions_ok
            }
        }
    };

    run.passed_nodes = passed_nodes;
    run.failed_nodes = failed_nodes;
    run.skipped_nodes = skipped_nodes;
    run.passed_assertions = passed_assertions;
    run.failed_assertions = failed_assertions;
    run.skipped_assertions = skipped_assertions;
    run.performance_failures = performance_failures;
    run.schema_failures = schema_failures;
    run.http_success_count = http_success_count;
    run.business_success = business_success;
    run.status = if cancelled {
        FlowRunStatus::Cancelled
    } else if business_success {
        FlowRunStatus::Passed
    } else {
        FlowRunStatus::Failed
    };
    run.finished_at = Some(Utc::now());
    run.total_duration_ms = elapsed_total_ms;
    run.runtime_variables_preview = ctx.preview_list();

    if run.error_summary.is_none() && run.status == FlowRunStatus::Failed {
        if schema_failures > 0 {
            run.error_summary = Some(format!(
                "{schema_failures} JSON Schema validation(s) failed."
            ));
        } else if performance_failures > 0 {
            run.error_summary = Some(format!(
                "{performance_failures} performance threshold(s) exceeded."
            ));
        } else if failed_assertions > 0 {
            run.error_summary = Some(format!(
                "{failed_assertions} assertion(s) failed (HTTP 2xx count: {http_success_count})."
            ));
        } else if failed_nodes > 0 {
            run.error_summary = Some(format!("{failed_nodes} node(s) failed."));
        } else if reached_end_outcome == Some(EndOutcome::Failure) {
            run.error_summary = Some("Flow terminated at a Failure End node.".to_string());
        }
    }

    let finish_event = match run.status {
        FlowRunStatus::Passed => "flow_completed",
        FlowRunStatus::Cancelled => "flow_cancelled",
        _ => "flow_failed",
    };
    let finish_level = match run.status {
        FlowRunStatus::Passed => FlowLogLevel::Success,
        FlowRunStatus::Cancelled => FlowLogLevel::Warning,
        _ => FlowLogLevel::Error,
    };
    let finish_msg = format!(
        "Flow '{}' finished with status {} in {} ms (nodes: {} pass / {} fail / {} skip; assertions: {} pass / {} fail; teardown fail: {}).",
        input.flow.name,
        run.status.label(),
        run.total_duration_ms,
        run.passed_nodes,
        run.failed_nodes,
        run.skipped_nodes,
        run.passed_assertions,
        run.failed_assertions,
        run.teardown_failed_count
    );
    push_log(
        &mut run,
        &mut on_event,
        None,
        None,
        finish_event,
        finish_msg,
        finish_level,
        &ctx,
    );

    (run, ctx)
}

// -----------------------------------------------------------------------------
// Setup & Teardown Runner
// -----------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
async fn run_lifecycle_steps<F>(
    executor: &HttpExecutor,
    steps: &[FlowLifecycleStep],
    is_setup: bool,
    input: &FlowExecutionInput,
    requests_by_id: &RequestLookupMap,
    ctx: &mut FlowRuntimeContext,
    cancel_rx: watch::Receiver<bool>,
    run: &mut FlowRunResult,
    on_event: &mut F,
) -> (Vec<NodeExecutionResult>, bool, usize)
where
    F: FnMut(FlowExecutionEvent) + Send,
{
    let phase_label = if is_setup { "Setup" } else { "Teardown" };
    let mut results = Vec::new();
    let mut all_ok = true;
    let mut failed_count = 0usize;

    for step in steps {
        if !step.enabled {
            continue;
        }
        // Teardown resource guard: never delete unrelated records if the expected created var wasn't set!
        if !is_setup {
            if let Some(ref req_var) = step.require_created_var {
                if !req_var.trim().is_empty() && !ctx.has_created_output(req_var.trim()) {
                    let mut sk = skipped_node_result(&FlowNode::request(
                        format!("{phase_label}: {}", step.name),
                        step.request_id.clone(),
                        &step.cached_request_name,
                        [0.0, 0.0],
                    ));
                    sk.node_id = step.id.clone();
                    sk.node_kind = phase_label.to_string();
                    sk.error = Some(format!(
                        "Skipped teardown: resource variable '{}' was not created by this run.",
                        req_var.trim()
                    ));
                    push_log(
                        run,
                        on_event,
                        Some(step.id.clone()),
                        Some(step.name.clone()),
                        "teardown_skipped_guard",
                        sk.error.clone().unwrap_or_default(),
                        FlowLogLevel::Info,
                        ctx,
                    );
                    on_event(FlowExecutionEvent::TeardownFinished {
                        result: Box::new(sk.clone()),
                    });
                    results.push(sk);
                    continue;
                }
            }
        }

        let synthetic_node = FlowNode {
            id: step.id.clone(),
            name: format!("{phase_label}: {}", step.name),
            description: String::new(),
            enabled: true,
            position: [0.0, 0.0],
            breakpoint: Default::default(),
            kind: FlowNodeKind::Request(RequestNodeConfig {
                request_id: step.request_id.clone(),
                cached_request_name: step.cached_request_name.clone(),
                inherit_environment: true,
                inherit_auth: true,
                timeout_override_ms: None,
                failure_override: None,
                overrides: step.overrides.clone(),
                assertions: step.assertions.clone(),
                extractions: step.extractions.clone(),
            }),
        };
        if let FlowNodeKind::Request(ref cfg) = synthetic_node.kind {
            let (mut res, _, _) = execute_request_node(
                executor,
                &synthetic_node,
                cfg,
                input,
                requests_by_id,
                ctx,
                cancel_rx.clone(),
                run,
                on_event,
            )
            .await;
            res.node_kind = phase_label.to_string();
            let passed = res.status == NodeExecutionStatus::Passed;
            if is_setup {
                on_event(FlowExecutionEvent::SetupFinished {
                    result: Box::new(res.clone()),
                });
            } else {
                on_event(FlowExecutionEvent::TeardownFinished {
                    result: Box::new(res.clone()),
                });
            }
            results.push(res);
            if !passed {
                all_ok = false;
                failed_count += 1;
                if is_setup {
                    break;
                }
            }
        }
    }

    (results, all_ok, failed_count)
}

// -----------------------------------------------------------------------------
// Request Node Executor (With Flow-Local Overrides & Schema/Perf Assertions)
// -----------------------------------------------------------------------------

fn build_request_lookup(collections: &[CollectionTree]) -> RequestLookupMap {
    let mut map = HashMap::new();
    for tree in collections {
        for req in &tree.requests {
            map.insert(
                req.id.clone(),
                (
                    req.clone(),
                    tree.collection.variables.clone(),
                    tree.collection.default_headers.clone(),
                    tree.collection.default_auth.clone(),
                ),
            );
        }
    }
    map
}

fn resolve_node_request(
    node_name: &str,
    cfg: &RequestNodeConfig,
    requests_by_id: &RequestLookupMap,
) -> Result<RequestLookupEntry, String> {
    if let Some(req_id) = cfg.request_id.as_deref().filter(|s| !s.trim().is_empty()) {
        let Some((base_req, col_vars, col_headers, col_auth)) = requests_by_id.get(req_id).cloned()
        else {
            if cfg.overrides.has_standalone_url() {
                let blank = ApiRequest::new(node_name, HttpMethod::Get, "");
                return Ok((cfg.overrides.apply_to(&blank), Vec::new(), Vec::new(), None));
            }
            return Err(format!(
                "Linked request '{}' was deleted or not found.",
                if cfg.cached_request_name.is_empty() {
                    req_id
                } else {
                    cfg.cached_request_name.as_str()
                }
            ));
        };
        let effective = cfg.overrides.apply_to(&base_req);
        Ok((effective, col_vars, col_headers, col_auth))
    } else if cfg.overrides.has_standalone_url() {
        let blank = ApiRequest::new(node_name, HttpMethod::Get, "");
        Ok((cfg.overrides.apply_to(&blank), Vec::new(), Vec::new(), None))
    } else {
        Err(format!(
            "Node '{node_name}' has no linked saved request or custom Flow URL."
        ))
    }
}

fn resolve_step_request(
    step: &FlowLifecycleStep,
    requests_by_id: &RequestLookupMap,
) -> Option<RequestLookupEntry> {
    let cfg = RequestNodeConfig {
        request_id: step.request_id.clone(),
        cached_request_name: step.cached_request_name.clone(),
        overrides: step.overrides.clone(),
        ..Default::default()
    };
    resolve_node_request(&step.name, &cfg, requests_by_id).ok()
}

#[allow(clippy::too_many_arguments)]
async fn execute_request_node<F>(
    executor: &HttpExecutor,
    node: &FlowNode,
    cfg: &RequestNodeConfig,
    input: &FlowExecutionInput,
    requests_by_id: &RequestLookupMap,
    ctx: &mut FlowRuntimeContext,
    cancel_rx: watch::Receiver<bool>,
    run: &mut FlowRunResult,
    on_event: &mut F,
) -> (NodeExecutionResult, Option<Value>, bool)
where
    F: FnMut(FlowExecutionEvent) + Send,
{
    let (mut req, col_vars, col_headers, col_auth) =
        match resolve_node_request(&node.name, cfg, requests_by_id) {
            Ok(tuple) => tuple,
            Err(msg) => return (failed_node_result(node, None, None, 0, msg), None, false),
        };

    if !cfg.inherit_auth && cfg.overrides.auth.is_none() {
        req.auth = AuthConfig::None;
    }
    if let Some(timeout) = cfg.timeout_override_ms.or(input.flow.settings.timeout_ms) {
        req.settings.timeout_ms = Some(timeout.max(100));
    }

    let resolver = ctx.build_resolver(
        &[],
        &col_vars,
        &input.global_variables,
        cfg.inherit_environment,
    );
    let effective_col_auth = if cfg.inherit_auth && cfg.overrides.auth.is_none() {
        col_auth.as_ref()
    } else {
        None
    };
    let resolved = resolver.resolve_request(&req, &col_headers, effective_col_auth);
    let mut secrets = ctx.all_secret_values();
    secrets.extend(resolved.secret_values.iter().cloned());
    let redacted_url = redact_url_query(&resolved.effective_url, &secrets);
    let method_str = req.method.as_str().to_string();

    let is_idempotent = matches!(
        req.method,
        HttpMethod::Get | HttpMethod::Head | HttpMethod::Options
    );
    let max_retries = if input.flow.settings.retry_enabled {
        let requested = input.flow.settings.retry_count.min(5);
        if !is_idempotent && !input.flow.settings.allow_retry_non_idempotent && requested > 0 {
            push_log(
                run,
                on_event,
                Some(node.id.clone()),
                Some(node.name.clone()),
                "retry_skipped_non_idempotent",
                format!(
                    "Automatic retry disabled for non-idempotent {} request '{}' to avoid duplicate side effects.",
                    method_str, node.name
                ),
                FlowLogLevel::Warning,
                ctx,
            );
            0
        } else {
            requested
        }
    } else {
        0
    };

    let mut attempts = 0u32;
    let mut last_resp: Option<ApiResponse> = None;
    let mut last_err: Option<String> = None;
    let mut last_eval_assertions: Vec<EvaluatedAssertion> = Vec::new();
    let mut last_extracted: Vec<(String, String, bool)> = Vec::new();
    let mut last_parsed_json: Option<Value> = None;
    let mut last_extraction_ok = true;

    for attempt in 0..=max_retries {
        if *cancel_rx.borrow() {
            return (
                cancelled_node_result(node, Some(method_str), Some(redacted_url), attempts),
                None,
                true,
            );
        }

        attempts = attempt + 1;
        if attempt > 0 {
            push_log(
                run,
                on_event,
                Some(node.id.clone()),
                Some(node.name.clone()),
                "retry_scheduled",
                format!(
                    "Retrying '{}' (attempt {}/{}) after {} ms...",
                    node.name,
                    attempts,
                    max_retries + 1,
                    input.flow.settings.retry_delay_ms
                ),
                FlowLogLevel::Warning,
                ctx,
            );
            if sleep_with_cancel(
                Duration::from_millis(input.flow.settings.retry_delay_ms),
                cancel_rx.clone(),
            )
            .await
            {
                return (
                    cancelled_node_result(node, Some(method_str), Some(redacted_url), attempts),
                    None,
                    true,
                );
            }
        }

        push_log(
            run,
            on_event,
            Some(node.id.clone()),
            Some(node.name.clone()),
            "request_sent",
            format!("{method_str} {redacted_url}"),
            FlowLogLevel::Info,
            ctx,
        );

        let (req_cancel_tx, req_cancel_rx) = oneshot::channel();
        let mut cancel_watch = cancel_rx.clone();
        let bridge_handle = tokio::spawn(async move {
            if *cancel_watch.borrow() {
                let _ = req_cancel_tx.send(());
                return;
            }
            while cancel_watch.changed().await.is_ok() {
                if *cancel_watch.borrow() {
                    let _ = req_cancel_tx.send(());
                    return;
                }
            }
            // Sender dropped without cancelling: park until bridge_handle is aborted so
            // req_cancel_tx is never dropped early and misinterpreted as a cancellation.
            std::future::pending::<()>().await;
            drop(req_cancel_tx);
        });

        let exec_res = executor
            .execute_with_network_policy(
                resolved.clone(),
                input.app_settings.clone(),
                req_cancel_rx,
                input.network_policy,
            )
            .await;
        bridge_handle.abort();

        match exec_res {
            Ok(resp) => {
                push_log(
                    run,
                    on_event,
                    Some(node.id.clone()),
                    Some(node.name.clone()),
                    "response_received",
                    format!(
                        "HTTP {} {} ({} ms, {} B)",
                        resp.status_code, resp.status_text, resp.duration_ms, resp.size_bytes
                    ),
                    if resp.is_success() {
                        FlowLogLevel::Success
                    } else {
                        FlowLogLevel::Warning
                    },
                    ctx,
                );

                let parsed_json: Option<Value> = serde_json::from_slice(&resp.body_bytes).ok();

                let (extracted, ext_errors) = extract_outputs(
                    &cfg.extractions,
                    &resp,
                    parsed_json.as_ref(),
                    &node.name,
                    ctx,
                    run,
                    on_event,
                );
                let mut eval_assertions = evaluate_node_assertions(
                    node,
                    &cfg.assertions,
                    &input.flow.schemas,
                    &resp,
                    parsed_json.as_ref(),
                    ctx,
                );
                for base_a in &resp.assertion_results {
                    eval_assertions.push(EvaluatedAssertion {
                        rule_id: base_a.rule_id.clone(),
                        target: format!("{} (Request)", node.name),
                        label: base_a.label.clone(),
                        expected: String::new(),
                        actual: redact_diagnostics(&base_a.message, &ctx.all_secret_values()),
                        state: if base_a.passed {
                            AssertionState::Passed
                        } else {
                            AssertionState::Failed
                        },
                        category: AssertionCategory::Business,
                        message: redact_diagnostics(&base_a.message, &ctx.all_secret_values()),
                    });
                }

                for a in &eval_assertions {
                    push_log(
                        run,
                        on_event,
                        Some(node.id.clone()),
                        Some(node.name.clone()),
                        if a.state == AssertionState::Passed {
                            "assertion_passed"
                        } else {
                            "assertion_failed"
                        },
                        format!("[{}] {} — {}", a.category.label(), a.label, a.message),
                        if a.state == AssertionState::Passed {
                            FlowLogLevel::Success
                        } else {
                            FlowLogLevel::Error
                        },
                        ctx,
                    );
                }

                let assertions_passed = eval_assertions
                    .iter()
                    .all(|a| a.state != AssertionState::Failed);
                let ext_ok = ext_errors.is_empty();
                let node_passed = assertions_passed
                    && ext_ok
                    && (resp.is_success() || !cfg.assertions.is_empty());

                last_resp = Some(resp);
                last_parsed_json = parsed_json;
                last_eval_assertions = eval_assertions;
                last_extracted = extracted;
                last_extraction_ok = ext_ok;
                last_err = if !ext_errors.is_empty() {
                    Some(ext_errors.join("; "))
                } else if !assertions_passed {
                    Some("One or more node assertions failed.".to_string())
                } else {
                    None
                };

                if node_passed {
                    break;
                }
            }
            Err(err) => {
                if matches!(err, crate::errors::AppError::Cancelled) || *cancel_rx.borrow() {
                    return (
                        cancelled_node_result(node, Some(method_str), Some(redacted_url), attempts),
                        None,
                        true,
                    );
                }
                let msg = redact_diagnostics(&err.user_message(), &secrets);
                push_log(
                    run,
                    on_event,
                    Some(node.id.clone()),
                    Some(node.name.clone()),
                    "request_error",
                    msg.clone(),
                    FlowLogLevel::Error,
                    ctx,
                );
                last_err = Some(msg);
                last_resp = None;
            }
        }
    }

    let final_secrets = ctx.all_secret_values();
    if let Some(resp) = last_resp {
        let http_ok = resp.is_success();
        let assertions_ok = last_extraction_ok
            && last_eval_assertions
                .iter()
                .all(|a| a.state != AssertionState::Failed);
        let passed = if cfg.assertions.is_empty() && resp.assertion_results.is_empty() {
            http_ok && last_extraction_ok
        } else {
            assertions_ok
        };

        let mut snapshot =
            ResponseSnapshot::from_response(&resp, &final_secrets, MAX_SNAPSHOT_BYTES);
        if !input.flow.settings.store_response_bodies {
            snapshot.body_preview.clear();
            snapshot.truncated = resp.size_bytes > 0;
        }
        let status_code = resp.status_code;
        let duration_ms = resp.duration_ms;

        push_console(
            run,
            on_event,
            &node.name,
            format!(
                "{} {} -> HTTP {} ({} ms) [{}]",
                method_str,
                redacted_url,
                status_code,
                duration_ms,
                if passed { "PASS" } else { "FAIL" }
            ),
            if passed {
                FlowLogLevel::Success
            } else {
                FlowLogLevel::Error
            },
            ctx,
        );

        let err_msg = if passed {
            None
        } else {
            last_err.or_else(|| {
                if !http_ok {
                    Some(format!("HTTP {status_code} (non-2xx response)"))
                } else {
                    Some("Node assertions failed".to_string())
                }
            })
        };

        let res = NodeExecutionResult {
            node_id: node.id.clone(),
            node_name: node.name.clone(),
            node_kind: "Request".to_string(),
            status: if passed {
                NodeExecutionStatus::Passed
            } else {
                NodeExecutionStatus::Failed
            },
            attempts,
            method: Some(method_str),
            resolved_url_redacted: Some(redacted_url),
            status_code: Some(status_code),
            duration_ms,
            transport_ok: true,
            http_ok,
            assertions_ok,
            error: err_msg,
            response: Some(resp),
            response_snapshot: Some(snapshot),
            assertions: last_eval_assertions,
            extracted_variables: last_extracted,
            branch_taken: None,
        };
        (res, last_parsed_json, false)
    } else {
        let msg = last_err.unwrap_or_else(|| "Request execution failed.".to_string());
        push_console(
            run,
            on_event,
            &node.name,
            format!("{method_str} {redacted_url} -> ERROR: {msg}"),
            FlowLogLevel::Error,
            ctx,
        );
        (
            failed_node_result(node, Some(method_str), Some(redacted_url), attempts, msg),
            None,
            false,
        )
    }
}

// -----------------------------------------------------------------------------
// Debugger Pause & Snapshot Builders
// -----------------------------------------------------------------------------

enum DebugResume {
    Continue,
    Step,
    StopSoft,
    StopHard,
}

async fn wait_for_debug_command<F>(
    debug_rx: &mut Option<mpsc::Receiver<FlowDebugCommand>>,
    snapshot: DebugPauseSnapshot,
    max_pause_secs: u64,
    mut cancel_rx: watch::Receiver<bool>,
    on_event: &mut F,
) -> DebugResume
where
    F: FnMut(FlowExecutionEvent),
{
    let Some(rx) = debug_rx.as_mut() else {
        return DebugResume::Continue;
    };
    on_event(FlowExecutionEvent::Paused(Box::new(snapshot)));
    let timeout = Duration::from_secs(max_pause_secs.clamp(30, 3600));

    let res = tokio::select! {
        cmd = rx.recv() => match cmd {
            Some(FlowDebugCommand::Continue) => DebugResume::Continue,
            Some(FlowDebugCommand::StepNext) | Some(FlowDebugCommand::PauseBeforeNext) => DebugResume::Step,
            Some(FlowDebugCommand::StopSoft) | None => DebugResume::StopSoft,
            Some(FlowDebugCommand::StopHard) => DebugResume::StopHard,
        },
        _ = tokio::time::sleep(timeout) => DebugResume::StopSoft,
        _ = async {
            while cancel_rx.changed().await.is_ok() {
                if *cancel_rx.borrow() {
                    break;
                }
            }
        } => DebugResume::StopSoft,
    };
    on_event(FlowExecutionEvent::Resumed);
    res
}

fn build_debug_snapshot(
    node: &FlowNode,
    phase: DebugPausePhase,
    input: &FlowExecutionInput,
    requests_by_id: &RequestLookupMap,
    ctx: &FlowRuntimeContext,
    last_node_result: Option<Box<NodeExecutionResult>>,
) -> DebugPauseSnapshot {
    let mut resolved_method = None;
    let mut resolved_url_redacted = None;
    let mut resolved_headers_redacted = Vec::new();
    let mut resolved_body_redacted = None;

    if let FlowNodeKind::Request(cfg) = &node.kind {
        if let Ok((req, col_vars, col_headers, col_auth)) =
            resolve_node_request(&node.name, cfg, requests_by_id)
        {
            let resolver = ctx.build_resolver(
                &[],
                &col_vars,
                &input.global_variables,
                cfg.inherit_environment,
            );
            let effective_col_auth = if cfg.inherit_auth && cfg.overrides.auth.is_none() {
                col_auth.as_ref()
            } else {
                None
            };
            let resolved = resolver.resolve_request(&req, &col_headers, effective_col_auth);
            let mut secrets = ctx.all_secret_values();
            secrets.extend(resolved.secret_values.iter().cloned());

            resolved_method = Some(req.method.as_str().to_string());
            resolved_url_redacted = Some(redact_url_query(&resolved.effective_url, &secrets));
            resolved_headers_redacted = resolved
                .headers
                .iter()
                .filter(|h| h.enabled && !h.key.trim().is_empty())
                .map(|h| {
                    let val = if is_sensitive_header(&h.key) {
                        "[REDACTED]".to_string()
                    } else {
                        redact_diagnostics(&h.value, &secrets)
                    };
                    (h.key.clone(), val)
                })
                .collect();
            resolved_body_redacted = match &resolved.body {
                RequestBody::None => None,
                RequestBody::Json(s)
                | RequestBody::Text(s)
                | RequestBody::Xml(s)
                | RequestBody::Html(s) => Some(redact_diagnostics(s, &secrets)),
                RequestBody::FormUrlEncoded(items) => Some(
                    items
                        .iter()
                        .filter(|i| i.enabled)
                        .map(|i| format!("{}={}", i.key, redact_diagnostics(&i.value, &secrets)))
                        .collect::<Vec<_>>()
                        .join("&"),
                ),
                RequestBody::Multipart(fields) => {
                    Some(format!("<multipart: {} field(s)>", fields.len()))
                }
                RequestBody::BinaryFile { path, .. } => Some(format!("<binary file: {path}>")),
            };
        }
    }

    DebugPauseSnapshot {
        node_id: node.id.clone(),
        node_name: node.name.clone(),
        phase,
        resolved_method,
        resolved_url_redacted,
        resolved_headers_redacted,
        resolved_body_redacted,
        last_node_result,
        variables: ctx.debug_rows(),
    }
}

// -----------------------------------------------------------------------------
// Extraction & Assertion Evaluation (Including JSON Schema & Performance)
// -----------------------------------------------------------------------------

fn extract_outputs<F>(
    extractions: &[OutputExtraction],
    resp: &ApiResponse,
    parsed_json: Option<&Value>,
    node_name: &str,
    ctx: &mut FlowRuntimeContext,
    run: &mut FlowRunResult,
    on_event: &mut F,
) -> (Vec<(String, String, bool)>, Vec<String>)
where
    F: FnMut(FlowExecutionEvent) + Send,
{
    let mut extracted = Vec::new();
    let mut errors = Vec::new();

    for ext in extractions.iter().filter(|e| e.enabled) {
        let var_name = ext.variable_name.trim();
        if var_name.is_empty() {
            continue;
        }
        let val_opt: Option<String> = match ext.source {
            ExtractionSource::JsonBody => parsed_json
                .and_then(|root| resolve_json_path(root, &ext.selector))
                .map(json_value_to_string),
            ExtractionSource::Header => resp.header_value(&ext.selector).map(str::to_string),
            ExtractionSource::StatusCode => Some(resp.status_code.to_string()),
            ExtractionSource::ResponseTimeMs => Some(resp.duration_ms.to_string()),
            ExtractionSource::RawBody => Some(resp.body_text()),
        };

        match val_opt {
            Some(val) => {
                let is_secret = ext.is_secret || is_likely_secret_key(var_name);
                ctx.set_output(var_name, val.clone(), is_secret, node_name);
                let preview = FlowRunResult::format_secret_preview(&val, is_secret);
                extracted.push((var_name.to_string(), preview.clone(), is_secret));
                push_log(
                    run,
                    on_event,
                    None,
                    Some(node_name.to_string()),
                    "variable_extracted",
                    format!("Extracted '{var_name}' = {preview}"),
                    FlowLogLevel::Info,
                    ctx,
                );
            }
            None => {
                let msg = format!(
                    "Extraction '{}' from {} '{}' found no value.",
                    var_name,
                    ext.source.label(),
                    ext.selector
                );
                if ext.required {
                    errors.push(msg.clone());
                    push_log(
                        run,
                        on_event,
                        None,
                        Some(node_name.to_string()),
                        "extraction_failed",
                        msg,
                        FlowLogLevel::Error,
                        ctx,
                    );
                } else {
                    push_log(
                        run,
                        on_event,
                        None,
                        Some(node_name.to_string()),
                        "extraction_optional_missing",
                        msg,
                        FlowLogLevel::Warning,
                        ctx,
                    );
                }
            }
        }
    }

    (extracted, errors)
}

fn evaluate_node_assertions(
    node: &FlowNode,
    rules: &[crate::core::flow::NodeAssertionRule],
    schemas: &[crate::core::flow::FlowSchemaDefinition],
    resp: &ApiResponse,
    parsed_json: Option<&Value>,
    ctx: &FlowRuntimeContext,
) -> Vec<EvaluatedAssertion> {
    let body_text = resp.body_text();
    let secrets = ctx.all_secret_values();

    rules
        .iter()
        .filter(|r| r.enabled)
        .map(|rule| {
            let label = rule.assertion.label();
            let category = rule.assertion.category();
            let (passed, expected, actual, message) = match &rule.assertion {
                NodeAssertion::StatusEquals { expected } => {
                    let ok = resp.status_code == *expected;
                    (
                        ok,
                        expected.to_string(),
                        resp.status_code.to_string(),
                        if ok {
                            format!("Got {expected}")
                        } else {
                            format!("Expected {expected}, got {}", resp.status_code)
                        },
                    )
                }
                NodeAssertion::StatusInRange { min, max } => {
                    let ok = resp.status_code >= *min && resp.status_code <= *max;
                    (
                        ok,
                        format!("{min}..={max}"),
                        resp.status_code.to_string(),
                        if ok {
                            format!("Got {}", resp.status_code)
                        } else {
                            format!("Expected {min}..={max}, got {}", resp.status_code)
                        },
                    )
                }
                NodeAssertion::ResponseTimeLessThan { max_ms } => {
                    let ok = resp.duration_ms < *max_ms;
                    (
                        ok,
                        format!("< {max_ms} ms"),
                        format!("{} ms", resp.duration_ms),
                        format!(
                            "Request duration {} ms (limit < {max_ms} ms)",
                            resp.duration_ms
                        ),
                    )
                }
                NodeAssertion::ResponseSizeLessThan { max_bytes } => {
                    let ok = resp.size_bytes < *max_bytes;
                    (
                        ok,
                        format!("< {max_bytes} B"),
                        format!("{} B", resp.size_bytes),
                        format!(
                            "Response size {} B (limit < {max_bytes} B)",
                            resp.size_bytes
                        ),
                    )
                }
                NodeAssertion::HeaderExists { name } => match resp.header_value(name) {
                    Some(v) => {
                        let safe = redact_diagnostics(v, &secrets);
                        (
                            true,
                            "exists".to_string(),
                            safe.clone(),
                            format!("Present: {safe}"),
                        )
                    }
                    None => (
                        false,
                        "exists".to_string(),
                        "<missing>".to_string(),
                        format!("Header '{name}' missing"),
                    ),
                },
                NodeAssertion::HeaderEquals { name, expected } => match resp.header_value(name) {
                    Some(v) => {
                        let ok = v == expected || v.eq_ignore_ascii_case(expected);
                        let safe = redact_diagnostics(v, &secrets);
                        (
                            ok,
                            expected.clone(),
                            safe.clone(),
                            if ok {
                                format!("Matched '{safe}'")
                            } else {
                                format!("Expected '{expected}', got '{safe}'")
                            },
                        )
                    }
                    None => (
                        false,
                        expected.clone(),
                        "<missing>".to_string(),
                        format!("Header '{name}' missing"),
                    ),
                },
                NodeAssertion::BodyContains { needle } => {
                    let ok = body_text.contains(needle.as_str());
                    (
                        ok,
                        format!("contains '{needle}'"),
                        if ok { "found" } else { "not found" }.to_string(),
                        if ok {
                            "Substring found".to_string()
                        } else {
                            format!("Substring '{needle}' not found")
                        },
                    )
                }
                NodeAssertion::BodyNotContains { needle } => {
                    let ok = !body_text.contains(needle.as_str());
                    (
                        ok,
                        format!("omits '{needle}'"),
                        if ok { "absent" } else { "present" }.to_string(),
                        if ok {
                            "Substring absent".to_string()
                        } else {
                            format!("Unexpectedly found '{needle}'")
                        },
                    )
                }
                NodeAssertion::BodyMatchesRegex { pattern } => match Regex::new(pattern) {
                    Ok(re) => {
                        let ok = re.is_match(&body_text);
                        (
                            ok,
                            format!("/{pattern}/"),
                            if ok { "matched" } else { "no match" }.to_string(),
                            if ok {
                                "Regex matched".to_string()
                            } else {
                                "Regex did not match".to_string()
                            },
                        )
                    }
                    Err(e) => (
                        false,
                        format!("/{pattern}/"),
                        "invalid regex".to_string(),
                        format!("Invalid regex: {e}"),
                    ),
                },
                NodeAssertion::JsonPathExists { path } => match parsed_json {
                    None => (
                        false,
                        "exists".to_string(),
                        "<non-JSON>".to_string(),
                        "Response body is not valid JSON".to_string(),
                    ),
                    Some(root) => match resolve_json_path(root, path) {
                        Some(v) => {
                            let safe = redact_diagnostics(&json_value_to_string(v), &secrets);
                            (
                                true,
                                "exists".to_string(),
                                safe.clone(),
                                format!("Found {safe}"),
                            )
                        }
                        None => (
                            false,
                            "exists".to_string(),
                            "<missing>".to_string(),
                            format!("JSON path '{path}' not found"),
                        ),
                    },
                },
                NodeAssertion::JsonPathEquals { path, expected } => match parsed_json {
                    None => (
                        false,
                        expected.clone(),
                        "<non-JSON>".to_string(),
                        "Response body is not valid JSON".to_string(),
                    ),
                    Some(root) => match resolve_json_path(root, path) {
                        None => (
                            false,
                            expected.clone(),
                            "<missing>".to_string(),
                            format!("JSON path '{path}' not found"),
                        ),
                        Some(v) => {
                            let raw_actual = json_value_to_string(v);
                            let ok = raw_actual == *expected;
                            let safe = redact_diagnostics(&raw_actual, &secrets);
                            (
                                ok,
                                expected.clone(),
                                safe.clone(),
                                if ok {
                                    format!("Matched {safe}")
                                } else {
                                    format!("Expected '{expected}', got '{safe}'")
                                },
                            )
                        }
                    },
                },
                NodeAssertion::JsonPathNumericCompare { path, op, expected } => match parsed_json {
                    None => (
                        false,
                        format!("{} {expected}", op.symbol()),
                        "<non-JSON>".to_string(),
                        "Response body is not valid JSON".to_string(),
                    ),
                    Some(root) => match resolve_json_path(root, path).and_then(json_value_to_f64) {
                        None => (
                            false,
                            format!("{} {expected}", op.symbol()),
                            "<non-numeric/missing>".to_string(),
                            format!("JSON path '{path}' is missing or not numeric"),
                        ),
                        Some(actual_num) => {
                            let ok = compare_f64(actual_num, *op, *expected);
                            (
                                ok,
                                format!("{} {expected}", op.symbol()),
                                actual_num.to_string(),
                                format!("{actual_num} {} {expected}", op.symbol()),
                            )
                        }
                    },
                },
                NodeAssertion::VariableExists { name } => match ctx.get(name) {
                    Some(entry) => {
                        let safe =
                            FlowRunResult::format_secret_preview(&entry.value, entry.is_secret);
                        (
                            true,
                            "exists".to_string(),
                            safe,
                            format!("Variable '{name}' exists"),
                        )
                    }
                    None => (
                        false,
                        "exists".to_string(),
                        "<missing>".to_string(),
                        format!("Variable '{name}' is not set"),
                    ),
                },
                NodeAssertion::VariableEquals { name, expected } => match ctx.get(name) {
                    Some(entry) => {
                        let ok = entry.value == *expected;
                        let safe =
                            FlowRunResult::format_secret_preview(&entry.value, entry.is_secret);
                        let safe_exp = if entry.is_secret {
                            mask_secret(expected)
                        } else {
                            expected.clone()
                        };
                        (
                            ok,
                            safe_exp.clone(),
                            safe.clone(),
                            if ok {
                                format!("Matched {safe}")
                            } else {
                                format!("Expected '{safe_exp}', got '{safe}'")
                            },
                        )
                    }
                    None => (
                        false,
                        expected.clone(),
                        "<missing>".to_string(),
                        format!("Variable '{name}' is not set"),
                    ),
                },
                NodeAssertion::JsonSchemaValid {
                    schema_id,
                    inline_schema,
                } => {
                    let resolved_schema = schema_id
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .and_then(|sid| schemas.iter().find(|s| s.id == sid || s.name == sid))
                        .map(|s| (s.name.clone(), s.schema_json.as_str()))
                        .or_else(|| {
                            inline_schema
                                .as_deref()
                                .filter(|s| !s.trim().is_empty())
                                .map(|raw| ("Inline Schema".to_string(), raw))
                        });
                    match (resolved_schema, parsed_json) {
                        (None, _) => (
                            false,
                            "valid schema".to_string(),
                            "<schema missing>".to_string(),
                            "Referenced JSON Schema was not found or is empty.".to_string(),
                        ),
                        (Some((sname, _)), None) => (
                            false,
                            format!("matches schema '{sname}'"),
                            "<non-JSON response>".to_string(),
                            "Response body is not valid JSON.".to_string(),
                        ),
                        (Some((sname, raw_schema)), Some(root)) => {
                            match validate_json_against_schema(raw_schema, root) {
                                SchemaValidationOutcome::Valid => (
                                    true,
                                    format!("schema '{sname}'"),
                                    "valid".to_string(),
                                    format!("Response matched JSON Schema '{sname}'."),
                                ),
                                SchemaValidationOutcome::InvalidSchema(err) => (
                                    false,
                                    "valid schema definition".to_string(),
                                    "invalid schema".to_string(),
                                    format!("Invalid schema definition '{sname}': {err}"),
                                ),
                                SchemaValidationOutcome::Mismatch(errs) => {
                                    let first = errs
                                        .iter()
                                        .take(3)
                                        .map(|e| e.message.as_str())
                                        .collect::<Vec<_>>()
                                        .join("; ");
                                    (
                                        false,
                                        format!("schema '{sname}'"),
                                        format!("{} violation(s)", errs.len()),
                                        redact_diagnostics(&first, &secrets),
                                    )
                                }
                            }
                        }
                    }
                }
            };

            EvaluatedAssertion {
                rule_id: rule.id.clone(),
                target: node.name.clone(),
                label,
                expected,
                actual,
                state: if passed {
                    AssertionState::Passed
                } else {
                    AssertionState::Failed
                },
                category,
                message,
            }
        })
        .collect()
}

fn evaluate_flow_assertions(
    flow: &Flow,
    node_results: &HashMap<String, NodeExecutionResult>,
    node_jsons: &HashMap<String, Value>,
    ctx: &FlowRuntimeContext,
    total_flow_duration_ms: u64,
) -> Vec<EvaluatedAssertion> {
    let secrets = ctx.all_secret_values();
    flow.assertions
        .iter()
        .filter(|r| r.enabled)
        .map(|rule| {
            let label = rule.assertion.label();
            let category = rule.assertion.category();
            let (passed, target, expected, actual, message) = match &rule.assertion {
                FlowAssertion::VariableExists { name } => match ctx.get(name) {
                    Some(entry) => {
                        let safe =
                            FlowRunResult::format_secret_preview(&entry.value, entry.is_secret);
                        (
                            true,
                            format!("Var:{name}"),
                            "exists".to_string(),
                            safe,
                            format!("Variable '{name}' is set"),
                        )
                    }
                    None => (
                        false,
                        format!("Var:{name}"),
                        "exists".to_string(),
                        "<missing>".to_string(),
                        format!("Variable '{name}' not found"),
                    ),
                },
                FlowAssertion::VariableEquals { name, expected } => match ctx.get(name) {
                    Some(entry) => {
                        let ok = entry.value == *expected;
                        let safe =
                            FlowRunResult::format_secret_preview(&entry.value, entry.is_secret);
                        let safe_exp = if entry.is_secret {
                            mask_secret(expected)
                        } else {
                            expected.clone()
                        };
                        (
                            ok,
                            format!("Var:{name}"),
                            safe_exp.clone(),
                            safe.clone(),
                            if ok {
                                format!("Matched {safe}")
                            } else {
                                format!("Expected '{safe_exp}', got '{safe}'")
                            },
                        )
                    }
                    None => (
                        false,
                        format!("Var:{name}"),
                        expected.clone(),
                        "<missing>".to_string(),
                        format!("Variable '{name}' not found"),
                    ),
                },
                FlowAssertion::VariableNumericCompare { name, op, expected } => {
                    match ctx
                        .get(name)
                        .and_then(|e| e.value.trim().parse::<f64>().ok())
                    {
                        Some(num) => {
                            let ok = compare_f64(num, *op, *expected);
                            (
                                ok,
                                format!("Var:{name}"),
                                format!("{} {expected}", op.symbol()),
                                num.to_string(),
                                format!("{num} {} {expected}", op.symbol()),
                            )
                        }
                        None => (
                            false,
                            format!("Var:{name}"),
                            format!("{} {expected}", op.symbol()),
                            "<non-numeric/missing>".to_string(),
                            format!("Variable '{name}' is missing or not numeric"),
                        ),
                    }
                }
                FlowAssertion::NodeSucceeded { node_id } => {
                    let node_name = flow
                        .node(node_id)
                        .map(|n| n.name.clone())
                        .unwrap_or_else(|| node_id.clone());
                    match node_results.get(node_id) {
                        Some(nr) => {
                            let ok = nr.status == NodeExecutionStatus::Passed;
                            (
                                ok,
                                node_name,
                                "Passed".to_string(),
                                nr.status.label().to_string(),
                                if ok {
                                    "Node passed".to_string()
                                } else {
                                    format!("Node status was {}", nr.status.label())
                                },
                            )
                        }
                        None => (
                            false,
                            node_name,
                            "Passed".to_string(),
                            "Not executed".to_string(),
                            "Node was not executed".to_string(),
                        ),
                    }
                }
                FlowAssertion::NodeStatusEquals { node_id, expected } => {
                    let node_name = flow
                        .node(node_id)
                        .map(|n| n.name.clone())
                        .unwrap_or_else(|| node_id.clone());
                    match node_results.get(node_id).and_then(|nr| nr.status_code) {
                        Some(code) => {
                            let ok = code == *expected;
                            (
                                ok,
                                node_name,
                                expected.to_string(),
                                code.to_string(),
                                if ok {
                                    format!("HTTP {code}")
                                } else {
                                    format!("Expected HTTP {expected}, got {code}")
                                },
                            )
                        }
                        None => (
                            false,
                            node_name,
                            expected.to_string(),
                            "<unavailable>".to_string(),
                            "Node has no HTTP status".to_string(),
                        ),
                    }
                }
                FlowAssertion::NodeOutputEquals {
                    node_id,
                    path,
                    expected,
                } => {
                    let node_name = flow
                        .node(node_id)
                        .map(|n| n.name.clone())
                        .unwrap_or_else(|| node_id.clone());
                    match node_jsons
                        .get(node_id)
                        .and_then(|root| resolve_json_path(root, path))
                    {
                        Some(v) => {
                            let raw = json_value_to_string(v);
                            let ok = raw == *expected;
                            let safe = redact_diagnostics(&raw, &secrets);
                            (
                                ok,
                                format!("{node_name}:{path}"),
                                expected.clone(),
                                safe.clone(),
                                if ok {
                                    format!("Matched {safe}")
                                } else {
                                    format!("Expected '{expected}', got '{safe}'")
                                },
                            )
                        }
                        None => (
                            false,
                            format!("{node_name}:{path}"),
                            expected.clone(),
                            "<missing>".to_string(),
                            format!("JSON path '{path}' missing on node '{node_name}'"),
                        ),
                    }
                }
                FlowAssertion::AllExecutedNodesPassed => {
                    let failed = node_results
                        .values()
                        .filter(|nr| nr.status == NodeExecutionStatus::Failed)
                        .count();
                    let ok = failed == 0;
                    (
                        ok,
                        "Flow".to_string(),
                        "0 failed".to_string(),
                        format!("{failed} failed"),
                        if ok {
                            "All executed nodes passed".to_string()
                        } else {
                            format!("{failed} executed node(s) failed")
                        },
                    )
                }
                FlowAssertion::TotalFlowDurationLessThan { max_ms } => {
                    let ok = total_flow_duration_ms < *max_ms;
                    (
                        ok,
                        "Flow Duration".to_string(),
                        format!("< {max_ms} ms"),
                        format!("{total_flow_duration_ms} ms"),
                        format!(
                            "Total flow duration {total_flow_duration_ms} ms (limit < {max_ms} ms)"
                        ),
                    )
                }
            };

            EvaluatedAssertion {
                rule_id: rule.id.clone(),
                target,
                label,
                expected,
                actual,
                state: if passed {
                    AssertionState::Passed
                } else {
                    AssertionState::Failed
                },
                category,
                message,
            }
        })
        .collect()
}

fn evaluate_condition(
    cfg: &ConditionNodeConfig,
    last_status: Option<u16>,
    last_duration_ms: Option<u64>,
    last_passed: Option<bool>,
    last_json: Option<&Value>,
    ctx: &FlowRuntimeContext,
) -> (bool, String) {
    let (actual_opt, is_secret): (Option<String>, bool) = match &cfg.left {
        ConditionOperand::LastStatus => (last_status.map(|s| s.to_string()), false),
        ConditionOperand::LastResponseTimeMs => (last_duration_ms.map(|ms| ms.to_string()), false),
        ConditionOperand::LastNodePassed => (last_passed.map(|b| b.to_string()), false),
        ConditionOperand::LastJsonPath { path } => (
            last_json
                .and_then(|root| resolve_json_path(root, path))
                .map(json_value_to_string),
            false,
        ),
        ConditionOperand::Variable { name } => match ctx.get(name) {
            Some(e) => (Some(e.value.clone()), e.is_secret),
            None => (None, false),
        },
    };

    let display_actual = match &actual_opt {
        Some(v) if is_secret => mask_secret(v),
        Some(v) => v.clone(),
        None => "<missing>".to_string(),
    };

    let result = match cfg.op {
        ComparisonOp::Exists => actual_opt.as_deref().is_some_and(|s| !s.is_empty()),
        ComparisonOp::Equals => actual_opt.as_deref() == Some(cfg.right.as_str()),
        ComparisonOp::NotEquals => actual_opt.as_deref() != Some(cfg.right.as_str()),
        ComparisonOp::Contains => actual_opt
            .as_deref()
            .is_some_and(|s| s.contains(cfg.right.as_str())),
        ComparisonOp::Gt | ComparisonOp::Gte | ComparisonOp::Lt | ComparisonOp::Lte => {
            match (
                actual_opt
                    .as_deref()
                    .and_then(|s| s.trim().parse::<f64>().ok()),
                cfg.right.trim().parse::<f64>().ok(),
            ) {
                (Some(a), Some(b)) => compare_f64(a, cfg.op, b),
                _ => false,
            }
        }
    };

    (result, format!("actual={display_actual}"))
}

fn compare_f64(a: f64, op: ComparisonOp, b: f64) -> bool {
    match op {
        ComparisonOp::Equals => (a - b).abs() < f64::EPSILON,
        ComparisonOp::NotEquals => (a - b).abs() >= f64::EPSILON,
        ComparisonOp::Gt => a > b,
        ComparisonOp::Gte => a >= b,
        ComparisonOp::Lt => a < b,
        ComparisonOp::Lte => a <= b,
        ComparisonOp::Contains | ComparisonOp::Exists => false,
    }
}

fn json_value_to_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

fn json_value_to_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn next_node_for_port(flow: &Flow, source_id: &str, port: EdgePort) -> Option<String> {
    flow.edges
        .iter()
        .find(|e| e.source_node_id == source_id && e.source_port == port)
        .map(|e| e.target_node_id.clone())
}

fn passed_trivial_node(node: &FlowNode, kind: &str) -> NodeExecutionResult {
    NodeExecutionResult {
        node_id: node.id.clone(),
        node_name: node.name.clone(),
        node_kind: kind.to_string(),
        status: NodeExecutionStatus::Passed,
        attempts: 1,
        method: None,
        resolved_url_redacted: None,
        status_code: None,
        duration_ms: 0,
        transport_ok: true,
        http_ok: true,
        assertions_ok: true,
        error: None,
        response: None,
        response_snapshot: None,
        assertions: Vec::new(),
        extracted_variables: Vec::new(),
        branch_taken: None,
    }
}

fn skipped_node_result(node: &FlowNode) -> NodeExecutionResult {
    NodeExecutionResult {
        node_id: node.id.clone(),
        node_name: node.name.clone(),
        node_kind: node.kind_label().to_string(),
        status: NodeExecutionStatus::Skipped,
        attempts: 0,
        method: None,
        resolved_url_redacted: None,
        status_code: None,
        duration_ms: 0,
        transport_ok: true,
        http_ok: true,
        assertions_ok: true,
        error: None,
        response: None,
        response_snapshot: None,
        assertions: Vec::new(),
        extracted_variables: Vec::new(),
        branch_taken: None,
    }
}

fn failed_node_result(
    node: &FlowNode,
    method: Option<String>,
    url: Option<String>,
    attempts: u32,
    message: String,
) -> NodeExecutionResult {
    NodeExecutionResult {
        node_id: node.id.clone(),
        node_name: node.name.clone(),
        node_kind: node.kind_label().to_string(),
        status: NodeExecutionStatus::Failed,
        attempts,
        method,
        resolved_url_redacted: url,
        status_code: None,
        duration_ms: 0,
        transport_ok: false,
        http_ok: false,
        assertions_ok: false,
        error: Some(message),
        response: None,
        response_snapshot: None,
        assertions: Vec::new(),
        extracted_variables: Vec::new(),
        branch_taken: None,
    }
}

fn cancelled_node_result(
    node: &FlowNode,
    method: Option<String>,
    url: Option<String>,
    attempts: u32,
) -> NodeExecutionResult {
    NodeExecutionResult {
        node_id: node.id.clone(),
        node_name: node.name.clone(),
        node_kind: node.kind_label().to_string(),
        status: NodeExecutionStatus::Cancelled,
        attempts,
        method,
        resolved_url_redacted: url,
        status_code: None,
        duration_ms: 0,
        transport_ok: false,
        http_ok: false,
        assertions_ok: false,
        error: Some("Cancelled".to_string()),
        response: None,
        response_snapshot: None,
        assertions: Vec::new(),
        extracted_variables: Vec::new(),
        branch_taken: None,
    }
}

async fn sleep_with_cancel(duration: Duration, mut cancel_rx: watch::Receiver<bool>) -> bool {
    if *cancel_rx.borrow() {
        return true;
    }
    tokio::select! {
        _ = tokio::time::sleep(duration) => false,
        _ = async {
            while cancel_rx.changed().await.is_ok() {
                if *cancel_rx.borrow() {
                    break;
                }
            }
        } => true,
    }
}

#[allow(clippy::too_many_arguments)]
fn push_log<F>(
    run: &mut FlowRunResult,
    on_event: &mut F,
    node_id: Option<String>,
    node_name: Option<String>,
    event: &str,
    message: impl Into<String>,
    level: FlowLogLevel,
    ctx: &FlowRuntimeContext,
) where
    F: FnMut(FlowExecutionEvent),
{
    let safe_msg = redact_diagnostics(&message.into(), &ctx.all_secret_values());
    let entry = FlowLogEntry {
        timestamp: Utc::now(),
        node_id,
        node_name,
        event: event.to_string(),
        message: safe_msg,
        level,
    };
    if run.logs.len() < MAX_LOG_ENTRIES {
        run.logs.push(entry.clone());
    }
    on_event(FlowExecutionEvent::Log(entry));
}

fn push_console<F>(
    run: &mut FlowRunResult,
    on_event: &mut F,
    node_name: &str,
    message: impl Into<String>,
    level: FlowLogLevel,
    ctx: &FlowRuntimeContext,
) where
    F: FnMut(FlowExecutionEvent),
{
    let safe_msg = redact_diagnostics(&message.into(), &ctx.all_secret_values());
    let entry = FlowConsoleEntry {
        timestamp: Utc::now(),
        node_name: node_name.to_string(),
        message: safe_msg,
        level,
    };
    if run.console.len() < MAX_CONSOLE_ENTRIES {
        run.console.push(entry.clone());
    }
    on_event(FlowExecutionEvent::Console(entry));
}
