use std::collections::HashMap;

use egui::{
    pos2, vec2, Align2, Color32, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke,
    StrokeKind, Ui, Vec2,
};

use crate::app::flow_state::{CanvasTool, FlowSelection, PendingConnectionDrag};
use crate::app::state::ToastKind;
use crate::app::AppController;
use crate::core::flow::{
    auto_layout_flow, can_connect, ConditionNodeConfig, EdgePort, EndOutcome, FlowEdge, FlowNode,
    FlowNodeKind, NodeExecutionStatus, ValidationSeverity,
};
use crate::ui::icons::{self, Icon};
use crate::ui::theme::ThemePalette;

const NODE_WIDTH_REQ: f32 = 224.0;
const NODE_HEIGHT_REQ: f32 = 82.0;
const NODE_WIDTH_COND: f32 = 204.0;
const NODE_HEIGHT_COND: f32 = 76.0;
const NODE_WIDTH_TERMINAL: f32 = 148.0;
const NODE_HEIGHT_TERMINAL: f32 = 54.0;
const PORT_RADIUS: f32 = 5.5;

pub fn node_world_size(node: &FlowNode) -> Vec2 {
    match node.kind {
        FlowNodeKind::Start | FlowNodeKind::End(_) => {
            vec2(NODE_WIDTH_TERMINAL, NODE_HEIGHT_TERMINAL)
        }
        FlowNodeKind::Request(_) => vec2(NODE_WIDTH_REQ, NODE_HEIGHT_REQ),
        FlowNodeKind::Condition(_) => vec2(NODE_WIDTH_COND, NODE_HEIGHT_COND),
    }
}

fn input_port_world(node: &FlowNode) -> Pos2 {
    let sz = node_world_size(node);
    pos2(node.position[0], node.position[1] + sz.y * 0.5)
}

fn output_port_world(node: &FlowNode, port: EdgePort) -> Pos2 {
    let sz = node_world_size(node);
    let x = node.position[0] + sz.x;
    let y = match port {
        EdgePort::Out => node.position[1] + sz.y * 0.5,
        EdgePort::True => node.position[1] + sz.y * 0.32,
        EdgePort::False => node.position[1] + sz.y * 0.72,
    };
    pos2(x, y)
}

fn world_to_screen(canvas_origin: Pos2, pan: Vec2, zoom: f32, world: Pos2) -> Pos2 {
    pos2(
        canvas_origin.x + pan.x + world.x * zoom,
        canvas_origin.y + pan.y + world.y * zoom,
    )
}

fn screen_to_world(canvas_origin: Pos2, pan: Vec2, zoom: f32, screen: Pos2) -> Pos2 {
    pos2(
        (screen.x - canvas_origin.x - pan.x) / zoom.max(0.1),
        (screen.y - canvas_origin.y - pan.y) / zoom.max(0.1),
    )
}

