use egui::{pos2, vec2, Align, CornerRadius, Layout, Rect, RichText, Sense, Stroke, Ui};

use crate::app::flow_state::{CanvasTool, FlowMainTab};
use crate::app::state::{CreateDialog, RenameTarget, ToastKind};
use crate::app::AppController;
use crate::core::flow::{
    flow_path_summary, parse_and_validate_schema, preview_teardown_actions, DatasetColumn,
    DatasetColumnType, DatasetRow, FlowDataset, FlowLifecycleStep, FlowNodeKind, FlowRunMode,
    FlowSchemaDefinition, FlowVariable, LifecycleScope, SUPPORTED_SCHEMA_DRAFT,
};
use crate::ui::branding;
use crate::ui::icons::{self, Icon};
use crate::ui::layout::SPLITTER_SIZE;
use crate::ui::screens::flow_canvas::{
    add_node_to_active_flow, delete_selected_flow_item, render_flow_canvas,
};
use crate::ui::screens::flow_inspector::{
    render_execution_settings, render_flow_assertions_editor, render_flow_inspector,
    render_node_assertions_editor, render_request_overrides_editor,
};
use crate::ui::screens::flow_results::render_flow_bottom_panel;
use crate::ui::theme::ThemePalette;

/// Render the complete Flows workspace inside the clipped central workspace pane.
pub fn render_flow_workspace(
    ui: &mut Ui,
    ctx: &egui::Context,
    app: &mut AppController,
    palette: ThemePalette,
) {
    handle_flow_shortcuts(ctx, app);

    // Empty state when no flow is selected or created yet (uses iconfix.png per DESIGN.md)
    if app.flow_ws.draft.is_none() {
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.22).max(24.0));
            ui.add(
                egui::Image::from_uri(branding::EMBLEM_URI)
                    .fit_to_exact_size(vec2(104.0, 104.0))
                    .corner_radius(CornerRadius::same(52)),
            );
            ui.add_space(12.0);
            ui.label(
                RichText::new("Request Flow Builder")
                    .size(16.0)
                    .strong()
                    .color(palette.text_primary),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "Compose, debug, data-drive, and assert multi-request API workflows with shared runtime variables and native .ruviaflow portability.",
                )
                .size(12.0)
                .color(palette.text_secondary),
            );
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                let total_w = 380.0;
                ui.add_space(((ui.available_width() - total_w) * 0.5).max(0.0));
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("+ New Flow")
                                .color(palette.accent_fg)
                                .strong(),
                        )
                        .fill(palette.accent)
                        .stroke(Stroke::NONE),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    app.create_dialog = Some(CreateDialog::Flow {
                        name: String::new(),
                    });
                }
                if ui
                    .button("Create Sample Flow")
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    app.create_sample_flow();
                }
                if ui
                    .button("Import .ruviaflow...")
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    app.open_flow_import_wizard();
                }
            });
        });
        return;
    }

    // 1. Flow Header
    render_flow_header(ui, ctx, app, palette);
    ui.add_space(4.0);

    // 2. Main Tabs: Builder | Variables & Dataset | Tests & Schemas | Settings & Lifecycle
    ui.horizontal(|ui| {
        for tab in FlowMainTab::ALL {
            let selected = app.flow_ws.active_tab == tab;
            let fill = if selected {
                palette.accent
            } else {
                egui::Color32::TRANSPARENT
            };
            let fg = if selected {
                palette.accent_fg
            } else {
                palette.text_secondary
            };
            let resp = ui
                .add(
                    egui::Button::new(RichText::new(tab.label()).size(12.0).color(fg))
                        .fill(fill)
                        .stroke(if selected {
                            Stroke::NONE
                        } else {
                            Stroke::new(1.0_f32, palette.border_subtle)
                        })
                        .corner_radius(CornerRadius::same(5)),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if resp.clicked() {
                app.flow_ws.active_tab = tab;
            }
        }

        if let Some((cur, tot, ref lbl)) = app.flow_ws.iteration_progress {
            ui.separator();
            ui.label(
                RichText::new(format!("Running {cur}/{tot}: {lbl}"))
                    .size(11.0)
                    .monospace()
                    .color(palette.info),
            );
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let insp_lbl = if app.flow_ws.inspector_open {
                "Inspector: On"
            } else {
                "Inspector: Off"
            };
            if ui
                .small_button(insp_lbl)
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                app.flow_ws.inspector_open = !app.flow_ws.inspector_open;
            }
            let bot_lbl = if app.flow_ws.bottom_open {
                "Results: On"
            } else {
                "Results: Off"
            };
            if ui
                .small_button(bot_lbl)
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                app.flow_ws.bottom_open = !app.flow_ws.bottom_open;
            }
        });
    });
    ui.separator();

    // 3. Remaining space split into [Center (+ optional Bottom)] and [optional Right Inspector]
    let area = ui.available_rect_before_wrap();
    if area.width() < 80.0 || area.height() < 80.0 {
        return;
    }

    let show_inspector = app.flow_ws.inspector_open
        && area.width() >= 540.0
        && app.flow_ws.active_tab == FlowMainTab::Builder;

    let (main_col_rect, insp_rect_opt) = if show_inspector {
        let max_insp = (area.width() * 0.48).max(260.0);
        let insp_w = app.flow_ws.inspector_width.clamp(250.0, max_insp);
        app.flow_ws.inspector_width = insp_w;
        let left_w = (area.width() - insp_w - SPLITTER_SIZE).max(240.0);
        let left_rect = Rect::from_min_size(area.min, vec2(left_w, area.height()));
        let handle_rect = Rect::from_min_size(
            pos2(left_rect.right(), area.top()),
            vec2(SPLITTER_SIZE, area.height()),
        );
        let right_rect = Rect::from_min_max(pos2(handle_rect.right(), area.top()), area.max);

        let h_resp = ui
            .interact(
                handle_rect,
                ui.id().with("flow_inspector_splitter"),
                Sense::click_and_drag(),
            )
            .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        if h_resp.dragged() {
            if let Some(pos) = h_resp.interact_pointer_pos() {
                app.flow_ws.inspector_width =
                    (area.right() - pos.x - SPLITTER_SIZE * 0.5).clamp(250.0, max_insp);
            }
        }
        let line_col = if h_resp.hovered() || h_resp.dragged() {
            palette.accent
        } else {
            palette.border_subtle
        };
        ui.painter().line_segment(
            [
                pos2(handle_rect.center().x, handle_rect.top()),
                pos2(handle_rect.center().x, handle_rect.bottom()),
            ],
            Stroke::new(1.0_f32, line_col),
        );
        (left_rect, Some(right_rect))
    } else {
        (area, None)
    };

    // Split main_col_rect vertically if bottom execution panel is open
    let show_bottom = app.flow_ws.bottom_open && main_col_rect.height() >= 260.0;
    let (center_rect, bottom_rect_opt) = if show_bottom {
        let max_bot = (main_col_rect.height() * 0.65).max(140.0);
        let bot_h = app.flow_ws.bottom_height.clamp(130.0, max_bot);
        app.flow_ws.bottom_height = bot_h;
        let top_h = (main_col_rect.height() - bot_h - SPLITTER_SIZE).max(120.0);
        let top_rect = Rect::from_min_size(main_col_rect.min, vec2(main_col_rect.width(), top_h));
        let v_handle = Rect::from_min_size(
            pos2(main_col_rect.left(), top_rect.bottom()),
            vec2(main_col_rect.width(), SPLITTER_SIZE),
        );
        let bot_rect = Rect::from_min_max(
            pos2(main_col_rect.left(), v_handle.bottom()),
            main_col_rect.max,
        );

        let v_resp = ui
            .interact(
                v_handle,
                ui.id().with("flow_bottom_splitter"),
                Sense::click_and_drag(),
            )
            .on_hover_cursor(egui::CursorIcon::ResizeVertical);
        if v_resp.dragged() {
            if let Some(pos) = v_resp.interact_pointer_pos() {
                app.flow_ws.bottom_height =
                    (main_col_rect.bottom() - pos.y - SPLITTER_SIZE * 0.5).clamp(130.0, max_bot);
            }
        }
        let line_col = if v_resp.hovered() || v_resp.dragged() {
            palette.accent
        } else {
            palette.border_subtle
        };
        ui.painter().line_segment(
            [
                pos2(v_handle.left(), v_handle.center().y),
                pos2(v_handle.right(), v_handle.center().y),
            ],
            Stroke::new(1.0_f32, line_col),
        );
        (top_rect, Some(bot_rect))
    } else {
        (main_col_rect, None)
    };

    // Render Center Tab content
    let mut center_ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("flow_center_pane")
            .max_rect(center_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    center_ui.set_clip_rect(center_rect);
    match app.flow_ws.active_tab {
        FlowMainTab::Builder => render_flow_canvas(&mut center_ui, ctx, app, palette),
        FlowMainTab::Variables => {
            render_variables_and_dataset_tab(&mut center_ui, ctx, app, palette)
        }
        FlowMainTab::Tests => render_tests_and_schemas_tab(&mut center_ui, app, palette),
        FlowMainTab::Settings => render_settings_and_lifecycle_tab(&mut center_ui, app, palette),
    }

    // Render Bottom Execution Panel
    if let Some(bot_rect) = bottom_rect_opt {
        let bot_inner = bot_rect.shrink2(vec2(4.0, 4.0));
        let mut bot_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("flow_bottom_pane")
                .max_rect(bot_inner)
                .layout(Layout::top_down(Align::Min)),
        );
        bot_ui.set_clip_rect(bot_rect);
        render_flow_bottom_panel(&mut bot_ui, ctx, app, palette);
    }

    // Render Right Inspector Panel
    if let Some(insp_rect) = insp_rect_opt {
        ui.painter()
            .rect_filled(insp_rect, CornerRadius::ZERO, palette.bg_rail);
        let insp_inner = insp_rect.shrink(8.0);
        let mut insp_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("flow_inspector_pane")
                .max_rect(insp_inner)
                .layout(Layout::top_down(Align::Min)),
        );
        insp_ui.set_clip_rect(insp_rect);
        render_flow_inspector(&mut insp_ui, ctx, app, palette);
    }
}

