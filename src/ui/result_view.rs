use std::collections::HashSet;

use egui::{pos2, vec2, Color32, CornerRadius, Frame, Margin, RichText, ScrollArea, Stroke, Ui};

use crate::config::ThemeMode;
use crate::i18n::Language;
use crate::mongo::filter_builder::FilterEntry;
use crate::mongo::query::{MAX_LIMIT, MIN_LIMIT};
use crate::mongo::QueryResult;
use crate::ui::icons::{small_icon_button, IconKind};
use crate::ui::result_table::render_result_table_with_columns;
use crate::ui::result_tree::render_result_tree;
use crate::ui::theme::{
    border_color, canvas_bg, chrome_bg, gridline_color, gutter_bg, muted_text_color,
    row_selected_bg, selected_text_color,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResultViewMode {
    #[default]
    Tree,
    Table,
    Json,
}

pub enum ResultAction {
    None,
    NewDocument,
    EditDocument(usize),
    DeleteDocument(usize),
    CopyJson(usize),
    CopiedField(&'static str),
    AddFilterCondition(FilterEntry),
    PrevPage,
    NextPage,
    Refresh,
    LimitCommitted,
}

#[allow(clippy::too_many_arguments)]
pub fn render_result_view(
    ui: &mut Ui,
    tab_id: u64,
    result: Option<&QueryResult>,
    view_mode: ResultViewMode,
    default_limit: &mut i64,
    selected_index: &mut Option<usize>,
    selected_tree_path: &mut Option<String>,
    tree_expanded_nodes: &mut HashSet<String>,
    is_loading: bool,
    allow_keyboard_nav: bool,
    theme: ThemeMode,
    lang: Language,
) -> ResultAction {
    let mut action = ResultAction::None;
    let footer_h = 30.0_f32;
    let body_h = (ui.available_height() - footer_h).max(100.0);

    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), body_h),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let Some(res) = result else {
                Frame::new()
                    .fill(canvas_bg(theme))
                    .inner_margin(Margin::same(36))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_min_height(ui.available_height());
                        ui.vertical_centered(|ui| {
                            if is_loading {
                                ui.spinner();
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(lang.t("正在执行查询…", "Executing query…"))
                                        .color(muted_text_color(theme)),
                                );
                            } else {
                                ui.label(
                                    RichText::new(lang.t("暂无文档", "No documents"))
                                        .color(muted_text_color(theme)),
                                );
                            }
                        });
                    });
                return;
            };

            let inner = match view_mode {
                ResultViewMode::Tree => render_result_tree(
                    ui,
                    tab_id,
                    &res.documents,
                    selected_index,
                    selected_tree_path,
                    tree_expanded_nodes,
                    res.skip,
                    allow_keyboard_nav,
                    theme,
                    lang,
                ),
                ResultViewMode::Table => render_result_table_with_columns(
                    ui,
                    tab_id,
                    &res.documents,
                    res.table_columns(),
                    selected_index,
                    allow_keyboard_nav,
                    theme,
                    lang,
                ),
                ResultViewMode::Json => render_text_mode_view(
                    ui,
                    tab_id,
                    &res.documents,
                    selected_index,
                    res.skip,
                    theme,
                    lang,
                ),
            };
            if !matches!(inner, ResultAction::None) {
                action = inner;
            }
        },
    );

    let sep = ui.available_rect_before_wrap();
    ui.painter().line_segment(
        [pos2(sep.min.x, sep.min.y), pos2(sep.max.x, sep.min.y)],
        Stroke::new(1.0_f32, border_color(theme)),
    );

    let has_sel =
        selected_index.is_some_and(|i| result.is_some_and(|r| i < r.documents.len()));

    Frame::new()
        .fill(chrome_bg(theme))
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(footer_h - 9.0);
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;

                if small_icon_button(ui, IconKind::Plus, true, theme)
                    .on_hover_text(lang.t("新增文档", "Insert Document"))
                    .clicked()
                {
                    action = ResultAction::NewDocument;
                }
                if small_icon_button(ui, IconKind::Minus, has_sel, theme)
                    .on_hover_text(lang.t("删除选中文档", "Delete Selected Document"))
                    .clicked()
                {
                    if let Some(i) = *selected_index {
                        action = ResultAction::DeleteDocument(i);
                    }
                }
                ui.separator();
                if small_icon_button(ui, IconKind::EditDoc, has_sel, theme)
                    .on_hover_text(lang.t("查看 / 编辑选中文档", "View / Edit Document"))
                    .clicked()
                {
                    if let Some(i) = *selected_index {
                        action = ResultAction::EditDocument(i);
                    }
                }
                if small_icon_button(ui, IconKind::Copy, has_sel, theme)
                    .on_hover_text(lang.t("复制文档 JSON", "Copy Document JSON"))
                    .clicked()
                {
                    if let Some(i) = *selected_index {
                        action = ResultAction::CopyJson(i);
                    }
                }
                if small_icon_button(ui, IconKind::Refresh, !is_loading, theme)
                    .on_hover_text(lang.t("刷新当前结果", "Refresh"))
                    .clicked()
                {
                    action = ResultAction::Refresh;
                }

                ui.add_space(8.0);
                if is_loading {
                    ui.add(egui::Spinner::new().size(11.0));
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(lang.t("查询中…", "Loading…"))
                            .small()
                            .color(muted_text_color(theme)),
                    );
                } else if let Some(res) = result {
                    let count_str = if res.documents.is_empty() {
                        lang.t("0 条文档", "0 rows").to_string()
                    } else {
                        let start = res.skip + 1;
                        let end = res.skip + res.documents.len() as u64;
                        match (lang, res.total_count) {
                            (Language::Zh, Some(total)) => {
                                format!("第 {start}–{end} 条 / 共 {total} 条")
                            }
                            (Language::Zh, None) => format!("第 {start}–{end} 条"),
                            (Language::En, Some(total)) => format!("Rows {start}–{end} of {total}"),
                            (Language::En, None) => format!("Rows {start}–{end}"),
                        }
                    };
                    let meta = format!("{count_str}  ·  {} ms", res.elapsed_ms);
                    ui.label(RichText::new(meta).small().color(muted_text_color(theme)));
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let has_pagination = result.is_some_and(|r| r.can_paginate);
                    if let Some(res) = result {
                        if res.can_paginate {
                            let limit = res.limit.max(1) as u64;
                            let page_offset = res.skip.saturating_sub(res.base_skip);
                            let page = (page_offset / limit) + 1;
                            let can_prev = res.skip > res.base_skip && !is_loading;
                            let can_next = match res.total_count {
                                Some(total) => {
                                    res.skip + (res.documents.len() as u64) < total && !is_loading
                                }
                                None => (res.documents.len() as u64) >= limit && !is_loading,
                            };

                            if small_icon_button(ui, IconKind::ChevronRight, can_next, theme)
                                .on_hover_text(lang.t("下一页", "Next Page"))
                                .clicked()
                            {
                                action = ResultAction::NextPage;
                            }
                            let page_label = match (lang, res.total_count) {
                                (Language::Zh, Some(total)) => {
                                    let pages = total.max(1).div_ceil(limit);
                                    format!("第 {page} / {pages} 页")
                                }
                                (Language::Zh, None) => format!("第 {page} 页"),
                                (Language::En, Some(total)) => {
                                    let pages = total.max(1).div_ceil(limit);
                                    format!("Page {page} / {pages}")
                                }
                                (Language::En, None) => format!("Page {page}"),
                            };
                            ui.label(
                                RichText::new(page_label)
                                    .small()
                                    .color(muted_text_color(theme)),
                            );
                            if small_icon_button(ui, IconKind::ChevronLeft, can_prev, theme)
                                .on_hover_text(lang.t("上一页", "Previous Page"))
                                .clicked()
                            {
                                action = ResultAction::PrevPage;
                            }
                        }
                    }

                    if has_pagination {
                        ui.separator();
                    }

                    let limit_resp = ui.add(
                        egui::DragValue::new(default_limit).range(MIN_LIMIT..=MAX_LIMIT),
                    );
                    ui.label(
                        RichText::new("Limit")
                            .small()
                            .color(muted_text_color(theme)),
                    );
                    if !is_loading
                        && result.is_some()
                        && (limit_resp.drag_stopped()
                            || (limit_resp.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter))))
                    {
                        action = ResultAction::LimitCommitted;
                    }
                });
            });
        });

    action
}

