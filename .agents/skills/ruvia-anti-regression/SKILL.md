---
name: ruvia-anti-regression
description: >-
  Anti-regression engineering, UI verification, packaging, and release runbook
  for Ruvia. Use before modifying UI layout, tabs, request editor, branding
  assets, What's New, self-updater, MCP server, storage migrations, CI/packaging,
  or cutting a new Ruvia release.
---

# Ruvia Anti-Regression Runbook

Follow this procedure whenever implementing features, fixing bugs, swapping assets, or shipping a release in `ruvia`. For the full historical bug ledger and test map, consult [docs/REGRESSION_GUARD.md](../../../docs/REGRESSION_GUARD.md) and [DESIGN.md](../../../DESIGN.md).

---

## 1. Pre-Change Checklist

1. Identify which subsystem(s) your change touches and inspect the corresponding invariant in [docs/REGRESSION_GUARD.md](../../../docs/REGRESSION_GUARD.md).
2. Confirm whether `src/` changes will affect any of the 10 integration test suites in `tests/`:
   - `branding_ui_tests.rs` (assets, contrast, layout splitters, legacy DB, What's New)
   - `tab_management_tests.rs` (tab close modes, dirty prompts, body draft cache)
   - `collection_move_tests.rs` & `favorites_pins_tests.rs` (drag/drop, undo, favorites/pins)
   - `core_tests.rs`, `import_export_tests.rs`, `network_tests.rs`, `storage_tests.rs`
   - `mcp_tests.rs` (all 32 MCP tools, permissions, folder ops, security)
   - `flow_tests.rs` (Request Flow Builder persistence, AES-256-GCM secrets, graph/cycle validation, E2E execution/extraction/branching, retry/cancel, interrupted-run recovery, import/export, and 9 Flow MCP tools)
   - `updater_tests.rs` (version comparison, asset matching, SHA-256 verification, install plans)
3. Never introduce `.unwrap()` or `.expect()` in `src/` production code.

---

## 2. Domain-Specific Guardrails

### A. Branding, Icons & Empty States
- **Banner artwork** (`assets/banner.png`, `1536x1024`, 3:2) → `branding::LOGO_PNG` / `bytes://ruvia_logo.png` → used in **About Ruvia**, **What's New**, and `README.md`.
- **Emblem & icon** (`assets/iconfix.png`, `1254x1254`, transparent RGBA) → `branding::EMBLEM_PNG` / `bytes://ruvia_emblem.png` → used in top header (`24x24`), window icon (`64x64`), **Response Panel empty state ("Ready to send", `104x104`)**, `packaging/macos/build-dmg.sh`, and `.github/workflows/release.yml` (`ruvia.png`).
- **Windows icon** (`assets/ruvia.ico`) → regenerate from `assets/iconfix.png` with sizes `(16, 24, 32, 48, 64, 128, 256)` RGBA whenever `iconfix.png` changes:
  ```powershell
  python -c "from PIL import Image; im=Image.open(r'assets\iconfix.png').convert('RGBA'); im.save(r'assets\ruvia.ico', format='ICO', sizes=[(16,16),(24,24),(32,32),(48,48),(64,64),(128,128),(256,256)])"
  ```

### B. UI Layout, Splitters, Tabs & Request Editor
- **Splitters (`src/ui/layout.rs`)**: Keep clipped `UiBuilder` rects + `clamp_sidebar_width()` + `compute_split_sizes()` + `SPLITTER_SIZE = 6.0` + persisted `sidebar_width`/`split_ratio`.
- **Tab close `×` (`src/ui/layout.rs`)**: Always create `close_resp` **after** `tab_resp` so the close hit-box stays above the tab click target.
- **Body drafts (`src/app/state.rs`, `src/ui/screens/request_editor.rs`)**: Route all body mode changes through `RequestTab` draft caching (`BodyDraftCache`) so edits survive switching between all 8 `BodyKind` modes.
- **Response Panel (`src/ui/screens/response_panel.rs`)**: Keep narrow-width responsive telemetry strip and wrapped sub-tabs; never highlight payloads over `SYNTAX_HIGHLIGHT_MAX_BYTES` (`128 KiB`).

### C. Post-Update What's New & In-App Self-Updater
- **What's New (`src/app/mod.rs`)**: Preserve `should_show_whats_new()` semantics—never trigger on fresh databases (`has_saved_settings == false`), trigger once on upgrades, and persist `last_seen_version` on dismiss.
- **Self-Updater (`src/network/updater.rs`)**: Never bypass SHA-256 verification against `SHA256SUMS.txt`. Delete partial/corrupt downloads on mismatch or cancel. Keep startup `.old.<pid>` backup cleanup.
- **Inno Setup (`packaging/windows/ruvia.iss`)**: Keep `[Code]` `ShouldAutoLaunch` (do NOT use `WizardVerySilent`, which fails on Inno Setup 6).

### D. Local STDIO MCP Server & Request Flow Builder (`src/mcp/`, `src/core/flow/`, `src/bin/ruvia_mcp.rs`)
- Maintain all 32 tools (including folder CRUD and all 9 Flow tools: `list_flows`, `get_flow`, `create_flow`, `update_flow`, `delete_flow`, `validate_flow`, `run_flow`, `list_flow_runs`, `get_flow_run`), `"io-std"` in `Cargo.toml` `tokio` features, secret redaction, and disabled-by-default behavior.
- Keep `test_mcp_disabled_by_default_and_desktop_unaffected` as a synchronous `#[test]`.
- Flows MUST reuse `HttpExecutor` + `VariableResolver`, run `mark_interrupted_flow_runs()` on startup, encrypt secret flow variables with AES-256-GCM, and keep HTTP 200 distinct from business/assertion success.

### E. Cross-Platform Packaging & GitHub Actions
- Keep `runs-on: macos-latest` in `.github/workflows/release.yml` (`macos-14` is retired).
- Keep `packaging/macos/build-dmg.sh` strictly LF (`0` CR bytes).

---

## 3. Mandatory Verification Gate (Windows PowerShell 5.1)

Run this exact sequence after every change (never use `&&` in PowerShell 5.1):

```powershell
# 1. Line-ending guard for macOS shell packager
$bytes = [System.IO.File]::ReadAllBytes("packaging\macos\build-dmg.sh")
if ($bytes -contains 13) { throw "CRLF detected in packaging/macos/build-dmg.sh" }

# 2. Format, Clippy (zero warnings), and full test suite
cargo fmt --check; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo clippy --all-targets -- -D warnings; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo test; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

# 3. Audit production code for .unwrap() / .expect()
Select-String -Path "src\**\*.rs" -Pattern "\.unwrap\(|\.expect\(" | Where-Object { $_.Path -notmatch "tests" }
```

Expected: `0` CR bytes, `cargo fmt` clean, `0` clippy warnings, all tests passing, and `0` production `.unwrap()`/`.expect()` hits outside `#[cfg(test)]` blocks.

---

## 4. Release Checklist (Only When User Requests a Release)

1. Bump `version` in `Cargo.toml` (`X.Y.Z`) and run `cargo check` so `Cargo.lock` updates cleanly.
2. Update `WHATS_NEW_HIGHLIGHTS` in `src/config.rs` if shipping user-visible highlights.
3. Run the full **Section 3 Verification Gate**.
4. Check `git status -s` and stage ONLY intended project files—**never** stage `ss.png`, `prompt*.md`, `*-spec.md`, `*.har`, `/dist`, `graphify-out/`, `*.db`, or `*.key`.
5. Commit, push `origin main`, create annotated tag `vX.Y.Z`, and push `origin vX.Y.Z`.
6. Wait ~8 seconds and inspect the triggered run via GitHub Actions API:
   ```powershell
   $resp = Invoke-RestMethod -Uri "https://api.github.com/repos/ghozifadilah/ruvia/actions/runs?per_page=2" -Headers @{ "User-Agent" = "ruvia-release-check" }
   $resp.workflow_runs | ForEach-Object { Write-Output ("#{0} ({1}) id={2} status={3} conclusion={4} url={5}" -f $_.run_number, $_.head_branch, $_.id, $_.status, $_.conclusion, $_.html_url) }
   ```
7. If `build-macos` fails transiently due to GitHub runner capacity, re-run failed jobs on GitHub UI or delete & re-push the remote tag `vX.Y.Z`.