pub fn render_flow_canvas(
    ui: &mut Ui,
    ctx: &egui::Context,
    app: &mut AppController,
    palette: ThemePalette,
) {
    let req_map = app.requests_by_id_map();
    let known_ids = app.known_request_ids();

    // Compact Canvas Toolbar
    let mut add_node_kind: Option<&'static str> = None;
    let mut do_auto_layout = false;
    let mut do_validate = false;
    let mut do_fit = false;

    egui::Frame::NONE
        .fill(palette.bg_rail)
        .stroke(Stroke::new(1.0_f32, palette.border_subtle))
        .inner_margin(egui::Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;

                // Tool mode: Select / Pan
                for (tool, label, tip) in [
                    (CanvasTool::Select, "Select", "Selection tool (V)"),
                    (
                        CanvasTool::Pan,
                        "Pan",
                        "Hand / Pan tool (H, or middle-drag)",
                    ),
                ] {
                    let active = app.flow_ws.canvas_tool == tool;
                    let fill = if active {
                        palette.accent
                    } else {
                        palette.bg_surface
                    };
                    let fg = if active {
                        palette.accent_fg
                    } else {
                        palette.text_secondary
                    };
                    if ui
                        .add(
                            egui::Button::new(RichText::new(label).size(11.0).color(fg))
                                .fill(fill)
                                .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                                .corner_radius(CornerRadius::same(4)),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(tip)
                        .clicked()
                    {
                        app.flow_ws.canvas_tool = tool;
                    }
                }

                ui.separator();

                // Add Node controls
                for (tag, label, tip) in [
                    ("request", "+ Request", "Add Request node (A)"),
                    (
                        "condition",
                        "+ Condition",
                        "Add Condition branch node (True/False)",
                    ),
                    ("end_ok", "+ End", "Add End completion node"),
                ] {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(label).size(11.0).color(palette.text_primary),
                            )
                            .fill(palette.bg_surface)
                            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                            .corner_radius(CornerRadius::same(4)),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(tip)
                        .clicked()
                    {
                        add_node_kind = Some(tag);
                    }
                }

                let has_start = app
                    .flow_ws
                    .draft
                    .as_ref()
                    .is_some_and(|f| f.start_node().is_some());
                if !has_start
                    && ui
                        .add(
                            egui::Button::new(
                                RichText::new("+ Start").size(11.0).color(palette.warning),
                            )
                            .fill(palette.warning_soft)
                            .stroke(Stroke::new(1.0_f32, palette.warning))
                            .corner_radius(CornerRadius::same(4)),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                {
                    add_node_kind = Some("start");
                }

                ui.separator();

                // Zoom controls
                if ui
                    .small_button("-")
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Zoom out (-)")
                    .clicked()
                {
                    app.flow_ws.zoom = (app.flow_ws.zoom - 0.1).clamp(0.35, 2.0);
                }
                ui.label(
                    RichText::new(format!("{}%", (app.flow_ws.zoom * 100.0).round() as i32))
                        .size(11.0)
                        .monospace()
                        .color(palette.text_secondary),
                );
                if ui
                    .small_button("+")
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Zoom in (+)")
                    .clicked()
                {
                    app.flow_ws.zoom = (app.flow_ws.zoom + 0.1).clamp(0.35, 2.0);
                }
                if ui
                    .small_button("Fit")
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Fit graph to view (F)")
                    .clicked()
                {
                    do_fit = true;
                }
                if ui
                    .small_button("Layout")
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Auto-arrange nodes left-to-right")
                    .clicked()
                {
                    do_auto_layout = true;
                }
                if ui
                    .selectable_label(app.flow_ws.show_minimap, RichText::new("Map").size(11.0))
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Toggle minimap")
                    .clicked()
                {
                    app.flow_ws.show_minimap = !app.flow_ws.show_minimap;
                }
                if ui
                    .small_button("Validate")
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    do_validate = true;
                }
            });
        });

    if let Some(kind) = add_node_kind {
        add_node_to_active_flow(app, kind, &known_ids);
    }
    if do_auto_layout {
        app.flow_ws.push_undo();
        if let Some(ref mut flow) = app.flow_ws.draft {
            auto_layout_flow(flow);
        }
        app.flow_ws.request_fit_view = true;
    }
    if do_validate {
        app.validate_active_flow();
    }
    if do_fit {
        app.flow_ws.request_fit_view = true;
    }

    // Collapsible validation bar when errors/warnings exist
    let err_count = app.flow_ws.validation.error_count();
    let warn_count = app.flow_ws.validation.warning_count();
    if (err_count > 0 || warn_count > 0) && app.flow_ws.show_validation_details {
        let mut focus_node: Option<String> = None;
        egui::Frame::NONE
            .fill(if err_count > 0 {
                palette.danger_soft
            } else {
                palette.warning_soft
            })
            .stroke(Stroke::new(
                1.0_f32,
                if err_count > 0 {
                    palette.danger
                } else {
                    palette.warning
                },
            ))
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    icons::inline(
                        ui,
                        Icon::Warning,
                        13.0,
                        if err_count > 0 {
                            palette.danger
                        } else {
                            palette.warning
                        },
                    );
                    ui.label(
                        RichText::new(format!(
                            "Graph Validation: {err_count} error(s), {warn_count} warning(s)"
                        ))
                        .size(11.5)
                        .strong()
                        .color(palette.text_primary),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Hide").clicked() {
                            app.flow_ws.show_validation_details = false;
                        }
                    });
                });
                egui::ScrollArea::vertical()
                    .id_salt("flow_validation_scroll")
                    .max_height(88.0)
                    .show(ui, |ui| {
                        for issue in &app.flow_ws.validation.issues {
                            let col = match issue.severity {
                                ValidationSeverity::Error => palette.danger,
                                ValidationSeverity::Warning => palette.warning,
                            };
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(match issue.severity {
                                        ValidationSeverity::Error => "[ERR]",
                                        ValidationSeverity::Warning => "[WARN]",
                                    })
                                    .size(10.5)
                                    .monospace()
                                    .strong()
                                    .color(col),
                                );
                                let lbl = ui.add(
                                    egui::Label::new(
                                        RichText::new(&issue.message)
                                            .size(11.0)
                                            .color(palette.text_primary),
                                    )
                                    .sense(Sense::click()),
                                );
                                if lbl.clicked() {
                                    if let Some(ref nid) = issue.node_id {
                                        focus_node = Some(nid.clone());
                                    }
                                }
                            });
                        }
                    });
            });
        if let Some(nid) = focus_node {
            app.flow_ws.selection = FlowSelection::Node(nid);
            app.flow_ws.inspector_open = true;
        }
    }

    // Allocate the interactive canvas rect
    let canvas_rect = ui.available_rect_before_wrap();
    if canvas_rect.width() < 20.0 || canvas_rect.height() < 20.0 {
        return;
    }

    // Fit-to-view on request
    if app.flow_ws.request_fit_view {
        app.flow_ws.request_fit_view = false;
        if let Some(ref flow) = app.flow_ws.draft {
            fit_canvas_to_flow(
                flow,
                canvas_rect,
                &mut app.flow_ws.pan,
                &mut app.flow_ws.zoom,
            );
        }
    }

    let canvas_resp = ui.allocate_rect(canvas_rect, Sense::click_and_drag());
    let painter = ui.painter_at(canvas_rect);

    // Paint monochrome canvas background + subtle dotted grid
    painter.rect_filled(canvas_rect, CornerRadius::ZERO, palette.bg_canvas);
    paint_dotted_grid(
        &painter,
        canvas_rect,
        app.flow_ws.pan,
        app.flow_ws.zoom,
        palette,
    );

    // Zoom with scroll wheel when pointer hovers over canvas
    if canvas_resp.hovered() {
        let scroll_delta = ctx.input(|i| i.raw_scroll_delta.y);
        if scroll_delta.abs() > 0.1 {
            if let Some(pointer) = ctx.input(|i| i.pointer.hover_pos()) {
                let old_zoom = app.flow_ws.zoom;
                let factor = if scroll_delta > 0.0 { 1.10 } else { 1.0 / 1.10 };
                let new_zoom = (old_zoom * factor).clamp(0.35, 2.0);
                let world_before =
                    screen_to_world(canvas_rect.min, app.flow_ws.pan, old_zoom, pointer);
                app.flow_ws.zoom = new_zoom;
                app.flow_ws.pan = vec2(
                    pointer.x - canvas_rect.min.x - world_before.x * new_zoom,
                    pointer.y - canvas_rect.min.y - world_before.y * new_zoom,
                );
            }
        }
    }

    // Snapshot flow for painting & hit-testing
    let Some(flow_snap) = app.flow_ws.draft.clone() else {
        return;
    };
    let zoom = app.flow_ws.zoom;
    let pan = app.flow_ws.pan;
    let pointer_pos = ctx.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos()));
    let primary_down = ctx.input(|i| i.pointer.primary_down());
    let primary_pressed = ctx.input(|i| i.pointer.primary_pressed());
    let primary_released = ctx.input(|i| i.pointer.primary_released());
    let middle_down = ctx.input(|i| i.pointer.middle_down());
    let space_down = ctx.input(|i| i.key_down(egui::Key::Space)) && !ctx.wants_keyboard_input();

    // Map node order numbers for Request nodes
    let mut request_order: HashMap<String, usize> = HashMap::new();
    let mut order_idx = 1usize;
    for n in &flow_snap.nodes {
        if matches!(n.kind, FlowNodeKind::Request(_)) {
            request_order.insert(n.id.clone(), order_idx);
            order_idx += 1;
        }
    }

    // Lookup node results from current run
    let mut node_run_map: HashMap<String, (NodeExecutionStatus, Option<u16>, u64)> = HashMap::new();
    if let Some(ref run) = app.flow_ws.current_run {
        for nr in &run.node_results {
            node_run_map.insert(
                nr.node_id.clone(),
                (nr.status, nr.status_code, nr.duration_ms),
            );
        }
    }
    for (nid, st) in &app.flow_ws.live_node_states {
        node_run_map
            .entry(nid.clone())
            .and_modify(|e| e.0 = *st)
            .or_insert((*st, None, 0));
    }

    // Hit-test ports, nodes, and edges
    let mut hovered_output_port: Option<(String, EdgePort, Pos2)> = None;
    let mut hovered_input_port: Option<(String, Pos2)> = None;
    let mut hovered_node_id: Option<String> = None;

    if let Some(ptr) = pointer_pos.filter(|p| canvas_rect.contains(*p)) {
        let port_hit_r = (PORT_RADIUS * zoom * 1.9).max(9.0);
        for node in flow_snap.nodes.iter().rev() {
            for &port in node.output_ports() {
                let p_scr =
                    world_to_screen(canvas_rect.min, pan, zoom, output_port_world(node, port));
                if p_scr.distance(ptr) <= port_hit_r {
                    hovered_output_port = Some((node.id.clone(), port, p_scr));
                    break;
                }
            }
            if hovered_output_port.is_some() {
                break;
            }
            if node.has_input_port() {
                let p_scr = world_to_screen(canvas_rect.min, pan, zoom, input_port_world(node));
                if p_scr.distance(ptr) <= port_hit_r {
                    hovered_input_port = Some((node.id.clone(), p_scr));
                    break;
                }
            }
            let rect = node_screen_rect(node, canvas_rect.min, pan, zoom);
            if rect.contains(ptr) {
                hovered_node_id = Some(node.id.clone());
                break;
            }
        }
    }

    // Handle connection drag start / completion
    if primary_pressed {
        if let Some((src_id, port, p_scr)) = hovered_output_port.clone() {
            app.flow_ws.pending_connection = Some(PendingConnectionDrag {
                source_node_id: src_id,
                source_port: port,
                start_screen: p_scr,
            });
            app.flow_ws.dragging_node_id = None;
        } else if app.flow_ws.canvas_tool == CanvasTool::Select && !space_down {
            if let Some(ref nid) = hovered_node_id {
                app.flow_ws.selection = FlowSelection::Node(nid.clone());
                app.flow_ws.dragging_node_id = Some(nid.clone());
                app.flow_ws.dragging_node_undo_pushed = false;
                if node_run_map.contains_key(nid) {
                    app.flow_ws.selected_result_node_id = Some(nid.clone());
                }
            } else if let Some(ptr) = pointer_pos.filter(|p| canvas_rect.contains(*p)) {
                // Check if user clicked near an edge curve
                if let Some(eid) = hit_test_edge(&flow_snap, canvas_rect.min, pan, zoom, ptr) {
                    app.flow_ws.selection = FlowSelection::Edge(eid);
                } else {
                    app.flow_ws.selection = FlowSelection::Flow;
                }
            }
        }
    }

    // Dragging a node
    if let Some(drag_id) = app.flow_ws.dragging_node_id.clone() {
        if primary_down && app.flow_ws.pending_connection.is_none() {
            let delta = ctx.input(|i| i.pointer.delta());
            if delta.length_sq() > 0.01 {
                if !app.flow_ws.dragging_node_undo_pushed {
                    app.flow_ws.push_undo();
                    app.flow_ws.dragging_node_undo_pushed = true;
                }
                if let Some(ref mut flow) = app.flow_ws.draft {
                    if let Some(node) = flow.node_mut(&drag_id) {
                        node.position[0] += delta.x / zoom;
                        node.position[1] += delta.y / zoom;
                    }
                }
            }
        }
        if primary_released {
            app.flow_ws.dragging_node_id = None;
            app.flow_ws.dragging_node_undo_pushed = false;
        }
    }

    // Pan canvas via middle-drag, Space+drag, or Hand tool / background drag
    let panning = (middle_down && canvas_resp.hovered())
        || (canvas_resp.dragged()
            && app.flow_ws.dragging_node_id.is_none()
            && app.flow_ws.pending_connection.is_none()
            && (app.flow_ws.canvas_tool == CanvasTool::Pan
                || space_down
                || hovered_node_id.is_none()));
    if panning {
        let delta = ctx.input(|i| i.pointer.delta());
        app.flow_ws.pan += delta;
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
    } else if app.flow_ws.canvas_tool == CanvasTool::Pan && canvas_resp.hovered() {
        ctx.set_cursor_icon(egui::CursorIcon::Grab);
    }

    // Complete pending connection drag on release
    if primary_released {
        if let Some(pending) = app.flow_ws.pending_connection.take() {
            let target_id = hovered_input_port
                .as_ref()
                .map(|(nid, _)| nid.clone())
                .or_else(|| hovered_node_id.clone());
            if let Some(dst_id) = target_id {
                let check = app
                    .flow_ws
                    .draft
                    .as_ref()
                    .map(|f| can_connect(f, &pending.source_node_id, pending.source_port, &dst_id))
                    .unwrap_or(Err("No active flow".to_string()));
                match check {
                    Ok(()) => {
                        app.flow_ws.push_undo();
                        let new_edge =
                            FlowEdge::new(pending.source_node_id, pending.source_port, dst_id);
                        let eid = new_edge.id.clone();
                        if let Some(ref mut flow) = app.flow_ws.draft {
                            flow.edges.push(new_edge);
                        }
                        app.flow_ws.selection = FlowSelection::Edge(eid);
                        app.flow_ws.revalidate(&known_ids);
                    }
                    Err(msg) => {
                        app.toast(msg, ToastKind::Warning);
                    }
                }
            }
        }
    }

    // Double-click Request node -> open Inspector Request tab
    if canvas_resp.double_clicked() {
        if let Some(ref nid) = hovered_node_id {
            app.flow_ws.selection = FlowSelection::Node(nid.clone());
            app.flow_ws.inspector_open = true;
            app.flow_ws.inspector_tab = crate::app::flow_state::FlowInspectorTab::Second;
        }
    }

    // 1. Paint Edges
    let flow_for_draw = app.flow_ws.draft.as_ref().unwrap_or(&flow_snap);
    for edge in &flow_for_draw.edges {
        let Some(src) = flow_for_draw.node(&edge.source_node_id) else {
            continue;
        };
        let Some(dst) = flow_for_draw.node(&edge.target_node_id) else {
            continue;
        };
        let p0 = world_to_screen(
            canvas_rect.min,
            app.flow_ws.pan,
            zoom,
            output_port_world(src, edge.source_port),
        );
        let p3 = world_to_screen(
            canvas_rect.min,
            app.flow_ws.pan,
            zoom,
            input_port_world(dst),
        );
        let is_selected = app.flow_ws.selected_edge_id() == Some(edge.id.as_str());
        let color = if is_selected {
            palette.accent
        } else {
            match edge.source_port {
                EdgePort::True => palette.success,
                EdgePort::False => palette.danger,
                EdgePort::Out => palette.border_strong,
            }
        };
        let width = if is_selected { 2.6 } else { 1.6 };
        paint_bezier_edge(&painter, p0, p3, color, width, zoom);

        // Edge label for Condition True/False branches
        if matches!(edge.source_port, EdgePort::True | EdgePort::False) && zoom >= 0.55 {
            let mid = pos2((p0.x + p3.x) * 0.5, (p0.y + p3.y) * 0.5 - 8.0 * zoom);
            let lbl_rect = Rect::from_center_size(mid, vec2(38.0 * zoom, 15.0 * zoom));
            painter.rect_filled(lbl_rect, CornerRadius::same(3), palette.bg_rail);
            painter.rect_stroke(
                lbl_rect,
                CornerRadius::same(3),
                Stroke::new(1.0_f32, color),
                StrokeKind::Inside,
            );
            painter.text(
                mid,
                Align2::CENTER_CENTER,
                edge.source_port.label(),
                FontId::proportional((9.5 * zoom).clamp(7.0, 12.0)),
                color,
            );
        }
    }

    // Paint live dragging edge preview
    if let (Some(ref pending), Some(ptr)) = (&app.flow_ws.pending_connection, pointer_pos) {
        let p0 = flow_for_draw
            .node(&pending.source_node_id)
            .map(|n| {
                world_to_screen(
                    canvas_rect.min,
                    app.flow_ws.pan,
                    zoom,
                    output_port_world(n, pending.source_port),
                )
            })
            .unwrap_or(pending.start_screen);
        let preview_col = if let Some(ref dst_id) = hovered_input_port
            .as_ref()
            .map(|(id, _)| id.clone())
            .or_else(|| hovered_node_id.clone())
        {
            if can_connect(
                flow_for_draw,
                &pending.source_node_id,
                pending.source_port,
                dst_id,
            )
            .is_ok()
            {
                palette.success
            } else {
                palette.danger
            }
        } else {
            palette.accent
        };
        paint_bezier_edge(&painter, p0, ptr, preview_col, 2.0, zoom);
    }

    // 2. Paint Nodes (strictly monochrome cards + semantic method/status badges)
    for node in &flow_for_draw.nodes {
        let rect = node_screen_rect(node, canvas_rect.min, app.flow_ws.pan, zoom);
        if !rect.intersects(canvas_rect.expand(40.0)) {
            continue;
        }
        let is_selected = app.flow_ws.selected_node_id() == Some(node.id.as_str());
        let is_hovered = hovered_node_id.as_deref() == Some(node.id.as_str());
        let has_error = app.flow_ws.validation.issues.iter().any(|i| {
            i.severity == ValidationSeverity::Error
                && i.node_id.as_deref() == Some(node.id.as_str())
        });

        let fill = if !node.enabled {
            palette.bg_rail
        } else if is_hovered {
            palette.bg_hover
        } else {
            palette.bg_surface
        };
        let border_col = if is_selected {
            palette.accent
        } else if has_error {
            palette.danger
        } else if is_hovered {
            palette.border_strong
        } else {
            palette.border_subtle
        };
        let border_w: f32 = if is_selected { 2.0_f32 } else { 1.0_f32 };
        let radius = CornerRadius::same((6.0 * zoom).clamp(3.0, 8.0) as u8);

        painter.rect_filled(rect, radius, fill);
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(border_w, border_col),
            StrokeKind::Inside,
        );

        let run_info = node_run_map.get(&node.id).copied();
        let pad = 9.0 * zoom;
        let title_font = FontId::proportional((12.0 * zoom).clamp(8.5, 16.0));
        let meta_font = FontId::monospace((10.0 * zoom).clamp(7.5, 13.0));
        let sub_font = FontId::proportional((10.0 * zoom).clamp(7.5, 13.0));

        match &node.kind {
            FlowNodeKind::Start => {
                painter.text(
                    pos2(rect.left() + pad, rect.center().y - 6.0 * zoom),
                    Align2::LEFT_CENTER,
                    "START",
                    meta_font,
                    palette.text_muted,
                );
                painter.text(
                    pos2(rect.left() + pad, rect.center().y + 8.0 * zoom),
                    Align2::LEFT_CENTER,
                    truncate_str(&node.name, 16),
                    title_font,
                    palette.text_primary,
                );
            }
            FlowNodeKind::End(end_cfg) => {
                let badge_col = match end_cfg.outcome {
                    EndOutcome::Success => palette.success,
                    EndOutcome::Failure => palette.danger,
                };
                painter.text(
                    pos2(rect.left() + pad, rect.center().y - 7.0 * zoom),
                    Align2::LEFT_CENTER,
                    format!("END · {}", end_cfg.outcome.label().to_uppercase()),
                    meta_font,
                    badge_col,
                );
                painter.text(
                    pos2(rect.left() + pad, rect.center().y + 8.0 * zoom),
                    Align2::LEFT_CENTER,
                    truncate_str(&node.name, 16),
                    title_font,
                    palette.text_primary,
                );
            }
            FlowNodeKind::Condition(cond_cfg) => {
                painter.text(
                    pos2(rect.left() + pad, rect.top() + 13.0 * zoom),
                    Align2::LEFT_CENTER,
                    "CONDITION",
                    meta_font.clone(),
                    palette.text_muted,
                );
                painter.text(
                    pos2(rect.left() + pad, rect.top() + 31.0 * zoom),
                    Align2::LEFT_CENTER,
                    truncate_str(&node.name, 22),
                    title_font,
                    palette.text_primary,
                );
                painter.text(
                    pos2(rect.left() + pad, rect.bottom() - 14.0 * zoom),
                    Align2::LEFT_CENTER,
                    truncate_str(&cond_cfg.summary(), 26),
                    meta_font,
                    palette.text_secondary,
                );
            }
            FlowNodeKind::Request(req_cfg) => {
                let linked_req = req_cfg.request_id.as_deref().and_then(|id| req_map.get(id));
                let ord = request_order.get(&node.id).copied().unwrap_or(0);
                let top_y = rect.top() + 14.0 * zoom;

                // Order chip + HTTP method semantic badge
                let mut cursor_x = rect.left() + pad;
                painter.text(
                    pos2(cursor_x, top_y),
                    Align2::LEFT_CENTER,
                    format!("#{ord}"),
                    meta_font.clone(),
                    palette.text_muted,
                );
                cursor_x += 22.0 * zoom;

                let (method_txt, method_col, endpoint_txt) = match linked_req {
                    Some(req) => {
                        let eff_method = req_cfg.overrides.method.as_ref().unwrap_or(&req.method);
                        let eff_url = req_cfg
                            .overrides
                            .url
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or(&req.url);
                        let ep = compact_endpoint(eff_url);
                        let ep_display = if req_cfg.overrides.has_any() {
                            format!("* {ep}")
                        } else {
                            ep
                        };
                        (
                            eff_method.short_label().to_string(),
                            palette.method_color(eff_method),
                            ep_display,
                        )
                    }
                    None if req_cfg.overrides.has_standalone_url() => {
                        let m = req_cfg
                            .overrides
                            .method
                            .as_ref()
                            .unwrap_or(&crate::core::request::HttpMethod::Get);
                        let u = req_cfg.overrides.url.as_deref().unwrap_or("");
                        (
                            m.short_label().to_string(),
                            palette.method_color(m),
                            format!("* {}", compact_endpoint(u)),
                        )
                    }
                    None => (
                        if req_cfg.request_id.is_some() {
                            "MISS".to_string()
                        } else {
                            "UNSET".to_string()
                        },
                        palette.danger,
                        if req_cfg.cached_request_name.is_empty() {
                            "Select saved request...".to_string()
                        } else {
                            format!("Missing: {}", req_cfg.cached_request_name)
                        },
                    ),
                };

                let pill_w = (method_txt.len() as f32 * 6.8 + 10.0) * zoom;
                let pill_rect = Rect::from_min_size(
                    pos2(cursor_x, top_y - 7.5 * zoom),
                    vec2(pill_w, 15.0 * zoom),
                );
                painter.rect_filled(
                    pill_rect,
                    CornerRadius::same(3),
                    method_col.linear_multiply(if palette.is_dark { 0.22 } else { 0.14 }),
                );
                painter.text(
                    pill_rect.center(),
                    Align2::CENTER_CENTER,
                    &method_txt,
                    meta_font.clone(),
                    method_col,
                );

                // Right-aligned execution state indicator
                if let Some((st, code, dur_ms)) = run_info {
                    let st_col = status_color(st, palette);
                    let st_lbl = match code {
                        Some(c) => format!("{c} · {dur_ms}ms"),
                        None => st.label().to_string(),
                    };
                    painter.text(
                        pos2(rect.right() - pad, top_y),
                        Align2::RIGHT_CENTER,
                        st_lbl,
                        meta_font.clone(),
                        st_col,
                    );
                } else if !node.enabled {
                    painter.text(
                        pos2(rect.right() - pad, top_y),
                        Align2::RIGHT_CENTER,
                        "DISABLED",
                        meta_font.clone(),
                        palette.text_muted,
                    );
                }

                // Node name
                painter.text(
                    pos2(rect.left() + pad, rect.top() + 38.0 * zoom),
                    Align2::LEFT_CENTER,
                    truncate_str(&node.name, 26),
                    title_font,
                    if node.enabled {
                        palette.text_primary
                    } else {
                        palette.text_muted
                    },
                );

                // Endpoint path + subtle counts (assertions / extractions)
                painter.text(
                    pos2(rect.left() + pad, rect.bottom() - 16.0 * zoom),
                    Align2::LEFT_CENTER,
                    truncate_str(&endpoint_txt, 28),
                    sub_font,
                    palette.text_secondary,
                );
            }
        }

        // Execution status dot in top-right corner for non-Request nodes
        if !matches!(node.kind, FlowNodeKind::Request(_)) {
            if let Some((st, _, _)) = run_info {
                painter.circle_filled(
                    pos2(rect.right() - 10.0 * zoom, rect.top() + 10.0 * zoom),
                    3.5 * zoom,
                    status_color(st, palette),
                );
            }
        }

        // Breakpoint marker in top-left corner if any breakpoint is configured
        if node.breakpoint.any_enabled() {
            painter.circle_filled(
                pos2(rect.left() + 6.0 * zoom, rect.top() + 6.0 * zoom),
                3.5 * zoom,
                palette.danger,
            );
        }

        // Paint input & output ports
        let pr = (PORT_RADIUS * zoom).clamp(3.5, 8.0);
        if node.has_input_port() {
            let p = world_to_screen(
                canvas_rect.min,
                app.flow_ws.pan,
                zoom,
                input_port_world(node),
            );
            let is_port_hov = hovered_input_port
                .as_ref()
                .is_some_and(|(nid, _)| nid == &node.id);
            painter.circle_filled(
                p,
                pr,
                if is_port_hov {
                    palette.accent
                } else {
                    palette.bg_rail
                },
            );
            painter.circle_stroke(
                p,
                pr,
                Stroke::new(
                    1.5_f32,
                    if is_port_hov {
                        palette.accent
                    } else {
                        palette.border_strong
                    },
                ),
            );
        }
        for &port in node.output_ports() {
            let p = world_to_screen(
                canvas_rect.min,
                app.flow_ws.pan,
                zoom,
                output_port_world(node, port),
            );
            let is_port_hov = hovered_output_port
                .as_ref()
                .is_some_and(|(nid, pt, _)| nid == &node.id && *pt == port);
            let pcol = match port {
                EdgePort::True => palette.success,
                EdgePort::False => palette.danger,
                EdgePort::Out => {
                    if is_port_hov {
                        palette.accent
                    } else {
                        palette.border_strong
                    }
                }
            };
            painter.circle_filled(p, pr, if is_port_hov { pcol } else { palette.bg_rail });
            painter.circle_stroke(p, pr, Stroke::new(1.5_f32, pcol));

            if matches!(port, EdgePort::True | EdgePort::False) && zoom >= 0.65 {
                painter.text(
                    pos2(p.x - 10.0 * zoom, p.y),
                    Align2::RIGHT_CENTER,
                    if port == EdgePort::True { "T" } else { "F" },
                    FontId::monospace((9.0 * zoom).clamp(7.0, 11.0)),
                    pcol,
                );
            }
        }
    }

    // 3. Optional corner Minimap
    if app.flow_ws.show_minimap && canvas_rect.width() > 360.0 && canvas_rect.height() > 220.0 {
        paint_minimap(
            ui,
            &painter,
            canvas_rect,
            flow_for_draw,
            &mut app.flow_ws.pan,
            app.flow_ws.zoom,
            palette,
        );
    }

    // Subtle canvas hint in bottom-left
    painter.text(
        pos2(canvas_rect.left() + 10.0, canvas_rect.bottom() - 10.0),
        Align2::LEFT_BOTTOM,
        "Drag ports to connect · Scroll to zoom · Space/Middle-drag to pan · Del to remove",
        FontId::proportional(10.0),
        palette.text_muted,
    );
}