#[derive(Clone, Default)]
struct JsonCardHeightCache {
    doc_count: usize,
    first_len: usize,
    last_len: usize,
    width_bucket: i32,
    heights: Vec<f32>,
}

fn render_text_mode_view(
    ui: &mut Ui,
    tab_id: u64,
    docs: &[crate::mongo::DocumentItem],
    selected_index: &mut Option<usize>,
    skip: u64,
    theme: ThemeMode,
    lang: Language,
) -> ResultAction {
    let mut action = ResultAction::None;
    let scroll_id = format!("result_text_mode_scroll_{tab_id}");
    let cache_id = egui::Id::new(("result_json_card_heights", tab_id));

    Frame::new()
        .fill(canvas_bg(theme))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            let avail_w = ui.available_width();
            let mono_row_h = ui.text_style_height(&egui::TextStyle::Monospace).max(14.0);

            ScrollArea::vertical()
                .id_salt(scroll_id)
                .auto_shrink([false, false])
                .show_viewport(ui, |ui, viewport| {
                    ui.spacing_mut().item_spacing.y = 0.0;

                    if docs.is_empty() {
                        ui.add_space(28.0);
                        ui.vertical_centered(|ui| {
                            ui.label(
                                RichText::new(lang.t("没有匹配的文档", "No matching documents"))
                                    .color(muted_text_color(theme)),
                            );
                        });
                        return;
                    }

                    const CARD_GAP: f32 = 8.0;
                    const OVERSCAN_Y: f32 = 240.0;
                    let width_bucket = (avail_w / 16.0).round() as i32;
                    let first_len = docs.first().map(|d| d.pretty_json.len()).unwrap_or(0);
                    let last_len = docs.last().map(|d| d.pretty_json.len()).unwrap_or(0);

                    let mut cache: JsonCardHeightCache = ui
                        .ctx()
                        .data(|d| d.get_temp(cache_id))
                        .unwrap_or_default();
                    if cache.doc_count != docs.len()
                        || cache.first_len != first_len
                        || cache.last_len != last_len
                        || cache.width_bucket != width_bucket
                        || cache.heights.len() != docs.len()
                    {
                        cache = JsonCardHeightCache {
                            doc_count: docs.len(),
                            first_len,
                            last_len,
                            width_bucket,
                            heights: docs
                                .iter()
                                .map(|item| {
                                    30.0 + 14.0
                                        + (item.pretty_json_line_count as f32) * mono_row_h
                                        + CARD_GAP
                                })
                                .collect(),
                        };
                    }

                    let vis_min = viewport.min.y - OVERSCAN_Y;
                    let vis_max = viewport.max.y + OVERSCAN_Y;
                    let mut cur_y = 0.0_f32;
                    let mut skipped_space = 0.0_f32;
                    let mut running_line: usize = 1;

                    for (idx, item) in docs.iter().enumerate() {
                        let line_count = item.pretty_json_line_count;
                        let start_line = running_line;
                        running_line += line_count + 1;

                        let est_h = cache.heights[idx];
                        let card_top = cur_y;
                        let card_bottom = cur_y + est_h;
                        cur_y = card_bottom;

                        if card_bottom < vis_min || card_top > vis_max {
                            skipped_space += est_h;
                            continue;
                        }

                        if skipped_space > 0.0 {
                            ui.allocate_space(vec2(1.0, skipped_space));
                            skipped_space = 0.0;
                        }

                        let is_selected = *selected_index == Some(idx);
                        let doc_num = skip + idx as u64 + 1;

                        let border = if is_selected {
                            Stroke::new(1.5_f32, row_selected_bg(theme))
                        } else {
                            Stroke::new(1.0_f32, border_color(theme))
                        };

                        let card_resp = Frame::new()
                            .fill(canvas_bg(theme))
                            .stroke(border)
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::same(0))
                            .show(ui, |ui| {
                                let hdr_bg = if is_selected {
                                    row_selected_bg(theme)
                                } else {
                                    gutter_bg(theme)
                                };
                                Frame::new()
                                    .fill(hdr_bg)
                                    .corner_radius(CornerRadius {
                                        nw: 6,
                                        ne: 6,
                                        sw: 0,
                                        se: 0,
                                    })
                                    .inner_margin(Margin::symmetric(10, 4))
                                    .show(ui, |ui| {
                                        ui.allocate_ui_with_layout(
                                            vec2(ui.available_width(), 22.0),
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                let title_color = if is_selected {
                                                    selected_text_color(theme)
                                                } else {
                                                    muted_text_color(theme)
                                                };
                                                let resp = ui.selectable_label(
                                                    false,
                                                    RichText::new(format!(
                                                        "#{doc_num}  _id: {}",
                                                        item.id_summary_for(lang)
                                                    ))
                                                    .monospace()
                                                    .small()
                                                    .color(title_color),
                                                );
                                                if resp.clicked() {
                                                    *selected_index = Some(idx);
                                                }
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        ui.spacing_mut().item_spacing.x = 12.0;
                                                        let btn_color = if is_selected {
                                                            Color32::from_white_alpha(230)
                                                        } else {
                                                            muted_text_color(theme)
                                                        };
                                                        if ui
                                                            .add(
                                                                egui::Button::new(
                                                                    RichText::new(
                                                                        lang.t("删除", "Delete"),
                                                                    )
                                                                    .small()
                                                                    .color(btn_color),
                                                                )
                                                                .frame(false),
                                                            )
                                                            .clicked()
                                                        {
                                                            *selected_index = Some(idx);
                                                            action =
                                                                ResultAction::DeleteDocument(idx);
                                                        }
                                                        if ui
                                                            .add(
                                                                egui::Button::new(
                                                                    RichText::new(
                                                                        lang.t("编辑", "Edit"),
                                                                    )
                                                                    .small()
                                                                    .color(btn_color),
                                                                )
                                                                .frame(false),
                                                            )
                                                            .clicked()
                                                        {
                                                            *selected_index = Some(idx);
                                                            action =
                                                                ResultAction::EditDocument(idx);
                                                        }
                                                        if ui
                                                            .add(
                                                                egui::Button::new(
                                                                    RichText::new(
                                                                        lang.t("复制", "Copy"),
                                                                    )
                                                                    .small()
                                                                    .color(btn_color),
                                                                )
                                                                .frame(false),
                                                            )
                                                            .clicked()
                                                        {
                                                            action = ResultAction::CopyJson(idx);
                                                        }
                                                    },
                                                );
                                            },
                                        );
                                    });

                                let gutter_lines: String = (start_line..start_line + line_count)
                                    .map(|n| format!("{n:>4}"))
                                    .collect::<Vec<_>>()
                                    .join("\n");

                                ui.horizontal_top(|ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    Frame::new()
                                        .fill(gutter_bg(theme))
                                        .inner_margin(Margin {
                                            left: 4,
                                            right: 8,
                                            top: 6,
                                            bottom: 6,
                                        })
                                        .show(ui, |ui| {
                                            ui.set_min_width(36.0);
                                            ui.label(
                                                RichText::new(gutter_lines)
                                                    .monospace()
                                                    .color(muted_text_color(theme)),
                                            );
                                        });

                                    let sep_x = ui.cursor().min.x;
                                    let top_y = ui.cursor().min.y;
                                    let w = (ui.available_width() - 4.0).max(120.0);

                                    Frame::new()
                                        .inner_margin(Margin::symmetric(8, 6))
                                        .show(ui, |ui| {
                                            let mut text = item.pretty_json.as_str();
                                            let resp = ui.add(
                                                egui::TextEdit::multiline(&mut text)
                                                    .code_editor()
                                                    .frame(false)
                                                    .desired_width(w),
                                            );
                                            ui.painter().line_segment(
                                                [
                                                    pos2(sep_x, top_y),
                                                    pos2(sep_x, resp.rect.max.y + 6.0),
                                                ],
                                                Stroke::new(1.0_f32, gridline_color(theme)),
                                            );
                                            if resp.clicked() {
                                                *selected_index = Some(idx);
                                            }
                                            if resp.double_clicked() {
                                                *selected_index = Some(idx);
                                                action = ResultAction::EditDocument(idx);
                                            }
                                        });
                                });
                            });
                        ui.add_space(CARD_GAP);
                        cache.heights[idx] = card_resp.response.rect.height() + CARD_GAP;
                    }

                    if skipped_space > 0.0 {
                        ui.allocate_space(vec2(1.0, skipped_space));
                    }

                    ui.ctx().data_mut(|d| d.insert_temp(cache_id, cache));
                });
        });

    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mongo::DocumentItem;
    use mongodb::bson::doc;

    #[test]
    fn virtualized_json_view_skips_offscreen_cards_for_large_result_sets() {
        let ctx = egui::Context::default();
        let docs: Vec<DocumentItem> = (0..200_i32)
            .map(|i| {
                DocumentItem::from_document(doc! {
                    "_id": i,
                    "marker": format!("json_doc_marker_{i}"),
                })
            })
            .collect();
        let mut selected = Some(0);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 320.0))),
            ..Default::default()
        };
        let out = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = render_text_mode_view(
                    ui,
                    77,
                    &docs,
                    &mut selected,
                    0,
                    ThemeMode::Light,
                    Language::En,
                );
            });
        });
        let rendered_markers: Vec<String> = out
            .shapes
            .iter()
            .filter_map(|cs| match &cs.shape {
                egui::Shape::Text(ts) if ts.galley.text().contains("json_doc_marker_") => {
                    Some(ts.galley.text().to_string())
                }
                _ => None,
            })
            .collect();
        assert!(
            rendered_markers
                .iter()
                .any(|t| t.contains("json_doc_marker_0")),
            "first visible JSON card must render"
        );
        assert!(
            !rendered_markers
                .iter()
                .any(|t| t.contains("json_doc_marker_199")),
            "far offscreen JSON card should be skipped by viewport virtualization"
        );
    }
}
