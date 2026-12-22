use std::fs;
use std::path::Path;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use rand::rngs::OsRng;
use rand::RngCore;

use crate::errors::AppError;

const ENC_PREFIX: &str = "enc:v1:";
const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 12;

/// Local AES-256-GCM secret store backed by a 32-byte random master key on disk.
///
/// Security model:
/// - Encrypts secret environment/global variable values and sensitive tokens before SQLite storage.
/// - Master key lives at `<data_dir>/master.key` with restricted permissions where supported.
/// - Values are prefixed with `enc:v1:` so unencrypted legacy strings are safely detected on read.
#[derive(Clone)]
pub struct SecretStore {
    key: [u8; KEY_LEN],
}

impl SecretStore {
    /// Load an existing master key from `key_path`, or generate and persist a new one.
    pub fn load_or_create(key_path: &Path) -> Result<Self, AppError> {
        if key_path.exists() {
            let encoded = fs::read_to_string(key_path)
                .map_err(|e| AppError::Crypto(format!("failed to read master key: {e}")))?;
            let bytes = BASE64
                .decode(encoded.trim())
                .map_err(|e| AppError::Crypto(format!("invalid master key encoding: {e}")))?;
            if bytes.len() != KEY_LEN {
                return Err(AppError::Crypto(format!(
                    "expected {KEY_LEN}-byte master key, found {} bytes",
                    bytes.len()
                )));
            }
            let mut key = [0u8; KEY_LEN];
            key.copy_from_slice(&bytes);
            return Ok(Self { key });
        }

        if let Some(parent) = key_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| AppError::Crypto(format!("failed to create key directory: {e}")))?;
        }
        let mut key = [0u8; KEY_LEN];
        OsRng.fill_bytes(&mut key);
        let encoded = BASE64.encode(key);
        fs::write(key_path, encoded)
            .map_err(|e| AppError::Crypto(format!("failed to persist master key: {e}")))?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(key_path, fs::Permissions::from_mode(0o600));
        }

        Ok(Self { key })
    }

    /// Create an ephemeral in-memory secret store (intended for tests and in-memory DBs).
    pub fn ephemeral() -> Self {
        let mut key = [0u8; KEY_LEN];
        OsRng.fill_bytes(&mut key);
        Self { key }
    }

    /// Encrypt plaintext into `enc:v1:<base64(nonce || ciphertext)>`.
    pub fn encrypt(&self, plaintext: &str) -> Result<String, AppError> {
        if plaintext.is_empty() {
            return Ok(String::new());
        }
        if plaintext.starts_with(ENC_PREFIX) {
            return Ok(plaintext.to_string());
        }
        let cipher = Aes256Gcm::new_from_slice(&self.key)
            .map_err(|e| AppError::Crypto(format!("cipher init failed: {e}")))?;
        let mut nonce_bytes = [0u8; NONCE_LEN];
        OsRng.fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ciphertext = cipher
            .encrypt(nonce, plaintext.as_bytes())
            .map_err(|e| AppError::Crypto(format!("encryption failed: {e}")))?;
        let mut payload = Vec::with_capacity(NONCE_LEN + ciphertext.len());
        payload.extend_from_slice(&nonce_bytes);
        payload.extend_from_slice(&ciphertext);
        Ok(format!("{ENC_PREFIX}{}", BASE64.encode(payload)))
    }

    /// Decrypt an `enc:v1:` payload. Unprefixed values are returned as-is for migration safety.
    pub fn decrypt(&self, stored: &str) -> Result<String, AppError> {
        let Some(encoded) = stored.strip_prefix(ENC_PREFIX) else {
            return Ok(stored.to_string());
        };
        let payload = BASE64
            .decode(encoded)
            .map_err(|e| AppError::Crypto(format!("invalid ciphertext encoding: {e}")))?;
        if payload.len() <= NONCE_LEN {
            return Err(AppError::Crypto("ciphertext payload too short".to_string()));
        }
        let (nonce_bytes, ciphertext) = payload.split_at(NONCE_LEN);
        let cipher = Aes256Gcm::new_from_slice(&self.key)
            .map_err(|e| AppError::Crypto(format!("cipher init failed: {e}")))?;
        let nonce = Nonce::from_slice(nonce_bytes);
        let plaintext = cipher.decrypt(nonce, ciphertext).map_err(|_| {
            AppError::Crypto("decryption failed (wrong key or tampered data)".to_string())
        })?;
        String::from_utf8(plaintext)
            .map_err(|e| AppError::Crypto(format!("decrypted secret is not valid UTF-8: {e}")))
    }

    pub fn is_encrypted(value: &str) -> bool {
        value.starts_with(ENC_PREFIX)
    }
}

/// Mask a secret value for UI display and logging without revealing length beyond a clean stub.
pub fn mask_secret(value: &str) -> String {
    if value.is_empty() {
        String::new()
    } else {
        "••••••••".to_string()
    }
}

/// Returns true if an HTTP header name commonly carries credentials or session tokens.
pub fn is_sensitive_header(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "authorization"
            | "proxy-authorization"
            | "cookie"
            | "set-cookie"
            | "x-api-key"
            | "api-key"
            | "x-auth-token"
            | "x-access-token"
            | "x-csrf-token"
            | "x-xsrf-token"
    )
}

/// Redact sensitive header values for logs, history, and diagnostic exports.
pub fn redact_headers(headers: &[(String, String)]) -> Vec<(String, String)> {
    headers
        .iter()
        .map(|(k, v)| {
            if is_sensitive_header(k) {
                (k.clone(), "[REDACTED]".to_string())
            } else {
                (k.clone(), v.clone())
            }
        })
        .collect()
}

/// Strip known secret values from diagnostic text before display or logging.
pub fn redact_diagnostics(text: &str, secrets: &[String]) -> String {
    let mut out = text.to_string();
    for secret in secrets {
        if secret.len() >= 4 {
            out = out.replace(secret, "[REDACTED]");
        }
    }
    out
}
