use egui::{
    pos2, vec2, Align2, Color32, CornerRadius, FontId, Painter, Rect, Response, Sense, Shape,
    Stroke, StrokeKind, Ui,
};
use mongodb::bson::Bson;

use crate::config::ThemeMode;
use crate::ui::theme::{
    accent_color, hover_overlay, muted_text_color, robo_green, subtle_surface, text_color,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconKind {
    Connect,
    Disconnect,
    Refresh,
    InsertDoc,
    EditDoc,
    ExecutionLog,
    Mcp,
    Copy,
    Plus,
    Minus,
    TreeView,
    TableView,
    TextView,
    Server,
    Database,
    Collection,
    View,
    ThemeSun,
    ThemeMoon,
    ThemeAuto,
    Globe,
    ChevronRight,
    ChevronDown,
    ChevronLeft,
    BsonObject,
    BsonArray,
    BsonObjectId,
    BsonString,
    BsonNumber,
    BsonBool,
    BsonDate,
    BsonNull,
    BsonBinary,
    BsonOther,
}

pub fn bson_icon(val: &Bson) -> IconKind {
    match val {
        Bson::Document(_) => IconKind::BsonObject,
        Bson::Array(_) => IconKind::BsonArray,
        Bson::ObjectId(_) => IconKind::BsonObjectId,
        Bson::String(_) | Bson::Symbol(_) => IconKind::BsonString,
        Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_) => {
            IconKind::BsonNumber
        }
        Bson::Boolean(_) => IconKind::BsonBool,
        Bson::DateTime(_) | Bson::Timestamp(_) => IconKind::BsonDate,
        Bson::Null | Bson::Undefined => IconKind::BsonNull,
        Bson::Binary(_) => IconKind::BsonBinary,
        _ => IconKind::BsonOther,
    }
}

pub fn paint_icon(painter: &Painter, rect: Rect, kind: IconKind, theme: ThemeMode, enabled: bool) {
    paint_icon_impl(painter, rect, kind, theme, enabled, None);
}

pub fn paint_icon_opt(
    painter: &Painter,
    rect: Rect,
    kind: IconKind,
    theme: ThemeMode,
    tint: Option<Color32>,
) {
    paint_icon_impl(painter, rect, kind, theme, true, tint);
}

