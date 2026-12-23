---
description: Always-on engineering, anti-regression, Windows shell, and release guardrails for the Ruvia repository.
---

# Ruvia Workspace Rules (`AGENTS.md`)

These rules apply to every change in `ruvia`. Before editing any subsystem, also read:
- `DESIGN.md` — visual tokens, branding/asset contract (`banner.png`, `iconfix.png`, `ruvia.ico`), and UI geometry invariants.
- `docs/REGRESSION_GUARD.md` — historical bug ledger, exact code invariants, and test mapping.
- `.agents/skills/ruvia-anti-regression/SKILL.md` — full anti-regression verification and release runbook.

---

## 1. Hard Rust & Safety Rules

- **Zero `.unwrap()` or `.expect()` in `src/`**: Never introduce `.unwrap()` or `.expect()` anywhere in `src/` (only allowed inside `tests/` or `#[cfg(test)]` blocks). Use typed `AppError` / `Option` handling / graceful fallbacks.
- **Zero compiler or Clippy warnings**: Every change must pass `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`.
- **No unnecessary crate bloat**: Prefer existing workspace dependencies (`reqwest`, `rusqlite`, `tokio`, `egui`, `aes-gcm`, `sha2`, `zip`, `flate2`, `tar`, `image`, etc.) before adding new crates.
- **Local-first & security invariants**:
  - Never add background telemetry or silent auto-polling. Update checks and downloads are strictly manual user-initiated actions.
  - Keep AES-256-GCM secret encryption (`master.key`), secret redaction in logs/history/MCP outputs, and TLS verification enabled by default.
  - Preserve backward compatibility with legacy `rustapi_studio.db` databases and SQLite migrations (`src/storage/migrations/`).

---

## 2. Critical Anti-Regression Invariants (Never Break)

1. **Branding & Empty States (`src/ui/branding.rs`, `assets/`)**
   - `assets/banner.png` (`LOGO_URI`) → About Ruvia modal, What's New dialog, `README.md`.
   - `assets/iconfix.png` (`EMBLEM_URI`) → Header emblem, window/taskbar icon (`64x64`, transparent corner `rgba[3] == 0`), **Response Panel empty state ("Ready to send")**, macOS `.icns` source, Linux `.png`.
   - `assets/ruvia.ico` → Must always be multi-size (`16..256` RGBA) regenerated from `assets/iconfix.png`.
2. **Clipped Draggable Splitters (`src/ui/layout.rs`)**
   - Keep `clamp_sidebar_width()` + `compute_split_sizes()` + clipped `UiBuilder` panes + persisted `sidebar_width`/`split_ratio`. Never revert to auto-shrinking `SidePanel` or unclipped columns.
3. **Tab `×` Close Button Hit-Testing (`src/ui/layout.rs`)**
   - Register `close_resp` **after** `tab_resp` so the close icon wins pointer hit-testing over the tab body.
4. **Body Draft Preservation (`src/app/state.rs`, `src/ui/screens/request_editor.rs`)**
   - Always preserve drafts per `BodyKind` in `BodyDraftCache` when switching between the 8 body types.
5. **Post-Update What's New (`src/app/mod.rs`)**
   - Must NOT appear on fresh installs (`has_saved_settings == false`), MUST appear once on upgrades (`last_seen_version < APP_VERSION`), and MUST persist dismissal.
6. **In-App Self-Updater & Packaging (`src/network/updater.rs`, `packaging/`)**
   - Always verify SHA-256 against `SHA256SUMS.txt` and delete staged downloads on mismatch or cancel.
   - In `packaging/windows/ruvia.iss`, keep Pascal `ShouldAutoLaunch` (Inno Setup 6 does NOT have `WizardVerySilent`).
   - In `.github/workflows/release.yml`, keep `runs-on: macos-latest` (never retired `macos-14`).
   - Keep `packaging/macos/build-dmg.sh` with **pure LF** line endings (0 CR bytes).
7. **Local STDIO MCP Server (`src/bin/ruvia_mcp.rs`, `src/mcp/`)**
   - Preserve all 32 tools (23 core collection/folder/request/env/history/execution tools + 9 Request Flow Builder tools: `list_flows`, `get_flow`, `create_flow`, `update_flow`, `delete_flow`, `validate_flow`, `run_flow`, `list_flow_runs`, `get_flow_run`), `tokio` `"io-std"` feature, disabled-by-default setting, permission gates, and secret redaction.
   - Keep `test_mcp_disabled_by_default_and_desktop_unaffected` synchronous (`#[test]`, NOT `#[tokio::test]`) so dropping `AppController`'s internal Tokio runtime never panics.
8. **Request Flow Builder (`src/core/flow/`, `src/ui/screens/flow_*.rs`, migration `005_request_flows.sql`)**
   - Always reuse `HttpExecutor` and `VariableResolver` (never create a second HTTP engine or duplicate saved request payloads inside Flow nodes).
   - Keep `mark_interrupted_flow_runs()` on startup so interrupted runs are never marked successful.
   - Keep HTTP 200 distinct from business/assertion success, encrypt secret flow variables at rest (AES-256-GCM), redact all secrets from logs/console/snapshots/MCP outputs, and never export secrets by default.

---

## 3. Windows PowerShell 5.1 & Build Hygiene

- Shell on this machine is **Windows PowerShell 5.1**: never use `&&` or `||`. Chain with `; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }`.
- Run `.ps1` scripts via `powershell -ExecutionPolicy Bypass -File .\packaging\windows\build-installer.ps1 ...`.
- **Never kill a running `ruvia.exe` or `ruvia-mcp.exe`** unexpectedly. If Windows locks `target\release\ruvia.exe` or `ruvia-mcp.exe` during a local release build, safely rename the locked file to `*.exe.old.<timestamp>` (startup cleanup removes stale backups).

---

## 4. Mandatory Verification Gate

Before concluding any code or packaging edit, run and verify **all** of these pass:
1. `cargo fmt --check`
2. `cargo clippy --all-targets -- -D warnings`
3. `cargo test` (all integration & unit tests green)
4. Zero `.unwrap(` or `.expect(` outside `#[cfg(test)]` in `src/`
5. If `packaging/macos/build-dmg.sh` was touched: verify `0` CR (`\r`) bytes

---

## 5. Git Commit & Release Hygiene

- **Never stage or commit**: `ss.png`, `prompt*.md`, `*-spec.md`, `*.har`, `/dist`, `graphify-out/`, `*.db`, `*.key`.
- Note: `DESIGN.md` and `PRODUCT.md` are currently listed in `.gitignore`—confirm before force-adding them.
- Release workflow (`.github/workflows/release.yml`) triggers only on pushed `v*` tags (e.g., `git tag -a vX.Y.Z ...` + `git push origin vX.Y.Z`), NOT on plain `main` commits.
