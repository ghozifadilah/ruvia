use egui::{vec2, Align, Color32, CornerRadius, Layout, RichText, Stroke, Ui};

use crate::app::state::RequestSubTab;
use crate::app::AppController;
use crate::config::SYNTAX_HIGHLIGHT_MAX_BYTES;
use crate::core::environment::VariableResolver;
use crate::core::request::{
    build_effective_url, parse_query_params_from_url, ApiKeyLocation, AuthConfig, HttpMethod,
    KeyValuePair, MultipartField, RequestBody,
};
use crate::core::testing::{Assertion, AssertionRule};
use crate::network::auth::preview_effective_headers;
use crate::ui::icons::{self, Icon};
use crate::ui::syntax::highlight_json_job;
use crate::ui::theme::ThemePalette;

const COMMON_HEADERS: &[&str] = &[
    "Accept",
    "Authorization",
    "Cache-Control",
    "Content-Type",
    "Origin",
    "Referer",
    "User-Agent",
    "X-API-Key",
    "X-Request-ID",
];

pub fn render_request_editor(ui: &mut Ui, app: &mut AppController, palette: ThemePalette) {
    let col_id = app
        .active_tab()
        .and_then(|t| t.request.collection_id.clone());
    let resolver = app.build_resolver(col_id.as_deref());
    let known_vars = resolver.known_variables();

    let mut trigger_send = false;
    let mut trigger_cancel = false;
    let mut trigger_save = false;
    let mut trigger_code = false;

    let Some(tab) = app.tabs.get_mut(app.active_tab_index) else {
        return;
    };

    // Signature Request Bar: unified command bar with method tint + monospace URL + Send/Cancel
    egui::Frame::NONE
        .fill(palette.bg_surface)
        .stroke(Stroke::new(1.0_f32, palette.border_strong))
        .corner_radius(CornerRadius::same(7))
        .inner_margin(egui::Margin::symmetric(6, 5))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;

                // Method selector pill
                let method_col = palette.method_color(&tab.request.method);
                let method_bg = palette.method_soft_bg(&tab.request.method);
                egui::Frame::NONE
                    .fill(method_bg)
                    .corner_radius(CornerRadius::same(5))
                    .inner_margin(egui::Margin::symmetric(2, 1))
                    .show(ui, |ui| {
                        egui::ComboBox::from_id_salt("req_method_select")
                            .width(82.0)
                            .selected_text(
                                RichText::new(tab.request.method.as_str())
                                    .monospace()
                                    .strong()
                                    .color(method_col),
                            )
                            .show_ui(ui, |ui| {
                                for m in HttpMethod::STANDARD {
                                    let c = palette.method_color(&m);
                                    if ui
                                        .selectable_label(
                                            tab.request.method == m,
                                            RichText::new(m.as_str()).monospace().strong().color(c),
                                        )
                                        .clicked()
                                    {
                                        tab.request.method = m;
                                    }
                                }
                            });
                    });

                // URL input (borderless inside the unified bar)
                let btn_reserve = 210.0;
                let url_w = (ui.available_width() - btn_reserve).max(80.0);
                let url_edit = egui::TextEdit::singleline(&mut tab.request.url)
                    .frame(false)
                    .font(egui::TextStyle::Monospace)
                    .hint_text("https://api.example.com/v1/resource or {{base_url}}/users")
                    .desired_width(url_w);
                let url_resp = ui.add(url_edit);

                // Show redacted resolved URL tooltip when template vars are present
                if tab.request.url.contains("{{") {
                    let preview = resolver.resolve_str(&build_effective_url(
                        &tab.request.url,
                        &tab.request.params,
                        true,
                    ));
                    url_resp
                        .clone()
                        .on_hover_text(format!("Resolved: {}", preview.redacted_preview));
                }

                // Inline variable autocomplete popup when user types `{{`
                if url_resp.has_focus() && !known_vars.is_empty() {
                    if let Some(open_pos) = tab.request.url.rfind("{{") {
                        let tail = &tab.request.url[open_pos + 2..];
                        if !tail.contains("}}") && !tail.contains(' ') {
                            let prefix = tail.to_ascii_lowercase();
                            let matches: Vec<_> = known_vars
                                .iter()
                                .filter(|(k, _, _)| k.to_ascii_lowercase().starts_with(&prefix))
                                .take(6)
                                .collect();
                            if !matches.is_empty() {
                                let popup_pos = url_resp.rect.left_bottom() + vec2(0.0, 4.0);
                                egui::Area::new(egui::Id::new("url_var_autocomplete"))
                                    .fixed_pos(popup_pos)
                                    .order(egui::Order::Foreground)
                                    .show(ui.ctx(), |ui| {
                                        egui::Frame::popup(ui.style())
                                            .fill(palette.bg_surface)
                                            .stroke(Stroke::new(1.0_f32, palette.border_strong))
                                            .show(ui, |ui| {
                                                for (k, scope, is_sec) in matches {
                                                    let label = if *is_sec {
                                                        format!(
                                                            "{{{{{k}}}}}  ({} secret)",
                                                            scope.label()
                                                        )
                                                    } else {
                                                        format!("{{{{{k}}}}}  ({})", scope.label())
                                                    };
                                                    if ui.selectable_label(false, label).clicked() {
                                                        tab.request.url.truncate(open_pos);
                                                        tab.request
                                                            .url
                                                            .push_str(&format!("{{{{{k}}}}}"));
                                                    }
                                                }
                                            });
                                    });
                            }
                        }
                    }
                }

                // Parse pasted query params automatically if user presses Enter or clicks sync later
                if url_resp.lost_focus() && tab.request.url.contains('?') {
                    let (base, parsed) = parse_query_params_from_url(&tab.request.url);
                    if !parsed.is_empty() {
                        tab.request.url = base;
                        if tab.request.params.is_empty() {
                            tab.request.params = parsed;
                        } else {
                            tab.request.params.extend(parsed);
                        }
                    }
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // Send / Cancel button
                    if tab.is_loading {
                        let cancel_btn = ui.add_sized(
                            vec2(78.0, 28.0),
                            egui::Button::new(
                                RichText::new("Cancel").strong().color(palette.accent_fg),
                            )
                            .fill(palette.danger)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(5)),
                        );
                        if cancel_btn.clicked() {
                            trigger_cancel = true;
                        }
                    } else {
                        let send_btn = ui.add_sized(
                            vec2(72.0, 28.0),
                            egui::Button::new(
                                RichText::new("Send").strong().color(palette.accent_fg),
                            )
                            .fill(palette.accent)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(5)),
                        );
                        if send_btn
                            .on_hover_text("Send Request (Ctrl+Enter)")
                            .clicked()
                        {
                            trigger_send = true;
                        }
                    }

                    // Save button with dirty dot indicator
                    let save_label = if tab.is_dirty() { "Save •" } else { "Save" };
                    let save_col = if tab.is_dirty() {
                        palette.warning
                    } else {
                        palette.text_primary
                    };
                    if ui
                        .add_sized(
                            vec2(58.0, 28.0),
                            egui::Button::new(RichText::new(save_label).size(12.0).color(save_col))
                                .fill(palette.bg_canvas)
                                .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                                .corner_radius(CornerRadius::same(5)),
                        )
                        .on_hover_text("Save Request (Ctrl+S)")
                        .clicked()
                    {
                        trigger_save = true;
                    }

                    if icons::button(
                        ui,
                        Icon::Code,
                        28.0,
                        palette.text_secondary,
                        palette.bg_hover,
                        "Code snippets (cURL, Rust, JS, Python)",
                    )
                    .clicked()
                    {
                        trigger_code = true;
                    }
                });
            });
        });

    ui.add_space(6.0);

    // Compact request title row
    ui.horizontal(|ui| {
        ui.label(RichText::new("Name").size(11.5).color(palette.text_muted));
        ui.add(
            egui::TextEdit::singleline(&mut tab.request.name)
                .frame(false)
                .desired_width(240.0)
                .hint_text("Request name"),
        );
        if tab.request.settings.verify_tls == Some(false) {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new("TLS verification disabled")
                        .size(11.0)
                        .color(palette.warning),
                );
                icons::inline(ui, Icon::Warning, 12.0, palette.warning);
            });
        }
    });

    ui.add_space(4.0);

    // Request sub-tab bar with count badges
    let param_count = tab
        .request
        .params
        .iter()
        .filter(|p| p.enabled && !p.key.is_empty())
        .count();
    let header_count = tab
        .request
        .headers
        .iter()
        .filter(|h| h.enabled && !h.key.is_empty())
        .count();
    let test_count = tab.request.assertions.iter().filter(|a| a.enabled).count();
    let body_dot = !tab.request.body.is_empty();
    let auth_dot = !matches!(tab.request.auth, AuthConfig::None);

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let tabs = [
            (
                RequestSubTab::Params,
                format!("Params{}", badge(param_count)),
            ),
            (
                RequestSubTab::Auth,
                format!("Auth{}", if auth_dot { " •" } else { "" }),
            ),
            (
                RequestSubTab::Headers,
                format!("Headers{}", badge(header_count)),
            ),
            (
                RequestSubTab::Body,
                format!("Body{}", if body_dot { " •" } else { "" }),
            ),
            (RequestSubTab::Tests, format!("Tests{}", badge(test_count))),
            (RequestSubTab::Settings, "Settings".to_string()),
        ];
        for (sub, label) in tabs {
            let active = tab.active_sub_tab == sub;
            let text_col = if active {
                palette.accent
            } else {
                palette.text_secondary
            };
            let btn = ui.add(
                egui::Button::new(RichText::new(label).size(12.0).color(text_col))
                    .fill(if active {
                        palette.accent_soft
                    } else {
                        Color32::TRANSPARENT
                    })
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(5)),
            );
            if btn.clicked() {
                tab.active_sub_tab = sub;
            }
        }
    });

    ui.separator();
    ui.add_space(4.0);

    // Active sub-tab content
    egui::ScrollArea::vertical()
        .id_salt(("req_subtab_scroll", &tab.tab_id, tab.active_sub_tab as u8))
        .auto_shrink([false, false])
        .show(ui, |ui| match tab.active_sub_tab {
            RequestSubTab::Params => render_params_tab(ui, &mut tab.request.params, palette),
            RequestSubTab::Auth => render_auth_tab(
                ui,
                &mut tab.request.auth,
                &mut tab.show_auth_secret,
                palette,
            ),
            RequestSubTab::Headers => render_headers_tab(ui, tab, &resolver, palette),
            RequestSubTab::Body => render_body_tab(ui, &mut tab.request.body, palette),
            RequestSubTab::Tests => render_tests_tab(ui, &mut tab.request.assertions, palette),
            RequestSubTab::Settings => render_settings_tab(ui, &mut tab.request, palette),
        });

    if trigger_send {
        app.send_active_request(ui.ctx());
    }
    if trigger_cancel {
        app.cancel_active_request();
    }
    if trigger_save {
        app.save_active_request();
    }
    if trigger_code {
        app.snippet_modal.open = true;
    }
}

