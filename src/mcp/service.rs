use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::{json, Value};
use tokio::sync::{oneshot, watch};
use uuid::Uuid;

use crate::core::collection::{Collection, Folder};
use crate::core::environment::{Environment, Variable, VariableResolver};
use crate::core::flow::{
    execute_flow_batch, flow_path_summary, requires_run_confirmation, validate_flow, Flow,
    FlowAssertionRule, FlowDataset, FlowEdge, FlowExecutionInput, FlowExecutionSettings,
    FlowIterationSettings, FlowLifecycleStep, FlowNode, FlowNodeKind, FlowRunMode, FlowRunResult,
    FlowSchemaDefinition, FlowVariable,
};
use crate::core::import_export::curl::parse_curl;
use crate::core::request::{ApiRequest, HttpMethod, KeyValuePair, RequestBody};
use crate::errors::AppError;
use crate::history::HistoryEntry;
use crate::mcp::network_guard::NetworkGuardPolicy;
use crate::mcp::policy::{
    check_delete_confirmation, check_delete_confirmation_for, check_enabled,
    check_execution_confirmation, check_permission, McpPermission, PolicyError,
};
use crate::mcp::redaction::{
    redact_environment_for_mcp, redact_flow_for_mcp, redact_flow_run_for_mcp,
    redact_history_entry_for_mcp, redact_request_for_mcp, redact_response_for_mcp,
    redact_url_query, sanitize_activity_summary,
};
use crate::mcp::{McpActivityEntry, McpActivityStatus};
use crate::network::HttpExecutor;
use crate::settings::AppSettings;
use crate::storage::Database;

#[derive(Debug, Clone)]
pub struct McpToolOutput {
    pub payload: Value,
    pub is_error: bool,
}

impl McpToolOutput {
    fn ok(payload: Value) -> Self {
        Self {
            payload,
            is_error: false,
        }
    }

    fn err(code: &str, message: impl Into<String>) -> Self {
        let msg = message.into();
        Self {
            payload: json!({
                "error": code,
                "message": msg,
            }),
            is_error: true,
        }
    }

    fn policy(err: PolicyError) -> Self {
        Self {
            payload: err.to_payload(),
            is_error: true,
        }
    }
}

struct ExecutionGuard {
    map: Arc<Mutex<HashMap<String, oneshot::Sender<()>>>>,
    id: String,
}

impl Drop for ExecutionGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.map.lock() {
            guard.remove(&self.id);
        }
    }
}

/// Transport-agnostic MCP service reusing Ruvia's SQLite repository, cURL parser,
/// variable resolver, and async HTTP executor.
#[derive(Clone)]
pub struct McpService {
    db: Database,
    executor: HttpExecutor,
    active_executions: Arc<Mutex<HashMap<String, oneshot::Sender<()>>>>,
}

impl McpService {
    pub fn new(db: Database) -> Self {
        let _ = db.repo().mark_interrupted_flow_runs();
        Self {
            db,
            executor: HttpExecutor::new(),
            active_executions: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Cancel all currently active executions (used during graceful server shutdown).
    pub fn cancel_all(&self) {
        if let Ok(mut map) = self.active_executions.lock() {
            for (_, tx) in map.drain() {
                let _ = tx.send(());
            }
        }
    }

    pub async fn call_tool(&self, tool_name: &str, arguments: Value) -> McpToolOutput {
        let started = Instant::now();
        let settings = match self.db.repo().load_settings() {
            Ok(s) => s,
            Err(e) => {
                let out = McpToolOutput::err("database_error", e.user_message());
                self.log_activity(
                    tool_name,
                    McpActivityStatus::Error,
                    &e.user_message(),
                    started.elapsed().as_millis() as u64,
                    &[],
                );
                return out;
            }
        };

        if let Err(err) = check_enabled(&settings.mcp) {
            let msg = err.to_message();
            self.log_activity(
                tool_name,
                McpActivityStatus::Denied,
                &msg,
                started.elapsed().as_millis() as u64,
                &[],
            );
            return McpToolOutput::policy(err);
        }

        if !arguments.is_object() && !arguments.is_null() {
            let msg = "Tool arguments must be a JSON object.".to_string();
            self.log_activity(
                tool_name,
                McpActivityStatus::Error,
                &msg,
                started.elapsed().as_millis() as u64,
                &[],
            );
            return McpToolOutput::err("validation_error", msg);
        }

        let args = if arguments.is_null() {
            json!({})
        } else {
            arguments
        };

        let (output, status, summary, secrets) = self.dispatch(tool_name, &args, &settings).await;
        self.log_activity(
            tool_name,
            status,
            &summary,
            started.elapsed().as_millis() as u64,
            &secrets,
        );
        output
    }

    async fn dispatch(
        &self,
        tool_name: &str,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        match tool_name {
            "list_workspaces" => self.handle_list_workspaces(settings),
            "list_collections" => self.handle_list_collections(args, settings),
            "list_folders" => self.handle_list_folders(args, settings),
            "list_requests" => self.handle_list_requests(args, settings),
            "get_request" => self.handle_get_request(args, settings),
            "list_environments" => self.handle_list_environments(args, settings),
            "get_environment" => self.handle_get_environment(args, settings),
            "search_history" => self.handle_search_history(args, settings),
            "get_request_history" => self.handle_get_request_history(args, settings),
            "create_folder" => self.handle_create_folder(args, settings),
            "update_folder" => self.handle_update_folder(args, settings),
            "move_folder" => self.handle_move_folder(args, settings),
            "delete_folder" => self.handle_delete_folder(args, settings),
            "create_request" => self.handle_create_request(args, settings),
            "create_request_from_curl" => self.handle_create_request_from_curl(args, settings),
            "update_request" => self.handle_update_request(args, settings),
            "duplicate_request" => self.handle_duplicate_request(args, settings),
            "move_request" => self.handle_move_request(args, settings),
            "delete_request" => self.handle_delete_request(args, settings),
            "send_request" => self.handle_send_request(args, settings).await,
            "send_raw_request" => self.handle_send_raw_request(args, settings).await,
            "run_collection" => self.handle_run_collection(args, settings).await,
            "cancel_execution" => self.handle_cancel_execution(args, settings),
            "list_flows" => self.handle_list_flows(args, settings),
            "get_flow" => self.handle_get_flow(args, settings),
            "create_flow" => self.handle_create_flow(args, settings),
            "update_flow" => self.handle_update_flow(args, settings),
            "delete_flow" => self.handle_delete_flow(args, settings),
            "validate_flow" => self.handle_validate_flow(args, settings),
            "run_flow" => self.handle_run_flow(args, settings).await,
            "list_flow_runs" => self.handle_list_flow_runs(args, settings),
            "get_flow_run" => self.handle_get_flow_run(args, settings),
            other => (
                McpToolOutput::err("unknown_tool", format!("Unknown MCP tool '{other}'.")),
                McpActivityStatus::Error,
                format!("Unknown tool '{other}'"),
                Vec::new(),
            ),
        }
    }

    fn log_activity(
        &self,
        tool_name: &str,
        status: McpActivityStatus,
        summary: &str,
        duration_ms: u64,
        secrets: &[String],
    ) {
        let safe_summary = sanitize_activity_summary(summary, secrets);
        let entry = McpActivityEntry::new(tool_name, status, safe_summary, duration_ms);
        let _ = self.db.repo().record_mcp_activity(&entry);
    }

    fn require_perm(
        settings: &AppSettings,
        perm: McpPermission,
        tool: &str,
    ) -> Option<(McpToolOutput, McpActivityStatus, String, Vec<String>)> {
        match check_permission(&settings.mcp, perm, tool) {
            Ok(()) => None,
            Err(err) => {
                let msg = err.to_message();
                Some((
                    McpToolOutput::policy(err),
                    McpActivityStatus::Denied,
                    msg,
                    Vec::new(),
                ))
            }
        }
    }

    fn resolve_workspace_id(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> Result<String, AppError> {
        if let Some(id) = opt_str(args, "workspace_id") {
            return Ok(id);
        }
        let workspaces = self.db.repo().list_workspaces()?;
        if let Some(ref active) = settings.active_workspace_id {
            if workspaces.iter().any(|w| w.id == *active) {
                return Ok(active.clone());
            }
        }
        workspaces
            .first()
            .map(|w| w.id.clone())
            .ok_or_else(|| AppError::NotFound("no workspace found".to_string()))
    }

    fn collect_workspace_secrets(
        &self,
        workspace_id: &str,
        collection_id: Option<&str>,
    ) -> Vec<String> {
        let repo = self.db.repo();
        let mut secrets = Vec::new();
        if let Ok(globals) = repo.list_global_variables() {
            for v in globals {
                if v.is_secret && !v.effective_value().is_empty() {
                    secrets.push(v.effective_value().to_string());
                }
            }
        }
        if let Ok(envs) = repo.list_environments(workspace_id) {
            for env in envs {
                for v in env.variables {
                    if v.is_secret && !v.effective_value().is_empty() {
                        secrets.push(v.effective_value().to_string());
                    }
                }
            }
        }
        if let Some(cid) = collection_id {
            if let Ok(Some(col)) = repo.get_collection(cid) {
                for v in col.variables {
                    if v.is_secret && !v.effective_value().is_empty() {
                        secrets.push(v.effective_value().to_string());
                    }
                }
            }
        }
        secrets
    }

    fn ensure_collection_and_folder(
        &self,
        collection_id: &str,
        folder_id: Option<&str>,
    ) -> Result<Collection, AppError> {
        let repo = self.db.repo();
        let col = repo
            .get_collection(collection_id)?
            .ok_or_else(|| AppError::NotFound(format!("collection '{collection_id}'")))?;
        if let Some(fid) = folder_id {
            let folders = repo.list_folders(collection_id)?;
            if !folders.iter().any(|f| f.id == fid) {
                return Err(AppError::Validation(format!(
                    "folder '{fid}' does not exist in collection '{collection_id}'"
                )));
            }
        }
        Ok(col)
    }

    fn build_resolver_and_collection(
        &self,
        workspace_id: &str,
        collection_id: Option<&str>,
        env_override_id: Option<&str>,
        settings: &AppSettings,
    ) -> Result<(VariableResolver, Option<Collection>, Option<Environment>), AppError> {
        let repo = self.db.repo();
        let collection = match collection_id {
            Some(cid) => repo.get_collection(cid)?,
            None => None,
        };
        let env_id = env_override_id.or(settings.active_environment_id.as_deref());
        let environment = match env_id {
            Some(eid) => match repo.get_environment(eid)? {
                Some(e) if e.workspace_id == workspace_id || env_override_id.is_some() => Some(e),
                Some(_) => None,
                None if env_override_id.is_some() => {
                    return Err(AppError::NotFound(format!("environment '{eid}'")));
                }
                None => None,
            },
            None => None,
        };
        let globals: Vec<Variable> = repo.list_global_variables().unwrap_or_default();
        let col_vars = collection
            .as_ref()
            .map(|c| c.variables.as_slice())
            .unwrap_or(&[]);
        let env_vars = environment
            .as_ref()
            .map(|e| e.variables.as_slice())
            .unwrap_or(&[]);
        let resolver = VariableResolver::new(&[], col_vars, env_vars, &globals);
        Ok((resolver, collection, environment))
    }

    fn register_execution(
        &self,
        requested_id: Option<String>,
    ) -> (String, oneshot::Receiver<()>, ExecutionGuard) {
        let exec_id = requested_id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let (tx, rx) = oneshot::channel();
        if let Ok(mut map) = self.active_executions.lock() {
            map.insert(exec_id.clone(), tx);
        }
        let guard = ExecutionGuard {
            map: self.active_executions.clone(),
            id: exec_id.clone(),
        };
        (exec_id, rx, guard)
    }

    fn build_exec_settings(
        settings: &AppSettings,
        timeout_override_ms: Option<u64>,
    ) -> AppSettings {
        let mut exec_settings = settings.clone();
        exec_settings.max_response_bytes = settings
            .mcp
            .max_response_bytes
            .min(settings.max_response_bytes)
            .max(1024);
        exec_settings.default_timeout_ms = timeout_override_ms
            .unwrap_or(settings.mcp.default_timeout_ms)
            .clamp(100, 300_000);
        exec_settings
    }

    // -------------------------------------------------------------------------
    // Read / Discovery Handlers
    // -------------------------------------------------------------------------

    fn handle_list_workspaces(
        &self,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Read, "list_workspaces") {
            return denied;
        }
        match self.db.repo().list_workspaces() {
            Ok(list) => {
                let count = list.len();
                let items: Vec<Value> = list
                    .into_iter()
                    .map(|w| {
                        json!({
                            "id": w.id,
                            "name": w.name,
                            "description": w.description,
                            "created_at": w.created_at.to_rfc3339(),
                            "updated_at": w.updated_at.to_rfc3339(),
                        })
                    })
                    .collect();
                (
                    McpToolOutput::ok(json!({ "workspaces": items, "count": count })),
                    McpActivityStatus::Ok,
                    format!("Listed {count} workspace(s)"),
                    Vec::new(),
                )
            }
            Err(e) => err_tuple("database_error", e),
        }
    }

    fn handle_list_collections(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Read, "list_collections")
        {
            return denied;
        }
        let ws_id = match self.resolve_workspace_id(args, settings) {
            Ok(id) => id,
            Err(e) => return err_tuple("not_found", e),
        };
        let repo = self.db.repo();
        match repo.list_collections(&ws_id) {
            Ok(cols) => {
                let count = cols.len();
                let items: Vec<Value> = cols
                    .into_iter()
                    .map(|c| {
                        let req_count = repo
                            .list_requests_in_collection(&c.id)
                            .map(|r| r.len())
                            .unwrap_or(0);
                        let folder_count = repo.list_folders(&c.id).map(|f| f.len()).unwrap_or(0);
                        json!({
                            "id": c.id,
                            "workspace_id": c.workspace_id,
                            "name": c.name,
                            "description": c.description,
                            "folder_count": folder_count,
                            "request_count": req_count,
                            "sort_order": c.sort_order,
                            "updated_at": c.updated_at.to_rfc3339(),
                        })
                    })
                    .collect();
                (
                    McpToolOutput::ok(json!({
                        "workspace_id": ws_id,
                        "collections": items,
                        "count": count,
                    })),
                    McpActivityStatus::Ok,
                    format!("Listed {count} collection(s)"),
                    Vec::new(),
                )
            }
            Err(e) => err_tuple("database_error", e),
        }
    }

    fn handle_list_folders(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Read, "list_folders") {
            return denied;
        }
        let collection_id = match req_str(args, "collection_id") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        if let Err(e) = self.ensure_collection_and_folder(&collection_id, None) {
            return err_tuple("not_found", e);
        }
        match self.db.repo().list_folders(&collection_id) {
            Ok(folders) => {
                let count = folders.len();
                let items: Vec<Value> = folders
                    .into_iter()
                    .map(|f| {
                        json!({
                            "id": f.id,
                            "collection_id": f.collection_id,
                            "parent_folder_id": f.parent_folder_id,
                            "name": f.name,
                            "description": f.description,
                            "sort_order": f.sort_order,
                        })
                    })
                    .collect();
                (
                    McpToolOutput::ok(json!({
                        "collection_id": collection_id,
                        "folders": items,
                        "count": count,
                    })),
                    McpActivityStatus::Ok,
                    format!("Listed {count} folder(s)"),
                    Vec::new(),
                )
            }
            Err(e) => err_tuple("database_error", e),
        }
    }

