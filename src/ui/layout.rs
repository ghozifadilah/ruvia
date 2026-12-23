use egui::{vec2, Align, Color32, CornerRadius, Layout, RichText, Stroke};

use crate::app::state::{CreateDialog, PaletteMode, ToastKind};
use crate::app::AppController;
use crate::config::APP_NAME;
use crate::settings::{SplitOrientation, ThemeMode};
use crate::ui::branding;
use crate::ui::icons::{self, Icon};
use crate::ui::screens::{
    flow_wizards, flow_workspace, import_export_modal, modals, request_editor, response_panel,
    sidebar,
};
use crate::ui::theme::ThemePalette;

/// Render the complete Ruvia desktop shell.
pub fn render_app(ctx: &egui::Context, app: &mut AppController) {
    app.poll_events();

    let palette = ThemePalette::resolve(app.settings.theme, ctx);
    palette.apply(ctx);

    handle_keyboard_shortcuts(ctx, app);

    // Top Header Bar
    egui::TopBottomPanel::top("top_header")
        .exact_height(46.0)
        .frame(
            egui::Frame::NONE
                .fill(palette.bg_rail)
                .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                .inner_margin(egui::Margin::symmetric(12, 6)),
        )
        .show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                // Ruvia brand emblem + clickable name (opens About Ruvia)
                let brand_resp = ui
                    .horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 7.0;
                        ui.add(
                            egui::Image::from_uri(branding::EMBLEM_URI)
                                .fit_to_exact_size(vec2(24.0, 24.0))
                                .corner_radius(CornerRadius::same(12)),
                        );
                        ui.label(
                            RichText::new(APP_NAME)
                                .size(14.0)
                                .strong()
                                .color(palette.text_primary),
                        )
                    })
                    .response;
                let brand_click = ui
                    .interact(
                        brand_resp.rect,
                        ui.id().with("header_brand_click"),
                        egui::Sense::click(),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if brand_click.on_hover_text("About Ruvia").clicked() {
                    app.about_modal_open = true;
                }
                ui.add_space(6.0);
                ui.separator();
                ui.add_space(4.0);

                // Workspace selector
                let ws_name = app
                    .active_workspace()
                    .map(|w| w.name.clone())
                    .unwrap_or_else(|| "Workspace".to_string());
                let mut switch_ws = None;
                let mut create_ws = false;
                egui::ComboBox::from_id_salt("header_ws_select")
                    .selected_text(RichText::new(ws_name).size(12.0))
                    .width(150.0)
                    .show_ui(ui, |ui| {
                        for w in &app.workspaces {
                            if ui
                                .selectable_label(w.id == app.active_workspace_id, &w.name)
                                .clicked()
                            {
                                switch_ws = Some(w.id.clone());
                            }
                        }
                        ui.separator();
                        if ui.button("+ New Workspace...").clicked() {
                            create_ws = true;
                        }
                    });
                if let Some(id) = switch_ws {
                    app.switch_workspace(id);
                }
                if create_ws {
                    app.create_dialog = Some(CreateDialog::Workspace {
                        name: String::new(),
                    });
                }

                // Environment selector
                let env_label = app
                    .active_environment()
                    .map(|e| e.name.as_str())
                    .unwrap_or("No Environment");
                let mut next_env: Option<Option<String>> = None;
                egui::ComboBox::from_id_salt("header_env_select")
                    .selected_text(RichText::new(env_label).size(12.0))
                    .width(140.0)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(app.active_environment_id.is_none(), "No Environment")
                            .clicked()
                        {
                            next_env = Some(None);
                        }
                        for e in &app.environments {
                            let active =
                                app.active_environment_id.as_deref() == Some(e.id.as_str());
                            if ui.selectable_label(active, &e.name).clicked() {
                                next_env = Some(Some(e.id.clone()));
                            }
                        }
                        ui.separator();
                        if ui.button("Manage Environments...").clicked() {
                            app.env_modal.open = true;
                        }
                    });
                if let Some(val) = next_env {
                    app.active_environment_id = val;
                    app.persist_settings();
                }

                // Right-aligned global actions
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;

                    if icons::button(
                        ui,
                        Icon::Settings,
                        28.0,
                        palette.text_secondary,
                        palette.bg_hover,
                        "Settings (Ctrl+,)",
                    )
                    .clicked()
                    {
                        app.settings_modal.open = true;
                    }

                    // One-click Dark / Light theme switch
                    let theme_icon = if palette.is_dark {
                        Icon::Sun
                    } else {
                        Icon::Moon
                    };
                    let theme_tip = if palette.is_dark {
                        "Switch to Light theme"
                    } else {
                        "Switch to Dark theme"
                    };
                    if icons::button(
                        ui,
                        theme_icon,
                        28.0,
                        palette.text_primary,
                        palette.bg_hover,
                        theme_tip,
                    )
                    .clicked()
                    {
                        app.toggle_theme();
                    }

                    // Split orientation toggle
                    let split_icon = match app.settings.split_orientation {
                        SplitOrientation::Horizontal => Icon::SplitH,
                        SplitOrientation::Vertical => Icon::SplitV,
                    };
                    if icons::button(
                        ui,
                        split_icon,
                        28.0,
                        palette.text_secondary,
                        palette.bg_hover,
                        "Toggle editor/response layout",
                    )
                    .clicked()
                    {
                        app.settings.split_orientation = match app.settings.split_orientation {
                            SplitOrientation::Horizontal => SplitOrientation::Vertical,
                            SplitOrientation::Vertical => SplitOrientation::Horizontal,
                        };
                        app.persist_settings();
                    }

                    // Export button
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Export")
                                    .size(12.0)
                                    .color(palette.text_primary),
                            )
                            .fill(palette.bg_surface)
                            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                            .corner_radius(CornerRadius::same(6)),
                        )
                        .clicked()
                    {
                        app.open_export_modal_for_workspace();
                    }

                    // Prominent Import button (supports .har, Postman, OpenAPI, cURL, Backup)
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Import")
                                    .size(12.0)
                                    .strong()
                                    .color(palette.accent),
                            )
                            .fill(palette.accent_soft)
                            .stroke(Stroke::new(1.0_f32, palette.accent.linear_multiply(0.35)))
                            .corner_radius(CornerRadius::same(6)),
                        )
                        .on_hover_text("Import .har, Postman, OpenAPI, cURL, or Backup")
                        .clicked()
                    {
                        app.open_import_modal();
                    }

                    // Command palette trigger
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Search  Ctrl+K")
                                    .size(11.5)
                                    .color(palette.text_muted),
                            )
                            .fill(palette.bg_surface)
                            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                            .corner_radius(CornerRadius::same(6)),
                        )
                        .clicked()
                    {
                        app.open_palette(PaletteMode::Commands);
                    }
                });
            });
        });

    // Bottom Status Bar
    egui::TopBottomPanel::bottom("status_bar")
        .exact_height(26.0)
        .frame(
            egui::Frame::NONE
                .fill(palette.bg_rail)
                .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                .inner_margin(egui::Margin::symmetric(12, 3)),
        )
        .show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                let status_dot = if app.active_tab().is_some_and(|t| t.is_loading) {
                    palette.accent
                } else {
                    palette.success
                };
                let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 3.0, status_dot);
                ui.label(
                    RichText::new(&app.last_status_message)
                        .size(11.0)
                        .color(palette.text_secondary),
                );

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let theme_str = match app.settings.theme {
                        ThemeMode::Dark => "Dark",
                        ThemeMode::Light => "Light",
                        ThemeMode::System => "System",
                    };
                    ui.label(
                        RichText::new(theme_str)
                            .size(11.0)
                            .color(palette.text_muted),
                    );
                    ui.separator();
                    if app.settings.proxy.enabled {
                        ui.label(RichText::new("Proxy ON").size(11.0).color(palette.warning));
                        ui.separator();
                    }
                    if !app.settings.verify_tls {
                        ui.label(RichText::new("TLS Off").size(11.0).color(palette.warning));
                        ui.separator();
                    }
                    let env_name = app
                        .active_environment()
                        .map(|e| e.name.as_str())
                        .unwrap_or("No Env");
                    ui.label(
                        RichText::new(format!("Env: {env_name}"))
                            .size(11.0)
                            .color(palette.text_secondary),
                    );
                });
            });
        });

    // Central Workspace with strictly clipped, freely draggable Left Sidebar + Request/Response splitters.
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE.fill(palette.bg_canvas))
        .show(ctx, |ui| {
            let full_rect = ui.available_rect_before_wrap();
            let mut persist_layout = false;

            // Clamp left sidebar width so it can be freely dragged narrow or wide without breaking layout.
            let sidebar_w = clamp_sidebar_width(full_rect.width(), app.settings.sidebar_width);
            app.settings.sidebar_width = sidebar_w;

            let sidebar_rect =
                egui::Rect::from_min_size(full_rect.min, vec2(sidebar_w, full_rect.height()));
            let sidebar_handle_rect = egui::Rect::from_min_size(
                egui::pos2(sidebar_rect.right(), full_rect.top()),
                vec2(SPLITTER_SIZE, full_rect.height()),
            );
            let workspace_rect = egui::Rect::from_min_max(
                egui::pos2(sidebar_handle_rect.right(), full_rect.top()),
                full_rect.max,
            );

            // Render Left Sidebar inside an explicitly bounded & clipped child UI.
            ui.painter()
                .rect_filled(sidebar_rect, CornerRadius::ZERO, palette.bg_rail);
            let sidebar_inner = sidebar_rect.shrink(10.0);
            if sidebar_inner.width() > 20.0 && sidebar_inner.height() > 20.0 {
                let mut sidebar_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("left_sidebar_pane")
                        .max_rect(sidebar_inner)
                        .layout(Layout::top_down(Align::Min)),
                );
                sidebar_ui.set_clip_rect(sidebar_rect);
                sidebar::render_sidebar(&mut sidebar_ui, app, palette);
            }

            // Draggable Left Sidebar splitter handle.
            let sb_resp = ui
                .interact(
                    sidebar_handle_rect,
                    ui.id().with("left_sidebar_splitter"),
                    egui::Sense::click_and_drag(),
                )
                .on_hover_cursor(egui::CursorIcon::ResizeHorizontal)
                .on_hover_text("Drag to resize sidebar (double-click to reset)");
            if sb_resp.dragged() {
                if let Some(pos) = sb_resp.interact_pointer_pos() {
                    let desired = pos.x - full_rect.left() - SPLITTER_SIZE * 0.5;
                    app.settings.sidebar_width = clamp_sidebar_width(full_rect.width(), desired);
                }
            }
            if sb_resp.double_clicked() {
                app.settings.sidebar_width = 270.0;
                persist_layout = true;
            }
            if sb_resp.drag_stopped() {
                persist_layout = true;
            }
            paint_splitter(
                ui,
                sidebar_handle_rect,
                true,
                sb_resp.hovered() || sb_resp.dragged(),
                palette,
            );

            // Render Main Workspace (Flows Workspace OR Request/Response Tab Bar + Split Panes).
            let ws_inner = workspace_rect.shrink(10.0);
            if ws_inner.width() > 40.0 && ws_inner.height() > 40.0 {
                let mut ws_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("workspace_pane")
                        .max_rect(ws_inner)
                        .layout(Layout::top_down(Align::Min)),
                );
                ws_ui.set_clip_rect(workspace_rect);

                if app.sidebar_section == crate::app::state::SidebarSection::Flows {
                    flow_workspace::render_flow_workspace(&mut ws_ui, ctx, app, palette);
                } else {
                    render_tab_bar(&mut ws_ui, app, palette);
                    ws_ui.add_space(6.0);

                    let split_rect = ws_ui.available_rect_before_wrap();
                    match app.settings.split_orientation {
                        SplitOrientation::Horizontal => {
                            let (left_w, _right_w) = compute_split_sizes(
                                split_rect.width(),
                                app.settings.split_ratio,
                                200.0,
                                SPLITTER_SIZE,
                            );
                            let left_rect = egui::Rect::from_min_size(
                                split_rect.min,
                                vec2(left_w, split_rect.height()),
                            );
                            let handle_rect = egui::Rect::from_min_size(
                                egui::pos2(left_rect.right(), split_rect.top()),
                                vec2(SPLITTER_SIZE, split_rect.height()),
                            );
                            let right_rect = egui::Rect::from_min_max(
                                egui::pos2(handle_rect.right(), split_rect.top()),
                                split_rect.max,
                            );

                            let left_inner = egui::Rect::from_min_max(
                                left_rect.min,
                                egui::pos2(
                                    (left_rect.right() - 6.0).max(left_rect.left()),
                                    left_rect.bottom(),
                                ),
                            );
                            let mut left_ui = ws_ui.new_child(
                                egui::UiBuilder::new()
                                    .id_salt("req_split_pane")
                                    .max_rect(left_inner)
                                    .layout(Layout::top_down(Align::Min)),
                            );
                            left_ui.set_clip_rect(left_rect);
                            request_editor::render_request_editor(&mut left_ui, app, palette);

                            let h_resp = ws_ui
                                .interact(
                                    handle_rect,
                                    ws_ui.id().with("req_resp_h_splitter"),
                                    egui::Sense::click_and_drag(),
                                )
                                .on_hover_cursor(egui::CursorIcon::ResizeHorizontal)
                                .on_hover_text(
                                    "Drag to resize panels (double-click to reset 50/50)",
                                );
                            if h_resp.dragged() {
                                if let Some(pos) = h_resp.interact_pointer_pos() {
                                    let usable = (split_rect.width() - SPLITTER_SIZE).max(1.0);
                                    let raw_left = pos.x - split_rect.left() - SPLITTER_SIZE * 0.5;
                                    let (clamped_left, _) = compute_split_sizes(
                                        split_rect.width(),
                                        raw_left / usable,
                                        200.0,
                                        SPLITTER_SIZE,
                                    );
                                    app.settings.split_ratio =
                                        (clamped_left / usable).clamp(0.10, 0.90);
                                }
                            }
                            if h_resp.double_clicked() {
                                app.settings.split_ratio = 0.50;
                                persist_layout = true;
                            }
                            if h_resp.drag_stopped() {
                                persist_layout = true;
                            }
                            paint_splitter(
                                &ws_ui,
                                handle_rect,
                                true,
                                h_resp.hovered() || h_resp.dragged(),
                                palette,
                            );

                            let right_inner = egui::Rect::from_min_max(
                                egui::pos2(
                                    (right_rect.left() + 6.0).min(right_rect.right()),
                                    right_rect.top(),
                                ),
                                right_rect.max,
                            );
                            let mut right_ui = ws_ui.new_child(
                                egui::UiBuilder::new()
                                    .id_salt("resp_split_pane")
                                    .max_rect(right_inner)
                                    .layout(Layout::top_down(Align::Min)),
                            );
                            right_ui.set_clip_rect(right_rect);
                            response_panel::render_response_panel(&mut right_ui, app, palette);
                        }
                        SplitOrientation::Vertical => {
                            let (top_h, _bottom_h) = compute_split_sizes(
                                split_rect.height(),
                                app.settings.split_ratio,
                                140.0,
                                SPLITTER_SIZE,
                            );
                            let top_rect = egui::Rect::from_min_size(
                                split_rect.min,
                                vec2(split_rect.width(), top_h),
                            );
                            let handle_rect = egui::Rect::from_min_size(
                                egui::pos2(split_rect.left(), top_rect.bottom()),
                                vec2(split_rect.width(), SPLITTER_SIZE),
                            );
                            let bottom_rect = egui::Rect::from_min_max(
                                egui::pos2(split_rect.left(), handle_rect.bottom()),
                                split_rect.max,
                            );

                            let top_inner = egui::Rect::from_min_max(
                                top_rect.min,
                                egui::pos2(
                                    top_rect.right(),
                                    (top_rect.bottom() - 4.0).max(top_rect.top()),
                                ),
                            );
                            let mut top_ui = ws_ui.new_child(
                                egui::UiBuilder::new()
                                    .id_salt("req_split_top_pane")
                                    .max_rect(top_inner)
                                    .layout(Layout::top_down(Align::Min)),
                            );
                            top_ui.set_clip_rect(top_rect);
                            request_editor::render_request_editor(&mut top_ui, app, palette);

                            let v_resp = ws_ui
                                .interact(
                                    handle_rect,
                                    ws_ui.id().with("req_resp_v_splitter"),
                                    egui::Sense::click_and_drag(),
                                )
                                .on_hover_cursor(egui::CursorIcon::ResizeVertical)
                                .on_hover_text("Drag to resize panels (double-click to reset)");
                            if v_resp.dragged() {
                                if let Some(pos) = v_resp.interact_pointer_pos() {
                                    let usable = (split_rect.height() - SPLITTER_SIZE).max(1.0);
                                    let raw_top = pos.y - split_rect.top() - SPLITTER_SIZE * 0.5;
                                    let (clamped_top, _) = compute_split_sizes(
                                        split_rect.height(),
                                        raw_top / usable,
                                        140.0,
                                        SPLITTER_SIZE,
                                    );
                                    app.settings.split_ratio =
                                        (clamped_top / usable).clamp(0.10, 0.90);
                                }
                            }
                            if v_resp.double_clicked() {
                                app.settings.split_ratio = 0.48;
                                persist_layout = true;
                            }
                            if v_resp.drag_stopped() {
                                persist_layout = true;
                            }
                            paint_splitter(
                                &ws_ui,
                                handle_rect,
                                false,
                                v_resp.hovered() || v_resp.dragged(),
                                palette,
                            );

                            let bottom_inner = egui::Rect::from_min_max(
                                egui::pos2(
                                    bottom_rect.left(),
                                    (bottom_rect.top() + 4.0).min(bottom_rect.bottom()),
                                ),
                                bottom_rect.max,
                            );
                            let mut bottom_ui = ws_ui.new_child(
                                egui::UiBuilder::new()
                                    .id_salt("resp_split_bottom_pane")
                                    .max_rect(bottom_inner)
                                    .layout(Layout::top_down(Align::Min)),
                            );
                            bottom_ui.set_clip_rect(bottom_rect);
                            response_panel::render_response_panel(&mut bottom_ui, app, palette);
                        }
                    }
                }
            }

            if persist_layout {
                app.persist_settings();
            }
        });

    // Modals & Overlays
    import_export_modal::render_import_modal(ctx, app, palette);
    import_export_modal::render_export_modal(ctx, app, palette);
    modals::render_environment_modal(ctx, app, palette);
    modals::render_settings_modal(ctx, app, palette);
    modals::render_command_palette(ctx, app, palette);
    modals::render_runner_modal(ctx, app, palette);
    modals::render_snippet_modal(ctx, app, palette);
    modals::render_about_modal(ctx, app, palette);
    modals::render_whats_new_modal(ctx, app, palette);
    modals::render_move_dialog(ctx, app, palette);
    modals::render_move_collection_dialog(ctx, app, palette);
    modals::render_unsaved_close_dialog(ctx, app, palette);
    modals::render_small_dialogs(ctx, app, palette);
    flow_workspace::render_flow_run_confirmation_modal(ctx, app, palette);
    flow_wizards::render_flow_export_wizard(ctx, app, palette);
    flow_wizards::render_flow_import_wizard(ctx, app, palette);

    // Non-blocking toast notifications in bottom-right corner
    render_toasts(ctx, app, palette);
}

