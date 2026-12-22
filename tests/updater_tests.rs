use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use ruvia::errors::AppError;
use ruvia::network::updater::{
    check_for_updates, is_newer_version, parse_github_release_json, parse_semver, UpdateCheckResult,
};
use ruvia::settings::ProxySettings;

async fn spawn_release_mock(status: u16, body: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock server");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        if let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = vec![0u8; 4096];
            let _ = socket.read(&mut buf).await;
            let reason = match status {
                200 => "OK",
                403 => "Forbidden",
                404 => "Not Found",
                _ => "Error",
            };
            let resp = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(resp.as_bytes()).await;
            let _ = socket.shutdown().await;
        }
    });
    format!("http://127.0.0.1:{}/releases/latest", addr.port())
}

#[test]
fn test_semver_parsing_and_comparison() {
    let parsed = parse_semver("v1.2.3-beta.1+abc").expect("valid semver");
    assert_eq!(parsed.major, 1);
    assert_eq!(parsed.minor, 2);
    assert_eq!(parsed.patch, 3);
    assert!(parsed.is_prerelease);

    assert!(parse_semver("not-a-version").is_none());
    assert!(parse_semver("1.2").is_none());
    assert!(parse_semver("1.2.3.4").is_none());

    assert!(!is_newer_version("0.1.0", "v0.1.0"));
    assert!(!is_newer_version("0.2.0", "v0.1.9"));
    assert!(is_newer_version("0.1.0", "v0.1.1"));
    assert!(is_newer_version("0.1.0", "v0.2.0"));
    assert!(is_newer_version("0.9.9", "v1.0.0"));
    assert!(is_newer_version("0.2.0-rc.1", "v0.2.0"));
    assert!(!is_newer_version("0.2.0", "v0.2.0-rc.1"));
}

#[test]
fn test_parse_release_selects_os_asset_and_validates_urls() {
    let long_notes = "A".repeat(400);
    let payload = json!({
        "tag_name": "v0.2.0",
        "name": "Ruvia v0.2.0",
        "html_url": "https://github.com/ghozifadilah/ruvia/releases/tag/v0.2.0",
        "published_at": "2026-12-22T12:00:00Z",
        "body": long_notes,
        "assets": [
            {
                "name": "Ruvia-0.2.0-win64-portable.zip",
                "browser_download_url": "https://github.com/ghozifadilah/ruvia/releases/download/v0.2.0/Ruvia-0.2.0-win64-portable.zip",
                "size": 13000000
            },
            {
                "name": "Ruvia-Setup-0.2.0-x64.exe",
                "browser_download_url": "https://github.com/ghozifadilah/ruvia/releases/download/v0.2.0/Ruvia-Setup-0.2.0-x64.exe",
                "size": 12000000
            },
            {
                "name": "Ruvia-0.2.0-linux-x64.tar.gz",
                "browser_download_url": "https://github.com/ghozifadilah/ruvia/releases/download/v0.2.0/Ruvia-0.2.0-linux-x64.tar.gz",
                "size": 17000000
            },
            {
                "name": "Ruvia-0.2.0-macos-universal.dmg",
                "browser_download_url": "https://github.com/ghozifadilah/ruvia/releases/download/v0.2.0/Ruvia-0.2.0-macos-universal.dmg",
                "size": 19000000
            }
        ]
    })
    .to_string();

    let win = parse_github_release_json("0.1.0", &payload, "windows").expect("windows parse");
    match win {
        UpdateCheckResult::UpdateAvailable {
            latest_version,
            download_url,
            download_label,
            notes_preview,
            ..
        } => {
            assert_eq!(latest_version, "0.2.0");
            assert!(download_url.ends_with("Ruvia-Setup-0.2.0-x64.exe"));
            assert!(download_label.contains("Ruvia-Setup-0.2.0-x64.exe"));
            assert!(notes_preview.len() <= 280);
            assert!(notes_preview.ends_with("..."));
        }
        other => panic!("expected UpdateAvailable, got {other:?}"),
    }

    let linux = parse_github_release_json("0.1.0", &payload, "linux").expect("linux parse");
    match linux {
        UpdateCheckResult::UpdateAvailable { download_url, .. } => {
            assert!(download_url.ends_with("Ruvia-0.2.0-linux-x64.tar.gz"));
        }
        other => panic!("expected UpdateAvailable, got {other:?}"),
    }

    let macos = parse_github_release_json("0.1.0", &payload, "macos").expect("macos parse");
    match macos {
        UpdateCheckResult::UpdateAvailable { download_url, .. } => {
            assert!(download_url.ends_with("Ruvia-0.2.0-macos-universal.dmg"));
        }
        other => panic!("expected UpdateAvailable, got {other:?}"),
    }

    let up_to_date = parse_github_release_json("0.2.0", &payload, "windows").expect("same ver");
    assert!(matches!(up_to_date, UpdateCheckResult::UpToDate { .. }));

    // Unsafe URL schemes must be rejected.
    let unsafe_release = json!({
        "tag_name": "v0.3.0",
        "html_url": "javascript:alert(1)",
        "assets": []
    })
    .to_string();
    let err = parse_github_release_json("0.1.0", &unsafe_release, "windows");
    assert!(matches!(err, Err(AppError::InvalidUrl(_))));

    // Portable zip fallback when no Setup exe is present.
    let portable_only = json!({
        "tag_name": "v0.2.1",
        "html_url": "https://github.com/ghozifadilah/ruvia/releases/tag/v0.2.1",
        "assets": [
            {
                "name": "Ruvia-0.2.1-win64-portable.zip",
                "browser_download_url": "https://github.com/ghozifadilah/ruvia/releases/download/v0.2.1/Ruvia-0.2.1-win64-portable.zip",
                "size": 1000
            }
        ]
    })
    .to_string();
    match parse_github_release_json("0.1.0", &portable_only, "windows").expect("portable") {
        UpdateCheckResult::UpdateAvailable { download_url, .. } => {
            assert!(download_url.ends_with("Ruvia-0.2.1-win64-portable.zip"));
        }
        other => panic!("expected UpdateAvailable, got {other:?}"),
    }
}

