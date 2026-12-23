use egui::{vec2, Align, CornerRadius, Layout, RichText, Stroke};

use crate::app::AppController;
use crate::core::flow::{
    preview_flow_export, FlowImportConflictPolicy, RequestDependencyAction,
    RUVIA_FLOW_PACKAGE_FORMAT, RUVIA_FLOW_PACKAGE_VERSION,
};
use crate::ui::icons::{self, Icon};
use crate::ui::theme::ThemePalette;

/// Native Ruvia `.ruviaflow` Export Wizard modal.
pub fn render_flow_export_wizard(
    ctx: &egui::Context,
    app: &mut AppController,
    palette: ThemePalette,
) {
    if !app.flow_ws.export_wizard.open {
        return;
    }
    let mut open = app.flow_ws.export_wizard.open;
    let mut close_clicked = false;
    let mut do_export = false;

    let flow_id = app.flow_ws.export_wizard.flow_id.clone();
    let flow = if app.flow_ws.active_flow_id.as_deref() == Some(flow_id.as_str()) {
        app.flow_ws.draft.clone()
    } else {
        app.flow_ws.flows.iter().find(|f| f.id == flow_id).cloned()
    };

    egui::Window::new("Export Ruvia Flow (.ruviaflow)")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_width(480.0)
        .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            let Some(ref flow) = flow else {
                ui.label("Flow not found.");
                return;
            };
            let preview = preview_flow_export(flow, &app.collections);

            ui.label(
                RichText::new(format!("Flow: {}", preview.flow_name))
                    .size(14.0)
                    .strong()
                    .color(palette.text_primary),
            );
            ui.label(
                RichText::new(format!(
                    "Native Package Format: {RUVIA_FLOW_PACKAGE_FORMAT} v{RUVIA_FLOW_PACKAGE_VERSION} (.ruviaflow)"
                ))
                .size(11.0)
                .monospace()
                .color(palette.text_secondary),
            );
            ui.add_space(8.0);

            egui::Frame::NONE
                .fill(palette.bg_surface)
                .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    ui.label(RichText::new("Included Structure").strong().size(11.5));
                    ui.label(
                        RichText::new(format!(
                            "• {} main node(s), {} setup step(s), {} teardown step(s), {} schema(s)",
                            preview.node_count,
                            preview.setup_count,
                            preview.teardown_count,
                            preview.schema_count
                        ))
                        .size(11.5)
                        .color(palette.text_secondary),
                    );
                    ui.label(
                        RichText::new(format!(
                            "• {} referenced saved request(s), {} dataset row(s) configured",
                            preview.referenced_request_count, preview.dataset_row_count
                        ))
                        .size(11.5)
                        .color(palette.text_secondary),
                    );
                });

            ui.add_space(6.0);
            egui::Frame::NONE
                .fill(palette.success_soft)
                .stroke(Stroke::new(1.0_f32, palette.success.gamma_multiply(0.5)))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("Always Excluded For Safety")
                            .strong()
                            .size(11.5)
                            .color(palette.success),
                    );
                    ui.label(
                        RichText::new(format!(
                            "Passwords, tokens, API keys, cookies, secret variables ({} secret definition(s) stripped), OS keys, runtime outputs, and run history.",
                            preview.excluded_secret_count
                        ))
                        .size(11.0)
                        .color(palette.text_secondary),
                    );
                });

            ui.add_space(8.0);
            ui.checkbox(
                &mut app.flow_ws.export_wizard.options.include_sanitized_requests,
                "Include sanitized copies of referenced saved requests (recommended for portability)",
            );
            ui.checkbox(
                &mut app.flow_ws.export_wizard.options.include_dataset,
                "Include test dataset rows (secret columns stripped)",
            );
            ui.checkbox(
                &mut app.flow_ws.export_wizard.options.include_environment_structure,
                "Include active environment variable names only (no values/secrets)",
            );

            if !preview.missing_request_refs.is_empty() {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    icons::inline(ui, Icon::Warning, 14.0, palette.warning);
                    ui.label(
                        RichText::new(format!(
                            "{} referenced request(s) are missing locally and cannot be bundled.",
                            preview.missing_request_refs.len()
                        ))
                        .size(11.0)
                        .color(palette.warning),
                    );
                });
            }

            if let Some(ref err) = app.flow_ws.export_wizard.error {
                ui.add_space(6.0);
                ui.label(RichText::new(err).size(11.5).color(palette.danger));
            }
            if let Some(ref ok) = app.flow_ws.export_wizard.status {
                ui.add_space(6.0);
                ui.label(RichText::new(ok).size(11.5).color(palette.success));
            }

            ui.add_space(10.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("Export .ruviaflow...")
                                .color(palette.accent_fg)
                                .strong(),
                        )
                        .fill(palette.accent)
                        .stroke(Stroke::NONE),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    do_export = true;
                }
                if ui.button("Close").clicked() {
                    close_clicked = true;
                }
            });
        });

    if close_clicked {
        open = false;
    }
    app.flow_ws.export_wizard.open = open;
    if do_export {
        app.execute_flow_export_wizard();
    }
}

