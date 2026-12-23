pub mod events;
pub mod flow_state;
pub mod state;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use tokio::runtime::Runtime;
use tokio::sync::{oneshot, watch};
use tracing::{error, info};

use crate::app::events::AppEvent;
use crate::app::flow_state::{FlowSelection, FlowWorkspaceState, PendingFlowRunConfirmation};
use crate::app::state::{
    CodeSnippetModalState, CommandPaletteState, ConfirmDeleteTarget, CreateDialog,
    EnvironmentModalState, ExportModalState, ExportScopeKind, ImportModalState,
    MoveCollectionDialogState, MoveDialogState, PaletteMode, PendingTabClose, RenameTarget,
    RequestTab, RunnerModalState, SettingsModalState, SidebarDragState, SidebarSection, Toast,
    ToastKind, UndoAction, UpdateStatus,
};
use crate::core::collection::{
    validate_move, Collection, CollectionTree, DropTarget, Folder, MoveItem, Workspace,
};
use crate::core::environment::{Environment, Variable, VariableResolver};
use crate::core::flow::{
    execute_flow_batch, inspect_ruviaflow_package, is_likely_secret_key,
    materialize_ruviaflow_import, requires_run_confirmation, write_ruviaflow_atomic, EdgePort,
    EndOutcome, ExtractionSource, Flow, FlowDebugCommand, FlowEdge, FlowExecutionEvent,
    FlowExecutionInput, FlowExportOptions, FlowImportOptions, FlowNode, FlowNodeKind, FlowRunMode,
    FlowRunResult, FlowRunStatus, FlowVariable, NodeAssertion, NodeAssertionRule,
    NodeExecutionStatus, OutputExtraction,
};
use crate::core::import_export::{
    count_secrets, curl, har, import_from_file, import_from_str, native, openapi, postman,
    redact_collection_tree, redact_environment, ExportFormat, ImportOptions,
};
use crate::core::request::{ApiRequest, HttpMethod};
use crate::core::testing::{CollectionRunItemResult, CollectionRunSummary};
use crate::history::HistoryEntry;
use crate::mcp::McpActivityEntry;
use crate::network::HttpExecutor;
use crate::settings::{AppSettings, ThemeMode};
use crate::storage::Database;

/// Central application controller holding domain state, SQLite repository handle, and Tokio runtime.
pub struct AppController {
    pub db: Database,
    pub runtime: Runtime,
    pub executor: HttpExecutor,
    pub event_tx: Sender<AppEvent>,
    pub event_rx: Receiver<AppEvent>,

    pub settings: AppSettings,
    pub workspaces: Vec<Workspace>,
    pub active_workspace_id: String,
    pub collections: Vec<CollectionTree>,
    pub environments: Vec<Environment>,
    pub global_variables: Vec<Variable>,
    pub active_environment_id: Option<String>,
    pub history: Vec<HistoryEntry>,

    pub sidebar_section: SidebarSection,
    pub sidebar_search: String,
    pub sidebar_favorites_only: bool,
    pub history_method_filter: String,
    pub history_status_filter: String,

    pub tabs: Vec<RequestTab>,
    pub active_tab_index: usize,
    pub flow_ws: FlowWorkspaceState,

    pub drag_state: Option<SidebarDragState>,
    pub move_dialog: Option<MoveDialogState>,
    pub move_collection_dialog: Option<MoveCollectionDialogState>,
    pub pending_tab_close: Option<PendingTabClose>,
    pub about_modal_open: bool,
    pub whats_new_modal_open: bool,
    pub whats_new_previous_version: Option<String>,
    pub last_undo: Option<UndoAction>,
    pub sidebar_expand_all_cmd: Option<bool>,
    pub scroll_active_tab: bool,
    pub reveal_folder_id: Option<String>,
    pub reveal_collection_id: Option<String>,

    pub import_modal: ImportModalState,
    pub export_modal: ExportModalState,
    pub env_modal: EnvironmentModalState,
    pub settings_modal: SettingsModalState,
    pub palette: CommandPaletteState,
    pub runner_modal: RunnerModalState,
    pub snippet_modal: CodeSnippetModalState,
    pub confirm_delete: Option<ConfirmDeleteTarget>,
    pub rename_target: Option<RenameTarget>,
    pub create_dialog: Option<CreateDialog>,

    pub toasts: Vec<Toast>,
    pub last_status_message: String,

    pub last_db_data_version: i64,
    pub last_db_poll: Instant,
    pub mcp_activity_log: Vec<McpActivityEntry>,
    pub update_status: UpdateStatus,
    pub update_cancel_tx: Option<oneshot::Sender<()>>,
    pub update_release_url: String,
    pub update_notes_preview: String,
}

impl AppController {
    pub fn initialize() -> Result<Self, String> {
        let db = Database::open_default().map_err(|e| e.user_message())?;
        Self::with_database(db)
    }

    pub fn with_database(db: Database) -> Result<Self, String> {
        let runtime = Runtime::new().map_err(|e| format!("Failed to start async runtime: {e}"))?;
        let (event_tx, event_rx) = mpsc::channel();
        let repo = db.repo();

        let has_saved_settings = repo.has_saved_settings().unwrap_or(false);
        let mut settings = repo.load_settings().unwrap_or_default();
        let whats_new_modal_open = should_show_whats_new(
            has_saved_settings,
            settings.last_seen_version.as_deref(),
            crate::config::APP_VERSION,
        );
        let whats_new_previous_version = if whats_new_modal_open {
            settings.last_seen_version.clone()
        } else {
            None
        };
        if !has_saved_settings {
            settings.last_seen_version = Some(crate::config::APP_VERSION.to_string());
        }
        let _ = repo.prune_history(settings.history_retention_days);
        let _ = repo.mark_interrupted_flow_runs();

        let workspaces = repo.list_workspaces().map_err(|e| e.user_message())?;
        let active_workspace_id = settings
            .active_workspace_id
            .clone()
            .filter(|id| workspaces.iter().any(|w| w.id == *id))
            .or_else(|| workspaces.first().map(|w| w.id.clone()))
            .unwrap_or_default();

        let collections = repo
            .load_collection_trees(&active_workspace_id)
            .unwrap_or_default();
        let environments = repo
            .list_environments(&active_workspace_id)
            .unwrap_or_default();
        let global_variables = repo.list_global_variables().unwrap_or_default();
        let active_environment_id = settings
            .active_environment_id
            .clone()
            .filter(|id| environments.iter().any(|e| e.id == *id));
        let history = repo
            .list_history(&active_workspace_id, 500)
            .unwrap_or_default();
        let last_db_data_version = repo.data_version().unwrap_or(0);
        let mcp_activity_log = repo.list_mcp_activity(100).unwrap_or_default();

        let flows = repo.list_flows(&active_workspace_id).unwrap_or_default();
        let latest_statuses = repo
            .latest_flow_run_statuses(&active_workspace_id)
            .unwrap_or_default();
        let mut flow_ws = FlowWorkspaceState {
            flows,
            latest_statuses,
            ..Default::default()
        };
        if let Some(first_flow) = flow_ws.flows.first().cloned() {
            let known_ids: HashSet<String> = collections
                .iter()
                .flat_map(|c| c.requests.iter().map(|r| r.id.clone()))
                .collect();
            flow_ws.active_flow_id = Some(first_flow.id.clone());
            flow_ws.run_history = repo.list_flow_runs(&first_flow.id, 25).unwrap_or_default();
            flow_ws.saved_snapshot = Some(first_flow.clone());
            flow_ws.draft = Some(first_flow);
            flow_ws.revalidate(&known_ids);
        }

        let initial_tab = RequestTab::new(ApiRequest::new_blank());

        Ok(Self {
            db,
            runtime,
            executor: HttpExecutor::new(),
            event_tx,
            event_rx,
            settings,
            workspaces,
            active_workspace_id,
            collections,
            environments,
            global_variables,
            active_environment_id,
            history,
            sidebar_section: SidebarSection::Collections,
            sidebar_search: String::new(),
            sidebar_favorites_only: false,
            history_method_filter: "ALL".to_string(),
            history_status_filter: "ALL".to_string(),
            tabs: vec![initial_tab],
            active_tab_index: 0,
            flow_ws,
            drag_state: None,
            move_dialog: None,
            move_collection_dialog: None,
            pending_tab_close: None,
            about_modal_open: false,
            whats_new_modal_open,
            whats_new_previous_version,
            last_undo: None,
            sidebar_expand_all_cmd: None,
            scroll_active_tab: false,
            reveal_folder_id: None,
            reveal_collection_id: None,
            import_modal: ImportModalState::default(),
            export_modal: ExportModalState::default(),
            env_modal: EnvironmentModalState::default(),
            settings_modal: SettingsModalState::default(),
            palette: CommandPaletteState::default(),
            runner_modal: RunnerModalState::default(),
            snippet_modal: CodeSnippetModalState::default(),
            confirm_delete: None,
            rename_target: None,
            create_dialog: None,
            toasts: Vec::new(),
            last_status_message: "Ready".to_string(),
            last_db_data_version,
            last_db_poll: Instant::now(),
            mcp_activity_log,
            update_status: UpdateStatus::Idle,
            update_cancel_tx: None,
            update_release_url: String::new(),
            update_notes_preview: String::new(),
        })
    }

