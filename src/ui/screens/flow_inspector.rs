use egui::{CornerRadius, RichText, Stroke, Ui};
use serde_json::Value;

use crate::app::flow_state::{FlowInspectorTab, FlowSelection};
use crate::app::AppController;
use crate::core::flow::{
    can_connect, parse_and_validate_schema, ComparisonOp, ConditionOperand, EndOutcome,
    ExtractionSource, FlowAssertion, FlowAssertionRule, FlowFailurePolicy, FlowFinalResultPolicy,
    FlowNodeKind, FlowRequestOverrides, FlowSchemaDefinition, NodeAssertion, NodeAssertionRule,
    OutputExtraction, SUPPORTED_SCHEMA_DRAFT,
};
use crate::core::request::{ApiKeyLocation, AuthConfig, HttpMethod, KeyValuePair, RequestBody};
use crate::ui::icons::{self, Icon};
use crate::ui::screens::flow_canvas::delete_selected_flow_item;
use crate::ui::theme::ThemePalette;

pub fn render_flow_inspector(
    ui: &mut Ui,
    ctx: &egui::Context,
    app: &mut AppController,
    palette: ThemePalette,
) {
    let known_ids = app.known_request_ids();
    let req_map = app.requests_by_id_map();
    let mut all_requests: Vec<(String, String, String, String)> = app
        .collections
        .iter()
        .flat_map(|col| {
            col.requests.iter().map(move |r| {
                (
                    r.id.clone(),
                    r.name.clone(),
                    r.method.as_str().to_string(),
                    col.collection.name.clone(),
                )
            })
        })
        .collect();
    all_requests.sort_by(|a, b| a.3.cmp(&b.3).then(a.1.cmp(&b.1)));

    // Collect discovered JSON paths from the last run for the selected node (for 1-click extraction!)
    let last_json_suggestions: Vec<(String, String, String)> =
        if let FlowSelection::Node(ref sel_nid) = app.flow_ws.selection {
            app.flow_ws
                .current_run
                .as_ref()
                .and_then(|r| r.node_results.iter().find(|n| n.node_id == *sel_nid))
                .and_then(|nr| {
                    nr.response
                        .as_ref()
                        .and_then(|resp| serde_json::from_slice::<Value>(&resp.body_bytes).ok())
                        .or_else(|| {
                            nr.response_snapshot
                                .as_ref()
                                .and_then(|s| serde_json::from_str::<Value>(&s.body_preview).ok())
                        })
                })
                .map(|val| {
                    let mut out = Vec::new();
                    collect_json_leaf_paths(&val, "$", &mut out, 36);
                    out
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };

    let mut open_request_id: Option<String> = None;
    let mut create_link_node: Option<String> = None;
    let mut run_single_node: Option<String> = None;
    let mut delete_selection = false;
    let mut needs_revalidate = false;
    let mut quick_extract: Option<(String, String, String)> = None;

    egui::ScrollArea::vertical()
        .id_salt("flow_inspector_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| match app.flow_ws.selection.clone() {
            FlowSelection::Flow => {
                ui.label(
                    RichText::new("FLOW INSPECTOR")
                        .size(10.5)
                        .monospace()
                        .color(palette.text_muted),
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    for (tab, lbl) in [
                        (FlowInspectorTab::General, "General"),
                        (FlowInspectorTab::Second, "Execution"),
                        (FlowInspectorTab::Third, "Assertions"),
                    ] {
                        ui.selectable_value(&mut app.flow_ws.inspector_tab, tab, lbl);
                    }
                });
                ui.separator();
                ui.add_space(6.0);

                if let Some(ref mut flow) = app.flow_ws.draft {
                    match app.flow_ws.inspector_tab {
                        FlowInspectorTab::General | FlowInspectorTab::Fourth => {
                            ui.label(RichText::new("Name").size(11.5).color(palette.text_secondary));
                            ui.add(
                                egui::TextEdit::singleline(&mut flow.name)
                                    .desired_width(ui.available_width()),
                            );
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("Description")
                                    .size(11.5)
                                    .color(palette.text_secondary),
                            );
                            ui.add(
                                egui::TextEdit::multiline(&mut flow.description)
                                    .desired_rows(3)
                                    .desired_width(ui.available_width()),
                            );
                            ui.add_space(8.0);
                            ui.label(RichText::new("Tags").size(11.5).color(palette.text_secondary));
                            let mut remove_tag = None;
                            ui.horizontal_wrapped(|ui| {
                                for (idx, tag) in flow.tags.iter().enumerate() {
                                    egui::Frame::NONE
                                        .fill(palette.bg_surface)
                                        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                                        .corner_radius(CornerRadius::same(4))
                                        .inner_margin(egui::Margin::symmetric(6, 2))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.label(RichText::new(tag).size(11.0));
                                                if ui.small_button("x").clicked() {
                                                    remove_tag = Some(idx);
                                                }
                                            });
                                        });
                                }
                            });
                            if let Some(idx) = remove_tag {
                                flow.tags.remove(idx);
                            }
                            ui.horizontal(|ui| {
                                let r = ui.add(
                                    egui::TextEdit::singleline(&mut app.flow_ws.new_tag_input)
                                        .hint_text("Add tag...")
                                        .desired_width((ui.available_width() - 56.0).max(80.0)),
                                );
                                let add_clicked = ui.small_button("+ Add").clicked()
                                    || (r.lost_focus()
                                        && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                                if add_clicked {
                                    let t = app.flow_ws.new_tag_input.trim().to_string();
                                    if !t.is_empty() && !flow.tags.contains(&t) {
                                        flow.tags.push(t);
                                    }
                                    app.flow_ws.new_tag_input.clear();
                                }
                            });
                        }
                        FlowInspectorTab::Second => {
                            render_execution_settings(ui, &mut flow.settings, palette);
                        }
                        FlowInspectorTab::Third => {
                            let node_opts: Vec<(String, String)> = flow
                                .nodes
                                .iter()
                                .map(|n| (n.id.clone(), n.name.clone()))
                                .collect();
                            render_flow_assertions_editor(
                                ui,
                                &mut flow.assertions,
                                &node_opts,
                                palette,
                            );
                        }
                    }
                }
            }
            FlowSelection::Edge(edge_id) => {
                ui.label(
                    RichText::new("EDGE INSPECTOR")
                        .size(10.5)
                        .monospace()
                        .color(palette.text_muted),
                );
                ui.separator();
                ui.add_space(6.0);
                if let Some(ref mut flow) = app.flow_ws.draft {
                    let edge_idx = flow.edges.iter().position(|e| e.id == edge_id);
                    if let Some(idx) = edge_idx {
                        let edge = flow.edges[idx].clone();
                        let src_name = flow
                            .node(&edge.source_node_id)
                            .map(|n| n.name.clone())
                            .unwrap_or_else(|| edge.source_node_id.clone());
                        let dst_name = flow
                            .node(&edge.target_node_id)
                            .map(|n| n.name.clone())
                            .unwrap_or_else(|| edge.target_node_id.clone());
                        ui.label(
                            RichText::new(format!(
                                "{src_name} ({}) -> {dst_name}",
                                edge.source_port.label()
                            ))
                            .strong(),
                        );
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new("Reconnect target node:")
                                .size(11.5)
                                .color(palette.text_secondary),
                        );
                        let candidates: Vec<(String, String)> = flow
                            .nodes
                            .iter()
                            .filter(|n| n.has_input_port() && n.id != edge.source_node_id)
                            .map(|n| (n.id.clone(), n.name.clone()))
                            .collect();
                        let mut new_target: Option<String> = None;
                        egui::ComboBox::from_id_salt("edge_reconnect_target")
                            .selected_text(&dst_name)
                            .width(ui.available_width())
                            .show_ui(ui, |ui| {
                                for (nid, nname) in &candidates {
                                    if ui
                                        .selectable_label(edge.target_node_id == *nid, nname)
                                        .clicked()
                                    {
                                        new_target = Some(nid.clone());
                                    }
                                }
                            });
                        if let Some(nt) = new_target {
                            let mut probe = flow.clone();
                            probe.edges.remove(idx);
                            if can_connect(&probe, &edge.source_node_id, edge.source_port, &nt)
                                .is_ok()
                            {
                                flow.edges[idx].target_node_id = nt;
                                needs_revalidate = true;
                            }
                        }
                        ui.add_space(12.0);
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Delete Connection").color(palette.danger),
                                )
                                .fill(palette.danger_soft)
                                .stroke(Stroke::new(1.0_f32, palette.danger)),
                            )
                            .clicked()
                        {
                            delete_selection = true;
                        }
                    }
                }
            }
            FlowSelection::Node(node_id) => {
                let kind_label = app
                    .flow_ws
                    .draft
                    .as_ref()
                    .and_then(|f| f.node(&node_id))
                    .map(|n| n.kind_label())
                    .unwrap_or("Node");
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("{} NODE", kind_label.to_uppercase()))
                            .size(10.5)
                            .monospace()
                            .color(palette.text_muted),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if icons::button(
                            ui,
                            Icon::Trash,
                            20.0,
                            palette.danger,
                            palette.danger_soft,
                            "Delete node (Del)",
                        )
                        .clicked()
                        {
                            delete_selection = true;
                        }
                    });
                });

                let is_request_node = app
                    .flow_ws
                    .draft
                    .as_ref()
                    .and_then(|f| f.node(&node_id))
                    .is_some_and(|n| matches!(n.kind, FlowNodeKind::Request(_)));

                if is_request_node {
                    ui.horizontal_wrapped(|ui| {
                        for (tab, lbl) in [
                            (FlowInspectorTab::General, "General"),
                            (FlowInspectorTab::Second, "Request"),
                            (FlowInspectorTab::Third, "Tests"),
                            (FlowInspectorTab::Fourth, "Output"),
                        ] {
                            ui.selectable_value(&mut app.flow_ws.inspector_tab, tab, lbl);
                        }
                    });
                }
                ui.separator();
                ui.add_space(6.0);

                let schemas_snapshot: Vec<FlowSchemaDefinition> = app
                    .flow_ws
                    .draft
                    .as_ref()
                    .map(|f| f.schemas.clone())
                    .unwrap_or_default();

                if let Some(ref mut flow) = app.flow_ws.draft {
                    if let Some(node) = flow.node_mut(&node_id) {
                        match &mut node.kind {
                            FlowNodeKind::Start => {
                                ui.label("Name");
                                ui.add(
                                    egui::TextEdit::singleline(&mut node.name)
                                        .desired_width(ui.available_width()),
                                );
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new("Entry point for flow execution.")
                                        .size(11.5)
                                        .color(palette.text_secondary),
                                );
                            }
                            FlowNodeKind::End(end_cfg) => {
                                ui.label("Name");
                                ui.add(
                                    egui::TextEdit::singleline(&mut node.name)
                                        .desired_width(ui.available_width()),
                                );
                                ui.add_space(6.0);
                                ui.label("Completion Outcome");
                                ui.horizontal(|ui| {
                                    ui.selectable_value(
                                        &mut end_cfg.outcome,
                                        EndOutcome::Success,
                                        "Success",
                                    );
                                    ui.selectable_value(
                                        &mut end_cfg.outcome,
                                        EndOutcome::Failure,
                                        "Failure",
                                    );
                                });
                                ui.add_space(6.0);
                                ui.label("Completion Message");
                                ui.add(
                                    egui::TextEdit::multiline(&mut end_cfg.message)
                                        .desired_rows(2)
                                        .desired_width(ui.available_width()),
                                );
                            }
                            FlowNodeKind::Condition(cond_cfg) => {
                                ui.label("Name");
                                ui.add(
                                    egui::TextEdit::singleline(&mut node.name)
                                        .desired_width(ui.available_width()),
                                );
                                ui.add_space(4.0);
                                ui.checkbox(&mut node.enabled, "Enabled");
                                ui.checkbox(&mut node.breakpoint.before, "Breakpoint before node");
                                ui.add_space(8.0);
                                ui.label(RichText::new("Condition Expression").strong());
                                ui.add_space(4.0);

                                let op_kind = match &cond_cfg.left {
                                    ConditionOperand::LastStatus => 0,
                                    ConditionOperand::LastResponseTimeMs => 1,
                                    ConditionOperand::LastNodePassed => 2,
                                    ConditionOperand::LastJsonPath { .. } => 3,
                                    ConditionOperand::Variable { .. } => 4,
                                };
                                let mut chosen_kind = op_kind;
                                let op_labels = [
                                    "Last HTTP Status",
                                    "Last Response Time (ms)",
                                    "Last Node Passed",
                                    "Last JSON Path",
                                    "Runtime Variable",
                                ];
                                egui::ComboBox::from_id_salt("cond_left_kind")
                                    .selected_text(op_labels[op_kind])
                                    .width(ui.available_width())
                                    .show_ui(ui, |ui| {
                                        for (i, lbl) in op_labels.iter().enumerate() {
                                            ui.selectable_value(&mut chosen_kind, i, *lbl);
                                        }
                                    });
                                if chosen_kind != op_kind {
                                    cond_cfg.left = match chosen_kind {
                                        0 => ConditionOperand::LastStatus,
                                        1 => ConditionOperand::LastResponseTimeMs,
                                        2 => ConditionOperand::LastNodePassed,
                                        3 => ConditionOperand::LastJsonPath {
                                            path: "$.status".to_string(),
                                        },
                                        _ => ConditionOperand::Variable {
                                            name: "access_token".to_string(),
                                        },
                                    };
                                }

                                match &mut cond_cfg.left {
                                    ConditionOperand::LastJsonPath { path } => {
                                        ui.add_space(4.0);
                                        ui.label(RichText::new("JSON Path").size(11.0));
                                        ui.add(
                                            egui::TextEdit::singleline(path)
                                                .font(egui::TextStyle::Monospace)
                                                .hint_text("$.data.ok")
                                                .desired_width(ui.available_width()),
                                        );
                                    }
                                    ConditionOperand::Variable { name } => {
                                        ui.add_space(4.0);
                                        ui.label(RichText::new("Variable Name").size(11.0));
                                        ui.add(
                                            egui::TextEdit::singleline(name)
                                                .font(egui::TextStyle::Monospace)
                                                .hint_text("access_token")
                                                .desired_width(ui.available_width()),
                                        );
                                    }
                                    _ => {}
                                }

                                ui.add_space(6.0);
                                ui.label(RichText::new("Operator").size(11.0));
                                egui::ComboBox::from_id_salt("cond_op")
                                    .selected_text(cond_cfg.op.symbol())
                                    .width(ui.available_width())
                                    .show_ui(ui, |ui| {
                                        for op in ComparisonOp::ALL {
                                            ui.selectable_value(&mut cond_cfg.op, op, op.symbol());
                                        }
                                    });

                                if cond_cfg.op.needs_rhs() {
                                    ui.add_space(6.0);
                                    ui.label(RichText::new("Expected Value").size(11.0));
                                    ui.add(
                                        egui::TextEdit::singleline(&mut cond_cfg.right)
                                            .font(egui::TextStyle::Monospace)
                                            .desired_width(ui.available_width()),
                                    );
                                }
                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new(format!("Preview: {}", cond_cfg.summary()))
                                        .size(11.0)
                                        .monospace()
                                        .color(palette.text_secondary),
                                );
                            }
                            FlowNodeKind::Request(req_cfg) => match app.flow_ws.inspector_tab {
                                FlowInspectorTab::General => {
                                    ui.label(RichText::new("Node Name").size(11.5));
                                    ui.add(
                                        egui::TextEdit::singleline(&mut node.name)
                                            .desired_width(ui.available_width()),
                                    );
                                    ui.add_space(4.0);
                                    ui.label(RichText::new("Description").size(11.5));
                                    ui.add(
                                        egui::TextEdit::multiline(&mut node.description)
                                            .desired_rows(2)
                                            .desired_width(ui.available_width()),
                                    );
                                    ui.add_space(6.0);
                                    if ui.checkbox(&mut node.enabled, "Enabled").changed() {
                                        needs_revalidate = true;
                                    }

                                    ui.add_space(8.0);
                                    ui.label(RichText::new("Saved Ruvia Request").strong());
                                    ui.add(
                                        egui::TextEdit::singleline(
                                            &mut app.flow_ws.request_picker_filter,
                                        )
                                        .hint_text("Filter saved requests...")
                                        .desired_width(ui.available_width()),
                                    );
                                    let sel_label = req_cfg
                                        .request_id
                                        .as_deref()
                                        .and_then(|id| req_map.get(id))
                                        .map(|r| format!("[{}] {}", r.method.as_str(), r.name))
                                        .unwrap_or_else(|| {
                                            if req_cfg.overrides.has_standalone_url() {
                                                "Custom Flow-only request".to_string()
                                            } else if req_cfg.request_id.is_some() {
                                                format!("Missing: {}", req_cfg.cached_request_name)
                                            } else {
                                                "Select a saved request (or custom URL)..."
                                                    .to_string()
                                            }
                                        });
                                    let q = app
                                        .flow_ws
                                        .request_picker_filter
                                        .trim()
                                        .to_ascii_lowercase();
                                    egui::ComboBox::from_id_salt("req_node_picker")
                                        .selected_text(sel_label)
                                        .width(ui.available_width())
                                        .show_ui(ui, |ui| {
                                            if ui
                                                .selectable_label(
                                                    req_cfg.request_id.is_none(),
                                                    "(None — Custom Flow-only Request)",
                                                )
                                                .clicked()
                                            {
                                                req_cfg.request_id = None;
                                                req_cfg.cached_request_name.clear();
                                                needs_revalidate = true;
                                            }
                                            for (rid, rname, rmethod, col_name) in &all_requests {
                                                if !q.is_empty()
                                                    && !rname.to_ascii_lowercase().contains(&q)
                                                    && !col_name.to_ascii_lowercase().contains(&q)
                                                {
                                                    continue;
                                                }
                                                let lbl =
                                                    format!("[{rmethod}] {rname} · {col_name}");
                                                let selected = req_cfg.request_id.as_deref()
                                                    == Some(rid.as_str());
                                                if ui.selectable_label(selected, lbl).clicked() {
                                                    req_cfg.request_id = Some(rid.clone());
                                                    req_cfg.cached_request_name = rname.clone();
                                                    if node.name.starts_with("Request ")
                                                        || node.name.is_empty()
                                                    {
                                                        node.name = rname.clone();
                                                    }
                                                    needs_revalidate = true;
                                                }
                                            }
                                        });
                                    ui.add_space(4.0);
                                    if ui
                                        .small_button("+ Create & Link New Request")
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .clicked()
                                    {
                                        create_link_node = Some(node.id.clone());
                                    }

                                    ui.add_space(8.0);
                                    ui.label(RichText::new("On-Failure Override").size(11.5));
                                    let fo_lbl = match req_cfg.failure_override {
                                        None => "Inherit flow setting",
                                        Some(p) => p.label(),
                                    };
                                    egui::ComboBox::from_id_salt("node_failure_override")
                                        .selected_text(fo_lbl)
                                        .width(ui.available_width())
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut req_cfg.failure_override,
                                                None,
                                                "Inherit flow setting",
                                            );
                                            ui.selectable_value(
                                                &mut req_cfg.failure_override,
                                                Some(FlowFailurePolicy::StopFlow),
                                                FlowFailurePolicy::StopFlow.label(),
                                            );
                                            ui.selectable_value(
                                                &mut req_cfg.failure_override,
                                                Some(FlowFailurePolicy::ContinueIfPossible),
                                                FlowFailurePolicy::ContinueIfPossible.label(),
                                            );
                                        });

                                    // Debugger Breakpoints
                                    ui.add_space(8.0);
                                    ui.separator();
                                    ui.label(RichText::new("Debugger Breakpoints").strong().size(11.5));
                                    ui.checkbox(&mut node.breakpoint.before, "Pause before node");
                                    ui.checkbox(&mut node.breakpoint.after, "Pause after node");
                                    ui.checkbox(&mut node.breakpoint.on_failure, "Pause on node failure");
                                    ui.checkbox(
                                        &mut node.breakpoint.on_assertion_failure,
                                        "Pause on assertion failure",
                                    );

                                    ui.add_space(10.0);
                                    if ui
                                        .add_enabled(
                                            !app.flow_ws.is_running,
                                            egui::Button::new(
                                                RichText::new("Run Selected Node")
                                                    .color(palette.accent_fg),
                                            )
                                            .fill(palette.accent),
                                        )
                                        .on_hover_text(
                                            "Runs this node using current runtime variables",
                                        )
                                        .clicked()
                                    {
                                        run_single_node = Some(node.id.clone());
                                    }
                                }
                                FlowInspectorTab::Second => {
                                    // Saved Request Summary + Flow-Local Request & Header Override Editor
                                    let base_req = req_cfg
                                        .request_id
                                        .as_deref()
                                        .and_then(|id| req_map.get(id));

                                    if let Some(req) = base_req {
                                        egui::Frame::NONE
                                            .fill(palette.bg_surface)
                                            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                                            .corner_radius(CornerRadius::same(6))
                                            .inner_margin(egui::Margin::same(8))
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    ui.label(
                                                        RichText::new(req.method.as_str())
                                                            .monospace()
                                                            .strong()
                                                            .color(palette.method_color(&req.method)),
                                                    );
                                                    ui.label(RichText::new(&req.name).strong());
                                                    ui.with_layout(
                                                        egui::Layout::right_to_left(
                                                            egui::Align::Center,
                                                        ),
                                                        |ui| {
                                                            if ui
                                                                .small_button("Open in Editor")
                                                                .on_hover_cursor(
                                                                    egui::CursorIcon::PointingHand,
                                                                )
                                                                .clicked()
                                                            {
                                                                open_request_id =
                                                                    Some(req.id.clone());
                                                            }
                                                        },
                                                    );
                                                });
                                                ui.label(
                                                    RichText::new(&req.url)
                                                        .size(10.5)
                                                        .monospace()
                                                        .color(palette.text_muted),
                                                );
                                            });
                                        ui.add_space(6.0);
                                    }

                                    // Flow-local Request & Header Editor (Collection request untouched!)
                                    egui::Frame::NONE
                                        .fill(palette.bg_surface)
                                        .stroke(Stroke::new(
                                            1.0_f32,
                                            if req_cfg.overrides.has_any() {
                                                palette.accent.gamma_multiply(0.6)
                                            } else {
                                                palette.border_subtle
                                            },
                                        ))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(egui::Margin::same(8))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new("Flow-Local Request & Headers")
                                                        .size(11.5)
                                                        .strong()
                                                        .color(palette.text_primary),
                                                );
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        if req_cfg.overrides.has_any()
                                                            && ui
                                                                .small_button("Reset")
                                                                .on_hover_text(
                                                                    "Clear flow-local overrides",
                                                                )
                                                                .clicked()
                                                        {
                                                            req_cfg.overrides =
                                                                FlowRequestOverrides::default();
                                                            needs_revalidate = true;
                                                        }
                                                    },
                                                );
                                            });
                                            ui.label(
                                                RichText::new(
                                                    "Edits here apply ONLY inside this Flow; the saved request in Collections is never modified.",
                                                )
                                                .size(10.0)
                                                .color(palette.text_muted),
                                            );
                                            ui.add_space(6.0);
                                            if render_request_overrides_editor(
                                                ui,
                                                &mut req_cfg.overrides,
                                                base_req,
                                                &node.id,
                                                palette,
                                            ) {
                                                needs_revalidate = true;
                                            }
                                        });

                                    ui.add_space(8.0);
                                    ui.checkbox(
                                        &mut req_cfg.inherit_environment,
                                        "Inherit active environment variables",
                                    );
                                    ui.checkbox(
                                        &mut req_cfg.inherit_auth,
                                        "Inherit saved request auth",
                                    );
                                    ui.add_space(4.0);
                                    let mut has_to = req_cfg.timeout_override_ms.is_some();
                                    if ui
                                        .checkbox(&mut has_to, "Override timeout (ms)")
                                        .changed()
                                    {
                                        req_cfg.timeout_override_ms =
                                            if has_to { Some(15_000) } else { None };
                                    }
                                    if let Some(ref mut ms) = req_cfg.timeout_override_ms {
                                        ui.add(
                                            egui::DragValue::new(ms)
                                                .range(100..=300_000)
                                                .speed(250),
                                        );
                                    }
                                }
                                FlowInspectorTab::Third => {
                                    render_node_assertions_editor(
                                        ui,
                                        &mut req_cfg.assertions,
                                        &schemas_snapshot,
                                        palette,
                                    );
                                }
                                FlowInspectorTab::Fourth => {
                                    if !last_json_suggestions.is_empty() {
                                        egui::CollapsingHeader::new(
                                            RichText::new(format!(
                                                "Quick Pick from Last Response ({} fields)",
                                                last_json_suggestions.len()
                                            ))
                                            .size(11.5)
                                            .strong()
                                            .color(palette.accent),
                                        )
                                        .id_salt(("quick_pick_resp", &node.id))
                                        .default_open(true)
                                        .show(ui, |ui| {
                                            egui::ScrollArea::vertical()
                                                .id_salt(("quick_pick_scroll", &node.id))
                                                .max_height(130.0)
                                                .show(ui, |ui| {
                                                    for (path, key_hint, val_preview) in
                                                        &last_json_suggestions
                                                    {
                                                        ui.horizontal(|ui| {
                                                            if ui
                                                                .small_button("+ Var")
                                                                .on_hover_cursor(
                                                                    egui::CursorIcon::PointingHand,
                                                                )
                                                                .on_hover_text(format!(
                                                                    "Extract {path} -> {{{{{key_hint}}}}}"
                                                                ))
                                                                .clicked()
                                                            {
                                                                quick_extract = Some((
                                                                    node.id.clone(),
                                                                    path.clone(),
                                                                    key_hint.clone(),
                                                                ));
                                                            }
                                                            ui.label(
                                                                RichText::new(path)
                                                                    .size(10.5)
                                                                    .monospace()
                                                                    .color(palette.syntax_key),
                                                            );
                                                            ui.label(
                                                                RichText::new(format!(
                                                                    "= {val_preview}"
                                                                ))
                                                                .size(10.0)
                                                                .monospace()
                                                                .color(palette.text_muted),
                                                            );
                                                        });
                                                    }
                                                });
                                        });
                                        ui.add_space(6.0);
                                        ui.separator();
                                    }

                                    if render_extractions_editor(
                                        ui,
                                        &mut req_cfg.extractions,
                                        palette,
                                    ) {
                                        needs_revalidate = true;
                                    }
                                }
                            },
                        }
                    }
                }
            }
        });

    if let Some((nid, path, key_hint)) = quick_extract {
        app.quick_add_extraction_to_node(&nid, ExtractionSource::JsonBody, &path, &key_hint);
    }
    if needs_revalidate {
        app.flow_ws.revalidate(&known_ids);
    }
    if delete_selection {
        delete_selected_flow_item(app);
    }
    if let Some(rid) = open_request_id {
        app.open_request_from_flow(&rid);
    }
    if let Some(nid) = create_link_node {
        app.create_and_link_request_for_flow_node(&nid);
    }
    if let Some(nid) = run_single_node {
        app.request_run_active_flow(Some(nid), ctx);
    }
}

