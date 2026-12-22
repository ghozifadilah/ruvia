use std::sync::{Arc, Mutex};

use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

use ruvia::errors::AppError;
use ruvia::network::updater::{
    check_for_updates, cleanup_stale_backups_in_dir, download_and_verify_update, format_hex_lower,
    is_newer_version, parse_github_release_json, parse_github_release_json_for, parse_semver,
    parse_sha256sums, replace_binaries_in_dir, UpdateCheckResult,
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

async fn spawn_path_mock(routes: Vec<(String, u16, Vec<u8>, u64)>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind path mock");
    let addr = listener.local_addr().expect("addr");
    let routes = Arc::new(routes);
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let routes = routes.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let Ok(n) = socket.read(&mut buf).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let path = first_line.split_whitespace().nth(1).unwrap_or("/");
                let (status, body, delay_ms) = routes
                    .iter()
                    .find(|(p, _, _, _)| p == path)
                    .map(|(_, s, b, d)| (*s, b.clone(), *d))
                    .unwrap_or((404, b"not found".to_vec(), 0));
                if delay_ms > 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                }
                let reason = match status {
                    200 => "OK",
                    404 => "Not Found",
                    _ => "Error",
                };
                let head = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(&body).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    format!("http://127.0.0.1:{}", addr.port())
}

#[test]
fn test_parse_sha256sums_and_portable_preference() {
    let valid_hash = "Cc6E843647892Ae96a4177dbe4d71e6f1f0db2c6a52a712c48ad535da5acc483";
    let sums = format!(
        "# comment\n\
         {valid_hash}  Ruvia-Setup-0.2.0-x64.exe\n\
         8be178e0cc8e8fd6925189db7cae7f91cb29d7a6a284a46bee1fdffe776a6538 *dist/Ruvia-0.2.0-win64-portable.zip\n"
    );
    assert_eq!(
        parse_sha256sums(&sums, "Ruvia-Setup-0.2.0-x64.exe").as_deref(),
        Some("cc6e843647892ae96a4177dbe4d71e6f1f0db2c6a52a712c48ad535da5acc483")
    );
    assert_eq!(
        parse_sha256sums(&sums, "Ruvia-0.2.0-win64-portable.zip").as_deref(),
        Some("8be178e0cc8e8fd6925189db7cae7f91cb29d7a6a284a46bee1fdffe776a6538")
    );
    assert!(parse_sha256sums(&sums, "missing.exe").is_none());

    let release_json = json!({
        "tag_name": "v0.2.0",
        "html_url": "https://github.com/ghozifadilah/ruvia/releases/tag/v0.2.0",
        "assets": [
            {
                "name": "Ruvia-Setup-0.2.0-x64.exe",
                "browser_download_url": "https://github.com/ghozifadilah/ruvia/releases/download/v0.2.0/Ruvia-Setup-0.2.0-x64.exe",
                "size": 12000
            },
            {
                "name": "Ruvia-0.2.0-win64-portable.zip",
                "browser_download_url": "https://github.com/ghozifadilah/ruvia/releases/download/v0.2.0/Ruvia-0.2.0-win64-portable.zip",
                "size": 13000
            },
            {
                "name": "SHA256SUMS.txt",
                "browser_download_url": "https://github.com/ghozifadilah/ruvia/releases/download/v0.2.0/SHA256SUMS.txt",
                "size": 200
            }
        ]
    })
    .to_string();

    match parse_github_release_json_for("0.1.0", &release_json, "windows", true).expect("portable")
    {
        UpdateCheckResult::UpdateAvailable {
            asset_name,
            checksums_url,
            ..
        } => {
            assert_eq!(
                asset_name.as_deref(),
                Some("Ruvia-0.2.0-win64-portable.zip")
            );
            assert!(checksums_url
                .as_deref()
                .is_some_and(|u| u.ends_with("SHA256SUMS.txt")));
        }
        other => panic!("expected UpdateAvailable, got {other:?}"),
    }
}

#[tokio::test]
async fn test_download_and_verify_update_success_and_progress() {
    let payload = b"ruvia-fake-installer-bytes-for-sha256-verification-0123456789".repeat(64);
    let sha = format_hex_lower(&Sha256::digest(&payload));
    let sums = format!("{sha}  Ruvia-Setup-9.9.1-x64.exe\n").into_bytes();

    let base = spawn_path_mock(vec![
        ("/SHA256SUMS.txt".to_string(), 200, sums, 0),
        (
            "/Ruvia-Setup-9.9.1-x64.exe".to_string(),
            200,
            payload.clone(),
            0,
        ),
    ])
    .await;

    let seen_progress = Arc::new(Mutex::new(Vec::<(u64, Option<u64>)>::new()));
    let cb_log = seen_progress.clone();
    let (_tx, rx) = oneshot::channel();
    let verified = download_and_verify_update(
        "9.9.1-test-ok",
        "Ruvia-Setup-9.9.1-x64.exe",
        &format!("{base}/Ruvia-Setup-9.9.1-x64.exe"),
        &format!("{base}/SHA256SUMS.txt"),
        payload.len() as u64,
        &ProxySettings::default(),
        rx,
        move |dl, total| {
            if let Ok(mut g) = cb_log.lock() {
                g.push((dl, total));
            }
        },
    )
    .await
    .expect("download & verify ok");

    assert_eq!(verified.sha256_hex, sha);
    assert!(verified.file_path.exists());
    let log = seen_progress.lock().expect("lock");
    assert!(!log.is_empty());
    assert_eq!(log.last().map(|(d, _)| *d), Some(payload.len() as u64));
    let _ = std::fs::remove_dir_all(verified.file_path.parent().expect("parent"));
}

