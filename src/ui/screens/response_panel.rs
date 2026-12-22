use egui::{vec2, Align, Color32, CornerRadius, Layout, RichText, Stroke, Ui};
use serde_json::Value;

use crate::app::state::{ResponseSubTab, ToastKind};
use crate::app::AppController;
use crate::core::import_export::curl::generate_curl;
use crate::core::response::{format_size, ApiResponse, ResponseContentKind};
use crate::ui::branding;
use crate::ui::icons::{self, Icon};
use crate::ui::syntax::highlight_json_job;
use crate::ui::theme::ThemePalette;

pub fn render_response_panel(ui: &mut Ui, app: &mut AppController, palette: ThemePalette) {
    let mut copy_body: Option<String> = None;
    let mut copy_curl: Option<String> = None;
    let mut save_bytes: Option<Vec<u8>> = None;
    let mut cancel_req = false;

    let Some(tab) = app.tabs.get_mut(app.active_tab_index) else {
        return;
    };

    if tab.is_loading {
        let elapsed = tab.started_at.map(|t| t.elapsed().as_millis()).unwrap_or(0);
        ui.ctx().request_repaint();
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.35);
            ui.spinner();
            ui.add_space(10.0);
            ui.label(
                RichText::new(format!("Waiting for response... {elapsed} ms"))
                    .monospace()
                    .color(palette.text_secondary),
            );
            ui.add_space(10.0);
            if ui
                .button(RichText::new("Cancel Request").color(palette.danger))
                .clicked()
            {
                cancel_req = true;
            }
        });
    } else if let Some(ref err) = tab.last_error {
        ui.vertical(|ui| {
            ui.add_space(12.0);
            egui::Frame::NONE
                .fill(palette.danger_soft)
                .stroke(Stroke::new(1.0_f32, palette.danger))
                .corner_radius(CornerRadius::same(7))
                .inner_margin(egui::Margin::same(14))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        icons::inline(ui, Icon::Warning, 16.0, palette.danger);
                        ui.label(
                            RichText::new("Request Failed")
                                .size(14.0)
                                .strong()
                                .color(palette.danger),
                        );
                    });
                    ui.add_space(6.0);
                    ui.label(RichText::new(err.user_message()).color(palette.text_primary));
                    ui.add_space(8.0);
                    if ui
                        .small_button(if tab.show_error_details {
                            "Hide diagnostics"
                        } else {
                            "Show technical diagnostics"
                        })
                        .clicked()
                    {
                        tab.show_error_details = !tab.show_error_details;
                    }
                    if tab.show_error_details {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(err.technical_details())
                                .size(11.0)
                                .monospace()
                                .color(palette.text_secondary),
                        );
                    }
                });
        });
    } else if let Some(ref resp) = tab.response {
        // Signature Move: Inline Response Telemetry Strip (wraps cleanly at narrow widths with zero overlap)
        let (status_fg, status_bg) = palette.status_colors(resp.status_code);
        let render_actions = |ui: &mut Ui,
                              copy_body: &mut Option<String>,
                              copy_curl: &mut Option<String>,
                              save_bytes: &mut Option<Vec<u8>>| {
            if icons::button(
                ui,
                Icon::Export,
                24.0,
                palette.text_secondary,
                palette.bg_hover,
                "Save response body to file",
            )
            .clicked()
            {
                *save_bytes = Some(resp.body_bytes.clone());
            }
            if icons::button(
                ui,
                Icon::Code,
                24.0,
                palette.text_secondary,
                palette.bg_hover,
                "Copy request as cURL",
            )
            .clicked()
            {
                *copy_curl = Some(generate_curl(&tab.request));
            }
            if icons::button(
                ui,
                Icon::Copy,
                24.0,
                palette.text_secondary,
                palette.bg_hover,
                "Copy response body",
            )
            .clicked()
            {
                *copy_body = Some(resp.body_text());
            }
        };
        let render_badges = |ui: &mut Ui| {
            egui::Frame::NONE
                .fill(status_bg)
                .stroke(Stroke::new(1.0_f32, status_fg.linear_multiply(0.45)))
                .corner_radius(CornerRadius::same(5))
                .inner_margin(egui::Margin::symmetric(8, 3))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(format!("{} {}", resp.status_code, resp.status_text))
                            .monospace()
                            .strong()
                            .size(12.0)
                            .color(status_fg),
                    );
                });

            ui.label(
                RichText::new(format!("{} ms", resp.duration_ms))
                    .monospace()
                    .size(12.0)
                    .color(palette.text_primary),
            );
            ui.label(
                RichText::new(format_size(resp.size_bytes))
                    .monospace()
                    .size(12.0)
                    .color(palette.text_secondary),
            );
            if resp.truncated {
                ui.label(RichText::new("Truncated").size(11.0).color(palette.warning));
            }
        };

        if ui.available_width() >= 340.0 {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                render_badges(ui);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    render_actions(ui, &mut copy_body, &mut copy_curl, &mut save_bytes);
                });
            });
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                render_badges(ui);
            });
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                render_actions(ui, &mut copy_body, &mut copy_curl, &mut save_bytes);
            });
        }

        // Restrained 2px inline duration bar (capped smoothly at 3000 ms visual scale)
        let (bar_rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), 2.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(bar_rect, CornerRadius::same(1), palette.border_subtle);
        let frac = (resp.duration_ms as f32 / 3000.0).clamp(0.03, 1.0);
        let fill_rect = egui::Rect::from_min_size(bar_rect.min, vec2(bar_rect.width() * frac, 2.0));
        ui.painter()
            .rect_filled(fill_rect, CornerRadius::same(1), status_fg);

        ui.add_space(6.0);

        // Response sub-tabs
        let passed = resp.assertion_results.iter().filter(|a| a.passed).count();
        let total_tests = resp.assertion_results.len();
        let tests_label = if total_tests > 0 {
            format!("Tests ({passed}/{total_tests})")
        } else {
            "Tests".to_string()
        };

        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (sub, lbl) in [
                (ResponseSubTab::Pretty, "Pretty".to_string()),
                (ResponseSubTab::Tree, "Tree".to_string()),
                (ResponseSubTab::Raw, "Raw".to_string()),
                (ResponseSubTab::Preview, "Preview".to_string()),
                (
                    ResponseSubTab::Headers,
                    format!("Headers ({})", resp.headers.len()),
                ),
                (
                    ResponseSubTab::Cookies,
                    format!("Cookies ({})", resp.cookies.len()),
                ),
                (ResponseSubTab::Tests, tests_label),
            ] {
                let active = tab.response_sub_tab == sub;
                if ui
                    .add(
                        egui::Button::new(RichText::new(lbl).size(11.5).color(if active {
                            palette.accent
                        } else {
                            palette.text_secondary
                        }))
                        .fill(if active {
                            palette.accent_soft
                        } else {
                            Color32::TRANSPARENT
                        })
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(5)),
                    )
                    .clicked()
                {
                    tab.response_sub_tab = sub;
                }
            }
        });

        ui.separator();

        // Inline search bar for body views
        if matches!(
            tab.response_sub_tab,
            ResponseSubTab::Pretty | ResponseSubTab::Raw
        ) {
            ui.horizontal(|ui| {
                let search_w = (ui.available_width() - 96.0).clamp(80.0, 220.0);
                ui.add(
                    egui::TextEdit::singleline(&mut tab.response_search)
                        .hint_text("Search response (Ctrl+F)...")
                        .desired_width(search_w),
                );
                if !tab.response_search.is_empty() {
                    let source = tab.cached_pretty_json.as_deref().unwrap_or("");
                    let (_, hits) = if !source.is_empty() {
                        ApiResponse::search_lines(source, &tab.response_search)
                    } else {
                        ApiResponse::search_lines(&resp.body_text(), &tab.response_search)
                    };
                    ui.label(
                        RichText::new(format!("{hits} match(es)"))
                            .size(11.0)
                            .monospace()
                            .color(if hits > 0 {
                                palette.success
                            } else {
                                palette.text_muted
                            }),
                    );
                    if ui.small_button("Clear").clicked() {
                        tab.response_search.clear();
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.checkbox(&mut tab.wrap_response, "Wrap");
                });
            });
            ui.add_space(4.0);
        }

        match tab.response_sub_tab {
            ResponseSubTab::Pretty => {
                let text = tab
                    .cached_pretty_json
                    .clone()
                    .unwrap_or_else(|| resp.body_text());
                let is_json = resp.detect_content_kind() == ResponseContentKind::Json;
                let wrap = tab.wrap_response;
                let search_q = tab.response_search.clone();

                egui::ScrollArea::both()
                    .id_salt(("resp_pretty", &tab.tab_id))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if !search_q.trim().is_empty() {
                            let (lines, _) = ApiResponse::search_lines(&text, &search_q);
                            let all_lines: Vec<&str> = text.lines().collect();
                            for line_idx in lines.iter().take(200) {
                                if let Some(l) = all_lines.get(*line_idx) {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!("{:>4}", line_idx + 1))
                                                .monospace()
                                                .size(11.0)
                                                .color(palette.text_muted),
                                        );
                                        ui.label(
                                            RichText::new(*l)
                                                .monospace()
                                                .size(12.0)
                                                .color(palette.warning),
                                        );
                                    });
                                }
                            }
                        } else {
                            let mut display = text;
                            let mut layouter = |ui: &Ui, s: &str, wrap_w: f32| {
                                let mut job = if is_json {
                                    highlight_json_job(s, palette, ui)
                                } else {
                                    egui::text::LayoutJob::simple(
                                        s.to_string(),
                                        egui::TextStyle::Monospace.resolve(ui.style()),
                                        palette.text_primary,
                                        wrap_w,
                                    )
                                };
                                job.wrap.max_width = if wrap { wrap_w } else { f32::INFINITY };
                                ui.fonts(|f| f.layout_job(job))
                            };
                            ui.add(
                                egui::TextEdit::multiline(&mut display)
                                    .font(egui::TextStyle::Monospace)
                                    .frame(false)
                                    .desired_width(if wrap {
                                        ui.available_width()
                                    } else {
                                        f32::INFINITY
                                    })
                                    .interactive(true)
                                    .layouter(&mut layouter),
                            );
                        }
                    });
            }
            ResponseSubTab::Raw => {
                let mut raw = resp.body_text();
                let wrap = tab.wrap_response;
                egui::ScrollArea::both()
                    .id_salt(("resp_raw", &tab.tab_id))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut raw)
                                .font(egui::TextStyle::Monospace)
                                .frame(false)
                                .desired_width(if wrap {
                                    ui.available_width()
                                } else {
                                    f32::INFINITY
                                }),
                        );
                    });
            }
            ResponseSubTab::Tree => {
                egui::ScrollArea::vertical()
                    .id_salt(("resp_tree", &tab.tab_id))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if let Ok(val) = serde_json::from_slice::<Value>(&resp.body_bytes) {
                            render_json_tree(ui, "root", "$", &val, palette, &mut copy_body);
                        } else {
                            ui.label(
                                RichText::new("Response body is not valid JSON.")
                                    .color(palette.text_secondary),
                            );
                        }
                    });
            }
            ResponseSubTab::Preview => {
                egui::ScrollArea::vertical()
                    .id_salt(("resp_preview", &tab.tab_id))
                    .auto_shrink([false, false])
                    .show(ui, |ui| match resp.detect_content_kind() {
                        ResponseContentKind::Image => {
                            let uri = format!(
                                "bytes://resp_{}_{}.png",
                                tab.tab_id,
                                resp.timestamp.timestamp_millis()
                            );
                            ui.ctx().include_bytes(uri.clone(), resp.body_bytes.clone());
                            ui.add(
                                egui::Image::from_uri(uri)
                                    .max_size(vec2(ui.available_width(), 500.0)),
                            );
                        }
                        ResponseContentKind::Html => {
                            ui.label(
                                RichText::new("HTML execution is disabled for security. Showing safe source preview:")
                                    .size(11.5)
                                    .color(palette.warning),
                            );
                            ui.add_space(6.0);
                            let mut text = resp.body_text();
                            ui.add(
                                egui::TextEdit::multiline(&mut text)
                                    .font(egui::TextStyle::Monospace)
                                    .frame(false)
                                    .desired_width(f32::INFINITY),
                            );
                        }
                        ResponseContentKind::Binary => {
                            ui.label(format!(
                                "Binary payload ({}, {}). Use the export icon above to save to disk.",
                                resp.content_type,
                                format_size(resp.size_bytes)
                            ));
                        }
                        _ => {
                            ui.label(
                                RichText::new(resp.body_text())
                                    .monospace()
                                    .color(palette.text_primary),
                            );
                        }
                    });
            }
            ResponseSubTab::Headers => {
                egui::ScrollArea::vertical()
                    .id_salt(("resp_headers", &tab.tab_id))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Grid::new("resp_headers_grid")
                            .num_columns(2)
                            .striped(true)
                            .spacing([14.0, 6.0])
                            .show(ui, |ui| {
                                for (k, v) in &resp.headers {
                                    ui.label(
                                        RichText::new(k)
                                            .monospace()
                                            .strong()
                                            .color(palette.syntax_key),
                                    );
                                    ui.label(
                                        RichText::new(v).monospace().color(palette.text_primary),
                                    );
                                    ui.end_row();
                                }
                            });
                        if !resp.redirect_chain.is_empty() {
                            ui.add_space(12.0);
                            ui.label(
                                RichText::new("Redirects")
                                    .strong()
                                    .color(palette.text_secondary),
                            );
                            for hop in &resp.redirect_chain {
                                ui.label(
                                    RichText::new(hop)
                                        .monospace()
                                        .size(11.5)
                                        .color(palette.text_muted),
                                );
                            }
                        }
                    });
            }
            ResponseSubTab::Cookies => {
                egui::ScrollArea::vertical()
                    .id_salt(("resp_cookies", &tab.tab_id))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if resp.cookies.is_empty() {
                            ui.label(
                                RichText::new("No Set-Cookie headers returned.")
                                    .color(palette.text_secondary),
                            );
                        } else {
                            egui::Grid::new("resp_cookies_grid")
                                .num_columns(4)
                                .striped(true)
                                .spacing([12.0, 6.0])
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("NAME").size(10.5).color(palette.text_muted),
                                    );
                                    ui.label(
                                        RichText::new("VALUE").size(10.5).color(palette.text_muted),
                                    );
                                    ui.label(
                                        RichText::new("DOMAIN / PATH")
                                            .size(10.5)
                                            .color(palette.text_muted),
                                    );
                                    ui.label(
                                        RichText::new("FLAGS").size(10.5).color(palette.text_muted),
                                    );
                                    ui.end_row();
                                    for c in &resp.cookies {
                                        ui.label(RichText::new(&c.name).monospace().strong());
                                        ui.label(RichText::new(&c.value).monospace());
                                        ui.label(
                                            RichText::new(format!(
                                                "{} {}",
                                                c.domain.as_deref().unwrap_or("-"),
                                                c.path.as_deref().unwrap_or("/")
                                            ))
                                            .size(11.5)
                                            .color(palette.text_secondary),
                                        );
                                        let mut flags = Vec::new();
                                        if c.http_only {
                                            flags.push("HttpOnly");
                                        }
                                        if c.secure {
                                            flags.push("Secure");
                                        }
                                        ui.label(RichText::new(flags.join(", ")).size(11.0));
                                        ui.end_row();
                                    }
                                });
                        }
                    });
            }
            ResponseSubTab::Tests => {
                egui::ScrollArea::vertical()
                    .id_salt(("resp_tests", &tab.tab_id))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if resp.assertion_results.is_empty() {
                            ui.label(
                                RichText::new("No assertions configured. Add rules in the request's Tests tab.")
                                    .color(palette.text_secondary),
                            );
                        } else {
                            for res in &resp.assertion_results {
                                ui.horizontal(|ui| {
                                    let (col, badge) = if res.passed {
                                        (palette.success, "PASS")
                                    } else {
                                        (palette.danger, "FAIL")
                                    };
                                    ui.label(
                                        RichText::new(badge)
                                            .monospace()
                                            .strong()
                                            .size(11.0)
                                            .color(col),
                                    );
                                    ui.label(RichText::new(&res.label).strong());
                                    ui.label(
                                        RichText::new(&res.message)
                                            .size(11.5)
                                            .color(palette.text_secondary),
                                    );
                                });
                            }
                        }
                    });
            }
        }
    } else {
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.24).max(16.0));
            egui::Frame::NONE
                .fill(Color32::WHITE)
                .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.add(
                        egui::Image::from_uri(branding::LOGO_URI)
                            .fit_to_exact_size(vec2(180.0, 120.0)),
                    );
                });
            ui.add_space(12.0);
            ui.label(
                RichText::new("Ready to send")
                    .size(14.0)
                    .color(palette.text_primary),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new("Enter a URL and press Send (Ctrl+Enter) to inspect the response.")
                    .size(12.0)
                    .color(palette.text_secondary),
            );
        });
    }

    if cancel_req {
        app.cancel_active_request();
    }
    if let Some(text) = copy_body {
        ui.ctx().copy_text(text);
        app.toast("Copied to clipboard", ToastKind::Success);
    }
    if let Some(curl_text) = copy_curl {
        ui.ctx().copy_text(curl_text);
        app.toast("Copied cURL command", ToastKind::Success);
    }
    if let Some(bytes) = save_bytes {
        if let Some(path) = rfd::FileDialog::new()
            .set_file_name("response.txt")
            .save_file()
        {
            match std::fs::write(&path, &bytes) {
                Ok(()) => app.toast(
                    format!("Saved response to {}", path.display()),
                    ToastKind::Success,
                ),
                Err(e) => app.toast(format!("Failed to save file: {e}"), ToastKind::Error),
            }
        }
    }
}