/// Native Ruvia `.ruviaflow` Import Wizard modal.
pub fn render_flow_import_wizard(
    ctx: &egui::Context,
    app: &mut AppController,
    palette: ThemePalette,
) {
    if !app.flow_ws.import_wizard.open {
        return;
    }
    let mut open = app.flow_ws.import_wizard.open;
    let mut close_clicked = false;
    let mut pick_file = false;
    let mut do_import = false;

    let collections_list: Vec<(String, String)> = app
        .collections
        .iter()
        .map(|c| (c.collection.id.clone(), c.collection.name.clone()))
        .collect();
    let local_requests: Vec<(String, String)> = app
        .collections
        .iter()
        .flat_map(|c| {
            c.requests
                .iter()
                .map(|r| (r.id.clone(), format!("[{}] {}", r.method.as_str(), r.name)))
        })
        .collect();

    egui::Window::new("Import Ruvia Flow (.ruviaflow)")
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_width(540.0)
        .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.label(
                RichText::new(
                    "Native Ruvia Flow (.ruviaflow) packages only. Never executes requests or scripts during import.",
                )
                .size(11.5)
                .color(palette.text_secondary),
            );
            ui.add_space(6.0);

            ui.horizontal(|ui| {
                if ui
                    .button("Select .ruviaflow File...")
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    pick_file = true;
                }
                if !app.flow_ws.import_wizard.file_path.is_empty() {
                    ui.label(
                        RichText::new(&app.flow_ws.import_wizard.file_path)
                            .size(11.0)
                            .monospace()
                            .color(palette.text_secondary),
                    );
                }
            });

            if let Some(ref err) = app.flow_ws.import_wizard.error {
                ui.add_space(8.0);
                egui::Frame::NONE
                    .fill(palette.danger_soft)
                    .stroke(Stroke::new(1.0_f32, palette.danger))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.label(RichText::new(err).size(11.5).color(palette.danger));
                    });
            }

            if let Some(ref insp) = app.flow_ws.import_wizard.inspection {
                ui.add_space(8.0);
                egui::Frame::NONE
                    .fill(palette.bg_surface)
                    .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(&insp.package.flow.name)
                                .size(13.5)
                                .strong()
                                .color(palette.text_primary),
                        );
                        if !insp.package.flow.description.is_empty() {
                            ui.label(
                                RichText::new(&insp.package.flow.description)
                                    .size(11.0)
                                    .color(palette.text_secondary),
                            );
                        }
                        ui.label(
                            RichText::new(format!(
                                "Format: {} v{} · Ruvia {} · {} nodes · {} setup · {} teardown · {} schemas · {} bundled requests",
                                insp.package.format,
                                insp.package.format_version,
                                insp.package.exported_by.version,
                                insp.package.flow.nodes.len(),
                                insp.package.flow.setup_steps.len(),
                                insp.package.flow.teardown_steps.len(),
                                insp.package.flow.schemas.len(),
                                insp.package.dependencies.requests.len()
                            ))
                            .size(10.5)
                            .monospace()
                            .color(palette.text_muted),
                        );
                    });

                if !insp.security_warnings.is_empty() || !insp.schema_warnings.is_empty() {
                    ui.add_space(6.0);
                    for w in insp
                        .security_warnings
                        .iter()
                        .chain(insp.schema_warnings.iter())
                    {
                        ui.label(
                            RichText::new(format!("Warning: {w}"))
                                .size(11.0)
                                .color(palette.warning),
                        );
                    }
                }

                ui.add_space(8.0);
                // Name & Conflict Resolution
                ui.horizontal(|ui| {
                    ui.label("Import Flow Name:");
                    let mut name_buf = app
                        .flow_ws
                        .import_wizard
                        .options
                        .override_name
                        .clone()
                        .unwrap_or_else(|| insp.package.flow.name.clone());
                    if ui
                        .add(egui::TextEdit::singleline(&mut name_buf).desired_width(240.0))
                        .changed()
                    {
                        app.flow_ws.import_wizard.options.override_name = Some(name_buf);
                    }
                });
                if insp.has_name_conflict {
                    ui.label(
                        RichText::new("Name conflict detected: default imports as a safe unique copy with remapped UUIDs.")
                            .size(11.0)
                            .color(palette.warning),
                    );
                }
                ui.horizontal(|ui| {
                    ui.selectable_value(
                        &mut app.flow_ws.import_wizard.options.conflict_policy,
                        FlowImportConflictPolicy::CreateUniqueCopy,
                        "Create New Copy (Remap UUIDs — Recommended)",
                    );
                });

                // Target collection for imported sanitized requests
                if !insp.package.dependencies.requests.is_empty() {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label("Import bundled requests into:");
                        let cur_col = app
                            .flow_ws
                            .import_wizard
                            .options
                            .target_collection_id
                            .as_deref()
                            .and_then(|id| collections_list.iter().find(|(cid, _)| cid == id))
                            .map(|(_, n)| n.as_str())
                            .unwrap_or("New 'Imported Flow Requests' collection");
                        egui::ComboBox::from_id_salt("import_flow_target_col")
                            .selected_text(cur_col)
                            .width(220.0)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut app.flow_ws.import_wizard.options.target_collection_id,
                                    None,
                                    "New 'Imported Flow Requests' collection",
                                );
                                for (cid, cname) in &collections_list {
                                    ui.selectable_value(
                                        &mut app.flow_ws.import_wizard.options.target_collection_id,
                                        Some(cid.clone()),
                                        cname,
                                    );
                                }
                            });
                    });
                }

                // Request dependency mapping
                if !insp.referenced_request_ids.is_empty() {
                    ui.add_space(6.0);
                    ui.label(RichText::new("Request Dependency Mapping").strong().size(11.5));
                    egui::ScrollArea::vertical()
                        .id_salt("import_dep_map_scroll")
                        .max_height(140.0)
                        .show(ui, |ui| {
                            for (orig_id, label) in &insp.referenced_request_ids {
                                let has_bundled = insp.bundled_request_ids.contains(orig_id);
                                let cur_action = app
                                    .flow_ws
                                    .import_wizard
                                    .options
                                    .request_mappings
                                    .get(orig_id)
                                    .cloned()
                                    .unwrap_or(if has_bundled {
                                        RequestDependencyAction::ImportSanitizedCopy
                                    } else {
                                        RequestDependencyAction::LeaveUnbound
                                    });
                                let sel_txt = match &cur_action {
                                    RequestDependencyAction::ImportSanitizedCopy => {
                                        "Import sanitized copy".to_string()
                                    }
                                    RequestDependencyAction::LeaveUnbound => {
                                        "Leave unbound".to_string()
                                    }
                                    RequestDependencyAction::MapToExisting(rid) => local_requests
                                        .iter()
                                        .find(|(id, _)| id == rid)
                                        .map(|(_, n)| format!("Map -> {n}"))
                                        .unwrap_or_else(|| "Map to existing".to_string()),
                                };
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(label).size(11.0));
                                    let mut next = cur_action;
                                    egui::ComboBox::from_id_salt(("dep_map", orig_id))
                                        .selected_text(sel_txt)
                                        .width(230.0)
                                        .show_ui(ui, |ui| {
                                            if has_bundled {
                                                ui.selectable_value(
                                                    &mut next,
                                                    RequestDependencyAction::ImportSanitizedCopy,
                                                    "Import sanitized copy",
                                                );
                                            }
                                            ui.selectable_value(
                                                &mut next,
                                                RequestDependencyAction::LeaveUnbound,
                                                "Leave unbound",
                                            );
                                            for (rid, rlbl) in &local_requests {
                                                ui.selectable_value(
                                                    &mut next,
                                                    RequestDependencyAction::MapToExisting(
                                                        rid.clone(),
                                                    ),
                                                    format!("Map -> {rlbl}"),
                                                );
                                            }
                                        });
                                    app.flow_ws
                                        .import_wizard
                                        .options
                                        .request_mappings
                                        .insert(orig_id.clone(), next);
                                });
                            }
                        });
                }

                ui.add_space(10.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Confirm Import")
                                    .color(palette.accent_fg)
                                    .strong(),
                            )
                            .fill(palette.accent)
                            .stroke(Stroke::NONE),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        do_import = true;
                    }
                    if ui.button("Cancel").clicked() {
                        close_clicked = true;
                    }
                });
            }
        });

    if close_clicked {
        open = false;
    }
    app.flow_ws.import_wizard.open = open;
    if pick_file {
        app.pick_ruviaflow_file_for_wizard();
    }
    if do_import {
        app.confirm_ruviaflow_import_wizard();
    }
}
