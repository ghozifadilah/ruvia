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

/// Highlights displayed inside the post-update "What's New" dialog.
pub const WHATS_NEW_HIGHLIGHTS: &[(&str, &str)] = &[
    (
        "Request Flow Builder (Visual Multi-Step API Workflows)",
        "Chain saved or custom requests on an interactive node canvas with conditional branching, assertions, variable extraction, and isolated per-run execution.",
    ),
    (
        "Flow-Local Request & Header Overrides",
        "Customize method, URL, headers, query params, auth, and body directly inside a Flow without modifying the original request in your Collection.",
    ),
    (
        "1-Click Variable & Assertion Picker from API Responses",
        "Explore responses in the interactive JSON Tree (+ Extract) or Headers tab and add variables or assertions with a single click.",
    ),
    (
        "Datasets, Iterations, Setup/Teardown & Live Debugger",
        "Run CSV/JSON datasets with strict per-row isolation, automatic Setup/Teardown cleanup with safety guards, JSON Schema & performance assertions, and breakpoint step-debugging.",
    ),
    (
        "Persistent Reports, Comparison & Native .ruviaflow Packages",
        "Search and compare Flow test reports side-by-side (A vs B), and share sanitized flows safely via native .ruviaflow export/import wizards.",
    ),
    (
        "Local STDIO MCP Server (32 Tools)",
        "Expanded with 9 Flow tools (`list_flows`, `get_flow`, `create_flow`, `update_flow`, `delete_flow`, `validate_flow`, `run_flow`, `list_flow_runs`, `get_flow_run`) and always-on secret redaction.",
    ),
];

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
