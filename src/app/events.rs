use crate::core::collection::CollectionTree;
use crate::core::import_export::ImportBundle;
use crate::core::response::ApiResponse;
use crate::core::testing::{CollectionRunItemResult, CollectionRunSummary};
use crate::errors::AppError;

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
}

/// Scope for exporting data from the workspace.
#[derive(Debug, Clone)]
pub enum ExportScope {
    Workspace,
    Collection(Box<CollectionTree>),
    ActiveRequest,
    Environment(String),
}