/// Flow-local Method, URL, Headers, Params, Auth, and Body override editor.
/// Never touches any saved Collection request!
pub fn render_request_overrides_editor(
    ui: &mut Ui,
    overrides: &mut FlowRequestOverrides,
    base_req: Option<&crate::core::request::ApiRequest>,
    id_prefix: &str,
    palette: ThemePalette,
) -> bool {
    let mut changed = false;

    // 1. Method + URL override
    ui.horizontal(|ui| {
        let method_lbl = match &overrides.method {
            Some(m) => m.as_str().to_string(),
            None => match base_req {
                Some(r) => format!("Inherit ({})", r.method.as_str()),
                None => "GET".to_string(),
            },
        };
        egui::ComboBox::from_id_salt((id_prefix, "ov_method"))
            .selected_text(method_lbl)
            .width(96.0)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_value(&mut overrides.method, None, "Inherit")
                    .changed()
                {
                    changed = true;
                }
                for m in HttpMethod::STANDARD {
                    let lbl = m.as_str().to_string();
                    if ui
                        .selectable_value(&mut overrides.method, Some(m), lbl)
                        .changed()
                    {
                        changed = true;
                    }
                }
            });

        let mut url_buf = overrides.url.clone().unwrap_or_default();
        let hint = base_req
            .map(|r| r.url.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("https://api.example.com/{{path}}");
        if ui
            .add(
                egui::TextEdit::singleline(&mut url_buf)
                    .font(egui::TextStyle::Monospace)
                    .hint_text(hint)
                    .desired_width(ui.available_width()),
            )
            .changed()
        {
            overrides.url = if url_buf.is_empty() {
                None
            } else {
                Some(url_buf)
            };
            changed = true;
        }
    });

    // 2. Flow-Local Headers Editor
    ui.add_space(6.0);
    egui::CollapsingHeader::new(
        RichText::new(format!("Headers ({})", overrides.headers.len()))
            .size(11.0)
            .strong(),
    )
    .id_salt((id_prefix, "ov_headers"))
    .default_open(true)
    .show(ui, |ui| {
        changed |= ui
            .checkbox(
                &mut overrides.replace_headers,
                "Replace saved headers (unchecked = merge/override by key)",
            )
            .changed();
        let mut rm = None;
        for (idx, h) in overrides.headers.iter_mut().enumerate() {
            ui.push_id((id_prefix, "ov_h", idx), |ui| {
                ui.horizontal(|ui| {
                    changed |= ui.checkbox(&mut h.enabled, "").changed();
                    let w = ((ui.available_width() - 32.0) * 0.45).max(56.0);
                    changed |= ui
                        .add(
                            egui::TextEdit::singleline(&mut h.key)
                                .font(egui::TextStyle::Monospace)
                                .hint_text("Header")
                                .desired_width(w),
                        )
                        .changed();
                    changed |= ui
                        .add(
                            egui::TextEdit::singleline(&mut h.value)
                                .font(egui::TextStyle::Monospace)
                                .hint_text("Value / {{var}}")
                                .desired_width(w),
                        )
                        .changed();
                    if icons::button(
                        ui,
                        Icon::Trash,
                        18.0,
                        palette.text_muted,
                        palette.danger_soft,
                        "Remove header",
                    )
                    .clicked()
                    {
                        rm = Some(idx);
                    }
                });
            });
        }
        if let Some(i) = rm {
            overrides.headers.remove(i);
            changed = true;
        }
        ui.horizontal(|ui| {
            if ui.small_button("+ Add Header").clicked() {
                overrides.headers.push(KeyValuePair::empty());
                changed = true;
            }
            if ui
                .small_button("+ Bearer {{access_token}}")
                .on_hover_text("Insert Authorization: Bearer {{access_token}} header")
                .clicked()
            {
                overrides.headers.push(KeyValuePair::new(
                    "Authorization",
                    "Bearer {{access_token}}",
                ));
                changed = true;
            }
        });
    });

    // 3. Flow-Local Query Params Editor
    egui::CollapsingHeader::new(
        RichText::new(format!("Query Params ({})", overrides.params.len()))
            .size(11.0)
            .strong(),
    )
    .id_salt((id_prefix, "ov_params"))
    .default_open(!overrides.params.is_empty())
    .show(ui, |ui| {
        changed |= ui
            .checkbox(&mut overrides.replace_params, "Replace saved query params")
            .changed();
        let mut rm = None;
        for (idx, p) in overrides.params.iter_mut().enumerate() {
            ui.push_id((id_prefix, "ov_p", idx), |ui| {
                ui.horizontal(|ui| {
                    changed |= ui.checkbox(&mut p.enabled, "").changed();
                    let w = ((ui.available_width() - 32.0) * 0.45).max(56.0);
                    changed |= ui
                        .add(
                            egui::TextEdit::singleline(&mut p.key)
                                .font(egui::TextStyle::Monospace)
                                .hint_text("param")
                                .desired_width(w),
                        )
                        .changed();
                    changed |= ui
                        .add(
                            egui::TextEdit::singleline(&mut p.value)
                                .font(egui::TextStyle::Monospace)
                                .hint_text("value / {{var}}")
                                .desired_width(w),
                        )
                        .changed();
                    if icons::button(
                        ui,
                        Icon::Trash,
                        18.0,
                        palette.text_muted,
                        palette.danger_soft,
                        "Remove param",
                    )
                    .clicked()
                    {
                        rm = Some(idx);
                    }
                });
            });
        }
        if let Some(i) = rm {
            overrides.params.remove(i);
            changed = true;
        }
        if ui.small_button("+ Add Param").clicked() {
            overrides.params.push(KeyValuePair::empty());
            changed = true;
        }
    });

    // 4. Flow-Local Body Override Editor
    egui::CollapsingHeader::new(
        RichText::new(if overrides.body.is_some() {
            "Body Override (Active)"
        } else {
            "Body Override (Inherit)"
        })
        .size(11.0)
        .strong(),
    )
    .id_salt((id_prefix, "ov_body"))
    .default_open(overrides.body.is_some())
    .show(ui, |ui| {
        let cur_kind = match &overrides.body {
            None => 0,
            Some(RequestBody::None) => 1,
            Some(RequestBody::Json(_)) => 2,
            Some(RequestBody::Text(_)) => 3,
            Some(RequestBody::FormUrlEncoded(_)) => 4,
            Some(_) => 3,
        };
        let mut next_kind = cur_kind;
        let labels = ["Inherit Saved", "None", "JSON", "Text", "Form URL-Encoded"];
        egui::ComboBox::from_id_salt((id_prefix, "ov_body_kind"))
            .selected_text(labels[cur_kind])
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for (i, lbl) in labels.iter().enumerate() {
                    ui.selectable_value(&mut next_kind, i, *lbl);
                }
            });
        if next_kind != cur_kind {
            overrides.body = match next_kind {
                0 => None,
                1 => Some(RequestBody::None),
                2 => Some(RequestBody::Json("{\n  \n}".to_string())),
                3 => Some(RequestBody::Text(String::new())),
                _ => Some(RequestBody::FormUrlEncoded(vec![KeyValuePair::empty()])),
            };
            changed = true;
        }
        match &mut overrides.body {
            Some(RequestBody::Json(ref mut s))
            | Some(RequestBody::Text(ref mut s))
            | Some(RequestBody::Xml(ref mut s))
            | Some(RequestBody::Html(ref mut s)) => {
                changed |= ui
                    .add(
                        egui::TextEdit::multiline(s)
                            .font(egui::TextStyle::Monospace)
                            .desired_rows(5)
                            .desired_width(ui.available_width()),
                    )
                    .changed();
            }
            Some(RequestBody::FormUrlEncoded(ref mut items)) => {
                let mut rm = None;
                for (idx, kv) in items.iter_mut().enumerate() {
                    ui.push_id((id_prefix, "ov_f", idx), |ui| {
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut kv.enabled, "");
                            let w = ((ui.available_width() - 32.0) * 0.45).max(56.0);
                            ui.add(egui::TextEdit::singleline(&mut kv.key).desired_width(w));
                            ui.add(egui::TextEdit::singleline(&mut kv.value).desired_width(w));
                            if icons::button(
                                ui,
                                Icon::Trash,
                                18.0,
                                palette.text_muted,
                                palette.danger_soft,
                                "Remove",
                            )
                            .clicked()
                            {
                                rm = Some(idx);
                            }
                        });
                    });
                }
                if let Some(i) = rm {
                    items.remove(i);
                }
                if ui.small_button("+ Add Form Field").clicked() {
                    items.push(KeyValuePair::empty());
                }
            }
            _ => {}
        }
    });

    // 5. Flow-Local Auth Override Editor
    egui::CollapsingHeader::new(
        RichText::new(if overrides.auth.is_some() {
            "Auth Override (Active)"
        } else {
            "Auth Override (Inherit)"
        })
        .size(11.0)
        .strong(),
    )
    .id_salt((id_prefix, "ov_auth"))
    .default_open(overrides.auth.is_some())
    .show(ui, |ui| {
        let cur_a = match &overrides.auth {
            None => 0,
            Some(AuthConfig::None) => 1,
            Some(AuthConfig::Bearer { .. }) => 2,
            Some(AuthConfig::ApiKey { .. }) => 3,
            Some(AuthConfig::Basic { .. }) => 4,
            Some(_) => 2,
        };
        let mut next_a = cur_a;
        let a_labels = [
            "Inherit Saved",
            "No Auth",
            "Bearer Token",
            "API Key Header",
            "Basic Auth",
        ];
        egui::ComboBox::from_id_salt((id_prefix, "ov_auth_kind"))
            .selected_text(a_labels[cur_a])
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for (i, lbl) in a_labels.iter().enumerate() {
                    ui.selectable_value(&mut next_a, i, *lbl);
                }
            });
        if next_a != cur_a {
            overrides.auth = match next_a {
                0 => None,
                1 => Some(AuthConfig::None),
                2 => Some(AuthConfig::Bearer {
                    token: "{{access_token}}".to_string(),
                }),
                3 => Some(AuthConfig::ApiKey {
                    key: "X-API-Key".to_string(),
                    value: "{{api_key}}".to_string(),
                    location: ApiKeyLocation::Header,
                }),
                _ => Some(AuthConfig::Basic {
                    username: String::new(),
                    password: String::new(),
                }),
            };
            changed = true;
        }
        match &mut overrides.auth {
            Some(AuthConfig::Bearer { token }) => {
                changed |= ui
                    .add(
                        egui::TextEdit::singleline(token)
                            .font(egui::TextStyle::Monospace)
                            .hint_text("{{access_token}}")
                            .desired_width(ui.available_width()),
                    )
                    .changed();
            }
            Some(AuthConfig::ApiKey { key, value, .. }) => {
                changed |= ui
                    .add(
                        egui::TextEdit::singleline(key)
                            .hint_text("X-API-Key")
                            .desired_width(ui.available_width()),
                    )
                    .changed();
                changed |= ui
                    .add(
                        egui::TextEdit::singleline(value)
                            .font(egui::TextStyle::Monospace)
                            .hint_text("{{api_key}}")
                            .desired_width(ui.available_width()),
                    )
                    .changed();
            }
            Some(AuthConfig::Basic { username, password }) => {
                changed |= ui
                    .add(
                        egui::TextEdit::singleline(username)
                            .hint_text("username")
                            .desired_width(ui.available_width()),
                    )
                    .changed();
                changed |= ui
                    .add(
                        egui::TextEdit::singleline(password)
                            .password(true)
                            .hint_text("password / {{password}}")
                            .desired_width(ui.available_width()),
                    )
                    .changed();
            }
            _ => {}
        }
    });

    changed
}

