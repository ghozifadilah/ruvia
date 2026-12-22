use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::core::environment::Variable;
use crate::core::request::{ApiRequest, AuthConfig, KeyValuePair};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Workspace {
    pub fn new(name: impl Into<String>) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4().to_string(),
            name: name.into(),
            description: String::new(),
            created_at: now,
            updated_at: now,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Collection {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub variables: Vec<Variable>,
    #[serde(default)]
    pub default_auth: Option<AuthConfig>,
    #[serde(default)]
    pub default_headers: Vec<KeyValuePair>,
    #[serde(default)]
    pub sort_order: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Collection {
    pub fn new(workspace_id: impl Into<String>, name: impl Into<String>) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4().to_string(),
            workspace_id: workspace_id.into(),
            name: name.into(),
            description: String::new(),
            variables: Vec::new(),
            default_auth: None,
            default_headers: Vec::new(),
            sort_order: 0,
            created_at: now,
            updated_at: now,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    pub id: String,
    pub collection_id: String,
    #[serde(default)]
    pub parent_folder_id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub sort_order: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Folder {
    pub fn new(
        collection_id: impl Into<String>,
        parent_folder_id: Option<String>,
        name: impl Into<String>,
    ) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4().to_string(),
            collection_id: collection_id.into(),
            parent_folder_id,
            name: name.into(),
            description: String::new(),
            sort_order: 0,
            created_at: now,
            updated_at: now,
        }
    }
}

/// Complete collection bundle with folders and requests (used for import/export and runner).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectionTree {
    pub collection: Collection,
    pub folders: Vec<Folder>,
    pub requests: Vec<ApiRequest>,
}

impl CollectionTree {
    pub fn child_folders(&self, parent_id: Option<&str>) -> Vec<&Folder> {
        let mut items: Vec<&Folder> = self
            .folders
            .iter()
            .filter(|f| f.parent_folder_id.as_deref() == parent_id)
            .collect();
        items.sort_by_key(|f| (f.sort_order, f.name.as_str()));
        items
    }

    pub fn requests_in_folder(&self, folder_id: Option<&str>) -> Vec<&ApiRequest> {
        let mut items: Vec<&ApiRequest> = self
            .requests
            .iter()
            .filter(|r| r.folder_id.as_deref() == folder_id)
            .collect();
        items.sort_by_key(|r| (r.sort_order, r.name.as_str()));
        items
    }

    /// Collect all requests within a folder (and all nested subfolders) in display order.
    pub fn collect_requests_recursive(&self, folder_id: Option<&str>) -> Vec<ApiRequest> {
        let mut out = Vec::new();
        for req in self.requests_in_folder(folder_id) {
            out.push(req.clone());
        }
        for folder in self.child_folders(folder_id) {
            out.extend(self.collect_requests_recursive(Some(&folder.id)));
        }
        out
    }

    /// Returns true if `candidate_id` is a strict descendant of `ancestor_id`.
    pub fn is_descendant_folder(&self, ancestor_id: &str, candidate_id: &str) -> bool {
        let mut current = Some(candidate_id);
        let mut guard = 0usize;
        while let Some(cid) = current {
            guard += 1;
            if guard > self.folders.len() + 2 {
                return false;
            }
            let Some(folder) = self.folders.iter().find(|f| f.id == cid) else {
                return false;
            };
            match folder.parent_folder_id.as_deref() {
                Some(pid) if pid == ancestor_id => return true,
                Some(pid) => current = Some(pid),
                None => return false,
            }
        }
        false
    }
}

/// Item currently being dragged or moved in the workspace sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoveItem {
    Request {
        request_id: String,
        source_collection_id: String,
    },
    Folder {
        folder_id: String,
        source_collection_id: String,
    },
    Collection {
        collection_id: String,
    },
}

/// Drop target descriptor for drag-and-drop and keyboard-accessible moves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropTarget {
    CollectionRoot {
        collection_id: String,
    },
    BeforeCollection {
        target_collection_id: String,
    },
    AfterCollection {
        target_collection_id: String,
    },
    FolderInside {
        collection_id: String,
        folder_id: String,
    },
    BeforeRequest {
        collection_id: String,
        folder_id: Option<String>,
        target_request_id: String,
    },
    AfterRequest {
        collection_id: String,
        folder_id: Option<String>,
        target_request_id: String,
    },
    BeforeFolder {
        collection_id: String,
        parent_folder_id: Option<String>,
        target_folder_id: String,
    },
    AfterFolder {
        collection_id: String,
        parent_folder_id: Option<String>,
        target_folder_id: String,
    },
}