    pub fn active_tab(&self) -> Option<&RequestTab> {
        self.tabs.get(self.active_tab_index)
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut RequestTab> {
        self.tabs.get_mut(self.active_tab_index)
    }

    pub fn active_workspace(&self) -> Option<&Workspace> {
        self.workspaces
            .iter()
            .find(|w| w.id == self.active_workspace_id)
    }

    pub fn active_environment(&self) -> Option<&Environment> {
        let id = self.active_environment_id.as_deref()?;
        self.environments.iter().find(|e| e.id == id)
    }

    pub fn build_resolver(&self, collection_id: Option<&str>) -> VariableResolver {
        let col_vars = collection_id
            .and_then(|cid| self.collections.iter().find(|t| t.collection.id == cid))
            .map(|t| t.collection.variables.as_slice())
            .unwrap_or(&[]);
        let env_vars = self
            .active_environment()
            .map(|e| e.variables.as_slice())
            .unwrap_or(&[]);
        VariableResolver::new(&[], col_vars, env_vars, &self.global_variables)
    }

    pub fn toast(&mut self, message: impl Into<String>, kind: ToastKind) {
        self.toast_with_undo(message, kind, false);
    }

    pub fn toast_with_undo(&mut self, message: impl Into<String>, kind: ToastKind, undoable: bool) {
        let msg = message.into();
        self.last_status_message = msg.clone();
        self.toasts.push(Toast {
            message: msg,
            kind,
            created_at: Instant::now(),
            undoable,
        });
        if self.toasts.len() > 5 {
            self.toasts.remove(0);
        }
    }

    pub fn prune_toasts(&mut self) {
        self.toasts
            .retain(|t| t.created_at.elapsed() < Duration::from_secs(5));
    }

    pub fn persist_settings(&mut self) {
        self.settings.active_workspace_id = Some(self.active_workspace_id.clone());
        self.settings.active_environment_id = self.active_environment_id.clone();
        if let Err(e) = self.db.repo().save_settings(&self.settings) {
            error!("Failed to save settings: {e}");
        }
    }

    pub fn toggle_theme(&mut self) {
        self.settings.theme = match self.settings.theme {
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
            ThemeMode::System => ThemeMode::Light,
        };
        self.persist_settings();
    }

    pub fn reload_workspace_data(&mut self) {
        let repo = self.db.repo();
        self.workspaces = repo.list_workspaces().unwrap_or_default();
        if !self
            .workspaces
            .iter()
            .any(|w| w.id == self.active_workspace_id)
        {
            if let Some(first) = self.workspaces.first() {
                self.active_workspace_id = first.id.clone();
            }
        }
        self.collections = repo
            .load_collection_trees(&self.active_workspace_id)
            .unwrap_or_default();
        self.environments = repo
            .list_environments(&self.active_workspace_id)
            .unwrap_or_default();
        self.global_variables = repo.list_global_variables().unwrap_or_default();
        if let Some(ref eid) = self.active_environment_id {
            if !self.environments.iter().any(|e| &e.id == eid) {
                self.active_environment_id = None;
            }
        }
        self.history = repo
            .list_history(&self.active_workspace_id, 500)
            .unwrap_or_default();
        self.mcp_activity_log = repo.list_mcp_activity(100).unwrap_or_default();
        self.flow_ws.flows = repo
            .list_flows(&self.active_workspace_id)
            .unwrap_or_default();
        self.flow_ws.latest_statuses = repo
            .latest_flow_run_statuses(&self.active_workspace_id)
            .unwrap_or_default();
        let known_ids = self.known_request_ids();
        if let Some(ref active_id) = self.flow_ws.active_flow_id.clone() {
            if let Some(fresh) = self
                .flow_ws
                .flows
                .iter()
                .find(|f| f.id == *active_id)
                .cloned()
            {
                if !self.flow_ws.is_dirty() {
                    self.flow_ws.draft = Some(fresh.clone());
                    self.flow_ws.saved_snapshot = Some(fresh);
                }
                self.flow_ws.run_history = repo.list_flow_runs(active_id, 25).unwrap_or_default();
            } else {
                self.flow_ws.active_flow_id = None;
                self.flow_ws.draft = None;
                self.flow_ws.saved_snapshot = None;
                self.flow_ws.run_history.clear();
            }
        } else if let Some(first) = self.flow_ws.flows.first().cloned() {
            self.flow_ws.active_flow_id = Some(first.id.clone());
            self.flow_ws.draft = Some(first.clone());
            self.flow_ws.saved_snapshot = Some(first);
            if let Some(ref id) = self.flow_ws.active_flow_id {
                self.flow_ws.run_history = repo.list_flow_runs(id, 25).unwrap_or_default();
            }
        }
        self.flow_ws.revalidate(&known_ids);
        self.last_db_data_version = repo.data_version().unwrap_or(self.last_db_data_version);
    }

    pub fn refresh_mcp_activity_log(&mut self) {
        self.mcp_activity_log = self.db.repo().list_mcp_activity(100).unwrap_or_default();
    }

    pub fn clear_mcp_activity_log(&mut self) {
        match self.db.repo().clear_mcp_activity() {
            Ok(()) => {
                self.mcp_activity_log.clear();
                self.toast("Cleared MCP activity log", ToastKind::Success);
            }
            Err(e) => self.toast(e.user_message(), ToastKind::Error),
        }
    }

    pub fn check_for_updates(&mut self, ctx: &egui::Context) {
        if matches!(
            self.update_status,
            UpdateStatus::Checking | UpdateStatus::Downloading { .. }
        ) {
            return;
        }
        self.update_status = UpdateStatus::Checking;
        let tx = self.event_tx.clone();
        let repaint_ctx = ctx.clone();
        let proxy = self.settings.proxy.clone();
        self.runtime.spawn(async move {
            let result = crate::network::updater::check_for_updates(
                crate::config::GITHUB_LATEST_RELEASE_API_URL,
                crate::config::APP_VERSION,
                &proxy,
            )
            .await;
            let _ = tx.send(AppEvent::UpdateCheckCompleted { result });
            repaint_ctx.request_repaint();
        });
    }

    pub fn start_update_download(&mut self, ctx: &egui::Context) {
        let UpdateStatus::Checked(crate::network::updater::UpdateCheckResult::UpdateAvailable {
            latest_version,
            download_url,
            asset_name: Some(asset_name),
            asset_size,
            checksums_url: Some(checksums_url),
            release_url,
            notes_preview,
            ..
        }) = self.update_status.clone()
        else {
            self.toast(
                "No downloadable update package with SHA256SUMS.txt is ready.",
                ToastKind::Warning,
            );
            return;
        };

        let (cancel_tx, cancel_rx) = oneshot::channel();
        self.update_cancel_tx = Some(cancel_tx);
        self.update_release_url = release_url;
        self.update_notes_preview = notes_preview;
        self.update_status = UpdateStatus::Downloading {
            version: latest_version.clone(),
            downloaded_bytes: 0,
            total_bytes: (asset_size > 0).then_some(asset_size),
        };

        let tx = self.event_tx.clone();
        let progress_tx = tx.clone();
        let repaint_ctx = ctx.clone();
        let progress_ctx = ctx.clone();
        let proxy = self.settings.proxy.clone();
        let version_for_cb = latest_version.clone();

        self.runtime.spawn(async move {
            let result = crate::network::updater::download_and_verify_update(
                &latest_version,
                &asset_name,
                &download_url,
                &checksums_url,
                asset_size,
                &proxy,
                cancel_rx,
                move |downloaded_bytes, total_bytes| {
                    let _ = progress_tx.send(AppEvent::UpdateDownloadProgress {
                        version: version_for_cb.clone(),
                        downloaded_bytes,
                        total_bytes,
                    });
                    progress_ctx.request_repaint();
                },
            )
            .await;
            let _ = tx.send(AppEvent::UpdateDownloadCompleted { result });
            repaint_ctx.request_repaint();
        });
    }

    pub fn cancel_update_download(&mut self) {
        if let Some(tx) = self.update_cancel_tx.take() {
            let _ = tx.send(());
        }
    }

    pub fn install_ready_update(&mut self, ctx: &egui::Context) {
        let UpdateStatus::ReadyToInstall { update, .. } = self.update_status.clone() else {
            return;
        };
        match crate::network::updater::apply_downloaded_update(&update) {
            Ok(()) => {
                self.settings.last_seen_version = Some(crate::config::APP_VERSION.to_string());
                self.settings.pending_whats_new_notes = (!self.update_notes_preview.is_empty())
                    .then(|| self.update_notes_preview.clone());
                self.persist_settings();
                self.toast(
                    format!("Installing Ruvia v{} and restarting...", update.version),
                    ToastKind::Info,
                );
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(err) => {
                let msg = err.user_message();
                self.update_status = UpdateStatus::Error(msg.clone());
                self.toast(msg, ToastKind::Error);
            }
        }
    }

    pub fn dismiss_whats_new(&mut self) {
        self.whats_new_modal_open = false;
        self.settings.last_seen_version = Some(crate::config::APP_VERSION.to_string());
        self.settings.pending_whats_new_notes = None;
        self.persist_settings();
    }

    pub fn switch_workspace(&mut self, workspace_id: String) {
        if self.active_workspace_id == workspace_id {
            return;
        }
        self.active_workspace_id = workspace_id;
        self.active_environment_id = None;
        self.reload_workspace_data();
        self.persist_settings();
    }

    // -------------------------------------------------------------------------
    // Tabs
    // -------------------------------------------------------------------------

    pub fn open_new_tab(&mut self) {
        let tab = RequestTab::new(ApiRequest::new_blank());
        self.tabs.push(tab);
        self.active_tab_index = self.tabs.len() - 1;
        self.scroll_active_tab = true;
    }

    pub fn open_request_in_tab(&mut self, req: ApiRequest) {
        if let Some(idx) = self.tabs.iter().position(|t| t.request.id == req.id) {
            self.active_tab_index = idx;
            self.scroll_active_tab = true;
            return;
        }
        // Replace a single pristine blank tab instead of cluttering tab bar.
        if self.tabs.len() == 1 {
            let t = &self.tabs[0];
            if t.request.collection_id.is_none()
                && t.request.url.trim().is_empty()
                && !t.is_dirty()
                && t.response.is_none()
            {
                self.tabs[0] = RequestTab::new(req);
                self.active_tab_index = 0;
                self.scroll_active_tab = true;
                return;
            }
        }
        self.tabs.push(RequestTab::new(req));
        self.active_tab_index = self.tabs.len() - 1;
        self.scroll_active_tab = true;
    }

    pub fn duplicate_tab(&mut self, idx: usize) {
        if let Some(tab) = self.tabs.get(idx) {
            let mut copy = tab.request.clone();
            copy.id = uuid::Uuid::new_v4().to_string();
            copy.name = format!("{} (Copy)", copy.name);
            copy.collection_id = None;
            copy.folder_id = None;
            let new_tab = RequestTab::new(copy);
            self.tabs.insert((idx + 1).min(self.tabs.len()), new_tab);
            self.active_tab_index = (idx + 1).min(self.tabs.len() - 1);
            self.scroll_active_tab = true;
        }
    }

    pub fn cycle_tab(&mut self, delta: isize) {
        if self.tabs.is_empty() {
            return;
        }
        let len = self.tabs.len() as isize;
        let next = (self.active_tab_index as isize + delta).rem_euclid(len) as usize;
        self.active_tab_index = next;
        self.scroll_active_tab = true;
    }

    pub fn close_tab(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        let id = self.tabs[idx].tab_id.clone();
        self.execute_close_tab_ids(&[id], false);
    }

    pub fn toggle_tab_pin(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        let active_id = self
            .tabs
            .get(self.active_tab_index)
            .map(|t| t.tab_id.clone());
        self.tabs[idx].is_pinned = !self.tabs[idx].is_pinned;
        // Group pinned tabs stably at the left while preserving relative order.
        let mut pinned = Vec::new();
        let mut unpinned = Vec::new();
        for tab in self.tabs.drain(..) {
            if tab.is_pinned {
                pinned.push(tab);
            } else {
                unpinned.push(tab);
            }
        }
        pinned.extend(unpinned);
        self.tabs = pinned;
        if let Some(aid) = active_id {
            if let Some(pos) = self.tabs.iter().position(|t| t.tab_id == aid) {
                self.active_tab_index = pos;
            }
        }
    }

    pub fn request_close_tab(&mut self, idx: usize) {
        let Some(tab) = self.tabs.get(idx) else {
            return;
        };
        let ids = vec![tab.tab_id.clone()];
        self.begin_close_tabs(ids, "Close Tab");
    }

    pub fn request_close_others(&mut self, idx: usize) {
        let Some(keep_id) = self.tabs.get(idx).map(|t| t.tab_id.clone()) else {
            return;
        };
        let ids: Vec<String> = self
            .tabs
            .iter()
            .filter(|t| t.tab_id != keep_id && !t.is_pinned)
            .map(|t| t.tab_id.clone())
            .collect();
        self.begin_close_tabs(ids, "Close Other Tabs");
    }

    pub fn request_close_to_right(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        let ids: Vec<String> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(i, t)| *i > idx && !t.is_pinned)
            .map(|(_, t)| t.tab_id.clone())
            .collect();
        self.begin_close_tabs(ids, "Close Tabs to the Right");
    }

    pub fn request_close_to_left(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        let ids: Vec<String> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(i, t)| *i < idx && !t.is_pinned)
            .map(|(_, t)| t.tab_id.clone())
            .collect();
        self.begin_close_tabs(ids, "Close Tabs to the Left");
    }

    pub fn request_close_all(&mut self) {
        let ids: Vec<String> = self
            .tabs
            .iter()
            .filter(|t| !t.is_pinned)
            .map(|t| t.tab_id.clone())
            .collect();
        self.begin_close_tabs(ids, "Close All Tabs");
    }

    pub fn request_close_all_but_pinned(&mut self) {
        let ids: Vec<String> = self
            .tabs
            .iter()
            .filter(|t| !t.is_pinned)
            .map(|t| t.tab_id.clone())
            .collect();
        self.begin_close_tabs(ids, "Close All but Pinned");
    }

    pub fn request_close_saved(&mut self) {
        let ids: Vec<String> = self
            .tabs
            .iter()
            .filter(|t| !t.is_pinned && t.request.collection_id.is_some() && !t.is_dirty())
            .map(|t| t.tab_id.clone())
            .collect();
        self.begin_close_tabs(ids, "Close Saved Tabs");
    }

    pub fn request_close_unmodified(&mut self) {
        let ids: Vec<String> = self
            .tabs
            .iter()
            .filter(|t| !t.is_pinned && !t.is_dirty())
            .map(|t| t.tab_id.clone())
            .collect();
        self.begin_close_tabs(ids, "Close Unmodified Tabs");
    }

    fn begin_close_tabs(&mut self, tab_ids: Vec<String>, action_label: &str) {
        if tab_ids.is_empty() {
            return;
        }
        let dirty_titles: Vec<String> = self
            .tabs
            .iter()
            .filter(|t| tab_ids.contains(&t.tab_id) && t.is_dirty())
            .map(RequestTab::display_title)
            .collect();
        if dirty_titles.is_empty() {
            self.execute_close_tab_ids(&tab_ids, false);
        } else {
            self.pending_tab_close = Some(PendingTabClose {
                tab_ids,
                dirty_titles,
                action_label: action_label.to_string(),
            });
        }
    }

