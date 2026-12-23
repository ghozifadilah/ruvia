use egui::{vec2, Align, Color32, CornerRadius, Layout, RichText, Stroke, Ui};

use crate::app::state::{
    ConfirmDeleteTarget, PaletteMode, SettingsTab, SnippetLang, ToastKind, UpdateStatus,
};
use crate::app::AppController;
use crate::config::{APP_NAME, APP_REPOSITORY_URL, APP_TAGLINE, APP_VERSION, WHATS_NEW_HIGHLIGHTS};
use crate::core::collection::{DropTarget, MoveItem};
use crate::core::environment::{Environment, Variable};
use crate::core::import_export::curl::{
    generate_curl, generate_js_fetch, generate_python_requests, generate_rust_reqwest,
};
use crate::network::updater::UpdateCheckResult;
use crate::settings::{SplitOrientation, ThemeMode};
use crate::ui::branding;
use crate::ui::icons::{self, Icon};
use crate::ui::theme::ThemePalette;

// -----------------------------------------------------------------------------
// Environment & Globals Manager Modal
// -----------------------------------------------------------------------------

pub fn render_environment_modal(
    ctx: &egui::Context,
    app: &mut AppController,
    palette: ThemePalette,
) {
    if !app.env_modal.open {
        return;
    }
    let mut open = app.env_modal.open;
    let mut save_env_idx: Option<usize> = None;
    let mut save_globals = false;
    let mut create_env_name: Option<String> = None;
    let mut delete_env_target: Option<ConfirmDeleteTarget> = None;

    egui::Window::new("Environments & Variables")
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_size(vec2(720.0, 460.0))
        .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.label(
                RichText::new("Precedence: Request → Collection → Active Environment → Global. Secret values are encrypted with AES-256-GCM at rest.")
                    .size(11.5)
                    .color(palette.text_secondary),
            );
            ui.add_space(8.0);

            ui.horizontal(|ui| {
                // Left list
                ui.vertical(|ui| {
                    ui.set_width(190.0);
                    if ui
                        .selectable_label(app.env_modal.editing_globals, "Global Variables")
                        .clicked()
                    {
                        app.env_modal.editing_globals = true;
                    }
                    ui.separator();
                    for env in &app.environments {
                        let sel = !app.env_modal.editing_globals
                            && app.env_modal.selected_env_id.as_deref() == Some(env.id.as_str());
                        if ui.selectable_label(sel, &env.name).clicked() {
                            app.env_modal.editing_globals = false;
                            app.env_modal.selected_env_id = Some(env.id.clone());
                        }
                    }
                    ui.add_space(8.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut app.env_modal.new_env_name)
                            .hint_text("New environment name")
                            .desired_width(180.0),
                    );
                    if ui.button("+ Create").clicked() && !app.env_modal.new_env_name.trim().is_empty() {
                        create_env_name = Some(std::mem::take(&mut app.env_modal.new_env_name));
                    }
                });

                ui.separator();

                // Right variable table
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut app.env_modal.reveal_secrets, "Reveal secrets");
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if app.env_modal.editing_globals {
                                if ui
                                    .add(
                                        egui::Button::new(RichText::new("Save Globals").color(palette.accent_fg))
                                            .fill(palette.accent)
                                            .stroke(Stroke::NONE),
                                    )
                                    .clicked()
                                {
                                    save_globals = true;
                                }
                            } else if let Some(idx) = app
                                .env_modal
                                .selected_env_id
                                .as_deref()
                                .and_then(|id| app.environments.iter().position(|e| e.id == id))
                            {
                                if ui
                                    .add(
                                        egui::Button::new(RichText::new("Save Environment").color(palette.accent_fg))
                                            .fill(palette.accent)
                                            .stroke(Stroke::NONE),
                                    )
                                    .clicked()
                                {
                                    save_env_idx = Some(idx);
                                }
                                if ui
                                    .button(RichText::new("Delete").color(palette.danger))
                                    .clicked()
                                {
                                    let env = &app.environments[idx];
                                    delete_env_target = Some(ConfirmDeleteTarget::Environment {
                                        id: env.id.clone(),
                                        name: env.name.clone(),
                                    });
                                }
                            }
                        });
                    });
                    ui.separator();

                    let reveal = app.env_modal.reveal_secrets;
                    if app.env_modal.editing_globals {
                        render_variable_editor(ui, &mut app.global_variables, reveal, "glob", palette);
                    } else if let Some(idx) = app
                        .env_modal
                        .selected_env_id
                        .as_deref()
                        .and_then(|id| app.environments.iter().position(|e| e.id == id))
                    {
                        render_variable_editor(
                            ui,
                            &mut app.environments[idx].variables,
                            reveal,
                            "env",
                            palette,
                        );
                    } else {
                        ui.label(
                            RichText::new("Select an environment or create one on the left.")
                                .color(palette.text_secondary),
                        );
                    }
                });
            });
        });

    app.env_modal.open = open;

    if let Some(name) = create_env_name {
        let env = Environment::new(&app.active_workspace_id, name.trim());
        let id = env.id.clone();
        if app.db.repo().upsert_environment(&env).is_ok() {
            app.reload_workspace_data();
            app.env_modal.selected_env_id = Some(id);
            app.env_modal.editing_globals = false;
            app.toast("Environment created", ToastKind::Success);
        }
    }
    if let Some(idx) = save_env_idx {
        if let Some(env) = app.environments.get(idx).cloned() {
            match app.db.repo().upsert_environment(&env) {
                Ok(()) => app.toast(
                    format!("Saved environment '{}'", env.name),
                    ToastKind::Success,
                ),
                Err(e) => app.toast(e.user_message(), ToastKind::Error),
            }
        }
    }
    if save_globals {
        match app
            .db
            .repo()
            .replace_global_variables(&app.global_variables)
        {
            Ok(()) => app.toast("Saved global variables", ToastKind::Success),
            Err(e) => app.toast(e.user_message(), ToastKind::Error),
        }
    }
    if let Some(target) = delete_env_target {
        app.confirm_delete = Some(target);
    }
}

fn render_variable_editor(
    ui: &mut Ui,
    vars: &mut Vec<Variable>,
    reveal: bool,
    prefix: &str,
    palette: ThemePalette,
) {
    let mut remove_idx = None;
    egui::ScrollArea::vertical()
        .id_salt(("var_editor_scroll", prefix))
        .max_height(300.0)
        .show(ui, |ui| {
            for (idx, var) in vars.iter_mut().enumerate() {
                ui.push_id((prefix, idx), |ui| {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut var.enabled, "");
                        ui.add(
                            egui::TextEdit::singleline(&mut var.key)
                                .font(egui::TextStyle::Monospace)
                                .hint_text("key")
                                .desired_width(120.0),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut var.current_value)
                                .password(var.is_secret && !reveal)
                                .font(egui::TextStyle::Monospace)
                                .hint_text("value")
                                .desired_width(180.0),
                        );
                        ui.checkbox(&mut var.is_secret, "Secret");
                        if icons::button(
                            ui,
                            Icon::Trash,
                            20.0,
                            palette.text_muted,
                            palette.danger_soft,
                            "Remove",
                        )
                        .clicked()
                        {
                            remove_idx = Some(idx);
                        }
                    });
                });
            }
        });
    if let Some(idx) = remove_idx {
        vars.remove(idx);
    }
    ui.add_space(6.0);
    if ui.button("+ Add Variable").clicked() {
        vars.push(Variable::new("", ""));
    }
}

// -----------------------------------------------------------------------------
// Settings Modal
// -----------------------------------------------------------------------------

