<p align="center">
  <img src="assets/banner.png" alt="Ruvia — API Development Workspace" width="380" />
</p>

<h1 align="center">Ruvia</h1>

<p align="center">
  A fast, local-first, cross-platform HTTP API client and development workspace built in pure Rust.
</p>

---

## Overview

**Ruvia** is a lightweight native desktop application (`egui`/`eframe` + `tokio` + `reqwest` + `rusqlite`) for designing, organizing, sending, inspecting, and testing HTTP APIs. No cloud account, no browser runtime, and no telemetry—everything stays on your machine with encrypted local secret storage.

<p align="center">
  <img src="assets/screenshot-dark.jpg" alt="Ruvia — Desktop Workspace (Obsidian & Chalk Dark Theme)" width="100%" />
</p>

## Request Flow Builder

Design, test, debug, and automate multi-step API workflows visually on an interactive node canvas — completely local-first, reusing Ruvia's core `HttpExecutor`, `VariableResolver`, and AES-256-GCM secret store.

<p align="center">
  <img src="assets/ruvia-flow.png" alt="Ruvia — Request Flow Builder Canvas, Conditional Branching & Live Run Results" width="100%" />
</p>

- **Visual Node Canvas & Conditional Branching:** Connect `Start`, `Request`, `Condition` (`True` / `False` branches), and `End` (`Success` / `Failure`) nodes with zoom, pan, fit, auto-layout, minimap, undo/redo, and pre-run graph/cycle validation.
- **Flow-Local Request & Header Overrides:** Override HTTP method, URL, headers (merge or replace), query params, auth, and body strictly inside a Flow — or build custom Flow-only requests — **without ever modifying saved requests in your Collections**.
- **1-Click Variable & Assertion Extraction:** Browse any node response in the interactive **JSON Tree (`+ Extract`)** or **Headers** view and click `+ Var` / `+ Assert` on any field (or use **Quick Pick from Last Response** in the Inspector).
- **Test Data / Dataset & Iteration Runner:** Run manual tables or import **CSV** / **JSON** datasets with column-to-variable mapping, type validation, strict per-iteration variable isolation, bounded repeat modes, and configurable delays.
- **Setup & Teardown Lifecycle:** Deterministic `Setup → Main Flow → Teardown → Final Report` lifecycle that attempts cleanup even on main-flow failures, with `require_created_var` safety guards and Dry-Run Preview.
- **JSON Schema & Performance Assertions:** Strict pure-Rust JSON Schema validation (`Draft 2020-12 / Draft-07` core subset, zero coercion) plus `ResponseTimeLessThan`, `ResponseSizeLessThan`, and `TotalFlowDurationLessThan` performance thresholds reported separately from HTTP/Business assertions.
- **Live Flow Debugger:** Set breakpoints (`Before`, `After`, `On Failure`, `On Assertion Failure`), pause/continue/step/soft-stop/hard-stop, and inspect redacted resolved requests and live runtime variables.
- **Persistent Test Reports & Native `.ruviaflow` Packages:** Filterable run history with side-by-side **Report A vs B** comparison, optional body retention (off by default), and native `.ruviaflow` export/import wizards that strip secrets and safely remap UUIDs.

## Key Features

- **Monochrome-First Dark & Light Themes**
  - Switch instantly between **Obsidian & Chalk (Dark)**, **Crisp Paper (Light)**, and **System** themes from the header bar or Settings.
  - High-contrast interaction states verified against WCAG AA (>= 4.5:1) across normal, hovered, selected, focused, drag-source, and drop-target rows.
  - Resizable sidebar and side-by-side or stacked editor/response layouts.
- **Full HTTP Request Builder**
  - Methods: `GET`, `POST`, `PUT`, `PATCH`, `DELETE`, `HEAD`, `OPTIONS`, and custom methods.
  - Query parameters with automatic URL sync, percent-encoding, repeated key preservation, and `{{variable}}` templates.
  - Headers table, bulk editor, common header suggestions, and effective header preview.
  - Authentication: No Auth, Bearer Token, Basic Auth, API Key (header or query), OAuth 2.0, and Custom Header—masked by default with reveal toggle.
  - Request bodies: None, JSON (with live validation, formatting, and syntax highlighting safe for large payloads), Text, XML, HTML, URL-encoded Form, Multipart Form (text & file uploads), and Binary File upload.
  - Per-request timeout, redirect handling, TLS verification toggle (with explicit warning when disabled), proxy settings, and cookie jar support.
