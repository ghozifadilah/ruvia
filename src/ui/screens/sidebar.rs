use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align, Color32, CornerRadius, Layout, Rect, RichText, Shape, Stroke, Ui};

use crate::app::state::{
    ConfirmDeleteTarget, CreateDialog, MoveCollectionDialogState, RenameTarget, SidebarDragState,
    SidebarSection, ToastKind,
};
use crate::app::AppController;
use crate::core::collection::{validate_move, CollectionTree, DropTarget, Folder, MoveItem};
use crate::core::request::{ApiRequest, HttpMethod};
use crate::ui::icons::{self, Icon};
use crate::ui::theme::{RowVisualState, ThemePalette};

const DRAG_THRESHOLD_PX: f32 = 6.0;
const HOVER_EXPAND_DELAY: Duration = Duration::from_millis(450);

#[derive(Default)]
struct SidebarActions {
    open_req: Option<ApiRequest>,
    new_req: Option<(String, Option<String>)>,
    new_folder: Option<(String, Option<String>)>,
    dup_req: Option<ApiRequest>,
    rename: Option<RenameTarget>,
    delete: Option<ConfirmDeleteTarget>,
    run_col: Option<String>,
    run_folder: Option<(String, String)>,
    export_col: Option<String>,
    open_import: bool,
    new_col: bool,
    toggle_fav: Option<String>,
    toggle_pin: Option<String>,
    move_req: Option<ApiRequest>,
    move_folder: Option<Folder>,
    move_col_ws: Option<MoveCollectionDialogState>,
    pending_drop: Option<(MoveItem, DropTarget)>,
    drag_start: Option<SidebarDragState>,
    hovered_collapsed_folder: Option<String>,
    expand_folder_now: Option<String>,
}

pub fn render_sidebar(ui: &mut Ui, app: &mut AppController, palette: ThemePalette) {
    // Segmented section switcher: Collections | Flows | Envs | History
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let tabs = [
            (SidebarSection::Collections, "Collections", 0.31_f32),
            (SidebarSection::Flows, "Flows", 0.22_f32),
            (SidebarSection::Environments, "Envs", 0.21_f32),
            (SidebarSection::History, "History", 0.26_f32),
        ];
        let total_w = (ui.available_width() - 6.0).max(120.0);
        for (section, label, frac) in tabs {
            let tab_w = total_w * frac;
            let selected = app.sidebar_section == section;
            let fill = if selected {
                palette.bg_surface
            } else {
                Color32::TRANSPARENT
            };
            let stroke = if selected {
                Stroke::new(1.0_f32, palette.border_strong)
            } else {
                Stroke::NONE
            };
            let text_col = if selected {
                palette.text_primary
            } else {
                palette.text_secondary
            };
            let resp = ui
                .add_sized(
                    vec2(tab_w, 26.0),
                    egui::Button::new(RichText::new(label).size(11.0).color(text_col))
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(CornerRadius::same(5)),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if resp.clicked() {
                app.sidebar_section = section;
            }
        }
    });

    ui.add_space(6.0);

    // Search input + Favorites filter + quick add button
    ui.horizontal(|ui| {
        let extra_w = if app.sidebar_section == SidebarSection::Collections {
            72.0
        } else {
            36.0
        };
        let search_w = (ui.available_width() - extra_w).max(52.0);
        egui::Frame::NONE
            .fill(palette.bg_surface)
            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_width((search_w - 16.0).max(36.0));
                ui.horizontal(|ui| {
                    icons::inline(ui, Icon::Search, 13.0, palette.text_muted);
                    let edit = egui::TextEdit::singleline(&mut app.sidebar_search)
                        .frame(false)
                        .hint_text("Filter...")
                        .desired_width((ui.available_width() - 22.0).max(32.0));
                    ui.add(edit);
                    if !app.sidebar_search.is_empty()
                        && icons::button(
                            ui,
                            Icon::Close,
                            16.0,
                            palette.text_muted,
                            palette.bg_hover,
                            "Clear filter",
                        )
                        .clicked()
                    {
                        app.sidebar_search.clear();
                    }
                });
            });

        if app.sidebar_section == SidebarSection::Collections {
            let fav_active = app.sidebar_favorites_only;
            let star_icon = if fav_active {
                Icon::StarFilled
            } else {
                Icon::Star
            };
            let star_col = if fav_active {
                palette.warning
            } else {
                palette.text_secondary
            };
            let star_hover = if fav_active {
                palette.warning_soft
            } else {
                palette.bg_hover
            };
            if icons::button(
                ui,
                star_icon,
                26.0,
                star_col,
                star_hover,
                if fav_active {
                    "Showing Favorites only (click to show all)"
                } else {
                    "Filter Favorites only"
                },
            )
            .clicked()
            {
                app.sidebar_favorites_only = !app.sidebar_favorites_only;
            }
            if icons::button(
                ui,
                Icon::Plus,
                26.0,
                palette.text_primary,
                palette.bg_hover,
                "New Collection (Ctrl+Shift+N)",
            )
            .clicked()
            {
                app.create_dialog = Some(CreateDialog::Collection {
                    name: String::new(),
                });
            }
        } else if app.sidebar_section == SidebarSection::Flows
            && icons::button(
                ui,
                Icon::Plus,
                26.0,
                palette.text_primary,
                palette.bg_hover,
                "New Flow",
            )
            .clicked()
        {
            app.create_dialog = Some(CreateDialog::Flow {
                name: String::new(),
            });
        } else if app.sidebar_section == SidebarSection::Environments
            && icons::button(
                ui,
                Icon::Plus,
                26.0,
                palette.text_primary,
                palette.bg_hover,
                "Manage Environments",
            )
            .clicked()
        {
            app.env_modal.open = true;
            app.env_modal.editing_globals = false;
        } else if app.sidebar_section == SidebarSection::History
            && icons::button(
                ui,
                Icon::Trash,
                26.0,
                palette.text_secondary,
                palette.bg_hover,
                "Clear history",
            )
            .clicked()
        {
            app.confirm_delete = Some(ConfirmDeleteTarget::ClearHistory);
        }
    });

    if app.sidebar_section == SidebarSection::Collections && !app.collections.is_empty() {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("{} collection(s)", app.collections.len()))
                    .size(10.5)
                    .color(palette.text_muted),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .small_button(
                        RichText::new("Collapse")
                            .size(10.5)
                            .color(palette.text_muted),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Collapse all collections and folders")
                    .clicked()
                {
                    app.sidebar_expand_all_cmd = Some(false);
                }
                if ui
                    .small_button(RichText::new("Expand").size(10.5).color(palette.text_muted))
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Expand all collections and folders")
                    .clicked()
                {
                    app.sidebar_expand_all_cmd = Some(true);
                }
            });
        });
    }

    ui.add_space(4.0);
    ui.separator();
    ui.add_space(4.0);

    match app.sidebar_section {
        SidebarSection::Collections => render_collections_tree(ui, app, palette),
        SidebarSection::Flows => render_flows_list(ui, app, palette),
        SidebarSection::Environments => render_environments_list(ui, app, palette),
        SidebarSection::History => render_history_list(ui, app, palette),
    }
}