#[tokio::test]
async fn test_check_for_updates_against_mock_github_api() {
    let proxy = ProxySettings::default();

    let url_new = spawn_release_mock(
        200,
        json!({
            "tag_name": "v0.5.0",
            "html_url": "https://github.com/ghozifadilah/ruvia/releases/tag/v0.5.0",
            "body": "Performance improvements",
            "assets": [
                {
                    "name": "Ruvia-Setup-0.5.0-x64.exe",
                    "browser_download_url": "https://github.com/ghozifadilah/ruvia/releases/download/v0.5.0/Ruvia-Setup-0.5.0-x64.exe",
                    "size": 12000000
                }
            ]
        })
        .to_string(),
    )
    .await;
    let res = check_for_updates(&url_new, "0.1.0", &proxy)
        .await
        .expect("update check ok");
    assert!(matches!(res, UpdateCheckResult::UpdateAvailable { .. }));

    let url_same = spawn_release_mock(
        200,
        json!({
            "tag_name": "v0.1.0",
            "html_url": "https://github.com/ghozifadilah/ruvia/releases/tag/v0.1.0",
            "assets": []
        })
        .to_string(),
    )
    .await;
    let res_same = check_for_updates(&url_same, "0.1.0", &proxy)
        .await
        .expect("up to date ok");
    assert!(matches!(res_same, UpdateCheckResult::UpToDate { .. }));

    let url_404 = spawn_release_mock(404, "{}".to_string()).await;
    let err_404 = check_for_updates(&url_404, "0.1.0", &proxy).await;
    assert!(matches!(err_404, Err(AppError::NotFound(_))));

    let url_403 = spawn_release_mock(403, "{}".to_string()).await;
    let err_403 = check_for_updates(&url_403, "0.1.0", &proxy).await;
    assert!(matches!(err_403, Err(AppError::HttpError(_))));
}