fn badge(n: usize) -> String {
    if n == 0 {
        String::new()
    } else {
        format!(" ({n})")
    }
}

fn render_params_tab(ui: &mut Ui, params: &mut Vec<KeyValuePair>, palette: ThemePalette) {
    render_kv_editor(ui, params, "param", &[], palette);
}

fn render_kv_editor(
    ui: &mut Ui,
    items: &mut Vec<KeyValuePair>,
    id_prefix: &str,
    key_suggestions: &[&str],
    palette: ThemePalette,
) {
    let mut remove_idx = None;
    let total_w = (ui.available_width() - 16.0).max(160.0);
    let fields_w = (total_w - 88.0).max(120.0);
    let key_w = (fields_w * 0.28).max(48.0);
    let val_w = (fields_w * 0.40).max(56.0);
    let desc_w = (fields_w - key_w - val_w - 16.0).max(40.0);

    ui.horizontal(|ui| {
        ui.add_space(24.0);
        ui.add_sized(
            vec2(key_w, 16.0),
            egui::Label::new(RichText::new("KEY").size(10.5).color(palette.text_muted)),
        );
        ui.add_sized(
            vec2(val_w, 16.0),
            egui::Label::new(RichText::new("VALUE").size(10.5).color(palette.text_muted)),
        );
        ui.add_sized(
            vec2(desc_w, 16.0),
            egui::Label::new(
                RichText::new("DESCRIPTION")
                    .size(10.5)
                    .color(palette.text_muted),
            ),
        );
    });

    for (idx, item) in items.iter_mut().enumerate() {
        ui.push_id((id_prefix, idx), |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut item.enabled, "");
                ui.add(
                    egui::TextEdit::singleline(&mut item.key)
                        .font(egui::TextStyle::Monospace)
                        .hint_text("key")
                        .desired_width(key_w),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut item.value)
                        .font(egui::TextStyle::Monospace)
                        .hint_text("value")
                        .desired_width(val_w),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut item.description)
                        .hint_text("description")
                        .desired_width(desc_w),
                );
                if icons::button(
                    ui,
                    Icon::Trash,
                    22.0,
                    palette.text_muted,
                    palette.danger_soft,
                    "Remove row",
                )
                .clicked()
                {
                    remove_idx = Some(idx);
                }
            });
        });
    }

    if let Some(idx) = remove_idx {
        items.remove(idx);
    }

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui.button("+ Add Row").clicked() {
            items.push(KeyValuePair::empty());
        }
        if !key_suggestions.is_empty() {
            egui::ComboBox::from_id_salt((id_prefix, "suggest"))
                .selected_text("Add common header...")
                .width(150.0)
                .show_ui(ui, |ui| {
                    for s in key_suggestions {
                        if ui.selectable_label(false, *s).clicked() {
                            items.push(KeyValuePair::new(*s, ""));
                        }
                    }
                });
        }
    });
}