    /// Close the given tab IDs, optionally saving any dirty tabs first.
    /// Never deletes saved requests or history. Predictably activates the left neighbor.
    pub fn execute_close_tab_ids(&mut self, tab_ids: &[String], save_dirty_first: bool) {
        if tab_ids.is_empty() {
            return;
        }
        if save_dirty_first {
            let mut default_col_id = self.collections.first().map(|c| c.collection.id.clone());
            let mut saved_any = false;
            for tab in &mut self.tabs {
                if tab_ids.contains(&tab.tab_id) && tab.is_dirty() {
                    if tab.request.collection_id.is_none() {
                        let cid = match default_col_id.clone() {
                            Some(id) => id,
                            None => {
                                let col =
                                    Collection::new(&self.active_workspace_id, "My Collection");
                                if let Err(e) = self.db.repo().upsert_collection(&col) {
                                    self.toast(e.user_message(), ToastKind::Error);
                                    return;
                                }
                                default_col_id = Some(col.id.clone());
                                col.id
                            }
                        };
                        tab.request.collection_id = Some(cid);
                    }
                    if let Err(e) = self.db.repo().upsert_request(&tab.request) {
                        self.toast(e.user_message(), ToastKind::Error);
                        return;
                    }
                    tab.mark_saved();
                    saved_any = true;
                }
            }
            if saved_any {
                self.collections = self
                    .db
                    .repo()
                    .load_collection_trees(&self.active_workspace_id)
                    .unwrap_or_default();
            }
        }

        let old_active_idx = self.active_tab_index;
        let old_active_id = self.tabs.get(old_active_idx).map(|t| t.tab_id.clone());
        let active_will_close = old_active_id
            .as_ref()
            .is_some_and(|id| tab_ids.contains(id));

        for tab in &mut self.tabs {
            if tab_ids.contains(&tab.tab_id) {
                if let Some(cancel) = tab.cancel_tx.take() {
                    let _ = cancel.send(());
                }
            }
        }

        // Compute preferred surviving neighbor before removal.
        let neighbor_id = if active_will_close {
            (0..old_active_idx)
                .rev()
                .find_map(|i| {
                    let id = &self.tabs[i].tab_id;
                    (!tab_ids.contains(id)).then(|| id.clone())
                })
                .or_else(|| {
                    self.tabs
                        .iter()
                        .find(|t| !tab_ids.contains(&t.tab_id))
                        .map(|t| t.tab_id.clone())
                })
        } else {
            old_active_id
        };

        self.tabs.retain(|t| !tab_ids.contains(&t.tab_id));
        if self.tabs.is_empty() {
            self.tabs.push(RequestTab::new(ApiRequest::new_blank()));
            self.active_tab_index = 0;
        } else if let Some(nid) = neighbor_id {
            self.active_tab_index = self.tabs.iter().position(|t| t.tab_id == nid).unwrap_or(0);
        } else {
            self.active_tab_index = 0;
        }
    }

    // -------------------------------------------------------------------------
    // Favorites & Pins (Sidebar Requests)
    // -------------------------------------------------------------------------

    pub fn favorite_requests(&self) -> Vec<ApiRequest> {
        let mut out: Vec<ApiRequest> = self
            .collections
            .iter()
            .flat_map(|t| t.requests.iter())
            .filter(|r| r.is_favorite)
            .cloned()
            .collect();
        out.sort_by_key(|a| a.name.to_lowercase());
        out
    }

    pub fn pinned_requests(&self) -> Vec<ApiRequest> {
        let mut out: Vec<ApiRequest> = self
            .collections
            .iter()
            .flat_map(|t| t.requests.iter())
            .filter(|r| r.is_pinned)
            .cloned()
            .collect();
        out.sort_by_key(|a| a.name.to_lowercase());
        out
    }

    pub fn toggle_request_favorite(&mut self, request_id: &str) {
        let current = self
            .collections
            .iter()
            .flat_map(|t| t.requests.iter())
            .find(|r| r.id == request_id)
            .map(|r| r.is_favorite);
        let Some(is_fav) = current else {
            return;
        };
        let next = !is_fav;
        match self.db.repo().set_request_favorite(request_id, next) {
            Ok(()) => {
                for tab in &mut self.tabs {
                    if tab.request.id == request_id {
                        tab.request.is_favorite = next;
                        tab.saved_snapshot.is_favorite = next;
                    }
                }
                self.collections = self
                    .db
                    .repo()
                    .load_collection_trees(&self.active_workspace_id)
                    .unwrap_or_default();
                self.toast(
                    if next {
                        "Added to Favorites"
                    } else {
                        "Removed from Favorites"
                    },
                    ToastKind::Info,
                );
            }
            Err(e) => self.toast(e.user_message(), ToastKind::Error),
        }
    }

    pub fn toggle_request_pin(&mut self, request_id: &str) {
        let current = self
            .collections
            .iter()
            .flat_map(|t| t.requests.iter())
            .find(|r| r.id == request_id)
            .map(|r| r.is_pinned);
        let Some(is_pin) = current else {
            return;
        };
        let next = !is_pin;
        match self.db.repo().set_request_pinned(request_id, next) {
            Ok(()) => {
                for tab in &mut self.tabs {
                    if tab.request.id == request_id {
                        tab.request.is_pinned = next;
                        tab.saved_snapshot.is_pinned = next;
                    }
                }
                self.collections = self
                    .db
                    .repo()
                    .load_collection_trees(&self.active_workspace_id)
                    .unwrap_or_default();
                self.toast(
                    if next {
                        "Pinned request"
                    } else {
                        "Unpinned request"
                    },
                    ToastKind::Info,
                );
            }
            Err(e) => self.toast(e.user_message(), ToastKind::Error),
        }
    }

    // -------------------------------------------------------------------------
    // Move & Reorder (Drag-and-Drop + Keyboard "Move to...")
    // -------------------------------------------------------------------------

    pub fn open_move_dialog_for_request(&mut self, req: &ApiRequest) {
        let Some(cid) = req.collection_id.clone() else {
            self.toast(
                "Save this request to a collection first.",
                ToastKind::Warning,
            );
            return;
        };
        self.move_dialog = Some(MoveDialogState {
            item: MoveItem::Request {
                request_id: req.id.clone(),
                source_collection_id: cid.clone(),
            },
            item_name: req.name.clone(),
            target_collection_id: cid,
            target_folder_id: req.folder_id.clone(),
            insert_at_top: false,
        });
    }

    pub fn open_move_dialog_for_folder(&mut self, folder: &Folder) {
        self.move_dialog = Some(MoveDialogState {
            item: MoveItem::Folder {
                folder_id: folder.id.clone(),
                source_collection_id: folder.collection_id.clone(),
            },
            item_name: folder.name.clone(),
            target_collection_id: folder.collection_id.clone(),
            target_folder_id: folder.parent_folder_id.clone(),
            insert_at_top: false,
        });
    }

    pub fn perform_move(&mut self, item: MoveItem, target: DropTarget) -> bool {
        if let Err(msg) = validate_move(&self.collections, &item, &target) {
            self.toast(msg, ToastKind::Warning);
            return false;
        }

        let undo_snapshot = self.capture_undo_before_move(&item);
        let target_col = target.collection_id().to_string();
        let target_folder = target.destination_folder_id().map(ToOwned::to_owned);
        let insert_idx = self.compute_insert_index(&item, &target);

        let res = match &item {
            MoveItem::Request { request_id, .. } => self.db.repo().move_request(
                request_id,
                &target_col,
                target_folder.as_deref(),
                insert_idx,
            ),
            MoveItem::Folder { folder_id, .. } => self.db.repo().move_folder(
                folder_id,
                &target_col,
                target_folder.as_deref(),
                insert_idx,
            ),
            MoveItem::Collection { collection_id } => self.db.repo().reorder_collection(
                &self.active_workspace_id,
                collection_id,
                insert_idx.unwrap_or(self.collections.len()),
            ),
        };

        match res {
            Ok(()) => {
                self.collections = self
                    .db
                    .repo()
                    .load_collection_trees(&self.active_workspace_id)
                    .unwrap_or_default();
                // Keep open tabs aligned with persisted parent collection/folder IDs.
                for tab in &mut self.tabs {
                    if tab.request.collection_id.is_some() {
                        if let Some(found) = self
                            .collections
                            .iter()
                            .flat_map(|t| t.requests.iter())
                            .find(|r| r.id == tab.request.id)
                        {
                            tab.request.collection_id = found.collection_id.clone();
                            tab.request.folder_id = found.folder_id.clone();
                            tab.saved_snapshot.collection_id = found.collection_id.clone();
                            tab.saved_snapshot.folder_id = found.folder_id.clone();
                        }
                    }
                }
                if let Some(undo) = undo_snapshot {
                    let msg = match &undo {
                        UndoAction::MoveRequest { description, .. }
                        | UndoAction::MoveFolder { description, .. }
                        | UndoAction::ReorderCollection { description, .. }
                        | UndoAction::MoveCollectionToWorkspace { description, .. } => {
                            format!("Moved {description}")
                        }
                    };
                    self.last_undo = Some(undo);
                    self.toast_with_undo(msg, ToastKind::Success, true);
                } else {
                    self.toast("Moved successfully", ToastKind::Success);
                }
                true
            }
            Err(e) => {
                self.toast(e.user_message(), ToastKind::Error);
                false
            }
        }
    }

    pub fn move_collection_to_workspace(
        &mut self,
        collection_id: &str,
        target_workspace_id: &str,
    ) -> bool {
        if target_workspace_id == self.active_workspace_id {
            return false;
        }
        let prev_index = self
            .collections
            .iter()
            .position(|c| c.collection.id == collection_id)
            .unwrap_or(0);
        let col_name = self
            .collections
            .iter()
            .find(|c| c.collection.id == collection_id)
            .map(|c| c.collection.name.clone())
            .unwrap_or_else(|| "collection".to_string());
        let prev_ws = self.active_workspace_id.clone();

        match self
            .db
            .repo()
            .move_collection_to_workspace(collection_id, target_workspace_id, None)
        {
            Ok(()) => {
                self.reload_workspace_data();
                self.last_undo = Some(UndoAction::MoveCollectionToWorkspace {
                    collection_id: collection_id.to_string(),
                    prev_workspace_id: prev_ws,
                    prev_index,
                    description: format!("'{col_name}' to workspace"),
                });
                self.toast_with_undo(
                    format!("Moved '{col_name}' to target workspace"),
                    ToastKind::Success,
                    true,
                );
                true
            }
            Err(e) => {
                self.toast(e.user_message(), ToastKind::Error);
                false
            }
        }
    }

    pub fn perform_undo(&mut self) -> bool {
        let Some(action) = self.last_undo.take() else {
            return false;
        };
        let res = match action {
            UndoAction::MoveRequest {
                request_id,
                prev_collection_id,
                prev_folder_id,
                prev_index,
                ..
            } => self.db.repo().move_request(
                &request_id,
                &prev_collection_id,
                prev_folder_id.as_deref(),
                Some(prev_index),
            ),
            UndoAction::MoveFolder {
                folder_id,
                prev_collection_id,
                prev_parent_folder_id,
                prev_index,
                ..
            } => self.db.repo().move_folder(
                &folder_id,
                &prev_collection_id,
                prev_parent_folder_id.as_deref(),
                Some(prev_index),
            ),
            UndoAction::ReorderCollection {
                workspace_id,
                collection_id,
                prev_index,
                ..
            } => self
                .db
                .repo()
                .reorder_collection(&workspace_id, &collection_id, prev_index),
            UndoAction::MoveCollectionToWorkspace {
                collection_id,
                prev_workspace_id,
                prev_index,
                ..
            } => self.db.repo().move_collection_to_workspace(
                &collection_id,
                &prev_workspace_id,
                Some(prev_index),
            ),
        };
        match res {
            Ok(()) => {
                self.reload_workspace_data();
                for tab in &mut self.tabs {
                    if let Some(found) = self
                        .collections
                        .iter()
                        .flat_map(|t| t.requests.iter())
                        .find(|r| r.id == tab.request.id)
                    {
                        tab.request.collection_id = found.collection_id.clone();
                        tab.request.folder_id = found.folder_id.clone();
                        tab.saved_snapshot.collection_id = found.collection_id.clone();
                        tab.saved_snapshot.folder_id = found.folder_id.clone();
                    }
                }
                self.toast("Undid last move", ToastKind::Info);
                true
            }
            Err(e) => {
                self.toast(e.user_message(), ToastKind::Error);
                false
            }
        }
    }

    fn capture_undo_before_move(&self, item: &MoveItem) -> Option<UndoAction> {
        match item {
            MoveItem::Request {
                request_id,
                source_collection_id,
            } => {
                let tree = self
                    .collections
                    .iter()
                    .find(|t| t.collection.id == *source_collection_id)?;
                let req = tree.requests.iter().find(|r| r.id == *request_id)?;
                let siblings = tree.requests_in_folder(req.folder_id.as_deref());
                let prev_index = siblings
                    .iter()
                    .position(|r| r.id == *request_id)
                    .unwrap_or(0);
                Some(UndoAction::MoveRequest {
                    request_id: request_id.clone(),
                    prev_collection_id: source_collection_id.clone(),
                    prev_folder_id: req.folder_id.clone(),
                    prev_index,
                    description: format!("'{}'", req.name),
                })
            }
            MoveItem::Folder {
                folder_id,
                source_collection_id,
            } => {
                let tree = self
                    .collections
                    .iter()
                    .find(|t| t.collection.id == *source_collection_id)?;
                let folder = tree.folders.iter().find(|f| f.id == *folder_id)?;
                let siblings = tree.child_folders(folder.parent_folder_id.as_deref());
                let prev_index = siblings
                    .iter()
                    .position(|f| f.id == *folder_id)
                    .unwrap_or(0);
                Some(UndoAction::MoveFolder {
                    folder_id: folder_id.clone(),
                    prev_collection_id: source_collection_id.clone(),
                    prev_parent_folder_id: folder.parent_folder_id.clone(),
                    prev_index,
                    description: format!("folder '{}'", folder.name),
                })
            }
            MoveItem::Collection { collection_id } => {
                let prev_index = self
                    .collections
                    .iter()
                    .position(|t| t.collection.id == *collection_id)?;
                let name = &self.collections[prev_index].collection.name;
                Some(UndoAction::ReorderCollection {
                    workspace_id: self.active_workspace_id.clone(),
                    collection_id: collection_id.clone(),
                    prev_index,
                    description: format!("collection '{name}'"),
                })
            }
        }
    }