pub fn render_settings_modal(ctx: &egui::Context, app: &mut AppController, palette: ThemePalette) {
    if !app.settings_modal.open {
        return;
    }
    let mut open = app.settings_modal.open;
    let mut dirty = false;

    egui::Window::new("Settings")
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_size(vec2(680.0, 520.0))
        .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (t, label) in [
                    (SettingsTab::General, "Appearance"),
                    (SettingsTab::Network, "Network & Proxy"),
                    (SettingsTab::History, "History"),
                    (SettingsTab::Integrations, "Integrations"),
                    (SettingsTab::Shortcuts, "Shortcuts"),
                    (SettingsTab::Privacy, "Privacy & Data"),
                    (SettingsTab::About, "About"),
                ] {
                    if ui
                        .selectable_value(&mut app.settings_modal.active_tab, t, label)
                        .clicked()
                        && t == SettingsTab::Integrations
                    {
                        app.refresh_mcp_activity_log();
                    }
                }
            });
            ui.separator();
            ui.add_space(8.0);

            match app.settings_modal.active_tab {
                SettingsTab::General => {
                    ui.label(RichText::new("Theme").strong());
                    ui.horizontal(|ui| {
                        for mode in [ThemeMode::Dark, ThemeMode::Light, ThemeMode::System] {
                            if ui
                                .selectable_value(&mut app.settings.theme, mode, mode.label())
                                .changed()
                            {
                                dirty = true;
                            }
                        }
                    });
                    ui.add_space(12.0);
                    ui.label(RichText::new("Editor / Response Layout").strong());
                    ui.horizontal(|ui| {
                        for orient in [SplitOrientation::Horizontal, SplitOrientation::Vertical] {
                            if ui
                                .selectable_value(
                                    &mut app.settings.split_orientation,
                                    orient,
                                    orient.label(),
                                )
                                .changed()
                            {
                                dirty = true;
                            }
                        }
                    });
                }
                SettingsTab::Network => {
                    ui.horizontal(|ui| {
                        ui.label("Default timeout (ms):");
                        dirty |= ui
                            .add(
                                egui::DragValue::new(&mut app.settings.default_timeout_ms)
                                    .range(500..=300_000)
                                    .speed(250),
                            )
                            .changed();
                    });
                    dirty |= ui
                        .checkbox(&mut app.settings.follow_redirects, "Follow redirects by default")
                        .changed();
                    ui.horizontal(|ui| {
                        ui.label("Max redirects:");
                        dirty |= ui
                            .add(egui::DragValue::new(&mut app.settings.max_redirects).range(0..=50))
                            .changed();
                    });
                    dirty |= ui
                        .checkbox(
                            &mut app.settings.verify_tls,
                            "Verify TLS certificates (recommended)",
                        )
                        .changed();
                    ui.add_space(10.0);
                    ui.label(RichText::new("HTTP/HTTPS/SOCKS Proxy").strong());
                    dirty |= ui
                        .checkbox(&mut app.settings.proxy.enabled, "Enable custom proxy")
                        .changed();
                    ui.horizontal(|ui| {
                        ui.label("Proxy URL:");
                        dirty |= ui
                            .add(
                                egui::TextEdit::singleline(&mut app.settings.proxy.url)
                                    .font(egui::TextStyle::Monospace)
                                    .hint_text("http://127.0.0.1:8080")
                                    .desired_width(280.0),
                            )
                            .changed();
                    });
                    ui.horizontal(|ui| {
                        ui.label("Bypass hosts:");
                        dirty |= ui
                            .add(
                                egui::TextEdit::singleline(&mut app.settings.proxy.bypass)
                                    .font(egui::TextStyle::Monospace)
                                    .hint_text("localhost,127.0.0.1")
                                    .desired_width(280.0),
                            )
                            .changed();
                    });
                }
                SettingsTab::History => {
                    dirty |= ui
                        .checkbox(&mut app.settings.record_history, "Record executed requests")
                        .changed();
                    dirty |= ui
                        .checkbox(
                            &mut app.settings.persist_sensitive_history,
                            "Persist Authorization headers & secrets in history (not recommended)",
                        )
                        .changed();
                    ui.horizontal(|ui| {
                        ui.label("Retention (days):");
                        dirty |= ui
                            .add(
                                egui::DragValue::new(&mut app.settings.history_retention_days)
                                    .range(1..=3650),
                            )
                            .changed();
                    });
                }
                SettingsTab::Integrations => {
                    dirty |= crate::ui::screens::mcp_settings::render_integrations_tab(
                        ui, ctx, app, palette,
                    );
                }
                SettingsTab::Shortcuts => {
                    egui::Grid::new("shortcuts_grid")
                        .num_columns(2)
                        .striped(true)
                        .spacing([24.0, 6.0])
                        .show(ui, |ui| {
                            for (k, desc) in [
                                ("Ctrl + Enter", "Send active request"),
                                ("Ctrl + S", "Save active request"),
                                ("Ctrl + N", "New request tab"),
                                ("Ctrl + Shift + N", "New collection"),
                                ("Ctrl + K", "Command palette"),
                                ("Ctrl + P", "Quick open request"),
                                ("Ctrl + F", "Focus response search"),
                                ("Ctrl + W", "Close active tab"),
                                ("Ctrl + Shift + W", "Close all unpinned tabs"),
                                ("Ctrl + Tab", "Next open tab"),
                                ("Ctrl + Shift + Tab", "Previous open tab"),
                                ("Ctrl + Z", "Undo last move / reorder"),
                                ("Ctrl + ,", "Open settings"),
                            ] {
                                ui.label(RichText::new(k).monospace().strong().color(palette.accent));
                                ui.label(desc);
                                ui.end_row();
                            }
                        });
                }
                SettingsTab::Privacy => {
                    ui.label(
                        RichText::new("Local-First Storage")
                            .strong()
                            .color(palette.text_primary),
                    );
                    ui.label(
                        RichText::new(
                            "No telemetry, analytics, or cloud sync. All collections, environments, and history stay on your machine.",
                        )
                        .color(palette.text_secondary),
                    );
                    ui.add_space(8.0);
                    let dir = app
                        .db
                        .data_dir()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "In-memory".to_string());
                    ui.label(RichText::new("Data Directory:").size(12.0).color(palette.text_muted));
                    ui.label(RichText::new(dir).monospace().size(12.0));
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(
                            "Secret values in environments, globals, and collection variables are encrypted using AES-256-GCM with a local 32-byte key (master.key). Back up both files together to retain access to secrets.",
                        )
                        .size(11.5)
                        .color(palette.text_secondary),
                    );
                }
                SettingsTab::About => {
                    render_about_contents(ui, ctx, app, palette);
                }
            }
        });

    app.settings_modal.open = open;
    if dirty {
        app.persist_settings();
    }
}

// -----------------------------------------------------------------------------
// Command Palette & Quick Open (Ctrl+K / Ctrl+P)
// -----------------------------------------------------------------------------