fn render_headers_tab(
    ui: &mut Ui,
    tab: &mut crate::app::state::RequestTab,
    resolver: &VariableResolver,
    palette: ThemePalette,
) {
    ui.horizontal(|ui| {
        if ui
            .selectable_label(
                !tab.header_bulk_mode && !tab.show_effective_headers,
                "Table",
            )
            .clicked()
        {
            if tab.header_bulk_mode {
                sync_bulk_to_headers(&tab.header_bulk_text, &mut tab.request.headers);
            }
            tab.header_bulk_mode = false;
            tab.show_effective_headers = false;
        }
        if ui
            .selectable_label(tab.header_bulk_mode, "Bulk Edit")
            .clicked()
        {
            if !tab.header_bulk_mode {
                tab.header_bulk_text = tab
                    .request
                    .headers
                    .iter()
                    .map(|h| {
                        if h.enabled {
                            format!("{}: {}", h.key, h.value)
                        } else {
                            format!("# {}: {}", h.key, h.value)
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
            }
            tab.header_bulk_mode = true;
            tab.show_effective_headers = false;
        }
        if ui
            .selectable_label(tab.show_effective_headers, "Effective Preview")
            .clicked()
        {
            tab.header_bulk_mode = false;
            tab.show_effective_headers = true;
        }
    });
    ui.add_space(6.0);

    if tab.show_effective_headers {
        let resolved_user: Vec<(String, String)> = tab
            .request
            .headers
            .iter()
            .filter(|h| h.enabled && !h.key.trim().is_empty())
            .map(|h| {
                (
                    resolver.resolve_str(&h.key).redacted_preview,
                    resolver.resolve_str(&h.value).redacted_preview,
                )
            })
            .collect();
        let effective = preview_effective_headers(
            &resolved_user,
            &tab.request.auth.redacted(),
            tab.request.body.default_content_type(),
        );
        if effective.is_empty() {
            ui.label(RichText::new("No headers will be sent.").color(palette.text_secondary));
        } else {
            egui::Grid::new("effective_headers_grid")
                .num_columns(3)
                .striped(true)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    for eh in &effective {
                        ui.label(
                            RichText::new(eh.source.label())
                                .size(10.5)
                                .monospace()
                                .color(palette.accent),
                        );
                        ui.label(RichText::new(&eh.name).monospace().strong());
                        ui.label(
                            RichText::new(&eh.value)
                                .monospace()
                                .color(palette.text_secondary),
                        );
                        ui.end_row();
                    }
                });
        }
    } else if tab.header_bulk_mode {
        ui.label(
            RichText::new("One header per line (`Key: Value`). Prefix with `#` to disable.")
                .size(11.5)
                .color(palette.text_secondary),
        );
        let edit = egui::TextEdit::multiline(&mut tab.header_bulk_text)
            .font(egui::TextStyle::Monospace)
            .desired_rows(10)
            .desired_width(f32::INFINITY);
        ui.add(edit);
        if ui.button("Apply Bulk Headers").clicked() {
            sync_bulk_to_headers(&tab.header_bulk_text, &mut tab.request.headers);
            tab.header_bulk_mode = false;
        }
    } else {
        render_kv_editor(
            ui,
            &mut tab.request.headers,
            "header",
            COMMON_HEADERS,
            palette,
        );
    }
}

fn sync_bulk_to_headers(text: &str, headers: &mut Vec<KeyValuePair>) {
    headers.clear();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (enabled, rest) = if let Some(after) = trimmed.strip_prefix('#') {
            (false, after.trim())
        } else {
            (true, trimmed)
        };
        if let Some((k, v)) = rest.split_once(':') {
            let mut kv = KeyValuePair::new(k.trim(), v.trim());
            kv.enabled = enabled;
            headers.push(kv);
        }
    }
}

