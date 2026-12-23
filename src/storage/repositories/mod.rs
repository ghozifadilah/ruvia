use std::sync::{Arc, Mutex, MutexGuard};

use chrono::{DateTime, Duration, Utc};
use rusqlite::{params, Connection, OptionalExtension};

use crate::core::collection::{Collection, CollectionTree, Folder, Workspace};
use crate::core::environment::{Environment, Variable};
use crate::core::flow::{
    Flow, FlowAssertionRule, FlowDataset, FlowEdge, FlowExecutionSettings, FlowIterationSettings,
    FlowLifecycleStep, FlowNode, FlowRunResult, FlowRunStatus, FlowRunSummaryRow,
    FlowSchemaDefinition, FlowTriggerType, FlowVariable,
};
use crate::core::import_export::ImportBundle;
use crate::core::request::{
    ApiRequest, AuthConfig, HttpMethod, KeyValuePair, RequestBody, RequestSettings,
};
use crate::core::testing::AssertionRule;
use crate::errors::AppError;
use crate::history::HistoryEntry;
use crate::mcp::McpActivityEntry;
use crate::security::SecretStore;
use crate::settings::AppSettings;

const SETTINGS_KEY: &str = "app_settings";

/// Thread-safe SQLite repository facade handling typed domain CRUD and secret encryption.
#[derive(Clone)]
pub struct Repository {
    conn: Arc<Mutex<Connection>>,
    secrets: SecretStore,
}

impl Repository {
    pub fn new(conn: Arc<Mutex<Connection>>, secrets: SecretStore) -> Self {
        Self { conn, secrets }
    }

