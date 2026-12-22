//! Centralized product identity and operational constants.
//! Edit these constants to rebrand the application from one place.

pub const APP_NAME: &str = "Ruvia";
pub const APP_TAGLINE: &str = "API Development Workspace";
pub const APP_ID: &str = "dev.ruvia.app";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const APP_QUALIFIER: &str = "dev";
pub const APP_ORGANIZATION: &str = "ruvia";
pub const APP_REPOSITORY_URL: &str = "https://github.com/ghozifadilah/ruvia";
pub const GITHUB_LATEST_RELEASE_API_URL: &str =
    "https://api.github.com/repos/ghozifadilah/ruvia/releases/latest";

/// Legacy identity constants kept solely for backward-compatible data migration.
pub const LEGACY_APP_NAME: &str = "RustAPI Studio";
pub const LEGACY_APP_ORGANIZATION: &str = "rustapi";
pub const LEGACY_DATABASE_FILENAME: &str = "rustapi_studio.db";

/// Maximum file size permitted during import (100 MiB).
pub const MAX_IMPORT_BYTES: u64 = 100 * 1024 * 1024;

/// Default HTTP request timeout in milliseconds.
pub const DEFAULT_TIMEOUT_MS: u64 = 30_000;

/// Default maximum redirects followed per request.
pub const DEFAULT_MAX_REDIRECTS: usize = 10;

/// Default maximum response body bytes buffered in memory (10 MiB).
pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 10 * 1024 * 1024;

/// Threshold above which per-frame syntax highlighting is bypassed to stay at 60 FPS.
pub const SYNTAX_HIGHLIGHT_MAX_BYTES: usize = 128 * 1024;

/// Default history retention window in days.
pub const DEFAULT_HISTORY_RETENTION_DAYS: u32 = 90;

/// Current native backup schema version.
pub const NATIVE_BACKUP_SCHEMA_VERSION: u32 = 1;

/// SQLite database filename within the data directory.
pub const DATABASE_FILENAME: &str = "ruvia.db";

/// Local encryption key filename within the data directory.
pub const MASTER_KEY_FILENAME: &str = "master.key";