fn render_json_tree(
    ui: &mut Ui,
    key: &str,
    path: &str,
    value: &Value,
    palette: ThemePalette,
    copy_out: &mut Option<String>,
) {
    match value {
        Value::Object(map) => {
            egui::CollapsingHeader::new(
                RichText::new(format!("{key}  {{{}}}", map.len()))
                    .monospace()
                    .color(palette.syntax_key),
            )
            .id_salt(path)
            .default_open(path == "$")
            .show(ui, |ui| {
                for (k, v) in map {
                    render_json_tree(ui, k, &format!("{path}.{k}"), v, palette, copy_out);
                }
            });
        }
        Value::Array(arr) => {
            egui::CollapsingHeader::new(
                RichText::new(format!("{key}  [{}]", arr.len()))
                    .monospace()
                    .color(palette.syntax_key),
            )
            .id_salt(path)
            .default_open(arr.len() <= 5 && path == "$")
            .show(ui, |ui| {
                for (i, v) in arr.iter().enumerate() {
                    render_json_tree(
                        ui,
                        &format!("[{i}]"),
                        &format!("{path}[{i}]"),
                        v,
                        palette,
                        copy_out,
                    );
                }
            });
        }
        other => {
            let (val_str, col) = match other {
                Value::String(s) => (format!("\"{s}\""), palette.syntax_string),
                Value::Number(n) => (n.to_string(), palette.syntax_number),
                Value::Bool(b) => (b.to_string(), palette.syntax_bool),
                Value::Null => ("null".to_string(), palette.syntax_bool),
                _ => (other.to_string(), palette.text_primary),
            };
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{key}:"))
                        .monospace()
                        .color(palette.syntax_key),
                );
                let r = ui.add(
                    egui::Label::new(RichText::new(&val_str).monospace().color(col))
                        .sense(egui::Sense::click()),
                );
                r.context_menu(|ui| {
                    if ui.button("Copy value").clicked() {
                        *copy_out = Some(val_str.trim_matches('"').to_string());
                        ui.close_menu();
                    }
                    if ui.button("Copy JSON path").clicked() {
                        *copy_out = Some(path.to_string());
                        ui.close_menu();
                    }
                });
            });
        }
    }
}
