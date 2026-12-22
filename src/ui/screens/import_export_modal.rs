use egui::{vec2, Align, CornerRadius, Layout, RichText, Stroke, Ui};

use crate::app::state::{ExportScopeKind, ImportTab, ToastKind};
use crate::app::AppController;
use crate::core::import_export::ExportFormat;
use crate::ui::icons::{self, Icon};
use crate::ui::theme::ThemePalette;

pub fn render_import_modal(ctx: &egui::Context, app: &mut AppController, palette: ThemePalette) {
    if !app.import_modal.open {
        return;
    }

    let mut open = app.import_modal.open;
    let mut pick_file_now = false;
    let mut run_paste_preview = false;
    let mut reparse_file = false;
    let mut commit_now = false;

    egui::Window::new("Import APIs & Archives")
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_width(600.0)
        .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.label(
                RichText::new("Supports .har (Insomnia/browser), Postman v2.1, Postman Environment, OpenAPI 3.0/3.1 JSON/YAML, cURL, and native backups.")
                    .size(12.0)
                    .color(palette.text_secondary),
            );
            ui.add_space(10.0);

            ui.horizontal(|ui| {
                ui.selectable_value(&mut app.import_modal.active_tab, ImportTab::File, "From File");
                ui.selectable_value(&mut app.import_modal.active_tab, ImportTab::Paste, "Paste Content");
            });
            ui.separator();
            ui.add_space(6.0);

            // Common import options
            ui.horizontal(|ui| {
                ui.label(RichText::new("Workspace:").color(palette.text_secondary));
                let ws_name = app
                    .workspaces
                    .iter()
                    .find(|w| w.id == app.import_modal.target_workspace_id)
                    .map(|w| w.name.as_str())
                    .unwrap_or("Default");
                egui::ComboBox::from_id_salt("import_ws_select")
                    .selected_text(ws_name)
                    .show_ui(ui, |ui| {
                        for w in &app.workspaces {
                            ui.selectable_value(
                                &mut app.import_modal.target_workspace_id,
                                w.id.clone(),
                                &w.name,
                            );
                        }
                    });

                ui.add_space(12.0);
                if ui
                    .checkbox(
                        &mut app.import_modal.group_har_by_host,
                        "Group HAR entries by host into folders",
                    )
                    .changed()
                    && !app.import_modal.file_path.is_empty()
                {
                    reparse_file = true;
                }
            });

            ui.horizontal(|ui| {
                ui.label(RichText::new("Collection name override:").color(palette.text_secondary));
                ui.add(
                    egui::TextEdit::singleline(&mut app.import_modal.collection_name_override)
                        .hint_text("Leave blank to use filename / spec title")
                        .desired_width(260.0),
                );
            });

            ui.add_space(10.0);

            match app.import_modal.active_tab {
                ImportTab::File => {
                    ui.horizontal(|ui| {
                        let btn = ui.add(
                            egui::Button::new(
                                RichText::new("Choose File (.har, .json, .yaml, .txt)")
                                    .color(palette.accent_fg)
                                    .strong(),
                            )
                            .fill(palette.accent)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(6)),
                        );
                        if btn.clicked() {
                            pick_file_now = true;
                        }
                        if !app.import_modal.file_path.is_empty() && ui.button("Re-parse").clicked() {
                            reparse_file = true;
                        }
                    });
                    if !app.import_modal.file_path.is_empty() {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(&app.import_modal.file_path)
                                .size(11.5)
                                .monospace()
                                .color(palette.text_secondary),
                        );
                    }
                }
                ImportTab::Paste => {
                    ui.add(
                        egui::TextEdit::multiline(&mut app.import_modal.pasted_content)
                            .font(egui::TextStyle::Monospace)
                            .hint_text("Paste a cURL command, HAR JSON, Postman JSON, or OpenAPI YAML/JSON...")
                            .desired_width(f32::INFINITY)
                            .desired_rows(8),
                    );
                    ui.add_space(6.0);
                    if ui.button("Analyze & Preview").clicked() {
                        run_paste_preview = true;
                    }
                }
            }

            if app.import_modal.is_parsing {
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Parsing file in background (large HAR archives remain non-blocking)...");
                });
            }

            if let Some(ref err) = app.import_modal.error {
                ui.add_space(10.0);
                egui::Frame::NONE
                    .fill(palette.danger_soft)
                    .stroke(Stroke::new(1.0_f32, palette.danger))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        ui.label(RichText::new(err).color(palette.danger));
                    });
            }

            if let Some(ref msg) = app.import_modal.completion_message {
                ui.add_space(10.0);
                egui::Frame::NONE
                    .fill(palette.success_soft)
                    .stroke(Stroke::new(1.0_f32, palette.success))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            icons::inline(ui, Icon::Check, 15.0, palette.success);
                            ui.label(RichText::new(msg).color(palette.success).strong());
                        });
                    });
            }

            if let Some(ref preview) = app.import_modal.preview {
                ui.add_space(12.0);
                egui::Frame::NONE
                    .fill(palette.bg_canvas)
                    .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Detected:")
                                    .size(12.0)
                                    .color(palette.text_secondary),
                            );
                            ui.label(
                                RichText::new(preview.detected_format.label())
                                    .size(12.5)
                                    .strong()
                                    .color(palette.accent),
                            );
                        });
                        ui.label(
                            RichText::new(&preview.source_summary)
                                .size(12.0)
                                .color(palette.text_primary),
                        );
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            stat_chip(ui, "Collections", preview.collections.len(), palette);
                            stat_chip(ui, "Folders", preview.total_folders(), palette);
                            stat_chip(ui, "Requests", preview.total_requests(), palette);
                            stat_chip(ui, "Envs", preview.environments.len(), palette);
                        });

                        // Sample preview of first few requests
                        if let Some(first_col) = preview.collections.first() {
                            if !first_col.requests.is_empty() {
                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new("Sample entries:")
                                        .size(11.0)
                                        .color(palette.text_muted),
                                );
                                for r in first_col.requests.iter().take(5) {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(r.method.short_label())
                                                .monospace()
                                                .size(10.5)
                                                .strong()
                                                .color(palette.method_color(&r.method)),
                                        );
                                        ui.label(
                                            RichText::new(&r.name)
                                                .size(11.5)
                                                .color(palette.text_primary),
                                        );
                                        ui.label(
                                            RichText::new(&r.url)
                                                .size(11.0)
                                                .monospace()
                                                .color(palette.text_muted),
                                        );
                                    });
                                }
                                if first_col.requests.len() > 5 {
                                    ui.label(
                                        RichText::new(format!(
                                            "...and {} more request(s)",
                                            first_col.requests.len() - 5
                                        ))
                                        .size(11.0)
                                        .color(palette.text_muted),
                                    );
                                }
                            }
                        }

                        if !preview.warnings.is_empty() {
                            ui.add_space(8.0);
                            for w in &preview.warnings {
                                ui.horizontal(|ui| {
                                    icons::inline(ui, Icon::Warning, 12.0, palette.warning);
                                    ui.label(RichText::new(w).size(11.0).color(palette.warning));
                                });
                            }
                        }
                    });

                ui.add_space(10.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Import Now").strong().color(palette.accent_fg),
                            )
                            .fill(palette.success)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(6)),
                        )
                        .clicked()
                    {
                        commit_now = true;
                    }
                    ui.label(
                        RichText::new("Imports transactionally — never overwrites existing items.")
                            .size(11.0)
                            .color(palette.text_muted),
                    );
                });
            }
        });

    app.import_modal.open = open;

    if pick_file_now {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter(
                "Supported API files",
                &["har", "json", "yaml", "yml", "txt"],
            )
            .add_filter("HAR Archives", &["har"])
            .add_filter("All files", &["*"])
            .pick_file()
        {
            app.start_import_preview_file(path, ctx);
        }
    } else if reparse_file {
        let path = std::path::PathBuf::from(app.import_modal.file_path.clone());
        if path.exists() {
            app.start_import_preview_file(path, ctx);
        }
    }
    if run_paste_preview {
        app.start_import_preview_paste(ctx);
    }
    if commit_now {
        app.commit_import();
    }
}

