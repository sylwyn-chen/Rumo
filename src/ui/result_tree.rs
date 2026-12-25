use std::collections::HashSet;

use egui::{
    pos2, vec2, Align2, Color32, FontId, Frame, Id, Key, Margin, Modifiers, Rect, RichText,
    ScrollArea, Sense, Stroke, Ui,
};
use mongodb::bson::Bson;

use crate::config::ThemeMode;
use crate::i18n::Language;
use crate::mongo::filter_builder::FieldConditionContext;
use crate::mongo::{
    bson_to_pretty_extjson, document_to_pretty_extjson, format_bson_summary,
    format_bson_summary_for, format_bson_type_tag, DocumentItem,
};
use crate::ui::filter_menu::render_field_condition_submenu;
use crate::ui::icons::{bson_icon, paint_icon_opt, IconKind};
use crate::ui::result_view::ResultAction;
use crate::ui::theme::{
    border_color, canvas_bg, gridline_color, header_bar_bg, muted_text_color, row_hover_bg,
    row_selected_bg, row_selected_unfocused_bg, selected_text_color, style_context_menu,
    text_color, type_tag_color, zebra_row_bg,
};

struct FlatTreeRow {
    node_path: String,
    parent_path: Option<String>,
    doc_index: usize,
    depth: usize,
    expandable: bool,
    expanded: bool,
    icon: IconKind,
    key_text: String,
    raw_name: String,
    value_text: String,
    raw_value_copy: String,
    type_text: &'static str,
    value_color: Color32,
    condition_ctx: Option<FieldConditionContext>,
}

fn format_bson_for_copy(val: &Bson) -> String {
    match val {
        Bson::String(s) => s.clone(),
        Bson::ObjectId(oid) => format!("ObjectId(\"{}\")", oid.to_hex()),
        Bson::DateTime(dt) => dt
            .try_to_rfc3339_string()
            .unwrap_or_else(|_| dt.to_string()),
        Bson::Int32(n) => n.to_string(),
        Bson::Int64(n) => n.to_string(),
        Bson::Double(n) => n.to_string(),
        Bson::Boolean(b) => b.to_string(),
        Bson::Null => "null".to_string(),
        Bson::Document(doc) => {
            document_to_pretty_extjson(doc).unwrap_or_else(|_| format!("{doc:?}"))
        }
        Bson::Array(_) => bson_to_pretty_extjson(val)
            .unwrap_or_else(|_| format_bson_summary(val)),
        _ => format_bson_summary(val),
    }
}

fn encode_node_segment(seg: &str) -> String {
    let mut out = String::with_capacity(seg.len());
    for ch in seg.chars() {
        match ch {
            '%' => out.push_str("%25"),
            '.' => out.push_str("%2E"),
            '[' => out.push_str("%5B"),
            ']' => out.push_str("%5D"),
            _ => out.push(ch),
        }
    }
    out
}

fn collect_flat_rows(
    docs: &[DocumentItem],
    skip: u64,
    expanded_nodes: &HashSet<String>,
    theme: ThemeMode,
    lang: Language,
) -> Vec<FlatTreeRow> {
    let mut rows = Vec::new();
    for (idx, item) in docs.iter().enumerate() {
        let doc_path = format!("doc:{idx}");
        let is_expanded = expanded_nodes.contains(&doc_path);
        let doc_num = skip + idx as u64 + 1;
        let id_str = item.id_summary_for(lang);
        let key_text = format!("#{doc_num}  {id_str}");
        let value_text = match lang {
            Language::Zh => format!("{} 个字段", item.document.len()),
            Language::En => format!("{} fields", item.document.len()),
        };

        rows.push(FlatTreeRow {
            node_path: doc_path.clone(),
            parent_path: None,
            doc_index: idx,
            depth: 0,
            expandable: !item.document.is_empty(),
            expanded: is_expanded,
            icon: IconKind::BsonObject,
            key_text,
            raw_name: id_str,
            value_text,
            raw_value_copy: item.pretty_json.clone(),
            type_text: "Object",
            value_color: muted_text_color(theme),
            condition_ctx: None,
        });

        if is_expanded {
            for (k, v) in &item.document {
                let encoded_k = encode_node_segment(k);
                push_bson_rows(
                    &mut rows,
                    idx,
                    Some(doc_path.clone()),
                    &format!("{doc_path}.{encoded_k}"),
                    k,
                    None,
                    None,
                    1,
                    k,
                    v,
                    expanded_nodes,
                    theme,
                    lang,
                );
            }
        }
    }
    rows
}