- **Async Execution & Response Inspector**
  - Non-blocking `tokio` + `reqwest` (Rustls) execution with mid-flight cancellation and streaming response size caps.
  - Inline status pill, duration (`ms`), size, and duration bar.
  - Views: **Pretty**, collapsible JSON **Tree** (copy value / copy path), **Raw**, safe **Preview** (images rendered safely; HTML source-only, never executed), **Headers**, **Cookies**, and **Tests**.
  - Search within response, wrap toggle, copy as cURL, and save response body to disk.
- **Organization: Collections, Favorites, Pins & Drag-and-Drop**
  - Multiple workspaces, collections, and arbitrarily nested folders.
  - Independent **Favorites** (star bookmark + sidebar section + filter toggle) and **Pinned** (quick-access sidebar section) persisted in SQLite.
  - Drag and drop **requests**, **folders** (preserving nested contents and IDs), and **collections** (reordering within a workspace), complete with auto-scroll, hover-to-expand collapsed folders, cycle protection, valid/invalid drop indicators, and inline **Undo (`Ctrl+Z`)**.
  - Keyboard-accessible **Move to...** dialog and explicit **Move Collection to Workspace...** action.
- **Complete Tab Management**
  - Right-click context menu: **Close**, **Close Others**, **Close Tabs to the Right**, **Close Tabs to the Left**, **Close Saved Tabs**, **Close Unmodified**, **Close All but Pinned**, **Close All**, **Pin/Unpin Tab**, and **Duplicate Tab**.
  - Pointer hover cursor, non-selectable tab titles, hover close button, middle-click close, active tab indicator bar, overflow dropdown switcher, and consolidated **Save / Discard / Cancel** dialog for unsaved changes.
- **Quick-Open & Command Palette**
  - **Quick-Open (`Ctrl+P`)** searches across requests, collections, and folders with keyboard navigation and preserved search query.
  - **Command Palette (`Ctrl+K`)** runs workspace, tab, theme, layout, import/export, and undo actions directly from the keyboard.
- **Import, Export & Code Generation**
  - Streaming **HAR 1.2 (`.har`)** import (skips huge response payloads for speed and groups requests into host-based folders), **Postman Collection v2.1**, **Postman Environment**, **OpenAPI 3.0 / 3.1 (JSON/YAML)**, **cURL**, and **Native Backup**.
  - Preview summary, warnings, transactional import, secret detection warning, and one-click secret redaction on export.
  - Code snippet generation for **cURL**, **Rust (`reqwest`)**, **JavaScript (`fetch`)**, and **Python (`requests`)**.
- **Testing & History**
  - Declarative assertions (status, response time, headers, body contains/excludes/regex, JSON path).
  - Sequential **Collection / Folder Runner** with configurable delay, cancel button, and JSON result export.
  - Searchable request history with method/status filters, retention pruning, and automatic redaction of sensitive headers.

## Tech Stack & Architecture

| Layer | Technology |
| --- | --- |
| UI & Windowing | `eframe` / `egui 0.31` (`glow` backend), `egui_extras`, `rfd` |
| Async Runtime & HTTP | `tokio`, `reqwest 0.12` (Rustls, streaming, cookies, multipart) |
| Storage & Migrations | `rusqlite 0.32` (bundled SQLite, WAL mode, foreign keys) |
| Security | `aes-gcm` (AES-256-GCM local secret encryption), `rand`, `base64` |
| Serialization | `serde`, `serde_json`, `serde_yaml`, `toml` |

