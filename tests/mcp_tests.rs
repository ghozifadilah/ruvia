use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::{oneshot, Mutex};

use ruvia::app::AppController;
use ruvia::core::collection::{Collection, Folder};
use ruvia::core::environment::{Environment, Variable};
use ruvia::core::request::{ApiRequest, AuthConfig, HttpMethod, KeyValuePair};
use ruvia::core::testing::{Assertion, AssertionRule};
use ruvia::errors::AppError;
use ruvia::mcp::network_guard::{validate_url_target, NetworkGuardPolicy};
use ruvia::mcp::server::McpStdioServer;
use ruvia::mcp::service::McpService;
use ruvia::mcp::tools::tool_definitions;
use ruvia::network::HttpExecutor;
use ruvia::settings::{McpConfirmationPolicy, McpPermissions};
use ruvia::storage::Database;

fn setup_db_with_mcp_enabled(
    perms: McpPermissions,
    policy: McpConfirmationPolicy,
    allow_private: bool,
) -> (Database, String, String) {
    let db = Database::open_in_memory().expect("in-memory db");
    let repo = db.repo();
    let ws = repo.list_workspaces().expect("workspaces")[0].clone();

    let mut settings = repo.load_settings().expect("load settings");
    settings.active_workspace_id = Some(ws.id.clone());
    settings.mcp.enabled = true;
    settings.mcp.permissions = perms;
    settings.mcp.confirmation_policy = policy;
    settings.mcp.allow_private_networks = allow_private;
    repo.save_settings(&settings).expect("save settings");

    let col = Collection::new(&ws.id, "MCP Test Collection");
    repo.upsert_collection(&col).expect("create collection");
    (db, ws.id, col.id)
}

fn all_permissions() -> McpPermissions {
    McpPermissions {
        read: true,
        create: true,
        edit: true,
        execute: true,
        delete: true,
    }
}

async fn spawn_mock_http_server(
    handler: impl Fn(String, String) -> (u16, Vec<(String, String)>, Vec<u8>, u64)
        + Send
        + Sync
        + 'static,
) -> String {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock server");
    let addr = listener.local_addr().expect("local addr");
    let handler = Arc::new(handler);

    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let h = handler.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let Ok(n) = socket.read(&mut buf).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let raw = String::from_utf8_lossy(&buf[..n]).into_owned();
                let first_line = raw.lines().next().unwrap_or("").to_string();
                let (status, headers, body, delay_ms) = h(first_line, raw);
                if delay_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }
                let reason = match status {
                    200 => "OK",
                    302 => "Found",
                    404 => "Not Found",
                    _ => "Status",
                };
                let mut head = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n",
                    body.len()
                );
                for (k, v) in headers {
                    head.push_str(&format!("{k}: {v}\r\n"));
                }
                head.push_str("\r\n");
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(&body).await;
                let _ = socket.shutdown().await;
            });
        }
    });

    format!("http://127.0.0.1:{}", addr.port())
}

#[tokio::test]
async fn test_stdio_server_initialize_list_tools_and_shutdown() {
    let (db, _, _) = setup_db_with_mcp_enabled(
        McpPermissions::default(),
        McpConfirmationPolicy::AlwaysAsk,
        false,
    );
    let server = McpStdioServer::new(McpService::new(db));

    let input = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"ping"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/list"}),
    ]
    .iter()
    .map(|v| format!("{v}\n"))
    .collect::<String>();

    let reader = BufReader::new(input.as_bytes());
    let output = Arc::new(Mutex::new(Vec::<u8>::new()));
    let writer = SharedVecWriter(output.clone());
    server.serve_io(reader, writer).await.expect("serve_io ok");

    let text = String::from_utf8(output.lock().await.clone()).expect("utf8");
    let lines: Vec<Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).expect("json frame"))
        .collect();
    assert_eq!(lines.len(), 3, "notifications must not emit responses");
    assert_eq!(lines[0]["id"], 1);
    assert_eq!(lines[0]["result"]["serverInfo"]["name"], "ruvia");
    assert_eq!(lines[1]["id"], 2);
    assert_eq!(lines[2]["id"], 3);

    let tools = lines[2]["result"]["tools"].as_array().expect("tools array");
    assert_eq!(tools.len(), tool_definitions().len());
    assert_eq!(tools.len(), 23);
    for tool in tools {
        assert!(tool["name"].is_string());
        assert!(tool["description"].is_string());
        assert_eq!(tool["inputSchema"]["type"], "object");
    }
}

