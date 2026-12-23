use egui::{Align, CornerRadius, Layout, RichText, Stroke, Ui};
use serde_json::Value;

use crate::app::flow_state::{FlowBottomTab, FlowResponseDetailTab, FlowResponseViewMode};
use crate::app::state::ToastKind;
use crate::app::AppController;
use crate::config::SYNTAX_HIGHLIGHT_MAX_BYTES;
use crate::core::flow::{
    AssertionState, ExtractionSource, FlowDebugCommand, FlowLogLevel, FlowRunStatus, NodeAssertion,
    NodeExecutionResult, NodeExecutionStatus,
};
use crate::core::response::format_size;
use crate::ui::screens::flow_canvas::status_color;
use crate::ui::syntax::highlight_json_job;
use crate::ui::theme::ThemePalette;

#[derive(Default)]
struct ResponseQuickActions {
    copy_text: Option<String>,
    extract: Option<(String, ExtractionSource, String, String)>,
    add_assert: Option<(String, NodeAssertion)>,
}

pub fn render_flow_bottom_panel(
    ui: &mut Ui,
    ctx: &egui::Context,
    app: &mut AppController,
    palette: ThemePalette,
) {
    let mut rerun_full = false;
    let mut rerun_failed_node: Option<String> = None;
    let mut clear_result = false;
    let mut quick_actions = ResponseQuickActions::default();
    let mut debug_cmd: Option<FlowDebugCommand> = None;
    let mut inspect_report_id: Option<String> = None;
    let mut delete_report_id: Option<String> = None;
    let mut clear_reports = false;
    let mut load_compare = false;

    // Header bar for Bottom Panel
    ui.horizontal(|ui| {
        for tab in FlowBottomTab::ALL {
            let lbl = match (tab, app.flow_ws.current_run.as_ref()) {
                (FlowBottomTab::Debugger, _) if app.flow_ws.paused_snapshot.is_some() => {
                    "Debugger (PAUSED)".to_string()
                }
                (FlowBottomTab::Console, Some(r)) if !r.console.is_empty() => {
                    format!("Console ({})", r.console.len())
                }
                (FlowBottomTab::Logs, Some(r)) if !r.logs.is_empty() => {
                    format!("Logs ({})", r.logs.len())
                }
                (FlowBottomTab::Reports, _) if !app.flow_ws.run_history.is_empty() => {
                    format!("Reports ({})", app.flow_ws.run_history.len())
                }
                _ => tab.label().to_string(),
            };
            ui.selectable_value(&mut app.flow_ws.bottom_tab, tab, lbl);
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .small_button("Hide")
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                app.flow_ws.bottom_open = false;
            }
            if !app.flow_ws.is_running && app.flow_ws.current_run.is_some() {
                if ui
                    .small_button("Clear")
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    clear_result = true;
                }
                if ui
                    .small_button("Re-run Flow")
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    rerun_full = true;
                }
                if let Some(failed_id) = app.flow_ws.current_run.as_ref().and_then(|r| {
                    r.node_results
                        .iter()
                        .find(|n| {
                            n.status == NodeExecutionStatus::Failed && n.node_kind == "Request"
                        })
                        .map(|n| n.node_id.clone())
                }) {
                    if ui
                        .small_button("Re-run Failed")
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        rerun_failed_node = Some(failed_id);
                    }
                }
            }
        });
    });
    ui.separator();

    match app.flow_ws.bottom_tab {
        FlowBottomTab::Debugger => {
            render_debugger_tab(
                ui,
                app,
                &mut debug_cmd,
                &mut quick_actions.copy_text,
                palette,
            );
        }
        FlowBottomTab::Reports => {
            render_reports_tab(
                ui,
                app,
                &mut inspect_report_id,
                &mut delete_report_id,
                &mut clear_reports,
                &mut load_compare,
                palette,
            );
        }
        FlowBottomTab::RunResult => {
            let Some(run) = app.flow_ws.current_run.clone() else {
                ui.vertical_centered(|ui| {
                    ui.add_space(28.0);
                    ui.label(
                        RichText::new(
                            "No flow run yet. Press Run (Ctrl+Enter) or Debug to execute this flow.",
                        )
                        .size(12.0)
                        .color(palette.text_secondary),
                    );
                });
                return;
            };

            let status_col = run_status_color(run.status, palette);
            ui.horizontal_wrapped(|ui| {
                egui::Frame::NONE
                    .fill(status_col.linear_multiply(if palette.is_dark { 0.2 } else { 0.14 }))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(egui::Margin::symmetric(6, 2))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(format!("Flow: {}", run.status.label().to_uppercase()))
                                .size(11.0)
                                .monospace()
                                .strong()
                                .color(status_col),
                        );
                    });

                ui.label(
                    RichText::new(format!(
                        "Nodes: {} pass · {} fail · {} skip",
                        run.passed_nodes, run.failed_nodes, run.skipped_nodes
                    ))
                    .size(11.5)
                    .color(palette.text_primary),
                );
                ui.separator();
                ui.label(
                    RichText::new(format!(
                        "Assertions: {} pass · {} fail",
                        run.passed_assertions, run.failed_assertions
                    ))
                    .size(11.5)
                    .color(if run.failed_assertions > 0 {
                        palette.danger
                    } else {
                        palette.text_secondary
                    }),
                );
                if run.schema_failures > 0 {
                    ui.label(
                        RichText::new(format!("Schema Fail: {}", run.schema_failures))
                            .size(11.0)
                            .strong()
                            .color(palette.danger),
                    );
                }
                if run.performance_failures > 0 {
                    ui.label(
                        RichText::new(format!("Perf Fail: {}", run.performance_failures))
                            .size(11.0)
                            .strong()
                            .color(palette.warning),
                    );
                }
                if run.teardown_failed_count > 0 {
                    ui.label(
                        RichText::new(format!("Teardown Fail: {}", run.teardown_failed_count))
                            .size(11.0)
                            .strong()
                            .color(palette.warning),
                    );
                }
                ui.separator();
                ui.label(
                    RichText::new(format!("HTTP 2xx: {}", run.http_success_count))
                        .size(11.5)
                        .monospace()
                        .color(palette.text_secondary),
                );
                ui.separator();
                ui.label(
                    RichText::new(format!(
                        "{} ms · {} · {}",
                        run.total_duration_ms,
                        run.trigger_type.label(),
                        run.started_at.format("%H:%M:%S")
                    ))
                    .size(11.0)
                    .monospace()
                    .color(palette.text_muted),
                );
                if let Some(ref ilbl) = run.iteration_label {
                    ui.separator();
                    ui.label(
                        RichText::new(ilbl)
                            .size(11.0)
                            .strong()
                            .color(palette.accent),
                    );
                }
                if let Some(ref env) = run.environment_name {
                    ui.separator();
                    ui.label(
                        RichText::new(format!("Env: {env}"))
                            .size(11.0)
                            .color(palette.text_secondary),
                    );
                }
            });

            if let Some(ref err_summary) = run.error_summary {
                ui.label(RichText::new(err_summary).size(11.0).color(palette.danger));
            }
            ui.add_space(4.0);

            // Split: left per-node/setup/teardown/iterations list, right response inspector
            let avail = ui.available_rect_before_wrap();
            let list_w = (avail.width() * 0.34).clamp(190.0, 320.0);
            let left_rect =
                egui::Rect::from_min_size(avail.min, egui::vec2(list_w, avail.height()));
            let right_rect = egui::Rect::from_min_max(
                egui::pos2(left_rect.right() + 8.0, avail.top()),
                avail.max,
            );

            let mut left_ui = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("flow_res_nodes_pane")
                    .max_rect(left_rect)
                    .layout(Layout::top_down(Align::Min)),
            );
            left_ui.set_clip_rect(left_rect);
            egui::ScrollArea::vertical()
                .id_salt("flow_res_nodes_scroll")
                .auto_shrink([false, false])
                .show(&mut left_ui, |ui| {
                    if !run.iterations.is_empty() {
                        ui.label(
                            RichText::new(format!("ITERATIONS ({})", run.iterations.len()))
                                .size(10.0)
                                .monospace()
                                .color(palette.text_muted),
                        );
                        for it in &run.iterations {
                            let col = run_status_color(it.status, palette);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(it.status.label())
                                        .size(9.5)
                                        .monospace()
                                        .strong()
                                        .color(col),
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "{} ({}ms · {}p/{}f)",
                                        it.label,
                                        it.total_duration_ms,
                                        it.passed_nodes,
                                        it.failed_nodes
                                    ))
                                    .size(10.5)
                                    .color(palette.text_primary),
                                );
                            });
                        }
                        ui.separator();
                    }

                    if !run.setup_results.is_empty() {
                        ui.label(
                            RichText::new("SETUP")
                                .size(10.0)
                                .monospace()
                                .color(palette.text_muted),
                        );
                        for nr in &run.setup_results {
                            render_node_result_row(
                                ui,
                                nr,
                                &mut app.flow_ws.selected_result_node_id,
                                palette,
                            );
                        }
                        ui.separator();
                    }

                    ui.label(
                        RichText::new("MAIN FLOW")
                            .size(10.0)
                            .monospace()
                            .color(palette.text_muted),
                    );
                    for nr in &run.node_results {
                        render_node_result_row(
                            ui,
                            nr,
                            &mut app.flow_ws.selected_result_node_id,
                            palette,
                        );
                    }

                    if !run.teardown_results.is_empty() {
                        ui.separator();
                        ui.label(
                            RichText::new("TEARDOWN")
                                .size(10.0)
                                .monospace()
                                .color(palette.text_muted),
                        );
                        for nr in &run.teardown_results {
                            render_node_result_row(
                                ui,
                                nr,
                                &mut app.flow_ws.selected_result_node_id,
                                palette,
                            );
                        }
                    }

                    if !run.flow_assertions.is_empty() {
                        ui.separator();
                        ui.label(
                            RichText::new("FLOW ASSERTIONS")
                                .size(10.0)
                                .monospace()
                                .color(palette.text_muted),
                        );
                        for fa in &run.flow_assertions {
                            let col = assertion_color(fa.state, palette);
                            ui.label(
                                RichText::new(format!(
                                    "[{}|{}] {} ({})",
                                    fa.state.label(),
                                    fa.category.label(),
                                    fa.label,
                                    fa.actual
                                ))
                                .size(10.5)
                                .color(col),
                            );
                        }
                    }
                });

            ui.painter().line_segment(
                [
                    egui::pos2(left_rect.right() + 4.0, avail.top()),
                    egui::pos2(left_rect.right() + 4.0, avail.bottom()),
                ],
                Stroke::new(1.0_f32, palette.border_subtle),
            );

            if right_rect.width() > 60.0 {
                let mut right_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("flow_res_detail_pane")
                        .max_rect(right_rect)
                        .layout(Layout::top_down(Align::Min)),
                );
                right_ui.set_clip_rect(right_rect);

                let selected_nr = app
                    .flow_ws
                    .selected_result_node_id
                    .as_deref()
                    .and_then(|id| {
                        run.setup_results
                            .iter()
                            .chain(run.node_results.iter())
                            .chain(run.teardown_results.iter())
                            .find(|n| n.node_id == id)
                    })
                    .or_else(|| run.node_results.first());

                if let Some(nr) = selected_nr {
                    render_node_detail(
                        &mut right_ui,
                        nr,
                        &mut app.flow_ws.response_detail_tab,
                        &mut app.flow_ws.response_view_mode,
                        &mut app.flow_ws.response_search,
                        &mut app.flow_ws.wrap_response,
                        &mut quick_actions,
                        palette,
                    );
                } else {
                    right_ui.label(
                        RichText::new("Select a node to inspect its response and assertions.")
                            .color(palette.text_secondary),
                    );
                }
            }
        }
        FlowBottomTab::Console => {
            let Some(ref run) = app.flow_ws.current_run else {
                ui.label(RichText::new("No console output yet.").color(palette.text_muted));
                return;
            };
            egui::ScrollArea::vertical()
                .id_salt("flow_console_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if run.console.is_empty() {
                        ui.label(
                            RichText::new("No console output yet.")
                                .size(11.5)
                                .color(palette.text_muted),
                        );
                    }
                    for entry in &run.console {
                        let col = log_level_color(entry.level, palette);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(entry.timestamp.format("%H:%M:%S%.3f").to_string())
                                    .size(10.5)
                                    .monospace()
                                    .color(palette.text_muted),
                            );
                            ui.label(
                                RichText::new(format!("[{}]", entry.node_name))
                                    .size(11.0)
                                    .monospace()
                                    .strong()
                                    .color(palette.text_secondary),
                            );
                            ui.label(
                                RichText::new(&entry.message)
                                    .size(11.5)
                                    .monospace()
                                    .color(col),
                            );
                        });
                    }
                });
        }
        FlowBottomTab::Logs => {
            let Some(ref run) = app.flow_ws.current_run else {
                ui.label(RichText::new("No structured logs yet.").color(palette.text_muted));
                return;
            };
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut app.flow_ws.log_filter)
                        .hint_text("Filter structured logs...")
                        .desired_width(240.0),
                );
            });
            ui.add_space(4.0);
            let q = app.flow_ws.log_filter.trim().to_ascii_lowercase();
            egui::ScrollArea::vertical()
                .id_salt("flow_logs_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for entry in &run.logs {
                        if !q.is_empty()
                            && !entry.event.to_ascii_lowercase().contains(&q)
                            && !entry.message.to_ascii_lowercase().contains(&q)
                            && !entry
                                .node_name
                                .as_deref()
                                .unwrap_or("")
                                .to_ascii_lowercase()
                                .contains(&q)
                        {
                            continue;
                        }
                        let col = log_level_color(entry.level, palette);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(entry.timestamp.format("%H:%M:%S%.3f").to_string())
                                    .size(10.5)
                                    .monospace()
                                    .color(palette.text_muted),
                            );
                            ui.label(
                                RichText::new(&entry.event)
                                    .size(10.5)
                                    .monospace()
                                    .strong()
                                    .color(col),
                            );
                            if let Some(ref nname) = entry.node_name {
                                ui.label(
                                    RichText::new(format!("({nname})"))
                                        .size(10.5)
                                        .color(palette.text_secondary),
                                );
                            }
                            ui.label(
                                RichText::new(&entry.message)
                                    .size(11.0)
                                    .color(palette.text_primary),
                            );
                        });
                    }
                });
        }
    }

    if let Some(text) = quick_actions.copy_text {
        ctx.copy_text(text);
        app.toast("Copied to clipboard", ToastKind::Success);
    }
    if let Some((nid, source, selector, suggested)) = quick_actions.extract {
        app.quick_add_extraction_to_node(&nid, source, &selector, &suggested);
    }
    if let Some((nid, assertion)) = quick_actions.add_assert {
        app.quick_add_assertion_to_node(&nid, assertion);
    }
    if let Some(cmd) = debug_cmd {
        app.send_debug_command(cmd);
    }
    if let Some(rid) = inspect_report_id {
        app.select_historical_flow_run(&rid);
        app.flow_ws.bottom_tab = FlowBottomTab::RunResult;
    }
    if let Some(rid) = delete_report_id {
        app.delete_flow_run_record(&rid);
    }
    if clear_reports {
        app.clear_active_flow_run_history();
    }
    if load_compare {
        app.load_compare_reports();
    }
    if clear_result {
        app.clear_flow_run_result();
    }
    if rerun_full {
        app.request_run_active_flow(None, ctx);
    }
    if let Some(nid) = rerun_failed_node {
        app.request_run_active_flow(Some(nid), ctx);
    }
}