enum TabBarAction {
    Select(usize),
    Close(usize),
    CloseOthers(usize),
    CloseRight(usize),
    CloseLeft(usize),
    CloseSaved,
    CloseUnmodified,
    CloseAllButPinned,
    CloseAll,
    TogglePin(usize),
    Duplicate(usize),
    NewTab,
}

fn render_tab_bar(ui: &mut egui::Ui, app: &mut AppController, palette: ThemePalette) {
    let mut action: Option<TabBarAction> = None;
    let tab_count = app.tabs.len();
    let pointer_pos = ui.input(|i| i.pointer.hover_pos());
    let scroll_to_active = app.scroll_active_tab;
    let mut did_scroll = false;

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let overflow_reserve = 56.0;
        let scroll_max_w = (ui.available_width() - overflow_reserve).max(120.0);

        ui.allocate_ui_with_layout(
            vec2(scroll_max_w, 28.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                egui::ScrollArea::horizontal()
                    .id_salt("request_tabs_scroll")
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for (idx, tab) in app.tabs.iter().enumerate() {
                                let active = idx == app.active_tab_index;
                                let has_right = idx + 1 < tab_count;
                                let has_left = idx > 0;
                                let has_others = tab_count > 1;
                                let is_dirty = tab.is_dirty();
                                let is_pinned = tab.is_pinned;

                                let fill = if active {
                                    palette.bg_surface
                                } else {
                                    Color32::TRANSPARENT
                                };
                                let stroke = if active {
                                    Stroke::new(1.0_f32, palette.border_strong)
                                } else {
                                    Stroke::new(
                                        1.0_f32,
                                        palette.border_subtle.linear_multiply(0.55),
                                    )
                                };
                                let (close_rect, tab_rect) = ui
                                    .push_id(&tab.tab_id, |ui| {
                                        let bg_slot = ui.painter().add(egui::Shape::Noop);
                                        let tab_inner = egui::Frame::NONE
                                            .inner_margin(egui::Margin::symmetric(8, 4))
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 5.0;
                                                    if is_pinned {
                                                        icons::inline(
                                                            ui,
                                                            Icon::PinFilled,
                                                            11.0,
                                                            palette.accent,
                                                        );
                                                    }
                                                    sidebar::method_text(
                                                        ui,
                                                        &tab.request.method,
                                                        palette,
                                                    );
                                                    let title = tab.display_title();
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(title).size(12.0).color(
                                                                if active {
                                                                    palette.text_primary
                                                                } else {
                                                                    palette.text_secondary
                                                                },
                                                            ),
                                                        )
                                                        .selectable(false),
                                                    );
                                                    if is_dirty {
                                                        let (dot_r, _) = ui.allocate_exact_size(
                                                            vec2(8.0, 12.0),
                                                            egui::Sense::hover(),
                                                        );
                                                        ui.painter().circle_filled(
                                                            dot_r.center(),
                                                            3.0,
                                                            palette.warning,
                                                        );
                                                    }

                                                    // Reserve close button rect to prevent layout jump on hover.
                                                    let (close_rect, _) = ui.allocate_exact_size(
                                                        vec2(16.0, 16.0),
                                                        egui::Sense::hover(),
                                                    );
                                                    close_rect
                                                })
                                                .inner
                                            });

                                        let tab_rect = tab_inner.response.rect;
                                        if scroll_to_active && active {
                                            ui.scroll_to_rect(tab_rect, None);
                                            did_scroll = true;
                                        }
                                        let tab_hovered =
                                            pointer_pos.is_some_and(|p| tab_rect.contains(p));
                                        let actual_fill = if active {
                                            fill
                                        } else if tab_hovered {
                                            palette.bg_hover
                                        } else {
                                            fill
                                        };
                                        let rect_shape = egui::epaint::RectShape::new(
                                            tab_rect,
                                            CornerRadius::same(6),
                                            actual_fill,
                                            stroke,
                                            egui::StrokeKind::Inside,
                                        );
                                        ui.painter().set(bg_slot, egui::Shape::Rect(rect_shape));
                                        if active {
                                            // Crisp monochrome top accent line on active tab.
                                            let bar = egui::Rect::from_min_max(
                                                egui::pos2(tab_rect.left() + 6.0, tab_rect.top()),
                                                egui::pos2(
                                                    tab_rect.right() - 6.0,
                                                    tab_rect.top() + 2.0,
                                                ),
                                            );
                                            ui.painter().rect_filled(
                                                bar,
                                                CornerRadius::same(1),
                                                palette.accent,
                                            );
                                        }
                                        (tab_inner.inner, tab_rect)
                                    })
                                    .inner;

                                let tab_hovered = pointer_pos.is_some_and(|p| tab_rect.contains(p));
                                let tab_resp = ui
                                    .interact(
                                        tab_rect,
                                        ui.id().with(("tab_body", &tab.tab_id)),
                                        egui::Sense::click(),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);

                                // Register close button AFTER tab_resp so it always sits on top in egui hit-testing.
                                let mut close_clicked = false;
                                if active || tab_hovered {
                                    let close_resp = ui
                                        .interact(
                                            close_rect,
                                            ui.id().with(("tab_close", &tab.tab_id)),
                                            egui::Sense::click(),
                                        )
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .on_hover_text("Close tab (Ctrl+W)");
                                    if close_resp.hovered() {
                                        ui.painter().rect_filled(
                                            close_rect,
                                            CornerRadius::same(4),
                                            palette.danger_soft,
                                        );
                                    }
                                    icons::paint(
                                        ui.painter(),
                                        close_rect.shrink(3.5),
                                        Icon::Close,
                                        if close_resp.hovered() {
                                            palette.danger
                                        } else {
                                            palette.text_muted
                                        },
                                    );
                                    if close_resp.clicked() {
                                        close_clicked = true;
                                    }
                                }

                                if close_clicked || tab_resp.middle_clicked() {
                                    action = Some(TabBarAction::Close(idx));
                                } else if tab_resp.clicked() && action.is_none() {
                                    action = Some(TabBarAction::Select(idx));
                                }

                                let tooltip = if is_dirty {
                                    format!(
                                        "{} (unsaved changes) — middle-click to close",
                                        tab.display_title()
                                    )
                                } else if is_pinned {
                                    format!("{} (pinned)", tab.display_title())
                                } else {
                                    format!("{} — middle-click to close", tab.display_title())
                                };
                                tab_resp.on_hover_text(tooltip).context_menu(|ui| {
                                    if ui.button("Close    Ctrl+W").clicked() {
                                        action = Some(TabBarAction::Close(idx));
                                        ui.close_menu();
                                    }
                                    if ui
                                        .add_enabled(has_others, egui::Button::new("Close Others"))
                                        .clicked()
                                    {
                                        action = Some(TabBarAction::CloseOthers(idx));
                                        ui.close_menu();
                                    }
                                    if ui
                                        .add_enabled(
                                            has_right,
                                            egui::Button::new("Close Tabs to the Right"),
                                        )
                                        .clicked()
                                    {
                                        action = Some(TabBarAction::CloseRight(idx));
                                        ui.close_menu();
                                    }
                                    if ui
                                        .add_enabled(
                                            has_left,
                                            egui::Button::new("Close Tabs to the Left"),
                                        )
                                        .clicked()
                                    {
                                        action = Some(TabBarAction::CloseLeft(idx));
                                        ui.close_menu();
                                    }
                                    ui.separator();
                                    if ui.button("Close Saved Tabs").clicked() {
                                        action = Some(TabBarAction::CloseSaved);
                                        ui.close_menu();
                                    }
                                    if ui.button("Close Unmodified").clicked() {
                                        action = Some(TabBarAction::CloseUnmodified);
                                        ui.close_menu();
                                    }
                                    if ui.button("Close All but Pinned").clicked() {
                                        action = Some(TabBarAction::CloseAllButPinned);
                                        ui.close_menu();
                                    }
                                    if ui.button("Close All    Ctrl+Shift+W").clicked() {
                                        action = Some(TabBarAction::CloseAll);
                                        ui.close_menu();
                                    }
                                    ui.separator();
                                    if ui
                                        .button(if is_pinned { "Unpin Tab" } else { "Pin Tab" })
                                        .clicked()
                                    {
                                        action = Some(TabBarAction::TogglePin(idx));
                                        ui.close_menu();
                                    }
                                    if ui.button("Duplicate Tab").clicked() {
                                        action = Some(TabBarAction::Duplicate(idx));
                                        ui.close_menu();
                                    }
                                });
                            }
                            if icons::button(
                                ui,
                                Icon::Plus,
                                24.0,
                                palette.text_secondary,
                                palette.bg_hover,
                                "New Request (Ctrl+N)",
                            )
                            .clicked()
                            {
                                action = Some(TabBarAction::NewTab);
                            }
                        });
                    });
            },
        );

        // Always-accessible tab overflow / quick-switcher dropdown.
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let overflow_resp = ui.menu_button(
                RichText::new(format!("{tab_count} ▾"))
                    .size(11.0)
                    .monospace()
                    .color(palette.text_secondary),
                |ui| {
                    ui.set_min_width(220.0);
                    for (idx, tab) in app.tabs.iter().enumerate() {
                        let is_act = idx == app.active_tab_index;
                        let marker = if tab.is_dirty() {
                            " •"
                        } else if tab.is_pinned {
                            " [pin]"
                        } else {
                            ""
                        };
                        ui.horizontal(|ui| {
                            sidebar::method_text(ui, &tab.request.method, palette);
                            let label = format!("{}{marker}", tab.display_title());
                            if ui
                                .selectable_label(is_act, label)
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                action = Some(TabBarAction::Select(idx));
                                ui.close_menu();
                            }
                        });
                    }
                    ui.separator();
                    if ui.button("Close Unmodified").clicked() {
                        action = Some(TabBarAction::CloseUnmodified);
                        ui.close_menu();
                    }
                    if ui.button("Close All Tabs").clicked() {
                        action = Some(TabBarAction::CloseAll);
                        ui.close_menu();
                    }
                },
            );
            overflow_resp
                .response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Open tabs switcher (Ctrl+Tab)");
        });
    });

    if did_scroll {
        app.scroll_active_tab = false;
    }

    if let Some(act) = action {
        match act {
            TabBarAction::Select(i) => {
                app.active_tab_index = i;
                app.scroll_active_tab = true;
            }
            TabBarAction::Close(i) => app.request_close_tab(i),
            TabBarAction::CloseOthers(i) => app.request_close_others(i),
            TabBarAction::CloseRight(i) => app.request_close_to_right(i),
            TabBarAction::CloseLeft(i) => app.request_close_to_left(i),
            TabBarAction::CloseSaved => app.request_close_saved(),
            TabBarAction::CloseUnmodified => app.request_close_unmodified(),
            TabBarAction::CloseAllButPinned => app.request_close_all_but_pinned(),
            TabBarAction::CloseAll => app.request_close_all(),
            TabBarAction::TogglePin(i) => app.toggle_tab_pin(i),
            TabBarAction::Duplicate(i) => app.duplicate_tab(i),
            TabBarAction::NewTab => app.open_new_tab(),
        }
    }
}