    fn compute_insert_index(&self, item: &MoveItem, target: &DropTarget) -> Option<usize> {
        match target {
            DropTarget::BeforeCollection {
                target_collection_id,
            } => {
                let moving_id = match item {
                    MoveItem::Collection { collection_id } => Some(collection_id.as_str()),
                    _ => None,
                };
                let siblings: Vec<_> = self
                    .collections
                    .iter()
                    .filter(|t| Some(t.collection.id.as_str()) != moving_id)
                    .collect();
                return siblings
                    .iter()
                    .position(|t| t.collection.id == *target_collection_id);
            }
            DropTarget::AfterCollection {
                target_collection_id,
            } => {
                let moving_id = match item {
                    MoveItem::Collection { collection_id } => Some(collection_id.as_str()),
                    _ => None,
                };
                let siblings: Vec<_> = self
                    .collections
                    .iter()
                    .filter(|t| Some(t.collection.id.as_str()) != moving_id)
                    .collect();
                return siblings
                    .iter()
                    .position(|t| t.collection.id == *target_collection_id)
                    .map(|p| p + 1);
            }
            _ => {}
        }

        let tree = self
            .collections
            .iter()
            .find(|t| t.collection.id == target.collection_id())?;
        match target {
            DropTarget::CollectionRoot { .. }
            | DropTarget::FolderInside { .. }
            | DropTarget::BeforeCollection { .. }
            | DropTarget::AfterCollection { .. } => None,
            DropTarget::BeforeRequest {
                folder_id,
                target_request_id,
                ..
            } => {
                let moving_id = match item {
                    MoveItem::Request { request_id, .. } => Some(request_id.as_str()),
                    _ => None,
                };
                let siblings: Vec<_> = tree
                    .requests_in_folder(folder_id.as_deref())
                    .into_iter()
                    .filter(|r| Some(r.id.as_str()) != moving_id)
                    .collect();
                siblings.iter().position(|r| r.id == *target_request_id)
            }
            DropTarget::AfterRequest {
                folder_id,
                target_request_id,
                ..
            } => {
                let moving_id = match item {
                    MoveItem::Request { request_id, .. } => Some(request_id.as_str()),
                    _ => None,
                };
                let siblings: Vec<_> = tree
                    .requests_in_folder(folder_id.as_deref())
                    .into_iter()
                    .filter(|r| Some(r.id.as_str()) != moving_id)
                    .collect();
                siblings
                    .iter()
                    .position(|r| r.id == *target_request_id)
                    .map(|p| p + 1)
            }
            DropTarget::BeforeFolder {
                parent_folder_id,
                target_folder_id,
                ..
            } => {
                let moving_id = match item {
                    MoveItem::Folder { folder_id, .. } => Some(folder_id.as_str()),
                    _ => None,
                };
                let siblings: Vec<_> = tree
                    .child_folders(parent_folder_id.as_deref())
                    .into_iter()
                    .filter(|f| Some(f.id.as_str()) != moving_id)
                    .collect();
                siblings.iter().position(|f| f.id == *target_folder_id)
            }
            DropTarget::AfterFolder {
                parent_folder_id,
                target_folder_id,
                ..
            } => {
                let moving_id = match item {
                    MoveItem::Folder { folder_id, .. } => Some(folder_id.as_str()),
                    _ => None,
                };
                let siblings: Vec<_> = tree
                    .child_folders(parent_folder_id.as_deref())
                    .into_iter()
                    .filter(|f| Some(f.id.as_str()) != moving_id)
                    .collect();
                siblings
                    .iter()
                    .position(|f| f.id == *target_folder_id)
                    .map(|p| p + 1)
            }
        }
    }

