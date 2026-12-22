mod common;

use ruvia::core::environment::VariableResolver;
use ruvia::core::request::{ApiRequest, AuthConfig, HttpMethod, KeyValuePair, RequestBody};
use ruvia::errors::AppError;
use ruvia::network::HttpExecutor;
use ruvia::settings::AppSettings;
use tokio::sync::oneshot;

#[tokio::test]
async fn execute_get_post_headers_and_auth_against_mock_server() {
    let server = common::MockServer::start().await;
    let executor = HttpExecutor::new();
    let resolver = VariableResolver::default();

    // GET with repeated query params and bearer auth
    let mut get_req = ApiRequest::new("Get Items", HttpMethod::Get, server.url("/items"));
    get_req.params.push(KeyValuePair::new("tag", "a"));
    get_req.params.push(KeyValuePair::new("tag", "b"));
    get_req.auth = AuthConfig::Bearer {
        token: "secret-tok".into(),
    };
    let resolved = resolver.resolve_request(&get_req, &[], None);
    let (_tx, rx) = oneshot::channel();
    let resp = executor
        .execute(resolved, AppSettings::default(), rx)
        .await
        .unwrap();
    assert_eq!(resp.status_code, 200);
    assert_eq!(resp.cookies.len(), 1);
    assert_eq!(resp.cookies[0].name, "session");
    let json: serde_json::Value = serde_json::from_slice(&resp.body_bytes).unwrap();
    assert_eq!(json["method"], "GET");
    assert_eq!(json["target"], "/items?tag=a&tag=b");
    assert_eq!(json["headers"]["authorization"], "Bearer secret-tok");

    // POST JSON body
    let mut post_req = ApiRequest::new("Create Item", HttpMethod::Post, server.url("/items"));
    post_req.body = RequestBody::Json(r#"{"name":"widget"}"#.into());
    let resolved = resolver.resolve_request(&post_req, &[], None);
    let (_tx, rx) = oneshot::channel();
    let resp = executor
        .execute(resolved, AppSettings::default(), rx)
        .await
        .unwrap();
    assert_eq!(resp.status_code, 200);
    let json: serde_json::Value = serde_json::from_slice(&resp.body_bytes).unwrap();
    assert_eq!(json["method"], "POST");
    assert_eq!(json["headers"]["content-type"], "application/json");
    assert_eq!(json["body"], r#"{"name":"widget"}"#);
}

#[tokio::test]
async fn execute_redirect_limit_timeout_and_cancellation() {
    let server = common::MockServer::start().await;
    let executor = HttpExecutor::new();
    let resolver = VariableResolver::default();

    // Redirect follows to /echo
    let redir_req = ApiRequest::new("Redir", HttpMethod::Get, server.url("/redirect"));
    let (_tx, rx) = oneshot::channel();
    let resp = executor
        .execute(
            resolver.resolve_request(&redir_req, &[], None),
            AppSettings::default(),
            rx,
        )
        .await
        .unwrap();
    assert_eq!(resp.status_code, 200);
    assert!(!resp.redirect_chain.is_empty());

    // Timeout
    let mut slow_req = ApiRequest::new("Slow", HttpMethod::Get, server.url("/delay"));
    slow_req.settings.timeout_ms = Some(150);
    let (_tx, rx) = oneshot::channel();
    let err = executor
        .execute(
            resolver.resolve_request(&slow_req, &[], None),
            AppSettings::default(),
            rx,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::Timeout(_)));

    // Mid-flight cancellation
    let cancel_req = ApiRequest::new("CancelMe", HttpMethod::Get, server.url("/delay"));
    let (tx, rx) = oneshot::channel();
    let exec_fut = executor.execute(
        resolver.resolve_request(&cancel_req, &[], None),
        AppSettings::default(),
        rx,
    );
    let cancel_task = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        let _ = tx.send(());
    });
    let err = exec_fut.await.unwrap_err();
    let _ = cancel_task.await;
    assert!(matches!(err, AppError::Cancelled));
}