fn render_toasts(ctx: &egui::Context, app: &mut AppController, palette: ThemePalette) {
    if app.toasts.is_empty() {
        return;
    }
    let mut trigger_undo = false;
    let can_undo = app.last_undo.is_some();

    egui::Area::new(egui::Id::new("toast_area"))
        .anchor(egui::Align2::RIGHT_BOTTOM, vec2(-16.0, -36.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.vertical(|ui| {
                for toast in app.toasts.iter().rev().take(3) {
                    let (fg, bg) = match toast.kind {
                        ToastKind::Success => (palette.success, palette.success_soft),
                        ToastKind::Warning => (palette.warning, palette.warning_soft),
                        ToastKind::Error => (palette.danger, palette.danger_soft),
                        ToastKind::Info => (palette.accent, palette.accent_soft),
                    };
                    egui::Frame::NONE
                        .fill(bg)
                        .stroke(Stroke::new(1.0_f32, fg.linear_multiply(0.5)))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(&toast.message)
                                        .size(12.0)
                                        .color(palette.text_primary),
                                );
                                if toast.undoable
                                    && can_undo
                                    && ui
                                        .small_button(
                                            RichText::new("Undo").strong().color(palette.accent),
                                        )
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .on_hover_text("Undo last move (Ctrl+Z)")
                                        .clicked()
                                {
                                    trigger_undo = true;
                                }
                            });
                        });
                    ui.add_space(4.0);
                }
            });
        });

    if trigger_undo {
        app.perform_undo();
    }
}