pub fn add_node_to_active_flow(
    app: &mut AppController,
    kind: &str,
    known_ids: &std::collections::HashSet<String>,
) {
    app.flow_ws.push_undo();
    let new_id = if let Some(ref mut flow) = app.flow_ws.draft {
        // Place new node cleanly to the right of the rightmost non-End node (or staggered)
        let max_x = flow
            .nodes
            .iter()
            .filter(|n| !matches!(n.kind, FlowNodeKind::End(_)))
            .map(|n| n.position[0])
            .fold(60.0_f32, f32::max);
        let base_y = flow
            .nodes
            .iter()
            .rfind(|n| !matches!(n.kind, FlowNodeKind::End(_)))
            .map(|n| n.position[1])
            .unwrap_or(140.0);
        let pos = [
            max_x + 260.0,
            base_y + ((flow.nodes.len() % 3) as f32) * 26.0,
        ];
        let node = match kind {
            "start" => FlowNode::start([60.0, 140.0]),
            "condition" => FlowNode::condition(
                format!("Condition {}", flow.nodes.len()),
                ConditionNodeConfig::default(),
                pos,
            ),
            "end_ok" => FlowNode::end("Completed", EndOutcome::Success, pos),
            _ => {
                let req_count = flow
                    .nodes
                    .iter()
                    .filter(|n| matches!(n.kind, FlowNodeKind::Request(_)))
                    .count()
                    + 1;
                FlowNode::request(format!("Request {req_count}"), None, "", pos)
            }
        };
        let id = node.id.clone();
        flow.nodes.push(node);
        Some(id)
    } else {
        None
    };

    if let Some(id) = new_id {
        app.flow_ws.selection = FlowSelection::Node(id);
        app.flow_ws.inspector_open = true;
        app.flow_ws.revalidate(known_ids);
    }
}