#[test]
fn test_ruvia_mcp_binary_end_to_end_stdio() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bin = env!("CARGO_BIN_EXE_ruvia-mcp");

    let mut child = Command::new(bin)
        .args(["--data-dir", dir.path().to_str().expect("utf8 path")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn ruvia-mcp");

    let payload = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"ping"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"list_workspaces","arguments":{}}}),
    ]
    .iter()
    .map(|v| format!("{v}\n"))
    .collect::<String>();

    child
        .stdin
        .as_mut()
        .expect("stdin")
        .write_all(payload.as_bytes())
        .expect("write stdin");
    drop(child.stdin.take());

    let output = child.wait_with_output().expect("wait ruvia-mcp");
    assert!(
        output.status.success(),
        "ruvia-mcp exited unsuccessfully: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout_str = String::from_utf8(output.stdout).expect("utf8 stdout");
    let frames: Vec<Value> = stdout_str
        .lines()
        .map(|l| serde_json::from_str(l).expect("stdout must contain pure JSON-RPC frames"))
        .collect();
    assert_eq!(frames.len(), 4);

    let call_frame = frames
        .iter()
        .find(|f| f["id"] == 4)
        .expect("tools/call response");
    assert_eq!(
        call_frame["result"]["isError"], true,
        "MCP must start disabled by default"
    );
    let body_text = call_frame["result"]["content"][0]["text"]
        .as_str()
        .expect("text");
    assert!(body_text.contains("mcp_disabled"));
}

#[test]
fn test_mcp_disabled_by_default_and_desktop_unaffected() {
    let db = Database::open_in_memory().expect("db");
    let controller = AppController::with_database(db.clone()).expect("desktop controller");
    assert!(!controller.settings.mcp.enabled);
    drop(controller);

    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    rt.block_on(async {
        let service = McpService::new(db);
        let res = service.call_tool("list_workspaces", json!({})).await;
        assert!(res.is_error);
        assert_eq!(res.payload["error"], "mcp_disabled");
    });
}

#[tokio::test]
async fn test_discovery_tools_and_secret_redaction() {
    let (db, ws_id, col_id) = setup_db_with_mcp_enabled(
        McpPermissions::default(),
        McpConfirmationPolicy::AlwaysAsk,
        false,
    );
    let repo = db.repo();

    let folder = Folder::new(&col_id, None, "Auth");
    repo.upsert_folder(&folder).expect("folder");

    let mut req = ApiRequest::new(
        "Fetch Profile",
        HttpMethod::Get,
        "https://api.example.com/profile?api_key=query_secret_999&page=2",
    );
    req.collection_id = Some(col_id.clone());
    req.folder_id = Some(folder.id.clone());
    req.auth = AuthConfig::Bearer {
        token: "bearer_top_secret_12345".to_string(),
    };
    req.headers = vec![
        KeyValuePair::new("Authorization", "Bearer header_secret_67890"),
        KeyValuePair::new("X-API-Key", "apikey_secret_11111"),
        KeyValuePair::new("Cookie", "session=cookie_secret_22222"),
        KeyValuePair::new("Accept", "application/json"),
    ];
    req.params = vec![KeyValuePair::new("token", "param_secret_33333")];
    repo.upsert_request(&req).expect("request");

    let mut env = Environment::new(&ws_id, "Production");
    env.variables = vec![
        Variable::new("base_url", "https://api.example.com"),
        Variable::secret("api_token", "env_super_secret_88888"),
    ];
    repo.upsert_environment(&env).expect("env");

    let service = McpService::new(db);
    assert!(
        !service
            .call_tool("list_workspaces", json!({}))
            .await
            .is_error
    );
    assert!(
        !service
            .call_tool("list_collections", json!({ "workspace_id": ws_id }))
            .await
            .is_error
    );
    assert!(
        !service
            .call_tool("list_folders", json!({ "collection_id": col_id }))
            .await
            .is_error
    );
    assert!(
        !service
            .call_tool(
                "list_requests",
                json!({ "collection_id": col_id, "folder_id": folder.id })
            )
            .await
            .is_error
    );

    let req_out = service
        .call_tool("get_request", json!({ "request_id": req.id }))
        .await;
    assert!(!req_out.is_error);
    let req_dump = req_out.payload.to_string();
    for secret in [
        "query_secret_999",
        "bearer_top_secret_12345",
        "header_secret_67890",
        "apikey_secret_11111",
        "cookie_secret_22222",
        "param_secret_33333",
        "env_super_secret_88888",
    ] {
        assert!(!req_dump.contains(secret), "secret leaked: {secret}");
    }
    assert!(req_dump.contains("[REDACTED]"));

    let envs_out = service
        .call_tool("list_environments", json!({ "workspace_id": ws_id }))
        .await;
    assert!(!envs_out.is_error);
    assert!(!envs_out
        .payload
        .to_string()
        .contains("env_super_secret_88888"));

    let env_out = service
        .call_tool("get_environment", json!({ "environment_id": env.id }))
        .await;
    assert!(!env_out.is_error);
    let env_dump = env_out.payload.to_string();
    assert!(!env_dump.contains("env_super_secret_88888"));
    assert!(env_dump.contains("[REDACTED]"));
    assert!(env_dump.contains("https://api.example.com"));
}