fn render_auth_tab(
    ui: &mut Ui,
    auth: &mut AuthConfig,
    show_secret: &mut bool,
    palette: ThemePalette,
) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("Type").color(palette.text_secondary));
        let current_label = auth.kind_label();
        egui::ComboBox::from_id_salt("auth_kind_select")
            .selected_text(current_label)
            .width(160.0)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(matches!(auth, AuthConfig::None), "No Auth")
                    .clicked()
                {
                    *auth = AuthConfig::None;
                }
                if ui
                    .selectable_label(matches!(auth, AuthConfig::Bearer { .. }), "Bearer Token")
                    .clicked()
                {
                    *auth = AuthConfig::Bearer {
                        token: String::new(),
                    };
                }
                if ui
                    .selectable_label(matches!(auth, AuthConfig::Basic { .. }), "Basic Auth")
                    .clicked()
                {
                    *auth = AuthConfig::Basic {
                        username: String::new(),
                        password: String::new(),
                    };
                }
                if ui
                    .selectable_label(matches!(auth, AuthConfig::ApiKey { .. }), "API Key")
                    .clicked()
                {
                    *auth = AuthConfig::ApiKey {
                        key: "X-API-Key".to_string(),
                        value: String::new(),
                        location: ApiKeyLocation::Header,
                    };
                }
                if ui
                    .selectable_label(matches!(auth, AuthConfig::OAuth2 { .. }), "OAuth 2.0")
                    .clicked()
                {
                    *auth = AuthConfig::OAuth2 {
                        access_token: String::new(),
                        header_prefix: "Bearer".to_string(),
                    };
                }
                if ui
                    .selectable_label(
                        matches!(auth, AuthConfig::CustomHeader { .. }),
                        "Custom Header",
                    )
                    .clicked()
                {
                    *auth = AuthConfig::CustomHeader {
                        name: String::new(),
                        value: String::new(),
                    };
                }
            });

        if !matches!(auth, AuthConfig::None) {
            let eye_icon = if *show_secret {
                Icon::EyeOff
            } else {
                Icon::Eye
            };
            if icons::button(
                ui,
                eye_icon,
                24.0,
                palette.text_secondary,
                palette.bg_hover,
                if *show_secret {
                    "Hide secret"
                } else {
                    "Reveal secret"
                },
            )
            .clicked()
            {
                *show_secret = !*show_secret;
            }
        }
    });

    ui.add_space(10.0);

    match auth {
        AuthConfig::None => {
            ui.label(
                RichText::new("This request does not use dedicated authorization. Collection defaults apply if configured.")
                    .color(palette.text_secondary),
            );
        }
        AuthConfig::Bearer { token } => {
            ui.label(
                RichText::new("Token")
                    .size(12.0)
                    .color(palette.text_secondary),
            );
            ui.add(
                egui::TextEdit::singleline(token)
                    .password(!*show_secret)
                    .font(egui::TextStyle::Monospace)
                    .hint_text("{{access_token}}")
                    .desired_width(420.0),
            );
        }
        AuthConfig::Basic { username, password } => {
            ui.label(
                RichText::new("Username")
                    .size(12.0)
                    .color(palette.text_secondary),
            );
            ui.add(
                egui::TextEdit::singleline(username)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(360.0),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new("Password")
                    .size(12.0)
                    .color(palette.text_secondary),
            );
            ui.add(
                egui::TextEdit::singleline(password)
                    .password(!*show_secret)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(360.0),
            );
        }
        AuthConfig::ApiKey {
            key,
            value,
            location,
        } => {
            ui.label(
                RichText::new("Key Name")
                    .size(12.0)
                    .color(palette.text_secondary),
            );
            ui.add(
                egui::TextEdit::singleline(key)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(300.0),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new("Value")
                    .size(12.0)
                    .color(palette.text_secondary),
            );
            ui.add(
                egui::TextEdit::singleline(value)
                    .password(!*show_secret)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(360.0),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Add to").color(palette.text_secondary));
                ui.radio_value(location, ApiKeyLocation::Header, "Header");
                ui.radio_value(location, ApiKeyLocation::Query, "Query Parameter");
            });
        }
        AuthConfig::OAuth2 {
            access_token,
            header_prefix,
        } => {
            ui.label(
                RichText::new("Access Token")
                    .size(12.0)
                    .color(palette.text_secondary),
            );
            ui.add(
                egui::TextEdit::singleline(access_token)
                    .password(!*show_secret)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(420.0),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new("Header Prefix")
                    .size(12.0)
                    .color(palette.text_secondary),
            );
            ui.add(
                egui::TextEdit::singleline(header_prefix)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(140.0),
            );
        }
        AuthConfig::CustomHeader { name, value } => {
            ui.label(
                RichText::new("Header Name")
                    .size(12.0)
                    .color(palette.text_secondary),
            );
            ui.add(
                egui::TextEdit::singleline(name)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(300.0),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new("Header Value")
                    .size(12.0)
                    .color(palette.text_secondary),
            );
            ui.add(
                egui::TextEdit::singleline(value)
                    .password(!*show_secret)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(400.0),
            );
        }
    }

    if !matches!(auth, AuthConfig::None) {
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            icons::inline(ui, Icon::Lock, 12.0, palette.text_muted);
            ui.label(
                RichText::new("Secrets are masked by default and redacted from logs and history.")
                    .size(11.0)
                    .color(palette.text_muted),
            );
        });
    }
}

