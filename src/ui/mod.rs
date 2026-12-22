pub mod branding;
pub mod icons;
pub mod layout;
pub mod screens;
pub mod syntax;
pub mod theme;

use eframe::egui;

use crate::app::AppController;

pub struct RuviaApp {
    controller: AppController,
}

impl RuviaApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Result<Self, String> {
        egui_extras::install_image_loaders(&cc.egui_ctx);
        branding::register_assets(&cc.egui_ctx);
        let controller = AppController::initialize()?;
        crate::network::updater::cleanup_stale_update_backups();
        let palette = theme::ThemePalette::resolve(controller.settings.theme, &cc.egui_ctx);
        palette.apply(&cc.egui_ctx);
        Ok(Self { controller })
    }
}

impl eframe::App for RuviaApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        layout::render_app(ctx, &mut self.controller);
    }
}