#[tokio::test]
async fn test_create_update_duplicate_move_delete_request() {
    let (db, ws_id, col1_id) =
        setup_db_with_mcp_enabled(all_permissions(), McpConfirmationPolicy::AlwaysAsk, false);
    let repo = db.repo();
    let col2 = Collection::new(&ws_id, "Second Collection");
    repo.upsert_collection(&col2).expect("col2");
    let folder = Folder::new(&col2.id, None, "Moved");
    repo.upsert_folder(&folder).expect("folder");

    let service = McpService::new(db);
    let created = service
        .call_tool(
            "create_request",
            json!({
                "collection_id": col1_id,
                "name": "List Users",
                "method": "GET",
                "url": "https://api.example.com/users"
            }),
        )
        .await;
    assert!(!created.is_error);
    let req_id = created.payload["request_id"]
        .as_str()
        .expect("id")
        .to_string();

    let updated = service
        .call_tool(
            "update_request",
            json!({
                "request_id": req_id,
                "method": "POST",
                "url": "https://api.example.com/v2/users",
                "body": { "kind": "json", "content": "{\"name\":\"Ada\"}" }
            }),
        )
        .await;
    assert!(!updated.is_error);
    let changed = updated.payload["changed_fields"]
        .as_array()
        .expect("changed_fields");
    assert_eq!(changed.len(), 3);

    let dup = service
        .call_tool(
            "duplicate_request",
            json!({ "request_id": req_id, "new_name": "List Users Dup" }),
        )
        .await;
    assert!(!dup.is_error);
    let dup_id = dup.payload["request_id"]
        .as_str()
        .expect("dup_id")
        .to_string();
    assert_ne!(dup_id, req_id);

    let moved = service
        .call_tool(
            "move_request",
            json!({
                "request_id": req_id,
                "target_collection_id": col2.id,
                "target_folder_id": folder.id
            }),
        )
        .await;
    assert!(!moved.is_error);
    let fetched = repo.get_request(&req_id).expect("get").expect("exists");
    assert_eq!(fetched.collection_id.as_deref(), Some(col2.id.as_str()));
    assert_eq!(fetched.folder_id.as_deref(), Some(folder.id.as_str()));

    let unconfirmed_del = service
        .call_tool("delete_request", json!({ "request_id": req_id }))
        .await;
    assert!(unconfirmed_del.is_error);
    assert_eq!(unconfirmed_del.payload["confirmation_required"], true);
    assert!(repo.get_request(&req_id).expect("get").is_some());

    let confirmed_del = service
        .call_tool(
            "delete_request",
            json!({ "request_id": req_id, "confirmed": true }),
        )
        .await;
    assert!(!confirmed_del.is_error);
    assert!(repo.get_request(&req_id).expect("get").is_none());
}