/// Render the Production / Destructive Flow Run Confirmation modal when triggered.
pub fn render_flow_run_confirmation_modal(
    ctx: &egui::Context,
    app: &mut AppController,
    palette: ThemePalette,
) {
    let Some(pending) = app.flow_ws.pending_run_confirmation.clone() else {
        return;
    };
    let mut confirm = false;
    let mut cancel = false;

    egui::Window::new("Confirm Flow Execution")
        .collapsible(false)
        .resizable(false)
        .default_width(420.0)
        .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                icons::inline(ui, Icon::Warning, 18.0, palette.warning);
                ui.label(
                    RichText::new(format!("Run '{}'?", pending.flow_name))
                        .size(14.0)
                        .strong()
                        .color(palette.text_primary),
                );
            });
            ui.add_space(6.0);
            ui.label(RichText::new(&pending.reason).color(palette.text_secondary));
            if let Some(env) = app.active_environment() {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!("Active environment: {}", env.name))
                        .size(11.5)
                        .monospace()
                        .color(palette.warning),
                );
            }
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                cancel = true;
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("Confirm & Run")
                                .color(palette.accent_fg)
                                .strong(),
                        )
                        .fill(palette.warning)
                        .stroke(Stroke::NONE),
                    )
                    .clicked()
                {
                    confirm = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
        });

    if confirm {
        app.flow_ws.pending_run_confirmation = None;
        app.start_flow_run_with_options(
            pending.single_node_id,
            pending.mode,
            pending.debug_mode,
            ctx,
        );
    } else if cancel {
        app.flow_ws.pending_run_confirmation = None;
    }
}