    fn handle_list_requests(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Read, "list_requests") {
            return denied;
        }
        let collection_id = match req_str(args, "collection_id") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        let folder_filter = opt_str(args, "folder_id");
        let col = match self.ensure_collection_and_folder(&collection_id, folder_filter.as_deref())
        {
            Ok(c) => c,
            Err(e) => return err_tuple("not_found", e),
        };
        let secrets = self.collect_workspace_secrets(&col.workspace_id, Some(&col.id));
        match self.db.repo().list_requests_in_collection(&collection_id) {
            Ok(reqs) => {
                let items: Vec<Value> = reqs
                    .into_iter()
                    .filter(|r| match folder_filter.as_deref() {
                        Some(fid) => r.folder_id.as_deref() == Some(fid),
                        None => true,
                    })
                    .map(|r| {
                        json!({
                            "id": r.id,
                            "collection_id": r.collection_id,
                            "folder_id": r.folder_id,
                            "name": r.name,
                            "method": r.method.as_str(),
                            "url": redact_url_query(&r.url, &secrets),
                            "is_favorite": r.is_favorite,
                            "is_pinned": r.is_pinned,
                            "sort_order": r.sort_order,
                            "updated_at": r.updated_at.to_rfc3339(),
                        })
                    })
                    .collect();
                let count = items.len();
                (
                    McpToolOutput::ok(json!({
                        "collection_id": collection_id,
                        "requests": items,
                        "count": count,
                    })),
                    McpActivityStatus::Ok,
                    format!("Listed {count} request(s)"),
                    secrets,
                )
            }
            Err(e) => err_tuple("database_error", e),
        }
    }

    fn handle_get_request(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Read, "get_request") {
            return denied;
        }
        let request_id = match req_str(args, "request_id") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        let repo = self.db.repo();
        match repo.get_request(&request_id) {
            Ok(Some(req)) => {
                let ws_id = req
                    .collection_id
                    .as_deref()
                    .and_then(|cid| repo.get_collection(cid).ok().flatten())
                    .map(|c| c.workspace_id);
                let secrets = match ws_id {
                    Some(ref w) => self.collect_workspace_secrets(w, req.collection_id.as_deref()),
                    None => Vec::new(),
                };
                let summary = format!("Fetched {} {}", req.method.as_str(), req.name);
                (
                    McpToolOutput::ok(redact_request_for_mcp(&req, &secrets)),
                    McpActivityStatus::Ok,
                    summary,
                    secrets,
                )
            }
            Ok(None) => err_tuple(
                "not_found",
                AppError::NotFound(format!("request '{request_id}'")),
            ),
            Err(e) => err_tuple("database_error", e),
        }
    }

    fn handle_list_environments(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Read, "list_environments")
        {
            return denied;
        }
        let ws_id = match self.resolve_workspace_id(args, settings) {
            Ok(id) => id,
            Err(e) => return err_tuple("not_found", e),
        };
        match self.db.repo().list_environments(&ws_id) {
            Ok(envs) => {
                let count = envs.len();
                let items: Vec<Value> = envs
                    .into_iter()
                    .map(|e| {
                        let secret_count = e.variables.iter().filter(|v| v.is_secret).count();
                        json!({
                            "id": e.id,
                            "workspace_id": e.workspace_id,
                            "name": e.name,
                            "variable_count": e.variables.len(),
                            "secret_count": secret_count,
                            "is_active": settings.active_environment_id.as_deref() == Some(e.id.as_str()),
                            "updated_at": e.updated_at.to_rfc3339(),
                        })
                    })
                    .collect();
                (
                    McpToolOutput::ok(json!({
                        "workspace_id": ws_id,
                        "environments": items,
                        "count": count,
                    })),
                    McpActivityStatus::Ok,
                    format!("Listed {count} environment(s)"),
                    Vec::new(),
                )
            }
            Err(e) => err_tuple("database_error", e),
        }
    }

    fn handle_get_environment(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Read, "get_environment") {
            return denied;
        }
        let env_id = match req_str(args, "environment_id") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        match self.db.repo().get_environment(&env_id) {
            Ok(Some(env)) => {
                let secrets: Vec<String> = env
                    .variables
                    .iter()
                    .filter(|v| v.is_secret && !v.effective_value().is_empty())
                    .map(|v| v.effective_value().to_string())
                    .collect();
                let summary = format!("Fetched environment '{}'", env.name);
                (
                    McpToolOutput::ok(redact_environment_for_mcp(&env)),
                    McpActivityStatus::Ok,
                    summary,
                    secrets,
                )
            }
            Ok(None) => err_tuple(
                "not_found",
                AppError::NotFound(format!("environment '{env_id}'")),
            ),
            Err(e) => err_tuple("database_error", e),
        }
    }

    fn handle_search_history(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Read, "search_history") {
            return denied;
        }
        let ws_id = match self.resolve_workspace_id(args, settings) {
            Ok(id) => id,
            Err(e) => return err_tuple("not_found", e),
        };
        let query = opt_str(args, "query");
        let method = opt_str(args, "method");
        let status_code = args
            .get("status_code")
            .and_then(Value::as_u64)
            .and_then(|v| u16::try_from(v).ok());
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map(|v| v.clamp(1, 200) as usize)
            .unwrap_or(50);

        let secrets = self.collect_workspace_secrets(&ws_id, None);
        match self.db.repo().search_history(
            &ws_id,
            query.as_deref(),
            method.as_deref(),
            status_code,
            limit,
        ) {
            Ok(entries) => {
                let count = entries.len();
                let items: Vec<Value> = entries
                    .iter()
                    .map(|e| redact_history_entry_for_mcp(e, &secrets))
                    .collect();
                (
                    McpToolOutput::ok(json!({ "entries": items, "count": count })),
                    McpActivityStatus::Ok,
                    format!("Found {count} history entry(ies)"),
                    secrets,
                )
            }
            Err(e) => err_tuple("database_error", e),
        }
    }

    fn handle_get_request_history(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) =
            Self::require_perm(settings, McpPermission::Read, "get_request_history")
        {
            return denied;
        }
        let request_id = match req_str(args, "request_id") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map(|v| v.clamp(1, 100) as usize)
            .unwrap_or(20);
        let ws_id = self
            .db
            .repo()
            .get_request(&request_id)
            .ok()
            .flatten()
            .and_then(|r| r.collection_id)
            .and_then(|cid| self.db.repo().get_collection(&cid).ok().flatten())
            .map(|c| c.workspace_id);
        let secrets = ws_id
            .as_deref()
            .map(|w| self.collect_workspace_secrets(w, None))
            .unwrap_or_default();
        match self.db.repo().list_history_for_request(&request_id, limit) {
            Ok(entries) => {
                let count = entries.len();
                let items: Vec<Value> = entries
                    .iter()
                    .map(|e| redact_history_entry_for_mcp(e, &secrets))
                    .collect();
                (
                    McpToolOutput::ok(json!({
                        "request_id": request_id,
                        "entries": items,
                        "count": count,
                    })),
                    McpActivityStatus::Ok,
                    format!("Fetched {count} history entry(ies)"),
                    secrets,
                )
            }
            Err(e) => err_tuple("database_error", e),
        }
    }

    // -------------------------------------------------------------------------
    // Create / Edit / Organize Handlers
    // -------------------------------------------------------------------------

    fn handle_create_folder(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Create, "create_folder") {
            return denied;
        }
        let collection_id = match req_str(args, "collection_id") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        let parent_folder_id = args
            .get("parent_folder_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let name = match req_str(args, "name") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        if let Err(e) =
            self.ensure_collection_and_folder(&collection_id, parent_folder_id.as_deref())
        {
            return err_tuple("validation_error", e);
        }

        let repo = self.db.repo();
        let next_sort_order = repo
            .list_folders(&collection_id)
            .map(|folders| {
                folders
                    .iter()
                    .filter(|f| f.parent_folder_id.as_deref() == parent_folder_id.as_deref())
                    .map(|f| f.sort_order)
                    .max()
                    .map(|m| m + 1)
                    .unwrap_or(0)
            })
            .unwrap_or(0);

        let mut folder = Folder::new(collection_id, parent_folder_id, name);
        folder.sort_order = next_sort_order;
        if let Some(desc) = opt_str(args, "description") {
            folder.description = desc;
        }

        match repo.upsert_folder(&folder) {
            Ok(()) => {
                let summary = format!("Created folder '{}'", folder.name);
                (
                    McpToolOutput::ok(json!({
                        "folder_id": folder.id,
                        "folder": folder_to_json(&folder),
                    })),
                    McpActivityStatus::Ok,
                    summary,
                    Vec::new(),
                )
            }
            Err(e) => err_tuple("database_error", e),
        }
    }

    fn handle_update_folder(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Edit, "update_folder") {
            return denied;
        }
        let folder_id = match req_str(args, "folder_id") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        let repo = self.db.repo();
        let mut folder = match repo.get_folder(&folder_id) {
            Ok(Some(f)) => f,
            Ok(None) => {
                return err_tuple(
                    "not_found",
                    AppError::NotFound(format!("folder '{folder_id}'")),
                );
            }
            Err(e) => return err_tuple("database_error", e),
        };

        let mut changed_fields = Vec::new();
        if let Some(name) = opt_str(args, "name") {
            folder.name = name;
            changed_fields.push("name");
        }
        if let Some(desc_val) = args.get("description") {
            if let Some(desc) = desc_val.as_str() {
                folder.description = desc.to_string();
                changed_fields.push("description");
            }
        }

        match repo.upsert_folder(&folder) {
            Ok(()) => {
                let summary = if changed_fields.is_empty() {
                    format!("No fields changed on folder '{}'", folder.name)
                } else {
                    format!(
                        "Updated folder '{}' ({})",
                        folder.name,
                        changed_fields.join(", ")
                    )
                };
                (
                    McpToolOutput::ok(json!({
                        "folder_id": folder.id,
                        "changed_fields": changed_fields,
                        "folder": folder_to_json(&folder),
                    })),
                    McpActivityStatus::Ok,
                    summary,
                    Vec::new(),
                )
            }
            Err(e) => err_tuple("database_error", e),
        }
    }

    fn handle_move_folder(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Edit, "move_folder") {
            return denied;
        }
        let folder_id = match req_str(args, "folder_id") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        let target_collection_id = match req_str(args, "target_collection_id") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        let target_parent_folder_id = args
            .get("target_parent_folder_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let insert_index = args
            .get("insert_index")
            .and_then(Value::as_u64)
            .map(|v| v as usize);

        match self.db.repo().move_folder(
            &folder_id,
            &target_collection_id,
            target_parent_folder_id.as_deref(),
            insert_index,
        ) {
            Ok(()) => {
                let summary =
                    format!("Moved folder '{folder_id}' to collection '{target_collection_id}'");
                (
                    McpToolOutput::ok(json!({
                        "folder_id": folder_id,
                        "target_collection_id": target_collection_id,
                        "target_parent_folder_id": target_parent_folder_id,
                        "moved": true,
                    })),
                    McpActivityStatus::Ok,
                    summary,
                    Vec::new(),
                )
            }
            Err(e) => err_tuple("validation_error", e),
        }
    }

    fn handle_delete_folder(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Delete, "delete_folder") {
            return denied;
        }
        let folder_id = match req_str(args, "folder_id") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        let confirmed = args
            .get("confirmed")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let repo = self.db.repo();
        let folder = match repo.get_folder(&folder_id) {
            Ok(Some(f)) => f,
            Ok(None) => {
                return err_tuple(
                    "not_found",
                    AppError::NotFound(format!("folder '{folder_id}'")),
                );
            }
            Err(e) => return err_tuple("database_error", e),
        };

        let all_folders = repo.list_folders(&folder.collection_id).unwrap_or_default();
        let all_requests = repo
            .list_requests_in_collection(&folder.collection_id)
            .unwrap_or_default();

        // BFS to count all nested subfolders and requests that will be cascade-deleted.
        let mut subtree_ids = vec![folder.id.clone()];
        let mut queue = vec![folder.id.clone()];
        while let Some(current) = queue.pop() {
            for f in &all_folders {
                if f.parent_folder_id.as_deref() == Some(current.as_str())
                    && !subtree_ids.contains(&f.id)
                {
                    subtree_ids.push(f.id.clone());
                    queue.push(f.id.clone());
                }
            }
        }
        let nested_folder_count = subtree_ids.len().saturating_sub(1);
        let nested_request_count = all_requests
            .iter()
            .filter(|r| {
                r.folder_id
                    .as_deref()
                    .map(|fid| subtree_ids.iter().any(|id| id == fid))
                    .unwrap_or(false)
            })
            .count();

        let preview = json!({
            "folder_id": folder.id,
            "collection_id": folder.collection_id,
            "name": folder.name,
            "nested_folder_count": nested_folder_count,
            "nested_request_count": nested_request_count,
        });
        if let Err(err) = check_delete_confirmation_for("deleting folder", confirmed, preview) {
            let msg = err.to_message();
            return (
                McpToolOutput::policy(err),
                McpActivityStatus::ConfirmationRequired,
                msg,
                Vec::new(),
            );
        }

        match repo.delete_folder(&folder_id) {
            Ok(()) => {
                let summary = format!(
                    "Deleted folder '{}' ({nested_folder_count} nested folder(s), {nested_request_count} request(s))",
                    folder.name
                );
                (
                    McpToolOutput::ok(json!({
                        "folder_id": folder_id,
                        "deleted": true,
                        "deleted_nested_folders": nested_folder_count,
                        "deleted_nested_requests": nested_request_count,
                    })),
                    McpActivityStatus::Ok,
                    summary,
                    Vec::new(),
                )
            }
            Err(e) => err_tuple("database_error", e),
        }
    }

    fn handle_create_request(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Create, "create_request")
        {
            return denied;
        }
        let collection_id = match req_str(args, "collection_id") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        let folder_id = opt_str(args, "folder_id");
        let name = match req_str(args, "name") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        let method_raw = match req_str(args, "method") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        let url = match req_str(args, "url") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        let col = match self.ensure_collection_and_folder(&collection_id, folder_id.as_deref()) {
            Ok(c) => c,
            Err(e) => return err_tuple("validation_error", e),
        };

        let mut req = ApiRequest::new(name, HttpMethod::parse(&method_raw), url);
        req.collection_id = Some(collection_id);
        req.folder_id = folder_id;
        if let Some(desc) = opt_str(args, "description") {
            req.description = desc;
        }
        if let Some(params_val) = args.get("params") {
            match parse_kv_array(params_val, "params") {
                Ok(p) => req.params = p,
                Err(e) => return err_tuple("validation_error", e),
            }
        }
        if let Some(headers_val) = args.get("headers") {
            match parse_kv_array(headers_val, "headers") {
                Ok(h) => req.headers = h,
                Err(e) => return err_tuple("validation_error", e),
            }
        }
        if let Some(body_val) = args.get("body") {
            match parse_body_value(body_val) {
                Ok(b) => req.body = b,
                Err(e) => return err_tuple("validation_error", e),
            }
        }

        let secrets = self.collect_workspace_secrets(&col.workspace_id, Some(&col.id));
        match self.db.repo().upsert_request(&req) {
            Ok(()) => {
                let summary = format!("Created {} '{}'", req.method.as_str(), req.name);
                (
                    McpToolOutput::ok(json!({
                        "request_id": req.id,
                        "request": redact_request_for_mcp(&req, &secrets),
                    })),
                    McpActivityStatus::Ok,
                    summary,
                    secrets,
                )
            }
            Err(e) => err_tuple("database_error", e),
        }
    }

    fn handle_create_request_from_curl(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) =
            Self::require_perm(settings, McpPermission::Create, "create_request_from_curl")
        {
            return denied;
        }
        let collection_id = match req_str(args, "collection_id") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        let folder_id = opt_str(args, "folder_id");
        let curl_input = match req_str(args, "curl") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        let custom_name = opt_str(args, "name");
        let save_as_draft = args
            .get("save_as_draft_if_incomplete")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let col = match self.ensure_collection_and_folder(&collection_id, folder_id.as_deref()) {
            Ok(c) => c,
            Err(e) => return err_tuple("validation_error", e),
        };
        let secrets = self.collect_workspace_secrets(&col.workspace_id, Some(&col.id));

        // Pure data parsing via Ruvia's cURL tokenizer — NEVER executes shell commands.
        let (mut req, warnings, saved_as_draft) = match parse_curl(&curl_input) {
            Ok((parsed, warns)) => (parsed, warns, false),
            Err(parse_err) => {
                if save_as_draft {
                    let draft_name = custom_name
                        .clone()
                        .unwrap_or_else(|| "Draft cURL Request".to_string());
                    let mut draft = ApiRequest::new(draft_name, HttpMethod::Get, "");
                    draft.description = format!(
                        "Draft saved from incomplete cURL input: {}",
                        parse_err.user_message()
                    );
                    (draft, vec![parse_err.to_string()], true)
                } else {
                    let msg = format!(
                        "Failed to parse cURL command: {}. Set save_as_draft_if_incomplete=true to store a draft.",
                        parse_err
                    );
                    return (
                        McpToolOutput::err("curl_parse_error", &msg),
                        McpActivityStatus::Error,
                        msg,
                        secrets,
                    );
                }
            }
        };

        // Always assign a fresh UUID so duplicate names never overwrite existing requests.
        req.id = Uuid::new_v4().to_string();
        req.collection_id = Some(collection_id);
        req.folder_id = folder_id;
        if let Some(name) = custom_name {
            req.name = name;
        }

        match self.db.repo().upsert_request(&req) {
            Ok(()) => {
                let summary = if saved_as_draft {
                    format!("Saved draft cURL request '{}'", req.name)
                } else {
                    format!(
                        "Created {} '{}' from cURL ({} warning(s))",
                        req.method.as_str(),
                        req.name,
                        warnings.len()
                    )
                };
                (
                    McpToolOutput::ok(json!({
                        "request_id": req.id,
                        "saved_as_draft": saved_as_draft,
                        "warnings": warnings,
                        "request": redact_request_for_mcp(&req, &secrets),
                    })),
                    McpActivityStatus::Ok,
                    summary,
                    secrets,
                )
            }
            Err(e) => err_tuple("database_error", e),
        }
    }

    fn handle_update_request(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Edit, "update_request") {
            return denied;
        }
        let request_id = match req_str(args, "request_id") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        let repo = self.db.repo();
        let mut req = match repo.get_request(&request_id) {
            Ok(Some(r)) => r,
            Ok(None) => {
                return err_tuple(
                    "not_found",
                    AppError::NotFound(format!("request '{request_id}'")),
                );
            }
            Err(e) => return err_tuple("database_error", e),
        };

        let mut changed_fields = Vec::new();
        if let Some(name) = opt_str(args, "name") {
            req.name = name;
            changed_fields.push("name");
        }
        if let Some(desc_val) = args.get("description") {
            if let Some(desc) = desc_val.as_str() {
                req.description = desc.to_string();
                changed_fields.push("description");
            }
        }
        if let Some(method_str) = opt_str(args, "method") {
            req.method = HttpMethod::parse(&method_str);
            changed_fields.push("method");
        }
        if let Some(url) = opt_str(args, "url") {
            req.url = url;
            changed_fields.push("url");
        }
        if let Some(params_val) = args.get("params") {
            match parse_kv_array(params_val, "params") {
                Ok(p) => {
                    req.params = p;
                    changed_fields.push("params");
                }
                Err(e) => return err_tuple("validation_error", e),
            }
        }
        if let Some(headers_val) = args.get("headers") {
            match parse_kv_array(headers_val, "headers") {
                Ok(h) => {
                    req.headers = h;
                    changed_fields.push("headers");
                }
                Err(e) => return err_tuple("validation_error", e),
            }
        }
        if let Some(body_val) = args.get("body") {
            match parse_body_value(body_val) {
                Ok(b) => {
                    req.body = b;
                    changed_fields.push("body");
                }
                Err(e) => return err_tuple("validation_error", e),
            }
        }

        let ws_id = req
            .collection_id
            .as_deref()
            .and_then(|cid| repo.get_collection(cid).ok().flatten())
            .map(|c| c.workspace_id);
        let secrets = ws_id
            .as_deref()
            .map(|w| self.collect_workspace_secrets(w, req.collection_id.as_deref()))
            .unwrap_or_default();

        match repo.upsert_request(&req) {
            Ok(()) => {
                let summary = if changed_fields.is_empty() {
                    format!("No fields changed on '{}'", req.name)
                } else {
                    format!("Updated '{}' ({})", req.name, changed_fields.join(", "))
                };
                (
                    McpToolOutput::ok(json!({
                        "request_id": req.id,
                        "changed_fields": changed_fields,
                        "request": redact_request_for_mcp(&req, &secrets),
                    })),
                    McpActivityStatus::Ok,
                    summary,
                    secrets,
                )
            }
            Err(e) => err_tuple("database_error", e),
        }
    }

    fn handle_duplicate_request(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) =
            Self::require_perm(settings, McpPermission::Create, "duplicate_request")
        {
            return denied;
        }
        let request_id = match req_str(args, "request_id") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        let repo = self.db.repo();
        let src = match repo.get_request(&request_id) {
            Ok(Some(r)) => r,
            Ok(None) => {
                return err_tuple(
                    "not_found",
                    AppError::NotFound(format!("request '{request_id}'")),
                );
            }
            Err(e) => return err_tuple("database_error", e),
        };

        let mut copy = src.clone();
        copy.id = Uuid::new_v4().to_string();
        copy.name = opt_str(args, "new_name").unwrap_or_else(|| format!("{} (Copy)", src.name));
        copy.sort_order = src.sort_order + 1;
        let ws_id = copy
            .collection_id
            .as_deref()
            .and_then(|cid| repo.get_collection(cid).ok().flatten())
            .map(|c| c.workspace_id);
        let secrets = ws_id
            .as_deref()
            .map(|w| self.collect_workspace_secrets(w, copy.collection_id.as_deref()))
            .unwrap_or_default();

        match repo.upsert_request(&copy) {
            Ok(()) => {
                let summary = format!("Duplicated '{}' -> '{}'", src.name, copy.name);
                (
                    McpToolOutput::ok(json!({
                        "source_request_id": src.id,
                        "request_id": copy.id,
                        "request": redact_request_for_mcp(&copy, &secrets),
                    })),
                    McpActivityStatus::Ok,
                    summary,
                    secrets,
                )
            }
            Err(e) => err_tuple("database_error", e),
        }
    }

    fn handle_move_request(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Edit, "move_request") {
            return denied;
        }
        let request_id = match req_str(args, "request_id") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        let target_collection_id = match req_str(args, "target_collection_id") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        let target_folder_id = args
            .get("target_folder_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let insert_index = args
            .get("insert_index")
            .and_then(Value::as_u64)
            .map(|v| v as usize);

        match self.db.repo().move_request(
            &request_id,
            &target_collection_id,
            target_folder_id.as_deref(),
            insert_index,
        ) {
            Ok(()) => {
                let summary =
                    format!("Moved request '{request_id}' to collection '{target_collection_id}'");
                (
                    McpToolOutput::ok(json!({
                        "request_id": request_id,
                        "target_collection_id": target_collection_id,
                        "target_folder_id": target_folder_id,
                        "moved": true,
                    })),
                    McpActivityStatus::Ok,
                    summary,
                    Vec::new(),
                )
            }
            Err(e) => err_tuple("validation_error", e),
        }
    }

    fn handle_delete_request(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Delete, "delete_request")
        {
            return denied;
        }
        let request_id = match req_str(args, "request_id") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        let confirmed = args
            .get("confirmed")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let repo = self.db.repo();
        let req = match repo.get_request(&request_id) {
            Ok(Some(r)) => r,
            Ok(None) => {
                return err_tuple(
                    "not_found",
                    AppError::NotFound(format!("request '{request_id}'")),
                );
            }
            Err(e) => return err_tuple("database_error", e),
        };

        let preview = json!({
            "request_id": req.id,
            "name": req.name,
            "method": req.method.as_str(),
            "url": redact_url_query(&req.url, &[]),
        });
        if let Err(err) = check_delete_confirmation(confirmed, preview) {
            let msg = err.to_message();
            return (
                McpToolOutput::policy(err),
                McpActivityStatus::ConfirmationRequired,
                msg,
                Vec::new(),
            );
        }

        match repo.delete_request(&request_id) {
            Ok(()) => {
                let summary = format!("Deleted request '{}'", req.name);
                (
                    McpToolOutput::ok(json!({
                        "request_id": request_id,
                        "deleted": true,
                    })),
                    McpActivityStatus::Ok,
                    summary,
                    Vec::new(),
                )
            }
            Err(e) => err_tuple("database_error", e),
        }
    }

    // -------------------------------------------------------------------------
    // Execution Handlers
    // -------------------------------------------------------------------------

    async fn handle_send_request(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Execute, "send_request") {
            return denied;
        }
        let request_id = match req_str(args, "request_id") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        let env_override = opt_str(args, "environment_id");
        let requested_exec_id = opt_str(args, "execution_id");
        let timeout_override = args.get("timeout_ms").and_then(Value::as_u64);
        let confirmed = args
            .get("confirmed")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let repo = self.db.repo();
        let req = match repo.get_request(&request_id) {
            Ok(Some(r)) => r,
            Ok(None) => {
                return err_tuple(
                    "not_found",
                    AppError::NotFound(format!("request '{request_id}'")),
                );
            }
            Err(e) => return err_tuple("database_error", e),
        };

        let preview = json!({
            "request_id": req.id,
            "name": req.name,
            "method": req.method.as_str(),
            "url": redact_url_query(&req.url, &[]),
        });
        if let Err(err) = check_execution_confirmation(
            &settings.mcp,
            &req.method,
            confirmed,
            "sending saved request",
            preview,
        ) {
            let msg = err.to_message();
            return (
                McpToolOutput::policy(err),
                McpActivityStatus::ConfirmationRequired,
                msg,
                Vec::new(),
            );
        }

        let ws_id = req
            .collection_id
            .as_deref()
            .and_then(|cid| repo.get_collection(cid).ok().flatten())
            .map(|c| c.workspace_id)
            .unwrap_or_else(|| settings.active_workspace_id.clone().unwrap_or_default());

        let (resolver, collection, _env) = match self.build_resolver_and_collection(
            &ws_id,
            req.collection_id.as_deref(),
            env_override.as_deref(),
            settings,
        ) {
            Ok(tuple) => tuple,
            Err(e) => return err_tuple("validation_error", e),
        };

        let col_headers = collection
            .as_ref()
            .map(|c| c.default_headers.as_slice())
            .unwrap_or(&[]);
        let col_auth = collection.as_ref().and_then(|c| c.default_auth.as_ref());
        let resolved = resolver.resolve_request(&req, col_headers, col_auth);
        let secrets = resolved.secret_values.clone();

        let (exec_id, cancel_rx, _guard) = self.register_execution(requested_exec_id);
        let exec_settings = Self::build_exec_settings(settings, timeout_override);
        let net_policy = NetworkGuardPolicy::new(settings.mcp.allow_private_networks);

        match self
            .executor
            .execute_with_network_policy(
                resolved,
                exec_settings.clone(),
                cancel_rx,
                Some(net_policy),
            )
            .await
        {
            Ok(resp) => {
                if settings.record_history && !ws_id.is_empty() {
                    let entry = HistoryEntry::from_execution(
                        &ws_id,
                        &req,
                        &resp,
                        settings.persist_sensitive_history,
                    );
                    let _ = repo.record_history(&entry);
                }
                let redacted_resp =
                    redact_response_for_mcp(&resp, exec_settings.max_response_bytes, &secrets);
                let summary = format!(
                    "{} {} -> {} ({} ms)",
                    req.method.as_str(),
                    req.name,
                    resp.status_code,
                    resp.duration_ms
                );
                (
                    McpToolOutput::ok(json!({
                        "execution_id": exec_id,
                        "request_id": req.id,
                        "response": redacted_resp,
                    })),
                    McpActivityStatus::Ok,
                    summary,
                    secrets,
                )
            }
            Err(AppError::Cancelled) => {
                let msg = format!("Execution '{exec_id}' cancelled");
                (
                    McpToolOutput::err("cancelled", &msg),
                    McpActivityStatus::Cancelled,
                    msg,
                    secrets,
                )
            }
            Err(AppError::PolicyBlocked(reason)) => (
                McpToolOutput::err("policy_blocked", &reason),
                McpActivityStatus::Denied,
                reason,
                secrets,
            ),
            Err(e) => {
                let msg = e.user_message();
                (
                    McpToolOutput::err("execution_error", &msg),
                    McpActivityStatus::Error,
                    msg,
                    secrets,
                )
            }
        }
    }

    async fn handle_send_raw_request(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) =
            Self::require_perm(settings, McpPermission::Execute, "send_raw_request")
        {
            return denied;
        }
        let method_raw = match req_str(args, "method") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        let url = match req_str(args, "url") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        let env_override = opt_str(args, "environment_id");
        let requested_exec_id = opt_str(args, "execution_id");
        let timeout_override = args.get("timeout_ms").and_then(Value::as_u64);
        let confirmed = args
            .get("confirmed")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let method = HttpMethod::parse(&method_raw);
        let preview = json!({
            "method": method.as_str(),
            "url": redact_url_query(&url, &[]),
            "ephemeral": true,
        });
        if let Err(err) = check_execution_confirmation(
            &settings.mcp,
            &method,
            confirmed,
            "sending raw ephemeral request",
            preview,
        ) {
            let msg = err.to_message();
            return (
                McpToolOutput::policy(err),
                McpActivityStatus::ConfirmationRequired,
                msg,
                Vec::new(),
            );
        }

        let mut req = ApiRequest::new("MCP Raw Request", method, url);
        if let Some(params_val) = args.get("params") {
            match parse_kv_array(params_val, "params") {
                Ok(p) => req.params = p,
                Err(e) => return err_tuple("validation_error", e),
            }
        }
        if let Some(headers_val) = args.get("headers") {
            match parse_kv_array(headers_val, "headers") {
                Ok(h) => req.headers = h,
                Err(e) => return err_tuple("validation_error", e),
            }
        }
        if let Some(body_val) = args.get("body") {
            match parse_body_value(body_val) {
                Ok(b) => req.body = b,
                Err(e) => return err_tuple("validation_error", e),
            }
        }

        let ws_id = self
            .resolve_workspace_id(args, settings)
            .unwrap_or_default();
        let (resolver, _col, _env) = match self.build_resolver_and_collection(
            &ws_id,
            None,
            env_override.as_deref(),
            settings,
        ) {
            Ok(t) => t,
            Err(e) => return err_tuple("validation_error", e),
        };
        let resolved = resolver.resolve_request(&req, &[], None);
        let secrets = resolved.secret_values.clone();

        let (exec_id, cancel_rx, _guard) = self.register_execution(requested_exec_id);
        let exec_settings = Self::build_exec_settings(settings, timeout_override);
        let net_policy = NetworkGuardPolicy::new(settings.mcp.allow_private_networks);

        // Intentionally never saves `req` into the `requests` table.
        match self
            .executor
            .execute_with_network_policy(
                resolved,
                exec_settings.clone(),
                cancel_rx,
                Some(net_policy),
            )
            .await
        {
            Ok(resp) => {
                let redacted_resp =
                    redact_response_for_mcp(&resp, exec_settings.max_response_bytes, &secrets);
                let summary = format!(
                    "Raw {} {} -> {} ({} ms)",
                    req.method.as_str(),
                    redact_url_query(&req.url, &secrets),
                    resp.status_code,
                    resp.duration_ms
                );
                (
                    McpToolOutput::ok(json!({
                        "execution_id": exec_id,
                        "ephemeral": true,
                        "response": redacted_resp,
                    })),
                    McpActivityStatus::Ok,
                    summary,
                    secrets,
                )
            }
            Err(AppError::Cancelled) => {
                let msg = format!("Execution '{exec_id}' cancelled");
                (
                    McpToolOutput::err("cancelled", &msg),
                    McpActivityStatus::Cancelled,
                    msg,
                    secrets,
                )
            }
            Err(AppError::PolicyBlocked(reason)) => (
                McpToolOutput::err("policy_blocked", &reason),
                McpActivityStatus::Denied,
                reason,
                secrets,
            ),
            Err(e) => {
                let msg = e.user_message();
                (
                    McpToolOutput::err("execution_error", &msg),
                    McpActivityStatus::Error,
                    msg,
                    secrets,
                )
            }
        }
    }

    async fn handle_run_collection(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Execute, "run_collection")
        {
            return denied;
        }
        let collection_id = match req_str(args, "collection_id") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        let env_override = opt_str(args, "environment_id");
        let requested_exec_id = opt_str(args, "execution_id");
        let delay_ms = args
            .get("delay_ms")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(5000);
        let confirmed = args
            .get("confirmed")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let repo = self.db.repo();
        let col = match repo.get_collection(&collection_id) {
            Ok(Some(c)) => c,
            Ok(None) => {
                return err_tuple(
                    "not_found",
                    AppError::NotFound(format!("collection '{collection_id}'")),
                );
            }
            Err(e) => return err_tuple("database_error", e),
        };
        let requests = match repo.list_requests_in_collection(&collection_id) {
            Ok(r) => r,
            Err(e) => return err_tuple("database_error", e),
        };

        // Check confirmation against the strictest HTTP method present in the collection.
        let check_method = requests
            .iter()
            .find(|r| !crate::mcp::policy::is_safe_method(&r.method))
            .map(|r| r.method.clone())
            .unwrap_or(HttpMethod::Get);
        let preview = json!({
            "collection_id": col.id,
            "collection_name": col.name,
            "request_count": requests.len(),
        });
        if let Err(err) = check_execution_confirmation(
            &settings.mcp,
            &check_method,
            confirmed,
            &format!("running collection '{}'", col.name),
            preview,
        ) {
            let msg = err.to_message();
            return (
                McpToolOutput::policy(err),
                McpActivityStatus::ConfirmationRequired,
                msg,
                Vec::new(),
            );
        }

        let (resolver, _, _) = match self.build_resolver_and_collection(
            &col.workspace_id,
            Some(&col.id),
            env_override.as_deref(),
            settings,
        ) {
            Ok(t) => t,
            Err(e) => return err_tuple("validation_error", e),
        };

        let (exec_id, mut cancel_rx, _guard) = self.register_execution(requested_exec_id);
        let exec_settings = Self::build_exec_settings(settings, None);
        let net_policy = NetworkGuardPolicy::new(settings.mcp.allow_private_networks);

        let mut all_secrets = resolver.secret_values();
        let mut items = Vec::with_capacity(requests.len());
        let mut passed = 0usize;
        let mut failed = 0usize;
        let mut cancelled = false;

        for (idx, req) in requests.iter().enumerate() {
            if cancel_rx.try_recv().is_ok() {
                cancelled = true;
                break;
            }
            let resolved =
                resolver.resolve_request(req, &col.default_headers, col.default_auth.as_ref());
            for s in &resolved.secret_values {
                if !all_secrets.contains(s) {
                    all_secrets.push(s.clone());
                }
            }

            let (_item_cancel_tx, item_cancel_rx) = oneshot::channel();
            let exec_fut = self.executor.execute_with_network_policy(
                resolved,
                exec_settings.clone(),
                item_cancel_rx,
                Some(net_policy),
            );
            let outcome = tokio::select! {
                res = exec_fut => Some(res),
                _ = &mut cancel_rx => None,
            };

            match outcome {
                None => {
                    cancelled = true;
                    break;
                }
                Some(Ok(resp)) => {
                    let assertions_ok = resp.assertion_results.iter().all(|a| a.passed);
                    if assertions_ok {
                        passed += 1;
                    } else {
                        failed += 1;
                    }
                    items.push(json!({
                        "request_id": req.id,
                        "name": req.name,
                        "method": req.method.as_str(),
                        "url": redact_url_query(&req.url, &all_secrets),
                        "status_code": resp.status_code,
                        "duration_ms": resp.duration_ms,
                        "passed": assertions_ok,
                        "assertions": resp.assertion_results,
                        "truncated": resp.truncated,
                    }));
                }
                Some(Err(e)) => {
                    failed += 1;
                    items.push(json!({
                        "request_id": req.id,
                        "name": req.name,
                        "method": req.method.as_str(),
                        "url": redact_url_query(&req.url, &all_secrets),
                        "passed": false,
                        "error": sanitize_activity_summary(&e.user_message(), &all_secrets),
                    }));
                }
            }

            if delay_ms > 0 && idx + 1 < requests.len() {
                tokio::select! {
                    _ = tokio::time::sleep(std::time::Duration::from_millis(delay_ms)) => {}
                    _ = &mut cancel_rx => {
                        cancelled = true;
                        break;
                    }
                }
            }
        }

        let total = requests.len();
        let completed = items.len();
        let summary = format!(
            "Ran collection '{}' ({completed}/{total}, {passed} passed, {failed} failed{})",
            col.name,
            if cancelled { ", cancelled" } else { "" }
        );
        let status = if cancelled {
            McpActivityStatus::Cancelled
        } else {
            McpActivityStatus::Ok
        };
        (
            McpToolOutput::ok(json!({
                "execution_id": exec_id,
                "collection_id": col.id,
                "total": total,
                "completed": completed,
                "passed": passed,
                "failed": failed,
                "cancelled": cancelled,
                "items": items,
            })),
            status,
            summary,
            all_secrets,
        )
    }

    fn handle_cancel_execution(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) =
            Self::require_perm(settings, McpPermission::Execute, "cancel_execution")
        {
            return denied;
        }
        let execution_id = match req_str(args, "execution_id") {
            Ok(v) => v,
            Err(e) => return err_tuple("validation_error", e),
        };
        let cancelled = if let Ok(mut map) = self.active_executions.lock() {
            if let Some(tx) = map.remove(&execution_id) {
                let _ = tx.send(());
                true
            } else {
                false
            }
        } else {
            false
        };
        let summary = if cancelled {
            format!("Cancelled execution '{execution_id}'")
        } else {
            format!("Execution '{execution_id}' not active")
        };
        (
            McpToolOutput::ok(json!({
                "execution_id": execution_id,
                "cancelled": cancelled,
            })),
            McpActivityStatus::Ok,
            summary,
            Vec::new(),
        )
    }

    // -------------------------------------------------------------------------
    // Request Flow Builder MCP Handlers (9 tools)
    // -------------------------------------------------------------------------

    fn known_request_ids_for_workspace(&self, workspace_id: &str) -> HashSet<String> {
        self.db
            .repo()
            .load_collection_trees(workspace_id)
            .unwrap_or_default()
            .into_iter()
            .flat_map(|c| c.requests.into_iter().map(|r| r.id))
            .collect()
    }

    fn handle_list_flows(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Read, "list_flows") {
            return denied;
        }
        let ws_id = match self.resolve_workspace_id(args, settings) {
            Ok(id) => id,
            Err(e) => return err_tuple("not_found", e),
        };
        let repo = self.db.repo();
        let flows = match repo.list_flows(&ws_id) {
            Ok(f) => f,
            Err(e) => return err_tuple("database_error", e),
        };
        let statuses = repo.latest_flow_run_statuses(&ws_id).unwrap_or_default();
        let items: Vec<Value> = flows
            .iter()
            .map(|f| {
                json!({
                    "id": f.id,
                    "workspace_id": f.workspace_id,
                    "name": f.name,
                    "description": f.description,
                    "tags": f.tags,
                    "path_summary": flow_path_summary(f),
                    "node_count": f.nodes.len(),
                    "edge_count": f.edges.len(),
                    "variable_count": f.variables.len(),
                    "assertion_count": f.assertions.len(),
                    "last_run_status": statuses.get(&f.id).map(|s| s.as_db_str()),
                    "updated_at": f.updated_at.to_rfc3339(),
                })
            })
            .collect();
        let summary = format!("Listed {} flow(s)", items.len());
        (
            McpToolOutput::ok(json!({ "workspace_id": ws_id, "flows": items })),
            McpActivityStatus::Ok,
            summary,
            Vec::new(),
        )
    }

    fn handle_get_flow(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Read, "get_flow") {
            return denied;
        }
        let flow_id = match req_str(args, "flow_id") {
            Ok(id) => id,
            Err(e) => return err_tuple("validation_error", e),
        };
        let flow = match self.db.repo().get_flow(&flow_id) {
            Ok(Some(f)) => f,
            Ok(None) => {
                return err_tuple("not_found", AppError::NotFound(format!("flow '{flow_id}'")))
            }
            Err(e) => return err_tuple("database_error", e),
        };
        let known_ids = self.known_request_ids_for_workspace(&flow.workspace_id);
        let validation = validate_flow(&flow, &known_ids);
        let payload = redact_flow_for_mcp(&flow, &validation);
        let summary = format!("Read flow '{}'", flow.name);
        (
            McpToolOutput::ok(payload),
            McpActivityStatus::Ok,
            summary,
            flow.secret_values(),
        )
    }

    fn handle_create_flow(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Create, "create_flow") {
            return denied;
        }
        let ws_id = match self.resolve_workspace_id(args, settings) {
            Ok(id) => id,
            Err(e) => return err_tuple("not_found", e),
        };
        let name = match req_str(args, "name") {
            Ok(n) => n,
            Err(e) => return err_tuple("validation_error", e),
        };

        let mut flow = if args.get("nodes").is_some() {
            Flow::empty(&ws_id, &name)
        } else {
            Flow::new(&ws_id, &name)
        };

        if let Some(desc) = args.get("description").and_then(Value::as_str) {
            flow.description = desc.to_string();
        }
        if let Some(tags_val) = args.get("tags") {
            match serde_json::from_value::<Vec<String>>(tags_val.clone()) {
                Ok(tags) => flow.tags = tags,
                Err(e) => {
                    return err_tuple(
                        "validation_error",
                        AppError::Validation(format!("Invalid 'tags': {e}")),
                    );
                }
            }
        }
        if let Some(nodes_val) = args.get("nodes") {
            match parse_flow_nodes(nodes_val) {
                Ok(nodes) => flow.nodes = nodes,
                Err(e) => return err_tuple("validation_error", e),
            }
        }
        if let Some(edges_val) = args.get("edges") {
            match parse_flow_edges(edges_val) {
                Ok(edges) => flow.edges = edges,
                Err(e) => return err_tuple("validation_error", e),
            }
        }
        if let Some(vars_val) = args.get("variables") {
            match parse_flow_variables(vars_val, &[]) {
                Ok(vars) => flow.variables = vars,
                Err(e) => return err_tuple("validation_error", e),
            }
        }
        if let Some(asserts_val) = args.get("assertions") {
            match serde_json::from_value::<Vec<FlowAssertionRule>>(asserts_val.clone()) {
                Ok(a) => flow.assertions = a,
                Err(e) => {
                    return err_tuple(
                        "validation_error",
                        AppError::Validation(format!("Invalid 'assertions': {e}")),
                    );
                }
            }
        }
        if let Some(settings_val) = args.get("settings") {
            match serde_json::from_value::<FlowExecutionSettings>(settings_val.clone()) {
                Ok(s) => flow.settings = s,
                Err(e) => {
                    return err_tuple(
                        "validation_error",
                        AppError::Validation(format!("Invalid 'settings': {e}")),
                    );
                }
            }
        }
        if let Err(e) = apply_part2_flow_fields(&mut flow, args) {
            return err_tuple("validation_error", e);
        }

        if let Err(e) = self.db.repo().upsert_flow(&flow) {
            return err_tuple("database_error", e);
        }
        let known_ids = self.known_request_ids_for_workspace(&ws_id);
        let validation = validate_flow(&flow, &known_ids);
        let payload = redact_flow_for_mcp(&flow, &validation);
        let summary = format!("Created flow '{}' ({} nodes)", flow.name, flow.nodes.len());
        (
            McpToolOutput::ok(payload),
            McpActivityStatus::Ok,
            summary,
            flow.secret_values(),
        )
    }

    fn handle_update_flow(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Edit, "update_flow") {
            return denied;
        }
        let flow_id = match req_str(args, "flow_id") {
            Ok(id) => id,
            Err(e) => return err_tuple("validation_error", e),
        };
        let mut flow = match self.db.repo().get_flow(&flow_id) {
            Ok(Some(f)) => f,
            Ok(None) => {
                return err_tuple("not_found", AppError::NotFound(format!("flow '{flow_id}'")))
            }
            Err(e) => return err_tuple("database_error", e),
        };
        let existing_vars = flow.variables.clone();

        if let Some(name) = opt_str(args, "name") {
            flow.name = name;
        }
        if let Some(desc) = args.get("description").and_then(Value::as_str) {
            flow.description = desc.to_string();
        }
        if let Some(tags_val) = args.get("tags") {
            match serde_json::from_value::<Vec<String>>(tags_val.clone()) {
                Ok(tags) => flow.tags = tags,
                Err(e) => {
                    return err_tuple(
                        "validation_error",
                        AppError::Validation(format!("Invalid 'tags': {e}")),
                    );
                }
            }
        }
        if let Some(nodes_val) = args.get("nodes") {
            match parse_flow_nodes(nodes_val) {
                Ok(nodes) => flow.nodes = nodes,
                Err(e) => return err_tuple("validation_error", e),
            }
        }
        if let Some(edges_val) = args.get("edges") {
            match parse_flow_edges(edges_val) {
                Ok(edges) => flow.edges = edges,
                Err(e) => return err_tuple("validation_error", e),
            }
        }
        if let Some(vars_val) = args.get("variables") {
            match parse_flow_variables(vars_val, &existing_vars) {
                Ok(vars) => flow.variables = vars,
                Err(e) => return err_tuple("validation_error", e),
            }
        }
        if let Some(asserts_val) = args.get("assertions") {
            match serde_json::from_value::<Vec<FlowAssertionRule>>(asserts_val.clone()) {
                Ok(a) => flow.assertions = a,
                Err(e) => {
                    return err_tuple(
                        "validation_error",
                        AppError::Validation(format!("Invalid 'assertions': {e}")),
                    );
                }
            }
        }
        if let Some(settings_val) = args.get("settings") {
            match serde_json::from_value::<FlowExecutionSettings>(settings_val.clone()) {
                Ok(s) => flow.settings = s,
                Err(e) => {
                    return err_tuple(
                        "validation_error",
                        AppError::Validation(format!("Invalid 'settings': {e}")),
                    );
                }
            }
        }
        if let Err(e) = apply_part2_flow_fields(&mut flow, args) {
            return err_tuple("validation_error", e);
        }

        if let Err(e) = self.db.repo().upsert_flow(&flow) {
            return err_tuple("database_error", e);
        }
        let known_ids = self.known_request_ids_for_workspace(&flow.workspace_id);
        let validation = validate_flow(&flow, &known_ids);
        let payload = redact_flow_for_mcp(&flow, &validation);
        let summary = format!("Updated flow '{}' ({} nodes)", flow.name, flow.nodes.len());
        (
            McpToolOutput::ok(payload),
            McpActivityStatus::Ok,
            summary,
            flow.secret_values(),
        )
    }

    fn handle_delete_flow(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Delete, "delete_flow") {
            return denied;
        }
        let flow_id = match req_str(args, "flow_id") {
            Ok(id) => id,
            Err(e) => return err_tuple("validation_error", e),
        };
        let confirmed = args
            .get("confirmed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let flow = match self.db.repo().get_flow(&flow_id) {
            Ok(Some(f)) => f,
            Ok(None) => {
                return err_tuple("not_found", AppError::NotFound(format!("flow '{flow_id}'")))
            }
            Err(e) => return err_tuple("database_error", e),
        };

        let preview = json!({
            "flow_id": flow.id,
            "name": flow.name,
            "node_count": flow.nodes.len(),
            "edge_count": flow.edges.len(),
        });
        if let Err(err) = check_delete_confirmation_for("deleting flow", confirmed, preview) {
            let msg = err.to_message();
            return (
                McpToolOutput::policy(err),
                McpActivityStatus::Denied,
                msg,
                Vec::new(),
            );
        }

        if let Err(e) = self.db.repo().delete_flow(&flow_id) {
            return err_tuple("database_error", e);
        }
        let summary = format!("Deleted flow '{}'", flow.name);
        (
            McpToolOutput::ok(json!({ "deleted": true, "flow_id": flow_id, "name": flow.name })),
            McpActivityStatus::Ok,
            summary,
            Vec::new(),
        )
    }

    fn handle_validate_flow(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Read, "validate_flow") {
            return denied;
        }
        let flow_id = match req_str(args, "flow_id") {
            Ok(id) => id,
            Err(e) => return err_tuple("validation_error", e),
        };
        let flow = match self.db.repo().get_flow(&flow_id) {
            Ok(Some(f)) => f,
            Ok(None) => {
                return err_tuple("not_found", AppError::NotFound(format!("flow '{flow_id}'")))
            }
            Err(e) => return err_tuple("database_error", e),
        };
        let known_ids = self.known_request_ids_for_workspace(&flow.workspace_id);
        let report = validate_flow(&flow, &known_ids);
        let summary = format!(
            "Validated flow '{}': {} error(s), {} warning(s)",
            flow.name,
            report.error_count(),
            report.warning_count()
        );
        (
            McpToolOutput::ok(json!({
                "flow_id": flow.id,
                "name": flow.name,
                "is_valid": report.is_valid(),
                "error_count": report.error_count(),
                "warning_count": report.warning_count(),
                "issues": report.issues,
            })),
            McpActivityStatus::Ok,
            summary,
            Vec::new(),
        )
    }

    async fn handle_run_flow(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Execute, "run_flow") {
            return denied;
        }
        let flow_id = match req_str(args, "flow_id") {
            Ok(id) => id,
            Err(e) => return err_tuple("validation_error", e),
        };
        let confirmed = args
            .get("confirmed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let env_override_id = opt_str(args, "environment_id");
        let exec_id = opt_str(args, "execution_id").unwrap_or_else(|| Uuid::new_v4().to_string());

        let mut runtime_inputs = HashMap::new();
        if let Some(inputs_obj) = args.get("runtime_inputs").and_then(Value::as_object) {
            for (k, v) in inputs_obj {
                let val_str = match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                runtime_inputs.insert(k.clone(), val_str);
            }
        }

        let repo = self.db.repo();
        let flow = match repo.get_flow(&flow_id) {
            Ok(Some(f)) => f,
            Ok(None) => {
                return err_tuple("not_found", AppError::NotFound(format!("flow '{flow_id}'")))
            }
            Err(e) => return err_tuple("database_error", e),
        };
        let collections = repo
            .load_collection_trees(&flow.workspace_id)
            .unwrap_or_default();
        let envs = repo
            .list_environments(&flow.workspace_id)
            .unwrap_or_default();
        let global_variables = repo.list_global_variables().unwrap_or_default();

        let active_env: Option<Environment> = env_override_id
            .as_deref()
            .or(settings.active_environment_id.as_deref())
            .and_then(|eid| envs.into_iter().find(|e| e.id == eid));

        let req_map: HashMap<String, ApiRequest> = collections
            .iter()
            .flat_map(|c| c.requests.iter().map(|r| (r.id.clone(), r.clone())))
            .collect();

        // Check confirmation policy for every HTTP method inside enabled Request nodes AND Production warning.
        for node in &flow.nodes {
            if !node.enabled {
                continue;
            }
            if let FlowNodeKind::Request(cfg) = &node.kind {
                if let Some(req) = cfg.request_id.as_deref().and_then(|id| req_map.get(id)) {
                    let preview = json!({
                        "flow_id": flow.id,
                        "flow_name": flow.name,
                        "node_name": node.name,
                        "method": req.method.as_str(),
                        "environment": active_env.as_ref().map(|e| e.name.as_str()),
                    });
                    if let Err(err) = check_execution_confirmation(
                        &settings.mcp,
                        &req.method,
                        confirmed,
                        "running flow",
                        preview,
                    ) {
                        let msg = err.to_message();
                        return (
                            McpToolOutput::policy(err),
                            McpActivityStatus::Denied,
                            msg,
                            Vec::new(),
                        );
                    }
                }
            }
        }
        if !confirmed {
            if let Some(reason) = requires_run_confirmation(
                &flow,
                active_env.as_ref().map(|e| e.name.as_str()),
                &req_map,
            ) {
                let err = PolicyError::ConfirmationRequired {
                    action: "running flow".to_string(),
                    reason,
                    preview: json!({
                        "flow_id": flow.id,
                        "flow_name": flow.name,
                        "environment": active_env.as_ref().map(|e| e.name.as_str()),
                    }),
                };
                let msg = err.to_message();
                return (
                    McpToolOutput::policy(err),
                    McpActivityStatus::Denied,
                    msg,
                    Vec::new(),
                );
            }
        }

        // Register cancellable execution via existing `active_executions` registry.
        let (oneshot_tx, oneshot_rx) = oneshot::channel::<()>();
        let (watch_tx, watch_rx) = watch::channel(false);
        if let Ok(mut map) = self.active_executions.lock() {
            map.insert(exec_id.clone(), oneshot_tx);
        }
        let _guard = ExecutionGuard {
            map: self.active_executions.clone(),
            id: exec_id.clone(),
        };
        let bridge = tokio::spawn(async move {
            if oneshot_rx.await.is_ok() {
                let _ = watch_tx.send(true);
            }
        });

        let mut app_settings = settings.clone();
        app_settings.default_timeout_ms = settings.mcp.default_timeout_ms;
        let network_policy = NetworkGuardPolicy {
            allow_private_networks: settings.mcp.allow_private_networks,
        };

        let running_placeholder =
            FlowRunResult::new_running(&flow, active_env.as_ref().map(|e| e.name.clone()));
        let run_id = running_placeholder.run_id.clone();
        let _ = repo.upsert_flow_run(&running_placeholder);

        let input = FlowExecutionInput {
            run_id: Some(run_id),
            flow: flow.clone(),
            collections,
            active_environment: active_env,
            global_variables,
            app_settings,
            runtime_inputs,
            network_policy: Some(network_policy),
            single_node_id: None,
            seed_context: None,
        };

        let mode = args
            .get("run_mode")
            .and_then(|v| serde_json::from_value::<FlowRunMode>(v.clone()).ok())
            .unwrap_or(FlowRunMode::Single);
        let row_index = args
            .get("dataset_row_index")
            .and_then(Value::as_u64)
            .map(|n| n as usize);

        let (result, runtime_ctx) = execute_flow_batch(
            &self.executor,
            input,
            mode,
            row_index,
            None,
            false,
            watch_rx,
            |_| {},
        )
        .await;
        bridge.abort();

        let _ = repo.upsert_flow_run(&result);
        let mut all_secrets = self.collect_workspace_secrets(&flow.workspace_id, None);
        all_secrets.extend(runtime_ctx.all_secret_values());

        let mut payload = redact_flow_run_for_mcp(&result, settings.mcp.max_response_bytes);
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("execution_id".to_string(), json!(exec_id));
        }
        let status = match result.status {
            crate::core::flow::FlowRunStatus::Cancelled => McpActivityStatus::Cancelled,
            crate::core::flow::FlowRunStatus::Passed => McpActivityStatus::Ok,
            _ => McpActivityStatus::Error,
        };
        let summary = format!(
            "Ran flow '{}': {} ({} pass / {} fail, {} ms)",
            result.flow_name,
            result.status.label(),
            result.passed_nodes,
            result.failed_nodes,
            result.total_duration_ms
        );
        (McpToolOutput::ok(payload), status, summary, all_secrets)
    }

    fn handle_list_flow_runs(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Read, "list_flow_runs") {
            return denied;
        }
        let flow_id = match req_str(args, "flow_id") {
            Ok(id) => id,
            Err(e) => return err_tuple("validation_error", e),
        };
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .unwrap_or(20)
            .clamp(1, 50) as usize;
        let runs = match self.db.repo().list_flow_runs(&flow_id, limit) {
            Ok(r) => r,
            Err(e) => return err_tuple("database_error", e),
        };
        let summary = format!("Listed {} flow run(s)", runs.len());
        (
            McpToolOutput::ok(json!({ "flow_id": flow_id, "runs": runs })),
            McpActivityStatus::Ok,
            summary,
            Vec::new(),
        )
    }

    fn handle_get_flow_run(
        &self,
        args: &Value,
        settings: &AppSettings,
    ) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
        if let Some(denied) = Self::require_perm(settings, McpPermission::Read, "get_flow_run") {
            return denied;
        }
        let run_id = match req_str(args, "run_id") {
            Ok(id) => id,
            Err(e) => return err_tuple("validation_error", e),
        };
        let run = match self.db.repo().get_flow_run(&run_id) {
            Ok(Some(r)) => r,
            Ok(None) => {
                return err_tuple(
                    "not_found",
                    AppError::NotFound(format!("flow run '{run_id}'")),
                )
            }
            Err(e) => return err_tuple("database_error", e),
        };
        let payload = redact_flow_run_for_mcp(&run, settings.mcp.max_response_bytes);
        let summary = format!("Read flow run '{}' ({})", run.flow_name, run.status.label());
        (
            McpToolOutput::ok(payload),
            McpActivityStatus::Ok,
            summary,
            Vec::new(),
        )
    }
}

