use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch};

use ruvia::core::collection::Collection;
use ruvia::core::flow::{
    execute_flow, execute_flow_batch, export_ruviaflow_package, inspect_ruviaflow_package,
    materialize_ruviaflow_import, validate_json_against_schema, DatasetColumn, DatasetRow,
    DebugPausePhase, EdgePort, EndOutcome, Flow, FlowAssertion, FlowAssertionRule, FlowDataset,
    FlowDebugCommand, FlowEdge, FlowExecutionEvent, FlowExecutionInput, FlowExportOptions,
    FlowImportConflictPolicy, FlowImportOptions, FlowLifecycleStep, FlowNode, FlowNodeKind,
    FlowRequestOverrides, FlowRunMode, FlowRunStatus, FlowSchemaDefinition, FlowVariable,
    NodeAssertion, NodeAssertionRule, NodeExecutionStatus, OutputExtraction,
    RequestDependencyAction, SchemaValidationOutcome, UNSUPPORTED_FLOW_PACKAGE_MSG,
};
use ruvia::core::request::{ApiRequest, HttpMethod, KeyValuePair, RequestBody};
use ruvia::network::HttpExecutor;
use ruvia::settings::AppSettings;
use ruvia::storage::Database;

async fn spawn_part2_mock_server(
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
                    400 => "Bad Request",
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

#[tokio::test]
async fn flow_local_request_and_header_overrides_never_modify_collection_request() {
    let base_url = spawn_part2_mock_server(|first_line, raw| {
        let lower = raw.to_ascii_lowercase();
        if first_line.starts_with("POST /override-endpoint")
            && lower.contains("x-flow-custom: flow-only-val")
            && raw.contains("overridden_payload")
        {
            (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                br#"{"ok":true,"source":"override"}"#.to_vec(),
                0,
            )
        } else {
            (400, vec![], b"expected override".to_vec(), 0)
        }
    })
    .await;

    let db = Database::open_in_memory().expect("db");
    let repo = db.repo();
    let ws = repo.list_workspaces().expect("ws")[0].clone();
    let col = Collection::new(&ws.id, "Original Col");
    repo.upsert_collection(&col).expect("col");

    // Original saved request is GET /original with X-Original header
    let mut orig_req = ApiRequest::new(
        "Original Req",
        HttpMethod::Get,
        format!("{base_url}/original"),
    );
    orig_req.collection_id = Some(col.id.clone());
    orig_req
        .headers
        .push(KeyValuePair::new("X-Original", "keep-intact"));
    repo.upsert_request(&orig_req).expect("save req");

    // Build flow node that overrides Method, URL, Header, and Body ONLY inside the Flow!
    let mut flow = Flow::empty(&ws.id, "Override Flow");
    flow.settings.require_prod_confirmation = false;
    let s = FlowNode::start([0.0, 0.0]);
    let mut n1 = FlowNode::request(
        "Custom Step",
        Some(orig_req.id.clone()),
        "Original Req",
        [200.0, 0.0],
    );
    if let FlowNodeKind::Request(ref mut cfg) = n1.kind {
        cfg.overrides = FlowRequestOverrides {
            method: Some(HttpMethod::Post),
            url: Some(format!("{base_url}/override-endpoint")),
            headers: vec![KeyValuePair::new("X-Flow-Custom", "flow-only-val")],
            replace_headers: false,
            params: Vec::new(),
            replace_params: false,
            body: Some(RequestBody::Json(
                r#"{"msg":"overridden_payload"}"#.to_string(),
            )),
            auth: None,
        };
    }
    let e = FlowNode::end("Done", EndOutcome::Success, [420.0, 0.0]);
    flow.edges = vec![
        FlowEdge::new(&s.id, EdgePort::Out, &n1.id),
        FlowEdge::new(&n1.id, EdgePort::Out, &e.id),
    ];
    flow.nodes = vec![s, n1, e];
    repo.upsert_flow(&flow).expect("save flow");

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

    assert_eq!(
        run.status,
        FlowRunStatus::Passed,
        "err={:?}",
        run.error_summary
    );

    // Verify saved Collection request is 100% untouched!
    let reloaded = repo
        .get_request(&orig_req.id)
        .expect("get req")
        .expect("exists");
    assert_eq!(reloaded.method, HttpMethod::Get);
    assert_eq!(reloaded.url, format!("{base_url}/original"));
    assert_eq!(reloaded.headers.len(), 1);
    assert_eq!(reloaded.headers[0].key, "X-Original");
    assert_eq!(reloaded.body, RequestBody::None);
}

#[tokio::test]
async fn dataset_and_iteration_runner_isolates_rows_and_handles_csv_json() {
    let base_url = spawn_part2_mock_server(|first_line, _| {
        if first_line.contains("user=u1") {
            (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                br#"{"user":"u1","score":50}"#.to_vec(),
                0,
            )
        } else if first_line.contains("user=u2") {
            (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                br#"{"user":"u2","score":90}"#.to_vec(),
                0,
            )
        } else {
            (400, vec![], b"bad user".to_vec(), 0)
        }
    })
    .await;

    // Test JSON & CSV dataset importers + validation
    let ds_json = FlowDataset::from_json_array(
        r#"[{"uid":"u1","min_score":40},{"uid":"u2","min_score":80}]"#,
    )
    .expect("json dataset");
    assert_eq!(ds_json.rows.len(), 2);
    assert!(ds_json.validate().is_empty());

    let ds_csv = FlowDataset::from_csv("uid,min_score\nu1,40\nu2,80\n").expect("csv dataset");
    assert_eq!(ds_csv.rows.len(), 2);

    let db = Database::open_in_memory().expect("db");
    let repo = db.repo();
    let ws = repo.list_workspaces().expect("ws")[0].clone();

    let mut flow = Flow::empty(&ws.id, "Dataset Flow");
    flow.dataset = ds_json;
    if let Some(col) = flow.dataset.columns.iter_mut().find(|c| c.name == "uid") {
        col.mapped_variable = "target_user".to_string();
    }
    flow.settings.require_prod_confirmation = false;

    let s = FlowNode::start([0.0, 0.0]);
    let mut n1 = FlowNode::request("Fetch Score", None, "", [200.0, 0.0]);
    if let FlowNodeKind::Request(ref mut cfg) = n1.kind {
        cfg.overrides.url = Some(format!("{base_url}/score?user={{{{target_user}}}}"));
        cfg.extractions
            .push(OutputExtraction::json_path("$.user", "seen_user", false));
        cfg.assertions
            .push(NodeAssertionRule::new(NodeAssertion::StatusEquals {
                expected: 200,
            }));
    }
    let e = FlowNode::end("Done", EndOutcome::Success, [420.0, 0.0]);
    flow.edges = vec![
        FlowEdge::new(&s.id, EdgePort::Out, &n1.id),
        FlowEdge::new(&n1.id, EdgePort::Out, &e.id),
    ];
    flow.nodes = vec![s, n1, e];

    let (_tx, rx) = watch::channel(false);
    let (batch_res, _) = execute_flow_batch(
        &HttpExecutor::new(),
        FlowExecutionInput {
            run_id: None,
            flow,
            collections: Vec::new(),
            active_environment: None,
            global_variables: Vec::new(),
            app_settings: AppSettings::default(),
            runtime_inputs: HashMap::new(),
            network_policy: None,
            single_node_id: None,
            seed_context: None,
        },
        FlowRunMode::DatasetAll,
        None,
        None,
        false,
        rx,
        |_| {},
    )
    .await;

    assert_eq!(batch_res.status, FlowRunStatus::Passed);
    assert_eq!(batch_res.iterations.len(), 2);
    assert!(batch_res.iterations.iter().all(|i| i.business_success));
}

#[tokio::test]
async fn setup_teardown_runs_cleanup_on_main_failure_and_respects_created_var_guard() {
    let teardown_hits = Arc::new(AtomicUsize::new(0));
    let guarded_hits = Arc::new(AtomicUsize::new(0));
    let td_clone = teardown_hits.clone();
    let gd_clone = guarded_hits.clone();

    let base_url = spawn_part2_mock_server(move |first_line, _| {
        if first_line.starts_with("POST /setup") {
            (
                201,
                vec![("Content-Type".into(), "application/json".into())],
                br#"{"fixture_id":"fx_99"}"#.to_vec(),
                0,
            )
        } else if first_line.starts_with("GET /main-fail") {
            (500, vec![], b"boom".to_vec(), 0)
        } else if first_line.starts_with("DELETE /cleanup/fx_99") {
            td_clone.fetch_add(1, Ordering::SeqCst);
            (200, vec![], b"cleaned".to_vec(), 0)
        } else if first_line.starts_with("DELETE /never-delete") {
            gd_clone.fetch_add(1, Ordering::SeqCst);
            (200, vec![], b"should not run".to_vec(), 0)
        } else {
            (404, vec![], b"404".to_vec(), 0)
        }
    })
    .await;

    let mut flow = Flow::empty("ws1", "Lifecycle Test");
    flow.settings.require_prod_confirmation = false;

    // Setup creates fixture_id
    let mut setup = FlowLifecycleStep::new("Create Fixture", None, false);
    setup.overrides.method = Some(HttpMethod::Post);
    setup.overrides.url = Some(format!("{base_url}/setup"));
    setup.extractions.push(OutputExtraction::json_path(
        "$.fixture_id",
        "fixture_id",
        false,
    ));
    flow.setup_steps.push(setup);

    // Teardown 1: cleans fixture_id (guard satisfied!)
    let mut td1 = FlowLifecycleStep::new("Delete Fixture", None, true);
    td1.overrides.method = Some(HttpMethod::Delete);
    td1.overrides.url = Some(format!("{base_url}/cleanup/{{{{fixture_id}}}}"));
    td1.require_created_var = Some("fixture_id".to_string());
    flow.teardown_steps.push(td1);

    // Teardown 2: guarded by `nonexistent_id` (MUST NOT RUN!)
    let mut td2 = FlowLifecycleStep::new("Guarded Cleanup", None, true);
    td2.overrides.method = Some(HttpMethod::Delete);
    td2.overrides.url = Some(format!("{base_url}/never-delete"));
    td2.require_created_var = Some("never_created_id".to_string());
    flow.teardown_steps.push(td2);

    // Main flow fails with HTTP 500
    let s = FlowNode::start([0.0, 0.0]);
    let mut n1 = FlowNode::request("Failing Main", None, "", [200.0, 0.0]);
    if let FlowNodeKind::Request(ref mut cfg) = n1.kind {
        cfg.overrides.url = Some(format!("{base_url}/main-fail"));
    }
    let e = FlowNode::end("End", EndOutcome::Success, [420.0, 0.0]);
    flow.edges = vec![
        FlowEdge::new(&s.id, EdgePort::Out, &n1.id),
        FlowEdge::new(&n1.id, EdgePort::Out, &e.id),
    ];
    flow.nodes = vec![s, n1, e];

    let (_tx, rx) = watch::channel(false);
    let (run, _) = execute_flow(
        &HttpExecutor::new(),
        FlowExecutionInput {
            run_id: None,
            flow,
            collections: Vec::new(),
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

    // Main failure MUST be preserved even though teardown succeeded!
    assert_eq!(run.status, FlowRunStatus::Failed);
    assert!(!run.business_success);
    assert_eq!(run.setup_results.len(), 1);
    assert_eq!(run.setup_results[0].status, NodeExecutionStatus::Passed);
    assert_eq!(
        teardown_hits.load(Ordering::SeqCst),
        1,
        "Teardown must run on main failure"
    );
    assert_eq!(
        guarded_hits.load(Ordering::SeqCst),
        0,
        "Guarded teardown must NOT delete unrelated records"
    );
}

#[tokio::test]
async fn json_schema_and_performance_assertions_distinguish_failures() {
    let schema = r#"{
        "type": "object",
        "required": ["success", "data"],
        "properties": {
            "success": { "type": "boolean" },
            "data": {
                "type": "array",
                "items": {
                    "type": "object",
                    "required": ["user_id", "rank"],
                    "properties": {
                        "user_id": { "type": "string" },
                        "rank": { "type": "integer", "minimum": 1 }
                    }
                }
            }
        }
    }"#;

    // 1. Strict schema validation (no silent coercion: "1" is not integer!)
    let valid_doc = json!({"success": true, "data": [{"user_id": "u1", "rank": 1}]});
    assert_eq!(
        validate_json_against_schema(schema, &valid_doc),
        SchemaValidationOutcome::Valid
    );

    let coerced_doc = json!({"success": true, "data": [{"user_id": "u1", "rank": "1"}]});
    match validate_json_against_schema(schema, &coerced_doc) {
        SchemaValidationOutcome::Mismatch(errs) => {
            assert!(errs.iter().any(|e| e.path.contains("rank")));
        }
        other => panic!("Expected schema mismatch, got {other:?}"),
    }

    // Invalid schema definition reported distinctly
    assert!(matches!(
        validate_json_against_schema("{bad json", &valid_doc),
        SchemaValidationOutcome::InvalidSchema(_)
    ));

    // 2. End-to-end Schema + Performance assertion execution
    let base_url = spawn_part2_mock_server(|_, _| {
        (
            200,
            vec![("Content-Type".into(), "application/json".into())],
            br#"{"success":true,"data":[{"user_id":"u1","rank":0}]}"#.to_vec(),
            40,
        )
    })
    .await;

    let mut flow = Flow::empty("ws1", "Schema & Perf");
    let schema_def = FlowSchemaDefinition::new("Leaderboard", schema);
    let sid = schema_def.id.clone();
    flow.schemas.push(schema_def);

    let s = FlowNode::start([0.0, 0.0]);
    let mut n1 = FlowNode::request("Check Board", None, "", [200.0, 0.0]);
    if let FlowNodeKind::Request(ref mut cfg) = n1.kind {
        cfg.overrides.url = Some(format!("{base_url}/board"));
        cfg.assertions
            .push(NodeAssertionRule::new(NodeAssertion::JsonSchemaValid {
                schema_id: Some(sid),
                inline_schema: None,
            }));
        cfg.assertions.push(NodeAssertionRule::new(
            NodeAssertion::ResponseSizeLessThan { max_bytes: 10_000 },
        ));
    }
    let e = FlowNode::end("End", EndOutcome::Success, [420.0, 0.0]);
    flow.edges = vec![
        FlowEdge::new(&s.id, EdgePort::Out, &n1.id),
        FlowEdge::new(&n1.id, EdgePort::Out, &e.id),
    ];
    flow.assertions.push(FlowAssertionRule::new(
        FlowAssertion::TotalFlowDurationLessThan { max_ms: 5 },
    ));
    flow.nodes = vec![s, n1, e];

    let (_tx, rx) = watch::channel(false);
    let (run, _) = execute_flow(
        &HttpExecutor::new(),
        FlowExecutionInput {
            run_id: None,
            flow,
            collections: Vec::new(),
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
    assert_eq!(run.schema_failures, 1, "rank=0 violates minimum: 1");
    assert!(
        run.performance_failures >= 1,
        "40ms delay must fail < 5ms total flow duration assertion"
    );
}

#[tokio::test]
async fn debugger_pauses_at_breakpoints_steps_and_never_reexecutes_completed_node() {
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = hits.clone();
    let base_url = spawn_part2_mock_server(move |_, _| {
        hits_clone.fetch_add(1, Ordering::SeqCst);
        (
            200,
            vec![("Content-Type".into(), "application/json".into())],
            br#"{"token":"dbg_secret_777"}"#.to_vec(),
            0,
        )
    })
    .await;

    let mut flow = Flow::empty("ws1", "Debug Flow");
    let s = FlowNode::start([0.0, 0.0]);
    let mut n1 = FlowNode::request("Step 1", None, "", [200.0, 0.0]);
    n1.breakpoint.before = true;
    n1.breakpoint.after = true;
    if let FlowNodeKind::Request(ref mut cfg) = n1.kind {
        cfg.overrides.url = Some(format!("{base_url}/one"));
        cfg.extractions
            .push(OutputExtraction::json_path("$.token", "dbg_token", true));
    }
    let e = FlowNode::end("End", EndOutcome::Success, [420.0, 0.0]);
    flow.edges = vec![
        FlowEdge::new(&s.id, EdgePort::Out, &n1.id),
        FlowEdge::new(&n1.id, EdgePort::Out, &e.id),
    ];
    flow.nodes = vec![s, n1, e];

    let (dbg_tx, dbg_rx) = mpsc::channel(8);
    let (_cancel_tx, cancel_rx) = watch::channel(false);
    let paused_phases = Arc::new(std::sync::Mutex::new(Vec::<DebugPausePhase>::new()));
    let phases_clone = paused_phases.clone();
    let tx_clone = dbg_tx.clone();

    let (run, _) = execute_flow_batch(
        &HttpExecutor::new(),
        FlowExecutionInput {
            run_id: None,
            flow,
            collections: Vec::new(),
            active_environment: None,
            global_variables: Vec::new(),
            app_settings: AppSettings::default(),
            runtime_inputs: HashMap::new(),
            network_policy: None,
            single_node_id: None,
            seed_context: None,
        },
        FlowRunMode::Single,
        None,
        Some(dbg_rx),
        false,
        cancel_rx,
        move |evt| {
            if let FlowExecutionEvent::Paused(snap) = evt {
                if let Ok(mut guard) = phases_clone.lock() {
                    guard.push(snap.phase);
                }
                if snap.phase == DebugPausePhase::AfterNode {
                    // Secret must be masked in debug variable row!
                    let tok = snap
                        .variables
                        .iter()
                        .find(|v| v.name == "dbg_token")
                        .expect("dbg_token visible");
                    assert!(tok.is_secret);
                    assert_ne!(tok.masked_value, "dbg_secret_777");
                }
                let _ = tx_clone.try_send(FlowDebugCommand::Continue);
            }
        },
    )
    .await;

    assert_eq!(run.status, FlowRunStatus::Passed);
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "Stepping/continuing must never re-execute a completed node"
    );
    let seen = paused_phases.lock().expect("phases").clone();
    assert_eq!(
        seen,
        vec![DebugPausePhase::BeforeNode, DebugPausePhase::AfterNode]
    );
}

#[test]
fn native_ruviaflow_export_import_roundtrip_remaps_ids_strips_secrets_and_rejects_foreign_formats()
{
    let db = Database::open_in_memory().expect("db");
    let repo = db.repo();
    let ws = repo.list_workspaces().expect("ws")[0].clone();
    let col = Collection::new(&ws.id, "API Col");
    repo.upsert_collection(&col).expect("col");

    let mut req = ApiRequest::new("Login", HttpMethod::Post, "https://api.example.test/login");
    req.collection_id = Some(col.id.clone());
    req.headers.push(KeyValuePair::new(
        "Authorization",
        "Bearer top-secret-hdr-999",
    ));
    repo.upsert_request(&req).expect("req");

    let mut flow = Flow::new(&ws.id, "Portable Auth Flow");
    flow.variables.push(FlowVariable::secret(
        "client_secret",
        "super-secret-client-123",
    ));
    flow.schemas.push(FlowSchemaDefinition::new(
        "LoginSchema",
        r#"{"type":"object"}"#,
    ));
    flow.dataset.columns.push(DatasetColumn::new("password"));
    let mut row = DatasetRow::new("R1");
    row.values
        .insert("password".to_string(), "never-export-me".to_string());
    flow.dataset.rows.push(row);

    let req_node = FlowNode::request("Login Node", Some(req.id.clone()), "Login", [200.0, 100.0]);
    flow.nodes.push(req_node);

    let trees = repo.load_collection_trees(&ws.id).expect("trees");
    let pkg_str = export_ruviaflow_package(
        &flow,
        &trees,
        None,
        &FlowExportOptions {
            include_sanitized_requests: true,
            include_dataset: true,
            include_environment_structure: false,
        },
    )
    .expect("export .ruviaflow");

    // Zero secrets in exported package!
    assert!(!pkg_str.contains("super-secret-client-123"));
    assert!(!pkg_str.contains("top-secret-hdr-999"));
    assert!(!pkg_str.contains("never-export-me"));

    // Import into a workspace with name conflict & no existing requests
    let mut existing_names = HashSet::new();
    existing_names.insert("Portable Auth Flow".to_string());

    let insp = inspect_ruviaflow_package(&pkg_str, &existing_names, &HashSet::new())
        .expect("inspect valid .ruviaflow");
    assert!(insp.has_name_conflict);
    assert_eq!(insp.package.dependencies.requests.len(), 1);

    let mut mappings = HashMap::new();
    mappings.insert(req.id.clone(), RequestDependencyAction::ImportSanitizedCopy);
    let mat = materialize_ruviaflow_import(
        &insp,
        "ws_target",
        &existing_names,
        &HashSet::new(),
        &FlowImportOptions {
            conflict_policy: FlowImportConflictPolicy::CreateUniqueCopy,
            override_name: None,
            target_collection_id: Some("col_target".to_string()),
            request_mappings: mappings,
        },
    );
    assert_ne!(
        mat.flow.id, flow.id,
        "UUID must be remapped for imported copy"
    );
    assert_eq!(mat.flow.name, "Portable Auth Flow (2)");
    assert_eq!(mat.new_requests.len(), 1);
    assert_ne!(mat.new_requests[0].id, req.id);
    assert_eq!(mat.flow.schemas.len(), 1);

    // Strictly reject foreign formats (Postman, Insomnia, Bruno, generic JSON, future version)!
    for foreign in [
        r#"{"info":{"_postman_id":"123","schema":"https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},"item":[]}"#,
        r#"{"_type":"export","__export_format":4,"resources":[]}"#,
        r#"{"nodes":[],"edges":[]}"#,
        "not even json: yaml: true",
    ] {
        let err = inspect_ruviaflow_package(foreign, &HashSet::new(), &HashSet::new())
            .expect_err("foreign format must be rejected");
        assert!(
            err.to_string().contains(UNSUPPORTED_FLOW_PACKAGE_MSG),
            "unexpected error: {err}"
        );
    }

    // Reject unsupported future format_version
    let future_ver = pkg_str.replace("\"format_version\": 1", "\"format_version\": 99");
    let err = inspect_ruviaflow_package(&future_ver, &HashSet::new(), &HashSet::new())
        .expect_err("future version must be rejected");
    assert!(err.to_string().contains("format_version 99"));
}
