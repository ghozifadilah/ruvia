use ruvia::core::collection::{validate_move, Collection, DropTarget, Folder, MoveItem, Workspace};
use ruvia::core::request::{ApiRequest, HttpMethod, KeyValuePair, RequestBody};
use ruvia::storage::Database;
use tempfile::TempDir;

#[test]
fn move_requests_and_folders_across_collections_with_persistence() {
    let dir = TempDir::new().unwrap();
    let db = Database::open_in_dir(dir.path()).unwrap();
    let repo = db.repo();

    let ws = Workspace::new("Move Test");
    repo.create_workspace(&ws).unwrap();

    let col_a = Collection::new(&ws.id, "Collection A");
    let col_b = Collection::new(&ws.id, "Collection B");
    repo.upsert_collection(&col_a).unwrap();
    repo.upsert_collection(&col_b).unwrap();

    let f_parent = Folder::new(&col_a.id, None, "Parent");
    let f_child = Folder::new(&col_a.id, Some(f_parent.id.clone()), "Child");
    let f_sibling = Folder::new(&col_a.id, None, "Sibling");
    repo.upsert_folder(&f_parent).unwrap();
    repo.upsert_folder(&f_child).unwrap();
    repo.upsert_folder(&f_sibling).unwrap();

    let mut req1 = ApiRequest::new("First", HttpMethod::Post, "https://example.com/1");
    req1.collection_id = Some(col_a.id.clone());
    req1.folder_id = Some(f_parent.id.clone());
    req1.headers.push(KeyValuePair::new("X-Custom", "kept"));
    req1.body = RequestBody::Json(r#"{"keep":true}"#.into());
    req1.is_favorite = true;
    req1.is_pinned = true;

    let mut req2 = ApiRequest::new("Nested", HttpMethod::Get, "https://example.com/2");
    req2.collection_id = Some(col_a.id.clone());
    req2.folder_id = Some(f_child.id.clone());
    req2.is_favorite = true;

    let mut req3 = ApiRequest::new("RootB", HttpMethod::Get, "https://example.com/3");
    req3.collection_id = Some(col_b.id.clone());
    req3.sort_order = 0;

    repo.upsert_request(&req1).unwrap();
    repo.upsert_request(&req2).unwrap();
    repo.upsert_request(&req3).unwrap();

    // 1. Move req1 between folders in the same collection
    repo.move_request(&req1.id, &col_a.id, Some(&f_sibling.id), Some(0))
        .unwrap();
    let loaded = repo.get_request(&req1.id).unwrap().unwrap();
    assert_eq!(loaded.collection_id.as_deref(), Some(col_a.id.as_str()));
    assert_eq!(loaded.folder_id.as_deref(), Some(f_sibling.id.as_str()));
    assert!(loaded.is_favorite && loaded.is_pinned);
    assert_eq!(loaded.headers[0].value, "kept");
    assert_eq!(loaded.body, RequestBody::Json(r#"{"keep":true}"#.into()));

    // 2. Move req1 to Collection B root BEFORE req3 (reordering)
    repo.move_request(&req1.id, &col_b.id, None, Some(0))
        .unwrap();
    let col_b_reqs = repo.list_requests_in_collection(&col_b.id).unwrap();
    assert_eq!(col_b_reqs.len(), 2);
    assert_eq!(col_b_reqs[0].id, req1.id);
    assert_eq!(col_b_reqs[1].id, req3.id);

    // 3. Reorder req3 before req1 and verify persistence
    repo.move_request(&req3.id, &col_b.id, None, Some(0))
        .unwrap();

    // 4. Reject moving f_parent into itself and into its descendant f_child
    let trees = repo.load_collection_trees(&ws.id).unwrap();
    let move_parent = MoveItem::Folder {
        folder_id: f_parent.id.clone(),
        source_collection_id: col_a.id.clone(),
    };
    assert!(validate_move(
        &trees,
        &move_parent,
        &DropTarget::FolderInside {
            collection_id: col_a.id.clone(),
            folder_id: f_parent.id.clone(),
        }
    )
    .is_err());
    assert!(validate_move(
        &trees,
        &move_parent,
        &DropTarget::FolderInside {
            collection_id: col_a.id.clone(),
            folder_id: f_child.id.clone(),
        }
    )
    .is_err());
    assert!(repo
        .move_folder(&f_parent.id, &col_a.id, Some(&f_parent.id), None)
        .is_err());
    assert!(repo
        .move_folder(&f_parent.id, &col_a.id, Some(&f_child.id), None)
        .is_err());

    // 5. Move f_parent across into Collection B — nested child & req2 must move intact!
    repo.move_folder(&f_parent.id, &col_b.id, None, Some(0))
        .unwrap();

    // 6. Verify transactional rollback on invalid destination collection
    assert!(repo
        .move_request(&req2.id, "nonexistent-col-id", None, None)
        .is_err());
    let still_intact = repo.get_request(&req2.id).unwrap().unwrap();
    assert_eq!(
        still_intact.collection_id.as_deref(),
        Some(col_b.id.as_str())
    );
    assert_eq!(still_intact.folder_id.as_deref(), Some(f_child.id.as_str()));

    drop(repo);
    drop(db);

    // 7. Reopen DB from disk and confirm everything persisted accurately
    let db2 = Database::open_in_dir(dir.path()).unwrap();
    let repo2 = db2.repo();
    let col_b_folders = repo2.list_folders(&col_b.id).unwrap();
    assert_eq!(col_b_folders.len(), 2);
    let moved_parent = col_b_folders.iter().find(|f| f.id == f_parent.id).unwrap();
    let moved_child = col_b_folders.iter().find(|f| f.id == f_child.id).unwrap();
    assert_eq!(moved_parent.parent_folder_id, None);
    assert_eq!(
        moved_child.parent_folder_id.as_deref(),
        Some(f_parent.id.as_str())
    );

    let col_b_root_reqs: Vec<_> = repo2
        .list_requests_in_collection(&col_b.id)
        .unwrap()
        .into_iter()
        .filter(|r| r.folder_id.is_none())
        .collect();
    assert_eq!(col_b_root_reqs[0].id, req3.id);
    assert_eq!(col_b_root_reqs[1].id, req1.id);

    let nested_after = repo2.get_request(&req2.id).unwrap().unwrap();
    assert_eq!(
        nested_after.collection_id.as_deref(),
        Some(col_b.id.as_str())
    );
    assert_eq!(nested_after.folder_id.as_deref(), Some(f_child.id.as_str()));
    assert!(nested_after.is_favorite);
}

#[test]
fn collection_reordering_workspace_move_and_undo() {
    let dir = TempDir::new().unwrap();
    let db = Database::open_in_dir(dir.path()).unwrap();
    let mut app = ruvia::app::AppController::with_database(db).unwrap();
    let ws1 = app.active_workspace_id.clone();

    let ws2 = Workspace::new("Secondary");
    app.db.repo().create_workspace(&ws2).unwrap();

    let mut c1 = Collection::new(&ws1, "Alpha");
    c1.sort_order = 0;
    let mut c2 = Collection::new(&ws1, "Beta");
    c2.sort_order = 1;
    let mut c3 = Collection::new(&ws1, "Gamma");
    c3.sort_order = 2;
    app.db.repo().upsert_collection(&c1).unwrap();
    app.db.repo().upsert_collection(&c2).unwrap();
    app.db.repo().upsert_collection(&c3).unwrap();

    let f1 = Folder::new(&c1.id, None, "Auth");
    app.db.repo().upsert_folder(&f1).unwrap();
    let mut r1 = ApiRequest::new("Login", HttpMethod::Post, "https://auth.test");
    r1.collection_id = Some(c1.id.clone());
    r1.folder_id = Some(f1.id.clone());
    app.db.repo().upsert_request(&r1).unwrap();
    app.reload_workspace_data();

    // Reject nesting a collection inside another collection or folder!
    assert!(validate_move(
        &app.collections,
        &MoveItem::Collection {
            collection_id: c1.id.clone()
        },
        &DropTarget::CollectionRoot {
            collection_id: c2.id.clone()
        }
    )
    .is_err());
    assert!(validate_move(
        &app.collections,
        &MoveItem::Collection {
            collection_id: c2.id.clone()
        },
        &DropTarget::FolderInside {
            collection_id: c1.id.clone(),
            folder_id: f1.id.clone()
        }
    )
    .is_err());

    // Reorder Gamma before Alpha
    assert!(app.perform_move(
        MoveItem::Collection {
            collection_id: c3.id.clone()
        },
        DropTarget::BeforeCollection {
            target_collection_id: c1.id.clone()
        }
    ));
    let names: Vec<_> = app
        .collections
        .iter()
        .map(|c| c.collection.name.as_str())
        .collect();
    assert_eq!(names, vec!["Gamma", "Alpha", "Beta"]);

    // Undo restores exact previous collection order (Alpha, Beta, Gamma)
    assert!(app.perform_undo());
    let names_after_undo: Vec<_> = app
        .collections
        .iter()
        .map(|c| c.collection.name.as_str())
        .collect();
    assert_eq!(names_after_undo, vec!["Alpha", "Beta", "Gamma"]);

    // Move request across collections and undo back into Auth folder
    assert!(app.perform_move(
        MoveItem::Request {
            request_id: r1.id.clone(),
            source_collection_id: c1.id.clone(),
        },
        DropTarget::CollectionRoot {
            collection_id: c2.id.clone()
        }
    ));
    let moved_r = app.db.repo().get_request(&r1.id).unwrap().unwrap();
    assert_eq!(moved_r.collection_id.as_deref(), Some(c2.id.as_str()));
    assert_eq!(moved_r.folder_id, None);
    assert!(app.perform_undo());
    let restored_r = app.db.repo().get_request(&r1.id).unwrap().unwrap();
    assert_eq!(restored_r.collection_id.as_deref(), Some(c1.id.as_str()));
    assert_eq!(restored_r.folder_id.as_deref(), Some(f1.id.as_str()));

    // Move collection Alpha to Secondary workspace and verify contents move intact
    assert!(app.move_collection_to_workspace(&c1.id, &ws2.id));
    assert_eq!(app.collections.len(), 2);
    let ws2_trees = app.db.repo().load_collection_trees(&ws2.id).unwrap();
    assert_eq!(ws2_trees.len(), 1);
    assert_eq!(ws2_trees[0].folders.len(), 1);
    assert_eq!(ws2_trees[0].requests.len(), 1);

    // Undo restores Alpha back into ws1 at index 0
    assert!(app.perform_undo());
    let names_restored: Vec<_> = app
        .collections
        .iter()
        .map(|c| c.collection.name.as_str())
        .collect();
    assert_eq!(names_restored, vec!["Alpha", "Beta", "Gamma"]);
}