fn render_node_result_row(
    ui: &mut Ui,
    nr: &NodeExecutionResult,
    selected_id: &mut Option<String>,
    palette: ThemePalette,
) {
    let sel = selected_id.as_deref() == Some(nr.node_id.as_str());
    let st_col = status_color(nr.status, palette);
    let fill = if sel {
        palette.bg_surface
    } else {
        egui::Color32::TRANSPARENT
    };
    let stroke = if sel {
        Stroke::new(1.0_f32, palette.border_strong)
    } else {
        Stroke::NONE
    };
    let resp = egui::Frame::NONE
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(6, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(nr.status.label())
                        .size(10.0)
                        .monospace()
                        .strong()
                        .color(st_col),
                );
                ui.label(
                    RichText::new(&nr.node_name)
                        .size(11.5)
                        .color(palette.text_primary),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some(code) = nr.status_code {
                        ui.label(
                            RichText::new(format!("{code} · {}ms", nr.duration_ms))
                                .size(10.0)
                                .monospace()
                                .color(palette.text_muted),
                        );
                    }
                });
            });
        })
        .response;
    let click = ui
        .interact(
            resp.rect,
            ui.id().with(("node_res_click", &nr.node_id, &nr.node_kind)),
            egui::Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if click.clicked() {
        *selected_id = Some(nr.node_id.clone());
    }
}

