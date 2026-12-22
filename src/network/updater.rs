use std::time::Duration;

use reqwest::header::{ACCEPT, USER_AGENT};
use reqwest::Client;
use serde::Deserialize;

use crate::errors::AppError;
use crate::network::proxy::build_proxy;
use crate::settings::ProxySettings;

const MAX_NOTES_PREVIEW_CHARS: usize = 280;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub is_prerelease: bool,
}

/// Parse a semantic version string such as `0.1.0`, `v0.2.3`, or `v1.0.0-beta.1+build`.
pub fn parse_semver(raw: &str) -> Option<SemVer> {
    let trimmed = raw.trim();
    let without_v = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let without_build = without_v.split('+').next().unwrap_or(without_v);
    let (core, is_prerelease) = match without_build.split_once('-') {
        Some((c, pre)) => (c, !pre.trim().is_empty()),
        None => (without_build, false),
    };
    let mut parts = core.split('.');
    let major: u64 = parts.next()?.parse().ok()?;
    let minor: u64 = parts.next()?.parse().ok()?;
    let patch: u64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(SemVer {
        major,
        minor,
        patch,
        is_prerelease,
    })
}

/// Returns `true` when `latest` is strictly newer than `current`.
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    let (Some(cur), Some(lat)) = (parse_semver(current), parse_semver(latest)) else {
        return false;
    };
    let cur_tuple = (cur.major, cur.minor, cur.patch);
    let lat_tuple = (lat.major, lat.minor, lat.patch);
    if lat_tuple != cur_tuple {
        lat_tuple > cur_tuple
    } else {
        // Stable release is newer than a prerelease of the same version.
        cur.is_prerelease && !lat.is_prerelease
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheckResult {
    UpToDate {
        current_version: String,
        latest_version: String,
        release_url: String,
    },
    UpdateAvailable {
        current_version: String,
        latest_version: String,
        release_name: String,
        release_url: String,
        download_url: String,
        download_label: String,
        published_at: Option<String>,
        notes_preview: String,
    },
}

#[derive(Debug, Deserialize)]
struct GithubReleaseDto {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    html_url: String,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<GithubAssetDto>,
}

#[derive(Debug, Deserialize)]
struct GithubAssetDto {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

fn sanitize_http_url(raw: &str) -> Option<String> {
    let parsed = url::Url::parse(raw.trim()).ok()?;
    if matches!(parsed.scheme(), "https" | "http") {
        Some(parsed.to_string())
    } else {
        None
    }
}

fn format_notes_preview(raw: &str) -> String {
    let collapsed = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if collapsed.chars().count() <= MAX_NOTES_PREVIEW_CHARS {
        collapsed
    } else {
        let mut out: String = collapsed
            .chars()
            .take(MAX_NOTES_PREVIEW_CHARS - 3)
            .collect();
        out.push_str("...");
        out
    }
}

fn pick_download_asset(
    assets: &[GithubAssetDto],
    target_os: &str,
    fallback_release_url: &str,
) -> (String, String) {
    let find_valid = |pred: &dyn Fn(&str) -> bool| -> Option<(&GithubAssetDto, String)> {
        assets.iter().find_map(|a| {
            let lower = a.name.to_ascii_lowercase();
            if pred(&lower) {
                sanitize_http_url(&a.browser_download_url).map(|url| (a, url))
            } else {
                None
            }
        })
    };

    let chosen = match target_os {
        "windows" => find_valid(&|n| n.ends_with(".exe") && n.contains("setup"))
            .or_else(|| find_valid(&|n| n.contains("win64-portable") && n.ends_with(".zip"))),
        "linux" => find_valid(&|n| n.contains("linux") && n.ends_with(".tar.gz")),
        "macos" => {
            find_valid(&|n| n.ends_with(".dmg")).or_else(|| find_valid(&|n| n.contains("macos")))
        }
        _ => None,
    };

    match chosen {
        Some((asset, url)) => {
            let label = if asset.size > 0 {
                format!(
                    "Download {} ({:.1} MB)",
                    asset.name,
                    asset.size as f64 / (1024.0 * 1024.0)
                )
            } else {
                format!("Download {}", asset.name)
            };
            (url, label)
        }
        None => (
            fallback_release_url.to_string(),
            "Open GitHub Release".to_string(),
        ),
    }
}

/// Parse a GitHub Releases `/releases/latest` JSON payload into an `UpdateCheckResult`.
pub fn parse_github_release_json(
    current_version: &str,
    body: &str,
    target_os: &str,
) -> Result<UpdateCheckResult, AppError> {
    let dto: GithubReleaseDto = serde_json::from_str(body)
        .map_err(|e| AppError::InvalidJson(format!("invalid GitHub release payload: {e}")))?;

    let release_url = sanitize_http_url(&dto.html_url).ok_or_else(|| {
        AppError::InvalidUrl("GitHub release URL uses an unsupported scheme".to_string())
    })?;

    let latest_clean = dto
        .tag_name
        .trim()
        .strip_prefix('v')
        .or_else(|| dto.tag_name.trim().strip_prefix('V'))
        .unwrap_or(dto.tag_name.trim())
        .to_string();

    if parse_semver(&dto.tag_name).is_none() {
        return Err(AppError::Validation(format!(
            "Latest release tag '{}' is not a valid semantic version",
            dto.tag_name
        )));
    }

    let current_clean = current_version
        .trim()
        .strip_prefix('v')
        .or_else(|| current_version.trim().strip_prefix('V'))
        .unwrap_or(current_version.trim())
        .to_string();

    if is_newer_version(&current_clean, &dto.tag_name) {
        let (download_url, download_label) =
            pick_download_asset(&dto.assets, target_os, &release_url);
        let release_name = dto
            .name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("v{latest_clean}"));
        let notes_preview = dto
            .body
            .as_deref()
            .map(format_notes_preview)
            .unwrap_or_default();
        Ok(UpdateCheckResult::UpdateAvailable {
            current_version: current_clean,
            latest_version: latest_clean,
            release_name,
            release_url,
            download_url,
            download_label,
            published_at: dto.published_at,
            notes_preview,
        })
    } else {
        Ok(UpdateCheckResult::UpToDate {
            current_version: current_clean,
            latest_version: latest_clean,
            release_url,
        })
    }
}

/// Perform an explicit, privacy-respecting update check against GitHub Releases.
pub async fn check_for_updates(
    api_url: &str,
    current_version: &str,
    proxy: &ProxySettings,
) -> Result<UpdateCheckResult, AppError> {
    let mut builder = Client::builder().timeout(Duration::from_secs(10));
    if let Some(p) = build_proxy(proxy)? {
        builder = builder.proxy(p);
    }
    let client = builder
        .build()
        .map_err(|e| AppError::HttpError(format!("failed to build update client: {e}")))?;

    let resp = client
        .get(api_url)
        .header(ACCEPT, "application/vnd.github+json")
        .header(USER_AGENT, format!("Ruvia/{current_version}"))
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                AppError::Timeout(10_000)
            } else {
                AppError::HttpError(format!("could not reach GitHub Releases: {e}"))
            }
        })?;

    let status = resp.status();
    if status.as_u16() == 404 {
        return Err(AppError::NotFound(
            "No releases have been published yet.".to_string(),
        ));
    }
    if matches!(status.as_u16(), 403 | 429) {
        return Err(AppError::HttpError(
            "GitHub API rate limit reached. Try again later or open Releases directly.".to_string(),
        ));
    }
    if !status.is_success() {
        return Err(AppError::HttpError(format!(
            "GitHub Releases returned HTTP {}",
            status.as_u16()
        )));
    }

    let text = resp
        .text()
        .await
        .map_err(|e| AppError::HttpError(format!("failed to read release response: {e}")))?;

    parse_github_release_json(current_version, &text, std::env::consts::OS)
}
