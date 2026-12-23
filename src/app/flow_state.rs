use std::collections::{HashMap, HashSet};

use tokio::sync::{mpsc, watch};

use crate::core::flow::{
    DebugPauseSnapshot, EdgePort, Flow, FlowDebugCommand, FlowExportOptions, FlowImportOptions,
    FlowPackageInspection, FlowRunMode, FlowRunResult, FlowRunStatus, FlowRunSummaryRow,
    FlowRuntimeContext, FlowValidationReport, NodeExecutionStatus,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FlowMainTab {
    #[default]
    Builder,
    Variables,
    Tests,
    Settings,
}

impl FlowMainTab {
    pub const ALL: [Self; 4] = [Self::Builder, Self::Variables, Self::Tests, Self::Settings];

    pub fn label(self) -> &'static str {
        match self {
            Self::Builder => "Builder",
            Self::Variables => "Variables",
            Self::Tests => "Tests",
            Self::Settings => "Settings",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FlowInspectorTab {
    #[default]
    General,
    Second,
    Third,
    Fourth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FlowBottomTab {
    #[default]
    RunResult,
    Debugger,
    Console,
    Logs,
    Reports,
}

impl FlowBottomTab {
    pub const ALL: [Self; 5] = [
        Self::RunResult,
        Self::Debugger,
        Self::Console,
        Self::Logs,
        Self::Reports,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::RunResult => "Run Result",
            Self::Debugger => "Debugger",
            Self::Console => "Console",
            Self::Logs => "Logs",
            Self::Reports => "Reports",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FlowResponseDetailTab {
    #[default]
    Response,
    Headers,
    Cookies,
    Tests,
}

impl FlowResponseDetailTab {
    pub const ALL: [Self; 4] = [Self::Response, Self::Headers, Self::Cookies, Self::Tests];

    pub fn label(self) -> &'static str {
        match self {
            Self::Response => "Response",
            Self::Headers => "Headers",
            Self::Cookies => "Cookies",
            Self::Tests => "Tests",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FlowResponseViewMode {
    #[default]
    Pretty,
    Tree,
    Raw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CanvasTool {
    #[default]
    Select,
    Pan,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum FlowSelection {
    #[default]
    Flow,
    Node(String),
    Edge(String),
}

#[derive(Debug, Clone)]
pub struct PendingConnectionDrag {
    pub source_node_id: String,
    pub source_port: EdgePort,
    pub start_screen: egui::Pos2,
}

#[derive(Debug, Clone)]
pub struct PendingFlowRunConfirmation {
    pub flow_id: String,
    pub flow_name: String,
    pub reason: String,
    pub single_node_id: Option<String>,
    pub mode: FlowRunMode,
    pub debug_mode: bool,
}

#[derive(Debug, Clone, Default)]
pub struct FlowExportWizardState {
    pub open: bool,
    pub flow_id: String,
    pub options: FlowExportOptions,
    pub status: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct FlowImportWizardState {
    pub open: bool,
    pub file_path: String,
    pub inspection: Option<FlowPackageInspection>,
    pub options: FlowImportOptions,
    pub error: Option<String>,
}

/// Complete UI & runtime state for the Request Flow Builder workspace (Part 1 + Part 2).
pub struct FlowWorkspaceState {
    pub flows: Vec<Flow>,
    pub latest_statuses: HashMap<String, FlowRunStatus>,
    pub active_flow_id: Option<String>,
    /// Working editable copy of the currently opened flow.
    pub draft: Option<Flow>,
    /// Last persisted snapshot for dirty detection.
    pub saved_snapshot: Option<Flow>,
    pub undo_stack: Vec<Flow>,
    pub redo_stack: Vec<Flow>,

    pub active_tab: FlowMainTab,
    pub selection: FlowSelection,
    pub inspector_tab: FlowInspectorTab,
    pub bottom_tab: FlowBottomTab,
    pub response_detail_tab: FlowResponseDetailTab,
    pub response_view_mode: FlowResponseViewMode,

    // Layout dimensions (resizable & collapsible).
    pub inspector_open: bool,
    pub inspector_width: f32,
    pub bottom_open: bool,
    pub bottom_height: f32,

    // Canvas viewport & interaction state.
    pub canvas_tool: CanvasTool,
    pub pan: egui::Vec2,
    pub zoom: f32,
    pub show_minimap: bool,
    pub request_fit_view: bool,
    pub dragging_node_id: Option<String>,
    pub dragging_node_undo_pushed: bool,
    pub pending_connection: Option<PendingConnectionDrag>,

    // Validation & filters.
    pub validation: FlowValidationReport,
    pub show_validation_details: bool,
    pub var_search: String,
    pub reveal_secrets: bool,
    pub runtime_inputs: HashMap<String, String>,
    pub response_search: String,
    pub wrap_response: bool,
    pub log_filter: String,
    pub request_picker_filter: String,

    // Part 2: Dataset, Iteration, Reports & Compare state.
    pub selected_dataset_row: usize,
    pub new_dataset_col_name: String,
    pub dataset_import_text: String,
    pub dataset_import_open: bool,
    pub report_search: String,
    pub report_status_filter: String,
    pub report_trigger_filter: String,
    pub compare_run_a: Option<String>,
    pub compare_run_b: Option<String>,
    pub compare_loaded_a: Option<FlowRunResult>,
    pub compare_loaded_b: Option<FlowRunResult>,

    // Part 2: Live Debugger state (strictly transient, never persisted).
    pub debug_cmd_tx: Option<mpsc::Sender<FlowDebugCommand>>,
    pub paused_snapshot: Option<DebugPauseSnapshot>,
    pub debug_reveal_secrets: bool,
    pub iteration_progress: Option<(usize, usize, String)>,

    // Part 2: Native `.ruviaflow` Export & Import Wizards.
    pub export_wizard: FlowExportWizardState,
    pub import_wizard: FlowImportWizardState,

    // Execution state.
    pub is_running: bool,
    pub active_run_cancel_tx: Option<watch::Sender<bool>>,
    pub current_run: Option<FlowRunResult>,
    pub live_node_states: HashMap<String, NodeExecutionStatus>,
    pub selected_result_node_id: Option<String>,
    pub last_runtime_context: Option<FlowRuntimeContext>,
    pub run_history: Vec<FlowRunSummaryRow>,
    pub pending_run_confirmation: Option<PendingFlowRunConfirmation>,

    // Quick add helper state for tags / schemas.
    pub new_tag_input: String,
    pub new_schema_name: String,
}

impl Default for FlowWorkspaceState {
    fn default() -> Self {
        Self {
            flows: Vec::new(),
            latest_statuses: HashMap::new(),
            active_flow_id: None,
            draft: None,
            saved_snapshot: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            active_tab: FlowMainTab::Builder,
            selection: FlowSelection::Flow,
            inspector_tab: FlowInspectorTab::General,
            bottom_tab: FlowBottomTab::RunResult,
            response_detail_tab: FlowResponseDetailTab::Response,
            response_view_mode: FlowResponseViewMode::Pretty,
            inspector_open: true,
            inspector_width: 340.0,
            bottom_open: true,
            bottom_height: 255.0,
            canvas_tool: CanvasTool::Select,
            pan: egui::vec2(24.0, 24.0),
            zoom: 1.0,
            show_minimap: true,
            request_fit_view: false,
            dragging_node_id: None,
            dragging_node_undo_pushed: false,
            pending_connection: None,
            validation: FlowValidationReport::default(),
            show_validation_details: false,
            var_search: String::new(),
            reveal_secrets: false,
            runtime_inputs: HashMap::new(),
            response_search: String::new(),
            wrap_response: true,
            log_filter: String::new(),
            request_picker_filter: String::new(),
            selected_dataset_row: 0,
            new_dataset_col_name: String::new(),
            dataset_import_text: String::new(),
            dataset_import_open: false,
            report_search: String::new(),
            report_status_filter: "ALL".to_string(),
            report_trigger_filter: "ALL".to_string(),
            compare_run_a: None,
            compare_run_b: None,
            compare_loaded_a: None,
            compare_loaded_b: None,
            debug_cmd_tx: None,
            paused_snapshot: None,
            debug_reveal_secrets: false,
            iteration_progress: None,
            export_wizard: FlowExportWizardState::default(),
            import_wizard: FlowImportWizardState::default(),
            is_running: false,
            active_run_cancel_tx: None,
            current_run: None,
            live_node_states: HashMap::new(),
            selected_result_node_id: None,
            last_runtime_context: None,
            run_history: Vec::new(),
            pending_run_confirmation: None,
            new_tag_input: String::new(),
            new_schema_name: String::new(),
        }
    }
}

impl FlowWorkspaceState {
    pub fn is_dirty(&self) -> bool {
        match (&self.draft, &self.saved_snapshot) {
            (Some(d), Some(s)) => d != s,
            (Some(_), None) => true,
            _ => false,
        }
    }

    pub fn push_undo(&mut self) {
        if let Some(ref current) = self.draft {
            self.undo_stack.push(current.clone());
            if self.undo_stack.len() > 50 {
                self.undo_stack.remove(0);
            }
            self.redo_stack.clear();
        }
    }

    pub fn undo(&mut self) -> bool {
        if let Some(prev) = self.undo_stack.pop() {
            if let Some(curr) = self.draft.replace(prev) {
                self.redo_stack.push(curr);
            }
            return true;
        }
        false
    }

    pub fn redo(&mut self) -> bool {
        if let Some(next) = self.redo_stack.pop() {
            if let Some(curr) = self.draft.replace(next) {
                self.undo_stack.push(curr);
            }
            return true;
        }
        false
    }

    pub fn revalidate(&mut self, known_request_ids: &HashSet<String>) {
        if let Some(ref flow) = self.draft {
            self.validation = crate::core::flow::validate_flow(flow, known_request_ids);
        } else {
            self.validation = FlowValidationReport::default();
        }
    }

    pub fn selected_node_id(&self) -> Option<&str> {
        match &self.selection {
            FlowSelection::Node(id) => Some(id.as_str()),
            _ => None,
        }
    }

    pub fn selected_edge_id(&self) -> Option<&str> {
        match &self.selection {
            FlowSelection::Edge(id) => Some(id.as_str()),
            _ => None,
        }
    }
}
