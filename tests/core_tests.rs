use chrono::Utc;
use ruvia::core::environment::{Variable, VariableResolver};
use ruvia::core::request::{
    build_effective_url, parse_query_params_from_url, ApiKeyLocation, ApiRequest, AuthConfig,
    HttpMethod, KeyValuePair,
};
use ruvia::core::response::ApiResponse;
use ruvia::core::testing::{evaluate_assertions, Assertion, AssertionRule};
use ruvia::network::auth::build_auth_artifacts;
use ruvia::security::{redact_diagnostics, redact_headers, SecretStore};

#[test]
fn url_query_parsing_and_repeated_keys() {
    let (base, params) = parse_query_params_from_url(
        "https://api.example.com/search?tag=rust&tag=gui&q=hello+world",
    );
    assert_eq!(base, "https://api.example.com/search");
    assert_eq!(params.len(), 3);
    assert_eq!(params[0].key, "tag");
    assert_eq!(params[0].value, "rust");
    assert_eq!(params[1].key, "tag");
    assert_eq!(params[1].value, "gui");
    assert_eq!(params[2].key, "q");
    assert_eq!(params[2].value, "hello world");

    let rebuilt = build_effective_url(&base, &params, false);
    assert_eq!(
        rebuilt,
        "https://api.example.com/search?tag=rust&tag=gui&q=hello%20world"
    );
}

#[test]
fn variable_resolution_precedence_and_secret_redaction() {
    let global = vec![
        Variable::new("base", "global"),
        Variable::new("only_global", "g"),
    ];
    let env = vec![
        Variable::new("base", "env"),
        Variable::secret("token", "super-secret-xyz"),
    ];
    let col = vec![Variable::new("base", "collection")];
    let req = vec![Variable::new("base", "request")];

    let resolver = VariableResolver::new(&req, &col, &env, &global);
    let r = resolver.resolve_str("{{base}}/{{only_global}}?t={{token}}&u={{missing}}");
    assert_eq!(r.resolved, "request/g?t=super-secret-xyz&u={{missing}}");
    assert!(r.redacted_preview.contains("••••••••"));
    assert!(!r.redacted_preview.contains("super-secret-xyz"));
    assert_eq!(r.unresolved, vec!["missing".to_string()]);
}

#[test]
fn secret_store_round_trip_and_redaction_helpers() {
    let store = SecretStore::ephemeral();
    let enc = store.encrypt("my-api-token-999").unwrap();
    assert!(SecretStore::is_encrypted(&enc));
    assert_ne!(enc, "my-api-token-999");
    assert_eq!(store.decrypt(&enc).unwrap(), "my-api-token-999");

    let headers = vec![
        ("Authorization".to_string(), "Bearer abc".to_string()),
        ("Accept".to_string(), "application/json".to_string()),
    ];
    let red = redact_headers(&headers);
    assert_eq!(red[0].1, "[REDACTED]");
    assert_eq!(red[1].1, "application/json");

    let diag = redact_diagnostics(
        "failed sending supersecret123",
        &["supersecret123".to_string()],
    );
    assert!(!diag.contains("supersecret123"));
    assert!(diag.contains("[REDACTED]"));
}

#[test]
fn auth_artifact_generation() {
    let (h, q) = build_auth_artifacts(&AuthConfig::Bearer {
        token: "tok123".into(),
    });
    assert_eq!(h, Some(("Authorization".into(), "Bearer tok123".into())));
    assert!(q.is_none());

    let (h, _) = build_auth_artifacts(&AuthConfig::Basic {
        username: "u".into(),
        password: "p".into(),
    });
    assert_eq!(h, Some(("Authorization".into(), "Basic dTpw".into())));

    let (h, q) = build_auth_artifacts(&AuthConfig::ApiKey {
        key: "api_key".into(),
        value: "k9".into(),
        location: ApiKeyLocation::Query,
    });
    assert!(h.is_none());
    assert_eq!(q, Some(("api_key".into(), "k9".into())));
}

#[test]
fn declarative_assertions_evaluate_all_rules() {
    let body = br#"{"status":"ok","data":{"items":[{"id":42}]}}"#.to_vec();
    let resp = ApiResponse {
        status_code: 200,
        status_text: "OK".into(),
        duration_ms: 85,
        size_bytes: body.len(),
        timestamp: Utc::now(),
        effective_url: "http://localhost/test".into(),
        redirect_chain: vec![],
        headers: vec![("content-type".into(), "application/json".into())],
        cookies: vec![],
        body_bytes: body,
        content_type: "application/json".into(),
        truncated: false,
        assertion_results: vec![],
    };

    let rules = vec![
        AssertionRule::new(Assertion::StatusEquals(200)),
        AssertionRule::new(Assertion::ResponseTimeLessThan(200)),
        AssertionRule::new(Assertion::HeaderExists("Content-Type".into())),
        AssertionRule::new(Assertion::BodyContains("ok".into())),
        AssertionRule::new(Assertion::BodyNotContains("error".into())),
        AssertionRule::new(Assertion::BodyMatchesRegex(r#""id":\s*42"#.into())),
        AssertionRule::new(Assertion::JsonPathEquals {
            path: "data.items[0].id".into(),
            expected: "42".into(),
        }),
    ];
    let results = evaluate_assertions(&rules, &resp);
    assert_eq!(results.len(), 7);
    assert!(results.iter().all(|r| r.passed));

    let mut req = ApiRequest::new("Test", HttpMethod::Get, "http://localhost");
    req.params.push(KeyValuePair::new("a", "1"));
    assert_eq!(req.params.len(), 1);
}

#[test]
fn pretty_json_and_tree_preserve_server_key_order() {
    let raw = br#"{"data":{"z":1,"a":2},"message":"ok","code":200}"#.to_vec();
    let resp = ApiResponse {
        status_code: 200,
        status_text: "OK".into(),
        duration_ms: 10,
        size_bytes: raw.len(),
        timestamp: chrono::Utc::now(),
        effective_url: "http://localhost/order".into(),
        redirect_chain: vec![],
        headers: vec![("content-type".into(), "application/json".into())],
        cookies: vec![],
        body_bytes: raw.clone(),
        content_type: "application/json".into(),
        truncated: false,
        assertion_results: vec![],
    };

    let pretty = resp.pretty_json().expect("valid pretty JSON");
    let data_pos = pretty.find("\"data\"").expect("data key");
    let message_pos = pretty.find("\"message\"").expect("message key");
    let code_pos = pretty.find("\"code\"").expect("code key");
    assert!(
        data_pos < message_pos && message_pos < code_pos,
        "Expected original server key order (data, message, code), got:\n{pretty}"
    );
    let z_pos = pretty.find("\"z\"").expect("z key");
    let a_pos = pretty.find("\"a\"").expect("a key");
    assert!(
        z_pos < a_pos,
        "Expected nested key order (z, a), got:\n{pretty}"
    );

    let parsed: serde_json::Value = serde_json::from_slice(&raw).expect("parse JSON");
    let keys: Vec<&str> = parsed
        .as_object()
        .expect("root object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, vec!["data", "message", "code"]);
}