    fn lock(&self) -> Result<MutexGuard<'_, Connection>, AppError> {
        self.conn
            .lock()
            .map_err(|_| AppError::Database("database mutex poisoned".to_string()))
    }

    fn parse_dt(raw: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(raw)
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(|_| Utc::now())
    }

    fn encrypt_vars(&self, vars: &[Variable]) -> Result<Vec<Variable>, AppError> {
        let mut out = Vec::with_capacity(vars.len());
        for v in vars {
            let mut copy = v.clone();
            if copy.is_secret {
                copy.initial_value = self.secrets.encrypt(&copy.initial_value)?;
                copy.current_value = self.secrets.encrypt(&copy.current_value)?;
            }
            out.push(copy);
        }
        Ok(out)
    }

    fn decrypt_vars(&self, vars: Vec<Variable>) -> Result<Vec<Variable>, AppError> {
        let mut out = Vec::with_capacity(vars.len());
        for mut v in vars {
            if v.is_secret {
                v.initial_value = self.secrets.decrypt(&v.initial_value)?;
                v.current_value = self.secrets.decrypt(&v.current_value)?;
            }
            out.push(v);
        }
        Ok(out)
    }

    // -------------------------------------------------------------------------
    // Settings
    // -------------------------------------------------------------------------

    pub fn has_saved_settings(&self) -> Result<bool, AppError> {
        let conn = self.lock()?;
        let exists: i64 = conn.query_row(
            "SELECT COUNT(1) FROM settings WHERE key = ?1",
            params![SETTINGS_KEY],
            |r| r.get(0),
        )?;
        Ok(exists > 0)
    }

    pub fn load_settings(&self) -> Result<AppSettings, AppError> {
        let conn = self.lock()?;
        let raw: Option<String> = conn
            .query_row(
                "SELECT value_json FROM settings WHERE key = ?1",
                params![SETTINGS_KEY],
                |r| r.get(0),
            )
            .optional()?;
        match raw {
            Some(json) => Ok(serde_json::from_str(&json).unwrap_or_default()),
            None => Ok(AppSettings::default()),
        }
    }

    pub fn save_settings(&self, settings: &AppSettings) -> Result<(), AppError> {
        let json = serde_json::to_string(settings)?;
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO settings (key, value_json) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json",
            params![SETTINGS_KEY, json],
        )?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Workspaces
    // -------------------------------------------------------------------------

    pub fn list_workspaces(&self) -> Result<Vec<Workspace>, AppError> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, name, description, created_at, updated_at FROM workspaces ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Workspace {
                id: r.get(0)?,
                name: r.get(1)?,
                description: r.get(2)?,
                created_at: Self::parse_dt(&r.get::<_, String>(3)?),
                updated_at: Self::parse_dt(&r.get::<_, String>(4)?),
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn create_workspace(&self, ws: &Workspace) -> Result<(), AppError> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO workspaces (id, name, description, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                ws.id,
                ws.name,
                ws.description,
                ws.created_at.to_rfc3339(),
                ws.updated_at.to_rfc3339()
            ],
        )?;
        Ok(())
    }

    pub fn update_workspace(&self, ws: &Workspace) -> Result<(), AppError> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE workspaces SET name = ?2, description = ?3, updated_at = ?4 WHERE id = ?1",
            params![ws.id, ws.name, ws.description, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn delete_workspace(&self, id: &str) -> Result<(), AppError> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM workspaces WHERE id = ?1", params![id])?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Collections
    // -------------------------------------------------------------------------

    pub fn list_collections(&self, workspace_id: &str) -> Result<Vec<Collection>, AppError> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, workspace_id, name, description, variables_json, default_auth_json, default_headers_json, sort_order, created_at, updated_at
             FROM collections WHERE workspace_id = ?1 ORDER BY sort_order ASC, name ASC",
        )?;
        let rows = stmt.query_map(params![workspace_id], |r| {
            let vars_json: String = r.get(4)?;
            let auth_json: Option<String> = r.get(5)?;
            let headers_json: String = r.get(6)?;
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                vars_json,
                auth_json,
                headers_json,
                r.get::<_, i32>(7)?,
                r.get::<_, String>(8)?,
                r.get::<_, String>(9)?,
            ))
        })?;

        let mut out = Vec::new();
        for item in rows {
            let (
                id,
                ws_id,
                name,
                description,
                vars_json,
                auth_json,
                headers_json,
                sort_order,
                c_at,
                u_at,
            ) = item?;
            let vars: Vec<Variable> = serde_json::from_str(&vars_json).unwrap_or_default();
            let vars = self.decrypt_vars(vars)?;
            let default_auth: Option<AuthConfig> =
                auth_json.and_then(|s| serde_json::from_str(&s).ok());
            let default_headers: Vec<KeyValuePair> =
                serde_json::from_str(&headers_json).unwrap_or_default();
            out.push(Collection {
                id,
                workspace_id: ws_id,
                name,
                description,
                variables: vars,
                default_auth,
                default_headers,
                sort_order,
                created_at: Self::parse_dt(&c_at),
                updated_at: Self::parse_dt(&u_at),
            });
        }
        Ok(out)
    }

    pub fn upsert_collection(&self, col: &Collection) -> Result<(), AppError> {
        let encrypted_vars = self.encrypt_vars(&col.variables)?;
        let vars_json = serde_json::to_string(&encrypted_vars)?;
        let auth_json = col
            .default_auth
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let headers_json = serde_json::to_string(&col.default_headers)?;
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO collections (id, workspace_id, name, description, variables_json, default_auth_json, default_headers_json, sort_order, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(id) DO UPDATE SET
               workspace_id = excluded.workspace_id,
               name = excluded.name,
               description = excluded.description,
               variables_json = excluded.variables_json,
               default_auth_json = excluded.default_auth_json,
               default_headers_json = excluded.default_headers_json,
               sort_order = excluded.sort_order,
               updated_at = excluded.updated_at",
            params![
                col.id,
                col.workspace_id,
                col.name,
                col.description,
                vars_json,
                auth_json,
                headers_json,
                col.sort_order,
                col.created_at.to_rfc3339(),
                Utc::now().to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    /// Transactionally reorder a collection inside its workspace.
    pub fn reorder_collection(
        &self,
        workspace_id: &str,
        collection_id: &str,
        insert_index: usize,
    ) -> Result<(), AppError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;

        let ws: Option<String> = tx
            .query_row(
                "SELECT workspace_id FROM collections WHERE id = ?1",
                params![collection_id],
                |r| r.get(0),
            )
            .optional()?;
        match ws {
            Some(w) if w == workspace_id => {}
            Some(_) => {
                return Err(AppError::Validation(
                    "Collection does not belong to this workspace.".to_string(),
                ));
            }
            None => {
                return Err(AppError::NotFound(format!("collection '{collection_id}'")));
            }
        }

        let mut ids: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT id FROM collections WHERE workspace_id = ?1 AND id != ?2 ORDER BY sort_order ASC, name ASC",
            )?;
            let rows = stmt.query_map(params![workspace_id, collection_id], |r| {
                r.get::<_, String>(0)
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let pos = insert_index.min(ids.len());
        ids.insert(pos, collection_id.to_string());
        let now = Utc::now().to_rfc3339();
        for (idx, id) in ids.iter().enumerate() {
            tx.execute(
                "UPDATE collections SET sort_order = ?2, updated_at = ?3 WHERE id = ?1",
                params![id, idx as i32, now],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Transactionally move a collection (with all nested folders & requests) to another workspace.
    pub fn move_collection_to_workspace(
        &self,
        collection_id: &str,
        target_workspace_id: &str,
        insert_index: Option<usize>,
    ) -> Result<(), AppError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;

        let src_ws: String = tx
            .query_row(
                "SELECT workspace_id FROM collections WHERE id = ?1",
                params![collection_id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| AppError::NotFound(format!("collection '{collection_id}'")))?;

        let target_exists: i64 = tx.query_row(
            "SELECT COUNT(1) FROM workspaces WHERE id = ?1",
            params![target_workspace_id],
            |r| r.get(0),
        )?;
        if target_exists == 0 {
            return Err(AppError::NotFound(format!(
                "workspace '{target_workspace_id}'"
            )));
        }

        let mut dest_ids: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT id FROM collections WHERE workspace_id = ?1 AND id != ?2 ORDER BY sort_order ASC, name ASC",
            )?;
            let rows = stmt.query_map(params![target_workspace_id, collection_id], |r| {
                r.get::<_, String>(0)
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let pos = insert_index.unwrap_or(dest_ids.len()).min(dest_ids.len());
        dest_ids.insert(pos, collection_id.to_string());

        let now = Utc::now().to_rfc3339();
        tx.execute(
            "UPDATE collections SET workspace_id = ?2, updated_at = ?3 WHERE id = ?1",
            params![collection_id, target_workspace_id, now],
        )?;
        for (idx, id) in dest_ids.iter().enumerate() {
            tx.execute(
                "UPDATE collections SET sort_order = ?2 WHERE id = ?1",
                params![id, idx as i32],
            )?;
        }

        if src_ws != target_workspace_id {
            let src_ids: Vec<String> = {
                let mut stmt = tx.prepare(
                    "SELECT id FROM collections WHERE workspace_id = ?1 ORDER BY sort_order ASC, name ASC",
                )?;
                let rows = stmt.query_map(params![src_ws], |r| r.get::<_, String>(0))?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            for (idx, id) in src_ids.iter().enumerate() {
                tx.execute(
                    "UPDATE collections SET sort_order = ?2 WHERE id = ?1",
                    params![id, idx as i32],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn delete_collection(&self, id: &str) -> Result<(), AppError> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM collections WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn load_collection_trees(
        &self,
        workspace_id: &str,
    ) -> Result<Vec<CollectionTree>, AppError> {
        let collections = self.list_collections(workspace_id)?;
        let mut trees = Vec::with_capacity(collections.len());
        for collection in collections {
            let folders = self.list_folders(&collection.id)?;
            let requests = self.list_requests_in_collection(&collection.id)?;
            trees.push(CollectionTree {
                collection,
                folders,
                requests,
            });
        }
        Ok(trees)
    }

    // -------------------------------------------------------------------------
    // Folders
    // -------------------------------------------------------------------------

    pub fn list_folders(&self, collection_id: &str) -> Result<Vec<Folder>, AppError> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, collection_id, parent_folder_id, name, description, sort_order, created_at, updated_at
             FROM folders WHERE collection_id = ?1 ORDER BY sort_order ASC, name ASC",
        )?;
        let rows = stmt.query_map(params![collection_id], |r| {
            Ok(Folder {
                id: r.get(0)?,
                collection_id: r.get(1)?,
                parent_folder_id: r.get(2)?,
                name: r.get(3)?,
                description: r.get(4)?,
                sort_order: r.get(5)?,
                created_at: Self::parse_dt(&r.get::<_, String>(6)?),
                updated_at: Self::parse_dt(&r.get::<_, String>(7)?),
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn get_folder(&self, id: &str) -> Result<Option<Folder>, AppError> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT id, collection_id, parent_folder_id, name, description, sort_order, created_at, updated_at
             FROM folders WHERE id = ?1",
            params![id],
            |r| {
                Ok(Folder {
                    id: r.get(0)?,
                    collection_id: r.get(1)?,
                    parent_folder_id: r.get(2)?,
                    name: r.get(3)?,
                    description: r.get(4)?,
                    sort_order: r.get(5)?,
                    created_at: Self::parse_dt(&r.get::<_, String>(6)?),
                    updated_at: Self::parse_dt(&r.get::<_, String>(7)?),
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn upsert_folder(&self, folder: &Folder) -> Result<(), AppError> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO folders (id, collection_id, parent_folder_id, name, description, sort_order, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(id) DO UPDATE SET
               collection_id = excluded.collection_id,
               parent_folder_id = excluded.parent_folder_id,
               name = excluded.name,
               description = excluded.description,
               sort_order = excluded.sort_order,
               updated_at = excluded.updated_at",
            params![
                folder.id,
                folder.collection_id,
                folder.parent_folder_id,
                folder.name,
                folder.description,
                folder.sort_order,
                folder.created_at.to_rfc3339(),
                Utc::now().to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn delete_folder(&self, id: &str) -> Result<(), AppError> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM folders WHERE id = ?1", params![id])?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Requests
    // -------------------------------------------------------------------------

    pub fn list_requests_in_collection(
        &self,
        collection_id: &str,
    ) -> Result<Vec<ApiRequest>, AppError> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, collection_id, folder_id, name, description, method, url,
                    params_json, headers_json, body_json, auth_json, settings_json, assertions_json,
                    sort_order, created_at, updated_at, is_favorite, is_pinned
             FROM requests WHERE collection_id = ?1 ORDER BY sort_order ASC, name ASC",
        )?;
        let rows = stmt.query_map(params![collection_id], Self::map_request_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn get_request(&self, id: &str) -> Result<Option<ApiRequest>, AppError> {
        let conn = self.lock()?;
        conn.query_row(
            "SELECT id, collection_id, folder_id, name, description, method, url,
                    params_json, headers_json, body_json, auth_json, settings_json, assertions_json,
                    sort_order, created_at, updated_at, is_favorite, is_pinned
             FROM requests WHERE id = ?1",
            params![id],
            Self::map_request_row,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn list_favorite_requests(&self, workspace_id: &str) -> Result<Vec<ApiRequest>, AppError> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT r.id, r.collection_id, r.folder_id, r.name, r.description, r.method, r.url,
                    r.params_json, r.headers_json, r.body_json, r.auth_json, r.settings_json, r.assertions_json,
                    r.sort_order, r.created_at, r.updated_at, r.is_favorite, r.is_pinned
             FROM requests r
             JOIN collections c ON c.id = r.collection_id
             WHERE c.workspace_id = ?1 AND r.is_favorite = 1
             ORDER BY r.name ASC",
        )?;
        let rows = stmt.query_map(params![workspace_id], Self::map_request_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn list_pinned_requests(&self, workspace_id: &str) -> Result<Vec<ApiRequest>, AppError> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT r.id, r.collection_id, r.folder_id, r.name, r.description, r.method, r.url,
                    r.params_json, r.headers_json, r.body_json, r.auth_json, r.settings_json, r.assertions_json,
                    r.sort_order, r.created_at, r.updated_at, r.is_favorite, r.is_pinned
             FROM requests r
             JOIN collections c ON c.id = r.collection_id
             WHERE c.workspace_id = ?1 AND r.is_pinned = 1
             ORDER BY r.name ASC",
        )?;
        let rows = stmt.query_map(params![workspace_id], Self::map_request_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn set_request_favorite(&self, id: &str, is_favorite: bool) -> Result<(), AppError> {
        let conn = self.lock()?;
        let updated = conn.execute(
            "UPDATE requests SET is_favorite = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, i32::from(is_favorite), Utc::now().to_rfc3339()],
        )?;
        if updated == 0 {
            return Err(AppError::NotFound(format!("request '{id}'")));
        }
        Ok(())
    }

    pub fn set_request_pinned(&self, id: &str, is_pinned: bool) -> Result<(), AppError> {
        let conn = self.lock()?;
        let updated = conn.execute(
            "UPDATE requests SET is_pinned = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, i32::from(is_pinned), Utc::now().to_rfc3339()],
        )?;
        if updated == 0 {
            return Err(AppError::NotFound(format!("request '{id}'")));
        }
        Ok(())
    }

    fn map_request_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ApiRequest> {
        let params_json: String = r.get(7)?;
        let headers_json: String = r.get(8)?;
        let body_json: String = r.get(9)?;
        let auth_json: String = r.get(10)?;
        let settings_json: String = r.get(11)?;
        let assertions_json: String = r.get(12)?;

        let params: Vec<KeyValuePair> = serde_json::from_str(&params_json).unwrap_or_default();
        let headers: Vec<KeyValuePair> = serde_json::from_str(&headers_json).unwrap_or_default();
        let body: RequestBody = serde_json::from_str(&body_json).unwrap_or_default();
        let auth: AuthConfig = serde_json::from_str(&auth_json).unwrap_or_default();
        let settings: RequestSettings = serde_json::from_str(&settings_json).unwrap_or_default();
        let assertions: Vec<AssertionRule> =
            serde_json::from_str(&assertions_json).unwrap_or_default();

        Ok(ApiRequest {
            id: r.get(0)?,
            collection_id: r.get(1)?,
            folder_id: r.get(2)?,
            name: r.get(3)?,
            description: r.get(4)?,
            method: HttpMethod::parse(&r.get::<_, String>(5)?),
            url: r.get(6)?,
            params,
            headers,
            body,
            auth,
            settings,
            assertions,
            is_favorite: r.get::<_, i32>(16)? != 0,
            is_pinned: r.get::<_, i32>(17)? != 0,
            sort_order: r.get(13)?,
            created_at: Self::parse_dt(&r.get::<_, String>(14)?),
            updated_at: Self::parse_dt(&r.get::<_, String>(15)?),
        })
    }

    pub fn upsert_request(&self, req: &ApiRequest) -> Result<(), AppError> {
        let params_json = serde_json::to_string(&req.params)?;
        let headers_json = serde_json::to_string(&req.headers)?;
        let body_json = serde_json::to_string(&req.body)?;
        let auth_json = serde_json::to_string(&req.auth)?;
        let settings_json = serde_json::to_string(&req.settings)?;
        let assertions_json = serde_json::to_string(&req.assertions)?;

        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO requests (
                id, collection_id, folder_id, name, description, method, url,
                params_json, headers_json, body_json, auth_json, settings_json, assertions_json,
                sort_order, created_at, updated_at, is_favorite, is_pinned
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)
             ON CONFLICT(id) DO UPDATE SET
                collection_id = excluded.collection_id,
                folder_id = excluded.folder_id,
                name = excluded.name,
                description = excluded.description,
                method = excluded.method,
                url = excluded.url,
                params_json = excluded.params_json,
                headers_json = excluded.headers_json,
                body_json = excluded.body_json,
                auth_json = excluded.auth_json,
                settings_json = excluded.settings_json,
                assertions_json = excluded.assertions_json,
                sort_order = excluded.sort_order,
                updated_at = excluded.updated_at,
                is_favorite = excluded.is_favorite,
                is_pinned = excluded.is_pinned",
            params![
                req.id,
                req.collection_id,
                req.folder_id,
                req.name,
                req.description,
                req.method.as_str(),
                req.url,
                params_json,
                headers_json,
                body_json,
                auth_json,
                settings_json,
                assertions_json,
                req.sort_order,
                req.created_at.to_rfc3339(),
                Utc::now().to_rfc3339(),
                i32::from(req.is_favorite),
                i32::from(req.is_pinned),
            ],
        )?;
        Ok(())
    }

    pub fn delete_request(&self, id: &str) -> Result<(), AppError> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM requests WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// Transactionally move and optionally reorder a request across folders or collections.
    /// Preserves request ID, configuration, headers, params, body, auth, assertions, favorite, and pin state.
    pub fn move_request(
        &self,
        request_id: &str,
        target_collection_id: &str,
        target_folder_id: Option<&str>,
        insert_index: Option<usize>,
    ) -> Result<(), AppError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;

        let (src_col, src_folder): (Option<String>, Option<String>) = tx
            .query_row(
                "SELECT collection_id, folder_id FROM requests WHERE id = ?1",
                params![request_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| AppError::NotFound(format!("request '{request_id}'")))?;

        let target_col_exists: i64 = tx.query_row(
            "SELECT COUNT(1) FROM collections WHERE id = ?1",
            params![target_collection_id],
            |r| r.get(0),
        )?;
        if target_col_exists == 0 {
            return Err(AppError::NotFound(format!(
                "target collection '{target_collection_id}'"
            )));
        }

        if let Some(fid) = target_folder_id {
            let folder_col: Option<String> = tx
                .query_row(
                    "SELECT collection_id FROM folders WHERE id = ?1",
                    params![fid],
                    |r| r.get(0),
                )
                .optional()?;
            match folder_col {
                Some(fc) if fc == target_collection_id => {}
                Some(_) => {
                    return Err(AppError::Validation(
                        "Target folder does not belong to target collection.".to_string(),
                    ));
                }
                None => {
                    return Err(AppError::NotFound(format!("target folder '{fid}'")));
                }
            }
        }

        // Load destination sibling IDs excluding the moving request.
        let mut dest_ids: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT id FROM requests
                 WHERE collection_id = ?1 AND folder_id IS ?2 AND id != ?3
                 ORDER BY sort_order ASC, name ASC",
            )?;
            let rows = stmt.query_map(
                params![target_collection_id, target_folder_id, request_id],
                |r| r.get::<_, String>(0),
            )?;
            rows.collect::<Result<Vec<_>, _>>()?
        };

        let pos = insert_index.unwrap_or(dest_ids.len()).min(dest_ids.len());
        dest_ids.insert(pos, request_id.to_string());

        let now = Utc::now().to_rfc3339();
        tx.execute(
            "UPDATE requests SET collection_id = ?2, folder_id = ?3, updated_at = ?4 WHERE id = ?1",
            params![request_id, target_collection_id, target_folder_id, now],
        )?;

        for (idx, id) in dest_ids.iter().enumerate() {
            tx.execute(
                "UPDATE requests SET sort_order = ?2 WHERE id = ?1",
                params![id, idx as i32],
            )?;
        }

        // Re-normalize source siblings if parent changed.
        if let Some(sc) = src_col {
            if sc != target_collection_id || src_folder.as_deref() != target_folder_id {
                let src_ids: Vec<String> = {
                    let mut stmt = tx.prepare(
                        "SELECT id FROM requests
                         WHERE collection_id = ?1 AND folder_id IS ?2
                         ORDER BY sort_order ASC, name ASC",
                    )?;
                    let rows =
                        stmt.query_map(params![sc, src_folder], |r| r.get::<_, String>(0))?;
                    rows.collect::<Result<Vec<_>, _>>()?
                };
                for (idx, id) in src_ids.iter().enumerate() {
                    tx.execute(
                        "UPDATE requests SET sort_order = ?2 WHERE id = ?1",
                        params![id, idx as i32],
                    )?;
                }
            }
        }

        tx.commit()?;
        Ok(())
    }

    /// Transactionally move a folder (and all nested subfolders/requests) to another parent or collection.
    /// Rejects moving a folder into itself or into any of its descendants.
    pub fn move_folder(
        &self,
        folder_id: &str,
        target_collection_id: &str,
        target_parent_folder_id: Option<&str>,
        insert_index: Option<usize>,
    ) -> Result<(), AppError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;

        let (src_col, src_parent): (String, Option<String>) = tx
            .query_row(
                "SELECT collection_id, parent_folder_id FROM folders WHERE id = ?1",
                params![folder_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| AppError::NotFound(format!("folder '{folder_id}'")))?;

        let target_col_exists: i64 = tx.query_row(
            "SELECT COUNT(1) FROM collections WHERE id = ?1",
            params![target_collection_id],
            |r| r.get(0),
        )?;
        if target_col_exists == 0 {
            return Err(AppError::NotFound(format!(
                "target collection '{target_collection_id}'"
            )));
        }

        if let Some(pid) = target_parent_folder_id {
            if pid == folder_id {
                return Err(AppError::Validation(
                    "Cannot move a folder into itself.".to_string(),
                ));
            }
            let parent_col: Option<String> = tx
                .query_row(
                    "SELECT collection_id FROM folders WHERE id = ?1",
                    params![pid],
                    |r| r.get(0),
                )
                .optional()?;
            match parent_col {
                Some(pc) if pc == target_collection_id => {}
                Some(_) => {
                    return Err(AppError::Validation(
                        "Target parent folder does not belong to target collection.".to_string(),
                    ));
                }
                None => {
                    return Err(AppError::NotFound(format!("target folder '{pid}'")));
                }
            }
        }

        // Collect entire descendant subtree using BFS inside the transaction.
        let mut subtree_ids = vec![folder_id.to_string()];
        let mut queue = vec![folder_id.to_string()];
        while let Some(current) = queue.pop() {
            let children: Vec<String> = {
                let mut stmt = tx.prepare("SELECT id FROM folders WHERE parent_folder_id = ?1")?;
                let rows = stmt.query_map(params![current], |r| r.get::<_, String>(0))?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            for child in children {
                if !subtree_ids.contains(&child) {
                    subtree_ids.push(child.clone());
                    queue.push(child);
                }
            }
        }

        if let Some(pid) = target_parent_folder_id {
            if subtree_ids.iter().any(|sid| sid == pid) {
                return Err(AppError::Validation(
                    "Cannot move a folder into one of its descendants.".to_string(),
                ));
            }
        }

        // Load destination siblings excluding the moved folder.
        let mut dest_ids: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT id FROM folders
                 WHERE collection_id = ?1 AND parent_folder_id IS ?2 AND id != ?3
                 ORDER BY sort_order ASC, name ASC",
            )?;
            let rows = stmt.query_map(
                params![target_collection_id, target_parent_folder_id, folder_id],
                |r| r.get::<_, String>(0),
            )?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let pos = insert_index.unwrap_or(dest_ids.len()).min(dest_ids.len());
        dest_ids.insert(pos, folder_id.to_string());

        let now = Utc::now().to_rfc3339();
        tx.execute(
            "UPDATE folders SET collection_id = ?2, parent_folder_id = ?3, updated_at = ?4 WHERE id = ?1",
            params![folder_id, target_collection_id, target_parent_folder_id, now],
        )?;

        if src_col != target_collection_id {
            for sid in &subtree_ids {
                if sid != folder_id {
                    tx.execute(
                        "UPDATE folders SET collection_id = ?2, updated_at = ?3 WHERE id = ?1",
                        params![sid, target_collection_id, now],
                    )?;
                }
                tx.execute(
                    "UPDATE requests SET collection_id = ?2, updated_at = ?3 WHERE folder_id = ?1",
                    params![sid, target_collection_id, now],
                )?;
            }
        }

        for (idx, id) in dest_ids.iter().enumerate() {
            tx.execute(
                "UPDATE folders SET sort_order = ?2 WHERE id = ?1",
                params![id, idx as i32],
            )?;
        }

        if src_col != target_collection_id || src_parent.as_deref() != target_parent_folder_id {
            let src_ids: Vec<String> = {
                let mut stmt = tx.prepare(
                    "SELECT id FROM folders
                     WHERE collection_id = ?1 AND parent_folder_id IS ?2
                     ORDER BY sort_order ASC, name ASC",
                )?;
                let rows =
                    stmt.query_map(params![src_col, src_parent], |r| r.get::<_, String>(0))?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            for (idx, id) in src_ids.iter().enumerate() {
                tx.execute(
                    "UPDATE folders SET sort_order = ?2 WHERE id = ?1",
                    params![id, idx as i32],
                )?;
            }
        }

        tx.commit()?;
        Ok(())
    }

    /// Transactionally persist an entire `ImportBundle` (collections, folders, requests, environments).
    /// Either all rows commit cleanly or nothing is written.
    pub fn import_bundle_transactional(
        &self,
        bundle: &ImportBundle,
        workspace_id: &str,
    ) -> Result<(usize, usize, usize, usize), AppError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;

        let mut col_count = 0usize;
        let mut folder_count = 0usize;
        let mut req_count = 0usize;
        let mut env_count = 0usize;

        for tree in &bundle.collections {
            let mut col = tree.collection.clone();
            col.workspace_id = workspace_id.to_string();
            let enc_vars = self.encrypt_vars(&col.variables)?;
            let vars_json = serde_json::to_string(&enc_vars)?;
            let auth_json = col
                .default_auth
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?;
            let headers_json = serde_json::to_string(&col.default_headers)?;

            let next_order: i32 = tx.query_row(
                "SELECT COALESCE(MAX(sort_order) + 1, 0) FROM collections WHERE workspace_id = ?1",
                params![workspace_id],
                |r| r.get(0),
            )?;
            tx.execute(
                "INSERT INTO collections (id, workspace_id, name, description, variables_json, default_auth_json, default_headers_json, sort_order, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    col.id,
                    col.workspace_id,
                    col.name,
                    col.description,
                    vars_json,
                    auth_json,
                    headers_json,
                    next_order,
                    col.created_at.to_rfc3339(),
                    col.updated_at.to_rfc3339(),
                ],
            )?;
            col_count += 1;

            // Insert root folders before nested folders to satisfy foreign key constraints.
            let mut remaining: Vec<&Folder> = tree.folders.iter().collect();
            let mut inserted_ids = std::collections::HashSet::new();
            let mut safety = 0usize;
            while !remaining.is_empty() && safety <= tree.folders.len() + 2 {
                safety += 1;
                let mut next_remaining = Vec::new();
                for f in remaining {
                    let parent_ready = match f.parent_folder_id.as_deref() {
                        None => true,
                        Some(pid) => inserted_ids.contains(pid),
                    };
                    if parent_ready {
                        tx.execute(
                            "INSERT INTO folders (id, collection_id, parent_folder_id, name, description, sort_order, created_at, updated_at)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                            params![
                                f.id,
                                col.id,
                                f.parent_folder_id,
                                f.name,
                                f.description,
                                f.sort_order,
                                f.created_at.to_rfc3339(),
                                f.updated_at.to_rfc3339(),
                            ],
                        )?;
                        inserted_ids.insert(f.id.as_str());
                        folder_count += 1;
                    } else {
                        next_remaining.push(f);
                    }
                }
                remaining = next_remaining;
            }
            if !remaining.is_empty() {
                return Err(AppError::CorruptImport(
                    "folder hierarchy contains cycle or missing parent".to_string(),
                ));
            }

            for req in &tree.requests {
                let params_json = serde_json::to_string(&req.params)?;
                let headers_json = serde_json::to_string(&req.headers)?;
                let body_json = serde_json::to_string(&req.body)?;
                let auth_json = serde_json::to_string(&req.auth)?;
                let settings_json = serde_json::to_string(&req.settings)?;
                let assertions_json = serde_json::to_string(&req.assertions)?;

                tx.execute(
                    "INSERT INTO requests (
                        id, collection_id, folder_id, name, description, method, url,
                        params_json, headers_json, body_json, auth_json, settings_json, assertions_json,
                        sort_order, created_at, updated_at, is_favorite, is_pinned
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
                    params![
                        req.id,
                        col.id,
                        req.folder_id,
                        req.name,
                        req.description,
                        req.method.as_str(),
                        req.url,
                        params_json,
                        headers_json,
                        body_json,
                        auth_json,
                        settings_json,
                        assertions_json,
                        req.sort_order,
                        req.created_at.to_rfc3339(),
                        req.updated_at.to_rfc3339(),
                        i32::from(req.is_favorite),
                        i32::from(req.is_pinned),
                    ],
                )?;
                req_count += 1;
            }
        }

        for env in &bundle.environments {
            tx.execute(
                "INSERT INTO environments (id, workspace_id, name, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    env.id,
                    workspace_id,
                    env.name,
                    env.created_at.to_rfc3339(),
                    env.updated_at.to_rfc3339(),
                ],
            )?;
            let enc_vars = self.encrypt_vars(&env.variables)?;
            for (idx, v) in enc_vars.iter().enumerate() {
                tx.execute(
                    "INSERT INTO environment_variables (id, environment_id, key, initial_value, current_value, description, is_secret, enabled, sort_order)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        v.id,
                        env.id,
                        v.key,
                        v.initial_value,
                        v.current_value,
                        v.description,
                        i32::from(v.is_secret),
                        i32::from(v.enabled),
                        idx as i32,
                    ],
                )?;
            }
            env_count += 1;
        }

        tx.commit()?;
        Ok((col_count, folder_count, req_count, env_count))
    }

    // -------------------------------------------------------------------------
    // Environments & Global Variables
    // -------------------------------------------------------------------------

    pub fn list_environments(&self, workspace_id: &str) -> Result<Vec<Environment>, AppError> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, workspace_id, name, created_at, updated_at
             FROM environments WHERE workspace_id = ?1 ORDER BY name ASC",
        )?;
        let envs: Vec<(String, String, String, String, String)> = stmt
            .query_map(params![workspace_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut var_stmt = conn.prepare(
            "SELECT id, key, initial_value, current_value, description, is_secret, enabled
             FROM environment_variables WHERE environment_id = ?1 ORDER BY sort_order ASC, key ASC",
        )?;

        let mut out = Vec::with_capacity(envs.len());
        for (id, ws_id, name, c_at, u_at) in envs {
            let vars: Vec<Variable> = var_stmt
                .query_map(params![id], |r| {
                    Ok(Variable {
                        id: r.get(0)?,
                        key: r.get(1)?,
                        initial_value: r.get(2)?,
                        current_value: r.get(3)?,
                        description: r.get(4)?,
                        is_secret: r.get::<_, i32>(5)? != 0,
                        enabled: r.get::<_, i32>(6)? != 0,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let vars = self.decrypt_vars(vars)?;
            out.push(Environment {
                id,
                workspace_id: ws_id,
                name,
                variables: vars,
                created_at: Self::parse_dt(&c_at),
                updated_at: Self::parse_dt(&u_at),
            });
        }
        Ok(out)
    }

    pub fn upsert_environment(&self, env: &Environment) -> Result<(), AppError> {
        let enc_vars = self.encrypt_vars(&env.variables)?;
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO environments (id, workspace_id, name, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET
               workspace_id = excluded.workspace_id,
               name = excluded.name,
               updated_at = excluded.updated_at",
            params![
                env.id,
                env.workspace_id,
                env.name,
                env.created_at.to_rfc3339(),
                Utc::now().to_rfc3339(),
            ],
        )?;
        tx.execute(
            "DELETE FROM environment_variables WHERE environment_id = ?1",
            params![env.id],
        )?;
        for (idx, v) in enc_vars.iter().enumerate() {
            tx.execute(
                "INSERT INTO environment_variables (id, environment_id, key, initial_value, current_value, description, is_secret, enabled, sort_order)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    v.id,
                    env.id,
                    v.key,
                    v.initial_value,
                    v.current_value,
                    v.description,
                    i32::from(v.is_secret),
                    i32::from(v.enabled),
                    idx as i32,
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn delete_environment(&self, id: &str) -> Result<(), AppError> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM environments WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn list_global_variables(&self) -> Result<Vec<Variable>, AppError> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, key, initial_value, current_value, description, is_secret, enabled
             FROM global_variables ORDER BY sort_order ASC, key ASC",
        )?;
        let vars: Vec<Variable> = stmt
            .query_map([], |r| {
                Ok(Variable {
                    id: r.get(0)?,
                    key: r.get(1)?,
                    initial_value: r.get(2)?,
                    current_value: r.get(3)?,
                    description: r.get(4)?,
                    is_secret: r.get::<_, i32>(5)? != 0,
                    enabled: r.get::<_, i32>(6)? != 0,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        self.decrypt_vars(vars)
    }

    pub fn replace_global_variables(&self, vars: &[Variable]) -> Result<(), AppError> {
        let enc_vars = self.encrypt_vars(vars)?;
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM global_variables", [])?;
        for (idx, v) in enc_vars.iter().enumerate() {
            tx.execute(
                "INSERT INTO global_variables (id, key, initial_value, current_value, description, is_secret, enabled, sort_order)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    v.id,
                    v.key,
                    v.initial_value,
                    v.current_value,
                    v.description,
                    i32::from(v.is_secret),
                    i32::from(v.enabled),
                    idx as i32,
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // History
    // -------------------------------------------------------------------------

    pub fn record_history(&self, entry: &HistoryEntry) -> Result<(), AppError> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO history (
                id, workspace_id, request_id, name, method, url,
                status_code, duration_ms, size_bytes, timestamp,
                request_snapshot_json, response_summary_json
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                entry.id,
                entry.workspace_id,
                entry.request_id,
                entry.name,
                entry.method.as_str(),
                entry.url,
                entry.status_code.map(i32::from),
                entry.duration_ms as i64,
                entry.size_bytes as i64,
                entry.timestamp.to_rfc3339(),
                entry.request_snapshot_json,
                entry.response_summary_json,
            ],
        )?;
        Ok(())
    }

    pub fn list_history(
        &self,
        workspace_id: &str,
        limit: usize,
    ) -> Result<Vec<HistoryEntry>, AppError> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, workspace_id, request_id, name, method, url,
                    status_code, duration_ms, size_bytes, timestamp,
                    request_snapshot_json, response_summary_json
             FROM history WHERE workspace_id = ?1 ORDER BY timestamp DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![workspace_id, limit as i64], |r| {
            let status: Option<i32> = r.get(6)?;
            Ok(HistoryEntry {
                id: r.get(0)?,
                workspace_id: r.get(1)?,
                request_id: r.get(2)?,
                name: r.get(3)?,
                method: HttpMethod::parse(&r.get::<_, String>(4)?),
                url: r.get(5)?,
                status_code: status.map(|s| s as u16),
                duration_ms: r.get::<_, i64>(7)?.max(0) as u64,
                size_bytes: r.get::<_, i64>(8)?.max(0) as usize,
                timestamp: Self::parse_dt(&r.get::<_, String>(9)?),
                request_snapshot_json: r.get(10)?,
                response_summary_json: r.get(11)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn delete_history_entry(&self, id: &str) -> Result<(), AppError> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM history WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn clear_history(&self, workspace_id: &str) -> Result<(), AppError> {
        let conn = self.lock()?;
        conn.execute(
            "DELETE FROM history WHERE workspace_id = ?1",
            params![workspace_id],
        )?;
        Ok(())
    }

    pub fn prune_history(&self, retention_days: u32) -> Result<usize, AppError> {
        if retention_days == 0 {
            return Ok(0);
        }
        let cutoff = (Utc::now() - Duration::days(i64::from(retention_days))).to_rfc3339();
        let conn = self.lock()?;
        let deleted = conn.execute("DELETE FROM history WHERE timestamp < ?1", params![cutoff])?;
        Ok(deleted)
    }

    // -------------------------------------------------------------------------
    // Change Detection & Single-Item Lookups (used by MCP & live UI sync)
    // -------------------------------------------------------------------------

    /// Cheap SQLite integer incremented whenever another connection modifies the database.
    pub fn data_version(&self) -> Result<i64, AppError> {
        let conn = self.lock()?;
        let version: i64 = conn.query_row("PRAGMA data_version", [], |r| r.get(0))?;
        Ok(version)
    }

    pub fn get_collection(&self, id: &str) -> Result<Option<Collection>, AppError> {
        let conn = self.lock()?;
        let row = conn
            .query_row(
                "SELECT id, workspace_id, name, description, variables_json, default_auth_json, default_headers_json, sort_order, created_at, updated_at
                 FROM collections WHERE id = ?1",
                params![id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, Option<String>>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, i32>(7)?,
                        r.get::<_, String>(8)?,
                        r.get::<_, String>(9)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            id,
            ws_id,
            name,
            description,
            vars_json,
            auth_json,
            headers_json,
            sort_order,
            c_at,
            u_at,
        )) = row
        else {
            return Ok(None);
        };
        let vars: Vec<Variable> = serde_json::from_str(&vars_json).unwrap_or_default();
        let vars = self.decrypt_vars(vars)?;
        let default_auth: Option<AuthConfig> =
            auth_json.and_then(|s| serde_json::from_str(&s).ok());
        let default_headers: Vec<KeyValuePair> =
            serde_json::from_str(&headers_json).unwrap_or_default();
        Ok(Some(Collection {
            id,
            workspace_id: ws_id,
            name,
            description,
            variables: vars,
            default_auth,
            default_headers,
            sort_order,
            created_at: Self::parse_dt(&c_at),
            updated_at: Self::parse_dt(&u_at),
        }))
    }

    pub fn get_environment(&self, id: &str) -> Result<Option<Environment>, AppError> {
        let conn = self.lock()?;
        let env_row = conn
            .query_row(
                "SELECT id, workspace_id, name, created_at, updated_at
                 FROM environments WHERE id = ?1",
                params![id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((id, ws_id, name, c_at, u_at)) = env_row else {
            return Ok(None);
        };
        let mut var_stmt = conn.prepare(
            "SELECT id, key, initial_value, current_value, description, is_secret, enabled
             FROM environment_variables WHERE environment_id = ?1 ORDER BY sort_order ASC, key ASC",
        )?;
        let vars: Vec<Variable> = var_stmt
            .query_map(params![id], |r| {
                Ok(Variable {
                    id: r.get(0)?,
                    key: r.get(1)?,
                    initial_value: r.get(2)?,
                    current_value: r.get(3)?,
                    description: r.get(4)?,
                    is_secret: r.get::<_, i32>(5)? != 0,
                    enabled: r.get::<_, i32>(6)? != 0,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let vars = self.decrypt_vars(vars)?;
        Ok(Some(Environment {
            id,
            workspace_id: ws_id,
            name,
            variables: vars,
            created_at: Self::parse_dt(&c_at),
            updated_at: Self::parse_dt(&u_at),
        }))
    }

    pub fn list_history_for_request(
        &self,
        request_id: &str,
        limit: usize,
    ) -> Result<Vec<HistoryEntry>, AppError> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, workspace_id, request_id, name, method, url,
                    status_code, duration_ms, size_bytes, timestamp,
                    request_snapshot_json, response_summary_json
             FROM history WHERE request_id = ?1 ORDER BY timestamp DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![request_id, limit as i64], |r| {
            let status: Option<i32> = r.get(6)?;
            Ok(HistoryEntry {
                id: r.get(0)?,
                workspace_id: r.get(1)?,
                request_id: r.get(2)?,
                name: r.get(3)?,
                method: HttpMethod::parse(&r.get::<_, String>(4)?),
                url: r.get(5)?,
                status_code: status.map(|s| s as u16),
                duration_ms: r.get::<_, i64>(7)?.max(0) as u64,
                size_bytes: r.get::<_, i64>(8)?.max(0) as usize,
                timestamp: Self::parse_dt(&r.get::<_, String>(9)?),
                request_snapshot_json: r.get(10)?,
                response_summary_json: r.get(11)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn search_history(
        &self,
        workspace_id: &str,
        query: Option<&str>,
        method: Option<&str>,
        status_code: Option<u16>,
        limit: usize,
    ) -> Result<Vec<HistoryEntry>, AppError> {
        let all = self.list_history(workspace_id, 500)?;
        let q = query
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase());
        let m = method
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_uppercase());

        let filtered = all
            .into_iter()
            .filter(|entry| {
                if let Some(ref q_str) = q {
                    let name_hit = entry.name.to_ascii_lowercase().contains(q_str);
                    let url_hit = entry.url.to_ascii_lowercase().contains(q_str);
                    if !name_hit && !url_hit {
                        return false;
                    }
                }
                if let Some(ref m_str) = m {
                    if !entry.method.as_str().eq_ignore_ascii_case(m_str) {
                        return false;
                    }
                }
                if let Some(code) = status_code {
                    if entry.status_code != Some(code) {
                        return false;
                    }
                }
                true
            })
            .take(limit)
            .collect();
        Ok(filtered)
    }

    // -------------------------------------------------------------------------
    // MCP Activity Log
    // -------------------------------------------------------------------------

    pub fn record_mcp_activity(&self, entry: &McpActivityEntry) -> Result<(), AppError> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO mcp_activity_log (id, timestamp, tool_name, status, summary, duration_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                entry.id,
                entry.timestamp.to_rfc3339(),
                entry.tool_name,
                entry.status,
                entry.summary,
                entry.duration_ms as i64,
            ],
        )?;
        tx.execute(
            "DELETE FROM mcp_activity_log
             WHERE id NOT IN (
                 SELECT id FROM mcp_activity_log ORDER BY timestamp DESC LIMIT 500
             )",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn list_mcp_activity(&self, limit: usize) -> Result<Vec<McpActivityEntry>, AppError> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, timestamp, tool_name, status, summary, duration_ms
             FROM mcp_activity_log ORDER BY timestamp DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            Ok(McpActivityEntry {
                id: r.get(0)?,
                timestamp: Self::parse_dt(&r.get::<_, String>(1)?),
                tool_name: r.get(2)?,
                status: r.get(3)?,
                summary: r.get(4)?,
                duration_ms: r.get::<_, i64>(5)?.max(0) as u64,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn clear_mcp_activity(&self) -> Result<(), AppError> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM mcp_activity_log", [])?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Request Flows & Execution History
    // -------------------------------------------------------------------------

    fn encrypt_flow_vars(&self, vars: &[FlowVariable]) -> Result<Vec<FlowVariable>, AppError> {
        let mut out = Vec::with_capacity(vars.len());
        for v in vars {
            let mut copy = v.clone();
            if copy.is_secret && !copy.default_value.is_empty() {
                copy.default_value = self.secrets.encrypt(&copy.default_value)?;
            }
            out.push(copy);
        }
        Ok(out)
    }

    fn decrypt_flow_vars(&self, vars: Vec<FlowVariable>) -> Result<Vec<FlowVariable>, AppError> {
        let mut out = Vec::with_capacity(vars.len());
        for mut v in vars {
            if v.is_secret && !v.default_value.is_empty() {
                v.default_value = self.secrets.decrypt(&v.default_value)?;
            }
            out.push(v);
        }
        Ok(out)
    }

    pub fn list_flows(&self, workspace_id: &str) -> Result<Vec<Flow>, AppError> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, workspace_id, name, description, tags_json, graph_json,
                    variables_json, assertions_json, settings_json, part2_json, created_at, updated_at
             FROM flows WHERE workspace_id = ?1 ORDER BY updated_at DESC, name ASC",
        )?;
        let rows = stmt.query_map(params![workspace_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, String>(8)?,
                r.get::<_, String>(9)?,
                r.get::<_, String>(10)?,
                r.get::<_, String>(11)?,
            ))
        })?;
        let raw_rows: Vec<_> = rows.collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        drop(conn);

        let mut flows = Vec::with_capacity(raw_rows.len());
        for (
            id,
            ws_id,
            name,
            description,
            tags_json,
            graph_json,
            variables_json,
            assertions_json,
            settings_json,
            part2_json,
            created_at,
            updated_at,
        ) in raw_rows
        {
            flows.push(self.decode_flow_row(
                id,
                ws_id,
                name,
                description,
                &tags_json,
                &graph_json,
                &variables_json,
                &assertions_json,
                &settings_json,
                &part2_json,
                &created_at,
                &updated_at,
            )?);
        }
        Ok(flows)
    }

    pub fn get_flow(&self, flow_id: &str) -> Result<Option<Flow>, AppError> {
        let conn = self.lock()?;
        let row = conn
            .query_row(
                "SELECT id, workspace_id, name, description, tags_json, graph_json,
                        variables_json, assertions_json, settings_json, part2_json, created_at, updated_at
                 FROM flows WHERE id = ?1",
                params![flow_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, String>(7)?,
                        r.get::<_, String>(8)?,
                        r.get::<_, String>(9)?,
                        r.get::<_, String>(10)?,
                        r.get::<_, String>(11)?,
                    ))
                },
            )
            .optional()?;
        drop(conn);
        match row {
            Some((
                id,
                ws_id,
                name,
                description,
                tags_json,
                graph_json,
                variables_json,
                assertions_json,
                settings_json,
                part2_json,
                created_at,
                updated_at,
            )) => Ok(Some(self.decode_flow_row(
                id,
                ws_id,
                name,
                description,
                &tags_json,
                &graph_json,
                &variables_json,
                &assertions_json,
                &settings_json,
                &part2_json,
                &created_at,
                &updated_at,
            )?)),
            None => Ok(None),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn decode_flow_row(
        &self,
        id: String,
        workspace_id: String,
        name: String,
        description: String,
        tags_json: &str,
        graph_json: &str,
        variables_json: &str,
        assertions_json: &str,
        settings_json: &str,
        part2_json: &str,
        created_at: &str,
        updated_at: &str,
    ) -> Result<Flow, AppError> {
        #[derive(serde::Deserialize, Default)]
        struct GraphBlob {
            #[serde(default)]
            nodes: Vec<FlowNode>,
            #[serde(default)]
            edges: Vec<FlowEdge>,
        }
        #[derive(serde::Deserialize, Default)]
        struct Part2Blob {
            #[serde(default)]
            schemas: Vec<FlowSchemaDefinition>,
            #[serde(default)]
            setup_steps: Vec<FlowLifecycleStep>,
            #[serde(default)]
            teardown_steps: Vec<FlowLifecycleStep>,
            #[serde(default)]
            dataset: FlowDataset,
            #[serde(default)]
            iteration_settings: FlowIterationSettings,
        }
        let tags: Vec<String> = serde_json::from_str(tags_json).unwrap_or_default();
        let graph: GraphBlob = serde_json::from_str(graph_json).unwrap_or_default();
        let raw_vars: Vec<FlowVariable> = serde_json::from_str(variables_json).unwrap_or_default();
        let variables = self.decrypt_flow_vars(raw_vars)?;
        let assertions: Vec<FlowAssertionRule> =
            serde_json::from_str(assertions_json).unwrap_or_default();
        let settings: FlowExecutionSettings =
            serde_json::from_str(settings_json).unwrap_or_default();
        let part2: Part2Blob = serde_json::from_str(part2_json).unwrap_or_default();
        Ok(Flow {
            id,
            workspace_id,
            name,
            description,
            tags,
            nodes: graph.nodes,
            edges: graph.edges,
            variables,
            assertions,
            settings,
            schemas: part2.schemas,
            setup_steps: part2.setup_steps,
            teardown_steps: part2.teardown_steps,
            dataset: part2.dataset,
            iteration_settings: part2.iteration_settings,
            created_at: Self::parse_dt(created_at),
            updated_at: Self::parse_dt(updated_at),
        })
    }

    pub fn upsert_flow(&self, flow: &Flow) -> Result<(), AppError> {
        #[derive(serde::Serialize)]
        struct GraphBlob<'a> {
            nodes: &'a [FlowNode],
            edges: &'a [FlowEdge],
        }
        #[derive(serde::Serialize)]
        struct Part2Blob<'a> {
            schemas: &'a [FlowSchemaDefinition],
            setup_steps: &'a [FlowLifecycleStep],
            teardown_steps: &'a [FlowLifecycleStep],
            dataset: &'a FlowDataset,
            iteration_settings: &'a FlowIterationSettings,
        }
        let tags_json = serde_json::to_string(&flow.tags)?;
        let graph_json = serde_json::to_string(&GraphBlob {
            nodes: &flow.nodes,
            edges: &flow.edges,
        })?;
        let encrypted_vars = self.encrypt_flow_vars(&flow.variables)?;
        let variables_json = serde_json::to_string(&encrypted_vars)?;
        let assertions_json = serde_json::to_string(&flow.assertions)?;
        let settings_json = serde_json::to_string(&flow.settings)?;
        let part2_json = serde_json::to_string(&Part2Blob {
            schemas: &flow.schemas,
            setup_steps: &flow.setup_steps,
            teardown_steps: &flow.teardown_steps,
            dataset: &flow.dataset,
            iteration_settings: &flow.iteration_settings,
        })?;

        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO flows (
                id, workspace_id, name, description, tags_json, graph_json,
                variables_json, assertions_json, settings_json, part2_json, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(id) DO UPDATE SET
                workspace_id = excluded.workspace_id,
                name = excluded.name,
                description = excluded.description,
                tags_json = excluded.tags_json,
                graph_json = excluded.graph_json,
                variables_json = excluded.variables_json,
                assertions_json = excluded.assertions_json,
                settings_json = excluded.settings_json,
                part2_json = excluded.part2_json,
                updated_at = excluded.updated_at",
            params![
                flow.id,
                flow.workspace_id,
                flow.name,
                flow.description,
                tags_json,
                graph_json,
                variables_json,
                assertions_json,
                settings_json,
                part2_json,
                flow.created_at.to_rfc3339(),
                Utc::now().to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn delete_flow(&self, flow_id: &str) -> Result<(), AppError> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM flows WHERE id = ?1", params![flow_id])?;
        Ok(())
    }

    /// Persist a flow run record (already secret-redacted and snapshot-bounded) and prune old runs.
    pub fn upsert_flow_run(&self, run: &FlowRunResult) -> Result<(), AppError> {
        let summary_json = serde_json::to_string(run)?;
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO flow_runs (
                id, flow_id, workspace_id, flow_name, environment_name, trigger_type, iteration_label,
                status, started_at, finished_at, total_duration_ms, passed_nodes,
                failed_nodes, skipped_nodes, total_nodes, performance_failures, schema_failures,
                business_success, summary_json
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)
             ON CONFLICT(id) DO UPDATE SET
                trigger_type = excluded.trigger_type,
                iteration_label = excluded.iteration_label,
                status = excluded.status,
                finished_at = excluded.finished_at,
                total_duration_ms = excluded.total_duration_ms,
                passed_nodes = excluded.passed_nodes,
                failed_nodes = excluded.failed_nodes,
                skipped_nodes = excluded.skipped_nodes,
                total_nodes = excluded.total_nodes,
                performance_failures = excluded.performance_failures,
                schema_failures = excluded.schema_failures,
                business_success = excluded.business_success,
                summary_json = excluded.summary_json",
            params![
                run.run_id,
                run.flow_id,
                run.workspace_id,
                run.flow_name,
                run.environment_name,
                run.trigger_type.as_db_str(),
                run.iteration_label,
                run.status.as_db_str(),
                run.started_at.to_rfc3339(),
                run.finished_at.map(|t| t.to_rfc3339()),
                run.total_duration_ms as i64,
                run.passed_nodes as i64,
                run.failed_nodes as i64,
                run.skipped_nodes as i64,
                run.total_nodes as i64,
                run.performance_failures as i64,
                run.schema_failures as i64,
                if run.business_success { 1i64 } else { 0i64 },
                summary_json,
            ],
        )?;
        // Retain at most 50 runs per flow.
        tx.execute(
            "DELETE FROM flow_runs
             WHERE flow_id = ?1
               AND id NOT IN (
                   SELECT id FROM flow_runs WHERE flow_id = ?1 ORDER BY started_at DESC LIMIT 50
               )",
            params![run.flow_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Recover from an application crash or forced shutdown during a run:
    /// mark any persisted `running` flow runs as `interrupted` (never successful).
    pub fn mark_interrupted_flow_runs(&self) -> Result<usize, AppError> {
        let now = Utc::now().to_rfc3339();
        let conn = self.lock()?;
        let mut stmt =
            conn.prepare("SELECT id, summary_json FROM flow_runs WHERE status = 'running'")?;
        let rows: Vec<(String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);

        let mut updated = 0usize;
        for (id, summary_json) in rows {
            let patched_json = match serde_json::from_str::<FlowRunResult>(&summary_json) {
                Ok(mut run) => {
                    run.status = FlowRunStatus::Interrupted;
                    run.business_success = false;
                    run.finished_at = Some(Utc::now());
                    run.error_summary = Some(
                        "Run interrupted due to application shutdown before completion."
                            .to_string(),
                    );
                    serde_json::to_string(&run).unwrap_or(summary_json)
                }
                Err(_) => summary_json,
            };
            conn.execute(
                "UPDATE flow_runs
                 SET status = 'interrupted', finished_at = ?2, business_success = 0, summary_json = ?3
                 WHERE id = ?1",
                params![id, now, patched_json],
            )?;
            updated += 1;
        }
        Ok(updated)
    }

    pub fn list_flow_runs(
        &self,
        flow_id: &str,
        limit: usize,
    ) -> Result<Vec<FlowRunSummaryRow>, AppError> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, flow_id, flow_name, environment_name, trigger_type, iteration_label,
                    status, started_at, finished_at, total_duration_ms, passed_nodes,
                    failed_nodes, skipped_nodes, total_nodes, performance_failures,
                    schema_failures, business_success
             FROM flow_runs WHERE flow_id = ?1 ORDER BY started_at DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![flow_id, limit as i64], |r| {
            let fin: Option<String> = r.get(8)?;
            Ok(FlowRunSummaryRow {
                run_id: r.get(0)?,
                flow_id: r.get(1)?,
                flow_name: r.get(2)?,
                environment_name: r.get(3)?,
                trigger_type: FlowTriggerType::from_db_str(&r.get::<_, String>(4)?),
                iteration_label: r.get(5)?,
                status: FlowRunStatus::from_db_str(&r.get::<_, String>(6)?),
                started_at: Self::parse_dt(&r.get::<_, String>(7)?),
                finished_at: fin.as_deref().map(Self::parse_dt),
                total_duration_ms: r.get::<_, i64>(9)?.max(0) as u64,
                passed_nodes: r.get::<_, i64>(10)?.max(0) as usize,
                failed_nodes: r.get::<_, i64>(11)?.max(0) as usize,
                skipped_nodes: r.get::<_, i64>(12)?.max(0) as usize,
                total_nodes: r.get::<_, i64>(13)?.max(0) as usize,
                performance_failures: r.get::<_, i64>(14)?.max(0) as usize,
                schema_failures: r.get::<_, i64>(15)?.max(0) as usize,
                business_success: r.get::<_, i64>(16)? != 0,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn latest_flow_run_statuses(
        &self,
        workspace_id: &str,
    ) -> Result<std::collections::HashMap<String, FlowRunStatus>, AppError> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT r.flow_id, r.status
             FROM flow_runs r
             INNER JOIN (
                 SELECT flow_id, MAX(started_at) AS max_started
                 FROM flow_runs
                 WHERE workspace_id = ?1
                 GROUP BY flow_id
             ) latest ON r.flow_id = latest.flow_id AND r.started_at = latest.max_started",
        )?;
        let rows = stmt.query_map(params![workspace_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                FlowRunStatus::from_db_str(&r.get::<_, String>(1)?),
            ))
        })?;
        let mut map = std::collections::HashMap::new();
        for pair in rows {
            let (fid, st) = pair?;
            map.insert(fid, st);
        }
        Ok(map)
    }

    pub fn get_flow_run(&self, run_id: &str) -> Result<Option<FlowRunResult>, AppError> {
        let conn = self.lock()?;
        let raw: Option<String> = conn
            .query_row(
                "SELECT summary_json FROM flow_runs WHERE id = ?1",
                params![run_id],
                |r| r.get(0),
            )
            .optional()?;
        match raw {
            Some(json) => Ok(serde_json::from_str(&json).ok()),
            None => Ok(None),
        }
    }

    pub fn delete_flow_run(&self, run_id: &str) -> Result<(), AppError> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM flow_runs WHERE id = ?1", params![run_id])?;
        Ok(())
    }

    pub fn delete_flow_runs(&self, flow_id: &str) -> Result<(), AppError> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM flow_runs WHERE flow_id = ?1", params![flow_id])?;
        Ok(())
    }
}