pub fn render_execution_settings(
    ui: &mut Ui,
    settings: &mut crate::core::flow::FlowExecutionSettings,
    palette: ThemePalette,
) {
    ui.label(
        RichText::new("Run mode: Sequential (safe graph order)")
            .size(11.5)
            .color(palette.text_secondary),
    );
    ui.add_space(6.0);

    ui.label(RichText::new("On Node Failure").size(11.5));
    egui::ComboBox::from_id_salt("flow_failure_policy")
        .selected_text(settings.on_failure.label())
        .width(ui.available_width())
        .show_ui(ui, |ui| {
            ui.selectable_value(
                &mut settings.on_failure,
                FlowFailurePolicy::StopFlow,
                FlowFailurePolicy::StopFlow.label(),
            );
            ui.selectable_value(
                &mut settings.on_failure,
                FlowFailurePolicy::ContinueIfPossible,
                FlowFailurePolicy::ContinueIfPossible.label(),
            );
        });

    ui.add_space(6.0);
    ui.checkbox(&mut settings.retry_enabled, "Enable bounded retry");
    if settings.retry_enabled {
        ui.horizontal(|ui| {
            ui.label("Retries (max 5):");
            ui.add(egui::DragValue::new(&mut settings.retry_count).range(1..=5));
        });
        ui.horizontal(|ui| {
            ui.label("Retry delay (ms):");
            ui.add(
                egui::DragValue::new(&mut settings.retry_delay_ms)
                    .range(0..=30_000)
                    .speed(100),
            );
        });
        ui.checkbox(
            &mut settings.allow_retry_non_idempotent,
            "Allow retry on POST/PUT/PATCH/DELETE",
        );
        if settings.allow_retry_non_idempotent {
            ui.label(
                RichText::new("Warning: Retrying non-idempotent requests may create duplicates.")
                    .size(10.5)
                    .color(palette.warning),
            );
        }
    }

    ui.add_space(6.0);
    let mut has_timeout = settings.timeout_ms.is_some();
    if ui
        .checkbox(&mut has_timeout, "Per-request timeout override (ms)")
        .changed()
    {
        settings.timeout_ms = if has_timeout { Some(30_000) } else { None };
    }
    if let Some(ref mut ms) = settings.timeout_ms {
        ui.add(egui::DragValue::new(ms).range(100..=300_000).speed(250));
    }

    ui.horizontal(|ui| {
        ui.label("Delay between nodes (ms):");
        ui.add(
            egui::DragValue::new(&mut settings.step_delay_ms)
                .range(0..=30_000)
                .speed(50),
        );
    });

    ui.add_space(6.0);
    ui.checkbox(
        &mut settings.require_prod_confirmation,
        "Require confirmation on Production / DELETE",
    );
    ui.checkbox(
        &mut settings.store_response_bodies,
        "Retain redacted response bodies in persisted reports",
    );
    ui.horizontal(|ui| {
        ui.label("Debugger max pause (sec):");
        ui.add(
            egui::DragValue::new(&mut settings.debug_max_pause_secs)
                .range(30..=3600)
                .speed(10),
        );
    });

    ui.add_space(6.0);
    ui.label(RichText::new("Final Business Result Policy").size(11.5));
    egui::ComboBox::from_id_salt("flow_final_policy")
        .selected_text(settings.final_result_policy.label())
        .width(ui.available_width())
        .show_ui(ui, |ui| {
            ui.selectable_value(
                &mut settings.final_result_policy,
                FlowFinalResultPolicy::AllNodesAndAssertionsPass,
                FlowFinalResultPolicy::AllNodesAndAssertionsPass.label(),
            );
            ui.selectable_value(
                &mut settings.final_result_policy,
                FlowFinalResultPolicy::EndNodeReachedAndAssertionsPass,
                FlowFinalResultPolicy::EndNodeReachedAndAssertionsPass.label(),
            );
        });
}

