use egui::{Color32, CornerRadius, FontId, Margin, Stroke, Style, Visuals};

use crate::core::request::HttpMethod;
use crate::settings::ThemeMode;

/// Design tokens for Ruvia.
/// Two curated monochrome-first themes: "Obsidian & Chalk" (Dark) and "Crisp Paper" (Light).
#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    pub is_dark: bool,
    pub bg_rail: Color32,
    pub bg_canvas: Color32,
    pub bg_surface: Color32,
    pub bg_hover: Color32,
    pub border_subtle: Color32,
    pub border_strong: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_fg: Color32,
    pub accent_soft: Color32,
    pub success: Color32,
    pub success_soft: Color32,
    pub warning: Color32,
    pub warning_soft: Color32,
    pub danger: Color32,
    pub danger_soft: Color32,
    pub info: Color32,
    pub syntax_key: Color32,
    pub syntax_string: Color32,
    pub syntax_number: Color32,
    pub syntax_bool: Color32,
    pub syntax_punct: Color32,
}

impl ThemePalette {
    /// Monochrome-first "Obsidian & Chalk" dark theme matching the Ruvia brand artwork.
    pub const DARK: Self = Self {
        is_dark: true,
        bg_rail: Color32::from_rgb(0x0B, 0x0B, 0x0D),
        bg_canvas: Color32::from_rgb(0x11, 0x11, 0x14),
        bg_surface: Color32::from_rgb(0x19, 0x19, 0x1E),
        bg_hover: Color32::from_rgb(0x25, 0x25, 0x2C),
        border_subtle: Color32::from_rgb(0x26, 0x26, 0x2E),
        border_strong: Color32::from_rgb(0x3D, 0x3D, 0x48),
        text_primary: Color32::from_rgb(0xEC, 0xEC, 0xEF),
        text_secondary: Color32::from_rgb(0xA1, 0xA1, 0xAE),
        text_muted: Color32::from_rgb(0x72, 0x72, 0x7F),
        accent: Color32::from_rgb(0xE4, 0xE4, 0xEA),
        accent_hover: Color32::from_rgb(0xF4, 0xF4, 0xF7),
        accent_fg: Color32::from_rgb(0x0E, 0x0E, 0x11),
        accent_soft: Color32::from_rgb(0x25, 0x25, 0x2D),
        success: Color32::from_rgb(0x4A, 0xDE, 0x80),
        success_soft: Color32::from_rgb(0x14, 0x29, 0x1E),
        warning: Color32::from_rgb(0xFB, 0xBF, 0x24),
        warning_soft: Color32::from_rgb(0x2B, 0x23, 0x12),
        danger: Color32::from_rgb(0xF8, 0x71, 0x71),
        danger_soft: Color32::from_rgb(0x2E, 0x16, 0x1A),
        info: Color32::from_rgb(0x93, 0xC5, 0xFD),
        syntax_key: Color32::from_rgb(0xD4, 0xD4, 0xE0),
        syntax_string: Color32::from_rgb(0x86, 0xEF, 0xAC),
        syntax_number: Color32::from_rgb(0xFD, 0xC7, 0x76),
        syntax_bool: Color32::from_rgb(0xC4, 0xB5, 0xFD),
        syntax_punct: Color32::from_rgb(0x7D, 0x7D, 0x8A),
    };

    /// Cohesive "Crisp Paper" monochrome light theme.
    pub const LIGHT: Self = Self {
        is_dark: false,
        bg_rail: Color32::from_rgb(0xF3, 0xF3, 0xF6),
        bg_canvas: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        bg_surface: Color32::from_rgb(0xF7, 0xF7, 0xFA),
        bg_hover: Color32::from_rgb(0xE5, 0xE5, 0xEC),
        border_subtle: Color32::from_rgb(0xDF, 0xDF, 0xE7),
        border_strong: Color32::from_rgb(0xBE, 0xBE, 0xCB),
        text_primary: Color32::from_rgb(0x12, 0x12, 0x16),
        text_secondary: Color32::from_rgb(0x4E, 0x4E, 0x5A),
        text_muted: Color32::from_rgb(0x74, 0x74, 0x84),
        accent: Color32::from_rgb(0x18, 0x18, 0x1D),
        accent_hover: Color32::from_rgb(0x2C, 0x2C, 0x36),
        accent_fg: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        accent_soft: Color32::from_rgb(0xE6, 0xE6, 0xEE),
        success: Color32::from_rgb(0x16, 0x80, 0x4B),
        success_soft: Color32::from_rgb(0xE6, 0xF5, 0xED),
        warning: Color32::from_rgb(0x9A, 0x5B, 0x04),
        warning_soft: Color32::from_rgb(0xFD, 0xF3, 0xDF),
        danger: Color32::from_rgb(0xC9, 0x2A, 0x38),
        danger_soft: Color32::from_rgb(0xFC, 0xE9, 0xEB),
        info: Color32::from_rgb(0x1D, 0x4E, 0xD8),
        syntax_key: Color32::from_rgb(0x1E, 0x1E, 0x26),
        syntax_string: Color32::from_rgb(0x14, 0x73, 0x44),
        syntax_number: Color32::from_rgb(0x9C, 0x54, 0x06),
        syntax_bool: Color32::from_rgb(0x5B, 0x21, 0xB6),
        syntax_punct: Color32::from_rgb(0x6B, 0x6B, 0x7A),
    };