fn render_flows_list(ui: &mut Ui, app: &mut AppController, palette: ThemePalette) {
    let filter = app.sidebar_search.trim().to_ascii_lowercase();
    let flows_snapshot = app.flow_ws.flows.clone();
    let active_flow_id = app.flow_ws.active_flow_id.clone();
    let statuses = app.flow_ws.latest_statuses.clone();

    let mut select_id: Option<String> = None;
    let mut run_id: Option<String> = None;
    let mut rename_target: Option<RenameTarget> = None;
    let mut duplicate_id: Option<String> = None;
    let mut export_id: Option<String> = None;
    let mut delete_target: Option<ConfirmDeleteTarget> = None;
    let mut create_new = false;
    let mut create_sample = false;
    let mut import_flow = false;

    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("{} flow(s)", flows_snapshot.len()))
                .size(10.5)
                .color(palette.text_muted),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .small_button(RichText::new("Import").size(10.5).color(palette.text_muted))
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Import native .ruviaflow package")
                .clicked()
            {
                import_flow = true;
            }
            if ui
                .small_button(
                    RichText::new("+ New")
                        .size(10.5)
                        .color(palette.text_primary),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                create_new = true;
            }
        });
    });
    ui.add_space(4.0);

    if flows_snapshot.is_empty() {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new("No flows yet")
                    .size(13.0)
                    .color(palette.text_primary),
            );
            ui.add_space(2.0);
            ui.label(
                RichText::new(
                    "Compose multi-request API workflows with shared variables & assertions.",
                )
                .size(11.0)
                .color(palette.text_secondary),
            );
            ui.add_space(10.0);
            if ui
                .button(RichText::new("+ New Flow").strong())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                create_new = true;
            }
            if ui
                .button("Create Sample Flow")
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                create_sample = true;
            }
        });
    } else {
        egui::ScrollArea::vertical()
            .id_salt("flows_sidebar_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for flow in &flows_snapshot {
                    if !filter.is_empty()
                        && !flow.name.to_ascii_lowercase().contains(&filter)
                        && !flow.description.to_ascii_lowercase().contains(&filter)
                        && !flow
                            .tags
                            .iter()
                            .any(|t| t.to_ascii_lowercase().contains(&filter))
                    {
                        continue;
                    }
                    let is_selected = active_flow_id.as_deref() == Some(flow.id.as_str());
                    let last_status = statuses.get(&flow.id).copied();

                    let row_h = 34.0;
                    let (row_rect, row_resp) = ui.allocate_exact_size(
                        vec2(ui.available_width(), row_h),
                        egui::Sense::click(),
                    );
                    let row_resp = row_resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                    let visual_state = match (is_selected, row_resp.hovered()) {
                        (true, true) => RowVisualState::SelectedHovered,
                        (true, false) => RowVisualState::Selected,
                        (false, true) => RowVisualState::Hovered,
                        (false, false) => RowVisualState::Normal,
                    };
                    let st = palette.row_style(visual_state);
                    ui.painter()
                        .rect_filled(row_rect, CornerRadius::same(5), st.fill);
                    if st.stroke.width > 0.0 {
                        ui.painter().rect_stroke(
                            row_rect,
                            CornerRadius::same(5),
                            st.stroke,
                            egui::StrokeKind::Inside,
                        );
                    }

                    // Status dot (semantic only when a run exists)
                    let dot_col = match last_status {
                        Some(s) => crate::ui::screens::flow_results::run_status_color(s, palette),
                        None => palette.border_strong,
                    };
                    let dot_center = pos2(row_rect.left() + 10.0, row_rect.center().y);
                    ui.painter().circle_filled(dot_center, 3.0, dot_col);

                    let name_pos = pos2(row_rect.left() + 20.0, row_rect.center().y - 5.5);
                    ui.painter().text(
                        name_pos,
                        egui::Align2::LEFT_CENTER,
                        &flow.name,
                        egui::FontId::proportional(12.0),
                        st.text,
                    );

                    let meta = format!(
                        "{} nodes{}",
                        flow.nodes.len(),
                        last_status
                            .map(|s| format!(" · {}", s.label()))
                            .unwrap_or_default()
                    );
                    ui.painter().text(
                        pos2(row_rect.left() + 20.0, row_rect.center().y + 7.5),
                        egui::Align2::LEFT_CENTER,
                        meta,
                        egui::FontId::proportional(10.0),
                        st.secondary_text,
                    );

                    if row_resp.clicked() {
                        select_id = Some(flow.id.clone());
                    }

                    row_resp.context_menu(|ui| {
                        if ui.button("Open").clicked() {
                            select_id = Some(flow.id.clone());
                            ui.close_menu();
                        }
                        if ui.button("Run Flow").clicked() {
                            run_id = Some(flow.id.clone());
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button("Rename").clicked() {
                            rename_target = Some(RenameTarget::Flow {
                                id: flow.id.clone(),
                                name: flow.name.clone(),
                            });
                            ui.close_menu();
                        }
                        if ui.button("Duplicate").clicked() {
                            duplicate_id = Some(flow.id.clone());
                            ui.close_menu();
                        }
                        if ui.button("Export Flow (.ruviaflow)...").clicked() {
                            export_id = Some(flow.id.clone());
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui
                            .button(RichText::new("Delete").color(palette.danger))
                            .clicked()
                        {
                            delete_target = Some(ConfirmDeleteTarget::Flow {
                                id: flow.id.clone(),
                                name: flow.name.clone(),
                            });
                            ui.close_menu();
                        }
                    });
                }
            });
    }

    if create_new {
        app.create_dialog = Some(CreateDialog::Flow {
            name: String::new(),
        });
    }
    if create_sample {
        app.create_sample_flow();
    }
    if import_flow {
        app.import_flow_from_file();
    }
    if let Some(id) = select_id {
        app.select_flow(&id);
    }
    if let Some(id) = run_id {
        app.select_flow(&id);
        let ctx = ui.ctx().clone();
        app.request_run_active_flow(None, &ctx);
    }
    if let Some(rt) = rename_target {
        app.rename_target = Some(rt);
    }
    if let Some(id) = duplicate_id {
        app.duplicate_flow(&id);
    }
    if let Some(id) = export_id {
        app.export_flow_to_file(&id);
    }
    if let Some(dt) = delete_target {
        app.confirm_delete = Some(dt);
    }
}

