# Ruvia Anti-Regression Guard & Historical Bug Ledger

This document records every real bug, platform pitfall, and subtle architectural invariant encountered while building Ruvia, along with the exact code locations and automated tests that guard against regressions.

---

## 1. Historical Bug Ledger & Code Invariants

| # | Area | Past Bug / Failure Mode | Root Cause | Required Invariant & Location | Automated Guard |
| --- | --- | --- | --- | --- | --- |
| 1 | **Layout & Splitters** | Sidebar & Response Panel snapped back when dragged or overlapped on narrow/maximized windows | Unclipped `SidePanel` / `columns` fought over width with inner KV widgets | Use explicit `6.0px` (`SPLITTER_SIZE`) splitters + `clamp_sidebar_width()` + `compute_split_sizes()` + clipped `UiBuilder` panes; persist `sidebar_width` & `split_ratio` in `AppSettings` (`src/ui/layout.rs`, `src/settings/mod.rs`) | `tests/branding_ui_tests.rs::layout_split_and_sidebar_clamping_rules` |
| 2 | **Request Editor KV Widths** | Wide KV inputs pushed Response Panel off-screen | Hardcoded/unconstrained `TextEdit` desired widths | Derive KV column widths strictly from `ui.available_width()` minus button/checkbox overhead (`src/ui/screens/request_editor.rs`) | Manual resize check + `layout_split_and_sidebar_clamping_rules` |
| 3 | **Response Panel Narrow Layout** | Telemetry strip & sub-tabs overlapped when pane was narrow | Single non-wrapping horizontal strip | Use responsive/wrapped telemetry actions and wrapped sub-tabs (`src/ui/screens/response_panel.rs`) | Manual narrow-pane smoke check |
| 4 | **Body Draft Persistence** | Switching body mode (e.g., JSON → Form → HTML → JSON) erased the user's body text | Replacing `RequestBody` directly without caching per mode | Maintain `BodyKind` + `BodyDraftCache` per `RequestTab`; stash outgoing body and restore incoming draft across all 8 body kinds (`src/app/state.rs`, `src/ui/screens/request_editor.rs`) | `tests/tab_management_tests.rs` |
| 5 | **Tab `×` Close Button** | Clicking `×` on a tab did nothing; tabs could not be closed via the icon | Outer `tab_resp` was registered after `close_resp` and stole pointer hit-testing | Register `close_resp` **after** `tab_resp` in `src/ui/layout.rs`; support both `×` click and middle-click close (`if close_clicked \|\| tab_resp.middle_clicked()`) | `tests/tab_management_tests.rs` + manual click check |
| 6 | **Branding & Empty State** | Stale/mismatched mascot files or boxy white frame on transparent icon | Hardcoded old filenames (`ilstration.jpeg`, `ruvia-emblem.png`) and mismatched URI extensions | `assets/banner.png` (`LOGO_URI = "bytes://ruvia_logo.png"`) for About/What's New/README; `assets/iconfix.png` (`EMBLEM_URI = "bytes://ruvia_emblem.png"`) for header, window icon, **Response Panel empty state**, macOS `.icns`, Linux `.png`; `assets/ruvia.ico` regenerated from `iconfix.png` (`src/ui/branding.rs`, `src/ui/screens/response_panel.rs`) | `tests/branding_ui_tests.rs::branding_identity_and_assets_load_cleanly` |
| 7 | **Theme Contrast** | Low contrast hover/selected/drop-target states in Light or Dark mode | Ad-hoc colors instead of centralized `RowVisualState` | Keep all row states in `ThemePalette::row_style()` (`src/ui/theme.rs`) meeting WCAG AA `>= 4.5:1` | `tests/branding_ui_tests.rs::dark_and_light_row_states_meet_wcag_contrast_and_distinctness` |
| 8 | **Post-Update What's New** | Popup appearing annoyingly on brand-new installs or re-appearing on every launch | Missing distinction between fresh DB and upgraded settings | `should_show_whats_new(has_saved_settings, last_seen_version, APP_VERSION)` (`src/app/mod.rs`, `src/storage/repositories/mod.rs::has_saved_settings`) stays silent on fresh DB, triggers once on upgrade, and persists `last_seen_version` via `dismiss_whats_new()` | `tests/branding_ui_tests.rs::whats_new_dialog_triggers_only_after_upgrade_and_persists_dismissal` |
| 9 | **Legacy DB Compatibility** | Existing users migrating from `RustAPI Studio` losing data | Renaming DB without fallback | Keep `LEGACY_DATABASE_FILENAME` (`rustapi_studio.db`) detection in `src/storage/database.rs` | `tests/branding_ui_tests.rs::legacy_rustapi_studio_database_remains_accessible` |
| 10 | **In-App Self-Updater Safety** | Corrupt/tampered update or lingering `.old` binaries on Windows | Missing checksum enforcement or uncleaned backup executables | Stream download with progress + cancel, enforce SHA-256 against `SHA256SUMS.txt` (delete file on mismatch/cancel), clean `.old.<pid>` on startup (`src/network/updater.rs`) | `tests/updater_tests.rs` (8 tests) |
| 11 | **Inno Setup 6 Silent Relaunch** | `Required function or procedure 'WizardVerySilent' not found` during installer compile | `WizardVerySilent` does not exist in Inno Setup 6 | Keep custom `[Code]` Pascal function `ShouldAutoLaunch` scanning `ParamStr(1..ParamCount)` for `/VERYSILENT` (`packaging/windows/ruvia.iss`) | Local `build-installer.ps1` + CI `build-windows` |
| 12 | **macOS CI Runner** | `The configuration 'macos-14-arm64-us-default' is not supported` | GitHub retired `macos-14` runner | Always use `runs-on: macos-latest` in `.github/workflows/release.yml` | CI `build-macos` |
| 13 | **macOS Packager Line Endings** | `bash packaging/macos/build-dmg.sh` fails on macOS with `\r` syntax errors | Editing `.sh` on Windows introduced CRLF | Enforce `*.sh text eol=lf` in `.gitattributes` and verify `0` CR bytes before committing | PowerShell CR byte check |
| 14 | **MCP STDIO Build** | `tokio::io::stdin/stdout` not found (`E0425`) | Missing `"io-std"` feature in `Cargo.toml` | Keep `"io-std"` in `tokio` features (`Cargo.toml`) | `cargo check` / `tests/mcp_tests.rs` |
| 15 | **MCP Test Runtime Drop** | Panic dropping Tokio `Runtime` inside async test context | `AppController` owns a Tokio runtime; dropping it inside `#[tokio::test]` panics | Keep `test_mcp_disabled_by_default_and_desktop_unaffected` as a synchronous `#[test]` (`tests/mcp_tests.rs`) | `tests/mcp_tests.rs` (15 tests) |
| 16 | **MCP Folder & Flow Manipulation** | AI agents could not organize collections into folders or manage multi-step flows | Missing folder/flow CRUD & run tools | Maintain all 32 MCP tools including folder CRUD and 9 Flow tools (`list_flows`, `get_flow`, `create_flow`, `update_flow`, `delete_flow`, `validate_flow`, `run_flow`, `list_flow_runs`, `get_flow_run`) (`src/mcp/`) | `tests/mcp_tests.rs`, `tests/flow_tests.rs` |
| 17 | **Windows Locked Executables** | `cargo build --release` fails with Access Denied when `ruvia.exe` or `ruvia-mcp.exe` is open | Windows locks running binaries | Never forcibly kill user app/MCP host; rename locked `.exe` to `*.exe.old.<ts>` inside `target\release\` | Startup backup cleanup |
| 18 | **Flow Teardown Watch Channel** | Teardown steps silently cancelled before sending HTTP request | `let (_, td_cancel_rx) = watch::channel(false)` dropped the sender immediately, causing the cancellation bridge task to exit and drop `oneshot::Sender` | Always bind `let (_td_cancel_tx, td_cancel_rx)` (keep alive until teardown finishes) and park the cancellation bridge on `std::future::pending` if watch closes without `true` (`src/core/flow/engine.rs`) | `tests/flow_part2_tests.rs::setup_teardown_runs_cleanup_on_main_failure_and_respects_created_var_guard` |
| 19 | **Native `.ruviaflow` Package Strictness** | Foreign formats (Postman/Insomnia/Bruno/generic JSON) or secrets leaking on export | Accepting generic JSON or bundling unredacted requests/datasets | Strictly accept `format == "ruvia-flow"` (`format_version == 1`), sanitize overrides/requests/datasets, remap UUIDs on import, and reject foreign files with exact `UNSUPPORTED_FLOW_PACKAGE_MSG` (`src/core/flow/package.rs`) | `tests/flow_part2_tests.rs::native_ruviaflow_export_import_roundtrip_remaps_ids_strips_secrets_and_rejects_foreign_formats` |

---

## 2. Test Suite Coverage Map (`tests/`)

| Test File | What It Protects |
| --- | --- |
| `tests/branding_ui_tests.rs` | Identity (`Ruvia`), `banner.png`/`iconfix.png`/`ruvia.ico` loading & transparency, legacy `rustapi_studio.db`, WCAG AA row/button contrast (Dark & Light), sidebar/splitter clamping, What's New upgrade trigger & dismissal |
| `tests/collection_move_tests.rs` | Drag-and-drop & programmatic moves for requests/folders/collections, cycle prevention, undo |
| `tests/core_tests.rs` | 4-tier variable interpolation, URL/query sync, response parsing, assertions |
| `tests/favorites_pins_tests.rs` | Independent Favorites & Pinned persistence and filtering |
| `tests/import_export_tests.rs` | Streaming HAR 1.2, Postman v2.1, OpenAPI 3.x, cURL, Native backup, secret redaction |
| `tests/mcp_tests.rs` | All 32 STDIO MCP tools (including folder CRUD and Flow tools), disabled-by-default isolation, permission policies, secret redaction, network guard |
| `tests/flow_tests.rs` | Request Flow Builder SQLite migration 005 & secret encryption, interrupted-run recovery, graph/cycle/reference validation, E2E Login->Extract->Workout->Condition->Leaderboard execution, HTTP 200 vs assertion failure, retry/cancel, JSON import/export, and all 9 Flow MCP tools |
| `tests/flow_part2_tests.rs` | Request Flow Builder Part 2 (migration 006): Flow-local request/header overrides without mutating Collection, Dataset CSV/JSON + per-iteration isolation, Setup/Teardown + `require_created_var` guard, strict JSON Schema & Performance assertions, Live Debugger breakpoints without re-execution, and Native `.ruviaflow` export/import/UUID remap/foreign rejection |
| `tests/network_tests.rs` | Async HTTP execution, cancellation, headers, cookies, redirect handling |
| `tests/storage_tests.rs` | SQLite schema migrations, WAL mode, encrypted AES-256-GCM secrets |
| `tests/tab_management_tests.rs` | All tab close modes, dirty tab detection, `BodyDraftCache` preservation across all 8 body kinds |
| `tests/updater_tests.rs` | Semver comparison, OS/arch asset selection, `SHA256SUMS.txt` parsing & verification, install plan generation |

---

## 3. Manual Smoke-Test Checklist (For UI & Packaging Changes)

Run these quick visual/interactive checks whenever modifying UI or packaging code:
1. **Empty State & Branding**: Open a fresh tab → confirm Response Panel displays circular `iconfix.png` cleanly in both **Dark** and **Light** themes; open **About Ruvia** and **What's New** → confirm `banner.png` displays cleanly at 3:2 ratio.
2. **Splitters**: Drag both the left sidebar splitter and center editor/response splitter across narrow and maximized window sizes; verify zero snap-back and zero overlapping text in the Response telemetry strip.
3. **Tab Closing**: Click the `×` icon on an active and inactive tab, middle-click a tab, and close a modified tab to verify the consolidated Save/Discard/Cancel dialog.
4. **Body Mode Switching**: Type JSON in `JSON` body → switch to `Form` → `HTML` → `Multipart` → back to `JSON`; confirm original JSON text is intact.
5. **Windows Installer (when touching `packaging/windows/`)**: Run `powershell -ExecutionPolicy Bypass -File .\packaging\windows\build-installer.ps1 -Version <ver> -SkipCargoBuild` and confirm both `.exe` and portable `.zip` build without Inno Setup errors.