fn render_flow_header(
    ui: &mut Ui,
    ctx: &egui::Context,
    app: &mut AppController,
    palette: ThemePalette,
) {
    let Some(flow) = app.flow_ws.draft.clone() else {
        return;
    };
    let dirty = app.flow_ws.is_dirty();
    let path_summary = flow_path_summary(&flow);
    let err_count = app.flow_ws.validation.error_count();
    let warn_count = app.flow_ws.validation.warning_count();
    let cur_mode = flow.iteration_settings.mode;

    let mut do_run = false;
    let mut do_debug = false;
    let mut do_stop = false;
    let mut do_save = false;
    let mut do_undo = false;
    let mut do_redo = false;
    let mut do_export = false;
    let mut do_duplicate = false;
    let mut do_rename = false;
    let mut next_mode = cur_mode;

    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(&flow.name)
                        .size(15.0)
                        .strong()
                        .color(palette.text_primary),
                );
                if dirty {
                    ui.label(RichText::new("●").size(10.0).color(palette.warning))
                        .on_hover_text("Unsaved changes (Ctrl+S)");
                }
                if ui
                    .small_button("Edit")
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    do_rename = true;
                }
                if err_count > 0 || warn_count > 0 {
                    let col = if err_count > 0 {
                        palette.danger
                    } else {
                        palette.warning
                    };
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(format!("{err_count} err · {warn_count} warn"))
                                    .size(10.5)
                                    .monospace()
                                    .color(col),
                            )
                            .fill(if err_count > 0 {
                                palette.danger_soft
                            } else {
                                palette.warning_soft
                            })
                            .stroke(Stroke::new(1.0_f32, col))
                            .corner_radius(CornerRadius::same(4)),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        app.flow_ws.show_validation_details = !app.flow_ws.show_validation_details;
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(&path_summary)
                        .size(11.0)
                        .monospace()
                        .color(palette.text_secondary),
                );
                if !flow.description.trim().is_empty() {
                    ui.label(RichText::new("·").color(palette.text_muted));
                    ui.label(
                        RichText::new(&flow.description)
                            .size(11.0)
                            .color(palette.text_muted),
                    );
                }
            });
        });

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if app.flow_ws.is_running {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("Stop")
                                .size(12.0)
                                .strong()
                                .color(palette.accent_fg),
                        )
                        .fill(palette.danger)
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(6)),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    do_stop = true;
                }
            } else {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("Run")
                                .size(12.0)
                                .strong()
                                .color(palette.accent_fg),
                        )
                        .fill(palette.accent)
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(6)),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Run flow (Ctrl+Enter)")
                    .clicked()
                {
                    do_run = true;
                }

                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("Debug")
                                .size(11.5)
                                .color(palette.text_primary),
                        )
                        .fill(palette.bg_surface)
                        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                        .corner_radius(CornerRadius::same(6)),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Start flow paused in step-by-step Debugger")
                    .clicked()
                {
                    do_debug = true;
                }

                egui::ComboBox::from_id_salt("flow_header_run_mode")
                    .selected_text(RichText::new(cur_mode.label()).size(11.0))
                    .width(136.0)
                    .show_ui(ui, |ui| {
                        for m in FlowRunMode::ALL {
                            ui.selectable_value(&mut next_mode, m, m.label());
                        }
                    });
            }

            if ui
                .add(
                    egui::Button::new(RichText::new("Save").size(12.0).color(palette.text_primary))
                        .fill(palette.bg_surface)
                        .stroke(Stroke::new(
                            1.0_f32,
                            if dirty {
                                palette.warning
                            } else {
                                palette.border_subtle
                            },
                        ))
                        .corner_radius(CornerRadius::same(6)),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Save flow (Ctrl+S)")
                .clicked()
            {
                do_save = true;
            }

            ui.menu_button("...", |ui| {
                if ui.button("Duplicate Flow").clicked() {
                    do_duplicate = true;
                    ui.close_menu();
                }
                if ui.button("Export Flow (.ruviaflow)...").clicked() {
                    do_export = true;
                    ui.close_menu();
                }
                if ui.button("Import Flow (.ruviaflow)...").clicked() {
                    app.open_flow_import_wizard();
                    ui.close_menu();
                }
            });

            if ui
                .add_enabled(
                    !app.flow_ws.redo_stack.is_empty(),
                    egui::Button::new(RichText::new("Redo").size(11.0)),
                )
                .on_hover_text("Redo (Ctrl+Y)")
                .clicked()
            {
                do_redo = true;
            }
            if ui
                .add_enabled(
                    !app.flow_ws.undo_stack.is_empty(),
                    egui::Button::new(RichText::new("Undo").size(11.0)),
                )
                .on_hover_text("Undo (Ctrl+Z)")
                .clicked()
            {
                do_undo = true;
            }
        });
    });

    if next_mode != cur_mode {
        if let Some(ref mut d) = app.flow_ws.draft {
            d.iteration_settings.mode = next_mode;
        }
    }
    if do_run {
        app.request_run_active_flow(None, ctx);
    }
    if do_debug {
        app.request_run_flow_with_options(None, FlowRunMode::Single, true, ctx);
    }
    if do_stop {
        app.cancel_flow_run();
    }
    if do_save {
        app.save_active_flow();
    }
    if do_undo && app.flow_ws.undo() {
        let ids = app.known_request_ids();
        app.flow_ws.revalidate(&ids);
    }
    if do_redo && app.flow_ws.redo() {
        let ids = app.known_request_ids();
        app.flow_ws.revalidate(&ids);
    }
    if do_export {
        app.open_flow_export_wizard(&flow.id);
    }
    if do_duplicate {
        app.duplicate_flow(&flow.id);
    }
    if do_rename {
        app.rename_target = Some(RenameTarget::Flow {
            id: flow.id,
            name: flow.name,
        });
    }
}

