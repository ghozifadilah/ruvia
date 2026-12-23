<p align="center">
  <img src="assets/banner.png" alt="Ruvia — API Development Workspace" width="320" />
</p>

<h1 align="center">Ruvia</h1>

<p align="center">
  Fast, local-first, cross-platform HTTP API client &amp; visual flow workspace built in pure Rust.
</p>

<p align="center">
  <a href="https://github.com/ghozifadilah/ruvia/releases">Releases</a> ·
  <a href="#request-flow-builder">Flow Builder</a> ·
  <a href="#features">Features</a> ·
  <a href="#installation">Install</a> ·
  <a href="#mcp-integration">MCP</a> ·
  <a href="#development">Development</a>
</p>

---

**Ruvia** is a native desktop app (`egui`/`eframe` + `tokio` + `reqwest` + `rusqlite`) for designing, testing, and automating HTTP APIs. No cloud account, no Electron, no telemetry — all data stays local with **AES-256-GCM** secret encryption.

<p align="center">
  <img src="assets/screenshot-dark.jpg" alt="Ruvia Desktop Workspace (Dark Theme)" width="100%" />
</p>

## Request Flow Builder

Chain multi-step API workflows on an interactive node canvas with conditional branching, assertions, debugging, and datasets.

<p align="center">
  <img src="assets/ruvia-flow.png" alt="Ruvia Request Flow Builder" width="100%" />
</p>

| Capability | Summary |
| --- | --- |
| **Visual Canvas** | `Start`, `Request`, `Condition` (`True`/`False`), and `End` nodes with zoom, pan, minimap, auto-layout, undo/redo, and cycle validation |
| **Flow-Local Overrides** | Edit method, URL, headers, params, auth, or body inside a Flow (or add standalone Flow requests) without touching Collection requests |
| **1-Click Extraction** | Click `+ Var` / `+ Assert` directly on **JSON Tree** or **Headers** rows, or use **Quick Pick** in the Inspector |
| **Datasets & Iterations** | Manual tables or CSV/JSON imports with type validation, strict per-row variable isolation, and bounded repeat modes |
| **Setup & Teardown** | `Setup → Main → Teardown → Report` lifecycle with `require_created_var` safety guards and Dry-Run Preview |
| **Schema & Perf Checks** | Strict JSON Schema validation (`Draft 2020-12 / Draft-07` subset) plus time/size/total-duration performance assertions |
| **Live Debugger** | Node breakpoints (`Before`, `After`, `On Failure`, `On Assertion Failure`), Step/Continue/Stop, and redacted live variable inspector |
| **Reports & `.ruviaflow`** | Searchable history, **Report A vs B** comparison, and native `.ruviaflow` export/import wizards (secrets stripped, UUIDs remapped) |

## Features

| Area | Highlights |
| --- | --- |
| **HTTP Builder** | Standard & custom methods, URL-synced query params, headers table/bulk editor, 6 auth modes (masked by default), and 8 body types with preserved drafts (`None`, `JSON`, `Text`, `XML`, `HTML`, `Form`, `Multipart`, `Binary`) |
| **Response Inspector** | Non-blocking Rustls execution with cancel support; **Pretty**, **Tree**, **Raw** (preserves server key order), safe **Preview** (HTML never executed), **Headers**, **Cookies**, **Tests**, search, copy as cURL, and save to disk |
| **Organization & Tabs** | Workspaces, nested folders, **Favorites**, **Pins**, drag-and-drop with **Undo (`Ctrl+Z`)**, **Quick-Open (`Ctrl+P`)**, **Command Palette (`Ctrl+K`)**, and full tab context menu with Save/Discard/Cancel prompts |
| **Themes & Layout** | **Dark**, **Light**, and **System** themes (WCAG AA contrast), draggable clipped splitters, and side-by-side or stacked layout |
| **Testing & History** | Declarative assertions, sequential Collection/Folder Runner, and searchable redacted request history with retention pruning |
| **Code Gen & Updates** | Export snippets for **cURL**, **Rust**, **JS (`fetch`)**, and **Python**; manual in-app self-updater with **SHA-256** verification |

## Import / Export

| Format | Import | Export | Notes |
| --- | :---: | :---: | --- |
| **`.ruviaflow`** (Flows) | Yes | Yes | Native Ruvia Flow package; strips secrets and remaps IDs |
| **HAR 1.2 (`.har`)** | Yes | Yes | Streaming parser; skips large response bodies; auto-groups by host |
| **Postman v2.1** | Yes | Yes | Collections & environments; JS scripts skipped for safety |
| **OpenAPI 3.0 / 3.1** | JSON / YAML | 3.0 JSON / YAML | Maps servers to `{{base_url}}`, tags to folders, schemas to sample bodies |
| **cURL** | Yes | Yes | Parses headers, data, forms, auth, cookies, and query params safely |
| **Native Backup** | Yes | Yes | Lossless `ruvia_backup` with regenerated IDs on import |

## Installation

