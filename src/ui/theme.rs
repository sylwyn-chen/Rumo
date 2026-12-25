use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::epaint::Shadow;
use egui::{
    pos2, vec2, Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId,
    Frame, Margin, Order, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, TextEdit,
    TextStyle, Ui, Visuals,
};

use crate::config::ThemeMode;


pub fn find_ttc_face_index(data: &[u8], preferred_names: &[&str]) -> Option<u32> {
    if data.len() < 12 || &data[0..4] != b"ttcf" {
        return None;
    }
    let num_fonts = u32::from_be_bytes(data[8..12].try_into().ok()?) as usize;
    let table_end = num_fonts.checked_mul(4)?.checked_add(12)?;
    if data.len() < table_end {
        return None;
    }

    let mut fallback_idx: Option<u32> = None;

    for idx in 0..num_fonts {
        let off_pos = 12 + idx * 4;
        let face_offset = u32::from_be_bytes(data[off_pos..off_pos + 4].try_into().ok()?) as usize;
        let Some(face_header_end) = face_offset.checked_add(12) else {
            continue;
        };
        if face_header_end > data.len() {
            continue;
        }
        let num_tables =
            u16::from_be_bytes(data[face_offset + 4..face_offset + 6].try_into().ok()?) as usize;
        let mut name_table_offset: Option<usize> = None;
        for t in 0..num_tables {
            let Some(rec) = t.checked_mul(16).and_then(|o| face_header_end.checked_add(o)) else {
                break;
            };
            let Some(rec_end) = rec.checked_add(16) else {
                break;
            };
            if rec_end > data.len() {
                break;
            }
            if &data[rec..rec + 4] == b"name" {
                let tbl_off =
                    u32::from_be_bytes(data[rec + 8..rec + 12].try_into().ok()?) as usize;
                name_table_offset = Some(tbl_off);
                break;
            }
        }

        let Some(name_off) = name_table_offset else {
            continue;
        };
        let Some(name_hdr_end) = name_off.checked_add(6) else {
            continue;
        };
        if name_hdr_end > data.len() {
            continue;
        }
        let count = u16::from_be_bytes(data[name_off + 2..name_off + 4].try_into().ok()?) as usize;
        let str_off =
            u16::from_be_bytes(data[name_off + 4..name_off + 6].try_into().ok()?) as usize;
        let Some(storage_base) = name_off.checked_add(str_off) else {
            continue;
        };

        let mut names = Vec::new();
        for i in 0..count {
            let Some(ro) = i.checked_mul(12).and_then(|o| name_hdr_end.checked_add(o)) else {
                break;
            };
            let Some(ro_end) = ro.checked_add(12) else {
                break;
            };
            if ro_end > data.len() {
                break;
            }
            let platform_id = u16::from_be_bytes(data[ro..ro + 2].try_into().ok()?);
            let name_id = u16::from_be_bytes(data[ro + 6..ro + 8].try_into().ok()?);
            let length = u16::from_be_bytes(data[ro + 8..ro + 10].try_into().ok()?) as usize;
            let offset = u16::from_be_bytes(data[ro + 10..ro + 12].try_into().ok()?) as usize;

            if matches!(platform_id, 0 | 3) && matches!(name_id, 1 | 4 | 6) {
                let Some(start) = storage_base.checked_add(offset) else {
                    continue;
                };
                let Some(end) = start.checked_add(length) else {
                    continue;
                };
                if end <= data.len() && length.is_multiple_of(2) {
                    let units: Vec<u16> = data[start..end]
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|c| u16::from_be_bytes([c[0], c[1]]))
                        .collect();
                    if let Ok(decoded) = String::from_utf16(&units) {
                        names.push(decoded);
                    }
                }
            }
        }

        for pref in preferred_names {
            if names.iter().any(|n| n.eq_ignore_ascii_case(pref)) {
                return Some(idx as u32);
            }
        }
        if fallback_idx.is_none()
            && preferred_names.iter().any(|pref| {
                names
                    .iter()
                    .any(|n| n.to_ascii_lowercase().contains(&pref.to_ascii_lowercase()))
            })
        {
            fallback_idx = Some(idx as u32);
        }
    }

    fallback_idx
}

