pub mod network_guard;
pub mod policy;
pub mod redaction;
pub mod server;
pub mod service;
pub mod tools;

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";
pub const MCP_SERVER_NAME: &str = "ruvia";
pub const MCP_BINARY_NAME: &str = if cfg!(windows) {
    "ruvia-mcp.exe"
} else {
    "ruvia-mcp"
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum McpActivityStatus {
    Ok,
    Denied,
    ConfirmationRequired,
    Error,
    Cancelled,
}

impl McpActivityStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "OK",
            Self::Denied => "DENIED",
            Self::ConfirmationRequired => "CONFIRM",
            Self::Error => "ERROR",
            Self::Cancelled => "CANCELLED",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpActivityEntry {
    pub id: String,
    pub timestamp: DateTime<Utc>,
    pub tool_name: String,
    pub status: String,
    pub summary: String,
    pub duration_ms: u64,
}

impl McpActivityEntry {
    pub fn new(
        tool_name: impl Into<String>,
        status: McpActivityStatus,
        summary: impl Into<String>,
        duration_ms: u64,
    ) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            timestamp: Utc::now(),
            tool_name: tool_name.into(),
            status: status.as_str().to_string(),
            summary: summary.into(),
            duration_ms,
        }
    }
}

/// Resolve the expected path to the companion `ruvia-mcp` STDIO binary.
pub fn resolve_mcp_binary_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = dir.join(MCP_BINARY_NAME);
            if candidate.exists() {
                return candidate;
            }
            // In dev/test runs, `current_exe()` might live under `target/debug/deps/`.
            if let Some(parent) = dir.parent() {
                let sibling = parent.join(MCP_BINARY_NAME);
                if sibling.exists() {
                    return sibling;
                }
            }
            return candidate;
        }
    }
    PathBuf::from(MCP_BINARY_NAME)
}

/// Generate a ready-to-paste `mcpServers` JSON snippet for AI clients (Claude Desktop, Cursor, etc.).
pub fn generate_mcp_client_config(binary_path: &Path) -> String {
    let command = binary_path.display().to_string();
    let cfg = serde_json::json!({
        "mcpServers": {
            "ruvia": {
                "command": command,
                "args": []
            }
        }
    });
    serde_json::to_string_pretty(&cfg).unwrap_or_else(|_| "{}".to_string())
}