Download pre-built binaries from **[GitHub Releases](https://github.com/ghozifadilah/ruvia/releases)** (all verified via `SHA256SUMS.txt`):

| Platform | Package | Notes |
| --- | --- | --- |
| **Windows 10/11** | `Ruvia-Setup-<ver>-x64.exe` | Installer bundling `ruvia.exe` & `ruvia-mcp.exe` |
| **Windows Portable** | `Ruvia-<ver>-win64-portable.zip` | Includes `portable.flag` (data stored in `./data`) |
| **macOS Universal** | `Ruvia-<ver>-macos-universal.dmg` | Apple Silicon & Intel. Unsigned build: right-click → **Open** or `xattr -cr /Applications/Ruvia.app` |
| **Linux x64** | `Ruvia-<ver>-linux-x64.tar.gz` | Includes `ruvia`, `ruvia-mcp`, icon & `.desktop` file |

> **In-app updates:** Open **About Ruvia** or `Ctrl+K` → **Check for Updates**. Checks are strictly manual (no background polling) and verify SHA-256 before installing.

## MCP Integration

Ruvia ships an optional, **disabled-by-default** local **STDIO MCP server** (`ruvia-mcp`, **32 tools**) covering workspaces, collections, **folders**, requests, cURL import, environments, history, execution, and **Request Flows** (`list_flows`, `get_flow`, `create_flow`, `update_flow`, `delete_flow`, `validate_flow`, `run_flow`, `list_flow_runs`, `get_flow_run`).

1. Open **Settings → Integrations** (or `Ctrl+K` → **MCP Integration Settings**).
2. Enable **local MCP integration (STDIO)** and choose granular permissions (`Read`, `Create`, `Edit`, `Execute`, `Delete`).
3. Paste the generated `mcpServers` JSON into your client config:
   - **Antigravity (`agy`):** `~/.gemini/config/mcp_config.json`
   - **Claude Desktop:** `claude_desktop_config.json`
   - **Cursor:** `.cursor/mcp.json`

Built-in safeguards: always-on secret redaction, execution confirmation policies, private/metadata network guard (including redirect hops), data-only cURL parsing, and live SQLite sync via `PRAGMA data_version`.

## Keyboard Shortcuts

| Shortcut | Action | Shortcut | Action |
| --- | --- | --- | --- |
| `Ctrl + Enter` | Send request / run flow | `Ctrl + W` | Close active tab |
| `Ctrl + S` | Save active item | `Ctrl + Shift + W` | Close unpinned tabs |
| `Ctrl + N` | New request tab | `Ctrl + Tab` | Next / prev tab |
| `Ctrl + Shift + N` | New collection | `Ctrl + F` | Search response |
| `Ctrl + P` | Quick-open | `Ctrl + Z` | Undo move / flow edit |
| `Ctrl + K` | Command palette | `Ctrl + ,` | Settings |

*(Use `Cmd` instead of `Ctrl` on macOS.)*

## Storage & Security

- **Data location:** OS local app data folder (`ruvia.db` + `master.key`), or `./data` when `portable.flag` sits beside the binary.
- **Encryption:** Secret variables are encrypted at rest with **AES-256-GCM** — back up `ruvia.db` and `master.key` together.
- **Privacy:** Zero telemetry, TLS verification on by default, automatic header redaction, and automatic `*.bak.<timestamp>` DB backups before migrations (`001`–`006`).

## Development

**Prerequisites:** Rust stable (`1.82+`), MSVC Build Tools (Windows), `libgtk-3-dev libx11-dev libwayland-dev` (Linux), or Xcode CLT (macOS).

```bash
git clone https://github.com/ghozifadilah/ruvia.git
cd ruvia

cargo run                                     # Dev mode
cargo fmt --check                             # Format check
cargo clippy --all-targets -- -D warnings     # Strict lint
cargo test                                    # Full test suite
cargo build --release                         # Optimized binaries
```

**Local packaging:**
- **Windows** (Inno Setup 6): `.\packaging\windows\build-installer.ps1 -Version 0.2.1`
- **macOS:** `bash packaging/macos/build-dmg.sh 0.2.1`

<details>
<summary><strong>Tech Stack &amp; Project Structure</strong></summary>

| Layer | Crates |
| --- | --- |
| UI & Windowing | `eframe` / `egui 0.31` (`glow`), `egui_extras`, `rfd` |
| Async & HTTP | `tokio`, `reqwest 0.12` (Rustls, streaming, cookies, multipart) |
| Storage & Security | `rusqlite 0.32` (bundled WAL), `aes-gcm`, `sha2`, `rand`, `base64` |
| Serialization | `serde`, `serde_json` (`preserve_order`), `serde_yaml`, `toml` |

```text
src/
├── main.rs                  # Desktop entry point & window setup
├── bin/ruvia_mcp.rs         # Console STDIO MCP server (`ruvia-mcp`)
├── config.rs                # App identity, version & What's New highlights
├── errors/ security/ settings/ history/
├── mcp/                     # MCP service, 32 tools, policies & network guard
├── core/
│   ├── collection/ environment/ request/ response/ testing/ import_export/
│   └── flow/                # Flow models, validation, engine, JSON Schema & .ruviaflow
├── network/                 # HttpExecutor, redirect guard & SHA-256 self-updater
├── storage/                 # SQLite handle, migrations (001–006) & repositories
├── app/                     # AppController, state, flow state & undo
└── ui/                      # Theme, icons, branding, layout, request & flow screens
packaging/                   # Windows (Inno Setup), macOS (.dmg) & Linux (.desktop)
.github/workflows/release.yml
```

</details>

## Contributing

Contributions and bug reports are welcome. Please make sure `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` pass before opening a pull request.
