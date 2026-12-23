use std::time::Instant;

use tokio::sync::oneshot;
use uuid::Uuid;

use crate::core::collection::MoveItem;
use crate::core::import_export::{ExportFormat, ImportBundle};
use crate::core::request::{ApiRequest, HttpMethod, KeyValuePair, MultipartField, RequestBody};
use crate::core::response::ApiResponse;
use crate::core::testing::CollectionRunSummary;
use crate::errors::AppError;
use crate::network::updater::{UpdateCheckResult, VerifiedUpdate};

#[derive(Debug, Clone, Default)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    Checked(UpdateCheckResult),
    Downloading {
        version: String,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
    },
    ReadyToInstall {
        update: VerifiedUpdate,
        release_url: String,
    },
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SidebarSection {
    #[default]
    Collections,
    Flows,
    Environments,
    History,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RequestSubTab {
    #[default]
    Params,
    Auth,
    Headers,
    Body,
    Tests,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResponseSubTab {
    #[default]
    Pretty,
    Tree,
    Raw,
    Preview,
    Headers,
    Cookies,
    Tests,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Success,
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub message: String,
    pub kind: ToastKind,
    pub created_at: Instant,
    pub undoable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyKind {
    None,
    Json,
    Text,
    Xml,
    Html,
    FormUrlEncoded,
    Multipart,
    BinaryFile,
}

impl BodyKind {
    pub const ALL: [Self; 8] = [
        Self::None,
        Self::Json,
        Self::Text,
        Self::Xml,
        Self::Html,
        Self::FormUrlEncoded,
        Self::Multipart,
        Self::BinaryFile,
    ];

    pub fn from_body(body: &RequestBody) -> Self {
        match body {
            RequestBody::None => Self::None,
            RequestBody::Json(_) => Self::Json,
            RequestBody::Text(_) => Self::Text,
            RequestBody::Xml(_) => Self::Xml,
            RequestBody::Html(_) => Self::Html,
            RequestBody::FormUrlEncoded(_) => Self::FormUrlEncoded,
            RequestBody::Multipart(_) => Self::Multipart,
            RequestBody::BinaryFile { .. } => Self::BinaryFile,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Json => "JSON",
            Self::Text => "Text",
            Self::Xml => "XML",
            Self::Html => "HTML",
            Self::FormUrlEncoded => "Form",
            Self::Multipart => "Multipart",
            Self::BinaryFile => "Binary",
        }
    }
}

/// Per-tab cache preserving draft content for every body type while switching tabs.
#[derive(Debug, Clone, Default)]
pub struct BodyDraftCache {
    pub json: String,
    pub text: String,
    pub xml: String,
    pub html: String,
    pub form_urlencoded: Vec<KeyValuePair>,
    pub multipart: Vec<MultipartField>,
    pub binary_path: String,
    pub binary_content_type: Option<String>,
}

impl BodyDraftCache {
    pub fn store(&mut self, body: &RequestBody) {
        match body {
            RequestBody::None => {}
            RequestBody::Json(s) => self.json = s.clone(),
            RequestBody::Text(s) => self.text = s.clone(),
            RequestBody::Xml(s) => self.xml = s.clone(),
            RequestBody::Html(s) => self.html = s.clone(),
            RequestBody::FormUrlEncoded(items) => self.form_urlencoded = items.clone(),
            RequestBody::Multipart(fields) => self.multipart = fields.clone(),
            RequestBody::BinaryFile { path, content_type } => {
                self.binary_path = path.clone();
                self.binary_content_type = content_type.clone();
            }
        }
    }

    pub fn restore(&self, kind: BodyKind) -> RequestBody {
        match kind {
            BodyKind::None => RequestBody::None,
            BodyKind::Json => RequestBody::Json(self.json.clone()),
            BodyKind::Text => RequestBody::Text(self.text.clone()),
            BodyKind::Xml => RequestBody::Xml(self.xml.clone()),
            BodyKind::Html => RequestBody::Html(self.html.clone()),
            BodyKind::FormUrlEncoded => RequestBody::FormUrlEncoded(self.form_urlencoded.clone()),
            BodyKind::Multipart => RequestBody::Multipart(self.multipart.clone()),
            BodyKind::BinaryFile => RequestBody::BinaryFile {
                path: self.binary_path.clone(),
                content_type: self.binary_content_type.clone(),
            },
        }
    }

    pub fn switch_body(&mut self, body: &mut RequestBody, target: BodyKind) {
        self.store(body);
        *body = self.restore(target);
    }

    pub fn has_content(&self, kind: BodyKind) -> bool {
        match kind {
            BodyKind::None => false,
            BodyKind::Json => !self.json.is_empty(),
            BodyKind::Text => !self.text.is_empty(),
            BodyKind::Xml => !self.xml.is_empty(),
            BodyKind::Html => !self.html.is_empty(),
            BodyKind::FormUrlEncoded => !self.form_urlencoded.is_empty(),
            BodyKind::Multipart => !self.multipart.is_empty(),
            BodyKind::BinaryFile => !self.binary_path.is_empty(),
        }
    }
}

pub struct RequestTab {
    pub tab_id: String,
    pub request: ApiRequest,
    pub saved_snapshot: ApiRequest,
    pub body_drafts: BodyDraftCache,
    pub response: Option<ApiResponse>,
    pub last_error: Option<AppError>,
    pub is_loading: bool,
    pub started_at: Option<Instant>,
    pub cancel_tx: Option<oneshot::Sender<()>>,
    pub active_sub_tab: RequestSubTab,
    pub response_sub_tab: ResponseSubTab,
    pub response_search: String,
    pub wrap_response: bool,
    pub header_bulk_mode: bool,
    pub header_bulk_text: String,
    pub show_effective_headers: bool,
    pub show_auth_secret: bool,
    pub cached_pretty_json: Option<String>,
    pub cached_response_url: String,
    pub show_error_details: bool,
    /// Tab pin state inside the request tab bar (protects from bulk close).
    /// Distinct from sidebar request pinning (`request.is_pinned`).
    pub is_pinned: bool,
}

impl RequestTab {
    pub fn new(request: ApiRequest) -> Self {
        let saved_snapshot = request.clone();
        let mut body_drafts = BodyDraftCache::default();
        body_drafts.store(&request.body);
        Self {
            tab_id: Uuid::new_v4().to_string(),
            request,
            saved_snapshot,
            body_drafts,
            response: None,
            last_error: None,
            is_loading: false,
            started_at: None,
            cancel_tx: None,
            active_sub_tab: RequestSubTab::Params,
            response_sub_tab: ResponseSubTab::Pretty,
            response_search: String::new(),
            wrap_response: true,
            header_bulk_mode: false,
            header_bulk_text: String::new(),
            show_effective_headers: false,
            show_auth_secret: false,
            cached_pretty_json: None,
            cached_response_url: String::new(),
            show_error_details: false,
            is_pinned: false,
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.request != self.saved_snapshot
    }

    pub fn mark_saved(&mut self) {
        self.saved_snapshot = self.request.clone();
    }

    pub fn display_title(&self) -> String {
        let name = self.request.name.trim();
        if name.is_empty() {
            "Untitled".to_string()
        } else {
            name.to_string()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImportTab {
    #[default]
    File,
    Paste,
}

#[derive(Default)]
pub struct ImportModalState {
    pub open: bool,
    pub active_tab: ImportTab,
    pub file_path: String,
    pub pasted_content: String,
    pub group_har_by_host: bool,
    pub collection_name_override: String,
    pub target_workspace_id: String,
    pub is_parsing: bool,
    pub preview: Option<ImportBundle>,
    pub error: Option<String>,
    pub completion_message: Option<String>,
}

impl ImportModalState {
    pub fn reset(&mut self, workspace_id: &str) {
        *self = Self {
            open: true,
            active_tab: ImportTab::File,
            group_har_by_host: true,
            target_workspace_id: workspace_id.to_string(),
            ..Default::default()
        };
    }
}

pub struct ExportModalState {
    pub open: bool,
    pub format: ExportFormat,
    pub scope_collection_id: Option<String>,
    pub scope_env_id: Option<String>,
    pub scope_kind: ExportScopeKind,
    pub redact_secrets: bool,
    pub detected_secret_count: usize,
    pub status_message: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExportScopeKind {
    #[default]
    Workspace,
    Collection,
    ActiveRequest,
    Environment,
}

impl Default for ExportModalState {
    fn default() -> Self {
        Self {
            open: false,
            format: ExportFormat::PostmanCollectionV21,
            scope_collection_id: None,
            scope_env_id: None,
            scope_kind: ExportScopeKind::Workspace,
            redact_secrets: true,
            detected_secret_count: 0,
            status_message: None,
            error: None,
        }
    }
}

#[derive(Default)]
pub struct EnvironmentModalState {
    pub open: bool,
    pub selected_env_id: Option<String>,
    pub editing_globals: bool,
    pub new_env_name: String,
    pub reveal_secrets: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    General,
    Network,
    History,
    Integrations,
    Shortcuts,
    Privacy,
    About,
}

/// Active sidebar drag-and-drop operation.
#[derive(Debug, Clone)]
pub struct SidebarDragState {
    pub item: MoveItem,
    pub label: String,
    pub item_count: Option<usize>,
    pub method: Option<HttpMethod>,
    pub start_pos: egui::Pos2,
    pub active: bool,
    /// `(folder_id, hover_started_at)` used for auto-expanding collapsed folders after delay.
    pub hover_expand: Option<(String, Instant)>,
}

/// Reversible move/reorder operations for inline Undo support.
#[derive(Debug, Clone)]
pub enum UndoAction {
    MoveRequest {
        request_id: String,
        prev_collection_id: String,
        prev_folder_id: Option<String>,
        prev_index: usize,
        description: String,
    },
    MoveFolder {
        folder_id: String,
        prev_collection_id: String,
        prev_parent_folder_id: Option<String>,
        prev_index: usize,
        description: String,
    },
    ReorderCollection {
        workspace_id: String,
        collection_id: String,
        prev_index: usize,
        description: String,
    },
    MoveCollectionToWorkspace {
        collection_id: String,
        prev_workspace_id: String,
        prev_index: usize,
        description: String,
    },
}

/// Explicit modal for moving a collection to another workspace.
#[derive(Debug, Clone)]
pub struct MoveCollectionDialogState {
    pub collection_id: String,
    pub collection_name: String,
    pub target_workspace_id: String,
}

/// Keyboard-accessible "Move to..." dialog state for requests and folders.
#[derive(Debug, Clone)]
pub struct MoveDialogState {
    pub item: MoveItem,
    pub item_name: String,
    pub target_collection_id: String,
    pub target_folder_id: Option<String>,
    pub insert_at_top: bool,
}

/// Consolidated confirmation flow for closing one or more tabs containing unsaved changes.
#[derive(Debug, Clone)]
pub struct PendingTabClose {
    pub tab_ids: Vec<String>,
    pub dirty_titles: Vec<String>,
    pub action_label: String,
}

#[derive(Default)]
pub struct SettingsModalState {
    pub open: bool,
    pub active_tab: SettingsTab,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteMode {
    Commands,
    QuickOpen,
}

pub struct CommandPaletteState {
    pub open: bool,
    pub mode: PaletteMode,
    pub query: String,
    pub just_opened: bool,
    pub selected_index: usize,
}

impl Default for CommandPaletteState {
    fn default() -> Self {
        Self {
            open: false,
            mode: PaletteMode::Commands,
            query: String::new(),
            just_opened: false,
            selected_index: 0,
        }
    }
}

pub struct RunnerModalState {
    pub open: bool,
    pub target_name: String,
    pub requests: Vec<ApiRequest>,
    pub collection_id: Option<String>,
    pub delay_ms: u64,
    pub is_running: bool,
    pub cancel_tx: Option<oneshot::Sender<()>>,
    pub summary: Option<CollectionRunSummary>,
}

impl Default for RunnerModalState {
    fn default() -> Self {
        Self {
            open: false,
            target_name: String::new(),
            requests: Vec::new(),
            collection_id: None,
            delay_ms: 100,
            is_running: false,
            cancel_tx: None,
            summary: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SnippetLang {
    #[default]
    Curl,
    Rust,
    JavaScript,
    Python,
}

#[derive(Default)]
pub struct CodeSnippetModalState {
    pub open: bool,
    pub lang: SnippetLang,
}

#[derive(Debug, Clone)]
pub enum ConfirmDeleteTarget {
    Collection { id: String, name: String },
    Folder { id: String, name: String },
    Request { id: String, name: String },
    Environment { id: String, name: String },
    Flow { id: String, name: String },
    ClearHistory,
}

#[derive(Debug, Clone)]
pub enum RenameTarget {
    Workspace { id: String, name: String },
    Collection { id: String, name: String },
    Folder { id: String, name: String },
    Request { id: String, name: String },
    Flow { id: String, name: String },
}

#[derive(Debug, Clone)]
pub enum CreateDialog {
    Workspace {
        name: String,
    },
    Collection {
        name: String,
    },
    Folder {
        collection_id: String,
        parent_folder_id: Option<String>,
        name: String,
    },
    Flow {
        name: String,
    },
    SaveRequestAs {
        collection_id: Option<String>,
        folder_id: Option<String>,
        name: String,
    },
}