#[cfg(target_os = "macos")]
fn find_pingfang_sc_paths() -> Vec<PathBuf> {
    let mut paths = vec![
        PathBuf::from("/System/Library/Fonts/PingFang.ttc"),
        PathBuf::from("/System/Library/Fonts/Supplemental/PingFang.ttc"),
    ];

    let assets_root = Path::new("/System/Library/AssetsV2");
    if let Ok(entries) = fs::read_dir(assets_root) {
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            if !file_name
                .to_string_lossy()
                .starts_with("com_apple_MobileAsset_Font")
            {
                continue;
            }
            if let Ok(sub_entries) = fs::read_dir(entry.path()) {
                for sub in sub_entries.flatten() {
                    let candidate = sub.path().join("AssetData").join("PingFang.ttc");
                    if candidate.exists() {
                        paths.push(candidate);
                    }
                }
            }
        }
    }

    paths
}

#[cfg(target_os = "macos")]
fn load_pingfang_sc() -> Option<(PathBuf, u32, Vec<u8>)> {
    let preferred = ["PingFang SC Regular", "PingFangSC-Regular", "PingFang SC"];
    for path in find_pingfang_sc_paths() {
        if !path.exists() {
            continue;
        }
        if let Ok(bytes) = fs::read(&path) {
            let index = find_ttc_face_index(&bytes, &preferred).unwrap_or(0);
            return Some((path, index, bytes));
        }
    }
    None
}

fn load_english_font() -> Option<(&'static str, PathBuf, u32, Vec<u8>)> {
    if cfg!(target_os = "macos") {
        let mut candidates = vec![
            PathBuf::from("/System/Library/Fonts/Menlo.ttc"),
            PathBuf::from("/System/Library/Fonts/Supplemental/Menlo.ttc"),
            PathBuf::from("/Library/Fonts/Menlo.ttc"),
        ];
        if let Ok(home) = std::env::var("HOME") {
            candidates.push(PathBuf::from(home).join("Library/Fonts/Menlo.ttc"));
        }
        let preferred = ["Menlo Regular", "Menlo-Regular", "Menlo"];
        for path in candidates {
            if path.exists() {
                if let Ok(bytes) = fs::read(&path) {
                    let index = find_ttc_face_index(&bytes, &preferred).unwrap_or(0);
                    return Some(("Menlo", path, index, bytes));
                }
            }
        }
        None
    } else if cfg!(target_os = "windows") {
        let mut candidates = Vec::new();
        if let Ok(windir) = std::env::var("WINDIR") {
            candidates.push(PathBuf::from(windir).join("Fonts\\consola.ttf"));
        }
        candidates.push(PathBuf::from("C:\\Windows\\Fonts\\consola.ttf"));
        for path in candidates {
            if path.exists() {
                if let Ok(bytes) = fs::read(&path) {
                    return Some(("Consolas", path, 0, bytes));
                }
            }
        }
        None
    } else {
        let candidates = [
            ("Consolas", "/usr/share/fonts/truetype/msttcorefonts/consola.ttf"),
            ("Consolas", "/usr/share/fonts/TTF/consola.ttf"),
            ("DejaVu Sans Mono", "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"),
            ("Liberation Mono", "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf"),
        ];
        for (label, raw) in candidates {
            let path = PathBuf::from(raw);
            if path.exists() {
                if let Ok(bytes) = fs::read(&path) {
                    return Some((label, path, 0, bytes));
                }
            }
        }
        None
    }
}