fn render_variables_and_dataset_tab(
    ui: &mut Ui,
    ctx: &egui::Context,
    app: &mut AppController,
    palette: ThemePalette,
) {
    let mut run_single_row: Option<usize> = None;
    let mut run_all_rows = false;
    let mut import_csv_msg: Option<(bool, String)> = None;

    egui::ScrollArea::vertical()
        .id_salt("flow_variables_tab_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(6.0);
            egui::Frame::NONE
                .fill(palette.bg_surface)
                .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(egui::Margin::same(10))
                .show(ui, |ui| {
                    ui.label(RichText::new("Variable Precedence (Isolated Per Run / Iteration)").strong());
                    ui.label(
                        RichText::new(
                            "1. Runtime Output (extracted from nodes)  >  2. Dataset Row / Flow Runtime Inputs  >  3. Active Environment  >  4. Flow Defaults. Secret values are encrypted with AES-256-GCM at rest and never logged.",
                        )
                        .size(11.5)
                        .color(palette.text_secondary),
                    );
                });
            ui.add_space(8.0);

            // Section 1: Flow Variables
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut app.flow_ws.var_search)
                        .hint_text("Filter variables...")
                        .desired_width(200.0),
                );
                ui.checkbox(&mut app.flow_ws.reveal_secrets, "Reveal secret values");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("+ Add Flow Variable").clicked() {
                        app.flow_ws.push_undo();
                        if let Some(ref mut flow) = app.flow_ws.draft {
                            flow.variables.push(FlowVariable::new("", ""));
                        }
                    }
                });
            });
            ui.add_space(6.0);

            let q = app.flow_ws.var_search.trim().to_ascii_lowercase();
            let reveal = app.flow_ws.reveal_secrets;

            if let Some(ref mut flow) = app.flow_ws.draft {
                let mut remove_idx = None;
                for (idx, var) in flow.variables.iter_mut().enumerate() {
                    if !q.is_empty()
                        && !var.key.to_ascii_lowercase().contains(&q)
                        && !var.description.to_ascii_lowercase().contains(&q)
                    {
                        continue;
                    }
                    ui.push_id(("flow_var_row", idx), |ui| {
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut var.enabled, "");
                            ui.add(
                                egui::TextEdit::singleline(&mut var.key)
                                    .font(egui::TextStyle::Monospace)
                                    .hint_text("variable_name")
                                    .desired_width(150.0),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut var.default_value)
                                    .password(var.is_secret && !reveal)
                                    .font(egui::TextStyle::Monospace)
                                    .hint_text("default value")
                                    .desired_width(170.0),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut var.description)
                                    .hint_text("description")
                                    .desired_width(150.0),
                            );
                            ui.checkbox(&mut var.is_secret, "Secret");
                            if icons::button(
                                ui,
                                Icon::Trash,
                                20.0,
                                palette.text_muted,
                                palette.danger_soft,
                                "Delete variable",
                            )
                            .clicked()
                            {
                                remove_idx = Some(idx);
                            }
                        });
                    });
                }
                if let Some(idx) = remove_idx {
                    flow.variables.remove(idx);
                }
            }

            // Section 2: Test Data / Dataset Runner
            ui.add_space(12.0);
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Test Data / Dataset Runner")
                        .size(13.0)
                        .strong(),
                );
                if ui.small_button("Import JSON / CSV").clicked() {
                    app.flow_ws.dataset_import_open = !app.flow_ws.dataset_import_open;
                }
                if !app.flow_ws.is_running
                    && app
                        .flow_ws
                        .draft
                        .as_ref()
                        .is_some_and(|f| !f.dataset.rows.is_empty())
                    && ui
                        .add(
                            egui::Button::new(
                                RichText::new("Run All Dataset Rows")
                                    .size(11.0)
                                    .color(palette.accent_fg),
                            )
                            .fill(palette.accent),
                        )
                        .clicked()
                {
                    run_all_rows = true;
                }
            });

            if app.flow_ws.dataset_import_open {
                egui::Frame::NONE
                    .fill(palette.bg_surface)
                    .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("Paste JSON array ([{...}]) or CSV (first row = headers):")
                                .size(11.0)
                                .color(palette.text_secondary),
                        );
                        ui.add(
                            egui::TextEdit::multiline(&mut app.flow_ws.dataset_import_text)
                                .font(egui::TextStyle::Monospace)
                                .desired_rows(4)
                                .desired_width(ui.available_width()),
                        );
                        ui.horizontal(|ui| {
                            if ui.small_button("Load JSON Array").clicked() {
                                match FlowDataset::from_json_array(&app.flow_ws.dataset_import_text)
                                {
                                    Ok(ds) => {
                                        let rcount = ds.rows.len();
                                        if let Some(ref mut flow) = app.flow_ws.draft {
                                            flow.dataset = ds;
                                        }
                                        app.flow_ws.dataset_import_open = false;
                                        import_csv_msg =
                                            Some((true, format!("Loaded {rcount} JSON dataset row(s)")));
                                    }
                                    Err(e) => import_csv_msg = Some((false, e)),
                                }
                            }
                            if ui.small_button("Load CSV").clicked() {
                                match FlowDataset::from_csv(&app.flow_ws.dataset_import_text) {
                                    Ok(ds) => {
                                        let rcount = ds.rows.len();
                                        if let Some(ref mut flow) = app.flow_ws.draft {
                                            flow.dataset = ds;
                                        }
                                        app.flow_ws.dataset_import_open = false;
                                        import_csv_msg =
                                            Some((true, format!("Loaded {rcount} CSV dataset row(s)")));
                                    }
                                    Err(e) => import_csv_msg = Some((false, e)),
                                }
                            }
                            if ui.small_button("Pick CSV/JSON File...").clicked() {
                                if let Some(path) = rfd::FileDialog::new()
                                    .add_filter("Dataset", &["json", "csv"])
                                    .pick_file()
                                {
                                    if let Ok(raw) = std::fs::read_to_string(&path) {
                                        let res = if path
                                            .extension()
                                            .and_then(|e| e.to_str())
                                            .is_some_and(|e| e.eq_ignore_ascii_case("csv"))
                                        {
                                            FlowDataset::from_csv(&raw)
                                        } else {
                                            FlowDataset::from_json_array(&raw)
                                        };
                                        match res {
                                            Ok(ds) => {
                                                let rcount = ds.rows.len();
                                                if let Some(ref mut flow) = app.flow_ws.draft {
                                                    flow.dataset = ds;
                                                }
                                                app.flow_ws.dataset_import_open = false;
                                                import_csv_msg = Some((
                                                    true,
                                                    format!("Loaded {rcount} row(s) from file"),
                                                ));
                                            }
                                            Err(e) => import_csv_msg = Some((false, e)),
                                        }
                                    }
                                }
                            }
                        });
                    });
            }

            if let Some(ref mut flow) = app.flow_ws.draft {
                let ds_errors = flow.dataset.validate();
                if !ds_errors.is_empty() {
                    for err in ds_errors.iter().take(3) {
                        ui.label(RichText::new(format!("Dataset: {err}")).size(11.0).color(palette.danger));
                    }
                }

                // Add column bar
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut app.flow_ws.new_dataset_col_name)
                            .font(egui::TextStyle::Monospace)
                            .hint_text("New column name (e.g. testing_user_id)")
                            .desired_width(220.0),
                    );
                    if ui.small_button("+ Column").clicked() {
                        let name = app.flow_ws.new_dataset_col_name.trim().to_string();
                        if !name.is_empty() && !flow.dataset.columns.iter().any(|c| c.name == name)
                        {
                            flow.dataset.columns.push(DatasetColumn::new(name));
                            app.flow_ws.new_dataset_col_name.clear();
                        }
                    }
                    if ui.small_button("+ Row").clicked() {
                        let next_n = flow.dataset.rows.len() + 1;
                        flow.dataset.rows.push(DatasetRow::new(format!("Row {next_n}")));
                    }
                });

                if !flow.dataset.columns.is_empty() {
                    ui.add_space(4.0);
                    // Column configuration (mapped variable, type, required, secret)
                    let mut rm_col = None;
                    for (ci, col) in flow.dataset.columns.iter_mut().enumerate() {
                        ui.push_id(("ds_col", ci), |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(&col.name).monospace().strong().size(11.0));
                                ui.label(RichText::new("->").color(palette.text_muted));
                                ui.add(
                                    egui::TextEdit::singleline(&mut col.mapped_variable)
                                        .font(egui::TextStyle::Monospace)
                                        .hint_text("flow variable")
                                        .desired_width(120.0),
                                );
                                egui::ComboBox::from_id_salt(("ds_ctype", ci))
                                    .selected_text(col.col_type.label())
                                    .width(74.0)
                                    .show_ui(ui, |ui| {
                                        for t in DatasetColumnType::ALL {
                                            ui.selectable_value(&mut col.col_type, t, t.label());
                                        }
                                    });
                                ui.checkbox(&mut col.required, "Req");
                                ui.checkbox(&mut col.is_secret, "Secret");
                                if ui.small_button("x").clicked() {
                                    rm_col = Some(ci);
                                }
                            });
                        });
                    }
                    if let Some(ci) = rm_col {
                        let col_name = flow.dataset.columns.remove(ci).name;
                        for r in &mut flow.dataset.rows {
                            r.values.remove(&col_name);
                        }
                    }

                    // Dataset rows table
                    ui.add_space(6.0);
                    let col_defs: Vec<(String, bool)> = flow
                        .dataset
                        .columns
                        .iter()
                        .map(|c| (c.name.clone(), c.is_secret))
                        .collect();
                    let mut dup_row = None;
                    let mut del_row = None;
                    for (ri, row) in flow.dataset.rows.iter_mut().enumerate() {
                        ui.push_id(("ds_row", ri), |ui| {
                            ui.horizontal(|ui| {
                                ui.checkbox(&mut row.enabled, "");
                                ui.add(
                                    egui::TextEdit::singleline(&mut row.label)
                                        .hint_text("Row label")
                                        .desired_width(82.0),
                                );
                                for (cname, is_sec) in &col_defs {
                                    let entry = row.values.entry(cname.clone()).or_default();
                                    ui.add(
                                        egui::TextEdit::singleline(entry)
                                            .password(*is_sec && !reveal)
                                            .font(egui::TextStyle::Monospace)
                                            .hint_text(cname)
                                            .desired_width(110.0),
                                    );
                                }
                                if ui.small_button("Run").clicked() {
                                    run_single_row = Some(ri);
                                }
                                if ui.small_button("Dup").clicked() {
                                    dup_row = Some(ri);
                                }
                                if ui.small_button("Del").clicked() {
                                    del_row = Some(ri);
                                }
                            });
                        });
                    }
                    if let Some(ri) = dup_row {
                        if let Some(mut copy) = flow.dataset.rows.get(ri).cloned() {
                            copy.id = uuid::Uuid::new_v4().to_string();
                            copy.label = format!("{} (Copy)", copy.label);
                            flow.dataset.rows.insert(ri + 1, copy);
                        }
                    }
                    if let Some(ri) = del_row {
                        flow.dataset.rows.remove(ri);
                    }
                }
            }

            // Section 3: Ephemeral Runtime Input Overrides + Last Run Snapshot
            ui.add_space(12.0);
            ui.separator();
            ui.label(
                RichText::new("Runtime Input Overrides (Ephemeral — Not Saved)")
                    .size(12.0)
                    .strong(),
            );
            let var_keys: Vec<(String, bool)> = app
                .flow_ws
                .draft
                .as_ref()
                .map(|f| {
                    f.variables
                        .iter()
                        .filter(|v| !v.key.trim().is_empty())
                        .map(|v| (v.key.clone(), v.is_secret))
                        .collect()
                })
                .unwrap_or_default();
            for (k, is_secret) in var_keys {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&k).monospace().size(11.5));
                    let mut val = app
                        .flow_ws
                        .runtime_inputs
                        .get(&k)
                        .cloned()
                        .unwrap_or_default();
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut val)
                            .password(is_secret && !reveal)
                            .font(egui::TextStyle::Monospace)
                            .hint_text("(use default / env)")
                            .desired_width(220.0),
                    );
                    if resp.changed() {
                        if val.is_empty() {
                            app.flow_ws.runtime_inputs.remove(&k);
                        } else {
                            app.flow_ws.runtime_inputs.insert(k, val);
                        }
                    }
                });
            }

            if let Some(ref run) = app.flow_ws.current_run {
                if !run.runtime_variables_preview.is_empty() {
                    ui.add_space(10.0);
                    ui.separator();
                    ui.label(
                        RichText::new("Last Run Resolved Runtime Variables (Secrets Masked)")
                            .size(12.0)
                            .strong(),
                    );
                    egui::Grid::new("flow_runtime_vars_grid")
                        .num_columns(3)
                        .striped(true)
                        .spacing([16.0, 4.0])
                        .show(ui, |ui| {
                            ui.label(RichText::new("Variable").strong().size(11.0));
                            ui.label(RichText::new("Value").strong().size(11.0));
                            ui.label(RichText::new("Origin").strong().size(11.0));
                            ui.end_row();
                            for (k, preview, origin, is_secret) in &run.runtime_variables_preview {
                                ui.label(RichText::new(k).monospace().size(11.0));
                                ui.label(
                                    RichText::new(if *is_secret {
                                        format!("{preview} (secret)")
                                    } else {
                                        preview.clone()
                                    })
                                    .monospace()
                                    .size(11.0)
                                    .color(palette.text_secondary),
                                );
                                ui.label(RichText::new(origin).size(11.0).color(palette.text_muted));
                                ui.end_row();
                            }
                        });
                }
            }
        });

    if let Some((ok, msg)) = import_csv_msg {
        app.toast(
            msg,
            if ok {
                ToastKind::Success
            } else {
                ToastKind::Error
            },
        );
    }
    if run_all_rows {
        app.request_run_flow_with_options(None, FlowRunMode::DatasetAll, false, ctx);
    } else if let Some(ri) = run_single_row {
        app.flow_ws.selected_dataset_row = ri;
        app.request_run_flow_with_options(None, FlowRunMode::DatasetRow, false, ctx);
    }
}