fn stat_chip(ui: &mut Ui, label: &str, count: usize, palette: ThemePalette) {
    egui::Frame::NONE
        .fill(palette.bg_surface)
        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.label(
                RichText::new(format!("{count} {label}"))
                    .size(11.0)
                    .monospace()
                    .color(palette.text_primary),
            );
        });
}

pub fn render_export_modal(ctx: &egui::Context, app: &mut AppController, palette: ThemePalette) {
    if !app.export_modal.open {
        return;
    }
    let mut open = app.export_modal.open;
    let mut scope_changed = false;
    let mut do_export = false;

    egui::Window::new("Export Data")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_width(480.0)
        .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Format:").color(palette.text_secondary));
                egui::ComboBox::from_id_salt("export_format_select")
                    .selected_text(app.export_modal.format.label())
                    .width(280.0)
                    .show_ui(ui, |ui| {
                        for fmt in [
                            ExportFormat::NativeBackup,
                            ExportFormat::PostmanCollectionV21,
                            ExportFormat::Har,
                            ExportFormat::OpenApiJson,
                            ExportFormat::OpenApiYaml,
                            ExportFormat::PostmanEnvironment,
                            ExportFormat::Curl,
                        ] {
                            if ui
                                .selectable_value(&mut app.export_modal.format, fmt, fmt.label())
                                .clicked()
                            {
                                app.export_modal.scope_kind = match fmt {
                                    ExportFormat::NativeBackup => ExportScopeKind::Workspace,
                                    ExportFormat::PostmanEnvironment => {
                                        ExportScopeKind::Environment
                                    }
                                    ExportFormat::Curl => ExportScopeKind::ActiveRequest,
                                    _ => ExportScopeKind::Collection,
                                };
                                scope_changed = true;
                            }
                        }
                    });
            });

            ui.add_space(6.0);
            if matches!(app.export_modal.scope_kind, ExportScopeKind::Collection) {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Collection:").color(palette.text_secondary));
                    let sel_name = app
                        .export_modal
                        .scope_collection_id
                        .as_deref()
                        .and_then(|id| app.collections.iter().find(|c| c.collection.id == id))
                        .map(|c| c.collection.name.as_str())
                        .unwrap_or("Select collection...");
                    egui::ComboBox::from_id_salt("export_col_select")
                        .selected_text(sel_name)
                        .width(260.0)
                        .show_ui(ui, |ui| {
                            for c in &app.collections {
                                if ui
                                    .selectable_value(
                                        &mut app.export_modal.scope_collection_id,
                                        Some(c.collection.id.clone()),
                                        &c.collection.name,
                                    )
                                    .clicked()
                                {
                                    scope_changed = true;
                                }
                            }
                        });
                });
            } else if matches!(app.export_modal.scope_kind, ExportScopeKind::Environment) {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Environment:").color(palette.text_secondary));
                    let sel_name = app
                        .export_modal
                        .scope_env_id
                        .as_deref()
                        .and_then(|id| app.environments.iter().find(|e| e.id == id))
                        .map(|e| e.name.as_str())
                        .unwrap_or("Select environment...");
                    egui::ComboBox::from_id_salt("export_env_select")
                        .selected_text(sel_name)
                        .width(260.0)
                        .show_ui(ui, |ui| {
                            for e in &app.environments {
                                if ui
                                    .selectable_value(
                                        &mut app.export_modal.scope_env_id,
                                        Some(e.id.clone()),
                                        &e.name,
                                    )
                                    .clicked()
                                {
                                    scope_changed = true;
                                }
                            }
                        });
                });
            }

            ui.add_space(10.0);
            if app.export_modal.detected_secret_count > 0 {
                egui::Frame::NONE
                    .fill(palette.warning_soft)
                    .stroke(Stroke::new(1.0_f32, palette.warning))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(format!(
                                "Detected {} secret value(s) in this export scope.",
                                app.export_modal.detected_secret_count
                            ))
                            .size(12.0)
                            .color(palette.warning),
                        );
                    });
            }
            ui.checkbox(
                &mut app.export_modal.redact_secrets,
                "Redact secrets & sensitive headers (recommended)",
            );

            if let Some(ref err) = app.export_modal.error {
                ui.add_space(6.0);
                ui.label(RichText::new(err).color(palette.danger));
            }
            if let Some(ref msg) = app.export_modal.status_message {
                ui.add_space(6.0);
                ui.label(RichText::new(msg).color(palette.success));
            }

            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("Export to File...")
                                .color(palette.accent_fg)
                                .strong(),
                        )
                        .fill(palette.accent)
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(6)),
                    )
                    .clicked()
                {
                    do_export = true;
                }
            });
        });

    app.export_modal.open = open;

    if scope_changed {
        app.refresh_export_secret_count();
    }
    if do_export {
        match app.build_export_payload() {
            Ok((content, suggested)) => {
                let ext = app.export_modal.format.extension();
                if let Some(path) = rfd::FileDialog::new()
                    .set_file_name(&suggested)
                    .add_filter("Export file", &[ext])
                    .save_file()
                {
                    match std::fs::write(&path, content.as_bytes()) {
                        Ok(()) => {
                            let msg = format!("Exported to {}", path.display());
                            app.export_modal.status_message = Some(msg.clone());
                            app.export_modal.error = None;
                            app.toast(msg, ToastKind::Success);
                        }
                        Err(e) => {
                            app.export_modal.error = Some(format!("Failed to write file: {e}"));
                        }
                    }
                }
            }
            Err(e) => {
                app.export_modal.error = Some(e);
            }
        }
    }
}