pub fn render_command_palette(ctx: &egui::Context, app: &mut AppController, palette: ThemePalette) {
    if !app.palette.open {
        return;
    }
    let mut close = false;
    let mut run_cmd: Option<String> = None;
    let mut open_req = None;
    let mut reveal_col: Option<String> = None;
    let mut reveal_fld: Option<(String, String)> = None;

    enum QuickItem {
        Request {
            req: Box<crate::core::request::ApiRequest>,
            context: String,
        },
        Collection {
            id: String,
            name: String,
            req_count: usize,
        },
        Folder {
            col_id: String,
            folder_id: String,
            name: String,
            context: String,
        },
    }

    let q = app.palette.query.trim().to_ascii_lowercase();
    let mode = app.palette.mode;
    let commands: Vec<(&str, &str, &str)> = vec![
        ("new_req", "New Request", "Ctrl+N"),
        ("new_col", "New Collection", "Ctrl+Shift+N"),
        ("new_folder", "New Folder", ""),
        ("open_flows", "Open Flows Workspace", ""),
        ("new_flow", "New Request Flow", ""),
        ("run_flow", "Run Active Flow", "Ctrl+Enter"),
        ("save_flow", "Save Active Flow", "Ctrl+S"),
        ("validate_flow", "Validate Active Flow Graph", ""),
        ("send_req", "Send Request", "Ctrl+Enter"),
        ("save_req", "Save Request", "Ctrl+S"),
        ("close_tab", "Close Active Tab", "Ctrl+W"),
        ("close_others", "Close Other Tabs", ""),
        ("close_right", "Close Tabs to the Right", ""),
        ("close_unmodified", "Close Unmodified Tabs", ""),
        ("close_all", "Close All Tabs", "Ctrl+Shift+W"),
        ("pin_tab", "Pin / Unpin Active Tab", ""),
        ("switch_env", "Switch Environment / Globals", ""),
        ("search_cols", "Search Collections & Requests", "Ctrl+P"),
        ("expand_all", "Expand All Collections & Folders", ""),
        ("collapse_all", "Collapse All Collections & Folders", ""),
        ("undo_move", "Undo Last Move / Reorder", "Ctrl+Z"),
        ("move_active", "Move Active Request to...", ""),
        ("import", "Import File / .har Archive...", ""),
        ("export", "Export Workspace / Collection...", ""),
        ("toggle_theme", "Toggle Light / Dark Theme", ""),
        ("toggle_split", "Toggle Layout (Side-by-side / Stacked)", ""),
        ("settings", "Open Settings", "Ctrl+,"),
        ("mcp_settings", "MCP Integration Settings", ""),
        ("check_updates", "Check for Updates", ""),
        ("whats_new", "What's New", ""),
        ("about", "About Ruvia", ""),
        ("code", "Generate Code Snippet (cURL/Rust/JS/Python)", ""),
    ];
    let filtered_cmds: Vec<(&str, &str, &str)> = commands
        .into_iter()
        .filter(|(_, label, _)| q.is_empty() || label.to_ascii_lowercase().contains(&q))
        .collect();

    let mut quick_items: Vec<QuickItem> = Vec::new();
    if mode == PaletteMode::QuickOpen {
        for tree in &app.collections {
            let col_name = &tree.collection.name;
            if !q.is_empty() && col_name.to_ascii_lowercase().contains(&q)
                || (q.is_empty() && quick_items.len() < 8)
            {
                quick_items.push(QuickItem::Collection {
                    id: tree.collection.id.clone(),
                    name: col_name.clone(),
                    req_count: tree.requests.len(),
                });
            }
            for f in &tree.folders {
                if (!q.is_empty() && f.name.to_ascii_lowercase().contains(&q))
                    && quick_items.len() < 50
                {
                    quick_items.push(QuickItem::Folder {
                        col_id: tree.collection.id.clone(),
                        folder_id: f.id.clone(),
                        name: f.name.clone(),
                        context: col_name.clone(),
                    });
                }
            }
            for req in &tree.requests {
                if quick_items.len() >= 50 {
                    break;
                }
                if !q.is_empty()
                    && !req.name.to_ascii_lowercase().contains(&q)
                    && !req.url.to_ascii_lowercase().contains(&q)
                    && !req.method.as_str().to_ascii_lowercase().contains(&q)
                {
                    continue;
                }
                let fld_name = req
                    .folder_id
                    .as_deref()
                    .and_then(|fid| tree.folders.iter().find(|f| f.id == fid))
                    .map(|f| format!("{col_name} / {}", f.name))
                    .unwrap_or_else(|| col_name.clone());
                quick_items.push(QuickItem::Request {
                    req: Box::new(req.clone()),
                    context: fld_name,
                });
            }
        }
    }

    let item_count = match mode {
        PaletteMode::Commands => filtered_cmds.len(),
        PaletteMode::QuickOpen => quick_items.len(),
    };
    if item_count > 0 && app.palette.selected_index >= item_count {
        app.palette.selected_index = item_count - 1;
    }

    egui::Window::new(match mode {
        PaletteMode::Commands => "Command Palette",
        PaletteMode::QuickOpen => "Quick Open",
    })
    .collapsible(false)
    .resizable(false)
    .title_bar(false)
    .fixed_size(vec2(560.0, 380.0))
    .anchor(egui::Align2::CENTER_TOP, vec2(0.0, 76.0))
    .frame(
        egui::Frame::window(ctx.style().as_ref())
            .fill(palette.bg_surface)
            .stroke(Stroke::new(1.0_f32, palette.border_strong))
            .corner_radius(CornerRadius::same(10)),
    )
    .show(ctx, |ui| {
        ui.horizontal(|ui| {
            let edit = egui::TextEdit::singleline(&mut app.palette.query)
                .hint_text(match mode {
                    PaletteMode::Commands => "Type a command...",
                    PaletteMode::QuickOpen => "Search requests, collections & folders...",
                })
                .desired_width(ui.available_width() - 48.0);
            let resp = ui.add(edit);
            if app.palette.just_opened {
                resp.request_focus();
                app.palette.just_opened = false;
            }
            if resp.changed() {
                app.palette.selected_index = 0;
            }
            if !app.palette.query.is_empty()
                && ui
                    .small_button("Clear")
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
            {
                app.palette.query.clear();
                app.palette.selected_index = 0;
            }
        });

        let mut enter_pressed = false;
        ctx.input_mut(|i| {
            if i.key_pressed(egui::Key::Escape) {
                close = true;
            }
            if item_count > 0 && i.key_pressed(egui::Key::ArrowDown) {
                app.palette.selected_index = (app.palette.selected_index + 1) % item_count;
            }
            if item_count > 0 && i.key_pressed(egui::Key::ArrowUp) {
                app.palette.selected_index =
                    (app.palette.selected_index + item_count - 1) % item_count;
            }
            if item_count > 0 && i.key_pressed(egui::Key::Enter) {
                enter_pressed = true;
            }
        });

        if enter_pressed {
            match mode {
                PaletteMode::Commands => {
                    if let Some((id, _, _)) = filtered_cmds.get(app.palette.selected_index) {
                        run_cmd = Some((*id).to_string());
                        close = true;
                    }
                }
                PaletteMode::QuickOpen => {
                    if let Some(item) = quick_items.get(app.palette.selected_index) {
                        match item {
                            QuickItem::Request { req, .. } => open_req = Some((**req).clone()),
                            QuickItem::Collection { id, .. } => reveal_col = Some(id.clone()),
                            QuickItem::Folder {
                                col_id, folder_id, ..
                            } => reveal_fld = Some((col_id.clone(), folder_id.clone())),
                        }
                        close = true;
                    }
                }
            }
        }

        ui.separator();

        egui::ScrollArea::vertical()
            .id_salt("palette_scroll")
            .max_height(290.0)
            .show(ui, |ui| match mode {
                PaletteMode::Commands => {
                    for (idx, (id, label, hint)) in filtered_cmds.iter().enumerate() {
                        let sel = idx == app.palette.selected_index;
                        let row = ui.horizontal(|ui| {
                            let r = ui
                                .selectable_label(sel, *label)
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(*hint)
                                        .size(11.0)
                                        .monospace()
                                        .color(palette.text_muted),
                                );
                            });
                            r
                        });
                        if row.inner.clicked() {
                            run_cmd = Some((*id).to_string());
                            close = true;
                        }
                    }
                    if filtered_cmds.is_empty() {
                        ui.label(
                            RichText::new("No matching commands.").color(palette.text_secondary),
                        );
                    }
                }
                PaletteMode::QuickOpen => {
                    for (idx, item) in quick_items.iter().enumerate() {
                        let sel = idx == app.palette.selected_index;
                        match item {
                            QuickItem::Request { req, context } => {
                                let row = ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(req.method.short_label())
                                            .monospace()
                                            .size(10.5)
                                            .strong()
                                            .color(palette.method_color(&req.method)),
                                    );
                                    let r = ui
                                        .selectable_label(sel, &req.name)
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.label(
                                            RichText::new(context)
                                                .size(10.5)
                                                .color(palette.text_muted),
                                        );
                                    });
                                    r
                                });
                                if row.inner.clicked() {
                                    open_req = Some((**req).clone());
                                    close = true;
                                }
                            }
                            QuickItem::Collection {
                                id,
                                name,
                                req_count,
                            } => {
                                let row = ui.horizontal(|ui| {
                                    icons::inline(
                                        ui,
                                        Icon::Collection,
                                        12.0,
                                        palette.text_secondary,
                                    );
                                    let r = ui
                                        .selectable_label(sel, name)
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.label(
                                            RichText::new(format!("Collection ({req_count})"))
                                                .size(10.5)
                                                .color(palette.text_muted),
                                        );
                                    });
                                    r
                                });
                                if row.inner.clicked() {
                                    reveal_col = Some(id.clone());
                                    close = true;
                                }
                            }
                            QuickItem::Folder {
                                col_id,
                                folder_id,
                                name,
                                context,
                            } => {
                                let row = ui.horizontal(|ui| {
                                    icons::inline(ui, Icon::Folder, 12.0, palette.text_secondary);
                                    let r = ui
                                        .selectable_label(sel, name)
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.label(
                                            RichText::new(format!("Folder · {context}"))
                                                .size(10.5)
                                                .color(palette.text_muted),
                                        );
                                    });
                                    r
                                });
                                if row.inner.clicked() {
                                    reveal_fld = Some((col_id.clone(), folder_id.clone()));
                                    close = true;
                                }
                            }
                        }
                    }
                    if quick_items.is_empty() {
                        ui.label(
                            RichText::new("No matching requests, collections, or folders.")
                                .color(palette.text_secondary),
                        );
                    }
                }
            });

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("↑↓ navigate · Enter open · Esc close")
                    .size(10.5)
                    .color(palette.text_muted),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .small_button("Close")
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    close = true;
                }
            });
        });
    });

    if close {
        app.palette.open = false;
    }
    if let Some(req) = open_req {
        app.open_request_in_tab(req);
    }
    if let Some(cid) = reveal_col {
        app.sidebar_section = crate::app::state::SidebarSection::Collections;
        app.reveal_collection_id = Some(cid);
    }
    if let Some((cid, fid)) = reveal_fld {
        app.sidebar_section = crate::app::state::SidebarSection::Collections;
        app.reveal_collection_id = Some(cid);
        app.reveal_folder_id = Some(fid);
    }
    if let Some(cmd) = run_cmd {
        match cmd.as_str() {
            "new_req" => app.open_new_tab(),
            "new_col" => {
                app.create_dialog = Some(crate::app::state::CreateDialog::Collection {
                    name: String::new(),
                });
            }
            "new_folder" => {
                if let Some(col) = app.collections.first() {
                    app.create_dialog = Some(crate::app::state::CreateDialog::Folder {
                        collection_id: col.collection.id.clone(),
                        parent_folder_id: None,
                        name: String::new(),
                    });
                } else {
                    app.toast("Create a collection first.", ToastKind::Warning);
                }
            }
            "open_flows" => {
                app.sidebar_section = crate::app::state::SidebarSection::Flows;
            }
            "new_flow" => {
                app.sidebar_section = crate::app::state::SidebarSection::Flows;
                app.create_dialog = Some(crate::app::state::CreateDialog::Flow {
                    name: String::new(),
                });
            }
            "run_flow" => {
                app.sidebar_section = crate::app::state::SidebarSection::Flows;
                app.request_run_active_flow(None, ctx);
            }
            "save_flow" => {
                app.save_active_flow();
            }
            "validate_flow" => {
                app.sidebar_section = crate::app::state::SidebarSection::Flows;
                app.validate_active_flow();
            }
            "send_req" => app.send_active_request(ctx),
            "save_req" => app.save_active_request(),
            "import" => app.open_import_modal(),
            "export" => app.open_export_modal_for_workspace(),
            "toggle_theme" => app.toggle_theme(),
            "toggle_split" => {
                app.settings.split_orientation = match app.settings.split_orientation {
                    SplitOrientation::Horizontal => SplitOrientation::Vertical,
                    SplitOrientation::Vertical => SplitOrientation::Horizontal,
                };
                app.persist_settings();
            }
            "switch_env" => app.env_modal.open = true,
            "search_cols" => app.open_palette(PaletteMode::QuickOpen),
            "expand_all" => {
                app.sidebar_section = crate::app::state::SidebarSection::Collections;
                app.sidebar_expand_all_cmd = Some(true);
            }
            "collapse_all" => {
                app.sidebar_section = crate::app::state::SidebarSection::Collections;
                app.sidebar_expand_all_cmd = Some(false);
            }
            "undo_move" => {
                if !app.perform_undo() {
                    app.toast("Nothing to undo.", ToastKind::Info);
                }
            }
            "settings" => app.settings_modal.open = true,
            "mcp_settings" => {
                app.settings_modal.open = true;
                app.settings_modal.active_tab = SettingsTab::Integrations;
                app.refresh_mcp_activity_log();
            }
            "check_updates" => {
                app.about_modal_open = true;
                app.check_for_updates(ctx);
            }
            "whats_new" => {
                app.whats_new_modal_open = true;
            }
            "about" => app.about_modal_open = true,
            "code" => app.snippet_modal.open = true,
            "close_tab" => app.request_close_tab(app.active_tab_index),
            "close_others" => app.request_close_others(app.active_tab_index),
            "close_right" => app.request_close_to_right(app.active_tab_index),
            "close_unmodified" => app.request_close_unmodified(),
            "close_all" => app.request_close_all(),
            "pin_tab" => app.toggle_tab_pin(app.active_tab_index),
            "move_active" => {
                if let Some(req) = app.active_tab().map(|t| t.request.clone()) {
                    app.open_move_dialog_for_request(&req);
                }
            }
            _ => {}
        }
    }
}