```text
src/
├── main.rs                 # Desktop entry point, window options & icon setup
├── bin/
│   └── ruvia_mcp.rs        # Console STDIO MCP server binary (`ruvia-mcp`)
├── lib.rs                  # Library root
├── config.rs               # Centralized app identity, repo URL & defaults
├── errors/                 # Typed AppError with actionable user messages
├── security/               # AES-256-GCM SecretStore & log/header redaction
├── settings/               # Theme, layout, proxy, history, network & MCP settings
├── history/                # Request history model & secret sanitization
├── mcp/                    # Transport-agnostic MCP service, 32 tools (incl. 9 Flow tools), policy & network guard
├── core/
│   ├── collection/         # Workspace, Collection, Folder, MoveItem & validation
│   ├── environment/        # 4-tier variable resolver (Request → Collection → Env → Global)
│   ├── flow/               # Request Flow Builder models, validation, engine, JSON Schema & .ruviaflow package
│   ├── request/            # HTTP methods, query parsing, bodies & auth models
│   ├── response/           # Response model, cookies, content detection & search
│   ├── testing/            # Declarative assertions & runner summary models
│   └── import_export/      # HAR, Postman v2.1, OpenAPI 3.x, cURL & Native backup
├── network/                # Async HttpExecutor, redirect-hop guard, auth, proxy & self-updater
├── storage/                # Database handle, migrations (v1–v6) & repositories
├── app/                    # AppController, state, flow state, undo, live DB sync & event channel
└── ui/                     # Theme tokens, vector icons, branding, layout, request & flow screens
packaging/
├── windows/                # Inno Setup 6 installer (`ruvia.iss`) & build script
├── macos/                  # Universal `.app` & `.dmg` packager (`build-dmg.sh`)
└── linux/                  # Linux desktop entry (`ruvia.desktop`)
.github/workflows/
└── release.yml             # Automated Windows, macOS & Linux GitHub Release pipeline
```

## Download & Installation

