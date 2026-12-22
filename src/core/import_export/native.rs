use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::config::NATIVE_BACKUP_SCHEMA_VERSION;
use crate::core::collection::CollectionTree;
use crate::core::environment::Environment;
use crate::core::import_export::{ImportBundle, ImportFormat, ImportOptions};
use crate::errors::AppError;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeBackup {
    pub format: String,
    pub schema_version: u32,
    pub exported_at: DateTime<Utc>,
    pub collections: Vec<CollectionTree>,
    pub environments: Vec<Environment>,
}

pub fn export_native_backup(
    collections: &[CollectionTree],
    environments: &[Environment],
) -> Result<String, AppError> {
    let backup = NativeBackup {
        format: "ruvia_backup".to_string(),
        schema_version: NATIVE_BACKUP_SCHEMA_VERSION,
        exported_at: Utc::now(),
        collections: collections.to_vec(),
        environments: environments.to_vec(),
    };
    Ok(serde_json::to_string_pretty(&backup)?)
}

/// Import a native backup, regenerating IDs so importing never collides with or overwrites existing rows.
pub fn import_native_backup(
    content: &str,
    options: &ImportOptions,
) -> Result<ImportBundle, AppError> {
    let backup: NativeBackup = serde_json::from_str(content.trim_start_matches('\u{feff}'))
        .map_err(|e| AppError::CorruptImport(format!("invalid native backup JSON: {e}")))?;
    if backup.format != "ruvia_backup" && backup.format != "rustapi_studio_backup" {
        return Err(AppError::CorruptImport(
            "missing 'ruvia_backup' format marker".to_string(),
        ));
    }

    let mut collections = Vec::with_capacity(backup.collections.len());
    for mut tree in backup.collections {
        let new_col_id = Uuid::new_v4().to_string();
        tree.collection.id = new_col_id.clone();
        tree.collection.workspace_id = options.target_workspace_id.clone();
        if let Some(ref ov) = options.collection_name_override {
            if !ov.trim().is_empty() && collections.is_empty() {
                tree.collection.name = ov.trim().to_string();
            }
        }

        let mut folder_id_map = HashMap::new();
        for f in &tree.folders {
            folder_id_map.insert(f.id.clone(), Uuid::new_v4().to_string());
        }
        for f in &mut tree.folders {
            f.id = folder_id_map
                .get(&f.id)
                .cloned()
                .unwrap_or_else(|| Uuid::new_v4().to_string());
            f.collection_id = new_col_id.clone();
            f.parent_folder_id = f
                .parent_folder_id
                .as_ref()
                .and_then(|old| folder_id_map.get(old).cloned());
        }
        for r in &mut tree.requests {
            r.id = Uuid::new_v4().to_string();
            r.collection_id = Some(new_col_id.clone());
            r.folder_id = r
                .folder_id
                .as_ref()
                .and_then(|old| folder_id_map.get(old).cloned());
        }
        collections.push(tree);
    }

    let mut environments = Vec::with_capacity(backup.environments.len());
    for mut env in backup.environments {
        env.id = Uuid::new_v4().to_string();
        env.workspace_id = options.target_workspace_id.clone();
        for v in &mut env.variables {
            v.id = Uuid::new_v4().to_string();
        }
        environments.push(env);
    }

    let req_total: usize = collections.iter().map(|c| c.requests.len()).sum();
    let summary = format!(
        "{} collection(s), {} request(s), {} environment(s) from backup v{}",
        collections.len(),
        req_total,
        environments.len(),
        backup.schema_version
    );

    Ok(ImportBundle {
        collections,
        environments,
        warnings: Vec::new(),
        detected_format: ImportFormat::NativeBackup,
        source_summary: summary,
    })
}