#[allow(clippy::too_many_arguments)]
fn render_node_detail(
    ui: &mut Ui,
    nr: &NodeExecutionResult,
    active_tab: &mut FlowResponseDetailTab,
    view_mode: &mut FlowResponseViewMode,
    search: &mut String,
    wrap: &mut bool,
    actions: &mut ResponseQuickActions,
    palette: ThemePalette,
) {
    ui.horizontal_wrapped(|ui| {
        for tab in FlowResponseDetailTab::ALL {
            let lbl = match tab {
                FlowResponseDetailTab::Headers => {
                    let c = nr
                        .response
                        .as_ref()
                        .map(|r| r.headers.len())
                        .or_else(|| nr.response_snapshot.as_ref().map(|s| s.headers.len()))
                        .unwrap_or(0);
                    format!("Headers ({c})")
                }
                FlowResponseDetailTab::Cookies => {
                    let c = nr.response.as_ref().map(|r| r.cookies.len()).unwrap_or(0);
                    format!("Cookies ({c})")
                }
                FlowResponseDetailTab::Tests => format!("Tests ({})", nr.assertions.len()),
                FlowResponseDetailTab::Response => "Response".to_string(),
            };
            ui.selectable_value(active_tab, tab, lbl);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some(code) = nr.status_code {
                let (fg, bg) = palette.status_colors(code);
                egui::Frame::NONE
                    .fill(bg)
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(egui::Margin::symmetric(5, 1))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(format!("HTTP {code} · {} ms", nr.duration_ms))
                                .size(10.5)
                                .monospace()
                                .strong()
                                .color(fg),
                        );
                    });
            }
        });
    });

    if let Some(ref err) = nr.error {
        ui.label(RichText::new(err).size(11.0).color(palette.danger));
    }

    match active_tab {
        FlowResponseDetailTab::Response => {
            let (raw_body, pretty_body, parsed_json, truncated, size_bytes) =
                if let Some(ref resp) = nr.response {
                    let raw = resp.body_text();
                    let parsed: Option<Value> = serde_json::from_slice(&resp.body_bytes).ok();
                    let pretty = if resp.size_bytes <= 256 * 1024 {
                        resp.pretty_json().unwrap_or_else(|| raw.clone())
                    } else {
                        raw.clone()
                    };
                    (raw, pretty, parsed, resp.truncated, resp.size_bytes)
                } else if let Some(ref snap) = nr.response_snapshot {
                    let raw = snap.body_preview.clone();
                    let parsed: Option<Value> = serde_json::from_str(&raw).ok();
                    let pretty = parsed
                        .as_ref()
                        .and_then(|v| serde_json::to_string_pretty(v).ok())
                        .unwrap_or_else(|| raw.clone());
                    (raw, pretty, parsed, snap.truncated, snap.size_bytes)
                } else {
                    (String::new(), String::new(), None, false, 0)
                };

            if raw_body.is_empty() {
                ui.label(
                    RichText::new(if truncated {
                        "Response body not stored (enable 'Retain response bodies' in Settings to persist)."
                    } else {
                        "No response body captured for this node."
                    })
                    .size(11.5)
                    .color(palette.text_muted),
                );
                return;
            }

            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(view_mode, FlowResponseViewMode::Pretty, "Pretty");
                if parsed_json.is_some() {
                    ui.selectable_value(
                        view_mode,
                        FlowResponseViewMode::Tree,
                        "JSON Tree (+ Extract)",
                    );
                }
                ui.selectable_value(view_mode, FlowResponseViewMode::Raw, "Raw");
                ui.separator();
                ui.add(
                    egui::TextEdit::singleline(search)
                        .hint_text("Filter...")
                        .desired_width(140.0),
                );
                ui.checkbox(wrap, "Wrap");
                if ui.small_button("Copy").clicked() {
                    actions.copy_text = Some(if *view_mode == FlowResponseViewMode::Raw {
                        raw_body.clone()
                    } else {
                        pretty_body.clone()
                    });
                }
                ui.label(
                    RichText::new(format_size(size_bytes))
                        .size(10.5)
                        .monospace()
                        .color(palette.text_muted),
                );
                if truncated {
                    ui.label(
                        RichText::new("Truncated")
                            .size(10.5)
                            .strong()
                            .color(palette.warning),
                    );
                }
            });

            egui::ScrollArea::both()
                .id_salt(("flow_resp_body_scroll", &nr.node_id, *view_mode as u8))
                .auto_shrink([false, false])
                .show(ui, |ui| match (*view_mode, parsed_json.as_ref()) {
                    (FlowResponseViewMode::Tree, Some(root)) => {
                        ui.label(
                            RichText::new(
                                "Click '+ Var' on any JSON field to extract it into a Flow variable automatically, or '+ Assert' to verify its value.",
                            )
                            .size(10.5)
                            .color(palette.text_muted),
                        );
                        ui.add_space(4.0);
                        render_extractable_json_tree(
                            ui,
                            "$",
                            "$",
                            root,
                            &nr.node_id,
                            &search.trim().to_ascii_lowercase(),
                            actions,
                            palette,
                        );
                    }
                    (FlowResponseViewMode::Pretty, Some(_))
                        if pretty_body.len() <= SYNTAX_HIGHLIGHT_MAX_BYTES =>
                    {
                        let job = highlight_json_job(&pretty_body, palette, ui);
                        let mut lbl = egui::Label::new(job).selectable(true);
                        if !*wrap {
                            lbl = lbl.extend();
                        }
                        ui.add(lbl);
                    }
                    (FlowResponseViewMode::Pretty, _) => {
                        let mut text = pretty_body;
                        let edit = egui::TextEdit::multiline(&mut text)
                            .font(egui::TextStyle::Monospace)
                            .interactive(true)
                            .desired_width(if *wrap { ui.available_width() } else { 1200.0 });
                        ui.add(edit);
                    }
                    _ => {
                        let mut text = raw_body;
                        let edit = egui::TextEdit::multiline(&mut text)
                            .font(egui::TextStyle::Monospace)
                            .interactive(true)
                            .desired_width(if *wrap { ui.available_width() } else { 1200.0 });
                        ui.add(edit);
                    }
                });
        }
        FlowResponseDetailTab::Headers => {
            let headers: Vec<(String, String)> = nr
                .response
                .as_ref()
                .map(|r| r.headers.clone())
                .or_else(|| nr.response_snapshot.as_ref().map(|s| s.headers.clone()))
                .unwrap_or_default();
            egui::ScrollArea::vertical()
                .id_salt(("flow_resp_headers_scroll", &nr.node_id))
                .show(ui, |ui| {
                    if headers.is_empty() {
                        ui.label(RichText::new("No headers.").color(palette.text_muted));
                    }
                    for (k, v) in headers {
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .small_button("+ Var")
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text(format!("Extract header '{k}' into a Flow variable"))
                                .clicked()
                            {
                                actions.extract = Some((
                                    nr.node_id.clone(),
                                    ExtractionSource::Header,
                                    k.clone(),
                                    k.clone(),
                                ));
                            }
                            if ui
                                .small_button("+ Assert")
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                actions.add_assert = Some((
                                    nr.node_id.clone(),
                                    NodeAssertion::HeaderEquals {
                                        name: k.clone(),
                                        expected: v.clone(),
                                    },
                                ));
                            }
                            ui.label(
                                RichText::new(format!("{k}:"))
                                    .monospace()
                                    .strong()
                                    .size(11.0)
                                    .color(palette.syntax_key),
                            );
                            ui.label(
                                RichText::new(v)
                                    .monospace()
                                    .size(11.0)
                                    .color(palette.text_primary),
                            );
                        });
                    }
                });
        }
        FlowResponseDetailTab::Cookies => {
            egui::ScrollArea::vertical()
                .id_salt(("flow_resp_cookies_scroll", &nr.node_id))
                .show(ui, |ui| {
                    let cookies = nr
                        .response
                        .as_ref()
                        .map(|r| r.cookies.as_slice())
                        .unwrap_or(&[]);
                    if cookies.is_empty() {
                        ui.label(
                            RichText::new("No Set-Cookie headers on this response.")
                                .size(11.5)
                                .color(palette.text_muted),
                        );
                    }
                    for c in cookies {
                        ui.label(
                            RichText::new(format!(
                                "{} = [REDACTED] (domain={}, path={}, httpOnly={}, secure={})",
                                c.name,
                                c.domain.as_deref().unwrap_or("-"),
                                c.path.as_deref().unwrap_or("/"),
                                c.http_only,
                                c.secure
                            ))
                            .size(11.0)
                            .monospace()
                            .color(palette.text_primary),
                        );
                    }
                });
        }
        FlowResponseDetailTab::Tests => {
            egui::ScrollArea::vertical()
                .id_salt(("flow_resp_tests_scroll", &nr.node_id))
                .show(ui, |ui| {
                    if nr.assertions.is_empty() && nr.extracted_variables.is_empty() {
                        ui.label(
                            RichText::new("No assertions or extractions configured on this node.")
                                .size(11.5)
                                .color(palette.text_muted),
                        );
                    }
                    for a in &nr.assertions {
                        let col = assertion_color(a.state, palette);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "[{}|{}]",
                                    a.state.label(),
                                    a.category.label()
                                ))
                                .size(10.0)
                                .monospace()
                                .strong()
                                .color(col),
                            );
                            ui.label(RichText::new(&a.label).size(11.5).strong());
                            ui.label(
                                RichText::new(format!("— {}", a.message))
                                    .size(11.0)
                                    .color(palette.text_secondary),
                            );
                        });
                    }
                    if !nr.extracted_variables.is_empty() {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("Extracted Runtime Variables")
                                .size(11.0)
                                .strong()
                                .color(palette.text_secondary),
                        );
                        for (k, preview, is_secret) in &nr.extracted_variables {
                            ui.label(
                                RichText::new(format!(
                                    "{k} = {preview}{}",
                                    if *is_secret { " (secret)" } else { "" }
                                ))
                                .size(11.0)
                                .monospace()
                                .color(palette.text_primary),
                            );
                        }
                    }
                });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_extractable_json_tree(
    ui: &mut Ui,
    key: &str,
    path: &str,
    value: &Value,
    node_id: &str,
    filter: &str,
    actions: &mut ResponseQuickActions,
    palette: ThemePalette,
) {
    match value {
        Value::Object(map) => {
            egui::CollapsingHeader::new(
                RichText::new(format!("{key}  {{{}}}", map.len()))
                    .monospace()
                    .size(11.5)
                    .color(palette.syntax_key),
            )
            .id_salt(("flow_jtree", node_id, path))
            .default_open(path == "$" || path.matches('.').count() <= 1)
            .show(ui, |ui| {
                for (k, v) in map {
                    render_extractable_json_tree(
                        ui,
                        k,
                        &format!("{path}.{k}"),
                        v,
                        node_id,
                        filter,
                        actions,
                        palette,
                    );
                }
            });
        }
        Value::Array(arr) => {
            egui::CollapsingHeader::new(
                RichText::new(format!("{key}  [{}]", arr.len()))
                    .monospace()
                    .size(11.5)
                    .color(palette.syntax_key),
            )
            .id_salt(("flow_jtree", node_id, path))
            .default_open(arr.len() <= 5)
            .show(ui, |ui| {
                for (i, v) in arr.iter().take(40).enumerate() {
                    render_extractable_json_tree(
                        ui,
                        &format!("[{i}]"),
                        &format!("{path}[{i}]"),
                        v,
                        node_id,
                        filter,
                        actions,
                        palette,
                    );
                }
                if arr.len() > 40 {
                    ui.label(
                        RichText::new(format!("...{} more array items", arr.len() - 40))
                            .size(10.5)
                            .color(palette.text_muted),
                    );
                }
            });
        }
        leaf => {
            let raw_val = match leaf {
                Value::String(s) => s.clone(),
                Value::Null => "null".to_string(),
                Value::Bool(b) => b.to_string(),
                Value::Number(n) => n.to_string(),
                other => other.to_string(),
            };
            if !filter.is_empty()
                && !path.to_ascii_lowercase().contains(filter)
                && !raw_val.to_ascii_lowercase().contains(filter)
            {
                return;
            }
            let (display, col) = match leaf {
                Value::String(s) => (format!("\"{s}\""), palette.syntax_string),
                Value::Number(n) => (n.to_string(), palette.syntax_number),
                Value::Bool(b) => (b.to_string(), palette.syntax_bool),
                Value::Null => ("null".to_string(), palette.syntax_bool),
                other => (other.to_string(), palette.text_primary),
            };
            ui.horizontal(|ui| {
                if ui
                    .small_button("+ Var")
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(format!("Extract {path} into a Flow variable"))
                    .clicked()
                {
                    actions.extract = Some((
                        node_id.to_string(),
                        ExtractionSource::JsonBody,
                        path.to_string(),
                        key.trim_matches(['[', ']']).to_string(),
                    ));
                }
                if ui
                    .small_button("+ Assert")
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(format!("Assert {path} == {raw_val}"))
                    .clicked()
                {
                    actions.add_assert = Some((
                        node_id.to_string(),
                        NodeAssertion::JsonPathEquals {
                            path: path.to_string(),
                            expected: raw_val.clone(),
                        },
                    ));
                }
                ui.label(
                    RichText::new(format!("{key}:"))
                        .monospace()
                        .size(11.5)
                        .color(palette.syntax_key),
                );
                let lbl = ui.add(
                    egui::Label::new(RichText::new(&display).monospace().size(11.5).color(col))
                        .sense(egui::Sense::click()),
                );
                lbl.context_menu(|ui| {
                    if ui.button("Extract as Flow Variable").clicked() {
                        actions.extract = Some((
                            node_id.to_string(),
                            ExtractionSource::JsonBody,
                            path.to_string(),
                            key.trim_matches(['[', ']']).to_string(),
                        ));
                        ui.close_menu();
                    }
                    if ui.button("Assert JSON Path Equals").clicked() {
                        actions.add_assert = Some((
                            node_id.to_string(),
                            NodeAssertion::JsonPathEquals {
                                path: path.to_string(),
                                expected: raw_val.clone(),
                            },
                        ));
                        ui.close_menu();
                    }
                    if ui.button("Copy JSON Path").clicked() {
                        actions.copy_text = Some(path.to_string());
                        ui.close_menu();
                    }
                    if ui.button("Copy Value").clicked() {
                        actions.copy_text = Some(raw_val.clone());
                        ui.close_menu();
                    }
                });
            });
        }
    }
}