#[allow(clippy::too_many_arguments)]
fn push_bson_rows(
    rows: &mut Vec<FlatTreeRow>,
    doc_index: usize,
    parent_path: Option<String>,
    path: &str,
    mongo_path: &str,
    array_element_of: Option<String>,
    elem_match_parent: Option<(String, String)>,
    depth: usize,
    key: &str,
    value: &Bson,
    expanded_nodes: &HashSet<String>,
    theme: ThemeMode,
    lang: Language,
) {
    let type_text = format_bson_type_tag(value);
    let icon = bson_icon(value);
    let value_text = match value {
        Bson::Document(d) => match lang {
            Language::Zh => format!("{} 个字段", d.len()),
            Language::En => format!("{} fields", d.len()),
        },
        Bson::Array(a) => match lang {
            Language::Zh => format!("{} 项", a.len()),
            Language::En => format!("{} items", a.len()),
        },
        _ => format_bson_summary_for(value, lang),
    };
    let raw_value_copy = format_bson_for_copy(value);
    let value_color = match value {
        Bson::Document(_) | Bson::Array(_) => muted_text_color(theme),
        _ => type_tag_color(type_text, theme),
    };
    let condition_ctx = Some(FieldConditionContext {
        field_path: mongo_path.to_string(),
        value: Some(value.clone()),
        array_element_of: array_element_of.clone(),
        elem_match_parent: elem_match_parent.clone(),
    });

    match value {
        Bson::Document(sub_doc) => {
            let expandable = !sub_doc.is_empty();
            let expanded = expandable && expanded_nodes.contains(path);
            rows.push(FlatTreeRow {
                node_path: path.to_string(),
                parent_path,
                doc_index,
                depth,
                expandable,
                expanded,
                icon,
                key_text: key.to_string(),
                raw_name: key.to_string(),
                value_text,
                raw_value_copy,
                type_text,
                value_color,
                condition_ctx,
            });
            if expanded {
                for (k, v) in sub_doc {
                    let child_mongo_path = format!("{mongo_path}.{k}");
                    let child_elem_match = if let Some(arr_path) = array_element_of.as_ref() {
                        Some((arr_path.clone(), k.clone()))
                    } else if let Some((arr_path, rel_sub)) = elem_match_parent.as_ref() {
                        Some((arr_path.clone(), format!("{rel_sub}.{k}")))
                    } else {
                        None
                    };
                    let encoded_k = encode_node_segment(k);
                    push_bson_rows(
                        rows,
                        doc_index,
                        Some(path.to_string()),
                        &format!("{path}.{encoded_k}"),
                        &child_mongo_path,
                        None,
                        child_elem_match,
                        depth + 1,
                        k,
                        v,
                        expanded_nodes,
                        theme,
                        lang,
                    );
                }
            }
        }
        Bson::Array(arr) => {
            let expandable = !arr.is_empty();
            let expanded = expandable && expanded_nodes.contains(path);
            rows.push(FlatTreeRow {
                node_path: path.to_string(),
                parent_path,
                doc_index,
                depth,
                expandable,
                expanded,
                icon,
                key_text: key.to_string(),
                raw_name: key.to_string(),
                value_text,
                raw_value_copy,
                type_text,
                value_color,
                condition_ctx,
            });
            if expanded {
                for (i, elem) in arr.iter().enumerate() {
                    push_bson_rows(
                        rows,
                        doc_index,
                        Some(path.to_string()),
                        &format!("{path}[{i}]"),
                        mongo_path,
                        Some(mongo_path.to_string()),
                        None,
                        depth + 1,
                        &format!("[{i}]"),
                        elem,
                        expanded_nodes,
                        theme,
                        lang,
                    );
                }
            }
        }
        _ => {
            rows.push(FlatTreeRow {
                node_path: path.to_string(),
                parent_path,
                doc_index,
                depth,
                expandable: false,
                expanded: false,
                icon,
                key_text: key.to_string(),
                raw_name: key.to_string(),
                value_text,
                raw_value_copy,
                type_text,
                value_color,
                condition_ctx,
            });
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct TreeScrollMetrics {
    offset_y: f32,
    avail_h_before: f32,
    inner_h: f32,
}

fn compute_minimal_scroll_offset(
    current_offset: f32,
    viewport_h: f32,
    content_h: f32,
    row_idx: usize,
    row_h: f32,
) -> Option<f32> {
    const EPS: f32 = 0.01;
    let viewport_h = viewport_h.max(0.0);
    let max_offset = (content_h - viewport_h).max(0.0);
    let clamped_current = current_offset.clamp(0.0, max_offset);
    let row_top = (row_idx as f32) * row_h;
    let row_bottom = row_top + row_h;

    if viewport_h <= row_h {
        let target = row_top.clamp(0.0, max_offset);
        return ((target - clamped_current).abs() > EPS).then_some(target);
    }

    let target = if row_top < clamped_current - EPS {
        row_top.clamp(0.0, max_offset)
    } else if row_bottom > clamped_current + viewport_h + EPS {
        (row_bottom - viewport_h).clamp(0.0, max_offset)
    } else {
        return None;
    };

    ((target - clamped_current).abs() > EPS).then_some(target)
}

#[allow(clippy::too_many_arguments)]
pub fn render_result_tree(
    ui: &mut Ui,
    tab_id: u64,
    docs: &[DocumentItem],
    selected_index: &mut Option<usize>,
    selected_tree_path: &mut Option<String>,
    expanded_nodes: &mut HashSet<String>,
    skip: u64,
    allow_keyboard_nav: bool,
    theme: ThemeMode,
    lang: Language,
) -> ResultAction {
    let mut action = ResultAction::None;

    let total_w = ui.available_width().max(360.0);
    let type_w = 104.0_f32;
    let key_w = ((total_w - type_w) * 0.36).clamp(185.0, 420.0);
    let val_w = (total_w - key_w - type_w).max(120.0);

    let header_h = 26.0_f32;
    let (hdr_rect, _) = ui.allocate_exact_size(vec2(total_w, header_h), Sense::hover());
    {
        let p = ui.painter();
        p.rect_filled(hdr_rect, 0.0_f32, header_bar_bg(theme));
        let col1_x = hdr_rect.min.x + key_w;
        let col2_x = col1_x + val_w;
        p.line_segment(
            [
                pos2(hdr_rect.min.x, hdr_rect.max.y),
                pos2(hdr_rect.max.x, hdr_rect.max.y),
            ],
            Stroke::new(1.0_f32, border_color(theme)),
        );
        let v_stroke = Stroke::new(1.0_f32, gridline_color(theme));
        p.line_segment(
            [
                pos2(col1_x, hdr_rect.min.y + 5.0),
                pos2(col1_x, hdr_rect.max.y - 5.0),
            ],
            v_stroke,
        );
        p.line_segment(
            [
                pos2(col2_x, hdr_rect.min.y + 5.0),
                pos2(col2_x, hdr_rect.max.y - 5.0),
            ],
            v_stroke,
        );

        let fg = muted_text_color(theme);
        let font = FontId::proportional(11.6);
        p.text(
            pos2(hdr_rect.min.x + 12.0, hdr_rect.center().y),
            Align2::LEFT_CENTER,
            "Key",
            font.clone(),
            fg,
        );
        p.text(
            pos2(col1_x + 10.0, hdr_rect.center().y),
            Align2::LEFT_CENTER,
            "Value",
            font.clone(),
            fg,
        );
        p.text(
            pos2(col2_x + 10.0, hdr_rect.center().y),
            Align2::LEFT_CENTER,
            "Type",
            font,
            fg,
        );
    }

    if docs.is_empty() {
        Frame::new()
            .fill(canvas_bg(theme))
            .inner_margin(Margin::same(32))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(ui.available_height());
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(lang.t("没有匹配的文档", "No matching documents"))
                            .color(muted_text_color(theme)),
                    );
                });
            });
        return action;
    }

    let rows = collect_flat_rows(docs, skip, expanded_nodes, theme, lang);

    let mut scroll_target_row: Option<usize> = None;
    let mut toggle_path: Option<String> = None;

    if allow_keyboard_nav && !ui.ctx().wants_keyboard_input() && !rows.is_empty() {
        let cur_row_idx = selected_tree_path
            .as_deref()
            .and_then(|p| rows.iter().position(|r| r.node_path == p))
            .or_else(|| {
                selected_index.and_then(|doc_idx| {
                    rows.iter()
                        .position(|r| r.depth == 0 && r.doc_index == doc_idx)
                })
            });

        let key_down = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown));
        let key_up = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp));
        let key_right = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowRight));
        let key_left = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowLeft));

        if key_down {
            let next_idx = match cur_row_idx {
                Some(i) => (i + 1).min(rows.len() - 1),
                None => 0,
            };
            *selected_tree_path = Some(rows[next_idx].node_path.clone());
            *selected_index = Some(rows[next_idx].doc_index);
            scroll_target_row = Some(next_idx);
        } else if key_up {
            let prev_idx = match cur_row_idx {
                Some(i) => i.saturating_sub(1),
                None => 0,
            };
            *selected_tree_path = Some(rows[prev_idx].node_path.clone());
            *selected_index = Some(rows[prev_idx].doc_index);
            scroll_target_row = Some(prev_idx);
        } else if key_right {
            if let Some(i) = cur_row_idx {
                let row = &rows[i];
                if row.expandable && !row.expanded {
                    toggle_path = Some(row.node_path.clone());
                    scroll_target_row = Some(i);
                } else if row.expandable
                    && row.expanded
                    && i + 1 < rows.len()
                    && rows[i + 1].parent_path.as_deref() == Some(row.node_path.as_str())
                {
                    *selected_tree_path = Some(rows[i + 1].node_path.clone());
                    *selected_index = Some(rows[i + 1].doc_index);
                    scroll_target_row = Some(i + 1);
                }
            } else {
                *selected_tree_path = Some(rows[0].node_path.clone());
                *selected_index = Some(rows[0].doc_index);
                scroll_target_row = Some(0);
            }
        } else if key_left {
            if let Some(i) = cur_row_idx {
                let row = &rows[i];
                if row.expandable && row.expanded {
                    toggle_path = Some(row.node_path.clone());
                    scroll_target_row = Some(i);
                } else if let Some(parent) = &row.parent_path {
                    if let Some(p_idx) = rows.iter().position(|r| &r.node_path == parent) {
                        *selected_tree_path = Some(rows[p_idx].node_path.clone());
                        *selected_index = Some(rows[p_idx].doc_index);
                        scroll_target_row = Some(p_idx);
                    }
                }
            }
        }
    }

    let mut expand_all_docs = false;
    let mut collapse_all_docs = false;
    let mut copy_text: Option<(String, &'static str)> = None;

    let row_h = 24.0_f32;
    let scroll_id = format!("result_treegrid_scroll_{tab_id}");
    let metrics_id = Id::new(("result_treegrid_scroll_metrics", tab_id));
    Frame::new()
        .fill(canvas_bg(theme))
        .inner_margin(Margin::same(0))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let avail_h_before = ui.available_height().max(0.0);
            let prev_metrics: Option<TreeScrollMetrics> =
                ui.ctx().data(|d| d.get_temp(metrics_id));
            let viewport_h = prev_metrics
                .filter(|m| (m.avail_h_before - avail_h_before).abs() < 0.5 && m.inner_h > 0.0)
                .map(|m| m.inner_h)
                .unwrap_or(avail_h_before);
            let current_offset = prev_metrics.map(|m| m.offset_y).unwrap_or(0.0);
            let content_h = (rows.len() as f32) * row_h;

            let mut scroll_area = ScrollArea::vertical()
                .id_salt(scroll_id)
                .auto_shrink([false, false]);

            if let Some(target_idx) = scroll_target_row {
                if let Some(desired) = compute_minimal_scroll_offset(
                    current_offset,
                    viewport_h,
                    content_h,
                    target_idx,
                    row_h,
                ) {
                    scroll_area = scroll_area.vertical_scroll_offset(desired);
                }
            }

            let scroll_out = scroll_area.show_rows(ui, row_h, rows.len(), |ui, row_range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for row_idx in row_range {
                    let row = &rows[row_idx];
                    let is_row_selected = selected_tree_path
                        .as_deref()
                        .is_some_and(|p| p == row.node_path)
                        || (selected_tree_path.is_none()
                            && row.depth == 0
                            && *selected_index == Some(row.doc_index));

                    let (rect, resp) = ui.allocate_exact_size(vec2(total_w, row_h), Sense::click());

                    let col1_x = rect.min.x + key_w;
                    let col2_x = col1_x + val_w;
                    let indent_x = rect.min.x + 10.0 + (row.depth as f32) * 16.0;
                    let arrow_hit_rect = Rect::from_min_max(
                        pos2(indent_x - 3.0, rect.min.y),
                        pos2(indent_x + 14.0, rect.max.y),
                    );

                    if ui.is_rect_visible(rect) {
                        let active_selected = is_row_selected && allow_keyboard_nav;
                        let bg = if active_selected {
                            row_selected_bg(theme)
                        } else if is_row_selected {
                            row_selected_unfocused_bg(theme)
                        } else if resp.hovered() {
                            row_hover_bg(theme)
                        } else if row_idx % 2 == 1 {
                            zebra_row_bg(theme)
                        } else {
                            canvas_bg(theme)
                        };
                        let p = ui.painter();
                        p.rect_filled(rect, 0.0_f32, bg);

                        let sel_tint = active_selected.then_some(selected_text_color(theme));
                        let cy = rect.center().y;

                        if row.expandable {
                            let ar =
                                Rect::from_center_size(pos2(indent_x + 5.0, cy), vec2(11.0, 11.0));
                            paint_icon_opt(
                                p,
                                ar,
                                if row.expanded {
                                    IconKind::ChevronDown
                                } else {
                                    IconKind::ChevronRight
                                },
                                theme,
                                sel_tint,
                            );
                        }

                        let icon_r =
                            Rect::from_center_size(pos2(indent_x + 21.0, cy), vec2(15.0, 15.0));
                        paint_icon_opt(p, icon_r, row.icon, theme, sel_tint);

                        let key_clip = Rect::from_min_max(
                            pos2(indent_x + 33.0, rect.min.y),
                            pos2((col1_x - 8.0).max(indent_x + 40.0), rect.max.y),
                        );
                        let key_color = if active_selected {
                            selected_text_color(theme)
                        } else {
                            text_color(theme)
                        };
                        p.with_clip_rect(key_clip).text(
                            pos2(indent_x + 33.0, cy),
                            Align2::LEFT_CENTER,
                            &row.key_text,
                            FontId::monospace(12.1),
                            key_color,
                        );

                        let val_clip = Rect::from_min_max(
                            pos2(col1_x + 10.0, rect.min.y),
                            pos2((col2_x - 8.0).max(col1_x + 20.0), rect.max.y),
                        );
                        let val_color = if active_selected {
                            Color32::from_white_alpha(235)
                        } else {
                            row.value_color
                        };
                        p.with_clip_rect(val_clip).text(
                            pos2(col1_x + 10.0, cy),
                            Align2::LEFT_CENTER,
                            &row.value_text,
                            FontId::monospace(12.0),
                            val_color,
                        );

                        let type_clip = Rect::from_min_max(
                            pos2(col2_x + 10.0, rect.min.y),
                            pos2(rect.max.x - 8.0, rect.max.y),
                        );
                        let type_color = if active_selected {
                            Color32::from_white_alpha(200)
                        } else {
                            muted_text_color(theme)
                        };
                        p.with_clip_rect(type_clip).text(
                            pos2(col2_x + 10.0, cy),
                            Align2::LEFT_CENTER,
                            row.type_text,
                            FontId::proportional(11.4),
                            type_color,
                        );

                        if !active_selected {
                            let v_stroke = Stroke::new(1.0_f32, gridline_color(theme));
                            p.line_segment(
                                [pos2(col1_x, rect.min.y), pos2(col1_x, rect.max.y)],
                                v_stroke,
                            );
                            p.line_segment(
                                [pos2(col2_x, rect.min.y), pos2(col2_x, rect.max.y)],
                                v_stroke,
                            );
                        }
                    }

                    if resp.clicked() {
                        if let Some(focused) = ui.memory(|m| m.focused()) {
                            ui.memory_mut(|m| m.surrender_focus(focused));
                        }
                        *selected_index = Some(row.doc_index);
                        *selected_tree_path = Some(row.node_path.clone());
                        if row.expandable {
                            let clicked_arrow = resp
                                .interact_pointer_pos()
                                .is_some_and(|pos| arrow_hit_rect.contains(pos));
                            if clicked_arrow {
                                toggle_path = Some(row.node_path.clone());
                            }
                        }
                    }

                    if resp.secondary_clicked() {
                        *selected_index = Some(row.doc_index);
                        *selected_tree_path = Some(row.node_path.clone());
                    }

                    if resp.double_clicked() {
                        *selected_index = Some(row.doc_index);
                        *selected_tree_path = Some(row.node_path.clone());
                        if row.expandable {
                            toggle_path = Some(row.node_path.clone());
                        }
                    }

                    let raw_name = row.raw_name.clone();
                    let raw_val = row.raw_value_copy.clone();
                    let row_doc_idx = row.doc_index;
                    let row_path_for_menu = row.node_path.clone();
                    let row_expandable = row.expandable;
                    let row_expanded = row.expanded;
                    let row_cond_ctx = row.condition_ctx.clone();
                    resp.context_menu(|ui| {
                        style_context_menu(ui, theme);
                        if ui
                            .button(lang.t("查看 / 编辑文档", "View / Edit Document"))
                            .clicked()
                        {
                            *selected_index = Some(row_doc_idx);
                            action = ResultAction::EditDocument(row_doc_idx);
                            ui.close_menu();
                        }
                        ui.separator();
                        if let Some(ref fctx) = row_cond_ctx {
                            if let Some(entry) =
                                render_field_condition_submenu(ui, fctx, theme, lang)
                            {
                                action = ResultAction::AddFilterCondition(entry);
                            }
                            ui.separator();
                        }
                        if ui.button(lang.t("复制字段名", "Copy Name")).clicked() {
                            copy_text = Some((raw_name.clone(), "name"));
                            ui.close_menu();
                        }
                        if ui.button(lang.t("复制字段值", "Copy Value")).clicked() {
                            copy_text = Some((raw_val.clone(), "value"));
                            ui.close_menu();
                        }
                        if ui
                            .button(lang.t("复制整条文档 JSON", "Copy Document JSON"))
                            .clicked()
                        {
                            action = ResultAction::CopyJson(row_doc_idx);
                            ui.close_menu();
                        }
                        ui.separator();
                        if row_expandable {
                            let lbl = if row_expanded {
                                lang.t("折叠节点 (←)", "Collapse (←)")
                            } else {
                                lang.t("展开节点 (→)", "Expand (→)")
                            };
                            if ui.button(lbl).clicked() {
                                toggle_path = Some(row_path_for_menu.clone());
                                ui.close_menu();
                            }
                        }
                        if ui
                            .button(lang.t("展开全部顶层文档", "Expand All Documents"))
                            .clicked()
                        {
                            expand_all_docs = true;
                            ui.close_menu();
                        }
                        if ui.button(lang.t("折叠全部", "Collapse All")).clicked() {
                            collapse_all_docs = true;
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button(lang.t("删除文档", "Delete Document")).clicked() {
                            *selected_index = Some(row_doc_idx);
                            action = ResultAction::DeleteDocument(row_doc_idx);
                            ui.close_menu();
                        }
                    });
                }
            });

            ui.ctx().data_mut(|d| {
                d.insert_temp(
                    metrics_id,
                    TreeScrollMetrics {
                        offset_y: scroll_out.state.offset.y,
                        avail_h_before,
                        inner_h: scroll_out.inner_rect.height(),
                    },
                );
            });
        });

    let mut tree_mutated = false;
    if let Some(path) = toggle_path {
        if !expanded_nodes.remove(&path) {
            expanded_nodes.insert(path);
        }
        tree_mutated = true;
    }
    if expand_all_docs {
        for idx in 0..docs.len() {
            expanded_nodes.insert(format!("doc:{idx}"));
        }
        tree_mutated = true;
    }
    if collapse_all_docs {
        expanded_nodes.clear();
        tree_mutated = true;
    }
    if tree_mutated {
        ui.ctx().request_repaint();
    }
    if let Some((text, kind)) = copy_text {
        ui.ctx().copy_text(text);
        action = ResultAction::CopiedField(kind);
    }

    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, RawInput, Rect};
    use mongodb::bson::doc;

    fn sample_docs(count: usize) -> Vec<DocumentItem> {
        (0..count)
            .map(|i| {
                DocumentItem::from_document(doc! {
                    "_id": i as i32,
                    "name": format!("item_{i}"),
                })
            })
            .collect()
    }

    fn key_event(key: Key) -> RawInput {
        let mut raw = RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 300.0))),
            ..Default::default()
        };
        raw.events.push(Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        raw
    }

    fn idle_input(screen_h: f32) -> RawInput {
        RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, screen_h))),
            ..Default::default()
        }
    }

    #[test]
    fn minimal_scroll_offset_clamps_and_avoids_unnecessary_scroll() {
        let row_h = 24.0;
        let content_h = 50.0 * row_h;
        let viewport_h = 250.0;
        let max_offset = content_h - viewport_h;

        assert_eq!(
            compute_minimal_scroll_offset(0.0, viewport_h, content_h, 0, row_h),
            None
        );
        assert_eq!(
            compute_minimal_scroll_offset(0.0, viewport_h, content_h, 9, row_h),
            None
        );

        assert_eq!(
            compute_minimal_scroll_offset(0.0, viewport_h, content_h, 10, row_h),
            Some(264.0 - 250.0)
        );

        assert_eq!(
            compute_minimal_scroll_offset(0.0, viewport_h, content_h, 49, row_h),
            Some(max_offset)
        );

        assert_eq!(
            compute_minimal_scroll_offset(max_offset, viewport_h, content_h, 49, row_h),
            None
        );

        assert_eq!(
            compute_minimal_scroll_offset(max_offset, viewport_h, content_h, 48, row_h),
            None
        );

        let short_content = 5.0 * row_h;
        for idx in 0..5 {
            assert_eq!(
                compute_minimal_scroll_offset(0.0, viewport_h, short_content, idx, row_h),
                None
            );
        }

        let tiny = 12.0;
        let first = compute_minimal_scroll_offset(0.0, tiny, content_h, 5, row_h).unwrap();
        assert_eq!(first, 120.0);
        assert_eq!(
            compute_minimal_scroll_offset(first, tiny, content_h, 5, row_h),
            None
        );
    }

    #[test]
    fn headless_arrow_down_at_bottom_does_not_jump() {
        let ctx = egui::Context::default();
        let docs = sample_docs(40);
        let tab_id = 77_u64;
        let metrics_id = Id::new(("result_treegrid_scroll_metrics", tab_id));
        let mut selected_index = Some(0);
        let mut selected_tree_path = Some("doc:0".to_string());
        let mut expanded_nodes = HashSet::new();
        let screen_h = 275.0_f32;

        let run = |raw: RawInput,
                   sel_idx: &mut Option<usize>,
                   sel_path: &mut Option<String>,
                   exp: &mut HashSet<String>|
         -> (TreeScrollMetrics, Vec<(String, f32)>) {
            let out = ctx.run(raw, |ctx| {
                egui::CentralPanel::default()
                    .frame(Frame::new().inner_margin(Margin::same(0)))
                    .show(ctx, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        render_result_tree(
                            ui,
                            tab_id,
                            &docs,
                            sel_idx,
                            sel_path,
                            exp,
                            0,
                            true,
                            ThemeMode::Dark,
                            Language::Zh,
                        );
                    });
            });
            fn collect_doc_ys(shape: &egui::epaint::Shape, out: &mut Vec<(String, f32)>) {
                match shape {
                    egui::epaint::Shape::Text(t) if t.galley.text().starts_with('#') => {
                        out.push((t.galley.text().to_string(), t.pos.y));
                    }
                    egui::epaint::Shape::Vec(v) => {
                        for child in v {
                            collect_doc_ys(child, out);
                        }
                    }
                    _ => {}
                }
            }
            let mut row_ys = Vec::new();
            for cs in &out.shapes {
                collect_doc_ys(&cs.shape, &mut row_ys);
            }
            let metrics = ctx
                .data(|d| d.get_temp::<TreeScrollMetrics>(metrics_id))
                .expect("metrics saved");
            (metrics, row_ys)
        };

        let (m0, _) = run(
            idle_input(screen_h),
            &mut selected_index,
            &mut selected_tree_path,
            &mut expanded_nodes,
        );
        assert_eq!(m0.offset_y, 0.0);
        let expected_max = ((docs.len() as f32) * 24.0 - m0.inner_h).max(0.0);
        assert!(expected_max > 100.0);

        let mut prev_offset = m0.offset_y;
        for _ in 0..39 {
            let mut raw = key_event(Key::ArrowDown);
            raw.screen_rect = Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, screen_h)));
            let (m, _) = run(
                raw,
                &mut selected_index,
                &mut selected_tree_path,
                &mut expanded_nodes,
            );
            assert!(
                m.offset_y >= prev_offset - 0.01 && m.offset_y <= expected_max + 0.01,
                "offset moved out of monotonic bounds: prev={prev_offset}, cur={}, max={expected_max}",
                m.offset_y
            );
            prev_offset = m.offset_y;
        }
        assert_eq!(selected_index, Some(39));
        assert_eq!(selected_tree_path.as_deref(), Some("doc:39"));
        assert!((prev_offset - expected_max).abs() < 0.5);

        let (_, baseline_rows) = run(
            idle_input(screen_h),
            &mut selected_index,
            &mut selected_tree_path,
            &mut expanded_nodes,
        );
        assert!(
            baseline_rows.iter().any(|(txt, _)| txt.starts_with("#40 ")),
            "expected last row #40 to be visible, got: {baseline_rows:?}"
        );

        for _ in 0..10 {
            let mut raw = key_event(Key::ArrowDown);
            raw.screen_rect = Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, screen_h)));
            let (m_key, rows_key) = run(
                raw,
                &mut selected_index,
                &mut selected_tree_path,
                &mut expanded_nodes,
            );
            let (m_idle, rows_idle) = run(
                idle_input(screen_h),
                &mut selected_index,
                &mut selected_tree_path,
                &mut expanded_nodes,
            );
            assert_eq!(
                rows_key, baseline_rows,
                "rendered rows jumped mid-frame on ArrowDown at bottom"
            );
            assert_eq!(
                rows_idle, baseline_rows,
                "rendered rows bounced on idle frame at bottom"
            );
            assert!(
                (m_key.offset_y - expected_max).abs() < 0.5,
                "offset jumped on ArrowDown at bottom: got {}, expected {expected_max}",
                m_key.offset_y
            );
            assert!(
                (m_idle.offset_y - m_key.offset_y).abs() < 0.01,
                "offset bounced between key and idle frame: key={}, idle={}",
                m_key.offset_y,
                m_idle.offset_y
            );
        }

        let mut raw_up = key_event(Key::ArrowUp);
        raw_up.screen_rect = Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, screen_h)));
        let (m_up, rows_up) = run(
            raw_up,
            &mut selected_index,
            &mut selected_tree_path,
            &mut expanded_nodes,
        );
        assert_eq!(selected_index, Some(38));
        assert!((m_up.offset_y - expected_max).abs() < 0.5);
        assert_eq!(rows_up, baseline_rows);
    }

    #[test]
    fn headless_short_list_never_scrolls_on_arrows() {
        let ctx = egui::Context::default();
        let docs = sample_docs(8);
        let tab_id = 78_u64;
        let metrics_id = Id::new(("result_treegrid_scroll_metrics", tab_id));
        let mut selected_index = Some(0);
        let mut selected_tree_path = Some("doc:0".to_string());
        let mut expanded_nodes = HashSet::new();
        let screen_h = 400.0_f32;

        for step in 0..15 {
            let mut raw = if step == 0 {
                idle_input(screen_h)
            } else {
                key_event(Key::ArrowDown)
            };
            raw.screen_rect = Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, screen_h)));
            let _ = ctx.run(raw, |ctx| {
                egui::CentralPanel::default()
                    .frame(Frame::new().inner_margin(Margin::same(0)))
                    .show(ctx, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        render_result_tree(
                            ui,
                            tab_id,
                            &docs,
                            &mut selected_index,
                            &mut selected_tree_path,
                            &mut expanded_nodes,
                            0,
                            true,
                            ThemeMode::Dark,
                            Language::Zh,
                        );
                    });
            });
            let m = ctx
                .data(|d| d.get_temp::<TreeScrollMetrics>(metrics_id))
                .expect("metrics saved");
            assert!(
                m.offset_y.abs() < 0.01,
                "short list scrolled on step {step}: offset_y={}",
                m.offset_y
            );
        }
        assert_eq!(selected_index, Some(7));
    }

    #[test]
    fn tree_right_click_array_field_triggers_size_condition_and_nested_paths_are_exact() {
        use crate::mongo::filter_builder::FilterEntry;
        use egui::{Event, PointerButton, RawInput};
        use mongodb::bson::doc;

        let docs = vec![DocumentItem::from_document(doc! {
            "_id": 1_i32,
            "tags": ["a", "b", "c"],
            "profile": { "city": "Shanghai" },
            "items": [{ "sku": "X", "qty": 5_i32 }],
        })];
        let mut expanded = HashSet::new();
        expanded.insert("doc:0".to_string());
        expanded.insert("doc:0.profile".to_string());
        expanded.insert("doc:0.items".to_string());
        expanded.insert("doc:0.items[0]".to_string());

        let flat = collect_flat_rows(&docs, 0, &expanded, ThemeMode::Light, Language::Zh);
        let ctx_of = |path: &str| {
            flat.iter()
                .find(|r| r.node_path == path)
                .unwrap_or_else(|| panic!("row {path} missing"))
                .condition_ctx
                .clone()
        };
        assert!(ctx_of("doc:0").is_none());
        assert_eq!(ctx_of("doc:0.tags").unwrap().field_path, "tags");
        assert_eq!(ctx_of("doc:0.profile.city").unwrap().field_path, "profile.city");
        let item0 = ctx_of("doc:0.items[0]").unwrap();
        assert_eq!(item0.array_element_of.as_deref(), Some("items"));
        let qty = ctx_of("doc:0.items[0].qty").unwrap();
        assert_eq!(qty.field_path, "items.qty");
        assert_eq!(
            qty.elem_match_parent,
            Some(("items".to_string(), "qty".to_string()))
        );

        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(960.0, 640.0));
        let mut selected_index = Some(0);
        let mut selected_tree_path = Some("doc:0".to_string());

        let find_text_center = |out: &egui::FullOutput, needle: &str| -> Option<egui::Pos2> {
            fn walk(shape: &egui::epaint::Shape, needle: &str) -> Option<egui::Pos2> {
                match shape {
                    egui::epaint::Shape::Text(t) if t.galley.text().contains(needle) => {
                        Some(t.pos + t.galley.size() * 0.5)
                    }
                    egui::epaint::Shape::Vec(v) => v.iter().find_map(|s| walk(s, needle)),
                    _ => None,
                }
            }
            out.shapes.iter().find_map(|cs| walk(&cs.shape, needle))
        };

        let mut run = |raw: RawInput| -> (ResultAction, egui::FullOutput) {
            let mut act = ResultAction::None;
            let out = ctx.run(raw, |ctx| {
                egui::CentralPanel::default()
                    .frame(Frame::new().inner_margin(Margin::same(0)))
                    .show(ctx, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        act = render_result_tree(
                            ui,
                            501,
                            &docs,
                            &mut selected_index,
                            &mut selected_tree_path,
                            &mut expanded,
                            0,
                            true,
                            ThemeMode::Light,
                            Language::Zh,
                        );
                    });
            });
            (act, out)
        };

        let (_, out0) = run(RawInput {
            screen_rect: Some(screen),
            time: Some(0.1),
            ..Default::default()
        });
        let tags_pos = find_text_center(&out0, "tags").expect("tags row should render");

        let _ = run(RawInput {
            screen_rect: Some(screen),
            time: Some(0.5),
            events: vec![
                Event::PointerMoved(tags_pos),
                Event::PointerButton {
                    pos: tags_pos,
                    button: PointerButton::Secondary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
                Event::PointerButton {
                    pos: tags_pos,
                    button: PointerButton::Secondary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ],
            ..Default::default()
        });
        let (_, out1) = run(RawInput {
            screen_rect: Some(screen),
            time: Some(0.6),
            events: vec![Event::PointerMoved(tags_pos)],
            ..Default::default()
        });
        let add_cond_pos =
            find_text_center(&out1, "添加查询条件").expect("add filter condition submenu should open");

        let _ = run(RawInput {
            screen_rect: Some(screen),
            time: Some(1.0),
            events: vec![
                Event::PointerMoved(add_cond_pos),
                Event::PointerButton {
                    pos: add_cond_pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
                Event::PointerButton {
                    pos: add_cond_pos,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ],
            ..Default::default()
        });
        let (_, out2) = run(RawInput {
            screen_rect: Some(screen),
            time: Some(1.1),
            events: vec![Event::PointerMoved(add_cond_pos)],
            ..Default::default()
        });
        let size_menu_pos =
            find_text_center(&out2, "数组个数").expect("array size submenu should open");

        let _ = run(RawInput {
            screen_rect: Some(screen),
            time: Some(1.5),
            events: vec![
                Event::PointerMoved(size_menu_pos),
                Event::PointerButton {
                    pos: size_menu_pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
                Event::PointerButton {
                    pos: size_menu_pos,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ],
            ..Default::default()
        });
        let (_, out3) = run(RawInput {
            screen_rect: Some(screen),
            time: Some(1.6),
            events: vec![Event::PointerMoved(size_menu_pos)],
            ..Default::default()
        });
        let eq3_pos = find_text_center(&out3, "个数等于 3")
            .expect("size equals 3 item should render inside array size submenu");

        let (act, _) = run(RawInput {
            screen_rect: Some(screen),
            time: Some(2.0),
            events: vec![
                Event::PointerMoved(eq3_pos),
                Event::PointerButton {
                    pos: eq3_pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
                Event::PointerButton {
                    pos: eq3_pos,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ],
            ..Default::default()
        });
        assert!(
            matches!(
                act,
                ResultAction::AddFilterCondition(FilterEntry::KeyValue { ref key, ref value_expr })
                if key == "tags" && value_expr == "{ $size: 3 }"
            ),
            "expected AddFilterCondition for tags $size: 3"
        );
    }

    #[test]
    fn dotted_and_bracketed_keys_have_distinct_node_paths_and_do_not_trap_navigation() {
        let docs = vec![DocumentItem::from_document(doc! {
            "_id": 1_i32,
            "a": { "b": 1_i32 },
            "a.b": 2_i32,
            "tags": ["x"],
            "tags[0]": "y",
            "a%2Eb": 3_i32,
        })];
        let mut expanded = HashSet::new();
        expanded.insert("doc:0".to_string());
        expanded.insert("doc:0.a".to_string());
        expanded.insert("doc:0.tags".to_string());

        let rows = collect_flat_rows(&docs, 0, &expanded, ThemeMode::Light, Language::En);
        let paths: Vec<&str> = rows.iter().map(|r| r.node_path.as_str()).collect();
        let unique: HashSet<&str> = paths.iter().copied().collect();
        assert_eq!(
            paths.len(),
            unique.len(),
            "all flattened tree node_paths must be unique, got: {paths:?}"
        );

        let dotted_row = rows
            .iter()
            .find(|r| r.raw_name == "a.b")
            .expect("a.b row must exist");
        assert_eq!(
            dotted_row
                .condition_ctx
                .as_ref()
                .map(|c| c.field_path.as_str()),
            Some("a.b")
        );
    }
}