fn render_tests_and_schemas_tab(ui: &mut Ui, app: &mut AppController, palette: ThemePalette) {
    egui::ScrollArea::vertical()
        .id_salt("flow_tests_tab_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(6.0);
            ui.label(
                RichText::new("Flow-Level Business & Performance Assertions")
                    .size(13.0)
                    .strong(),
            );
            ui.label(
                RichText::new(
                    "HTTP 200 alone does not prove business success. Define business, schema, and performance expectations.",
                )
                .size(11.5)
                .color(palette.text_secondary),
            );
            ui.add_space(6.0);

            if let Some(ref mut flow) = app.flow_ws.draft {
                let node_opts: Vec<(String, String)> = flow
                    .nodes
                    .iter()
                    .map(|n| (n.id.clone(), n.name.clone()))
                    .collect();
                render_flow_assertions_editor(ui, &mut flow.assertions, &node_opts, palette);

                // Saved JSON Schemas section
                ui.add_space(12.0);
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "Saved Response JSON Schemas ({})",
                            flow.schemas.len()
                        ))
                        .size(13.0)
                        .strong(),
                    );
                    ui.label(
                        RichText::new(format!("· {SUPPORTED_SCHEMA_DRAFT}"))
                            .size(10.5)
                            .color(palette.text_muted),
                    );
                });
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut app.flow_ws.new_schema_name)
                            .hint_text("Schema name (e.g. LeaderboardResponse)")
                            .desired_width(220.0),
                    );
                    if ui.small_button("+ Add Schema").clicked() {
                        let name = if app.flow_ws.new_schema_name.trim().is_empty() {
                            format!("Schema {}", flow.schemas.len() + 1)
                        } else {
                            app.flow_ws.new_schema_name.trim().to_string()
                        };
                        flow.schemas.push(FlowSchemaDefinition::new(
                            name,
                            "{\n  \"type\": \"object\",\n  \"required\": [\"data\"],\n  \"properties\": {\n    \"data\": { \"type\": \"object\" }\n  }\n}",
                        ));
                        app.flow_ws.new_schema_name.clear();
                    }
                });
                let mut rm_schema = None;
                for (si, schema) in flow.schemas.iter_mut().enumerate() {
                    ui.push_id(("flow_schema_edit", si), |ui| {
                        egui::CollapsingHeader::new(RichText::new(&schema.name).strong())
                            .id_salt(("schema_hdr", &schema.id))
                            .default_open(false)
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label("Name:");
                                    ui.add(
                                        egui::TextEdit::singleline(&mut schema.name)
                                            .desired_width(180.0),
                                    );
                                    if ui
                                        .small_button(RichText::new("Delete").color(palette.danger))
                                        .clicked()
                                    {
                                        rm_schema = Some(si);
                                    }
                                });
                                ui.add(
                                    egui::TextEdit::multiline(&mut schema.schema_json)
                                        .font(egui::TextStyle::Monospace)
                                        .desired_rows(6)
                                        .desired_width(ui.available_width()),
                                );
                                match parse_and_validate_schema(&schema.schema_json) {
                                    Ok(_) => {
                                        ui.label(
                                            RichText::new("Schema valid")
                                                .size(10.5)
                                                .color(palette.success),
                                        );
                                    }
                                    Err(err) => {
                                        ui.label(
                                            RichText::new(err)
                                                .size(10.5)
                                                .color(palette.danger),
                                        );
                                    }
                                }
                            });
                    });
                }
                if let Some(si) = rm_schema {
                    flow.schemas.remove(si);
                }

                // Per-node assertions
                let schemas_copy = flow.schemas.clone();
                ui.add_space(12.0);
                ui.separator();
                ui.label(RichText::new("Per-Node Assertions").size(13.0).strong());
                ui.add_space(6.0);
                for node in &mut flow.nodes {
                    if let FlowNodeKind::Request(ref mut cfg) = node.kind {
                        egui::CollapsingHeader::new(
                            RichText::new(format!(
                                "{} ({} assertion(s))",
                                node.name,
                                cfg.assertions.len()
                            ))
                            .strong(),
                        )
                        .id_salt(("tests_tab_node", &node.id))
                        .default_open(!cfg.assertions.is_empty())
                        .show(ui, |ui| {
                            render_node_assertions_editor(
                                ui,
                                &mut cfg.assertions,
                                &schemas_copy,
                                palette,
                            );
                        });
                    }
                }
            }
        });
}