pub fn render_node_assertions_editor(
    ui: &mut Ui,
    rules: &mut Vec<NodeAssertionRule>,
    schemas: &[FlowSchemaDefinition],
    palette: ThemePalette,
) {
    let mut remove_idx = None;
    for (idx, rule) in rules.iter_mut().enumerate() {
        ui.push_id(("node_assert", idx), |ui| {
            egui::Frame::NONE
                .fill(palette.bg_surface)
                .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                .corner_radius(CornerRadius::same(5))
                .inner_margin(egui::Margin::same(6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut rule.enabled, "");
                        ui.label(
                            RichText::new(rule.assertion.kind_name())
                                .size(11.0)
                                .strong(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if icons::button(
                                ui,
                                Icon::Trash,
                                18.0,
                                palette.text_muted,
                                palette.danger_soft,
                                "Remove assertion",
                            )
                            .clicked()
                            {
                                remove_idx = Some(idx);
                            }
                        });
                    });
                    match &mut rule.assertion {
                        NodeAssertion::StatusEquals { expected } => {
                            ui.add(egui::DragValue::new(expected).range(100..=599));
                        }
                        NodeAssertion::StatusInRange { min, max } => {
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(min).range(100..=599));
                                ui.label("..");
                                ui.add(egui::DragValue::new(max).range(100..=599));
                            });
                        }
                        NodeAssertion::ResponseTimeLessThan { max_ms } => {
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(max_ms).range(1..=120_000));
                                ui.label("ms (request duration)");
                            });
                        }
                        NodeAssertion::ResponseSizeLessThan { max_bytes } => {
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(max_bytes).range(1..=100_000_000));
                                ui.label("bytes");
                            });
                        }
                        NodeAssertion::HeaderExists { name } => {
                            ui.add(
                                egui::TextEdit::singleline(name)
                                    .hint_text("Header name")
                                    .desired_width(ui.available_width()),
                            );
                        }
                        NodeAssertion::HeaderEquals { name, expected } => {
                            ui.add(
                                egui::TextEdit::singleline(name)
                                    .hint_text("Header name")
                                    .desired_width(ui.available_width()),
                            );
                            ui.add(
                                egui::TextEdit::singleline(expected)
                                    .hint_text("Expected value")
                                    .desired_width(ui.available_width()),
                            );
                        }
                        NodeAssertion::BodyContains { needle }
                        | NodeAssertion::BodyNotContains { needle } => {
                            ui.add(
                                egui::TextEdit::singleline(needle)
                                    .hint_text("Substring")
                                    .desired_width(ui.available_width()),
                            );
                        }
                        NodeAssertion::BodyMatchesRegex { pattern } => {
                            ui.add(
                                egui::TextEdit::singleline(pattern)
                                    .font(egui::TextStyle::Monospace)
                                    .hint_text("Regex pattern")
                                    .desired_width(ui.available_width()),
                            );
                        }
                        NodeAssertion::JsonPathExists { path } => {
                            ui.add(
                                egui::TextEdit::singleline(path)
                                    .font(egui::TextStyle::Monospace)
                                    .hint_text("$.data.token")
                                    .desired_width(ui.available_width()),
                            );
                        }
                        NodeAssertion::JsonPathEquals { path, expected } => {
                            ui.add(
                                egui::TextEdit::singleline(path)
                                    .font(egui::TextStyle::Monospace)
                                    .hint_text("$.data.status")
                                    .desired_width(ui.available_width()),
                            );
                            ui.add(
                                egui::TextEdit::singleline(expected)
                                    .font(egui::TextStyle::Monospace)
                                    .hint_text("Expected value")
                                    .desired_width(ui.available_width()),
                            );
                        }
                        NodeAssertion::JsonPathNumericCompare { path, op, expected } => {
                            ui.add(
                                egui::TextEdit::singleline(path)
                                    .font(egui::TextStyle::Monospace)
                                    .hint_text("$.data.rank")
                                    .desired_width(ui.available_width()),
                            );
                            ui.horizontal(|ui| {
                                egui::ComboBox::from_id_salt(("num_op", idx))
                                    .selected_text(op.symbol())
                                    .width(64.0)
                                    .show_ui(ui, |ui| {
                                        for c in [
                                            ComparisonOp::Equals,
                                            ComparisonOp::NotEquals,
                                            ComparisonOp::Gt,
                                            ComparisonOp::Gte,
                                            ComparisonOp::Lt,
                                            ComparisonOp::Lte,
                                        ] {
                                            ui.selectable_value(op, c, c.symbol());
                                        }
                                    });
                                ui.add(egui::DragValue::new(expected).speed(0.5));
                            });
                        }
                        NodeAssertion::VariableExists { name } => {
                            ui.add(
                                egui::TextEdit::singleline(name)
                                    .font(egui::TextStyle::Monospace)
                                    .hint_text("Variable name")
                                    .desired_width(ui.available_width()),
                            );
                        }
                        NodeAssertion::VariableEquals { name, expected } => {
                            ui.add(
                                egui::TextEdit::singleline(name)
                                    .font(egui::TextStyle::Monospace)
                                    .hint_text("Variable name")
                                    .desired_width(ui.available_width()),
                            );
                            ui.add(
                                egui::TextEdit::singleline(expected)
                                    .font(egui::TextStyle::Monospace)
                                    .hint_text("Expected value")
                                    .desired_width(ui.available_width()),
                            );
                        }
                        NodeAssertion::JsonSchemaValid {
                            schema_id,
                            inline_schema,
                        } => {
                            ui.label(
                                RichText::new(SUPPORTED_SCHEMA_DRAFT)
                                    .size(9.5)
                                    .color(palette.text_muted),
                            );
                            let cur_name = schema_id
                                .as_deref()
                                .and_then(|sid| schemas.iter().find(|s| s.id == sid))
                                .map(|s| s.name.as_str())
                                .unwrap_or("Inline JSON Schema");
                            egui::ComboBox::from_id_salt(("schema_pick", idx))
                                .selected_text(cur_name)
                                .width(ui.available_width())
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(schema_id, None, "Inline JSON Schema");
                                    for s in schemas {
                                        ui.selectable_value(schema_id, Some(s.id.clone()), &s.name);
                                    }
                                });
                            if schema_id.is_none() {
                                let raw = inline_schema.get_or_insert_with(|| {
                                    "{\n  \"type\": \"object\",\n  \"required\": [\"data\"]\n}"
                                        .to_string()
                                });
                                ui.add(
                                    egui::TextEdit::multiline(raw)
                                        .font(egui::TextStyle::Monospace)
                                        .desired_rows(4)
                                        .desired_width(ui.available_width()),
                                );
                                match parse_and_validate_schema(raw) {
                                    Ok(_) => {
                                        ui.label(
                                            RichText::new("Schema syntax OK")
                                                .size(10.0)
                                                .color(palette.success),
                                        );
                                    }
                                    Err(err) => {
                                        ui.label(
                                            RichText::new(err).size(10.0).color(palette.danger),
                                        );
                                    }
                                }
                            }
                        }
                    }
                });
            ui.add_space(4.0);
        });
    }
    if let Some(idx) = remove_idx {
        rules.remove(idx);
    }

    ui.menu_button("+ Add Assertion", |ui| {
        if ui.button("Status Equals (200)").clicked() {
            rules.push(NodeAssertionRule::new(NodeAssertion::StatusEquals {
                expected: 200,
            }));
            ui.close_menu();
        }
        if ui.button("Perf: Response Time < 1000 ms").clicked() {
            rules.push(NodeAssertionRule::new(
                NodeAssertion::ResponseTimeLessThan { max_ms: 1000 },
            ));
            ui.close_menu();
        }
        if ui.button("Perf: Response Size < 1 MB").clicked() {
            rules.push(NodeAssertionRule::new(
                NodeAssertion::ResponseSizeLessThan {
                    max_bytes: 1_048_576,
                },
            ));
            ui.close_menu();
        }
        if ui.button("JSON Schema Valid").clicked() {
            rules.push(NodeAssertionRule::new(NodeAssertion::JsonSchemaValid {
                schema_id: schemas.first().map(|s| s.id.clone()),
                inline_schema: Some(
                    "{\n  \"type\": \"object\",\n  \"required\": [\"data\"]\n}".to_string(),
                ),
            }));
            ui.close_menu();
        }
        if ui.button("Header Exists").clicked() {
            rules.push(NodeAssertionRule::new(NodeAssertion::HeaderExists {
                name: "content-type".to_string(),
            }));
            ui.close_menu();
        }
        if ui.button("Header Equals").clicked() {
            rules.push(NodeAssertionRule::new(NodeAssertion::HeaderEquals {
                name: "content-type".to_string(),
                expected: "application/json".to_string(),
            }));
            ui.close_menu();
        }
        if ui.button("Body Contains").clicked() {
            rules.push(NodeAssertionRule::new(NodeAssertion::BodyContains {
                needle: String::new(),
            }));
            ui.close_menu();
        }
        if ui.button("JSON Path Exists").clicked() {
            rules.push(NodeAssertionRule::new(NodeAssertion::JsonPathExists {
                path: "$.data".to_string(),
            }));
            ui.close_menu();
        }
        if ui.button("JSON Path Equals").clicked() {
            rules.push(NodeAssertionRule::new(NodeAssertion::JsonPathEquals {
                path: "$.status".to_string(),
                expected: "ok".to_string(),
            }));
            ui.close_menu();
        }
        if ui.button("JSON Numeric Comparison").clicked() {
            rules.push(NodeAssertionRule::new(
                NodeAssertion::JsonPathNumericCompare {
                    path: "$.data.count".to_string(),
                    op: ComparisonOp::Gt,
                    expected: 0.0,
                },
            ));
            ui.close_menu();
        }
        if ui.button("Variable Exists").clicked() {
            rules.push(NodeAssertionRule::new(NodeAssertion::VariableExists {
                name: "access_token".to_string(),
            }));
            ui.close_menu();
        }
        if ui.button("Variable Equals").clicked() {
            rules.push(NodeAssertionRule::new(NodeAssertion::VariableEquals {
                name: String::new(),
                expected: String::new(),
            }));
            ui.close_menu();
        }
    });
}