fn apply_part2_flow_fields(flow: &mut Flow, args: &Value) -> Result<(), AppError> {
    if let Some(v) = args.get("schemas") {
        flow.schemas = serde_json::from_value::<Vec<FlowSchemaDefinition>>(v.clone())
            .map_err(|e| AppError::Validation(format!("Invalid 'schemas': {e}")))?;
    }
    if let Some(v) = args.get("setup_steps") {
        flow.setup_steps = serde_json::from_value::<Vec<FlowLifecycleStep>>(v.clone())
            .map_err(|e| AppError::Validation(format!("Invalid 'setup_steps': {e}")))?;
    }
    if let Some(v) = args.get("teardown_steps") {
        flow.teardown_steps = serde_json::from_value::<Vec<FlowLifecycleStep>>(v.clone())
            .map_err(|e| AppError::Validation(format!("Invalid 'teardown_steps': {e}")))?;
    }
    if let Some(v) = args.get("dataset") {
        flow.dataset = serde_json::from_value::<FlowDataset>(v.clone())
            .map_err(|e| AppError::Validation(format!("Invalid 'dataset': {e}")))?;
    }
    if let Some(v) = args.get("iteration_settings") {
        flow.iteration_settings = serde_json::from_value::<FlowIterationSettings>(v.clone())
            .map_err(|e| AppError::Validation(format!("Invalid 'iteration_settings': {e}")))?;
    }
    Ok(())
}

