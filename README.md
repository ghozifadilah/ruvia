<p align="center">
  <img src="assets/Logo%20Monokrom%20Maskot%20Ruvia%20Berkode.png" alt="Ruvia — API Development Workspace" width="380" />
</p>

<h1 align="center">Ruvia</h1>

<p align="center">
  A fast, local-first, cross-platform HTTP API client and development workspace built in pure Rust.
</p>

---

## Overview

**Ruvia** is a lightweight native desktop application (`egui`/`eframe` + `tokio` + `reqwest` + `rusqlite`) for designing, organizing, sending, inspecting, and testing HTTP APIs. No cloud account, no browser runtime, and no telemetry—everything stays on your machine with encrypted local secret storage.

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
├── main.rs                 # Entry point, window options & icon setup
├── lib.rs                  # Library root
├── config.rs               # Centralized app identity & defaults
├── errors/                 # Typed AppError with actionable user messages
├── security/               # AES-256-GCM SecretStore & log/header redaction
├── settings/               # Theme, layout, proxy, history & network settings
├── history/                # Request history model & secret sanitization
├── core/
│   ├── collection/         # Workspace, Collection, Folder, MoveItem & validation
│   ├── environment/        # 4-tier variable resolver (Request → Collection → Env → Global)
│   ├── request/            # HTTP methods, query parsing, bodies & auth models
│   ├── response/           # Response model, cookies, content detection & search
│   ├── testing/            # Declarative assertions & runner summary models
│   └── import_export/      # HAR, Postman v2.1, OpenAPI 3.x, cURL & Native backup
├── network/                # Async HttpExecutor, auth artifacts & proxy builder
├── storage/                # Database handle, migrations (v1–v3) & repositories
├── app/                    # AppController, state, undo & background event channel
└── ui/                     # Theme tokens, vector icons, branding, layout & screens
```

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
- **Migrations:** Database migrations live in `src/storage/migrations/` (`001_initial_schema`, `002_favorites_and_pins`, `003_collection_sort_order`). Existing databases are automatically backed up to `*.bak.<timestamp>` before upgrading.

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

- **Windows 10/11:** `cargo build --release` produces `target\release\ruvia.exe` (`windows_subsystem = "windows"`, icon embedded via `build.rs` + `winresource`).
- **Linux:** Build with `cargo build --release` and install `packaging/linux/ruvia.desktop` alongside the binary and icon.
- **macOS:** Build with `cargo build --release` and bundle inside `Ruvia.app`.

## Contributing

Contributions, bug reports, and feature suggestions are welcome! Please run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` before opening a pull request.