pub fn delete_selected_flow_item(app: &mut AppController) {
    let known_ids = app.known_request_ids();
    match app.flow_ws.selection.clone() {
        FlowSelection::Node(nid) => {
            app.flow_ws.push_undo();
            if let Some(ref mut flow) = app.flow_ws.draft {
                flow.nodes.retain(|n| n.id != nid);
                flow.edges
                    .retain(|e| e.source_node_id != nid && e.target_node_id != nid);
            }
            app.flow_ws.selection = FlowSelection::Flow;
            app.flow_ws.revalidate(&known_ids);
        }
        FlowSelection::Edge(eid) => {
            app.flow_ws.push_undo();
            if let Some(ref mut flow) = app.flow_ws.draft {
                flow.edges.retain(|e| e.id != eid);
            }
            app.flow_ws.selection = FlowSelection::Flow;
            app.flow_ws.revalidate(&known_ids);
        }
        FlowSelection::Flow => {}
    }
}

fn node_screen_rect(node: &FlowNode, canvas_origin: Pos2, pan: Vec2, zoom: f32) -> Rect {
    let min = world_to_screen(
        canvas_origin,
        pan,
        zoom,
        pos2(node.position[0], node.position[1]),
    );
    let sz = node_world_size(node) * zoom;
    Rect::from_min_size(min, sz)
}

