//! Ruvia branding assets embedded directly from `assets/`.

use egui::IconData;

/// Square transparent circular mascot emblem (`assets/iconfix.png`, 1254x1254 RGBA PNG).
pub const EMBLEM_PNG: &[u8] = include_bytes!("../../assets/iconfix.png");

/// Full monochrome Ruvia mascot + wordmark banner (`assets/banner.png`, 1536x1024 RGB PNG).
pub const LOGO_PNG: &[u8] = include_bytes!("../../assets/banner.png");

pub const EMBLEM_URI: &str = "bytes://ruvia_emblem.png";
pub const LOGO_URI: &str = "bytes://ruvia_logo.png";

/// Register embedded Ruvia image assets with the egui image loader context.
pub fn register_assets(ctx: &egui::Context) {
    ctx.include_bytes(EMBLEM_URI, EMBLEM_PNG);
    ctx.include_bytes(LOGO_URI, LOGO_PNG);
}

/// Decode and resize the Ruvia emblem into an RGBA window/taskbar icon (64x64) preserving transparency.
pub fn load_window_icon() -> Option<IconData> {
    let img = image::load_from_memory(EMBLEM_PNG).ok()?;
    let resized = img.resize_exact(64, 64, image::imageops::FilterType::Lanczos3);
    let rgba = resized.to_rgba8();
    let (width, height) = rgba.dimensions();
    Some(IconData {
        rgba: rgba.into_raw(),
        width,
        height,
    })
}