    pub fn save_active_request(&mut self) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        if tab.request.collection_id.is_none() {
            let default_col = self.collections.first().map(|t| t.collection.id.clone());
            self.create_dialog = Some(CreateDialog::SaveRequestAs {
                collection_id: default_col,
                folder_id: None,
                name: tab.request.name.clone(),
            });
            return;
        }
        let req = tab.request.clone();
        match self.db.repo().upsert_request(&req) {
            Ok(()) => {
                if let Some(tab) = self.active_tab_mut() {
                    tab.mark_saved();
                }
                self.collections = self
                    .db
                    .repo()
                    .load_collection_trees(&self.active_workspace_id)
                    .unwrap_or_default();
                self.toast(format!("Saved '{}'", req.name), ToastKind::Success);
            }
            Err(e) => {
                self.toast(e.user_message(), ToastKind::Error);
            }
        }
    }

    // -------------------------------------------------------------------------
    // Async Request Execution
    // -------------------------------------------------------------------------

    pub fn send_active_request(&mut self, ctx: &egui::Context) {
        let Some(tab) = self.tabs.get(self.active_tab_index) else {
            return;
        };
        if tab.is_loading {
            return;
        }
        let req = tab.request.clone();
        let tab_id = tab.tab_id.clone();

        let (col_default_headers, col_default_auth) = req
            .collection_id
            .as_deref()
            .and_then(|cid| self.collections.iter().find(|t| t.collection.id == cid))
            .map(|t| {
                (
                    t.collection.default_headers.clone(),
                    t.collection.default_auth.clone(),
                )
            })
            .unwrap_or_default();

        let resolver = self.build_resolver(req.collection_id.as_deref());
        let resolved =
            resolver.resolve_request(&req, &col_default_headers, col_default_auth.as_ref());

        let (cancel_tx, cancel_rx) = oneshot::channel();
        if let Some(tab_mut) = self.tabs.get_mut(self.active_tab_index) {
            tab_mut.is_loading = true;
            tab_mut.started_at = Some(Instant::now());
            tab_mut.cancel_tx = Some(cancel_tx);
            tab_mut.last_error = None;
            tab_mut.show_error_details = false;
        }

        let executor = self.executor.clone();
        let settings = self.settings.clone();
        let tx = self.event_tx.clone();
        let repaint_ctx = ctx.clone();

        self.last_status_message = format!("Sending {} {}", req.method, resolved.effective_url);

        self.runtime.spawn(async move {
            let result = executor.execute(resolved, settings, cancel_rx).await;
            let _ = tx.send(AppEvent::RequestCompleted { tab_id, result });
            repaint_ctx.request_repaint();
        });
    }

    pub fn cancel_active_request(&mut self) {
        if let Some(tab) = self.active_tab_mut() {
            if let Some(cancel) = tab.cancel_tx.take() {
                let _ = cancel.send(());
            }
            tab.is_loading = false;
            tab.started_at = None;
        }
        self.last_status_message = "Request cancelled".to_string();
    }

    // -------------------------------------------------------------------------
    // Import & Export
    // -------------------------------------------------------------------------

    pub fn open_import_modal(&mut self) {
        self.import_modal.reset(&self.active_workspace_id);
    }

    pub fn start_import_preview_file(&mut self, path: PathBuf, ctx: &egui::Context) {
        self.import_modal.file_path = path.display().to_string();
        self.import_modal.is_parsing = true;
        self.import_modal.error = None;
        self.import_modal.preview = None;
        self.import_modal.completion_message = None;

        let options = ImportOptions {
            group_har_by_host: self.import_modal.group_har_by_host,
            target_workspace_id: self.import_modal.target_workspace_id.clone(),
            collection_name_override: if self
                .import_modal
                .collection_name_override
                .trim()
                .is_empty()
            {
                None
            } else {
                Some(
                    self.import_modal
                        .collection_name_override
                        .trim()
                        .to_string(),
                )
            },
        };
        let tx = self.event_tx.clone();
        let repaint_ctx = ctx.clone();

        self.runtime.spawn_blocking(move || {
            let result = import_from_file(&path, &options);
            let _ = tx.send(AppEvent::ImportPreviewReady { result });
            repaint_ctx.request_repaint();
        });
    }

    pub fn start_import_preview_paste(&mut self, ctx: &egui::Context) {
        let content = self.import_modal.pasted_content.clone();
        if content.trim().is_empty() {
            self.import_modal.error =
                Some("Paste HAR, Postman, OpenAPI, or cURL content first.".to_string());
            return;
        }
        self.import_modal.is_parsing = true;
        self.import_modal.error = None;
        self.import_modal.preview = None;
        self.import_modal.completion_message = None;

        let options = ImportOptions {
            group_har_by_host: self.import_modal.group_har_by_host,
            target_workspace_id: self.import_modal.target_workspace_id.clone(),
            collection_name_override: if self
                .import_modal
                .collection_name_override
                .trim()
                .is_empty()
            {
                None
            } else {
                Some(
                    self.import_modal
                        .collection_name_override
                        .trim()
                        .to_string(),
                )
            },
        };
        let tx = self.event_tx.clone();
        let repaint_ctx = ctx.clone();

        self.runtime.spawn_blocking(move || {
            let result = import_from_str(None, None, &content, &options);
            let _ = tx.send(AppEvent::ImportPreviewReady { result });
            repaint_ctx.request_repaint();
        });
    }

    pub fn commit_import(&mut self) {
        let Some(bundle) = self.import_modal.preview.clone() else {
            return;
        };
        let target_ws = self.import_modal.target_workspace_id.clone();
        match self
            .db
            .repo()
            .import_bundle_transactional(&bundle, &target_ws)
        {
            Ok((cols, folders, reqs, envs)) => {
                info!(cols, folders, reqs, envs, "Transactional import committed");
                if target_ws == self.active_workspace_id {
                    self.reload_workspace_data();
                } else {
                    self.switch_workspace(target_ws);
                }
                let msg = format!(
                    "Imported {cols} collection(s), {folders} folder(s), {reqs} request(s), {envs} environment(s)."
                );
                self.import_modal.completion_message = Some(msg.clone());
                self.import_modal.preview = None;
                self.sidebar_section = SidebarSection::Collections;
                self.toast(msg, ToastKind::Success);
            }
            Err(e) => {
                self.import_modal.error = Some(e.user_message());
                self.toast(e.user_message(), ToastKind::Error);
            }
        }
    }

    pub fn open_export_modal_for_workspace(&mut self) {
        let secrets = count_secrets(&self.collections, &self.environments);
        self.export_modal = ExportModalState {
            open: true,
            format: ExportFormat::NativeBackup,
            scope_kind: ExportScopeKind::Workspace,
            scope_collection_id: self.collections.first().map(|c| c.collection.id.clone()),
            scope_env_id: self.environments.first().map(|e| e.id.clone()),
            redact_secrets: true,
            detected_secret_count: secrets,
            status_message: None,
            error: None,
        };
    }

    pub fn open_export_modal_for_collection(&mut self, collection_id: String) {
        let secrets = self
            .collections
            .iter()
            .find(|c| c.collection.id == collection_id)
            .map(|c| count_secrets(std::slice::from_ref(c), &[]))
            .unwrap_or(0);
        self.export_modal = ExportModalState {
            open: true,
            format: ExportFormat::PostmanCollectionV21,
            scope_kind: ExportScopeKind::Collection,
            scope_collection_id: Some(collection_id),
            scope_env_id: None,
            redact_secrets: true,
            detected_secret_count: secrets,
            status_message: None,
            error: None,
        };
    }

    pub fn refresh_export_secret_count(&mut self) {
        self.export_modal.detected_secret_count = match self.export_modal.scope_kind {
            ExportScopeKind::Workspace => count_secrets(&self.collections, &self.environments),
            ExportScopeKind::Collection => self
                .export_modal
                .scope_collection_id
                .as_deref()
                .and_then(|cid| self.collections.iter().find(|c| c.collection.id == cid))
                .map(|c| count_secrets(std::slice::from_ref(c), &[]))
                .unwrap_or(0),
            ExportScopeKind::Environment => self
                .export_modal
                .scope_env_id
                .as_deref()
                .and_then(|eid| self.environments.iter().find(|e| e.id == eid))
                .map(|e| count_secrets(&[], std::slice::from_ref(e)))
                .unwrap_or(0),
            ExportScopeKind::ActiveRequest => self
                .active_tab()
                .map(|t| usize::from(t.request.auth.has_secret()))
                .unwrap_or(0),
        };
    }

    pub fn build_export_payload(&self) -> Result<(String, String), String> {
        let redact = self.export_modal.redact_secrets;
        let fmt = self.export_modal.format;

        match fmt {
            ExportFormat::Curl => {
                let req = self
                    .active_tab()
                    .ok_or_else(|| "No active request".to_string())?
                    .request
                    .clone();
                let mut copy = req;
                if redact {
                    copy.auth = copy.auth.redacted();
                }
                Ok((curl::generate_curl(&copy), "request.sh".to_string()))
            }
            ExportFormat::PostmanEnvironment => {
                let env = self
                    .export_modal
                    .scope_env_id
                    .as_deref()
                    .and_then(|id| self.environments.iter().find(|e| e.id == id))
                    .or_else(|| self.environments.first())
                    .ok_or_else(|| "No environment available to export".to_string())?;
                let payload_env = if redact {
                    redact_environment(env)
                } else {
                    env.clone()
                };
                let text = postman::export_postman_environment(&payload_env)
                    .map_err(|e| e.user_message())?;
                Ok((
                    text,
                    format!("{}.postman_environment.json", sanitize_filename(&env.name)),
                ))
            }
            ExportFormat::NativeBackup => {
                let cols: Vec<CollectionTree> = match self.export_modal.scope_kind {
                    ExportScopeKind::Collection => self
                        .export_modal
                        .scope_collection_id
                        .as_deref()
                        .and_then(|id| self.collections.iter().find(|c| c.collection.id == id))
                        .map(|c| {
                            vec![if redact {
                                redact_collection_tree(c)
                            } else {
                                c.clone()
                            }]
                        })
                        .unwrap_or_default(),
                    _ => self
                        .collections
                        .iter()
                        .map(|c| {
                            if redact {
                                redact_collection_tree(c)
                            } else {
                                c.clone()
                            }
                        })
                        .collect(),
                };
                let envs: Vec<Environment> = if matches!(
                    self.export_modal.scope_kind,
                    ExportScopeKind::Workspace | ExportScopeKind::Environment
                ) {
                    self.environments
                        .iter()
                        .map(|e| {
                            if redact {
                                redact_environment(e)
                            } else {
                                e.clone()
                            }
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                let text =
                    native::export_native_backup(&cols, &envs).map_err(|e| e.user_message())?;
                Ok((text, "ruvia_backup.json".to_string()))
            }
            ExportFormat::PostmanCollectionV21
            | ExportFormat::Har
            | ExportFormat::OpenApiJson
            | ExportFormat::OpenApiYaml => {
                let col = self
                    .export_modal
                    .scope_collection_id
                    .as_deref()
                    .and_then(|id| self.collections.iter().find(|c| c.collection.id == id))
                    .or_else(|| self.collections.first())
                    .ok_or_else(|| "No collection available to export".to_string())?;
                let payload_col = if redact {
                    redact_collection_tree(col)
                } else {
                    col.clone()
                };
                let safe = sanitize_filename(&col.collection.name);
                let (text, filename) = match fmt {
                    ExportFormat::PostmanCollectionV21 => (
                        postman::export_postman_collection(&payload_col)
                            .map_err(|e| e.user_message())?,
                        format!("{safe}.postman_collection.json"),
                    ),
                    ExportFormat::Har => (
                        har::export_collection_to_har(&payload_col)
                            .map_err(|e| e.user_message())?,
                        format!("{safe}.har"),
                    ),
                    ExportFormat::OpenApiJson => (
                        openapi::export_openapi_json(&payload_col).map_err(|e| e.user_message())?,
                        format!("{safe}.openapi.json"),
                    ),
                    ExportFormat::OpenApiYaml => (
                        openapi::export_openapi_yaml(&payload_col).map_err(|e| e.user_message())?,
                        format!("{safe}.openapi.yaml"),
                    ),
                    _ => unreachable!(),
                };
                Ok((text, filename))
            }
        }
    }

    // -------------------------------------------------------------------------
    // Collection Runner
    // -------------------------------------------------------------------------

    pub fn open_runner_for_collection(&mut self, collection_id: &str) {
        if let Some(tree) = self
            .collections
            .iter()
            .find(|c| c.collection.id == collection_id)
        {
            let requests = tree.collect_requests_recursive(None);
            self.runner_modal = RunnerModalState {
                open: true,
                target_name: tree.collection.name.clone(),
                requests,
                collection_id: Some(collection_id.to_string()),
                delay_ms: 100,
                is_running: false,
                cancel_tx: None,
                summary: None,
            };
        }
    }

    pub fn open_runner_for_folder(&mut self, collection_id: &str, folder_id: &str) {
        if let Some(tree) = self
            .collections
            .iter()
            .find(|c| c.collection.id == collection_id)
        {
            let folder_name = tree
                .folders
                .iter()
                .find(|f| f.id == folder_id)
                .map(|f| f.name.clone())
                .unwrap_or_else(|| "Folder".to_string());
            let requests = tree.collect_requests_recursive(Some(folder_id));
            self.runner_modal = RunnerModalState {
                open: true,
                target_name: folder_name,
                requests,
                collection_id: Some(collection_id.to_string()),
                delay_ms: 100,
                is_running: false,
                cancel_tx: None,
                summary: None,
            };
        }
    }

    pub fn start_collection_run(&mut self, ctx: &egui::Context) {
        if self.runner_modal.is_running || self.runner_modal.requests.is_empty() {
            return;
        }
        let requests = self.runner_modal.requests.clone();
        let target_name = self.runner_modal.target_name.clone();
        let delay_ms = self.runner_modal.delay_ms;
        let resolver = self.build_resolver(self.runner_modal.collection_id.as_deref());
        let (col_headers, col_auth) = self
            .runner_modal
            .collection_id
            .as_deref()
            .and_then(|cid| self.collections.iter().find(|t| t.collection.id == cid))
            .map(|t| {
                (
                    t.collection.default_headers.clone(),
                    t.collection.default_auth.clone(),
                )
            })
            .unwrap_or_default();

        let (cancel_tx, mut cancel_rx) = oneshot::channel();
        self.runner_modal.is_running = true;
        self.runner_modal.cancel_tx = Some(cancel_tx);
        self.runner_modal.summary = Some(CollectionRunSummary {
            target_name: target_name.clone(),
            total: requests.len(),
            ..Default::default()
        });

        let executor = self.executor.clone();
        let settings = self.settings.clone();
        let tx = self.event_tx.clone();
        let repaint_ctx = ctx.clone();

        self.runtime.spawn(async move {
            let mut summary = CollectionRunSummary {
                target_name,
                total: requests.len(),
                ..Default::default()
            };
            for (idx, req) in requests.iter().enumerate() {
                if cancel_rx.try_recv().is_ok() {
                    summary.cancelled = true;
                    summary.skipped = requests.len().saturating_sub(idx);
                    break;
                }
                let resolved = resolver.resolve_request(req, &col_headers, col_auth.as_ref());
                let (_inner_tx, inner_rx) = oneshot::channel();
                let item = match executor.execute(resolved, settings.clone(), inner_rx).await {
                    Ok(resp) => {
                        summary.total_duration_ms += resp.duration_ms;
                        for a in &resp.assertion_results {
                            if a.passed {
                                summary.passed_assertions += 1;
                            } else {
                                summary.failed_assertions += 1;
                            }
                        }
                        CollectionRunItemResult {
                            request_id: req.id.clone(),
                            request_name: req.name.clone(),
                            method: req.method.as_str().to_string(),
                            url: req.url.clone(),
                            status_code: Some(resp.status_code),
                            duration_ms: resp.duration_ms,
                            error: None,
                            assertions: resp.assertion_results,
                        }
                    }
                    Err(e) => CollectionRunItemResult {
                        request_id: req.id.clone(),
                        request_name: req.name.clone(),
                        method: req.method.as_str().to_string(),
                        url: req.url.clone(),
                        status_code: None,
                        duration_ms: 0,
                        error: Some(e.user_message()),
                        assertions: Vec::new(),
                    },
                };
                if item.passed() {
                    summary.passed_requests += 1;
                } else {
                    summary.failed_requests += 1;
                }
                summary.completed += 1;
                summary.items.push(item.clone());
                let _ = tx.send(AppEvent::RunnerItemCompleted { item });
                let _ = tx.send(AppEvent::RunnerProgress {
                    completed: summary.completed,
                    total: summary.total,
                });
                repaint_ctx.request_repaint();

                if delay_ms > 0 && idx + 1 < requests.len() {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }
            }
            let _ = tx.send(AppEvent::RunnerFinished { summary });
            repaint_ctx.request_repaint();
        });
    }

    // -------------------------------------------------------------------------
    // Poll Background Events
    // -------------------------------------------------------------------------

    pub fn poll_events(&mut self) {
        while let Ok(event) = self.event_rx.try_recv() {
            match event {
                AppEvent::RequestCompleted { tab_id, result } => {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.tab_id == tab_id) {
                        tab.is_loading = false;
                        tab.started_at = None;
                        tab.cancel_tx = None;
                        match result {
                            Ok(resp) => {
                                let should_record = self.settings.record_history;
                                let persist_sensitive = self.settings.persist_sensitive_history;
                                let req_snapshot = tab.request.clone();
                                tab.cached_pretty_json = if resp.size_bytes <= 256 * 1024 {
                                    resp.pretty_json()
                                } else {
                                    None
                                };
                                tab.cached_response_url = resp.effective_url.clone();
                                let status_line = format!(
                                    "{} {} ({} ms)",
                                    resp.status_code, resp.status_text, resp.duration_ms
                                );
                                if should_record {
                                    let entry = HistoryEntry::from_execution(
                                        &self.active_workspace_id,
                                        &req_snapshot,
                                        &resp,
                                        persist_sensitive,
                                    );
                                    if self.db.repo().record_history(&entry).is_ok() {
                                        self.history.insert(0, entry);
                                        if self.history.len() > 500 {
                                            self.history.truncate(500);
                                        }
                                    }
                                }
                                tab.response = Some(resp);
                                tab.last_error = None;
                                self.last_status_message = status_line;
                            }
                            Err(err) => {
                                let msg = err.user_message();
                                tab.last_error = Some(err);
                                self.last_status_message = msg;
                            }
                        }
                    }
                }
                AppEvent::ImportPreviewReady { result } => {
                    self.import_modal.is_parsing = false;
                    match result {
                        Ok(bundle) => {
                            self.import_modal.error = None;
                            self.import_modal.preview = Some(bundle);
                        }
                        Err(e) => {
                            self.import_modal.error = Some(e.user_message());
                        }
                    }
                }
                AppEvent::RunnerItemCompleted { item } => {
                    if let Some(ref mut summary) = self.runner_modal.summary {
                        if item.passed() {
                            summary.passed_requests += 1;
                        } else {
                            summary.failed_requests += 1;
                        }
                        for a in &item.assertions {
                            if a.passed {
                                summary.passed_assertions += 1;
                            } else {
                                summary.failed_assertions += 1;
                            }
                        }
                        summary.total_duration_ms += item.duration_ms;
                        summary.items.push(item);
                    }
                }
                AppEvent::RunnerProgress { completed, total } => {
                    if let Some(ref mut summary) = self.runner_modal.summary {
                        summary.completed = completed;
                        summary.total = total;
                    }
                }
                AppEvent::RunnerFinished { summary } => {
                    self.runner_modal.is_running = false;
                    self.runner_modal.cancel_tx = None;
                    let msg = format!(
                        "Run finished: {}/{} passed",
                        summary.passed_requests, summary.total
                    );
                    self.runner_modal.summary = Some(summary);
                    self.toast(msg, ToastKind::Info);
                }
                AppEvent::FlowProgress { flow_id, event } => {
                    if self.flow_ws.active_flow_id.as_deref() == Some(flow_id.as_str()) {
                        match event {
                            FlowExecutionEvent::RunStarted { run_id } => {
                                if let Some(ref mut run) = self.flow_ws.current_run {
                                    run.run_id = run_id;
                                }
                            }
                            FlowExecutionEvent::IterationProgress {
                                current,
                                total,
                                label,
                            } => {
                                self.flow_ws.iteration_progress = Some((current, total, label));
                            }
                            FlowExecutionEvent::NodeStarted { node_id, .. } => {
                                self.flow_ws
                                    .live_node_states
                                    .insert(node_id, NodeExecutionStatus::Running);
                            }
                            FlowExecutionEvent::NodeFinished { result } => {
                                let nid = result.node_id.clone();
                                self.flow_ws
                                    .live_node_states
                                    .insert(nid.clone(), result.status);
                                if self.flow_ws.selected_result_node_id.is_none()
                                    && result.node_kind == "Request"
                                {
                                    self.flow_ws.selected_result_node_id = Some(nid);
                                }
                                if let Some(ref mut run) = self.flow_ws.current_run {
                                    run.node_results.push(*result);
                                }
                            }
                            FlowExecutionEvent::SetupFinished { result } => {
                                if let Some(ref mut run) = self.flow_ws.current_run {
                                    run.setup_results.push(*result);
                                }
                            }
                            FlowExecutionEvent::TeardownFinished { result } => {
                                if let Some(ref mut run) = self.flow_ws.current_run {
                                    run.teardown_results.push(*result);
                                }
                            }
                            FlowExecutionEvent::Paused(snap) => {
                                self.flow_ws.paused_snapshot = Some(*snap);
                                self.flow_ws.bottom_open = true;
                                self.flow_ws.bottom_tab =
                                    crate::app::flow_state::FlowBottomTab::Debugger;
                            }
                            FlowExecutionEvent::Resumed => {
                                self.flow_ws.paused_snapshot = None;
                            }
                            FlowExecutionEvent::Log(entry) => {
                                if let Some(ref mut run) = self.flow_ws.current_run {
                                    run.logs.push(entry);
                                }
                            }
                            FlowExecutionEvent::Console(entry) => {
                                if let Some(ref mut run) = self.flow_ws.current_run {
                                    run.console.push(entry);
                                }
                            }
                            FlowExecutionEvent::VariablesUpdated { preview } => {
                                if let Some(ref mut run) = self.flow_ws.current_run {
                                    run.runtime_variables_preview = preview;
                                }
                            }
                        }
                    }
                }
                AppEvent::FlowRunCompleted {
                    flow_id,
                    result,
                    runtime_ctx,
                } => {
                    self.flow_ws.is_running = false;
                    self.flow_ws.active_run_cancel_tx = None;
                    self.flow_ws.debug_cmd_tx = None;
                    self.flow_ws.paused_snapshot = None;
                    self.flow_ws.iteration_progress = None;
                    let _ = self.db.repo().upsert_flow_run(&result);
                    self.flow_ws
                        .latest_statuses
                        .insert(flow_id.clone(), result.status);
                    if self.flow_ws.active_flow_id.as_deref() == Some(flow_id.as_str()) {
                        self.flow_ws.live_node_states.clear();
                        for nr in &result.node_results {
                            self.flow_ws
                                .live_node_states
                                .insert(nr.node_id.clone(), nr.status);
                        }
                        if self.flow_ws.selected_result_node_id.is_none() {
                            self.flow_ws.selected_result_node_id = result
                                .node_results
                                .iter()
                                .find(|n| n.node_kind == "Request")
                                .map(|n| n.node_id.clone());
                        }
                        self.flow_ws.last_runtime_context = Some(runtime_ctx);
                        self.flow_ws.run_history = self
                            .db
                            .repo()
                            .list_flow_runs(&flow_id, 25)
                            .unwrap_or_default();
                        let toast_kind = match result.status {
                            FlowRunStatus::Passed => ToastKind::Success,
                            FlowRunStatus::Cancelled => ToastKind::Warning,
                            _ => ToastKind::Error,
                        };
                        let msg = format!(
                            "Flow '{}': {} ({} ms)",
                            result.flow_name,
                            result.status.label(),
                            result.total_duration_ms
                        );
                        self.flow_ws.current_run = Some(*result);
                        self.toast(msg, toast_kind);
                    }
                }
                AppEvent::UpdateCheckCompleted { result } => match result {
                    Ok(res) => {
                        let (msg, kind) = match &res {
                            crate::network::updater::UpdateCheckResult::UpdateAvailable {
                                latest_version,
                                ..
                            } => (
                                format!("Update available: v{latest_version}"),
                                ToastKind::Info,
                            ),
                            crate::network::updater::UpdateCheckResult::UpToDate {
                                current_version,
                                ..
                            } => (
                                format!("Ruvia is up to date (v{current_version})"),
                                ToastKind::Success,
                            ),
                        };
                        self.update_status = UpdateStatus::Checked(res);
                        self.toast(msg, kind);
                    }
                    Err(err) => {
                        let msg = err.user_message();
                        self.update_status = UpdateStatus::Error(msg.clone());
                        self.toast(msg, ToastKind::Warning);
                    }
                },
                AppEvent::UpdateDownloadProgress {
                    version,
                    downloaded_bytes,
                    total_bytes,
                } => {
                    if matches!(self.update_status, UpdateStatus::Downloading { .. }) {
                        self.update_status = UpdateStatus::Downloading {
                            version,
                            downloaded_bytes,
                            total_bytes,
                        };
                    }
                }
                AppEvent::UpdateDownloadCompleted { result } => {
                    self.update_cancel_tx = None;
                    match result {
                        Ok(update) => {
                            let ver = update.version.clone();
                            self.update_status = UpdateStatus::ReadyToInstall {
                                update,
                                release_url: self.update_release_url.clone(),
                            };
                            self.toast(
                                format!("Update v{ver} downloaded and SHA-256 verified."),
                                ToastKind::Success,
                            );
                        }
                        Err(crate::errors::AppError::Cancelled) => {
                            self.update_status = UpdateStatus::Idle;
                            self.toast("Update download cancelled.", ToastKind::Info);
                        }
                        Err(err) => {
                            let msg = err.user_message();
                            self.update_status = UpdateStatus::Error(msg.clone());
                            self.toast(msg, ToastKind::Error);
                        }
                    }
                }
            }
        }
        self.prune_toasts();

        // Periodically detect external SQLite changes (e.g. from the `ruvia-mcp` STDIO server).
        if self.last_db_poll.elapsed() >= Duration::from_millis(1500) {
            self.last_db_poll = Instant::now();
            let repo = self.db.repo();
            if let Ok(ver) = repo.data_version() {
                if ver != self.last_db_data_version {
                    self.last_db_data_version = ver;
                    self.reload_workspace_data();
                    // Sync clean open tabs if their saved request changed externally; never clobber dirty edits.
                    for tab in &mut self.tabs {
                        if !tab.is_dirty() && tab.request.collection_id.is_some() {
                            if let Ok(Some(fresh)) = repo.get_request(&tab.request.id) {
                                if fresh != tab.saved_snapshot {
                                    tab.request = fresh.clone();
                                    tab.body_drafts.store(&tab.request.body);
                                    tab.saved_snapshot = fresh;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // Delete / Rename / Create Confirmations
    // -------------------------------------------------------------------------

    pub fn execute_delete(&mut self, target: ConfirmDeleteTarget) {
        let repo = self.db.repo();
        let res = match &target {
            ConfirmDeleteTarget::Collection { id, .. } => repo.delete_collection(id),
            ConfirmDeleteTarget::Folder { id, .. } => repo.delete_folder(id),
            ConfirmDeleteTarget::Request { id, .. } => repo.delete_request(id),
            ConfirmDeleteTarget::Environment { id, .. } => repo.delete_environment(id),
            ConfirmDeleteTarget::Flow { id, .. } => {
                if self.flow_ws.active_flow_id.as_deref() == Some(id.as_str()) {
                    self.cancel_flow_run();
                    self.flow_ws.active_flow_id = None;
                    self.flow_ws.draft = None;
                    self.flow_ws.saved_snapshot = None;
                    self.flow_ws.current_run = None;
                    self.flow_ws.live_node_states.clear();
                    self.flow_ws.run_history.clear();
                }
                repo.delete_flow(id)
            }
            ConfirmDeleteTarget::ClearHistory => repo.clear_history(&self.active_workspace_id),
        };
        match res {
            Ok(()) => {
                self.reload_workspace_data();
                self.toast("Deleted successfully", ToastKind::Success);
            }
            Err(e) => self.toast(e.user_message(), ToastKind::Error),
        }
    }

    pub fn execute_rename(&mut self, target: RenameTarget) {
        let repo = self.db.repo();
        let res = match target {
            RenameTarget::Workspace { id, name } => {
                if let Some(mut ws) = self.workspaces.iter().find(|w| w.id == id).cloned() {
                    ws.name = name.trim().to_string();
                    repo.update_workspace(&ws)
                } else {
                    Ok(())
                }
            }
            RenameTarget::Collection { id, name } => {
                if let Some(tree) = self.collections.iter().find(|c| c.collection.id == id) {
                    let mut col = tree.collection.clone();
                    col.name = name.trim().to_string();
                    repo.upsert_collection(&col)
                } else {
                    Ok(())
                }
            }
            RenameTarget::Folder { id, name } => {
                let found = self
                    .collections
                    .iter()
                    .flat_map(|c| c.folders.iter())
                    .find(|f| f.id == id)
                    .cloned();
                if let Some(mut f) = found {
                    f.name = name.trim().to_string();
                    repo.upsert_folder(&f)
                } else {
                    Ok(())
                }
            }
            RenameTarget::Request { id, name } => {
                let found = self
                    .collections
                    .iter()
                    .flat_map(|c| c.requests.iter())
                    .find(|r| r.id == id)
                    .cloned();
                if let Some(mut r) = found {
                    r.name = name.trim().to_string();
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.request.id == id) {
                        tab.request.name = r.name.clone();
                        tab.saved_snapshot.name = r.name.clone();
                    }
                    repo.upsert_request(&r)
                } else {
                    Ok(())
                }
            }
            RenameTarget::Flow { id, name } => {
                let trimmed = name.trim().to_string();
                if trimmed.is_empty() {
                    Ok(())
                } else if let Some(mut f) = self.flow_ws.flows.iter().find(|f| f.id == id).cloned()
                {
                    f.name = trimmed.clone();
                    if self.flow_ws.active_flow_id.as_deref() == Some(id.as_str()) {
                        if let Some(ref mut d) = self.flow_ws.draft {
                            d.name = trimmed.clone();
                        }
                        if let Some(ref mut s) = self.flow_ws.saved_snapshot {
                            s.name = trimmed;
                        }
                    }
                    repo.upsert_flow(&f)
                } else {
                    Ok(())
                }
            }
        };
        match res {
            Ok(()) => {
                self.reload_workspace_data();
                self.toast("Renamed successfully", ToastKind::Success);
            }
            Err(e) => self.toast(e.user_message(), ToastKind::Error),
        }
    }

    pub fn execute_create(&mut self, dialog: CreateDialog) {
        let repo = self.db.repo();
        match dialog {
            CreateDialog::Workspace { name } => {
                let trimmed = name.trim();
                if trimmed.is_empty() {
                    return;
                }
                let ws = Workspace::new(trimmed);
                if let Ok(()) = repo.create_workspace(&ws) {
                    self.switch_workspace(ws.id);
                    self.toast(format!("Created workspace '{trimmed}'"), ToastKind::Success);
                }
            }
            CreateDialog::Collection { name } => {
                let trimmed = name.trim();
                if trimmed.is_empty() {
                    return;
                }
                let col = Collection::new(&self.active_workspace_id, trimmed);
                if let Ok(()) = repo.upsert_collection(&col) {
                    self.reload_workspace_data();
                    self.toast(
                        format!("Created collection '{trimmed}'"),
                        ToastKind::Success,
                    );
                }
            }
            CreateDialog::Folder {
                collection_id,
                parent_folder_id,
                name,
            } => {
                let trimmed = name.trim();
                if trimmed.is_empty() {
                    return;
                }
                let folder = Folder::new(collection_id, parent_folder_id, trimmed);
                if let Ok(()) = repo.upsert_folder(&folder) {
                    self.reload_workspace_data();
                    self.toast(format!("Created folder '{trimmed}'"), ToastKind::Success);
                }
            }
            CreateDialog::Flow { name } => {
                let trimmed = name.trim();
                if trimmed.is_empty() {
                    return;
                }
                self.create_flow(trimmed);
            }
            CreateDialog::SaveRequestAs {
                collection_id,
                folder_id,
                name,
            } => {
                let col_id = match collection_id {
                    Some(id) => id,
                    None => {
                        let col = Collection::new(&self.active_workspace_id, "My Collection");
                        if let Err(e) = repo.upsert_collection(&col) {
                            self.toast(e.user_message(), ToastKind::Error);
                            return;
                        }
                        col.id
                    }
                };
                if let Some(tab) = self.active_tab_mut() {
                    let trimmed = name.trim();
                    if !trimmed.is_empty() {
                        tab.request.name = trimmed.to_string();
                    }
                    tab.request.collection_id = Some(col_id);
                    tab.request.folder_id = folder_id;
                    let req = tab.request.clone();
                    match repo.upsert_request(&req) {
                        Ok(()) => {
                            tab.mark_saved();
                            self.reload_workspace_data();
                            self.toast(format!("Saved '{}'", req.name), ToastKind::Success);
                        }
                        Err(e) => self.toast(e.user_message(), ToastKind::Error),
                    }
                }
            }
        }
    }

    pub fn create_request_in(&mut self, collection_id: String, folder_id: Option<String>) {
        let mut req = ApiRequest::new("New Request", HttpMethod::Get, "");
        req.collection_id = Some(collection_id);
        req.folder_id = folder_id;
        if let Err(e) = self.db.repo().upsert_request(&req) {
            self.toast(e.user_message(), ToastKind::Error);
            return;
        }
        self.reload_workspace_data();
        self.open_request_in_tab(req);
    }

    pub fn duplicate_request_in_tree(&mut self, req: &ApiRequest) {
        let mut copy = req.clone();
        copy.id = uuid::Uuid::new_v4().to_string();
        copy.name = format!("{} (Copy)", copy.name);
        copy.sort_order = req.sort_order + 1;
        if let Err(e) = self.db.repo().upsert_request(&copy) {
            self.toast(e.user_message(), ToastKind::Error);
            return;
        }
        self.reload_workspace_data();
        self.open_request_in_tab(copy);
        self.toast("Duplicated request", ToastKind::Success);
    }

    pub fn open_palette(&mut self, mode: PaletteMode) {
        self.palette.open = true;
        if mode == PaletteMode::Commands && self.palette.mode != PaletteMode::Commands {
            self.palette.query.clear();
        }
        self.palette.mode = mode;
        self.palette.selected_index = 0;
        self.palette.just_opened = true;
    }

    // -------------------------------------------------------------------------
    // Request Flow Builder Operations
    // -------------------------------------------------------------------------

    pub fn known_request_ids(&self) -> HashSet<String> {
        self.collections
            .iter()
            .flat_map(|c| c.requests.iter().map(|r| r.id.clone()))
            .collect()
    }

    pub fn requests_by_id_map(&self) -> HashMap<String, ApiRequest> {
        self.collections
            .iter()
            .flat_map(|c| c.requests.iter().map(|r| (r.id.clone(), r.clone())))
            .collect()
    }

    pub fn find_saved_request(&self, request_id: &str) -> Option<&ApiRequest> {
        self.collections
            .iter()
            .flat_map(|c| c.requests.iter())
            .find(|r| r.id == request_id)
    }

    pub fn select_flow(&mut self, flow_id: &str) {
        if self.flow_ws.active_flow_id.as_deref() == Some(flow_id) {
            self.sidebar_section = SidebarSection::Flows;
            return;
        }
        if let Some(flow) = self.flow_ws.flows.iter().find(|f| f.id == flow_id).cloned() {
            let known_ids = self.known_request_ids();
            self.flow_ws.active_flow_id = Some(flow.id.clone());
            self.flow_ws.draft = Some(flow.clone());
            self.flow_ws.saved_snapshot = Some(flow);
            self.flow_ws.undo_stack.clear();
            self.flow_ws.redo_stack.clear();
            self.flow_ws.selection = FlowSelection::Flow;
            self.flow_ws.pending_connection = None;
            self.flow_ws.live_node_states.clear();
            self.flow_ws.current_run = None;
            self.flow_ws.selected_result_node_id = None;
            self.flow_ws.last_runtime_context = None;
            self.flow_ws.run_history = self
                .db
                .repo()
                .list_flow_runs(flow_id, 25)
                .unwrap_or_default();
            self.flow_ws.revalidate(&known_ids);
            self.flow_ws.request_fit_view = true;
            self.sidebar_section = SidebarSection::Flows;
        }
    }

    pub fn create_flow(&mut self, name: &str) {
        let flow = Flow::new(&self.active_workspace_id, name);
        let id = flow.id.clone();
        match self.db.repo().upsert_flow(&flow) {
            Ok(()) => {
                self.reload_workspace_data();
                self.select_flow(&id);
                self.toast(format!("Created flow '{name}'"), ToastKind::Success);
            }
            Err(e) => self.toast(e.user_message(), ToastKind::Error),
        }
    }

    pub fn create_sample_flow(&mut self) {
        let mut flow = Flow::empty(&self.active_workspace_id, "Auth & Verify Flow");
        flow.description =
            "Sample multi-step flow: extract token from first request and verify downstream."
                .to_string();
        flow.variables
            .push(FlowVariable::secret("access_token", ""));
        flow.variables
            .push(FlowVariable::new("expected_status", "200"));

        let first_req = self
            .collections
            .iter()
            .flat_map(|c| c.requests.iter())
            .next()
            .cloned();

        let start = FlowNode::start([60.0, 140.0]);
        let mut step1 = FlowNode::request(
            first_req
                .as_ref()
                .map(|r| r.name.clone())
                .unwrap_or_else(|| "Login / Step 1".to_string()),
            first_req.as_ref().map(|r| r.id.clone()),
            first_req
                .as_ref()
                .map(|r| r.name.clone())
                .unwrap_or_default(),
            [300.0, 140.0],
        );
        if let crate::core::flow::FlowNodeKind::Request(ref mut cfg) = step1.kind {
            cfg.extractions.push(OutputExtraction::json_path(
                "$.data.token",
                "access_token",
                true,
            ));
            if let Some(ext) = cfg.extractions.first_mut() {
                ext.required = false;
            }
        }
        let cond = FlowNode::condition(
            "HTTP 200?",
            crate::core::flow::ConditionNodeConfig::default(),
            [580.0, 140.0],
        );
        let end_ok = FlowNode::end("Success", EndOutcome::Success, [860.0, 80.0]);
        let end_fail = FlowNode::end("Failed", EndOutcome::Failure, [860.0, 220.0]);

        flow.edges = vec![
            FlowEdge::new(&start.id, EdgePort::Out, &step1.id),
            FlowEdge::new(&step1.id, EdgePort::Out, &cond.id),
            FlowEdge::new(&cond.id, EdgePort::True, &end_ok.id),
            FlowEdge::new(&cond.id, EdgePort::False, &end_fail.id),
        ];
        flow.nodes = vec![start, step1, cond, end_ok, end_fail];

        let id = flow.id.clone();
        match self.db.repo().upsert_flow(&flow) {
            Ok(()) => {
                self.reload_workspace_data();
                self.select_flow(&id);
                self.toast("Created sample flow", ToastKind::Success);
            }
            Err(e) => self.toast(e.user_message(), ToastKind::Error),
        }
    }

    pub fn duplicate_flow(&mut self, flow_id: &str) {
        let Some(mut copy) = self.flow_ws.flows.iter().find(|f| f.id == flow_id).cloned() else {
            return;
        };
        let now = chrono::Utc::now();
        copy.id = uuid::Uuid::new_v4().to_string();
        copy.name = format!("{} (Copy)", copy.name);
        copy.created_at = now;
        copy.updated_at = now;
        let new_id = copy.id.clone();
        match self.db.repo().upsert_flow(&copy) {
            Ok(()) => {
                self.reload_workspace_data();
                self.select_flow(&new_id);
                self.toast(format!("Duplicated '{}'", copy.name), ToastKind::Success);
            }
            Err(e) => self.toast(e.user_message(), ToastKind::Error),
        }
    }

    pub fn save_active_flow(&mut self) {
        let Some(mut flow) = self.flow_ws.draft.clone() else {
            return;
        };
        flow.updated_at = chrono::Utc::now();
        match self.db.repo().upsert_flow(&flow) {
            Ok(()) => {
                self.flow_ws.draft = Some(flow.clone());
                self.flow_ws.saved_snapshot = Some(flow.clone());
                let known_ids = self.known_request_ids();
                self.flow_ws.revalidate(&known_ids);
                self.reload_workspace_data();
                self.toast(format!("Saved flow '{}'", flow.name), ToastKind::Success);
            }
            Err(e) => self.toast(e.user_message(), ToastKind::Error),
        }
    }

    pub fn validate_active_flow(&mut self) {
        let known_ids = self.known_request_ids();
        self.flow_ws.revalidate(&known_ids);
        let errs = self.flow_ws.validation.error_count();
        let warns = self.flow_ws.validation.warning_count();
        self.flow_ws.show_validation_details = errs > 0 || warns > 0;
        if errs == 0 && warns == 0 {
            self.toast("Flow graph is valid", ToastKind::Success);
        } else {
            self.toast(
                format!("Validation: {errs} error(s), {warns} warning(s)"),
                if errs > 0 {
                    ToastKind::Error
                } else {
                    ToastKind::Warning
                },
            );
        }
    }

    pub fn request_run_active_flow(&mut self, single_node_id: Option<String>, ctx: &egui::Context) {
        let mode = if single_node_id.is_some() {
            FlowRunMode::Single
        } else {
            self.flow_ws
                .draft
                .as_ref()
                .map(|f| f.iteration_settings.mode)
                .unwrap_or(FlowRunMode::Single)
        };
        self.request_run_flow_with_options(single_node_id, mode, false, ctx);
    }

    pub fn request_run_flow_with_options(
        &mut self,
        single_node_id: Option<String>,
        mode: FlowRunMode,
        debug_mode: bool,
        ctx: &egui::Context,
    ) {
        let Some(flow) = self.flow_ws.draft.clone() else {
            return;
        };
        if self.flow_ws.is_running {
            return;
        }
        let known_ids = self.known_request_ids();
        self.flow_ws.revalidate(&known_ids);
        if single_node_id.is_none() && !self.flow_ws.validation.is_valid() {
            self.flow_ws.show_validation_details = true;
            self.toast(
                format!(
                    "Fix {} graph validation error(s) before running.",
                    self.flow_ws.validation.error_count()
                ),
                ToastKind::Error,
            );
            return;
        }

        let env_name = self.active_environment().map(|e| e.name.as_str());
        let req_map = self.requests_by_id_map();
        if let Some(reason) = requires_run_confirmation(&flow, env_name, &req_map) {
            self.flow_ws.pending_run_confirmation = Some(PendingFlowRunConfirmation {
                flow_id: flow.id,
                flow_name: flow.name,
                reason,
                single_node_id,
                mode,
                debug_mode,
            });
            return;
        }
        self.start_flow_run_with_options(single_node_id, mode, debug_mode, ctx);
    }

    pub fn start_flow_run(&mut self, single_node_id: Option<String>, ctx: &egui::Context) {
        let mode = if single_node_id.is_some() {
            FlowRunMode::Single
        } else {
            self.flow_ws
                .draft
                .as_ref()
                .map(|f| f.iteration_settings.mode)
                .unwrap_or(FlowRunMode::Single)
        };
        self.start_flow_run_with_options(single_node_id, mode, false, ctx);
    }

    pub fn start_flow_run_with_options(
        &mut self,
        single_node_id: Option<String>,
        mode: FlowRunMode,
        debug_mode: bool,
        ctx: &egui::Context,
    ) {
        let Some(flow) = self.flow_ws.draft.clone() else {
            return;
        };
        if self.flow_ws.is_running {
            return;
        }
        if self.flow_ws.is_dirty() {
            self.save_active_flow();
        }
        let flow_id = flow.id.clone();
        let env = self.active_environment().cloned();
        let env_name = env.as_ref().map(|e| e.name.clone());

        let initial_run = FlowRunResult::new_running(&flow, env_name);
        let run_id = initial_run.run_id.clone();
        let _ = self.db.repo().upsert_flow_run(&initial_run);

        let (cancel_tx, cancel_rx) = watch::channel(false);
        let has_breakpoints = flow.nodes.iter().any(|n| n.breakpoint.any_enabled());
        let use_debugger = debug_mode || has_breakpoints;
        let (debug_tx, debug_rx) = if use_debugger {
            let (tx, rx) = tokio::sync::mpsc::channel(16);
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };

        self.flow_ws.is_running = true;
        self.flow_ws.active_run_cancel_tx = Some(cancel_tx);
        self.flow_ws.debug_cmd_tx = debug_tx;
        self.flow_ws.paused_snapshot = None;
        self.flow_ws.iteration_progress = None;
        self.flow_ws.current_run = Some(initial_run);
        self.flow_ws.live_node_states.clear();
        self.flow_ws.selected_result_node_id = single_node_id.clone();
        self.flow_ws.bottom_open = true;
        self.flow_ws
            .latest_statuses
            .insert(flow_id.clone(), FlowRunStatus::Running);

        let seed_context = if single_node_id.is_some() {
            self.flow_ws.last_runtime_context.clone()
        } else {
            None
        };
        let selected_row = Some(self.flow_ws.selected_dataset_row);

        let input = FlowExecutionInput {
            run_id: Some(run_id),
            flow,
            collections: self.collections.clone(),
            active_environment: env,
            global_variables: self.global_variables.clone(),
            app_settings: self.settings.clone(),
            runtime_inputs: self.flow_ws.runtime_inputs.clone(),
            network_policy: None,
            single_node_id,
            seed_context,
        };

        let executor = self.executor.clone();
        let tx = self.event_tx.clone();
        let egui_ctx = ctx.clone();

        self.runtime.spawn(async move {
            let tx_prog = tx.clone();
            let ctx_prog = egui_ctx.clone();
            let flow_id_prog = flow_id.clone();
            let (result, runtime_ctx) = execute_flow_batch(
                &executor,
                input,
                mode,
                selected_row,
                debug_rx,
                debug_mode,
                cancel_rx,
                move |event| {
                    let _ = tx_prog.send(AppEvent::FlowProgress {
                        flow_id: flow_id_prog.clone(),
                        event,
                    });
                    ctx_prog.request_repaint();
                },
            )
            .await;

            let _ = tx.send(AppEvent::FlowRunCompleted {
                flow_id,
                result: Box::new(result),
                runtime_ctx,
            });
            egui_ctx.request_repaint();
        });
    }

    pub fn send_debug_command(&mut self, cmd: FlowDebugCommand) {
        if let Some(ref tx) = self.flow_ws.debug_cmd_tx {
            let _ = tx.try_send(cmd);
        }
        if matches!(cmd, FlowDebugCommand::StopSoft | FlowDebugCommand::StopHard) {
            self.cancel_flow_run();
        }
    }

    /// 1-click helper: extract a JSON path or Header from a node's API response into a Flow variable!
    pub fn quick_add_extraction_to_node(
        &mut self,
        node_id: &str,
        source: ExtractionSource,
        selector: &str,
        suggested_var: &str,
    ) {
        let var_name = sanitize_var_name(suggested_var);
        let is_secret = is_likely_secret_key(&var_name);
        self.flow_ws.push_undo();
        let mut added = false;
        if let Some(ref mut flow) = self.flow_ws.draft {
            if let Some(node) = flow.node_mut(node_id) {
                if let FlowNodeKind::Request(ref mut cfg) = node.kind {
                    if let Some(existing) = cfg
                        .extractions
                        .iter_mut()
                        .find(|e| e.source == source && e.selector == selector)
                    {
                        existing.variable_name = var_name.clone();
                        existing.enabled = true;
                        added = true;
                    } else {
                        cfg.extractions.push(OutputExtraction {
                            id: uuid::Uuid::new_v4().to_string(),
                            source,
                            selector: selector.to_string(),
                            variable_name: var_name.clone(),
                            is_secret,
                            required: true,
                            enabled: true,
                        });
                        added = true;
                    }
                }
            }
            if added && !flow.variables.iter().any(|v| v.key == var_name) {
                let mut v = FlowVariable::new(&var_name, "");
                v.is_secret = is_secret;
                v.description = format!("Extracted from {selector}");
                flow.variables.push(v);
            }
        }
        if added {
            let ids = self.known_request_ids();
            self.flow_ws.revalidate(&ids);
            self.toast(
                format!(
                    "Extracted '{selector}' -> {{{{{var_name}}}}}{}",
                    if is_secret { " (secret)" } else { "" }
                ),
                ToastKind::Success,
            );
        }
    }

    /// 1-click helper: add an equality assertion directly from a response JSON leaf or Header!
    pub fn quick_add_assertion_to_node(&mut self, node_id: &str, assertion: NodeAssertion) {
        let lbl = assertion.label();
        self.flow_ws.push_undo();
        if let Some(ref mut flow) = self.flow_ws.draft {
            if let Some(node) = flow.node_mut(node_id) {
                if let FlowNodeKind::Request(ref mut cfg) = node.kind {
                    cfg.assertions.push(NodeAssertionRule::new(assertion));
                }
            }
        }
        self.toast(format!("Added assertion: {lbl}"), ToastKind::Success);
    }

    pub fn delete_flow_run_record(&mut self, run_id: &str) {
        if let Err(e) = self.db.repo().delete_flow_run(run_id) {
            self.toast(e.user_message(), ToastKind::Error);
            return;
        }
        if self
            .flow_ws
            .current_run
            .as_ref()
            .is_some_and(|r| r.run_id == run_id)
        {
            self.flow_ws.current_run = None;
        }
        if let Some(ref fid) = self.flow_ws.active_flow_id.clone() {
            self.flow_ws.run_history = self.db.repo().list_flow_runs(fid, 50).unwrap_or_default();
        }
        self.toast("Deleted flow report", ToastKind::Success);
    }

    pub fn clear_active_flow_run_history(&mut self) {
        let Some(fid) = self.flow_ws.active_flow_id.clone() else {
            return;
        };
        if let Err(e) = self.db.repo().delete_flow_runs(&fid) {
            self.toast(e.user_message(), ToastKind::Error);
            return;
        }
        self.flow_ws.run_history.clear();
        self.flow_ws.current_run = None;
        self.flow_ws.compare_run_a = None;
        self.flow_ws.compare_run_b = None;
        self.flow_ws.compare_loaded_a = None;
        self.flow_ws.compare_loaded_b = None;
        self.toast("Cleared flow report history", ToastKind::Success);
    }

    pub fn load_compare_reports(&mut self) {
        self.flow_ws.compare_loaded_a = self
            .flow_ws
            .compare_run_a
            .as_deref()
            .and_then(|id| self.db.repo().get_flow_run(id).ok().flatten());
        self.flow_ws.compare_loaded_b = self
            .flow_ws
            .compare_run_b
            .as_deref()
            .and_then(|id| self.db.repo().get_flow_run(id).ok().flatten());
    }

    pub fn open_flow_export_wizard(&mut self, flow_id: &str) {
        self.flow_ws.export_wizard = crate::app::flow_state::FlowExportWizardState {
            open: true,
            flow_id: flow_id.to_string(),
            options: FlowExportOptions::default(),
            status: None,
            error: None,
        };
    }

    pub fn execute_flow_export_wizard(&mut self) {
        let flow_id = self.flow_ws.export_wizard.flow_id.clone();
        let flow = if self.flow_ws.active_flow_id.as_deref() == Some(flow_id.as_str()) {
            self.flow_ws.draft.clone()
        } else {
            self.flow_ws.flows.iter().find(|f| f.id == flow_id).cloned()
        };
        let Some(flow) = flow else {
            self.flow_ws.export_wizard.error = Some("Flow not found.".to_string());
            return;
        };
        let default_name = format!("{}.ruviaflow", sanitize_filename(&flow.name));
        let Some(path) = rfd::FileDialog::new()
            .set_file_name(&default_name)
            .add_filter("Ruvia Flow Package", &["ruviaflow"])
            .save_file()
        else {
            return;
        };
        let env = self.active_environment();
        match crate::core::flow::export_ruviaflow_package(
            &flow,
            &self.collections,
            env,
            &self.flow_ws.export_wizard.options,
        ) {
            Ok(content) => match write_ruviaflow_atomic(&path, &content) {
                Ok(()) => {
                    self.flow_ws.export_wizard.error = None;
                    self.flow_ws.export_wizard.status =
                        Some(format!("Exported native package to {}", path.display()));
                    self.toast(
                        format!("Exported {}.ruviaflow", sanitize_filename(&flow.name)),
                        ToastKind::Success,
                    );
                }
                Err(e) => self.flow_ws.export_wizard.error = Some(e.user_message()),
            },
            Err(e) => self.flow_ws.export_wizard.error = Some(e.user_message()),
        }
    }

    pub fn open_flow_import_wizard(&mut self) {
        self.flow_ws.import_wizard = crate::app::flow_state::FlowImportWizardState {
            open: true,
            file_path: String::new(),
            inspection: None,
            options: FlowImportOptions {
                target_collection_id: self.collections.first().map(|c| c.collection.id.clone()),
                ..Default::default()
            },
            error: None,
        };
    }

    pub fn pick_ruviaflow_file_for_wizard(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Ruvia Flow Package (.ruviaflow)", &["ruviaflow", "json"])
            .pick_file()
        else {
            return;
        };
        let raw = match std::fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) => {
                self.flow_ws.import_wizard.error = Some(format!("Failed to read file: {e}"));
                return;
            }
        };
        self.flow_ws.import_wizard.file_path = path.display().to_string();
        let existing_names: HashSet<String> =
            self.flow_ws.flows.iter().map(|f| f.name.clone()).collect();
        let known_ids = self.known_request_ids();
        match inspect_ruviaflow_package(&raw, &existing_names, &known_ids) {
            Ok(insp) => {
                self.flow_ws.import_wizard.options.override_name =
                    Some(insp.package.flow.name.clone());
                self.flow_ws.import_wizard.inspection = Some(insp);
                self.flow_ws.import_wizard.error = None;
            }
            Err(e) => {
                self.flow_ws.import_wizard.inspection = None;
                self.flow_ws.import_wizard.error = Some(e.user_message());
            }
        }
    }

    pub fn confirm_ruviaflow_import_wizard(&mut self) {
        let Some(insp) = self.flow_ws.import_wizard.inspection.clone() else {
            return;
        };
        let existing_names: HashSet<String> =
            self.flow_ws.flows.iter().map(|f| f.name.clone()).collect();
        let known_ids = self.known_request_ids();
        let mut opts = self.flow_ws.import_wizard.options.clone();

        if opts.target_collection_id.is_none() && !insp.package.dependencies.requests.is_empty() {
            let col = Collection::new(&self.active_workspace_id, "Imported Flow Requests");
            let cid = col.id.clone();
            if self.db.repo().upsert_collection(&col).is_ok() {
                opts.target_collection_id = Some(cid);
            }
        }

        let mat = materialize_ruviaflow_import(
            &insp,
            &self.active_workspace_id,
            &existing_names,
            &known_ids,
            &opts,
        );

        let repo = self.db.repo();
        for req in &mat.new_requests {
            if let Err(e) = repo.upsert_request(req) {
                self.flow_ws.import_wizard.error = Some(e.user_message());
                return;
            }
        }
        if let Err(e) = repo.upsert_flow(&mat.flow) {
            self.flow_ws.import_wizard.error = Some(e.user_message());
            return;
        }

        let name = mat.flow.name.clone();
        let warn_count = mat.warnings.len();
        self.flow_ws.import_wizard.open = false;
        self.flow_ws.import_wizard.inspection = None;
        self.reload_workspace_data();
        self.toast(
            if warn_count > 0 {
                format!(
                    "Imported flow '{name}' ({} request(s), {warn_count} warning(s)) — open from Flows list when ready.",
                    mat.new_requests.len()
                )
            } else {
                format!(
                    "Imported flow '{name}' ({} request(s)) — open from Flows list when ready.",
                    mat.new_requests.len()
                )
            },
            if warn_count > 0 {
                ToastKind::Warning
            } else {
                ToastKind::Success
            },
        );
    }

    pub fn cancel_flow_run(&mut self) {
        if let Some(tx) = self.flow_ws.active_run_cancel_tx.as_ref() {
            let _ = tx.send(true);
            self.toast("Cancelling flow execution...", ToastKind::Warning);
        }
    }

    pub fn clear_flow_run_result(&mut self) {
        if self.flow_ws.is_running {
            return;
        }
        self.flow_ws.current_run = None;
        self.flow_ws.live_node_states.clear();
        self.flow_ws.selected_result_node_id = None;
    }

    pub fn select_historical_flow_run(&mut self, run_id: &str) {
        if let Ok(Some(run)) = self.db.repo().get_flow_run(run_id) {
            self.flow_ws.live_node_states.clear();
            for nr in &run.node_results {
                self.flow_ws
                    .live_node_states
                    .insert(nr.node_id.clone(), nr.status);
            }
            self.flow_ws.selected_result_node_id = run
                .node_results
                .iter()
                .find(|n| n.node_kind == "Request")
                .map(|n| n.node_id.clone());
            self.flow_ws.current_run = Some(run);
            self.flow_ws.bottom_open = true;
        }
    }

    pub fn open_request_from_flow(&mut self, request_id: &str) {
        if let Some(req) = self.find_saved_request(request_id).cloned() {
            self.open_request_in_tab(req);
            self.sidebar_section = SidebarSection::Collections;
        } else {
            self.toast(
                "Referenced request no longer exists in this workspace.",
                ToastKind::Warning,
            );
        }
    }

    pub fn create_and_link_request_for_flow_node(&mut self, node_id: &str) {
        let col_id = match self.collections.first() {
            Some(c) => c.collection.id.clone(),
            None => {
                let col = Collection::new(&self.active_workspace_id, "Flow Requests");
                let cid = col.id.clone();
                if let Err(e) = self.db.repo().upsert_collection(&col) {
                    self.toast(e.user_message(), ToastKind::Error);
                    return;
                }
                cid
            }
        };
        let node_name = self
            .flow_ws
            .draft
            .as_ref()
            .and_then(|f| f.node(node_id))
            .map(|n| n.name.clone())
            .unwrap_or_else(|| "Flow Request".to_string());
        let mut req = ApiRequest::new(&node_name, HttpMethod::Get, "https://example.com");
        req.collection_id = Some(col_id);
        let req_id = req.id.clone();
        if let Err(e) = self.db.repo().upsert_request(&req) {
            self.toast(e.user_message(), ToastKind::Error);
            return;
        }
        self.flow_ws.push_undo();
        if let Some(ref mut flow) = self.flow_ws.draft {
            if let Some(node) = flow.node_mut(node_id) {
                if let crate::core::flow::FlowNodeKind::Request(ref mut cfg) = node.kind {
                    cfg.request_id = Some(req_id.clone());
                    cfg.cached_request_name = req.name.clone();
                }
            }
        }
        self.reload_workspace_data();
        self.toast(
            format!("Created & linked request '{}'", req.name),
            ToastKind::Success,
        );
    }

    pub fn export_flow_to_file(&mut self, flow_id: &str) {
        self.open_flow_export_wizard(flow_id);
    }

    pub fn import_flow_from_file(&mut self) {
        self.open_flow_import_wizard();
    }
}

fn sanitize_var_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('_');
    if trimmed.is_empty() {
        "extracted_var".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Returns `true` only when an existing installation upgraded from an older version (or a
/// legacy saved database without `last_seen_version` yet). Brand-new installs stay quiet.
pub fn should_show_whats_new(
    has_saved_settings: bool,
    last_seen_version: Option<&str>,
    current_version: &str,
) -> bool {
    if !has_saved_settings {
        return false;
    }
    match last_seen_version.map(str::trim).filter(|s| !s.is_empty()) {
        None => true,
        Some(prev) => crate::network::updater::is_newer_version(prev, current_version),
    }
}

fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.trim_matches('_').is_empty() {
        "export".to_string()
    } else {
        cleaned.trim_matches('_').to_string()
    }
}