pub fn configure_fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let mut proportional_prefix: Vec<String> = Vec::new();
    let mut monospace_prefix: Vec<String> = Vec::new();

    if let Some((label, font_path, face_index, bytes)) = load_english_font() {
        let font_name = "english_primary".to_string();
        let mut fd = FontData::from_owned(bytes);
        fd.index = face_index;
        fonts.font_data.insert(font_name.clone(), Arc::new(fd));
        proportional_prefix.push(font_name.clone());
        monospace_prefix.push(font_name);
        tracing::info!(
            font_name = label,
            font_path = %font_path.display(),
            face_index,
            "Loaded English primary font"
        );
    }

    let mut loaded_cjk = false;

    #[cfg(target_os = "macos")]
    {
        if let Some((path, face_index, bytes)) = load_pingfang_sc() {
            let font_name = "pingfang_sc".to_string();
            let mut fd = FontData::from_owned(bytes);
            fd.index = face_index;
            fonts.font_data.insert(font_name.clone(), Arc::new(fd));
            proportional_prefix.push(font_name.clone());
            monospace_prefix.push(font_name);
            tracing::info!(
                font_path = %path.display(),
                face_index,
                "Loaded Chinese font (PingFang SC Regular)"
            );
            loaded_cjk = true;
        }
    }

    if !loaded_cjk {
        let candidates: &[&str] = if cfg!(target_os = "macos") {
            &[
                "/System/Library/Fonts/Hiragino Sans GB.ttc",
                "/System/Library/Fonts/STHeiti Medium.ttc",
                "/System/Library/Fonts/Supplemental/Songti.ttc",
                "/System/Library/Fonts/STHeiti Light.ttc",
            ]
        } else if cfg!(target_os = "windows") {
            &[
                "C:\\Windows\\Fonts\\msyh.ttc",
                "C:\\Windows\\Fonts\\msyh.ttf",
                "C:\\Windows\\Fonts\\simhei.ttf",
                "C:\\Windows\\Fonts\\simsun.ttc",
            ]
        } else {
            &[
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
                "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
            ]
        };

        for path in candidates {
            if Path::new(path).exists() {
                if let Ok(bytes) = fs::read(path) {
                    let font_name = "system_cjk".to_string();
                    fonts
                        .font_data
                        .insert(font_name.clone(), Arc::new(FontData::from_owned(bytes)));
                    proportional_prefix.push(font_name.clone());
                    monospace_prefix.push(font_name);
                    tracing::info!(font_path = %path, "Loaded fallback CJK font");
                    break;
                }
            }
        }
    }

    if !proportional_prefix.is_empty() {
        let fam = fonts.families.entry(FontFamily::Proportional).or_default();
        for (i, name) in proportional_prefix.into_iter().enumerate() {
            fam.insert(i, name);
        }
    }

    if !monospace_prefix.is_empty() {
        let fam = fonts.families.entry(FontFamily::Monospace).or_default();
        for (i, name) in monospace_prefix.into_iter().enumerate() {
            fam.insert(i, name);
        }
    }

    ctx.set_fonts(fonts);
}


