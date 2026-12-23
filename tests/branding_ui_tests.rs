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
    assert!(EMBLEM_PNG.starts_with(b"\x89PNG"));
    assert!(LOGO_PNG.starts_with(b"\x89PNG"));
    assert!(Path::new("assets/banner.png").exists());
    assert!(Path::new("assets/iconfix.png").exists());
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

#[test]
fn layout_split_and_sidebar_clamping_rules() {
    use ruvia::ui::layout::{clamp_sidebar_width, compute_split_sizes, SPLITTER_SIZE};

    // Sidebar stays freely draggable across normal & maximized windows without exceeding safe bounds.
    assert_eq!(clamp_sidebar_width(1360.0, 270.0), 270.0);
    assert_eq!(clamp_sidebar_width(1360.0, 100.0), 180.0);
    assert_eq!(clamp_sidebar_width(1920.0, 620.0), 620.0);
    assert_eq!(clamp_sidebar_width(1920.0, 1400.0), 864.0);
    assert_eq!(clamp_sidebar_width(1360.0, f32::NAN), 270.0);

    // 50/50 split scales proportionally on 1360px and 1920px windows without crushing either pane.
    let (l1, r1) = compute_split_sizes(1060.0, 0.50, 200.0, SPLITTER_SIZE);
    assert!((l1 - r1).abs() < 0.01);
    assert!((l1 + r1 + SPLITTER_SIZE - 1060.0).abs() < 0.01);

    let (l2, r2) = compute_split_sizes(1620.0, 0.50, 200.0, SPLITTER_SIZE);
    assert!((l2 - r2).abs() < 0.01);
    assert!(l2 > 750.0 && r2 > 750.0);

    // Extreme drag ratios clamp strictly to min_pane on both sides.
    let (min_l, max_r) = compute_split_sizes(1000.0, 0.01, 200.0, SPLITTER_SIZE);
    assert_eq!(min_l, 200.0);
    assert_eq!(max_r, 1000.0 - SPLITTER_SIZE - 200.0);

    let (max_l, min_r) = compute_split_sizes(1000.0, 0.99, 200.0, SPLITTER_SIZE);
    assert_eq!(min_r, 200.0);
    assert_eq!(max_l, 1000.0 - SPLITTER_SIZE - 200.0);

    // NaN ratio safely defaults to 50/50.
    let (nan_l, nan_r) = compute_split_sizes(1000.0, f32::NAN, 200.0, SPLITTER_SIZE);
    assert!((nan_l - nan_r).abs() < 0.01);
}

#[test]
fn whats_new_dialog_triggers_only_after_upgrade_and_persists_dismissal() {
    use ruvia::app::{should_show_whats_new, AppController};
    use ruvia::config::APP_VERSION;

    // Pure predicate checks.
    assert!(!should_show_whats_new(false, None, APP_VERSION));
    assert!(should_show_whats_new(true, None, APP_VERSION));
    assert!(should_show_whats_new(true, Some("0.1.0"), APP_VERSION));
    assert!(!should_show_whats_new(true, Some(APP_VERSION), APP_VERSION));
    assert!(!should_show_whats_new(true, Some("99.0.0"), APP_VERSION));

    // Brand-new DB stays quiet (no popup).
    let fresh_db = Database::open_in_memory().unwrap();
    let fresh_app = AppController::with_database(fresh_db).unwrap();
    assert!(!fresh_app.whats_new_modal_open);
    assert_eq!(
        fresh_app.settings.last_seen_version.as_deref(),
        Some(APP_VERSION)
    );
    drop(fresh_app);

    // Existing DB saved with an older version triggers What's New once, then stays dismissed.
    let dir = TempDir::new().unwrap();
    let db = Database::open_in_dir(dir.path()).unwrap();
    let old_settings = ruvia::settings::AppSettings {
        last_seen_version: Some("0.1.0".to_string()),
        pending_whats_new_notes: Some("Added awesome improvements!".to_string()),
        ..Default::default()
    };
    db.repo().save_settings(&old_settings).unwrap();

    let mut upgraded_app = AppController::with_database(db.clone()).unwrap();
    assert!(upgraded_app.whats_new_modal_open);
    assert_eq!(
        upgraded_app.whats_new_previous_version.as_deref(),
        Some("0.1.0")
    );
    assert_eq!(
        upgraded_app.settings.pending_whats_new_notes.as_deref(),
        Some("Added awesome improvements!")
    );

    upgraded_app.dismiss_whats_new();
    assert!(!upgraded_app.whats_new_modal_open);
    assert!(upgraded_app.settings.pending_whats_new_notes.is_none());
    drop(upgraded_app);

    // Reopening after dismissal does not show the dialog again.
    let reopened = AppController::with_database(db).unwrap();
    assert!(!reopened.whats_new_modal_open);
    assert_eq!(
        reopened.settings.last_seen_version.as_deref(),
        Some(APP_VERSION)
    );
}
