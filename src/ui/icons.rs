use std::f32::consts::PI;

use egui::{pos2, vec2, Color32, Painter, Rect, Response, Sense, Stroke, Ui};

/// Clean single-stroke geometric icons — zero emoji or Unicode icon substitutes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Logo,
    Send,
    Stop,
    Save,
    Plus,
    Close,
    Search,
    Folder,
    FolderOpen,
    Collection,
    Sun,
    Moon,
    Import,
    Export,
    Copy,
    Trash,
    Settings,
    Clock,
    Globe,
    Lock,
    Eye,
    EyeOff,
    ChevronRight,
    ChevronDown,
    Code,
    PlayAll,
    SplitH,
    SplitV,
    Check,
    Warning,
    Key,
    File,
    Star,
    StarFilled,
    Pin,
    PinFilled,
    Move,
    Grip,
    Info,
}

/// Paint an icon centered within `rect`.
pub fn paint(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let c = rect.center();
    let s = rect.width().min(rect.height()) * 0.5;
    let sw = (s * 0.22).clamp(1.2, 1.8);
    let st = Stroke::new(sw, color);

    match icon {
        Icon::Logo => {
            // Minimal geometric hexagon-bolt developer mark
            let pts = (0..6)
                .map(|i| {
                    let a = PI / 3.0 * i as f32 - PI / 6.0;
                    pos2(c.x + a.cos() * s * 0.85, c.y + a.sin() * s * 0.85)
                })
                .collect::<Vec<_>>();
            painter.add(egui::Shape::closed_line(pts, st));
            painter.line_segment([pos2(c.x - s * 0.28, c.y), pos2(c.x + s * 0.28, c.y)], st);
            painter.line_segment(
                [
                    pos2(c.x + s * 0.05, c.y - s * 0.26),
                    pos2(c.x + s * 0.30, c.y),
                ],
                st,
            );
            painter.line_segment(
                [
                    pos2(c.x + s * 0.05, c.y + s * 0.26),
                    pos2(c.x + s * 0.30, c.y),
                ],
                st,
            );
        }
        Icon::Send => {
            let pts = vec![
                pos2(c.x - s * 0.45, c.y - s * 0.65),
                pos2(c.x + s * 0.65, c.y),
                pos2(c.x - s * 0.45, c.y + s * 0.65),
            ];
            painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Icon::Stop => {
            let r = Rect::from_center_size(c, vec2(s * 1.15, s * 1.15));
            painter.rect_filled(r, egui::CornerRadius::same(2), color);
        }
        Icon::Save => {
            let r = Rect::from_center_size(c, vec2(s * 1.45, s * 1.45));
            painter.rect_stroke(r, egui::CornerRadius::same(2), st, egui::StrokeKind::Inside);
            let top = Rect::from_min_max(
                pos2(c.x - s * 0.35, r.top()),
                pos2(c.x + s * 0.35, r.top() + s * 0.48),
            );
            painter.rect_stroke(top, egui::CornerRadius::ZERO, st, egui::StrokeKind::Inside);
            let bot = Rect::from_min_max(
                pos2(c.x - s * 0.42, c.y + s * 0.15),
                pos2(c.x + s * 0.42, r.bottom()),
            );
            painter.rect_stroke(bot, egui::CornerRadius::ZERO, st, egui::StrokeKind::Inside);
        }
        Icon::Plus => {
            painter.line_segment([pos2(c.x - s * 0.62, c.y), pos2(c.x + s * 0.62, c.y)], st);
            painter.line_segment([pos2(c.x, c.y - s * 0.62), pos2(c.x, c.y + s * 0.62)], st);
        }
        Icon::Close => {
            let d = s * 0.52;
            painter.line_segment([pos2(c.x - d, c.y - d), pos2(c.x + d, c.y + d)], st);
            painter.line_segment([pos2(c.x + d, c.y - d), pos2(c.x - d, c.y + d)], st);
        }
        Icon::Search => {
            let center = pos2(c.x - s * 0.12, c.y - s * 0.12);
            painter.circle_stroke(center, s * 0.52, st);
            painter.line_segment(
                [
                    pos2(c.x + s * 0.25, c.y + s * 0.25),
                    pos2(c.x + s * 0.72, c.y + s * 0.72),
                ],
                st,
            );
        }
        Icon::Folder | Icon::FolderOpen => {
            let pts = vec![
                pos2(c.x - s * 0.75, c.y - s * 0.52),
                pos2(c.x - s * 0.15, c.y - s * 0.52),
                pos2(c.x + s * 0.05, c.y - s * 0.28),
                pos2(c.x + s * 0.75, c.y - s * 0.28),
                pos2(c.x + s * 0.75, c.y + s * 0.58),
                pos2(c.x - s * 0.75, c.y + s * 0.58),
            ];
            painter.add(egui::Shape::closed_line(pts, st));
            if icon == Icon::FolderOpen {
                painter.line_segment(
                    [
                        pos2(c.x - s * 0.72, c.y + s * 0.05),
                        pos2(c.x + s * 0.72, c.y + s * 0.05),
                    ],
                    st,
                );
            }
        }
        Icon::Collection => {
            let r1 = Rect::from_min_max(
                pos2(c.x - s * 0.65, c.y - s * 0.65),
                pos2(c.x + s * 0.65, c.y - s * 0.18),
            );
            let r2 = Rect::from_min_max(
                pos2(c.x - s * 0.65, c.y + s * 0.18),
                pos2(c.x + s * 0.65, c.y + s * 0.65),
            );
            painter.rect_stroke(
                r1,
                egui::CornerRadius::same(1),
                st,
                egui::StrokeKind::Inside,
            );
            painter.rect_stroke(
                r2,
                egui::CornerRadius::same(1),
                st,
                egui::StrokeKind::Inside,
            );
        }
        Icon::Sun => {
            painter.circle_stroke(c, s * 0.38, st);
            for i in 0..8 {
                let a = i as f32 * PI / 4.0;
                painter.line_segment(
                    [
                        pos2(c.x + a.cos() * s * 0.58, c.y + a.sin() * s * 0.58),
                        pos2(c.x + a.cos() * s * 0.85, c.y + a.sin() * s * 0.85),
                    ],
                    st,
                );
            }
        }
        Icon::Moon => {
            let pts = (0..12)
                .map(|i| {
                    let a = 0.55 + (i as f32 / 11.0) * (2.0 * PI - 1.55);
                    pos2(c.x + a.cos() * s * 0.68, c.y + a.sin() * s * 0.68)
                })
                .collect::<Vec<_>>();
            painter.add(egui::Shape::line(pts, st));
            painter.circle_stroke(pos2(c.x + s * 0.22, c.y - s * 0.15), s * 0.08, Stroke::NONE);
            // Inner crescent arc
            let inner = (0..9)
                .map(|i| {
                    let a = 0.9 + (i as f32 / 8.0) * (PI + 0.65);
                    pos2(
                        c.x + s * 0.22 + a.cos() * s * 0.48,
                        c.y - s * 0.15 + a.sin() * s * 0.48,
                    )
                })
                .collect::<Vec<_>>();
            painter.add(egui::Shape::line(inner, st));
        }
        Icon::Import => {
            // Arrow down into tray
            painter.line_segment([pos2(c.x, c.y - s * 0.7), pos2(c.x, c.y + s * 0.28)], st);
            painter.line_segment(
                [
                    pos2(c.x - s * 0.38, c.y - s * 0.08),
                    pos2(c.x, c.y + s * 0.30),
                ],
                st,
            );
            painter.line_segment(
                [
                    pos2(c.x + s * 0.38, c.y - s * 0.08),
                    pos2(c.x, c.y + s * 0.30),
                ],
                st,
            );
            let tray = vec![
                pos2(c.x - s * 0.72, c.y + s * 0.25),
                pos2(c.x - s * 0.72, c.y + s * 0.68),
                pos2(c.x + s * 0.72, c.y + s * 0.68),
                pos2(c.x + s * 0.72, c.y + s * 0.25),
            ];
            painter.add(egui::Shape::line(tray, st));
        }
        Icon::Export => {
            // Arrow up out of tray
            painter.line_segment([pos2(c.x, c.y + s * 0.25), pos2(c.x, c.y - s * 0.7)], st);
            painter.line_segment(
                [
                    pos2(c.x - s * 0.38, c.y - s * 0.34),
                    pos2(c.x, c.y - s * 0.72),
                ],
                st,
            );
            painter.line_segment(
                [
                    pos2(c.x + s * 0.38, c.y - s * 0.34),
                    pos2(c.x, c.y - s * 0.72),
                ],
                st,
            );
            let tray = vec![
                pos2(c.x - s * 0.72, c.y + s * 0.25),
                pos2(c.x - s * 0.72, c.y + s * 0.68),
                pos2(c.x + s * 0.72, c.y + s * 0.68),
                pos2(c.x + s * 0.72, c.y + s * 0.25),
            ];
            painter.add(egui::Shape::line(tray, st));
        }
        Icon::Copy => {
            let back = Rect::from_min_max(
                pos2(c.x - s * 0.65, c.y - s * 0.65),
                pos2(c.x + s * 0.25, c.y + s * 0.25),
            );
            let front = Rect::from_min_max(
                pos2(c.x - s * 0.22, c.y - s * 0.22),
                pos2(c.x + s * 0.68, c.y + s * 0.68),
            );
            painter.rect_stroke(
                back,
                egui::CornerRadius::same(1),
                st,
                egui::StrokeKind::Inside,
            );
            painter.rect_stroke(
                front,
                egui::CornerRadius::same(1),
                st,
                egui::StrokeKind::Inside,
            );
        }
        Icon::Trash => {
            painter.line_segment(
                [
                    pos2(c.x - s * 0.65, c.y - s * 0.42),
                    pos2(c.x + s * 0.65, c.y - s * 0.42),
                ],
                st,
            );
            painter.line_segment(
                [
                    pos2(c.x - s * 0.28, c.y - s * 0.68),
                    pos2(c.x + s * 0.28, c.y - s * 0.68),
                ],
                st,
            );
            let body = Rect::from_min_max(
                pos2(c.x - s * 0.50, c.y - s * 0.42),
                pos2(c.x + s * 0.50, c.y + s * 0.68),
            );
            painter.rect_stroke(
                body,
                egui::CornerRadius::same(1),
                st,
                egui::StrokeKind::Inside,
            );
            painter.line_segment(
                [
                    pos2(c.x - s * 0.16, c.y - s * 0.15),
                    pos2(c.x - s * 0.16, c.y + s * 0.42),
                ],
                st,
            );
            painter.line_segment(
                [
                    pos2(c.x + s * 0.16, c.y - s * 0.15),
                    pos2(c.x + s * 0.16, c.y + s * 0.42),
                ],
                st,
            );
        }
        Icon::Settings => {
            painter.circle_stroke(c, s * 0.34, st);
            for i in 0..6 {
                let a = i as f32 * PI / 3.0;
                painter.line_segment(
                    [
                        pos2(c.x + a.cos() * s * 0.52, c.y + a.sin() * s * 0.52),
                        pos2(c.x + a.cos() * s * 0.80, c.y + a.sin() * s * 0.80),
                    ],
                    Stroke::new(sw * 1.4, color),
                );
            }
        }
        Icon::Clock => {
            painter.circle_stroke(c, s * 0.72, st);
            painter.line_segment([c, pos2(c.x, c.y - s * 0.42)], st);
            painter.line_segment([c, pos2(c.x + s * 0.36, c.y + s * 0.12)], st);
        }
        Icon::Globe => {
            painter.circle_stroke(c, s * 0.72, st);
            painter.line_segment([pos2(c.x - s * 0.72, c.y), pos2(c.x + s * 0.72, c.y)], st);
            painter.line_segment([pos2(c.x, c.y - s * 0.72), pos2(c.x, c.y + s * 0.72)], st);
        }
        Icon::Lock => {
            let body = Rect::from_min_max(
                pos2(c.x - s * 0.55, c.y - s * 0.08),
                pos2(c.x + s * 0.55, c.y + s * 0.70),
            );
            painter.rect_stroke(
                body,
                egui::CornerRadius::same(2),
                st,
                egui::StrokeKind::Inside,
            );
            let arc = (0..=8)
                .map(|i| {
                    let a = PI + (i as f32 / 8.0) * PI;
                    pos2(
                        c.x + a.cos() * s * 0.34,
                        c.y - s * 0.08 + a.sin() * s * 0.44,
                    )
                })
                .collect::<Vec<_>>();
            painter.add(egui::Shape::line(arc, st));
        }
        Icon::Eye | Icon::EyeOff => {
            let top = (0..=8)
                .map(|i| {
                    let t = i as f32 / 8.0;
                    let x = c.x - s * 0.78 + t * s * 1.56;
                    let y = c.y - (t * PI).sin() * s * 0.46;
                    pos2(x, y)
                })
                .collect::<Vec<_>>();
            let bot = (0..=8)
                .map(|i| {
                    let t = i as f32 / 8.0;
                    let x = c.x - s * 0.78 + t * s * 1.56;
                    let y = c.y + (t * PI).sin() * s * 0.46;
                    pos2(x, y)
                })
                .collect::<Vec<_>>();
            painter.add(egui::Shape::line(top, st));
            painter.add(egui::Shape::line(bot, st));
            painter.circle_stroke(c, s * 0.22, st);
            if icon == Icon::EyeOff {
                painter.line_segment(
                    [
                        pos2(c.x - s * 0.65, c.y + s * 0.55),
                        pos2(c.x + s * 0.65, c.y - s * 0.55),
                    ],
                    st,
                );
            }
        }
        Icon::ChevronRight => {
            painter.line_segment(
                [
                    pos2(c.x - s * 0.28, c.y - s * 0.48),
                    pos2(c.x + s * 0.28, c.y),
                ],
                st,
            );
            painter.line_segment(
                [
                    pos2(c.x + s * 0.28, c.y),
                    pos2(c.x - s * 0.28, c.y + s * 0.48),
                ],
                st,
            );
        }
        Icon::ChevronDown => {
            painter.line_segment(
                [
                    pos2(c.x - s * 0.48, c.y - s * 0.24),
                    pos2(c.x, c.y + s * 0.28),
                ],
                st,
            );
            painter.line_segment(
                [
                    pos2(c.x, c.y + s * 0.28),
                    pos2(c.x + s * 0.48, c.y - s * 0.24),
                ],
                st,
            );
        }
        Icon::Code => {
            painter.line_segment(
                [
                    pos2(c.x - s * 0.35, c.y - s * 0.42),
                    pos2(c.x - s * 0.72, c.y),
                ],
                st,
            );
            painter.line_segment(
                [
                    pos2(c.x - s * 0.72, c.y),
                    pos2(c.x - s * 0.35, c.y + s * 0.42),
                ],
                st,
            );
            painter.line_segment(
                [
                    pos2(c.x + s * 0.35, c.y - s * 0.42),
                    pos2(c.x + s * 0.72, c.y),
                ],
                st,
            );
            painter.line_segment(
                [
                    pos2(c.x + s * 0.72, c.y),
                    pos2(c.x + s * 0.35, c.y + s * 0.42),
                ],
                st,
            );
            painter.line_segment(
                [
                    pos2(c.x + s * 0.14, c.y - s * 0.55),
                    pos2(c.x - s * 0.14, c.y + s * 0.55),
                ],
                st,
            );
        }
        Icon::PlayAll => {
            let pts = vec![
                pos2(c.x - s * 0.65, c.y - s * 0.55),
                pos2(c.x + s * 0.05, c.y),
                pos2(c.x - s * 0.65, c.y + s * 0.55),
            ];
            painter.add(egui::Shape::closed_line(pts, st));
            painter.line_segment(
                [
                    pos2(c.x + s * 0.30, c.y - s * 0.45),
                    pos2(c.x + s * 0.30, c.y + s * 0.45),
                ],
                st,
            );
            painter.line_segment(
                [
                    pos2(c.x + s * 0.65, c.y - s * 0.45),
                    pos2(c.x + s * 0.65, c.y + s * 0.45),
                ],
                st,
            );
        }
        Icon::SplitH => {
            let r = Rect::from_center_size(c, vec2(s * 1.48, s * 1.24));
            painter.rect_stroke(r, egui::CornerRadius::same(2), st, egui::StrokeKind::Inside);
            painter.line_segment([pos2(c.x, r.top()), pos2(c.x, r.bottom())], st);
        }
        Icon::SplitV => {
            let r = Rect::from_center_size(c, vec2(s * 1.48, s * 1.24));
            painter.rect_stroke(r, egui::CornerRadius::same(2), st, egui::StrokeKind::Inside);
            painter.line_segment([pos2(r.left(), c.y), pos2(r.right(), c.y)], st);
        }
        Icon::Check => {
            painter.line_segment(
                [
                    pos2(c.x - s * 0.58, c.y + s * 0.05),
                    pos2(c.x - s * 0.14, c.y + s * 0.48),
                ],
                st,
            );
            painter.line_segment(
                [
                    pos2(c.x - s * 0.14, c.y + s * 0.48),
                    pos2(c.x + s * 0.62, c.y - s * 0.42),
                ],
                st,
            );
        }
        Icon::Warning => {
            let pts = vec![
                pos2(c.x, c.y - s * 0.72),
                pos2(c.x + s * 0.74, c.y + s * 0.62),
                pos2(c.x - s * 0.74, c.y + s * 0.62),
            ];
            painter.add(egui::Shape::closed_line(pts, st));
            painter.line_segment([pos2(c.x, c.y - s * 0.24), pos2(c.x, c.y + s * 0.20)], st);
            painter.circle_filled(pos2(c.x, c.y + s * 0.42), sw * 0.65, color);
        }
        Icon::Key => {
            painter.circle_stroke(pos2(c.x - s * 0.34, c.y), s * 0.34, st);
            painter.line_segment([pos2(c.x, c.y), pos2(c.x + s * 0.72, c.y)], st);
            painter.line_segment(
                [
                    pos2(c.x + s * 0.48, c.y),
                    pos2(c.x + s * 0.48, c.y + s * 0.32),
                ],
                st,
            );
        }
        Icon::File => {
            let r = Rect::from_center_size(c, vec2(s * 1.15, s * 1.48));
            painter.rect_stroke(r, egui::CornerRadius::same(1), st, egui::StrokeKind::Inside);
            painter.line_segment(
                [
                    pos2(r.left() + s * 0.2, c.y - s * 0.2),
                    pos2(r.right() - s * 0.2, c.y - s * 0.2),
                ],
                st,
            );
            painter.line_segment(
                [
                    pos2(r.left() + s * 0.2, c.y + s * 0.18),
                    pos2(r.right() - s * 0.2, c.y + s * 0.18),
                ],
                st,
            );
        }
        Icon::Star | Icon::StarFilled => {
            let mut pts = Vec::with_capacity(10);
            for i in 0..10 {
                let angle = -PI / 2.0 + i as f32 * PI / 5.0;
                let radius = if i % 2 == 0 { s * 0.80 } else { s * 0.34 };
                pts.push(pos2(c.x + angle.cos() * radius, c.y + angle.sin() * radius));
            }
            if icon == Icon::StarFilled {
                // Draw as two triangles fan around center for reliable non-convex fill in egui.
                for i in 0..10 {
                    let a = pts[i];
                    let b = pts[(i + 1) % 10];
                    painter.add(egui::Shape::convex_polygon(
                        vec![c, a, b],
                        color,
                        Stroke::NONE,
                    ));
                }
            }
            painter.add(egui::Shape::closed_line(pts, st));
        }
        Icon::Pin | Icon::PinFilled => {
            // Minimal angled push-pin glyph
            let head = vec![
                pos2(c.x - s * 0.28, c.y - s * 0.68),
                pos2(c.x + s * 0.28, c.y - s * 0.68),
                pos2(c.x + s * 0.20, c.y - s * 0.12),
                pos2(c.x + s * 0.50, c.y + s * 0.12),
                pos2(c.x - s * 0.50, c.y + s * 0.12),
                pos2(c.x - s * 0.20, c.y - s * 0.12),
            ];
            if icon == Icon::PinFilled {
                let top_rect = Rect::from_min_max(
                    pos2(c.x - s * 0.24, c.y - s * 0.68),
                    pos2(c.x + s * 0.24, c.y - s * 0.12),
                );
                let brim = vec![
                    pos2(c.x - s * 0.22, c.y - s * 0.12),
                    pos2(c.x + s * 0.22, c.y - s * 0.12),
                    pos2(c.x + s * 0.48, c.y + s * 0.12),
                    pos2(c.x - s * 0.48, c.y + s * 0.12),
                ];
                painter.rect_filled(top_rect, egui::CornerRadius::same(1), color);
                painter.add(egui::Shape::convex_polygon(brim, color, Stroke::NONE));
            } else {
                painter.add(egui::Shape::closed_line(head, st));
            }
            painter.line_segment([pos2(c.x, c.y + s * 0.12), pos2(c.x, c.y + s * 0.72)], st);
        }
        Icon::Move => {
            // Horizontal arrow into folder/box outline
            painter.line_segment([pos2(c.x - s * 0.68, c.y), pos2(c.x + s * 0.34, c.y)], st);
            painter.line_segment(
                [
                    pos2(c.x + s * 0.04, c.y - s * 0.32),
                    pos2(c.x + s * 0.36, c.y),
                ],
                st,
            );
            painter.line_segment(
                [
                    pos2(c.x + s * 0.04, c.y + s * 0.32),
                    pos2(c.x + s * 0.36, c.y),
                ],
                st,
            );
            let rail = vec![
                pos2(c.x + s * 0.28, c.y - s * 0.56),
                pos2(c.x + s * 0.68, c.y - s * 0.56),
                pos2(c.x + s * 0.68, c.y + s * 0.56),
                pos2(c.x + s * 0.28, c.y + s * 0.56),
            ];
            painter.add(egui::Shape::line(rail, st));
        }
        Icon::Grip => {
            let r = (s * 0.16).clamp(1.0, 2.0);
            for dx in [-0.28_f32, 0.28_f32] {
                for dy in [-0.46_f32, 0.0_f32, 0.46_f32] {
                    painter.circle_filled(pos2(c.x + dx * s, c.y + dy * s), r, color);
                }
            }
        }
        Icon::Info => {
            painter.circle_stroke(c, s * 0.72, st);
            painter.circle_filled(pos2(c.x, c.y - s * 0.30), sw * 0.7, color);
            painter.line_segment([pos2(c.x, c.y - s * 0.04), pos2(c.x, c.y + s * 0.40)], st);
        }
    }
}

/// Draw an inline icon widget without interactive behavior.
pub fn inline(ui: &mut Ui, icon: Icon, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    paint(ui.painter(), rect, icon, color);
}

/// Draw a compact icon button with subtle hover fill and tooltip.
pub fn button(
    ui: &mut Ui,
    icon: Icon,
    size: f32,
    color: Color32,
    hover_bg: Color32,
    tooltip: &str,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(5), hover_bg);
    }
    let icon_rect = Rect::from_center_size(rect.center(), vec2(size * 0.62, size * 0.62));
    paint(ui.painter(), icon_rect, icon, color);
    if !tooltip.is_empty() {
        resp.on_hover_text(tooltip)
    } else {
        resp
    }
}