impl DropTarget {
    pub fn collection_id(&self) -> &str {
        match self {
            Self::CollectionRoot { collection_id }
            | Self::FolderInside { collection_id, .. }
            | Self::BeforeRequest { collection_id, .. }
            | Self::AfterRequest { collection_id, .. }
            | Self::BeforeFolder { collection_id, .. }
            | Self::AfterFolder { collection_id, .. } => collection_id.as_str(),
            Self::BeforeCollection {
                target_collection_id,
            }
            | Self::AfterCollection {
                target_collection_id,
            } => target_collection_id.as_str(),
        }
    }

    pub fn destination_folder_id(&self) -> Option<&str> {
        match self {
            Self::CollectionRoot { .. }
            | Self::BeforeCollection { .. }
            | Self::AfterCollection { .. } => None,
            Self::FolderInside { folder_id, .. } => Some(folder_id.as_str()),
            Self::BeforeRequest { folder_id, .. } | Self::AfterRequest { folder_id, .. } => {
                folder_id.as_deref()
            }
            Self::BeforeFolder {
                parent_folder_id, ..
            }
            | Self::AfterFolder {
                parent_folder_id, ..
            } => parent_folder_id.as_deref(),
        }
    }
}

/// Validate a move operation inside the current workspace collection trees.
/// Prevents moving a folder into itself or any of its descendants, nesting collections,
/// cross-workspace targets, and no-op self-relative moves.
pub fn validate_move(
    trees: &[CollectionTree],
    item: &MoveItem,
    target: &DropTarget,
) -> Result<(), String> {
    let target_col_id = target.collection_id();
    let target_tree = trees
        .iter()
        .find(|t| t.collection.id == target_col_id)
        .ok_or_else(|| "Target collection not found in current workspace.".to_string())?;

    if let Some(dest_fid) = target.destination_folder_id() {
        if !target_tree.folders.iter().any(|f| f.id == dest_fid) {
            return Err("Target folder does not belong to target collection.".to_string());
        }
    }

    match item {
        MoveItem::Collection { collection_id } => {
            if !trees.iter().any(|t| t.collection.id == *collection_id) {
                return Err("Source collection not found in current workspace.".to_string());
            }
            match target {
                DropTarget::BeforeCollection {
                    target_collection_id,
                }
                | DropTarget::AfterCollection {
                    target_collection_id,
                } => {
                    if target_collection_id == collection_id {
                        return Err("Cannot reorder a collection relative to itself.".to_string());
                    }
                    Ok(())
                }
                _ => Err(
                    "Collections cannot be nested inside another collection or folder.".to_string(),
                ),
            }
        }
        MoveItem::Request {
            request_id,
            source_collection_id,
        } => {
            if matches!(
                target,
                DropTarget::BeforeCollection { .. } | DropTarget::AfterCollection { .. }
            ) {
                return Err(
                    "Drop the request inside a collection or folder, not between collections."
                        .to_string(),
                );
            }
            if !trees
                .iter()
                .any(|t| t.collection.id == *source_collection_id)
            {
                return Err("Source collection not found in current workspace.".to_string());
            }
            if matches!(
                target,
                DropTarget::BeforeRequest { target_request_id, .. }
                | DropTarget::AfterRequest { target_request_id, .. }
                if target_request_id == request_id
            ) {
                return Err("Cannot drop a request relative to itself.".to_string());
            }
            Ok(())
        }
        MoveItem::Folder {
            folder_id,
            source_collection_id,
        } => {
            if matches!(
                target,
                DropTarget::BeforeCollection { .. } | DropTarget::AfterCollection { .. }
            ) {
                return Err(
                    "Drop the folder inside a collection or folder, not between collections."
                        .to_string(),
                );
            }
            let source_tree = trees
                .iter()
                .find(|t| t.collection.id == *source_collection_id)
                .ok_or_else(|| "Source collection not found in current workspace.".to_string())?;

            if matches!(
                target,
                DropTarget::BeforeFolder { target_folder_id, .. }
                | DropTarget::AfterFolder { target_folder_id, .. }
                if target_folder_id == folder_id
            ) {
                return Err("Cannot drop a folder relative to itself.".to_string());
            }

            if let Some(dest_fid) = target.destination_folder_id() {
                if dest_fid == folder_id {
                    return Err("Cannot move a folder into itself.".to_string());
                }
                if source_tree.is_descendant_folder(folder_id, dest_fid) {
                    return Err("Cannot move a folder into one of its descendants.".to_string());
                }
            }
            Ok(())
        }
    }
}