fn render_settings_and_lifecycle_tab(ui: &mut Ui, app: &mut AppController, palette: ThemePalette) {
    let mut export_id: Option<String> = None;
    let mut open_import = false;
    let all_requests: Vec<(String, String)> = app
        .collections
        .iter()
        .flat_map(|c| {
            c.requests
                .iter()
                .map(|r| (r.id.clone(), format!("[{}] {}", r.method.as_str(), r.name)))
        })
        .collect();
    let req_map = app.requests_by_id_map();
    let teardown_preview = app.flow_ws.draft.as_ref().map(|f| {
        preview_teardown_actions(
            f,
            &app.collections,
            app.active_environment(),
            &app.global_variables,
        )
    });

    egui::ScrollArea::vertical()
        .id_salt("flow_settings_tab_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(6.0);
            if let Some(ref mut flow) = app.flow_ws.draft {
                // 1. Setup & Teardown Lifecycle
                ui.label(
                    RichText::new("Lifecycle: Setup -> Main Flow -> Teardown")
                        .size(13.0)
                        .strong(),
                );
                ui.label(
                    RichText::new(
                        "Setup runs before Main Flow (if Setup fails, Main is skipped). Teardown runs after Main Flow even on failure, guarded by optional created-resource variables.",
                    )
                    .size(11.0)
                    .color(palette.text_secondary),
                );
                ui.add_space(6.0);

                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("Setup Steps ({})", flow.setup_steps.len())).strong());
                    if ui.small_button("+ Add Setup Step").clicked() {
                        flow.setup_steps.push(FlowLifecycleStep::new(
                            format!("Setup {}", flow.setup_steps.len() + 1),
                            None,
                            false,
                        ));
                    }
                });
                render_lifecycle_step_list(
                    ui,
                    &mut flow.setup_steps,
                    false,
                    &all_requests,
                    &req_map,
                    palette,
                );

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Teardown Steps ({})", flow.teardown_steps.len()))
                            .strong(),
                    );
                    if ui.small_button("+ Add Teardown Step").clicked() {
                        flow.teardown_steps.push(FlowLifecycleStep::new(
                            format!("Cleanup {}", flow.teardown_steps.len() + 1),
                            None,
                            true,
                        ));
                    }
                });
                render_lifecycle_step_list(
                    ui,
                    &mut flow.teardown_steps,
                    true,
                    &all_requests,
                    &req_map,
                    palette,
                );

                if let Some(ref prev) = teardown_preview {
                    if !prev.is_empty() {
                        egui::CollapsingHeader::new(
                            RichText::new("Teardown Dry-Run Preview (Zero Network Calls)")
                                .size(11.0)
                                .color(palette.text_secondary),
                        )
                        .id_salt("teardown_dry_run_preview")
                        .show(ui, |ui| {
                            for (name, method, url, destructive) in prev {
                                ui.label(
                                    RichText::new(format!(
                                        "{} [{method}] {url}{}",
                                        name,
                                        if *destructive { " [DESTRUCTIVE]" } else { "" }
                                    ))
                                    .size(10.5)
                                    .monospace()
                                    .color(if *destructive {
                                        palette.warning
                                    } else {
                                        palette.text_secondary
                                    }),
                                );
                            }
                        });
                    }
                }

                // 2. Iteration Runner Settings
                ui.add_space(12.0);
                ui.separator();
                ui.label(
                    RichText::new("Iteration & Batch Runner Settings")
                        .size(13.0)
                        .strong(),
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Iterations (1..=100):");
                    ui.add(
                        egui::DragValue::new(&mut flow.iteration_settings.iteration_count)
                            .range(1..=100),
                    );
                    ui.separator();
                    ui.label("Repeat max limit:");
                    ui.add(
                        egui::DragValue::new(&mut flow.iteration_settings.max_repeat_limit)
                            .range(1..=100),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label("Delay between iterations (ms):");
                    ui.add(
                        egui::DragValue::new(&mut flow.iteration_settings.iteration_delay_ms)
                            .range(0..=30_000)
                            .speed(100),
                    );
                });
                ui.checkbox(
                    &mut flow.iteration_settings.stop_on_iteration_failure,
                    "Stop batch on first failed iteration",
                );
                ui.horizontal(|ui| {
                    ui.label("Setup/Teardown scope:");
                    egui::ComboBox::from_id_salt("lifecycle_scope_pick")
                        .selected_text(flow.iteration_settings.lifecycle_scope.label())
                        .width(260.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut flow.iteration_settings.lifecycle_scope,
                                LifecycleScope::PerIteration,
                                LifecycleScope::PerIteration.label(),
                            );
                            ui.selectable_value(
                                &mut flow.iteration_settings.lifecycle_scope,
                                LifecycleScope::PerBatch,
                                LifecycleScope::PerBatch.label(),
                            );
                        });
                });

                // 3. Execution Settings & Retention
                ui.add_space(12.0);
                ui.separator();
                ui.label(
                    RichText::new("Execution, Retry & Report Retention")
                        .size(13.0)
                        .strong(),
                );
                ui.add_space(4.0);
                render_execution_settings(ui, &mut flow.settings, palette);

                // 4. Native Portability
                ui.add_space(12.0);
                ui.separator();
                ui.label(
                    RichText::new("Native Ruvia Flow Portability (.ruviaflow)")
                        .size(13.0)
                        .strong(),
                );
                ui.label(
                    RichText::new(
                        "Exports and imports Ruvia-native .ruviaflow packages only (secrets are always excluded by default).",
                    )
                    .size(11.0)
                    .color(palette.text_secondary),
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui.button("Export Flow (.ruviaflow)...").clicked() {
                        export_id = Some(flow.id.clone());
                    }
                    if ui.button("Import Flow (.ruviaflow)...").clicked() {
                        open_import = true;
                    }
                });
            }
        });

    if let Some(id) = export_id {
        app.open_flow_export_wizard(&id);
    }
    if open_import {
        app.open_flow_import_wizard();
    }
}