// -----------------------------------------------------------------------------
// Collection Runner Modal
// -----------------------------------------------------------------------------

pub fn render_runner_modal(ctx: &egui::Context, app: &mut AppController, palette: ThemePalette) {
    if !app.runner_modal.open {
        return;
    }
    let mut open = app.runner_modal.open;
    let mut start_run = false;
    let mut cancel_run = false;
    let mut export_results: Option<String> = None;

    egui::Window::new(format!(
        "Collection Runner — {}",
        app.runner_modal.target_name
    ))
    .open(&mut open)
    .collapsible(false)
    .resizable(true)
    .default_size(vec2(620.0, 440.0))
    .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
    .show(ctx, |ui| {
        ui.horizontal(|ui| {
            ui.label(format!("{} request(s)", app.runner_modal.requests.len()));
            ui.add_space(12.0);
            ui.label("Delay (ms):");
            ui.add(egui::DragValue::new(&mut app.runner_modal.delay_ms).range(0..=5000));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if app.runner_modal.is_running {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Stop").color(palette.accent_fg))
                                .fill(palette.danger),
                        )
                        .clicked()
                    {
                        cancel_run = true;
                    }
                } else if ui
                    .add(
                        egui::Button::new(
                            RichText::new("Run All").color(palette.accent_fg).strong(),
                        )
                        .fill(palette.accent),
                    )
                    .clicked()
                {
                    start_run = true;
                }
            });
        });

        if let Some(ref summary) = app.runner_modal.summary {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{}/{} completed", summary.completed, summary.total))
                        .monospace(),
                );
                ui.label(
                    RichText::new(format!("{} passed", summary.passed_requests))
                        .color(palette.success),
                );
                ui.label(
                    RichText::new(format!("{} failed", summary.failed_requests))
                        .color(palette.danger),
                );
                if summary.skipped > 0 {
                    ui.label(
                        RichText::new(format!("{} skipped", summary.skipped))
                            .color(palette.warning),
                    );
                }
                if !app.runner_modal.is_running && !summary.items.is_empty() {
                    if let Ok(json) = serde_json::to_string_pretty(summary) {
                        if ui.small_button("Export JSON").clicked() {
                            export_results = Some(json);
                        }
                    }
                }
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt("runner_results_scroll")
                .max_height(280.0)
                .show(ui, |ui| {
                    for item in &summary.items {
                        let ok = item.passed();
                        let col = if ok { palette.success } else { palette.danger };
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(if ok { "PASS" } else { "FAIL" })
                                    .monospace()
                                    .strong()
                                    .size(11.0)
                                    .color(col),
                            );
                            ui.label(RichText::new(&item.method).monospace().size(11.0));
                            ui.label(&item.request_name);
                            if let Some(code) = item.status_code {
                                ui.label(RichText::new(code.to_string()).monospace().color(col));
                            }
                            ui.label(
                                RichText::new(format!("{} ms", item.duration_ms))
                                    .monospace()
                                    .size(11.0)
                                    .color(palette.text_muted),
                            );
                        });
                        if let Some(ref err) = item.error {
                            ui.label(RichText::new(err).size(11.0).color(palette.danger));
                        }
                    }
                });
        }
    });

    app.runner_modal.open = open;
    if start_run {
        app.start_collection_run(ctx);
    }
    if cancel_run {
        if let Some(tx) = app.runner_modal.cancel_tx.take() {
            let _ = tx.send(());
        }
    }
    if let Some(json) = export_results {
        if let Some(path) = rfd::FileDialog::new()
            .set_file_name("run_results.json")
            .save_file()
        {
            let _ = std::fs::write(path, json);
            app.toast("Saved runner results", ToastKind::Success);
        }
    }
}