Pre-built packages are published on **[GitHub Releases](https://github.com/ghozifadilah/ruvia/releases)**:
- **Windows 10/11 Installer:** `Ruvia-Setup-<ver>-x64.exe` (includes both `ruvia.exe` and `ruvia-mcp.exe`, Start Menu shortcut, and optional Desktop shortcut)
- **Windows Portable ZIP:** `Ruvia-<ver>-win64-portable.zip` (pre-configured with `portable.flag` so all data stays inside `./data`)
- **macOS Universal (Apple Silicon & Intel):** `Ruvia-<ver>-macos-universal.dmg` (drag `Ruvia.app` into **Applications**; includes `ruvia-mcp` inside the app bundle)
  - *First launch (unsigned open-source build):* Right-click `Ruvia.app` → **Open**, or run `xattr -cr /Applications/Ruvia.app`.
- **Linux x64 Archive:** `Ruvia-<ver>-linux-x64.tar.gz`

To build the macOS DMG locally on macOS:

```bash
cargo build --release
bash packaging/macos/build-dmg.sh 0.1.1
```

To build the Windows installer locally (requires [Inno Setup 6](https://jrsoftware.org/isinfo.php)):

```powershell
.\packaging\windows\build-installer.ps1 -Version 0.1.0
```

Outputs are written to `dist/` (`Ruvia-Setup-0.1.0-x64.exe`, `Ruvia-0.1.0-win64-portable.zip`, and `SHA256SUMS.txt`).

You can also check for new versions and apply verified **in-app updates** manually inside **About Ruvia** or via the Command Palette (`Ctrl+K` → **Check for Updates**). Ruvia downloads the release package from GitHub Releases, verifies its **SHA-256** checksum against `SHA256SUMS.txt`, and installs & restarts in one click—no background telemetry or auto-polling.

## Prerequisites

- **Rust** stable toolchain (`1.82+` recommended)
- **Windows:** MSVC Build Tools & Windows SDK (for linking and embedding `assets/ruvia.ico`)
- **Linux:** `libgtk-3-dev`, `libx11-dev`, `libwayland-dev` (required by `eframe`/`rfd`)
- **macOS:** Xcode Command Line Tools

## Build, Run & Test

```bash
# Clone the repository
git clone https://github.com/ghozifadilah/ruvia.git
cd ruvia

# Run in development mode
cargo run

# Run formatting, lints, and test suite
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test

# Build optimized release binary
cargo build --release
```

On Windows, the release executable is generated at `target\release\ruvia.exe` with the embedded application icon (`assets/ruvia.ico`).

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `Ctrl + Enter` | Send active request |
| `Ctrl + S` | Save active request |
| `Ctrl + N` | New request tab |
| `Ctrl + Shift + N` | New collection |
| `Ctrl + K` | Command palette |
| `Ctrl + P` | Quick-open (requests, collections, folders) |
| `Ctrl + F` | Focus response search |
| `Ctrl + W` | Close active tab |
| `Ctrl + Shift + W` | Close all unpinned tabs |
| `Ctrl + Tab` / `Ctrl + Shift + Tab` | Next / previous open tab |
| `Ctrl + Z` | Undo last move or reorder |
| `Ctrl + ,` | Open settings |

*(Use `Cmd` in place of `Ctrl` on macOS.)*

## Local Storage, Portable Mode & Security

- **Default data directory:** OS local app data folder containing `ruvia.db` and `master.key`.
- **Portable mode:** Place an empty `portable.flag` file beside the executable to store data in `./data` instead.
- **Secret encryption:** Secret environment, global, and collection variables are encrypted at rest using **AES-256-GCM** with a local random 32-byte key (`master.key`). Back up `ruvia.db` and `master.key` together to keep secrets decryptable.
- **Privacy:** Zero telemetry, no cloud sync, TLS verification enabled by default, sensitive headers redacted from logs and history, and response HTML/JS is never executed.
- **Migrations:** Database migrations live in `src/storage/migrations/` (`001_initial_schema` through `006_flow_part2`). Existing databases are automatically backed up to `*.bak.<timestamp>` before upgrading.

## Import / Export Compatibility

| Format | Import | Export | Notes |
| --- | :---: | :---: | --- |
| HAR 1.2 (`.har`) | Yes | Yes | Streaming request parser; skips response bodies for speed; folds cookies into `Cookie` header when absent; groups by host when multiple hosts exist. |
| Postman Collection v2.1 | Yes | Yes | Preserves nested folders, params, headers, bodies, basic/bearer/apikey auth, and variables. JS scripts are skipped for safety. |
| Postman Environment | Yes | Yes | Preserves enabled state and secret flag. |
| OpenAPI 3.0 / 3.1 | Yes (JSON/YAML) | Yes (3.0 JSON/YAML) | Servers map to `{{base_url}}`, tags map to folders, JSON schemas generate example bodies. |
| cURL | Yes | Yes | Parses `-X`, `-H`, `-d`/`--data-raw`, `-F`, `-u`, `-b`, `-A`, `-k`, `-L`, and URL query params. |
| Native Backup | Yes | Yes | Lossless workspace backup (`ruvia_backup`) with fresh ID regeneration on import. |

## Packaging

- **Windows 10/11:** `cargo build --release` produces `target\release\ruvia.exe` (`windows_subsystem = "windows"`, icon embedded via `build.rs` + `winresource`) and the companion console STDIO binary `target\release\ruvia-mcp.exe`.
- **Linux:** Build with `cargo build --release` and install `packaging/linux/ruvia.desktop` alongside the binary and icon.
- **macOS:** Build with `cargo build --release` and bundle inside `Ruvia.app`.

## MCP Integration (Local STDIO)

Ruvia includes an optional, **disabled-by-default**, local-first **Model Context Protocol (MCP)** server (`ruvia-mcp`) over **STDIO** (JSON-RPC 2.0) — no open TCP ports and no cloud dependency — exposing **32 tools** across workspaces, collections, **folders** (`create_folder`, `update_folder`, `move_folder`, `delete_folder`), requests, cURL import, environments, history, execution, cancellation, and **Request Flows** (`list_flows`, `get_flow`, `create_flow`, `update_flow`, `delete_flow`, `validate_flow`, `run_flow`, `list_flow_runs`, `get_flow_run`).

1. Open **Settings → Integrations** (or run `MCP Integration Settings` from the Command Palette `Ctrl+K`).
2. Toggle **Enable local MCP integration (STDIO)** and configure granular permissions (**Read**, **Create**, **Edit**, **Execute**, **Delete**).
3. Copy the ready-to-use `mcpServers` JSON snippet into your AI client configuration:
   - **Antigravity (`agy`):** `~/.gemini/config/mcp_config.json`
   - **Claude Desktop:** `claude_desktop_config.json`
   - **Cursor:** `.cursor/mcp.json`

Safety guardrails enforced on every MCP call:
- **Always-on secret redaction** across environments, requests, history, HTTP responses, error diagnostics, and the activity log.
- **Execution confirmation policy** (`Always confirm` by default, `Auto-allow GET / HEAD / OPTIONS`, or `Auto-allow all methods` with warning).
- **Network target guard** blocking loopback, RFC1918 private networks, link-local, and cloud metadata addresses on initial requests and every redirect hop unless explicitly enabled.
- **Safe cURL parsing** (`create_request_from_curl`) as data only — never executes shell commands and never overwrites duplicate request names.
- **Live SQLite sync** via `PRAGMA data_version` so requests created or modified by AI appear automatically in the Ruvia desktop app.

## Contributing

Contributions, bug reports, and feature suggestions are welcome! Please run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` before opening a pull request.