fn handle_keyboard_shortcuts(ctx: &egui::Context, app: &mut AppController) {
    let mut send = false;
    let mut save = false;
    let mut new_req = false;
    let mut new_col = false;
    let mut close_tab = false;
    let mut close_all_tabs = false;
    let mut next_tab = false;
    let mut prev_tab = false;
    let mut undo_move = false;
    let mut cmd_palette = false;
    let mut quick_open = false;
    let mut open_settings = false;
    let wants_text = ctx.wants_keyboard_input();
    let in_flows = app.sidebar_section == crate::app::state::SidebarSection::Flows;

    ctx.input_mut(|i| {
        if !in_flows && i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter) {
            send = true;
        }
        if !in_flows && i.consume_key(egui::Modifiers::COMMAND, egui::Key::S) {
            save = true;
        }
        if i.consume_key(
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
            egui::Key::N,
        ) {
            new_col = true;
        } else if i.consume_key(egui::Modifiers::COMMAND, egui::Key::N) {
            new_req = true;
        }
        if !in_flows
            && i.consume_key(
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                egui::Key::W,
            )
        {
            close_all_tabs = true;
        } else if !in_flows && i.consume_key(egui::Modifiers::COMMAND, egui::Key::W) {
            close_tab = true;
        }
        if !in_flows
            && i.consume_key(
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                egui::Key::Tab,
            )
        {
            prev_tab = true;
        } else if !in_flows && i.consume_key(egui::Modifiers::COMMAND, egui::Key::Tab) {
            next_tab = true;
        }
        if !in_flows && !wants_text && i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z) {
            undo_move = true;
        }
        if i.consume_key(egui::Modifiers::COMMAND, egui::Key::K) {
            cmd_palette = true;
        }
        if i.consume_key(egui::Modifiers::COMMAND, egui::Key::P) {
            quick_open = true;
        }
        if i.consume_key(egui::Modifiers::COMMAND, egui::Key::Comma) {
            open_settings = true;
        }
    });

    if send {
        app.send_active_request(ctx);
    }
    if save {
        app.save_active_request();
    }
    if new_req {
        app.open_new_tab();
    }
    if new_col {
        app.create_dialog = Some(CreateDialog::Collection {
            name: String::new(),
        });
    }
    if close_all_tabs {
        app.request_close_all();
    } else if close_tab {
        let idx = app.active_tab_index;
        app.request_close_tab(idx);
    }
    if next_tab {
        app.cycle_tab(1);
    } else if prev_tab {
        app.cycle_tab(-1);
    }
    if undo_move {
        app.perform_undo();
    }
    if cmd_palette {
        app.open_palette(PaletteMode::Commands);
    }
    if quick_open {
        app.open_palette(PaletteMode::QuickOpen);
    }
    if open_settings {
        app.settings_modal.open = true;
    }
}