// -----------------------------------------------------------------------------
// Code Snippet Modal
// -----------------------------------------------------------------------------

pub fn render_snippet_modal(ctx: &egui::Context, app: &mut AppController, palette: ThemePalette) {
    if !app.snippet_modal.open {
        return;
    }
    let Some(req) = app.active_tab().map(|t| t.request.clone()) else {
        return;
    };
    let mut open = app.snippet_modal.open;
    let mut copy_text: Option<String> = None;

    egui::Window::new("Generate Code Snippet")
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_size(vec2(580.0, 360.0))
        .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                for (lang, label) in [
                    (SnippetLang::Curl, "cURL"),
                    (SnippetLang::Rust, "Rust (reqwest)"),
                    (SnippetLang::JavaScript, "JavaScript (fetch)"),
                    (SnippetLang::Python, "Python (requests)"),
                ] {
                    ui.selectable_value(&mut app.snippet_modal.lang, lang, label);
                }
            });
            ui.separator();
            let mut code = match app.snippet_modal.lang {
                SnippetLang::Curl => generate_curl(&req),
                SnippetLang::Rust => generate_rust_reqwest(&req),
                SnippetLang::JavaScript => generate_js_fetch(&req),
                SnippetLang::Python => generate_python_requests(&req),
            };
            egui::ScrollArea::both().max_height(240.0).show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut code)
                        .font(egui::TextStyle::Monospace)
                        .frame(false)
                        .desired_width(f32::INFINITY),
                );
            });
            ui.add_space(6.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(RichText::new("Copy Snippet").color(palette.accent_fg))
                            .fill(palette.accent)
                            .stroke(Stroke::NONE),
                    )
                    .clicked()
                {
                    copy_text = Some(code);
                }
            });
        });

    app.snippet_modal.open = open;
    if let Some(text) = copy_text {
        ctx.copy_text(text);
        app.toast("Snippet copied", ToastKind::Success);
    }
}

// -----------------------------------------------------------------------------
// Confirm Delete / Rename / Create Dialogs
// -----------------------------------------------------------------------------

pub fn render_small_dialogs(ctx: &egui::Context, app: &mut AppController, palette: ThemePalette) {
    // Delete confirmation
    if let Some(target) = app.confirm_delete.clone() {
        let mut confirm = false;
        let mut cancel = false;
        let desc = match &target {
            ConfirmDeleteTarget::Collection { name, .. } => {
                format!("Delete collection '{name}' and all its requests?")
            }
            ConfirmDeleteTarget::Folder { name, .. } => {
                format!("Delete folder '{name}' and its contents?")
            }
            ConfirmDeleteTarget::Request { name, .. } => format!("Delete request '{name}'?"),
            ConfirmDeleteTarget::Environment { name, .. } => {
                format!("Delete environment '{name}'?")
            }
            ConfirmDeleteTarget::Flow { name, .. } => {
                format!("Delete flow '{name}' and its run history?")
            }
            ConfirmDeleteTarget::ClearHistory => {
                "Clear all request history for this workspace?".to_string()
            }
        };
        egui::Window::new("Confirm Delete")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.label(desc);
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Delete").color(palette.accent_fg))
                                .fill(palette.danger),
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
            app.confirm_delete = None;
            app.execute_delete(target);
        } else if cancel {
            app.confirm_delete = None;
        }
    }

    // Rename dialog
    if let Some(mut target) = app.rename_target.clone() {
        let mut save = false;
        let mut cancel = false;
        egui::Window::new("Rename")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                let name_ref = match &mut target {
                    crate::app::state::RenameTarget::Workspace { name, .. }
                    | crate::app::state::RenameTarget::Collection { name, .. }
                    | crate::app::state::RenameTarget::Folder { name, .. }
                    | crate::app::state::RenameTarget::Request { name, .. }
                    | crate::app::state::RenameTarget::Flow { name, .. } => name,
                };
                let resp = ui.add(egui::TextEdit::singleline(name_ref).desired_width(280.0));
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    save = true;
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        save = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            });
        if save {
            app.rename_target = None;
            app.execute_rename(target);
        } else if cancel {
            app.rename_target = None;
        } else {
            app.rename_target = Some(target);
        }
    }

    // Create / Save-As dialog
    if let Some(mut dialog) = app.create_dialog.clone() {
        let mut save = false;
        let mut cancel = false;
        let title = match dialog {
            crate::app::state::CreateDialog::Workspace { .. } => "New Workspace",
            crate::app::state::CreateDialog::Collection { .. } => "New Collection",
            crate::app::state::CreateDialog::Folder { .. } => "New Folder",
            crate::app::state::CreateDialog::Flow { .. } => "New Request Flow",
            crate::app::state::CreateDialog::SaveRequestAs { .. } => "Save Request to Collection",
        };
        let collections_list: Vec<(String, String)> = app
            .collections
            .iter()
            .map(|c| (c.collection.id.clone(), c.collection.name.clone()))
            .collect();

        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                match &mut dialog {
                    crate::app::state::CreateDialog::Workspace { name }
                    | crate::app::state::CreateDialog::Collection { name }
                    | crate::app::state::CreateDialog::Folder { name, .. }
                    | crate::app::state::CreateDialog::Flow { name } => {
                        ui.label("Name:");
                        let r = ui.add(egui::TextEdit::singleline(name).desired_width(280.0));
                        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            save = true;
                        }
                    }
                    crate::app::state::CreateDialog::SaveRequestAs {
                        collection_id,
                        name,
                        ..
                    } => {
                        ui.label("Request name:");
                        ui.add(egui::TextEdit::singleline(name).desired_width(280.0));
                        ui.add_space(6.0);
                        ui.label("Collection:");
                        if collections_list.is_empty() {
                            ui.label(
                                RichText::new("A new collection 'My Collection' will be created.")
                                    .size(11.5)
                                    .color(palette.text_secondary),
                            );
                        } else {
                            let cur_name = collection_id
                                .as_deref()
                                .and_then(|id| collections_list.iter().find(|(cid, _)| cid == id))
                                .map(|(_, n)| n.as_str())
                                .unwrap_or("Choose collection...");
                            egui::ComboBox::from_id_salt("save_as_col")
                                .selected_text(cur_name)
                                .width(280.0)
                                .show_ui(ui, |ui| {
                                    for (cid, cname) in &collections_list {
                                        ui.selectable_value(
                                            collection_id,
                                            Some(cid.clone()),
                                            cname,
                                        );
                                    }
                                });
                        }
                    }
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Save").color(palette.accent_fg))
                                .fill(palette.accent)
                                .stroke(Stroke::NONE),
                        )
                        .clicked()
                    {
                        save = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            });

        if save {
            app.create_dialog = None;
            app.execute_create(dialog);
        } else if cancel {
            app.create_dialog = None;
        } else {
            app.create_dialog = Some(dialog);
        }
    }
}