fn render_debugger_tab(
    ui: &mut Ui,
    app: &mut AppController,
    debug_cmd: &mut Option<FlowDebugCommand>,
    copy_text: &mut Option<String>,
    palette: ThemePalette,
) {
    ui.horizontal_wrapped(|ui| {
        let is_paused = app.flow_ws.paused_snapshot.is_some();
        if ui
            .add_enabled(
                is_paused,
                egui::Button::new(RichText::new("Continue").color(palette.accent_fg))
                    .fill(palette.success),
            )
            .clicked()
        {
            *debug_cmd = Some(FlowDebugCommand::Continue);
        }
        if ui
            .add_enabled(is_paused, egui::Button::new("Step Next"))
            .clicked()
        {
            *debug_cmd = Some(FlowDebugCommand::StepNext);
        }
        if ui
            .add_enabled(
                app.flow_ws.is_running && !is_paused,
                egui::Button::new("Pause Before Next"),
            )
            .clicked()
        {
            *debug_cmd = Some(FlowDebugCommand::PauseBeforeNext);
        }
        if ui
            .add_enabled(
                app.flow_ws.is_running,
                egui::Button::new(RichText::new("Stop (Run Safe Teardown)").color(palette.warning)),
            )
            .clicked()
        {
            *debug_cmd = Some(FlowDebugCommand::StopSoft);
        }
        if ui
            .add_enabled(
                app.flow_ws.is_running,
                egui::Button::new(RichText::new("Hard Stop").color(palette.danger)),
            )
            .clicked()
        {
            *debug_cmd = Some(FlowDebugCommand::StopHard);
        }
        ui.separator();
        ui.checkbox(
            &mut app.flow_ws.debug_reveal_secrets,
            "Reveal secrets (explicit)",
        );
    });
    ui.separator();

    let Some(snap) = app.flow_ws.paused_snapshot.clone() else {
        ui.vertical_centered(|ui| {
            ui.add_space(22.0);
            ui.label(
                RichText::new(if app.flow_ws.is_running {
                    "Running... click 'Pause Before Next' or hit a node breakpoint to inspect."
                } else {
                    "Click 'Debug' in the flow header (or set breakpoints in a node's General tab) to step through execution."
                })
                .size(11.5)
                .color(palette.text_secondary),
            );
        });
        return;
    };

    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("PAUSED · {}", snap.phase.label()))
                .size(11.0)
                .monospace()
                .strong()
                .color(palette.warning),
        );
        ui.label(
            RichText::new(format!("Node: {}", snap.node_name))
                .size(12.0)
                .strong(),
        );
    });

    egui::ScrollArea::vertical()
        .id_salt("flow_debugger_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if let Some(ref url) = snap.resolved_url_redacted {
                ui.label(
                    RichText::new(format!(
                        "Resolved Request: {} {url}",
                        snap.resolved_method.as_deref().unwrap_or("GET")
                    ))
                    .size(11.0)
                    .monospace()
                    .color(palette.text_primary),
                );
                if !snap.resolved_headers_redacted.is_empty() {
                    let hdrs: Vec<String> = snap
                        .resolved_headers_redacted
                        .iter()
                        .map(|(k, v)| format!("{k}: {v}"))
                        .collect();
                    ui.label(
                        RichText::new(format!("Headers: {}", hdrs.join(" · ")))
                            .size(10.5)
                            .monospace()
                            .color(palette.text_secondary),
                    );
                }
                if let Some(ref body) = snap.resolved_body_redacted {
                    ui.label(
                        RichText::new(format!("Body: {body}"))
                            .size(10.5)
                            .monospace()
                            .color(palette.text_muted),
                    );
                }
                ui.add_space(6.0);
            }

            ui.label(
                RichText::new(format!(
                    "Runtime Variable Inspector ({} variable(s))",
                    snap.variables.len()
                ))
                .size(11.5)
                .strong(),
            );
            let reveal = app.flow_ws.debug_reveal_secrets;
            egui::Grid::new("debug_vars_grid")
                .num_columns(6)
                .striped(true)
                .spacing([12.0, 4.0])
                .show(ui, |ui| {
                    for h in ["Name", "Value", "Type", "Origin", "Node", ""] {
                        ui.label(RichText::new(h).strong().size(10.5));
                    }
                    ui.end_row();
                    for v in &snap.variables {
                        ui.label(RichText::new(&v.name).monospace().size(11.0));
                        let disp = if v.is_secret && !reveal {
                            v.masked_value.as_str()
                        } else {
                            v.raw_value.as_str()
                        };
                        ui.label(
                            RichText::new(disp)
                                .monospace()
                                .size(11.0)
                                .color(palette.text_secondary),
                        );
                        ui.label(
                            RichText::new(&v.value_type)
                                .size(10.5)
                                .color(palette.text_muted),
                        );
                        ui.label(RichText::new(&v.origin).size(10.5));
                        ui.label(
                            RichText::new(&v.creator_node)
                                .size(10.5)
                                .color(palette.text_muted),
                        );
                        if (!v.is_secret || reveal) && ui.small_button("Copy").clicked() {
                            *copy_text = Some(v.raw_value.clone());
                        } else {
                            ui.label("");
                        }
                        ui.end_row();
                    }
                });
        });
}

