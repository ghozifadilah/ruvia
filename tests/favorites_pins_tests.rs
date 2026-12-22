use rusqlite::Connection;
use ruvia::core::collection::{Collection, Workspace};
use ruvia::core::request::{ApiRequest, HttpMethod};
use ruvia::storage::migrations::run_migrations;
use ruvia::storage::Database;
use tempfile::TempDir;

#[test]
fn favorites_and_pins_lifecycle_move_delete_and_persistence() {
    let dir = TempDir::new().unwrap();
    let db = Database::open_in_dir(dir.path()).unwrap();
    let repo = db.repo();

    let ws = Workspace::new("Bookmarks");
    repo.create_workspace(&ws).unwrap();
    let col1 = Collection::new(&ws.id, "Col1");
    let col2 = Collection::new(&ws.id, "Col2");
    repo.upsert_collection(&col1).unwrap();
    repo.upsert_collection(&col2).unwrap();

    let mut r_fav = ApiRequest::new("FavOnly", HttpMethod::Get, "https://a.test");
    r_fav.collection_id = Some(col1.id.clone());
    let mut r_pin = ApiRequest::new("PinOnly", HttpMethod::Get, "https://b.test");
    r_pin.collection_id = Some(col1.id.clone());
    let mut r_both = ApiRequest::new("Both", HttpMethod::Post, "https://c.test");
    r_both.collection_id = Some(col1.id.clone());
    repo.upsert_request(&r_fav).unwrap();
    repo.upsert_request(&r_pin).unwrap();
    repo.upsert_request(&r_both).unwrap();

    repo.set_request_favorite(&r_fav.id, true).unwrap();
    repo.set_request_pinned(&r_pin.id, true).unwrap();
    repo.set_request_favorite(&r_both.id, true).unwrap();
    repo.set_request_pinned(&r_both.id, true).unwrap();

    assert_eq!(repo.list_favorite_requests(&ws.id).unwrap().len(), 2);
    assert_eq!(repo.list_pinned_requests(&ws.id).unwrap().len(), 2);

    // Move preserves both flags
    repo.move_request(&r_both.id, &col2.id, None, None).unwrap();
    let moved = repo.get_request(&r_both.id).unwrap().unwrap();
    assert!(moved.is_favorite && moved.is_pinned);

    // Unfavorite & unpin do NOT delete requests
    repo.set_request_favorite(&r_fav.id, false).unwrap();
    repo.set_request_pinned(&r_pin.id, false).unwrap();
    assert!(repo.get_request(&r_fav.id).unwrap().is_some());
    assert!(repo.get_request(&r_pin.id).unwrap().is_some());

    // Reopen DB and verify persistence
    drop(repo);
    drop(db);
    let db2 = Database::open_in_dir(dir.path()).unwrap();
    let repo2 = db2.repo();
    let favs = repo2.list_favorite_requests(&ws.id).unwrap();
    let pins = repo2.list_pinned_requests(&ws.id).unwrap();
    assert_eq!(favs.len(), 1);
    assert_eq!(favs[0].id, r_both.id);
    assert_eq!(pins.len(), 1);
    assert_eq!(pins[0].id, r_both.id);

    // Deleting a favorite/pinned request removes it cleanly from both queries
    repo2.delete_request(&r_both.id).unwrap();
    assert!(repo2.list_favorite_requests(&ws.id).unwrap().is_empty());
    assert!(repo2.list_pinned_requests(&ws.id).unwrap().is_empty());
}

#[test]
fn migration_v1_to_v2_preserves_existing_requests() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("ruvia.db");

    // Seed a v1-only schema database with an existing request row.
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(include_str!(
            "../src/storage/migrations/001_initial_schema.sql"
        ))
        .unwrap();
        conn.execute(
            "INSERT INTO schema_migrations (version, name, applied_at) VALUES (1, '001_initial_schema', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO workspaces (id, name, description, created_at, updated_at) VALUES ('ws1', 'Legacy', '', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO collections (id, workspace_id, name, description, created_at, updated_at) VALUES ('col1', 'ws1', 'Old Col', '', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO requests (id, collection_id, name, method, url, created_at, updated_at) VALUES ('req1', 'col1', 'Legacy Req', 'GET', 'https://legacy.test', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        run_migrations(&conn, Some(&db_path)).unwrap();
    }

    let db = Database::open_in_dir(dir.path()).unwrap();
    let req = db.repo().get_request("req1").unwrap().unwrap();
    assert_eq!(req.name, "Legacy Req");
    assert!(!req.is_favorite);
    assert!(!req.is_pinned);
}
