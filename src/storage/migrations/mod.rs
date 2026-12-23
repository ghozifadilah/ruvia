use std::fs;
use std::path::Path;

use chrono::Utc;
use rusqlite::Connection;
use tracing::info;

use crate::errors::AppError;

pub struct Migration {
    pub version: i64,
    pub name: &'static str,
    pub sql: &'static str,
}

pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "001_initial_schema",
        sql: include_str!("001_initial_schema.sql"),
    },
    Migration {
        version: 2,
        name: "002_favorites_and_pins",
        sql: include_str!("002_favorites_and_pins.sql"),
    },
    Migration {
        version: 3,
        name: "003_collection_sort_order",
        sql: include_str!("003_collection_sort_order.sql"),
    },
    Migration {
        version: 4,
        name: "004_mcp_activity_log",
        sql: include_str!("004_mcp_activity_log.sql"),
    },
    Migration {
        version: 5,
        name: "005_request_flows",
        sql: include_str!("005_request_flows.sql"),
    },
    Migration {
        version: 6,
        name: "006_flow_part2",
        sql: include_str!("006_flow_part2.sql"),
    },
];

/// Apply all pending SQLite schema migrations, backing up existing database files first.
pub fn run_migrations(conn: &Connection, db_path: Option<&Path>) -> Result<(), AppError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            applied_at TEXT NOT NULL
        );",
    )?;

    let current_version: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
        [],
        |row| row.get(0),
    )?;

    let pending: Vec<&Migration> = MIGRATIONS
        .iter()
        .filter(|m| m.version > current_version)
        .collect();

    if pending.is_empty() {
        return Ok(());
    }

    // Create a safety backup when upgrading an existing database (version > 0).
    if current_version > 0 {
        if let Some(path) = db_path {
            if path.exists() {
                let ts = Utc::now().format("%Y%m%d_%H%M%S");
                let backup_name = format!(
                    "{}.bak.{ts}",
                    path.file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("database.db")
                );
                let backup_path = path.with_file_name(backup_name);
                if let Err(e) = fs::copy(path, &backup_path) {
                    tracing::warn!("Could not back up database before migration: {e}");
                } else {
                    info!("Created pre-migration database backup at {:?}", backup_path);
                }
            }
        }
    }

    for migration in pending {
        info!(
            "Applying migration {}: {}",
            migration.version, migration.name
        );
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(migration.sql)?;
        tx.execute(
            "INSERT INTO schema_migrations (version, name, applied_at) VALUES (?1, ?2, ?3)",
            rusqlite::params![migration.version, migration.name, Utc::now().to_rfc3339()],
        )?;
        tx.commit()?;
    }

    Ok(())
}
