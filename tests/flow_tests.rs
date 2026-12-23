use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::watch;

use ruvia::core::collection::Collection;
use ruvia::core::environment::{Environment, Variable};
use ruvia::core::flow::{
    can_connect, execute_flow, export_flow_json, import_flow_json, requires_run_confirmation,
    validate_flow, ComparisonOp, ConditionNodeConfig, ConditionOperand, EdgePort, EndOutcome, Flow,
    FlowAssertion, FlowAssertionRule, FlowEdge, FlowExecutionInput, FlowFailurePolicy, FlowNode,
    FlowNodeKind, FlowRunResult, FlowRunStatus, FlowVariable, NodeAssertion, NodeAssertionRule,
    NodeExecutionStatus, OutputExtraction,
};
use ruvia::core::request::{ApiRequest, AuthConfig, HttpMethod, RequestBody};
use ruvia::mcp::service::McpService;
use ruvia::network::HttpExecutor;
use ruvia::settings::{AppSettings, McpConfirmationPolicy, McpPermissions};
use ruvia::storage::Database;

async fn spawn_flow_mock_server(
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
                let mut buf = vec![0u8; 16384];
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
                    201 => "Created",
                    401 => "Unauthorized",
                    500 => "Internal Server Error",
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

#[test]
fn flow_persistence_encryption_and_interrupted_run_recovery() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = Database::open_in_dir(dir.path()).expect("open db");
    let repo = db.repo();
    let ws = repo.list_workspaces().expect("ws")[0].clone();

    let mut flow = Flow::new(&ws.id, "Auth Workflow");
    flow.description = "Login and validate leaderboard".to_string();
    flow.tags = vec!["smoke".to_string(), "auth".to_string()];
    flow.variables
        .push(FlowVariable::secret("api_secret", "super-secret-value-999"));
    flow.variables
        .push(FlowVariable::new("testing_user_id", "usr_42"));
    repo.upsert_flow(&flow).expect("upsert flow");

    // Simulate a run interrupted by crash/shutdown while still in 'running' state.
    let running = FlowRunResult::new_running(&flow, Some("Staging".to_string()));
    let run_id = running.run_id.clone();
    repo.upsert_flow_run(&running).expect("upsert running");
    drop(db);

    // Reopen DB, verify encrypted secret decrypts cleanly and interrupted run recovers.
    let db2 = Database::open_in_dir(dir.path()).expect("reopen db");
    let repo2 = db2.repo();
    let recovered = repo2
        .mark_interrupted_flow_runs()
        .expect("mark interrupted");
    assert_eq!(recovered, 1);

    let loaded_run = repo2
        .get_flow_run(&run_id)
        .expect("get run")
        .expect("run exists");
    assert_eq!(loaded_run.status, FlowRunStatus::Interrupted);
    assert!(!loaded_run.business_success);

    let loaded_flow = repo2
        .get_flow(&flow.id)
        .expect("get flow")
        .expect("flow exists");
    assert_eq!(loaded_flow.name, "Auth Workflow");
    assert_eq!(
        loaded_flow.variables[0].default_value,
        "super-secret-value-999"
    );

    // Verify raw DB file does not contain plaintext secret.
    let db_bytes = std::fs::read(db2.db_path().expect("db path")).expect("read db bytes");
    let needle = b"super-secret-value-999";
    assert!(
        !db_bytes.windows(needle.len()).any(|w| w == needle),
        "Flow secret must be encrypted at rest in SQLite"
    );
}