fn render_body_tab(ui: &mut Ui, body: &mut RequestBody, palette: ThemePalette) {
    ui.horizontal_wrapped(|ui| {
        let sel = |b: &RequestBody| std::mem::discriminant(b);
        let choices: &[(&str, RequestBody)] = &[
            ("None", RequestBody::None),
            ("JSON", RequestBody::Json(String::new())),
            ("Text", RequestBody::Text(String::new())),
            ("XML", RequestBody::Xml(String::new())),
            ("HTML", RequestBody::Html(String::new())),
            ("Form", RequestBody::FormUrlEncoded(Vec::new())),
            ("Multipart", RequestBody::Multipart(Vec::new())),
            (
                "Binary",
                RequestBody::BinaryFile {
                    path: String::new(),
                    content_type: None,
                },
            ),
        ];
        for (label, template) in choices {
            let active = sel(body) == sel(template);
            if ui.selectable_label(active, *label).clicked() && !active {
                *body = template.clone();
            }
        }
    });

    ui.add_space(6.0);

    match body {
        RequestBody::None => {
            ui.label(
                RichText::new("This request does not have a body.").color(palette.text_secondary),
            );
        }
        RequestBody::Json(text) => {
            let validation = if text.trim().is_empty() {
                Ok(())
            } else {
                serde_json::from_str::<serde_json::Value>(text).map(|_| ())
            };
            ui.horizontal(|ui| {
                if ui.small_button("Format JSON").clicked() {
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(text) {
                        if let Ok(pretty) = serde_json::to_string_pretty(&val) {
                            *text = pretty;
                        }
                    }
                }
                match &validation {
                    Ok(()) => {
                        if !text.trim().is_empty() {
                            ui.label(
                                RichText::new("Valid JSON")
                                    .size(11.0)
                                    .color(palette.success),
                            );
                        }
                    }
                    Err(e) => {
                        ui.label(
                            RichText::new(format!("Line {}, col {}: {}", e.line(), e.column(), e))
                                .size(11.0)
                                .color(palette.danger),
                        );
                    }
                }
                if text.len() > SYNTAX_HIGHLIGHT_MAX_BYTES {
                    ui.label(
                        RichText::new(format!(
                            "Large payload ({:.0} KB) — highlighting disabled for speed",
                            text.len() as f64 / 1024.0
                        ))
                        .size(11.0)
                        .color(palette.text_muted),
                    );
                }
            });
            ui.add_space(4.0);
            let mut layouter = |ui: &Ui, string: &str, wrap_width: f32| {
                let mut job = highlight_json_job(string, palette, ui);
                job.wrap.max_width = wrap_width;
                ui.fonts(|f| f.layout_job(job))
            };
            ui.add(
                egui::TextEdit::multiline(text)
                    .font(egui::TextStyle::Monospace)
                    .code_editor()
                    .desired_width(f32::INFINITY)
                    .desired_rows(14)
                    .layouter(&mut layouter),
            );
        }
        RequestBody::Text(text) | RequestBody::Xml(text) | RequestBody::Html(text) => {
            ui.add(
                egui::TextEdit::multiline(text)
                    .font(egui::TextStyle::Monospace)
                    .code_editor()
                    .desired_width(f32::INFINITY)
                    .desired_rows(14),
            );
        }
        RequestBody::FormUrlEncoded(items) => {
            render_kv_editor(ui, items, "form_url", &[], palette);
        }
        RequestBody::Multipart(fields) => {
            render_multipart_editor(ui, fields, palette);
        }
        RequestBody::BinaryFile { path, content_type } => {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(path)
                        .font(egui::TextStyle::Monospace)
                        .hint_text("Select file to upload...")
                        .desired_width(340.0),
                );
                if ui.button("Choose File...").clicked() {
                    if let Some(picked) = rfd::FileDialog::new().pick_file() {
                        *path = picked.display().to_string();
                    }
                }
            });
            ui.add_space(4.0);
            let mut ct_str = content_type.clone().unwrap_or_default();
            ui.horizontal(|ui| {
                ui.label(RichText::new("Content-Type override").color(palette.text_secondary));
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut ct_str)
                            .font(egui::TextStyle::Monospace)
                            .hint_text("application/octet-stream")
                            .desired_width(220.0),
                    )
                    .changed()
                {
                    *content_type = if ct_str.trim().is_empty() {
                        None
                    } else {
                        Some(ct_str)
                    };
                }
            });
        }
    }
}

