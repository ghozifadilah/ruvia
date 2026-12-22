#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use ruvia::config::{APP_ID, APP_NAME};
use ruvia::ui::branding::load_window_icon;
use ruvia::ui::RuviaApp;

fn main() -> eframe::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .without_time()
        .init();

    let mut viewport = egui::ViewportBuilder::default()
        .with_app_id(APP_ID)
        .with_title(APP_NAME)
        .with_inner_size([1360.0, 860.0])
        .with_min_inner_size([920.0, 580.0]);

    if let Some(icon) = load_window_icon() {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        APP_NAME,
        options,
        Box::new(|cc| {
            let app = RuviaApp::new(cc)
                .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { e.into() })?;
            Ok(Box::new(app))
        }),
    )
}