#[test]
fn flow_graph_validation_detects_cycles_missing_refs_and_invalid_branches() {
    let mut flow = Flow::empty("ws1", "Broken Flow");
    let report_empty = validate_flow(&flow, &HashSet::new());
    assert!(!report_empty.is_valid());
    assert!(report_empty
        .issues
        .iter()
        .any(|i| i.code == "missing_start"));
    assert!(report_empty.issues.iter().any(|i| i.code == "missing_end"));

    let start = FlowNode::start([0.0, 0.0]);
    let req_a = FlowNode::request(
        "Step A",
        Some("deleted-req-id".into()),
        "Deleted Req",
        [200.0, 0.0],
    );
    let req_b = FlowNode::request(
        "Step B",
        Some("valid-req".into()),
        "Valid Req",
        [400.0, 0.0],
    );
    let orphan = FlowNode::request(
        "Orphan",
        Some("valid-req".into()),
        "Valid Req",
        [600.0, 200.0],
    );
    let cond = FlowNode::condition("Branch", ConditionNodeConfig::default(), [600.0, 0.0]);
    let end = FlowNode::end("Done", EndOutcome::Success, [800.0, 0.0]);

    flow.nodes = vec![
        start.clone(),
        req_a.clone(),
        req_b.clone(),
        orphan.clone(),
        cond.clone(),
        end.clone(),
    ];
    flow.edges = vec![
        FlowEdge::new(&start.id, EdgePort::Out, &req_a.id),
        FlowEdge::new(&req_a.id, EdgePort::Out, &req_b.id),
        // Cycle back B -> A
        FlowEdge::new(&req_b.id, EdgePort::Out, &req_a.id),
    ];

    let mut known = HashSet::new();
    known.insert("valid-req".to_string());

    let report = validate_flow(&flow, &known);
    assert!(!report.is_valid());
    assert!(report.issues.iter().any(|i| i.code == "cycle_detected"));
    assert!(report
        .issues
        .iter()
        .any(|i| i.code == "invalid_request_ref"));
    assert!(report.issues.iter().any(|i| i.code == "unreachable_node"));
    assert!(report
        .issues
        .iter()
        .any(|i| i.code == "condition_missing_branches"));

    // Live can_connect prevents self-loops, edges into Start, and cycles.
    assert!(can_connect(&flow, &req_a.id, EdgePort::Out, &req_a.id).is_err());
    assert!(can_connect(&flow, &req_b.id, EdgePort::Out, &start.id).is_err());
    assert!(can_connect(&flow, &end.id, EdgePort::Out, &req_a.id).is_err());
}

