use egui::text::{LayoutJob, TextFormat};
use egui::{FontId, TextStyle, Ui};

use crate::config::SYNTAX_HIGHLIGHT_MAX_BYTES;
use crate::ui::theme::ThemePalette;

/// Build a syntax-highlighted `LayoutJob` for JSON text (bypassing >128 KB for 60 FPS).
pub fn highlight_json_job(text: &str, palette: ThemePalette, ui: &Ui) -> LayoutJob {
    let font_id: FontId = TextStyle::Monospace.resolve(ui.style());
    let mut job = LayoutJob::default();

    if text.len() > SYNTAX_HIGHLIGHT_MAX_BYTES {
        job.append(
            text,
            0.0,
            TextFormat {
                font_id,
                color: palette.text_primary,
                ..Default::default()
            },
        );
        return job;
    }

    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        let b = bytes[i];
        if b == b'"' {
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(len);
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            // Look ahead past whitespace to determine if this string is an object key.
            let mut j = i;
            while j < len && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let color = if j < len && bytes[j] == b':' {
                palette.syntax_key
            } else {
                palette.syntax_string
            };
            job.append(
                &text[start..i],
                0.0,
                TextFormat {
                    font_id: font_id.clone(),
                    color,
                    ..Default::default()
                },
            );
        } else if b == b'-' || b.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < len
                && (bytes[i].is_ascii_digit()
                    || matches!(bytes[i], b'.' | b'e' | b'E' | b'+' | b'-'))
            {
                i += 1;
            }
            job.append(
                &text[start..i],
                0.0,
                TextFormat {
                    font_id: font_id.clone(),
                    color: palette.syntax_number,
                    ..Default::default()
                },
            );
        } else if text[i..].starts_with("true") {
            job.append(
                "true",
                0.0,
                TextFormat {
                    font_id: font_id.clone(),
                    color: palette.syntax_bool,
                    ..Default::default()
                },
            );
            i += 4;
        } else if text[i..].starts_with("false") {
            job.append(
                "false",
                0.0,
                TextFormat {
                    font_id: font_id.clone(),
                    color: palette.syntax_bool,
                    ..Default::default()
                },
            );
            i += 5;
        } else if text[i..].starts_with("null") {
            job.append(
                "null",
                0.0,
                TextFormat {
                    font_id: font_id.clone(),
                    color: palette.syntax_bool,
                    ..Default::default()
                },
            );
            i += 4;
        } else if matches!(b, b'{' | b'}' | b'[' | b']' | b':' | b',') {
            job.append(
                &text[i..i + 1],
                0.0,
                TextFormat {
                    font_id: font_id.clone(),
                    color: palette.syntax_punct,
                    ..Default::default()
                },
            );
            i += 1;
        } else {
            let start = i;
            while i < len
                && !matches!(
                    bytes[i],
                    b'"' | b'{' | b'}' | b'[' | b']' | b':' | b',' | b'-'
                )
                && !bytes[i].is_ascii_digit()
                && !matches!(bytes[i], b't' | b'f' | b'n')
            {
                i += 1;
            }
            if i == start {
                let ch_len = text[i..].chars().next().map(char::len_utf8).unwrap_or(1);
                i += ch_len;
            }
            job.append(
                &text[start..i],
                0.0,
                TextFormat {
                    font_id: font_id.clone(),
                    color: palette.text_primary,
                    ..Default::default()
                },
            );
        }
    }

    job
}