fn paint_dotted_grid(
    painter: &egui::Painter,
    rect: Rect,
    pan: Vec2,
    zoom: f32,
    palette: ThemePalette,
) {
    let step = (24.0 * zoom).clamp(12.0, 48.0);
    let dot_col = palette.border_subtle;
    let start_x = rect.left() + (pan.x.rem_euclid(step));
    let start_y = rect.top() + (pan.y.rem_euclid(step));

    let mut y = start_y;
    while y < rect.bottom() {
        let mut x = start_x;
        while x < rect.right() {
            painter.circle_filled(pos2(x, y), 1.0, dot_col);
            x += step;
        }
        y += step;
    }
}

fn paint_bezier_edge(
    painter: &egui::Painter,
    p0: Pos2,
    p3: Pos2,
    color: Color32,
    width: f32,
    zoom: f32,
) {
    let dx = ((p3.x - p0.x).abs() * 0.45).max(40.0 * zoom);
    let p1 = pos2(p0.x + dx, p0.y);
    let p2 = pos2(p3.x - dx, p3.y);

    let steps = 20;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        pts.push(cubic_bezier(p0, p1, p2, p3, t));
    }
    painter.add(egui::Shape::line(pts, Stroke::new(width, color)));

    // Crisp directional arrowhead at p3
    let dir = (p3 - p2).normalized();
    let dir = if dir.length_sq() < 0.01 {
        vec2(1.0, 0.0)
    } else {
        dir
    };
    let perp = vec2(-dir.y, dir.x);
    let ah = (7.5 * zoom).clamp(4.5, 10.0);
    let aw = (4.2 * zoom).clamp(2.5, 6.0);
    let tip = p3;
    let left = tip - dir * ah + perp * aw;
    let right = tip - dir * ah - perp * aw;
    painter.add(egui::Shape::convex_polygon(
        vec![tip, left, right],
        color,
        Stroke::NONE,
    ));
}