#[tokio::test]
async fn test_create_request_from_curl_valid_warnings_duplicates_draft_and_no_shell() {
    let (db, _, col_id) =
        setup_db_with_mcp_enabled(all_permissions(), McpConfirmationPolicy::AlwaysAsk, false);
    let marker = tempfile::tempdir()
        .expect("tempdir")
        .path()
        .join("pwned.txt");
    let service = McpService::new(db.clone());

    let curl_cmd = format!(
        "curl -X POST 'https://api.example.com/items' --unknown-flag -H 'Content-Type: application/json' -d '{{\"note\":\"$(echo injected > {})\"}}'",
        marker.display()
    );

    let first = service
        .call_tool(
            "create_request_from_curl",
            json!({
                "collection_id": col_id,
                "curl": curl_cmd,
                "name": "Create Item"
            }),
        )
        .await;
    assert!(!first.is_error);
    assert!(
        !marker.exists(),
        "cURL parser must NEVER execute shell commands"
    );
    let id1 = first.payload["request_id"]
        .as_str()
        .expect("id1")
        .to_string();
    let warnings = first.payload["warnings"].as_array().expect("warnings");
    assert!(!warnings.is_empty(), "unsupported flag must emit warning");

    // Duplicate name must create a distinct UUID rather than overwriting.
    let second = service
        .call_tool(
            "create_request_from_curl",
            json!({
                "collection_id": col_id,
                "curl": "curl https://api.example.com/items",
                "name": "Create Item"
            }),
        )
        .await;
    assert!(!second.is_error);
    let id2 = second.payload["request_id"]
        .as_str()
        .expect("id2")
        .to_string();
    assert_ne!(id1, id2);
    assert_eq!(
        db.repo()
            .list_requests_in_collection(&col_id)
            .expect("list")
            .len(),
        2
    );

    // Incomplete cURL without draft flag fails cleanly.
    let fail = service
        .call_tool(
            "create_request_from_curl",
            json!({
                "collection_id": col_id,
                "curl": "curl -X POST"
            }),
        )
        .await;
    assert!(fail.is_error);

    // Incomplete cURL with save_as_draft_if_incomplete saves a draft request.
    let draft = service
        .call_tool(
            "create_request_from_curl",
            json!({
                "collection_id": col_id,
                "curl": "curl -X POST",
                "name": "Incomplete Draft",
                "save_as_draft_if_incomplete": true
            }),
        )
        .await;
    assert!(!draft.is_error);
    assert_eq!(draft.payload["saved_as_draft"], true);
}

#[tokio::test]
async fn test_granular_permissions_enforcement() {
    let none = McpPermissions {
        read: false,
        create: false,
        edit: false,
        execute: false,
        delete: false,
    };
    let (db, _, col_id) = setup_db_with_mcp_enabled(none, McpConfirmationPolicy::AllowAll, true);
    let req = ApiRequest::new("Existing", HttpMethod::Get, "https://example.com");
    let mut saved = req.clone();
    saved.collection_id = Some(col_id.clone());
    db.repo().upsert_request(&saved).expect("save");

    let service = McpService::new(db);
    for (tool, args) in [
        ("list_workspaces", json!({})),
        (
            "create_folder",
            json!({"collection_id": col_id, "name": "Blocked Folder"}),
        ),
        (
            "update_folder",
            json!({"folder_id": "fake-id", "name": "Renamed"}),
        ),
        (
            "move_folder",
            json!({"folder_id": "fake-id", "target_collection_id": col_id}),
        ),
        (
            "delete_folder",
            json!({"folder_id": "fake-id", "confirmed": true}),
        ),
        (
            "create_request",
            json!({"collection_id": col_id, "name": "X", "method": "GET", "url": "https://example.com"}),
        ),
        (
            "update_request",
            json!({"request_id": saved.id, "name": "Y"}),
        ),
        (
            "send_request",
            json!({"request_id": saved.id, "confirmed": true}),
        ),
        (
            "delete_request",
            json!({"request_id": saved.id, "confirmed": true}),
        ),
    ] {
        let out = service.call_tool(tool, args).await;
        assert!(out.is_error, "{tool} must be denied");
        assert_eq!(out.payload["error"], "permission_denied");
    }
}

#[tokio::test]
async fn test_execution_confirmation_policies() {
    let base_url = spawn_mock_http_server(|line, _| {
        (
            200,
            vec![("Content-Type".to_string(), "application/json".to_string())],
            json!({ "echo": line }).to_string().into_bytes(),
            0,
        )
    })
    .await;

    let (db, _, col_id) =
        setup_db_with_mcp_enabled(all_permissions(), McpConfirmationPolicy::AlwaysAsk, true);
    let repo = db.repo();

    let mut get_req = ApiRequest::new("Get Item", HttpMethod::Get, format!("{base_url}/get"));
    get_req.collection_id = Some(col_id.clone());
    repo.upsert_request(&get_req).expect("get");

    let mut post_req = ApiRequest::new("Post Item", HttpMethod::Post, format!("{base_url}/post"));
    post_req.collection_id = Some(col_id.clone());
    repo.upsert_request(&post_req).expect("post");

    let service = McpService::new(db.clone());

    // AlwaysAsk blocks GET without confirmed=true.
    let res = service
        .call_tool("send_request", json!({ "request_id": get_req.id }))
        .await;
    assert!(res.is_error);
    assert_eq!(res.payload["confirmation_required"], true);

    // AllowSafeMethods auto-allows GET, blocks POST and mixed run_collection.
    let mut settings = repo.load_settings().expect("settings");
    settings.mcp.confirmation_policy = McpConfirmationPolicy::AllowSafeMethods;
    repo.save_settings(&settings).expect("save");

    let get_ok = service
        .call_tool("send_request", json!({ "request_id": get_req.id }))
        .await;
    assert!(!get_ok.is_error);

    let post_blocked = service
        .call_tool("send_request", json!({ "request_id": post_req.id }))
        .await;
    assert!(post_blocked.is_error);
    assert_eq!(post_blocked.payload["confirmation_required"], true);

    let run_blocked = service
        .call_tool("run_collection", json!({ "collection_id": col_id }))
        .await;
    assert!(run_blocked.is_error);
    assert_eq!(run_blocked.payload["confirmation_required"], true);

    // AllowAll executes POST and run_collection without confirmed=true.
    settings.mcp.confirmation_policy = McpConfirmationPolicy::AllowAll;
    repo.save_settings(&settings).expect("save");

    let post_ok = service
        .call_tool("send_request", json!({ "request_id": post_req.id }))
        .await;
    assert!(!post_ok.is_error);

    let run_ok = service
        .call_tool("run_collection", json!({ "collection_id": col_id }))
        .await;
    assert!(!run_ok.is_error);
    assert_eq!(run_ok.payload["completed"], 2);
}