fn render_multipart_editor(ui: &mut Ui, fields: &mut Vec<MultipartField>, palette: ThemePalette) {
    let mut remove_idx = None;
    for (idx, field) in fields.iter_mut().enumerate() {
        ui.push_id(("mp_field", idx), |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut field.enabled, "");
                ui.add(
                    egui::TextEdit::singleline(&mut field.key)
                        .font(egui::TextStyle::Monospace)
                        .hint_text("name")
                        .desired_width(130.0),
                );
                if ui.selectable_label(!field.is_file, "Text").clicked() {
                    field.is_file = false;
                }
                if ui.selectable_label(field.is_file, "File").clicked() {
                    field.is_file = true;
                }
                if field.is_file {
                    let mut fp = field.file_path.clone().unwrap_or_default();
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut fp)
                                .font(egui::TextStyle::Monospace)
                                .hint_text("file path")
                                .desired_width(190.0),
                        )
                        .changed()
                    {
                        field.file_path = Some(fp);
                    }
                    if ui.small_button("Browse").clicked() {
                        if let Some(p) = rfd::FileDialog::new().pick_file() {
                            field.file_path = Some(p.display().to_string());
                        }
                    }
                } else {
                    ui.add(
                        egui::TextEdit::singleline(&mut field.value)
                            .font(egui::TextStyle::Monospace)
                            .hint_text("value")
                            .desired_width(250.0),
                    );
                }
                if icons::button(
                    ui,
                    Icon::Trash,
                    22.0,
                    palette.text_muted,
                    palette.danger_soft,
                    "Remove field",
                )
                .clicked()
                {
                    remove_idx = Some(idx);
                }
            });
        });
    }
    if let Some(idx) = remove_idx {
        fields.remove(idx);
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui.button("+ Text Field").clicked() {
            fields.push(MultipartField::text("", ""));
        }
        if ui.button("+ File Field").clicked() {
            fields.push(MultipartField::file("", ""));
        }
    });
}