fn cubic_bezier(p0: Pos2, p1: Pos2, p2: Pos2, p3: Pos2, t: f32) -> Pos2 {
    let u = 1.0 - t;
    let tt = t * t;
    let uu = u * u;
    let uuu = uu * u;
    let ttt = tt * t;
    pos2(
        uuu * p0.x + 3.0 * uu * t * p1.x + 3.0 * u * tt * p2.x + ttt * p3.x,
        uuu * p0.y + 3.0 * uu * t * p1.y + 3.0 * u * tt * p2.y + ttt * p3.y,
    )
}

fn hit_test_edge(
    flow: &crate::core::flow::Flow,
    canvas_origin: Pos2,
    pan: Vec2,
    zoom: f32,
    ptr: Pos2,
) -> Option<String> {
    let thresh = 8.0;
    for edge in &flow.edges {
        let Some(src) = flow.node(&edge.source_node_id) else {
            continue;
        };
        let Some(dst) = flow.node(&edge.target_node_id) else {
            continue;
        };
        let p0 = world_to_screen(
            canvas_origin,
            pan,
            zoom,
            output_port_world(src, edge.source_port),
        );
        let p3 = world_to_screen(canvas_origin, pan, zoom, input_port_world(dst));
        let dx = ((p3.x - p0.x).abs() * 0.45).max(40.0 * zoom);
        let p1 = pos2(p0.x + dx, p0.y);
        let p2 = pos2(p3.x - dx, p3.y);
        for i in 0..=16 {
            let t = i as f32 / 16.0;
            let pt = cubic_bezier(p0, p1, p2, p3, t);
            if pt.distance(ptr) <= thresh {
                return Some(edge.id.clone());
            }
        }
    }
    None
}

