use serde::{Deserialize, Serialize};

use crate::config::{
    DEFAULT_HISTORY_RETENTION_DAYS, DEFAULT_MAX_REDIRECTS, DEFAULT_MAX_RESPONSE_BYTES,
    DEFAULT_TIMEOUT_MS,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
    System,
}

impl ThemeMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
            Self::System => "System",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SplitOrientation {
    /// Request editor on the left, response panel on the right.
    #[default]
    Horizontal,
    /// Request editor on top, response panel on the bottom.
    Vertical,
}

impl SplitOrientation {
    pub fn label(self) -> &'static str {
        match self {
            Self::Horizontal => "Side-by-side",
            Self::Vertical => "Stacked",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ProxySettings {
    pub enabled: bool,
    pub url: String,
    pub bypass: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct McpPermissions {
    pub read: bool,
    pub create: bool,
    pub edit: bool,
    pub execute: bool,
    pub delete: bool,
}

impl Default for McpPermissions {
    fn default() -> Self {
        Self {
            read: true,
            create: false,
            edit: false,
            execute: false,
            delete: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum McpConfirmationPolicy {
    #[default]
    AlwaysAsk,
    AllowSafeMethods,
    AllowAll,
}

impl McpConfirmationPolicy {
    pub fn label(self) -> &'static str {
        match self {
            Self::AlwaysAsk => "Always confirm",
            Self::AllowSafeMethods => "Auto-allow GET / HEAD / OPTIONS",
            Self::AllowAll => "Auto-allow all methods",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct McpSettings {
    pub enabled: bool,
    pub permissions: McpPermissions,
    pub confirmation_policy: McpConfirmationPolicy,
    pub allow_private_networks: bool,
    pub max_response_bytes: usize,
    pub default_timeout_ms: u64,
}

impl Default for McpSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            permissions: McpPermissions::default(),
            confirmation_policy: McpConfirmationPolicy::default(),
            allow_private_networks: false,
            max_response_bytes: 65_536,
            default_timeout_ms: DEFAULT_TIMEOUT_MS,
        }
    }
}

fn default_sidebar_width() -> f32 {
    270.0
}

fn default_split_ratio() -> f32 {
    0.50
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub theme: ThemeMode,
    pub split_orientation: SplitOrientation,
    #[serde(default = "default_sidebar_width")]
    pub sidebar_width: f32,
    #[serde(default = "default_split_ratio")]
    pub split_ratio: f32,
    pub default_timeout_ms: u64,
    pub follow_redirects: bool,
    pub max_redirects: usize,
    pub verify_tls: bool,
    pub record_history: bool,
    pub history_retention_days: u32,
    pub persist_sensitive_history: bool,
    pub max_response_bytes: usize,
    pub proxy: ProxySettings,
    #[serde(default)]
    pub mcp: McpSettings,
    #[serde(default)]
    pub active_workspace_id: Option<String>,
    pub active_environment_id: Option<String>,
    #[serde(default)]
    pub last_seen_version: Option<String>,
    #[serde(default)]
    pub pending_whats_new_notes: Option<String>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Dark,
            split_orientation: SplitOrientation::Horizontal,
            sidebar_width: default_sidebar_width(),
            split_ratio: default_split_ratio(),
            default_timeout_ms: DEFAULT_TIMEOUT_MS,
            follow_redirects: true,
            max_redirects: DEFAULT_MAX_REDIRECTS,
            verify_tls: true,
            record_history: true,
            history_retention_days: DEFAULT_HISTORY_RETENTION_DAYS,
            persist_sensitive_history: false,
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            proxy: ProxySettings::default(),
            mcp: McpSettings::default(),
            active_workspace_id: None,
            active_environment_id: None,
            last_seen_version: None,
            pending_whats_new_notes: None,
        }
    }
}