fn render_reports_tab(
    ui: &mut Ui,
    app: &mut AppController,
    inspect_id: &mut Option<String>,
    delete_id: &mut Option<String>,
    clear_all: &mut bool,
    load_compare: &mut bool,
    palette: ThemePalette,
) {
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut app.flow_ws.report_search)
                .hint_text("Search reports (env, label)...")
                .desired_width(180.0),
        );
        egui::ComboBox::from_id_salt("rep_status_filter")
            .selected_text(format!("Status: {}", app.flow_ws.report_status_filter))
            .width(120.0)
            .show_ui(ui, |ui| {
                for s in ["ALL", "Passed", "Failed", "Cancelled", "Interrupted"] {
                    ui.selectable_value(&mut app.flow_ws.report_status_filter, s.to_string(), s);
                }
            });
        egui::ComboBox::from_id_salt("rep_trigger_filter")
            .selected_text(format!("Trigger: {}", app.flow_ws.report_trigger_filter))
            .width(120.0)
            .show_ui(ui, |ui| {
                for t in ["ALL", "Manual", "Dataset", "Iteration", "Debugger", "MCP"] {
                    ui.selectable_value(&mut app.flow_ws.report_trigger_filter, t.to_string(), t);
                }
            });
        if app.flow_ws.compare_run_a.is_some()
            && app.flow_ws.compare_run_b.is_some()
            && ui.small_button("Compare A vs B").clicked()
        {
            *load_compare = true;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if !app.flow_ws.run_history.is_empty()
                && ui
                    .small_button(RichText::new("Clear History").color(palette.danger))
                    .clicked()
            {
                *clear_all = true;
            }
        });
    });

    // Side-by-side summary diff if both A and B are loaded
    if let (Some(ref a), Some(ref b)) =
        (&app.flow_ws.compare_loaded_a, &app.flow_ws.compare_loaded_b)
    {
        ui.add_space(4.0);
        egui::Frame::NONE
            .fill(palette.bg_surface)
            .stroke(Stroke::new(1.0_f32, palette.border_strong))
            .corner_radius(CornerRadius::same(5))
            .inner_margin(egui::Margin::same(6))
            .show(ui, |ui| {
                let dur_delta = b.total_duration_ms as i64 - a.total_duration_ms as i64;
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Compare A vs B:").strong().size(11.0));
                    ui.label(
                        RichText::new(format!(
                            "A={} ({}ms, {}p/{}f)  vs  B={} ({}ms, {}p/{}f)  |  Δ {}ms",
                            a.status.label(),
                            a.total_duration_ms,
                            a.passed_assertions,
                            a.failed_assertions,
                            b.status.label(),
                            b.total_duration_ms,
                            b.passed_assertions,
                            b.failed_assertions,
                            dur_delta
                        ))
                        .size(11.0)
                        .monospace()
                        .color(palette.text_primary),
                    );
                });
            });
    }

    ui.add_space(4.0);
    let q = app.flow_ws.report_search.trim().to_ascii_lowercase();
    let st_f = app.flow_ws.report_status_filter.clone();
    let tr_f = app.flow_ws.report_trigger_filter.clone();

    egui::ScrollArea::vertical()
        .id_salt("flow_reports_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if app.flow_ws.run_history.is_empty() {
                ui.label(
                    RichText::new("No persisted test reports yet.")
                        .size(11.5)
                        .color(palette.text_muted),
                );
            }
            for row in &app.flow_ws.run_history {
                if st_f != "ALL" && row.status.label() != st_f {
                    continue;
                }
                if tr_f != "ALL" && row.trigger_type.label() != tr_f {
                    continue;
                }
                if !q.is_empty()
                    && !row
                        .environment_name
                        .as_deref()
                        .unwrap_or("")
                        .to_ascii_lowercase()
                        .contains(&q)
                    && !row
                        .iteration_label
                        .as_deref()
                        .unwrap_or("")
                        .to_ascii_lowercase()
                        .contains(&q)
                {
                    continue;
                }
                let col = run_status_color(row.status, palette);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(row.status.label())
                            .size(10.5)
                            .monospace()
                            .strong()
                            .color(col),
                    );
                    ui.label(
                        RichText::new(format!("[{}]", row.trigger_type.label()))
                            .size(10.0)
                            .monospace()
                            .color(palette.text_muted),
                    );
                    ui.label(
                        RichText::new(format!(
                            "{} · {}ms · {}p/{}f{}",
                            row.started_at.format("%Y-%m-%d %H:%M:%S"),
                            row.total_duration_ms,
                            row.passed_nodes,
                            row.failed_nodes,
                            row.iteration_label
                                .as_deref()
                                .map(|s| format!(" · {s}"))
                                .unwrap_or_default()
                        ))
                        .size(11.0),
                    );
                    if ui.small_button("Open").clicked() {
                        *inspect_id = Some(row.run_id.clone());
                    }
                    let is_a = app.flow_ws.compare_run_a.as_deref() == Some(row.run_id.as_str());
                    if ui.selectable_label(is_a, "A").clicked() {
                        app.flow_ws.compare_run_a = Some(row.run_id.clone());
                    }
                    let is_b = app.flow_ws.compare_run_b.as_deref() == Some(row.run_id.as_str());
                    if ui.selectable_label(is_b, "B").clicked() {
                        app.flow_ws.compare_run_b = Some(row.run_id.clone());
                    }
                    if ui
                        .small_button(RichText::new("Del").color(palette.danger))
                        .clicked()
                    {
                        *delete_id = Some(row.run_id.clone());
                    }
                });
            }
        });
}

pub fn run_status_color(status: FlowRunStatus, palette: ThemePalette) -> egui::Color32 {
    match status {
        FlowRunStatus::Passed => palette.success,
        FlowRunStatus::Failed => palette.danger,
        FlowRunStatus::Running => palette.info,
        FlowRunStatus::Cancelled | FlowRunStatus::Interrupted => palette.warning,
    }
}

fn assertion_color(state: AssertionState, palette: ThemePalette) -> egui::Color32 {
    match state {
        AssertionState::Passed => palette.success,
        AssertionState::Failed => palette.danger,
        AssertionState::Skipped => palette.warning,
    }
}

fn log_level_color(level: FlowLogLevel, palette: ThemePalette) -> egui::Color32 {
    match level {
        FlowLogLevel::Success => palette.success,
        FlowLogLevel::Warning => palette.warning,
        FlowLogLevel::Error => palette.danger,
        FlowLogLevel::Info => palette.text_primary,
    }
}