fn parse_flow_nodes(value: &Value) -> Result<Vec<FlowNode>, AppError> {
    let arr = value
        .as_array()
        .ok_or_else(|| AppError::Validation("Field 'nodes' must be an array".to_string()))?;
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let mut obj = item.clone();
        if let Some(map) = obj.as_object_mut() {
            if !map.contains_key("id")
                || map
                    .get("id")
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty())
            {
                map.insert("id".to_string(), json!(Uuid::new_v4().to_string()));
            }
        }
        let node: FlowNode = serde_json::from_value(obj)
            .map_err(|e| AppError::Validation(format!("Invalid nodes[{idx}]: {e}")))?;
        out.push(node);
    }
    Ok(out)
}

fn parse_flow_edges(value: &Value) -> Result<Vec<FlowEdge>, AppError> {
    let arr = value
        .as_array()
        .ok_or_else(|| AppError::Validation("Field 'edges' must be an array".to_string()))?;
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let mut obj = item.clone();
        if let Some(map) = obj.as_object_mut() {
            if !map.contains_key("id")
                || map
                    .get("id")
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty())
            {
                map.insert("id".to_string(), json!(Uuid::new_v4().to_string()));
            }
        }
        let edge: FlowEdge = serde_json::from_value(obj)
            .map_err(|e| AppError::Validation(format!("Invalid edges[{idx}]: {e}")))?;
        out.push(edge);
    }
    Ok(out)
}