#[tokio::test]
async fn test_send_request_secret_resolution_and_redaction() {
    let secret = "super_live_secret_value_XYZ987";
    let received_auth = Arc::new(Mutex::new(String::new()));
    let received_auth_clone = received_auth.clone();

    let base_url = spawn_mock_http_server(move |_, raw| {
        if let Some(line) = raw
            .lines()
            .find(|l| l.to_ascii_lowercase().starts_with("authorization:"))
        {
            if let Ok(mut g) = received_auth_clone.try_lock() {
                *g = line.to_string();
            }
        }
        (
            200,
            vec![
                ("Content-Type".to_string(), "application/json".to_string()),
                (
                    "Set-Cookie".to_string(),
                    "sid=secret_cookie_val".to_string(),
                ),
            ],
            json!({ "ok": true, "echo": secret })
                .to_string()
                .into_bytes(),
            0,
        )
    })
    .await;

    let (db, ws_id, col_id) =
        setup_db_with_mcp_enabled(all_permissions(), McpConfirmationPolicy::AllowAll, true);
    let repo = db.repo();

    let mut env = Environment::new(&ws_id, "Dev");
    env.variables = vec![Variable::secret("api_token", secret)];
    repo.upsert_environment(&env).expect("env");
    let mut settings = repo.load_settings().expect("settings");
    settings.active_environment_id = Some(env.id.clone());
    repo.save_settings(&settings).expect("save");

    let mut req = ApiRequest::new("Secret Echo", HttpMethod::Get, format!("{base_url}/echo"));
    req.collection_id = Some(col_id);
    req.auth = AuthConfig::Bearer {
        token: "{{api_token}}".to_string(),
    };
    req.assertions = vec![AssertionRule::new(Assertion::StatusEquals(200))];
    repo.upsert_request(&req).expect("req");

    let service = McpService::new(db.clone());
    let out = service
        .call_tool("send_request", json!({ "request_id": req.id }))
        .await;
    assert!(!out.is_error);
    assert!(
        received_auth.lock().await.contains(secret),
        "Ruvia must resolve secret internally when sending"
    );

    let out_dump = out.payload.to_string();
    assert!(!out_dump.contains(secret), "MCP output leaked secret");
    assert!(
        !out_dump.contains("secret_cookie_val"),
        "MCP output leaked Set-Cookie"
    );
    assert!(out_dump.contains("[REDACTED]"));

    let logs = repo.list_mcp_activity(20).expect("logs");
    for entry in logs {
        assert!(
            !entry.summary.contains(secret),
            "activity log leaked secret"
        );
    }
}

#[tokio::test]
async fn test_send_raw_request_ephemeral_and_large_response_truncation() {
    let big_body = "A".repeat(20_000);
    let base_url = spawn_mock_http_server(move |_, _| {
        (
            200,
            vec![("Content-Type".to_string(), "text/plain".to_string())],
            big_body.as_bytes().to_vec(),
            0,
        )
    })
    .await;

    let (db, _, col_id) =
        setup_db_with_mcp_enabled(all_permissions(), McpConfirmationPolicy::AllowAll, true);
    let repo = db.repo();
    let mut settings = repo.load_settings().expect("settings");
    settings.mcp.max_response_bytes = 2048;
    repo.save_settings(&settings).expect("save");

    let service = McpService::new(db);
    let out = service
        .call_tool(
            "send_raw_request",
            json!({ "method": "GET", "url": format!("{base_url}/big") }),
        )
        .await;
    assert!(!out.is_error);
    assert_eq!(out.payload["ephemeral"], true);
    assert_eq!(out.payload["response"]["truncated"], true);
    assert!(
        out.payload["response"]["body_preview"]
            .as_str()
            .expect("preview")
            .len()
            <= 2048
    );
    assert_eq!(
        repo.list_requests_in_collection(&col_id)
            .expect("list")
            .len(),
        0,
        "send_raw_request must never persist requests"
    );
}