fn paint_icon_impl(
    p: &Painter,
    rect: Rect,
    kind: IconKind,
    theme: ThemeMode,
    enabled: bool,
    tint: Option<Color32>,
) {
    let dim = |c: Color32| -> Color32 {
        let c = tint.unwrap_or(c);
        if enabled {
            c
        } else {
            Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 90)
        }
    };
    let pick = |l: Color32, d: Color32| match theme {
        ThemeMode::Light => l,
        ThemeMode::Dark => d,
    };

    let ink = dim(pick(Color32::from_rgb(70, 70, 75), Color32::from_rgb(205, 205, 211)));
    let muted = dim(muted_text_color(theme));
    let blue = dim(accent_color(theme));
    let green = dim(robo_green(theme));
    let amber = dim(pick(Color32::from_rgb(205, 135, 20), Color32::from_rgb(240, 180, 80)));
    let purple = dim(pick(Color32::from_rgb(130, 70, 200), Color32::from_rgb(190, 150, 250)));
    let teal = dim(pick(Color32::from_rgb(20, 135, 150), Color32::from_rgb(90, 200, 210)));

    let c = rect.center();
    let u = rect.width().min(rect.height()) / 16.0;
    let pt = |x: f32, y: f32| pos2(c.x + x * u, c.y + y * u);
    let st = Stroke::new(1.4_f32, ink);
    let r = |x0: f32, y0: f32, x1: f32, y1: f32| Rect::from_min_max(pt(x0, y0), pt(x1, y1));

    match kind {
        IconKind::Connect => {
            p.rect_stroke(r(-3.6, -1.5, 3.6, 3.0), CornerRadius::same(2), st, StrokeKind::Middle);
            p.line_segment([pt(-1.8, -1.5), pt(-1.8, -5.2)], st);
            p.line_segment([pt(1.8, -1.5), pt(1.8, -5.2)], st);
            p.line_segment([pt(0.0, 3.0), pt(0.0, 6.2)], st);
        }
        IconKind::Disconnect => {
            let s2 = Stroke::new(1.4_f32, muted);
            p.rect_stroke(r(-3.6, -1.5, 3.6, 3.0), CornerRadius::same(2), s2, StrokeKind::Middle);
            p.line_segment([pt(-1.8, -1.5), pt(-1.8, -5.2)], s2);
            p.line_segment([pt(1.8, -1.5), pt(1.8, -5.2)], s2);
            p.line_segment([pt(0.0, 3.0), pt(0.0, 6.2)], s2);
            p.line_segment([pt(-6.0, -6.0), pt(6.0, 6.0)], Stroke::new(1.6_f32, ink));
        }
        IconKind::Refresh => {
            let refresh_st = Stroke::new((1.45 * u).clamp(1.2, 1.55), ink);
            let center = pos2(c.x, c.y + 0.25 * u);
            let rad = 4.6 * u;
            let a_start = 0.14 * std::f32::consts::PI;
            let a_end = 1.72 * std::f32::consts::PI;
            let steps = 28usize;
            let pts: Vec<_> = (0..=steps)
                .map(|i| {
                    let a = a_start + (i as f32 / steps as f32) * (a_end - a_start);
                    pos2(center.x + rad * a.cos(), center.y + rad * a.sin())
                })
                .collect();
            let p_end = *pts.last().unwrap();
            p.add(Shape::line(pts, refresh_st));

            let dir = vec2(-a_end.sin(), a_end.cos());
            let normal = vec2(a_end.cos(), a_end.sin());
            let base = p_end - dir * (0.4 * u);
            let arrow_tip = p_end + dir * (2.5 * u);
            let wing_outer = base + normal * (1.95 * u);
            let wing_inner = base - normal * (1.95 * u);
            p.add(Shape::convex_polygon(
                vec![arrow_tip, wing_outer, wing_inner],
                ink,
                Stroke::NONE,
            ));
        }
        IconKind::InsertDoc => {
            p.rect_stroke(r(-4.5, -6.0, 3.0, 6.0), CornerRadius::same(2), st, StrokeKind::Middle);
            let bs = Stroke::new(1.6_f32, blue);
            p.line_segment([pt(1.5, 3.5), pt(6.5, 3.5)], bs);
            p.line_segment([pt(4.0, 1.0), pt(4.0, 6.0)], bs);
        }
        IconKind::EditDoc => {
            let edit_st = Stroke::new((1.35 * u).clamp(1.15, 1.45), ink);
            let box_pts = vec![
                pt(-0.2, -4.5),
                pt(-4.2, -4.5),
                pt(-5.1, -4.1),
                pt(-5.5, -3.2),
                pt(-5.5, 4.2),
                pt(-5.1, 5.1),
                pt(-4.2, 5.5),
                pt(3.2, 5.5),
                pt(4.1, 5.1),
                pt(4.5, 4.2),
                pt(4.5, 0.2),
            ];
            p.add(Shape::line(box_pts, edit_st));

            let pen_pts = vec![
                pt(3.4, -5.7),
                pt(5.7, -3.4),
                pt(1.15, 1.15),
                pt(-1.7, 1.7),
                pt(-1.15, -1.15),
            ];
            p.add(Shape::closed_line(pen_pts, edit_st));

            let collar_st = Stroke::new((0.95 * u).clamp(0.85, 1.05), ink);
            p.line_segment([pt(2.3, -4.6), pt(4.6, -2.3)], collar_st);
        }
        IconKind::ExecutionLog => {
            let doc_st = Stroke::new((1.35 * u).clamp(1.15, 1.45), ink);
            let doc_outline = vec![
                pt(-0.6, 5.4),
                pt(-4.0, 5.4),
                pt(-4.9, 5.0),
                pt(-5.3, 4.1),
                pt(-5.3, -4.5),
                pt(-4.9, -5.4),
                pt(-4.0, -5.8),
                pt(1.9, -5.8),
                pt(2.8, -5.4),
                pt(3.2, -4.5),
                pt(3.2, -0.8),
            ];
            p.add(Shape::line(doc_outline, doc_st));

            let line_st = Stroke::new((1.15 * u).clamp(1.0, 1.3), ink);
            p.line_segment([pt(-3.1, -3.1), pt(1.1, -3.1)], line_st);
            p.line_segment([pt(-3.1, -0.6), pt(0.7, -0.6)], line_st);
            p.line_segment([pt(-3.1, 1.9), pt(-1.2, 1.9)], line_st);

            let clock_c = pt(3.1, 3.0);
            let clock_st = Stroke::new((1.35 * u).clamp(1.15, 1.45), blue);
            p.circle_stroke(clock_c, 3.0 * u, clock_st);
            let hand_st = Stroke::new((1.2 * u).clamp(1.0, 1.3), blue);
            p.line_segment([clock_c, pt(3.1, 1.45)], hand_st);
            p.line_segment([clock_c, pt(4.45, 3.0)], hand_st);
        }
        IconKind::Mcp => {
            let line_st = Stroke::new((1.25 * u).clamp(1.05, 1.4), ink);
            let top = pt(0.0, -5.0);
            let bl = pt(-4.8, 3.6);
            let br = pt(4.8, 3.6);
            p.line_segment([c, top], line_st);
            p.line_segment([c, bl], line_st);
            p.line_segment([c, br], line_st);

            let node_st = Stroke::new((1.25 * u).clamp(1.05, 1.4), ink);
            p.circle_filled(c, 2.3 * u, blue);
            p.circle_stroke(top, 1.55 * u, node_st);
            p.circle_stroke(bl, 1.55 * u, node_st);
            p.circle_stroke(br, 1.55 * u, node_st);
        }
        IconKind::Copy => {
            p.line_segment([pt(-5.0, 2.5), pt(-5.0, -5.0)], st);
            p.line_segment([pt(-5.0, -5.0), pt(2.5, -5.0)], st);
            p.rect_stroke(r(-2.0, -2.0, 5.0, 5.0), CornerRadius::same(1), st, StrokeKind::Middle);
        }
        IconKind::Plus => {
            let s = Stroke::new(1.6_f32, ink);
            p.line_segment([pt(-4.5, 0.0), pt(4.5, 0.0)], s);
            p.line_segment([pt(0.0, -4.5), pt(0.0, 4.5)], s);
        }
        IconKind::Minus => {
            p.line_segment([pt(-4.5, 0.0), pt(4.5, 0.0)], Stroke::new(1.6_f32, ink));
        }
        IconKind::TreeView => {
            p.circle_filled(pt(-4.5, -4.0), 1.2 * u, ink);
            p.line_segment([pt(-2.0, -4.0), pt(5.5, -4.0)], st);
            p.line_segment([pt(-4.5, -2.5), pt(-4.5, 4.0)], Stroke::new(1.0_f32, muted));
            p.circle_filled(pt(-1.5, 0.0), 1.2 * u, ink);
            p.line_segment([pt(1.0, 0.0), pt(5.5, 0.0)], st);
            p.circle_filled(pt(-1.5, 4.0), 1.2 * u, ink);
            p.line_segment([pt(1.0, 4.0), pt(5.5, 4.0)], st);
        }
        IconKind::TableView => {
            p.rect_stroke(r(-6.0, -4.8, 6.0, 4.8), CornerRadius::same(2), st, StrokeKind::Middle);
            p.line_segment([pt(-6.0, -1.6), pt(6.0, -1.6)], st);
            p.line_segment([pt(-6.0, 1.6), pt(6.0, 1.6)], Stroke::new(1.0_f32, ink));
            p.line_segment([pt(-1.5, -4.8), pt(-1.5, 4.8)], Stroke::new(1.0_f32, ink));
        }
        IconKind::TextView => {
            p.text(c, Align2::CENTER_CENTER, "{ }", FontId::monospace(11.0 * u.max(0.8)), ink);
        }
        IconKind::Server => {
            p.rect_stroke(r(-5.5, -5.2, 5.5, -0.8), CornerRadius::same(2), st, StrokeKind::Middle);
            p.rect_stroke(r(-5.5, 0.8, 5.5, 5.2), CornerRadius::same(2), st, StrokeKind::Middle);
            p.circle_filled(pt(3.0, -3.0), 0.9 * u, green);
            p.circle_filled(pt(3.0, 3.0), 0.9 * u, green);
        }
        IconKind::Database => {
            let s = Stroke::new(1.4_f32, blue);
            p.rect_stroke(r(-4.8, -5.2, 4.8, 5.2), CornerRadius::same(3), s, StrokeKind::Middle);
            for y0 in [-2.0_f32, 1.2] {
                let pts: Vec<_> = (0..=10)
                    .map(|i| {
                        let x = -4.8 + 9.6 * (i as f32 / 10.0);
                        let t = x / 4.8;
                        pt(x, y0 + 1.1 * (1.0 - t * t))
                    })
                    .collect();
                p.add(Shape::line(pts, Stroke::new(1.1_f32, blue)));
            }
        }
        IconKind::Collection => {
            let frame_r = r(-5.5, -4.5, 5.5, 4.5);
            p.rect_stroke(frame_r, CornerRadius::same(2), Stroke::new(1.3_f32, blue), StrokeKind::Middle);
            p.line_segment([pt(-5.5, -1.5), pt(5.5, -1.5)], Stroke::new(1.3_f32, blue));
            p.line_segment([pt(-5.5, 1.5), pt(5.5, 1.5)], Stroke::new(0.9_f32, muted));
            p.line_segment([pt(-1.5, -1.5), pt(-1.5, 4.5)], Stroke::new(0.9_f32, muted));
        }
        IconKind::View => {
            let pts: Vec<_> = (0..24)
                .map(|i| {
                    let a = i as f32 / 24.0 * std::f32::consts::TAU;
                    pt(5.5 * a.cos(), 3.4 * a.sin())
                })
                .collect();
            p.add(Shape::closed_line(pts, Stroke::new(1.3_f32, teal)));
            p.circle_filled(c, 1.7 * u, teal);
        }
        IconKind::ThemeSun => {
            p.circle_stroke(c, 2.8 * u, st);
            for i in 0..8 {
                let a = (i as f32) * std::f32::consts::FRAC_PI_4;
                p.line_segment(
                    [pt(4.4 * a.cos(), 4.4 * a.sin()), pt(6.0 * a.cos(), 6.0 * a.sin())],
                    st,
                );
            }
        }
        IconKind::ThemeMoon => {
            let mut pts = Vec::new();
            for i in 0..=20 {
                let a = 0.75 + (i as f32 / 20.0) * (std::f32::consts::TAU - 1.5);
                pts.push(pt(5.2 * a.cos(), 5.2 * a.sin()));
            }
            for i in 0..=20 {
                let a = (std::f32::consts::TAU - 0.95) - (i as f32 / 20.0) * (std::f32::consts::TAU - 1.9);
                pts.push(pt(2.2 + 4.0 * a.cos(), -1.4 + 4.0 * a.sin()));
            }
            p.add(Shape::closed_line(pts, st));
        }
        IconKind::ThemeAuto => {
            p.circle_stroke(c, 5.2 * u, st);
            let pts: Vec<_> = (0..=16)
                .map(|i| {
                    let a = std::f32::consts::FRAC_PI_2 + (i as f32 / 16.0) * std::f32::consts::PI;
                    pt(5.2 * a.cos(), 5.2 * a.sin())
                })
                .collect();
            p.add(Shape::convex_polygon(pts, ink, Stroke::NONE));
        }
        IconKind::Globe => {
            p.circle_stroke(c, 5.5 * u, st);
            p.line_segment([pt(-5.5, 0.0), pt(5.5, 0.0)], Stroke::new(1.0_f32, ink));
            let pts: Vec<_> = (0..24)
                .map(|i| {
                    let a = i as f32 / 24.0 * std::f32::consts::TAU;
                    pt(2.4 * a.cos(), 5.5 * a.sin())
                })
                .collect();
            p.add(Shape::closed_line(pts, Stroke::new(1.0_f32, ink)));
        }
        IconKind::ChevronRight => {
            let s = Stroke::new(1.5_f32, muted);
            p.line_segment([pt(-1.5, -3.5), pt(2.0, 0.0)], s);
            p.line_segment([pt(2.0, 0.0), pt(-1.5, 3.5)], s);
        }
        IconKind::ChevronLeft => {
            let s = Stroke::new(1.5_f32, ink);
            p.line_segment([pt(1.5, -3.5), pt(-2.0, 0.0)], s);
            p.line_segment([pt(-2.0, 0.0), pt(1.5, 3.5)], s);
        }
        IconKind::ChevronDown => {
            let s = Stroke::new(1.5_f32, muted);
            p.line_segment([pt(-3.5, -1.5), pt(0.0, 2.0)], s);
            p.line_segment([pt(0.0, 2.0), pt(3.5, -1.5)], s);
        }
        IconKind::BsonObject => paint_type_glyph(p, rect, "{}", amber, theme),
        IconKind::BsonArray => paint_type_glyph(p, rect, "[]", teal, theme),
        IconKind::BsonObjectId => paint_type_glyph(p, rect, "id", purple, theme),
        IconKind::BsonString => paint_type_glyph(p, rect, "a", dim(pick(Color32::from_rgb(196, 26, 22), Color32::from_rgb(252, 106, 93))), theme),
        IconKind::BsonNumber => paint_type_glyph(p, rect, "#", blue, theme),
        IconKind::BsonBool => paint_type_glyph(p, rect, "b", purple, theme),
        IconKind::BsonDate => paint_type_glyph(p, rect, "d", teal, theme),
        IconKind::BsonNull => paint_type_glyph(p, rect, "∅", muted, theme),
        IconKind::BsonBinary => paint_type_glyph(p, rect, "01", muted, theme),
        IconKind::BsonOther => paint_type_glyph(p, rect, "?", muted, theme),
    }
}