fn render_tests_tab(ui: &mut Ui, rules: &mut Vec<AssertionRule>, palette: ThemePalette) {
    ui.label(
        RichText::new("Declarative response assertions run automatically after every request and inside Collection Runner.")
            .size(11.5)
            .color(palette.text_secondary),
    );
    ui.add_space(6.0);

    let mut remove_idx = None;
    for (idx, rule) in rules.iter_mut().enumerate() {
        ui.push_id(("assert_rule", idx), |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut rule.enabled, "");
                ui.label(
                    RichText::new(rule.assertion.kind_name())
                        .size(11.5)
                        .color(palette.accent),
                );
                match &mut rule.assertion {
                    Assertion::StatusEquals(code) => {
                        ui.add(egui::DragValue::new(code).range(100..=599));
                    }
                    Assertion::StatusInRange(lo, hi) => {
                        ui.add(egui::DragValue::new(lo).range(100..=599));
                        ui.label("to");
                        ui.add(egui::DragValue::new(hi).range(100..=599));
                    }
                    Assertion::ResponseTimeLessThan(ms) => {
                        ui.add(egui::DragValue::new(ms).suffix(" ms").range(1..=120_000));
                    }
                    Assertion::HeaderExists(name) => {
                        ui.add(
                            egui::TextEdit::singleline(name)
                                .hint_text("Header name")
                                .desired_width(180.0),
                        );
                    }
                    Assertion::HeaderEquals { name, expected } => {
                        ui.add(
                            egui::TextEdit::singleline(name)
                                .hint_text("Header")
                                .desired_width(130.0),
                        );
                        ui.label("==");
                        ui.add(
                            egui::TextEdit::singleline(expected)
                                .hint_text("Value")
                                .desired_width(160.0),
                        );
                    }
                    Assertion::BodyContains(s)
                    | Assertion::BodyNotContains(s)
                    | Assertion::BodyMatchesRegex(s) => {
                        ui.add(
                            egui::TextEdit::singleline(s)
                                .font(egui::TextStyle::Monospace)
                                .desired_width(260.0),
                        );
                    }
                    Assertion::JsonPathEquals { path, expected } => {
                        ui.add(
                            egui::TextEdit::singleline(path)
                                .font(egui::TextStyle::Monospace)
                                .hint_text("data.id")
                                .desired_width(160.0),
                        );
                        ui.label("==");
                        ui.add(
                            egui::TextEdit::singleline(expected)
                                .font(egui::TextStyle::Monospace)
                                .hint_text("expected")
                                .desired_width(140.0),
                        );
                    }
                }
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
    if let Some(idx) = remove_idx {
        rules.remove(idx);
    }

    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        if ui.small_button("+ Status == 200").clicked() {
            rules.push(AssertionRule::new(Assertion::StatusEquals(200)));
        }
        if ui.small_button("+ Time < 1000 ms").clicked() {
            rules.push(AssertionRule::new(Assertion::ResponseTimeLessThan(1000)));
        }
        if ui.small_button("+ Body Contains").clicked() {
            rules.push(AssertionRule::new(Assertion::BodyContains(String::new())));
        }
        if ui.small_button("+ JSON Path").clicked() {
            rules.push(AssertionRule::new(Assertion::JsonPathEquals {
                path: "data".to_string(),
                expected: String::new(),
            }));
        }
        if ui.small_button("+ Header Exists").clicked() {
            rules.push(AssertionRule::new(Assertion::HeaderExists(
                "content-type".to_string(),
            )));
        }
    });
}