// -----------------------------------------------------------------------------
// About Ruvia Modal & Showcase
// -----------------------------------------------------------------------------

pub fn render_about_modal(ctx: &egui::Context, app: &mut AppController, palette: ThemePalette) {
    if !app.about_modal_open {
        return;
    }
    let mut open = app.about_modal_open;
    egui::Window::new(format!("About {APP_NAME}"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_width(420.0)
        .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            render_about_contents(ui, ctx, app, palette);
        });
    app.about_modal_open = open;
}

pub fn render_about_contents(
    ui: &mut Ui,
    ctx: &egui::Context,
    app: &mut AppController,
    palette: ThemePalette,
) {
    let mut trigger_check = false;
    let mut trigger_download = false;
    let mut trigger_cancel = false;
    let mut trigger_install = false;
    let mut reset_idle = false;
    let mut open_whats_new = false;
    let has_dirty_tabs = app.tabs.iter().any(|t| t.is_dirty());

    ui.vertical_centered(|ui| {
        // White showcase card preserves the exact 3:2 aspect ratio of the monochrome Ruvia logo.
        egui::Frame::NONE
            .fill(Color32::WHITE)
            .stroke(Stroke::new(1.0_f32, palette.border_subtle))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.add(
                    egui::Image::from_uri(branding::LOGO_URI)
                        .fit_to_exact_size(vec2(270.0, 180.0)),
                );
            });
        ui.add_space(10.0);
        ui.label(
            RichText::new(format!("{APP_NAME}  v{APP_VERSION}"))
                .size(15.0)
                .strong()
                .color(palette.text_primary),
        );
        ui.label(
            RichText::new(APP_TAGLINE)
                .size(12.0)
                .color(palette.text_secondary),
        );
        ui.add_space(8.0);
        ui.label(
            RichText::new(
                "Local-first, Rust-native HTTP API client built with egui, tokio, reqwest, and SQLite.",
            )
            .size(11.5)
            .color(palette.text_secondary),
        );
        ui.add_space(6.0);
        ui.hyperlink_to(
            RichText::new("GitHub · github.com/ghozifadilah/ruvia")
                .size(11.5)
                .color(palette.info),
            APP_REPOSITORY_URL,
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(APP_REPOSITORY_URL);

        ui.add_space(10.0);
        let is_checking = matches!(app.update_status, UpdateStatus::Checking);
        let is_downloading = matches!(app.update_status, UpdateStatus::Downloading { .. });
        let btn_label = if is_checking {
            "Checking for updates..."
        } else if is_downloading {
            "Downloading update..."
        } else {
            "Check for Updates"
        };
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    !is_checking && !is_downloading,
                    egui::Button::new(RichText::new(btn_label).size(11.5).color(palette.accent_fg))
                        .fill(palette.accent)
                        .stroke(Stroke::NONE),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                trigger_check = true;
            }
            if ui
                .add(
                    egui::Button::new(
                        RichText::new("What's New")
                            .size(11.5)
                            .color(palette.text_primary),
                    )
                    .fill(palette.bg_surface)
                    .stroke(Stroke::new(1.0_f32, palette.border_subtle)),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                open_whats_new = true;
            }
        });

        match &app.update_status {
            UpdateStatus::Idle | UpdateStatus::Checking => {}
            UpdateStatus::Checked(UpdateCheckResult::UpToDate {
                current_version, ..
            }) => {
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!("Up to date (v{current_version})"))
                        .size(11.5)
                        .color(palette.success),
                );
            }
            UpdateStatus::Checked(UpdateCheckResult::UpdateAvailable {
                latest_version,
                download_url,
                download_label,
                asset_name,
                checksums_url,
                release_url,
                notes_preview,
                ..
            }) => {
                let can_self_update = asset_name.is_some() && checksums_url.is_some();
                ui.add_space(8.0);
                egui::Frame::NONE
                    .fill(palette.bg_surface)
                    .stroke(Stroke::new(1.0_f32, palette.info.gamma_multiply(0.5)))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(format!("Update available: v{latest_version}"))
                                .size(12.0)
                                .strong()
                                .color(palette.info),
                        );
                        if !notes_preview.is_empty() {
                            ui.add_space(3.0);
                            ui.label(
                                RichText::new(notes_preview)
                                    .size(10.5)
                                    .color(palette.text_secondary),
                            );
                        }
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            if can_self_update
                                && ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("Download & Verify Update")
                                                .size(11.5)
                                                .strong()
                                                .color(palette.accent_fg),
                                        )
                                        .fill(palette.accent)
                                        .stroke(Stroke::NONE),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                            {
                                trigger_download = true;
                            }
                            ui.hyperlink_to(
                                RichText::new(if can_self_update {
                                    "Manual Download"
                                } else {
                                    download_label.as_str()
                                })
                                .size(11.0)
                                .color(palette.text_secondary),
                                download_url,
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                            ui.label(RichText::new("·").color(palette.text_muted));
                            ui.hyperlink_to(
                                RichText::new("Release Notes")
                                    .size(11.0)
                                    .color(palette.text_secondary),
                                release_url,
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        });
                    });
            }
            UpdateStatus::Downloading {
                version,
                downloaded_bytes,
                total_bytes,
            } => {
                ui.add_space(8.0);
                egui::Frame::NONE
                    .fill(palette.bg_surface)
                    .stroke(Stroke::new(1.0_f32, palette.border_strong))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        let dl_mb = *downloaded_bytes as f64 / (1024.0 * 1024.0);
                        let (frac, label) = match total_bytes {
                            Some(total) if *total > 0 => {
                                let total_mb = *total as f64 / (1024.0 * 1024.0);
                                let f = (*downloaded_bytes as f32 / *total as f32).clamp(0.0, 1.0);
                                (
                                    f,
                                    format!("v{version} · {dl_mb:.1} / {total_mb:.1} MB"),
                                )
                            }
                            _ => (0.5, format!("v{version} · {dl_mb:.1} MB")),
                        };
                        let bar = egui::ProgressBar::new(frac)
                            .text(label)
                            .animate(total_bytes.is_none());
                        ui.add_sized(vec2(320.0, 18.0), bar);
                        ui.add_space(4.0);
                        if ui
                            .small_button("Cancel")
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            trigger_cancel = true;
                        }
                    });
            }
            UpdateStatus::ReadyToInstall {
                update,
                release_url,
            } => {
                ui.add_space(8.0);
                let short_sha = &update.sha256_hex[..update.sha256_hex.len().min(12)];
                egui::Frame::NONE
                    .fill(palette.success_soft)
                    .stroke(Stroke::new(1.0_f32, palette.success.gamma_multiply(0.5)))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(format!(
                                "Verified v{} · SHA-256 {short_sha}...",
                                update.version
                            ))
                            .size(11.5)
                            .strong()
                            .color(palette.success),
                        );
                        if has_dirty_tabs {
                            ui.add_space(3.0);
                            ui.label(
                                RichText::new("You have unsaved tab edits. Save them before restarting.")
                                    .size(10.5)
                                    .color(palette.warning),
                            );
                        }
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Install & Restart")
                                            .size(11.5)
                                            .strong()
                                            .color(palette.accent_fg),
                                    )
                                    .fill(palette.success)
                                    .stroke(Stroke::NONE),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                trigger_install = true;
                            }
                            if ui
                                .small_button("Later")
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                reset_idle = true;
                            }
                            if !release_url.is_empty() {
                                ui.hyperlink_to(
                                    RichText::new("Notes")
                                        .size(11.0)
                                        .color(palette.text_secondary),
                                    release_url,
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            }
                        });
                    });
            }
            UpdateStatus::Error(msg) => {
                ui.add_space(6.0);
                ui.label(RichText::new(msg).size(11.0).color(palette.warning));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui
                        .small_button("Retry")
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        trigger_check = true;
                    }
                    ui.hyperlink_to(
                        RichText::new("Open Releases")
                            .size(11.0)
                            .color(palette.text_secondary),
                        format!("{APP_REPOSITORY_URL}/releases"),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                });
            }
        }

        ui.add_space(8.0);
        if let Some(dir) = app.db.data_dir() {
            ui.label(
                RichText::new(format!("Data: {}", dir.display()))
                    .size(10.5)
                    .monospace()
                    .color(palette.text_muted),
            );
        }
    });

    if trigger_check {
        app.check_for_updates(ctx);
    }
    if trigger_download {
        app.start_update_download(ctx);
    }
    if trigger_cancel {
        app.cancel_update_download();
    }
    if trigger_install {
        app.install_ready_update(ctx);
    }
    if reset_idle {
        app.update_status = UpdateStatus::Idle;
    }
    if open_whats_new {
        app.whats_new_modal_open = true;
    }
}