fn paint_type_glyph(painter: &Painter, rect: Rect, glyph: &str, color: Color32, theme: ThemeMode) {
    let alpha = match theme {
        ThemeMode::Light => 30,
        ThemeMode::Dark => 48,
    };
    let bg = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha);
    let r = rect.shrink(1.0_f32);
    painter.rect_filled(r, CornerRadius::same(3), bg);
    painter.text(
        r.center(),
        Align2::CENTER_CENTER,
        glyph,
        FontId::monospace(8.8_f32),
        color,
    );
}

pub fn flat_toolbar_button(
    ui: &mut Ui,
    icon: IconKind,
    label: &str,
    enabled: bool,
    active: bool,
    theme: ThemeMode,
) -> Response {
    let text_galley = if label.is_empty() {
        None
    } else {
        let color = if !enabled {
            muted_text_color(theme)
        } else if active {
            accent_color(theme)
        } else {
            text_color(theme)
        };
        Some(
            ui.painter()
                .layout_no_wrap(label.to_string(), FontId::proportional(12.5_f32), color),
        )
    };

    let icon_size = 13.5_f32;
    let pad_x = if text_galley.is_some() { 7.0_f32 } else { 4.0_f32 };
    let gap = if text_galley.is_some() { 5.0_f32 } else { 0.0_f32 };
    let text_w = text_galley.as_ref().map(|g| g.size().x).unwrap_or(0.0);
    let total_w = pad_x * 2.0 + icon_size + gap + text_w;
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(vec2(total_w, 22.0), sense);

    let bg = if active {
        subtle_surface(theme)
    } else if enabled && resp.hovered() {
        hover_overlay(theme)
    } else {
        Color32::TRANSPARENT
    };
    if bg != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, CornerRadius::same(5), bg);
    }

    let icon_rect = Rect::from_center_size(
        pos2(rect.min.x + pad_x + icon_size * 0.5, rect.center().y),
        vec2(icon_size, icon_size),
    );
    paint_icon(ui.painter(), icon_rect, icon, theme, enabled);

    if let Some(galley) = text_galley {
        let text_pos = pos2(icon_rect.max.x + gap, rect.center().y - galley.size().y * 0.5);
        ui.painter().galley(text_pos, galley, text_color(theme));
    }

    resp
}