#[inline]
fn pick(mode: ThemeMode, light: Color32, dark: Color32) -> Color32 {
    match mode {
        ThemeMode::Light => light,
        ThemeMode::Dark => dark,
    }
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

pub fn accent_color(mode: ThemeMode) -> Color32 {
    pick(mode, rgb(0, 122, 255), rgb(10, 132, 255))
}

pub fn robo_green(mode: ThemeMode) -> Color32 {
    pick(mode, rgb(40, 170, 70), rgb(50, 215, 75))
}

pub fn success_color(mode: ThemeMode) -> Color32 {
    robo_green(mode)
}

pub fn error_color(mode: ThemeMode) -> Color32 {
    pick(mode, rgb(225, 50, 45), rgb(255, 95, 85))
}

pub fn warning_color(mode: ThemeMode) -> Color32 {
    pick(mode, rgb(195, 118, 12), rgb(245, 178, 66))
}

pub fn text_color(mode: ThemeMode) -> Color32 {
    pick(mode, rgb(29, 29, 31), rgb(229, 229, 234))
}

pub fn muted_text_color(mode: ThemeMode) -> Color32 {
    pick(mode, rgb(118, 118, 124), rgb(152, 152, 158))
}

pub fn chrome_bg(mode: ThemeMode) -> Color32 {
    pick(mode, rgb(246, 246, 246), rgb(42, 42, 44))
}

pub fn header_bar_bg(mode: ThemeMode) -> Color32 {
    pick(mode, rgb(250, 250, 250), rgb(46, 46, 48))
}

pub fn sidebar_bg(mode: ThemeMode) -> Color32 {
    pick(mode, rgb(238, 238, 241), rgb(36, 36, 38))
}

pub fn tab_bar_bg(mode: ThemeMode) -> Color32 {
    pick(mode, rgb(228, 228, 231), rgb(32, 32, 34))
}

pub fn canvas_bg(mode: ThemeMode) -> Color32 {
    pick(mode, Color32::WHITE, rgb(30, 30, 31))
}

pub fn zebra_row_bg(mode: ThemeMode) -> Color32 {
    pick(mode, rgb(245, 245, 247), rgb(36, 36, 38))
}

pub fn row_hover_bg(mode: ThemeMode) -> Color32 {
    pick(mode, rgb(236, 241, 250), rgb(46, 49, 56))
}

pub fn hover_overlay(mode: ThemeMode) -> Color32 {
    pick(
        mode,
        Color32::from_black_alpha(14),
        Color32::from_white_alpha(16),
    )
}

pub fn row_selected_bg(mode: ThemeMode) -> Color32 {
    pick(mode, rgb(0, 100, 225), rgb(0, 90, 210))
}

pub fn row_selected_unfocused_bg(mode: ThemeMode) -> Color32 {
    pick(mode, rgb(212, 214, 220), rgb(68, 70, 76))
}

pub fn selected_text_color(_mode: ThemeMode) -> Color32 {
    Color32::WHITE
}

pub fn gutter_bg(mode: ThemeMode) -> Color32 {
    pick(mode, rgb(248, 248, 249), rgb(35, 35, 37))
}

pub fn subtle_surface(mode: ThemeMode) -> Color32 {
    pick(mode, rgb(228, 228, 232), rgb(58, 58, 62))
}

pub fn border_color(mode: ThemeMode) -> Color32 {
    pick(mode, rgb(216, 216, 219), rgb(60, 60, 63))
}

pub fn gridline_color(mode: ThemeMode) -> Color32 {
    pick(mode, rgb(236, 236, 239), rgb(46, 46, 49))
}

pub fn input_bg(mode: ThemeMode) -> Color32 {
    pick(mode, Color32::WHITE, rgb(30, 30, 32))
}

pub fn apply_theme(ctx: &Context, mode: ThemeMode) {
    let mut v = match mode {
        ThemeMode::Light => Visuals::light(),
        ThemeMode::Dark => Visuals::dark(),
    };
    let text = text_color(mode);
    let accent = accent_color(mode);
    let radius = CornerRadius::same(6);

    v.panel_fill = chrome_bg(mode);
    v.window_fill = pick(mode, rgb(250, 250, 250), rgb(40, 40, 42));
    v.extreme_bg_color = input_bg(mode);
    v.faint_bg_color = zebra_row_bg(mode);
    v.code_bg_color = canvas_bg(mode);
    v.window_stroke = Stroke::new(1.0_f32, pick(mode, rgb(205, 205, 209), rgb(72, 72, 76)));
    v.window_shadow = Shadow {
        offset: [0, 12],
        blur: 36,
        spread: 0,
        color: pick(
            mode,
            Color32::from_black_alpha(48),
            Color32::from_black_alpha(150),
        ),
    };
    v.popup_shadow = Shadow {
        offset: [0, 4],
        blur: 16,
        spread: 0,
        color: pick(
            mode,
            Color32::from_black_alpha(32),
            Color32::from_black_alpha(120),
        ),
    };
    v.selection.bg_fill = pick(mode, rgb(198, 222, 255), rgb(40, 80, 140));
    v.selection.stroke = Stroke::new(1.0_f32, accent);
    v.hyperlink_color = accent;

    v.widgets.noninteractive.bg_fill = chrome_bg(mode);
    v.widgets.noninteractive.weak_bg_fill = chrome_bg(mode);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, border_color(mode));
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, text);
    v.widgets.noninteractive.corner_radius = radius;

    v.widgets.inactive.bg_fill = pick(mode, Color32::WHITE, rgb(72, 72, 76));
    v.widgets.inactive.weak_bg_fill = pick(mode, Color32::WHITE, rgb(72, 72, 76));
    v.widgets.inactive.bg_stroke =
        Stroke::new(1.0_f32, pick(mode, rgb(206, 206, 211), rgb(86, 86, 90)));
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, text);
    v.widgets.inactive.corner_radius = radius;
    v.widgets.inactive.expansion = 0.0;

    v.widgets.hovered.bg_fill = pick(mode, rgb(247, 247, 249), rgb(84, 84, 88));
    v.widgets.hovered.weak_bg_fill = pick(mode, rgb(247, 247, 249), rgb(84, 84, 88));
    v.widgets.hovered.bg_stroke =
        Stroke::new(1.0_f32, pick(mode, rgb(186, 186, 192), rgb(104, 104, 110)));
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, text);
    v.widgets.hovered.corner_radius = radius;
    v.widgets.hovered.expansion = 0.0;

    v.widgets.active.bg_fill = pick(mode, rgb(232, 232, 236), rgb(98, 98, 104));
    v.widgets.active.weak_bg_fill = pick(mode, rgb(232, 232, 236), rgb(98, 98, 104));
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, accent);
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, text);
    v.widgets.active.corner_radius = radius;
    v.widgets.active.expansion = 0.0;

    v.widgets.open = v.widgets.active;

    v.striped = true;
    v.indent_has_left_vline = false;
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    ctx.set_visuals(v);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = vec2(7.0, 6.0);
    style.spacing.button_padding = vec2(9.0, 2.5);
    style.spacing.window_margin = Margin::same(16);
    style.spacing.menu_margin = Margin::same(8);
    style.spacing.interact_size = vec2(32.0, 21.0);
    style.spacing.indent = 16.0;
    style.spacing.scroll = egui::style::ScrollStyle::floating();

    style
        .text_styles
        .insert(TextStyle::Heading, FontId::proportional(16.0));
    style
        .text_styles
        .insert(TextStyle::Body, FontId::proportional(13.0));
    style
        .text_styles
        .insert(TextStyle::Button, FontId::proportional(12.2));
    style
        .text_styles
        .insert(TextStyle::Monospace, FontId::monospace(12.3));
    style
        .text_styles
        .insert(TextStyle::Small, FontId::proportional(11.2));

    ctx.set_style(style);
}


