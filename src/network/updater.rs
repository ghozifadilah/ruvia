use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use reqwest::header::{ACCEPT, USER_AGENT};
use reqwest::Client;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::sync::oneshot;

use crate::errors::AppError;
use crate::network::proxy::build_proxy;
use crate::settings::ProxySettings;

const MAX_NOTES_PREVIEW_CHARS: usize = 280;
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(100);
const PROGRESS_EMIT_BYTES: u64 = 64 * 1024;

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

/// Detect whether the running executable is a portable installation (`portable.flag` beside exe).
pub fn is_portable_install() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("portable.flag").exists()))
        .unwrap_or(false)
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
        asset_name: Option<String>,
        asset_size: u64,
        checksums_url: Option<String>,
        published_at: Option<String>,
        notes_preview: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedUpdate {
    pub version: String,
    pub asset_name: String,
    pub file_path: PathBuf,
    pub sha256_hex: String,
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

fn validate_asset_filename(name: &str) -> Result<(), AppError> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.chars().any(char::is_control)
    {
        return Err(AppError::Validation(format!(
            "Invalid update asset filename '{name}'"
        )));
    }
    Ok(())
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

pub fn format_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Parse a `SHA256SUMS.txt` file and return the lowercase 64-char hex digest for `target_filename`.
pub fn parse_sha256sums(text: &str, target_filename: &str) -> Option<String> {
    let wanted = target_filename.trim();
    if wanted.is_empty() {
        return None;
    }
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let hash = parts.next()?.trim();
        let rest = parts.next()?.trim().trim_start_matches('*');
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let base = rest.rsplit(['/', '\\']).next().unwrap_or(rest).trim();
        if rest == wanted || base == wanted {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn pick_download_asset(
    assets: &[GithubAssetDto],
    target_os: &str,
    is_portable: bool,
    fallback_release_url: &str,
) -> (String, String, Option<String>, u64) {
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
        "windows" => {
            if is_portable {
                find_valid(&|n| n.contains("win64-portable") && n.ends_with(".zip"))
                    .or_else(|| find_valid(&|n| n.ends_with(".exe") && n.contains("setup")))
            } else {
                find_valid(&|n| n.ends_with(".exe") && n.contains("setup")).or_else(|| {
                    find_valid(&|n| n.contains("win64-portable") && n.ends_with(".zip"))
                })
            }
        }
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
            (url, label, Some(asset.name.clone()), asset.size)
        }
        None => (
            fallback_release_url.to_string(),
            "Open GitHub Release".to_string(),
            None,
            0,
        ),
    }
}

/// Parse a GitHub Releases `/releases/latest` JSON payload assuming standard (non-portable) install.
pub fn parse_github_release_json(
    current_version: &str,
    body: &str,
    target_os: &str,
) -> Result<UpdateCheckResult, AppError> {
    parse_github_release_json_for(current_version, body, target_os, false)
}

/// Parse a GitHub Releases `/releases/latest` JSON payload for the given OS and install mode.
pub fn parse_github_release_json_for(
    current_version: &str,
    body: &str,
    target_os: &str,
    is_portable: bool,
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
        let (download_url, download_label, asset_name, asset_size) =
            pick_download_asset(&dto.assets, target_os, is_portable, &release_url);
        let checksums_url = dto.assets.iter().find_map(|a| {
            if a.name.eq_ignore_ascii_case("SHA256SUMS.txt") {
                sanitize_http_url(&a.browser_download_url)
            } else {
                None
            }
        });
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
            asset_name,
            asset_size,
            checksums_url,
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

    parse_github_release_json_for(
        current_version,
        &text,
        std::env::consts::OS,
        is_portable_install(),
    )
}

/// Download an update asset and `SHA256SUMS.txt`, streaming directly to a temp directory while
/// verifying SHA-256 integrity. Deletes partial or mismatched files automatically.
#[allow(clippy::too_many_arguments)]
pub async fn download_and_verify_update<F>(
    version: &str,
    asset_name: &str,
    download_url: &str,
    checksums_url: &str,
    expected_size: u64,
    proxy: &ProxySettings,
    cancel_rx: oneshot::Receiver<()>,
    on_progress: F,
) -> Result<VerifiedUpdate, AppError>
where
    F: Fn(u64, Option<u64>) + Send + 'static,
{
    validate_asset_filename(asset_name)?;
    let safe_version: String = version
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    if safe_version.is_empty() {
        return Err(AppError::Validation("Invalid update version".to_string()));
    }

    let safe_dl_url = sanitize_http_url(download_url).ok_or_else(|| {
        AppError::InvalidUrl("Update download URL uses an unsupported scheme".to_string())
    })?;
    let safe_sum_url = sanitize_http_url(checksums_url).ok_or_else(|| {
        AppError::InvalidUrl("SHA256SUMS URL uses an unsupported scheme".to_string())
    })?;

    let mut builder = Client::builder().timeout(Duration::from_secs(300));
    if let Some(p) = build_proxy(proxy)? {
        builder = builder.proxy(p);
    }
    let client = builder
        .build()
        .map_err(|e| AppError::HttpError(format!("failed to build download client: {e}")))?;

    let temp_dir = std::env::temp_dir().join(format!("ruvia-update-{safe_version}"));
    let _ = fs::create_dir_all(&temp_dir);
    let dest_path = temp_dir.join(asset_name);

    let work = async {
        // Fetch and parse SHA256SUMS.txt first so we never accept unverified bytes.
        let sum_resp = client
            .get(&safe_sum_url)
            .header(USER_AGENT, format!("Ruvia/{version}"))
            .send()
            .await
            .map_err(|e| AppError::HttpError(format!("failed to fetch SHA256SUMS.txt: {e}")))?;
        if !sum_resp.status().is_success() {
            return Err(AppError::HttpError(format!(
                "SHA256SUMS.txt returned HTTP {}",
                sum_resp.status().as_u16()
            )));
        }
        let sum_text = sum_resp
            .text()
            .await
            .map_err(|e| AppError::HttpError(format!("failed to read SHA256SUMS.txt: {e}")))?;
        let expected_sha = parse_sha256sums(&sum_text, asset_name).ok_or_else(|| {
            AppError::Validation(format!(
                "SHA-256 entry for '{asset_name}' was not found in SHA256SUMS.txt"
            ))
        })?;

        let resp = client
            .get(&safe_dl_url)
            .header(USER_AGENT, format!("Ruvia/{version}"))
            .send()
            .await
            .map_err(|e| AppError::HttpError(format!("failed to download update: {e}")))?;
        if !resp.status().is_success() {
            return Err(AppError::HttpError(format!(
                "Update download returned HTTP {}",
                resp.status().as_u16()
            )));
        }
        let total = resp
            .content_length()
            .or((expected_size > 0).then_some(expected_size));

        let mut file = tokio::fs::File::create(&dest_path)
            .await
            .map_err(|e| AppError::Io(format!("failed to create update temp file: {e}")))?;
        let mut hasher = Sha256::new();
        let mut stream = resp.bytes_stream();
        let mut downloaded: u64 = 0;
        let mut last_emit = Instant::now();
        let mut last_emit_bytes: u64 = 0;

        on_progress(0, total);
        while let Some(chunk_res) = stream.next().await {
            let chunk =
                chunk_res.map_err(|e| AppError::HttpError(format!("update stream error: {e}")))?;
            hasher.update(&chunk);
            file.write_all(&chunk)
                .await
                .map_err(|e| AppError::Io(format!("failed to write update file: {e}")))?;
            downloaded += chunk.len() as u64;
            if downloaded - last_emit_bytes >= PROGRESS_EMIT_BYTES
                || last_emit.elapsed() >= PROGRESS_EMIT_INTERVAL
            {
                on_progress(downloaded, total);
                last_emit = Instant::now();
                last_emit_bytes = downloaded;
            }
        }
        file.flush()
            .await
            .map_err(|e| AppError::Io(format!("failed to flush update file: {e}")))?;
        drop(file);
        on_progress(downloaded, total);

        let actual_sha = format_hex_lower(&hasher.finalize());
        if actual_sha != expected_sha {
            return Err(AppError::Validation(
                "SHA-256 checksum mismatch — downloaded update was rejected and deleted."
                    .to_string(),
            ));
        }

        Ok(VerifiedUpdate {
            version: safe_version,
            asset_name: asset_name.to_string(),
            file_path: dest_path.clone(),
            sha256_hex: actual_sha,
        })
    };

    let result = tokio::select! {
        res = work => res,
        _ = cancel_rx => Err(AppError::Cancelled),
    };

    if result.is_err() {
        let _ = fs::remove_file(&dest_path);
    }
    result
}

/// Remove leftover `ruvia*.old*` backup binaries created during a prior self-update.
pub fn cleanup_stale_backups_in_dir(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if (name.starts_with("ruvia.exe.old")
            || name.starts_with("ruvia-mcp.exe.old")
            || name.starts_with("ruvia.old")
            || name.starts_with("ruvia-mcp.old"))
            && entry.path().is_file()
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Best-effort cleanup of stale update backups beside the running executable on startup.
pub fn cleanup_stale_update_backups() {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            cleanup_stale_backups_in_dir(dir);
        }
    }
}