#[tokio::test]
async fn test_network_guard_private_hosts_and_redirect_blocking() {
    let deny_policy = NetworkGuardPolicy::new(false);
    for blocked in [
        "http://127.0.0.1:8080/api",
        "http://localhost:3000/",
        "http://169.254.169.254/latest/meta-data/",
        "http://10.0.0.1/internal",
        "http://192.168.1.5/admin",
        "http://[::1]:8080/",
        "http://[::ffff:127.0.0.1]/",
        "http://metadata.google.internal/",
    ] {
        let url = url::Url::parse(blocked).expect("valid url");
        let res = validate_url_target(&url, &deny_policy).await;
        assert!(
            matches!(res, Err(AppError::PolicyBlocked(_))),
            "expected PolicyBlocked for {blocked}, got {res:?}"
        );
    }

    // Also verify McpService blocks loopback when allow_private_networks is false.
    let (db, _, _) =
        setup_db_with_mcp_enabled(all_permissions(), McpConfirmationPolicy::AllowAll, false);
    let service = McpService::new(db.clone());
    let out = service
        .call_tool(
            "send_raw_request",
            json!({ "method": "GET", "url": "http://127.0.0.1:9999/secret" }),
        )
        .await;
    assert!(out.is_error);
    assert_eq!(out.payload["error"], "policy_blocked");

    // Verify manual redirect loop works cleanly with redirect_chain when private hosts are allowed.
    let base_url = spawn_mock_http_server(|first_line, _| {
        if first_line.contains("/start") {
            (
                302,
                vec![("Location".to_string(), "/final".to_string())],
                Vec::new(),
                0,
            )
        } else {
            (
                200,
                vec![("Content-Type".to_string(), "text/plain".to_string())],
                b"reached-final".to_vec(),
                0,
            )
        }
    })
    .await;

    let resolver = ruvia::core::environment::VariableResolver::default();
    let req = ApiRequest::new("Redirect", HttpMethod::Get, format!("{base_url}/start"));
    let resolved = resolver.resolve_request(&req, &[], None);
    let (_tx, rx) = oneshot::channel();
    let resp = HttpExecutor::new()
        .execute_with_network_policy(
            resolved,
            db.repo().load_settings().expect("settings"),
            rx,
            Some(NetworkGuardPolicy::new(true)),
        )
        .await
        .expect("redirect followed");
    assert_eq!(resp.status_code, 200);
    assert_eq!(resp.body_text(), "reached-final");
    assert_eq!(resp.redirect_chain.len(), 2);
}

#[tokio::test]
async fn test_cancel_execution_aborts_in_flight_request() {
    let base_url = spawn_mock_http_server(|_, _| {
        (
            200,
            vec![("Content-Type".to_string(), "text/plain".to_string())],
            b"slow".to_vec(),
            2000,
        )
    })
    .await;

    let (db, _, _) =
        setup_db_with_mcp_enabled(all_permissions(), McpConfirmationPolicy::AllowAll, true);
    let service = McpService::new(db);
    let service_exec = service.clone();
    let exec_handle = tokio::spawn(async move {
        service_exec
            .call_tool(
                "send_raw_request",
                json!({
                    "method": "GET",
                    "url": format!("{base_url}/slow"),
                    "execution_id": "exec-cancel-test"
                }),
            )
            .await
    });

    tokio::time::sleep(Duration::from_millis(120)).await;
    let cancel_out = service
        .call_tool(
            "cancel_execution",
            json!({ "execution_id": "exec-cancel-test" }),
        )
        .await;
    assert!(!cancel_out.is_error);
    assert_eq!(cancel_out.payload["cancelled"], true);

    let exec_out = exec_handle.await.expect("join");
    assert!(exec_out.is_error);
    assert_eq!(exec_out.payload["error"], "cancelled");
}

#[tokio::test]
async fn test_malformed_tool_inputs_return_validation_errors() {
    let (db, _, _) =
        setup_db_with_mcp_enabled(all_permissions(), McpConfirmationPolicy::AlwaysAsk, false);
    let service = McpService::new(db);

    let unknown = service.call_tool("no_such_tool", json!({})).await;
    assert!(unknown.is_error);
    assert_eq!(unknown.payload["error"], "unknown_tool");

    let missing_arg = service.call_tool("get_request", json!({})).await;
    assert!(missing_arg.is_error);
    assert_eq!(missing_arg.payload["error"], "validation_error");

    let bad_id = service
        .call_tool("get_request", json!({ "request_id": "non-existent-uuid" }))
        .await;
    assert!(bad_id.is_error);
    assert_eq!(bad_id.payload["error"], "not_found");
}