fn parse_flow_variables(
    value: &Value,
    existing: &[FlowVariable],
) -> Result<Vec<FlowVariable>, AppError> {
    let arr = value
        .as_array()
        .ok_or_else(|| AppError::Validation("Field 'variables' must be an array".to_string()))?;
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let mut obj = item.clone();
        if let Some(map) = obj.as_object_mut() {
            if !map.contains_key("id")
                || map
                    .get("id")
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty())
            {
                map.insert("id".to_string(), json!(Uuid::new_v4().to_string()));
            }
        }
        let mut var: FlowVariable = serde_json::from_value(obj)
            .map_err(|e| AppError::Validation(format!("Invalid variables[{idx}]: {e}")))?;
        // Preserve existing encrypted secret if MCP caller sends "[REDACTED]" back untouched.
        if var.is_secret && var.default_value == "[REDACTED]" {
            if let Some(prev) = existing
                .iter()
                .find(|e| e.id == var.id || (!var.key.is_empty() && e.key == var.key))
            {
                var.default_value = prev.default_value.clone();
            } else {
                var.default_value.clear();
            }
        }
        out.push(var);
    }
    Ok(out)
}

fn folder_to_json(folder: &Folder) -> Value {
    json!({
        "id": folder.id,
        "collection_id": folder.collection_id,
        "parent_folder_id": folder.parent_folder_id,
        "name": folder.name,
        "description": folder.description,
        "sort_order": folder.sort_order,
        "created_at": folder.created_at.to_rfc3339(),
        "updated_at": folder.updated_at.to_rfc3339(),
    })
}