fn render_lifecycle_step_list(
    ui: &mut Ui,
    steps: &mut Vec<FlowLifecycleStep>,
    is_teardown: bool,
    all_requests: &[(String, String)],
    req_map: &std::collections::HashMap<String, crate::core::request::ApiRequest>,
    palette: ThemePalette,
) {
    let prefix = if is_teardown { "td" } else { "su" };
    let mut rm = None;
    for (idx, step) in steps.iter_mut().enumerate() {
        ui.push_id((prefix, idx), |ui| {
            egui::Frame::NONE
                .fill(palette.bg_surface)
                .stroke(Stroke::new(
                    1.0_f32,
                    if is_teardown && step.is_destructive {
                        palette.warning.gamma_multiply(0.6)
                    } else {
                        palette.border_subtle
                    },
                ))
                .corner_radius(CornerRadius::same(5))
                .inner_margin(egui::Margin::same(6))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut step.enabled, "");
                        ui.add(
                            egui::TextEdit::singleline(&mut step.name)
                                .hint_text("Step name")
                                .desired_width(140.0),
                        );
                        let cur_req = step
                            .request_id
                            .as_deref()
                            .and_then(|id| all_requests.iter().find(|(rid, _)| rid == id))
                            .map(|(_, l)| l.as_str())
                            .unwrap_or("(Custom Flow-only URL)");
                        egui::ComboBox::from_id_salt((prefix, "req", idx))
                            .selected_text(cur_req)
                            .width(190.0)
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(
                                        step.request_id.is_none(),
                                        "(Custom Flow-only URL)",
                                    )
                                    .clicked()
                                {
                                    step.request_id = None;
                                    step.cached_request_name.clear();
                                }
                                for (rid, lbl) in all_requests {
                                    if ui
                                        .selectable_label(
                                            step.request_id.as_deref() == Some(rid.as_str()),
                                            lbl,
                                        )
                                        .clicked()
                                    {
                                        step.request_id = Some(rid.clone());
                                        step.cached_request_name = lbl.clone();
                                    }
                                }
                            });
                        if is_teardown {
                            ui.checkbox(&mut step.is_destructive, "Destructive");
                        }
                        if icons::button(
                            ui,
                            Icon::Trash,
                            18.0,
                            palette.text_muted,
                            palette.danger_soft,
                            "Delete step",
                        )
                        .clicked()
                        {
                            rm = Some(idx);
                        }
                    });
                    if is_teardown {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Only run if variable created:")
                                    .size(10.5)
                                    .color(palette.text_muted),
                            );
                            let mut guard_var =
                                step.require_created_var.clone().unwrap_or_default();
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut guard_var)
                                        .font(egui::TextStyle::Monospace)
                                        .hint_text("e.g. created_user_id")
                                        .desired_width(160.0),
                                )
                                .changed()
                            {
                                step.require_created_var = if guard_var.trim().is_empty() {
                                    None
                                } else {
                                    Some(guard_var)
                                };
                            }
                        });
                    }
                    egui::CollapsingHeader::new(
                        RichText::new("Flow-Local Request / Header Overrides")
                            .size(10.5)
                            .color(palette.text_secondary),
                    )
                    .id_salt((prefix, "ov", &step.id))
                    .show(ui, |ui| {
                        let base = step.request_id.as_deref().and_then(|id| req_map.get(id));
                        render_request_overrides_editor(
                            ui,
                            &mut step.overrides,
                            base,
                            &step.id,
                            palette,
                        );
                    });
                });
            ui.add_space(4.0);
        });
    }
    if let Some(i) = rm {
        steps.remove(i);
    }
}