fn render_settings_tab(
    ui: &mut Ui,
    req: &mut crate::core::request::ApiRequest,
    palette: ThemePalette,
) {
    let s = &mut req.settings;

    ui.label(
        RichText::new("Description / Documentation")
            .size(12.0)
            .color(palette.text_secondary),
    );
    ui.add(
        egui::TextEdit::multiline(&mut req.description)
            .desired_rows(3)
            .desired_width(f32::INFINITY)
            .hint_text("Document expected payloads, auth scopes, or notes..."),
    );

    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.label("Timeout override (ms):");
        let mut custom_to = s.timeout_ms.is_some();
        if ui.checkbox(&mut custom_to, "Custom").changed() {
            s.timeout_ms = if custom_to { Some(15_000) } else { None };
        }
        if let Some(ref mut ms) = s.timeout_ms {
            ui.add(egui::DragValue::new(ms).range(100..=300_000).suffix(" ms"));
        }
    });

    ui.add_space(6.0);
    let mut follow = s.follow_redirects.unwrap_or(true);
    if ui.checkbox(&mut follow, "Follow HTTP redirects").changed() {
        s.follow_redirects = Some(follow);
    }
    let mut verify = s.verify_tls.unwrap_or(true);
    if ui
        .checkbox(&mut verify, "Verify TLS certificates (recommended)")
        .changed()
    {
        s.verify_tls = Some(verify);
    }
    if !verify {
        egui::Frame::NONE
            .fill(palette.warning_soft)
            .stroke(Stroke::new(1.0_f32, palette.warning))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.label(
                    RichText::new("Warning: Disabling TLS verification exposes requests to interception. Use only for local self-signed dev servers.")
                        .size(11.5)
                        .color(palette.warning),
                );
            });
    }
    ui.checkbox(&mut s.send_cookies, "Enable cookie jar for this request");
}
