use crate::core::collection::CollectionTree;
use crate::core::flow::{FlowExecutionEvent, FlowRunResult, FlowRuntimeContext};
use crate::core::import_export::ImportBundle;
use crate::core::response::ApiResponse;
use crate::core::testing::{CollectionRunItemResult, CollectionRunSummary};
use crate::errors::AppError;
use crate::network::updater::{UpdateCheckResult, VerifiedUpdate};

/// Events delivered from background Tokio tasks back to the UI thread.
pub enum AppEvent {
    RequestCompleted {
        tab_id: String,
        result: Result<ApiResponse, AppError>,
    },
    ImportPreviewReady {
        result: Result<ImportBundle, AppError>,
    },
    RunnerItemCompleted {
        item: CollectionRunItemResult,
    },
    RunnerFinished {
        summary: CollectionRunSummary,
    },
    RunnerProgress {
        completed: usize,
        total: usize,
    },
    FlowProgress {
        flow_id: String,
        event: FlowExecutionEvent,
    },
    FlowRunCompleted {
        flow_id: String,
        result: Box<FlowRunResult>,
        runtime_ctx: FlowRuntimeContext,
    },
    UpdateCheckCompleted {
        result: Result<UpdateCheckResult, AppError>,
    },
    UpdateDownloadProgress {
        version: String,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
    },
    UpdateDownloadCompleted {
        result: Result<VerifiedUpdate, AppError>,
    },
}

/// Scope for exporting data from the workspace.
#[derive(Debug, Clone)]
pub enum ExportScope {
    Workspace,
    Collection(Box<CollectionTree>),
    ActiveRequest,
    Environment(String),
}
