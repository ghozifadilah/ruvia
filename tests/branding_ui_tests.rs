use std::path::Path;

use ruvia::config::APP_NAME;
use ruvia::core::collection::{Collection, Workspace};
use ruvia::core::request::{ApiRequest, HttpMethod};
use ruvia::storage::Database;
use ruvia::ui::branding::{load_window_icon, EMBLEM_PNG, LOGO_PNG};
use ruvia::ui::theme::{contrast_ratio, RowVisualState, ThemePalette};
use tempfile::TempDir;

#[test]
fn branding_identity_and_assets_load_cleanly() {
    assert_eq!(APP_NAME, "Ruvia");
    assert!(!EMBLEM_PNG.is_empty());
    assert!(!LOGO_PNG.is_empty());
    assert!(Path::new("assets/ruvia.ico").exists());

    let icon = load_window_icon().expect("Ruvia window icon must decode cleanly");
    assert_eq!(icon.width, 64);
    assert_eq!(icon.height, 64);
    assert_eq!(icon.rgba.len(), 64 * 64 * 4);
    // Corner pixel preserves transparent alpha from the emblem artwork
    assert_eq!(icon.rgba[3], 0);
}

#[test]
fn legacy_rustapi_studio_database_remains_accessible() {
    let dir = TempDir::new().unwrap();
    let legacy_db = dir.path().join("rustapi_studio.db");

    // Create a DB using the legacy filename (drop connection before renaming on Windows).
    let created_path = {
        let db = Database::open_in_dir(dir.path()).unwrap();
        db.db_path().unwrap().to_path_buf()
    };
    std::fs::rename(&created_path, &legacy_db).unwrap();
    let db = Database::open_in_dir(dir.path()).unwrap();
    assert_eq!(db.db_path(), Some(legacy_db.as_path()));
    let ws = Workspace::new("Legacy WS");
    db.repo().create_workspace(&ws).unwrap();
    let col = Collection::new(&ws.id, "Legacy Col");
    db.repo().upsert_collection(&col).unwrap();
    let mut req = ApiRequest::new("Legacy Ping", HttpMethod::Get, "https://ping.test");
    req.collection_id = Some(col.id.clone());
    db.repo().upsert_request(&req).unwrap();
    drop(db);

    // Reopening picks up legacy DB cleanly with zero data loss
    let db2 = Database::open_in_dir(dir.path()).unwrap();
    assert_eq!(db2.db_path(), Some(legacy_db.as_path()));
    let trees = db2.repo().load_collection_trees(&ws.id).unwrap();
    assert_eq!(trees.len(), 1);
    assert_eq!(trees[0].requests[0].name, "Legacy Ping");
}

#[test]
fn dark_and_light_row_states_meet_wcag_contrast_and_distinctness() {
    for palette in [ThemePalette::DARK, ThemePalette::LIGHT] {
        let base_bg = palette.bg_rail;
        let normal = palette.row_style(RowVisualState::Normal);
        let hovered = palette.row_style(RowVisualState::Hovered);
        let selected = palette.row_style(RowVisualState::Selected);
        let sel_hov = palette.row_style(RowVisualState::SelectedHovered);
        let focused = palette.row_style(RowVisualState::Focused);
        let valid = palette.row_style(RowVisualState::ValidDropTarget);
        let invalid = palette.row_style(RowVisualState::InvalidDropTarget);

        // Hover and selected backgrounds must be visually distinct from base rail and each other.
        assert_ne!(hovered.fill, base_bg);
        assert_ne!(selected.fill, base_bg);
        assert_ne!(hovered.fill, selected.fill);
        assert_ne!(sel_hov.fill, selected.fill);

        // WCAG AA (>= 4.5:1) contrast checks on every interactive state & primary buttons.
        for (name, fg, bg) in [
            ("Normal text", normal.text, base_bg),
            ("Normal secondary", normal.secondary_text, base_bg),
            ("Hovered text", hovered.text, hovered.fill),
            ("Hovered secondary", hovered.secondary_text, hovered.fill),
            ("Selected text", selected.text, selected.fill),
            ("Selected secondary", selected.secondary_text, selected.fill),
            ("SelectedHovered text", sel_hov.text, sel_hov.fill),
            ("Focused text", focused.text, focused.fill),
            ("ValidDrop text", valid.text, valid.fill),
            ("InvalidDrop text", invalid.text, invalid.fill),
            ("Primary accent button", palette.accent_fg, palette.accent),
            ("Success button", palette.accent_fg, palette.success),
            ("Danger button", palette.accent_fg, palette.danger),
        ] {
            let ratio = contrast_ratio(fg, bg);
            assert!(
                ratio >= 4.5,
                "{name} contrast too low in {} theme: {ratio:.2}:1",
                if palette.is_dark { "Dark" } else { "Light" }
            );
        }
    }
}