#[tokio::test]
async fn flow_end_to_end_login_extract_token_submit_workout_leaderboard_and_branching() {
    let base_url = spawn_flow_mock_server(|first_line, raw| {
        if first_line.starts_with("POST /login") {
            let body = json!({
                "ok": true,
                "data": { "token": "tok_live_secret_xyz_789" }
            })
            .to_string();
            (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                body.into_bytes(),
                0,
            )
        } else if first_line.starts_with("POST /workout") {
            let authed = raw.contains("Bearer tok_live_secret_xyz_789");
            let has_user = raw.contains("runner_override_99");
            if authed && has_user {
                let body = json!({ "ok": true, "data": { "workout_id": "wk_555" } }).to_string();
                (
                    201,
                    vec![("Content-Type".into(), "application/json".into())],
                    body.into_bytes(),
                    0,
                )
            } else {
                (
                    401,
                    vec![("Content-Type".into(), "application/json".into())],
                    br#"{"error":"unauthorized"}"#.to_vec(),
                    0,
                )
            }
        } else if first_line.starts_with("GET /leaderboard") {
            let authed = raw.contains("Bearer tok_live_secret_xyz_789");
            let body = if authed {
                json!({
                    "ok": true,
                    "data": {
                        "top_user": "runner_override_99",
                        "workout_id": "wk_555",
                        "rank": 1
                    }
                })
                .to_string()
            } else {
                json!({ "ok": false }).to_string()
            };
            (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                body.into_bytes(),
                0,
            )
        } else {
            (404, vec![], b"not found".to_vec(), 0)
        }
    })
    .await;

    let db = Database::open_in_memory().expect("db");
    let repo = db.repo();
    let ws = repo.list_workspaces().expect("ws")[0].clone();
    let col = Collection::new(&ws.id, "Fitness API");
    repo.upsert_collection(&col).expect("col");

    let mut env = Environment::new(&ws.id, "Local Staging");
    env.variables.push(Variable::new("base_url", &base_url));
    env.variables.push(Variable::new(
        "testing_user_id",
        "env_user_should_be_overridden",
    ));
    repo.upsert_environment(&env).expect("env");

    // 3 saved Ruvia requests
    let mut r_login = ApiRequest::new("Login", HttpMethod::Post, "{{base_url}}/login");
    r_login.collection_id = Some(col.id.clone());
    r_login.body = RequestBody::Json(r#"{"user":"demo"}"#.to_string());
    repo.upsert_request(&r_login).expect("login req");

    let mut r_workout = ApiRequest::new("Submit Workout", HttpMethod::Post, "{{base_url}}/workout");
    r_workout.collection_id = Some(col.id.clone());
    r_workout.auth = AuthConfig::Bearer {
        token: "{{access_token}}".to_string(),
    };
    r_workout.body = RequestBody::Json(r#"{"user_id":"{{testing_user_id}}"}"#.to_string());
    repo.upsert_request(&r_workout).expect("workout req");

    let mut r_board = ApiRequest::new(
        "Get Leaderboard",
        HttpMethod::Get,
        "{{base_url}}/leaderboard?workout={{workout_id}}",
    );
    r_board.collection_id = Some(col.id.clone());
    r_board.auth = AuthConfig::Bearer {
        token: "{{access_token}}".to_string(),
    };
    repo.upsert_request(&r_board).expect("board req");

    // Build flow: Start -> Login (extract token) -> Submit Workout -> Condition (status == 201) -> Get Leaderboard -> End Success / End Failure
    let mut flow = Flow::empty(&ws.id, "Leaderboard E2E");
    flow.settings.require_prod_confirmation = false;
    flow.variables.push(FlowVariable::new(
        "testing_user_id",
        "default_user_low_priority",
    ));
    flow.variables
        .push(FlowVariable::secret("access_token", ""));

    let n_start = FlowNode::start([0.0, 0.0]);
    let mut n_login = FlowNode::request("Login", Some(r_login.id.clone()), "Login", [200.0, 0.0]);
    if let FlowNodeKind::Request(ref mut cfg) = n_login.kind {
        cfg.assertions
            .push(NodeAssertionRule::new(NodeAssertion::StatusEquals {
                expected: 200,
            }));
        cfg.extractions.push(OutputExtraction::json_path(
            "$.data.token",
            "access_token",
            true,
        ));
    }

    let mut n_workout = FlowNode::request(
        "Submit Workout",
        Some(r_workout.id.clone()),
        "Submit Workout",
        [420.0, 0.0],
    );
    if let FlowNodeKind::Request(ref mut cfg) = n_workout.kind {
        cfg.assertions
            .push(NodeAssertionRule::new(NodeAssertion::StatusEquals {
                expected: 201,
            }));
        cfg.extractions.push(OutputExtraction::json_path(
            "$.data.workout_id",
            "workout_id",
            false,
        ));
    }

    let n_cond = FlowNode::condition(
        "Workout Created?",
        ConditionNodeConfig {
            left: ConditionOperand::LastStatus,
            op: ComparisonOp::Equals,
            right: "201".to_string(),
        },
        [640.0, 0.0],
    );

    let mut n_board = FlowNode::request(
        "Get Leaderboard",
        Some(r_board.id.clone()),
        "Get Leaderboard",
        [860.0, -60.0],
    );
    if let FlowNodeKind::Request(ref mut cfg) = n_board.kind {
        cfg.assertions
            .push(NodeAssertionRule::new(NodeAssertion::JsonPathEquals {
                path: "$.data.top_user".to_string(),
                expected: "runner_override_99".to_string(),
            }));
        cfg.assertions.push(NodeAssertionRule::new(
            NodeAssertion::JsonPathNumericCompare {
                path: "$.data.rank".to_string(),
                op: ComparisonOp::Lte,
                expected: 3.0,
            },
        ));
    }

    let n_end_ok = FlowNode::end("Verified", EndOutcome::Success, [1080.0, -60.0]);
    let n_end_fail = FlowNode::end("Auth Failed", EndOutcome::Failure, [860.0, 120.0]);

    flow.edges = vec![
        FlowEdge::new(&n_start.id, EdgePort::Out, &n_login.id),
        FlowEdge::new(&n_login.id, EdgePort::Out, &n_workout.id),
        FlowEdge::new(&n_workout.id, EdgePort::Out, &n_cond.id),
        FlowEdge::new(&n_cond.id, EdgePort::True, &n_board.id),
        FlowEdge::new(&n_cond.id, EdgePort::False, &n_end_fail.id),
        FlowEdge::new(&n_board.id, EdgePort::Out, &n_end_ok.id),
    ];
    flow.assertions
        .push(FlowAssertionRule::new(FlowAssertion::VariableEquals {
            name: "workout_id".to_string(),
            expected: "wk_555".to_string(),
        }));
    flow.assertions
        .push(FlowAssertionRule::new(FlowAssertion::NodeOutputEquals {
            node_id: n_board.id.clone(),
            path: "$.data.top_user".to_string(),
            expected: "runner_override_99".to_string(),
        }));
    flow.nodes = vec![
        n_start, n_login, n_workout, n_cond, n_board, n_end_ok, n_end_fail,
    ];

    let mut runtime_inputs = HashMap::new();
    // Runtime input overrides Active Environment AND Flow Default!
    runtime_inputs.insert(
        "testing_user_id".to_string(),
        "runner_override_99".to_string(),
    );

    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let input = FlowExecutionInput {
        run_id: None,
        flow: flow.clone(),
        collections: repo.load_collection_trees(&ws.id).expect("trees"),
        active_environment: Some(env),
        global_variables: Vec::new(),
        app_settings: AppSettings::default(),
        runtime_inputs,
        network_policy: None,
        single_node_id: None,
        seed_context: None,
    };

    let (run, _ctx) = execute_flow(&HttpExecutor::new(), input, cancel_rx, |_| {}).await;

    assert_eq!(
        run.status,
        FlowRunStatus::Passed,
        "error: {:?}",
        run.error_summary
    );
    assert!(run.business_success);
    assert_eq!(run.http_success_count, 3);
    assert_eq!(run.failed_assertions, 0);
    assert!(run.passed_assertions >= 6);

    // Security check: extracted secret token must NEVER appear in plaintext in logs, console, or snapshots.
    let serialized_run = serde_json::to_string(&run).expect("serialize run");
    assert!(
        !serialized_run.contains("tok_live_secret_xyz_789"),
        "Secret token leaked into persisted/serialized FlowRunResult!"
    );
}

#[tokio::test]
async fn flow_distinguishes_http_200_from_business_assertion_failure_and_supports_retry_and_cancel()
{
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_clone = attempts.clone();

    let base_url = spawn_flow_mock_server(move |first_line, _| {
        if first_line.starts_with("GET /flaky") {
            let n = attempts_clone.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                (500, vec![], b"temporary error".to_vec(), 0)
            } else {
                // Returns HTTP 200, but business status is "rejected"!
                (
                    200,
                    vec![("Content-Type".into(), "application/json".into())],
                    br#"{"status":"rejected"}"#.to_vec(),
                    0,
                )
            }
        } else if first_line.starts_with("GET /slow") {
            (200, vec![], b"slow".to_vec(), 2500)
        } else {
            (200, vec![], b"ok".to_vec(), 0)
        }
    })
    .await;

    let db = Database::open_in_memory().expect("db");
    let repo = db.repo();
    let ws = repo.list_workspaces().expect("ws")[0].clone();
    let col = Collection::new(&ws.id, "Retry & Cancel");
    repo.upsert_collection(&col).expect("col");

    let mut r_flaky = ApiRequest::new("Flaky", HttpMethod::Get, format!("{base_url}/flaky"));
    r_flaky.collection_id = Some(col.id.clone());
    repo.upsert_request(&r_flaky).expect("flaky");

    let mut r_slow = ApiRequest::new("Slow", HttpMethod::Get, format!("{base_url}/slow"));
    r_slow.collection_id = Some(col.id.clone());
    repo.upsert_request(&r_slow).expect("slow");

    // 1) Retry GET succeeds HTTP 200 on 2nd attempt, yet fails business assertion!
    let mut flow = Flow::empty(&ws.id, "Business Assert Check");
    flow.settings.retry_enabled = true;
    flow.settings.retry_count = 2;
    flow.settings.retry_delay_ms = 20;
    flow.settings.on_failure = FlowFailurePolicy::StopFlow;

    let s = FlowNode::start([0.0, 0.0]);
    let mut n1 = FlowNode::request(
        "Check Order",
        Some(r_flaky.id.clone()),
        "Flaky",
        [200.0, 0.0],
    );
    if let FlowNodeKind::Request(ref mut cfg) = n1.kind {
        cfg.assertions
            .push(NodeAssertionRule::new(NodeAssertion::JsonPathEquals {
                path: "$.status".to_string(),
                expected: "approved".to_string(),
            }));
    }
    let e = FlowNode::end("End", EndOutcome::Success, [400.0, 0.0]);
    flow.edges = vec![
        FlowEdge::new(&s.id, EdgePort::Out, &n1.id),
        FlowEdge::new(&n1.id, EdgePort::Out, &e.id),
    ];
    flow.nodes = vec![s, n1.clone(), e];

    let (_tx, rx) = watch::channel(false);
    let (run, _) = execute_flow(
        &HttpExecutor::new(),
        FlowExecutionInput {
            run_id: None,
            flow,
            collections: repo.load_collection_trees(&ws.id).expect("trees"),
            active_environment: None,
            global_variables: Vec::new(),
            app_settings: AppSettings::default(),
            runtime_inputs: HashMap::new(),
            network_policy: None,
            single_node_id: None,
            seed_context: None,
        },
        rx,
        |_| {},
    )
    .await;

    assert_eq!(run.status, FlowRunStatus::Failed);
    assert!(
        !run.business_success,
        "HTTP 200 must NOT mean business success when assertions fail"
    );
    let nr = run
        .node_results
        .iter()
        .find(|n| n.node_id == n1.id)
        .expect("node result");
    assert!(nr.transport_ok);
    assert!(nr.http_ok, "HTTP status was 200");
    assert!(!nr.assertions_ok, "Business assertion failed");
    assert_eq!(nr.status, NodeExecutionStatus::Failed);
    assert!(nr.attempts >= 2, "Expected bounded retry on idempotent GET");

    // 2) Cancellation aborts in-flight request and prevents subsequent nodes.
    let mut cflow = Flow::empty(&ws.id, "Cancel Test");
    let cs = FlowNode::start([0.0, 0.0]);
    let c1 = FlowNode::request("Slow Step", Some(r_slow.id.clone()), "Slow", [200.0, 0.0]);
    let c2 = FlowNode::request(
        "Never Runs",
        Some(r_flaky.id.clone()),
        "Flaky",
        [400.0, 0.0],
    );
    let ce = FlowNode::end("End", EndOutcome::Success, [600.0, 0.0]);
    cflow.edges = vec![
        FlowEdge::new(&cs.id, EdgePort::Out, &c1.id),
        FlowEdge::new(&c1.id, EdgePort::Out, &c2.id),
        FlowEdge::new(&c2.id, EdgePort::Out, &ce.id),
    ];
    cflow.nodes = vec![cs, c1, c2.clone(), ce];

    let (cancel_tx, cancel_rx) = watch::channel(false);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(120)).await;
        let _ = cancel_tx.send(true);
    });

    let (crun, _) = execute_flow(
        &HttpExecutor::new(),
        FlowExecutionInput {
            run_id: None,
            flow: cflow,
            collections: repo.load_collection_trees(&ws.id).expect("trees"),
            active_environment: None,
            global_variables: Vec::new(),
            app_settings: AppSettings::default(),
            runtime_inputs: HashMap::new(),
            network_policy: None,
            single_node_id: None,
            seed_context: None,
        },
        cancel_rx,
        |_| {},
    )
    .await;

    assert_eq!(crun.status, FlowRunStatus::Cancelled);
    assert!(!crun.business_success);
    let c2_res = crun
        .node_results
        .iter()
        .find(|n| n.node_id == c2.id)
        .expect("c2 skipped");
    assert_eq!(c2_res.status, NodeExecutionStatus::Skipped);
}