pub fn toolbar_item(
    ui: &mut Ui,
    icon: IconKind,
    label: &str,
    enabled: bool,
    active: bool,
    theme: ThemeMode,
) -> Response {
    toolbar_item_with_dot(ui, icon, label, enabled, active, None, theme)
}

pub fn toolbar_item_with_dot(
    ui: &mut Ui,
    icon: IconKind,
    label: &str,
    enabled: bool,
    active: bool,
    status_dot: Option<Color32>,
    theme: ThemeMode,
) -> Response {
    let w = TOOLBAR_ITEM_W;
    let h = 40.0_f32;
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), sense);

    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let icon_box =
            Rect::from_center_size(pos2(rect.center().x, rect.min.y + 13.5), vec2(30.0, 21.0));
        if active || (enabled && resp.is_pointer_button_down_on()) {
            p.rect_filled(icon_box, CornerRadius::same(5), subtle_surface(theme));
        } else if enabled && resp.hovered() {
            p.rect_filled(icon_box, CornerRadius::same(5), hover_overlay(theme));
        }

        let icon_rect = Rect::from_center_size(icon_box.center(), vec2(16.0, 16.0));
        if active {
            paint_icon_opt(p, icon_rect, icon, theme, Some(accent_color(theme)));
        } else {
            paint_icon(p, icon_rect, icon, theme, enabled);
        }

        if let Some(dot_color) = status_dot {
            let dot_center = pos2(icon_box.max.x - 4.5, icon_box.min.y + 4.5);
            let ring_bg = crate::ui::theme::chrome_bg(theme);
            p.circle_filled(dot_center, 4.1_f32, ring_bg);
            p.circle_filled(dot_center, 2.9_f32, dot_color);
        }

        let color = if !enabled {
            Color32::from_rgba_unmultiplied(
                muted_text_color(theme).r(),
                muted_text_color(theme).g(),
                muted_text_color(theme).b(),
                140,
            )
        } else if active {
            accent_color(theme)
        } else {
            muted_text_color(theme)
        };
        let clip = Rect::from_min_max(pos2(rect.min.x, rect.min.y + 25.0), rect.max);
        p.with_clip_rect(clip).text(
            pos2(rect.center().x, rect.min.y + 32.5),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(10.5),
            color,
        );
    }

    resp
}

pub const TOOLBAR_ITEM_W: f32 = 58.0;

pub fn small_icon_button(ui: &mut Ui, icon: IconKind, enabled: bool, theme: ThemeMode) -> Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(vec2(24.0, 20.0), sense);
    if enabled && (resp.hovered() || resp.is_pointer_button_down_on()) {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(4), hover_overlay(theme));
    }
    let icon_rect = Rect::from_center_size(rect.center(), vec2(13.0, 13.0));
    paint_icon(ui.painter(), icon_rect, icon, theme, enabled);
    resp
}
