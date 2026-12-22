use thiserror::Error;

/// Unified application error type with actionable user messaging and technical details.
#[derive(Debug, Error)]
pub enum AppError {
    #[error("Invalid URL: {0}")]
    InvalidUrl(String),

    #[error("DNS resolution failed: {0}")]
    DnsFailure(String),

    #[error("Connection refused: {0}")]
    ConnectionRefused(String),

    #[error("Request timed out after {0} ms")]
    Timeout(u64),

    #[error("TLS/certificate error: {0}")]
    TlsError(String),

    #[error("Proxy error: {0}")]
    ProxyError(String),

    #[error("Redirect limit reached ({0} redirects)")]
    RedirectLimit(usize),

    #[error("Request was cancelled")]
    Cancelled,

    #[error("HTTP error: {0}")]
    HttpError(String),

    #[error("Invalid JSON: {0}")]
    InvalidJson(String),

    #[error("Unsupported import/export format: {0}")]
    UnsupportedFormat(String),

    #[error("Corrupt or malformed import data: {0}")]
    CorruptImport(String),

    #[error(
        "Import file exceeds maximum allowed size ({max_bytes} bytes, got {actual_bytes} bytes)"
    )]
    ImportTooLarge { max_bytes: u64, actual_bytes: u64 },

    #[error("Database error: {0}")]
    Database(String),

    #[error("File I/O error: {0}")]
    Io(String),

    #[error("Encryption error: {0}")]
    Crypto(String),

    #[error("Validation error: {0}")]
    Validation(String),

    #[error("Not found: {0}")]
    NotFound(String),

    #[error("Blocked by security policy: {0}")]
    PolicyBlocked(String),
}

impl AppError {
    /// Actionable human-readable message suitable for display in UI alerts/banners.
    pub fn user_message(&self) -> String {
        match self {
            Self::InvalidUrl(msg) => {
                format!("The request URL is invalid ({msg}). Check the scheme (http:// or https://) and variable values.")
            }
            Self::DnsFailure(msg) => {
                format!("Could not resolve host ({msg}). Check the domain spelling, VPN, or internet connection.")
            }
            Self::ConnectionRefused(msg) => {
                format!("The server refused the connection ({msg}). Make sure the target service is running and the port is correct.")
            }
            Self::Timeout(ms) => {
                format!("The request timed out after {ms} ms. Increase the timeout in Request Settings or check server responsiveness.")
            }
            Self::TlsError(msg) => {
                format!("TLS certificate validation failed ({msg}). Check the server certificate or temporarily disable verification in Settings for local development.")
            }
            Self::ProxyError(msg) => {
                format!("Could not connect through the configured proxy ({msg}). Review Proxy settings.")
            }
            Self::RedirectLimit(n) => {
                format!("Stopped after following {n} redirects. Check for redirect loops or raise Max Redirects in Settings.")
            }
            Self::Cancelled => "The request was cancelled.".to_string(),
            Self::HttpError(msg) => format!("HTTP transport error: {msg}."),
            Self::InvalidJson(msg) => {
                format!("Invalid JSON syntax: {msg}. Fix the highlighted position before sending or formatting.")
            }
            Self::UnsupportedFormat(msg) => {
                format!("Unsupported format: {msg}. Supported formats include HAR, Postman v2.1, OpenAPI 3.x, cURL, and Ruvia backup.")
            }
            Self::CorruptImport(msg) => {
                format!("Could not parse import data: {msg}. Verify the file is complete and not truncated.")
            }
            Self::ImportTooLarge {
                max_bytes,
                actual_bytes,
            } => {
                let max_mb = *max_bytes as f64 / (1024.0 * 1024.0);
                let actual_mb = *actual_bytes as f64 / (1024.0 * 1024.0);
                format!("Import file is too large ({actual_mb:.1} MB). The safety limit is {max_mb:.0} MB.")
            }
            Self::Database(msg) => {
                format!("Local storage error: {msg}. Check disk space and permissions for the data directory.")
            }
            Self::Io(msg) => format!("File operation failed: {msg}."),
            Self::Crypto(msg) => {
                format!("Secret encryption error: {msg}. Verify that master.key is accessible and unmodified.")
            }
            Self::Validation(msg) => format!("Validation error: {msg}"),
            Self::NotFound(msg) => format!("Item not found: {msg}"),
            Self::PolicyBlocked(msg) => format!("Blocked by security policy: {msg}"),
        }
    }

    /// Detailed diagnostic string for expandable technical views.
    pub fn technical_details(&self) -> String {
        format!("{self:?}")
    }
}

impl From<std::io::Error> for AppError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err.to_string())
    }
}

impl From<rusqlite::Error> for AppError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Database(err.to_string())
    }
}

impl From<serde_json::Error> for AppError {
    fn from(err: serde_json::Error) -> Self {
        Self::InvalidJson(err.to_string())
    }
}