fn render_extractions_editor(
    ui: &mut Ui,
    extractions: &mut Vec<OutputExtraction>,
    palette: ThemePalette,
) -> bool {
    let mut changed = false;
    ui.label(
        RichText::new("Extract values from response into isolated runtime variables (or click '+ Var' in Response JSON Tree / Headers).")
            .size(11.0)
            .color(palette.text_secondary),
    );
    ui.add_space(6.0);

    let mut remove_idx = None;
    for (idx, ext) in extractions.iter_mut().enumerate() {
        ui.push_id(("ext_item", idx), |ui| {
            egui::Frame::NONE
                .fill(palette.bg_surface)
                .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                .corner_radius(CornerRadius::same(5))
                .inner_margin(egui::Margin::same(6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        changed |= ui.checkbox(&mut ext.enabled, "").changed();
                        egui::ComboBox::from_id_salt(("ext_src", idx))
                            .selected_text(ext.source.label())
                            .width(120.0)
                            .show_ui(ui, |ui| {
                                for s in ExtractionSource::ALL {
                                    changed |= ui
                                        .selectable_value(&mut ext.source, s, s.label())
                                        .changed();
                                }
                            });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if icons::button(
                                ui,
                                Icon::Trash,
                                18.0,
                                palette.text_muted,
                                palette.danger_soft,
                                "Remove extraction",
                            )
                            .clicked()
                            {
                                remove_idx = Some(idx);
                            }
                        });
                    });
                    if ext.source.needs_selector() {
                        changed |= ui
                            .add(
                                egui::TextEdit::singleline(&mut ext.selector)
                                    .font(egui::TextStyle::Monospace)
                                    .hint_text(if ext.source == ExtractionSource::JsonBody {
                                        "$.data.token"
                                    } else {
                                        "X-Request-Id"
                                    })
                                    .desired_width(ui.available_width()),
                            )
                            .changed();
                    }
                    changed |= ui
                        .add(
                            egui::TextEdit::singleline(&mut ext.variable_name)
                                .font(egui::TextStyle::Monospace)
                                .hint_text("Save as variable (e.g. access_token)")
                                .desired_width(ui.available_width()),
                        )
                        .changed();
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut ext.is_secret, "Secret");
                        ui.checkbox(&mut ext.required, "Required");
                    });
                });
            ui.add_space(4.0);
        });
    }
    if let Some(idx) = remove_idx {
        extractions.remove(idx);
        changed = true;
    }

    if ui.button("+ Add Output Extraction").clicked() {
        extractions.push(OutputExtraction::json_path(
            "$.data.token",
            "access_token",
            true,
        ));
        changed = true;
    }
    changed
}