pub fn card_frame(mode: ThemeMode) -> Frame {
    Frame::new()
        .fill(canvas_bg(mode))
        .stroke(Stroke::new(1.0_f32, border_color(mode)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(10, 8))
}

pub fn alert_frame(color: Color32, mode: ThemeMode) -> Frame {
    let alpha = match mode {
        ThemeMode::Light => 18,
        ThemeMode::Dark => 34,
    };
    let fill = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha);
    let stroke_color = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 90);
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, stroke_color))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(10, 6))
}

pub const ACTION_BUTTON_HEIGHT: f32 = 22.0;

pub fn primary_button(text: &str, mode: ThemeMode) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).color(Color32::WHITE))
        .fill(accent_color(mode))
        .stroke(Stroke::new(1.0_f32, accent_color(mode)))
        .corner_radius(CornerRadius::same(5))
        .min_size(vec2(56.0, ACTION_BUTTON_HEIGHT))
}

pub fn secondary_button(text: &str, mode: ThemeMode) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).color(text_color(mode)))
        .fill(pick(mode, Color32::WHITE, rgb(72, 72, 76)))
        .stroke(Stroke::new(
            1.0_f32,
            pick(mode, rgb(206, 206, 211), rgb(86, 86, 90)),
        ))
        .corner_radius(CornerRadius::same(5))
        .min_size(vec2(56.0, ACTION_BUTTON_HEIGHT))
}