fn render_collections_tree(ui: &mut Ui, app: &mut AppController, palette: ThemePalette) {
    let filter = app.sidebar_search.trim().to_ascii_lowercase();
    let fav_only = app.sidebar_favorites_only;
    let active_req_id = app.active_tab().map(|t| t.request.id.clone());
    let expand_all_cmd = app.sidebar_expand_all_cmd.take();
    let reveal_col_id = app.reveal_collection_id.take();
    let reveal_fld_id = app.reveal_folder_id.take();
    let can_move_ws = app.workspaces.len() > 1;
    let other_ws_id = app
        .workspaces
        .iter()
        .find(|w| w.id != app.active_workspace_id)
        .map(|w| w.id.clone());

    let mut actions = SidebarActions::default();

    let pointer_pos = ui.input(|i| i.pointer.hover_pos().or(i.pointer.interact_pos()));
    let primary_down = ui.input(|i| i.pointer.primary_down());
    let primary_released = ui.input(|i| i.pointer.primary_released());
    let escape_pressed = ui.input(|i| i.key_pressed(egui::Key::Escape));

    if escape_pressed && app.drag_state.is_some() {
        app.drag_state = None;
    }

    if let Some(ref mut ds) = app.drag_state {
        if !ds.active {
            if let Some(pos) = pointer_pos {
                if pos.distance(ds.start_pos) >= DRAG_THRESHOLD_PX {
                    ds.active = true;
                }
            }
        }
    }

    let active_drag: Option<SidebarDragState> =
        app.drag_state.as_ref().filter(|d| d.active).cloned();
    if active_drag.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    }

    let mut drop_valid_badge: Option<(bool, String)> = None;
    let collections_snapshot: Vec<CollectionTree> = app.collections.clone();
    let pinned_list = app.pinned_requests();
    let favorite_list = app.favorite_requests();

    if collections_snapshot.is_empty() {
        ui.add_space(28.0);
        ui.vertical_centered(|ui| {
            icons::inline(ui, Icon::Collection, 28.0, palette.text_muted);
            ui.add_space(8.0);
            ui.label(
                RichText::new("No collections yet")
                    .size(13.0)
                    .color(palette.text_primary),
            );
            ui.add_space(2.0);
            ui.label(
                RichText::new("Create one or import a .har, Postman, or OpenAPI file.")
                    .size(11.5)
                    .color(palette.text_secondary),
            );
            ui.add_space(12.0);
            if ui
                .button(
                    RichText::new("Import File / .har")
                        .color(palette.text_primary)
                        .strong(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                actions.open_import = true;
            }
            if ui
                .button("New Collection")
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                actions.new_col = true;
            }
        });
    } else {
        let mut shown_collections = 0usize;
        let scroll_out = egui::ScrollArea::vertical()
            .id_salt("collections_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // Dedicated auto-scroll when dragging near viewport top/bottom edges.
                if active_drag.is_some() {
                    if let Some(pos) = pointer_pos {
                        let clip = ui.clip_rect();
                        if pos.y < clip.top() + 28.0 && pos.y >= clip.top() - 20.0 {
                            ui.scroll_with_delta(vec2(0.0, 6.0));
                            ui.ctx().request_repaint();
                        } else if pos.y > clip.bottom() - 28.0 && pos.y <= clip.bottom() + 20.0 {
                            ui.scroll_with_delta(vec2(0.0, -6.0));
                            ui.ctx().request_repaint();
                        }
                    }
                }

                // Dedicated Pinned section near the top of the collection sidebar.
                if !pinned_list.is_empty() && !fav_only {
                    render_shortcut_section(
                        ui,
                        "sidebar_pinned_sec",
                        "Pinned",
                        Icon::PinFilled,
                        palette.text_primary,
                        &pinned_list,
                        &filter,
                        active_req_id.as_deref(),
                        palette,
                        &mut actions,
                    );
                    ui.add_space(4.0);
                }

                // Dedicated Favorites section in the sidebar.
                if !favorite_list.is_empty() {
                    render_shortcut_section(
                        ui,
                        "sidebar_favorites_sec",
                        "Favorites",
                        Icon::StarFilled,
                        palette.warning,
                        &favorite_list,
                        &filter,
                        active_req_id.as_deref(),
                        palette,
                        &mut actions,
                    );
                    ui.add_space(4.0);
                }

                if (!pinned_list.is_empty() && !fav_only) || !favorite_list.is_empty() {
                    ui.separator();
                    ui.add_space(4.0);
                }

                for tree in &collections_snapshot {
                    let col_matches = (filter.is_empty()
                        || tree.collection.name.to_ascii_lowercase().contains(&filter)
                        || tree
                            .folders
                            .iter()
                            .any(|f| f.name.to_ascii_lowercase().contains(&filter))
                        || tree
                            .requests
                            .iter()
                            .any(|r| request_matches_filter(r, &filter)))
                        && (!fav_only || tree.requests.iter().any(|r| r.is_favorite));
                    if !col_matches {
                        continue;
                    }
                    shown_collections += 1;

                    let col_id = tree.collection.id.clone();
                    let header_id = ui.make_persistent_id(format!("col_{col_id}"));
                    let default_open = !filter.is_empty() || fav_only || tree.requests.len() <= 40;
                    let mut state =
                        egui::collapsing_header::CollapsingState::load_with_default_open(
                            ui.ctx(),
                            header_id,
                            default_open,
                        );
                    if let Some(exp) = expand_all_cmd {
                        state.set_open(exp);
                    }
                    if reveal_col_id.as_deref() == Some(col_id.as_str()) {
                        state.set_open(true);
                    }

                    let is_col_drag_source = matches!(
                        active_drag.as_ref().map(|d| &d.item),
                        Some(MoveItem::Collection { collection_id }) if collection_id == &col_id
                    );

                    // Allocate full-width draggable collection header row (background painted behind).
                    let bg_slot = ui.painter().add(Shape::Noop);
                    let total_w = ui.available_width();
                    let (header_rect, header_resp) =
                        ui.allocate_exact_size(vec2(total_w, 26.0), egui::Sense::click_and_drag());
                    let header_resp = header_resp.on_hover_cursor(if active_drag.is_some() {
                        egui::CursorIcon::Grabbing
                    } else {
                        egui::CursorIcon::PointingHand
                    });
                    let header_hovered = pointer_pos.is_some_and(|p| header_rect.contains(p));
                    let header_focused = header_resp.has_focus();

                    let mut visual_state = if is_col_drag_source {
                        RowVisualState::DragSource
                    } else if header_focused {
                        RowVisualState::Focused
                    } else if header_hovered && active_drag.is_none() {
                        RowVisualState::Hovered
                    } else {
                        RowVisualState::Normal
                    };

                    // Drop-zone handling distinguishes Collection reordering from Request/Folder root drop.
                    if let (Some(drag), Some(pos)) = (&active_drag, pointer_pos) {
                        if header_hovered {
                            match &drag.item {
                                MoveItem::Collection { .. } => {
                                    let rel_y =
                                        (pos.y - header_rect.top()) / header_rect.height().max(1.0);
                                    let target = if rel_y < 0.5 {
                                        DropTarget::BeforeCollection {
                                            target_collection_id: col_id.clone(),
                                        }
                                    } else {
                                        DropTarget::AfterCollection {
                                            target_collection_id: col_id.clone(),
                                        }
                                    };
                                    let valid =
                                        validate_move(&collections_snapshot, &drag.item, &target)
                                            .is_ok();
                                    if valid {
                                        let y = if rel_y < 0.5 {
                                            header_rect.top()
                                        } else {
                                            header_rect.bottom()
                                        };
                                        paint_insertion_line(
                                            ui,
                                            header_rect.left(),
                                            header_rect.right(),
                                            y,
                                            palette.accent,
                                        );
                                        drop_valid_badge = Some((
                                            true,
                                            if rel_y < 0.5 {
                                                format!("Reorder before '{}'", tree.collection.name)
                                            } else {
                                                format!("Reorder after '{}'", tree.collection.name)
                                            },
                                        ));
                                        if primary_released {
                                            actions.pending_drop =
                                                Some((drag.item.clone(), target));
                                        }
                                    } else if !is_col_drag_source {
                                        visual_state = RowVisualState::InvalidDropTarget;
                                        drop_valid_badge =
                                            Some((false, "Cannot reorder relative to self".into()));
                                    }
                                }
                                MoveItem::Request { .. } | MoveItem::Folder { .. } => {
                                    let target = DropTarget::CollectionRoot {
                                        collection_id: col_id.clone(),
                                    };
                                    let valid =
                                        validate_move(&collections_snapshot, &drag.item, &target)
                                            .is_ok();
                                    visual_state = if valid {
                                        RowVisualState::ValidDropTarget
                                    } else {
                                        RowVisualState::InvalidDropTarget
                                    };
                                    drop_valid_badge = Some((
                                        valid,
                                        format!("Drop in '{}' root", tree.collection.name),
                                    ));
                                    if primary_released && valid {
                                        actions.pending_drop = Some((drag.item.clone(), target));
                                    }
                                }
                            }
                        }
                    }

                    paint_row_background(ui, bg_slot, header_rect, palette, visual_state);
                    let st = palette.row_style(visual_state);

                    // Chevron hit region
                    let chev_rect = Rect::from_center_size(
                        pos2(header_rect.left() + 10.0, header_rect.center().y),
                        vec2(16.0, 16.0),
                    );
                    let chev_resp = ui
                        .interact(
                            chev_rect,
                            ui.id().with(("col_chev", &col_id)),
                            egui::Sense::click(),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    let chev = if state.is_open() {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    };
                    icons::paint(
                        ui.painter(),
                        Rect::from_center_size(chev_rect.center(), vec2(11.0, 11.0)),
                        chev,
                        st.secondary_text,
                    );

                    // Collection icon
                    let icon_rect = Rect::from_center_size(
                        pos2(header_rect.left() + 26.0, header_rect.center().y),
                        vec2(13.0, 13.0),
                    );
                    icons::paint(ui.painter(), icon_rect, Icon::Collection, st.text);

                    // Right side count + subtle hover grip handle
                    let count = if fav_only {
                        tree.requests.iter().filter(|r| r.is_favorite).count()
                    } else {
                        tree.requests.len()
                    };
                    let mut right_x = header_rect.right() - 6.0;
                    if header_hovered && active_drag.is_none() {
                        let grip_rect = Rect::from_center_size(
                            pos2(right_x - 6.0, header_rect.center().y),
                            vec2(11.0, 11.0),
                        );
                        icons::paint(ui.painter(), grip_rect, Icon::Grip, st.secondary_text);
                        right_x -= 16.0;
                    }
                    ui.painter().text(
                        pos2(right_x, header_rect.center().y),
                        egui::Align2::RIGHT_CENTER,
                        count.to_string(),
                        egui::FontId::new(10.5, egui::FontFamily::Monospace),
                        st.secondary_text,
                    );

                    // Clipped collection title
                    let title_left = header_rect.left() + 38.0;
                    let title_right = (right_x - 24.0).max(title_left + 16.0);
                    let title_rect = Rect::from_min_max(
                        pos2(title_left, header_rect.top()),
                        pos2(title_right, header_rect.bottom()),
                    );
                    paint_clipped_text(
                        ui,
                        title_rect,
                        &tree.collection.name,
                        egui::FontId::new(12.5, egui::FontFamily::Proportional),
                        st.text,
                    );

                    if chev_resp.clicked() || (header_resp.clicked() && active_drag.is_none()) {
                        state.toggle(ui);
                    }
                    if header_resp.drag_started() && active_drag.is_none() {
                        if let Some(pos) = ui.input(|i| i.pointer.press_origin().or(pointer_pos)) {
                            actions.drag_start = Some(SidebarDragState {
                                item: MoveItem::Collection {
                                    collection_id: col_id.clone(),
                                },
                                label: tree.collection.name.clone(),
                                item_count: Some(tree.requests.len()),
                                method: None,
                                start_pos: pos,
                                active: false,
                                hover_expand: None,
                            });
                        }
                    }

                    header_resp
                        .clone()
                        .on_hover_text(format!("{} — drag to reorder", tree.collection.name))
                        .context_menu(|ui| {
                            if ui.button("New Request").clicked() {
                                actions.new_req = Some((col_id.clone(), None));
                                ui.close_menu();
                            }
                            if ui.button("New Folder").clicked() {
                                actions.new_folder = Some((col_id.clone(), None));
                                ui.close_menu();
                            }
                            if ui.button("Run Collection").clicked() {
                                actions.run_col = Some(col_id.clone());
                                ui.close_menu();
                            }
                            if ui.button("Export Collection...").clicked() {
                                actions.export_col = Some(col_id.clone());
                                ui.close_menu();
                            }
                            if can_move_ws {
                                if let Some(ref target_ws) = other_ws_id {
                                    if ui.button("Move Collection to Workspace...").clicked() {
                                        actions.move_col_ws = Some(MoveCollectionDialogState {
                                            collection_id: col_id.clone(),
                                            collection_name: tree.collection.name.clone(),
                                            target_workspace_id: target_ws.clone(),
                                        });
                                        ui.close_menu();
                                    }
                                }
                            }
                            ui.separator();
                            if ui.button("Rename").clicked() {
                                actions.rename = Some(RenameTarget::Collection {
                                    id: col_id.clone(),
                                    name: tree.collection.name.clone(),
                                });
                                ui.close_menu();
                            }
                            if ui
                                .button(RichText::new("Delete").color(palette.danger))
                                .clicked()
                            {
                                actions.delete = Some(ConfirmDeleteTarget::Collection {
                                    id: col_id.clone(),
                                    name: tree.collection.name.clone(),
                                });
                                ui.close_menu();
                            }
                        });

                    let body_resp = state.show_body_indented(&header_resp, ui, |ui| {
                        let root_empty = tree.child_folders(None).is_empty()
                            && tree.requests_in_folder(None).is_empty();
                        if root_empty && filter.is_empty() && !fav_only {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("Empty —")
                                        .size(11.0)
                                        .color(palette.text_muted),
                                );
                                if ui
                                    .small_button(RichText::new("+ Request").size(10.5))
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    actions.new_req = Some((col_id.clone(), None));
                                }
                                if ui
                                    .small_button(RichText::new("+ Folder").size(10.5))
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    actions.new_folder = Some((col_id.clone(), None));
                                }
                            });
                        } else {
                            render_folder_children(
                                ui,
                                &collections_snapshot,
                                tree,
                                None,
                                &filter,
                                fav_only,
                                expand_all_cmd,
                                reveal_fld_id.as_deref(),
                                active_req_id.as_deref(),
                                active_drag.as_ref(),
                                pointer_pos,
                                primary_released,
                                palette,
                                &mut actions,
                                &mut drop_valid_badge,
                            );
                        }
                    });
                    let _ = body_resp;
                }

                if shown_collections == 0 {
                    ui.add_space(20.0);
                    ui.vertical_centered(|ui| {
                        if fav_only && favorite_list.is_empty() {
                            icons::inline(ui, Icon::Star, 22.0, palette.text_muted);
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new("No favorited requests yet")
                                    .size(12.0)
                                    .color(palette.text_secondary),
                            );
                            ui.label(
                                RichText::new("Click the star on any request to bookmark it.")
                                    .size(11.0)
                                    .color(palette.text_muted),
                            );
                        } else {
                            ui.label(
                                RichText::new(format!("No matches for '{}'", app.sidebar_search))
                                    .size(12.0)
                                    .color(palette.text_secondary),
                            );
                            ui.add_space(6.0);
                            if ui
                                .small_button("Clear filter")
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                app.sidebar_search.clear();
                                app.sidebar_favorites_only = false;
                            }
                        }
                    });
                }
            });
        let _ = scroll_out;
    }

    // Track hover-to-expand collapsed folders during active drag.
    if let Some(ref mut ds) = app.drag_state {
        if ds.active {
            match actions.hovered_collapsed_folder.take() {
                Some(fid) => match &ds.hover_expand {
                    Some((cur, started)) if cur == &fid => {
                        if started.elapsed() >= HOVER_EXPAND_DELAY {
                            actions.expand_folder_now = Some(fid);
                            ds.hover_expand = None;
                        } else {
                            ui.ctx().request_repaint();
                        }
                    }
                    _ => {
                        ds.hover_expand = Some((fid, Instant::now()));
                        ui.ctx().request_repaint();
                    }
                },
                None => {
                    ds.hover_expand = None;
                }
            }
        }
    }
    if let Some(fid) = actions.expand_folder_now {
        let header_id = ui.make_persistent_id(format!("fld_{fid}"));
        let mut st = egui::collapsing_header::CollapsingState::load_with_default_open(
            ui.ctx(),
            header_id,
            false,
        );
        st.set_open(true);
        st.store(ui.ctx());
    }

    // Floating drag preview near cursor with item count & validity cue.
    if let (Some(ref drag), Some(pos)) = (&active_drag, pointer_pos) {
        let (pill_border, badge_text, cue_icon) = match drop_valid_badge {
            Some((true, ref msg)) => (palette.success, msg.as_str(), Icon::Check),
            Some((false, ref msg)) => (palette.danger, msg.as_str(), Icon::Close),
            None => (
                palette.accent,
                match drag.item {
                    MoveItem::Collection { .. } => "Drop between collections to reorder",
                    _ => "Drop on a folder or collection",
                },
                Icon::Move,
            ),
        };
        let label_text = match drag.item_count {
            Some(n) if n > 0 => format!("{} ({n})", drag.label),
            _ => drag.label.clone(),
        };
        egui::Area::new(egui::Id::new("sidebar_drag_preview"))
            .fixed_pos(pos + vec2(14.0, 10.0))
            .order(egui::Order::Tooltip)
            .interactable(false)
            .show(ui.ctx(), |ui| {
                egui::Frame::NONE
                    .fill(palette.bg_surface)
                    .stroke(Stroke::new(1.5_f32, pill_border))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(10, 6))
                    .shadow(egui::Shadow {
                        offset: [0, 4],
                        blur: 14,
                        spread: 0,
                        color: Color32::from_black_alpha(if palette.is_dark { 150 } else { 40 }),
                    })
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if let Some(ref m) = drag.method {
                                method_text(ui, m, palette);
                            } else if matches!(drag.item, MoveItem::Collection { .. }) {
                                icons::inline(ui, Icon::Collection, 13.0, palette.text_primary);
                            } else {
                                icons::inline(ui, Icon::Folder, 13.0, palette.text_primary);
                            }
                            ui.label(
                                RichText::new(&label_text)
                                    .size(12.0)
                                    .strong()
                                    .color(palette.text_primary),
                            );
                        });
                        ui.horizontal(|ui| {
                            icons::inline(ui, cue_icon, 11.0, pill_border);
                            ui.label(RichText::new(badge_text).size(10.5).color(pill_border));
                        });
                    });
            });
    }

    if let Some(start) = actions.drag_start {
        if app.drag_state.is_none() {
            app.drag_state = Some(start);
        }
    }
    if let Some((item, target)) = actions.pending_drop {
        app.drag_state = None;
        app.perform_move(item, target);
    } else if primary_released || !primary_down {
        app.drag_state = None;
    }

    if actions.open_import {
        app.open_import_modal();
    }
    if actions.new_col {
        app.create_dialog = Some(CreateDialog::Collection {
            name: String::new(),
        });
    }
    if let Some(req) = actions.open_req {
        app.open_request_in_tab(req);
    }
    if let Some((cid, fid)) = actions.new_req {
        app.create_request_in(cid, fid);
    }
    if let Some((cid, pid)) = actions.new_folder {
        app.create_dialog = Some(CreateDialog::Folder {
            collection_id: cid,
            parent_folder_id: pid,
            name: String::new(),
        });
    }
    if let Some(req) = actions.dup_req {
        app.duplicate_request_in_tree(&req);
    }
    if let Some(ren) = actions.rename {
        app.rename_target = Some(ren);
    }
    if let Some(del) = actions.delete {
        app.confirm_delete = Some(del);
    }
    if let Some(cid) = actions.run_col {
        app.open_runner_for_collection(&cid);
    }
    if let Some((cid, fid)) = actions.run_folder {
        app.open_runner_for_folder(&cid, &fid);
    }
    if let Some(cid) = actions.export_col {
        app.open_export_modal_for_collection(cid);
    }
    if let Some(rid) = actions.toggle_fav {
        app.toggle_request_favorite(&rid);
    }
    if let Some(rid) = actions.toggle_pin {
        app.toggle_request_pin(&rid);
    }
    if let Some(req) = actions.move_req {
        app.open_move_dialog_for_request(&req);
    }
    if let Some(folder) = actions.move_folder {
        app.open_move_dialog_for_folder(&folder);
    }
    if let Some(dlg) = actions.move_col_ws {
        app.move_collection_dialog = Some(dlg);
    }
}