fn find_extracted_binary(staged_dir: &Path, filename: &str) -> Option<PathBuf> {
    let direct = staged_dir.join(filename);
    if direct.is_file() {
        return Some(direct);
    }
    let entries = fs::read_dir(staged_dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let nested = path.join(filename);
            if nested.is_file() {
                return Some(nested);
            }
        }
    }
    None
}

/// Atomically swap `ruvia(.exe)` (and optional `ruvia-mcp(.exe)`) inside `target_dir` using
/// files extracted into `staged_dir`. Keeps `.old.<pid>` backups so running binaries on Windows
/// can be replaced cleanly.
pub fn replace_binaries_in_dir(target_dir: &Path, staged_dir: &Path) -> Result<(), AppError> {
    let main_name = if cfg!(windows) { "ruvia.exe" } else { "ruvia" };
    let mcp_name = if cfg!(windows) {
        "ruvia-mcp.exe"
    } else {
        "ruvia-mcp"
    };

    let new_main = find_extracted_binary(staged_dir, main_name).ok_or_else(|| {
        AppError::Validation(format!("Downloaded archive does not contain '{main_name}'"))
    })?;
    let new_mcp = find_extracted_binary(staged_dir, mcp_name);

    cleanup_stale_backups_in_dir(target_dir);
    let pid = std::process::id();

    let swap_one = |filename: &str, src: &Path| -> Result<(), AppError> {
        let dst = target_dir.join(filename);
        let backup = target_dir.join(format!("{filename}.old.{pid}"));
        let had_existing = dst.exists();
        if had_existing {
            fs::rename(&dst, &backup).map_err(|e| {
                AppError::Io(format!("failed to move existing '{filename}' aside: {e}"))
            })?;
        }
        if let Err(copy_err) = fs::copy(src, &dst) {
            if had_existing && backup.exists() {
                let _ = fs::rename(&backup, &dst);
            }
            return Err(AppError::Io(format!(
                "failed to copy updated '{filename}': {copy_err}"
            )));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&dst, fs::Permissions::from_mode(0o755));
        }
        Ok(())
    };

    swap_one(main_name, &new_main)?;
    if let Some(mcp_src) = new_mcp {
        // Best-effort swap for MCP helper if present.
        let _ = swap_one(mcp_name, &mcp_src);
    }
    Ok(())
}