pub fn danger_button(text: &str, mode: ThemeMode) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).color(Color32::WHITE))
        .fill(error_color(mode))
        .stroke(Stroke::new(1.0_f32, error_color(mode)))
        .corner_radius(CornerRadius::same(5))
        .min_size(vec2(62.0, ACTION_BUTTON_HEIGHT))
}

pub fn compact_button(text: &str, mode: ThemeMode) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).small().color(text_color(mode)))
        .fill(pick(mode, Color32::WHITE, rgb(66, 66, 70)))
        .stroke(Stroke::new(
            1.0_f32,
            pick(mode, rgb(206, 206, 211), rgb(84, 84, 88)),
        ))
        .corner_radius(CornerRadius::same(4))
        .min_size(vec2(40.0, 19.0))
}

pub fn shortcut_action_button(
    ui: &mut Ui,
    action_label: &str,
    shortcut: &str,
    enabled: bool,
    mode: ThemeMode,
) -> egui::Response {
    let mut job = egui::text::LayoutJob::default();
    let base_accent = accent_color(mode);
    let fg_main = if enabled {
        Color32::WHITE
    } else {
        Color32::from_white_alpha(155)
    };
    let fg_kbd = if enabled {
        Color32::from_white_alpha(205)
    } else {
        Color32::from_white_alpha(125)
    };
    job.append(
        action_label,
        0.0,
        egui::TextFormat {
            font_id: FontId::proportional(11.4),
            color: fg_main,
            ..Default::default()
        },
    );
    job.append(
        &format!("  {shortcut}"),
        0.0,
        egui::TextFormat {
            font_id: FontId::proportional(10.5),
            color: fg_kbd,
            ..Default::default()
        },
    );

    let galley = ui.fonts(|f| f.layout_job(job));
    let pad_x = 9.0_f32;
    let size = vec2((galley.size().x + pad_x * 2.0).max(70.0), 20.0);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);

    if ui.is_rect_visible(rect) {
        let fill = if !enabled {
            Color32::from_rgba_unmultiplied(
                base_accent.r(),
                base_accent.g(),
                base_accent.b(),
                match mode {
                    ThemeMode::Light => 105,
                    ThemeMode::Dark => 90,
                },
            )
        } else if resp.is_pointer_button_down_on() {
            pick(mode, rgb(0, 96, 212), rgb(0, 108, 224))
        } else if resp.hovered() {
            pick(mode, rgb(0, 110, 238), rgb(28, 145, 255))
        } else {
            base_accent
        };

        let p = ui.painter();
        p.rect_filled(rect, CornerRadius::same(5), fill);
        let text_pos = pos2(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        );
        p.galley(text_pos, galley, fg_main);
    }

    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    resp
}

pub fn modal_title(text: impl Into<String>) -> RichText {
    RichText::new(text.into()).size(13.0).strong()
}

pub fn style_context_menu(ui: &mut Ui, mode: ThemeMode) {
    ui.set_min_width(196.0);
    ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
    ui.spacing_mut().button_padding = vec2(12.0, 5.0);
    ui.spacing_mut().interact_size.y = 24.0;

    let hover_bg = pick(mode, rgb(224, 228, 236), rgb(78, 82, 92));
    let active_bg = pick(mode, rgb(206, 212, 224), rgb(96, 100, 112));
    let radius = CornerRadius::same(5);

    let w = &mut ui.visuals_mut().widgets;
    w.hovered.bg_fill = hover_bg;
    w.hovered.weak_bg_fill = hover_bg;
    w.hovered.bg_stroke = Stroke::NONE;
    w.hovered.corner_radius = radius;

    w.active.bg_fill = active_bg;
    w.active.weak_bg_fill = active_bg;
    w.active.bg_stroke = Stroke::NONE;
    w.active.corner_radius = radius;
}

