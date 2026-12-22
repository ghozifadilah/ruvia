use chrono::Utc;
use egui::{vec2, Align, Color32, CornerRadius, Layout, RichText, Stroke, Ui};

use crate::app::state::ToastKind;
use crate::app::AppController;
use crate::mcp::tools::tool_definitions;
use crate::mcp::{generate_mcp_client_config, resolve_mcp_binary_path, MCP_PROTOCOL_VERSION};
use crate::settings::McpConfirmationPolicy;
use crate::ui::theme::ThemePalette;

/// Render the **Settings → Integrations → MCP** tab.
/// Returns `true` when any setting changed and should be persisted to SQLite.
pub fn render_integrations_tab(
    ui: &mut Ui,
    ctx: &egui::Context,
    app: &mut AppController,
    palette: ThemePalette,
) -> bool {
    let mut dirty = false;
    let mut copy_config: Option<String> = None;
    let mut refresh_logs = false;
    let mut clear_logs = false;

    let binary_path = resolve_mcp_binary_path();
    let binary_exists = binary_path.exists();
    let config_snippet = generate_mcp_client_config(&binary_path);

    let has_recent_activity = app
        .mcp_activity_log
        .first()
        .map(|entry| (Utc::now() - entry.timestamp).num_seconds().abs() <= 120)
        .unwrap_or(false);

    let (status_label, status_fg, status_bg) = if !app.settings.mcp.enabled {
        ("Disabled", palette.text_secondary, palette.bg_hover)
    } else if !binary_exists {
        ("Binary Missing", palette.danger, palette.danger_soft)
    } else if has_recent_activity {
        (
            "Active (recent activity)",
            palette.success,
            palette.success_soft,
        )
    } else {
        (
            "Ready (STDIO — launched on demand)",
            palette.success,
            palette.success_soft,
        )
    };

    egui::ScrollArea::vertical()
        .id_salt("mcp_settings_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // --- Overview & Lifecycle Card ---
            card_frame(palette).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Model Context Protocol (MCP)")
                            .size(13.5)
                            .strong()
                            .color(palette.text_primary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        pill(ui, status_label, status_fg, status_bg);
                    });
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Connect local AI clients to Ruvia over STDIO with no open TCP ports or cloud relay. \
                         AI clients spawn the `ruvia-mcp` helper process on demand; disabling MCP blocks all tool calls immediately.",
                    )
                    .size(11.5)
                    .color(palette.text_secondary),
                );
                ui.add_space(8.0);
                dirty |= ui
                    .checkbox(
                        &mut app.settings.mcp.enabled,
                        RichText::new("Enable local MCP integration (STDIO)").strong(),
                    )
                    .changed();
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("Transport: Local STDIO · MCP {MCP_PROTOCOL_VERSION}"))
                            .size(11.0)
                            .monospace()
                            .color(palette.text_muted),
                    );
                    ui.add_space(10.0);
                    pill(
                        ui,
                        "Secret Redaction: Always Enforced",
                        palette.success,
                        palette.success_soft,
                    );
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Command:")
                            .size(11.0)
                            .color(palette.text_muted),
                    );
                    ui.label(
                        RichText::new(binary_path.display().to_string())
                            .size(11.0)
                            .monospace()
                            .color(if binary_exists {
                                palette.text_primary
                            } else {
                                palette.danger
                            }),
                    );
                });
                if !binary_exists {
                    ui.add_space(4.0);
                    callout(
                        ui,
                        "Companion binary `ruvia-mcp` was not found next to the Ruvia executable. Build with `cargo build --release` to enable STDIO clients.",
                        palette.danger,
                        palette.danger_soft,
                    );
                }
            });

            ui.add_space(10.0);

            // --- Granular Permissions ---
            card_frame(palette).show(ui, |ui| {
                ui.label(
                    RichText::new("Granular Permissions")
                        .size(12.5)
                        .strong()
                        .color(palette.text_primary),
                );
                ui.add_space(2.0);
                ui.label(
                    RichText::new("Changes take effect on the very next tool call without restarting the AI client.")
                        .size(11.0)
                        .color(palette.text_muted),
                );
                ui.add_space(6.0);

                let perms = &mut app.settings.mcp.permissions;
                dirty |= ui
                    .checkbox(&mut perms.read, "Read — List workspaces, collections, folders, requests, environments (redacted), and history")
                    .changed();
                dirty |= ui
                    .checkbox(&mut perms.create, "Create — Create new folders and requests, duplicate requests, and import from cURL (never overwrites duplicate names)")
                    .changed();
                dirty |= ui
                    .checkbox(&mut perms.edit, "Edit — Update and move saved folders and requests by UUID across folders/collections")
                    .changed();
                dirty |= ui
                    .checkbox(&mut perms.execute, "Execute — Send saved or ephemeral HTTP requests, run collections, and cancel executions")
                    .changed();
                dirty |= ui
                    .checkbox(&mut perms.delete, "Delete — Delete saved folders and requests by UUID (always requires explicit confirmation)")
                    .changed();
            });

            ui.add_space(10.0);

            // --- Execution Confirmation Policy ---
            card_frame(palette).show(ui, |ui| {
                ui.label(
                    RichText::new("Execution Confirmation Policy")
                        .size(12.5)
                        .strong()
                        .color(palette.text_primary),
                );
                ui.add_space(4.0);
                egui::ComboBox::from_id_salt("mcp_confirm_policy")
                    .width(280.0)
                    .selected_text(app.settings.mcp.confirmation_policy.label())
                    .show_ui(ui, |ui| {
                        for policy in [
                            McpConfirmationPolicy::AlwaysAsk,
                            McpConfirmationPolicy::AllowSafeMethods,
                            McpConfirmationPolicy::AllowAll,
                        ] {
                            if ui
                                .selectable_value(
                                    &mut app.settings.mcp.confirmation_policy,
                                    policy,
                                    policy.label(),
                                )
                                .changed()
                            {
                                dirty = true;
                            }
                        }
                    });
                ui.add_space(4.0);
                match app.settings.mcp.confirmation_policy {
                    McpConfirmationPolicy::AlwaysAsk => {
                        ui.label(
                            RichText::new("Safest default: AI clients must obtain confirmation (`confirmed: true`) before sending any HTTP request.")
                                .size(11.0)
                                .color(palette.text_secondary),
                        );
                    }
                    McpConfirmationPolicy::AllowSafeMethods => {
                        ui.label(
                            RichText::new("Read-only GET, HEAD, and OPTIONS requests run automatically; POST, PUT, PATCH, DELETE, and custom methods require confirmation.")
                                .size(11.0)
                                .color(palette.text_secondary),
                        );
                    }
                    McpConfirmationPolicy::AllowAll => {
                        callout(
                            ui,
                            "Warning: All HTTP methods (including POST, PUT, PATCH, and DELETE) will execute without confirmation. Only use this in trusted local workflows.",
                            palette.warning,
                            palette.warning_soft,
                        );
                    }
                }
            });

            ui.add_space(10.0);

            // --- Network & Payload Safety ---
            card_frame(palette).show(ui, |ui| {
                ui.label(
                    RichText::new("Network & Payload Safety")
                        .size(12.5)
                        .strong()
                        .color(palette.text_primary),
                );
                ui.add_space(4.0);
                dirty |= ui
                    .checkbox(
                        &mut app.settings.mcp.allow_private_networks,
                        "Allow localhost & private network targets",
                    )
                    .changed();
                if app.settings.mcp.allow_private_networks {
                    ui.add_space(4.0);
                    callout(
                        ui,
                        "Warning: AI-initiated requests may now reach loopback (127.0.0.1 / ::1), RFC1918 LAN ranges, link-local, and metadata hosts. Redirect hops remain checked against this setting.",
                        palette.warning,
                        palette.warning_soft,
                    );
                } else {
                    ui.label(
                        RichText::new("Loopback, RFC1918 private networks, link-local, and cloud metadata addresses are blocked on initial requests and every redirect hop.")
                            .size(11.0)
                            .color(palette.text_muted),
                    );
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label("Max response preview (KB):");
                    let mut max_kb = (app.settings.mcp.max_response_bytes / 1024).max(1) as u32;
                    if ui
                        .add(egui::DragValue::new(&mut max_kb).range(1..=1024))
                        .changed()
                    {
                        app.settings.mcp.max_response_bytes = (max_kb as usize) * 1024;
                        dirty = true;
                    }
                    ui.add_space(12.0);
                    ui.label("Request timeout (ms):");
                    dirty |= ui
                        .add(
                            egui::DragValue::new(&mut app.settings.mcp.default_timeout_ms)
                                .range(500..=300_000)
                                .speed(250),
                        )
                        .changed();
                });
            });

            ui.add_space(10.0);

            // --- AI Client Config Snippet ---
            card_frame(palette).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("AI Client Configuration (Claude Desktop / Cursor / MCP)")
                            .size(12.5)
                            .strong()
                            .color(palette.text_primary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Copy Config JSON")
                                        .size(11.5)
                                        .color(palette.accent_fg),
                                )
                                .fill(palette.accent)
                                .stroke(Stroke::NONE),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            copy_config = Some(config_snippet.clone());
                        }
                    });
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Paste this entry into your MCP client configuration file (e.g. `claude_desktop_config.json` or `.cursor/mcp.json`).")
                        .size(11.0)
                        .color(palette.text_muted),
                );
                ui.add_space(6.0);
                let mut preview_buf = config_snippet.clone();
                ui.add(
                    egui::TextEdit::multiline(&mut preview_buf)
                        .font(egui::TextStyle::Monospace)
                        .desired_rows(6)
                        .desired_width(f32::INFINITY)
                        .interactive(false),
                );
            });

            ui.add_space(10.0);

            // --- Available Tools Catalog ---
            let tools = tool_definitions();
            egui::CollapsingHeader::new(
                RichText::new(format!("Available MCP Tools ({})", tools.len()))
                    .size(12.5)
                    .strong(),
            )
            .id_salt("mcp_tools_list")
            .default_open(false)
            .show(ui, |ui| {
                egui::Grid::new("mcp_tools_grid")
                    .num_columns(3)
                    .striped(true)
                    .spacing([10.0, 5.0])
                    .show(ui, |ui| {
                        for tool in &tools {
                            ui.label(
                                RichText::new(tool.name)
                                    .monospace()
                                    .size(11.0)
                                    .strong()
                                    .color(palette.text_primary),
                            );
                            pill(
                                ui,
                                tool.required_permission.label(),
                                palette.text_secondary,
                                palette.bg_hover,
                            );
                            ui.label(
                                RichText::new(tool.description)
                                    .size(11.0)
                                    .color(palette.text_secondary),
                            );
                            ui.end_row();
                        }
                    });
            });

            ui.add_space(10.0);

            // --- Diagnostics & Sanitized Activity Log ---
            card_frame(palette).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "Activity Log ({})",
                            app.mcp_activity_log.len()
                        ))
                        .size(12.5)
                        .strong()
                        .color(palette.text_primary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .small_button("Clear Log")
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            clear_logs = true;
                        }
                        if ui
                            .small_button("Refresh")
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            refresh_logs = true;
                        }
                    });
                });
                ui.add_space(2.0);
                ui.label(
                    RichText::new("All recorded summaries are redacted — secret values and sensitive tokens are never logged.")
                        .size(11.0)
                        .color(palette.text_muted),
                );
                ui.add_space(6.0);

                if app.mcp_activity_log.is_empty() {
                    ui.label(
                        RichText::new("No MCP activity recorded yet.")
                            .size(11.5)
                            .color(palette.text_secondary),
                    );
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("mcp_activity_scroll")
                        .max_height(180.0)
                        .show(ui, |ui| {
                            egui::Grid::new("mcp_activity_grid")
                                .num_columns(5)
                                .striped(true)
                                .spacing([10.0, 4.0])
                                .show(ui, |ui| {
                                    for entry in app.mcp_activity_log.iter().take(50) {
                                        let ts = entry.timestamp.format("%H:%M:%S").to_string();
                                        ui.label(
                                            RichText::new(ts)
                                                .monospace()
                                                .size(10.5)
                                                .color(palette.text_muted),
                                        );
                                        ui.label(
                                            RichText::new(&entry.tool_name)
                                                .monospace()
                                                .size(11.0)
                                                .color(palette.text_primary),
                                        );
                                        let (fg, bg) = match entry.status.as_str() {
                                            "OK" => (palette.success, palette.success_soft),
                                            "DENIED" => (palette.danger, palette.danger_soft),
                                            "CONFIRM" => (palette.warning, palette.warning_soft),
                                            "CANCELLED" => {
                                                (palette.text_secondary, palette.bg_hover)
                                            }
                                            _ => (palette.danger, palette.danger_soft),
                                        };
                                        pill(ui, &entry.status, fg, bg);
                                        ui.label(
                                            RichText::new(format!("{} ms", entry.duration_ms))
                                                .monospace()
                                                .size(10.5)
                                                .color(palette.text_muted),
                                        );
                                        ui.label(
                                            RichText::new(&entry.summary)
                                                .size(11.0)
                                                .color(palette.text_secondary),
                                        );
                                        ui.end_row();
                                    }
                                });
                        });
                }
            });
            ui.add_space(6.0);
        });

    if let Some(cfg) = copy_config {
        ctx.copy_text(cfg);
        app.toast("Copied MCP configuration JSON", ToastKind::Success);
    }
    if refresh_logs {
        app.refresh_mcp_activity_log();
    }
    if clear_logs {
        app.clear_mcp_activity_log();
    }

    dirty
}

fn card_frame(palette: ThemePalette) -> egui::Frame {
    egui::Frame::NONE
        .fill(palette.bg_surface)
        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(12, 10))
}

fn pill(ui: &mut Ui, label: &str, fg: Color32, bg: Color32) {
    egui::Frame::NONE
        .fill(bg)
        .corner_radius(CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(label).size(10.5).strong().color(fg));
        });
}

fn callout(ui: &mut Ui, text: &str, fg: Color32, bg: Color32) {
    egui::Frame::NONE
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, fg.gamma_multiply(0.35)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_min_width(vec2(ui.available_width(), 0.0).x);
            ui.label(RichText::new(text).size(11.0).color(fg));
        });
}