#[test]
fn flow_export_redacts_secrets_and_prod_confirmation_triggers() {
    let mut flow = Flow::new("ws1", "Prod Cleanup");
    flow.variables
        .push(FlowVariable::secret("admin_key", "sk_live_secret_12345"));
    let exported = export_flow_json(&flow, false).expect("export");
    assert!(!exported.contains("sk_live_secret_12345"));

    let imported = import_flow_json(&exported, "ws2", &HashSet::new()).expect("import");
    assert_eq!(imported.flow.workspace_id, "ws2");
    assert!(imported.flow.variables[0].default_value.is_empty());
    assert!(!imported.warnings.is_empty());

    // Production environment check
    let mut reqs = HashMap::new();
    let del_req = ApiRequest::new(
        "Delete User",
        HttpMethod::Delete,
        "https://api.example.com/u/1",
    );
    let del_id = del_req.id.clone();
    reqs.insert(del_id.clone(), del_req);
    flow.nodes.push(FlowNode::request(
        "Delete User",
        Some(del_id),
        "Delete User",
        [200.0, 0.0],
    ));
    assert!(requires_run_confirmation(&flow, Some("Production"), &reqs).is_some());
    assert!(requires_run_confirmation(&flow, Some("Local Dev"), &reqs).is_some());
}

