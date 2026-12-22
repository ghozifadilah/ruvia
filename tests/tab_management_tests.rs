use ruvia::app::state::{BodyKind, RequestTab};
use ruvia::app::AppController;
use ruvia::core::collection::Collection;
use ruvia::core::request::{ApiRequest, HttpMethod, KeyValuePair, MultipartField, RequestBody};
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

#[test]
fn body_type_switching_preserves_drafts_across_all_variants() {
    let mp_fields = vec![
        MultipartField::text("bluetooth_address", "AF:20:1B:F9:2B:C8"),
        MultipartField::file("avatar", "/tmp/avatar.png"),
    ];
    let mut req = ApiRequest::new(
        "Store v2",
        HttpMethod::Post,
        "https://app.jeteconnect.id/api/jete_smart/store_v2",
    );
    req.body = RequestBody::Multipart(mp_fields.clone());

    let mut tab = RequestTab::new(req);
    assert!(!tab.is_dirty());
    assert!(tab.body_drafts.has_content(BodyKind::Multipart));
    assert!(!tab.body_drafts.has_content(BodyKind::FormUrlEncoded));

    // Switch through Form -> HTML -> JSON -> XML -> Text -> Binary -> None while editing each.
    let form_fields = vec![KeyValuePair::new("device_id", "KW360")];
    tab.body_drafts
        .switch_body(&mut tab.request.body, BodyKind::FormUrlEncoded);
    assert_eq!(tab.request.body, RequestBody::FormUrlEncoded(Vec::new()));
    tab.request.body = RequestBody::FormUrlEncoded(form_fields.clone());

    tab.body_drafts
        .switch_body(&mut tab.request.body, BodyKind::Html);
    tab.request.body = RequestBody::Html("<h1>Hello</h1>".to_string());

    tab.body_drafts
        .switch_body(&mut tab.request.body, BodyKind::Json);
    tab.request.body = RequestBody::Json("{\"ok\":true}".to_string());

    tab.body_drafts
        .switch_body(&mut tab.request.body, BodyKind::Xml);
    tab.request.body = RequestBody::Xml("<root/>".to_string());

    tab.body_drafts
        .switch_body(&mut tab.request.body, BodyKind::Text);
    tab.request.body = RequestBody::Text("plain text".to_string());

    tab.body_drafts
        .switch_body(&mut tab.request.body, BodyKind::BinaryFile);
    tab.request.body = RequestBody::BinaryFile {
        path: "C:\\data\\payload.bin".to_string(),
        content_type: Some("application/octet-stream".to_string()),
    };

    tab.body_drafts
        .switch_body(&mut tab.request.body, BodyKind::None);
    assert_eq!(tab.request.body, RequestBody::None);

    // Every single variant must still report preserved content.
    for kind in [
        BodyKind::Multipart,
        BodyKind::FormUrlEncoded,
        BodyKind::Html,
        BodyKind::Json,
        BodyKind::Xml,
        BodyKind::Text,
        BodyKind::BinaryFile,
    ] {
        assert!(
            tab.body_drafts.has_content(kind),
            "expected preserved draft for {kind:?}"
        );
    }

    // Returning to each variant restores the exact original payload (including field IDs).
    tab.body_drafts
        .switch_body(&mut tab.request.body, BodyKind::FormUrlEncoded);
    assert_eq!(tab.request.body, RequestBody::FormUrlEncoded(form_fields));

    tab.body_drafts
        .switch_body(&mut tab.request.body, BodyKind::Html);
    assert_eq!(
        tab.request.body,
        RequestBody::Html("<h1>Hello</h1>".to_string())
    );

    tab.body_drafts
        .switch_body(&mut tab.request.body, BodyKind::Json);
    assert_eq!(
        tab.request.body,
        RequestBody::Json("{\"ok\":true}".to_string())
    );

    tab.body_drafts
        .switch_body(&mut tab.request.body, BodyKind::Xml);
    assert_eq!(tab.request.body, RequestBody::Xml("<root/>".to_string()));

    tab.body_drafts
        .switch_body(&mut tab.request.body, BodyKind::Text);
    assert_eq!(
        tab.request.body,
        RequestBody::Text("plain text".to_string())
    );

    tab.body_drafts
        .switch_body(&mut tab.request.body, BodyKind::BinaryFile);
    assert_eq!(
        tab.request.body,
        RequestBody::BinaryFile {
            path: "C:\\data\\payload.bin".to_string(),
            content_type: Some("application/octet-stream".to_string()),
        }
    );

    // Returning to saved Multipart clears dirty flag cleanly.
    tab.body_drafts
        .switch_body(&mut tab.request.body, BodyKind::Multipart);
    assert_eq!(tab.request.body, RequestBody::Multipart(mp_fields));
    assert!(!tab.is_dirty());
}