#[tokio::test]
async fn test_history_tools_and_activity_log_and_data_version() {
    let base_url = spawn_mock_http_server(|_, _| {
        (
            200,
            vec![("Content-Type".to_string(), "application/json".to_string())],
            b"{\"ok\":true}".to_vec(),
            0,
        )
    })
    .await;

    let dir = tempfile::tempdir().expect("tempdir");
    let db1 = Database::open_in_dir(dir.path()).expect("db1");
    let db2 = Database::open_in_dir(dir.path()).expect("db2");
    let repo1 = db1.repo();
    let ws_id = repo1.list_workspaces().expect("ws")[0].id.clone();

    let mut settings = repo1.load_settings().expect("settings");
    settings.active_workspace_id = Some(ws_id.clone());
    settings.mcp.enabled = true;
    settings.mcp.permissions = all_permissions();
    settings.mcp.confirmation_policy = McpConfirmationPolicy::AllowAll;
    settings.mcp.allow_private_networks = true;
    repo1.save_settings(&settings).expect("save");

    let col = Collection::new(&ws_id, "History Col");
    repo1.upsert_collection(&col).expect("col");
    let mut req = ApiRequest::new("Ping", HttpMethod::Get, format!("{base_url}/ping"));
    req.collection_id = Some(col.id.clone());
    repo1.upsert_request(&req).expect("req");

    let ver_before = db2.repo().data_version().expect("data_version before");
    let service = McpService::new(db1);
    let send = service
        .call_tool("send_request", json!({ "request_id": req.id }))
        .await;
    assert!(!send.is_error);

    let ver_after = db2.repo().data_version().expect("data_version after");
    assert_ne!(
        ver_before, ver_after,
        "PRAGMA data_version must change when another connection writes"
    );

    let search = service
        .call_tool(
            "search_history",
            json!({ "query": "ping", "status_code": 200 }),
        )
        .await;
    assert!(!search.is_error);
    assert_eq!(search.payload["count"], 1);

    let req_hist = service
        .call_tool("get_request_history", json!({ "request_id": req.id }))
        .await;
    assert!(!req_hist.is_error);
    assert_eq!(req_hist.payload["count"], 1);

    assert!(!repo1.list_mcp_activity(20).expect("activity").is_empty());
    repo1.clear_mcp_activity().expect("clear");
    assert!(repo1.list_mcp_activity(20).expect("activity").is_empty());
}