fn fit_canvas_to_flow(
    flow: &crate::core::flow::Flow,
    canvas_rect: Rect,
    pan: &mut Vec2,
    zoom: &mut f32,
) {
    if flow.nodes.is_empty() {
        *zoom = 1.0;
        *pan = vec2(24.0, 24.0);
        return;
    }
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    for node in &flow.nodes {
        let sz = node_world_size(node);
        min_x = min_x.min(node.position[0]);
        min_y = min_y.min(node.position[1]);
        max_x = max_x.max(node.position[0] + sz.x);
        max_y = max_y.max(node.position[1] + sz.y);
    }
    let graph_w = (max_x - min_x).max(160.0);
    let graph_h = (max_y - min_y).max(100.0);
    let pad = 48.0;
    let zx = (canvas_rect.width() - pad * 2.0) / graph_w;
    let zy = (canvas_rect.height() - pad * 2.0) / graph_h;
    let z = zx.min(zy).clamp(0.45, 1.15);
    *zoom = z;
    let center_w = pos2((min_x + max_x) * 0.5, (min_y + max_y) * 0.5);
    *pan = vec2(
        canvas_rect.width() * 0.5 - center_w.x * z,
        canvas_rect.height() * 0.5 - center_w.y * z,
    );
}

fn paint_minimap(
    ui: &mut Ui,
    painter: &egui::Painter,
    canvas_rect: Rect,
    flow: &crate::core::flow::Flow,
    pan: &mut Vec2,
    zoom: f32,
    palette: ThemePalette,
) {
    let map_size = vec2(150.0, 96.0);
    let map_rect = Rect::from_min_size(
        pos2(
            canvas_rect.right() - map_size.x - 10.0,
            canvas_rect.bottom() - map_size.y - 10.0,
        ),
        map_size,
    );
    painter.rect_filled(map_rect, CornerRadius::same(6), palette.bg_rail);
    painter.rect_stroke(
        map_rect,
        CornerRadius::same(6),
        Stroke::new(1.0_f32, palette.border_strong),
        StrokeKind::Inside,
    );

    if flow.nodes.is_empty() {
        return;
    }
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    for node in &flow.nodes {
        let sz = node_world_size(node);
        min_x = min_x.min(node.position[0]);
        min_y = min_y.min(node.position[1]);
        max_x = max_x.max(node.position[0] + sz.x);
        max_y = max_y.max(node.position[1] + sz.y);
    }
    let pad = 60.0;
    min_x -= pad;
    min_y -= pad;
    max_x += pad;
    max_y += pad;

    let world_w = (max_x - min_x).max(200.0);
    let world_h = (max_y - min_y).max(140.0);
    let inner = map_rect.shrink(6.0);
    let scale = (inner.width() / world_w).min(inner.height() / world_h);

    let to_map = |wx: f32, wy: f32| {
        pos2(
            inner.left() + (wx - min_x) * scale,
            inner.top() + (wy - min_y) * scale,
        )
    };

    for node in &flow.nodes {
        let sz = node_world_size(node);
        let p = to_map(node.position[0], node.position[1]);
        let r = Rect::from_min_size(p, vec2((sz.x * scale).max(4.0), (sz.y * scale).max(3.0)));
        painter.rect_filled(r, CornerRadius::same(1), palette.text_muted);
    }

    // Current viewport indicator inside minimap
    let vp_min = screen_to_world(canvas_rect.min, *pan, zoom, canvas_rect.min);
    let vp_max = screen_to_world(canvas_rect.min, *pan, zoom, canvas_rect.max);
    let vp_rect =
        Rect::from_min_max(to_map(vp_min.x, vp_min.y), to_map(vp_max.x, vp_max.y)).intersect(inner);
    if vp_rect.is_positive() {
        painter.rect_stroke(
            vp_rect,
            CornerRadius::same(1),
            Stroke::new(1.0_f32, palette.accent),
            StrokeKind::Inside,
        );
    }

    // Click minimap to jump viewport
    let resp = ui.interact(
        map_rect,
        ui.id().with("flow_minimap"),
        Sense::click_and_drag(),
    );
    if (resp.clicked() || resp.dragged()) && resp.interact_pointer_pos().is_some() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let wx = min_x + (pos.x - inner.left()) / scale;
            let wy = min_y + (pos.y - inner.top()) / scale;
            *pan = vec2(
                canvas_rect.width() * 0.5 - wx * zoom,
                canvas_rect.height() * 0.5 - wy * zoom,
            );
        }
    }
}

pub fn status_color(status: NodeExecutionStatus, palette: ThemePalette) -> Color32 {
    match status {
        NodeExecutionStatus::Passed => palette.success,
        NodeExecutionStatus::Failed => palette.danger,
        NodeExecutionStatus::Running => palette.info,
        NodeExecutionStatus::Skipped | NodeExecutionStatus::Cancelled => palette.warning,
        NodeExecutionStatus::Pending => palette.text_muted,
    }
}

fn compact_endpoint(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return "(no URL)".to_string();
    }
    if let Ok(parsed) = url::Url::parse(trimmed) {
        let path = parsed.path();
        if path.is_empty() || path == "/" {
            parsed.host_str().unwrap_or(trimmed).to_string()
        } else {
            path.to_string()
        }
    } else {
        trimmed.to_string()
    }
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else {
        let take = max_chars.saturating_sub(1);
        let mut out: String = s.chars().take(take).collect();
        out.push('…');
        out
    }
}