pub fn render_flow_assertions_editor(
    ui: &mut Ui,
    rules: &mut Vec<FlowAssertionRule>,
    node_opts: &[(String, String)],
    palette: ThemePalette,
) {
    let mut remove_idx = None;
    for (idx, rule) in rules.iter_mut().enumerate() {
        ui.push_id(("flow_assert", idx), |ui| {
            egui::Frame::NONE
                .fill(palette.bg_surface)
                .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                .corner_radius(CornerRadius::same(5))
                .inner_margin(egui::Margin::same(6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut rule.enabled, "");
                        ui.label(RichText::new(rule.assertion.label()).size(11.0).strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if icons::button(
                                ui,
                                Icon::Trash,
                                18.0,
                                palette.text_muted,
                                palette.danger_soft,
                                "Remove flow assertion",
                            )
                            .clicked()
                            {
                                remove_idx = Some(idx);
                            }
                        });
                    });
                    match &mut rule.assertion {
                        FlowAssertion::VariableExists { name } => {
                            ui.add(
                                egui::TextEdit::singleline(name)
                                    .font(egui::TextStyle::Monospace)
                                    .hint_text("Variable name")
                                    .desired_width(ui.available_width()),
                            );
                        }
                        FlowAssertion::VariableEquals { name, expected } => {
                            ui.add(
                                egui::TextEdit::singleline(name)
                                    .font(egui::TextStyle::Monospace)
                                    .hint_text("Variable name")
                                    .desired_width(ui.available_width()),
                            );
                            ui.add(
                                egui::TextEdit::singleline(expected)
                                    .font(egui::TextStyle::Monospace)
                                    .hint_text("Expected value")
                                    .desired_width(ui.available_width()),
                            );
                        }
                        FlowAssertion::VariableNumericCompare { name, op, expected } => {
                            ui.add(
                                egui::TextEdit::singleline(name)
                                    .font(egui::TextStyle::Monospace)
                                    .hint_text("Variable name")
                                    .desired_width(ui.available_width()),
                            );
                            ui.horizontal(|ui| {
                                egui::ComboBox::from_id_salt(("fnum_op", idx))
                                    .selected_text(op.symbol())
                                    .width(64.0)
                                    .show_ui(ui, |ui| {
                                        for c in [
                                            ComparisonOp::Equals,
                                            ComparisonOp::NotEquals,
                                            ComparisonOp::Gt,
                                            ComparisonOp::Gte,
                                            ComparisonOp::Lt,
                                            ComparisonOp::Lte,
                                        ] {
                                            ui.selectable_value(op, c, c.symbol());
                                        }
                                    });
                                ui.add(egui::DragValue::new(expected).speed(0.5));
                            });
                        }
                        FlowAssertion::NodeSucceeded { node_id } => {
                            let cur = node_opts
                                .iter()
                                .find(|(id, _)| id == node_id)
                                .map(|(_, n)| n.as_str())
                                .unwrap_or("Select node...");
                            egui::ComboBox::from_id_salt(("fnode_ok", idx))
                                .selected_text(cur)
                                .width(ui.available_width())
                                .show_ui(ui, |ui| {
                                    for (nid, nname) in node_opts {
                                        ui.selectable_value(node_id, nid.clone(), nname);
                                    }
                                });
                        }
                        FlowAssertion::NodeStatusEquals { node_id, expected } => {
                            let cur = node_opts
                                .iter()
                                .find(|(id, _)| id == node_id)
                                .map(|(_, n)| n.as_str())
                                .unwrap_or("Select node...");
                            egui::ComboBox::from_id_salt(("fnode_st", idx))
                                .selected_text(cur)
                                .width(ui.available_width())
                                .show_ui(ui, |ui| {
                                    for (nid, nname) in node_opts {
                                        ui.selectable_value(node_id, nid.clone(), nname);
                                    }
                                });
                            ui.add(egui::DragValue::new(expected).range(100..=599));
                        }
                        FlowAssertion::NodeOutputEquals {
                            node_id,
                            path,
                            expected,
                        } => {
                            let cur = node_opts
                                .iter()
                                .find(|(id, _)| id == node_id)
                                .map(|(_, n)| n.as_str())
                                .unwrap_or("Select node...");
                            egui::ComboBox::from_id_salt(("fnode_out", idx))
                                .selected_text(cur)
                                .width(ui.available_width())
                                .show_ui(ui, |ui| {
                                    for (nid, nname) in node_opts {
                                        ui.selectable_value(node_id, nid.clone(), nname);
                                    }
                                });
                            ui.add(
                                egui::TextEdit::singleline(path)
                                    .font(egui::TextStyle::Monospace)
                                    .hint_text("$.data.rank")
                                    .desired_width(ui.available_width()),
                            );
                            ui.add(
                                egui::TextEdit::singleline(expected)
                                    .font(egui::TextStyle::Monospace)
                                    .hint_text("Expected value")
                                    .desired_width(ui.available_width()),
                            );
                        }
                        FlowAssertion::TotalFlowDurationLessThan { max_ms } => {
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(max_ms).range(1..=600_000));
                                ui.label("ms (total flow duration)");
                            });
                        }
                        FlowAssertion::AllExecutedNodesPassed => {}
                    }
                });
            ui.add_space(4.0);
        });
    }
    if let Some(idx) = remove_idx {
        rules.remove(idx);
    }

    let default_nid = node_opts
        .first()
        .map(|(id, _)| id.clone())
        .unwrap_or_default();
    ui.menu_button("+ Add Flow Assertion", |ui| {
        if ui.button("Perf: Total Flow Duration < 5000 ms").clicked() {
            rules.push(FlowAssertionRule::new(
                FlowAssertion::TotalFlowDurationLessThan { max_ms: 5000 },
            ));
            ui.close_menu();
        }
        if ui.button("Variable Exists").clicked() {
            rules.push(FlowAssertionRule::new(FlowAssertion::VariableExists {
                name: "access_token".to_string(),
            }));
            ui.close_menu();
        }
        if ui.button("Variable Equals").clicked() {
            rules.push(FlowAssertionRule::new(FlowAssertion::VariableEquals {
                name: String::new(),
                expected: String::new(),
            }));
            ui.close_menu();
        }
        if ui.button("Variable Numeric Compare").clicked() {
            rules.push(FlowAssertionRule::new(
                FlowAssertion::VariableNumericCompare {
                    name: "rank".to_string(),
                    op: ComparisonOp::Lte,
                    expected: 10.0,
                },
            ));
            ui.close_menu();
        }
        if ui.button("Node Succeeded").clicked() {
            rules.push(FlowAssertionRule::new(FlowAssertion::NodeSucceeded {
                node_id: default_nid.clone(),
            }));
            ui.close_menu();
        }
        if ui.button("Node Output Matches").clicked() {
            rules.push(FlowAssertionRule::new(FlowAssertion::NodeOutputEquals {
                node_id: default_nid,
                path: "$.data.id".to_string(),
                expected: String::new(),
            }));
            ui.close_menu();
        }
        if ui.button("All Executed Nodes Passed").clicked() {
            rules.push(FlowAssertionRule::new(
                FlowAssertion::AllExecutedNodesPassed,
            ));
            ui.close_menu();
        }
    });
}

fn collect_json_leaf_paths(
    val: &Value,
    path: &str,
    out: &mut Vec<(String, String, String)>,
    limit: usize,
) {
    if out.len() >= limit {
        return;
    }
    match val {
        Value::Object(map) => {
            for (k, v) in map {
                let next_path = format!("{path}.{k}");
                match v {
                    Value::Object(_) | Value::Array(_) => {
                        collect_json_leaf_paths(v, &next_path, out, limit);
                    }
                    leaf => {
                        let preview = match leaf {
                            Value::String(s) => truncate_preview(s, 22),
                            other => truncate_preview(&other.to_string(), 22),
                        };
                        out.push((next_path, k.clone(), preview));
                    }
                }
                if out.len() >= limit {
                    return;
                }
            }
        }
        Value::Array(arr) => {
            for (idx, item) in arr.iter().take(3).enumerate() {
                let next_path = format!("{path}[{idx}]");
                collect_json_leaf_paths(item, &next_path, out, limit);
                if out.len() >= limit {
                    return;
                }
            }
        }
        _ => {}
    }
}

fn truncate_preview(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}