#[allow(clippy::too_many_arguments)]
fn render_shortcut_section(
    ui: &mut Ui,
    id_salt: &str,
    title: &str,
    icon: Icon,
    icon_color: Color32,
    requests: &[ApiRequest],
    filter: &str,
    active_req_id: Option<&str>,
    palette: ThemePalette,
    actions: &mut SidebarActions,
) {
    let filtered: Vec<&ApiRequest> = requests
        .iter()
        .filter(|r| filter.is_empty() || request_matches_filter(r, filter))
        .collect();
    if filtered.is_empty() {
        return;
    }

    let header_id = ui.make_persistent_id(id_salt);
    let mut state =
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), header_id, true);

    let bg_slot = ui.painter().add(Shape::Noop);
    let (hdr_rect, hdr_resp) =
        ui.allocate_exact_size(vec2(ui.available_width(), 22.0), egui::Sense::click());
    let hdr_resp = hdr_resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if hdr_resp.hovered() {
        paint_row_background(ui, bg_slot, hdr_rect, palette, RowVisualState::Hovered);
    }
    let chev = if state.is_open() {
        Icon::ChevronDown
    } else {
        Icon::ChevronRight
    };
    icons::paint(
        ui.painter(),
        Rect::from_center_size(
            pos2(hdr_rect.left() + 9.0, hdr_rect.center().y),
            vec2(10.0, 10.0),
        ),
        chev,
        palette.text_muted,
    );
    icons::paint(
        ui.painter(),
        Rect::from_center_size(
            pos2(hdr_rect.left() + 24.0, hdr_rect.center().y),
            vec2(12.0, 12.0),
        ),
        icon,
        icon_color,
    );
    ui.painter().text(
        pos2(hdr_rect.left() + 36.0, hdr_rect.center().y),
        egui::Align2::LEFT_CENTER,
        title,
        egui::FontId::new(11.5, egui::FontFamily::Proportional),
        palette.text_secondary,
    );
    ui.painter().text(
        pos2(hdr_rect.right() - 6.0, hdr_rect.center().y),
        egui::Align2::RIGHT_CENTER,
        filtered.len().to_string(),
        egui::FontId::new(10.5, egui::FontFamily::Monospace),
        palette.text_muted,
    );
    if hdr_resp.clicked() {
        state.toggle(ui);
    }

    state.show_body_indented(&hdr_resp, ui, |ui| {
        for req in filtered {
            render_request_row(
                ui,
                id_salt,
                req,
                active_req_id,
                false,
                palette,
                actions,
                None,
                None,
                false,
                &[],
                &mut None,
            );
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn render_folder_children(
    ui: &mut Ui,
    all_trees: &[CollectionTree],
    tree: &CollectionTree,
    parent_folder_id: Option<&str>,
    filter: &str,
    fav_only: bool,
    expand_all_cmd: Option<bool>,
    reveal_folder_id: Option<&str>,
    active_req_id: Option<&str>,
    active_drag: Option<&SidebarDragState>,
    pointer_pos: Option<egui::Pos2>,
    primary_released: bool,
    palette: ThemePalette,
    actions: &mut SidebarActions,
    drop_valid_badge: &mut Option<(bool, String)>,
) {
    for folder in tree.child_folders(parent_folder_id) {
        let descendant_reqs = tree.collect_requests_recursive(Some(&folder.id));
        let descendant_folders = tree.child_folders(Some(&folder.id));
        let matches = (filter.is_empty()
            || folder.name.to_ascii_lowercase().contains(filter)
            || descendant_reqs
                .iter()
                .any(|r| request_matches_filter(r, filter)))
            && (!fav_only || descendant_reqs.iter().any(|r| r.is_favorite));
        if !matches {
            continue;
        }

        let header_id = ui.make_persistent_id(format!("fld_{}", folder.id));
        let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
            ui.ctx(),
            header_id,
            !filter.is_empty() || fav_only,
        );
        if let Some(exp) = expand_all_cmd {
            state.set_open(exp);
        }
        if reveal_folder_id == Some(folder.id.as_str())
            || reveal_folder_id.is_some_and(|rfid| tree.is_descendant_folder(&folder.id, rfid))
        {
            state.set_open(true);
        }

        let is_drag_source = matches!(
            active_drag.map(|d| &d.item),
            Some(MoveItem::Folder { folder_id, .. }) if folder_id == &folder.id
        );

        // Full-width draggable folder row (background painted behind text & icons).
        let bg_slot = ui.painter().add(Shape::Noop);
        let total_w = ui.available_width();
        let (row_rect, row_resp) =
            ui.allocate_exact_size(vec2(total_w, 24.0), egui::Sense::click_and_drag());
        let row_resp = row_resp.on_hover_cursor(if active_drag.is_some() {
            egui::CursorIcon::Grabbing
        } else {
            egui::CursorIcon::PointingHand
        });

        let hovered = pointer_pos.is_some_and(|p| row_rect.contains(p));
        let focused = row_resp.has_focus();

        let mut visual_state = if is_drag_source {
            RowVisualState::DragSource
        } else if focused {
            RowVisualState::Focused
        } else if hovered && active_drag.is_none() {
            RowVisualState::Hovered
        } else {
            RowVisualState::Normal
        };

        // Drag-over drop zones: top 25% Before, middle 50% Inside, bottom 25% After.
        if let (Some(drag), Some(pos)) = (active_drag, pointer_pos) {
            if hovered {
                if matches!(drag.item, MoveItem::Collection { .. }) {
                    visual_state = RowVisualState::InvalidDropTarget;
                    *drop_valid_badge = Some((false, "Collections cannot be nested".to_string()));
                } else {
                    let rel_y = (pos.y - row_rect.top()) / row_rect.height().max(1.0);
                    let target = if rel_y < 0.25 {
                        DropTarget::BeforeFolder {
                            collection_id: tree.collection.id.clone(),
                            parent_folder_id: folder.parent_folder_id.clone(),
                            target_folder_id: folder.id.clone(),
                        }
                    } else if rel_y > 0.75 {
                        DropTarget::AfterFolder {
                            collection_id: tree.collection.id.clone(),
                            parent_folder_id: folder.parent_folder_id.clone(),
                            target_folder_id: folder.id.clone(),
                        }
                    } else {
                        DropTarget::FolderInside {
                            collection_id: tree.collection.id.clone(),
                            folder_id: folder.id.clone(),
                        }
                    };
                    let valid = validate_move(all_trees, &drag.item, &target).is_ok();
                    match &target {
                        DropTarget::FolderInside { .. } => {
                            visual_state = if valid {
                                RowVisualState::ValidDropTarget
                            } else {
                                RowVisualState::InvalidDropTarget
                            };
                            if valid && !state.is_open() {
                                actions.hovered_collapsed_folder = Some(folder.id.clone());
                            }
                            *drop_valid_badge = Some((
                                valid,
                                if valid {
                                    format!("Move into '{}'", folder.name)
                                } else {
                                    "Cannot move folder into itself/descendant".to_string()
                                },
                            ));
                        }
                        DropTarget::BeforeFolder { .. } => {
                            if valid {
                                paint_insertion_line(
                                    ui,
                                    row_rect.left(),
                                    row_rect.right(),
                                    row_rect.top(),
                                    palette.accent,
                                );
                                *drop_valid_badge =
                                    Some((true, format!("Insert before '{}'", folder.name)));
                            } else {
                                visual_state = RowVisualState::InvalidDropTarget;
                                *drop_valid_badge =
                                    Some((false, "Invalid drop target".to_string()));
                            }
                        }
                        DropTarget::AfterFolder { .. } => {
                            if valid {
                                paint_insertion_line(
                                    ui,
                                    row_rect.left(),
                                    row_rect.right(),
                                    row_rect.bottom(),
                                    palette.accent,
                                );
                                *drop_valid_badge =
                                    Some((true, format!("Insert after '{}'", folder.name)));
                            } else {
                                visual_state = RowVisualState::InvalidDropTarget;
                                *drop_valid_badge =
                                    Some((false, "Invalid drop target".to_string()));
                            }
                        }
                        _ => {}
                    }
                    if primary_released && valid {
                        actions.pending_drop = Some((drag.item.clone(), target));
                    }
                }
            }
        }

        paint_row_background(ui, bg_slot, row_rect, palette, visual_state);
        let st = palette.row_style(visual_state);

        // Chevron + Folder icons + Right count + subtle Grip handle on hover
        let chev = if state.is_open() {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        };
        icons::paint(
            ui.painter(),
            Rect::from_center_size(
                pos2(row_rect.left() + 9.0, row_rect.center().y),
                vec2(10.0, 10.0),
            ),
            chev,
            st.secondary_text,
        );
        let ficon = if state.is_open() {
            Icon::FolderOpen
        } else {
            Icon::Folder
        };
        icons::paint(
            ui.painter(),
            Rect::from_center_size(
                pos2(row_rect.left() + 24.0, row_rect.center().y),
                vec2(13.0, 13.0),
            ),
            ficon,
            st.secondary_text,
        );

        let mut right_x = row_rect.right() - 6.0;
        if hovered && active_drag.is_none() {
            let grip_rect =
                Rect::from_center_size(pos2(right_x - 6.0, row_rect.center().y), vec2(10.5, 10.5));
            icons::paint(ui.painter(), grip_rect, Icon::Grip, st.secondary_text);
            right_x -= 15.0;
        }
        ui.painter().text(
            pos2(right_x, row_rect.center().y),
            egui::Align2::RIGHT_CENTER,
            descendant_reqs.len().to_string(),
            egui::FontId::new(10.5, egui::FontFamily::Monospace),
            st.secondary_text,
        );

        let title_left = row_rect.left() + 36.0;
        let title_right = (right_x - 22.0).max(title_left + 12.0);
        paint_clipped_text(
            ui,
            Rect::from_min_max(
                pos2(title_left, row_rect.top()),
                pos2(title_right, row_rect.bottom()),
            ),
            &folder.name,
            egui::FontId::new(12.0, egui::FontFamily::Proportional),
            st.text,
        );

        if row_resp.clicked() && active_drag.is_none() {
            state.toggle(ui);
        }
        if row_resp.drag_started() && active_drag.is_none() {
            if let Some(pos) = ui.input(|i| i.pointer.press_origin().or(pointer_pos)) {
                let total_items = descendant_reqs.len() + descendant_folders.len();
                actions.drag_start = Some(SidebarDragState {
                    item: MoveItem::Folder {
                        folder_id: folder.id.clone(),
                        source_collection_id: tree.collection.id.clone(),
                    },
                    label: folder.name.clone(),
                    item_count: Some(total_items),
                    method: None,
                    start_pos: pos,
                    active: false,
                    hover_expand: None,
                });
            }
        }

        row_resp
            .clone()
            .on_hover_text(format!("{} — drag to move or reorder", folder.name))
            .context_menu(|ui| {
                if ui.button("New Request").clicked() {
                    actions.new_req = Some((tree.collection.id.clone(), Some(folder.id.clone())));
                    ui.close_menu();
                }
                if ui.button("New Subfolder").clicked() {
                    actions.new_folder =
                        Some((tree.collection.id.clone(), Some(folder.id.clone())));
                    ui.close_menu();
                }
                if ui.button("Run Folder").clicked() {
                    actions.run_folder = Some((tree.collection.id.clone(), folder.id.clone()));
                    ui.close_menu();
                }
                ui.separator();
                if ui.button("Move to...").clicked() {
                    actions.move_folder = Some(folder.clone());
                    ui.close_menu();
                }
                if ui.button("Rename").clicked() {
                    actions.rename = Some(RenameTarget::Folder {
                        id: folder.id.clone(),
                        name: folder.name.clone(),
                    });
                    ui.close_menu();
                }
                if ui
                    .button(RichText::new("Delete").color(palette.danger))
                    .clicked()
                {
                    actions.delete = Some(ConfirmDeleteTarget::Folder {
                        id: folder.id.clone(),
                        name: folder.name.clone(),
                    });
                    ui.close_menu();
                }
            });

        state.show_body_indented(&row_resp, ui, |ui| {
            let is_empty = descendant_folders.is_empty()
                && tree.requests_in_folder(Some(&folder.id)).is_empty();
            if is_empty && filter.is_empty() && !fav_only {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Empty folder —")
                            .size(11.0)
                            .color(palette.text_muted),
                    );
                    if ui
                        .small_button(RichText::new("+ Request").size(10.5))
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        actions.new_req =
                            Some((tree.collection.id.clone(), Some(folder.id.clone())));
                    }
                });
            } else {
                render_folder_children(
                    ui,
                    all_trees,
                    tree,
                    Some(&folder.id),
                    filter,
                    fav_only,
                    expand_all_cmd,
                    reveal_folder_id,
                    active_req_id,
                    active_drag,
                    pointer_pos,
                    primary_released,
                    palette,
                    actions,
                    drop_valid_badge,
                );
            }
        });
    }

    for req in tree.requests_in_folder(parent_folder_id) {
        if !filter.is_empty() && !request_matches_filter(req, filter) {
            continue;
        }
        if fav_only && !req.is_favorite {
            continue;
        }
        render_request_row(
            ui,
            "tree",
            req,
            active_req_id,
            true,
            palette,
            actions,
            active_drag,
            pointer_pos,
            primary_released,
            all_trees,
            drop_valid_badge,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_request_row(
    ui: &mut Ui,
    section_salt: &str,
    req: &ApiRequest,
    active_req_id: Option<&str>,
    allow_drag: bool,
    palette: ThemePalette,
    actions: &mut SidebarActions,
    active_drag: Option<&SidebarDragState>,
    pointer_pos: Option<egui::Pos2>,
    primary_released: bool,
    all_trees: &[CollectionTree],
    drop_valid_badge: &mut Option<(bool, String)>,
) {
    let is_selected = active_req_id == Some(req.id.as_str());
    let is_drag_source = allow_drag
        && matches!(
            active_drag.map(|d| &d.item),
            Some(MoveItem::Request { request_id, .. }) if request_id == &req.id
        );

    let bg_slot = ui.painter().add(Shape::Noop);
    let total_w = ui.available_width();
    let (row_rect, row_resp) = ui.allocate_exact_size(
        vec2(total_w, 24.0),
        if allow_drag {
            egui::Sense::click_and_drag()
        } else {
            egui::Sense::click()
        },
    );
    let row_resp = row_resp.on_hover_cursor(if active_drag.is_some() {
        egui::CursorIcon::Grabbing
    } else {
        egui::CursorIcon::PointingHand
    });

    let hovered = pointer_pos.is_some_and(|p| row_rect.contains(p));
    let focused = row_resp.has_focus();

    let mut visual_state = if is_drag_source {
        RowVisualState::DragSource
    } else if is_selected && hovered && active_drag.is_none() {
        RowVisualState::SelectedHovered
    } else if is_selected {
        RowVisualState::Selected
    } else if focused {
        RowVisualState::Focused
    } else if hovered && active_drag.is_none() {
        RowVisualState::Hovered
    } else {
        RowVisualState::Normal
    };

    if allow_drag {
        if let (Some(drag), Some(pos), Some(col_id)) =
            (active_drag, pointer_pos, req.collection_id.as_deref())
        {
            if hovered {
                if matches!(drag.item, MoveItem::Collection { .. }) {
                    visual_state = RowVisualState::InvalidDropTarget;
                    *drop_valid_badge = Some((false, "Collections cannot be nested".to_string()));
                } else {
                    let rel_y = (pos.y - row_rect.top()) / row_rect.height().max(1.0);
                    let target = if rel_y < 0.5 {
                        DropTarget::BeforeRequest {
                            collection_id: col_id.to_string(),
                            folder_id: req.folder_id.clone(),
                            target_request_id: req.id.clone(),
                        }
                    } else {
                        DropTarget::AfterRequest {
                            collection_id: col_id.to_string(),
                            folder_id: req.folder_id.clone(),
                            target_request_id: req.id.clone(),
                        }
                    };
                    let valid = validate_move(all_trees, &drag.item, &target).is_ok();
                    if valid {
                        let y = if rel_y < 0.5 {
                            row_rect.top()
                        } else {
                            row_rect.bottom()
                        };
                        paint_insertion_line(
                            ui,
                            row_rect.left(),
                            row_rect.right(),
                            y,
                            palette.accent,
                        );
                        *drop_valid_badge = Some((
                            true,
                            if rel_y < 0.5 {
                                format!("Insert before '{}'", req.name)
                            } else {
                                format!("Insert after '{}'", req.name)
                            },
                        ));
                        if primary_released {
                            actions.pending_drop = Some((drag.item.clone(), target));
                        }
                    } else if !is_drag_source {
                        visual_state = RowVisualState::InvalidDropTarget;
                        *drop_valid_badge = Some((false, "Invalid drop target".to_string()));
                    }
                }
            }
        }
    }

    paint_row_background(ui, bg_slot, row_rect, palette, visual_state);

    let style = palette.row_style(visual_state);
    let show_hover_actions = hovered && active_drag.is_none();

    let mut right_cursor = row_rect.right() - 4.0;
    let btn_size = 18.0;
    let mut fav_clicked = false;
    let mut pin_clicked = false;

    if req.is_favorite || show_hover_actions {
        let star_rect = Rect::from_center_size(
            pos2(right_cursor - btn_size * 0.5, row_rect.center().y),
            vec2(btn_size, btn_size),
        );
        right_cursor -= btn_size + 2.0;
        let s_resp = ui
            .interact(
                star_rect,
                ui.id().with((section_salt, "fav", &req.id)),
                egui::Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if s_resp.hovered() {
            ui.painter()
                .rect_filled(star_rect, CornerRadius::same(4), palette.bg_surface);
        }
        let icon_rect = Rect::from_center_size(star_rect.center(), vec2(11.5, 11.5));
        let (s_icon, s_col) = if req.is_favorite {
            (Icon::StarFilled, palette.warning)
        } else {
            (Icon::Star, style.secondary_text)
        };
        icons::paint(ui.painter(), icon_rect, s_icon, s_col);
        if s_resp
            .on_hover_text(if req.is_favorite {
                "Remove from Favorites"
            } else {
                "Add to Favorites"
            })
            .clicked()
        {
            fav_clicked = true;
        }
    }

    if req.is_pinned || show_hover_actions {
        let pin_rect = Rect::from_center_size(
            pos2(right_cursor - btn_size * 0.5, row_rect.center().y),
            vec2(btn_size, btn_size),
        );
        right_cursor -= btn_size + 2.0;
        let p_resp = ui
            .interact(
                pin_rect,
                ui.id().with((section_salt, "pin", &req.id)),
                egui::Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if p_resp.hovered() {
            ui.painter()
                .rect_filled(pin_rect, CornerRadius::same(4), palette.bg_surface);
        }
        let icon_rect = Rect::from_center_size(pin_rect.center(), vec2(11.5, 11.5));
        let (p_icon, p_col) = if req.is_pinned {
            (Icon::PinFilled, palette.text_primary)
        } else {
            (Icon::Pin, style.secondary_text)
        };
        icons::paint(ui.painter(), icon_rect, p_icon, p_col);
        if p_resp
            .on_hover_text(if req.is_pinned {
                "Unpin Request"
            } else {
                "Pin Request"
            })
            .clicked()
        {
            pin_clicked = true;
        }
    }

    let left_x = row_rect.left() + 6.0;
    let method_col = if is_drag_source {
        palette.text_muted
    } else {
        palette.method_color(&req.method)
    };
    ui.painter().text(
        pos2(left_x, row_rect.center().y),
        egui::Align2::LEFT_CENTER,
        req.method.short_label(),
        egui::FontId::new(10.0, egui::FontFamily::Monospace),
        method_col,
    );

    let title_left = left_x + 38.0;
    let title_right = (right_cursor - 2.0).max(title_left + 12.0);
    paint_clipped_text(
        ui,
        Rect::from_min_max(
            pos2(title_left, row_rect.top()),
            pos2(title_right, row_rect.bottom()),
        ),
        &req.name,
        egui::FontId::new(12.0, egui::FontFamily::Proportional),
        style.text,
    );

    if fav_clicked {
        actions.toggle_fav = Some(req.id.clone());
    } else if pin_clicked {
        actions.toggle_pin = Some(req.id.clone());
    } else if row_resp.clicked() && active_drag.is_none() {
        actions.open_req = Some(req.clone());
    }

    if allow_drag && row_resp.drag_started() && active_drag.is_none() {
        if let Some(col_id) = req.collection_id.clone() {
            if let Some(pos) = ui.input(|i| i.pointer.press_origin().or(pointer_pos)) {
                actions.drag_start = Some(SidebarDragState {
                    item: MoveItem::Request {
                        request_id: req.id.clone(),
                        source_collection_id: col_id,
                    },
                    label: req.name.clone(),
                    item_count: None,
                    method: Some(req.method.clone()),
                    start_pos: pos,
                    active: false,
                    hover_expand: None,
                });
            }
        }
    }

    row_resp
        .on_hover_text(format!("{} {}", req.method, req.url))
        .context_menu(|ui| {
            if ui.button("Open").clicked() {
                actions.open_req = Some(req.clone());
                ui.close_menu();
            }
            ui.separator();
            if ui
                .button(if req.is_favorite {
                    "Remove from Favorites"
                } else {
                    "Add to Favorites"
                })
                .clicked()
            {
                actions.toggle_fav = Some(req.id.clone());
                ui.close_menu();
            }
            if ui
                .button(if req.is_pinned {
                    "Unpin Request"
                } else {
                    "Pin Request"
                })
                .clicked()
            {
                actions.toggle_pin = Some(req.id.clone());
                ui.close_menu();
            }
            ui.separator();
            if ui.button("Move to...").clicked() {
                actions.move_req = Some(req.clone());
                ui.close_menu();
            }
            if ui.button("Duplicate").clicked() {
                actions.dup_req = Some(req.clone());
                ui.close_menu();
            }
            if ui.button("Rename").clicked() {
                actions.rename = Some(RenameTarget::Request {
                    id: req.id.clone(),
                    name: req.name.clone(),
                });
                ui.close_menu();
            }
            ui.separator();
            if ui
                .button(RichText::new("Delete").color(palette.danger))
                .clicked()
            {
                actions.delete = Some(ConfirmDeleteTarget::Request {
                    id: req.id.clone(),
                    name: req.name.clone(),
                });
                ui.close_menu();
            }
        });
}

fn paint_clipped_text(ui: &Ui, rect: Rect, text: &str, font: egui::FontId, color: Color32) {
    let painter = ui.painter().with_clip_rect(rect);
    let galley = ui.fonts(|f| f.layout_no_wrap(text.to_string(), font.clone(), color));
    let mut display = text.to_string();
    if galley.size().x > rect.width() && rect.width() > 14.0 {
        let mut chars: Vec<char> = text.chars().collect();
        while !chars.is_empty() {
            chars.pop();
            let candidate: String = chars.iter().collect::<String>() + "…";
            let w = ui
                .fonts(|f| f.layout_no_wrap(candidate.clone(), font.clone(), color))
                .size()
                .x;
            if w <= rect.width() {
                display = candidate;
                break;
            }
        }
    }
    painter.text(
        pos2(rect.left(), rect.center().y),
        egui::Align2::LEFT_CENTER,
        display,
        font,
        color,
    );
}

fn paint_row_background(
    ui: &Ui,
    slot: egui::layers::ShapeIdx,
    rect: Rect,
    palette: ThemePalette,
    state: RowVisualState,
) {
    let style = palette.row_style(state);
    if style.fill == Color32::TRANSPARENT && style.stroke == Stroke::NONE {
        return;
    }
    let rect_shape = egui::epaint::RectShape::new(
        rect,
        CornerRadius::same(5),
        style.fill,
        style.stroke,
        egui::StrokeKind::Inside,
    );
    ui.painter().set(slot, Shape::Rect(rect_shape));
}

fn paint_insertion_line(ui: &Ui, left: f32, right: f32, y: f32, color: Color32) {
    ui.painter().line_segment(
        [pos2(left + 4.0, y), pos2(right - 4.0, y)],
        Stroke::new(2.0_f32, color),
    );
    ui.painter().circle_filled(pos2(left + 4.0, y), 3.0, color);
}

fn request_matches_filter(req: &ApiRequest, filter: &str) -> bool {
    req.name.to_ascii_lowercase().contains(filter)
        || req.url.to_ascii_lowercase().contains(filter)
        || req.method.as_str().to_ascii_lowercase().contains(filter)
}

fn render_environments_list(ui: &mut Ui, app: &mut AppController, palette: ThemePalette) {
    let filter = app.sidebar_search.trim().to_ascii_lowercase();
    let active_env_id = app.active_environment_id.clone();
    let mut set_active: Option<Option<String>> = None;
    let mut open_env_editor: Option<(Option<String>, bool)> = None;

    let g_resp = ui
        .add_sized(
            vec2(ui.available_width(), 30.0),
            egui::Button::new(
                RichText::new(format!("Global Variables ({})", app.global_variables.len()))
                    .size(12.0)
                    .color(palette.text_primary),
            )
            .fill(palette.bg_surface)
            .stroke(Stroke::new(1.0_f32, palette.border_subtle)),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if g_resp.clicked() {
        open_env_editor = Some((None, true));
    }

    ui.add_space(6.0);
    let envs = app.environments.clone();
    egui::ScrollArea::vertical()
        .id_salt("env_sidebar_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if envs.is_empty() {
                ui.add_space(18.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new("No environments yet")
                            .size(12.5)
                            .color(palette.text_secondary),
                    );
                    ui.add_space(6.0);
                    if ui
                        .button("Create Environment")
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        open_env_editor = Some((None, false));
                    }
                });
            }
            for env in &envs {
                if !filter.is_empty() && !env.name.to_ascii_lowercase().contains(&filter) {
                    continue;
                }
                let is_active = active_env_id.as_deref() == Some(env.id.as_str());
                let bg_slot = ui.painter().add(Shape::Noop);
                let frame = ui.horizontal(|ui| {
                    ui.set_min_height(26.0);
                    ui.set_width(ui.available_width());
                    ui.add_space(4.0);
                    let dot_col = if is_active {
                        palette.success
                    } else {
                        palette.text_muted
                    };
                    let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), egui::Sense::hover());
                    ui.painter().circle_filled(r.center(), 3.5, dot_col);
                    let name_btn = ui
                        .add(
                            egui::Label::new(RichText::new(&env.name).size(12.5).color(
                                if is_active {
                                    palette.row_style(RowVisualState::Selected).text
                                } else {
                                    palette.text_primary
                                },
                            ))
                            .selectable(false)
                            .truncate()
                            .sense(egui::Sense::click()),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if name_btn.clicked() {
                        set_active = Some(if is_active {
                            None
                        } else {
                            Some(env.id.clone())
                        });
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(4.0);
                        if ui
                            .small_button(RichText::new("Edit").size(11.0))
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            open_env_editor = Some((Some(env.id.clone()), false));
                        }
                        ui.label(
                            RichText::new(env.variables.len().to_string())
                                .size(10.5)
                                .monospace()
                                .color(palette.text_muted),
                        );
                    });
                });
                let rect = frame.response.rect.expand2(vec2(2.0, 1.0));
                let st = if is_active && frame.response.hovered() {
                    RowVisualState::SelectedHovered
                } else if is_active {
                    RowVisualState::Selected
                } else if frame.response.hovered() {
                    RowVisualState::Hovered
                } else {
                    RowVisualState::Normal
                };
                paint_row_background(ui, bg_slot, rect, palette, st);
            }
        });

    if let Some(new_active) = set_active {
        app.active_environment_id = new_active;
        app.persist_settings();
        app.toast("Environment updated", ToastKind::Info);
    }
    if let Some((env_id, globals)) = open_env_editor {
        app.env_modal.open = true;
        app.env_modal.editing_globals = globals;
        app.env_modal.selected_env_id = env_id;
    }
}