/// Apply a SHA-256-verified update and launch the upgraded app cleanly.
/// After returning `Ok(())`, the caller should close the current desktop window.
pub fn apply_downloaded_update(update: &VerifiedUpdate) -> Result<(), AppError> {
    let lower = update.asset_name.to_ascii_lowercase();

    #[cfg(target_os = "windows")]
    {
        if lower.ends_with(".exe") {
            Command::new(&update.file_path)
                .args([
                    "/SILENT",
                    "/SUPPRESSMSGBOXES",
                    "/CLOSEAPPLICATIONS",
                    "/NORESTART",
                ])
                .spawn()
                .map_err(|e| AppError::Io(format!("failed to launch installer: {e}")))?;
            return Ok(());
        }
        if lower.ends_with(".zip") {
            let exe = std::env::current_exe()
                .map_err(|e| AppError::Io(format!("failed to resolve current exe: {e}")))?;
            let exe_dir = exe
                .parent()
                .ok_or_else(|| AppError::Io("cannot resolve application directory".to_string()))?;
            let stage_dir = update
                .file_path
                .parent()
                .unwrap_or(exe_dir)
                .join("extracted");
            let _ = fs::remove_dir_all(&stage_dir);
            fs::create_dir_all(&stage_dir)?;

            // Prefer built-in tar.exe (Windows 10/11); fall back to PowerShell Expand-Archive.
            let tar_ok = Command::new("tar.exe")
                .args([
                    "-xf",
                    &update.file_path.display().to_string(),
                    "-C",
                    &stage_dir.display().to_string(),
                ])
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !tar_ok {
                let ps_cmd = format!(
                    "Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force",
                    update.file_path.display().to_string().replace('\'', "''"),
                    stage_dir.display().to_string().replace('\'', "''")
                );
                let ps_status = Command::new("powershell")
                    .args(["-NoProfile", "-Command", &ps_cmd])
                    .status()
                    .map_err(|e| AppError::Io(format!("failed to extract portable ZIP: {e}")))?;
                if !ps_status.success() {
                    return Err(AppError::Io("failed to extract portable ZIP".to_string()));
                }
            }

            replace_binaries_in_dir(exe_dir, &stage_dir)?;
            let _ = fs::remove_dir_all(&stage_dir);
            let _ = fs::remove_file(&update.file_path);

            Command::new(exe_dir.join("ruvia.exe"))
                .spawn()
                .map_err(|e| AppError::Io(format!("failed to relaunch Ruvia: {e}")))?;
            return Ok(());
        }
    }

    #[cfg(target_os = "linux")]
    {
        if lower.ends_with(".tar.gz") {
            let exe = std::env::current_exe()
                .map_err(|e| AppError::Io(format!("failed to resolve current exe: {e}")))?;
            let exe_dir = exe
                .parent()
                .ok_or_else(|| AppError::Io("cannot resolve application directory".to_string()))?;
            let stage_dir = update
                .file_path
                .parent()
                .unwrap_or(exe_dir)
                .join("extracted");
            let _ = fs::remove_dir_all(&stage_dir);
            fs::create_dir_all(&stage_dir)?;

            let status = Command::new("tar")
                .args([
                    "-xzf",
                    &update.file_path.display().to_string(),
                    "-C",
                    &stage_dir.display().to_string(),
                ])
                .status()
                .map_err(|e| AppError::Io(format!("failed to extract tar.gz: {e}")))?;
            if !status.success() {
                return Err(AppError::Io("failed to extract update archive".to_string()));
            }
            replace_binaries_in_dir(exe_dir, &stage_dir)?;
            let _ = fs::remove_dir_all(&stage_dir);
            let _ = fs::remove_file(&update.file_path);

            Command::new(exe_dir.join("ruvia"))
                .spawn()
                .map_err(|e| AppError::Io(format!("failed to relaunch Ruvia: {e}")))?;
            return Ok(());
        }
    }

    #[cfg(target_os = "macos")]
    {
        if lower.ends_with(".dmg") {
            let exe = std::env::current_exe()
                .map_err(|e| AppError::Io(format!("failed to resolve current exe: {e}")))?;
            let app_bundle = exe
                .ancestors()
                .find(|p| p.extension().is_some_and(|e| e == "app"))
                .ok_or_else(|| {
                    AppError::Io("Running binary is not inside a Ruvia.app bundle.".to_string())
                })?
                .to_path_buf();
            let temp_root = update
                .file_path
                .parent()
                .ok_or_else(|| AppError::Io("missing update temp directory".to_string()))?;
            let mount_point = temp_root.join("mnt");
            let script_path = temp_root.join("apply_update.sh");
            let pid = std::process::id();

            let script = format!(
                "#!/bin/sh\n\
                 set -e\n\
                 PID={pid}\n\
                 DMG=\"{}\"\n\
                 MNT=\"{}\"\n\
                 APP=\"{}\"\n\
                 while kill -0 \"$PID\" 2>/dev/null; do sleep 0.2; done\n\
                 mkdir -p \"$MNT\"\n\
                 hdiutil attach -nobrowse -readonly -mountpoint \"$MNT\" \"$DMG\" >/dev/null\n\
                 rm -rf \"$APP.old\"\n\
                 mv \"$APP\" \"$APP.old\"\n\
                 if ditto \"$MNT/Ruvia.app\" \"$APP\"; then\n\
                   rm -rf \"$APP.old\"\n\
                 else\n\
                   mv \"$APP.old\" \"$APP\"\n\
                   hdiutil detach \"$MNT\" >/dev/null 2>&1 || true\n\
                   exit 1\n\
                 fi\n\
                 hdiutil detach \"$MNT\" >/dev/null 2>&1 || true\n\
                 rm -f \"$DMG\"\n\
                 rm -rf \"$MNT\"\n\
                 open -a \"$APP\"\n",
                update.file_path.display(),
                mount_point.display(),
                app_bundle.display(),
            );
            fs::write(&script_path, script)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755));
            }
            Command::new("/bin/sh")
                .arg(&script_path)
                .spawn()
                .map_err(|e| AppError::Io(format!("failed to start macOS updater script: {e}")))?;
            return Ok(());
        }
    }

    let _ = lower;
    Err(AppError::UnsupportedFormat(format!(
        "Automatic install is not supported for '{}'. Please download manually from GitHub Releases.",
        update.asset_name
    )))
}