    pub fn resolve(mode: ThemeMode, ctx: &egui::Context) -> Self {
        match mode {
            ThemeMode::Dark => Self::DARK,
            ThemeMode::Light => Self::LIGHT,
            ThemeMode::System => match ctx.system_theme() {
                Some(egui::Theme::Light) => Self::LIGHT,
                _ => Self::DARK,
            },
        }
    }

    pub fn method_color(self, method: &HttpMethod) -> Color32 {
        match method {
            HttpMethod::Get => self.success,
            HttpMethod::Post => self.info,
            HttpMethod::Put => self.warning,
            HttpMethod::Patch => {
                if self.is_dark {
                    Color32::from_rgb(0xC4, 0xB5, 0xFD)
                } else {
                    Color32::from_rgb(0x6D, 0x28, 0xD9)
                }
            }
            HttpMethod::Delete => self.danger,
            HttpMethod::Head | HttpMethod::Options => self.text_secondary,
            HttpMethod::Custom(_) => self.text_secondary,
        }
    }

    pub fn method_soft_bg(self, method: &HttpMethod) -> Color32 {
        let c = self.method_color(method);
        if self.is_dark {
            c.linear_multiply(0.16)
        } else {
            Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 26)
        }
    }

    pub fn status_colors(self, code: u16) -> (Color32, Color32) {
        if (200..300).contains(&code) {
            (self.success, self.success_soft)
        } else if (300..400).contains(&code) {
            (self.warning, self.warning_soft)
        } else {
            (self.danger, self.danger_soft)
        }
    }

    /// Centralized high-contrast interaction state styles for sidebar rows and collection items.
    pub fn row_style(self, state: RowVisualState) -> RowStateStyle {
        if self.is_dark {
            match state {
                RowVisualState::Normal => RowStateStyle {
                    fill: Color32::TRANSPARENT,
                    stroke: Stroke::NONE,
                    text: Color32::from_rgb(0xD0, 0xD0, 0xD8),
                    secondary_text: Color32::from_rgb(0x8E, 0x8E, 0x9B),
                },
                RowVisualState::Hovered => RowStateStyle {
                    fill: Color32::from_rgb(0x24, 0x24, 0x2B),
                    stroke: Stroke::new(1.0_f32, Color32::from_rgb(0x3E, 0x3E, 0x49)),
                    text: Color32::from_rgb(0xF4, 0xF4, 0xF7),
                    secondary_text: Color32::from_rgb(0xB8, 0xB8, 0xC4),
                },
                RowVisualState::Selected => RowStateStyle {
                    fill: Color32::from_rgb(0x2D, 0x2D, 0x36),
                    stroke: Stroke::new(1.0_f32, Color32::from_rgb(0xD4, 0xD4, 0xDC)),
                    text: Color32::from_rgb(0xFF, 0xFF, 0xFF),
                    secondary_text: Color32::from_rgb(0xC8, 0xC8, 0xD4),
                },
                RowVisualState::SelectedHovered => RowStateStyle {
                    fill: Color32::from_rgb(0x35, 0x35, 0x40),
                    stroke: Stroke::new(1.0_f32, Color32::from_rgb(0xEC, 0xEC, 0xEF)),
                    text: Color32::from_rgb(0xFF, 0xFF, 0xFF),
                    secondary_text: Color32::from_rgb(0xD8, 0xD8, 0xE2),
                },
                RowVisualState::Focused => RowStateStyle {
                    fill: Color32::from_rgb(0x1E, 0x1E, 0x25),
                    stroke: Stroke::new(1.5_f32, self.accent),
                    text: Color32::from_rgb(0xF4, 0xF4, 0xF7),
                    secondary_text: Color32::from_rgb(0xB8, 0xB8, 0xC4),
                },
                RowVisualState::DragSource => RowStateStyle {
                    fill: Color32::from_rgb(0x15, 0x15, 0x1A),
                    stroke: Stroke::new(1.0_f32, Color32::from_rgb(0x5A, 0x5A, 0x68)),
                    text: Color32::from_rgb(0x85, 0x85, 0x94),
                    secondary_text: Color32::from_rgb(0x6B, 0x6B, 0x78),
                },
                RowVisualState::ValidDropTarget => RowStateStyle {
                    fill: Color32::from_rgb(0x13, 0x2B, 0x20),
                    stroke: Stroke::new(1.5_f32, self.success),
                    text: Color32::from_rgb(0xE8, 0xFD, 0xF1),
                    secondary_text: Color32::from_rgb(0x9E, 0xE6, 0xBC),
                },
                RowVisualState::InvalidDropTarget => RowStateStyle {
                    fill: Color32::from_rgb(0x33, 0x17, 0x1B),
                    stroke: Stroke::new(1.5_f32, self.danger),
                    text: Color32::from_rgb(0xFE, 0xEC, 0xEE),
                    secondary_text: Color32::from_rgb(0xF2, 0xA7, 0xAE),
                },
                RowVisualState::Disabled => RowStateStyle {
                    fill: Color32::TRANSPARENT,
                    stroke: Stroke::NONE,
                    text: self.text_muted,
                    secondary_text: self.text_muted,
                },
            }
        } else {
            match state {
                RowVisualState::Normal => RowStateStyle {
                    fill: Color32::TRANSPARENT,
                    stroke: Stroke::NONE,
                    text: Color32::from_rgb(0x1C, 0x1C, 0x22),
                    secondary_text: Color32::from_rgb(0x4E, 0x4E, 0x5A),
                },
                RowVisualState::Hovered => RowStateStyle {
                    fill: Color32::from_rgb(0xDF, 0xDF, 0xE7),
                    stroke: Stroke::new(1.0_f32, Color32::from_rgb(0xB4, 0xB4, 0xC2)),
                    text: Color32::from_rgb(0x0E, 0x0E, 0x12),
                    secondary_text: Color32::from_rgb(0x3A, 0x3A, 0x46),
                },
                RowVisualState::Selected => RowStateStyle {
                    fill: Color32::from_rgb(0xD2, 0xD2, 0xDC),
                    stroke: Stroke::new(1.0_f32, Color32::from_rgb(0x18, 0x18, 0x1D)),
                    text: Color32::from_rgb(0x0A, 0x0A, 0x0E),
                    secondary_text: Color32::from_rgb(0x2E, 0x2E, 0x38),
                },
                RowVisualState::SelectedHovered => RowStateStyle {
                    fill: Color32::from_rgb(0xC4, 0xC4, 0xD0),
                    stroke: Stroke::new(1.0_f32, Color32::from_rgb(0x12, 0x12, 0x16)),
                    text: Color32::from_rgb(0x0A, 0x0A, 0x0E),
                    secondary_text: Color32::from_rgb(0x22, 0x22, 0x2A),
                },
                RowVisualState::Focused => RowStateStyle {
                    fill: Color32::from_rgb(0xE8, 0xE8, 0xEF),
                    stroke: Stroke::new(1.5_f32, self.accent),
                    text: Color32::from_rgb(0x0E, 0x0E, 0x12),
                    secondary_text: Color32::from_rgb(0x3A, 0x3A, 0x46),
                },
                RowVisualState::DragSource => RowStateStyle {
                    fill: Color32::from_rgb(0xEC, 0xEC, 0xF2),
                    stroke: Stroke::new(1.0_f32, Color32::from_rgb(0x70, 0x70, 0x80)),
                    text: Color32::from_rgb(0x52, 0x52, 0x60),
                    secondary_text: Color32::from_rgb(0x64, 0x64, 0x72),
                },
                RowVisualState::ValidDropTarget => RowStateStyle {
                    fill: Color32::from_rgb(0xD7, 0xF1, 0xE4),
                    stroke: Stroke::new(1.5_f32, self.success),
                    text: Color32::from_rgb(0x0B, 0x3D, 0x24),
                    secondary_text: Color32::from_rgb(0x1A, 0x5C, 0x3B),
                },
                RowVisualState::InvalidDropTarget => RowStateStyle {
                    fill: Color32::from_rgb(0xFA, 0xDD, 0xE0),
                    stroke: Stroke::new(1.5_f32, self.danger),
                    text: Color32::from_rgb(0x59, 0x12, 0x19),
                    secondary_text: Color32::from_rgb(0x7E, 0x22, 0x2B),
                },
                RowVisualState::Disabled => RowStateStyle {
                    fill: Color32::TRANSPARENT,
                    stroke: Stroke::NONE,
                    text: self.text_muted,
                    secondary_text: self.text_muted,
                },
            }
        }
    }

    /// Apply this palette to the egui Context styling.
    pub fn apply(self, ctx: &egui::Context) {
        let mut visuals = if self.is_dark {
            Visuals::dark()
        } else {
            Visuals::light()
        };

        visuals.panel_fill = self.bg_canvas;
        visuals.window_fill = self.bg_surface;
        visuals.faint_bg_color = self.bg_surface;
        visuals.extreme_bg_color = if self.is_dark {
            Color32::from_rgb(0x0B, 0x0E, 0x13)
        } else {
            Color32::from_rgb(0xF5, 0xF7, 0xFA)
        };
        visuals.code_bg_color = self.bg_surface;
        visuals.window_stroke = Stroke::new(1.0_f32, self.border_strong);
        visuals.window_corner_radius = CornerRadius::same(8);
        visuals.menu_corner_radius = CornerRadius::same(6);
        visuals.override_text_color = Some(self.text_primary);
        visuals.selection.bg_fill = self.accent_soft;
        visuals.selection.stroke = Stroke::new(1.0_f32, self.accent);
        visuals.hyperlink_color = self.accent;
        visuals.warn_fg_color = self.warning;
        visuals.error_fg_color = self.danger;

        // Subtle offset window shadow
        visuals.window_shadow = egui::Shadow {
            offset: [0, 8],
            blur: 24,
            spread: 0,
            color: if self.is_dark {
                Color32::from_black_alpha(120)
            } else {
                Color32::from_black_alpha(28)
            },
        };
        visuals.popup_shadow = egui::Shadow {
            offset: [0, 4],
            blur: 14,
            spread: 0,
            color: if self.is_dark {
                Color32::from_black_alpha(95)
            } else {
                Color32::from_black_alpha(22)
            },
        };

        let cr = CornerRadius::same(6);
        visuals.widgets.noninteractive.bg_fill = self.bg_canvas;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, self.border_subtle);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, self.text_secondary);
        visuals.widgets.noninteractive.corner_radius = cr;

        visuals.widgets.inactive.bg_fill = self.bg_surface;
        visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, self.border_subtle);
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, self.text_primary);
        visuals.widgets.inactive.corner_radius = cr;

        visuals.widgets.hovered.bg_fill = self.bg_hover;
        visuals.widgets.hovered.weak_bg_fill = self.bg_hover;
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, self.border_strong);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, self.text_primary);
        visuals.widgets.hovered.corner_radius = cr;

        visuals.widgets.active.bg_fill = self.accent_soft;
        visuals.widgets.active.weak_bg_fill = self.accent_soft;
        visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, self.accent);
        visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, self.text_primary);
        visuals.widgets.active.corner_radius = cr;

        visuals.widgets.open.bg_fill = self.bg_hover;
        visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, self.border_strong);
        visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, self.text_primary);
        visuals.widgets.open.corner_radius = cr;

        let mut style = Style {
            visuals,
            ..Default::default()
        };

        style.spacing.item_spacing = egui::vec2(6.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.window_margin = Margin::same(16);
        style.spacing.menu_margin = Margin::same(6);
        style.spacing.indent = 16.0;
        style.spacing.interact_size = egui::vec2(36.0, 26.0);
        style.spacing.scroll.bar_width = 7.0;
        style.spacing.scroll.floating = true;

        style.text_styles.insert(
            egui::TextStyle::Heading,
            FontId::new(16.0, egui::FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Body,
            FontId::new(13.0, egui::FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Button,
            FontId::new(12.5, egui::FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Small,
            FontId::new(11.0, egui::FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Monospace,
            FontId::new(12.5, egui::FontFamily::Monospace),
        );

        ctx.set_style(style);
    }
}

/// Interactive visual states for sidebar rows, folders, and collection items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowVisualState {
    Normal,
    Hovered,
    Selected,
    SelectedHovered,
    Focused,
    DragSource,
    ValidDropTarget,
    InvalidDropTarget,
    Disabled,
}

/// Resolved background, border, and foreground colors for a `RowVisualState`.
#[derive(Debug, Clone, Copy)]
pub struct RowStateStyle {
    pub fill: Color32,
    pub stroke: Stroke,
    pub text: Color32,
    pub secondary_text: Color32,
}

/// Compute WCAG relative luminance for an sRGB color (0.0 = black, 1.0 = white).
pub fn relative_luminance(c: Color32) -> f32 {
    let channel = |v: u8| -> f32 {
        let s = v as f32 / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
}

/// Compute WCAG contrast ratio between two opaque colors (range 1.0..=21.0).
pub fn contrast_ratio(fg: Color32, bg: Color32) -> f32 {
    let l1 = relative_luminance(fg);
    let l2 = relative_luminance(bg);
    let (hi, lo) = if l1 > l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}