fn render_history_list(ui: &mut Ui, app: &mut AppController, palette: ThemePalette) {
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("hist_method_filter")
            .width(74.0)
            .selected_text(&app.history_method_filter)
            .show_ui(ui, |ui| {
                for m in ["ALL", "GET", "POST", "PUT", "PATCH", "DELETE"] {
                    ui.selectable_value(&mut app.history_method_filter, m.to_string(), m);
                }
            });
        egui::ComboBox::from_id_salt("hist_status_filter")
            .width(76.0)
            .selected_text(&app.history_status_filter)
            .show_ui(ui, |ui| {
                for s in ["ALL", "2xx", "3xx", "4xx", "5xx"] {
                    ui.selectable_value(&mut app.history_status_filter, s.to_string(), s);
                }
            });
    });

    ui.add_space(4.0);
    let filter = app.sidebar_search.trim().to_ascii_lowercase();
    let method_f = app.history_method_filter.clone();
    let status_f = app.history_status_filter.clone();
    let history = app.history.clone();

    let mut reopen_entry = None;
    let mut delete_id = None;

    egui::ScrollArea::vertical()
        .id_salt("history_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let mut shown = 0usize;
            for entry in &history {
                if method_f != "ALL" && entry.method.as_str() != method_f {
                    continue;
                }
                if status_f != "ALL" {
                    let code = entry.status_code.unwrap_or(0);
                    let ok = match status_f.as_str() {
                        "2xx" => (200..300).contains(&code),
                        "3xx" => (300..400).contains(&code),
                        "4xx" => (400..500).contains(&code),
                        "5xx" => code >= 500,
                        _ => true,
                    };
                    if !ok {
                        continue;
                    }
                }
                if !filter.is_empty()
                    && !entry.url.to_ascii_lowercase().contains(&filter)
                    && !entry.name.to_ascii_lowercase().contains(&filter)
                    && !entry.method.as_str().to_ascii_lowercase().contains(&filter)
                {
                    continue;
                }
                shown += 1;

                let bg_slot = ui.painter().add(Shape::Noop);
                let frame = egui::Frame::NONE
                    .inner_margin(egui::Margin::symmetric(6, 5))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.add_sized(
                                vec2(34.0, 14.0),
                                egui::Label::new(
                                    RichText::new(entry.method.short_label())
                                        .size(10.0)
                                        .monospace()
                                        .strong()
                                        .color(palette.method_color(&entry.method)),
                                )
                                .selectable(false),
                            );
                            if let Some(code) = entry.status_code {
                                let (sc, _) = palette.status_colors(code);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(code.to_string())
                                            .size(10.5)
                                            .monospace()
                                            .color(sc),
                                    )
                                    .selectable(false),
                                );
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("{} ms", entry.duration_ms))
                                            .size(10.0)
                                            .monospace()
                                            .color(palette.text_muted),
                                    )
                                    .selectable(false),
                                );
                            });
                        });
                        ui.add(
                            egui::Label::new(
                                RichText::new(if entry.url.is_empty() {
                                    entry.name.as_str()
                                } else {
                                    entry.url.as_str()
                                })
                                .size(11.5)
                                .monospace()
                                .color(palette.text_secondary),
                            )
                            .selectable(false)
                            .truncate(),
                        );
                    });

                let interact = ui
                    .interact(
                        frame.response.rect,
                        ui.id().with(&entry.id),
                        egui::Sense::click(),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if interact.hovered() {
                    paint_row_background(
                        ui,
                        bg_slot,
                        frame.response.rect,
                        palette,
                        RowVisualState::Hovered,
                    );
                }
                if interact.clicked() {
                    reopen_entry = Some(entry.clone());
                }
                interact.context_menu(|ui| {
                    if ui.button("Reopen in Tab").clicked() {
                        reopen_entry = Some(entry.clone());
                        ui.close_menu();
                    }
                    if ui
                        .button(RichText::new("Delete").color(palette.danger))
                        .clicked()
                    {
                        delete_id = Some(entry.id.clone());
                        ui.close_menu();
                    }
                });
            }

            if shown == 0 {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| {
                    icons::inline(ui, Icon::Clock, 24.0, palette.text_muted);
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(if history.is_empty() {
                            "No history yet"
                        } else {
                            "No matching history"
                        })
                        .size(12.0)
                        .color(palette.text_secondary),
                    );
                    if history.is_empty() {
                        ui.label(
                            RichText::new("Send a request to populate history.")
                                .size(11.0)
                                .color(palette.text_muted),
                        );
                    }
                });
            }
        });

    if let Some(entry) = reopen_entry {
        let mut req = entry
            .restore_request()
            .unwrap_or_else(|| ApiRequest::new(entry.name, entry.method, entry.url));
        req.id = uuid::Uuid::new_v4().to_string();
        req.collection_id = None;
        app.open_request_in_tab(req);
    }
    if let Some(id) = delete_id {
        if app.db.repo().delete_history_entry(&id).is_ok() {
            app.history.retain(|h| h.id != id);
        }
    }
}

/// Draw a small non-selectable HTTP method badge for tab strips, drag previews, or quick-open.
pub fn method_text(ui: &mut Ui, method: &HttpMethod, palette: ThemePalette) {
    ui.add(
        egui::Label::new(
            RichText::new(method.short_label())
                .size(10.0)
                .monospace()
                .strong()
                .color(palette.method_color(method)),
        )
        .selectable(false),
    );
}