fn err_tuple(code: &str, err: AppError) -> (McpToolOutput, McpActivityStatus, String, Vec<String>) {
    let msg = err.user_message();
    (
        McpToolOutput::err(code, &msg),
        McpActivityStatus::Error,
        msg,
        Vec::new(),
    )
}

fn req_str(args: &Value, key: &str) -> Result<String, AppError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| AppError::Validation(format!("Missing required string argument '{key}'")))
}

fn opt_str(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn parse_kv_array(value: &Value, field_name: &str) -> Result<Vec<KeyValuePair>, AppError> {
    let arr = value.as_array().ok_or_else(|| {
        AppError::Validation(format!("Field '{field_name}' must be an array of objects"))
    })?;
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let obj = item.as_object().ok_or_else(|| {
            AppError::Validation(format!("{field_name}[{idx}] must be an object"))
        })?;
        let key = obj
            .get("key")
            .and_then(Value::as_str)
            .ok_or_else(|| AppError::Validation(format!("{field_name}[{idx}].key is required")))?;
        let val = obj.get("value").and_then(Value::as_str).unwrap_or("");
        let mut pair = KeyValuePair::new(key, val);
        if let Some(desc) = obj.get("description").and_then(Value::as_str) {
            pair.description = desc.to_string();
        }
        if let Some(enabled) = obj.get("enabled").and_then(Value::as_bool) {
            pair.enabled = enabled;
        }
        out.push(pair);
    }
    Ok(out)
}

fn parse_body_value(value: &Value) -> Result<RequestBody, AppError> {
    if value.is_null() {
        return Ok(RequestBody::None);
    }
    let obj = value
        .as_object()
        .ok_or_else(|| AppError::Validation("Field 'body' must be an object".to_string()))?;
    let kind = obj
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("none")
        .to_ascii_lowercase();
    let content = obj
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    match kind.as_str() {
        "none" => Ok(RequestBody::None),
        "json" => Ok(RequestBody::Json(content)),
        "text" => Ok(RequestBody::Text(content)),
        "xml" => Ok(RequestBody::Xml(content)),
        "html" => Ok(RequestBody::Html(content)),
        "form_urlencoded" => {
            let fields = match obj.get("fields") {
                Some(f) => parse_kv_array(f, "body.fields")?,
                None => Vec::new(),
            };
            Ok(RequestBody::FormUrlEncoded(fields))
        }
        other => Err(AppError::Validation(format!(
            "Unsupported body kind '{other}' (expected none, json, text, xml, html, or form_urlencoded)"
        ))),
    }
}
