use ruvia::app::AppController;
use ruvia::core::collection::Collection;
use ruvia::core::request::{ApiRequest, HttpMethod};
use ruvia::storage::Database;

fn setup_controller_with_tabs() -> AppController {
    let db = Database::open_in_memory().unwrap();
    let mut app = AppController::with_database(db).unwrap();
    let col = Collection::new(&app.active_workspace_id, "Main");
    app.db.repo().upsert_collection(&col).unwrap();
    app.reload_workspace_data();

    for name in ["A", "B", "C", "D"] {
        let mut req = ApiRequest::new(name, HttpMethod::Get, format!("https://example.com/{name}"));
        req.collection_id = Some(col.id.clone());
        app.db.repo().upsert_request(&req).unwrap();
        app.open_request_in_tab(req);
    }
    app.reload_workspace_data();
    app
}

#[test]
fn tab_bulk_close_actions_and_pin_protection() {
    let mut app = setup_controller_with_tabs();
    assert_eq!(app.tabs.len(), 4);

    // Pin tab A -> stays protected from Close Others / Close All
    app.toggle_tab_pin(0);
    assert!(app.tabs[0].is_pinned);

    // Close tabs to the right of tab B (index 1): closes C and D
    app.request_close_to_right(1);
    assert_eq!(app.tabs.len(), 2);
    assert_eq!(app.tabs[0].request.name, "A");
    assert_eq!(app.tabs[1].request.name, "B");
    // Saved requests remain intact in collection!
    assert_eq!(app.collections[0].requests.len(), 4);

    // Reopen C and D, mark C dirty, verify Close Unmodified closes only B and D (keeps pinned A and dirty C)
    let req_c = app.collections[0]
        .requests
        .iter()
        .find(|r| r.name == "C")
        .unwrap()
        .clone();
    let req_d = app.collections[0]
        .requests
        .iter()
        .find(|r| r.name == "D")
        .unwrap()
        .clone();
    app.open_request_in_tab(req_c);
    app.open_request_in_tab(req_d);
    app.tabs[2].request.url = "https://modified.test".to_string();
    assert!(app.tabs[2].is_dirty());

    app.request_close_unmodified();
    assert_eq!(app.tabs.len(), 2);
    assert_eq!(app.tabs[0].request.name, "A");
    assert_eq!(app.tabs[1].request.name, "C");

    // Close All triggers consolidated unsaved-change confirmation for dirty tab C (skipping pinned A)
    app.request_close_all();
    let pending = app
        .pending_tab_close
        .take()
        .expect("Should prompt for dirty tab C");
    assert_eq!(pending.dirty_titles, vec!["C".to_string()]);

    // Cancel keeps all tabs open
    assert_eq!(app.tabs.len(), 2);

    // Save & Close persists C and leaves pinned A open
    app.execute_close_tab_ids(&pending.tab_ids, true);
    assert_eq!(app.tabs.len(), 1);
    assert_eq!(app.tabs[0].request.name, "A");
    let reloaded_c = app
        .db
        .repo()
        .list_requests_in_collection(&app.collections[0].collection.id)
        .unwrap()
        .into_iter()
        .find(|r| r.name == "C")
        .unwrap();
    assert_eq!(reloaded_c.url, "https://modified.test");
}

#[test]
fn close_left_others_and_neighbor_selection() {
    let mut app = setup_controller_with_tabs();
    // Active tab is D (index 3); close tabs to the left of index 2 (closes A, B)
    app.request_close_to_left(2);
    assert_eq!(app.tabs.len(), 2);
    assert_eq!(app.tabs[0].request.name, "C");
    assert_eq!(app.tabs[1].request.name, "D");

    // Close active tab D (index 1) -> selects left neighbor C (index 0)
    app.request_close_tab(1);
    assert_eq!(app.tabs.len(), 1);
    assert_eq!(app.active_tab_index, 0);
    assert_eq!(app.tabs[0].request.name, "C");

    // Close last tab -> leaves one fresh blank tab
    app.request_close_tab(0);
    assert_eq!(app.tabs.len(), 1);
    assert!(app.tabs[0].request.url.is_empty());
}