// -----------------------------------------------------------------------------
// Post-Update "What's New" Dialog
// -----------------------------------------------------------------------------

pub fn render_whats_new_modal(ctx: &egui::Context, app: &mut AppController, palette: ThemePalette) {
    if !app.whats_new_modal_open {
        return;
    }
    let mut open = app.whats_new_modal_open;
    let mut dismiss = false;
    let prev_ver = app.whats_new_previous_version.clone();
    let release_notes = app.settings.pending_whats_new_notes.clone();

    egui::Window::new(format!("What's New in {APP_NAME} v{APP_VERSION}"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_width(480.0)
        .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                egui::Frame::NONE
                    .fill(Color32::WHITE)
                    .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.add(
                            egui::Image::from_uri(branding::LOGO_URI)
                                .fit_to_exact_size(vec2(240.0, 160.0)),
                        );
                    });
                ui.add_space(8.0);
                ui.label(
                    RichText::new(format!("{APP_NAME} v{APP_VERSION}"))
                        .size(16.0)
                        .strong()
                        .color(palette.text_primary),
                );
                if let Some(prev) = prev_ver.as_deref() {
                    ui.add_space(2.0);
                    egui::Frame::NONE
                        .fill(palette.accent_soft)
                        .corner_radius(CornerRadius::same(4))
                        .inner_margin(egui::Margin::symmetric(6, 2))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(format!("Updated from v{prev}"))
                                    .size(10.5)
                                    .strong()
                                    .color(palette.accent),
                            );
                        });
                }
            });

            if let Some(notes) = release_notes.as_deref().filter(|s| !s.trim().is_empty()) {
                ui.add_space(8.0);
                egui::Frame::NONE
                    .fill(palette.bg_surface)
                    .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("Release Notes")
                                .size(11.0)
                                .strong()
                                .color(palette.text_muted),
                        );
                        ui.label(
                            RichText::new(notes)
                                .size(11.5)
                                .color(palette.text_secondary),
                        );
                    });
            }

            ui.add_space(10.0);
            egui::ScrollArea::vertical()
                .id_salt("whats_new_highlights_scroll")
                .max_height(210.0)
                .show(ui, |ui| {
                    for (title, desc) in WHATS_NEW_HIGHLIGHTS {
                        ui.horizontal_top(|ui| {
                            ui.label(RichText::new("•").strong().color(palette.accent));
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(*title)
                                        .size(12.0)
                                        .strong()
                                        .color(palette.text_primary),
                                );
                                ui.label(
                                    RichText::new(*desc)
                                        .size(11.0)
                                        .color(palette.text_secondary),
                                );
                            });
                        });
                        ui.add_space(4.0);
                    }
                });

            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                dismiss = true;
            }

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.hyperlink_to(
                    RichText::new("View Release on GitHub")
                        .size(11.5)
                        .color(palette.info),
                    format!("{APP_REPOSITORY_URL}/releases/tag/v{APP_VERSION}"),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Got it")
                                    .size(12.0)
                                    .strong()
                                    .color(palette.accent_fg),
                            )
                            .fill(palette.accent)
                            .stroke(Stroke::NONE),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        dismiss = true;
                    }
                });
            });
        });

    if dismiss || !open {
        app.dismiss_whats_new();
    }
}

// -----------------------------------------------------------------------------
// Keyboard-Accessible "Move to..." Dialog
// -----------------------------------------------------------------------------