#[tokio::test]
async fn mcp_flow_tools_crud_validate_run_history_and_redaction() {
    let base_url = spawn_flow_mock_server(|first_line, _| {
        if first_line.starts_with("GET /ping") {
            (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                br#"{"ok":true,"token":"mcp_secret_tok_98765"}"#.to_vec(),
                0,
            )
        } else {
            (404, vec![], b"nope".to_vec(), 0)
        }
    })
    .await;

    let db = Database::open_in_memory().expect("db");
    let repo = db.repo();
    let ws = repo.list_workspaces().expect("ws")[0].clone();
    let mut settings = repo.load_settings().expect("settings");
    settings.active_workspace_id = Some(ws.id.clone());
    settings.mcp.enabled = true;
    settings.mcp.permissions = McpPermissions {
        read: true,
        create: true,
        edit: true,
        execute: true,
        delete: true,
    };
    settings.mcp.confirmation_policy = McpConfirmationPolicy::AlwaysAsk;
    settings.mcp.allow_private_networks = true;
    repo.save_settings(&settings).expect("save settings");

    let col = Collection::new(&ws.id, "MCP Flows");
    repo.upsert_collection(&col).expect("col");
    let mut ping = ApiRequest::new("Ping", HttpMethod::Get, format!("{base_url}/ping"));
    ping.collection_id = Some(col.id.clone());
    repo.upsert_request(&ping).expect("ping");

    let svc = McpService::new(db);

    // 1. Create flow via MCP with secret variable and Request node
    let created = svc
        .call_tool(
            "create_flow",
            json!({
                "name": "MCP Managed Flow",
                "description": "Created over MCP",
                "variables": [
                    { "key": "api_secret", "default_value": "raw_mcp_secret_42", "is_secret": true }
                ],
                "nodes": [
                    { "id": "n_start", "name": "Start", "position": [0.0, 0.0], "kind": { "type": "start" } },
                    {
                        "id": "n_ping",
                        "name": "Ping Step",
                        "position": [220.0, 0.0],
                        "kind": {
                            "type": "request",
                            "request_id": ping.id,
                            "cached_request_name": "Ping",
                            "assertions": [
                                { "id": "a1", "enabled": true, "assertion": { "type": "json_path_equals", "path": "$.ok", "expected": "true" } }
                            ],
                            "extractions": [
                                { "id": "e1", "source": "json_body", "selector": "$.token", "variable_name": "session_token", "is_secret": true, "required": true, "enabled": true }
                            ]
                        }
                    },
                    { "id": "n_end", "name": "Done", "position": [440.0, 0.0], "kind": { "type": "end", "outcome": "success" } }
                ],
                "edges": [
                    { "source_node_id": "n_start", "source_port": "out", "target_node_id": "n_ping" },
                    { "source_node_id": "n_ping", "source_port": "out", "target_node_id": "n_end" }
                ]
            }),
        )
        .await;
    assert!(!created.is_error, "create_flow failed: {}", created.payload);
    let flow_id = created.payload["id"].as_str().expect("flow id").to_string();
    assert_eq!(
        created.payload["variables"][0]["default_value"],
        "[REDACTED]"
    );
    assert_eq!(created.payload["validation"]["is_valid"], true);

    // 2. List & get & validate flow
    let listed = svc.call_tool("list_flows", json!({})).await;
    assert!(!listed.is_error);
    assert_eq!(listed.payload["flows"].as_array().expect("arr").len(), 1);

    let validated = svc
        .call_tool("validate_flow", json!({ "flow_id": flow_id }))
        .await;
    assert!(!validated.is_error);
    assert_eq!(validated.payload["is_valid"], true);

    // 3. Update flow sending "[REDACTED]" preserves stored secret
    let updated = svc
        .call_tool(
            "update_flow",
            json!({
                "flow_id": flow_id,
                "name": "MCP Managed Flow v2",
                "variables": [
                    { "key": "api_secret", "default_value": "[REDACTED]", "is_secret": true }
                ]
            }),
        )
        .await;
    assert!(!updated.is_error);
    assert_eq!(updated.payload["name"], "MCP Managed Flow v2");
    assert_eq!(updated.payload["variables"][0]["has_value"], true);

    // 4. Run flow requires confirmation under AlwaysAsk
    let unconfirmed = svc
        .call_tool("run_flow", json!({ "flow_id": flow_id }))
        .await;
    assert!(unconfirmed.is_error);
    assert_eq!(unconfirmed.payload["error"], "confirmation_required");

    // 5. Run flow with confirmed=true executes, redacts secret token, and persists run history
    let ran = svc
        .call_tool("run_flow", json!({ "flow_id": flow_id, "confirmed": true }))
        .await;
    assert!(!ran.is_error, "run_flow failed: {}", ran.payload);
    assert_eq!(ran.payload["status"], "passed");
    assert_eq!(ran.payload["business_success"], true);
    let run_str = ran.payload.to_string();
    assert!(
        !run_str.contains("mcp_secret_tok_98765") && !run_str.contains("raw_mcp_secret_42"),
        "MCP flow run output must redact all secrets"
    );

    let run_id = ran.payload["run_id"].as_str().expect("run_id").to_string();
    let runs_list = svc
        .call_tool("list_flow_runs", json!({ "flow_id": flow_id }))
        .await;
    assert!(!runs_list.is_error);
    assert_eq!(runs_list.payload["runs"].as_array().expect("runs").len(), 1);

    let run_detail = svc
        .call_tool("get_flow_run", json!({ "run_id": run_id }))
        .await;
    assert!(!run_detail.is_error);
    assert_eq!(run_detail.payload["status"], "passed");

    // 6. Delete flow enforces confirmed=true
    let del_denied = svc
        .call_tool("delete_flow", json!({ "flow_id": flow_id }))
        .await;
    assert!(del_denied.is_error);
    assert_eq!(del_denied.payload["error"], "confirmation_required");

    let del_ok = svc
        .call_tool(
            "delete_flow",
            json!({ "flow_id": flow_id, "confirmed": true }),
        )
        .await;
    assert!(!del_ok.is_error);
    assert_eq!(del_ok.payload["deleted"], true);
}
