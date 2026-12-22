use reqwest::Proxy;

use crate::errors::AppError;
use crate::settings::ProxySettings;

/// Build a `reqwest::Proxy` from user proxy settings when enabled.
pub fn build_proxy(settings: &ProxySettings) -> Result<Option<Proxy>, AppError> {
    if !settings.enabled {
        return Ok(None);
    }
    let url = settings.url.trim();
    if url.is_empty() {
        return Err(AppError::ProxyError(
            "Proxy is enabled, but the proxy URL is empty".to_string(),
        ));
    }
    let mut proxy = Proxy::all(url)
        .map_err(|e| AppError::ProxyError(format!("invalid proxy URL '{url}': {e}")))?;
    if !settings.bypass.trim().is_empty() {
        proxy = proxy.no_proxy(reqwest::NoProxy::from_string(settings.bypass.trim()));
    }
    Ok(Some(proxy))
}