pub const SPLITTER_SIZE: f32 = 6.0;

/// Clamp the left sidebar width so it can be freely dragged narrow or wide while preserving workspace room.
pub fn clamp_sidebar_width(total_w: f32, requested: f32) -> f32 {
    let val = if requested.is_finite() {
        requested
    } else {
        270.0
    };
    let max_w = (total_w * 0.45)
        .max(260.0)
        .min((total_w - 360.0).max(180.0));
    val.clamp(180.0, max_w)
}

/// Compute strictly bounded `(first_size, second_size)` split sizes from a fractional ratio.
pub fn compute_split_sizes(total: f32, ratio: f32, min_pane: f32, handle_size: f32) -> (f32, f32) {
    let r = if ratio.is_finite() { ratio } else { 0.50 };
    let usable = (total - handle_size).max(0.0);
    if usable <= min_pane * 2.0 {
        let half = usable * 0.5;
        return (half, usable - half);
    }
    let first = (usable * r).clamp(min_pane, usable - min_pane);
    (first, (usable - first).max(0.0))
}

fn paint_splitter(
    ui: &egui::Ui,
    rect: egui::Rect,
    vertical: bool,
    active: bool,
    palette: ThemePalette,
) {
    if active {
        ui.painter()
            .rect_filled(rect, CornerRadius::ZERO, palette.accent_soft);
        let thickness = 2.0_f32;
        let line_rect = if vertical {
            egui::Rect::from_center_size(rect.center(), vec2(thickness, rect.height()))
        } else {
            egui::Rect::from_center_size(rect.center(), vec2(rect.width(), thickness))
        };
        ui.painter()
            .rect_filled(line_rect, CornerRadius::same(1), palette.accent);
    } else {
        let line_rect = if vertical {
            egui::Rect::from_center_size(rect.center(), vec2(1.0_f32, rect.height()))
        } else {
            egui::Rect::from_center_size(rect.center(), vec2(rect.width(), 1.0_f32))
        };
        ui.painter()
            .rect_filled(line_rect, CornerRadius::ZERO, palette.border_subtle);
    }
}