pub fn render_move_dialog(ctx: &egui::Context, app: &mut AppController, palette: ThemePalette) {
    let Some(mut state) = app.move_dialog.clone() else {
        return;
    };

    let mut do_move = false;
    let mut cancel = false;

    let collections = app.collections.clone();

    egui::Window::new(format!("Move '{}'", state.item_name))
        .collapsible(false)
        .resizable(false)
        .default_width(420.0)
        .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.label(
                RichText::new("Choose a destination collection and folder:")
                    .size(12.0)
                    .color(palette.text_secondary),
            );
            ui.add_space(8.0);

            let selected_col_name = collections
                .iter()
                .find(|c| c.collection.id == state.target_collection_id)
                .map(|c| c.collection.name.as_str())
                .unwrap_or("Select collection...");

            ui.horizontal(|ui| {
                ui.label("Collection:");
                egui::ComboBox::from_id_salt("move_dialog_col")
                    .selected_text(selected_col_name)
                    .width(280.0)
                    .show_ui(ui, |ui| {
                        for col in &collections {
                            if ui
                                .selectable_value(
                                    &mut state.target_collection_id,
                                    col.collection.id.clone(),
                                    &col.collection.name,
                                )
                                .clicked()
                            {
                                state.target_folder_id = None;
                            }
                        }
                    });
            });

            ui.add_space(6.0);

            // Build valid folder options (excluding self and descendants when moving a folder).
            let target_tree = collections
                .iter()
                .find(|c| c.collection.id == state.target_collection_id);
            let mut folder_opts: Vec<(Option<String>, String)> =
                vec![(None, "(Collection Root)".to_string())];
            if let Some(tree) = target_tree {
                collect_move_folder_options(tree, None, 0, &state.item, &mut folder_opts);
            }

            let selected_folder_label = folder_opts
                .iter()
                .find(|(fid, _)| *fid == state.target_folder_id)
                .map(|(_, lbl)| lbl.as_str())
                .unwrap_or("(Collection Root)");

            ui.horizontal(|ui| {
                ui.label("Folder:      ");
                egui::ComboBox::from_id_salt("move_dialog_folder")
                    .selected_text(selected_folder_label)
                    .width(280.0)
                    .show_ui(ui, |ui| {
                        for (fid, lbl) in &folder_opts {
                            ui.selectable_value(&mut state.target_folder_id, fid.clone(), lbl);
                        }
                    });
            });

            ui.add_space(6.0);
            ui.checkbox(
                &mut state.insert_at_top,
                "Place at the top of the destination",
            );

            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                cancel = true;
            }

            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(RichText::new("Move").color(palette.accent_fg).strong())
                            .fill(palette.accent)
                            .stroke(Stroke::NONE),
                    )
                    .clicked()
                {
                    do_move = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
        });

    if do_move {
        app.move_dialog = None;
        let target = match state.target_folder_id {
            None => DropTarget::CollectionRoot {
                collection_id: state.target_collection_id,
            },
            Some(fid) => DropTarget::FolderInside {
                collection_id: state.target_collection_id,
                folder_id: fid,
            },
        };
        let moved = app.perform_move(state.item.clone(), target);
        if moved && state.insert_at_top {
            match &state.item {
                MoveItem::Request { request_id, .. } => {
                    if let Some(found) = app
                        .collections
                        .iter()
                        .flat_map(|c| c.requests.iter())
                        .find(|r| r.id == *request_id)
                        .cloned()
                    {
                        if let Some(cid) = found.collection_id {
                            let _ = app.db.repo().move_request(
                                request_id,
                                &cid,
                                found.folder_id.as_deref(),
                                Some(0),
                            );
                            app.reload_workspace_data();
                        }
                    }
                }
                MoveItem::Folder { folder_id, .. } => {
                    if let Some(found) = app
                        .collections
                        .iter()
                        .flat_map(|c| c.folders.iter())
                        .find(|f| f.id == *folder_id)
                        .cloned()
                    {
                        let _ = app.db.repo().move_folder(
                            folder_id,
                            &found.collection_id,
                            found.parent_folder_id.as_deref(),
                            Some(0),
                        );
                        app.reload_workspace_data();
                    }
                }
                MoveItem::Collection { .. } => {}
            }
        }
    } else if cancel {
        app.move_dialog = None;
    } else {
        app.move_dialog = Some(state);
    }
}

fn collect_move_folder_options(
    tree: &crate::core::collection::CollectionTree,
    parent_id: Option<&str>,
    depth: usize,
    moving_item: &MoveItem,
    out: &mut Vec<(Option<String>, String)>,
) {
    for f in tree.child_folders(parent_id) {
        let forbidden = match moving_item {
            MoveItem::Folder { folder_id, .. } => {
                f.id == *folder_id || tree.is_descendant_folder(folder_id, &f.id)
            }
            MoveItem::Request { .. } => false,
            MoveItem::Collection { .. } => true,
        };
        if forbidden {
            continue;
        }
        let indent = "  ".repeat(depth);
        out.push((Some(f.id.clone()), format!("{indent}{}", f.name)));
        collect_move_folder_options(tree, Some(&f.id), depth + 1, moving_item, out);
    }
}

// -----------------------------------------------------------------------------
// Consolidated Unsaved Changes Confirmation Dialog for Tab Closing
// -----------------------------------------------------------------------------

pub fn render_unsaved_close_dialog(
    ctx: &egui::Context,
    app: &mut AppController,
    palette: ThemePalette,
) {
    let Some(pending) = app.pending_tab_close.clone() else {
        return;
    };

    let mut save_and_close = false;
    let mut discard_and_close = false;
    let mut cancel = false;

    egui::Window::new(format!("Unsaved Changes — {}", pending.action_label))
        .collapsible(false)
        .resizable(false)
        .default_width(420.0)
        .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            let count = pending.dirty_titles.len();
            ui.label(
                RichText::new(if count == 1 {
                    "This tab has unsaved changes:".to_string()
                } else {
                    format!("{count} tabs have unsaved changes:")
                })
                .color(palette.text_primary),
            );
            ui.add_space(6.0);
            egui::Frame::NONE
                .fill(palette.bg_canvas)
                .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    for title in pending.dirty_titles.iter().take(8) {
                        ui.label(
                            RichText::new(format!("• {title}"))
                                .size(12.0)
                                .color(palette.warning),
                        );
                    }
                    if pending.dirty_titles.len() > 8 {
                        ui.label(
                            RichText::new(format!(
                                "...and {} more",
                                pending.dirty_titles.len() - 8
                            ))
                            .size(11.0)
                            .color(palette.text_muted),
                        );
                    }
                });

            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                cancel = true;
            }

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("Save & Close")
                                .color(palette.accent_fg)
                                .strong(),
                        )
                        .fill(palette.accent)
                        .stroke(Stroke::NONE),
                    )
                    .clicked()
                {
                    save_and_close = true;
                }
                if ui
                    .add(
                        egui::Button::new(RichText::new("Discard").color(palette.accent_fg))
                            .fill(palette.danger)
                            .stroke(Stroke::NONE),
                    )
                    .clicked()
                {
                    discard_and_close = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
        });

    if save_and_close {
        app.pending_tab_close = None;
        app.execute_close_tab_ids(&pending.tab_ids, true);
    } else if discard_and_close {
        app.pending_tab_close = None;
        app.execute_close_tab_ids(&pending.tab_ids, false);
    } else if cancel {
        app.pending_tab_close = None;
    }
}

// -----------------------------------------------------------------------------
// Explicit Move Collection to Workspace Modal
// -----------------------------------------------------------------------------

pub fn render_move_collection_dialog(
    ctx: &egui::Context,
    app: &mut AppController,
    palette: ThemePalette,
) {
    let Some(mut state) = app.move_collection_dialog.clone() else {
        return;
    };
    let mut confirm = false;
    let mut cancel = false;
    let workspaces: Vec<(String, String)> = app
        .workspaces
        .iter()
        .filter(|w| w.id != app.active_workspace_id)
        .map(|w| (w.id.clone(), w.name.clone()))
        .collect();

    egui::Window::new(format!("Move Collection '{}'", state.collection_name))
        .collapsible(false)
        .resizable(false)
        .default_width(380.0)
        .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.label(
                RichText::new("Destination workspace (folders and requests move intact):")
                    .size(12.0)
                    .color(palette.text_secondary),
            );
            ui.add_space(8.0);
            let sel_name = workspaces
                .iter()
                .find(|(id, _)| *id == state.target_workspace_id)
                .map(|(_, n)| n.as_str())
                .unwrap_or("Select workspace...");
            egui::ComboBox::from_id_salt("move_col_ws_select")
                .selected_text(sel_name)
                .width(280.0)
                .show_ui(ui, |ui| {
                    for (id, name) in &workspaces {
                        ui.selectable_value(&mut state.target_workspace_id, id.clone(), name);
                    }
                });
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                cancel = true;
            }
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(RichText::new("Move").color(palette.accent_fg).strong())
                            .fill(palette.accent)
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
        app.move_collection_dialog = None;
        app.move_collection_to_workspace(&state.collection_id, &state.target_workspace_id);
    } else if cancel {
        app.move_collection_dialog = None;
    } else {
        app.move_collection_dialog = Some(state);
    }
}