fn handle_flow_shortcuts(ctx: &egui::Context, app: &mut AppController) {
    let mut run = false;
    let mut save = false;
    let mut undo = false;
    let mut redo = false;
    let mut delete = false;
    let mut add_req = false;
    let mut fit = false;
    let mut zoom_in = false;
    let mut zoom_out = false;
    let mut tool_select = false;
    let mut tool_pan = false;

    let wants_kb = ctx.wants_keyboard_input();

    ctx.input_mut(|i| {
        if i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter) {
            run = true;
        }
        if i.consume_key(egui::Modifiers::COMMAND, egui::Key::S) {
            save = true;
        }
        if !wants_kb {
            if i.consume_key(
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                egui::Key::Z,
            ) || i.consume_key(egui::Modifiers::COMMAND, egui::Key::Y)
            {
                redo = true;
            } else if i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z) {
                undo = true;
            }
            if i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace) {
                delete = true;
            }
            if app.flow_ws.active_tab == FlowMainTab::Builder {
                if i.key_pressed(egui::Key::A) {
                    add_req = true;
                }
                if i.key_pressed(egui::Key::F)
                    || i.consume_key(egui::Modifiers::COMMAND, egui::Key::Num0)
                {
                    fit = true;
                }
                if i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals) {
                    zoom_in = true;
                }
                if i.key_pressed(egui::Key::Minus) {
                    zoom_out = true;
                }
                if i.key_pressed(egui::Key::V) {
                    tool_select = true;
                }
                if i.key_pressed(egui::Key::H) {
                    tool_pan = true;
                }
            }
        }
    });

    if run {
        app.request_run_active_flow(None, ctx);
    }
    if save {
        app.save_active_flow();
    }
    if undo && app.flow_ws.undo() {
        let ids = app.known_request_ids();
        app.flow_ws.revalidate(&ids);
    }
    if redo && app.flow_ws.redo() {
        let ids = app.known_request_ids();
        app.flow_ws.revalidate(&ids);
    }
    if delete {
        delete_selected_flow_item(app);
    }
    if add_req {
        let ids = app.known_request_ids();
        add_node_to_active_flow(app, "request", &ids);
    }
    if fit {
        app.flow_ws.request_fit_view = true;
    }
    if zoom_in {
        app.flow_ws.zoom = (app.flow_ws.zoom + 0.1).clamp(0.35, 2.0);
    }
    if zoom_out {
        app.flow_ws.zoom = (app.flow_ws.zoom - 0.1).clamp(0.35, 2.0);
    }
    if tool_select {
        app.flow_ws.canvas_tool = CanvasTool::Select;
    }
    if tool_pan {
        app.flow_ws.canvas_tool = CanvasTool::Pan;
    }
}