pub fn pill_badge(ui: &mut Ui, text: &str, bg: Color32, fg: Color32) {
    Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(6, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text).small().color(fg));
        });
}

pub fn search_field(ui: &mut Ui, text: &mut String, hint: &str, mode: ThemeMode) -> egui::Response {
    Frame::new()
        .fill(input_bg(mode))
        .stroke(Stroke::new(1.0_f32, border_color(mode)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin {
            left: 24,
            right: 6,
            top: 3,
            bottom: 3,
        })
        .show(ui, |ui| {
            let resp = ui.add(
                TextEdit::singleline(text)
                    .font(FontId::proportional(12.1))
                    .frame(false)
                    .hint_text(hint)
                    .desired_width(ui.available_width()),
            );
            let c = pos2(resp.rect.min.x - 13.0, resp.rect.center().y);
            let muted = muted_text_color(mode);
            ui.painter()
                .circle_stroke(pos2(c.x - 1.0, c.y - 1.0), 4.0_f32, Stroke::new(1.3_f32, muted));
            ui.painter().line_segment(
                [pos2(c.x + 2.0, c.y + 2.0), pos2(c.x + 5.0, c.y + 5.0)],
                Stroke::new(1.5_f32, muted),
            );
            resp
        })
        .inner
}

pub fn segmented_control(
    ui: &mut Ui,
    id_salt: &str,
    items: &[&str],
    selected: usize,
    mode: ThemeMode,
) -> Option<usize> {
    let font = FontId::proportional(12.0);
    let pad = 10.0_f32;
    let h = 22.0_f32;
    let galleys: Vec<_> = items
        .iter()
        .map(|t| {
            ui.painter()
                .layout_no_wrap((*t).to_string(), font.clone(), text_color(mode))
        })
        .collect();
    let seg_w = galleys
        .iter()
        .map(|g| g.size().x + pad * 2.0)
        .fold(0.0_f32, f32::max);
    let total = vec2(seg_w * items.len() as f32 + 4.0, h);
    let (rect, _) = ui.allocate_exact_size(total, Sense::hover());
    let painter = ui.painter().clone();
    painter.rect_filled(rect, CornerRadius::same(7), subtle_surface(mode));

    let mut clicked = None;
    for (i, g) in galleys.into_iter().enumerate() {
        let r = Rect::from_min_size(
            pos2(rect.min.x + 2.0 + seg_w * i as f32, rect.min.y + 2.0),
            vec2(seg_w, h - 4.0),
        );
        let resp = ui.interact(r, ui.id().with(id_salt).with(i), Sense::click());
        if i == selected {
            painter.rect_filled(r, CornerRadius::same(5), pick(mode, Color32::WHITE, rgb(100, 100, 106)));
            painter.rect_stroke(
                r,
                CornerRadius::same(5),
                Stroke::new(0.5_f32, pick(mode, rgb(200, 200, 205), rgb(112, 112, 118))),
                StrokeKind::Inside,
            );
        } else if resp.hovered() {
            painter.rect_filled(r, CornerRadius::same(5), hover_overlay(mode));
        }
        let pos = r.center() - g.size() * 0.5;
        painter.galley(pos, g, text_color(mode));
        if resp.clicked() {
            clicked = Some(i);
        }
    }
    clicked
}

#[allow(dead_code)]
pub struct CodeEditorOutput {
    pub content_height: f32,
}

#[allow(dead_code)]
pub fn rounded_code_editor(
    ui: &mut Ui,
    id_salt: &str,
    text: &mut String,
    height: f32,
    hint: &str,
    mode: ThemeMode,
) -> CodeEditorOutput {
    let row_h = ui.text_style_height(&TextStyle::Monospace);
    let content_height = Frame::new()
        .fill(input_bg(mode))
        .stroke(Stroke::new(1.0_f32, border_color(mode)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ScrollArea::vertical()
                .id_salt(id_salt)
                .max_height(height)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let avail_w = ui.available_width();
                    let out = TextEdit::multiline(text)
                        .code_editor()
                        .frame(false)
                        .hint_text(hint)
                        .desired_width(avail_w)
                        .min_size(vec2(avail_w, height.max(row_h)))
                        .show(ui);
                    out.galley.size().y.max(row_h)
                })
                .inner
        })
        .inner;

    CodeEditorOutput { content_height }
}

