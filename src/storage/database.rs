use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rusqlite::Connection;
use tracing::{info, warn};

use crate::config::{
    APP_NAME, APP_ORGANIZATION, APP_QUALIFIER, DATABASE_FILENAME, LEGACY_APP_NAME,
    LEGACY_APP_ORGANIZATION, LEGACY_DATABASE_FILENAME, MASTER_KEY_FILENAME,
};
use crate::core::collection::Workspace;
use crate::errors::AppError;
use crate::security::SecretStore;
use crate::storage::migrations::run_migrations;
use crate::storage::repositories::Repository;

/// Handle to the local SQLite database and encrypted secret store.
#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
    secrets: SecretStore,
    data_dir: Option<PathBuf>,
    db_path: Option<PathBuf>,
}

impl Database {
    /// Resolve the default OS-appropriate local data directory for Ruvia.
    ///
    /// Backward compatibility: if the Ruvia data directory does not yet contain a database
    /// and a legacy `RustAPI Studio` database exists, copies the legacy database and master key
    /// into the Ruvia directory (leaving the legacy files intact as a backup), or falls back to
    /// the legacy directory if copying fails.
    pub fn default_data_dir() -> Result<PathBuf, AppError> {
        // Support portable mode if a `portable.flag` exists next to the executable.
        if let Ok(exe_path) = std::env::current_exe() {
            if let Some(exe_dir) = exe_path.parent() {
                if exe_dir.join("portable.flag").exists() {
                    return Ok(exe_dir.join("data"));
                }
            }
        }
        let proj = directories::ProjectDirs::from(APP_QUALIFIER, APP_ORGANIZATION, APP_NAME)
            .ok_or_else(|| AppError::Io("Could not determine OS data directory".to_string()))?;
        let ruvia_dir = proj.data_local_dir().to_path_buf();

        let ruvia_has_db = ruvia_dir.join(DATABASE_FILENAME).exists()
            || ruvia_dir.join(LEGACY_DATABASE_FILENAME).exists();
        if !ruvia_has_db {
            if let Some(legacy_proj) = directories::ProjectDirs::from(
                APP_QUALIFIER,
                LEGACY_APP_ORGANIZATION,
                LEGACY_APP_NAME,
            ) {
                let legacy_dir = legacy_proj.data_local_dir();
                let legacy_db = legacy_dir.join(LEGACY_DATABASE_FILENAME);
                if legacy_db.exists() {
                    match Self::copy_legacy_data(legacy_dir, &ruvia_dir) {
                        Ok(()) => {
                            info!(
                                "Migrated legacy database from {:?} to {:?} (originals kept intact)",
                                legacy_dir, ruvia_dir
                            );
                        }
                        Err(e) => {
                            warn!(
                                "Could not copy legacy data to {:?} ({e}); falling back to legacy directory {:?}",
                                ruvia_dir, legacy_dir
                            );
                            return Ok(legacy_dir.to_path_buf());
                        }
                    }
                }
            }
        }

        Ok(ruvia_dir)
    }

    fn copy_legacy_data(legacy_dir: &Path, target_dir: &Path) -> Result<(), AppError> {
        fs::create_dir_all(target_dir)?;
        let src_db = legacy_dir.join(LEGACY_DATABASE_FILENAME);
        let dst_db = target_dir.join(DATABASE_FILENAME);
        if src_db.exists() && !dst_db.exists() {
            fs::copy(&src_db, &dst_db)?;
        }
        // Copy WAL/SHM sidecars if present so uncheckpointed writes are preserved.
        for suffix in ["-wal", "-shm"] {
            let sidecar_src = legacy_dir.join(format!("{LEGACY_DATABASE_FILENAME}{suffix}"));
            let sidecar_dst = target_dir.join(format!("{DATABASE_FILENAME}{suffix}"));
            if sidecar_src.exists() && !sidecar_dst.exists() {
                let _ = fs::copy(&sidecar_src, &sidecar_dst);
            }
        }
        let src_key = legacy_dir.join(MASTER_KEY_FILENAME);
        let dst_key = target_dir.join(MASTER_KEY_FILENAME);
        if src_key.exists() && !dst_key.exists() {
            fs::copy(&src_key, &dst_key)?;
        }
        Ok(())
    }

    /// Open (or create) the persistent SQLite database at the resolved data directory.
    pub fn open_default() -> Result<Self, AppError> {
        let dir = Self::default_data_dir()?;
        Self::open_in_dir(&dir)
    }

    /// Open (or create) the database and master key inside `data_dir`.
    /// Prefers `ruvia.db`; if absent and legacy `rustapi_studio.db` exists, opens it in place.
    pub fn open_in_dir(data_dir: &Path) -> Result<Self, AppError> {
        fs::create_dir_all(data_dir)?;
        let new_db_path = data_dir.join(DATABASE_FILENAME);
        let legacy_db_path = data_dir.join(LEGACY_DATABASE_FILENAME);
        let db_path = if new_db_path.exists() {
            new_db_path
        } else if legacy_db_path.exists() {
            info!(
                "Opening existing legacy database {:?} in place for backward compatibility",
                legacy_db_path
            );
            legacy_db_path
        } else {
            new_db_path
        };

        let key_path = data_dir.join(MASTER_KEY_FILENAME);
        let secrets = SecretStore::load_or_create(&key_path)?;
        let conn = Connection::open(&db_path)?;
        Self::configure_and_init(&conn, Some(&db_path))?;
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
            secrets,
            data_dir: Some(data_dir.to_path_buf()),
            db_path: Some(db_path),
        };
        db.ensure_default_workspace()?;
        Ok(db)
    }

    /// Open an isolated in-memory database (intended for tests).
    pub fn open_in_memory() -> Result<Self, AppError> {
        let conn = Connection::open_in_memory()?;
        Self::configure_and_init(&conn, None)?;
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
            secrets: SecretStore::ephemeral(),
            data_dir: None,
            db_path: None,
        };
        db.ensure_default_workspace()?;
        Ok(db)
    }

    fn configure_and_init(conn: &Connection, db_path: Option<&Path>) -> Result<(), AppError> {
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = WAL;
             PRAGMA busy_timeout = 5000;",
        )?;
        run_migrations(conn, db_path)
    }

    fn ensure_default_workspace(&self) -> Result<(), AppError> {
        let repo = self.repo();
        if repo.list_workspaces()?.is_empty() {
            let mut ws = Workspace::new("Personal Workspace");
            ws.description = "Default local workspace".to_string();
            repo.create_workspace(&ws)?;
        }
        Ok(())
    }

    pub fn repo(&self) -> Repository {
        Repository::new(self.conn.clone(), self.secrets.clone())
    }

    pub fn data_dir(&self) -> Option<&Path> {
        self.data_dir.as_deref()
    }

    pub fn db_path(&self) -> Option<&Path> {
        self.db_path.as_deref()
    }

    pub fn secrets(&self) -> &SecretStore {
        &self.secrets
    }
}
