use ruvia::core::collection::{Collection, CollectionTree};
use ruvia::core::environment::{Environment, Variable};
use ruvia::core::import_export::{
    count_secrets, curl, har, import_from_str, native, openapi, postman, redact_collection_tree,
    ImportFormat, ImportOptions,
};
use ruvia::core::request::{ApiRequest, AuthConfig, HttpMethod, KeyValuePair, RequestBody};
use ruvia::storage::Database;
use tempfile::TempDir;

#[test]
fn insomnia_style_har_import_and_sqlite_round_trip() {
    let large_items: Vec<String> = (0..5_000)
        .map(|i| format!(r#"{{"id":{i},"value":"item-{i:04}"}}"#))
        .collect();
    let large_json_body = format!(r#"{{"items":[{}]}}"#, large_items.join(","));
    let large_response = "x".repeat(250_000);

    let har_doc = serde_json::json!({
        "log": {
            "version": "1.2",
            "creator": { "name": "Insomnia REST Client", "version": "11.0.0" },
            "entries": [
                {
                    "comment": "Create Order",
                    "request": {
                        "method": "POST",
                        "url": "https://api.example.com/v1/orders",
                        "cookies": [{ "name": "session_id", "value": "demo-cookie" }],
                        "headers": [{ "name": "Content-Type", "value": "application/json" }],
                        "queryString": [],
                        "postData": {
                            "mimeType": "application/json",
                            "text": large_json_body
                        }
                    },
                    "response": {
                        "status": 200,
                        "content": { "mimeType": "text/plain", "text": large_response }
                    }
                },
                {
                    "comment": "Upload Avatar",
                    "request": {
                        "method": "POST",
                        "url": "https://api.example.com/v1/avatar",
                        "cookies": [],
                        "headers": [],
                        "queryString": [],
                        "postData": {
                            "mimeType": "multipart/form-data",
                            "params": [
                                { "name": "label", "value": "profile" },
                                { "name": "file", "fileName": "avatar.png" }
                            ]
                        }
                    },
                    "response": { "status": 200, "content": {} }
                },
                {
                    "comment": "List Metrics",
                    "request": {
                        "method": "GET",
                        "url": "https://analytics.example.org/metrics",
                        "cookies": [],
                        "headers": [{ "name": "Accept", "value": "application/json" }],
                        "queryString": [
                            { "name": "interval", "value": "yearly" },
                            { "name": "tag", "value": "a" },
                            { "name": "tag", "value": "b" }
                        ],
                        "postData": { "mimeType": "", "text": "" }
                    },
                    "response": { "status": 200, "content": {} }
                },
                {
                    "comment": "",
                    "request": {
                        "method": "POST",
                        "url": "https://auth.example.org/oauth/token",
                        "cookies": [],
                        "headers": [],
                        "queryString": [],
                        "postData": {
                            "mimeType": "application/x-www-form-urlencoded",
                            "params": [
                                { "name": "grant_type", "value": "refresh_token" },
                                { "name": "client_id", "value": "demo-client" },
                                { "name": "scope", "value": "read" }
                            ]
                        }
                    },
                    "response": { "status": 200, "content": {} }
                }
            ]
        }
    });

    let har_str = har_doc.to_string();
    let opts = ImportOptions::new("ws-test");
    let bundle = import_from_str(None, Some("capture.har"), &har_str, &opts)
        .expect("HAR import should succeed");

    assert_eq!(bundle.detected_format, ImportFormat::Har);
    assert_eq!(bundle.collections.len(), 1);
    let tree = &bundle.collections[0];
    assert_eq!(tree.requests.len(), 4);
    assert_eq!(tree.folders.len(), 3, "Expected 3 host-based folders");

    // Entry 0: POST JSON with cookie folded into Cookie header and large body preserved
    let e0 = &tree.requests[0];
    assert_eq!(e0.name, "Create Order");
    assert_eq!(e0.method, HttpMethod::Post);
    assert_eq!(e0.url, "https://api.example.com/v1/orders");
    assert!(matches!(e0.body, RequestBody::Json(ref s) if s.len() > 100_000));
    assert!(e0.headers.iter().any(
        |h| h.key.eq_ignore_ascii_case("cookie") && h.value.contains("session_id=demo-cookie")
    ));

    // Entry 1: POST multipart/form-data with text & file fields
    let e1 = &tree.requests[1];
    assert_eq!(e1.method, HttpMethod::Post);
    assert_eq!(e1.name, "Upload Avatar");
    assert!(matches!(e1.body, RequestBody::Multipart(ref f) if f.len() == 2 && f[1].is_file));

    // Entry 2: GET with repeated queryString params
    let e2 = &tree.requests[2];
    assert_eq!(e2.method, HttpMethod::Get);
    assert_eq!(e2.name, "List Metrics");
    assert_eq!(e2.params.len(), 3);
    assert!(e2
        .params
        .iter()
        .any(|p| p.key == "interval" && p.value == "yearly"));

    // Entry 3: Empty comment falls back to METHOD /path, urlencoded body mapped cleanly
    let e3 = &tree.requests[3];
    assert_eq!(e3.method, HttpMethod::Post);
    assert_eq!(e3.name, "POST /oauth/token");
    assert!(matches!(e3.body, RequestBody::FormUrlEncoded(ref f) if f.len() == 3));

    // Persist transactionally into SQLite, reopen, and verify all records survive intact
    let dir = TempDir::new().unwrap();
    let ws_id;
    {
        let db = Database::open_in_dir(dir.path()).unwrap();
        ws_id = db.repo().list_workspaces().unwrap()[0].id.clone();
        let (cols, folders, reqs, envs) = db
            .repo()
            .import_bundle_transactional(&bundle, &ws_id)
            .unwrap();
        assert_eq!((cols, folders, reqs, envs), (1, 3, 4, 0));
    }

    let db2 = Database::open_in_dir(dir.path()).unwrap();
    let loaded = db2.repo().load_collection_trees(&ws_id).unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].folders.len(), 3);
    assert_eq!(loaded[0].requests.len(), 4);
}

#[test]
fn postman_har_openapi_native_round_trips_and_secret_redaction() {
    let mut col = Collection::new("ws1", "Demo API");
    col.variables
        .push(Variable::new("base_url", "https://api.demo.dev"));
    col.variables
        .push(Variable::secret("api_secret", "super-secret"));

    let mut req = ApiRequest::new("Create User", HttpMethod::Post, "{{base_url}}/users");
    req.collection_id = Some(col.id.clone());
    req.params.push(KeyValuePair::new("notify", "true"));
    req.headers.push(KeyValuePair::new("X-Trace", "123"));
    req.body = RequestBody::Json(r#"{"name":"Alice"}"#.into());
    req.auth = AuthConfig::Bearer {
        token: "bearer-secret-token".into(),
    };

    let tree = CollectionTree {
        collection: col,
        folders: vec![],
        requests: vec![req.clone()],
    };

    assert!(count_secrets(std::slice::from_ref(&tree), &[]) >= 2);
    let redacted = redact_collection_tree(&tree);
    assert_eq!(count_secrets(&[redacted], &[]), 0);

    let opts = ImportOptions::new("ws2");

    // Postman v2.1 round-trip
    let pm_json = postman::export_postman_collection(&tree).unwrap();
    let pm_back = import_from_str(None, Some("demo.json"), &pm_json, &opts).unwrap();
    assert_eq!(pm_back.detected_format, ImportFormat::PostmanCollectionV21);
    assert_eq!(pm_back.collections[0].requests.len(), 1);
    assert_eq!(pm_back.collections[0].requests[0].method, HttpMethod::Post);

    // HAR export + re-import round-trip
    let har_json = har::export_collection_to_har(&tree).unwrap();
    let har_back = import_from_str(None, Some("demo.har"), &har_json, &opts).unwrap();
    assert_eq!(har_back.detected_format, ImportFormat::Har);
    assert_eq!(har_back.collections[0].requests.len(), 1);

    // OpenAPI YAML export + re-import round-trip
    let oa_yaml = openapi::export_openapi_yaml(&tree).unwrap();
    let oa_back = import_from_str(None, Some("spec.yaml"), &oa_yaml, &opts).unwrap();
    assert_eq!(oa_back.detected_format, ImportFormat::OpenApi);
    assert_eq!(oa_back.collections[0].requests.len(), 1);

    // Native backup round-trip with environment
    let mut env = Environment::new("ws1", "Prod");
    env.variables
        .push(Variable::new("base_url", "https://prod.demo.dev"));
    let backup = native::export_native_backup(std::slice::from_ref(&tree), &[env]).unwrap();
    let backup_back = import_from_str(None, Some("backup.json"), &backup, &opts).unwrap();
    assert_eq!(backup_back.detected_format, ImportFormat::NativeBackup);
    assert_eq!(backup_back.collections.len(), 1);
    assert_eq!(backup_back.environments.len(), 1);

    // cURL export + parse round-trip
    let curl_cmd = curl::generate_curl(&req);
    let (parsed_req, _warnings) = curl::parse_curl(&curl_cmd).unwrap();
    assert_eq!(parsed_req.method, HttpMethod::Post);
    assert!(parsed_req.headers.iter().any(|h| h.key == "X-Trace"));
    assert!(matches!(parsed_req.body, RequestBody::Json(_)));
}
