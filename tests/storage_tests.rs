use ruvia::core::collection::{Collection, Folder, Workspace};
use ruvia::core::environment::{Environment, Variable};
use ruvia::core::request::{ApiRequest, HttpMethod, RequestBody};
use ruvia::settings::{AppSettings, ThemeMode};
use ruvia::storage::Database;
use tempfile::TempDir;

#[test]
fn sqlite_persistence_and_encrypted_secrets_across_reopen() {
    let dir = TempDir::new().unwrap();
    let ws_id;
    let col_id;
    let req_id;

    {
        let db = Database::open_in_dir(dir.path()).unwrap();
        let repo = db.repo();

        let ws = Workspace::new("Team API");
        ws_id = ws.id.clone();
        repo.create_workspace(&ws).unwrap();

        let mut col = Collection::new(&ws.id, "Billing");
        col.variables
            .push(Variable::secret("col_secret", "top-secret-col"));
        col_id = col.id.clone();
        repo.upsert_collection(&col).unwrap();

        let folder = Folder::new(&col.id, None, "Invoices");
        repo.upsert_folder(&folder).unwrap();

        let mut req = ApiRequest::new("Create Invoice", HttpMethod::Post, "{{base_url}}/invoices");
        req.collection_id = Some(col.id.clone());
        req.folder_id = Some(folder.id.clone());
        req.body = RequestBody::Json(r#"{"amount":100}"#.into());
        req_id = req.id.clone();
        repo.upsert_request(&req).unwrap();

        let mut env = Environment::new(&ws.id, "Staging");
        env.variables
            .push(Variable::new("base_url", "https://staging.example.com"));
        env.variables
            .push(Variable::secret("api_token", "sk-live-secret-123"));
        repo.upsert_environment(&env).unwrap();

        let settings = AppSettings {
            theme: ThemeMode::Light,
            active_workspace_id: Some(ws.id.clone()),
            ..Default::default()
        };
        repo.save_settings(&settings).unwrap();
    }

    // Verify secret value is NOT stored in plaintext inside the raw SQLite file
    let db_bytes = std::fs::read(dir.path().join("ruvia.db")).unwrap();
    let db_text = String::from_utf8_lossy(&db_bytes);
    assert!(!db_text.contains("sk-live-secret-123"));
    assert!(!db_text.contains("top-secret-col"));

    // Reopen database from disk and assert everything persisted cleanly
    let db2 = Database::open_in_dir(dir.path()).unwrap();
    let repo2 = db2.repo();

    let loaded_settings = repo2.load_settings().unwrap();
    assert_eq!(loaded_settings.theme, ThemeMode::Light);
    assert_eq!(
        loaded_settings.active_workspace_id.as_deref(),
        Some(ws_id.as_str())
    );

    let trees = repo2.load_collection_trees(&ws_id).unwrap();
    assert_eq!(trees.len(), 1);
    assert_eq!(trees[0].collection.id, col_id);
    assert_eq!(
        trees[0].collection.variables[0].effective_value(),
        "top-secret-col"
    );
    assert_eq!(trees[0].folders.len(), 1);
    assert_eq!(trees[0].requests.len(), 1);
    assert_eq!(trees[0].requests[0].id, req_id);

    let envs = repo2.list_environments(&ws_id).unwrap();
    assert_eq!(envs.len(), 1);
    let tok = envs[0]
        .variables
        .iter()
        .find(|v| v.key == "api_token")
        .unwrap();
    assert_eq!(tok.effective_value(), "sk-live-secret-123");
}