#[tokio::test]
async fn test_folder_crud_move_cycle_protection_and_delete_confirmation() {
    let (db, ws_id, col1_id) =
        setup_db_with_mcp_enabled(all_permissions(), McpConfirmationPolicy::AlwaysAsk, false);
    let repo = db.repo();
    let col2 = Collection::new(&ws_id, "Target Collection");
    repo.upsert_collection(&col2).expect("col2");

    let service = McpService::new(db.clone());

    // Create root folder.
    let root_out = service
        .call_tool(
            "create_folder",
            json!({
                "collection_id": col1_id,
                "name": "Auth",
                "description": "Auth endpoints"
            }),
        )
        .await;
    assert!(!root_out.is_error);
    let root_id = root_out.payload["folder_id"]
        .as_str()
        .expect("root_id")
        .to_string();
    assert_eq!(root_out.payload["folder"]["sort_order"], 0);

    // Duplicate name creates a distinct UUID rather than overwriting.
    let dup_out = service
        .call_tool(
            "create_folder",
            json!({
                "collection_id": col1_id,
                "name": "Auth"
            }),
        )
        .await;
    assert!(!dup_out.is_error);
    let dup_id = dup_out.payload["folder_id"]
        .as_str()
        .expect("dup_id")
        .to_string();
    assert_ne!(dup_id, root_id);
    assert_eq!(dup_out.payload["folder"]["sort_order"], 1);

    // Nested child folder under root.
    let child_out = service
        .call_tool(
            "create_folder",
            json!({
                "collection_id": col1_id,
                "parent_folder_id": root_id,
                "name": "OAuth"
            }),
        )
        .await;
    assert!(!child_out.is_error);
    let child_id = child_out.payload["folder_id"]
        .as_str()
        .expect("child_id")
        .to_string();

    // Invalid parent_folder_id is rejected.
    let bad_parent = service
        .call_tool(
            "create_folder",
            json!({
                "collection_id": col1_id,
                "parent_folder_id": "non-existent-folder",
                "name": "Bad"
            }),
        )
        .await;
    assert!(bad_parent.is_error);

    // Rename & update description by UUID.
    let upd_out = service
        .call_tool(
            "update_folder",
            json!({
                "folder_id": root_id,
                "name": "Authentication",
                "description": "Login & token APIs"
            }),
        )
        .await;
    assert!(!upd_out.is_error);
    assert_eq!(
        upd_out.payload["changed_fields"]
            .as_array()
            .expect("arr")
            .len(),
        2
    );
    assert_eq!(upd_out.payload["folder"]["name"], "Authentication");

    // Put a request inside the nested child folder using create_request + move_request.
    let req_out = service
        .call_tool(
            "create_request",
            json!({
                "collection_id": col1_id,
                "name": "Exchange Token",
                "method": "POST",
                "url": "https://api.example.com/oauth/token"
            }),
        )
        .await;
    assert!(!req_out.is_error);
    let req_id = req_out.payload["request_id"]
        .as_str()
        .expect("req_id")
        .to_string();

    let mv_req = service
        .call_tool(
            "move_request",
            json!({
                "request_id": req_id,
                "target_collection_id": col1_id,
                "target_folder_id": child_id
            }),
        )
        .await;
    assert!(!mv_req.is_error);

    // Cycle protection: cannot move folder into itself or its descendant.
    let self_move = service
        .call_tool(
            "move_folder",
            json!({
                "folder_id": root_id,
                "target_collection_id": col1_id,
                "target_parent_folder_id": root_id
            }),
        )
        .await;
    assert!(self_move.is_error);

    let desc_move = service
        .call_tool(
            "move_folder",
            json!({
                "folder_id": root_id,
                "target_collection_id": col1_id,
                "target_parent_folder_id": child_id
            }),
        )
        .await;
    assert!(desc_move.is_error);

    // Move root folder across collections; child folder & nested request must follow.
    let mv_col = service
        .call_tool(
            "move_folder",
            json!({
                "folder_id": root_id,
                "target_collection_id": col2.id,
                "target_parent_folder_id": null
            }),
        )
        .await;
    assert!(!mv_col.is_error);
    assert_eq!(
        repo.get_folder(&root_id)
            .expect("get root")
            .expect("exists")
            .collection_id,
        col2.id
    );
    assert_eq!(
        repo.get_folder(&child_id)
            .expect("get child")
            .expect("exists")
            .collection_id,
        col2.id
    );
    assert_eq!(
        repo.get_request(&req_id)
            .expect("get req")
            .expect("exists")
            .collection_id
            .as_deref(),
        Some(col2.id.as_str())
    );

    // Delete requires explicit confirmation and previews nested counts.
    let unconfirmed_del = service
        .call_tool("delete_folder", json!({ "folder_id": root_id }))
        .await;
    assert!(unconfirmed_del.is_error);
    assert_eq!(unconfirmed_del.payload["confirmation_required"], true);
    assert_eq!(unconfirmed_del.payload["preview"]["nested_folder_count"], 1);
    assert_eq!(
        unconfirmed_del.payload["preview"]["nested_request_count"],
        1
    );
    assert!(repo.get_folder(&root_id).expect("get").is_some());

    // Confirmed delete removes folder, nested child folder, and nested request.
    let confirmed_del = service
        .call_tool(
            "delete_folder",
            json!({ "folder_id": root_id, "confirmed": true }),
        )
        .await;
    assert!(!confirmed_del.is_error);
    assert_eq!(confirmed_del.payload["deleted"], true);
    assert_eq!(confirmed_del.payload["deleted_nested_folders"], 1);
    assert_eq!(confirmed_del.payload["deleted_nested_requests"], 1);
    assert!(repo.get_folder(&root_id).expect("get root").is_none());
    assert!(repo.get_folder(&child_id).expect("get child").is_none());
    assert!(repo.get_request(&req_id).expect("get req").is_none());
}

struct SharedVecWriter(Arc<Mutex<Vec<u8>>>);

impl tokio::io::AsyncWrite for SharedVecWriter {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<Result<usize, std::io::Error>> {
        if let Ok(mut g) = self.0.try_lock() {
            g.extend_from_slice(buf);
            std::task::Poll::Ready(Ok(buf.len()))
        } else {
            std::task::Poll::Pending
        }
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), std::io::Error>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), std::io::Error>> {
        std::task::Poll::Ready(Ok(()))
    }
}