#[tokio::test]
async fn test_download_and_verify_update_rejects_checksum_mismatch_and_deletes_file() {
    let payload = b"tampered-installer-payload".to_vec();
    let wrong_sha = "0".repeat(64);
    let sums = format!("{wrong_sha}  Ruvia-Setup-9.9.2-x64.exe\n").into_bytes();

    let base = spawn_path_mock(vec![
        ("/SHA256SUMS.txt".to_string(), 200, sums, 0),
        ("/Ruvia-Setup-9.9.2-x64.exe".to_string(), 200, payload, 0),
    ])
    .await;

    let (_tx, rx) = oneshot::channel();
    let err = download_and_verify_update(
        "9.9.2-test-bad",
        "Ruvia-Setup-9.9.2-x64.exe",
        &format!("{base}/Ruvia-Setup-9.9.2-x64.exe"),
        &format!("{base}/SHA256SUMS.txt"),
        0,
        &ProxySettings::default(),
        rx,
        |_, _| {},
    )
    .await;
    assert!(matches!(err, Err(AppError::Validation(_))));
    let dest = std::env::temp_dir()
        .join("ruvia-update-9.9.2-test-bad")
        .join("Ruvia-Setup-9.9.2-x64.exe");
    assert!(!dest.exists(), "mismatched update file must be deleted");
}

#[tokio::test]
async fn test_download_and_verify_update_cancellation() {
    let payload = b"slow-bytes".to_vec();
    let sha = format_hex_lower(&Sha256::digest(&payload));
    let sums = format!("{sha}  Ruvia-Setup-9.9.3-x64.exe\n").into_bytes();

    let base = spawn_path_mock(vec![
        ("/SHA256SUMS.txt".to_string(), 200, sums, 0),
        ("/Ruvia-Setup-9.9.3-x64.exe".to_string(), 200, payload, 1500),
    ])
    .await;

    let (tx, rx) = oneshot::channel();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        let _ = tx.send(());
    });

    let err = download_and_verify_update(
        "9.9.3-test-cancel",
        "Ruvia-Setup-9.9.3-x64.exe",
        &format!("{base}/Ruvia-Setup-9.9.3-x64.exe"),
        &format!("{base}/SHA256SUMS.txt"),
        0,
        &ProxySettings::default(),
        rx,
        |_, _| {},
    )
    .await;
    assert!(matches!(err, Err(AppError::Cancelled)));
}

#[test]
fn test_portable_binary_swap_and_backup_cleanup() {
    let target = tempfile::tempdir().expect("target dir");
    let staged = tempfile::tempdir().expect("staged dir");
    let main_name = if cfg!(windows) { "ruvia.exe" } else { "ruvia" };
    let mcp_name = if cfg!(windows) {
        "ruvia-mcp.exe"
    } else {
        "ruvia-mcp"
    };

    std::fs::write(target.path().join(main_name), b"old-main").expect("old main");
    std::fs::write(target.path().join(mcp_name), b"old-mcp").expect("old mcp");

    // Simulate a nested archive directory like Linux tar.gz packages.
    let nested = staged.path().join("ruvia-0.2.0");
    std::fs::create_dir_all(&nested).expect("nested");
    std::fs::write(nested.join(main_name), b"new-main").expect("new main");
    std::fs::write(nested.join(mcp_name), b"new-mcp").expect("new mcp");

    replace_binaries_in_dir(target.path(), staged.path()).expect("swap ok");
    assert_eq!(
        std::fs::read(target.path().join(main_name)).expect("read main"),
        b"new-main"
    );
    assert_eq!(
        std::fs::read(target.path().join(mcp_name)).expect("read mcp"),
        b"new-mcp"
    );

    cleanup_stale_backups_in_dir(target.path());
    let leftovers: Vec<_> = std::fs::read_dir(target.path())
        .expect("read_dir")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        !leftovers.iter().any(|n| n.contains(".old")),
        "stale backups should be cleaned up: {leftovers:?}"
    );
}