pub fn render_code_editor_with_gutter(
    ui: &mut Ui,
    id_salt: &str,
    text: &mut String,
    height: f32,
    hint: &str,
    lock_focus: bool,
    mode: ThemeMode,
) -> egui::Response {
    let out = crate::ui::code_editor::render_highlighted_code_editor(
        ui,
        crate::ui::code_editor::CodeEditorParams {
            editor_id: egui::Id::new("code_editor_input").with(id_salt),
            scroll_id: id_salt.to_string(),
            text,
            height,
            hint,
            lock_focus,
            theme: mode,
            bg_color: canvas_bg(mode),
            min_gutter_width: 34.0,
            handle_smart_editing: true,
            force_scroll_to_caret: false,
        },
    );
    out.text_edit_output.response
}

pub fn render_modal_backdrop(ctx: &Context, id_salt: &str, mode: ThemeMode) {
    let screen = ctx.screen_rect();
    let color = pick(
        mode,
        Color32::from_black_alpha(36),
        Color32::from_black_alpha(110),
    );
    egui::Area::new(egui::Id::new(id_salt))
        .order(Order::Middle)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(rect, 0.0_f32, color);
        });
}

pub fn type_tag_color(tag: &str, mode: ThemeMode) -> Color32 {
    match tag {
        "String" | "Symbol" => pick(mode, rgb(196, 26, 22), rgb(252, 106, 93)),
        "Int32" | "Int64" | "Double" | "Decimal128" => pick(mode, rgb(28, 0, 207), rgb(208, 191, 105)),
        "ObjectId" => pick(mode, rgb(112, 61, 170), rgb(178, 129, 235)),
        "Boolean" => pick(mode, rgb(170, 13, 145), rgb(252, 95, 163)),
        "Date" | "Timestamp" => pick(mode, rgb(11, 110, 128), rgb(103, 183, 164)),
        "Null" | "Undefined" => muted_text_color(mode),
        _ => text_color(mode),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_os = "macos")]
    fn discovers_pingfang_sc_regular_on_macos() {
        if let Some((path, idx, _)) = load_pingfang_sc() {
            assert!(path.exists());
            assert!(idx < 32);
        }
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn discovers_menlo_regular_on_macos() {
        let (label, path, idx, bytes) =
            load_english_font().expect("Menlo.ttc should be available on macOS");
        assert_eq!(label, "Menlo");
        assert!(path.exists());
        assert!(!bytes.is_empty());
        assert_eq!(idx, 0);
    }

    #[test]
    fn find_ttc_face_index_handles_malformed_and_overflowing_headers_without_panicking() {
        let mut huge_count = Vec::from(*b"ttcf\x00\x01\x00\x00\xff\xff\xff\xff");
        huge_count.extend_from_slice(&[0u8; 16]);
        assert_eq!(find_ttc_face_index(&huge_count, &["Menlo"]), None);

        let mut huge_offset = Vec::from(*b"ttcf\x00\x01\x00\x00\x00\x00\x00\x01\xff\xff\xff\xff");
        huge_offset.extend_from_slice(&[0u8; 16]);
        assert_eq!(find_ttc_face_index(&huge_offset, &["Menlo"]), None);

        assert_eq!(find_ttc_face_index(b"ttcf", &["Menlo"]), None);
    }
}
